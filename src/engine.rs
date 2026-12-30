//! The computer opponent: a small alpha-beta search on `cozy-chess` boards.
//! Material plus piece-square tables, captures searched to quiet positions,
//! iterative deepening under a time budget. The easier levels search less
//! and add noise to their choice, so they make human-looking mistakes.

use cozy_chess::{Board, Color, GameStatus, Move, Piece, Square};
use std::time::Duration;

use crate::util::{random_u32, Instant};

/// The levels people can pick, easiest first: (level, name).
pub const LEVELS: &[(u8, &str)] = &[(0, "Stinky Cheese"), (1, "Mild Cheddar"), (2, "Sharp Cheddar"), (3, "Extra Sharp")];

pub fn level_name(level: u8) -> &'static str {
    LEVELS.iter().find(|(l, _)| *l == level).map(|(_, n)| *n).unwrap_or("Computer")
}

struct Settings {
    depth: i32,
    time: Duration,
    /// Random centipawns added to each root move's score (0..=noise).
    noise: i32,
}

fn settings(level: u8) -> Settings {
    match level {
        1 => Settings { depth: 1, time: Duration::from_millis(300), noise: 260 },
        2 => Settings { depth: 3, time: Duration::from_millis(700), noise: 50 },
        _ => Settings { depth: 64, time: Duration::from_millis(1500), noise: 0 },
    }
}

pub const MATE: i32 = 100_000;
const INF: i32 = 1_000_000;

pub fn value(p: Piece) -> i32 {
    match p {
        Piece::Pawn => 100,
        Piece::Knight => 320,
        Piece::Bishop => 330,
        Piece::Rook => 500,
        Piece::Queen => 900,
        Piece::King => 0,
    }
}

// Piece-square tables from white's side, a8 first (as you'd read a diagram).
#[rustfmt::skip]
const PAWN: [i32; 64] = [
     0,  0,  0,  0,  0,  0,  0,  0,
    50, 50, 50, 50, 50, 50, 50, 50,
    10, 10, 20, 30, 30, 20, 10, 10,
     5,  5, 10, 25, 25, 10,  5,  5,
     0,  0,  0, 20, 20,  0,  0,  0,
     5, -5,-10,  0,  0,-10, -5,  5,
     5, 10, 10,-20,-20, 10, 10,  5,
     0,  0,  0,  0,  0,  0,  0,  0,
];
#[rustfmt::skip]
const KNIGHT: [i32; 64] = [
    -50,-40,-30,-30,-30,-30,-40,-50,
    -40,-20,  0,  0,  0,  0,-20,-40,
    -30,  0, 10, 15, 15, 10,  0,-30,
    -30,  5, 15, 20, 20, 15,  5,-30,
    -30,  0, 15, 20, 20, 15,  0,-30,
    -30,  5, 10, 15, 15, 10,  5,-30,
    -40,-20,  0,  5,  5,  0,-20,-40,
    -50,-40,-30,-30,-30,-30,-40,-50,
];
#[rustfmt::skip]
const BISHOP: [i32; 64] = [
    -20,-10,-10,-10,-10,-10,-10,-20,
    -10,  0,  0,  0,  0,  0,  0,-10,
    -10,  0,  5, 10, 10,  5,  0,-10,
    -10,  5,  5, 10, 10,  5,  5,-10,
    -10,  0, 10, 10, 10, 10,  0,-10,
    -10, 10, 10, 10, 10, 10, 10,-10,
    -10,  5,  0,  0,  0,  0,  5,-10,
    -20,-10,-10,-10,-10,-10,-10,-20,
];
#[rustfmt::skip]
const ROOK: [i32; 64] = [
     0,  0,  0,  0,  0,  0,  0,  0,
     5, 10, 10, 10, 10, 10, 10,  5,
    -5,  0,  0,  0,  0,  0,  0, -5,
    -5,  0,  0,  0,  0,  0,  0, -5,
    -5,  0,  0,  0,  0,  0,  0, -5,
    -5,  0,  0,  0,  0,  0,  0, -5,
    -5,  0,  0,  0,  0,  0,  0, -5,
     0,  0,  0,  5,  5,  0,  0,  0,
];
#[rustfmt::skip]
const QUEEN: [i32; 64] = [
    -20,-10,-10, -5, -5,-10,-10,-20,
    -10,  0,  0,  0,  0,  0,  0,-10,
    -10,  0,  5,  5,  5,  5,  0,-10,
     -5,  0,  5,  5,  5,  5,  0, -5,
      0,  0,  5,  5,  5,  5,  0, -5,
    -10,  5,  5,  5,  5,  5,  0,-10,
    -10,  0,  5,  0,  0,  0,  0,-10,
    -20,-10,-10, -5, -5,-10,-10,-20,
];
#[rustfmt::skip]
const KING_MID: [i32; 64] = [
    -30,-40,-40,-50,-50,-40,-40,-30,
    -30,-40,-40,-50,-50,-40,-40,-30,
    -30,-40,-40,-50,-50,-40,-40,-30,
    -30,-40,-40,-50,-50,-40,-40,-30,
    -20,-30,-30,-40,-40,-30,-30,-20,
    -10,-20,-20,-20,-20,-20,-20,-10,
     20, 20,  0,  0,  0,  0, 20, 20,
     20, 30, 10,  0,  0, 10, 30, 20,
];
#[rustfmt::skip]
const KING_END: [i32; 64] = [
    -50,-40,-30,-20,-20,-30,-40,-50,
    -30,-20,-10,  0,  0,-10,-20,-30,
    -30,-10, 20, 30, 30, 20,-10,-30,
    -30,-10, 30, 40, 40, 30,-10,-30,
    -30,-10, 30, 40, 40, 30,-10,-30,
    -30,-10, 20, 30, 30, 20,-10,-30,
    -30,-30,  0,  0,  0,  0,-30,-30,
    -50,-30,-30,-30,-30,-30,-30,-50,
];

