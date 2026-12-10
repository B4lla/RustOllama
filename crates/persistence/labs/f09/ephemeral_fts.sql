-- Disposable SQLite :memory: database for one authorized scope/revision.
-- Never attach to state.sqlite3, persist, export, restore or use for authority.
-- Host must keep temp_store MEMORY, revalidate consent/revision and destroy on revoke.
PRAGMA temp_store=MEMORY;
CREATE VIRTUAL TABLE retrieval_fts USING fts5(source_id UNINDEXED, revision_no UNINDEXED, ordinal UNINDEXED, body, tokenize='unicode61');
