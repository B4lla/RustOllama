-- No restored snapshot can silently restart old jobs or resurrect active work.
-- Preserve the last recorded time: the restore action is not the original execution.
UPDATE maintenance_job SET state=CASE state WHEN 'queued' THEN 'cancelled' ELSE 'unknown' END
WHERE state IN ('queued','running');
