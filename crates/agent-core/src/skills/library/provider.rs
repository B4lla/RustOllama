//! Reviewed skill/AGENTS context bridge to a provider adapter. This does not
//! launch Codex/Claude or promote repository text to system/developer authority.
//! The trusted renderer owns role mapping and the exact provider request.
use super::{
    Library, Result,
    context::{SkillRequest, TurnContext},
    instruction_io::{Discovery, Roots},
};
use crate::skills::Error;
use ai_domain::{RunId, Support};
use ai_provider_gateway::{AccountSnapshot, Binding, Negotiated};
use ai_tool_broker::{Action, Approval, Decision, Policy, Request, Scope};
use sha2::{Digest, Sha256};

const MAX_USER_BYTES: usize = 64 * 1024;
const MAX_WIRE_BYTES: usize = 2 * 1024 * 1024;
pub struct Input<'a> {
    pub user_text: &'a str,
    /// Untrusted fragments only, with origin/hash retained for rendering.
    pub fragments: &'a [super::context::Fragment],
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    pub window: u64,
    pub output_reserve: u64,
    pub margin: u64,
}
impl Budget {
    fn input_limit(self) -> Result<u64> {
        self.window
            .checked_sub(self.output_reserve)
            .and_then(|n| n.checked_sub(self.margin))
            .filter(|n| *n > 0 && self.output_reserve > 0)
            .ok_or(Error::Invalid)
    }
}
pub struct Prepared {
    binding: Binding,
    context: TurnContext,
    request: Request,
    wire: Vec<u8>,
    input_tokens: u64,
    budget: Budget,
    renderer_binding: [u8; 32],
}
fn field(h: &mut Sha256, bytes: &[u8]) {
    h.update((bytes.len() as u64).to_le_bytes());
    h.update(bytes);
}
fn verify_scope(binding: &Binding, scope: &Scope) -> Result<()> {
    let selected = binding.selection();
    if selected.scope.owner != scope.owner
        || selected.scope.workspace != scope.workspace
        || selected.scope.project != scope.project
        || Some(&selected.scope.conversation) != scope.conversation.as_ref()
    {
        return Err(Error::Unavailable);
    }
    if binding.capabilities().context != Support::Supported {
        return Err(Error::Unavailable);
    }
    Ok(())
}
impl Prepared {
    /// renderer_binding binds the trusted template/tokenizer/adapter versions
    /// and conversation history. The render callback returns the actual full
    /// serialized prompt/request (no credentials); token_count uses that exact
    /// representation, including existing history and overhead.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        binding: Binding,
        library: &Library,
        scope: &Scope,
        discovery: &Discovery,
        roots: &Roots<'_>,
        requests: &[SkillRequest<'_>],
        user_text: &str,
        run: &RunId,
        attempt: u64,
        budget: Budget,
        context_bytes: usize,
        renderer_binding: [u8; 32],
        render: impl FnOnce(Input<'_>) -> Result<Vec<u8>>,
        token_count: impl FnOnce(&[u8]) -> Result<u64>,
    ) -> Result<Self> {
        verify_scope(&binding, scope)?;
        if attempt == 0
            || renderer_binding == [0; 32]
            || user_text.len() > MAX_USER_BYTES
            || user_text.trim().is_empty()
            || user_text.contains('\0')
        {
            return Err(Error::Invalid);
        }
        discovery.revalidate(scope, roots)?;
        let candidates = discovery.candidates();
        let context = super::context::assemble(
            library,
            scope,
            &discovery.plan,
            &candidates,
            requests,
            context_bytes,
        )?;
        let wire = render(Input {
            user_text,
            fragments: context.fragments(),
        })?;
        if wire.is_empty() || wire.len() > MAX_WIRE_BYTES {
            return Err(Error::Limit);
        }
        let input_tokens = token_count(&wire)?;
        if input_tokens == 0 || input_tokens > budget.input_limit()? {
            return Err(Error::Limit);
        }
        let selected = binding.selection();
        let mut h = Sha256::new();
        field(&mut h, b"rust-ai-skill-provider-context-v1");
        field(&mut h, selected.account.provider.as_str().as_bytes());
        field(&mut h, selected.account.account.as_str().as_bytes());
        field(&mut h, selected.model.as_str().as_bytes());
        field(&mut h, binding.revision().as_str().as_bytes());
        field(
            &mut h,
            &[match selected.mode {
                ai_provider_gateway::Mode::Inference => 0,
                ai_provider_gateway::Mode::NativeAgent => 1,
            }],
        );
        field(
            &mut h,
            selected
                .effort
                .as_ref()
                .map(|e| e.as_str())
                .unwrap_or("")
                .as_bytes(),
        );
        field(&mut h, run.as_str().as_bytes());
        field(&mut h, &attempt.to_le_bytes());
        field(&mut h, &renderer_binding);
        field(&mut h, &context.library_revision().to_le_bytes());
        field(&mut h, &context.instruction_plan().plan_sha256);
        for f in context.fragments() {
            field(&mut h, &f.sha256);
        }
        field(&mut h, &budget.window.to_le_bytes());
        field(&mut h, &budget.output_reserve.to_le_bytes());
        field(&mut h, &budget.margin.to_le_bytes());
        field(&mut h, &input_tokens.to_le_bytes());
        field(&mut h, &wire);
        // Explicit approval even for local providers: no inference from billing
        // or model name about whether a particular adapter exports data.
        let request = Request {
            scope: scope.clone(),
            action: Action::Network,
            fingerprint: h.finalize().into(),
        };
        Ok(Self {
            binding,
            context,
            request,
            wire,
            input_tokens,
            budget,
            renderer_binding,
        })
    }
    pub fn request(&self) -> &Request {
        &self.request
    }
    pub fn context(&self) -> &TurnContext {
        &self.context
    }
    pub fn input_tokens(&self) -> u64 {
        self.input_tokens
    }
    pub fn output_reserve(&self) -> u64 {
        self.budget.output_reserve
    }
    /// Recheck live sources, skill assignments, provider identity and one-shot
    /// approval immediately before handing the identical counted bytes to the
    /// trusted transport. The host owns ongoing revocation/cancellation and
    /// must keep the reviewed inputs stable during the handoff.
    #[allow(clippy::too_many_arguments)]
    pub fn dispatch<T>(
        self,
        library: &Library,
        discovery: &Discovery,
        roots: &Roots<'_>,
        requests: &[SkillRequest<'_>],
        profile: &AccountSnapshot,
        negotiated: &Negotiated,
        current_renderer: [u8; 32],
        policy: &Policy,
        approval: Approval,
        now_ms: u64,
        send: impl FnOnce(&Binding, &[u8], u64) -> Result<T>,
    ) -> Result<T> {
        if current_renderer != self.renderer_binding {
            return Err(Error::Stale);
        }
        self.binding
            .revalidate(profile, negotiated, now_ms)
            .map_err(|_| Error::Unavailable)?;
        verify_scope(&self.binding, &self.request.scope)?;
        discovery.revalidate(&self.request.scope, roots)?;
        if discovery.plan != *self.context.instruction_plan() {
            return Err(Error::Stale);
        }
        self.context
            .revalidate(library, &discovery.candidates(), requests)?;
        if policy.decide(&self.request) != Decision::Ask {
            return Err(Error::Unavailable);
        }
        let auth = policy
            .authorize(&self.request, Some(approval), now_ms)
            .map_err(|_| Error::Unavailable)?;
        if !auth.matches(&self.request, now_ms) {
            return Err(Error::Unavailable);
        }
        send(&self.binding, &self.wire, self.budget.output_reserve)
    }
}
