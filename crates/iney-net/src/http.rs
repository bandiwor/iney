//! Streaming HTTP client over plaintext TCP or TLS 1.3 (`rustls`) with chunked transfer decoding,
//! streaming backpressure callbacks, and cooperative [`CancelToken`] cancellation.

use std::fmt::Write as _;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::time::Duration;

use crate::CancelToken;
use crate::tls::NetStream;
use crate::url::Url;

/// HTTP request method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Patch,
    Delete,
    Head,
}

impl HttpMethod {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
            Self::Head => "HEAD",
        }
    }
}

/// Outgoing HTTP request builder.
#[derive(Debug, Clone)]
pub struct HttpRequest {
    pub method: HttpMethod,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub timeout: Duration,
}

impl HttpRequest {
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            method: HttpMethod::Get,
            url: url.into(),
            headers: Vec::new(),
            body: Vec::new(),
            timeout: Duration::from_secs(15),
        }
    }

    pub fn post(url: impl Into<String>, body: Vec<u8>) -> Self {
        Self {
            method: HttpMethod::Post,
            url: url.into(),
            headers: Vec::new(),
            body,
            timeout: Duration::from_secs(15),
        }
    }

    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    pub const fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }
}

/// HTTP response metadata & buffered body.
#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn text(&self) -> io::Result<String> {
        String::from_utf8(self.body.clone())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }
}

/// Executes an HTTP/HTTPS (TLS 1.3) request and buffers the full response body.
pub fn send(req: &HttpRequest, cancel: &CancelToken) -> io::Result<HttpResponse> {
    let mut body = Vec::new();
    let (status, headers) = send_streaming(req, cancel, |chunk| {
        body.extend_from_slice(chunk);
        Ok(())
    })?;
    Ok(HttpResponse {
        status,
        headers,
        body,
    })
}

/// Executes an HTTP/HTTPS (TLS 1.3) request and streams response body chunks directly into
/// `on_chunk` (providing natural backpressure and cooperative cancellation via `cancel`).
pub fn send_streaming(
    req: &HttpRequest,
    cancel: &CancelToken,
    mut on_chunk: impl FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<(u16, Vec<(String, String)>)> {
    check_cancel(cancel)?;
    let url = Url::parse(&req.url)?;
    let mut stream = NetStream::connect(&url, req.timeout, &[b"http/1.1"])?;
    check_cancel(cancel)?;

    let mut wire = String::with_capacity(256);
    let _ = write!(
        wire,
        "{} {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: iney-net/0.1\r\nConnection: close\r\n",
        req.method.as_str(),
        url.path_and_query,
        url.host_header()
    );
    if !req.body.is_empty() {
        let _ = write!(wire, "Content-Length: {}\r\n", req.body.len());
    }
    for (k, v) in &req.headers {
        let _ = write!(wire, "{k}: {v}\r\n");
    }
    wire.push_str("\r\n");

    stream.write_all(wire.as_bytes())?;
    if !req.body.is_empty() {
        stream.write_all(&req.body)?;
    }
    stream.flush()?;

    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    reader.read_line(&mut status_line)?;
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "malformed HTTP status line"))?;

    let mut headers = Vec::new();
    let mut content_length: Option<usize> = None;
    let mut is_chunked = false;
    loop {
        check_cancel(cancel)?;
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_owned();
            let val = v.trim().to_owned();
            if key.eq_ignore_ascii_case("content-length") {
                content_length = val.parse().ok();
            } else if key.eq_ignore_ascii_case("transfer-encoding")
                && val.to_ascii_lowercase().contains("chunked")
            {
                is_chunked = true;
            }
            headers.push((key, val));
        }
    }

    if req.method != HttpMethod::Head {
        let mut buf = [0_u8; 8192];
        if is_chunked {
            loop {
                check_cancel(cancel)?;
                let mut size_line = String::new();
                if reader.read_line(&mut size_line)? == 0 {
                    break;
                }
                let hex_part = size_line.split(';').next().unwrap_or("").trim();
                if hex_part.is_empty() {
                    continue;
                }
                let mut remaining = usize::from_str_radix(hex_part, 16).map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidData, "invalid HTTP chunk size")
                })?;
                if remaining == 0 {
                    break;
                }
                while remaining > 0 {
                    check_cancel(cancel)?;
                    let take = remaining.min(buf.len());
                    let n = reader.read(&mut buf[..take])?;
                    if n == 0 {
                        return Err(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "truncated HTTP chunk",
                        ));
                    }
                    on_chunk(&buf[..n])?;
                    remaining -= n;
                }
                let mut crlf = String::new();
                let _ = reader.read_line(&mut crlf)?;
            }
        } else if let Some(mut remaining) = content_length {
            while remaining > 0 {
                check_cancel(cancel)?;
                let take = remaining.min(buf.len());
                let n = reader.read(&mut buf[..take])?;
                if n == 0 {
                    break;
                }
                on_chunk(&buf[..n])?;
                remaining -= n;
            }
        } else {
            loop {
                check_cancel(cancel)?;
                let n = reader.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                on_chunk(&buf[..n])?;
            }
        }
    }

    Ok((status, headers))
}

fn check_cancel(cancel: &CancelToken) -> io::Result<()> {
    if cancel.is_cancelled() {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "network transfer cancelled",
        ))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn http_streaming_and_chunked_decoding_work_with_cancel_token() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");

        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().expect("accept");
            let mut req_buf = [0_u8; 512];
            let _ = sock.read(&mut req_buf);
            let resp = concat!(
                "HTTP/1.1 200 OK\r\n",
                "Content-Type: text/plain\r\n",
                "Transfer-Encoding: chunked\r\n",
                "\r\n",
                "5\r\nhello\r\n",
                "6\r\n iney!\r\n",
                "0\r\n\r\n"
            );
            sock.write_all(resp.as_bytes()).expect("write response");
        });

        let cancel = CancelToken::new();
        let req = HttpRequest::get(format!("http://{addr}/feed"));
        let resp = send(&req, &cancel).expect("http send");
        assert_eq!(resp.status, 200);
        assert_eq!(resp.text().expect("utf8"), "hello iney!");
        server.join().expect("server join");

        // Pre-cancelled token aborts immediately without touching network.
        cancel.cancel();
        let err = send(&req, &cancel).expect_err("must cancel");
        assert_eq!(err.kind(), io::ErrorKind::Interrupted);
    }
}
