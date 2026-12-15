SELECT
 (SELECT count(*) FROM delegated_input_receipt i JOIN delegated_attempt a USING(owner_id,run_id,task_id)
  WHERE i.recorded_ms<>a.reserved_ms OR NOT EXISTS(SELECT 1 FROM delegated_event e WHERE e.owner_id=i.owner_id AND e.run_id=i.run_id AND e.task_id=i.task_id AND e.seq=1 AND e.state='reserved' AND e.recorded_ms=i.recorded_ms)
  OR i.source_count<>(SELECT count(*) FROM delegated_dependency d WHERE d.owner_id=i.owner_id AND d.run_id=i.run_id AND d.task_id=i.task_id)
  OR i.total_bytes<>coalesce((SELECT sum(b.bytes) FROM delegated_dependency d JOIN delegated_result x ON x.owner_id=d.owner_id AND x.run_id=d.run_id AND x.task_id=d.depends_on JOIN cas_blob b ON b.hash=x.result_hash WHERE d.owner_id=i.owner_id AND d.run_id=i.run_id AND d.task_id=i.task_id),0)
  OR i.reported_tokens<>coalesce((SELECT sum(x.tokens) FROM delegated_dependency d JOIN delegated_result x ON x.owner_id=d.owner_id AND x.run_id=d.run_id AND x.task_id=d.depends_on WHERE d.owner_id=i.owner_id AND d.run_id=i.run_id AND d.task_id=i.task_id),0))
 +
 (SELECT count(*) FROM context_delegated_binding l JOIN context_item i USING(owner_id,session_id,item_id) JOIN delegated_result x USING(owner_id,run_id,task_id)
 WHERE x.session_id<>l.session_id OR x.result_ref<>i.content_ref OR x.result_hash<>i.content_hash OR i.origin_ref<>l.task_id OR i.category<>'tool_result' OR i.confidentiality<>'local_only' OR i.critical<>0 OR i.created_ms<>l.recorded_ms
 OR NOT EXISTS(SELECT 1 FROM delegated_event e WHERE e.owner_id=l.owner_id AND e.run_id=l.run_id AND e.task_id=l.task_id AND e.state='accepted' AND e.recorded_ms<=l.recorded_ms));
