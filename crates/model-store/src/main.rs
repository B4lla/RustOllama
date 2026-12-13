use ai_model_store::{
    Limits, Store,
    catalog::{CatalogFilter, Change, ReferenceHead},
    ollama,
};
use std::{error::Error, path::Path, process::ExitCode};

const HELP: &str = "Offline laboratory (private existing directory; no runtime activation)\n\
model-store-probe import ROOT FILE MAX_IMPORT_BYTES MAX_COMMITTED_BYTES METADATA_BYTES [EXPECTED_SHA256|-] [SOURCE_LABEL|-]\n\
model-store-probe inspect ROOT MANIFEST_SHA256\n\
model-store-probe verify ROOT MANIFEST_SHA256\n\
model-store-probe list ROOT MAX_COUNT\n\
model-store-probe tag ROOT TAG MANIFEST_SHA256\n\
model-store-probe resolve ROOT TAG\n\
model-store-probe usage ROOT\n\
model-store-probe references ROOT\n\
model-store-probe catalog ROOT LIMIT [AFTER|-]\n\
model-store-probe tag-history ROOT TAG\n\
model-store-probe inventory ROOT\n\
model-store-probe cleanup-preview ROOT\n\
model-store-probe change-reference ROOT GENERATION HEAD_SHA256|- CHANGE_JSON\n\
model-store-probe ollama-preview OLLAMA_ROOT REGISTRY NAMESPACE MODEL TAG\n\
model-store-probe ollama-import-weights ROOT OLLAMA_ROOT REGISTRY NAMESPACE MODEL TAG MANIFEST_SHA256 MAX_IMPORT_BYTES MAX_COMMITTED_BYTES METADATA_BYTES --weights-only";

fn run() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.into_string().map_err(|_| "non-UTF-8 argument"))
        .collect::<Result<_, _>>()?;
    if args.is_empty() || (args.len() == 1 && args[0] == "--help") {
        println!("{HELP}");
        return Ok(());
    }
    let command = args[0].as_str();
    if command == "ollama-preview" && args.len() == 6 {
        let parts: Vec<&str> = args[2..6].iter().map(String::as_str).collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&ollama::preview(Path::new(&args[1]), &parts)?)?
        );
        return Ok(());
    }
    if command == "ollama-import-weights" && args.len() == 12 && args[11] == "--weights-only" {
        let source = Path::new(&args[2]);
        let parts: Vec<&str> = args[3..7].iter().map(String::as_str).collect();
        let reviewed = ollama::preview(source, &parts)?;
        if reviewed.manifest_sha256 != args[7] {
            return Err("manifest changed; review again".into());
        }
        let limits = Limits {
            max_import_bytes: args[8].parse()?,
            max_committed_blob_bytes: args[9].parse()?,
            metadata_bytes: args[10].parse()?,
        };
        let target = Path::new(&args[1]);
        let src = source.canonicalize()?;
        let dst = target.canonicalize()?;
        if dst.starts_with(&src) || src.starts_with(&dst) {
            return Err("overlapping source/destination".into());
        }
        let mut store = Store::open(target)?;
        println!(
            "{}",
            serde_json::to_string_pretty(&store.import_ollama_weights(
                source,
                &parts,
                &reviewed,
                true,
                limits,
                |_| true
            )?)?
        );
        return Ok(());
    }
    // Validate shape and numeric arguments before opening/initializing a store.
    let limits = match (command, args.len()) {
        ("import", 6..=8) => Some(Limits {
            max_import_bytes: args[3].parse()?,
            max_committed_blob_bytes: args[4].parse()?,
            metadata_bytes: args[5].parse()?,
        }),
        ("inspect" | "verify" | "list" | "resolve" | "tag-history", 3)
        | ("tag", 4)
        | ("usage" | "references" | "inventory" | "cleanup-preview", 2)
        | ("catalog", 3..=4)
        | ("change-reference", 5) => None,
        _ => return Err(HELP.into()),
    };
    let count = if command == "list" {
        Some(args[2].parse::<usize>()?)
    } else {
        None
    };
    let change = if command == "change-reference" {
        let head = ReferenceHead {
            generation: args[2].parse()?,
            sha256: if args[3] == "-" {
                None
            } else {
                Some(args[3].clone())
            },
        };
        Some((head, serde_json::from_str::<Change>(&args[4])?))
    } else {
        None
    };
    let catalog_limit = if command == "catalog" {
        Some(args[2].parse::<usize>()?)
    } else {
        None
    };
    let store = Store::open(Path::new(&args[1]))?;
    let result = match command {
        "import" => {
            let expected = args.get(6).map(String::as_str).filter(|s| *s != "-");
            let source = args.get(7).map(String::as_str).filter(|s| *s != "-");
            let imported = store.import(
                Path::new(&args[2]),
                source,
                expected,
                limits.ok_or("missing limits")?,
                |_| true,
            )?;
            serde_json::to_value(imported)?
        }
        "inspect" => serde_json::to_value(store.inspect(&args[2])?)?,
        "verify" => {
            serde_json::json!({"hash_verified": true, "runtime_validated": false, "manifest": store.verify(&args[2])?})
        }
        "list" => serde_json::to_value(store.list(count.ok_or("missing count")?)?)?,
        "tag" => {
            store.tag(&args[2], &args[3])?;
            serde_json::json!({"created": true})
        }
        "resolve" => serde_json::json!({"manifest_sha256": store.resolve_tag(&args[2])?}),
        "usage" => serde_json::json!({"committed_blob_bytes": store.committed_bytes()?}),
        "references" => serde_json::to_value(store.reference_summary()?)?,
        "catalog" => serde_json::to_value(store.catalog_page(
            &store.reference_summary()?.head,
            &CatalogFilter::default(),
            args.get(3).map(String::as_str).filter(|s| *s != "-"),
            catalog_limit.ok_or("missing limit")?,
        )?)?,
        "tag-history" => serde_json::to_value(store.catalog_tag(&args[2])?)?,
        "inventory" => serde_json::to_value(store.inventory()?)?,
        "cleanup-preview" => serde_json::to_value(store.cleanup_preview()?)?,
        "change-reference" => {
            let (head, change) = change.ok_or("missing change")?;
            serde_json::to_value(store.change_reference(&head, change)?)?
        }
        _ => return Err(HELP.into()),
    };
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
