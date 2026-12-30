-- The page's own id for a message, so one sent again after a dropped
-- connection isn't posted twice.
ALTER TABLE chat_messages ADD COLUMN key TEXT;
CREATE UNIQUE INDEX chat_messages_key ON chat_messages(game_id, player_id, key) WHERE key IS NOT NULL;
