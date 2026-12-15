//! Narrow typed projection of official Codex v2 generated schema.
//! Source commit is immutable; this is NOT complete JSON Schema validation.
//! Never expose private reasoning, raw native identifiers or errors as events.
//! The host owns authenticated release/identity mapping and evidence redaction.
pub mod approvals;
pub mod auth;
pub mod auth_events;
pub mod auto_compact;
pub mod compact;
pub mod events;
pub mod file_changes;
pub mod history;
pub mod history_text;
pub mod journal_host;
pub mod logout;
pub mod quota;
pub mod requests;
pub mod startup;
pub mod threads;

use super::{Incoming, Method, NativeThreadRef, NativeTurnRef, Operation, Outcome, Reply};
use crate::lifecycle::{
    Digest,
    dispatch::transport::{Decoded, Error, approval::RequestId},
};
use crate::telemetry::{QuotaSnapshot, TokenSnapshot};
use crate::{Failure, ThreadBinding, TokenUsage};
use ai_domain::{EvidenceId, Observation, RunId};
use serde::Deserialize;
use serde_json::Value;

pub const SOURCE_COMMIT: &str = "3ce49efb2151da65cd03d45b6ba46441b7edcfcd";
const MAX_ID_BYTES: usize = 256;
const MAX_DELTA_BYTES: usize = 64 * 1024;

/// Host verifies that the installed binary and negotiated protocol actually
/// match the reviewed pin. This is metadata, not a signature verifier.
pub struct Pin {
    pub source_commit: String,
    pub release: Digest,
    pub schema_verified: bool,
}
pub struct Decoder {
    release: Digest,
}

