//! Native consumer boundary. Returns typed data only; the host authenticates
//! users, owns the clipboard and sends resumed answers to the provider.
use super::{Block, Body, Content, Context, Error, Key, Store};
use crate::{Harness, Record, questions};
use ai_domain::OwnerId;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionView {
    pub spec: questions::Spec,
    pub status: questions::Status,
    pub version: u32,
    pub values: BTreeMap<String, questions::Value>,
    pub expires_ms: u64,
    pub interactive: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyKind {
    Plain,
    Code,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerError {
    Block(Error),
    Broker(questions::Error),
}
impl From<Error> for AnswerError {
    fn from(e: Error) -> Self {
        Self::Block(e)
    }
}
impl From<questions::Error> for AnswerError {
    fn from(e: questions::Error) -> Self {
        Self::Broker(e)
    }
}

impl Store {
    fn exact(&self, key: &Key, user: &OwnerId) -> Result<&Block, Error> {
        self.check_key(key)?;
        if &key.context.scope.owner != user {
            return Err(Error::Scope);
        }
        self.blocks
            .get(&key.block)
            .filter(|b| b.key == *key)
            .ok_or(Error::Stale)
    }

    /// Literal clipboard payload, not a clipboard side effect. Never includes
    /// form answers; code is copied exactly, not as Markdown or a command.
    pub fn copy_payload(&self, key: &Key, user: &OwnerId, kind: CopyKind) -> Result<String, Error> {
        let b = self.exact(key, user)?;
        match (&b.content, kind) {
            (Content::Visual(Body::Code(c)), CopyKind::Code) => Ok(c.source.clone()),
            (Content::Visual(_), CopyKind::Plain) => Ok(b.fallback.clone()),
            _ => Err(Error::Schema),
        }
    }

    /// Fetch current broker values only for the authenticated owner and exact
    /// block incarnation. Historical questions expose no cached draft.
    pub fn question_view(
        &self,
        key: &Key,
        user: &OwnerId,
        h: &Harness,
        elapsed_ms: u64,
    ) -> Result<QuestionView, Error> {
        let b = self.exact(key, user)?;
        let Content::Question { key: q, spec } = &b.content else {
            return Err(Error::Question);
        };
        let q = q.as_ref();
        let (r, status, version, values) = h
            .question()
            .filter(|(r, ..)| &r.key == q)
            .ok_or(Error::Stale)?;
        if elapsed_ms < r.created_ms || elapsed_ms >= r.expires_ms {
            return Err(Error::Stale);
        }
        Ok(QuestionView {
            spec: spec.clone(),
            status,
            version,
            values: values.clone(),
            expires_ms: r.expires_ms,
            interactive: status == questions::Status::Pending,
        })
    }

    /// UI provides edits, version and idempotency key, but never chooses the
    /// question identity. The broker owns all validation and submit semantics.
    #[allow(clippy::too_many_arguments)]
    pub fn edit_question(
        &self,
        key: &Key,
        user: &OwnerId,
        h: &mut Harness,
        elapsed_ms: u64,
        expected_version: u32,
        idempotency_key: String,
        edits: Vec<questions::Edit>,
        submit: bool,
    ) -> Result<questions::Receipt, AnswerError> {
        let b = self.exact(key, user)?;
        let Content::Question { key: q, .. } = &b.content else {
            return Err(Error::Question.into());
        };
        let q = q.as_ref();
        Ok(h.answer_question(
            elapsed_ms,
            questions::Update {
                key: q.clone(),
                user: user.clone(),
                expected_version,
                idempotency_key,
                edits,
                submit,
            },
        )?)
    }
}

/// Completed, verified tool history from the trusted harness, never model
/// JSON. Run-level (not attributed to a turn); no raw arguments or outputs.
pub fn tool_history<'a>(
    context: &Context,
    user: &OwnerId,
    h: &'a Harness,
) -> Result<&'a [Record], Error> {
    if &context.scope.owner != user
        || context.scope != h.scope
        || context.run != h.run
        || context.workspace_revision != h.revision
        || context.turn == 0
        || context.scope.conversation.is_none()
    {
        return Err(Error::Scope);
    }
    Ok(h.records())
}

// Redacted tool cards, bound to exact owner, conversation and run.
// The caller must authenticate identity. No grant, raw arguments or outputs.
pub use crate::tool_lifecycle::{ToolStatus, ToolView};
pub fn tool_page<'a>(
    context: &Context,
    user: &OwnerId,
    h: &'a Harness,
    after_call: u32,
    limit: usize,
) -> Result<Vec<&'a ToolView>, Error> {
    if &context.scope.owner != user
        || context.scope != h.scope
        || context.run != h.run
        || context.scope.conversation.is_none()
        || context.turn == 0
        || context.turn > h.steps
    {
        return Err(Error::Scope);
    }
    if !(1..=128).contains(&limit) {
        return Err(Error::Bounds);
    }
    // The historical request revision, not the current workspace revision,
    // determines which turn the card belongs to after a successful write.
    Ok(h.tool_lifecycle
        .iter()
        .filter(|v| {
            v.turn == context.turn
                && v.request_revision == context.workspace_revision
                && v.call_id > after_call
        })
        .take(limit)
        .collect())
}
