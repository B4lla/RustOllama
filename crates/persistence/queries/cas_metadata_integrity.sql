SELECT
 (SELECT count(*) FROM cas_ref r LEFT JOIN owner_preference_scope s ON s.owner_id=r.owner_id AND s.kind=r.scope_kind AND s.id=r.scope_id
 WHERE s.id IS NULL OR NOT EXISTS(SELECT 1 FROM local_owner l WHERE l.owner_id=r.owner_id)
 OR (r.deleted_ms IS NULL AND NOT EXISTS(SELECT 1 FROM cas_blob b WHERE b.hash=r.blob_hash AND b.committed_ms<=r.created_ms)))
 +
 (SELECT count(*) FROM cas_lease l JOIN cas_ref r USING(owner_id,scope_kind,scope_id,namespace,object_id)
 WHERE l.acquired_ms<r.created_ms OR (r.deleted_ms IS NOT NULL AND (l.released_ms IS NULL OR l.released_ms>r.deleted_ms)));
