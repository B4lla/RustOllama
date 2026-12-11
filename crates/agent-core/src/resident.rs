//! Opt-in connection between the real F02 admission pool, F06 driver and
//! authenticated local llama-server HTTP/SSE transport. Host owns process,
//! endpoint authentication, physical observations and release evidence.
//! No process launch, downloads, tool execution, automatic retry or fallback.
use crate::driver::{Driver, DriverError, Mode, ModelPin, ModelRequest, Phase, StopTarget};
use crate::journal::JournalSink;
use crate::tools::digest;
use ai_runtime::resident::{self as pool, Health, Key, Lease, Pool, Request, Start, Stop};
use ai_runtime_llamacpp::sse::Decoder;
use reqwest::{Client, header::CONTENT_TYPE};
use std::{future::Future, io, time::Duration};

#[derive(Debug)]
pub enum Error {
    Driver(DriverError),
    Pool(pool::Error),
    Invalid,
    Stale,
    State,
    Deadline,
    Cancelled,
    Revoked,
    Http,
    Rejected,
    Protocol,
    Consumer,
}
impl From<DriverError> for Error {
    fn from(e: DriverError) -> Self {
        Self::Driver(e)
    }
}
impl From<pool::Error> for Error {
    fn from(e: pool::Error) -> Self {
        Self::Pool(e)
    }
}
type Result<T> = std::result::Result<T, Error>;

/// Stable per-conversation isolation identity; length-prefix every field.
/// Host must authenticate the Scope before using it. Never reuse across
/// owners/workspaces or conversations, even if the model hash is identical.
pub fn isolation_scope(scope: &ai_tool_broker::Scope) -> [u8; 32] {
    let mut bytes = b"agent-resident/scope/v1\0".to_vec();
    let mut field = |value: Option<&str>| match value {
        Some(s) => {
            bytes.push(1);
            bytes.extend_from_slice(&(s.len() as u64).to_le_bytes());
            bytes.extend_from_slice(s.as_bytes());
        }
        None => bytes.push(0),
    };
    field(Some(scope.owner.as_str()));
    field(Some(scope.workspace.as_str()));
    field(scope.project.as_ref().map(|s| s.as_str()));
    field(scope.conversation.as_ref().map(|s| s.as_str()));
    digest(&bytes)
}
/// Bind effective host configuration to tokenizer/template and the chat
/// mode. Host computes the supplied config digest from actual configuration.
pub fn configuration(pin: &ModelPin, effective: [u8; 32]) -> [u8; 32] {
    let mut bytes = b"agent-resident/config/v1\0".to_vec();
    bytes.extend_from_slice(&effective);
    bytes.extend_from_slice(&pin.tokenizer);
    bytes.extend_from_slice(&pin.template);
    bytes.push(match pin.mode {
        Mode::ChatOnly => 0,
        Mode::Structured => 1,
    });
    digest(&bytes)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Queued,
    // Keep the 272-byte start ticket out of the hot state representation.
    Starting(Box<Start>),
    Leased(Lease),
    Streaming(Lease),
    Drained(Lease),
    Stopping(Stop),
    Finished,
}

/// This handle is non-cloneable and owns the exact prompt until transport.
/// A shared Pool remains under the external supervisor's authority; dispatch
/// events must be routed to the matching request, not consumed by another run.
pub struct ResidentTurn {
    epoch: [u8; 32],
    request_id: u64,
    request: Option<ModelRequest>,
    binding: crate::driver::ModelBinding,
    key: Key,
    origin_ms: u64,
    deadline_ms: u64,
    state: State,
}
#[cfg(feature = "agent-browser-local-lab")]
mod browser;

#[cfg(feature = "agent-browser-local-lab")]
pub use browser::{browser_binding, BrowserSelection};

