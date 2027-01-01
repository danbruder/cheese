-- How many best moves each side made in a finished game between two people
-- (`ladder.rs`), once the engine has been through it. Every such game gets a
-- row, from before this too. The points ladder's `scores` are left as they
-- were the day it ended, in case it comes back; nothing reads them.
CREATE TABLE best_moves (
  game_id TEXT PRIMARY KEY REFERENCES games(id),
  white INTEGER NOT NULL,
  black INTEGER NOT NULL
);
