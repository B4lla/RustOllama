-- F24 candidate schema: NOT a numbered migration. Central persistence PR owns
-- assignment, migration transaction, owner/scope foreign binding, inventory,
-- backups, integrity queries and authorization. Tests apply this fixture only.
CREATE TABLE f24_journal_heads (
  scope BLOB PRIMARY KEY NOT NULL CHECK(typeof(scope)='blob' AND length(scope)=32),
  revision INTEGER NOT NULL CHECK(revision BETWEEN 0 AND 4096)
) STRICT;
CREATE TABLE f24_journal_events (
  scope BLOB NOT NULL REFERENCES f24_journal_heads(scope),
  revision INTEGER NOT NULL CHECK(revision BETWEEN 1 AND 4096),
  payload BLOB NOT NULL CHECK(length(payload) BETWEEN 1 AND 32768),
  digest BLOB NOT NULL CHECK(length(digest)=32),
  PRIMARY KEY(scope,revision)
) STRICT;
CREATE TABLE f24_settings (
  scope BLOB PRIMARY KEY NOT NULL CHECK(length(scope)=32),
  revision INTEGER NOT NULL CHECK(revision>0),
  payload BLOB NOT NULL CHECK(length(payload) BETWEEN 1 AND 2097152),
  digest BLOB NOT NULL CHECK(length(digest)=32)
) STRICT;
