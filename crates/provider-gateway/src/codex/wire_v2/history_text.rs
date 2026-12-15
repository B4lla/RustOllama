//! Explicit local-only sanitized text import of a verified native history.
//! No transcript is sent back to Codex; no native tools, reasoning, paths,
//! attachments, or raw provider ids are persisted as messages.
use super::{body, checked_id, Error, Host, history::{ItemMeta, Kind}, threads::Verified};
use crate::{codex::{ConnectionId, NativeThreadRef}, lifecycle::{Digest, Lease}, ThreadBinding};
use ai_domain::{EvidenceId, MessageId, SessionId};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};

const MAX_MESSAGE: usize = 65_536;
const MAX_BATCH: usize = 1024;
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_TTL: u64 = 120_000;

#[derive(Clone, PartialEq, Eq)]
pub struct Review {
    pub lease: Lease,
    pub connection: ConnectionId,
    pub binding: ThreadBinding,
    pub native: NativeThreadRef,
    pub revision: Digest,
    pub local_session: SessionId,
    pub evidence: EvidenceId,
    pub expires_ms: u64,
    pub confirmed_local_copy: bool,
}
impl Review {
    pub(crate) fn check(&self, lease: &Lease, connection: &ConnectionId, binding: &ThreadBinding,
        proof: &Verified, now: u64) -> Result<(), Error> {
        let revision: Digest = Sha256::digest(proof.items_revision().ok_or(Error::Unsupported)?.as_bytes()).into();
        if &self.lease != lease || &self.connection != connection || &self.binding != binding
            || &self.native != proof.native() || self.revision != revision
            || !self.confirmed_local_copy || self.evidence == *proof.evidence()
            || now >= self.expires_ms || self.expires_ms > lease.deadline_ms
            || self.expires_ms - now > MAX_TTL {
            return Err(Error::Correlation);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role { User, Assistant }
pub struct MessageView<'a> {
    pub id: &'a MessageId,
    pub role: Role,
    pub text: &'a str,
    pub item: Digest,
    pub turn: Digest,
    pub created_ms: Option<u64>,
}
#[derive(Clone, PartialEq, Eq)]
pub struct Message {
    pub id: MessageId,
    pub role: Role,
    pub created_ms: Option<u64>,
    pub item: Digest,
    pub turn: Digest,
    pub redacted: bool,
    body: String,
}
impl Message { pub fn body(&self) -> &str { &self.body } }
impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("HistoryMessage(redacted)") }
}
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct Batch {
    messages: Vec<Message>,
    omitted_messages: usize,
    bytes: usize,
}
impl Batch {
    pub fn messages(&self) -> &[Message] { &self.messages }
    pub fn omitted_messages(&self) -> usize { self.omitted_messages }
    pub(crate) fn extend(&mut self, other: Self) -> Result<(), Error> {
        let count = self.messages.len().checked_add(other.messages.len()).ok_or(Error::Limit)?;
        let bytes = self.bytes.checked_add(other.bytes).ok_or(Error::Limit)?;
        let omitted = self.omitted_messages.checked_add(other.omitted_messages).ok_or(Error::Limit)?;
        if count > MAX_BATCH || bytes > MAX_BYTES || count + omitted > 4096 { return Err(Error::Limit); }
        self.messages.extend(other.messages);
        self.bytes = bytes;
        self.omitted_messages = omitted;
        Ok(())
    }
}

