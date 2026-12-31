//! The ladder: points for every finished game between two people, and the
//! rank they add up to. Points only go up during a season, and each season
//! starts everyone at 0. All the numbers to tune are at the top.

use anyhow::Result;
use chrono::Datelike;
use cozy_chess::util::display_uci_move;
use cozy_chess::GameStatus;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::time::Duration;

use crate::chess::{Position, Side};
use crate::coach::chances;
use crate::engine::{analyse, is_capture};
use crate::game::{Game, Status};
use crate::leaderboard;
use crate::players;

const WIN: i64 = 30;
const DRAW: i64 = 20;
const LOSS: i64 = 10;
/// A best move is a point each, up to this many a game.
const MAX_BEST: i64 = 5;
/// The winner's bonus for each main rank the loser was above them.
const UNDERDOG: i64 = 5;
const MAX_UNDERDOG: i64 = 15;
/// A loss or draw counts if the game got this far (or ended by checkmate or
/// stalemate). A move is a turn each, as they're numbered on the move list.
const MIN_MOVES: usize = 20;

/// A best move has to beat every other by this much of a chance of winning.
/// Our engine is right about those; closer than this, it's often not (checked
/// against Stockfish), and nearly everyone would get all five points.
const CLEARLY: f64 = 0.08;
/// How long the engine looks at each position, and how deep.
const THINK: Duration = Duration::from_millis(150);
const DEPTH: i32 = 8;

pub struct Rank {
    pub name: &'static str,
    /// The points it starts at.
    pub from: i64,
    /// Its picture, `static/badges/{badge}.webp`.
    pub badge: &'static str,
    /// Which main rank it's part of, from 0 (for the underdog bonus).
    main: i64,
}

const fn rank(name: &'static str, from: i64, badge: &'static str, main: i64) -> Rank {
    Rank { name, from, badge, main }
}

pub const RANKS: &[Rank] = &[
    rank("Bronze I", 0, "bronze-i", 0),
    rank("Bronze II", 50, "bronze-ii", 0),
    rank("Bronze III", 100, "bronze-iii", 0),
    rank("Silver I", 150, "silver-i", 1),
    rank("Silver II", 215, "silver-ii", 1),
    rank("Silver III", 280, "silver-iii", 1),
    rank("Gold I", 350, "gold-i", 2),
    rank("Gold II", 475, "gold-ii", 2),
    rank("Platinum I", 600, "platinum-i", 3),
    rank("Platinum II", 725, "platinum-ii", 3),
    rank("Full Platinum", 850, "full-platinum", 4),
    // One badge for both.
    rank("Perfect I", 1100, "perfect", 5),
    rank("Perfect II", 1250, "perfect", 5),
    rank("Perfect Plus", 1400, "perfect-plus", 6),
    rank("Above & Beyond", 1700, "above-and-beyond", 7),
    rank("Ultimate Phase", 2000, "ultimate-phase", 8),
];

/// Where these points are in `RANKS`.
fn rank_at(points: i64) -> usize {
    RANKS.iter().rposition(|r| r.from <= points).unwrap_or(0)
}

fn rank_json(r: &Rank) -> Value {
    json!({"name": r.name, "badge": r.badge, "from": r.from})
}

// ------------------------------------------------------------ seasons

/// A season is a quarter of the year (UTC), numbered from the first of 2027.
/// The ladder began a little before that, which counts as season 1.
fn season_in(year: i32, month0: u32) -> i64 {
    ((year as i64 - 2027) * 4 + month0 as i64 / 3 + 1).max(1)
}

pub fn season() -> i64 {
    let now = chrono::Utc::now();
    season_in(now.year(), now.month0())
}

/// The last day of a season, as people say it.
fn season_ends(season: i64) -> String {
    let day = ["March 31", "June 30", "September 30", "December 31"][((season - 1) % 4) as usize];
    format!("{day}, {}", 2027 + (season - 1) / 4)
}

// ------------------------------------------------------------ points

/// (result, points for it, underdog bonus) for a side, given both players'
/// points before the game.
fn points(result: &str, reason: &str, plies: usize, side: Side, mine: i64, theirs: i64) -> (&'static str, i64, i64) {
    let finished = matches!(reason, "checkmate" | "stalemate") || plies.div_ceil(2) >= MIN_MOVES;
    let won = match result {
        "1-0" => side == Side::White,
        "0-1" => side == Side::Black,
        _ => return ("draw", if finished { DRAW } else { 0 }, 0),
    };
    if !won {
        return ("loss", if finished { LOSS } else { 0 }, 0);
    }
    let above = RANKS[rank_at(theirs)].main - RANKS[rank_at(mine)].main;
    ("win", WIN, (above * UNDERDOG).clamp(0, MAX_UNDERDOG))
}

