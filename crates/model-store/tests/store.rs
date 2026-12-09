use ai_model_store::{Error, Limits, Store};
use std::{fs, path::Path};

// Synthetic metadata + dummy byte. Never a real model or runtime evidence.
fn fixture(name: &str) -> Vec<u8> {
    fn text(out: &mut Vec<u8>, value: &str) {
        out.extend_from_slice(&(value.len() as u64).to_le_bytes());
        out.extend_from_slice(value.as_bytes());
    }
    let mut out = b"GGUF".to_vec();
    out.extend_from_slice(&3_u32.to_le_bytes());
    out.extend_from_slice(&1_u64.to_le_bytes());
    out.extend_from_slice(&5_u64.to_le_bytes());
    // context appears before architecture to exercise order independence.
    text(&mut out, "llama.context_length");
    out.extend_from_slice(&4_u32.to_le_bytes());
    out.extend_from_slice(&8192_u32.to_le_bytes());
    for (key, value) in [("general.name", name), ("general.architecture", "llama"), ("general.license", "test-license")] {
        text(&mut out, key);
        out.extend_from_slice(&8_u32.to_le_bytes());
        text(&mut out, value);
    }
    text(&mut out, "tokenizer.ggml.tokens");
    out.extend_from_slice(&9_u32.to_le_bytes());
    out.extend_from_slice(&8_u32.to_le_bytes());
    out.extend_from_slice(&2_u64.to_le_bytes());
    text(&mut out, "a");
    text(&mut out, "b");
    out.push(0);
    out
}
fn limits() -> Limits { Limits { max_import_bytes: 4096, max_committed_blob_bytes: 8192, metadata_bytes: 4096 } }
fn setup() -> Result<tempfile::TempDir, Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)] {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}
fn model(dir: &Path) -> std::io::Result<std::path::PathBuf> {
    let p = dir.join("source.gguf");
    fs::write(&p, fixture("fixture"))?;
    Ok(p)
}
type Test = Result<(), Box<dyn std::error::Error>>;
#[test]
fn import_deduplicates_and_preserves_input() -> Test {
    let dir = setup()?;
    let file = model(dir.path())?;
    let before = fs::read(&file)?;
    let store = Store::open(dir.path())?;
    let a = store.import(&file, None, None, limits(), |_| true)?;
    let b = store.import(&file, None, None, limits(), |_| true)?;
    assert!(!a.reused_blob && b.reused_blob);
    assert_eq!(a.manifest_sha256, b.manifest_sha256);
    assert_eq!(store.committed_bytes()?, before.len() as u64);
    assert_eq!(store.verify(&a.manifest_sha256)?, a.manifest);
    assert_eq!(a.manifest.metadata.context_length, Some(8192));
    assert_eq!(a.manifest.metadata.name.as_deref(), Some("fixture"));
    assert_eq!(fs::read(file)?, before);
    Ok(())
}
#[test]
fn different_sources_keep_immutable_manifests() -> Test {
    let dir = setup()?;
    let file = model(dir.path())?;
    let s = Store::open(dir.path())?;
    let a = s.import(&file, Some("a"), None, limits(), |_| true)?;
    let b = s.import(&file, Some("b"), Some(&a.manifest.blob_sha256), limits(), |_| true)?;
    assert_ne!(a.manifest_sha256, b.manifest_sha256);
    assert!(b.reused_blob && b.manifest.matched_expected_checksum);
    assert_eq!(s.list(2)?.len(), 2);
    assert!(matches!(s.list(1), Err(Error::Limit)));
    Ok(())
}
#[test]
fn bad_checksum_never_publishes() -> Test {
    let d = setup()?; let f = model(d.path())?; let s = Store::open(d.path())?;
    assert!(matches!(s.import(&f, None, Some(&"0".repeat(64)), limits(), |_| true), Err(Error::Integrity)));
    assert_eq!(s.committed_bytes()?, 0); assert!(s.list(1)?.is_empty());
    assert_eq!(fs::read_dir(d.path().join("staging"))?.count(), 0);
    Ok(())
}
#[test]
fn cancelled_copy_cleans_staging() -> Test {
    let d = setup()?; let f = model(d.path())?; let s = Store::open(d.path())?;
    assert!(matches!(s.import(&f, None, None, limits(), |n| n == 0), Err(Error::Cancelled)));
    assert_eq!(fs::read_dir(d.path().join("staging"))?.count(), 0);
    assert_eq!(s.committed_bytes()?, 0); Ok(())
}
#[test]
fn quota_and_import_limits() -> Test {
    let d = setup()?; let f = model(d.path())?; let s = Store::open(d.path())?;
    let size = fs::metadata(&f)?.len();
    let mut l = limits(); l.max_import_bytes = size - 1;
    assert!(matches!(s.import(&f,None,None,l, |_| true), Err(Error::Limit)));
    l.max_import_bytes = size; l.max_committed_blob_bytes = size - 1;
    assert!(matches!(s.import(&f,None,None,l, |_| true), Err(Error::Quota)));
    l.max_committed_blob_bytes = size;
    s.import(&f,None,None,l, |_| true)?;
    assert!(s.import(&f,None,None,l, |_| true)?.reused_blob);
    fs::write(&f, fixture("changed"))?;
    l.max_import_bytes = 4096;
    assert!(matches!(s.import(&f,None,None,l, |_| true), Err(Error::Quota)));
    Ok(())
}
#[test]
fn rejects_corrupt_duplicate_blob() -> Test {
    let d = setup()?; let f = model(d.path())?; let s = Store::open(d.path())?;
    let a = s.import(&f,None,None,limits(), |_| true)?;
    let mut bytes = fs::read(&f)?; bytes[0] = b'X';
    fs::write(d.path().join("blobs").join(&a.manifest.blob_sha256), bytes)?;
    assert!(matches!(s.verify(&a.manifest_sha256), Err(Error::Integrity)));
    assert!(matches!(s.import(&f,None,None,limits(), |_| true), Err(Error::Integrity)));
    Ok(())
}
#[test]
fn manifest_hash_and_tags_are_checked() -> Test {
    let d = setup()?; let f = model(d.path())?; let s = Store::open(d.path())?;
    let a = s.import(&f,None,None,limits(), |_| true)?;
    s.tag("test-model", &a.manifest_sha256)?;
    assert_eq!(s.resolve_tag("test-model")?, a.manifest_sha256);
    assert!(matches!(s.tag("test-model", &a.manifest_sha256), Err(Error::Exists)));
    assert!(matches!(s.tag("../escape", &a.manifest_sha256), Err(Error::InvalidTag)));
    assert!(matches!(s.inspect("../escape"), Err(Error::InvalidId)));
    fs::write(d.path().join("manifests").join(&a.manifest_sha256), b"{}")?;
    assert!(matches!(s.inspect(&a.manifest_sha256), Err(Error::Integrity)));
    assert!(s.resolve_tag("test-model").is_err());
    Ok(())
}
#[test]
fn malformed_and_over_budget_metadata_rejected() -> Test {
    let d = setup()?; let f = model(d.path())?; let s = Store::open(d.path())?;
    let mut l = limits(); l.metadata_bytes = 25;
    assert!(s.import(&f,None,None,l, |_| true).is_err());
    fs::write(&f, b"GGUF")?;
    assert!(s.import(&f,None,None,limits(), |_| true).is_err());
    assert!(s.list(1)?.is_empty()); Ok(())
}
#[test]
fn exclusive_store_lock_and_reopen() -> Test {
    let d = setup()?;
    let s = Store::open(d.path())?;
    assert!(matches!(Store::open(d.path()), Err(Error::Busy)));
    drop(s); Store::open(d.path())?; Ok(())
}
#[cfg(unix)]
#[test]
fn rejects_symlink_source_and_blob_directory() -> Test {
    use std::os::unix::fs::symlink;
    let d = setup()?; let f = model(d.path())?;
    let link = d.path().join("link.gguf"); symlink(&f, &link)?;
    let s = Store::open(d.path())?;
    assert!(matches!(s.import(&link,None,None,limits(), |_| true), Err(Error::UnsafePath)));
    drop(s); fs::remove_dir(d.path().join("blobs"))?;
    symlink(d.path(), d.path().join("blobs"))?;
    assert!(matches!(Store::open(d.path()), Err(Error::UnsafePath))); Ok(())
}