impl ResidentTurn {
    pub fn enqueue<S: JournalSink>(
        driver: &mut Driver<S>,
        pool: &mut Pool,
        now: u64,
        origin_ms: u64,
        request: ModelRequest,
        effective: [u8; 32],
        admission: Request,
    ) -> Result<Self> {
        let elapsed = now.checked_sub(origin_ms).ok_or(Error::Invalid)?;
        driver.tick(elapsed)?;
        let deadline = origin_ms
            .checked_add(request.deadline_ms)
            .ok_or(Error::Invalid)?;
        if driver.model_pin().mode != Mode::ChatOnly
            || request.binding.model != *driver.model_pin()
            || driver.stop_target() != Some(StopTarget::Model(request.binding.clone()))
            || driver.harness().turn != Some(request.turn)
            || request.deadline_ms != driver.harness().limits.deadline_ms
            || digest(request.text.as_bytes()) != request.binding.prompt_hash
            || effective == [0; 32]
            || admission.key.model != request.binding.model.model
            || admission.key.runtime != request.binding.model.runtime
            || admission.key.isolation_scope != isolation_scope(&driver.harness().scope)
            || admission.key.configuration != configuration(&request.binding.model, effective)
            || admission.queue_deadline_ms > deadline
            || admission.lease_ms > deadline.saturating_sub(now)
            || request.turn.max_output > 8192
        {
            // The owned request cannot be retried after a rejected
            // admission. Do not strand an active model turn.
            if driver.stop_target() == Some(StopTarget::Model(request.binding.clone())) {
                driver.interrupt(elapsed)?;
            }
            return Err(Error::Invalid);
        }
        let request_id = match pool.enqueue(now, admission) {
            Ok(id) => id,
            Err(e) => {
                driver.interrupt(elapsed)?;
                return Err(e.into());
            }
        };
        Ok(Self {
            epoch: pool.epoch(),
            request_id,
            binding: request.binding.clone(),
            request: Some(request),
            key: admission.key,
            origin_ms,
            deadline_ms: deadline,
            state: State::Queued,
        })
    }
    pub fn request_id(&self) -> u64 {
        self.request_id
    }
    pub fn state(&self) -> &State {
        &self.state
    }

    /// The external supervisor has positively observed process exit and
    /// released the exact stop ticket in the pool. Absence of the old
    /// runner is only meaningful in the same pool epoch; no PID guessing.
    pub fn confirm_stopped(&mut self, pool: &Pool) -> Result<()> {
        self.verify_pool(pool)?;
        let State::Stopping(stop) = self.state else {
            return Err(Error::State);
        };
        if pool.views().iter().any(|r| r.runner == stop.runner) {
            return Err(Error::State);
        }
        self.state = State::Finished;
        Ok(())
    }
    fn elapsed(&self, now: u64) -> Result<u64> {
        now.checked_sub(self.origin_ms).ok_or(Error::Invalid)
    }
    fn verify_pool(&self, pool: &Pool) -> Result<()> {
        if pool.epoch() != self.epoch {
            return Err(Error::Stale);
        }
        Ok(())
    }
    fn verify_driver<S: JournalSink>(&self, driver: &Driver<S>) -> Result<()> {
        if driver.stop_target() != Some(StopTarget::Model(self.binding.clone())) {
            return Err(Error::Stale);
        }
        Ok(())
    }
    fn live<S: JournalSink>(
        &self,
        driver: &mut Driver<S>,
        pool: &mut Pool,
        now: u64,
        lease: Lease,
    ) -> Result<()> {
        self.verify_pool(pool)?;
        self.verify_driver(driver)?;
        driver.tick(self.elapsed(now)?)?;
        if now >= self.deadline_ms || now >= lease.deadline_ms {
            pool.advance(now)?;
            return Err(Error::Deadline);
        }
        pool.check_lease(now, lease, self.key)?;
        Ok(())
    }