/// Index into a table for a piece of `color` on `sq`.
fn idx(sq: Square, color: Color) -> usize {
    let s = sq as usize; // a1 = 0
    let (file, rank) = (s % 8, s / 8);
    let rank = if color == Color::White { 7 - rank } else { rank };
    rank * 8 + file
}

/// Score from the side to move's point of view, in centipawns.
pub fn evaluate(b: &Board) -> i32 {
    let heavy = (b.pieces(Piece::Queen).len() * 900 + b.pieces(Piece::Rook).len() * 500) as i32;
    let minors = ((b.pieces(Piece::Knight) | b.pieces(Piece::Bishop)).len() * 330) as i32;
    let endgame = heavy + minors <= 1800;
    let mut score = 0;
    for color in [Color::White, Color::Black] {
        let sign = if color == Color::White { 1 } else { -1 };
        for piece in Piece::ALL {
            let table = match piece {
                Piece::Pawn => &PAWN,
                Piece::Knight => &KNIGHT,
                Piece::Bishop => &BISHOP,
                Piece::Rook => &ROOK,
                Piece::Queen => &QUEEN,
                Piece::King if endgame => &KING_END,
                Piece::King => &KING_MID,
            };
            for sq in b.colored_pieces(color, piece) {
                score += sign * (value(piece) + table[idx(sq, color)]);
            }
        }
        if b.colored_pieces(color, Piece::Bishop).len() >= 2 {
            score += sign * 30;
        }
    }
    if b.side_to_move() == Color::White { score } else { -score }
}

pub fn is_capture(b: &Board, mv: Move) -> bool {
    match b.color_on(mv.to) {
        Some(c) => c != b.side_to_move(), // own colour = castling
        None => b.piece_on(mv.from) == Some(Piece::Pawn) && mv.from.file() != mv.to.file(),
    }
}

fn moves(b: &Board) -> Vec<Move> {
    let mut out = Vec::with_capacity(48);
    b.generate_moves(|ms| {
        out.extend(ms);
        false
    });
    out
}

/// Captures and promotions first, best victim with cheapest attacker first.
fn order_key(b: &Board, mv: Move, best: Option<Move>) -> i32 {
    if Some(mv) == best {
        return -INF;
    }
    let mut k = 0;
    if is_capture(b, mv) {
        let victim = b.piece_on(mv.to).map(value).unwrap_or(100);
        let attacker = b.piece_on(mv.from).map(value).unwrap_or(0);
        k -= 10 * victim - attacker / 10 + 10_000;
    }
    if let Some(p) = mv.promotion {
        k -= value(p) + 5_000;
    }
    k
}

struct Search {
    deadline: Instant,
    nodes: u64,
    stopped: bool,
    /// Hashes of every position so far, game and search path, for repetitions.
    path: Vec<u64>,
}

impl Search {
    fn out_of_time(&mut self) -> bool {
        self.nodes += 1;
        if self.nodes.is_multiple_of(1024) && Instant::now() >= self.deadline {
            self.stopped = true;
        }
        self.stopped
    }

