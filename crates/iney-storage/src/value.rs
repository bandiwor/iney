//! Typed storage values plus zero-dependency JSON and CRC32-verified binary (`INYS`) codecs.

use std::collections::BTreeMap;
use std::fmt;

/// Dynamic typed value stored in [`crate::KvStore`].
#[derive(Debug, Clone, PartialEq)]
pub enum StorageValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Bytes(Vec<u8>),
    List(Vec<Self>),
    Map(BTreeMap<String, Self>),
}

impl StorageValue {
    pub const fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(v) => Some(*v),
            _ => None,
        }
    }

    pub const fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(v) => Some(*v),
            _ => None,
        }
    }

    pub const fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Float(v) => Some(*v),
            Self::Int(v) => Some(*v as f64),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Bytes(b) => Some(b.as_slice()),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[Self]> {
        match self {
            Self::List(v) => Some(v.as_slice()),
            _ => None,
        }
    }

    pub const fn as_map(&self) -> Option<&BTreeMap<String, Self>> {
        match self {
            Self::Map(m) => Some(m),
            _ => None,
        }
    }
}

/// Conversion trait for strongly-typed `KvStore::get<T>` / `persisted_signal<T>`.
pub trait StorageCodec: Sized {
    fn to_storage(&self) -> StorageValue;
    fn from_storage(value: &StorageValue) -> Option<Self>;
}

impl StorageCodec for StorageValue {
    fn to_storage(&self) -> StorageValue {
        self.clone()
    }
    fn from_storage(value: &StorageValue) -> Option<Self> {
        Some(value.clone())
    }
}

impl StorageCodec for bool {
    fn to_storage(&self) -> StorageValue {
        StorageValue::Bool(*self)
    }
    fn from_storage(value: &StorageValue) -> Option<Self> {
        value.as_bool()
    }
}

impl StorageCodec for i32 {
    fn to_storage(&self) -> StorageValue {
        StorageValue::Int(i64::from(*self))
    }
    fn from_storage(value: &StorageValue) -> Option<Self> {
        i32::try_from(value.as_i64()?).ok()
    }
}

impl StorageCodec for i64 {
    fn to_storage(&self) -> StorageValue {
        StorageValue::Int(*self)
    }
    fn from_storage(value: &StorageValue) -> Option<Self> {
        value.as_i64()
    }
}

impl StorageCodec for u32 {
    fn to_storage(&self) -> StorageValue {
        StorageValue::Int(i64::from(*self))
    }
    fn from_storage(value: &StorageValue) -> Option<Self> {
        u32::try_from(value.as_i64()?).ok()
    }
}

impl StorageCodec for u64 {
    fn to_storage(&self) -> StorageValue {
        StorageValue::Int(*self as i64)
    }
    fn from_storage(value: &StorageValue) -> Option<Self> {
        value.as_i64().map(|v| v as u64)
    }
}

impl StorageCodec for usize {
    fn to_storage(&self) -> StorageValue {
        StorageValue::Int(*self as i64)
    }
    fn from_storage(value: &StorageValue) -> Option<Self> {
        usize::try_from(value.as_i64()?).ok()
    }
}

impl StorageCodec for f32 {
    fn to_storage(&self) -> StorageValue {
        StorageValue::Float(f64::from(*self))
    }
    fn from_storage(value: &StorageValue) -> Option<Self> {
        value.as_f64().map(|v| v as f32)
    }
}

impl StorageCodec for f64 {
    fn to_storage(&self) -> StorageValue {
        StorageValue::Float(*self)
    }
    fn from_storage(value: &StorageValue) -> Option<Self> {
        value.as_f64()
    }
}

impl StorageCodec for String {
    fn to_storage(&self) -> StorageValue {
        StorageValue::Str(self.clone())
    }
    fn from_storage(value: &StorageValue) -> Option<Self> {
        value.as_str().map(ToOwned::to_owned)
    }
}

impl StorageCodec for Vec<u8> {
    fn to_storage(&self) -> StorageValue {
        StorageValue::Bytes(self.clone())
    }
    fn from_storage(value: &StorageValue) -> Option<Self> {
        value.as_bytes().map(ToOwned::to_owned)
    }
}

