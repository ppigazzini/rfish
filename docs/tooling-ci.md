# Tooling and CI

`cargo xtask <step>` is the single entry point for every build and every gate. There is no
Makefile and no shell driver: the gates are Rust, in the workspace, type-checked and
clippy-linted by the same CI lane that checks the engine — so a gate cannot rot in a way
the compiler would have caught. The exceptions are the oracle's three files in
[`../tools/upstream/`](../tools/upstream/README.md):
[`upstream_oracle.sh`](../tools/upstream/upstream_oracle.sh) builds the upstream oracle,
`oracle_profile.sh` profiles it and `oracle_counters.py` reads hardware counters against it.
Every port carries the same files, so they cannot be Rust.

`cargo xtask help` lists every step.

## Check the exit code, never a piped fragment

```sh
cargo xtask parity | tail -1     # WRONG -- reads 0 from tail while the gate is red
cargo xtask parity; echo $?      # right
cargo xtask parity > gate.log 2>&1 || echo FAILED
```

This has laundered red gates in both sibling ports, more than once. It is the single most
expensive mistake in their histories.

## Three outcomes, three exit codes

| Outcome | Exit | Means |
|---|---|---|
| pass | 0 | the gate ran and the property holds |
| fail | 1 | the gate ran and the property does not hold |
| **SKIPPED** | **2** | the gate could not run |

A skipped gate has proven **nothing**. `parity` names every gate it skipped, separately
from the passes, and **returns 2 itself** when any member skipped and none failed — a
failure outranks a skip, because exit 1 says the tree is wrong where exit 2 only says the
question was not asked.

That last clause is written as a number because printing the skipped gates is not enough: a
run that names them and returns 0 reads as green to every script. `gates::parity_outcome` is
the decision, and a unit test holds all three cases.

## The gates

Listed in the order `parity` runs them. See [CONTRIBUTING.md](../CONTRIBUTING.md) for what
each asserts.

`fmt` → `clippy` → `unsafe-lint` → `docs-lint` → `commit-lint` →
`lane-coverage` → `zone-check` → `fixture-coverage` → `async-check` → `repro-search` →
`test` → `perft` → `golden` → `golden-audit` → `nnue-check` → `tb` → `signature`

Cheap and structural first, so a formatting mistake is reported in seconds rather than
after a two-minute bench. `fmt-fix` is the same gate with the fix applied, and is not one
`parity` runs. Read the list from `gates::parity_steps` when it matters: prose cannot be
gated, and a list that drifts by one entry reads exactly like one that has not. So this one
is a check: `docs-lint` reads this arrow run and compares it to `gates::parity_steps`, which
is the one list `parity` itself runs from. `negative-control` carries the row, and dropping a
gate from the prose turns the gate red with both orders printed.

Choosing between the steps otherwise means reading the rest of this page.
The column that earns the table is "cannot see", and every entry in it is that gate's own
stated limit rather than a summary written from memory. The last column is where the gate is
described, which is the page whose subject it holds; `this page` means the mechanics are here.

| Gate | Answers | Cannot see | Lane | Described in |
|---|---|---|---|---|
| `signature` | does the search visit the same NODES as upstream | what a node COSTS; only the default arch, so no ISA-gated divergence | `rfish_parity` | this page |
| `perft` | does movegen enumerate the right tree | anything above movegen — it never evaluates or searches | `rfish_parity`, `rfish_perft` | [engine-board.md](engine-board.md) |
| `golden` | does the shell still SAY what it said | whether what it says is what upstream says | `rfish_parity` | [shell.md](shell.md) |
| `golden-audit` | is each golden what UPSTREAM produces | paths no fixture drives | `rfish_upstream_check`, and via `parity` | [shell.md](shell.md) |
| `nnue-check` | is the network's raw output upstream's | how that output is USED once the search has it | `rfish_upstream_check`, and via `parity` | [engine-eval.md](engine-eval.md) |
| `tb` | are the WDL and DTZ answers upstream's | what the prober COSTS, and the root RANKING — neither is a probe | `rfish_upstream_check`, and via `parity` | [tablebases.md](tablebases.md) |
| `upstream-nodes` | does the search agree node-for-node off the bench list | positions no random draw reaches | `rfish_upstream_check` | this page |
| `fingerprint` | does rfish CALL what upstream calls, as often | what happens between the calls | `rfish_upstream_check` | [performance.md](performance.md) |
| `async-check` | what an INTERRUPTED search leaves | values: an interrupted search ends wherever the clock got to | via `parity` | [shell.md](shell.md) |
| `repro-search` | what a COMPLETED search leaves for the next one | whether the node counts are RIGHT; and one thread only | via `parity` | [engine-search.md](engine-search.md) |
| `zone-check` | does any module name a zone at or above its own, or read one that reads it | a `use` in a block comment; whether an edge is behind `cfg(test)` | via `parity` | [architecture.md](architecture.md) |
| `lane-coverage` | does every step run somewhere, or say why not | whether the lane that runs it actually asserts anything | via `parity` | this page |
| `fixture-coverage` | is every fixture classified and every property presented | whether the fixture exercises the property WELL | via `parity` | [shell.md](shell.md) |
| `docs-lint` | dead links, absent paths, a number or a LIST a gate computes, and every page carrying the gates that hold it | whether a claim is TRUE — only whether it is checkable | `rfish_parity` | [writing.md](writing.md) |
| `commit-lint` | does every commit message since the rule got a gate keep the form | whether the message is true, or its evidence enough | `rfish_parity` | [writing.md](writing.md) |
| `unsafe-lint` | is the workspace forbid still in place | nothing else; it is one property | `rfish_parity` | [architecture.md](architecture.md) |
| `arch-determinism` | does every tier reach the anchor | tiers this host cannot execute — it names them rather than counting them checked | `rfish_parity` | this page |
| `tsan` | does a 4-thread search race | a race no 4-thread run happens to take | `rfish_parity` | this page |
| `sync-status` | does the golden carry the pin, with its checkout not behind it | whether the pin is the right pin | `rfish_upstream_check` | this page |
| `negative-control` | do the gates FAIL when they should | a gate with no row | none — local, it mutates the tree | this page |
| `mutants` | is there a test that notices a small edit of the code a diff changed | a wrong line the edits do not reach, and code the diff leaves alone | `rfish_mutants` | this page |
| `perf-budget`, `budget-ab` | what a node costs, and what startup costs | cache, branches, latency; and without `--syzygy`, the tablebase reader entirely | none — local: a per-machine golden, or a working tree against a ref | [performance.md](performance.md) |
| `warm-ab` | what a node costs in a WARM 60-ply replay, against a ref | a verdict: it reports a ratio and has no stored row to regress against | none — local, a warm replay under callgrind on both sides | [performance.md](performance.md) |
| `codegen-equiv` | did the compiler emit what it emitted before | anything that changes a SIGNATURE: retyping a parameter renames the symbol, and it matches bodies by name | none — local, needs a working tree | [performance.md](performance.md) |
| `counters` | cache and branch behaviour against upstream | where the cost is, per component; and AVX-512 tiers | none — local, needs an oracle and a PGO build | [performance.md](performance.md) |
| `perf` | instructions, then a paired wall clock, against upstream | a verdict: it reports a ratio with its spread; and instructions at AVX-512 tiers | none — local, needs an oracle and a PGO build | [performance.md](performance.md) |
| `fuzz` | does hostile input reach a panic | anything the generator does not produce | `rfish_fuzz` | this page |
| `test` | do the unit and property suites hold, under the gate profile where `debug_assert!` and `overflow-checks` are ON | anything only a whole search reaches | `rfish_parity` | this page |
| `fmt`, `clippy` | is the source the shape the toolchain agrees on | every property below the surface, which is all of them | `rfish_parity` | this page |
| `parity` | every gate `gates::parity_steps` lists, in that order; a member that needs an upstream build SKIPS without one | whatever it SKIPPED — which it names, separately from the passes | none — excused: CI runs its members as separate jobs | this page |

