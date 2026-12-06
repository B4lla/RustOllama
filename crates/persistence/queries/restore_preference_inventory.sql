-- Candidate preferences must not reinstate absent or changed overrides.
SELECT owner_id,scope_kind,scope_id,key,value FROM owner_preference LIMIT ?;
