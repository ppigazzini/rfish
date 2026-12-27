//! The shared transposition table.
//!
//! # Why this is atomics and not a byte array
//!
//! Upstream's table is a raw allocation that every search thread writes without
//! synchronisation: a 10-byte entry can be read while another thread is halfway through
//! writing it, and the design absorbs that by checking the stored key fragment before
//! trusting anything else. That is a data race in the language's terms, and reproducing it
//! literally would need `unsafe`.
//!
//! rfish keeps the RACE and drops the undefined behaviour. Every field lives in an
//! [`AtomicU64`] read and written `Relaxed`, so two threads may still interleave and a
//! reader may still see a half-updated cluster — exactly upstream's behaviour, and exactly
//! what the key check exists to catch — but the program has defined semantics and
//! `ThreadSanitizer` stays quiet.
//!
//! # The layout is upstream's, to the byte
//!
//! A cluster is 32 bytes holding three entries, because the number of clusters a `Hash`
//! setting buys is `mb * 1024 * 1024 / 32`, and that number decides which positions
//! collide. A larger cluster would change the collision pattern and therefore the node
//! count. Upstream's cluster is a word of three 21-bit key tags followed by three 8-byte
//! entries, and each of those is one `u64` here, so no field straddles a word:
//!
//! ```text
//! keys        bits 21i..21i+21 = entry i's key tag, bit 63 unused
//! entry[i]    depth8 | gen_bound8 | move16 | value16 | eval16
//! ```
//!
//! Golden: `Stockfish/src/tt.h`, `Stockfish/src/tt.cpp`.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::board::types::{
    Bound, Move, Ply, TtKey, VALUE_MATE, VALUE_MATED_IN_MAX_PLY, VALUE_NONE, VALUE_TB,
    VALUE_TB_LOSS_IN_MAX_PLY, VALUE_TB_WIN_IN_MAX_PLY, Value, is_loss_or_inf, is_mate, is_valid,
    is_win,
};

/// Entries per cluster.
pub const CLUSTER_SIZE: usize = 3;
/// Bytes per cluster, upstream's. The cluster COUNT derives from this, and the count is
/// what decides which positions share a slot.
pub const CLUSTER_BYTES: usize = 32;

/// Upstream's `DEPTH_NONE`: the depth stored is biased by this, so the all-zero encoding
/// reads back as a depth below any real one and `depth8 != 0` is the occupancy test.
const DEPTH_NONE: i32 = -3;

/// Bits of `gen_bound8` holding the generation. The bound occupies the next two and the
/// PV flag the top one, so a generation comparison must mask.
const GENERATION_BITS: u8 = 5;
/// The mask isolating the generation from the bound and PV bits.
const GENERATION_MASK: u8 = (1 << GENERATION_BITS) - 1;
/// Where the bound sits in `gen_bound8`.
const BOUND_SHIFT: u8 = GENERATION_BITS;
/// Where the PV flag sits in `gen_bound8`.
const PV_SHIFT: u8 = BOUND_SHIFT + 2;

/// Bits of the key each entry is verified by.
const KEY_BITS: u32 = 21;
/// The mask isolating one key tag.
const KEY_MASK: u64 = (1 << KEY_BITS) - 1;
/// The lowest bit of each of the three tags in [`Cluster::keys`].
const KEY_LSB: u64 = 1 | (1 << KEY_BITS) | (1 << (2 * KEY_BITS));
/// The highest bit of each of the three tags.
const KEY_MSB: u64 = KEY_LSB << (KEY_BITS - 1);

/// One cluster: three key tags in one word, and three entries.
#[derive(Debug, Default)]
#[repr(align(32))]
struct Cluster {
    /// The low [`KEY_BITS`] bits of entry `i`'s key at bit `KEY_BITS * i`.
    keys: AtomicU64,
    /// `depth8 | gen_bound8 | move16 | value16 | eval16` for entry `i`.
    entry: [AtomicU64; CLUSTER_SIZE],
}

