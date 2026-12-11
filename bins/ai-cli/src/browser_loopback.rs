//! Human-operated, one-shot source capture for a reviewed development endpoint.
//! Not the product localhost browser, a fetch broker, a reverse proxy, or an
//! authenticated process registration. Only loopback and reviewed inert bytes.
use crate::browser_local::{failure, sha};
use ai_tool_broker::web_policy::browser::local_view::{
    Document, MAX_FILE_BYTES, Panel, RenderKind, safe_path,
};
use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

const HEADER_LIMIT: usize = 8192;
const DEADLINE: Duration = Duration::from_secs(3);

pub(crate) struct Review {
    port: u16,
    path: String,
    sha: [u8; 32],
}

fn decimal(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) && (s.len() == 1 || !s.starts_with('0'))
}

impl Review {
    pub(crate) fn new(port: &OsStr, path: &OsStr, checksum: &OsStr) -> io::Result<Self> {
        let port = port
            .to_str()
            .filter(|s| decimal(s))
            .and_then(|s| s.parse::<u16>().ok())
            .filter(|n| *n >= 1024)
            .ok_or_else(|| failure("preview requires an explicit local port 1024–65535"))?;
        let path = path
            .to_str()
            .filter(|s| safe_path(s))
            .ok_or_else(|| failure("preview requires an exact relative source route"))?;
        let sha = sha(checksum
            .to_str()
            .ok_or_else(|| failure("invalid preview digest"))?)?;
        if sha == [0; 32] {
            return Err(failure("invalid preview digest"));
        }
        Ok(Self {
            port,
            path: path.to_owned(),
            sha,
        })
    }

    pub(crate) fn capture(&self) -> io::Result<Panel> {
        self.capture_with(DEADLINE, |_, _, _| Ok(()))
    }

    #[cfg(windows)]
    pub(crate) fn capture_owned(
        &self,
        owner: &crate::browser_owner::OwnerCheck,
    ) -> io::Result<Panel> {
        self.capture_with(Duration::from_secs(6), |phase, client, end| {
            owner.check(phase, self.port, client, end)
        })
    }

    fn capture_with(
        &self,
        deadline: Duration,
        mut verify: impl FnMut(&'static str, u16, Instant) -> io::Result<()>,
    ) -> io::Result<Panel> {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, self.port));
        let end = Instant::now() + deadline;
        verify("listen", 0, end)?;
        let mut connection = TcpStream::connect_timeout(&address, remaining(end)?)
            .map_err(|_| failure("could not connect to reviewed local endpoint"))?;
        if connection.peer_addr().ok() != Some(address) {
            return Err(failure(
                "preview peer differs from reviewed loopback endpoint",
            ));
        }
        let client = connection.local_addr()?;
        if client.ip() != Ipv4Addr::LOCALHOST {
            return Err(failure("preview client address is not loopback"));
        }
        verify("connected", client.port(), end)?;
        let request = format!(
            "GET /{} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\nAccept: text/plain, text/html, text/css, text/markdown, text/javascript, application/javascript, application/json\r\nAccept-Encoding: identity\r\n\r\n",
            self.path, self.port,
        );
        let mut pending = request.as_bytes();
        while !pending.is_empty() {
            connection.set_write_timeout(Some(remaining(end)?))?;
            let n = connection
                .write(pending)
                .map_err(|_| failure("local preview request failed"))?;
            if n == 0 {
                return Err(failure("local preview request was incomplete"));
            }
            pending = &pending[n..];
        }

        let mut response = Vec::new();
        let mut chunk = [0; 4096];
        let (offset, length, kind) = loop {
            let n = read(&mut connection, &mut chunk, end)?;
            if n == 0 {
                return Err(failure("local preview response headers were incomplete"));
            }
            response.extend_from_slice(&chunk[..n]);
            if let Some(header) = head(&response)? {
                break header;
            }
        };
        let mut body = response.split_off(offset);
        if body.len() > length {
            return Err(failure("local preview response exceeds declared length"));
        }
        while body.len() < length {
            let limit = chunk.len().min(length - body.len());
            let n = read(&mut connection, &mut chunk[..limit], end)?;
            if n == 0 {
                return Err(failure("local preview response body was incomplete"));
            }
            body.extend_from_slice(&chunk[..n]);
        }
        if read(&mut connection, &mut chunk[..1], end)? != 0 {
            return Err(failure("local preview response exceeds declared length"));
        }

        let doc = Document::reviewed(self.path.clone(), kind, body, self.sha)
            .map_err(|e| failure(e.code()))?;
        verify("alive", 0, end)?;
        Panel::load(vec![doc]).map_err(|e| failure(e.code()))
    }

    pub(crate) fn path(&self) -> &str {
        &self.path
    }
}

fn remaining(end: Instant) -> io::Result<Duration> {
    end.checked_duration_since(Instant::now())
        .filter(|duration| !duration.is_zero())
        .ok_or_else(|| failure("local preview deadline expired"))
}

