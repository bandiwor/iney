//! Compact zero-dependency URL parser for `http://`, `https://`, `ws://`, and `wss://`.

use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    Http,
    Https,
    Ws,
    Wss,
}

impl Scheme {
    pub const fn default_port(self) -> u16 {
        match self {
            Self::Http | Self::Ws => 80,
            Self::Https | Self::Wss => 443,
        }
    }

    pub const fn is_tls(self) -> bool {
        matches!(self, Self::Https | Self::Wss)
    }
}

/// Parsed network URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Url {
    pub scheme: Scheme,
    pub host: String,
    pub port: u16,
    pub path_and_query: String,
}

impl Url {
    pub fn parse(raw: &str) -> io::Result<Self> {
        if raw
            .bytes()
            .any(|b| b <= 0x1F || b == 0x7F || b == b' ' || b == b'\t')
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "URL must not contain control characters or whitespace",
            ));
        }

        // Strip any client-side fragment (`#...`) before building the HTTP request target.
        let without_fragment = raw.split_once('#').map_or(raw, |(head, _)| head);

        let (scheme_str, rest) = without_fragment
            .split_once("://")
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing URL scheme"))?;
        let scheme = match scheme_str.to_ascii_lowercase().as_str() {
            "http" => Scheme::Http,
            "https" => Scheme::Https,
            "ws" => Scheme::Ws,
            "wss" => Scheme::Wss,
            other => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("unsupported URL scheme: {other}"),
                ));
            }
        };

        let (authority, path_and_query) = match rest.find(['/', '?']) {
            Some(i) if rest.as_bytes()[i] == b'/' => (&rest[..i], rest[i..].to_owned()),
            Some(i) => (&rest[..i], format!("/{}", &rest[i..])),
            None => (rest, String::from("/")),
        };
        if authority.contains('@') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "URL userinfo is not supported",
            ));
        }

        let (host, port) = if authority.starts_with('[') {
            let end = authority.find(']').ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "unterminated IPv6 host")
            })?;
            let h = authority[1..end].to_owned();
            let after = &authority[end + 1..];
            let p = if let Some(ps) = after.strip_prefix(':') {
                ps.parse::<u16>()
                    .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid URL port"))?
            } else {
                scheme.default_port()
            };
            (h, p)
        } else if let Some((h, ps)) = authority.rsplit_once(':') {
            let p = ps
                .parse::<u16>()
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid URL port"))?;
            (h.to_owned(), p)
        } else {
            (authority.to_owned(), scheme.default_port())
        };

        if host.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "empty URL host",
            ));
        }

        Ok(Self {
            scheme,
            host,
            port,
            path_and_query,
        })
    }

    pub fn socket_addr_string(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    pub fn host_header(&self) -> String {
        if self.port == self.scheme.default_port() {
            self.host.clone()
        } else {
            self.socket_addr_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_parses_https_ws_ipv6_and_ports() {
        let u = Url::parse("https://api.example.com/v1/chats?limit=50").expect("https url");
        assert_eq!(u.scheme, Scheme::Https);
        assert_eq!(u.host, "api.example.com");
        assert_eq!(u.port, 443);
        assert_eq!(u.path_and_query, "/v1/chats?limit=50");

        let ws = Url::parse("wss://[::1]:8443/stream").expect("ipv6 wss");
        assert_eq!(ws.scheme, Scheme::Wss);
        assert_eq!(ws.host, "::1");
        assert_eq!(ws.port, 8443);
        assert_eq!(ws.socket_addr_string(), "[::1]:8443");

        // Reject CR/LF, control characters, and whitespace (HTTP header/request-splitting defense).
        assert!(Url::parse("http://example.com/a\r\nX-Evil: 1").is_err());
        assert!(Url::parse("http://example.com/a b").is_err());
        assert!(Url::parse("http://evil.com\r\nHost: good.com/").is_err());
        let q = Url::parse("https://example.com?k=v#frag").expect("query without slash");
        assert_eq!(q.host, "example.com");
        assert_eq!(q.path_and_query, "/?k=v");
    }
}
