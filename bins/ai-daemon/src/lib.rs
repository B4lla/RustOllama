//! Optional in-process browser host. The diagnostic IPC remains read-only.
#[cfg(all(target_os = "linux", feature = "browser-session-lab"))]
pub mod browser_host;
