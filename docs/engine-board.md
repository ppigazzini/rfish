# The board zone

`crates/rfish-engine/src/board/` — the value domain, the bitboards, the attack tables, the
position and the move generator. Nothing here knows about search, evaluation, UCI or
threads, and the dependency runs one way. That is what makes **perft a complete test of
this zone**.

Golden: `Stockfish/src/types.h`, `bitboard.cpp`, `attacks.cpp`, `position.cpp`,
`movegen.cpp`.

## `types.rs` — the value domain

Newtypes over fixed-width integers, each with a named total range. The width is
load-bearing: `Piece` packs into `Position::board[64]` and `Square` indexes every attack
table.

- `Color` and `PieceType` are `repr(u8)` enums; `Piece` is `colour << 3 | type`, leaving 7
  and 15 unused so the colour bit sits at a fixed position and `Piece::color` is a shift.
- `Square` is always a real square, 0..=63. "A square or nothing" — the en-passant target,
  a missing castling rook — is the separate `SquareOrNone`, whose `NONE` is the byte 64 so
  it still orders and fits a `u8`; nothing depends on the number itself.
- `Move` is 16 bits: `type << 14 | (promo - Knight) << 12 | from << 6 | to`. `Move::NONE`
  and `Move::NULL` are the two encodings with `from == to`, which no legal move produces.
- **A castling move encodes the ROOK's square as `to`**, not the king's destination. That
  is upstream's king-takes-rook convention, and it is what makes Chess960 castling fit the
  same 16 bits as every other move.

## `bitboard.rs` — geometry

`Bitboard` is a newtype over `u64` with the set operations spelled as operators, so a
ported expression reads the same on both sides.

`Bitboard::iter` iterates **by value**: the iterator owns a copy, so a loop can freely
mutate the board it came from. That is upstream's `while (b) pop_lsb(b)` over a local, with
the local made explicit.

Every table here is `const`-evaluated — knight and king steps, pawn attacks, the
square-distance matrix. They exist before `main` and cannot be read half built, which is a
class of bug the C++ orders its static initialisers around.

`lsb`, `msb` and `pop_lsb` **panic on the empty set**, matching upstream's assertion. A
silent zero would read as square a1.

## `attacks.rs` — magic bitboards

One multiply, one shift, one indexed load. The tables are built on first use by
`LazyLock` — not by a startup hook a caller has to remember, and not by a `static mut` a
second thread could observe half written.

The magic *search* is here rather than a hardcoded table: a xorshift64\* seeded per rank with
the seeds upstream's own magics used, so the search takes the same path on every build. A
candidate is accepted when it is injective over the reference set — collisions are allowed only
when both occupancies produce the **same** attack set, which is why the check compares attacks
rather than indices.

Upstream at the pin has retired magics (821e0960b) for hyperbola quintessence on every
platform, so these tables are the port's own, kept because dual hyperbola quintessence built
here measured dearer than they do — [idiomatic-rust.md](idiomatic-rust.md) §16.4 carries it.
The table is one owned array and a `Magic` carries an offset into it, so every lookup is a
bounds-checked slice index.

`between_bb(a, b)` includes **b** and excludes **a**. That is upstream's convention and it
is load-bearing: the set a checked king may block or capture on must contain the checking
piece's own square, and it makes the knight-check case fall out without a special path.

## `position.rs` — the board state

`Position` holds what a move rewrites in place; `StateInfo` holds what a move cannot
recompute cheaply on the way back. Undo restores by popping a `StateInfo`, never by
recomputing — so **any field added to `StateInfo` must be written by `do_move` before the
recursion**, or unmake restores a stale value.

The state chain is owned by the position rather than pointed at through caller stack frames:
the current state is a field, and every earlier one sits in a `Vec<StateInfo>` behind it. See
[idiomatic-rust.md](idiomatic-rust.md) §1 for what that costs and buys, and §15.4 for
why the split falls where it does.

`Position`'s methods are in three files, so that no two modules of the zone read each other.
`position.rs` holds the board and what can be asked of it alone. `make.rs` makes and unmakes a
move and records the threats it changes, so it reads `threats.rs`. `legality.rs` holds `legal`
and `is_draw`, which call the generator. `threats.rs` and `movegen.rs` read `position.rs`,
which reads neither.

`StateInfo`'s fields divide into two groups, exactly as upstream's do:

- **Carried forward and updated incrementally**: the material, pawn, minor-piece and
  non-pawn keys, the non-pawn material totals, `rule50`, `rep_window`, the en-passant
  square and the castling rights.
