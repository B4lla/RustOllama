use ai_model_store::{
    Error,
    acquisition::Review,
    remote::{self, ArtifactKind, CatalogData, Filter, Query, cache::CatalogCache},
};
use serde_json::json;
use std::fs;
type Test = Result<(), Box<dyn std::error::Error>>;
const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";
fn sha() -> String {
    "a".repeat(64)
}
fn query() -> Query {
    Query::HuggingFaceRevision {
        repo: "owner/model".into(),
        revision: COMMIT.into(),
    }
}
fn fixture() -> Vec<u8> {
    json!({"id":"owner/model","sha":COMMIT,"author":"owner","private":false,"gated":false,"cardData":{"license":"apache-2.0"},
        "siblings":[{"rfilename":"weights.gguf","size":12,"lfs":{"sha256":sha(),"size":12}},
            {"rfilename":"split-00001-of-00002.gguf","size":12,"lfs":{"sha256":sha(),"size":12}},
            {"rfilename":"mmproj.gguf","size":12,"lfs":{"sha256":sha(),"size":12}},
            {"rfilename":"README.md","size":2}]}).to_string().into_bytes()
}
fn review() -> Review {
    Review {
        download_confirmed: true,
        license_reviewed: true,
        source_verified: true,
    }
}
fn private_root() -> Result<tempfile::TempDir, Box<dyn std::error::Error>> {
    let d = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(d.path(), fs::Permissions::from_mode(0o700))?;
    }
    Ok(d)
}
#[test]
fn official_endpoints_reject_unpinned_or_traversal() -> Test {
    assert_eq!(
        query().endpoint()?.path(),
        format!("/api/models/owner/model/revision/{COMMIT}?blobs=true")
    );
    for repo in [
        "owner/..",
        "owner/a?b",
        "owner/a%2fb",
        "https://evil/model",
        "a/b/c",
    ] {
        assert!(
            Query::HuggingFaceRevision {
                repo: repo.into(),
                revision: COMMIT.into()
            }
            .endpoint()
            .is_err()
        );
    }
    assert!(
        Query::HuggingFaceRevision {
            repo: "owner/model".into(),
            revision: "main".into()
        }
        .endpoint()
        .is_err()
    );
    assert!(
        Query::HuggingFaceSearch {
            term: "a&limit=999".into(),
            limit: 10
        }
        .endpoint()
        .is_err()
    );
    Ok(())
}
#[test]
fn hf_detail_selection_binds_revision_hash_license_and_weights_only() -> Test {
    let bytes = fixture();
    let s = remote::select(&query(), &bytes, "weights.gguf")?;
    assert_eq!(s.artifact.kind, ArtifactKind::SingleGgufCandidate);
    assert_eq!(
        s.endpoint.path(),
        format!("/owner/model/resolve/{COMMIT}/weights.gguf")
    );
    assert!(!s.publisher_verified);
    for f in ["split-00001-of-00002.gguf", "mmproj.gguf", "README.md"] {
        assert!(remote::select(&query(), &bytes, f).is_err());
    }
    let p = remote::download_plan(
        &query(),
        &bytes,
        "weights.gguf",
        "\"strong\"",
        review(),
        "apache-2.0",
        true,
    )?;
    assert_eq!(p.spec.sha256, sha());
    assert_eq!(p.spec.bytes, 12);
    assert!(
        remote::download_plan(
            &query(),
            &bytes,
            "weights.gguf",
            "W/\"weak\"",
            review(),
            "apache-2.0",
            true
        )
        .is_err()
    );
    assert!(
        remote::download_plan(
            &query(),
            &bytes,
            "weights.gguf",
            "\"strong\"",
            review(),
            "mit",
            true
        )
        .is_err()
    );
    assert!(
        remote::download_plan(
            &query(),
            &bytes,
            "weights.gguf",
            "\"strong\"",
            review(),
            "apache-2.0",
            false
        )
        .is_err()
    );
    Ok(())
}
#[test]
fn hf_gated_unknown_and_changed_revision_fail_closed() -> Test {
    let mut v: serde_json::Value = serde_json::from_slice(&fixture())?;
    for gated in [json!(true), json!("manual"), json!(null)] {
        v["gated"] = gated;
        assert!(remote::select(&query(), &serde_json::to_vec(&v)?, "weights.gguf").is_err());
    }
    v["gated"] = json!(false);
    v["sha"] = json!("0".repeat(40));
    assert!(matches!(
        remote::parse(&query(), &serde_json::to_vec(&v)?),
        Err(Error::Stale)
    ));
    Ok(())
}
#[test]
fn search_filters_without_inferred_license_or_capability() -> Test {
    let q = Query::HuggingFaceSearch {
        term: "model".into(),
        limit: 3,
    };
    let body = json!([{"id":"owner/model","private":false,"gated":false,"tags":["gguf"]},
        {"id":"owner/model2","private":false,"gated":false,"cardData":{"license":"mit"}},
        {"id":"owner/model3","private":false,"gated":"manual"}]);
    let CatalogData::Search(rows) = remote::parse(&q, &serde_json::to_vec(&body)?)? else {
        return Err("not search".into());
    };
    assert_eq!(
        remote::filter(
            &rows,
            &Filter {
                text: None,
                license: None,
                public_only: true
            }
        )?
        .len(),
        2
    );
    assert_eq!(
        remote::filter(
            &rows,
            &Filter {
                text: None,
                license: Some("mit".into()),
                public_only: true
            }
        )?
        .len(),
        1
    );
    Ok(())
}
#[test]
fn registry_manifest_pins_blob_and_reports_auxiliary_omission() -> Test {
    let q = Query::OllamaManifest {
        repository: "library/model".into(),
        tag: "latest".into(),
    };
    let raw=json!({"schemaVersion":2,"mediaType":"application/vnd.docker.distribution.manifest.v2+json",
        "config":{"mediaType":"application/vnd.docker.container.image.v1+json","digest":format!("sha256:{}",sha()),"size":3},
        "layers":[{"mediaType":"application/vnd.ollama.image.model","digest":format!("sha256:{}",sha()),"size":12},
        {"mediaType":"application/vnd.ollama.image.license","digest":format!("sha256:{}","b".repeat(64)),"size":4}]}).to_string().into_bytes();
    let name = format!("application/vnd.ollama.image.model:{}", sha());
    let p = remote::download_plan(
        &q,
        &raw,
        &name,
        "\"strong\"",
        review(),
        "reviewed upstream license",
        true,
    )?;
    assert_eq!(
        p.selection.endpoint.path(),
        format!("/v2/library/model/blobs/sha256:{}", sha())
    );
    assert_eq!(p.selection.omitted_artifacts, 2);
    assert!(p.selection.license_observed.is_none());
    let mut bad: serde_json::Value = serde_json::from_slice(&raw)?;
    let repeated = bad["layers"][0].clone();
    bad["layers"].as_array_mut().ok_or("layers")?.push(repeated);
    assert!(remote::parse(&q, &serde_json::to_vec(&bad)?).is_err());
    Ok(())
}
#[test]
fn offline_cache_etag_refresh_staleness_and_exact_discard() -> Test {
    let d = private_root()?;
    let cache = CatalogCache::open(d.path())?;
    let first = cache.store(&query(), &fixture(), Some("W/\"one\""), 10)?;
    assert!(cache.latest(&query(), 15, 5)?.ok_or("cache")?.fresh);
    assert!(!cache.latest(&query(), 9, 5)?.ok_or("cache")?.fresh);
    assert!(!cache.latest(&query(), 16, 5)?.ok_or("cache")?.fresh);
    assert!(matches!(
        cache.store(&query(), &fixture(), Some("W/\"two\""), 10),
        Err(Error::Stale)
    ));
    let next = cache.revalidated(&query(), &first, Some("W/\"one\""), 20)?;
    assert!(matches!(
        cache.revalidated(&query(), &first, None, 21),
        Err(Error::Stale)
    ));
    assert!(matches!(
        cache.discard(&first.record_sha256, false),
        Err(Error::State)
    ));
    cache.discard(&first.record_sha256, true)?;
    drop(cache);
    let cache = CatalogCache::open(d.path())?;
    assert_eq!(cache.latest(&query(), 20, 0)?.ok_or("cache")?, next);
    Ok(())
}
#[test]
fn cache_corruption_never_silently_serves_metadata() -> Test {
    let d = private_root()?;
    let cache = CatalogCache::open(d.path())?;
    let r = cache.store(&query(), &fixture(), None, 10)?;
    fs::write(d.path().join(&r.record_sha256), b"bad")?;
    assert!(matches!(
        cache.latest(&query(), 10, 0),
        Err(Error::Integrity)
    ));
    Ok(())
}
#[test]
fn metadata_limits_duplicates_and_bad_lfs_are_rejected() -> Test {
    let mut v: serde_json::Value = serde_json::from_slice(&fixture())?;
    v["siblings"][0]["lfs"]["size"] = json!(13);
    assert!(matches!(
        remote::parse(&query(), &serde_json::to_vec(&v)?),
        Err(Error::Integrity)
    ));
    assert!(matches!(
        remote::parse(&query(), &vec![b' '; remote::MAX_METADATA + 1]),
        Err(Error::Limit)
    ));
    let mut v: serde_json::Value = serde_json::from_slice(&fixture())?;
    let repeated = v["siblings"][0].clone();
    v["siblings"]
        .as_array_mut()
        .ok_or("siblings")?
        .push(repeated);
    assert!(remote::parse(&query(), &serde_json::to_vec(&v)?).is_err());
    Ok(())
}
