//! Trusted in-process daemon composition. Not an IPC endpoint.
#[cfg(all(target_os = "linux", feature = "credential-host"))]
pub mod credential_runtime;
