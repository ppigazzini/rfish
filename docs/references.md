# References

What this port is checked against. A claim in these docs is expected to be traceable to
something here or to the live tree.

## Upstream

- **Stockfish** — <https://github.com/official-stockfish/Stockfish>. The golden. The commit
  rfish targets is pinned in `tools/upstream/UPSTREAM_BASE`; read it there, never from
  prose. **The clone's checked-out branch is not the golden and does not have to be.** Every
  differential gate extracts the pinned commit with `git archive`, which reads the object
  store and touches neither that repository's working tree nor its index — so `../Stockfish`
  can sit on `refish` or on any other branch while the oracle still answers about the pin.
  `sync-status` is the exception: it compares the checkout's `HEAD` with the pin, so a branch
  that does not contain the pin is red there, and one that does lists its own commits as the
  upstream worklist.
- **The Stockfish wiki** — <https://official-stockfish.github.io/docs/stockfish-wiki/Home.html>.
  Authoritative for UCI option semantics, `bench` conventions and the NNUE file format.
- **Stockfish 19** — <https://stockfishchess.org/blog/2026/stockfish-19/>. The release where
  the pawn-pair features arrived and the secondary net went;
  [engine-eval.md](engine-eval.md) describes the network at the pin.
- **Fishtest** — <https://tests.stockfishchess.org>. Where a strength claim is settled, and
  where the networks are published.

## The sibling ports

Two complete, bit-exact ports of the same engine, and the source of most of the process
rules in [AGENTS.md](../AGENTS.md) and [CONTRIBUTING.md](../CONTRIBUTING.md):

- **zfish** (`../zfish`) — a pure-Zig port.
- **mcfish** (`../mcfish`) — a C23 port.

Both made the design decisions C++ templates, RAII and operator overloading force a port to
re-make, and both are proven against upstream. Where a structural question has an obvious
answer in one of them, that answer is worth reading before inventing another.

They are **not** goldens. The differential reference is always upstream.

A third sibling is not a port at all:

- **refish** (`../Stockfish`, branch `refish`) — a refactoring branch of upstream's own C++,
  with a working-notes area carrying a twenty-defect register of bugs found in upstream
  `master`, a speedup log and an issue list. It is the only sibling whose findings are about
  the GOLDEN rather than about a port, so a defect it records is one rfish may have inherited
  by being faithful — which is a different question from the one the two ports answer, and it
  is why its register is swept entry by entry rather than skimmed for ideas.

### How to sweep them

**A sibling's refactor is a hypothesis about what this tree never wired up** — ask what it
implies about rfish's *use* of the same thing, not only whether the same duplication is
here. The 2026-08-06 sweep took `mcfish b2bf3934` and `zfish b3f08c4d`, which each gave the
`currmove` node threshold one owner after finding it declared twice. rfish already had one
owner and all three of upstream's call sites, so on the sibling's own terms there was
nothing to take. The site that announces the move called nothing at all, and the whole
`info depth N currmove X currmovenumber M` line was missing from the port.

**A measurement does not transfer, in either direction.** What a sibling's language pays for
a construct says nothing about what Rust pays. Take the idea, then price it here — the same
sweep priced three ways of routing that reporter and two of them were gates-red.

**A sibling's GATE is a hypothesis about what this tree does not INSTRUMENT**, which is a
different question from whether the same defect is here. Both siblings independently built a
gate diffing the root `currmove` line against the oracle, and rfish already printed that line
and had fixed the bug they were gating — so on the subject line there was nothing to take.
Asking the gate's question instead pointed at `async-check`: it drove `quit` into a search
already running and never drove the shape every gate, harness and piping GUI actually uses,
where the whole script arrives in one buffer. rfish hung on that input, exit 124, while both
siblings exited 0. **The instrument is the finding more often than the code is.**

**Probe against this tree, not against the subject line.** The commits worth recording are
as often the ones NOT taken, with the reason, so the next sweep does not re-open them. From
the 2026-08-08 window (`mcfish 83e680e7..450d5afd`, `zfish ef1f5ad0..1b906a9f`):

| probed | verdict |
|---|---|
| `mcfish 402ed706`, comments naming files that no longer exist | **nothing here.** No comment names an absent `crates/**.rs`, and every upstream `*.cpp`/`*.h` cited in one exists at the pin |
| `mcfish 0b3114cb`, includes a file already had | **no analogue.** Rust has no include graph to duplicate; a redundant `use` is a compiler warning `clippy` already refuses |
| `mcfish fd85937e`, a `gives_check` argument `do_move` trusts | **no analogue.** rfish's prober calls `do_move`, which computes the checkers itself; `do_move_checked` is a separate entry point the tablebase path never takes, so there is no contract to pass `false` to |
| `mcfish 3da33ef6`, a gap list describing shipped subsystems | **already current here.** Every one of rfish's "What is not here" sections names what has come OFF the list as well as what is on it |
| `zfish 4321a8bf`, docs-lint permitting a pinned anchor | **already here.** `docs-lint` refuses the live anchor wherever it is quoted, which is the shape that commit moves to; a stale one passes, since `quoted_signature` in `gates.rs` matches only the current value |
| `zfish 99988f8e`, a module no page names | **taken** — the sweep found `debug_log` |
| `zfish 1b906a9f` / `mcfish 450d5afd`, a commit-format section | **already here.** All three sets had the same hole — a writing page deferring to the commit message twice without saying what one looks like — and all three closed it in this window |

**A sibling's DEFECT REGISTER is swept per SITE, not per entry.** The 2026-08-15 sweep of
`../Stockfish`'s `refish` branch — 199 commits, its twenty-defect register, its speedup log
and its issue list — reported "all twenty closed or not applicable here" and was wrong twice,
in the same shape both times: **the class was closed at the site the register names and open
at a second site in another zone.** The clock overflow was filed under the `speedtest` entry,
whose arithmetic rfish already saturated, so the clock itself was never tried — and it
panicked on the first attempt. The net-block length was filed under `read_header`, which rfish
bounds at `1 << 16`, while the LEB128 block header one function away believed a raw `u32` and
would reserve four gibibytes. Read a register entry as naming a CLASS and a place it was
found, then grep the class.

| probed | verdict |
|---|---|
| the twenty-defect register, entries 3, 4, 11, 15 | **nothing here.** `setoption`/`export_net` during `go infinite` exit 0 with one bestmove, a 12-byte net is refused, `speedtest` already saturated |
| entries 5, 8, 9, 16–20, the tablebase parser | **nothing here**, and measured rather than read: eight of the register's fixtures were rebuilt from its own byte lists against the identical 3-man corpus and all eight exit 0 with a legal bestmove |
| entry 12 `hash_bytes`, entry 7 `shm`, entries 1/2/10 | **no analogue.** rfish reads `u8`, has no shared memory, and cannot read uninitialised memory or write to a failed allocation |
| entry 13, `nodestime` making `movetime` mean nodes | **deliberately not taken.** `TimeManagement::init` in `timeman.rs` reproduces upstream's unit crossing under a comment saying so; the goldens depend on it |
| entry 14, every worker clearing the shared continuation history | **no analogue.** `Histories` is per-worker here, which sync commit `6f5e223` records as a standing divergence |
| entry 6, a mismatched-colour clock | **open, and a behaviour question rather than a defect.** Upstream searches unbounded off indeterminate memory; rfish is defined-but-different and returns at once. There is no correct answer to be bit-exact to |
| its LATENT row on `syzygy_extend_pv` | **taken.** It could not reproduce it for want of tablebases; `tb-fetch` installs a 3-man set here, `timed_out` is dead without a clock and the draw guard is dead under `Syzygy50MoveRule false`, so mate was the only exit until upstream `5898814ff` ended a line whose best move only draws |
| `f3057516` fill a history bank by the run, `P1` an atomic forbidding a bulk fill | **already done.** The innermost `fill` is a wide store and carries a comment saying why; rfish's histories are plain `i16`, so P1's prohibition does not exist |
| `b43a60c9` / `E10`, clang vectorising move scoring into gathers | **does not reproduce.** 15 `vpgather` at `avx512icl`, all in `TableRegistry::file_counts` and `Skill::pick_best`; none on a per-node path. `../zfish` censused 272 and reached the same verdict |
| `006eb707` / `E12`, `putPiece` as a template parameter | **already done.** `update_piece_threats` is `#[inline(always)]` with no surviving symbol, so refish's own tell — the callee is still a real symbol — fails here |
| `P4`, an `int` index forcing a sign extension per use | **not attempted**, on the rule refish declines it by and this tree shares: a type is free while a value is carried and costs where many are live in one large function |
| its whole rig-hardening series — `2fc949a3`, `b94001a3`, `2e8d17f7`, `86f63764`, `1ae7a170`, `a115486e`, `34c265b7` | **already stronger here.** `compared_something` is applied across the suite, a blank golden is refused in BOTH modes, a tier that fails to build propagates, and the deadline polls `try_wait` with the reader on its own thread |
| `15f06b6a` + `c57c57b5`, the tablebase decode's length walk and per-length tables | ~~**real, and unmeasurable here.**~~ **RETRACTED 2026-08-18, and `15f06b6a` is TAKEN.** The verdict was true of the INSTRUMENT and false of the finding: `decompress` reads 8.8M Ir on a workload that barely probes, and on one built to probe the same walk is **1,648,117,166 Ir, 15.9%** of it. Replacing it with a verified bucket table is −12.05% at avx2 and −10.03% at sse41, +0.0000% on the bench axis. `c57c57b5` remains open. **A "too small to measure" verdict is a claim about the instrument, and this file now carries the rule: build the axis before filing one** |
| `90d8dcb9`, decoding a weight from an eight-byte window | **REFUTED by measurement, twice.** See [idiomatic-rust.md](idiomatic-rust.md) §11 |
| its `malformed.sh` fixture set, as a deterministic test here | **built, and DROPPED.** It passed and could not be made to fail: five mutations, including removing a bounded read outright, all stayed green, because rfish refuses those files structurally a layer or two before the bounds they target. A test with no detection power is the defect the meta-gates exist to refuse. `../zfish` derived its fixture offsets from its own loader instead, which is the part worth retrying |
| `d4324d9e` + `f1318daa` codegen equivalence, `9c26b4d6` a budget with no stored golden | **taken**, as `codegen-equiv` and `budget-ab` — see [tooling-ci.md](tooling-ci.md) |
| `perfbudget.sh --syzygy` and `perfcounters.sh --syzygy`, the register's gap that no cost gate can run a probing workload | **taken on BOTH halves**, and it is the entry that retired the row above. `bench` sets no `SyzygyPath` — its default is empty in `options.rs` — so no table loads, the bench list's three-man stalemate included, and the decoder, the index arithmetic and the parser sat outside every cost gate here. `#[inline(never)]` on the decoder read +0.90% on the new axis, +0.0000% on the bench one and was invisible to `signature`, at the `5062aee51` pin (`8eb7d12`) — two gates green and one red on the same tree |