/// A decoded entry, as the search reads it.
#[derive(Clone, Copy, Debug)]
pub struct TTData {
    /// The best move found, or [`Move::NONE`].
    pub mv: Move,
    /// The stored score, still in the table's mate-distance convention.
    pub value: Value,
    /// The static evaluation of the position, or [`VALUE_NONE`].
    pub eval: Value,
    /// The depth the score was searched to.
    pub depth: i32,
    /// What the score bounds.
    pub bound: Bound,
    /// True when the position was a PV node when it was stored.
    pub is_pv: bool,
}

/// The result of a probe: whether it hit, what it found, and where to write back.
#[derive(Clone, Copy, Debug)]
pub struct TTProbe {
    /// True when a stored entry matched the position key.
    pub hit: bool,
    /// The decoded entry. Meaningless unless `hit`.
    pub data: TTData,
    cluster: usize,
    slot: usize,
    key: u64,
}

/// The transposition table.
///
/// Shared across every search thread by `&` reference: all mutation goes through atomics,
/// so no lock and no `&mut` is needed and the borrow checker can prove the sharing safe.
#[derive(Debug)]
pub struct TranspositionTable {
    clusters: Vec<Cluster>,
    /// The current search generation, in the top five bits.
    generation: AtomicU64,
}

impl Default for TranspositionTable {
    fn default() -> TranspositionTable {
        TranspositionTable::new(16)
    }
}

impl TranspositionTable {
    /// A table of `mb` mebibytes.
    #[must_use]
    pub fn new(mb: usize) -> TranspositionTable {
        let mut tt = TranspositionTable { clusters: Vec::new(), generation: AtomicU64::new(0) };
        assert!(tt.resize(mb), "the default table must fit");
        tt
    }

    /// Reallocate to `mb` mebibytes and clear.
    ///
    /// The cluster count is `mb * 1024 * 1024 / 32` — upstream's arithmetic, using
    /// upstream's cluster size rather than this type's own, because the count is what
    /// decides the collision pattern and therefore the node count.
    /// Returns false when the table could not be allocated, having changed nothing.
    ///
    /// **Fallible on purpose.** `Hash` is an option value that becomes an allocation, and a
    /// legal value can still be more memory than the machine has. Growing the `Vec` directly
    /// makes the allocator's failure an ABORT -- SIGABRT and a core dump -- where upstream
    /// prints one line and exits 1. `try_reserve` is what turns that back into a result the
    /// caller can report, and it needs no `unsafe` to do it.
    #[must_use]
    pub fn resize(&mut self, mb: usize) -> bool {
        let count = (mb.max(1) * 1024 * 1024) / CLUSTER_BYTES;
        self.clusters = Vec::new();
        if self.clusters.try_reserve_exact(count).is_err() {
            return false;
        }
        // Cannot allocate again: the capacity above is already reserved.
        self.clusters.resize_with(count, Cluster::default);
        self.generation.store(0, Ordering::Relaxed);
        true
    }

    /// Forget everything. Called on `ucinewgame`.
    pub fn clear(&self) {
        for c in &self.clusters {
            c.keys.store(0, Ordering::Relaxed);
            for e in &c.entry {
                e.store(0, Ordering::Relaxed);
            }
        }
        self.generation.store(0, Ordering::Relaxed);
    }

    /// The size of the table in megabytes, as `Hash` spells it.
    #[must_use]
    pub fn size_mb(&self) -> usize {
        self.clusters.len() * CLUSTER_BYTES / (1024 * 1024)
    }

    /// How many clusters the table holds.
    #[must_use]
    pub fn cluster_count(&self) -> usize {
        self.clusters.len()
    }

    /// Advance the generation counter — one `go`, one generation.
    pub fn new_search(&self) {
        // Masked so it never overflows into the bound and PV bits it shares a byte with.
        let next =
            (self.generation.load(Ordering::Relaxed) as u8).wrapping_add(1) & GENERATION_MASK;
        self.generation.store(u64::from(next), Ordering::Relaxed);
    }

    /// The current generation byte, already masked.
    #[must_use]
    fn generation8(&self) -> u8 {
        self.generation.load(Ordering::Relaxed) as u8
    }

    /// The cluster `key` maps to.
    ///
    /// Upstream's multiply-shift: the high 64 bits of `key * clusterCount` in 128-bit
    /// arithmetic, which spreads the key over the whole table without a modulo.
    #[inline(always)]
    fn cluster_of(&self, key: TtKey) -> usize {
        ((u128::from(key.get()) * self.clusters.len() as u128) >> 64) as usize
    }

