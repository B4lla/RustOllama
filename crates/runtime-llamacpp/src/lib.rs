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
#[cfg(all(unix, feature = "rpc-node-control"))]
pub mod rpc_node_control;
#[cfg(feature = "rpc-transport")]
pub mod rpc_payload_proxy;
#[cfg(all(unix, feature = "rpc-journal"))]
pub mod rpc_recovery;
#[cfg(all(unix, feature = "rpc-journal"))]
pub mod rpc_store;
pub mod rpc_supervisor;
pub mod sse;

/// Authenticated F20 layer receipt to F24 collector bridge.
#[cfg(feature = "f24-experiments")]
pub mod f24_receipts;
