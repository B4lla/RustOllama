SELECT
 (SELECT count(*) FROM context_revision r WHERE r.parent_no IS NOT NULL AND NOT EXISTS(SELECT 1 FROM context_receipt p WHERE p.owner_id=r.owner_id AND p.session_id=r.session_id AND p.revision_no=r.parent_no AND p.sealed_ms<=r.created_ms))
 +
 (SELECT count(*) FROM context_item i JOIN cas_blob b ON b.hash=i.content_hash WHERE i.bytes<>b.bytes)
 +
 (SELECT count(*) FROM context_summary_source s JOIN context_item a ON a.owner_id=s.owner_id AND a.session_id=s.session_id AND a.item_id=s.summary_id JOIN context_item b ON b.owner_id=s.owner_id AND b.session_id=s.session_id AND b.item_id=s.source_id
 WHERE a.category<>'summary' OR b.category<>'history' OR b.critical<>0 OR b.created_ms>a.created_ms OR (b.confidentiality='local_only' AND a.confidentiality<>'local_only') OR (s.ordinal>1 AND NOT EXISTS(SELECT 1 FROM context_summary_source p WHERE p.owner_id=s.owner_id AND p.session_id=s.session_id AND p.summary_id=s.summary_id AND p.ordinal=s.ordinal-1)))
 +
 (SELECT count(*) FROM context_revision_item m JOIN context_item i USING(owner_id,session_id,item_id) JOIN context_revision r USING(owner_id,session_id,revision_no)
 WHERE i.created_ms>r.created_ms OR (i.category='summary' AND NOT EXISTS(SELECT 1 FROM context_summary_source s WHERE s.owner_id=i.owner_id AND s.session_id=i.session_id AND s.summary_id=i.item_id))
 OR (m.ordinal>1 AND NOT EXISTS(SELECT 1 FROM context_revision_item p WHERE p.owner_id=m.owner_id AND p.session_id=m.session_id AND p.revision_no=m.revision_no AND p.ordinal=m.ordinal-1)))
 +
 (SELECT count(*) FROM context_receipt c JOIN context_revision r USING(owner_id,session_id,revision_no) WHERE c.sealed_ms<r.created_ms)
 +
 (SELECT count(*) FROM context_compaction c JOIN context_receipt b ON b.owner_id=c.owner_id AND b.session_id=c.session_id AND b.revision_no=c.before_no
 JOIN context_receipt a ON a.owner_id=c.owner_id AND a.session_id=c.session_id AND a.revision_no=c.after_no JOIN context_revision r ON r.owner_id=a.owner_id AND r.session_id=a.session_id AND r.revision_no=a.revision_no
 WHERE b.observation<>'measured' OR a.observation<>'measured' OR a.sealed_ms>c.recorded_ms OR a.total_tokens>r.window_tokens-r.output_reserve-r.margin OR (c.kind='compact' AND a.total_tokens>=b.total_tokens));
