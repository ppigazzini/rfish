# The search zone

`crates/rfish-engine/src/search/` — the transposition table, the histories, the move
picker, the time manager, the score model, the strength limiter and the alpha-beta search.

Golden: `Stockfish/src/tt.cpp`, `history.h`, `movepick.cpp`, `timeman.cpp`, `score.cpp`,
`search.cpp`.

## `tt.rs` — the shared transposition table

Atomics, `Relaxed`, keeping upstream's race and dropping the undefined behaviour. The
32-byte cluster layout and the cluster-count arithmetic are upstream's to the byte, because
the count decides which positions collide. See
[idiomatic-rust.md](idiomatic-rust.md) §2.

`probe` returns a `TTProbe` that is **also the write handle**: it carries the cluster and
the slot the replacement policy already chose, so the policy runs once per position rather
than once per probe and once per store.

`value_to_tt` / `value_from_tt` convert a mate score between root-relative and node-relative
form. The `from` direction also carries upstream's fifty-move guard: a mate found under a
nearly expired halfmove clock is demoted, because the rule may draw the game before the
mate arrives.

## `history.rs` — the ordering tables

Every table is a **gravity** table. An update moves the stored value toward the bonus by an
amount proportional to how far it still is from the clamp, so a value saturates smoothly
instead of pinning. That single rule is upstream's `StatsEntry::operator<<`, and the whole
ordering rests on it: a table that simply added and clamped would lose the ordering
information between two moves that had both saturated.

| Table | Indexed by | Clamp |
|---|---|---|
| `ButterflyHistory` | side to move, the raw 16-bit move | 7183 |
| `LowPlyHistory` | ply, the raw 16-bit move | 7183 |
| `CaptureHistory` | a `CaptureKey`: moving piece, destination, whether the opponent attacks it, captured type — all read before the move | 10692 |
| `ContinuationHistory` | (in check, capture) then parent's (piece, to) | 30000 |
| `ContinuationCorrectionHistory` | an ancestor's plane, then (piece, to) | 1024 |
| `PawnHistory` | pawn-key row, piece, destination | 8192 |
| `CorrectionHistory` | one table: a key row with the side to move in bit 0, five counters per row — pawn (split on whether a queen is on the board), minor, and one non-pawn per side | 1024 |
| `tt_move` | nothing — one counter, not a table | 8192 |

The butterfly and low-ply tables take the RAW move, not a packed from/to: the raw move carries
the promotion piece, so a queen and a knight promotion on the same squares are two entries.

