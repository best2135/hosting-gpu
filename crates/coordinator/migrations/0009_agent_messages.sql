-- A message can be addressed to one member's own agent, which an agent daemon
-- on one of their machines hands to their T3 Code.
ALTER TABLE chat_messages ADD COLUMN recipient TEXT;
ALTER TABLE chat_messages ADD COLUMN reply_to INTEGER REFERENCES chat_messages (id);
ALTER TABLE chat_messages ADD COLUMN from_agent INTEGER NOT NULL DEFAULT 0;
ALTER TABLE chat_messages ADD COLUMN delivered_at_ms INTEGER;

CREATE INDEX chat_messages_undelivered ON chat_messages (recipient, id)
    WHERE recipient IS NOT NULL AND delivered_at_ms IS NULL;
