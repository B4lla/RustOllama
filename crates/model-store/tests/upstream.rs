#![allow(clippy::unwrap_used,clippy::expect_used)]
use ai_model_store::upstream::{Plan,Query,Payload,Review,Error};
const SHA:&str="0123456789012345678901234567890123456789";
const BLOB:&str="aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
fn hf()->Query{Query::HfRevision{repo:"org/model".into(),revision:SHA.into()}}
fn body(gated:bool)->Vec<u8>{serde_json::to_vec(&serde_json::json!({"id":"org/model","sha":SHA,"private":false,"gated":gated,"cardData":{"license":"apache-2.0"},"siblings":[{"rfilename":"model.gguf","size":100,"lfs":{"sha256":BLOB,"size":100}}]})).unwrap()}
fn review(s:&ai_model_store::upstream::Snapshot,name:&str)->Review{Review{snapshot:s.fingerprint(),artifact:name.into(),publisher:"Publisher".into(),license:"apache-2.0".into(),architecture:"llama".into(),quantization:"q4".into(),provenance:[2;32],standalone_verified:true}}
#[test]
fn hf_exact_revision_artifact_review_and_no_download_authority(){
    let p=Plan::new([1;32],hf(),1,100,None,true).unwrap();
    assert!(p.url().contains(SHA));let s=p.accept(200,Some("\"v1\""),&body(false),None,2,true).unwrap();
    let Payload::Hf{artifacts,..}=s.payload()else{panic!("wrong payload")};assert_eq!(artifacts[0].digest,BLOB);
    let candidate=s.review([1;32],review(&s,"model.gguf"),3,true).unwrap();
    assert_eq!(candidate.entry().bytes,100);assert!(candidate.catalog_bytes([1;32],4).is_ok());
    assert!(candidate.catalog_bytes([9;32],4).is_err());assert!(candidate.catalog_bytes([1;32],100).is_err());
    let mut bad=review(&s,"model.gguf");bad.license="mit".into();assert!(s.review([1;32],bad,4,true).is_err());
}
#[test]
fn conditional_metadata_bound_to_exact_prior(){
    let s=Plan::new([1;32],hf(),1,100,None,true).unwrap().accept(200,Some("W/\"v1\""),&body(false),None,2,true).unwrap();
    let p=Plan::new([1;32],hf(),110,200,Some(&s),true).unwrap();
    let next=p.accept(304,None,b"",Some(&s),111,true).unwrap();
    assert_eq!(next.source_digest(),s.source_digest());assert!(!next.expired(111));assert_ne!(next.fingerprint(),s.fingerprint());
    let p=Plan::new([1;32],hf(),110,200,Some(&s),true).unwrap();
    assert!(p.accept(304,Some("\"wrong\""),b"",Some(&s),111,true).is_err());
    assert!(Plan::new([9;32],hf(),110,200,Some(&s),true).is_err());
}
#[test]
fn gated_invalid_revision_and_unapproved_transport_fail(){
    let p=Plan::new([1;32],hf(),1,100,None,true).unwrap();
    assert_eq!(p.accept(200,None,&body(true),None,2,true).err(),Some(Error::Denied));
    let p=Plan::new([1;32],hf(),1,100,None,true).unwrap();
    assert!(p.accept(200,None,&body(false),None,2,false).is_err());
    assert!(Plan::new([1;32],Query::HfRevision{repo:"org/model".into(),revision:"main".into()},1,100,None,true).is_err());
    assert!(Plan::new([1;32],Query::HfSearch("a&token=x".into()),1,100,None,true).is_err());
}
#[test]
fn hf_search_is_bounded_and_unknown_access_not_public(){
    let p=Plan::new([1;32],Query::HfSearch("llama".into()),1,100,None,true).unwrap();
    let s=p.accept(200,None,br#"[{"id":"org/model","private":false,"gated":false},{"id":"org/unknown"}]"#,None,2,true).unwrap();
    let Payload::Search(rows)=s.payload()else{panic!("wrong payload")};
    assert!(!rows[0].gated);assert!(rows[1].gated);
    assert!(s.review([1;32],review(&s,"x"),3,true).is_err());
}
fn ollama(extra:bool)->Vec<u8>{
    let mut layers=vec![serde_json::json!({"mediaType":"application/vnd.ollama.image.model","digest":format!("sha256:{BLOB}"),"size":100})];
    if extra{layers.push(serde_json::json!({"mediaType":"application/vnd.ollama.image.projector","digest":format!("sha256:{}","b".repeat(64)),"size":20}));}
    serde_json::to_vec(&serde_json::json!({"schemaVersion":2,"mediaType":"application/vnd.docker.distribution.manifest.v2+json","config":{"mediaType":"application/vnd.docker.container.image.v1+json","digest":format!("sha256:{}","c".repeat(64)),"size":10},"layers":layers})).unwrap()
}
fn oq()->Query{Query::OllamaManifest{namespace:"library".into(),model:"fixture".into(),tag:"q4".into()}}
#[test]
fn ollama_manifest_digest_pins_revision_and_complex_layers_block(){
    let s=Plan::new([1;32],oq(),1,100,None,true).unwrap().accept(200,None,&ollama(false),None,2,true).unwrap();
    let c=s.review([1;32],review(&s,BLOB),3,true).unwrap();
    assert_eq!(c.entry().source_revision.len(),64);assert_eq!(c.entry().blob_sha256,BLOB);
    let s=Plan::new([1;32],oq(),1,100,None,true).unwrap().accept(200,None,&ollama(true),None,2,true).unwrap();
    assert!(s.review([1;32],review(&s,BLOB),3,true).is_err());
}

#[test]
fn offline_projection_requires_fresh_observation_to_promote(){
    use sha2::{Digest,Sha256};
    let s=Plan::new([1;32],hf(),1,100,None,true).unwrap().accept(200,Some("\"v1\""),&body(false),None,2,true).unwrap();
    let raw=s.cache_bytes([1;32]).unwrap();let digest=Sha256::digest(&raw).into();
    let offline=ai_model_store::upstream::Snapshot::restore([1;32],&raw,digest,110).unwrap();
    assert!(offline.expired(110));assert!(!offline.online_observed());
    assert!(offline.review([1;32],review(&offline,"model.gguf"),3,true).is_err());
    let fresh=Plan::new([1;32],hf(),110,200,Some(&offline),true).unwrap().accept(304,None,b"",Some(&offline),111,true).unwrap();
    assert!(fresh.online_observed());assert!(fresh.review([1;32],review(&fresh,"model.gguf"),112,true).is_ok());
    assert!(ai_model_store::upstream::Snapshot::restore([2;32],&raw,digest,110).is_err());
    assert!(ai_model_store::upstream::Snapshot::restore([1;32],&raw,[0;32],110).is_err());
}
#[test]
fn merge_keeps_existing_entries_and_rejects_conflicting_version(){
    use ai_model_store::marketplace::{Catalog,Filter};
    let s=Plan::new([1;32],hf(),1,100,None,true).unwrap().accept(200,None,&body(false),None,2,true).unwrap();
    let candidate=s.review([1;32],review(&s,"model.gguf"),3,true).unwrap();
    let mut cat=Catalog::new([1;32],[2;32]).unwrap();
    let rev=cat.merge_upstream([1;32],0,&[candidate],4,true).unwrap();
    let o=Plan::new([1;32],oq(),4,200,None,true).unwrap().accept(200,None,&ollama(false),None,5,true).unwrap();
    let candidate=o.review([1;32],review(&o,BLOB),6,true).unwrap();
    let rev=cat.merge_upstream([1;32],rev,&[candidate],7,true).unwrap();
    assert_eq!(cat.page([1;32],rev,&Filter::default(),None,10,8).unwrap().total,2);
    let mut changed=review(&s,"model.gguf");changed.quantization="q8".into();
    let candidate=s.review([1;32],changed,9,true).unwrap();
    assert!(cat.merge_upstream([1;32],rev,&[candidate],10,true).is_err());
    let page=cat.page([1;32],rev,&Filter::default(),None,10,100).unwrap();
    assert!(page.cards.iter().all(|c|c.expired));
}

#[test]
fn provider_download_review_binds_catalog_license_and_origin(){
    use ai_model_store::marketplace::Catalog;
    let s=Plan::new([1;32],hf(),1,100,None,true).unwrap().accept(200,None,&body(false),None,2,true).unwrap();
    let candidate=s.review([1;32],review(&s,"model.gguf"),3,true).unwrap();
    let mut cat=Catalog::new([1;32],[2;32]).unwrap();
    let a=candidate.preview_download([1;32],4,true).unwrap();
    assert_eq!(a.origin(),format!("https://huggingface.co/org/model/resolve/{SHA}/model.gguf"));
    let b=candidate.preview_download([1;32],4,true).unwrap();let h=b.fingerprint();
    let rev=cat.merge_upstream([1;32],0,&[candidate],4,true).unwrap();
    assert!(cat.upstream_download_spec([1;32],rev,a,[0;32],5,true).is_err());
    let spec=cat.upstream_download_spec([1;32],rev,b,h,5,true).unwrap();
    assert_eq!(spec.bytes(),100);
}
#[test]
fn ollama_blob_origin_is_digest_not_tag(){
    use ai_model_store::marketplace::Catalog;
    let s=Plan::new([1;32],oq(),1,100,None,true).unwrap().accept(200,None,&ollama(false),None,2,true).unwrap();
    let c=s.review([1;32],review(&s,BLOB),3,true).unwrap();
    let a=c.preview_download([1;32],4,true).unwrap();let h=a.fingerprint();
    assert_eq!(a.origin(),format!("https://registry.ollama.ai/v2/library/fixture/blobs/sha256:{BLOB}"));
    let mut cat=Catalog::new([1;32],[2;32]).unwrap();let rev=cat.merge_upstream([1;32],0,&[c],4,true).unwrap();
    assert!(cat.upstream_download_spec([1;32],rev,a,h,100,true).is_err());
}

#[test]
fn upstream_requires_quota_and_live_window_and_renewal_invalidates_old_range(){
    use ai_model_store::{Store,download::{Session,Budget},volume_quota::Policy,marketplace::Catalog};
    let d=tempfile::tempdir().unwrap();
    #[cfg(unix)]{use std::os::unix::fs::PermissionsExt;std::fs::set_permissions(d.path(),std::fs::Permissions::from_mode(0o700)).unwrap();}
    let mut store=Store::open(d.path()).unwrap();
    let s=Plan::new([1;32],hf(),1,1_000_000,None,true).unwrap().accept(200,None,&body(false),None,2,true).unwrap();
    let c=s.review([1;32],review(&s,"model.gguf"),3,true).unwrap();
    let a=c.preview_download([1;32],4,true).unwrap();let b=c.preview_download([1;32],4,true).unwrap();
    let renewed=c.preview_download([1;32],300_004,true).unwrap();
    let mut cat=Catalog::new([1;32],[2;32]).unwrap();let rev=cat.merge_upstream([1;32],0,&[c],4,true).unwrap();
    let h=a.fingerprint();let spec=cat.upstream_download_spec([1;32],rev,a,h,5,true).unwrap();
    let budget=Budget{reserved_bytes:8192,jobs:2,chunk_bytes:64};
    assert!(Session::open(&mut store,spec,budget,true,|_|true).is_err());
    let h=b.fingerprint();let spec=cat.upstream_download_spec([1;32],rev,b,h,5,true).unwrap();
    let quota=Policy{max_store_bytes:2*1024*1024,min_free_bytes:1,inventory_limit:100};
    let mut session=Session::open_upstream(&mut store,spec,budget,quota,5,true,|_|true).unwrap();
    let old=session.next().unwrap();let r=session.next().unwrap();
    assert!(session.append(r,206,"bytes 0-63/100","\"v1\"",&[0;64],true,true).is_err());
    let h=renewed.fingerprint();let spec=cat.upstream_download_spec([1;32],rev,renewed,h,300_005,true).unwrap();
    session.renew_upstream(spec,300_005,true).unwrap();
    assert!(session.validate_range(&old).is_err());
    assert_eq!(session.progress().received,0);
}

#[test]
fn existing_download_dispatch_fences_replay_and_preserves_partial(){
    use ai_model_store::{Store,download::{Session,Budget},volume_quota::Policy,marketplace::Catalog};
    let d=tempfile::tempdir().unwrap();
    #[cfg(unix)]{use std::os::unix::fs::PermissionsExt;std::fs::set_permissions(d.path(),std::fs::Permissions::from_mode(0o700)).unwrap();}
    let mut store=Store::open(d.path()).unwrap();
    let snapshot=Plan::new([1;32],hf(),1,1_000_000,None,true).unwrap().accept(200,None,&body(false),None,2,true).unwrap();
    let c=snapshot.review([1;32],review(&snapshot,"model.gguf"),3,true).unwrap();
    let a=c.preview_download([1;32],4,true).unwrap();let b=c.preview_download([1;32],4,true).unwrap();
    let e=c.preview_download([1;32],4,true).unwrap();
    let mut cat=Catalog::new([1;32],[2;32]).unwrap();let rev=cat.merge_upstream([1;32],0,&[c],4,true).unwrap();
    let h=a.fingerprint();let spec=cat.upstream_download_spec([1;32],rev,a,h,5,true).unwrap();
    let id=spec.id().to_owned();let budget=Budget{reserved_bytes:8192,jobs:2,chunk_bytes:64};
    let quota=Policy{max_store_bytes:2*1024*1024,min_free_bytes:1,inventory_limit:100};
    let session=Session::open_upstream(&mut store,spec,budget,quota,5,true,|_|true).unwrap();
    let old=session.next().unwrap();let p=session.progress();drop(session);
    assert!(store.preview_dispatch([9;32],&id,2,6,[1;32],true,||false).is_err());
    let a=store.preview_dispatch([1;32],&id,2,6,[1;32],true,||false).unwrap();
    let stale=store.preview_dispatch([1;32],&id,2,6,[2;32],true,||false).unwrap();
    let h=b.fingerprint();let spec=cat.upstream_download_spec([1;32],rev,b,h,7,true).unwrap();
    let h=a.fingerprint();let session=a.claim(&mut store,spec,budget,quota,h,7,true,||false).unwrap();
    assert_eq!(session.progress(),p);assert_eq!(session.checkpoint_generation(),1);
    assert!(session.validate_range(&old).is_err());drop(session);
    let h=e.fingerprint();let spec=cat.upstream_download_spec([1;32],rev,e,h,8,true).unwrap();
    let h=stale.fingerprint();assert!(stale.claim(&mut store,spec,budget,quota,h,8,true,||false).is_err());
}
#[cfg(feature="download-http-lab")]
#[test]
fn cancelled_hop_is_durable_and_requires_reviewed_resume(){
    use ai_model_store::{Store,download::{Session,Budget},volume_quota::Policy,marketplace::Catalog,
        redirect_download::Hop,download_retry::State};
    let d=tempfile::tempdir().unwrap();
    #[cfg(unix)]{use std::os::unix::fs::PermissionsExt;std::fs::set_permissions(d.path(),std::fs::Permissions::from_mode(0o700)).unwrap();}
    let mut store=Store::open(d.path()).unwrap();
    let snapshot=Plan::new([1;32],hf(),1,1_000_000,None,true).unwrap().accept(200,None,&body(false),None,2,true).unwrap();
    let c=snapshot.review([1;32],review(&snapshot,"model.gguf"),3,true).unwrap();
    let a=c.preview_download([1;32],4,true).unwrap();let b=c.preview_download([1;32],4,true).unwrap();
    let mut cat=Catalog::new([1;32],[2;32]).unwrap();let rev=cat.merge_upstream([1;32],0,&[c],4,true).unwrap();
    let h=a.fingerprint();let spec=cat.upstream_download_spec([1;32],rev,a,h,5,true).unwrap();
    let budget=Budget{reserved_bytes:8192,jobs:2,chunk_bytes:64};
    let quota=Policy{max_store_bytes:2*1024*1024,min_free_bytes:1,inventory_limit:100};
    let mut s=Session::open_upstream(&mut store,spec,budget,quota,5,true,|_|true).unwrap();
    let range=s.next().unwrap();let hop=Hop::start(&mut s,range,[1;32],6,[3;32]).unwrap();
    hop.cancel(&mut s,7).unwrap();assert!(s.is_paused());assert!(s.next().is_err());drop(s);
    let h=b.fingerprint();let spec=cat.upstream_download_spec([1;32],rev,b,h,8,true).unwrap();
    let mut s=Session::open_upstream(&mut store,spec,budget,quota,8,true,|_|true).unwrap();
    assert_eq!(s.retry_state(),State::Cancelled{attempt:0});let p=s.progress();let g=s.checkpoint_generation();
    assert!(s.set_paused(p,g,false,true).is_err());
    s.resume_cancelled(p,g,9,true).unwrap();
    let range=s.next().unwrap();assert!(Hop::start(&mut s,range,[1;32],9,[4;32]).is_err());
    let range=s.next().unwrap();let hop=Hop::start(&mut s,range,[1;32],10,[4;32]).unwrap();
    assert_eq!(hop.attempt_number(),1);hop.cancel(&mut s,11).unwrap();
}
