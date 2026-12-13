//! Explicit local desktop submission through a distribution-installed helper.
//! Never a shell, remote bus, arbitrary command, model content or proof of display.
use super::{LabError, Result};
use ai_agent_core::scheduler::{
    durable::sqlite::{NoticeBatch, NoticeSink, SinkResult},
    presentation::Notice,
};
use std::{
    fs,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

const HELPER: &str = "/usr/bin/notify-send";
const TIMEOUT: Duration = Duration::from_secs(5);

fn checked_helper() -> Result<PathBuf> {
    let p = Path::new(HELPER);
    let canonical = p.canonicalize()?;
    for a in canonical.ancestors() {
        let m = fs::symlink_metadata(a)?;
        if m.uid() != 0 || m.mode() & 0o022 != 0 || (a != canonical && !m.is_dir()) {
            return Err(LabError::Unsupported);
        }
    }
    let m = fs::symlink_metadata(&canonical)?;
    if !m.is_file() || m.mode() & 0o111 == 0 || m.mode() & 0o6000 != 0 {
        return Err(LabError::Unsupported);
    }
    // Require canonical distribution path; no resolution from PATH.
    if canonical != p {
        return Err(LabError::Unsupported);
    }
    Ok(canonical)
}
fn local_bus(uid: u32) -> Result<PathBuf> {
    let runtime = PathBuf::from(format!("/run/user/{uid}"));
    let root = ai_ipc::linux::checked_directory(&runtime).map_err(|_| LabError::Unsupported)?;
    if root != runtime {
        return Err(LabError::Unsupported);
    }
    let bus = root.join("bus");
    let m = fs::symlink_metadata(&bus)?;
    if !m.file_type().is_socket() || m.uid() != uid {
        return Err(LabError::Unsupported);
    }
    Ok(bus)
}
fn message(batch: &NoticeBatch) -> Option<String> {
    if batch.records.is_empty() || batch.records.len() > 96 {
        return None;
    }
    let mut counts = [0u64; 6];
    for r in &batch.records {
        if r.count == 0 || r.generation > batch.scanned_through {
            return None;
        }
        let i = match r.notice {
            Notice::Completed => 0,
            Notice::Failed => 1,
            Notice::Skipped => 2,
            Notice::Expired => 3,
            Notice::Cancelled => 4,
            Notice::NeedsReview => 5,
        };
        counts[i] = counts[i].checked_add(r.count)?;
    }
    let labels = [
        "Completed",
        "Failed",
        "Skipped",
        "Expired",
        "Cancelled",
        "Needs review",
    ];
    let result = labels
        .into_iter()
        .zip(counts)
        .filter(|(_, count)| *count > 0)
        .map(|(label, count)| format!("{label}: {count}"))
        .collect::<Vec<_>>()
        .join("\n");
    if result.len() > 256 {
        return None;
    }
    Some(result)
}
pub(super) struct LinuxSink {
    uid: u32,
    helper: PathBuf,
    bus: PathBuf,
}
impl LinuxSink {
    pub(super) fn prepare(uid: u32) -> Result<Self> {
        Ok(Self {
            uid,
            helper: checked_helper()?,
            bus: local_bus(uid)?,
        })
    }
}
impl NoticeSink for LinuxSink {
    async fn submit(&mut self, batch: &NoticeBatch) -> SinkResult {
        let Some(body) = message(batch) else {
            return SinkResult::NoEffect;
        };
        if checked_helper().ok().as_ref() != Some(&self.helper)
            || local_bus(self.uid).ok().as_ref() != Some(&self.bus)
        {
            return SinkResult::NoEffect;
        }
        let mut cmd = tokio::process::Command::new(&self.helper);
        cmd.env_clear()
            .env(
                "DBUS_SESSION_BUS_ADDRESS",
                format!("unix:path={}", self.bus.display()),
            )
            .env("XDG_RUNTIME_DIR", format!("/run/user/{}", self.uid))
            .env("LANG", "C")
            .current_dir("/")
            .args([
                "--app-name=RustOllama",
                "--",
                "RustOllama scheduled tasks",
                &body,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(_) => return SinkResult::NoEffect,
        };
        match tokio::time::timeout(TIMEOUT, child.wait()).await {
            Ok(Ok(status)) if status.success() => SinkResult::Accepted,
            // A nonzero exit or timeout cannot prove no D-Bus effect.
            Ok(_) => SinkResult::Unknown,
            Err(_) => {
                let _ = child.start_kill();
                let _ = tokio::time::timeout(TIMEOUT, child.wait()).await;
                SinkResult::Unknown
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use ai_agent_core::scheduler::durable::sqlite::NoticeCount;
    #[test]
    fn generic_notification_has_only_aggregated_counts() {
        let batch = NoticeBatch {
            through_generation: 3,
            scanned_through: 3,
            records: vec![
                NoticeCount {
                    generation: 2,
                    notice: Notice::Completed,
                    count: 1,
                },
                NoticeCount {
                    generation: 3,
                    notice: Notice::Completed,
                    count: 2,
                },
                NoticeCount {
                    generation: 3,
                    notice: Notice::Failed,
                    count: 1,
                },
            ],
        };
        assert_eq!(message(&batch).as_deref(), Some("Completed: 3\nFailed: 1"));
        let mut invalid = batch;
        invalid.records[0].count = 0;
        assert!(message(&invalid).is_none());
    }
}
