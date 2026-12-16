//! Explicit Linux monitoring loop for a trusted host. No shell, listener,
//! privilege elevation, automatic reconnection or network configuration changes.
use crate::{
    control::Coordinator,
    transport::{self, TransportHost},
};
use ai_runtime_llamacpp::rpc_inventory::{self, MAX_CAPTURE_BYTES, Observation, Query};
use std::{
    io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::AsyncReadExt,
    process::Command,
    sync::oneshot,
    time::{self, Instant, MissedTickBehavior},
};

const MAX_COMMAND: Duration = Duration::from_secs(2);
const MAX_CYCLE: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub enum Error {
    Config,
    Clock,
    Capture,
    Host(transport::Error),
    Dispatch,
}

/// Administrator-supplied executable; canonical, root-owned, non-writable
/// by group/others. The caller must trust its ancestors and namespace.
pub struct LinuxCollector {
    ip: PathBuf,
}

impl LinuxCollector {
    pub fn new(ip: &Path) -> Result<Self, Error> {
        if !ip.is_absolute() {
            return Err(Error::Config);
        }
        let ip = ip.canonicalize().map_err(|_| Error::Config)?;
        let meta = ip.metadata().map_err(|_| Error::Config)?;
        if !meta.is_file()
            || meta.uid() != 0
            || meta.mode() & 0o022 != 0
            || meta.mode() & 0o111 == 0
        {
            return Err(Error::Config);
        }
        Ok(Self { ip })
    }

    async fn command(&self, args: &[&str]) -> Result<Vec<u8>, Error> {
        let mut child = Command::new(&self.ip)
            .args(args)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| Error::Capture)?;
        let stdout = child.stdout.take().ok_or(Error::Capture)?;
        let result = time::timeout(MAX_COMMAND, async {
            let mut raw = Vec::new();
            stdout
                .take(MAX_CAPTURE_BYTES as u64 + 1)
                .read_to_end(&mut raw)
                .await?;
            if raw.len() > MAX_CAPTURE_BYTES {
                return Err(io::Error::other("capture exceeds limit"));
            }
            if !child.wait().await?.success() {
                return Err(io::Error::other("ip failed"));
            }
            Ok(raw)
        })
        .await;
        match result {
            Ok(Ok(raw)) => Ok(raw),
            _ => {
                let _ = child.start_kill();
                Err(Error::Capture)
            }
        }
    }

    pub async fn observe(&self, query: Query, observed_at: u64) -> Result<Observation, Error> {
        let addresses = self.command(&["-j", "address", "show"]).await?;
        let source = query.local.ip().to_string();
        let destination = query.peer.ip().to_string();
        let sport = query.local.port().to_string();
        let dport = query.peer.port().to_string();
        let route = self
            .command(&[
                "-j",
                "route",
                "get",
                &destination,
                "from",
                &source,
                "ipproto",
                "tcp",
                "sport",
                &sport,
                "dport",
                &dport,
            ])
            .await?;
        let inventory = rpc_inventory::linux_addresses(&addresses).map_err(|_| Error::Capture)?;
        rpc_inventory::linux_route(&inventory, &route, query, observed_at)
            .map_err(|_| Error::Capture)
    }
}

/// Monotonic origin shared with the host's control and F20 clocks.
pub struct Clock {
    base: u64,
    started: Instant,
}

impl Clock {
    pub fn new(base: u64) -> Self {
        Self {
            base,
            started: Instant::now(),
        }
    }

    pub fn now(&self) -> Result<u64, Error> {
        let elapsed =
            u64::try_from(self.started.elapsed().as_millis()).map_err(|_| Error::Clock)?;
        self.base.checked_add(elapsed).ok_or(Error::Clock)
    }
}

/// One bounded cycle. A capture failure revokes only the corresponding
/// route. A cycle timeout or host failure seals the owner and cancels all.
/// The synchronous durable writes are not preemptible by Tokio timeout.
pub async fn cycle(
    host: &mut TransportHost,
    control: &mut Coordinator,
    collector: &LinuxCollector,
    clock: &Clock,
    max_age_ms: u64,
) -> Result<(), Error> {
    let outcome = time::timeout(MAX_CYCLE, async {
        host.tick(control, clock.now()?).map_err(Error::Host)?;
        for (grant, query) in host.capture_targets() {
            let at = clock.now()?;
            let latest = collector.observe(query, at).await.ok();
            host.observe_route(control, grant, latest.as_ref(), clock.now()?, max_age_ms)
                .map_err(Error::Host)?;
        }
        Ok(())
    })
    .await;
    match outcome {
        Ok(Ok(())) => Ok(()),
        other => {
            host.request_shutdown(control).map_err(Error::Host)?;
            match other {
                Ok(Err(error)) => Err(error),
                _ => Err(Error::Capture),
            }
        }
    }
}

/// Foreground, opt-in scheduler. Dispatch callback belongs to the trusted
/// host and must persist/dispatch F20 stops; it must not block indefinitely.
/// Closing the shutdown sender is also a stop request.
pub async fn run(
    host: &mut TransportHost,
    control: &mut Coordinator,
    collector: &LinuxCollector,
    clock: &Clock,
    period: Duration,
    max_age_ms: u64,
    mut shutdown: oneshot::Receiver<()>,
    mut dispatch: impl FnMut(&mut TransportHost, &mut Coordinator, u64) -> Result<(), Error>,
) -> Result<(), Error> {
    if period < Duration::from_millis(100)
        || period > Duration::from_secs(10)
        || max_age_ms == 0
        || max_age_ms > 10_000
    {
        return Err(Error::Config);
    }
    let mut timer = time::interval(period);
    timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let result = loop {
        tokio::select! {
            biased;
            _ = &mut shutdown => break Ok(()),
            _ = timer.tick() => {}
        }
        let result = tokio::select! {
            biased;
            _ = &mut shutdown => break Ok(()),
            result = cycle(host, control, collector, clock, max_age_ms) => result,
        };
        if let Err(error) = result {
            break Err(error);
        }
        let now = match clock.now() {
            Ok(now) => now,
            Err(error) => break Err(error),
        };
        if let Err(error) = dispatch(host, control, now) {
            break Err(error);
        }
    };
    let stopped = host.request_shutdown(control);
    let dispatched = clock.now().and_then(|now| dispatch(host, control, now));
    result?;
    stopped.map_err(Error::Host)?;
    dispatched
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_relative_executable() {
        assert!(matches!(
            LinuxCollector::new(Path::new("ip")),
            Err(Error::Config)
        ));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn monotonic_clock_preserves_floor() {
        let clock = Clock::new(100);
        assert!(clock.now().is_ok_and(|now| now >= 100));
        let overflow = Clock::new(u64::MAX);
        time::sleep(Duration::from_millis(2)).await;
        assert!(matches!(overflow.now(), Err(Error::Clock)));
    }
}
