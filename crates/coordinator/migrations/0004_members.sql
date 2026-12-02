CREATE TABLE members (
    login TEXT PRIMARY KEY NOT NULL,
    display_name TEXT NOT NULL,
    profile_pic_url TEXT,
    first_seen_ms INTEGER NOT NULL,
    last_seen_ms INTEGER NOT NULL
);
