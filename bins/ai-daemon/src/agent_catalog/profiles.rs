//! Shared profile operations. No run control or history mutation.
use super::{AgentCatalog, AgentProfile, Error, PROFILE_LIMIT, bounded_read, ceiling};
use ai_agent_core::delegation::orchestration::{
    Coordinator,
    catalog::{ModelPin, NodePreference, RunConfig},
};
use ai_model_store::{Manifest, Store};
use ai_tool_broker::Scope;
use serde::Serialize;
use std::{
    ffi::{OsStr, OsString},
    io::Read,
    path::Path,
};

pub enum ProfileChange {
    Initialize,
    List,
    Create(u64, AgentProfile),
    Update(u64, AgentProfile),
    Remove(u64, String),
}

#[derive(Serialize)]
pub struct ProfileResult {
    pub revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profiles: Option<Vec<AgentProfile>>,
}

impl ProfileChange {
    /// Read bounded human input before either the instance or catalog lease.
    pub fn parse(cmd: &OsStr, args: &[OsString], input: impl Read) -> Result<Self, Error> {
        match args {
            [] if cmd == "init" => Ok(Self::Initialize),
            [] if cmd == "list" => Ok(Self::List),
            [expected] if cmd == "create" || cmd == "update" => {
                let rev = super::revision(expected)?;
                let body = bounded_read(input, PROFILE_LIMIT)?;
                let profile = serde_json::from_slice(&body).map_err(|_| Error::Invalid)?;
                if cmd == "create" {
                    Ok(Self::Create(rev, profile))
                } else {
                    Ok(Self::Update(rev, profile))
                }
            }
            [expected, id, flag] if cmd == "remove" && flag == "--confirm" => {
                let id = id.to_str().ok_or(Error::Invalid)?;
                if !ai_ipc::delegation::valid_task_id(id) {
                    return Err(Error::Invalid);
                }
                Ok(Self::Remove(super::revision(expected)?, id.to_owned()))
            }
            _ => Err(Error::Invalid),
        }
    }

    /// The caller holds its instance lease and has resolved the live scope.
    /// This additionally takes the private catalog lease to serialize edits
    /// with the supervisor. There is no implicit initialization or launch.
    pub fn apply(self, dir: &Path, scope: &Scope) -> Result<ProfileResult, Error> {
        let uid = super::kernel_uid();
        let _lease = super::lock(dir, uid)?;
        if matches!(self, Self::Initialize) {
            if super::exists_private(&dir.join(super::HISTORY), uid)?
                || super::exists_private(&dir.join(super::INTENTS), uid)?
                || super::exists_private(&dir.join(super::remote_history::FILE), uid)?
            {
                return Err(Error::HistoryConflict);
            }
            let catalog = AgentCatalog::new(scope.clone(), ceiling())?;
            super::save(dir, uid, &catalog, scope, true)?;
            return Ok(ProfileResult {
                revision: 0,
                profiles: None,
            });
        }
        let mut catalog = super::load(dir, uid, scope)?;
        let revision = match self {
            Self::List => {
                let (revision, profiles) = catalog.list(scope)?;
                return Ok(ProfileResult {
                    revision,
                    profiles: Some(profiles),
                });
            }
            Self::Create(revision, profile) => {
                if profile.local_model.starts_with(ModelPin::PREFIX)
                    || matches!(profile.node, NodePreference::LocalCpu { .. })
                {
                    return Err(Error::Invalid);
                }
                catalog.create(scope, revision, profile)?
            }
            Self::Update(revision, profile) => {
                let current = catalog.profile_at(scope, revision, &profile.id)?;
                if (profile.local_model != current.local_model
                    && profile.local_model.starts_with(ModelPin::PREFIX))
                    || (profile.node != current.node
                        && matches!(profile.node, NodePreference::LocalCpu { .. }))
                {
                    return Err(Error::Invalid);
                }
                catalog.update(scope, revision, profile)?
            }
            Self::Remove(revision, id) => catalog.remove(scope, revision, &id)?,
            Self::Initialize => return Err(Error::Invalid),
        };
        super::save(dir, uid, &catalog, scope, false)?;
        Ok(ProfileResult {
            revision,
            profiles: None,
        })
    }
}

