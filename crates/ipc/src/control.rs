//! F00-R3 protobuf diagnostic subset. The checked-in .proto is the wire contract.
//! No owner claims, credentials, mutation or arbitrary text accepted by this surface.
use crate::negotiate;
use ai_domain::{ClientId, RunId, SessionId, Version};
use prost::Message;
use std::{fmt, io};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

// A tighter endpoint limit than the general D04 control frame ceiling.
pub const MAX_DIAGNOSTIC_BYTES: usize = 4096;
const MAX_CAPABILITIES: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum Operation { Unspecified = 0, Ping = 1, Status = 2, OwnerSummary = 3, ReplayNext = 4, ProviderRunUsage = 5 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum ResultCode { Unknown = 0, Ok = 1, Unavailable = 2 }
#[derive(Clone, PartialEq, Message)]
pub struct ClientHello {
    #[prost(uint32, tag = "1")] pub major: u32,
    #[prost(uint32, tag = "2")] pub minor: u32,
    #[prost(enumeration = "Operation", repeated, tag = "3")] pub capabilities: Vec<i32>,
}
#[derive(Clone, PartialEq, Message)]
pub struct ServerHello {
    #[prost(uint32, tag = "1")] pub major: u32,
    #[prost(uint32, tag = "2")] pub minor: u32,
    #[prost(enumeration = "Operation", repeated, tag = "3")] pub capabilities: Vec<i32>,
}
#[derive(Clone, PartialEq, Message)]
pub struct Request {
    #[prost(enumeration = "Operation", tag = "1")] pub operation: i32,
    #[prost(string, tag = "2")] pub run_id: String,
    #[prost(string, tag = "3")] pub client_id: String,
    #[prost(uint64, tag = "4")] pub after_sequence: u64,
}
#[derive(Clone, PartialEq, Message)]
pub struct ReplayEvent {
    #[prost(uint64, tag = "1")] pub sequence: u64,
    #[prost(uint64, tag = "2")] pub timestamp_ms: u64,
    #[prost(string, tag = "3")] pub state: String,
}
#[derive(Clone, PartialEq, Message)]
pub struct ReplayMetadata {
    #[prost(uint64, tag = "1")] pub acknowledged: u64,
    #[prost(message, optional, tag = "2")] pub next: Option<ReplayEvent>,
}
#[derive(Clone, PartialEq, Message)]
pub struct ProviderUsageObservation {
    #[prost(uint64, tag = "1")] pub sequence: u64,
    #[prost(string, tag = "2")] pub metric: String,
    #[prost(string, tag = "3")] pub observation: String,
    #[prost(uint64, optional, tag = "4")] pub value: Option<u64>,
    #[prost(uint64, tag = "5")] pub recorded_ms: u64,
}
#[derive(Clone, PartialEq, Message)]
pub struct ProviderRunUsage {
    #[prost(string, tag = "1")] pub session_id: String,
    #[prost(string, tag = "2")] pub provider: String,
    #[prost(string, tag = "3")] pub session_state: String,
    #[prost(uint64, tag = "4")] pub after_sequence: u64,
    #[prost(message, repeated, tag = "5")] pub observations: Vec<ProviderUsageObservation>,
    #[prost(uint64, optional, tag = "6")] pub next: Option<u64>,
    #[prost(uint64, optional, tag = "7")] pub capability_revision: Option<u64>,
}
#[derive(Clone, PartialEq, Message)]
pub struct Reply {
    #[prost(enumeration = "Operation", tag = "1")] pub operation: i32,
    #[prost(enumeration = "ResultCode", tag = "2")] pub code: i32,
    #[prost(uint32, tag = "3")] pub schema_version: u32,
    #[prost(bool, tag = "4")] pub wal_enabled: bool,
    #[prost(uint64, tag = "5")] pub owner_runs: u64,
    #[prost(uint64, tag = "6")] pub owner_interrupted: u64,
    #[prost(message, optional, tag = "7")] pub replay: Option<ReplayMetadata>,
    #[prost(message, optional, tag = "8")] pub provider_usage: Option<ProviderRunUsage>,
}

#[derive(Debug)]
pub enum ControlError { Io(io::Error), Invalid, Incompatible, Unsupported, Unavailable, Timeout, Identity, Path }
impl fmt::Display for ControlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Io(_) => "diagnostic IPC I/O failed",
            Self::Invalid => "invalid diagnostic IPC message",
            Self::Incompatible => "incompatible diagnostic IPC version",
            Self::Unsupported => "unsupported diagnostic IPC operation",
            Self::Unavailable => "diagnostic IPC operation unavailable",
            Self::Timeout => "diagnostic IPC deadline exceeded",
            Self::Identity => "diagnostic IPC peer identity rejected",
            Self::Path => "unsafe or occupied diagnostic IPC path",
        })
    }
}
impl std::error::Error for ControlError {}
impl From<io::Error> for ControlError { fn from(value: io::Error) -> Self { Self::Io(value) } }

