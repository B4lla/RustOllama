//! Explicit offline profile metadata maintenance. No authentication of a
//! provider, model/remote route or access to credential files. Explicit
//! unmanaged native foreground mode is operator-only and offline.
//! The operator must trust all same-UID local code. Kernel UID is bound by
//! the existing instance database; both instance and journal leases are held.
use ai_domain::OwnerId;
use ai_persistence::{Instance, StoreError};
use ai_provider_gateway::{
    AccountId, AccountKey, ProviderId,
    claude::manual::{
        config_review::Inventory,
        journal::Journal,
        native::{
            Profile,
            catalog::{Catalog, ExternalRecovery, StagingRecovery},
            external,
        },
    },
};
use std::{ffi::OsString, fs, io::{self, IsTerminal, Write, Read}, os::unix::fs::DirBuilderExt, path::Path};

pub(super) const HELP: &str = "\nClaude profile metadata (Linux, feature claude-profile-lab, offline only):\n  ai-daemon lab-claude-profile-list <dir>\n  ai-daemon lab-claude-profile-launch-preview <dir> <account> <executable> <workspace> <open|resume|auth-status|auth-login|auth-logout> --confirm\n  ai-daemon lab-claude-profile-run-external <dir> <account> <executable> <workspace> <open|resume|auth-status|auth-login|auth-logout> <sha256> --confirm-unmanaged\n  ai-daemon lab-claude-profile-external-review <dir>\n  ai-daemon lab-claude-profile-external-release <dir> <review-token> --confirm-no-processes\n  ai-daemon lab-claude-profile-auth-report <dir> <account> <0|1> (official auth status JSON stdin, diagnostic only)\n  ai-daemon lab-claude-profile-inspect <dir> <account> <workspace>\n  ai-daemon lab-claude-profile-inspect <dir> <account> <workspace> --managed <dir>\n  ai-daemon lab-claude-profile-create <dir> <account> --confirm\n  ai-daemon lab-claude-profile-add <dir> <account> <home> <config> <temp> --confirm\n  ai-daemon lab-claude-profile-remove <dir> <account> --confirm\n  ai-daemon lab-claude-profile-staging <dir>\n  ai-daemon lab-claude-profile-discard <dir> <review-token> --confirm\n";

