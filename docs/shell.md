# The shell

`crates/rfish/src/` — the UCI transport, the option model and the benchmark. The binary is
named `stockfish`.

Golden: `Stockfish/src/uci.cpp`, `ucioption.cpp`, `engine.cpp`, `benchmark.cpp`.

## This is the only place with I/O

The engine crate reads no standard input and writes no standard output. The shell
implements `InfoSink` and turns the search's reports into `info` lines. The split is a
crate boundary, so it is checked by `cargo build` — see
[architecture.md](architecture.md).

`Engine::handle` takes the output stream as an argument rather than writing to `stdout`
directly, which is what lets the whole UCI surface be tested by driving a script into a
`Vec<u8>`.

## `options.rs` — the option model

The option table is the **engine's public surface**: the `uci` handshake prints it verbatim,
a GUI configures the engine through it, and `tools/handshake.golden` pins it byte for byte.
Adding, renaming or reordering an entry is a protocol change, not a refactor.

**Declaration order is handshake order.** The map is keyed by name, so each entry carries
the index it was declared at and `iter_declared` sorts by that — a plain `BTreeMap` walk
would print alphabetically, and the golden pins upstream's order instead.

Two behaviours worth knowing:

- A `spin` out of range is **rejected, not clamped**, as upstream's `Option::operator=`
  rejects it: the option keeps its previous value and nothing is printed. Clamping is not the
  gentler version — `Threads 1025` would become 1024 workers, a value the engine is meant to
  ignore turned into one of the largest allocations it can make.
- An empty string is sent as `<empty>`, and `<empty>` sets it back to empty. A bare
  `default` with nothing after it is what several GUIs choke on.

Setting an option is not just recording it: `Hash` reallocates the table, `Threads` resizes
the pool, `EvalFile` reloads the network, `SyzygyPath` rescans — and so do `ucinewgame` and
`Clear Hash`, which forget the game and then report the tables found again. **An option the
engine records but never acts on is worse than one it does not declare**, and none are in
that state: the handshake matches a pristine upstream build name for name and in order, and
every name on it changes what the engine does.

The values the SEARCH reads travel as one `SearchOptions` block rather than as loose
parameters. The engine crate cannot see this option model — that is the zone boundary
working — so the alternative is a growing argument list, and a declared struct at least
makes the set of options the search depends on something a reader can look up instead of
grep for.

**`export_net` answers as a build with no embedded net**, which rfish is: `No embedded network
to export`, with or without a file name, and no file is written. Upstream's command writes out
the net embedded in its binary and prints that line when there is none (5266764b1). rfish has
no network writer, and so no round-trip gate: there is nothing for one to check.

## `bench.rs` — the benchmark

The total node count `bench` prints is the engine's **signature**. Four facts decide it,
and every one is load-bearing: the entry list, the depth, the `Threads` and `Hash`
settings, and the fact that the table is cleared **once** before the whole run rather than
once per position — the table and the history block carry across positions.

**An entry is not always a FEN.** Upstream's list is verbatim here, and it contains:

- `setoption name X value Y` lines, executed as commands. `UCI_Chess960` is toggled around
  the 960 block this way, and dropping those lines would make the 960 positions parse under
  the wrong castling dialect — they would be rejected, and the node total would silently
  shrink.
- FENs with a trailing `moves <uci>...`, where the searched position is not the one written.

Treating every entry as a bare FEN silently drops both. A test asserts every entry parses
and every trailing move is legal.

## `speedtest.rs` — "how fast is this box"

Upstream's `BenchmarkCommand`, and **not** a second `bench`. The two measure different
things and share no number: `bench` fixes a DEPTH over 51 positions and its node total is
this repository's bit-exactness anchor, so it must not move; `speedtest` fixes a TIME over
five real games — 258 positions taken from upstream byte for byte — and reports throughput,
so its numbers move with the machine and pin nothing. A change costing 3% of nodes per
second is invisible to one and is the entire subject of the other.

**The schedule is the part that had to be exact.** Each ply is worth `50000/(ply+15)` ms,
the 258 terms are summed, and the total is scaled to the requested duration — and upstream
sums into a `float` while the fit itself is `double`, then truncates the product to an
integer millisecond. Reproducing those widths is not pedantry: an `f64` accumulator
diverges at `speedtest N M 579`, where five positions come out a millisecond short and the
run measures different work. That duration is a test, because the defect is invisible at
the default one.

**The argument parse is C++ stream semantics, and its failure mode is observable.**
`is >> threads` sets failbit on a token that is not an integer, and every later extraction
on a failed stream fails too — so `speedtest x 8 5` takes all three defaults rather than
just the first, and echoes an empty user invocation. Parsing each argument independently
would accept the 8 and the 5, which is a different run. The report prints the typed
invocation and the filled one side by side precisely so that difference is visible.

