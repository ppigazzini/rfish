//! Making and unmaking a move, and recording the threat features each one changes.
//!
//! The methods are [`Position`]'s. They sit apart from it because they read
//! [`super::threats`], which reads the position: one file each keeps that a line rather than
//! a circle.
//!
//! Golden: `Stockfish/src/position.cpp`.

use super::attacks::line_bb;
use super::bitboard::{Bitboard, pawn_attacks_from};
use super::position::Position;
use super::threats::{self, DirtyPawnPairs, DirtyThreat};
use super::types::{
    Color, Direction, File, Move, MoveType, Piece, PieceType, Square, SquareOrNone, piece_value,
};
use super::zobrist;

impl Position {
    /// [`Position::put_piece`], recording the threat features it creates.
    ///
    /// The board is updated FIRST, so the scan sees the occupancy that INCLUDES the new man
    /// — which is the invariant `board::threats` documents and the reason a removal is the
    /// mirror of an addition rather than its own case.
    fn put_piece_dirty(&mut self, pc: Piece, sq: Square, dts: Option<&mut Vec<DirtyThreat>>) {
        self.put_piece(pc, sq);
        if let Some(out) = dts {
            threats::update_piece_threats(self, pc, true, sq, out, None, true);
        }
    }

    fn remove_piece(&mut self, sq: Square) {
        self.remove_piece_dirty(sq, None);
    }

    /// [`Position::remove_piece`], recording the threat features it destroys.
    ///
    /// The scan runs BEFORE the board changes, for the same reason `put_piece_dirty` runs it
    /// after: both must see the man on the square.
    fn remove_piece_dirty(&mut self, sq: Square, dts: Option<&mut Vec<DirtyThreat>>) {
        let pc = self.board[sq.index()];
        if let Some(out) = dts {
            threats::update_piece_threats(self, pc, false, sq, out, None, true);
        }
        self.by_type[0] ^= sq;
        self.by_type[pc.piece_type().index()] ^= sq;
        self.by_color[pc.color().index()] ^= sq;
        self.board[sq.index()] = Piece::NONE;
        self.piece_count[pc.index()] -= 1;
    }

    fn move_piece(&mut self, from: Square, to: Square) {
        self.move_piece_dirty(from, to, None);
    }

    /// [`Position::move_piece`], recording both halves of the move's threat change.
    ///
    /// The from-to mask is passed as `no_rays`: a slider looking along the very line the man
    /// travels neither gains nor loses a discovery, and without the mask the departure and
    /// the arrival would each record one.
    fn move_piece_dirty(
        &mut self,
        from: Square,
        to: Square,
        mut dts: Option<&mut Vec<DirtyThreat>>,
    ) {
        let pc = self.board[from.index()];
        let delta = Bitboard::from_square(from) | Bitboard::from_square(to);
        if let Some(out) = dts.as_deref_mut() {
            threats::update_piece_threats(self, pc, false, from, out, Some(delta), true);
        }
        self.by_type[0] ^= delta;
        self.by_type[pc.piece_type().index()] ^= delta;
        self.by_color[pc.color().index()] ^= delta;
        self.board[from.index()] = Piece::NONE;
        self.board[to.index()] = pc;
        if let Some(out) = dts {
            threats::update_piece_threats(self, pc, true, to, out, Some(delta), true);
        }
    }

    /// Replace the man on `sq`, recording the threat change — upstream's `swap_piece`.
    ///
    /// **Both scans run with the ray half OFF, and that is what makes the ordering legal.**
    /// The removal is recorded while `sq` already holds the REPLACEMENT, which would break
    /// the occupancy invariant if anything read it — but a square's own occupancy cannot
    /// block a ray leaving it, so only the discovered half could care, and that half is not
    /// computed. The two placements are on the same square, so their ray effects cancel
    /// anyway.
    ///
    /// **Both placements happen first so the two scans are adjacent**, which is what lets
    /// them share one slider lookup from `sq`. Every set either scan reads is masked by an
    /// attack set computed from `sq`, and no attack set from `sq` contains `sq`, so the one
    /// bit that separates "empty" from "holds `pc`" is the one bit none of those masks can
    /// select.
    fn swap_piece_dirty(&mut self, sq: Square, pc: Piece, dts: Option<&mut Vec<DirtyThreat>>) {
        let old = self.board[sq.index()];
        self.remove_piece(sq);
        self.put_piece(pc, sq);
        if let Some(out) = dts {
            let attacks = Some(super::attacks::both_attacks_bb(sq, self.occupied()));
            threats::update_piece_threats_sharing(self, old, false, sq, out, None, false, attacks);
            threats::update_piece_threats_sharing(self, pc, true, sq, out, None, false, attacks);
        }
    }

