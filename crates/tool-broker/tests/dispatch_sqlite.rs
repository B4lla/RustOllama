#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_domain::{ConversationId, EvidenceId, OwnerId, RunId, WorkspaceId};
use ai_tool_broker::{
    Action, Decision, Request, Scope,
    connectors::invocation::{
        Outcome, Output, Review,
        dispatcher::{
            Intent, Journal, ScopedRule,
            sqlite::{MIGRATION_CANDIDATE, SqliteJournal},
        },
    },
    toolset::ToolKey,
};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
fn scope() -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("workspace").unwrap(),
        project: None,
        conversation: Some(ConversationId::parse("chat").unwrap()),
    }
}
fn db() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let opts = SqliteConnectOptions::new()
            .filename(dir.path().join("db.sqlite"))
            .create_if_missing(true);
        let mut conn = SqliteConnection::connect_with(&opts).await.unwrap();
        sqlx::raw_sql(MIGRATION_CANDIDATE)
            .execute(&mut conn)
            .await
            .unwrap();
        conn.close().await.unwrap();
    });
    dir
}
fn open(dir: &tempfile::TempDir) -> SqliteJournal {
    SqliteJournal::open(&dir.path().join("db.sqlite"), scope()).unwrap()
}
fn key() -> ToolKey {
    ToolKey {
        connector: "stripe".into(),
        account: "account".into(),
        name: "test".into(),
        version: "v1".into(),
    }
}
fn grant(j: &mut SqliteJournal) {
    let mut p = j.load_permissions(&scope()).unwrap();
    let revision = p.revision();
    p.replace(
        revision,
        vec![ScopedRule {
            scope: scope(),
            key: key(),
            action: Action::Write,
            decision: Decision::Ask,
        }],
    )
    .unwrap();
    j.save_permissions(revision, &p).unwrap();
}
fn intent(n: u8) -> Intent {
    Intent {
        scope: scope(),
        run: RunId::parse("run").unwrap(),
        key: key(),
        target_sha256: [4; 32],
        permission_revision: 1,
        approval_issued_ms: 2,
        approval_expires_ms: 8,
        review: Review {
            id: 1,
            turn: 1,
            deadline_ms: 10,
            schema_sha256: [2; 32],
            arguments_sha256: [3; 32],
            request: Request {
                scope: scope(),
                action: Action::Write,
                fingerprint: [n; 32],
            },
        },
    }
}
fn output(i: &Intent) -> Output {
    Output {
        call: i.review.id,
        fingerprint: i.review.request.fingerprint,
        outcome: Outcome::Completed,
        evidence: EvidenceId::parse("evidence").unwrap(),
        output_sha256: [5; 32],
        output_bytes: 8,
    }
}
#[test]
fn provision_cas_and_reload_across_connections() {
    let dir = db();
    let mut first = open(&dir);
    assert!(first.load_permissions(&scope()).is_err());
    first.provision().unwrap();
    assert!(first.provision().is_err());
    let mut second = open(&dir);
    let mut stale = second.load_permissions(&scope()).unwrap();
    stale.replace(0, vec![]).unwrap();
    grant(&mut first);
    assert!(second.save_permissions(0, &stale).is_err());
    assert_eq!(
        second
            .load_permissions(&scope())
            .unwrap()
            .decide(&scope(), &key(), Action::Write),
        Decision::Ask
    );
    let mut foreign = scope();
    foreign.owner = OwnerId::parse("other").unwrap();
    assert!(second.load_permissions(&foreign).is_err());
}
#[test]
fn write_ahead_survives_reopen_and_blocks_duplicate_or_parallel_effects() {
    let dir = db();
    let mut j = open(&dir);
    j.provision().unwrap();
    grant(&mut j);
    let i = intent(1);
    j.begin(&i).unwrap();
    drop(j);
    let mut j = open(&dir);
    assert!(!j.is_clear(&scope()).unwrap());
    assert!(j.begin(&intent(2)).is_err());
    let recovery = j.pending(&scope()).unwrap().unwrap();
    assert_eq!(recovery.fingerprint, i.review.request.fingerprint);
    let evidence = EvidenceId::parse("recovery").unwrap();
    assert!(
        j.reconcile_recovered(&recovery, &evidence, true, false)
            .is_err()
    );
    j.reconcile_recovered(&recovery, &evidence, true, true)
        .unwrap();
    assert!(j.is_clear(&scope()).unwrap());
    assert!(j.begin(&i).is_err());
    assert!(
        j.reconcile_recovered(&recovery, &evidence, true, true)
            .is_err()
    );
}
#[test]
fn revoked_policy_cannot_start_or_complete_as_success() {
    let dir = db();
    let mut j = open(&dir);
    j.provision().unwrap();
    grant(&mut j);
    let i = intent(1);
    j.begin(&i).unwrap();
    let mut other = open(&dir);
    let mut p = other.load_permissions(&scope()).unwrap();
    p.replace(1, vec![]).unwrap();
    other.save_permissions(1, &p).unwrap();
    assert!(j.complete(&i, &output(&i)).is_err());
    assert!(!j.is_clear(&scope()).unwrap());
    let recovery = j.pending(&scope()).unwrap().unwrap();
    j.reconcile_recovered(&recovery, &EvidenceId::parse("manual").unwrap(), true, true)
        .unwrap();
    assert!(j.begin(&intent(2)).is_err());
}
#[test]
fn terminal_record_is_exact_and_evidence_cannot_repeat() {
    let dir = db();
    let mut j = open(&dir);
    j.provision().unwrap();
    grant(&mut j);
    let i = intent(1);
    j.begin(&i).unwrap();
    let mut forged = i.clone();
    forged.target_sha256 = [9; 32];
    assert!(j.complete(&forged, &output(&i)).is_err());
    j.complete(&i, &output(&i)).unwrap();
    assert!(j.is_clear(&scope()).unwrap());
    let next = intent(2);
    j.begin(&next).unwrap();
    assert!(j.complete(&next, &output(&next)).is_err());
    assert!(!j.is_clear(&scope()).unwrap());
}

#[test]
fn scoped_history_paginates_without_exposing_raw_intent() {
    let dir = db();
    let mut j = open(&dir);
    assert!(j.history(&scope(), None, 1).is_err());
    j.provision().unwrap();
    grant(&mut j);
    let first = intent(1);
    j.begin(&first).unwrap();
    j.complete(&first, &output(&first)).unwrap();
    let second = intent(2);
    j.begin(&second).unwrap();
    let page = j.history(&scope(), None, 1).unwrap();
    assert_eq!(page.entries[0].fingerprint, [2; 32]);
    assert_eq!(page.entries[0].outcome, None);
    let cursor = page.next.unwrap();
    let mut other = scope();
    other.conversation = Some(ConversationId::parse("other").unwrap());
    assert!(j.history(&other, Some(&cursor), 1).is_err());
    assert!(j.history(&scope(), None, 0).is_err());
    assert!(j.history(&scope(), None, 65).is_err());
    let last = j.history(&scope(), Some(&cursor), 1).unwrap();
    assert_eq!(last.entries[0].fingerprint, [1; 32]);
    assert_eq!(last.entries[0].outcome, Some(Outcome::Completed));
    assert_eq!(last.entries[0].output_bytes, Some(8));
    assert!(last.next.is_none());
}
