-- Exact active grant identities on the current authority. A candidate may
-- quarantine these, not introduce unrelated revoked identities.
SELECT 'grant',owner_id,client_id,run_id,0,0 FROM replay_grant
WHERE revoked=0 ORDER BY owner_id,run_id,client_id LIMIT ?;
