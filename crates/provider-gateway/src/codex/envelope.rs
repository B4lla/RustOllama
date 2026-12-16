//! Bounded envelope inspection only. No raw payload, error message, unknown
//! method name or server request ID is returned. Never use as schema validation.
use super::Error;
use serde::{Deserialize, Deserializer, de::IgnoredAny};
use serde_json::Value;

const MAX_LINE_BYTES: usize = 256 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    TextDelta,
    ThreadStarted,
    ThreadStatus,
    PlanDelta,
    ReasoningDelta,
    ReasoningSummaryDelta,
    ReasoningPart,
    TurnStarted,
    TurnCompleted,
    ItemStarted,
    ItemCompleted,
    CommandOutput,
    FileOutput,
    CommandApproval,
    FileApproval,
    RequestResolved,
    TokenUsage,
    RateLimitsUpdated,
    ContextCompacted,
    AccountUpdated,
    ProviderError,
    TurnDiff,
    Unknown,
}
impl Method {
    fn classify(name: &str) -> Self {
        match name {
            "item/agentMessage/delta" => Self::TextDelta,
            "thread/started" => Self::ThreadStarted,
            "thread/status/changed" => Self::ThreadStatus,
            "item/plan/delta" => Self::PlanDelta,
            "item/reasoning/textDelta" => Self::ReasoningDelta,
            "item/reasoning/summaryTextDelta" => Self::ReasoningSummaryDelta,
            "item/reasoning/summaryPartAdded" => Self::ReasoningPart,
            "turn/started" => Self::TurnStarted,
            "turn/completed" => Self::TurnCompleted,
            "item/started" => Self::ItemStarted,
            "item/completed" => Self::ItemCompleted,
            "item/commandExecution/outputDelta" => Self::CommandOutput,
            "item/fileChange/outputDelta" => Self::FileOutput,
            "item/commandExecution/requestApproval" => Self::CommandApproval,
            "item/fileChange/requestApproval" => Self::FileApproval,
            "serverRequest/resolved" => Self::RequestResolved,
            "thread/tokenUsage/updated" => Self::TokenUsage,
            "account/rateLimits/updated" => Self::RateLimitsUpdated,
            "account/updated" => Self::AccountUpdated,
            "error" => Self::ProviderError,
            "turn/diff/updated" => Self::TurnDiff,
            "thread/compacted" => Self::ContextCompacted,
            _ => Self::Unknown,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Incoming {
    Success(u64),
    ErrorReply(u64),
    Notification(Method),
    ServerRequest(Method),
}
// Preserve presence even for null; derive rejects duplicate recognized fields.
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}
#[derive(Deserialize)]
struct Envelope {
    #[serde(default, deserialize_with = "present")]
    jsonrpc: Option<String>,
    #[serde(default, deserialize_with = "present")]
    id: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    method: Option<String>,
    #[serde(default, deserialize_with = "present")]
    result: Option<IgnoredAny>,
    #[serde(default, deserialize_with = "present")]
    error: Option<IgnoredAny>,
    #[serde(default, deserialize_with = "present")]
    params: Option<IgnoredAny>,
}
/// Accept a single JSON object, optionally with LF or CRLF terminator. The
/// caller must bound the streaming reader before accumulating the line.
/// No payload is validated; error presence is not a trusted failure code.
pub fn classify_line(line: &[u8]) -> Result<Incoming, Error> {
    if line.len() > MAX_LINE_BYTES {
        return Err(Error::Frame);
    }
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    if line.contains(&b'\n')
        || line.contains(&b'\r')
        || line.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{')
    {
        return Err(Error::Frame);
    }
    let e: Envelope = serde_json::from_slice(line).map_err(|_| Error::Envelope)?;
    if e.jsonrpc.as_deref().is_some_and(|v| v != "2.0") {
        return Err(Error::Envelope);
    }
    match (e.method, e.id, e.result.is_some(), e.error.is_some()) {
        (Some(method), id, false, false) if !method.is_empty() => {
            let method = Method::classify(&method);
            match id {
                None => Ok(Incoming::Notification(method)),
                Some(Value::String(s)) if !s.is_empty() => Ok(Incoming::ServerRequest(method)),
                Some(Value::Number(n)) if n.as_i64().is_some() || n.as_u64().is_some() => {
                    Ok(Incoming::ServerRequest(method))
                }
                _ => Err(Error::Envelope),
            }
        }
        (None, Some(id), result, error) if result != error && e.params.is_none() => {
            let id = id.as_u64().filter(|n| *n > 0).ok_or(Error::Envelope)?;
            if result {
                Ok(Incoming::Success(id))
            } else {
                Ok(Incoming::ErrorReply(id))
            }
        }
        _ => Err(Error::Envelope),
    }
}
