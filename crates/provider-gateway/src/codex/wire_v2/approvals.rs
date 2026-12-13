//! Narrow pinned approval and diff projection. No session grants, shell
//! execution, patch application, root/network escalation or provider trust.
use super::{Error, Host, Method, NativeThreadRef, NativeTurnRef, Packet, body, checked_id};
use crate::lifecycle::{
    Digest,
    dispatch::transport::{Decoded, approval::Proposal},
};
use ai_domain::EvidenceId;
use serde::Deserialize;
use sha2::{Digest as _, Sha256};

const MAX_COMMAND: usize = 16 * 1024;
const MAX_CWD: usize = 4096;
const MAX_DIFF: usize = 128 * 1024;
const MAX_TTL: u64 = 120_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Command,
    FileChange,
}

/// Borrowed untrusted preview input. Host must resolve exact canonical
/// effect, actual patch/target, filesystem preconditions and containment.
/// commandActions/reason are not authorization and are not passed through.
pub struct View<'a> {
    pub kind: Kind,
    pub thread: &'a NativeThreadRef,
    pub turn: &'a NativeTurnRef,
    pub item: &'a str,
    pub command: Option<&'a str>,
    pub cwd: Option<&'a str>,
    pub started_at_ms: u64,
    pub wire_digest: Digest,
    pub now_ms: u64,
}

/// Independent host observation, not a user grant.
pub struct EffectReview {
    pub canonical_effect: Digest,
    pub preview: EvidenceId,
    pub expires_ms: u64,
    pub ordinary_effect_verified: bool,
    pub accept_once_supported: bool,
}

