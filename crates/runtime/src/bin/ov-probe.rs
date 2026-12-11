//! Explicit OpenVINO laboratory runner; no product routing or device fallback.
#[path = "ov_support/cache.rs"]
mod cache;
#[path = "ov_support/ir.rs"]
mod ir;

use ai_runtime::native_probe::{Helper, arg, err, publish};
use ai_runtime::openvino_probe::{self, Capture, Kind, Tolerance};
use std::ffi::OsString;
use std::io;
use std::process::ExitCode;

const HELP: &str = "\
ov-probe <helper> <sha256> <private-dir> <expected-runtime-build> <seconds> inventory
ov-probe <helper> <sha256> <private-dir> <expected-runtime-build> <seconds> graph <exact-device-id>
ov-probe <helper> <sha256> <private-dir> <expected-runtime-build> <seconds> graph-compare <exact-GPU-or-NPU-id>

ov-probe <helper> <sha256> <private-dir> <expected-runtime-build> <seconds> ir <exact-device-id> <xml> <xml-sha256> <bin> <bin-sha256>
ov-probe <helper> <sha256> <private-dir> <expected-runtime-build> <seconds> ir-compare <exact-GPU-or-NPU-id> <xml> <xml-sha256> <bin> <bin-sha256> <absolute-tolerance> <relative-tolerance>

ov-probe <helper> <sha256> <private-dir> <expected-runtime-build> <seconds> ir-roundtrip <exact-device-id> <xml> <xml-sha256> <bin> <bin-sha256> <absolute-tolerance> <relative-tolerance>

ov-probe <helper> <sha256> <private-dir> <expected-runtime-build> <seconds> ir-cache-store <device> <xml> <xml-sha> <bin> <bin-sha> <cache-dir> <scope-sha> <node-id> <device-review-sha> <driver-review-sha>
ov-probe <helper> <sha256> <private-dir> <expected-runtime-build> <seconds> ir-cache-load <device> <xml> <xml-sha> <bin> <bin-sha> <cache-dir> <scope-sha> <node-id> <device-review-sha> <driver-review-sha> <max-age-seconds> <reviewed-OVK1-receipt>

Laboratory only, reviewed local files. No fallback, downloads, reservations or physical release claims.
";