    // -- transitions -------------------------------------------------------

    /// Make `m`, pushing a new state.
    ///
    /// `gives_check` is TRUSTED, never re-derived: it must equal
    /// [`Position::gives_check`] on the pre-move position, and a wrong value corrupts the
    /// child's checkers and every generation decision below it. Callers that do not
    /// already know it should use [`Position::do_move`].
    pub fn do_move_checked(&mut self, m: Move, gives_check: bool) {
        let _ = self.do_move_recording(m, gives_check, None);
    }

    /// [`Position::do_move_checked`], recording every threat feature the move changes.
    ///
    /// `dts` is upstream's `DirtyThreats`, and the list it appends is the input the per-move
    /// accumulator delta consumes instead of rebuilding both feature sets. Passing `None`
    /// records nothing and is the path every existing caller takes, so this is inert until
    /// the accumulator reads it.
    pub fn do_move_recording(
        &mut self,
        m: Move,
        gives_check: bool,
        mut dts: Option<&mut Vec<DirtyThreat>>,
    ) -> DirtyPawnPairs {
        debug_assert!(m.is_ok());
        let mut dpp = DirtyPawnPairs {
            before: [
                self.pieces_of(Color::White, PieceType::Pawn),
                self.pieces_of(Color::Black, PieceType::Pawn),
            ],
            after: [Bitboard::EMPTY; 2],
        };
        let us = self.side_to_move;
        let them = !us;
        let from = m.from();
        let to = m.to();
        let mt = m.move_type();
        let pc = self.piece_on(from);
        debug_assert_eq!(pc.color(), us);

        // Archive the parent, then carry the child forward IN PLACE. Every field of the
        // RECOMPUTED group is written before this returns: `key` and `checkers` below,
        // `captured_piece` on both arms, `blockers`, `pinners` and `check_squares` by
        // `set_check_info`, `last_move` straight after the push, and `repetition` by
        // `set_repetition`; a field added to that
        // group must be written here too, because nothing clears it any more. Building a
        // child state locally and swapping it in instead copies the whole record twice per
        // do/undo pair rather than once.
        self.prev.push(self.st.clone());
        self.st.last_move = m;
        let mut key = self.st.key ^ zobrist::side();
        self.st.rule50 += 1;
        self.st.rep_window += 1;
        self.game_ply = self.game_ply.next();

        // Clear the parent's en-passant key before anything else can set a new one.
        if let Some(ep) = self.st.ep_square.square() {
            key ^= zobrist::en_passant(ep.file());
            self.st.ep_square = SquareOrNone::NONE;
        }

        // Castling rights die when the king or a rook leaves, or when a rook is captured.
        let lost = self.castling_rights_mask[from.index()]
            .union(self.castling_rights_mask[to.index()])
            .intersect(self.st.castling_rights);
        if !lost.is_empty() {
            key ^= zobrist::castling(self.st.castling_rights);
            self.st.castling_rights = self.st.castling_rights.without(lost);
            key ^= zobrist::castling(self.st.castling_rights);
        }

        if mt == MoveType::Castling {
            // King takes rook: both movers leave, both destinations are fixed.
            let king_side = to > from;
            let king_to = Square::make(if king_side { File::G } else { File::C }, from.rank());
            let rook_to = Square::make(if king_side { File::F } else { File::D }, from.rank());
            let rook = self.piece_on(to);

            self.remove_piece_dirty(from, dts.as_deref_mut());
            self.remove_piece_dirty(to, dts.as_deref_mut());
            self.put_piece_dirty(pc, king_to, dts.as_deref_mut());
            self.put_piece_dirty(rook, rook_to, dts.as_deref_mut());

            key ^= zobrist::psq(pc, from) ^ zobrist::psq(pc, king_to);
            key ^= zobrist::psq(rook, to) ^ zobrist::psq(rook, rook_to);
            self.st.non_pawn_key[us.index()] ^= zobrist::psq(pc, from) ^ zobrist::psq(pc, king_to);
            self.st.non_pawn_key[us.index()] ^=
                zobrist::psq(rook, to) ^ zobrist::psq(rook, rook_to);
            self.st.captured_piece = Piece::NONE;
        } else {
            // A capture removes the victim first, so the mover lands on an empty square.
            let capsq =
                if mt == MoveType::EnPassant { to.shift(Direction::pawn_push(them)) } else { to };
            let captured =
                if mt == MoveType::EnPassant { self.piece_on(capsq) } else { self.piece_on(to) };

            if !captured.is_none() {
                self.remove_piece_dirty(capsq, dts.as_deref_mut());
                key ^= zobrist::psq(captured, capsq);
                if captured.piece_type() == PieceType::Pawn {
                    self.st.pawn_key ^= zobrist::psq(captured, capsq);
                } else {
                    self.st.non_pawn_key[them.index()] ^= zobrist::psq(captured, capsq);
                    self.st.non_pawn_material[them.index()] -= piece_value(captured).get();
                    if matches!(captured.piece_type(), PieceType::Knight | PieceType::Bishop) {
                        self.st.minor_piece_key ^= zobrist::psq(captured, capsq);
                    }
                }
                self.st.material_key ^=
                    zobrist::material(captured, self.piece_count[captured.index()] as usize);
                self.st.rule50 = 0;
                self.st.rep_window = 0;
            }
            self.st.captured_piece = captured;

            self.move_piece_dirty(from, to, dts.as_deref_mut());
            key ^= zobrist::psq(pc, from) ^ zobrist::psq(pc, to);

            if pc.piece_type() == PieceType::Pawn {
                self.st.pawn_key ^= zobrist::psq(pc, from) ^ zobrist::psq(pc, to);
                self.st.rule50 = 0;
                self.st.rep_window = 0;

                // A double push only sets an en-passant square when a capture is actually
                // LEGAL there -- not merely when some enemy pawn attacks the square.
                //
                // The key depends on this, so an over-eager square is not a cosmetic
                // difference: two positions that should share a transposition entry would
                // hash apart, and the fifty-move and threefold tests would disagree with
                // upstream's. Three ways the capture can be illegal are screened out:
                //
                // - the double push itself uncovers a check on the moving side's opponent,
                //   in which case the opponent must answer the check instead;
                // - the only capturing pawn is pinned to its own king, so it cannot leave
                //   its file;
                // - the capture would remove BOTH pawns from a line and expose the king
                //   behind them, which is the classic rank-4 rook case.
                //
                // The blockers are read from the state BEFORE this move, because that is
                // the position the capture would be answering.
                if to.index().abs_diff(from.index()) == 16 {
                    let ep = to.shift(Direction::pawn_push(them));
                    let pawns = pawn_attacks_from(us, ep) & self.pieces_of(them, PieceType::Pawn);
                    if pawns.any() {
                        let ksq = self.king_square(them);
                        // The blockers are still the parent's: `set_check_info` has not run
                        // for this move yet.
                        let not_blockers = !self.st.blockers[them.index()];
                        let no_discovery = not_blockers.contains(from) || from.file() == ksq.file();
                        if no_discovery && (pawns & (not_blockers | line_bb(ep, ksq))).any() {
                            self.st.ep_square = ep.some();
                            key ^= zobrist::en_passant(ep.file());
                        }
                    }
                } else if mt == MoveType::Promotion {
                    let promo = Piece::new(us, m.promotion_type());
                    self.swap_piece_dirty(to, promo, dts);
                    key ^= zobrist::psq(pc, to) ^ zobrist::psq(promo, to);
                    self.st.pawn_key ^= zobrist::psq(pc, to);
                    self.st.non_pawn_key[us.index()] ^= zobrist::psq(promo, to);
                    self.st.non_pawn_material[us.index()] += piece_value(promo).get();
                    if matches!(m.promotion_type(), PieceType::Knight | PieceType::Bishop) {
                        self.st.minor_piece_key ^= zobrist::psq(promo, to);
                    }
                    self.st.material_key ^=
                        zobrist::material(promo, self.piece_count[promo.index()] as usize - 1);
                    self.st.material_key ^=
                        zobrist::material(pc, self.piece_count[pc.index()] as usize);
                }
            } else {
                self.st.non_pawn_key[us.index()] ^= zobrist::psq(pc, from) ^ zobrist::psq(pc, to);
                if matches!(pc.piece_type(), PieceType::Knight | PieceType::Bishop) {
                    self.st.minor_piece_key ^= zobrist::psq(pc, from) ^ zobrist::psq(pc, to);
                }
            }
        }

        self.st.key = key;
        self.side_to_move = them;
        self.st.checkers = if gives_check {
            self.attackers_to(self.king_square(them)) & self.colored(us)
        } else {
            Bitboard::EMPTY
        };

        self.set_check_info();
        self.set_repetition();

        dpp.after = [
            self.pieces_of(Color::White, PieceType::Pawn),
            self.pieces_of(Color::Black, PieceType::Pawn),
        ];
        dpp
    }

