UPDATE structured_archive SET generation=generation+1,digest=?7,payload=?8,updated_ms=?9
WHERE owner_id=(SELECT owner_id FROM local_owner WHERE singleton=1 AND linux_uid=?1 AND owner_id=?2)
 AND conversation_id=?3 AND run_id=?4 AND workspace_id=?5 AND project_id IS ?6
 AND generation=?10 AND generation<9223372036854775807 AND updated_ms<=?9
 AND EXISTS (SELECT 1 FROM conversation c WHERE c.owner_id=structured_archive.owner_id AND c.conversation_id=structured_archive.conversation_id AND c.deleted_ms IS NULL)
RETURNING generation;
