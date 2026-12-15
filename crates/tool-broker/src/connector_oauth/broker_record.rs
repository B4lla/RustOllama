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
struct Staged{fingerprint:Hash,bytes:Zeroizing<Vec<u8>>,deadline:u64}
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
        if slot.is_some()||fingerprint==[0;32]||deadline<=now||deadline>self.record.expires
            ||deadline-now>60_000{return Err(Error::Denied);}
        self.record.bearer(raw,now)?;
        *slot=Some(Staged{fingerprint,bytes:Zeroizing::new(raw.to_vec()),deadline});Ok(())
    }
    pub(crate) fn take(&self,fingerprint:Hash,now:u64,deadline:u64)->Result<ScopedBook,Error>{
        let staged=self.inner.try_borrow_mut().map_err(|_|Error::Denied)?.take().ok_or(Error::Denied)?;
        if staged.fingerprint!=fingerprint||now>=staged.deadline||deadline>staged.deadline{
            return Err(Error::Stale);
        }
        self.record.open(&staged.bytes,now)
    }
    pub fn clear(&self){if let Ok(mut slot)=self.inner.try_borrow_mut(){slot.take();}}
}