    /// Look `key` up.
    ///
    /// Returns a probe result that is also the write handle: [`TranspositionTable::store`]
    /// takes it and writes to the slot the replacement policy already chose, so the policy
    /// runs once per position rather than once per probe and once per store.
    #[must_use]
    // Always: zfish inlines its probe and save into the node body.
    #[inline(always)]
    pub fn probe(&self, key: TtKey) -> TTProbe {
        let cluster = self.cluster_of(key);
        let key = key.get() & KEY_MASK;
        let c = &self.clusters[cluster];

        let matches = tag_matches(c.keys.load(Ordering::Relaxed), key);
        if matches != 0 {
            // The match bit is a tag's MOST significant -- bit 20, 41 or 62 -- and those
            // three shifted right by four are 1, 2 and 3: a shift and a decrement where a
            // division by 21 was a multiply and a shift.
            const { assert!(KEY_BITS == 21, "the slot index below assumes 21-bit tags") };
            let slot = ((matches.trailing_zeros() >> 4) - 1) as usize;
            let e = c.entry[slot].load(Ordering::Relaxed);
            let (depth8, gen_bound) = (e as u8, (e >> 8) as u8);
            // A key match is not yet a hit: the entry must also be OCCUPIED. An entry
            // whose depth was penalised down to zero keeps its key but has been
            // retired, and reading it as a hit would resurrect a score the search
            // deliberately discarded. The slot is still the one to write to, and the data is
            // the empty data: a caller reads the fields without asking `hit` first.
            //
            // The generation is NOT refreshed here. Upstream's probe only reads, and
            // refreshing on read would keep a stale entry alive across generations and
            // change which entries the replacement sweep evicts.
            if depth8 != 0 {
                let data = decode(e, depth8, gen_bound);
                return TTProbe { hit: true, data, cluster, slot, key };
            }
            return TTProbe { hit: false, data: empty_data(), cluster, slot, key };
        }

        // Miss: pick the replacement victim now, by upstream's rule -- prefer the entry
        // whose depth, discounted eight-fold by how many generations old it is, is lowest.
        let cur_gen = self.generation8();
        let mut victim = 0usize;
        let e0 = c.entry[0].load(Ordering::Relaxed);
        let mut worst = i32::from(e0 as u8) - 8 * i32::from(relative_age((e0 >> 8) as u8, cur_gen));
        for slot in 1..CLUSTER_SIZE {
            let e = c.entry[slot].load(Ordering::Relaxed);
            let score = i32::from(e as u8) - 8 * i32::from(relative_age((e >> 8) as u8, cur_gen));
            // Strictly greater, so a tie keeps the earlier slot -- upstream compares the
            // incumbent against the candidate in that direction.
            if worst > score {
                worst = score;
                victim = slot;
            }
        }

        TTProbe { hit: false, data: empty_data(), cluster, slot: victim, key }
    }

