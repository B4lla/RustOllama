#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_context_engine::retrieval::{Label, SourceRef, content_hash};
use ai_context_engine::{Scope, attachment_lifecycle as a};
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
fn scope(n: &str) -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: ConversationId::parse(n).unwrap(),
    }
}
fn source(t: &str) -> SourceRef {
    SourceRef {
        label: Label::parse("a.txt").unwrap(),
        hash: content_hash(t.as_bytes()),
    }
}
fn cleanup() -> a::Cleanup {
    a::Cleanup {
        index_removed: true,
        context_detached: true,
        cas_reference_released: true,
        evidence: [1; 32],
    }
}
#[test]
fn revoke_denies_reads_before_cleanup_and_prevents_resurrection() {
    let s = scope("chat");
    let mut x = a::Registry::new(s.clone(), 4).unwrap();
    let r = source("old");
    assert_eq!(x.register(&s, 0, r.clone(), true), Ok(1));
    let lease = x.lease(&s, &r).unwrap();
    let w = x.revoke(&s, 1, &r).unwrap();
    assert_eq!(x.validate(&s, &lease), Err(a::Error::Denied));
    assert_eq!(x.pending(&s).unwrap(), vec![w.clone()]);
    assert_eq!(
        x.acknowledge(
            &s,
            2,
            &w,
            a::Cleanup {
                context_detached: false,
                ..cleanup()
            }
        ),
        Err(a::Error::Pending)
    );
    assert_eq!(
        x.register(&s, 2, source("new"), true),
        Err(a::Error::Pending)
    );
    assert_eq!(x.acknowledge(&s, 2, &w, cleanup()), Ok(3));
    assert_eq!(x.register(&s, 3, r, true), Err(a::Error::Denied));
    assert_eq!(x.register(&s, 3, source("new"), true), Ok(4));
    assert_eq!(x.state(&s, &w), Err(a::Error::Stale));
}
#[test]
fn cross_scope_stale_epoch_and_capacity_rejected() {
    let s = scope("chat");
    let other = scope("other");
    let mut x = a::Registry::new(s.clone(), 1).unwrap();
    let r = source("a");
    assert_eq!(
        x.register(&other, 0, r.clone(), true),
        Err(a::Error::Denied)
    );
    assert_eq!(x.register(&s, 0, r.clone(), false), Err(a::Error::Denied));
    x.register(&s, 0, r.clone(), true).unwrap();
    assert_eq!(x.revoke(&s, 0, &r).err(), Some(a::Error::Stale));
    let lease = x.lease(&s, &r).unwrap();
    assert_eq!(x.validate(&other, &lease), Err(a::Error::Denied));
    let other_source = SourceRef {
        label: Label::parse("b.txt").unwrap(),
        hash: [2; 32],
    };
    assert_eq!(
        x.register(&s, 1, other_source, true),
        Err(a::Error::Capacity)
    );
}
#[cfg(feature = "fts-lab")]
#[tokio::test]
async fn withdrawn_cache_is_idempotent_and_does_not_restore_read_access() {
    use ai_context_engine::{
        persistent_retrieval as p,
        retrieval::{Admission, Chunking, Limits},
    };
    use sqlx::{Connection, SqliteConnection};
    let s = scope("chat");
    let r = source("old");
    let mut reg = a::Registry::new(s.clone(), 4).unwrap();
    reg.register(&s, 0, r.clone(), true).unwrap();
    let mut i = p::IndexDb::create(
        SqliteConnection::connect("sqlite::memory:").await.unwrap(),
        s.clone(),
        Limits {
            source_bytes: 128,
            index_bytes: 512,
            chunk_bytes: 64,
            chunk_lines: 2,
            sources: 8,
            chunks: 16,
        },
    )
    .await
    .unwrap();
    let reference = p::Reference::direct(r.clone());
    let g = p::Grant {
        scope: &s,
        reference: &reference,
        admission: Admission::ApprovedLocalText,
    };
    i.replace(&g, 0, None, "old", Chunking::WholeLines, || false)
        .await
        .unwrap();
    let ticket = reg.revoke(&s, 1, &r).unwrap();
    assert_eq!(i.cleanup_withdrawal(&s, 1, &reg, &ticket).await, Ok((2, 1)));
    assert_eq!(i.cleanup_withdrawal(&s, 2, &reg, &ticket).await, Ok((2, 0)));
    assert_eq!(reg.lease(&s, &r).err(), Some(a::Error::Denied));
}
#[cfg(feature = "export-lab")]
mod export_tests {
    use super::*;
    use ai_context_engine::{
        attachment_context as c, attachment_export as e, document_attachments as d,
    };
    use ai_domain::{EvidenceId, Support, Version};
    use ai_provider_gateway as pg;
    use ai_tool_broker as b;
    fn provider(s: &Scope) -> (pg::Binding, pg::AccountSnapshot, pg::Negotiated) {
        let ps = pg::Scope {
            owner: s.owner.clone(),
            workspace: s.workspace.clone(),
            project: s.project.clone(),
            conversation: s.conversation.clone(),
        };
        let key = pg::AccountKey {
            owner: s.owner.clone(),
            provider: pg::ProviderId::parse("provider").unwrap(),
            account: pg::AccountId::parse("account").unwrap(),
        };
        let model = pg::ModelId::parse("model").unwrap();
        let profile = pg::AccountSnapshot {
            key: key.clone(),
            scope: ps.clone(),
            state: pg::AccountState::Active,
            billing: pg::Billing::Subscription,
            valid_until_ms: 10000,
        };
        let negotiated = pg::Negotiated {
            account: key.clone(),
            model: model.clone(),
            revision: pg::NegotiationId::parse("rev").unwrap(),
            contract: Version::V1,
            valid_until_ms: 10000,
            capabilities: pg::Capabilities {
                chat: Support::Supported,
                ..pg::Capabilities::default()
            },
            efforts: vec![],
        };
        let binding = pg::Binding::admit(
            pg::Selection {
                scope: ps,
                account: key,
                model,
                mode: pg::Mode::Inference,
                effort: None,
            },
            &profile,
            &negotiated,
            1,
        )
        .unwrap();
        (binding, profile, negotiated)
    }
    #[test]
    fn exact_export_requires_separate_ask_review_and_live_authority() {
        let s = scope("chat");
        let raw = b"%PDF-1.7 fixture";
        let r = SourceRef {
            label: Label::parse("a.pdf").unwrap(),
            hash: content_hash(raw),
        };
        let g = d::Grant {
            scope: &s,
            revision: 1,
            source: &r,
            admission: d::AdmissionState::ApprovedLocal,
        };
        let mut doc = d::Document::new(
            &s,
            1,
            &r,
            &g,
            d::Media::Pdf,
            raw,
            d::Limits {
                original_bytes: 128,
                page_bytes: 64,
                aggregate_bytes: 64,
                pages: 1,
            },
        )
        .unwrap();
        doc.import(
            &g,
            d::Location::Page(1),
            d::Extractor {
                executable_hash: [1; 32],
                configuration_hash: [2; 32],
                method: d::Method::Ocr,
            },
            r.hash,
            b"hello",
        )
        .unwrap();
        let fragment = c::document(
            &doc,
            &g,
            d::Location::Page(1),
            0..5,
            64,
            EvidenceId::parse("review").unwrap(),
        )
        .unwrap();
        let mut reg = a::Registry::new(s.clone(), 4).unwrap();
        reg.register(&s, 0, r.clone(), true).unwrap();
        let lease = reg.lease(&s, &r).unwrap();
        let (binding, profile, negotiated) = provider(&s);
        let dest = e::Destination {
            endpoint: [4; 32],
            transport: [5; 32],
        };
        let prepare = || {
            e::Plan::prepare(
                &fragment,
                &reg,
                &lease,
                &binding,
                &profile,
                &negotiated,
                dest.clone(),
                [6; 32],
                1,
                64,
                true,
            )
            .unwrap()
        };
        let p = prepare();
        let request = p.request().clone();
        let policy = |decision| {
            b::Policy::new(vec![b::Rule {
                scope: request.scope.clone(),
                action: b::Action::Network,
                decision,
                fingerprint: Some(request.fingerprint),
            }])
        };
        assert_eq!(
            p.approve(&policy(b::Decision::Allow), 1, 100, true).err(),
            Some(e::Error::Denied)
        );
        let ask = policy(b::Decision::Ask);
        assert_eq!(p.approve(&ask, 1, 100, false).err(), Some(e::Error::Denied));
        let review = p.approve(&ask, 1, 100, true).unwrap();
        assert_eq!(
            p.authorize(
                review,
                &reg,
                &lease,
                &fragment,
                &binding,
                &profile,
                &negotiated,
                &dest,
                &ask,
                2,
                true,
                false
            )
            .err(),
            Some(e::Error::Denied)
        );
        let p = prepare();
        let review = p.approve(&ask, 1, 100, true).unwrap();
        assert_eq!(
            p.authorize(
                review,
                &reg,
                &lease,
                &fragment,
                &binding,
                &profile,
                &negotiated,
                &e::Destination {
                    endpoint: [8; 32],
                    ..dest.clone()
                },
                &ask,
                2,
                true,
                true
            )
            .err(),
            Some(e::Error::Stale)
        );
        let p = prepare();
        let review = p.approve(&ask, 1, 100, true).unwrap();
        let permit = p
            .authorize(
                review,
                &reg,
                &lease,
                &fragment,
                &binding,
                &profile,
                &negotiated,
                &dest,
                &ask,
                2,
                true,
                true,
            )
            .unwrap();
        assert_eq!(permit.into_payload().0, b"hello");
        let p = prepare();
        let review = p.approve(&ask, 1, 100, true).unwrap();
        reg.revoke(&s, 1, &r).unwrap();
        assert_eq!(
            p.authorize(
                review,
                &reg,
                &lease,
                &fragment,
                &binding,
                &profile,
                &negotiated,
                &dest,
                &ask,
                2,
                true,
                true
            )
            .err(),
            Some(e::Error::Denied)
        );
    }
}
