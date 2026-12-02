-- One row per host and minute holding sums, counts and maxima, so any number
-- of partial flushes of the same minute merge into the right averages.
CREATE TABLE minute_folds (
    host_id TEXT NOT NULL REFERENCES hosts(id),
    minute INTEGER NOT NULL,
    samples INTEGER NOT NULL,
    cpu_sum REAL NOT NULL,
    ram_max INTEGER NOT NULL,
    PRIMARY KEY (host_id, minute)
);

CREATE TABLE gpu_minute_folds (
    host_id TEXT NOT NULL REFERENCES hosts(id),
    minute INTEGER NOT NULL,
    gpu_index INTEGER NOT NULL,
    samples INTEGER NOT NULL,
    util_sum REAL NOT NULL,
    vram_max INTEGER NOT NULL,
    temp_max REAL NOT NULL,
    power_sum REAL NOT NULL,
    power_samples INTEGER NOT NULL,
    PRIMARY KEY (host_id, minute, gpu_index)
);

CREATE INDEX minute_folds_minute ON minute_folds(minute);
CREATE INDEX gpu_minute_folds_minute ON gpu_minute_folds(minute);

-- Closed rollups carry over as one sample of their averages.
INSERT INTO minute_folds (host_id, minute, samples, cpu_sum, ram_max)
SELECT host_id, minute, 1, json_extract(rollup, '$.cpu_util_avg'), json_extract(rollup, '$.ram_used_max')
FROM telemetry_rollups;

INSERT INTO gpu_minute_folds
    (host_id, minute, gpu_index, samples, util_sum, vram_max, temp_max, power_sum, power_samples)
SELECT r.host_id, r.minute,
    json_extract(g.value, '$.index'), 1,
    json_extract(g.value, '$.util_avg'),
    json_extract(g.value, '$.vram_used_max'),
    json_extract(g.value, '$.temp_max'),
    coalesce(json_extract(g.value, '$.power_avg'), 0),
    json_extract(g.value, '$.power_avg') IS NOT NULL
FROM telemetry_rollups r, json_each(r.rollup, '$.gpus') g;

DROP TABLE telemetry_rollups;
