//! Integration of F04 workspace checkpoints with F03 SharedCas.
//! Requires the SharedCas API from PR #5 (shared-cas-lab).
//! Trusted local use; supplied scope is not authentication.
use ai_model_store::{Error as CasError, shared::{SharedCas, Scope, RefKey,
    Namespace, Payload, Limits, Snapshot}};
use ai_workspace::{
    CheckpointAudit, CheckpointManifest, CheckpointMetadataDelta, CheckpointStore,
    Error, MetadataCheckpointReview, ProjectSession, RestoreReceipt, RestoreReview,
    Result, Structure, StructureEntry, Workspace, audit_checkpoint, audit_restored_checkpoint,
    compare_checkpoint_manifests, digest, inspect_checkpoint, restore_checkpoint, review_restore,
};
use serde::{Deserialize, Serialize};
use std::{collections::{BTreeMap, BTreeSet}, io::Read, path::Path};
use tokio::runtime::{Builder, Handle, Runtime};

pub const MAX_OBJECTS: usize = 255; // manifest + objects <= F03's 256 members
const MANIFEST_LIMIT: usize = 8 * ai_workspace::MAX_FILE;

fn map(e:CasError)->Error {
    match e {
        CasError::Io(e)=>Error::Io(e),
        CasError::Json(e)=>Error::Json(e),
        CasError::Limit|CasError::Quota=>Error::Limit,
        CasError::Busy=>Error::Busy,
        CasError::UnsafePath=>Error::UnsafePath,
        CasError::Integrity|CasError::Missing=>Error::InvalidCheckpoint,
        _=>Error::Conflict,
    }
}
fn hash_ok(h:&str)->bool {
    h.len()==64 && h.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))
}
fn id_ok(s:&str,max:usize)->bool {
    !s.is_empty() && s.len()<=max && s.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'))
}
fn scope_ok(scope:&Scope)->bool {
    id_ok(&scope.owner,128) && id_ok(&scope.workspace,128) &&
        scope.project.as_ref().is_some_and(|p|id_ok(p,128)) && scope.conversation.is_none()
}
fn key(tag:&str,kind:&str,h:&str)->RefKey {
    RefKey{namespace:Namespace::Revision,id:format!("wcp-{tag}-{kind}-{h}")}
}
fn label(tag:&str,manifest:&str)->String { format!("wcp-{tag}-{manifest}") }
fn runtime()->Result<Runtime> {
    // The F04 store interface is synchronous. Never nest block_on in an
    // async executor. The product bridge must call this on a blocking worker.
    if Handle::try_current().is_ok(){return Err(Error::Unsupported);}
    Ok(Builder::new_current_thread().enable_all().build()?)
}

#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckpointHandle {
    pub tag:String,
    pub manifest_sha256:String,
    pub cas_snapshot_id:String,
}
impl CheckpointHandle {
    fn validate(&self)->Result<()> {
        if !id_ok(&self.tag,40) || !hash_ok(&self.manifest_sha256) ||
            !hash_ok(&self.cas_snapshot_id) { return Err(Error::InvalidCheckpoint); }
        Ok(())
    }
}

struct Capture {
    tag:String,
    at:u64,
    limits:Limits,
    objects:BTreeMap<String,Payload>,
    handle:Option<CheckpointHandle>,
}
struct Restore {
    handle:CheckpointHandle,
    manifest:Payload,
    objects:BTreeMap<String,Payload>,
    manifest_read:bool,
}
enum Mode{Capture(Capture),Restore(Restore)}

struct Adapter {
    // Store must drop before runtime.
    cas:SharedCas,
    rt:Runtime,
    scope:Scope,
    mode:Mode,
}

