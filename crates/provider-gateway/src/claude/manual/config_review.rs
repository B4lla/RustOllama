//! Conservative local settings inventory, not an effective Claude parser.
//! No login files, commands, endpoint requests, writes or automatic approval.
//! Settings may contain secrets; return only categories, counts and hashes.
use super::{
    Verified,
    native::{self, Prepared},
};
use crate::{AccountKey, Scope};
use ai_domain::EvidenceId;
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fmt, fs,
    io::Read,
    path::{Path, PathBuf},
};
const MAX_FILE: usize = 256 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Path,
    Io,
    Changed,
    Limit,
    Syntax,
    Review,
    Prohibited,
    Expired,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    User,
    Project,
    Local,
    ProjectMcp,
    Managed,
    ManagedMcp,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Missing,
    Present,
    External,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Finding {
    Hooks,
    Mcp,
    Stdio,
    Remote,
    UnknownTransport,
    Plugins,
    AgentsSkills,
    Permissions,
    Sandbox,
    Environment,
    BillingRouting,
    ModelContext,
    Telemetry,
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub source: Source,
    pub presence: Presence,
    pub hash: Option<[u8; 32]>,
    pub findings: Vec<Finding>,
    pub server_count: usize,
    pub prohibited: bool,
}
#[derive(Clone, PartialEq, Eq)]
pub struct Roots {
    config: PathBuf,
    workspace: PathBuf,
    managed: Option<PathBuf>,
}
fn is_link(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.file_type().is_symlink() || m.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        m.file_type().is_symlink()
    }
}
fn canonical_dir(p: &Path) -> Result<PathBuf, Error> {
    native::canonical(p, false).map_err(|_| Error::Path)
}
fn overlap(a: &Path, b: &Path) -> bool {
    native::overlap(a, b)
}
impl Roots {
    /// Explicit trusted host paths. None is uninspected managed configuration.
    pub fn new(config: &Path, workspace: &Path, managed: Option<&Path>) -> Result<Self, Error> {
        let config = canonical_dir(config)?;
        let workspace = canonical_dir(workspace)?;
        let managed = managed.map(canonical_dir).transpose()?;
        if overlap(&config, &workspace)
            || managed
                .as_ref()
                .is_some_and(|p| overlap(p, &config) || overlap(p, &workspace))
        {
            return Err(Error::Path);
        }
        Ok(Self {
            config,
            workspace,
            managed,
        })
    }
}
/// Reject duplicates recursively rather than silently accepting last value.
struct Unique(Value);
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Unique;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("JSON without duplicate keys")
            }
            fn visit_bool<E: de::Error>(self, v: bool) -> Result<Unique, E> {
                Ok(Unique(Value::Bool(v)))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Unique, E> {
                Ok(Unique(Value::from(v)))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Unique, E> {
                Ok(Unique(Value::from(v)))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Unique, E> {
                Ok(Unique(Value::from(v)))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Unique, E> {
                Ok(Unique(Value::String(v.into())))
            }
            fn visit_string<E: de::Error>(self, v: String) -> Result<Unique, E> {
                Ok(Unique(Value::String(v)))
            }
            fn visit_unit<E: de::Error>(self) -> Result<Unique, E> {
                Ok(Unique(Value::Null))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Unique, A::Error> {
                let mut out = Vec::new();
                while let Some(Unique(v)) = a.next_element::<Unique>()? {
                    if out.len() >= 2048 {
                        return Err(de::Error::custom("entry limit"));
                    }
                    out.push(v);
                }
                Ok(Unique(Value::Array(out)))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Unique, A::Error> {
                let mut out = serde_json::Map::new();
                while let Some((k, Unique(v))) = a.next_entry::<String, Unique>()? {
                    if out.len() >= 2048 || out.contains_key(&k) {
                        return Err(de::Error::custom("duplicate or limit"));
                    }
                    out.insert(k, v);
                }
                Ok(Unique(Value::Object(out)))
            }
        }
        d.deserialize_any(V)
    }
}
fn field(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_le_bytes());
    h.update(b);
}
fn path_field(h: &mut Sha256, p: &Path) -> Result<(), Error> {
    field(h, p.to_str().ok_or(Error::Path)?.as_bytes());
    Ok(())
}
fn file_meta(root: &Path, rel: &str) -> Result<Option<fs::Metadata>, Error> {
    canonical_dir(root)?;
    let mut at = root.to_path_buf();
    let mut parts = Path::new(rel).components().peekable();
    while let Some(c) = parts.next() {
        if !matches!(c, std::path::Component::Normal(_)) {
            return Err(Error::Path);
        }
        at.push(c.as_os_str());
        let m = match fs::symlink_metadata(&at) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(Error::Io),
        };
        if is_link(&m) || fs::canonicalize(&at).map_err(|_| Error::Io)? != at {
            return Err(Error::Path);
        }
        if parts.peek().is_some() {
            if !m.is_dir() {
                return Err(Error::Path);
            }
        } else {
            if !m.is_file() {
                return Err(Error::Path);
            }
            return Ok(Some(m));
        }
    }
    Err(Error::Path)
}
fn same(a: &fs::Metadata, b: &fs::Metadata) -> Result<bool, Error> {
    if a.len() != b.len()
        || a.modified().map_err(|_| Error::Io)? != b.modified().map_err(|_| Error::Io)?
    {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if a.dev() != b.dev() || a.ino() != b.ino() {
            return Ok(false);
        }
    }
    Ok(true)
}
fn read(root: &Path, rel: &str) -> Result<Option<Vec<u8>>, Error> {
    let Some(before) = file_meta(root, rel)? else {
        return Ok(None);
    };
    if before.len() > MAX_FILE as u64 {
        return Err(Error::Limit);
    }
    let path = root.join(rel);
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(0x00200000)
            .share_mode(0x00000001 | 0x00000002);
    }
    let f = opts.open(&path).map_err(|_| Error::Io)?;
    if is_link(&f.metadata().map_err(|_| Error::Io)?) {
        return Err(Error::Path);
    }
    if !same(&before, &f.metadata().map_err(|_| Error::Io)?)? {
        return Err(Error::Changed);
    }
    let mut raw = Vec::new();
    (&f).take((MAX_FILE + 1) as u64)
        .read_to_end(&mut raw)
        .map_err(|_| Error::Io)?;
    if raw.len() > MAX_FILE {
        return Err(Error::Limit);
    }
    if raw.len() as u64 != before.len()
        || !same(&before, &file_meta(root, rel)?.ok_or(Error::Changed)?)?
        || !same(&before, &f.metadata().map_err(|_| Error::Io)?)?
    {
        return Err(Error::Changed);
    }
    Ok(Some(raw))
}
fn add(i: &mut Item, f: Finding) {
    if !i.findings.contains(&f) {
        i.findings.push(f);
    }
}
fn classify(i: &mut Item, root: &serde_json::Map<String, Value>) -> Result<(), Error> {
    use Finding::*;
    for (k, v) in root {
        if matches!(i.source, Source::ProjectMcp | Source::ManagedMcp) {
            if k != "mcpServers" {
                add(i, Unknown);
                continue;
            }
            let servers = v.as_object().ok_or(Error::Syntax)?;
            if servers.len() > 128 {
                return Err(Error::Limit);
            }
            i.server_count = servers.len();
            add(i, Mcp);
            for s in servers.values() {
                let spec = s.as_object().ok_or(Error::Syntax)?;
                add(
                    i,
                    match spec.get("type").and_then(Value::as_str) {
                        Some("stdio") => Stdio,
                        Some("http" | "sse") => Remote,
                        None if spec.contains_key("command") => Stdio,
                        _ => UnknownTransport,
                    },
                );
                if spec.contains_key("env") || spec.contains_key("headers") {
                    add(i, Environment);
                }
            }
            continue;
        }
        match k.as_str() {
            "hooks" | "disableAllHooks" | "allowManagedHooksOnly" => add(i, Hooks),
            "enabledMcpjsonServers"
            | "disabledMcpjsonServers"
            | "enableAllProjectMcpServers"
            | "allowedMcpServers"
            | "deniedMcpServers"
            | "allowManagedMcpServersOnly"
            | "disableClaudeAiConnectors" => add(i, Mcp),
            "enabledPlugins"
            | "extraKnownMarketplaces"
            | "strictKnownMarketplaces"
            | "blockedMarketplaces"
            | "prependPlugins" => add(i, Plugins),
            "agent" | "agents" | "skills" | "disableSkills" | "claudeMdExcludes" => {
                add(i, AgentsSkills)
            }
            "permissions" => {
                add(i, Permissions);
                let p = v.as_object().ok_or(Error::Syntax)?;
                if let Some(mode) = p.get("defaultMode") {
                    if !matches!(
                        mode.as_str().ok_or(Error::Syntax)?,
                        "default" | "acceptEdits" | "plan"
                    ) {
                        i.prohibited = true;
                    }
                }
            }
            "disableBypassPermissionsMode" | "allowManagedPermissionRulesOnly" => {
                add(i, Permissions)
            }
            "sandbox" => add(i, Sandbox),
            "env" => {
                add(i, Environment);
                let env = v.as_object().ok_or(Error::Syntax)?;
                for key in env.keys() {
                    let key = key.to_ascii_uppercase();
                    if key.contains("API_KEY")
                        || key.contains("AUTH_TOKEN")
                        || key.contains("BASE_URL")
                        || key.starts_with("CLAUDE_CODE_USE_")
                        || key.starts_with("ANTHROPIC_")
                        || key.starts_with("AWS_")
                        || key.starts_with("GOOGLE_APPLICATION_CREDENTIALS")
                        || key == "CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST"
                        || key == "CLAUDE_CONFIG_DIR"
                    {
                        add(i, BillingRouting);
                        i.prohibited = true;
                    }
                }
            }
            "apiKeyHelper" | "awsAuthRefresh" | "awsCredentialExport" | "gcpAuthRefresh" => {
                add(i, BillingRouting);
                i.prohibited = true;
            }
            "forceLoginMethod" => {
                add(i, BillingRouting);
                if v.as_str() != Some("claudeai") {
                    i.prohibited = true;
                }
            }
            "extraUsage" | "extraUsageEnabled" => {
                add(i, BillingRouting);
                if v.as_bool() != Some(false) {
                    i.prohibited = true;
                }
            }
            "model" | "availableModels" | "effortLevel" | "modelSettings" | "fallbackModel"
            | "autoCompactWindow" | "modelPicker" | "modelOverrides" | "maxEffortLevel" => {
                add(i, ModelContext)
            }
            "otelHeadersHelper" | "telemetry" | "statusLine" => add(i, Telemetry),
            "$schema" | "language" | "theme" | "editorMode" | "verbose" => {}
            _ => add(i, Unknown),
        }
    }
    i.findings.sort_unstable();
    Ok(())
}
/// Declared setting only, never provider entitlement or the effective
/// selection. Arbitrary strings are not returned (they may contain secrets).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelAlias {
    Default,
    Sonnet,
    Opus,
    Haiku,
    OpusPlan,
    SonnetLong,
    OpusLong,
    Other,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effort {
    Low,
    Medium,
    High,
    ExtraHigh,
    Max,
    Auto,
    Other,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionMode {
    Default,
    AcceptEdits,
    Plan,
    Blocked,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredOptions {
    pub source: Source,
    pub model: Option<ModelAlias>,
    pub effort: Option<Effort>,
    pub max_effort: Option<Effort>,
    pub permissions: Option<PermissionMode>,
    pub declared_model_count: Option<usize>,
    pub has_model_overrides: bool,
    pub has_fallback: bool,
    pub has_model_picker: bool,
}
fn effort(v: &Value) -> Result<Effort, Error> {
    Ok(match v.as_str().ok_or(Error::Syntax)? {
        "low" => Effort::Low,
        "medium" => Effort::Medium,
        "high" => Effort::High,
        "xhigh" => Effort::ExtraHigh,
        "max" => Effort::Max,
        "auto" => Effort::Auto,
        _ => Effort::Other,
    })
}
fn declared(
    source: Source,
    root: &serde_json::Map<String, Value>,
) -> Result<DeclaredOptions, Error> {
    let model = root
        .get("model")
        .map(|v| {
            Ok::<_, Error>(match v.as_str().ok_or(Error::Syntax)? {
                "default" => ModelAlias::Default,
                "sonnet" => ModelAlias::Sonnet,
                "opus" => ModelAlias::Opus,
                "haiku" => ModelAlias::Haiku,
                "opusplan" => ModelAlias::OpusPlan,
                "sonnet[1m]" => ModelAlias::SonnetLong,
                "opus[1m]" => ModelAlias::OpusLong,
                _ => ModelAlias::Other,
            })
        })
        .transpose()?;
    let permissions = root
        .get("permissions")
        .and_then(|p| p.get("defaultMode"))
        .map(|v| {
            Ok(match v.as_str().ok_or(Error::Syntax)? {
                "default" => PermissionMode::Default,
                "acceptEdits" => PermissionMode::AcceptEdits,
                "plan" => PermissionMode::Plan,
                _ => PermissionMode::Blocked,
            })
        })
        .transpose()?;
    let declared_model_count = if let Some(value) = root.get("availableModels") {
        let entries = value.as_array().ok_or(Error::Syntax)?;
        if entries.len() > 128 {
            return Err(Error::Limit);
        }
        if entries.iter().any(|entry| entry.as_str().is_none()) {
            return Err(Error::Syntax);
        }
        Some(entries.len())
    } else {
        None
    };
    Ok(DeclaredOptions {
        source,
        model,
        effort: root.get("effortLevel").map(effort).transpose()?,
        max_effort: root.get("maxEffortLevel").map(effort).transpose()?,
        permissions,
        declared_model_count,
        has_model_overrides: root.contains_key("modelSettings")
            || root.contains_key("modelOverrides"),
        has_fallback: root.contains_key("fallbackModel"),
        has_model_picker: root.contains_key("modelPicker"),
    })
}
#[derive(Clone, PartialEq, Eq)]
pub struct Inventory {
    roots: Roots,
    items: Vec<Item>,
    options: Vec<DeclaredOptions>,
    digest: [u8; 32],
}
impl Inventory {
    pub fn scan(roots: &Roots) -> Result<Self, Error> {
        let roots = Roots::new(&roots.config, &roots.workspace, roots.managed.as_deref())?;
        let slots = [
            (Source::User, Some(roots.config.as_path()), "settings.json"),
            (
                Source::Project,
                Some(roots.workspace.as_path()),
                ".claude/settings.json",
            ),
            (
                Source::Local,
                Some(roots.workspace.as_path()),
                ".claude/settings.local.json",
            ),
            (
                Source::ProjectMcp,
                Some(roots.workspace.as_path()),
                ".mcp.json",
            ),
            (
                Source::Managed,
                roots.managed.as_deref(),
                "managed-settings.json",
            ),
            (
                Source::ManagedMcp,
                roots.managed.as_deref(),
                "managed-mcp.json",
            ),
        ];
        let mut h = Sha256::new();
        field(&mut h, b"rust-ai-claude-config-v1");
        path_field(&mut h, &roots.config)?;
        path_field(&mut h, &roots.workspace)?;
        if let Some(p) = &roots.managed {
            path_field(&mut h, p)?;
        } else {
            field(&mut h, b"external");
        }
        let mut items = Vec::new();
        let mut options = Vec::new();
        for (source, root, rel) in slots {
            let mut item = Item {
                source,
                presence: Presence::External,
                hash: None,
                findings: Vec::new(),
                server_count: 0,
                prohibited: false,
            };
            if let Some(root) = root {
                item.presence = Presence::Missing;
                if let Some(mut raw) = read(root, rel)? {
                    item.presence = Presence::Present;
                    item.hash = Some(Sha256::digest(&raw).into());
                    let parsed = serde_json::from_slice::<Unique>(&raw).map_err(|_| Error::Syntax);
                    raw.fill(0);
                    let Unique(value) = parsed?;
                    let object = value.as_object().ok_or(Error::Syntax)?;
                    classify(&mut item, object)?;
                    if !matches!(source, Source::ProjectMcp | Source::ManagedMcp) {
                        options.push(declared(source, object)?);
                    }
                }
            }
            field(&mut h, &[source as u8, item.presence as u8]);
            if let Some(hash) = item.hash {
                field(&mut h, &hash);
            }
            for f in &item.findings {
                field(&mut h, &[*f as u8]);
            }
            items.push(item);
        }
        Ok(Self {
            roots,
            items,
            options,
            digest: h.finalize().into(),
        })
    }
    pub fn items(&self) -> &[Item] {
        &self.items
    }
    /// Per-source declarations only; missing managed sources remain external.
    pub fn declared_options(&self) -> &[DeclaredOptions] {
        &self.options
    }
    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }
    pub fn recheck(&self) -> Result<(), Error> {
        if Self::scan(&self.roots)? != *self {
            Err(Error::Changed)
        } else {
            Ok(())
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stamp {
    pub evidence: EvidenceId,
    pub fingerprint: [u8; 32],
}
/// Required external effective observations, never inferred from disk absence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coverage {
    pub managed: Stamp,
    pub global_mcp: Stamp,
    pub environment: Stamp,
    pub extensions: Stamp,
    pub trust_permissions: Stamp,
    pub no_extra_charge: Stamp,
}
impl Coverage {
    fn stamps(&self) -> [&Stamp; 6] {
        [
            &self.managed,
            &self.global_mcp,
            &self.environment,
            &self.extensions,
            &self.trust_permissions,
            &self.no_extra_charge,
        ]
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Approval {
    pub source: Source,
    pub hash: [u8; 32],
    pub evidence: EvidenceId,
}
#[derive(Clone)]
pub struct Reviewed {
    inventory: Inventory,
    account: AccountKey,
    scope: Scope,
    release: String,
    coverage: Coverage,
    decision: EvidenceId,
    expires: u64,
    digest: [u8; 32],
}
impl Reviewed {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        inventory: Inventory,
        account: AccountKey,
        scope: Scope,
        release: &str,
        coverage: Coverage,
        approvals: Vec<Approval>,
        decision: EvidenceId,
        expires: u64,
    ) -> Result<Self, Error> {
        if account.owner != scope.owner
            || account.provider.as_str() != "claude"
            || release.is_empty()
            || release.len() > 128
            || expires == 0
        {
            return Err(Error::Review);
        }
        if inventory.items.iter().any(|i| i.prohibited) {
            return Err(Error::Prohibited);
        }
        let mut ids = vec![&decision];
        let mut map = BTreeMap::new();
        for s in coverage.stamps() {
            if s.fingerprint == [0; 32] || ids.contains(&&s.evidence) {
                return Err(Error::Review);
            }
            ids.push(&s.evidence);
        }
        for a in &approvals {
            if ids.contains(&&a.evidence) || map.insert(a.source, a).is_some() {
                return Err(Error::Review);
            }
            ids.push(&a.evidence);
        }
        let mut h = Sha256::new();
        field(&mut h, b"rust-ai-claude-effective-review-v1");
        field(&mut h, &inventory.digest);
        for value in [
            account.owner.as_str(),
            account.provider.as_str(),
            account.account.as_str(),
            scope.workspace.as_str(),
            scope.project.as_ref().map_or("", |p| p.as_str()),
            scope.conversation.as_str(),
            release,
            decision.as_str(),
        ] {
            field(&mut h, value.as_bytes());
        }
        field(&mut h, &expires.to_le_bytes());
        for stamp in coverage.stamps() {
            field(&mut h, stamp.evidence.as_str().as_bytes());
            field(&mut h, &stamp.fingerprint);
        }
        for item in &inventory.items {
            let required = item.presence == Presence::Present && !item.findings.is_empty();
            match map.remove(&item.source) {
                Some(a) if required && Some(a.hash) == item.hash => {
                    field(&mut h, &[a.source as u8]);
                    field(&mut h, &a.hash);
                    field(&mut h, a.evidence.as_str().as_bytes());
                }
                None if !required => {}
                _ => return Err(Error::Review),
            }
        }
        if !map.is_empty() {
            return Err(Error::Review);
        }
        Ok(Self {
            inventory,
            account,
            scope,
            release: release.into(),
            coverage,
            decision,
            expires,
            digest: h.finalize().into(),
        })
    }
    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }
    pub fn verify(
        &self,
        p: &Prepared,
        v: &Verified,
        live: &Coverage,
        now: u64,
    ) -> Result<(), Error> {
        if now >= self.expires || v.check(now).is_err() {
            return Err(Error::Expired);
        }
        if self.account != v.account.key
            || self.scope != v.account.scope
            || p.account() != &self.account
            || p.target() != &v.target
            || self.release != v.target.release()
            || self.inventory.roots.workspace != p.cwd()
            || self.inventory.roots.config != p.config_dir()
            || self.digest != v.target.effective_config_sha256
            || self.decision != v.effective_config_review
            || self.coverage != *live
            || self.coverage.no_extra_charge.evidence != v.subscription_no_extra_charge
        {
            return Err(Error::Review);
        }
        self.inventory.recheck()
    }
}
/// Trusted host supplies current external observations, not credentials.
pub trait Observer {
    fn current(&mut self, p: &Prepared, v: &Verified) -> Result<(Reviewed, Coverage), Error>;
}