**A register swept once is not a register swept.** The 2026-08-15 sweep read `refish`'s
twenty-defect register — its FIRST campaign. A second campaign of fourteen was landed in the
twelve commits after it, and eighty commits arrived in the three days that followed, so the
2026-08-18 sweep found six live defects in a tree the previous one had reported clean. Five of
the six are in the second campaign; the sixth is not in any register, because it is a
divergence from the GOLDEN that only appeared when upstream's own text was read beside the
sibling's fix. **Read the sibling's fix, then read what it is a fix TO** — the omission was in
the four lines above the line refish changed.

| probed, campaign 2 (entries 21–34) | verdict |
|---|---|
| `69c52a88` / entry 21, castling legality gated on the `UCI_Chess960` option | **taken.** Live here in the same shape, and `go perft 1` on `4k3/8/8/8/8/8/8/qR2K3 w Q` generated `e1c1` — nine moves where there are eight. See [engine-board.md](engine-board.md) |
| `64e65bee` / entry 32, a duplicate castling right leaving a stale mask | **taken.** Live here; `w AB` then `a1a2` destroyed the right the b1 rook owns |
| `6a9dd5c7` / entry 31, `movestogo` and `mate` reaching arithmetic with no room | **taken, and SPLIT.** `mate` is bounded at the parser because the stop condition doubles it; `movestogo` is not, because widening the horizon's subtraction to `i64` is free, exact and keeps upstream's behaviour. Their fix bounds the count and leaves the CAST that produces the same `mtg` from a negative clock — an arm live on both trees, and found here rather than read |
| entry 27, the continuation-history bonus overflowing `int` | **taken, and it is the case where the port pays LESS than the branch.** Six exact repairs each cost them ~0.08%, because the UB is load-bearing for the codegen — see [engine-search.md](engine-search.md). Rust grants no such licence, so spelling the wrap is byte-identical codegen |
| `07b8535a` / entry 24, `root_probe_wdl` ignoring `Syzygy50MoveRule` | **taken later, through upstream, and it found something larger.** Upstream's own line — `if (pos.is_draw(1))` — was MISSING here altogether, so the fidelity gap was the whole test rather than the flag on it. Restored in upstream's exact form; their correction of the flag was an improvement on the golden, so it waited until upstream made the same one (`5898814ff`) and came in with that sync |
| `9b163d49` / entry 23, a failed net load half-overwriting the live network | **no analogue.** `Network::load` returns a whole `Network` or an error, so there is no live object to read into and nothing to half-overwrite |
| `96697e8a` / entry 29, a mis-sized table ending the process | **no analogue.** Nothing here maps a table or exits on one: `TbTable::new` returns an `Option` and every read is bounds-checked, so a truncated file is refused structurally |
| `9aa8e560` / entry 34, DTZ files counted before the WDL gate | **already correct by construction.** `add` returns before it looks at the `.rtbz` when the `.rtbw` does not open, so the DTZ count is behind the gate already |
| `6ba0a756` / entry 33, a numa policy that does not parse whole | **divergent, and neither theirs nor upstream's.** `str_to_size_t` accepts `0,1 2,3` as `{0,1,3}`; this port's `parse::<usize>()` refuses the piece and yields `{0,3}`; refish refuses the string. Left alone: it is a third answer on an input no operator sends, and changing it is a behaviour choice rather than a defect fix |
| `060b4146` / entry 26, an unbounded cpu index, and `6d08acbf` / entry 28, an unbindable policy | **no analogue**, as the 2026-08-15 sweep found for the same class: there is no `CPU_ALLOC` here, the total is bounded, and there is no pinning to fail |
| `46944a92` / entry 30, `std::exit` under a live tablebase probe | **no analogue.** Nothing unmaps a table, and the one `exit` on the shell's failure path is not reachable with workers inside a probe |
| entry 22, a crafted LEB128 header hanging the loader | **already closed** at `3bbb788`, by the 2026-08-15 sweep's own second look |
| `d657cfae`, gating the startup the budget only printed | **taken** — see [tooling-ci.md](tooling-ci.md). It closes a hole AGENTS.md carried as a trap row telling the reader to measure it by hand |
| `9b6ebbab` a liveness gate, `ccdd41c1` thread scaling, `e5476414` shellcheck, `662c6675`/`3bb90d38` CI pins and citations, `5c00ff7d`/`6b36496a` include and friend direction | **not taken.** The first two are wall-clock instruments this repository already refuses to put in `parity`; the rest are C++-tree properties — an include graph, a `friend`, a bash suite — that `cargo` and `clippy` make unrepresentable here, and `sync-status` already answers the citation question for the one SHA that matters |

**A sibling's GATE SUITE is swept the same way, and the useful half is the gate with no
analogue rather than the gate that is better.** The 2026-08-18 sweep mapped all 28 of refish's
shell gates, 7 Python harnesses and 5 C++ harnesses against this tree's `xtask` steps.

| probed, the gate suite | verdict |
|---|---|
| `reprosearch.sh` | **taken**, as `repro-search` — and it is UPSTREAM's own test, which this port had never ported. It asks the one question no gate here asked: what a COMPLETED search leaves for the next one. See [tooling-ci.md](tooling-ci.md) |
| `perfbudget.sh`'s startup tolerance | **taken** at the previous sweep, and its first run found 28.7M — see the slider-ray commit |
| `actionpins.sh`, an action pin that has gone stale | **taken as the workflow lockfile instead.** Every action in the workflows here runs the commit `.github/workflows/actions.lock` names for its tag, and the `actions-lock` job asks GitHub whether each tag still names that commit with `gh actions-lock --verify` — the question the gate answers, asked by GitHub's own checker, so no rate-limit handling of ours stands between it and a verdict |
| `devcite.sh`, every cited SHA is an ANCESTOR of HEAD | **not taken, and the reason is that the shape does not transfer.** **Almost every SHA cited across `docs/` and `AGENTS.md` is a SIBLING commit** — `../Stockfish`, `../zfish`, `../mcfish` — which resolves in another clone or in none. A reachability test against THIS repository would report each of them as a finding that is not a defect, and a test against the sibling would skip whenever the sibling is absent, which is every CI run. What transfers is refish's own conclusion rather than its gate: **the durable form is a subject beside every SHA**, because the subject survives a rebase and is greppable. The pages here already write citations that way in the register above |
| `zones.sh`, `depcheck.sh`, `linkcheck.sh`, `iwyu.sh`, `buildcoverage.sh` | **four have no analogue and the fifth is TAKEN.** Four police an include graph and a build list; Rust has neither, a module absent from `mod.rs` does not compile, and the crate split makes `engine -> shell` unrepresentable. The part that IS representable — layering WITHIN the engine crate — was named as this row's residue on 2026-08-18 and gated the same day as `zone-check`, against a baseline that expires in both directions. **Its first run found a fourth crossing edge the architecture page did not carry**, on the page that says in as many words that nothing would notice one |
| `shellcheck.sh` | **no analogue.** The gates here are Rust, so `clippy` in `parity` is the same lane and a broken gate fails to COMPILE |
| `optiondefaults.sh` | **already stronger here.** The `uci` handshake golden pins every option's name, order, type, default and range byte for byte, where refish's gate compares a list |
| `textequal.sh` | **already stronger here.** It compares the binary's text for a pure-motion claim; `codegen-equiv` compares the disassembly symbol by symbol and names which symbol moved |
| `liveness.sh` | **mostly covered.** `async-check` already drives `stop`, `ponderhit` and `quit` into a RUNNING search and asserts the engine answers afterwards. What refish's version adds is a deadline on the answer, which `async-check` already carries at 30s |
| `instrumented.py`, `match.sh`, `npsab.sh`, `npsthreads.sh`, `perfcounters.sh`, `perfdecomp.sh` | **covered or deliberately absent.** `tsan` and `fuzz` cover the sanitizer half; `perf` and `counters` cover the differential and the cache/branch axes; `match.sh` needs cutechess and a games budget this repository does not spend |
| `malformed.sh`, `leb128.sh` | **built and DROPPED** at the 2026-08-15 sweep, with the reason recorded above: the fixtures could not be made to fail here |