impl Adapter {
    fn capture(root:&Path,scope:Scope,tag:&str,at:u64,limits:Limits)->Result<Self> {
        if !scope_ok(&scope)||!id_ok(tag,40){return Err(Error::Conflict);}
        let rt=runtime()?;
        let cas=rt.block_on(SharedCas::open(root)).map_err(map)?;
        Ok(Self{cas,rt,scope,mode:Mode::Capture(Capture{
            tag:tag.into(),at,limits,objects:BTreeMap::new(),handle:None,
        })})
    }

    fn restore(root:&Path,scope:Scope,handle:&CheckpointHandle)->Result<Self> {
        if !scope_ok(&scope){return Err(Error::Conflict);}
        handle.validate()?;
        let rt=runtime()?;
        let mut cas=rt.block_on(SharedCas::open(root)).map_err(map)?;
        let snapshot=rt.block_on(cas.snapshot(&scope,&handle.cas_snapshot_id)).map_err(map)?;
        let (manifest,objects)=snapshot_members(&snapshot,handle)?;
        Ok(Self{cas,rt,scope,mode:Mode::Restore(Restore{
            handle:handle.clone(),manifest,objects,manifest_read:false,
        })})
    }

    fn finish(self)->Result<()> {
        self.rt.block_on(self.cas.close()).map_err(map)
    }
}

fn snapshot_members(snapshot:&Snapshot,handle:&CheckpointHandle)
    ->Result<(Payload,BTreeMap<String,Payload>)> {
    if snapshot.released_ms.is_some() || snapshot.plan.snapshot_id!=handle.cas_snapshot_id
        || snapshot.plan.label!=label(&handle.tag,&handle.manifest_sha256)
        || snapshot.plan.items.len()>MAX_OBJECTS+1 {
        return Err(Error::InvalidCheckpoint);
    }
    let mut manifest=None;
    let mut objects=BTreeMap::new();
    for item in &snapshot.plan.items {
        let p=&item.payload;
        if !hash_ok(&p.sha256){return Err(Error::InvalidCheckpoint);}
        if item.key==key(&handle.tag,"m",&handle.manifest_sha256) {
            if p.sha256!=handle.manifest_sha256 || p.bytes>MANIFEST_LIMIT as u64
                || manifest.replace(p.clone()).is_some(){return Err(Error::InvalidCheckpoint);}
        } else if item.key==key(&handle.tag,"o",&p.sha256) && p.bytes<=ai_workspace::MAX_FILE as u64 {
            if objects.insert(p.sha256.clone(),p.clone()).is_some(){return Err(Error::InvalidCheckpoint);}
        } else { return Err(Error::InvalidCheckpoint); }
    }
    Ok((manifest.ok_or(Error::InvalidCheckpoint)?,objects))
}

fn put(
    cas: &mut SharedCas,
    rt: &Runtime,
    scope: &Scope,
    key: &RefKey,
    bytes: &[u8],
    payload: &Payload,
    capture: &Capture,
) -> Result<()> {
    // CAS retries require the original created_ms, so a tag must be unique
    // to the attempt or retried with exactly the same timestamp and inputs.
    let receipt = rt
        .block_on(cas.put(scope, key, payload, capture.at, capture.limits, bytes, |_| true))
        .map_err(map)?;
    if receipt.reference.key != *key
        || receipt.reference.payload != *payload
        || receipt.reference.created_ms != capture.at
        || receipt.reference.retired_ms.is_some()
    {
        return Err(Error::InvalidCheckpoint);
    }
    Ok(())
}

fn read(cas:&mut SharedCas,rt:&Runtime,scope:&Scope,key:&RefKey,payload:&Payload,max:usize)->Result<Vec<u8>> {
    if payload.bytes>max as u64{return Err(Error::Limit);}
    let reference=rt.block_on(cas.reference(scope,key)).map_err(map)?;
    if reference.key!=*key||reference.payload!=*payload||reference.retired_ms.is_some(){
        return Err(Error::InvalidCheckpoint);
    }
    let verified=rt.block_on(cas.read_verified(scope,key)).map_err(map)?;
    let mut bytes=Vec::new();
    verified.take(payload.bytes+1).read_to_end(&mut bytes)?;
    if bytes.len() as u64!=payload.bytes||digest(&bytes)!=payload.sha256 {
        return Err(Error::InvalidCheckpoint);
    }
    Ok(bytes)
}

