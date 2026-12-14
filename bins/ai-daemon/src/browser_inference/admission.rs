//! F11 → F07 → F06 → F02 resident local inference, opt-in host adapter.
//! No public provider request is constructed or returned to the caller.
//! Host still owns the authenticated conversation lease, actual tokenizer,
//! resident pool, endpoint authentication and physical process supervisor.
use ai_agent_core::driver::{Driver, Mode, ModelPin, Phase};
use ai_agent_core::journal::JournalSink;
use ai_agent_core::prompt::{ContextInput, HistoryItem, HistoryRole, Tokenizer};
use ai_agent_core::resident::{Error, ResidentTurn, configuration, isolation_scope};
use ai_agent_core::tools::{MAX_WIRE_BYTES, digest};
use ai_context_engine::browser_session::BrowserContext;
use ai_context_engine::{Activity, Binding};
use ai_runtime::resident::{Pool, Request};
use std::collections::BTreeSet;

type Result<T> = std::result::Result<T, Error>;

const MAX_BROWSER_HISTORY: usize = 16;
const MAX_BROWSER_TEXT_BYTES: usize = 32 * 1024;

/// Stable F07 binding for chat-only local inference. Include the runtime,
/// exact template, chat-only tool catalog and protocol version, not names.
pub fn browser_binding(pin: &ModelPin) -> Result<Binding> {
    if pin.mode != Mode::ChatOnly
        || [pin.runtime, pin.model, pin.tokenizer, pin.template].contains(&[0; 32])
    {
        return Err(Error::Invalid);
    }
    let mut template = b"f11-resident-chat-only-v1\0".to_vec();
    template.extend_from_slice(&pin.runtime);
    template.extend_from_slice(&pin.template);
    Ok(Binding {
        model: pin.model,
        tokenizer: pin.tokenizer,
        template_and_tools: digest(&template),
    })
}

/// Host-selected, previously reviewed IDs. The revision is the F07
/// fingerprint, not a model-generated selector or a browser tab index.
pub struct BrowserSelection<'a> {
    pub context: &'a BrowserContext,
    pub snapshot: [u8; 32],
    pub ids: &'a [String],
}

fn append_browser_history(
    input: &mut ContextInput,
    selection: BrowserSelection<'_>,
    scope: &ai_tool_broker::Scope,
    binding: Binding,
) -> Result<()> {
    if selection.context.scope() != scope
        || selection.ids.is_empty()
        || selection.ids.len() > MAX_BROWSER_HISTORY
        || input.history.len().saturating_add(selection.ids.len()) > 32
        || !input.selected_tools.is_empty()
    {
        return Err(Error::Invalid);
    }
    let material = selection
        .context
        .local_model_inputs(
            scope,
            selection.snapshot,
            binding,
            selection.ids,
            Activity::Idle,
        )
        .map_err(|_| Error::Stale)?;
    let mut existing: BTreeSet<String> = input.history.iter().map(|item| item.id.clone()).collect();
    let mut bytes = 0usize;
    let mut additions = Vec::with_capacity(material.len());
    for item in material {
        if !existing.insert(item.id.clone()) || digest(item.bytes) != item.sha256 {
            return Err(Error::Invalid);
        }
        let text = std::str::from_utf8(item.bytes).map_err(|_| Error::Invalid)?;
        bytes = bytes.checked_add(text.len()).ok_or(Error::Invalid)?;
        if bytes > MAX_BROWSER_TEXT_BYTES || text.contains('\0') || text.is_empty() {
            return Err(Error::Invalid);
        }
        // Keep the entire approved JSON envelope, not a rewritten excerpt.
        // Required items cannot be silently removed by prompt assembly.
        additions.push(HistoryItem {
            id: item.id,
            role: HistoryRole::RetrievedData,
            text: text.to_owned(),
            required: true,
        });
    }
    input.history.extend(additions);
    Ok(())
}

/// Assemble and reserve a real F06 turn using the pinned tokenizer, then
/// admit it to the existing isolated F02 resident pool. Never returns
/// raw ModelRequest to an external provider adapter. The caller must
/// hold the conversation lease until this operation completes and
/// supervise send/cancel/finish using the existing ResidentTurn methods.
#[allow(clippy::too_many_arguments)]
pub fn enqueue_browser<S: JournalSink>(
    driver: &mut Driver<S>,
    pool: &mut Pool,
    now: u64,
    origin_ms: u64,
    mut input: ContextInput,
    tokenizer: &mut impl Tokenizer,
    selection: BrowserSelection<'_>,
    effective: [u8; 32],
    admission: Request,
) -> Result<ResidentTurn> {
    let elapsed = now.checked_sub(origin_ms).ok_or(Error::Invalid)?;
    if driver.phase() != Phase::PrepareModel || effective == [0; 32] {
        return Err(Error::State);
    }
    let pin = driver.model_pin();
    let binding = browser_binding(pin)?;
    let scope = &driver.harness().scope;
    if admission.key.model != pin.model
        || admission.key.runtime != pin.runtime
        || admission.key.configuration != configuration(pin, effective)
        || admission.key.isolation_scope != isolation_scope(scope)
        || input.max_output > 8192
    {
        return Err(Error::Invalid);
    }
    append_browser_history(&mut input, selection, scope, binding)?;
    // Raw byte limits are only admission limits. begin_context still
    // counts the exact final serialized prompt using the trusted tokenizer.
    if input.instruction.len().saturating_add(input.task.len()) > MAX_WIRE_BYTES {
        return Err(Error::Invalid);
    }
    let context = driver.begin_context(elapsed, input, tokenizer)?;
    ResidentTurn::enqueue(
        driver,
        pool,
        now,
        origin_ms,
        context.request,
        effective,
        admission,
    )
}
