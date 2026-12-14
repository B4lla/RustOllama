CREATE TABLE f09_meta(
    id INTEGER PRIMARY KEY CHECK(id=1),
    version INTEGER NOT NULL CHECK(version=3),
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
CREATE TABLE f09_syntax(
    label TEXT PRIMARY KEY NOT NULL REFERENCES f09_source(label),
    grammar TEXT NOT NULL,
    partial INTEGER NOT NULL CHECK(partial IN (0,1))
) STRICT;
CREATE TABLE f09_symbol(
    label TEXT NOT NULL REFERENCES f09_syntax(label),
    name TEXT NOT NULL CHECK(length(name)>0),
    kind TEXT NOT NULL,
    start_byte INTEGER NOT NULL CHECK(start_byte>=0),
    end_byte INTEGER NOT NULL CHECK(end_byte>start_byte),
    first_line INTEGER NOT NULL CHECK(first_line>=1),
    last_line INTEGER NOT NULL CHECK(last_line>=first_line),
    first_column INTEGER NOT NULL CHECK(first_column>=1),
    end_column INTEGER NOT NULL CHECK(end_column>=1),
    hash BLOB NOT NULL CHECK(length(hash)=32),
    PRIMARY KEY(label,start_byte,end_byte,name,kind)
) STRICT;
CREATE INDEX f09_symbol_name ON f09_symbol(label,name);
CREATE INDEX f09_source_original ON f09_source(original_label,original_hash);
CREATE TABLE f09_embedding(
    chunk_id INTEGER NOT NULL REFERENCES f09_chunk(id),
    model BLOB NOT NULL CHECK(length(model)=32),
    configuration BLOB NOT NULL CHECK(length(configuration)=32),
    dimensions INTEGER NOT NULL CHECK(dimensions BETWEEN 1 AND 4096),
    chunk_hash BLOB NOT NULL CHECK(length(chunk_hash)=32),
    vector BLOB NOT NULL CHECK(length(vector)=dimensions*4),
    PRIMARY KEY(chunk_id,model,configuration,dimensions)
) STRICT;
