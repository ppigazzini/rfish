//! The feature transformer: the first and by far the largest layer.
//!
//! It turns the position's active feature indices into 1024 accumulated `i16` values per
//! perspective. Ninety-nine percent of the network's weights live here, and the whole design
//! of NNUE is that this layer can be updated incrementally rather than recomputed.
//!
//! # The accumulator is updated by DIFFING FEATURE SETS
//!
//! Upstream patches the accumulator from a per-move delta: `do_move` records which features
//! a move creates and destroys, and the accumulator applies exactly those. That needs the
//! board zone to compute a threat delta from the move's geometry — several hundred lines of
//! dense case analysis, and the reason this was the port's last open item.
//!
//! rfish takes a different route to the same place. The accumulator is a SUM OVER THE ACTIVE
//! SET, so any two positions' accumulators differ by exactly the set difference of their
//! features. Recomputing the active set is cheap — it is bitboard work — while applying a
//! feature is expensive, because each one touches 1024 weights. So rfish recomputes the SET
//! and diffs it against the last one, then applies only the difference.
//!
//! That is correct by construction rather than by case analysis: there is no delta logic to
//! get wrong, and `cargo xtask nnue-check` compares the result against upstream's own
//! evaluation position by position. It also handles the case upstream needs a king-bucket
//! cache for — a king move invalidating every feature — with no special path, because it is
//! simply a large diff.
//!
//! The cost is one set recomputation per evaluation that upstream does not pay. The saving
//! is the 1024-wide weight row for every feature that did NOT change, which is most of them.
//!
//! Golden: `Stockfish/src/nnue/nnue_feature_transformer.h`,
//! `Stockfish/src/nnue/nnue_accumulator.cpp`.

use crate::board::position::Position;
use crate::board::threats::{DirtyPawnPairs, DirtyThreat};
use crate::board::types::{COLOR_NB, Color, Key, MAX_PLY, Piece, Ply, PosKey, SQUARE_NB, Square};

use super::common::{Aligned, FT_MAX_VAL, L1, NetError, NetReader};
use super::features::{
    K32H3_BLOCKS, K32H3_DIMENSIONS, KaIndex, THREAT_AND_PP_DIMENSIONS, TpIndex, k32h3_delta,
    pawn_pair_active, pawn_pair_delta, psq_block, threat_active, threat_delta, threat_mirror,
};

/// The transformer's weights.
///
/// Around 112 MiB, all heap-allocated: an array this size cannot live in a stack frame and
/// cannot be a `static` without making the binary that size.
pub struct FeatureTransformer {
    /// One bias per output, shared by both perspectives.
    biases: Aligned<i16>,
    /// `weights[index * L1 + j]` for the king-piece features.
    ///
    /// `i8` since upstream `5c4cef0bf`, like the threat and pawn-pair rows below: each is widened
    /// to `i16` as it is folded in, so the two tables share one row shape. The vector-lane
    /// storage the `i16` rows needed for an aligned legacy-SSE memory operand went with them —
    /// a sign extension from memory takes no alignment.
    weights: Aligned<i8>,
    /// `threat_and_pp_weights[index * L1 + j]`, `i8` because these features are many and
    /// their individual contributions small.
    threat_and_pp_weights: Aligned<i8>,
}

impl std::fmt::Debug for FeatureTransformer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FeatureTransformer")
            .field("weight_bytes", &self.weight_bytes())
            .finish_non_exhaustive()
    }
}

/// Both perspectives' accumulated state for one position.
#[derive(Clone, Debug)]
pub struct Accumulator {
    /// `accumulation[perspective][j]`.
    pub accumulation: [Vec<i16>; COLOR_NB],
}

impl Default for Accumulator {
    fn default() -> Accumulator {
        Accumulator { accumulation: [vec![0; L1], vec![0; L1]] }
    }
}

/// One perspective's accumulator and the feature sets that produced it.
///
/// Per PERSPECTIVE, not per position, because the two sides go stale independently: every
/// feature a perspective sees is indexed against ITS OWN king square, so White's king moving
/// invalidates everything White sees and nothing Black sees.
///
/// Aligned to a cache line, which makes it 128 bytes where its fields need 96. It was 128
/// until upstream `a17c0ce28` took the eight-bucket PSQT head out of it, and putting the size
/// back measured cheaper at both tiers over the same nodes: −261,071 instructions at avx2 and
/// −459,347 at sse41 on `bench 16 1 8`. It costs no memory the previous layout did not use.
#[derive(Clone, Debug)]
#[repr(align(64))]
struct Side {
    /// The king square these were computed for, or `None` when the slot holds nothing.
    king: Option<Square>,
    /// A `Box<[i16]>`, which is NOT the refuted `Box<[i16; L1]>`. The array form gives the
    /// fold's tile loop a trip count of eight at COMPILE time and measured 6.1M WORSE at
    /// avx2, 1,592.2M to 1,598.3M: fully unrolling a loop that was already eight tiles of
    /// register-resident work buys nothing and costs code size. Do not re-derive that one.
    ///
    /// The slice form keeps the runtime length, so the loop is unchanged, and drops only the
    /// capacity word a `Vec` carries — which was dead weight, because this buffer's length
    /// never varies once written. That is worth having twice over: [`Side`] lands on 128
    /// bytes rather than 136, so `side[c]` and `plies[ply]` are addressed by a shift; and the
    /// three `resize(L1, 0)` calls and two `clear` + `extend_from_slice` pairs on the write
    /// path become nothing and a `copy_from_slice`, since the destination is already exactly
    /// as wide as it will ever be. Measured −3.35M at avx2 and −4.39M at sse41, all of it
    /// inside `transform`.
    ///
    /// It costs the lazy allocation `Vec::new()` bought: every slot is now full-width from
    /// construction, +916 KB peak RSS per worker. `computed_for` was always the emptiness
    /// flag, never the buffer's length, so nothing read the difference.
    acc: Box<[i16]>,
    /// The placement that produced the above. The king-piece features are diffed straight
    /// off this rather than recomputed and merged, so the set itself is never materialised.
    board: [Piece; SQUARE_NB],
    /// The position key this was computed for, or [`EMPTY_KEY`] when it holds nothing.
    ///
    /// A ply slot is only a legal base for a roll-forward when this still matches the key
    /// the search reached that ply with — the search may have left and returned, and the
    /// slot would then hold a cousin.
    computed_for: PosKey,
}

impl Side {
    fn empty() -> Side {
        Side {
            king: None,
            acc: vec![0; L1].into_boxed_slice(),
            board: [Piece::NONE; SQUARE_NB],
            computed_for: EMPTY_KEY,
        }
    }
}

/// One refresh-cache entry: an accumulator AND the threat set that produced it.
///
/// The set lives here and nowhere else. A ply slot never carries one, because the per-move
/// delta reaches it from records; a cache entry is reached by a DIFF, which needs the other
/// side of the comparison. Confining it to the 64 slots per perspective that a refresh
/// writes is what keeps set construction off the per-node path.
#[derive(Clone, Debug)]
struct CacheSlot {
    side: Side,
    /// The active threat and pawn-pair set, in whatever order it was generated.
    ///
    /// **Unordered on purpose.** The diff is a membership test against a bitmap rather than
    /// a merge walk, so nothing downstream reads an order and sorting would buy nothing.
    threats: Vec<TpIndex>,
}

impl CacheSlot {
    fn empty() -> CacheSlot {
        CacheSlot { side: Side::empty(), threats: Vec::new() }
    }
}

/// One ply of the accumulator stack: the state, and the move that reached it.
#[derive(Clone, Debug)]
struct PlySlot {
    /// This ply's accumulator, per perspective.
    side: [Side; COLOR_NB],
    /// The position key the search reached this ply with, written by `do_move`.
    reached: PosKey,
    /// The threat records of the move that reached this ply from the one below.
    dts: Vec<DirtyThreat>,
    /// The pawn placement that move changed.
    dpp: DirtyPawnPairs,
    /// Whether the two above describe the hop from the ply below.
    ///
    /// False at the root, and after any path that moved the position without recording.
    recorded: bool,
    /// The placement the search reached this ply with, stamped by `do_move` whether or not
    /// this ply is ever evaluated.
    ///
    /// A roll-forward walks a CHAIN of plies and materialises every one of them, so it needs
    /// each hop's own two placements to diff the king-piece half against. Only a computed ply
    /// carries one in its [`Side`], and the plies a chain steps through are by definition the
    /// ones that were NOT computed.
    board: [Piece; SQUARE_NB],
    /// The two king squares on that placement, so the walk-back can test the chain for a king
    /// move without scanning the board for one.
    king: [Square; COLOR_NB],
    /// Per perspective, its K32H3 block on that placement — the second half of the bucket
    /// every king-piece index is keyed off, stamped for the same reason.
    block: [u8; COLOR_NB],
}

impl PlySlot {
    fn empty() -> PlySlot {
        PlySlot {
            side: [Side::empty(), Side::empty()],
            reached: EMPTY_KEY,
            dts: Vec::new(),
            dpp: DirtyPawnPairs::default(),
            recorded: false,
            board: [Piece::NONE; SQUARE_NB],
            king: [Square::A1; COLOR_NB],
            block: [0; COLOR_NB],
        }
    }
}

/// Ply slots held, sized so the search can never need one that is not already there.
///
/// The search's ply is `si - STACK_BASE + 1` and its stack is `MAX_PLY + 10` deep, so this
/// bound covers every ply reachable. Sizing once removes the grow check from `record` and
/// `record_threats`, which sit on the per-node `do_move` path; an unused slot holds three
/// EMPTY `Vec`s and costs no allocation, so the whole array is a few hundred KiB of plain
/// fields per worker whether the search descends that far or not.
const PLY_SLOTS: usize = MAX_PLY + 10;

