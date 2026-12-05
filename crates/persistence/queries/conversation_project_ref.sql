SELECT p.workspace_id,p.project_id FROM conversation_project b JOIN local_owner l USING(owner_id)
JOIN owner_project p USING(owner_id,project_id)
WHERE l.singleton=1 AND l.linux_uid=?1 AND b.conversation_id=?2;