**The 2026-09-13 sweep took `refish f807db0f2..45b8805e0` — 46 commits, nineteen of them
`perf(engine)` — and its boundary had to be RE-DERIVED, because refish rebased.** The commit
the previous sweep stopped at is no longer an ancestor of the branch; `37b74804` still resolves
in the object store and `git merge-base --is-ancestor` says plainly that it is off the branch.
The window was recovered by SUBJECT, which is the rule this page already gives for citations:
the same commit is `f807db0f2` after the rebase. **A sibling SHA is a handle on a branch that
gets rewritten; the subject is what survives.**

Three candidates were taken, one was refuted by measurement, and the refuted one is the
interesting result. Every cell is `budget-ab` at 109,269 nodes on both sides, bit-exact, both
tiers:

| probed, the perf window | verdict |
|---|---|
| `0c1a0f2d6`, shifting the eight stats divisions whose dividend cannot be negative | **TAKEN.** avx2 −0.0149%, sse41 −0.0119%. The same eight sites, the same proofs, and the same function. `cmovns` over the whole binary 126 → 110. The rewrite is NOT mechanical: `>>` binds looser than `+` where `/` binds tighter, so one site silently became `873 * pv >> (7 + hist)` and `signature` went red against an anchor that had not moved. `clippy::precedence` names every one of them and is the gate that owns the class |
| `f529375bd`, the quiet move-count threshold | **TAKEN ON HALF, and the other half REFUTED.** Spelling `(3 + depth * depth) / (2 - improving)` as upstream's shift is −0.0226% avx2 and −0.0367% sse41 — larger here than there, because this port wrote a division by a VALUE and neither compiler can reduce that. refish also HOLDS the value across the move loop and recomputes it at the same two sites that move `depth`; that half is avx2 **+0.0111%** against sse41 −0.0312%, and worse than the shift alone on both. gcc rebuilt the expression from memory and LLVM did not, so what the hoist saves in arithmetic it pays back in a register live across the whole move loop |
| `264952f88`, bounding the good-quiet walk by depth rather than by the product | **TAKEN, and the largest of the three.** avx2 −0.0308%, sse41 −0.0238%. Worth more here than there: `quiet_sort_limit` SATURATES — `depth` is a caller's value — so the comparison cost an overflow check on top of refish's `imul`, and the derived bound needs neither. The test that decides the stage now proves the replacement over every depth at which the product can be formed |
| `b896b0292`, scanning the quiet sort's limit four moves at a time | **REFUTED by measurement, on both axes.** avx2 **+0.0885%**, sse41 **+0.1145%**, and the mispredicts it targets did not fall either: `init_quiets` went 311,230 → 323,996 and the program total rose. **refish gets its block for free and this port cannot.** `ExtMove` is eight bytes with `value` in the upper half, so one 256-bit load holds four of them and a mask drops the halves; `ScoredMove` has no guaranteed layout and safe Rust has no slice reinterpretation, so the vector must be BUILT from four scalar score loads. The gather costs more than the branch it removes. See [idiomatic-rust.md](idiomatic-rust.md) §17 |
| `949c8eebb`, picking both threat lists by index rather than by branch | **open: the site is `threat_delta`, not `collect_diff`.** `append_changed_indices_both` chooses between a removed and an added list twice a trip; `threat_delta` in `features.rs` makes the same choice once per record per perspective, `if dt.is_add()`, on the incremental path. `collect_diff` serves only a refresh, where it marks the old set in a bitset and has no list choice. Not built here. The technique — a flag as an index rather than as a branch — is not free in safe Rust, because a branchless push needs a cursor into a pre-sized buffer rather than `Vec::push` |
| `3be968e97`, removing castling's rook before its king | **open: the shape is here.** It removes 5,132 CANCELLING threat pairs a bench, which exist because refish emits a per-move delta list. So does this port: the incremental path folds `threat_delta`'s rows from the `DirtyThreat` list `do_move_recording` writes, its castling arm removes the king before the rook as upstream's does, and a pair that cancels reaches the fold as two rows — `threat_delta`'s doc comment says so rather than netting them. Only a refresh diffs recomputed sets in `collect_diff`'s bitset. Not built or measured here |
| `c890a5659`, generating the picker's moves into its own slots | **already done by construction.** `MovePicker::generate` writes straight into the worker's `MoveBuf`; there is no `MoveList` to copy out of, and §9 of [idiomatic-rust.md](idiomatic-rust.md) records why the buffer is owned by the worker |
| `9c853540b`, bounding the conthist bonus so the clamp folds away | **answered differently, and already landed.** Upstream 47be34c5 put the same six clamps on the hot path here; 43abba8 tables `weight * multiplier` instead, and b0e0875 prices it. refish's answer needs a `u16` table to bound the product and a branch to prove the bonus small |
| `3bb0d5a33`, `c9adca61e`, `d043c9be3`, `055e137e8` | **no analogue.** Three name frames Ubuntu's gcc guards with `-fstack-protector-strong`, which rustc does not enable and which refish's own clang binary carries none of; the fourth keeps a 2296-byte `MovePicker` off gcc's SLP vectoriser, which raises a stack object's alignment to 32 whatever the source says |
| `2226fd0fa`, `d7162e2a4`, `faa89a353`, `56d90a5d4`, `ae8da3b9a`, `1a9a7a785` | **no analogue as written.** Intrinsic folds in the nnz bitset, a trip count gcc takes and clang does not, gcc coalescing an accumulator with its output, gcc rolling a two-trip loop, gcc's final-value pass rebuilding a pointer from a popcount, and eight out-of-line copies of a function gcc declined to inline |
| `5e97aa312`, aligning `do_move`'s ply pair out of a forwarding stall | **not measurable on the axes here.** It is a store-to-load forwarding stall — a LATENCY win, and an instruction count cannot see one |

**Two entries were closed by MEASURING here rather than by reading the sibling's body**, which
is the debt a sweep incurs whenever it classifies from prose:

| closed afterwards | how |
|---|---|
| `1a9a7a785`, eight out-of-line copies of the dual-magic lane gcc declined to inline | **confirmed absent, from the binary.** The question the commit asks is compiler-independent — does the most-read function in the engine survive as a call? — and only its ANSWER is gcc's. This binary carries no out-of-line slider-lookup symbol at all; the only `attacks` symbol left is `SliderTables::build`, which runs once at startup. Checked rather than assumed |
| `b896b0292` pointing at the quiet sort, and the sort's OTHER branch | **the sibling's site is not this port's hot one, and neither is takeable.** The ladder carries 156,935 mispredicts against the limit test's 101,478. Both shapes of the replacement are refuted and together they say where the branch actually is — see [idiomatic-rust.md](idiomatic-rust.md) §17 |

### What the cache and branch axis says about this port

The sweep's largest finding is not in the sibling's code. `counters` at avx2 on the 2026-09-13
tree, both sides on `nn-134a887f4c8f`, startup subtracted, 109,269 nodes:

| | rfish | upstream | ratio |
|---|---|---|---|
| conditional branches | 106,097,082 | 129,058,644 | **0.822** |
| conditional mispredicts | 7,162,129 | 4,507,202 | **1.589** |
| D1 read misses | 43,213,035 | 45,004,108 | 0.960 |
| L1 icache misses | 5,121,869 | 5,076,043 | 1.009 |

**That tree executed 18% FEWER conditional branches than upstream and mispredicted 59% more of
them.** Cache was at parity or better on both levels, so the gap was prediction and not
locality — which is why the sibling's branch-shaped commits are the right family to mine here,
and why an instruction count alone would have said the opposite. The net, the search and the
NNUE code have all moved under these figures; `cargo xtask counters --tier avx2` is the current
table.

Where those mispredicts were, by symbol, from `--branch-sim=yes` over `bench 16 1 8`:
`leb128_i16_groups` carried **57.7%** of every mispredict the process paid, all of them at
STARTUP, decoding that net's LEB128 weight blocks. The default net's file is plain
little-endian (`FeatureTransformer::read` in `transformer.rs`, upstream `5c4cef0bf`), so that
decoder and its share have no counterpart in the binary at HEAD. The search-side mispredicts
sat in `transform`, `propagate`, `node`, `init_quiets` and `do_move_recording`'s threat walk,
in that order.

