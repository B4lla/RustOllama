//! Optional local Agent Skills parser and package review. Host supplies bytes
//! obtained under independent filesystem permission. No filesystem access,
//! install, execution, provider activation, or grants.
use super::{
    Error, MAX_DESCRIPTION, MAX_SKILLS, MAX_SOURCE, SkillCatalog, SkillMetadata, SkillMode,
    valid_name,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use yaml_rust2::{
    Yaml,
    parser::{Event, Parser},
    scanner::TScalarStyle,
};

const MAX_HEADER: usize = 16 * 1024;
const MAX_NODES: usize = 512;
const MAX_DEPTH: usize = 12;
const MAX_RESOURCES: usize = 128;
const MAX_RESOURCE_BYTES: usize = 2 * 1024 * 1024;
const MAX_PACKAGE_BYTES: usize = 8 * 1024 * 1024;
const MAX_CATALOG_BYTES: usize = 32 * 1024 * 1024;
type Result<T> = std::result::Result<T, Error>;

fn hash(raw: &[u8]) -> [u8; 32] {
    Sha256::digest(raw).into()
}
fn hex(raw: &[u8]) -> String {
    format!("{:x}", Sha256::digest(raw))
}
fn origin_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

#[derive(Debug)]
enum Node {
    Scalar { text: String, style: TScalarStyle },
    Map(BTreeMap<String, Node>),
    Sequence,
}
fn scalar_string(n: Node) -> Result<String> {
    match n {
        Node::Scalar { text, style }
            if style != TScalarStyle::Plain || matches!(Yaml::from_str(&text), Yaml::String(_)) =>
        {
            Ok(text)
        }
        _ => Err(Error::Invalid),
    }
}
fn next(parser: &mut Parser<std::str::Chars<'_>>, budget: &mut usize) -> Result<Event> {
    *budget = budget.checked_sub(1).ok_or(Error::Limit)?;
    parser
        .next_token()
        .map(|(event, _)| event)
        .map_err(|_| Error::Invalid)
}
fn peek(parser: &mut Parser<std::str::Chars<'_>>) -> Result<Event> {
    parser
        .peek()
        .map(|(e, _)| e.clone())
        .map_err(|_| Error::Invalid)
}
fn node(
    parser: &mut Parser<std::str::Chars<'_>>,
    budget: &mut usize,
    depth: usize,
) -> Result<Node> {
    if depth > MAX_DEPTH {
        return Err(Error::Limit);
    }
    match next(parser, budget)? {
        Event::Scalar(text, style, 0, None) => Ok(Node::Scalar { text, style }),
        Event::MappingStart(0, None) => {
            let mut out = BTreeMap::new();
            while peek(parser)? != Event::MappingEnd {
                let key = scalar_string(node(parser, budget, depth + 1)?)?;
                if key.is_empty()
                    || key.len() > 256
                    || key == "<<"
                    || key.chars().any(char::is_control)
                {
                    return Err(Error::Invalid);
                }
                let value = node(parser, budget, depth + 1)?;
                if out.insert(key, value).is_some() {
                    return Err(Error::Collision);
                }
            }
            next(parser, budget)?;
            Ok(Node::Map(out))
        }
        Event::SequenceStart(0, None) => {
            while peek(parser)? != Event::SequenceEnd {
                node(parser, budget, depth + 1)?;
            }
            next(parser, budget)?;
            // Unknown extension sequences are syntax-checked, not interpreted.
            Ok(Node::Sequence)
        }
        // Reject anchors, aliases and explicit tags, even in extensions.
        _ => Err(Error::Invalid),
    }
}
fn parse_map(header: &str) -> Result<BTreeMap<String, Node>> {
    let mut p = Parser::new_from_str(header);
    let mut budget = MAX_NODES;
    if next(&mut p, &mut budget)? != Event::StreamStart
        || next(&mut p, &mut budget)? != Event::DocumentStart
    {
        return Err(Error::Invalid);
    }
    let Node::Map(map) = node(&mut p, &mut budget, 0)? else {
        return Err(Error::Invalid);
    };
    if next(&mut p, &mut budget)? != Event::DocumentEnd
        || next(&mut p, &mut budget)? != Event::StreamEnd
    {
        return Err(Error::Invalid);
    }
    Ok(map)
}
fn split(source: &str) -> Result<(&str, &str)> {
    if source.len() > MAX_SOURCE {
        return Err(Error::Limit);
    }
    if source.contains('\0') {
        return Err(Error::Invalid);
    }
    let rest = source
        .strip_prefix("---\r\n")
        .or_else(|| source.strip_prefix("---\n"))
        .ok_or(Error::Invalid)?;
    let mut pos = 0;
    for line in rest.split_inclusive('\n') {
        if line.trim_end_matches(['\r', '\n']) == "---" {
            if pos > MAX_HEADER {
                return Err(Error::Limit);
            }
            return Ok((&rest[..pos], &rest[pos + line.len()..]));
        }
        pos += line.len();
        if pos > MAX_HEADER {
            return Err(Error::Limit);
        }
    }
    Err(Error::Invalid)
}
fn text(n: Node, limit: usize, allow_lines: bool) -> Result<String> {
    let s = scalar_string(n)?;
    if s.trim().is_empty()
        || s.len() > limit
        || s.chars()
            .any(|c| c.is_control() && !(allow_lines && matches!(c, '\r' | '\n' | '\t')))
    {
        return Err(Error::Invalid);
    }
    Ok(s)
}
fn optional(map: &mut BTreeMap<String, Node>, key: &str, max: usize) -> Result<Option<String>> {
    map.remove(key).map(|v| text(v, max, false)).transpose()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SkillHeader {
    pub name: String,
    pub description: String,
    pub license: Option<String>,
    pub compatibility: Option<String>,
    pub metadata: BTreeMap<String, String>,
    /// Display only. Never converted into broker permissions.
    pub declared_tools: Option<String>,
    pub extension_keys: Vec<String>,
}
pub struct ParsedSkill<'a> {
    pub header: SkillHeader,
    pub body: &'a str,
    pub original: &'a str,
    pub source_sha256: [u8; 32],
}
/// Validates the portable frontmatter subset supported by this host.
/// Unknown extension values are retained byte-exact in original, not used.
/// ASCII names and byte limits are intentionally stricter than some clients.
pub fn parse_skill<'a>(directory_name: &str, source: &'a str) -> Result<ParsedSkill<'a>> {
    let (header, body) = split(source)?;
    let mut map = parse_map(header)?;
    let name = text(map.remove("name").ok_or(Error::Invalid)?, 64, false)?;
    if !valid_name(&name) || name != directory_name {
        return Err(Error::Invalid);
    }
    let raw_description = text(
        map.remove("description").ok_or(Error::Invalid)?,
        MAX_DESCRIPTION,
        true,
    )?;
    // Only the discovery view normalizes whitespace; source and hash do not.
    let description = raw_description
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if description.is_empty() || description.len() > MAX_DESCRIPTION {
        return Err(Error::Invalid);
    }
    let license = optional(&mut map, "license", 1024)?;
    let compatibility = optional(&mut map, "compatibility", 500)?;
    let declared_tools = optional(&mut map, "allowed-tools", 2048)?;
    let mut metadata = BTreeMap::new();
    if let Some(value) = map.remove("metadata") {
        let Node::Map(values) = value else {
            return Err(Error::Invalid);
        };
        if values.len() > 64 {
            return Err(Error::Limit);
        }
        for (k, v) in values {
            let value = scalar_string(v)?;
            if value.len() > 1024 || value.chars().any(char::is_control) {
                return Err(Error::Invalid);
            }
            metadata.insert(k, value);
        }
    }
    let extension_keys = map.into_keys().collect();
    Ok(ParsedSkill {
        header: SkillHeader {
            name,
            description,
            license,
            compatibility,
            metadata,
            declared_tools,
            extension_keys,
        },
        body,
        original: source,
        source_sha256: hash(source.as_bytes()),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceKind {
    Reference,
    Script,
    Asset,
    Other,
}
/// Deliberately conservative portable relative resource paths. No hidden,
/// reserved, credential or build paths; no absolute/URL/traversal semantics.
/// Host is still responsible for handle-level filesystem containment.
pub(super) fn resource_path(path: &str) -> Result<ResourceKind> {
    if path.is_empty() || path.len() > 512 || path == "SKILL.md" {
        return Err(Error::Invalid);
    }
    let parts: Vec<_> = path.split('/').collect();
    if parts.len() > 16 {
        return Err(Error::Limit);
    }
    for p in &parts {
        let lower = p.to_ascii_lowercase();
        let stem = lower.split('.').next().ok_or(Error::Invalid)?;
        if p.is_empty()
            || p.starts_with('.')
            || p.ends_with('.')
            || p.len() > 128
            || !p
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
            || matches!(stem, "con" | "prn" | "aux" | "nul")
            || (stem.starts_with("com") || stem.starts_with("lpt"))
                && stem.len() == 4
                && stem.as_bytes()[3].is_ascii_digit()
            || matches!(
                lower.as_str(),
                "skill.md"
                    | "secrets"
                    | "credentials"
                    | "node_modules"
                    | "target"
                    | "build"
                    | "dist"
            )
            || [".pem", ".key", ".pfx", ".p12", ".kdbx"]
                .iter()
                .any(|suffix| lower.ends_with(suffix))
        {
            return Err(Error::Invalid);
        }
    }
    // Reject noncanonical reserved directory names, including on Windows.
    if let Some(first) = parts.first() {
        let lower = first.to_ascii_lowercase();
        if matches!(lower.as_str(), "scripts" | "references" | "assets") && *first != lower.as_str()
        {
            return Err(Error::Invalid);
        }
    }
    Ok(match (parts.first().copied(), parts.len()) {
        (Some("references"), 2..) => ResourceKind::Reference,
        (Some("scripts"), 2..) => ResourceKind::Script,
        (Some("assets"), 2..) => ResourceKind::Asset,
        _ => ResourceKind::Other,
    })
}

pub struct Resource<'a> {
    pub path: &'a str,
    pub bytes: &'a [u8],
}
pub struct Package<'a> {
    pub directory_name: &'a str,
    pub origin: &'a str,
    pub source: &'a str,
    pub resources: &'a [Resource<'a>],
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResourceEntry {
    pub path: String,
    pub kind: ResourceKind,
    pub bytes: usize,
    pub sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PackageReview {
    pub origin: String,
    pub header: SkillHeader,
    pub source_sha256: String,
    pub resources: Vec<ResourceEntry>,
    pub total_bytes: usize,
    pub review_sha256: String,
}
/// Canonical metadata-only review. Order-independent, includes hashes of all
/// explicitly supplied resources (scripts too, without executing them).
pub fn review_package(package: &Package<'_>) -> Result<PackageReview> {
    if !origin_ok(package.origin) {
        return Err(Error::Invalid);
    }
    if package.resources.len() > MAX_RESOURCES {
        return Err(Error::Limit);
    }
    let parsed = parse_skill(package.directory_name, package.source)?;
    let mut total_bytes = package.source.len();
    let mut paths = BTreeSet::new();
    let mut dirs = BTreeMap::<String, String>::new();
    let mut resources = Vec::new();
    for r in package.resources {
        let kind = resource_path(r.path)?;
        if !paths.insert(r.path.to_ascii_lowercase()) {
            return Err(Error::Collision);
        }
        // Include directory spellings to reject aliases such as A/x and a/y.
        for (i, _) in r.path.match_indices('/') {
            let dir = &r.path[..i];
            if let Some(prior) = dirs.insert(dir.to_ascii_lowercase(), dir.to_owned()) {
                if prior != dir {
                    return Err(Error::Collision);
                }
            }
        }
        if r.bytes.len() > MAX_RESOURCE_BYTES {
            return Err(Error::Limit);
        }
        total_bytes = total_bytes.checked_add(r.bytes.len()).ok_or(Error::Limit)?;
        if total_bytes > MAX_PACKAGE_BYTES {
            return Err(Error::Limit);
        }
        resources.push(ResourceEntry {
            path: r.path.to_owned(),
            kind,
            bytes: r.bytes.len(),
            sha256: hex(r.bytes),
        });
    }
    if dirs.keys().any(|p| paths.contains(p)) {
        return Err(Error::Collision);
    }
    resources.sort_by(|a, b| a.path.cmp(&b.path));
    let source_sha256 = hex(package.source.as_bytes());
    let review_sha256 = hex(&serde_json::to_vec(&(
        "rust-ai-skill-package-v1",
        package.origin,
        &parsed.header,
        &source_sha256,
        &resources,
        total_bytes,
    ))
    .map_err(|_| Error::Integrity)?);
    Ok(PackageReview {
        origin: package.origin.into(),
        header: parsed.header,
        source_sha256,
        resources,
        total_bytes,
        review_sha256,
    })
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceChangeKind {
    Added,
    Removed,
    Modified,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResourceChange {
    pub path: String,
    pub kind: ResourceChangeKind,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UpdateReview {
    pub previous_sha256: String,
    pub candidate_sha256: String,
    pub source_changed: bool,
    pub metadata_changed: bool,
    pub resources: Vec<ResourceChange>,
}
/// Compare actual old/new packages, not caller-manufactured hashes.
/// No automatic overwrite, update, conflict merge or filesystem publication.
pub fn review_update(old: &Package<'_>, new: &Package<'_>) -> Result<UpdateReview> {
    let a = review_package(old)?;
    let b = review_package(new)?;
    if a.origin != b.origin || a.header.name != b.header.name {
        return Err(Error::Invalid);
    }
    let before: BTreeMap<_, _> = a.resources.iter().map(|e| (e.path.as_str(), e)).collect();
    let after: BTreeMap<_, _> = b.resources.iter().map(|e| (e.path.as_str(), e)).collect();
    let paths: BTreeSet<_> = before.keys().chain(after.keys()).copied().collect();
    let mut resources = Vec::new();
    for path in paths {
        let kind = match (before.get(path), after.get(path)) {
            (Some(x), Some(y)) if x == y => continue,
            (Some(_), Some(_)) => ResourceChangeKind::Modified,
            (Some(_), None) => ResourceChangeKind::Removed,
            (None, Some(_)) => ResourceChangeKind::Added,
            (None, None) => return Err(Error::Integrity),
        };
        resources.push(ResourceChange {
            path: path.into(),
            kind,
        });
    }
    Ok(UpdateReview {
        previous_sha256: a.review_sha256,
        candidate_sha256: b.review_sha256,
        source_changed: a.source_sha256 != b.source_sha256,
        metadata_changed: a.header != b.header,
        resources,
    })
}
/// Revalidate complete package and exact reviewed digest before returning
/// bytes for a single explicit resource. Host must separately authorize
/// reading/export; script content is inspection only, never executable here.
pub fn inspect_resource<'a>(
    package: &Package<'a>,
    expected_review: &str,
    path: &str,
) -> Result<&'a [u8]> {
    resource_path(path)?;
    if review_package(package)?.review_sha256 != expected_review {
        return Err(Error::Stale);
    }
    package
        .resources
        .iter()
        .find(|r| r.path == path)
        .map(|r| r.bytes)
        .ok_or(Error::Unavailable)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PackageChoice {
    pub name: String,
    pub origin: String,
    pub review_sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CatalogGroup {
    pub name: String,
    pub candidates: Vec<PackageReview>,
}
pub fn review_catalog(packages: &[Package<'_>]) -> Result<Vec<CatalogGroup>> {
    if packages.len() > MAX_SKILLS {
        return Err(Error::Limit);
    }
    let mut groups = BTreeMap::<String, Vec<PackageReview>>::new();
    let mut total = 0_usize;
    for package in packages {
        let review = review_package(package)?;
        total = total.checked_add(review.total_bytes).ok_or(Error::Limit)?;
        if total > MAX_CATALOG_BYTES {
            return Err(Error::Limit);
        }
        let group = groups.entry(review.header.name.clone()).or_default();
        if group.iter().any(|r| r.origin == review.origin) {
            return Err(Error::Collision);
        }
        group.push(review);
    }
    Ok(groups
        .into_iter()
        .map(|(name, mut candidates)| {
            candidates.sort_by(|a, b| a.origin.cmp(&b.origin));
            CatalogGroup { name, candidates }
        })
        .collect())
}
impl SkillCatalog {
    /// Explicit one reviewed choice per installed name; collisions never
    /// auto-override. Reuses existing scope, revision and Off defaults.
    /// On any failure invalidate prior catalog (no stale fallback).
    pub fn replace_packages(
        &mut self,
        packages: &[Package<'_>],
        choices: &[PackageChoice],
    ) -> Result<()> {
        let checked = (|| {
            let groups = review_catalog(packages)?;
            if groups.len() != choices.len() {
                return Err(Error::Collision);
            }
            let mut selected = BTreeMap::new();
            for choice in choices {
                if selected.insert(choice.name.as_str(), choice).is_some() {
                    return Err(Error::Collision);
                }
            }
            let mut metadata = Vec::new();
            for group in groups {
                let choice = selected
                    .get(group.name.as_str())
                    .ok_or(Error::Unavailable)?;
                let candidate = group
                    .candidates
                    .iter()
                    .find(|c| c.origin == choice.origin && c.review_sha256 == choice.review_sha256)
                    .ok_or(Error::Stale)?;
                let package = packages
                    .iter()
                    .find(|p| p.directory_name == group.name && p.origin == candidate.origin)
                    .ok_or(Error::Integrity)?;
                metadata.push(SkillMetadata {
                    name: group.name,
                    description: candidate.header.description.clone(),
                    origin: candidate.origin.clone(),
                    source_sha256: hash(package.source.as_bytes()),
                });
            }
            Ok(metadata)
        })();
        match checked {
            Ok(metadata) => self.replace(metadata),
            Err(error) => {
                self.replace(Vec::new())?;
                Err(error)
            }
        }
    }
    /// Catalog remains Off until an explicit, existing host selection.
    pub fn selected_mode(&self, name: &str) -> Option<SkillMode> {
        self.entries.get(name).map(|(_, mode)| *mode)
    }
}
