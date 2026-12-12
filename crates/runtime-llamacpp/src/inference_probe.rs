//! Bounded llama-server loopback probe shared by F00c and F24.
//! Model aliases, HTTP authentication and server usage reports are not proof
//! of model bytes, effective placement, exact token timing or physical cleanup.
use crate::sse::Decoder;
use ai_runtime::{ReportedUsage, StreamEvent, validate_prompt};
use reqwest::{Client, Response, StatusCode};
use serde_json::{Value, json};
use std::{io, time::{Duration, Instant}};

const MAX_MODELS_BYTES: usize = 64 * 1024;
const MAX_MODELS: usize = 32;
const MAX_GENERATION: Duration = Duration::from_secs(1800);
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

fn failure(message: &'static str) -> io::Error { io::Error::other(message) }

/// Fixed loopback endpoint. No proxy, redirects, supplied URL or arbitrary
/// network destinations. The key is not printed or exposed in Debug.
pub struct Endpoint {
    client: Client,
    base: String,
    port: u16,
    alias: String,
    key: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Readiness { Pending, Ready }

impl Endpoint {
    pub fn new(port: u16, alias: &str, key: String) -> io::Result<Self> {
        if port < 1024 || alias.is_empty() || alias.len() > 128
            || !alias.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            || key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(failure("invalid reviewed loopback endpoint"));
        }
        let client = Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none())
            .connect_timeout(PROBE_TIMEOUT).build().map_err(|_| failure("HTTP client init failed"))?;
        Ok(Self { client, base: format!("http://127.0.0.1:{port}"), port, alias: alias.into(), key })
    }

    pub fn port(&self) -> u16 { self.port }
    pub fn alias(&self) -> &str { &self.alias }

    #[cfg(all(target_os = "linux", feature = "f24-experiments", feature = "rpc-journal"))]
    pub(crate) fn matches_key(&self, candidate: &[u8]) -> bool {
        candidate.len() == self.key.len()
            && candidate.iter().zip(self.key.as_bytes()).fold(0u8, |diff, (a, b)| diff | (a ^ b)) == 0
    }

    /// One bounded health/authentication/model-list probe. 503 and initial
    /// connection failure are pending, not proof of failure or absence.
    /// The caller must independently verify socket/process/model ownership.
    pub async fn ready_once(&self) -> io::Result<Readiness> {
        let response = self.client.get(format!("{}/health", self.base))
            .timeout(PROBE_TIMEOUT).send().await;
        match response {
            Ok(r) if r.status() == StatusCode::OK => {},
            Ok(r) if r.status() == StatusCode::SERVICE_UNAVAILABLE => return Ok(Readiness::Pending),
            Ok(_) => return Err(failure("unexpected runtime health status")),
            Err(e) if e.is_connect() || e.is_timeout() => return Ok(Readiness::Pending),
            Err(_) => return Err(failure("health transport failed")),
        }
        // Never send the actual prompt to an unauthenticated route.
        let denied = self.client.post(format!("{}/v1/chat/completions", self.base))
            .timeout(PROBE_TIMEOUT)
            .json(&json!({"model":self.alias,"messages":[{"role":"user","content":"auth probe"}],
                "max_tokens":1,"stream":false})).send().await
            .map_err(|_| failure("auth probe failed"))?;
        if !matches!(denied.status(), StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
            return Err(failure("runtime does not enforce expected generation authentication"));
        }
        let allowed = self.client.get(format!("{}/v1/models", self.base))
            .timeout(PROBE_TIMEOUT).bearer_auth(&self.key).send().await
            .map_err(|_| failure("model discovery failed"))?;
        if allowed.status() != StatusCode::OK {
            return Err(failure("authenticated model endpoint not ready"));
        }
        let body = bounded_body(allowed, MAX_MODELS_BYTES).await?;
        check_models(&body, &self.alias)?;
        Ok(Readiness::Ready)
    }

    /// One text-only chat measurement, no implicit retries, tools or fallback.
    /// First text is a client-observed latency proxy, not exact token timing.
    /// Server usage is reported separately and never synthesized from bytes.
    pub async fn generate(&self, prompt: &str, max_output: u32, deadline: Duration,
        emit: impl FnMut(StreamEvent) -> io::Result<()>) -> io::Result<Measurement> {
        validate_prompt(prompt).map_err(io::Error::other)?;
        let body = json!({"model":self.alias,"messages":[{"role":"user","content":prompt}],
            "stream":true,"stream_options":{"include_usage":true},"max_tokens":max_output});
        self.generate_body(body, max_output, deadline, emit).await
    }

    /// The F24 lab uses a narrow versioned greedy-chat workload, not
    /// arbitrary JSON or server-default sampling parameters.
    #[cfg(all(feature = "f24-experiments", feature = "rpc-journal"))]
    pub async fn generate_reviewed(&self, workload: &ReviewedWorkload, deadline: Duration,
        emit: impl FnMut(StreamEvent) -> io::Result<()>) -> io::Result<Measurement> {
        self.generate_body(workload.body(&self.alias), workload.max_output, deadline, emit).await
    }

    async fn generate_body(&self, body: Value, max_output: u32, deadline: Duration,
        mut emit: impl FnMut(StreamEvent) -> io::Result<()>) -> io::Result<Measurement> {
        if !(1..=8192).contains(&max_output) || deadline.is_zero() || deadline > MAX_GENERATION {
            return Err(failure("invalid generation bounds"));
        }
        tokio::time::timeout(deadline, async {
            let start = Instant::now();
            let mut response = self.client.post(format!("{}/v1/chat/completions", self.base))
                .bearer_auth(&self.key)
                .json(&body)
                .send().await.map_err(|_| failure("chat transport failed"))?;
            if !response.status().is_success() {
                return Err(failure("runtime rejected chat request"));
            }
            if !response.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.split(';').next().is_some_and(|m| m.trim().eq_ignore_ascii_case("text/event-stream"))) {
                return Err(failure("runtime did not return SSE"));
            }
            let mut decoder = Decoder::default();
            let mut measured = Meter::default();
            while let Some(chunk) = response.chunk().await.map_err(|_| failure("stream transport interrupted"))? {
                decoder.push(&chunk, |event| {
                    measured.event(&event, start.elapsed(), max_output)?;
                    emit(event)
                })?;
            }
            decoder.finish()?;
            measured.finish(start.elapsed())
        }).await.map_err(|_| failure("generation deadline exceeded"))?
    }
}