impl CheckpointStore for Adapter {
    fn put_object(&mut self,sha:&str,bytes:&[u8])->Result<()> {
        let Mode::Capture(c)=&mut self.mode else{return Err(Error::Conflict);};
        if c.handle.is_some()||!hash_ok(sha)||digest(bytes)!=sha||bytes.len()>ai_workspace::MAX_FILE {
            return Err(Error::InvalidCheckpoint);
        }
        let p=Payload{sha256:sha.into(),bytes:bytes.len() as u64};
        if let Some(old)=c.objects.get(sha) {
            return if old==&p{Ok(())}else{Err(Error::InvalidCheckpoint)};
        }
        if c.objects.len()>=MAX_OBJECTS{return Err(Error::Limit);}
        let object_key = key(&c.tag, "o", sha);
        put(&mut self.cas, &self.rt, &self.scope, &object_key, bytes, &p, c)?;
        c.objects.insert(sha.into(),p);
        Ok(())
    }

    fn publish_manifest(&mut self,sha:&str,bytes:&[u8],objects:&[String])->Result<()> {
        let Mode::Capture(c)=&mut self.mode else{return Err(Error::Conflict);};
        if c.handle.is_some()||!hash_ok(sha)||digest(bytes)!=sha||bytes.len()>MANIFEST_LIMIT ||
            objects.iter().ne(c.objects.keys()) { return Err(Error::InvalidCheckpoint); }
        let manifest:CheckpointManifest=serde_json::from_slice(bytes)?;
        if manifest.id()?!=sha||manifest.objects!=objects{return Err(Error::InvalidCheckpoint);}
        let mkey=key(&c.tag,"m",sha);
        let payload=Payload{sha256:sha.into(),bytes:bytes.len() as u64};
        put(&mut self.cas, &self.rt, &self.scope, &mkey, bytes, &payload, c)?;
        let mut keys:Vec<_>=objects.iter().map(|h|key(&c.tag,"o",h)).collect();
        keys.push(mkey);
        let plan=self.rt.block_on(self.cas.preview_snapshot(&self.scope,&label(&c.tag,sha),&keys,c.at,|_,_|true)).map_err(map)?;
        let snapshot=self.rt.block_on(self.cas.create_snapshot(&self.scope,&plan,true,|_,_|true)).map_err(map)?;
        let handle=CheckpointHandle{tag:c.tag.clone(),manifest_sha256:sha.into(),cas_snapshot_id:snapshot.plan.snapshot_id.clone()};
        let (m,o)=snapshot_members(&snapshot,&handle)?;
        if m!=payload||o!=c.objects{return Err(Error::InvalidCheckpoint);}
        c.handle=Some(handle);
        Ok(())
    }

    fn get_object(&mut self,sha:&str,max:usize)->Result<Vec<u8>> {
        let Mode::Restore(r)=&self.mode else{return Err(Error::Conflict);};
        if !r.manifest_read{return Err(Error::Conflict);}
        let p=r.objects.get(sha).ok_or(Error::InvalidCheckpoint)?;
        read(&mut self.cas,&self.rt,&self.scope,&key(&r.handle.tag,"o",sha),p,max)
    }

    fn get_manifest(&mut self,sha:&str,max:usize)->Result<Vec<u8>> {
        let Mode::Restore(r)=&mut self.mode else{return Err(Error::Conflict);};
        if r.handle.manifest_sha256!=sha{return Err(Error::InvalidCheckpoint);}
        let bytes=read(&mut self.cas,&self.rt,&self.scope,&key(&r.handle.tag,"m",sha),&r.manifest,max.min(MANIFEST_LIMIT))?;
        let manifest:CheckpointManifest=serde_json::from_slice(&bytes)?;
        if manifest.id()?!=sha||manifest.objects.iter().ne(r.objects.keys()) {
            return Err(Error::InvalidCheckpoint);
        }
        r.manifest_read=true;
        Ok(bytes)
    }
}

