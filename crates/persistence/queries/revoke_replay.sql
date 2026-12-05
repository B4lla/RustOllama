UPDATE replay_grant SET revoked=1 WHERE run_id=? AND client_id=?
AND owner_id=(SELECT owner_id FROM local_owner WHERE singleton=1 AND linux_uid=?);