/// All raw data are borrowed, potentially sensitive and untrusted.
/// Do not log them. Mapping must be stable for the exact provider account,
/// thread and connection; never create a new mapping on an unsolicited event.
/// The host must additionally authorize any effect independently of decoding.
pub trait Host {
    /// Fresh principal-owned registry/broker, profile and native routing review.
    /// No default authorization; legacy hosts must implement this before pinned polling.
    fn review_active_authentication(
        &mut self,
        _review: &auth_events::ActiveReview<'_>,
    ) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    /// Persist an interruption for this exact run and report it to the
    /// central authority. Must not revoke a different run or infer logout
    /// from a provider notification. Failure leaves the local fence held.
    fn fence_active_authentication(
        &mut self,
        _review: &auth_events::ActiveReview<'_>,
        _fault: auth_events::Fault,
    ) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    /// Persist the exact retained checkpoint and exclusive child hold.
    /// Success requires independent anchor publication and readback.
    /// A failed or unsupported callback prevents parking from succeeding.
    fn persist_retained_checkpoint(
        &mut self,
        _retention: &crate::lifecycle::process::reuse::Retention,
        _book: &crate::lifecycle::sessions::Book,
        _now: u64,
    ) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    /// Atomically replace the retained hold with the exact successor run.
    /// No permission is inherited. Implementations must publish the new
    /// anchor and prepare the active authority for the successor.
    fn reacquire_retained_checkpoint(
        &mut self,
        _retention: &crate::lifecycle::process::reuse::Retention,
        _next: &crate::lifecycle::Lease,
        _now: u64,
    ) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    fn thread(&mut self, raw: &str) -> Result<NativeThreadRef, Error>;
    fn turn(&mut self, raw: &str) -> Result<NativeTurnRef, Error>;
    fn delta(
        &mut self,
        method: Method,
        thread: &NativeThreadRef,
        turn: &NativeTurnRef,
        item: &str,
        text: &str,
    ) -> Result<EvidenceId, Error>;
    /// Optional public chat projection. Return a sanitized cumulative
    /// replacement (or None), independently reviewed for this exact route.
    /// No raw output publication in this callback. Implementations must
    /// review across fragment boundaries and may withhold all text.
    fn review_public_text(
        &mut self,
        _thread: &NativeThreadRef,
        _turn: &NativeTurnRef,
        _view: events::TextReview<'_>,
    ) -> Result<Option<String>, Error> {
        Ok(None)
    }
    fn telemetry_evidence(&mut self, method: Method) -> Result<EvidenceId, Error>;
    /// Explicit validation of backend account/routing outside wire payload.
    fn quota_identity_verified(&mut self, identity: Digest, wire_account: Option<&str>) -> bool;
    fn quota_read_evidence(&mut self) -> Result<EvidenceId, Error> {
        Err(Error::Unsupported)
    }
    /// The thread response does not attest effective auto-compaction config.
    /// Independently observe exact live thread, release, threshold and scope.
    fn observe_auto_compaction(
        &mut self,
        _review: &auto_compact::Review,
        _expected: auto_compact::Expected,
        _native: &NativeThreadRef,
        _wire_id: &str,
        _now: u64,
    ) -> Result<auto_compact::Effective, Error> {
        Err(Error::Unsupported)
    }
    /// Explicit local history import only; return sanitized text or None to
    /// omit the item. Never send text to another provider or log it.
    fn review_history_message(
        &mut self,
        _review: &history_text::Review,
        _view: history_text::MessageView<'_>,
    ) -> Result<Option<String>, Error> {
        Err(Error::Unsupported)
    }
    /// Independently review canonical effects, not provider commandActions/reason.
    /// Only stage redacted previews; this callback is not user authorization.
    fn review_approval(
        &mut self,
        _view: approvals::View<'_>,
    ) -> Result<approvals::EffectReview, Error> {
        Err(Error::Unsupported)
    }
    /// Recheck live containment, exact item/effect and policy before one-shot response.
    fn revalidate_approval(
        &mut self,
        _challenge: &crate::lifecycle::dispatch::transport::approval::Challenge,
        _now: u64,
    ) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    /// Stage redacted turn-wide diff evidence; never apply or authorize a patch.
    fn turn_diff(
        &mut self,
        _thread: &NativeThreadRef,
        _turn: &NativeTurnRef,
        _diff: &str,
    ) -> Result<EvidenceId, Error> {
        Err(Error::Unsupported)
    }
    /// Independent effective configuration/ownership review, not a wire assertion.
    fn verify_thread(
        &mut self,
        _review: &threads::Review,
        _view: threads::View<'_>,
    ) -> Result<EvidenceId, Error> {
        Err(Error::Unsupported)
    }
    fn verify_write_profile(
        &mut self,
        _review: &threads::WriteReview,
        _view: threads::WriteView<'_>,
    ) -> Result<EvidenceId, Error> {
        Err(Error::Unsupported)
    }
    /// Independent canonical target/effect inspection. Do not apply a patch.
    fn file_change(
        &mut self,
        _thread: &NativeThreadRef,
        _turn: &NativeTurnRef,
        _view: file_changes::View<'_>,
    ) -> Result<EvidenceId, Error> {
        Err(Error::Unsupported)
    }
    /// Reverse mapping is checked again by the forward mapper before dispatch.
    fn wire_turn(&mut self, _turn: &NativeTurnRef) -> Result<String, Error> {
        Err(Error::Unsupported)
    }
    /// Stage redacted public item evidence; commit only after correlation.
    fn item(
        &mut self,
        _thread: &NativeThreadRef,
        _turn: &NativeTurnRef,
        _view: events::ItemView<'_>,
    ) -> Result<EvidenceId, Error> {
        Err(Error::Unsupported)
    }
}