impl<T: StorageCodec> StorageCodec for Vec<T> {
    fn to_storage(&self) -> StorageValue {
        StorageValue::List(self.iter().map(StorageCodec::to_storage).collect())
    }
    fn from_storage(value: &StorageValue) -> Option<Self> {
        let list = value.as_list()?;
        list.iter().map(T::from_storage).collect()
    }
}

impl<T: StorageCodec> StorageCodec for Option<T> {
    fn to_storage(&self) -> StorageValue {
        self.as_ref()
            .map_or(StorageValue::Null, StorageCodec::to_storage)
    }
    fn from_storage(value: &StorageValue) -> Option<Self> {
        if matches!(value, StorageValue::Null) {
            Some(None)
        } else {
            T::from_storage(value).map(Some)
        }
    }
}

impl From<bool> for StorageValue {
    fn from(v: bool) -> Self {
        Self::Bool(v)
    }
}
impl From<i32> for StorageValue {
    fn from(v: i32) -> Self {
        Self::Int(i64::from(v))
    }
}
impl From<i64> for StorageValue {
    fn from(v: i64) -> Self {
        Self::Int(v)
    }
}
impl From<f32> for StorageValue {
    fn from(v: f32) -> Self {
        Self::Float(f64::from(v))
    }
}
impl From<f64> for StorageValue {
    fn from(v: f64) -> Self {
        Self::Float(v)
    }
}
impl From<&str> for StorageValue {
    fn from(v: &str) -> Self {
        Self::Str(v.to_owned())
    }
}
impl From<String> for StorageValue {
    fn from(v: String) -> Self {
        Self::Str(v)
    }
}
impl From<Vec<u8>> for StorageValue {
    fn from(v: Vec<u8>) -> Self {
        Self::Bytes(v)
    }
}

/// Error returned while decoding JSON or binary storage payloads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodecError {
    pub message: String,
}

impl CodecError {
    pub fn new(msg: impl Into<String>) -> Self {
        Self {
            message: msg.into(),
        }
    }
}

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CodecError {}

// ============================================================================
// 1. Compact CRC32-verified Binary Codec (`INYS` v1)
// ============================================================================

const BIN_MAGIC: &[u8; 4] = b"INYS";
const BIN_VERSION: u8 = 1;

const TAG_NULL: u8 = 0;
const TAG_BOOL: u8 = 1;
const TAG_INT: u8 = 2;
const TAG_FLOAT: u8 = 3;
const TAG_STR: u8 = 4;
const TAG_BYTES: u8 = 5;
const TAG_LIST: u8 = 6;
const TAG_MAP: u8 = 7;

/// Encodes `value` into a compact binary envelope (`INYS` + version + CRC32 + payload).
pub fn encode_binary(value: &StorageValue) -> Vec<u8> {
    let mut out = Vec::with_capacity(137);
    out.extend_from_slice(BIN_MAGIC);
    out.push(BIN_VERSION);
    out.extend_from_slice(&[0_u8; 4]);
    write_bin_value(value, &mut out);
    let checksum = crc32(&out[9..]);
    out[5..9].copy_from_slice(&checksum.to_le_bytes());
    out
}

