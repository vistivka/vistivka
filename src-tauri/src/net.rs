//! TCP/TLS helpers shared by IMAP and the autoconfig HTTP lookup.

use std::fmt::Debug;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use rustls::pki_types::ServerName;
use rustls::ClientConfig;
use rustls_platform_verifier::ConfigVerifierExt;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;
use tokio_rustls::TlsConnector;

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

pub trait AsyncStream: AsyncRead + AsyncWrite + Unpin + Send + Debug {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + Debug> AsyncStream for T {}

pub type BoxStream = Box<dyn AsyncStream>;

fn tls_config() -> Result<Arc<ClientConfig>> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    if let Some(c) = CONFIG.get() {
        return Ok(c.clone());
    }
    // Uses the OS certificate store (works with corporate CAs too).
    let config = Arc::new(ClientConfig::with_platform_verifier().map_err(|e| anyhow!("TLS: {e}"))?);
    Ok(CONFIG.get_or_init(|| config).clone())
}

/// The error means the server could not be reached at all (no network, no DNS,
/// connection refused, reset or timed out) rather than an answer from it.
pub fn is_offline(e: &anyhow::Error) -> bool {
    use std::io::ErrorKind::*;
    if e.chain().any(|c| {
        c.downcast_ref::<std::io::Error>().is_some_and(|io| {
            matches!(
                io.kind(),
                ConnectionRefused
                    | ConnectionReset
                    | ConnectionAborted
                    | NotConnected
                    | BrokenPipe
                    | TimedOut
                    | UnexpectedEof
                    | HostUnreachable
                    | NetworkUnreachable
                    | NetworkDown
                    | AddrNotAvailable
            )
        })
    }) {
        return true;
    }
    let text = format!("{e:#}").to_lowercase();
    [
        "timed out",
        // Our own IMAP connect errors: the link took the call and then went silent or dropped.
        "imap server did not greet",
        "imap connection closed",
        "no such host",
        "name or service not known",
        "failed to lookup address",
        "nodename nor servname",
        "temporary failure in name resolution",
        "connection refused",
        "connection reset",
        "connection aborted",
        "network is unreachable",
        "host is unreachable",
        "broken pipe",
        "os error 10050",
        "os error 10051",
        "os error 10053",
        "os error 10054",
        "os error 10060",
        "os error 10061",
        "os error 10065",
        "os error 11001",
        "os error 11004",
    ]
    .iter()
    .any(|t| text.contains(t))
}

pub async fn connect_tcp(host: &str, port: u16) -> Result<TcpStream> {
    let stream = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect((host, port)))
        .await
        .map_err(|_| anyhow!("{host}:{port} — connection timed out"))?
        .with_context(|| format!("{host}:{port}"))?;
    let _ = stream.set_nodelay(true);
    Ok(stream)
}

pub async fn tls_wrap(host: &str, tcp: TcpStream) -> Result<TlsStream<TcpStream>> {
    let connector = TlsConnector::from(tls_config()?);
    let name =
        ServerName::try_from(host.to_string()).map_err(|_| anyhow!("invalid host name: {host}"))?;
    tokio::time::timeout(CONNECT_TIMEOUT, connector.connect(name, tcp))
        .await
        .map_err(|_| anyhow!("{host} — TLS handshake timed out"))?
        .with_context(|| format!("TLS {host}"))
}

/// Minimal HTTPS GET (HTTP/1.0, no keep-alive). Returns status and body.
pub async fn https_get(host: &str, path: &str) -> Result<(u16, String)> {
    https_request(host, "GET", path, None).await
}

/// HTTPS POST of an `application/x-www-form-urlencoded` body.
pub async fn https_post_form(
    host: &str,
    path: &str,
    form: &[(&str, &str)],
) -> Result<(u16, String)> {
    https_request(host, "POST", path, Some(form_encode(form))).await
}

