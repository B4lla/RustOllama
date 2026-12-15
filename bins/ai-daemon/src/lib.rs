//! Trusted in-process daemon composition. Not an IPC endpoint.
#[cfg(all(target_os = "linux", feature = "credential-host"))]
pub mod credential_runtime;
#[cfg(all(target_os = "linux", feature = "credential-result-host"))]
pub mod credential_transport;
#[cfg(all(target_os = "linux", feature = "credential-result-host"))]
pub mod credential_remote_runtime;

#[cfg(all(target_os = "linux", feature = "credential-mcp-oauth"))]
pub mod connector_dispatch_backend;
