SELECT count(*) FROM connector_call_binding b
 JOIN tool_call_intent i USING(owner_id,call_id)
 JOIN connector_schema_binding p USING(owner_id,installation_id,account_id,epoch,catalog_no,tool_id)
 JOIN connector_tool t USING(owner_id,installation_id,account_id,epoch,catalog_no,tool_id)
 JOIN connector_account a USING(owner_id,installation_id,account_id,epoch)
 JOIN connector_catalog_revision c USING(owner_id,installation_id,account_id,epoch,catalog_no)
 JOIN connector_catalog_seal z USING(owner_id,installation_id,account_id,epoch,catalog_no)
 JOIN extension_activation v ON v.owner_id=b.owner_id AND v.installation_id=b.installation_id AND v.version_no=b.activation_version
 LEFT JOIN tool_exposure_revision e ON e.owner_id=b.owner_id AND e.scope_kind=3 AND e.scope_id=i.session_id AND e.installation_id=b.installation_id AND e.account_id=b.account_id AND e.epoch=b.epoch AND e.catalog_no=b.catalog_no AND e.tool_id=b.tool_id AND e.version_no=b.exposure_version
 WHERE i.account_epoch IS NOT b.epoch OR i.tool_id<>b.tool_id OR i.action<>t.action OR i.schema_hash<>p.schema_hash OR t.schema_hash<>p.schema_hash
 OR a.environment<>b.environment OR v.revision_no IS NOT c.installation_revision OR e.version_no IS NULL OR e.mode='off'
 OR p.created_ms>i.created_ms OR z.sealed_ms>i.created_ms OR v.recorded_ms>i.created_ms OR e.recorded_ms>i.created_ms OR a.bound_ms>i.created_ms OR i.created_ms>=c.expires_ms;
