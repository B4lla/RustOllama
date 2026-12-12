SELECT
 (SELECT count(*) FROM attachment_record a JOIN cas_blob b ON b.hash=a.content_hash WHERE a.bytes<>b.bytes)
 +
 (SELECT count(*) FROM retrieval_source_revision r JOIN attachment_record a USING(owner_id,scope_kind,scope_id,attachment_id) JOIN cas_blob b ON b.hash=r.source_hash
 LEFT JOIN attachment_derivative d ON d.owner_id=r.owner_id AND d.scope_kind=r.scope_kind AND d.scope_id=r.scope_id AND d.attachment_id=r.attachment_id AND d.derivative_id=r.derivative_id
 WHERE r.bytes<>b.bytes OR r.created_ms<a.created_ms OR (a.revoked_ms IS NOT NULL AND r.created_ms>a.revoked_ms)
 OR NOT ((r.derivative_id IS NULL AND r.source_hash=a.content_hash AND a.media_kind IN ('text','code','log')) OR (d.kind IN ('extracted_text','ocr','caption') AND d.content_hash=r.source_hash AND d.created_ms<=r.created_ms))
 OR (r.revision_no>1 AND NOT EXISTS(SELECT 1 FROM retrieval_source_seal p WHERE p.owner_id=r.owner_id AND p.scope_kind=r.scope_kind AND p.scope_id=r.scope_id AND p.source_id=r.source_id AND p.revision_no=r.revision_no-1 AND p.sealed_ms<=r.created_ms)))
 +
 (SELECT count(*) FROM retrieval_chunk c JOIN retrieval_source_revision r USING(owner_id,scope_kind,scope_id,source_id,revision_no)
 WHERE c.end_byte>r.bytes OR (c.ordinal>1 AND NOT EXISTS(SELECT 1 FROM retrieval_chunk p WHERE p.owner_id=c.owner_id AND p.scope_kind=c.scope_kind AND p.scope_id=c.scope_id AND p.source_id=c.source_id AND p.revision_no=c.revision_no AND p.ordinal=c.ordinal-1 AND p.end_byte<=c.start_byte AND p.end_line<=c.start_line)))
 +
 (SELECT count(*) FROM retrieval_source_seal z JOIN retrieval_source_revision r USING(owner_id,scope_kind,scope_id,source_id,revision_no)
 WHERE z.sealed_ms<r.created_ms OR z.chunk_count<>(SELECT count(*) FROM retrieval_chunk c WHERE c.owner_id=z.owner_id AND c.scope_kind=z.scope_kind AND c.scope_id=z.scope_id AND c.source_id=z.source_id AND c.revision_no=z.revision_no) OR (r.bytes>0 AND z.chunk_count=0));
