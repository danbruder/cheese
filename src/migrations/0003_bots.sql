-- Computer opponents are players too, one per level (NULL for people).
ALTER TABLE players ADD COLUMN bot INTEGER;
CREATE UNIQUE INDEX players_bot ON players(bot) WHERE bot IS NOT NULL;
