//! F17a versioned offline catalog. Import/cache is inert; no DNS, OAuth,
//! package download or execution. Provenance supplied by an authenticated
//! host is not inferred from a registry listing or a digest.
use crate::{Scope,Action,Request,Policy,Decision,Approval};
use crate::connectors::{ConnectorManager,Manifest,Transport};
use serde::{Deserialize,Serialize};
use sha2::{Digest,Sha256};
use std::collections::{BTreeMap,BTreeSet};
pub mod custom;
pub mod initial;
pub mod remote_manifest;
pub type Hash=[u8;32];
const MAX_JSON:usize=2*1024*1024;
const MAX_ENTRIES:usize=1024;
const MAX_REGISTRY_BLOCKS:usize=4096;
const MAX_INSTALLS:usize=256;
const MAX_PAGE:usize=100;
const MAX_TTL:u64=30*24*60*60*1000;
const MAX_REVIEW:u64=5*60*1000;
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Error{Invalid,Capacity,Stale,Denied,Missing,Duplicate,Expired,Clock,Parse,Manager}
#[derive(Debug,Clone,Copy,PartialEq,Eq,PartialOrd,Ord,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum Origin{Curated,Registry,Imported}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum Channel{RemoteHttp,LocalStdio}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum Risk{ReadOnly,MayWrite,Destructive,Unknown}
#[derive(Debug,Clone,PartialEq,Eq,PartialOrd,Ord,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Key{pub id:String,pub version:String}
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry{
    pub key:Key,pub publisher:String,pub license:String,pub source:Origin,
    pub homepage:Option<String>,pub endpoint:Option<String>,pub channel:Channel,
    pub risk:Risk,pub protocol:String,pub artifact_sha256:Option<Hash>,
    pub manifest_sha256:Hash,pub capabilities:Vec<String>,
}
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire{
    version:u16,entries:Vec<Entry>,
    // Optional additive field for legacy sidecars. Denials only, not
    // authoritative revocations, proof of freshness or permission grants.
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    registry_blocks:Vec<Key>,
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Trust{Unverified,PublisherReviewed,SignatureVerified,OperatorReviewed}
/// Exact entry evidence. SignatureVerified is a host attestation, not a
/// signature verifier. Never take this from the imported JSON.
#[derive(Debug,Clone)]
pub struct Evidence{pub key:Key,pub entry_digest:Hash,pub trust:Trust,pub evidence:Hash}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Freshness{Fresh,Expired}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Card{pub entry:Entry,pub digest:Hash,pub trust:Trust,pub freshness:Freshness}
#[derive(Debug,Clone,Default)]
pub struct Filter{
    pub query:Option<String>,pub origin:Option<Origin>,pub channel:Option<Channel>,
    pub risk:Option<Risk>,pub reviewed_only:bool,pub installed_only:bool,
}
#[derive(Debug,Clone)]
pub struct Cursor{scope:Scope,epoch:Hash,revision:u64,filter:Hash,after:Key}
#[derive(Debug)]
pub struct Page{pub cards:Vec<Card>,pub next:Option<Cursor>,pub total:usize}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Installed{pub key:Key,pub digest:Hash,pub manifest:Hash}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Operation{Install,Update,Rollback,Remove}
/// Local metadata change only; no package installation or removal.
pub struct Change{scope:Scope,epoch:Hash,revision:u64,op:Operation,previous:Option<Installed>,
    next:Option<Installed>,entry:Option<Entry>,request:Request,journal_rollback:bool}
pub struct Review{approval:Approval,expires:u64}
/// Trusted journal readback, not registry/cache input. History contains only previously activated versions.
pub struct RemoteInstallation{pub head:crate::installation_journal::Head,pub entry:Entry,pub history:Vec<(Installed,Entry)>}
pub struct AuthorizedRemote{change:Change,issued:u64,deadline:u64}
impl AuthorizedRemote{
    pub fn change(&self)->&Change{&self.change}
    pub fn deadline(&self)->u64{self.deadline}
}
impl Change{
    pub fn operation(&self)->Operation{self.op}
    pub fn previous(&self)->Option<&Installed>{self.previous.as_ref()}
    pub fn next(&self)->Option<&Installed>{self.next.as_ref()}
    pub fn entry(&self)->Option<&Entry>{self.entry.as_ref()}
    pub fn request(&self)->&Request{&self.request}
    pub fn approve(&self,policy:&Policy,now:u64,expires:u64,confirmed:bool)->Result<Review,Error>{
        if !confirmed||policy.decide(&self.request)!=Decision::Ask{return Err(Error::Denied);}
        if expires.checked_sub(now).is_none_or(|n|n==0||n>MAX_REVIEW){return Err(Error::Expired);}
        Ok(Review{approval:policy.approve(&self.request,now,expires).map_err(|_|Error::Denied)?,expires})
    }
}
pub struct Catalog{
    scope:Scope,epoch:Hash,revision:u64,observed:u64,expires:u64,
    entries:BTreeMap<Key,(Entry,Hash,Trust)>,installed:BTreeMap<String,Installed>,
    history:BTreeMap<String,Vec<Installed>>,
    // Verified durable manifests only. Not registry cards, cache bytes,
    // publisher trust or authorization to connect.
    journal_entries:BTreeMap<Key,Entry>,
    journal_blocked:BTreeSet<Key>,
}
fn digest(b:&[u8])->Hash{Sha256::digest(b).into()}
fn field(h:&mut Sha256,b:&[u8]){h.update((b.len() as u64).to_le_bytes());h.update(b);}
pub(super) fn part(s:&str)->bool{
    !s.is_empty()&&s.len()<=128&&s!="."&&s!=".."&&s.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'_'|b'-'|b'.'))
}
fn text(s:&str,max:usize)->bool{!s.trim().is_empty()&&s.len()<=max&&!s.chars().any(char::is_control)}
/// Narrow metadata-only HTTPS grammar: no query, fragment, credentials,
/// non-default ports or encoded path. Not DNS validation or egress authority.
pub(super) fn url(s:&str)->bool{
    if s.len()>512{return false;}
    let Some(rest)=s.strip_prefix("https://")else{return false;};
    let (host,path)=rest.split_once('/').unwrap_or((rest,""));
    let Some(tld)=host.rsplit('.').next()else{return false;};
    host.contains('.')&&host.len()<=253&&tld.len()>=2&&tld.bytes().all(|b|b.is_ascii_lowercase())
        &&!matches!(tld,"local"|"localhost"|"internal"|"test"|"invalid"|"onion"|"lan"|"home"|"arpa")
        &&host.split('.').all(|p|!p.is_empty()&&p.len()<=63&&!p.starts_with('-')&&!p.ends_with('-')&&!p.starts_with("xn--")
            &&p.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b==b'-'))
        &&path.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'/'|b'-'|b'_'|b'.'|b'~'))
        &&!path.split('/').any(|p|p=="."||p=="..")
}
fn valid(e:&Entry)->bool{
    part(&e.key.id)&&part(&e.key.version)&&text(&e.publisher,128)&&text(&e.license,128)&&part(&e.protocol)
        &&e.manifest_sha256!=[0;32]&&e.homepage.as_deref().is_none_or(url)
        &&match e.channel{
            Channel::RemoteHttp=>e.endpoint.as_deref().is_some_and(url)&&e.artifact_sha256.is_none(),
            Channel::LocalStdio=>e.endpoint.is_none()&&e.artifact_sha256.is_some_and(|h|h!=[0;32]),
        }
        &&e.capabilities.len()<=32&&e.capabilities.iter().all(|s|part(s))
        &&e.capabilities.iter().collect::<BTreeSet<_>>().len()==e.capabilities.len()
}
/// Canonical digest of typed entry, not a signature or artifact verification.
pub fn entry_digest(e:&Entry)->Result<Hash,Error>{
    if !valid(e){return Err(Error::Invalid);}
    Ok(digest(&serde_json::to_vec(e).map_err(|_|Error::Parse)?))
}
pub fn encode(entries:Vec<Entry>)->Result<Vec<u8>,Error>{
    encode_with_registry_blocks(entries,BTreeSet::new())
}
pub fn encode_with_registry_blocks(entries:Vec<Entry>,registry_blocks:BTreeSet<Key>)->Result<Vec<u8>,Error>{
    if entries.len()>MAX_ENTRIES||registry_blocks.len()>MAX_REGISTRY_BLOCKS{return Err(Error::Capacity);}
    if registry_blocks.iter().any(|k|!part(&k.id)||!part(&k.version)){return Err(Error::Invalid);}
    let mut keys=BTreeSet::new();
    for e in &entries{if !valid(e){return Err(Error::Invalid);}if !keys.insert(&e.key){return Err(Error::Duplicate);}}
    let mut entries=entries;entries.sort_by(|a,b|a.key.cmp(&b.key));
    let bytes=serde_json::to_vec(&Wire{version:1,entries,registry_blocks:registry_blocks.into_iter().collect()}).map_err(|_|Error::Parse)?;
    if bytes.len()>MAX_JSON{return Err(Error::Capacity);}Ok(bytes)
}
impl Catalog{
    pub fn new(scope:Scope,epoch:Hash)->Result<Self,Error>{
        if scope.conversation.is_none()||epoch==[0;32]{return Err(Error::Invalid);}
        Ok(Self{scope,epoch,revision:0,observed:0,expires:0,entries:BTreeMap::new(),installed:BTreeMap::new(),history:BTreeMap::new(),journal_entries:BTreeMap::new(),journal_blocked:BTreeSet::new()})
    }
    pub fn revision(&self)->u64{self.revision}
    pub fn expires_ms(&self)->u64{self.expires}
    fn check(&self,scope:&Scope,expected:u64,now:u64)->Result<(),Error>{
        if scope!=&self.scope{return Err(Error::Denied);}
        if expected!=self.revision{return Err(Error::Stale);}
        if now<self.observed{return Err(Error::Clock);}Ok(())
    }
    fn next(&self)->Result<u64,Error>{self.revision.checked_add(1).ok_or(Error::Capacity)}
    /// Atomic replacement from verified cache bytes. TTL is measured by the
    /// host clock; expiry is visible offline, never an install permission.
    /// No auto-trust from JSON, unknown fields rejected, no credential slots.
    pub fn load(&mut self,scope:&Scope,expected:u64,bytes:&[u8],expected_digest:Hash,
        evidence:&[Evidence],now:u64,expires:u64)->Result<u64,Error>{
        self.check(scope,expected,now)?;
        self.load_inner(scope,expected,bytes,expected_digest,evidence,now,now,expires)
    }
    /// Reopen an offline cache without granting freshness or trust. The
    /// acquisition time/expiry must come from the verified stored envelope.
    pub fn restore_offline(&mut self,scope:&Scope,expected:u64,bytes:&[u8],expected_digest:Hash,fetched:u64,expires:u64,now:u64)->Result<u64,Error>{
        if fetched>now{return Err(Error::Clock);}
        self.load_inner(scope,expected,bytes,expected_digest,&[],now,fetched,expires)
    }
    fn load_inner(&mut self,scope:&Scope,expected:u64,bytes:&[u8],expected_digest:Hash,
        evidence:&[Evidence],now:u64,fetched:u64,expires:u64)->Result<u64,Error>{
        self.check(scope,expected,now)?;
        if bytes.len()>MAX_JSON||evidence.len()>MAX_ENTRIES{return Err(Error::Capacity);}
        if digest(bytes)!=expected_digest{return Err(Error::Stale);}
        if expires.checked_sub(fetched).is_none_or(|n|n==0||n>MAX_TTL){return Err(Error::Expired);}
        let wire:Wire=serde_json::from_slice(bytes).map_err(|_|Error::Parse)?;
        if wire.version!=1{return Err(Error::Invalid);}
        if wire.entries.len()>MAX_ENTRIES||wire.registry_blocks.len()>MAX_REGISTRY_BLOCKS{return Err(Error::Capacity);}
        let mut blocks=self.journal_blocked.clone();
        let mut seen_blocks=BTreeSet::new();
        for key in wire.registry_blocks{
            if !part(&key.id)||!part(&key.version)||!seen_blocks.insert(key.clone()){return Err(Error::Invalid);}
            blocks.insert(key);
        }
        if blocks.len()>MAX_REGISTRY_BLOCKS{return Err(Error::Capacity);}
        let mut proofs=BTreeMap::new();
        for p in evidence{
            if matches!(p.trust,Trust::Unverified|Trust::OperatorReviewed)||p.evidence==[0;32]||proofs.insert(p.key.clone(),p).is_some(){return Err(Error::Invalid);}
        }
        let mut entries=BTreeMap::new();
        for e in wire.entries{
            let d=entry_digest(&e)?;
            let trust=match proofs.remove(&e.key){
                None=>Trust::Unverified,
                Some(p) if p.entry_digest==d=>p.trust,
                _=>return Err(Error::Stale),
            };
            if entries.insert(e.key.clone(),(e,d,trust)).is_some(){return Err(Error::Duplicate);}
        }
        if !proofs.is_empty(){return Err(Error::Invalid);}
        let next=self.next()?;self.entries=entries;self.journal_blocked=blocks;self.expires=expires;self.observed=now;self.revision=next;Ok(next)
    }
    /// Export inert metadata only, without trust evidence or installed state.
    /// Host must store cache with owner ACL and authoritative digest/TTL.
    pub fn cache_bytes(&self,scope:&Scope,expected:u64)->Result<Vec<u8>,Error>{
        self.check(scope,expected,self.observed)?;
        encode_with_registry_blocks(self.entries.values().map(|(e,_,_)|e.clone()).collect(),self.journal_blocked.clone())
    }
    /// Inert restrictive metadata, including observations after TTL expiry.
    pub fn registry_blocks(&self,scope:&Scope)->Result<BTreeSet<Key>,Error>{
        if scope!=&self.scope{return Err(Error::Denied);}
        Ok(self.journal_blocked.clone())
    }
    fn filter_hash(f:&Filter)->Result<Hash,Error>{
        if f.query.as_ref().is_some_and(|q|q.len()>128||q.chars().any(char::is_control)){return Err(Error::Invalid);}
        let mut h=Sha256::new();h.update(b"f17-filter-v1");field(&mut h,f.query.as_deref().unwrap_or("").to_ascii_lowercase().as_bytes());
        h.update([f.origin.map_or(0,|x|x as u8+1),f.channel.map_or(0,|x|x as u8+1),f.risk.map_or(0,|x|x as u8+1),
            u8::from(f.reviewed_only),u8::from(f.installed_only)]);Ok(h.finalize().into())
    }
    pub fn page(&mut self,scope:&Scope,expected:u64,f:&Filter,cursor:Option<&Cursor>,limit:usize,now:u64)->Result<Page,Error>{
        self.check(scope,expected,now)?;
        if !(1..=MAX_PAGE).contains(&limit){return Err(Error::Capacity);}
        let filter=Self::filter_hash(f)?;
        if cursor.is_some_and(|c|c.scope!=*scope||c.epoch!=self.epoch||c.revision!=expected||c.filter!=filter){return Err(Error::Stale);}
        let needle=f.query.as_deref().unwrap_or("").to_ascii_lowercase();
        let freshness=if now>=self.expires{Freshness::Expired}else{Freshness::Fresh};
        let mut cards=Vec::new();let mut total=0;let mut more=false;
        for(k,(e,d,t))in &self.entries{
            if f.origin.is_some_and(|x|x!=e.source)||f.channel.is_some_and(|x|x!=e.channel)||f.risk.is_some_and(|x|x!=e.risk)
                ||(f.reviewed_only&&*t==Trust::Unverified)||(f.installed_only&&!self.installed.get(&k.id).is_some_and(|i|i.key==*k&&i.digest==*d))
                ||(!needle.is_empty()&&![&e.key.id,&e.publisher,&e.key.version].iter().any(|s|s.to_ascii_lowercase().contains(&needle))){continue;}
            total+=1;
            if cursor.is_some_and(|c|k<=&c.after){continue;}
            if cards.len()==limit{more=true;continue;}
            cards.push(Card{entry:e.clone(),digest:*d,trust:*t,freshness});
        }
        let next=if more{cards.last().map(|c|Cursor{scope:scope.clone(),epoch:self.epoch,revision:expected,filter,after:c.entry.key.clone()})}else{None};
        self.observed=now;Ok(Page{cards,next,total})
    }
    /// Apply a complete bounded Registry search and explicitly reviewed
    /// records. Never remove unobserved versions or replace curated/imported
    /// entries. Invalidate connections for observed stale installed versions.
    pub fn reconcile_registry(&mut self,scope:&Scope,expected:u64,snapshot:&crate::registry_sync::Snapshot,
        reviewed:Vec<crate::registry_sync::ReviewedRemote>,manager:&mut ConnectorManager,now:u64)->Result<u64,Error>{
        use crate::registry_sync::Status;
        self.check(scope,expected,now)?;
        snapshot.check(scope,now).map_err(|_|Error::Stale)?;
        if manager.scope()!=scope||reviewed.len()>MAX_ENTRIES{return Err(Error::Denied);}
        let mut next_entries=self.entries.clone();let mut affected=BTreeSet::new();
        let mut journal_blocked=self.journal_blocked.clone();
        // An observed registry version must be re-reviewed if it is
        // changed, withdrawn, unknown, or no longer a simple endpoint.
        // Conservatively withdraw old review of every observed version.
        for record in snapshot.records(scope).map_err(|_|Error::Denied)?{
            let key=Key{id:record.connector_id(),version:record.key.version.clone()};
            // A live observed record requires a new exact review even if
            // the journal still has the old bytes. Keep observations even
            // before the journal has been restored or after cache expiry.
            journal_blocked.insert(key.clone());
            if next_entries.get(&key).is_some_and(|(e,_,_)|e.source==Origin::Registry){
                next_entries.remove(&key);
                if self.installed.get(&key.id).is_some_and(|i|i.key==key){affected.insert(key.id.clone());}
            }
            if record.status!=Status::Active&&self.installed.get(&key.id).is_some_and(|i|i.key==key){affected.insert(key.id);}
        }
        let mut seen=BTreeSet::new();
        for review in reviewed{
            if review.snapshot!=snapshot.digest()||review.evidence==[0;32]||entry_digest(&review.entry)?!=review.digest
                ||!seen.insert(review.entry.key.clone())||next_entries.contains_key(&review.entry.key){return Err(Error::Stale);}
            let key=review.entry.key.clone();
            if self.journal_entries.get(&key).is_none_or(|e|entry_digest(e).ok()==Some(review.digest)){
                journal_blocked.remove(&key);
            }
            next_entries.insert(key,(review.entry,review.digest,Trust::PublisherReviewed));
        }
        if next_entries.len()>MAX_ENTRIES||journal_blocked.len()>MAX_REGISTRY_BLOCKS{return Err(Error::Capacity);}
        let next=self.next()?;
        // Never extend a pre-existing catalog TTL based on a partial search.
        let expires=if self.entries.is_empty(){snapshot.expires()}else{self.expires.min(snapshot.expires())};
        manager.invalidate_connectors(&affected).map_err(|_|Error::Manager)?;
        self.entries=next_entries;self.journal_blocked=journal_blocked;self.expires=expires;self.revision=next;self.observed=now;Ok(next)
    }
    pub fn installed(&self,scope:&Scope)->Result<Vec<Installed>,Error>{
        if scope!=&self.scope{return Err(Error::Denied);}Ok(self.installed.values().cloned().collect())
    }
    /// Restore only verified authoritative remote metadata into a fresh
    /// manager/catalog. Offline cache cannot supply these records. Neither
    /// trust nor account authorization is reconstructed; tools start Off.
    pub fn restore_remote_installations(&mut self,scope:&Scope,expected:u64,manager:&mut ConnectorManager,
        records:Vec<RemoteInstallation>,now:u64,host_authorized:bool)->Result<u64,Error>{
        self.check(scope,expected,now)?;
        if !host_authorized||manager.scope()!=scope||!self.installed.is_empty()||!self.history.is_empty()
            ||!self.journal_entries.is_empty()||manager.installed().next().is_some()||records.len()>MAX_INSTALLS{return Err(Error::Denied);}
        let mut installed=BTreeMap::new();
        let mut history=BTreeMap::new();
        let mut journal_entries=BTreeMap::new();
        let mut entries=self.entries.clone();
        let mut manifests=Vec::new();
        for r in records{
            let h=&r.head;
            let v=h.active.as_ref().ok_or(Error::Invalid)?;
            if h.retired||h.revision==0||h.activation==0||v.revision==0||v.revision>h.revision
                ||h.installation!=r.entry.key.id||v.installed.key!=r.entry.key
                ||v.installed.manifest!=r.entry.manifest_sha256||v.installed.digest!=entry_digest(&r.entry)?
                ||r.entry.channel!=Channel::RemoteHttp||r.history.len()>16{return Err(Error::Invalid);}
            if installed.insert(h.installation.clone(),v.installed.clone()).is_some(){return Err(Error::Duplicate);}
            let mut seen=BTreeSet::new();
            let mut inactive=Vec::new();
            for (old,entry) in r.history{
                if old.key.id!=h.installation||old.key==v.installed.key||old.key!=entry.key
                    ||entry.channel!=Channel::RemoteHttp||entry_digest(&entry)?!=old.digest
                    ||entry.manifest_sha256!=old.manifest||!seen.insert(old.key.clone()){return Err(Error::Invalid);}
                remote_manifest::bytes(&entry)?;
                journal_entries.insert(old.key.clone(),entry);
                inactive.push(old);
            }
            remote_manifest::bytes(&r.entry)?;
            journal_entries.insert(r.entry.key.clone(),r.entry.clone());
            history.insert(h.installation.clone(),inactive);
            manifests.push(Manifest{connector:h.installation.clone(),version:r.entry.key.version.clone(),
                manifest_sha256:r.entry.manifest_sha256,transport:Transport::RemoteHttp});
            // Only fill missing cards; never replace a newer registry
            // observation or infer review/trust from installed bytes.
            entries.entry(r.entry.key.clone()).or_insert((r.entry,v.installed.digest,Trust::Unverified));
        }
        if entries.len()>MAX_ENTRIES{return Err(Error::Capacity);}
        let next=self.next()?;
        manager.restore_remote_manifests(manifests).map_err(|_|Error::Manager)?;
        self.installed=installed;self.history=history;self.entries=entries;self.journal_entries=journal_entries;
        self.revision=next;self.observed=now;Ok(next)
    }
    /// History is an inert inventory of verified journal manifests, not a
    /// catalog search result. Only the durable rollback path can use it.
    pub fn rollback_candidates(&self,scope:&Scope,id:&str)->Result<Vec<Installed>,Error>{
        if scope!=&self.scope{return Err(Error::Denied);}
        if !self.installed.contains_key(id){return Err(Error::Missing);}
        Ok(self.history.get(id).into_iter().flatten().filter(|old|
            self.journal_target(&old.key,self.observed).is_ok()).cloned().collect())
    }
    fn journal_target(&self,key:&Key,now:u64)->Result<(Entry,Installed),Error>{
        if self.journal_blocked.contains(key){return Err(Error::Denied);}
        let old=self.history.get(&key.id).and_then(|h|h.iter().find(|old|old.key==*key)).ok_or(Error::Missing)?;
        let e=self.journal_entries.get(key).ok_or(Error::Missing)?;
        if e.channel!=Channel::RemoteHttp||e.manifest_sha256!=old.manifest||entry_digest(e)?!=old.digest{
            return Err(Error::Stale);
        }
        remote_manifest::bytes(e)?;
        // A rebuildable cache cannot prove that a Registry version was
        // never withdrawn. Require a live exact review, even if negative
        // observations were lost by deletion/replacement of the sidecar.
        if e.source==Origin::Registry&&(now>=self.expires||!self.entries.get(key)
            .is_some_and(|(entry,d,trust)|entry==e&&*d==old.digest&&*trust==Trust::PublisherReviewed)){
            return Err(Error::Denied);
        }
        // A conflicting live observation requires explicit reconciliation;
        // it must not be silently replaced by historical metadata.
        if self.entries.get(key).is_some_and(|(_,d,_)|*d!=old.digest){return Err(Error::Stale);}
        Ok((e.clone(),old.clone()))
    }
    /// Manual historical manifests do not depend on catalog TTL. Registry
    /// history requires an exact live review throughout the operation.
    pub fn journal_rollback_expiry(&self,scope:&Scope,expected:u64,key:&Key,now:u64)->Result<Option<u64>,Error>{
        self.check(scope,expected,now)?;
        let (entry,_)=self.journal_target(key,now)?;
        Ok((entry.source==Origin::Registry).then_some(self.expires))
    }
    pub fn prepare_journal_rollback_fresh(&mut self,scope:&Scope,expected:u64,key:&Key,now:u64)->Result<Change,Error>{
        let mut nonce=[0;32];getrandom::fill(&mut nonce).map_err(|_|Error::Invalid)?;
        self.prepare_inner(scope,expected,Operation::Rollback,key,nonce,now,true)
    }
    /// Prepare a metadata install/update/rollback/removal. Unreviewed entries
    /// never install; local stdio additionally needs signature attestation,
    /// but this still registers metadata only and never launches a process.
    pub fn prepare_fresh(&mut self,scope:&Scope,expected:u64,op:Operation,key:&Key,now:u64)->Result<Change,Error>{
        let mut nonce=[0u8;32];
        getrandom::fill(&mut nonce).map_err(|_|Error::Invalid)?;
        self.prepare(scope,expected,op,key,nonce,now)
    }
    pub fn prepare(&mut self,scope:&Scope,expected:u64,op:Operation,key:&Key,nonce:Hash,now:u64)->Result<Change,Error>{
        self.prepare_inner(scope,expected,op,key,nonce,now,false)
    }
    fn prepare_inner(&mut self,scope:&Scope,expected:u64,op:Operation,key:&Key,nonce:Hash,now:u64,journal_rollback:bool)->Result<Change,Error>{
        self.check(scope,expected,now)?;
        if nonce==[0;32]{return Err(Error::Invalid);}
        let previous=self.installed.get(&key.id).cloned();
        let(entry,next)=if journal_rollback{
            if op!=Operation::Rollback{return Err(Error::Denied);}
            let(e,n)=self.journal_target(key,now)?;
            if previous.as_ref().is_none_or(|p|p.key==n.key){return Err(Error::Invalid);}
            (Some(e),Some(n))
        }else if op==Operation::Remove{
            if previous.as_ref().is_none_or(|p|p.key!=*key){return Err(Error::Missing);}(None,None)
        }else{
            if now>=self.expires{return Err(Error::Expired);}
            let(e,d,trust)=self.entries.get(key).ok_or(Error::Missing)?;
            if *trust==Trust::Unverified||(e.channel==Channel::LocalStdio&&*trust!=Trust::SignatureVerified)
                ||(e.source==Origin::Registry&&self.journal_blocked.contains(key)){return Err(Error::Denied);}
            let n=Installed{key:key.clone(),digest:*d,manifest:e.manifest_sha256};
            match op{
                Operation::Install if previous.is_none()=>{if self.installed.len()>=MAX_INSTALLS{return Err(Error::Capacity);}},
                Operation::Update if previous.as_ref().is_some_and(|p|p!=&n&&p.key.version!=n.key.version)
                    &&!self.history.get(&key.id).is_some_and(|h|h.iter().any(|old|old.key==n.key))=>{},
                Operation::Rollback if previous.as_ref().is_some_and(|p|p!=&n)&&self.history.get(&key.id).is_some_and(|h|h.contains(&n))=>{},
                _=>return Err(Error::Invalid),
            }
            (Some(e.clone()),Some(n))
        };
        let mut h=Sha256::new();h.update(b"f17-install-review-v1");h.update(self.epoch);h.update(expected.to_le_bytes());h.update([op as u8,u8::from(journal_rollback)]);h.update(nonce);
        for id in [scope.owner.as_str(),scope.workspace.as_str(),scope.project.as_ref().map_or("",|p|p.as_str()),scope.conversation.as_ref().map_or("",|c|c.as_str())]{field(&mut h,id.as_bytes());}
        for v in [&previous,&next]{
            if let Some(i)=v{h.update([1]);field(&mut h,i.key.id.as_bytes());field(&mut h,i.key.version.as_bytes());h.update(i.digest);h.update(i.manifest);}else{h.update([0]);}
        }
        let request=Request{scope:scope.clone(),action:if op==Operation::Remove{Action::Delete}else{Action::Install},fingerprint:h.finalize().into()};
        self.observed=now;Ok(Change{scope:scope.clone(),epoch:self.epoch,revision:expected,op,previous,next,entry,request,journal_rollback})
    }
    /// Product candidate for own signed local packages. Persistence is
    /// authoritative: verify exact journal receipt and current signed bytes
    /// before projecting the metadata. Failure requires host reconciliation,
    /// never replay or roll back the committed journal automatically.
    #[cfg(feature="signed-package-lab")]
    pub fn apply_signed(&mut self,scope:&Scope,change:Change,review:Review,
        manager:&mut ConnectorManager,policy:&Policy,now:u64,host_authorized:bool,
        journal:crate::installation_journal::Receipt,artifact:&crate::signed_package::InstalledArtifact,
        trust:&crate::signed_package::TrustBook,cancelled:impl FnMut()->bool)->Result<u64,Error>{
        if !host_authorized{return Err(Error::Denied);}
        let entry=change.entry().ok_or(Error::Invalid)?;
        if entry.channel!=Channel::LocalStdio||!journal.validates_signed(scope,&change,artifact.evidence(),artifact.manifest().permissions){
            return Err(Error::Denied);
        }
        artifact.verify(trust,scope,entry,now,cancelled).map_err(|_|Error::Denied)?;
        self.apply(scope,change,review,manager,policy,now,host_authorized)
    }
    /// Project a committed remote install/update/rollback or retirement.
    /// A receipt is obtained only after the authoritative host journal commits.
    /// Failure fences account observations; caller must reconcile from durable state.
    pub fn apply_committed_remote(&mut self,scope:&Scope,change:Change,review:Review,
        manager:&mut ConnectorManager,policy:&Policy,now:u64,host_authorized:bool,
        receipt:crate::installation_journal::Receipt)->Result<u64,Error>{
        if !host_authorized||manager.scope()!=scope||!receipt.validates(scope,&change){return Err(Error::Denied);}
        if change.entry().is_some_and(|e|e.channel!=Channel::RemoteHttp){return Err(Error::Denied);}
        let id=change.previous().or(change.next()).ok_or(Error::Invalid)?.key.id.clone();
        if change.operation()==Operation::Remove&&!manager.installed().any(|m|m.connector==id&&m.transport==Transport::RemoteHttp){return Err(Error::Denied);}
        // The journal committed before this projection. Revoke local handles
        // even if the remaining catalog review expires or state diverges.
        manager.invalidate_connectors(&BTreeSet::from([id])).map_err(|_|Error::Manager)?;
        self.apply(scope,change,review,manager,policy,now,host_authorized)
    }
    /// Apply reviewed metadata to the existing connector manager. Existing
    /// accounts/exposure for that connector are revoked by install/uninstall.
    /// Host must hold both managers exclusively and persist authoritative
    /// install metadata separately. No automatic account reconnection.
    pub fn apply(&mut self,scope:&Scope,change:Change,review:Review,manager:&mut ConnectorManager,policy:&Policy,now:u64,
        host_authorized:bool)->Result<u64,Error>{
        if change.journal_rollback{return Err(Error::Denied);}
        if now>=review.expires{return Err(Error::Expired);}
        if policy.decide(&change.request)!=Decision::Ask{return Err(Error::Denied);}
        self.validate_change(scope,&change,manager,now,host_authorized)?;
        let auth=policy.authorize(&change.request,Some(review.approval),now).map_err(|_|Error::Denied)?;
        if !auth.matches(&change.request,now){return Err(Error::Denied);}
        self.apply_projection(scope,change,manager,now,host_authorized)
    }
    /// Validate state before consuming approval or starting a durable change.
    fn validate_change(&self,scope:&Scope,change:&Change,manager:&ConnectorManager,now:u64,host_authorized:bool)->Result<String,Error>{
        self.check(scope,change.revision,now)?;
        if manager.scope()!=scope||!host_authorized||change.scope!=*scope||change.epoch!=self.epoch{return Err(Error::Denied);}
        if (change.op!=Operation::Remove&&!change.journal_rollback&&now>=self.expires){return Err(Error::Expired);}
        let id=change.previous.as_ref().or(change.next.as_ref()).ok_or(Error::Invalid)?.key.id.clone();
        if self.installed.get(&id)!=change.previous.as_ref(){return Err(Error::Stale);}
        // Detect divergence between this catalog and the connector manager.
        let live=manager.installed().find(|m|m.connector==id);
        if match(&change.previous,live){
            (None,None)=>false,(Some(p),Some(m))=>p.key.version!=m.version||p.manifest!=m.manifest_sha256,_=>true,
        }{return Err(Error::Stale);}
        self.next()?;
        match (&change.next,&change.entry){
            (Some(n),Some(entry))=>{
                if change.journal_rollback{
                    let(e,old)=self.journal_target(&n.key,now)?;
                    if change.op!=Operation::Rollback||e!=*entry||old!=*n{return Err(Error::Stale);}
                }else{
                    let (_,d,t)=self.entries.get(&n.key).ok_or(Error::Stale)?;
                    if *d!=n.digest||*t==Trust::Unverified||(entry.channel==Channel::LocalStdio&&*t!=Trust::SignatureVerified)
                        ||(entry.source==Origin::Registry&&self.journal_blocked.contains(&n.key))
                        ||entry_digest(entry)?!=*d{return Err(Error::Stale);}
                }
            },
            (None,None)=>{},
            _=>return Err(Error::Invalid),
        }
        Ok(id)
    }

