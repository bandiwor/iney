//! Unit and loopback TCP integration tests for HTTP/2 framing, HPACK, and `H2Client`.

use std::io::{Cursor, Read, Write};
use std::net::{TcpListener, TcpStream};

use super::*;

#[test]
fn h2_frame_header_and_hpack_roundtrip() {
    let frame = H2Frame::settings(&[(0x3, 128), (0x4, 65_535)]);
    let raw = frame.to_bytes();
    let hdr = H2FrameHeader::decode(raw[..9].try_into().expect("9 bytes")).expect("decode");
    assert_eq!(hdr.frame_type, H2FrameType::Settings);
    assert_eq!(hdr.length, 12);
    assert_eq!(hdr.stream_id, 0);

    let block = hpack_encode_request("GET", "https", "api.iney.dev", "/v1/feed");
    assert_eq!(block[0], 0x82); // :method GET
    assert_eq!(block[1], 0x87); // :scheme https
    assert_eq!(block[2], 0x04); // :path literal
}

#[test]
fn hpack_huffman_and_dynamic_table_match_rfc7541_vectors() {
    // RFC 7541 Appendix C.4 official Huffman test vectors!
    assert_eq!(
        hpack_huffman_encode(b"www.example.com"),
        vec![
            0xf1, 0xe3, 0xc2, 0xe5, 0xf2, 0x3a, 0x6b, 0xa0, 0xab, 0x90, 0xf4, 0xff
        ]
    );
    assert_eq!(
        hpack_huffman_decode(&[
            0xf1, 0xe3, 0xc2, 0xe5, 0xf2, 0x3a, 0x6b, 0xa0, 0xab, 0x90, 0xf4, 0xff
        ])
        .expect("decode www.example.com"),
        b"www.example.com"
    );
    assert_eq!(
        hpack_huffman_encode(b"no-cache"),
        vec![0xa8, 0xeb, 0x10, 0x64, 0x9c, 0xbf]
    );
    assert_eq!(
        hpack_huffman_decode(&[0x25, 0xa8, 0x49, 0xe9, 0x5b, 0xa9, 0x7d, 0x7f])
            .expect("decode custom-key"),
        b"custom-key"
    );

    let mut enc = HpackEncoder::default().with_huffman(true);
    let mut dec = HpackDecoder::default();
    let req1 = [
        (":method", "GET"),
        (":scheme", "https"),
        (":authority", "api.iney.dev"),
        (":path", "/v1/notes"),
        ("x-custom-token", "alpha-12345"),
        ("authorization", "Bearer secret"),
    ];
    let b1 = enc.encode(&req1);
    let d1 = dec.decode(&b1).expect("decode 1");
    assert_eq!(d1.len(), req1.len());
    assert_eq!(d1[4], ("x-custom-token".into(), "alpha-12345".into()));

    // Second request reuses dynamic table entry for `x-custom-token` (shorter encoded block!).
    let b2 = enc.encode(&req1);
    assert!(
        b2.len() < b1.len(),
        "dynamic table must compress repeated headers"
    );
    let d2 = dec.decode(&b2).expect("decode 2");
    assert_eq!(d2, d1);

    // Exhaustive roundtrip for all 256 byte values (both combined and individually) + RFC 7541 §5.2 errors.
    let all_bytes: Vec<u8> = (0..=255_u8).collect();
    assert_eq!(
        hpack_huffman_decode(&hpack_huffman_encode(&all_bytes)).expect("decode all 256 bytes"),
        all_bytes
    );
    for b in 0..=255_u8 {
        assert_eq!(
            hpack_huffman_decode(&hpack_huffman_encode(&[b])).expect("decode single byte"),
            vec![b]
        );
    }
    assert!(
        hpack_huffman_decode(&[0xff]).is_err(),
        "8-bit padding must fail"
    );
    assert!(
        hpack_huffman_decode(&[0xff, 0xff, 0xff, 0xff]).is_err(),
        "EOS symbol must fail"
    );
    assert!(
        hpack_huffman_decode(&[0x00]).is_err(),
        "non-1 trailing padding must fail"
    );
}

