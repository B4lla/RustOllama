mod browser_local;
mod browser_loopback;
mod browser_owner;
mod browser_receipt;
mod browser_remote;
mod browser_search;
mod browser_workbench;
mod delegation;

use ai_domain::Version;
use std::{
    env,
    ffi::OsString,
    io::{self, Write},
    path::Path,
    process::ExitCode,
};

const HELP: &str = "ai-cli (F00/F01 foundation + F02 lab development build)\n\nUSAGE:\n  ai-cli doctor [--json]\n  ai-cli perf fixtures <new-directory>\n  ai-cli lab-watch-delegation [--correlate] (read-only status pipe on stdin)\n  ai-cli --help\n  ai-cli --version\n  ai-cli browser reviewed-workbench <absolute-root>\n  [Windows] ai-cli browser online-workbench <absolute-root> <helper-exe> <helper-sha256>\n  [Windows] ai-cli browser owned-workbench <absolute-root> <daemon-exe> <daemon-sha256> [helper-exe helper-sha256]\n  ai-cli browser remote-receipt-session <absolute-root> <receipt-relative-path> <receipt-sha256>\n  ai-cli browser session <absolute-root> <manifest-relative-path> <manifest-sha256>\n  ai-cli browser preview-frame <absolute-root> <manifest-relative-path> <manifest-sha256> <document> <start-line>\n  ai-cli browser localhost-session <port> <relative-route> <source-sha256>\n  ai-cli browser localhost-source-frame <port> <relative-route> <source-sha256> <start-line>\n  [Windows] ai-cli browser localhost-owned-session <port> <relative-route> <source-sha256> <pid> <started-utc-ticks> <verifier-exe> <verifier-sha256>\n  [Windows] ai-cli browser remote-text|remote-html <https-url> <reviewed-helper-exe> <helper-sha256>\n  [Windows] ai-cli browser search|search-gui <https-searxng-endpoint> <query> <reviewed-helper-exe> <helper-sha256>\n  ai-cli browser search-results <absolute-root> <receipt> <receipt-sha256>\n  ai-cli browser search-select <absolute-root> <receipt> <receipt-sha256> <index>\n  [Windows] ai-cli browser search-open|search-open-gui <absolute-root> <receipt> <receipt-sha256> <index> <helper-exe> <helper-sha256>\n\nDoctor is a build diagnostic, not hardware detection or daemon status.\n";

fn doctor(mut out: impl Write, json: bool) -> io::Result<()> {
    let protocol = ai_ipc::negotiate(Version::V1, Version::V1).map_err(io::Error::other)?;
    if json {
        // Only compiler-provided constants and integer fields are interpolated.
        // No machine names, paths, environment values or arbitrary user input.
        writeln!(
            out,
            concat!(
                "{{\"schema_version\":1,\"app_version\":\"{}\",",
                "\"target_os\":\"{}\",\"target_arch\":\"{}\",",
                "\"protocol\":{{\"major\":{},\"minor\":{}}},",
                "\"daemon\":\"foundation_only\",\"hardware\":\"not_probed\",",
                "\"inference\":\"lab_probe_only_unvalidated\"}}"
            ),
            env!("CARGO_PKG_VERSION"),
            env::consts::OS,
            env::consts::ARCH,
            protocol.major(),
            protocol.minor()
        )
    } else {
        writeln!(
            out,
            "ai-cli {} — F02 laboratory preparation",
            env!("CARGO_PKG_VERSION")
        )?;
        writeln!(out, "Target: {} / {}", env::consts::OS, env::consts::ARCH)?;
        writeln!(
            out,
            "Local contract: {}.{}",
            protocol.major(),
            protocol.minor()
        )?;
        writeln!(
            out,
            "Daemon: foundation only (not probed); inference: standalone lab probe only (unvalidated); hardware: not probed"
        )
    }
}

