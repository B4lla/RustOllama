SELECT p.workspace_id,p.project_id FROM conversation_session s JOIN local_owner l USING(owner_id)
JOIN conversation_project b USING(owner_id,conversation_id) JOIN owner_project p USING(owner_id,project_id)
WHERE l.singleton=1 AND l.linux_uid=?1 AND s.session_id=?2;
