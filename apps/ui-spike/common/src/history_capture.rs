//! Explicit offline transcript review. Captured text is inert, not a model message,
//! command, authorization, live history or a source for the conversation composer.
use crate::{Locale, catalog_capture::{self, Failure}};
use std::{ffi::OsString, io, path::PathBuf, sync::atomic::AtomicBool};

const MAX_CAPTURE_BYTES: usize = 2 * 1024 * 1024;
const MAX_BODY_BYTES: usize = 65_536;
const MAX_MESSAGES: usize = 16;
const LINE: usize = 96;
const LINES_PER_PAGE: usize = 6;

#[derive(Clone)]
pub(crate) struct HistoryCapture { path: PathBuf, chat: String, after: u64 }
struct Message {
    sequence: u64, id: String, role: &'static str, created: u64, bytes: usize,
    // ASCII CLI escapes retained; no rendered Markdown, linkification or raw controls.
    lines: Vec<String>,
}
pub(crate) struct Snapshot { chat: String, after: u64, messages: Vec<Message>, pages: Vec<(usize, usize)> }

pub(crate) fn split_startup_args(mut args: Vec<OsString>) -> io::Result<(Vec<OsString>, Option<HistoryCapture>)> {
    let positions: Vec<_> = args.iter().enumerate()
        .filter_map(|(i, a)| (a == "--history-capture").then_some(i)).collect();
    if positions.is_empty() { return Ok((args, None)); }
    let i = positions[0];
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput,
        "--history-capture requires file, chat ID and after-sequence before optional diagnostics");
    if positions.len() != 1 || i == 0 || i.checked_add(4) != Some(args.len()) { return Err(invalid()); }
    let tail = args.split_off(i);
    let [_, file, chat, after] = tail.as_slice() else { return Err(invalid()); };
    if file.is_empty() || file.to_string_lossy().starts_with("--") { return Err(invalid()); }
    let chat = chat.to_str().filter(|s| catalog_capture::valid_id(s)).ok_or_else(invalid)?.to_owned();
    let after = after.to_str().and_then(|s| number(s).ok()).ok_or_else(invalid)?;
    Ok((args, Some(HistoryCapture { path: PathBuf::from(file), chat, after })))
}

fn number(value: &str) -> Result<u64, Failure> {
    if value.is_empty() || value.len() > 19 || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Failure::Invalid);
    }
    value.parse::<u64>().ok().filter(|&n| n <= i64::MAX as u64).ok_or(Failure::Invalid)
}
fn value<'a>(field: &'a str, prefix: &str) -> Result<&'a str, Failure> {
    field.strip_prefix(prefix).filter(|s| !s.is_empty()).ok_or(Failure::Invalid)
}

// Validate the exact Rust str::escape_default representation one scalar at a time.
// Retain the ASCII spelling so controls, bidi and line breaks stay inert. Page
// boundaries never split an escape, and the decoded-byte bound is independent
// of the encoded capture limit.
fn body_lines(body: &str, cancel: &AtomicBool) -> Result<(usize, Vec<String>), Failure> {
    if body.is_empty() || !body.is_ascii() { return Err(Failure::Invalid); }
    let raw = body.as_bytes();
    let mut at = 0;
    let mut bytes = 0usize;
    let mut current = String::new();
    let mut lines = Vec::new();
    while at < raw.len() {
        if at % 1024 < 10 { catalog_capture::check(cancel)?; }
        let start = at;
        let scalar = match raw[at] {
            b'\\' => {
                at += 1;
                let marker = *raw.get(at).ok_or(Failure::Invalid)?;
                at += 1;
                match marker {
                    b'n' => '\n', b'r' => '\r', b't' => '\t',
                    b'\\' => '\\', b'\'' => '\'', b'"' => '"',
                    b'u' => {
                        if raw.get(at) != Some(&b'{') { return Err(Failure::Invalid); }
                        at += 1;
                        let digits = at;
                        while raw.get(at).is_some_and(|b| b.is_ascii_hexdigit()) && at - digits < 6 { at += 1; }
                        if at == digits || raw.get(at) != Some(&b'}') { return Err(Failure::Invalid); }
                        let n = u32::from_str_radix(&body[digits..at], 16).map_err(|_| Failure::Invalid)?;
                        at += 1;
                        char::from_u32(n).ok_or(Failure::Invalid)?
                    }
                    _ => return Err(Failure::Invalid),
                }
            }
            b @ 0x20..=0x7e => { at += 1; char::from(b) }
            _ => return Err(Failure::Invalid),
        };
        let token = &body[start..at];
        if !scalar.escape_default().eq(token.chars()) { return Err(Failure::Invalid); }
        bytes = bytes.checked_add(scalar.len_utf8()).ok_or(Failure::Limit)?;
        if bytes > MAX_BODY_BYTES { return Err(Failure::Limit); }
        if current.len() + token.len() > LINE {
            lines.push(std::mem::take(&mut current));
        }
        current.push_str(token);
    }
    if !current.is_empty() { lines.push(current); }
    catalog_capture::check(cancel)?;
    Ok((bytes, lines))
}

