use ai_domain::{
    ConversationId, CorrelationId, Origin, OwnerId, RunEvent, RunEventInput, RunId, RunState,
    SessionId, Version, WorkspaceId,
};
use ai_persistence::*;
use std::error::Error;
type TestResult = std::result::Result<(), Box<dyn Error>>;
const UID: u32 = 42;
const H: [u8; 32] = [7; 32];
async fn fixture() -> std::result::Result<(tempfile::TempDir, Instance), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(UID, &OwnerId::parse("alice")?).await?;
    for w in ["w", "other"] {
        db.create_workspace(UID, &WorkspaceId::parse(w)?).await?;
    }
    db.create_conversation(UID, &ConversationId::parse("chat")?, 100)
        .await?;
    for s in ["s", "other"] {
        db.create_session(
            UID,
            &SessionId::parse(s)?,
            &ConversationId::parse("chat")?,
            101,
        )
        .await?;
    }
    add_run(&mut db, "run", 102).await?;
    Ok((dir, db))
}
async fn add_run(db: &mut Instance, id: &str, at: u64) -> TestResult {
    let event = RunEvent::new(RunEventInput {
        owner: OwnerId::parse("alice")?,
        run: RunId::parse(id)?,
        correlation: CorrelationId::parse("corr")?,
        version: Version::V1,
        sequence: 1,
        created_ms: at,
        timestamp_ms: at,
        origin: Origin::Local,
        state: RunState::Queued,
    })?;
    db.append_session_start(UID, &SessionId::parse("s")?, &event)
        .await?;
    Ok(())
}
fn manifest() -> ExtensionRevisionDraft {
    ExtensionRevisionDraft {
        version_label: "v1".into(),
        manifest: ScheduleArtifact {
            id: "manifest".into(),
            hash: H,
        },
        permissions_hash: H,
        review_ref: "review".into(),
    }
}
async fn install(
    db: &mut Instance,
    scope: &PreferenceScope,
    id: &str,
    kind: ExtensionKind,
) -> TestResult {
    db.record_cas_reference(
        UID,
        scope,
        &CasObject {
            namespace: CasNamespace::Artifact,
            id: "manifest".into(),
        },
        BlobMetadata {
            hash: H,
            bytes: 10,
            committed_ms: 104,
        },
        104,
        false,
    )
    .await?;
    db.record_extension(
        UID,
        scope,
        &ExtensionDraft {
            id: id.into(),
            kind,
            origin_ref: "origin".into(),
        },
        105,
    )
    .await?;
    db.append_extension_revision(UID, scope, id, 0, &manifest(), 106)
        .await?;
    db.set_extension_activation(UID, scope, id, 0, Some(1), 107)
        .await?;
    Ok(())
}
#[tokio::test]
async fn skill_exact_selection_activation_and_retirement() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let scope = PreferenceScope::Global;
    let session = PreferenceScope::Session(SessionId::parse("s")?);
    install(&mut db, &scope, "skill", ExtensionKind::Skill).await?;
    assert_eq!(
        db.set_skill_selection(UID, &session, "skill", 0, 1, SkillMode::Manual, 108)
            .await?,
        1
    );
    assert_eq!(
        db.current_skill_selection(UID, &session, "skill", 108)
            .await?
            .ok_or(StoreError::Integrity)?
            .mode,
        SkillMode::Manual
    );
    assert!(
        db.set_skill_selection(UID, &session, "skill", 0, 1, SkillMode::Auto, 109)
            .await
            .is_err()
    );
    assert_eq!(
        db.append_extension_revision(UID, &scope, "skill", 1, &manifest(), 110)
            .await?,
        2
    );
    assert_eq!(
        db.set_extension_activation(UID, &scope, "skill", 1, Some(2), 111)
            .await?,
        2
    );
    assert!(
        db.current_skill_selection(UID, &session, "skill", 111)
            .await?
            .is_none()
    );
    assert!(
        db.retire_extension(UID, &scope, "skill", 2, 112)
            .await
            .is_err()
    );
    db.set_extension_activation(UID, &scope, "skill", 2, None, 112)
        .await?;
    db.retire_extension(UID, &scope, "skill", 3, 113).await?;
    assert!(
        db.tombstone_cas_reference(
            UID,
            &scope,
            &CasObject {
                namespace: CasNamespace::Artifact,
                id: "manifest".into()
            },
            H,
            114
        )
        .await
        .is_err()
    );
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    let page = db.list_extensions(UID, &scope, None, 10).await?;
    assert_eq!(page.records[0].retired_ms, Some(113));
    assert_eq!(page.records[0].revision, 2);
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn connector_catalog_epoch_ttl_and_scope() -> TestResult {
    let (_dir, mut db) = fixture().await?;
    let scope = PreferenceScope::Workspace(WorkspaceId::parse("w")?);
    let other = PreferenceScope::Workspace(WorkspaceId::parse("other")?);
    install(&mut db, &scope, "inst", ExtensionKind::Mcp).await?;
    let account = db
        .record_connector_account(
            UID,
            &scope,
            "inst",
            "acc",
            0,
            ConnectorEnvironment::Test,
            "vault-ref",
            108,
        )
        .await?;
    let t = CatalogTool {
        id: "tool".into(),
        schema_hash: H,
        action: ToolAction::Read,
    };
    let mut d = CatalogDraft {
        installation_revision: 1,
        hash: H,
        expires_ms: 200,
        tools: vec![t.clone(), t.clone()],
    };
    assert!(
        db.append_connector_catalog(UID, &scope, &account, 0, &d, 109)
            .await
            .is_err()
    );
    let _ = d.tools.pop();
    let key = db
        .append_connector_catalog(UID, &scope, &account, 0, &d, 109)
        .await?;
    assert_eq!(
        db.read_connector_catalog(UID, &scope, &account, 199)
            .await?
            .ok_or(StoreError::Integrity)?
            .tools,
        vec![t]
    );
    assert!(
        db.read_connector_catalog(UID, &scope, &account, 200)
            .await?
            .is_none()
    );
    assert!(
        db.set_tool_exposure(UID, &other, &key, "tool", 0, ExposureMode::OnDemand, 110)
            .await
            .is_err()
    );
    assert_eq!(
        db.set_tool_exposure(UID, &scope, &key, "tool", 0, ExposureMode::OnDemand, 110)
            .await?,
        1
    );
    assert!(
        db.current_tool_exposure(UID, &scope, &key, "tool", 110)
            .await?
            .is_some()
    );
    let page = db.list_connector_accounts(UID, &scope, "inst", None, 1, 110).await?;
    assert_eq!(page.records[0].catalog_state, ConnectorCatalogState::Reviewed);
    let page = db.list_connector_accounts(UID, &scope, "inst", None, 1, 200).await?;
    assert_eq!(page.records[0].catalog_state, ConnectorCatalogState::Expired);
    let key2 = db
        .append_connector_catalog(UID, &scope, &account, 1, &d, 111)
        .await?;
    assert!(
        db.current_tool_exposure(UID, &scope, &key, "tool", 111)
            .await?
            .is_none()
    );
    db.set_tool_exposure(UID, &scope, &key2, "tool", 0, ExposureMode::OnDemand, 112)
        .await?;
    db.revoke_connector_account(UID, &scope, &account, 113)
        .await?;
    assert!(
        db.current_tool_exposure(UID, &scope, &key2, "tool", 113)
            .await?
            .is_none()
    );
    assert!(
        db.append_connector_catalog(UID, &scope, &account, 2, &d, 114)
            .await
            .is_err()
    );
    let newer = db
        .record_connector_account(
            UID,
            &scope,
            "inst",
            "acc",
            1,
            ConnectorEnvironment::Test,
            "new-ref",
            114,
        )
        .await?;
    assert_eq!(newer.epoch, 2);
    let page = db.list_connector_accounts(UID, &scope, "inst", None, 1, 115).await?;
    assert_eq!(page.records.len(), 1);
    assert_eq!(page.records[0].key, newer);
    assert_eq!(page.records[0].catalog_state, ConnectorCatalogState::Missing);
    assert!(page.next.is_none());
    assert!(db.list_connector_accounts(UID, &other, "inst", None, 1, 115).await.is_err());
    assert!(db.list_connector_accounts(UID, &scope, "inst", None, 0, 115).await.is_err());
    assert!(db.read_connector_catalog(UID, &scope, &account, 115).await?.is_none());
    assert!(
        db.read_connector_catalog(UID, &scope, &newer, 115)
            .await?
            .is_none()
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn context_toolset_exact_exposure_schema_budget_and_revocation() -> TestResult {
    use sha2::{Digest, Sha256};
    let (_dir, mut db) = fixture().await?;
    let global = PreferenceScope::Global;
    let s = SessionId::parse("s")?;
    let scope = PreferenceScope::Session(s.clone());
    install(&mut db, &global, "inst", ExtensionKind::Mcp).await?;
    let account = db
        .record_connector_account(
            UID,
            &global,
            "inst",
            "acc",
            0,
            ConnectorEnvironment::Test,
            "vault-ref",
            108,
        )
        .await?;
    let schema = r#"{"type":"object","properties":{}}"#;
    let hash: [u8; 32] = Sha256::digest(schema.as_bytes()).into();
    let tools = [
        "always",
        "find_alpha",
        "find_beta",
        "find_hidden",
        "find_unset",
    ]
    .iter()
    .map(|id| CatalogTool {
        id: (*id).into(),
        schema_hash: hash,
        action: ToolAction::Read,
    })
    .collect();
    let d = CatalogDraft {
        installation_revision: 1,
        hash: H,
        expires_ms: 200,
        tools,
    };
    let key = db
        .append_connector_catalog(UID, &global, &account, 0, &d, 109)
        .await?;
    db.set_tool_exposure(
        UID,
        &scope,
        &key,
        "always",
        0,
        ExposureMode::AlwaysExposed,
        110,
    )
    .await?;
    db.set_tool_exposure(
        UID,
        &scope,
        &key,
        "find_alpha",
        0,
        ExposureMode::OnDemand,
        110,
    )
    .await?;
    db.set_tool_exposure(
        UID,
        &scope,
        &key,
        "find_beta",
        0,
        ExposureMode::OnDemand,
        110,
    )
    .await?;
    db.set_tool_exposure(UID, &scope, &key, "find_hidden", 0, ExposureMode::Off, 110)
        .await?;
    db.set_tool_exposure(
        UID,
        &global,
        &key,
        "find_unset",
        0,
        ExposureMode::AlwaysExposed,
        110,
    )
    .await?;
    let catalogs = [key.clone()];
    let base = db
        .select_context_toolset(UID, &s, &catalogs, None, 8, 111)
        .await?;
    assert_eq!(base.tools().len(), 1);
    assert_eq!(base.tools()[0].tool.id, "always");
    let selected = db
        .select_context_toolset(UID, &s, &catalogs, Some("FIND"), 2, 111)
        .await?;
    assert_eq!(
        selected
            .tools()
            .iter()
            .map(|t| t.tool.id.as_str())
            .collect::<Vec<_>>(),
        vec!["always", "find_alpha"]
    );
    assert_eq!(selected.omitted_on_demand(), 1);
    assert_ne!(base.fingerprint(), selected.fingerprint());
    assert_eq!(
        db.materialize_context_toolset(UID, &s, &selected, &[schema, schema], 1000, 112)
            .await?
            .len(),
        2
    );
    assert!(
        db.materialize_context_toolset(UID, &s, &selected, &[schema], 1000, 112)
            .await
            .is_err()
    );
    assert!(
        db.materialize_context_toolset(UID, &s, &selected, &[schema, "{}"], 1000, 112)
            .await
            .is_err()
    );
    assert!(
        db.materialize_context_toolset(UID, &s, &selected, &[schema, schema], 1, 112)
            .await
            .is_err()
    );
    assert!(
        db.materialize_context_toolset(
            UID,
            &SessionId::parse("other")?,
            &selected,
            &[schema, schema],
            1000,
            112
        )
        .await
        .is_err()
    );
    db.set_tool_exposure(UID, &scope, &key, "find_alpha", 1, ExposureMode::Off, 113)
        .await?;
    assert!(
        db.materialize_context_toolset(UID, &s, &selected, &[schema, schema], 1000, 113)
            .await
            .is_err()
    );
    db.set_tool_exposure(
        UID,
        &scope,
        &key,
        "find_beta",
        1,
        ExposureMode::AlwaysExposed,
        114,
    )
    .await?;
    assert!(
        db.select_context_toolset(UID, &s, &catalogs, None, 1, 114)
            .await
            .is_err()
    );
    let selected = db
        .select_context_toolset(UID, &s, &catalogs, None, 2, 114)
        .await?;
    assert!(
        db.materialize_context_toolset(UID, &s, &selected, &[schema, schema], 1000, 113)
            .await
            .is_err()
    );
    assert!(
        db.materialize_context_toolset(UID, &s, &selected, &[schema, schema], 1000, 200)
            .await
            .is_err()
    );
    db.revoke_connector_account(UID, &global, &account, 115)
        .await?;
    assert!(
        db.materialize_context_toolset(UID, &s, &selected, &[schema, schema], 1000, 115)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}

fn physical_limits() -> CasPhysicalLimits {
    CasPhysicalLimits {
        max_blob_bytes: 65536,
        max_committed_bytes: 262144,
        max_entries: 32,
    }
}
fn digest(bytes: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).into()
}
#[test]
fn flat_skill_profile_and_schema_guards() -> TestResult {
    let valid =
        "---\nname: build-check\ndescription: Check the build\n---\nInspect local results.\n";
    assert_eq!(parse_flat_skill_document(valid)?.name, "build-check");
    assert_eq!(
        parse_flat_skill_document(&valid.replace("\n", "\r\n"))?.description,
        "Check the build"
    );
    for invalid in [
        "---\nname: build-check\nname: other\ndescription: Test\n---\nBody",
        "---\nname: Bad_Name\ndescription: Test\n---\nBody",
        "---\nname: build-check\ndescription: |\n  Test\n---\nBody",
        "---\nname: build-check\ndescription: Test\n---\n",
    ] {
        assert!(parse_flat_skill_document(invalid).is_err());
    }
    assert!(
        validate_schema_document(r#"{"type":"object","properties":{"id":{"type":"string"}}}"#)
            .is_ok()
    );
    assert!(validate_schema_document(r##"{"$ref":"#/$defs/item"}"##).is_ok());
    for invalid in [
        r#"[]"#,
        r#"{"type":"object","type":"string"}"#,
        r#"{"a":{"x":1,"x":2}}"#,
        r#"{"$ref":"https://example.invalid/schema"}"#,
        r#"{"$dynamicRef":5}"#,
        r#"{"$id":"https://example.invalid/"}"#,
        r#"{} {}"#,
    ] {
        assert!(validate_schema_document(invalid).is_err());
    }
    let deep = format!("{}0{}", "{\"a\":".repeat(34), "}".repeat(34));
    assert!(validate_schema_document(&deep).is_err());
    Ok(())
}
#[tokio::test]
async fn physical_skill_revisions_and_session_selection() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let global = PreferenceScope::Global;
    let s = SessionId::parse("s")?;
    let session = PreferenceScope::Session(s.clone());
    db.record_extension(
        UID,
        &global,
        &ExtensionDraft {
            id: "skill".into(),
            kind: ExtensionKind::Skill,
            origin_ref: "origin".into(),
        },
        104,
    )
    .await?;
    let source = "---\nname: build-check\ndescription: Check the build\n---\nReview results.\n";
    let mut d = ExtensionRevisionDraft {
        version_label: "v1".into(),
        manifest: ScheduleArtifact {
            id: "skill-v1".into(),
            hash: digest(source.as_bytes()),
        },
        permissions_hash: H,
        review_ref: "review".into(),
    };
    assert!(
        db.import_skill_revision(UID, &global, "skill", 0, &d, "bad", 105, physical_limits())
            .await
            .is_err()
    );
    assert_eq!(
        db.import_skill_revision(UID, &global, "skill", 0, &d, source, 105, physical_limits())
            .await?,
        1
    );
    assert!(
        db.current_skill_content_key(UID, &s, "skill", 105)
            .await
            .is_err()
    );
    db.set_extension_activation(UID, &global, "skill", 0, Some(1), 106)
        .await?;
    db.set_skill_selection(UID, &session, "skill", 0, 1, SkillMode::Manual, 107)
        .await?;
    let key = db.current_skill_content_key(UID, &s, "skill", 108).await?;
    assert_eq!(
        db.load_skill_content(UID, &s, &key, SkillLoadMode::Manual, 4096, 108)
            .await?
            .source(),
        source
    );
    assert!(
        db.load_skill_content(UID, &s, &key, SkillLoadMode::Suggested, 4096, 108)
            .await
            .is_err()
    );
    assert!(
        db.load_skill_content(UID, &s, &key, SkillLoadMode::Manual, 1, 108)
            .await
            .is_err()
    );
    db.set_skill_selection(UID, &session, "skill", 1, 1, SkillMode::Auto, 109)
        .await?;
    assert!(
        db.load_skill_content(UID, &s, &key, SkillLoadMode::Manual, 4096, 109)
            .await
            .is_err()
    );
    let key = db.current_skill_content_key(UID, &s, "skill", 109).await?;
    assert_eq!(
        db.load_skill_content(UID, &s, &key, SkillLoadMode::Suggested, 4096, 109)
            .await?
            .metadata()
            .name,
        "build-check"
    );
    let other = SessionId::parse("other")?;
    db.set_skill_selection(
        UID,
        &PreferenceScope::Session(other.clone()),
        "skill",
        0,
        1,
        SkillMode::Auto,
        109,
    )
    .await?;
    assert!(
        db.load_skill_content(UID, &other, &key, SkillLoadMode::Manual, 4096, 109)
            .await
            .is_err()
    );
    let source2 = source.replace("Review results.", "Review exact evidence.");
    d.manifest = ScheduleArtifact {
        id: "skill-v2".into(),
        hash: digest(source2.as_bytes()),
    };
    d.version_label = "v2".into();
    db.import_skill_revision(
        UID,
        &global,
        "skill",
        1,
        &d,
        &source2,
        110,
        physical_limits(),
    )
    .await?;
    db.set_extension_activation(UID, &global, "skill", 1, Some(2), 111)
        .await?;
    assert!(
        db.load_skill_content(UID, &s, &key, SkillLoadMode::Manual, 4096, 111)
            .await
            .is_err()
    );
    db.set_skill_selection(UID, &session, "skill", 2, 2, SkillMode::Manual, 112)
        .await?;
    let key = db.current_skill_content_key(UID, &s, "skill", 112).await?;
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.load_skill_content(UID, &s, &key, SkillLoadMode::Manual, 4096, 113)
            .await?
            .source(),
        source2
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn stored_schema_exact_catalog_and_revocation() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let global = PreferenceScope::Global;
    let s = SessionId::parse("s")?;
    let session = PreferenceScope::Session(s.clone());
    install(&mut db, &global, "inst", ExtensionKind::Mcp).await?;
    let account = db
        .record_connector_account(
            UID,
            &global,
            "inst",
            "acc",
            0,
            ConnectorEnvironment::Test,
            "vault-ref",
            108,
        )
        .await?;
    let schema = r#"{"type":"object","properties":{"id":{"type":"string"}}}"#;
    let hash = digest(schema.as_bytes());
    let d = CatalogDraft {
        installation_revision: 1,
        hash: H,
        expires_ms: 200,
        tools: vec![CatalogTool {
            id: "find".into(),
            schema_hash: hash,
            action: ToolAction::Read,
        }],
    };
    let key = db
        .append_connector_catalog(UID, &global, &account, 0, &d, 109)
        .await?;
    db.set_tool_exposure(
        UID,
        &session,
        &key,
        "find",
        0,
        ExposureMode::AlwaysExposed,
        110,
    )
    .await?;
    let sel = db
        .select_context_toolset(UID, &s, &[key.clone()], None, 1, 110)
        .await?;
    assert!(
        db.load_context_toolset(UID, &s, &sel, 1024, 110)
            .await
            .is_err()
    );
    let draft = ConnectorSchemaDraft {
        tool_id: "find".into(),
        artifact_id: "schema-find".into(),
    };
    assert!(
        db.import_connector_schema(UID, &global, &key, &draft, "{}", 111, physical_limits())
            .await
            .is_err()
    );
    db.import_connector_schema(UID, &global, &key, &draft, schema, 111, physical_limits())
        .await?;
    assert!(
        db.import_connector_schema(UID, &global, &key, &draft, schema, 112, physical_limits())
            .await
            .is_err()
    );
    assert!(
        db.load_context_toolset(UID, &s, &sel, 1024, 110)
            .await
            .is_err()
    );
    assert_eq!(
        db.load_context_toolset(UID, &s, &sel, 1024, 112).await?[0].schema(),
        schema
    );
    assert!(
        db.load_context_toolset(UID, &s, &sel, 1, 112)
            .await
            .is_err()
    );
    assert!(
        db.tombstone_cas_reference(
            UID,
            &global,
            &CasObject {
                namespace: CasNamespace::Artifact,
                id: draft.artifact_id
            },
            hash,
            113
        )
        .await
        .is_err()
    );
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.load_context_toolset(UID, &s, &sel, 1024, 114)
            .await?
            .len(),
        1
    );
    db.revoke_connector_account(UID, &global, &account, 115)
        .await?;
    assert!(
        db.load_context_toolset(UID, &s, &sel, 1024, 115)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}

#[test]
fn argument_profile_rejects_unimplemented_constraints_and_changed_bytes() -> TestResult {
    let schema = r#"{"type":"object","additionalProperties":false,"required":["id","items"],"properties":{"id":{"type":"string","minLength":1,"maxLength":5},"items":{"type":"array","minItems":1,"maxItems":2,"items":{"type":"integer","minimum":1,"maximum":3}}}}"#;
    let valid = r#"{"id":"a","items":[1,3]}"#;
    assert_eq!(
        validate_tool_arguments(schema, valid)?,
        digest(valid.as_bytes())
    );
    assert_ne!(
        validate_tool_arguments(schema, valid)?,
        validate_tool_arguments(schema, &format!(" {valid}"))?
    );
    for args in [
        r#"{"id":"","items":[1]}"#,
        r#"{"id":"a","items":[]}"#,
        r#"{"id":"a","items":[4]}"#,
        r#"{"id":"a","items":[1.0]}"#,
        r#"{"id":"a","items":[1],"extra":true}"#,
        r#"{"id":"a","id":"b","items":[1]}"#,
        r#"{"id":"a"}"#,
    ] {
        assert!(validate_tool_arguments(schema, args).is_err());
    }
    for schema in [
        r#"{"type":"object"}"#,
        r#"{"type":"object","additionalProperties":false,"properties":{"x":{"type":"string","pattern":"x"}}}"#,
        r##"{"type":"object","additionalProperties":false,"properties":{"x":{"$ref":"#/x"}}}"##,
        r#"{"type":"object","additionalProperties":false,"properties":{},"required":["x"]}"#,
    ] {
        assert!(validate_tool_arguments(schema, "{}").is_err());
    }
    Ok(())
}
#[cfg(feature = "tool-scope")]
#[tokio::test]
async fn connector_bound_review_is_single_use_and_recovers_unknown() -> TestResult {
    use ai_domain::RunId;
    let (dir, mut db) = fixture().await?;
    let global = PreferenceScope::Global;
    let session = SessionId::parse("s")?;
    let scope = PreferenceScope::Session(session.clone());
    install(&mut db, &global, "inst", ExtensionKind::Mcp).await?;
    let account = db
        .record_connector_account(
            UID,
            &global,
            "inst",
            "acc",
            0,
            ConnectorEnvironment::Test,
            "vault-ref",
            108,
        )
        .await?;
    let schema = r#"{"type":"object","additionalProperties":false,"properties":{"id":{"type":"string"}},"required":["id"]}"#;
    let args = r#"{"id":"one"}"#;
    let schema_hash = digest(schema.as_bytes());
    let cat = CatalogDraft {
        installation_revision: 1,
        hash: H,
        expires_ms: 300,
        tools: vec![CatalogTool {
            id: "find".into(),
            schema_hash,
            action: ToolAction::Read,
        }],
    };
    let key = db
        .append_connector_catalog(UID, &global, &account, 0, &cat, 109)
        .await?;
    db.import_connector_schema(
        UID,
        &global,
        &key,
        &ConnectorSchemaDraft {
            tool_id: "find".into(),
            artifact_id: "schema-find".into(),
        },
        schema,
        110,
        physical_limits(),
    )
    .await?;
    db.set_tool_exposure(UID, &scope, &key, "find", 0, ExposureMode::OnDemand, 111)
        .await?;
    db.record_effective_tool_policy(
        UID,
        &scope,
        0,
        &[ToolPolicyRule {
            id: "ask".into(),
            action: ToolAction::Read,
            decision: PolicyDecision::Ask,
            target_hash: Some(H),
        }],
        112,
    )
    .await?;
    let p = db
        .evaluate_tool_policy(UID, &session, ToolAction::Read, H, 113)
        .await?;
    let mut d = ToolIntent {
        call_id: "call".into(),
        run: RunId::parse("run")?,
        session: session.clone(),
        idempotency_key: "once".into(),
        tool_id: "find".into(),
        action: ToolAction::Read,
        schema_hash,
        args_hash: digest(args.as_bytes()),
        target_hash: H,
        policy_hash: p.hash,
        workspace_revision: p.workspace_revision,
        account_epoch: Some(account.epoch),
        created_ms: 113,
        deadline_ms: 250,
    };
    let spec = db
        .current_connector_call_spec(UID, &session, &key, "find", 113)
        .await?;
    // The F13 host projection uses the same canonical catalog identity.
    let identity=db.connector_dispatch_identity(UID,&session,&key,"find",H,113).await?;
    assert_eq!(identity.spec,spec);
    assert_eq!(identity.schema_hash,schema_hash);
    assert_eq!(identity.manifest_hash,H);
    assert_eq!(identity.credential_ref,"vault-ref");
    assert_eq!(identity.policy_hash,p.hash);
    assert_eq!(identity.expires_ms,300);
    // This fixture intentionally has no bound project/workspace.
    // Atomic authenticated reservation must not infer the scope from a
    // model-supplied projection, even though offline declaration is valid.
    {
        use ai_tool_broker::{Action,Request,Scope,connectors::{Binding,Environment,AccountKey,
            invocation::{Review,dispatcher::{Intent,f01::{Projection,Reservation}}}},toolset::ToolKey};
        let claimed=Scope::parse_operator_scope("alice","w",Some("project"),"chat")
            .map_err(|_|StoreError::AuthorityTransition)?;
        let binding=Binding{key:AccountKey{connector:"inst".into(),account:"acc".into()},manifest_sha256:H,
            target_sha256:H,environment:Environment::Test,policy_revision:1};
        let fingerprint=[8;32];
        let hex="08".repeat(32);
        let reservation=Reservation{
            intent:Intent{scope:claimed.clone(),run:d.run.clone(),key:ToolKey{connector:"inst".into(),account:"acc".into(),
                version:"v1".into(),name:"find".into()},review:Review{id:1,turn:1,
                request:Request{scope:claimed.clone(),action:Action::Read,fingerprint},
                deadline_ms:d.deadline_ms,schema_sha256:d.schema_hash,arguments_sha256:d.args_hash},
                target_sha256:H,permission_revision:1,approval_issued_ms:113,approval_expires_ms:150},
            live:Projection{scope:claimed.clone(),run:d.run.clone(),session:session.clone(),binding,
                installation_id:"inst".into(),account_id:"acc".into(),account_epoch:account.epoch,
                catalog_no:key.revision,activation_version:spec.activation_version,exposure_version:spec.exposure_version,
                tool_id:"find".into(),policy_hash:p.hash,workspace_revision:p.workspace_revision,
                permission_revision:1,actor_ref:"actor".into()},
            call_id:format!("call_{hex}"),idempotency_key:format!("mcp_{hex}"),approval_id:format!("approval_{hex}"),
            created_ms:113,dispatch_ms:114,
        };
        assert!(db.connector_dispatch_clear(UID,&claimed).await.is_err());
        assert!(db.reserve_authenticated_connector_dispatch(UID,&reservation,args).await.is_err());
        assert!(db.list_tool_intents(UID,&session,None,16).await?.records.is_empty());
    }
    let mut wrong = spec.clone();
    wrong.environment = ConnectorEnvironment::Production;
    assert!(
        db.record_connector_tool_intent(UID, &d, &wrong, args)
            .await
            .is_err()
    );
    assert!(
        db.record_connector_tool_intent(UID, &d, &spec, r#"{"id":"two"}"#)
            .await
            .is_err()
    );
    assert!(
        db.record_connector_tool_intent(UID, &d, &spec, args)
            .await?
    );
    assert!(
        !db.record_connector_tool_intent(UID, &d, &spec, args)
            .await?
    );
    let review = ToolDecision {
        approval_id: "approve".into(),
        actor_ref: "actor".into(),
        decision: DeclaredDecision::Approved,
        issued_ms: 114,
        expires_ms: 150,
    };
    assert!(db.record_tool_decision(UID, &d, &review).await.is_err());
    db.record_connector_tool_decision(UID, &d, &spec, args, &review)
        .await?;
    assert!(
        db.reserve_connector_dispatch(UID, &d, &spec, args, "wrong", 115)
            .await
            .is_err()
    );
    assert!(
        db.reserve_connector_dispatch(UID, &d, &spec, r#"{"id":"two"}"#, "approve", 115)
            .await
            .is_err()
    );
    db.reserve_connector_dispatch(UID, &d, &spec, args, "approve", 115)
        .await?;
    assert!(
        db.reserve_connector_dispatch(UID, &d, &spec, args, "approve", 116)
            .await
            .is_err()
    );
    assert_eq!(
        db.list_tool_audit(UID, &session, "call").await?[0].state,
        ToolJournalState::DispatchIntent
    );
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.recover_tool_journal(UID, &session, 116, 8)
            .await?
            .quarantined,
        1
    );
    assert_eq!(
        db.list_tool_audit(UID, &session, "call").await?[1].state,
        ToolJournalState::Unknown
    );
    assert!(
        db.reserve_connector_dispatch(UID, &d, &spec, args, "approve", 117)
            .await
            .is_err()
    );
    d.call_id = "second".into();
    d.idempotency_key = "second-key".into();
    d.created_ms = 118;
    db.record_connector_tool_intent(UID, &d, &spec, args)
        .await?;
    let review = ToolDecision {
        approval_id: "approve2".into(),
        issued_ms: 119,
        ..review
    };
    db.record_connector_tool_decision(UID, &d, &spec, args, &review)
        .await?;
    db.set_tool_exposure(UID, &scope, &key, "find", 1, ExposureMode::Off, 120)
        .await?;
    assert!(
        db.reserve_connector_dispatch(UID, &d, &spec, args, "approve2", 121)
            .await
            .is_err()
    );
    db.set_tool_exposure(UID, &scope, &key, "find", 2, ExposureMode::OnDemand, 122)
        .await?;
    assert!(
        db.reserve_connector_dispatch(UID, &d, &spec, args, "approve2", 123)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn connector_manifest_exact_physical_scope_and_activation() -> TestResult {
    let (_dir, mut db) = fixture().await?;
    let scope = PreferenceScope::Workspace(WorkspaceId::parse("w")?);
    let other = PreferenceScope::Workspace(WorkspaceId::parse("other")?);
    let raw = b"bounded manifest fixture";
    let hash = digest(raw);
    let object = CasObject { namespace: CasNamespace::Artifact, id: "mcp-fixture".into() };
    db.import_cas_bytes(UID, &scope, &object, VerifiedBlob { hash, bytes: raw.len() as u64 },
        104, false, physical_limits(), &raw[..], |_| true).await?;
    db.record_extension(UID, &scope, &ExtensionDraft { id: "mcp".into(), kind: ExtensionKind::Mcp,
        origin_ref: "origin".into() }, 105).await?;
    db.append_extension_revision(UID, &scope, "mcp", 0, &ExtensionRevisionDraft {
        version_label: "v1".into(), manifest: ScheduleArtifact { id: object.id, hash },
        permissions_hash: H, review_ref: "review".into()
    }, 106).await?;
    db.set_extension_activation(UID, &scope, "mcp", 0, Some(1), 107).await?;
    let (binding, bytes) = db.read_active_connector_manifest(UID, &scope, "mcp", 1, 1, 108).await?;
    assert_eq!(binding.hash, hash);
    assert_eq!(bytes.as_slice(), raw);
    assert!(db.read_active_connector_manifest(UID, &other, "mcp", 1, 1, 108).await.is_err());
    assert!(db.read_active_connector_manifest(UID, &scope, "mcp", 1, 1, 106).await.is_err());
    db.set_extension_activation(UID, &scope, "mcp", 1, None, 109).await?;
    assert!(db.read_active_connector_manifest(UID, &scope, "mcp", 1, 1, 110).await.is_err());
    db.set_extension_activation(UID, &scope, "mcp", 2, Some(1), 111).await?;
    assert!(db.read_active_connector_manifest(UID, &scope, "mcp", 1, 1, 112).await.is_err());
    assert!(db.read_active_connector_manifest(UID, &scope, "mcp", 1, 3, 112).await.is_ok());
    Ok(())
}

#[tokio::test]
async fn remote_manifest_staging_preserves_exact_head_and_tombstones() -> TestResult {
    let (_dir,mut db)=fixture().await?;
    let scope=PreferenceScope::Workspace(WorkspaceId::parse("w")?);
    let raw=b"canonical bytes fixture";
    let hash=digest(raw);
    let reference=format!("mcp-manifest-{}",hash.iter().map(|b|format!("{b:02x}")).collect::<String>());
    assert!(db.stage_remote_manifest(UID,"alice",&scope,"remote",None,"noncanonical",hash,raw,
        104,true,physical_limits()).await.is_err());
    let result=db.stage_remote_manifest(UID,"alice",&scope,"remote",None,&reference,hash,raw,
        104,true,physical_limits()).await.map_err(|_|StoreError::ExtensionTransition)?;
    assert_eq!(result.as_slice(),raw);
    assert!(db.remote_installation_head(UID,"alice",&scope,"remote").await
        .map_err(|_|StoreError::ExtensionTransition)?.is_none());
    assert!(db.stage_remote_manifest(UID,"alice",&scope,"remote",None,&reference,hash,raw,
        105,false,physical_limits()).await.is_ok());
    assert!(db.stage_remote_manifest(UID,"alice",&scope,"remote",None,"absent",hash,raw,
        105,false,physical_limits()).await.is_err());
    assert!(db.stage_remote_manifest(UID,"other",&scope,"remote",None,&reference,hash,raw,
        105,true,physical_limits()).await.is_err());
    let object=CasObject{namespace:CasNamespace::Artifact,id:reference.clone()};
    db.tombstone_cas_reference(UID,&scope,&object,hash,106).await?;
    assert!(db.stage_remote_manifest(UID,"alice",&scope,"remote",None,&reference,hash,raw,
        107,true,physical_limits()).await.is_err());
    Ok(())
}

#[tokio::test]
async fn remote_lifecycle_inventory_includes_unexposed_account_generations() -> TestResult {
    let (_dir,mut db)=fixture().await?;
    let scope=PreferenceScope::Workspace(WorkspaceId::parse("w")?);
    install(&mut db,&scope,"inst",ExtensionKind::Mcp).await?;
    let a=db.record_connector_account(UID,&scope,"inst","acc",0,ConnectorEnvironment::Test,"vault-ref",108).await?;
    let accounts=db.remote_installation_live_accounts(UID,"alice",&scope,"inst").await
        .map_err(|_|StoreError::ExtensionTransition)?;
    assert_eq!(accounts,vec![("acc".into(),1)]);
    assert_eq!(remote_installation::account_ids(&accounts),vec!["acc".to_string()]);
    db.revoke_connector_account(UID,&scope,&a,109).await?;
    assert!(db.remote_installation_live_accounts(UID,"alice",&scope,"inst").await
        .map_err(|_|StoreError::ExtensionTransition)?.is_empty());
    assert!(db.remote_installation_live_accounts(UID,"other",&scope,"inst").await.is_err());
    Ok(())
}
