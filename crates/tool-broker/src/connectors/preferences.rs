//! Candidate durable marketplace installation metadata.
//! Never persists tokens, bindings, sessions, grants or selected exposure.
//! Restoring a record is a preview; every install still needs host review.
use super::{Error, Manifest, Transport, part, digest, MAX_ENTRIES};
use crate::Scope;
use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;
use std::collections::BTreeMap;

pub const MIGRATION_CANDIDATE: &str = include_str!("../../sql/marketplace_preferences_v1.sql");
const MAX_BYTES: usize = 262144;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub revision: u64,
    pub manifests: Vec<Manifest>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    connector: String,
    version: String,
    sha256: [u8;32],
    transport: String,
}
fn canonical(manifests: &[Manifest]) -> Result<Vec<Manifest>, Error> {
    if manifests.len() > MAX_ENTRIES { return Err(Error::Limit); }
    let mut sorted = BTreeMap::new();
    for m in manifests {
        if !part(&m.connector) || !part(&m.version) || !digest(&m.manifest_sha256) {
            return Err(Error::Invalid);
        }
        if sorted.insert(m.connector.clone(), m.clone()).is_some() { return Err(Error::Duplicate); }
    }
    Ok(sorted.into_values().collect())
}
fn encode(manifests: &[Manifest]) -> Result<String, Error> {
    let rows: Vec<_> = canonical(manifests)?.into_iter().map(|m| Row {
        connector: m.connector, version: m.version, sha256: m.manifest_sha256,
        transport: match m.transport { Transport::RemoteHttp => "http", Transport::LocalStdio => "stdio" }.into(),
    }).collect();
    let raw = serde_json::to_string(&rows).map_err(|_| Error::Invalid)?;
    if raw.len() > MAX_BYTES { return Err(Error::Limit); }
    Ok(raw)
}
fn decode(raw: &str) -> Result<Vec<Manifest>, Error> {
    if raw.len() > MAX_BYTES { return Err(Error::Limit); }
    let rows: Vec<Row> = serde_json::from_str(raw).map_err(|_| Error::Invalid)?;
    let mut manifests = Vec::new();
    for row in rows {
        manifests.push(Manifest { connector: row.connector, version: row.version,
            manifest_sha256: row.sha256, transport: match row.transport.as_str() {
                "http" => Transport::RemoteHttp, "stdio" => Transport::LocalStdio,
                _ => return Err(Error::Invalid),
            } });
    }
    if encode(&manifests)? != raw { return Err(Error::Invalid); }
    Ok(manifests)
}

/// Caller owns the connection and authenticates owner/workspace. Explicit
/// provisioning only. Separate from live conversation manager revisions.
pub struct Store { owner: String, workspace: String }
impl Store {
    pub fn new(scope: &Scope) -> Self {
        Self { owner: scope.owner.as_str().into(), workspace: scope.workspace.as_str().into() }
    }
    pub async fn provision(&self, db: &mut SqliteConnection) -> Result<(), Error> {
        sqlx::query("INSERT INTO marketplace_preferences_v1(owner,workspace,revision,manifests) VALUES(?,?,0,'[]')")
            .bind(&self.owner).bind(&self.workspace).execute(db).await.map_err(|_| Error::Unavailable)?;
        Ok(())
    }
    pub async fn load(&self, db: &mut SqliteConnection) -> Result<Saved, Error> {
        let row: (i64, String) = sqlx::query_as("SELECT revision,manifests FROM marketplace_preferences_v1 WHERE owner=? AND workspace=?")
            .bind(&self.owner).bind(&self.workspace).fetch_optional(db).await
            .map_err(|_| Error::Unavailable)?.ok_or(Error::Missing)?;
        let revision = u64::try_from(row.0).map_err(|_| Error::Invalid)?;
        let manifests = decode(&row.1)?;
        if revision == 0 && !manifests.is_empty() { return Err(Error::Invalid); }
        Ok(Saved { revision, manifests })
    }
    /// CAS on exact workspace; no silent overwrite, no application to manager.
    pub async fn replace(&self, db: &mut SqliteConnection, expected: u64,
        manifests: &[Manifest]) -> Result<u64, Error> {
        let raw = encode(manifests)?;
        let current = i64::try_from(expected).map_err(|_| Error::Limit)?;
        let next = current.checked_add(1).ok_or(Error::Limit)?;
        let result = sqlx::query("UPDATE marketplace_preferences_v1 SET revision=?,manifests=? WHERE owner=? AND workspace=? AND revision=?")
            .bind(next).bind(raw).bind(&self.owner).bind(&self.workspace).bind(current)
            .execute(db).await.map_err(|_| Error::Unavailable)?;
        if result.rows_affected() != 1 { return Err(Error::Stale); }
        u64::try_from(next).map_err(|_| Error::Limit)
    }
}
impl Saved {
    /// Match exact independently reviewed manifests, never trust saved hashes
    /// as proof of authenticity. No activation or connection takes place.
    pub fn reviewed_preview(&self, independently_reviewed: &[Manifest]) -> Result<Vec<Manifest>, Error> {
        let saved = canonical(&self.manifests)?;
        let reviewed = canonical(independently_reviewed)?;
        if saved.iter().any(|m| !reviewed.contains(m)) { return Err(Error::Denied); }
        Ok(saved)
    }
}
