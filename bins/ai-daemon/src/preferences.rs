//! Offline non-secret preferences; UID is obtained from the OS.
use crate::parse_id;
use ai_domain::{Project, Session, Workspace};
use ai_persistence::{
    Instance, Language, PreferenceChange, PreferenceScope, ResolvedPreference, Setting, SettingKey,
    StoreError, Theme,
};
use std::{ffi::OsString, path::Path};

fn scope(kind: &OsString, id: &OsString) -> Result<PreferenceScope, StoreError> {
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
fn change(key: SettingKey, raw: &OsString) -> Result<Option<PreferenceChange>, StoreError> {
    match raw.to_str() {
        Some("keep") => Ok(None),
        Some("inherit") => Ok(Some(PreferenceChange::Inherit(key))),
        _ => value(key, raw).map(|setting| Some(PreferenceChange::Set(setting))),
    }
}

fn describe(row: Option<ResolvedPreference>) -> String {
    let Some(row) = row else {
        return "value=unset".to_owned();
    };
    let (kind, id) = match &row.source {
        PreferenceScope::Global => ("global", "global"),
        PreferenceScope::Workspace(id) => ("workspace", id.as_str()),
        PreferenceScope::Project(id) => ("project", id.as_str()),
        PreferenceScope::Session(id) => ("session", id.as_str()),
    };
    let value = match row.value {
        Setting::Theme(Theme::System) => "system",
        Setting::Theme(Theme::Light) => "light",
        Setting::Theme(Theme::Dark) => "dark",
        Setting::Language(Language::English) => "en",
        Setting::Language(Language::Spanish) => "es",
    };
    format!("value={value} source_kind={kind} source_id={id}")
}

pub(super) async fn run(args: &[OsString]) -> Result<bool, Box<dyn std::error::Error>> {
    let [cmd, dir, kind, id, rest @ ..] = args else {
        return Ok(false);
    };
    let Some(command) = cmd.to_str() else {
        return Ok(false);
    };
    if !matches!(
        (command, rest),
        ("lab-set-preference" | "lab-apply-preferences", [_, _])
            | ("lab-clear-preference" | "lab-resolve-preference", [_])
            | ("lab-preferences", [])
    ) {
        return Ok(false);
    }
    let scope = scope(kind, id)?;
    let dir = ai_ipc::linux::checked_directory(Path::new(dir))?;
    let uid = ai_ipc::linux::local_uid()?;
    let mut db = Instance::open(&dir).await?;
    let result = async {
        let snapshot = match (command, rest) {
            ("lab-set-preference", [k, raw]) => {
                db.set_owner_preference(uid, &scope, value(key(k)?, raw)?)
                    .await?;
                None
            }
            ("lab-clear-preference", [k]) => {
                db.clear_owner_preference(uid, &scope, key(k)?).await?;
                None
            }
            ("lab-resolve-preference", [k]) => {
                println!(
                    "{}",
                    describe(db.resolve_owner_preference(uid, &scope, key(k)?).await?)
                );
                None
            }
            ("lab-preferences", []) => Some(db.owner_preference_snapshot(uid, &scope).await?),
            ("lab-apply-preferences", [theme, language]) => {
                let changes = [
                    change(SettingKey::Theme, theme)?,
                    change(SettingKey::Language, language)?,
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>();
                Some(db.apply_owner_preferences(uid, &scope, &changes).await?)
            }
            _ => return Err(StoreError::InvalidScope),
        };
        if let Some(snapshot) = snapshot {
            println!("theme {}", describe(snapshot.theme));
            println!("language {}", describe(snapshot.language));
        }
        Ok::<(), StoreError>(())
    }
    .await;
    db.close().await;
    result?;
    Ok(true)
}
