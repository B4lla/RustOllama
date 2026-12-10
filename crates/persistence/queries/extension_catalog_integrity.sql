SELECT
 (SELECT count(*) FROM extension_installation i LEFT JOIN owner_preference_scope s ON s.owner_id=i.owner_id AND s.kind=i.scope_kind AND s.id=i.scope_id WHERE s.id IS NULL)
 +
 (SELECT count(*) FROM extension_revision r JOIN extension_installation i USING(owner_id,installation_id) WHERE r.reviewed_ms<i.created_ms OR (r.revision_no>1 AND NOT EXISTS(SELECT 1 FROM extension_revision p WHERE p.owner_id=r.owner_id AND p.installation_id=r.installation_id AND p.revision_no=r.revision_no-1)))
 +
 (SELECT count(*) FROM extension_activation a JOIN extension_installation i USING(owner_id,installation_id) WHERE a.recorded_ms<i.created_ms OR (a.version_no=1 AND a.revision_no IS NULL)
 OR (a.version_no>1 AND NOT EXISTS(SELECT 1 FROM extension_activation p WHERE p.owner_id=a.owner_id AND p.installation_id=a.installation_id AND p.version_no=a.version_no-1 AND p.recorded_ms<=a.recorded_ms))
 OR (a.revision_no IS NOT NULL AND NOT EXISTS(SELECT 1 FROM extension_revision r WHERE r.owner_id=a.owner_id AND r.installation_id=a.installation_id AND r.revision_no=a.revision_no AND r.reviewed_ms<=a.recorded_ms)))
 +
 (SELECT count(*) FROM connector_account a LEFT JOIN extension_installation i USING(owner_id,installation_id) WHERE i.installation_id IS NULL OR i.kind NOT IN ('connector','mcp') OR a.bound_ms<i.created_ms
 OR (i.retired_ms IS NOT NULL AND (a.revoked_ms IS NULL OR a.revoked_ms>i.retired_ms))
 OR (a.epoch>1 AND NOT EXISTS(SELECT 1 FROM connector_account p WHERE p.owner_id=a.owner_id AND p.installation_id=a.installation_id AND p.account_id=a.account_id AND p.epoch=a.epoch-1 AND p.revoked_ms<=a.bound_ms)))
 +
 (SELECT count(*) FROM connector_catalog_revision c JOIN connector_account a USING(owner_id,installation_id,account_id,epoch)
 WHERE c.observed_ms<a.bound_ms OR (a.revoked_ms IS NOT NULL AND c.observed_ms>a.revoked_ms) OR (c.catalog_no>1 AND NOT EXISTS(SELECT 1 FROM connector_catalog_seal p WHERE p.owner_id=c.owner_id AND p.installation_id=c.installation_id AND p.account_id=c.account_id AND p.epoch=c.epoch AND p.catalog_no=c.catalog_no-1 AND p.sealed_ms<=c.observed_ms)))
 +
 (SELECT count(*) FROM connector_catalog_seal s JOIN connector_catalog_revision c USING(owner_id,installation_id,account_id,epoch,catalog_no) WHERE s.sealed_ms<c.observed_ms OR s.sealed_ms>=c.expires_ms)
 +
 (SELECT count(*) FROM tool_exposure_revision e LEFT JOIN owner_preference_scope s ON s.owner_id=e.owner_id AND s.kind=e.scope_kind AND s.id=e.scope_id LEFT JOIN connector_catalog_seal z USING(owner_id,installation_id,account_id,epoch,catalog_no)
 WHERE s.id IS NULL OR z.sealed_ms IS NULL OR z.sealed_ms>e.recorded_ms OR (e.version_no>1 AND NOT EXISTS(SELECT 1 FROM tool_exposure_revision p WHERE p.owner_id=e.owner_id AND p.scope_kind=e.scope_kind AND p.scope_id=e.scope_id AND p.installation_id=e.installation_id AND p.account_id=e.account_id AND p.epoch=e.epoch AND p.catalog_no=e.catalog_no AND p.tool_id=e.tool_id AND p.version_no=e.version_no-1)))
 +
 (SELECT count(*) FROM skill_selection_revision e LEFT JOIN owner_preference_scope s ON s.owner_id=e.owner_id AND s.kind=e.scope_kind AND s.id=e.scope_id JOIN extension_revision r USING(owner_id,installation_id,revision_no) JOIN extension_installation i USING(owner_id,installation_id)
 WHERE s.id IS NULL OR i.kind<>'skill' OR e.recorded_ms<r.reviewed_ms OR (e.version_no>1 AND NOT EXISTS(SELECT 1 FROM skill_selection_revision p WHERE p.owner_id=e.owner_id AND p.scope_kind=e.scope_kind AND p.scope_id=e.scope_id AND p.installation_id=e.installation_id AND p.version_no=e.version_no-1)));