**The stacked rows are the ones a reader gets wrong.** `signature` and `golden` both watch one
binary and only one of them reads what it SAID. `tb` and the probing budget both drive the
tablebases and only one of them is about cost. `async-check` and `repro-search` both ask what
a search leaves behind, and they differ on whether it finished.

The lane column is here and not repeated per section, so there is one copy to keep in step.
A gate whose lane is "none" is excused in `lane-coverage` with a reason, and the reason is
capability or cost — never that nobody got round to it.

**`perf-budget`, `budget-ab`, `warm-ab`, `codegen-equiv`, `counters` and `perf` are the cost
axes, and their mechanics are [performance.md](performance.md)'s.** They answer a different
question from everything else on this page — not whether the engine is right but what it
costs — and the conditions a ratio needs before it means anything are stated there once,
beside the instruments that need them.

### `signature`

The anchor. `bench` must reproduce `tools/signature.golden`.

**The depth is upstream's.** Read it from `SIGNATURE_DEPTH` in `crates/xtask/src/gates.rs`,
never from prose.
The COUNT is upstream's too: the golden equals a pristine upstream build's `Bench:` at the
pin, so a diff is a porting REGRESSION rather than a tuning difference — see
[CONTRIBUTING.md](../CONTRIBUTING.md), "One number, and what a diff against it means".

The gate has to run in well under a minute, because that is the property that decides
whether anyone runs it before pushing. If a change makes it slower, fix the change.

### `lane-coverage`

**A lane that is in no gate is not a lane.** Every step the dispatch table answers to must
run in a workflow, run inside `parity`, or appear in `meta::EXCUSED` with a reason. A new
step joins one of the three or this goes red.

The rule was held by somebody remembering it, and ../mcfish's first run of the mechanical
version found four differentials that had quietly stopped being lanes — `upstream-parity`,
the finish line of that whole port, among them. rfish's first run found one:
**`arch-determinism` ran nowhere**, which is the gate AGENTS.md tells you to run after
touching an NNUE kernel and the only one that can see an ISA-gated divergence, since
`signature` builds the portable arm alone. It is a blocking job in `rfish_parity.yml`, where
both siblings run their equivalent — 90s locally over all five tiers is what makes that
affordable.

