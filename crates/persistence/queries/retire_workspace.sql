UPDATE owner_workspace SET retired=1
WHERE owner_id=(SELECT owner_id FROM local_owner WHERE singleton=1 AND linux_uid=?1) AND workspace_id=?2 AND retired=0
AND NOT EXISTS(SELECT 1 FROM owner_project p WHERE p.owner_id=owner_workspace.owner_id AND p.workspace_id=owner_workspace.workspace_id AND p.retired=0);
