CREATE TABLE f09_meta(
    id INTEGER PRIMARY KEY CHECK(id=1),
    version INTEGER NOT NULL CHECK(version=1),
    binding BLOB NOT NULL CHECK(length(binding)=32),
    revision INTEGER NOT NULL CHECK(revision>=0)
) STRICT;
CREATE TABLE f09_source(
    label TEXT PRIMARY KEY NOT NULL,
    hash BLOB NOT NULL CHECK(length(hash)=32),
    original_label TEXT NOT NULL,
    original_hash BLOB NOT NULL CHECK(length(original_hash)=32),
    provenance BLOB NOT NULL CHECK(length(provenance)=32),
    bytes INTEGER NOT NULL CHECK(bytes>=0),
    chunking INTEGER NOT NULL CHECK(chunking IN (0,1))
) STRICT;
CREATE TABLE f09_chunk(
    id INTEGER PRIMARY KEY,
    label TEXT NOT NULL REFERENCES f09_source(label),
    start_byte INTEGER NOT NULL CHECK(start_byte>=0),
    end_byte INTEGER NOT NULL CHECK(end_byte>start_byte),
    first_line INTEGER NOT NULL CHECK(first_line>=1),
    last_line INTEGER NOT NULL CHECK(last_line>=first_line),
    first_column INTEGER NOT NULL CHECK(first_column>=1),
    end_column INTEGER NOT NULL CHECK(end_column>=1),
    hash BLOB NOT NULL CHECK(length(hash)=32),
    UNIQUE(label,start_byte)
) STRICT;
CREATE VIRTUAL TABLE f09_fts USING fts5(body, tokenize='unicode61');
