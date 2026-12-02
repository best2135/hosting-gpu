CREATE TABLE hosts (
    id TEXT PRIMARY KEY NOT NULL,
    owner TEXT NOT NULL,
    spec TEXT NOT NULL,
    last_seen INTEGER NOT NULL
);

CREATE TABLE telemetry_rollups (
    host_id TEXT NOT NULL REFERENCES hosts(id),
    minute INTEGER NOT NULL,
    rollup TEXT NOT NULL,
    PRIMARY KEY (host_id, minute)
);

CREATE INDEX telemetry_rollups_minute ON telemetry_rollups(minute);
