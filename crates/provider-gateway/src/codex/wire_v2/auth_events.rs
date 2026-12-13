//! Redacted account/turn interruption projection for the pinned v2 schema.
//! Provider notifications never prove identity, revocation or billing state.
//! The principal owns the fresh credential/registry/broker review and durable
//! fence; this module exposes only bounded metadata, not provider error text.
use super::{Host, body, checked_id};
use crate::{
    ThreadBinding,
    codex::{ConnectionId, Incoming, Method},
    lifecycle::{
        Digest, Lease,
        dispatch::transport::{Decoded, Error},
    },
};
use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    AccountChanged,
    Unauthorized,
    RateLimited,
    UsageLimit,
    BudgetLimit,
    HostReviewLost,
    LeaseInvalid,
}

/// Exact current lease/connection/profile context for the independent
/// principal review. Not a grant, no tokens and no provider-supplied identity.
pub struct ActiveReview<'a> {
    pub lease: &'a Lease,
    pub connection: &'a ConnectionId,
    pub thread: &'a ThreadBinding,
    pub identity: Digest,
    pub profile: Digest,
    pub release: Digest,
    pub policy: Digest,
    pub now_ms: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Updated {
    auth_mode: Option<String>,
    plan_type: Option<String>,
    reason: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TurnError {
    message: serde::de::IgnoredAny,
    codex_error_info: Option<Value>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Notice {
    thread_id: String,
    turn_id: String,
    error: TurnError,
    will_retry: bool,
}
#[derive(Deserialize)]
struct TerminalTurn {
    id: String,
    error: Option<TurnError>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Terminal {
    thread_id: String,
    turn: TerminalTurn,
}

/// Only documented machine-readable codes and the HTTP status fields of
/// known variants. No message scraping, no generic JSON-RPC code inference.
fn fault(value: &Value) -> Option<Fault> {
    match value.as_str() {
        Some("unauthorized") => return Some(Fault::Unauthorized),
        Some("rateLimitExceeded") => return Some(Fault::RateLimited),
        Some("usageLimitExceeded") => return Some(Fault::UsageLimit),
        Some(
            "sessionBudgetExceeded"
            | "apiKeySpendLimitExceeded"
            | "projectSpendLimitExceeded"
            | "organizationSpendLimitExceeded",
        ) => return Some(Fault::BudgetLimit),
        _ => {}
    }
    let object = value.as_object()?;
    if object.len() != 1 {
        return None;
    }
    for key in [
        "httpConnectionFailed",
        "responseStreamConnectionFailed",
        "responseStreamDisconnected",
        "responseTooManyFailedAttempts",
    ] {
        if let Some(detail) = object.get(key) {
            let detail = detail.as_object()?;
            if detail.len() != 1 {
                return None;
            }
            return match detail.get("httpStatusCode")?.as_u64()? {
                401 => Some(Fault::Unauthorized),
                429 => Some(Fault::RateLimited),
                _ => None,
            };
        }
    }
    None
}
fn from_error(error: &TurnError) -> Option<Fault> {
    let _ = &error.message;
    fault(error.codex_error_info.as_ref()?)
}

pub(super) fn decode(
    incoming: Incoming,
    line: &str,
    host: &mut impl Host,
) -> Result<Option<Decoded>, Error> {
    let (thread, turn, fault) = match incoming {
        Incoming::Notification(Method::AccountUpdated) => {
            let notice: Updated = body(line, true)?;
            let _ = (notice.auth_mode, notice.plan_type, notice.reason);
            // Even workspaceRoutingReady is a snapshot, not proof of the
            // same authenticated owner/config. Stop this lease conservatively.
            return Ok(Some(Decoded::AccountFault(Fault::AccountChanged)));
        }
        Incoming::Notification(Method::ProviderError) => {
            let notice: Notice = body(line, true)?;
            // Never authorize a retry from willRetry. Unknown provider
            // errors are still fail-closed in the outer decoder.
            let _ = notice.will_retry;
            let fault = from_error(&notice.error).ok_or(Error::Unsupported)?;
            (notice.thread_id, notice.turn_id, fault)
        }
        Incoming::Notification(Method::TurnCompleted) => {
            let notice: Terminal = body(line, true)?;
            let Some(fault) = notice.turn.error.as_ref().and_then(from_error) else {
                return Ok(None);
            };
            (notice.thread_id, notice.turn.id, fault)
        }
        _ => return Ok(None),
    };
    Ok(Some(Decoded::TurnFault {
        thread: host.thread(checked_id(&thread)?)?,
        turn: host.turn(checked_id(&turn)?)?,
        fault,
    }))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use serde_json::json;
    #[test]
    fn exact_machine_codes_never_conflate_usage_rate_or_budget() {
        for (code, expected) in [
            ("unauthorized", Fault::Unauthorized),
            ("rateLimitExceeded", Fault::RateLimited),
            ("usageLimitExceeded", Fault::UsageLimit),
            ("apiKeySpendLimitExceeded", Fault::BudgetLimit),
        ] {
            assert_eq!(fault(&json!(code)), Some(expected));
        }
        assert_eq!(fault(&json!("401 Unauthorized")), None);
        assert_eq!(fault(&json!("other")), None);
        assert_eq!(fault(&json!({"httpStatusCode":401})), None);
    }
    #[test]
    fn http_code_only_from_documented_variant() {
        assert_eq!(
            fault(&json!({"responseStreamDisconnected":{"httpStatusCode":401}})),
            Some(Fault::Unauthorized)
        );
        assert_eq!(
            fault(&json!({"httpConnectionFailed":{"httpStatusCode":429}})),
            Some(Fault::RateLimited)
        );
        assert_eq!(
            fault(&json!({"responseStreamDisconnected":{"httpStatusCode":403}})),
            None
        );
        assert_eq!(fault(&json!({"newVariant":{"httpStatusCode":401}})), None);
        assert_eq!(
            fault(&json!({"httpConnectionFailed":{"httpStatusCode":"401"}})),
            None
        );
    }
    #[test]
    fn only_structured_error_counts_and_retry_flag_does_not_override() {
        let line = r#"{"method":"error","params":{"threadId":"t","turnId":"u","willRetry":true,"error":{"message":"private","codexErrorInfo":"unauthorized"}}}"#;
        let n: Notice = body(line, true).unwrap();
        assert!(n.will_retry);
        assert_eq!(from_error(&n.error), Some(Fault::Unauthorized));
        let n: Notice = body(&line.replace("\"unauthorized\"", "null"), true).unwrap();
        assert_eq!(from_error(&n.error), None);
        assert!(body::<Notice>(&line.replace("\"willRetry\":true,", ""), true).is_err());
    }
    #[test]
    fn terminal_error_has_same_projection_without_authorizing_terminal() {
        let line = r#"{"method":"turn/completed","params":{"threadId":"t","turn":{"id":"u","error":{"message":"private","codexErrorInfo":"usageLimitExceeded"}}}}"#;
        let n: Terminal = body(line, true).unwrap();
        assert_eq!(
            from_error(n.turn.error.as_ref().unwrap()),
            Some(Fault::UsageLimit)
        );
        let n: Terminal = body(&line.replace("\"usageLimitExceeded\"", "\"other\""), true).unwrap();
        assert_eq!(n.turn.error.as_ref().and_then(from_error), None);
    }
}