fn parse(raw: &[u8], chat: String, after: u64, cancel: &AtomicBool) -> Result<Snapshot, Failure> {
    if raw.len() > MAX_CAPTURE_BYTES { return Err(Failure::Limit); }
    if !raw.is_empty() && !raw.ends_with(b"\n") { return Err(Failure::Invalid); }
    let text = std::str::from_utf8(raw).map_err(|_| Failure::Invalid)?;
    let mut messages: Vec<Message> = Vec::new();
    let mut pages = Vec::new();
    let mut previous = after;
    for line in text.lines() {
        catalog_capture::check(cancel)?;
        if messages.len() == MAX_MESSAGES { return Err(Failure::Limit); }
        let (head, body) = line.split_once(" body=").ok_or(Failure::Invalid)?;
        let mut fields = head.split(' ');
        let sequence = number(value(fields.next().ok_or(Failure::Invalid)?, "sequence=")?)?;
        let id = value(fields.next().ok_or(Failure::Invalid)?, "message=")?;
        if !catalog_capture::valid_id(id) || messages.iter().any(|m| m.id == id) { return Err(Failure::Invalid); }
        let role = match value(fields.next().ok_or(Failure::Invalid)?, "role=")? {
            "user" => "user", "assistant" => "assistant", _ => return Err(Failure::Invalid),
        };
        let created = number(value(fields.next().ok_or(Failure::Invalid)?, "created_ms=")?)?;
        if fields.next().is_some() || sequence <= previous { return Err(Failure::Invalid); }
        let (bytes, lines) = body_lines(body, cancel)?;
        for start in (0..lines.len()).step_by(LINES_PER_PAGE) { pages.push((messages.len(), start)); }
        messages.push(Message { sequence, id: id.into(), role, created, bytes, lines });
        previous = sequence;
    }
    catalog_capture::check(cancel)?;
    Ok(Snapshot { chat, after, messages, pages })
}

