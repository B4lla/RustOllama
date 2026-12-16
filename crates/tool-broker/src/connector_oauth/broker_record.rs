//! Access-only OAuth credential format for F18's existing OS vault.
//! Not a second vault, durable authority, login or refresh implementation.
//! Metadata must be tied to the authoritative account/catalog by the host.
//! Secrets are never serialized by the metadata object or returned to models.
use super::{Binding,Metadata,Token,Error,Hash,field,bearer_valid,words,custody::Book};
use sha2::{Digest,Sha256};
use zeroize::Zeroizing;
use std::{cell::RefCell,rc::Rc};

const MAX:usize=2560; // F18 OS vault maximum.
const MAGIC:&[u8;4]=b"ROB1";
pub const MAX_METADATA_BYTES:usize=16*1024;
/// Private wire format: contains neither access/refresh tokens, code, PKCE
/// verifier, browser state nor a grant. Fresh verified Metadata is required
/// at restore, rather than treating a persisted endpoint as authority.
#[derive(serde::Serialize,serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    version:u8,binding:Hash,metadata:Hash,authorization:Hash,
    oauth_generation:u32,locator:Hash,generation:u64,issued:u64,expires:u64,
    scopes:Vec<String>,fingerprint:Hash,
}
/// Non-authoritative identity projection of persisted metadata. This cannot
/// restore an OAuth Record, stage a secret or authorize a request.
#[derive(Clone,Copy,PartialEq,Eq)]
pub struct StoredSlot{
    pub locator:Hash,pub generation:u64,pub expires_ms:u64,
}
/// For local inventory only, including expired records. The caller must
/// verify the physical CAS object and compare the exact anchored vault slot.
pub fn inspect_stored_slot(raw:&[u8],now:u64)->Result<StoredSlot,Error>{
    if raw.is_empty()||raw.len()>MAX_METADATA_BYTES{return Err(Error::Capacity);}
    let s:Stored=serde_json::from_slice(raw).map_err(|_|Error::Invalid)?;
    if s.version!=1||s.binding==[0;32]||s.metadata==[0;32]||s.authorization==[0;32]
        ||s.fingerprint==[0;32]||s.locator==[0;32]||s.generation==0||s.oauth_generation>128
        ||!words(&s.scopes)||now<s.issued
        ||s.expires.checked_sub(s.issued).is_none_or(|v|v==0||v>86_400_000)
        ||serde_json::to_vec(&s).map_err(|_|Error::Invalid)?.as_slice()!=raw{
        return Err(Error::Stale);
    }
    Ok(StoredSlot{locator:s.locator,generation:s.generation,expires_ms:s.expires})
}
fn binding_digest(binding:&Binding)->Hash{
    let mut h=Sha256::new();h.update(b"f18-oauth-metadata-binding-v1");binding.feed(&mut h);h.finalize().into()
}
#[derive(Clone,PartialEq,Eq)]
pub struct Record {
    binding:Binding, metadata:Metadata, authorization:Hash,
    oauth_generation:u32, locator:Hash, generation:u64,
    issued:u64, expires:u64, scopes:Vec<String>,
}
impl Record {
    pub fn binding(&self)->&Binding{&self.binding}
    pub fn locator(&self)->Hash{self.locator}
    pub fn generation(&self)->u64{self.generation}
    pub fn authorization(&self)->Hash{self.authorization}
    pub fn expires_ms(&self)->u64{self.expires}
    pub fn resource(&self)->&str{self.metadata.resource()}
    pub fn fingerprint(&self)->Hash{
        let mut h=Sha256::new();h.update(b"f18-oauth-access-record-v1");
        self.binding.feed(&mut h);h.update(self.metadata.digest());
        h.update(self.authorization);h.update(self.oauth_generation.to_be_bytes());
        h.update(self.locator);h.update(self.generation.to_be_bytes());
        h.update(self.issued.to_be_bytes());h.update(self.expires.to_be_bytes());
        for s in &self.scopes{field(&mut h,s.as_bytes());}
        h.finalize().into()
    }
    pub fn metadata_bytes(&self,now:u64)->Result<Vec<u8>,Error>{
        self.check(now)?;
        let stored=Stored{version:1,binding:binding_digest(&self.binding),metadata:self.metadata.digest(),
            authorization:self.authorization,oauth_generation:self.oauth_generation,locator:self.locator,
            generation:self.generation,issued:self.issued,expires:self.expires,scopes:self.scopes.clone(),
            fingerprint:self.fingerprint()};
        let bytes=serde_json::to_vec(&stored).map_err(|_|Error::Invalid)?;
        if bytes.len()>MAX_METADATA_BYTES{return Err(Error::Capacity);}Ok(bytes)
    }
    /// Restore metadata only, after independently verifying the current
    /// issuer/resource/client/scopes and exact F01 binding. The sealed F18
    /// record will check the same fingerprint on every authorized use.
    pub fn restore_metadata(raw:&[u8],binding:Binding,metadata:Metadata,now:u64)->Result<Self,Error>{
        if raw.is_empty()||raw.len()>MAX_METADATA_BYTES{return Err(Error::Capacity);}
        let s:Stored=serde_json::from_slice(raw).map_err(|_|Error::Invalid)?;
        if s.version!=1||s.binding!=binding_digest(&binding)||s.metadata!=metadata.digest(){return Err(Error::Stale);}
        let r=Self{binding,metadata,authorization:s.authorization,oauth_generation:s.oauth_generation,
            locator:s.locator,generation:s.generation,issued:s.issued,expires:s.expires,scopes:s.scopes};
        if s.fingerprint!=r.fingerprint()||r.metadata_bytes(now)?.as_slice()!=raw{return Err(Error::Stale);}
        Ok(r)
    }
    /// Consumes the actual OAuth token. No refresh material is accepted in
    /// this first profile. The authenticated host must explicitly create
    /// the exact F18 slot via its normal durable creation API.
    /// Callback receives only a temporary bounded record; no secret getter.
    pub fn seal<T>(token:Token,locator:Hash,generation:u64,now:u64,
        consume:impl FnOnce(&[u8])->Result<T,Error>)->Result<(Self,T),Error>{
        let Token{binding,metadata,access,expires,issued,authorization,scopes,refresh,generation:oauth_generation}=token;
        let access=Zeroizing::new(access);
        if let Some(r)=refresh{
            let _retired=Zeroizing::new(r.secret);
            return Err(Error::Denied);
        }
        let r=Self{binding,metadata,authorization,oauth_generation,locator,generation,issued,expires,scopes};
        r.check(now)?;
        if !bearer_valid(&access)||access.len()>MAX-36{return Err(Error::Capacity);}
        let mut encoded=Zeroizing::new(Vec::with_capacity(MAX));
        encoded.extend_from_slice(MAGIC);encoded.extend_from_slice(&r.fingerprint());
        encoded.extend_from_slice(access.as_bytes());
        let stored=consume(&encoded)?;
        Ok((r,stored))
    }
    fn check(&self,now:u64)->Result<(),Error>{
        if !self.binding.valid()||!self.metadata.valid()||self.authorization==[0;32]
            ||self.locator==[0;32]||self.generation==0||self.oauth_generation>128
            ||!words(&self.scopes)||self.scopes.iter().any(|s|!self.metadata.scopes.contains(s))
            ||self.expires.checked_sub(self.issued).is_none_or(|v|v==0||v>86_400_000){
            return Err(Error::Denied);
        }
        if now<self.issued||now>=self.expires{return Err(Error::Expired);}
        Ok(())
    }
    fn bearer<'a>(&self,raw:&'a[u8],now:u64)->Result<&'a str,Error>{
        self.check(now)?;
        if raw.len()<=36||raw.len()>MAX||&raw[..4]!=MAGIC||raw[4..36]!=self.fingerprint(){
            return Err(Error::Denied);
        }
        let bearer=std::str::from_utf8(&raw[36..]).map_err(|_|Error::Invalid)?;
        if !bearer_valid(bearer){return Err(Error::Invalid);}
        Ok(bearer)
    }
    fn open(&self,raw:&[u8],now:u64)->Result<ScopedBook,Error>{
        let access=self.bearer(raw,now)?.to_owned();
        let token=Token{binding:self.binding.clone(),metadata:self.metadata.clone(),access,
            expires:self.expires,issued:self.issued,authorization:self.authorization,
            scopes:self.scopes.clone(),refresh:None,generation:self.oauth_generation};
        Ok(ScopedBook(Book::from_broker_token(token,now)))
    }
}
/// Private one-call resident token. Wipe its owned access string on all
/// normal/error/unwind exits. This is not a guarantee against OS memory
/// dumps, TLS/HTTP library copies, swap or allocator internals.
pub(crate) struct ScopedBook(pub(crate) Book);
impl Drop for ScopedBook{fn drop(&mut self){self.0.wipe_broker_token();}}
struct Staged{fingerprint:Hash,bytes:Zeroizing<Vec<u8>>,deadline:u64,until:std::time::Instant}
#[derive(Clone)]
pub struct Stage{record:Record,inner:Rc<RefCell<Option<Staged>>>}
impl Stage{
    pub fn new(record:Record,now:u64)->Result<Self,Error>{
        record.check(now)?;Ok(Self{record,inner:Rc::new(RefCell::new(None))})
    }
    pub fn record(&self)->&Record{&self.record}
    /// Trusted F18 local custody consumer only, after durable use intent.
    /// A mismatch retires the supplied staging attempt; no replacement.
    pub fn stage(&self,raw:&[u8],fingerprint:Hash,now:u64,deadline:u64)->Result<(),Error>{
        let mut slot=self.inner.try_borrow_mut().map_err(|_|Error::Denied)?;
        // A second staging attempt must never leave the old bearer
        // available, even when the new request has the same fingerprint.
        if slot.take().is_some(){return Err(Error::Denied);}
        if fingerprint==[0;32]||deadline<=now||deadline>self.record.expires
            ||deadline-now>60_000{return Err(Error::Denied);}
        self.record.bearer(raw,now)?;
        let until=std::time::Instant::now().checked_add(std::time::Duration::from_millis(deadline-now)).ok_or(Error::Capacity)?;
        *slot=Some(Staged{fingerprint,bytes:Zeroizing::new(raw.to_vec()),deadline,until});Ok(())
    }
    pub(crate) fn take(&self,fingerprint:Hash,now:u64,deadline:u64)->Result<ScopedBook,Error>{
        let staged=self.inner.try_borrow_mut().map_err(|_|Error::Denied)?.take().ok_or(Error::Denied)?;
        if staged.fingerprint!=fingerprint||now>=staged.deadline||deadline<=now||deadline>staged.deadline
            ||std::time::Instant::now()>=staged.until{
            return Err(Error::Stale);
        }
        self.record.open(&staged.bytes,now)
    }
    pub fn clear(&self){if let Ok(mut slot)=self.inner.try_borrow_mut(){slot.take();}}
}


