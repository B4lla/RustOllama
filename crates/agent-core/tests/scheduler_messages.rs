#![cfg(feature = "scheduler-lab-operator")]
#![allow(clippy::unwrap_used)]
use ai_agent_core::scheduler::durable::{
    DurableError, DurableScheduler,
    editor::{Edit, EditorSession},
    messages::{MessageError, MessageStore, prompt_digest},
    sqlite::SqliteCheckpointStore,
};
use ai_agent_core::scheduler::*;
use ai_domain::{OwnerId, ProjectId, WorkspaceId};
use ai_tool_broker::Scope;
use sqlx::{Connection, SqliteConnection};
fn scope() -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: Some(ProjectId::parse("p").unwrap()),
        conversation: None,
    }
}
fn job(text: &str) -> Job {
    Job {
        id: "j".into(),
        revision: [1; 32],
        policy: [2; 32],
        prompt: prompt_digest(text).unwrap(),
        target: Target::Local {
            model: "fixture".into(),
        },
        context: Context::Live,
        timezone: "UTC".into(),
        recurring: false,
        occurrences: vec![Occurrence {
            due_ms: 10,
            latest_start_ms: 20,
        }],
        missed: Missed::Skip,
        expires_ms: 100,
        max_tokens: 100,
        max_runtime_ms: 10,
        cost: None,
        max_attempts: 1,
        retry_delay_ms: 1,
        notify_local: true,
    }
}
fn private_temp() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    d
}
#[tokio::test]
async fn persist_then_claim_and_resolve_exact_message() {
    let d = private_temp();
    let m = MessageStore::open(d.path()).unwrap();
    let mut conn = SqliteConnection::connect(":memory:").await.unwrap();
    let s = scope();
    let j = job("message");
    let edit = Edit::Register {
        job: j.clone(),
        calendar: None,
    };
    let store = SqliteCheckpointStore::install(&mut conn).await.unwrap();
    let q = DurableScheduler::initialize(store, s.clone(), 0, 1)
        .await
        .unwrap();
    let mut e = EditorSession::open(q.into_store(), s.clone())
        .await
        .unwrap();
    assert!(e.preview_message(&edit, "changed").is_err());
    let (review, _) = e.preview_message(&edit, "message").unwrap();
    assert!(
        e.apply_message(
            &edit,
            "message",
            &m,
            review.generation,
            &review.review_sha256,
            false
        )
        .await
        .is_err()
    );
    assert!(matches!(m.verify(&s, &j), Err(MessageError::Missing)));
    e.apply_message(
        &edit,
        "message",
        &m,
        review.generation,
        &review.review_sha256,
        true,
    )
    .await
    .unwrap();
    drop(e);
    drop(m);
    let m = MessageStore::open(d.path()).unwrap();
    let mut q = DurableScheduler::restore(
        SqliteCheckpointStore::open(&mut conn).await.unwrap(),
        s.clone(),
        10,
    )
    .await
    .unwrap();
    let auth = Authorization {
        scope: s.clone(),
        job: j.id.clone(),
        revision: j.revision,
        policy: j.policy,
        target: j.target.clone(),
        preapproved: true,
        valid_until_ms: 90,
    };
    let l = q.claim(&s, &j.id, 10, "w", 20, &auth).await.unwrap();
    let mut wrong = l.clone();
    wrong.worker = "other".into();
    assert!(q.start_with_message(&s, &wrong, &auth, &m).await.is_err());
    let r = q.start_with_message(&s, &l, &auth, &m).await.unwrap();
    assert_eq!(r.text(), "message");
    assert_eq!(q.state(&s, &j.id, 10).unwrap(), State::Running);
    assert!(q.start_with_message(&s, &l, &auth, &m).await.is_err());
}
#[tokio::test]
async fn missing_material_never_commits_start() {
    let d = private_temp();
    let m = MessageStore::open(d.path()).unwrap();
    let mut conn = SqliteConnection::connect(":memory:").await.unwrap();
    let s = scope();
    let j = job("missing");
    let store = SqliteCheckpointStore::install(&mut conn).await.unwrap();
    let mut q = DurableScheduler::initialize(store, s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    q.advance(10).await.unwrap();
    let auth = Authorization {
        scope: s.clone(),
        job: j.id.clone(),
        revision: j.revision,
        policy: j.policy,
        target: j.target.clone(),
        preapproved: true,
        valid_until_ms: 90,
    };
    let l = q.claim(&s, &j.id, 10, "w", 20, &auth).await.unwrap();
    let g = q.generation().unwrap();
    assert!(matches!(
        q.start_with_message(&s, &l, &auth, &m).await,
        Err(MessageError::Missing)
    ));
    assert_eq!(q.generation().unwrap(), g);
    assert_eq!(q.state(&s, &j.id, 10).unwrap(), State::Claimed);
}
#[test]
fn immutable_scope_and_revision_binding_and_tamper() {
    let d = private_temp();
    let m = MessageStore::open(d.path()).unwrap();
    let s = scope();
    let j = job("text");
    assert!(!m.publish(&s, &j, "text", true).unwrap().reused);
    assert!(m.publish(&s, &j, "text", true).unwrap().reused);
    let mut other = s.clone();
    other.project = None;
    assert!(matches!(m.verify(&other, &j), Err(MessageError::Missing)));
    let mut changed = j.clone();
    changed.policy = [9; 32];
    assert!(matches!(
        m.publish(&s, &changed, "text", true),
        Err(MessageError::Conflict)
    ));
    let p = std::fs::read_dir(d.path())
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|x| x == "json"))
        .unwrap();
    let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
    v["text"] = "evil".into();
    std::fs::write(p, serde_json::to_vec(&v).unwrap()).unwrap();
    assert!(m.verify(&s, &j).is_err());
}

