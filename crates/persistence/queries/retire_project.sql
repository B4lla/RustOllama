UPDATE owner_project SET retired=1
WHERE owner_id=(SELECT owner_id FROM local_owner WHERE singleton=1 AND linux_uid=?1) AND project_id=?2 AND retired=0
AND NOT EXISTS(SELECT 1 FROM conversation_project b JOIN conversation c USING(owner_id,conversation_id)
 WHERE b.owner_id=owner_project.owner_id AND b.project_id=owner_project.project_id AND c.deleted_ms IS NULL);
