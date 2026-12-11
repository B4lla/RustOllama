#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_agent_core::journal::*;
use ai_agent_core::resilience::{Disposition, Next, Reconciliation, ReviewPolicy, TransientClass};
use ai_agent_core::session::{Dispatch, OutputKind, ToolOutput};
use ai_agent_core::tools::ToolKind;
use ai_agent_core::{Error, Failure, Harness, Limits, Usage};
use ai_domain::{ConversationId, EvidenceId, OwnerId, ProjectId, RunId, RunState, WorkspaceId};
use ai_tool_broker::{Decision, Policy, Rule, Scope};
use std::{cell::RefCell, io, rc::Rc};

const R: [u8; 32] = [1; 32];
const READ: &str = r#"{"tool":"read","arguments":{"path":"src/a","start_line":1,"lines":2}}"#;
#[derive(Clone, Default)]
struct Sink(Rc<RefCell<(Vec<u8>, bool)>>);
impl JournalSink for Sink {
    fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        let mut data = self.0.borrow_mut();
        if data.1 {
            return Err(io::Error::other("fixture storage failure"));
        }
        data.0.extend_from_slice(bytes);
        Ok(())
    }
}
fn identity() -> Identity {
    Identity {
        run: "run".into(),
        owner: "owner".into(),
        workspace: "workspace".into(),
        project: Some("project".into()),
        conversation: Some("chat".into()),
    }
}
fn harness() -> Harness {
    let scope = Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("workspace").unwrap(),
        project: Some(ProjectId::parse("project").unwrap()),
        conversation: Some(ConversationId::parse("chat").unwrap()),
    };
    Harness::new(
        RunId::parse("run").unwrap(),
        scope,
        R,
        Limits {
            model_steps: 30,
            tool_calls: 30,
            total_tokens: 2000,
            deadline_ms: 1000,
            repeats: 16,
        },
        [ToolKind::Read].into_iter().collect(),
        Default::default(),
        false,
    )
    .unwrap()
}
fn journal<S: JournalSink>(sink: S, threshold: u32) -> JournaledSession<S> {
    JournaledSession::new(
        harness(),
        ReviewPolicy {
            retry_budget: 8,
            cycle_repeats: 2,
            required_profiles: Default::default(),
        },
        sink,
        RetryPolicy {
            initial_ms: 10,
            max_ms: 20,
            max_consecutive: threshold,
        },
        0,
    )
    .unwrap()
}
fn prepare<S: JournalSink>(j: &mut JournaledSession<S>, now: u64) -> Policy {
    let t = j.begin_model(now, 10, 10).unwrap().turn;
    j.delta(now, t.id, 0, OutputKind::Tool, READ).unwrap();
    j.finish_model(
        now,
        t.id,
        Some(Usage {
            prompt_tokens: 10,
            output_tokens: 4,
        }),
        None,
    )
    .unwrap();
    let req = j.harness().pending().unwrap().1.clone();
    Policy::new(vec![Rule {
        scope: req.scope,
        action: req.action,
        decision: Decision::Allow,
        fingerprint: Some(req.fingerprint),
    }])
}
fn dispatch<S: JournalSink>(j: &mut JournaledSession<S>, now: u64) -> Dispatch {
    let p = prepare(j, now);
    j.authorize(now, now, &p, None).unwrap()
}
fn ev(id: &str) -> EvidenceId {
    EvidenceId::parse(id).unwrap()
}
fn inspect(s: &Sink) -> Recovery {
    recover(s.0.borrow().0.as_slice(), &identity()).unwrap()
}

