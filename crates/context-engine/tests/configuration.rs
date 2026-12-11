#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_context_engine::{
    self as c,
    selection::{
        self as s,
        compaction::{Settings, Threshold, Trigger},
        configuration::{Book, Mode, Request, Route, Rule},
    },
};
use ai_domain::{ConversationId, OwnerId, ProjectId, Support, WorkspaceId};
fn scope() -> c::Scope {
    c::Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: Some(ProjectId::parse("project").unwrap()),
        conversation: ConversationId::parse("chat").unwrap(),
    }
}
fn rule(provider: &str, mode: Mode) -> Rule {
    Rule {
        provider: provider.into(),
        model: None,
        account: None,
        project: None,
        conversation: None,
        mode: Some(mode),
        cooldown_turns: None,
        minimum_reduction_percent: None,
    }
}
fn budget() -> c::Budget {
    c::Budget {
        window: 1000,
        output_reserve: 100,
        margin: 100,
    }
}
fn limits() -> Settings {
    Settings::local_candidate(2, 8, 4096, 1024)
}
fn request(scope: &c::Scope) -> Request<'_> {
    Request {
        scope,
        provider: "local",
        model: [1; 32],
        account: None,
        native_support: Support::Unknown,
    }
}
#[test]
fn scoped_precedence_and_effective_limit() {
    let scope = scope();
    let mut model = rule("local", Mode::Absolute(500));
    model.model = Some([1; 32]);
    let mut project = rule("local", Mode::Percent(85));
    project.project = Some("project".into());
    project.cooldown_turns = Some(4);
    let mut chat = rule("local", Mode::Manual);
    chat.conversation = Some("chat".into());
    let book = Book::new(
        &scope,
        1,
        vec![chat, model, project, rule("local", Mode::Percent(50))],
    )
    .unwrap();
    let resolved = book.resolve(request(&scope), budget(), limits()).unwrap();
    let Route::Local(settings) = resolved.route() else {
        panic!("local")
    };
    assert_eq!(settings.threshold, Threshold::Manual);
    assert_eq!(settings.cooldown_turns, 4);
    let mut other = scope.clone();
    other.conversation = ConversationId::parse("other").unwrap();
    let Route::Local(settings) = book
        .resolve(request(&other), budget(), limits())
        .unwrap()
        .route()
    else {
        panic!("local")
    };
    assert_eq!(settings.threshold, Threshold::Percent(85));
    let invalid = Book::new(&scope, 1, vec![rule("local", Mode::Absolute(801))]).unwrap();
    assert!(matches!(
        invalid.resolve(request(&scope), budget(), limits()),
        Err(c::Error::Invalid)
    ));
}
#[test]
fn native_capability_does_not_fall_back_locally() {
    let scope = scope();
    let book = Book::new(&scope, 1, vec![]).unwrap();
    let mut r = request(&scope);
    r.provider = "codex";
    r.account = Some("account");
    assert!(matches!(
        book.resolve(r, budget(), limits()).unwrap().route(),
        Route::Unavailable(Support::Unknown)
    ));
    let mut r = request(&scope);
    r.provider = "codex";
    r.account = Some("account");
    r.native_support = Support::Supported;
    assert!(matches!(
        book.resolve(r, budget(), limits()).unwrap().route(),
        Route::ProviderNative {
            mode: Mode::Native,
            ..
        }
    ));
}
#[test]
fn codec_scope_and_ambiguity_fail_closed() {
    let scope = scope();
    let mut a = rule("local", Mode::Manual);
    a.project = Some("project".into());
    let mut b = a.clone();
    b.model = Some([1; 32]);
    let book = Book::new(&scope, 3, vec![a, b]).unwrap();
    assert!(matches!(
        book.resolve(request(&scope), budget(), limits()),
        Err(c::Error::Duplicate)
    ));
    assert_eq!(
        Book::decode(&scope, book.head(), book.as_bytes())
            .unwrap()
            .head(),
        book.head()
    );
    let mut other = scope.clone();
    other.owner = OwnerId::parse("other").unwrap();
    assert!(matches!(
        Book::decode(&other, book.head(), book.as_bytes()),
        Err(c::Error::Protected)
    ));
    let mut wrong = book.head();
    wrong.digest = [9; 32];
    assert!(matches!(
        Book::decode(&scope, wrong, book.as_bytes()),
        Err(c::Error::Stale)
    ));
}
#[test]
fn resolved_policy_cannot_plan_after_revision_change() {
    let scope = scope();
    let book = Book::new(&scope, 1, vec![rule("local", Mode::Disabled)]).unwrap();
    let resolved = book.resolve(request(&scope), budget(), limits()).unwrap();
    let ledger = c::Ledger::new(
        scope.clone(),
        c::Binding {
            model: [1; 32],
            tokenizer: [2; 32],
            template_and_tools: [3; 32],
        },
        budget(),
        vec![],
    )
    .unwrap();
    let mut session = s::Session::new(ledger, [4; 32], book.head().digest, 1, vec![]).unwrap();
    assert!(
        session
            .plan_configured_compaction(&resolved, Trigger::Manual, c::Activity::Idle)
            .unwrap()
            .is_none()
    );
    session
        .update_revision([4; 32], [5; 32], 2, c::Activity::Idle)
        .unwrap();
    assert!(matches!(
        session.plan_configured_compaction(&resolved, Trigger::Manual, c::Activity::Idle),
        Err(c::Error::Stale)
    ));
}
