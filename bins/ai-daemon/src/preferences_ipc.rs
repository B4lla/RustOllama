//! Explicit local-owner appearance service. One exact scope and canonical Instance lease.
use crate::stop_signals::StopSignals;
use ai_ipc::{control::ControlError, linux, preferences as wire};
use ai_persistence::{Instance, Language, PreferenceScope, Setting, SettingKey, StoreError, Theme};
use std::{ffi::OsString, path::Path};
fn scope_parts(s: &PreferenceScope) -> wire::Scope {
    let (kind, id) = match s {
        PreferenceScope::Global => ("global", "global"),
        PreferenceScope::Workspace(id) => ("workspace", id.as_str()),
        PreferenceScope::Project(id) => ("project", id.as_str()),
        PreferenceScope::Session(id) => ("session", id.as_str()),
    };
    wire::Scope {
        kind: kind.into(),
        id: id.into(),
    }
}
fn key(s: &str) -> Result<SettingKey, StoreError> {
    match s {
        "theme" => Ok(SettingKey::Theme),
        "language" => Ok(SettingKey::Language),
        _ => Err(StoreError::InvalidScope),
    }
}
fn setting(k: SettingKey, v: &str) -> Result<Setting, StoreError> {
    match (k, v) {
        (SettingKey::Theme, "system") => Ok(Setting::Theme(Theme::System)),
        (SettingKey::Theme, "light") => Ok(Setting::Theme(Theme::Light)),
        (SettingKey::Theme, "dark") => Ok(Setting::Theme(Theme::Dark)),
        (SettingKey::Language, "en") => Ok(Setting::Language(Language::English)),
        (SettingKey::Language, "es") => Ok(Setting::Language(Language::Spanish)),
        _ => Err(StoreError::InvalidScope),
    }
}
fn value(s: Setting) -> &'static str {
    match s {
        Setting::Theme(Theme::System) => "system",
        Setting::Theme(Theme::Light) => "light",
        Setting::Theme(Theme::Dark) => "dark",
        Setting::Language(Language::English) => "en",
        Setting::Language(Language::Spanish) => "es",
    }
}
async fn snapshot(
    db: &Instance,
    uid: u32,
    scope: &PreferenceScope,
    k: SettingKey,
) -> Result<wire::Snapshot, StoreError> {
    Ok(wire::Snapshot {
        resolved: db
            .resolve_owner_preference(uid, scope, k)
            .await?
            .map(|r| wire::Resolved {
                value: value(r.value).into(),
                source: Some(scope_parts(&r.source)),
            }),
    })
}
pub(super) async fn dispatch(
    db: &mut Instance,
    uid: u32,
    grant: &PreferenceScope,
    r: wire::Request,
) -> wire::Reply {
    let mut reply = wire::Reply {
        version: wire::VERSION,
        operation: r.operation,
        scope: r.scope.clone(),
        key: r.key.clone(),
        code: wire::Code::Unavailable as i32,
        snapshot: None,
    };
    let result = async {
        let op = wire::validate_request(&r).map_err(|_| StoreError::InvalidScope)?;
        if r.scope.as_ref() != Some(&scope_parts(grant)) {
            return Err(StoreError::InvalidScope);
        }
        let k = key(&r.key)?;
        let current = snapshot(db, uid, grant, k).await?;
        if op == wire::Operation::Read {
            return Ok(current);
        }
        // Exclusive canonical lease and serialized requests. The effective value AND
        // source must match the reviewed observation before touching an override.
        if r.expected.as_ref() != Some(&current) {
            return Err(StoreError::InvalidScope);
        }
        match op {
            wire::Operation::Set => {
                db.set_owner_preference(
                    uid,
                    grant,
                    setting(k, r.value.as_deref().ok_or(StoreError::InvalidScope)?)?,
                )
                .await?
            }
            wire::Operation::Clear => db.clear_owner_preference(uid, grant, k).await?,
            _ => return Err(StoreError::InvalidScope),
        }
        snapshot(db, uid, grant, k).await
    }
    .await;
    if let Ok(s) = result {
        reply.snapshot = Some(s);
        reply.code = wire::Code::Ok as i32;
    }
    reply
}
pub(super) async fn validate_grant(
    db: &Instance,
    uid: u32,
    grant: &PreferenceScope,
) -> Result<(), StoreError> {
    let _ = snapshot(db, uid, grant, SettingKey::Theme).await?;
    Ok(())
}
pub(super) async fn serve(
    dir: &Path,
    kind: &OsString,
    id: &OsString,
) -> Result<(), Box<dyn std::error::Error>> {
    let grant = crate::preferences::scope(kind, id)?;
    let mut signals = StopSignals::register()?;
    let dir = linux::checked_directory(dir)?;
    let uid = linux::local_uid()?;
    let mut db = Instance::open(&dir).await?;
    let result = async {
        validate_grant(&db, uid, &grant).await?;
        if signals.stop_pending().await {
            return Ok(());
        }
        let listener = linux::Listener::bind_preferences(&dir)?;
        println!("preferences_ipc=ready scope=one_grant");
        loop {
            let accepted =
                tokio::select! {biased;_=signals.wait()=>break,result=listener.accept()=>result};
            match accepted {
                Ok(peer) => {
                    let db = &mut db;
                    let grant = &grant;
                    let _ = linux::preferences_session(peer, |uid, r| dispatch(db, uid, grant, r))
                        .await;
                }
                Err(ControlError::Identity) => continue,
                Err(e) => return Err(e.into()),
            }
        }
        Ok::<(), Box<dyn std::error::Error>>(())
    }
    .await;
    db.close().await;
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn preferences_grant_preserves_inheritance_and_rejects_stale_review()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        let mut db = Instance::initialize(dir.path()).await?;
        let uid = linux::local_uid()?;
        db.bind_local_owner(uid, &ai_domain::OwnerId::parse("owner")?)
            .await?;
        let w = ai_domain::WorkspaceId::parse("w")?;
        db.create_workspace(uid, &w).await?;
        let grant = PreferenceScope::Workspace(w);
        db.set_owner_preference(uid, &PreferenceScope::Global, Setting::Theme(Theme::Light))
            .await?;
        let mut q = wire::Request {
            version: wire::VERSION,
            operation: wire::Operation::Read as i32,
            scope: Some(scope_parts(&grant)),
            key: "theme".into(),
            ..Default::default()
        };
        let inherited = dispatch(&mut db, uid, &grant, q.clone())
            .await
            .snapshot
            .ok_or(StoreError::Integrity)?;
        assert_eq!(
            inherited.resolved.as_ref().and_then(|v| v.source.as_ref()),
            Some(&scope_parts(&PreferenceScope::Global))
        );
        q.operation = wire::Operation::Set as i32;
        q.confirm = true;
        q.expected = Some(inherited.clone());
        q.value = Some("dark".into());
        assert_eq!(
            dispatch(&mut db, uid, &PreferenceScope::Global, q.clone())
                .await
                .code,
            wire::Code::Unavailable as i32
        );
        let own = dispatch(&mut db, uid, &grant, q.clone())
            .await
            .snapshot
            .ok_or(StoreError::Integrity)?;
        assert_eq!(
            own.resolved.as_ref().and_then(|v| v.source.as_ref()),
            Some(&scope_parts(&grant))
        );
        assert_eq!(
            dispatch(&mut db, uid, &grant, q.clone()).await.code,
            wire::Code::Unavailable as i32
        );
        q.operation = wire::Operation::Clear as i32;
        q.value = None;
        q.expected = Some(own);
        assert_eq!(
            dispatch(&mut db, uid, &grant, q).await.snapshot,
            Some(inherited)
        );
        db.close().await;
        Ok(())
    }
}
