//! Read-only native Claude lifecycle and reviewed observations. The only
//! mutation request is an inert stop intent; no terminal input, SDK,
//! login credential, native attempt ID or command is accepted.
use crate::control::ControlError;
use ai_domain::{JobId, SessionId};
use prost::Message;
pub const VERSION: u32 = 1;
#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum Operation {
    Unknown = 0,
    Status = 1,
    ReadObservation = 2,
    ProposeStop = 3,
    WithdrawStop = 4,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum Stage {
    Unknown = 0,
    Idle = 1,
    Review = 2,
    Preparing = 3,
    Suspended = 4,
    Interactive = 5,
    Stopping = 6,
    Uncertain = 7,
    RecoveryRequired = 8,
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
pub enum Availability {
    Unknown = 0,
    NativeHumanOnly = 1,
    Unsupported = 2,
    Blocked = 3,
}
#[derive(Clone, PartialEq, prost::Message)]
pub struct Request {
    #[prost(uint32, tag = "1")]
    pub version: u32,
    #[prost(uint64, tag = "2")]
    pub sequence: u64,
    #[prost(string, tag = "3")]
    pub session: String,
    #[prost(string, tag = "4")]
    pub account: String,
    #[prost(uint64, tag = "5")]
    pub epoch: u64,
    #[prost(enumeration = "Operation", tag = "6")]
    pub operation: i32,
    #[prost(uint64, tag = "7")]
    pub revision: u64,
    /// Optional exact local conversation fence. Empty supports legacy
    /// Providers clients; contextual Chat clients always supply this.
    #[prost(string, tag = "8")]
    pub conversation: String,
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
    pub account: String,
    #[prost(uint64, tag = "6")]
    pub epoch: u64,
    #[prost(uint64, tag = "7")]
    pub revision: u64,
    #[prost(uint64, tag = "8")]
    pub observed_ms: u64,
    #[prost(uint64, tag = "9")]
    pub expires_ms: u64,
    #[prost(enumeration = "Stage", tag = "10")]
    pub stage: i32,
    #[prost(bool, tag = "11")]
    pub stopping: bool,
    #[prost(bool, tag = "12")]
    pub recovery_required: bool,
    #[prost(bool, tag = "13")]
    pub quiescent: bool,
    #[prost(bool, tag = "14")]
    pub can_reselect: bool,
    #[prost(bool, tag = "15")]
    pub can_stop: bool,
    #[prost(bool, tag = "16")]
    pub stop_pending: bool,
    #[prost(bool, tag = "17")]
    pub observation_available: bool,
    #[prost(message, optional, tag = "18")]
    pub observation: Option<Observation>,
    /// Canonical local conversation verified by the registered daemon.
    /// Empty only for legacy v1 producers; never a chat authorization.
    #[prost(string, tag = "19")]
    pub conversation: String,
}
#[derive(Clone, PartialEq, Eq, prost::Message)]
pub struct Capability {
    #[prost(string, tag = "1")]
    pub feature: String,
    #[prost(enumeration = "Availability", tag = "2")]
    pub availability: i32,
}
#[derive(Clone, PartialEq, Eq, prost::Message)]
pub struct Window {
    #[prost(string, tag = "1")]
    pub kind: String,
    #[prost(uint32, optional, tag = "2")]
    pub used_basis_points: Option<u32>,
    #[prost(uint64, optional, tag = "3")]
    pub reset_unix_ms: Option<u64>,
}
#[derive(Clone, PartialEq, Eq, prost::Message)]
pub struct Context {
    #[prost(uint64, optional, tag = "1")]
    pub used_tokens: Option<u64>,
    #[prost(uint64, optional, tag = "2")]
    pub max_tokens: Option<u64>,
}
#[derive(Clone, PartialEq, Eq, prost::Message)]
pub struct Observation {
    #[prost(uint64, tag = "1")]
    pub observed_ms: u64,
    #[prost(uint64, tag = "2")]
    pub expires_ms: u64,
    #[prost(string, tag = "3")]
    pub release: String,
    #[prost(message, repeated, tag = "4")]
    pub capabilities: Vec<Capability>,
    #[prost(message, repeated, tag = "5")]
    pub windows: Vec<Window>,
    #[prost(message, optional, tag = "6")]
    pub context: Option<Context>,
}
/// Separate read-only account catalogue protocol. The request names the
/// current registered owner, never an arbitrary credential or target account.
pub const CATALOG_LIMIT: u32 = 16;
#[derive(Clone, PartialEq, prost::Message)]
pub struct CatalogRequest {
    #[prost(uint32, tag = "1")]
    pub version: u32,
    #[prost(uint64, tag = "2")]
    pub sequence: u64,
    #[prost(string, tag = "3")]
    pub session: String,
    #[prost(string, tag = "4")]
    pub account: String,
    #[prost(uint64, tag = "5")]
    pub epoch: u64,
    #[prost(string, optional, tag = "6")]
    pub after: Option<String>,
    #[prost(uint32, tag = "7")]
    pub limit: u32,
}
#[derive(Clone, PartialEq, Eq, prost::Message)]
pub struct CatalogAccount {
    #[prost(string, tag = "1")]
    pub account: String,
    #[prost(uint64, tag = "2")]
    pub epoch: u64,
    #[prost(bool, tag = "3")]
    pub subscription: bool,
    #[prost(bool, tag = "4")]
    pub revoked: bool,
}
#[derive(Clone, PartialEq, prost::Message)]
pub struct CatalogReply {
    #[prost(uint32, tag = "1")]
    pub version: u32,
    #[prost(uint64, tag = "2")]
    pub sequence: u64,
    #[prost(enumeration = "Code", tag = "3")]
    pub code: i32,
    #[prost(string, tag = "4")]
    pub session: String,
    #[prost(string, tag = "5")]
    pub account: String,
    #[prost(uint64, tag = "6")]
    pub epoch: u64,
    #[prost(string, optional, tag = "7")]
    pub after: Option<String>,
    #[prost(message, repeated, tag = "8")]
    pub accounts: Vec<CatalogAccount>,
    #[prost(string, optional, tag = "9")]
    pub next: Option<String>,
    #[prost(uint64, tag = "10")]
    pub observed_ms: u64,
    #[prost(uint64, tag = "11")]
    pub expires_ms: u64,
}
pub fn validate_catalog_request(q: &CatalogRequest) -> Result<(), ControlError> {
    if q.version != VERSION
        || q.sequence == 0
        || q.epoch != 1
        || !(1..=CATALOG_LIMIT).contains(&q.limit)
    {
        return Err(ControlError::Invalid);
    }
    SessionId::parse(&q.session).map_err(|_| ControlError::Invalid)?;
    JobId::parse(&q.account).map_err(|_| ControlError::Invalid)?;
    if let Some(after) = &q.after {
        JobId::parse(after).map_err(|_| ControlError::Invalid)?;
    }
    Ok(())
}
pub fn validate_catalog_exchange(q: &CatalogRequest, r: &CatalogReply) -> Result<(), ControlError> {
    validate_catalog_request(q)?;
    if r.version != VERSION
        || r.sequence != q.sequence
        || r.encoded_len() > crate::control::MAX_DIAGNOSTIC_BYTES
    {
        return Err(ControlError::Invalid);
    }
    if r.code == Code::Unavailable as i32 {
        return if *r
            == (CatalogReply {
                version: VERSION,
                sequence: q.sequence,
                code: Code::Unavailable as i32,
                ..Default::default()
            }) {
            Ok(())
        } else {
            Err(ControlError::Invalid)
        };
    }
    if r.code != Code::Ok as i32
        || r.session != q.session
        || r.account != q.account
        || r.epoch != q.epoch
        || r.after != q.after
        || r.accounts.len() > q.limit as usize
        || r.expires_ms <= r.observed_ms
        || r.expires_ms - r.observed_ms > 15_000
    {
        return Err(ControlError::Invalid);
    }
    let mut previous = q.after.as_deref().unwrap_or("");
    for row in &r.accounts {
        JobId::parse(&row.account).map_err(|_| ControlError::Invalid)?;
        if row.epoch == 0 || row.account.as_str() <= previous {
            return Err(ControlError::Invalid);
        }
        previous = &row.account;
    }
    if let Some(next) = &r.next {
        if r.accounts.len() != q.limit as usize || next.as_str() != previous {
            return Err(ControlError::Invalid);
        }
    }
    Ok(())
}
const FEATURES: [&str; 16] = [
    "interactive_cli",
    "model",
    "effort",
    "mcp",
    "hooks",
    "plugins",
    "skills",
    "subagents",
    "native_permissions",
    "context",
    "compact",
    "usage",
    "subscription_limits",
    "resume",
    "structured_events",
    "cancel",
];
pub fn validate_request(q: &Request) -> Result<Operation, ControlError> {
    if q.version != VERSION || q.sequence == 0 || q.epoch != 1 {
        return Err(ControlError::Invalid);
    }
    SessionId::parse(&q.session).map_err(|_| ControlError::Invalid)?;
    JobId::parse(&q.account).map_err(|_| ControlError::Invalid)?;
    if !q.conversation.is_empty(){
        ai_domain::ConversationId::parse(&q.conversation).map_err(|_|ControlError::Invalid)?;
    }
    match Operation::try_from(q.operation).map_err(|_| ControlError::Unsupported)? {
        Operation::Status if q.revision == 0 => Ok(Operation::Status),
        o @ (Operation::ReadObservation | Operation::ProposeStop | Operation::WithdrawStop)
            if q.revision > 0 =>
        {
            Ok(o)
        }
        _ => Err(ControlError::Invalid),
    }
}
pub fn validate_exchange(q: &Request, r: &Reply) -> Result<(), ControlError> {
    let op = validate_request(q)?;
    if r.version != VERSION
        || r.sequence != q.sequence
        || r.encoded_len() > crate::control::MAX_DIAGNOSTIC_BYTES
    {
        return Err(ControlError::Invalid);
    }
    if r.code == Code::Unavailable as i32 {
        if *r
            == (Reply {
                version: VERSION,
                sequence: q.sequence,
                code: Code::Unavailable as i32,
                ..Default::default()
            })
        {
            return Ok(());
        }
        return Err(ControlError::Invalid);
    }
    let stage = Stage::try_from(r.stage).map_err(|_| ControlError::Invalid)?;
    if !r.conversation.is_empty(){
        ai_domain::ConversationId::parse(&r.conversation).map_err(|_|ControlError::Invalid)?;
    }
    if r.code != Code::Ok as i32
        || r.session != q.session
        || r.account != q.account
        || (!q.conversation.is_empty()&&r.conversation!=q.conversation)
        || r.epoch != q.epoch
        || r.revision == 0
        || r.expires_ms <= r.observed_ms
        || r.expires_ms - r.observed_ms > 15_000
        || stage == Stage::Unknown
        || r.can_stop && (r.stopping || r.stop_pending)
        || r.stopping && (r.stop_pending || r.observation_available)
        || r.can_reselect && (!r.stopping || !r.quiescent || r.recovery_required)
    {
        return Err(ControlError::Invalid);
    }
    match op {
        Operation::ReadObservation
            if r.revision == q.revision && r.observation_available && r.observation.is_some() => {}
        Operation::Status if r.observation.is_none() => {}
        Operation::ProposeStop
            if r.revision > q.revision && r.stop_pending && r.observation.is_none() => {}
        Operation::WithdrawStop
            if r.revision > q.revision && !r.stop_pending && r.observation.is_none() => {}
        _ => return Err(ControlError::Invalid),
    }
    if let Some(o) = &r.observation {
        if o.observed_ms > r.observed_ms
            || o.expires_ms <= r.observed_ms
            || o.expires_ms < r.expires_ms
            || o.expires_ms - o.observed_ms > 120_000
            || o.release.is_empty()
            || o.release.len() > 128
            || o.release.chars().any(char::is_control)
            || o.capabilities.len() > 16
            || o.windows.len() > 4
            || o.context.is_some() && stage != Stage::Interactive
        {
            return Err(ControlError::Invalid);
        }
        for (i, c) in o.capabilities.iter().enumerate() {
            if !FEATURES.contains(&c.feature.as_str())
                || Availability::try_from(c.availability).is_err()
                || o.capabilities[..i].iter().any(|a| a.feature == c.feature)
            {
                return Err(ControlError::Invalid);
            }
        }
        for (i, w) in o.windows.iter().enumerate() {
            if !["session", "weekly", "model_specific", "other"].contains(&w.kind.as_str())
                || w.used_basis_points.is_some_and(|p| p > 1_000_000)
                || w.reset_unix_ms == Some(0)
                || w.used_basis_points.is_none() && w.reset_unix_ms.is_none()
                || o.windows[..i].iter().any(|a| a.kind == w.kind)
            {
                return Err(ControlError::Invalid);
            }
        }
        if o.context.as_ref().is_some_and(|c| {
            c.max_tokens == Some(0)
                || c.used_tokens.zip(c.max_tokens).is_some_and(|(u, m)| u > m)
                || c.used_tokens.is_none() && c.max_tokens.is_none()
        }) {
            return Err(ControlError::Invalid);
        }
    }
    Ok(())
}
/// Client-side snapshot reducer for a single selected account/session.
/// The caller supplies the same monotonic clock domain as the daemon.
/// No cached observation survives a failed exchange or selection change.
#[derive(Clone, Debug, PartialEq)]
pub struct Presentation {
    pub session: String,
    pub account: String,
    pub conversation: String,
    pub revision: u64,
    pub stage: Stage,
    pub expires_ms: u64,
    pub stopping: bool,
    pub recovery_required: bool,
    pub can_reselect: bool,
    pub can_stop: bool,
    pub stop_pending: bool,
    pub observation: Option<Observation>,
}
pub struct ClientSnapshot {
    session: String,
    account: String,
    expected_conversation:Option<String>,
    next_sequence: u64,
    last_now: u64,
    status: Option<Reply>,
    observation: Option<Observation>,
    pending: Option<Request>,
}
impl ClientSnapshot {
    pub fn new(session: String, account: String) -> Result<Self, ControlError> {
        SessionId::parse(&session).map_err(|_| ControlError::Invalid)?;
        JobId::parse(&account).map_err(|_| ControlError::Invalid)?;
        Ok(Self {
            session,
            account,
            expected_conversation:None,
            next_sequence: 1,
            last_now: 0,
            status: None,
            observation: None,
            pending: None,
        })
    }
    /// Strict chat client: old hosts with no conversation claim fail
    /// closed. The selected scope survives expiry and failed exchanges.
    pub fn new_for_conversation(session:String,account:String,conversation:String)->Result<Self,ControlError>{
        ai_domain::ConversationId::parse(&conversation).map_err(|_|ControlError::Invalid)?;
        let mut client=Self::new(session,account)?;
        client.expected_conversation=Some(conversation);
        Ok(client)
    }
    pub fn clear(&mut self) {
        self.status = None;
        self.observation = None;
        self.pending = None;
    }
    pub fn expire(&mut self, now: u64) {
        if now < self.last_now || self.status.as_ref().is_some_and(|r| now >= r.expires_ms) {
            self.clear();
        }
        if self
            .observation
            .as_ref()
            .is_some_and(|o| now >= o.expires_ms)
        {
            self.observation = None;
        }
        self.last_now = self.last_now.max(now);
    }
    /// Atomic owned projection for rendering; no credentials or native IDs.
    pub fn presentation(&mut self, now: u64) -> Option<Presentation> {
        self.expire(now);
        let r = self.status.as_ref()?;
        Some(Presentation {
            session: self.session.clone(),
            account: self.account.clone(),
            conversation:r.conversation.clone(),
            revision: r.revision,
            stage: Stage::try_from(r.stage).ok()?,
            expires_ms: r.expires_ms,
            stopping: r.stopping,
            recovery_required: r.recovery_required,
            can_reselect: r.can_reselect,
            can_stop: r.can_stop,
            stop_pending: r.stop_pending,
            observation: self.observation.clone(),
        })
    }
    pub fn status(&mut self, now: u64) -> Option<&Reply> {
        self.expire(now);
        self.status.as_ref()
    }
    pub fn observation(&mut self, now: u64) -> Option<&Observation> {
        self.expire(now);
        self.observation.as_ref()
    }
    pub fn request(&mut self, op: Operation, now: u64) -> Result<Request, ControlError> {
        self.expire(now);
        if now < self.last_now {
            return Err(ControlError::Invalid);
        }
        let revision = match op {
            Operation::Status => 0,
            Operation::ReadObservation
                if self
                    .status
                    .as_ref()
                    .is_some_and(|r| r.observation_available) =>
            {
                self.status.as_ref().map_or(0, |r| r.revision)
            }
            Operation::ProposeStop if self.status.as_ref().is_some_and(|r| r.can_stop) => {
                self.status.as_ref().map_or(0, |r| r.revision)
            }
            Operation::WithdrawStop if self.status.as_ref().is_some_and(|r| r.stop_pending) => {
                self.status.as_ref().map_or(0, |r| r.revision)
            }
            _ => return Err(ControlError::Invalid),
        };
        let q = Request {
            version: VERSION,
            sequence: self.next_sequence,
            session: self.session.clone(),
            account: self.account.clone(),
            epoch: 1,
            operation: op as i32,
            revision,
            conversation:self.expected_conversation.clone().or_else(||
                self.status.as_ref().map(|r|r.conversation.clone())).unwrap_or_default(),
        };
        validate_request(&q)?;
        self.next_sequence = self
            .next_sequence
            .checked_add(1)
            .ok_or(ControlError::Invalid)?;
        self.pending = Some(q.clone());
        Ok(q)
    }
    pub fn accept(&mut self, q: &Request, mut r: Reply, now: u64) -> Result<(), ControlError> {
        let pending = self.pending.take();
        self.expire(now);
        if pending.as_ref() != Some(q)
            || now < self.last_now
            || q.session != self.session
            || q.account != self.account
            || q.sequence.checked_add(1) != Some(self.next_sequence)
            || validate_exchange(q, &r).is_err()
            || r.code != Code::Ok as i32
            || self.expected_conversation.as_ref().is_some_and(|chat|chat!=&r.conversation)
            || r.observed_ms > now
            || now >= r.expires_ms
            || self
                .status
                .as_ref()
                .is_some_and(|old| r.revision < old.revision || r.observed_ms < old.observed_ms
                    ||r.conversation!=old.conversation)
        {
            self.clear();
            return Err(ControlError::Invalid);
        }
        let same = self
            .status
            .as_ref()
            .is_some_and(|old| old.revision == r.revision && old.stage == r.stage);
        if !same || !r.observation_available || r.stopping {
            self.observation = None;
        }
        if let Some(o) = r.observation.take() {
            self.observation = Some(o);
        }
        self.status = Some(r);
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strict_chat_requires_exact_canonical_conversation()->Result<(),ControlError>{
        let mut client=ClientSnapshot::new_for_conversation("s".into(),"a".into(),"chat".into())?;
        let q=client.request(Operation::Status,1)?;
        let mut r=Reply{version:VERSION,sequence:q.sequence,code:Code::Ok as i32,
            session:"s".into(),account:"a".into(),epoch:1,revision:1,observed_ms:1,
            expires_ms:10,stage:Stage::Idle as i32,..Default::default()};
        assert!(client.accept(&q,r.clone(),2).is_err());
        let q=client.request(Operation::Status,2)?;r.sequence=q.sequence;r.conversation="other".into();
        assert!(client.accept(&q,r.clone(),2).is_err());
        let q=client.request(Operation::Status,2)?;r.sequence=q.sequence;r.conversation="chat".into();
        assert!(client.accept(&q,r.clone(),2).is_ok());
        assert_eq!(client.presentation(2).map(|p|p.conversation),Some("chat".into()));
        let q=client.request(Operation::Status,3)?;r.sequence=q.sequence;r.conversation="other".into();
        assert!(client.accept(&q,r,3).is_err());
        assert!(client.presentation(3).is_none());
        Ok(())
    }
    #[test]
    fn client_clears_on_expiry_and_wrong_account() -> Result<(), ControlError> {
        let mut client = ClientSnapshot::new("s".into(), "a".into())?;
        let q = client.request(Operation::Status, 1)?;
        let r = Reply {
            version: VERSION,
            sequence: q.sequence,
            code: Code::Ok as i32,
            session: "s".into(),
            account: "a".into(),
            epoch: 1,
            revision: 1,
            observed_ms: 1,
            expires_ms: 10,
            stage: Stage::Idle as i32,
            ..Default::default()
        };
        assert!(client.accept(&q, r.clone(), 2).is_ok());
        assert!(client.status(3).is_some());
        let view = client.presentation(3).ok_or(ControlError::Invalid)?;
        assert_eq!(view.account, "a");
        assert!(view.observation.is_none());
        assert!(client.status(10).is_none());
        assert!(client.presentation(10).is_none());
        let q = client.request(Operation::Status, 11)?;
        let mut r = r;
        r.sequence = q.sequence;
        r.account = "other".into();
        r.observed_ms = 11;
        r.expires_ms = 20;
        assert!(client.accept(&q, r, 12).is_err());
        assert!(client.status(12).is_none());
        Ok(())
    }
    #[test]
    fn catalog_rejects_replayed_cursor_and_unsorted_rows() {
        let q = CatalogRequest {
            version: VERSION,
            sequence: 1,
            session: "s".into(),
            account: "a".into(),
            epoch: 1,
            after: Some("a".into()),
            limit: 1,
        };
        let mut r = CatalogReply {
            version: VERSION,
            sequence: 1,
            code: Code::Ok as i32,
            session: "s".into(),
            account: "a".into(),
            epoch: 1,
            after: q.after.clone(),
            accounts: vec![CatalogAccount {
                account: "b".into(),
                epoch: 1,
                subscription: true,
                revoked: false,
            }],
            next: Some("b".into()),
            observed_ms: 1,
            expires_ms: 10,
        };
        assert!(validate_catalog_exchange(&q, &r).is_ok());
        r.accounts[0].account = "a".into();
        assert!(validate_catalog_exchange(&q, &r).is_err());
        r.accounts[0].account = "b".into();
        r.next = Some("c".into());
        assert!(validate_catalog_exchange(&q, &r).is_err());
        r.next = Some("b".into());
        r.account = "other".into();
        assert!(validate_catalog_exchange(&q, &r).is_err());
    }
    #[test]
    fn stop_intent_requires_exact_session_and_epoch() {
        let mut q = Request {
            version: VERSION,
            sequence: 1,
            session: "s".into(),
            account: "a".into(),
            epoch: 1,
            operation: Operation::ProposeStop as i32,
            revision: 2,
            conversation:String::new(),
        };
        assert!(validate_request(&q).is_ok());
        q.epoch = 2;
        assert!(validate_request(&q).is_err());
        q.epoch = 1;
        q.revision = 0;
        assert!(validate_request(&q).is_err());
    }
    #[test]
    fn context_cannot_be_attributed_outside_interactive_stage() {
        let q = Request {
            version: VERSION,
            sequence: 1,
            session: "s".into(),
            account: "a".into(),
            epoch: 1,
            operation: Operation::ReadObservation as i32,
            revision: 2,
            conversation:String::new(),
        };
        let mut r = Reply {
            version: VERSION,
            sequence: 1,
            code: Code::Ok as i32,
            session: "s".into(),
            account: "a".into(),
            epoch: 1,
            revision: 2,
            observed_ms: 1,
            expires_ms: 2,
            stage: Stage::Idle as i32,
            observation_available: true,
            observation: Some(Observation {
                observed_ms: 1,
                expires_ms: 2,
                release: "fixture".into(),
                context: Some(Context {
                    used_tokens: Some(0),
                    max_tokens: None,
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(validate_exchange(&q, &r).is_err());
        r.stage = Stage::Interactive as i32;
        assert!(validate_exchange(&q, &r).is_ok());
        r.revision = 3;
        assert!(validate_exchange(&q, &r).is_err());
    }
}
