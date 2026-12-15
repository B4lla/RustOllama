//! Internal daemon integrations. Only authenticated callers with the actual
//! storage and provider authority may invoke these interfaces.
#[cfg(target_os = "linux")]
pub mod codex_driver;
#[cfg(target_os = "linux")]
pub mod codex_accounts;

#[cfg(target_os = "linux")]
pub mod codex_runtime;
