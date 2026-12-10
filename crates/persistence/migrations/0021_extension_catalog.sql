-- F10/F17: reviewed installations, immutable manifests and catalog revisions.
-- Installed/selected does NOT grant permission, establish OAuth or spawn processes.
CREATE TABLE extension_installation (
 owner_id TEXT NOT NULL, scope_kind INTEGER NOT NULL CHECK(scope_kind BETWEEN 0 AND 2), scope_id TEXT NOT NULL,
 installation_id TEXT NOT NULL CHECK(length(installation_id) BETWEEN 1 AND 128 AND installation_id NOT GLOB '*[^a-zA-Z0-9_-]*'), kind TEXT NOT NULL CHECK(kind IN ('skill','connector','mcp','extension')),
 origin_ref TEXT NOT NULL CHECK(length(origin_ref) BETWEEN 1 AND 128 AND origin_ref NOT GLOB '*[^a-zA-Z0-9_-]*'), created_ms INTEGER NOT NULL CHECK(created_ms>=0), retired_ms INTEGER CHECK(retired_ms>=created_ms),
 PRIMARY KEY(owner_id,installation_id), UNIQUE(owner_id,installation_id,scope_kind,scope_id)
) STRICT;
CREATE TABLE extension_revision (
 owner_id TEXT NOT NULL, installation_id TEXT NOT NULL, scope_kind INTEGER NOT NULL, scope_id TEXT NOT NULL,
 revision_no INTEGER NOT NULL CHECK(revision_no>0), version_label TEXT NOT NULL CHECK(length(version_label) BETWEEN 1 AND 128),
 namespace TEXT NOT NULL DEFAULT 'artifact' CHECK(namespace='artifact'), manifest_ref TEXT NOT NULL, manifest_hash BLOB NOT NULL CHECK(length(manifest_hash)=32),
 permissions_hash BLOB NOT NULL CHECK(length(permissions_hash)=32), review_ref TEXT NOT NULL CHECK(length(review_ref) BETWEEN 1 AND 128 AND review_ref NOT GLOB '*[^a-zA-Z0-9_-]*'), reviewed_ms INTEGER NOT NULL CHECK(reviewed_ms>=0),
 PRIMARY KEY(owner_id,installation_id,revision_no),
 FOREIGN KEY(owner_id,installation_id,scope_kind,scope_id) REFERENCES extension_installation(owner_id,installation_id,scope_kind,scope_id),
 FOREIGN KEY(owner_id,scope_kind,scope_id,namespace,manifest_ref,manifest_hash) REFERENCES cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash)
) STRICT;
CREATE TABLE extension_activation (
 owner_id TEXT NOT NULL, installation_id TEXT NOT NULL, version_no INTEGER NOT NULL CHECK(version_no>0),
 revision_no INTEGER, recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,installation_id,version_no),
 FOREIGN KEY(owner_id,installation_id) REFERENCES extension_installation(owner_id,installation_id),
 FOREIGN KEY(owner_id,installation_id,revision_no) REFERENCES extension_revision(owner_id,installation_id,revision_no)
) STRICT;
CREATE TABLE connector_account (
 owner_id TEXT NOT NULL, installation_id TEXT NOT NULL, account_id TEXT NOT NULL CHECK(length(account_id) BETWEEN 1 AND 128 AND account_id NOT GLOB '*[^a-zA-Z0-9_-]*'), epoch INTEGER NOT NULL CHECK(epoch>0),
 environment TEXT NOT NULL CHECK(environment IN ('development','test','production')),
 credential_ref TEXT NOT NULL CHECK(length(credential_ref) BETWEEN 1 AND 128 AND credential_ref NOT GLOB '*[^a-zA-Z0-9_-]*'), bound_ms INTEGER NOT NULL CHECK(bound_ms>=0), revoked_ms INTEGER CHECK(revoked_ms>=bound_ms),
 PRIMARY KEY(owner_id,installation_id,account_id,epoch),
 FOREIGN KEY(owner_id,installation_id) REFERENCES extension_installation(owner_id,installation_id)
) STRICT;
CREATE UNIQUE INDEX connector_account_live ON connector_account(owner_id,installation_id,account_id) WHERE revoked_ms IS NULL;
CREATE TABLE connector_catalog_revision (
 owner_id TEXT NOT NULL, installation_id TEXT NOT NULL, account_id TEXT NOT NULL, epoch INTEGER NOT NULL,
 catalog_no INTEGER NOT NULL CHECK(catalog_no>0), installation_revision INTEGER NOT NULL,
 catalog_hash BLOB NOT NULL CHECK(length(catalog_hash)=32), observed_ms INTEGER NOT NULL CHECK(observed_ms>=0), expires_ms INTEGER NOT NULL CHECK(expires_ms>observed_ms),
 PRIMARY KEY(owner_id,installation_id,account_id,epoch,catalog_no),
 FOREIGN KEY(owner_id,installation_id,account_id,epoch) REFERENCES connector_account(owner_id,installation_id,account_id,epoch),
 FOREIGN KEY(owner_id,installation_id,installation_revision) REFERENCES extension_revision(owner_id,installation_id,revision_no)
) STRICT;
CREATE TABLE connector_tool (
 owner_id TEXT NOT NULL, installation_id TEXT NOT NULL, account_id TEXT NOT NULL, epoch INTEGER NOT NULL, catalog_no INTEGER NOT NULL,
 tool_id TEXT NOT NULL CHECK(length(tool_id) BETWEEN 1 AND 128 AND tool_id NOT GLOB '*[^a-zA-Z0-9_-]*'), schema_hash BLOB NOT NULL CHECK(length(schema_hash)=32), action TEXT NOT NULL CHECK(action IN ('read','write','execute','network','credential','delete','git_mutation','install')),
 PRIMARY KEY(owner_id,installation_id,account_id,epoch,catalog_no,tool_id),
 FOREIGN KEY(owner_id,installation_id,account_id,epoch,catalog_no) REFERENCES connector_catalog_revision(owner_id,installation_id,account_id,epoch,catalog_no)
) STRICT;
CREATE TABLE connector_catalog_seal (
 owner_id TEXT NOT NULL, installation_id TEXT NOT NULL, account_id TEXT NOT NULL, epoch INTEGER NOT NULL, catalog_no INTEGER NOT NULL,
 sealed_ms INTEGER NOT NULL CHECK(sealed_ms>=0),
 PRIMARY KEY(owner_id,installation_id,account_id,epoch,catalog_no),
 FOREIGN KEY(owner_id,installation_id,account_id,epoch,catalog_no) REFERENCES connector_catalog_revision(owner_id,installation_id,account_id,epoch,catalog_no)
) STRICT;
CREATE TABLE tool_exposure_revision (
 owner_id TEXT NOT NULL, scope_kind INTEGER NOT NULL CHECK(scope_kind BETWEEN 0 AND 3), scope_id TEXT NOT NULL,
 installation_id TEXT NOT NULL, account_id TEXT NOT NULL, epoch INTEGER NOT NULL, catalog_no INTEGER NOT NULL, tool_id TEXT NOT NULL,
 version_no INTEGER NOT NULL CHECK(version_no>0), mode TEXT NOT NULL CHECK(mode IN ('off','on_demand','always_exposed')),
 recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,scope_kind,scope_id,installation_id,account_id,epoch,catalog_no,tool_id,version_no),
 FOREIGN KEY(owner_id,installation_id,account_id,epoch,catalog_no,tool_id) REFERENCES connector_tool(owner_id,installation_id,account_id,epoch,catalog_no,tool_id)
) STRICT;
CREATE TABLE skill_selection_revision (
 owner_id TEXT NOT NULL, scope_kind INTEGER NOT NULL CHECK(scope_kind BETWEEN 0 AND 3), scope_id TEXT NOT NULL, installation_id TEXT NOT NULL,
 version_no INTEGER NOT NULL CHECK(version_no>0), revision_no INTEGER NOT NULL, mode TEXT NOT NULL CHECK(mode IN ('off','manual','auto')),
 recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,scope_kind,scope_id,installation_id,version_no),
 FOREIGN KEY(owner_id,installation_id,revision_no) REFERENCES extension_revision(owner_id,installation_id,revision_no)
) STRICT;
CREATE VIEW extension_current_revision AS
 SELECT i.owner_id,i.installation_id,a.revision_no FROM extension_installation i JOIN extension_activation a USING(owner_id,installation_id)
 WHERE i.retired_ms IS NULL AND a.revision_no IS NOT NULL AND a.version_no=(SELECT max(p.version_no) FROM extension_activation p WHERE p.owner_id=a.owner_id AND p.installation_id=a.installation_id);
