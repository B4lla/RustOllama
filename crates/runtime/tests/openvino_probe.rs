#![allow(clippy::unwrap_used)]
use ai_runtime::openvino_probe::*;
fn fixture(kind: &str, device: &str, shape: &str, output: &str) -> String {
    let mut s = format!("OVP1\t{kind}\t7631\nS\t{device}\t{shape}\t{shape}\t10\t20\n");
    for i in 0..6 {
        s += &format!("T\t{i}\t{}\t{output}\n", 100 + i);
    }
    s += "END\t6\n";
    s
}
fn run(s: &str) -> Run {
    match parse(s.as_bytes()).unwrap() {
        Capture::Run(r) => r,
        _ => panic!("expected run"),
    }
}
fn graph_values() -> String {
    use std::fmt::Write as _;
    let mut result = String::with_capacity(16 * 8);
    for i in 0..16 {
        let bits = ((i - 8) as f32 / 8.0).max(0.0).to_bits();
        assert!(write!(&mut result, "{bits:08x}").is_ok());
    }
    result
}
fn tol() -> Tolerance {
    Tolerance {
        absolute: 0.0,
        relative: 0.0,
    }
}
fn binding(artifact: u8) -> Binding {
    Binding {
        model: [1; 32],
        probe: [2; 32],
        artifact: [artifact; 32],
    }
}
#[test]
fn inventory_exact_and_unknown_name() {
    let c =
        parse(b"OVP1\tinventory\t7631\nD\tCPU\t-\nD\tGPU.0\t417263\nD\tNPU\t-\nEND\t3\n").unwrap();
    let Capture::Inventory(i) = c else {
        panic!("inventory")
    };
    assert_eq!(i.devices.len(), 3);
    assert_eq!(i.devices[1].reported_name.as_deref(), Some("Arc"));
    assert_eq!(i.devices[2].family, Family::Npu);
    assert_eq!(i.devices[0].reported_name, None);
}
#[test]
fn empty_inventory_is_not_support() {
    let Capture::Inventory(i) = parse(b"OVP1\tinventory\t7631\nEND\t0\n").unwrap() else {
        panic!("inventory")
    };
    assert!(i.devices.is_empty());
}
#[test]
fn rejects_alias_modes_duplicate_and_counts() {
    for s in [
        "D\tAUTO\t-\nEND\t1\n",
        "D\tCPU\t-\nD\tCPU\t-\nEND\t2\n",
        "D\tGPU.0\t-\nEND\t2\n",
        "D\tGPU.\t-\nEND\t1\n",
    ] {
        assert!(parse(format!("OVP1\tinventory\t7631\n{s}").as_bytes()).is_err());
    }
}
#[test]
fn rejects_control_and_bad_hex() {
    assert!(parse(b"OVP1\tinventory\t7631\nD\tNPU\t1b\nEND\t1\n").is_err());
    assert!(parse(b"OVP1\tinventory\tzz\nEND\t0\n").is_err());
}
#[test]
fn warmup_excluded_from_median() {
    let r = run(&fixture("ir", "NPU", "1,1", "3f800000"));
    assert_eq!(r.median_ns(), 103);
    assert_eq!(r.trials()[0].elapsed_ns, 100);
}
#[test]
fn crlf_and_terminal_framing() {
    let s = fixture("ir", "CPU", "1", "00000000");
    assert!(parse(s.replace('\n', "\r\n").as_bytes()).is_ok());
    assert!(parse(s.trim_end().as_bytes()).is_err());
    assert!(parse(format!("{s}noise\n").as_bytes()).is_err());
}
#[test]
fn rejects_truncated_duplicate_or_bad_sequence() {
    let s = fixture("ir", "CPU", "1", "00000000");
    assert!(parse(s.replace("T\t2\t", "T\t1\t").as_bytes()).is_err());
    assert!(parse(s.replace("END\t6\n", "").as_bytes()).is_err());
    assert!(parse(s.replace("T\t0\t100", "T\t0\t0").as_bytes()).is_err());
}
#[test]
fn shape_and_values_bounded() {
    for shape in ["0", "4097", "64,65", "1,1,1,1,1,1,1,1,1"] {
        assert!(parse(fixture("ir", "CPU", shape, "00000000").as_bytes()).is_err());
    }
    for value in ["7f800000", "7fc00000", "0000000", "ffffffff"] {
        assert!(parse(fixture("ir", "CPU", "1", value).as_bytes()).is_err());
    }
    assert!(parse(&vec![b'a'; MAX_CAPTURE_BYTES + 1]).is_err());
}
#[test]
fn graph_fixed_analytical_values() {
    let r = run(&fixture("graph", "NPU", "1,16", &graph_values()));
    assert_eq!(verify_graph(&r, tol()), Ok(0));
    let bad = run(&fixture("graph", "GPU.0", "1,16", &"00000000".repeat(16)));
    assert_eq!(verify_graph(&bad, tol()), Ok(42));
    assert!(parse(fixture("graph", "CPU", "1", "00000000").as_bytes()).is_err());
}
#[test]
fn comparison_all_trials_and_exact_binding() {
    let a = run(&fixture("ir", "CPU", "1", "3f800000"));
    let b = run(&fixture("ir", "NPU", "1", "3f800000"));
    let r = compare_cpu(&a, binding(3), &b, binding(4), tol()).unwrap();
    assert_eq!(r.compared_values, 36);
    assert_eq!(r.mismatches, 0);
    assert_eq!(
        compare_cpu(&a, binding(3), &b, binding(3), tol()),
        Err(Error::Incomparable)
    );
}
#[test]
fn mismatch_and_explicit_tolerance() {
    let a = run(&fixture("ir", "CPU", "1", "3f800000"));
    let b = run(&fixture("ir", "GPU.0", "1", "3f800001"));
    assert_eq!(
        compare_cpu(&a, binding(3), &b, binding(4), tol())
            .unwrap()
            .mismatches,
        36
    );
    assert_eq!(
        compare_cpu(
            &a,
            binding(3),
            &b,
            binding(4),
            Tolerance {
                absolute: 0.001,
                relative: 0.0
            }
        )
        .unwrap()
        .mismatches,
        0
    );
    assert_eq!(
        compare_cpu(
            &a,
            binding(3),
            &b,
            binding(4),
            Tolerance {
                absolute: f64::NAN,
                relative: 0.0
            }
        ),
        Err(Error::Tolerance)
    );
}
#[test]
fn mismatched_build_model_shape_and_cpu_rejected() {
    let a = run(&fixture("ir", "CPU", "1", "00000000"));
    let s = fixture("ir", "NPU", "1", "00000000");
    let b = run(&s.replace("7631", "7632"));
    assert_eq!(
        compare_cpu(&a, binding(3), &b, binding(4), tol()),
        Err(Error::Incomparable)
    );
    let b = run(&s);
    let mut bind = binding(4);
    bind.model = [99; 32];
    assert_eq!(
        compare_cpu(&a, binding(3), &b, bind, tol()),
        Err(Error::Incomparable)
    );
    let b = run(&fixture("ir", "NPU", "1,1", "00000000"));
    assert_eq!(
        compare_cpu(&a, binding(3), &b, binding(4), tol()),
        Err(Error::Incomparable)
    );
    assert_eq!(
        compare_cpu(&a, binding(3), &a, binding(4), tol()),
        Err(Error::Incomparable)
    );
}