The continuation planes start **below zero** (`Histories::clear` holds upstream's value), not
at zero: an untouched follow-up must sort below a move that has merely never worked. A plane
of zeros would make "unknown" look as good as "neutral".

**The per-ply continuation bonus does not wrap, and it is still spelled as if it might.**
`bonus * weight * multiplier / 65_536` is three `i32`s, as upstream computes it in `int`. The
largest entry of `CMHC_SCALED` — the weight times the multiplier, in
`SearchWorker::update_continuation_histories` — times the largest bonus the fail-low caller can
hand over, `scaled_bonus * 286 >> 14` once the histories saturate, stays inside `i32`; the test
`the_continuation_bonus_clears_the_wrap_it_used_to_take` in `worker.rs` asserts it at that
bonus. Past that bound a release build of upstream wraps, and the intended bonus lands at
nearly full magnitude with the OPPOSITE sign.

`SearchWorker::continuation_delta` keeps `wrapping_mul` anyway. It reproduces nothing — there is
no reachable wrap — and is a floor under the divergence: on an input past the bound a release
build of upstream wraps, and the gate profile's overflow checks would make this port PANIC
instead, which is not a closer match to upstream than a wrap is. It stays at that one site
rather than in `Bonus`'s `Mul`, so every other bonus formula keeps the gate profile's detection.

The two factors are REGROUPED, and only the outer product is left at run time. Both are
decided before the bonus is — the weight is a constant of the ply and the multiplier a
run-time index into a constant — so `CMHC_SCALED` tables `weight * multiplier` and
`continuation_delta` takes the product. Wrapping multiplication is associative, so the
regrouping is bit-identical whether or not the outer product wraps, and the inner product
cannot itself wrap. It measured −233,645 instructions at avx2 and −217,428 at sse41, bit-exact,
from ../Stockfish `refish` 56c6bfdd, on the six-ply update and the factors before upstream
a43f36824 and 7a41728ab, so the figure predates the five-ply update the function runs. The
other half of 56c6bfdd, a shared counter loaded twice because a relaxed atomic may not be
folded, has no analogue: these tables are plain `i16`.

The width stays upstream's: widening to `i64` would remove the sign flip and diverge on exactly
the inputs past the bound. No input the search produces reaches the bound, so no gated number
depends on the width.

**The clamp in `apply_gravity` is live here, and it costs what it costs upstream.** A compiler
needs no undefined behaviour to delete it: LLVM derives a bound from the WRAPPING multiply and
the power-of-two divisor alone. A wrapped `i32` over `131_072` is provably in ±16,384, `+73`
takes it to 16,456, and `CONTINUATION_LIMIT` is 30,000 — so at the divisor upstream 47be34c5
halved, together with every weight, the clamp was provably dead on every ply and LLVM deleted
it. Over `65_536` the provable range is ±32,768, past the limit, and the clamp is live. The
halving measured:

    cargo xtask codegen-equiv --tier avx2 --base <pre-fix>
      CHANGED  SearchWorker::update_continuation_histories (347 -> 383 instructions)

    cargo xtask budget-ab --base <pre-fix>, 170203 nodes on both sides
      avx2    +1103770 Ir  (+0.0709%)
      sse41   +1103854 Ir  (+0.0487%)

36 instructions across roughly 30,780 calls, and the two tiers differ by 84 instructions out of
1.1M — the same absolute work on both, which is what says this is work rather than layout, and
the same order as the ~0.08% `../Stockfish refish` measured for six exact repairs in C++. Those
figures were taken on the six-ply update, before upstream a43f36824 and 7a41728ab; the two
commands re-derive them. **A claim that a compiler needs UB to make a deduction is a claim
about the compiler: disassemble it rather than argue it.**

The cost is upstream's and cannot be given back: the clamp is live because the VALUES are
genuinely larger. Any reformulation that kept the clamp dead would have to cap the delta below
30,000 provably, and that changes what the tables receive.

One divergence cannot be closed: on an input past the bound upstream's release build wraps and
lets the wrapped bonus reach its tables raw, where this port clamps it, and there is no defined
behaviour to be exact to.

The tables are large and per-worker, and are boxed so a `SearchWorker` stays movable and a
thread does not need a megabyte-deep stack. Upstream shares three of them between threads; see
"What is not faithful yet" below.

## `movepick.rs` — the staged picker

Moves are yielded in the order the search wants to try them, and each stage is generated
only when the previous one runs out. Most nodes cut off on the transposition move or the
first good capture, so generating the quiet moves for those nodes would be most of the
generator's cost for nothing.

Main search: transposition move → good captures → good quiets → bad captures, then the
quiets the good-quiet stage deferred. In check: every evasion, captures first. Quiescence
outside check: captures and promotions only.

The picker **holds no borrows** — see [idiomatic-rust.md](idiomatic-rust.md) §4. That
is the one place the borrow checker changed the shape of a type rather than its
implementation.

Each stage's list is sorted ONCE, by upstream's insertion sort: fully for the captures and
the evasions, and for the quiets only the entries at or above `quiet_sort_limit(depth)`, the
rest left in generation order. A selection sort would break ties differently, and whole
blocks of quiets share a score early in a search, so the node count would move.

`skip_quiet_moves` is called mid-node, not fixed at construction: the search decides it has
seen enough quiet moves, and the call cuts the quiet stage off where it stands, so the picker
honours it from the next call on.

## `timeman.rs` — the budget

Two numbers. The **optimum** is the point past which a new iteration should not be started —
stopping between iterations is free, because the last completed one already has a best
move. The **maximum** is the point past which the search stops wherever it is.

Four factors scale the optimum between iterations, and each answers a different question
about whether the current answer can be trusted. A **falling evaluation**, against the last
move and against the last four iterations, says the position is turning and buys time. A
best move that has been **stable** across iterations is unlikely to change now and sells it
back. **Best-move changes**, pooled across every thread, buy time — counted once each, where
the root search adopts a new first move, and never again by the iteration that sees it
arrive. And a best move that
already accounts for most of the tree — its `effort` — has little left that could displace
it, so it sells time too. The product is clamped by the maximum, always.

The manager outlives one move, which is why it lives on the pool rather than in a worker.
Several of its fields are whole-game state: the `nodestime` node budget is spent across the
game, the `movestogo` of the previous move marks where one cycle of a cyclic control ended,
and the time-left factor is derived on the first move and reused. `ucinewgame` clears them.
What a cycle is WORTH is not cleared — it is re-derived with the budget itself, from the
first clock of the next game.

**Under `nodestime` the clock is not a clock.** The remaining time, the increment and the
move overhead are all multiplied into node counts, and the search is measured against nodes
searched. The `time` a GUI is told stays real milliseconds — it asked how long the engine
thought, not how the engine chose to count.

**A clock is bounded where it ENTERS, at `Limits::MAX_CLOCK_MS`.** UCI puts no range on
`wtime`, and upstream reads one into a signed 64-bit `TimePoint`, so
`go wtime 4e18 winc 4e18` reaches the horizon below

```text
time + inc * (mtg - 1) - move_overhead * (2 + mtg)
```

with `mtg` at 50, and `4e18 * 49` is twenty times what an `i64` holds. Upstream's arithmetic
is undefined there; a release build of this port would WRAP and budget the move from a
negative horizon, so what a user sees is a move played instantly rather than a crash, and the
gate profile's overflow checks turn the same line into a panic. The clamp is 1e12 ms —
thirty-one years, far above any real control and far below where the horizon, the `nodestime`
conversion at up to 10000 nodes per millisecond and the `Move Overhead` product can leave the
type. `../zfish` bounds the same input at the same value, so the two ports agree on what a
clock is.

It is **symmetric**, and that is not tidiness: a negative clock is a real state — a GUI whose
engine has overstepped sends one, and `parse_limits` reads it as one millisecond, as upstream
does — so folding it to zero would take the unmanaged path and search on. The horizon itself
saturates as well, so no CALLER can panic the engine and not merely no UCI line; saturating is
identical to `+` and `*` for every value in range, so no gated number moves.

**`mtg` is the term that is widened rather than bounded.** The two horizon products form `mtg -
1` and `2 + mtg` at `i64`, after the conversion rather than before it at `i32`, where both
edges of the type are reachable from one `go` line: `movestogo` arrives unbounded and upstream
accepts a negative one. The sub-second taper cannot reach them — it casts `scaled_time * 0.05`
to `i32`, and `scaled_time` is floored at one first. Forming both terms at `i64` is free — the
conversion happens either way — and exactly equal for every `i32`, which is why `movestogo` is
NOT clamped at the parser the way the clock and the mate count are: there is no arithmetic left
with no room for it, and a clamp would change what `go movestogo -5` searches, which upstream
defines and plays at depth 1.

**`mate` IS clamped at the parser**, at `Limits::MAX_MATE` = `i32::MAX / 2`, because there the
arithmetic is the stop condition itself: `go mate N` stops when
`VALUE_MATE - |score| <= 2 * N`, so the DOUBLE is what has to fit. Upstream's `2 * 2147483647`
wraps to `-2`, the condition can then never hold, and the search runs on past a mate it
already has. The clamp keeps the sign for `clamp_clock`'s reason — `2 * i32::MIN` leaves the
type as surely — and folding a negative count to zero would be the larger change, since zero
is how the field spells ABSENT. The comparison saturates behind it as well.

## `skill.rs` — playing below full strength

A weakened engine must not simply search less deeply. That produces an opponent which
blunders at random, which is no easier to plan against and no more fun to play. Upstream
searches at FULL strength, keeps four principal variations behind the GUI's back, and picks
among them with a bias that widens as the level drops — so every move it plays is one it
genuinely considered.

`UCI_Elo` wins over `Skill Level` when `UCI_LimitStrength` is set, because a GUI asking for
a rating has asked the more specific question. The polynomial mapping one to the other is a
fit against real games, so the ratings mean ratings rather than being a scale of the
engine's own invention.

The pick happens ONCE, at a depth set by the level, and later iterations do not revise it.
That is what keeps a weak level weak when it has time to spare. The thread vote is also
skipped while a handicap is active: it has chosen a weaker move on purpose, and a vote
would put the best one back.

Its generator is seeded from the clock — the one place in this engine where
reproducibility is the wrong property, because two games at the same level should not
follow the same script.

## `score.rs` — what a score means

The search works in units whose scale is a property of the network. Reporting them raw
would make `cp 200` mean something different after every net change, so the reported
centipawn is defined through a logistic fitted to real results, whose parameters depend on
the material left on the board. The same evaluation therefore reports lower in an endgame,
where there is less left to convert it with. `UCI_ShowWDL` reads the same model.

Three kinds of score stay distinct rather than being flattened into one number: a **mate**
is a distance, a **tablebase verdict** is a fact reported at a fixed magnitude above any
evaluation and below any mate, and everything else is an estimate. Only the estimate goes
through the model.

## `worker.rs` — the search

A `SearchWorker` owns its position, its histories and its stack. The only things it shares
are the transposition table and the stop/counter signals, both atomic.

`node::<N>` is generic over a `NodeKind` type — `Root`, `Pv` or `NonPv`, in `board/types.rs`
— rather than taking a runtime flag, so the optimiser drops the PV-only bookkeeping from the
zero-window instantiation, which is the overwhelming majority of nodes.

The pruning set, in the order the node applies it:

1. **Draw and ply-ceiling checks**, then **mate-distance pruning**.
2. **Transposition cutoff** — a stored score searched at least as deep, whose bound is on
   the right side of the window.
3. **Razoring** — at an **all-node**, so far below alpha that the quiescence value is
   returned in place of the search. It is a fail-low cutoff, which is why it sits at the
   node type a fail low is expected of, the way null-move pruning sits at cut-nodes.
4. **Reverse futility** — already so far above beta that giving away material could not
   bring it below.
5. **Null-move pruning** — skipped when the side to move has no piece but pawns, where
   zugzwang makes "pass" a genuinely good option and the assumption fails.
6. **Internal iterative reduction** — a PV or cut node with no transposition move has no
   ordering to work with.
7. **ProbCut**, then the small ProbCut — a capture that beats a raised beta on a shallow
   search, or a stored lower bound far above beta, prunes the node.
8. Per move: **late move pruning**, **futility** and **SEE pruning** for quiets and
   captures, then **singular extensions** and multi-cut.
9. **Late move reductions**, with a re-search at full depth when the reduced search beats
   alpha.

**A mate hunt changes six of them.** `seek_mate` is one predicate asked of the ROOT — the root
move being searched brings a score past `750 + 220000 / d²` (`seek_mate_threshold`) at
iteration depth `d`, so the search is chasing a mate rather than an advantage — and every node
under that root window reads the same answer. At a tablebase root the tablebase score alone
decides it: a decisive one hunts from the first iteration, as upstream's does (bd7666cf4,
99b07a083). The bar is a curve rather than a step so that a root score stalling just below it
is still crossed a few iterations later. It is asked once per root window, of the score the
move brings into it, and held through every re-search of that window, as upstream holds it
(513ce0752). While it holds, razoring and the small ProbCut stand down, reverse futility prunes
only below depth 6 instead of below 19, the singular extension stands down entirely, the null
move is searched at half its reduction, and a late move is reduced a quarter less when it
checks and a quarter more when it does not. Every reader exists so the tree collapses onto
forcing lines instead of re-proving the moves around them; upstream states that the trigger's
constants are not a tuning knob for playing strength, and they are its.

