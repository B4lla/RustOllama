//! Linux principal-local implementation of the official Codex OAuth
//! platform. Relies on the actual gated App Server's account/read response,
//! not email, token files or a caller's assertion of successful login.
//! Scope: reviewed personal ChatGPT subscriptions with a private file-backed
//! CODEX_HOME. Managed workspace routing and other storage modes fail closed.
//! Native files stay with Codex; this module never reads their contents.
use super::{Error, cgroup, hash_file, onboarding, logout};
use crate::{AccountKey, Billing, codex::{account_registry::Platform, checkpoint::Anchor,
    wire_v2::{auth, startup}}, lifecycle::Digest};
use ai_domain::EvidenceId;
use sha2::{Digest as _, Sha256};
use std::{collections::{BTreeMap, BTreeSet}, fs, os::unix::fs::MetadataExt,
    path::{Path, PathBuf}, process::{Child, Command, Stdio}};

type Result<T> = std::result::Result<T, Error>;
fn digest(domain: &[u8], values: &[&[u8]]) -> Digest {
    let mut h = Sha256::new(); h.update(domain);
    for value in values { h.update((value.len() as u64).to_le_bytes()); h.update(value); }
    h.finalize().into()
}
fn evidence(kind: &str, values: &[&[u8]]) -> Result<EvidenceId> {
    let bytes = digest(b"rust-ai/codex-linux-proof/v1", values);
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    EvidenceId::parse(&format!("linux-{kind}-{hex}")).map_err(|_| Error::Review)
}
fn local_uid() -> Result<u32> {
    // Tokio's safe SO_PEERCRED wrapper; the socket is never used for I/O.
    let (a, _b) = tokio::net::UnixStream::pair().map_err(|_| Error::Io)?;
    Ok(a.peer_cred().map_err(|_| Error::Io)?.uid())
}
fn exact(path: &Path) -> Result<fs::Metadata> {
    if !path.is_absolute() || fs::canonicalize(path).map_err(|_| Error::Path)? != path {
        return Err(Error::Path);
    }
    let metadata = fs::symlink_metadata(path).map_err(|_| Error::Path)?;
    if metadata.file_type().is_symlink() { return Err(Error::Path); }
    Ok(metadata)
}
fn private_dir(path: &Path, uid: u32) -> Result<fs::Metadata> {
    let metadata = exact(path)?;
    if !metadata.is_dir() || metadata.uid() != uid || metadata.mode() & 0o077 != 0 {
        return Err(Error::Path);
    }
    Ok(metadata)
}
fn private_file(path: &Path, uid: u32, limit: u64) -> Result<fs::Metadata> {
    let metadata = exact(path)?;
    if !metadata.is_file() || metadata.uid() != uid || metadata.mode() & 0o077 != 0
        || metadata.nlink() != 1 || metadata.len() == 0 || metadata.len() > limit {
        return Err(Error::Path);
    }
    Ok(metadata)
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp { dev: u64, ino: u64, size: u64, mtime: i64, ns: i64, ctime: i64, cns: i64 }
impl Stamp {
    fn of(m: &fs::Metadata) -> Self {
        Self { dev:m.dev(), ino:m.ino(), size:m.len(), mtime:m.mtime(), ns:m.mtime_nsec(),
            ctime:m.ctime(), cns:m.ctime_nsec() }
    }
}
struct Artifact { path: PathBuf, stamp: Stamp, sha: Digest }
impl Artifact {
    fn read(path: &Path, sha: Digest) -> Result<Self> {
        let before = exact(path)?;
        if !before.is_file() || before.uid() != 0 || before.mode() & 0o022 != 0
            || before.mode() & 0o111 == 0 || sha == [0;32] { return Err(Error::Path); }
        for parent in path.ancestors().skip(1) {
            let m = exact(parent)?;
            if !m.is_dir() || m.uid() != 0 || m.mode() & 0o022 != 0 { return Err(Error::Path); }
        }
        let stamp = Stamp::of(&before);
        if hash_file(path)? != sha || Stamp::of(&exact(path)?) != stamp {
            return Err(Error::ChangedExecutable);
        }
        Ok(Self { path:path.into(), stamp, sha })
    }
    fn check(&self) -> Result<()> {
        let m = exact(&self.path)?;
        if m.uid() != 0 || m.mode() & 0o022 != 0 || Stamp::of(&m) != self.stamp {
            return Err(Error::ChangedExecutable);
        }
        Ok(())
    }
}

/// Independently reviewed release configuration, not supplied by IPC.
/// The configuration file must be pinned to the reviewed policy: native
/// ChatGPT login, ordinary subscription only, private file-backed auth,
/// no custom endpoint, workspace routing, plugins or API fallback.
pub struct Policy {
    pub account: AccountKey,
    pub release: Digest,
    pub schema: Digest,
    pub policy_revision: Digest,
    pub config_sha256: Digest,
    pub executable_sha256: Digest,
    pub browser: PathBuf,
    pub browser_sha256: Digest,
    pub official_client_id: String,
    pub redirect_uri: String,
    pub allowed_personal_plans: BTreeSet<String>,
}
fn decode_component(s: &str) -> Option<String> {
    let b = s.as_bytes(); let mut out = Vec::with_capacity(b.len()); let mut i=0;
    while i<b.len() {
        match b[i] {
            b'%' => {
                let digits = std::str::from_utf8(b.get(i+1..i+3)?).ok()?;
                out.push(u8::from_str_radix(digits,16).ok()?); i+=3;
            }
            b'+' => { out.push(b' '); i+=1; }
            x => { out.push(x); i+=1; }
        }
    }
    let s = String::from_utf8(out).ok()?;
    (!s.chars().any(char::is_control)).then_some(s)
}
fn opaque(s: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b,b'-'|b'_'|b'.'|b'~'))
}
fn loopback_redirect(s: &str) -> bool {
    // Exact pinned http loopback callback, never a remote URL or wildcard.
    let Some(rest) = s.strip_prefix("http://localhost:").or_else(||s.strip_prefix("http://127.0.0.1:")) else { return false; };
    let Some((port,path)) = rest.split_once('/') else { return false; };
    port.parse::<u16>().is_ok_and(|p|p>=1024) && !path.is_empty() && path.len()<=256
        && path.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b,b'/'|b'-'|b'_'))
}
fn oauth_url(url: &str, client: &str, redirect: &str) -> bool {
    let Some(query) = url.strip_prefix("https://auth.openai.com/oauth/authorize?") else { return false; };
    if url.len()>8192 || !url.bytes().all(|b| b.is_ascii_graphic() && b!=b'\\' && b!=b'#') { return false; }
    let mut fields = BTreeMap::new();
    for pair in query.split('&') {
        let Some((name,value))=pair.split_once('=') else {return false;};
        let (Some(name),Some(value))=(decode_component(name),decode_component(value)) else {return false;};
        if fields.len()>=32 || !opaque(&name,1,128) || fields.insert(name,value).is_some() { return false; }
    }
    let field = |key| fields.get(key).map(String::as_str);
    field("client_id")==Some(client) && field("redirect_uri")==Some(redirect)
        && field("response_type")==Some("code") && field("code_challenge_method")==Some("S256")
        && field("code_challenge").is_some_and(|s| opaque(s,43,128))
        && field("state").is_some_and(|s| opaque(s,16,512))
        && !fields.keys().any(|k| matches!(k.as_str(),"client_secret"|"access_token"|"id_token"|"request_uri"|"request"|"resource"|"audience"))
}
fn identity(account: &AccountKey, user: &str) -> Digest {
    digest(b"rust-ai/codex-personal-identity/v1", &[account.owner.as_str().as_bytes(),
        account.provider.as_str().as_bytes(),user.as_bytes()])
}
/// Stable opaque identity for a private directory on this OS installation.
/// A relocated or replaced profile requires explicit recovery, not reuse.
pub fn profile_identity(path: &Path) -> Result<Digest> {
    let uid=local_uid()?;
    private_dir(path.parent().ok_or(Error::Path)?,uid)?;
    let m=private_dir(path,uid)?;
    let name=path.to_str().ok_or(Error::Path)?;
    Ok(digest(b"rust-ai/codex-linux-profile/v1",&[name.as_bytes(),&uid.to_le_bytes(),&m.dev().to_le_bytes(),&m.ino().to_le_bytes()]))
}
/// Provision only a NEW dedicated profile under an already reviewed private
/// directory outside backup scope. Never copy or import another account's
/// native auth.json. The caller provides the pinned, reviewed config bytes.
pub fn create_profile(parent:&Path, account:&AccountKey, config:&[u8],
    expected_config:Digest, confirmed:bool)->Result<(PathBuf,Digest)> {
    use std::{io::Write,os::unix::fs::{DirBuilderExt,OpenOptionsExt}};
    let uid=local_uid()?;
    private_dir(parent,uid)?;
    let actual:Digest=Sha256::digest(config).into();
    if !confirmed || uid==0 || account.provider.as_str()!="codex"
        || config.is_empty() || config.len()>64*1024 || expected_config!=actual {return Err(Error::Review);}
    let key=digest(b"rust-ai/codex-profile-directory/v1",&[account.owner.as_str().as_bytes(),account.account.as_str().as_bytes()]);
    let suffix:String=key.iter().map(|b|format!("{b:02x}")).collect();
    let path=parent.join(format!("profile-{suffix}"));
    let mut builder=fs::DirBuilder::new(); builder.mode(0o700);
    builder.create(&path).map_err(|_|Error::Io)?;
    private_dir(&path,uid)?;
    let file=path.join("config.toml");
    let mut output=fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&file).map_err(|_|Error::Io)?;
    output.write_all(config).and_then(|_|output.sync_all()).map_err(|_|Error::Io)?;
    private_file(&file,uid,64*1024)?;
    fs::File::open(&path).and_then(|f|f.sync_all()).map_err(|_|Error::Io)?;
    fs::File::open(parent).and_then(|f|f.sync_all()).map_err(|_|Error::Io)?;
    let id=profile_identity(&path)?;
    Ok((path,id))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase { Fresh, Initialized, BrowserOpened, Verified, Exited, Activated, Uncertain }

