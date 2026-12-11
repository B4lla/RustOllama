#![cfg(target_os="linux")]
use std::{io::{self,Write},process::{Command,Output,Stdio},path::Path};
fn run(dir:&Path,command:&str,args:&[&str],input:Option<&[u8]>)->io::Result<Output>{
    let mut child=Command::new(env!("CARGO_BIN_EXE_ai-daemon")).arg(command).arg(dir).args(args)
        .stdin(if input.is_some(){Stdio::piped()}else{Stdio::null()})
        .stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    if let Some(bytes)=input{
        let mut stdin=child.stdin.take().ok_or_else(||io::Error::other("stdin missing"))?;
        // Oversized input can be rejected before the pipe is drained.
        if let Err(e)=stdin.write_all(bytes){if e.kind()!=io::ErrorKind::BrokenPipe{return Err(e);}}
    }
    child.wait_with_output()
}
fn review(output:&Output)->io::Result<String>{
    if !output.status.success(){return Err(io::Error::other("preview failed"));}
    let s=std::str::from_utf8(&output.stdout).map_err(io::Error::other)?;
    s.split_whitespace().next().and_then(|v|v.strip_prefix("fingerprint="))
        .map(str::to_owned).ok_or_else(||io::Error::other("fingerprint missing"))
}
fn fixture()->io::Result<tempfile::TempDir>{
    use std::{fs,os::unix::fs::PermissionsExt};
    let d=tempfile::tempdir()?;fs::set_permissions(d.path(),fs::Permissions::from_mode(0o700))?;
    assert!(run(d.path(),"init",&[],None)?.status.success());Ok(d)
}
#[test]
fn export_import_and_reset_work_across_processes_with_review()->io::Result<()>{
    let d=fixture()?;let p=d.path();let raw=br#"{"version":2,"settings":{"theme":"dark","language":"es"}}"#;
    assert!(!run(p,"lab-preview-settings",&["global","global"],Some(raw))?.status.success());
    assert!(run(p,"bind-local-owner",&["alice"],None)?.status.success());
    let h=review(&run(p,"lab-preview-settings",&["global","global"],Some(raw))?)?;
    assert!(!run(p,"lab-apply-settings",&["global","global",&"0".repeat(64)],Some(raw))?.status.success());
    assert!(run(p,"lab-apply-settings",&["global","global",&h],Some(raw))?.status.success());
    let out=run(p,"lab-export-settings",&["global","global"],None)?;assert!(out.status.success());
    let s=String::from_utf8_lossy(&out.stdout);assert!(s.contains("\"theme\":\"dark\"")&&s.contains("\"language\":\"es\""));
    let h=review(&run(p,"lab-preview-reset-settings",&["global","global","theme"],None)?)?;
    assert!(run(p,"lab-apply-reset-settings",&["global","global",&h,"theme"],None)?.status.success());
    let out=run(p,"lab-export-settings",&["global","global"],None)?;assert!(out.status.success());
    let s=String::from_utf8_lossy(&out.stdout);assert!(s.contains("\"theme\":null")&&s.contains("\"language\":\"es\""));Ok(())
}
#[test]
fn stale_preview_and_unsupported_or_secret_import_fail_closed()->io::Result<()>{
    let d=fixture()?;let p=d.path();assert!(run(p,"bind-local-owner",&["alice"],None)?.status.success());
    let raw=br#"{"version":2,"settings":{"theme":"dark","language":"es"}}"#;
    let h=review(&run(p,"lab-preview-settings",&["global","global"],Some(raw))?)?;
    assert!(run(p,"lab-set-preference",&["global","global","language","en"],None)?.status.success());
    assert!(!run(p,"lab-apply-settings",&["global","global",&h],Some(raw))?.status.success());
    let raw=br#"{"version":2,"settings":{"theme":"dark","density":"compact"}}"#;
    let preview=run(p,"lab-preview-settings",&["global","global"],Some(raw))?;
    assert!(String::from_utf8_lossy(&preview.stdout).contains("blocked=[Density]"));
    let h=review(&preview)?;assert!(!run(p,"lab-apply-settings",&["global","global",&h],Some(raw))?.status.success());
    let secret=br#"{"version":2,"settings":{"api_key":"test-secret"}} "#;
    let out=run(p,"lab-preview-settings",&["global","global"],Some(secret))?;assert!(!out.status.success());
    assert!(!String::from_utf8_lossy(&out.stderr).contains("test-secret"));
    assert!(!run(p,"lab-preview-settings",&["global","global"],Some(&vec![b'x';16385]))?.status.success());
    assert!(!run(p,"lab-preview-reset-settings",&["global","global","api_key"],None)?.status.success());
    let out=run(p,"lab-export-settings",&["global","global"],None)?;assert!(out.status.success());
    let s=String::from_utf8_lossy(&out.stdout);assert!(s.contains("\"theme\":null")&&s.contains("\"language\":\"en\""));Ok(())
}
