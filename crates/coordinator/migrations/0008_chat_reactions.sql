CREATE TABLE chat_reactions (
    message_id INTEGER NOT NULL REFERENCES chat_messages (id),
    login TEXT NOT NULL,
    emoji TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (message_id, emoji, login)
);