- **Recomputed, never copied**: the position key, the checkers, the pin and blocker sets,
  the per-type check squares, the captured piece, the last move and the repetition
  distance.

The key semantics are upstream's and are easy to get subtly wrong: `pawn_key` is pawns
**only**, from zero, as upstream's since 20584a026;
`non_pawn_key` includes **kings**; `minor_piece_key` excludes them. Putting a king in or
out of the wrong one mis-indexes a history table, which costs strength without ever failing
a gate.

`repetition` encodes distance **and** a flag in its sign: positive for a first repetition,
negative when the earlier occurrence was itself a repetition (so this is the threefold),
zero when never repeated.

`Position::state_is_consistent()` recomputes the keys, the non-pawn material and the checkers
from the board alone and compares. It is a diagnostic for gates and tests, not something the
search calls.

### En passant is only recorded when the capture exists

A double push sets `ep_square` only when some enemy pawn can actually take. Upstream does
the same, and the position **key** depends on it — a position that is functionally identical
must hash identically.

### `see_ge` — static exchange evaluation

Answers one question and only one: **is the exchange sequence starting with this move worth at
least `threshold`?** Play the cheapest attacker each time and stop as soon as the side to move
can no longer beat the threshold. No king safety, no tactics away from the square.

Two things about it are easy to port wrong:

- **`swap` is a running MARGIN against the threshold, not a score.** It is the material the
  side to move is ahead by if the exchange stops here, which is why the value it holds is an
  `i32` difference rather than a `Value` — see [type-design.md](type-design.md) on what
  subtracting two of an affine quantity produces.
- **The special move types are answered by fiat, not by replay.** A promotion, an en-passant
  capture or a castling move does not have a material effect a one-square swap-off models, so
  each gets upstream's fixed answer. Replaying them instead is a divergence that costs
  strength without failing a gate.

The three early returns happen before any slider table is read, so the common cheap answers
never touch the magics.

## `cuckoo.rs` — the one move that would repeat

The repetition counter answers "have I been here before". The search also needs "can I get
**back** there in one move", to cut a line that the opponent can force into a draw, and
answering that by generating moves would cost a movegen at every node.

Marcel van Kervinck's construction makes it two table probes instead. Every reversible move's
key delta — `psq[pc][s1] ^ psq[pc][s2] ^ side` — is precomputed into a cuckoo hash, so the
question becomes a lookup on the XOR of two position keys. Two hash functions over disjoint
bit ranges, and an insert that lands on an occupied slot **evicts the sitting tenant to its
other slot** rather than chaining, which is what keeps the probe exact at two reads.

`MOVE_COUNT` is asserted, not assumed: upstream asserts the same total and so does the test
here. A miscount means the piece loop or the attack tables are wrong, and the symptom would
otherwise be a missed draw many plies down, in one game out of many.

The table **cannot** be `const`, any more than the slider tables can: it is keyed by slider
attacks, and those come from magics searched at first use. It is a `LazyLock` for that reason
and no other — see [architecture.md](architecture.md) on why nothing here has a startup
hook.

## `movegen.rs` — the generators

Every generator is LEGAL, as upstream's are since 400c23f97, so the search plays what the
move picker yields without testing it. A pinned piece moves only along the line through its
king, which for a pawn means pushing on the king's file or capturing along the king's
diagonal. The king never steps onto, or castles across, a square in `threats_by(ALL_PIECES)`
— the squares the side not to move attacks, taken with the moving side's king OFF the board,
so a retreat along a checking line is attacked too. An en-passant capture needs no test of its
own: `do_move` records the square only when some pawn can legally take on it, and the pin
masks settle which.

**The threat set is computed where it is read, not kept per ply.** Upstream at the pin keeps
a `threats[]` array in `StateInfo`, cleared on every move and filled by `compute_threats` on
the first `threats_by` (6a9ec5c33); here `threats_by` scans the enemy pieces each time it is
asked, and the generator asks only when the king has a square to test — which in quiescence,
where the king rarely has a capture in reach, is almost never. Against an array filled on
every `do_move` and null move, which upstream's was before 6a9ec5c33, bit-exact on the same
tree, that measured −0.90% of the bench's instructions at `avx2` and −0.58% at `sse41`; against
upstream's lazy cache it is unmeasured. The quiet scoring reads the per-type sets, so those
are taken through the king too, as upstream's are.

`Position::legal` is the one test for a move from OUTSIDE the generator — a
transposition-table move, which a key collision can make arbitrary: geometry for a `Normal`
move, generation for the rare encodings.

