# Cheese

Online chess with friends: share a link, pick a name, play. No login
required. See README.md. Rust server + Elm app, built like `up`.

## Code map

Backend (`src/`):
- `main.rs`: routes (`/rpc/{method}`, `/ws/{id}`, `/g/{id}`, assets), the
  socket loop, embedded/dev static files.
- `api.rs`: RPC methods (`dispatch`) and the identity cookie (`Ctx`).
- `players.rs`: guests, sessions, claim (email + password), sign in (merges
  the guest's games), names.
- `game.rs`: one game's rules of play: seats, clocks, results, offers,
  rematch, the per-viewer JSON (`view`), saving/loading, the games list.
- `chess.rs`: the rules (cozy-chess), SAN, endings, board encoding.
- `hub.rs`: live rooms, presence, applying actions, flag timers.
- `chat.rs`: in-game chat between the two players (spectators read).
- `engine.rs`: the computer opponent (alpha-beta + piece-square tables, time-capped). Bots are `players` rows with `bot` = level; `hub::bot_turn` plays their moves, auto-declines or accepts draws, accepts rematches.
- `coach.rs`: coached games vs the computer. `review` scores every move
  from the position you moved from (`engine::analyse`, full window per
  root move) and writes a plain-words note (verdict, what it allows, what
  was better, where you stand), saved per ply in `coach_notes`; `hint`
  gives a nudge (incl. the threat, via a null move) and the best move.
  `hub` runs both off the async threads; take-backs drop later notes.
- `db.rs` + `src/migrations/`: SQLite pools (one writer, readers, WAL) and
  versioned migrations.

Frontend (`frontend/src/`):
- `Main.elm`: routes, model, update, all views (home, game, account),
  including the coach card (`viewCoach`) and board arrows (`viewArrows`).
- `Api.elm`: types, decoders, RPC calls. `Chess.elm`: board helpers
  (tested in `frontend/tests`).
- `static/index.html`: ports (socket with reconnect, sounds, copy/share,
  version polling) and the board pointer tagging (`cheeseX/Y`, the pointer as a fraction of the board).
- `static/app.css` is the whole design system.

## Rules

- Keep clippy clean (`cargo clippy --all-targets -- -D warnings`), run
  `cargo test` and `elm-test` (in `frontend/`) before pushing.
- Changing a JSON shape: update `Api.elm`'s decoders in the same change.
- Schema changes are new files in `src/migrations/` appended to
  `db::MIGRATIONS`; never edit a shipped one.
- `db.read()` for queries, `db.write()` for writes; never hold either (or a
  room's game lock) across `.await`.
- Errors meant for people are `util::oops("...")`.
- Elm can't set CSS custom properties with `A.style`; use `vars`.
- Optimise for build speed over runtime speed.