fn read(connection: &mut TcpStream, dst: &mut [u8], end: Instant) -> io::Result<usize> {
    connection.set_read_timeout(Some(remaining(end)?))?;
    connection
        .read(dst)
        .map_err(|_| failure("local preview did not finish within its connection deadline"))
}

fn content_kind(value: &[u8]) -> io::Result<RenderKind> {
    let value =
        std::str::from_utf8(value).map_err(|_| failure("local preview media type was invalid"))?;
    let (media, parameter) = value.split_once(';').unwrap_or((value, ""));
    if !parameter.is_empty() && !parameter.trim().eq_ignore_ascii_case("charset=utf-8") {
        return Err(failure("local preview accepts only UTF-8"));
    }
    match media.trim().to_ascii_lowercase().as_str() {
        "text/plain" => Ok(RenderKind::Text),
        "text/markdown" => Ok(RenderKind::MarkdownSource),
        "text/html"
        | "text/css"
        | "text/javascript"
        | "application/javascript"
        | "application/json" => Ok(RenderKind::CodeSource),
        _ => Err(failure("local preview accepts only supported text source")),
    }
}

fn head(bytes: &[u8]) -> io::Result<Option<(usize, usize, RenderKind)>> {
    let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") else {
        return if bytes.len() < HEADER_LIMIT {
            Ok(None)
        } else {
            Err(failure("local preview headers exceed limit"))
        };
    };
    let end = end + 4;
    if end > HEADER_LIMIT {
        return Err(failure("local preview headers exceed limit"));
    }
    let framing = &bytes[..end];
    if framing.iter().enumerate().any(|(i, b)| match b {
        b'\r' => framing.get(i + 1) != Some(&b'\n'),
        b'\n' => i == 0 || framing[i - 1] != b'\r',
        _ => false,
    }) {
        return Err(failure("local preview requires CRLF response headers"));
    }
    let mut headers = [httparse::EMPTY_HEADER; 32];
    let mut response = httparse::Response::new(&mut headers);
    match response.parse(&bytes[..end]) {
        Ok(httparse::Status::Complete(n)) if n == end => {}
        _ => {
            return Err(failure(
                "local preview response is not a single HTTP header block",
            ));
        }
    }
    if !matches!(response.version, Some(0 | 1)) || response.code != Some(200) {
        return Err(failure("local preview requires HTTP 200 without redirects"));
    }

    let mut length = None;
    let mut kind = None;
    for header in response.headers {
        let value = header.value.trim_ascii();
        if header.name.eq_ignore_ascii_case("content-length") && length.is_none() {
            length = Some(
                std::str::from_utf8(value)
                    .ok()
                    .filter(|s| decimal(s))
                    .and_then(|s| s.parse::<usize>().ok())
                    .filter(|&n| (1..=MAX_FILE_BYTES).contains(&n))
                    .ok_or_else(|| failure("local preview requires a bounded content length"))?,
            );
        } else if header.name.eq_ignore_ascii_case("content-type") && kind.is_none() {
            kind = Some(content_kind(value)?);
        } else if [
            "content-length",
            "content-type",
            "transfer-encoding",
            "content-encoding",
            "location",
            "upgrade",
            "set-cookie",
            "trailer",
            "content-range",
        ]
        .iter()
        .any(|name| header.name.eq_ignore_ascii_case(name))
        {
            return Err(failure(
                "local preview denies ambiguous or stateful response headers",
            ));
        }
    }

    Ok(Some((
        end,
        length.ok_or_else(|| failure("local preview content length was absent"))?,
        kind.ok_or_else(|| failure("local preview media type was absent"))?,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn denial_of_connected_identity_sends_no_http_request() -> io::Result<()> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        let server = thread::spawn(move || {
            let end = Instant::now() + Duration::from_secs(2);
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < end => {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(e) => return Err(e),
                }
            };
            socket.set_nonblocking(false)?;
            socket.set_read_timeout(Some(Duration::from_secs(2)))?;
            let mut first = [0];
            socket.read(&mut first)
        });
        let review = Review {
            port,
            path: "review.html".into(),
            sha: [1; 32],
        };
        let mut phases = Vec::new();
        let result = review.capture_with(DEADLINE, |phase, client, _| {
            phases.push(phase);
            match phase {
                "listen" if client == 0 => Ok(()),
                "connected" if client != 0 => Err(failure("simulated owner mismatch")),
                _ => Err(failure("unexpected verification phase")),
            }
        });
        let fault = result
            .err()
            .ok_or_else(|| failure("capture unexpectedly succeeded"))?;
        assert_eq!(fault.to_string(), "simulated owner mismatch");
        assert_eq!(phases, ["listen", "connected"]);
        assert_eq!(
            server
                .join()
                .map_err(|_| failure("fixture server panicked"))??,
            0
        );
        Ok(())
    }
}
