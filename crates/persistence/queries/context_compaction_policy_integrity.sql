SELECT
 (SELECT count(*) FROM context_compaction_policy p WHERE p.revision_no>1 AND NOT EXISTS(SELECT 1 FROM context_compaction_policy q WHERE q.owner_id=p.owner_id AND q.session_id=p.session_id AND q.revision_no=p.revision_no-1 AND q.created_ms<=p.created_ms))
 +
 (SELECT count(*) FROM context_compaction_attempt x JOIN context_compaction_policy p ON p.owner_id=x.owner_id AND p.session_id=x.session_id AND p.revision_no=x.policy_revision
 JOIN context_revision r ON r.owner_id=x.owner_id AND r.session_id=x.session_id AND r.revision_no=x.before_no
 JOIN context_receipt b ON b.owner_id=x.owner_id AND b.session_id=x.session_id AND b.revision_no=x.before_no
 WHERE x.created_ms<p.created_ms OR x.created_ms<b.sealed_ms OR b.observation<>'measured' OR b.total_tokens<=0
 OR r.model_hash<>p.model_hash OR r.tokenizer_hash<>p.tokenizer_hash OR r.template_tools_hash<>p.template_tools_hash OR p.mode='native'
 OR (x.state='unknown' AND x.updated_ms<x.deadline_ms)
 OR (x.state='failed' AND EXISTS(SELECT 1 FROM context_compaction c WHERE c.owner_id=x.owner_id AND c.idempotency_key=x.attempt_id))
 OR (x.state='succeeded' AND NOT EXISTS(SELECT 1 FROM context_compaction c JOIN context_receipt a ON a.owner_id=c.owner_id AND a.session_id=c.session_id AND a.revision_no=c.after_no
 WHERE c.owner_id=x.owner_id AND c.session_id=x.session_id AND c.idempotency_key=x.attempt_id AND c.kind='compact' AND c.before_no=x.before_no AND c.after_no=x.after_no AND c.review_ref=x.evidence_ref
 AND c.recorded_ms BETWEEN x.created_ms AND x.updated_ms AND a.observation='measured'
 AND b.total_tokens-a.total_tokens >= (b.total_tokens/100)*p.min_reduction_percent+((b.total_tokens%100)*p.min_reduction_percent+99)/100)));
