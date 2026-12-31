//! The all-time leaderboard: the share of games each person has won, a draw
//! being half a win (`ladder.rs` has the season's points and ranks).
//! Only games between two people count (not the computer), and only claimed
//! names are listed: a guest's name isn't theirs, or anyone else's to see.

use anyhow::Result;
use rusqlite::Connection;
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Entry {
    pub id: i64,
    pub name: String,
    pub wins: i64,
    pub draws: i64,
    /// Won, drawn or lost (not aborted).
    pub games: i64,
}

pub struct Board {
    /// Highest share of games won first; between equals, whoever's played more.
    pub players: Vec<Entry>,
    /// The one asking, guest or not, once they've finished a game.
    pub you: Option<Entry>,
}

pub fn board(conn: &Connection, me: i64, limit: usize) -> Result<Board> {
    // A guest who signed in keeps only their games against that account:
    // someone playing themselves.
    let mut st = conn.prepare(
        "WITH played AS (
           SELECT white_id AS player, black_id AS other, result = '1-0' AS won, result = '1/2-1/2' AS drew FROM games
           WHERE status = 'over' AND result IN ('1-0', '0-1', '1/2-1/2')
           UNION ALL
           SELECT black_id, white_id, result = '0-1', result = '1/2-1/2' FROM games
           WHERE status = 'over' AND result IN ('1-0', '0-1', '1/2-1/2')
         )
         SELECT p.id, p.name, SUM(won) AS wins, SUM(drew) AS draws, COUNT(*) AS games, p.name_key IS NOT NULL
         FROM played JOIN players p ON p.id = player JOIN players o ON o.id = other
         WHERE p.bot IS NULL AND o.bot IS NULL AND o.merged_into IS NOT p.id
           AND (p.name_key IS NOT NULL OR p.id = ?1)
         GROUP BY p.id
         ORDER BY (wins + 0.5 * draws) / games DESC, games DESC, p.name_key",
    )?;
    let rows = st.query_map([me], |r| {
        Ok((Entry { id: r.get(0)?, name: r.get(1)?, wins: r.get(2)?, draws: r.get(3)?, games: r.get(4)? }, r.get::<_, bool>(5)?))
    })?;
    let mut board = Board { players: vec![], you: None };
    for row in rows {
        let (entry, claimed) = row?;
        if entry.id == me {
            board.you = Some(entry.clone());
        }
        if claimed && board.players.len() < limit {
            board.players.push(entry);
        }
    }
    Ok(board)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use crate::players::{bot, claim, create_guest};

    #[test]
    fn ranks_by_share_of_games_won() {
        let db = Db::temp();
        let c = db.write();
        let [ann, bo, cy, dee, guest, old] = [0; 6].map(|_| create_guest(&c).unwrap().0.id);
        for (id, name) in [(ann, "Ann"), (bo, "Bo"), (cy, "Cy"), (dee, "Dee")] {
            claim(&c, id, name, "hash").unwrap();
        }
        c.execute("UPDATE players SET merged_into = ?1 WHERE id = ?2", [ann, old]).unwrap();
        let computer = bot(&c, 1).unwrap();
        for (i, (white, black, status, result)) in [
            (ann, bo, "over", Some("1-0")),
            (bo, ann, "over", Some("0-1")),
            (guest, bo, "over", Some("0-1")),
            (cy, guest, "over", Some("0-1")),
            (dee, bo, "over", Some("1/2-1/2")),
            // None of these count.
            (ann, bo, "over", Some("*")),
            (ann, bo, "active", None),
            (cy, computer, "over", Some("1-0")),
            (ann, old, "over", Some("1-0")),
        ]
        .into_iter()
        .enumerate()
        {
            c.execute(
                "INSERT INTO games (id, creator_id, white_id, black_id, status, result, created_at, updated_at) VALUES (?1, ?2, ?2, ?3, ?4, ?5, '', '')",
                rusqlite::params![format!("g{i}"), white, black, status, result],
            )
            .unwrap();
        }
        let b = board(&c, guest, 10).unwrap();
        let list: Vec<_> = b.players.iter().map(|e| (e.name.as_str(), e.wins, e.draws, e.games)).collect();
        assert_eq!(list, [("Ann", 2, 0, 2), ("Dee", 0, 1, 1), ("Bo", 1, 1, 4), ("Cy", 0, 0, 1)], "no guests, and a draw is half a win");
        let you = b.you.unwrap();
        assert_eq!((you.wins, you.games), (1, 2), "a guest still sees their own");

        let b = board(&c, cy, 1).unwrap();
        assert_eq!(b.players.len(), 1);
        assert_eq!(b.you.unwrap().name, "Cy", "even off the end of the list");
        assert!(board(&c, computer, 10).unwrap().you.is_none());
    }
}