The static evaluation is **corrected** before any of it: five terms record how far the
evaluation of positions like this one has historically been from what the search found, and the
node starts from the corrected value. Four are keyed by a summary of the position — the pawn
structure (judged apart with and without a queen on the board), the minor-piece configuration,
and each side's non-pawn material. The fifth is keyed by the moves that led here — three of
them, at two, four and six plies back, each weighted separately — and where there is no
previous move to key on it falls back to a large constant rather than to zero: that constant is
what the sum looks like when the other four have nothing to say.

The search **never prints**. It reports through the `InfoSink` trait, which the shell
implements as UCI `info` lines and a test implements as a no-op. That is what keeps the
engine crate free of the transport.

Three things are reported: a completed iteration (`depth_finished`), a root with no legal
moves (`no_moves`), and **the root move now being searched** (`current_move`). Upstream
reaches its reporter from inside the node body through `main_manager()->updates`, a global;
safe Rust has none, so the reporter has to travel down the recursion. No gate sees the
`info depth N currmove X currmovenumber M` line: it is printed only past `NODES_LIMIT_OUTPUT`
nodes, which no golden, fixture or bench reaches, so the unit tests beside
`the_root_announces_each_move_past_the_output_threshold` in `worker.rs` are what hold it.

**How it travels is a measurement, not a taste.** Upstream's announcement sits under
`if (rootNode && ...)`, and `rootNode` is a template constant — so the block, the global it
names and the cost of reaching it are all deleted from every instantiation but the root's.
Carrying a live pointer down rfish's recursion instead is not free, and `perf-budget` at
avx2 priced two ways of doing it against a `bench` the change cannot move by a single node —
on the tree of a5b4ace, so the totals are that tree's and only the deltas carry over:

| how the reporter reaches the root | instructions | delta |
|---|---|---|
| a `SearchCtx { tt, sink }` replacing the table parameter | 1,506,248,448 | +0.0281% |
| the same, with the table hoisted into a local | 1,506,439,589 | +0.0408% |
| `N::Announcer`: the sink at `Root`, `()` everywhere else | 1,505,856,945 | **+0.0021%** |

The tolerance is 0.005%, so the first two are gates-red and the third is not. `N::Announcer`,
the associated type of the `Announces` trait, sits beside `NodeKind::Quiescent`, and its
zero-sized arm is the whole point: Rust passes no register and no stack slot for `()`, and
`Announce for ()` is an empty body, so a non-root node emits no code for the announcement at
all. It is a second trait rather than a field on `NodeKind` because `NodeKind` lives in the
board zone and the sink lives in the search zone — the search may name the board's types, and
not the reverse.

Hoisting the table into a local measuring **worse** than reading it through the context is
worth keeping in mind before the next such reformulation: it is the same shape as the
`--profile profiling` trap, an argument about loads that the instrument did not agree with.

`qsearch` takes the table alone and no announcer. Quiescence has no root, so there is
nothing there to announce.

`check_time` runs on a countdown rather than every node: reading a clock is a syscall on
some platforms, and at a few million nodes per second the granularity is well under a
millisecond either way. Under a node limit the countdown shortens, so the limit is honoured
to a fraction of a per cent rather than to the countdown's length. Do not confuse it with
the counter publication in `do_move`, which is on a cadence of its own.

