-- These are diagnostic candidates, not an export allowlist or permissions.
SELECT r.owner_id, s.live, r.deleted_ms,
       CASE
         WHEN r.namespace != 'attachment' THEN 1
         WHEN EXISTS (
           SELECT 1 FROM attachment_record a
           WHERE a.owner_id=r.owner_id AND a.scope_kind=r.scope_kind AND a.scope_id=r.scope_id
             AND a.object_ref=r.object_id AND a.content_hash=r.blob_hash AND a.revoked_ms IS NULL
         ) OR EXISTS (
           SELECT 1 FROM attachment_derivative d
             JOIN attachment_record a USING(owner_id, scope_kind, scope_id, attachment_id)
           WHERE d.owner_id=r.owner_id AND d.scope_kind=r.scope_kind AND d.scope_id=r.scope_id
             AND d.object_ref=r.object_id AND d.content_hash=r.blob_hash AND a.revoked_ms IS NULL
         ) THEN 1
         ELSE 0
       END AS available,
       r.blob_hash, b.bytes
  FROM cas_ref r
  LEFT JOIN cas_blob b ON b.hash=r.blob_hash
  LEFT JOIN owner_preference_scope s
    ON s.owner_id=r.owner_id AND s.kind=r.scope_kind AND s.id=r.scope_id
 ORDER BY r.owner_id,r.scope_kind,r.scope_id,r.namespace,r.object_id
 LIMIT ?