    /// The external supervisor is the sole consumer of pool.dispatch. It
    /// routes Start/Lease/Expired events; unrelated events are rejected without
    /// consuming this turn. Blocked leaves the request queued.
    pub fn accept_dispatch<S: JournalSink>(
        &mut self,
        driver: &mut Driver<S>,
        pool: &mut Pool,
        now: u64,
        event: &pool::Dispatch,
    ) -> Result<()> {
        self.verify_pool(pool)?;
        self.verify_driver(driver)?;
        if self.state != State::Queued {
            return Err(Error::State);
        }
        match event {
            pool::Dispatch::Start(start)
                if start.request_id == self.request_id && start.key == self.key =>
            {
                pool.check_start(now, **start)?;
                self.state = State::Starting(Box::new(**start));
            }
            pool::Dispatch::Lease(lease) if lease.request_id == self.request_id => {
                pool.check_lease(now, *lease, self.key)?;
                self.state = State::Leased(*lease);
            }
            pool::Dispatch::Blocked { request_id, .. } if *request_id == self.request_id => {}
            pool::Dispatch::Expired { request_id } if *request_id == self.request_id => {
                self.request = None;
                self.state = State::Finished;
                driver.interrupt(self.elapsed(now)?)?;
                return Err(Error::Deadline);
            }
            _ => return Err(Error::Stale),
        }
        // State is set before this check so cancellation can still identify
        // an admitted start/lease when the run deadline has elapsed.
        driver.tick(self.elapsed(now)?)?;
        Ok(())
    }
    pub fn ready<S: JournalSink>(
        &mut self,
        driver: &mut Driver<S>,
        pool: &mut Pool,
        now: u64,
        health: Health,
    ) -> Result<()> {
        self.verify_pool(pool)?;
        self.verify_driver(driver)?;
        let State::Starting(start) = &self.state else {
            return Err(Error::State);
        };
        let start = **start;
        if health.runner != start.runner {
            return Err(Error::Stale);
        }
        driver.tick(self.elapsed(now)?)?;
        let ready = match pool.report_ready(now, start, health) {
            Ok(ready) => ready,
            Err(error) => {
                self.abort(driver, pool, now)?;
                return Err(error.into());
            }
        };
        match ready {
            pool::Ready::Granted(lease) => {
                self.state = State::Leased(lease);
                Ok(())
            }
            pool::Ready::BudgetChanged => {
                self.request = None;
                self.state = State::Finished;
                driver.interrupt(self.elapsed(now)?)?;
                Err(Error::Pool(pool::Error::Capacity))
            }
        }
    }

    /// Endpoint identity and credentials must come from the supervisor that
    /// owns this exact runner. No arbitrary URL, redirects or proxies.
    /// Stream is the existing runtime SSE implementation; no fabricated
    /// token counts and no conversion of text into tool proposals.
    pub async fn send<S: JournalSink, C: Future<Output = ()>>(
        &mut self,
        driver: &mut Driver<S>,
        pool: &mut Pool,
        endpoint: &Endpoint,
        now: impl FnMut() -> u64,
        live: impl Fn() -> bool,
        cancel: C,
    ) -> Result<()> {
        self.send_observed(driver, pool, endpoint, now, live, cancel, |_| {})
            .await
    }

