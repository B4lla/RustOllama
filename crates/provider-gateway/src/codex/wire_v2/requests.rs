//! Narrow serialization of the pinned v2 protocol. No arbitrary JSON
//! overrides, custom providers, API keys, service tiers or permissions.
//! These builders are NOT authorization: callers must use the lease,
//! verified native mapping and reviewed effective thread configuration.
use super::{Error, checked_id};
use serde::Serialize;
use serde_json::{Map, Value};

pub const MAX_TEXT_BYTES: usize = 64 * 1024;
pub const MODEL_PAGE_LIMIT: u16 = 100;
fn map<T: Serialize>(value: T) -> Result<Map<String, Value>, Error> {
    match serde_json::to_value(value).map_err(|_| Error::Decode)? {
        Value::Object(object) => Ok(object),
        _ => Err(Error::Decode),
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ClientInfo<'a> {
    name: &'static str,
    title: &'static str,
    version: &'a str,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Capabilities {
    experimental_api: bool,
    request_attestation: bool,
    explicit_gateway_oauth: bool,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Initialize<'a> {
    client_info: ClientInfo<'a>,
    capabilities: Capabilities,
}
pub fn initialize(version: &str) -> Result<Map<String, Value>, Error> {
    checked_id(version)?;
    map(Initialize {
        client_info: ClientInfo {
            name: "rust-ai",
            title: "Rust AI",
            version,
        },
        capabilities: Capabilities {
            experimental_api: false,
            request_attestation: false,
            explicit_gateway_oauth: true,
        },
    })
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AccountRead {
    refresh_token: bool,
}
pub fn account_read() -> Result<Map<String, Value>, Error> {
    map(AccountRead {
        refresh_token: false,
    })
}
/// Read only the reviewed loaded thread's provider. No reserve fallback.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RateLimits<'a> {
    thread_id: &'a str,
    exclude_reset_credit_details: bool,
    supports_luna_reserve: bool,
}
pub fn rate_limits(thread_id: &str) -> Result<Map<String, Value>, Error> {
    checked_id(thread_id)?;
    map(RateLimits {
        thread_id,
        exclude_reset_credit_details: true,
        supports_luna_reserve: false,
    })
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ModelList {
    limit: u16,
    include_hidden: bool,
}
pub fn model_list() -> Result<Map<String, Value>, Error> {
    map(ModelList {
        limit: MODEL_PAGE_LIMIT,
        include_hidden: false,
    })
}

/// Only literal text; no file, image, skill, plugin or tool grants.
/// Never add alternate history, cwd, provider or tier overrides here.
#[derive(Serialize)]
struct TextInput<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    text: &'a str,
    text_elements: [(); 0],
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StartText<'a> {
    thread_id: &'a str,
    input: [TextInput<'a>; 1],
}
/// Shared preflight for an exact reviewed text payload. No RPC or grant.
pub fn validate_text(text: &str) -> Result<(), Error> {
    if text.trim().is_empty() || text.contains('\0') {
        return Err(Error::Decode);
    }
    if text.len() > MAX_TEXT_BYTES {
        return Err(Error::Limit);
    }
    Ok(())
}
pub fn start_text(thread_id: &str, text: &str) -> Result<Map<String, Value>, Error> {
    checked_id(thread_id)?;
    validate_text(text)?;
    map(StartText {
        thread_id,
        input: [TextInput {
            kind: "text",
            text,
            text_elements: [],
        }],
    })
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Interrupt<'a> {
    thread_id: &'a str,
    turn_id: &'a str,
}
pub fn interrupt(thread_id: &str, turn_id: &str) -> Result<Map<String, Value>, Error> {
    checked_id(thread_id)?;
    checked_id(turn_id)?;
    map(Interrupt { thread_id, turn_id })
}
#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    #[test]
    fn bootstrap_params_do_not_enable_experimental_or_refresh() {
        let v = initialize("0.0.51").unwrap();
        assert_eq!(v["clientInfo"]["name"], "rust-ai");
        assert_eq!(v["capabilities"]["experimentalApi"], false);
        assert_eq!(v["capabilities"]["requestAttestation"], false);
        assert_eq!(v["capabilities"]["explicitGatewayOauth"], true);
        let a = account_read().unwrap();
        assert_eq!(a["refreshToken"], false);
        let m = model_list().unwrap();
        assert_eq!(m["includeHidden"], false);
        assert!(!m.contains_key("modelProvider"));
        assert!(!m.contains_key("cursor"));
    }
    #[test]
    fn quota_read_has_no_reserve_fallback() {
        let v = rate_limits("native-thread").unwrap();
        assert_eq!(v["threadId"], "native-thread");
        assert_eq!(v["excludeResetCreditDetails"], true);
        assert_eq!(v["supportsLunaReserve"], false);
        assert_eq!(v.len(), 3);
        assert!(rate_limits("").is_err());
    }
    #[test]
    fn literal_text_is_escaped_without_granting_extra_parameters() {
        let p = start_text("thread", "{\"model\":\"other\"}").unwrap();
        assert_eq!(p["input"][0]["type"], "text");
        assert_eq!(p["input"][0]["text"], "{\"model\":\"other\"}");
        assert_eq!(p["input"][0]["text_elements"], serde_json::json!([]));
        assert_eq!(p.len(), 2);
        assert!(start_text("", "a").is_err());
        assert!(start_text("thread", " ").is_err());
        assert_eq!(
            start_text("thread", &"x".repeat(MAX_TEXT_BYTES + 1)),
            Err(Error::Limit)
        );
    }
    #[test]
    fn interrupt_has_only_exact_native_references() {
        let p = interrupt("thread", "turn").unwrap();
        assert_eq!(p["threadId"], "thread");
        assert_eq!(p["turnId"], "turn");
        assert_eq!(p.len(), 2);
        assert!(interrupt("thread", "bad\nid").is_err());
    }
}
