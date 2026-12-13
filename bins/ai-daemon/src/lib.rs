//! Trusted in-process host composition; no public IPC endpoint.
#[cfg(all(target_os = "linux", feature = "credential-result-host"))]
pub mod credential_transport;

#[cfg(all(feature = "rpc-transport-host", target_os = "linux"))]
pub mod inference_transport;

#[cfg(all(feature = "rpc-transport-host", target_os = "linux"))]
pub mod inference_stop;

#[cfg(all(target_os = "linux", feature = "rpc-transport-host", feature = "credential-result-host"))]
pub mod inference_remote_stop;

#[cfg(all(target_os = "linux", feature = "rpc-transport-host", feature = "credential-result-host"))]
pub mod inference_service;
