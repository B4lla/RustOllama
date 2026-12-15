//! Scoped Git HTTPS credential helper for the private tmpfs lease.
//! Only the durable vault callback can populate the pinned empty file.
//! Git's credential protocol carries the secret over its private stdio
//! pipe, never in argv/env/URLs/logs. Git internally invokes credential
//! helpers through its shell dispatcher; all arguments are closed ASCII
//! tokens with no shell syntax. The host MUST enforce immutable binaries,
//! exact egress, isolated config, private UID/namespace and handle policy.
use super::{Artifact, Lease, State, EphemeralCleanup, BoundaryObserver, ReadVerifier,
    GraphAttestor, ContainedGit, Error, check_time, private_file, private_dir, tmpfs,
    same, directory, BUDGET};
use super::super::graph::validate_repo;
use crate::credential_broker::{Access, Grant, Hash, GitAction, Operation, Live, Node,
    git_adapter::{Repository, Request, HostObservation, Invocation, Prepared},
    host::{Clock, RegisteredRun, Service},
    supervised::{Control, LaunchError, VaultGitSupervisor}};
use crate::credential_vault::OsStore;
use sha2::{Digest, Sha256};
use std::{fs::{self, File, OpenOptions}, io::{self, Read, Write},
    os::unix::{ffi::OsStrExt, fs::MetadataExt}, path::{Path, PathBuf},
    sync::Arc, time::{Duration, Instant}};
use tokio::sync::Mutex;

const MAX_SECRET: usize = 2560;
const MAX_REQUEST: usize = 4096;
const MAX_BINARY: u64 = 512 * 1024 * 1024;
fn invalid() -> io::Error { io::Error::new(io::ErrorKind::InvalidInput,"credential helper") }
fn safe_path(path: &Path) -> bool {
    path.is_absolute() && path.as_os_str().as_bytes().iter().all(|b|
        b.is_ascii_alphanumeric() || matches!(b,b'/'|b'-'|b'_'|b'.'))
}
fn token_valid(token: &[u8]) -> bool {
    !token.is_empty() && token.len() <= MAX_SECRET
        && token.iter().all(|b| b.is_ascii_alphanumeric() || matches!(b,b'_'|b'-'|b'.'))
}
fn helper_verified(path: &Path, digest: Hash) -> Result<(), Error> {
    if !safe_path(path) || path.file_name().and_then(|v| v.to_str()) != Some("credential-git-https")
        || fs::canonicalize(path).map_err(|_| Error::Configuration)? != path || digest == [0;32]
    {
        return Err(Error::Configuration);
    }
    let before = fs::symlink_metadata(path).map_err(|_| Error::Recovery)?;
    let mut file = File::open(path).map_err(|_| Error::Recovery)?;
    let meta = file.metadata().map_err(|_| Error::Recovery)?;
    if !same(&before,&meta) || !meta.is_file() || meta.len() == 0
        || meta.len() > MAX_BINARY || meta.mode() & 0o111 == 0
    { return Err(Error::Recovery); }
    let mut hash = Sha256::new();
    let mut buffer = [0;65536];
    let deadline = Instant::now()+Duration::from_secs(3);
    let mut total = 0u64;
    loop {
        check_time(deadline)?;
        let n = file.read(&mut buffer).map_err(|_| Error::Recovery)?;
        if n == 0 { break; }
        total += n as u64;
        if total > MAX_BINARY { return Err(Error::Recovery); }
        hash.update(&buffer[..n]);
    }
    let after = fs::symlink_metadata(path).map_err(|_| Error::Recovery)?;
    let actual: Hash = hash.finalize().into();
    if !same(&meta,&after) || after.len()!=total || total!=meta.len() || actual!=digest {
        return Err(Error::Recovery);
    }
    Ok(())
}