Giving a local gate its first lane is where it meets a host it had never met. This one had
only ever run on AVX-512 boxes, so nobody had asked whether a runner could EXECUTE the tier
it builds; the first CI run drew an AMD runner and died on SIGILL at the third tier. See
[`arch-determinism`](#arch-determinism) for what the gate derives from the host.

The excused list is the hole, so it expires in its own direction: a step excused that DOES
run somewhere is reported as a stale excuse, and a unit test refuses an excuse naming a step
the dispatch table no longer has. Two extraction bugs the sibling ports paid for are held
here too — a step named in a workflow **comment** is not a step the workflow runs, and a
word boundary that accepts a hyphen lets `xtask net-fetch` satisfy `xtask net`.

### Two framework checks not ported here

The sibling ports carry two more meta-gates. Neither is ported, and each has a subject here
in `tools/upstream/oracle_counters.py`, so the hole is a gap rather than a design:

- **`tools-smoke`** asserts that a tool no lane invokes still runs. ../mcfish had four such
  tools in `tools/`, one of which had rotted exactly as predicted. rfish has one:
  `oracle_counters.py`, which no workflow and no `xtask` step runs, so a broken copy surfaces
  only when someone next measures with it. The other scripts run in a lane —
  `upstream_oracle.sh` in `rfish_upstream_check.yml`, `oracle_profile.sh` through
  `fingerprint` there, `tools/site.py` in `rfish_site.yml` — and every other tool here IS an
  `xtask` step, which `lane-coverage` covers and the CI lane that checks the engine compiles.
- **`counter-validate`** validates a `perf_event_open` counter against two workloads with
  known bottlenecks, because an instrument is a hypothesis until something confirms it. The
  gates measure with **callgrind**, which counts retired instructions deterministically
  rather than sampling a hardware counter; `oracle_counters.py` reads `perf_event_open`
  counters — cycles, IPC, cache and branch misses — and nothing validates them. What callgrind
  leaves unchecked is stated where it belongs: `perf-budget` measures startup separately and
  gates it on its own tolerance, and the paired A/B reports its spread.

Until one is ported, read a figure from `oracle_counters.py` as unvalidated: its own
refusals — another compiler, another tree or net, a multiplexed counter — are the only checks
it carries.

### A gate that compared nothing must not pass

`no mismatches` is true of an empty corpus, so every gate above whose verdict is a
`failures.is_empty()` can report "0 of 0 match" and exit 0. That is worse than a bare zero:
it does not merely pass having compared nothing, it publishes a comparison it never made.
`runner::compared_something` is the refusal, and `perft`, `golden`, `golden-audit`,
`nnue-check`, `tb`, `arch-determinism` and `fuzz`'s UCI harness are wired to it.

The distinction it draws is deliberate: a **missing** corpus is `Skipped` at exit 2 — the
gate could not run — while a corpus that is present and yields nothing is a rig fault and
goes RED. A filter that matches no test is the same shape one step further out: `cargo test`
calls "0 passed" a success, so `fuzz` asserts its soak actually ran rather than reading the
exit status.

../mcfish 7b2e2e1e found this in a transcript gate that fed both engines an unmatched glob
and counted their identical nothing as agreement; ../zfish 680f71b2 found a step checker
reporting OK while reading 6% of its subject.

**A non-empty corpus does not settle it, because two blank sides compare equal.** Every way
a comparison can fail blanks it — an oracle that dies before its banner, a filter that eats
the output, a golden re-derived against a dead engine — and `""` == `""` scores an agreement.
`golden-audit` refuses a case where both sides are blank, before it tallies either way, and
`golden` refuses a case whose engine printed nothing in BOTH modes: the two failures compose,
since an update writes the blank golden and the check then passes it against the next dead
run. Every case here ends by printing something, so a blank side is a dead engine and never a
behaviour. ../zfish 2d37d17b is the same equality one gate over.

## The local gates, which `parity` does not run

### `negative-control`

**A gate is done when it has been SEEN TO FAIL, not when it passes.** Every gate's power to
detect a defect is an assumption until something breaks the engine on purpose and watches the
gate go red, and a gate that has quietly stopped being able to fail is invisible — it reports
success, which is what everyone was hoping for. ../mcfish found two in one month: an empty
transcript corpus scored as agreement, and a docs check that read no subject.

One representative mutant per gate, and `MUTANTS` in
[`crates/xtask/src/meta.rs`](../crates/xtask/src/meta.rs) owns the set — the rows are not
listed here, because a list a gate computes drifts and reads exactly like one that has not.
Each row applies one behavioural mutation, requires the named gate to exit non-zero, restores
the file, and the run ends by rebuilding and running `signature` green: the tree is proven
clean by running a gate, not by asserting it.

```sh
cargo xtask negative-control    # ... of ... gate(s) detected their mutation, tree restored
```

**Perturb the value, do not remove the bound.** A mutant aimed at an evaluation must leave
the search a ceiling, or the experiment cannot end — ../mcfish's first NNUE mutant inverted an
activation clamp, which handed the search an evaluation with no ceiling, and the gate ran past
900s twice without returning a verdict. The row here scales the output instead: the engine
stays a sane engine searching a different tree, and the gate answers in seconds. A timeout is
therefore a **rig fault**, never a detection — crediting a gate for an experiment that never
finished is worse than not running it.

Three ways the rig can be wrong, and all three refuse rather than return a verdict: a `find`
string that has rotted (the tree is never mutated, the gate greens, and that reads as "the
gate failed to detect it"), a mutation the compiler rejects (not behavioural), and a selector
naming no row (mutated nothing, proved nothing). The restore runs from a `Drop` guard, so an
error or a panic anywhere in the run still puts the sources back.

It is **local and in no lane**: it edits tracked sources and rebuilds per row, so it cannot
share a checkout with anything. Run it when a gate is edited.

**Being in no lane is what makes a rotted row expensive**, and the refusal above does not fix
that on its own: a rig fault is only reported to whoever runs the rig, so an engine rename can
leave a gate unproven for as long as nobody does. `async-check`'s row named a `"quit"` match
arm the reader had replaced, and the row sat dead through nineteen days of green `parity`
runs. `meta::tests::every_mutation_still_matches_the_file_it_targets_exactly_once` closes
that: it reads each row's file and requires the pattern exactly once — the runner replaces
*every* occurrence, so an ambiguous pattern mutates more than the row describes — and checks
the row's gate is still a step. It costs a file read per row and runs inside `test`, which
`parity` runs, so the rot is reported by the cheap gate and not only by the expensive one.

### `mutants`

**It runs on GitHub, never locally.** `rfish_mutants.yml` starts it on a push to `main` and on a
pull request, and by hand for any other range:

```sh
gh workflow run rfish_mutants.yml -f base=REF     # the engine code changed since REF
```

Each edit is a build and a test run, and an edited loop can take all the memory of the machine it
runs on. `cargo xtask mutants` therefore exits 2 wherever `GITHUB_ACTIONS` is not set, and
`crates/xtask/tests/mutants_refuses.rs` holds that.

**Work on the step itself is tested locally**, with one edit in place of all of them:

```sh
cargo xtask mutants --trial --base REF     # the first edit of the change since REF
cargo test -p xtask                        # how the step reads its lists and judges them
```

A trial runs the whole step: the diff, the tests on the unedited tree, one edit, the verdict. Each
process of the edit may take 8 GiB of address space, so a loop that allocates without end dies
there. The limit is the shell's `ulimit -v`, which Windows lacks.

`negative-control` breaks the engine where somebody chose to, once per gate. This step breaks
it in every way [cargo-mutants](https://mutants.rs) knows, on the lines a diff touched: an
operator swapped, a function that returns its default. It runs the unit suite over each edit,
then `signature` and `golden`, in a copy of the tree. An edit that leaves all of them green is
a line nothing holds, and the answer is a test.

An edit may also change nothing a test could see: it computes the same value, or it moves only
the cost. [`tools/mutants_accepted.tsv`](../tools/mutants_accepted.tsv) keeps those, a line
each with the reason. It expires in both directions, like the other lists here: a line whose
edit a test now notices is a finding, and so is one whose edit the tree no longer has.

**The step runs the same tests on the tree as it stands first**, and refuses if they are red.
Over a red tree every edit fails, and all of them would read as noticed. `cargo-mutants` has a
first run of its own and it is switched off, because it covers the edited crate alone: it
leaves out the two gates that run the engine, and sets a time limit too short for them.

**An edit that hangs the engine counts as noticed.** `negative-control` calls that a rig fault
because its rows are chosen to end; these are not chosen, and a lane whose engine never
answers is red.

The whole engine has thousands of edits and each costs a build, so the step takes a diff.
`rfish_mutants.yml` gives it the push, or the pull request, in four shares. A pull request
that moves code without changing it is slow for the same reason: every moved line is in the
diff.

### `arch-determinism`

Every enumerated tier must bench the anchor. It builds the engine once per tier into
`target/arch/<tier>` and drives `bench` at the signature depth.

**`signature` cannot stand in for it.** That gate builds at the default arch, so it exercises
the portable arm and nothing else, while the NNUE kernels are `std::simd` and the tier decides
how each lane operation lowers — a saturation or a narrowing that behaves differently at 512
bits produces a different tree with every other gate green. Run it after touching a kernel,
and before adding a tier: that is what makes a new rung a checked change.

Outside `parity` because it is five release builds, and a blocking job of its own in
`rfish_parity.yml`. All five reproduce the anchor today, including the three AVX-512 rungs.

**A tier BUILDS anywhere and BENCHES only where the host can execute it.** A build at
`-C target-cpu=skylake-avx512` emits AVX-512 whatever the machine doing the building is, so
driving that binary on a box without AVX-512 raises SIGILL before the first node — a fact
about the host, not a verdict on the anchor. The gate therefore derives its executable set
from the host's own `target_feature` list, the same one `native` resolves through, builds
every tier regardless (a tier that stops compiling is still caught), and NAMES the tiers it
left unbenched:

```
  avx512 (skylake-avx512): BUILT, NOT benched — this host lacks avx512f, avx512bw, …
```

A host short of the top tier reports SKIPPED and exits 2, because the anchor is unasserted
for the tiers it could not drive. `--host-tiers` accepts that reduced coverage and passes,
still printing the hole. **The hosted CI fleet is mixed** — an AMD runner has no AVX-512 —
so the lane passes the flag, and the lane's first run had already died at the third tier
without it. The flag expires by itself: a runner that gains AVX-512 benches all five and it
stops excusing anything. Full five-tier coverage is a LOCAL run on an AVX-512 box, which is
the run to make after touching a kernel.

## Running the engine

**From the repository root or from `resources/`.** `nnue::search_paths` looks for the net
in the working directory and a `resources/` below it, then in the executable's directory and
a `resources/` below that, so a run from anywhere else finds none, says so in one
`info string` line, and searches on the classical scaffolding — an unrelated number that
looks entirely plausible. `runner::drive` runs every gate from `resources/`; a hand-run
measurement must start where the net is found too. `perf-budget` asserts the
`NNUE evaluation using …` line for the same reason: a budget measured without a net is a
budget for the classical fallback.

## Build tiers

The **default** build sets no `-C target-cpu`, because the bench anchor has to be
reproducible on a machine nobody here owns, and `target-cpu=native` silently changes which
vector width the NNUE loops autovectorise to.

`cargo xtask build --arch <tier>` sets it per tier, through the child process's environment
rather than by mutating this process's — so a later gate in the same `parity` run cannot
inherit it.

**A perf number without its tier is not a number.**

### A flag the step does not read is REFUSED, not ignored

Every flag reader in `xtask` is `arg_value`/`has_flag`, which scan the whole argument vector
for a literal and fall back to a default when they do not find it. Unchecked, `--teir avx2`
completes, exits 0, and reports a number measured at the default tier — under a heading
naming the tier it resolved rather than the one it was given. `STEP_FLAGS` in
`crates/xtask/src/main.rs` declares what each step reads
and `check_flags` refuses the rest before the step runs, because a step that reaches its own
defaults has already decided what to measure.

Three unit tests hold it, and each was seen to fail on its own mutation: the table names
only steps `dispatch` still has, every flag the sources read is declared somewhere, and the
refusal itself is exercised as a pure function. The second is the direction the table cannot
police alone — a step that gains a flag nobody declares would be refused its own documented
usage.

Positionals are deliberately not policed: `bench` forwards them to the engine,
`golden-audit` takes case names and `negative-control` takes gate names, so there is no
shared rule to apply.

../Stockfish `refish` ed4d420a is the same class at a different site. Its `perfbudget.sh`
stops reading options at the first positional, so a flag written after one is dropped —
position cannot matter here, because the readers scan the whole vector, and what was missing
was any question about whether the flag was known.

### The tiers are enumerated, and `native` only SELECTS one

`TIERS` in `crates/xtask/src/perf.rs` owns the table; this copy is not checked against it.

| tier | `-C target-cpu` | upstream `ARCH=` | callgrind |
|---|---|---|---|
| `sse41` | `nehalem` | `x86-64-sse41-popcnt` | yes |
| `avx2` (default) | `haswell` | `x86-64-avx2` | yes |
| `avx512` | `skylake-avx512` | `x86-64-avx512` | no |
| `vnni512` | `cascadelake` | `x86-64-vnni512` | no |
| `avx512icl` | `icelake-server` | `x86-64-avx512icl` | no |

`--arch native` / `--tier native` reads the host's `target_feature` set from rustc and names
the highest tier the box can run, printing which. **It never compiles
`-C target-cpu=native`**, and that is the whole point: such a build carries tuning and ISA
extensions no tier label records, so two hosts reporting the same label ship different
binaries and every per-tier number — budget rows, instruction ratios against the oracle, an
Elo standing — is a comparison across builds that cannot be reproduced anywhere.

The cost is real and belongs next to the benefit: a fixed-flag tier gives up whatever the
host-tuned build was worth, and buys a number that can be reproduced on any host of that
tier. ../mcfish 9f330a15 measured **+1.38%** for the same trade, and its history is the
argument for taking the cause rather than the symptom — it first keyed its budget rows by
the resolved host CPU, which records host-specific codegen instead of removing it. ../zfish
resolved `native` this way from the start.

**A tier is not free to add: `signature` cannot see an ISA divergence.** It builds at the
DEFAULT arch, so it tests the portable arm and nothing else, while rfish's NNUE kernels are
`std::simd` whose lowering the tier decides. `cargo xtask arch-determinism` builds every
enumerated tier and holds each to the anchor — that is what makes adding a tier a checked
change rather than a hopeful one. All five reproduce the anchor today.

**Add the rung on a host that can EXECUTE it.** The gate benches only the tiers the host
can run, and passes in CI over the reduced set the runner allows, so a new AVX-512 rung
added and checked on a runner without AVX-512 is a rung nothing benched. The gate names
what it left unbenched for exactly this reason — read that line, do not read the exit code
alone.

`cargo xtask build --arch <tier>` and `perf --tier <tier>` resolve through **one** table,
through `perf::target_cpu_for`, so `--arch` takes the tier vocabulary every measurement is
quoted in — `sse41`, `avx2`, `native` — and refuses an unknown tier by listing the known
ones. A raw `-C target-cpu` there would send `--arch avx2` into rustc, to die naming neither
the flag nor the tier.

## Resyncing to a newer upstream

### `sync-status` — the pin, read in both directions

`tools/upstream/UPSTREAM_BASE` names the commit rfish claims to match, and everything
differential here comes from `../Stockfish`: `tools/upstream/upstream_oracle.sh` builds the
oracle from `git archive` of the pin out of that clone's object store, and every by-hand read
of upstream source reads its working tree. The first needs only that the golden CARRIES the
pin; the second needs the checkout not to be behind it. How far upstream's *master* has moved
is a different question, and the drift job below answers it.

**The two directions are not the same finding.** A checkout **ahead** of the pin is normal —
upstream moved, the port has not followed — and prints the commit list, which is the re-port
worklist. A checkout **behind** the pin is a defect in the workspace and goes RED: it is the
golden, so every grep of it answers from source this tree has already ported past. Counting
only the first direction reports that state as "in sync", which is worse than silence — it
asserts the thing a reader would otherwise go and verify. A pin the golden does not contain is
red for the same reason: "0 commits behind" for a SHA nobody can resolve is a drift report
over nothing.

It runs in the weekly `rfish_upstream_check.yml`, in the `fidelity` job after the oracle
build. The golden there is a fresh clone of upstream's master, so the step asserts that the
clone carries the pin and prints the commits past it.

**rfish has no `UPSTREAM_TARGET`, deliberately.** ../mcfish carries a second pin because it is
mid-catch-up and needs to name the commit it is aiming at while the base says what it matches
today. A sync here is atomic: the base advances, and `tools/signature.golden` with it when the
bench moves, in one commit, and a sync that cannot land bit-exact is a bug report rather than
a sync. There is no
catch-up state for a second pin to describe, and a file with no role is scaffolding this tree
deletes rather than adds.

### Four things to get right when the pin moves

Each of these would otherwise produce a green gate over a wrong engine:

- **Land one upstream commit per commit, and check each against upstream built at THAT
  commit.** Not against the old pin, and not only at the end. Two search changes landed
  together cannot be attributed when the node count is wrong, and building the oracle once
  at the end hides which change moved what.
- **A commit with no counterpart is a RESULT, not a gap to skip silently.** Every sync so
  far has carried some: LoongArch intrinsics and a shared memory implementation rfish cannot
  have, an upstream CI matrix this repository does not run, a prefetch behind a nightly
  feature this tree does not enable. Each still earns a commit that advances the pin and says
  why nothing else moved. Record them in the commit body; a reader who cannot tell "ported" from "did not apply"
  has to redo the analysis.
- **The oracle is found by commit, never by filename or timestamp.** A binary left over from
  the previous pin compares the new engine against the old upstream while reporting a clean
  pass. `tools/upstream/upstream_oracle.sh` keys a build by the commit it was made from and
  installs it only once it benches that commit's own `Bench:`, so a differential gate finds
  the pin's build or finds none.
- **A golden pins THIS engine, so it cannot see a divergence from upstream: ADJUDICATE it.**
  `cargo xtask golden-audit` drives upstream through the same cases and diffs. It found three
  real differences the goldens had been recording as correct for as long as they existed, and
  `search.golden` once recorded a `bestmove` with no ponder move, green every run, while
  upstream printed one — `extract_ponder_from_tt` had never been ported. Re-derive with
  `golden-audit --write`, which writes upstream's bytes; `golden-update` refuses, because it
  would record whatever rfish does.

**Driving the oracle needs a driver that waits.** Upstream runs `go` on a separate thread and
treats end-of-input as `quit`, so a script that writes every line at once and closes stdin
truncates the search and collects a `bestmove` from a search that never finished — which
reads as a divergence that is not there. Send a line, and after a `go` read until `bestmove`
before sending the next.

## CI

`.github/workflows/rfish_parity.yml` runs the same gates this page describes, on Linux, macOS
and Windows. Nothing in CI is a gate that does not exist locally, and nothing local is
weaker than CI — a contributor who runs `cargo xtask parity` and sees green should not be
surprised by the merge gate.

The workflow files are named for the port and then for what they gate, as `../zfish`'s
are: **the file name and the displayed name are read in a list of four repositories' runs**,
and `CI` says only that a repository has some. Job names carry the platform for the same
reason — a red `test` says nothing a reader can act on, where `macOS aarch64 test` names the
one architecture no other lane covers. A lane with no platform twin is named for what it
proves instead, because there is no sibling lane to tell it apart from: `Deep perft against
the reference counts`, `Detect upstream drift`, `Fidelity against the pinned oracle`. The
fuzz matrix names the HARNESS for the reason the `test` matrix names the platform, which is
the one the fuzz section below turns on.

Job **ids** follow the same rule one level down, and where all three ports run the same lane
they spell it the same way: `parity`, `tsan-race` and `valgrind` are identical in
`rfish_parity.yml`, `zfish_parity.yml` and `mcfish_parity.yml`. That is worth the churn only
because these three files get read side by side — a session that fixes a lane in one port
almost always has to check the other two, and `gates` against `parity` is a rename to hold in
your head for nothing. Where the lanes genuinely DIFFER the names still do: `lint` runs four
gates rather than the siblings' single formatter, and mcfish annotates the compiler
(`parity (clang)`, `parity (gcc)`) because it gates two. `fidelity` keeps its own name for
the opposite reason — mcfish's `upstream-nodes` is the nearest thing either sibling runs and
zfish has no equivalent, so there is no two-of-three spelling to converge on.

**Renaming a lane is cheap HERE, and check both halves before assuming it is cheap again.**
A job id is named by a `needs:` edge, from inside the same file; a displayed name is named by
a REQUIRED STATUS CHECK, from the branch protection rules, and orphaning one leaves the
branch waiting forever on a check that will never report. The one `needs:` edge here is
`rfish_site.yml`'s `deploy` on `build`, no lane in `rfish_parity.yml` is named by one, and
`main` is unprotected — `gh api repos/:owner/:repo/branches/main/protection` answers
`404 Branch not protected` — so both renames touched nothing but the rows of this page.

Every lane, which is what the file has rather than the ones worth mentioning:

| Lane (job id) | Displayed as | Runs |
|---|---|---|
| `lint` | Format, clippy and the unsafe gate | `fmt`, `clippy`, `unsafe-lint`, `docs-lint`, and `commit-lint` over a clone with the history |
| `zizmor` | Workflow audit (zizmor) | `uvx zizmor==1.33.1 .github/`, online audits included |
| `actions-lock` | Actions lockfile | `gh actions-lock --verify` |
| `test` | Linux x86-64 / macOS aarch64 / Windows x86-64 test | `cargo xtask test` on three platforms |
| `parity` | Linux x86-64 parity | `net`, `tb-fetch`, `perft`, `golden`, `signature` on Linux |
| `tsan-race` | Linux TSan race gate | `net`, then a four-thread search under ThreadSanitizer |
| `valgrind` | Linux valgrind memcheck | `net`, `build`, then the binary under memcheck |
| `arch-determinism` | Every tier builds, and every tier the runner can execute benches the anchor | `net`, then `arch-determinism --host-tiers` |

**There is no cross-build lane.** It ran `cargo check --target` for
`aarch64-unknown-linux-gnu` and `x86_64-pc-windows-gnu`, to catch a `cfg` creeping into
engine code, and the `test` matrix already compiles and tests the engine natively on aarch64
(macOS) and on Windows. The engine's only platform conditionals are `cfg!(windows)`, for the
`SyzygyPath` separator, x86 `target_feature`s, and the pointer width the compiler line
reports; each reads the same on windows-gnu as on the Windows row, and on aarch64-linux as on
the macOS row, so the lane checked nothing those
rows do not run. Every lane reads its toolchain from `rust-toolchain.toml` rather than naming
a channel, because that file overrides whatever the action installs: a hard-coded channel
installs one toolchain and silently runs another.

`cargo xtask tb-fetch` downloads the 3-man Syzygy set — ~26 KiB, ten files — into
`resources/syzygy/`, and KPvKP — ~300 KiB — into `resources/syzygy4/`, and CI caches both
keyed on the fetcher, which is how both sibling ports carry their 3-man set. KPvKP is this
port's addition and lives apart so that nothing reading the 3-man directory moves: it is
the smallest table that REMAPS its DTZ values and the smallest symmetric pawnful one, and
`tb` differences it through `tools/cases/tb4.fens`. `tb-fetch 5` adds the 5-man set
`../mcfish`'s parity lane fetches — KNNvKP, KNNvK and KNvKP, 24 MB — into
`resources/syzygy5/`, for the `tbcursed` golden case; the parity, mutants and upstream-check
lanes fetch it, the fuzz lane does not. It verifies each
file's MAGIC NUMBER rather than the HTTP status alone: a mirror that answers a missing file
with a 200 and an HTML error page would otherwise be stored as a table and fail much later
inside the decoder, reported as a corrupt file rather than as a bad download.

Without it the tablebase-dependent golden cases skip in CI, and a case that can only skip
there is a case nobody notices breaking. `tb` itself stays out of the push lanes, because
it needs a pristine upstream BUILD as well as the data.

**The fetch is BEST EFFORT in every lane**, as `../mcfish` runs its own: a tablebase mirror
is not this project's dependency to be held hostage by. `tb-fetch` installs every file it
can and exits non-zero naming the rest, the step is `continue-on-error`, and the gates then
narrow exactly as they do on a developer's machine: a golden case whose set is incomplete
SKIPS and says so, and `tb` drops that set's corpus and names, in red, the probes it left
UNEXERCISED, each also as a `::warning::` on the run page. A set's directory exists after
a failed fetch, so both ask for its FILES. The cache is restored and saved in separate
steps, so only a COMPLETE fetch is ever saved — a key that hits is never saved again, so a
cached partial set would stay pinned until the fetcher changed — and every download is
bounded in time, because a mirror that stalls would otherwise hang the step into the
JOB's timeout, which `continue-on-error` cannot absorb.

The push lanes also carry `tsan-race` and `valgrind`, which both sibling ports gate on too.
**`forbid(unsafe_code)` is not an answer to either.** It rules out the
pointer mistakes a C++ port has to fear and rules out nothing about ATOMICS: the shared
table, the stop flag and the node counters are `Relaxed` by design, and an ordering that is
too weak is a logic bug the type system is happy with. `cargo xtask tsan` runs a four-thread
search under ThreadSanitizer — one thread would instrument the same code and observe nothing.

`-Zbuild-std=std,panic_abort` is not optional there. This toolchain refuses to link an
instrumented crate against an uninstrumented `std`, and `panic_abort` has to be named because
the release profile sets `panic = "abort"` — without it the build fails on a duplicate lang
item rather than on anything to do with sanitizers.

`rfish_mutants.yml` runs `mutants` over the engine code a push or a pull request changed, in
four shares, and does not start when that code is as it was.

`rfish_perft.yml` is a nightly gate: the merge lane's perft table stops at depths that keep a
push fast, and a movegen bug past those depths would sail through every one.

`rfish_site.yml` builds the documentation site on a push to `main` or `github_ci`, and a push
to `main` deploys it to GitHub Pages. `tools/site.py` refuses an `llms.txt` manifest apart
from the nav or the index table and writes `site-src/`, then `zensical build --strict` builds
it, failing on a dead link, a missing anchor or a page off the nav ([writing.md](writing.md)).
It runs no `cargo xtask` step, so `lane-coverage` has nothing to read in it.

`rfish_upstream_check.yml` runs weekly rather than on push. Its `upstream-check` job fetches
upstream's master and reports how many commits the pin in `tools/upstream/UPSTREAM_BASE` is
behind, with the subjects of what is missing. It is DETECTION only and never gates: a red
merge button for upstream having moved would block work that has nothing to do with it.

It exists because the gap is invisible between sessions. This port sat five commits behind,
across a search retune and an NNUE change, until someone compared by hand -- and two of the
five moved the bench signature. Both sibling ports carry the same workflow; this one was
added after that lesson rather than before it.

A pin upstream's history does not contain fails the lane loudly, because "0 commits behind"
and "that SHA does not exist" are indistinguishable in the count alone.

Its `fidelity` job asks a DIFFERENT question — not "has upstream moved" but "is rfish still
faithful to the pin it already claims to match" — and runs the gates that need an upstream
BUILD and therefore cannot live in a push lane: `nnue-check`, `tb`, `golden-audit`,
`upstream-nodes` and `fingerprint`, after `sync-status`, and ends by building the
`oracle --tier avx2` cost variant so that command cannot rot between measurements. The file
is the list; read it there. `upstream-nodes` is the strongest fidelity probe here, because
`signature` pins one fixed list, the goldens pin fixed scripts and `nnue-check` pins a fixed
FEN file, while a position reached by random legal play appears in none of them.

The oracle for that job is `tools/upstream/upstream_oracle.sh`'s default build at the pin:
the gates look for that commit and no other.

### The fuzz lane

`rfish_fuzz.yml` runs on a nightly schedule rather than on push. It runs
`cargo xtask fuzz`, which drives three harnesses: mutated UCI text at the shipped binary,
random legal positions through the real search in-process, and mutated table bytes at the
Syzygy decoder. Three harnesses because they fail differently. Subprocess fuzzing spends
a mutation's budget on the PARSER and never reaches the search behind it, which is the lesson
../mcfish records in `3993c291` when it added its own in-process harness beside its UCI one;
and neither of those two ever reaches a **file**, which is the only input here that no part of
the process vouches for. Both sibling ports fuzz the table parse — ../mcfish with a dedicated
lane, ../zfish with its own targets — and rfish lacked it until the decoder had already
shipped as verified. It found six panics on its first afternoon, and a seventh on the nightly
lane three days later — the residue of one of the six, which had been bounded against the
wrong half of the field it validated. The list, and the rule that decided between refusing
and clamping each one, are in [docs/tablebases.md](tablebases.md). **That seventh is
the argument for the schedule**: it was reachable from a corrupt file on the day the lane went
green, and no gate in `parity` looks at a file nobody wrote a case for.

The workflow runs them as **three jobs from a matrix, each with the whole budget**, which is
the shape ../mcfish's fuzz workflow uses and for its reason: the three run at throughputs
orders of magnitude apart, so one shared budget is really a budget for the fastest of them.
Separate jobs also mean a red UCI run still lets the other two spend their time, and the job
name says which harness failed without opening a log. `cargo xtask fuzz <seconds> all` is the
local single-process form, and there the budget IS divided three ways.

The tablebase job fetches the 3-man set and KPvKP with `cargo xtask tb-fetch`, cached, and
`continue-on-error` — a mirror outage must not fail a fuzz job. Without tables the soak SKIPS
and prints that it did, which is a visibly weaker run rather than a false green.

It is NOT a merge gate. A clean run means "nothing failed inside that budget", never "there
is nothing to find", and that is not a statement a merge should block on. The step prints the
seed it used, and the workflow takes a seed as a dispatch input, because the value of a fuzz
run is a reproducible failure.

**The search half is not libFuzzer, and cannot be.** `libfuzzer-sys` is a dependency where
the engine crate has none, and its `fuzz_target!` expands to a `#[unsafe(no_mangle)]` export
that `forbid(unsafe_code)` rejects. What replaces it is a seeded PRNG walk, which loses
coverage guidance and keeps the part that finds bugs here: real positions off every golden
and bench list. It runs under the `gate` profile, so `debug_assert!` and `overflow-checks`
are both on — this port's equivalent of the sanitiser build the sibling fuzzes under.

**What it checks, beyond "did not crash".** ../zfish carries eight fuzz targets in
`src/engine/board/fuzz_targets.zig` and the interesting ones are not the search — they are
board invariants a crash-only fuzzer would walk straight past. Ported here:

| invariant | why a crash-only run misses it |
|---|---|
| make then unmake restores the key, the board, the ep square, the clock and the checkers | nothing crashes; the position is just quietly wrong afterwards |
| a whole line unwinds to the position it started from | a key that desyncs and RESYNCS passes every per-ply check |
| the legal list holds no null move and no duplicate | a duplicate is not a crash and not a wrong perft count — it is a move searched twice |
| the move count is the same after making and unmaking every move | catches a state restore that is close but not exact |
| a nonsense FEN is rejected or accepted, never a panic | the parser is untrusted input; a GUI can send anything |

The make/unmake checks run per MOVE, not per line, so a category-specific fault — castling,
en passant, a promotion — is attributed to the move that caused it. AGENTS.md lists key
identity among the four bug classes that cost this port the most, and notes that all four are
invisible to perft: perft counts leaves, so a key that desyncs and resyncs is exactly what it
cannot see.

**The harness was checked against an injected defect**, not just observed to pass. Making
`undo_move` leave the fifty-move counter one too high fails
`make_and_unmake_restore_the_position_exactly` and names the move: `ply 0: the fifty-move
counter moved over a2a3`. A green fuzz target that has never been shown to go red is a
decoration.

**A `go` with a malformed argument is rejected whole, as upstream rejects it.** Seed 999,
`go value Hash binc isready SyzygyPath`, is the input that showed it: a key with no usable
value fails the command rather than searching unbounded. `Engine::parse_limits` reads each
value at upstream's own width, key by key — `i64` for the clocks, `i32` for `depth`,
`movestogo`, `mate` and `perft`, `u64` for `nodes` — because the width is the accept/reject
boundary a GUI can observe: `movestogo -5` is accepted there, `depth 3000000000` and
`nodes 99999999999999999999` are rejected for overflow. The error line is byte-identical to a
pristine upstream build's, diffed rather than eyeballed.

**How the step delivers its stops, and why it is not a knob.** One `stop` per line of the
burst, each after a pause. A burst can start SEVERAL unbounded searches — `go infinite`,
`go mate 1`, or a bare `go` with no limit — and the commands queued behind the first are not
dispatched until it returns, so each needs a stop that arrives while IT is the one running.
Writing them all at once puts every one in the buffer before the first search starts, where
they collapse into the single flag that search consumes, and the second unbounded `go` then
runs forever. A pristine upstream build does exactly the same on exactly the same input —
verified, both hang — so this is the shape of the protocol rather than a defect in either
engine.

Worth stating because the unpaced form LOOKS fine: it stays green for fifty-odd scripts and
wedges somewhere past three hundred. A fuzz step is only ever run to its budget in the
nightly job, so a harness bug that needs 300 scripts to show up is one a developer running it
for thirty seconds will never see. Run it at the scheduled budget before believing it.

**A buffered `stop` has to end an unbounded search.**

  printf 'position startpos\ngo mate 1\nstop\nisready\nquit\n' | ./stockfish

Upstream answers, and so must rfish. The hazard is structural rather than a parse bug.
Upstream reads and dispatches on ONE thread, so its `go` is fully dispatched before the next
line is looked at. rfish reads ahead on a reader thread -- which is what lets a `stop` reach a
search already running -- and that same read-ahead means the reader requests the stop BEFORE
the main loop has dispatched the `go`, so anything that cleared the flag when the search
starts would drop it. A `stop` that arrives after the search starts is the easy case.

So the clear is split from the reset. `SharedState::reset` leaves the stop flag alone;
`clear_stop` owns it, and is called at the earliest point that OBSERVES a search command.
There are two such points:

| entry | who clears |
|---|---|
| the shipped binary | the input reader, when it reads a `go` or `bench` line |
| a direct `Engine::handle` — tests, golden harnesses | `cmd_go` / `cmd_bench`, gated on `reader_owns_stop` |

Doing it in both would race the reader and undo a real `stop`; doing it in neither leaves a
stale one to truncate the next search.

A third clear closes the loop: `ThreadPool::search` drops the stop it raised to bring its own
helpers home, at the END of the search. Without it, a `go` following a `go` inherits the
previous one's stop and returns at depth zero.

Verified against a pristine upstream build across six orderings — buffered `stop` after
`go mate 1` and after `go infinite`, a delayed `stop`, a plain bounded `go`, an idle `stop`
BEFORE a `go` (which upstream ignores, and so must this), and two `go`s back to back. All six
agree.

There is no `msrv` lane. It ran `cargo +<rust-version> build` and cannot pass while the
engine enables `portable_simd`, which no stable channel accepts.

`pre-commit` wires the fast half of the same set to run before a commit exists.

### Things about CI that are easy to get wrong, and were

**`rust-toolchain.toml` beats whatever the workflow installs**, and that is the whole design
rather than a trap to route around. Every lane reads the channel OUT of that file and hands it
to `.github/actions/setup-rust`, so the toolchain it installs is the toolchain that runs.
Hard-coding a channel in the workflow instead would install one and silently run another,
with that other one's components.

**The toolchain comes from rustup, not from an action.** Every third-party action here runs
the commit the workflow lockfile names for its tag (below), and that holds only while the tag
stays where the lock was taken. A toolchain action that publishes one moving tag —
`dtolnay/rust-toolchain` moves `v1` on every upstream change — falls off its locked commit at
the next upstream commit, and the `actions-lock` job then fails every push until somebody
relocks. `.github/actions/setup-rust` runs what such an
action runs: `rustup toolchain install` with the minimal profile, the components a lane
names, and a retry for the one failure the release server produces while it
publishes, then `rustup default`, with incremental compilation off. The runner carries
rustup, so no third-party commit sits between it and the compiler, and no tag is left to
drift. Lanes name it as `$/.github/actions/setup-rust`, the form `zizmor`'s
`self-repository` audit asks for.
`no_lane_installs_its_toolchain_through_a_third_party_action` in `crates/xtask/src/meta.rs`
fails on a toolchain installed by any third-party action, under `cargo xtask test`.

**The workflows are audited like the code.** Every third-party `uses:` names a release tag,
and `.github/workflows/actions.lock`, which `gh actions-lock` writes, names the commit each
tag resolved to when it was locked and the repository behind it; the runner runs that commit
and refuses one only a fork carries. The `actions-lock` job reads the file against the
workflows and upstream with `gh actions-lock --verify`, so a `uses:` with no entry, or a tag
moved off its commit, fails there; after a change to a `uses:`, run `gh actions-lock` to write
the entry, and nobody edits the file by hand. Every checkout sets `persist-credentials: false`
— no job pushes, and every clone here is of a public repository — and no `${{ }}` expression
is spliced into a `run:` script: a dispatch input reaches its command through `env:`, as the
fuzz lane's budget and seed do. The `zizmor` job holds both with `uvx zizmor==1.33.1
.github/` and the job token for the online audits, and reads the lockfile, taking a tag it
locks as pinned; the version is pinned so a zizmor release cannot redden an unchanged tree.
`.github/dependabot.yml` proposes action updates, and the docs group's `uv.lock`, weekly and
seven days after a release, the setting zizmor's `dependabot-cooldown` audit reads. Every job
names its image — `ubuntu-26.04`, `macos-26`,
`windows-2025` — rather than a `-latest` alias, so no image moves under a lane.

**The toolchain is read with `sed`, not `grep -oP`.** `-P` is a GNU extension. macOS ships
BSD grep, which rejects the flag outright, and Git Bash on Windows is frequently built
without PCRE. The step runs in the three-OS `test` matrix, where `grep -oP` breaks two of
the three rows; a lane that runs only on Linux would never show it. A shell one-liner that
has only ever run on Linux is not portable, it is untested.

**The declared MSRV is documentation, not a gated property.** `Cargo.toml` says 1.88
because 1.87 rejects the `let` chains in the move picker, the network path search and the
tablebase registry. It does NOT mean a 1.88 toolchain can build this — none can, because of
`portable_simd`. The number is kept for two reasons: clippy's lint set is MSRV-aware, so an
API stabilised after it stays suppressed until it moves, and it still records which stable
features the source leans on. Nothing verifies it; treat it accordingly. The real
requirement is the dated nightly in `rust-toolchain.toml`.
