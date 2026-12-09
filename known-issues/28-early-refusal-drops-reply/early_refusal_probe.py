"""Does a request refused before its body is read get its reply, and can the connection be used again?

Usage: python3 early_refusal_probe.py <fluree-binary> [port, default 18984] [attempts, default 200]

In-memory server with admin authentication required and one trusted issuer that no test token comes from. Each
attempt posts a ledger creation with an invalid bearer token, so the server refuses it in its admin-auth layer
before the handler reads the body. Like most HTTP clients, the probe writes the request head, then the body.

  A. Reply: small body (about 50 bytes) and large body (about 200 KB), head and body 1 ms apart. Counts the replies
     received and the body writes the server reset. On Linux a reset discards a reply the client has not read
     yet; on macOS the reply stays readable, so A shows the reset rather than the loss there.
  B. Reuse: after reading the 401 to a small request, the same connection sends the same request again. Counts
     second replies against connections the server closed. The 401 carries no "Connection: close".
  C. Control: B with the whole first message in one write, so the body has arrived before the refusal.

Standard library only.
"""
import collections
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time

BIN = sys.argv[1]
PORT = int(sys.argv[2]) if len(sys.argv) > 2 else 18984
ATTEMPTS = int(sys.argv[3]) if len(sys.argv) > 3 else 200
# A valid did:key that signs none of the probe's tokens.
TRUSTED = 'did:key:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK'


def message(size):
    body = b'{"ledger": "probe:main", "pad": "' + b'x' * size + b'"}'
    head = (b'POST /v1/fluree/create HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n'
            b'Authorization: Bearer not.a.valid-token\r\nContent-Length: ' + str(len(body)).encode() + b'\r\n\r\n')
    return head, body


def status_line(sock):
    data = b''
    sock.settimeout(5)
    while b'\r\n\r\n' not in data:
        chunk = sock.recv(65536)
        if not chunk:
            return data.split(b'\r\n', 1)[0].decode() if data else 'connection closed, no reply'
        data += chunk
    return data.split(b'\r\n', 1)[0].decode()


def reply_case(size, split):
    head, body = message(size)
    seen = collections.Counter()
    for _ in range(ATTEMPTS):
        with socket.create_connection(('127.0.0.1', PORT)) as sock:
            if split:
                sock.sendall(head)
                time.sleep(0.001)
                try:
                    sock.sendall(body)
                except OSError as e:
                    seen['body write reset (%s)' % type(e).__name__] += 1
            else:
                sock.sendall(head + body)
            try:
                seen['reply: ' + status_line(sock)] += 1
            except OSError as e:
                seen['reply lost (%s)' % type(e).__name__] += 1
    return dict(seen)


def reuse_case(split):
    head, body = message(0)
    seen = collections.Counter()
    for _ in range(ATTEMPTS // 2):
        with socket.create_connection(('127.0.0.1', PORT)) as sock:
            if split:
                sock.sendall(head)
                time.sleep(0.001)
                sock.sendall(body)
            else:
                sock.sendall(head + body)
            first = status_line(sock)
            time.sleep(0.02)
            try:
                sock.sendall(head + body)
                seen['first: %s; second: %s' % (first, status_line(sock))] += 1
            except OSError as e:
                seen['first: %s; second write failed (%s)' % (first, type(e).__name__)] += 1
    return dict(seen)


def main():
    work = tempfile.mkdtemp(prefix='early-refusal-probe-')
    env = dict(os.environ, HOME=work, XDG_CONFIG_HOME=work, TMPDIR=work, NO_COLOR='1', RUST_LOG='warn')
    log = open(os.path.join(work, 'server.log'), 'w')
    proc = subprocess.Popen([BIN, 'server', 'run', '--memory', '--listen-addr', '127.0.0.1:%d' % PORT, '--',
                             '--admin-auth-mode=required', '--admin-auth-trusted-issuer=' + TRUSTED],
                            cwd=work, env=env, stdout=log, stderr=subprocess.STDOUT)
    try:
        for _ in range(500):
            try:
                socket.create_connection(('127.0.0.1', PORT)).close()
                break
            except OSError:
                time.sleep(0.02)
        print(subprocess.run([BIN, '--version'], capture_output=True, text=True).stdout.strip())
        print('platform:', sys.platform, '| attempts per case:', ATTEMPTS)
        print('A small body, head then body:', reply_case(0, True))
        print('A large body, head then body:', reply_case(200_000, True))
        print('B reuse, head then body:     ', reuse_case(True))
        print('C reuse, one write:          ', reuse_case(False))
    finally:
        proc.terminate()
        proc.wait()
        log.close()
        shutil.rmtree(work, ignore_errors=True)


if __name__ == '__main__':
    main()
