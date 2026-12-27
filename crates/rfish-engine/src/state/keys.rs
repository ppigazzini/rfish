//! The keys a stack frame stores for the history tables: which capture entry, which
//! continuation plane and which correction plane a move selects.
//!
//! The tables are the search's ([`crate::search::history`]). The keys sit below it because
//! the frame that holds them, [`StackEntry`](super::StackEntry), is shared.
//!
//! Golden: `Stockfish/src/history.h`.

use crate::board::bitboard::Bitboard;
use crate::board::position::Position;
use crate::board::types::{Move, PIECE_NB, Piece, PieceType, SQUARE_NB, Square};

/// Where one capture's history lives: the mover, the destination, whether the opponent
/// attacked it, and what stood on it -- every part read off the board BEFORE the move.
///
/// Built by [`CaptureKey::of`] alone, upstream a37ad9c85's `capture_entry`. Before it the
/// key was spelled out at six sites, two of them on the board AFTER the move, where an
/// en-passant capture was filed under a captured pawn that move ordering looks up under an
/// empty square, and a capture-promotion under the promoted piece rather than the pawn --
/// entries move ordering never reads. Four bytes, so a [`StackEntry`] carries one in the
/// padding a flag used to take.
///
/// [`StackEntry`]: crate::state::StackEntry
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CaptureKey {
    pc: Piece,
    to: Square,
    attacked: bool,
    captured: PieceType,
}

impl CaptureKey {
    /// The key a stack entry holds before its first capture. Never read: only a capture's
    /// stat score and its child's prior-capture bonus read a frame's key, and the make
    /// that precedes either writes it.
    pub const UNREAD: CaptureKey =
        CaptureKey { pc: Piece::NONE, to: Square::A1, attacked: false, captured: PieceType::None };

    /// The key of capture `mv` in `pos`, whose opponent attacks `threats`.
    #[inline(always)]
    #[must_use]
    pub fn of(pos: &Position, mv: Move, threats: Bitboard) -> CaptureKey {
        let to = mv.to();
        CaptureKey {
            pc: pos.moved_piece(mv),
            to,
            attacked: threats.contains(to),
            captured: pos.piece_on(to).piece_type(),
        }
    }

    /// The capturing piece, as an index.
    #[inline(always)]
    #[must_use]
    pub const fn mover(self) -> usize {
        self.pc.index()
    }

    /// The square it captures on, as an index.
    #[inline(always)]
    #[must_use]
    pub const fn to(self) -> usize {
        self.to.index()
    }

    /// Whether the opponent attacks that square, as an index.
    #[inline(always)]
    #[must_use]
    pub const fn attacked(self) -> usize {
        self.attacked as usize
    }

    /// The type of the captured piece, as an index.
    #[inline(always)]
    #[must_use]
    pub const fn captured(self) -> usize {
        self.captured.index()
    }
}

/// The flat index of a continuation plane.
///
/// A distinct type from [`CorrKey`] and the pawn table's row because all three are flat
/// indices into differently shaped tables. A `StackEntry` carries a continuation plane and a
/// correction plane side by side; the correction space is a SUBRANGE of the continuation
/// space, so as two `usize` a swap compiles, never panics, and silently reads the wrong plane.
///
/// No arithmetic, no `From<usize>`: an index is produced by [`cont_plane_index`] and consumed
/// by the continuation table, and there is no third thing to do with one.
/// Held at `u32` rather than `usize` because the DOMAIN says so: the table is
/// `2 * 2 * PIECE_NB * SQUARE_NB` planes, so a plane index needs twelve bits and a `usize`
/// spends sixty-four. Width is the one property of a flat index that is not free — a
/// `StackEntry` carries one of these beside a [`CorrKey`], and the eight bytes the pair wastes
/// are what pushed the entry over a cache line. The const block below asserts the bound
/// against the table's own shape, so it cannot go stale if the table grows.
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ContKey(u32);