/// Encodes a KV store envelope directly into the `INYS` binary format without cloning records.
pub(crate) fn encode_binary_kv_envelope<'a, I>(
    schema_version: u32,
    record_count: usize,
    ttl_count: usize,
    records: I,
) -> Vec<u8>
where
    I: IntoIterator<Item = (&'a str, &'a StorageValue, Option<u64>)> + Clone,
{
    const EXP_KEY: &[u8] = b"_expires_ms";
    const VER_KEY: &[u8] = b"_schema_version";
    const DATA_KEY: &[u8] = b"data";

    let mut out = Vec::with_capacity(64 + record_count * 32);
    out.extend_from_slice(BIN_MAGIC);
    out.push(BIN_VERSION);
    out.extend_from_slice(&[0_u8; 4]);

    let root_entries = if ttl_count > 0 { 3_u64 } else { 2_u64 };
    out.push(TAG_MAP);
    write_varint(root_entries, &mut out);

    if ttl_count > 0 {
        write_varint(EXP_KEY.len() as u64, &mut out);
        out.extend_from_slice(EXP_KEY);
        out.push(TAG_MAP);
        write_varint(ttl_count as u64, &mut out);
        for (k, _, exp) in records.clone() {
            if let Some(ms) = exp {
                write_varint(k.len() as u64, &mut out);
                out.extend_from_slice(k.as_bytes());
                out.push(TAG_INT);
                out.extend_from_slice(&(ms as i64).to_le_bytes());
            }
        }
    }

    write_varint(VER_KEY.len() as u64, &mut out);
    out.extend_from_slice(VER_KEY);
    out.push(TAG_INT);
    out.extend_from_slice(&i64::from(schema_version).to_le_bytes());

    write_varint(DATA_KEY.len() as u64, &mut out);
    out.extend_from_slice(DATA_KEY);
    out.push(TAG_MAP);
    write_varint(record_count as u64, &mut out);
    for (k, v, _) in records {
        write_varint(k.len() as u64, &mut out);
        out.extend_from_slice(k.as_bytes());
        write_bin_value(v, &mut out);
    }

    let checksum = crc32(&out[9..]);
    out[5..9].copy_from_slice(&checksum.to_le_bytes());
    out
}

/// Decodes and CRC32-verifies a binary `INYS` payload.
pub fn decode_binary(data: &[u8]) -> Result<StorageValue, CodecError> {
    if data.len() < 9 {
        return Err(CodecError::new("binary storage file too short"));
    }
    if &data[0..4] != BIN_MAGIC {
        return Err(CodecError::new("invalid binary storage magic header"));
    }
    if data[4] != BIN_VERSION {
        return Err(CodecError::new(format!(
            "unsupported binary storage version {}",
            data[4]
        )));
    }
    let expected_crc = u32::from_le_bytes([data[5], data[6], data[7], data[8]]);
    let payload = &data[9..];
    let actual_crc = crc32(payload);
    if actual_crc != expected_crc {
        return Err(CodecError::new("binary storage CRC32 checksum mismatch"));
    }

    let mut cursor = 0_usize;
    let val = read_bin_value(payload, &mut cursor, 0)?;
    if cursor != payload.len() {
        return Err(CodecError::new("trailing bytes in binary storage payload"));
    }
    Ok(val)
}

fn write_bin_value(val: &StorageValue, out: &mut Vec<u8>) {
    match val {
        StorageValue::Null => out.push(TAG_NULL),
        StorageValue::Bool(b) => {
            out.push(TAG_BOOL);
            out.push(u8::from(*b));
        }
        StorageValue::Int(i) => {
            out.push(TAG_INT);
            out.extend_from_slice(&i.to_le_bytes());
        }
        StorageValue::Float(f) => {
            out.push(TAG_FLOAT);
            out.extend_from_slice(&f.to_bits().to_le_bytes());
        }
        StorageValue::Str(s) => {
            out.push(TAG_STR);
            write_varint(s.len() as u64, out);
            out.extend_from_slice(s.as_bytes());
        }
        StorageValue::Bytes(b) => {
            out.push(TAG_BYTES);
            write_varint(b.len() as u64, out);
            out.extend_from_slice(b);
        }
        StorageValue::List(items) => {
            out.push(TAG_LIST);
            write_varint(items.len() as u64, out);
            for item in items {
                write_bin_value(item, out);
            }
        }
        StorageValue::Map(map) => {
            out.push(TAG_MAP);
            write_varint(map.len() as u64, out);
            for (k, v) in map {
                write_varint(k.len() as u64, out);
                out.extend_from_slice(k.as_bytes());
                write_bin_value(v, out);
            }
        }
    }
}

