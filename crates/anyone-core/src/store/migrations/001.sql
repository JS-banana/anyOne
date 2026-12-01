CREATE TABLE meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE projects (
    id INTEGER PRIMARY KEY,
    key TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    root_path TEXT NOT NULL,
    git_common_dir TEXT,
    sort_order INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE TABLE launch_profiles (
    id INTEGER PRIMARY KEY,
    agent_kind TEXT NOT NULL CHECK (agent_kind IN ('claude', 'codex', 'agy', 'pi', 'shell')),
    name TEXT NOT NULL,
    model TEXT,
    effort TEXT,
    extra_args_json TEXT NOT NULL DEFAULT '[]',
    extra_env_json TEXT NOT NULL DEFAULT '{}',
    option_as_alt TEXT NOT NULL DEFAULT 'true' CHECK (option_as_alt IN ('true', 'left', 'right', 'false')),
    is_default INTEGER NOT NULL DEFAULT 0,
    sort_order INTEGER NOT NULL
);
CREATE UNIQUE INDEX launch_profiles_one_default ON launch_profiles(agent_kind) WHERE is_default = 1;

CREATE TABLE sessions (
    id TEXT PRIMARY KEY,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    cwd TEXT NOT NULL,
    agent_kind TEXT NOT NULL,
    profile_id INTEGER REFERENCES launch_profiles(id) ON DELETE SET NULL,
    model TEXT,
    effort TEXT,
    extra_args_json TEXT NOT NULL,
    extra_env_json TEXT NOT NULL,
    option_as_alt TEXT NOT NULL,
    vendor_session_id TEXT,
    transcript_path TEXT,
    title TEXT,
    title_is_manual INTEGER NOT NULL DEFAULT 0,
    state TEXT NOT NULL,
    unread INTEGER NOT NULL DEFAULT 0,
    closing INTEGER NOT NULL DEFAULT 0,
    pid INTEGER,
    pid_started_at INTEGER,
    last_exit_code INTEGER,
    last_exit_signal INTEGER,
    created_at INTEGER NOT NULL,
    last_active_at INTEGER NOT NULL,
    archived_at INTEGER
);
CREATE INDEX sessions_by_project ON sessions(project_id);
CREATE INDEX sessions_by_archive ON sessions(archived_at);
