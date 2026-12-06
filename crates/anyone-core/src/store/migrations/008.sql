ALTER TABLE sessions ADD COLUMN cost_usd REAL;
ALTER TABLE sessions ADD COLUMN observed_effort TEXT;
ALTER TABLE sessions ADD COLUMN tap_observed_at INTEGER;

ALTER TABLE transcript_cursors ADD COLUMN cost_usd REAL;
ALTER TABLE transcript_cursors ADD COLUMN cost_scanned INTEGER NOT NULL DEFAULT 0;

CREATE TABLE quotas (
    agent_kind TEXT NOT NULL,
    account TEXT NOT NULL,
    window TEXT NOT NULL CHECK (window IN ('5h','7d')),
    used_percent REAL NOT NULL,
    resets_at INTEGER,
    observed_at INTEGER NOT NULL,
    PRIMARY KEY (agent_kind, account, window)
);
