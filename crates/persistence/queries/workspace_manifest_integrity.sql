SELECT
 (SELECT count(*) FROM workspace_manifest_binding b JOIN workspace_revision w USING(owner_id,workspace_id,revision_id)
 JOIN project_root_revision r ON r.owner_id=b.owner_id AND r.project_id=b.project_id AND r.root_id=b.root_id AND r.revision_no=b.root_revision
 JOIN owner_project p ON p.owner_id=b.owner_id AND p.project_id=b.project_id
 WHERE p.workspace_id<>b.workspace_id OR b.recorded_ms<>w.created_ms OR r.recorded_ms>b.recorded_ms OR r.retired<>0
 OR b.file_count<>(SELECT count(*) FROM workspace_manifest_file f WHERE f.owner_id=b.owner_id AND f.workspace_id=b.workspace_id AND f.revision_id=b.revision_id)
 OR b.total_bytes<>coalesce((SELECT sum(f.bytes) FROM workspace_manifest_file f WHERE f.owner_id=b.owner_id AND f.workspace_id=b.workspace_id AND f.revision_id=b.revision_id),0))
 + (SELECT count(*) FROM workspace_manifest_file f JOIN cas_blob b ON b.hash=f.file_hash
 JOIN workspace_revision w USING(owner_id,workspace_id,revision_id)
 JOIN cas_ref c ON c.owner_id=f.owner_id AND c.scope_kind=1 AND c.scope_id=f.workspace_id AND c.namespace='artifact' AND c.object_id=f.file_ref AND c.blob_hash=f.file_hash
 WHERE f.bytes<>b.bytes OR c.created_ms>w.created_ms OR c.deleted_ms IS NOT NULL OR f.folded_path<>lower(f.logical_path)
 OR f.ordinal<>(SELECT count(*) FROM workspace_manifest_file x WHERE x.owner_id=f.owner_id AND x.workspace_id=f.workspace_id AND x.revision_id=f.revision_id AND x.logical_path<=f.logical_path));