#[test]
fn intent_is_written_before_dispatch_and_recovery_never_replays() {
    let s = Sink::default();
    let mut j = journal(s.clone(), 3);
    let d = dispatch(&mut j, 1);
    let r = inspect(&s);
    assert_eq!(r.last.operation, Operation::DispatchIntent);
    assert_eq!(r.last.state, State::RunningTool);
    assert_eq!(r.effective_state, State::Interrupted);
    assert!(r.requires_reconciliation);
    assert_eq!(
        r.last.uncertain.unwrap().request,
        d.binding.request_fingerprint
    );
}
#[test]
fn failure_to_persist_dispatch_poisoned_without_returning_arguments() {
    let s = Sink::default();
    let mut j = journal(s.clone(), 3);
    let p = prepare(&mut j, 1);
    s.0.borrow_mut().1 = true;
    assert!(matches!(
        j.authorize(1, 1, &p, None),
        Err(JournalError::Io(_))
    ));
    assert!(j.poisoned());
    assert_eq!(j.harness().state(), RunState::Interrupted);
    assert!(matches!(
        j.begin_model(2, 10, 10),
        Err(JournalError::Poisoned)
    ));
    assert_eq!(inspect(&s).last.state, State::ToolRequest);
}
#[test]
fn failed_receipt_commit_keeps_prior_intent_uncertain_on_disk() {
    let s = Sink::default();
    let mut j = journal(s.clone(), 3);
    let d = dispatch(&mut j, 1);
    s.0.borrow_mut().1 = true;
    assert!(matches!(
        j.complete_tool(
            2,
            d.binding,
            R,
            ev("e"),
            ToolOutput::Read(b"secret-result".to_vec())
        ),
        Err(JournalError::Io(_))
    ));
    assert!(j.poisoned());
    assert!(inspect(&s).requires_reconciliation);
}
#[test]
fn receipt_metadata_excludes_raw_results_and_model_arguments() {
    let s = Sink::default();
    let mut j = journal(s.clone(), 3);
    let d = dispatch(&mut j, 1);
    assert_eq!(
        j.complete_tool(
            2,
            d.binding,
            R,
            ev("e"),
            ToolOutput::Read(b"secret-result".to_vec())
        )
        .unwrap(),
        Next::Continue
    );
    let r = inspect(&s);
    let receipt = r.last.receipt.unwrap();
    assert_eq!(receipt.bytes, vec![13]);
    assert_eq!(receipt.evidence, "e");
    assert!(!r.requires_reconciliation);
    let raw = String::from_utf8(s.0.borrow().0.clone()).unwrap();
    assert!(!raw.contains("secret-result"));
    assert!(!raw.contains("src/a"));
    j.begin_model(3, 10, 10).unwrap();
    let r = inspect(&s);
    assert!(!r.usage_known);
    assert!(r.last.model_in_flight);
}
#[test]
fn bounded_backoff_and_circuit_do_not_replay() {
    let s = Sink::default();
    let mut j = journal(s.clone(), 3);
    let transient = || ToolOutput::TransientNoEffect(TransientClass::Busy);
    let d = dispatch(&mut j, 1);
    assert_eq!(
        j.complete_tool(2, d.binding, R, ev("e1"), transient())
            .unwrap(),
        Next::ReplanRead
    );
    assert_eq!(j.retry_at_ms(), Some(12));
    assert!(matches!(
        j.begin_model(11, 10, 10),
        Err(JournalError::Backoff { until_ms: 12 })
    ));
    let d = dispatch(&mut j, 12);
    j.complete_tool(13, d.binding, R, ev("e2"), transient())
        .unwrap();
    assert_eq!(j.retry_at_ms(), Some(33));
    // The existing harness independently caps identical read retries at two.
    let d = dispatch(&mut j, 33);
    assert!(matches!(
        j.complete_tool(34, d.binding, R, ev("e3"), transient()),
        Err(JournalError::Harness(Error::Terminal(Failure::ToolFailed)))
    ));
    assert_eq!(inspect(&s).effective_state, State::Failed);
    assert!(!inspect(&s).requires_reconciliation);
}
#[test]
fn circuit_can_stop_before_retry_budget_and_deadline_still_applies() {
    let s = Sink::default();
    let mut j = journal(s.clone(), 1);
    let d = dispatch(&mut j, 1);
    assert!(matches!(
        j.complete_tool(
            2,
            d.binding,
            R,
            ev("e"),
            ToolOutput::TransientNoEffect(TransientClass::Busy)
        ),
        Err(JournalError::Harness(Error::Terminal(Failure::ToolFailed)))
    ));
    assert!(!inspect(&s).requires_reconciliation);
    let s = Sink::default();
    let mut j = journal(s.clone(), 3);
    let d = dispatch(&mut j, 990);
    j.complete_tool(
        995,
        d.binding,
        R,
        ev("e"),
        ToolOutput::TransientNoEffect(TransientClass::Busy),
    )
    .unwrap();
    assert!(matches!(
        j.begin_model(1000, 10, 10),
        Err(JournalError::Harness(Error::Terminal(Failure::Deadline)))
    ));
    assert_eq!(inspect(&s).effective_state, State::Failed);
}
#[test]
fn reconciliation_is_recorded_without_reopening() {
    let s = Sink::default();
    let mut j = journal(s.clone(), 3);
    let d = dispatch(&mut j, 1);
    j.cancel(2).unwrap();
    assert!(inspect(&s).requires_reconciliation);
    j.reconcile_terminal(
        Reconciliation {
            binding: d.binding,
            disposition: Disposition::ConfirmedNoEffect,
            evidence: ev("checked"),
            observed_revision: R,
        },
        true,
    )
    .unwrap();
    let r = inspect(&s);
    assert_eq!(r.effective_state, State::Cancelled);
    assert_eq!(r.last.resolution.unwrap().disposition, "no_effect");
    assert!(!r.requires_reconciliation);
}
#[test]
fn wrong_identity_corruption_and_truncated_tail_fail_closed() {
    let s = Sink::default();
    let mut j = journal(s.clone(), 3);
    dispatch(&mut j, 1);
    let raw = s.0.borrow().0.clone();
    let mut wrong = identity();
    wrong.owner = "other".into();
    assert!(matches!(
        recover(raw.as_slice(), &wrong),
        Err(JournalError::Integrity)
    ));
    assert!(matches!(
        recover(&raw[..raw.len() - 1], &identity()),
        Err(JournalError::Integrity)
    ));
    let mut corrupted = raw.clone();
    corrupted[1] = b'!';
    assert!(matches!(
        recover(corrupted.as_slice(), &identity()),
        Err(JournalError::Integrity)
    ));
    let first = raw.iter().position(|b| *b == b'\n').unwrap() + 1;
    assert!(matches!(
        recover(&raw[first..], &identity()),
        Err(JournalError::Integrity)
    ));
}
#[test]
fn real_file_sink_exclusive_creation_and_metadata_recovery() {
    let path = std::env::temp_dir().join(
        format!(
            "rustollama-f06-journal-{}-{:?}.jsonl",
            std::process::id(),
            std::thread::current().id()
        )
        .replace(['(', ')'], ""),
    );
    let file = FileJournal::create(&path).unwrap();
    assert!(FileJournal::create(&path).is_err());
    let mut j = journal(file, 3);
    dispatch(&mut j, 1);
    j.interrupt(2).unwrap();
    drop(j);
    let r = recover(std::fs::File::open(&path).unwrap(), &identity()).unwrap();
    assert_eq!(r.effective_state, State::Interrupted);
    assert!(r.requires_reconciliation);
    std::fs::remove_file(path).unwrap();
}

