#![cfg(feature = "skill-studio-storage")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_agent_core::skills::{
    SkillMode,
    library::{
        OwnedPackage, OwnedResource,
        script_journal::{Journal, JournalError, Outcome, Report, State, Stop},
        scripts::{Limits, Plan},
        store::{State as LibraryState, Store},
    },
    studio::{Package, Resource, review_package},
};
use ai_domain::{ConversationId, OwnerId, ProjectId, RunId, WorkspaceId};
use ai_tool_broker::{Action, Decision, Policy, Rule, Scope};
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use std::time::Duration;

const SOURCE: &str = "---\nname: fixture\ndescription: Review\n---\nReview\n";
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
fn run() -> RunId {
    RunId::parse("run").unwrap()
}
async fn setup() -> (tempfile::TempDir, SqlitePool, Store, LibraryState) {
    let tmp = tempfile::tempdir().unwrap();
    let pool = SqlitePoolOptions::new()
        .max_connections(2)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(tmp.path().join("skills.sqlite"))
                .create_if_missing(true),
        )
        .await
        .unwrap();
    let (store, initial) = Store::install(pool.clone(), scope(false), member)
        .await
        .unwrap();
    let resources = [Resource {
        path: "scripts/check.sh",
        bytes: b"exit 0",
    }];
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
        resources: vec![OwnedResource {
            path: "scripts/check.sh".into(),
            bytes: b"exit 0".to_vec(),
        }],
    };
    let (state, ()) = store
        .update(initial.version(), member, |e| {
            e.import(&owned, &hash)?;
            e.assign(&scope(true), "fixture", &hash, SkillMode::Manual)
        })
        .await
        .unwrap();
    (tmp, pool, store, state)
}
fn plan(state: &LibraryState, attempt: u64, timeout_ms: u64) -> Plan {
    let selected = state.library().discover(&scope(true)).unwrap()[0].1.clone();
    Plan::prepare(
        state.library(),
        &scope(true),
        &selected,
        "scripts/check.sh",
        "sandbox",
        [9; 32],
        vec![],
        run(),
        attempt,
        Limits {
            timeout_ms,
            output_bytes: 4096,
        },
    )
    .unwrap()
}
fn policy() -> Policy {
    Policy::new(vec![Rule {
        scope: scope(true),
        action: Action::Execute,
        decision: Decision::Ask,
        fingerprint: None,
    }])
}
fn report(outcome: Outcome, reaped: bool) -> Report {
    Report {
        outcome,
        process_tree_reaped: reaped,
        stdout: b"ok".to_vec(),
        stderr: vec![],
    }
}
#[tokio::test]
async fn successful_attempt_persists_metadata_and_cannot_replay() {
    let (_tmp, _pool, store, state) = setup().await;
    let journal = Journal::install(&store).await.unwrap();
    let p = plan(&state, 1, 1000);
    let policy = policy();
    let grant = policy.approve(p.request(), 1, 1000).unwrap();
    let done = journal
        .execute(
            p,
            state.version(),
            member,
            [9; 32],
            &policy,
            grant,
            || 2,
            || true,
            |job, _| async move {
                assert_eq!(job.script, b"exit 0");
                Ok(report(Outcome::Exited(0), true))
            },
        )
        .await
        .unwrap();
    assert_eq!(done.record.state, State::Succeeded);
    assert_eq!(done.record.output_bytes, Some(2));
    assert!(done.record.output_hash.is_some());
    let saved = journal
        .record(&scope(true), &run(), 1, member)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved, done.record);
    let p = plan(&state, 1, 1000);
    let grant = policy.approve(p.request(), 1, 1000).unwrap();
    let duplicate = journal
        .execute(
            p,
            state.version(),
            member,
            [9; 32],
            &policy,
            grant,
            || 2,
            || true,
            |_, _| async { panic!("duplicate must not start") },
        )
        .await;
    assert!(matches!(duplicate, Err(JournalError::Conflict)));
}
#[tokio::test]
async fn cancellation_requests_cleanup_and_is_scope_bound() {
    let (_tmp, _pool, store, state) = setup().await;
    let journal = Journal::install(&store).await.unwrap();
    let p = plan(&state, 2, 2000);
    let policy = policy();
    let grant = policy.approve(p.request(), 1, 1000).unwrap();
    let execution = journal.execute(
        p,
        state.version(),
        member,
        [9; 32],
        &policy,
        grant,
        || 2,
        || true,
        |_, mut stop| async move {
            stop.changed().await.unwrap();
            assert_eq!(*stop.borrow(), Some(Stop::User));
            Ok(report(Outcome::Cancelled, true))
        },
    );
    let cancel = async {
        for _ in 0..100 {
            if journal
                .record(&scope(true), &run(), 2, member)
                .await
                .unwrap()
                .is_some()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // Give the already claimed executor an opportunity to start.
        tokio::time::sleep(Duration::from_millis(30)).await;
        let mut foreign = scope(true);
        foreign.conversation = Some(ConversationId::parse("other").unwrap());
        assert!(
            journal
                .cancel(&foreign, &run(), 2, 3, member)
                .await
                .is_err()
        );
        assert!(
            journal
                .cancel(&scope(true), &run(), 2, 3, member)
                .await
                .unwrap()
        );
    };
    let (done, ()) = tokio::join!(execution, cancel);
    assert_eq!(done.unwrap().record.state, State::Cancelled);
}
#[tokio::test]
async fn timeout_and_unknown_cleanup_do_not_claim_success() {
    let (_tmp, _pool, store, state) = setup().await;
    let journal = Journal::install(&store).await.unwrap();
    let policy = policy();
    let p = plan(&state, 3, 10);
    let grant = policy.approve(p.request(), 1, 1000).unwrap();
    let done = journal
        .execute(
            p,
            state.version(),
            member,
            [9; 32],
            &policy,
            grant,
            || 2,
            || true,
            |_, mut stop| async move {
                stop.changed().await.unwrap();
                assert_eq!(*stop.borrow(), Some(Stop::Timeout));
                Ok(report(Outcome::TimedOut, true))
            },
        )
        .await
        .unwrap();
    assert_eq!(done.record.state, State::TimedOut);
    let p = plan(&state, 4, 1000);
    let grant = policy.approve(p.request(), 1, 1000).unwrap();
    let done = journal
        .execute(
            p,
            state.version(),
            member,
            [9; 32],
            &policy,
            grant,
            || 2,
            || true,
            |_, _| async { Ok(report(Outcome::Exited(0), false)) },
        )
        .await
        .unwrap();
    assert_eq!(done.record.state, State::Reconciliation);
    assert!(done.output.is_none());
}
#[tokio::test]
async fn recovery_marks_uncertain_attempt_without_replaying() {
    let (_tmp, pool, store, state) = setup().await;
    let journal = Journal::install(&store).await.unwrap();
    // Simulate process loss after a committed claim. No actual spawn.
    sqlx::query("INSERT INTO skill_script_attempt(owner,workspace,project,conversation,run,attempt,fingerprint,generation,state_hash,state,started_ms,changed_ms) VALUES('owner','workspace','project','chat','run',5,?, ?, ?,0,2,2)")
        .bind([3u8;32].as_slice()).bind(state.version().generation()).bind(state.version().fingerprint().as_slice())
        .execute(&pool).await.unwrap();
    assert_eq!(journal.recover_interrupted(10, member).await.unwrap(), 1);
    assert_eq!(journal.recover_interrupted(11, member).await.unwrap(), 0);
    let saved = journal
        .record(&scope(true), &run(), 5, member)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.state, State::Reconciliation);
    let p = plan(&state, 5, 1000);
    let policy = policy();
    let grant = policy.approve(p.request(), 1, 1000).unwrap();
    assert!(matches!(
        journal
            .execute(
                p,
                state.version(),
                member,
                [9; 32],
                &policy,
                grant,
                || 2,
                || true,
                |_, _| async { panic!("interrupted attempt must not replay") }
            )
            .await,
        Err(JournalError::Conflict)
    ));
}
#[tokio::test]
async fn changes_in_library_signal_revocation() {
    let (_tmp, _pool, store, state) = setup().await;
    let journal = Journal::install(&store).await.unwrap();
    let policy = policy();
    let p = plan(&state, 6, 2000);
    let grant = policy.approve(p.request(), 1, 1000).unwrap();
    let execution = journal.execute(
        p,
        state.version(),
        member,
        [9; 32],
        &policy,
        grant,
        || 2,
        || true,
        |_, mut stop| async move {
            stop.changed().await.unwrap();
            assert_eq!(*stop.borrow(), Some(Stop::Revoked));
            Ok(report(Outcome::Cancelled, true))
        },
    );
    let revoke = async {
        for _ in 0..100 {
            if journal
                .record(&scope(true), &run(), 6, member)
                .await
                .unwrap()
                .is_some()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
        store
            .update(state.version(), member, |_| Ok(()))
            .await
            .unwrap();
    };
    let (done, ()) = tokio::join!(execution, revoke);
    assert_eq!(done.unwrap().record.state, State::Cancelled);
}
