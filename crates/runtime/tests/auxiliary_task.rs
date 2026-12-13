#![allow(clippy::unwrap_used)]
use ai_runtime::accelerator::{Backend, CompileCacheKey, Device, Format, Key, Task};
use ai_runtime::auxiliary_task::*;

fn spec(output: OutputSpec) -> ModelSpec {
    ModelSpec {
        model: [1; 32],
        source: [2; 32],
        conversion: [3; 32],
        precision: [4; 32],
        tokenizer: [5; 32],
        provenance: [6; 32],
        adapter_options: [7; 32],
        format: Format::OpenVinoIr,
        vocabulary: 100,
        max_tokens: 4,
        pad_token: 0,
        output,
    }
}

fn key(spec: ModelSpec, device: Device) -> Key {
    Key {
        node: 1,
        device_id: match device {
            Device::Cpu => [8; 32],
            Device::IntelArc => [9; 32],
            Device::IntelNpu => [10; 32],
        },
        device,
        backend: Backend::OpenVinoGenAi,
        format: spec.format,
        model: spec.model,
        runtime: [11; 32],
        driver: [12; 32],
        configuration: spec.configuration().unwrap(),
        task: match spec.output {
            OutputSpec::Embedding { .. } => Task::Embedding,
            OutputSpec::Classification { .. } => Task::Classification,
            OutputSpec::Reranking => Task::Reranking,
        },
    }
}

#[test]
fn padded_batch_has_explicit_mask_and_backend_independent_workload() {
    let model = spec(OutputSpec::Embedding {
        dimensions: 2,
        normalize: false,
    });
    let inputs: &[&[u32]] = &[&[3, 0, 4], &[7]];
    let a = Prepared::new(model, key(model, Device::Cpu), inputs).unwrap();
    let b = Prepared::new(model, key(model, Device::IntelNpu), inputs).unwrap();
    assert_eq!(a.workload(), b.workload());
    assert_eq!(a.shape(), (2, 3));
    assert_eq!(a.tokens(), &[3, 0, 4, 7, 0, 0]);
    assert_eq!(a.attention_mask(), &[1, 1, 1, 1, 0, 0]);
    let changed = Prepared::new(model, key(model, Device::Cpu), &[&[3, 0, 4], &[8]]).unwrap();
    assert_ne!(a.workload(), changed.workload());
}

#[test]
fn malformed_tokens_and_wrong_key_fail_closed() {
    let model = spec(OutputSpec::Reranking);
    let route = key(model, Device::IntelNpu);
    assert_eq!(
        Prepared::new(model, route, &[&[100]]),
        Err(Error::InvalidInput)
    );
    assert_eq!(
        Prepared::new(model, route, &[&[1, 2, 3, 4, 5]]),
        Err(Error::Limit)
    );
    let mut wrong = route;
    wrong.task = Task::Embedding;
    assert_eq!(Prepared::new(model, wrong, &[&[1]]), Err(Error::Binding));
    let mut changed = model;
    changed.tokenizer = [99; 32];
    assert_eq!(Prepared::new(changed, route, &[&[1]]), Err(Error::Binding));
}

#[test]
fn embedding_normalizes_rows_and_refuses_invalid_values() {
    let model = spec(OutputSpec::Embedding {
        dimensions: 2,
        normalize: true,
    });
    let route = key(model, Device::IntelNpu);
    let prepared = Prepared::new(model, route, &[&[1], &[2]]).unwrap();
    let output = prepared.finish(route, &[3.0, 4.0, 0.0, 2.0]).unwrap();
    assert_eq!(output.values(), &[0.6, 0.8, 0.0, 1.0]);
    assert_eq!(output.decision(), &Decision::Embedding);
    assert_eq!(prepared.finish(route, &[1.0]), Err(Error::OutputShape));
    assert_eq!(
        prepared.finish(route, &[f32::NAN, 1.0, 1.0, 2.0]),
        Err(Error::NonFinite)
    );
    assert_eq!(
        prepared.finish(route, &[0.0, 0.0, 1.0, 2.0]),
        Err(Error::ZeroNorm)
    );
}

#[test]
fn classification_has_deterministic_label_order_and_tie_break() {
    let model = spec(OutputSpec::Classification { classes: 3 });
    let route = key(model, Device::IntelArc);
    let prepared = Prepared::new(model, route, &[&[1], &[2]]).unwrap();
    let output = prepared
        .finish(route, &[1.0, 1.0, -1.0, 0.0, 2.0, 3.0])
        .unwrap();
    assert_eq!(output.decision(), &Decision::Classes(vec![0, 2]));
}

#[test]
fn reranking_preserves_input_order_for_equal_scores() {
    let model = spec(OutputSpec::Reranking);
    let route = key(model, Device::IntelNpu);
    let prepared = Prepared::new(model, route, &[&[1], &[2], &[3]]).unwrap();
    let output = prepared.finish(route, &[-1.0, 2.0, 2.0]).unwrap();
    assert_eq!(output.decision(), &Decision::Ranking(vec![1, 2, 0]));
}

#[test]
fn comparison_rejects_decision_changes_despite_numeric_tolerance() {
    let model = spec(OutputSpec::Classification { classes: 2 });
    let cpu = key(model, Device::Cpu);
    let npu = key(model, Device::IntelNpu);
    let prepared = Prepared::new(model, cpu, &[&[1]]).unwrap();
    let a = prepared.finish(cpu, &[0.51, 0.50]).unwrap();
    let b = prepared.finish(npu, &[0.50, 0.51]).unwrap();
    let report = compare_cpu(&a, &b, 0.02, 0.0).unwrap();
    assert_eq!(report.mismatches, 0);
    assert!(!report.same_decision);
    assert!(!report.accepted());
    let c = prepared.finish(npu, &[0.51, 0.50]).unwrap();
    assert!(compare_cpu(&a, &c, 0.0, 0.0).unwrap().accepted());
    let other = Prepared::new(model, npu, &[&[2]]).unwrap();
    let different = other.finish(npu, &[0.51, 0.50]).unwrap();
    assert_eq!(
        compare_cpu(&a, &different, 0.0, 0.0),
        Err(Error::Incomparable)
    );
}

#[test]
fn cache_identity_includes_reviewed_model_provenance_and_precision() {
    let model = spec(OutputSpec::Reranking);
    let target = CompileCacheKey {
        target: key(model, Device::IntelNpu),
        compiler: [13; 32],
        options: [14; 32],
    };
    let cache = model.cache_key(target).unwrap();
    assert_eq!(cache.source, model.source);
    assert_eq!(cache.conversion, model.conversion);
    assert_eq!(cache.precision, model.precision);
    let mut changed = model;
    changed.precision = [99; 32];
    assert_eq!(changed.cache_key(target), Err(Error::Binding));
    let invalid = CompileCacheKey {
        compiler: [0; 32],
        ..target
    };
    assert_eq!(model.cache_key(invalid), Err(Error::Binding));
}