fn run(args: &[OsString], mut out: impl Write) -> io::Result<bool> {
    match args {
        [] => out.write_all(HELP.as_bytes())?,
        [command] if command == "--help" => out.write_all(HELP.as_bytes())?,
        [command] if command == "--version" => {
            writeln!(out, "ai-cli {}", env!("CARGO_PKG_VERSION"))?
        }
        [command] if command == "doctor" => doctor(&mut out, false)?,
        [command] if command == "lab-watch-delegation" => delegation::watch_stdin(&mut out, false)?,
        [command, flag] if command == "lab-watch-delegation" && flag == "--correlate" => {
            delegation::watch_stdin(&mut out, true)?
        }
        [command, flag] if command == "doctor" && flag == "--json" => doctor(&mut out, true)?,
        [command, subcommand, destination] if command == "perf" && subcommand == "fixtures" => {
            ai_performance::generate(Path::new(destination))?;
            writeln!(out, "Synthetic fixtures generated. No measurements taken.")?;
        }
        #[cfg(windows)]
        [command, sub, root, helper, sha] if command == "browser" && sub == "online-workbench" => {
            browser_workbench::online_session(root, helper, sha, io::stdin().lock(), &mut out)?;
        }
        #[cfg(windows)]
        [command, sub, root, daemon, sha] if command == "browser" && sub == "owned-workbench" => {
            browser_workbench::owned_session(
                root,
                daemon,
                sha,
                None,
                io::stdin().lock(),
                &mut out,
            )?;
        }
        #[cfg(windows)]
        [command, sub, root, daemon, sha, helper, helper_sha]
            if command == "browser" && sub == "owned-workbench" =>
        {
            browser_workbench::owned_session(
                root,
                daemon,
                sha,
                Some((helper, helper_sha)),
                io::stdin().lock(),
                &mut out,
            )?;
        }
        [command, sub, root] if command == "browser" && sub == "reviewed-workbench" => {
            browser_workbench::session(root, io::stdin().lock(), &mut out)?;
        }
        [command, sub, root, receipt, sha]
            if command == "browser" && sub == "remote-receipt-session" =>
        {
            browser_receipt::session(root, receipt, sha, io::stdin().lock(), &mut out)?;
        }
        [command, sub, root, manifest, sha] if command == "browser" && sub == "session" => {
            browser_local::session(root, manifest, sha, io::stdin().lock(), &mut out)?;
        }
        [command, sub, root, manifest, sha, document, start]
            if command == "browser" && sub == "preview-frame" =>
        {
            browser_local::preview_frame(root, manifest, sha, document, start, &mut out)?;
        }
        [command, sub, port, path, sha] if command == "browser" && sub == "localhost-session" => {
            let review = browser_loopback::Review::new(port, path, sha)?;
            browser_local::run_panel(|| review.capture(), io::stdin().lock(), &mut out)?;
        }
        [command, sub, port, path, sha, start]
            if command == "browser" && sub == "localhost-source-frame" =>
        {
            let review = browser_loopback::Review::new(port, path, sha)?;
            let start = browser_local::preview_start(start)?;
            browser_local::write_frame(review.capture()?, review.path(), start, &mut out)?;
        }
        #[cfg(windows)]
        [
            command,
            sub,
            port,
            path,
            sha,
            pid,
            started,
            helper,
            helper_sha,
        ] if command == "browser" && sub == "localhost-owned-session" => {
            let review = browser_loopback::Review::new(port, path, sha)?;
            let owner = browser_owner::OwnerCheck::new(helper, helper_sha, pid, started)?;
            browser_local::run_panel(
                || review.capture_owned(&owner),
                io::stdin().lock(),
                &mut out,
            )?;
        }
        #[cfg(windows)]
        [command, sub, url, helper, helper_sha]
            if command == "browser" && (sub == "remote-text" || sub == "remote-html") =>
        {
            browser_remote::run(
                url,
                helper,
                helper_sha,
                sub == "remote-html",
                false,
                &mut out,
            )?;
        }
        #[cfg(windows)]
        [command, sub, endpoint, query, helper, helper_sha]
            if command == "browser" && (sub == "search" || sub == "search-gui") =>
        {
            browser_remote::search(
                endpoint,
                query,
                helper,
                helper_sha,
                sub == "search-gui",
                &mut out,
            )?;
        }
        [command, sub, root, receipt, sha] if command == "browser" && sub == "search-results" => {
            let reviewed = browser_search::load(root, receipt, sha)?;
            serde_json::to_writer(&mut out, &reviewed.view())?;
            writeln!(out)?;
        }
        [command, sub, root, receipt, sha, index]
            if command == "browser" && sub == "search-select" =>
        {
            let reviewed = browser_search::load(root, receipt, sha)?;
            let selection = reviewed.select(browser_search::index(index)?)?;
            serde_json::to_writer(&mut out, &selection)?;
            writeln!(out)?;
        }
        #[cfg(windows)]
        [command, sub, root, receipt, sha, index, helper, helper_sha]
            if command == "browser" && (sub == "search-open" || sub == "search-open-gui") =>
        {
            let reviewed = browser_search::load(root, receipt, sha)?;
            let selected = reviewed.select(browser_search::index(index)?)?;
            let url = selected["result"]["url"]
                .as_str()
                .ok_or_else(|| browser_local::failure("missing reviewed result URL"))?;
            browser_remote::run(
                std::ffi::OsStr::new(url),
                helper,
                helper_sha,
                true,
                sub == "search-open-gui",
                &mut out,
            )?;
        }
        _ => return Ok(false),
    }
    out.flush()?;
    Ok(true)
}

fn main() -> ExitCode {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    match run(&args, io::stdout().lock()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => {
            eprintln!("Invalid arguments. See ai-cli --help.");
            ExitCode::from(2)
        }
        Err(error) => {
            eprintln!("ai-cli: {error}");
            ExitCode::FAILURE
        }
    }
}
