INSERT INTO provider_session_binding(owner_id,session_id,account_id,epoch,thread_ref,capability_revision,created_ms)
SELECT ?1,?2,?3,?4,?5,?6,?7
WHERE NOT EXISTS (
 SELECT 1 FROM provider_session_binding WHERE owner_id=?1 AND session_id=?2
);
