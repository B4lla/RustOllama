//! Internal daemon integrations. Only authenticated callers with the actual
//! storage and provider authority may invoke these interfaces.
#[cfg(any(target_os = "linux", windows))]
pub mod codex_driver;
#[cfg(target_os = "linux")]
pub mod codex_accounts;

#[cfg(any(target_os = "linux", windows))]
pub mod codex_runtime;

#[cfg(any(target_os = "linux", windows))]
pub mod codex_progress;

#[cfg(any(target_os = "linux", windows))]
pub mod codex_intent;

#[cfg(any(target_os = "linux", windows))]
pub mod codex_attachments;
