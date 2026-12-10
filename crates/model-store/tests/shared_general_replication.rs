#![cfg(feature = "shared-cas-lab")]
mod support;
use ai_model_store::{
    Error,
    shared::{Limits, Namespace, Payload, RefKey, ReplicaDestination, Scope, SharedCas},
};
use std::io::Read;
type Test = Result<(), Box<dyn std::error::Error>>;
fn scope() -> Scope {
    Scope {
        owner: "owner".into(),
        workspace: "w".into(),
        project: Some("p".into()),
        conversation: None,
    }
}
fn caps() -> Limits {
    Limits {
        max_blob_bytes: 1024,
        max_library_bytes: 8192,
        free_margin_bytes: 0,
    }
}
#[tokio::test]
async fn general_reference_requires_exact_project_key_and_live_content() -> Test {
    let a = support::private_cas_dir()?;
    let b = support::private_cas_dir()?;
    let mut src = SharedCas::initialize(a.path()).await?;
    let mut dst = SharedCas::initialize(b.path()).await?;
    let s = scope();
    let key = RefKey {
        namespace: Namespace::Attachment,
        id: "file".into(),
    };
    let p = Payload {
        sha256: format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest(b"abc")),
        bytes: 3,
    };
    src.put(&s, &key, &p, 1, caps(), b"abc".as_slice(), |_| true)
        .await?;
    assert!(matches!(
        src.replica_source(&s, &key, &p, 1).await,
        Err(Error::Scope)
    ));
    assert!(matches!(
        dst.replica_destination(&s, &key, &p, 1).await,
        Err(Error::Scope)
    ));
    let mut no_project = s.clone();
    no_project.project = None;
    assert!(matches!(
        dst.general_replica_destination(&no_project, &key, &p, 1)
            .await,
        Err(Error::Scope)
    ));
    let mut other = s.clone();
    other.project = Some("other".into());
    assert!(
        src.general_replica_source(&other, &key, &p, 1)
            .await
            .is_err()
    );
    assert!(src.general_replica_source(&s, &key, &p, 2).await.is_err());
    assert_eq!(
        dst.general_replica_destination(&s, &key, &p, 1).await?,
        ReplicaDestination::Missing
    );
    {
        let mut reader = src.general_replica_source(&s, &key, &p, 1).await?;
        let mut data = Vec::new();
        reader.read_to_end(&mut data)?;
        assert_eq!(data, b"abc");
        dst.put(&s, &key, &p, 1, caps(), data.as_slice(), |_| true)
            .await?;
    }
    assert_eq!(
        dst.general_replica_destination(&s, &key, &p, 1).await?,
        ReplicaDestination::AlreadyPresent
    );
    dst.retire(&s, &key, &p, 2, true).await?;
    assert!(matches!(
        dst.general_replica_destination(&s, &key, &p, 1).await,
        Err(Error::Stale)
    ));
    src.close().await?;
    dst.close().await?;
    Ok(())
}
#[tokio::test]
async fn general_class_cannot_select_models_or_manifests() -> Test {
    let a = support::private_cas_dir()?;
    let mut cas = SharedCas::initialize(a.path()).await?;
    let p = Payload {
        sha256: "a".repeat(64),
        bytes: 1,
    };
    for key in [
        RefKey {
            namespace: Namespace::Model,
            id: "a".repeat(64),
        },
        RefKey {
            namespace: Namespace::Artifact,
            id: format!("manifest-{}", "a".repeat(64)),
        },
    ] {
        assert!(matches!(
            cas.general_replica_destination(&scope(), &key, &p, 1).await,
            Err(Error::Scope)
        ));
    }
    for ns in [
        Namespace::Attachment,
        Namespace::Revision,
        Namespace::Artifact,
    ] {
        let key = RefKey {
            namespace: ns,
            id: "data".into(),
        };
        assert_eq!(
            cas.general_replica_destination(&scope(), &key, &p, 1)
                .await?,
            ReplicaDestination::Missing
        );
    }
    cas.close().await?;
    Ok(())
}
