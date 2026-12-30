//! The leaderboard: each person's wins out of their wins and losses.
//! Only games between two people count (not the computer), and only claimed
//! names are listed: a guest's name isn't theirs, or anyone else's to see.

use anyhow::Result;
use rusqlite::Connection;
use serde::Serialize;

/// Draws and aborted games are left out, so a draw never lowers anyone's score.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Entry {
    pub id: i64,
    pub name: String,
    pub wins: i64,
    /// Won or lost.
    pub games: i64,
}

pub struct Board {
    /// Highest share of games won first; between equals, whoever's played more.
    pub players: Vec<Entry>,
    /// The one asking, guest or not, once they've won or lost a game.
    pub you: Option<Entry>,
}

pub fn board(conn: &Connection, me: i64, limit: usize) -> Result<Board> {
    // A guest who signed in keeps only their games against that account:
    // someone playing themselves.
    let mut st = conn.prepare(
        "WITH played AS (
           SELECT white_id AS player, black_id AS other, result = '1-0' AS won FROM games
           WHERE status = 'over' AND result IN ('1-0', '0-1')
           UNION ALL
           SELECT black_id, white_id, result = '0-1' FROM games
           WHERE status = 'over' AND result IN ('1-0', '0-1')
         )
         SELECT p.id, p.name, SUM(won) AS wins, COUNT(*) AS games, p.name_key IS NOT NULL
         FROM played JOIN players p ON p.id = player JOIN players o ON o.id = other
         WHERE p.bot IS NULL AND o.bot IS NULL AND o.merged_into IS NOT p.id
           AND (p.name_key IS NOT NULL OR p.id = ?1)
         GROUP BY p.id
         ORDER BY 1.0 * wins / games DESC, games DESC, p.name_key",
    )?;
    let rows = st.query_map([me], |r| {
        Ok((Entry { id: r.get(0)?, name: r.get(1)?, wins: r.get(2)?, games: r.get(3)? }, r.get::<_, bool>(4)?))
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
            // None of these count.
            (ann, bo, "over", Some("1/2-1/2")),
            (dee, bo, "over", Some("1/2-1/2")),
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
        let list: Vec<_> = b.players.iter().map(|e| (e.name.as_str(), e.wins, e.games)).collect();
        assert_eq!(list, [("Ann", 2, 2), ("Bo", 1, 3), ("Cy", 0, 1)], "no guests, and nobody with only draws");
        let you = b.you.unwrap();
        assert_eq!((you.wins, you.games), (1, 2), "a guest still sees their own");

        let b = board(&c, cy, 1).unwrap();
        assert_eq!(b.players.len(), 1);
        assert_eq!(b.you.unwrap().name, "Cy", "even off the end of the list");
        assert!(board(&c, computer, 10).unwrap().you.is_none());
    }
}
