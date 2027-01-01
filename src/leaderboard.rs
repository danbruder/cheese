//! Everyone's record against other people, all time: games won, drawn and
//! lost, and best moves. Ranks come from it (`ladder.rs`).
//! Only games between two people count, not the computer or aborted games.

use anyhow::Result;
use rusqlite::{params, Connection};

#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub id: i64,
    pub name: String,
    pub claimed: bool,
    pub wins: i64,
    pub draws: i64,
    /// Won, drawn or lost.
    pub games: i64,
    /// Best moves in all of them (the ones counted so far).
    pub best: i64,
}

impl Record {
    pub fn empty(id: i64, name: &str, claimed: bool) -> Record {
        Record { id, name: name.into(), claimed, wins: 0, draws: 0, games: 0, best: 0 }
    }

    pub fn losses(&self) -> i64 {
        self.games - self.wins - self.draws
    }
}

/// The records of everyone who's finished a game, or of one player, counting
/// games up to and including `until` if it's given.
pub fn records(conn: &Connection, player: Option<i64>, until: Option<&str>) -> Result<Vec<Record>> {
    let side = |me: &str, other: &str, win: &str| {
        let only = if player.is_some() { format!("AND g.{me}_id = ?1") } else { "AND ?1 IS NULL".into() };
        format!(
            "SELECT g.{me}_id AS player, g.{other}_id AS other, g.result = '{win}' AS won, g.result = '1/2-1/2' AS drew, COALESCE(b.{me}, 0) AS best
             FROM games g LEFT JOIN best_moves b ON b.game_id = g.id
             WHERE g.status = 'over' AND g.result IN ('1-0', '0-1', '1/2-1/2') {only}
               AND (?2 IS NULL OR (COALESCE(g.ended_at, g.updated_at), g.id) <=
                                  (SELECT COALESCE(u.ended_at, u.updated_at), u.id FROM games u WHERE u.id = ?2))"
        )
    };
    // A guest who signed in keeps only their games against that account:
    // someone playing themselves.
    let mut st = conn.prepare(&format!(
        "WITH played AS ({} UNION ALL {})
         SELECT p.id, p.name, p.name_key IS NOT NULL, SUM(won), SUM(drew), COUNT(*), SUM(best)
         FROM played JOIN players p ON p.id = player JOIN players o ON o.id = other
         WHERE p.bot IS NULL AND o.bot IS NULL AND o.merged_into IS NOT p.id
         GROUP BY p.id ORDER BY p.name_key, p.id",
        side("white", "black", "1-0"),
        side("black", "white", "0-1"),
    ))?;
    let rows = st.query_map(params![player, until], |r| {
        Ok(Record { id: r.get(0)?, name: r.get(1)?, claimed: r.get(2)?, wins: r.get(3)?, draws: r.get(4)?, games: r.get(5)?, best: r.get(6)? })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use crate::players::{bot, claim, create_guest};

    #[test]
    fn adds_up_games_between_people() {
        let db = Db::temp();
        let c = db.write();
        let [ann, bo, guest, old] = [0; 4].map(|_| create_guest(&c).unwrap().0.id);
        claim(&c, ann, "Ann", "hash").unwrap();
        claim(&c, bo, "Bo", "hash").unwrap();
        c.execute("UPDATE players SET merged_into = ?1 WHERE id = ?2", [ann, old]).unwrap();
        let computer = bot(&c, 1).unwrap();
        for (i, (white, black, status, result)) in [
            (ann, bo, "over", Some("1-0")),
            (bo, ann, "over", Some("0-1")),
            (guest, bo, "over", Some("0-1")),
            (ann, bo, "over", Some("1/2-1/2")),
            // None of these count.
            (ann, bo, "over", Some("*")),
            (ann, bo, "active", None),
            (bo, computer, "over", Some("1-0")),
            (ann, old, "over", Some("1-0")),
        ]
        .into_iter()
        .enumerate()
        {
            c.execute(
                "INSERT INTO games (id, creator_id, white_id, black_id, status, result, created_at, updated_at, ended_at) VALUES (?1, ?2, ?2, ?3, ?4, ?5, '', '', ?6)",
                params![format!("g{i}"), white, black, status, result, format!("2026-01-0{}", i + 1)],
            )
            .unwrap();
        }
        c.execute("INSERT INTO best_moves (game_id, white, black) VALUES ('g0', 3, 1), ('g1', 2, 7)", []).unwrap();
        let of = |player, until| {
            let r = records(&c, Some(player), until).unwrap();
            r.first().map(|r| (r.wins, r.draws, r.losses(), r.best))
        };
        assert_eq!(of(ann, None), Some((2, 1, 0, 10)));
        assert_eq!(of(bo, None), Some((1, 1, 2, 3)));
        assert_eq!(of(guest, None), Some((0, 0, 1, 0)));
        assert_eq!(of(computer, None), None);
        assert_eq!(of(ann, Some("g0")), Some((1, 0, 0, 3)), "up to and including that game");
        let all = records(&c, None, None).unwrap();
        assert_eq!(all.iter().filter(|r| r.claimed).map(|r| r.id).collect::<Vec<_>>(), [ann, bo]);
    }
}