#[test]
fn hpack_dynamic_table_size_updates_stay_in_sync_and_reject_mid_block_updates() {
    let mut enc = HpackEncoder::default();
    let mut dec = HpackDecoder::default();

    let h1 = [("x-alpha", "value-111111"), ("x-beta", "value-222222")];
    let b1 = enc.encode(&h1);
    assert_eq!(
        dec.decode(&b1).expect("decode h1"),
        vec![
            ("x-alpha".into(), "value-111111".into()),
            ("x-beta".into(), "value-222222".into()),
        ]
    );

    // Shrink to 0 (evicting everything) then grow back to 512 before encoding:
    // RFC 7541 §4.2 requires emitting the minimum size (0) followed by the final size (512).
    enc.set_max_table_size(0);
    enc.set_max_table_size(512);
    let h2 = [("x-gamma", "value-333333"), ("x-alpha", "value-111111")];
    let b2 = enc.encode(&h2);
    assert_eq!(
        dec.decode(&b2).expect("decode h2 after resize"),
        vec![
            ("x-gamma".into(), "value-333333".into()),
            ("x-alpha".into(), "value-111111".into()),
        ]
    );

    // Subsequent request referencing entries inserted after the resize must decode identically.
    let b3 = enc.encode(&h2);
    assert_eq!(
        dec.decode(&b3).expect("decode h3"),
        vec![
            ("x-gamma".into(), "value-333333".into()),
            ("x-alpha".into(), "value-111111".into()),
        ]
    );

    // Mid-block Dynamic Table Size Update (indexed header 0x82 followed by size update 0x20) is invalid.
    assert!(dec.decode(&[0x82, 0x20]).is_err());
}

#[test]
fn h2_client_rejects_unsolicited_continuation_and_unblocks_on_goaway() {
    struct Pipe {
        rx: Cursor<Vec<u8>>,
        tx: Vec<u8>,
    }
    impl Read for Pipe {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.rx.read(buf)
        }
    }
    impl Write for Pipe {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.tx.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    // 1. Unsolicited CONTINUATION must be rejected as protocol error.
    let mut bad_bytes = Vec::new();
    H2Frame::continuation(1, vec![0x88], true)
        .write_to(&mut bad_bytes)
        .expect("write");
    let mut client = H2Client::handshake(Pipe {
        rx: Cursor::new(bad_bytes),
        tx: Vec::new(),
    })
    .expect("handshake");
    let _s1 = client
        .start_request("GET", "https", "localhost", "/a", &[], b"")
        .expect("s1");
    assert!(client.step().is_err());

    // 2. GOAWAY(last_stream_id=1) completes stream 1 and fails refused stream 3 without hanging,
    //    while HEADERS on an unknown stream still keep the HPACK dynamic table synchronized.
    let mut srv_enc = HpackEncoder::default();
    let mut wire = Vec::new();
    let unknown_hdrs = srv_enc.encode(&[(":status", "200"), ("x-shared-header", "synced-value")]);
    H2Frame::headers(99, unknown_hdrs, true, true)
        .write_to(&mut wire)
        .expect("unknown stream headers");
    let s1_hdrs = srv_enc.encode(&[(":status", "200"), ("x-shared-header", "synced-value")]);
    H2Frame::headers(1, s1_hdrs, true, true)
        .write_to(&mut wire)
        .expect("s1 headers");
    H2Frame::go_away(1, 0x7) // REFUSED_STREAM
        .write_to(&mut wire)
        .expect("goaway");

    let mut client = H2Client::handshake(Pipe {
        rx: Cursor::new(wire),
        tx: Vec::new(),
    })
    .expect("handshake");
    let s1 = client
        .start_request("GET", "https", "localhost", "/one", &[], b"")
        .expect("s1");
    let s3 = client
        .start_request("GET", "https", "localhost", "/three", &[], b"")
        .expect("s3");

    let ok1 = client.collect_responses(&[s1]).expect("collect s1");
    assert_eq!(ok1[&s1].status, 200);
    assert_eq!(
        ok1[&s1].headers,
        vec![("x-shared-header".into(), "synced-value".into())]
    );

    // Stream 3 was refused by GOAWAY(last_stream_id = 1) and must fail cleanly instead of hanging.
    let err3 = client.collect_responses(&[s3]).expect_err("s3 refused");
    assert_eq!(err3.kind(), std::io::ErrorKind::ConnectionReset);
}

