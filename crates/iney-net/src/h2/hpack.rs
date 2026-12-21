//! RFC 7541 HPACK static + dynamic table encoder and decoder.

use std::collections::VecDeque;
use std::io;

use super::huffman::{hpack_huffman_decode, hpack_huffman_encode};

/// Default RFC 7541 HPACK dynamic table byte capacity.
pub const HPACK_DEFAULT_TABLE_SIZE: usize = 4096;

/// Complete 61-entry RFC 7541 Appendix A static table (1-based index = slice index + 1).
const HPACK_STATIC_TABLE: [(&str, &str); 61] = [
    (":authority", ""),
    (":method", "GET"),
    (":method", "POST"),
    (":path", "/"),
    (":path", "/index.html"),
    (":scheme", "http"),
    (":scheme", "https"),
    (":status", "200"),
    (":status", "204"),
    (":status", "206"),
    (":status", "304"),
    (":status", "400"),
    (":status", "404"),
    (":status", "500"),
    ("accept-charset", ""),
    ("accept-encoding", "gzip, deflate"),
    ("accept-language", ""),
    ("accept-ranges", ""),
    ("accept", ""),
    ("access-control-allow-origin", ""),
    ("age", ""),
    ("allow", ""),
    ("authorization", ""),
    ("cache-control", ""),
    ("content-disposition", ""),
    ("content-encoding", ""),
    ("content-language", ""),
    ("content-length", ""),
    ("content-location", ""),
    ("content-range", ""),
    ("content-type", ""),
    ("cookie", ""),
    ("date", ""),
    ("etag", ""),
    ("expect", ""),
    ("expires", ""),
    ("from", ""),
    ("host", ""),
    ("if-match", ""),
    ("if-modified-since", ""),
    ("if-none-match", ""),
    ("if-range", ""),
    ("if-unmodified-since", ""),
    ("last-modified", ""),
    ("link", ""),
    ("location", ""),
    ("max-forwards", ""),
    ("proxy-authenticate", ""),
    ("proxy-authorization", ""),
    ("range", ""),
    ("referer", ""),
    ("refresh", ""),
    ("retry-after", ""),
    ("server", ""),
    ("set-cookie", ""),
    ("strict-transport-security", ""),
    ("transfer-encoding", ""),
    ("user-agent", ""),
    ("vary", ""),
    ("via", ""),
    ("www-authenticate", ""),
];

#[derive(Debug, Clone)]
struct DynamicTable {
    entries: VecDeque<(String, String)>,
    current_size: usize,
    max_size: usize,
}

impl DynamicTable {
    fn new(max_size: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            current_size: 0,
            max_size,
        }
    }

    fn set_max_size(&mut self, max_size: usize) {
        self.max_size = max_size;
        self.evict();
    }

    fn insert(&mut self, name: String, value: String) {
        let entry_size = name.len() + value.len() + 32;
        if entry_size > self.max_size {
            self.entries.clear();
            self.current_size = 0;
            return;
        }
        self.current_size += entry_size;
        self.entries.push_front((name, value));
        self.evict();
    }

    fn evict(&mut self) {
        while self.current_size > self.max_size {
            if let Some((n, v)) = self.entries.pop_back() {
                self.current_size = self.current_size.saturating_sub(n.len() + v.len() + 32);
            } else {
                self.current_size = 0;
                break;
            }
        }
    }

    fn get(&self, one_based_index: usize) -> Option<(&str, &str)> {
        if one_based_index == 0 {
            return None;
        }
        if one_based_index <= HPACK_STATIC_TABLE.len() {
            return Some(HPACK_STATIC_TABLE[one_based_index - 1]);
        }
        let dyn_idx = one_based_index - HPACK_STATIC_TABLE.len() - 1;
        self.entries
            .get(dyn_idx)
            .map(|(k, v)| (k.as_str(), v.as_str()))
    }

    fn find(&self, name: &str, value: &str) -> (Option<usize>, Option<usize>) {
        let mut name_only = None;
        for (i, &(sk, sv)) in HPACK_STATIC_TABLE.iter().enumerate() {
            if sk == name {
                if sv == value {
                    return (Some(i + 1), Some(i + 1));
                }
                if name_only.is_none() {
                    name_only = Some(i + 1);
                }
            }
        }
        for (i, (dk, dv)) in self.entries.iter().enumerate() {
            if dk == name {
                let idx = HPACK_STATIC_TABLE.len() + 1 + i;
                if dv == value {
                    return (Some(idx), Some(idx));
                }
                if name_only.is_none() {
                    name_only = Some(idx);
                }
            }
        }
        (None, name_only)
    }
}

const NO_PENDING_SIZE_UPDATE: usize = usize::MAX;

/// Stateful RFC 7541 HPACK encoder with static + dynamic header table compression.
#[derive(Debug, Clone)]
pub struct HpackEncoder {
    table: DynamicTable,
    /// Pending RFC 7541 §4.2 dynamic table size updates (`usize::MAX` = none pending; `16 B` vs `24 B`).
    pending_min_table_size: usize,
    pending_final_table_size: usize,
    use_huffman: bool,
}