#[cfg(feature = "agent-history-lab")]
mod history_tests {
    use super::*;
    use ai_agent_core::history_projection::{self as history, Error as ProjectionError};
    use ai_domain::{CorrelationId, Origin, RunEvent, RunEventInput, SessionId, Version};
    use ai_persistence::Instance;

    fn queued() -> RunEvent {
        RunEvent::new(RunEventInput {
            owner: OwnerId::parse("owner").unwrap(),
            run: RunId::parse("run").unwrap(),
            correlation: CorrelationId::parse("corr").unwrap(),
            created_ms: 102,
            timestamp_ms: 103,
            sequence: 1,
            version: Version::V1,
            origin: Origin::Local,
            state: RunState::Queued,
        })
        .unwrap()
    }
    fn closed_journal() -> Vec<u8> {
        let s = Sink::default();
        let mut j = journal(s.clone(), 3);
        let d = dispatch(&mut j, 1);
        j.complete_tool(
            2,
            d.binding,
            R,
            ev("read"),
            ToolOutput::Read(b"actual".to_vec()),
        )
        .unwrap();
        j.cancel(3).unwrap();
        let bytes = s.0.borrow().0.clone();
        bytes
    }
    async fn database() -> (tempfile::TempDir, Instance, SessionId) {
        let dir = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let mut db = Instance::initialize(dir.path()).await.unwrap();
        db.bind_local_owner(42, &OwnerId::parse("owner").unwrap())
            .await
            .unwrap();
        let w = WorkspaceId::parse("workspace").unwrap();
        let p = ProjectId::parse("project").unwrap();
        let chat = ConversationId::parse("chat").unwrap();
        let session = SessionId::parse("session").unwrap();
        db.create_workspace(42, &w).await.unwrap();
        db.create_project(42, &p, &w).await.unwrap();
        db.create_conversation(42, &chat, 100).await.unwrap();
        db.bind_conversation_project(42, &chat, &p).await.unwrap();
        db.create_session(42, &session, &chat, 101).await.unwrap();
        db.append_session_start(42, &session, &queued())
            .await
            .unwrap();
        (dir, db, session)
    }
    #[test]
    fn projection_rejects_live_journal_wrong_identity_and_clock() {
        let s = Sink::default();
        let mut j = journal(s.clone(), 3);
        dispatch(&mut j, 1);
        assert!(matches!(
            history::preview(s.0.borrow().0.as_slice(), &identity(), &queued(), 104),
            Err(ProjectionError::NonTerminal)
        ));
        let bytes = closed_journal();
        let mut wrong = identity();
        wrong.owner = "other".into();
        assert!(matches!(
            history::preview(bytes.as_slice(), &wrong, &queued(), 104),
            Err(ProjectionError::Identity)
        ));
        assert!(matches!(
            history::preview(bytes.as_slice(), &identity(), &queued(), 100),
            Err(ProjectionError::Clock)
        ));
        assert!(history::preview(&bytes[..bytes.len() - 1], &identity(), &queued(), 104).is_err());
    }
    #[test]
    fn projection_keeps_pending_effect_uncertainty() {
        let s = Sink::default();
        let mut j = journal(s.clone(), 3);
        dispatch(&mut j, 1);
        j.interrupt(2).unwrap();
        let r = history::preview(s.0.borrow().0.as_slice(), &identity(), &queued(), 104).unwrap();
        assert!(r.requires_reconciliation);
        assert_eq!(r.events.last().unwrap().state(), RunState::Interrupted);
        assert_eq!(r.receipt_count, 0);
    }
    #[tokio::test]
    async fn terminal_history_import_is_atomic_idempotent_and_durable() {
        let (dir, mut db, session) = database().await;
        let bytes = closed_journal();
        let first = history::import(
            &mut db,
            42,
            &session,
            bytes.as_slice(),
            &identity(),
            &queued(),
            104,
        )
        .await
        .unwrap();
        assert_eq!(first.appended, first.event_count - 1);
        assert_eq!(first.receipt_count, 1);
        assert_eq!(first.confirmed_tokens, 14);
        assert!(!first.requires_reconciliation);
        let repeated = history::import(
            &mut db,
            42,
            &session,
            bytes.as_slice(),
            &identity(),
            &queued(),
            104,
        )
        .await
        .unwrap();
        assert_eq!(repeated.appended, 0);
        db.close().await;
        let db = Instance::open(dir.path()).await.unwrap();
        let events = db
            .events_after(queued().owner(), queued().run(), 0, 1024)
            .await
            .unwrap();
        let states: Vec<_> = events.iter().map(|r| r.event.state()).collect();
        assert_eq!(
            states,
            vec![
                RunState::Queued,
                RunState::Model,
                RunState::ToolRequest,
                RunState::RunningTool,
                RunState::Model,
                RunState::Cancelled
            ]
        );
        db.close().await;
        Instance::check(dir.path()).await.unwrap();
    }
    #[tokio::test]
    async fn wrong_principal_session_or_project_never_appends() {
        let (_dir, mut db, session) = database().await;
        let bytes = closed_journal();
        assert!(
            history::import(
                &mut db,
                43,
                &session,
                bytes.as_slice(),
                &identity(),
                &queued(),
                104
            )
            .await
            .is_err()
        );
        assert!(
            history::import(
                &mut db,
                42,
                &SessionId::parse("other").unwrap(),
                bytes.as_slice(),
                &identity(),
                &queued(),
                104
            )
            .await
            .is_err()
        );
        let s = Sink::default();
        let scope = Scope {
            owner: OwnerId::parse("owner").unwrap(),
            workspace: WorkspaceId::parse("workspace").unwrap(),
            project: Some(ProjectId::parse("other").unwrap()),
            conversation: Some(ConversationId::parse("chat").unwrap()),
        };
        let h = Harness::new(
            RunId::parse("run").unwrap(),
            scope,
            R,
            Limits {
                model_steps: 30,
                tool_calls: 30,
                total_tokens: 2000,
                deadline_ms: 1000,
                repeats: 16,
            },
            [ToolKind::Read].into_iter().collect(),
            Default::default(),
            false,
        )
        .unwrap();
        // Construct another actual journal with a different project, not
        // a forged Recovery or modified checksum.
        let mut j = JournaledSession::new(
            h,
            ReviewPolicy {
                retry_budget: 2,
                cycle_repeats: 2,
                required_profiles: Default::default(),
            },
            s.clone(),
            RetryPolicy {
                initial_ms: 10,
                max_ms: 20,
                max_consecutive: 3,
            },
            0,
        )
        .unwrap();
        j.cancel(1).unwrap();
        let mut wrong = identity();
        wrong.project = Some("other".into());
        let other = s.0.borrow().0.clone();
        assert!(
            history::import(
                &mut db,
                42,
                &session,
                other.as_slice(),
                &wrong,
                &queued(),
                104
            )
            .await
            .is_err()
        );
        assert_eq!(
            db.events_after(queued().owner(), queued().run(), 0, 10)
                .await
                .unwrap()
                .len(),
            1
        );
    }
    #[tokio::test]
    async fn conflicting_existing_prefix_never_overwrites_or_partially_imports() {
        let (_dir, mut db, session) = database().await;
        let bytes = closed_journal();
        let conflict = RunEvent::new(RunEventInput {
            owner: queued().owner().clone(),
            run: queued().run().clone(),
            correlation: queued().correlation().clone(),
            created_ms: 102,
            timestamp_ms: 104,
            sequence: 2,
            version: Version::V1,
            origin: Origin::Local,
            state: RunState::Preparing,
        })
        .unwrap();
        db.append_event(&conflict).await.unwrap();
        assert!(
            history::import(
                &mut db,
                42,
                &session,
                bytes.as_slice(),
                &identity(),
                &queued(),
                104
            )
            .await
            .is_err()
        );
        let rows = db
            .events_after(queued().owner(), queued().run(), 0, 10)
            .await
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].event, conflict);
    }
    #[tokio::test]
    async fn exact_prefix_extends_and_later_conflicting_history_is_rejected() {
        let (_dir, mut db, session) = database().await;
        let bytes = closed_journal();
        let preview = history::preview(bytes.as_slice(), &identity(), &queued(), 104).unwrap();
        db.append_event(&preview.events[1]).await.unwrap();
        let imported = history::import(
            &mut db,
            42,
            &session,
            bytes.as_slice(),
            &identity(),
            &queued(),
            104,
        )
        .await
        .unwrap();
        assert_eq!(imported.appended, preview.events.len() - 2);
        // Same journal with a different UTC anchor is not an exact replay.
        assert!(
            history::import(
                &mut db,
                42,
                &session,
                bytes.as_slice(),
                &identity(),
                &queued(),
                105
            )
            .await
            .is_err()
        );
    }
}