async fn https_request(
    host: &str,
    method: &str,
    path: &str,
    form: Option<String>,
) -> Result<(u16, String)> {
    let tcp = connect_tcp(host, 443).await?;
    let mut tls = tls_wrap(host, tcp).await?;
    let mut req = format!(
        "{method} {path} HTTP/1.0\r\nHost: {host}\r\nUser-Agent: Vistivka\r\nAccept: */*\r\nConnection: close\r\n"
    );
    if let Some(body) = &form {
        req.push_str(&format!(
            "Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ));
    } else {
        req.push_str("\r\n");
    }
    tls.write_all(req.as_bytes()).await?;
    let mut buf = Vec::new();
    tokio::time::timeout(Duration::from_secs(15), tls.read_to_end(&mut buf))
        .await
        .map_err(|_| anyhow!("HTTP timeout"))?
        // Servers often close without TLS close_notify; keep what we got.
        .or_else(|e| {
            if buf.is_empty() {
                Err(e)
            } else {
                Ok(buf.len())
            }
        })?;
    let split = find(&buf, b"\r\n\r\n");
    let head = String::from_utf8_lossy(&buf[..split.unwrap_or(buf.len())]).to_string();
    let body = split.map_or(&buf[buf.len()..], |i| &buf[i + 4..]);
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let chunked = head
        .lines()
        .any(|l| l.to_ascii_lowercase().replace(' ', "") == "transfer-encoding:chunked");
    let body = if chunked {
        dechunk(body)
    } else {
        body.to_vec()
    };
    Ok((status, String::from_utf8_lossy(&body).to_string()))
}

/// A URL split for a request: http or https, any port.
#[derive(Debug, PartialEq)]
pub struct Url {
    pub tls: bool,
    pub host: String,
    pub port: u16,
    /// Path and query, starting with "/".
    pub path: String,
}

pub fn parse_url(url: &str) -> Result<Url> {
    let url = url.trim();
    let (tls, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return Err(anyhow!("the address must start with https:// or http://"));
    };
    let (authority, path) = match rest.find(['/', '?']) {
        Some(i) if rest[i..].starts_with('?') => (&rest[..i], format!("/{}", &rest[i..])),
        Some(i) => (&rest[..i], rest[i..].to_string()),
        None => (rest, "/".to_string()),
    };
    // user:pass@ is not supported; [v6] addresses keep their brackets for Host.
    let default = if tls { 443 } else { 80 };
    let port_of = |p: &str| p.parse::<u16>().map_err(|_| anyhow!("bad port in {url}"));
    let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
        let end = v6.find(']').ok_or_else(|| anyhow!("bad address: {url}"))?;
        let port = match v6[end + 1..].strip_prefix(':') {
            Some(p) => port_of(p)?,
            None => default,
        };
        (format!("[{}]", &v6[..end]), port)
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), port_of(p)?),
            None => (authority.to_string(), default),
        }
    };
    if host.is_empty() || host.contains(['@', ' ']) {
        return Err(anyhow!("bad address: {url}"));
    }
    Ok(Url {
        tls,
        host,
        port,
        path,
    })
}

/// One HTTP/1.1 request (connection closed after it), JSON or any other body.
/// Returns the status and the body as text.
pub async fn http_request(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<(&str, Vec<u8>)>,
    timeout: Duration,
) -> Result<(u16, String)> {
    let r = http_full(method, url, headers, body, timeout).await?;
    Ok((r.status, r.body))
}

/// An answer with its headers (names in lower case).
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
    /// The body as it came (a binary key, say).
    pub data: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// `http_request`, with the answer's headers.
