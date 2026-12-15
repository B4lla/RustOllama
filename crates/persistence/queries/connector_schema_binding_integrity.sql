SELECT count(*) FROM connector_schema_binding s
 LEFT JOIN connector_tool t USING(owner_id,installation_id,account_id,epoch,catalog_no,tool_id)
 LEFT JOIN connector_catalog_seal z USING(owner_id,installation_id,account_id,epoch,catalog_no)
 LEFT JOIN connector_catalog_revision c USING(owner_id,installation_id,account_id,epoch,catalog_no)
 LEFT JOIN cas_ref r ON r.owner_id=s.owner_id AND r.scope_kind=s.scope_kind AND r.scope_id=s.scope_id AND r.namespace=s.namespace AND r.object_id=s.object_ref
 LEFT JOIN cas_blob b ON b.hash=s.schema_hash
 WHERE t.tool_id IS NULL OR t.schema_hash<>s.schema_hash OR z.sealed_ms IS NULL OR z.sealed_ms>s.created_ms OR c.expires_ms<=s.created_ms
 OR r.object_id IS NULL OR r.blob_hash IS NOT s.schema_hash OR r.deleted_ms IS NOT NULL OR r.created_ms>s.created_ms OR b.hash IS NULL OR b.bytes<>s.bytes;
