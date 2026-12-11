//! Host adapters used by the local daemon and its integration tests.
#[cfg(target_os = "linux")]
pub mod agent_catalog;
#[cfg(target_os = "linux")]
pub mod delegation_worker;
#[cfg(target_os = "linux")]
pub mod inference_worker;

#[cfg(all(target_os = "linux", feature = "browser-session-lab"))]
pub mod browser_host;

#[cfg(all(target_os = "linux", feature = "browser-inference-lab"))]
pub mod browser_inference;

#[cfg(all(target_os = "linux", feature = "browser-session-lab"))]
pub mod browser_rpc;

#[cfg(all(any(target_os = "linux", windows), feature = "browser-session-lab"))]
mod browser_operations;
#[cfg(all(windows, feature = "browser-session-lab"))]
pub mod browser_owned;
