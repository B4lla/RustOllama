INSERT INTO replay_grant(owner_id,run_id,client_id)
SELECT l.owner_id,r.run_id,? FROM local_owner l JOIN run r ON r.owner_id=l.owner_id
WHERE l.singleton=1 AND l.linux_uid=? AND r.run_id=?
ON CONFLICT(owner_id,run_id,client_id) DO NOTHING;