/// Check the F03 membership ceiling before writing any live reference.
/// Capture still rechecks the entire source revision inside F04.
fn preflight(state:&Structure,expected:&str,confirmed:bool)->Result<()> {
    if !confirmed||state.structure_sha256!=expected{return Err(Error::Conflict);}
    let hashes:BTreeSet<_>=state.entries.values().filter_map(|e|match e{
        StructureEntry::File{sha256,..}=>Some(sha256),_=>None,
    }).collect();
    if hashes.len()>MAX_OBJECTS{return Err(Error::Limit);}
    Ok(())
}

#[derive(Debug,Clone)]
pub struct CaptureOptions {
    pub scope:Scope,
    pub tag:String,
    pub created_ms:u64,
    pub limits:Limits,
}

fn capture_with(root:&Path,options:CaptureOptions,source:impl FnOnce(&mut Adapter)->Result<CheckpointManifest>)
    ->Result<CheckpointHandle> {
    let mut a=Adapter::capture(root,options.scope,&options.tag,options.created_ms,options.limits)?;
    let result = (|| {
        let manifest = source(&mut a)?;
        let Mode::Capture(c) = &a.mode else { return Err(Error::Conflict); };
        let handle = c.handle.clone().ok_or(Error::InvalidCheckpoint)?;
        if manifest.id()? != handle.manifest_sha256 {
            return Err(Error::InvalidCheckpoint);
        }
        Ok(handle)
    })();
    // Always attempt an orderly close, even after a failed capture.
    // Never auto-retire live attempt refs or replay an uncertain effect.
    let closed = a.finish();
    let result = result?;
    closed?;
    Ok(result)
}

/// Caller supplies a trusted local CAS root and an already-authorized
/// project scope. No automatic retirement on failure: live attempt refs
/// may remain for explicit reconciliation by F03, never guess ownership.
pub fn capture_workspace(workspace:&Workspace,root:&Path,options:CaptureOptions,
    expected:&str,confirmed:bool)->Result<CheckpointHandle> {
    preflight(&workspace.structure()?,expected,confirmed)?;
    capture_with(root,options,|a|workspace.create_checkpoint(expected,true,a))
}

pub fn capture_session(project:&ProjectSession,root:&Path,options:CaptureOptions,
    expected:&str,confirmed:bool)->Result<CheckpointHandle> {
    preflight(&project.structure()?,expected,confirmed)?;
    capture_with(root,options,|a|project.create_checkpoint(expected,true,a))
}

/// Capture V2, V3 or V4 through the same CAS namespace and snapshot mechanism.
/// Check the exact metadata review before opening CAS, then check it again
/// during capture. No new schema, object format or retention authority.
pub fn capture_workspace_metadata(
    workspace: &Workspace,
    root: &Path,
    options: CaptureOptions,
    review: &MetadataCheckpointReview,
    confirmed: bool,
) -> Result<CheckpointHandle> {
    preflight(&workspace.structure()?, &review.structure_sha256, confirmed)?;
    let fresh = if review.unix_modes.is_some() {
        workspace.review_unix_metadata_checkpoint()?
    } else if review.directory_modified.is_some() {
        workspace.review_tree_metadata_checkpoint()?
    } else {
        workspace.review_metadata_checkpoint()?
    };
    if fresh != *review {
        return Err(Error::Conflict);
    }
    capture_with(root, options, |a| workspace.create_metadata_checkpoint(review, true, a))
}

