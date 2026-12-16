SELECT count(*) FROM maintenance_job j LEFT JOIN maintenance_window w ON w.job_id=j.job_id
WHERE (j.cancel_reason IS NOT NULL AND (j.state<>'cancelled' OR j.cancel_reason NOT IN ('operator','window_expired','restore_quarantine')))
   OR (j.cancel_reason='window_expired' AND (w.job_id IS NULL OR w.expires_ms>j.updated_ms))
   OR (j.cancel_reason='restore_quarantine' AND (w.job_id IS NOT NULL OR NOT EXISTS (
       SELECT 1 FROM maintenance_history h JOIN maintenance_history p ON p.job_id=h.job_id AND p.seq=h.seq-1
       WHERE h.job_id=j.job_id AND h.state='cancelled' AND p.state='queued' AND h.recorded_ms=p.recorded_ms)));
