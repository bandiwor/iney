//! Lightweight zero-dependency XDG Desktop Portal settings query (`org.freedesktop.portal.Settings`)
//! over the session D-Bus Unix socket (SASL EXTERNAL, zero `zbus`/`glib`/subprocess overhead).

use std::env;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use crate::{ColorScheme, SystemPreferences};

/// Queries XDG Desktop Portal for `color-scheme`, `contrast`, and `reduced-motion` over a single
/// D-Bus session socket + pipelined `ReadOne` calls (1 handshake instead of 3).
/// Gracefully returns defaults if no session bus or portal is available (e.g. headless CI).
pub fn query_system_preferences() -> SystemPreferences {
    let mut prefs = SystemPreferences::default();
    let Some((scheme, contrast, reduced)) = read_portal_appearance() else {
        return prefs;
    };

    if let Some(scheme) = scheme {
        // XDG portal spec: 0 = no preference, 1 = prefer dark, 2 = prefer light.
        prefs.color_scheme = match scheme {
            2 => ColorScheme::Light,
            _ => ColorScheme::Dark,
        };
    }
    if let Some(contrast) = contrast {
        // XDG portal spec: 0 = normal, 1 = high contrast.
        prefs.high_contrast = contrast == 1;
    }
    if let Some(reduced) = reduced {
        prefs.reduced_motion = reduced == 1;
    }

    prefs
}

fn session_bus_path() -> Option<String> {
    let addr = env::var("DBUS_SESSION_BUS_ADDRESS").ok()?;
    for part in addr.split(';') {
        if let Some(rest) = part.strip_prefix("unix:") {
            for kv in rest.split(',') {
                if let Some(path) = kv.strip_prefix("path=") {
                    return Some(path.to_owned());
                }
            }
        }
    }
    None
}

fn read_portal_appearance() -> Option<(Option<u32>, Option<u32>, Option<u32>)> {
    let path = session_bus_path()?;
    let mut stream = UnixStream::connect(path).ok()?;
    let timeout = Some(Duration::from_millis(80));
    stream.set_read_timeout(timeout).ok()?;
    stream.set_write_timeout(timeout).ok()?;

    // 1. D-Bus SASL EXTERNAL auth handshake (once for all keys).
    // SAFETY: geteuid has no preconditions and always succeeds.
    let uid = unsafe { libc::geteuid() };
    let mut uid_hex = String::new();
    for b in uid.to_string().as_bytes() {
        use std::fmt::Write as _;
        let _ = write!(uid_hex, "{b:02x}");
    }
    let auth = format!("\0AUTH EXTERNAL {uid_hex}\r\n");
    stream.write_all(auth.as_bytes()).ok()?;

    let mut line_buf = [0_u8; 256];
    let n = stream.read(&mut line_buf).ok()?;
    if !line_buf[..n].starts_with(b"OK ") {
        return None;
    }
    stream.write_all(b"BEGIN\r\n").ok()?;

    // 2. Call org.freedesktop.DBus.Hello (serial 1).
    let hello = build_dbus_call(
        1,
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "Hello",
        "org.freedesktop.DBus",
        None,
        &[],
    );
    stream.write_all(&hello).ok()?;
    let _ = read_dbus_reply(&mut stream, 1)?;

    // 3. Pipeline all three `ReadOne` requests over the same socket in one batch.
    let keys = ["color-scheme", "contrast", "reduced-motion"];
    let mut batch = Vec::with_capacity(512);
    let mut body = Vec::with_capacity(64);
    for (i, key) in keys.iter().enumerate() {
        body.clear();
        write_dbus_string(&mut body, "org.freedesktop.appearance");
        write_dbus_string(&mut body, key);
        let call = build_dbus_call(
            (i as u32) + 2,
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.Settings",
            "ReadOne",
            "org.freedesktop.portal.Desktop",
            Some("ss"),
            &body,
        );
        batch.extend_from_slice(&call);
    }
    stream.write_all(&batch).ok()?;

    // Collect replies for serials 2, 3, 4 (arriving in any order, ignoring bus signals).
    let mut results: [Option<u32>; 3] = [None; 3];
    let mut received = [false; 3];
    let mut remaining = 3_usize;
    for _ in 0..16 {
        if remaining == 0 {
            break;
        }
        let Some((reply_serial, msg_type, reply_body)) = read_next_dbus_msg(&mut stream) else {
            break;
        };
        if (2..=4).contains(&reply_serial) {
            let idx = (reply_serial - 2) as usize;
            if !received[idx] {
                received[idx] = true;
                remaining -= 1;
                if msg_type == 2 {
                    results[idx] = parse_dbus_variant_u32(&reply_body);
                }
            }
        }
    }
    Some((results[0], results[1], results[2]))
}

fn read_next_dbus_msg(stream: &mut UnixStream) -> Option<(u32, u8, Vec<u8>)> {
    let mut fixed = [0_u8; 16];
    stream.read_exact(&mut fixed).ok()?;
    let msg_type = fixed[1];
    let body_len = u32::from_le_bytes([fixed[4], fixed[5], fixed[6], fixed[7]]) as usize;
    let fields_len = u32::from_le_bytes([fixed[12], fixed[13], fixed[14], fixed[15]]) as usize;
    let padded_fields = (fields_len + 7) & !7;
    if padded_fields > 65_536 || body_len > 65_536 {
        return None;
    }
    let mut fields = vec![0_u8; padded_fields];
    stream.read_exact(&mut fields).ok()?;
    let mut body = vec![0_u8; body_len];
    stream.read_exact(&mut body).ok()?;
    let reply_serial = extract_reply_serial(&fields[..fields_len]).unwrap_or(0);
    Some((reply_serial, msg_type, body))
}

