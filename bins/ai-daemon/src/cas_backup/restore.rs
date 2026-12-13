//! Explicit encrypted full and differential restoration via native key broker.
//! No activation, in-place restore, bypass of tombstones, or automatic retry.
use super::{OsBroker, ascii_id, check_stop, num, str_arg};
use ai_model_store::{
    Error, Result,
    shared::{BackupKeyBroker, BackupKeyPurpose, SharedCas},
};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub(super) fn recognizes(cmd: &str) -> bool {
    matches!(
        cmd,
        "lab-cas-restore-preview"
            | "lab-cas-restore-apply"
            | "lab-cas-delta-restore-preview"
            | "lab-cas-delta-restore-apply"
    )
}
#[derive(Debug)]
enum Mode {
    Full {
        bundle: PathBuf,
        key: String,
    },
    Delta {
        base: PathBuf,
        delta: PathBuf,
        base_key: String,
        delta_key: String,
    },
}
#[derive(Debug)]
struct Apply {
    destination: PathBuf,
    margin: u64,
    review: String,
}
#[derive(Debug)]
pub(super) struct Request {
    authority: PathBuf,
    scratch: PathBuf,
    mode: Mode,
    max: u64,
    apply: Option<Apply>,
}
fn key(a: &OsString) -> Result<String> {
    let s = str_arg(a)?;
    ascii_id(s)?;
    Ok(s.into())
}
fn apply(tail: &[OsString]) -> Result<Option<Apply>> {
    match tail {
        [confirm] if confirm == "--confirm-scratch" => Ok(None),
        [destination, margin, review, confirm] if confirm == "--confirm-restore" => {
            Ok(Some(Apply {
                destination: destination.into(),
                margin: num(margin)?,
                review: key(review)?,
            }))
        }
        _ => Err(Error::State),
    }
}
pub(super) fn parse(cmd: &str, a: &[OsString]) -> Result<Request> {
    let (authority, scratch, mode, max, tail) = match (cmd, a) {
        (
            "lab-cas-restore-preview" | "lab-cas-restore-apply",
            [authority, bundle, scratch, k, max, tail @ ..],
        ) => (
            authority,
            scratch,
            Mode::Full {
                bundle: bundle.into(),
                key: key(k)?,
            },
            num::<u64>(max)?,
            tail,
        ),
        (
            "lab-cas-delta-restore-preview" | "lab-cas-delta-restore-apply",
            [authority, base, delta, scratch, bk, dk, max, tail @ ..],
        ) => (
            authority,
            scratch,
            Mode::Delta {
                base: base.into(),
                delta: delta.into(),
                base_key: key(bk)?,
                delta_key: key(dk)?,
            },
            num::<u64>(max)?,
            tail,
        ),
        _ => return Err(Error::State),
    };
    let apply = apply(tail)?;
    if max == 0 || cmd.ends_with("-apply") != apply.is_some() {
        return Err(Error::State);
    }
    Ok(Request {
        authority: authority.into(),
        scratch: scratch.into(),
        mode,
        max,
        apply,
    })
}
fn checked_dir(p: &Path) -> Result<PathBuf> {
    // Check lexical ancestors before canonicalization. Windows ACL must
    // be independently verified by the operator; no claimed ACL proof.
    let p = std::path::absolute(p)?;
    if p.components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(Error::UnsafePath);
    }
    for a in p.ancestors() {
        let m = std::fs::symlink_metadata(a)?;
        if !m.is_dir() || m.file_type().is_symlink() {
            return Err(Error::UnsafePath);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if m.file_attributes() & 0x400 != 0 {
                return Err(Error::UnsafePath);
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        ai_ipc::linux::checked_directory(&p).map_err(|_| Error::UnsafePath)?;
    }
    Ok(p.canonicalize()?)
}
fn validate_roots(r: &Request) -> Result<()> {
    let mut paths = vec![&r.authority, &r.scratch];
    match &r.mode {
        Mode::Full { bundle, .. } => paths.push(bundle),
        Mode::Delta { base, delta, .. } => {
            paths.push(base);
            paths.push(delta);
        }
    }
    if let Some(a) = &r.apply {
        paths.push(&a.destination);
    }
    let paths = paths
        .into_iter()
        .map(|p| checked_dir(p))
        .collect::<Result<Vec<_>>>()?;
    for (i, p) in paths.iter().enumerate() {
        for q in &paths[i + 1..] {
            if p.starts_with(q) || q.starts_with(p) {
                return Err(Error::UnsafePath);
            }
        }
    }
    Ok(())
}
pub(super) async fn execute(r: Request, stop: Arc<AtomicBool>) -> Result<()> {
    check_stop(&stop)?;
    validate_roots(&r)?;
    let mut authority = SharedCas::open(&r.authority).await?;
    let mut broker = OsBroker;
    let progress = |_: usize, _: u64| !stop.load(Ordering::Acquire);
    match r.mode {
        Mode::Full { bundle, key } => {
            let key = broker.load(&key, BackupKeyPurpose::Read)?;
            let review = authority
                .preview_encrypted_restore_against(&bundle, &r.scratch, &key, r.max, true, progress)
                .await?;
            if let Some(a) = r.apply {
                if review.review_sha256 != a.review || !review.authority.known_tombstones_preserved
                {
                    return Err(Error::Stale);
                }
                check_stop(&stop)?;
                let restored = authority
                    .restore_encrypted_against(
                        &bundle,
                        &a.destination,
                        &key,
                        &review,
                        r.max,
                        a.margin,
                        true,
                        progress,
                    )
                    .await?;
                restored.close().await?;
                println!(
                    "restored=true routing_reactivated=false review={}",
                    review.review_sha256
                );
            } else {
                println!(
                    "review={} known_tombstones_preserved={} routing_reactivated=false",
                    review.review_sha256, review.authority.known_tombstones_preserved
                );
            }
        }
        Mode::Delta {
            base,
            delta,
            base_key,
            delta_key,
        } => {
            let base_key = broker.load(&base_key, BackupKeyPurpose::Read)?;
            let delta_key = broker.load(&delta_key, BackupKeyPurpose::Read)?;
            let review = authority
                .preview_encrypted_delta_restore(
                    &base, &delta, &r.scratch, &base_key, &delta_key, r.max, true, progress,
                )
                .await?;
            if let Some(a) = r.apply {
                if review.review_sha256 != a.review || !review.authority.known_tombstones_preserved
                {
                    return Err(Error::Stale);
                }
                check_stop(&stop)?;
                let restored = authority
                    .restore_encrypted_delta(
                        &base,
                        &delta,
                        &a.destination,
                        &base_key,
                        &delta_key,
                        &review,
                        r.max,
                        a.margin,
                        true,
                        progress,
                    )
                    .await?;
                restored.close().await?;
                println!(
                    "restored=true routing_reactivated=false review={}",
                    review.review_sha256
                );
            } else {
                println!(
                    "review={} known_tombstones_preserved={} routing_reactivated=false",
                    review.review_sha256, review.authority.known_tombstones_preserved
                );
            }
        }
    }
    authority.close().await
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn full_preview_and_apply_require_distinct_confirmation() -> Result<()> {
        let mut a: Vec<OsString> = ["authority", "bundle", "scratch"]
            .into_iter()
            .map(OsString::from)
            .collect();
        a.push("a".repeat(64).into());
        a.push("100".into());
        assert!(parse("lab-cas-restore-preview", &a).is_err());
        a.push("--confirm-scratch".into());
        assert!(parse("lab-cas-restore-preview", &a)?.apply.is_none());
        assert!(parse("lab-cas-restore-apply", &a).is_err());
        a.pop();
        a.push("destination".into());
        a.push("0".into());
        a.push("b".repeat(64).into());
        a.push("--confirm-restore".into());
        assert!(parse("lab-cas-restore-apply", &a)?.apply.is_some());
        assert!(parse("lab-cas-restore-preview", &a).is_err());
        Ok(())
    }
    #[test]
    fn differential_requires_both_keys_and_exact_review() -> Result<()> {
        let mut a: Vec<OsString> = ["authority", "base", "delta", "scratch"]
            .into_iter()
            .map(OsString::from)
            .collect();
        a.push("a".repeat(64).into());
        a.push("b".repeat(64).into());
        a.push("100".into());
        a.push("--confirm-scratch".into());
        assert!(matches!(
            parse("lab-cas-delta-restore-preview", &a)?.mode,
            Mode::Delta { .. }
        ));
        a[5] = "../key".into();
        assert!(parse("lab-cas-delta-restore-preview", &a).is_err());
        Ok(())
    }
}
