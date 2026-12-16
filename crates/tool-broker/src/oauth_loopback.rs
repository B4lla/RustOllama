//! Bounded, single-use OAuth native callback listener. Only loopback,
//! no public bind, no WebView, browser execution or callback logs.
use crate::connector_oauth::{self as oauth, Binding, BrowserFlow, Exchange};
use std::{
    future::Future,
    net::{Ipv4Addr, SocketAddr},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
const MAX_HEADER: usize = 12288;
const MAX_WAIT_MS: u64 = 300_000;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Denied,
    Invalid,
    Io,
    Expired,
    Cancelled,
    OAuth(oauth::Error),
}
pub struct Listener {
    listener: TcpListener,
    port: u16,
}
/// No query data in Debug/errors. Strict single-request HTTP/1.1 subset.
fn parse(raw: &[u8], port: u16) -> Result<&str, Error> {
    if raw.len() > MAX_HEADER || !raw.ends_with(b"\r\n\r\n") {
        return Err(Error::Invalid);
    }
    let s = std::str::from_utf8(raw).map_err(|_| Error::Invalid)?;
    let mut lines = s
        .strip_suffix("\r\n\r\n")
        .ok_or(Error::Invalid)?
        .split("\r\n");
    let line = lines.next().ok_or(Error::Invalid)?;
    let mut fields = line.split(' ');
    if fields.next() != Some("GET") {
        return Err(Error::Invalid);
    }
    let path = fields.next().ok_or(Error::Invalid)?;
    if fields.next() != Some("HTTP/1.1") || fields.next().is_some() {
        return Err(Error::Invalid);
    }
    let q = path
        .strip_prefix("/oauth/callback?")
        .ok_or(Error::Invalid)?;
    if q.is_empty()
        || q.len() > 8192
        || !q.bytes().all(|b| (33..=126).contains(&b))
        || q.contains('#')
    {
        return Err(Error::Invalid);
    }
    let host = format!("127.0.0.1:{port}");
    let mut found = false;
    let mut length = false;
    let mut n = 0;
    for header in lines {
        n += 1;
        if n > 64 {
            return Err(Error::Invalid);
        }
        let (k, v) = header.split_once(':').ok_or(Error::Invalid)?;
        if k.is_empty()
            || !k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || v.bytes().any(|b| b < 32 || b > 126)
        {
            return Err(Error::Invalid);
        }
        let v = v.trim_matches(' ');
        if k.eq_ignore_ascii_case("host") {
            if found || v != host {
                return Err(Error::Invalid);
            }
            found = true;
        } else if k.eq_ignore_ascii_case("content-length") {
            if length || v != "0" {
                return Err(Error::Invalid);
            }
            length = true;
        } else if k.eq_ignore_ascii_case("transfer-encoding") || k.eq_ignore_ascii_case("upgrade") {
            return Err(Error::Invalid);
        }
    }
    if !found {
        return Err(Error::Invalid);
    }
    Ok(q)
}
async fn read(stream: &mut TcpStream) -> Result<Vec<u8>, Error> {
    let mut data = Vec::new();
    let mut buf = [0u8; 1024];
    loop {
        let n = stream.read(&mut buf).await.map_err(|_| Error::Io)?;
        if n == 0 || data.len().checked_add(n).is_none_or(|v| v > MAX_HEADER) {
            return Err(Error::Invalid);
        }
        data.extend_from_slice(&buf[..n]);
        if let Some(i) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            if i + 4 != data.len() {
                return Err(Error::Invalid);
            }
            return Ok(data);
        }
    }
}
async fn reply(stream: &mut TcpStream, ok: bool) {
    let (status, body) = if ok {
        (
            "200 OK",
            "Authorization response received. Return to Rust AI.",
        )
    } else {
        (
            "400 Bad Request",
            "Authorization response rejected. Return to Rust AI.",
        )
    };
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = tokio::time::timeout(
        Duration::from_secs(2),
        stream.write_all(response.as_bytes()),
    )
    .await;
}
impl Listener {
    /// Explicit local host action, before creating PKCE plan for this port.
    /// OS assigns port; no bind to wildcard or caller-supplied interface.
    pub async fn bind(host_authorized: bool) -> Result<Self, Error> {
        if !host_authorized {
            return Err(Error::Denied);
        }
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .await
            .map_err(|_| Error::Io)?;
        let addr = listener.local_addr().map_err(|_| Error::Io)?;
        if addr.ip() != std::net::IpAddr::V4(Ipv4Addr::LOCALHOST) || addr.port() < 1024 {
            return Err(Error::Invalid);
        }
        Ok(Self {
            listener,
            port: addr.port(),
        })
    }
    pub fn port(&self) -> u16 {
        self.port
    }
    pub fn uri(&self) -> String {
        format!("http://127.0.0.1:{}/oauth/callback", self.port)
    }
    /// Consumes listener and approved BrowserFlow. Only one connection;
    /// malformed traffic aborts the attempt, never falls back to another port.
    /// Host must actually open external browser after approval, not embed it.
    pub async fn receive<C: Future<Output = ()>>(
        self,
        flow: BrowserFlow,
        live: &Binding,
        mut current: impl FnMut() -> Option<u64>,
        cancel: C,
    ) -> Result<Exchange, Error> {
        if flow.redirect_uri() != self.uri() {
            return Err(Error::Invalid);
        }
        let now = current().ok_or(Error::Denied)?;
        let wait = flow
            .deadline()
            .checked_sub(now)
            .filter(|n| *n > 0 && *n <= MAX_WAIT_MS)
            .ok_or(Error::Expired)?;
        let operation = async {
            let (mut socket, peer) = self.listener.accept().await.map_err(|_| Error::Io)?;
            if peer.ip() != std::net::IpAddr::V4(Ipv4Addr::LOCALHOST) {
                return Err(Error::Denied);
            }
            let raw = tokio::time::timeout(Duration::from_secs(5), read(&mut socket))
                .await
                .map_err(|_| Error::Expired)??;
            let result = (|| {
                let query = parse(&raw, self.port)?;
                let now = current().ok_or(Error::Denied)?;
                flow.callback(&self.uri(), query, live, now)
                    .map_err(Error::OAuth)
            })();
            reply(&mut socket, result.is_ok()).await;
            result
        };
        tokio::select! {biased; _=cancel=>Err(Error::Cancelled),r=tokio::time::timeout(Duration::from_millis(wait),operation)=>r.map_err(|_|Error::Expired)?}
    }
}
#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[test]
    fn exact_host_method_path_and_no_body() {
        let good = b"GET /oauth/callback?state=x&code=y HTTP/1.1\r\nHost: 127.0.0.1:49152\r\n\r\n";
        assert_eq!(parse(good, 49152).unwrap(), "state=x&code=y");
        for raw in [
            b"POST /oauth/callback?state=x HTTP/1.1\r\nHost: 127.0.0.1:49152\r\n\r\n".as_slice(),
            b"GET /oauth/callback?state=x HTTP/1.1\r\nHost: example.com\r\n\r\n",
            b"GET /oauth/callback?state=x HTTP/1.1\r\nHost: 127.0.0.1:49152\r\nHost: 127.0.0.1:49152\r\n\r\n",
            b"GET /oauth/callback?state=x HTTP/1.1\r\nHost: 127.0.0.1:49152\r\nContent-Length: 1\r\n\r\n",
            b"GET /oauth/callback?state=x HTTP/1.1\r\nHost: 127.0.0.1:49152\r\nTransfer-Encoding: chunked\r\n\r\n",
        ]{assert!(parse(raw,49152).is_err());}
    }
}
