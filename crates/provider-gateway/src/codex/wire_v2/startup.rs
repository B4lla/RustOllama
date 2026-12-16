//! Pinned projection of initialize/account/read/model/list replies.
//! No login, token extraction, account switching or inferred entitlement.
//! Host callbacks independently authenticate the selected profile, map the
//! native account/model and verify access, policy and effective configuration.
use super::{Pin, SOURCE_COMMIT, body, checked_id};
use crate::lifecycle::{
    Digest,
    process::{
        Error,
        bootstrap::{Decoded, Step},
    },
};
use crate::{Billing, Negotiated, codex};
use ai_domain::{EvidenceId, Support};
use serde::Deserialize;
use std::collections::HashSet;

const MAX_MODELS: usize = super::requests::MODEL_PAGE_LIMIT as usize;
const MAX_EFFORTS: usize = 32;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResponse {
    user_agent: String,
    codex_home: String,
    platform_family: String,
    platform_os: String,
}
impl InitializeResponse {
    pub fn user_agent(&self) -> &str {
        &self.user_agent
    }
    pub fn codex_home(&self) -> &str {
        &self.codex_home
    }
    pub fn platform_family(&self) -> &str {
        &self.platform_family
    }
    pub fn platform_os(&self) -> &str {
        &self.platform_os
    }
}
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Account {
    ApiKey,
    #[serde(rename_all = "camelCase")]
    Chatgpt {
        email: Option<String>,
        plan_type: String,
        workspace_name: Option<String>,
    },
    AmazonBedrock,
    Gcp,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountResponse {
    account: Option<Account>,
    user_id: Option<String>,
    requires_openai_auth: bool,
}
/// Borrowed only inside the trusted host; never log raw personal fields.
pub struct AccountView<'a> {
    pub user_id: &'a str,
    pub email: Option<&'a str>,
    pub plan_type: &'a str,
    pub workspace_name: Option<&'a str>,
}
pub struct AccountVerification {
    pub identity: Digest,
    pub billing: Billing,
    pub authenticated: bool,
    pub official_route_verified: bool,
    pub evidence: EvidenceId,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InputModality {
    Text,
    Image,
    Audio,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReasoningOption {
    reasoning_effort: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogModel {
    id: String,
    model: String,
    hidden: bool,
    supported_reasoning_efforts: Vec<ReasoningOption>,
    default_reasoning_effort: String,
    input_modalities: Vec<InputModality>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Catalog {
    data: Vec<CatalogModel>,
    next_cursor: Option<String>,
}

/// No description, display name, account metadata or service tiers exposed.
/// The selected ID and slug must both be resolved independently by host.
pub struct ModelView<'a> {
    pub id: &'a str,
    pub model: &'a str,
    pub efforts: Vec<&'a str>,
    pub default_effort: &'a str,
    pub modalities: &'a [InputModality],
}
pub struct ModelVerification {
    pub negotiated: Negotiated,
    pub entitlement_verified: bool,
    pub evidence: EvidenceId,
}
pub trait Host {
    fn verify_initialize(&mut self, server: &InitializeResponse, release: Digest) -> bool;
    fn verify_account(&mut self, account: AccountView<'_>) -> Result<AccountVerification, Error>;
    /// Exact provider ID and slug from an independently reviewed mapping of
    /// the internal ModelId, not from the untrusted model catalog.
    fn selected_wire_model(&mut self, expected: &Negotiated) -> Result<(String, String), Error>;
    fn verify_model(
        &mut self,
        model: ModelView<'_>,
        expected: &Negotiated,
    ) -> Result<ModelVerification, Error>;
}

pub struct Decoder {
    release: Digest,
    schema: Digest,
}
fn validate_string(s: &str) -> Result<(), Error> {
    checked_id(s).map(|_| ()).map_err(|_| Error::Review)
}
fn catalog_model<'a>(
    catalog: &'a Catalog,
    id: &str,
    slug: &str,
    expected: &Negotiated,
) -> Result<ModelView<'a>, Error> {
    validate_string(id)?;
    validate_string(slug)?;
    if catalog.next_cursor.is_some() || catalog.data.is_empty() || catalog.data.len() > MAX_MODELS {
        return Err(Error::Review);
    }
    let mut ids = HashSet::new();
    let mut selected = None;
    for m in &catalog.data {
        validate_string(&m.id)?;
        validate_string(&m.model)?;
        if !ids.insert(m.id.as_str()) {
            return Err(Error::Review);
        }
        if m.id == id && m.model == slug {
            if selected.is_some() || m.hidden {
                return Err(Error::Review);
            }
            selected = Some(m);
        }
    }
    let m = selected.ok_or(Error::Review)?;
    let mut efforts = HashSet::new();
    if m.supported_reasoning_efforts.len() > MAX_EFFORTS {
        return Err(Error::Limit);
    }
    validate_string(&m.default_reasoning_effort)?;
    for item in &m.supported_reasoning_efforts {
        validate_string(&item.reasoning_effort)?;
        if !efforts.insert(item.reasoning_effort.as_str()) {
            return Err(Error::Review);
        }
    }
    if !efforts.is_empty() && !efforts.contains(m.default_reasoning_effort.as_str()) {
        return Err(Error::Review);
    }
    let modalities: HashSet<_> = m.input_modalities.iter().copied().collect();
    if modalities.len() != m.input_modalities.len()
        || !modalities.contains(&InputModality::Text)
        || (expected.capabilities.image == Support::Supported
            && !modalities.contains(&InputModality::Image))
        || (expected.capabilities.reasoning_levels == Support::Supported && efforts.is_empty())
    {
        return Err(Error::Review);
    }
    Ok(ModelView {
        id: &m.id,
        model: &m.model,
        efforts: m
            .supported_reasoning_efforts
            .iter()
            .map(|e| e.reasoning_effort.as_str())
            .collect(),
        default_effort: &m.default_reasoning_effort,
        modalities: &m.input_modalities,
    })
}

impl Decoder {
    pub fn new(pin: Pin, expected_release: Digest, verified_schema: Digest) -> Result<Self, Error> {
        if pin.source_commit != SOURCE_COMMIT
            || !pin.schema_verified
            || pin.release != expected_release
            || expected_release == [0; 32]
            || verified_schema == [0; 32]
        {
            return Err(Error::Review);
        }
        Ok(Self {
            release: expected_release,
            schema: verified_schema,
        })
    }
    pub fn release(&self) -> Digest {
        self.release
    }
    pub fn schema(&self) -> Digest {
        self.schema
    }
    pub fn decode(
        &mut self,
        step: Step,
        line: &str,
        schema: Digest,
        expected: &Negotiated,
        host: &mut impl Host,
    ) -> Result<Decoded, Error> {
        if schema != self.schema
            || !matches!(
                codex::classify_line(line.as_bytes()),
                Ok(codex::Incoming::Success(_))
            )
        {
            return Err(Error::Review);
        }
        match step {
            Step::Initialize => {
                let v: InitializeResponse = body(line, false).map_err(|_| Error::Review)?;
                validate_string(&v.user_agent)?;
                validate_string(&v.platform_family)?;
                validate_string(&v.platform_os)?;
                // Paths may be long and platform-specific; the host checks
                // canonical path equivalence against the launched profile.
                if v.codex_home.is_empty()
                    || v.codex_home.len() > 4096
                    || v.codex_home.contains('\0')
                    || !host.verify_initialize(&v, self.release)
                {
                    return Err(Error::Review);
                }
                Ok(Decoded::Initialized)
            }
            Step::Account => {
                let v: AccountResponse = body(line, false).map_err(|_| Error::Review)?;
                let Some(Account::Chatgpt {
                    email,
                    plan_type,
                    workspace_name,
                }) = v.account
                else {
                    return Err(Error::Review);
                };
                // Missing user ID is not a license to hash email or infer an
                // identity from the profile path or account label.
                let user = v.user_id.as_deref().ok_or(Error::Review)?;
                validate_string(user)?;
                validate_string(&plan_type)?;
                if !v.requires_openai_auth || plan_type == "unknown" {
                    return Err(Error::Review);
                }
                let a = host.verify_account(AccountView {
                    user_id: user,
                    email: email.as_deref(),
                    plan_type: &plan_type,
                    workspace_name: workspace_name.as_deref(),
                })?;
                if a.identity == [0; 32]
                    || a.billing != Billing::Subscription
                    || !a.authenticated
                    || !a.official_route_verified
                {
                    return Err(Error::Review);
                }
                Ok(Decoded::Account {
                    native_identity: a.identity,
                    billing: a.billing,
                    authenticated: a.authenticated,
                    official_route_verified: a.official_route_verified,
                    evidence: a.evidence,
                })
            }
            Step::Models => {
                let v: Catalog = body(line, false).map_err(|_| Error::Review)?;
                let (id, slug) = host.selected_wire_model(expected)?;
                let model = catalog_model(&v, &id, &slug, expected)?;
                let evidence = host.verify_model(model, expected)?;
                if &evidence.negotiated != expected || !evidence.entitlement_verified {
                    return Err(Error::Review);
                }
                Ok(Decoded::Models {
                    negotiated: evidence.negotiated,
                    selected_model_listed: true,
                    entitlement_verified: true,
                    evidence: evidence.evidence,
                })
            }
        }
    }
}
#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::{AccountId, AccountKey, Capabilities, ModelId, NegotiationId, ProviderId};
    use ai_domain::{OwnerId, Version};

    fn expected() -> Negotiated {
        Negotiated {
            account: AccountKey {
                owner: OwnerId::parse("owner").unwrap(),
                provider: ProviderId::parse("codex").unwrap(),
                account: AccountId::parse("account").unwrap(),
            },
            model: ModelId::parse("model").unwrap(),
            revision: NegotiationId::parse("revision").unwrap(),
            contract: Version::V1,
            valid_until_ms: 100,
            capabilities: Capabilities {
                agent: Support::Supported,
                image: Support::Supported,
                reasoning_levels: Support::Supported,
                ..Capabilities::default()
            },
            efforts: vec![],
        }
    }
    fn decoder() -> Decoder {
        Decoder::new(
            Pin {
                source_commit: SOURCE_COMMIT.into(),
                release: [1; 32],
                schema_verified: true,
            },
            [1; 32],
            [2; 32],
        )
        .unwrap()
    }
    struct Fake {
        entitlement: bool,
        identity_calls: usize,
        model_calls: usize,
    }
    impl Host for Fake {
        fn verify_initialize(&mut self, server: &InitializeResponse, release: Digest) -> bool {
            server.codex_home() == "/profile" && release == [1; 32]
        }
        fn verify_account(
            &mut self,
            account: AccountView<'_>,
        ) -> Result<AccountVerification, Error> {
            self.identity_calls += 1;
            Ok(AccountVerification {
                identity: [3; 32],
                billing: Billing::Subscription,
                authenticated: account.user_id == "expected",
                official_route_verified: true,
                evidence: EvidenceId::parse("account-evidence").unwrap(),
            })
        }
        fn selected_wire_model(&mut self, _: &Negotiated) -> Result<(String, String), Error> {
            Ok(("id".into(), "slug".into()))
        }
        fn verify_model(
            &mut self,
            _: ModelView<'_>,
            expected: &Negotiated,
        ) -> Result<ModelVerification, Error> {
            self.model_calls += 1;
            Ok(ModelVerification {
                negotiated: expected.clone(),
                entitlement_verified: self.entitlement,
                evidence: EvidenceId::parse("model-evidence").unwrap(),
            })
        }
    }
    fn host() -> Fake {
        Fake {
            entitlement: true,
            identity_calls: 0,
            model_calls: 0,
        }
    }
    const ACCOUNT: &str = r#"{"id":2,"result":{"account":{"type":"chatgpt","email":null,"planType":"plus","workspaceName":null},"userId":"expected","requiresOpenaiAuth":true}}"#;
    const CATALOG: &str = r#"{"id":3,"result":{"data":[{"id":"id","model":"slug","hidden":false,"supportedReasoningEfforts":[{"reasoningEffort":"medium","description":""}],"defaultReasoningEffort":"medium","inputModalities":["text","image"]}],"nextCursor":null}}"#;
    #[test]
    fn init_requires_exact_schema_and_profile_review() {
        let mut d = decoder();
        let mut h = host();
        let n = expected();
        let line = r#"{"id":1,"result":{"userAgent":"codex","codexHome":"/profile","platformFamily":"unix","platformOs":"linux"}}"#;
        assert!(matches!(
            d.decode(Step::Initialize, line, [2; 32], &n, &mut h),
            Ok(Decoded::Initialized)
        ));
        assert!(
            d.decode(Step::Initialize, line, [4; 32], &n, &mut h)
                .is_err()
        );
        assert!(
            d.decode(
                Step::Initialize,
                &line.replace("/profile", "/wrong"),
                [2; 32],
                &n,
                &mut h
            )
            .is_err()
        );
    }
    #[test]
    fn subscription_identity_needs_independent_proof() {
        let mut d = decoder();
        let mut h = host();
        let n = expected();
        assert!(
            matches!(d.decode(Step::Account, ACCOUNT, [2;32], &n, &mut h),
            Ok(Decoded::Account { native_identity, .. }) if native_identity == [3;32])
        );
        assert!(
            d.decode(
                Step::Account,
                &ACCOUNT.replace("\"expected\"", "\"wrong\""),
                [2; 32],
                &n,
                &mut h
            )
            .is_err()
        );
        assert_eq!(h.identity_calls, 2);
        assert!(
            d.decode(
                Step::Account,
                &ACCOUNT.replace("\"expected\"", "null"),
                [2; 32],
                &n,
                &mut h
            )
            .is_err()
        );
        assert!(
            d.decode(
                Step::Account,
                &ACCOUNT.replace("chatgpt", "apiKey"),
                [2; 32],
                &n,
                &mut h
            )
            .is_err()
        );
        assert_eq!(h.identity_calls, 2);
    }
    #[test]
    fn complete_catalog_is_not_entitlement() {
        let mut d = decoder();
        let mut h = host();
        let n = expected();
        assert!(matches!(
            d.decode(Step::Models, CATALOG, [2; 32], &n, &mut h),
            Ok(Decoded::Models { .. })
        ));
        h.entitlement = false;
        assert!(
            d.decode(Step::Models, CATALOG, [2; 32], &n, &mut h)
                .is_err()
        );
        assert_eq!(h.model_calls, 2);
        assert!(
            d.decode(
                Step::Models,
                &CATALOG.replace("\"nextCursor\":null", "\"nextCursor\":\"next\""),
                [2; 32],
                &n,
                &mut h
            )
            .is_err()
        );
        assert!(
            d.decode(
                Step::Models,
                &CATALOG.replace("\"hidden\":false", "\"hidden\":true"),
                [2; 32],
                &n,
                &mut h
            )
            .is_err()
        );
        assert_eq!(h.model_calls, 2);
    }
    #[test]
    fn model_id_slug_and_supported_modalities_are_exact() {
        let mut d = decoder();
        let mut h = host();
        let n = expected();
        for bad in [
            CATALOG.replace("\"slug\"", "\"other\""),
            CATALOG.replace(",\"image\"", ""),
            CATALOG.replace("\"text\",\"image\"", "\"text\",\"text\""),
            CATALOG.replace(
                "\"defaultReasoningEffort\":\"medium\"",
                "\"defaultReasoningEffort\":\"high\"",
            ),
        ] {
            assert!(d.decode(Step::Models, &bad, [2; 32], &n, &mut h).is_err());
        }
        assert_eq!(h.model_calls, 0);
    }
}
