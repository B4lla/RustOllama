//! Candidate adapter for the documented llama-server interface. Laboratory only.
pub mod gguf;
pub mod distributed;
pub mod phase_timings;
pub mod sse;

pub mod placement_search;

pub mod rpc_supervisor;

pub mod rpc_relay;

#[cfg(feature = "rpc-mtls")]
pub mod rpc_mtls;

pub mod arc_probe;

#[cfg(feature = "rpc-journal")]
pub mod rpc_journal;

#[cfg(any(feature = "rpc-lab-runner", feature = "arc-lab"))]
pub mod rpc_layer_trace;

#[cfg(feature = "rpc-lab-runner")]
pub mod rpc_payload_proxy;
