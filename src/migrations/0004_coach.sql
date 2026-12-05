-- Coached games (against the computer): the coach's note on each of your
-- moves, keyed by the plies played once the move is on the board.
ALTER TABLE games ADD COLUMN coach INTEGER NOT NULL DEFAULT 0;
CREATE TABLE coach_notes (
  game_id TEXT NOT NULL REFERENCES games(id),
  ply INTEGER NOT NULL,
  -- JSON, as coach::Note::json gives it.
  note TEXT NOT NULL,
  PRIMARY KEY (game_id, ply)
);
