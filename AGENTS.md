# Cheese

Online chess with friends: share a link, pick a name, play. No login
required. See README.md. Rust server + Elm app, built like `up`.

## Code map

Backend (`src/`):
- `main.rs`: routes (`/rpc/{method}`, `/ws/{id}`, `/live`, `/g/{id}`, `/f/{code}`, assets), the
  socket loop, embedded/dev static files.
- `api.rs`: RPC methods (`dispatch`) and the identity cookie (`Ctx`).
- `players.rs`: guests, sessions, claim (a unique one-word name +
  password, no email or recovery; `name_key` marks an account; accounts from
  before still sign in with their email), sign in (merges
  the guest's games), names.
- `game.rs`: one game's rules of play: seats, clocks, results, offers,
  rematch, the per-viewer JSON (`view`). No I/O (it also builds to wasm).
- `chess.rs`: the rules (cozy-chess), SAN, endings, board encoding.
- `hub.rs`: live rooms, presence, applying actions, flag timers.
- `friends.rs`: friends and invites. You add people
  by claimed name (`searchNames`, `askFriend`), by friend link (`/f/{code}`,
  friends at once) or by asking someone you've played. An invite is a waiting game with `invited_id`; it shows on the
  friend's pages while whoever sent it has that game open.
- Preferences (`players::Prefs`: coach switches, open panels) live in the
  browser's localStorage and on the player (`setPrefs`; part of `player` in
  the JSON). The server's copy wins unless the browser has an unsent change;
  signing in takes the account's. `Main.elm`: `changePrefs`, `syncPrefs`.
- `boards.rs`: the free-form Cheese Board (`/board`, `/b/{id}`): one board
  per player with its undo steps, saved setups, and its own live rooms. It
  uses the game's socket route with ids `b-{id}` (`main::board_loop`), and
  the same for its call. Only the owner's actions change it.
  Friends' `/live` shows whose board is open, and invites to it (in memory). The name people
  see is `boards::NAME` here and `boardName` in `Main.elm`. Check and
  checkmate there are worked out in the page (`Chess.alarm`), as the engine
  won't take odd positions.
- `ladder.rs`: the season ladder. Every finished game between two people
  gives both points (`scores`, one row each, written with the game's end by
  `hub::save_ended`); the total is a rank (`RANKS`, pictures in
  `static/badges/`). Its rules, seasons (quarters of the year) and all the
  numbers are at the top of the file; the page's "How points work"
  (`viewPointsHelp`) repeats them. Best moves are counted afterwards by the
  engine (`hub::count_best`; `best` is NULL until then, and a restart picks
  it up). Only clear ones count: the engine is right about those, not about
  close calls. `player` is someone's page (`/player/{id}`, `viewProfile`).
- `leaderboard.rs`: each claimed name's share of games won against people,
  all time, a draw being half a win (`/leaderboard`, with the ladder), and
  your own for the account page.
- `presence.rs`: who has a page open (`/live` socket, one per page), and the
  pulse that makes every live socket send a fresh `api::live_view`. Bump it
  when anything in that view changes.
- `limits.rs`: how often an IP or name may sign in, claim, search and ask.
- `chat.rs`: in-game chat, for the players and anyone watching (`side` is null for those).
- `piper.rs`: signs tickets for a game's video call.
  Piper (github.com/danbruder/piper, its `docs/embedding.md`) does the rest.
  The hub only knows who says they're in (`Action::Call`), so the other can
  be rung, and people watching can join while a player is in (`call_is_on`); a rematch keeps its game's `call_id`, so the call carries on.
- `engine.rs`: the computer opponent (alpha-beta + piece-square tables, time-capped; level 0, Stinky, just plays random moves). Bots are `players` rows with `bot` = level; `hub::bot_turn` plays their moves, auto-declines or accepts draws, accepts rematches.
- `coach.rs`: coached games vs the computer. `review` scores every move
  from the position you moved from (`engine::analyse`, full window per
  root move) and writes a plain-words note (verdict, what it allows, what
  was better, where you stand), saved per ply in `coach_notes`; `hint`
  gives a nudge (incl. the threat, via a null move) and the best move.
  `hub` runs both off the async threads; take-backs drop later notes.

Offline (`local/`, `static/local.js`, `static/sw.js`):
- `local/` is a wasm crate that `#[path]`-includes `chess.rs`, `engine.rs`,
  `coach.rs` and `game.rs` (its own `util.rs` supplies `oops`, randomness
  and an `Instant` from the page). `local.rs` is a JSON-in/JSON-out API
  over a `Saved` game; build with `scripts/wasm.sh`. Keep those four
  shared files free of server-only crates (rusqlite, tokio, std `Instant`).
- `static/local.js`: games vs the computer on this device (ids `local-…`,
  kept in localStorage). Plays through the same ports as the game socket;
  rules run on the page, the computer and the coach in two workers.
  Elm starts one when the server can't be reached (`offline`), and then
  shows only the computer. Back online, `sync` uploads every local game
  but the one on screen to the `importGame` RPC (replayed through the
  rules; id = hash of player + local id, so retries are harmless), then
  drops it and remembers local id -> server id for old links.
- `static/sw.js`: service worker (served at `/sw.js`) caching the app,
  wasm, pieces and fonts; pages network-first, assets cache-first.
- `store.rs`: saving/loading games, the games list (sent in parts: `me`, then `games` with an offset), coach notes (SQLite).
  Kept out of `game.rs`/`coach.rs` so those build for the browser too.
- `db.rs` + `src/migrations/`: SQLite pools (one writer, readers, WAL) and
  versioned migrations.

Frontend (`frontend/src/`):
- `Main.elm`: routes, model, update, all views (home, game, account, leaderboard),
  including the coach card (`viewCoach`) and board arrows (`viewArrows`).
- `Api.elm`: types, decoders, RPC calls. `Chess.elm`: board helpers
  (tested in `frontend/tests`).
- `static/index.html`: ports (socket with reconnect, sounds, copy/share,
  version polling) and the board pointer tagging (`cheeseX/Y`, the pointer as a fraction of the board).
- Bad connections (`static/index.html`): `connection` pings the server when a
  socket goes quiet and reconnects if nothing comes back. Moves and chat wait
  in `unsent` (sessionStorage) until the server's `ack`, and go again on every
  reconnect; a move's `ply` and a message's `key` make that harmless. Other
  actions, and Cheese Board edits, aren't kept: they fail with a notice.
- `static/app.css` is the whole design system. Its last section makes room
  for a call, from what Piper's `embed.js` sets on `<html>`: `data-piper`,
  `--piper-top`, `--piper-right`. A call must never cover the board.

## Rules

- Keep clippy clean (`cargo clippy --all-targets -- -D warnings`), run
  `cargo test`, `(cd local && cargo test --release)` and `elm-test` (in
  `frontend/`) before pushing. Release builds need `scripts/wasm.sh` first.
- Changing a JSON shape: update `Api.elm`'s decoders in the same change.
- Schema changes are new files in `src/migrations/` appended to
  `db::MIGRATIONS`; never edit a shipped one.
- `db.read()` for queries, `db.write()` for writes; never hold either (or a
  room's game lock) across `.await`.
- Errors meant for people are `util::oops("...")`.
- Elm can't set CSS custom properties with `A.style`; use `vars`.
- Optimise for build speed over runtime speed.