**A window that is almost all perf commits is swept by MEASURING, and the tier split is the
instrument.** The 2026-08-29 sweep took `refish b10fcef5..37b74804` — 30 commits, seventeen of
them `perf(engine)`. The compiler-guard rule from the previous sweep could not screen them:
refish now reports gcc AND clang on every performance claim by its own docs rule, so naming a
compiler no longer distinguishes a guard from a measurement, and the bodies have to be read.

Three candidates were built. **Two moved avx2 and sse41 in OPPOSITE directions**, which is
code layout rather than work removed, and either tier alone would have read as a verdict.

| probed, the perf window | verdict |
|---|---|
| `8bc5caa2`, the halfka fold peeled to the one or two rows a ply can carry | **taken in a stronger form.** The peel asks once a tile whether the second row is there; upstream's `428d7c76b` gives each pair of counts its own body and asks once a call — see [engine-eval.md](engine-eval.md) |
| `fe3490cc`, the weight ROW offset carried instead of the feature number | **built and refused.** avx2 +0.1098%, sse41 −0.1745%. The scale moved into `KaIndex` so the six tile subscripts index directly and the PSQT head shifts back down; bit-exact, and the same split as the peel on the same kernel. `TpIndex` cannot take it either way — `collect_diff` marks threat features in a bitset sized by their dimension count, and scaling the index scales that bitset with it |
| `56c6bfdd`, a conthist counter read once and scaled by one multiply | **TAKEN, on the half that transfers.** Tabling `weight * multiplier` is −233,645 at avx2 and −217,428 at sse41, both tiers the same sign. Its other half has no analogue: the counter is loaded twice because a relaxed atomic may not be folded, and these histories are plain `i16` |
| `be9ffd90` + `11349960`, a plane asked for one bit rather than built into a mask | **REFUTED by measurement.** refish gets `bt` for `plane >> sq & 1` where gcc built the mask, and reports `gives_check` −30.8%. Writing `Bitboard::contains` that way here is avx2 −83 Ir and sse41 +1 Ir, and the binary holds the same 246 `bt` either way: LLVM canonicalises the two forms, so the win does not exist to be had |
| `e487c5c1`, a `ss != nullptr` guard no caller can take | **already correct by construction.** `SearchWorker::do_move` takes `si: StackIx`, and AGENTS.md already records that a `Stack*` is an index here. There is no null to guard |
| `8fe0b92c`, `st` reloaded three times because a `memcpy` may have aliased it | **no analogue.** The reload is what C++ must assume and Rust's ownership makes unrepresentable |
| the `fc_0` cluster — `4539c537`, `668f7623`, `327fefb2`, `9b54e98f`, `37b74804`, `d2ca8e8b`, `21178bf1` | **no analogue.** gcc's register allocator answering an array live across a loop with a memory image, its frame, its alloca, its dependency break, a VNNI chain that needs four distinct zero seeds, and eight reference arguments against SysV's six registers |
| `fecd6188`, naming the main history's row | **not taken, on its own evidence.** The body says gcc reassociates `table + colour` straight back out of the name and still spills both halves; 60 instructions per move to 59 |
| `f75b3707`, pinning the accumulator's two inlining decisions | **no analogue as stated.** It closes gcc's LTO inliner being BISTABLE across unrelated commits. The general lesson is already this tree's practice |
| `98b6b23c`, rolling the walks that return on their first move | **no analogue.** The cost is `-funroll-loops` computing a trip count for a counted exit and spending it on an eight-way dispatch; that flag is upstream's Makefile, and rustc passes nothing like it |
| `c004d583`, a node's slider attacks carried from captures to quiets | **OPEN, and the only algorithmic candidate in the window.** Compiler-independent: `CAPTURE_INIT` computes every slider set and `QUIET_INIT` computes it again from the same square and occupancy, 0.512 attack computations a node on refish's census. Not attempted here, because it needs a sixteen-entry cache threaded from the picker into `generate`, and [idiomatic-rust.md](idiomatic-rust.md) §9 records that an inline array mirroring upstream's field measured WORSE in this port for the reason this one would pay too: safe Rust must initialise it |
| `bf8b2044`, castling rights closed under their own operations | **already done.** `CastlingRights::without` and `::union` are the operations, and the mask never leaves the type |
| `482645af`, naming the question the bound lattice is asked | **already type-safe.** The sites here compare enumerators by name rather than ANDing integers, so the defect that motivates it — an `int` result nobody named — does not arise. Naming the predicate stays available as a readability change, not a fix |
| `ed4d420a`, two gate defaults that silently mismeasure | **TAKEN, in the other half of the class.** Its `perfbudget.sh` stops reading options at the first positional; position cannot matter here, because every reader scans the whole vector — what was missing was any question about whether the flag was KNOWN. See [tooling-ci.md](tooling-ci.md) |
| `9f2932a7`, MAP_FAILED from a failed large-page map | **no counterpart**, and it is upstream master's `5cae0fab` — crossed when the pin advanced |
| `3d05cca8`, `c17780e3`, `20ff69ed`, `7d6e5f77`, and the six docs commits | **no analogue.** Two C++ includes, an imported msvc lane, imported cache steps, refish's own gitignore, and prose about refish's own pages — the two that generalise (an instruction ratio is not a time claim; what the instruction axis proves) are already this tree's rules in [performance.md](performance.md) |

**The sweep's largest finding was in this tree's own gate, not in the sibling's code.** Reading
`ed4d420a` as a CLASS rather than as a site — which is the rule the 2026-08-15 sweep paid for —
asked what else here decides something silently, and `parity` was returning `Pass` while naming
three gates it had skipped. AGENTS.md had documented exit 2 and `main.rs` had mapped it; the one
function that decides read only the failures. That is the same shape as the sibling's finding
arriving at a different address, and it is the second time a sweep's yield has been an
instrument rather than a change.

### Three findings from that sweep that are NOT changes

**The transposition table's clear is instruction-cheap and latency-expensive, and no instrument
here can judge the trade.** Upstream clears across every worker thread, each `memset`-ing a
contiguous region, deliberately so the pages land on the right NUMA node. `clear` here is one
thread storing `AtomicU64`s one at a time. The naive port is backwards: `rep stosb` retires
about one instruction per BYTE, while a 64-bit store loop retires about one per eight, so
adopting upstream's shape would make `perf-budget` RED while making the wall clock better —
and at `Hash 1024` the current shape is a visible stall at `ucinewgame`. Rust can remove the
atomic prohibition without weakening any ordering, because `AtomicU64::get_mut` proves
exclusivity and `clear` has an owner at every call site; what it cannot do is decide the trade
without a wall-clock instrument. **Left alone, and written down instead** — this is the
"an instruction count cannot see a latency win" rule with its sign the other way round.

**refish's `b04f3bec`, the worker histories cleared twice, is real here and measured too
small.** `SearchWorker::new` ends in `clear()` and every caller then calls `pool.clear()`, so
the tables are filled twice — and once more before that, because `Box::default()` zeroes what
`clear` immediately overwrites. The whole of `Histories::clear`, summed over every call in a
bench, was **2.7M Ir** at that sweep; a redundant pass is at most half of that, against a change
that would have to split the pool's construct-and-reset contract. Not taken, with the number
rather than an argument. `CaptureHistory` has grown a dimension under it since (`history.rs`),
so re-measure before leaning on the figure.

**98.4M instructions of that sweep's bench process were `__memset_avx2_unaligned_erms` — 3.8% —
and what allocated them is NOT established.** It is not the histories (above) and it is not the
net, whose large buffers are `alloc_zeroed` and take their zeroes from fresh mmap pages. The
entry stops here rather than guessing, exactly as refish's own P6 entry stops at the 110 MiB it
could not attribute. Size the allocations before writing anything.

**The 2026-08-19 window was eleven commits and almost all of them were TYPE DESIGN**, which
is the one subject where this port has a page of its own and the branch has none. Swept per
commit:

| probed, `refish` `2e484fdb..c39bdf1c` | verdict |
|---|---|
| `db74904f`, typing `root_probe`'s two adjacent bools | **taken.** The identical hazard: two `bool`s in argument position, both inversions silent, and one of them decides whether a won position is ranked as won. `Rule50`/`RankDtz`, broken on purpose to see the compiler refuse both orders |
| `2e484fdb`, what `LenTabMaxBits` costs on either side of 12 | **taken, and re-measured rather than quoted.** Their 22%-at-12-bits is a FIVE-man figure; the 3-man set `tb-fetch` installs measures `max_sym_len` 7 and 11, and **no bucket escapes at all** there. `KPvKP` and the 5-man set `tb-fetch 5` adds are not measured. Both numbers are recorded in `LEN_TAB_MAX_BITS`'s doc comment, theirs marked as theirs |
| `43e74015`, compile-probe rows proving each new type refuses its transposition | **partly taken, and the gap is named.** The refusals were confirmed by hand, which is this tree's existing convention for the table in [type-design.md](type-design.md). What is NOT here is a GATE: `negative-control` requires a mutant to compile, so a row that must FAIL to compile needs a mode it does not have. Seven rows of that table rest on "was broken on purpose" with nothing re-running it |
| `c39bdf1c`, what `textequal.sh` cannot prove about a signature change | **taken as documentation.** The same limit binds `codegen-equiv`: a parameter's type is part of the mangled name, so retyping one renames the symbol and the gate compares bodies by name. Recorded in [tooling-ci.md](tooling-ci.md) |
| `057eb35a`, the cpu-add result made nodiscard | **taken**, as `#[must_use]` with a one-line reason at each of the four sites that drop it |
| `a0234971`, naming `reduction`'s parameters | **not taken as typing, and the reason is this tree's own rule.** `reduction(improving, d, mn)` carries two adjacent `i32`s and the swap is silent, but it is called from `node` — upstream's `search` — the largest function in the engine, where [type-design.md](type-design.md) says a type costs where many values are live. That is refish's own `P4` verdict on the same function, reached independently |
| `29be37a0` bestmove with its ponder move, `f301f771` a history share, `e56eabec` bank index types, `dd4024ed` quadrant subscripts, `b17449b5` two magic layouts, `3683267f` explicit constructors | **no analogue or already held.** Four are shapes this port never had — its history block is per-worker and its quadrant is reached through named methods, not two bool subscripts — and `explicit` is a C++ conversion rule with no Rust equivalent |

