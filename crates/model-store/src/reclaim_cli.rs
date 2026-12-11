//! Local read-only reclamation view. No proof of runtime/reference coverage.
//! An operator cannot supply a complete=true flag, epoch or lease evidence.
use ai_model_store::{Store,storage::References,versioned_tags::Identity};
use serde_json::{Value,json};
use std::{error::Error,path::Path,collections::BTreeSet};
use super::browse::{hash,hex};
type Result<T>=std::result::Result<T,Box<dyn Error>>;
pub const HELP:&str="\
model-store-probe reclaim-preview ROOT OWNER_HASH LIBRARY_HASH MAX_ITEMS [manifest:SHA256|orphan:SHA256]...\n\
Read-only local blockers and logical bytes; references incomplete, never eligible for deletion. No GC marks or file removal.";
pub fn run(args:&[String])->Result<Option<Value>>{
    if args.first().map(String::as_str)!=Some("reclaim-preview"){return Ok(None);}
    if !(6..=133).contains(&args.len()){return Err(HELP.into());}
    let identity=Identity{owner:hash(&args[2])?,library:hash(&args[3])?};
    let max=args[4].parse::<usize>()?;
    if identity.owner==[0;32]||identity.library==[0;32]||!(1..=32768).contains(&max){return Err("invalid inventory limits".into());}
    let(mut manifests,mut orphans,mut seen)=(Vec::new(),Vec::new(),BTreeSet::new());
    for a in &args[5..]{
        let(kind,id)=a.split_once(':').ok_or("invalid selection")?;
        hash(id)?;
        if !seen.insert((kind,id)){return Err("duplicate selection".into());}
        match kind{"manifest"=>manifests.push(id.to_owned()),"orphan"=>orphans.push(id.to_owned()),_=>return Err("invalid selection kind".into())}
    }
    let store=Store::open(Path::new(&args[1]))?;
    // Verify the exact named library, including historical aliases. An
    // asserted identity is not authentication or a cross-process barrier.
    store.named_models(identity,max,true,||false)?;
    let inventory=store.storage_inventory(max,||false)?;
    let refs=References{owner:identity.owner,revision:1,complete:false,manifest_pins:Vec::new(),blob_pins:Vec::new()};
    let p=inventory.preview_reclaim(&refs,identity.owner,&manifests,&orphans)?;
    let u=inventory.usage();
    Ok(Some(json!({"scope":"private_cas_lab","inventory":hex(inventory.fingerprint()),"reference_coverage":"incomplete",
        "logical_usage":{"committed":u.committed,"manifest_bytes":u.manifest_bytes,"tag_bytes":u.tag_bytes,
            "staging_bytes":u.staging_bytes,"download_bytes":u.download_bytes,"download_reserved":u.download_reserved,"available":u.available},
        "manifests":p.manifests.iter().map(|m|json!({"id":m.id,"blockers":m.blockers.iter().map(|b|format!("{b:?}")).collect::<Vec<_>>()})).collect::<Vec<_>>(),
        "blobs":p.blobs.iter().map(|b|json!({"id":b.id,"bytes":b.bytes,"blockers":b.blockers.iter().map(|b|format!("{b:?}")).collect::<Vec<_>>()})).collect::<Vec<_>>(),
        "eligible_bytes":p.possible_blob_bytes,"deletion_authorized":false,"physical_bytes_freed":0,"gc_marks_changed":false})))
}
