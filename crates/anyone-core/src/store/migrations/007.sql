ALTER TABLE sessions ADD COLUMN observed_model TEXT;
ALTER TABLE sessions ADD COLUMN context_tokens INTEGER;
ALTER TABLE sessions ADD COLUMN retired_input INTEGER NOT NULL DEFAULT 0;
ALTER TABLE sessions ADD COLUMN retired_cache_read INTEGER NOT NULL DEFAULT 0;
ALTER TABLE sessions ADD COLUMN retired_cache_write INTEGER NOT NULL DEFAULT 0;
ALTER TABLE sessions ADD COLUMN retired_output INTEGER NOT NULL DEFAULT 0;
ALTER TABLE sessions ADD COLUMN retired_reasoning INTEGER NOT NULL DEFAULT 0;

CREATE TABLE transcript_cursors (
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    dev INTEGER NOT NULL,
    inode INTEGER NOT NULL,
    offset INTEGER NOT NULL,
    dedupe_key TEXT,
    input INTEGER NOT NULL DEFAULT 0,
    cache_read INTEGER NOT NULL DEFAULT 0,
    cache_write INTEGER NOT NULL DEFAULT 0,
    output INTEGER NOT NULL DEFAULT 0,
    reasoning INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (session_id, path)
);
