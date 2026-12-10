//! Explicit trusted-local CAS operations. No product auth, automatic deletion,
//! network, provider calls, runtime activation or silent overwrite.
use ai_model_store::shared::{
    Limits, Namespace, Operation, OperationKind, Payload, RefKey, Scope, SharedCas,
};
use std::{error::Error, path::Path, process::ExitCode};

const HELP:&str="Shared CAS laboratory (existing private roots, explicit commands)
shared-cas-probe init ROOT --confirm-private
shared-cas-probe inventory ROOT
shared-cas-probe quota ROOT CANDIDATE_BYTES MAX_BLOB MAX_LIBRARY FREE_MARGIN
shared-cas-probe preview ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- NAMESPACE ID FILE MAX_BLOB
shared-cas-probe import ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- NAMESPACE ID FILE MAX_BLOB MAX_LIBRARY FREE_MARGIN REVIEW_SHA CREATED_MS --confirm
shared-cas-probe export ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- NAMESPACE ID FILE SHA256 BYTES MAX_BYTES FREE_MARGIN --confirm
shared-cas-probe list ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- NAMESPACE LIMIT AFTER|- live|all
shared-cas-probe retire ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- NAMESPACE ID SHA256 BYTES NOW_MS --confirm-retire
shared-cas-probe cleanup-mark ROOT NOW_MS
shared-cas-probe cleanup-prepare ROOT NOW_MS PLAN_SHA BLOB_SHA OPERATION_ID orphan|retired --confirm-prepare
shared-cas-probe recovery-list ROOT LIMIT AFTER|- pending|all
shared-cas-probe recovery-review ROOT OPERATION_ID
shared-cas-probe recovery-apply ROOT OPERATION_ID REVIEW_SHA NOW_MS quarantine|restore|cancel --confirm-action
shared-cas-probe recovery-apply ROOT OPERATION_ID REVIEW_SHA NOW_MS purge --confirm-purge
Namespaces: model, attachment, revision, artifact. Generic model bytes are not a validated model catalogue entry.
No existing output is overwritten; source files are retained. Quota is logical, not physical reservation.
";
type Result<T> = std::result::Result<T, Box<dyn Error>>;
fn opt(s: &str) -> Option<String> {
    if s == "-" { None } else { Some(s.into()) }
}
fn namespace(s: &str) -> Result<Namespace> {
    match s {
        "model" => Ok(Namespace::Model),
        "attachment" => Ok(Namespace::Attachment),
        "revision" => Ok(Namespace::Revision),
        "artifact" => Ok(Namespace::Artifact),
        _ => Err("invalid namespace".into()),
    }
}
fn scope(a: &[String]) -> Result<Scope> {
    let [o, w, p, c] = a else {
        return Err("invalid scope".into());
    };
    Ok(Scope {
        owner: o.clone(),
        workspace: w.clone(),
        project: opt(p),
        conversation: opt(c),
    })
}
fn key(ns: &str, id: &str) -> Result<RefKey> {
    Ok(RefKey {
        namespace: namespace(ns)?,
        id: id.into(),
    })
}
fn caps(a: &[String]) -> Result<Limits> {
    let [b, l, m] = a else {
        return Err("invalid limits".into());
    };
    Ok(Limits {
        max_blob_bytes: b.parse()?,
        max_library_bytes: l.parse()?,
        free_margin_bytes: m.parse()?,
    })
}
fn output<T: serde::Serialize>(v: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}
fn operation_digest(o: &Operation) -> Result<String> {
    use sha2::{Digest, Sha256};
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(
            "rustollama-cas-recovery-review-v1",
            o
        ))?)
    ))
}
fn sha(s: &str) -> Result<()> {
    if s.len() != 64
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("invalid SHA-256".into());
    }
    Ok(())
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecoveryAction {
    Quarantine,
    Restore,
    Cancel,
    Purge,
}
fn recovery_action(action: &str, confirm: &str) -> Result<RecoveryAction> {
    match (action, confirm) {
        ("quarantine", "--confirm-action") => Ok(RecoveryAction::Quarantine),
        ("restore", "--confirm-action") => Ok(RecoveryAction::Restore),
        ("cancel", "--confirm-action") => Ok(RecoveryAction::Cancel),
        // Separate explicit acknowledgement of irreversible unlink.
        ("purge", "--confirm-purge") => Ok(RecoveryAction::Purge),
        _ => Err("action or confirmation rejected".into()),
    }
}
async fn apply_recovery(
    s: &mut SharedCas,
    o: &Operation,
    at: u64,
    action: RecoveryAction,
) -> Result<Operation> {
    use OperationKind::*;
    use RecoveryAction::*;
    let result = match (o.kind, action) {
        (Orphan, Quarantine) => s.quarantine_orphan(o, at, true).await?,
        (Retired, Quarantine) => s.quarantine_retired(o, at, true).await?,
        (Orphan, Restore) => s.restore_orphan(o, at, true).await?,
        (Retired, Restore) => s.restore_retired(o, at, true).await?,
        (Orphan, Purge) => s.purge_orphan(o, at, true).await?,
        (Retired, Purge) => s.purge_retired(o, at, true).await?,
        (Orphan | Retired, Cancel) => s.cancel_recovery(o, at, true).await?,
        (Repair, _) => return Err("repair operation requires its own consumer".into()),
    };
    Ok(result)
}
async fn run(a: &[String]) -> Result<()> {
    if a.is_empty() || (a.len() == 1 && a[0] == "--help") {
        print!("{HELP}");
        return Ok(());
    }
    if a.len() < 2 {
        return Err(HELP.into());
    }
    let root = Path::new(&a[1]);
    let command = a[0].as_str();
    if command == "init" && a.len() == 3 && a[2] == "--confirm-private" {
        SharedCas::initialize(root).await?.close().await?;
        println!("initialized isolated CAS");
        return Ok(());
    }
    match (command, a.len()) {
        ("inventory", 2) => {
            let mut s = SharedCas::open(root).await?;
            output(&s.maintenance_inventory().await?)?;
            s.close().await?;
        }
        ("quota", 6) => {
            let candidate = a[2].parse()?;
            let limits = caps(&a[3..6])?;
            let mut s = SharedCas::open(root).await?;
            output(&s.quota_review(candidate, limits).await?)?;
            s.close().await?;
        }
        ("preview", 10) => {
            let scope = scope(&a[2..6])?;
            let key = key(&a[6], &a[7])?;
            let max = a[9].parse()?;
            let s = SharedCas::open(root).await?;
            output(&s.preview_file(&scope, &key, Path::new(&a[8]), max, |_| true)?)?;
            s.close().await?;
        }
        ("import", 15) if a[14] == "--confirm" => {
            let scope = scope(&a[2..6])?;
            let key = key(&a[6], &a[7])?;
            let limits = caps(&a[9..12])?;
            let created = a[13].parse()?;
            let file = Path::new(&a[8]);
            let mut s = SharedCas::open(root).await?;
            let review = s.preview_file(&scope, &key, file, limits.max_blob_bytes, |_| true)?;
            if review.review_sha256 != a[12] {
                return Err("review changed; preview again".into());
            }
            output(
                &s.import_file(&scope, &key, file, &review, created, limits, true, |_| true)
                    .await?,
            )?;
            s.close().await?;
        }
        ("export", 14) if a[13] == "--confirm" => {
            let scope = scope(&a[2..6])?;
            let key = key(&a[6], &a[7])?;
            let payload = Payload {
                sha256: a[9].clone(),
                bytes: a[10].parse()?,
            };
            let max = a[11].parse()?;
            let margin = a[12].parse()?;
            let mut s = SharedCas::open(root).await?;
            output(
                &s.export_file(
                    &scope,
                    &key,
                    Path::new(&a[8]),
                    &payload,
                    max,
                    margin,
                    true,
                    |_| true,
                )
                .await?,
            )?;
            s.close().await?;
        }
        ("list", 10) => {
            let scope = scope(&a[2..6])?;
            let ns = namespace(&a[6])?;
            let limit = a[7].parse()?;
            let after = opt(&a[8]);
            let all = match a[9].as_str() {
                "live" => false,
                "all" => true,
                _ => return Err("invalid filter".into()),
            };
            let mut s = SharedCas::open(root).await?;
            output(&s.list(&scope, ns, after.as_deref(), limit, all).await?)?;
            s.close().await?;
        }
        ("retire", 12) if a[11] == "--confirm-retire" => {
            let scope = scope(&a[2..6])?;
            let key = key(&a[6], &a[7])?;
            sha(&a[8])?;
            let p = Payload {
                sha256: a[8].clone(),
                bytes: a[9].parse()?,
            };
            let now = a[10].parse()?;
            let mut s = SharedCas::open(root).await?;
            s.retire(&scope, &key, &p, now, true).await?;
            output(&serde_json::json!({"retired":true,"physical_deletion":false}))?;
            s.close().await?;
        }
        ("cleanup-mark", 3) => {
            let at = a[2].parse()?;
            let mut s = SharedCas::open(root).await?;
            output(&s.cleanup_mark(at).await?)?;
            s.close().await?;
        }
        ("cleanup-prepare", 8) if a[7] == "--confirm-prepare" => {
            let at = a[2].parse()?;
            sha(&a[3])?;
            sha(&a[4])?;
            let mut s = SharedCas::open(root).await?;
            let plan = s.cleanup_mark(at).await?;
            if plan.plan_sha256 != a[3] {
                return Err("cleanup plan changed; review again".into());
            }
            let o = match a[6].as_str() {
                "orphan" => s.prepare_orphan(&plan, &a[4], &a[5], true).await?,
                "retired" => s.prepare_retired(&plan, &a[4], &a[5], true).await?,
                _ => return Err("invalid candidate kind".into()),
            };
            output(&serde_json::json!({"operation":o,"review_sha256":operation_digest(&o)?}))?;
            s.close().await?;
        }
        ("recovery-list", 5) => {
            let limit = a[2].parse()?;
            let after = opt(&a[3]);
            let pending = match a[4].as_str() {
                "pending" => true,
                "all" => false,
                _ => return Err("invalid filter".into()),
            };
            let mut s = SharedCas::open(root).await?;
            output(&s.recovery_page(after.as_deref(), limit, pending).await?)?;
            s.close().await?;
        }
        ("recovery-review", 3) => {
            let mut s = SharedCas::open(root).await?;
            let o = s.recovery_operation(&a[2]).await?;
            output(&serde_json::json!({"operation":o,"review_sha256":operation_digest(&o)?}))?;
            s.close().await?;
        }
        ("recovery-apply", 7) => {
            sha(&a[3])?;
            let at = a[4].parse()?;
            let action = recovery_action(&a[5], &a[6])?;
            let mut s = SharedCas::open(root).await?;
            let o = s.recovery_operation(&a[2]).await?;
            if operation_digest(&o)? != a[3] {
                return Err("operation changed; review again".into());
            }
            let result = apply_recovery(&mut s, &o, at, action).await?;
            output(
                &serde_json::json!({"operation":result,"review_sha256":operation_digest(&result)?,"secure_erasure":false}),
            )?;
            s.close().await?;
        }
        _ => return Err(HELP.into()),
    }
    Ok(())
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args: Result<Vec<String>> = std::env::args_os()
        .skip(1)
        .map(|a| {
            a.into_string()
                .map_err(|_| Box::<dyn Error>::from("non-UTF-8 argument"))
        })
        .collect();
    let result = match args {
        Ok(a) => run(&a).await,
        Err(e) => Err(e),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_model_store::shared::{GRACE_MS, Phase};
    #[test]
    fn purge_requires_distinct_confirmation() {
        assert!(recovery_action("purge", "--confirm-action").is_err());
        assert_eq!(
            recovery_action("purge", "--confirm-purge").ok(),
            Some(RecoveryAction::Purge)
        );
        assert!(recovery_action("quarantine", "--confirm-purge").is_err());
    }
    #[tokio::test]
    async fn retired_removal_requires_all_refs_and_fresh_operation_review() -> Result<()> {
        let dir = tempfile::tempdir()?;
        #[cfg(unix)]
        {
            use std::{fs::Permissions, os::unix::fs::PermissionsExt};
            std::fs::set_permissions(dir.path(), Permissions::from_mode(0o700))?;
        }
        let source = tempfile::tempdir()?;
        let file = source.path().join("payload");
        std::fs::write(&file, b"data")?;
        let scope = Scope {
            owner: "o".into(),
            workspace: "w".into(),
            project: None,
            conversation: None,
        };
        let limits = Limits {
            max_blob_bytes: 1024,
            max_library_bytes: 8192,
            free_margin_bytes: 0,
        };
        let mut s = SharedCas::initialize(dir.path()).await?;
        let a = key("attachment", "a")?;
        let b = key("attachment", "b")?;
        let r = s.preview_file(&scope, &a, &file, 1024, |_| true)?;
        s.import_file(&scope, &a, &file, &r, 1, limits, true, |_| true)
            .await?;
        let r2 = s.preview_file(&scope, &b, &file, 1024, |_| true)?;
        s.import_file(&scope, &b, &file, &r2, 2, limits, true, |_| true)
            .await?;
        s.retire(&scope, &a, &r.payload, 3, true).await?;
        assert!(s.cleanup_mark(3 + GRACE_MS).await?.eligible.is_empty());
        s.retire(&scope, &b, &r.payload, 4 + GRACE_MS, true).await?;
        assert!(s.cleanup_mark(4 + GRACE_MS).await?.eligible.is_empty());
        let plan = s.cleanup_mark(4 + 2 * GRACE_MS).await?;
        let o = s
            .prepare_retired(&plan, &r.payload.sha256, "remove", true)
            .await?;
        let h = operation_digest(&o)?;
        let q = apply_recovery(&mut s, &o, 5 + 2 * GRACE_MS, RecoveryAction::Quarantine).await?;
        assert_eq!(q.phase, Phase::Quarantined);
        assert_ne!(h, operation_digest(&q)?);
        assert!(
            apply_recovery(&mut s, &o, 6 + 2 * GRACE_MS, RecoveryAction::Purge)
                .await
                .is_err()
        );
        let done = apply_recovery(&mut s, &q, 6 + 2 * GRACE_MS, RecoveryAction::Purge).await?;
        assert_eq!(done.phase, Phase::Completed);
        assert_eq!(s.maintenance_inventory().await?.physical_blobs, 0);
        s.close().await?;
        Ok(())
    }
}