/// Host review of the installed helper and exact remote. Not a permission
/// mechanism; the daemon must enforce all three independent restrictions.
pub struct Review {
    pub repository: Repository,
    pub helper: PathBuf,
    pub helper_digest: Hash,
    pub immutable_helper_verified: bool,
    pub exclusive_credential_pipe_verified: bool,
    pub helper_namespace_verified: bool,
}
impl Review {
    fn check(&self, lease: &Lease) -> Result<(), Error> {
        let Operation::Git(op) = &lease.access.operation else { return Err(Error::Configuration); };
        if op.repository != self.repository.repository_id() || op.remote != self.repository.remote_id()
            || !self.immutable_helper_verified || !self.exclusive_credential_pipe_verified
            || !self.helper_namespace_verified || !safe_path(&lease.root)
            || lease.files.len()!=2 || !lease.files.contains_key(&Artifact::Credential)
            || !lease.files.contains_key(&Artifact::SessionMarker)
        { return Err(Error::Configuration); }
        helper_verified(&self.helper,self.helper_digest)
    }
}
impl<B: BoundaryObserver> EphemeralCleanup<B> {
    /// The lease contains two pinned empty 0600 files in the reviewed
    /// tmpfs. No vault bytes are written by this configuration step.
    pub fn with_https(mut self, review: Review) -> Result<Self,Error> {
        review.check(&self.lease)?;
        for pinned in self.lease.files.values() {
            if pinned.file.metadata().map_err(|_| Error::Recovery)?.len()!=0 {
                return Err(Error::Configuration);
            }
        }
        self.https=Some(review);
        self.https_required=true;
        Ok(self)
    }

    fn https_preflight(&self, grant: &Grant, access: &Access, staging: Hash, root: &Path)
        -> Result<(), Error>
    {
        if self.lease.grant != *grant { return Err(Error::Configuration); }
        self.lease.preflight(access, staging, root)?;
        let review = self.https.as_ref().ok_or(Error::Configuration)?;
        review.check(&self.lease)?;
        for pinned in self.lease.files.values() {
            if pinned.file.metadata().map_err(|_| Error::Recovery)?.len() != 0 {
                return Err(Error::Recovery);
            }
        }
        // Fetch starts with a repository already on disk: reject includes,
        // credential helper overrides, URL rewriting and nonlocal ODBs
        // before any token is written or network process started.
        if matches!(&access.operation, Operation::Git(op) if op.action == GitAction::Fetch) {
            validate_repo(&root.join("repository.git"))?;
        }
        Ok(())
    }