| probed, `SPEEDUP.md`'s deterministic-win patterns | verdict |
|---|---|
| **P7**, a runtime parameter that is a literal at every call site | **taken, and it was the sweep's largest result.** `build_magics` took its four ray directions as an argument, so one non-generic instantiation served both sliders and every ray step loaded a direction that could have been a constant. −28.7M at `avx2` and −27.9M at `sse41`, 2.7–2.9% of every startup, search flat on both. refish's tell is what found it: the callee survives in the profile as ONE symbol however literal the call sites look |
| **P1**, an atomic forbidding a bulk operation | **one site left, and it is the TT clear above.** The histories are plain `i16` here, so the prohibition refish removed does not exist |
| **P6**, zeroing a later full write makes dead | **not reachable in safe Rust.** Skipping an initialisation needs `Box::new_zeroed` and `assume_init`, and `unsafe` is the constraint this port exists to keep. The one place it would pay is the 98.4M above, which is unattributed |
| **P2** aliasing barriers, **P3** a vectoriser gather, **P5** discarded work | **nothing found**, and P3 was censused at 272 gather sites by `../zfish` with the same verdict |
| **P4**, an index whose type forces a sign extension | **still not attempted**, on the rule recorded at the previous sweep |

| probed, `refish` `2e484fdb..c39bdf1c`, its perf series | verdict |
|---|---|
| its `perf(...)` series on the accumulator and the tablebase decoder — `81254ddb`, `acef91aa`, `9769f5a2`, `a25d8fb4`, `1c384d46` | **not applicable.** Every one is a gcc pragma, a `restrict` scope or a pointer pinned for a compiler this port does not use. The two that are language-neutral — one load per pairing-tree step, resuming the length walk — are the same site the 2026-08-15 sweep measured at **0.11%** of a probing bench and below every instrument here |


**A sibling that REWRITES ITS HISTORY needs a content-based boundary, not a subject line.**
`../Stockfish`'s `refish` ran `filter-branch` over the whole branch between the 2026-08-19
sweep and this one, so every SHA the register above cites is now an unreachable object with a
living twin under a different hash and often a different message. Matching the last swept
commit by SUBJECT found the right diff and the wrong boundary: the rebase had also reordered,
and two commits the previous sweep had already recorded sat ABOVE it. `git patch-id --stable`
over both sides is what settles it — the diff survives an amend and a reorder, and the set
difference is the window. The last swept commit `c39bdf1c` was `67e36c0d` after that rewrite.
Treat every `refish` SHA on this page the same way: it is the handle its own sweep had, the
branch is rewritten repeatedly, and its twin on the branch is found by subject or by
`git patch-id --stable`, never by the hash.

**The 2026-08-23 window was 99 commits, and its perf half is a DIVIDE CAMPAIGN.** Nine of the
twenty perf commits remove or reciprocate an integer division in the search. Swept per commit,
and every verdict below is a measurement on this tree rather than a reading of theirs:

| probed, `refish` `67e36c0d..6c1274a3` | verdict |
|---|---|
| `8c233e73`, the reduction's window term carried across the move loop | **taken, then deleted with the term.** The identical shape: `root_delta` is fixed for the search and `beta` does not move inside `search`, so the quotient changes only where `alpha` is raised, and at a non-PV node it cannot be raised at all. −0.0255% at avx2 and −0.0180% at sse41, bit-exact. Upstream `885813b0e` replaced the term with a flat PV discount, so nothing is left to carry |
| `5219b2be`, the reductions table retyped so `/ 512` is a shift | **taken as the IDEA and REFUSED as the change, and the split is the finding.** Retyping the table to `u16` measured **+0.0191%** here: `reduction` reads it twice per move and the two `movzwl` cost more than the correction they remove. Dividing the improving TERM at `u32` proves the same fact where it is used rather than where it is stored, and reads −0.0474% — within 0.0003% of their own −0.0477%. **The proof goes on the DIVIDEND, not on the container**, because a C++ branch pays nothing to narrow a table it indexes directly and this port pays a zero-extension per read |
| `23174aae`, the lmr divisor by reciprocal multiply | **NOT taken, and it is the first entry this repository can PRICE ON BOTH REGIMES.** Built, proved bit-exact, checked by exhaustion over \|h\| ≤ 2^21 for all sixteen divisors, and it costs instructions on both axes here: **+0.0323% cold, +0.0406% warm.** refish reads +0.0636% on their bench axis and −0.112% on their warm PGO game, so the sign flip that justifies it there does not occur here — rustc pays more for the widening multiply than clang under PGO does. The quantity the change is FOR is divider latency, and this box has no cycle instrument that can resolve it: the same shape as the transposition-table clear below, with the sign the other way round |
| the low-ply term dividing by a loop INVARIANT, the second half of `78115f0b`'s row | **built and REFUSED, and it is the strongest case the class had.** The divisor is the ply, fixed for a whole move list, so the reciprocal is built ONCE outside the loop where the LMR one is a per-use table read — and it still costs **+0.0952% cold and +0.0346% warm**. Bit-exact, and the identity checked by exhaustion over \|n\| ≤ 2^20 at every ply the table exists at. Hoisting the reciprocal does not rescue the trade: what the class pays is the widening multiply at the USE, and the use is per move either way |
| `d0e85ffc` the fail-high average's divisor, `1a602df2` the all-node reduction, `477b61fe` the root window | **not attempted, on the entry above.** All three are the same trade against the same non-pipelined divider, and the one that was built measured the cost and could not measure the benefit. Building three more of them would produce three more numbers of the same kind |

**Two reciprocal-multiply candidates were built here and both measured WORSE, on both axes** —
the LMR divisor at +0.0323% cold and +0.0406% warm, and the low-ply term at +0.0952% and
+0.0346%. The second is the stronger case of the two: its divisor is invariant for a whole
move list, so the reciprocal is built once outside the loop, and it still lost. What the shape
pays for is the widening multiply at the USE, and the use is per move whichever way the
divisor is obtained, so the sites left unattempted are the same trade again.

**Treat "replace an integer division with a reciprocal multiply" as REFUTED on this port**
until an instrument arrives that can price divider latency — that is the quantity the change
is for, and no instruction count can see it. What pays at a division is removing it: hoist a
quotient that cannot change, or prove the dividend's sign so the round-toward-zero correction
goes. Both are in the table above with their numbers.

