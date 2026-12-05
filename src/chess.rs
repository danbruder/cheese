//! The rules, on top of `cozy-chess`: a game is its list of UCI moves
//! (standard castling, `e1g1`), replayed into a `Position` that knows the
//! legal moves, the SAN of every move, and when the game is over.

use cozy_chess::util::{display_san_move, display_uci_move, parse_uci_move};
use cozy_chess::{Board, Color, GameStatus, Piece, Square};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    White,
    Black,
}

impl Side {
    pub fn name(self) -> &'static str {
        match self {
            Side::White => "white",
            Side::Black => "black",
        }
    }
    pub fn other(self) -> Side {
        match self {
            Side::White => Side::Black,
            Side::Black => Side::White,
        }
    }
    pub fn parse(s: &str) -> Option<Side> {
        match s {
            "white" => Some(Side::White),
            "black" => Some(Side::Black),
            _ => None,
        }
    }
    fn of(c: Color) -> Side {
        match c {
            Color::White => Side::White,
            Color::Black => Side::Black,
        }
    }
    fn color(self) -> Color {
        match self {
            Side::White => Color::White,
            Side::Black => Color::Black,
        }
    }
}

/// How a finished game ended, from the rules alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    Checkmate(Side),
    Stalemate,
    Repetition,
    FiftyMoves,
    Material,
}

#[derive(Clone, Debug)]
pub struct Position {
    board: Board,
    /// Position hashes after each ply, for threefold repetition.
    hashes: Vec<u64>,
    pub moves: Vec<String>,
    pub sans: Vec<String>,
    /// The board after each ply (index 0 is the start), as `encode` gives it.
    pub boards: Vec<String>,
}

impl Default for Position {
    fn default() -> Self {
        let board = Board::default();
        Position { hashes: vec![board.hash()], boards: vec![encode(&board)], board, moves: vec![], sans: vec![] }
    }
}

/// 64 characters, a1 first and h8 last: `PNBRQK` white, `pnbrqk` black, `.` empty.
pub fn encode(board: &Board) -> String {
    Square::ALL
        .iter()
        .map(|&sq| match (board.piece_on(sq), board.color_on(sq)) {
            (Some(p), Some(c)) => {
                let ch = match p {
                    Piece::Pawn => 'p',
                    Piece::Knight => 'n',
                    Piece::Bishop => 'b',
                    Piece::Rook => 'r',
                    Piece::Queen => 'q',
                    Piece::King => 'k',
                };
                if c == Color::White { ch.to_ascii_uppercase() } else { ch }
            }
            _ => '.',
        })
        .collect()
}

impl Position {
    pub fn replay(moves: &[String]) -> anyhow::Result<Position> {
        let mut p = Position::default();
        for m in moves {
            p.play(m)?;
        }
        Ok(p)
    }

    /// The computer's move at `level`, in standard UCI.
    pub fn engine_move(&self, level: u8) -> Option<String> {
        crate::engine::best_move(&self.board, &self.hashes, level).map(|mv| display_uci_move(&self.board, mv).to_string())
    }

    pub fn board(&self) -> &Board {
        &self.board
    }

    /// Position hashes after each ply (the start first).
    pub fn hashes(&self) -> &[u64] {
        &self.hashes
    }

    /// A quick score for `side`, in centipawns.
    pub fn score_for(&self, side: Side) -> i32 {
        let s = crate::engine::evaluate(&self.board);
        if side == self.turn() { s } else { -s }
    }

    pub fn turn(&self) -> Side {
        Side::of(self.board.side_to_move())
    }

    /// Plays a UCI move if it's legal.
    pub fn play(&mut self, uci: &str) -> anyhow::Result<()> {
        if self.ending().is_some() {
            anyhow::bail!("the game is over");
        }
        let mv = parse_uci_move(&self.board, uci.trim()).map_err(|_| anyhow::anyhow!("not a move"))?;
        if !self.board.is_legal(mv) {
            anyhow::bail!("illegal move");
        }
        let san = display_san_move(&self.board, mv).to_string();
        let uci = display_uci_move(&self.board, mv).to_string();
        self.board.play_unchecked(mv);
        self.hashes.push(self.board.hash());
        self.moves.push(uci);
        self.sans.push(san);
        self.boards.push(encode(&self.board));
        Ok(())
    }

    /// Every legal move for the side to move, in standard UCI.
    pub fn legal_moves(&self) -> Vec<String> {
        let mut out = Vec::new();
        self.board.generate_moves(|mvs| {
            for mv in mvs {
                out.push(display_uci_move(&self.board, mv).to_string());
            }
            false
        });
        out
    }

    /// The king's square when the side to move is in check.
    pub fn check(&self) -> Option<String> {
        if self.board.checkers().is_empty() {
            None
        } else {
            Some(self.board.king(self.board.side_to_move()).to_string())
        }
    }

    pub fn ending(&self) -> Option<Ending> {
        match self.board.status() {
            GameStatus::Won => return Some(Ending::Checkmate(self.turn().other())),
            GameStatus::Drawn if self.board.checkers().is_empty() && self.board.halfmove_clock() < 100 => {
                return Some(Ending::Stalemate);
            }
            GameStatus::Drawn => return Some(Ending::FiftyMoves),
            GameStatus::Ongoing => {}
        }
        let now = self.board.hash();
        if self.hashes.iter().filter(|&&h| h == now).count() >= 3 {
            return Some(Ending::Repetition);
        }
        if !self.can_mate(Side::White) && !self.can_mate(Side::Black) {
            return Some(Ending::Material);
        }
        None
    }