    fn provision(&mut self, grant: &Grant, access: &Access, staging: Hash,
        secret: &[u8], control: &Control) -> Result<Vec<String>, Error>
    {
        self.https_preflight(grant, access, staging, &self.lease.staging_root)?;
        let review=self.https.take().ok_or(Error::Configuration)?;
        let lease=&mut self.lease;
        if lease.grant!=*grant || lease.access!=*access || lease.staging!=staging
            || lease.state!=State::Ready || !token_valid(secret) || control.stop_requested()
        { return Err(Error::Configuration); }
        review.check(lease)?;
        lease.check_inventory(Instant::now()+BUDGET)?;
        let credential=lease.files.get(&Artifact::Credential).ok_or(Error::Recovery)?;
        let marker=lease.files.get(&Artifact::SessionMarker).ok_or(Error::Recovery)?;
        let cm=credential.file.metadata().map_err(|_| Error::Recovery)?;
        let mm=marker.file.metadata().map_err(|_| Error::Recovery)?;
        if cm.len()!=0 || mm.len()!=0 { return Err(Error::Recovery); }
        let mut output=OpenOptions::new().write(true)
            .open(lease.root.join(Artifact::Credential.name())).map_err(|_| Error::Recovery)?;
        let opened=output.metadata().map_err(|_| Error::Recovery)?;
        if !same(&cm,&opened) || !private_file(&opened,lease.uid,lease.mount.1)
            || opened.len()!=0 || control.stop_requested()
        { return Err(Error::Recovery); }
        // No truncate or replacement of an existing inode. Any partial
        // write leaves the durable Use intent and exact inventory for
        // explicit recovery; never retry the delivery.
        output.write_all(secret).map_err(|_| Error::Recovery)?;
        output.flush().map_err(|_| Error::Recovery)?;
        drop(output);
        lease.check_inventory(Instant::now()+BUDGET)?;
        if control.stop_requested() { return Err(Error::Recovery); }
        let url=review.repository.https_url();
        let path=url.strip_prefix("https://github.com/").ok_or(Error::Configuration)?;
        let helper=review.helper.to_str().ok_or(Error::Configuration)?;
        let root=lease.root.to_str().ok_or(Error::Configuration)?;
        // Git appends get/store/erase; only safe ASCII paths and numeric
        // identity tokens are interpolated, not the credential.
        let command=format!("{helper} {root} {path} {} {} {} {} {}",
            lease.uid,lease.mount.1,cm.ino(),mm.ino(),lease.directory.metadata()
                .map_err(|_| Error::Recovery)?.ino());
        Ok(vec!["-c".into(),"credential.helper=".into(),"-c".into(),
            format!("credential.helper={command}"),"-c".into(),
            "credential.username=x-access-token".into(),"-c".into(),
            "credential.useHttpPath=true".into(),"-c".into(),
            "core.hooksPath=/dev/null".into(),"-c".into(),
            "http.extraHeader=".into(),"-c".into(),
            "protocol.allow=never".into(),"-c".into(),
            "protocol.https.allow=always".into(),"-c".into(),
            "http.followRedirects=false".into(),"-c".into(),
            "http.sslVerify=true".into()])
    }

    /// On any failed provision/launch, close the delivery gate before
    /// attempting to truncate the secret. Never remove an unknown file
    /// or claim the process is dead; even successful revocation leaves
    /// the broker's durable hold and requires explicit reconciliation.
    fn revoke_failed_delivery(&mut self) -> Result<(), Error> {
        self.lease.state = State::Uncertain;
        let lease = &self.lease;
        lease.check_inventory(Instant::now()+BUDGET)?;
        let marker = lease.files.get(&Artifact::SessionMarker).ok_or(Error::Recovery)?;
        let credential = lease.files.get(&Artifact::Credential).ok_or(Error::Recovery)?;
        let marker_ino = marker.file.metadata().map_err(|_| Error::Recovery)?.ino();
        let credential_ino = credential.file.metadata().map_err(|_| Error::Recovery)?.ino();
        let mut claimed = checked_open(&lease.root,Artifact::SessionMarker,
            lease.uid,lease.mount.1,marker_ino,true).map_err(|_| Error::Recovery)?;
        // A helper currently owns the lock: do not race its read or wait
        // forever under the vault callback. Recovery must inspect the
        // original process tree and copies outside this inventory.
        fs2::FileExt::try_lock_exclusive(&claimed).map_err(|_| Error::Recovery)?;
        match claimed.metadata().map_err(|_| Error::Recovery)?.len() {
            0 => { claimed.write_all(b"1").map_err(|_| Error::Recovery)?;
                claimed.flush().map_err(|_| Error::Recovery)?; }
            1 => {},
            _ => return Err(Error::Recovery),
        }
        let file = checked_open(&lease.root,Artifact::Credential,
            lease.uid,lease.mount.1,credential_ino,true).map_err(|_| Error::Recovery)?;
        file.set_len(0).map_err(|_| Error::Recovery)?;
        if file.metadata().map_err(|_| Error::Recovery)?.len()!=0 {
            return Err(Error::Recovery);
        }
        lease.check_inventory(Instant::now()+BUDGET)
    }
}

