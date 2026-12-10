#![allow(clippy::unwrap_used,clippy::expect_used)]
use ai_persistence::{Instance,PreferenceScope,Setting,SettingKey,Theme,Language,portable_settings as p};
use ai_domain::{OwnerId,WorkspaceId};
fn dir()->tempfile::TempDir{let d=tempfile::tempdir().unwrap();#[cfg(unix)]{use std::os::unix::fs::PermissionsExt;std::fs::set_permissions(d.path(),std::fs::Permissions::from_mode(0o700)).unwrap();}d}
#[test]
fn legacy_migration_strict_json_and_pending_fields(){
    let p=p::Profile::parse(b"preferences-v1\ntheme=dark\nlanguage=es\n").unwrap();
    assert_eq!(p.theme,Some(p::Appearance::Dark));assert_eq!(p.language,Some(p::Locale::Es));
    assert_eq!(p::Profile::parse(&p.encode().unwrap()).unwrap(),p);
    assert!(p::Profile::parse(br#"{"version":2,"settings":{"theme":"dark","api_key":"secret"}}"#).is_err());
    assert!(p::Profile::parse(br#"{"version":2,"settings":{"editor_font_percent":500}}"#).is_err());
    assert!(p::Profile::parse(br#"{"version":2,"settings":{"theme":"dark","theme":"light"}}"#).is_err());
}
#[tokio::test]
async fn import_atomic_scope_and_inheritance_survive_reopen(){
    let d=dir();let mut db=Instance::initialize(d.path()).await.unwrap();db.bind_local_owner(42,&OwnerId::parse("alice").unwrap()).await.unwrap();
    let w=WorkspaceId::parse("ws").unwrap();db.create_workspace(42,&w).await.unwrap();let scope=PreferenceScope::Workspace(w);
    db.set_owner_preference(42,&PreferenceScope::Global,Setting::Theme(Theme::Light)).await.unwrap();
    let preview=db.preview_portable_settings(42,&scope,b"preferences-v1\ntheme=dark\nlanguage=es\n").await.unwrap();
    assert_eq!(preview.diffs()[0].previous_override,None);assert_eq!(preview.diffs()[0].previous_effective.as_ref().unwrap().source,PreferenceScope::Global);
    let h=preview.fingerprint();assert_eq!(db.apply_portable_settings(42,&scope,preview,h,true).await.unwrap().changed,2);
    db.close().await;let db=Instance::open(d.path()).await.unwrap();
    let exported=p::Profile::parse(&db.export_portable_settings(42,&scope).await.unwrap()).unwrap();
    assert_eq!(exported.theme,Some(p::Appearance::Dark));assert_eq!(exported.language,Some(p::Locale::Es));
    assert_eq!(db.resolve_owner_preference(42,&PreferenceScope::Global,SettingKey::Theme).await.unwrap().unwrap().value,Setting::Theme(Theme::Light));
    assert!(db.resolve_owner_preference(42,&PreferenceScope::Global,SettingKey::Language).await.unwrap().is_none());
    db.close().await;
}
#[tokio::test]
async fn stale_and_unreviewed_or_advanced_never_partially_apply(){
    let d=dir();let mut db=Instance::initialize(d.path()).await.unwrap();db.bind_local_owner(42,&OwnerId::parse("alice").unwrap()).await.unwrap();
    let g=PreferenceScope::Global;let raw=b"preferences-v1\ntheme=dark\nlanguage=es\n";
    let p=db.preview_portable_settings(42,&g,raw).await.unwrap();
    assert!(matches!(db.apply_portable_settings(42,&g,p,[0;32],true).await,Err(p::Error::Unreviewed)));
    let p=db.preview_portable_settings(42,&g,raw).await.unwrap();let h=p.fingerprint();
    db.set_owner_preference(42,&g,Setting::Language(Language::English)).await.unwrap();
    assert!(matches!(db.apply_portable_settings(42,&g,p,h,true).await,Err(p::Error::Stale)));
    let p=db.preview_portable_settings(42,&g,br#"{"version":2,"settings":{"theme":"dark","density":"compact"}}"#).await.unwrap();
    assert_eq!(p.blocked(),vec![p::Field::Density]);let h=p.fingerprint();
    assert!(matches!(db.apply_portable_settings(42,&g,p,h,true).await,Err(p::Error::Unsupported)));
    assert!(db.resolve_owner_preference(42,&g,SettingKey::Theme).await.unwrap().is_none());
    assert_eq!(db.resolve_owner_preference(42,&g,SettingKey::Language).await.unwrap().unwrap().value,Setting::Language(Language::English));
    assert!(db.preview_portable_settings(43,&g,raw).await.is_err());db.close().await;
}