    /// Same guarded transport, with synchronous backpressure for a trusted
    /// host display observer. Each callback borrows the current bounded text
    /// buffer after the driver accepted a text event. It is not a receipt or
    /// completed answer. A slow observer delays generation and deadline checks.
    #[allow(clippy::too_many_arguments)]
    pub async fn send_observed<S: JournalSink, C: Future<Output = ()>>(
        &mut self,
        driver: &mut Driver<S>,
        pool: &mut Pool,
        endpoint: &Endpoint,
        mut now: impl FnMut() -> u64,
        live: impl Fn() -> bool,
        cancel: C,
        mut observe: impl FnMut(crate::driver::StreamPreview<'_>),
    ) -> Result<()> {
        let State::Leased(lease) = self.state else {
            return Err(Error::State);
        };
        let started = now();
        if let Err(error) = self.live(driver, pool, started, lease) {
            // Do not stop a different pool incarnation or a newer lease.
            if self.verify_pool(pool).is_ok() {
                let _ = self.abort(driver, pool, started);
            }
            return Err(error);
        }
        if endpoint.runner != lease.runner || endpoint.key != self.key {
            self.abort(driver, pool, started)?;
            return Err(Error::Stale);
        }
        if !live() {
            self.abort(driver, pool, started)?;
            return Err(Error::Revoked);
        }
        let request = self.request.take().ok_or(Error::State)?;
        let deadline = self.deadline_ms.min(lease.deadline_ms);
        self.state = State::Streaming(lease);
        // Once polled, dropping the future is an ambiguous transport end.
        // Keep the supervisor stop ticket and reservation even if the caller
        // abandons the future instead of resolving its cancellation signal.
        let mut guard = StreamingGuard {
            turn: self,
            driver,
            pool,
            last_ms: started,
            armed: true,
        };
        let turn = &mut *guard.turn;
        let driver = &mut *guard.driver;
        let pool = &mut *guard.pool;
        let last_ms = &mut guard.last_ms;
        let mut clock = || {
            let timestamp = now();
            *last_ms = (*last_ms).max(timestamp);
            timestamp
        };
        let work = async {
            let wire = serde_json::json!({"model":&endpoint.alias,"messages":[{"role":"user","content":&request.text}],
                "stream":true,"stream_options":{"include_usage":true},"max_tokens":request.turn.max_output});
            let send = endpoint
                .client
                .post(format!(
                    "http://127.0.0.1:{}/v1/chat/completions",
                    endpoint.port
                ))
                .bearer_auth(&endpoint.key_secret)
                .json(&wire)
                .send();
            tokio::pin!(send);
            let mut response = loop {
                tokio::select! {
                    r=&mut send=>break r.map_err(|_|Error::Http)?,
                    _=tokio::time::sleep(Duration::from_millis(50))=>{
                        if !live() { return Err(Error::Revoked); }
                        turn.live(driver,pool,clock(),lease)?;
                    }
                }
            };
            if !response.status().is_success() {
                return Err(Error::Rejected);
            }
            if !response
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|s| {
                    s.split(';')
                        .next()
                        .is_some_and(|t| t.trim().eq_ignore_ascii_case("text/event-stream"))
                })
            {
                return Err(Error::Protocol);
            }
            let mut decoder = Decoder::default();
            loop {
                let read = response.chunk();
                tokio::pin!(read);
                let chunk = loop {
                    tokio::select! {
                        r=&mut read=>break r.map_err(|_|Error::Http)?,
                        _=tokio::time::sleep(Duration::from_millis(50))=>{
                            if !live() { return Err(Error::Revoked); }
                            turn.live(driver,pool,clock(),lease)?;
                        }
                    }
                };
                let Some(chunk) = chunk else {
                    break;
                };
                if !live() {
                    return Err(Error::Revoked);
                }
                let timestamp = clock();
                turn.live(driver, pool, timestamp, lease)?;
                let elapsed = turn.elapsed(timestamp)?;
                let mut consumer_failed = false;
                let mut revoked = false;
                decoder
                    .push(&chunk, |event| {
                        let text_event = matches!(&event, ai_runtime::StreamEvent::Text { .. });
                        let line = serde_json::to_vec(&event).map_err(io::Error::other)?;
                        driver
                            .chat_line(elapsed, &turn.binding, &line)
                            .map_err(|_| {
                                consumer_failed = true;
                                io::Error::other("agent rejected stream event")
                            })?;
                        if text_event {
                            if !live() {
                                revoked = true;
                                return Err(io::Error::other(
                                    "agent display authorization revoked",
                                ));
                            }
                            if let Some(preview) = driver.stream_preview() {
                                observe(preview);
                            }
                        }
                        Ok(())
                    })
                    .map_err(|_| {
                        if revoked {
                            Error::Revoked
                        } else if consumer_failed {
                            Error::Consumer
                        } else {
                            Error::Protocol
                        }
                    })?;
            }
            decoder.finish().map_err(|_| Error::Protocol)?;
            if !live() {
                return Err(Error::Revoked);
            }
            turn.live(driver, pool, clock(), lease)?;
            Ok(())
        };
        let outcome = tokio::select! {
            biased;
            _=cancel=>Err(Error::Cancelled),
            r=tokio::time::timeout(Duration::from_millis(deadline-started),work)=>r.unwrap_or(Err(Error::Deadline)),
        };
        let result = match outcome {
            Ok(()) => {
                turn.state = State::Drained(lease);
                Ok(())
            }
            Err(error) => {
                // HTTP cancellation does not prove generation stopped.
                // Keep reservation charged and surface stop to supervisor.
                match turn.abort(driver, pool, clock()) {
                    Ok(_) => Err(error),
                    Err(stop_error) => Err(stop_error),
                }
            }
        };
        guard.armed = matches!(guard.turn.state, State::Streaming(_));
        result
    }

    /// Positive supervisor observation that generation ended and runner is
    /// healthy. SSE Done/EOF alone never releases the lease. Only then make
    /// final candidate available for the independent trusted reviewer.
    pub fn complete<S: JournalSink>(
        &mut self,
        driver: &mut Driver<S>,
        pool: &mut Pool,
        now: u64,
        health: Health,
    ) -> Result<()> {
        let State::Drained(lease) = self.state else {
            return Err(Error::State);
        };
        if let Err(error) = self.live(driver, pool, now, lease) {
            if self.verify_pool(pool).is_ok() {
                let _ = self.abort(driver, pool, now);
            }
            return Err(error);
        }
        if let Err(error) = pool.finish(now, lease, pool::Finish::Completed, Some(health)) {
            // Bad health quarantines the runner. Preserve the stop state
            // instead of leaving the model turn active with an unusable lease.
            self.abort(driver, pool, now)?;
            return Err(error.into());
        }
        self.state = State::Finished;
        driver.chat_response_end(self.elapsed(now)?, &self.binding, true)?;
        Ok(())
    }

