//! Candidate adapter for the documented llama-server interface. Laboratory only.
pub mod distributed;
pub mod gguf;
pub mod sse;

pub mod arc_probe;

pub mod phase_timings;

#[cfg(feature = "arc-lab")]
pub mod rpc_layer_trace;
