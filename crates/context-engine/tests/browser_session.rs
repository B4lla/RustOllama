#![cfg(feature = "browser-context-lab")]
use ai_context_engine::browser_session::BrowserContext;
use ai_context_engine::{Activity, Binding, Budget, Confidentiality};
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use ai_tool_broker::web_policy::browser::{
    local_view::{RenderKind, digest},
    reviewed::workbench::{ContextSelection, Workbench},
};
use ai_tool_broker::{Action, Decision, Policy, Rule, Scope};
use std::{cell::Cell, fmt::Write as _, io};

#[test]
fn human_review_expiry_and_local_model_binding() -> Result<(), Box<dyn std::error::Error>> {
    let err = |e| io::Error::other(format!("{e:?}"));
    let scope = Scope {
        owner: OwnerId::parse("owner").map_err(err)?,
        workspace: WorkspaceId::parse("ws").map_err(err)?,
        project: None,
        conversation: Some(ConversationId::parse("chat").map_err(err)?),
    };
    let binding = Binding {
        model: [1; 32],
        tokenizer: [2; 32],
        template_and_tools: [3; 32],
    };
    let mut context = BrowserContext::new(
        scope.clone(),
        binding,
        Budget {
            window: 4096,
            output_reserve: 512,
            margin: 128,
        },
        Vec::new(),
    )?;
    let mut browser = Workbench::new(scope.clone());
    let bytes = b"reviewed text";
    let mut hash = String::with_capacity(64);
    for byte in digest(bytes) {
        write!(hash, "{byte:02x}")?;
    }
    let rev = browser.import_local(&scope, 0, "source.txt", RenderKind::Text, bytes, &hash)?;
    let policy = Policy::new(vec![Rule {
        scope: scope.clone(),
        action: Action::Read,
        decision: Decision::Ask,
        fingerprint: None,
    }]);
    let sel = ContextSelection::Lines { start: 1, count: 1 };
    let clock = Cell::new(1u64);
    let initial = context.snapshot();
    assert!(
        context
            .review_and_append(
                &mut browser,
                &scope,
                rev,
                sel,
                [9; 32],
                &policy,
                Activity::Idle,
                || clock.get(),
                |_| {
                    clock.set(60_001);
                    Ok(true)
                }
            )
            .is_err()
    );
    assert_eq!(context.snapshot(), initial);
    assert!(
        context
            .review_and_append(
                &mut browser,
                &scope,
                rev,
                sel,
                [9; 32],
                &policy,
                Activity::Idle,
                || clock.get(),
                |_| Ok(false)
            )
            .is_err()
    );
    let id = context.review_and_append(
        &mut browser,
        &scope,
        rev,
        sel,
        [9; 32],
        &policy,
        Activity::Idle,
        || clock.get(),
        |review| {
            assert_eq!(digest(review.payload), review.payload_sha256);
            let value: serde_json::Value = serde_json::from_slice(review.payload)?;
            assert_eq!(value["source"]["text"], "reviewed text");
            Ok(true)
        },
    )?;
    let snapshot = context.snapshot();
    assert_eq!(
        context.items(&scope, snapshot)?[0].confidentiality,
        Confidentiality::LocalOnly
    );
    let input =
        context.local_model_inputs(&scope, snapshot, binding, &[id.clone()], Activity::Idle)?;
    assert_eq!(input[0].sha256, digest(input[0].bytes));
    assert!(
        context
            .local_model_inputs(&scope, initial, binding, &[id.clone()], Activity::Idle)
            .is_err()
    );
    assert!(
        context
            .local_model_inputs(
                &scope,
                snapshot,
                Binding {
                    model: [4; 32],
                    ..binding
                },
                &[id.clone()],
                Activity::Idle
            )
            .is_err()
    );
    assert!(
        context
            .local_model_inputs(
                &scope,
                snapshot,
                binding,
                &[id.clone(), id.clone()],
                Activity::Idle
            )
            .is_err()
    );
    let second = context.review_and_append(
        &mut browser,
        &scope,
        rev,
        sel,
        [9; 32],
        &policy,
        Activity::Idle,
        || clock.get(),
        |_| Ok(true),
    )?;
    let both = context.snapshot();
    assert!(
        context
            .remove(
                &mut browser,
                &scope,
                rev,
                snapshot,
                &[id.clone()],
                Activity::Idle
            )
            .is_err()
    );
    assert!(
        context
            .remove(
                &mut browser,
                &scope,
                rev,
                both,
                &[id.clone(), id.clone()],
                Activity::Idle
            )
            .is_err()
    );
    assert!(
        context
            .remove(
                &mut browser,
                &scope,
                rev,
                both,
                &[id.clone(), "missing".into()],
                Activity::Idle
            )
            .is_err()
    );
    assert!(
        context
            .clear(&mut browser, &scope, rev, both, Activity::Model)
            .is_err()
    );
    assert_eq!(context.snapshot(), both);
    assert_eq!(
        context.remove(
            &mut browser,
            &scope,
            rev,
            both,
            &[id.clone()],
            Activity::Idle
        )?,
        1
    );
    let remaining = context.snapshot();
    assert_ne!(both, remaining);
    assert!(
        context
            .local_model_inputs(&scope, remaining, binding, &[id], Activity::Idle)
            .is_err()
    );
    assert_eq!(context.items(&scope, remaining)?[0].id, second);
    assert_eq!(
        context.clear(&mut browser, &scope, rev, remaining, Activity::Idle)?,
        1
    );
    let empty = context.snapshot();
    assert!(context.items(&scope, empty)?.is_empty());
    assert_eq!(
        context.clear(&mut browser, &scope, rev, empty, Activity::Idle)?,
        0
    );
    assert_eq!(context.snapshot(), empty);
    Ok(())
}
