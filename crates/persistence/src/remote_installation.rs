//! Exact F01 remote installation inventory imported from #23. No activation
//! or credential effects: commit requires the resident F18 fence.
use crate::{Instance, PreferenceScope, StoreError};
use sqlx::{Sqlite, Transaction};

pub type Hash = [u8;32];
#[derive(Debug)]
pub enum Error { Unsupported, Invalid, Denied, Stale, Store(StoreError) }
impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self { Self::Store(StoreError::Sql(e)) }
}
type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revision {
    pub number: u64,
    pub version: String,
    pub manifest_hash: Hash,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    pub revision: u64,
    pub activation: u64,
    pub active: Option<Revision>,
    pub retired: bool,
}
fn int(n:u64)->Result<i64>{i64::try_from(n).map_err(|_|Error::Invalid)}
fn uint(n:i64)->Result<u64>{u64::try_from(n).map_err(|_|Error::Invalid)}
fn id(s:&str)->bool{
    !s.is_empty()&&s.len()<=128&&s.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'_'|b'-'))
}
fn version(s:&str)->bool{
    !s.is_empty()&&s.len()<=128&&!s.chars().any(char::is_control)
}

async fn owner(tx:&mut Transaction<'_,Sqlite>,uid:u32,expected:&str,scope:&PreferenceScope)->Result<String>{
    // Exact scope only. A connector in a different project or workspace
    // cannot be updated through a conversation in this scope.
    if !matches!(scope,PreferenceScope::Workspace(_)|PreferenceScope::Project(_)){return Err(Error::Denied);}
    let owner=crate::scheduled_jobs::owner(tx,uid,scope).await.map_err(Error::Store)?;
    if owner!=expected{return Err(Error::Denied);}
    let count:i64=sqlx::query_scalar(
        "SELECT count(*) FROM sqlite_schema WHERE type='table' AND name IN ('extension_installation','extension_revision','extension_activation','connector_account','cas_ref','cas_blob')")
        .fetch_one(&mut **tx).await?;
    if count!=6{return Err(Error::Unsupported);}
    Ok(owner)
}
async fn revision(tx:&mut Transaction<'_,Sqlite>,owner:&str,id:&str,number:u64)->Result<Option<Revision>>{
    let row:Option<(String,Vec<u8>)>=sqlx::query_as(
        "SELECT version_label,manifest_hash FROM extension_revision WHERE owner_id=? AND installation_id=? AND revision_no=?")
        .bind(owner).bind(id).bind(int(number)?).fetch_optional(&mut **tx).await?;
    row.map(|(version_label,hash)|{
        let hash:Hash=hash.try_into().map_err(|_|Error::Invalid)?;
        if !version(&version_label)||hash==[0;32]||number==0{return Err(Error::Invalid);}
        Ok(Revision{number,version:version_label,manifest_hash:hash})
    }).transpose()
}
async fn read_head(tx:&mut Transaction<'_,Sqlite>,owner:&str,scope:&PreferenceScope,id:&str)->Result<Option<Head>>{
    let row:Option<(i64,String,String,Option<i64>)>=sqlx::query_as(
        "SELECT scope_kind,scope_id,kind,retired_ms FROM extension_installation WHERE owner_id=? AND installation_id=?")
        .bind(owner).bind(id).fetch_optional(&mut **tx).await?;
    let Some((kind,sid,ty,retired))=row else{return Ok(None);};
    let (expected_kind,expected_sid)=scope.parts();
    if kind!=expected_kind||sid!=expected_sid||!matches!(ty.as_str(),"connector"|"mcp"){return Err(Error::Denied);}
    let latest:i64=sqlx::query_scalar("SELECT coalesce(max(revision_no),0) FROM extension_revision WHERE owner_id=? AND installation_id=?")
        .bind(owner).bind(id).fetch_one(&mut **tx).await?;
    let act:Option<(i64,Option<i64>)>=sqlx::query_as(
        "SELECT version_no,revision_no FROM extension_activation WHERE owner_id=? AND installation_id=? ORDER BY version_no DESC LIMIT 1")
        .bind(owner).bind(id).fetch_optional(&mut **tx).await?;
    let (activation,active)=act.unwrap_or((0,None));
    let active=match active{
        Some(n) if n>0&&n<=latest=>Some(revision(tx,owner,id,uint(n)?).await?.ok_or(Error::Invalid)?),
        Some(_)=>return Err(Error::Invalid),
        None=>None,
    };
    if retired.is_some()&&active.is_some(){return Err(Error::Invalid);}
    Ok(Some(Head{revision:uint(latest)?,activation:uint(activation)?,active,retired:retired.is_some()}))
}
impl Instance {
    pub async fn remote_installation_head(&self,uid:u32,expected_owner:&str,scope:&PreferenceScope,installation:&str)->Result<Option<Head>>{
        if !id(installation){return Err(Error::Invalid);}
        let mut tx=self.pool.begin().await?;
        let owner=owner(&mut tx,uid,expected_owner,scope).await?;
        let result=read_head(&mut tx,&owner,scope,installation).await?;
        tx.commit().await?;Ok(result)
    }

}