#[cfg(test)]
mod tests{
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::Scope;
    use ai_domain::{OwnerId,WorkspaceId,ConversationId,ProjectId};
    fn token()->Token{
        Token{
            binding:Binding{scope:Scope{owner:OwnerId::parse("owner").unwrap(),
                workspace:WorkspaceId::parse("workspace").unwrap(),project:Some(ProjectId::parse("project").unwrap()),
                conversation:Some(ConversationId::parse("chat").unwrap())},
                connector:"stripe".into(),account:"acct".into(),manifest:[1;32],
                account_epoch:1,policy_revision:1},
            metadata:Metadata{resource:"https://mcp.example.com/mcp".into(),
                issuer:"https://auth.example.com".into(),authorization:"https://auth.example.com/authorize".into(),
                token:"https://auth.example.com/token".into(),client_id:"client".into(),
                scopes:vec!["read".into()],iss_required:true,evidence:[2;32],revocation:None},
            access:"fixture-access".into(),expires:10_000,issued:1,authorization:[3;32],
            scopes:vec!["read".into()],refresh:None,generation:0,
        }
    }
    fn sealed()->(Record,Zeroizing<Vec<u8>>){
        Record::seal(token(),[4;32],1,2,|raw|Ok(Zeroizing::new(raw.to_vec()))).unwrap()
    }
    #[test]
    fn broker_login_handoff_retires_original_book(){
        use crate::connectors::{ConnectorManager,Manifest,Transport};
        use super::super::custody::State;
        let token=token();let binding=token.binding.clone();
        let mut manager=ConnectorManager::new(binding.scope.clone(),[9;32]).unwrap();
        manager.install_reviewed(Manifest{connector:binding.connector.clone(),version:"v1".into(),
            manifest_sha256:binding.manifest,transport:Transport::RemoteHttp}).unwrap();
        let mut book=Book::from_broker_token(token,2);
        let token=book.take_broker_login(&mut manager,&binding,3,true).unwrap();
        assert_eq!(book.view(&binding,3).unwrap().state,State::Uncertain);
        assert!(book.take_broker_login(&mut manager,&binding,4,true).is_err());
        assert!(book.preflight_login(&manager,&binding,4,true).is_err());
        assert!(Record::seal(token,[4;32],1,4,|_|Ok(())).is_ok());
    }
    #[test]
    fn metadata_roundtrip_requires_fresh_exact_binding_and_issuer(){
        let (r,raw)=sealed();let bytes=r.metadata_bytes(3).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("fixture-access"));
        let restored=Record::restore_metadata(&bytes,r.binding.clone(),r.metadata.clone(),3).unwrap();
        assert_eq!(restored.fingerprint(),r.fingerprint());assert!(restored.bearer(&raw,3).is_ok());
        let mut b=r.binding.clone();b.account_epoch+=1;
        assert!(Record::restore_metadata(&bytes,b,r.metadata.clone(),3).is_err());
        let mut m=r.metadata.clone();m.evidence=[8;32];
        assert!(Record::restore_metadata(&bytes,r.binding.clone(),m,3).is_err());
        let mut modified=bytes.clone();modified.push(b' ');
        assert!(Record::restore_metadata(&modified,r.binding.clone(),r.metadata.clone(),3).is_err());
        assert!(Record::restore_metadata(&bytes,r.binding.clone(),r.metadata.clone(),10_000).is_err());
    }
    #[test]
    fn inventory_projection_accepts_expired_canonical_metadata_only(){
        let (r,_)=sealed();
        let raw=r.metadata_bytes(3).unwrap();
        let observed=inspect_stored_slot(&raw,10_000).unwrap();
        assert_eq!(observed.locator,r.locator());
        assert_eq!(observed.generation,r.generation());
        assert_eq!(observed.expires_ms,r.expires_ms());
        assert!(inspect_stored_slot(&raw,0).is_err());
        assert!(Record::restore_metadata(&raw,r.binding.clone(),r.metadata.clone(),10_000).is_err());
        let mut modified=raw.clone();modified.push(b' ');
        assert!(inspect_stored_slot(&modified,3).is_err());
        let mut stored:Stored=serde_json::from_slice(&raw).unwrap();
        stored.generation=0;
        assert!(inspect_stored_slot(&serde_json::to_vec(&stored).unwrap(),3).is_err());
    }
    #[test]
    fn exact_record_and_generation_only(){
        let (r,raw)=sealed();
        let other=Record::seal(token(),[4;32],2,2,|_|Ok(())).unwrap().0;
        assert_ne!(r.fingerprint(),other.fingerprint());
        assert!(other.bearer(&raw,3).is_err());
        assert!(r.bearer(&raw,10_000).is_err());
        let mut malformed=Zeroizing::new(raw.to_vec());malformed[0]=0;
        assert!(r.bearer(&malformed,3).is_err());
    }
    #[test]
    fn staged_record_consumed_once_and_wrong_call_retires_it(){
        let (r,raw)=sealed();let stage=Stage::new(r,2).unwrap();
        stage.stage(&raw,[5;32],3,100).unwrap();
        assert!(stage.stage(&raw,[5;32],3,100).is_err());
        assert!(stage.take([5;32],4,90).is_err());
        stage.stage(&raw,[6;32],4,100).unwrap();
        assert!(stage.take([5;32],4,90).is_err());
        assert!(stage.take([6;32],4,90).is_err());
        stage.stage(&raw,[7;32],5,100).unwrap();
        assert!(stage.take([7;32],6,90).is_ok());
        assert!(stage.take([7;32],7,90).is_err());
    }
    #[test]
    fn rejected_restage_clears_previous_bytes_for_all_clones(){
        let (r,raw)=sealed();let stage=Stage::new(r,2).unwrap();
        let other=stage.clone();
        stage.stage(&raw,[5;32],3,100).unwrap();
        assert!(other.stage(&[],[0;32],4,4).is_err());
        assert!(stage.take([5;32],4,90).is_err());
        stage.stage(&raw,[6;32],5,100).unwrap();
        other.clear();
        assert!(stage.take([6;32],6,90).is_err());
    }
    #[test]
    fn deadline_cannot_extend_or_be_expired(){
        let (r,raw)=sealed();let stage=Stage::new(r,2).unwrap();
        stage.stage(&raw,[5;32],3,100).unwrap();
        assert!(stage.take([5;32],4,101).is_err());
        stage.stage(&raw,[6;32],5,100).unwrap();
        assert!(stage.take([6;32],100,100).is_err());
        assert!(stage.stage(&raw,[7;32],10_000,10_001).is_err());
    }
}
