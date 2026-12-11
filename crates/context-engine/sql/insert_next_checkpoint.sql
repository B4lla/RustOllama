INSERT INTO context_checkpoint_v1(owner,workspace,project,conversation,revision,digest,record)
SELECT ?1,?2,?3,?4,?5,?6,?7
WHERE ?5 > ?8
AND EXISTS (
    SELECT 1 FROM context_checkpoint_v1 WHERE owner=?1 AND workspace=?2 AND project=?3 AND conversation=?4
    AND revision=?8 AND digest=?9
)
AND NOT EXISTS (
    SELECT 1 FROM context_checkpoint_v1 WHERE owner=?1 AND workspace=?2 AND project=?3 AND conversation=?4
    AND revision>?8
)
ON CONFLICT DO NOTHING
