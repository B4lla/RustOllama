#![cfg(feature = "skill-studio-storage")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_agent_core::skills::{
    Activation, Error, SkillMode,
    library::{
        OwnedPackage, OwnedResource, restricted,
        script_journal::{Journal, JournalError, State as AttemptState},
        scripts::Limits,
        store::{State, Store},
    },
    studio::{Package, Resource, review_package},
};
use ai_domain::{ConversationId, OwnerId, ProjectId, RunId, WorkspaceId};
use ai_tool_broker::{Action, Decision, Policy, Rule, Scope};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

const SOURCE: &str = "---\nname: fixture\ndescription: Review\n---\nReview\n";
const PATH: &str = "scripts/check.skill.json";
const PROGRAM: &[u8] = br#"{"version":1,"steps":[{"op":"require_arg","index":0,"equals":"abc"},{"op":"emit","stream":"stdout","text":"digest="},{"op":"hash_arg","stream":"stdout","index":0},{"op":"emit_arg","stream":"stderr","index":0},{"op":"exit","code":0}]}"#;
fn scope(chat: bool) -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("workspace").unwrap(),
        project: chat.then(|| ProjectId::parse("project").unwrap()),
        conversation: chat.then(|| ConversationId::parse("chat").unwrap()),
    }
}
fn member(s: &Scope) -> bool {
    *s == scope(false) || *s == scope(true)
}
fn run_id() -> RunId {
    RunId::parse("run").unwrap()
}
fn limits(bytes: usize) -> Limits {
    Limits {
        timeout_ms: 1000,
        output_bytes: bytes,
    }
}
async fn setup() -> (tempfile::TempDir, Store, State) {
    let tmp = tempfile::tempdir().unwrap();
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(tmp.path().join("skills.sqlite"))
                .create_if_missing(true),
        )
        .await
        .unwrap();
    let (store, initial) = Store::install(pool, scope(false), member).await.unwrap();
    let resources = [
        Resource {
            path: PATH,
            bytes: PROGRAM,
        },
        Resource {
            path: "scripts/unsafe.sh",
            bytes: b"exit 0",
        },
    ];
    let p = Package {
        directory_name: "fixture",
        origin: "local",
        source: SOURCE,
        resources: &resources,
    };
    let hash = review_package(&p).unwrap().review_sha256;
    let owned = OwnedPackage {
        name: "fixture".into(),
        origin: "local".into(),
        source: SOURCE.into(),
        resources: resources
            .iter()
            .map(|r| OwnedResource {
                path: r.path.into(),
                bytes: r.bytes.to_vec(),
            })
            .collect(),
    };
    let (state, ()) = store
        .update(initial.version(), member, |e| {
            e.import(&owned, &hash)?;
            e.assign(&scope(true), "fixture", &hash, SkillMode::Manual)
        })
        .await
        .unwrap();
    (tmp, store, state)
}
fn policy() -> Policy {
    Policy::new(vec![Rule {
        scope: scope(true),
        action: Action::Execute,
        decision: Decision::Ask,
        fingerprint: None,
    }])
}

