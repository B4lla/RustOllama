SELECT
 (SELECT count(*) FROM cas_quota_revision q WHERE q.revision_no>1 AND NOT EXISTS(SELECT 1 FROM cas_quota_revision p WHERE p.owner_id=q.owner_id AND p.scope_kind=q.scope_kind AND p.scope_id=q.scope_id AND p.revision_no=q.revision_no-1 AND p.recorded_ms<=q.recorded_ms))
 + (SELECT count(*) FROM cas_retirement_receipt e JOIN cas_ref r USING(owner_id,scope_kind,scope_id,namespace,object_id) WHERE r.deleted_ms IS NULL OR r.deleted_ms<>e.retired_ms OR r.created_ms<>e.created_ms OR r.blob_hash IS NOT NULL)
 + (SELECT count(*) FROM cas_orphan_sweep s JOIN cas_orphan_mark m USING(owner_id,mark_id) WHERE s.recorded_ms<m.eligible_ms)
 + (SELECT count(*) FROM cas_orphan_end e JOIN cas_orphan_mark m USING(owner_id,mark_id) LEFT JOIN cas_orphan_sweep s USING(owner_id,mark_id)
 WHERE e.recorded_ms<m.marked_ms OR (e.outcome='cancelled' AND s.mark_id IS NOT NULL) OR (e.outcome<>'cancelled' AND (s.mark_id IS NULL OR e.recorded_ms<s.recorded_ms)))
 + (SELECT count(*) FROM cas_orphan_pending m JOIN cas_blob b ON b.hash=m.hash);