/// Canonical v1 lab workload. The approved step.work must equal digest().
/// No temperature float, arbitrary extra JSON, tool calls, remote URLs,
/// template overrides or token-count inference. The actual chat template,
/// tokenizer, cache state and runtime configuration remain separately
/// reviewed host prerequisites. The prompt is never included in Debug.
#[cfg(all(feature = "f24-experiments", feature = "rpc-journal"))]
pub struct ReviewedWorkload {
    model: [u8; 32],
    prompt: String,
    context: u32,
    max_output: u32,
    seed: u32,
}
#[cfg(all(feature = "f24-experiments", feature = "rpc-journal"))]
impl ReviewedWorkload {
    pub fn new(model: [u8; 32], prompt: String, context: u32, max_output: u32, seed: u32)
        -> io::Result<Self> {
        validate_prompt(&prompt).map_err(io::Error::other)?;
        if model == [0; 32] || !(128..=131_072).contains(&context)
            || !(1..=8192).contains(&max_output) || max_output >= context {
            return Err(failure("invalid reviewed workload"));
        }
        Ok(Self { model, prompt, context, max_output, seed })
    }
    pub fn model(&self) -> [u8; 32] { self.model }
    pub fn context(&self) -> u32 { self.context }
    pub fn max_output(&self) -> u32 { self.max_output }
    pub fn digest(&self) -> io::Result<[u8; 32]> {
        use sha2::{Digest, Sha256};
        // Explicit typed tuple, domain-separated and versioned. Alias,
        // timeout and hardware are not logical workload inputs.
        let bytes = serde_json::to_vec(&("f24-greedy-chat-workload-v1",
            self.model, &self.prompt, self.context, self.max_output, self.seed, 0u32))
            .map_err(|_| failure("workload encoding failed"))?;
        Ok(Sha256::digest(bytes).into())
    }
    fn body(&self, alias: &str) -> Value {
        json!({"model":alias,"messages":[{"role":"user","content":self.prompt}],
            "stream":true,"stream_options":{"include_usage":true},
            "max_tokens":self.max_output,"temperature":0,"seed":self.seed})
    }
    pub fn accepts_usage(&self, measurement: &Measurement) -> bool {
        measurement.complete_usage().is_some_and(|(prompt, output)|
            output <= u64::from(self.max_output)
            && prompt.checked_add(output).is_some_and(|n| n <= u64::from(self.context)))
    }
}

