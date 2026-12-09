//! Reads and discards a request body the service did not read before it
//! replies (bug 28).
//!
//! Some requests are refused before their body is read: the admin-auth layer
//! and the data-token extractor reject a missing or invalid token before the
//! route's body extractor runs. hyper then closes the HTTP/1.1 connection,
//! because the body was never read, without saying so in the response. A
//! client that keeps connections open reuses the dead connection and gets no
//! reply; and a body that arrives after the close draws a TCP reset, which on
//! Linux erases the client's unread reply.
//!
//! [`drain_unread_body`] wraps every HTTP/1 request body. When the service has
//! produced its response and dropped a body it had not read to its end, the
//! rest is read and discarded before the response is returned, so the
//! connection stays usable and the reply reaches the client. The drain is
//! bounded by the configured body limit and by [`DRAIN_TIMEOUT`]; past either,
//! the response says `Connection: close`. A request that asked for
//! `Expect: 100-continue` and whose body was never polled is not drained: the
//! client has not sent the body, so the response is marked
//! `Connection: close` instead of asking for a body nobody will read.

use axum::body::{Body, HttpBody};
use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;
use bytes::Bytes;
use http::header::{CONNECTION, EXPECT};
use http::{HeaderValue, Version};
use http_body::{Frame, SizeHint};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

/// How long a refused request's remaining body may take to arrive.
pub const DRAIN_TIMEOUT: Duration = Duration::from_secs(5);

/// Middleware: see the module docs. `limit` is the server's body limit.
pub async fn drain_unread_body(limit: usize, request: Request, next: Next) -> Response {
    let (parts, body) = request.into_parts();
    let http1 = matches!(parts.version, Version::HTTP_10 | Version::HTTP_11);
    if !http1 || body.is_end_stream() {
        return next.run(Request::from_parts(parts, body)).await;
    }
    let expects_continue = parts
        .headers
        .get(EXPECT)
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"100-continue"));
    let left = Arc::new(Mutex::new(None));
    let tracked = Tracked {
        inner: Some(body),
        polled: false,
        left: left.clone(),
    };
    let mut response = next
        .run(Request::from_parts(parts, Body::new(tracked)))
        .await;

    // Set only when the service dropped the body before its end; a body the
    // service still holds (a response that streams while reading) is left alone.
    let unread = left
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    if let Some(Unread { body, polled }) = unread {
        let drained = if expects_continue && !polled {
            false
        } else {
            tokio::time::timeout(DRAIN_TIMEOUT, discard(body, limit))
                .await
                .unwrap_or(false)
        };
        if !drained {
            response
                .headers_mut()
                .insert(CONNECTION, HeaderValue::from_static("close"));
        }
    }
    response
}

/// Reads `body` to its end, dropping the data. False when it holds more than
/// `limit` bytes or fails.
async fn discard(mut body: Body, limit: usize) -> bool {
    use http_body_util::BodyExt;
    let mut seen = 0usize;
    while let Some(frame) = body.frame().await {
        match frame {
            Ok(frame) => {
                if let Some(data) = frame.data_ref() {
                    seen = seen.saturating_add(data.len());
                    if seen > limit {
                        return false;
                    }
                }
            }
            Err(_) => return false,
        }
    }
    true
}

/// What is left of a request body the service dropped before its end.
struct Unread {
    body: Body,
    /// Whether the service had read from it at all.
    polled: bool,
}

/// A request body that hands what is left of it back to the middleware when
/// the service drops it before its end.
struct Tracked {
    inner: Option<Body>,
    polled: bool,
    left: Arc<Mutex<Option<Unread>>>,
}

impl HttpBody for Tracked {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        let this = &mut *self;
        let Some(inner) = this.inner.as_mut() else {
            return Poll::Ready(None);
        };
        this.polled = true;
        let polled = Pin::new(inner).poll_frame(cx);
        // At the end, or after an error, there is nothing left to hand back.
        if matches!(polled, Poll::Ready(None | Some(Err(_)))) {
            this.inner = None;
        }
        polled
    }

    fn is_end_stream(&self) -> bool {
        self.inner.as_ref().is_none_or(HttpBody::is_end_stream)
    }

    fn size_hint(&self) -> SizeHint {
        self.inner
            .as_ref()
            .map_or_else(|| SizeHint::with_exact(0), HttpBody::size_hint)
    }
}

impl Drop for Tracked {
    fn drop(&mut self) {
        if let Some(body) = self.inner.take() {
            if !body.is_end_stream() {
                *self
                    .left
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Unread {
                    body,
                    polled: self.polled,
                });
            }
        }
    }
}
