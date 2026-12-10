#![cfg(feature = "rpc-layer-trace")]
#![allow(clippy::unwrap_used)]
use ai_runtime_llamacpp::rpc_layer_trace::{Trace, UPSTREAM_COMMIT};

fn event(layer: u16, device: &str) -> Vec<u8> {
    format!("load_tensors: layer {layer:3} assigned to device {device}, is_swa = 0").into_bytes()
}

#[test]
fn matches_contiguous_plan_and_never_counts_output_head_as_repeating() {
    let mut trace = Trace::new("CUDA0", "RPC0", 4, 2).unwrap();
    assert!(trace.observe(b"other diagnostic").unwrap().is_none());
    for (index, label) in ["CUDA0", "CUDA0", "RPC0", "RPC0"].into_iter().enumerate() {
        assert!(
            trace
                .observe(&event(index as u16, label))
                .unwrap()
                .is_none()
        );
    }
    let view = trace.observe(&event(4, "CPU")).unwrap().unwrap();
    assert_eq!(view.local_layers, 2);
    assert_eq!(view.remote_layers, 2);
    assert_eq!(view.output_device, "CPU");
    assert!(trace.observe(&event(4, "CPU")).is_err());
    assert_eq!(UPSTREAM_COMMIT.len(), 40);
}

#[test]
fn rejects_missing_reordered_duplicate_and_local_fallback_layers() {
    let mut trace = Trace::new("CPU", "RPC0", 4, 2).unwrap();
    assert!(trace.observe(&event(1, "CPU")).is_err());
    trace.observe(&event(0, "CPU")).unwrap();
    assert!(trace.observe(&event(0, "CPU")).is_err());
    trace.observe(&event(1, "CPU")).unwrap();
    assert!(trace.observe(&event(2, "CPU")).is_err());
    assert!(trace.observe(&event(2, "RPC1")).is_err());
}

#[test]
fn rejects_unreviewed_placement_dimensions_and_malformed_trace() {
    assert!(Trace::new("CPU", "RPC0", 4, 0).is_err());
    assert!(Trace::new("CPU", "RPC0", 4, 4).is_err());
    assert!(Trace::new("CPU", "RPC0", 1025, 5).is_err());
    assert!(Trace::new("RPC0", "RPC0", 4, 2).is_err());
    let mut trace = Trace::new("CPU", "RPC0", 2, 1).unwrap();
    assert!(
        trace
            .observe(b"load_tensors: layer 0 assigned to device CPU, is_swa = arbitrary")
            .is_err()
    );
    assert!(
        trace
            .observe(b"load_tensors: layer 0 assigned to device \xff, is_swa = 0")
            .is_err()
    );
}

#[test]
fn single_device_requires_all_repeating_layers_and_output_on_same_backend() {
    let line = |layer, device| {
        format!("load_tensors: layer   {layer} assigned to device {device}, is_swa = 0")
    };
    let mut trace =
        ai_runtime_llamacpp::rpc_layer_trace::Trace::for_single_device("Vulkan0", 2).unwrap();
    assert!(
        trace
            .observe(line(0, "Vulkan0").as_bytes())
            .unwrap()
            .is_none()
    );
    assert!(
        trace
            .observe(line(1, "Vulkan0").as_bytes())
            .unwrap()
            .is_none()
    );
    assert!(trace.observe(line(2, "CPU").as_bytes()).is_err());
    let finished = trace
        .observe(line(2, "Vulkan0").as_bytes())
        .unwrap()
        .unwrap();
    assert_eq!(finished.local_layers, 2);
    assert_eq!(finished.remote_layers, 0);
    assert_eq!(finished.output_device, "Vulkan0");
    assert!(trace.observe(line(2, "Vulkan0").as_bytes()).is_err());
    let mut trace =
        ai_runtime_llamacpp::rpc_layer_trace::Trace::for_single_device("Vulkan0", 2).unwrap();
    assert!(trace.observe(line(0, "Vulkan1").as_bytes()).is_err());
}