/// An actual per-enrollment host with independent cgroup read handles.
/// Physical membership/stdio correlation remains enforced by LoginProcess.
/// The caller has reviewed delegation/escape restrictions (not a sandbox).
pub struct LinuxEnrollment {
    review: auth::Review, fingerprint: Digest, uid: u32, root: PathBuf, root_dev: u64,
    root_ino: u64, config: Stamp, policy: Policy, executable: Artifact, browser: Artifact,
    group: cgroup::Witness, phase: Phase, last_now: u64, pending_url: Option<Digest>,
    opener: Option<Child>, identity: Option<Digest>, verified_evidence: Option<EvidenceId>,
}
impl LinuxEnrollment {
    pub fn new(prepared: &onboarding::Prepared, policy: Policy, group: cgroup::Witness) -> Result<Self> {
        let review=prepared.review();
        if review.account!=policy.account || review.release!=policy.release || review.schema!=policy.schema
            || review.policy_revision!=policy.policy_revision || prepared.binary()!=policy.executable_sha256
            || group.fingerprint()!=prepared.fingerprint()
            || !opaque(&policy.official_client_id,8,256) || !loopback_redirect(&policy.redirect_uri)
            || policy.allowed_personal_plans.is_empty() || policy.allowed_personal_plans.len()>16
            || policy.allowed_personal_plans.iter().any(|p| !opaque(p,1,64) || matches!(p.as_str(),"unknown"|"free"|"team"|"business"|"enterprise"|"edu"))
            || policy.config_sha256==[0;32] { return Err(Error::Review); }
        let uid=local_uid()?;
        let root=prepared.profile().to_owned();
        if uid==0 || profile_identity(&root)?!=review.profile_root {return Err(Error::Review);}
        private_dir(root.parent().ok_or(Error::Path)?,uid)?;
        let meta=private_dir(&root,uid)?;
        let config_path=root.join("config.toml");
        let config=Stamp::of(&private_file(&config_path,uid,64*1024)?);
        if hash_file(&config_path)?!=policy.config_sha256
            || Stamp::of(&private_file(&config_path,uid,64*1024)?)!=config { return Err(Error::Review); }
        // Fresh dedicated profile: no preexisting credentials, cache,
        // plugins, skill scripts, arbitrary config overlays or auth state.
        let mut entries=fs::read_dir(&root).map_err(|_| Error::Path)?;
        if entries.next().transpose().map_err(|_|Error::Io)?.is_none_or(|e|e.file_name()!="config.toml")
            || entries.next().is_some() { return Err(Error::Review); }
        let executable=Artifact::read(prepared.executable(),policy.executable_sha256)?;
        let browser=Artifact::read(&policy.browser,policy.browser_sha256)?;
        let mut group=group;
        if !group.empty()? {return Err(Error::Review);}
        Ok(Self {review:review.clone(),fingerprint:prepared.fingerprint(),uid,root,root_dev:meta.dev(),
            root_ino:meta.ino(),config,policy,executable,browser,group,phase:Phase::Fresh,last_now:0,
            pending_url:None,opener:None,identity:None,verified_evidence:None})
    }
    fn files(&self)->Result<()> {
        let root=private_dir(&self.root,self.uid)?;
        private_dir(self.root.parent().ok_or(Error::Path)?,self.uid)?;
        if root.dev()!=self.root_dev || root.ino()!=self.root_ino
            || Stamp::of(&private_file(&self.root.join("config.toml"),self.uid,64*1024)?)!=self.config {
            return Err(Error::Review);
        }
        if profile_identity(&self.root)?!=self.review.profile_root {return Err(Error::Review);}
        self.executable.check()
    }
    fn credentials_present(&self)->Result<()> {
        // Existence/private metadata only: do not open, parse, copy, hash,
        // expose or move native credential contents. Account proof comes
        // from the pinned live RPC after official OAuth, not this file.
        private_file(&self.root.join("auth.json"),self.uid,1024*1024)?;
        Ok(())
    }
    fn exact_prepared(&self,p:&onboarding::Prepared)->bool {
        p.review()==&self.review && p.fingerprint()==self.fingerprint && p.profile()==self.root
            && p.executable()==self.executable.path && p.binary()==self.executable.sha
    }
    fn opener_ok(&mut self)->bool {
        let Some(child)=&mut self.opener else {return false;};
        match child.try_wait() { Ok(None)=>true, Ok(Some(status))=>status.success(), Err(_)=>false }
    }
    fn current(&mut self,review:&auth::Review,now:u64)->Result<()> {
        if review!=&self.review || now<self.last_now || now<review.observed_ms || now>=review.expires_ms
            || self.phase==Phase::Uncertain || local_uid()?!=self.uid {return Err(Error::Review);}
        self.files()?;
        self.last_now=now;
        if matches!(self.phase,Phase::Exited|Phase::Activated) {
            if !self.group.empty()? {return Err(Error::Review);}
            self.credentials_present()?;
        }
        Ok(())
    }
}
impl auth::Host for LinuxEnrollment {
    fn revalidate(&mut self,review:&auth::Review,now:u64)->bool {
        self.current(review,now).is_ok()
    }
    fn verify_oauth_url(&mut self,url:&str,review:&auth::Review)->bool {
        if review!=&self.review || self.phase!=Phase::Initialized || self.opener.is_some()
            || !oauth_url(url,&self.policy.official_client_id,&self.policy.redirect_uri)
            || self.browser.check().is_err() {return false;}
        let hash=digest(b"rust-ai/codex-browser-url/v1",&[url.as_bytes()]);
        if self.pending_url.is_some_and(|p|p!=hash) {return false;}
        self.pending_url=Some(hash);
        true
    }
    fn open_browser(&mut self,url:&str)->std::result::Result<(),auth::Error> {
        if self.phase!=Phase::Initialized || self.opener.is_some()
            || self.pending_url.take()!=Some(digest(b"rust-ai/codex-browser-url/v1",&[url.as_bytes()]))
            || self.browser.check().is_err() {return Err(auth::Error::Review);}
        // Separate system browser opener, not a shell or the provider's
        // isolated child. Inherit only desktop-session routing variables.
        let mut cmd=Command::new(&self.browser.path);
        cmd.arg(url).env_clear().env("PATH","/usr/bin:/bin")
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        for key in ["DISPLAY","WAYLAND_DISPLAY","XDG_RUNTIME_DIR","DBUS_SESSION_BUS_ADDRESS","HOME","XDG_CURRENT_DESKTOP"] {
            if let Some(value)=std::env::var_os(key) {cmd.env(key,value);}
        }
        self.opener=Some(cmd.spawn().map_err(|_|auth::Error::Io)?);
        self.phase=Phase::BrowserOpened;
        Ok(())
    }
    fn verify_account(&mut self,review:&auth::Review,account:auth::AccountView<'_>)
        ->std::result::Result<auth::Verification,auth::Error> {
        if review!=&self.review || self.phase!=Phase::BrowserOpened || !self.opener_ok()
            || self.files().is_err() || !matches!(self.group.empty(),Ok(false))
            || account.workspace_name.is_some() || !self.policy.allowed_personal_plans.contains(account.plan_type)
            || !opaque(account.user_id,1,256) {return Err(auth::Error::Review);}
        let id=identity(&review.account,account.user_id);
        if review.expected_identity.is_some_and(|expected|expected!=id) {return Err(auth::Error::Review);}
        let proof=evidence("account",&[&self.fingerprint,&id,&self.last_now.to_le_bytes()]).map_err(|_|auth::Error::Review)?;
        self.identity=Some(id); self.verified_evidence=Some(proof.clone()); self.phase=Phase::Verified;
        Ok(auth::Verification {account:review.account.clone(),identity:id,profile_root:review.profile_root,
            policy_revision:review.policy_revision,billing:Billing::Subscription,evidence:proof,
            registry_slot_verified:true,official_route_verified:true,zero_additional_api_cost:true,workspace_routing_verified:true})
    }
}
impl Platform for LinuxEnrollment {
    fn verify_initialized(&mut self,p:&onboarding::Prepared,response:&startup::InitializeResponse)->bool {
        if !self.exact_prepared(p) || self.phase!=Phase::Fresh || self.files().is_err()
            || !matches!(self.group.empty(),Ok(false)) || response.platform_os()!="linux"
            || Path::new(response.codex_home())!=self.root {return false;}
        self.phase=Phase::Initialized; true
    }
    fn verify_exit(&mut self,p:&onboarding::Prepared,claim:&EvidenceId,exit:onboarding::Exit,successful:bool,now:u64)->Result<EvidenceId> {
        if !self.exact_prepared(p) || self.phase!=Phase::Verified || !successful
            || self.identity.is_none() || self.verified_evidence.is_none() || !self.group.empty()? {
            return Err(Error::Review);
        }
        self.files()?; self.credentials_present()?;
        let code=exit.code.unwrap_or(i32::MIN).to_le_bytes();
        let proof=evidence("exit",&[&self.fingerprint,claim.as_str().as_bytes(),&code,&now.to_le_bytes()])?;
        self.phase=Phase::Exited; Ok(proof)
    }
    fn verify_activation(&mut self,p:&onboarding::Prepared,claim:&EvidenceId,staged:&EvidenceId,anchor:Anchor,now:u64)->Result<EvidenceId> {
        if !self.exact_prepared(p) || self.phase!=Phase::Exited || !self.group.empty()?
            || anchor.sequence==0 || anchor.tail==[0;32] || !self.opener_ok() {return Err(Error::Review);}
        self.files()?; self.credentials_present()?;
        let proof=evidence("activate",&[&self.fingerprint,claim.as_str().as_bytes(),staged.as_str().as_bytes(),
            &anchor.sequence.to_le_bytes(),&anchor.tail,&now.to_le_bytes()])?;
        self.phase=Phase::Activated; Ok(proof)
    }
    fn uncertainty(&mut self,_:&onboarding::Prepared,_:&EvidenceId) {
        self.phase=Phase::Uncertain; self.pending_url=None; self.identity=None;
        // Never kill a separate user browser or erase native credentials.
        // Journal and registry keep the failed enrollment fenced.
        if let Some(child)=&mut self.opener {let _=child.try_wait();}
    }
}
/// Linux logout uses the exact same profile/identity derivation, verified
/// signed-out RPC and an independent empty cgroup. Never erase credentials
/// to simulate a successful logout. The service verifies central revocation.
pub struct LinuxLogout {
    account:AccountKey, fingerprint:Digest, profile:Digest, root:PathBuf,
    uid:u32, config:Stamp, policy:Policy, executable:Artifact,
    group:cgroup::Witness, last_now:u64, initialized:bool, identity_checked:bool,
    exit_verified:bool,
}
impl LinuxLogout {
    pub fn new(p:&logout::Prepared,policy:Policy,mut group:cgroup::Witness)->Result<Self> {
        let r=p.review(); let uid=local_uid()?; let fingerprint=p.fingerprint().map_err(|_|Error::Review)?;
        if uid==0 || r.account!=policy.account || r.release!=policy.release || r.schema!=policy.schema
            || r.policy!=policy.policy_revision || p.binary()!=policy.executable_sha256
            || group.fingerprint()!=fingerprint || !group.empty()? || profile_identity(p.profile())?!=r.profile {
            return Err(Error::Review);
        }
        let root=p.profile().to_owned();
        let config_path=root.join("config.toml");
        let config=Stamp::of(&private_file(&config_path,uid,64*1024)?);
        if hash_file(&config_path)?!=policy.config_sha256
            || Stamp::of(&private_file(&config_path,uid,64*1024)?)!=config {return Err(Error::Review);}
        private_file(&root.join("auth.json"),uid,1024*1024)?;
        let executable=Artifact::read(p.executable(),policy.executable_sha256)?;
        Ok(Self{account:r.account.clone(),fingerprint,profile:r.profile,root,uid,config,policy,executable,
            group,last_now:0,initialized:false,identity_checked:false,exit_verified:false})
    }
    fn same(&self,p:&logout::Prepared)->bool {
        p.review().account==self.account && p.review().profile==self.profile
            && p.fingerprint().is_ok_and(|f|f==self.fingerprint) && p.profile()==self.root
            && p.executable()==self.executable.path && p.binary()==self.executable.sha
    }
    fn files(&self)->Result<()> {
        if profile_identity(&self.root)?!=self.profile || local_uid()?!=self.uid
            || Stamp::of(&private_file(&self.root.join("config.toml"),self.uid,64*1024)?)!=self.config {
            return Err(Error::Review);
        }
        self.executable.check()
    }
    fn auth_absent(&self)->bool {
        matches!(fs::symlink_metadata(self.root.join("auth.json")),Err(e) if e.kind()==std::io::ErrorKind::NotFound)
    }
}
impl logout::Host for LinuxLogout {
    fn revalidate(&mut self,p:&logout::Prepared,now:u64)->bool {
        if !self.same(p) || !p.review().valid_at(now) || now<self.last_now || self.files().is_err() {return false;}
        if self.exit_verified && (!self.auth_absent() || !matches!(self.group.empty(),Ok(true))) {return false;}
        self.last_now=now; true
    }
    fn verify_initialized(&mut self,p:&logout::Prepared,response:&startup::InitializeResponse)->bool {
        if !self.same(p) || self.initialized || self.files().is_err() || !matches!(self.group.empty(),Ok(false))
            || response.platform_os()!="linux" || Path::new(response.codex_home())!=self.root {return false;}
        self.initialized=true; true
    }
    fn verify_identity(&mut self,p:&logout::Prepared,account:auth::AccountView<'_>)->bool {
        if !self.same(p) || !self.initialized || self.identity_checked || self.files().is_err()
            || !matches!(self.group.empty(),Ok(false)) || account.workspace_name.is_some()
            || !self.policy.allowed_personal_plans.contains(account.plan_type)
            || identity(&self.account,account.user_id)!=p.review().identity {return false;}
        self.identity_checked=true; true
    }
    fn verify_exit(&mut self,p:&logout::Prepared,exit:onboarding::Exit,now:u64)->Result<EvidenceId> {
        if !self.same(p) || !self.identity_checked || self.exit_verified || now<self.last_now
            || !self.group.empty()? || !self.auth_absent() {return Err(Error::Review);}
        self.files()?;
        let proof=evidence("logout",&[&self.fingerprint,&self.profile,&p.review().identity,
            &exit.code.unwrap_or(i32::MIN).to_le_bytes(),&now.to_le_bytes()])?;
        self.exit_verified=true; Ok(proof)
    }
}

/// Conservative recovery of an abandoned login only when the exact private
/// profile is still configuration-only and the dedicated subtree is empty.
/// Native credentials remaining after login must be reconciled via the
/// official provider; never remove files as a substitute for logout.
pub struct LinuxEmptyCleanup { root:PathBuf, group:cgroup::Witness, config:Digest }
impl LinuxEmptyCleanup {
    pub fn new(root:PathBuf,group:cgroup::Witness,config:Digest)->Self {Self{root,group,config}}
}
impl crate::codex::account_registry::CleanupAuthority for LinuxEmptyCleanup {
    fn verify_cleanup(&mut self,target:&crate::codex::account_registry::CleanupTarget,now:u64)->Result<EvidenceId> {
        let uid=local_uid()?;
        let path=self.root.to_str().ok_or(Error::Path)?;
        if uid==0 || profile_identity(&self.root)?!=target.profile
            || digest(b"rust-ai/codex-profile-path/v1",&[path.as_bytes()])!=target.path_digest
            || self.group.fingerprint()!=target.fingerprint || !self.group.empty()? {return Err(Error::Review);}
        let mut entries=fs::read_dir(&self.root).map_err(|_|Error::Io)?;
        if entries.next().transpose().map_err(|_|Error::Io)?.is_none_or(|e|e.file_name()!="config.toml")
            || entries.next().is_some() {return Err(Error::Review);}
        let config=self.root.join("config.toml");
        private_file(&config,uid,64*1024)?;
        if self.config==[0;32] || hash_file(&config)?!=self.config {return Err(Error::Review);}
        evidence("abandoned",&[&target.fingerprint,&target.registry_anchor.tail,&now.to_le_bytes()])
    }
}

/// Independently reviewed ordinary-subscription model mapping. The exact
/// plan/model/effort entitlement is deployment policy, never inferred
/// solely from model/list, display names or the user's prompt.
pub struct RunPolicy {
    pub account: AccountKey,
    pub release: Digest,
    pub schema: Digest,
    pub policy_revision: Digest,
    pub config_sha256: Digest,
    pub executable_sha256: Digest,
    pub negotiated: crate::Negotiated,
    pub wire_id: String,
    pub wire_slug: String,
    pub wire_efforts: BTreeMap<String,String>,
    pub entitled_personal_plans: BTreeSet<String>,
    pub expires_ms: u64,
}
/// Physical startup verification reused directly by the Linux turn driver.
/// The account response comes from the actual gated child. No external
/// token/credential read and no API-key fallback.
pub struct LinuxRunProfile {
    policy:RunPolicy,
    profile:Digest,
    expected_identity:Digest,
    run:ai_domain::RunId,
    fingerprint:Digest,
    root:PathBuf,
    uid:u32,
    config:Stamp,
    executable:Artifact,
    group:cgroup::Witness,
    initialized:bool,
    account_verified:bool,
    model_verified:bool,
    plan:Option<String>,
}
impl LinuxRunProfile {
    pub fn new(prepared:&super::Prepared,selection:&crate::codex::profile_journal::SelectionReview,
        negotiated:&crate::Negotiated, policy:RunPolicy,mut group:cgroup::Witness,now:u64)->Result<Self> {
        let uid=local_uid()?;
        if uid==0 || policy.account!=selection.snapshot.key || &policy.negotiated!=negotiated
            || negotiated.account!=policy.account || policy.release!=selection.release
            || policy.policy_revision!=selection.policy || policy.schema==[0;32]
            || prepared.start.release!=selection.release || prepared.start.profile_root!=selection.profile
            || prepared.start.run!=selection.run || prepared.expected!=policy.executable_sha256
            || group.fingerprint()!=prepared.fingerprint() || !group.empty()?
            || policy.expires_ms<=now || policy.expires_ms<prepared.start.deadline_ms
            || policy.expires_ms>selection.expires_ms || policy.expires_ms>negotiated.valid_until_ms
            || !opaque(&policy.wire_id,1,256) || !opaque(&policy.wire_slug,1,256)
            || policy.entitled_personal_plans.is_empty() || policy.entitled_personal_plans.len()>16
            || policy.entitled_personal_plans.iter().any(|p| !opaque(p,1,64) || matches!(p.as_str(),"unknown"|"free"|"team"|"business"|"enterprise"|"edu"))
            || policy.wire_efforts.len()!=negotiated.efforts.len()
            || negotiated.efforts.iter().any(|e| !policy.wire_efforts.get(e.as_str()).is_some_and(|s|opaque(s,1,128)))
            || policy.wire_efforts.values().collect::<BTreeSet<_>>().len()!=policy.wire_efforts.len()
            || profile_identity(&prepared.profile)?!=selection.profile {
            return Err(Error::Review);
        }
        let root=prepared.profile.clone();
        let config_path=root.join("config.toml");
        let config=Stamp::of(&private_file(&config_path,uid,64*1024)?);
        if hash_file(&config_path)?!=policy.config_sha256
            || Stamp::of(&private_file(&config_path,uid,64*1024)?)!=config {return Err(Error::Review);}
        private_file(&root.join("auth.json"),uid,1024*1024)?;
        let executable=Artifact::read(&prepared.executable,policy.executable_sha256)?;
        Ok(Self{policy,profile:selection.profile,expected_identity:selection.identity,run:selection.run.clone(),
            fingerprint:prepared.fingerprint(),root,uid,config,
            executable,group,initialized:false,account_verified:false,model_verified:false,plan:None})
    }
    fn files(&self)->Result<()> {
        if local_uid()?!=self.uid || profile_identity(&self.root)?!=self.profile
            || Stamp::of(&private_file(&self.root.join("config.toml"),self.uid,64*1024)?)!=self.config {
            return Err(Error::Review);
        }
        private_file(&self.root.join("auth.json"),self.uid,1024*1024)?;
        self.executable.check()
    }
    fn live(&mut self)->Result<()> {
        self.files()?;
        if self.group.empty()? {return Err(Error::Disconnected);}
        Ok(())
    }
    pub fn check_live(&mut self,now:u64)->Result<()> {
        if !self.model_verified || !self.account_verified || now>=self.policy.expires_ms {
            return Err(Error::Review);
        }
        self.live()
    }
    pub fn check_closed(&mut self,now:u64)->Result<()> {
        if !self.model_verified || !self.account_verified || now>=self.policy.expires_ms
            || !self.group.empty()? {return Err(Error::Review);}
        self.files()
    }
}
impl startup::Host for LinuxRunProfile {
    fn verify_initialize(&mut self,server:&startup::InitializeResponse,release:Digest)->bool {
        if self.initialized || release!=self.policy.release || self.live().is_err()
            || server.platform_os()!="linux" || Path::new(server.codex_home())!=self.root {return false;}
        self.initialized=true; true
    }
    fn verify_account(&mut self,account:startup::AccountView<'_>)->Result<startup::AccountVerification> {
        if !self.initialized || self.account_verified || self.live().is_err()
            || account.workspace_name.is_some() || !self.policy.entitled_personal_plans.contains(account.plan_type)
            || !opaque(account.user_id,1,256) {return Err(Error::Review);}
        let id=identity(&self.policy.account,account.user_id);
        if id!=self.expected_identity {return Err(Error::Review);}
        let proof=evidence("run-account",&[&self.fingerprint,&id,self.run.as_str().as_bytes()])?;
        self.account_verified=true; self.plan=Some(account.plan_type.into());
        Ok(startup::AccountVerification {identity:id,billing:Billing::Subscription,authenticated:true,
            official_route_verified:true,evidence:proof})
    }
    fn selected_wire_model(&mut self,expected:&crate::Negotiated)->Result<(String,String)> {
        if !self.account_verified || self.model_verified || expected!=&self.policy.negotiated || self.live().is_err() {
            return Err(Error::Review);
        }
        Ok((self.policy.wire_id.clone(),self.policy.wire_slug.clone()))
    }
    fn verify_model(&mut self,model:startup::ModelView<'_>,expected:&crate::Negotiated)->Result<startup::ModelVerification> {
        if !self.account_verified || self.model_verified || expected!=&self.policy.negotiated
            || self.live().is_err() || model.id!=self.policy.wire_id || model.model!=self.policy.wire_slug
            || self.plan.as_ref().is_none_or(|p| !self.policy.entitled_personal_plans.contains(p))
            || self.policy.wire_efforts.values().any(|e| !model.efforts.contains(&e.as_str())) {
            return Err(Error::Review);
        }
        let proof=evidence("run-model",&[&self.fingerprint,expected.revision.as_str().as_bytes(),
            expected.model.as_str().as_bytes()])?;
        self.model_verified=true;
        Ok(startup::ModelVerification {negotiated:expected.clone(),entitlement_verified:true,evidence:proof})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_oauth_client_loopback_pkce_and_state() {
        let client="official-client"; let redirect="http://localhost:1455/auth/callback";
        let url=format!("https://auth.openai.com/oauth/authorize?client_id={client}&redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback&response_type=code&code_challenge_method=S256&code_challenge={}&state={}","a".repeat(43),"b".repeat(32));
        assert!(loopback_redirect(redirect));
        assert!(oauth_url(&url,client,redirect));
        assert!(!oauth_url(&format!("{url}&client_id=other"),client,redirect));
        assert!(!oauth_url(&url.replace("localhost","example.com"),client,redirect));
        assert!(!oauth_url(&url.replace("S256","plain"),client,redirect));
        assert!(!oauth_url(&url.replace("auth.openai.com","auth.openai.com.example.com"),client,redirect));
        assert!(!oauth_url(&format!("{url}&request_uri=https://example.com"),client,redirect));
    }
}