    /// Write an entry back into the slot `probe` selected.
    ///
    /// The four conditions under which the existing entry is overwritten are upstream's: an
    /// exact bound always wins, a different position always wins, a deep enough search
    /// wins, and any entry from an older generation wins. When none holds, the entry
    /// survives — but a decisive score at a useful depth is aged down a ply, which is what
    /// keeps a stale forced mate from blocking the slot forever.
    // Always: zfish inlines its probe and save into the node body.
    #[inline(always)]
    pub fn store(
        &self,
        probe: TTProbe,
        mv: Move,
        value: Value,
        eval: Value,
        depth: i32,
        bound: Bound,
        is_pv: bool,
    ) {
        let c = &self.clusters[probe.cluster];
        let shift = KEY_BITS * probe.slot as u32;
        let keys = c.keys.load(Ordering::Relaxed);
        // The bits in which the stored tag differs from the new one: zero for the same
        // position, and XORed back in, exactly what turns the old tag into the new.
        let key_diff = ((keys >> shift) ^ probe.key) & KEY_MASK;
        let same_key = key_diff == 0;
        let e = c.entry[probe.slot].load(Ordering::Relaxed);
        let (old_depth8, old_gen) = (e as u8, (e >> 8) as u8);
        let cur_gen = self.generation8();

        // Keep the previous move when this search found none for the SAME position: a move
        // from a shallower search still orders better than nothing. For a different
        // position the stored move is meaningless and is cleared. This happens BEFORE the
        // replacement test and independently of it -- an entry that survives the test
        // still takes the new move.
        let packed_move =
            if !mv.is_none() || !same_key { u64::from(mv.raw()) } else { (e >> 16) & 0xFFFF };
        let e = (e & !(0xFFFFu64 << 16)) | (packed_move << 16);

        if bound == Bound::Exact
            || !same_key
            || depth - DEPTH_NONE + 2 * i32::from(is_pv) > i32::from(old_depth8) - 4
            || relative_age(old_gen, cur_gen) != 0
        {
            let depth8 = (depth - DEPTH_NONE).clamp(0, 255) as u8;
            let gen_bound =
                cur_gen | ((bound as u8) << BOUND_SHIFT) | (u8::from(is_pv) << PV_SHIFT);
            let packed = u64::from(depth8)
                | (u64::from(gen_bound) << 8)
                | (packed_move << 16)
                | (u64::from(value.get() as i16 as u16) << 32)
                | (u64::from(eval.get() as i16 as u16) << 48);
            c.keys.store(keys ^ (key_diff << shift), Ordering::Relaxed);
            c.entry[probe.slot].store(packed, Ordering::Relaxed);
            return;
        }

        // Secondary aging. A stored mate or tablebase score that is not exact loses a ply
        // of depth each time it blocks a write, so it eventually stops winning the
        // replacement test. Without it, elementary mates can be missed: the entry that
        // proves the mate at the wrong distance never yields its slot.
        let mut e = e;
        if i32::from(old_depth8) + DEPTH_NONE >= 5
            && Bound::from_raw((old_gen >> BOUND_SHIFT) & 3) != Bound::Exact
        {
            let v16 = Value::new(i32::from((e >> 32) as u16 as i16));
            if v16.abs() < crate::board::types::VALUE_INFINITE
                && !crate::board::types::is_undecided(v16)
            {
                // Saturating at zero: a racy read could otherwise underflow into the
                // "occupied" encoding of a far deeper entry.
                let aged = (i32::from(old_depth8) - 1).max(0) as u8;
                e = (e & !0xFF) | u64::from(aged);
            }
        }
        c.entry[probe.slot].store(e, Ordering::Relaxed);
    }

    /// Reduce the stored depth of the slot `probe` selected.
    ///
    /// Used when a lookup failed only because the stored bound sits on the wrong side of
    /// the current window: the entry is not wrong, but it is not answering questions
    /// either, and letting it keep a deep slot crowds out entries that would.
    pub fn penalize(&self, probe: TTProbe, penalty: i32) {
        let e = &self.clusters[probe.cluster].entry[probe.slot];
        let v = e.load(Ordering::Relaxed);
        let reduced = (i32::from(v as u8) - penalty).max(0) as u8;
        e.store((v & !0xFF) | u64::from(reduced), Ordering::Relaxed);
    }

    /// Per-mille of the table holding entries no older than `max_age` generations, as
    /// UCI's `hashfull`.
    ///
    /// Sampled over the first thousand clusters, exactly as upstream does: a full sweep of
    /// a gigabyte table would cost more than the information is worth. The divisor is the
    /// cluster size, not the entry count, because a thousand clusters hold three thousand
    /// entries and the protocol wants per mille.
    #[must_use]
    pub fn hashfull(&self, max_age: u8) -> u32 {
        let n = 1000.min(self.clusters.len());
        if n == 0 {
            return 0;
        }
        let cur_gen = self.generation8();
        let mut used = 0u32;
        for c in &self.clusters[..n] {
            for e in &c.entry {
                let e = e.load(Ordering::Relaxed);
                let (depth8, gen_bound) = (e as u8, (e >> 8) as u8);
                if depth8 != 0 && relative_age(gen_bound, cur_gen) <= max_age {
                    used += 1;
                }
            }
        }
        used / CLUSTER_SIZE as u32
    }
}

