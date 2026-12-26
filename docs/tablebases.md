# Tablebases

`crates/rfish-engine/src/platform/syzygy/` — the Syzygy prober: discovery, the compressed
value stream, the index computation, and the WDL and DTZ probes.

Golden: `Stockfish/src/syzygy/tbprobe.cpp`.

## Status: ported, and verified against upstream

`cargo xtask tb` drives rfish and a pristine upstream build over the positions in
`tools/cases/tb.fens` and `tools/cases/tb4.fens` and compares the **WDL verdict and the DTZ
distance**, each with the state its probe left, position by position. Every one matches.

That is the only gate shape worth having here. A tablebase answer is EXACT, so "close" is
meaningless: an index computed one off reads a different position's entry and returns a
confident wrong verdict. A golden pinning rfish's own output would pin whatever it
currently does; only a differential comparison catches the off-by-one.

The 5-man cursed-win and blessed-loss branches need a DTZ past 100, which no smaller table
holds. `cargo xtask tb-fetch 5` installs the same 5-man set `../mcfish` fetches — KNNvKP
and the two children its DTZ walk recurses into — in `resources/syzygy5/`, and the
`tbcursed` golden case pins both probes (DTZ 122 and −115, matching mcfish's own golden),
a search on each, and mcfish's two node-limited searches with probes firing mid-search.
`golden` holds rfish to it on every push; `golden-audit` holds it to the oracle weekly.
The case SKIPS without the set. Those node legs are the only witness to where the clock
countdown is zeroed: per game, in `SearchWorker::clear`, as upstream's `ThreadPool::clear`
does, not per `go` — zeroed per search, a node-limited stop after a game's first search
lands on a different node, and no depth-limited gate can see it.

Not done: a block cache, without which a 7-man set would be gigabytes resident. It is
blocked on table data rather than on code.

## What the files hold

Two per material configuration: `.rtbw` gives the win/draw/loss verdict, `.rtbz` the number
of plies to the next irreversible move. A file is identified by a **material key** — the
Zobrist hash of the piece counts with no square information — because that is what decides
which file answers a position.

Each table has **two** keys, one per side being the stronger. A file stores `KRvK` and never
`KvKR`, so a position where the lone king is White is mirrored before the lookup. That path
has its own entries in the battery, because nothing else reaches it. `TableRegistry` maps both
keys to one slot through `by_key`, a `HashMap` over the whole material key, so there is no
fixed bucket count to exhaust (`platform/syzygy/mod.rs`).

## The index is where the compactness lives

A position becomes one integer by collapsing every symmetry it has:

- **Reflection.** The leading piece is folded into the left half; without pawns, also below
  the fifth rank, and then below the a1-h8 diagonal. Three folds, each taking the rest of
  the position with it.
- **Interchangeability.** Identical pieces are unordered, so a group of them contributes a
  binomial coefficient rather than a permutation count. Each later square is renumbered past
  the ones already used, which removes the impossible placements.
- **King legality.** The 4096 king placements collapse to the 462 that are legal and not
  mirrors of each other.
- **Pawns.** With pawns the file is split four ways by which file the leading pawn stands
  on, and the leading pawn is the one nearest an edge — among equal files, the one on the
  lowest rank.

`tables.rs` derives all of it rather than transcribing constants, because each table is a
consequence of the others.

## The payload is compressed three ways over

`pairs.rs` unwinds them:

1. **Recursive Pairing.** The most frequent adjacent pair of symbols is repeatedly replaced
   by a new one, so a single symbol expands into a whole run of values. The expansion is a
   binary descent: a symbol's two children are ADJACENT in the value sequence, so the offset
   picks a side.
2. **A canonical Huffman code** over those symbols. Every symbol of a given length is a
   consecutive integer, so the length is found by comparing the bit buffer against a table
   of lowest symbols rather than by walking a tree.
3. **A block index.** A sparse index gives a nearby block for every `span` values, and the
   per-block value counts walk from there to the exact one.

Two details that produce a plausible wrong number rather than an error if missed: the
payload is **big-endian** while everything around it is little-endian, and the symbol
expansion must be **iterative** — the pairing tree runs thousands deep and a recursive walk
overflows the thread stack.

A third, which the 3-man set cannot show: a DTZ file can **remap** its decoded values
through a per-outcome table (`flag::MAPPED`), and **no 3-man file does**. A `map_score` that
reads one entry early passes every 3-man probe and gets distances wrong in every remapped
table — a 4-man sweep against the oracle found them in KPvKP, KQvKR and KRvKP, with every
WDL verdict right. `tb-fetch` installs KPvKP in `resources/syzygy4/` and `tb` differences
it through `tools/cases/tb4.fens`, which goes red on five of its rows with the read moved
one entry early; `a_remapped_dtz_value_is_read_at_its_own_entry` pins it with a crafted pair
where no oracle is built.

## The probe is not a bare table read

`probe_wdl` searches the captures first, and `probe_dtz` every clock-zeroing move. That is
not an optimisation: a table stores nothing about **en-passant rights**, so a position with
them would be answered from a state the table does not model. Having searched every legal
move, the table is deliberately NOT consulted at all.

A DTZ file stores one side to move only. When the probe wants the other, the answer comes
from a one-ply search that minimises the distance — the `ChangeStm` path, which the battery
covers explicitly because no ordinary position reaches it.

## No memory mapping

Upstream maps each file into the address space. A mapping is `unsafe` in Rust for a real
reason: the file can be truncated under the map, and the program then reads unmapped memory.
Neither `memmap2` nor any other crate can make that sound, because the unsoundness is in the
operating system's contract rather than in the wrapper.

rfish reads each file into a `Vec<u8>` on first probe and stores **offsets** where upstream
stores pointers — the same information with the aliasing question removed.

**The cost is real and worth stating**: a table is resident in full rather than paged on
demand. For the 3-to-5 man sets that is megabytes and nobody notices. For a 7-man set it
would be gigabytes, and a block cache over positioned reads would be needed before that is
usable. That work is not done.

## The extended PV, and the two defects it took to make it match

`syzygy_extend_pv` walks a won PV out to mate by repeatedly taking the top-ranked move. Two
things decide whether its output matches upstream's for the same position, and neither moves
the score or the node count.

**Generation order decides ties nobody else breaks.** At the first extension step of
`8/8/8/8/8/4k3/8/4K2R w` after `h1h4` both black replies tie exactly:

```text
TBRANK ply=1 mv=e3d3 pen=-17 rank=-262126
TBRANK ply=1 mv=e3f3 pen=-17 rank=-262126
```

Neither the DTZ rank nor the mobility tie-break chooses between them, so whichever the legal
generator emits first wins. `generate_legal` emits upstream's `generate<ALL>` sequence — the
evasions in check, otherwise the captures and then the quiets, every one legal; see
`board/movegen.rs`.

**`dtz_is_dtm` applies to every ranking, not only the root's.** Upstream's OR lives INSIDE
`rank_root_moves`, so it reaches every caller, and rfish's `rank_for_extension` carries it
for the PV walk as `rank_root_moves` does for the root. When mate is the only zeroing move
DTZ *is* distance to mate, so ranking by it distinguishes a shorter win from a longer one.
Without it every win in step 1's walk is equally top-ranked, the walk never truncates, and
the PV shows the SEARCH's continuation where upstream shows the tables' shortest mate —
agreeing at depth 1 and 2, where the PVs are too short to truncate, and diverging from depth
3 on.

**Step 1 checks the PV wherever the tables reach it.** A ply they do not cover ranks every
move alike and the walk goes on, so a line that enters the tables several plies down is still
checked from there; and where only WDL is present the verdict alone checks it. Step 2 follows
moves only where DTZ ranked them, because without a distance there is no mate to walk toward.
With the rule off a best move that only draws has nothing to end it either: before upstream
`5898814ff` that walk never returned, and no `stop` could reach it. `tools/cases/tbrule50.uci`
holds the case.

`tools/cases/tbpv.uci` pins the first two, and `cargo xtask golden-audit` adjudicates it
against upstream rather than against a previous run of rfish.

**The deadline is half of `Move Overhead`, shared across the whole report.** Every reported
line is extended, so the budget is divided by `MultiPV`: N lines each granted half the
overhead would spend N/2 of it and lose the game on time. `nodestime` switches the deadline
off completely, because the walk's `do_move` calls never reach the node counter that mode
spends its clock in — the wall clock would measure the box rather than the budget, and the
PV a run reported would depend on how fast that box was. And with the budget already spent
before the first step, `Move Overhead 0` under a clock, the walk refuses rather than doing
work every later check would abort.

**The extension is NOT bounded in plies, and under one reachable configuration a DTZ that
shortens on every step is its only guard.** Upstream's `RootPVMoves` is a growable vector for
exactly this loop, so a won line may run past `MAX_PLY`, and a cap would print a truncated
win where the golden prints the whole one. Step 2 walks the tables playing the shortest win
until the line mates, and its exits are not the ones they look like:

| exit | when it is dead |
|---|---|
| `while !(rule50 && pos.is_draw(..))` | `Syzygy50MoveRule false` reduces the whole guard to `while true` |
| the best move only draws | with the rule on and DTZ ranking the moves: that line is walked on, and the clock ends it |
| `if timed_out(&start)` | `timed_out` is `uses_clock && ...`, so `go infinite` — and `nodestime`, which switches the deadline off outright — makes it constantly false |
| `rank_for_extension` ranks nothing, or by WDL alone | never on a line the DTZ tables keep ranking, which a looping one is |
| `if legal.is_empty()` — mate | the only one left on a WON line, and it assumes the tables always rank a move that shortens the win |

That last assumption is about FILE DATA, which is the same class this prober refuses
everywhere else. A table ranking a repetition top as a win loops here forever, pushing a move
and a board state per iteration — and a hang is the defect class a UCI host cannot tell from a slow
engine, arriving with unbounded memory attached, since the PV is a `Vec` here as it is a
growable vector upstream. Nothing in the loop refuses such a file; the reader in this zone is
what has to. The 3-man set cannot tell a capped walk from an uncapped one: a won 3-man
ending mates in a small fraction of `MAX_PLY`, so `tools/tbpv.golden` cannot see the
difference.

`../Stockfish`'s `refish` branch records this as a LATENT row — a real defect it could not
reproduce, having no tablebases on that host. This repository fetches a 3-man set, so the
configuration is reachable here. The repetition check that row also names is deliberately NOT
added: it would change which line is reported, and upstream's loop has none.

**The audit rewrites `SyzygyPath` for the oracle.** Every case runs from the engine's own
directory, so a relative path resolves against the ORACLE's source tree — `src/syzygy/`,
which holds C++ files and no tables. The oracle then finds nothing and the case reads as a
divergence that is really a rig with no tablebases in it. `rewrite_syzygy_path` makes a
relative value absolute against this repository's `resources/`, so both engines read the same
files. ../zfish records the identical trap.

## How the search uses it

At a node below the piece limit and with a **zeroed halfmove clock**, the verdict replaces
the whole subtree. The clock condition is not optional: a tablebase knows the distance to
the next irreversible move, not to mate, so with a running clock its verdict and the
fifty-move rule can disagree.

`Syzygy50MoveRule` off turns a cursed win back into a win, because the caller has said the
rule does not apply. `SyzygyProbeDepth` and `SyzygyProbeLimit` bound where probing is worth
its cost — a probe reads a file, which is far more expensive than the search it replaces at
shallow depths.

**At the root the tables do more than answer a node.** Before the first iteration, a
position within the piece limit and with no castling rights is ranked move by move:
`root_probe` reads DTZ, falling back to `root_probe_wdl` when only WDL tables are present.
Better moves rank higher, certain wins rank equally — unless the caller asked for distances,
which is the case where mate is the only zeroing move and DTZ IS distance to mate. The root
moves are then sorted stably by rank, so moves the tables cannot separate keep their
generated order.

**The root search takes all the wins together, and all the losses; only draws split by rank**
(`RootMove::same_tb_group`). A rank can be pure DTZ, after a repetition for one, and searching
only the best DTZ rank hides a shorter mate that starts with another move. Free to look
everywhere, the search may also end on a move that wins slower than the tables can, so
`promote_best_tb_move` puts the best rank first again unless the first move's mate is PROVEN.
`tools/cases/tbpv.uci` and `tools/cases/tbrule50.uci` hold a won and a lost root.

**A drawn root move is drawn, whatever the table says.** Both root probes test the position
the move reaches before reading a table — `root_probe` as `(rule50 && is_draw) ||
is_repetition`, and `root_probe_wdl` the same since upstream `5898814ff` — so a move that
draws by repetition, or by the halfmove clock while `Syzygy50MoveRule` is on, is ranked and
scored as a draw, not on what the table says about the material, for a game the rules have
already ended. Until then the WDL fallback's clock half ignored the option, and with it OFF
every root move became a draw once the clock crossed 99.

No gate drives the root RANKING itself against the oracle — `tb` compares WDL and DTZ probe
by probe — so the WDL fallback, which only a WDL-only table set reaches, is held by unit
tests.

Ranking the root also switches the in-search probe **off** for the rest of the move. Every
move that survives the ranking preserves the result, so re-deriving from a file an answer
already held is pure cost. The one exception is the case the ranking cannot finish: WDL
answered, meaning no distance is known, and the root is winning — upstream's "probe during
search only if DTZ is not available and we are winning" (`tbprobe.cpp`, `rank_root_moves`).

What the tables say and what the search estimates are kept in separate fields. A ranked
root move carries a `tb_score` alongside the search's `score`, and the reporter shows the
former — the tables know the result exactly, and a search score is an estimate of a fact
already established. The mate hunt reads it too: at a root in the tables, a decisive
`tb_score` alone sets `seek_mate`, from the first iteration (`search/worker.rs`).

With no path set the registry is empty, no probe fires, no ranking happens, and the bench
signature is unaffected. That property has its own check in the gate.

## What the prober COSTS, and the gate that can see it

**The symbol length is ONE LOAD, not a walk.** The walk it replaces — up `base64` until the
padded bitstream word stops being smaller, `walk_len` in `pairs.rs` — is a data-dependent
loop, so it costs the branch predictor as well as the pipeline, and at 5bb813e it was **the
largest single line in the reader**: 15.9% of the probing workload's instructions.

A code no longer than K bits owns a whole number of buckets of the stream's top K bits, because
`base64` is right-padded to 64, so a byte per bucket answers exactly what the walk searched
for. K is the table's own `max_sym_len`, capped at 12: uncapped it would want `1 << 63` entries,
and sizing it to the TABLE rather than to the cap keeps a small alphabet's table small and its
cache lines few.

**Every entry is VERIFIED rather than derived**, and that is this port's departure from the
branch it came from. The alignment argument above is sound for a table a real writer produced;
these files come from a mirror. So each bucket is walked at BOTH ends and keeps its answer only
when the two agree — a bucket that straddles a length boundary, on any table however malformed,
stores `NO_FAST_LEN` and reaches the walk. The decode is exact by construction rather than by
proof, and a corrupt header costs speed instead of correctness.

`cargo xtask budget-ab --syzygy` at 5bb813e, against its parent, the node count identical on
both sides:

| | avx2 | sse41 |
|---|---:|---:|
| probing workload | **−1,119,491,009 (−12.05%)** | **−996,752,167 (−10.03%)** |
| bench workload | +69 (+0.0000%) | — |

**The cap never binds on the three-man set**, which is worth knowing before anyone tunes it:
the three-man tables measure `max_sym_len` 7 and 11, so their length tables are 128 and 2,048
bytes and **not one bucket escapes to the walk**. KPvKP, which `tb-fetch` also installs, has
not been measured. Twelve is sized for the tables the prober supports and the repository does
not ship — on a five-man corpus, where a
typical table is `min_sym_len` 5 and `max_sym_len` 18, `refish` measures 22% of buckets
escaping at 12 bits, 41% at 10 and 72% at 8, and taking the cap to 8 cost them 2.5x the
mispredicts and 12% more instructions to save 39% of the reader's L1 read misses. The knee is
real and it is on a corpus no gate here runs, so the constant carries their numbers as
*theirs* rather than as a measurement of this tree.

`budget-ab` refuses a run whose two sides searched different node counts, and `tb` matched
upstream on every probe before and after. The bench row is the control: that workload never
enters this zone, so the probing axis is the only one that can judge a change here.

**No bench position enters this zone.** `bench` sets no `SyzygyPath`, and the runs that
measure it start with the option at its empty default, so no table is loaded — not even for
the list's own three-man entry, `8/8/8/8/8/6k1/6p1/6K1 w - -`. The decoder, the index
arithmetic and the parser are absent from `signature`, from `perf-budget` and from every other
cost figure in the tree — a zone proven for its answers by `tb` and unmeasured for its cost.

`cargo xtask perf-budget --syzygy` and `cargo xtask budget-ab --syzygy` bench
`tools/cases/tb.fens` with `SyzygyPath` set instead: at `17a6c8f1e`, 268,022 nodes, 14,093
tbhits, and 29,152 instructions per node against the bench workload's 9,678, because on this
corpus the prober is the workload rather than a term in it. The counts move at every sync and
no gate checks them, so read them off the gate's own line; it is the three-to-one RATIO that
is the point here. A run that loaded no tables is refused rather than
reported. See [tooling-ci.md](tooling-ci.md).

## The parse is untrusted input, and is fuzzed as such

A table file is a **binary blob from a mirror**, and every offset the decoder walks is
derived from the file's own header. That makes it the most exposed surface in the port: the
UCI shell reads text a user typed, the search reads positions the engine itself produced,
and this reads bytes nobody in the process vouches for.

What can go wrong here is a **panic**, not memory corruption. `forbid(unsafe_code)` means a
bad index is a bounds check, and a bounds check is a process that exits — a denial of service
reachable from a downloaded file. Upstream bounds the same reads at load (`fits` in
`tbprobe.cpp`, 5fd945367) and, on a table it refuses, prints `Corrupted table in file` and
exits the process; where a check is missing there the corrupt byte is undefined behaviour
rather than a panic.

**A refused table stops the engine.** The user named the directory, so rfish prints
`info string Corrupt tablebase file` with the file's name on standard error and exits 1
(`TbTable::refuse`), where playing on would hide that the engine is not using what it was
given. That covers a length the format cannot have, a bad magic, and a header or body the
parse refuses. A file that is not there is not an error: the probe answers `Fail` and the
search carries on.

`platform::syzygy::fuzz` mutates a **real** table's bytes, writes them to a `.rtbw`/`.rtbz`,
and probes through discovery, the magic and size checks, the group set-up, the index
arithmetic and both the WDL and DTZ decoders — the engine's own path, not a stand-in for it.
Seeding from a table that parses is the point: a random blob dies at the magic number and
never reaches a decoder. Each row below is a panic it found in a prober that already matched
upstream on every differential probe:

| where | what a corrupt byte did |
|---|---|
| the four byte readers | read past the end of the mapping |
| `set_sizes`, block and span | a shift width taken from a byte, so `1 << 200` |
| `set_sizes`, `base64` | an unsigned subtraction upstream lets wrap, trapped by the gate profile |
| `set_sizes`, the padding shift | a symbol length of zero, so a shift as wide as the type |
| `compute_symlen` | a btree child naming a symbol the table does not have |
| `decompress`, the bit window | a symbol wider than 64 bits, so a shift past the type |
| the probe's lead pawn | a pawnful table whose first piece is not a pawn |

Two different fixes, chosen by **where the error can still be reported**:

- **At parse time, refuse.** `set_sizes` returns `Option`, so a table with an impossible
  shift, an inverted symbol-length range or a btree that does not close is rejected, and the
  engine stops on it by name.
- **At decode time, clamp.** `decompress` returns a plain `i32` with nowhere to report a
  failure, so the block walk, the code-length search, the bit window and the tree descent are
  bounded and a corrupt file yields a wrong verdict rather than a dead engine.

The order matters: a wrong verdict is worse than a refusal, so anything that *can* be caught
at parse time is refused there, and clamping is only what remains. **None of it changes a
valid table**: every bound is slack for a file upstream's own writer produced, `cargo xtask
tb` matches the oracle on every probe, and the bench signature is untouched.

There is a third place, and it is the one both bounds above walk past: the **domain of the
value** they so carefully deliver. Every row of the table bounds an *index* into the file.
None of them bounds what comes back out. `decompress` returns `min_sym_len` verbatim on the
single-value path — a raw header byte — so a stored 255 leaves `map_score` as a WDL score of
253, and no index was ever out of range on the way. A WDL file holds five outcomes, so
[`Wdl::from_stored`](../crates/rfish-engine/src/platform/syzygy/probe.rs) refuses anything
else and the probe answers `Fail`, exactly as it does for a table that is not there: the
probe has met one bad value there, not a file it can refuse.

- **At conversion time, make the domain unrepresentable.** `Wdl` is a five-valued enum with
  one fallible constructor and no other way in, so the check cannot be forgotten by a
  consumer added later. Both sibling ports close this hole with a range test at the probe
  (`../mcfish` `5c2fda47`, `../zfish` `74bb9431`); neither language can stop a caller from
  simply not writing one, which is why they had to bound it where it is born and rfish can
  bound it in the type.

**A total conversion over an untrusted value is a laundering step, not a convenience.** A
catch-all arm reading `_ => Wdl::Draw` — with a unit test pinning it as intended, which is how
such an arm survives review — turns an invented byte into a confident draw that
`root_probe_wdl` ranks and scores as a real tablebase verdict. In C and Zig the same hole
ends as an out-of-bounds index into a five-entry map, which is loud; in safe Rust the enum
makes the index impossible and the wrong answer silent. **The safer language moves the defect
from a crash to a lie**, and only the missing domain check is common to all three.

The last row of that table has two halves. A pawnful file's `pieces[0]` must be a PAWN, and a
check for that alone still accepts the pawn of the colour that has **none** — while
`do_probe_table` picks the leading pawns' *colour* off that same nibble (`tbprobe.cpp:880`,
where upstream asserts the type and trusts the colour). Name the wrong colour and the
collection is empty: the probe sorts `squares[1..0]` and indexes `lead_pawn_idx[0]` with a
square the loop never wrote. One flipped nibble in a downloaded `KPvK.rtbw` reaches it — byte 6
is `0x11`, and `0x99` is the same pawn the other way round. `TbTable::piece_lists` therefore
checks the exact piece code, and the colour it expects comes from the **material** — the
enumeration the filename implies, which is where `pawn_count` takes its ordering from — rather
than from another byte of the same file. A file that disagrees is refused at load.

**A bound stated against the wrong quantity is not a weaker bound, it is an absent one.** A
type check reads as if it covers `pieces[0]` and covers one bit of it, and a fuzz lane stays
green over the rest; `../zfish` closes the same half-hole in `aa899257`. The shape to look for
is a validated field whose *consumers* read more out of it than the validation checked.

**Not every corrupt file panics; one recurses.** A symmetric table probes every position as
white to move, and only a PAWNLESS one is exempt from the DTZ side check. So a symmetric
pawnful `.rtbz` whose STM flag claims black answers `ChangeStm` for both sides, and
`probe_dtz`'s one-ply search would recurse down the quiet moves until the stack ran out — in
safe Rust an abort, after a heap that grows with the square of the depth, because every level
clones a `Position` whose history is one longer. `../mcfish`'s nightly lane found it on
KPvKP (`23319627`), and pristine upstream segfaults on the same file. `TbTable::parse`
refuses it; a real one has the flag clear on every file.

**Two things let this harness reach it, and without either it has a dead half.** KPvKP, the
smallest symmetric pawnful table, is a seed beside the 3-man set. And discovery registers a
table through its `.rtbw`, so a round that wrote ONLY a mutated `.rtbz` would never register,
load or probe it — every round would still parse and answer through its WDL files, and all
three floors would stay green. Each round therefore copies the untouched partner beside the
mutated file, and a fourth floor requires a mutated DTZ file to have parsed: with the copy
removed, the same seed parses 0 of them and the soak fails. The tell for a dead half is the
one `Reach` in `fuzz.rs` warns about: `parsed` and `answered` exactly equal.

## The gates

| gate | what it proves here | owned by |
|---|---|---|
| `tb` | rfish's WDL verdict and DTZ distance, and the state each probe left, equal a pristine upstream build's, position by position; and a table the engine cannot use stops it, by name, with exit 1 | this page |
| `fuzz` | mutated table bytes reach no panic — the only input here that no part of the process vouches for | [tooling-ci.md](tooling-ci.md) |
| `perf-budget` with `--syzygy` | what the prober COSTS: the bench list never enters it, so this is the only workload that measures this zone at all | [performance.md](performance.md) |

### `tb`

The differential tablebase gate: rfish's WDL verdict and DTZ distance must equal a pristine
upstream build's, position by position.

It compares the `d` command's tablebase lines WHOLE, state included. Upstream's DTZ probe
has no state of its own — the WDL search, the table read and every child of the one-ply
search write one shared `result`, and it returns holding whatever the last of them left —
and the search reads only whether that is `Fail`. So a state reported wrong moves no score,
no PV and no node count, and `d` is the only place it shows: `../mcfish` `09ba7176` found its
port reporting a zeroing best move as a plain one there. rfish's `d` prints the state as
upstream's integer, and `0 (0)` for a failed probe as upstream does (the `d` arm of
`crates/rfish/src/uci.rs`).

A tablebase answer is exact, so "close" is meaningless — an index computed one off reads a
different position's entry and returns a confident wrong verdict. A golden pinning rfish's
own output would pin whatever it currently does; only the comparison catches that.

It also checks the property that makes an unconfigured engine safe: with no path set nothing
is discovered, no probe fires, and the signature is unaffected.

Each set `tb-fetch` installs brings its own corpus — `tb.fens` for the 3-man set,
`tb4.fens` for KPvKP — probed through one `SyzygyPath` naming both directories, because a
KPvKP capture lands in the 3-man set. **A set that is not all there NARROWS the gate**, as
`../mcfish`'s does: its corpus is dropped, and so is KPvKP's when the 3-man set is the one
missing, and the gate names in red the probes it left UNEXERCISED and passes on the rest.
CI fetches best effort, and a mirror outage must cost the lane what it cannot prove, not
the lane. Without any set only the empty-path property is checked. A missing upstream
build is still a SKIP: that is a tool, not data a mirror can drop.
Every entry in the battery is LEGAL — an illegal position makes the oracle exit rather than
answer, which reads to a gate as a broken engine rather than as a position to skip.
