use ai_workspace::{
    DiffInput, Error, MAX_FILE, Manifest, MergeInput, Patch, StructureOp, Workspace,
    compare_manifests, diff_text, merge_preview,
};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Read},
    path::Path,
    process::ExitCode,
};

const USAGE: &str = "Offline laboratory ONLY; use a private, quiescent copy without secrets.\n\
workspace-probe <absolute-root> <absolute-control-dir> list [relative-dir]\n\
workspace-probe <absolute-root> <absolute-control-dir> read <relative-file> <byte-offset> <byte-length>\n\
workspace-probe <absolute-root> <absolute-control-dir> search <relative-file> <literal> <max-matches>\n\
workspace-probe <absolute-root> <absolute-control-dir> replace <relative-file> <expected-sha256> < new.txt\n\
workspace-probe <absolute-root> <absolute-control-dir> rollback <checkpoint-sha256>\n\
workspace-probe <absolute-root> <absolute-control-dir> manifest\n\
workspace-probe <absolute-root> <absolute-control-dir> search-tree <literal> <max-matches>\n\
workspace-probe <absolute-root> <absolute-control-dir> compare-manifests < comparison.json\n\
workspace-probe <absolute-root> <absolute-control-dir> review-patch < patch.json\n\
workspace-probe <absolute-root> <absolute-control-dir> apply-patch <review-sha256> --confirm < patch.json\n\
workspace-probe <absolute-root> <absolute-control-dir> merge-preview < merge.json\n\
workspace-probe <absolute-root> <absolute-control-dir> revision\n\
workspace-probe <absolute-root> <absolute-control-dir> changes-since < manifest.json\n\
workspace-probe <absolute-root> <absolute-control-dir> search-at <manifest-sha256> <literal> <max-matches>\n\
workspace-probe <absolute-root> <absolute-control-dir> review-at <manifest-sha256> < patch.json\n\
workspace-probe <absolute-root> <absolute-control-dir> apply-at <manifest-sha256> <approval-sha256> --confirm < patch.json\n\
workspace-probe <absolute-root> <absolute-control-dir> diff-text < versions.json\n\
workspace-probe <absolute-root> <absolute-control-dir> structure\n\
workspace-probe <absolute-root> <absolute-control-dir> review-structure <structure-sha256> < operation.json\n\
workspace-probe <absolute-root> <absolute-control-dir> apply-structure <structure-sha256> <approval> --confirm < operation.json\n\
workspace-probe <absolute-root> <absolute-control-dir> undo-structure <checkpoint> --confirm\n\
workspace-probe <absolute-root> <absolute-control-dir> quarantine-candidates\n\
workspace-probe <absolute-root> <absolute-control-dir> review-quarantine <checkpoint>\n\
workspace-probe <absolute-root> <absolute-control-dir> apply-quarantine <checkpoint> <approval> --confirm\n\
Bounded text/binary files, empty-directory and explicit bounded tree deletion; one control directory per root; no hostile concurrent writers.\n\
Checkpoints contain plaintext source. No sandbox, agent or daemon integration.";