CREATE TRIGGER extension_installation_birth BEFORE INSERT ON extension_installation
WHEN NEW.retired_ms IS NOT NULL OR NOT EXISTS(SELECT 1 FROM owner_preference_scope s JOIN local_owner l USING(owner_id) WHERE s.owner_id=NEW.owner_id AND s.kind=NEW.scope_kind AND s.id=NEW.scope_id AND s.live=1) OR EXISTS(SELECT 1 FROM extension_installation WHERE owner_id=NEW.owner_id AND installation_id=NEW.installation_id)
BEGIN SELECT RAISE(ABORT,'installation unavailable'); END;
CREATE TRIGGER extension_installation_retire BEFORE UPDATE ON extension_installation
WHEN OLD.retired_ms IS NOT NULL OR NEW.retired_ms IS NULL OR NEW.owner_id<>OLD.owner_id OR NEW.installation_id<>OLD.installation_id OR NEW.scope_kind<>OLD.scope_kind OR NEW.scope_id<>OLD.scope_id OR NEW.kind<>OLD.kind OR NEW.origin_ref<>OLD.origin_ref OR NEW.created_ms<>OLD.created_ms
 OR EXISTS(SELECT 1 FROM connector_account a WHERE a.owner_id=OLD.owner_id AND a.installation_id=OLD.installation_id AND (a.revoked_ms IS NULL OR a.revoked_ms>NEW.retired_ms))
 OR EXISTS(SELECT 1 FROM extension_activation a WHERE a.owner_id=OLD.owner_id AND a.installation_id=OLD.installation_id AND a.recorded_ms>NEW.retired_ms)
 OR EXISTS(SELECT 1 FROM extension_current_revision a WHERE a.owner_id=OLD.owner_id AND a.installation_id=OLD.installation_id)