pub fn capture_session_metadata(
    project: &ProjectSession,
    root: &Path,
    options: CaptureOptions,
    review: &MetadataCheckpointReview,
    confirmed: bool,
) -> Result<CheckpointHandle> {
    preflight(&project.structure()?, &review.structure_sha256, confirmed)?;
    let fresh = if review.unix_modes.is_some() {
        project.review_unix_metadata_checkpoint()?
    } else if review.directory_modified.is_some() {
        project.review_tree_metadata_checkpoint()?
    } else {
        project.review_metadata_checkpoint()?
    };
    if fresh != *review {
        return Err(Error::Conflict);
    }
    capture_with(root, options, |a| project.create_metadata_checkpoint(review, true, a))
}

/// Scope is supplied by the already-authorized host. Read one exact active
/// snapshot at a time; even errors attempt an orderly CAS close.
/// A close failure after an effect is uncertain, not a rollback signal.
fn with_reader<T>(
    root: &Path,
    scope: Scope,
    handle: &CheckpointHandle,
    operation: impl FnOnce(&mut Adapter) -> Result<T>,
) -> Result<T> {
    let mut a = Adapter::restore(root, scope, handle)?;
    let result = operation(&mut a);
    let closed = a.finish();
    let result = result?;
    closed?;
    Ok(result)
}

/// Metadata only; snapshot identity/membership and manifest bytes verified.
pub fn inspect(root: &Path, scope: Scope, handle: &CheckpointHandle) -> Result<CheckpointManifest> {
    with_reader(root, scope, handle, |a| inspect_checkpoint(a, &handle.manifest_sha256))
}

/// Verify all unique CAS payloads against the exact manifest.
pub fn audit(root: &Path, scope: Scope, handle: &CheckpointHandle) -> Result<CheckpointAudit> {
    with_reader(root, scope, handle, |a| audit_checkpoint(a, &handle.manifest_sha256))
}

/// Audit a caller-authorized isolated restored tree, including V2/V3 times and V4 Unix modes.
/// Reads manifest, not object payloads; never modifies the target.
pub fn audit_materialized(
    root: &Path, scope: Scope, handle: &CheckpointHandle, destination: &Path,
) -> Result<CheckpointAudit> {
    with_reader(root, scope, handle, |a| audit_restored_checkpoint(a, &handle.manifest_sha256, destination))
}

/// Load immutable manifests sequentially because SharedCas owns an exclusive
/// local lock. Both reads enforce the same supplied scope. No claim of an
/// atomic multi-snapshot observation or live availability after the reads.
pub fn compare(
    root: &Path, scope: Scope, before: &CheckpointHandle, after: &CheckpointHandle,
) -> Result<CheckpointMetadataDelta> {
    let first = inspect(root, scope.clone(), before)?;
    let second = inspect(root, scope, after)?;
    compare_checkpoint_manifests(&first, &second)
}

pub fn workspace_changes_since(
    workspace: &Workspace, root: &Path, scope: Scope, handle: &CheckpointHandle,
) -> Result<CheckpointMetadataDelta> {
    with_reader(root, scope, handle, |a| workspace.metadata_changes_since_checkpoint(a, &handle.manifest_sha256))
}

pub fn session_changes_since(
    project: &ProjectSession, root: &Path, scope: Scope, handle: &CheckpointHandle,
) -> Result<CheckpointMetadataDelta> {
    with_reader(root, scope, handle, |a| project.metadata_changes_since_checkpoint(a, &handle.manifest_sha256))
}

pub fn review(root:&Path,scope:Scope,handle:&CheckpointHandle,destination:&Path)->Result<RestoreReview> {
    with_reader(root, scope, handle, |a| review_restore(a, &handle.manifest_sha256, destination))
}

pub fn restore(root:&Path,scope:Scope,handle:&CheckpointHandle,review:&RestoreReview,
    confirmed:bool)->Result<RestoreReceipt> {
    if !confirmed||review.checkpoint!=handle.manifest_sha256{return Err(Error::Conflict);}
    with_reader(root, scope, handle, |a| restore_checkpoint(a, review, true))
}