**The generated ORDER is part of the contract.** Two engines that generate the same set in a
different order search different trees once move ordering is only partially deterministic.

`perft` and `perft_divide` live here. `tools/perft.table` is the reference battery and is
deliberately **not** a golden: those counts are facts about chess, so a mismatch is always
a bug here.

## Chess960 is data, not a mode

`UCI_Chess960` reaches the board as a flag on `Position::set`, and the design goal is that
almost nothing branches on it. Three things carry the variant instead:

- **The move encoding.** A castling move names the ROOK's square as `to`, in both dialects.
  That is what lets a 960 castling — where the king may move zero squares, or the rook may end
  up where the king started — fit the same 16 bits as every other move.
- **`castling_rook_square` and `castling_path`.** The rook origin per right and the squares
  that must be empty are precomputed per position, so the generator does a data lookup where a
  naive port writes a special case.

Only ONE place tests the flag, and it is the case where the data cannot carry it: **FEN
output**, which must name the rook's file in Shredder form rather than `KQkq`. Move notation is
a second, and it lives with the generators: standard chess names the king's destination, 960
names the rook's square.

**Castling legality is NOT a third**, and must not be. The rook test — does the castling rook
alone screen its king from a slider on the back rank — runs on every castling move, as
upstream's does since 400c23f97, not only when the flag is set. The option is not evidence
about the board: `set` does not require the castling field to agree with the pieces, and for a
`K`/`Q` token it walks in from the corner and adopts the first rook it meets. So
`4k3/8/8/8/8/8/8/qR2K3 w Q` records a 960 rook square under the standard dialect, and a test
gated on the flag declares `e1c1` legal with the enemy queen on a1 screened by the castling
rook alone — nine moves where there are eight, and a played move whose king can be captured.
The test changes nothing in standard geometry, where a corner rook lies on no line between its
own king and any slider.

**One right has one rook, so the mask keeps one.** `set_castling_right` stores one square in
`castling_rook_square[cr]`, and clears the right's bit from the square of a rook it replaces:
`castling_rights_mask` otherwise carries the bit on every square ever named for that right, so
a field with two tokens on the same side — `w AB` — would leave the discarded rook holding a
bit the position does not use. `do_move` clears rights by the square a piece LEAVES, so moving
that rook would destroy the right the surviving one owns: `AB` then `a1a2` would lose the `B`
right with the b1 rook still on b1. Only a malformed field reaches it, and
`state_is_consistent` cannot see it — the mask is not among the fields it re-derives from the
board.

`perft` covers the 960 castling positions as its own battery, because a data lookup that is
subtly wrong generates a legal-looking move set.

## The threat recording is here, and the accumulator consumes it

`do_move_recording` is upstream's `do_move` with the bookkeeping attached: it records which
threat and pawn-pair features a move creates and destroys, into a caller-owned
`Vec<DirtyThreat>` and a `DirtyPawnPairs`. It is tested against the rebuild in
`board/threats.rs`, and the search's `do_move` hands it the ply's slot from
`EvalScratch::record_threats` on every move of an NNUE build.

**The evaluation reads it**: the accumulator rolls forward from a computed ancestor through
each hop's records, as upstream's per-move delta does, and builds a feature set only on a
refresh. A wrong record is a wrong evaluation, not a dead path.
[engine-eval.md](engine-eval.md) carries which route runs when.

## The gates

| gate | what it proves here | owned by |
|---|---|---|
| `perft` | move generation is right, in both castling dialects | this page |
| `fuzz` | make then unmake restores the position exactly, and no legal list holds a duplicate | [tooling-ci.md](tooling-ci.md) |
| `signature` | the board through a real search, where a movegen ORDER change moves the node count without moving a perft total | [tooling-ci.md](tooling-ci.md) |

### `perft`

`tools/perft.table` is **not** a golden and no step regenerates it. Those counts are facts
about chess, reproduced here against a pristine upstream build, so a mismatch is always a
movegen bug.

The `chess960` flag is part of each row rather than a mode the runner is in, because the
same FEN means two different positions under the two castling dialects.

**Perft cannot see a key that desyncs and resyncs**, because it counts leaves: a position
whose Zobrist key goes wrong and comes back right generates the same moves and reaches the
same total. Neither can the anchor, which is a fixed position list. What does see it is the
board half of `fuzz`: it checks make-then-unmake per MOVE, so a category-specific fault is
attributed to the move that caused it, and it unwinds a whole line back to the position it
started from. The invariant table in [tooling-ci.md](tooling-ci.md) is the set.