/// Scratch buffers an evaluation reuses, so a search does not allocate per node.
#[derive(Debug)]
pub struct EvalScratch {
    /// The position the live slots hold, or [`EMPTY_KEY`] when they hold nothing.
    key: PosKey,
    /// One accumulator per ply, upstream's `AccumulatorStack`.
    ///
    /// A single slot cannot serve a delta: after a subtree returns it holds a COUSIN, and no
    /// chain of recorded moves connects a cousin to the current position. Measured at an 11%
    /// one-hop rate. A slot per ply makes the parent always available, which is what turns
    /// the delta from "sometimes applicable" into the steady state.
    ///
    /// Grown on demand, so a worker that never evaluates does not pay for it.
    /// A boxed ARRAY, not a `Vec`: `PLY_SLOTS` is a constant, so every `plies[ply]` bounds
    /// check compares against an immediate rather than loading a length. The same change on
    /// the search stack was worth 16.0M instructions on a bench.
    plies: Box<[PlySlot; PLY_SLOTS]>,
    /// One slot per bucket per perspective — upstream's accumulator refresh cache, indexed by
    /// [`bucket`].
    ///
    /// A king move re-indexes EVERY feature that perspective sees, both orientations being
    /// keyed off the king square, and so does a change of K32H3 block -- the opponent's last
    /// queen leaving or a first one arriving, the last heavy piece leaving -- so the live slot
    /// after either is worth nothing and the diff against it is the whole set. What this holds is the last accumulator computed for each bucket, which is a
    /// far closer starting point than the biases: the diff against it is only the pieces that
    /// moved since, not all of them.
    ///
    /// Grown to [`BUCKETS`] slots on first use rather than allocated up front, because a worker
    /// that never evaluates should not pay for it.
    cache: [Vec<CacheSlot>; COLOR_NB],
    /// One slot per bucket per perspective holding the KING-PIECE half ALONE.
    ///
    /// Upstream's `AccumulatorCaches::Cache` is this and not [`EvalScratch::cache`]: it holds
    /// the biases plus the `K32H3` rows and no threat rows at all. Keeping that separately is
    /// what makes a king move cost a delta instead of a refresh — see
    /// [`FeatureTransformer::hybrid`], which reaches the child from
    ///
    /// ```text
    ///   K32H3(live, new king) + parent - K32H3(parent, old king) +- this move's threats
    /// ```
    ///
    /// and needs the two `K32H3` terms to exist without their threat rows mixed in. The full
    /// cache beside it cannot serve: its entries are a whole accumulator and the two halves
    /// cannot be separated once summed.
    ka_cache: [Vec<Side>; COLOR_NB],
    /// Freshly computed sets, reused between calls to avoid reallocating.
    ///
    /// Written ONLY on the refresh path. The delta path never builds a set, which is the
    /// whole of what this architecture buys — see [`FeatureTransformer::transform`].
    next_threats: [Vec<TpIndex>; COLOR_NB],
    /// The king-piece features one diff or one delta adds and removes, per perspective.
    adds: [Vec<KaIndex>; COLOR_NB],
    subs: [Vec<KaIndex>; COLOR_NB],
    /// A SECOND king-piece pair, because [`FeatureTransformer::hybrid`] holds two board
    /// diffs live at once: one bringing the new king square's cache to this position and one
    /// bringing the old king square's cache to the parent's.
    adds2: [Vec<KaIndex>; COLOR_NB],
    subs2: [Vec<KaIndex>; COLOR_NB],
    /// The same for the threat and pawn-pair features, collected SEPARATELY so that both
    /// kinds can be folded in one sweep of the accumulator: they read different weight
    /// tables, so they cannot share a list, but they can share the pass.
    tp_adds: [Vec<TpIndex>; COLOR_NB],
    tp_subs: [Vec<TpIndex>; COLOR_NB],
    /// The transformed features this evaluation produced, reused across evaluations.
    ///
    /// Held here rather than allocated in `Network::evaluate` because that is the per-node
    /// path: a `vec![0u8; L1]` there is a malloc, a 1 KiB zero-fill and a free per
    /// evaluation, and `transform` overwrites every one of those bytes before anything
    /// reads them. Aligned because it is the input side of the affine layer's vector loads,
    /// which is what upstream's `alignas(CacheLineSize)` on the same buffer is for.
    transformed: Aligned<u8>,
    /// One bit per threat-and-pawn-pair feature, used to diff two sets by MEMBERSHIP.
    ///
    /// Every pass leaves it all-zero, so it never has to be cleared in bulk: the walk that
    /// reads a bit is the walk that clears it. Grown on first use, like the refresh cache,
    /// so a worker that never evaluates does not pay for it.
    mark: Vec<u64>,
}

/// How many hops a roll-forward will walk back through.
///
/// **The cap stopped being the load-bearing constant when the roll started stamping every
/// ply it steps through.** While the chain was concatenated into one fold it had to be tiny:
/// records do not cancel before they are applied, so a piece that moved twice contributed
/// four rows rather than two, and a longer chain bought nothing for the next evaluation
/// because it wrote only its last ply. Search instructions at avx2 over the same 163,081
/// nodes, with that fold: 2,174M at one hop, 2,025M at two, 2,026M at three, 2,044M at four,
/// 2,131M at five, 2,232M at eight.
///
/// Hop by hop the curve runs the other way, on the same workload: 1,682M at two, 1,628M at
/// four, 1,603M at eight, **1,601M at twelve**, and 1,601M at sixteen, thirty-two and
/// sixty-four. It is a plateau rather than a peak — twelve is simply where the chains this
/// search actually walks run out, so a larger cap describes the same walk.
///
/// The cap is now a BOUND on the worst case rather than a tuning knob: the measured average
/// is 1.32 hops per roll-forward over 101,639 of them, because a chain walked once leaves
/// every ply it covered ready for the next evaluation to reach in one.
const HOP_CAP: usize = 12;

/// How many hops the KING-MOVE delta will walk back through.
///
/// Separate from [`HOP_CAP`], and much smaller, because the two paths pay for a longer chain
/// in opposite currencies. A roll-forward materialises every ply it steps through, so a long
/// chain leaves work done; the king-move delta materialises only its last ply, so a long
/// chain is pure cost — its threat records concatenate without cancelling, and its two
/// king-piece cache entries get dragged to a FURTHER board on every call, which is what
/// makes them thrash.
const HYBRID_HOP_CAP: usize = 3;

/// How many `u64` words cover the threat-and-pawn-pair feature space.
const MARK_WORDS: usize = THREAT_AND_PP_DIMENSIONS.div_ceil(64);

/// The key of a slot no evaluation has filled yet. No real position hashes to it.
const EMPTY_KEY: PosKey = PosKey::new(Key::MAX);

/// Refresh-cache slots per perspective: one per king square, in each K32H3 block.
const BUCKETS: usize = K32H3_BLOCKS * SQUARE_NB;

/// The cache slot a king square and a K32H3 block select: upstream's `cache[psqBlock][ksq]`,
/// flattened.
#[inline(always)]
fn bucket(ksq: Square, block: u8) -> usize {
    usize::from(block) * SQUARE_NB + ksq.index()
}

impl Default for EvalScratch {
    fn default() -> EvalScratch {
        EvalScratch {
            key: EMPTY_KEY,
            plies: match vec![PlySlot::empty(); PLY_SLOTS].into_boxed_slice().try_into() {
                Ok(b) => b,
                // Built with exactly PLY_SLOTS elements, so this cannot fail. A match rather
                // than `expect`, because the error type is the boxed slice itself.
                Err(_) => unreachable!("the vec was built with exactly PLY_SLOTS items"),
            },
            cache: [Vec::new(), Vec::new()],
            ka_cache: [Vec::new(), Vec::new()],
            next_threats: [Vec::new(), Vec::new()],
            adds: [Vec::new(), Vec::new()],
            subs: [Vec::new(), Vec::new()],
            adds2: [Vec::new(), Vec::new()],
            subs2: [Vec::new(), Vec::new()],
            tp_adds: [Vec::new(), Vec::new()],
            tp_subs: [Vec::new(), Vec::new()],
            mark: Vec::new(),
            transformed: Aligned::new(L1),
        }
    }
}

impl EvalScratch {
    /// The transformed features the last [`FeatureTransformer::transform`] wrote.
    #[must_use]
    pub fn transformed(&self) -> &[u8] {
        &self.transformed
    }

    /// Forget every cached accumulator.
    ///
    /// Not needed for correctness — a diff against any position is still exact — but a
    /// caller that has jumped somewhere unrelated saves the work of a large diff.
    pub fn reset(&mut self) {
        self.key = EMPTY_KEY;
        for i in 0..COLOR_NB {
            self.cache[i].clear();
            self.ka_cache[i].clear();
        }
        self.invalidate_plies();
    }

    /// Mark every ply slot as holding nothing, keeping its buffers.
    ///
    /// Invalidated IN PLACE, never by `clear()`. A slot owns three heap buffers — an
    /// accumulator per perspective and a threat-record list — so clearing drops them all and
    /// the next descent re-allocates every one on its way down. It is also what sizes the
    /// vector, and `PLY_SLOTS` is the promise that every ply the search can reach is already
    /// there: emptying it breaks that promise as well as the allocations.
    ///
    /// Resetting the validity fields is exactly as strong, because it leaves each slot saying
    /// precisely what `PlySlot::empty` says: no key, no king, nothing recorded.
    fn invalidate_plies(&mut self) {
        for slot in &mut self.plies {
            slot.reached = EMPTY_KEY;
            slot.recorded = false;
            slot.dts.clear();
            slot.dpp = DirtyPawnPairs::default();
            for side in &mut slot.side {
                side.computed_for = EMPTY_KEY;
                side.king = None;
            }
        }
    }

