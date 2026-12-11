//! Bounded client protocol for a previously authenticated host connection.
//! Uses a distinct versioned JSON payload inside a negotiated control frame.
//! Do not add these operations to the diagnostic-only IPC endpoint. This
//! module does not authenticate peers, open sockets or authorize tools.
use super::consumer::{AnswerError, CopyKind, ToolStatus};
use super::conversation::Conversation;
use super::{Block, Content, Context, Error, Key, id, valid};
use crate::{Harness, Revision, questions};
use ai_domain::{OwnerId, RunId, RunState};
use ai_tool_broker::Scope;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const MAX_REQUEST_BYTES: usize = 64 * 1024;
pub const MAX_REPLY_BYTES: usize = 2 * 1024 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireError {
    Invalid,
    Size,
    Identity,
    Unavailable,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BlockRef {
    turn: u32,
    block: String,
    revision: u32,
    workspace_revision: Revision,
    fingerprint: Revision,
    instance: Option<u64>,
}
impl BlockRef {
    fn from(b: &Block) -> Self {
        Self {
            turn: b.key.context.turn,
            block: b.key.block.clone(),
            revision: b.key.revision,
            workspace_revision: b.key.context.workspace_revision,
            fingerprint: b.fingerprint,
            instance: match &b.content {
                Content::Question { key, .. } => Some(key.incarnation),
                _ => None,
            },
        }
    }
    fn valid(&self) -> bool {
        self.turn > 0
            && self.revision > 0
            && id(&self.block)
            && valid(self.workspace_revision)
            && valid(self.fingerprint)
            && self.instance.is_none_or(|n| n > 0)
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    question: String,
    value: Option<questions::Value>,
}
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    List {
        after_turn: u32,
        limit: usize,
    },
    Get {
        target: BlockRef,
    },
    Copy {
        target: BlockRef,
        code: bool,
    },
    Check {
        target: BlockRef,
        item: String,
        checked: bool,
    },
    EditForm {
        target: BlockRef,
        version: u32,
        event: String,
        edits: Vec<Edit>,
        submit: bool,
    },
    CancelForm {
        target: BlockRef,
        version: u32,
    },
    TableRows {
        target: BlockRef,
        column: String,
        descending: bool,
        filter: Option<String>,
        offset: usize,
        limit: usize,
    },
    ChartDomain {
        target: BlockRef,
    },
    DiagramPreview {
        target: BlockRef,
    },
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    version: u32,
    request: String,
    action: Action,
}
/// A host creates this after authenticating the peer and selecting the run.
/// The incoming packet has no owner, provider, run or workspace selectors.
pub struct ClientSession {
    owner: OwnerId,
    scope: Scope,
    run: RunId,
}
fn form_status(s: questions::Status) -> &'static str {
    match s {
        questions::Status::Pending => "pending",
        questions::Status::Answered => "answered",
        questions::Status::Resumed => "resumed",
        questions::Status::Cancelled => "cancelled",
        questions::Status::Expired => "expired",
        questions::Status::Invalidated => "invalidated",
        questions::Status::Failed => "failed",
    }
}
fn tool_status(s: ToolStatus) -> &'static str {
    match s {
        ToolStatus::Requested => "requested",
        ToolStatus::AwaitingApproval => "awaiting_approval",
        ToolStatus::AuthorizedRunning => "authorized_running",
        ToolStatus::ObservedSuccess => "observed_success",
        ToolStatus::Failed => "failed",
        ToolStatus::Cancelled => "cancelled",
    }
}
fn run_status(s: RunState) -> &'static str {
    match s {
        RunState::Queued => "queued",
        RunState::Preparing => "preparing",
        RunState::Model => "model",
        RunState::ToolRequest => "tool_request",
        RunState::Approval => "approval",
        RunState::RunningTool => "running_tool",
        RunState::Completed => "completed",
        RunState::Failed => "failed",
        RunState::Cancelled => "cancelled",
        RunState::Interrupted => "interrupted",
    }
}
fn block_error(e: Error) -> &'static str {
    match e {
        Error::Stale => "stale",
        Error::Conflict => "conflict",
        Error::Capacity | Error::Size => "capacity",
        Error::Scope => "unavailable",
        _ => "invalid",
    }
}
fn answer_error(e: AnswerError) -> &'static str {
    match e {
        AnswerError::Block(e) => block_error(e),
        AnswerError::Broker(e) => match e {
            questions::Error::Stale => "stale",
            questions::Error::Conflict => "conflict",
            questions::Error::Missing => "missing_answer",
            questions::Error::State => "unavailable",
            questions::Error::Limit => "capacity",
            _ => "invalid",
        },
    }
}
impl ClientSession {
    pub fn new(c: &Conversation, h: &Harness, user: &OwnerId) -> Result<Self, WireError> {
        c.host(h, user).map_err(|_| WireError::Identity)?;
        Ok(Self {
            owner: user.clone(),
            scope: c.scope.clone(),
            run: c.run.clone(),
        })
    }
    fn resolve(&self, c: &Conversation, target: &BlockRef) -> Result<Key, &'static str> {
        if !target.valid() {
            return Err("invalid");
        }
        let key = Key {
            context: Context {
                scope: self.scope.clone(),
                run: self.run.clone(),
                turn: target.turn,
                workspace_revision: target.workspace_revision,
            },
            block: target.block.clone(),
            revision: target.revision,
        };
        let store = c.store(&key, &self.owner).map_err(block_error)?;
        let b = store.blocks.get(&key.block).ok_or("stale")?;
        if &BlockRef::from(b) != target {
            return Err("stale");
        }
        Ok(key)
    }
    /// Called only on an authenticated client route. The host supplies a
    /// trusted elapsed clock. Reply error codes contain no submitted text.
    pub fn dispatch(
        &self,
        c: &mut Conversation,
        h: &mut Harness,
        now: u64,
        raw: &[u8],
    ) -> Result<Vec<u8>, WireError> {
        if c.scope != self.scope || c.run != self.run || c.host(h, &self.owner).is_err() {
            return Err(WireError::Identity);
        }
        if raw.is_empty() || raw.len() > MAX_REQUEST_BYTES {
            return Err(WireError::Size);
        }
        let request: Request = serde_json::from_slice(raw).map_err(|_| WireError::Invalid)?;
        if request.version != 1 || !id(&request.request) {
            return Err(WireError::Invalid);
        }
        let result = if now < h.elapsed {
            Err("stale")
        } else {
            self.action(c, h, now, request.action)
        };
        let reply = match result {
            Ok(data) => json!({"version":1,"request":request.request,"ok":true,"data":data}),
            Err(code) => json!({"version":1,"request":request.request,"ok":false,"error":code}),
        };
        let bytes = serde_json::to_vec(&reply).map_err(|_| WireError::Unavailable)?;
        if bytes.len() > MAX_REPLY_BYTES {
            return Err(WireError::Size);
        }
        Ok(bytes)
    }
    fn action(
        &self,
        c: &mut Conversation,
        h: &mut Harness,
        now: u64,
        action: Action,
    ) -> Result<Value, &'static str> {
        let user = &self.owner;
        match action {
            Action::List { after_turn, limit } => {
                let page = c
                    .page(user, h, now, after_turn, limit)
                    .map_err(block_error)?;
                let turns: Vec<Value> = page
                    .turns
                    .iter()
                    .map(|t| {
                        let blocks: Vec<_> =
                            t.blocks.iter().map(|b| BlockRef::from(b.block)).collect();
                        let tools:Vec<_>=t.tools.iter().map(|tool|json!({
                        "call":tool.call_id,"kind":format!("{:?}",tool.kind),
                        "status":tool_status(tool.status),"requested_ms":tool.requested_ms,
                        "started_ms":tool.started_ms,"updated_ms":tool.updated_ms,
                        "evidence":tool.evidence.as_ref().map(|e|e.as_str()),
                        "reconciliation_required":tool.reconciliation_required,
                    })).collect();
                        json!({"turn":t.turn,"blocks":blocks,"tools":tools})
                    })
                    .collect();
                Ok(
                    json!({"state":run_status(page.state),"turns":turns,"next_after":page.next_after}),
                )
            }
            Action::Get { target } => {
                let key = self.resolve(c, &target)?;
                let s = c.store(&key, user).map_err(block_error)?;
                let b = s.blocks.get(&key.block).ok_or("stale")?;
                let data = match &b.content {
                    Content::Visual(body) => json!({"kind":"visual","body":body,
                        "provenance":b.provenance,"fallback":b.fallback,
                        "evidence":b.evidence.iter().map(|e|e.as_str()).collect::<Vec<_>>(),
                        "checked":c.checked(&key,user).ok()}),
                    Content::Question { key: q, spec } => {
                        let q = q.as_ref();
                        let live = c.question(&key, user, h, now).ok();
                        let historical = h.question_history().iter().find(|x| &x.key == q);
                        let expired = h
                            .question()
                            .is_some_and(|(r, ..)| &r.key == q && now >= r.expires_ms);
                        let status = live
                            .as_ref()
                            .map(|v| form_status(v.status))
                            .or_else(|| historical.map(|s| form_status(s.status)))
                            .or_else(|| expired.then_some("expired"));
                        let delivery=c.delivery_receipt(&key,user).map_err(|_|"unavailable")?
                            .map(|r|json!({"status":match r.status{
                                super::delivery::Status::Accepted=>"accepted",super::delivery::Status::NotSent=>"not_sent",
                                super::delivery::Status::Unknown=>"unknown"},"observed_ms":r.observed_ms,
                                "evidence":r.evidence.as_ref().map(|e|e.as_str())}));
                        json!({"kind":"question","spec":spec,"status":status,
                            "interactive":live.as_ref().is_some_and(|v|v.interactive),
                            "version":live.as_ref().map(|v|v.version).or_else(||historical.map(|s|s.version)),
                            "values":live.as_ref().map(|v|&v.values),
                            "expires_ms":live.as_ref().map(|v|v.expires_ms),"delivery":delivery})
                    }
                };
                Ok(json!({"target":target,"content":data}))
            }
            Action::Copy { target, code } => {
                let key = self.resolve(c, &target)?;
                let value = c
                    .copy(
                        &key,
                        user,
                        if code {
                            CopyKind::Code
                        } else {
                            CopyKind::Plain
                        },
                    )
                    .map_err(block_error)?;
                Ok(json!({"literal":value}))
            }
            Action::Check {
                target,
                item,
                checked,
            } => {
                let key = self.resolve(c, &target)?;
                c.check(&key, user, &item, checked).map_err(block_error)?;
                Ok(json!({"checked":c.checked(&key,user).map_err(block_error)?}))
            }
            Action::EditForm {
                target,
                version,
                event,
                edits,
                submit,
            } => {
                if !id(&event) || edits.len() > 8 || edits.iter().any(|e| !id(&e.question)) {
                    return Err("invalid");
                }
                let key = self.resolve(c, &target)?;
                let edits = edits
                    .into_iter()
                    .map(|e| questions::Edit {
                        question: e.question,
                        value: e.value,
                    })
                    .collect();
                let r = c
                    .answer(&key, user, h, now, version, event, edits, submit)
                    .map_err(answer_error)?;
                Ok(
                    json!({"version":r.version,"status":form_status(r.status),"answered_ids":r.answered_ids}),
                )
            }
            Action::CancelForm { target, version } => {
                let key = self.resolve(c, &target)?;
                let view = c.question(&key, user, h, now).map_err(block_error)?;
                if view.version != version {
                    return Err("stale");
                }
                c.cancel_form(&key, user, h, now).map_err(answer_error)?;
                Ok(json!({"status":"cancelled"}))
            }
            Action::TableRows {
                target,
                column,
                descending,
                filter,
                offset,
                limit,
            } => {
                let key = self.resolve(c, &target)?;
                Ok(
                    json!({"rows":c.table_rows(&key,user,&column,descending,filter.as_deref(),offset,limit).map_err(block_error)?}),
                )
            }
            Action::ChartDomain { target } => {
                let key = self.resolve(c, &target)?;
                Ok(json!({"domain":c.chart_domain(&key,user).map_err(block_error)?}))
            }
            Action::DiagramPreview { target } => {
                let key = self.resolve(c, &target)?;
                Ok(json!({"svg":c.diagram_preview(&key,user).map_err(block_error)?}))
            }
        }
    }
}