#[test]
fn h2_client_multiplexes_interleaved_streams_continuation_and_ping_over_tcp() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("addr");

    let server = std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().expect("accept");
        let mut preface = [0_u8; 24];
        sock.read_exact(&mut preface).expect("preface");
        assert_eq!(&preface, H2_CLIENT_PREFACE);

        // Read client SETTINGS + 2 multiplexed HEADERS requests (stream 1 & stream 3).
        let f_settings = H2Frame::read_from(&mut sock).expect("client settings");
        assert_eq!(f_settings.header.frame_type, H2FrameType::Settings);
        let f_req1 = H2Frame::read_from(&mut sock).expect("req 1");
        let f_req3 = H2Frame::read_from(&mut sock).expect("req 3");
        assert_eq!(f_req1.header.stream_id, 1);
        assert_eq!(f_req3.header.stream_id, 3);

        // Server sends SETTINGS + PING + interleaved responses (stream 3 first, split HEADERS+CONTINUATION!).
        H2Frame::settings(&[(0x5, 16_384)])
            .write_to(&mut sock)
            .expect("srv settings");
        H2Frame::ping(*b"INEYPING", false)
            .write_to(&mut sock)
            .expect("srv ping");

        let mut srv_enc = HpackEncoder::default().with_huffman(true);
        let h3 = srv_enc.encode(&[(":status", "200"), ("x-stream", "three")]);
        let mid = h3.len() / 2;
        H2Frame::headers(3, h3[..mid].to_vec(), false, false)
            .write_to(&mut sock)
            .expect("h3 part1");
        H2Frame::continuation(3, h3[mid..].to_vec(), true)
            .write_to(&mut sock)
            .expect("h3 part2");

        let h1 = srv_enc.encode(&[(":status", "201"), ("x-stream", "one")]);
        H2Frame::headers(1, h1, false, true)
            .write_to(&mut sock)
            .expect("h1");

        // Interleave DATA chunks across stream 3 and stream 1.
        H2Frame::data(3, b"hello-".to_vec(), false)
            .write_to(&mut sock)
            .expect("d3a");
        H2Frame::data(1, b"first".to_vec(), true)
            .write_to(&mut sock)
            .expect("d1");
        H2Frame::data(3, b"three".to_vec(), true)
            .write_to(&mut sock)
            .expect("d3b");
        sock.flush().expect("flush");

        // Verify client sent back SETTINGS_ACK and PING_ACK (`PONG`) without closing early!
        let ack = H2Frame::read_from(&mut sock).expect("settings ack");
        assert_eq!(ack.header.frame_type, H2FrameType::Settings);
        assert_ne!(ack.header.flags & H2FrameHeader::ACK, 0);
        let pong = H2Frame::read_from(&mut sock).expect("pong");
        assert_eq!(pong.header.frame_type, H2FrameType::Ping);
        assert_ne!(pong.header.flags & H2FrameHeader::ACK, 0);
        assert_eq!(pong.payload, b"INEYPING");
        // Wait for client to close gracefully after reading all DATA chunks.
        let mut drain = [0_u8; 64];
        while sock.read(&mut drain).unwrap_or(0) > 0 {}
    });

    let stream = TcpStream::connect(addr).expect("connect");
    let mut client = H2Client::handshake(stream).expect("h2 handshake");
    let s1 = client
        .start_request("GET", "https", "localhost", "/one", &[], b"")
        .expect("start s1");
    let s3 = client
        .start_request("GET", "https", "localhost", "/three", &[], b"")
        .expect("start s3");
    assert_eq!((s1, s3), (1, 3));

    let responses = client.collect_responses(&[s1, s3]).expect("collect mux");
    drop(client);
    assert_eq!(responses[&1].status, 201);
    assert_eq!(responses[&1].body, b"first");
    assert_eq!(responses[&3].status, 200);
    assert_eq!(responses[&3].body, b"hello-three");
    server.join().expect("server join");
}