// Deliberately re-encode a *valid* checksum chain after corrupting semantic
// metadata. These tests distinguish structural integrity from authenticity.
fn rechain(records: &[Record]) -> Vec<u8> {
    let mut previous = [0; 32];
    let mut bytes = Vec::new();
    for record in records {
        let mut payload = previous.to_vec();
        payload.extend(serde_json::to_vec(record).unwrap());
        let hash = ai_agent_core::tools::digest(&payload);
        bytes.extend(
            serde_json::to_vec(&serde_json::json!({
                "previous":previous,"record":record,"checksum":hash
            }))
            .unwrap(),
        );
        bytes.push(b'\n');
        previous = hash;
    }
    bytes
}
fn two_receipts() -> Vec<Record> {
    let s = Sink::default();
    let mut j = journal(s.clone(), 3);
    for (n, result) in [(1, b"first".as_slice()), (3, b"second".as_slice())] {
        let d = dispatch(&mut j, n);
        j.complete_tool(
            n + 1,
            d.binding,
            R,
            ev(if n == 1 { "e1" } else { "e2" }),
            ToolOutput::Read(result.to_vec()),
        )
        .unwrap();
    }
    j.cancel(5).unwrap();
    inspect(&s).records
}
#[test]
fn checksum_valid_but_impossible_transition_is_rejected() {
    let mut records = two_receipts();
    let intent = records
        .iter_mut()
        .find(|r| r.operation == Operation::DispatchIntent)
        .unwrap();
    intent.operation = Operation::Pause;
    assert!(matches!(
        recover(rechain(&records).as_slice(), &identity()),
        Err(JournalError::Integrity)
    ));
}
#[test]
fn checksum_valid_receipt_wrong_binding_is_rejected() {
    let mut records = two_receipts();
    let receipt = records.iter_mut().find_map(|r| r.receipt.as_mut()).unwrap();
    receipt.binding.request = [99; 32];
    assert!(matches!(
        recover(rechain(&records).as_slice(), &identity()),
        Err(JournalError::Integrity)
    ));
}
#[test]
fn duplicate_evidence_and_unbounded_artifact_are_rejected() {
    for case in 0..2 {
        let mut records = two_receipts();
        let receipt = records
            .iter_mut()
            .filter_map(|r| r.receipt.as_mut())
            .last()
            .unwrap();
        if case == 0 {
            receipt.evidence = "e1".into();
        } else {
            receipt.bytes[0] = ai_agent_core::resilience::MAX_ARTIFACT_BYTES + 1;
        }
        assert!(matches!(
            recover(rechain(&records).as_slice(), &identity()),
            Err(JournalError::Integrity)
        ));
    }
}
#[test]
fn checksum_valid_but_missing_terminal_uncertainty_is_rejected() {
    let s = Sink::default();
    let mut j = journal(s.clone(), 3);
    dispatch(&mut j, 1);
    j.interrupt(2).unwrap();
    let mut records = inspect(&s).records;
    records.last_mut().unwrap().uncertain = None;
    assert!(matches!(
        recover(rechain(&records).as_slice(), &identity()),
        Err(JournalError::Integrity)
    ));
}
#[test]
fn checksum_valid_exact_history_and_reconciled_intent_still_recover() {
    let records = two_receipts();
    assert_eq!(
        recover(rechain(&records).as_slice(), &identity())
            .unwrap()
            .effective_state,
        State::Cancelled
    );
    let s = Sink::default();
    let mut j = journal(s.clone(), 3);
    let d = dispatch(&mut j, 1);
    j.cancel(2).unwrap();
    j.reconcile_terminal(
        Reconciliation {
            binding: d.binding.clone(),
            disposition: Disposition::StillUnknown,
            evidence: ev("unknown"),
            observed_revision: R,
        },
        true,
    )
    .unwrap();
    j.reconcile_terminal(
        Reconciliation {
            binding: d.binding.clone(),
            disposition: Disposition::ConfirmedNoEffect,
            evidence: ev("confirmed"),
            observed_revision: R,
        },
        true,
    )
    .unwrap();
    let r = inspect(&s);
    assert!(!r.requires_reconciliation);
    assert_eq!(r.effective_state, State::Cancelled);
}

