//! Windows desktop toast lab. Fixed WinRT script, no model-generated code,
//! no shell interpolation, no identity registration or elevation. Requires
//! a trusted current-user shortcut and verified private Windows ACLs.
use super::desktop_notice::message;
use super::{File, PathBuf, Read, Result, digest, directory, private_file};
use crate::scheduler::durable::sqlite::{NoticeBatch, NoticeSink, SinkResult};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command};

#[cfg(test)]
const AUMID: &str = "RustOllama.Scheduler.Lab";
const TIMEOUT: Duration = Duration::from_secs(8);
// Constant script; body is ASCII aggregate counts on stdin, not an argument
// or code fragment. No activation buttons, URI, task title or prompt.
const SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
try {
    $id = 'RustOllama.Scheduler.Lab'
    $apps = @(Get-StartApps | Where-Object { $_.AppID -ceq $id })
    if ($apps.Count -ne 1) { exit 3 }
    $body = [Console]::In.ReadToEnd()
    if ($body.Length -lt 1 -or $body.Length -gt 256 -or $body -notmatch '^[A-Za-z0-9: \n]+$') { exit 3 }
    [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType=WindowsRuntime] > $null
    [Windows.UI.Notifications.ToastNotification, Windows.UI.Notifications, ContentType=WindowsRuntime] > $null
    [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType=WindowsRuntime] > $null
    $xml = [Windows.Data.Xml.Dom.XmlDocument]::new()
    $xml.LoadXml('<toast><visual><binding template="ToastGeneric"><text>RustOllama scheduled tasks</text><text/></binding></visual></toast>')
    $node = $xml.GetElementsByTagName('text').Item(1)
    [void]$node.AppendChild($xml.CreateTextNode($body))
    $notifier = [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($id)
    if ($notifier.Setting.ToString() -ne 'Enabled') { exit 3 }
    $toast = [Windows.UI.Notifications.ToastNotification]::new($xml)
    $notifier.Show($toast)
    exit 0
} catch { exit 4 }
"#;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NoticeConfig {
    pub(super) powershell_sha256: String,
}
fn powershell(expected: &str) -> Result<(PathBuf, PathBuf)> {
    digest(expected)?;
    let system = std::env::var_os("SystemRoot").ok_or("SystemRoot unavailable")?;
    let system = PathBuf::from(system);
    if !system.is_absolute() {
        return Err("invalid SystemRoot".into());
    }
    let system = directory(&system)?;
    let parent = directory(
        &system
            .join("System32")
            .join("WindowsPowerShell")
            .join("v1.0"),
    )?;
    if !parent.starts_with(&system) {
        return Err("invalid system path".into());
    }
    let p = parent.join("powershell.exe");
    let m = private_file(&p)?;
    if m.len() == 0 || m.len() > 64 * 1024 * 1024 {
        return Err("invalid system executable size".into());
    }
    let mut f = File::open(&p)?;
    let mut h = Sha256::new();
    let mut b = [0_u8; 65536];
    let mut bytes = 0u64;
    loop {
        let n = f.read(&mut b)?;
        if n == 0 {
            break;
        }
        bytes += n as u64;
        if bytes > m.len() {
            return Err("system executable changed".into());
        }
        h.update(&b[..n]);
    }
    if bytes != m.len() || format!("{:x}", h.finalize()) != expected {
        return Err("system executable digest mismatch".into());
    }
    Ok((system, p))
}
pub(super) struct WindowsSink {
    system: PathBuf,
    executable: PathBuf,
    sha: String,
}
impl WindowsSink {
    pub(super) fn prepare(expected: &str) -> Result<Self> {
        let (system, executable) = powershell(expected)?;
        Ok(Self {
            system,
            executable,
            sha: expected.into(),
        })
    }
}
impl NoticeSink for WindowsSink {
    async fn submit(&mut self, batch: &NoticeBatch) -> SinkResult {
        let Some(body) = message(batch) else {
            return SinkResult::NoEffect;
        };
        if powershell(&self.sha).ok() != Some((self.system.clone(), self.executable.clone())) {
            return SinkResult::NoEffect;
        }
        let Some(parent) = self.executable.parent() else {
            return SinkResult::NoEffect;
        };
        let system32 = self.system.join("System32");
        let Ok(path) = std::env::join_paths([system32.as_path(), parent]) else {
            return SinkResult::NoEffect;
        };
        let mut cmd = Command::new(&self.executable);
        cmd.env_clear()
            .env("SystemRoot", &self.system)
            .env("WINDIR", &self.system)
            .env("PATH", path)
            .env("PSModulePath", parent.join("Modules"))
            .current_dir(parent)
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                SCRIPT,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        // Current user's desktop identity only; no cloud credentials or
        // arbitrary environment, no policy bypass, no other user's session.
        for key in [
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "TEMP",
            "TMP",
            "USERNAME",
            "USERDOMAIN",
        ] {
            if let Some(v) = std::env::var_os(key) {
                cmd.env(key, v);
            }
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(_) => return SinkResult::NoEffect,
        };
        let result = tokio::time::timeout(TIMEOUT, async {
            let mut input = child
                .stdin
                .take()
                .ok_or_else(|| std::io::Error::other("missing stdin"))?;
            input.write_all(body.as_bytes()).await?;
            input.shutdown().await?;
            drop(input);
            child.wait().await
        })
        .await;
        match result {
            Ok(Ok(s)) if s.success() => SinkResult::Accepted,
            // Even nonzero exit after spawn may be ambiguous. No retry.
            Ok(Ok(_)) => SinkResult::Unknown,
            _ => {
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
    #[test]
    fn fixed_identity_and_no_dynamic_script() {
        assert!(SCRIPT.contains(AUMID));
        assert!(SCRIPT.contains("[Console]::In.ReadToEnd()"));
        assert!(SCRIPT.contains("CreateTextNode"));
        assert!(!SCRIPT.contains("Invoke-Expression"));
        assert!(!SCRIPT.contains("ExecutionPolicy"));
        assert!(!SCRIPT.contains("Start-Process"));
    }
}
