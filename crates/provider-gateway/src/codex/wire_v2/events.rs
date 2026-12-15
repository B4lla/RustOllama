//! Pinned v2 item and ordering projection. Only public metadata/evidence;
//! never retain or forward raw reasoning content. Unknown items fail closed.
use super::{Error, Host, Method, NativeTurnRef, body, checked_id};
use crate::lifecycle::{Digest, dispatch::transport::Decoded};
use ai_domain::{EvidenceId, MessageId};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};
use std::collections::{HashMap, HashSet};

const MAX_ITEMS: usize = 4096;
const MAX_PUBLIC_BYTES: usize = 64 * 1024;
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Key(Digest);
impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ItemKey(redacted)")
    }
}
impl Key {
    pub(crate) fn new(raw: &str) -> Result<Self, Error> {
        checked_id(raw)?;
        Ok(Self(Sha256::digest(raw.as_bytes()).into()))
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    UserMessage,
    AgentMessage,
    Plan,
    Reasoning,
    CommandExecution,
    FileChange,
    ContextCompaction,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EffectStatus {
    InProgress,
    Completed,
    Failed,
    Declined,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Started,
    Completed,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Status {
    Idle,
    Active,
    SystemError,
    NotLoaded,
}

#[derive(Deserialize)]
pub(super) struct Header {
    #[serde(rename = "type")]
    kind: Kind,
    id: String,
}
#[derive(Deserialize)]
struct Item {
    #[serde(rename = "type")]
    kind: Kind,
    id: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    status: Option<EffectStatus>,
    changes: Option<Vec<super::file_changes::Change>>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ItemNotification {
    thread_id: String,
    turn_id: String,
    item: Item,
    started_at_ms: Option<u64>,
    completed_at_ms: Option<u64>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrivateDelta {
    thread_id: String,
    turn_id: String,
    item_id: String,
    // These fields are parsed only for shape, never materialized or returned.
    delta: Option<serde::de::IgnoredAny>,
    content_index: Option<u64>,
    summary_index: Option<u64>,
}
#[derive(Deserialize)]
struct Notice {
    thread: HeaderThread,
}
#[derive(Deserialize)]
struct HeaderThread {
    id: String,
    turns: Vec<serde::de::IgnoredAny>,
    status: Status,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StatusNotice {
    thread_id: String,
    status: Status,
}

pub struct ItemView<'a> {
    pub key: Key,
    pub kind: Kind,
    pub stage: Stage,
    pub timestamp_ms: u64,
    pub public_text: Option<&'a str>,
    pub effect_status: Option<EffectStatus>,
}

/// Principal-reviewed replacement of a visible assistant item's text.
/// Never includes private reasoning, command output or user messages.
/// A host may omit a preview; it must not expose secrets split across deltas.
#[derive(Clone, PartialEq, Eq)]
pub struct PublicText {
    pub(crate) id: MessageId,
    pub(crate) key: Key,
    pub(crate) complete: bool,
    pub(crate) body: String,
}
impl std::fmt::Debug for PublicText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PublicText(redacted)")
    }
}
impl PublicText {
    pub fn id(&self) -> &MessageId {
        &self.id
    }
    pub fn complete(&self) -> bool {
        self.complete
    }
    pub fn body(&self) -> &str {
        &self.body
    }
}
pub struct TextReview<'a> {
    pub id: &'a MessageId,
    pub key: Key,
    pub complete: bool,
    /// Untrusted borrowed input. For delta, return a reviewed full
    /// replacement, not the fragment itself. No publication here.
    pub input: &'a str,
}
pub(crate) fn review_text(
    binding: &crate::ThreadBinding,
    raw_turn: &str,
    key: Key,
    complete: bool,
    input: &str,
    host: &mut impl Host,
    thread: &super::NativeThreadRef,
    turn: &NativeTurnRef,
) -> Result<Option<PublicText>, Error> {
    let digest: Digest = Sha256::digest(checked_id(raw_turn)?.as_bytes()).into();
    let id = super::history_text::message_id(binding, digest, key.0)?;
    let Some(body) = host.review_public_text(
        thread,
        turn,
        TextReview {
            id: &id,
            key,
            complete,
            input,
        },
    )?
    else {
        return Ok(None);
    };
    if body.len() > MAX_PUBLIC_BYTES || body.contains('\0') || (complete && body.is_empty()) {
        return Err(Error::Limit);
    }
    Ok(Some(PublicText {
        id,
        key,
        complete,
        body,
    }))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Lifecycle {
        key: Key,
        kind: Kind,
        stage: Stage,
        evidence: Option<EvidenceId>,
    },
    Delta {
        key: Key,
        kind: Kind,
        evidence: Option<EvidenceId>,
    },
}
fn effect_shape(item: &Item, stage: Stage) -> Result<(), Error> {
    match item.kind {
        Kind::CommandExecution | Kind::FileChange => {
            let status = item.status.ok_or(Error::Decode)?;
            if (stage == Stage::Started) != (status == EffectStatus::InProgress) {
                return Err(Error::Decode);
            }
        }
        Kind::AgentMessage | Kind::Plan => {
            if item
                .text
                .as_ref()
                .is_none_or(|t| t.len() > MAX_PUBLIC_BYTES)
            {
                return Err(Error::Limit);
            }
        }
        _ => {}
    }
    Ok(())
}
pub(super) fn decode(
    method: Method,
    line: &str,
    binding: &crate::ThreadBinding,
    host: &mut impl Host,
) -> Result<Decoded, Error> {
    match method {
        Method::ThreadStarted => {
            let v: Notice = body(line, true)?;
            if !v.thread.turns.is_empty() || v.thread.status != Status::Idle {
                return Err(Error::Unsupported);
            }
            Ok(Decoded::ThreadNotice(Key::new(&v.thread.id)?))
        }
        Method::ThreadStatus => {
            let v: StatusNotice = body(line, true)?;
            Ok(Decoded::ThreadStatus {
                thread: host.thread(checked_id(&v.thread_id)?)?,
                status: v.status,
            })
        }
        Method::ItemStarted | Method::ItemCompleted => {
            let v: ItemNotification = body(line, true)?;
            let stage = if method == Method::ItemStarted {
                Stage::Started
            } else {
                Stage::Completed
            };
            let timestamp_ms = match stage {
                Stage::Started => v.started_at_ms,
                Stage::Completed => v.completed_at_ms,
            }
            .ok_or(Error::Decode)?;
            let key = Key::new(&v.item.id)?;
            effect_shape(&v.item, stage)?;
            let thread = host.thread(checked_id(&v.thread_id)?)?;
            let turn = host.turn(checked_id(&v.turn_id)?)?;
            // No content from private reasoning or user message reaches sink.
            let evidence = if v.item.kind == Kind::FileChange {
                let changes = v.item.changes.as_deref().ok_or(Error::Decode)?;
                let view = super::file_changes::view(
                    key,
                    stage,
                    timestamp_ms,
                    v.item.status.ok_or(Error::Decode)?,
                    changes,
                )?;
                Some(host.file_change(&thread, &turn, view)?)
            } else if matches!(v.item.kind, Kind::Reasoning | Kind::UserMessage) {
                None
            } else {
                let public_text = if matches!(v.item.kind, Kind::AgentMessage | Kind::Plan) {
                    v.item.text.as_deref()
                } else {
                    None
                };
                Some(host.item(
                    &thread,
                    &turn,
                    ItemView {
                        key,
                        kind: v.item.kind,
                        stage,
                        timestamp_ms,
                        public_text,
                        effect_status: v.item.status,
                    },
                )?)
            };
            let event = Event::Lifecycle {
                key,
                kind: v.item.kind,
                stage,
                evidence,
            };
            if v.item.kind == Kind::AgentMessage && stage == Stage::Completed {
                let input = v.item.text.as_deref().ok_or(Error::Decode)?;
                let text =
                    review_text(binding, &v.turn_id, key, true, input, host, &thread, &turn)?;
                Ok(Decoded::PublicStream {
                    thread,
                    turn,
                    event,
                    text,
                })
            } else {
                Ok(Decoded::StreamItem {
                    thread,
                    turn,
                    event,
                })
            }
        }
        Method::ReasoningDelta | Method::ReasoningSummaryDelta | Method::ReasoningPart => {
            let v: PrivateDelta = body(line, true)?;
            let valid = match method {
                Method::ReasoningDelta => v.delta.is_some() && v.content_index.is_some(),
                Method::ReasoningSummaryDelta => v.delta.is_some() && v.summary_index.is_some(),
                Method::ReasoningPart => v.summary_index.is_some(),
                _ => false,
            };
            if !valid {
                return Err(Error::Decode);
            }
            Ok(Decoded::StreamItem {
                thread: host.thread(checked_id(&v.thread_id)?)?,
                turn: host.turn(checked_id(&v.turn_id)?)?,
                event: Event::Delta {
                    key: Key::new(&v.item_id)?,
                    kind: Kind::Reasoning,
                    evidence: None,
                },
            })
        }
        _ => Err(Error::Unsupported),
    }
}
pub(super) fn terminal_items(headers: Vec<Header>) -> Result<Vec<(Key, Kind)>, Error> {
    if headers.len() > MAX_ITEMS {
        return Err(Error::Limit);
    }
    let mut keys = HashSet::new();
    let mut result = Vec::new();
    for h in headers {
        let key = Key::new(&h.id)?;
        if !keys.insert(key) {
            return Err(Error::Correlation);
        }
        result.push((key, h.kind));
    }
    Ok(result)
}

/// Per-lease tracking. Early start notifications are merely observations,
/// not RPC acknowledgements, permits, or proof of a terminal. No raw text.
#[derive(Default)]
pub(crate) struct Tracker {
    thread_notice: Option<Key>,
    confirmed_thread: Option<Key>,
    turn_notice: Option<NativeTurnRef>,
    confirmed_turn: Option<NativeTurnRef>,
    items: HashMap<Key, (Kind, Stage)>,
    legacy_compaction_observed: bool,
}
impl Tracker {
    pub(crate) fn notice_thread(&mut self, key: Key) -> Result<(), Error> {
        if self.thread_notice.is_some() || self.confirmed_thread.is_some_and(|k| k != key) {
            return Err(Error::Correlation);
        }
        self.thread_notice = Some(key);
        Ok(())
    }
    pub(crate) fn confirm_thread(&mut self, key: Key) -> Result<(), Error> {
        if self.confirmed_thread.is_some() || self.thread_notice.is_some_and(|k| k != key) {
            return Err(Error::Correlation);
        }
        self.confirmed_thread = Some(key);
        Ok(())
    }
    pub(crate) fn notice_turn(&mut self, turn: NativeTurnRef) -> Result<(), Error> {
        if self.turn_notice.is_some() || self.confirmed_turn.as_ref().is_some_and(|t| t != &turn) {
            return Err(Error::Correlation);
        }
        self.turn_notice = Some(turn);
        Ok(())
    }
    pub(crate) fn confirm_turn(&mut self, turn: &NativeTurnRef) -> Result<(), Error> {
        if self.confirmed_turn.is_some() || self.turn_notice.as_ref().is_some_and(|t| t != turn) {
            return Err(Error::Correlation);
        }
        self.confirmed_turn = Some(turn.clone());
        Ok(())
    }
    pub(crate) fn accept(&mut self, event: Event) -> Result<Option<EvidenceId>, Error> {
        if self.confirmed_turn.is_none() {
            return Err(Error::Correlation);
        }
        match event {
            Event::Lifecycle {
                key,
                kind,
                stage,
                evidence,
            } => {
                if matches!(kind, Kind::Reasoning | Kind::UserMessage) && evidence.is_some() {
                    return Err(Error::Unsupported);
                }
                match (self.items.get(&key), stage) {
                    (None, Stage::Started) | (None, Stage::Completed)
                        if stage == Stage::Started || kind == Kind::UserMessage =>
                    {
                        if self.items.len() >= MAX_ITEMS {
                            return Err(Error::Limit);
                        }
                    }
                    (Some((actual, Stage::Started)), Stage::Completed) if *actual == kind => {}
                    _ => return Err(Error::Correlation),
                }
                self.items.insert(key, (kind, stage));
                Ok(evidence)
            }
            Event::Delta {
                key,
                kind,
                evidence,
            } => {
                if kind == Kind::Reasoning && evidence.is_some() {
                    return Err(Error::Unsupported);
                }
                if self.items.get(&key) != Some(&(kind, Stage::Started)) {
                    return Err(Error::Correlation);
                }
                Ok(evidence)
            }
        }
    }
    pub(crate) fn note_compaction(&mut self) -> Result<(), Error> {
        if self.confirmed_turn.is_none() {
            return Err(Error::Correlation);
        }
        // No ID in the legacy event; never count repeated notices as items.
        self.legacy_compaction_observed = true;
        Ok(())
    }
    pub(crate) fn compaction_observations(&self) -> super::auto_compact::Observations {
        super::auto_compact::Observations {
            completed_items: self
                .items
                .values()
                .filter(|(kind, stage)| {
                    *kind == Kind::ContextCompaction && *stage == Stage::Completed
                })
                .count(),
            legacy_notice_seen: self.legacy_compaction_observed,
        }
    }
    pub(crate) fn finish(&self, embedded: &[(Key, Kind)]) -> Result<(), Error> {
        if self
            .items
            .values()
            .any(|(_, stage)| *stage != Stage::Completed)
        {
            return Err(Error::Correlation);
        }
        let mut keys = HashSet::new();
        for (key, kind) in embedded {
            if !keys.insert(*key) || self.items.get(key) != Some(&(*kind, Stage::Completed)) {
                return Err(Error::Correlation);
            }
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    fn key(s: &str) -> Key {
        Key::new(s).unwrap()
    }
    fn turn(s: &str) -> NativeTurnRef {
        NativeTurnRef::parse(s).unwrap()
    }
    fn life(k: Key, kind: Kind, stage: Stage) -> Event {
        Event::Lifecycle {
            key: k,
            kind,
            stage,
            evidence: None,
        }
    }
    fn tracker() -> Tracker {
        let mut t = Tracker::default();
        t.confirm_turn(&turn("turn")).unwrap();
        t
    }
    #[test]
    fn early_notifications_must_match_later_rpc() {
        let mut t = Tracker::default();
        t.notice_thread(key("native")).unwrap();
        assert_eq!(t.confirm_thread(key("foreign")), Err(Error::Correlation));
        t.confirm_thread(key("native")).unwrap();
        t.notice_turn(turn("turn")).unwrap();
        assert_eq!(t.confirm_turn(&turn("other")), Err(Error::Correlation));
        t.confirm_turn(&turn("turn")).unwrap();
        assert!(t.notice_turn(turn("turn")).is_err());
    }
    #[test]
    fn item_delta_must_follow_start_and_precede_completion() {
        let mut t = tracker();
        let k = key("item");
        let delta = Event::Delta {
            key: k,
            kind: Kind::AgentMessage,
            evidence: None,
        };
        assert!(t.accept(delta.clone()).is_err());
        t.accept(life(k, Kind::AgentMessage, Stage::Started))
            .unwrap();
        assert!(t.accept(delta.clone()).is_ok());
        assert!(t.finish(&[]).is_err());
        assert!(
            t.accept(life(k, Kind::CommandExecution, Stage::Completed))
                .is_err()
        );
        t.accept(life(k, Kind::AgentMessage, Stage::Completed))
            .unwrap();
        assert!(t.accept(delta).is_err());
        assert!(t.finish(&[(k, Kind::AgentMessage)]).is_ok());
        assert!(t.finish(&[(k, Kind::CommandExecution)]).is_err());
    }
    #[test]
    fn completed_only_user_message_is_supported_but_not_unseen_effects() {
        let mut t = tracker();
        let k = key("user");
        t.accept(life(k, Kind::UserMessage, Stage::Completed))
            .unwrap();
        assert!(
            t.accept(life(k, Kind::UserMessage, Stage::Completed))
                .is_err()
        );
        assert!(
            t.accept(life(key("cmd"), Kind::CommandExecution, Stage::Completed))
                .is_err()
        );
        assert!(t.finish(&[(key("unknown"), Kind::AgentMessage)]).is_err());
    }
    #[test]
    fn reasoning_evidence_cannot_escape_tracker() {
        let mut t = tracker();
        let k = key("reasoning");
        t.accept(life(k, Kind::Reasoning, Stage::Started)).unwrap();
        let event = Event::Delta {
            key: k,
            kind: Kind::Reasoning,
            evidence: Some(EvidenceId::parse("private").unwrap()),
        };
        assert_eq!(t.accept(event), Err(Error::Unsupported));
        assert_eq!(
            t.accept(Event::Delta {
                key: k,
                kind: Kind::Reasoning,
                evidence: None
            }),
            Ok(None)
        );
        t.accept(life(k, Kind::Reasoning, Stage::Completed))
            .unwrap();
        assert!(t.finish(&[]).is_ok());
    }
    #[test]
    fn terminal_headers_are_bounded_and_unique() {
        let headers: Vec<Header> = serde_json::from_str(
            r#"[{"type":"agentMessage","id":"a"},{"type":"agentMessage","id":"a"}]"#,
        )
        .unwrap();
        assert_eq!(terminal_items(headers), Err(Error::Correlation));
        assert!(serde_json::from_str::<Header>(r#"{"type":"unknown","id":"a"}"#).is_err());
    }
}

#[cfg(test)]
mod auto_compaction_tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[test]
    fn legacy_notice_does_not_count_as_completed_item() {
        let mut tracker = Tracker::default();
        assert!(tracker.note_compaction().is_err());
        tracker
            .confirm_turn(&NativeTurnRef::parse("turn").unwrap())
            .unwrap();
        tracker.note_compaction().unwrap();
        tracker.note_compaction().unwrap();
        assert_eq!(tracker.compaction_observations().completed_items, 0);
        let key = Key::new("compact").unwrap();
        tracker
            .accept(Event::Lifecycle {
                key,
                kind: Kind::ContextCompaction,
                stage: Stage::Started,
                evidence: None,
            })
            .unwrap();
        assert_eq!(tracker.compaction_observations().completed_items, 0);
        tracker
            .accept(Event::Lifecycle {
                key,
                kind: Kind::ContextCompaction,
                stage: Stage::Completed,
                evidence: None,
            })
            .unwrap();
        assert_eq!(tracker.compaction_observations().completed_items, 1);
        assert!(tracker.compaction_observations().legacy_notice_seen);
        tracker.finish(&[(key, Kind::ContextCompaction)]).unwrap();
    }
}