BEGIN SELECT RAISE(ABORT,'installation retire unavailable'); END;
CREATE TRIGGER extension_installation_no_delete BEFORE DELETE ON extension_installation BEGIN SELECT RAISE(ABORT,'installation retained'); END;
CREATE TRIGGER extension_revision_birth BEFORE INSERT ON extension_revision
WHEN NEW.revision_no<>coalesce((SELECT max(revision_no) FROM extension_revision WHERE owner_id=NEW.owner_id AND installation_id=NEW.installation_id),0)+1 OR NOT EXISTS(SELECT 1 FROM owner_preference_scope s JOIN local_owner l USING(owner_id) WHERE s.owner_id=NEW.owner_id AND s.kind=NEW.scope_kind AND s.id=NEW.scope_id AND s.live=1)
 OR NOT EXISTS(SELECT 1 FROM extension_installation i JOIN cas_ref c ON c.owner_id=i.owner_id AND c.scope_kind=i.scope_kind AND c.scope_id=i.scope_id
 WHERE i.owner_id=NEW.owner_id AND i.installation_id=NEW.installation_id AND i.retired_ms IS NULL AND i.created_ms<=NEW.reviewed_ms AND c.namespace=NEW.namespace AND c.object_id=NEW.manifest_ref AND c.blob_hash=NEW.manifest_hash AND c.created_ms<=NEW.reviewed_ms)
BEGIN SELECT RAISE(ABORT,'extension revision unavailable'); END;
CREATE TRIGGER extension_activation_birth BEFORE INSERT ON extension_activation
WHEN NEW.version_no<>coalesce((SELECT max(version_no) FROM extension_activation WHERE owner_id=NEW.owner_id AND installation_id=NEW.installation_id),0)+1
 OR NOT EXISTS(SELECT 1 FROM extension_installation i JOIN owner_preference_scope s ON s.owner_id=i.owner_id AND s.kind=i.scope_kind AND s.id=i.scope_id WHERE i.owner_id=NEW.owner_id AND i.installation_id=NEW.installation_id AND i.retired_ms IS NULL AND s.live=1 AND i.created_ms<=NEW.recorded_ms)
 OR (NEW.revision_no IS NULL AND NEW.version_no=1)
 OR (NEW.revision_no IS NOT NULL AND NOT EXISTS(SELECT 1 FROM extension_revision r WHERE r.owner_id=NEW.owner_id AND r.installation_id=NEW.installation_id AND r.revision_no=NEW.revision_no AND r.reviewed_ms<=NEW.recorded_ms))
 OR EXISTS(SELECT 1 FROM extension_activation a WHERE a.owner_id=NEW.owner_id AND a.installation_id=NEW.installation_id AND a.version_no=NEW.version_no-1 AND a.recorded_ms>NEW.recorded_ms)