#[test]
fn sealed_message_scope_key_and_ciphertext_are_checked() {
    use zeroize::Zeroizing;
    let d = private_temp();
    let s = scope();
    let j = job("private message material");
    let key = || Zeroizing::new([7_u8; 32]);
    let m = MessageStore::initialize_sealed(d.path(), &s, key(), true).unwrap();
    assert!(m.is_sealed());
    assert!(
        !m.publish(&s, &j, "private message material", true)
            .unwrap()
            .reused
    );
    assert!(
        m.publish(&s, &j, "private message material", true)
            .unwrap()
            .reused
    );
    let mut other = s.clone();
    other.project = None;
    assert!(m.verify(&other, &j).is_err());
    let path = std::fs::read_dir(d.path())
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|e| e == "sealed"))
        .unwrap();
    let mut bytes = std::fs::read(&path).unwrap();
    assert!(
        !bytes
            .windows(b"private message material".len())
            .any(|w| w == b"private message material")
    );
    drop(m);
    assert!(MessageStore::open(d.path()).is_err());
    assert!(MessageStore::open_sealed(d.path(), &other, key()).is_err());
    assert!(MessageStore::open_sealed(d.path(), &s, Zeroizing::new([8; 32])).is_err());
    let m = MessageStore::open_sealed(d.path(), &s, key()).unwrap();
    assert!(m.verify(&s, &j).is_ok());
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    std::fs::write(&path, bytes).unwrap();
    assert!(m.verify(&s, &j).is_err());
}
#[tokio::test]
async fn sealed_material_is_resolved_only_after_durable_start() {
    use zeroize::Zeroizing;
    let d = private_temp();
    let s = scope();
    let j = job("sealed");
    let m = MessageStore::initialize_sealed(d.path(), &s, Zeroizing::new([9; 32]), true).unwrap();
    m.publish(&s, &j, "sealed", true).unwrap();
    let mut conn = SqliteConnection::connect(":memory:").await.unwrap();
    let mut q = DurableScheduler::initialize(
        SqliteCheckpointStore::install(&mut conn).await.unwrap(),
        s.clone(),
        0,
        1,
    )
    .await
    .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    q.advance(10).await.unwrap();
    let auth = Authorization {
        scope: s.clone(),
        job: j.id.clone(),
        revision: j.revision,
        policy: j.policy,
        target: j.target.clone(),
        preapproved: true,
        valid_until_ms: 90,
    };
    let l = q.claim(&s, &j.id, 10, "w", 20, &auth).await.unwrap();
    let r = q.start_with_message(&s, &l, &auth, &m).await.unwrap();
    assert_eq!(r.text(), "sealed");
    assert_eq!(q.state(&s, &j.id, 10).unwrap(), State::Running);
}