#[derive(Deserialize)]
struct Items { data: Vec<Entry> }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry { turn_id: String, item: WireItem }
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum WireItem {
    UserMessage { id: String, content: Vec<Input> },
    AgentMessage { id: String, text: String,
        moderation: Option<serde::de::IgnoredAny>,
        delivery: Option<serde::de::IgnoredAny>,
        questions: Option<serde::de::IgnoredAny> },
    #[serde(other)]
    Other,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    #[serde(rename = "type")]
    kind: String,
    text: Option<String>,
    #[serde(default)]
    text_elements: Vec<serde::de::IgnoredAny>,
}
fn text(item: &WireItem) -> Option<(Role, &str)> {
    match item {
        WireItem::UserMessage { content, .. } => {
            let [input] = content.as_slice() else { return None; };
            if input.kind != "text" || !input.text_elements.is_empty() { return None; }
            Some((Role::User, input.text.as_deref()?))
        },
        WireItem::AgentMessage { text, moderation: None, delivery: None, questions: None, .. } =>
            Some((Role::Assistant, text.as_str())),
        _ => None,
    }
}
/// Hash exact plain user/assistant messages before any redaction or
/// import. No text or tool contents are retained by the resume verifier.
pub(super) fn fingerprints(line:&str,metadata:&[ItemMeta])->Result<Vec<Digest>,Error>{
    let items:Items=body(line,false)?;
    if items.data.len()!=metadata.len(){return Err(Error::Correlation);}
    let mut out=Vec::new();
    for (entry,meta) in items.data.into_iter().zip(metadata){
        let turn:Digest=Sha256::digest(checked_id(&entry.turn_id)?.as_bytes()).into();
        if turn!=meta.turn{return Err(Error::Correlation);}
        let raw_id=match (&entry.item,meta.kind){
            (WireItem::UserMessage{id,..},Kind::UserMessage)|(WireItem::AgentMessage{id,..},Kind::AgentMessage)=>id,
            (WireItem::Other,kind) if !matches!(kind,Kind::UserMessage|Kind::AgentMessage)=>continue,
            _=>return Err(Error::Correlation),
        };
        let item:Digest=Sha256::digest(checked_id(raw_id)?.as_bytes()).into();
        if item!=meta.key{return Err(Error::Correlation);}
        let (role,raw)=text(&entry.item).ok_or(Error::Unsupported)?;
        out.push(super::history::message_fingerprint(role==Role::Assistant,raw)?);
    }
    Ok(out)
}
fn message_id(binding: &ThreadBinding, turn: Digest, item: Digest) -> Result<MessageId, Error> {
    let mut h = Sha256::new();
    h.update(b"rust-ai/codex-history-message/v1");
    h.update((binding.id().as_str().len() as u64).to_le_bytes());
    h.update(binding.id().as_str().as_bytes());
    h.update(turn);
    h.update(item);
    let digest: Digest = h.finalize().into();
    let mut label = String::from("codex-");
    for byte in digest { use std::fmt::Write; write!(&mut label, "{byte:02x}").map_err(|_| Error::Decode)?; }
    MessageId::parse(&label).map_err(|_| Error::Decode)
}
pub(super) fn decode(line: &str, review: &Review, metadata: &[ItemMeta],
    host: &mut impl Host) -> Result<Batch, Error> {
    let items: Items = body(line, false)?;
    if items.data.len() != metadata.len() { return Err(Error::Correlation); }
    let mut batch = Batch::default();
    for (entry, meta) in items.data.into_iter().zip(metadata) {
        let turn: Digest = Sha256::digest(checked_id(&entry.turn_id)?.as_bytes()).into();
        if turn != meta.turn { return Err(Error::Correlation); }
        let raw_id = match (&entry.item, meta.kind) {
            (WireItem::UserMessage { id, .. }, Kind::UserMessage) | (WireItem::AgentMessage { id, .. }, Kind::AgentMessage) => id,
            (WireItem::Other, kind) if !matches!(kind, Kind::UserMessage | Kind::AgentMessage) => continue,
            _ => return Err(Error::Correlation),
        };
        let item: Digest = Sha256::digest(checked_id(raw_id)?.as_bytes()).into();
        if item != meta.key { return Err(Error::Correlation); }
        let Some((role, raw)) = text(&entry.item) else { batch.omitted_messages += 1; continue; };
        if raw.is_empty() || raw.len() > MAX_MESSAGE || raw.contains('\0') {
            batch.omitted_messages += 1;
            continue;
        }
        let id = message_id(&review.binding, turn, item)?;
        let created_ms = meta.completed_ms.or(meta.started_ms);
        let Some(body) = host.review_history_message(review, MessageView {
            id: &id, role, text: raw, item, turn, created_ms,
        })? else { batch.omitted_messages += 1; continue; };
        if body.is_empty() || body.len() > MAX_MESSAGE || body.contains('\0') { return Err(Error::Decode); }
        let bytes = body.len();
        let message = Message { id, role, created_ms, item, turn, redacted: body != raw, body };
        batch.extend(Batch { messages: vec![message], omitted_messages: 0, bytes })?;
    }
    Ok(batch)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    fn parse(value: &str) -> WireItem { serde_json::from_str(value).unwrap() }
    #[test]
    fn only_plain_user_and_agent_messages_are_importable() {
        let u = parse(r#"{"id":"u","type":"userMessage","content":[{"type":"text","text":"Hola"}]}"#);
        assert_eq!(text(&u), Some((Role::User,"Hola")));
        let a = parse(r#"{"id":"a","type":"agentMessage","text":"Respuesta"}"#);
        assert_eq!(text(&a), Some((Role::Assistant,"Respuesta")));
        for s in [
            r#"{"id":"x","type":"userMessage","content":[{"type":"text","text":"x"},{"type":"image","url":"private"}]}"#,
            r#"{"id":"x","type":"userMessage","content":[{"type":"text","text":"x","text_elements":[{}]}]}"#,
            r#"{"id":"x","type":"agentMessage","text":"x","moderation":{}}"#,
            r#"{"id":"x","type":"reasoning","text":"private"}"#,
            r#"{"id":"x","type":"commandExecution","text":"private"}"#,
        ] { assert!(text(&parse(s)).is_none()); }
    }
    #[test]
    fn batch_limits_are_checked_before_mutation() {
        let mut b = Batch { bytes: MAX_BYTES, ..Batch::default() };
        assert_eq!(b.extend(Batch { bytes: 1, ..Batch::default() }), Err(Error::Limit));
        assert_eq!(b.bytes, MAX_BYTES);
        let mut b = Batch::default();
        assert_eq!(b.extend(Batch { omitted_messages: 4097, ..Batch::default() }), Err(Error::Limit));
        assert_eq!(b.omitted_messages(), 0);
    }
}