    /// Make `m`, deriving the check flag from the position.
    pub fn do_move(&mut self, m: Move) {
        let gives_check = self.gives_check(m);
        self.do_move_checked(m, gives_check);
    }

    /// Undo the last move.
    ///
    /// # Panics
    /// Panics when the chain holds only the position as set up — undoing past the root is
    /// always a bug in the caller.
    pub fn undo_move(&mut self, m: Move) {
        debug_assert!(m.is_ok());
        assert!(!self.prev.is_empty(), "undo past the root of the state chain");

        self.side_to_move = !self.side_to_move;
        let us = self.side_to_move;
        let from = m.from();
        let to = m.to();
        let mt = m.move_type();

        if mt == MoveType::Castling {
            let king_side = to > from;
            let king_to = Square::make(if king_side { File::G } else { File::C }, from.rank());
            let rook_to = Square::make(if king_side { File::F } else { File::D }, from.rank());
            let king = self.piece_on(king_to);
            let rook = self.piece_on(rook_to);
            self.remove_piece(king_to);
            self.remove_piece(rook_to);
            self.put_piece(king, from);
            self.put_piece(rook, to);
        } else {
            if mt == MoveType::Promotion {
                self.remove_piece(to);
                self.put_piece(Piece::new(us, PieceType::Pawn), to);
            }
            self.move_piece(to, from);

            let captured = self.st().captured_piece;
            if !captured.is_none() {
                let capsq = if mt == MoveType::EnPassant {
                    to.shift(Direction::pawn_push(!us))
                } else {
                    to
                };
                self.put_piece(captured, capsq);
            }
        }

        self.st = self.prev.pop().expect("the chain was checked non-empty above");
        self.game_ply = self.game_ply.prev();
    }

