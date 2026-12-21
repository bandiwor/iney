//! RFC 9113 HTTP/2 binary framing, multiplexed stream connection engine with flow control,
//! and RFC 7541 HPACK static + dynamic table & Huffman header compression.

mod client;
mod frames;
mod hpack;
mod huffman;
#[cfg(test)]
mod tests;

pub use client::H2Client;
pub use frames::{
    H2_CLIENT_PREFACE, H2_DEFAULT_MAX_FRAME_SIZE, H2_DEFAULT_WINDOW_SIZE, H2Frame, H2FrameHeader,
    H2FrameType,
};
pub use hpack::{HPACK_DEFAULT_TABLE_SIZE, HpackDecoder, HpackEncoder, hpack_encode_request};
pub use huffman::{hpack_huffman_decode, hpack_huffman_encode};
