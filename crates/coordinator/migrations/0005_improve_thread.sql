CREATE TABLE improve_thread (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    thread_id TEXT NOT NULL
);
