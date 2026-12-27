//! The two questions about a position that only the move generator can answer.
//!
//! The methods are [`Position`]'s. They sit apart from it because they call
//! [`super::movegen`], which reads the position.
//!
//! Golden: `Stockfish/src/position.cpp` `Position::legal` and `Position::is_draw`.

use super::attacks::{aligned, between_bb, piece_attacks};
use super::bitboard::{Bitboard, pawn_attacks_from, relative_rank_bb};
use super::movegen::{generate_legal, has_legal_move};
use super::position::Position;
use super::types::{Direction, Move, MoveType, PieceType, Ply, Rank};

impl Position {
    /// True when `m` is a legal move in this position.
    ///
    /// The transposition table hands back moves from other positions, and a key collision
    /// or a concurrent write can make one arbitrary, so every such move is filtered through
    /// this before it is played. Moves the generator produced need no test: it produces
    /// only legal ones.
    #[must_use]
    pub fn legal(&self, m: Move) -> bool {
        if !m.is_ok() {
            return false;
        }
        let us = self.side_to_move;
        let from = m.from();
        let to = m.to();
        let pc = self.piece_on(from);

        // The special encodings carry information the cheap tests below cannot check, so
        // fall back to full generation for them. They are rare enough for that to be free.
        if m.move_type() != MoveType::Normal {
            return generate_legal(self).contains(&m);
        }
        // A Normal move never carries a promotion piece, and its mover must be ours.
        if pc.is_none() || pc.color() != us {
            return false;
        }
        if self.colored(us).contains(to) {
            return false;
        }

        if pc.piece_type() == PieceType::Pawn {
            // A Normal pawn move can never reach the last rank -- that would have to be a
            // Promotion.
            if (relative_rank_bb(us, Rank::R8) & Bitboard::from_square(to)).any() {
                return false;
            }
            let push = Direction::pawn_push(us);
            let single = from.shift(push);
            let capture = (pawn_attacks_from(us, from) & self.colored(!us)).contains(to);
            let single_push = to == single && self.is_empty_square(to);
            // The rank test FIRST: from the seventh rank a second step leaves the board, and
            // a move from the table can name any pawn.
            let double_push = from.relative_rank(us) == Rank::R2
                && to == single.shift(push)
                && self.is_empty_square(to)
                && self.is_empty_square(single);
            if !(capture || single_push || double_push) {
                return false;
            }
        } else if !piece_attacks(pc.piece_type(), from, self.occupied()).contains(to) {
            return false;
        }

        // The king may not step onto an attacked square. The threats are taken through it,
        // so a retreat along a checking line is attacked too.
        if pc.piece_type() == PieceType::King {
            return !self.threats_by(PieceType::ALL_PIECES).contains(to);
        }
        // In check, any other move must capture the single checker or block its line.
        if self.checkers().any() {
            if self.checkers().more_than_one() {
                return false;
            }
            if !(between_bb(self.king_square(us), self.checkers().lsb())).contains(to) {
                return false;
            }
        }
        // A non-blocker cannot expose the king; a blocker may only move along the line
        // through the king.
        !self.blockers_for_king(us).contains(from) || aligned(from, to, self.king_square(us))
    }

    /// True when the position is drawn by the fifty-move rule or by repetition within the
    /// current search.
    ///
    /// `ply` is the distance from the search root: a repetition that happened at or after
    /// the root counts once, while one entirely in the game history needs the full
    /// threefold. That asymmetry is upstream's, and it is why the search can claim a draw
    /// on the second occurrence.
    #[must_use]
    pub fn is_draw(&self, ply: Ply) -> bool {
        let st = self.st();
        if st.rule50 > 99 && (!self.in_check() || has_legal_move(self)) {
            return true;
        }
        self.is_repetition(ply)
    }
}
