//! Local runtime intents for one exact Codex run. No prompt, credentials,
//! native thread IDs, host evidence, approval flags or arbitrary RPC.
use ai_domain::{JobId, MessageId, RunId, SessionId};
use prost::Message;
pub const MAX_TEXT_CHUNK: usize = 1024;
pub const MAX_PUBLIC_MESSAGES: u32 = 128;
pub const MAX_WINDOWS: u32 = 16;
use crate::control::ControlError;
pub const VERSION: u32 = 1;
#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum Operation {
    Unknown = 0,
    Status = 1,
    Propose = 2,
    Withdraw = 3,
    ReadUsage = 4,
    ReadResponse = 5,
    /// Read-only current run discovery for an exact local session.
    Discover = 6,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum Action {
    Unknown = 0,
    RefreshQuota = 1,
    Interrupt = 2,
    SendSavedText = 3,
    Compact = 4,
    SendAttachments = 5,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum Phase {
    Unknown = 0,
    Ready = 1,
    Running = 2,
    Terminal = 3,
    Retained = 4,
    AttachmentReview = 5,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum Code {
    Unknown = 0,
    Ok = 1,
    Unavailable = 2,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum Outcome {
    Unknown = 0,
    Completed = 1,
    Interrupted = 2,
    Failed = 3,
    Uncertain = 4,
}
#[derive(Clone, PartialEq, prost::Message)]
pub struct Request {
    #[prost(uint32, tag = "1")]
    pub version: u32,
    #[prost(uint64, tag = "2")]
    pub sequence: u64,
    #[prost(enumeration = "Operation", tag = "3")]
    pub operation: i32,
    #[prost(string, tag = "4")]
    pub session: String,
    #[prost(string, tag = "5")]
    pub run: String,
    #[prost(uint64, tag = "6")]
    pub revision: u64,
    #[prost(enumeration = "Action", tag = "7")]
    pub action: i32,
    #[prost(uint64, tag = "8")]
    pub snapshot: u64,
    #[prost(uint32, tag = "9")]
    pub index: u32,
    #[prost(uint32, tag = "10")]
    pub offset: u32,
    #[prost(string, tag = "11")]
    pub message_id: String,
    #[prost(uint64, tag = "12")]
    pub message_sequence: u64,
    #[prost(string, tag = "13")]
    pub attachment_batch: String,
}
#[derive(Clone, PartialEq, prost::Message)]
pub struct Reply {
    #[prost(uint32, tag = "1")]
    pub version: u32,
    #[prost(uint64, tag = "2")]
    pub sequence: u64,
    #[prost(enumeration = "Code", tag = "3")]
    pub code: i32,
    #[prost(string, tag = "4")]
    pub session: String,
    #[prost(string, tag = "5")]
    pub run: String,
    #[prost(uint64, tag = "6")]
    pub revision: u64,
    #[prost(enumeration = "Phase", tag = "7")]
    pub phase: i32,
    #[prost(enumeration = "Action", repeated, tag = "8")]
    pub allowed: Vec<i32>,
    #[prost(enumeration = "Action", tag = "9")]
    pub pending: i32,
    #[prost(string, tag = "10")]
    pub account: String,
    #[prost(uint64, tag = "11")]
    pub account_epoch: u64,
    #[prost(uint64, tag = "12")]
    pub observed_ms: u64,
    #[prost(uint64, tag = "13")]
    pub expires_ms: u64,
    #[prost(uint64, tag = "14")]
    pub snapshot: u64,
    #[prost(uint32, tag = "15")]
    pub message_count: u32,
    #[prost(uint32, tag = "16")]
    pub omitted_completed: u32,
    #[prost(uint32, tag = "17")]
    pub window_count: u32,
    #[prost(message, optional, tag = "18")]
    pub usage: Option<UsagePage>,
    #[prost(message, optional, tag = "19")]
    pub response: Option<ResponseChunk>,
    #[prost(string, tag = "20")]
    pub pending_message_id: String,
    #[prost(uint64, tag = "21")]
    pub pending_message_sequence: u64,
    #[prost(enumeration = "Outcome", tag = "22")]
    pub outcome: i32,
    #[prost(string, tag = "23")]
    pub maintenance_run: String,
    #[prost(message, optional, tag = "24")]
    pub attachment_offer: Option<AttachmentOffer>,
}
/// Host-prepared batch metadata only, never paths, source bytes or grants.
#[derive(Clone, PartialEq, Eq, prost::Message)]
pub struct AttachmentOffer {
    #[prost(string, tag = "1")]
    pub batch: String,
    #[prost(string, tag = "2")]
    pub message_id: String,
    #[prost(uint64, tag = "3")]
    pub message_sequence: u64,
    #[prost(uint32, tag = "4")]
    pub attachment_count: u32,
    #[prost(uint32, tag = "5")]
    pub outgoing_bytes: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum CountState {
    Unknown = 0,
    Reported = 1,
    NotApplicable = 2,
}
#[derive(Clone, PartialEq, Eq, prost::Message)]
pub struct Count {
    #[prost(enumeration = "CountState", tag = "1")]
    pub state: i32,
    #[prost(uint64, optional, tag = "2")]
    pub value: Option<u64>,
}
impl Count {
    fn valid(&self) -> bool {
        match CountState::try_from(self.state) {
            Ok(CountState::Reported) => self.value.is_some(),
            Ok(CountState::Unknown | CountState::NotApplicable) => self.value.is_none(),
            _ => false,
        }
    }
}
#[derive(Clone, PartialEq, Eq, prost::Message)]
pub struct TokenPage {
    #[prost(uint64, tag = "1")]
    pub observed_ms: u64,
    #[prost(message, repeated, tag = "2")]
    pub counts: Vec<Count>,
    // Exact order: thread input/output/total, last call input/output/total,
    // thread cached input/reasoning output, model context maximum.
}
#[derive(Clone, PartialEq, Eq, prost::Message)]
pub struct Window {
    #[prost(string, tag = "1")]
    pub bucket: String,
    #[prost(message, repeated, tag = "2")]
    pub counts: Vec<Count>,
    // Reported used percentage, duration in minutes, Unix reset milliseconds.
}
#[derive(Clone, PartialEq, Eq, prost::Message)]
pub struct UsagePage {
    #[prost(uint32, tag = "1")]
    pub index: u32,
    #[prost(message, optional, tag = "2")]
    pub tokens: Option<TokenPage>,
    #[prost(uint64, optional, tag = "3")]
    pub quota_observed_ms: Option<u64>,
    #[prost(uint64, optional, tag = "4")]
    pub quota_expires_ms: Option<u64>,
    #[prost(bool, optional, tag = "5")]
    pub ordinary_usage_allowed: Option<bool>,
    #[prost(message, optional, tag = "6")]
    pub window: Option<Window>,
    #[prost(string, tag = "7")]
    pub model: String,
}
#[derive(Clone, PartialEq, Eq, prost::Message)]
pub struct ResponseChunk {
    #[prost(uint32, tag = "1")]
    pub index: u32,
    #[prost(string, tag = "2")]
    pub id: String,
    #[prost(uint32, tag = "3")]
    pub offset: u32,
    #[prost(uint32, tag = "4")]
    pub total_bytes: u32,
    #[prost(string, tag = "5")]
    pub text: String,
    #[prost(bool, tag = "6")]
    pub complete: bool,
}
fn action(a: i32) -> bool {
    matches!(
        Action::try_from(a),
        Ok(Action::RefreshQuota
            | Action::Interrupt
            | Action::SendSavedText
            | Action::Compact
            | Action::SendAttachments)
    )
}
pub fn validate_request(r: &Request) -> Result<Operation, ControlError> {
    if r.version != VERSION || r.sequence == 0 {
        return Err(ControlError::Invalid);
    }
    SessionId::parse(&r.session).map_err(|_| ControlError::Invalid)?;
    let op = Operation::try_from(r.operation).map_err(|_| ControlError::Unsupported)?;
    if op == Operation::Discover {
        if !r.run.is_empty(){return Err(ControlError::Invalid);}
    } else {
        RunId::parse(&r.run).map_err(|_| ControlError::Invalid)?;
    }
    if matches!(op, Operation::Propose | Operation::Withdraw)
        && r.action == Action::SendAttachments as i32
    {
        JobId::parse(&r.attachment_batch).map_err(|_| ControlError::Invalid)?;
    } else if !r.attachment_batch.is_empty() {
        return Err(ControlError::Invalid);
    }
    if op == Operation::Propose && r.action == Action::SendSavedText as i32 {
        MessageId::parse(&r.message_id).map_err(|_| ControlError::Invalid)?;
        if r.message_sequence == 0 {
            return Err(ControlError::Invalid);
        }
    } else if !r.message_id.is_empty() || r.message_sequence != 0 {
        return Err(ControlError::Invalid);
    }
    match op {
        op @ (Operation::Status | Operation::Discover)
            if r.revision == 0
                && r.action == 0
                && r.snapshot == 0
                && r.index == 0
                && r.offset == 0 =>
        {
            Ok(op)
        }
        op @ (Operation::Propose | Operation::Withdraw)
            if r.revision > 0
                && action(r.action)
                && r.snapshot == 0
                && r.index == 0
                && r.offset == 0 =>
        {
            Ok(op)
        }
        Operation::ReadUsage
            if r.revision == 0
                && r.action == 0
                && r.snapshot > 0
                && r.index < MAX_WINDOWS
                && r.offset == 0 =>
        {
            Ok(Operation::ReadUsage)
        }
        Operation::ReadResponse
            if r.revision == 0
                && r.action == 0
                && r.snapshot > 0
                && r.index < MAX_PUBLIC_MESSAGES
                && r.offset <= 65536 =>
        {
            Ok(Operation::ReadResponse)
        }
        _ => Err(ControlError::Invalid),
    }
}
pub fn validate_reply(sequence: u64, r: &Reply) -> Result<(), ControlError> {
    if r.version != VERSION
        || sequence == 0
        || r.sequence != sequence
        || r.encoded_len() > crate::control::MAX_DIAGNOSTIC_BYTES
    {
        return Err(ControlError::Invalid);
    }
    match Code::try_from(r.code).map_err(|_| ControlError::Invalid)? {
        Code::Unavailable
            if r.session.is_empty()
                && r.run.is_empty()
                && r.revision == 0
                && r.phase == 0
                && r.allowed.is_empty()
                && r.pending == 0
                && r.account.is_empty()
                && r.account_epoch == 0
                && r.observed_ms == 0
                && r.expires_ms == 0
                && r.snapshot == 0
                && r.message_count == 0
                && r.omitted_completed == 0
                && r.window_count == 0
                && r.usage.is_none()
                && r.response.is_none()
                && r.pending_message_id.is_empty()
                && r.pending_message_sequence == 0
                && r.outcome == 0
                && r.maintenance_run.is_empty()
                && r.attachment_offer.is_none() =>
        {
            Ok(())
        }
        Code::Ok => {
            SessionId::parse(&r.session).map_err(|_| ControlError::Invalid)?;
            RunId::parse(&r.run).map_err(|_| ControlError::Invalid)?;
            JobId::parse(&r.account).map_err(|_| ControlError::Invalid)?;
            let p = Phase::try_from(r.phase).map_err(|_| ControlError::Invalid)?;
            let outcome = Outcome::try_from(r.outcome).map_err(|_| ControlError::Invalid)?;
            if (p == Phase::Terminal) != (outcome != Outcome::Unknown) {
                return Err(ControlError::Invalid);
            }
            if p == Phase::Unknown
                || r.revision == 0
                || r.account_epoch == 0
                || r.expires_ms <= r.observed_ms
                || r.allowed.len() > 2
            {
                return Err(ControlError::Invalid);
            }
            let fits = |a: i32| match Action::try_from(a) {
                Ok(Action::RefreshQuota | Action::SendSavedText) => p == Phase::Ready,
                Ok(Action::Interrupt) => p == Phase::Running,
                Ok(Action::Compact) => p == Phase::Retained,
                Ok(Action::SendAttachments) => p == Phase::AttachmentReview,
                _ => false,
            };
            for (i, a) in r.allowed.iter().enumerate() {
                if !fits(*a) || r.allowed[..i].contains(a) {
                    return Err(ControlError::Invalid);
                }
            }
            if r.pending != 0 && (!fits(r.pending) || !r.allowed.is_empty()) {
                return Err(ControlError::Invalid);
            }
            if r.pending == Action::SendSavedText as i32 {
                MessageId::parse(&r.pending_message_id).map_err(|_| ControlError::Invalid)?;
                if r.pending_message_sequence == 0 {
                    return Err(ControlError::Invalid);
                }
            } else if !r.pending_message_id.is_empty() || r.pending_message_sequence != 0 {
                return Err(ControlError::Invalid);
            }
            if p == Phase::Retained {
                RunId::parse(&r.maintenance_run).map_err(|_| ControlError::Invalid)?;
                if r.maintenance_run == r.run
                    || r.message_count != 0
                    || r.omitted_completed != 0
                    || r.window_count != 0
                    || r.usage.is_some()
                    || r.response.is_some()
                {
                    return Err(ControlError::Invalid);
                }
            } else if !r.maintenance_run.is_empty() {
                return Err(ControlError::Invalid);
            }
            if p == Phase::AttachmentReview {
                let a = r.attachment_offer.as_ref().ok_or(ControlError::Invalid)?;
                JobId::parse(&a.batch).map_err(|_| ControlError::Invalid)?;
                MessageId::parse(&a.message_id).map_err(|_| ControlError::Invalid)?;
                if a.message_sequence == 0
                    || !(1..=8).contains(&a.attachment_count)
                    || !(1..=65536).contains(&a.outgoing_bytes)
                    || r.message_count != 0
                    || r.omitted_completed != 0
                    || r.window_count != 0
                    || r.usage.is_some()
                    || r.response.is_some()
                {
                    return Err(ControlError::Invalid);
                }
            } else if r.attachment_offer.is_some() {
                return Err(ControlError::Invalid);
            }
            if r.snapshot == 0
                || r.message_count > MAX_PUBLIC_MESSAGES
                || r.window_count > MAX_WINDOWS
                || r.usage.is_some() && r.response.is_some()
            {
                return Err(ControlError::Invalid);
            }
            if let Some(u) = &r.usage {
                if u.model.is_empty()
                    || u.model.len() > 128
                    || u.model.contains('\0')
                    || u.index >= r.window_count.max(1)
                    || u.window.is_some() != (r.window_count > 0)
                    || u.tokens.as_ref().is_some_and(|t| {
                        t.observed_ms > r.observed_ms
                            || t.counts.len() != 9
                            || t.counts.iter().any(|c| !c.valid())
                    })
                {
                    return Err(ControlError::Invalid);
                }
                match (u.quota_observed_ms, u.quota_expires_ms) {
                    (Some(a), Some(b))
                        if a <= r.observed_ms && r.observed_ms < b && r.expires_ms <= b => {}
                    (None, None) if u.window.is_none() && u.ordinary_usage_allowed.is_none() => {}
                    _ => return Err(ControlError::Invalid),
                }
                if let Some(w) = &u.window {
                    if w.bucket.is_empty()
                        || w.bucket.len() > 128
                        || w.bucket.contains('\0')
                        || w.counts.len() != 3
                        || w.counts.iter().any(|c| !c.valid())
                    {
                        return Err(ControlError::Invalid);
                    }
                }
            }
            if let Some(c) = &r.response {
                MessageId::parse(&c.id).map_err(|_| ControlError::Invalid)?;
                let len = u32::try_from(c.text.len()).map_err(|_| ControlError::Invalid)?;
                if c.index >= r.message_count
                    || c.total_bytes > 65536
                    || c.text.len() > MAX_TEXT_CHUNK
                    || c.text.contains('\0')
                    || c.offset
                        .checked_add(len)
                        .is_none_or(|end| end > c.total_bytes)
                    || len == 0 && c.offset != c.total_bytes
                {
                    return Err(ControlError::Invalid);
                }
            }
            Ok(())
        }
        _ => Err(ControlError::Invalid),
    }
}
/// Correlate each page with its exact request, not just the sequence.
pub fn validate_exchange(q: &Request, r: &Reply) -> Result<(), ControlError> {
    let op = validate_request(q)?;
    validate_reply(q.sequence, r)?;
    if r.code == Code::Unavailable as i32 {
        return Ok(());
    }
    if r.session != q.session || (op != Operation::Discover && r.run != q.run) {
        return Err(ControlError::Invalid);
    }
    let ok = match op {
        // Discovery never admits an effect or carries a page. An exact
        // status request for the returned run is required before actions.
        Operation::Discover => r.usage.is_none() && r.response.is_none()
            && r.allowed.is_empty() && r.pending==0,
        Operation::ReadUsage => {
            r.snapshot == q.snapshot
                && r.response.is_none()
                && r.usage.as_ref().is_some_and(|u| u.index == q.index)
        }
        Operation::ReadResponse => {
            r.snapshot == q.snapshot
                && r.usage.is_none()
                && r.response
                    .as_ref()
                    .is_some_and(|c| c.index == q.index && c.offset == q.offset)
        }
        Operation::Propose if q.action == Action::SendSavedText as i32 => {
            r.usage.is_none()
                && r.response.is_none()
                && r.pending == q.action
                && r.pending_message_id == q.message_id
                && r.pending_message_sequence == q.message_sequence
        }
        Operation::Propose | Operation::Withdraw if q.action == Action::SendAttachments as i32 => {
            r.attachment_offer
                .as_ref()
                .is_some_and(|a| a.batch == q.attachment_batch)
                && r.pending
                    == if op == Operation::Propose {
                        q.action
                    } else {
                        0
                    }
        }
        Operation::Propose => r.usage.is_none() && r.response.is_none() && r.pending == q.action,
        Operation::Withdraw => r.usage.is_none() && r.response.is_none() && r.pending == 0,
        _ => r.usage.is_none() && r.response.is_none(),
    };
    if !ok {
        return Err(ControlError::Invalid);
    }
    Ok(())
}
/// Client-side immutable snapshot descriptor. Pages must share the exact
/// logical identity, account epoch and content revision, including terminal
/// outcome. Control revisions may change independently of content.
#[derive(Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub session: String,
    pub run: String,
    pub account: String,
    pub account_epoch: u64,
    pub revision: u64,
    pub message_count: u32,
    pub omitted_completed: u32,
    pub window_count: u32,
    pub phase: Phase,
    pub outcome: Outcome,
    pub maintenance_run: String,
    pub attachment_offer: Option<AttachmentOffer>,
}
impl Snapshot {
    pub fn from_status(r: &Reply) -> Result<Self, ControlError> {
        validate_reply(r.sequence, r)?;
        if r.code != Code::Ok as i32 || r.usage.is_some() || r.response.is_some() {
            return Err(ControlError::Invalid);
        }
        Self::from_reply(r)
    }
    fn from_reply(r: &Reply) -> Result<Self, ControlError> {
        if r.code != Code::Ok as i32 {
            return Err(ControlError::Invalid);
        }
        Ok(Self {
            session: r.session.clone(),
            run: r.run.clone(),
            account: r.account.clone(),
            account_epoch: r.account_epoch,
            revision: r.snapshot,
            message_count: r.message_count,
            omitted_completed: r.omitted_completed,
            window_count: r.window_count,
            phase: Phase::try_from(r.phase).map_err(|_| ControlError::Invalid)?,
            outcome: Outcome::try_from(r.outcome).map_err(|_| ControlError::Invalid)?,
            maintenance_run: r.maintenance_run.clone(),
            attachment_offer: r.attachment_offer.clone(),
        })
    }
    pub fn matches(&self, r: &Reply) -> Result<(), ControlError> {
        validate_reply(r.sequence, r)?;
        if Self::from_reply(r)? != *self {
            return Err(ControlError::Invalid);
        }
        Ok(())
    }
    pub fn usage_request(&self, sequence: u64, index: u32) -> Request {
        Request {
            version: VERSION,
            sequence,
            operation: Operation::ReadUsage as i32,
            session: self.session.clone(),
            run: self.run.clone(),
            snapshot: self.revision,
            index,
            ..Default::default()
        }
    }
    pub fn response_request(&self, sequence: u64, index: u32, offset: u32) -> Request {
        Request {
            version: VERSION,
            sequence,
            operation: Operation::ReadResponse as i32,
            session: self.session.clone(),
            run: self.run.clone(),
            snapshot: self.revision,
            index,
            offset,
            ..Default::default()
        }
    }
}
/// Reconstruct one complete snapshot of an assistant item (which may
/// itself be a progressive preview). No partial body is returned on drift.
pub struct ResponseAssembler {
    snapshot: Snapshot,
    index: u32,
    id: Option<String>,
    total: Option<u32>,
    complete: bool,
    body: String,
}
pub struct ResponseItem {
    pub id: String,
    pub text: String,
    pub complete: bool,
}
impl ResponseAssembler {
    pub fn new(snapshot: Snapshot, index: u32) -> Result<Self, ControlError> {
        if index >= snapshot.message_count {
            return Err(ControlError::Invalid);
        }
        Ok(Self {
            snapshot,
            index,
            id: None,
            total: None,
            complete: false,
            body: String::new(),
        })
    }
    pub fn request(&self, sequence: u64) -> Result<Request, ControlError> {
        if self.total.is_some_and(|t| t as usize == self.body.len()) {
            return Err(ControlError::Invalid);
        }
        Ok(self
            .snapshot
            .response_request(sequence, self.index, self.body.len() as u32))
    }
    pub fn push(&mut self, request: &Request, reply: &Reply) -> Result<bool, ControlError> {
        validate_exchange(request, reply)?;
        self.snapshot.matches(reply)?;
        let c = reply.response.as_ref().ok_or(ControlError::Invalid)?;
        if c.index != self.index || c.offset as usize != self.body.len() {
            return Err(ControlError::Invalid);
        }
        if let Some(id) = &self.id {
            if id != &c.id
                || self.total != Some(c.total_bytes)
                || self.complete != c.complete
                || self.total.is_some_and(|t| t as usize == self.body.len())
            {
                return Err(ControlError::Invalid);
            }
        } else {
            self.id = Some(c.id.clone());
            self.total = Some(c.total_bytes);
            self.complete = c.complete;
        }
        self.body.push_str(&c.text);
        Ok(self.body.len() == c.total_bytes as usize)
    }
    pub fn finish(self) -> Result<ResponseItem, ControlError> {
        if self.total.is_none_or(|t| t as usize != self.body.len()) {
            return Err(ControlError::Invalid);
        }
        Ok(ResponseItem {
            id: self.id.ok_or(ControlError::Invalid)?,
            text: self.body,
            complete: self.complete,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn status_requires_exact_run_and_intents_have_revisions() {
        let mut r = Request {
            version: VERSION,
            sequence: 1,
            operation: Operation::Status as i32,
            session: "session".into(),
            run: "run".into(),
            ..Default::default()
        };
        assert!(validate_request(&r).is_ok());
        r.operation = Operation::Propose as i32;
        r.action = Action::Interrupt as i32;
        assert!(validate_request(&r).is_err());
        r.revision = 1;
        assert!(validate_request(&r).is_ok());
        r.run.clear();
        assert!(validate_request(&r).is_err());
    }
    #[test]
    fn attachment_offer_requires_exact_batch_and_no_text_fallback() {
        let mut q = Request {
            version: VERSION,
            sequence: 1,
            session: "s".into(),
            run: "r".into(),
            revision: 1,
            operation: Operation::Propose as i32,
            action: Action::SendAttachments as i32,
            ..Default::default()
        };
        assert!(validate_request(&q).is_err());
        q.attachment_batch = "batch".into();
        assert!(validate_request(&q).is_ok());
        let mut r = Reply {
            version: VERSION,
            sequence: 1,
            code: Code::Ok as i32,
            session: "s".into(),
            run: "r".into(),
            account: "a".into(),
            account_epoch: 1,
            revision: 2,
            snapshot: 2,
            phase: Phase::AttachmentReview as i32,
            observed_ms: 1,
            expires_ms: 2,
            pending: Action::SendAttachments as i32,
            attachment_offer: Some(AttachmentOffer {
                batch: "batch".into(),
                message_id: "m".into(),
                message_sequence: 1,
                attachment_count: 1,
                outgoing_bytes: 10,
            }),
            ..Default::default()
        };
        assert!(validate_exchange(&q, &r).is_ok());
        q.attachment_batch = "different".into();
        assert!(validate_exchange(&q, &r).is_err());
        r.pending = 0;
        r.allowed = vec![Action::SendSavedText as i32];
        assert!(validate_reply(1, &r).is_err());
    }
    #[test]
    fn retained_status_requires_distinct_maintenance_run() {
        let mut r = Reply {
            version: VERSION,
            sequence: 1,
            code: Code::Ok as i32,
            session: "session".into(),
            run: "run".into(),
            account: "account".into(),
            account_epoch: 1,
            revision: 1,
            snapshot: 1,
            phase: Phase::Retained as i32,
            observed_ms: 1,
            expires_ms: 2,
            allowed: vec![Action::Compact as i32],
            ..Default::default()
        };
        assert!(validate_reply(1, &r).is_err());
        r.maintenance_run = "run".into();
        assert!(validate_reply(1, &r).is_err());
        r.maintenance_run = "maintenance".into();
        assert!(validate_reply(1, &r).is_ok());
        r.allowed = vec![Action::SendSavedText as i32];
        assert!(validate_reply(1, &r).is_err());
        r.allowed = vec![Action::Compact as i32];
        r.message_count = 1;
        assert!(validate_reply(1, &r).is_err());
    }
    #[test]
    fn send_requires_a_saved_message_not_plaintext() {
        let mut r = Request {
            version: VERSION,
            sequence: 1,
            operation: Operation::Propose as i32,
            session: "session".into(),
            run: "run".into(),
            revision: 2,
            action: Action::SendSavedText as i32,
            ..Default::default()
        };
        assert!(validate_request(&r).is_err());
        r.message_id = "message".into();
        r.message_sequence = 3;
        assert!(validate_request(&r).is_ok());
        r.operation = Operation::Withdraw as i32;
        assert!(validate_request(&r).is_err());
    }
    #[test]
    fn response_pages_cannot_cross_snapshots_or_accounts() -> Result<(), ControlError> {
        let mut status = Reply {
            version: VERSION,
            sequence: 1,
            code: Code::Ok as i32,
            session: "session".into(),
            run: "run".into(),
            revision: 2,
            phase: Phase::Running as i32,
            account: "account".into(),
            account_epoch: 1,
            observed_ms: 10,
            expires_ms: 20,
            snapshot: 4,
            message_count: 1,
            ..Default::default()
        };
        let snapshot = Snapshot::from_status(&status)?;
        let mut assembly = ResponseAssembler::new(snapshot, 0)?;
        let request = assembly.request(2)?;
        status.sequence = 2;
        status.response = Some(ResponseChunk {
            index: 0,
            id: "message".into(),
            offset: 0,
            total_bytes: 3,
            text: "é".into(),
            complete: false,
        });
        assert!(!assembly.push(&request, &status)?);
        let request = assembly.request(3)?;
        status.sequence = 3;
        status.response = Some(ResponseChunk {
            index: 0,
            id: "message".into(),
            offset: 2,
            total_bytes: 3,
            text: "x".into(),
            complete: false,
        });
        status.snapshot = 5;
        assert!(assembly.push(&request, &status).is_err());
        status.snapshot = 4;
        status.account_epoch = 2;
        assert!(assembly.push(&request, &status).is_err());
        status.account_epoch = 1;
        assert!(assembly.push(&request, &status)?);
        let item = assembly.finish()?;
        assert_eq!(item.text, "éx");
        assert!(!item.complete);
        Ok(())
    }
}

#[cfg(test)]
mod discovery_tests{
    use super::*;
    #[test]
    fn discovery_is_session_scoped_and_never_a_control(){
        let mut q=Request{version:VERSION,sequence:1,operation:Operation::Discover as i32,session:"s".into(),..Default::default()};
        let mut r=Reply{version:VERSION,sequence:1,code:Code::Ok as i32,session:"s".into(),run:"next".into(),account:"a".into(),account_epoch:1,phase:Phase::Ready as i32,revision:7,snapshot:7,observed_ms:10,expires_ms:20,..Default::default()};
        assert!(validate_exchange(&q,&r).is_ok());
        r.allowed.push(Action::SendSavedText as i32);
        assert!(validate_exchange(&q,&r).is_err());r.allowed.clear();
        r.session="other".into();assert!(validate_exchange(&q,&r).is_err());r.session="s".into();
        q.run="old".into();assert!(validate_request(&q).is_err());q.run.clear();
        q.action=Action::Interrupt as i32;assert!(validate_request(&q).is_err());q.action=0;
        q.operation=Operation::Propose as i32;q.revision=7;q.action=Action::Interrupt as i32;
        assert!(validate_request(&q).is_err());
    }
}
