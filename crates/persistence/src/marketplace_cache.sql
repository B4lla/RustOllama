CREATE TABLE f17_cache_meta(
 singleton INTEGER PRIMARY KEY CHECK(singleton=1),version INTEGER NOT NULL CHECK(version=1),
 owner BLOB NOT NULL CHECK(length(owner)=32)
) STRICT;
CREATE TABLE f17_cache(
 kind TEXT PRIMARY KEY CHECK(kind IN ('connectors','models','model_marks')),
 generation INTEGER NOT NULL CHECK(generation>0),
 fetched_ms INTEGER NOT NULL CHECK(fetched_ms>=0),
 expires_ms INTEGER NOT NULL CHECK(expires_ms>fetched_ms AND expires_ms-fetched_ms<=2592000000),
 digest BLOB NOT NULL CHECK(length(digest)=32),
 payload BLOB NOT NULL CHECK(length(payload) BETWEEN 1 AND 6291456)
) STRICT;
