//! Windows process-owned offline browser session over inherited pipes.
//! No public endpoint, persistent owner mapping, or authentication claim.
use ai_context_engine::{
    Activity, Binding, Budget, browser_session::BrowserContext,
    native_browser_confirmation::NativeConfirmation,
};
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use ai_ipc::browser::{self, Code, Operation, Reply};
use ai_tool_broker::{
    Action, Decision, Policy, Rule, Scope,
    web_policy::browser::{
        local_view::digest,
        reviewed::workbench::{ContextSelection, Workbench},
    },
};
use std::io::{self, Read, Write};
use std::time::Instant;

pub fn run(input: impl Read, output: impl Write) -> Result<(), Box<dyn std::error::Error>> {
    run_with_confirmation(input, output, None)
}

pub fn run_with_confirmation(
    mut input: impl Read,
    mut output: impl Write,
    mut confirmation: Option<NativeConfirmation>,
) -> Result<(), Box<dyn std::error::Error>> {
    let started = Instant::now();
    let scope = Scope {
        owner: OwnerId::parse("owned-windows-lab")?,
        workspace: WorkspaceId::parse("owned-browser")?,
        project: None,
        conversation: Some(ConversationId::parse("owned-session")?),
    };
    let mut workbench = Workbench::new(scope.clone());
    let mut context = BrowserContext::new(
        scope.clone(),
        Binding {
            model: digest(b"owned-browser-no-model"),
            tokenizer: digest(b"owned-browser-no-tokenizer"),
            template_and_tools: digest(b"owned-browser-no-template"),
        },
        Budget {
            window: 4096,
            output_reserve: 512,
            margin: 128,
        },
        Vec::new(),
    )?;
    let mut attached = false;
    let mut last_sequence = 0;
    // Attach + up to 512 commands + a reserved final detach frame.
    for slot in 0..514 {
        let Some(request) = browser::read_owned_request(&mut input)? else {
            return Ok(());
        };
        let op = browser::validate_request(&request)?;
        if slot == 513 && op != Operation::Close {
            return Err(io::Error::other("owned request limit reached").into());
        }
        let mut close = false;
        let result = if !attached {
            if op != Operation::Attach || request.session != "owned-session" {
                Err(io::Error::other("invalid owned attach"))
            } else {
                attached = true;
                last_sequence = request.sequence;
                Ok((
                    0,
                    serde_json::to_vec(
                        &serde_json::json!({"type":"browser_attached","mode":"owned_offline","network_authorized":false,"approval_authorized":confirmation.is_some()}),
                    )?,
                ))
            }
        } else if op == Operation::Attach
            || request.handle != 1
            || request.sequence <= last_sequence
        {
            Err(io::Error::other("invalid owned request"))
        } else {
            last_sequence = request.sequence;
            let result = if op == Operation::DisableContext {
                workbench.cancel_context(&scope,request.revision).and_then(|()| {
                    confirmation.take();
                    Ok((workbench.revision(),serde_json::to_vec(&serde_json::json!({"schema":1,"type":"browser_session_access","remote":"denied","loopback":"denied","context":"denied","site_permissions":"denied","provider_export":false}))?))
                })
            } else if matches!(op, Operation::ReviewLines | Operation::ReviewFragment) {
                (|| {
                    let helper = confirmation
                        .as_ref()
                        .ok_or_else(|| io::Error::other("human review disabled"))?;
                    let selection = if op == Operation::ReviewLines {
                        ContextSelection::Lines {
                            start: request.start as usize,
                            count: request.count as usize,
                        }
                    } else {
                        ContextSelection::Fragment(request.tab as usize)
                    };
                    let policy = Policy::new(vec![Rule {
                        scope: scope.clone(),
                        action: Action::Read,
                        decision: Decision::Ask,
                        fingerprint: None,
                    }]);
                    let clock = || u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                    let id = context.review_and_append(
                        &mut workbench,
                        &scope,
                        request.revision,
                        selection,
                        digest(b"f11-owned-local-ask-v1"),
                        &policy,
                        Activity::Idle,
                        clock,
                        |r| helper.confirm(r),
                    )?;
                    let (revision, bytes) = crate::browser_operations::apply(
                        &mut workbench,
                        &mut context,
                        &scope,
                        Operation::ContextInventory,
                        &request,
                    )?;
                    let mut inventory: serde_json::Value = serde_json::from_slice(&bytes)?;
                    inventory["added"] = serde_json::json!(id);
                    Ok((revision, serde_json::to_vec(&inventory)?))
                })()
            } else {
                crate::browser_operations::apply(&mut workbench, &mut context, &scope, op, &request)
            };
            close = result.is_ok() && op == Operation::Close;
            result
        };
        let reply = match result {
            Ok((revision, data)) => Reply {
                version: browser::VERSION,
                sequence: request.sequence,
                code: Code::Ok as i32,
                handle: 1,
                revision,
                data,
            },
            Err(_) => Reply {
                version: browser::VERSION,
                sequence: request.sequence,
                code: Code::Unavailable as i32,
                handle: 0,
                revision: 0,
                data: Vec::new(),
            },
        };
        browser::write_owned_reply(&mut output, &reply)?;
        if close {
            return Ok(());
        }
    }
    Ok(())
}