fn emit(value: &impl Serialize) -> Result<(), Box<dyn std::error::Error>> {
    serde_json::to_writer(io::stdout().lock(), value)?;
    println!();
    Ok(())
}
const MAX_JSON: usize = 24 * MAX_FILE;
fn input_json<T: serde::de::DeserializeOwned>() -> Result<T, Box<dyn std::error::Error>> {
    let mut raw = Vec::new();
    io::stdin()
        .lock()
        .take(MAX_JSON as u64 + 1)
        .read_to_end(&mut raw)?;
    if raw.len() > MAX_JSON {
        return Err(Error::Limit.into());
    }
    Ok(serde_json::from_slice(&raw)?)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Comparison {
    base: Manifest,
    target: Manifest,
}
fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args == ["--help"] {
        println!("{USAGE}");
        return Ok(());
    }
    let (root, control, command) = match args.as_slice() {
        [root, control, command @ ..] if !command.is_empty() => (root, control, command),
        _ => return Err("invalid arguments; use --help".into()),
    };
    // Parse command shape before opening the control directory or creating a lock.
    let shape: Vec<&str> = command.iter().map(String::as_str).collect();
    match shape.as_slice() {
        ["list"]
        | ["list", _]
        | ["read", _, _, _]
        | ["search", _, _, _]
        | ["replace", _, _]
        | ["rollback", _]
        | ["manifest"]
        | ["search-tree", _, _]
        | ["compare-manifests"]
        | ["review-patch"]
        | ["apply-patch", _, "--confirm"]
        | ["merge-preview"]
        | ["revision"]
        | ["changes-since"]
        | ["search-at", _, _, _]
        | ["review-at", _]
        | ["apply-at", _, _, "--confirm"]
        | ["diff-text"]
        | ["structure"]
        | ["review-structure", _]
        | ["apply-structure", _, _, "--confirm"]
        | ["undo-structure", _, "--confirm"]
        | ["quarantine-candidates"]
        | ["review-quarantine", _]
        | ["apply-quarantine", _, _, "--confirm"] => {}
        _ => return Err("invalid command; use --help".into()),
    }
    let workspace = Workspace::open(Path::new(root), Path::new(control))?;
    match shape.as_slice() {
        ["list"] => emit(&workspace.list(None)?),
        ["list", dir] => emit(&workspace.list(Some(dir))?),
        ["read", file, offset, length] => {
            emit(&workspace.read(file, offset.parse()?, length.parse()?)?)
        }
        ["search", file, needle, limit] => emit(&workspace.search(file, needle, limit.parse()?)?),
        ["replace", file, expected] => {
            let mut input = Vec::new();
            io::stdin()
                .lock()
                .take(MAX_FILE as u64 + 1)
                .read_to_end(&mut input)?;
            if input.len() > MAX_FILE {
                return Err(Error::Limit.into());
            }
            emit(&workspace.replace(file, expected, &input)?)
        }
        ["rollback", checkpoint] => emit(&workspace.rollback(checkpoint)?),
        ["manifest"] => emit(&workspace.manifest()?),
        ["revision"] => emit(&workspace.revision()?),
        ["diff-text"] => {
            let input: DiffInput = input_json()?;
            emit(&diff_text(&input)?)
        }
        ["structure"] => emit(&workspace.structure()?),
        ["review-structure", expected] => {
            let op: StructureOp = input_json()?;
            emit(&workspace.review_structure(expected, &op)?)
        }
        ["apply-structure", expected, approval, "--confirm"] => {
            let op: StructureOp = input_json()?;
            emit(&workspace.apply_structure(expected, &op, approval, true)?)
        }
        ["undo-structure", checkpoint, "--confirm"] => {
            emit(&workspace.undo_structure(checkpoint, true)?)
        }
        ["quarantine-candidates"] => emit(&workspace.quarantine_candidates()?),
        ["review-quarantine", checkpoint] => emit(&workspace.review_quarantine(checkpoint)?),
        ["apply-quarantine", checkpoint, approval, "--confirm"] => {
            emit(&workspace.apply_quarantine(checkpoint, approval, true)?)
        }
        ["changes-since"] => {
            let base: Manifest = input_json()?;
            emit(&workspace.changes_since(&base)?)
        }
        ["search-at", expected, needle, limit] => {
            emit(&workspace.search_tree_at(expected, needle, limit.parse()?)?)
        }
        ["review-at", expected] => {
            let patch: Patch = input_json()?;
            emit(&workspace.review_patch_at(expected, &patch)?)
        }
        ["apply-at", expected, approval, "--confirm"] => {
            let patch: Patch = input_json()?;
            emit(&workspace.apply_patch_at(expected, &patch, approval, true)?)
        }
        ["search-tree", needle, limit] => emit(&workspace.search_tree(needle, limit.parse()?)?),
        ["compare-manifests"] => {
            let input: Comparison = input_json()?;
            emit(&compare_manifests(&input.base, &input.target)?)
        }
        ["review-patch"] => {
            let patch: Patch = input_json()?;
            emit(&workspace.review_patch(&patch)?)
        }
        ["apply-patch", review, "--confirm"] => {
            let patch: Patch = input_json()?;
            emit(&workspace.apply_patch(&patch, review, true)?)
        }
        ["merge-preview"] => {
            let input: MergeInput = input_json()?;
            emit(&merge_preview(&input)?)
        }
        _ => Err("invalid command".into()),
    }
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("workspace-probe: {error}");
            ExitCode::FAILURE
        }
    }
}
