//! Offline non-secret preferences; UID is obtained from the OS.
use crate::parse_id;
use ai_domain::{Project, Session, Workspace};
use ai_persistence::{Instance, Language, PreferenceScope, Setting, SettingKey, StoreError, Theme};
use std::{ffi::OsString, path::Path};

pub(super) fn scope(kind: &OsString, id: &OsString) -> Result<PreferenceScope, StoreError> {
    match kind.to_str() {
        Some("global") if id == "global" => Ok(PreferenceScope::Global),
        Some("workspace") => Ok(PreferenceScope::Workspace(parse_id::<Workspace>(id)?)),
        Some("project") => Ok(PreferenceScope::Project(parse_id::<Project>(id)?)),
        Some("session") => Ok(PreferenceScope::Session(parse_id::<Session>(id)?)),
        _ => Err(StoreError::InvalidScope),
    }
}
fn key(raw: &OsString) -> Result<SettingKey, StoreError> {
    match raw.to_str() {
        Some("theme") => Ok(SettingKey::Theme),
        Some("language") => Ok(SettingKey::Language),
        _ => Err(StoreError::InvalidScope),
    }
}
fn value(k: SettingKey, raw: &OsString) -> Result<Setting, StoreError> {
    match (k, raw.to_str()) {
        (SettingKey::Theme, Some("system")) => Ok(Setting::Theme(Theme::System)),
        (SettingKey::Theme, Some("light")) => Ok(Setting::Theme(Theme::Light)),
        (SettingKey::Theme, Some("dark")) => Ok(Setting::Theme(Theme::Dark)),
        (SettingKey::Language, Some("en")) => Ok(Setting::Language(Language::English)),
        (SettingKey::Language, Some("es")) => Ok(Setting::Language(Language::Spanish)),
        _ => Err(StoreError::InvalidScope),
    }
}
pub(super) async fn run(args: &[OsString]) -> Result<bool, Box<dyn std::error::Error>> {
    let [cmd, dir, kind, id, raw_key, rest @ ..] = args else {
        return Ok(false);
    };
    let Some(command) = cmd.to_str() else {
        return Ok(false);
    };
    if !matches!(
        (command, rest),
        ("lab-set-preference", [_]) | ("lab-clear-preference" | "lab-resolve-preference", [])
    ) {
        return Ok(false);
    }
    let scope = scope(kind, id)?;
    let key = key(raw_key)?;
    let dir = ai_ipc::linux::checked_directory(Path::new(dir))?;
    let uid = ai_ipc::linux::local_uid()?;
    let mut db = Instance::open(&dir).await?;
    let result = async {
        match (command, rest) {
            ("lab-set-preference", [raw]) => {
                db.set_owner_preference(uid, &scope, value(key, raw)?)
                    .await?
            }
            ("lab-clear-preference", []) => db.clear_owner_preference(uid, &scope, key).await?,
            ("lab-resolve-preference", []) => {
                match db.resolve_owner_preference(uid, &scope, key).await? {
                    Some(row) => {
                        let (kind, id) = match &row.source {
                            PreferenceScope::Global => ("global", "global"),
                            PreferenceScope::Workspace(id) => ("workspace", id.as_str()),
                            PreferenceScope::Project(id) => ("project", id.as_str()),
                            PreferenceScope::Session(id) => ("session", id.as_str()),
                        };
                        let v = match row.value {
                            Setting::Theme(Theme::System) => "system",
                            Setting::Theme(Theme::Light) => "light",
                            Setting::Theme(Theme::Dark) => "dark",
                            Setting::Language(Language::English) => "en",
                            Setting::Language(Language::Spanish) => "es",
                        };
                        println!("value={v} source_kind={kind} source_id={id}");
                    }
                    None => println!("value=unset"),
                }
            }
            _ => return Err(StoreError::InvalidScope),
        }
        Ok::<(), StoreError>(())
    }
    .await;
    db.close().await;
    result?;
    Ok(true)
}
