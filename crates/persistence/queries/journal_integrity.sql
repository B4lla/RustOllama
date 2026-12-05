-- Full offline history verification. No writes or automatic repair.
-- Storage invariants only; F06 owns the full transition policy.
SELECT EXISTS (
    SELECT 1 FROM run r
    WHERE (SELECT count(*) FROM run_event e
           WHERE e.owner_id=r.owner_id AND e.run_id=r.run_id) != r.last_seq
       OR NOT EXISTS (SELECT 1 FROM run_event e
           WHERE e.owner_id=r.owner_id AND e.run_id=r.run_id AND e.seq=1 AND e.state='queued')
       OR NOT EXISTS (SELECT 1 FROM run_event e
           WHERE e.owner_id=r.owner_id AND e.run_id=r.run_id AND e.seq=r.last_seq
             AND e.state=r.state AND e.timestamp_ms=r.last_ms)
       OR EXISTS (SELECT 1 FROM run_event e
           WHERE e.owner_id=r.owner_id AND e.run_id=r.run_id AND e.seq>r.last_seq)
) OR EXISTS (
    SELECT 1 FROM run_event e
    JOIN run r ON r.owner_id=e.owner_id AND r.run_id=e.run_id
    LEFT JOIN run_event p ON p.owner_id=e.owner_id AND p.run_id=e.run_id AND p.seq=e.seq-1
    WHERE e.timestamp_ms<r.created_ms
       OR e.version_major!=1 OR e.version_minor!=0
       OR (e.state='interrupted' AND e.origin!='local')
       OR (e.seq>1 AND (p.seq IS NULL OR e.timestamp_ms<p.timestamp_ms
            OR e.state='queued' OR p.state IN ('completed','failed','cancelled','interrupted')))
) OR NOT EXISTS (SELECT 1 FROM scope WHERE kind=0 AND id='global');