| probed, `refish` `67e36c0d..6c1274a3`, continued | verdict |
|---|---|
| `c6633ad3`, asserting a reciprocal table cannot round the wrong way | **taken WITH the entry above and reverted with it**, and it is the part worth keeping in view: the `+ (h < 0)` correction is uniform only while the magic's error term is strictly positive, which fails exactly where a divisor divides the shift. It is a property of four tuned numbers, so a tuner moving one onto a power of two gets a silently different search. Whoever revisits the reciprocals owes that assert |
| `f4b00b55`, the good-quiet walk stopped at the first move below the bar | **taken.** Live here in the same shape, including the depth-4 crossing where the sort's limit falls to the threshold. −0.0276% cold and **−0.0849% warm**, bit-exact |
| `530b1f12`, the eval bucket shifted instead of divided | **no analogue.** `(pos.piece_total() as usize - 1) / 4` is already unsigned here, so there is no round-toward-zero fixup to remove |
| `295b1905` the root position copied instead of round-tripped through a fen, `8844cee0` every worker's root installed from the calling thread | **no analogue, and neither was ever built.** `ThreadPool::search` passes `&Position` straight into each worker through `std::thread::scope`; there is no `fen()` serialise-and-reparse on the move-latency path and no condition-variable dispatch to pay two context switches for |
| `a4398e64`, option names folded in ascii instead of through the locale | **no analogue.** Nothing here calls `setlocale` and the option map compares with `eq_ignore_ascii_case`, so the latent Turkish-locale defect their commit also closes does not exist |
| `87a23d54`, the three list walks taken out of the state machine's table | **built and REFUSED.** Bit-exact, and **+0.0206%** at avx2. Their own figure is a clang layout effect (−1.61% under clang PGO, +0.07% under gcc) and their own claim is about indirect mispredicts, which is a sampled column here. rustc reproduces neither the layout win nor a wash, so what this tree can measure of it says worse |
| `78115f0b`, the quiet score's flat history index and shift-form bit tests | **taken, and it is the sweep's largest single result.** The six planes were already resolved once per LIST; naming the flat `[pc][to]` element once is −0.1835% at avx2, −0.1262% at sse41 and −0.1646% warm. A plane is one contiguous run, so a two-level index carries one subscript in the addressing mode and the other in an add, six times a move. `flatten_plane` returns a fixed-size ARRAY reference, so the length is a property of the type and no read loads one |
| its NNUE series — `8068c80f` two dot-product chains, `97bd8d68` and `9929070f` clamping after the narrowing, `f4a7835a` a memory broadcast, `fb484a13` an unroll pragma, `c415d021` a pinned broadcast | **not applicable as written, and two are language-neutral.** Four are a gcc pragma, an opaque-pointer barrier or a `restrict` scope for a compiler this port does not use. The two that are not — clamping after the narrowing, and splitting the output layer into two accumulator chains — are expressible in `std::simd`; the first is a real instruction saving and the second is explicitly a LATENCY claim its author says an instruction count cannot see, which is this tree's own rule |
| `663f5976`, an axis that measures a warm game at a long clock's depth | **taken**, as `warm-ab` — see [performance.md](performance.md). It is the sweep's largest result and it changed a verdict on its second use |
| `92b9656f`, `d4abba59`, `288179ee`, `345791bb`, `6c1274a3`, what each axis can resolve | **taken as documentation**, and re-measured rather than quoted: the startup column of seven runs over five independently built binaries spans 0.0004% here, which is what makes an instruction ratio a fact about the code |
| `2e804530` a match ledger, `3300f1bf` naming a match's two sides, `4d6ee5a4` a CI fallback base, `5cf8ed8a`/`04885601` negative-control anchors, `6870e8d2` distinct net-mutation offsets, `d5c44fc7` a CI table gate, `6afaba9c` retrying a download | **not taken.** `match.sh` has no analogue here — it needs cutechess and a games budget this repository does not spend — and the rest are properties of a bash gate suite and four GitHub workflows whose rfish equivalents are Rust, where `clippy` refuses a broken gate at compile time |
| its 08-19 docs reorganisation — `bd75ed8d` through `fa8b64ab` giving each page the gates that hold it, `775a279c` splitting the axes onto their own page, `e8340484` renumbering | **already here, and gated.** `docs-lint` has held every page's `## The gates` section to the tree in both directions since 2026-08-19, which is the property that block was building toward |
| `c349f888`, an idiomatic-C++ page the sibling ports all carry | **already here** as [idiomatic-rust.md](idiomatic-rust.md), which is the page their commit says it is copying |

**The 2026-08-23 second window was eleven commits and every one of them is `perf(engine)`.**
It is the first window with no docs and no gate commit in it at all, so the sweep is a
straight cost sweep — and the shape it settles is **which of the two compilers a sibling's
perf commit was actually written against.** Six of the eleven name gcc or clang in their own
body; four of those six are inapplicable here for exactly the reason they name, and one is
refuted BY ITS OWN AUTHOR on the compiler this port uses. The instrument that answers the
question is the disassembly, not the diff: three of the entries below were closed by counting
instructions at a source line in a `--profile profiling` build before anything was written.

| probed, `refish` `6c1274a3..41a65845` | verdict |
|---|---|
| `f1bab075`, three divisions in the search node that are shifts by construction | **one of three taken; the other two were already shifts and it was CHECKED rather than assumed.** Step 15's `(3 + depth * depth) / (2 - improving)` is hoisted out of the move loop by LLVM and emitted with no `idiv` at all, and the child-node futility margin's `/ 1024` is a bare `shr $0xa` — gcc's `idiv` for both is what their commit is against. The null-move reduction's `/ 256` does carry the round-toward-zero correction here, and the shift is the `sar` alone: −0.0004% at avx2, −0.0015% at sse41, −0.0004% warm. A whole-binary census finds exactly **two** hardware divides on a search path, movepick's low-ply term and the LMR divisor table, and both are already refuted rows above |
| `08b76d10`, one slider lookup shared across a swap's two scans | **taken, and its decomposition reproduced.** −0.0156% at avx2, −0.0059% at sse41, −0.0079% warm. The site is promotions here where it is every CAPTURE there, because this port's `do_move` decomposes a capture as remove-victim plus move-piece where upstream's is remove-mover plus `swap_piece` — equivalent, since `threat_delta` applies a sum and duplicate add/sub rows cancel, but it leaves the two scans on the capture path looking at different occupancies at `from`. Their own control holds here with the same sign: **adjacency alone is +0.0099%**, because rustc does not common-subexpression the scan across the stores the first scan makes into the dirty-threat list either |
| `602d92e6`, the state machine split so only the generating stages pay a frame | **built THREE ways and REFUSED on all three**, and it is the largest number this sweep produced in either direction. `walk_lists` out of line: **+0.1845%**. `walk_lists` `inline(always)` into a `next_move` that LLVM then folds into `node` at nine sites: **+0.2844%**. `next_move` forced out of line with `walk_lists` folded into it — their exact emitted shape: **+0.3383%**. All bit-exact at avx2. Half their motivation does not exist here: rfish's `MoveBuf` is owned by the WORKER and lent per call, so `next_move` never held the 512-byte `MoveList<>` that made their frame worth splitting, and what is left is five pushes and 72 bytes against a call, a return and a second prologue |
| `3a70eac6`, the sort whose limit admits every move | **already here** as `full_insertion_sort`, with the self-assignment and the dead limit compare gone and the permutation argument in its doc comment |
| `41a65845`, the check-square planes hoisted beside the threat ones | **no analogue, and the disassembly is the reason.** Their `st` is a POINTER the scoring loop has no register left to hold, so `st->checkSquares[pt]` is two instructions; `StateInfo` is an inline field of `Position` here and `pos` is live across the loop for `moved_piece` and `see_ge`, so `pos.check_squares(pt)` is already the single `mov 0x208(%r8,%rbx,8),%rax` their hoist is trying to buy — the same one instruction as the `threat_by_lesser` local beside it |
| `f84dfbee`, the scored move list walked by index instead of two cursors | **no analogue.** Their `score()` reads a generated `MoveList` and writes an `ExtMove` list through `*it++`, which is two induction variables and no trip count. All three `score_*` here score IN PLACE over one `&mut` slice of the worker's buffer — `score_quiets` over `buf[start..]` — so there is one cursor and the length is the slice's |
| `f71fc615`, the history value narrowed between load and update | **already correct.** `apply_gravity` widens once with `let v = i32::from(*entry)` and does every term of the gravity expression at `i32`; there is no `T val = *this` to truncate and re-extend |
| `31e89cfa` the shared history read widened inside the load, `d745b174` the same for the transposition entry's two value fields | **no analogue, twice over.** Both are inline asm, which `forbid(unsafe_code)` makes unreachable and which is the constraint this port exists to keep — and the defect they route around is LLVM having no sextload pattern for `ATOMIC_LOAD`, which this tree does not meet: its history banks are plain `i16`, not atomics. The transposition entry's fields are `AtomicU64` words unpacked by shift, not narrow atomic loads |
| `6050b7c8`, the rank solved in the lane the other rays leave empty | **no analogue, structurally.** It puts a rank's hyperbola-quintessence mask in `DualMagic`'s fourth lane using `vgf2p8affineqb`; this port uses magic bitboards, so there is no vector lane going to waste — and `std::arch`'s GFNI intrinsics are `unsafe fn` and `std::simd` has no bit-reversal, so the instruction is unreachable here whatever the layout |
| `24e7a1a9`, the accumulator's index lists walked down to zero | **refuted by its own author on this compiler.** The commit gates itself to gcc and records **+0.048%** for clang at depth 20 under PGO, with the reason: clang peels those loops and outlines the remainder, and the reversed shape costs it. rustc's backend is LLVM, so the guard excludes this port by construction |

**The assembled stack is −0.0160% at avx2**, `6017c40` against the finished tree, 182,697
nodes on both sides — the exact sum of the two rows above, each of which was measured against
the previous one. That is what the chain rule predicts when it holds, and it is a separate
measurement rather than an arithmetic claim.

**A perf commit that names its compiler has already told you whether it transfers.** Six of
these eleven do, and the answer was in the body every time: two are gcc-only by their own
guard, two are inline asm working around an LLVM ISel gap, one is an ISA extension reached
through intrinsics, and one is a division only gcc expands. The three that did transfer named
no compiler at all. **Read the guard before building the candidate** — the two refuted here
cost a build and a callgrind pair each, and both said so in their first paragraph.

**And the one that named no compiler was still the biggest refutation.** `602d92e6` is pure
structure, applies verbatim, is bit-exact in all three shapes it was built in, and every shape
was worse. What differs is not the language: it is that this port had already made the change
that motivated theirs, by moving the move buffer to the worker. **A sibling's frame-size
finding is a hypothesis about YOUR frame**, and the first thing to measure is what is actually
in it.

