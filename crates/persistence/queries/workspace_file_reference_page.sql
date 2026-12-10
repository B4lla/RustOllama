SELECT f.ordinal,f.logical_path,f.file_ref,f.file_hash,f.bytes,f.executable
FROM workspace_manifest_file f
JOIN cas_ref r ON r.owner_id=f.owner_id AND r.scope_kind=f.scope_kind AND r.scope_id=f.workspace_id
 AND r.namespace=f.namespace AND r.object_id=f.file_ref AND r.blob_hash=f.file_hash
 AND r.deleted_ms IS NULL
JOIN cas_blob b ON b.hash=f.file_hash AND b.bytes=f.bytes
WHERE f.owner_id=?1 AND f.workspace_id=?2 AND f.revision_id=?3 AND f.ordinal>?4
ORDER BY f.ordinal LIMIT ?5;