#[test]
fn versioned_tags_legacy_and_rollback_survive_reopen() -> Test {
    use ai_model_store::catalog::Change;
    let d=setup()?;let file=model(d.path())?;
    let s=Store::open(d.path())?;
    let a=s.import(&file,None,None,limits(), |_|true)?;
    fs::write(&file,fixture("second"))?;
    let b=s.import(&file,None,None,limits(), |_|true)?;
    s.tag("model",&a.manifest_sha256)?;
    let head=s.reference_summary()?.head;
    let updated=s.change_reference(&head,Change::SetTag{tag:"model".into(),expected:Some(a.manifest_sha256.clone()),manifest:b.manifest_sha256.clone()})?;
    assert_eq!(s.resolve_tag("model")?,b.manifest_sha256);
    assert!(matches!(s.change_reference(&head,Change::Rollback{tag:"model".into(),expected:b.manifest_sha256.clone(),to_generation:0}),Err(Error::Stale)));
    drop(s);let s=Store::open(d.path())?;
    let rolled=s.change_reference(&updated.head,Change::Rollback{tag:"model".into(),expected:b.manifest_sha256.clone(),to_generation:0})?;
    assert_eq!(s.resolve_tag("model")?,a.manifest_sha256);
    let history=s.catalog_tag("model")?.ok_or("missing tag")?.history;
    assert_eq!(history.len(),3);assert_eq!(history[2].rollback_to,Some(0));
    assert_eq!(s.reference_events(&rolled.head,0,1)?.len(),1);
    assert!(s.cleanup_preview()?.unreferenced_manifests.is_empty());Ok(())
}
#[test]
fn versioned_new_tag_cannot_be_shadowed_by_legacy() -> Test{
    use ai_model_store::catalog::Change;
    let d=setup()?;let file=model(d.path())?;let s=Store::open(d.path())?;
    let a=s.import(&file,None,None,limits(), |_|true)?;
    s.change_reference(&s.reference_summary()?.head,Change::SetTag{tag:"new".into(),expected:None,manifest:a.manifest_sha256.clone()})?;
    assert!(matches!(s.tag("new",&a.manifest_sha256),Err(Error::Exists)));
    assert_eq!(s.resolve_tag("new")?,a.manifest_sha256);Ok(())
}
#[test]
fn pin_and_hold_tombstones_and_exact_release() -> Test{
    use ai_model_store::catalog::{Change,CatalogFilter};
    let d=setup()?;let file=model(d.path())?;let s=Store::open(d.path())?;
    let a=s.import(&file,None,None,limits(), |_|true)?;
    let mut h=s.reference_summary()?.head;
    for change in [Change::Pin{key:"p".into(),manifest:a.manifest_sha256.clone()},Change::Hold{key:"h".into(),manifest:a.manifest_sha256.clone()}]{
        h=s.change_reference(&h,change)?.head;
    }
    let p=s.catalog_page(&h,&CatalogFilter{pinned_only:true,..CatalogFilter::default()},None,1)?;
    assert!(p.rows[0].pinned&&p.rows[0].held&&!p.rows[0].hash_verified&&!p.rows[0].runtime_validated);
    assert!(matches!(s.change_reference(&h,Change::Release{key:"h".into(),expected:"0".repeat(64)}),Err(Error::Stale)));
    h=s.change_reference(&h,Change::Release{key:"h".into(),expected:a.manifest_sha256.clone()})?.head;
    h=s.change_reference(&h,Change::Unpin{key:"p".into(),expected:a.manifest_sha256.clone()})?.head;
    assert!(matches!(s.change_reference(&h,Change::Hold{key:"h".into(),manifest:a.manifest_sha256.clone()}),Err(Error::Exists)));
    assert!(s.cleanup_preview()?.unreferenced_manifests.is_empty());Ok(())
}
#[test]
fn journal_gap_or_changed_parent_fails_closed() -> Test{
    use ai_model_store::catalog::Change;
    let d=setup()?;let file=model(d.path())?;let s=Store::open(d.path())?;
    let a=s.import(&file,None,None,limits(), |_|true)?;
    let h=s.change_reference(&s.reference_summary()?.head,Change::Pin{key:"p".into(),manifest:a.manifest_sha256.clone()})?.head;
    s.change_reference(&h,Change::Hold{key:"h".into(),manifest:a.manifest_sha256.clone()})?;
    let first=d.path().join("references/00000000000000000001.json");
    let bytes=fs::read(&first)?;let mut v:serde_json::Value=serde_json::from_slice(&bytes)?;v["change"]["Pin"]["key"]="q".into();
    fs::write(&first,serde_json::to_vec(&v)?)?;
    assert!(matches!(s.reference_summary(),Err(Error::Integrity)));
    fs::remove_file(first)?;assert!(matches!(s.cleanup_preview(),Err(Error::Integrity)));Ok(())
}
#[test]
fn inventory_dedup_orphan_and_missing_blob_are_distinct() -> Test{
    use ai_model_store::catalog::{CatalogFilter,BlobObservation};
    let d=setup()?;let file=model(d.path())?;let s=Store::open(d.path())?;
    let a=s.import(&file,Some("one"),None,limits(), |_|true)?;
    let b=s.import(&file,Some("two"),None,limits(), |_|true)?;
    let orphan="f".repeat(64);fs::write(d.path().join("blobs").join(&orphan),b"orphan")?;
    let i=s.inventory()?;assert_eq!(i.manifests,2);assert_eq!(i.blobs.iter().find(|b|b.sha256==a.manifest.blob_sha256).ok_or("blob")?.manifest_count,2);
    assert_eq!(i.orphan_blob_bytes,6);
    let p=s.cleanup_preview()?;assert_eq!(p.orphan_blobs[0].sha256,orphan);assert_eq!(p.unreferenced_manifests.len(),2);assert!(!p.deletion_authorized);
    assert!(d.path().join("blobs").join(orphan).exists());
    fs::remove_file(d.path().join("blobs").join(&a.manifest.blob_sha256))?;
    let h=s.reference_summary()?.head;let p=s.catalog_page(&h,&CatalogFilter::default(),None,64)?;
    assert!(p.rows.iter().all(|r|r.observation==BlobObservation::Missing));
    assert!(matches!(s.cleanup_preview(),Err(Error::Integrity)));
    assert_eq!(s.inventory()?.missing_or_mismatched_manifests.len(),2);assert_ne!(a.manifest_sha256,b.manifest_sha256);Ok(())
}
#[test]
fn legacy_baseline_bound_and_new_create_only_tags_use_journal() -> Test{
    use ai_model_store::catalog::Change;
    let d=setup()?;let file=model(d.path())?;let s=Store::open(d.path())?;
    let a=s.import(&file,None,None,limits(), |_|true)?;
    let empty=s.reference_summary()?.head;
    s.tag("old",&a.manifest_sha256)?;
    let baseline=s.reference_summary()?.head;
    assert_eq!(baseline.generation,0);assert_ne!(baseline,empty);
    assert!(matches!(s.change_reference(&empty,Change::Pin{key:"p".into(),manifest:a.manifest_sha256.clone()}),Err(Error::Stale)));
    s.change_reference(&baseline,Change::Pin{key:"p".into(),manifest:a.manifest_sha256.clone()})?;
    s.tag("new",&a.manifest_sha256)?;
    assert!(!d.path().join("tags/tag-new").exists());
    assert_eq!(s.catalog_tag("new")?.ok_or("missing")?.generation,2);
    fs::remove_file(d.path().join("tags/tag-old"))?;
    assert!(matches!(s.reference_summary(),Err(Error::Integrity)));Ok(())
}
#[test]
fn corrupt_target_never_advances_reference_head() -> Test{
    use ai_model_store::catalog::Change;
    let d=setup()?;let file=model(d.path())?;let s=Store::open(d.path())?;
    let a=s.import(&file,None,None,limits(), |_|true)?;
    let h=s.reference_summary()?.head;
    fs::write(d.path().join("blobs").join(&a.manifest.blob_sha256),b"corrupt")?;
    assert!(matches!(s.change_reference(&h,Change::SetTag{tag:"bad".into(),expected:None,manifest:a.manifest_sha256}),Err(Error::Integrity)));
    assert_eq!(s.reference_summary()?.head,h);Ok(())
}
#[test]
fn catalogue_pages_filter_and_stale_reference_head() -> Test{
    use ai_model_store::catalog::{Change,CatalogFilter};
    let d=setup()?;let file=model(d.path())?;let s=Store::open(d.path())?;
    let a=s.import(&file,Some("one"),None,limits(), |_|true)?;
    s.import(&file,Some("two"),None,limits(), |_|true)?;
    let h=s.reference_summary()?.head;
    let p=s.catalog_page(&h,&CatalogFilter::default(),None,1)?;
    let p2=s.catalog_page(&h,&CatalogFilter::default(),p.next.as_deref(),1)?;
    assert_ne!(p.rows[0].manifest_sha256,p2.rows[0].manifest_sha256);assert!(p2.next.is_none());
    let receipt=s.change_reference(&h,Change::SetTag{tag:"selected".into(),expected:None,manifest:a.manifest_sha256})?;
    assert!(matches!(s.catalog_page(&h,&CatalogFilter::default(),None,1),Err(Error::Stale)));
    let p=s.catalog_page(&receipt.head,&CatalogFilter{tagged_only:true,architecture:Some("llama".into()),pinned_only:false},None,64)?;
    assert_eq!(p.rows.len(),1);Ok(())
}

