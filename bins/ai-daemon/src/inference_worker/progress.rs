//! Coalescing local observations, with no text, model output or authority.
use serde::Serialize;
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

/// Trusted local UI/host only. Not a provider capability, worker handle or
/// durable receipt. Slow consumers see the latest state without backpressure.
pub struct ProgressReceiver(watch::Receiver<Progress>);

impl ProgressReceiver {
    pub fn current(&self) -> Progress {
        *self.0.borrow()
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
