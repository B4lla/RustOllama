SELECT a.attachment_id,a.media_kind,a.bytes,a.created_ms,a.revoked_ms,
       a.object_ref,a.content_hash
FROM attachment_record a
JOIN cas_ref r ON r.owner_id=a.owner_id AND r.scope_kind=a.scope_kind AND r.scope_id=a.scope_id
 AND r.namespace=a.namespace AND r.object_id=a.object_ref AND r.blob_hash=a.content_hash
 AND r.deleted_ms IS NULL
JOIN cas_blob b ON b.hash=a.content_hash AND b.bytes=a.bytes
WHERE a.owner_id=?1 AND a.scope_kind=?2 AND a.scope_id=?3 AND a.attachment_id>?4
ORDER BY a.attachment_id LIMIT ?5;
