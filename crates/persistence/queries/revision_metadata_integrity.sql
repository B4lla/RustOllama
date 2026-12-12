SELECT
 (SELECT count(*) FROM model_revision m JOIN cas_ref r ON r.owner_id=m.owner_id AND r.scope_kind=m.scope_kind AND r.scope_id=m.scope_id AND r.namespace=m.namespace AND r.object_id=m.manifest_ref
 WHERE r.created_ms>m.created_ms OR (m.revision_no>1 AND NOT EXISTS(SELECT 1 FROM model_revision p WHERE p.owner_id=m.owner_id AND p.model_id=m.model_id AND p.revision_no=m.revision_no-1)))
 +
 (SELECT count(*) FROM model_tag_revision t WHERE (t.version=1 AND t.model_id IS NULL) OR (t.version>1 AND NOT EXISTS(
 SELECT 1 FROM model_tag_revision p WHERE p.owner_id=t.owner_id AND p.tag=t.tag AND p.version=t.version-1 AND p.recorded_ms<=t.recorded_ms))
 OR (t.model_id IS NOT NULL AND NOT EXISTS(SELECT 1 FROM model_revision m WHERE m.owner_id=t.owner_id AND m.model_id=t.model_id AND m.revision_no=t.revision_no AND m.created_ms<=t.recorded_ms)))
 +
 (SELECT count(*) FROM workspace_revision w JOIN cas_ref r ON r.owner_id=w.owner_id AND r.scope_kind=w.scope_kind AND r.scope_id=w.workspace_id AND r.namespace=w.namespace AND r.object_id=w.manifest_ref
 WHERE r.created_ms>w.created_ms OR (w.seq=1 AND w.epoch>1 AND NOT EXISTS(SELECT 1 FROM workspace_revision p WHERE p.owner_id=w.owner_id AND p.workspace_id=w.workspace_id AND p.epoch=w.epoch-1))
 OR (w.seq>1 AND NOT EXISTS(SELECT 1 FROM workspace_revision p WHERE p.owner_id=w.owner_id AND p.workspace_id=w.workspace_id AND p.revision_id=w.parent_id AND p.epoch=w.epoch AND p.seq=w.seq-1 AND p.created_ms<=w.created_ms)));