/// All three tags of `keys` compared with `key` at once: the lowest set bit of the result
/// is the top bit of the first slot whose tag equals `key`, and zero means none does.
///
/// A tag equal to `key` is a zero block in the XOR, and subtracting one from every block
/// borrows out of exactly the zero ones. A block ABOVE the first zero one may take that
/// borrow and read as a false match, but never one below it, so the lowest set bit is the
/// first slot a scan would stop at -- this is that scan, not a different rule.
#[inline(always)]
fn tag_matches(keys: u64, key: u64) -> u64 {
    let xors = keys ^ (KEY_LSB * key);
    xors.wrapping_sub(KEY_LSB) & !xors & KEY_MSB
}

/// How many generations old an entry is, counted like a clock: `0 - 1 == 31`.
///
/// The subtraction is done on the WHOLE stored byte, bound and PV bits included, and only
/// then masked. Masking first would give a different answer whenever those upper bits are
/// set, and they usually are.
#[inline(always)]
fn relative_age(gen_bound: u8, current: u8) -> u8 {
    current.wrapping_sub(gen_bound) & GENERATION_MASK
}

fn decode(e: u64, depth8: u8, gen_bound: u8) -> TTData {
    TTData {
        mv: Move::from_raw((e >> 16) as u16),
        value: Value::new(i32::from((e >> 32) as u16 as i16)),
        eval: Value::new(i32::from((e >> 48) as u16 as i16)),
        depth: DEPTH_NONE + i32::from(depth8),
        bound: Bound::from_raw((gen_bound >> BOUND_SHIFT) & 3),
        is_pv: gen_bound & (1 << PV_SHIFT) != 0,
    }
}

fn empty_data() -> TTData {
    TTData {
        mv: Move::NONE,
        value: VALUE_NONE,
        eval: VALUE_NONE,
        depth: DEPTH_NONE,
        bound: Bound::None,
        is_pv: false,
    }
}

/// Convert a score for storage: a mate or tablebase score is stored as distance from the
/// CURRENT node, not from the root, so the same entry is correct wherever it is found
/// again.
#[inline]
#[must_use]
pub fn value_to_tt(v: Value, ply: Ply) -> Value {
    if is_win(v) {
        v + ply.get()
    } else if is_loss_or_inf(v) {
        v - ply.get()
    } else {
        v
    }
}

/// The inverse of [`value_to_tt`], with upstream's fifty-move guard.
///
/// A proven score found under a nearly expired halfmove clock is demoted to the highest
/// non-tablebase score rather than trusted: the rule may draw the game before the win
/// arrives, and the stored entry has no way to know how much clock its finder had. The
/// guard applies to mate scores and tablebase scores separately, because their distances
/// are measured from different origins.
#[inline]
#[must_use]
pub fn value_from_tt(v: Value, ply: Ply, rule50: i32) -> Value {
    // Test the common case first: VALUE_NONE is outside this range too.
    if v > VALUE_TB_LOSS_IN_MAX_PLY && v < VALUE_TB_WIN_IN_MAX_PLY {
        return v;
    }
    if !is_valid(v) {
        return VALUE_NONE;
    }
    if is_win(v) {
        if is_mate(v) && VALUE_MATE - v > 100 - rule50 {
            return VALUE_TB_WIN_IN_MAX_PLY - 1;
        }
        if VALUE_TB - v > 100 - rule50 {
            return VALUE_TB_WIN_IN_MAX_PLY - 1;
        }
        return v - ply.get();
    }
    // Neither infinite value is ever stored, so the plain bounds serve below.
    if is_loss_or_inf(v) {
        if v <= VALUE_MATED_IN_MAX_PLY && VALUE_MATE.get() + v.get() > 100 - rule50 {
            return VALUE_TB_LOSS_IN_MAX_PLY + 1;
        }
        if VALUE_TB.get() + v.get() > 100 - rule50 {
            return VALUE_TB_LOSS_IN_MAX_PLY + 1;
        }
        return v + ply.get();
    }
    v
}

