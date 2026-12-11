//! Owner-scoped named settings profiles. Local metadata and typed allowlist
//! only; saving/renaming never activates settings. No credentials or policy.
use super::*;
const MAX_PROFILES:i64=128;
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Record{pub id:String,pub name:String,pub revision:u64,pub digest:[u8;32],pub profile:Profile}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Summary{pub id:String,pub name:String,pub revision:u64,pub digest:[u8;32]}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Operation{Create,Update,Delete}
pub struct Change{uid:u32,owner:String,id:String,operation:Operation,prior:Option<Record>,next:Option<Record>,fingerprint:[u8;32]}
impl Change{
    pub fn operation(&self)->Operation{self.operation}
    pub fn previous(&self)->Option<&Record>{self.prior.as_ref()}
    pub fn next(&self)->Option<&Record>{self.next.as_ref()}
    pub fn fingerprint(&self)->[u8;32]{self.fingerprint}
}
pub struct Application{uid:u32,owner:String,record:Record,preview:Preview,fingerprint:[u8;32]}
impl Application{
    pub fn record(&self)->&Record{&self.record}
    pub fn preview(&self)->&Preview{&self.preview}
    pub fn fingerprint(&self)->[u8;32]{self.fingerprint}
}
fn id_valid(s:&str)->bool{!s.is_empty()&&s.len()<=64&&s.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'_'|b'-'))}
fn name_valid(s:&str)->bool{!s.trim().is_empty()&&s.len()<=128&&!s.chars().any(char::is_control)&&s==s.trim()}
fn digest(b:&[u8])->[u8;32]{Sha256::digest(b).into()}
async fn owner(tx:&mut Transaction<'_,Sqlite>,uid:u32)->Result<String>{
    let owner:Option<String>=sqlx::query_scalar("SELECT owner_id FROM local_owner WHERE linux_uid=?").bind(i64::from(uid)).fetch_optional(&mut **tx).await?;
    let owner=owner.ok_or(Error::Denied)?;
    let n:i64=sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE (type='table' AND name='owner_settings_profile') OR (type='trigger' AND name IN ('owner_settings_profile_insert_guard','owner_settings_profile_update_guard'))").fetch_one(&mut **tx).await?;
    if n==0{return Err(Error::Unsupported);}if n!=3{return Err(Error::Invalid);}Ok(owner)
}
type Row=(i64,i64,Option<String>,Option<Vec<u8>>,Option<Vec<u8>>);
enum Stored{Absent,Deleted,Live(Record)}
async fn stored(tx:&mut Transaction<'_,Sqlite>,owner:&str,id:&str)->Result<Stored>{
    if !id_valid(id){return Err(Error::Invalid);}
    let row:Option<Row>=sqlx::query_as("SELECT revision,deleted,name,payload,digest FROM owner_settings_profile WHERE owner_id=? AND id=?")
        .bind(owner).bind(id).fetch_optional(&mut **tx).await?;
    match row{
        None=>Ok(Stored::Absent),
        Some((r,1,None,None,None)) if r>0=>Ok(Stored::Deleted),
        Some((r,0,Some(name),Some(bytes),Some(d))) if r>0&&name_valid(&name)&&bytes.len()<=MAX_JSON=>{
            let hash:[u8;32]=d.try_into().map_err(|_|Error::Invalid)?;
            if hash!=digest(&bytes){return Err(Error::Invalid);}
            let profile=Profile::parse(&bytes)?;
            Ok(Stored::Live(Record{id:id.to_owned(),name,revision:r as u64,digest:hash,profile}))
        },
        _=>Err(Error::Invalid),
    }
}
fn hash_record(h:&mut Sha256,r:&Option<Record>){
    if let Some(r)=r{h.update([1]);field(h,r.id.as_bytes());field(h,r.name.as_bytes());h.update(r.revision.to_le_bytes());h.update(r.digest);}
    else{h.update([0]);}
}
fn change_hash(uid:u32,owner:&str,id:&str,op:Operation,prior:&Option<Record>,next:&Option<Record>)->[u8;32]{
    let mut h=Sha256::new();h.update(b"f17-named-profile-change-v1");h.update(uid.to_le_bytes());field(&mut h,owner.as_bytes());field(&mut h,id.as_bytes());h.update([op as u8]);
    hash_record(&mut h,prior);hash_record(&mut h,next);h.finalize().into()
}
fn application_hash(uid:u32,owner:&str,record:&Record,preview:&Preview)->[u8;32]{
    let mut h=Sha256::new();h.update(b"f17-named-profile-apply-v1");h.update(uid.to_le_bytes());field(&mut h,owner.as_bytes());
    field(&mut h,record.id.as_bytes());field(&mut h,record.name.as_bytes());h.update(record.revision.to_le_bytes());h.update(record.digest);
    h.update(preview.fingerprint());h.finalize().into()
}
impl Instance{
    pub async fn list_settings_profiles(&self,uid:u32)->Result<Vec<Summary>>{
        let mut tx=self.pool.begin().await?;let owner=owner(&mut tx,uid).await?;
        let ids:Vec<String>=sqlx::query_scalar("SELECT id FROM owner_settings_profile WHERE owner_id=? AND deleted=0 ORDER BY id LIMIT 129")
            .bind(&owner).fetch_all(&mut *tx).await?;
        if ids.len()>MAX_PROFILES as usize{return Err(Error::Invalid);}
        let mut result=Vec::new();
        for id in ids{match stored(&mut tx,&owner,&id).await?{
            Stored::Live(r)=>result.push(Summary{id:r.id,name:r.name,revision:r.revision,digest:r.digest}),
            _=>return Err(Error::Stale),
        }}
        tx.commit().await?;Ok(result)
    }
    pub async fn settings_profile(&self,uid:u32,id:&str)->Result<Option<Record>>{
        let mut tx=self.pool.begin().await?;let owner=owner(&mut tx,uid).await?;
        let r=match stored(&mut tx,&owner,id).await?{Stored::Live(r)=>Some(r),_=>None};
        tx.commit().await?;Ok(r)
    }
    /// expected=0 for create; update requires exact current revision.
    /// Deleted ids are retired permanently (bounded tombstones). Names need
    /// not be unique; stable ids are the identity. No activation on save.
    pub async fn preview_save_settings_profile(&self,uid:u32,id:&str,expected:u64,name:&str,profile:Profile)->Result<Change>{
        if !id_valid(id)||!name_valid(name){return Err(Error::Invalid);}
        let bytes=profile.encode()?;
        let mut tx=self.pool.begin().await?;let owner=owner(&mut tx,uid).await?;
        let prior=match stored(&mut tx,&owner,id).await?{
            Stored::Absent if expected==0=>{
                let n:i64=sqlx::query_scalar("SELECT count(*) FROM owner_settings_profile WHERE owner_id=?").bind(&owner).fetch_one(&mut *tx).await?;
                if n>=MAX_PROFILES{return Err(Error::Unsupported);}None
            },
            Stored::Live(r) if r.revision==expected=>Some(r),
            _=>return Err(Error::Stale),
        };
        let revision=expected.checked_add(1).filter(|n|*n<=i64::MAX as u64).ok_or(Error::Invalid)?;
        let operation=if prior.is_some(){Operation::Update}else{Operation::Create};
        let next=Some(Record{id:id.into(),name:name.into(),revision,digest:digest(&bytes),profile});
        let fingerprint=change_hash(uid,&owner,id,operation,&prior,&next);
        tx.commit().await?;Ok(Change{uid,owner,id:id.into(),operation,prior,next,fingerprint})
    }
    pub async fn preview_delete_settings_profile(&self,uid:u32,id:&str,expected:u64)->Result<Change>{
        let mut tx=self.pool.begin().await?;let owner=owner(&mut tx,uid).await?;
        let prior=match stored(&mut tx,&owner,id).await?{Stored::Live(r) if r.revision==expected&&r.revision<i64::MAX as u64=>Some(r),_=>return Err(Error::Stale)};
        let next=None;let operation=Operation::Delete;let fingerprint=change_hash(uid,&owner,id,operation,&prior,&next);
        tx.commit().await?;Ok(Change{uid,owner,id:id.into(),operation,prior,next,fingerprint})
    }
    /// Compare snapshot and commit owner-scoped revision. Deletion clears
    /// payload/name/digest and retains id/revision, not a physical erase.
    pub async fn apply_settings_profile_change(&mut self,uid:u32,change:Change,confirmed:[u8;32],authorized:bool)->Result<Option<Record>>{
        if !authorized||uid!=change.uid{return Err(Error::Denied);}
        if confirmed!=change.fingerprint{return Err(Error::Unreviewed);}
        let mut tx=self.pool.begin().await?;let owner=owner(&mut tx,uid).await?;
        if owner!=change.owner{return Err(Error::Denied);}
        if change_hash(uid,&owner,&change.id,change.operation,&change.prior,&change.next)!=confirmed{return Err(Error::Stale);}
        match (stored(&mut tx,&owner,&change.id).await?,&change.prior){
            (Stored::Absent,None)=>{},
            (Stored::Live(r),Some(p)) if &r==p=>{},
            _=>return Err(Error::Stale),
        }
        let n=match (&change.next,&change.prior,change.operation){
            (Some(r),None,Operation::Create)=>{
                let count:i64=sqlx::query_scalar("SELECT count(*) FROM owner_settings_profile WHERE owner_id=?").bind(&owner).fetch_one(&mut *tx).await?;
                if count>=MAX_PROFILES{return Err(Error::Unsupported);}
                sqlx::query("INSERT INTO owner_settings_profile(owner_id,id,revision,deleted,name,payload,digest) VALUES(?,?,1,0,?,?,?)")
                    .bind(&owner).bind(&r.id).bind(&r.name).bind(r.profile.encode()?).bind(r.digest.as_slice()).execute(&mut *tx).await?.rows_affected()
            },
            (Some(r),Some(p),Operation::Update)=>sqlx::query("UPDATE owner_settings_profile SET revision=?,name=?,payload=?,digest=? WHERE owner_id=? AND id=? AND revision=? AND deleted=0")
                .bind(r.revision as i64).bind(&r.name).bind(r.profile.encode()?).bind(r.digest.as_slice()).bind(&owner).bind(&r.id).bind(p.revision as i64).execute(&mut *tx).await?.rows_affected(),
            (None,Some(p),Operation::Delete)=>{
                let next=p.revision.checked_add(1).filter(|n|*n<=i64::MAX as u64).ok_or(Error::Invalid)?;
                sqlx::query("UPDATE owner_settings_profile SET revision=?,deleted=1,name=NULL,payload=NULL,digest=NULL WHERE owner_id=? AND id=? AND revision=? AND deleted=0")
                    .bind(next as i64).bind(&owner).bind(&p.id).bind(p.revision as i64).execute(&mut *tx).await?.rows_affected()
            },
            _=>return Err(Error::Invalid),
        };
        if n!=1{return Err(Error::Stale);}
        tx.commit().await?;Ok(change.next)
    }
    /// Reuse the same portable-settings preview on a concrete target.
    pub async fn preview_named_settings_application(&self,uid:u32,id:&str,expected:u64,scope:&PreferenceScope)->Result<Application>{
        let mut tx=self.pool.begin().await?;let owner=owner(&mut tx,uid).await?;
        let record=match stored(&mut tx,&owner,id).await?{Stored::Live(r) if r.revision==expected=>r,_=>return Err(Error::Stale)};
        let prior=read(&mut tx,uid,scope).await?;
        if prior.owner!=owner{return Err(Error::Denied);}
        let preview=preview_from(uid,scope,prior,record.profile.clone())?;
        let fingerprint=application_hash(uid,&owner,&record,&preview);
        tx.commit().await?;Ok(Application{uid,owner,record,preview,fingerprint})
    }
    /// Revalidate profile and target preferences together, within the same
    /// transaction. No implicit application from save or import.
    pub async fn apply_named_settings_profile(&mut self,uid:u32,scope:&PreferenceScope,plan:Application,confirmed:[u8;32],authorized:bool)->Result<Applied>{
        if !authorized||uid!=plan.uid||scope!=plan.preview.scope(){return Err(Error::Denied);}
        if confirmed!=plan.fingerprint{return Err(Error::Unreviewed);}
        let mut tx=self.pool.begin().await?;let owner=owner(&mut tx,uid).await?;
        if owner!=plan.owner{return Err(Error::Denied);}
        match stored(&mut tx,&owner,&plan.record.id).await?{Stored::Live(r) if r==plan.record=>{},_=>return Err(Error::Stale)}
        if application_hash(uid,&owner,&plan.record,&plan.preview)!=confirmed{return Err(Error::Stale);}
        let fp=plan.preview.fingerprint();
        let applied=apply_in(&mut tx,uid,scope,plan.preview,fp,true).await?;
        tx.commit().await?;Ok(Applied{changed:applied.changed,fingerprint:confirmed})
    }
}
