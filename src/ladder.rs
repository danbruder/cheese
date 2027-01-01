//! CPP: the scoring system Dan's son made. It ranks players on their overall
//! record: the share of decided games they won, raised by their best moves.
//! All its numbers are at the top.

use anyhow::Result;
use cozy_chess::util::display_uci_move;
use cozy_chess::GameStatus;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::time::Duration;

use crate::chess::Position;
use crate::coach::chances;
use crate::engine::{analyse, is_capture};
use crate::game::{Game, Status};
use crate::leaderboard::{records, Record};
use crate::players;

/// Games (draws too) before you get a rank.
const PLACEMENTS: i64 = 15;

pub struct Rank {
    pub name: &'static str,
    /// The CPP it starts at.
    pub from: f64,
    /// Its picture, `static/badges/{badge}.webp`.
    pub badge: &'static str,
}

const fn rank(name: &'static str, from: f64, badge: &'static str) -> Rank {
    Rank { name, from, badge }
}

const UNRANKED: Rank = rank("Unranked", 0.0, "unranked");

pub const RANKS: &[Rank] = &[
    rank("Bronze I", 0.0, "bronze-i"),
    rank("Bronze II", 30.0, "bronze-ii"),
    rank("Bronze III", 40.0, "bronze-iii"),
    rank("Silver I", 50.0, "silver-i"),
    rank("Silver II", 60.0, "silver-ii"),
    rank("Silver III", 65.0, "silver-iii"),
    rank("Gold I", 70.0, "gold-i"),
    rank("Gold II", 75.0, "gold-ii"),
    rank("Platinum I", 80.0, "platinum-i"),
    rank("Platinum II", 90.0, "platinum-ii"),
    rank("Full Platinum", 98.0, "full-platinum"),
    // One badge for both.
    rank("Perfect (100%+)", 100.0, "perfect"),
    rank("Perfect (100%++)", 105.0, "perfect"),
    rank("Perfect Plus (Above100)", 110.0, "perfect-plus"),
    rank("Above & Beyond", 130.0, "above-and-beyond"),
    rank("Ultimate Phase", 180.0, "ultimate-phase"),
];

/// base x (1 + 0.005 x best moves / losses), where base is the percentage of
/// wins out of wins and losses, and no losses count as one. Worked out as a
/// single division, so a CPP that's exactly a rank's start gets that rank.
fn cpp(wins: i64, losses: i64, best: i64) -> f64 {
    let decided = wins + losses;
    if decided == 0 {
        return 0.0;
    }
    let losses = losses.max(1);
    (100 * wins * (200 * losses + best)) as f64 / (decided * 200 * losses) as f64
}

impl Record {
    fn cpp(&self) -> f64 {
        cpp(self.wins, self.losses(), self.best)
    }

    /// Where they are in `RANKS`, once they've played enough.
    fn rank(&self) -> Option<usize> {
        let cpp = self.cpp();
        (self.games >= PLACEMENTS).then(|| RANKS.iter().rposition(|r| r.from <= cpp).unwrap_or(0))
    }

    fn json(&self) -> Value {
        let cpp = self.cpp();
        let rank = self.rank();
        // How far along to the next rank (0 to 100), and what's missing.
        let (progress, next) = match rank {
            None => {
                let left = PLACEMENTS - self.games;
                (100.0 * self.games as f64 / PLACEMENTS as f64, format!("{left} more game{} to get a rank", if left == 1 { "" } else { "s" }))
            }
            Some(r) => match RANKS.get(r + 1) {
                Some(n) => {
                    let missing = ((n.from - cpp) * 100.0).ceil() / 100.0;
                    (100.0 * (cpp - RANKS[r].from) / (n.from - RANKS[r].from), format!("{missing:.2}% more to reach {}", n.name))
                }
                None => (100.0, "The top rank. There's nowhere left to climb!".into()),
            },
        };
        json!({
            "id": self.id, "name": self.name,
            "wins": self.wins, "draws": self.draws, "losses": self.losses(), "best": self.best,
            "cpp": format!("{cpp:.2}"), "rank": rank_json(rank), "ranked": rank.is_some(),
            "progress": progress, "next": next,
        })
    }
}

fn rank_json(rank: Option<usize>) -> Value {
    let r = rank.map_or(&UNRANKED, |i| &RANKS[i]);
    json!({"name": r.name, "badge": r.badge})
}

// ------------------------------------------------------------ best moves

