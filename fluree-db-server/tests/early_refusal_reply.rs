//! Bug 28: a request refused before its body is read still gets its reply,
//! and its HTTP/1.1 connection stays usable.
//!
//! These run the router on a real TCP listener: the bug is in what happens to
//! the connection, which `oneshot` never sees. Each request is refused by the
//! admin-auth layer (no bearer token) before the create handler reads its body.
//! The client writes the head, waits, then writes the body, as most HTTP
//! clients do; before the fix the server closed the connection after the 401,
//! so the second request on it failed.

use fluree_db_server::config::AdminAuthMode;
use fluree_db_server::routes::build_router;
use fluree_db_server::{AppState, ServerConfig, TelemetryConfig};
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

async fn serve(body_limit: Option<usize>) -> (TempDir, std::net::SocketAddr) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let mut cfg = ServerConfig {
        cors_enabled: false,
        indexing_enabled: false,
        storage_path: Some(tmp.path().to_path_buf()),
        admin_auth_mode: AdminAuthMode::Required,
        admin_auth_insecure_accept_any_issuer: true,
        ..Default::default()
    };
    if let Some(limit) = body_limit {
        cfg.body_limit = limit;
    }
    let telemetry = TelemetryConfig::with_server_config(&cfg);
    let state = Arc::new(AppState::new(cfg, telemetry).await.expect("AppState"));
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let router = build_router(state);
    tokio::spawn(async move {
        axum::serve(listener, router).await.expect("serve");
    });
    (tmp, addr)
}

fn create_request(body: &[u8], extra_headers: &str) -> (Vec<u8>, Vec<u8>) {
    let head = format!(
        "POST /v1/fluree/create HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n{extra_headers}Content-Length: {}\r\n\r\n",
        body.len()
    );
    (head.into_bytes(), body.to_vec())
}

struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Reads one response, head and `Content-Length` body, or `None` when the
/// connection is closed or reset first.
async fn read_reply(stream: &mut TcpStream) -> Option<Reply> {
    let read = async {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        let head_end = loop {
            if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break at + 4;
            }
            match stream.read(&mut chunk).await {
                Ok(0) | Err(_) => return None,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            }
        };
        let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
        let mut lines = head.split("\r\n");
        let status = lines.next()?.split(' ').nth(1)?.parse().ok()?;
        let headers: Vec<(String, String)> = lines
            .filter_map(|l| l.split_once(':'))
            .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
            .collect();
        let length: usize = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            .and_then(|(_, v)| v.parse().ok())
            .unwrap_or(0);
        while buf.len() < head_end + length {
            match stream.read(&mut chunk).await {
                Ok(0) | Err(_) => return None,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            }
        }
        Some(Reply { status, headers })
    };
    tokio::time::timeout(Duration::from_secs(10), read)
        .await
        .ok()
        .flatten()
}

#[tokio::test]
async fn early_refusal_keeps_the_connection_usable() {
    let (_tmp, addr) = serve(None).await;
    let (head, body) = create_request(br#"{"ledger":"probe:main"}"#, "");
    let mut stream = TcpStream::connect(addr).await.expect("connect");

    stream.write_all(&head).await.expect("write head");
    tokio::time::sleep(Duration::from_millis(50)).await;
    stream.write_all(&body).await.expect("write body");
    let first = read_reply(&mut stream).await.expect("first reply");
    assert_eq!(first.status, 401);
    assert_eq!(first.header("connection"), None);

    // The same connection serves the next request: before the fix the server
    // had closed it, so this write or read failed.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let mut again = head.clone();
    again.extend_from_slice(&body);
    stream
        .write_all(&again)
        .await
        .expect("write second request");
    let second = read_reply(&mut stream)
        .await
        .expect("second reply on the same connection");
    assert_eq!(second.status, 401);
}

#[tokio::test]
async fn early_refusal_of_an_expect_continue_request_does_not_ask_for_the_body() {
    let (_tmp, addr) = serve(None).await;
    let (head, _) = create_request(br#"{"ledger":"probe:main"}"#, "Expect: 100-continue\r\n");
    let mut stream = TcpStream::connect(addr).await.expect("connect");

    stream.write_all(&head).await.expect("write head");
    // The client waits for 100 Continue; the refusal comes instead, and the
    // connection is closed rather than kept waiting for a body never sent.
    let reply = read_reply(&mut stream).await.expect("reply");
    assert_eq!(reply.status, 401);
    assert_eq!(reply.header("connection"), Some("close"));
}

#[tokio::test]
async fn early_refusal_of_a_body_over_the_limit_says_it_closes() {
    let (_tmp, addr) = serve(Some(1024)).await;
    let (head, body) = create_request(&vec![b'x'; 4096], "");
    let mut stream = TcpStream::connect(addr).await.expect("connect");

    stream.write_all(&head).await.expect("write head");
    tokio::time::sleep(Duration::from_millis(50)).await;
    // The server reads at most the body limit, then closes: the write may be
    // cut short, but the reply was already sent and says it closes.
    let _ = stream.write_all(&body).await;
    let reply = read_reply(&mut stream).await.expect("reply");
    assert_eq!(reply.status, 401);
    assert_eq!(reply.header("connection"), Some("close"));
}