impl<B: BoundaryObserver> VaultGitSupervisor
    for ContainedGit<ReadVerifier<GraphAttestor<EphemeralCleanup<B>>>>
{
    fn recovery_inventory(&self, grant: &Grant, prepared: &Prepared)
        -> Result<Option<crate::credential_broker::recovery::LinuxGitInventory>, LaunchError>
    {
        let Invocation::Git { staging, .. } = prepared.invocation() else {
            return Err(LaunchError::Unavailable);
        };
        let target = self.target.as_ref().ok_or(LaunchError::Unavailable)?;
        if !target.matches(prepared.access(), *staging) { return Err(LaunchError::Unavailable); }
        let cleanup = self.verifier.attestor.cleanup_ref();
        cleanup.https_preflight(grant,prepared.access(),*staging,&target.review.cwd)
            .map_err(|_| LaunchError::Unavailable)?;
        let inventory=super::restart::capture(&cleanup.lease).map_err(|_|LaunchError::Unavailable)?;
        self.restart_slot.as_ref().ok_or(LaunchError::Unavailable)?
            .claim(grant,prepared.access(),&inventory).map_err(|_|LaunchError::Unavailable)?;
        Ok(Some(inventory))
    }

    fn launch_with_secret(&mut self,grant:&Grant,prepared:&Prepared,secret:&[u8],
        control:Control)->Result<Hash,LaunchError>
    {
        let Invocation::Git { args,staging,.. }=prepared.invocation() else {
            return Err(LaunchError::Unavailable);
        };
        let target=self.target.as_ref().ok_or(LaunchError::Unavailable)?;
        if !target.matches(prepared.access(),*staging) || control.stop_requested()
            || control.deadline_ms()>prepared.deadline_ms()
        { return Err(LaunchError::Unavailable); }
        // Review the target and all observers before opening the delivery
        // gate. A provision failure is ambiguous, not a second attempt.
        let root = target.review.cwd.clone();
        crate::credential_broker::host::contained_git::PostconditionVerifier::preflight(
            &self.verifier, prepared.access(), *staging, &root)
            .map_err(|_| LaunchError::Unavailable)?;
        let inventory=super::restart::capture(&self.verifier.attestor.cleanup_ref().lease)
            .map_err(|_|LaunchError::Unavailable)?;
        let (execution,probe)=self.restart_slot.as_ref().ok_or(LaunchError::Unavailable)?
            .require_claimed(grant,prepared.access(),&inventory)
            .map_err(|_|LaunchError::Unavailable)?;
        if execution.path()!=target.review.group{
            return Err(LaunchError::Unavailable);
        }
        self.verifier.attestor.bind_probe_pin(probe).map_err(|_|LaunchError::Unavailable)?;
        self.execution_group=Some(execution);
        let provision = self.verifier.attestor.cleanup_mut()
            .provision(grant,prepared.access(),*staging,secret,&control);
        let mut scoped = match provision {
            Ok(args) => args,
            Err(_) => {
                let _ = self.verifier.attestor.cleanup_mut().revoke_failed_delivery();
                return Err(LaunchError::Uncertain);
            }
        };
        scoped.extend(args.iter().cloned());
        let launched = self.launch_exact(grant,prepared.access(),*staging,&scoped,
            prepared.deadline_ms(),control);
        if launched.is_err() {
            let _ = self.verifier.attestor.cleanup_mut().revoke_failed_delivery();
        }
        launched
    }
}
/// All reviews originate from the trusted local host, not IPC. The
/// composition checks their shared identity and opens the actual
/// staging/credential descriptors before any grant is redeemed.
pub struct SupervisorReview {
    pub execution: crate::credential_broker::local_process::TreeReview,
    pub probe: super::super::graph::Review,
    pub lease: super::Review,
    pub https: Review,
}