#[tokio::test]
async fn executes_real_restricted_program_and_persists_result() {
    let (_tmp, store, state) = setup().await;
    let journal = Journal::install(&store).await.unwrap();
    let chat = scope(true);
    let selected = state.library().discover(&chat).unwrap()[0].1.clone();
    let (plan, preview) = restricted::prepare(
        state.library(),
        &chat,
        &selected,
        PATH,
        vec!["abc".into()],
        run_id(),
        1,
        limits(128),
    )
    .unwrap();
    assert_eq!(preview.steps, 5);
    assert_eq!(preview.max_output_bytes, 74);
    let policy = policy();
    let approval = policy.approve(plan.request(), 1, 100).unwrap();
    let result = restricted::run(
        &journal,
        plan,
        state.version(),
        member,
        &policy,
        approval,
        || 2,
        || true,
    )
    .await
    .unwrap();
    assert_eq!(result.record.state, AttemptState::Succeeded);
    assert_eq!(result.record.output_bytes, Some(74));
    let report = result.output.unwrap();
    assert_eq!(
        report.stdout,
        b"digest=ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(report.stderr, b"abc");
    assert_eq!(
        journal
            .record(&chat, &run_id(), 1, member)
            .await
            .unwrap()
            .unwrap(),
        result.record
    );
}
#[tokio::test]
async fn restricted_assertion_failure_and_replay_protection() {
    let (_tmp, store, state) = setup().await;
    let journal = Journal::install(&store).await.unwrap();
    let chat = scope(true);
    let selected = state.library().discover(&chat).unwrap()[0].1.clone();
    let policy = policy();
    let make = || {
        restricted::prepare(
            state.library(),
            &chat,
            &selected,
            PATH,
            vec!["wrong".into()],
            run_id(),
            1,
            limits(128),
        )
        .unwrap()
        .0
    };
    let plan = make();
    let approval = policy.approve(plan.request(), 1, 100).unwrap();
    let result = restricted::run(
        &journal,
        plan,
        state.version(),
        member,
        &policy,
        approval,
        || 2,
        || true,
    )
    .await
    .unwrap();
    assert_eq!(result.record.state, AttemptState::Failed);
    assert_eq!(result.record.exit_code, Some(2));
    let plan = make();
    let approval = policy.approve(plan.request(), 1, 100).unwrap();
    assert!(matches!(
        restricted::run(
            &journal,
            plan,
            state.version(),
            member,
            &policy,
            approval,
            || 2,
            || true
        )
        .await,
        Err(JournalError::Conflict)
    ));
}
#[tokio::test]
async fn rejects_shell_and_excess_output_before_authorization() {
    let (_tmp, _store, state) = setup().await;
    let chat = scope(true);
    let selection = state.library().discover(&chat).unwrap()[0].1.clone();
    assert!(matches!(
        restricted::prepare(
            state.library(),
            &chat,
            &selection,
            "scripts/unsafe.sh",
            vec![],
            run_id(),
            1,
            limits(128)
        ),
        Err(Error::Unavailable)
    ));
    assert!(matches!(
        restricted::prepare(
            state.library(),
            &chat,
            &selection,
            PATH,
            vec!["abc".into()],
            run_id(),
            1,
            limits(8)
        ),
        Err(Error::Limit)
    ));
    assert!(matches!(
        state
            .library()
            .context_resource(&chat, &selection, Activation::Manual, PATH),
        Err(Error::Unavailable)
    ));
}
#[test]
fn language_has_no_external_capabilities_or_dynamic_operations() {
    for input in [
        br#"{"version":1,"steps":[{"op":"exec","command":"anything"},{"op":"exit","code":0}]}"#.as_slice(),
        br#"{"version":1,"steps":[{"op":"read_file","path":"secret"},{"op":"exit","code":0}]}"#.as_slice(),
        br#"{"version":1,"steps":[{"op":"exit","code":0,"extra":true}]}"#.as_slice(),
        br#"{"version":1,"steps":[{"op":"exit","code":0},{"op":"exit","code":0}]}"#.as_slice(),
        br#"{"version":1,"steps":[{"op":"emit_arg","index":1,"stream":"stdout"},{"op":"exit","code":0}]}"#.as_slice(),
        br#"{"version":2,"steps":[{"op":"exit","code":0}]}"#.as_slice(),
    ] {
        assert!(restricted::preview(input, &["abc".into()]).is_err());
    }
}
#[test]
fn program_limits_and_control_characters_fail_closed() {
    assert!(matches!(
        restricted::preview(&vec![b' '; 65537], &[]),
        Err(Error::Limit)
    ));
    assert!(matches!(
        restricted::preview(PROGRAM, &["a\0b".into()]),
        Err(Error::Invalid)
    ));
    let too_many = format!(
        "{{\"version\":1,\"steps\":[{}{{\"op\":\"exit\",\"code\":0}}]}}",
        "{\"op\":\"emit\",\"stream\":\"stdout\",\"text\":\"a\"},".repeat(256)
    );
    assert!(matches!(
        restricted::preview(too_many.as_bytes(), &[]),
        Err(Error::Limit)
    ));
}
#[test]
fn script_directory_alias_cannot_be_used_as_context_resource() {
    let resources = [Resource {
        path: "Scripts/check.sh",
        bytes: b"exit 0",
    }];
    let p = Package {
        directory_name: "fixture",
        origin: "local",
        source: SOURCE,
        resources: &resources,
    };
    assert!(matches!(review_package(&p), Err(Error::Invalid)));
}
