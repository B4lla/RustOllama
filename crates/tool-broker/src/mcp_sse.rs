//! Bounded SSE response decoder for one modern MCP POST. No reconnect,
//! Last-Event-ID, server requests, log forwarding or arbitrary event handling.
//! Strict subset: comments, message/data lines, UTF-8 BOM, CR/LF/CRLF.
//! Stop at the first matching final JSON-RPC response.
use serde::Deserialize;
use serde_json::Value;
const MAX_STREAM: usize = 256 * 1024;
const MAX_EVENTS: usize = 128;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Capacity,
    Incomplete,
    Unsupported,
    Finished,
}
#[derive(Deserialize)]
struct Message {
    jsonrpc: String,
    id: Option<Value>,
    method: Option<String>,
    result: Option<Value>,
    error: Option<Value>,
}
pub struct Decoder {
    expected: u64,
    cap: usize,
    seen: usize,
    events: usize,
    line: Vec<u8>,
    data: Vec<u8>,
    event: Option<String>,
    first: bool,
    cr: bool,
    done: bool,
    failed: bool,
    legacy: bool,
}
impl Decoder {
    pub fn new(expected: u64, cap: usize) -> Result<Self, Error> {
        if expected == 0 || !(1..=MAX_STREAM).contains(&cap) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            expected,
            cap,
            seen: 0,
            events: 0,
            line: Vec::new(),
            data: Vec::new(),
            event: None,
            first: true,
            cr: false,
            done: false,
            failed: false,
            legacy: false,
        })
    }
    /// Handshake-era streams may contain event IDs. Ignore them; never
    /// retain a reconnect cursor or issue a resume request.
    pub fn legacy(expected: u64, cap: usize) -> Result<Self, Error> {
        let mut d = Self::new(expected, cap)?;
        d.legacy = true;
        Ok(d)
    }
    /// Feed arbitrary chunk boundaries, including split UTF-8 or CRLF.
    /// Returned bytes contain only the matching final response. Other
    /// notifications are dropped, not added to model context or logs.
    pub fn feed(&mut self, chunk: &[u8]) -> Result<Option<Vec<u8>>, Error> {
        if self.done || self.failed {
            return Err(Error::Finished);
        }
        let result = self.ingest(chunk);
        if result.is_err() {
            self.failed = true;
        }
        result
    }
    fn ingest(&mut self, chunk: &[u8]) -> Result<Option<Vec<u8>>, Error> {
        self.seen = self.seen.checked_add(chunk.len()).ok_or(Error::Capacity)?;
        if self.seen > self.cap {
            return Err(Error::Capacity);
        }
        for &b in chunk {
            if self.cr {
                self.cr = false;
                if b == b'\n' {
                    continue;
                }
            }
            match b {
                b'\r' | b'\n' => {
                    self.cr = b == b'\r';
                    let line = std::mem::take(&mut self.line);
                    if let Some(response) = self.line(&line)? {
                        self.done = true;
                        return Ok(Some(response));
                    }
                }
                _ => {
                    if self.line.len() >= self.cap {
                        return Err(Error::Capacity);
                    }
                    self.line.push(b);
                }
            }
        }
        Ok(None)
    }
    fn line(&mut self, bytes: &[u8]) -> Result<Option<Vec<u8>>, Error> {
        let bytes = if self.first {
            self.first = false;
            bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes)
        } else {
            bytes
        };
        let line = std::str::from_utf8(bytes).map_err(|_| Error::Invalid)?;
        if line.contains('\0') {
            return Err(Error::Invalid);
        }
        if line.is_empty() {
            let event = self.event.take();
            if event.as_deref().is_some_and(|e| e != "message") {
                return Err(Error::Unsupported);
            }
            if self.data.is_empty() {
                return Ok(None);
            }
            self.events = self.events.checked_add(1).ok_or(Error::Capacity)?;
            if self.events > MAX_EVENTS {
                return Err(Error::Capacity);
            }
            let mut data = std::mem::take(&mut self.data);
            data.pop();
            if data.is_empty() {
                return Ok(None);
            }
            let m: Message = serde_json::from_slice(&data).map_err(|_| Error::Invalid)?;
            if m.jsonrpc != "2.0" {
                return Err(Error::Invalid);
            }
            if let Some(id) = m.id {
                if id.as_u64() != Some(self.expected)
                    || m.method.is_some()
                    || m.result.is_some() == m.error.is_some()
                {
                    return Err(Error::Unsupported);
                }
                return Ok(Some(data));
            }
            if m.result.is_some() || m.error.is_some() {
                return Err(Error::Invalid);
            }
            // Drop only known request-scoped notifications; no server
            // requests or new actions inferred from message contents.
            if !matches!(
                m.method.as_deref(),
                Some("notifications/progress" | "notifications/message")
            ) {
                return Err(Error::Unsupported);
            }
            return Ok(None);
        }
        if line.starts_with(':') {
            return Ok(None);
        }
        let (k, v) = line.split_once(':').unwrap_or((line, ""));
        let v = v.strip_prefix(' ').unwrap_or(v);
        match k {
            "data" => {
                let n = self
                    .data
                    .len()
                    .checked_add(v.len())
                    .and_then(|n| n.checked_add(1))
                    .ok_or(Error::Capacity)?;
                if n > self.cap {
                    return Err(Error::Capacity);
                }
                self.data.extend_from_slice(v.as_bytes());
                self.data.push(b'\n');
            }
            "event" => {
                if self.event.is_some() || v != "message" {
                    return Err(Error::Unsupported);
                }
                self.event = Some(v.into());
            }
            // Modern MCP does not resume a broken request. Refuse legacy
            // reconnect directives rather than silently act on them.
            "id" if self.legacy && v.len() <= 256 && !v.chars().any(char::is_control) => {}
            "retry" if self.legacy && v.len() <= 10 && v.bytes().all(|b| b.is_ascii_digit()) => {}
            "id" | "retry" => return Err(Error::Unsupported),
            _ => return Err(Error::Unsupported),
        }
        Ok(None)
    }
    pub fn finish(self) -> Result<(), Error> {
        if self.done && !self.failed {
            Ok(())
        } else {
            Err(Error::Incomplete)
        }
    }
}
#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[test]
    fn fragmented_crlf_bom_and_multiline_response() {
        let mut d = Decoder::new(1, 4096).unwrap();
        let raw=b"\xef\xbb\xbf: heartbeat\r\n\r\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}\r\n\r\nevent: message\r\ndata: {\"jsonrpc\":\"2.0\",\r\ndata: \"id\":1,\"result\":{}}\r\n\r\n";
        let mut final_response = None;
        // The CR terminator may complete the final event before the LF.
        for b in raw.chunks(1) {
            if let Some(r) = d.feed(b).unwrap() {
                final_response = Some(r);
                break;
            }
        }
        let value: Value = serde_json::from_slice(&final_response.unwrap()).unwrap();
        assert_eq!(value["id"], 1);
        assert!(d.finish().is_ok());
    }
    #[test]
    fn wrong_id_requests_and_reconnect_fields_rejected() {
        for raw in [
            b"data: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{}}\n\n".as_slice(),
            b"data: {\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"sampling/createMessage\"}\n\n",
            b"id: old\n\n",
            b"retry: 1000\n\n",
            b"event: endpoint\ndata: x\n\n",
        ] {
            let mut d = Decoder::new(1, 4096).unwrap();
            assert_eq!(d.feed(raw), Err(Error::Unsupported));
            assert_eq!(d.feed(b""), Err(Error::Finished));
        }
    }
    #[test]
    fn eof_and_over_budget_fail_closed() {
        let mut d = Decoder::new(1, 128).unwrap();
        assert_eq!(
            d.feed(b"data: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}\n"),
            Ok(None)
        );
        assert_eq!(d.finish(), Err(Error::Incomplete));
        let mut d = Decoder::new(1, 8).unwrap();
        assert_eq!(d.feed(b": 123456789"), Err(Error::Capacity));
    }
    #[test]
    fn error_envelope_returns_to_discovery_without_retry() {
        let mut d = Decoder::new(1, 1024).unwrap();
        let raw = d
            .feed(b"data: {\"jsonrpc\":\"2.0\",\"id\":1,\"error\":{\"code\":-32601}}\n\n")
            .unwrap()
            .unwrap();
        let v: Value = serde_json::from_slice(&raw).unwrap();
        assert_eq!(v["error"]["code"], -32601);
        assert_eq!(d.feed(b""), Err(Error::Finished));
    }
}
