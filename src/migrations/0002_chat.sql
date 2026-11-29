-- Messages the two players send each other during a game.
CREATE TABLE chat_messages (
  id INTEGER PRIMARY KEY,
  game_id TEXT NOT NULL REFERENCES games(id),
  player_id INTEGER NOT NULL REFERENCES players(id),
  body TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE INDEX chat_messages_game ON chat_messages(game_id, id);