/// Reviewed immutable revision, including the scoped CAS reference and the
/// permission/review metadata that a trusted host must independently verify.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewedRevision {
    pub revision: Revision,
    pub manifest_ref: String,
    pub permissions: Hash,
    pub review_ref: String,
    pub reviewed_ms: u64,
    pub last_activation_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InventoryRecord {
    pub installation: String,
    pub head: Head,
    pub active: ReviewedRevision,
    /// Previously activated revisions only, oldest to newest by latest use.
    pub history: Vec<ReviewedRevision>,
}

type RevisionRow = (i64, String, Vec<u8>, String, Vec<u8>, String, i64, i64);

fn reviewed(row: RevisionRow, now: u64) -> Result<ReviewedRevision> {
    let (number, label, manifest, manifest_ref, permissions, review_ref, at, activation) = row;
    let number = uint(number)?;
    let reviewed_ms = uint(at)?;
    let last_activation_ms = uint(activation)?;
    let manifest_hash: Hash = manifest.try_into().map_err(|_| Error::Invalid)?;
    let permissions: Hash = permissions.try_into().map_err(|_| Error::Invalid)?;
    if number == 0 || !version(&label) || !id(&manifest_ref) || !id(&review_ref)
        || manifest_hash == [0; 32] || permissions == [0; 32]
        || reviewed_ms > last_activation_ms || last_activation_ms > now
    {
        return Err(Error::Invalid);
    }
    Ok(ReviewedRevision {
        revision: Revision { number, version: label, manifest_hash },
        manifest_ref, permissions, review_ref, reviewed_ms, last_activation_ms,
    })
}

