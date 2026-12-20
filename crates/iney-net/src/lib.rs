//! Modern zero-legacy networking (`TLS 1.3` via `rustls`, `HTTP/1.1` streaming, `HTTP/2` framing,
//! `HTTP/3 QUIC` varints & framing, and RFC 6455 `WebSocket`) with streaming backpressure and
//! cooperative cancellation tokens.

pub mod async_net;
pub mod h2;
pub mod h3;
pub mod http;
pub mod tls;
pub mod url;
pub mod ws;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub use async_net::{get_async, send_async, send_streaming_async};
pub use h2::{
    H2_CLIENT_PREFACE, H2Client, H2Frame, H2FrameHeader, H2FrameType, HpackDecoder, HpackEncoder,
    hpack_encode_request, hpack_huffman_decode, hpack_huffman_encode,
};
pub use h3::{
    H3Connection, H3Frame, H3FrameType, Http3Config, decode_quic_varint, encode_h3_frame,
    encode_quic_varint, qpack_decode_headers, qpack_encode_headers,
};
pub use http::{HttpMethod, HttpRequest, HttpResponse, send, send_streaming};
pub use tls::{NetStream, tls13_client_config};
pub use url::{Scheme, Url};
pub use ws::{WebSocketClient, WsMessage, compute_accept_key};

/// Cooperative cancellation token for in-flight HTTP / media / socket transfers.
#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    cancelled: Arc<AtomicBool>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}