    /// Consume real catalog approval before any authoritative DB effect.
    /// This opaque object cannot be serialized, cloned or used for another change.
    pub fn authorize_remote(&self,scope:&Scope,change:Change,manager:&ConnectorManager,
        policy:&Policy,approval:Approval,now:u64,deadline:u64)->Result<AuthorizedRemote,Error>{
        let id=self.validate_change(scope,&change,manager,now,true)?;
        if deadline.checked_sub(now).is_none_or(|n|n==0||n>MAX_REVIEW)
            ||(change.op!=Operation::Remove&&(!change.journal_rollback
                ||change.entry().is_some_and(|e|e.source==Origin::Registry))&&deadline>self.expires)
            ||change.entry().is_some_and(|e|e.channel!=Channel::RemoteHttp)
            ||change.previous().is_some()&&!manager.installed().any(|m|m.connector==id&&m.transport==Transport::RemoteHttp)
            ||deadline>approval.expires_ms()||policy.decide(&change.request)!=Decision::Ask{return Err(Error::Denied);}
        if !policy.authorize(&change.request,Some(approval),now).map_err(|_|Error::Denied)?.matches(&change.request,now){
            return Err(Error::Denied);
        }
        Ok(AuthorizedRemote{change,issued:now,deadline})
    }

    pub fn check_authorized_remote(&self,scope:&Scope,authorized:&AuthorizedRemote,manager:&ConnectorManager,now:u64)->Result<(),Error>{
        if now<authorized.issued||now>=authorized.deadline{return Err(Error::Expired);}
        self.validate_change(scope,&authorized.change,manager,now,true)?;
        Ok(())
    }

