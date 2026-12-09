//! Copy-only migration from the locked legacy lab. Preserve exact manifest,
//! tag and reference journal bytes as artifacts; model bytes remain separate.
//! No activation, tag replay, lease transfer, removal or implicit cutover.
use super::{SharedCas,Scope,RefKey,Namespace,Payload,Limits,Store,Error,Result,Receipt,digest,existing,require_id,MAX_ROWS};
use serde::Serialize;
use std::{fs::{self,File},path::PathBuf};

#[derive(Debug,Clone,PartialEq,Eq,Serialize)]
pub struct MigrationItem{pub key:RefKey,pub payload:Payload,pub source_name:String}
#[derive(Debug,Clone,PartialEq,Eq,Serialize)]
pub struct MigrationPlan{
    pub legacy_head:crate::catalog::ReferenceHead,
    pub items:Vec<MigrationItem>,pub plan_sha256:String,
    pub omitted_orphan_blobs:u64,pub omitted_staging_bytes:u64,
    pub source_retained:bool,pub cutover_authorized:bool,
}
#[derive(Debug,Clone,PartialEq,Eq,Serialize)]
pub struct MigrationReport{pub plan_sha256:String,pub plan_artifact:RefKey,pub copied:usize,pub already_registered:usize,pub source_retained:bool,pub cutover_authorized:bool}
fn record_item(key:RefKey,name:String,path:&std::path::Path)->Result<MigrationItem>{
    let data=crate::read_record(path)?;
    Ok(MigrationItem{key,payload:Payload{sha256:digest(&data),bytes:data.len() as u64},source_name:name})
}
fn files(source:&Store,dir:&str)->Result<Vec<String>>{
    let mut names=Vec::new();
    for e in fs::read_dir(source.root.join(dir))?{
        if names.len()>=crate::catalog::MAX_INVENTORY{return Err(Error::Limit);}
        let e=e?;existing(&e.path())?;
        names.push(e.file_name().into_string().map_err(|_|Error::Integrity)?);
    }names.sort_unstable();Ok(names)
}
impl Store{
    /// Semantic preview bound to the reviewed byte-copy plan. The caller may
    /// inspect current tags, rollback lineage, pins and holds; no authority
    /// or lease transfer. No target state is modified.
    pub fn semantic_migration_preview(&self,plan:&MigrationPlan)->Result<crate::catalog::ReferenceSnapshot>{
        if &self.shared_migration_plan()?!=plan{return Err(Error::Stale);}
        let snapshot=self.reference_snapshot()?;
        if snapshot.head!=plan.legacy_head{return Err(Error::Stale);}
        for manifest in &snapshot.retained{
            if !plan.items.iter().any(|i|i.key.namespace==Namespace::Model&&i.key.id==*manifest){return Err(Error::Integrity);}
        }
        Ok(snapshot)
    }
    pub fn shared_migration_plan(&self)->Result<MigrationPlan>{
        let inv=self.inventory()?;
        if !inv.missing_or_mismatched_manifests.is_empty(){return Err(Error::Integrity);}
        let mut items=Vec::new();
        for id in self.list(crate::catalog::MAX_INVENTORY)?{
            let m=self.inspect(&id)?;
            items.push(MigrationItem{key:RefKey{namespace:Namespace::Model,id:id.clone()},
                payload:Payload{sha256:m.blob_sha256.clone(),bytes:m.bytes},source_name:format!("blobs/{}",m.blob_sha256)});
            let p=self.root.join("manifests").join(&id);
            items.push(record_item(RefKey{namespace:Namespace::Artifact,id:format!("manifest-{id}")},format!("manifests/{id}"),&p)?);
        }
        for dir in ["tags","references"]{
            for name in files(self,dir)?{
                // Inventory already validates names and journal semantics.
                let path=self.root.join(dir).join(&name);
                let key=RefKey{namespace:Namespace::Artifact,id:format!("legacy-{}",digest(format!("{dir}/{name}").as_bytes()))};
                items.push(record_item(key,format!("{dir}/{name}"),&path)?);
            }
        }
        if items.len()>=MAX_ROWS as usize{return Err(Error::Limit);}
        let head=inv.head;
        let omitted=inv.blobs.iter().filter(|b|b.manifest_count==0).count() as u64;
        let hash=digest(&serde_json::to_vec(&("rust-ai-cas-migrate-v1",&head,&items,omitted,inv.staging_bytes))?);
        Ok(MigrationPlan{legacy_head:head,items,plan_sha256:hash,omitted_orphan_blobs:omitted,
            omitted_staging_bytes:inv.staging_bytes,source_retained:true,cutover_authorized:false})
    }
    /// One item at a time; each reference committed atomically. An interrupted
    /// copy is resumed with the same plan, verified by exact payload and key.
    /// Scope is selected explicitly by trusted host (legacy has no owner).
    pub async fn migrate_shared(&self,dst:&mut SharedCas,scope:&Scope,plan:&MigrationPlan,created_ms:u64,limits:Limits,
        confirmed:bool,mut progress:impl FnMut(usize,u64)->bool)->Result<MigrationReport>{
        if !confirmed{return Err(Error::State);}
        scope.key()?;
        if self.root.starts_with(&dst.root)||dst.root.starts_with(&self.root){return Err(Error::UnsafePath);}
        let fresh=self.shared_migration_plan()?;
        if &fresh!=plan{return Err(Error::Stale);}
        // Archive the exact reviewed mapping after the data items. If the
        // last write fails, retry with the same plan and timestamp. The
        // mapping preserves source names (including old tag names).
        let plan_bytes=serde_json::to_vec(&fresh)?;
        let plan_key=RefKey{namespace:Namespace::Artifact,id:format!("migration-{}",fresh.plan_sha256)};
        let plan_payload=Payload{sha256:digest(&plan_bytes),bytes:plan_bytes.len() as u64};
        if plan_payload.bytes>limits.max_blob_bytes{return Err(Error::Quota);}
        let mut copied=0;let mut already=0;
        for (index,item) in fresh.items.iter().enumerate(){
            // Only paths rebuilt from the fresh validated inventory, never
            // from the supplied plan alone. No arbitrary path in public API.
            let (dir,name)=item.source_name.split_once('/').ok_or(Error::Integrity)?;
            let path:PathBuf=match dir{
                "blobs"|"manifests"=>{require_id(name)?;self.root.join(dir).join(name)},
                "tags"|"references"=>self.root.join(dir).join(name),
                _=>return Err(Error::Integrity),
            };
            if existing(&path)?.len()!=item.payload.bytes{return Err(Error::Integrity);}
            let Receipt{already_registered,..}=dst.put(scope,&item.key,&item.payload,created_ms,limits,File::open(path)?,|n|progress(index,n)).await?;
            if already_registered{already+=1;}else{copied+=1;}
        }
        dst.put(scope,&plan_key,&plan_payload,created_ms,limits,plan_bytes.as_slice(),|n|progress(fresh.items.len(),n)).await?;
        Ok(MigrationReport{plan_sha256:plan.plan_sha256.clone(),plan_artifact:plan_key,copied,already_registered:already,source_retained:true,cutover_authorized:false})
    }
}