enum Mode<'a> {
    Inventory,
    Graph(&'a str),
    Compare(&'a str),
    Ir(&'a str, ir::Model),
    IrCompare(&'a str, ir::Model, Tolerance),
    IrRoundtrip(&'a str, ir::Model, Tolerance),
    CacheStore(cache::Profile<'a>, ir::Model),
    CacheLoad(
        cache::Profile<'a>,
        ir::Model,
        &'a std::ffi::OsStr,
        cache::Receipt,
    ),
}

impl<'a> Mode<'a> {
    fn parse(args: &'a [OsString]) -> io::Result<Self> {
        match args {
            [mode] if mode == "inventory" => Ok(Self::Inventory),
            [mode, device] if mode == "graph" => {
                let device = arg(device)?;
                openvino_probe::device_family(device).map_err(|_| err("invalid exact device"))?;
                Ok(Self::Graph(device))
            }
            [mode, device] if mode == "graph-compare" => Ok(Self::Compare(ir::candidate(device)?)),
            [mode, device, xml, xml_sha, bin, bin_sha] if mode == "ir" => {
                let device = arg(device)?;
                openvino_probe::device_family(device).map_err(|_| err("invalid exact device"))?;
                Ok(Self::Ir(
                    device,
                    ir::Model::reviewed(xml, xml_sha, bin, bin_sha)?,
                ))
            }
            [mode, device, xml, xml_sha, bin, bin_sha, absolute, relative]
                if mode == "ir-compare" =>
            {
                let device = ir::candidate(device)?;
                let policy = ir::tolerance(absolute, relative)?;
                Ok(Self::IrCompare(
                    device,
                    ir::Model::reviewed(xml, xml_sha, bin, bin_sha)?,
                    policy,
                ))
            }
            [mode, device, xml, xml_sha, bin, bin_sha, absolute, relative]
                if mode == "ir-roundtrip" =>
            {
                let device = arg(device)?;
                openvino_probe::device_family(device).map_err(|_| err("invalid exact device"))?;
                let policy = ir::tolerance(absolute, relative)?;
                Ok(Self::IrRoundtrip(
                    device,
                    ir::Model::reviewed(xml, xml_sha, bin, bin_sha)?,
                    policy,
                ))
            }
            [mode, device, xml, x, bin, b, root, scope, node, hw, driver]
                if mode == "ir-cache-store" =>
            {
                let profile = cache::Profile::parse(device, root, scope, node, hw, driver)?;
                Ok(Self::CacheStore(
                    profile,
                    ir::Model::reviewed(xml, x, bin, b)?,
                ))
            }
            [
                mode,
                device,
                xml,
                x,
                bin,
                b,
                root,
                scope,
                node,
                hw,
                driver,
                ttl,
                receipt,
            ] if mode == "ir-cache-load" => {
                let profile = cache::Profile::parse(device, root, scope, node, hw, driver)?;
                let receipt = cache::Receipt::parse(receipt)?;
                Ok(Self::CacheLoad(
                    profile,
                    ir::Model::reviewed(xml, x, bin, b)?,
                    ttl,
                    receipt,
                ))
            }
            _ => Err(err("invalid mode")),
        }
    }

    fn verify(&self, capture: &Capture, expected_build: &str) -> io::Result<()> {
        match (self, capture) {
            (Self::Inventory, Capture::Inventory(inventory))
                if inventory.runtime_build == expected_build =>
            {
                Ok(())
            }
            (Self::Graph(device), Capture::Run(run))
                if run.runtime_build() == expected_build
                    && run.kind() == Kind::Graph
                    && run.device() == *device =>
            {
                let mismatches = openvino_probe::verify_graph(
                    run,
                    Tolerance {
                        absolute: 0.0,
                        relative: 0.0,
                    },
                )
                .map_err(|_| err("invalid graph output"))?;
                if mismatches != 0 {
                    return Err(err("numeric fixture mismatch"));
                }
                Ok(())
            }
            _ => Err(err(
                "capture does not match request or reviewed runtime build",
            )),
        }
    }
}

async fn run(args: &[OsString]) -> io::Result<()> {
    let [helper, digest, private_dir, build, seconds, rest @ ..] = args else {
        return Err(err("invalid arguments"));
    };
    let build = arg(build)?;
    if build.is_empty() || build.len() > 512 || build.chars().any(char::is_control) {
        return Err(err("invalid expected runtime build"));
    }
    let mode = Mode::parse(rest)?;
    let helper = Helper::reviewed(helper, digest, private_dir, seconds)?;
    let cap = openvino_probe::MAX_CAPTURE_BYTES;
    let data = match mode {
        Mode::Inventory => helper.capture(&["inventory"], cap).await?,
        Mode::Graph(device) => helper.capture(&["graph", device], cap).await?,
        Mode::Ir(device, model) => return model.capture(&helper, build, device).await,
        Mode::IrCompare(device, model, policy) => {
            return model.compare(&helper, build, device, policy).await;
        }
        Mode::IrRoundtrip(device, model, policy) => {
            return model.roundtrip(&helper, build, device, policy).await;
        }
        Mode::CacheStore(profile, model) => return profile.store(&helper, &model, build).await,
        Mode::CacheLoad(profile, model, age, receipt) => {
            return profile.load(&helper, &model, build, age, receipt).await;
        }
        Mode::Compare(device) => {
            // The CPU reference is a separate, positively checked process, not fallback.
            // Do not publish a baseline that could be mistaken for candidate evidence.
            let mut medians = [0; 2];
            for (index, exact) in ["CPU", device].into_iter().enumerate() {
                let data = helper.capture(&["graph", exact], cap).await?;
                let capture =
                    openvino_probe::parse(&data).map_err(|_| err("invalid OVP1 capture"))?;
                Mode::Graph(exact).verify(&capture, build)?;
                let Capture::Run(observed) = capture else {
                    return Err(err("missing graph observation"));
                };
                medians[index] = observed.median_ns();
            }
            let summary = format!(
                "OVG1\t{device}\tCPU_median_ns={}\tcandidate_median_ns={}\texact_ReLU_fixture\n",
                medians[0], medians[1],
            );
            return publish(summary.as_bytes());
        }
    };
    let capture = openvino_probe::parse(&data).map_err(|_| err("invalid OVP1 capture"))?;
    mode.verify(&capture, build)?;
    publish(&data)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if args.is_empty() || args.len() == 1 && args[0] == "--help" {
        print!("{HELP}");
        return ExitCode::SUCCESS;
    }
    match run(&args).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ov-probe: {error}");
            ExitCode::FAILURE
        }
    }
}
