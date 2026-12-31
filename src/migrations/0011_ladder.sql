-- The ladder (`ladder.rs`): what each player earned from each game between
-- two people, one row each, from the day it began. Never changed once the
-- best moves are counted, so points only go up.
CREATE TABLE scores (
  id INTEGER PRIMARY KEY,
  game_id TEXT NOT NULL REFERENCES games(id),
  player_id INTEGER NOT NULL REFERENCES players(id),
  season INTEGER NOT NULL,
  -- win | draw | loss
  result TEXT NOT NULL,
  -- Points for the result, and for beating someone of a higher rank.
  base INTEGER NOT NULL,
  bonus INTEGER NOT NULL,
  -- Points for best moves. NULL until the engine has been through the game.
  best INTEGER,
  UNIQUE (game_id, player_id)
);
CREATE INDEX scores_player ON scores(player_id, season);
CREATE INDEX scores_season ON scores(season);
CREATE INDEX scores_waiting ON scores(game_id) WHERE best IS NULL;