    /// Stop is an instruction for the physical supervisor, not proof of
    /// termination. On failure retain state for an explicit later stop.
    /// Never stop a different request that reused the runner.
    pub fn abort<S: JournalSink>(
        &mut self,
        driver: &mut Driver<S>,
        pool: &mut Pool,
        now: u64,
    ) -> Result<Option<Stop>> {
        self.verify_pool(pool)?;
        // A previously completed handle cannot interrupt final review,
        // a subsequent turn, or another run sharing the same Driver type.
        if self.state == State::Finished {
            return Ok(None);
        }
        if driver.harness().run != self.binding.run {
            return Err(Error::Stale);
        }
        if driver.stop_target().is_some()
            && driver.stop_target() != Some(StopTarget::Model(self.binding.clone()))
        {
            return Err(Error::Stale);
        }
        self.request = None;
        // First record logical interruption, then request physical stop.
        // If journaling fails, still request the stop before returning error.
        let interrupted = if !matches!(driver.phase(), Phase::Terminal(_) | Phase::StorageFailed) {
            driver.interrupt(self.elapsed(now)?)
        } else {
            Ok(())
        };
        let result = match &self.state {
            State::Queued => {
                pool.cancel_queued(now, self.request_id)?;
                self.state = State::Finished;
                None
            }
            State::Starting(start) => Some(self.stop_runner(pool, now, start.runner)?),
            State::Leased(lease) | State::Streaming(lease) | State::Drained(lease) => {
                Some(self.stop_runner(pool, now, lease.runner)?)
            }
            State::Stopping(stop) => Some(*stop),
            State::Finished => None,
        };
        if let Some(stop) = result {
            self.state = State::Stopping(stop);
        }
        interrupted?;
        Ok(result)
    }
    fn stop_runner(&self, pool: &mut Pool, now: u64, runner: pool::RunnerId) -> Result<Stop> {
        pool.advance(now)?;
        let view = pool
            .views()
            .into_iter()
            .find(|r| r.runner == runner)
            .ok_or(Error::Stale)?;
        if view.last_request_id != self.request_id || view.key != self.key {
            return Err(Error::Stale);
        }
        match view.phase {
            pool::Phase::Starting | pool::Phase::Busy => {
                Ok(pool.cancel_active(now, runner, self.request_id)?)
            }
            pool::Phase::Quarantined => Ok(pool.stop_idle_or_uncertain(now, runner)?),
            _ => Err(Error::State),
        }
    }
}

// No async work or new wall-clock sample in Drop. The last observed
// monotonic time is enough to record a best-effort stop for this exact lease.
// A failed stop remains visible as Streaming; never manufacture release.
struct StreamingGuard<'a, S: JournalSink> {
    turn: &'a mut ResidentTurn,
    driver: &'a mut Driver<S>,
    pool: &'a mut Pool,
    last_ms: u64,
    armed: bool,
}
impl<S: JournalSink> Drop for StreamingGuard<'_, S> {
    fn drop(&mut self) {
        if self.armed {
            let _ = self.turn.abort(self.driver, self.pool, self.last_ms);
        }
    }
}

pub struct Endpoint {
    client: Client,
    runner: pool::RunnerId,
    key: Key,
    port: u16,
    alias: String,
    key_secret: String,
}
impl Endpoint {
    /// Explicit trusted host attachment; key must have been provisioned and
    /// authentication tested by the supervisor. No secrets in Debug or errors.
    pub fn new(
        runner: pool::RunnerId,
        key: Key,
        port: u16,
        alias: String,
        key_secret: String,
    ) -> Result<Self> {
        if port < 1024
            || alias.is_empty()
            || alias.len() > 128
            || !alias
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            || key_secret.len() != 64
            || !key_secret.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(Error::Invalid);
        }
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(2))
            .build()
            .map_err(|_| Error::Http)?;
        Ok(Self {
            client,
            runner,
            key,
            port,
            alias,
            key_secret,
        })
    }
}
