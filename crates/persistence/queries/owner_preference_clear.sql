DELETE FROM owner_preference WHERE owner_id=(SELECT owner_id FROM local_owner WHERE linux_uid=?1)
AND scope_kind=?2 AND scope_id=?3 AND key=?4;
