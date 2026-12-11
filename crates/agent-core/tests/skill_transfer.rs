#![cfg(feature = "skill-studio-storage")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_agent_core::skills::{
    Error,
    library::{
        store::Store,
        transfer::{ExportPlan, ImportPlan, Kind, TransferError},
    },
};
use ai_domain::{OwnerId, WorkspaceId};
use ai_tool_broker::{Decision, Policy, Request, Rule, Scope};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use std::fs;

const SOURCE: &str = "---\nname: fixture\ndescription: Review tests\n---\n# Review\n";
fn scope() -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("workspace").unwrap(),
        project: None,
        conversation: None,
    }
}
fn member(s: &Scope) -> bool {
    *s == scope()
}
fn ask(r: &Request) -> Policy {
    Policy::new(vec![Rule {
        scope: r.scope.clone(),
        action: r.action,
        decision: Decision::Ask,
        fingerprint: Some(r.fingerprint),
    }])
}
async fn setup() -> (
    tempfile::TempDir,
    Store,
    ai_agent_core::skills::library::store::State,
) {
    let temp = tempfile::tempdir().unwrap();
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(temp.path().join("skills.sqlite"))
                .create_if_missing(true),
        )
        .await
        .unwrap();
    let (store, initial) = Store::install(pool, scope(), member).await.unwrap();
    (temp, store, initial)
}
#[tokio::test]
async fn import_captures_reviewed_bytes_and_export_roundtrip() {
    let (temp, store, initial) = setup().await;
    let root = temp.path().canonicalize().unwrap();
    let source = root.join("fixture");
    fs::create_dir(&source).unwrap();
    fs::create_dir(source.join("references")).unwrap();
    fs::write(source.join("SKILL.md"), SOURCE).unwrap();
    fs::write(source.join("references/help.md"), b"original").unwrap();
    let plan = ImportPlan::prepare(
        scope(),
        &source,
        Kind::Directory,
        "fixture",
        "local",
        [1; 32],
    )
    .unwrap();
    let policy = ask(plan.request());
    let grant = policy.approve(plan.request(), 1, 100).unwrap();
    let review = plan
        .read(&store, initial.version(), member, &policy, grant, 2)
        .unwrap();
    let hash = review.review().review_sha256.clone();
    fs::write(source.join("references/help.md"), b"changed").unwrap();
    let policy = ask(review.request());
    let grant = policy.approve(review.request(), 1, 100).unwrap();
    let state = review
        .install(&store, member, &policy, grant, 2)
        .await
        .unwrap();
    let destination = root.join("export");
    fs::create_dir(&destination).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&destination, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let plan =
        ExportPlan::prepare(&store, &state, &destination, "fixture", &hash, [2; 32]).unwrap();
    let policy = ask(plan.request());
    let grant = policy.approve(plan.request(), 1, 100).unwrap();
    let exported = plan
        .publish(&store, member, &policy, grant, 2)
        .await
        .unwrap();
    assert_eq!(
        fs::read(exported.join("references/help.md")).unwrap(),
        b"original"
    );
    let plan =
        ExportPlan::prepare(&store, &state, &destination, "fixture", &hash, [3; 32]).unwrap();
    let policy = ask(plan.request());
    let grant = policy.approve(plan.request(), 1, 100).unwrap();
    assert!(matches!(
        plan.publish(&store, member, &policy, grant, 2).await,
        Err(TransferError::DestinationExists)
    ));
}
#[tokio::test]
async fn import_requires_separate_approval_and_rejects_stale_store() {
    let (temp, store, initial) = setup().await;
    let source = temp.path().canonicalize().unwrap().join("SKILL.md");
    fs::write(&source, SOURCE).unwrap();
    let plan =
        ImportPlan::prepare(scope(), &source, Kind::File, "fixture", "local", [1; 32]).unwrap();
    let read_policy = ask(plan.request());
    let read_grant = read_policy.approve(plan.request(), 1, 100).unwrap();
    let other_grant = read_policy.approve(plan.request(), 1, 100).unwrap();
    let review = plan
        .read(
            &store,
            initial.version(),
            member,
            &read_policy,
            read_grant,
            2,
        )
        .unwrap();
    assert!(matches!(
        review
            .install(&store, member, &read_policy, other_grant, 2)
            .await,
        Err(TransferError::Denied)
    ));
    let plan =
        ImportPlan::prepare(scope(), &source, Kind::File, "fixture", "local", [2; 32]).unwrap();
    let policy = ask(plan.request());
    let grant = policy.approve(plan.request(), 1, 100).unwrap();
    let review = plan
        .read(&store, initial.version(), member, &policy, grant, 2)
        .unwrap();
    store
        .update(initial.version(), member, |_| Ok(()))
        .await
        .unwrap();
    let policy = ask(review.request());
    let grant = policy.approve(review.request(), 1, 100).unwrap();
    assert!(matches!(
        review.install(&store, member, &policy, grant, 2).await,
        Err(TransferError::Store(_))
    ));
}
#[test]
fn import_rejects_ambiguous_names_and_relative_paths() {
    assert!(matches!(
        ImportPlan::prepare(
            scope(),
            std::path::Path::new("SKILL.md"),
            Kind::File,
            "fixture",
            "local",
            [1; 32]
        ),
        Err(TransferError::Skill(Error::Invalid))
    ));
}
