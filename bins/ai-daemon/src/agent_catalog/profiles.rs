//! Shared profile operations. No run control or history mutation.
use super::{AgentCatalog, AgentProfile, Error, PROFILE_LIMIT, bounded_read, ceiling};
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
            Self::Create(revision, profile) => catalog.create(scope, revision, profile)?,
            Self::Update(revision, profile) => catalog.update(scope, revision, profile)?,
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