async fn bounded_body(mut response: Response, max: usize) -> io::Result<Vec<u8>> {
    if response.content_length().is_some_and(|n| n > max as u64) {
        return Err(failure("model listing too large"));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| failure("model listing interrupted"))? {
        if chunk.len() > max.saturating_sub(bytes.len()) {
            return Err(failure("model listing too large"));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}
fn check_models(bytes: &[u8], alias: &str) -> io::Result<()> {
    let v: Value = serde_json::from_slice(bytes).map_err(|_| failure("invalid model listing"))?;
    let data = v.get("data").and_then(Value::as_array).ok_or_else(|| failure("invalid model listing"))?;
    if data.is_empty() || data.len() > MAX_MODELS { return Err(failure("invalid model listing")); }
    let mut ids = std::collections::BTreeSet::new();
    for row in data {
        let id = row.get("id").and_then(Value::as_str).ok_or_else(|| failure("invalid model id"))?;
        if id.is_empty() || id.len() > 512 || !ids.insert(id) {
            return Err(failure("invalid model listing"));
        }
    }
    if !ids.contains(alias) { return Err(failure("expected model alias not served")); }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Measurement {
    pub elapsed_micros: u64,
    pub first_text_micros: Option<u64>,
    pub usage_reported: Option<ReportedUsage>,
}
impl Measurement {
    /// F24 cannot use incomplete or internally inconsistent token counts.
    /// Still a server report; independent authentication remains necessary.
    pub fn complete_usage(&self) -> Option<(u64, u64)> {
        let usage = self.usage_reported?;
        let prompt = usage.prompt_tokens?;
        let output = usage.completion_tokens?;
        let total = usage.total_tokens?;
        (prompt > 0 && output > 0 && prompt.checked_add(output) == Some(total))
            .then_some((prompt, output))
    }
}
#[derive(Default)]
struct Meter {
    first: Option<u64>,
    last: u64,
    usage: Option<ReportedUsage>,
    finished: bool,
    done: bool,
}
fn micros(d: Duration) -> io::Result<u64> {
    u64::try_from(d.as_micros()).map_err(|_| failure("timing overflow"))
}
impl Meter {
    fn event(&mut self, event: &StreamEvent, at: Duration, max: u32) -> io::Result<()> {
        let now = micros(at)?;
        if self.done || now < self.last { return Err(failure("inconsistent stream timing")); }
        self.last = now;
        match event {
            StreamEvent::Text { content } => {
                if self.finished || content.is_empty() { return Err(failure("invalid text event")); }
                if self.first.is_none() { self.first = Some(now); }
            }
            StreamEvent::Finish { .. } => {
                if self.finished { return Err(failure("duplicate finish")); }
                self.finished = true;
            }
            StreamEvent::Usage { usage } => {
                if !self.finished || self.usage.is_some()
                    || usage.completion_tokens.is_some_and(|n| n > u64::from(max))
                    || match (usage.prompt_tokens, usage.completion_tokens, usage.total_tokens) {
                        (Some(p), Some(c), Some(t)) => p.checked_add(c) != Some(t),
                        _ => false,
                    } {
                    return Err(failure("invalid or duplicate usage"));
                }
                self.usage = Some(*usage);
            }
            StreamEvent::Done => {
                if !self.finished { return Err(failure("stream incomplete")); }
                self.done = true;
            }
        }
        Ok(())
    }
    fn finish(self, at: Duration) -> io::Result<Measurement> {
        let elapsed = micros(at)?;
        if !self.done || !self.finished || elapsed < self.last || elapsed == 0 {
            return Err(failure("stream incomplete"));
        }
        Ok(Measurement { elapsed_micros: elapsed, first_text_micros: self.first,
            usage_reported: self.usage })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(all(feature = "f24-experiments", feature = "rpc-journal"))]
    #[test]
    fn reviewed_workload_digest_binds_actual_prompt_seed_and_limits() -> io::Result<()> {
        let work = |p: &str, ctx, max, seed| ReviewedWorkload::new([1;32], p.into(), ctx, max, seed);
        let a = work("same", 2048, 64, 42)?;
        assert_eq!(a.digest()?, work("same", 2048, 64, 42)?.digest()?);
        for b in [work("different",2048,64,42)?, work("same",4096,64,42)?,
            work("same",2048,65,42)?, work("same",2048,64,43)?] {
            assert_ne!(a.digest()?, b.digest()?);
        }
        assert_eq!(a.body("local")["seed"].as_u64(), Some(42));
        assert_eq!(a.body("local")["temperature"].as_u64(), Some(0));
        assert!(work("same",128,128,42).is_err());
        let measurement = Measurement { elapsed_micros: 10, first_text_micros: Some(1),
            usage_reported: Some(ReportedUsage { prompt_tokens: Some(2048),
                completion_tokens: Some(1), total_tokens: Some(2049) }) };
        assert!(!a.accepts_usage(&measurement));
        Ok(())
    }
    #[test]
    fn exact_alias_and_bounded_unique_models() {
        assert!(check_models(br#"{"data":[{"id":"lab-local"}]}"#, "lab-local").is_ok());
        for bad in [br#"{"data":[{"id":"other"}]}"#.as_slice(),
            br#"{"data":[{"id":"lab-local"},{"id":"lab-local"}]}"#,
            br#"{"data":[]}"#, br#"{"data":[{"id":3}]}"#] {
            assert!(check_models(bad, "lab-local").is_err());
        }
    }
    #[test]
    fn completed_stream_preserves_first_text_and_actual_reported_usage() -> io::Result<()> {
        let mut m = Meter::default();
        m.event(&StreamEvent::Text { content: "a".into() }, Duration::from_micros(20), 8)?;
        m.event(&StreamEvent::Finish { reason: "stop".into() }, Duration::from_micros(30), 8)?;
        let usage = ReportedUsage { prompt_tokens: Some(5), completion_tokens: Some(2), total_tokens: Some(7) };
        m.event(&StreamEvent::Usage { usage }, Duration::from_micros(31), 8)?;
        m.event(&StreamEvent::Done, Duration::from_micros(32), 8)?;
        let v = m.finish(Duration::from_micros(40))?;
        assert_eq!(v.first_text_micros, Some(20));
        assert_eq!(v.complete_usage(), Some((5, 2)));
        assert_eq!(v.elapsed_micros, 40);
        Ok(())
    }
    #[test]
    fn incomplete_or_conflicting_usage_not_accepted() -> io::Result<()> {
        assert!(Meter::default().finish(Duration::from_secs(1)).is_err());
        let mut m = Meter::default();
        m.event(&StreamEvent::Finish { reason: "length".into() }, Duration::from_micros(2), 8)?;
        let wrong = ReportedUsage { prompt_tokens: Some(5), completion_tokens: Some(9), total_tokens: Some(14) };
        assert!(m.event(&StreamEvent::Usage { usage: wrong }, Duration::from_micros(3), 8).is_err());
        let missing = ReportedUsage::default();
        m.event(&StreamEvent::Usage { usage: missing }, Duration::from_micros(3), 8)?;
        assert!(m.event(&StreamEvent::Usage { usage: missing }, Duration::from_micros(4), 8).is_err());
        m.event(&StreamEvent::Done, Duration::from_micros(5), 8)?;
        assert_eq!(m.finish(Duration::from_micros(6))?.complete_usage(), None);
        Ok(())
    }
}
