use ai_persistence::{MAX_ROTATION_BYTES, RotationError, preview_lab_rotation};
use serde_json::{Value, json};
use std::error::Error;

const DAY: u64 = 86_400_000;
// Day 31 is Sunday, 1970-02-01; previous Mondays: 25, 18, 11, 4.
fn entry(id: &str, day: u64, offset: u64, verified: bool, protected: bool) -> Value {
    json!({"id":id,"completed_ms":day*DAY+offset,"claimed_verified":verified,"protected":protected})
}
fn inventory(entries: Vec<Value>, complete: bool) -> Value {
    json!({"version":1,"as_of_ms":31*DAY+100,"inventory_complete":complete,"entries":entries})
}
fn full() -> Vec<Value> {
    let mut entries = (25..=31)
        .map(|day| entry(&format!("daily-{day}"), day, 0, true, false))
        .collect::<Vec<_>>();
    entries.extend([
        entry("week-2", 24, 0, true, false),
        entry("week-3", 17, 0, true, false),
        entry("week-4", 10, 0, true, false),
        entry("old", 0, 0, true, false),
        entry("protected", 0, 1, true, true),
        entry("duplicate-day", 31, 0, true, false),
    ]);
    entries
}
#[test]
fn union_of_daily_weekly_and_protected_is_deterministic() -> Result<(), Box<dyn Error>> {
    let entries = full();
    let report = preview_lab_rotation(&serde_json::to_vec(&inventory(entries.clone(), true))?)?;
    let reversed = preview_lab_rotation(&serde_json::to_vec(&inventory(
        entries.into_iter().rev().collect(),
        true,
    ))?)?;
    assert_eq!(report, reversed);
    assert_eq!((report.daily_covered, report.weekly_covered), (7, 4));
    assert!(report.coverage_complete);
    assert!(!report.deletion_authorized());
    assert_eq!(
        report
            .entries
            .iter()
            .filter(|row| row.review_candidate)
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        vec!["duplicate-day", "old"]
    );
    assert!(
        report
            .entries
            .iter()
            .any(|row| row.id == "daily-31" && row.daily && row.weekly)
    );
    Ok(())
}
#[test]
fn incomplete_missing_or_unverified_inventory_suppresses_review() -> Result<(), Box<dyn Error>> {
    let mut missing = full();
    missing.retain(|row| row["id"] != "daily-27");
    let mut unverified = full();
    unverified.push(entry("uncertain", 31, 1, false, false));
    for input in [
        inventory(full(), false),
        inventory(missing, true),
        inventory(unverified, true),
        inventory(vec![], true),
    ] {
        let report = preview_lab_rotation(&serde_json::to_vec(&input)?)?;
        assert!(!report.coverage_complete);
        assert!(report.entries.iter().all(|row| !row.review_candidate));
        assert!(!report.deletion_authorized());
    }
    Ok(())
}
#[test]
fn strict_encoding_identity_time_and_bounds() -> Result<(), Box<dyn Error>> {
    for (input, error) in [
        (
            inventory(
                vec![
                    entry("same", 1, 0, true, false),
                    entry("same", 2, 0, true, false),
                ],
                true,
            ),
            RotationError::Duplicate,
        ),
        (
            inventory(vec![entry("../file", 1, 0, true, false)], true),
            RotationError::InvalidId,
        ),
        (
            inventory(vec![entry("future", 32, 0, true, false)], true),
            RotationError::Future,
        ),
        (
            json!({"version":2,"as_of_ms":0,"inventory_complete":true,"entries":[]}),
            RotationError::Version,
        ),
        (
            json!({"version":1,"as_of_ms":0,"inventory_complete":true,"entries":[],"secret":"not allowed"}),
            RotationError::Encoding,
        ),
        (
            json!({"version":1,"as_of_ms":0,"inventory_complete":true,"entries":[["id",0,true,false]]}),
            RotationError::Encoding,
        ),
    ] {
        assert_eq!(
            preview_lab_rotation(&serde_json::to_vec(&input)?),
            Err(error)
        );
    }
    assert_eq!(
        preview_lab_rotation(
            br#"{"version":1,"version":1,"as_of_ms":0,"inventory_complete":true,"entries":[]}"#
        ),
        Err(RotationError::Encoding)
    );
    assert_eq!(
        preview_lab_rotation(&vec![0; MAX_ROTATION_BYTES + 1]),
        Err(RotationError::Limit)
    );
    Ok(())
}
