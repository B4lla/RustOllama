INSERT INTO context_content_v1(owner,workspace,project,conversation,digest,plain_bytes,sealed_bytes,sealed)
SELECT ?1,?2,?3,?4,?5,?6,?7,?8
WHERE ?7 <= ?9
AND (SELECT COALESCE(SUM(sealed_bytes),0) FROM context_content_v1
     WHERE owner=?1 AND workspace=?2 AND project=?3 AND conversation=?4) <= ?9-?7
AND (SELECT COUNT(*) FROM context_content_v1
     WHERE owner=?1 AND workspace=?2 AND project=?3 AND conversation=?4) < ?10
ON CONFLICT DO NOTHING