    /// Drop the ply stack, keeping the refresh cache.
    ///
    /// Every ply from one is stamped by the `do_move` that reached it, so a slot the search
    /// has left cannot be mistaken for one it stands on. Ply ZERO has no such stamp — it is
    /// written only by the evaluation itself — so a root that changes without ply zero being
    /// re-evaluated would leave a slot that agrees with itself about the wrong position.
    /// Invalidating every slot per search is what closes that.
    ///
    /// Invalidated IN PLACE, not by `clear()`. A slot owns three heap buffers — an
    /// accumulator per perspective and a threat-record list — so clearing drops them all and
    /// the next descent re-allocates every one on its way down. Resetting the validity
    /// fields is exactly as strong, because it leaves each slot saying precisely what
    /// `PlySlot::empty` says: no key, no king, nothing recorded.
    ///
    /// The refresh cache survives on purpose: its entries are keyed by king square and are
    /// exact for any position that reaches them, so a new search inherits them.
    pub fn new_search(&mut self) {
        self.invalidate_plies();
        self.key = EMPTY_KEY;
    }

    /// Record the hop that reached `ply`, so the accumulator there can roll forward.
    ///
    /// Called from the search's own `do_move`. The records are consumed by
    /// [`FeatureTransformer::transform`] at that ply and at any ply below it that walks back
    /// through this one.
    pub fn record(&mut self, ply: Ply, pos: &Position, key: PosKey, dpp: DirtyPawnPairs) {
        let slot = &mut self.plies[ply.index()];
        slot.reached = key;
        slot.dpp = dpp;
        slot.recorded = true;
        slot.board = *pos.board();
        slot.king = [pos.king_square(Color::White), pos.king_square(Color::Black)];
        slot.block = [psq_block(pos, Color::White), psq_block(pos, Color::Black)];
    }

    /// The list [`EvalScratch::record`] appends this hop's threat records to.
    ///
    /// Handed out before the move is made, because `do_move_recording` fills it as it moves
    /// the pieces. Cleared here so the caller never has to remember to.
    pub fn record_threats(&mut self, ply: Ply) -> &mut Vec<DirtyThreat> {
        self.plies[ply.index()].dts.clear();
        &mut self.plies[ply.index()].dts
    }

    /// Mark the hop that reached `ply` as one no records describe.
    ///
    /// A null move needs none — it moves no piece, so no threat and no pawn pair changes —
    /// but anything else that advances a ply without recording must say so, or the roll
    /// forward would skip a move.
    pub fn record_null(&mut self, ply: Ply, pos: &Position, key: PosKey) {
        let slot = &mut self.plies[ply.index()];
        slot.reached = key;
        slot.dts.clear();
        slot.dpp = DirtyPawnPairs::default();
        slot.recorded = true;
        slot.board = *pos.board();
        slot.king = [pos.king_square(Color::White), pos.king_square(Color::Black)];
        slot.block = [psq_block(pos, Color::White), psq_block(pos, Color::Black)];
    }
}

/// Accumulator entries the fold carries at once.
///
/// Measured rather than reasoned, and measured three times. Too small and the per-tile sweep
/// overhead — the copy in and the copy out — is paid too many times; too large and the
/// running values no longer stay in registers across the row loop.
///
/// **The peak is a property of the TIER, and this was one value for a long time because every
/// sweep that set it predates [`FeatureTransformer::fold_hybrid`]**, which reads THREE source
/// tiles where [`FeatureTransformer::fold_into`] reads one. Disassembled at sse41 with a
/// 128-lane tile, `transform` spilled 58 vector stores and reloaded 45, against 10 and 7 at
/// avx2, and the row loop round-tripped one lane through the stack on EVERY applied row: 128
/// `i16` is 16 `xmm`, which is the whole register file.
///
/// Re-swept at HEAD, search instructions on `bench 16 1 8`, startup subtracted:
///
/// | TILE | 32 | 64 | 128 | 256 |
/// |---|---|---|---|---|
/// | sse41 | 2,594M | **2,261M** | 2,421M | — |
/// | avx2 | — | 1,688M | **1,505M** | 1,589M |
///
/// 64 is worth **160.4M at sse41**, where the previous sweep had measured it LOSING, and it
/// costs 183M at avx2. ../mcfish tiers the same constant the same way and calls it
/// `ROW_TILE_WIDTH`: 64 / 128 / 256 for sse41 / avx2 / avx512.
///
/// **The AVX-512 tiers keep 128, because 256 loses there on time.** It retires 5.00% fewer
/// instructions at avx512icl and 4.95% fewer at avx512, and takes 1.0% to 1.4% MORE cycles
/// with 14% more cache misses, by the hardware counters over interleaved pairs. 256 is
/// ../mcfish's value there; `docs/engine-eval.md` has the figures.
///
/// Every value divides `L1`, and none of them moves a score: a tile bounds how many lanes are
/// carried at once, and each lane accumulates the same rows in the same order — which
/// `arch-determinism` checks, all five tiers reading 2508687.
#[cfg(target_feature = "avx2")]
const TILE: usize = 128;
#[cfg(not(target_feature = "avx2"))]
const TILE: usize = 64;

/// Tiles in an accumulator, and in a weight row.
const TILES: usize = L1 / TILE;

/// One threat or pawn-pair feature's weights.
type TpRow = [i8; L1];

/// How many rows of a list a fold looks up before it walks the tiles.
///
/// No delta on the bench has more, and one refresh in 180 does.
const LOOKED_UP: usize = 32;

/// What a looked-up slot past the end of its list points at.
static NO_ROW: TpRow = [0; L1];

/// An accumulator as its tiles.
#[inline(always)]
fn tiles(acc: &[i16]) -> &[[i16; TILE]; TILES] {
    acc.as_chunks::<TILE>().0.first_chunk().expect("an accumulator is L1 wide")
}

/// [`tiles`], to write.
#[inline(always)]
fn tiles_mut(acc: &mut [i16]) -> &mut [[i16; TILE]; TILES] {
    acc.as_chunks_mut::<TILE>().0.first_chunk_mut().expect("an accumulator is L1 wide")
}

/// [`FT_MAX_VAL`] at the accumulator's own width.
const FT_MAX: i16 = FT_MAX_VAL as i16;

/// Half an accumulator: the pairwise product pairs entry `j` with entry `j + HALF`.
///
/// A named constant rather than `L1 / 2` at the use site, because it is the LENGTH the two
/// walks are stated against — see the end of [`FeatureTransformer::transform`].
const HALF: usize = L1 / 2;

impl FeatureTransformer {
    /// An unloaded transformer with every weight zero.
    #[must_use]
    pub fn new() -> FeatureTransformer {
        FeatureTransformer {
            biases: Aligned::new(L1),
            weights: Aligned::new(L1 * K32H3_DIMENSIONS),
            threat_and_pp_weights: Aligned::new(L1 * THREAT_AND_PP_DIMENSIONS),
        }
    }

    /// How many bytes of weights this transformer holds.
    #[must_use]
    pub fn weight_bytes(&self) -> usize {
        self.biases.len() * 2 + self.weights.len() + self.threat_and_pp_weights.len()
    }

    /// Read the transformer's parameters.
    ///
    /// **The order is the file's, and it is not negotiable.** Biases, then the threat
    /// weights, then the pawn-pair weights, then the king-piece weights. Every block is plain
    /// little-endian since upstream `5c4cef0bf` dropped the LEB128 compression: the `i16` biases
    /// and three `i8` weight blocks.
    pub fn read(&mut self, r: &mut NetReader<impl std::io::Read>) -> Result<(), NetError> {
        use super::features::{PP_DIMENSIONS, THREAT_DIMENSIONS};
        let threat_dims = THREAT_DIMENSIONS as usize;
        let pp_dims = PP_DIMENSIONS as usize;

        r.i16s(&mut self.biases)?;

        let (threat_w, pp_w) = self.threat_and_pp_weights.split_at_mut(threat_dims * L1);
        r.i8s(threat_w)?;
        r.i8s(&mut pp_w[..pp_dims * L1])?;

        r.i8s(&mut self.weights)?;

        // `permute_weights` is skipped on purpose: it exists only so a vector `packus` can
        // read adjacent lanes in order, and the permutation is the identity when no vector
        // path is compiled. rfish has none, so applying it and its inverse would cancel.
        Ok(())
    }

    /// Diff two sets by MEMBERSHIP, applying only what differs.
    ///
    /// Neither set is ordered. A feature index encodes exactly one (attacker, from, to,
    /// attacked) or pawn-pair tuple, so a set holds no duplicates, and for duplicate-free
    /// sets "is this index in the other one" is a complete and exact diff — which a bitmap
    /// answers in constant time per feature and a merge walk answers only after both sides
    /// have been SORTED.
    ///
    /// Sorting was what the old merge walk cost: the sets run to a few dozen features and
    /// the comparison sort over them was among the largest single symbols in the profile,
    /// against an upstream that sorts nothing at all. Three linear passes replace it —
    /// mark the old set, walk the new set clearing what both hold and collecting what only
    /// the new one has, then walk the old set again collecting what is still marked. The
    /// third pass is what returns the bitmap to all-zero, so there is no clearing sweep
    /// over the whole feature space and the next call inherits a clean one.
    ///
    /// The walk only COLLECTS what changed; [`FeatureTransformer::fold_rows_i16`] and its
    /// byte-wide twin then apply the whole collection in one sweep of the accumulator. Doing
    /// it a feature at a time meant reading and writing all 1024 entries once per changed
    /// feature, which is the same weight traffic and several times the accumulator traffic.
    /// Upstream folds its add and subtract lists in one pass for the same reason.
    ///
    /// Order does not matter to the result: the accumulator is wrapping `i16`, which is
    /// associative and commutative under the additions applied here, so collecting first
    /// changes nothing about the value.
    fn collect_diff(
        old: &[TpIndex],
        new: &[TpIndex],
        adds: &mut Vec<TpIndex>,
        subs: &mut Vec<TpIndex>,
        mark: &mut [u64],
    ) {
        adds.clear();
        subs.clear();

        // Every index is bounded by the feature space it is drawn from, so the bitmap needs
        // no bounds arithmetic beyond the word split.
        debug_assert!(
            old.iter().chain(new).all(|&f| (f.get() as usize) < THREAT_AND_PP_DIMENSIONS)
        );

        for &f in old {
            let (w, b) = (f.get() as usize / 64, 1u64 << (f.get() % 64));
            mark[w] |= b;
        }
        // A hit means both sets hold it and the accumulator already has it; clearing the bit
        // as it is read leaves exactly the old-only features standing for the pass below.
        for &f in new {
            let (w, b) = (f.get() as usize / 64, 1u64 << (f.get() % 64));
            if mark[w] & b == 0 {
                adds.push(f);
            } else {
                mark[w] &= !b;
            }
        }
        for &f in old {
            let (w, b) = (f.get() as usize / 64, 1u64 << (f.get() % 64));
            if mark[w] & b != 0 {
                subs.push(f);
                mark[w] &= !b;
            }
        }
    }

