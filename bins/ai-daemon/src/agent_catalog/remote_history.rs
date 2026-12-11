//! Owner-scoped SSH lifecycle metadata. This is not a global node lease.
use super::{Error, exists_private, kernel_uid, load, lock, publish, read_private};
use ai_agent_core::delegation::orchestration::catalog::{ModelPin, NodePreference};
use ai_tool_broker::Scope;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, path::Path};

pub(super) const FILE: &str = "remote-history.v1.json";
const VERSION: u8 = 1;
const LIMIT: usize = 1024;
const MAX_BYTES: usize = 512 * 1024;
const PAGE: usize = 16;

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Dispatch {
    pub attempt: String,
    pub endpoint: String,
    pub agent: String,
    pub revision: u64,
    pub model_sha256: String,
    pub token_budget: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum State {
    OutcomeUnknown,
    Complete {
        prompt_tokens: u64,
        completion_tokens: u64,
    },
    Failed,
    TimedOut,
    Cancelled,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Row {
    dispatch: Dispatch,
    state: State,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    version: u8,
    scope: String,
    attempts: Vec<Row>,
}

fn hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Dispatch {
    fn valid(&self) -> bool {
        hash(&self.attempt)
            && hash(&self.endpoint)
            && hash(&self.model_sha256)
            && ai_ipc::delegation::valid_task_id(&self.agent)
            && (2..=512).contains(&self.token_budget)
    }
}

impl State {
    fn valid(self, budget: u64) -> bool {
        match self {
            Self::Complete {
                prompt_tokens,
                completion_tokens,
            } => {
                prompt_tokens > 0
                    && completion_tokens > 0
                    && prompt_tokens
                        .checked_add(completion_tokens)
                        .is_some_and(|sum| sum <= budget)
            }
            _ => true,
        }
    }
}

fn journal(dir: &Path, uid: u32, scope: &Scope) -> Result<Journal, Error> {
    let identity = serde_json::to_vec(&(
        scope.owner.as_str(),
        scope.workspace.as_str(),
        scope.project.as_ref().ok_or(Error::Invalid)?.as_str(),
        scope.conversation.as_ref().ok_or(Error::Invalid)?.as_str(),
    ))
    .map_err(|_| Error::Invalid)?;
    let mut sha = Sha256::new();
    sha.update(b"rustollama/f15/remote-history/scope/v1\0");
    sha.update(identity);
    let scope = format!("{:x}", sha.finalize());
    let Some(bytes) = read_private(&dir.join(FILE), uid, MAX_BYTES)? else {
        return Ok(Journal {
            version: VERSION,
            scope,
            attempts: Vec::new(),
        });
    };
    let value: Journal = serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
    let mut seen = BTreeSet::new();
    if value.version != VERSION
        || value.scope != scope
        || value.attempts.len() > LIMIT
        || value.attempts.iter().any(|row| {
            !row.dispatch.valid()
                || !row.state.valid(row.dispatch.token_budget)
                || !seen.insert(row.dispatch.attempt.as_str())
        })
    {
        return Err(Error::IntentConflict);
    }
    Ok(value)
}

fn save(dir: &Path, uid: u32, value: &Journal) -> Result<(), Error> {
    let path = dir.join(FILE);
    let bytes = serde_json::to_vec(value).map_err(|_| Error::Invalid)?;
    if bytes.len() > MAX_BYTES {
        return Err(Error::Limit);
    }
    publish(dir, &path, uid, &bytes, !exists_private(&path, uid)?)
}

/// Persist before any Launch bytes are written. No credential, prompt,
/// result or prompt digest enters the journal.
pub fn begin(dir: &Path, scope: &Scope, dispatch: &Dispatch) -> Result<(), Error> {
    if !dispatch.valid() {
        return Err(Error::Invalid);
    }
    let uid = kernel_uid();
    let _lease = lock(dir, uid)?;
    let catalog = load(dir, uid, scope)?;
    let profile = catalog.profile_at(scope, dispatch.revision, &dispatch.agent)?;
    if profile.node != NodePreference::Automatic
        || !ModelPin::parse(&profile.local_model)
            .is_some_and(|model| model.blob_sha256 == dispatch.model_sha256.as_str())
    {
        return Err(Error::IntentConflict);
    }
    let mut value = journal(dir, uid, scope)?;
    if value.attempts.len() >= LIMIT {
        return Err(Error::Limit);
    }
    if value.attempts.iter().any(|row| {
        row.dispatch.attempt == dispatch.attempt
            || (row.dispatch.endpoint == dispatch.endpoint && row.state == State::OutcomeUnknown)
    }) {
        return Err(Error::IntentConflict);
    }
    value.attempts.push(Row {
        dispatch: dispatch.clone(),
        state: State::OutcomeUnknown,
    });
    save(dir, uid, &value)
}

/// The transport calls this only after checking the matching terminal
/// frame and successful SSH exit. Never settles merely because SSH died.
pub fn finish(dir: &Path, scope: &Scope, dispatch: &Dispatch, state: State) -> Result<(), Error> {
    if state == State::OutcomeUnknown || !state.valid(dispatch.token_budget) {
        return Err(Error::Invalid);
    }
    let uid = kernel_uid();
    let _lease = lock(dir, uid)?;
    load(dir, uid, scope)?;
    let mut value = journal(dir, uid, scope)?;
    let row = value
        .attempts
        .iter_mut()
        .find(|row| &row.dispatch == dispatch)
        .ok_or(Error::IntentConflict)?;
    if row.state != State::OutcomeUnknown {
        return Err(Error::IntentConflict);
    }
    row.state = state;
    save(dir, uid, &value)
}

pub enum Query {
    Page { after: Option<String> },
    Attempt(String),
}

impl Query {
    pub fn parse(args: &[std::ffi::OsString]) -> Result<Self, Error> {
        let key = |id: &std::ffi::OsStr| {
            id.to_str()
                .filter(|value| hash(value))
                .map(str::to_owned)
                .ok_or(Error::Invalid)
        };
        match args {
            [] => Ok(Self::Page { after: None }),
            [flag, id] if flag == "--after" => Ok(Self::Page {
                after: Some(key(id)?),
            }),
            [flag, id] if flag == "--attempt" => Ok(Self::Attempt(key(id)?)),
            _ => Err(Error::Invalid),
        }
    }

    pub fn read(self, dir: &Path, scope: &Scope) -> Result<String, Error> {
        let uid = kernel_uid();
        let _lease = lock(dir, uid)?;
        load(dir, uid, scope)?;
        let value = journal(dir, uid, scope)?;
        let offset = |id: &str| {
            value
                .attempts
                .iter()
                .position(|row| row.dispatch.attempt == id)
                .ok_or(Error::Invalid)
        };
        let (rows, next_after) = match self {
            Self::Page { after } => {
                let start = after
                    .as_deref()
                    .map(offset)
                    .transpose()?
                    .map_or(0, |i| i + 1);
                let end = (start + PAGE).min(value.attempts.len());
                let next_after = if end < value.attempts.len() {
                    Some(value.attempts[end - 1].dispatch.attempt.as_str())
                } else {
                    None
                };
                (&value.attempts[start..end], next_after)
            }
            Self::Attempt(attempt) => {
                let index = offset(&attempt)?;
                (&value.attempts[index..=index], None)
            }
        };
        serde_json::to_string(&serde_json::json!({
            "version": VERSION, "attempts": rows, "next_after": next_after,
        }))
        .map_err(|_| Error::Invalid)
    }
}
