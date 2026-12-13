//! Trusted offline Windows DPAPI adapter. No user expressions, plaintext
//! command-line arguments, key files, or general PowerShell interface.
use crate::{
    BackupKeyVersion, BackupVaultError, LabBackupVault,
    backup_vault_disk::{DiskBackupVault, MAX_WRAPPED, NativeProtection},
    storage::regular_if_exists,
};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, BackupVaultError>;
const SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
$failed = $false
$buffer = $null
$data = $null
$result = $null
try {
    [void][Reflection.Assembly]::Load('System.Security, Version=4.0.0.0, Culture=neutral, PublicKeyToken=b03f5f7f11d50a3a')
    $inputStream = [Console]::OpenStandardInput()
    $buffer = [byte[]]::new(4097)
    $length = 0
    while ($length -lt $buffer.Length) {
        $count = $inputStream.Read($buffer, $length, $buffer.Length - $length)
        if ($count -eq 0) { break }
        $length += $count
    }
    if ($length -eq 0 -or $length -gt 4096) { throw 'invalid input' }
    $data = [byte[]]::new($length)
    [Array]::Copy($buffer, $data, $length)
    $entropy = [Text.Encoding]::ASCII.GetBytes('RustOllama/BackupKeyVault/DPAPI/v1')
    $scope = [Security.Cryptography.DataProtectionScope]::CurrentUser
    __OPERATION__
    if ($result.Length -eq 0 -or $result.Length -gt 4096) { throw 'invalid output' }
    $outputStream = [Console]::OpenStandardOutput()
    $outputStream.Write($result, 0, $result.Length)
    $outputStream.Flush()
} catch {
    $failed = $true
} finally {
    if ($null -ne $result) { [Array]::Clear($result, 0, $result.Length) }
    if ($null -ne $data) { [Array]::Clear($data, 0, $data.Length) }
    if ($null -ne $buffer) { [Array]::Clear($buffer, 0, $buffer.Length) }
}
if ($failed) { exit 1 }
"#;
const PROTECT: &str =
    "$result = [Security.Cryptography.ProtectedData]::Protect($data, $entropy, $scope)";
const UNPROTECT: &str =
    "$result = [Security.Cryptography.ProtectedData]::Unprotect($data, $entropy, $scope)";

struct Dpapi {
    executable: PathBuf,
    system_root: PathBuf,
}

impl Dpapi {
    fn call(&self, input: &[u8], operation: &'static str) -> Result<Zeroizing<Vec<u8>>> {
        let unavailable = BackupVaultError::Unavailable;
        if input.is_empty() || input.len() > MAX_WRAPPED {
            return Err(BackupVaultError::InvalidState);
        }
        if !regular_if_exists(&self.executable).map_err(|_| unavailable)? {
            return Err(unavailable);
        }
        let script = SCRIPT.replace("__OPERATION__", operation);
        let mut child = Command::new(&self.executable)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-NoLogo",
                "-Command",
                &script,
            ])
            .current_dir(&self.system_root)
            .env_clear()
            .env("SystemRoot", &self.system_root)
            .env("WINDIR", &self.system_root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| unavailable)?;
        let result = (|| {
            // Fixed script reads to EOF. Keys travel only over a private pipe.
            child
                .stdin
                .take()
                .ok_or(unavailable)?
                .write_all(input)
                .map_err(|_| unavailable)?;
            let deadline = Instant::now() + Duration::from_secs(15);
            loop {
                if let Some(code) = child.try_wait().map_err(|_| unavailable)? {
                    if !code.success() {
                        return Err(unavailable);
                    }
                    break;
                }
                if Instant::now() >= deadline {
                    return Err(unavailable);
                }
                thread::sleep(Duration::from_millis(20));
            }
            let mut output = Zeroizing::new(Vec::with_capacity(MAX_WRAPPED + 1));
            child
                .stdout
                .take()
                .ok_or(unavailable)?
                .take((MAX_WRAPPED + 1) as u64)
                .read_to_end(&mut output)
                .map_err(|_| unavailable)?;
            if output.is_empty() || output.len() > MAX_WRAPPED {
                return Err(unavailable);
            }
            Ok(output)
        })();
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        result
    }
}
impl NativeProtection for Dpapi {
    fn protect(&self, input: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        self.call(input, PROTECT)
    }
    fn unprotect(&self, input: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        self.call(input, UNPROTECT)
    }
}

/// Explicit offline adapter. The caller must supply the trusted Windows
/// installation root and a private local vault directory, not workspace paths.
pub struct WindowsDpapiBackupVault(DiskBackupVault<Dpapi>);
impl WindowsDpapiBackupVault {
    pub fn open(directory: &Path, trusted_windows_root: &Path) -> Result<Self> {
        if !trusted_windows_root.is_absolute() {
            return Err(BackupVaultError::InvalidState);
        }
        let system_root =
            fs::canonicalize(trusted_windows_root).map_err(|_| BackupVaultError::Unavailable)?;
        let exe = system_root
            .join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe");
        if !regular_if_exists(&exe).map_err(|_| BackupVaultError::Unavailable)? {
            return Err(BackupVaultError::Unavailable);
        }
        DiskBackupVault::open(
            directory,
            Dpapi {
                executable: exe,
                system_root: trusted_windows_root.to_path_buf(),
            },
        )
        .map(Self)
    }
}
impl LabBackupVault for WindowsDpapiBackupVault {
    fn active(&self) -> Result<Option<BackupKeyVersion>> {
        self.0.active()
    }
    fn unlock(&self, version: BackupKeyVersion) -> Result<Zeroizing<[u8; 32]>> {
        self.0.unlock(version)
    }
    fn install(
        &self,
        expected: Option<BackupKeyVersion>,
        next: BackupKeyVersion,
        secret: Zeroizing<[u8; 32]>,
    ) -> Result<()> {
        self.0.install(expected, next, secret)
    }
}