impl<B: BoundaryObserver> ContainedGit<ReadVerifier<GraphAttestor<EphemeralCleanup<B>>>> {
    pub fn from_https_review(
        review: SupervisorReview, request: &Request, boundary: B,
    ) -> Result<Self,Error>{
        use super::super::ReadStaging;
        use super::super::super::{Target,PostconditionVerifier};
        let SupervisorReview{execution,probe,lease,https}=review;
        let staging=match request {
            Request::Clone{staging,..}|Request::Fetch{staging,..}=>*staging,
            Request::PullRequestRead{..}=>return Err(Error::Configuration),
        };
        let operation=request.operation(&https.repository).map_err(|_|Error::Configuration)?;
        if lease.access.operation!=Operation::Git(operation) || lease.staging!=staging
            || execution.cwd!=lease.staging_root || probe.tree.cwd!=lease.staging_root
            || execution.program!=probe.git || execution.program_digest!=probe.git_digest
        {return Err(Error::Configuration);}
        let grant=lease.grant;
        let access=lease.access.clone();
        let root=lease.staging_root.clone();
        let staged=ReadStaging::open(root.clone(),&https.repository,request)?;
        // Check the installed helper before creating any inventory.
        helper_verified(&https.helper,https.helper_digest)?;
        let cleanup=EphemeralCleanup::new(Lease::prepare_https(lease)?,boundary).with_https(https)?;
        let verifier=ReadVerifier::new(staged,GraphAttestor::new(probe,cleanup)?);
        verifier.preflight(&access,staging,&root)?;
        let target=Target::new(access,staging,execution)?;
        let result=Self::new(target,verifier);
        // Check real group identities and empty initial inventory, not
        // just boolean review fields. No retained slot is claimed here.
        let _=result.retain_restart_custody(&grant)?;
        Ok(result)
    }

    /// Acquire before redeem/launch. The authenticated daemon retains
    /// the returned guard outside the replaceable service. No recovery
    /// by reopening a path and pretending it was continuously owned.
    pub fn retain_restart_custody(&self, grant:&Grant)
        -> Result<super::restart::Custody,Error>{
        let target=self.target.as_ref().ok_or(Error::Configuration)?;
        let graph=&self.verifier.attestor;
        let cleanup=graph.cleanup_ref();
        cleanup.https_preflight(grant,&target.access,target.staging,&target.review.cwd)?;
        target.review.validate().map_err(|_|Error::Configuration)?;
        let probe=graph.preflight_probe(&target.review)?;
        super::restart::Custody::pin(&cleanup.lease,&target.review.group,probe)
    }

    pub async fn start_vault_read<S:OsStore>(
        mut self, service:Arc<Mutex<Service<S>>>,clock:&impl Clock,grant:Grant,peer:Node,
        live:&Live,repo:&Repository,request:&Request,host:&HostObservation,
        custody:&super::restart::CustodySlot,
    )->Result<RegisteredRun<S,Self>,Error> {
        let op=request.operation(repo).map_err(|_|Error::Configuration)?;
        let target=self.target.as_ref().ok_or(Error::Configuration)?;
        if !matches!(op.action,GitAction::Clone|GitAction::Fetch)
            || !target.matches_host(live,&op,host)
        { return Err(Error::Configuration); }
        super::super::super::PostconditionVerifier::preflight(&self.verifier,
            &target.access,target.staging,&target.review.cwd)?;
        self.verifier.attestor.cleanup_ref().https_preflight(&grant, &target.access,
            target.staging, &target.review.cwd)?;
        // The authority, not the caller, owns the single slot. Reserve
        // under the same mutex used by review/redeem/shutdown so that
        // another job cannot slip between custody and grant redemption.
        {
            let authority=service.lock().await;
            if !authority.available() || authority.reconciliation_required()
                || !authority.git_custody().same_slot(custody)
            {return Err(Error::Recovery);}
            custody.retain(self.retain_restart_custody(&grant)?)?;
        }
        self.restart_slot=Some(custody.clone());
        RegisteredRun::start_custodied_vault_git(service,clock,grant,peer,live,
            repo,request,host,self,custody).await
    }
}