BEGIN SELECT RAISE(ABORT,'activation unavailable'); END;
CREATE TRIGGER connector_account_birth BEFORE INSERT ON connector_account
WHEN NEW.revoked_ms IS NOT NULL OR NEW.epoch<>coalesce((SELECT max(epoch) FROM connector_account WHERE owner_id=NEW.owner_id AND installation_id=NEW.installation_id AND account_id=NEW.account_id),0)+1
 OR EXISTS(SELECT 1 FROM connector_account a WHERE a.owner_id=NEW.owner_id AND a.installation_id=NEW.installation_id AND a.account_id=NEW.account_id AND (a.revoked_ms IS NULL OR a.revoked_ms>NEW.bound_ms))
 OR NOT EXISTS(SELECT 1 FROM extension_current_revision c JOIN extension_installation i USING(owner_id,installation_id) WHERE c.owner_id=NEW.owner_id AND c.installation_id=NEW.installation_id AND i.kind IN ('connector','mcp') AND i.created_ms<=NEW.bound_ms)
BEGIN SELECT RAISE(ABORT,'account binding unavailable'); END;
CREATE TRIGGER connector_account_revoke BEFORE UPDATE ON connector_account
WHEN OLD.revoked_ms IS NOT NULL OR NEW.revoked_ms IS NULL OR NEW.owner_id<>OLD.owner_id OR NEW.installation_id<>OLD.installation_id OR NEW.account_id<>OLD.account_id OR NEW.epoch<>OLD.epoch OR NEW.environment<>OLD.environment OR NEW.credential_ref<>OLD.credential_ref OR NEW.bound_ms<>OLD.bound_ms
 OR EXISTS(SELECT 1 FROM connector_catalog_revision r LEFT JOIN connector_catalog_seal z USING(owner_id,installation_id,account_id,epoch,catalog_no) WHERE r.owner_id=OLD.owner_id AND r.installation_id=OLD.installation_id AND r.account_id=OLD.account_id AND r.epoch=OLD.epoch AND (r.observed_ms>NEW.revoked_ms OR z.sealed_ms>NEW.revoked_ms))
BEGIN SELECT RAISE(ABORT,'account revocation unavailable'); END;
CREATE TRIGGER connector_account_no_delete BEFORE DELETE ON connector_account BEGIN SELECT RAISE(ABORT,'account epoch retained'); END;
CREATE TRIGGER connector_catalog_birth BEFORE INSERT ON connector_catalog_revision
WHEN NEW.catalog_no<>coalesce((SELECT max(catalog_no) FROM connector_catalog_revision WHERE owner_id=NEW.owner_id AND installation_id=NEW.installation_id AND account_id=NEW.account_id AND epoch=NEW.epoch),0)+1
 OR NOT EXISTS(SELECT 1 FROM connector_account a JOIN extension_current_revision c USING(owner_id,installation_id)
 WHERE a.owner_id=NEW.owner_id AND a.installation_id=NEW.installation_id AND a.account_id=NEW.account_id AND a.epoch=NEW.epoch AND a.revoked_ms IS NULL AND a.bound_ms<=NEW.observed_ms AND c.revision_no=NEW.installation_revision)
 OR (NEW.catalog_no>1 AND NOT EXISTS(SELECT 1 FROM connector_catalog_seal s WHERE s.owner_id=NEW.owner_id AND s.installation_id=NEW.installation_id AND s.account_id=NEW.account_id AND s.epoch=NEW.epoch AND s.catalog_no=NEW.catalog_no-1 AND s.sealed_ms<=NEW.observed_ms))