const _: () = {
    assert!(size_of::<HpackEncoder>() == size_of::<DynamicTable>() + 24);
};

impl Default for HpackEncoder {
    fn default() -> Self {
        Self::new(HPACK_DEFAULT_TABLE_SIZE)
    }
}

impl HpackEncoder {
    #[must_use]
    pub fn new(max_table_size: usize) -> Self {
        Self {
            table: DynamicTable::new(max_table_size),
            pending_min_table_size: NO_PENDING_SIZE_UPDATE,
            pending_final_table_size: NO_PENDING_SIZE_UPDATE,
            use_huffman: false,
        }
    }

    #[must_use]
    pub const fn with_huffman(mut self, enabled: bool) -> Self {
        self.use_huffman = enabled;
        self
    }

    /// Updates the encoder's dynamic table capacity and schedules the required RFC 7541 §6.3
    /// dynamic table size update(s) at the start of the next encoded header block.
    pub fn set_max_table_size(&mut self, max_size: usize) {
        let clamped = max_size.min(NO_PENDING_SIZE_UPDATE - 1);
        let has_pending = self.pending_final_table_size != NO_PENDING_SIZE_UPDATE;
        if self.table.max_size == clamped && !has_pending {
            return;
        }
        self.table.set_max_size(clamped);
        if has_pending {
            self.pending_min_table_size = self.pending_min_table_size.min(clamped);
            self.pending_final_table_size = clamped;
        } else {
            self.pending_min_table_size = clamped;
            self.pending_final_table_size = clamped;
        }
    }

    /// Encodes a slice of `(name, value)` header pairs into an HPACK header block fragment.
    pub fn encode(&mut self, headers: &[(&str, &str)]) -> Vec<u8> {
        let mut out = Vec::with_capacity(headers.len() * 24);
        if self.pending_final_table_size != NO_PENDING_SIZE_UPDATE {
            let min_size = self.pending_min_table_size;
            let final_size = self.pending_final_table_size;
            self.pending_min_table_size = NO_PENDING_SIZE_UPDATE;
            self.pending_final_table_size = NO_PENDING_SIZE_UPDATE;
            if min_size < final_size {
                hpack_encode_int(&mut out, 5, 0x20, min_size);
            }
            hpack_encode_int(&mut out, 5, 0x20, final_size);
        }
        for &(name, value) in headers {
            let sensitive = matches!(name, "authorization" | "cookie" | "proxy-authorization");
            let (exact, name_match) = self.table.find(name, value);
            if let Some(idx) = exact {
                hpack_encode_int(&mut out, 7, 0x80, idx);
            } else if sensitive {
                // Literal Header Field Never Indexed (`0001xxxx`).
                if let Some(nidx) = name_match {
                    hpack_encode_int(&mut out, 4, 0x10, nidx);
                } else {
                    out.push(0x10);
                    self.encode_str(&mut out, name.as_bytes());
                }
                self.encode_str(&mut out, value.as_bytes());
            } else {
                // Literal Header Field with Incremental Indexing (`01xxxxxx`).
                if let Some(nidx) = name_match {
                    hpack_encode_int(&mut out, 6, 0x40, nidx);
                } else {
                    out.push(0x40);
                    self.encode_str(&mut out, name.as_bytes());
                }
                self.encode_str(&mut out, value.as_bytes());
                self.table.insert(name.to_owned(), value.to_owned());
            }
        }
        out
    }

    fn encode_str(&self, out: &mut Vec<u8>, bytes: &[u8]) {
        if self.use_huffman {
            let huff = hpack_huffman_encode(bytes);
            if huff.len() < bytes.len() {
                hpack_encode_int(out, 7, 0x80, huff.len());
                out.extend_from_slice(&huff);
                return;
            }
        }
        hpack_encode_int(out, 7, 0x00, bytes.len());
        out.extend_from_slice(bytes);
    }
}

/// Stateful RFC 7541 HPACK decoder supporting static + dynamic tables and Huffman strings.
#[derive(Debug, Clone)]
pub struct HpackDecoder {
    table: DynamicTable,
    max_allowed_table_size: usize,
}

impl Default for HpackDecoder {
    fn default() -> Self {
        Self::new(HPACK_DEFAULT_TABLE_SIZE)
    }
}

impl HpackDecoder {
    #[must_use]
    pub fn new(max_table_size: usize) -> Self {
        Self {
            table: DynamicTable::new(max_table_size),
            max_allowed_table_size: max_table_size,
        }
    }

