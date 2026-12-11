//! Candidate adapter for the documented llama-server interface. Laboratory only.
pub mod distributed;
pub mod gguf;
pub mod phase_timings;
pub mod placement_search;
#[cfg(feature = "rpc-journal")]
pub mod rpc_journal;
#[cfg(feature = "rpc-layer-trace")]
pub mod rpc_layer_trace;
#[cfg(feature = "rpc-mtls")]
pub mod rpc_mtls;
#[cfg(feature = "rpc-transport")]
pub mod rpc_payload_proxy;
#[cfg(feature = "rpc-transport")]
pub mod rpc_relay;
pub mod rpc_supervisor;
pub mod sse;