impl ContKey {
    /// The plane given to a slot a picker never reads.
    ///
    /// Not every move-picker sequence reads all six planes: the quiescence and `ProbCut`
    /// sequences reach `score_quiets` only from `init_quiets`, which they never call. Those
    /// slots were `Option<usize>`, which put a branch per plane on the picker's hottest line
    /// -- 17.2M instructions on a bench, in a branch that could never be taken.
    ///
    /// A named constant says the same thing with no branch. Plane zero is also a REAL plane,
    /// the one a move by [`Piece::NONE`] to a1 selects, which no move can produce; that is
    /// what makes it safe to read as well as safe to name, and it is the same plane a stack
    /// entry with no previous move carries.
    pub const UNREAD: ContKey = ContKey(0);

    /// Index the named plane into the continuation table.
    #[inline(always)]
    #[must_use]
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// Whether the parent move was made while in check.
///
/// A two-variant type rather than a `bool` because it travelled next to [`WasCapture`], and
/// two adjacent booleans have nothing to tell them apart. Swapping them selects a different
/// plane of the continuation table — a valid entry of the wrong thing, which is the class
/// [`ContKey`] itself exists to close. That type was put on the RESULT and not on the
/// arguments.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InCheck {
    No,
    Yes,
}

/// Whether the parent move was a capture. See [`InCheck`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WasCapture {
    No,
    Yes,
}

impl InCheck {
    /// Read from the position's own flag.
    #[inline(always)]
    #[must_use]
    pub const fn of(yes: bool) -> InCheck {
        if yes { InCheck::Yes } else { InCheck::No }
    }
}

impl WasCapture {
    /// Read from the move picker's stage test.
    #[inline(always)]
    #[must_use]
    pub const fn of(yes: bool) -> WasCapture {
        if yes { WasCapture::Yes } else { WasCapture::No }
    }
}

/// The flat index of a continuation plane.
#[inline(always)]
#[must_use]
pub fn cont_plane_index(in_check: InCheck, capture: WasCapture, pc: Piece, to: Square) -> ContKey {
    let quadrant = (in_check as usize) * 2 + capture as usize;
    ContKey(((quadrant * PIECE_NB + pc.index()) * SQUARE_NB + to.index()) as u32)
}

/// The flat index of a continuation-correction plane.
///
/// Distinct from [`ContKey`] even though both are flat plane indices, because the correction
/// table is a quarter the size: every valid `CorrKey` is also a valid `ContKey`, so a swap
/// reads a real plane of the wrong table rather than panicking. See [`ContKey`].
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CorrKey(u32);

impl CorrKey {
    /// The plane a stack entry with no previous move carries, for the same reason
    /// [`ContKey::UNREAD`] does: it is the plane a [`Piece::NONE`] move to a1 selects.
    pub const UNREAD: CorrKey = CorrKey(0);

    /// Index the named plane into the correction table.
    #[inline(always)]
    #[must_use]
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// The flat index of a continuation-correction plane. Unlike the continuation history this
/// one is not split by check or capture.
#[inline(always)]
#[must_use]
pub fn corr_plane_index(pc: Piece, to: Square) -> CorrKey {
    CorrKey((pc.index() * SQUARE_NB + to.index()) as u32)
}

/// Assert each plane index's WIDTH against the table shape that implies it.
///
/// Both constructors truncate to `u32`. That is sound only while the table it addresses has
/// fewer planes than a `u32` can name, and a table is grown by editing its own declaration —
/// far from here. Stated against the shapes rather than against a literal, so it cannot go
/// stale: grow either table past the width and this fails to COMPILE, instead of silently
/// truncating an index at the constructor and reading a real plane of the wrong quadrant.
const _: () = {
    assert!(2 * 2 * PIECE_NB * SQUARE_NB <= u32::MAX as usize, "a continuation plane index");
    assert!(PIECE_NB * SQUARE_NB <= u32::MAX as usize, "a correction plane index");
};