## Rust

- **The Rust Reference** — <https://doc.rust-lang.org/reference/>. Particularly the
  behaviour-considered-undefined section, which is what `forbid(unsafe_code)` makes
  unreachable.
- **The Rustonomicon** — <https://doc.rust-lang.org/nomicon/>. Read to understand what the
  constraint is buying, not to look for a way around it.
- **`std::sync::atomic`** — <https://doc.rust-lang.org/std/sync/atomic/>. The memory
  ordering the transposition table relies on.
- **`std::thread::scope`** — <https://doc.rust-lang.org/std/thread/fn.scope.html>.
- **The Cargo book, on profiles** — <https://doc.rust-lang.org/cargo/reference/profiles.html>.
- **`cargo xtask`** — <https://github.com/matklad/cargo-xtask>. The pattern, not a
  dependency.
- **Release notes** — <https://doc.rust-lang.org/releases.html>. Read before the dated nightly
  moves: a stabilisation can make a refused construct reachable, and a changed lint can turn a
  gate red.
- **`std::simd`** — <https://doc.rust-lang.org/nightly/std/simd/index.html>, and its tracking
  issue — <https://github.com/rust-lang/rust/issues/86656>. The one nightly feature taken; the
  issue is where its stabilisation, and so the end of the nightly pin, would show.
- **`#[target_feature]`** —
  <https://doc.rust-lang.org/reference/attributes/codegen.html#the-target_feature-attribute>.
  Which callers may enter such a function without `unsafe`, the rule that keeps `std::arch` out.
- **The Rust Performance Book** — <https://nnethercote.github.io/perf-book/>.
  [idiomatic-rust.md](idiomatic-rust.md) names the chapters it rests on.

## Architecture

Background for [architecture.md](architecture.md).

- **Parnas, "On the Criteria To Be Used in Decomposing Systems into Modules", 1972** —
  <https://doi.org/10.1145/361598.361623>. A module is a decision hidden from the rest, not a
  step of the program. The engine crate hides one: which host it runs in.
- **Lakos, *Large-Scale C++ Software Design* (1996) and *Large-Scale C++ Volume I* (2019)**.
  Physical design: a dependency is what the build sees. Here the crate graph states it, so the
  compiler refuses what the C ports need a link check for.
- **Seemann, "Composition Root"** — <https://blog.ploeh.dk/2011/07/28/CompositionRoot/>. One
  place that may name every implementation and that nothing names, which is the shell crate's
  `main.rs`.
- **Kladov, "ARCHITECTURE.md"** — <https://matklad.github.io/2021/02/06/ARCHITECTURE.md.html>. A
  map answering where a thing lives, holding only what seldom changes.

## The machine

What a latency or a prediction claim is reasoned from when no axis in
[performance.md](performance.md) can take it. **A table is a prior, never a verdict**:
it sizes what a change could buy and names the column to measure, and every rule on that page
stands — a figure read from a table is still not a measurement of this binary.

- **Agner Fog, "Software optimization resources"** — <https://www.agner.org/optimize/>. Five
  manuals, revised as new cores ship. Three bear on this port:
  - **Instruction tables** — <https://www.agner.org/optimize/instruction_tables.pdf>, and the
    same data as a spreadsheet beside it. Measured latency, reciprocal throughput and
    macro-operation count for every instruction on every core, Zen 4 and Zen 5 included. It is
    the column an instruction count does not have: callgrind prices a 32-bit `idiv` and an
    `imul` at one instruction each, and the Zen 4 table reads 10–13 cycles of latency against
    3. That is the quantity the reciprocal multiplies refuted above were FOR, and it is also
    its ceiling — a few cycles a division, and only where the quotient is on the critical
    path. The same table reads a 256-bit `vpgatherdd` at 42 macro-operations, which is why a
    gather census is worth taking and why building a vector from four scalar loads lost.
  - **The microarchitecture of Intel, AMD and VIA CPUs** —
    <https://www.agner.org/optimize/microarchitecture.pdf>. One chapter a core: the branch
    predictor, the µop cache, the execution pipes, and a store-forwarding section saying which
    load shapes stall. Read it before interpreting the mispredict ratio in the table above, or
    a claim like refish's `5e97aa312` that no axis here can see.
  - **Optimizing subroutines in assembly language** —
    <https://www.agner.org/optimize/optimizing_assembly.pdf>. For READING a disassembly, which
    is the instrument half the verdicts on this page were closed with: dependency chains,
    loop-carried bottlenecks, division by a constant, code alignment. Its remedies are
    assembly and intrinsics and are out; the diagnosis is what crosses.

  The other two are narrower here. **Optimizing software in C++** is about the golden's
  language, and its chapter on what a compiler can and cannot prove is the useful one for
  reading a sibling's perf commit. **Calling conventions** is the reference for which
  arguments travel in registers, the fact under every frame and prologue row above.

  The page's software is listed to record that it is **out**: the vector class library and
  `asmlib` are intrinsics and assembly, which `forbid(unsafe_code)` closes, and its
  performance-counter harness is C++ over a kernel driver — an instrument to run beside the
  engine if it is ever tried, not something the tree can take.

- **uops.info** — <https://uops.info/>. Measured latency, throughput and port use, searched by
  instruction: the second source to read before arguing from one of Agner's rows.
- **llvm-mca** — <https://llvm.org/docs/CommandGuide/llvm-mca.html>. Port pressure and throughput
  of one block, computed. It models no cache hierarchy, no front end and no branch prediction, so
  it cannot price a table or a branch.
- **Bakhvalov, *Performance Analysis and Tuning on Modern CPUs*** —
  <https://github.com/dendibakh/perf-book>. The top-down method, for turning PMU counters into a
  named bottleneck.
- **Mytkowicz et al., "Producing Wrong Data Without Doing Anything Obviously Wrong!", 2009** —
  <https://doi.org/10.1145/1508244.1508275>. Link order and the size of the environment can each
  move a timing by more than the change under test.
- **Lemire, "Same instructions, different speed: code placement"** —
  <https://lemire.me/blog/2026/12/08/same-instructions-different-speed-code-placement/>. That
  effect isolated: three instructions, twice the time when the loop crosses a page.
- **Lemire, "The x86-64 levels do not match the hardware"** —
  <https://lemire.me/blog/2026/12/09/the-x86-64-levels-do-not-match-the-hardware/>. The psABI
  levels leave out instructions every part at that level has, so a tier is a feature set and not
  a level.

## Gates, CI and testing

Background for [tooling-ci.md](tooling-ci.md).

- **libFuzzer** — <https://llvm.org/docs/LibFuzzer.html>. The coverage-guided engine to compare
  `cargo xtask fuzz` against, which mutates without coverage feedback. It is maintained for bug
  fixes only and takes no new features.
- **Kladov, "Finding Bugs"** — <https://matklad.github.io/2026/09/19/finding-bugs.html>. A bug the
  fuzzer missed is a defect in the fuzzer, and a generated input is worth what its oracle is
  worth.
- **How SQLite Is Tested** — <https://www.sqlite.org/testing.html>. Malformed files, failed
  allocations and I/O errors, each driven by a harness of its own.
- **Petrović et al., "Practical Mutation Testing at Scale", 2021** —
  <https://arxiv.org/abs/2102.11378>. Few mutants, chosen and only in changed code, over mutating
  a whole tree. A row of `cargo xtask negative-control` is one such mutant.
- **GitHub Actions: workflow dependency lockfiles** —
  <https://docs.github.com/en/actions/concepts/security/workflow-dependency-lockfiles>, and the
  procedure —
  <https://docs.github.com/en/actions/how-tos/secure-your-work/lock-workflow-dependencies>. What
  `actions.lock` records and what the runner refuses. It pins actions, transitive ones included,
  and no reusable workflow.
- **GitHub Actions: secure use** —
  <https://docs.github.com/en/actions/reference/security/secure-use>. Token permissions, untrusted
  input and third-party actions. **zizmor's audits** — <https://docs.zizmor.sh/audits/> — are
  those rules as CI checks them, one page per finding.

## Type theory and type design

What [type-design.md](type-design.md) rests on. Each entry says what it is *for* here;
none of them is implemented as an algorithm, and where a paper describes machinery this port
does not run, that is said.

### The bound in the type

- **Xi & Pfenning, "Eliminating Array Bound Checking Through Dependent Types", PLDI 1998** —
  <https://www.cs.cmu.edu/~fp/papers/pldi98dml.pdf>. Index and array types carrying a static
  size let a checker discharge the bound and emit no check. This is the mechanism behind
  `Box<[T; N]>` and the const-generic layer widths, with LLVM's value-range propagation
  standing in for the dependent typechecker. The effect is therefore *not* guaranteed:
  [idiomatic-rust.md](idiomatic-rust.md) records both where it paid and where the same
  move cost instructions.
- **Xi & Pfenning, "Dependent Types in Practical Programming", POPL 1999** —
  <https://doi.org/10.1145/292540.292560>. The language (Dependent ML) the above became.