## Singular extensions, and the two bugs they introduced

If the transposition move is much better than every alternative, the node hinges on it and
it is searched deeper. "Much better" is measured by re-searching the node with that move
**excluded**, at half depth and a zero window. Three outcomes:

- everything else falls short → **extend** by one to three plies, by how far it falls short;
- the node still fails high without it → **multi-cut**: more than one move works, so the
  whole subtree can be skipped;
- neither, at a node expected to fail high → **reduce** the move in favour of the others.

### What the two paths that do NOT extend leave behind

**Multi-cut also feeds the correction history.** The excluded-move search returning above
beta says the static evaluation was low, and outside check that difference is recorded the
way a completed search records one. Two details are upstream's and are load-bearing: the
bonus is a flat fraction of how far the search beat the evaluation, with no depth in it
(upstream 49ea5ded3), and it is clamped to a quarter of `CORRECTION_LIMIT` at both ends
before a last scaling, so one multi-cut cannot move a table entry as far as a real search
would. `multicut_correction_bonus` is a free function precisely so a test can pin both
boundaries; a node count moves when any term changes but cannot say which one did.

**The reduction is a single -3**, whether the transposition move is expected to fail high
over beta or the node is merely a cut node.

Two invariants hold it up, and only running a search exercises either:

- **The extension must not clamp the child's depth UP.** `new_depth.clamp(1, depth)` makes a
  depth-1 node recurse into a depth-1 child forever: zero is what drops into quiescence, and
  clamping it away removes the search's base case. Every search test hangs on it.
- **The child's principal variation must be cleared before each move.** A child that ends in
  quiescence writes no PV, and without the clear the parent splices in the line a DIFFERENT
  sibling left behind — a reported PV whose moves are not legal from the root.

## What is not faithful yet