fn completed_report() -> (Sink, ai_agent_core::final_report::Report) {
    use ai_agent_core::resilience::{Claim, ClaimKind, FinalReview};
    let s = Sink::default();
    let mut j = journal(s.clone(), 3);
    let d = dispatch(&mut j, 1);
    j.complete_tool(
        2,
        d.binding,
        R,
        ev("read"),
        ToolOutput::Read(b"actual secret bytes".to_vec()),
    )
    .unwrap();
    let turn = j.begin_model(3, 10, 10).unwrap().turn;
    let text = "évidence";
    j.delta(3, turn.id, 0, OutputKind::Final, text).unwrap();
    let review = FinalReview {
        text_sha256: ai_agent_core::tools::digest(text.as_bytes()),
        revision: R,
        claims: vec![Claim {
            start: 0,
            end: text.len(),
            kind: ClaimKind::Fact,
            evidence: vec![ev("read")],
        }],
    };
    j.finish_model(
        4,
        turn.id,
        Some(Usage {
            prompt_tokens: 10,
            output_tokens: 4,
        }),
        Some(&review),
    )
    .unwrap();
    (s, j.final_report().unwrap())
}

#[test]
fn final_report_commits_review_and_receipts_without_raw_payload() {
    let (s, report) = completed_report();
    let bytes = report.encode().unwrap();
    let recovery = inspect(&s);
    assert_eq!(
        recovery.last.final_report_hash,
        Some(report.fingerprint().unwrap())
    );
    let verified = ai_agent_core::final_report::verify(
        s.0.borrow().0.as_slice(),
        &identity(),
        bytes.as_slice(),
        "évidence",
    )
    .unwrap();
    assert_eq!(verified, report);
    assert_eq!(report.receipts.len(), 1);
    assert_eq!(report.confirmed_tokens, 28);
    assert!(!String::from_utf8_lossy(&bytes).contains("actual secret bytes"));
}

