//! Explicit local launch approval, distinct from worker identity or product
//! authorization. Cooperative scheduler-root lock required for all operations.
//! The holder of the approval key and a hostile local writer remain trusted.
use super::sealed_result::{self, KeySpec};
use super::{
    File, Path, PathBuf, Read, Result, Root, Scope, digest, directory, output, private_file,
};
use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
};
const POLICY: &str = "launch-approval.v1";
const MAX: u64 = 32768;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    version: u32,
    root: PathBuf,
    owner: String,
    workspace: String,
    project: Option<String>,
    conversation: Option<String>,
    key_sha256: String,
}
fn policy(root: &Root, s: &Scope, sha: &str) -> Policy {
    Policy {
        version: 1,
        root: root.path.clone(),
        owner: s.owner.as_str().into(),
        workspace: s.workspace.as_str().into(),
        project: s.project.as_ref().map(|p| p.as_str().into()),
        conversation: s.conversation.as_ref().map(|p| p.as_str().into()),
        key_sha256: sha.into(),
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    policy: Policy,
    config_sha256: String,
    job_binding: String,
    messages: PathBuf,
    results: PathBuf,
    expires_ms: u64,
    max_runs: u32,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ticket {
    body: Body,
    nonce: [u8; 24],
    tag: [u8; 16],
}
fn hash(raw: &[u8]) -> String {
    format!("{:x}", Sha256::digest(raw))
}
fn read(p: &Path) -> Result<Option<Vec<u8>>> {
    let m = match fs::symlink_metadata(p) {
        Ok(_) => private_file(p)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if m.len() == 0 || m.len() > MAX {
        return Err("approval record size".into());
    }
    let mut raw = Vec::new();
    File::open(p)?.take(MAX + 1).read_to_end(&mut raw)?;
    if raw.len() as u64 != m.len() || raw.len() as u64 > MAX {
        return Err("approval record changed".into());
    }
    Ok(Some(raw))
}
fn write(p: &Path, raw: &[u8]) -> Result<()> {
    if raw.is_empty() || raw.len() as u64 > MAX {
        return Err("approval record size".into());
    }
    let parent = p.parent().ok_or("approval path invalid")?;
    let mut t = tempfile::NamedTempFile::new_in(parent)?;
    t.write_all(raw)?;
    t.as_file().sync_all()?;
    t.persist_noclobber(p)
        .map_err(|_| "approval exists or publication failed")?;
    #[cfg(unix)]
    File::open(parent)?.sync_all()?;
    Ok(())
}
fn paths(root: &Root, sha: &str) -> Result<(PathBuf, PathBuf)> {
    digest(sha)?;
    Ok((
        root.path.join(format!("launch-{sha}.json")),
        root.path.join(format!("launch-{sha}.closed")),
    ))
}
fn aad(body: &Body) -> Result<Vec<u8>> {
    Ok(serde_json::to_vec(&("rustollama-local-launch-v1", body))?)
}
fn tag(body: &Body, key: &[u8; 32], nonce: &[u8; 24]) -> Result<[u8; 16]> {
    let cipher = XChaCha20Poly1305::new_from_slice(key).map_err(|_| "approval key invalid")?;
    let ct = cipher
        .encrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: &[],
                aad: &aad(body)?,
            },
        )
        .map_err(|_| "approval signing failed")?;
    ct.try_into().map_err(|_| "approval tag size".into())
}
fn verify(t: &Ticket, body: &Body, key: &[u8; 32]) -> Result<()> {
    if &t.body != body {
        return Err("approval context mismatch".into());
    }
    let cipher = XChaCha20Poly1305::new_from_slice(key).map_err(|_| "approval key invalid")?;
    let plain = cipher
        .decrypt(
            XNonce::from_slice(&t.nonce),
            Payload {
                msg: &t.tag,
                aad: &aad(body)?,
            },
        )
        .map_err(|_| "approval authentication failed")?;
    if !plain.is_empty() {
        return Err("approval payload invalid".into());
    }
    Ok(())
}
fn raw_policy(root: &Root) -> Result<Option<Policy>> {
    let p: Option<Policy> = read(&root.path.join(POLICY))?
        .map(|raw| serde_json::from_slice(&raw))
        .transpose()?;
    if let Some(p) = &p {
        digest(&p.key_sha256)?;
        if p.version != 1 {
            return Err("invalid launch policy version".into());
        }
    }
    Ok(p)
}
fn retirement(root: &Root, sha: &str) -> Result<PathBuf> {
    digest(sha)?;
    Ok(root.path.join(format!("authority-retire-{sha}.json")))
}
fn load_policy(root: &Root) -> Result<Option<Policy>> {
    let p = raw_policy(root)?;
    if let Some(p) = &p {
        if read(&retirement(root, &p.key_sha256)?)?.is_some() {
            return Err("authority rotation pending; explicit resume required".into());
        }
    } else {
        for e in fs::read_dir(&root.path)? {
            if e?
                .file_name()
                .to_str()
                .is_some_and(|s| s.starts_with("authority-retire-"))
            {
                return Err("authority policy missing with retirement history".into());
            }
        }
    }
    Ok(p)
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rotation {
    old: Policy,
    new: Policy,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Retirement {
    rotation: Rotation,
    old_nonce: [u8; 24],
    old_tag: [u8; 16],
    new_nonce: [u8; 24],
    new_tag: [u8; 16],
}
fn rotation_digest(r: &Rotation) -> Result<String> {
    Ok(hash(&serde_json::to_vec(&(
        "rustollama-authority-rotation-v1",
        r,
    ))?))
}
fn rotation_tag(r: &Rotation, key: &[u8; 32], nonce: &[u8; 24], role: &str) -> Result<[u8; 16]> {
    let cipher = XChaCha20Poly1305::new_from_slice(key).map_err(|_| "authority key invalid")?;
    let aad = serde_json::to_vec(&("rustollama-authority-retirement-v1", role, r))?;
    let ct = cipher
        .encrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: &[],
                aad: &aad,
            },
        )
        .map_err(|_| "authority tag failed")?;
    ct.try_into().map_err(|_| "authority tag length".into())
}
impl Retirement {
    fn create(rotation: Rotation, old: &[u8; 32], new: &[u8; 32]) -> Result<Self> {
        let mut old_nonce = [0; 24];
        let mut new_nonce = [0; 24];
        getrandom::fill(&mut old_nonce).map_err(|_| "OS randomness unavailable")?;
        getrandom::fill(&mut new_nonce).map_err(|_| "OS randomness unavailable")?;
        Ok(Self {
            old_tag: rotation_tag(&rotation, old, &old_nonce, "old")?,
            new_tag: rotation_tag(&rotation, new, &new_nonce, "new")?,
            rotation,
            old_nonce,
            new_nonce,
        })
    }
    fn verify(&self, r: &Rotation, old: &[u8; 32], new: &[u8; 32]) -> Result<()> {
        if &self.rotation != r {
            return Err("authority retirement context mismatch".into());
        }
        for (role, key, nonce, tag) in [
            ("old", old, &self.old_nonce, &self.old_tag),
            ("new", new, &self.new_nonce, &self.new_tag),
        ] {
            let cipher =
                XChaCha20Poly1305::new_from_slice(key).map_err(|_| "authority key invalid")?;
            let aad = serde_json::to_vec(&("rustollama-authority-retirement-v1", role, r))?;
            let plain = cipher
                .decrypt(
                    XNonce::from_slice(nonce),
                    Payload {
                        msg: tag,
                        aad: &aad,
                    },
                )
                .map_err(|_| "authority retirement authentication failed")?;
            if !plain.is_empty() {
                return Err("authority retirement payload invalid".into());
            }
        }
        Ok(())
    }
}
fn replace_policy(root: &Root, p: &Policy) -> Result<()> {
    let mut t = tempfile::NamedTempFile::new_in(&root.path)?;
    t.write_all(&serde_json::to_vec(p)?)?;
    t.as_file().sync_all()?;
    t.persist(root.path.join(POLICY))
        .map_err(|_| "authority policy replacement failed")?;
    #[cfg(unix)]
    File::open(&root.path)?.sync_all()?;
    Ok(())
}
/// Called only under the scheduler root lock and a quiescent EditorSession.
/// Publish retirement intent first: current binaries deny launch until the
/// exact reviewed replacement has been completed. No automatic rollback.
pub(super) fn rotate(
    root: &Root,
    s: &Scope,
    old: &KeySpec,
    new: &KeySpec,
    expected: Option<&str>,
) -> Result<()> {
    if old.sha256 == new.sha256 {
        return Err("authority rotation requires a distinct key".into());
    }
    let r = Rotation {
        old: policy(root, s, &old.sha256),
        new: policy(root, s, &new.sha256),
    };
    let current = raw_policy(root)?.ok_or("launch policy missing")?;
    if current != r.old && current != r.new {
        return Err("authority rotation scope/key mismatch".into());
    }
    if read(&retirement(root, &new.sha256)?)?.is_some() {
        return Err("retired authority cannot be reused".into());
    }
    let old_key = sealed_result::key(old, &[root.path.as_path()])?;
    let new_key = sealed_result::key(new, &[root.path.as_path()])?;
    let path = retirement(root, &old.sha256)?;
    let receipt = read(&path)?
        .map(|raw| serde_json::from_slice::<Retirement>(&raw))
        .transpose()?;
    if let Some(receipt) = &receipt {
        receipt.verify(&r, &old_key, &new_key)?;
    }
    if current == r.new && receipt.is_none() {
        return Err("authority replacement lacks retirement evidence".into());
    }
    let review = rotation_digest(&r)?;
    if let Some(expected) = expected {
        digest(expected)?;
        if expected != review {
            return Err("authority rotation review changed".into());
        }
        if current == r.old {
            if receipt.is_none() {
                let intent = Retirement::create(r.clone(), &old_key, &new_key)?;
                write(&path, &serde_json::to_vec(&intent)?)?;
            }
            replace_policy(root, &r.new)?;
        }
        if load_policy(root)? != Some(r.new.clone()) {
            return Err("authority replacement verification failed".into());
        }
    }
    output(
        &serde_json::json!({"review_sha256":review,"old_key_sha256":old.sha256,"new_key_sha256":new.sha256,
        "state":if expected.is_some()||current==r.new{"applied"}else if receipt.is_some(){"pending"}else{"preview"},
        "old_tickets_invalidated":expected.is_some()||receipt.is_some(),"keys_deleted":false,"product_authority":false}),
    )
}

pub(super) fn init(root: &Root, s: &Scope, spec: &KeySpec) -> Result<()> {
    if load_policy(root)?.is_some() {
        return Err("launch policy already initialized".into());
    }
    let _k = sealed_result::key(spec, &[root.path.as_path()])?;
    write(
        &root.path.join(POLICY),
        &serde_json::to_vec(&policy(root, s, &spec.sha256))?,
    )?;
    output(&serde_json::json!({"required":true,"key_sha256":spec.sha256,"product_authority":false}))
}
fn body(
    root: &Root,
    s: &Scope,
    spec: &KeySpec,
    sha: &str,
    binding: &str,
    messages: &Path,
    results: &Path,
    expires: u64,
    max_runs: u32,
) -> Result<Body> {
    digest(sha)?;
    digest(binding)?;
    let p = load_policy(root)?.ok_or("launch approval policy not initialized")?;
    if p != policy(root, s, &spec.sha256) {
        return Err("launch policy scope/key mismatch".into());
    }
    let messages = directory(messages)?;
    let results = directory(results)?;
    let dirs = [root.path.as_path(), messages.as_path(), results.as_path()];
    for (i, a) in dirs.iter().enumerate() {
        for b in &dirs[i + 1..] {
            if a.starts_with(b) || b.starts_with(a) {
                return Err("overlapping approval roots".into());
            }
        }
    }
    if !(1..=32).contains(&max_runs) {
        return Err("launch run bound".into());
    }
    Ok(Body {
        policy: p,
        config_sha256: sha.into(),
        job_binding: binding.into(),
        messages,
        results,
        expires_ms: expires,
        max_runs,
    })
}
fn count(root: &Root) -> Result<()> {
    let mut n = 0;
    for entry in fs::read_dir(&root.path)? {
        let e = entry?;
        if e.file_name()
            .to_str()
            .is_some_and(|s| s.starts_with("launch-") && s.ends_with(".json"))
        {
            private_file(&e.path())?;
            n += 1;
            if n >= 512 {
                return Err("launch approval capacity".into());
            }
        }
    }
    Ok(())
}
pub(super) fn issue(
    root: &Root,
    s: &Scope,
    spec: &KeySpec,
    sha: &str,
    binding: &str,
    messages: &Path,
    results: &Path,
    expires: u64,
    max_runs: u32,
    now: u64,
) -> Result<()> {
    if expires <= now || expires - now > 86_400_000 {
        return Err("approval expiry".into());
    }
    let body = body(
        root, s, spec, sha, binding, messages, results, expires, max_runs,
    )?;
    let (p, closed) = paths(root, sha)?;
    if read(&closed)?.is_some() {
        return Err("approval closed".into());
    }
    count(root)?;
    let key = sealed_result::key(
        spec,
        &[
            root.path.as_path(),
            body.messages.as_path(),
            body.results.as_path(),
        ],
    )?;
    let mut nonce = [0_u8; 24];
    getrandom::fill(&mut nonce).map_err(|_| "OS randomness unavailable")?;
    let tag = tag(&body, &key, &nonce)?;
    let t = Ticket { body, nonce, tag };
    write(&p, &serde_json::to_vec(&t)?)?;
    output(
        &serde_json::json!({"config_sha256":sha,"expires_ms":expires,"max_runs":max_runs,"issued":true,"single_launch":true}),
    )
}
/// Check without consuming if consume=false; consume before Restore or effects.
/// A crash after consumption intentionally loses the approval, not its safety.
pub(super) fn authorize(
    root: &Root,
    s: &Scope,
    spec: Option<&KeySpec>,
    sha: &str,
    binding: &str,
    messages: &Path,
    results: &Path,
    expires: u64,
    max_runs: u32,
    now: u64,
    consume: bool,
) -> Result<()> {
    match (load_policy(root)?, spec) {
        (None, None) => return Ok(()),
        (Some(_), Some(_)) => {}
        _ => return Err("launch approval policy/key required; no fallback".into()),
    }
    let spec = spec.ok_or("approval key required")?;
    if expires <= now || expires - now > 86_400_000 {
        return Err("approval expired".into());
    }
    let b = body(
        root, s, spec, sha, binding, messages, results, expires, max_runs,
    )?;
    let (p, closed) = paths(root, sha)?;
    if read(&closed)?.is_some() {
        return Err("launch approval already closed".into());
    }
    let raw = read(&p)?.ok_or("launch approval missing")?;
    let t: Ticket = serde_json::from_slice(&raw).map_err(|_| "invalid launch approval")?;
    let k = sealed_result::key(
        spec,
        &[
            root.path.as_path(),
            b.messages.as_path(),
            b.results.as_path(),
        ],
    )?;
    verify(&t, &b, &k)?;
    if consume {
        write(&closed, &serde_json::to_vec(&("consumed", hash(&raw)))?)?;
    }
    Ok(())
}
pub(super) fn status(root: &Root, s: &Scope, sha: &str, revoke: bool) -> Result<()> {
    let p = load_policy(root)?.ok_or("launch policy missing")?;
    if p != policy(root, s, &p.key_sha256) {
        return Err("launch policy scope mismatch".into());
    }
    let (ticket, closed) = paths(root, sha)?;
    let raw = read(&ticket)?.ok_or("approval missing")?;
    let t: Ticket = serde_json::from_slice(&raw).map_err(|_| "invalid approval record")?;
    if t.body.config_sha256 != sha || t.body.policy != policy(root, s, &t.body.policy.key_sha256) {
        return Err("approval mismatch".into());
    }
    let retired = t.body.policy != p;
    if retired {
        let record = read(&retirement(root, &t.body.policy.key_sha256)?)?
            .ok_or("approval authority mismatch")?;
        let record: Retirement = serde_json::from_slice(&record)?;
        if record.rotation.old != t.body.policy {
            return Err("approval retirement mismatch".into());
        }
        if revoke {
            return Err("retired authority ticket cannot be revoked again".into());
        }
    }
    let fingerprint = hash(&raw);
    let status = match read(&closed)? {
        Some(raw) => {
            let (state, h): (String, String) =
                serde_json::from_slice(&raw).map_err(|_| "invalid approval closure")?;
            if h != fingerprint || !matches!(state.as_str(), "consumed" | "revoked") {
                return Err("approval closure mismatch".into());
            }
            if revoke {
                return Err("approval already closed".into());
            }
            state
        }
        None if revoke => {
            write(&closed, &serde_json::to_vec(&("revoked", fingerprint))?)?;
            "revoked".into()
        }
        None if retired => "retired".into(),
        None => "issued".into(),
    };
    output(
        &serde_json::json!({"config_sha256":sha,"state":status,"authority_retired":retired,"expires_ms":t.body.expires_ms,"tag_verified":false,"live_worker_authenticated":false}),
    )
}
/// Bounded local evidence inventory. Current tags verified; historical tags
/// and retirement receipts are structural observations only. Retain all
/// named keys and tickets, including closed ones (anti-replay).
pub(super) fn retention_review(root: &Root, s: &Scope, spec: &KeySpec) -> Result<()> {
    let key = sealed_result::key(spec, &[root.path.as_path()])?;
    output(&review_authority(root, s, &spec.sha256, &key, None)?)
}
pub(super) fn audit_history(
    root: &Root,
    s: &Scope,
    keys: &std::collections::BTreeMap<String, zeroize::Zeroizing<[u8; 32]>>,
) -> Result<serde_json::Value> {
    let p = load_policy(root)?.ok_or("launch policy missing")?;
    let key = history_key(keys, &p.key_sha256)?;
    review_authority(root, s, &p.key_sha256, key, Some(keys))
}
fn history_key<'a>(
    keys: &'a std::collections::BTreeMap<String, zeroize::Zeroizing<[u8; 32]>>,
    sha: &str,
) -> Result<&'a [u8; 32]> {
    let k = keys.get(sha).ok_or("missing historical authority key")?;
    if hash(&k[..]) != sha {
        return Err("historical authority key fingerprint mismatch".into());
    }
    Ok(k)
}
fn review_authority(
    root: &Root,
    s: &Scope,
    active_sha: &str,
    key: &[u8; 32],
    history: Option<&std::collections::BTreeMap<String, zeroize::Zeroizing<[u8; 32]>>>,
) -> Result<serde_json::Value> {
    use std::collections::{BTreeMap, BTreeSet};
    let p = load_policy(root)?.ok_or("launch policy missing")?;
    if p != policy(root, s, active_sha) {
        return Err("approval review policy mismatch".into());
    }
    let mut tickets = BTreeMap::new();
    let mut closures = BTreeSet::new();
    let mut retirements = BTreeMap::new();
    let mut keys = BTreeSet::from([p.key_sha256.clone()]);
    for e in fs::read_dir(&root.path)? {
        let e = e?;
        let name = e.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if let Some(id) = name
            .strip_prefix("launch-")
            .and_then(|n| n.strip_suffix(".json"))
        {
            digest(id)?;
            let raw = read(&e.path())?.ok_or("approval inventory changed")?;
            let t: Ticket = serde_json::from_slice(&raw)?;
            digest(&t.body.policy.key_sha256)?;
            digest(&t.body.job_binding)?;
            if t.body.config_sha256 != id
                || t.body.policy != policy(root, s, &t.body.policy.key_sha256)
            {
                return Err("approval inventory binding mismatch".into());
            }
            if tickets.insert(id.to_owned(), (t, hash(&raw))).is_some() || tickets.len() > 512 {
                return Err("approval inventory capacity".into());
            }
        } else if let Some(id) = name
            .strip_prefix("launch-")
            .and_then(|n| n.strip_suffix(".closed"))
        {
            digest(id)?;
            private_file(&e.path())?;
            if !closures.insert(id.to_owned()) || closures.len() > 512 {
                return Err("closure inventory capacity".into());
            }
        } else if let Some(id) = name
            .strip_prefix("authority-retire-")
            .and_then(|n| n.strip_suffix(".json"))
        {
            digest(id)?;
            let raw = read(&e.path())?.ok_or("retirement inventory changed")?;
            let r: Retirement = serde_json::from_slice(&raw)?;
            digest(&r.rotation.new.key_sha256)?;
            if r.rotation.old != policy(root, s, id)
                || r.rotation.new != policy(root, s, &r.rotation.new.key_sha256)
                || r.rotation.new.key_sha256 == id
            {
                return Err("retirement inventory mismatch".into());
            }
            if let Some(history) = history {
                r.verify(
                    &r.rotation,
                    history_key(history, id)?,
                    history_key(history, &r.rotation.new.key_sha256)?,
                )?;
            }
            keys.insert(id.to_owned());
            keys.insert(r.rotation.new.key_sha256.clone());
            if retirements.insert(id.to_owned(), hash(&raw)).is_some() || retirements.len() > 512 {
                return Err("retirement inventory capacity".into());
            }
        } else if name.starts_with("launch-") || name.starts_with("authority-retire-") {
            if name != POLICY {
                return Err("unexpected authority record".into());
            }
        }
    }
    if closures.iter().any(|id| !tickets.contains_key(id)) {
        return Err("orphan approval closure".into());
    }
    let mut records = Vec::new();
    for (id, (t, fingerprint)) in &tickets {
        let retired = t.body.policy != p;
        if retired && !retirements.contains_key(&t.body.policy.key_sha256) {
            return Err("retired ticket lacks evidence".into());
        }
        if let Some(history) = history {
            verify(t, &t.body, history_key(history, &t.body.policy.key_sha256)?)?;
        } else if !retired {
            verify(t, &t.body, key)?;
        }
        keys.insert(t.body.policy.key_sha256.clone());
        let (_, closed) = paths(root, id)?;
        let closure = read(&closed)?;
        if closure.is_some() != closures.contains(id) {
            return Err("closure inventory changed".into());
        }
        let (state, closure_sha) = match closure {
            Some(raw) => {
                let (state, h): (String, String) = serde_json::from_slice(&raw)?;
                if h != *fingerprint || !matches!(state.as_str(), "consumed" | "revoked") {
                    return Err("approval closure mismatch".into());
                }
                (state, Some(hash(&raw)))
            }
            None => (
                (if retired { "retired" } else { "issued" }).to_owned(),
                None,
            ),
        };
        records.push(serde_json::json!({"config_sha256":id,"ticket_sha256":fingerprint,"closure_sha256":closure_sha,
            "authority_key_sha256":t.body.policy.key_sha256,"state":state,"expires_ms":t.body.expires_ms,
            "tag_verified":history.is_some()||!retired,"disposition":"retain_anti_replay"}));
    }
    let review = hash(&serde_json::to_vec(&(
        "rustollama-authority-retention-v2",
        &p,
        &records,
        &retirements,
        &keys,
        history.is_some(),
    ))?);
    Ok(
        serde_json::json!({"review_sha256":review,"records":records,"retirement_record_hashes":retirements,
        "required_key_fingerprints":keys,"historical_receipts_authenticated":history.is_some(),
        "closures_authenticated":false,"deletion_authorized":false}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    fn body() -> Body {
        Body {
            policy: Policy {
                version: 1,
                root: "root".into(),
                owner: "o".into(),
                workspace: "w".into(),
                project: None,
                conversation: None,
                key_sha256: "a".repeat(64),
            },
            config_sha256: "b".repeat(64),
            job_binding: "c".repeat(64),
            messages: "m".into(),
            results: "r".into(),
            expires_ms: 100,
            max_runs: 1,
        }
    }
    #[test]
    fn ticket_binds_every_field_and_key() -> Result<()> {
        let b = body();
        let key = [7; 32];
        let nonce = [5; 24];
        let mut t = Ticket {
            tag: tag(&b, &key, &nonce)?,
            body: b.clone(),
            nonce,
        };
        verify(&t, &b, &key)?;
        assert!(verify(&t, &b, &[9; 32]).is_err());
        let mut changed = b.clone();
        changed.results = "other".into();
        assert!(verify(&t, &changed, &key).is_err());
        changed = b.clone();
        changed.max_runs = 2;
        assert!(verify(&t, &changed, &key).is_err());
        t.body = changed.clone();
        assert!(verify(&t, &changed, &key).is_err());
        t.body = b.clone();
        t.tag[0] ^= 1;
        assert!(verify(&t, &b, &key).is_err());
        Ok(())
    }
    #[test]
    fn retirement_requires_both_keys_and_exact_context() -> Result<()> {
        let old = body().policy;
        let mut new = old.clone();
        new.key_sha256 = "b".repeat(64);
        let r = Rotation { old, new };
        let receipt = Retirement::create(r.clone(), &[7; 32], &[8; 32])?;
        receipt.verify(&r, &[7; 32], &[8; 32])?;
        assert!(receipt.verify(&r, &[9; 32], &[8; 32]).is_err());
        assert!(receipt.verify(&r, &[7; 32], &[9; 32]).is_err());
        let mut other = r.clone();
        other.new.workspace = "different".into();
        assert_ne!(rotation_digest(&r)?, rotation_digest(&other)?);
        assert!(receipt.verify(&other, &[7; 32], &[8; 32]).is_err());
        Ok(())
    }
    #[test]
    fn pending_retirement_blocks_policy_until_replaced() -> Result<()> {
        let d = tempfile::tempdir()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(d.path(), fs::Permissions::from_mode(0o700))?;
        }
        let root = Root::lock(d.path())?;
        let old = body().policy;
        let mut new = old.clone();
        new.key_sha256 = "b".repeat(64);
        write(&root.path.join(POLICY), &serde_json::to_vec(&old)?)?;
        assert_eq!(load_policy(&root)?, Some(old.clone()));
        let r = Rotation {
            old: old.clone(),
            new: new.clone(),
        };
        let intent = Retirement::create(r, &[7; 32], &[8; 32])?;
        let path = retirement(&root, &old.key_sha256)?;
        write(&path, &serde_json::to_vec(&intent)?)?;
        assert!(load_policy(&root).is_err());
        replace_policy(&root, &new)?;
        assert_eq!(load_policy(&root)?, Some(new));
        assert!(read(&path)?.is_some());
        Ok(())
    }
    #[test]
    fn immutable_closure_never_overwrites() -> Result<()> {
        let d = tempfile::tempdir()?;
        let p = d.path().join("closed");
        write(&p, b"consumed")?;
        assert!(write(&p, b"revoked").is_err());
        assert_eq!(fs::read(p)?, b"consumed");
        Ok(())
    }
}