    /// Flip the side to move without touching a piece.
    pub fn do_null_move(&mut self) {
        debug_assert!(!self.in_check());
        // Carry the child forward in place, as `do_move_recording` does.
        self.prev.push(self.st.clone());
        let mut key = self.st.key ^ zobrist::side();
        if let Some(ep) = self.st.ep_square.square() {
            key ^= zobrist::en_passant(ep.file());
            self.st.ep_square = SquareOrNone::NONE;
        }
        self.st.key = key;
        // The halfmove clock is deliberately NOT advanced. A null move is not a move: no
        // piece moved, so nothing about the fifty-move rule changed, and charging the
        // clock for it would damp every evaluation below a null-move search by an amount
        // that grows with how deep the search went.
        //
        // A null move IS irreversible for repetition purposes, though — nothing before it
        // can repeat with the same side to move — so the repetition walk is cut here.
        self.st.rep_window = 0;
        self.st.captured_piece = Piece::NONE;
        self.st.last_move = Move::NONE;
        self.st.checkers = Bitboard::EMPTY;

        self.side_to_move = !self.side_to_move;
        self.set_check_info();
        self.st.repetition = 0;
    }

    /// Undo the last null move.
    ///
    /// # Panics
    /// Panics when the chain holds only the root state.
    pub fn undo_null_move(&mut self) {
        assert!(!self.prev.is_empty(), "undo past the root of the state chain");
        self.st = self.prev.pop().expect("the chain was checked non-empty above");
        self.side_to_move = !self.side_to_move;
    }
}
