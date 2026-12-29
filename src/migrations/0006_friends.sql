-- Friends: `a` asked `b`; they're friends once `b` accepts. One row per
-- pair, whoever asked.
CREATE TABLE friends (
  a INTEGER NOT NULL REFERENCES players(id),
  b INTEGER NOT NULL REFERENCES players(id),
  accepted INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  PRIMARY KEY (a, b),
  CHECK (a != b)
);
CREATE UNIQUE INDEX friends_pair ON friends(min(a, b), max(a, b));
CREATE INDEX friends_b ON friends(b);

-- The secret in a player's friend link (/f/{code}), made when first needed.
ALTER TABLE players ADD COLUMN friend_code TEXT;
CREATE UNIQUE INDEX players_friend_code ON players(friend_code) WHERE friend_code IS NOT NULL;

-- The friend a waiting game was made for, and whether they said not now.
ALTER TABLE games ADD COLUMN invited_id INTEGER REFERENCES players(id);
ALTER TABLE games ADD COLUMN invite_declined INTEGER NOT NULL DEFAULT 0;
CREATE INDEX games_invited ON games(invited_id, status) WHERE invited_id IS NOT NULL;