pub fn total(conn: &Connection, player: i64, season: i64) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT COALESCE(SUM(base + bonus + COALESCE(best, 0)), 0) FROM scores WHERE player_id = ?1 AND season = ?2",
        [player, season],
        |r| r.get(0),
    )?)
}

/// Gives both players their points for a game that just ended, all but the
/// best moves (`count_best`). Only for games between two people, and only
/// once a game. True if there are best moves to count.
pub fn score(conn: &Connection, g: &Game, season: i64) -> Result<bool> {
    let (Some(white), Some(black), Some(result)) = (g.white, g.black, g.result.as_deref()) else { return Ok(false) };
    if g.status != Status::Over || g.bot.is_some() || result == "*" || white == black {
        return Ok(false);
    }
    let (w, b) = (total(conn, white, season)?, total(conn, black, season)?);
    let mut waiting = false;
    for (side, player, mine, theirs) in [(Side::White, white, w, b), (Side::Black, black, b, w)] {
        let (outcome, base, bonus) = points(result, g.reason.as_deref().unwrap_or(""), g.pos.moves.len(), side, mine, theirs);
        // Nothing for the game means nothing for its moves either.
        let best = (base == 0).then_some(0);
        waiting |= best.is_none();
        conn.execute(
            "INSERT OR IGNORE INTO scores (game_id, player_id, season, result, base, bonus, best) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![g.id, player, season, outcome, base, bonus, best],
        )?;
    }
    Ok(waiting)
}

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

/// Each side's points for best moves (white, black). Slow: seconds of engine
/// time, so never on the async threads.
pub fn best_moves(moves: &[String]) -> (i64, i64) {
    let mut found = [0, 0];
    let mut pos = Position::default();
    for (i, uci) in moves.iter().enumerate() {
        let side = i % 2;
        if found[side] < MAX_BEST && is_best(&pos, uci) {
            found[side] += 1;
        }
        if pos.play(uci).is_err() {
            break;
        }
    }
    (found[0], found[1])
}

/// Games whose best moves haven't been counted, e.g. after a restart.
pub fn waiting(conn: &Connection) -> Result<Vec<String>> {
    let mut st = conn.prepare("SELECT DISTINCT game_id FROM scores WHERE best IS NULL")?;
    let rows = st.query_map([], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Saves what `best_moves` found.
pub fn save_best(conn: &Connection, game: &str, white: i64, black: i64) -> Result<()> {
    conn.execute(
        "UPDATE scores SET best = CASE player_id WHEN (SELECT white_id FROM games WHERE id = ?1) THEN ?2 ELSE ?3 END
         WHERE game_id = ?1 AND best IS NULL",
        params![game, white, black],
    )?;
    Ok(())
}

/// A guest signed in to an account: their points move there, except from
/// games between the two, which were someone playing themselves.
pub fn merge(conn: &Connection, guest: i64, into: i64) -> Result<()> {
    conn.execute(
        "DELETE FROM scores WHERE player_id IN (?1, ?2) AND game_id IN (
           SELECT game_id FROM scores WHERE player_id = ?1 INTERSECT SELECT game_id FROM scores WHERE player_id = ?2)",
        [guest, into],
    )?;
    conn.execute("UPDATE scores SET player_id = ?2 WHERE player_id = ?1", [guest, into])?;
    Ok(())
}

// ------------------------------------------------------------ what people see

/// The rank to show by a player's name.
pub fn rank_of(conn: &Connection, player: i64) -> Result<Value> {
    Ok(rank_json(&RANKS[rank_at(total(conn, player, season())?)]))
}

/// What a player got from a game, and where it took them. None if the game
/// didn't count.
pub fn game_score(conn: &Connection, game: &str, player: i64) -> Result<Option<Value>> {
    let row = conn
        .query_row(
            "SELECT s.result, s.base, s.bonus, s.best,
                    (SELECT SUM(base + bonus + COALESCE(best, 0)) FROM scores t
                     WHERE t.player_id = s.player_id AND t.season = s.season AND t.id <= s.id)
             FROM scores s WHERE s.game_id = ?1 AND s.player_id = ?2",
            params![game, player],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, Option<i64>>(3)?, r.get::<_, i64>(4)?)),
        )
        .optional()?;
    Ok(row.map(|(result, base, bonus, best, total)| {
        let points = base + bonus + best.unwrap_or(0);
        let rank = rank_at(total);
        json!({
            "result": result, "base": base, "bonus": bonus, "best": best, "points": points,
            "total": total, "rank": rank_json(&RANKS[rank]), "up": rank > rank_at(total - points),
        })
    }))
}