**The first two arguments become engine OPTIONS, and are clamped into the ranges they feed.**
`threads` is emitted as `setoption name Threads` and `tt_size` as `setoption name Hash`, so
passing them through as typed has two consequences and the quiet one is worse:
`speedtest 4 99999999` asks for a hash outside `Hash`'s declared range, the `setoption` is
refused, and the run proceeds on whatever `Hash` was already set — then reports a throughput
as if it had been measured at the size the operator asked for. Upstream's own defect is that
one, reached through an overflow this port already saturated; the silent proceed survived the
overflow being fixed. A wrong number reported as a measurement is the defect here.

**The thread ceiling is the host's core count, NOT the option's maximum of 1024, and that
distinction is the fix.** Clamping into the DECLARED range is the obvious design and it is
wrong: it turns an instant refusal into a legal request for 1024 workers, about 16 GB
resident on this box — worse than the bug, because it succeeds. `../zfish` reached that
design, caught it before landing, and settled on the core count. A speedtest measures
throughput, and more workers than cores does not measure more throughput. A non-positive
duration, which would make every `go movetime` argument zero or negative and measure nothing,
is raised to one second.

The clamp applies AFTER the echo is built, so the report still prints what the operator
typed beside what actually ran — a report that silently rewrote the invocation would hide
the clamp, which is the whole point of printing both. And because `setup` is a pure function
with no `Options` to consult, it carries its own copy of `Hash`'s bounds; a unit test welds
the copy to the option table, because a copy with nothing holding it to the original goes
stale silently.

**Everything it prints goes to standard error**, as upstream does: a GUI reading standard
output must not be sent a report it cannot parse, and the progress counter overwrites its
own line with `\r`. That is also why no golden holds it — the gate is the schedule's own unit
tests in `speedtest.rs`. Nothing diffs the report against the oracle: the field-for-field
comparison, values elided, is in the body of the commit that added the command (2d39b83),
and no gate repeats it.

One row is renamed and it is the port-wide reason: upstream prints `Thread binding`, rfish
prints `Thread distribution`, because `sched_setaffinity` has no safe interface and this
engine assigns threads to nodes without pinning them. See [platform.md](platform.md).

## `uci.rs` — the transport

Unknown commands are reported and ignored, never fatal: a GUI sends what it likes, and an
engine that exits on an unrecognised word is unusable.

`setoption name <words...> value <rest of the line>` splits on the **keywords**, not on
position: both halves can contain spaces (`Move Overhead`, `Clear Hash`, a Windows
`SyzygyPath`). A name's words are joined by one space. A value keeps the blanks inside it, since
a path can hold two in a row, and loses those around it.

Castling notation depends on the dialect: standard chess names the king's destination
(`e1g1`), Chess960 names the rook's square (`e1h1`), because g1 may already hold a piece.
`move_to_uci` takes the position only to read the dialect off it, which is a property of the
game and cannot change along a line, so the PV and the ponder move are rendered against the
root, as upstream renders them.

A non-zero `go perft N` is answered here and never reaches the search: it is a movegen
command. `go perft 0` is an ordinary search, as upstream's `if (limits.perft)` makes it.

## `debug_log.rs` — the transcript behind `Debug Log File`

When a GUI and an engine disagree about what was said, the only settlement is a record of
what crossed the pipe. Setting the option opens one, in upstream's format: every line the
engine READ prefixed `>> `, every line it WROTE prefixed `<< `, interleaved in the order
they happened.

**It is a file-scope global behind a mutex, and that is the smaller construct rather than a
shortcut.** The option can be switched on and off mid-session, by a `setoption` handled deep
inside the command dispatch, while the thing being logged is the output stream that same
dispatch is writing to. Threading a handle from the option down to the writer and back would
put a borrow across the whole shell for a feature that is off by default.

Every byte the engine writes passes through `TeeWriter`, which wraps the output stream in
`uci::run` and in the argv path both. **With logging off the whole body is behind one
`is_active()` test** — the line splitting, the lossy UTF-8 conversion and the file write all
sit inside it — so the cost on the path that prints every `info` line is that test alone.
It is a mutex acquisition rather than an atomic load, which is the price of letting the
option own the file handle directly; measure before assuming it is free on a hotter path
than this one.

Golden: `Stockfish/src/misc.cpp`, `Logger` and `Tie`.

## A malformed command ENDS the process, as upstream's does

Upstream treats a command it cannot use as fatal, and rfish matches it exactly:

```text
info string CRITICAL ERROR: Command `position fen this is not a fen at all` failed. Reason: Invalid FEN. Invalid piece: t
```

followed by a blank line and **exit 1**. The text is upstream's word for word, including
the backticks and the trailing blank line, because the string reaches a GUI and a paraphrase
is a divergence like any other. `FenError` carries upstream's twenty `PositionSetError`
messages rather than a summary of them.