#[test]
fn final_report_rejects_modified_claims_receipts_text_and_scope() {
    use ai_agent_core::final_report::{Kind, verify};
    let (s, report) = completed_report();
    let raw = s.0.borrow();
    for case in 0..3 {
        let mut changed = report.clone();
        match case {
            0 => changed.claims[0].kind = Kind::Proposal,
            1 => changed.receipts[0].hashes[0] = [9; 32],
            _ => changed.claims[0].start = 1,
        }
        assert!(
            verify(
                raw.0.as_slice(),
                &identity(),
                changed.encode().unwrap().as_slice(),
                "évidence"
            )
            .is_err()
        );
    }
    let bytes = report.encode().unwrap();
    assert!(verify(raw.0.as_slice(), &identity(), bytes.as_slice(), "different").is_err());
    let mut wrong = identity();
    wrong.workspace = "other".into();
    assert!(verify(raw.0.as_slice(), &wrong, bytes.as_slice(), "évidence").is_err());
}

#[test]
fn legacy_journal_remains_readable_but_has_no_report_commitment() {
    let (s, report) = completed_report();
    let mut records = inspect(&s).records;
    records.last_mut().unwrap().final_report_hash = None;
    let legacy = rechain(&records);
    assert_eq!(
        recover(legacy.as_slice(), &identity())
            .unwrap()
            .effective_state,
        State::Completed
    );
    assert!(
        ai_agent_core::final_report::verify(
            legacy.as_slice(),
            &identity(),
            report.encode().unwrap().as_slice(),
            "évidence"
        )
        .is_err()
    );
}

#[test]
fn incomplete_or_failed_final_append_never_publishes_report() {
    use ai_agent_core::resilience::{Claim, ClaimKind, FinalReview};
    let s = Sink::default();
    let mut j = journal(s.clone(), 3);
    assert!(j.final_report().is_err());
    let turn = j.begin_model(1, 10, 10).unwrap().turn;
    j.delta(1, turn.id, 0, OutputKind::Final, "proposal")
        .unwrap();
    let review = FinalReview {
        text_sha256: ai_agent_core::tools::digest(b"proposal"),
        revision: R,
        claims: vec![Claim {
            start: 0,
            end: 8,
            kind: ClaimKind::Proposal,
            evidence: vec![],
        }],
    };
    s.0.borrow_mut().1 = true;
    assert!(
        j.finish_model(
            2,
            turn.id,
            Some(Usage {
                prompt_tokens: 10,
                output_tokens: 4,
            }),
            Some(&review),
        )
        .is_err()
    );
    assert!(j.poisoned());
    assert!(j.final_report().is_err());
}