/// A best move has to beat every other by this much of a chance of winning.
/// Our engine is right about those; closer than this, it's often not (checked
/// against Stockfish). It comes to about one a game each.
const CLEARLY: f64 = 0.08;
/// How long the engine looks at each position, and how deep.
const THINK: Duration = Duration::from_millis(150);
const DEPTH: i32 = 8;

/// Whether playing `uci` from `pos` was a best move: checkmate, or the
/// engine's choice when nothing else came close. Taking straight back and
/// having no choice don't count.
fn is_best(pos: &Position, uci: &str) -> bool {
    let board = pos.board();
    let mut after = pos.clone();
    if after.play(uci).is_err() {
        return false;
    }
    if after.board().status() == GameStatus::Won {
        return true;
    }
    let lines = analyse(board, pos.hashes(), THINK, DEPTH);
    let [(best, score), (_, second), ..] = lines[..] else { return false };
    let takes_back = pos.moves.last().and_then(|m| m.get(2..4)) == Some(&best.to.to_string()[..]) && is_capture(board, best);
    display_uci_move(board, best).to_string() == uci && !takes_back && chances(score) - chances(second) >= CLEARLY
}

/// How many best moves each side made (white, black). Slow: seconds of engine
/// time, so never on the async threads.
pub fn best_moves(moves: &[String]) -> (i64, i64) {
    let mut found = [0, 0];
    let mut pos = Position::default();
    for (i, uci) in moves.iter().enumerate() {
        if is_best(&pos, uci) {
            found[i % 2] += 1;
        }
        if pos.play(uci).is_err() {
            break;
        }
    }
    (found[0], found[1])
}

/// Whether a game counts: finished, between two people.
pub fn counts(g: &Game) -> bool {
    g.status == Status::Over && g.bot.is_none() && g.white.is_some() && g.black.is_some() && g.result.as_deref() != Some("*")
}