fn pad_to(buf: &mut Vec<u8>, align: usize) {
    let rem = buf.len() % align;
    if rem != 0 {
        buf.resize(buf.len() + (align - rem), 0);
    }
}

fn write_dbus_string(buf: &mut Vec<u8>, s: &str) {
    pad_to(buf, 4);
    buf.extend_from_slice(&(s.len() as u32).to_le_bytes());
    buf.extend_from_slice(s.as_bytes());
    buf.push(0);
}

fn write_dbus_signature(buf: &mut Vec<u8>, sig: &str) {
    buf.push(sig.len() as u8);
    buf.extend_from_slice(sig.as_bytes());
    buf.push(0);
}

fn write_header_field_string(fields: &mut Vec<u8>, code: u8, sig: &str, value: &str) {
    pad_to(fields, 8);
    fields.push(code);
    write_dbus_signature(fields, sig);
    if sig == "g" {
        write_dbus_signature(fields, value);
    } else {
        write_dbus_string(fields, value);
    }
}

fn build_dbus_call(
    serial: u32,
    path: &str,
    interface: &str,
    member: &str,
    dest: &str,
    signature: Option<&str>,
    body: &[u8],
) -> Vec<u8> {
    let mut fields = Vec::new();
    write_header_field_string(&mut fields, 1, "o", path);
    write_header_field_string(&mut fields, 2, "s", interface);
    write_header_field_string(&mut fields, 3, "s", member);
    write_header_field_string(&mut fields, 6, "s", dest);
    if let Some(sig) = signature {
        write_header_field_string(&mut fields, 8, "g", sig);
    }

    let mut msg = Vec::with_capacity(16 + fields.len() + body.len());
    msg.push(b'l'); // little-endian
    msg.push(1); // METHOD_CALL
    msg.push(0); // flags
    msg.push(1); // protocol version
    msg.extend_from_slice(&(body.len() as u32).to_le_bytes());
    msg.extend_from_slice(&serial.to_le_bytes());
    msg.extend_from_slice(&(fields.len() as u32).to_le_bytes());
    msg.extend_from_slice(&fields);
    pad_to(&mut msg, 8);
    msg.extend_from_slice(body);
    msg
}

fn read_dbus_reply(stream: &mut UnixStream, expected_reply_serial: u32) -> Option<Vec<u8>> {
    for _ in 0..8 {
        let mut fixed = [0_u8; 16];
        stream.read_exact(&mut fixed).ok()?;
        let msg_type = fixed[1];
        let body_len = u32::from_le_bytes([fixed[4], fixed[5], fixed[6], fixed[7]]) as usize;
        let fields_len = u32::from_le_bytes([fixed[12], fixed[13], fixed[14], fixed[15]]) as usize;
        let padded_fields = (fields_len + 7) & !7;
        if padded_fields > 65_536 || body_len > 65_536 {
            return None;
        }
        let mut fields = vec![0_u8; padded_fields];
        stream.read_exact(&mut fields).ok()?;
        let mut body = vec![0_u8; body_len];
        stream.read_exact(&mut body).ok()?;

        // Check REPLY_SERIAL header field (code 5, signature "u").
        let reply_serial = extract_reply_serial(&fields[..fields_len]);
        if reply_serial == Some(expected_reply_serial) {
            // msg_type 2 == METHOD_RETURN, 3 == ERROR
            return if msg_type == 2 { Some(body) } else { None };
        }
    }
    None
}

fn extract_reply_serial(fields: &[u8]) -> Option<u32> {
    let mut pos = 0;
    while pos < fields.len() {
        pos = (pos + 7) & !7;
        if pos >= fields.len() {
            break;
        }
        let code = fields[pos];
        pos += 1;
        let sig_len = *fields.get(pos)? as usize;
        pos += 1;
        let sig = std::str::from_utf8(fields.get(pos..pos + sig_len)?).ok()?;
        pos += sig_len + 1; // + NUL

        match sig {
            "u" => {
                pos = (pos + 3) & !3;
                let v = u32::from_le_bytes(fields.get(pos..pos + 4)?.try_into().ok()?);
                pos += 4;
                if code == 5 {
                    return Some(v);
                }
            }
            "s" | "o" => {
                pos = (pos + 3) & !3;
                let len = u32::from_le_bytes(fields.get(pos..pos + 4)?.try_into().ok()?) as usize;
                pos += 4 + len + 1;
            }
            "g" => {
                let len = *fields.get(pos)? as usize;
                pos += 1 + len + 1;
            }
            _ => return None,
        }
    }
    None
}

fn parse_dbus_variant_u32(body: &[u8]) -> Option<u32> {
    let mut pos = 0;
    for _ in 0..3 {
        let sig_len = *body.get(pos)? as usize;
        pos += 1;
        let sig = std::str::from_utf8(body.get(pos..pos + sig_len)?).ok()?;
        pos += sig_len + 1;
        if sig == "u" {
            pos = (pos + 3) & !3;
            let bytes: [u8; 4] = body.get(pos..pos + 4)?.try_into().ok()?;
            return Some(u32::from_le_bytes(bytes));
        }
        if sig != "v" {
            return None;
        }
    }
    None
}
