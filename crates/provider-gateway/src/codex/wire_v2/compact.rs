//! Pinned v2 compact request and single-use observation state machine.
//! No slash commands, config changes, model inference requests or raw logs.
//! ACK is not completion; neither a compacted notification nor a reduced
//! token count substitutes for a completed contextCompaction item and turn.
use super::{Error, Incoming, Method, body, checked_id};
use serde::Deserialize;

const MAX_EVENTS: usize = 1024;
#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum TurnStatus {
    InProgress,
    Completed,
    Failed,
    Interrupted,
}
#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Kind {
    ContextCompaction,
}
#[derive(Deserialize)]
struct Item {
    id: String,
    #[serde(rename = "type")]
    kind: Kind,
}
#[derive(Deserialize)]
struct Turn {
    id: String,
    status: TurnStatus,
    items: Vec<Item>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TurnNotice {
    thread_id: String,
    turn: Turn,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ItemNotice {
    thread_id: String,
    turn_id: String,
    item: Item,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Scoped {
    thread_id: String,
    turn_id: String,
}
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Status {
    Idle,
    Active,
    NotLoaded,
    SystemError,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StatusNotice {
    thread_id: String,
    status: Status,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Progress {
    Observation,
    Ack,
}

/// Request/response state belongs to one physical connection, one exclusive
/// maintenance lease and one RPC ID. The process owner enforces that scope.
pub(crate) struct Wire {
    thread: String,
    rpc: u64,
    ack: bool,
    turn: Option<String>,
    item: Option<String>,
    item_completed: bool,
    terminal: bool,
    legacy: bool,
    events: usize,
}
impl Wire {
    pub(crate) fn new(thread: &str, rpc: u64) -> Result<Self, Error> {
        checked_id(thread)?;
        if rpc == 0 {
            return Err(Error::Correlation);
        }
        Ok(Self {
            thread: thread.to_owned(),
            rpc,
            ack: false,
            turn: None,
            item: None,
            item_completed: false,
            terminal: false,
            legacy: false,
            events: 0,
        })
    }
    pub(crate) fn request(&self) -> Result<Vec<u8>, Error> {
        let mut bytes = serde_json::to_vec(&serde_json::json!({
            "id": self.rpc, "method": "thread/compact/start",
            "params": {"threadId": self.thread}
        }))
        .map_err(|_| Error::Decode)?;
        bytes.push(b'\n');
        if bytes.len() > crate::framing::MAX_FRAME_BYTES {
            return Err(Error::Limit);
        }
        Ok(bytes)
    }
    fn thread(&self, thread: &str) -> Result<(), Error> {
        if self.thread != checked_id(thread)? {
            return Err(Error::Correlation);
        }
        Ok(())
    }
    fn scoped(&self, thread: &str, turn: &str) -> Result<(), Error> {
        self.thread(thread)?;
        if self.turn.as_deref() != Some(checked_id(turn)?) {
            return Err(Error::Correlation);
        }
        Ok(())
    }

    /// A successful reply can precede or follow the item and terminal events.
    /// Unknown effects, other turns, malformed events and duplicate RPCs are
    /// fatal to this maintenance operation. No automatic replay.
    pub(crate) fn accept(&mut self, line: &str) -> Result<Progress, Error> {
        if self.events >= MAX_EVENTS {
            return Err(Error::Limit);
        }
        let incoming = super::super::classify_line(line.as_bytes()).map_err(|_| Error::Decode)?;
        match incoming {
            Incoming::Success(id) => {
                if id != self.rpc || self.ack {
                    return Err(Error::Correlation);
                }
                let v: std::collections::BTreeMap<String, serde::de::IgnoredAny> =
                    body(line, false)?;
                if !v.is_empty() {
                    return Err(Error::Decode);
                }
                self.ack = true;
                self.events += 1;
                return Ok(Progress::Ack);
            }
            Incoming::Notification(Method::TurnStarted) => {
                let v: TurnNotice = body(line, true)?;
                self.thread(&v.thread_id)?;
                checked_id(&v.turn.id)?;
                if self.turn.is_some()
                    || v.turn.status != TurnStatus::InProgress
                    || !v.turn.items.is_empty()
                {
                    return Err(Error::Correlation);
                }
                self.turn = Some(v.turn.id);
            }
            Incoming::Notification(method @ (Method::ItemStarted | Method::ItemCompleted)) => {
                let v: ItemNotice = body(line, true)?;
                self.scoped(&v.thread_id, &v.turn_id)?;
                checked_id(&v.item.id)?;
                if self.terminal || v.item.kind != Kind::ContextCompaction {
                    return Err(Error::Correlation);
                }
                if method == Method::ItemStarted {
                    if self.item.is_some() {
                        return Err(Error::Correlation);
                    }
                    self.item = Some(v.item.id);
                } else {
                    if self.item.as_deref() != Some(v.item.id.as_str()) || self.item_completed {
                        return Err(Error::Correlation);
                    }
                    self.item_completed = true;
                }
            }
            Incoming::Notification(Method::TurnCompleted) => {
                let v: TurnNotice = body(line, true)?;
                self.scoped(&v.thread_id, &v.turn.id)?;
                if self.terminal
                    || !self.item_completed
                    || v.turn.status != TurnStatus::Completed
                    || v.turn.items.len() > 1
                {
                    return Err(Error::Correlation);
                }
                if let Some(item) = v.turn.items.first() {
                    if self.item.as_deref() != Some(item.id.as_str())
                        || item.kind != Kind::ContextCompaction
                    {
                        return Err(Error::Correlation);
                    }
                }
                self.terminal = true;
            }
            Incoming::Notification(Method::ContextCompacted) => {
                let v: Scoped = body(line, true)?;
                self.scoped(&v.thread_id, &v.turn_id)?;
                if self.legacy {
                    return Err(Error::Correlation);
                }
                // Deprecated informational event only; no completion claim.
                self.legacy = true;
            }
            Incoming::Notification(Method::ThreadStatus) => {
                let v: StatusNotice = body(line, true)?;
                self.thread(&v.thread_id)?;
                if matches!(v.status, Status::NotLoaded | Status::SystemError) {
                    return Err(Error::Correlation);
                }
            }
            Incoming::Notification(Method::TokenUsage) => {
                let v: super::TokenNotification = body(line, true)?;
                self.scoped(&v.thread_id, &v.turn_id)?;
                // Deliberately do not use cumulative or last token counters
                // as occupied context, nor retain or project their values.
                let _ = v.token_usage;
            }
            Incoming::ErrorReply(_) | Incoming::ServerRequest(_) => return Err(Error::Unsupported),
            _ => return Err(Error::Unsupported),
        }
        self.events += 1;
        Ok(Progress::Observation)
    }
    pub(crate) fn completed_turn(&self) -> Option<&str> {
        if self.ack && self.terminal && self.item_completed {
            self.turn.as_deref()
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    const ACK: &str = r#"{"id":7,"result":{}}"#;
    const START: &str = r#"{"method":"turn/started","params":{"threadId":"thread","turn":{"id":"turn","status":"inProgress","items":[]}}}"#;
    const ITEM: &str = r#"{"method":"item/started","params":{"threadId":"thread","turnId":"turn","item":{"type":"contextCompaction","id":"item"}}}"#;
    const ITEM_DONE: &str = r#"{"method":"item/completed","params":{"threadId":"thread","turnId":"turn","item":{"type":"contextCompaction","id":"item"}}}"#;
    const DONE: &str = r#"{"method":"turn/completed","params":{"threadId":"thread","turn":{"id":"turn","status":"completed","items":[{"type":"contextCompaction","id":"item"}]}}}"#;
    const LEGACY: &str =
        r#"{"method":"thread/compacted","params":{"threadId":"thread","turnId":"turn"}}"#;
    fn wire() -> Wire {
        Wire::new("thread", 7).unwrap()
    }
    #[test]
    fn exact_request_has_no_config_or_extra_parameters() {
        let bytes = wire().request().unwrap();
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"id":7,"method":"thread/compact/start","params":{"threadId":"thread"}})
        );
    }
    #[test]
    fn ack_and_legacy_event_are_not_completion() {
        let mut w = wire();
        assert_eq!(w.accept(ACK), Ok(Progress::Ack));
        for line in [START, LEGACY, ITEM] {
            w.accept(line).unwrap();
        }
        assert!(w.completed_turn().is_none());
        assert!(w.accept(DONE).is_err());
        w.accept(ITEM_DONE).unwrap();
        assert!(w.completed_turn().is_none());
        w.accept(DONE).unwrap();
        assert_eq!(w.completed_turn(), Some("turn"));
    }
    #[test]
    fn terminal_may_arrive_before_ack_but_never_authorizes_completion_alone() {
        let mut w = wire();
        for line in [START, ITEM, ITEM_DONE, DONE] {
            w.accept(line).unwrap();
        }
        assert!(w.completed_turn().is_none());
        w.accept(ACK).unwrap();
        assert_eq!(w.completed_turn(), Some("turn"));
        assert!(w.accept(ACK).is_err());
    }
    #[test]
    fn rejects_foreign_thread_turn_and_item() {
        let mut w = wire();
        assert!(
            w.accept(&START.replace("\"threadId\":\"thread\"", "\"threadId\":\"other\""))
                .is_err()
        );
        w.accept(START).unwrap();
        assert!(
            w.accept(&ITEM.replace("\"turnId\":\"turn\"", "\"turnId\":\"other\""))
                .is_err()
        );
        w.accept(ITEM).unwrap();
        assert!(
            w.accept(&ITEM_DONE.replace("\"id\":\"item\"", "\"id\":\"other\""))
                .is_err()
        );
        w.accept(ITEM_DONE).unwrap();
        assert!(
            w.accept(&DONE.replace("\"id\":\"item\"", "\"id\":\"other\""))
                .is_err()
        );
    }
    #[test]
    fn tool_effect_and_failed_turn_never_become_clean_compaction() {
        let mut w = wire();
        w.accept(ACK).unwrap();
        w.accept(START).unwrap();
        assert!(
            w.accept(&ITEM.replace("contextCompaction", "commandExecution"))
                .is_err()
        );
        w.accept(ITEM).unwrap();
        w.accept(ITEM_DONE).unwrap();
        assert!(
            w.accept(&DONE.replace("\"status\":\"completed\"", "\"status\":\"failed\""))
                .is_err()
        );
        assert!(w.completed_turn().is_none());
        assert!(
            w.accept(r#"{"method":"item/commandExecution/requestApproval","id":9,"params":{}}"#)
                .is_err()
        );
    }
    #[test]
    fn ack_requires_exact_id_and_empty_result() {
        let mut w = wire();
        assert!(w.accept(r#"{"id":8,"result":{}}"#).is_err());
        assert!(w.accept(r#"{"id":7,"result":{"ok":true}}"#).is_err());
        assert!(
            w.accept(r#"{"id":7,"error":{"code":-1,"message":"redacted"}}"#)
                .is_err()
        );
        assert!(w.completed_turn().is_none());
    }
}
