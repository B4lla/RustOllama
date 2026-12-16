-- Only called in isolated fixture restoration; scheduled windows are blocked.
UPDATE maintenance_job SET state=CASE state WHEN 'queued' THEN 'cancelled' ELSE 'unknown' END,
    cancel_reason=CASE state WHEN 'queued' THEN 'restore_quarantine' ELSE NULL END
WHERE state IN ('queued','running');
