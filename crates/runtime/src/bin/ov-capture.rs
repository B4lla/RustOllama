//! Offline reader. No process launch, network or device authorization.
use ai_runtime::openvino_probe::{self, Capture, MAX_CAPTURE_BYTES};
use std::io::{self, Read};
fn run() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args_os().len() != 1 {
        return Err("usage: ov-capture < capture.txt".into());
    }
    let mut raw = Vec::new();
    io::stdin()
        .lock()
        .take((MAX_CAPTURE_BYTES + 1) as u64)
        .read_to_end(&mut raw)?;
    match openvino_probe::parse(&raw)? {
        Capture::Inventory(inventory) => {
            println!("runtime_build={:?}", inventory.runtime_build);
            for d in inventory.devices {
                println!("{:?} {:?} {:?}", d.family, d.id, d.reported_name);
            }
        }
        Capture::Run(run) => {
            println!(
                "runtime_build={:?} device={:?} kind={:?}",
                run.runtime_build(),
                run.device(),
                run.kind()
            );
            println!(
                "input={:?} output={:?} read_ns={} compile_ns={} warmup_ns={} median_ns={}",
                run.input_shape(),
                run.output_shape(),
                run.read_ns(),
                run.compile_ns(),
                run.trials()[0].elapsed_ns,
                run.median_ns()
            );
            println!(
                "diagnostic only; compatibility, numerical quality and physical cleanup not established"
            );
        }
    }
    Ok(())
}
fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(_) => {
            eprintln!("capture rejected");
            std::process::ExitCode::from(2)
        }
    }
}