#[test]
fn sealed_rotation_requires_complete_inventory_and_preserves_source() {
    use zeroize::Zeroizing;
    let src = private_temp();
    let dst = private_temp();
    let s = scope();
    let a = job("first");
    let mut b = job("second");
    b.id = "j2".into();
    b.revision = [3; 32];
    let old = || Zeroizing::new([7; 32]);
    let new = || Zeroizing::new([8; 32]);
    let m = MessageStore::initialize_sealed(src.path(), &s, old(), true).unwrap();
    m.publish(&s, &a, "first", true).unwrap();
    m.publish(&s, &b, "second", true).unwrap();
    assert!(
        m.rotate_copy(&s, &[a.clone()], dst.path(), new(), None)
            .is_err()
    );
    let jobs = [a.clone(), b.clone()];
    let review = m.rotate_copy(&s, &jobs, dst.path(), new(), None).unwrap();
    assert_eq!(review.records, 2);
    assert!(
        m.rotate_copy(&s, &jobs, dst.path(), new(), Some(&"0".repeat(64)))
            .is_err()
    );
    assert!(MessageStore::open_sealed(dst.path(), &s, new()).is_err());
    m.rotate_copy(&s, &jobs, dst.path(), new(), Some(&review.review_sha256))
        .unwrap();
    assert!(m.verify(&s, &a).is_ok());
    let dest = MessageStore::open_sealed(dst.path(), &s, new()).unwrap();
    assert!(dest.verify(&s, &a).is_ok());
    assert!(dest.verify(&s, &b).is_ok());
    drop(dest);
    assert!(MessageStore::open_sealed(dst.path(), &s, old()).is_err());
}

