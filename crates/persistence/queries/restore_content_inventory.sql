-- Keep both the CAS tombstone and the attachment revocation: one does
-- not imply the other. The scope may have been retired independently.
WITH content AS (
    SELECT r.owner_id, r.scope_kind, r.scope_id, r.namespace, r.object_id,
           r.created_ms, r.deleted_ms AS terminal_ms, r.blob_hash AS hash,
           b.bytes, r.pinned, '' AS related_ref, '' AS media_kind
      FROM cas_ref r LEFT JOIN cas_blob b ON b.hash = r.blob_hash
    UNION ALL
    SELECT owner_id, scope_kind, scope_id, 'attachment-record', attachment_id,
           created_ms, revoked_ms, content_hash, bytes, 0, object_ref, media_kind
      FROM attachment_record
)
SELECT c.*, s.live AS scope_live
  FROM content c
  LEFT JOIN owner_preference_scope s
    ON s.owner_id=c.owner_id AND s.kind=c.scope_kind AND s.id=c.scope_id
 ORDER BY c.owner_id, c.scope_kind, c.scope_id, c.namespace, c.object_id
 LIMIT ?