async fn read_inventory_record(tx:&mut Transaction<'_,Sqlite>,owner:&str,scope:&PreferenceScope,
    installation:&str,now:u64)->Result<InventoryRecord>{
    let(kind,sid)=scope.parts();
    let head = read_head(tx, owner, scope, installation)
        .await?.ok_or(Error::Stale)?;
    let active = head.active.as_ref().ok_or(Error::Stale)?;
    if head.retired || head.activation == 0 { return Err(Error::Stale); }
    // LEFT JOIN retains missing CAS refs so they cannot silently
    // disappear from the restoration. Require the exact scope/hash.
    let rows: Vec<RevisionRow> = sqlx::query_as(
        "SELECT r.revision_no,r.version_label,r.manifest_hash,
         CASE WHEN r.namespace='artifact' AND c.object_id IS NOT NULL AND c.deleted_ms IS NULL AND c.created_ms<=r.reviewed_ms AND b.committed_ms<=c.created_ms AND b.bytes>0 AND b.bytes<=16384 THEN r.manifest_ref ELSE '' END,
         r.permissions_hash,r.review_ref,r.reviewed_ms,max(a.recorded_ms)
         FROM extension_revision r JOIN extension_activation a USING(owner_id,installation_id,revision_no)
         LEFT JOIN cas_ref c ON c.owner_id=r.owner_id AND c.scope_kind=r.scope_kind AND c.scope_id=r.scope_id
           AND c.namespace=r.namespace AND c.object_id=r.manifest_ref AND c.blob_hash=r.manifest_hash
         LEFT JOIN cas_blob b ON b.hash=c.blob_hash
         WHERE r.owner_id=? AND r.installation_id=? AND r.scope_kind=? AND r.scope_id=?
         GROUP BY r.revision_no
         ORDER BY (r.revision_no=?) DESC,max(a.version_no) DESC LIMIT 17")
        .bind(owner).bind(installation).bind(kind).bind(sid).bind(int(active.number)?)
        .fetch_all(&mut **tx).await?;
    let mut rows = rows.into_iter();
    let current = reviewed(rows.next().ok_or(Error::Stale)?, now)?;
    if &current.revision != active { return Err(Error::Stale); }
    let mut history = Vec::new();
    for row in rows {
        let item = reviewed(row, now)?;
        if item.revision.number > head.revision || item.revision.number == active.number {
            return Err(Error::Stale);
        }
        history.push(item);
    }
    history.reverse();
    Ok(InventoryRecord{installation:installation.into(),head,active:current,history})
}
impl Instance {
    /// Stage only a canonical artifact reference after the trusted daemon has
    /// consumed both exact approvals. No activation, account change or retry of
    /// a failed publication. A pre-existing reference is read-only and must
    /// match the exact bytes; a tombstone is never recreated.
    pub async fn stage_remote_manifest(
        &mut self, uid:u32, expected_owner:&str, scope:&PreferenceScope,
        installation:&str, expected_head:Option<&Head>, reference:&str,
        hash:Hash, raw:&[u8], now:u64, allow_create:bool, limits:crate::CasPhysicalLimits,
    )->Result<Vec<u8>>{
        use crate::{CasNamespace,CasObject,VerifiedBlob};
        use sha2::{Digest,Sha256};
        if !id(installation)||!id(reference)||now==0||raw.is_empty()||raw.len()>16384
            ||hash==[0;32]||<[u8;32]>::from(Sha256::digest(raw))!=hash{
            return Err(Error::Invalid);
        }
        if allow_create {
            use std::fmt::Write as _;
            let mut canonical=String::from("mcp-manifest-");
            for byte in hash {
                write!(&mut canonical,"{byte:02x}").map_err(|_|Error::Invalid)?;
            }
            if reference!=canonical{return Err(Error::Denied);}
        }
        let object=CasObject{namespace:CasNamespace::Artifact,id:reference.into()};
        let mut tx=self.pool.begin().await?;
        let principal=owner(&mut tx,uid,expected_owner,scope).await?;
        let before=read_head(&mut tx,&principal,scope,installation).await?;
        if before.as_ref()!=expected_head||before.as_ref().is_some_and(|h|h.retired||h.active.is_none()){
            return Err(Error::Stale);
        }
        let (kind,sid)=scope.parts();
        let prior:Option<(Option<Vec<u8>>,Option<i64>,i64,Option<i64>)>=sqlx::query_as(
            "SELECT c.blob_hash,c.deleted_ms,c.created_ms,b.bytes FROM cas_ref c LEFT JOIN cas_blob b ON b.hash=c.blob_hash
             WHERE c.owner_id=? AND c.scope_kind=? AND c.scope_id=? AND c.namespace='artifact' AND c.object_id=?")
            .bind(&principal).bind(kind).bind(sid).bind(reference).fetch_optional(&mut *tx).await?;
        match prior{
            None if allow_create=>{
                let expected=VerifiedBlob{hash,bytes:raw.len() as u64};
                crate::physical_cas::put_physical_ref_on(&self.directory,&mut tx,&principal,scope,&object,
                    expected,now,false,limits,raw,|_|true,|_|Ok(())).await.map_err(Error::Store)?;
            }
            Some((Some(h),None,at,Some(size))) if h.as_slice()==hash.as_slice()
                &&at>=0&&at<=int(now)?&&size==int(raw.len() as u64)?=>{},
            _=>return Err(Error::Stale),
        }
        tx.commit().await.map_err(|e|Error::Store(if allow_create{
            StoreError::CasMetadataCommitUnknown
        }else{StoreError::Sql(e)}))?;
        let verified=self.read_cas_bytes(uid,scope,&object,hash,16384).await.map_err(Error::Store)?;
        let after=self.remote_installation_head(uid,expected_owner,scope,installation).await?;
        if after!=before||verified.as_slice()!=raw{return Err(Error::Stale);}
        Ok(verified)
    }

    /// Exact connector read for lifecycle preparation, not a scan of all
    /// connectors/local packages in the workspace.
    pub async fn remote_installation_record(&self,uid:u32,expected_owner:&str,scope:&PreferenceScope,
        installation:&str,now:u64)->Result<Option<InventoryRecord>>{
        if !id(installation)||now==0{return Err(Error::Invalid);}
        let mut tx=self.pool.begin().await?;
        let owner=owner(&mut tx,uid,expected_owner,scope).await?;
        let result=match read_head(&mut tx,&owner,scope,installation).await?{
            None=>None,
            Some(head) if head.retired||head.active.is_none()=>return Err(Error::Stale),
            Some(_)=>Some(read_inventory_record(&mut tx,&owner,scope,installation,now).await?),
        };
        tx.commit().await?;
        Ok(result)
    }
    /// Read exact-scope installation heads and their previously activated CAS
    /// revisions in a single transaction. No credential references, tool
    /// exposure or publisher trust are recovered. Requires F01 0021.
    /// The caller must fence installation changes while resolving CAS bytes;
    /// this snapshot is not a grant or an assertion of physical CAS integrity.
    pub async fn remote_installation_inventory(
        &self, uid: u32, expected_owner: &str, scope: &PreferenceScope, now: u64,
    ) -> Result<Vec<InventoryRecord>> {
        if now == 0 { return Err(Error::Invalid); }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, expected_owner, scope).await?;
        let (kind, sid) = scope.parts();
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT installation_id FROM extension_installation WHERE owner_id=? AND scope_kind=? AND scope_id=? AND kind IN ('connector','mcp') AND retired_ms IS NULL ORDER BY installation_id LIMIT 257")
            .bind(&owner).bind(kind).bind(sid).fetch_all(&mut *tx).await?;
        if ids.len() > 256 { return Err(Error::Unsupported); }
        let mut records = Vec::with_capacity(ids.len());
        for installation in ids {
            if !id(&installation) { return Err(Error::Invalid); }
            records.push(read_inventory_record(&mut tx,&owner,scope,&installation,now).await?);
        }
        tx.commit().await?;
        Ok(records)
    }
}

#[cfg(test)]
mod inventory_tests {
    use super::*;
    fn row() -> RevisionRow {
        (1, "v1".into(), vec![1;32], "manifest".into(), vec![2;32], "review".into(), 10, 20)
    }
    #[test]
    fn readback_requires_cas_and_non_future_review() {
        assert!(reviewed(row(), 20).is_ok());
        assert!(reviewed(row(), 19).is_err());
        let mut missing = row();
        missing.3.clear();
        assert!(reviewed(missing, 20).is_err());
        let mut zero = row();
        zero.4 = vec![0;32];
        assert!(reviewed(zero, 20).is_err());
    }
}
