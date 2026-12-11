//! Candidate adapter for the documented llama-server interface. Laboratory only.
pub mod distributed;
pub mod gguf;
pub mod phase_timings;
#[cfg(feature = "rpc-journal")]
pub mod placement_profile;
pub mod placement_search;
pub mod rpc_admission;
#[cfg(feature = "rpc-journal")]
pub mod rpc_journal;
#[cfg(feature = "rpc-layer-trace")]
pub mod rpc_layer_trace;
#[cfg(feature = "rpc-transport")]
pub mod rpc_payload_proxy;
#[cfg(all(unix, feature = "rpc-journal"))]
pub mod rpc_store;
pub mod rpc_supervisor;
pub mod sse;