// Bounded, zeroed-on-drop protocol buffers; best effort, not locked RAM.
struct Buffer(Vec<u8>);
impl Drop for Buffer {
    fn drop(&mut self) { self.0.fill(0); std::hint::black_box(&mut self.0); }
}
/// One bounded credential protocol frame. Stop at the blank line,
/// even if Git keeps stdin open; EOF after a complete final line is
/// accepted. Allocate once, and zero the entire initialized buffer on
/// drop. Do not retain bytes beyond the protocol boundary.
fn read_frame(mut input:impl Read)->io::Result<Buffer>{
    let mut buffer=Buffer(Vec::with_capacity(MAX_REQUEST));
    let mut byte=[0u8;1];
    let mut line_empty=true;
    loop {
        let n=match input.read(&mut byte) {
            Err(e) if e.kind()==io::ErrorKind::Interrupted=>continue,
            result=>result?,
        };
        if n==0 {
            if buffer.0.last()!=Some(&b'\n'){return Err(invalid());}
            if buffer.0.len()==MAX_REQUEST{return Err(invalid());}
            buffer.0.push(b'\n');
            return Ok(buffer);
        }
        let b=byte[0];
        byte.fill(0);
        if buffer.0.len()==MAX_REQUEST{return Err(invalid());}
        buffer.0.push(b);
        if b==b'\n' {
            if line_empty{return Ok(buffer);}
            line_empty=true;
        }else{line_empty=false;}
    }
}

fn request_matches(bytes:&[u8],path:&str)->bool {
    let Ok(input)=std::str::from_utf8(bytes) else { return false; };
    let Some(input)=input.strip_suffix("\n\n") else { return false; };
    let (mut protocol,mut host,mut repo,mut user)=(false,false,false,false);
    for line in input.split('\n') {
        match line.split_once('=') {
            Some(("protocol","https")) if !protocol=>protocol=true,
            Some(("host","github.com")) if !host=>host=true,
            Some(("path",v)) if !repo && v==path=>repo=true,
            Some(("username","x-access-token")) if !user=>user=true,
            _=>return false,
        }
    }
    protocol && host && repo
}
fn checked_open(root:&Path,kind:Artifact,uid:u32,dev:u64,ino:u64,write:bool)->io::Result<File>{
    let path=root.join(kind.name());
    let meta=fs::symlink_metadata(&path)?;
    if !private_file(&meta,uid,dev)||meta.ino()!=ino { return Err(invalid()); }
    let file=OpenOptions::new().read(true).write(write).open(path)?;
    let actual=file.metadata()?;
    if !same(&actual,&meta)||!private_file(&actual,uid,dev) { return Err(invalid()); }
    Ok(file)
}

fn consume_token(mut file: File) -> io::Result<Buffer> {
    let mut secret=Buffer(vec![0;MAX_SECRET+1]);
    // Fixed-size read buffer, no reallocations containing the secret.
    let read=(||->io::Result<usize>{
        let mut used=0;
        while used<secret.0.len(){
            match file.read(&mut secret.0[used..]){
                Ok(0)=>break,
                Ok(n)=>used+=n,
                Err(e) if e.kind()==io::ErrorKind::Interrupted=>continue,
                Err(e)=>return Err(e),
            }
        }
        Ok(used)
    })();
    // Remove readable bytes BEFORE emitting anything to Git; retain the
    // empty original inode for exact cleanup. The caller holds the lock.
    file.set_len(0)?;
    let used=read?;
    secret.0.truncate(used);
    if file.metadata()?.len()!=0 || !token_valid(&secret.0) { return Err(invalid()); }
    Ok(secret)
}

