//! Streaming HTTP client over plaintext TCP or TLS 1.3 (`rustls`) with chunked transfer decoding,
//! streaming backpressure callbacks, and cooperative [`CancelToken`] cancellation.

use std::fmt::Write as _;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::time::Duration;

use crate::CancelToken;
use crate::tls::NetStream;
use crate::url::Url;

/// Default maximum buffered response body size for [`send`] (32 MiB).
///
/// Use [`HttpRequest::max_response_bytes`] to raise or lower this limit, or call
/// [`send_streaming`] for unbounded streaming downloads.
pub const DEFAULT_MAX_RESPONSE_BYTES: usize = 32 * 1024 * 1024;
const MAX_HEADER_LINE_BYTES: usize = 8 * 1024;
const MAX_HEADER_COUNT: usize = 256;
const MAX_TOTAL_HEADER_BYTES: usize = 64 * 1024;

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
    pub max_response_bytes: usize,
}

impl HttpRequest {
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            method: HttpMethod::Get,
            url: url.into(),
            headers: Vec::new(),
            body: Vec::new(),
            timeout: Duration::from_secs(15),
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
        }
    }

    pub fn post(url: impl Into<String>, body: Vec<u8>) -> Self {
        Self {
            method: HttpMethod::Post,
            url: url.into(),
            headers: Vec::new(),
            body,
            timeout: Duration::from_secs(15),
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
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

    /// Sets the maximum buffered response body size accepted by [`send`].
    pub const fn max_response_bytes(mut self, limit: usize) -> Self {
        self.max_response_bytes = limit;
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

/// Executes an HTTP/HTTPS (TLS 1.3) request and buffers the full response body up to
/// `req.max_response_bytes` (default: 32 MiB).
pub fn send(req: &HttpRequest, cancel: &CancelToken) -> io::Result<HttpResponse> {
    let limit = req.max_response_bytes;
    let mut body = Vec::new();
    let (status, headers) = send_streaming(req, cancel, |chunk| {
        if body.len().saturating_add(chunk.len()) > limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("HTTP response body exceeds max_response_bytes ({limit})"),
            ));
        }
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
    validate_outgoing_headers(&req.headers)?;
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
    let Some(status_line) = read_line_bounded(&mut reader, MAX_HEADER_LINE_BYTES)? else {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "connection closed before HTTP status line",
        ));
    };
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "malformed HTTP status line"))?;

    let mut headers = Vec::new();
    let mut total_header_bytes = status_line.len();
    let mut content_length: Option<usize> = None;
    let mut is_chunked = false;
    loop {
        check_cancel(cancel)?;
        let Some(line) = read_line_bounded(&mut reader, MAX_HEADER_LINE_BYTES)? else {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "connection closed before end of HTTP headers",
            ));
        };
        total_header_bytes = total_header_bytes.saturating_add(line.len());
        if total_header_bytes > MAX_TOTAL_HEADER_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "HTTP response headers exceed total size limit",
            ));
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        if headers.len() >= MAX_HEADER_COUNT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "HTTP response exceeds maximum header count",
            ));
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_owned();
            let val = v.trim().to_owned();
            if key.eq_ignore_ascii_case("content-length") {
                let parsed = val.parse::<usize>().map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidData, "invalid Content-Length header")
                })?;
                if let Some(prev) = content_length
                    && prev != parsed
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "conflicting Content-Length headers",
                    ));
                }
                content_length = Some(parsed);
            } else if key.eq_ignore_ascii_case("transfer-encoding")
                && val.to_ascii_lowercase().contains("chunked")
            {
                is_chunked = true;
            }
            headers.push((key, val));
        }
    }

    let has_body = req.method != HttpMethod::Head
        && !((100..200).contains(&status) || status == 204 || status == 304);
    if has_body {
        let mut buf = [0_u8; 8192];
        if is_chunked {
            loop {
                check_cancel(cancel)?;
                let Some(size_line) = read_line_bounded(&mut reader, MAX_HEADER_LINE_BYTES)? else {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "truncated chunked HTTP response: missing terminating zero-length chunk",
                    ));
                };
                if !size_line.ends_with("\r\n") {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "malformed HTTP chunk-size line terminator",
                    ));
                }
                let hex_part = size_line[..size_line.len() - 2]
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim();
                if hex_part.is_empty() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "empty HTTP chunk size",
                    ));
                }
                let mut remaining = usize::from_str_radix(hex_part, 16).map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidData, "invalid HTTP chunk size")
                })?;
                if remaining == 0 {
                    // Consume optional trailer fields through the required terminating CRLF.
                    let mut trailer_count = 0_usize;
                    let mut trailer_bytes = 0_usize;
                    loop {
                        check_cancel(cancel)?;
                        let Some(trailer) = read_line_bounded(&mut reader, MAX_HEADER_LINE_BYTES)?
                        else {
                            return Err(io::Error::new(
                                io::ErrorKind::UnexpectedEof,
                                "truncated HTTP chunked trailer terminator",
                            ));
                        };
                        trailer_bytes = trailer_bytes.saturating_add(trailer.len());
                        if trailer_bytes > MAX_TOTAL_HEADER_BYTES {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "HTTP chunked trailers exceed size limit",
                            ));
                        }
                        if trailer == "\r\n" {
                            break;
                        }
                        trailer_count += 1;
                        if trailer_count > MAX_HEADER_COUNT {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "HTTP chunked trailers exceed count limit",
                            ));
                        }
                        if !trailer.ends_with("\r\n") {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "malformed HTTP chunked trailer line",
                            ));
                        }
                    }
                    break;
                }
                while remaining > 0 {
                    check_cancel(cancel)?;
                    let take = remaining.min(buf.len());
                    let n = reader.read(&mut buf[..take])?;
                    if n == 0 {
                        return Err(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "truncated HTTP chunk body",
                        ));
                    }
                    on_chunk(&buf[..n])?;
                    remaining -= n;
                }
                let mut crlf = [0_u8; 2];
                reader.read_exact(&mut crlf)?;
                if &crlf != b"\r\n" {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "missing CRLF delimiter after HTTP chunk data",
                    ));
                }
            }
        } else if let Some(mut remaining) = content_length {
            while remaining > 0 {
                check_cancel(cancel)?;
                let take = remaining.min(buf.len());
                let n = reader.read(&mut buf[..take])?;
                if n == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "truncated HTTP response body before Content-Length reached",
                    ));
                }
                on_chunk(&buf[..n])?;
                remaining -= n;
            }
        } else {
            // Close-delimited HTTP response (no Content-Length or Transfer-Encoding).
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

fn is_valid_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

fn is_valid_header_value(val: &str) -> bool {
    val.bytes().all(|b| b == b'\t' || (b >= 0x20 && b != 0x7F))
}

fn validate_outgoing_headers(headers: &[(String, String)]) -> io::Result<()> {
    for (k, v) in headers {
        if !is_valid_header_name(k) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid HTTP header name (contains disallowed characters)",
            ));
        }
        if !is_valid_header_value(v) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid HTTP header value (contains CR/LF or control characters)",
            ));
        }
    }
    Ok(())
}

