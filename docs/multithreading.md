# Multithreading

`crates/rfish-engine/src/platform/threads.rs` — Lazy-SMP, expressed in
`std::thread::scope`.

Golden: `Stockfish/src/thread.cpp`.

## Lazy-SMP does not partition the tree

Every thread searches the same root. They diverge because they hit the shared transposition
table in a different order. The gain comes from the table, not from a split — which is why
the table's design (see [engine-search.md](engine-search.md)) is the load-bearing
part of the threading story and the thread management is not.

## There is no persistent thread pool

`ThreadPool` owns `Vec<SearchWorker>` because the **histories** have to survive between
searches; that is most of why the second search of a game is faster than the first. But
there is no persistent *thread*.

`search()` calls `std::thread::scope`, which lends each helper a `&mut SearchWorker` for
exactly the duration of the search and joins them all before returning. The main thread
searches on the caller's own thread, so `Threads 1` involves no spawned thread at all.

The cost is one spawn per helper per `go` — microseconds against a search measured in
seconds. What it buys is that "a worker used after the search ended" is not a bug that can
be written: the scope's lifetime bound is what lets `&mut SearchWorker` and
`&TranspositionTable` coexist without a lock.

Each helper is spawned through `std::thread::Builder`, not `Scope::spawn`, for two reasons
the default hides. The stack is set to upstream `thread_native.h`'s `TH_STACK_SIZE`, because
`node` recurses to `MAX_PLY` and the platform default is 512 KiB on macOS. And the spawn is
**fallible**: a host that refuses one more thread and a host out of memory both land here,
so `threads.rs` names the errno and exits rather than searching a different tree under the
same `Threads`.

See [idiomatic-rust.md](idiomatic-rust.md) §3.

## What is shared, and how

| State | Sharing | Why it is safe |
|---|---|---|
| `TranspositionTable` | `&`, all fields atomic | no `&mut`, so no exclusivity to violate |
| `SharedState` (stop flag, node and tbhit counters) | `Arc`, atomics | a stop from the UCI thread reaches a searching thread without a lock and without either side blocking |
| `SearchWorker` (position, histories, stack) | `&mut`, one per thread | the scope proves each is exclusive |
| `Position`, `Limits` | `&`, read-only for the search's duration | cloned into each worker at the start |
| `Network`, `TableRegistry` | `Arc`, read-only | nothing writes the weights or the table index during a search |

Nothing else crosses a thread boundary, and the search takes no lock. The one place a search
thread can wait is a tablebase file's one-time load: `TbTable::loaded` in
`syzygy/table.rs` holds it in a `OnceLock`, so of two threads that probe the table at
once one reads the file and the other waits.

## The threads vote

The move played is the one the pool AGREES on, not the one thread 0 happened to end on:
`elect` in `threads.rs` has each thread contribute `(score - worst + 14) * depth` to its
choice, summed across the threads that picked it, and breaks a tie by depth, then score.

Two parts of that are load-bearing. Offsetting by the worst score keeps every weight
non-negative, so a deeply searched losing move cannot outvote a shallow winning one by sign
alone. And the `+ 14` floor is what makes agreement count at all — without it, threads whose
score equals the worst contribute nothing, and a lone slightly-higher score outvotes two
threads that agree.

With one thread there is nothing to vote on and the result is thread 0's, which is what
keeps `Threads 1` deterministic. A `depth` limit and an active strength handicap skip the vote,
as upstream's do, and so does `MultiPV` above one, which upstream's does not.

**The vote is not upstream's.** `ThreadPool::get_best_thread` at the pin weighs each thread by
`score - worst + 14` with no depth factor, keeps the vote under `MultiPV`, prefers an exact
decisive score over any vote and the shortest mate or tablebase conversion among those, never
elects a losing score by vote, and breaks a tie by the longer PV. Unimplemented: a
multi-threaded search can play a move upstream's would not, and no gate sees it — every
node-count gate runs one thread, and `tsan` runs a `depth` limit, which skips the vote.

## Determinism

`Threads 1` is fully deterministic: same position, same limits, same node count, same move.
That is what makes the bench signature an anchor at all.

More than one thread is **not** deterministic, and cannot be: the divergence is the
mechanism. The properties that must hold, and that the tests assert, are that a
multi-threaded run returns a **legal** move, joins cleanly, and honours a stop request.

## `resize` forgets the game

`Threads` and `NumaPolicy` clear every worker's histories, the clock model and the
transposition table, whether or not the thread count changes. Upstream does it by destroying
the pool and building a new one; here the workers that stay are cleared and the added ones take
the network, the tablebases and the probe limits from thread 0. `Hash` clears the table alone.
`tools/cases/optionclears.uci` holds each against upstream.

A `NumaPolicy` the engine refuses clears nothing, and the policy before it stays in force.
Upstream exits there since `bdd7e18ed`, so no case can send one and `uci.rs` tests it.

## What is not here

- **No thread PINNING, and therefore no network replication.** The NUMA model itself is
  here — `platform/numa.rs` reads the real topology and the process affinity, implements
  upstream's three auto policies, parses and prints its `NumaPolicy` syntax, and distributes
  a worker set across nodes with upstream's arithmetic. What is missing is the last step:
  `std` exposes no affinity API, and both `sched_setaffinity` and node-local allocation are
  FFI the engine crate cannot reach without `unsafe` or a dependency. Replication follows
  pinning, so it is **blocked** rather than pending, and the shell reports thread
  *distribution* where upstream reports *binding* rather than implying a guarantee it cannot
  make. [platform.md](platform.md) has the full reasoning.
- **No shared histories.** Upstream's `SharedHistories` (`history.h`) holds the continuation,
  pawn and correction histories once per NUMA node, sized by that node's thread count rounded
  up to a power of two, and every thread on the node reads and writes them; here each
  `SearchWorker` owns all of them in its own `Histories`. One thread searches the same tables
  at the same size, so the anchor cannot see it; with more, the helpers learn nothing from
  each other through those tables and each keeps one thread's sizes. Unimplemented, not
  blocked: relaxed atomics are safe Rust.

Pondering IS here. `Ponder` buys the current move a quarter more time; a budget that runs
out while pondering sets a flag rather than stopping, because only the GUI can end a ponder;
and `ponderhit` converts the search into a real one, stopping immediately if that flag was
already set. The thinking done on the opponent's clock counts.

## The gates

**`bench` is single-threaded**, so every gate that reads a node count — the anchor included —
stays green while a race is live and while contention gets worse. These are the ones that are
not blind to it.

| gate | what it proves here | owned by |
|---|---|---|
| `tsan` | a four-thread `bench` under ThreadSanitizer: the table and the counters, on the paths a real search takes — not the vote, which a `depth` limit skips and which runs after the join | [tooling-ci.md](tooling-ci.md) |
| `repro-search` | what a completed search leaves for the next one — at ONE thread, which is the limit of the row | [engine-search.md](engine-search.md) |
| `test` | the vote over a constructed candidate set, and that a resized pool forgets the game, keeps at least the main thread and still searches — both in-process, at 1 and 3 workers | [tooling-ci.md](tooling-ci.md) |

A worker's `Histories` alone is tens of megabytes — the pawn and continuation tables, sized in
`search/history.rs`, dominate — so a harness must never drive `Threads` near the option's
declared maximum: `Threads 1024` is tens of gigabytes, and it has taken this box down. Keep
every harness at 1, 2, 8 or 16 and test the bounds as a pure function; [shell.md](shell.md)
owns the rule and the option surface it applies to.