    /// Project only a correlated authoritative journal receipt. No new
    /// permission is inferred from this step. On any failure, the caller
    /// must keep the account fenced and reload authoritative state.
    pub fn project_remote(&mut self,scope:&Scope,authorized:AuthorizedRemote,manager:&mut ConnectorManager,
        receipt:crate::installation_journal::Receipt,now:u64)->Result<u64,Error>{
        let AuthorizedRemote{change,issued,deadline}=authorized;
        if now<issued||now>=deadline||!receipt.validates(scope,&change){return Err(Error::Stale);}
        let id=change.previous().or(change.next()).ok_or(Error::Invalid)?.key.id.clone();
        let entry=change.entry().cloned();
        if let Some(e)=&entry{remote_manifest::bytes(e)?;}
        let revision=self.apply_projection(scope,change,manager,now,true)?;
        if let Some(e)=entry{self.journal_entries.insert(e.key.clone(),e);}
        self.prune_journal_entries(&id);
        Ok(revision)
    }
    fn prune_journal_entries(&mut self,id:&str){
        let active=self.installed.get(id);
        let history=self.history.get(id);
        self.journal_entries.retain(|key,e|key.id!=id||
            active.into_iter().chain(history.into_iter().flatten()).any(|i|i.key==*key
                &&i.manifest==e.manifest_sha256&&entry_digest(e).ok()==Some(i.digest)));
        // Do not discard restrictive observations when history is pruned.
    }

