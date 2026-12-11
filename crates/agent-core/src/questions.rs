//! F06c question broker for the existing deterministic harness.
//! No I/O, permissions, credentials, provider callbacks or durable recovery.
//! The host authenticates the user, reviews resources and owns the clock.
//! Free text and presentation are untrusted data, never tool grants.
use crate::{Error as HarnessError, Failure, Harness, Revision, Usage};
use ai_domain::{EvidenceId, OwnerId, RunId, RunState};
use ai_tool_broker::Scope;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::{AtomicU64, Ordering},
};

const MAX_WIRE: usize = 32 * 1024;
const MAX_QUESTIONS: usize = 8;
const MAX_OPTIONS: usize = 16;
const MAX_TEXT: usize = 2048;
const MAX_REQUESTS: usize = 32;
const MAX_EDITS: usize = 32;
const MAX_TTL: u64 = 3_600_000;
static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Harness(HarnessError),
    Invalid,
    Limit,
    State,
    Scope,
    Stale,
    Denied,
    Missing,
    Conflict,
}
impl From<HarnessError> for Error {
    fn from(e: HarnessError) -> Self {
        Self::Harness(e)
    }
}
fn id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
fn text(s: &str, max: usize) -> bool {
    !s.trim().is_empty()
        && s.len() <= max
        && !s
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
}
fn nonzero(h: Revision) -> bool {
    h != [0; 32]
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OptionItem {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Kind {
    Single {
        options: Vec<OptionItem>,
        allow_other: bool,
    },
    Multi {
        options: Vec<OptionItem>,
        min: usize,
        max: usize,
        allow_other: bool,
    },
    Text {
        max_bytes: usize,
    },
    Number {
        min: i64,
        max: i64,
    },
    Boolean,
    /// Opaque host-reviewed resource IDs, not paths, URLs or credentials.
    Path {
        options: Vec<OptionItem>,
    },
    Model {
        options: Vec<OptionItem>,
    },
    Node {
        options: Vec<OptionItem>,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Resource {
    Path,
    Model,
    Node,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(
    tag = "type",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Value {
    Single(String),
    Multi(Vec<String>),
    Text(String),
    Number(i64),
    Boolean(bool),
    Path(String),
    Model(String),
    Node(String),
    Other(String),
    Delegate,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Recommendation {
    pub value: Value,
    pub reason: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Question {
    pub id: String,
    pub prompt: String,
    pub required: bool,
    pub allow_delegate: bool,
    pub kind: Kind,
    pub recommendation: Option<Recommendation>,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    pub version: u32,
    pub reason: String,
    pub questions: Vec<Question>,
}

/// Host-owned allowlist for resource selectors and delegation. A model
/// cannot authorize arbitrary paths/models/nodes or deem its own question safe.
#[derive(Debug, Default)]
pub struct ReviewPolicy {
    pub resources: BTreeMap<Resource, BTreeMap<String, OptionItem>>,
    /// Exact reviewed question fingerprints, not blanket permission by ID.
    pub delegable: BTreeMap<String, Revision>,
}
impl Kind {
    fn options(&self) -> Option<&[OptionItem]> {
        match self {
            Self::Single { options, .. }
            | Self::Multi { options, .. }
            | Self::Path { options }
            | Self::Model { options }
            | Self::Node { options } => Some(options),
            _ => None,
        }
    }
    fn resource(&self) -> Option<Resource> {
        match self {
            Self::Path { .. } => Some(Resource::Path),
            Self::Model { .. } => Some(Resource::Model),
            Self::Node { .. } => Some(Resource::Node),
            _ => None,
        }
    }
    fn validate(&self, policy: &ReviewPolicy) -> Result<(), Error> {
        if let Some(options) = self.options() {
            if options.is_empty() || options.len() > MAX_OPTIONS {
                return Err(Error::Limit);
            }
            let mut seen = BTreeSet::new();
            for o in options {
                if !id(&o.id)
                    || !text(&o.label, 256)
                    || o.description.as_ref().is_some_and(|s| !text(s, 512))
                    || !seen.insert(o.id.as_str())
                {
                    return Err(Error::Invalid);
                }
                if let Some(resource) = self.resource() {
                    if policy
                        .resources
                        .get(&resource)
                        .and_then(|items| items.get(&o.id))
                        != Some(o)
                    {
                        return Err(Error::Denied);
                    }
                }
            }
        }
        match self {
            Self::Multi {
                options, min, max, ..
            } if *min == 0 || min > max || *max > options.len() => Err(Error::Invalid),
            Self::Text { max_bytes } if !(1..=MAX_TEXT).contains(max_bytes) => Err(Error::Limit),
            Self::Number { min, max } if min > max => Err(Error::Invalid),
            _ => Ok(()),
        }
    }
    fn contains(&self, s: &str) -> bool {
        self.options().is_some_and(|o| o.iter().any(|x| x.id == s))
    }
    fn accepts(&self, value: &Value) -> bool {
        match (self, value) {
            (Self::Single { .. }, Value::Single(x))
            | (Self::Path { .. }, Value::Path(x))
            | (Self::Model { .. }, Value::Model(x))
            | (Self::Node { .. }, Value::Node(x)) => self.contains(x),
            (Self::Multi { min, max, .. }, Value::Multi(xs)) => {
                (*min..=*max).contains(&xs.len())
                    && xs.iter().all(|x| self.contains(x))
                    && xs.iter().collect::<BTreeSet<_>>().len() == xs.len()
            }
            (
                Self::Single {
                    allow_other: true, ..
                },
                Value::Other(s),
            ) => text(s, MAX_TEXT),
            (
                Self::Multi {
                    allow_other: true,
                    min: 1,
                    ..
                },
                Value::Other(s),
            ) => text(s, MAX_TEXT),
            (Self::Text { max_bytes }, Value::Text(s)) => text(s, *max_bytes),
            (Self::Number { min, max }, Value::Number(n)) => (*min..=*max).contains(n),
            (Self::Boolean, Value::Boolean(_)) => true,
            _ => false,
        }
    }
}
impl Spec {
    pub fn parse(raw: &str, policy: &ReviewPolicy) -> Result<Self, Error> {
        if raw.is_empty() || raw.len() > MAX_WIRE {
            return Err(Error::Limit);
        }
        let spec: Self = serde_json::from_str(raw).map_err(|_| Error::Invalid)?;
        if spec.version != 1
            || !text(&spec.reason, MAX_TEXT)
            || spec.questions.is_empty()
            || spec.questions.len() > MAX_QUESTIONS
        {
            return Err(Error::Invalid);
        }
        let mut ids = BTreeSet::new();
        for q in &spec.questions {
            if !id(&q.id) || !ids.insert(q.id.as_str()) || !text(&q.prompt, 1024) {
                return Err(Error::Invalid);
            }
            q.kind.validate(policy)?;
            if q.allow_delegate
                && (policy.delegable.get(&q.id) != Some(&q.fingerprint()?)
                    || !matches!(q.kind, Kind::Single { .. } | Kind::Boolean))
            {
                return Err(Error::Denied);
            }
            if let Some(r) = &q.recommendation {
                if !text(&r.reason, 512) || !q.kind.accepts(&r.value) {
                    return Err(Error::Invalid);
                }
            }
        }
        Ok(spec)
    }
}
impl Question {
    /// Version-local digest of all typed presentation and constraints.
    /// A host reviews this exact question before enabling delegation.
    pub fn fingerprint(&self) -> Result<Revision, Error> {
        let bytes = serde_json::to_vec(self).map_err(|_| Error::Invalid)?;
        if bytes.len() > MAX_WIRE {
            return Err(Error::Limit);
        }
        let mut h = Sha256::new();
        h.update(b"rustollama-question-v1\0");
        h.update(bytes);
        Ok(h.finalize().into())
    }
    fn accepts(&self, value: &Value) -> bool {
        match value {
            Value::Delegate => self.allow_delegate,
            _ => self.kind.accepts(value),
        }
    }
}

/// Host metadata. Task IDs and provider request IDs are correlation only;
/// the caller must establish which tasks really block and validate native
/// provider support before bridging. No implicit callback is emitted.
#[derive(Debug, Clone)]
pub struct Context {
    pub policy_revision: Revision,
    pub blocking_tasks: Vec<String>,
    pub provider_request: Option<String>,
    pub ttl_ms: u64,
}
impl Context {
    fn valid(&self) -> bool {
        nonzero(self.policy_revision)
            && (1..=MAX_TTL).contains(&self.ttl_ms)
            && self.blocking_tasks.len() <= 32
            && self.blocking_tasks.iter().all(|s| id(s))
            && self.blocking_tasks.iter().collect::<BTreeSet<_>>().len()
                == self.blocking_tasks.len()
            && self.provider_request.as_ref().is_none_or(|s| id(s))
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub scope: Scope,
    pub run: RunId,
    pub turn: u32,
    pub revision: Revision,
    pub policy_revision: Revision,
    pub spec_sha256: Revision,
    pub incarnation: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Pending,
    Answered,
    Resumed,
    Cancelled,
    Expired,
    Invalidated,
    Failed,
}
#[derive(Debug, Clone)]
pub struct Request {
    pub key: Key,
    pub spec: Spec,
    pub created_ms: u64,
    pub expires_ms: u64,
    pub blocking_tasks: Vec<String>,
    pub provider_request: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub question: String,
    pub value: Option<Value>,
}
/// None removes an answer. Submission is explicit and atomic; recommendations
/// are never inserted into draft state. Host authenticates user independently.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    pub key: Key,
    pub user: OwnerId,
    pub expected_version: u32,
    pub idempotency_key: String,
    pub edits: Vec<Edit>,
    pub submit: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    pub key: Key,
    pub version: u32,
    pub status: Status,
    pub answered_ids: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub key: Key,
    pub status: Status,
    pub version: u32,
    pub elapsed_ms: u64,
    pub evidence: Option<EvidenceId>,
}
/// Response payload for next context assembly, not a permission or command.
/// No presentation markup, recommendations or raw provider message included.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub key: Key,
    pub version: u32,
    pub user: OwnerId,
    pub answered_ms: u64,
    pub values: BTreeMap<String, Value>,
}
#[derive(Debug, Clone)]
pub struct Resume {
    pub key: Key,
    pub version: u32,
    pub current_revision: Revision,
    pub current_policy: Revision,
    pub evidence: EvidenceId,
    /// Trusted host has checked task applicability and resource lifecycle,
    /// including native callbacks if relevant. No authorization to act.
    pub preconditions_confirmed: bool,
}
struct Active {
    request: Request,
    status: Status,
    version: u32,
    values: BTreeMap<String, Value>,
    last: Option<(Update, Receipt)>,
    used_keys: BTreeSet<String>,
    answered_ms: Option<u64>,
}
#[derive(Default)]
pub(crate) struct Gate {
    active: Option<Active>,
    history: Vec<Summary>,
    now: u64,
}
impl Gate {
    pub(crate) fn blocked(&self) -> bool {
        self.active.is_some()
    }
    pub(crate) fn expire(&mut self, now: u64) -> bool {
        self.now = now;
        if self
            .active
            .as_ref()
            .is_some_and(|a| now >= a.request.expires_ms)
        {
            self.abandon(Status::Expired);
            true
        } else {
            false
        }
    }
    pub(crate) fn set_now(&mut self, now: u64) {
        self.now = now;
    }
    pub(crate) fn abandon(&mut self, status: Status) {
        if let Some(a) = self.active.take() {
            self.history.push(Summary {
                key: a.request.key,
                status,
                version: a.version,
                elapsed_ms: self.now,
                evidence: None,
            });
        }
    }
    fn open(&mut self, request: Request) -> Result<(), Error> {
        if self.blocked() {
            return Err(Error::State);
        }
        if self.history.len() >= MAX_REQUESTS {
            return Err(Error::Limit);
        }
        self.active = Some(Active {
            request,
            status: Status::Pending,
            version: 0,
            values: BTreeMap::new(),
            last: None,
            used_keys: BTreeSet::new(),
            answered_ms: None,
        });
        Ok(())
    }
    fn update(&mut self, update: Update) -> Result<Receipt, Error> {
        let a = self.active.as_mut().ok_or(Error::State)?;
        if update.key != a.request.key || update.user != a.request.key.scope.owner {
            return Err(Error::Scope);
        }
        if !id(&update.idempotency_key) || update.edits.len() > MAX_QUESTIONS {
            return Err(Error::Invalid);
        }
        if let Some((prior, receipt)) = &a.last {
            if prior.idempotency_key == update.idempotency_key {
                return if prior == &update {
                    Ok(receipt.clone())
                } else {
                    Err(Error::Conflict)
                };
            }
        }
        if a.used_keys.contains(&update.idempotency_key) || update.expected_version != a.version {
            return Err(Error::Stale);
        }
        if a.status != Status::Pending {
            return Err(Error::State);
        }
        if a.used_keys.len() >= MAX_EDITS
            && !(a.used_keys.len() == MAX_EDITS && update.submit && update.edits.is_empty())
        {
            return Err(Error::Limit);
        }
        if update.edits.is_empty() && !update.submit {
            return Err(Error::Invalid);
        }
        let mut seen = BTreeSet::new();
        let mut next = a.values.clone();
        for edit in &update.edits {
            if !seen.insert(edit.question.as_str()) {
                return Err(Error::Invalid);
            }
            let q = a
                .request
                .spec
                .questions
                .iter()
                .find(|q| q.id == edit.question)
                .ok_or(Error::Invalid)?;
            match &edit.value {
                Some(v) if q.accepts(v) => {
                    next.insert(q.id.clone(), v.clone());
                }
                Some(_) => return Err(Error::Invalid),
                None => {
                    next.remove(&q.id);
                }
            }
        }
        if update.submit
            && a.request
                .spec
                .questions
                .iter()
                .any(|q| q.required && !next.contains_key(&q.id))
        {
            return Err(Error::Missing);
        }
        let version = a.version.checked_add(1).ok_or(Error::Limit)?;
        let status = if update.submit {
            Status::Answered
        } else {
            Status::Pending
        };
        let receipt = Receipt {
            key: a.request.key.clone(),
            version,
            status,
            answered_ids: next.keys().cloned().collect(),
        };
        a.values = next;
        a.version = version;
        a.status = status;
        if update.submit {
            a.answered_ms = Some(self.now);
        }
        a.used_keys.insert(update.idempotency_key.clone());
        a.last = Some((update, receipt.clone()));
        Ok(receipt)
    }
    fn resume(&mut self, resume: Resume) -> Result<Response, Error> {
        let a = self.active.as_ref().ok_or(Error::State)?;
        if a.request.key != resume.key || a.version != resume.version {
            return Err(Error::Stale);
        }
        if a.status != Status::Answered || !resume.preconditions_confirmed {
            return Err(Error::Denied);
        }
        if resume.current_revision != a.request.key.revision
            || resume.current_policy != a.request.key.policy_revision
        {
            self.abandon(Status::Invalidated);
            return Err(Error::Stale);
        }
        if self
            .history
            .iter()
            .any(|h| h.evidence.as_ref() == Some(&resume.evidence))
        {
            return Err(Error::Stale);
        }
        let answered_ms = a.answered_ms.ok_or(Error::State)?;
        let a = self.active.take().ok_or(Error::State)?;
        let response = Response {
            user: a.request.key.scope.owner.clone(),
            key: a.request.key.clone(),
            version: a.version,
            answered_ms,
            values: a.values,
        };
        self.history.push(Summary {
            key: a.request.key,
            status: Status::Resumed,
            version: a.version,
            elapsed_ms: self.now,
            evidence: Some(resume.evidence),
        });
        Ok(response)
    }
}

impl Harness {
    /// Question lifecycle is separate from RunState::Approval. The legacy
    /// RunState remains Model while waiting; callers must inspect this
    /// overlay. begin_model is blocked until answer/resume or termination.
    pub fn question(&self) -> Option<(&Request, Status, u32, &BTreeMap<String, Value>)> {
        self.questions
            .active
            .as_ref()
            .map(|a| (&a.request, a.status, a.version, &a.values))
    }
    pub fn question_history(&self) -> &[Summary] {
        &self.questions.history
    }
    /// Model adapter submits a structured ask_user instead of a tool/final
    /// proposal. Account usage exactly once, keep the same run deadline.
    /// No actual invocation or token estimation by this module.
    #[allow(clippy::too_many_arguments)]
    pub fn ask_user(
        &mut self,
        elapsed_ms: u64,
        turn_id: u32,
        usage: Option<Usage>,
        raw: &str,
        context: Context,
        policy: &ReviewPolicy,
    ) -> Result<Key, Error> {
        self.clock(elapsed_ms)?;
        if self.state != RunState::Model || self.questions.blocked() {
            return Err(Error::State);
        }
        let turn = self.turn.ok_or(Error::State)?;
        if turn.id != turn_id {
            return Err(Error::Stale);
        }
        let Some(usage) = usage else {
            return Err(self.stop(Failure::UsageUnknown).into());
        };
        if usage.prompt_tokens != turn.prompt_tokens || usage.output_tokens > turn.max_output {
            return Err(self.stop(Failure::UsageMismatch).into());
        }
        self.turn = None;
        self.tokens += usage.prompt_tokens + usage.output_tokens;
        let spec = match Spec::parse(raw, policy) {
            Ok(s) => s,
            Err(e) => {
                self.stop(Failure::InvalidText);
                return Err(e);
            }
        };
        if !context.valid() || self.scope.conversation.is_none() || !nonzero(self.revision) {
            self.stop(Failure::InvalidText);
            return Err(Error::Invalid);
        }
        let expires_ms = elapsed_ms
            .checked_add(context.ttl_ms)
            .ok_or(Error::Limit)?
            .min(self.limits.deadline_ms);
        let incarnation = NEXT_REQUEST
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| Error::Limit)?;
        let spec_bytes = serde_json::to_vec(&spec).map_err(|_| Error::Invalid)?;
        let mut hash = Sha256::new();
        hash.update(b"rustollama-question-spec-v1\0");
        hash.update(spec_bytes);
        let key = Key {
            scope: self.scope.clone(),
            run: self.run.clone(),
            turn: turn_id,
            revision: self.revision,
            policy_revision: context.policy_revision,
            spec_sha256: hash.finalize().into(),
            incarnation,
        };
        let request = Request {
            key: key.clone(),
            spec,
            created_ms: elapsed_ms,
            expires_ms,
            blocking_tasks: context.blocking_tasks,
            provider_request: context.provider_request,
        };
        if let Err(e) = self.questions.open(request) {
            self.stop(Failure::InvalidText);
            return Err(e);
        }
        Ok(key)
    }
    pub fn answer_question(&mut self, elapsed_ms: u64, update: Update) -> Result<Receipt, Error> {
        self.clock(elapsed_ms)?;
        self.questions.update(update)
    }
    /// Host must explicitly revalidate before releasing the pause. Changed
    /// workspace/policy invalidates instead of rebasing answers silently.
    /// A new model turn consumes normal budgets and needs normal tool policy.
    pub fn resume_question(&mut self, elapsed_ms: u64, resume: Resume) -> Result<Response, Error> {
        self.clock(elapsed_ms)?;
        let was_blocked = self.questions.blocked();
        let result = self.questions.resume(resume);
        if was_blocked && matches!(result, Err(Error::Stale)) && !self.questions.blocked() {
            self.stop(Failure::StaleRevision);
        }
        result
    }
    pub fn cancel_question(
        &mut self,
        elapsed_ms: u64,
        key: &Key,
        user: &OwnerId,
    ) -> Result<(), Error> {
        self.clock(elapsed_ms)?;
        let a = self.questions.active.as_ref().ok_or(Error::State)?;
        if &a.request.key != key || &key.scope.owner != user {
            return Err(Error::Scope);
        }
        self.cancel(elapsed_ms)?;
        Ok(())
    }
}