fn version(major: u32, minor: u32) -> Result<Version, ControlError> {
    Version::new(u16::try_from(major).map_err(|_| ControlError::Incompatible)?,
        u16::try_from(minor).map_err(|_| ControlError::Incompatible)?)
        .map_err(|_| ControlError::Incompatible)
}
fn known(op: i32) -> bool { op == Operation::Ping as i32 || op == Operation::Status as i32 || op == Operation::OwnerSummary as i32 || op == Operation::ReplayNext as i32 || op == Operation::ProviderRunUsage as i32 }

pub fn negotiate_hello(hello: &ClientHello) -> Result<ServerHello, ControlError> {
    let v = negotiate(Version::V1, version(hello.major, hello.minor)?)
        .map_err(|_| ControlError::Incompatible)?;
    if hello.capabilities.len() > MAX_CAPABILITIES { return Err(ControlError::Invalid); }
    let capabilities: Vec<i32> = [Operation::Ping as i32, Operation::Status as i32, Operation::OwnerSummary as i32, Operation::ReplayNext as i32, Operation::ProviderRunUsage as i32]
        .into_iter().filter(|op| hello.capabilities.contains(op)).collect();
    if capabilities.is_empty() { return Err(ControlError::Unsupported); }
    Ok(ServerHello { major: u32::from(v.major()), minor: u32::from(v.minor()), capabilities })
}

pub fn validate_request(hello: &ServerHello, request: &Request) -> Result<Operation, ControlError> {
    if !known(request.operation) || !hello.capabilities.contains(&request.operation) {
        return Err(ControlError::Unsupported);
    }
    let op = Operation::try_from(request.operation).map_err(|_| ControlError::Unsupported)?;
    if op == Operation::ReplayNext {
        RunId::parse(&request.run_id).map_err(|_| ControlError::Invalid)?;
        ClientId::parse(&request.client_id).map_err(|_| ControlError::Invalid)?;
        if request.after_sequence != 0 { return Err(ControlError::Invalid); }
    } else if op == Operation::ProviderRunUsage {
        RunId::parse(&request.run_id).map_err(|_| ControlError::Invalid)?;
        if !request.client_id.is_empty() || request.after_sequence > i64::MAX as u64 {
            return Err(ControlError::Invalid);
        }
    } else if !request.run_id.is_empty() || !request.client_id.is_empty() || request.after_sequence != 0 {
        return Err(ControlError::Invalid);
    }
    Ok(op)
}

