CREATE TABLE sandboxes (
    id TEXT PRIMARY KEY NOT NULL,
    record TEXT NOT NULL
);

-- Hosts whose owner turned sandboxes off.
CREATE TABLE sandbox_hosts_off (
    host_id TEXT PRIMARY KEY NOT NULL
);