/// Reads a single `\n`-terminated UTF-8 line from `reader` without ever buffering more than
/// `max_bytes`. Returns `Ok(None)` on clean EOF before any bytes are read.
pub(crate) fn read_line_bounded<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> io::Result<Option<String>> {
    let mut raw = Vec::new();
    loop {
        let avail = reader.fill_buf()?;
        if avail.is_empty() {
            if raw.is_empty() {
                return Ok(None);
            }
            break;
        }
        if let Some(pos) = avail.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if raw.len().saturating_add(take) > max_bytes {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "HTTP line exceeds maximum allowed length",
                ));
            }
            raw.extend_from_slice(&avail[..take]);
            reader.consume(take);
            break;
        }
        let avail_len = avail.len();
        if raw.len().saturating_add(avail_len) > max_bytes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "HTTP line exceeds maximum allowed length",
            ));
        }
        raw.extend_from_slice(avail);
        reader.consume(avail_len);
    }
    String::from_utf8(raw)
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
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

    fn serve_raw_once(raw_response: &'static str) -> io::Result<HttpResponse> {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().expect("accept");
            let mut req = Vec::new();
            while !req.ends_with(b"\r\n\r\n") {
                let mut byte = [0_u8];
                if sock.read_exact(&mut byte).is_err() {
                    break;
                }
                req.push(byte[0]);
            }
            let _ = sock.write_all(raw_response.as_bytes());
        });
        let result = send(
            &HttpRequest::get(format!("http://{addr}/")),
            &CancelToken::new(),
        );
        server.join().expect("server join");
        result
    }

    #[test]
    fn http_rejects_truncated_length_chunked_and_bad_delimiters_while_allowing_close_delimited() {
        // Truncated Content-Length body must return UnexpectedEof.
        let err_len = serve_raw_once("HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nabc")
            .expect_err("short content-length must fail");
        assert_eq!(err_len.kind(), io::ErrorKind::UnexpectedEof);

        // Chunked body missing terminating `0\r\n\r\n` must return UnexpectedEof.
        let err_chunked =
            serve_raw_once("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n")
                .expect_err("unterminated chunked body must fail");
        assert_eq!(err_chunked.kind(), io::ErrorKind::UnexpectedEof);

        // Chunked body with missing final CRLF after `0\r\n` must return UnexpectedEof.
        let err_trailer = serve_raw_once(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n",
        )
        .expect_err("unterminated chunked trailer must fail");
        assert_eq!(err_trailer.kind(), io::ErrorKind::UnexpectedEof);

        // Chunked body with invalid delimiter after chunk bytes must fail with InvalidData.
        let err_delim = serve_raw_once(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabcXX0\r\n\r\n",
        )
        .expect_err("invalid chunk delimiter must fail");
        assert_eq!(err_delim.kind(), io::ErrorKind::InvalidData);

        // Close-delimited response (neither Content-Length nor chunked) still reads to EOF cleanly.
        let ok_close = serve_raw_once("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n\r\nabc")
            .expect("close-delimited body should succeed");
        assert_eq!(ok_close.status, 200);
        assert_eq!(ok_close.text().expect("utf8"), "abc");
    }

    #[test]
    fn http_enforces_header_injection_line_length_and_body_budget_limits() {
        let cancel = CancelToken::new();

        // S3: Reject CR/LF in header names, header values, and URL before connecting.
        let bad_val =
            HttpRequest::get("http://127.0.0.1:9/ok").header("X-Test", "ok\r\nX-Injected: evil");
        assert_eq!(
            send(&bad_val, &cancel).expect_err("CRLF value").kind(),
            io::ErrorKind::InvalidInput
        );
        let bad_name = HttpRequest::get("http://127.0.0.1:9/ok").header("X-Bad: Name", "ok");
        assert_eq!(
            send(&bad_name, &cancel)
                .expect_err("bad header name")
                .kind(),
            io::ErrorKind::InvalidInput
        );
        let bad_url = HttpRequest::get("http://127.0.0.1:9/path\r\nX-Evil: 1");
        assert_eq!(
            send(&bad_url, &cancel).expect_err("CRLF url").kind(),
            io::ErrorKind::InvalidInput
        );

        // S2: Oversized header line without newline fails immediately without unbounded allocation.
        let huge = vec![b'A'; MAX_HEADER_LINE_BYTES + 128];
        let mut cursor = io::Cursor::new(huge);
        let err_line = read_line_bounded(&mut cursor, MAX_HEADER_LINE_BYTES)
            .expect_err("oversized header line must fail");
        assert_eq!(err_line.kind(), io::ErrorKind::InvalidData);

        // S2: Buffered send() enforces `max_response_bytes`, while send_streaming() succeeds.
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut sock, _) = listener.accept().expect("accept");
                let mut req = Vec::new();
                while !req.ends_with(b"\r\n\r\n") {
                    let mut b = [0_u8];
                    if sock.read_exact(&mut b).is_err() {
                        break;
                    }
                    req.push(b[0]);
                }
                let body = "x".repeat(256);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes());
            }
        });

        let req = HttpRequest::get(format!("http://{addr}/blob")).max_response_bytes(64);
        let err_body = send(&req, &cancel).expect_err("buffered body exceeding limit must fail");
        assert_eq!(err_body.kind(), io::ErrorKind::InvalidData);

        let mut streamed_bytes = 0_usize;
        let (status, _) = send_streaming(&req, &cancel, |chunk| {
            streamed_bytes += chunk.len();
            Ok(())
        })
        .expect("streaming bypasses buffered body limit");
        assert_eq!(status, 200);
        assert_eq!(streamed_bytes, 256);
        server.join().expect("server join");
    }
}
