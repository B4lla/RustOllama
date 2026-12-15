//! Concrete Windows Codex native authentication and startup authorities.
//! Windows SID, ACLs, dedicated profile marker, reviewed binary/config and
//! actual job lifecycle are mandatory. The same-user/administrator threat
//! model is unchanged. Personal subscriptions only; no API fallback.
use super::{Error,hash_file,onboarding,logout,job,windows_identity::Principal,
    oauth_policy::{opaque,loopback_redirect,oauth_url,identity}};
use crate::{AccountKey,Billing,Negotiated,lifecycle::Digest,
    codex::{account_registry::Platform,checkpoint::Anchor,profile_journal::SelectionReview,wire_v2::{auth,startup}}};
use ai_domain::{EvidenceId,RunId};
use sha2::{Digest as _,Sha256};
use std::{collections::{BTreeMap,BTreeSet},fs,path::{Path,PathBuf},process::{Child,Command,Stdio}};
type Result<T>=std::result::Result<T,Error>;
fn digest(domain:&[u8],fields:&[&[u8]])->Digest{
 let mut h=Sha256::new();h.update(domain);
 for field in fields{h.update((field.len() as u64).to_le_bytes());h.update(field);}
 h.finalize().into()
}
fn evidence(kind:&str,fields:&[&[u8]])->Result<EvidenceId>{
 let hash=digest(b"rust-ai/codex-windows-proof/v1",fields);
 let hex:String=hash.iter().map(|b|format!("{b:02x}")).collect();
 EvidenceId::parse(&format!("win-{kind}-{hex}")).map_err(|_|Error::Review)
}
fn artifact(path:&Path,expected:Digest)->Result<()>{
 if expected==[0;32]||!path.is_absolute()||fs::canonicalize(path).map_err(|_|Error::Path)?!=path
   || !path.extension().and_then(|e|e.to_str()).is_some_and(|s|s.eq_ignore_ascii_case("exe"))
   || hash_file(path)?!=expected{return Err(Error::ChangedExecutable);}
 Ok(())
}
fn plans(p:&BTreeSet<String>)->bool{
 !p.is_empty()&&p.len()<=16&&p.iter().all(|s|opaque(s,1,64)&&!matches!(s.as_str(),"unknown"|"free"|"team"|"business"|"enterprise"|"edu"))
}
/// Trusted installed release/configuration, not an IPC input.
pub struct Policy{
 pub account:AccountKey,pub release:Digest,pub schema:Digest,pub policy_revision:Digest,
 pub executable_sha256:Digest,pub config_sha256:Digest,
 pub browser:PathBuf,pub browser_sha256:Digest,pub official_client_id:String,
 pub redirect_uri:String,pub personal_plans:BTreeSet<String>,
}
struct Profile {
 principal:Principal,root:PathBuf,root_handle:same_file::Handle,
 profile:Digest,executable:PathBuf,binary:Digest,config:Digest,
}
impl Profile{
 fn new(principal:Principal,root:&Path,profile:Digest,executable:&Path,binary:Digest,config:Digest)->Result<Self>{
    if principal.profile_identity(root)?!=profile||config==[0;32]{return Err(Error::Review);}
    principal.private(root.parent().ok_or(Error::Path)?,true,false)?;
    let root_handle=same_file::Handle::from_path(root).map_err(|_|Error::Io)?;
    let this=Self{principal,root:root.into(),root_handle,profile,executable:executable.into(),binary,config};
    this.check()?;
    Ok(this)
 }
 fn check(&self)->Result<()>{
    self.principal.private(self.root.parent().ok_or(Error::Path)?,true,false)?;
    if self.principal.profile_identity(&self.root)?!=self.profile
      || same_file::Handle::from_path(&self.root).map_err(|_|Error::Io)?!=self.root_handle{
      return Err(Error::Review);
    }
    artifact(&self.executable,self.binary)?;
    let cfg=self.root.join("config.toml");
    let file=self.principal.private_file(&cfg,64*1024)?;
    // Only the reviewed config is read, never the native auth file.
    use std::io::Read;
    let mut bytes=Vec::new();file.take(64*1024+1).read_to_end(&mut bytes).map_err(|_|Error::Io)?;
    let hash:Digest=Sha256::digest(&bytes).into();
    if bytes.len()>64*1024||hash!=self.config{return Err(Error::Review);}
    Ok(())
 }
 fn credentials(&self)->Result<()>{
    // Metadata/ACL only, no read of credential contents.
    self.principal.private_file(&self.root.join("auth.json"),1024*1024)?;
    Ok(())
 }
 fn absent(&self)->bool{matches!(fs::symlink_metadata(self.root.join("auth.json")),Err(e) if e.kind()==std::io::ErrorKind::NotFound)}
 fn matches(&self,p:&Path,e:&Path,binary:Digest)->bool{p==self.root&&e==self.executable&&binary==self.binary}
 fn initialized(&self,r:&startup::InitializeResponse)->bool{
    r.platform_os()=="windows"&&fs::canonicalize(Path::new(r.codex_home())).is_ok_and(|p|p==self.root)
 }
}
#[derive(Clone,Copy,PartialEq,Eq)]
enum Phase{Fresh,Initialized,Browser,Verified,Exited,Activated,Uncertain}
pub struct WindowsEnrollment{
 review:auth::Review,policy:Policy,profile:Profile,job:job::Witness,fingerprint:Digest,
 phase:Phase,last:u64,url:Option<Digest>,opener:Option<Child>,identity:Option<Digest>,
}
impl WindowsEnrollment{
 pub fn new(p:&onboarding::Prepared,principal:Principal,policy:Policy,job:job::Witness)->Result<Self>{
    let r=p.review();
    if principal.owner()?!=r.account.owner||r.account!=policy.account||r.release!=policy.release||r.schema!=policy.schema||r.policy_revision!=policy.policy_revision
       || p.binary()!=policy.executable_sha256||job.fingerprint()!=p.fingerprint()
       ||job.attached()||job.closed_empty()||!opaque(&policy.official_client_id,8,256)
       ||!loopback_redirect(&policy.redirect_uri)||!plans(&policy.personal_plans){return Err(Error::Review);}
    let profile=Profile::new(principal,p.profile(),r.profile_root,p.executable(),p.binary(),policy.config_sha256)?;
    let mut names=BTreeSet::new();
    for entry in fs::read_dir(p.profile()).map_err(|_|Error::Io)?{
      let name=entry.map_err(|_|Error::Io)?.file_name().into_string().map_err(|_|Error::Path)?;
      if !matches!(name.as_str(),".rustollama-profile"|"config.toml")||!names.insert(name){return Err(Error::Review);}
    }
    if names.len()!=2{return Err(Error::Review);}
    artifact(&policy.browser,policy.browser_sha256)?;
    Ok(Self{review:r.clone(),policy,profile,job,fingerprint:p.fingerprint(),phase:Phase::Fresh,last:0,
       url:None,opener:None,identity:None})
 }
 fn exact(&self,p:&onboarding::Prepared)->bool{
    p.review()==&self.review&&p.fingerprint()==self.fingerprint&&self.profile.matches(p.profile(),p.executable(),p.binary())
 }
 fn opener_ok(&mut self)->bool{
    self.opener.as_mut().is_some_and(|c| match c.try_wait(){Ok(None)=>true,Ok(Some(s))=>s.success(),Err(_)=>false})
 }
}
impl auth::Host for WindowsEnrollment{
 fn revalidate(&mut self,r:&auth::Review,now:u64)->bool{
    if r!=&self.review||now<self.last||now<r.observed_ms||now>=r.expires_ms||self.phase==Phase::Uncertain
      ||self.profile.check().is_err(){return false;}
    if matches!(self.phase,Phase::Exited|Phase::Activated)&&(!self.job.closed_empty()||self.profile.credentials().is_err()){return false;}
    self.last=now;true
 }
 fn verify_oauth_url(&mut self,url:&str,r:&auth::Review)->bool{
    if r!=&self.review||self.phase!=Phase::Initialized||self.opener.is_some()
      ||!oauth_url(url,&self.policy.official_client_id,&self.policy.redirect_uri)
      ||artifact(&self.policy.browser,self.policy.browser_sha256).is_err(){return false;}
    let hash=digest(b"rust-ai/browser-url/v1",&[url.as_bytes()]);
    if self.url.is_some_and(|v|v!=hash){return false;}
    self.url=Some(hash);true
 }
 fn open_browser(&mut self,url:&str)->std::result::Result<(),auth::Error>{
    if self.phase!=Phase::Initialized||self.opener.is_some()
      ||self.url.take()!=Some(digest(b"rust-ai/browser-url/v1",&[url.as_bytes()]))
      ||artifact(&self.policy.browser,self.policy.browser_sha256).is_err(){return Err(auth::Error::Review);}
    // Direct reviewed executable, no cmd/start/PowerShell URL execution.
    self.opener=Some(Command::new(&self.policy.browser).arg(url).stdin(Stdio::null())
      .stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|_|auth::Error::Io)?);
    self.phase=Phase::Browser;Ok(())
 }
 fn verify_account(&mut self,r:&auth::Review,a:auth::AccountView<'_>)->std::result::Result<auth::Verification,auth::Error>{
    if r!=&self.review||self.phase!=Phase::Browser||!self.job.attached()||!self.opener_ok()
      ||self.profile.check().is_err()||a.workspace_name.is_some()
      ||!self.policy.personal_plans.contains(a.plan_type)||!opaque(a.user_id,1,256){return Err(auth::Error::Review);}
    let id=identity(&r.account,a.user_id);
    if r.expected_identity.is_some_and(|v|v!=id){return Err(auth::Error::Review);}
    let proof=evidence("account",&[&self.fingerprint,&id,&self.last.to_le_bytes()]).map_err(|_|auth::Error::Review)?;
    self.identity=Some(id);self.phase=Phase::Verified;
    Ok(auth::Verification{account:r.account.clone(),identity:id,profile_root:r.profile_root,
      policy_revision:r.policy_revision,billing:Billing::Subscription,evidence:proof,registry_slot_verified:true,
      official_route_verified:true,zero_additional_api_cost:true,workspace_routing_verified:true})
 }
}
impl Platform for WindowsEnrollment{
 fn verify_initialized(&mut self,p:&onboarding::Prepared,r:&startup::InitializeResponse)->bool{
    if !self.exact(p)||self.phase!=Phase::Fresh||!self.job.attached()||self.profile.check().is_err()||!self.profile.initialized(r){return false;}
    self.phase=Phase::Initialized;true
 }
 fn verify_exit(&mut self,p:&onboarding::Prepared,claim:&EvidenceId,exit:onboarding::Exit,success:bool,now:u64)->Result<EvidenceId>{
    if !self.exact(p)||self.phase!=Phase::Verified||!success||self.identity.is_none()||!self.job.closed_empty(){return Err(Error::Review);}
    self.profile.check()?;self.profile.credentials()?;
    let proof=evidence("exit",&[&self.fingerprint,claim.as_str().as_bytes(),&exit.code.unwrap_or(i32::MIN).to_le_bytes(),&now.to_le_bytes()])?;
    self.phase=Phase::Exited;Ok(proof)
 }
 fn verify_activation(&mut self,p:&onboarding::Prepared,claim:&EvidenceId,staged:&EvidenceId,anchor:Anchor,now:u64)->Result<EvidenceId>{
    if !self.exact(p)||self.phase!=Phase::Exited||!self.job.closed_empty()||!self.opener_ok()||anchor.sequence==0||anchor.tail==[0;32]{return Err(Error::Review);}
    self.profile.check()?;self.profile.credentials()?;
    let proof=evidence("activate",&[&self.fingerprint,claim.as_str().as_bytes(),staged.as_str().as_bytes(),&anchor.tail,&now.to_le_bytes()])?;
    self.phase=Phase::Activated;Ok(proof)
 }
 fn uncertainty(&mut self,_:&onboarding::Prepared,_:&EvidenceId){
    self.phase=Phase::Uncertain;self.url=None;self.identity=None;
    if let Some(c)=&mut self.opener{let _=c.try_wait();}
 }
}
pub struct WindowsLogout{
 policy:Policy,profile:Profile,job:job::Witness,fingerprint:Digest,last:u64,initialized:bool,verified:bool,exited:bool,
}
impl WindowsLogout{
 pub fn new(p:&logout::Prepared,principal:Principal,policy:Policy,job:job::Witness)->Result<Self>{
    let r=p.review();let fingerprint=p.fingerprint().map_err(|_|Error::Review)?;
    if principal.owner()?!=r.account.owner||policy.account!=r.account||policy.release!=r.release||policy.schema!=r.schema||policy.policy_revision!=r.policy
       ||p.binary()!=policy.executable_sha256||job.fingerprint()!=fingerprint||job.attached()||job.closed_empty()||!plans(&policy.personal_plans){return Err(Error::Review);}
    let profile=Profile::new(principal,p.profile(),r.profile,p.executable(),p.binary(),policy.config_sha256)?;
    profile.credentials()?;
    Ok(Self{policy,profile,job,fingerprint,last:0,initialized:false,verified:false,exited:false})
 }
 fn exact(&self,p:&logout::Prepared)->bool{
    p.review().account==self.policy.account&&p.fingerprint().is_ok_and(|f|f==self.fingerprint)
       &&self.profile.matches(p.profile(),p.executable(),p.binary())
 }
}
impl logout::Host for WindowsLogout{
 fn revalidate(&mut self,p:&logout::Prepared,now:u64)->bool{
    if !self.exact(p)||!p.review().valid_at(now)||now<self.last||self.profile.check().is_err()
       ||self.exited&&(!self.job.closed_empty()||!self.profile.absent()){return false;}
    self.last=now;true
 }
 fn verify_initialized(&mut self,p:&logout::Prepared,r:&startup::InitializeResponse)->bool{
    if !self.exact(p)||self.initialized||!self.job.attached()||!self.profile.initialized(r)||self.profile.check().is_err(){return false;}
    self.initialized=true;true
 }
 fn verify_identity(&mut self,p:&logout::Prepared,a:auth::AccountView<'_>)->bool{
    if !self.exact(p)||!self.initialized||self.verified||!self.job.attached()||self.profile.check().is_err()
       ||a.workspace_name.is_some()||!self.policy.personal_plans.contains(a.plan_type)||identity(&self.policy.account,a.user_id)!=p.review().identity{return false;}
    self.verified=true;true
 }
 fn verify_exit(&mut self,p:&logout::Prepared,exit:onboarding::Exit,now:u64)->Result<EvidenceId>{
    if !self.exact(p)||!self.verified||self.exited||now<self.last||!self.job.closed_empty()||!self.profile.absent(){return Err(Error::Review);}
    self.profile.check()?;
    let proof=evidence("logout",&[&self.fingerprint,&p.review().identity,&exit.code.unwrap_or(i32::MIN).to_le_bytes(),&now.to_le_bytes()])?;
    self.exited=true;Ok(proof)
 }
}
/// Fresh per-run independently reviewed entitlement and installed profile.
pub struct RunPolicy{
 pub principal:Principal,pub account:AccountKey,pub release:Digest,pub schema:Digest,pub policy_revision:Digest,
 pub config_sha256:Digest,pub executable_sha256:Digest,pub negotiated:Negotiated,
 pub wire_id:String,pub wire_slug:String,pub wire_efforts:BTreeMap<String,String>,
 pub personal_plans:BTreeSet<String>,pub expires_ms:u64,
}
pub struct WindowsRunProfile{
 profile:Profile,job:job::Witness,fingerprint:Digest,expected_identity:Digest,run:RunId,
 policy:RunPolicy,initialized:bool,account_verified:bool,model_verified:bool,
}
impl WindowsRunProfile{
 pub fn new(p:&super::Prepared,s:&SelectionReview,n:&Negotiated,policy:RunPolicy,job:job::Witness,now:u64)->Result<Self>{
    if policy.principal.owner()?!=s.snapshot.key.owner||policy.account!=s.snapshot.key||policy.negotiated!=*n||policy.release!=s.release||policy.policy_revision!=s.policy
       ||policy.schema==[0;32]||p.start.release!=s.release||p.start.profile_root!=s.profile||p.start.run!=s.run
       ||p.expected!=policy.executable_sha256||job.fingerprint()!=p.fingerprint()||job.attached()||job.closed_empty()
       ||policy.expires_ms<=now||policy.expires_ms<p.start.deadline_ms||policy.expires_ms>s.expires_ms||policy.expires_ms>n.valid_until_ms
       ||!opaque(&policy.wire_id,1,256)||!opaque(&policy.wire_slug,1,256)||!plans(&policy.personal_plans)
       ||policy.wire_efforts.len()!=n.efforts.len()||n.efforts.iter().any(|e|!policy.wire_efforts.get(e.as_str()).is_some_and(|x|opaque(x,1,128)))
       ||policy.wire_efforts.values().collect::<BTreeSet<_>>().len()!=policy.wire_efforts.len(){return Err(Error::Review);}
    let profile=Profile::new(policy.principal.clone(),&p.profile,s.profile,&p.executable,p.expected,policy.config_sha256)?;
    profile.credentials()?;
    Ok(Self{profile,job,fingerprint:p.fingerprint(),expected_identity:s.identity,run:s.run.clone(),policy,
      initialized:false,account_verified:false,model_verified:false})
 }
 fn live(&self)->Result<()>{
    if !self.job.attached(){return Err(Error::Disconnected);}
    self.profile.check()?;self.profile.credentials()
 }
    /// The thread/start or resume plan must use the exact catalog mapping
    /// verified by bootstrap, including the selected internal effort.
    /// No replacement wire model or implicit reasoning override.
    pub(super) fn check_thread_plan(&self,review:&crate::codex::wire_v2::threads::Review)->Result<()> {
        if !self.account_verified||!self.model_verified||review.model!=self.policy.wire_slug
            ||review.binding.binding().selection().account!=self.policy.account
            ||review.binding.binding().selection().model!=self.policy.negotiated.model {
            return Err(Error::Review);
        }
        let expected=match &review.binding.binding().selection().effort {
            Some(e)=>Some(self.policy.wire_efforts.get(e.as_str()).ok_or(Error::Review)?.as_str()),
            None=>None,
        };
        if review.reasoning_effort.as_deref()!=expected{return Err(Error::Review);}
        Ok(())
    }
 pub fn check_live(&self,now:u64)->Result<()>{
    if !self.account_verified||!self.model_verified||now>=self.policy.expires_ms{return Err(Error::Review);}
    self.live()
 }
 pub fn check_closed(&self,now:u64)->Result<()>{
    if !self.account_verified||!self.model_verified||now>=self.policy.expires_ms||!self.job.closed_empty(){return Err(Error::Review);}
    self.profile.check()?;self.profile.credentials()
 }
}
impl startup::Host for WindowsRunProfile{
 fn verify_initialize(&mut self,r:&startup::InitializeResponse,release:Digest)->bool{
    if self.initialized||release!=self.policy.release||self.live().is_err()||!self.profile.initialized(r){return false;}
    self.initialized=true;true
 }
 fn verify_account(&mut self,a:startup::AccountView<'_>)->Result<startup::AccountVerification>{
    if !self.initialized||self.account_verified||self.live().is_err()||a.workspace_name.is_some()
       ||!self.policy.personal_plans.contains(a.plan_type)||identity(&self.policy.account,a.user_id)!=self.expected_identity{return Err(Error::Review);}
    let proof=evidence("run-account",&[&self.fingerprint,&self.expected_identity,self.run.as_str().as_bytes()])?;
    self.account_verified=true;Ok(startup::AccountVerification{identity:self.expected_identity,billing:Billing::Subscription,
      authenticated:true,official_route_verified:true,evidence:proof})
 }
 fn selected_wire_model(&mut self,n:&Negotiated)->Result<(String,String)>{
    if !self.account_verified||self.model_verified||n!=&self.policy.negotiated||self.live().is_err(){return Err(Error::Review);}
    Ok((self.policy.wire_id.clone(),self.policy.wire_slug.clone()))
 }
 fn verify_model(&mut self,m:startup::ModelView<'_>,n:&Negotiated)->Result<startup::ModelVerification>{
    if !self.account_verified||self.model_verified||n!=&self.policy.negotiated||self.live().is_err()
      ||m.id!=self.policy.wire_id||m.model!=self.policy.wire_slug||self.policy.wire_efforts.values().any(|e|!m.efforts.contains(&e.as_str())){return Err(Error::Review);}
    let proof=evidence("run-model",&[&self.fingerprint,n.revision.as_str().as_bytes(),n.model.as_str().as_bytes()])?;
    self.model_verified=true;Ok(startup::ModelVerification{negotiated:n.clone(),entitlement_verified:true,evidence:proof})
 }
}