#[cfg(test)]
mod tests {
    /// A table key from a bare word, for the tests only. Goes through the real conversion
    /// so the tests exercise the one route from a position key to a table key.
    fn tt_key(k: u64) -> TtKey {
        crate::board::types::PosKey::new(k).for_tt(0)
    }

    use super::*;
    use crate::board::types::VALUE_ZERO;
    use crate::board::types::{Square, VALUE_MATE};

    #[test]
    fn cluster_count_follows_upstreams_arithmetic() {
        // The count decides which positions collide, so it is pinned to upstream's
        // 32-byte cluster rather than to this type's own size.
        let tt = TranspositionTable::new(16);
        assert_eq!(tt.cluster_count(), 16 * 1024 * 1024 / 32);
        assert_eq!(size_of::<Cluster>(), CLUSTER_BYTES);
    }

    #[test]
    fn store_then_probe_round_trips_every_field() {
        let tt = TranspositionTable::new(1);
        let key = 0x0123_4567_89AB_CDEF;
        let mv = Move::new(Square::A1, Square::H8);
        let p = tt.probe(tt_key(key));
        assert!(!p.hit);
        tt.store(p, mv, Value::new(123), Value::new(-45), 7, Bound::Exact, true);

        let q = tt.probe(tt_key(key));
        assert!(q.hit);
        assert_eq!(q.data.mv, mv);
        assert_eq!(q.data.value, 123);
        assert_eq!(q.data.eval, -45);
        assert_eq!(q.data.depth, 7);
        assert_eq!(q.data.bound, Bound::Exact);
        assert!(q.data.is_pv);
    }

    #[test]
    fn three_entries_share_a_cluster_without_disturbing_each_other() {
        let tt = TranspositionTable::new(1);
        // Keys differing only in the low 21 bits land in the same cluster but different
        // slots, which is exactly what the packed key word has to keep separate.
        let base = 0xDEAD_BEEF_0000_0000u64;
        for i in 0..3u64 {
            let p = tt.probe(tt_key(base | i));
            tt.store(
                p,
                Move::from_raw(100 + i as u16),
                Value::new(i as i32),
                VALUE_ZERO,
                i as i32,
                Bound::Lower,
                false,
            );
        }
        for i in 0..3u64 {
            let q = tt.probe(tt_key(base | i));
            assert!(q.hit, "entry {i} was evicted by its neighbours");
            assert_eq!(q.data.mv.raw(), 100 + i as u16);
            assert_eq!(q.data.depth, i as i32);
        }
    }

