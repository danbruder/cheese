//! The coach. In a coached game against the computer, every move you make is
//! checked by the engine: it scores every move you could have played, says
//! in plain words how yours compared, what it allows and what was better.
//! On your turn it can also give a hint, first a nudge, then the move.
//! Notes are saved per ply, so they survive a reload and a finished game
//! can be read back.

use cozy_chess::util::{display_san_move, display_uci_move, parse_uci_move};
use cozy_chess::{
    get_bishop_moves, get_king_moves, get_knight_moves, get_pawn_attacks, get_rook_moves, BitBoard, Board, Color, GameStatus,
    Move, Piece, Square,
};
use serde_json::{json, Value};
use std::time::Duration;

use crate::chess::{Position, Side};
use crate::engine::{analyse, is_capture, mate_in, value};

/// How long the coach thinks about the move you made, and about the
/// opponent's best answer to it.
const THINK: Duration = Duration::from_millis(900);
const REPLY: Duration = Duration::from_millis(400);
const DEPTH: i32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    Forced,
    Great,
    Best,
    Good,
    Inaccuracy,
    Mistake,
    Blunder,
}

impl Verdict {
    pub fn name(self) -> &'static str {
        match self {
            Verdict::Forced => "forced",
            Verdict::Great => "great",
            Verdict::Best => "best",
            Verdict::Good => "good",
            Verdict::Inaccuracy => "inaccuracy",
            Verdict::Mistake => "mistake",
            Verdict::Blunder => "blunder",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Note {
    /// Plies played once this move is on the board (your first move as
    /// white is ply 1).
    pub ply: usize,
    pub verdict: Verdict,
    pub text: String,
    /// The engine's choice, when it wasn't yours.
    pub best: Option<(String, String)>,
    /// The opponent's best answer to your move, when it's what hurts.
    pub reply: Option<(String, String)>,
    /// White's point of view after your move: centipawns, or mate in n.
    pub eval: i32,
    pub mate: Option<i32>,
}

impl Note {
    pub fn json(&self) -> Value {
        json!({
            "ply": self.ply,
            "verdict": self.verdict.name(),
            "text": self.text,
            "best": self.best.as_ref().map(|(san, uci)| json!({"san": san, "uci": uci})),
            "reply": self.reply.as_ref().map(|(san, uci)| json!({"san": san, "uci": uci})),
            "eval": self.eval,
            "mate": self.mate,
        })
    }
}

#[derive(Clone, Debug)]
pub struct Hint {
    /// Plies played when the hint was asked for (it's stale after a move).
    pub ply: usize,
    pub uci: String,
    pub san: String,
    pub nudge: String,
}

/// Every legal move for the side to move, graded so the board can tint the
/// squares a piece could go to: 0 is the best (or as good), then good,
/// fine, dubious and bad, on the same scale as a note's verdict.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Ranks {
    /// Plies played in the position they're for.
    pub ply: usize,
    /// UCI move -> grade.
    pub moves: std::collections::BTreeMap<String, u8>,
}

impl Ranks {
    pub fn json(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

impl Hint {
    pub fn json(&self) -> Value {
        json!({"ply": self.ply, "uci": self.uci, "san": self.san, "nudge": self.nudge})
    }
}

fn piece_name(p: Piece) -> &'static str {
    match p {
        Piece::Pawn => "pawn",
        Piece::Knight => "knight",
        Piece::Bishop => "bishop",
        Piece::Rook => "rook",
        Piece::Queen => "queen",
        Piece::King => "king",
    }
}

fn san(b: &Board, mv: Move) -> String {
    display_san_move(b, mv).to_string()
}

fn uci(b: &Board, mv: Move) -> String {
    display_uci_move(b, mv).to_string()
}

/// Chances of winning from a score, 0..1. Losing a pawn matters more in a
/// level game than when you're already a rook up.
pub fn chances(score: i32) -> f64 {
    let cp = score.clamp(-2000, 2000) as f64;
    1.0 / (1.0 + (-cp / 300.0).exp())
}

/// Every piece of `by`'s that attacks `sq`.
fn attackers(b: &Board, sq: Square, by: Color) -> BitBoard {
    let occ = b.occupied();
    let theirs = b.colors(by);
    let diag = b.pieces(Piece::Bishop) | b.pieces(Piece::Queen);
    let line = b.pieces(Piece::Rook) | b.pieces(Piece::Queen);
    ((get_pawn_attacks(sq, !by) & b.pieces(Piece::Pawn))
        | (get_knight_moves(sq) & b.pieces(Piece::Knight))
        | (get_bishop_moves(sq, occ) & diag)
        | (get_rook_moves(sq, occ) & line)
        | (get_king_moves(sq) & b.pieces(Piece::King)))
        & theirs
}

/// The piece a move captures (en passant included).
fn captured(b: &Board, mv: Move) -> Option<Piece> {
    if !is_capture(b, mv) {
        return None;
    }
    Some(b.piece_on(mv.to).unwrap_or(Piece::Pawn))
}

/// True when a capture simply wins the piece: it's worth more than the
/// capturer, or nobody can take back.
fn wins_piece(b: &Board, mv: Move) -> bool {
    let Some(victim) = captured(b, mv) else { return false };
    let attacker = b.piece_on(mv.from).unwrap_or(Piece::Pawn);
    if value(victim) > value(attacker) {
        return true;
    }
    let mut after = b.clone();
    after.play_unchecked(mv);
    attackers(&after, mv.to, after.side_to_move()).is_empty()
}

fn gives_check(b: &Board, mv: Move) -> bool {
    let mut after = b.clone();
    after.play_unchecked(mv);
    !after.checkers().is_empty()
}

/// Where you stand, from the mover's point of view.
fn standing(score: i32) -> String {
    if let Some(n) = mate_in(score) {
        return if n > 0 { format!("You have mate in {n}.") } else { format!("They have mate in {}.", -n) };
    }
    let pawns = |cp: i32| {
        let n = ((cp as f64) / 100.0).round() as i32;
        if n <= 1 { "a pawn".to_string() } else { format!("{n} pawns") }
    };
    match score {
        s if s.abs() < 40 => "The position is about level.".into(),
        s if s.abs() < 120 && s > 0 => "You're a little better.".into(),
        s if s.abs() < 120 => "You're a little worse.".into(),
        s if s > 0 => format!("You're ahead by about {}.", pawns(s)),
        s => format!("You're behind by about {}.", pawns(-s)),
    }
}

/// What the opponent's best answer does to you.
fn why_bad(after: &Board, reply: Move, reply_score: i32) -> String {
    let rsan = san(after, reply);
    if let Some(n) = mate_in(reply_score).filter(|&n| n > 0) {
        return if n == 1 {
            format!("It lets them checkmate with {rsan}.")
        } else {
            format!("It allows a forced mate, starting with {rsan}.")
        };
    }
    if let Some(p) = captured(after, reply) {
        let sq = reply.to;
        let hanging = wins_piece(after, reply);
        let name = piece_name(p);
        return if hanging {
            format!("It leaves your {name} on {sq} unprotected: they can take it with {rsan}.")
        } else {
            format!("They answer {rsan}, and the trades leave you behind.")
        };
    }
    if gives_check(after, reply) {
        return format!("They answer {rsan} with check, and it gets awkward for you.");
    }
    format!("They answer {rsan}, and you're worse off.")
}

/// What the better move would have done.
fn why_better(before: &Board, best: Move, best_score: i32) -> String {
    let bsan = san(before, best);
    if let Some(n) = mate_in(best_score).filter(|&n| n > 0) {
        return if n == 1 { format!("{bsan} was checkmate!") } else { format!("{bsan} starts a forced mate in {n}.") };
    }
    if let Some(p) = captured(before, best).filter(|_| wins_piece(before, best)) {
        return format!("{bsan} would have won their {}.", piece_name(p));
    }
    if gives_check(before, best) {
        return format!("{bsan}, with check, was stronger.");
    }
    format!("{bsan} was better.")
}

/// Reviews `uci`, played by the side to move in `pos`. None if it isn't a
/// legal move there.
pub fn review(pos: &Position, uci_move: &str) -> Option<Note> {
    let before = pos.board().clone();
    let mv = parse_uci_move(&before, uci_move).ok().filter(|&m| before.is_legal(m))?;
    let lines = analyse(&before, pos.hashes(), THINK, DEPTH);
    let played = lines.iter().find(|(m, _)| *m == mv)?.1;
    let (best_mv, best) = lines[0];
    let mut after = before.clone();
    after.play_unchecked(mv);
    let mut history = pos.hashes().to_vec();
    history.push(after.hash());
    let my_san = san(&before, mv);

    let lost = chances(best) - chances(played);
    let missed_mate = mate_in(best).is_some_and(|n| n > 0) && !mate_in(played).is_some_and(|n| n > 0);
    let recapture = pos.moves.last().is_some_and(|m| m.get(2..4) == Some(&mv.to.to_string()[..])) && is_capture(&before, mv);
    let only_move =
        lines.get(1).is_some_and(|&(_, second)| chances(best) - chances(second) > 0.2) && before.checkers().is_empty() && !recapture;
    let mut verdict = if lines.len() == 1 {
        Verdict::Forced
    } else if mv == best_mv || lost < 0.02 {
        if mv == best_mv && only_move { Verdict::Great } else { Verdict::Best }
    } else if lost < 0.06 {
        Verdict::Good
    } else if lost < 0.12 {
        Verdict::Inaccuracy
    } else if lost < 0.25 {
        Verdict::Mistake
    } else {
        Verdict::Blunder
    };
    if missed_mate && verdict < Verdict::Mistake {
        verdict = Verdict::Mistake;
    }
    if mate_in(played).is_some_and(|n| n < 0) && !mate_in(best).is_some_and(|n| n < 0) {
        verdict = Verdict::Blunder;
    }

    let mut text = vec![];
    let mut reply = None;
    if after.status() == GameStatus::Won {
        text.push("Checkmate! Well played.".to_string());
    } else {
        match verdict {
            Verdict::Forced => text.push("Your only legal move.".into()),
            Verdict::Great => text.push(format!("Great find! {my_san} is the only move that holds up here.")),
            Verdict::Best => match captured(&before, mv) {
                Some(p) if wins_piece(&before, mv) => text.push(format!("Best move: you win their {}.", piece_name(p))),
                _ => text.push("Best move.".into()),
            },
            Verdict::Good => text.push(format!("Good move. {}", why_better(&before, best_mv, best))),
            _ => {
                text.push(format!(
                    "{my_san} is {}.",
                    match verdict {
                        Verdict::Inaccuracy => "an inaccuracy",
                        Verdict::Mistake => "a mistake",
                        _ => "a blunder",
                    }
                ));
                if after.status() == GameStatus::Ongoing {
                    let answers = analyse(&after, &history, REPLY, DEPTH);
                    if let Some(&(r, rs)) = answers.first() {
                        text.push(why_bad(&after, r, rs));
                        reply = Some((san(&after, r), uci(&after, r)));
                    }
                }
                text.push(why_better(&before, best_mv, best));
            }
        }
        text.push(standing(played));
    }

    let white = if pos.turn() == Side::White { 1 } else { -1 };
    let show_best = mv != best_mv && verdict >= Verdict::Good;
    Some(Note {
        ply: pos.moves.len() + 1,
        verdict,
        text: text.join(" "),
        best: show_best.then(|| (san(&before, best_mv), uci(&before, best_mv))),
        reply,
        eval: white * played.clamp(-2000, 2000),
        mate: mate_in(played).map(|n| white * n),
    })
}

/// How long the coach looks at the position on your turn to grade moves.
const RANK: Duration = Duration::from_millis(700);

/// Grades every legal move in `pos` for the side to move.
pub fn ranks(pos: &Position) -> Option<Ranks> {
    let board = pos.board();
    let lines = analyse(board, pos.hashes(), RANK, DEPTH);
    let &(_, best) = lines.first()?;
    let moves = lines
        .iter()
        .map(|&(mv, score)| {
            let lost = chances(best) - chances(score);
            let grade = if score >= best || lost < 0.02 {
                0
            } else if lost < 0.06 {
                1
            } else if lost < 0.12 {
                2
            } else if lost < 0.25 {
                3
            } else {
                4
            };
            let losing_mate = mate_in(score).is_some_and(|n| n < 0) && !mate_in(best).is_some_and(|n| n < 0);
            (uci(board, mv), if losing_mate { 4 } else { grade })
        })
        .collect();
    Some(Ranks { ply: pos.moves.len(), moves })
}

/// A hint for the side to move: the best move, and a nudge that points
/// the way without giving it away.
pub fn hint(pos: &Position) -> Option<Hint> {
    let board = pos.board();
    let lines = analyse(board, pos.hashes(), THINK, DEPTH);
    let &(best, score) = lines.first()?;
    let mut nudge = vec![];
    // What would they do if it were their move? That's the threat.
    if let Some(passed) = board.null_move() {
        let threats = analyse(&passed, &[], Duration::from_millis(250), 4);
        if let Some(&(t, ts)) = threats.first() {
            let real = mate_in(ts).is_some_and(|n| n > 0) || (captured(&passed, t).is_some() && ts + score > 150);
            if real {
                nudge.push(format!("Watch out: they're threatening {}.", san(&passed, t)));
            }
        }
    }
    let piece = board.piece_on(best.from).map(piece_name).unwrap_or("piece");
    nudge.push(match mate_in(score) {
        Some(1) => "There's checkmate in one!".into(),
        Some(n) if n > 0 => format!("There's a forced mate in {n}. Look for checks."),
        _ if captured(board, best).is_some() && wins_piece(board, best) => {
            format!("You can win material. Look at your {piece} on {}.", best.from)
        }
        _ => format!("Look at your {piece} on {}.", best.from),
    });
    Some(Hint { ply: pos.moves.len(), uci: uci(board, best), san: san(board, best), nudge: nudge.join(" ") })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pos(moves: &str) -> Position {
        Position::replay(&moves.split_whitespace().map(String::from).collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn hanging_the_queen_is_a_blunder() {
        // 1. e4 e5 2. Qh5 Nc6 and now 3. Qxe5+?? Nxe5.
        let p = pos("e2e4 e7e5 d1h5 b8c6");
        let n = review(&p, "h5e5").unwrap();
        assert_eq!(n.verdict, Verdict::Blunder, "{}", n.text);
        assert_eq!(n.ply, 5);
        assert!(n.text.contains("queen"), "{}", n.text);
        assert_eq!(n.reply.as_ref().unwrap().0, "Nxe5");
        assert!(n.best.is_some());
        assert!(n.eval < -300);
    }

    #[test]
    fn missing_mate_in_one_is_called_out() {
        // Scholar's mate is on: Qxf7# wins, anything else misses it.
        let p = pos("e2e4 e7e5 f1c4 b8c6 d1h5 g8f6");
        let n = review(&p, "h5f7").unwrap();
        assert!(n.text.starts_with("Checkmate"), "{}", n.text);
        let n = review(&p, "b1c3").unwrap();
        assert!(n.verdict >= Verdict::Mistake, "{:?}", n.verdict);
        assert!(n.text.contains("Qxf7# was checkmate"), "{}", n.text);
    }

    #[test]
    fn a_normal_opening_move_is_fine() {
        let n = review(&Position::default(), "e2e4").unwrap();
        assert!(n.verdict <= Verdict::Good, "{:?}: {}", n.verdict, n.text);
    }

    #[test]
    fn ranks_grade_every_move() {
        // Scholar's mate is on: Qxf7# is the best, hanging the queen is bad.
        let p = pos("e2e4 e7e5 f1c4 b8c6 d1h5 g8f6");
        let r = ranks(&p).unwrap();
        assert_eq!(r.ply, 6);
        assert_eq!(r.moves.len(), p.legal_moves().len());
        assert_eq!(r.moves["h5f7"], 0);
        assert_eq!(r.moves["h5h4"], 4, "{:?}", r.moves);
    }

    #[test]
    fn hints_find_the_mate() {
        let p = pos("e2e4 e7e5 f1c4 b8c6 d1h5 g8f6");
        let h = hint(&p).unwrap();
        assert_eq!(h.uci, "h5f7");
        assert!(h.nudge.contains("checkmate"), "{}", h.nudge);
    }

    #[test]
    fn hints_warn_about_threats() {
        // ...e4 hits the knight on f3.
        let p = pos("g1f3 e7e6 a2a3 e6e5 a3a4 e5e4");
        let h = hint(&p).unwrap();
        assert!(h.nudge.contains("threatening"), "{}", h.nudge);
    }
}
