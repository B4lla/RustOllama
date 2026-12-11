//! Independent laboratory contracts. No hardware claims, network or process I/O.
pub mod accelerator;
pub mod accelerator_routing;
pub mod accelerator_journal;
pub mod accelerator_session;
pub mod artifact_cache;
pub mod auxiliary_dispatch;
pub mod auxiliary_task;
#[cfg(feature = "native-probe-lab")]
pub mod native_probe;
#[cfg(feature = "native-probe-lab")]
pub mod openvino_auxiliary;
pub mod openvino_probe;
pub mod resident;
use serde::Serialize;
use std::{fmt, time::Duration};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendRequest {
    Cpu,
    Cuda,
    Vulkan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigError {
    Context,
    OutputBudget,
    Threads,
    Layers,
    Deadline,
    Prompt,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid laboratory configuration: {self:?}")
    }
}
impl std::error::Error for ConfigError {}

/// Explicit parameters; limits below are defensive laboratory caps, not hardware estimates.
#[derive(Debug, Clone, Copy)]
pub struct Profile {
    pub backend: BackendRequest,
    pub context: u32,
    pub max_output: u32,
    pub threads: u32,
    pub gpu_layers: u32,
    pub startup_deadline: Duration,
    pub generation_deadline: Duration,
}

impl Profile {
    pub fn validate(self) -> Result<Self, ConfigError> {
        if !(128..=131_072).contains(&self.context) {
            return Err(ConfigError::Context);
        }
        if self.max_output == 0 || self.max_output >= self.context || self.max_output > 8192 {
            return Err(ConfigError::OutputBudget);
        }
        if !(1..=256).contains(&self.threads) {
            return Err(ConfigError::Threads);
        }
        if self.gpu_layers > 1024
            || (self.backend == BackendRequest::Cpu && self.gpu_layers != 0)
            || (self.backend != BackendRequest::Cpu && self.gpu_layers == 0)
        {
            return Err(ConfigError::Layers);
        }
        let max = Duration::from_secs(1800);
        if self.startup_deadline.is_zero()
            || self.generation_deadline.is_zero()
            || self.startup_deadline > max
            || self.generation_deadline > max
        {
            return Err(ConfigError::Deadline);
        }
        Ok(self)
    }
}

pub const MAX_PROMPT_BYTES: usize = 64 * 1024;

pub fn validate_prompt(prompt: &str) -> Result<(), ConfigError> {
    if prompt.trim().is_empty() || prompt.len() > MAX_PROMPT_BYTES || prompt.contains('\0') {
        return Err(ConfigError::Prompt);
    }
    // Byte size is not a token count. The selected runtime/tokenizer must enforce context.
    Ok(())
}

#[derive(Debug, Default, PartialEq, Eq, Clone, Copy, Serialize)]
pub struct ReportedUsage {
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StreamEvent {
    Text { content: String },
    Finish { reason: String },
    Usage { usage: ReportedUsage },
    Done,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile() -> Profile {
        Profile {
            backend: BackendRequest::Cpu,
            context: 2048,
            max_output: 64,
            threads: 2,
            gpu_layers: 0,
            startup_deadline: Duration::from_secs(30),
            generation_deadline: Duration::from_secs(30),
        }
    }

    #[test]
    fn cpu_profile_validates() {
        assert!(profile().validate().is_ok());
    }

    #[test]
    fn refuses_implicit_gpu_fallback() {
        let mut p = profile();
        p.backend = BackendRequest::Cuda;
        assert!(matches!(p.validate(), Err(ConfigError::Layers)));
        p.gpu_layers = 1;
        assert!(p.validate().is_ok());
        p.backend = BackendRequest::Cpu;
        assert!(matches!(p.validate(), Err(ConfigError::Layers)));
    }

    #[test]
    fn vulkan_requires_explicit_gpu_layers() {
        let mut p = profile();
        p.backend = BackendRequest::Vulkan;
        assert!(matches!(p.validate(), Err(ConfigError::Layers)));
        p.gpu_layers = 1;
        assert!(p.validate().is_ok());
    }

    #[test]
    fn output_requires_remaining_context() {
        let mut p = profile();
        p.max_output = p.context;
        assert!(matches!(p.validate(), Err(ConfigError::OutputBudget)));
    }

    #[test]
    fn deadlines_are_bounded() {
        let mut p = profile();
        p.startup_deadline = Duration::ZERO;
        assert!(matches!(p.validate(), Err(ConfigError::Deadline)));
        p.startup_deadline = Duration::from_secs(1);
        p.generation_deadline = Duration::from_secs(1801);
        assert!(matches!(p.validate(), Err(ConfigError::Deadline)));
    }

    #[test]
    fn prompt_size_is_in_bytes_not_tokens() {
        assert!(validate_prompt("hello").is_ok());
        assert!(validate_prompt(" \n").is_err());
        assert!(validate_prompt(&"é".repeat(MAX_PROMPT_BYTES / 2 + 1)).is_err());
        assert!(validate_prompt("a\0b").is_err());
    }
}