/// Private decoded provenance; no raw command/path/item or provider reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    method: Method,
    item: super::events::Key,
    wire_digest: Digest,
    canonical_effect: Digest,
    proposal: Proposal,
}
impl Checked {
    pub fn method(&self) -> Method {
        self.method
    }
    pub fn item(&self) -> super::events::Key {
        self.item
    }
    pub fn wire_digest(&self) -> Digest {
        self.wire_digest
    }
    pub fn canonical_effect(&self) -> Digest {
        self.canonical_effect
    }
    pub fn proposal(&self) -> &Proposal {
        &self.proposal
    }
    /// Never enable a file approval without the separately verified write
    /// profile. The host still must prove it cannot expand OS containment.
    pub(crate) fn restrict_to_profile(mut self, writable: bool) -> Self {
        if self.method == Method::FileApproval && !writable {
            self.proposal.accept_once_supported = false;
        }
        self
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Command {
    thread_id: String,
    turn_id: String,
    item_id: String,
    started_at_ms: u64,
    #[serde(default)]
    kind: Option<String>,
    approval_id: Option<String>,
    command: Option<String>,
    cwd: Option<String>,
    environment_id: Option<String>,
    command_actions: Option<serde::de::IgnoredAny>,
    reason: Option<serde::de::IgnoredAny>,
    network_approval_context: Option<serde::de::IgnoredAny>,
    proposed_execpolicy_amendment: Option<serde::de::IgnoredAny>,
    proposed_network_policy_amendments: Option<serde::de::IgnoredAny>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct File {
    thread_id: String,
    turn_id: String,
    item_id: String,
    started_at_ms: u64,
    grant_root: Option<String>,
    reason: Option<serde::de::IgnoredAny>,
}
struct Input {
    kind: Kind,
    thread: String,
    turn: String,
    item: String,
    started: u64,
    command: Option<String>,
    cwd: Option<String>,
}
fn request<T: for<'de> Deserialize<'de>>(line: &str) -> Result<T, Error> {
    let packet: Packet<T> = serde_json::from_str(line).map_err(|_| Error::Decode)?;
    if packet.id.is_none() || packet.method.is_none() || packet.result.is_some() {
        return Err(Error::Decode);
    }
    packet.params.ok_or(Error::Decode)
}
fn input(method: Method, line: &str) -> Result<Input, Error> {
    let v = match method {
        Method::CommandApproval => {
            let v: Command = request(line)?;
            let _ = (v.command_actions, v.reason);
            if v.kind.as_deref().is_some_and(|kind| kind != "command")
                || v.approval_id.is_some()
                || v.environment_id.is_some()
                || v.network_approval_context.is_some()
                || v.proposed_execpolicy_amendment.is_some()
                || v.proposed_network_policy_amendments.is_some()
            {
                return Err(Error::Unsupported);
            }
            let command = v.command.ok_or(Error::Decode)?;
            let cwd = v.cwd.ok_or(Error::Decode)?;
            if command.trim().is_empty()
                || command.contains('\0')
                || command.len() > MAX_COMMAND
                || cwd.contains('\0')
                || cwd.len() > MAX_CWD
                || !std::path::Path::new(&cwd).is_absolute()
            {
                return Err(Error::Decode);
            }
            Input {
                kind: Kind::Command,
                thread: v.thread_id,
                turn: v.turn_id,
                item: v.item_id,
                started: v.started_at_ms,
                command: Some(command),
                cwd: Some(cwd),
            }
        }
        Method::FileApproval => {
            let v: File = request(line)?;
            let _ = v.reason;
            if v.grant_root.is_some() {
                return Err(Error::Unsupported);
            }
            Input {
                kind: Kind::FileChange,
                thread: v.thread_id,
                turn: v.turn_id,
                item: v.item_id,
                started: v.started_at_ms,
                command: None,
                cwd: None,
            }
        }
        _ => return Err(Error::Unsupported),
    };
    checked_id(&v.thread)?;
    checked_id(&v.turn)?;
    checked_id(&v.item)?;
    Ok(v)
}
fn field(h: &mut Sha256, data: &[u8]) {
    h.update((data.len() as u64).to_le_bytes());
    h.update(data);
}
fn wire(v: &Input) -> Digest {
    let mut h = Sha256::new();
    let kind = match v.kind {
        Kind::Command => b"command".as_slice(),
        Kind::FileChange => b"file".as_slice(),
    };
    for data in [
        b"rust-ai/codex-approval-wire/v1".as_slice(),
        kind,
        v.thread.as_bytes(),
        v.turn.as_bytes(),
        v.item.as_bytes(),
        &v.started.to_le_bytes(),
        v.command.as_deref().unwrap_or("").as_bytes(),
        v.cwd.as_deref().unwrap_or("").as_bytes(),
    ] {
        field(&mut h, data);
    }
    h.finalize().into()
}
fn effect(wire: Digest, canonical: Digest) -> Digest {
    let mut h = Sha256::new();
    field(&mut h, b"rust-ai/codex-approval-effect/v1");
    field(&mut h, &wire);
    field(&mut h, &canonical);
    h.finalize().into()
}
pub(super) fn decode(
    method: Method,
    line: &str,
    now: u64,
    host: &mut impl Host,
) -> Result<Checked, Error> {
    let v = input(method, line)?;
    if v.started > now || now - v.started > MAX_TTL {
        return Err(Error::Correlation);
    }
    let thread = host.thread(&v.thread)?;
    let turn = host.turn(&v.turn)?;
    let wire_digest = wire(&v);
    let review = host.review_approval(View {
        kind: v.kind,
        thread: &thread,
        turn: &turn,
        item: &v.item,
        command: v.command.as_deref(),
        cwd: v.cwd.as_deref(),
        started_at_ms: v.started,
        wire_digest,
        now_ms: now,
    })?;
    if review.canonical_effect == [0; 32]
        || !review.ordinary_effect_verified
        || review.expires_ms <= now
        || review.expires_ms - now > MAX_TTL
    {
        return Err(Error::Unsupported);
    }
    let item = super::events::Key::new(&v.item)?;
    // Transport restricts this further using the verified native profile.
    // Host review must establish no expansion of physical containment.
    let accept_once_supported = review.accept_once_supported;
    let proposal = Proposal {
        thread,
        turn,
        effect_digest: effect(wire_digest, review.canonical_effect),
        preview: review.preview,
        expires_ms: review.expires_ms,
        ordinary_effect_verified: true,
        accept_once_supported,
        cancel_supported: true,
    };
    Ok(Checked {
        method,
        item,
        wire_digest,
        canonical_effect: review.canonical_effect,
        proposal,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Diff {
    thread_id: String,
    turn_id: String,
    diff: String,
}
pub(super) fn diff(line: &str, host: &mut impl Host) -> Result<Decoded, Error> {
    let v: Diff = body(line, true)?;
    if v.diff.len() > MAX_DIFF || v.diff.contains('\0') {
        return Err(Error::Limit);
    }
    let thread = host.thread(checked_id(&v.thread_id)?)?;
    let turn = host.turn(checked_id(&v.turn_id)?)?;
    let evidence = host.turn_diff(&thread, &turn, &v.diff)?;
    Ok(Decoded::TurnDiff {
        thread,
        turn,
        evidence,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    fn cmd() -> serde_json::Value {
        serde_json::json!({"id":"rpc","method":"item/commandExecution/requestApproval","params":{
            "threadId":"t","turnId":"u","itemId":"i","startedAtMs":10,"command":"list",
            "cwd":if cfg!(windows) { "C:\\workspace" } else { "/workspace" }}})
    }
    fn parse(v: &serde_json::Value) -> Result<Input, Error> {
        input(Method::CommandApproval, &v.to_string())
    }
    #[test]
    fn canonical_wire_digest_binds_command_cwd_and_item() {
        let v = cmd();
        let d = wire(&parse(&v).unwrap());
        for (k, value) in [
            ("command", "other"),
            ("itemId", "other"),
            ("cwd", if cfg!(windows) { "C:\\other" } else { "/other" }),
        ] {
            let mut other = v.clone();
            other["params"][k] = serde_json::json!(value);
            assert_ne!(wire(&parse(&other).unwrap()), d);
        }
        let mut other = v;
        other["params"]["reason"] = serde_json::json!("untrusted");
        assert_eq!(wire(&parse(&other).unwrap()), d);
        assert_ne!(effect(d, [1; 32]), effect(d, [2; 32]));
    }
    #[test]
    fn unsupported_escalations_and_callback_kinds_are_rejected() {
        for (key, value) in [
            ("kind", serde_json::json!("writeStdin")),
            ("kind", serde_json::json!("humanCommand")),
            ("approvalId", serde_json::json!("callback")),
            ("environmentId", serde_json::json!("environment")),
            ("networkApprovalContext", serde_json::json!({})),
            ("proposedExecpolicyAmendment", serde_json::json!(["test"])),
            ("proposedNetworkPolicyAmendments", serde_json::json!([])),
            ("newPermissionField", serde_json::json!(true)),
        ] {
            let mut v = cmd();
            v["params"][key] = value;
            assert!(parse(&v).is_err());
        }
    }
    #[test]
    fn file_request_never_accepts_session_root() {
        let mut v = serde_json::json!({"id":1,"method":"item/fileChange/requestApproval","params":{
            "threadId":"t","turnId":"u","itemId":"i","startedAtMs":10}});
        assert_eq!(
            input(Method::FileApproval, &v.to_string()).unwrap().kind,
            Kind::FileChange
        );
        v["params"]["grantRoot"] = serde_json::json!("/workspace");
        assert!(input(Method::FileApproval, &v.to_string()).is_err());
    }
    #[test]
    fn malformed_and_oversized_commands_fail_closed() {
        let mut v = cmd();
        v["params"]["command"] = serde_json::json!("x".repeat(MAX_COMMAND + 1));
        assert!(parse(&v).is_err());
        let mut v = cmd();
        v["params"]["cwd"] = serde_json::json!("relative");
        assert!(parse(&v).is_err());
        let mut v = cmd();
        v["params"]["itemId"] = serde_json::json!("");
        assert!(parse(&v).is_err());
    }
}
