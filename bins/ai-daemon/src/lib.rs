//! Optional in-process browser host. The diagnostic IPC remains read-only.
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
