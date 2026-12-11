//! F06/F07 boundary: bounded local prompt assembly, tool exposure and
//! exact-count receipts. No tokenizer implementation or provider transport.
//! JSON is a data envelope, not an injection-proof instruction boundary.
use crate::driver::{Mode, ModelPin, ModelRequest, PreparedPrompt};
use crate::session::{Feedback, ToolFeedback};
use crate::tools::{MAX_WIRE_BYTES, ToolKind, digest};
use crate::{Harness, Revision};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

const MAX_HISTORY: usize = 32;
const MAX_INPUT_BYTES: usize = 4 * MAX_WIRE_BYTES;
const MAX_FEEDBACK_INLINE: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptError {
    InvalidInput,
    DisabledTool,
    MissingProfile,
    Encoding,
    CountUnavailable,
    CountMismatch,
    ContextBudget,
    RunBudget,
    Size,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryRole {
    User,
    Assistant,
    RetrievedData,
}

/// Historical material is untrusted data, never a system instruction.
/// Required items may not be omitted. Optional items are removed oldest first.
pub struct HistoryItem {
    pub id: String,
    pub role: HistoryRole,
    pub text: String,
    pub required: bool,
}
pub struct ContextInput {
    pub instruction: String,
    pub task: String,
    pub history: Vec<HistoryItem>,
    pub selected_tools: BTreeSet<ToolKind>,
    pub context_window: u64,
    pub margin: u64,
    pub max_output: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenReceipt {
    pub model: ModelPin,
    /// Hash of the exact serialized request document supplied to count.
    pub prompt_hash: [u8; 32],
    pub tokens: u64,
}

/// A trusted, pinned runtime adapter must count the actual effective prompt,
/// including its template, message wrappers and any tool schema overhead.
/// No approximation or automatic fallback is allowed.
pub trait Tokenizer {
    fn count(&mut self, model: &ModelPin, prompt: &str) -> Option<TokenReceipt>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedbackDelivery {
    None,
    Inline,
    ReferenceOnly,
}

pub struct ContextRequest {
    pub request: ModelRequest,
    pub catalog: ToolCatalog,
    pub omitted: Vec<String>,
    pub feedback_delivery: FeedbackDelivery,
}

#[derive(Debug, Clone)]
pub struct ToolCatalog {
    entries: Vec<(ToolKind, Value)>,
    hash: [u8; 32],
}
impl ToolCatalog {
    pub fn kinds(&self) -> BTreeSet<ToolKind> {
        self.entries.iter().map(|(kind, _)| *kind).collect()
    }
    pub fn hash(&self) -> [u8; 32] {
        self.hash
    }
    /// Exact schemas offered for this turn. Runtime validation remains
    /// authoritative for constraints not expressible by this schema subset.
    pub fn schemas(&self) -> impl Iterator<Item = &Value> {
        self.entries.iter().map(|(_, schema)| schema)
    }
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
}
fn path_schema() -> Value {
    json!({"type":"string","minLength":1,"maxLength":1024,"description":"Portable relative path; host validates actual containment."})
}
fn content_schema() -> Value {
    json!({"type":"string","maxLength":32768,"description":"UTF-8 content; maximum 32768 bytes, no NUL."})
}
fn schema(kind: ToolKind, profiles: Vec<&str>) -> Value {
    let (description, args) = match kind {
        ToolKind::Read => (
            "Read a bounded line range.",
            object(
                json!({"path":path_schema(),"start_line":{"type":"integer","minimum":1,"maximum":4294967295u64},
                "lines":{"type":"integer","minimum":1,"maximum":4096}}),
                &["path", "start_line", "lines"],
            ),
        ),
        ToolKind::Search => (
            "Search a file for literal text.",
            object(
                json!({"path":path_schema(),"needle":{"type":"string","minLength":1,"maxLength":1024}}),
                &["path", "needle"],
            ),
        ),
        ToolKind::Replace => (
            "Replace existing file only if its current content hash matches.",
            object(
                json!({"path":path_schema(),"expected_sha256":{"type":"string","pattern":"^[a-f0-9]{64}$"},
                "content":content_schema()}),
                &["path", "expected_sha256", "content"],
            ),
        ),
        ToolKind::Create => (
            "Create a previously absent file without overwriting.",
            object(
                json!({"path":path_schema(),"content":content_schema()}),
                &["path", "content"],
            ),
        ),
        ToolKind::Test => (
            "Run a host-defined test profile.",
            object(
                json!({"profile":{"type":"string","enum":profiles}}),
                &["profile"],
            ),
        ),
        ToolKind::Command => (
            "Run a host-defined command profile, subject to authorization.",
            object(
                json!({"profile":{"type":"string","enum":profiles}}),
                &["profile"],
            ),
        ),
        ToolKind::GitInspect => (
            "Inspect Git using a host-defined read-only profile.",
            object(
                json!({"profile":{"type":"string","enum":profiles}}),
                &["profile"],
            ),
        ),
        ToolKind::GitMutation => (
            "Request a host-defined Git mutation profile; separate permission required.",
            object(
                json!({"profile":{"type":"string","enum":profiles}}),
                &["profile"],
            ),
        ),
    };
    json!({"name":kind.name(),"description":description,
        "proposal":object(json!({"tool":{"const":kind.name()},"arguments":args}), &["tool","arguments"])})
}
fn catalog(
    h: &Harness,
    model: &ModelPin,
    opened: &BTreeSet<ToolKind>,
    selected: &BTreeSet<ToolKind>,
) -> Result<ToolCatalog, PromptError> {
    if !selected.is_subset(opened)
        || !selected.is_subset(&h.enabled)
        || (model.mode == Mode::ChatOnly && !selected.is_empty())
    {
        return Err(PromptError::DisabledTool);
    }
    let mut entries = Vec::new();
    for &kind in selected {
        let profiles: Vec<&str> = match kind {
            ToolKind::Test => h.test_profiles.iter().map(String::as_str).collect(),
            ToolKind::Command | ToolKind::GitInspect | ToolKind::GitMutation => h
                .profiles
                .as_ref()
                .map(|c| {
                    c.iter()
                        .filter(|p| p.kind == kind)
                        .map(|p| p.name.as_str())
                        .collect()
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        if matches!(
            kind,
            ToolKind::Test | ToolKind::Command | ToolKind::GitInspect | ToolKind::GitMutation
        ) && profiles.is_empty()
        {
            return Err(PromptError::MissingProfile);
        }
        entries.push((kind, schema(kind, profiles)));
    }
    let schemas: Vec<_> = entries.iter().map(|(_, v)| v).collect();
    let encoded = serde_json::to_vec(&schemas).map_err(|_| PromptError::Encoding)?;
    Ok(ToolCatalog {
        entries,
        hash: digest(&encoded),
    })
}

#[derive(Serialize)]
struct HistoryView<'a> {
    id: &'a str,
    role: HistoryRole,
    text: &'a str,
}
#[derive(Serialize)]
struct FeedbackView<'a> {
    evidence: &'a str,
    call_id: u32,
    request: [u8; 32],
    revision: Revision,
    kind: &'static str,
    status: &'static str,
    delivery: FeedbackDelivery,
    payload_sha256: Option<[u8; 32]>,
    payload_bytes: Option<usize>,
    text: Option<&'a str>,
}
fn feedback_view(feedback: Option<&ToolFeedback>, inline: bool) -> Option<FeedbackView<'_>> {
    let f = feedback?;
    let (status, payload) = match &f.output {
        Feedback::Read(bytes)
        | Feedback::Search(bytes)
        | Feedback::CommandCompleted(bytes)
        | Feedback::GitInspected(bytes)
        | Feedback::GitMutated(bytes)
        | Feedback::TestPassed(bytes) => ("success", Some(bytes.as_slice())),
        Feedback::Replaced | Feedback::Created => ("success", None),
        Feedback::ReplanRead(_) => ("transient_no_effect", None),
    };
    let text = payload
        .filter(|p| inline && p.len() <= MAX_FEEDBACK_INLINE)
        .and_then(|p| std::str::from_utf8(p).ok())
        .filter(|s| !s.contains('\0'));
    let delivery = if text.is_some() {
        FeedbackDelivery::Inline
    } else {
        FeedbackDelivery::ReferenceOnly
    };
    Some(FeedbackView {
        evidence: f.evidence.as_str(),
        call_id: f.binding.call_id,
        request: f.binding.request_fingerprint,
        revision: f.revision,
        kind: f.binding.kind.name(),
        status,
        delivery,
        payload_sha256: payload.map(digest),
        payload_bytes: payload.map(<[u8]>::len),
        text,
    })
}

#[derive(Serialize)]
struct Document<'a> {
    version: u32,
    instruction: &'a str,
    task: &'a str,
    revision: Revision,
    history_untrusted: Vec<HistoryView<'a>>,
    omitted_history: &'a [String],
    tool_catalog_sha256: [u8; 32],
    tools: Vec<&'a Value>,
    tool_feedback_untrusted: Option<FeedbackView<'a>>,
}
pub(crate) struct Assembled {
    pub prompt: PreparedPrompt,
    pub catalog: ToolCatalog,
    pub omitted: Vec<String>,
    pub feedback_delivery: FeedbackDelivery,
}

fn valid_text(text: &str) -> bool {
    !text.trim().is_empty() && !text.contains('\0')
}
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

pub(crate) fn assemble(
    h: &Harness,
    model: &ModelPin,
    opened: &BTreeSet<ToolKind>,
    feedback: Option<&ToolFeedback>,
    remaining: u64,
    input: ContextInput,
    tokenizer: &mut impl Tokenizer,
) -> Result<Assembled, PromptError> {
    if !valid_text(&input.instruction)
        || !valid_text(&input.task)
        || input.history.len() > MAX_HISTORY
        || input.max_output == 0
        || input.context_window == 0
        || input.context_window > 1_000_000_000
    {
        return Err(PromptError::InvalidInput);
    }
    let mut bytes = input
        .instruction
        .len()
        .checked_add(input.task.len())
        .ok_or(PromptError::Size)?;
    let mut ids = BTreeSet::new();
    for item in &input.history {
        if !valid_id(&item.id) || !ids.insert(item.id.as_str()) || !valid_text(&item.text) {
            return Err(PromptError::InvalidInput);
        }
        bytes = bytes
            .checked_add(item.text.len())
            .ok_or(PromptError::Size)?;
    }
    if bytes > MAX_INPUT_BYTES {
        return Err(PromptError::Size);
    }
    let context_limit = input
        .context_window
        .checked_sub(input.margin)
        .and_then(|n| n.checked_sub(input.max_output))
        .filter(|n| *n > 0)
        .ok_or(PromptError::ContextBudget)?;
    let run_limit = remaining
        .checked_sub(input.max_output)
        .filter(|n| *n > 0)
        .ok_or(PromptError::RunBudget)?;
    let limit = context_limit.min(run_limit);
    let catalog = catalog(h, model, opened, &input.selected_tools)?;
    let mut selected = vec![true; input.history.len()];
    let mut omitted = Vec::new();
    let mut inline = true;
    loop {
        let view = feedback_view(feedback, inline);
        let delivery = view.as_ref().map_or(FeedbackDelivery::None, |v| v.delivery);
        let doc = Document {
            version: 1,
            instruction: &input.instruction,
            task: &input.task,
            revision: h.revision,
            history_untrusted: input
                .history
                .iter()
                .zip(&selected)
                .filter(|(_, keep)| **keep)
                .map(|(item, _)| HistoryView {
                    id: &item.id,
                    role: item.role,
                    text: &item.text,
                })
                .collect(),
            omitted_history: &omitted,
            tool_catalog_sha256: catalog.hash(),
            tools: catalog.schemas().collect(),
            tool_feedback_untrusted: view,
        };
        let text = serde_json::to_string(&doc).map_err(|_| PromptError::Encoding)?;
        let mut failure = PromptError::Size;
        if text.len() <= MAX_WIRE_BYTES {
            let hash = digest(text.as_bytes());
            let receipt = tokenizer
                .count(model, &text)
                .ok_or(PromptError::CountUnavailable)?;
            if &receipt.model != model || receipt.prompt_hash != hash || receipt.tokens == 0 {
                return Err(PromptError::CountMismatch);
            }
            if receipt.tokens <= limit {
                return Ok(Assembled {
                    prompt: PreparedPrompt {
                        model: model.clone(),
                        revision: h.revision,
                        feedback: feedback.map(|f| f.evidence.clone()),
                        text,
                        prompt_tokens: receipt.tokens,
                        max_output: input.max_output,
                    },
                    catalog,
                    omitted,
                    feedback_delivery: delivery,
                });
            }
            failure = if context_limit <= run_limit {
                PromptError::ContextBudget
            } else {
                PromptError::RunBudget
            };
        }
        // At most MAX_HISTORY + 2 attempts. Never remove the task, system
        // instruction, required history or metadata of the last tool result.
        if let Some(i) = input
            .history
            .iter()
            .enumerate()
            .position(|(i, item)| selected[i] && !item.required)
        {
            selected[i] = false;
            omitted.push(input.history[i].id.clone());
        } else if delivery == FeedbackDelivery::Inline && inline {
            inline = false;
        } else {
            return Err(failure);
        }
    }
}
