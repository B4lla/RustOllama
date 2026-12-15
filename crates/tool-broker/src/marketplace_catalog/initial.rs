//! Documented provider setup hints, separate from publisher evidence.
//! No authentication, license inference, grants, client registration or
//! provider availability claim. Never convert these hints into live trust.
use super::{Channel, Entry, Error, Hash, Key, Origin, Risk, entry_digest, field};
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Profile {
    pub id: &'static str,
    pub name: &'static str,
    pub endpoint: &'static str,
    pub documentation: &'static str,
    pub setup: &'static str,
    pub native_setup_blocker: Option<&'static str>,
    pub durable_broker_route: bool,
}
pub const PROFILES: [Profile; 5] = [
    Profile {
        id: "vercel",
        name: "Vercel",
        endpoint: "https://mcp.vercel.com",
        documentation: "https://vercel.com/docs/agent-resources/vercel-mcp",
        setup: "OAuth; reviewed client or published client identity document required; choose minimal team permissions",
        native_setup_blocker: Some(
            "Client identity admission must be verified; no CIMD publishing or client registration implemented",
        ),
        durable_broker_route: true,
    },
    Profile {
        id: "stripe",
        name: "Stripe",
        endpoint: "https://mcp.stripe.com",
        documentation: "https://docs.stripe.com/mcp",
        setup: "OAuth or agent API key; select sandbox and least privilege; no automatic API key fallback",
        native_setup_blocker: None,
        durable_broker_route: true,
    },
    Profile {
        id: "neon",
        name: "Neon",
        endpoint: "https://mcp.neon.tech/mcp",
        documentation: "https://neon.com/docs/ai/neon-mcp-server",
        setup: "OAuth or API key; select read-only consent, role and minimum resource access; URL query options not supported by this adapter",
        native_setup_blocker: None,
        durable_broker_route: true,
    },
    Profile {
        id: "clerk",
        name: "Clerk",
        endpoint: "https://mcp.clerk.com/mcp",
        documentation: "https://clerk.com/docs/guides/ai/mcp/clerk-mcp-server",
        setup: "OAuth and Streamable HTTP; select minimal workspace permissions",
        native_setup_blocker: Some(
            "No durable typed credential authority for Clerk in current F18 adapter",
        ),
        durable_broker_route: false,
    },
    Profile {
        id: "supabase",
        name: "Supabase",
        endpoint: "https://mcp.supabase.com/mcp",
        documentation: "https://supabase.com/docs/guides/ai-tools/mcp",
        setup: "OAuth; project_ref and read_only controls recommended for development projects",
        native_setup_blocker: Some(
            "Project-scoped read-only query parameters require an exact resource URL contract; no unscoped fallback",
        ),
        durable_broker_route: false,
    },
];
pub fn profile(id: &str) -> Option<&'static Profile> {
    PROFILES.iter().find(|p| p.id == id)
}
/// Metadata proposal for display and independent review only. The digest
/// describes this local configuration, NOT a provider artifact or signature.
/// The profile's blocker cannot be cleared by creating this draft.
pub fn draft(id: &str) -> Result<Entry, Error> {
    let p = profile(id).ok_or(Error::Missing)?;
    let mut h = Sha256::new();
    h.update(b"f17-initial-provider-config-v1");
    for s in [
        p.id,
        p.name,
        p.endpoint,
        p.documentation,
        p.setup,
        p.native_setup_blocker.unwrap_or(""),
    ] {
        field(&mut h, s.as_bytes());
    }
    h.update([u8::from(p.durable_broker_route)]);
    let entry = Entry {
        key: Key {
            id: p.id.into(),
            version: "config-v1".into(),
        },
        publisher: p.name.into(),
        license: "Unknown".into(),
        source: Origin::Curated,
        homepage: Some(p.documentation.into()),
        endpoint: Some(p.endpoint.into()),
        channel: Channel::RemoteHttp,
        risk: Risk::Unknown,
        protocol: "mcp".into(),
        artifact_sha256: None,
        manifest_sha256: h.finalize().into(),
        capabilities: Vec::new(),
    };
    entry_digest(&entry)?;
    Ok(entry)
}
/// New content-addressed draft for the canonical installation path.
/// Legacy config-v1 remains readable for display; never rewrite it in place.
pub fn canonical_draft(id: &str) -> Result<Entry, Error> {
    let mut entry = draft(id)?;
    entry.key.version = "config-v2".into();
    entry.manifest_sha256 = [0; 32];
    super::remote_manifest::seal(entry)
}
pub fn matches_canonical(entry: &Entry) -> Result<Hash, Error> {
    if canonical_draft(&entry.key.id)? != *entry {
        return Err(Error::Stale);
    }
    entry_digest(entry)
}
/// Check that a reviewed installed entry has the exact seed resource and
/// configuration digest, before handing it to provider-specific setup.
pub fn matches(entry: &Entry) -> Result<Hash, Error> {
    let expected = draft(&entry.key.id)?;
    if &expected != entry {
        return Err(Error::Stale);
    }
    entry_digest(entry)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_seed_configuration_and_no_implicit_trust() {
        let ids: Vec<_> = PROFILES.iter().map(|p| p.id).collect();
        assert_eq!(ids, crate::connectors::INITIAL_CATALOG);
        for p in PROFILES {
            let entry = draft(p.id).unwrap();
            assert_eq!(entry.endpoint.as_deref(), Some(p.endpoint));
            assert!(entry.capabilities.is_empty());
            assert!(entry.artifact_sha256.is_none());
            assert!(matches(&entry).is_ok());
            let mut changed = entry;
            changed.endpoint = Some("https://example.com/mcp".into());
            assert_eq!(matches(&changed), Err(Error::Stale));
        }
        assert!(profile("supabase").is_some_and(|p| p.native_setup_blocker.is_some()));
        assert!(draft("unknown").is_err());
    }
}