- **Rust RFC 2000, const generics** — <https://rust-lang.github.io/rfcs/2000-const-generics.html>,
  and the 2026 project goal for the full feature —
  <https://goals.rust-lang.org/2026/const-generics.html>.

### Affine quantities: why a score is a torsor

- **Baez, "Torsors Made Easy"** — <https://math.ucr.edu/home/baez/torsors.html>. The standard
  informal account of quantities that have differences but no origin. `Value`, `Ply` and
  `GamePly` are three instances; `Value - Value` yields a margin for exactly this reason.
- **Baker, "Torsors as proportion spaces", 2023** —
  <https://mattbaker.blog/2023/09/18/torsors-as-proportion-spaces/>. A readable modern
  restatement.
- **`std::time::Instant`** — <https://doc.rust-lang.org/std/time/struct.Instant.html>. The
  reference instance in the standard library: `Instant - Instant` is a `Duration`,
  `Instant + Duration` is an `Instant`, and `Instant + Instant` does not exist.

### Units of measure

- **Kennedy, "Types for Units-of-Measure: Theory and Practice", CEFP 2009** —
  <https://link.springer.com/chapter/10.1007/978-3-642-17685-2_8>. Why dimensioned quantities
  want distinct types, and why the discipline is cheap. Shipped in F#.
- **Kennedy, "Relational Parametricity and Units of Measure", POPL 1997** —
  <https://people.mpi-sws.org/~dreyer/tor/papers/kennedy.pdf>. The theorem that a function
  polymorphic in its unit cannot inspect it.
- **`uom`** — <https://github.com/iliekturtles/uom> — and **`dimensioned`** —
  <https://github.com/paholg/dimensioned>. The Rust realisations, named as the reference
  implementations of the discipline and **not** as candidates: the engine crate has zero
  dependencies and that is a reviewed property. Unit *polymorphism* is what they have and
  rfish cannot express, which is why there is no `Depth`.

### Index newtypes

- **`rustc_index::newtype_index!`** —
  <https://doc.rust-lang.org/nightly/nightly-rustc/rustc_index/macro.newtype_index.html>. The
  same pattern at compiler scale: conversions marked `inline(always)` so they vanish even in
  debug, and an explicit maximum so the type keeps a niche.
- **matklad, "Newtype Index Pattern", 2018** —
  <https://matklad.github.io/2018/06/04/newtype-index-pattern.html>. The short practical
  statement of it.
- **Rust Design Patterns, "Newtype"** —
  <https://rust-unofficial.github.io/patterns/patterns/behavioural/newtype.html>.

### Making illegal states unrepresentable

- **Minsky, "Make illegal states unrepresentable"** — the maxim, from a 2010 lecture on
  OCaml. `Score`'s three variants and the `Square`/`SquareOrNone` split are the two places it
  is applied here.
- **Wlaschin, "Designing with types: making illegal states unrepresentable"** —
  <https://fsharpforfunandprofit.com/posts/designing-with-types-making-illegal-states-unrepresentable/>.
  The canonical worked write-up.
- **King, "Parse, Don't Validate", 2019** —
  <https://lexi-lambda.github.io/blog/2019/11/05/parse-don-t-validate/>. Push the check to the
  boundary and let the result type carry that it happened. rfish parses at its edges — FEN,
  UCI, the net file, a Syzygy table — and validates nowhere.

### Proofs carried by values

- **Noonan, "Ghosts of Departed Proofs", Haskell Symposium 2018** —
  <https://kataskeue.com/gdp.pdf>. Preconditions encoded as proofs inhabiting phantom type
  parameters, at no runtime cost. The diagnosis this port uses, not the machinery: the failure
  mode it names — a proof discharged in a comment and represented in the code as a bare
  integer — is what every index newtype here is fixing.
- **Kiselyov & Shan, "Lightweight Static Capabilities", 2007**. The earlier statement: a
  capability type witnesses a checked property so downstream code need not re-check it.
- **Yanovski, Dang, Jung & Dreyer, "GhostCell", ICFP 2021** —
  <https://plv.mpi-sws.org/rustbelt/ghostcell/paper.pdf>. Branded types in Rust
  specifically, mechanised in RustBelt.
- **bluss, `indexing`** — <https://github.com/bluss/indexing>. Sound unchecked indexing via
  generativity. Listed to record that it is **out**: its payoff is `get_unchecked`, which
  `forbid(unsafe_code)` closes, and it is a dependency the engine may not take. What crosses
  is the discipline — state the guard against the slice you index — which
  [idiomatic-rust.md](idiomatic-rust.md) shows is worth tens of millions of instructions
  without any of the machinery.

### Typestate

- **Strom & Yemini, "Typestate", IEEE TSE 12(1), 1986** —
  <https://www.cs.cmu.edu/~aldrich/papers/classic/tse12-typestate.pdf>. The origin.
- **Aldrich, Sunshine, Saini & Sparks, "Typestate-Oriented Programming", Onward! 2009** —
  <https://www.cs.cmu.edu/~aldrich/papers/onward2009-state.pdf>. The observation that without
  language support, typestate is encoded by flag fields and design patterns. `Aligned<T>`'s
  missing resize API is the one instance in this tree: an invariant held by what the type does
  not let you do.

### Representation as a type property

- **The Rust Reference, "Type Layout"** —
  <https://doc.rust-lang.org/reference/type-layout.html>. `repr(transparent)`,
  `repr(align(N))`, `repr(u8)` — the attributes that make width and alignment properties of
  the type rather than hopes about the allocator.
- **"Niches for integer types in Rust"** —
  <https://deterministic.space/niche-int-types-in-rust.html> — and `core`'s own
  `niche_types.rs` —
  <https://doc.rust-lang.org/beta/src/core/num/niche_types.rs.html>. Why `Option<Square>` is
  two bytes here and what it would take to make it one.
- **The pattern-types RFC draft** —
  <https://gist.github.com/joboet/0cecbce925ee2ad1ee3e5520cec81e30>. The route that would give
  a range-restricted integer a niche without `unsafe`. Unstable; tracked, not adopted.

### Refinement types — the direction, not the practice

Everything above puts a *set* in a type. These put a *predicate* there, and would statically
discharge the in-range arguments this port currently makes in doc-comments. None is used.

- **Lehmann, Geller, Vazou & Jhala, "Flux: Liquid Types for Rust", PLDI 2023** —
  <https://dl.acm.org/doi/10.1145/3591283>.
- **Jhala & Vazou, "Refinement Types: A Tutorial", 2021** —
  <https://doi.org/10.1561/2500000032>.
- **Aebi & Furia, "Practical Range Refinement Types with Inference", 2026** —
  <https://arxiv.org/pdf/2607.00824>. The closest published match to the narrow case here:
  inferred integer *range* types, aimed at verifying index manipulation and in-bounds access.
- **Lattuada et al., "Verus", OOPSLA 2023** — <https://dl.acm.org/doi/10.1145/3586037> — and
  **Creusot** — <https://creusot.rs/>. Static verification, no runtime checks added. Named
  because the alternative escalation, "add an `unsafe` block and assert the bound", is
  permanently closed here, so the only direction that exists is more proof rather than less.

### The counterweight

- **"When Zero Cost Abstractions Aren't Zero Cost", 2021** —
  <https://blog.polybdenum.com/2021/08/09/when-zero-cost-abstractions-aren-t-zero-cost.html>.
  Read alongside every claim above. A newtype is free in *layout* and is not always free in
  *codegen*, and this port has the measurements to prove it — see the cost rule in
  [type-design.md](type-design.md).

## Protocol

- **UCI** — the protocol description as published by Stefan Meyer-Kahlen. The engine's
  handshake, option syntax and `info` line format follow it, and `tools/handshake.golden`
  pins the result.

## Chess facts

- **Perft results** — the reference node counts in `tools/perft.table` are published in
  several places and were reproduced here against a pristine upstream build. They are facts
  about chess, not about any engine.
- **Syzygy tablebases** — <https://github.com/syzygy1/tb>. The table format and the naming
  convention the prober in `crates/rfish-engine/src/platform/syzygy/` recognises.

## Terms

Here because a page of external sources is where a reader looks for them, and because two of
the three artifacts this repository handles are not covered by the same licence as its code.
[README.md](../README.md) carries the statement; this is the index into it.

- **GNU GPL v3** — <https://www.gnu.org/licenses/gpl-3.0.html>. rfish is a derivative of
  Stockfish and inherits it. The text is [Copying.txt](../Copying.txt) and the attribution is
  [AUTHORS](../AUTHORS), whose list is upstream's unmodified under a header naming the
  derivation — a port that reproduces upstream's output line for line does not get to reword
  its attribution.
- **ODbL** — <https://opendatacommons.org/licenses/odbl/odbl-10.txt>. The terms on the Leela
  Chess Zero data the networks are trained on. It reaches this repository through the file
  `cargo xtask net` downloads, not through any source file, which is why nothing in
  `crates/` names it.
- **The network itself is not in the tree.** `cargo xtask net` fetches it into the gitignored
  `resources/`, and no build embeds it, so a clone carries no weights and the licence question
  travels with the download rather than with the checkout. [engine-eval.md](engine-eval.md)
  covers why it is a runtime input.
