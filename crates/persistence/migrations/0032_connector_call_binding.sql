-- Exact connector identity for an offline reviewed call. No credential,
-- authenticated actor or external execution capability is issued here.
CREATE TABLE connector_call_binding (
 owner_id TEXT NOT NULL, call_id TEXT NOT NULL,
 installation_id TEXT NOT NULL, account_id TEXT NOT NULL, epoch INTEGER NOT NULL,
 catalog_no INTEGER NOT NULL, tool_id TEXT NOT NULL,
 activation_version INTEGER NOT NULL, exposure_version INTEGER NOT NULL,
 environment TEXT NOT NULL CHECK(environment IN ('development','test','production')),
 profile INTEGER NOT NULL CHECK(profile=1),
 PRIMARY KEY(owner_id,call_id),
 FOREIGN KEY(owner_id,call_id) REFERENCES tool_call_intent(owner_id,call_id),
 FOREIGN KEY(owner_id,installation_id,account_id,epoch,catalog_no,tool_id)
 REFERENCES connector_schema_binding(owner_id,installation_id,account_id,epoch,catalog_no,tool_id),
 FOREIGN KEY(owner_id,installation_id,activation_version) REFERENCES extension_activation(owner_id,installation_id,version_no)
) STRICT;
-- Current exact exposure only. Temporal checks at the consuming transaction.
CREATE VIEW connector_call_current AS
 SELECT i.owner_id,i.call_id,i.session_id,b.installation_id,b.account_id,b.epoch,b.catalog_no,b.tool_id,
 b.activation_version,b.exposure_version,b.environment,b.profile,
 c.expires_ms,z.sealed_ms,a.bound_ms,v.recorded_ms AS activation_ms,e.recorded_ms AS exposure_ms,
 p.created_ms AS schema_ms,p.scope_kind,p.scope_id,p.object_ref,p.bytes,p.schema_hash
 FROM connector_call_binding b JOIN tool_call_intent i USING(owner_id,call_id)
 JOIN connector_schema_binding p USING(owner_id,installation_id,account_id,epoch,catalog_no,tool_id)
 JOIN connector_tool t USING(owner_id,installation_id,account_id,epoch,catalog_no,tool_id)
 JOIN connector_catalog_revision c USING(owner_id,installation_id,account_id,epoch,catalog_no)
 JOIN connector_catalog_seal z USING(owner_id,installation_id,account_id,epoch,catalog_no)
 JOIN connector_account a USING(owner_id,installation_id,account_id,epoch)
 JOIN extension_installation x USING(owner_id,installation_id)
 JOIN extension_activation v ON v.owner_id=x.owner_id AND v.installation_id=x.installation_id AND v.version_no=b.activation_version
 JOIN owner_preference_scope source ON source.owner_id=x.owner_id AND source.kind=x.scope_kind AND source.id=x.scope_id
 JOIN owner_preference_scope target ON target.owner_id=i.owner_id AND target.kind=3 AND target.id=i.session_id
 JOIN tool_exposure_revision e ON e.owner_id=b.owner_id AND e.scope_kind=3 AND e.scope_id=i.session_id
 AND e.installation_id=b.installation_id AND e.account_id=b.account_id AND e.epoch=b.epoch AND e.catalog_no=b.catalog_no AND e.tool_id=b.tool_id AND e.version_no=b.exposure_version
 JOIN cas_ref r ON r.owner_id=p.owner_id AND r.scope_kind=p.scope_kind AND r.scope_id=p.scope_id AND r.namespace=p.namespace AND r.object_id=p.object_ref AND r.blob_hash=p.schema_hash
 WHERE i.account_epoch=b.epoch AND i.tool_id=b.tool_id AND i.action=t.action AND i.schema_hash=t.schema_hash AND t.schema_hash=p.schema_hash
 AND a.environment=b.environment AND a.revoked_ms IS NULL AND x.retired_ms IS NULL AND r.deleted_ms IS NULL
 AND source.live=1 AND target.live=1 AND (x.scope_kind=0 OR (x.scope_kind=1 AND x.scope_id=target.workspace_id) OR (x.scope_kind=2 AND x.scope_id=target.project_id))
 AND v.revision_no=c.installation_revision AND v.version_no=(SELECT max(q.version_no) FROM extension_activation q WHERE q.owner_id=v.owner_id AND q.installation_id=v.installation_id)
 AND c.catalog_no=(SELECT max(q.catalog_no) FROM connector_catalog_revision q WHERE q.owner_id=c.owner_id AND q.installation_id=c.installation_id AND q.account_id=c.account_id AND q.epoch=c.epoch)
 AND e.mode IN ('on_demand','always_exposed') AND e.version_no=(SELECT max(q.version_no) FROM tool_exposure_revision q WHERE q.owner_id=e.owner_id AND q.scope_kind=e.scope_kind AND q.scope_id=e.scope_id AND q.installation_id=e.installation_id AND q.account_id=e.account_id AND q.epoch=e.epoch AND q.catalog_no=e.catalog_no AND q.tool_id=e.tool_id);
CREATE TRIGGER connector_call_binding_birth AFTER INSERT ON connector_call_binding
WHEN NOT EXISTS(SELECT 1 FROM connector_call_current c JOIN tool_call_intent i USING(owner_id,call_id) JOIN tool_call_status s USING(owner_id,call_id)
 WHERE c.owner_id=NEW.owner_id AND c.call_id=NEW.call_id AND s.state='pending'
 AND c.bound_ms<=i.created_ms AND c.sealed_ms<=i.created_ms AND c.activation_ms<=i.created_ms AND c.exposure_ms<=i.created_ms AND c.schema_ms<=i.created_ms AND i.created_ms<c.expires_ms)
 OR EXISTS(SELECT 1 FROM tool_approval a WHERE a.owner_id=NEW.owner_id AND a.call_id=NEW.call_id)
BEGIN SELECT RAISE(ABORT,'connector call binding unavailable'); END;
CREATE TRIGGER connector_call_binding_no_update BEFORE UPDATE ON connector_call_binding BEGIN SELECT RAISE(ABORT,'connector call immutable'); END;
CREATE TRIGGER connector_call_binding_no_delete BEFORE DELETE ON connector_call_binding BEGIN SELECT RAISE(ABORT,'connector call retained'); END;
-- Historical approvals remain readable. New connector dispatch declarations
-- require exact current binding, never a bare account epoch.
CREATE TRIGGER connector_call_dispatch_guard BEFORE INSERT ON tool_call_event
WHEN NEW.state='dispatch_intent' AND EXISTS(SELECT 1 FROM tool_call_intent i WHERE i.owner_id=NEW.owner_id AND i.call_id=NEW.call_id AND i.account_epoch IS NOT NULL)
 AND NOT EXISTS(SELECT 1 FROM connector_call_current c WHERE c.owner_id=NEW.owner_id AND c.call_id=NEW.call_id
 AND c.bound_ms<=NEW.recorded_ms AND c.sealed_ms<=NEW.recorded_ms AND c.activation_ms<=NEW.recorded_ms AND c.exposure_ms<=NEW.recorded_ms AND c.schema_ms<=NEW.recorded_ms AND NEW.recorded_ms<c.expires_ms)
BEGIN SELECT RAISE(ABORT,'connector dispatch binding unavailable'); END;