Two things follow from it, and both had to move together:

- **`cargo xtask fuzz` accepts a reported CRITICAL ERROR as a valid outcome.** Random UCI
  text reaches the fatal path constantly, the engine is gone afterwards and answers no
  `isready`, and that is termination on purpose rather than a wedge. The harness is looking
  for hangs and crashes, and it still is: any OTHER non-zero status still fails it.
- **The gate driver accepts exit 1 and keeps the output.** It is the status upstream uses
  for this, so a run that ends in it produced real output to compare; a signal or an abort
  still fails.

One refusal is answered otherwise. Upstream exits on a `NumaPolicy` it cannot use since
`bdd7e18ed`; here the policy before it stays in force ([multithreading.md](multithreading.md)).

## What is not here

- **No command.** Every command upstream accepts is accepted here, including the debugging
  surface it calls "custom non-UCI commands" — `d`, `eval`, `compiler`, `flip`,
  `export_net`, `speedtest`, and `help`/`license` with upstream's own text. See
  [`speedtest.rs`](#speedtestrs--how-fast-is-this-box) for the last of them, and what pins
  it.
- **Reading and searching do not share a thread.** They cannot: the search runs where `go`
  was dispatched, so a loop that reads a line, dispatches it, and only then reads the next
  one cannot see a `stop` until the search it would stop has already ended. `go infinite`
  followed by `stop` would hang forever, and that is the shape every analysis GUI uses. Stdin
  is drained by its own thread; `stop` and `ponderhit` act there, against the shared atomics
  they were built for, and everything else queues and dispatches in order. `setoption`
  raises the stop there too before it queues: it ends a running search, bounded or not, and
  applies once it has ended, as upstream's `apply_idle` (a14e8ec4d) does for the one command
  it wraps. Every other command, `export_net` included, waits a bounded search out.

  **A `quit` interrupts the search only when the search cannot end by itself.** Upstream
  aborts unconditionally, and this is a deliberate divergence: `go depth 13` followed by
  `quit` is how every gate and every measurement harness drives this binary, and aborting
  there would make a node count depend on scheduling. `go infinite` has no answer to wait
  for, so that one is stopped.

  **The reader takes BYTES, and decodes them lossily.** `BufRead::lines` reports a line that
  is not UTF-8 as an `InvalidData` error, and the reader's only two answers to an error are
  dispatch and stop — so read that way, one stray byte would end the session, and every
  command after it would be read by nobody. `read_until` plus `String::from_utf8_lossy` drops
  the offending characters and keeps the line, which is as close to upstream's
  `path_from_utf8` as a port with no Win32 call gets: an ANSI `SyzygyPath` still fails to
  open, but it fails where the operator can see it.
  `uci::tests::a_line_that_is_not_utf8_ends_the_line_and_not_the_session` is the gate, and
  it reddens the moment the reader stops on a decode error.

  **The reader latches the `quit`; `SharedState::set_searching_unbounded` decides it.** That
  split is the whole of the invariant, because the reader cannot answer the question: it sees
  `quit` in the same buffer as the `go` in front of it, before the main loop has dispatched
  that `go`, so a decision taken there asks whether a search is running and is told no. The
  search declares itself unbounded and answers the pending quit in the same call. Both races
  are gated — `async-check` invariant 4 sends the quit into a running search and invariant 5
  sends it ahead of one, and only the second fails if the decision moves back to the reader.

## The gates

Everything this page owns is observable as TEXT, which is what makes the golden set the
primary instrument here — and what makes its blind spots the ones to know: a golden pins what
rfish says, not what upstream says, and it only ever sees a command some `.uci` case sends.

| gate | what it proves here | owned by |
|---|---|---|
| `golden` | the shell still SAYS what it said, over every `.uci` case | this page |
| `golden-audit` | what it says is what UPSTREAM says — the half a golden cannot reach | this page |
| `fixture-coverage` | every fixture is classified and every property has a fixture that presents it | this page |
| `async-check` | INVARIANTS on a RUNNING search: `stop`, `ponderhit` and `quit` are answered, which no golden can reach | this page |
| `signature` | the engine behind the surface | [tooling-ci.md](tooling-ci.md) |

### `golden`

Each `tools/cases/*.uci` script is driven into the engine and its output compared with
`tools/<name>.golden`.

Lines whose content depends on the clock or the machine are filtered before comparison —
`Total time`, `Nodes/second`, the compiler banner, the processor topology — and an
`info depth` line keeps everything but its `time`, `nps` and `hashfull` fields, so a golden
still pins its score, node count and PV (`filter_volatile` in `crates/xtask/src/gates.rs`).
Without that filter every golden would be a record of one machine's timing rather than of the
engine's behaviour.

### `golden-audit`

A golden pins THIS engine. `golden-audit` drives a pristine upstream build through the same
cases and diffs the two, which is the only way a golden's CONTENT is ever questioned; it
found three real differences the goldens had been recording as correct for as long as they
existed.

`--write` is therefore the regenerator, and `golden-update` refuses: a golden written from
rfish is a photograph of rfish. See [CONTRIBUTING.md](../CONTRIBUTING.md).

It refuses a case where both sides are blank before it tallies either way, for the reason
[tooling-ci.md](tooling-ci.md) gives under "A gate that compared nothing must not
pass": `""` equals `""`, so two dead engines score an agreement.

### `fixture-coverage`

**A test's input domain is not the arguments it passes — it is every property the code
branches on**, and a fixture set is only as good as the list of properties it was partitioned
over. That list was in nobody's head twice over: "does the golden corpus cover Shredder
castling notation, or an en-passant capture that exposes the king along the rank?" could only
be answered by reading three directories. `tools/fixture_properties.tsv` writes it down — one
`<property> <owner> <fixture> <witness>` row per property — and this gate holds it to the tree
in both directions.

Direction 1: every row is still true. The owner exists, the fixture exists, and the witness
still appears in it, so a case that stops presenting its property reddens — the option line
deleted, the position rewritten, the file renamed. The witness is a literal **substring**,
not a pattern, with `\n` as the one escape, so it cannot silently match more than it says.

Direction 2: every file in `tools/cases/` appears in some row. The fixture universe is
globbed from the tree rather than listed in the table, because a second list rots exactly
like the first, and this is the direction that catches a case arriving with nobody having
answered "a representative of *what*?".

It also refuses a `#` line in a `.uci` fixture. **A `.uci` file is engine input**, piped raw,
so a line that looks like a comment is a command the engine answers `Unknown command` to and
the case diverges for a reason unrelated to what it tests. ../mcfish lost a milestone to
exactly that.

**What it cannot do** is prove that presenting a property exercises the owner's branch. That
needs coverage data this tree does not collect, and a green run says only that the fixtures
still present what the table claims.

### `async-check`

**No byte-golden can reach the interrupted-search path.** Every case in `tools/cases/` is
driven by writing all its lines and closing the pipe, so a `stop` there is read after the
search has already ended — and a stop that lands inside a *running* search ends it wherever
the clock got to, which moves the final `info` line's node count run to run. There is nothing
to pin.

So this gate asserts **invariants** rather than values, which needs no reference at all. They
are not rfish-authored expectations of upstream's output; they are properties of the UCI
contract:

1. a `stop` inside a running search yields exactly one `bestmove`, it is legal, and the
   engine still answers `isready`;
2. a bare `stop` with no search running answers nothing and stays up — an engine that replied
   here would be inventing a move;
3. `ponderhit` converts a pondering search and it still ends with exactly one `bestmove`;
4. `quit` during a running search exits. **The timeout is the assertion**: an engine whose
   reader ignored `quit` would hang here, and a hang in CI reads as an infrastructure flake
   rather than as the engine ignoring `quit`;
5. the same `quit`, read before the main loop has dispatched the `go` in front of it, still
   exits;
6. a `setoption` inside a running BOUNDED search ends it with one legal `bestmove` and then
   answers `isready`, within 30s of a 200M-node bound that would otherwise run for minutes.
7. `go infinite` on a stalemate sends no `bestmove` in the two seconds before `stop`, and
   exactly one, `(none)`, after it;
8. the same for `go ponder` and `ponderhit`;
9. the same for `go infinite` on a mate in one, whose depth loop runs out in milliseconds:
   the wait comes after the loop, not only at a root with no legal move;
10. a `stop` piped with the `go infinite` it interrupts, at `MultiPV 218` on Kiwipete, leaves
    no `info` line whose `pv` is empty, and at least one line carries a move;
11. a `stop` on a running `go ponder` yields exactly one legal `bestmove`, after at least one
    `info` line, and the engine still answers `isready`.

7, 8 and 10 are upstream's own tests (`tests/instrumented.py`, 22586d22a) and so is 11
(64e2b0cea); 9 is the same wait one shape over. Like upstream's, 7-9 read for two seconds rather than sending an `isready`:
`go` runs on the dispatch thread here, so an `isready` sent during a search is answered only
once the search ends, where upstream answers it at once.

The legal move list comes from the engine's own `go perft 1` rather than being written down
here, so the gate carries no expectation of its own — and reading anything but 20 root moves
from the start position is a rig fault, not a verdict. The gate prints how many invariants
held.

`negative-control` covers it: with `quit` no longer latched by the reader, an unbounded search
is never stopped and the gate goes red. The mutant is bounded by the GATE rather than by the
engine — `async-check` caps its own wait at 30s and reports a broken invariant instead of
hanging the run.
