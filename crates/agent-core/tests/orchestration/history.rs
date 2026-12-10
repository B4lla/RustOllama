use super::*;
use o::history::Outcome;

#[test]
fn archive_waits_for_release_and_review_and_then_seals_the_run() {
    let mut coordinator = coordinator();
    assert!(matches!(
        coordinator.seal_history(&scope(), &parent()),
        Err(o::Error::Busy)
    ));
    submit(&mut coordinator, vec![task("a", &[]), task("b", &[])]);
    assert!(matches!(
        coordinator.seal_history(&scope(), &parent()),
        Err(o::Error::Busy)
    ));
    let first = start(
        &mut coordinator,
        "a",
        &candidate(1, 1, o::Location::Remote, 5),
        10,
    );
    let second = start(
        &mut coordinator,
        "b",
        &candidate(2, 2, o::Location::Remote, 5),
        11,
    );
    coordinator.lost(&scope(), &parent(), &first).unwrap();
    coordinator
        .report(&scope(), &parent(), release(&second, "b"), report("b"))
        .unwrap();
    assert!(matches!(
        coordinator.seal_history(&scope(), &parent()),
        Err(o::Error::Busy)
    ));
    coordinator
        .confirm_stop(
            &scope(),
            &parent(),
            release(&first, "a"),
            d::Completion::Failed,
        )
        .unwrap();
    assert!(matches!(
        coordinator.seal_history(&scope(), &parent()),
        Err(o::Error::Busy)
    ));
    coordinator
        .review(&scope(), &parent(), review("b"), true)
        .unwrap();
    let captured = coordinator.seal_history(&scope(), &parent()).unwrap();
    let rows = captured.history().tasks();
    assert_eq!(rows[0].outcome, Outcome::Failed);
    assert_eq!(rows[0].reported_tokens, None);
    assert_eq!(rows[1].outcome, Outcome::Accepted);
    assert_eq!(rows[1].reported_tokens, Some(8));
    assert_eq!(rows[1].result_evidence.as_deref(), Some("result-b"));
    assert_eq!(
        captured.history(),
        coordinator
            .seal_history(&scope(), &parent())
            .unwrap()
            .history()
    );
    assert_eq!(
        coordinator.submit_batch(&scope(), &parent(), vec![task("later", &[])]),
        Err(o::Error::Dag(d::Error::State))
    );
    let encoded = serde_json::to_string(captured.history()).unwrap();
    assert!(!encoded.contains("untrusted fixture"));
    assert!(!encoded.contains("reservation-"));
    assert!(!encoded.contains("worker-"));
    let other = Scope {
        owner: OwnerId::parse("different").unwrap(),
        ..scope()
    };
    assert!(captured.history().validate_for(&other).is_err());
    let wrong = encoded.replace("\"reported_tokens\":8", "\"reported_tokens\":999");
    let wrong: o::history::RunHistory = serde_json::from_str(&wrong).unwrap();
    assert_eq!(wrong.validate_for(&scope()), Err(o::Error::Invalid));
}