/// Local command only: verify a previously imported GGUF, without loading it.
pub struct ModelSelection {
    revision: u64,
    agent: String,
    store: std::path::PathBuf,
    manifest: Option<String>,
}

#[derive(Serialize)]
pub struct ModelSelectionResult {
    pub revision: u64,
    pub agent: String,
    pub manifest_sha256: String,
    pub blob_sha256: String,
    pub bytes: u64,
    pub runtime_validated: bool,
}

impl ModelSelection {
    pub fn parse(cmd: &OsStr, args: &[OsString]) -> Result<Self, Error> {
        let (revision, agent, store, manifest) = match args {
            [revision, agent, store, manifest] if cmd == "select-model" => {
                let manifest = manifest.to_str().ok_or(Error::Invalid)?;
                // Check syntax before opening either directory.
                if manifest.len() != 64
                    || !manifest
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                {
                    return Err(Error::Invalid);
                }
                (revision, agent, store, Some(manifest.to_owned()))
            }
            [revision, agent, store] if cmd == "model" => (revision, agent, store, None),
            _ => return Err(Error::Invalid),
        };
        let agent = agent.to_str().ok_or(Error::Invalid)?;
        if !ai_ipc::delegation::valid_task_id(agent) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            revision: super::revision(revision)?,
            agent: agent.to_owned(),
            store: store.into(),
            manifest,
        })
    }

    /// The caller holds the instance lease and has authenticated the owner
    /// and resolved an active conversation. Catalog and store leases are
    /// local/nonblocking, with no change made before the verified selection.
    pub fn apply(
        self,
        catalog_dir: &Path,
        scope: &Scope,
    ) -> Result<ModelSelectionResult, Box<dyn std::error::Error>> {
        let uid = super::kernel_uid();
        let _lease = super::lock(catalog_dir, uid)?;
        let mut catalog = super::load(catalog_dir, uid, scope)?;
        let mut profile = catalog
            .profile_at(scope, self.revision, &self.agent)
            .map_err(Error::from)?
            .clone();
        let existing = ModelPin::parse(&profile.local_model);
        let id = self
            .manifest
            .as_deref()
            .or_else(|| existing.as_ref().map(|p| p.manifest_sha256))
            .ok_or(Error::Invalid)?;
        let store = existing_model_store(&self.store)?;
        let Manifest {
            blob_sha256, bytes, ..
        } = store.verify_bounded(id, crate::inference_worker::MAX_MODEL)?;
        let value = format!("{}{id}:{blob_sha256}", ModelPin::PREFIX);
        let manifest_sha256 = id.to_owned();
        let revision = if self.manifest.is_some() && profile.local_model != value {
            profile.local_model = value;
            let next = catalog
                .update(scope, self.revision, profile)
                .map_err(Error::from)?;
            super::save(catalog_dir, uid, &catalog, scope, false)?;
            next
        } else {
            if profile.local_model != value {
                return Err(Error::Invalid.into());
            }
            self.revision
        };
        Ok(ModelSelectionResult {
            revision,
            agent: self.agent,
            manifest_sha256,
            blob_sha256,
            bytes,
            runtime_validated: false,
        })
    }
}

/// Read one exact revision from the already authenticated chat.
pub fn saved_profile(
    dir: &Path,
    scope: &Scope,
    revision: u64,
    agent: &str,
) -> Result<AgentProfile, Error> {
    let uid = super::kernel_uid();
    let _lease = super::lock(dir, uid)?;
    let catalog = super::load(dir, uid, scope)?;
    Ok(catalog.profile_at(scope, revision, agent)?.clone())
}

/// Open only a store in a path trusted by the local owner. No creation.
pub fn existing_model_store(dir: &Path) -> Result<Store, Box<dyn std::error::Error>> {
    super::private_directory(dir, super::kernel_uid())?;
    Ok(Store::open_existing(dir)?)
}

/// Make a host-side coordinator from the saved profile revision, not from
/// request-supplied profile definitions. The host must authenticate scope
/// and obtain its normal task grants and reservations separately.
pub fn open_saved_run(
    dir: &Path,
    scope: &Scope,
    revision: u64,
    config: RunConfig,
) -> Result<Coordinator, Error> {
    let uid = super::kernel_uid();
    let _lease = super::lock(dir, uid)?;
    let catalog = super::load(dir, uid, scope)?;
    Ok(catalog.open_run(scope, revision, config)?)
}
