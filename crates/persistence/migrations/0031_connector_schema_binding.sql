-- Physical immutable schema binding. Legacy catalog metadata remains readable.
CREATE TABLE connector_schema_binding (
 owner_id TEXT NOT NULL, installation_id TEXT NOT NULL, account_id TEXT NOT NULL, epoch INTEGER NOT NULL, catalog_no INTEGER NOT NULL, tool_id TEXT NOT NULL,
 scope_kind INTEGER NOT NULL CHECK(scope_kind BETWEEN 0 AND 2), scope_id TEXT NOT NULL,
 namespace TEXT NOT NULL DEFAULT 'artifact' CHECK(namespace='artifact'),
 object_ref TEXT NOT NULL, schema_hash BLOB NOT NULL CHECK(length(schema_hash)=32),
 bytes INTEGER NOT NULL CHECK(bytes BETWEEN 1 AND 65536), created_ms INTEGER NOT NULL CHECK(created_ms>=0),
 PRIMARY KEY(owner_id,installation_id,account_id,epoch,catalog_no,tool_id),
 UNIQUE(owner_id,scope_kind,scope_id,namespace,object_ref),
 FOREIGN KEY(owner_id,installation_id,account_id,epoch,catalog_no,tool_id) REFERENCES connector_tool(owner_id,installation_id,account_id,epoch,catalog_no,tool_id),
 FOREIGN KEY(owner_id,installation_id,scope_kind,scope_id) REFERENCES extension_installation(owner_id,installation_id,scope_kind,scope_id),
 FOREIGN KEY(owner_id,scope_kind,scope_id,namespace,object_ref,schema_hash) REFERENCES cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash)
) STRICT;
CREATE TRIGGER connector_schema_binding_birth BEFORE INSERT ON connector_schema_binding
WHEN NOT EXISTS(
 SELECT 1 FROM connector_tool t JOIN connector_catalog_revision c USING(owner_id,installation_id,account_id,epoch,catalog_no)
 JOIN connector_catalog_seal z USING(owner_id,installation_id,account_id,epoch,catalog_no)
 JOIN connector_account a USING(owner_id,installation_id,account_id,epoch)
 JOIN extension_current_revision x USING(owner_id,installation_id)
 JOIN extension_activation v ON v.owner_id=x.owner_id AND v.installation_id=x.installation_id AND v.version_no=(SELECT max(p.version_no) FROM extension_activation p WHERE p.owner_id=x.owner_id AND p.installation_id=x.installation_id)
 JOIN extension_installation i USING(owner_id,installation_id)
 JOIN owner_preference_scope s ON s.owner_id=i.owner_id AND s.kind=i.scope_kind AND s.id=i.scope_id
 JOIN cas_ref r ON r.owner_id=i.owner_id AND r.scope_kind=i.scope_kind AND r.scope_id=i.scope_id
 JOIN cas_blob b ON b.hash=r.blob_hash
 WHERE t.owner_id=NEW.owner_id AND t.installation_id=NEW.installation_id AND t.account_id=NEW.account_id AND t.epoch=NEW.epoch AND t.catalog_no=NEW.catalog_no AND t.tool_id=NEW.tool_id
 AND t.schema_hash=NEW.schema_hash AND v.recorded_ms<=NEW.created_ms AND c.installation_revision=x.revision_no AND s.live=1 AND a.revoked_ms IS NULL AND a.bound_ms<=NEW.created_ms
 AND z.sealed_ms<=NEW.created_ms AND c.expires_ms>NEW.created_ms
 AND c.catalog_no=(SELECT max(p.catalog_no) FROM connector_catalog_revision p WHERE p.owner_id=c.owner_id AND p.installation_id=c.installation_id AND p.account_id=c.account_id AND p.epoch=c.epoch)
 AND r.namespace=NEW.namespace AND r.object_id=NEW.object_ref AND r.blob_hash=NEW.schema_hash AND r.deleted_ms IS NULL AND r.created_ms<=NEW.created_ms AND b.bytes=NEW.bytes)
BEGIN SELECT RAISE(ABORT,'schema binding unavailable'); END;
CREATE TRIGGER connector_schema_binding_no_update BEFORE UPDATE ON connector_schema_binding BEGIN SELECT RAISE(ABORT,'schema binding immutable'); END;
CREATE TRIGGER connector_schema_binding_no_delete BEFORE DELETE ON connector_schema_binding BEGIN SELECT RAISE(ABORT,'schema binding retained'); END;

CREATE TRIGGER connector_schema_binding_ref_retained BEFORE UPDATE OF deleted_ms ON cas_ref
WHEN NEW.deleted_ms IS NOT NULL AND EXISTS(SELECT 1 FROM connector_schema_binding s WHERE s.owner_id=OLD.owner_id AND s.scope_kind=OLD.scope_kind AND s.scope_id=OLD.scope_id AND s.namespace=OLD.namespace AND s.object_ref=OLD.object_id)
BEGIN SELECT RAISE(ABORT,'schema reference retained'); END;