#[derive(Deserialize)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
struct Packet<T> {
    #[serde(default)]
    method: Option<String>,
    #[serde(default)]
    id: Option<Value>,
    #[serde(default)]
    params: Option<T>,
    #[serde(default)]
    result: Option<T>,
}
fn body<T: for<'de> Deserialize<'de>>(line: &str, notification: bool) -> Result<T, Error> {
    let packet: Packet<T> = serde_json::from_str(line).map_err(|_| Error::Decode)?;
    if notification {
        if packet.id.is_some() || packet.method.is_none() || packet.result.is_some() {
            return Err(Error::Decode);
        }
        packet.params.ok_or(Error::Decode)
    } else {
        if packet.id.is_none() || packet.method.is_some() || packet.params.is_some() {
            return Err(Error::Decode);
        }
        packet.result.ok_or(Error::Decode)
    }
}
fn checked_id(value: &str) -> Result<&str, Error> {
    if value.is_empty() || value.len() > MAX_ID_BYTES || value.chars().any(char::is_control) {
        Err(Error::Decode)
    } else {
        Ok(value)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Delta {
    thread_id: String,
    turn_id: String,
    item_id: String,
    delta: String,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum TurnStatus {
    Completed,
    Interrupted,
    Failed,
    InProgress,
}
#[derive(Deserialize)]
struct Turn {
    id: String,
    status: TurnStatus,
    items: Vec<events::Header>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TurnNotification {
    thread_id: String,
    turn: Turn,
}
#[derive(Deserialize)]
struct TurnResponse {
    turn: Turn,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Resolved {
    thread_id: String,
    request_id: Value,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TokenBreakdown {
    total_tokens: u64,
    input_tokens: u64,
    cached_input_tokens: u64,
    cache_write_input_tokens: u64,
    output_tokens: u64,
    reasoning_output_tokens: u64,
}
impl TokenBreakdown {
    fn usage(&self, evidence: &EvidenceId) -> TokenUsage {
        TokenUsage {
            input: reported(self.input_tokens, evidence),
            output: reported(self.output_tokens, evidence),
            total: reported(self.total_tokens, evidence),
        }
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TokenData {
    total: TokenBreakdown,
    last: TokenBreakdown,
    model_context_window: Option<u64>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TokenNotification {
    thread_id: String,
    turn_id: String,
    token_usage: TokenData,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SparseRate {
    rate_limits: serde::de::IgnoredAny,
}

#[derive(Deserialize)]
struct WireError {
    code: i64,
    message: String,
}
#[derive(Deserialize)]
struct ErrorPacket {
    error: WireError,
}

fn reported(value: u64, evidence: &EvidenceId) -> Observation<u64> {
    Observation::Reported {
        value,
        evidence: evidence.clone(),
    }
}
fn outcome(status: TurnStatus) -> Result<Outcome, Error> {
    match status {
        TurnStatus::Completed => Ok(Outcome::Completed),
        TurnStatus::Interrupted => Ok(Outcome::Interrupted),
        TurnStatus::Failed => Ok(Outcome::Failed),
        TurnStatus::InProgress => Err(Error::Decode),
    }
}
impl Decoder {
    pub fn new(pin: Pin, expected_release: Digest) -> Result<Self, Error> {
        if pin.source_commit != SOURCE_COMMIT
            || !pin.schema_verified
            || pin.release == [0; 32]
            || pin.release != expected_release
        {
            return Err(Error::Unsupported);
        }
        Ok(Self {
            release: expected_release,
        })
    }
    pub fn release(&self) -> Digest {
        self.release
    }

    /// Projection is checked independently of envelope classification.
    /// Every unsupported case fails closed: startup/account/model replies,
    /// thread start/resume (effective sandbox and model must be verified),
    /// approvals (canonical effect review), full quota snapshots and raw items.
    pub fn decode(
        &mut self,
        incoming: Incoming,
        line: &str,
        operation: Option<Operation>,
        binding: &ThreadBinding,
        run: &RunId,
        identity: Digest,
        now: u64,
        host: &mut impl Host,
    ) -> Result<Decoded, Error> {
        if super::classify_line(line.as_bytes()).ok() != Some(incoming) {
            return Err(Error::Decode);
        }
        if let Some(interruption) = auth_events::decode(incoming, line, host)? {
            return Ok(interruption);
        }
        match incoming {
            Incoming::ServerRequest(method @ (Method::CommandApproval | Method::FileApproval)) => {
                approvals::decode(method, line, now, host).map(Decoded::PinnedApproval)
            }
            Incoming::Notification(Method::TurnDiff) => approvals::diff(line, host),
            Incoming::Notification(Method::ContextCompacted) => auto_compact::notice(line, host),
            Incoming::Notification(
                method @ (Method::ThreadStarted
                | Method::ThreadStatus
                | Method::ItemStarted
                | Method::ItemCompleted
                | Method::ReasoningDelta
                | Method::ReasoningSummaryDelta
                | Method::ReasoningPart),
            ) => events::decode(method, line, binding, host),
            Incoming::Notification(
                method @ (Method::TextDelta
                | Method::CommandOutput
                | Method::FileOutput
                | Method::PlanDelta),
            ) => {
                let v: Delta = body(line, true)?;
                if v.delta.len() > MAX_DELTA_BYTES {
                    return Err(Error::Limit);
                }
                let thread = host.thread(checked_id(&v.thread_id)?)?;
                let turn = host.turn(checked_id(&v.turn_id)?)?;
                let evidence =
                    host.delta(method, &thread, &turn, checked_id(&v.item_id)?, &v.delta)?;
                let kind = match method {
                    Method::TextDelta => events::Kind::AgentMessage,
                    Method::CommandOutput => events::Kind::CommandExecution,
                    Method::FileOutput => events::Kind::FileChange,
                    Method::PlanDelta => events::Kind::Plan,
                    _ => return Err(Error::Unsupported),
                };
                let key = events::Key::new(&v.item_id)?;
                let event = events::Event::Delta {
                    key,
                    kind,
                    evidence: Some(evidence),
                };
                if method == Method::TextDelta {
                    let text = events::review_text(
                        binding, &v.turn_id, key, false, &v.delta, host, &thread, &turn,
                    )?;
                    Ok(Decoded::PublicStream {
                        thread,
                        turn,
                        event,
                        text,
                    })
                } else {
                    Ok(Decoded::StreamItem {
                        thread,
                        turn,
                        event,
                    })
                }
            }
            Incoming::Notification(method @ (Method::TurnStarted | Method::TurnCompleted)) => {
                let v: TurnNotification = body(line, true)?;
                let thread = host.thread(checked_id(&v.thread_id)?)?;
                let turn = host.turn(checked_id(&v.turn.id)?)?;
                if method == Method::TurnStarted {
                    if v.turn.status != TurnStatus::InProgress || !v.turn.items.is_empty() {
                        return Err(Error::Decode);
                    }
                    Ok(Decoded::TurnStarted { thread, turn })
                } else {
                    Ok(Decoded::TrackedTerminal {
                        thread,
                        turn,
                        outcome: outcome(v.turn.status)?,
                        items: events::terminal_items(v.turn.items)?,
                    })
                }
            }
            Incoming::Notification(Method::RequestResolved) => {
                let v: Resolved = body(line, true)?;
                let thread = host.thread(checked_id(&v.thread_id)?)?;
                Ok(Decoded::Resolved {
                    thread,
                    request: RequestId::from_value(&v.request_id)?,
                })
            }
            Incoming::Notification(Method::TokenUsage) => {
                let v: TokenNotification = body(line, true)?;
                let thread = host.thread(checked_id(&v.thread_id)?)?;
                let turn = host.turn(checked_id(&v.turn_id)?)?;
                let e = host.telemetry_evidence(Method::TokenUsage)?;
                let data = v.token_usage;
                // Cache-write is a distinct source field; the current ledger
                // has no slot for it. Never fold it into cached input.
                if data.total.cache_write_input_tokens != 0
                    || data.last.cache_write_input_tokens != 0
                {
                    return Err(Error::Unsupported);
                }
                let snapshot = TokenSnapshot {
                    thread: binding.id().clone(),
                    run: run.clone(),
                    revision: binding.binding().revision().clone(),
                    billing: binding.binding().billing(),
                    observed_ms: now,
                    evidence: e.clone(),
                    thread_total: data.total.usage(&e),
                    last_reported: data.last.usage(&e),
                    cached_input: reported(data.total.cached_input_tokens, &e),
                    reasoning_output: reported(data.total.reasoning_output_tokens, &e),
                    model_context_window: data
                        .model_context_window
                        .map_or(Observation::Unknown, |n| reported(n, &e)),
                };
                Ok(Decoded::TokenUsage {
                    thread,
                    turn,
                    snapshot,
                })
            }
            Incoming::Notification(Method::RateLimitsUpdated) => {
                let v: SparseRate = body(line, true)?;
                let _ = v.rate_limits;
                if identity == [0; 32] || !host.quota_identity_verified(identity, None) {
                    return Err(Error::Correlation);
                }
                // Upstream explicitly defines this as sparse. The ledger
                // deliberately invalidates rather than guesses a merge.
                let e = host.telemetry_evidence(Method::RateLimitsUpdated)?;
                let b = binding.binding();
                let expires_ms = now.checked_add(1).ok_or(Error::Limit)?;
                Ok(Decoded::RateLimits(QuotaSnapshot {
                    account: b.selection().account.clone(),
                    scope: b.selection().scope.clone(),
                    revision: b.revision().clone(),
                    native_identity: identity,
                    billing: b.billing(),
                    observed_ms: now,
                    expires_ms,
                    evidence: e,
                    complete: false,
                    windows: vec![],
                }))
            }
            Incoming::Success(_) if operation == Some(Operation::RateLimits) => {
                quota::decode(line, binding, identity, now, host).map(Decoded::CodexQuota)
            }
            Incoming::Success(_) if operation == Some(Operation::StartTurn) => {
                let v: TurnResponse = body(line, false)?;
                if v.turn.status != TurnStatus::InProgress || !v.turn.items.is_empty() {
                    return Err(Error::Unsupported);
                }
                Ok(Decoded::Reply(Reply::Turn(
                    host.turn(checked_id(&v.turn.id)?)?,
                )))
            }
            Incoming::Success(_) if operation == Some(Operation::Interrupt) => {
                let v: std::collections::BTreeMap<String, serde::de::IgnoredAny> =
                    body(line, false)?;
                if !v.is_empty() {
                    return Err(Error::Decode);
                }
                Ok(Decoded::Reply(Reply::InterruptAck))
            }
            Incoming::ErrorReply(_) if operation.is_some() => {
                let v: ErrorPacket = serde_json::from_str(line).map_err(|_| Error::Decode)?;
                // No error text returned, no inferred HTTP/rate-limit code.
                let _ = (v.error.code, v.error.message.len());
                Ok(Decoded::Reply(Reply::Error(Failure::Unknown)))
            }
            _ => Err(Error::Unsupported),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    #[test]
    fn pin_must_match_exact_source_and_release() {
        let pin = || Pin {
            source_commit: SOURCE_COMMIT.to_owned(),
            release: [1; 32],
            schema_verified: true,
        };
        assert!(Decoder::new(pin(), [2; 32]).is_err());
        let mut p = pin();
        p.schema_verified = false;
        assert!(Decoder::new(p, [1; 32]).is_err());
        let mut p = pin();
        p.source_commit = "main".into();
        assert!(Decoder::new(p, [1; 32]).is_err());
        assert_eq!(Decoder::new(pin(), [1; 32]).unwrap().release(), [1; 32]);
    }
    #[test]
    fn official_delta_requires_ids_and_typed_payload() {
        let line = r#"{"method":"item/agentMessage/delta","params":{"threadId":"t","turnId":"u","itemId":"i","delta":"hello"}}"#;
        let v: Delta = body(line, true).unwrap();
        assert_eq!(v.delta, "hello");
        assert!(body::<Delta>(&line.replace("\"itemId\":\"i\",", ""), true).is_err());
        assert!(body::<Delta>(&line.replace("\"delta\":\"hello\"", "\"delta\":1"), true).is_err());
        assert!(
            body::<Delta>(
                &line.replace(
                    "\"threadId\":\"t\"",
                    "\"threadId\":\"t\",\"threadId\":\"x\""
                ),
                true
            )
            .is_err()
        );
    }
    #[test]
    fn turn_status_mapping_does_not_infer_completion() {
        let line = r#"{"method":"turn/completed","params":{"threadId":"t","turn":{"id":"u","status":"completed","items":[]}}}"#;
        let v: TurnNotification = body(line, true).unwrap();
        assert_eq!(outcome(v.turn.status), Ok(Outcome::Completed));
        assert_eq!(outcome(TurnStatus::Interrupted), Ok(Outcome::Interrupted));
        assert_eq!(outcome(TurnStatus::Failed), Ok(Outcome::Failed));
        assert_eq!(outcome(TurnStatus::InProgress), Err(Error::Decode));
        assert!(body::<TurnNotification>(&line.replace("completed\"", "other\""), true).is_err());
    }
    #[test]
    fn token_breakdown_preserves_cache_fields_and_rejects_negative() {
        let line = r#"{"totalTokens":20,"inputTokens":12,"cachedInputTokens":4,"cacheWriteInputTokens":0,"outputTokens":8,"reasoningOutputTokens":3}"#;
        let v: TokenBreakdown = serde_json::from_str(line).unwrap();
        assert_eq!(v.cached_input_tokens, 4);
        assert_eq!(v.reasoning_output_tokens, 3);
        assert!(
            serde_json::from_str::<TokenBreakdown>(
                &line.replace("\"totalTokens\":20", "\"totalTokens\":-1")
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<TokenBreakdown>(
                &line.replace("\"cacheWriteInputTokens\":0,", "")
            )
            .is_err()
        );
    }
    #[test]
    fn identifiers_and_resolution_are_bounded_and_exact() {
        assert!(checked_id("").is_err());
        assert!(checked_id("bad\nid").is_err());
        assert!(checked_id(&"x".repeat(257)).is_err());
        let line =
            r#"{"method":"serverRequest/resolved","params":{"threadId":"t","requestId":"1"}}"#;
        let v: Resolved = body(line, true).unwrap();
        assert_eq!(
            RequestId::from_value(&v.request_id).unwrap(),
            RequestId::Text("1".into())
        );
    }
    #[test]
    fn interrupt_ack_must_be_empty_and_is_not_terminal() {
        let line = r#"{"id":2,"result":{}}"#;
        let v: std::collections::BTreeMap<String, serde::de::IgnoredAny> =
            body(line, false).unwrap();
        assert!(v.is_empty());
        assert!(body::<TurnResponse>(line, false).is_err());
    }
}
