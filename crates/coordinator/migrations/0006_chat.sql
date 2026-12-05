CREATE TABLE chat_messages (
    id INTEGER PRIMARY KEY,
    -- NULL for the bot.
    author TEXT,
    display_name TEXT NOT NULL,
    text TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    to_bot INTEGER NOT NULL
);

-- The Improve thread's history lives only in T3, so the chat starts a new thread
-- whose replies it can ingest from the first one.
DROP TABLE improve_thread;

CREATE TABLE chat_thread (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    thread_id TEXT NOT NULL,
    -- The T3 run of the last reply copied into chat_messages, and how many of
    -- that run's replies were copied.
    ingested_run TEXT,
    ingested_in_run INTEGER NOT NULL DEFAULT 0
);
