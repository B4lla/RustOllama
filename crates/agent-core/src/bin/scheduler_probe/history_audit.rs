//! Local, offline evidence audit. Historical keys are explicit and zeroized;
//! closure records are structural, not authenticated receipts. No key purge,
//! restore cutover, or proof of global inventory completeness.
use super::{
    File, Path, Read, Result, Root, Scope, digest, directory, error, local_approval,
    local_recovery, message_registry, output, private_file, sealed_message_store,
    sealed_result::{self, KeySpec, Vault},
};
use crate::scheduler::durable::{editor::EditorSession, sqlite::SqliteCheckpointStore};
use sha2::{Digest, Sha256};
use sqlx::Connection;
use std::collections::{BTreeMap, BTreeSet};
use zeroize::Zeroizing;

const MAX_KEYS: usize = 256;
const MAX_MANIFEST: u64 = 128 * 1024;
type Keys = BTreeMap<String, Zeroizing<[u8; 32]>>;
fn load_keys(path: &Path, roots: &[&Path]) -> Result<Keys> {
    let parent = directory(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    for root in roots {
        if parent.starts_with(root) || root.starts_with(&parent) {
            return Err("key manifest overlaps protected roots".into());
        }
    }
    let m = private_file(path)?;
    if m.len() == 0 || m.len() > MAX_MANIFEST {
        return Err("historical key manifest size".into());
    }
    let mut raw = Zeroizing::new(Vec::new());
    File::open(path)?
        .take(MAX_MANIFEST + 1)
        .read_to_end(&mut raw)?;
    if raw.len() as u64 != m.len() {
        return Err("key manifest changed".into());
    }
    let specs: Vec<KeySpec> = serde_json::from_slice(&raw)?;
    if specs.is_empty() || specs.len() > MAX_KEYS {
        return Err("historical key manifest count".into());
    }
    let mut keys = Keys::new();
    for spec in specs {
        if keys.contains_key(&spec.sha256) {
            return Err("duplicate key fingerprint".into());
        }
        let key = sealed_result::key(&spec, roots)?;
        keys.insert(spec.sha256, key);
    }
    Ok(keys)
}
fn dependencies(
    report: &serde_json::Value,
    category: &str,
    out: &mut BTreeMap<String, BTreeSet<String>>,
) -> Result<()> {
    let map = report
        .get("dependencies")
        .and_then(|v| v.as_object())
        .ok_or("audit dependency map missing")?;
    for (sha, items) in map {
        digest(sha)?;
        let items = items.as_array().ok_or("audit dependency list invalid")?;
        for item in items {
            let item = item.as_str().ok_or("audit dependency invalid")?;
            out.entry(sha.clone())
                .or_default()
                .insert(format!("{category}:{item}"));
        }
    }
    Ok(())
}
pub(super) async fn audit(
    root: &Root,
    scope: &Scope,
    messages: &Path,
    results: &Path,
    msg_key: &KeySpec,
    result_key: &KeySpec,
    manifest: &Path,
    expected: Option<&str>,
) -> Result<()> {
    if let Some(h) = expected {
        digest(h)?;
    }
    let messages = directory(messages)?;
    let results = directory(results)?;
    let registry = message_registry(root, &messages)?.ok_or("external prompt registry required")?;
    let result_registry = std::env::var_os("RUSTOLLAMA_SCHEDULER_TOMBSTONES")
        .ok_or("external result ledger required")?;
    let result_registry = directory(Path::new(&result_registry))?;
    let dirs = [
        root.path.as_path(),
        messages.as_path(),
        results.as_path(),
        registry.as_path(),
        result_registry.as_path(),
    ];
    for (i, p) in dirs.iter().enumerate() {
        for q in &dirs[i + 1..] {
            if p.starts_with(q) || q.starts_with(p) {
                return Err("audit roots must be distinct".into());
            }
        }
    }
    let keys = load_keys(manifest, &dirs)?;
    for spec in [msg_key, result_key] {
        if !keys.contains_key(&spec.sha256) {
            return Err("active vault key missing from historical manifest".into());
        }
        // Verify even when the caller provides an alternative key reference.
        sealed_result::key(spec, &dirs)?;
    }
    let mut conn = root.connect(false, true).await?;
    let store = SqliteCheckpointStore::open(&mut conn)
        .await
        .map_err(error)?;
    let q = EditorSession::open(store, scope.clone())
        .await
        .map_err(error)?;
    let generation = q.generation();
    drop(q);
    conn.close().await?;
    let messages = sealed_message_store(root, &messages, scope, msg_key, false)?;
    let result_root = Root::lock(&results)?;
    let _vault = Vault::open(root, &result_root, scope, Some(result_key))?;
    let prompt_report = messages.audit_deleted(scope, &keys).map_err(error)?;
    let result_report = local_recovery::audit_history(root, scope, &keys)?;
    let authority = local_approval::audit_history(root, scope, &keys)?;
    let mut deps = BTreeMap::new();
    dependencies(&prompt_report, "prompt", &mut deps)?;
    dependencies(&result_report, "result", &mut deps)?;
    deps.entry(result_key.sha256.clone())
        .or_default()
        .insert("active-result-vault".into());
    let authority_keys = authority
        .get("required_key_fingerprints")
        .and_then(|v| v.as_array())
        .ok_or("authority key inventory missing")?;
    for value in authority_keys {
        let sha = value.as_str().ok_or("authority fingerprint invalid")?;
        digest(sha)?;
        deps.entry(sha.to_owned())
            .or_default()
            .insert("launch-authority-history".into());
    }
    let unused: Vec<_> = keys
        .keys()
        .filter(|k| !deps.contains_key(*k))
        .cloned()
        .collect();
    let review = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(
            "rustollama-scheduler-history-audit-v1",
            generation,
            &root.path,
            &result_root.path,
            &prompt_report,
            &result_report,
            &authority,
            &deps,
            &unused
        ))?)
    );
    if expected.is_some_and(|h| h != review) {
        return Err("historical audit digest changed".into());
    }
    output(
        &serde_json::json!({"review_sha256":review,"generation":generation,"prompt_history":prompt_report,
        "result_history":result_report,"authority_history":authority,"required_keys":deps,
        "supplied_unreferenced_keys":unused,"expected_digest_matched":expected.is_some(),
        "global_inventory_complete":false,"key_retirement_authorized":false,"restore_authorized":false,
        "closures_authenticated":false,"external_backups_reviewed":false}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dependency_union_keeps_roles_and_rejects_bad_fingerprints() -> Result<()> {
        let sha = "a".repeat(64);
        let mut map = BTreeMap::new();
        let report = serde_json::json!({"dependencies":{(sha.clone()):["one"]}});
        dependencies(&report, "prompt", &mut map)?;
        dependencies(&report, "result", &mut map)?;
        assert_eq!(map.get(&sha).ok_or("missing key")?.len(), 2);
        assert!(
            dependencies(
                &serde_json::json!({"dependencies":{"bad":["one"]}}),
                "prompt",
                &mut map
            )
            .is_err()
        );
        Ok(())
    }
}