    #[test]
    fn the_tag_match_is_the_first_slot_a_scan_would_find() {
        // Tags drawn from four values so equal tags -- and so false matches above a true
        // one -- are common, including the all-zero tag an empty slot carries.
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let pool = [0, 1, KEY_MASK, 0x1234 & KEY_MASK];
        for _ in 0..20_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let tags = [0, 1, 2].map(|i| pool[((x >> (2 * i)) & 3) as usize]);
            let keys = tags[0] | (tags[1] << KEY_BITS) | (tags[2] << (2 * KEY_BITS));
            let key = pool[((x >> 6) & 3) as usize];
            let scan = tags.iter().position(|&t| t == key);
            let m = tag_matches(keys, key);
            let swar = (m != 0).then(|| (m.trailing_zeros() / KEY_BITS) as usize);
            assert_eq!(swar, scan, "tags {tags:x?}, key {key:x}");
        }
    }

    #[test]
    fn keys_differing_only_in_bits_16_to_20_are_told_apart() {
        // The 16-bit tag read these two as the same position; the 21-bit one must not.
        let tt = TranspositionTable::new(1);
        let a = 0xDEAD_BEEF_0000_1234u64;
        let b = a | (1 << 18);
        tt.store(
            tt.probe(tt_key(a)),
            Move::NONE,
            Value::new(7),
            VALUE_ZERO,
            5,
            Bound::Exact,
            false,
        );
        assert!(tt.probe(tt_key(a)).hit);
        assert!(!tt.probe(tt_key(b)).hit);
    }

    #[test]
    fn a_blocked_write_ages_a_decisive_score_and_no_other() {
        use crate::board::types::{VALUE_INFINITE, VALUE_TB_WIN_IN_MAX_PLY};

        let below = VALUE_TB_WIN_IN_MAX_PLY - 1;
        for (value, aged) in [
            (VALUE_TB_WIN_IN_MAX_PLY, 1),
            (VALUE_MATE, 1),
            (below, 0),
            (VALUE_ZERO, 0),
            (VALUE_INFINITE, 0),
        ] {
            for value in [value, -value] {
                let tt = TranspositionTable::new(1);
                let store = |value, depth| {
                    let p = tt.probe(tt_key(42));
                    tt.store(p, Move::NONE, value, VALUE_ZERO, depth, Bound::Lower, false);
                };
                store(value, 20);
                store(VALUE_ZERO, 1);
                let data = tt.probe(tt_key(42)).data;
                assert_eq!((data.value, data.depth), (value, 20 - aged), "{value:?}");
            }
        }
    }

    #[test]
    fn a_missing_move_does_not_erase_the_stored_one() {
        let tt = TranspositionTable::new(1);
        let key = 42;
        let mv = Move::new(Square::A1, Square::H1);
        tt.store(tt.probe(tt_key(key)), mv, Value::new(10), VALUE_ZERO, 5, Bound::Lower, false);
        // A deeper search with no best move must keep the old one for ordering.
        tt.store(
            tt.probe(tt_key(key)),
            Move::NONE,
            Value::new(20),
            VALUE_ZERO,
            9,
            Bound::Upper,
            false,
        );
        let q = tt.probe(tt_key(key));
        assert!(q.hit);
        assert_eq!(q.data.mv, mv);
        assert_eq!(q.data.depth, 9);
    }

    #[test]
    fn a_win_or_loss_past_the_fifty_move_limit_is_demoted() {
        let ply = Ply::new(3);
        for rule50 in [0, 60, 99] {
            let left = 100 - rule50;
            for (best, distance) in
                [VALUE_MATE, VALUE_TB].into_iter().flat_map(|b| (1..left + 5).map(move |d| (b, d)))
            {
                let win = best - distance;
                let want =
                    if distance > left { VALUE_TB_WIN_IN_MAX_PLY - 1 } else { win - ply.get() };
                assert_eq!(value_from_tt(win, ply, rule50), want, "{win:?} at {rule50}");
                assert_eq!(value_from_tt(-win, ply, rule50), -want, "{win:?} at {rule50}");
            }
        }
    }

    #[test]
    fn mate_scores_survive_the_ply_round_trip() {
        for ply in [0, 1, 20, 100].map(Ply::new) {
            let mate = VALUE_MATE - 10;
            assert_eq!(value_from_tt(value_to_tt(mate, ply), ply, 0), mate);
            let mated = -VALUE_MATE + 10;
            assert_eq!(value_from_tt(value_to_tt(mated, ply), ply, 0), mated);
            // An ordinary score is untouched.
            assert_eq!(value_from_tt(value_to_tt(Value::new(37), ply), ply, 0), Value::new(37));
        }
    }

    #[test]
    fn clear_forgets_everything() {
        let tt = TranspositionTable::new(1);
        tt.store(
            tt.probe(tt_key(7)),
            Move::from_raw(9),
            Value::new(1),
            Value::new(1),
            1,
            Bound::Exact,
            false,
        );
        assert!(tt.probe(tt_key(7)).hit);
        tt.clear();
        assert!(!tt.probe(tt_key(7)).hit);
        assert_eq!(tt.hashfull(0), 0);
    }

    /// The table is shared by `&`, so this must compile and must not race. It is the
    /// property the whole atomic design exists to provide.
    #[test]
    fn the_table_is_shared_across_threads_by_reference() {
        let tt = TranspositionTable::new(4);
        std::thread::scope(|s| {
            for t in 0..4u64 {
                let tt = &tt;
                s.spawn(move || {
                    for i in 0..10_000u64 {
                        let key = t * 1_000_003 + i;
                        let p = tt.probe(tt_key(key));
                        tt.store(
                            p,
                            Move::from_raw(i as u16 | 1),
                            Value::new(i as i32),
                            VALUE_ZERO,
                            3,
                            Bound::Lower,
                            false,
                        );
                    }
                });
            }
        });
        assert!(tt.hashfull(0) > 0);
    }
}