    fn apply_projection(&mut self,scope:&Scope,change:Change,manager:&mut ConnectorManager,now:u64,
        host_authorized:bool)->Result<u64,Error>{
        let id=self.validate_change(scope,&change,manager,now,host_authorized)?;
        let next=self.next()?;
        match (&change.next,&change.entry){
            (Some(n),Some(e))=>{
                // validate_change already rechecked the exact catalog or
                // journal manifest before projecting.
                manager.install_reviewed(Manifest{connector:id.clone(),version:n.key.version.clone(),manifest_sha256:n.manifest,
                    transport:match e.channel{Channel::RemoteHttp=>Transport::RemoteHttp,Channel::LocalStdio=>Transport::LocalStdio}}).map_err(|_|Error::Manager)?;
                if let Some(p)=change.previous{
                    let h=self.history.entry(id.clone()).or_default();
                    // A rollback target becomes active and is no longer an
                    // inactive history entry. Keep the same newest-first
                    // activation semantics as the authoritative journal.
                    h.retain(|old|old.key!=n.key&&old.key!=p.key);
                    if h.len()==16{h.remove(0);}
                    h.push(p);
                }
                self.installed.insert(id.clone(),n.clone());
            }
            (None,None)=>{manager.uninstall(&id).map_err(|_|Error::Manager)?;self.installed.remove(&id);self.history.remove(&id);}
            _=>return Err(Error::Invalid),
        }
        self.prune_journal_entries(&id);
        self.revision=next;self.observed=now;Ok(next)
    }

}
