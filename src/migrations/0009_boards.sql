-- The free-form board (`boards.rs`): a place to set up any position and show
-- it to people. `steps` is a JSON list of what the board has been through,
-- and `at` is the one showing (undo and redo move it).
CREATE TABLE boards (
  id TEXT PRIMARY KEY,
  owner_id INTEGER NOT NULL REFERENCES players(id),
  steps TEXT NOT NULL,
  at INTEGER NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE INDEX boards_owner ON boards(owner_id, updated_at);

-- Positions a player saved from it, by name.
CREATE TABLE setups (
  id INTEGER PRIMARY KEY,
  player_id INTEGER NOT NULL REFERENCES players(id),
  name TEXT NOT NULL,
  board TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE INDEX setups_player ON setups(player_id, updated_at);
