use ai_domain::{
    ConversationId, CorrelationId, Origin, OwnerId, RunEvent, RunEventInput, RunId, RunState,
    SessionId, Version,
};
use ai_persistence::{
    AnswerDraft, BlobMetadata, CasNamespace, CasObject, Instance, PreferenceScope, QuestionDraft,
    QuestionState, ScheduleArtifact, StoreError,
};
use std::error::Error;
type TestResult = Result<(), Box<dyn Error>>;
const UID: u32 = 42;
const HASH: [u8; 32] = [9; 32];
fn artifact(id: &str) -> ScheduleArtifact {
    ScheduleArtifact {
        id: id.into(),
        hash: HASH,
    }
}
fn question(id: &str) -> Result<QuestionDraft, Box<dyn Error>> {
    Ok(QuestionDraft {
        id: id.into(),
        run: RunId::parse("run")?,
        session: SessionId::parse("session")?,
        spec: artifact("spec"),
        provider_request: None,
        workspace_revision: None,
        expires_ms: Some(200),
        blockers: vec!["task".into()],
    })
}
fn answer(key: &str, complete: bool) -> AnswerDraft {
    AnswerDraft {
        idempotency_key: key.into(),
        artifact: artifact("answer"),
        complete,
    }
}
async fn fixture() -> Result<(tempfile::TempDir, Instance), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let mut db = Instance::initialize(dir.path()).await?;
    let owner = OwnerId::parse("alice")?;
    let session = SessionId::parse("session")?;
    let chat = ConversationId::parse("chat")?;
    db.bind_local_owner(UID, &owner).await?;
    db.create_conversation(UID, &chat, 100).await?;
    db.create_session(UID, &session, &chat, 101).await?;
    db.create_session(UID, &SessionId::parse("other")?, &chat, 101)
        .await?;
    db.append_session_start(
        UID,
        &session,
        &RunEvent::new(RunEventInput {
            owner,
            run: RunId::parse("run")?,
            correlation: CorrelationId::parse("corr")?,
            version: Version::V1,
            sequence: 1,
            created_ms: 102,
            timestamp_ms: 103,
            origin: Origin::Local,
            state: RunState::Queued,
        })?,
    )
    .await?;
    let scope = PreferenceScope::Session(session);
    for id in ["spec", "answer"] {
        db.record_cas_reference(
            UID,
            &scope,
            &CasObject {
                namespace: CasNamespace::Artifact,
                id: id.into(),
            },
            BlobMetadata {
                hash: HASH,
                bytes: 10,
                committed_ms: 104,
            },
            104,
            false,
        )
        .await?;
    }
    Ok((dir, db))
}
#[tokio::test]
async fn partial_final_and_exact_idempotent_retry_survive_reopen() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let q = question("q")?;
    db.create_question(UID, &q, 110).await?;
    let partial = db
        .record_question_answer(UID, &q.session, &q.id, 0, &answer("part", false), 120)
        .await?;
    assert_eq!(partial.version, 1);
    let scope = PreferenceScope::Session(q.session.clone());
    for id in ["spec", "answer"] {
        assert!(
            db.tombstone_cas_reference(
                UID,
                &scope,
                &CasObject {
                    namespace: CasNamespace::Artifact,
                    id: id.into()
                },
                HASH,
                121
            )
            .await
            .is_err()
        );
    }
    assert_eq!(
        db.list_questions(UID, &q.session, None, 10).await?.records[0].state,
        QuestionState::Pending
    );
    assert!(
        db.record_question_answer(UID, &q.session, &q.id, 0, &answer("new", false), 121)
            .await
            .is_err()
    );
    assert!(
        db.record_question_answer(UID, &q.session, &q.id, 0, &answer("part", true), 121)
            .await
            .is_err()
    );
    let done = db
        .record_question_answer(UID, &q.session, &q.id, 1, &answer("final", true), 130)
        .await?;
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.record_question_answer(UID, &q.session, &q.id, 1, &answer("final", true), 999)
            .await?,
        done
    );
    assert!(
        db.record_question_answer(UID, &q.session, &q.id, 2, &answer("again", true), 131)
            .await
            .is_err()
    );
    let page = db.list_questions(UID, &q.session, None, 10).await?;
    let item = &page.records[0];
    assert_eq!(item.state, QuestionState::Answered);
    assert_eq!(item.answer_version, 2);
    assert_eq!(item.blockers, 1);
    let first = db
        .list_question_answers(UID, &q.session, &q.id, 0, 1)
        .await?;
    assert_eq!(first.next, Some(1));
    assert_eq!(
        db.list_question_answers(UID, &q.session, &q.id, 1, 1)
            .await?
            .records,
        vec![done]
    );
    // Recording a final answer did not resume or mutate the run.
    assert_eq!(
        db.events_after(&OwnerId::parse("alice")?, &q.run, 0, 10)
            .await?
            .len(),
        1
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn scope_cas_and_blocker_validation_fail_closed() -> TestResult {
    let (_dir, mut db) = fixture().await?;
    let mut q = question("q")?;
    assert!(matches!(
        db.create_question(UID + 1, &q, 110).await,
        Err(StoreError::InvalidScope)
    ));
    q.blockers.push("task".into());
    assert!(db.create_question(UID, &q, 110).await.is_err());
    let _ = q.blockers.pop();
    q.spec.hash = [8; 32];
    assert!(db.create_question(UID, &q, 110).await.is_err());
    q.spec = artifact("spec");
    assert!(
        db.list_questions(UID, &q.session, None, 10)
            .await?
            .records
            .is_empty()
    );
    db.create_question(UID, &q, 110).await?;
    assert!(
        db.record_question_answer(
            UID,
            &SessionId::parse("other")?,
            &q.id,
            0,
            &answer("key", true),
            120
        )
        .await
        .is_err()
    );
    assert!(
        db.list_question_answers(UID + 1, &q.session, &q.id, 0, 10)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn expiry_cancellation_and_idempotency_scope() -> TestResult {
    let (_dir, mut db) = fixture().await?;
    let a = question("a")?;
    let b = question("b")?;
    let c = question("c")?;
    for q in [&a, &b, &c] {
        db.create_question(UID, q, 110).await?;
    }
    db.record_question_answer(UID, &a.session, &a.id, 0, &answer("same", false), 120)
        .await?;
    assert!(
        db.record_question_answer(UID, &b.session, &b.id, 0, &answer("same", false), 121)
            .await
            .is_err()
    );
    assert!(
        db.cancel_question(UID, &a.session, &a.id, 0, 130)
            .await
            .is_err()
    );
    db.cancel_question(UID, &a.session, &a.id, 1, 130).await?;
    assert!(
        db.record_question_answer(UID, &b.session, &b.id, 0, &answer("late", true), 200)
            .await
            .is_err()
    );
    assert_eq!(db.expire_questions(UID, &a.session, 199, 1).await?, 0);
    assert_eq!(db.expire_questions(UID, &a.session, 200, 1).await?, 1);
    assert_eq!(db.expire_questions(UID, &a.session, 200, 128).await?, 1);
    assert_eq!(db.expire_questions(UID, &a.session, 200, 128).await?, 0);
    let first = db.list_questions(UID, &a.session, None, 1).await?;
    assert_eq!(first.records[0].state, QuestionState::Cancelled);
    let next = db
        .list_questions(UID, &a.session, first.next.as_deref(), 10)
        .await?;
    assert_eq!(next.records.len(), 2);
    assert!(
        next.records
            .iter()
            .all(|q| q.state == QuestionState::Expired)
    );
    db.close().await;
    Ok(())
}
