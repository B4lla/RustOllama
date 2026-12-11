//! Coalescing local observations, with no text, model output or authority.
use ai_ipc::delegation::{Correlation, Update};
use serde::Serialize;
use std::{io, time::Duration};
use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio::sync::watch;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum Progress {
    Started,
    LoadingModel,
    EvaluatingPrompt {
        prompt_tokens: u64,
    },
    Generating {
        prompt_tokens: u64,
        sampled_tokens: u64,
    },
    AwaitingReview {
        prompt_tokens: u64,
        completion_tokens: u64,
    },
    Cancelled,
    TimedOut,
    Failed,
    AuthorizationLost,
    UnconfirmedExit,
}

impl Progress {
    fn client_update(self) -> io::Result<Update> {
        let count = |value| u16::try_from(value).map_err(|_| io::ErrorKind::InvalidData.into());
        let count: fn(u64) -> io::Result<u16> = count;
        Ok(match self {
            Self::Started => Update::Started,
            Self::LoadingModel => Update::LoadingModel,
            Self::EvaluatingPrompt { prompt_tokens } => {
                Update::EvaluatingPrompt(count(prompt_tokens)?)
            }
            Self::Generating {
                prompt_tokens,
                sampled_tokens,
            } => Update::Generating {
                prompt: count(prompt_tokens)?,
                sampled: count(sampled_tokens)?,
            },
            Self::AwaitingReview {
                prompt_tokens,
                completion_tokens,
            } => Update::AwaitingReview {
                prompt: count(prompt_tokens)?,
                completion: count(completion_tokens)?,
            },
            Self::Cancelled => Update::Cancelled,
            Self::TimedOut => Update::TimedOut,
            Self::Failed => Update::Failed,
            Self::AuthorizationLost => Update::AuthorizationLost,
            Self::UnconfirmedExit => Update::UnconfirmedExit,
        })
    }

    fn is_interim(self) -> bool {
        matches!(
            self,
            Self::Started
                | Self::LoadingModel
                | Self::EvaluatingPrompt { .. }
                | Self::Generating { .. }
        )
    }
}

/// Correlation is created by the trusted gateway after its durable intent.
pub struct CorrelatedProgress {
    correlation: Correlation,
    progress: ProgressReceiver,
}

impl CorrelatedProgress {
    pub(super) fn new(correlation: Correlation, progress: ProgressReceiver) -> Self {
        Self {
            correlation,
            progress,
        }
    }

    pub async fn relay_to_native(self, pipe: impl AsyncWrite + Unpin) -> io::Result<()> {
        self.progress.relay(pipe, Some(&self.correlation)).await
    }
}

/// Trusted local UI/host only. Not a provider capability, worker handle or
/// durable receipt. Slow consumers see the latest state without backpressure.
pub struct ProgressReceiver(watch::Receiver<Progress>);

impl ProgressReceiver {
    pub fn current(&self) -> Progress {
        *self.0.borrow()
    }

    /// One-way relay for the stdin of a trusted local native client. The
    /// host supplies an inherited pipe, not an address or client request.
    /// Disconnecting or timing out never cancels the independent worker.
    pub async fn relay_to_native(self, pipe: impl AsyncWrite + Unpin) -> io::Result<()> {
        self.relay(pipe, None).await
    }

    async fn relay(
        mut self,
        mut pipe: impl AsyncWrite + Unpin,
        correlation: Option<&Correlation>,
    ) -> io::Result<()> {
        tokio::time::timeout(Duration::from_secs(35), async {
            if let Some(key) = correlation {
                pipe.write_all(&key.encode()).await?;
            }
            let mut last = None;
            let mut state = self.current();
            loop {
                if last != Some(state) {
                    let update = state.client_update()?;
                    pipe.write_all(&update.encode()?).await?;
                    if update.terminal() {
                        return pipe.shutdown().await;
                    }
                    last = Some(state);
                }
                state = self.changed().await.ok_or(io::ErrorKind::UnexpectedEof)?;
            }
        })
        .await
        .map_err(|_| io::ErrorKind::TimedOut)?
    }

    pub async fn changed(&mut self) -> Option<Progress> {
        self.0.changed().await.ok()?;
        Some(*self.0.borrow_and_update())
    }
}

pub(super) struct Publisher(watch::Sender<Progress>);

impl Publisher {
    pub fn new() -> Self {
        Self(watch::channel(Progress::Started).0)
    }

    pub fn subscribe(&self) -> ProgressReceiver {
        ProgressReceiver(self.0.subscribe())
    }

    pub fn publish(&self, value: Progress) {
        self.0.send_replace(value);
    }
}

impl Drop for Publisher {
    fn drop(&mut self) {
        // A dropped supervisor future is not evidence that the worker
        // stopped. Remove the provisional counters rather than freezing them.
        self.0.send_if_modified(|value| {
            if value.is_interim() {
                *value = Progress::UnconfirmedExit;
                true
            } else {
                false
            }
        });
    }
}