BEGIN SELECT RAISE(ABORT,'catalog revision unavailable'); END;
CREATE TRIGGER connector_tool_birth BEFORE INSERT ON connector_tool
WHEN EXISTS(SELECT 1 FROM connector_catalog_seal WHERE owner_id=NEW.owner_id AND installation_id=NEW.installation_id AND account_id=NEW.account_id AND epoch=NEW.epoch AND catalog_no=NEW.catalog_no)
BEGIN SELECT RAISE(ABORT,'catalog sealed'); END;
CREATE TRIGGER connector_catalog_seal_birth BEFORE INSERT ON connector_catalog_seal
WHEN NOT EXISTS(SELECT 1 FROM connector_catalog_revision c JOIN connector_account a USING(owner_id,installation_id,account_id,epoch)
 WHERE c.owner_id=NEW.owner_id AND c.installation_id=NEW.installation_id AND c.account_id=NEW.account_id AND c.epoch=NEW.epoch AND c.catalog_no=NEW.catalog_no AND a.revoked_ms IS NULL AND c.observed_ms<=NEW.sealed_ms AND NEW.sealed_ms<c.expires_ms)
BEGIN SELECT RAISE(ABORT,'catalog seal unavailable'); END;
CREATE TRIGGER tool_exposure_birth BEFORE INSERT ON tool_exposure_revision
WHEN NOT EXISTS(SELECT 1 FROM owner_preference_scope s JOIN local_owner l USING(owner_id) WHERE s.owner_id=NEW.owner_id AND s.kind=NEW.scope_kind AND s.id=NEW.scope_id AND s.live=1) OR NEW.version_no<>coalesce((SELECT max(version_no) FROM tool_exposure_revision WHERE owner_id=NEW.owner_id AND scope_kind=NEW.scope_kind AND scope_id=NEW.scope_id AND installation_id=NEW.installation_id AND account_id=NEW.account_id AND epoch=NEW.epoch AND catalog_no=NEW.catalog_no AND tool_id=NEW.tool_id),0)+1
 OR NOT EXISTS(SELECT 1 FROM connector_catalog_revision c JOIN connector_catalog_seal z USING(owner_id,installation_id,account_id,epoch,catalog_no)
 JOIN connector_account a USING(owner_id,installation_id,account_id,epoch) JOIN extension_installation i USING(owner_id,installation_id)
 JOIN extension_current_revision x USING(owner_id,installation_id)
 JOIN owner_preference_scope s ON s.owner_id=NEW.owner_id AND s.kind=NEW.scope_kind AND s.id=NEW.scope_id
 WHERE c.owner_id=NEW.owner_id AND c.installation_id=NEW.installation_id AND c.account_id=NEW.account_id AND c.epoch=NEW.epoch AND c.catalog_no=NEW.catalog_no
 AND (i.scope_kind=0 OR (i.scope_kind=1 AND i.scope_id=s.workspace_id) OR (i.scope_kind=2 AND i.scope_id=s.project_id))
 AND z.sealed_ms<=NEW.recorded_ms AND (NEW.mode='off' OR (a.revoked_ms IS NULL AND NEW.recorded_ms<c.expires_ms AND c.installation_revision=x.revision_no AND c.catalog_no=(SELECT max(p.catalog_no) FROM connector_catalog_revision p WHERE p.owner_id=c.owner_id AND p.installation_id=c.installation_id AND p.account_id=c.account_id AND p.epoch=c.epoch))))
BEGIN SELECT RAISE(ABORT,'tool exposure unavailable'); END;
CREATE TRIGGER skill_selection_birth BEFORE INSERT ON skill_selection_revision
WHEN NOT EXISTS(SELECT 1 FROM owner_preference_scope s JOIN local_owner l USING(owner_id) WHERE s.owner_id=NEW.owner_id AND s.kind=NEW.scope_kind AND s.id=NEW.scope_id AND s.live=1) OR NEW.version_no<>coalesce((SELECT max(version_no) FROM skill_selection_revision WHERE owner_id=NEW.owner_id AND scope_kind=NEW.scope_kind AND scope_id=NEW.scope_id AND installation_id=NEW.installation_id),0)+1
 OR NOT EXISTS(SELECT 1 FROM extension_installation i JOIN extension_current_revision c USING(owner_id,installation_id)
 JOIN extension_revision r ON r.owner_id=c.owner_id AND r.installation_id=c.installation_id AND r.revision_no=c.revision_no
 JOIN owner_preference_scope s ON s.owner_id=NEW.owner_id AND s.kind=NEW.scope_kind AND s.id=NEW.scope_id
 WHERE i.owner_id=NEW.owner_id AND i.installation_id=NEW.installation_id AND i.kind='skill' AND c.revision_no=NEW.revision_no AND r.reviewed_ms<=NEW.recorded_ms
 AND (i.scope_kind=0 OR (i.scope_kind=1 AND i.scope_id=s.workspace_id) OR (i.scope_kind=2 AND i.scope_id=s.project_id)))
