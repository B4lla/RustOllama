INSERT INTO context_compaction_attempt_v1(owner,workspace,project,conversation,revision,snapshot,turn,automatic)
SELECT ?1,?2,?3,?4,?5,?6,?7,?8
WHERE NOT EXISTS (
    SELECT 1 FROM context_compaction_attempt_v1
    WHERE owner=?1 AND workspace=?2 AND project=?3 AND conversation=?4
    AND (revision>=?5 OR snapshot=?6 OR turn>?7 OR (?8=1 AND turn>?9))
)
ON CONFLICT DO NOTHING
