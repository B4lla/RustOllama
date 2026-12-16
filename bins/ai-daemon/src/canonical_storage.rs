//! Explicit offline canonical storage operations. Never initializes a store,
//! activates inference, downloads models or authorizes product backup.
use ai_persistence::{
    CasAuditLimits, CasPhysicalLimits, GgufImportDraft, ImportedGguf, Instance, StoreError,
    VerifiedBlob,
};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
const HELP: &str = "lab-canonical-storage <dir> import-gguf <model> <expected-revision> <weights-ref> <manifest-ref> <sha256> <bytes> <metadata-budget> <max-blob-bytes> <max-committed-bytes> <max-entries> --confirm (exact binary stdin)\nlab-canonical-storage <dir> verify-gguf <model> <revision> <max-weight-bytes>\nlab-canonical-storage <dir> audit-cas <max-entries> <max-verify-bytes>\nlab-canonical-storage <dir> backup-preflight <max-entries> <max-verify-bytes>";
fn arg(raw: &OsString) -> Result<&str, StoreError> {
    raw.to_str().ok_or(StoreError::InvalidScope)
}
fn digest(raw: &OsString) -> Result<[u8; 32], StoreError> {
    let s = arg(raw)?;
    if s.len() != 64
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(StoreError::InvalidScope);
    }
    let mut out = [0; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).map_err(|_| StoreError::InvalidScope)?;
    }
    if out == [0; 32] {
        return Err(StoreError::InvalidScope);
    }
    Ok(out)
}
fn hex(h: [u8; 32]) -> String {
    h.iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("")
}
fn now() -> Result<u64, StoreError> {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| StoreError::Integrity)?
            .as_millis(),
    )
    .map_err(|_| StoreError::IntegerRange)
}
fn model(r: ImportedGguf, kind: &str) -> Value {
    json!({"kind":kind,"model_id":r.manifest.model_id,"revision":r.manifest.revision,
        "weights_sha256":hex(r.manifest.weights_sha256),"weights_bytes":r.manifest.weights_bytes,
        "manifest_sha256":hex(r.manifest_ref.hash),"metadata":r.manifest.metadata,
        "physical_verified":true,"tensor_validation":false,"inference_authorized":false})
}
fn audit_limits(entries: &OsString, bytes: &OsString) -> Result<CasAuditLimits, StoreError> {
    let max_entries = crate::parse_number(entries)?;
    let max_verify_bytes = crate::parse_number(bytes)?;
    if max_entries == 0 || max_verify_bytes == 0 {
        return Err(StoreError::CasLimit);
    }
    Ok(CasAuditLimits {
        max_entries,
        max_verify_bytes,
    })
}
pub(super) async fn run(args: &[OsString]) -> Result<bool, Box<dyn std::error::Error>> {
    if !args.first().is_some_and(|s| s == "lab-canonical-storage") {
        return Ok(false);
    }
    if args.len() == 2 && args[1] == "--help" {
        println!("{HELP}");
        return Ok(true);
    }
    let [_, dir, cmd, rest @ ..] = args else {
        return Err(HELP.into());
    };
    let dir = ai_ipc::linux::checked_directory(Path::new(dir))?;
    let uid = ai_ipc::linux::local_uid()?;
    let command = arg(cmd)?;
    if let ("backup-preflight", [entries, bytes]) = (command, rest) {
        let r =
            Instance::backup_content_preflight(&dir, uid, audit_limits(entries, bytes)?).await?;
        println!(
            "{}",
            json!({"kind":"backup-preflight","candidate_refs":r.candidate_refs,"excluded_refs":r.excluded_refs,
            "unique_blobs":r.unique_blobs,"expected_bytes":r.expected_bytes,"verified_blobs":r.verified_blobs,
            "missing_blobs":r.missing_blobs,"corrupt_blobs":r.corrupt_blobs,"all_candidates_verified":r.all_candidates_verified(),
            "fixture_blocked":r.sqlite.fixture_blocked,"backup_authorized":false})
        );
        return Ok(true);
    }
    let mut db = Instance::open(&dir).await?;
    let result:Result<Value,StoreError>=async{
        match (command,rest){
            ("import-gguf",[id,revision,weights,manifest,sha,bytes,budget,blob,committed,entries,confirm]) if confirm=="--confirm"=>{
                let d=GgufImportDraft{model_id:arg(id)?.into(),expected_revision:crate::parse_number(revision)?,
                    weights_ref:arg(weights)?.into(),manifest_ref:arg(manifest)?.into(),
                    weights:VerifiedBlob{hash:digest(sha)?,bytes:crate::parse_number(bytes)?},
                    metadata_budget:crate::parse_number(budget)?};
                let limits=CasPhysicalLimits{max_blob_bytes:crate::parse_number(blob)?,max_committed_bytes:crate::parse_number(committed)?,max_entries:crate::parse_number(entries)?};
                let r=db.import_gguf_revision(uid,&d,now()?,limits,std::io::stdin().lock(),|_|true).await?;
                Ok(model(r,"import-gguf"))
            }
            ("verify-gguf",[id,revision,bytes])=>{
                Ok(model(db.verify_gguf_revision(uid,arg(id)?,crate::parse_number(revision)?,crate::parse_number(bytes)?).await?,"verify-gguf"))
            }
            ("audit-cas",[entries,bytes])=>{
                let r=db.audit_physical_cas(uid,audit_limits(entries,bytes)?).await?;
                Ok(json!({"kind":"audit-cas","tracked":r.tracked,"verified":r.verified,"missing":r.missing,"corrupt":r.corrupt,
                    "untracked":r.untracked,"untracked_bytes":r.untracked_bytes,"staging_entries":r.staging_entries,
                    "staging_bytes":r.staging_bytes,"physical_bytes":r.physical_bytes,"verified_bytes":r.verified_bytes,
                    "pending_sweeps":r.pending_sweeps,"cleanup_authorized":false}))
            }
            _=>Err(StoreError::InvalidScope),
        }
    }.await;
    db.close().await;
    println!("{}", result?);
    Ok(true)
}
