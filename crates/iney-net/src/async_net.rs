//! Asynchronous HTTP & WebSocket wrappers backed by `iney_runtime::spawn_blocking`
//! with automatic cooperative cancellation when the returned `Future` is dropped.

use std::io;
use std::time::Duration;

use iney_runtime::spawn_blocking;

use crate::CancelToken;
use crate::http::{HttpRequest, HttpResponse, send, send_streaming};
use crate::ws::WebSocketClient;

struct CancelOnDrop {
    token: CancelToken,
    armed: bool,
}

impl CancelOnDrop {
    fn new(token: CancelToken) -> Self {
        Self { token, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if self.armed {
            self.token.cancel();
        }
    }
}

fn cancelled_io() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "async network task cancelled")
}

/// Executes an HTTP/HTTPS (TLS 1.3) request asynchronously off the UI thread.
///
/// Dropping the returned future before completion automatically triggers `cancel.cancel()`,
/// cooperating cleanly with widget unmounts and reactive resource invalidation.
pub async fn send_async(req: HttpRequest, cancel: CancelToken) -> io::Result<HttpResponse> {
    let mut guard = CancelOnDrop::new(cancel.clone());
    let res = spawn_blocking(move || send(&req, &cancel))
        .await
        .map_err(|_| cancelled_io())?;
    guard.disarm();
    res
}

/// Convenience helper for an asynchronous `GET` request.
pub async fn get_async(url: impl Into<String>) -> io::Result<HttpResponse> {
    send_async(HttpRequest::get(url), CancelToken::new()).await
}

/// Executes a streaming HTTP/HTTPS request off the UI thread, delivering chunks to `on_chunk`.
///
/// Dropping the returned future before completion triggers `cancel.cancel()`.
pub async fn send_streaming_async<F>(
    req: HttpRequest,
    cancel: CancelToken,
    mut on_chunk: F,
) -> io::Result<(u16, Vec<(String, String)>)>
where
    F: FnMut(&[u8]) -> io::Result<()> + Send + 'static,
{
    let mut guard = CancelOnDrop::new(cancel.clone());
    let res = spawn_blocking(move || send_streaming(&req, &cancel, |chunk| on_chunk(chunk)))
        .await
        .map_err(|_| cancelled_io())?;
    guard.disarm();
    res
}

impl WebSocketClient {
    /// Connects to a `ws://` or `wss://` endpoint asynchronously off the UI thread.
    pub async fn connect_async(url: impl Into<String>, timeout: Duration) -> io::Result<Self> {
        let url = url.into();
        spawn_blocking(move || Self::connect(&url, timeout))
            .await
            .map_err(|_| cancelled_io())?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iney_runtime::{LocalExecutor, Reactor};
    use std::cell::RefCell;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::rc::Rc;

    #[test]
    fn send_async_fetches_loopback_http_and_drop_triggers_cancel_token() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("addr");
        let server = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req_buf = [0_u8; 512];
                let _ = stream.read(&mut req_buf);
                let body = b"hello from async net";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(body);
                let _ = stream.flush();
            }
        });

        let mut reactor = Reactor::new().expect("reactor");
        let mut exec = LocalExecutor::new(Some(reactor.waker()));
        let got = Rc::new(RefCell::new(None::<(u16, String)>));
        let got_cap = Rc::clone(&got);
        let url = format!("http://{addr}/ping");

        let _h = exec.spawn(async move {
            let resp = get_async(url).await.expect("get_async");
            *got_cap.borrow_mut() = Some((resp.status, resp.text().expect("utf8")));
        });

        let mut events = Vec::new();
        let start = std::time::Instant::now();
        while got.borrow().is_none() && start.elapsed() < Duration::from_secs(2) {
            let _ = exec.tick();
            if got.borrow().is_some() {
                break;
            }
            let _ = reactor.poll(&mut events, Some(Duration::from_millis(50)));
        }
        server.join().expect("server thread");

        let (status, text) = got.borrow_mut().take().expect("response");
        assert_eq!(status, 200);
        assert_eq!(text, "hello from async net");

        // Verify dropping a cancelled-on-drop guard sets the CancelToken.
        let tok = CancelToken::new();
        assert!(!tok.is_cancelled());
        {
            let _guard = CancelOnDrop::new(tok.clone());
        }
        assert!(tok.is_cancelled());
    }
}
