//! Per-turn context assembly. All fragments remain untrusted data and are
//! never concatenated into a system/developer message or granted tool access.
use super::{Library, Result, Selection};
use crate::skills::{Activation, Error, instructions};
use ai_tool_broker::Scope;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

const MAX_FRAGMENTS: usize = 128;
pub const MAX_CONTEXT_BYTES: usize = 256 * 1024;
pub struct SkillRequest<'a> {
    pub selection: &'a Selection,
    pub activation: Activation,
    pub resources: &'a [&'a str],
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    Instruction(instructions::InstructionRef),
    Skill(String),
    Resource { skill: String, path: String },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fragment {
    pub origin: Origin,
    pub text: String,
    pub sha256: [u8; 32],
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnContext {
    scope: Scope,
    library_revision: u64,
    instruction_plan: instructions::InstructionPlan,
    fragments: Vec<Fragment>,
    total_bytes: usize,
    budget: usize,
}
impl TurnContext {
    pub fn fragments(&self) -> &[Fragment] {
        &self.fragments
    }
    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }
    pub fn library_revision(&self) -> u64 {
        self.library_revision
    }
    pub fn instruction_plan(&self) -> &instructions::InstructionPlan {
        &self.instruction_plan
    }
    /// Rebuild against the live library and current host-approved source set.
    /// Caller must keep this state stable until the provider consumes it.
    pub fn revalidate(
        &self,
        library: &Library,
        candidates: &[instructions::Candidate<'_>],
        requests: &[SkillRequest<'_>],
    ) -> Result<()> {
        let fresh = assemble(
            library,
            &self.scope,
            &self.instruction_plan,
            candidates,
            requests,
            self.budget,
        )?;
        if fresh != *self {
            return Err(Error::Stale);
        }
        Ok(())
    }
}
fn add(context: &mut TurnContext, origin: Origin, text: &str) -> Result<()> {
    if text.trim().is_empty() {
        return Err(Error::Invalid);
    }
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
    {
        return Err(Error::Invalid);
    }
    let bytes = context
        .total_bytes
        .checked_add(text.len())
        .ok_or(Error::Limit)?;
    if bytes > context.budget || context.fragments.len() >= MAX_FRAGMENTS {
        return Err(Error::Limit);
    }
    context.fragments.push(Fragment {
        origin,
        text: text.to_owned(),
        sha256: Sha256::digest(text.as_bytes()).into(),
    });
    context.total_bytes = bytes;
    Ok(())
}
/// Order: AGENTS broad-to-specific, then explicit skill requests and their
/// explicit text resources. No suggestions, script execution or binary prompt
/// insertion. Byte budget does not substitute for provider token accounting.
pub fn assemble(
    library: &Library,
    scope: &Scope,
    plan: &instructions::InstructionPlan,
    candidates: &[instructions::Candidate<'_>],
    requests: &[SkillRequest<'_>],
    budget: usize,
) -> Result<TurnContext> {
    library.check_scope(scope)?;
    if budget == 0 || budget > MAX_CONTEXT_BYTES || requests.len() > MAX_FRAGMENTS {
        return Err(Error::Limit);
    }
    let bodies = instructions::materialize(plan, scope, &plan.target, candidates)?;
    let mut result = TurnContext {
        scope: scope.clone(),
        library_revision: library.revision(),
        instruction_plan: plan.clone(),
        fragments: Vec::new(),
        total_bytes: 0,
        budget,
    };
    for (reference, body) in plan.ordered.iter().zip(bodies) {
        add(&mut result, Origin::Instruction(reference.clone()), body)?;
    }
    let mut names = BTreeSet::new();
    for request in requests {
        let name = request.selection.name();
        if !names.insert(name) {
            return Err(Error::Collision);
        }
        if request.resources.len() > MAX_FRAGMENTS {
            return Err(Error::Limit);
        }
        let body = library.materialize(scope, request.selection, request.activation)?;
        add(&mut result, Origin::Skill(name.into()), body)?;
        let mut paths = BTreeSet::new();
        for path in request.resources {
            if !paths.insert(*path) {
                return Err(Error::Collision);
            }
            let raw =
                library.context_resource(scope, request.selection, request.activation, path)?;
            let text = std::str::from_utf8(raw).map_err(|_| Error::Invalid)?;
            add(
                &mut result,
                Origin::Resource {
                    skill: name.into(),
                    path: (*path).into(),
                },
                text,
            )?;
        }
    }
    Ok(result)
}