    fn quiesce(&mut self, b: &Board, mut alpha: i32, beta: i32, ply: i32) -> i32 {
        if self.out_of_time() {
            return 0;
        }
        let stand = evaluate(b);
        if stand >= beta {
            return beta;
        }
        alpha = alpha.max(stand);
        if ply > 12 {
            return alpha;
        }
        let mut caps: Vec<Move> = moves(b).into_iter().filter(|&m| is_capture(b, m) || m.promotion == Some(Piece::Queen)).collect();
        caps.sort_by_key(|&m| order_key(b, m, None));
        for mv in caps {
            let mut next = b.clone();
            next.play_unchecked(mv);
            let score = -self.quiesce(&next, -beta, -alpha, ply + 1);
            if self.stopped {
                return 0;
            }
            if score >= beta {
                return beta;
            }
            alpha = alpha.max(score);
        }
        alpha
    }

    fn search(&mut self, b: &Board, depth: i32, mut alpha: i32, beta: i32, ply: i32) -> i32 {
        if self.out_of_time() {
            return 0;
        }
        match b.status() {
            GameStatus::Won => return -MATE + ply,
            GameStatus::Drawn => return 0,
            GameStatus::Ongoing => {}
        }
        if ply > 0 && self.path.iter().rev().skip(2).step_by(2).take(b.halfmove_clock() as usize / 2).any(|&h| h == b.hash()) {
            return 0;
        }
        let in_check = !b.checkers().is_empty();
        let depth = if in_check { depth + 1 } else { depth };
        if depth <= 0 {
            return self.quiesce(b, alpha, beta, 0);
        }
        let mut list = moves(b);
        list.sort_by_key(|&m| order_key(b, m, None));
        for mv in list {
            let mut next = b.clone();
            next.play_unchecked(mv);
            self.path.push(next.hash());
            let score = -self.search(&next, depth - 1, -beta, -alpha, ply + 1);
            self.path.pop();
            if self.stopped {
                return 0;
            }
            if score >= beta {
                return beta;
            }
            alpha = alpha.max(score);
        }
        alpha
    }
}

/// Stinky's move, chosen with no thought at all: one time in four it grabs
/// something if it can, wise or not, and otherwise it plays any legal move.
fn stinky_move(board: &Board) -> Option<Move> {
    // A pawn that gets there still becomes a queen; anything else looks broken.
    let all: Vec<Move> = moves(board).into_iter().filter(|m| m.promotion.is_none_or(|p| p == Piece::Queen)).collect();
    let grabs: Vec<Move> = all.iter().copied().filter(|&m| is_capture(board, m)).collect();
    let from = if !grabs.is_empty() && random_u32().is_multiple_of(4) { &grabs } else { &all };
    if from.is_empty() {
        return None;
    }
    Some(from[random_u32() as usize % from.len()])
}

/// The computer's move at `level` for `board`, given the hashes of the
/// positions so far (for repetitions). None if there are no legal moves.
pub fn best_move(board: &Board, history: &[u64], level: u8) -> Option<Move> {
    if level == 0 {
        return stinky_move(board);
    }
    let s = settings(level);
    let mut root = moves(board);
    if root.is_empty() {
        return None;
    }
    let mut search = Search { deadline: Instant::now() + s.time, nodes: 0, stopped: false, path: history.to_vec() };
    let noise: Vec<i32> = root.iter().map(|_| if s.noise > 0 { (random_u32() % (s.noise as u32 + 1)) as i32 } else { 0 }).collect();
    let mut best: Option<(Move, i32)> = None;
    let mut scored: Vec<(Move, i32)>;
    for depth in 1..=s.depth {
        let prev = best.map(|(m, _)| m);
        root.sort_by_key(|&m| order_key(board, m, prev));
        scored = Vec::with_capacity(root.len());
        let mut alpha = -INF;
        for &mv in &root {
            let mut next = board.clone();
            next.play_unchecked(mv);
            search.path.push(next.hash());
            // Full window when noise matters, so every root score is exact.
            let a = if s.noise > 0 { -INF } else { alpha };
            let score = -search.search(&next, depth - 1, -INF, -a, 1);
            search.path.pop();
            if search.stopped {
                break;
            }
            alpha = alpha.max(score);
            scored.push((mv, score));
        }
        if search.stopped && scored.len() < root.len() {
            // Only trust a partial iteration if it found something better.
            let first_best = scored.iter().fold(None, |acc: Option<&(Move, i32)>, x| match acc { Some(a) if a.1 >= x.1 => Some(a), _ => Some(x) });
            if let (Some((m, sc)), Some((_, old))) = (first_best, best) {
                if *sc > old {
                    best = Some((*m, *sc));
                }
            }
            break;
        }
        let pick = scored
            .iter()
            .map(|&(m, sc)| {
                let i = root.iter().position(|&r| r == m).unwrap_or(0);
                // Never let noise hide a mate either way.
                let n = if sc.abs() > MATE / 2 { 0 } else { noise[i] };
                (m, sc, sc + n)
            })
            // The first best wins: with a narrowed window, later moves that
            // fail low come back equal to alpha without being as good.
            .fold(None, |acc: Option<(Move, i32, i32)>, x| match acc {
                Some(a) if a.2 >= x.2 => Some(a),
                _ => Some(x),
            })
            .map(|(m, sc, _)| (m, sc));
        best = pick.or(best);
        if best.is_some_and(|(_, sc)| sc > MATE / 2) {
            break;
        }
    }
    best.map(|(m, _)| m).or_else(|| root.first().copied())
}

