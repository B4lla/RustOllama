CREATE TABLE withdrawal_meta(
    id INTEGER PRIMARY KEY CHECK(id=1),
    version INTEGER NOT NULL CHECK(version=1),
    binding BLOB NOT NULL CHECK(length(binding)=32),
    revision INTEGER NOT NULL CHECK(revision>=0)
) STRICT;
CREATE TABLE withdrawal(
    label TEXT NOT NULL CHECK(length(label)>0 AND length(CAST(label AS BLOB))<=1024),
    hash BLOB NOT NULL CHECK(length(hash)=32 AND hash<>zeroblob(32)),
    sequence INTEGER NOT NULL UNIQUE CHECK(sequence>0),
    index_evidence BLOB CHECK(index_evidence IS NULL OR (length(index_evidence)=32 AND index_evidence<>zeroblob(32))),
    context_evidence BLOB CHECK(context_evidence IS NULL OR (length(context_evidence)=32 AND context_evidence<>zeroblob(32))),
    cas_evidence BLOB CHECK(cas_evidence IS NULL OR (length(cas_evidence)=32 AND cas_evidence<>zeroblob(32))),
    PRIMARY KEY(label,hash)
) STRICT;
CREATE INDEX withdrawal_pending ON withdrawal(sequence)
    WHERE index_evidence IS NULL OR context_evidence IS NULL OR cas_evidence IS NULL;