fn read_bin_value(data: &[u8], cur: &mut usize, depth: usize) -> Result<StorageValue, CodecError> {
    if depth > 64 {
        return Err(CodecError::new("binary storage nesting depth exceeded"));
    }
    let tag = read_u8(data, cur)?;
    match tag {
        TAG_NULL => Ok(StorageValue::Null),
        TAG_BOOL => Ok(StorageValue::Bool(read_u8(data, cur)? != 0)),
        TAG_INT => {
            let bytes = read_slice(data, cur, 8)?;
            Ok(StorageValue::Int(i64::from_le_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
            ])))
        }
        TAG_FLOAT => {
            let bytes = read_slice(data, cur, 8)?;
            Ok(StorageValue::Float(f64::from_bits(u64::from_le_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
            ]))))
        }
        TAG_STR => {
            let len = usize::try_from(read_varint(data, cur)?)
                .map_err(|_| CodecError::new("string length overflow"))?;
            let bytes = read_slice(data, cur, len)?;
            let s = std::str::from_utf8(bytes)
                .map_err(|_| CodecError::new("invalid UTF-8 in binary storage string"))?;
            Ok(StorageValue::Str(s.to_owned()))
        }
        TAG_BYTES => {
            let len = usize::try_from(read_varint(data, cur)?)
                .map_err(|_| CodecError::new("bytes length overflow"))?;
            let bytes = read_slice(data, cur, len)?;
            Ok(StorageValue::Bytes(bytes.to_vec()))
        }
        TAG_LIST => {
            let len = usize::try_from(read_varint(data, cur)?)
                .map_err(|_| CodecError::new("list length overflow"))?;
            let mut items = Vec::with_capacity(len.min(1024));
            for _ in 0..len {
                items.push(read_bin_value(data, cur, depth + 1)?);
            }
            Ok(StorageValue::List(items))
        }
        TAG_MAP => {
            let len = usize::try_from(read_varint(data, cur)?)
                .map_err(|_| CodecError::new("map length overflow"))?;
            let mut map = BTreeMap::new();
            for _ in 0..len {
                let klen = usize::try_from(read_varint(data, cur)?)
                    .map_err(|_| CodecError::new("key length overflow"))?;
                let kbytes = read_slice(data, cur, klen)?;
                let key = std::str::from_utf8(kbytes)
                    .map_err(|_| CodecError::new("invalid UTF-8 map key"))?
                    .to_owned();
                let val = read_bin_value(data, cur, depth + 1)?;
                map.insert(key, val);
            }
            Ok(StorageValue::Map(map))
        }
        other => Err(CodecError::new(format!("unknown binary tag {other}"))),
    }
}

fn read_u8(data: &[u8], cur: &mut usize) -> Result<u8, CodecError> {
    let b = *data
        .get(*cur)
        .ok_or_else(|| CodecError::new("unexpected EOF in binary storage"))?;
    *cur += 1;
    Ok(b)
}

fn read_slice<'a>(data: &'a [u8], cur: &mut usize, len: usize) -> Result<&'a [u8], CodecError> {
    let end = cur
        .checked_add(len)
        .ok_or_else(|| CodecError::new("length overflow"))?;
    let slice = data
        .get(*cur..end)
        .ok_or_else(|| CodecError::new("unexpected EOF in binary storage"))?;
    *cur = end;
    Ok(slice)
}

fn write_varint(mut v: u64, out: &mut Vec<u8>) {
    loop {
        let mut byte = (v & 0x7f) as u8;
        v >>= 7;
        if v != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if v == 0 {
            break;
        }
    }
}

fn read_varint(data: &[u8], cur: &mut usize) -> Result<u64, CodecError> {
    let mut result = 0_u64;
    let mut shift = 0_u32;
    loop {
        let b = read_u8(data, cur)?;
        result |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Ok(result);
        }
        shift += 7;
        if shift >= 64 {
            return Err(CodecError::new("varint overflow"));
        }
    }
}

const fn make_crc32_table() -> [u32; 256] {
    let mut table = [0_u32; 256];
    let mut i = 0_usize;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
}

const CRC32_TABLE: [u32; 256] = make_crc32_table();

