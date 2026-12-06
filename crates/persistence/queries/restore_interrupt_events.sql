-- Restore is not ordinary crash recovery: even queued work must not resume.
-- Timestamp is the snapshot's last recorded time, not an observed execution time.
INSERT INTO run_event(owner_id,run_id,seq,timestamp_ms,version_major,version_minor,origin,state)
SELECT owner_id,run_id,last_seq+1,last_ms,1,0,'local','interrupted' FROM run
WHERE state NOT IN ('completed','failed','cancelled','interrupted');