fn sha(bytes:&[u8])->String{use sha2::{Digest,Sha256};format!("{:x}",Sha256::digest(bytes))}
fn ollama_fixture(root:&Path)->Result<(Vec<u8>,String),Box<dyn std::error::Error>>{
    let weights=fixture("ollama-fixture");let hash=sha(&weights);
    let config=b"{}";let ch=sha(config);
    let template=b"fixture";let th=sha(template);
    fs::create_dir_all(root.join("manifests/registry.ollama.ai/library/test"))?;
    fs::create_dir_all(root.join("blobs"))?;
    for (h,b) in [(&hash,weights.as_slice()),(&ch,config.as_slice()),(&th,template.as_slice())]{
        fs::write(root.join("blobs").join(format!("sha256-{h}")),b)?;
    }
    let m=serde_json::json!({"schemaVersion":2,"mediaType":"application/vnd.docker.distribution.manifest.v2+json",
        "config":{"mediaType":"application/vnd.docker.container.image.v1+json","digest":format!("sha256:{ch}"),"size":config.len()},
        "layers":[{"mediaType":"application/vnd.ollama.image.model","digest":format!("sha256:{hash}"),"size":weights.len()},
            {"mediaType":"application/vnd.ollama.image.template","digest":format!("sha256:{th}"),"size":template.len()}]});
    let raw=serde_json::to_vec(&m)?;fs::write(root.join("manifests/registry.ollama.ai/library/test/latest"),&raw)?;
    Ok((raw,hash))
}
const PARTS:[&str;4]=["registry.ollama.ai","library","test","latest"];
#[test]
fn ollama_weights_only_review_import_and_dedup_without_source_changes()->Test{
    use ai_model_store::ollama;
    let src=setup()?;let dst=setup()?;let (raw,hash)=ollama_fixture(src.path())?;
    let p=ollama::preview(src.path(),&PARTS)?;
    assert!(p.weights_are_gguf);assert_eq!(p.weights.sha256,hash);assert_eq!(p.auxiliary.len(),1);
    let mut s=Store::open(dst.path())?;
    assert!(matches!(s.import_ollama_weights(src.path(),&PARTS,&p,false,limits(), |_|true),Err(Error::State)));
    let a=s.import_ollama_weights(src.path(),&PARTS,&p,true,limits(), |_|true)?;
    assert!(a.manifest.matched_expected_checksum);assert_eq!(a.manifest.blob_sha256,hash);
    assert!(s.import_ollama_weights(src.path(),&PARTS,&p,true,limits(), |_|true)?.reused_blob);
    assert_eq!(fs::read(src.path().join("manifests/registry.ollama.ai/library/test/latest"))?,raw);
    assert_eq!(sha(&fs::read(src.path().join("blobs").join(format!("sha256-{hash}")))?),hash);
    assert_eq!(s.reference_summary()?.tags,0);Ok(())
}
#[test]
fn ollama_rejects_traversal_multi_model_and_stale_review()->Test{
    use ai_model_store::ollama;
    let src=setup()?;let dst=setup()?;let (raw,_)=ollama_fixture(src.path())?;
    assert!(matches!(ollama::preview(src.path(),&["..","library","test","latest"]),Err(Error::UnsafePath)));
    let p=ollama::preview(src.path(),&PARTS)?;
    let file=src.path().join("manifests/registry.ollama.ai/library/test/latest");
    let mut v:serde_json::Value=serde_json::from_slice(&raw)?;
    let extra=v["layers"][0].clone();v["layers"].as_array_mut().ok_or("layers")?.push(extra);
    fs::write(&file,serde_json::to_vec(&v)?)?;
    assert!(matches!(ollama::preview(src.path(),&PARTS),Err(Error::Unsupported)));
    fs::write(&file,[raw.as_slice(),b" "].concat())?;
    let mut s=Store::open(dst.path())?;
    assert!(matches!(s.import_ollama_weights(src.path(),&PARTS,&p,true,limits(), |_|true),Err(Error::Stale)));
    assert!(s.list(1)?.is_empty());Ok(())
}
#[test]
fn ollama_hash_mismatch_does_not_publish()->Test{
    use ai_model_store::ollama;
    let src=setup()?;let dst=setup()?;let (_,hash)=ollama_fixture(src.path())?;
    let p=ollama::preview(src.path(),&PARTS)?;
    let path=src.path().join("blobs").join(format!("sha256-{hash}"));
    let mut b=fs::read(&path)?;let last=b.len()-1;b[last]^=1;fs::write(path,b)?;
    let mut s=Store::open(dst.path())?;
    assert!(matches!(s.import_ollama_weights(src.path(),&PARTS,&p,true,limits(), |_|true),Err(Error::Integrity)));
    assert_eq!(s.committed_bytes()?,0);Ok(())
}
fn transfer(bytes:&[u8])->ai_model_store::acquisition::Spec{
    use ai_model_store::acquisition::{Spec,Source};
    Spec{source:Source::HuggingFace,origin:"owner/repo:immutable-revision/file.gguf".into(),sha256:sha(bytes),bytes:bytes.len() as u64,etag:"\"fixture\"".into()}
}
fn review()->ai_model_store::acquisition::Review{
    ai_model_store::acquisition::Review{download_confirmed:true,license_reviewed:true,source_verified:true}
}
fn staging()->ai_model_store::acquisition::StagingLimits{
    ai_model_store::acquisition::StagingLimits{max_partial_bytes:4096,max_total_staging_bytes:8192,free_margin_bytes:0}
}
fn response(spec:&ai_model_store::acquisition::Spec,offset:u64)->ai_model_store::acquisition::Response{
    use ai_model_store::acquisition::Response;
    Response{status:if offset==0{200}else{206},etag:Some(spec.etag.clone()),
        content_range:if offset==0{None}else{Some(format!("bytes {offset}-{}/{}",spec.bytes-1,spec.bytes))},
        content_length:Some(spec.bytes-offset),identity_encoding:true,transport_verified:true}
}
#[test]
fn download_short_body_resume_reopen_verify_and_explicit_discard()->Test{
    use ai_model_store::acquisition::Progress;
    let d=setup()?;let b=fixture("download");let spec=transfer(&b);
    let mut s=Store::open(d.path())?;
    let q=s.download_request(&spec,review(),staging())?;
    assert_eq!(s.receive_download(&spec,review(),staging(),&q,&response(&spec,0),&b[..40], |_|true)?,Progress::Incomplete{offset:40});
    drop(s);let mut s=Store::open(d.path())?;
    let q=s.download_request(&spec,review(),staging())?;assert_eq!(q.range.as_deref(),Some("bytes=40-"));
    assert_eq!(q.if_range.as_deref(),Some(spec.etag.as_str()));
    assert_eq!(s.receive_download(&spec,review(),staging(),&q,&response(&spec,40),&b[40..], |_|true)?,Progress::Complete{offset:spec.bytes});
    assert!(s.download_request(&spec,review(),staging())?.verify_only);
    assert!(s.finalize_download(&spec,review(),staging(),limits(), |_|true)?.manifest.matched_expected_checksum);
    assert!(matches!(s.discard_partial(&spec,40,true),Err(Error::Stale)));
    assert!(matches!(s.discard_partial(&spec,spec.bytes,false),Err(Error::State)));
    s.discard_partial(&spec,spec.bytes,true)?;
    assert_eq!(s.committed_bytes()?,spec.bytes);assert_eq!(s.inventory()?.staging_bytes,0);Ok(())
}
#[test]
fn download_protocol_matrix_fails_closed()->Test{
    use ai_model_store::acquisition::{decide,Decision,retry_delay};
    let spec=transfer(b"1234567890");
    let mut r=response(&spec,4);
    assert_eq!(decide(&spec,4,&r)?,Decision::Receive{bytes:6});
    r.content_range=Some("bytes 3-9/10".into());assert_eq!(decide(&spec,4,&r)?,Decision::RestartRequired);
    r=response(&spec,4);r.etag=Some("\"other\"".into());assert_eq!(decide(&spec,4,&r)?,Decision::RestartRequired);
    r=response(&spec,0);assert_eq!(decide(&spec,4,&r)?,Decision::RestartRequired);
    r.status=416;r.content_range=Some("bytes */10".into());assert_eq!(decide(&spec,10,&r)?,Decision::VerifyComplete);
    r.status=302;assert_eq!(decide(&spec,4,&r)?,Decision::Reject);
    r.status=503;r.transport_verified=false;assert_eq!(decide(&spec,4,&r)?,Decision::Reject);
    r.transport_verified=true;assert_eq!(decide(&spec,4,&r)?,Decision::RetryTransient);
    assert_eq!(retry_delay(Decision::RetryTransient,2,100,20),Some(420));
    assert_eq!(retry_delay(Decision::RetryTransient,3,100,20),None);
    assert_eq!(retry_delay(Decision::RestartRequired,0,100,20),None);
    let mut weak=spec;weak.etag="W/\"weak\"".into();assert!(weak.request(0).is_err());Ok(())
}
#[test]
fn download_quota_review_stale_request_and_oversize_body()->Test{
    let d=setup()?;let b=fixture("download");let spec=transfer(&b);let mut s=Store::open(d.path())?;
    let mut denied=review();denied.license_reviewed=false;
    assert!(matches!(s.download_request(&spec,denied,staging()),Err(Error::State)));
    let mut small=staging();small.max_total_staging_bytes=spec.bytes-1;
    assert!(matches!(s.download_request(&spec,review(),small),Err(Error::Quota)));
    let q=s.download_request(&spec,review(),staging())?;
    let extra=[b.as_slice(),b"x"].concat();
    assert!(matches!(s.receive_download(&spec,review(),staging(),&q,&response(&spec,0),extra.as_slice(), |_|true),Err(Error::Protocol)));
    assert_eq!(s.download_request(&spec,review(),staging())?.offset,0);
    s.receive_download(&spec,review(),staging(),&q,&response(&spec,0),&b[..40], |_|true)?;
    assert!(matches!(s.receive_download(&spec,review(),staging(),&q,&response(&spec,0),b.as_slice(), |_|true),Err(Error::Stale)));
    assert_eq!(s.committed_bytes()?,0);Ok(())
}
#[test]
fn download_cancel_and_bad_final_hash_never_publish()->Test{
    use ai_model_store::acquisition::Progress;
    let d=setup()?;let b=fixture("download");let spec=transfer(&b);let mut s=Store::open(d.path())?;
    let q=s.download_request(&spec,review(),staging())?;
    assert_eq!(s.receive_download(&spec,review(),staging(),&q,&response(&spec,0),&b[..40], |n|n==0)?,Progress::Cancelled{offset:40});
    let q=s.download_request(&spec,review(),staging())?;let mut tail=b[40..].to_vec();tail[0]^=1;
    s.receive_download(&spec,review(),staging(),&q,&response(&spec,40),tail.as_slice(), |_|true)?;
    assert!(matches!(s.finalize_download(&spec,review(),staging(),limits(), |_|true),Err(Error::Integrity)));
    assert!(s.list(1)?.is_empty());assert_eq!(s.committed_bytes()?,0);Ok(())
}

#[test]
fn download_cancel_at_final_chunk_still_checks_framing()->Test{
    use ai_model_store::acquisition::Progress;
    let d=setup()?;let b=fixture("download");let spec=transfer(&b);let mut s=Store::open(d.path())?;
    let q=s.download_request(&spec,review(),staging())?;
    let extra=[b.as_slice(),b"x"].concat();
    assert!(matches!(s.receive_download(&spec,review(),staging(),&q,&response(&spec,0),extra.as_slice(), |n|n==0),Err(Error::Protocol)));
    assert_eq!(s.download_request(&spec,review(),staging())?.offset,0);
    assert_eq!(s.receive_download(&spec,review(),staging(),&q,&response(&spec,0),b.as_slice(), |n|n==0)?,Progress::Cancelled{offset:spec.bytes});
    assert!(s.download_request(&spec,review(),staging())?.verify_only);
    assert_eq!(s.committed_bytes()?,0);Ok(())
}
