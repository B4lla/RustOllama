SELECT
 (SELECT count(*) FROM question_request q LEFT JOIN run_session b ON b.owner_id=q.owner_id AND b.run_id=q.run_id
 WHERE b.session_id IS NOT q.session_id OR ((q.state IN ('answered','resumed','failed'))<>EXISTS(SELECT 1 FROM question_answer a WHERE a.owner_id=q.owner_id AND a.question_id=q.question_id AND a.complete=1))
 OR (q.state='expired' AND (q.expires_ms IS NULL OR q.updated_ms<q.expires_ms))
 OR EXISTS(SELECT 1 FROM question_answer a WHERE a.owner_id=q.owner_id AND a.question_id=q.question_id AND a.complete=1 AND a.answered_ms>q.updated_ms))
 +
 (SELECT count(*) FROM question_answer a JOIN question_request q USING(owner_id,question_id)
 WHERE a.answered_ms<q.created_ms OR (q.expires_ms IS NOT NULL AND a.answered_ms>=q.expires_ms)
 OR (a.version>1 AND NOT EXISTS(SELECT 1 FROM question_answer p WHERE p.owner_id=a.owner_id AND p.question_id=a.question_id AND p.version=a.version-1 AND p.complete=0 AND p.answered_ms<=a.answered_ms)));