fn error(e: impl std::fmt::Debug) -> io::Error {
    io::Error::other(format!("Claude profile maintenance refused: {e:?}"))
}
fn key(owner: &OwnerId, account: &OsString) -> Result<AccountKey, io::Error> {
    Ok(AccountKey {
        owner: owner.clone(),
        provider: ProviderId::parse("claude").map_err(error)?,
        account: AccountId::parse(
            account
                .to_str()
                .ok_or_else(|| error("invalid account reference"))?,
        )
        .map_err(error)?,
    })
}
fn valid(command: &str, rest: &[OsString]) -> bool {
    match (command, rest) {
        ("lab-claude-profile-list" | "lab-claude-profile-staging" | "lab-claude-profile-external-review", []) => true,
        ("lab-claude-profile-launch-preview",[_,_,_,mode,flag])=>flag=="--confirm"&&mode.to_str().and_then(external::Mode::parse).is_some(),
        ("lab-claude-profile-run-external",[_,_,_,mode,hash,flag])=>flag=="--confirm-unmanaged"&&mode.to_str().and_then(external::Mode::parse).is_some()&&valid_hash(hash),
        ("lab-claude-profile-external-release",[token,flag])=>flag=="--confirm-no-processes"&&valid_hash(token),
        ("lab-claude-profile-auth-report",[_,code])=>code=="0"||code=="1",
        ("lab-claude-profile-inspect", [_, _]) => true,
        ("lab-claude-profile-inspect", [_, _, flag, _]) => flag == "--managed",
        ("lab-claude-profile-add", [_, _, _, _, confirm])
        | (
            "lab-claude-profile-create"
            | "lab-claude-profile-remove"
            | "lab-claude-profile-discard",
            [_, confirm],
        ) => confirm == "--confirm",
        _ => false,
    }
}
fn valid_hash(value:&OsString)->bool {
    value.to_str().is_some_and(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)))
}
fn local_tty()->Result<(),io::Error>{
    if !io::stdin().is_terminal()||!io::stdout().is_terminal()||!io::stderr().is_terminal() {
        return Err(error("requires local foreground TTY"));
    }
    Ok(())
}
fn create_private(path: &Path) -> Result<(), io::Error> {
    fs::DirBuilder::new().mode(0o700).create(path)
}
/// Create empty isolated directories; never adopt or delete existing paths.
/// If a subsequent write fails, preserve the directories for manual review.
fn provision(dir: &Path, catalog: &mut Catalog, account: AccountKey) -> Result<(), io::Error> {
    if catalog.accounts().map_err(error)?.contains(&account) {
        return Err(error("profile already registered"));
    }
    // Reject non-normal account path components before any mkdir. The
    // account ID is a logical identifier, never a path traversal capability.
    let mut components = Path::new(account.account.as_str()).components();
    if !matches!(components.next(), Some(std::path::Component::Normal(_)))
        || components.next().is_some()
    {
        return Err(error("invalid account directory component"));
    }
    let parent = dir.join("claude-profile-homes");
    match create_private(&parent) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let parent = ai_ipc::linux::checked_directory(&parent).map_err(error)?;
    let home = parent.join(account.account.as_str());
    create_private(&home)?;
    let config = home.join("config");
    let temp = home.join("temp");
    create_private(&config)?;
    create_private(&temp)?;
    for path in [&home, &config, &temp] {
        if ai_ipc::linux::checked_directory(path).map_err(error)? != *path {
            return Err(error("noncanonical profile path"));
        }
    }
    let profile = Profile::new(account, &home, &config, &temp).map_err(error)?;
    catalog.register(profile).map_err(error)
}
/// No arbitrary JSON values, hashes, filesystem paths or model identifiers
/// are printed. These are declarations, not entitlement or effective state.
fn print_settings(inventory: &Inventory) {
    println!(
        "authorization=unverified effective_configuration=unverified model_availability=unknown"
    );
    for item in inventory.items() {
        println!(
            "source={:?} presence={:?} findings={:?} server_count={} prohibited={}",
            item.source, item.presence, item.findings, item.server_count, item.prohibited
        );
    }
    for option in inventory.declared_options() {
        println!(
            "source={:?} declared_model={:?} declared_effort={:?} declared_max_effort={:?} declared_permissions={:?} declared_model_count={:?} overrides={} fallback={} picker={}",
            option.source,
            option.model,
            option.effort,
            option.max_effort,
            option.permissions,
            option.declared_model_count,
            option.has_model_overrides,
            option.has_fallback,
            option.has_model_picker
        );
    }
}
/// Accepts only fixed operations, no caller-supplied owner or credentials.
fn apply(dir: &Path, owner: OwnerId, command: &str, rest: &[OsString]) -> Result<(), io::Error> {
    if !valid(command, rest) {
        return Err(error("invalid operation"));
    }
    let journal = Journal::open(dir).map_err(error)?;
    match (command, rest) {
        ("lab-claude-profile-list", []) => {
            let catalog = Catalog::open(journal, owner).map_err(error)?;
            for item in catalog.status().map_err(error)? {
                println!(
                    "account={} paths_available={} authorization=unverified",
                    item.account.account.as_str(),
                    item.paths_available
                );
            }
        }
        ("lab-claude-profile-inspect", [account, workspace])
        | ("lab-claude-profile-inspect", [account, workspace, _, _]) => {
            let account = key(&owner, account)?;
            let workspace =
                ai_ipc::linux::checked_directory(Path::new(workspace)).map_err(error)?;
            let managed = if let [_, _, _, path] = rest {
                Some(ai_ipc::linux::checked_directory(Path::new(path)).map_err(error)?)
            } else {
                None
            };
            let catalog = Catalog::open(journal, owner).map_err(error)?;
            let inventory = catalog
                .inspect_settings(&account, &workspace, managed.as_deref())
                .map_err(error)?;
            print_settings(&inventory);
        }
        ("lab-claude-profile-launch-preview",[account,exe,workspace,mode,_])=>{
            local_tty()?;
            let account=key(&owner,account)?;
            let mode=mode.to_str().and_then(external::Mode::parse).ok_or_else(||error("invalid fixed CLI mode"))?;
            let catalog=Catalog::open(journal,owner).map_err(error)?;
            let workspace=ai_ipc::linux::checked_directory(Path::new(workspace)).map_err(error)?;
            let preview=catalog.external_launch_preview(&account,Path::new(exe),&workspace,mode).map_err(error)?;
            println!("external_only=true executed=false authorization=unverified sha256={}",preview.sha256_hex());
            println!("{}",preview.command());
        }
        ("lab-claude-profile-run-external",[account,exe,workspace,mode,hash,_])=>{
            local_tty()?;
            let account=key(&owner,account)?;
            let mode=mode.to_str().and_then(external::Mode::parse).ok_or_else(||error("invalid fixed CLI mode"))?;
            let workspace=ai_ipc::linux::checked_directory(Path::new(workspace)).map_err(error)?;
            let mut catalog=Catalog::open(journal,owner).map_err(error)?;
            let preview=catalog.external_launch_preview(&account,Path::new(exe),&workspace,mode).map_err(error)?;
            let hash=hash.to_str().ok_or_else(||error("invalid reviewed hash"))?;
            let mut command=preview.foreground_command(hash).map_err(error)?;
            println!("Unmanaged official CLI: {mode:?}. Authenticate only in Claude Code's own flow. RustOllama does not capture prompts, responses or credentials. Verify the selected account and billing in the native UI.");
            println!("This is not registered account activation, and a native logout does not itself revoke local F01/F18 registration.");
            io::stdout().flush()?;
            catalog.begin_external_run(&account).map_err(error)?;
            let result=command.status()?;
            drop(catalog);
            println!("external_direct_child_exited=true process_tree_release=unverified external_fence=true");
            println!("Review and release the external fence only after all Claude processes and background sessions have exited.");
            println!("native_mode={mode:?} direct_exit_code={:?} authorization=unverified",result.code());
            if !mode.completed(result.code()){return Err(error("external CLI returned a non-success status"));}
        }
        ("lab-claude-profile-external-review",[])=>{
            let recovery=ExternalRecovery::inspect(journal,owner).map_err(error)?;
            println!("external_fence=true process_tree_release=unverified review_token={}",recovery.review().token);
        }
        ("lab-claude-profile-external-release",[token,_])=>{
            local_tty()?;
            let recovery=ExternalRecovery::inspect(journal,owner).map_err(error)?;
            let _catalog=recovery.release(token.to_str().ok_or_else(||error("invalid token"))?).map_err(error)?;
            println!("external_fence_released=true operator_confirmed=true process_tree_release=unverified");
        }
        ("lab-claude-profile-auth-report",[account,code])=>{
            let account=key(&owner,account)?;
            let catalog=Catalog::open(journal,owner).map_err(error)?;
            catalog.check_private_profile(&account).map_err(error)?;
            let mut bytes=Vec::new();
            io::stdin().lock().take((ai_provider_gateway::claude::manual::native::status::MAX_REPORT_BYTES+1) as u64).read_to_end(&mut bytes)?;
            let code=if code=="0"{0}else{1};
            let report=catalog.inspect_auth_report(&account,&bytes,code).map_err(error)?;
            println!("authorization=unverified reported_login={:?} reported_plan={:?} identity_present={} expiry_present={}",report.login,report.plan,report.identity_present,report.expiry_present);
        }
        ("lab-claude-profile-create", [account, _]) => {
            let mut catalog = Catalog::open(journal, owner.clone()).map_err(error)?;
            provision(dir, &mut catalog, key(&owner, account)?)?;
            println!("profile_registered=true directories_created=true authorization=unverified");
        }
        ("lab-claude-profile-add", [account, home, config, temp, _]) => {
            let home = ai_ipc::linux::checked_directory(Path::new(home)).map_err(error)?;
            let config = ai_ipc::linux::checked_directory(Path::new(config)).map_err(error)?;
            let temp = ai_ipc::linux::checked_directory(Path::new(temp)).map_err(error)?;
            let profile =
                Profile::new(key(&owner, account)?, &home, &config, &temp).map_err(error)?;
            let mut catalog = Catalog::open(journal, owner).map_err(error)?;
            catalog.register(profile).map_err(error)?;
            println!("profile_registered=true authorization=unverified");
        }
        ("lab-claude-profile-remove", [account, _]) => {
            let account = key(&owner, account)?;
            let mut catalog = Catalog::open(journal, owner).map_err(error)?;
            catalog.remove(&account).map_err(error)?;
            println!("profile_removed=true native_files_deleted=false");
        }
        ("lab-claude-profile-staging", []) => {
            let recovery = StagingRecovery::inspect(journal, owner).map_err(error)?;
            let review = recovery.review();
            println!(
                "staged_bytes={} committed_exists={} committed_profiles={} review_token={}",
                review.staged_bytes,
                review.committed_exists,
                review.committed_profiles,
                review.token
            );
        }
        ("lab-claude-profile-discard", [token, _]) => {
            let token = token
                .to_str()
                .ok_or_else(|| error("invalid review token"))?;
            if token.len() != 64
                || !token
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err(error("invalid review token"));
            }
            let recovery = StagingRecovery::inspect(journal, owner).map_err(error)?;
            let _catalog = recovery.discard(token).map_err(error)?;
            println!("staging_discarded=true committed_profiles_preserved=true");
        }
        _ => return Err(error("invalid operation")),
    }
    Ok(())
}
pub(super) async fn run(args: &[OsString]) -> Result<bool, Box<dyn std::error::Error>> {
    let [cmd, dir, rest @ ..] = args else {
        return Ok(false);
    };
    let Some(command) = cmd.to_str() else {
        return Ok(false);
    };
    if !valid(command, rest) {
        return Ok(false);
    }
    let dir = ai_ipc::linux::checked_directory(Path::new(dir))?;
    let uid = ai_ipc::linux::local_uid()?;
    // The existing instance lease prevents concurrent daemon/maintenance;
    // Journal's separate lease also excludes a native session owner.
    let db = Instance::open(&dir).await?;
    let result = async {
        let owner = db
            .local_owner_id(uid)
            .await?
            .ok_or(StoreError::OwnerBinding)?;
        apply(&dir, owner, command, rest)?;
        Ok::<(), Box<dyn std::error::Error>>(())
    }
    .await;
    db.close().await;
    result?;
    Ok(true)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::{os::unix::fs::PermissionsExt, path::PathBuf};
    fn private() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        fs::set_permissions(d.path(), fs::Permissions::from_mode(0o700)).unwrap();
        d
    }
    fn args(command: &str, root: &Path, rest: &[OsString]) -> Vec<OsString> {
        let mut a = vec![command.into(), root.as_os_str().into()];
        a.extend_from_slice(rest);
        a
    }
    fn profile_args(root: &Path) -> (Vec<OsString>, PathBuf) {
        let home = root.join("profile");
        let config = home.join("config");
        let temp = home.join("temp");
        for path in [&home, &config, &temp] {
            create_private(path).unwrap();
        }
        (
            vec![
                "account".into(),
                home.as_os_str().into(),
                config.into_os_string(),
                temp.into_os_string(),
                "--confirm".into(),
            ],
            home,
        )
    }
    #[test]
    fn native_auth_modes_require_explicit_foreground_confirmation(){
        let hash="a".repeat(64);
        for mode in ["auth-status","auth-login","auth-logout"]{
            let preview:Vec<OsString>=["account","/bin/claude","/workspace",mode,"--confirm"].into_iter().map(OsString::from).collect();
            assert!(valid("lab-claude-profile-launch-preview",&preview));
            let mut run:Vec<OsString>=["account","/bin/claude","/workspace",mode,&hash,"--confirm-unmanaged"].into_iter().map(OsString::from).collect();
            assert!(valid("lab-claude-profile-run-external",&run));
            run[5]="--confirm".into();
            assert!(!valid("lab-claude-profile-run-external",&run));
        }
    }
    #[tokio::test(flavor = "current_thread")]
    async fn offline_commands_require_bound_owner_and_both_leases() {
        let d = private();
        let root = fs::canonicalize(d.path()).unwrap();
        let db = Instance::initialize(&root).await.unwrap();
        db.close().await;
        let list = args("lab-claude-profile-list", &root, &[]);
        assert!(run(&list).await.is_err());
        let db = Instance::open(&root).await.unwrap();
        let owner = OwnerId::parse("owner").unwrap();
        let uid = ai_ipc::linux::local_uid().unwrap();
        db.bind_local_owner(uid, &owner).await.unwrap();
        assert_eq!(db.local_owner_id(uid).await.unwrap(), Some(owner.clone()));
        assert!(
            db.local_owner_id(uid.wrapping_add(1))
                .await
                .unwrap()
                .is_none()
        );
        assert!(run(&list).await.is_err());
        db.close().await;
        let journal = Journal::open(&root).unwrap();
        assert!(run(&list).await.is_err());
        drop(journal);
        assert!(run(&list).await.unwrap());
    }
    #[tokio::test(flavor = "current_thread")]
    async fn add_and_remove_only_registration() {
        let d = private();
        let root = fs::canonicalize(d.path()).unwrap();
        let db = Instance::initialize(&root).await.unwrap();
        let owner = OwnerId::parse("owner").unwrap();
        db.bind_local_owner(ai_ipc::linux::local_uid().unwrap(), &owner)
            .await
            .unwrap();
        db.close().await;
        let (mut values, home) = profile_args(&root);
        let confirm = values.pop().unwrap();
        assert!(
            !run(&args("lab-claude-profile-add", &root, &values))
                .await
                .unwrap()
        );
        values.push(confirm);
        assert!(
            run(&args("lab-claude-profile-add", &root, &values))
                .await
                .unwrap()
        );
        let c = Catalog::open(Journal::open(&root).unwrap(), owner.clone()).unwrap();
        assert_eq!(c.accounts().unwrap().len(), 1);
        drop(c);
        assert!(
            run(&args(
                "lab-claude-profile-remove",
                &root,
                &["account".into(), "--confirm".into()]
            ))
            .await
            .unwrap()
        );
        let c = Catalog::open(Journal::open(&root).unwrap(), owner).unwrap();
        assert!(c.accounts().unwrap().is_empty());
        assert!(home.join("config").is_dir());
    }
    #[tokio::test(flavor = "current_thread")]
    async fn staging_discard_requires_current_exact_review() {
        let d = private();
        let root = fs::canonicalize(d.path()).unwrap();
        let db = Instance::initialize(&root).await.unwrap();
        let owner = OwnerId::parse("owner").unwrap();
        db.bind_local_owner(ai_ipc::linux::local_uid().unwrap(), &owner)
            .await
            .unwrap();
        db.close().await;
        let staged = root.join("claude-profiles-v1.pending");
        fs::write(&staged, b"interrupted").unwrap();
        fs::set_permissions(&staged, fs::Permissions::from_mode(0o600)).unwrap();
        let recovery = StagingRecovery::inspect(Journal::open(&root).unwrap(), owner).unwrap();
        let token = recovery.review().token.clone();
        drop(recovery);
        assert!(
            run(&args(
                "lab-claude-profile-discard",
                &root,
                &["0".repeat(64).into(), "--confirm".into()]
            ))
            .await
            .is_err()
        );
        assert!(staged.exists());
        assert!(
            run(&args(
                "lab-claude-profile-discard",
                &root,
                &[token.into(), "--confirm".into()]
            ))
            .await
            .unwrap()
        );
        assert!(!staged.exists());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn create_from_scratch_and_remove_preserves_native_home() {
        let d = private();
        let root = fs::canonicalize(d.path()).unwrap();
        let db = Instance::initialize(&root).await.unwrap();
        let owner = OwnerId::parse("owner").unwrap();
        db.bind_local_owner(ai_ipc::linux::local_uid().unwrap(), &owner)
            .await
            .unwrap();
        db.close().await;
        let command = args(
            "lab-claude-profile-create",
            &root,
            &["fresh".into(), "--confirm".into()],
        );
        assert!(run(&command).await.unwrap());
        let home = root.join("claude-profile-homes/fresh");
        for path in [&home, &home.join("config"), &home.join("temp")] {
            assert_eq!(fs::metadata(path).unwrap().permissions().mode() & 0o077, 0);
        }
        assert!(run(&command).await.is_err());
        let c = Catalog::open(Journal::open(&root).unwrap(), owner.clone()).unwrap();
        assert_eq!(c.status().unwrap().len(), 1);
        assert!(c.status().unwrap()[0].paths_available);
        drop(c);
        assert!(
            run(&args(
                "lab-claude-profile-remove",
                &root,
                &["fresh".into(), "--confirm".into()]
            ))
            .await
            .unwrap()
        );
        assert!(home.join("config").is_dir());
        // A removed registration does not authorize adoption of its old home.
        assert!(run(&command).await.is_err());
    }
    #[tokio::test(flavor = "current_thread")]
    async fn create_refuses_existing_unregistered_home() {
        let d = private();
        let root = fs::canonicalize(d.path()).unwrap();
        let db = Instance::initialize(&root).await.unwrap();
        let owner = OwnerId::parse("owner").unwrap();
        db.bind_local_owner(ai_ipc::linux::local_uid().unwrap(), &owner)
            .await
            .unwrap();
        db.close().await;
        let parent = root.join("claude-profile-homes");
        create_private(&parent).unwrap();
        let home = parent.join("existing");
        create_private(&home).unwrap();
        fs::write(home.join("sentinel"), b"preserve").unwrap();
        assert!(
            run(&args(
                "lab-claude-profile-create",
                &root,
                &["existing".into(), "--confirm".into()]
            ))
            .await
            .is_err()
        );
        assert_eq!(fs::read(home.join("sentinel")).unwrap(), b"preserve");
        let c = Catalog::open(Journal::open(&root).unwrap(), owner).unwrap();
        assert!(c.accounts().unwrap().is_empty());
    }
}