    /// Fold both feature kinds from `src` into `dst`, in ONE sweep, without a copy.
    ///
    /// Three things upstream's `update_accumulator_incremental` does that applying the two
    /// kinds separately does not:
    ///
    /// - the source is READ rather than copied. Seeding `dst` from `src` and then folding in
    ///   place moves 1024 entries that the fold is about to rewrite anyway;
    /// - the accumulator is swept ONCE rather than twice. Each kind reads its own weight
    ///   table, so the lists cannot merge, but the tile they land in can be held across both;
    /// - the tile stays in registers for the whole of it, which is the reason [`TILE`] exists.
    fn fold_into(
        &self,
        src: &[i16],
        dst: &mut [i16],
        ka: (&[KaIndex], &[KaIndex]),
        tp: (&[TpIndex], &[TpIndex]),
    ) {
        // One hop is one move, so each king-piece list names one row or two: a quiet move and
        // a promotion one each way, a capture two removed, castling two of both. Each case is
        // its own body, upstream's 428d7c76b, so no tile tests how long its lists are.
        debug_assert!(ka.0.len() <= 2 && ka.1.len() <= 2, "a hop folded more than one move");
        match (ka.1, ka.0) {
            (&[s], &[a]) => self.fold_tiles(src, dst, (&[a], &[s]), tp),
            (&[s, t], &[a]) => self.fold_tiles(src, dst, (&[a], &[s, t]), tp),
            (&[s, t], &[a, b]) => self.fold_tiles(src, dst, (&[a, b], &[s, t]), tp),
            _ => self.fold_tiles(src, dst, ka, tp),
        }
    }

    /// The sweep of [`FeatureTransformer::fold_into`], inlined into each of its cases.
    #[inline(always)]
    fn fold_tiles(
        &self,
        src: &[i16],
        dst: &mut [i16],
        ka: (&[KaIndex], &[KaIndex]),
        tp: (&[TpIndex], &[TpIndex]),
    ) {
        // The king-piece table viewed as TILE-wide ROWS, once for the whole call. `base` was
        // `index * L1 + off` and the row was taken with a range slice, so every one of the
        // four inner loops paid a range bounds test and then walked a `zip` iterator: 94.5M
        // instructions of `slice::iter` and `ptr::non_null` machinery sat inside `transform`
        // on that alone. `L1` is a whole number of tiles, so a row is just
        // `index * ROWS_PER_FEATURE + t`, and indexing two `[i16; TILE]` arrays by
        // `0..TILE` needs no check at either end.
        const ROWS_PER_FEATURE: usize = L1 / TILE;
        let ka_rows = <[i8]>::as_chunks::<TILE>(&self.weights).0;
        let (mut sub_rows, mut add_rows) = ([&NO_ROW; LOOKED_UP], [&NO_ROW; LOOKED_UP]);
        let (subs, adds) = (self.look_up(tp.1, &mut sub_rows), self.look_up(tp.0, &mut add_rows));
        let (from, to) = (tiles(src), tiles_mut(dst));
        for (t, o) in (0..L1).step_by(TILE).enumerate() {
            let mut tile = from[t];
            for &index in ka.1 {
                let w = &ka_rows[index.get() as usize * ROWS_PER_FEATURE + t];
                for j in 0..TILE {
                    // Wrapping is upstream's behaviour: the accumulator is `i16` and the
                    // trainer keeps the sum in range, so a wrap here means a corrupt net
                    // rather than a value to saturate.
                    tile[j] = tile[j].wrapping_sub(i16::from(w[j]));
                }
            }
            for &index in ka.0 {
                let w = &ka_rows[index.get() as usize * ROWS_PER_FEATURE + t];
                for j in 0..TILE {
                    tile[j] = tile[j].wrapping_add(i16::from(w[j]));
                }
            }
            for row in subs {
                let w: &[i8; TILE] = row[o..].first_chunk().expect("a tile inside the row");
                for j in 0..TILE {
                    tile[j] = tile[j].wrapping_sub(i16::from(w[j]));
                }
            }
            for row in adds {
                let w: &[i8; TILE] = row[o..].first_chunk().expect("a tile inside the row");
                for j in 0..TILE {
                    tile[j] = tile[j].wrapping_add(i16::from(w[j]));
                }
            }
            to[t] = tile;
        }
        self.fold_rest(dst, tp);
    }