struct Standing {
    id: i64,
    name: String,
    claimed: bool,
    points: i64,
    wins: i64,
    draws: i64,
    games: i64,
}

impl Standing {
    /// Nothing played this season.
    fn new(id: i64, name: &str, claimed: bool) -> Standing {
        Standing { id, name: name.into(), claimed, points: 0, wins: 0, draws: 0, games: 0 }
    }

    /// The share of games won, a draw being half a win (as `leaderboard.rs`).
    fn percent(&self) -> i64 {
        if self.games == 0 {
            return 0;
        }
        (100.0 * (self.wins as f64 + 0.5 * self.draws as f64) / self.games as f64).round() as i64
    }

    fn json(&self) -> Value {
        let rank = rank_at(self.points);
        json!({
            "id": self.id, "name": self.name, "points": self.points, "games": self.games, "percent": self.percent(),
            "rank": rank_json(&RANKS[rank]), "next": RANKS.get(rank + 1).map(rank_json),
        })
    }
}

/// Everyone with a game this season, most points first.
fn standings(conn: &Connection, season: i64) -> Result<Vec<Standing>> {
    let mut st = conn.prepare(
        "SELECT p.id, p.name, p.name_key IS NOT NULL, SUM(base + bonus + COALESCE(best, 0)) AS points,
                SUM(result = 'win') AS wins, SUM(result = 'draw') AS draws, COUNT(*) AS games
         FROM scores s JOIN players p ON p.id = s.player_id WHERE s.season = ?1
         GROUP BY p.id ORDER BY points DESC, (wins + 0.5 * draws) / games DESC, p.name_key, p.id",
    )?;
    let rows = st.query_map([season], |r| {
        Ok(Standing { id: r.get(0)?, name: r.get(1)?, claimed: r.get(2)?, points: r.get(3)?, wins: r.get(4)?, draws: r.get(5)?, games: r.get(6)? })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// This season's ladder (claimed names only), where you are, and who won the
/// seasons before (more than one if they finished level).
pub fn view(conn: &Connection, me: i64, my_name: &str, season: i64, limit: usize) -> Result<Value> {
    let mut all = standings(conn, season)?;
    let nobody = Standing::new(me, my_name, false);
    let you = all.iter().find(|s| s.id == me).unwrap_or(&nobody).json();
    // Anyone who's ever finished a game has a rank, if only the first one.
    for e in leaderboard::board(conn, me, limit)?.players {
        if !all.iter().any(|s| s.id == e.id) {
            all.push(Standing::new(e.id, &e.name, true));
        }
    }
    let mut champions = vec![];
    for past in (1..season).rev() {
        let mut then = standings(conn, past)?;
        then.retain(|s| s.claimed && s.points > 0);
        let top = then.first().map(|s| s.points);
        for s in then.iter().filter(|s| Some(s.points) == top) {
            champions.push(json!({"season": past, "name": s.name, "points": s.points, "rank": rank_json(&RANKS[rank_at(s.points)])}));
        }
    }
    Ok(json!({
        "season": season,
        "ends": season_ends(season),
        "players": all.iter().filter(|s| s.claimed).take(limit).map(Standing::json).collect::<Vec<_>>(),
        "you": you,
        "ranks": RANKS.iter().map(rank_json).collect::<Vec<_>>(),
        "champions": champions,
    }))
}

/// A player's page: this season, all time, and the seasons before. Only for
/// claimed names (and yourself): a guest's name isn't anyone else's to see.
pub fn player(conn: &Connection, me: i64, id: i64, season: i64) -> Result<Option<Value>> {
    let Some(p) = players::get(conn, id)?.filter(|p| p.claimed() || p.id == me) else { return Ok(None) };
    let now = standings(conn, season)?.into_iter().find(|s| s.id == id).unwrap_or_else(|| Standing::new(id, &p.name, true));
    let mut past = vec![];
    for n in (1..season).rev() {
        let then = standings(conn, n)?;
        let top = then.iter().filter(|s| s.claimed).map(|s| s.points).max();
        if let Some(s) = then.iter().find(|s| s.id == id) {
            let champion = s.claimed && s.points > 0 && Some(s.points) == top;
            past.push(json!({"season": n, "points": s.points, "rank": rank_json(&RANKS[rank_at(s.points)]), "champion": champion}));
        }
    }
    Ok(Some(json!({
        "season": season,
        "standing": now.json(),
        "allTime": leaderboard::board(conn, id, 0)?.you,
        "past": past,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use crate::players::{claim, create_guest};

    fn over(id: &str, white: i64, black: i64, result: &str, reason: &str, plies: usize) -> Game {
        let mut g = Game::new(white, Side::White, None);
        g.join(black).unwrap();
        g.id = id.into();
        // Only how many there are matters.
        g.pos.moves = vec!["e2e4".into(); plies];
        g.status = Status::Over;
        g.result = Some(result.into());
        g.reason = Some(reason.into());
        g
    }

    fn people<const N: usize>(conn: &Connection) -> [i64; N] {
        [0; N].map(|_| create_guest(conn).unwrap().0.id)
    }

    fn play(conn: &Connection, g: &Game, season: i64, best: (i64, i64)) {
        g.save(conn).unwrap();
        score(conn, g, season).unwrap();
        save_best(conn, &g.id, best.0, best.1).unwrap();
    }

    fn give(conn: &Connection, id: &str, player: i64, other: i64, points: i64) {
        over(id, player, other, "1-0", "checkmate", 9).save(conn).unwrap();
        conn.execute(
            "INSERT INTO scores (game_id, player_id, season, result, base, bonus, best) VALUES (?1, ?2, 1, 'win', ?3, 0, 0)",
            params![id, player, points],
        )
        .unwrap();
    }

    /// Dan's first check: 12 wins, 1 loss, 2 draws = 410 points, Gold I.
    #[test]
    fn a_season_adds_up() {
        let db = Db::temp();
        let c = db.write();
        let [a, b] = people(&c);
        for i in 0..15 {
            let result = ["0-1", "1/2-1/2", "1/2-1/2"].get(i).unwrap_or(&"1-0");
            // The points before are level or ahead, so no bonuses for `a`.
            play(&c, &over(&format!("g{i}"), a, b, result, "resignation", 60), 1, (0, 0));
        }
        assert_eq!(c.query_row("SELECT SUM(bonus) FROM scores WHERE player_id = ?1", [a], |r| r.get::<_, i64>(0)).unwrap(), 0);
        assert_eq!(total(&c, a, 1).unwrap(), 410);
        assert_eq!(RANKS[rank_at(410)].name, "Gold I");
        // 13 out of 15 with half for draws.
        assert_eq!(view(&c, a, "A", 1, 10).unwrap()["you"]["percent"], 87);
    }

    /// Dan's second: a Bronze player beats a Gold player with 3 best moves.
    #[test]
    fn underdogs_get_a_bonus() {
        let db = Db::temp();
        let c = db.write();
        let [bronze, gold, other] = people(&c);
        give(&c, "start", gold, other, 400);
        play(&c, &over("g", bronze, gold, "1-0", "checkmate", 30), 1, (3, 2));
        let s = game_score(&c, "g", bronze).unwrap().unwrap();
        assert_eq!((&s["points"], &s["bonus"], &s["up"]), (&json!(43), &json!(10), &json!(false)));
        assert_eq!(game_score(&c, "g", gold).unwrap().unwrap()["points"], 12, "no bonus for losing");
        // At most 15, whoever you beat, and none for beating someone lower.
        assert_eq!(points("1-0", "checkmate", 9, Side::White, 0, 5000).2, 15);
        assert_eq!(points("1-0", "checkmate", 9, Side::White, 5000, 0).2, 0);
        assert_eq!(points("1-0", "checkmate", 9, Side::White, 0, 149).2, 0, "sub-ranks don't count");
    }

    /// Dan's third: resigning on move 8 is worth nothing, but the winner still scores.
    #[test]
    fn unfinished_games_only_pay_the_winner() {
        let db = Db::temp();
        let c = db.write();
        let [a, b] = people(&c);
        play(&c, &over("g", a, b, "1-0", "resignation", 15), 1, (5, 5));
        assert_eq!(game_score(&c, "g", b).unwrap().unwrap()["points"], 0, "not even best moves");
        assert_eq!(game_score(&c, "g", a).unwrap().unwrap()["points"], 35);
        let base = |result, reason, plies| points(result, reason, plies, Side::Black, 0, 0).1;
        assert_eq!(base("1/2-1/2", "agreement", 38), 0);
        assert_eq!(base("1/2-1/2", "agreement", 39), 20, "white has played move 20");
        assert_eq!(base("1/2-1/2", "stalemate", 20), 20);
        assert_eq!(base("1-0", "checkmate", 7), 10);
        assert_eq!(base("1-0", "timeout", 12), 0);
    }

    #[test]
    fn only_people_and_only_once() {
        let db = Db::temp();
        let c = db.write();
        let [a, b] = people(&c);
        let mut g = over("bot", a, b, "1-0", "checkmate", 9);
        g.bot = Some((Side::Black, 1));
        g.save(&c).unwrap();
        assert!(!score(&c, &g, 1).unwrap());
        let g = over("off", a, b, "*", "aborted", 1);
        g.save(&c).unwrap();
        assert!(!score(&c, &g, 1).unwrap());
        assert!(game_score(&c, "off", a).unwrap().is_none());
        let g = over("g", a, b, "1-0", "checkmate", 9);
        g.save(&c).unwrap();
        assert!(score(&c, &g, 1).unwrap());
        assert_eq!(waiting(&c).unwrap(), ["g"]);
        save_best(&c, "g", 2, 1).unwrap();
        assert!(waiting(&c).unwrap().is_empty());
        score(&c, &g, 1).unwrap();
        save_best(&c, "g", 5, 5).unwrap();
        assert_eq!((total(&c, a, 1).unwrap(), total(&c, b, 1).unwrap()), (32, 11));
    }

    #[test]
    fn seasons_start_again_and_keep_champions() {
        assert_eq!(season_in(2026, 11), 1, "it began just before the first season");
        assert_eq!((season_in(2027, 0), season_in(2027, 2), season_in(2027, 3), season_in(2028, 0)), (1, 1, 2, 5));
        assert_eq!((season_ends(1), season_ends(6)), ("March 31, 2027".into(), "June 30, 2028".into()));
        let db = Db::temp();
        let c = db.write();
        let [ann, bo, guest] = people(&c);
        claim(&c, ann, "Ann", "hash").unwrap();
        claim(&c, bo, "Bo", "hash").unwrap();
        play(&c, &over("g1", guest, ann, "1-0", "checkmate", 9), 1, (0, 0));
        play(&c, &over("g2", ann, bo, "1-0", "checkmate", 9), 1, (0, 0));
        play(&c, &over("g3", bo, ann, "1-0", "checkmate", 9), 2, (0, 0));
        let v = view(&c, guest, "Guest", 2, 10).unwrap();
        let names: Vec<_> = v["players"].as_array().unwrap().iter().map(|p| (p["name"].as_str().unwrap(), p["points"].as_i64().unwrap())).collect();
        assert_eq!(names, [("Bo", 30), ("Ann", 10)]);
        assert_eq!((&v["you"]["points"], &v["you"]["next"]["name"]), (&json!(0), &json!("Bronze II")));
        assert_eq!(v["champions"].as_array().unwrap().len(), 1);
        assert_eq!((&v["champions"][0]["name"], &v["champions"][0]["points"]), (&json!("Ann"), &json!(40)));
        // Everyone on the leaderboard is there from the start of a season.
        let v = view(&c, guest, "Guest", 3, 10).unwrap();
        let bo_row = v["players"].as_array().unwrap().iter().find(|p| p["name"] == "Bo").unwrap();
        assert_eq!((&bo_row["points"], &bo_row["rank"]["name"]), (&json!(0), &json!("Bronze I")));
        // Their pages.
        let v = player(&c, guest, ann, 2).unwrap().unwrap();
        assert_eq!((&v["standing"]["points"], &v["allTime"]["games"]), (&json!(10), &json!(3)));
        assert_eq!((&v["past"][0]["points"], &v["past"][0]["champion"]), (&json!(40), &json!(true)));
        assert_eq!(player(&c, guest, bo, 2).unwrap().unwrap()["past"][0]["champion"], false);
        assert!(player(&c, ann, guest, 2).unwrap().is_none(), "guests have no page");
        assert!(player(&c, guest, guest, 2).unwrap().is_some(), "but their own");
        assert!(player(&c, ann, 999, 2).unwrap().is_none());
        // Signing in brings the guest's points along.
        merge(&c, guest, bo).unwrap();
        assert_eq!(total(&c, bo, 1).unwrap(), 40);
        // But not from games against yourself.
        merge(&c, bo, ann).unwrap();
        assert_eq!(total(&c, ann, 2).unwrap(), 0);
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

    #[test]
    fn every_badge_is_there() {
        for r in RANKS {
            let path = format!("{}/static/badges/{}.webp", env!("CARGO_MANIFEST_DIR"), r.badge);
            assert!(std::path::Path::new(&path).exists(), "{path}");
        }
        assert!(RANKS.is_sorted_by_key(|r| r.from));
    }
}
