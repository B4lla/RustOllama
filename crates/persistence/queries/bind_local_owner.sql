INSERT INTO local_owner(singleton,linux_uid,owner_id) VALUES(1,?,?)
ON CONFLICT(singleton) DO NOTHING;