    /// The rows of `list`, up to [`LOOKED_UP`] of them, written to `at`.
    ///
    /// Once a fold, where an index into the table inside the tile loop is a bounds test, a
    /// scale and an add for every row of every tile. `at` belongs to the caller: returned by
    /// value it is copied twice, which costs most of what the lookup saves.
    #[inline(always)]
    fn look_up<'a, 'b>(
        &'a self,
        list: &[TpIndex],
        at: &'b mut [&'a TpRow; LOOKED_UP],
    ) -> &'b [&'a TpRow] {
        let table = self.threat_and_pp_weights.as_chunks::<L1>().0;
        for (slot, index) in at.iter_mut().zip(list) {
            *slot = &table[index.get() as usize];
        }
        &at[..list.len().min(LOOKED_UP)]
    }

    /// Fold what [`FeatureTransformer::look_up`] left of either list.
    #[inline(always)]
    fn fold_rest(&self, acc: &mut [i16], tp: (&[TpIndex], &[TpIndex])) {
        if tp.0.len().max(tp.1.len()) > LOOKED_UP {
            self.fold_long(acc, tp);
        }
    }

    /// One row at a time: a list this long is a refresh far from the board its entry holds.
    #[cold]
    #[inline(never)]
    fn fold_long(&self, acc: &mut [i16], (adds, subs): (&[TpIndex], &[TpIndex])) {
        let table = self.threat_and_pp_weights.as_chunks::<L1>().0;
        for index in subs.iter().skip(LOOKED_UP) {
            for (a, &w) in acc.iter_mut().zip(&table[index.get() as usize]) {
                *a = a.wrapping_sub(i16::from(w));
            }
        }
        for index in adds.iter().skip(LOOKED_UP) {
            for (a, &w) in acc.iter_mut().zip(&table[index.get() as usize]) {
                *a = a.wrapping_add(i16::from(w));
            }
        }
    }

    /// Fold in place, and MIRROR each finished tile to a second destination.
    ///
    /// The refresh path has two consumers for the same 1024 values: the ply slot the search
    /// reads, and the cache slot the next refresh for this king square starts from. Folding
    /// into one and then copying to the other re-reads and re-writes the whole 2 KiB row that
    /// was just written; mirroring the tile while it is still in registers writes each entry
    /// to both places once and reads it back never.
    ///
    /// `acc` is the cache slot's own row, so it is both the source and the first destination
    /// — a refresh's base is by definition the entry it is about to replace.
    fn fold_mirror(
        &self,
        acc: &mut [i16],
        mirror: &mut [i16],
        ka: (&[KaIndex], &[KaIndex]),
        tp: (&[TpIndex], &[TpIndex]),
    ) {
        // The king-piece table as TILE-wide ROWS, exactly as [`FeatureTransformer::fold_into`]
        // takes it: `index * ROWS_PER_FEATURE + t` indexes a `[_; TILE]` array, where a
        // `base..base + TILE` range slice costs a bounds test per row and then walks a `zip`
        // iterator over it. That shape was worth 19.3M on the delta path; the refresh path is
        // the other half of the same fold and had been left behind, and it is worth 28.9M
        // here because a refresh applies MORE rows than a one-hop delta does.
        const ROWS_PER_FEATURE: usize = L1 / TILE;
        let ka_rows = <[i8]>::as_chunks::<TILE>(&self.weights).0;
        let (mut sub_rows, mut add_rows) = ([&NO_ROW; LOOKED_UP], [&NO_ROW; LOOKED_UP]);
        let (subs, adds) = (self.look_up(tp.1, &mut sub_rows), self.look_up(tp.0, &mut add_rows));
        let (slot, copy) = (tiles_mut(acc), tiles_mut(mirror));
        for (t, o) in (0..L1).step_by(TILE).enumerate() {
            let mut tile = slot[t];
            for &index in ka.1 {
                let w = &ka_rows[index.get() as usize * ROWS_PER_FEATURE + t];
                for j in 0..TILE {
                    // Wrapping is upstream's behaviour: the accumulator is `i16` and the
                    // trainer keeps the sum in range, so a wrap here means a corrupt net
                    // rather than a value to saturate.
                    tile[j] = tile[j].wrapping_sub(i16::from(w[j]));
                }
            }
            for &index in ka.0 {
                let w = &ka_rows[index.get() as usize * ROWS_PER_FEATURE + t];
                for j in 0..TILE {
                    tile[j] = tile[j].wrapping_add(i16::from(w[j]));
                }
            }
            for row in subs {
                let w: &[i8; TILE] = row[o..].first_chunk().expect("a tile inside the row");
                for j in 0..TILE {
                    tile[j] = tile[j].wrapping_sub(i16::from(w[j]));
                }
            }
            for row in adds {
                let w: &[i8; TILE] = row[o..].first_chunk().expect("a tile inside the row");
                for j in 0..TILE {
                    tile[j] = tile[j].wrapping_add(i16::from(w[j]));
                }
            }
            slot[t] = tile;
            copy[t] = tile;
        }
        self.fold_rest(acc, tp);
        self.fold_rest(mirror, tp);
    }

    /// Fold king-piece rows into an accumulator IN PLACE.
    ///
    /// The king-piece cache's own update: [`FeatureTransformer::hybrid`] brings two of its
    /// entries to two different boards before combining them, and neither is a copy from
    /// somewhere else. Same tile shape and same indexed rows as the folds above, with no
    /// source to read and no threat table to touch.
    fn fold_ka_inplace(&self, acc: &mut [i16], ka: (&[KaIndex], &[KaIndex])) {
        const ROWS_PER_FEATURE: usize = L1 / TILE;
        let ka_rows = <[i8]>::as_chunks::<TILE>(&self.weights).0;
        for (t, chunk) in acc.as_chunks_mut::<TILE>().0.iter_mut().enumerate() {
            let mut tile = *chunk;
            for &index in ka.1 {
                let w = &ka_rows[index.get() as usize * ROWS_PER_FEATURE + t];
                for j in 0..TILE {
                    // Wrapping is upstream's behaviour: the accumulator is `i16` and the
                    // trainer keeps the sum in range, so a wrap here means a corrupt net
                    // rather than a value to saturate.
                    tile[j] = tile[j].wrapping_sub(i16::from(w[j]));
                }
            }
            for &index in ka.0 {
                let w = &ka_rows[index.get() as usize * ROWS_PER_FEATURE + t];
                for j in 0..TILE {
                    tile[j] = tile[j].wrapping_add(i16::from(w[j]));
                }
            }
            *chunk = tile;
        }
    }

    /// `dst = a + parent - b`, then this move's threat rows, in ONE sweep.
    ///
    /// The king-move delta's combining step. Three accumulators are read and one written,
    /// and the tile stays in registers across all four the way
    /// [`FeatureTransformer::fold_into`]'s does — folding the three-way sum and then the
    /// threat rows in separate passes would sweep 1024 entries twice for one result.
    ///
    /// Why the sum is the child's accumulator is argued at [`FeatureTransformer::hybrid`];
    /// the biases cancel to exactly one copy, which is the property that makes this a sum of
    /// accumulators rather than of differences.
    fn fold_hybrid(
        &self,
        a: &[i16],
        parent: &[i16],
        b: &[i16],
        dst: &mut [i16],
        tp: (&[TpIndex], &[TpIndex]),
    ) {
        let (mut sub_rows, mut add_rows) = ([&NO_ROW; LOOKED_UP], [&NO_ROW; LOOKED_UP]);
        let (subs, adds) = (self.look_up(tp.1, &mut sub_rows), self.look_up(tp.0, &mut add_rows));
        let (a, parent, b, to) = (tiles(a), tiles(parent), tiles(b), tiles_mut(dst));
        for (t, o) in (0..L1).step_by(TILE).enumerate() {
            let (av, pv, bv) = (&a[t], &parent[t], &b[t]);
            let mut tile = [0i16; TILE];
            for j in 0..TILE {
                tile[j] = av[j].wrapping_add(pv[j]).wrapping_sub(bv[j]);
            }
            for row in subs {
                let w: &[i8; TILE] = row[o..].first_chunk().expect("a tile inside the row");
                for j in 0..TILE {
                    tile[j] = tile[j].wrapping_sub(i16::from(w[j]));
                }
            }
            for row in adds {
                let w: &[i8; TILE] = row[o..].first_chunk().expect("a tile inside the row");
                for j in 0..TILE {
                    tile[j] = tile[j].wrapping_add(i16::from(w[j]));
                }
            }
            to[t] = tile;
        }
        self.fold_rest(dst, tp);
    }

    /// The active feature sets, one per perspective, in generation order.
    ///
    /// Deliberately NOT sorted: [`FeatureTransformer::diff_apply`] tests membership rather
    /// than merging, so an order would cost a comparison sort per evaluation and buy
    /// nothing. Upstream sorts nothing here either.
    fn active_sets(
        pos: &Position,
        wanted: [bool; COLOR_NB],
        threats: &mut [Vec<TpIndex>; COLOR_NB],
    ) {
        for (t, w) in threats.iter_mut().zip(wanted) {
            if w {
                t.clear();
            }
        }
        threat_active(pos, wanted, threats);
        pawn_pair_active(pos, wanted, threats);
    }

    /// The nearest ancestor ply whose accumulator this one can roll forward from.
    ///
    /// Three conditions, and all three are cheap. The base must have been COMPUTED for the
    /// position the search actually reached that ply with — the search leaves and returns,
    /// and a slot it left behind holds a cousin. It must have been computed against the SAME
    /// bucket — king square and K32H3 block — because every king-piece index a perspective
    /// sees is keyed off both. And every hop between must be recorded, or the
    /// chain has a gap no records describe.
    fn rollforward_base(
        scratch: &EvalScratch,
        p: Color,
        ply: usize,
        ksq: Square,
        block: u8,
    ) -> Option<usize> {
        let i = p.index();
        let mut at = ply;
        loop {
            let slot = &scratch.plies[at];
            // Every ply the chain covers is MATERIALISED against `ksq`, so the king square
            // has to be `ksq` at every one of them and not only at the base. Concatenating
            // the chain into one fold did not need this — nothing between was written, so
            // nothing between had to be a valid accumulator — but stamping the intermediates
            // is the whole point here, and one stamped against a king square the position
            // did not have would be read as valid by the next evaluation. The block is the
            // other half of the same bucket and is held to the same rule.
            //
            // It costs almost nothing: a king moves rarely, a block changes a few times a
            // game, and the base has always had to match anyway.
            if slot.king[i] != ksq || slot.block[i] != block {
                return None;
            }
            let side = &slot.side[i];
            if side.computed_for != EMPTY_KEY
                && side.computed_for == slot.reached
                && side.king == Some(ksq)
            {
                return Some(at);
            }
            // Step below only through a hop whose records exist.
            if at == 0 || !slot.recorded || ply - at >= HOP_CAP {
                return None;
            }
            at -= 1;
        }
    }

    /// Roll `base`'s accumulator forward to this position, ONE HOP AT A TIME.
    ///
    /// **No feature set is built here, and that is the point.** The king-piece half comes
    /// from a board diff; the threat and pawn-pair half comes from the hops' own records,
    /// where it used to come from rebuilding both sets and diffing them.
    ///
    /// **Every ply the chain covers is written, not just the last one.** That is upstream's
    /// `AccumulatorStack::evaluate` shape and it is what makes the walk-back pay for itself:
    /// a materialised intermediate is a base the NEXT evaluation can reach in a single hop,
    /// so the chain a subtree walks once it does not walk again. Concatenating every hop's
    /// records into one fold looks cheaper per traversal — one sweep of the accumulator
    /// rather than one per hop — and is dearer in total, because it leaves every ply it
    /// steps over exactly as stale as it found it AND because records do not cancel before
    /// they are applied, so a piece that moved twice contributes four rows rather than two.
    /// Measured: with the whole chain concatenated, an uncapped walk folds 28.1 rows per
    /// roll-forward against a refresh's 17.3, which is why the cap it needed was two.
    fn roll_forward(
        &self,
        p: Color,
        ply: usize,
        base: usize,
        ksq: Square,
        block: u8,
        scratch: &mut EvalScratch,
    ) {
        let i = p.index();
        for hop in base + 1..=ply {
            scratch.adds[i].clear();
            scratch.subs[i].clear();
            scratch.tp_adds[i].clear();
            scratch.tp_subs[i].clear();

            // Split the borrow by FIELD -- the stack is read while the collection buffers
            // are written, and the two are distinct fields of the same scratch.
            let (plies, adds, subs) = (&scratch.plies, &mut scratch.adds[i], &mut scratch.subs[i]);
            let (from, to) = (&plies[hop - 1].board, &plies[hop].board);
            k32h3_delta(from, to, p, ksq, block, adds, subs);
            let (plies, adds, subs) =
                (&scratch.plies, &mut scratch.tp_adds[i], &mut scratch.tp_subs[i]);
            threat_delta(&plies[hop].dts, p, ksq, adds, subs);
            pawn_pair_delta(&plies[hop].dpp, p, ksq, adds, subs);

            // Read one ply and write the next, both of them elements of the same stack:
            // split it so the fold reads the source and writes the destination in one pass.
            let (plies, adds, subs, tp_adds, tp_subs) = (
                &mut scratch.plies,
                &scratch.adds[i],
                &scratch.subs[i],
                &scratch.tp_adds[i],
                &scratch.tp_subs[i],
            );
            let (below, at) = plies.split_at_mut(hop);
            let src = &below[hop - 1].side[i];
            // Split the destination ply by FIELD too: its accumulator is written while its
            // own placement and arrival key are read.
            let PlySlot { side, board, reached, .. } = &mut at[0];
            let dst = &mut side[i];
            dst.king = Some(ksq);
            dst.board = *board;
            let ka = (&adds[..], &subs[..]);
            let tp = (&tp_adds[..], &tp_subs[..]);
            self.fold_into(&src.acc, &mut dst.acc, ka, tp);
            // STAMP the hop. This is the whole difference from concatenating the chain into
            // one fold: an intermediate ply that has been materialised is a base the next
            // evaluation can roll a single hop from, where a chain that only ever wrote its
            // last ply left every ply it stepped over exactly as stale as it found them.
            dst.computed_for = *reached;
        }
    }

    /// The nearest computed ancestor a king move can be taken as a DELTA from, and its king.
    ///
    /// The same walk as [`FeatureTransformer::rollforward_base`] with the king test removed,
    /// because that test is exactly what makes that one give up. It stops at the first
    /// computed ply and takes it whatever square its king was on — the plies BETWEEN do not
    /// matter, since unlike a roll-forward this path materialises only `ply` and steps over
    /// the rest.
    ///
    /// **Asking only about the immediate parent was worth a 17% hit rate**, 4,219 of 24,311.
    /// A king moves once and every later ply then differs from every ancestor before the
    /// move, so "the king moved on THIS hop" describes a small fraction of the plies that
    /// cannot roll forward, while "the nearest computed ancestor is on another square"
    /// describes nearly all of them.
    ///
    /// Three conditions remain:
    ///
    /// - the ancestor's king square must DIFFER, or `rollforward_base` would have taken it;
    /// - its K32H3 block must be the SAME, upstream's guard against a king move that changes
    ///   it, as a king taking the queen does. The two cache entries could be read under two
    ///   blocks and the sum would still be exact, but that route measured dearer than the
    ///   refresh it replaces: refusing it (for K32Q2's queen state) was −0.1367% at avx2 and
    ///   −0.4775% at sse41 on `bench 16 1 8`;
    /// - **both squares must put the threat numbering in the same MIRROR HALF.** The
    ///   ancestor's accumulator carries its threat rows indexed against ITS king square and
    ///   this path keeps them, which is sound only while the two squares number them
    ///   identically. That numbering is a function of the king's file half alone (see
    ///   [`threat_mirror`]), so a king crossing the d/e boundary is the one king move that
    ///   still has to refresh.
    fn hybrid_base(
        scratch: &EvalScratch,
        p: Color,
        ply: usize,
        ksq: Square,
        block: u8,
    ) -> Option<(usize, Square)> {
        let i = p.index();
        let mut at = ply;
        loop {
            let slot = &scratch.plies[at];
            let side = &slot.side[i];
            if side.computed_for != EMPTY_KEY && side.computed_for == slot.reached {
                let anc = side.king?;
                if anc == ksq || slot.block[i] != block || threat_mirror(anc) != threat_mirror(ksq)
                {
                    return None;
                }
                return Some((at, anc));
            }
            if at == 0 || !slot.recorded || ply - at >= HYBRID_HOP_CAP {
                return None;
            }
            at -= 1;
        }
    }

    /// Bring one king-piece cache entry to `board`, and return nothing but the side effect.
    ///
    /// The entry describes whatever board it was last brought to, so the update is a board
    /// DIFF — the same shape the refresh cache uses, over the king-piece half alone. An
    /// unseeded entry starts from the biases against an empty board, which makes the diff
    /// the whole placement and one code path serve both.
    fn ka_cache_to(
        &self,
        p: Color,
        ksq: Square,
        block: u8,
        board: &[Piece; SQUARE_NB],
        second: bool,
        scratch: &mut EvalScratch,
    ) {
        let i = p.index();
        let b = bucket(ksq, block);

        // The base placement, read out before anything is borrowed mutably. An unseeded
        // entry starts from the biases against an EMPTY board, so its diff is the whole
        // placement and one code path serves the seeded and the from-scratch case.
        let slot = &scratch.ka_cache[i][b];
        let seeded = slot.king.is_some();
        let base_board = if seeded { slot.board } else { [Piece::NONE; SQUARE_NB] };

        // `second` picks which of the two king-piece buffer pairs to fill, because the
        // caller holds two of these diffs live at once. Split the borrow by FIELD: the cache
        // is read while the buffers are written.
        let (add_buf, sub_buf) = if second {
            (&mut scratch.adds2[i], &mut scratch.subs2[i])
        } else {
            (&mut scratch.adds[i], &mut scratch.subs[i])
        };
        add_buf.clear();
        sub_buf.clear();
        k32h3_delta(&base_board, board, p, ksq, block, add_buf, sub_buf);

        let ka = if second {
            (&scratch.adds2[i][..], &scratch.subs2[i][..])
        } else {
            (&scratch.adds[i][..], &scratch.subs[i][..])
        };
        let slot = &mut scratch.ka_cache[i][b];
        if !seeded {
            slot.acc.copy_from_slice(&self.biases);
        }
        slot.king = Some(ksq);
        slot.board = *board;
        self.fold_ka_inplace(&mut slot.acc, ka);
    }

    /// Reach a king move as a DELTA rather than as a refresh.
    ///
    /// Upstream's `update_accumulator_hybrid`, and ../mcfish's `nnue_acc_apply_hybrid_delta`.
    /// A king move re-indexes every king-piece feature this perspective sees, so the parent's
    /// accumulator looks worthless — but only its KING-PIECE half is. Its threat half is
    /// still exactly right, because [`FeatureTransformer::hybrid_source`] has already checked
    /// that both king squares index the threat set identically. So the child is reachable by
    /// swapping the king-piece half out and leaving the threat half in place:
    ///
    /// ```text
    ///   a       = biases + K32H3(this position, new king)         the new king's cache
    ///   parent  = biases + K32H3(parent, old king) + threats(parent)
    ///   b       = biases + K32H3(parent, old king)                the old king's cache
    ///
    ///   a + parent - b = biases + K32H3(this position, new king) + threats(parent)
    /// ```
    ///
    /// The biases cancel to exactly one copy, which is what makes the three-way sum an
    /// accumulator rather than a difference. Applying this move's own threat records to it
    /// turns `threats(parent)` into `threats(this position)`, and that is the child.
    ///
    /// **What it costs, against the refresh it replaces:** two king-piece cache updates and a
    /// three-way sweep, all of them board diffs and fold rows — and NO feature set. The
    /// refresh has to materialise the whole threat and pawn-pair set through `active_sets`
    /// and diff it through `collect_diff`, and those two are the reason a king move was the
    /// dearest thing this evaluation did.
    #[allow(clippy::too_many_arguments)]
    fn hybrid(
        &self,
        pos: &Position,
        p: Color,
        ply: usize,
        base: usize,
        ksq: Square,
        block: u8,
        src_ksq: Square,
        scratch: &mut EvalScratch,
    ) {
        let i = p.index();
        if scratch.ka_cache[i].is_empty() {
            scratch.ka_cache[i].resize(BUCKETS, Side::empty());
        }

        // `a`: the NEW king square's cache, brought to this position.
        let live = *pos.board();
        self.ka_cache_to(p, ksq, block, &live, false, scratch);
        // `b`: the ANCESTOR's king square's cache, brought to the ancestor's position, in the
        // same block -- `hybrid_base` refuses an ancestor in another.
        let base_board = scratch.plies[base].board;
        self.ka_cache_to(p, src_ksq, block, &base_board, true, scratch);

        // Every hop's threat and pawn-pair records, indexed against the NEW king square.
        // Concatenated rather than netted for the reason `roll_forward` gives, and bounded
        // by the same `HOP_CAP` the walk above stops at.
        scratch.tp_adds[i].clear();
        scratch.tp_subs[i].clear();
        for hop in base + 1..=ply {
            let (plies, tp_adds, tp_subs) =
                (&scratch.plies, &mut scratch.tp_adds[i], &mut scratch.tp_subs[i]);
            threat_delta(&plies[hop].dts, p, ksq, tp_adds, tp_subs);
            pawn_pair_delta(&plies[hop].dpp, p, ksq, tp_adds, tp_subs);
        }

        // Split every borrow by FIELD. The two cache entries are read (they were written
        // above and are only read now, so both can be shared), the parent ply is read, the
        // destination ply is written, and the record lists are read.
        let tp = (&scratch.tp_adds[i][..], &scratch.tp_subs[i][..]);
        let (ka_cache, plies) = (&scratch.ka_cache[i], &mut scratch.plies);
        let (below, at) = plies.split_at_mut(ply);
        let parent_acc = &below[base].side[i];
        let PlySlot { side, board, reached, .. } = &mut at[0];
        let dst = &mut side[i];
        dst.king = Some(ksq);
        dst.board = *board;
        dst.computed_for = *reached;
        self.fold_hybrid(
            &ka_cache[bucket(ksq, block)].acc,
            &parent_acc.acc,
            &ka_cache[bucket(src_ksq, block)].acc,
            &mut dst.acc,
            tp,
        );
    }

    /// Rebuild this perspective's accumulator against the refresh cache.
    ///
    /// The ONLY path that materialises a feature set, and the only one that needs to: a
    /// cache entry is reached by a DIFF rather than by records, so the other side of the
    /// comparison has to exist. Taken when the bucket has changed in a way the king-move delta
    /// cannot serve, when the search has jumped, or when the nearest computed ancestor is
    /// further than [`HOP_CAP`].
    fn refresh(
        &self,
        pos: &Position,
        p: Color,
        ply: usize,
        ksq: Square,
        block: u8,
        scratch: &mut EvalScratch,
    ) {
        let i = p.index();
        if scratch.cache[i].is_empty() {
            scratch.cache[i].resize(BUCKETS, CacheSlot::empty());
        }
        let b = bucket(ksq, block);
        scratch.adds[i].clear();
        scratch.subs[i].clear();
        scratch.tp_adds[i].clear();
        scratch.tp_subs[i].clear();

        // With no entry for this king square the base is the biases and an empty active set,
        // so the "diff" is every feature -- which is exactly the from-scratch computation.
        // One code path serves both, so there is no second implementation to disagree.
        let src = &scratch.cache[i][b];
        let seeded = src.side.king.is_some();
        let base_board = if seeded { src.side.board } else { [Piece::NONE; SQUARE_NB] };

        let (plies, adds, subs) = (&scratch.plies, &mut scratch.adds[i], &mut scratch.subs[i]);
        let _ = plies;
        k32h3_delta(&base_board, pos.board(), p, ksq, block, adds, subs);
        let old: &[TpIndex] = if seeded { &scratch.cache[i][b].threats } else { &[] };
        Self::collect_diff(
            old,
            &scratch.next_threats[i],
            &mut scratch.tp_adds[i],
            &mut scratch.tp_subs[i],
            &mut scratch.mark,
        );

        // The fold runs IN the cache slot and mirrors each tile out to the ply slot, so this
        // bucket's entry becomes what was just computed without a second sweep. Seed the slot
        // first: an unseeded one starts from the biases, which is the from-scratch case.
        let cache_slot = &mut scratch.cache[i][b];
        if !seeded {
            cache_slot.side.acc.copy_from_slice(&self.biases);
        }
        cache_slot.side.king = Some(ksq);
        cache_slot.side.board = *pos.board();

        // Split the borrow by FIELD: the collected lists are read while the cache and the ply
        // slot are written, and no two of them are the same field.
        let (plies, cache, adds, subs, tp_adds, tp_subs) = (
            &mut scratch.plies,
            &mut scratch.cache[i],
            &scratch.adds[i],
            &scratch.subs[i],
            &scratch.tp_adds[i],
            &scratch.tp_subs[i],
        );
        let ka = (&adds[..], &subs[..]);
        let tp = (&tp_adds[..], &tp_subs[..]);
        let slot = &mut cache[b];
        let dst = &mut plies[ply].side[i];
        dst.king = Some(ksq);
        dst.board = *pos.board();
        self.fold_mirror(&mut slot.side.acc, &mut dst.acc, ka, tp);

        // The set lives only here, so it never touches the per-node path.
        slot.threats.clear();
        slot.threats.extend_from_slice(&scratch.next_threats[i]);
    }

    /// Fill the scratch's transformed features.
    ///
    /// The output is a pairwise product, not an activation: the 1024 accumulated values are
    /// split in half and multiplied element-wise, which is what gives the first hidden layer
    /// a quadratic term without a second matrix. Both halves are clamped to `[0, 255]`
    /// first, so the product fits `u8` after the shift.
    pub fn transform(&self, pos: &Position, ply: usize, scratch: &mut EvalScratch) {
        // The RAW key, not the table key: the accumulator depends on the pieces alone, and
        // mixing the halfmove clock in would miss the cache every time the clock ticked
        // past fourteen without a single feature having changed.
        let key = pos.raw_key();

        // The slot may already hold this position -- a quiescence stand-pat after a main
        // search evaluation at the same ply, say -- and then there is nothing to do. Asked
        // of the SLOT rather than of a "last key seen", so that it is also the answer to
        // "can the tail read this ply", which a last-key test is not.
        let ready = ply < scratch.plies.len()
            && Color::ALL.iter().all(|p| scratch.plies[ply].side[p.index()].computed_for == key);
        if !ready {
            if scratch.mark.is_empty() {
                scratch.mark = vec![0; MARK_WORDS];
            }
            let ksq = [pos.king_square(Color::White), pos.king_square(Color::Black)];
            let block = [psq_block(pos, Color::White), psq_block(pos, Color::Black)];
            // The root stamps its own arrival; every other ply's is written by `do_move`.
            // The PLACEMENT goes with it: a roll-forward diffs each hop's two boards, and
            // the root is the one ply no `do_move` reaches.
            if ply == 0 {
                scratch.plies[0].reached = key;
                scratch.plies[0].recorded = false;
                scratch.plies[0].board = *pos.board();
                scratch.plies[0].king = ksq;
                scratch.plies[0].block = block;
            }

            // Decide BOTH perspectives before doing either. `active_sets` fills the sets
            // for both at once, so asking for it inside a per-perspective refresh built
            // every set twice when both refreshed, and built the other perspective's for
            // nothing when only one did.
            let bases = [0, 1]
                .map(|i| Self::rollforward_base(scratch, Color::ALL[i], ply, ksq[i], block[i]));
            // A perspective with no roll-forward base may still be reachable as a KING-MOVE
            // delta, which costs no feature set either. Decide that before `wanted`, or the
            // set would be built for a perspective that is not going to read it.
            let hybrids = [0, 1].map(|i| match bases[i] {
                Some(_) => None,
                None => Self::hybrid_base(scratch, Color::ALL[i], ply, ksq[i], block[i]),
            });

            // Only the perspectives that will actually REFRESH need a set. A king move
            // invalidates one side and leaves the other rolling forward, and a king move is
            // what 99.3% of refreshes were before the hybrid path took most of them.
            let wanted = [
                bases[0].is_none() && hybrids[0].is_none(),
                bases[1].is_none() && hybrids[1].is_none(),
            ];
            if wanted[0] || wanted[1] {
                Self::active_sets(pos, wanted, &mut scratch.next_threats);
            }

            for p in Color::ALL {
                let i = p.index();
                match (bases[i], hybrids[i]) {
                    // Already this position, for this perspective: the other one had to be
                    // recomputed, this one did not.
                    (Some(base), _) if base == ply => {}
                    (Some(base), _) => {
                        self.roll_forward(p, ply, base, ksq[i], block[i], scratch);
                    }
                    (None, Some((base, src))) => {
                        self.hybrid(pos, p, ply, base, ksq[i], block[i], src, scratch);
                    }
                    (None, None) => self.refresh(pos, p, ply, ksq[i], block[i], scratch),
                }
                scratch.plies[ply].side[i].computed_for = key;
            }
            scratch.plies[ply].reached = key;
            scratch.key = key;
        }

        let us = pos.side_to_move();
        let perspectives = [us, !us];

        // Both operands are clamped into [0, 255], so their product cannot exceed 65,025 and
        // the whole pairwise step fits in `u16` -- twice the lanes per register that the
        // `i32` form allowed, for identical values. The `/ 512` is a shift for the same
        // reason: the product is never negative, so there is no rounding direction to get
        // wrong.
        // Split the borrow by FIELD: the accumulators are read while the output is written,
        // and the two are distinct fields of the same scratch.
        let (live, output) = (&scratch.plies[ply].side, scratch.transformed.as_mut_slice());
        for (p, side) in perspectives.iter().enumerate() {
            // State both lengths in the TYPE before walking them. `acc` is a `Vec` and
            // `transformed` an `Aligned`, so neither carries its length past the borrow, and
            // LLVM emitted this as a runtime-trip vector loop plus an eight-wide fixup loop
            // and a scalar tail -- twice per evaluation, around a body that is already twenty
            // instructions per thirty-two outputs. `L1` is a constant and both walks are
            // exactly half of it, so one length test apiece makes the trip count one too.
            let acc: &[i16; L1] = (&*live[side.index()].acc).try_into().expect("L1 wide");
            let out: &mut [u8; HALF] =
                (&mut output[HALF * p..HALF * (p + 1)]).try_into().expect("half of L1");
            let (lo, hi) = acc.split_at(HALF);
            for ((o, &a), &b) in out.iter_mut().zip(lo.iter()).zip(hi.iter()) {
                let sum0 = a.clamp(0, FT_MAX) as u16;
                let sum1 = b.clamp(0, FT_MAX) as u16;
                *o = ((sum0 * sum1) >> 9) as u8;
            }
        }
    }
}

