# Cheese

Chess with friends. Make a game, send the link, play. No sign up: your
first visit gives you a player and a ten-year cookie, so your name and games
stick around. If you want them on another device, "Claim your name" puts a
password on that same player and makes the name (one word) theirs alone;
signing in elsewhere moves that browser's guest games into the account.

Rust (axum, rusqlite) + an Elm single-page app, built like `up` and
`tutor`: one binary that serves a JSON RPC API, a websocket per game, and
the embedded Elm app. Deployed on litehouse.

## How it works

- **Games.** `createGame` picks a time control and a colour and returns a
  short id; `/g/{id}` is the shareable link (its page title and preview say
  who's inviting you). The first other person to open it and press Play
  takes the open seat; anyone after that
  watches: they see the board, clocks and moves live, can chat, can join the
  players' video call, and follow along to a rematch. The players see who's
  there, and have a "Copy watch link" button; friends of a player get a Watch
  button on their home page.
- **Rules on the server.** `chess.rs` wraps `cozy-chess`: legal moves, SAN,
  checkmate, stalemate, threefold repetition, fifty moves, insufficient
  material. The browser only draws: it gets the board after every ply and
  the list of legal moves, and sends a UCI move.
- **Live.** `hub.rs` keeps a room per open game. Every change is saved to
  SQLite and pings each open socket, which sends its viewer a fresh
  snapshot (`Game::view`). Clocks start once both sides have moved; a timer
  per room ends the game on time even if nobody's connected.
- **Coaching.** Play the computer with "Coach me" on and the engine looks
  at every move you make: a verdict (best, good, inaccuracy, mistake,
  blunder), what your move allows, what was better, with arrows to show
  both on the board. On your move, Hint gives a nudge (and any threat),
  then the move; Take back undoes your last move. Coached games have no
  clock, and only you see the notes.
- **Offline.** A service worker keeps the app on the device. With no
  connection, the home page still offers the computer: the rules, engine
  and coach are the same Rust code built to WebAssembly (`local/`), and
  those games are saved in the browser ("On this device").
- **Leaderboard.** Finished games between people earn points towards a rank,
  from Bronze I to Ultimate Phase, with a badge. Points only go up, and each
  season (three months) starts again at 0. `/leaderboard` has this season's
  ladder, past champions, and everyone's all-time share of games won (a draw
  is half a win). Games against the computer and aborted games don't count.
- **Video calls.** The camera by your opponent's name calls them: a bubble
  beside the board, a strip above it on a phone, or half or all of the
  screen. [Piper](https://github.com/danbruder/piper) carries the call; the
  server only signs a ticket for each player (`src/piper.rs`). It carries on
  through rematches. People
  watching can join while a player is in it. Not for games against the computer.
- **Cheese Board.** `/board` is your own free-form board, for teaching,
  learning and what-ifs: no rules or turns, any piece anywhere, as many as
  you like, with undo. Start from a ready-made setup, or the normal one with
  every piece the same, or fill just the empty starting squares.
  It says when a king is in check or checkmate.
  Save setups by name and put them back later. Its link (`/b/{id}`) lets
  others watch live, and join the video call while you're in it; only you can
  move things. Friends see when you're at it and can jump in, and you can
  invite the ones who are online.
- **Draws, resigning, aborting, rematches** are socket actions
  (`hub::Action`). A rematch swaps colours and both pages follow it.

## Development

Needs Rust (stable) with the wasm target (`rustup target add
wasm32-unknown-unknown`) and Elm 0.19.1 (`npm i -g elm elm-test`).

```sh
scripts/dev.sh        # http://localhost:8080, rebuilds Elm and Rust on change
cargo clippy --all-targets -- -D warnings
cargo test            # rules, clocks, accounts, and two players over real sockets
(cd frontend && elm-test)
```

### Why the loop is fast (same as `up`)

- Debug builds don't embed the frontend: `build.rs` is a no-op unless it's a
  release build (or `CHEESE_EMBED=1`), so the server reads
  `frontend/dist/main.js` and `static/*` from disk per request. Elm and CSS
  edits never recompile Rust.
- Lean crates: axum without default features, no tower-http, rusqlite.
- `[profile.dev]` keeps line tables only, no debug info for dependencies.
- Release builds favour build time over speed (`opt-level = 1`, no LTO, 16
  codegen units); bcrypt's blowfish is the one crate kept at `opt-level = 3`.
- The Dockerfile compiles dependencies in their own layer, so a deploy that
  only touches app code rebuilds just the app.

## Deploying

Pushes to `main` build the image in GitHub Actions and deploy it on
litehouse (`.github/workflows/litehouse-deploy.yml`). Data lives in
`/data/app.db`, backed up nightly. Pages poll `/version` and reload after a
deploy, except mid-game.

| Variable | What it's for |
| --- | --- |
| `DATABASE_PATH` | Defaults to `/data/app.db` in the image |
| `PORT` | 8080 |
| `PIPER_URL`, `PIPER_KEY` | Where Piper is, and our key there (its `EMBED_CHEESE`). Without both there are no video calls |
| `INSECURE_COOKIES` | Set to drop `Secure` from the cookie when serving plain http |

Piece sets live in `static/pieces/<set>/` (copied from lichess, which lists
their sources and licences in its COPYING.md):

| Set | Source | Licence |
| --- | --- | --- |
| classic | Merida, Armando Hernandez Marroquin | GPLv2+ |
| cheese | RhosGFX, recoloured here | CC0 1.0 |
| toybox | RhosGFX | CC0 1.0 |
| storybook | Fantasy, Maurizio Monge | MIT |
| crystal | Spatial, Maurizio Monge | MIT |
| celtic | Celtic, Maurizio Monge | MIT |
| papercut | Papercut, Nikolay Anzarov | CC BY 4.0 |
| blocks | Totoy, Kosal Sen | CC BY 4.0 |
| glyphs | Kiwen-suwi, neverRare | CC BY 4.0 |
| abstract | Shapes, flugsio | CC BY-SA 4.0 |

Adding a set: drop the twelve SVGs (`wK.svg` … `bP.svg`) in a new folder and
add it to `pieceSets` in `Main.elm`; release builds embed every folder.
