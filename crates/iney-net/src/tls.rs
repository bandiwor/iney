//! Strictly modern **TLS 1.3** transport powered by pure-Rust `rustls` + `webpki-roots`
//! (zero OpenSSL, zero legacy TLS 1.0/1.1/1.2 fallback).

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use rustls::crypto::CryptoProvider;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};

use crate::url::Url;

type CachedTlsConfigs = Mutex<Vec<(Vec<Vec<u8>>, Arc<ClientConfig>)>>;

fn shared_roots() -> &'static Arc<RootCertStore> {
    static ROOTS: OnceLock<Arc<RootCertStore>> = OnceLock::new();
    ROOTS.get_or_init(|| {
        Arc::new(RootCertStore::from_iter(
            webpki_roots::TLS_SERVER_ROOTS.iter().cloned(),
        ))
    })
}

fn shared_provider() -> &'static Arc<CryptoProvider> {
    static PROVIDER: OnceLock<Arc<CryptoProvider>> = OnceLock::new();
    PROVIDER.get_or_init(|| {
        #[allow(deprecated)]
        Arc::new(rustls::crypto::ring::default_provider())
    })
}

/// Returns a cached shared `rustls::ClientConfig` enforcing **TLS 1.3** only with Mozilla CA roots
/// and optional ALPN protocol list (e.g. `h2`, `http/1.1`), enabling TLS 1.3 session resumption.
pub fn tls13_client_config(alpn: &[&[u8]]) -> io::Result<Arc<ClientConfig>> {
    static CACHE: OnceLock<CachedTlsConfigs> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(Vec::new()));

    if let Ok(guard) = cache.lock()
        && let Some((_, existing)) = guard.iter().find(|(k, _)| {
            k.len() == alpn.len() && k.iter().zip(alpn.iter()).all(|(a, b)| a.as_slice() == *b)
        })
    {
        return Ok(Arc::clone(existing));
    }

    let mut cfg = ClientConfig::builder_with_provider(Arc::clone(shared_provider()))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| io::Error::other(format!("rustls TLS 1.3 config: {e}")))?
        .with_root_certificates(Arc::clone(shared_roots()))
        .with_no_client_auth();
    let key: Vec<Vec<u8>> = alpn.iter().map(|p| p.to_vec()).collect();
    cfg.alpn_protocols.clone_from(&key);
    let arc = Arc::new(cfg);

    if let Ok(mut guard) = cache.lock() {
        if let Some((_, existing)) = guard.iter().find(|(k, _)| *k == key) {
            return Ok(Arc::clone(existing));
        }
        guard.push((key, Arc::clone(&arc)));
    }
    Ok(arc)
}

/// Unified plaintext TCP or TLS 1.3 network stream.
pub enum NetStream {
    Plain(TcpStream),
    Tls(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl std::fmt::Debug for NetStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Plain(_) => f.write_str("NetStream::Plain"),
            Self::Tls(_) => f.write_str("NetStream::Tls13"),
        }
    }
}

impl NetStream {
    /// Connects to `url` with read/write timeouts and performs a TLS 1.3 handshake if `https`/`wss`.
    pub fn connect(url: &Url, timeout: Duration, alpn: &[&[u8]]) -> io::Result<Self> {
        let tcp = TcpStream::connect(url.socket_addr_string())?;
        tcp.set_nodelay(true)?;
        tcp.set_read_timeout(Some(timeout))?;
        tcp.set_write_timeout(Some(timeout))?;

        if url.scheme.is_tls() {
            let cfg = tls13_client_config(alpn)?;
            let server_name = ServerName::try_from(url.host.clone()).map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("invalid TLS SNI host: {}", url.host),
                )
            })?;
            let conn = ClientConnection::new(cfg, server_name)
                .map_err(|e| io::Error::other(format!("rustls client init: {e}")))?;
            Ok(Self::Tls(Box::new(StreamOwned::new(conn, tcp))))
        } else {
            Ok(Self::Plain(tcp))
        }
    }

    /// Negotiated ALPN protocol (if connected over TLS 1.3).
    pub fn alpn_protocol(&self) -> Option<&[u8]> {
        match self {
            Self::Plain(_) => None,
            Self::Tls(s) => s.conn.alpn_protocol(),
        }
    }
}

impl Read for NetStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.read(buf),
            Self::Tls(s) => s.read(buf),
        }
    }
}

impl Write for NetStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.write(buf),
            Self::Tls(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(s) => s.flush(),
            Self::Tls(s) => s.flush(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tls13_client_config_builds_with_alpn_and_roots() {
        let cfg = tls13_client_config(&[b"h2", b"http/1.1"]).expect("tls 1.3 config");
        assert_eq!(
            cfg.alpn_protocols,
            vec![b"h2".to_vec(), b"http/1.1".to_vec()]
        );
    }
}
