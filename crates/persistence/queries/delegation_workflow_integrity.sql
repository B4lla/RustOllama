SELECT
 (SELECT count(*) FROM delegated_question_gate g JOIN question_request q USING(owner_id,question_id)
 JOIN delegation_budget b ON b.owner_id=g.owner_id AND b.run_id=g.run_id
 JOIN delegated_task_seal z ON z.owner_id=g.owner_id AND z.run_id=g.run_id AND z.task_id=g.task_id
 JOIN workspace_revision w ON w.owner_id=b.owner_id AND w.workspace_id=b.workspace_id AND w.revision_id=b.revision_id
 WHERE q.run_id<>g.run_id OR q.session_id<>b.session_id OR q.provider_request_id IS NOT NULL OR q.workspace_revision_hash IS NOT w.manifest_hash OR z.sealed_ms>q.created_ms
 OR EXISTS(SELECT 1 FROM question_blocker k WHERE k.owner_id=g.owner_id AND k.question_id=g.question_id
 AND NOT EXISTS(SELECT 1 FROM delegated_question_gate x WHERE x.owner_id=k.owner_id AND x.question_id=k.question_id AND x.task_id=k.task_id)))
 + (SELECT count(*) FROM delegated_question_resume a JOIN question_request q USING(owner_id,question_id)
 JOIN question_answer x ON x.owner_id=a.owner_id AND x.question_id=a.question_id AND x.version=a.answer_version
 WHERE q.state<>'resumed' OR q.updated_ms<>a.recorded_ms OR x.complete<>1 OR x.answer_hash<>a.answer_hash OR x.answered_ms>a.recorded_ms)
 + (SELECT count(*) FROM delegated_question_state g WHERE g.state='resumed' AND g.resumed_ms IS NULL)
 + (SELECT count(*) FROM delegation_cancel c WHERE c.expected_ordinal<>coalesce((SELECT max(t.ordinal) FROM delegated_task t WHERE t.owner_id=c.owner_id AND t.run_id=c.run_id),0)
 OR EXISTS(SELECT 1 FROM delegated_task_status s WHERE s.owner_id=c.owner_id AND s.run_id=c.run_id AND s.state IN ('queued','reserved','running','awaiting_review')));