pub async fn http_full(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<(&str, Vec<u8>)>,
    timeout: Duration,
) -> Result<Response> {
    let u = parse_url(url)?;
    let connect_host = u.host.trim_start_matches('[').trim_end_matches(']');
    let tcp = connect_tcp(connect_host, u.port).await?;
    let mut stream: BoxStream = if u.tls {
        Box::new(tls_wrap(connect_host, tcp).await?)
    } else {
        Box::new(tcp)
    };
    let host_header = if (u.tls && u.port == 443) || (!u.tls && u.port == 80) {
        u.host.clone()
    } else {
        format!("{}:{}", u.host, u.port)
    };
    let mut req = format!(
        "{method} {} HTTP/1.1\r\nHost: {host_header}\r\nUser-Agent: Vistivka\r\nAccept: */*\r\nConnection: close\r\n",
        u.path
    );
    for (k, v) in headers {
        if v.contains(['\r', '\n']) {
            return Err(anyhow!("header {k} has a line break"));
        }
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    let bytes = match &body {
        Some((ctype, b)) => {
            req.push_str(&format!(
                "Content-Type: {ctype}\r\nContent-Length: {}\r\n\r\n",
                b.len()
            ));
            let mut v = req.into_bytes();
            v.extend_from_slice(b);
            v
        }
        None => {
            req.push_str("\r\n");
            req.into_bytes()
        }
    };
    let run = async {
        stream.write_all(&bytes).await?;
        let mut buf = Vec::new();
        // Servers often close without TLS close_notify; keep what we got.
        if let Err(e) = stream.read_to_end(&mut buf).await {
            if buf.is_empty() {
                return Err(anyhow::Error::from(e));
            }
        }
        Ok(buf)
    };
    let buf = tokio::time::timeout(timeout, run)
        .await
        .map_err(|_| anyhow!("{}: no answer in {} s", u.host, timeout.as_secs()))??;
    let split = find(&buf, b"\r\n\r\n");
    let head = String::from_utf8_lossy(&buf[..split.unwrap_or(buf.len())]).to_string();
    let raw = split.map_or(&buf[buf.len()..], |i| &buf[i + 4..]);
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let chunked = head
        .lines()
        .any(|l| l.to_ascii_lowercase().replace(' ', "") == "transfer-encoding:chunked");
    let body = if chunked { dechunk(raw) } else { raw.to_vec() };
    let headers = head
        .lines()
        .skip(1)
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    Ok(Response {
        status,
        headers,
        body: String::from_utf8_lossy(&body).to_string(),
        data: body,
    })
}

/// POST a JSON value.
pub async fn post_json(
    url: &str,
    headers: &[(&str, &str)],
    json: &serde_json::Value,
    timeout: Duration,
) -> Result<(u16, String)> {
    http_request(
        "POST",
        url,
        headers,
        Some(("application/json", serde_json::to_vec(json)?)),
        timeout,
    )
    .await
}

/// Percent-encoding for URL query strings and form bodies (RFC 3986 unreserved kept).
pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
                match (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                    (Some(h), Some(l)) => {
                        out.push(h * 16 + l);
                        i += 2;
                    }
                    _ => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

pub fn form_encode(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", url_encode(k), url_encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// `a=1&b=2` → pairs (decoded).
pub fn parse_query(q: &str) -> Vec<(String, String)> {
    q.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (url_decode(k), url_decode(v))
        })
        .collect()
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Decode `Transfer-Encoding: chunked` (bytes: a chunk may split a UTF-8 character).
fn dechunk(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(eol) = find(rest, b"\r\n") {
        let line = String::from_utf8_lossy(&rest[..eol]);
        let size =
            usize::from_str_radix(line.split(';').next().unwrap_or("").trim(), 16).unwrap_or(0);
        let data = &rest[eol + 2..];
        if size == 0 || data.len() < size {
            break;
        }
        out.extend_from_slice(&data[..size]);
        rest = data[size..].strip_prefix(b"\r\n").unwrap_or(&data[size..]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_roundtrip() {
        let enc = form_encode(&[
            ("redirect_uri", "http://127.0.0.1:5000"),
            ("scope", "a b/c"),
        ]);
        assert_eq!(
            enc,
            "redirect_uri=http%3A%2F%2F127.0.0.1%3A5000&scope=a%20b%2Fc"
        );
        let q = parse_query("code=4%2F0Ab_x-y&state=s1&scope=email+openid");
        assert_eq!(q[0], ("code".into(), "4/0Ab_x-y".into()));
        assert_eq!(q[2].1, "email openid");
        assert_eq!(url_decode("100%"), "100%");
    }

    #[test]
    fn urls() {
        let u = parse_url("https://api.telegram.org/bot1:AB/sendMessage").unwrap();
        assert_eq!(
            (u.tls, u.host.as_str(), u.port, u.path.as_str()),
            (true, "api.telegram.org", 443, "/bot1:AB/sendMessage")
        );
        let u = parse_url("http://localhost:11434/v1").unwrap();
        assert_eq!(
            (u.tls, u.host.as_str(), u.port, u.path.as_str()),
            (false, "localhost", 11434, "/v1")
        );
        let u = parse_url("https://ntfy.sh").unwrap();
        assert_eq!((u.port, u.path.as_str()), (443, "/"));
        let u = parse_url("http://[::1]:8080/x?y=1").unwrap();
        assert_eq!(
            (u.host.as_str(), u.port, u.path.as_str()),
            ("[::1]", 8080, "/x?y=1")
        );
        let u = parse_url("https://example.com?a=b").unwrap();
        assert_eq!(u.path, "/?a=b");
        assert!(parse_url("ftp://x").is_err());
        assert!(parse_url("https://").is_err());
    }

    #[test]
    fn dechunks() {
        assert_eq!(
            dechunk(b"5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n"),
            b"hello world"
        );
        // A chunk boundary inside a two-byte character must not break it.
        let split = [
            b"1\r\n".as_slice(),
            &[0xD0],
            b"\r\n1\r\n",
            &[0x96],
            b"\r\n0\r\n\r\n",
        ]
        .concat();
        assert_eq!(String::from_utf8(dechunk(&split)).unwrap(), "Ж");
    }
}