/// Every legal move with its score for the side to move (centipawns, or
/// near `MATE` for a forced mate), best first. Each root move gets a full
/// window, so the scores compare fairly: this is for coaching, not for
/// playing fast. Deepens until `time` runs out or `max_depth`.
pub fn analyse(board: &Board, history: &[u64], time: Duration, max_depth: i32) -> Vec<(Move, i32)> {
    let mut root = moves(board);
    let start = Instant::now();
    // The first pass always finishes, so every move has a score.
    let mut search = Search { deadline: start + Duration::from_secs(30), nodes: 0, stopped: false, path: history.to_vec() };
    let mut done: Vec<(Move, i32)> = vec![];
    for depth in 1..=max_depth {
        if depth == 2 {
            search.deadline = start + time;
        }
        let mut scored = Vec::with_capacity(root.len());
        for &mv in &root {
            let mut next = board.clone();
            next.play_unchecked(mv);
            search.path.push(next.hash());
            let score = -search.search(&next, depth - 1, -INF, INF, 1);
            search.path.pop();
            if search.stopped {
                break;
            }
            scored.push((mv, score));
        }
        if search.stopped && !done.is_empty() {
            break;
        }
        scored.sort_by_key(|&(_, s)| -s);
        root = scored.iter().map(|&(m, _)| m).collect();
        done = scored;
        if search.stopped || done.first().is_some_and(|&(_, s)| s.abs() > MATE / 2) {
            break;
        }
    }
    done
}

/// Moves to mate from a score: positive if the side to move mates.
pub fn mate_in(score: i32) -> Option<i32> {
    if score > MATE / 2 {
        Some((MATE - score + 1) / 2)
    } else if score < -MATE / 2 {
        Some(-((MATE + score) / 2))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cozy_chess::util::display_uci_move;

    fn pick(fen: &str, level: u8) -> String {
        let b: Board = fen.parse().unwrap();
        display_uci_move(&b, best_move(&b, &[b.hash()], level).unwrap()).to_string()
    }

    #[test]
    fn takes_a_free_queen() {
        assert_eq!(pick("4k3/8/8/3q4/8/8/8/3QK3 w - - 0 1", 3), "d1d5");
    }

    #[test]
    fn mates_in_one() {
        // Back-rank mate.
        assert_eq!(pick("6k1/5ppp/8/8/8/8/8/R5K1 w - - 0 1", 3), "a1a8");
        assert_eq!(pick("6k1/5ppp/8/8/8/8/8/R5K1 w - - 0 1", 1), "a1a8");
    }

    /// Mild, itself the next easiest, should all but always beat Stinky.
    #[test]
    fn stinky_is_terrible() {
        let (mut wins, mut losses) = (0, 0);
        for game in 0..20 {
            let stinky = if game % 2 == 0 { Color::White } else { Color::Black };
            let mut b = Board::default();
            let mut seen = vec![b.hash()];
            for _ in 0..300 {
                if b.status() != GameStatus::Ongoing {
                    break;
                }
                let level = if b.side_to_move() == stinky { 0 } else { 1 };
                let mv = best_move(&b, &seen, level).unwrap();
                assert!(b.is_legal(mv));
                b.play(mv);
                seen.push(b.hash());
            }
            if b.status() == GameStatus::Won {
                if b.side_to_move() == stinky { wins += 1 } else { losses += 1 }
            }
        }
        println!("Mild against Stinky: {wins} won, {losses} lost of 20");
        assert!(losses == 0 && wins >= 10, "{wins} won, {losses} lost");
    }

    #[test]
    fn every_level_plays_a_legal_move() {
        let b = Board::default();
        for &(level, _) in LEVELS {
            let mv = best_move(&b, &[b.hash()], level).unwrap();
            assert!(b.is_legal(mv));
        }
    }
}