impl HistoryCapture {
    pub(crate) fn run(self, cancel: &AtomicBool) -> Result<Snapshot, Failure> {
        let bytes = catalog_capture::read_bytes(&self.path, MAX_CAPTURE_BYTES, cancel)?;
        parse(&bytes, self.chat, self.after, cancel)
    }
}
fn tr(locale: Locale, en: &'static str, es: &'static str) -> &'static str {
    match locale { Locale::En => en, Locale::Es => es }
}
pub(crate) fn header(locale: Locale) -> &'static str {
    tr(locale, "Offline transcript capture · unverified origin", "Captura offline de mensajes · origen no verificado")
}
impl Snapshot {
    pub(crate) fn next(&self, page: usize) -> Option<usize> {
        page.checked_add(1).filter(|&p| p < self.pages.len())
    }
    pub(crate) fn previous(&self, page: usize) -> Option<usize> {
        (page > 0 && page < self.pages.len()).then(|| page - 1)
    }
    pub(crate) fn lines(&self, locale: Locale, page: usize) -> Vec<String> {
        let mut out = vec![header(locale).into(),
            format!("{}: {}; {}: {}; {}: {}", tr(locale, "Declared conversation", "Conversación declarada"), self.chat,
                tr(locale, "After sequence", "Después de secuencia"), self.after,
                tr(locale, "Captured messages", "Mensajes capturados"), self.messages.len())];
        if let Some(&(index, start)) = self.pages.get(page) {
            if let Some(message) = self.messages.get(index) {
                let role = if message.role == "user" { tr(locale, "User", "Usuario") } else { tr(locale, "Assistant", "Asistente") };
                out.push(format!("{} {} / {} · {} · {} {}", tr(locale, "Message", "Mensaje"), index+1, self.messages.len(),
                    role, tr(locale, "Sequence", "Secuencia"), message.sequence));
                out.push(format!("ID: {} · {} {} · {} B", message.id, tr(locale, "Unix ms", "Unix ms"), message.created, message.bytes));
                let end = start.saturating_add(LINES_PER_PAGE).min(message.lines.len());
                out.push(format!("{} {} / {} · {} {}–{} / {}", tr(locale, "Review page", "Página de revisión"), page+1,
                    self.pages.len(), tr(locale, "Escaped lines", "Líneas escapadas"), start+1, end, message.lines.len()));
                // Each line is a separate inert label, with an ordinal to keep
                // repeated strings distinct in native keyed list projections.
                for (offset, line) in message.lines[start..end].iter().enumerate() {
                    out.push(format!("{:04} | {line}", start + offset + 1));
                }
            }
        } else {
            out.push(tr(locale, "No messages in supplied capture; no conclusion about conversation existence.",
                "Sin mensajes en la captura aportada; no demuestra que exista la conversación.").into());
        }
        out.push(tr(locale, "Escaped text only. No sending, reuse, clipboard action, rendering or authentication.",
            "Solo texto escapado. Sin envío, reutilización, acción de portapapeles, renderizado ni autenticación.").into());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn flag() -> AtomicBool { AtomicBool::new(false) }
    #[test]
    fn exact_cli_escapes_round_trip_and_never_split_tokens() -> io::Result<()> {
        let original = format!("{}\\\"\n\t\r'\u{202e}😀\0", "a".repeat(95));
        let escaped = original.escape_default().to_string();
        let (size, lines) = body_lines(&escaped, &flag()).map_err(|_| io::Error::other("body rejected"))?;
        assert_eq!(size, original.len());
        assert_eq!(lines.concat(), escaped);
        assert!(lines.iter().all(|s| s.is_ascii() && s.len() <= LINE && !s.chars().any(char::is_control)));
        assert!(lines[0].ends_with('a'));
        Ok(())
    }
    #[test]
    fn rejects_noncanonical_invalid_or_raw_controls() {
        for body in ["", "a\nb", "\u{202e}", "😀", "\\x1b", "\\u{D800}", "\\u{000a}", "\\u{61}", "\\", "\"", "'", "\\u{110000}"] {
            assert_eq!(body_lines(body, &flag()), Err(Failure::Invalid), "{body:?}");
        }
    }
    #[test]
    fn parse_scope_order_and_roles_are_strict() {
        for line in [
            "sequence=2 message=m role=tool created_ms=0 body=a\n",
            "sequence=1 message=m role=user created_ms=0 body=a\n",
            "sequence=2 message=m role=user created_ms=-1 body=a\n",
            "sequence=2 message=m role=user created_ms=0 body=a",
            "sequence=2 message=m role=user created_ms=0 body=a\nsequence=3 message=m role=assistant created_ms=0 body=b\n",
            "sequence=3 message=m role=user created_ms=0 body=a\nsequence=2 message=n role=user created_ms=0 body=b\n",
        ] { assert!(matches!(parse(line.as_bytes(), "c".into(), 1, &flag()), Err(Failure::Invalid))); }
    }
    #[test]
    fn full_body_pagination_and_empty_capture_are_distinct() -> io::Result<()> {
        let body = "a".repeat(2000);
        let raw = format!("sequence=3 message=m role=user created_ms=10 body={body}\r\nsequence=4 message=n role=assistant created_ms=11 body=b\n");
        let s = parse(raw.as_bytes(), "c".into(), 2, &flag()).map_err(|_| io::Error::other("parse failed"))?;
        assert_eq!(s.messages.len(), 2);
        assert_eq!(s.pages.len(), 5);
        assert_eq!(s.next(0), Some(1)); assert_eq!(s.previous(4), Some(3)); assert_eq!(s.next(4), None);
        assert!(s.lines(Locale::En, 4).join(" ").contains("Assistant"));
        assert!(!s.lines(Locale::En, 0).join(" ").contains("Assistant"));
        assert_eq!(s.messages[0].lines.concat(), body);
        let empty = parse(b"", "c".into(), 2, &flag()).map_err(|_| io::Error::other("empty failed"))?;
        assert!(empty.lines(Locale::Es, 0).join(" ").contains("Sin mensajes"));
        Ok(())
    }
    #[test]
    fn decoded_byte_and_capture_limits_apply() {
        assert!(matches!(body_lines(&"a".repeat(MAX_BODY_BYTES), &flag()), Ok((MAX_BODY_BYTES, _))));
        assert_eq!(body_lines(&"a".repeat(MAX_BODY_BYTES+1), &flag()), Err(Failure::Limit));
        let rows = (1..=17).map(|i| format!("sequence={i} message=m{i} role=user created_ms=0 body=x\n")).collect::<String>();
        assert!(matches!(parse(rows.as_bytes(), "c".into(), 0, &flag()), Err(Failure::Limit)));
        assert!(matches!(parse(&vec![0; MAX_CAPTURE_BYTES+1], "c".into(), 0, &flag()), Err(Failure::Limit)));
    }
    #[test]
    fn arguments_are_passive_bounded_and_cancel_before_io() -> io::Result<()> {
        let args = |values: &[&str]| values.iter().map(OsString::from).collect();
        let (rest, capture) = split_startup_args(args(&["fixtures", "--history-capture", "missing", "chat-1", "3"]))?;
        assert_eq!(rest, vec![OsString::from("fixtures")]);
        let Some(capture) = capture else { panic!("missing capture"); };
        assert!(matches!(capture.run(&AtomicBool::new(true)), Err(Failure::Cancelled)));
        assert!(split_startup_args(args(&["fixtures", "--history-capture", "f", "../c", "3"])).is_err());
        assert!(split_startup_args(args(&["fixtures", "--history-capture", "f", "c", "-1"])).is_err());
        Ok(())
    }
}