#[tokio::test]
async fn terminal_message_deletion_is_reviewed_and_blocks_republication() {
    let d = private_temp();
    let s = scope();
    let j = job("retain");
    let m = MessageStore::initialize_sealed(d.path(), &s, zeroize::Zeroizing::new([7; 32]), true)
        .unwrap();
    let mut conn = SqliteConnection::connect(":memory:").await.unwrap();
    let store = SqliteCheckpointStore::install(&mut conn).await.unwrap();
    let mut q = DurableScheduler::initialize(store, s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    m.publish(&s, &j, "retain", true).unwrap();
    let e = EditorSession::open(q.into_store(), s.clone())
        .await
        .unwrap();
    assert!(
        e.delete_terminal_message(&j.id, j.revision, &m, None, false)
            .is_err()
    );
    drop(e);
    let mut q = DurableScheduler::restore(
        SqliteCheckpointStore::open(&mut conn).await.unwrap(),
        s.clone(),
        0,
    )
    .await
    .unwrap();
    q.cancel(&s, &j.id, 10).await.unwrap();
    let e = EditorSession::open(q.into_store(), s.clone())
        .await
        .unwrap();
    let r = e
        .delete_terminal_message(&j.id, j.revision, &m, None, false)
        .unwrap();
    let digest = r["review_sha256"].as_str().unwrap();
    assert!(
        e.delete_terminal_message(&j.id, j.revision, &m, Some("wrong"), false)
            .is_err()
    );
    assert!(m.verify(&s, &j).is_ok());
    let done = e
        .delete_terminal_message(&j.id, j.revision, &m, Some(digest), false)
        .unwrap();
    assert_eq!(done["payload_present"], false);
    assert!(m.verify(&s, &j).is_err());
    assert!(m.publish(&s, &j, "retain", true).is_err());
    assert!(
        e.delete_terminal_message(&j.id, j.revision, &m, Some(digest), false)
            .is_ok()
    );
    let r = m.deleted_review(&s).unwrap();
    assert_eq!(r["records"].as_array().unwrap().len(), 1);
    drop(m);
    let m = MessageStore::open_sealed(d.path(), &s, zeroize::Zeroizing::new([7; 32])).unwrap();
    assert!(m.publish(&s, &j, "retain", true).is_err());
}
#[tokio::test]
async fn recurring_or_recoverable_missed_message_remains_protected() {
    let s = scope();
    let mut j = job("protected");
    j.recurring = true;
    let mut conn = SqliteConnection::connect(":memory:").await.unwrap();
    let mut q = DurableScheduler::initialize(
        SqliteCheckpointStore::install(&mut conn).await.unwrap(),
        s.clone(),
        0,
        1,
    )
    .await
    .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    q.cancel(&s, &j.id, 10).await.unwrap();
    let e = EditorSession::open(q.into_store(), s.clone())
        .await
        .unwrap();
    assert!(e.terminal_message(&j.id, j.revision).is_err());
    drop(e);
    let mut q = DurableScheduler::restore(
        SqliteCheckpointStore::open(&mut conn).await.unwrap(),
        s.clone(),
        0,
    )
    .await
    .unwrap();
    let mut one = job("missed");
    one.id = "missed".into();
    one.revision = [3; 32];
    q.register(&s, one.clone()).await.unwrap();
    q.advance(30).await.unwrap();
    let e = EditorSession::open(q.into_store(), s).await.unwrap();
    assert!(e.terminal_message(&one.id, one.revision).is_err());
}

#[tokio::test]
async fn external_prompt_registry_survives_old_vault_and_rotation() {
    let source = private_temp();
    let target = private_temp();
    let registry = private_temp();
    let candidate = private_temp();
    let s = scope();
    let j = job("remove");
    let mut keep = job("keep");
    keep.id = "keep".into();
    keep.revision = [3; 32];
    let m =
        MessageStore::initialize_sealed(source.path(), &s, zeroize::Zeroizing::new([7; 32]), true)
            .unwrap();
    m.publish(&s, &j, "remove", true).unwrap();
    m.publish(&s, &keep, "keep", true).unwrap();
    // Simulate older payload backup using exact ciphertext bytes.
    let old = std::fs::read_dir(source.path())
        .unwrap()
        .filter_map(|e| {
            let e = e.unwrap();
            if e.file_name().to_string_lossy().ends_with(".sealed") {
                Some((e.file_name(), std::fs::read(e.path()).unwrap()))
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    drop(m);
    let p = MessageStore::reconcile_registry(
        source.path(),
        &s,
        zeroize::Zeroizing::new([7; 32]),
        registry.path(),
        None,
    )
    .unwrap();
    MessageStore::reconcile_registry(
        source.path(),
        &s,
        zeroize::Zeroizing::new([7; 32]),
        registry.path(),
        p["review_sha256"].as_str(),
    )
    .unwrap();
    assert!(
        MessageStore::open_sealed(source.path(), &s, zeroize::Zeroizing::new([7; 32])).is_err()
    );
    let m = MessageStore::open_sealed_with_registry(
        source.path(),
        &s,
        zeroize::Zeroizing::new([7; 32]),
        Some(registry.path()),
    )
    .unwrap();
    let mut conn = SqliteConnection::connect(":memory:").await.unwrap();
    let mut q = DurableScheduler::initialize(
        SqliteCheckpointStore::install(&mut conn).await.unwrap(),
        s.clone(),
        0,
        1,
    )
    .await
    .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    q.cancel(&s, &j.id, 10).await.unwrap();
    let e = EditorSession::open(q.into_store(), s.clone())
        .await
        .unwrap();
    let p = e
        .delete_terminal_message(&j.id, j.revision, &m, None, false)
        .unwrap();
    e.delete_terminal_message(&j.id, j.revision, &m, p["review_sha256"].as_str(), false)
        .unwrap();
    let jobs = [j.clone(), keep.clone()];
    let r = m
        .rotate_copy(
            &s,
            &jobs,
            target.path(),
            zeroize::Zeroizing::new([8; 32]),
            None,
        )
        .unwrap();
    assert_eq!(r.records, 1);
    m.rotate_copy(
        &s,
        &jobs,
        target.path(),
        zeroize::Zeroizing::new([8; 32]),
        Some(&r.review_sha256),
    )
    .unwrap();
    for (name, bytes) in &old {
        let p = candidate.path().join(name);
        std::fs::write(&p, bytes).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
    }
    assert_eq!(
        m.restore_review(&s, candidate.path()).unwrap()["blocked_count"],
        1
    );
    drop(m);
    assert!(
        MessageStore::open_sealed(target.path(), &s, zeroize::Zeroizing::new([8; 32])).is_err()
    );
    let m = MessageStore::open_sealed_with_registry(
        target.path(),
        &s,
        zeroize::Zeroizing::new([8; 32]),
        Some(registry.path()),
    )
    .unwrap();
    assert!(m.verify(&s, &keep).is_ok());
    assert!(m.publish(&s, &j, "remove", true).is_err());
}
