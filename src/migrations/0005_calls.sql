-- The video call (Piper) a game's players share. NULL is the game's own id;
-- a rematch carries on in the call of the game before it.
ALTER TABLE games ADD COLUMN call_id TEXT;
