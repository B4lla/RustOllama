SELECT count(*) FROM context_attachment_binding b
LEFT JOIN context_item i ON i.owner_id=b.owner_id AND i.session_id=b.session_id AND i.item_id=b.item_id
LEFT JOIN retrieval_workspace_binding w ON w.owner_id=b.owner_id AND w.scope_kind=b.scope_kind AND w.scope_id=b.session_id AND w.source_id=b.source_id AND w.revision_no=b.source_revision
LEFT JOIN retrieval_chunk c ON c.owner_id=b.owner_id AND c.scope_kind=b.scope_kind AND c.scope_id=b.session_id AND c.source_id=b.source_id AND c.revision_no=b.source_revision AND c.ordinal=b.ordinal
LEFT JOIN retrieval_source_seal z ON z.owner_id=b.owner_id AND z.scope_kind=b.scope_kind AND z.scope_id=b.session_id AND z.source_id=b.source_id AND z.revision_no=b.source_revision
WHERE i.owner_id IS NULL OR w.owner_id IS NULL OR c.owner_id IS NULL OR z.owner_id IS NULL
 OR b.scope_kind<>3 OR i.category<>'attachment' OR i.confidentiality<>'local_only' OR i.origin_ref<>b.source_id
 OR i.content_hash<>c.chunk_hash OR i.bytes<>c.end_byte-c.start_byte OR z.sealed_ms>i.created_ms;
