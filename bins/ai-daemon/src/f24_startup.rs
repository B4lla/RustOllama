//! Optional F24 metadata startup recovery; no execution or UI/IPC surface.
use ai_persistence::Instance;

pub async fn recover(db: &mut Instance) {
    let Ok(uid) = ai_ipc::linux::local_uid() else {
        eprintln!("F24 disabled: local principal unavailable");
        return;
    };
    let mut boot = [0u8; 32];
    if getrandom::fill(&mut boot).is_err() || boot == [0; 32] {
        eprintln!("F24 disabled: boot identity unavailable");
        return;
    }
    match db.recover_f24_metadata(uid, boot).await {
        Ok(report) => {
            // Metadata recovery is necessary but never sufficient for launch.
            // Runtime authority remains disabled until physical reconciliation.
            eprintln!(
                "F24 disabled: metadata_clear={} unresolved_admissions={} unresolved_trials={} legacy_admissions={}",
                report.metadata_clear(),
                report.unresolved_admissions,
                report.unresolved_trials,
                report.legacy_admissions
            );
        }
        Err(_) => eprintln!("F24 disabled: metadata recovery unavailable or incomplete"),
    }
}
