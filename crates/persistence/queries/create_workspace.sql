INSERT INTO owner_workspace(owner_id,workspace_id)
SELECT owner_id,?2 FROM local_owner WHERE singleton=1 AND linux_uid=?1
AND NOT EXISTS(SELECT 1 FROM owner_workspace w WHERE w.owner_id=local_owner.owner_id AND w.workspace_id=?2)
ON CONFLICT(owner_id,workspace_id) DO NOTHING;