impl Default for FeatureTransformer {
    fn default() -> FeatureTransformer {
        FeatureTransformer::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::position::START_FEN;

    #[test]
    fn an_unloaded_transformer_has_the_right_shape() {
        let ft = FeatureTransformer::new();
        assert_eq!(ft.biases.len(), L1);
        assert_eq!(ft.weights.len(), L1 * K32H3_DIMENSIONS);
        assert_eq!(ft.threat_and_pp_weights.len(), L1 * THREAT_AND_PP_DIMENSIONS);
        // Around 112 MiB: worth knowing, and worth failing on if a dimension moves.
        assert!(ft.weight_bytes() > 100 << 20);
        assert!(ft.weight_bytes() < 130 << 20);
    }

    /// With every weight zero the accumulator is the biases, and the pairwise product of
    /// two zeros is zero. This is the shape test that does not need a 100 MiB file.
    /// The diff must reach the same accumulator a from-scratch pass would. Feeding a
    /// sequence of unrelated positions through ONE scratch and comparing each against a
    /// fresh scratch is what proves it — a diff that drifts would show up on the second
    /// position, not the first.
    /// Rolling a line forward from records reaches the same accumulator as refreshing.
    ///
    /// Walks a real line, driving the scratch exactly as the search's `do_move` does, and
    /// compares each ply against a scratch that has seen nothing. A delta that drifts shows
    /// up at the ply it drifts on, with the move that caused it.
    /// Every fold applies a list whole, whether or not it looks all of it up at once.
    #[test]
    fn a_fold_applies_the_rows_past_the_ones_it_looks_up() {
        let mut ft = FeatureTransformer::new();
        for (i, w) in ft.threat_and_pp_weights.iter_mut().enumerate() {
            *w = ((i * 104_729) % 41) as i8 - 20;
        }
        let row =
            |f: &TpIndex, j: usize| i16::from(ft.threat_and_pp_weights[f.get() as usize * L1 + j]);
        let list = |from: u32, n: usize| (from..).take(n).map(TpIndex::threat).collect::<Vec<_>>();
        let base: Vec<i16> = (0..L1 as i16).collect();
        let zero = vec![0i16; L1];

        for (added, removed) in [(0, 0), (3, 2), (LOOKED_UP, LOOKED_UP + 1), (3 * LOOKED_UP, 1)] {
            let (adds, subs) = (list(100, added), list(9_000, removed));
            let want: Vec<i16> = (0..L1)
                .map(|j| {
                    base[j] + adds.iter().map(|f| row(f, j)).sum::<i16>()
                        - subs.iter().map(|f| row(f, j)).sum::<i16>()
                })
                .collect();
            let (ka, tp) = ((&[][..], &[][..]), (&adds[..], &subs[..]));

            let mut into = zero.clone();
            ft.fold_into(&base, &mut into, ka, tp);
            let (mut slot, mut mirror) = (base.clone(), zero.clone());
            ft.fold_mirror(&mut slot, &mut mirror, ka, tp);
            let mut hybrid = zero.clone();
            ft.fold_hybrid(&base, &zero, &zero, &mut hybrid, tp);
            for got in [into, slot, mirror, hybrid] {
                assert_eq!(got, want, "{added} added, {removed} removed");
            }
        }
    }

    #[test]
    fn rolling_a_line_forward_reaches_what_a_refresh_reaches() {
        use crate::board::movegen::generate_legal;

        let mut ft = FeatureTransformer::new();
        for (i, w) in ft.weights.iter_mut().enumerate() {
            *w = ((i * 7919) % 61) as i8 - 30;
        }
        for (i, w) in ft.threat_and_pp_weights.iter_mut().enumerate() {
            *w = ((i * 104_729) % 41) as i8 - 20;
        }

        // A deterministic walk: take the n-th legal move at each ply, for several n, so the
        // line covers captures, promotions and king moves rather than one narrow path.
        for pick in 0..7usize {
            let mut pos = Position::from_fen(
                "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
                false,
            )
            .expect("valid fen");
            let mut walk = EvalScratch::default();
            ft.transform(&pos, 0, &mut walk);

            for ply in 1..12usize {
                let list = generate_legal(&pos);
                if list.is_empty() {
                    break;
                }
                let m = list.get(pick % list.len()).copied().expect("in range");
                let gives_check = pos.gives_check(m);
                let dts = walk.record_threats(Ply::new(ply as i32));
                let dpp = pos.do_move_recording(m, gives_check, Some(dts));
                walk.record(Ply::new(ply as i32), &pos, pos.raw_key(), dpp);

                ft.transform(&pos, ply, &mut walk);
                let rolled_out = walk.transformed().to_vec();

                let mut fresh = EvalScratch::default();
                ft.transform(&pos, 0, &mut fresh);
                assert_eq!(
                    rolled_out,
                    fresh.transformed().to_vec(),
                    "pick {pick}, ply {ply}, after {m:?}: accumulator differs"
                );
            }
        }
    }

    /// Every route reaches the refresh's accumulator across a change of K32H3 block.
    ///
    /// The block re-indexes every king-piece feature, and few bench positions take it on the
    /// delta paths: a queen leaves the board, a first one arrives, or the last rook goes, on a
    /// ply that would otherwise roll forward or take the king-move delta. Each line is chosen
    /// to cross the change on one of them — a king taking the last queen in its own mirror
    /// half, a pawn taking it, a promotion making one, a king taking the last rook, a rook
    /// trade reaching block 0 with no king move — and then to keep walking in the new bucket,
    /// and every ply is compared, accumulator for accumulator, with a scratch that has seen
    /// nothing.
    #[test]
    fn every_route_survives_a_change_of_block() {
        use crate::board::movegen::parse_uci_move;

        let mut ft = FeatureTransformer::new();
        for (i, w) in ft.weights.iter_mut().enumerate() {
            *w = ((i * 7919) % 61) as i8 - 30;
        }
        for (i, w) in ft.threat_and_pp_weights.iter_mut().enumerate() {
            *w = ((i * 104_729) % 41) as i8 - 20;
        }

        let lines: [(&str, &[&str]); 5] = [
            // Kxe2 takes the only queen without leaving the e-h half, then the king crosses
            // to d3 and back.
            (
                "4k3/pppppppp/8/8/8/8/PPPPqPPP/RNBQKBNR w KQ - 0 1",
                &["e1e2", "e7e6", "e2d3", "d7d6", "d3e2", "e8e7"],
            ),
            // exd5 takes the only queen, the black king crosses, b8=Q makes the first one,
            // and the black king crosses back.
            ("4k3/1P6/8/3q4/4P3/8/8/4K3 w - - 0 1", &["e4d5", "e8d7", "b7b8q", "d7e7", "b8b7"]),
            // Qxe2+ takes White's queen, Kxe2 takes Black's.
            ("4k3/8/8/4q3/8/8/4Q3/4K3 b - - 0 1", &["e5e2", "e1e2", "e8d7", "e2e3", "d7e6"]),
            // Kxf2 takes the last rook without leaving the e-h half (block 1 -> 0), then
            // the kings walk on in block 0.
            ("4k3/pp6/8/8/8/8/5r1P/6K1 w - - 0 1", &["g1f2", "e8e7", "f2g3", "e7e6", "g3g4"]),
            // A rook trade on the a-file, the knight recapturing: block 1 -> 0 with no king
            // move at all.
            ("r3k3/8/1n6/8/8/8/8/R3K3 w - - 0 1", &["a1a8", "b6a8", "e1d2", "e8d7", "d2c3"]),
        ];

        for (fen, moves) in lines {
            let mut pos = Position::from_fen(fen, false).expect("valid fen");
            let mut walk = EvalScratch::default();
            ft.transform(&pos, 0, &mut walk);
            for (n, uci) in moves.iter().enumerate() {
                let ply = n + 1;
                let m = parse_uci_move(&pos, uci).unwrap_or_else(|| panic!("{fen}: {uci}"));
                let gives_check = pos.gives_check(m);
                let dts = walk.record_threats(Ply::new(ply as i32));
                let dpp = pos.do_move_recording(m, gives_check, Some(dts));
                walk.record(Ply::new(ply as i32), &pos, pos.raw_key(), dpp);
                ft.transform(&pos, ply, &mut walk);

                let mut fresh = EvalScratch::default();
                ft.transform(&pos, 0, &mut fresh);
                for p in Color::ALL {
                    assert_eq!(
                        walk.plies[ply].side[p.index()].acc,
                        fresh.plies[0].side[p.index()].acc,
                        "{fen}: after {uci}, perspective {p:?}: accumulator differs"
                    );
                }
            }
        }
    }

    #[test]
    fn diffing_reaches_the_same_state_as_starting_over() {
        let mut ft = FeatureTransformer::new();
        // Give the weights some structure, or every difference is zero and proves nothing.
        for (i, w) in ft.weights.iter_mut().enumerate() {
            *w = ((i * 7919) % 61) as i8 - 30;
        }
        for (i, w) in ft.threat_and_pp_weights.iter_mut().enumerate() {
            *w = ((i * 104_729) % 41) as i8 - 20;
        }

        let fens = [
            START_FEN,
            "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
            "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 11",
            // Back to the first: the diff has to undo everything it applied.
            START_FEN,
            "4k3/8/8/8/8/8/8/4K3 w - - 0 1",
            "rnbq1k1r/pp1Pbppp/2p5/8/2B5/8/PPP1NnPP/RNBQK2R w KQ - 1 8",
        ];

        let mut shared = EvalScratch::default();
        for fen in fens {
            let pos = Position::from_fen(fen, false).expect("valid");

            ft.transform(&pos, 0, &mut shared);
            let a = shared.transformed().to_vec();

            // A fresh scratch has nothing to diff against, so it computes from scratch.
            let mut fresh = EvalScratch::default();
            ft.transform(&pos, 0, &mut fresh);
            let b = fresh.transformed().to_vec();

            assert_eq!(a, b, "{fen}: diffed features differ from a fresh computation");
        }
    }

    /// `reset` must return the scratch to the state a fresh one is in.
    #[test]
    fn resetting_the_scratch_forces_a_fresh_computation() {
        let ft = FeatureTransformer::new();
        let pos = Position::from_fen(START_FEN, false).expect("valid");
        let mut scratch = EvalScratch::default();
        ft.transform(&pos, 0, &mut scratch);
        let first = scratch.transformed().to_vec();
        scratch.reset();
        ft.transform(&pos, 0, &mut scratch);
        assert_eq!(first, scratch.transformed());
    }

    #[test]
    fn a_zero_network_transforms_to_zero() {
        let ft = FeatureTransformer::new();
        let pos = Position::from_fen(START_FEN, false).expect("valid");
        let mut scratch = EvalScratch::default();
        ft.transform(&pos, 0, &mut scratch);
        assert!(scratch.transformed().iter().all(|&x| x == 0));
    }

    /// A positive bias in both halves must survive to the output as their scaled product,
    /// which is what pins the clamp and the shift.
    #[test]
    fn the_pairwise_product_uses_both_halves_and_saturates_at_the_clamp() {
        let mut ft = FeatureTransformer::new();
        let half = L1 / 2;
        ft.biases[0] = 300; // above the 255 clamp
        ft.biases[half] = 100;
        ft.biases[1] = -5; // below the 0 clamp
        ft.biases[half + 1] = 100;

        let pos = Position::from_fen(START_FEN, false).expect("valid");
        let mut scratch = EvalScratch::default();
        ft.transform(&pos, 0, &mut scratch);

        // 300 clamps to 255: 255 * 100 / 512 = 49.
        assert_eq!(scratch.transformed()[0], 49);
        // -5 clamps to 0, so the product is zero however large the other half is.
        assert_eq!(scratch.transformed()[1], 0);
    }

    /// The scratch buffers must be reusable: a second call has to produce the same answer
    /// as the first, or the search would drift as it reuses them.
    #[test]
    fn transforming_twice_through_one_scratch_gives_the_same_answer() {
        let mut ft = FeatureTransformer::new();
        ft.biases[0] = 200;
        ft.biases[L1 / 2] = 200;
        let pos = Position::from_fen(START_FEN, false).expect("valid");
        let mut scratch = EvalScratch::default();
        ft.transform(&pos, 0, &mut scratch);
        let a = scratch.transformed().to_vec();
        ft.transform(&pos, 0, &mut scratch);
        let b = scratch.transformed().to_vec();
        assert_eq!(a, b);
    }
}