pub fn validate_reply(op: Operation, reply: &Reply) -> Result<(), ControlError> {
    if !known(op as i32) || reply.operation != op as i32 { return Err(ControlError::Invalid); }
    let no_counts = reply.owner_runs == 0 && reply.owner_interrupted == 0;
    let no_schema = reply.schema_version == 0 && !reply.wal_enabled;
    if op != Operation::ReplayNext && reply.replay.is_some() { return Err(ControlError::Invalid); }
    if op != Operation::ProviderRunUsage && reply.provider_usage.is_some() { return Err(ControlError::Invalid); }
    match (op, ResultCode::try_from(reply.code)) {
        (Operation::ProviderRunUsage, Ok(ResultCode::Ok)) if no_schema && no_counts => {
            let data = reply.provider_usage.as_ref().ok_or(ControlError::Invalid)?;
            SessionId::parse(&data.session_id).map_err(|_| ControlError::Invalid)?;
            if !matches!(data.provider.as_str(), "codex" | "claude" | "local" | "other")
                || !matches!(data.session_state.as_str(), "saved" | "session_closed" | "account_revoked"
                    | "capability_expired" | "capability_changed" | "not_yet_observed" | "unavailable")
                || data.observations.len() > 16 || data.after_sequence > i64::MAX as u64
                || data.capability_revision.is_some_and(|r| r == 0 || r > i64::MAX as u64) {
                return Err(ControlError::Invalid);
            }
            let mut last = data.after_sequence;
            for item in &data.observations {
                if last.checked_add(1) != Some(item.sequence) || item.sequence > i64::MAX as u64
                    || item.recorded_ms > i64::MAX as u64
                    || !matches!(item.metric.as_str(), "input_tokens" | "output_tokens" | "cached_tokens" | "context_tokens" | "billed_tokens")
                    || !match (item.observation.as_str(), item.value) {
                        ("unknown", None) => true,
                        ("estimated" | "measured", Some(n)) => n <= i64::MAX as u64,
                        _ => false,
                    } {
                    return Err(ControlError::Invalid);
                }
                last = item.sequence;
            }
            if data.next.is_some_and(|n| data.observations.len() != 16 || n != last) {
                return Err(ControlError::Invalid);
            }
            Ok(())
        }
        (Operation::ProviderRunUsage, Ok(ResultCode::Unavailable)) if no_schema && no_counts && reply.provider_usage.is_none() => Ok(()),
        (Operation::ReplayNext, Ok(ResultCode::Ok)) if no_schema && no_counts => {
            let replay = reply.replay.as_ref().ok_or(ControlError::Invalid)?;
            if replay.acknowledged > i64::MAX as u64 { return Err(ControlError::Invalid); }
            if let Some(next) = &replay.next {
                if replay.acknowledged.checked_add(1) != Some(next.sequence) || next.sequence > i64::MAX as u64
                    || next.timestamp_ms > i64::MAX as u64
                    || !matches!(next.state.as_str(), "queued" | "preparing" | "model" | "tool_request" | "approval" | "running_tool" | "completed" | "failed" | "cancelled" | "interrupted") {
                    return Err(ControlError::Invalid);
                }
            }
            Ok(())
        }
        (Operation::ReplayNext, Ok(ResultCode::Unavailable)) if no_schema && no_counts && reply.replay.is_none() => Ok(()),
        (Operation::Ping, Ok(ResultCode::Ok)) if no_schema && no_counts => Ok(()),
        (Operation::Status, Ok(ResultCode::Ok)) if reply.schema_version > 0 && no_counts => Ok(()),
        (Operation::Status, Ok(ResultCode::Unavailable)) if no_schema && no_counts => Ok(()),
        (Operation::OwnerSummary, Ok(ResultCode::Ok)) if no_schema && reply.owner_interrupted <= reply.owner_runs => Ok(()),
        (Operation::OwnerSummary, Ok(ResultCode::Unavailable)) if no_schema && no_counts => Ok(()),
        _ => Err(ControlError::Invalid),
    }
}

/// The connection owner must apply a total deadline and close on any error.
pub async fn receive<M: Message + Default>(reader: &mut (impl AsyncRead + Unpin)) -> Result<M, ControlError> {
    let mut header = [0; 4];
    reader.read_exact(&mut header).await?;
    let len = usize::try_from(u32::from_be_bytes(header)).map_err(|_| ControlError::Invalid)?;
    if len == 0 || len > MAX_DIAGNOSTIC_BYTES { return Err(ControlError::Invalid); }
    let mut bytes = vec![0; len];
    reader.read_exact(&mut bytes).await?;
    M::decode(bytes.as_slice()).map_err(|_| ControlError::Invalid)
}

pub async fn send<M: Message>(writer: &mut (impl AsyncWrite + Unpin), message: &M) -> Result<(), ControlError> {
    let len = message.encoded_len();
    if len == 0 || len > MAX_DIAGNOSTIC_BYTES { return Err(ControlError::Invalid); }
    let header = u32::try_from(len).map_err(|_| ControlError::Invalid)?.to_be_bytes();
    writer.write_all(&header).await?;
    writer.write_all(&message.encode_to_vec()).await?;
    writer.flush().await?;
    Ok(())
}