    /// False when `side` has too little material to ever checkmate (a lone
    /// king, or king and one minor piece). Used for insufficient material
    /// and for a flag fall against a bare king.
    pub fn can_mate(&self, side: Side) -> bool {
        let b = &self.board;
        let mine = b.colors(side.color());
        let heavy = (b.pieces(Piece::Pawn) | b.pieces(Piece::Rook) | b.pieces(Piece::Queen)) & mine;
        if !heavy.is_empty() {
            return true;
        }
        let minors = ((b.pieces(Piece::Knight) | b.pieces(Piece::Bishop)) & mine).len();
        if minors >= 2 {
            return true;
        }
        if minors == 0 {
            return false;
        }
        // One minor piece can still mate if the other side has pieces to
        // block its own king in (e.g. K+N vs K+P). Only K+minor vs bare K or
        // K+B vs K+B on the same colour are dead positions.
        let theirs = b.colors(side.other().color());
        let their_extra = theirs.len() - 1;
        if their_extra == 0 {
            return false;
        }
        let bishops = b.pieces(Piece::Bishop);
        if their_extra == 1 && (bishops & mine).len() == 1 && (bishops & theirs).len() == 1 {
            let colour = |bb: cozy_chess::BitBoard| bb.into_iter().next().map(|s| (s.file() as u8 + s.rank() as u8) % 2);
            return colour(bishops & mine) != colour(bishops & theirs);
        }
        true
    }

    /// Material balance in pawns (white minus black).
    #[cfg(test)]
    pub fn material(&self) -> i32 {
        let b = &self.board;
        let value = |p: Piece| match p {
            Piece::Pawn => 1,
            Piece::Knight | Piece::Bishop => 3,
            Piece::Rook => 5,
            Piece::Queen => 9,
            Piece::King => 0,
        };
        Piece::ALL
            .iter()
            .map(|&p| value(p) * (b.colored_pieces(Color::White, p).len() as i32 - b.colored_pieces(Color::Black, p).len() as i32))
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn play(moves: &str) -> Position {
        let moves: Vec<String> = moves.split_whitespace().map(String::from).collect();
        Position::replay(&moves).unwrap()
    }

    #[test]
    fn start_has_twenty_moves() {
        let p = Position::default();
        assert_eq!(p.legal_moves().len(), 20);
        assert_eq!(p.turn(), Side::White);
        assert_eq!(&p.boards[0][..8], "RNBQKBNR");
        assert_eq!(&p.boards[0][56..], "rnbqkbnr");
    }

    #[test]
    fn rejects_illegal_moves() {
        let mut p = Position::default();
        assert!(p.play("e2e5").is_err());
        assert!(p.play("e7e5").is_err());
        assert!(p.play("zz").is_err());
        p.play("e2e4").unwrap();
        assert_eq!(p.turn(), Side::Black);
    }

    #[test]
    fn fools_mate() {
        let p = play("f2f3 e7e5 g2g4 d8h4");
        assert_eq!(p.ending(), Some(Ending::Checkmate(Side::Black)));
        assert_eq!(p.sans.last().unwrap(), "Qh4#");
        assert_eq!(p.check().as_deref(), Some("e1"));
        assert!(p.legal_moves().is_empty());
    }

    #[test]
    fn castling_is_standard_uci() {
        let mut p = play("e2e4 e7e5 g1f3 b8c6 f1c4 g8f6");
        assert!(p.legal_moves().contains(&"e1g1".to_string()));
        p.play("e1g1").unwrap();
        assert_eq!(p.sans.last().unwrap(), "O-O");
        assert_eq!(p.moves.last().unwrap(), "e1g1");
        assert_eq!(&p.boards.last().unwrap()[4..8], ".RK.");
    }

    #[test]
    fn promotion_and_en_passant() {
        let p = play("e2e4 a7a6 e4e5 d7d5 e5d6");
        assert_eq!(p.sans.last().unwrap(), "exd6");
        assert_eq!(p.material(), 1);
        let mut p = play("h2h4 g7g5 h4g5 h7h6 g5h6 f8g7 h6g7 g8f6");
        assert!(p.legal_moves().contains(&"g7h8q".to_string()));
        p.play("g7h8n").unwrap();
        assert_eq!(p.sans.last().unwrap(), "gxh8=N");
    }

    #[test]
    fn threefold_repetition() {
        let p = play("g1f3 g8f6 f3g1 f6g8 g1f3 g8f6 f3g1 f6g8");
        assert_eq!(p.ending(), Some(Ending::Repetition));
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn insufficient_material() {
        let mut p = Position::default();
        p.board = "8/8/4k3/8/8/3K4/8/8 w - - 0 1".parse().unwrap();
        assert_eq!(p.ending(), Some(Ending::Material));
        p.board = "8/8/4k3/8/8/3KN3/8/8 w - - 0 1".parse().unwrap();
        assert_eq!(p.ending(), Some(Ending::Material));
        p.board = "8/8/4k3/8/8/3K3R/8/8 w - - 0 1".parse().unwrap();
        assert_eq!(p.ending(), None);
        assert!(!p.can_mate(Side::Black));
        assert!(p.can_mate(Side::White));
    }
}
