# The platform layer

`crates/rfish-engine/src/platform/` — the runtime that **hosts** the engine, rather than a
layer beneath it. That direction is why this zone may read the board, the search and the
evaluation while none of them may read it — except where `zone-check`'s baseline says why,
and `search` does, twice: see [architecture.md](architecture.md).

## What is here

Three modules, two of which have their own page because their subject is bigger than the
platform question they answer:

| Module | Owns | Detail |
|---|---|---|
| `threads.rs` | the worker set, the scoped search, the best-move vote | [multithreading.md](multithreading.md) |
| `numa.rs` | the topology, upstream's three auto policies, the `NumaPolicy` syntax, the distribution | below |
| `syzygy/` | discovery, the pairs decoder, the index computation, the WDL and DTZ probes | [tablebases.md](tablebases.md) |

**`numa.rs` reads the machine out of the filesystem, and that is the whole trick.** Upstream
discovers the same facts through `sched_getaffinity` and `GetNumaProcessorNodeEx`, which are
FFI and therefore closed here; Linux publishes every one of them as text that is already in
the format upstream parses — the process affinity in `/proc/self/status`, the online nodes
and each node's `cpulist` under `/sys/devices/system/node/`, and the L3 sharing list under
each CPU. Reading a file is safe, so the topology model costs neither an `unsafe` block nor a
dependency. What it cannot do is the next step, and that is the subject of the rest of this
page.

**An option value that becomes an allocation is bounded where it is parsed, and `NumaPolicy`
is the case that proves it matters.** It accepts a processor list; upstream bounds each range
and not their sum, and a few hundred bytes of input reached gigabytes of resident memory here
before the allocator gave up. `numa.rs` bounds the total, and refuses a processor the system
does not have, as upstream does since `42688830e`. `Hash` and `Threads` are the other two of
the three, and [shell.md](shell.md) owns them.

## What upstream has here that rfish does not

Upstream's platform layer carries a large-page allocator, a NUMA topology model, a
memory-mapping wrapper and a thread-affinity binder. None of them appear in rfish, and the
absences are not one kind: each entry below says whether the no-`unsafe` constraint blocks it
or Rust does not need it.

**Large pages and aligned allocation.** The transposition table is a `Vec` of naturally
aligned atomic words. Rust's allocator already honours the type's alignment, so there is
nothing to hand-roll. Large pages would be a measurable win on a large `Hash`, and getting
them portably needs a platform call that is `unsafe` — so this is a real cost of the
constraint, and it is recorded as one rather than papered over. It has not been measured.
An allocation that cannot be satisfied aborts in the allocator, naming the size it asked
for; upstream's `memory.h` does the same by hand, in `report_failed_allocation`, because its
own allocators return a null that the placement-new after them would write through. The
transposition table is the exception: `TranspositionTable::resize` reserves with
`try_reserve_exact`, and the shell then prints upstream's `tt.cpp` line and exits 1.

**Memory mapping.** A mapping is `unsafe` in Rust because the file can change under it. The
Syzygy prober reads each file whole into a `Vec<u8>` on first probe instead; see
[tablebases.md](tablebases.md).

**Converting a path from the system code page.** Upstream's `path_from_utf8` reads a
Windows path as UTF-8 and, when that fails, again as ANSI (`CP_ACP`), because an old GUI —
Arena is the reported one — sends the path in the system code page the moment it holds an
accented character. rfish has the first half and cannot have the second: the conversion is
`MultiByteToWideChar`, `std` exposes no equivalent, and `OsStringExt` on Windows offers only
`from_wide` — so the only route is an `unsafe extern` declaration, which the workspace
`forbid` rejects. This is the same kind of absence as thread affinity below: impossible under
the constraint, not merely undone. What rfish does instead is refuse to make it worse — the
reader decodes lossily rather than treating the bad bytes as end of stream, so the path fails
visibly at the option (`Found 0 WDL and 0 DTZ tablebase files`) instead of deafening the
session. ../zfish ports the ANSI branch, declaring the kernel32 entry point directly; that
route is open there and closed here.

