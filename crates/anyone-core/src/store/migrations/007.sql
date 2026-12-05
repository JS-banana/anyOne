ALTER TABLE sessions ADD COLUMN observed_model TEXT;
ALTER TABLE sessions ADD COLUMN context_tokens INTEGER;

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

-- Pi IDs can recur after an arbitrary number of intervening branched messages.
CREATE TABLE transcript_pi_responses (
    session_id TEXT NOT NULL,
    path TEXT NOT NULL,
    response_id TEXT NOT NULL,
    PRIMARY KEY (session_id, path, response_id),
    FOREIGN KEY (session_id, path) REFERENCES transcript_cursors(session_id, path) ON DELETE CASCADE
);
