-- People are players from their first visit (a cookie), and become an
-- account only if they claim it with an email and password.
CREATE TABLE players (
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL,
  email TEXT UNIQUE COLLATE NOCASE,
  password_hash TEXT,
  -- Set when this guest signed in to an account and its games moved there.
  merged_into INTEGER REFERENCES players(id),
  created_at TEXT NOT NULL,
  seen_at TEXT NOT NULL
);

-- One row per browser: the cookie holds the token, we keep its SHA-256.
CREATE TABLE sessions (
  token_hash TEXT PRIMARY KEY,
  player_id INTEGER NOT NULL REFERENCES players(id),
  created_at TEXT NOT NULL
);
CREATE INDEX sessions_player ON sessions(player_id);

CREATE TABLE games (
  id TEXT PRIMARY KEY,
  creator_id INTEGER NOT NULL REFERENCES players(id),
  white_id INTEGER REFERENCES players(id),
  black_id INTEGER REFERENCES players(id),
  -- Time control; NULL base means no clock.
  base_ms INTEGER,
  inc_ms INTEGER NOT NULL DEFAULT 0,
  -- Space-separated UCI moves.
  moves TEXT NOT NULL DEFAULT '',
  -- waiting | active | over
  status TEXT NOT NULL,
  -- 1-0 | 0-1 | 1/2-1/2 | * (aborted)
  result TEXT,
  reason TEXT,
  white_ms INTEGER,
  black_ms INTEGER,
  -- Unix ms when the side to move's clock started running.
  turn_started_ms INTEGER,
  rematch_id TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  ended_at TEXT
);
CREATE INDEX games_white ON games(white_id, updated_at);
CREATE INDEX games_black ON games(black_id, updated_at);
