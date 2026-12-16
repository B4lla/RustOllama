SELECT count(*) FROM provider_compaction_receipt c
WHERE NOT EXISTS(SELECT 1 FROM run_session s JOIN run_session p ON p.owner_id=s.owner_id AND p.session_id=s.session_id
 JOIN run_event e ON e.owner_id=s.owner_id AND e.run_id=s.run_id
 JOIN run r ON r.owner_id=s.owner_id AND r.run_id=s.run_id
 JOIN run q ON q.owner_id=p.owner_id AND q.run_id=p.run_id
 JOIN provider_session_binding b ON b.owner_id=s.owner_id AND b.session_id=s.session_id
 JOIN provider_account_epoch a ON a.owner_id=b.owner_id AND a.account_id=b.account_id AND a.epoch=b.epoch
 WHERE s.owner_id=c.owner_id AND s.session_id=c.session_id AND s.run_id=c.run_id AND p.run_id=c.previous_run_id
 AND e.seq=c.terminal_seq AND e.state='completed' AND r.state='completed' AND r.last_seq=e.seq
 AND q.state IN ('completed','failed','cancelled') AND c.observed_ms BETWEEN r.created_ms AND e.timestamp_ms
 AND a.provider='codex' AND a.billing_kind='subscription')
 OR EXISTS(SELECT 1 FROM provider_turn_binding t WHERE t.owner_id=c.owner_id AND t.run_id=c.run_id);