    /// Decodes a complete HPACK header block fragment into `(name, value)` pairs.
    pub fn decode(&mut self, block: &[u8]) -> io::Result<Vec<(String, String)>> {
        let mut out = Vec::new();
        let mut pos = 0_usize;
        let mut seen_header = false;

        while pos < block.len() {
            let b = block[pos];
            if (b & 0x80) != 0 {
                // Indexed Header Field Representation (RFC 7541 §6.1)
                seen_header = true;
                let (idx, used) = hpack_decode_int(&block[pos..], 7)?;
                pos += used;
                let (k, v) = self.table.get(idx).ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("invalid HPACK index {idx}"),
                    )
                })?;
                out.push((k.to_owned(), v.to_owned()));
            } else if (b & 0xC0) == 0x40 {
                // Literal Header Field with Incremental Indexing (§6.2.1)
                seen_header = true;
                let (idx, used) = hpack_decode_int(&block[pos..], 6)?;
                pos += used;
                let name = self.resolve_name(idx, block, &mut pos)?;
                let value = decode_hpack_string(block, &mut pos)?;
                self.table.insert(name.clone(), value.clone());
                out.push((name, value));
            } else if (b & 0xE0) == 0x20 {
                // Dynamic Table Size Update (§6.3) — only permitted before any header field (§4.2).
                if seen_header {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "HPACK dynamic table size update must precede header fields",
                    ));
                }
                let (new_size, used) = hpack_decode_int(&block[pos..], 5)?;
                pos += used;
                if new_size > self.max_allowed_table_size {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "HPACK dynamic table size update exceeds limit",
                    ));
                }
                self.table.set_max_size(new_size);
            } else {
                // Literal Without Indexing (0000xxxx) or Never Indexed (0001xxxx)
                seen_header = true;
                let (idx, used) = hpack_decode_int(&block[pos..], 4)?;
                pos += used;
                let name = self.resolve_name(idx, block, &mut pos)?;
                let value = decode_hpack_string(block, &mut pos)?;
                out.push((name, value));
            }
        }
        Ok(out)
    }

    fn resolve_name(&self, idx: usize, block: &[u8], pos: &mut usize) -> io::Result<String> {
        if idx == 0 {
            decode_hpack_string(block, pos)
        } else {
            let (k, _) = self.table.get(idx).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("invalid HPACK name index {idx}"),
                )
            })?;
            Ok(k.to_owned())
        }
    }
}

fn hpack_encode_int(out: &mut Vec<u8>, prefix_bits: u8, prefix_mask: u8, value: usize) {
    let max_prefix = (1_usize << prefix_bits) - 1;
    if value < max_prefix {
        out.push(prefix_mask | (value as u8));
    } else {
        out.push(prefix_mask | (max_prefix as u8));
        let mut rem = value - max_prefix;
        while rem >= 128 {
            out.push(((rem & 0x7F) | 0x80) as u8);
            rem >>= 7;
        }
        out.push(rem as u8);
    }
}

fn hpack_decode_int(buf: &[u8], prefix_bits: u8) -> io::Result<(usize, usize)> {
    let first = *buf
        .first()
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "empty HPACK int"))?;
    let max_prefix = (1_usize << prefix_bits) - 1;
    let val = usize::from(first) & max_prefix;
    if val < max_prefix {
        return Ok((val, 1));
    }
    let mut result = max_prefix;
    let mut shift = 0_u32;
    let mut pos = 1_usize;
    loop {
        let byte = *buf
            .get(pos)
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "truncated HPACK int"))?;
        pos += 1;
        if shift >= 28 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "HPACK integer overflow",
            ));
        }
        result += usize::from(byte & 0x7F) << shift;
        if (byte & 0x80) == 0 {
            return Ok((result, pos));
        }
        shift += 7;
    }
}

fn decode_hpack_string(block: &[u8], pos: &mut usize) -> io::Result<String> {
    let first = *block
        .get(*pos)
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "truncated HPACK string"))?;
    let huffman = (first & 0x80) != 0;
    let (len, used) = hpack_decode_int(&block[*pos..], 7)?;
    *pos += used;
    let end = pos
        .checked_add(len)
        .filter(|&e| e <= block.len())
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::UnexpectedEof, "truncated HPACK string body")
        })?;
    let raw = &block[*pos..end];
    *pos = end;
    let decoded = if huffman {
        hpack_huffman_decode(raw)?
    } else {
        raw.to_vec()
    };
    String::from_utf8(decoded)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "non-UTF-8 HPACK header string"))
}

/// Encodes request headers using RFC 7541 HPACK static indices + literal without indexing.
pub fn hpack_encode_request(method: &str, scheme: &str, authority: &str, path: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(64);
    match method {
        "GET" => out.push(0x82),  // static index 2
        "POST" => out.push(0x83), // static index 3
        other => hpack_literal(&mut out, ":method", other),
    }
    match scheme {
        "http" => out.push(0x86),  // static index 6
        "https" => out.push(0x87), // static index 7
        other => hpack_literal(&mut out, ":scheme", other),
    }
    if path == "/" {
        out.push(0x84); // static index 4
    } else {
        out.push(0x04);
        hpack_encode_int(&mut out, 7, 0x00, path.len());
        out.extend_from_slice(path.as_bytes());
    }
    out.push(0x01);
    hpack_encode_int(&mut out, 7, 0x00, authority.len());
    out.extend_from_slice(authority.as_bytes());
    out
}

fn hpack_literal(out: &mut Vec<u8>, name: &str, value: &str) {
    out.push(0x00);
    hpack_encode_int(out, 7, 0x00, name.len());
    out.extend_from_slice(name.as_bytes());
    hpack_encode_int(out, 7, 0x00, value.len());
    out.extend_from_slice(value.as_bytes());
}