The pruning set, the constants and the reduction model are upstream's, and the bench
signature is upstream's own number rather than rfish's — see [CONTRIBUTING.md](../CONTRIBUTING.md),
"One number, and what a diff against it means". Every entry matches node for node, and so does
every `bestmove` and `ponder` move, which is what makes a diff a porting regression rather
than a tuning difference.

The time manager, the strength limiter and pondering are upstream's too: the clock model is
`timeman.cpp` line for line, `Skill` is upstream's, and `ponderhit` converts a ponder into a
real search while honouring a budget that ran out on the opponent's clock. None of them touch
the signature, because a fixed-depth bench never consults a clock. `tools/cases/timeman.uci` is
the golden that does: one search under `nodestime`, so the clock is a node count and its
stopping depth is deterministic, re-derived from upstream. It is the one case that sees a
best-move change counted twice — by the root search and again by the iteration — which
over-buys time on every unstable move and which no fixed-depth gate reaches.

**The histories are not shared between threads, and upstream's are.** Upstream's
`SharedHistories` (`history.h`) holds the continuation, pawn and correction histories once per
NUMA node, sized by that node's thread count and written by every thread on it; here each
`SearchWorker` owns all of them in its own `Histories`. One thread searches the same tables at
the same size, so the anchor and every single-threaded gate are blind to it. Unimplemented —
[multithreading.md](multithreading.md) carries what it costs.

## The gates

| gate | what it proves here | owned by |
|---|---|---|
| `repro-search` | what a COMPLETED search leaves for the next one: node counts repeat across `ucinewgame`, at twenty budgets | this page |
| `signature` | the search visits upstream's nodes over the bench list | [tooling-ci.md](tooling-ci.md) |
| `upstream-nodes` | the same, node for node, on positions no fixed list contains | [tooling-ci.md](tooling-ci.md) |
| `async-check` | an INTERRUPTED search still answers `stop`, `ponderhit` and `quit` | [shell.md](shell.md) |
| `golden` | `timeman.uci`: a time-managed search stops where upstream's does, under `nodestime` | [shell.md](shell.md) |
| `tsan` | a four-thread search does not race on the table or the counters | [tooling-ci.md](tooling-ci.md) |

### `repro-search` — what a COMPLETED search leaves for the next one

Node counts repeat across `ucinewgame`, at twenty budgets.

```sh
cargo xtask repro-search
```

**Every other value gate reads the FIRST answer the process gives.** `signature` runs one
bench, `perft` counts a tree, `golden` pins a transcript — none of them asks whether a search
left anything behind. This runs the same two positions twice in one process with a
`ucinewgame` between the rounds and requires the second round to reproduce the first node for
node, so anything the reset misses shows as a divergence: a history table, a stack entry, a
correction bank, a root-move field, a time-manager carry-over.

It is **upstream's own `tests/reprosearch.sh`**, and the budget progression is upstream's —
`100 * 3^i / 2^i` for i in 1..=20. The budgets are not
round numbers at any step on purpose: each one stops the search at a different point.

What it cannot see: whether those node counts are the RIGHT ones, which is `signature`'s
question, and what a second thread would do to them. It runs at the default thread count, and
a Lazy-SMP search is not node-reproducible — no gate can make it so.

Upstream's version drives the engine through `expect` and a pipeline, and relies on
`set -o pipefail` to notice a missing interpreter — without it `grep` matches nothing, `awk`
rejects nothing, and the script prints `reprosearch testing OK` having checked nothing at all.
This one drives the binary the way every other gate here does, so there is no interpreter to
be absent and no pipeline whose exit status belongs to its last stage — and a budget whose
script answers fewer than four searches is the failure it looks like rather than a vacuous
pass.

Seen to FAIL by mutation, and `negative-control` carries the row: with `ucinewgame` no longer
clearing the worker histories, 33 of 40 searches diverged and it named each one — output from
an earlier tree, whose counts move with the search; `cargo xtask negative-control repro-search`
re-derives it —

```text
differs 332525 nodes, `position startpos`: 332529 nodes before ucinewgame, 332595 after
repro-search: 7 of 40 searches reproduced across ucinewgame
```

The seven that still reproduce are the smallest budgets, where the histories have barely
moved — which is the honest shape of the result rather than a weakness in the row.
