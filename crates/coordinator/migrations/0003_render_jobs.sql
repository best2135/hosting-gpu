CREATE TABLE jobs (
    id TEXT PRIMARY KEY NOT NULL,
    created_at INTEGER NOT NULL,
    finished_at INTEGER,
    record TEXT NOT NULL,
    inputs TEXT NOT NULL
);

CREATE INDEX jobs_created ON jobs(created_at, id);
CREATE INDEX jobs_unfinished ON jobs(id) WHERE finished_at IS NULL;

CREATE TABLE tasks (
    id TEXT PRIMARY KEY NOT NULL,
    job_id TEXT NOT NULL REFERENCES jobs(id),
    task_index INTEGER NOT NULL,
    record TEXT NOT NULL,
    UNIQUE (job_id, task_index)
);

CREATE TABLE artifacts (
    task_id TEXT NOT NULL REFERENCES tasks(id),
    rel_path TEXT NOT NULL,
    frame INTEGER,
    hash TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    PRIMARY KEY (task_id, rel_path)
);