BEGIN SELECT RAISE(ABORT,'skill selection unavailable'); END;
CREATE TRIGGER extension_revision_duplicate BEFORE INSERT ON extension_revision WHEN EXISTS(SELECT 1 FROM extension_revision t WHERE t.owner_id=NEW.owner_id AND t.installation_id=NEW.installation_id AND t.revision_no=NEW.revision_no) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER extension_revision_no_update BEFORE UPDATE ON extension_revision BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER extension_revision_no_delete BEFORE DELETE ON extension_revision BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER extension_activation_duplicate BEFORE INSERT ON extension_activation WHEN EXISTS(SELECT 1 FROM extension_activation t WHERE t.owner_id=NEW.owner_id AND t.installation_id=NEW.installation_id AND t.version_no=NEW.version_no) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER extension_activation_no_update BEFORE UPDATE ON extension_activation BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER extension_activation_no_delete BEFORE DELETE ON extension_activation BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER connector_catalog_revision_duplicate BEFORE INSERT ON connector_catalog_revision WHEN EXISTS(SELECT 1 FROM connector_catalog_revision t WHERE t.owner_id=NEW.owner_id AND t.installation_id=NEW.installation_id AND t.account_id=NEW.account_id AND t.epoch=NEW.epoch AND t.catalog_no=NEW.catalog_no) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER connector_catalog_revision_no_update BEFORE UPDATE ON connector_catalog_revision BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER connector_catalog_revision_no_delete BEFORE DELETE ON connector_catalog_revision BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER connector_tool_duplicate BEFORE INSERT ON connector_tool WHEN EXISTS(SELECT 1 FROM connector_tool t WHERE t.owner_id=NEW.owner_id AND t.installation_id=NEW.installation_id AND t.account_id=NEW.account_id AND t.epoch=NEW.epoch AND t.catalog_no=NEW.catalog_no AND t.tool_id=NEW.tool_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER connector_tool_no_update BEFORE UPDATE ON connector_tool BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER connector_tool_no_delete BEFORE DELETE ON connector_tool BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER connector_catalog_seal_duplicate BEFORE INSERT ON connector_catalog_seal WHEN EXISTS(SELECT 1 FROM connector_catalog_seal t WHERE t.owner_id=NEW.owner_id AND t.installation_id=NEW.installation_id AND t.account_id=NEW.account_id AND t.epoch=NEW.epoch AND t.catalog_no=NEW.catalog_no) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER connector_catalog_seal_no_update BEFORE UPDATE ON connector_catalog_seal BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER connector_catalog_seal_no_delete BEFORE DELETE ON connector_catalog_seal BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER tool_exposure_revision_duplicate BEFORE INSERT ON tool_exposure_revision WHEN EXISTS(SELECT 1 FROM tool_exposure_revision t WHERE t.owner_id=NEW.owner_id AND t.scope_kind=NEW.scope_kind AND t.scope_id=NEW.scope_id AND t.installation_id=NEW.installation_id AND t.account_id=NEW.account_id AND t.epoch=NEW.epoch AND t.catalog_no=NEW.catalog_no AND t.tool_id=NEW.tool_id AND t.version_no=NEW.version_no) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER tool_exposure_revision_no_update BEFORE UPDATE ON tool_exposure_revision BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER tool_exposure_revision_no_delete BEFORE DELETE ON tool_exposure_revision BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER skill_selection_revision_duplicate BEFORE INSERT ON skill_selection_revision WHEN EXISTS(SELECT 1 FROM skill_selection_revision t WHERE t.owner_id=NEW.owner_id AND t.scope_kind=NEW.scope_kind AND t.scope_id=NEW.scope_id AND t.installation_id=NEW.installation_id AND t.version_no=NEW.version_no) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER skill_selection_revision_no_update BEFORE UPDATE ON skill_selection_revision BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER skill_selection_revision_no_delete BEFORE DELETE ON skill_selection_revision BEGIN SELECT RAISE(ABORT,'record retained'); END;