/// Private helper entry point. Store/erase never persist or remove data:
/// only the owning supervisor may clear the pinned inventory. Get claims
/// the marker once under a file lock before reading any credential bytes.
#[doc(hidden)]
pub fn helper_main()->io::Result<()> {
    let args:Vec<String>=std::env::args().skip(1).take(9).collect();
    if args.len()!=8 { return Err(invalid()); }
    let root=Path::new(&args[0]);
    let path=&args[1];
    let uid=args[2].parse::<u32>().map_err(|_|invalid())?;
    let dev=args[3].parse::<u64>().map_err(|_|invalid())?;
    let cred=args[4].parse::<u64>().map_err(|_|invalid())?;
    let marker=args[5].parse::<u64>().map_err(|_|invalid())?;
    let dir_ino=args[6].parse::<u64>().map_err(|_|invalid())?;
    if !safe_path(root)||!path.ends_with(".git")||
        !path.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'/'|b'-'|b'_'|b'.'))
    { return Err(invalid()); }
    let action = args[7].as_str();
    if !matches!(action,"get"|"store"|"erase") { return Err(invalid()); }
    // Git can send a password back on store/erase. Drain bounded input
    // without printing, persisting or retaining it; closing stdin without
    // reading can otherwise break the credential protocol.
    if action != "get" {
        let _ignored=read_frame(io::stdin().lock())?;
        return Ok(());
    }
    let dir=directory(root).map_err(|_|invalid())?;
    let meta=dir.metadata()?;
    if !private_dir(&meta,uid)||meta.dev()!=dev||meta.ino()!=dir_ino
        ||tmpfs(root).map_err(|_|invalid())?.1!=dev
    { return Err(invalid()); }
    let input=read_frame(io::stdin().lock())?;
    if !request_matches(&input.0,path){return Err(invalid());}
    let mut claimed=checked_open(root,Artifact::SessionMarker,uid,dev,marker,true)?;
    fs2::FileExt::try_lock_exclusive(&claimed)?;
    if claimed.metadata()?.len()!=0 {return Err(invalid());}
    claimed.write_all(b"1")?;
    claimed.flush()?;
    let file=checked_open(root,Artifact::Credential,uid,dev,cred,true)?;
    let secret=consume_token(file)?;
    let mut out=io::stdout().lock();
    out.write_all(b"username=x-access-token\npassword=")?;
    out.write_all(&secret.0)?;
    out.write_all(b"\n\n")?;
    out.flush()
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn protocol_stops_at_blank_line_and_accepts_eof_frame()->io::Result<()>{
        let mut stream=io::Cursor::new(b"protocol=https\n\ntrailing");
        assert_eq!(read_frame(&mut stream)?.0,b"protocol=https\n\n");
        assert_eq!(stream.position(),16);
        assert_eq!(read_frame(&b"protocol=https\n"[..])?.0,b"protocol=https\n\n");
        assert!(read_frame(&b"protocol=https"[..]).is_err());
        assert!(read_frame(&vec![b'a';MAX_REQUEST+1][..]).is_err());
        Ok(())
    }
    #[test]
    fn exact_https_repository_only(){
        let good=b"protocol=https\nhost=github.com\npath=example/project.git\n\n";
        assert!(request_matches(good,"example/project.git"));
        assert!(!request_matches(good,"example/other.git"));
        assert!(!request_matches(b"protocol=http\nhost=github.com\npath=example/project.git\n\n","example/project.git"));
        assert!(!request_matches(b"protocol=https\nhost=github.com\npath=example/project.git\nhost=evil.example\n\n","example/project.git"));
    }
    #[test]
    fn consumed_token_leaves_original_inode_empty() -> io::Result<()> {
        let temp=tempfile::tempfile()?;
        let mut writer=temp.try_clone()?;
        writer.write_all(b"fixture-token")?;
        writer.flush()?;
        use std::io::{Seek,SeekFrom};
        writer.seek(SeekFrom::Start(0))?;
        let token=consume_token(writer)?;
        assert_eq!(token.0,b"fixture-token");
        assert_eq!(temp.metadata()?.len(),0);
        Ok(())
    }
    #[test]
    fn token_and_shell_path_are_restricted(){
        assert!(token_valid(b"fixture-token_123"));
        assert!(!token_valid(b"bad\npassword=x"));
        assert!(!safe_path(Path::new("/tmp/a;evil")));
        assert!(!safe_path(Path::new("/tmp/a b")));
    }
}