/// Games whose best moves haven't been counted, newest first: ones from
/// before there was a ranking, and any a restart cut short.
pub fn waiting(conn: &Connection) -> Result<Vec<String>> {
    let mut st = conn.prepare(
        "SELECT g.id FROM games g JOIN players w ON w.id = g.white_id JOIN players b ON b.id = g.black_id
         WHERE g.status = 'over' AND g.result IN ('1-0', '0-1', '1/2-1/2') AND w.bot IS NULL AND b.bot IS NULL
           AND NOT EXISTS (SELECT 1 FROM best_moves m WHERE m.game_id = g.id)
         ORDER BY COALESCE(g.ended_at, g.updated_at) DESC",
    )?;
    let rows = st.query_map([], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Saves what `best_moves` found.
pub fn save_best(conn: &Connection, game: &str, white: i64, black: i64) -> Result<()> {
    conn.execute("INSERT OR IGNORE INTO best_moves (game_id, white, black) VALUES (?1, ?2, ?3)", params![game, white, black])?;
    Ok(())
}

// ------------------------------------------------------------ what people see

fn record(conn: &Connection, id: i64, name: &str, claimed: bool) -> Result<Record> {
    Ok(records(conn, Some(id), None)?.pop().unwrap_or_else(|| Record::empty(id, name, claimed)))
}

/// The rank to show by a player's name.
pub fn rank_of(conn: &Connection, player: i64) -> Result<Value> {
    Ok(rank_json(record(conn, player, "", false)?.rank()))
}

/// What a finished game did for a player's CPP and rank. None if it didn't
/// count. `best` is null until the engine has been through it.
pub fn game_score(conn: &Connection, g: &Game, player: i64) -> Result<Option<Value>> {
    let Some(side) = g.side_of(player).filter(|_| counts(g)) else { return Ok(None) };
    let Some(after) = records(conn, Some(player), Some(&g.id))?.pop() else { return Ok(None) };
    let best: Option<i64> = conn
        .query_row("SELECT CASE ?2 WHEN 'white' THEN white ELSE black END FROM best_moves WHERE game_id = ?1", params![g.id, side.name()], |r| r.get(0))
        .optional()?;
    let result = match (g.result.as_deref(), side.name()) {
        (Some("1-0"), "white") | (Some("0-1"), "black") => "won",
        (Some("1-0" | "0-1"), _) => "lost",
        _ => "drew",
    };
    let before = Record {
        wins: after.wins - (result == "won") as i64,
        draws: after.draws - (result == "drew") as i64,
        games: after.games - 1,
        best: after.best - best.unwrap_or(0),
        ..after.clone()
    };
    let (was, is) = (before.rank(), after.rank());
    Ok(Some(json!({
        "result": result,
        "best": best,
        "cpp": format!("{:.2}", after.cpp()),
        // Nothing to compare a first game with.
        "change": (before.games > 0).then(|| {
            let c = ((after.cpp() - before.cpp()) * 100.0).round() / 100.0;
            if c == 0.0 { "no change".to_string() } else { format!("{c:+.2}%") }
        }),
        "rank": rank_json(is),
        "placed": was.is_none() && is.is_some(),
        "up": was.is_some() && is > was,
        "placement": is.is_none().then(|| format!("Placement game {} of {PLACEMENTS}", after.games)),
    })))
}

/// The leaderboard: claimed names, highest CPP first, then those still in
/// their placements, nearest to a rank first. And you, and all the ranks.
pub fn view(conn: &Connection, me: i64, my_name: &str, limit: usize) -> Result<Value> {
    let mut all = records(conn, None, None)?;
    let you = all.iter().find(|r| r.id == me).cloned().unwrap_or_else(|| Record::empty(me, my_name, false));
    all.retain(|r| r.claimed);
    all.sort_by(|a, b| {
        let ranked = |r: &Record| r.rank().is_some();
        let by_cpp = b.cpp().total_cmp(&a.cpp());
        let by_games = b.games.cmp(&a.games);
        ranked(b).cmp(&ranked(a)).then(if ranked(a) { by_cpp.then(by_games) } else { by_games.then(by_cpp) })
    });
    all.truncate(limit);
    Ok(json!({
        "players": all.iter().map(Record::json).collect::<Vec<_>>(),
        "you": you.json(),
        "ranks": RANKS.iter().enumerate().map(|(i, r)| json!({
            "rank": rank_json(Some(i)),
            "from": if i == 0 { format!("below {}%", RANKS[1].from) } else { format!("from {}%", r.from) },
        })).collect::<Vec<_>>(),
    }))
}

/// A player's page. Only for claimed names (and yourself): a guest's name
/// isn't anyone else's to see.
pub fn player(conn: &Connection, me: i64, id: i64) -> Result<Option<Value>> {
    let Some(p) = players::get(conn, id)?.filter(|p| p.claimed() || p.id == me) else { return Ok(None) };
    Ok(Some(record(conn, id, &p.name, true)?.json()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chess::Side;
    use crate::db::Db;
    use crate::players::{claim, create_guest};

    fn on(wins: i64, losses: i64, draws: i64, best: i64) -> (String, &'static str) {
        let r = Record { wins, draws, games: wins + losses + draws, best, ..Record::empty(1, "A", true) };
        (format!("{:.2}%", r.cpp()), r.rank().map_or(UNRANKED.name, |i| RANKS[i].name))
    }

    /// The system's own "check your work".
    #[test]
    fn its_examples() {
        assert_eq!(on(12, 1, 2, 0), ("92.31%".into(), "Platinum II"));
        assert_eq!(on(12, 1, 2, 20), ("101.54%".into(), "Perfect (100%+)"));
        assert_eq!(on(15, 0, 0, 100), ("150.00%".into(), "Above & Beyond"));
    }

    #[test]
    fn edges() {
        assert_eq!(on(14, 0, 0, 0).1, "Unranked");
        assert_eq!(on(13, 0, 2, 0).1, "Perfect (100%+)", "draws count as games");
        assert_eq!(on(0, 0, 15, 9), ("0.00%".into(), "Bronze I"), "nothing but draws");
        assert_eq!(on(0, 20, 0, 50).1, "Bronze I");
        // Exactly where each rank starts, and just under, with 1000 decided
        // games, or 100 wins and best moves for the ones past 100%.
        for (i, r) in RANKS.iter().enumerate().skip(1) {
            let (at, under) = if r.from <= 100.0 {
                let wins = r.from as i64 * 10;
                (on(wins, 1000 - wins, 0, 0), on(wins - 1, 1001 - wins, 0, 0))
            } else {
                let best = (r.from as i64 - 100) * 2;
                (on(100, 0, 0, best), on(100, 0, 0, best - 1))
            };
            assert_eq!((at.1, under.1), (r.name, RANKS[i - 1].name));
        }
        assert!(RANKS.is_sorted_by(|a, b| a.from < b.from));
        for r in RANKS.iter().chain([&UNRANKED]) {
            let path = format!("{}/static/badges/{}.webp", env!("CARGO_MANIFEST_DIR"), r.badge);
            assert!(std::path::Path::new(&path).exists(), "{path}");
        }
    }

    fn play(conn: &Connection, n: usize, white: i64, black: i64, result: &str, best: Option<(i64, i64)>) -> Game {
        let mut g = Game::new(white, Side::White, None);
        g.join(black).unwrap();
        g.id = format!("g{n:02}");
        g.status = Status::Over;
        g.result = Some(result.into());
        g.save(conn).unwrap();
        conn.execute("UPDATE games SET ended_at = ?1 WHERE id = ?2", params![format!("2026-01-{n:02}"), g.id]).unwrap();
        if let Some((w, b)) = best {
            save_best(conn, &g.id, w, b).unwrap();
        }
        g
    }

    #[test]
    fn games_move_your_cpp() {
        let db = Db::temp();
        let c = db.write();
        let [ann, bo, guest] = [0; 3].map(|_| create_guest(&c).unwrap().0.id);
        claim(&c, ann, "Ann", "hash").unwrap();
        claim(&c, bo, "Bo", "hash").unwrap();
        let first = play(&c, 1, ann, bo, "1-0", None);
        let s = game_score(&c, &first, ann).unwrap().unwrap();
        assert_eq!((&s["best"], &s["change"], &s["cpp"]), (&Value::Null, &Value::Null, &json!("100.00")));
        assert_eq!(s["placement"], "Placement game 1 of 15");
        assert_eq!(waiting(&c).unwrap(), ["g01"]);
        save_best(&c, "g01", 2, 0).unwrap();
        assert!(waiting(&c).unwrap().is_empty());
        for n in 2..=14 {
            play(&c, n, ann, bo, "1-0", Some((0, 1)));
        }
        let placed = play(&c, 15, ann, bo, "0-1", Some((0, 0)));
        let s = game_score(&c, &placed, ann).unwrap().unwrap();
        // 14 of 15 won, 2 best moves over 1 loss: 93.33 x 1.01.
        assert_eq!((&s["cpp"], &s["change"], &s["placed"], &s["up"]), (&json!("94.27"), &json!("-6.73%"), &json!(true), &json!(false)));
        assert_eq!((&s["result"], &s["rank"]["name"]), (&json!("lost"), &json!("Platinum II")));
        // The first game still says what it did then.
        assert_eq!(game_score(&c, &first, ann).unwrap().unwrap()["cpp"], "101.00");
        let up = play(&c, 16, ann, guest, "1-0", Some((20, 0)));
        let s = game_score(&c, &up, ann).unwrap().unwrap();
        assert_eq!((&s["up"], &s["placed"], &s["rank"]["name"]), (&json!(true), &json!(false), &json!("Perfect (100%+)")));
        assert!(game_score(&c, &up, bo).unwrap().is_none(), "not their game");

        let v = view(&c, guest, "Guest", 10).unwrap();
        let names: Vec<_> = v["players"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["Ann", "Bo"]);
        assert_eq!((&v["you"]["ranked"], &v["you"]["next"]), (&json!(false), &json!("14 more games to get a rank")));
        assert_eq!(rank_of(&c, bo).unwrap()["name"], "Bronze I");
        assert_eq!(player(&c, guest, ann).unwrap().unwrap()["best"], 22);
        assert!(player(&c, ann, guest).unwrap().is_none(), "guests have no page");
        assert!(player(&c, guest, guest).unwrap().is_some(), "but their own");
        assert!(player(&c, ann, 999).unwrap().is_none());
    }

    #[test]
    fn best_moves_stand_out() {
        let at = |moves: &str| Position::replay(&moves.split(' ').map(String::from).collect::<Vec<_>>()).unwrap();
        // Scholar's mate, or missing it.
        let p = at("e2e4 e7e5 f1c4 b8c6 d1h5 g8f6");
        assert!(is_best(&p, "h5f7"));
        assert!(!is_best(&p, "b1c3"));
        // Nothing stands out on move one.
        assert!(!is_best(&Position::default(), "e2e4"));
        // Taking a queen left hanging does; taking straight back doesn't.
        assert!(!is_best(&at("e2e4 e7e5 d1h5 b8c6 a2a3 g8f6 h5e5"), "c6e5"));
        assert!(is_best(&at("e2e4 b8c6 d1h5 g8f6 a2a3"), "f6h5"));
        let moves: Vec<String> = "e2e4 e7e5 f1c4 b8c6 d1h5 g8f6 h5f7".split(' ').map(String::from).collect();
        assert!(best_moves(&moves).0 >= 1);
    }
}
