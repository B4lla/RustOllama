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
    #[cfg(feature = "f24-distributed-recovery")]
    {
        match db.audit_f24_distributed_startup(uid, boot).await {
            Ok(audit) => {
                eprintln!(
                    "F24 disabled: records_clear={} unresolved_admissions={} unresolved_trials={} physical_attempts={} bound_pending={} bound_released={} missing_binding={} orphan_pending={} unknown_scope={} other_pending={} other_trials={}",
                    audit.records_clear(), audit.metadata.unresolved_admissions,
                    audit.metadata.unresolved_trials, audit.physical_attempts, audit.bound_pending,
                    audit.bound_released, audit.missing_binding, audit.orphan_pending,
                    audit.unknown_scope, audit.other_pending, audit.other_trials,
                );
                if audit.records_clear() {
                    // Exercise the non-mutating live gate with the same boot;
                    // still diagnostics only, no physical authority installed.
                    match db.audit_f24_distributed_live(uid, boot).await {
                        Ok(live) => eprintln!("F24 disabled: live_records_clear={}", live.records_clear()),
                        Err(_) => eprintln!("F24 disabled: live recovery barrier unavailable"),
                    }
                }
            },
            Err(_) => eprintln!("F24 disabled: joint SQL/F20 recovery audit unavailable or inconsistent"),
        }
    }
    #[cfg(not(feature = "f24-distributed-recovery"))]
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
            if report.metadata_clear() {
                match db.inspect_f24_metadata(uid, boot).await {
                    Ok(live) => eprintln!("F24 disabled: live_metadata_clear={}", live.metadata_clear()),
                    Err(_) => eprintln!("F24 disabled: live metadata barrier unavailable"),
                }
            }
        }
        Err(_) => eprintln!("F24 disabled: metadata recovery unavailable or incomplete"),
    }
}