**Cross-process shared network weights.** Upstream's `src/shm.h` and `src/shm_unix.h` let
several engine processes on one box map a single copy of the network, so N concurrent games
cost one copy of the network instead of N. rfish has no counterpart and will not grow one. The
benefit is multi-process only — upstream's own single-process check measured near
equivalence, and a 1–2% slowdown where large pages are unavailable — while the cost is a
syscall set `std` does not expose at any point: `memfd_create`, `mmap`, `AF_UNIX` datagram
fd-passing over `SCM_RIGHTS`, `flock`, `poll` and `SIGPIPE` disposition. Every route to them
is FFI, which is `unsafe` or a dependency. It is also downstream of NUMA replication, which
is blocked below for the same reason, so there is no second replica here to share in the
first place. The absence is visible in exactly one line of output: rfish prints
`info string Network replica 1: Local memory.` where upstream prints `Shared memory.`, and
`golden-audit` filters that line by name rather than pretending the two agree.

**A thread pool.** `std::thread::scope` lends each worker a `&mut` for exactly the duration
of the search. There is no pool to own, no join to forget, and no lifetime to assert by
hand. See [multithreading.md](multithreading.md).

**NUMA.** Upstream keeps one copy of the network per NUMA node and binds each thread to
the node holding the copy it reads. rfish keeps one `Arc<Network>` for the whole pool.

`platform/numa.rs` owns everything up to that last step: `NumaConfig::from_system` reads the
real topology and the process affinity, `AutoPolicy` implements upstream's three, `from_string`
parses its `NumaPolicy` syntax, and the distribution across nodes uses upstream's arithmetic.
All of it from file reads, so no `unsafe` and no dependency. What is blocked is the binding,
and it is the first case in this port where the no-`unsafe` constraint stops a feature
outright rather than redirecting it:

- Topology discovery is **fine** — `/sys/devices/system/node/*/cpulist` is a text file, and
  reading it needs nothing but `std::fs`. It is done, not merely possible.
- Pinning a thread to a node is **not possible in safe Rust**. `std` exposes no affinity
  API at all; `sched_setaffinity` and `SetThreadAffinityMask` are FFI, which means `unsafe`
  or a dependency, and the engine crate has neither.
- Placing an allocation on a node is **not possible either**. `mbind`/`set_mempolicy` are
  FFI for the same reason, and the only alternative is first-touch — which delivers locality
  only if the touching thread is pinned, and it cannot be.

Replicating without placement control would cost a full copy of the network per replica to
buy locality that nothing guarantees. That is not a trade to make speculatively, and it
cannot be measured here: this machine reports a single node, so every arm of the experiment
would return the same number. **The item is blocked, not pending.** Reopen it if `std` ever
grows an affinity API, or if the zero-dependency rule is revisited on purpose rather than by
accident.

**Timing.** `std::time::Instant` is monotonic on every platform rfish targets, which is the
only property the time manager needs. There is no per-platform clock module.

## Portability

The engine crate uses `std` and nothing else, so the portable surface is whatever `std`
guarantees. The two places platform differences are visible:

- `TableRegistry::discover` splits `SyzygyPath` on `;` under Windows and `:` elsewhere.
- The engine binary is `stockfish.exe` on Windows, which `crates/xtask/src/runner.rs` knows
  when it locates the binary for a gate.

Everything else compiles identically. There is no `#[cfg(target_os)]` in the engine's
search, evaluation or board zones, and there should not be one: a `cfg` in engine code is a
second engine that no gate runs.

## The gates

This zone's hazard is not a wrong answer but a wrong ALLOCATION, and the value gates are
blind to it: an engine that parses `NumaPolicy` into gigabytes benches exactly as before,
right up to the point where the allocator gives up.

| gate | what it proves here | owned by |
|---|---|---|
| `test` | the topology model, the three auto policies and the `NumaPolicy` bounds, as PURE FUNCTIONS — the only way this class may be exercised, because a reproducer that drives the binary has taken this box down twice | [tooling-ci.md](tooling-ci.md) |
| `golden` | the shell still prints `info string Network replica 1: Local memory.` in upstream's own words, which is this zone's honest report of what it cannot do | [shell.md](shell.md) |
| `zone-check` | no other engine zone reads this one except the two `search` edges its baseline names, which is what makes the direction stated at the top of this page a fact rather than an intention | [architecture.md](architecture.md) |
| `unsafe-lint` | the file reads that replace upstream's FFI are still the whole mechanism | [architecture.md](architecture.md) |
