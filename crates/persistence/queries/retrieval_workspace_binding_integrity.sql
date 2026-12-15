SELECT count(*) FROM retrieval_workspace_binding b
LEFT JOIN retrieval_source_revision r ON r.owner_id=b.owner_id AND r.scope_kind=b.scope_kind AND r.scope_id=b.scope_id AND r.source_id=b.source_id AND r.revision_no=b.revision_no
LEFT JOIN retrieval_source_seal z ON z.owner_id=b.owner_id AND z.scope_kind=b.scope_kind AND z.scope_id=b.scope_id AND z.source_id=b.source_id AND z.revision_no=b.revision_no
LEFT JOIN workspace_revision w ON w.owner_id=b.owner_id AND w.workspace_id=b.workspace_id AND w.revision_id=b.workspace_revision_id
WHERE r.owner_id IS NULL OR z.owner_id IS NULL OR w.owner_id IS NULL
 OR w.manifest_hash<>r.workspace_revision_hash OR w.created_ms>r.created_ms;