/// Standard IEEE 802.3 CRC32 (256-entry lookup table, polynomial `0xEDB8_8320`).
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFF_u32;
    for &b in bytes {
        crc = CRC32_TABLE[((crc ^ u32::from(b)) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

// ============================================================================
// 2. Pretty Human-Readable JSON Codec (Zero Dependencies)
// ============================================================================

const BYTES_HEX_PREFIX: &str = "$iney_hex:";
const STR_ESC_PREFIX: &str = "$iney_esc:";

/// Serializes `value` into deterministic pretty-printed UTF-8 JSON.
pub fn encode_json(value: &StorageValue) -> String {
    let mut out = String::with_capacity(256);
    write_json(value, 0, &mut out);
    out.push('\n');
    out
}

/// Encodes a KV store envelope directly into pretty-printed JSON without cloning records.
pub(crate) fn encode_json_kv_envelope<'a, I>(
    schema_version: u32,
    record_count: usize,
    ttl_count: usize,
    records: I,
) -> String
where
    I: IntoIterator<Item = (&'a str, &'a StorageValue, Option<u64>)> + Clone,
{
    use std::fmt::Write as _;
    let mut out = String::with_capacity(96 + record_count * 48);
    out.push_str("{\n");
    if ttl_count > 0 {
        out.push_str("  \"_expires_ms\": {\n");
        let mut seen = 0_usize;
        for (k, _, exp) in records.clone() {
            if let Some(ms) = exp {
                out.push_str("    ");
                write_json_str(k, &mut out);
                let _ = write!(out, ": {}", ms as i64);
                seen += 1;
                if seen < ttl_count {
                    out.push(',');
                }
                out.push('\n');
            }
        }
        out.push_str("  },\n");
    }
    let _ = writeln!(out, "  \"_schema_version\": {},", i64::from(schema_version));
    if record_count == 0 {
        out.push_str("  \"data\": {}\n");
    } else {
        out.push_str("  \"data\": {\n");
        for (idx, (k, v, _)) in records.into_iter().enumerate() {
            out.push_str("    ");
            write_json_str(k, &mut out);
            out.push_str(": ");
            write_json(v, 4, &mut out);
            if idx + 1 < record_count {
                out.push(',');
            }
            out.push('\n');
        }
        out.push_str("  }\n");
    }
    out.push_str("}\n");
    out
}

/// Parses UTF-8 JSON into a [`StorageValue`].
pub fn decode_json(src: &str) -> Result<StorageValue, CodecError> {
    let mut p = JsonReader::new(src);
    p.skip_ws();
    let v = p.parse_value(0)?;
    p.skip_ws();
    if !p.is_eof() {
        return Err(CodecError::new("unexpected trailing characters in JSON"));
    }
    Ok(v)
}

fn write_json(val: &StorageValue, indent: usize, out: &mut String) {
    match val {
        StorageValue::Null => out.push_str("null"),
        StorageValue::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        StorageValue::Int(i) => {
            use std::fmt::Write as _;
            let _ = write!(out, "{i}");
        }
        StorageValue::Float(f) => {
            use std::fmt::Write as _;
            if f.is_finite() {
                let _ = write!(out, "{f:?}");
            } else {
                out.push_str("null");
            }
        }
        StorageValue::Str(s) => {
            if s.starts_with(BYTES_HEX_PREFIX) || s.starts_with(STR_ESC_PREFIX) {
                out.push('"');
                out.push_str(STR_ESC_PREFIX);
                write_json_str_body(s, out);
                out.push('"');
            } else {
                write_json_str(s, out);
            }
        }
        StorageValue::Bytes(bytes) => {
            const HEX: &[u8; 16] = b"0123456789abcdef";
            out.reserve(BYTES_HEX_PREFIX.len() + bytes.len() * 2 + 2);
            out.push('"');
            out.push_str(BYTES_HEX_PREFIX);
            for &b in bytes {
                out.push(HEX[usize::from(b >> 4)] as char);
                out.push(HEX[usize::from(b & 0x0F)] as char);
            }
            out.push('"');
        }
        StorageValue::List(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push_str("[\n");
            for (idx, item) in items.iter().enumerate() {
                push_indent(indent + 2, out);
                write_json(item, indent + 2, out);
                if idx + 1 < items.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            push_indent(indent, out);
            out.push(']');
        }
        StorageValue::Map(map) => {
            if map.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push_str("{\n");
            let total = map.len();
            for (idx, (k, v)) in map.iter().enumerate() {
                push_indent(indent + 2, out);
                write_json_str(k, out);
                out.push_str(": ");
                write_json(v, indent + 2, out);
                if idx + 1 < total {
                    out.push(',');
                }
                out.push('\n');
            }
            push_indent(indent, out);
            out.push('}');
        }
    }
}

fn push_indent(mut n: usize, out: &mut String) {
    const SPACES: &str = "                                ";
    while n > 0 {
        let take = n.min(SPACES.len());
        out.push_str(&SPACES[..take]);
        n -= take;
    }
}

fn write_json_str(s: &str, out: &mut String) {
    out.push('"');
    write_json_str_body(s, out);
    out.push('"');
}

fn write_json_str_body(s: &str, out: &mut String) {
    use std::fmt::Write as _;
    let bytes = s.as_bytes();
    let mut start = 0_usize;
    for (i, &b) in bytes.iter().enumerate() {
        let esc = match b {
            b'"' => "\\\"",
            b'\\' => "\\\\",
            b'\n' => "\\n",
            b'\r' => "\\r",
            b'\t' => "\\t",
            0x00..=0x1F => {
                if start < i {
                    out.push_str(&s[start..i]);
                }
                let _ = write!(out, "\\u{b:04x}");
                start = i + 1;
                continue;
            }
            _ => continue,
        };
        if start < i {
            out.push_str(&s[start..i]);
        }
        out.push_str(esc);
        start = i + 1;
    }
    if start < bytes.len() {
        out.push_str(&s[start..]);
    }
}

struct JsonReader<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> JsonReader<'a> {
    const fn new(src: &'a str) -> Self {
        Self { src, pos: 0 }
    }

    const fn is_eof(&self) -> bool {
        self.pos >= self.src.len()
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn skip_ws(&mut self) {
        if self.pos == 0 && self.src.starts_with('\u{FEFF}') {
            self.pos += '\u{FEFF}'.len_utf8();
        }
        let bytes = self.src.as_bytes();
        while let Some(&b) = bytes.get(self.pos) {
            if matches!(b, b' ' | b'\t' | b'\n' | b'\r') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn parse_value(&mut self, depth: usize) -> Result<StorageValue, CodecError> {
        if depth > 64 {
            return Err(CodecError::new("JSON nesting depth exceeded"));
        }
        self.skip_ws();
        match self.peek() {
            Some('n') => {
                if self.rest().starts_with("null") {
                    self.pos += 4;
                    Ok(StorageValue::Null)
                } else {
                    Err(CodecError::new("expected `null`"))
                }
            }
            Some('t') => {
                if self.rest().starts_with("true") {
                    self.pos += 4;
                    Ok(StorageValue::Bool(true))
                } else {
                    Err(CodecError::new("expected `true`"))
                }
            }
            Some('f') => {
                if self.rest().starts_with("false") {
                    self.pos += 5;
                    Ok(StorageValue::Bool(false))
                } else {
                    Err(CodecError::new("expected `false`"))
                }
            }
            Some('"') => {
                let s = self.parse_string()?;
                if let Some(unescaped) = s.strip_prefix(STR_ESC_PREFIX) {
                    return Ok(StorageValue::Str(unescaped.to_owned()));
                }
                if let Some(hex) = s.strip_prefix(BYTES_HEX_PREFIX)
                    && let Some(bytes) = decode_hex_bytes(hex)
                {
                    return Ok(StorageValue::Bytes(bytes));
                }
                Ok(StorageValue::Str(s))
            }
            Some('[') => self.parse_array(depth + 1),
            Some('{') => self.parse_object(depth + 1),
            Some(c) if c == '-' || c.is_ascii_digit() => self.parse_number(),
            _ => Err(CodecError::new("unexpected token in JSON")),
        }
    }

    fn parse_array(&mut self, depth: usize) -> Result<StorageValue, CodecError> {
        self.bump();
        self.skip_ws();
        let mut items = Vec::new();
        if self.peek() == Some(']') {
            self.bump();
            return Ok(StorageValue::List(items));
        }
        loop {
            items.push(self.parse_value(depth)?);
            self.skip_ws();
            match self.bump() {
                Some(',') => self.skip_ws(),
                Some(']') => return Ok(StorageValue::List(items)),
                _ => return Err(CodecError::new("expected ',' or ']' in JSON array")),
            }
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<StorageValue, CodecError> {
        self.bump();
        self.skip_ws();
        let mut map = BTreeMap::new();
        if self.peek() == Some('}') {
            self.bump();
            return Ok(StorageValue::Map(map));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.bump() != Some(':') {
                return Err(CodecError::new("expected ':' in JSON object"));
            }
            let val = self.parse_value(depth)?;
            map.insert(key, val);
            self.skip_ws();
            match self.bump() {
                Some(',') => self.skip_ws(),
                Some('}') => return Ok(StorageValue::Map(map)),
                _ => return Err(CodecError::new("expected ',' or '}' in JSON object")),
            }
        }
    }

    fn parse_number(&mut self) -> Result<StorageValue, CodecError> {
        let start = self.pos;
        if self.peek() == Some('-') {
            self.bump();
        }
        let mut is_float = false;
        while let Some(ch) = self.peek() {
            if ch.is_ascii_digit() {
                self.bump();
            } else if matches!(ch, '.' | 'e' | 'E' | '+' | '-') {
                is_float = true;
                self.bump();
            } else {
                break;
            }
        }
        let raw = &self.src[start..self.pos];
        if !is_float && let Ok(i) = raw.parse::<i64>() {
            return Ok(StorageValue::Int(i));
        }
        let f = raw
            .parse::<f64>()
            .map_err(|_| CodecError::new(format!("invalid JSON number `{raw}`")))?;
        Ok(StorageValue::Float(f))
    }

    fn parse_string(&mut self) -> Result<String, CodecError> {
        let bytes = self.src.as_bytes();
        if bytes.get(self.pos) != Some(&b'"') {
            return Err(CodecError::new("expected '\"'"));
        }
        self.pos += 1;
        let mut chunk_start = self.pos;
        let mut out: Option<String> = None;

        while self.pos < bytes.len() {
            match bytes[self.pos] {
                b'"' => {
                    let tail = &self.src[chunk_start..self.pos];
                    self.pos += 1;
                    return Ok(match out {
                        None => tail.to_owned(),
                        Some(mut buf) => {
                            buf.push_str(tail);
                            buf
                        }
                    });
                }
                b'\\' => {
                    let buf = out.get_or_insert_with(String::new);
                    if chunk_start < self.pos {
                        buf.push_str(&self.src[chunk_start..self.pos]);
                    }
                    self.pos += 1;
                    match self.bump() {
                        Some('"') => buf.push('"'),
                        Some('\\') => buf.push('\\'),
                        Some('/') => buf.push('/'),
                        Some('b') => buf.push('\u{0008}'),
                        Some('f') => buf.push('\u{000C}'),
                        Some('n') => buf.push('\n'),
                        Some('r') => buf.push('\r'),
                        Some('t') => buf.push('\t'),
                        Some('u') => {
                            let code = self.read_hex4()?;
                            if (0xD800..=0xDBFF).contains(&code) {
                                if self.bump() != Some('\\') || self.bump() != Some('u') {
                                    return Err(CodecError::new("expected low surrogate"));
                                }
                                let low = self.read_hex4()?;
                                let scalar = 0x1_0000
                                    + ((u32::from(code) - 0xD800) << 10)
                                    + (u32::from(low) - 0xDC00);
                                buf.push(
                                    char::from_u32(scalar)
                                        .ok_or_else(|| CodecError::new("invalid surrogate pair"))?,
                                );
                            } else {
                                buf.push(
                                    char::from_u32(u32::from(code))
                                        .ok_or_else(|| CodecError::new("invalid \\uXXXX scalar"))?,
                                );
                            }
                        }
                        _ => return Err(CodecError::new("invalid escape in JSON string")),
                    }
                    chunk_start = self.pos;
                }
                _ => self.pos += 1,
            }
        }
        Err(CodecError::new("unterminated JSON string"))
    }

    fn read_hex4(&mut self) -> Result<u16, CodecError> {
        let mut val = 0_u16;
        for _ in 0..4 {
            let ch = self
                .bump()
                .ok_or_else(|| CodecError::new("truncated \\uXXXX"))?;
            let d = ch
                .to_digit(16)
                .ok_or_else(|| CodecError::new("invalid hex digit"))?;
            val = (val << 4) | (d as u16);
        }
        Ok(val)
    }
}

#[inline]
const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn decode_hex_bytes(hex: &str) -> Option<Vec<u8>> {
    let bytes = hex.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for &[h, l] in bytes.as_chunks::<2>().0 {
        let hi = hex_nibble(h)?;
        let lo = hex_nibble(l)?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}
