//! End-to-end acceptance of the actual offline daemon binary on Linux.
//! No Claude install, login, API, secrets or remote services required.
#![cfg(all(target_os="linux",feature="claude-profile-lab"))]
#![allow(clippy::unwrap_used,clippy::expect_used)]
use std::{fs,os::unix::fs::PermissionsExt,path::Path,process::{Command,Output,Stdio}};

fn invoke(root:&Path,op:&str,args:&[&str])->Output{
    Command::new(env!("CARGO_BIN_EXE_ai-daemon")).arg(op).arg(root).args(args)
        .stdin(Stdio::null()).output().unwrap()
}
fn success(root:&Path,op:&str,args:&[&str])->String{
    let output=invoke(root,op,args);
    assert!(output.status.success(),"operation {op} failed: {}",String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap()
}
fn refused(root:&Path,op:&str,args:&[&str]){
    assert!(!invoke(root,op,args).status.success(),"operation {op} unexpectedly succeeded");
}
fn private()->tempfile::TempDir{
    let d=tempfile::tempdir().unwrap();
    fs::set_permissions(d.path(),fs::Permissions::from_mode(0o700)).unwrap();
    d
}
#[test]
fn actual_binary_profile_lifecycle_survives_process_restarts(){
    let d=private();let root=fs::canonicalize(d.path()).unwrap();
    success(&root,"init",&[]);
    refused(&root,"lab-claude-profile-create",&["first","--confirm"]);
    success(&root,"bind-local-owner",&["fixture-owner"]);
    refused(&root,"lab-claude-profile-create",&["first"]);
    success(&root,"lab-claude-profile-create",&["first","--confirm"]);
    success(&root,"lab-claude-profile-create",&["second","--confirm"]);
    refused(&root,"lab-claude-profile-create",&["first","--confirm"]);
    let list=success(&root,"lab-claude-profile-list",&[]);
    assert!(list.contains("account=first paths_available=true authorization=unverified"));
    assert!(list.contains("account=second paths_available=true authorization=unverified"));
    let first=root.join("claude-profile-homes/first");
    let second=root.join("claude-profile-homes/second");
    // Only test-created empty directories are removed.
    fs::remove_dir(first.join("config")).unwrap();
    let list=success(&root,"lab-claude-profile-list",&[]);
    assert!(list.contains("account=first paths_available=false authorization=unverified"));
    assert!(list.contains("account=second paths_available=true authorization=unverified"));
    refused(&root,"lab-claude-profile-remove",&["first"]);
    success(&root,"lab-claude-profile-remove",&["first","--confirm"]);
    assert!(first.join("temp").is_dir());
    assert!(second.join("config").is_dir());
    let list=success(&root,"lab-claude-profile-list",&[]);
    assert!(!list.contains("account=first"));assert!(list.contains("account=second"));
    refused(&root,"lab-claude-profile-create",&["first","--confirm"]);
}
#[test]
fn actual_binary_discards_only_explicit_reviewed_stage(){
    let d=private();let root=fs::canonicalize(d.path()).unwrap();
    success(&root,"init",&[]);success(&root,"bind-local-owner",&["fixture-owner"]);
    success(&root,"lab-claude-profile-create",&["first","--confirm"]);
    let committed=root.join("claude-profiles-v1.json");
    let before=fs::read(&committed).unwrap();
    let stage=root.join("claude-profiles-v1.pending");
    fs::write(&stage,b"interrupted fixture").unwrap();
    fs::set_permissions(&stage,fs::Permissions::from_mode(0o600)).unwrap();
    refused(&root,"lab-claude-profile-list",&[]);
    let review=success(&root,"lab-claude-profile-staging",&[]);
    let token=review.split_whitespace().find_map(|s|s.strip_prefix("review_token=")).unwrap().to_owned();
    refused(&root,"lab-claude-profile-discard",&[&token]);
    fs::write(&stage,b"changed fixture").unwrap();
    refused(&root,"lab-claude-profile-discard",&[&token,"--confirm"]);
    assert!(stage.exists());
    let review=success(&root,"lab-claude-profile-staging",&[]);
    let token=review.split_whitespace().find_map(|s|s.strip_prefix("review_token=")).unwrap();
    success(&root,"lab-claude-profile-discard",&[token,"--confirm"]);
    assert!(!stage.exists());
    assert_eq!(fs::read(&committed).unwrap(),before);
    assert!(success(&root,"lab-claude-profile-list",&[]).contains("account=first"));
}

#[test]
fn actual_binary_external_preview_is_account_specific_and_never_executes(){
    let d=private();let root=fs::canonicalize(d.path()).unwrap();
    let external=private();let outside=fs::canonicalize(external.path()).unwrap();
    let workspace=outside.join("workspace");fs::create_dir(&workspace).unwrap();
    let exe=outside.join("claude fixture");
    // This would fail if invoked as a program; preview must only hash it.
    fs::write(&exe,b"not an executable program").unwrap();
    fs::set_permissions(&exe,fs::Permissions::from_mode(0o700)).unwrap();
    success(&root,"init",&[]);success(&root,"bind-local-owner",&["fixture-owner"]);
    for account in ["first","second"]{success(&root,"lab-claude-profile-create",&[account,"--confirm"]);}
    let exe=exe.to_str().unwrap();let workspace=workspace.to_str().unwrap();
    let first=success(&root,"lab-claude-profile-launch-preview",&["first",exe,workspace,"open","--confirm"]);
    assert!(first.contains("executed=false"));assert!(first.contains("claude-profile-homes/first/config"));
    assert!(!first.contains("claude-profile-homes/second/config"));assert!(!first.contains(" --resume"));
    let second=success(&root,"lab-claude-profile-launch-preview",&["second",exe,workspace,"resume","--confirm"]);
    assert!(second.contains("claude-profile-homes/second/config"));assert!(second.contains(" --resume)"));
    assert!(!second.contains("claude-profile-homes/first/config"));
    refused(&root,"lab-claude-profile-launch-preview",&["second",exe,workspace,"--print","--confirm"]);
    refused(&root,"lab-claude-profile-launch-preview",&["missing",exe,workspace,"open","--confirm"]);
    let foreign=root.join("claude-profile-homes/first");
    refused(&root,"lab-claude-profile-launch-preview",&["second",exe,foreign.to_str().unwrap(),"open","--confirm"]);
}

#[test]
fn actual_binary_external_run_refuses_redirected_automation(){
    let d=private();let root=fs::canonicalize(d.path()).unwrap();
    let outside=private();let base=fs::canonicalize(outside.path()).unwrap();
    let workspace=base.join("project");fs::create_dir(&workspace).unwrap();
    let exe=base.join("claude fixture");fs::write(&exe,b"fixture").unwrap();
    fs::set_permissions(&exe,fs::Permissions::from_mode(0o700)).unwrap();
    success(&root,"init",&[]);success(&root,"bind-local-owner",&["fixture-owner"]);
    success(&root,"lab-claude-profile-create",&["first","--confirm"]);
    let exe=exe.to_str().unwrap();let workspace=workspace.to_str().unwrap();
    let preview=success(&root,"lab-claude-profile-launch-preview",&["first",exe,workspace,"open","--confirm"]);
    let hash=preview.split_whitespace().find_map(|x|x.strip_prefix("executable_sha256=")).unwrap();
    let output=invoke(&root,"lab-claude-profile-run-external",&["first",exe,workspace,"open",hash,"--confirm-unmanaged"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("requires a local TTY"));
    assert!(success(&root,"lab-claude-profile-list",&[]).contains("account=first"));
}
