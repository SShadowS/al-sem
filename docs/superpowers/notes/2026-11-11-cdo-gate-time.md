# Where `scripts/cdo-gate` spends its time (TLS-16)

2026-11-11. An investigation: nothing was changed. Sources: the logs of today's three complete gates
in this container (`/work/alsem-wt/orchestrator-gate/target/cdo-gate-logs/<run>/`, one log per phase,
every line stamped with the gate's clock in seconds), the scripts, and the tests' code. Two
independent reads went into the proposals: mine, and Fable's
(`.agent/tls16/fable-proposals.md`, `fable-product-candidates.md`); each proposal says whose it is
and what was checked. Section "Traced" is filled in after the traced runs.

## The gates measured

Serial mode (`CDO_GATE_SERIAL=1`, required here by memory). Wall time per phase, run 003611's
whole gate = 1 ("the quiet gate" below). The full measurements are kept privately.

| Run | build | speed_build | speed | harness | lsp | l4 | lib_cdo | output_cdo | Total |
|-----|-------|-------------|-------|---------|-----|----|---------|------------|-------|
| 003611 (TLS-01..10) | 0.02 | 0.13 | 0.15 | 0.03 | 0.01 | 0.01 | 0.18 | 0.49 | 1 |
| 012547 (GRM-01) | 0.13 | 0.18 | 0.16 | 0.03 | 0.01 | 0.01 | 0.18 | 0.50 | 1.06 |
| 052939 (TLS-11..13, busy host) | 0.26 | 0.37 | 0.33 | 0.04 | 0.01 | 0.02 | 0.28 | 0.64 | 1.69 |

`build` (the `cdo`-profile test targets) and `speed_build` (the two `release-fast` `alsem`s) run at
the same time, so the longer one counts. `speed` runs alone, then the test phases one after another.

## Findings

**1. `output_cdo` is two impact ratchets.** In all three gates the other 22 tests finish 0.3-0.4 of
the way into the phase and `cdo_test_selection_ratchets` 0.35-0.45; `cdo_impact_ratchets` ends at
0.67-0.82 and `cdo_impact_base_ratchets` ends the phase. So about 0.6-0.7 of the phase waits on
those two. They run one-shot `alsem impact` processes (`tests/cli/cli_impact.rs:547`, three at once: a
large multi-root diff as JSON and as human text, and one routine; `tests/cli/cli_impact_base.rs:1136`,
two at once: `--base HEAD~5` in the pinned baseline as JSON without tests and as human text with
tests). Each builds the model (and the base's, and the test universe) from scratch. CLAUDE.md's
"the length is output_cdo's impact ratchets" is confirmed.

**2. The cost is model builds, not answers.** Through the speed phase's resident server an impact
answer takes less than x0.01 of the one-shot time (the speed phase's log, `impact` row). The `cdo` profile is
fully optimized (`opt-level` from `release`, no LTO), so this is close to what a CLI user pays.

**3. The phase starts three resident CDO servers** (`tests/cli/output_cdo.rs:283`, `:611`,
`tests/cli/output_invariants_w3.rs:1689`; found by Fable, checked), besides the five one-shot
impact processes and one-shot `tests` and `prove` calls: about 12-14 CDO model builds in one phase.

**4. `lib_cdo` rebuilds the same models.** 17 tests, 4 threads. Read test by test:
six `build_cross_app_base` calls with identical arguments across four tests (two of them build it
twice), three single-app BASE models, six identical CDO snapshots; four tests need their own build
(they compare profiles, consume the model, install read hooks, or need another view). The gate runs
`cargo test`, one process per binary, so a `OnceLock` CDO fixture IS shared between tests here
(unlike nextest); `program_resolve_harness` already does it (`CDO_SHARED`: 213 tests in x0.15-x0.18 of `lib_cdo`'s time).

**5. The speed phase**: the warm-up is about half (the two model builds one after the
other, and the two test universes); the three rounds are most of the rest, prove's
first call per routine the largest part. Its doc gives the noise bands behind three rounds and the
warm-up; we both judged its rounds not worth trimming (one round is about 0.15 of the phase on a
quiet host, and two samples leave no median).

**6. `speed_build` is usually the longer build.** The working tree's `release-fast` `alsem` takes
0.13-0.18 of the quiet gate after any change (thin LTO relinks the crate); the base binary
(master's), built once per master commit into `~/.cache/al-sem/cdo-speed/`, cost 0.37 in run 052939,
when master had moved. `build` itself recompiles only the `al-sem` crate (0.02-0.26; 0.13 on GRM-01,
whose grammar bump recompiled `al-syntax` too).

**7. The busy host cost over half as much time again.** Run 052939 ran at a load average of 40-97
(other projects on server1) and took x1.6-x1.7 the time of the other two.

## Gate proposals, ranked

Each: the expected saving, what it weakens, whose. These change the gate's scripts and tests (or
policy); the gate keeps proving what it proves today.

| # | Proposal | Saving (est., quiet gate = 1) | Weakens | From |
|---|----------|---------------|---------|------|
| G1 | Run the two impact ratchets as their own background lane, also in serial mode | ~0.2 | nothing; peak memory needs one measured run | Fable |
| G2 | Never build the speed base inside the gate: build master's `release-fast` binary into the cache right after each landing | 0.15-0.37 on gates after a master move | nothing | both |
| G3 | Skip the speed phase when no product source changed (a path rule; unknown paths run it) | about 0.3-0.4 of the gate on test- or script-only branches | nothing for those branches (no product change to time) | Fable |
| G4 | One shared CDO model per process in `lib_cdo` (groups above) and one resident server for `output_cdo` | 0.04-0.11; less peak memory (unmeasured) | the one-shot `tests`/`prove` paths would no longer run on CDO: keep one one-shot call per command | both |
| G5 | Time the `release` `alsem` that `ci-steps all` already built, instead of building `release-fast` | 0.12-0.18 per gate | the noise bands must be re-measured on `release`; only after G2 | both |
| G6 | Keep other builds off the host while a gate runs (policy) | up to about 0.4 of the busy gate (run 052939) | nothing | Fable |

## Product speedups (asked for by the owner)

The owner asked, in the lane's session on 2026-11-11, for product-wide refactors of this kind too
("parallelize `alsem impact` across roots"): changes that make `alsem` itself faster for every user
and shorten the gate as a side effect. They are product changes, each its own task with a spec,
review and goldens; all are inferences from code and totals until traced (section "Traced").

| # | Candidate | Expected | Risk | From |
|---|-----------|----------|------|------|
| P1 | Run what follows the witnesses in parallel over roots (the literal-reach pass, the per-root finish and rollup: `digest_cli.rs:2135-2166`, `:2358-2370`, `impact/jobs.rs:441-456`; the witnesses already run on rayon, `digest.rs:4866`) | up to most of what a large multi-root impact adds over one root; `--base` pays it twice; with P2, G1 becomes unnecessary | output order must stay pinned; the shared `SuffixCache` must become a concurrent memo | Fable (round 2) |
| P2 | Share one program build across a one-shot's parts (main, up, select, probes, base each rebuild today: `src/bin/alsem.rs:2649-2717`, `impact/run.rs:153-166`) | one-shot floor to perhaps x0.54-x0.69, for CLI and CI users | peak memory rises | Fable (round 2) |
| P3 | Refresh the test universe incrementally after a body edit (today a `Package`-class rebuild: `alsem_tests` after an edit takes many times the warm call; CHANGELOG `:5471-5476`) | the agents' edit loop: a small part of today's | highest: must equal a cold build | Fable (round 2) |
| P4 | Cut prove's first call per routine (one thread; `digest.rs:5212`; `literal_reach.rs` has no rayon use) | depends on which span dominates | depends | Fable (round 2) |
| P5 | Trace the cold start's serial stages (`program_calls.rs`, `demand.rs`, `program/build.rs`, `impact_graph/` have no parallel code; most of a first ask may be one thread) | to be measured | - | Fable (round 2) |
| P6 | Keep each root's small result per revision for large asks | repeat asks fall to the render | low | Fable (round 2) |
| P7 | Walk impact's up part over a bounded number of roots at once (`src/engine/impact/up.rs:1164`, serial today by design: one visitor alive at a time) | 0.12-0.17 of a large multi-root impact's wall (traced) | memory: more visitors alive; order of the output must stay pinned | traces (this note) |

Not proposed: trimming the speed phase's rounds or running its two sides at once (load noise in the
judged ratio); a parser per worker thread (creating one is tiny beside parsing; the `engine_stages`
bench can confirm). Fable's round 1 said impact's per-root work is serial; its round 2 corrected it
(the witnesses run on rayon, `digest.rs:4866`; checked), which moved the fix to P1 and P2. A claim
that prove's first call regressed was a misread (that CHANGELOG line measures four
`query touches` answers) and is not used.

Estimate if all gate items land (Fable's): x0.4-x0.55 of the quiet gate for a product branch,
x0.2-x0.3 for a test-only branch; G1-G4 give most of it.

## Limits

- No memory was measured: every peak-memory statement is a guess. Parallel lanes went above this
  container's memory on the owner's machine (CLAUDE.md); G4 may bring that under it.
- The product candidates' savings (P1-P6) are inferences from totals and code until traced.
- One shared fixture keeps its model for the whole process (a `OnceLock` never drops); two lib tests
  drop theirs on purpose today (`no_path_tests`, `wave2_index_tests`).

## Traced

`ALSEM_TRACE=1` one-shot runs on the pinned baseline, the `cdo`-profile `alsem` of master
`4a3caaaa`, one at a time, the engine lane building beside them (no other heavy job), summarized with
`scripts/trace_summary.py` (self time per span; the main thread's spans tile the wall time). Each
call's own wall = 1; the base call's wall is x1.65 of the diff call's, prove's x0.12, explain's x0.11:

| Span (self, share of the call's wall) | impact `--diff` (many roots) | impact `--base`, JSON | prove | explain |
|---|---|---|---|---|
| `prove.reach_effects` | 0.35 | 0.38 | 0.14 | 0.16 |
| `job.0.impact-up` (the up part) | 0.17 | 0.12 | - | - |
| `digest.roots` (witnesses, rayon) | 0.14 | 0.16 | 0.10 | 0.11 |
| `digest.unresolved_cones` | 0.11 | 0.13 | - | - |
| `cone.walk` | 0.03 | 0.03 | 0.14 | 0.09 |
| model build (`crossapp.resolve_dependency_bodies`, `preflight.*`, `l3.dependency_rows`, ...) | about 0.13-0.16, in 3 builds | about 0.10-0.12, in 3 builds | about half | about half |

What this settles:

- **P1 is confirmed and is the largest item.** `prove.reach_effects` is `literal_reach_entries`
  (`src/engine/l5/digest_cli.rs:2358`): `for entry in entries`, one root after another, sharing one
  `&mut SuffixCache`. With `digest.unresolved_cones` it is 0.45 of the diff call's wall and 0.51
  of the base call's, on one thread. Even one root pays for it (prove, explain).
- **A new candidate, P7: the up part is serial too.** `up::up` (`src/engine/impact/up.rs:1164`) walks
  the roots one at a time, by design ("one is alive at a time": a memory bound on the visitors).
  Walking a bounded number at once trades some of that bound for time.
- **P2 is confirmed but smaller than estimated.** Each one-shot builds the model three times (the
  `n = 3` of `crossapp.resolve_dependency_bodies` and `preflight.parse_snapshot`), so sharing one
  build saves about 0.08 of a many-root call. Fable's estimate for the one-routine call
  (x0.54-x0.69) is roughly right.
- **The gate's impact ratchets are mostly P1 and P7.** About 0.6 of each call is the per-root work
  after the witnesses plus the up walk; the witnesses themselves (already parallel) are 0.14-0.16.
- **P4 (prove's first call):** in a one-shot, about half the wall is the model build and the
  rest the answer: `reach_effects`, the witnesses and `cone.walk`. P1's change
  (parallel over a root's crossings, or a shared tree-level reach) is also P4's.
- **P5 (cold start):** the build's largest single spans are, in this order,
  `crossapp.resolve_dependency_bodies`, `l3.dependency_rows`, `preflight.parse_snapshot` and
  `preflight.dep_layer`; parallelism inside them was not measured (a trace shows
  wall time per span, not cores).

Ranking after the traces: P1, then P7, then P2 (product); G1 (impact ratchets as their own lane)
shrinks to whatever P1 and P7 leave. The script that ran the four traces is in
`cdo-gate-time/` next to this note; the full measurements are kept privately
(`scripts/trace_summary.py` prints such a table from a trace).

## TLS-17: the cones' indexes built once (measured)

The unresolved cones' four snapshot indexes, rebuilt for every root, are built once per read
(`ConeIndexes` in a `OnceLock` on `FinishCx`; spec `docs/superpowers/specs/2026-11-11-parallel-literal-reach.md`).
Measured on the pinned baseline, release-fast, one job at a time, alternating: before = the speed
cache's binary of `3f180c94` (master's product code), after = TLS-17. Every run was flagged noisy
(host 37-80% idle); the full measurements are kept privately. After, with before = 1:

| Call | `digest.unresolved_cones` (self) | Wall | CPU | Peak RSS |
|------|----------------------------------|------|-----|----------|
| `impact --diff` (many roots) | 0.12 | 1.06 | 1.07 | 1.00 |
| `impact --base`, JSON | 0.10 | 0.91 | 0.96 | 1.00 |

- The span falls by about nine tenths in both calls: the index builds were nearly all of it.
- The walls and CPU move with the host's load, not with the change: the diff call's "after" run had
  a host 37% idle, and its untouched `prove.reach_effects` grew x1.35 with it; the
  base call's runs had comparable hosts and fell. The span is the clean number.
- Peak RSS is unchanged within noise (-0.3%, +0.5%).
- Output: the `--diff` answers are identical; the `--base` answers differ only in the base cache's
  temporary folder and the base build's `ms` timings, which change on every run.
- What is left of the span includes `count_gaps_in_cone`; not worth a task now.

## TLS-19: the impact ratchets as their own lane (measured)

G1 as built: `output_cdo::cdo_impact*` run as the phase `output_cdo_impact`, started in the
background before the other test phases, also in serial mode (the mode used here). The other phases
still run one after another. Two gates on 2026-11-11, wall time with the same phases one after
another on a quiet host (003611, 012547 above) = 1:

| Run | impact lane | harness | lsp | l4 | lib_cdo | output_cdo (rest) | chain | test phases (wall) |
|-----|-------------|---------|-----|----|---------|-------------------|-------|--------------------|
| tb4 (TLS-17..20) | 0.75 | 0.08 | 0.01 | 0.03 | 0.31 | 0.21 | 0.65 | 0.75 |
| joint (TLS-19 fix + ENG-18, busy host) | 1.05 | 0.09 | 0.02 | 0.05 | 0.43 | 0.31 | 0.89 | 1.05 |

- Before, the same phases took x1.36 on a busy host (052939). tb4 cut the quiet time by 25%; the
  joint run, on a host loaded like 052939 (its lib_cdo x1.11 of that run's), cut the busy one by 23%.
- The cost: the phases beside the impact lane slow down (harness x1.94, l4 x1.80 in tb4),
  because the two lanes share the CPU. The impact lane is now the longer one, so the gate's test
  time is the impact calls' time; P1 (parallel work over roots) is what shortens it further.
- 0.45 of tb4's whole gate was `speed_build` compiling the merge base cold
  (TLS-18's warm step was not yet on master); the test phases were 0.42 of it.
- Memory. tb4 sampled `memory.current`, which counts page cache the kernel reclaims, and read
  the container's limit with no OOM: no information. The joint run sampled the unreclaimable part
  (`memory.stat` anon + shmem + kernel - slab_reclaimable): its peak kept the owner's rule of at
  least 4 GiB of headroom, with no OOM.
- First verdict (superseded below): keep the lane. Both runs were faster than the serial phases
  they replaced, and the one run with a real memory reading kept the headroom rule.

## TLS-23: back to serial (measured)

Two more gates on 2026-11-11, with the timeline sampler (`memory.timeline`, `phases.times`; times as in the table above):

| Gate | impact lane | chain | headroom rule | gate's own share of the peak | oom |
|------|-------------|-------|---------------|------------------------------|-----|
| ENG-18 + TLS-19 re-gate (both tests at once) | - | - | broken | (not sampled) | 0 |
| TLS-23 (`--test-threads=1`) | 1.40 | 0.73 | kept | 0.75 | 0 |

- The re-gate broke the owner's rule (at least 4 GiB headroom).
- The timeline of the TLS-23 gate (run `20261111-144019-3962977`) shows where the memory goes:
  - `lib_cdo`'s single test process is the largest holder.
  - `output_cdo` (three `alsem` plus the test process) holds nearly as much.
  - The base impact test (2 calls) holds x0.24 of what `output_cdo` does, the diff test (3 calls)
    x0.35.
  - The peak was during `lib_cdo` with the base test beside it; other agents held a quarter of it.
- Only the base test fits beside `lib_cdo` or `output_cdo`. One test at a time made the lane the
  bottleneck: the base test took x2.45 its time alone beside the chain, then came the diff test.
  The lane is slower (x1.40) than the phases one after another on a quiet host.
- A lane staged to fit (the base test beside the chain, the diff test after it) was estimated at
  x1.08-x1.22 with the same headroom: no clear gain on a shared host, for more script logic.
- Verdict (orchestrator, 2026-11-11): serial. The impact tests stay their own phase,
  `output_cdo_impact`, run after every other phase with both tests at once (nothing else of
  the gate beside them). The sampler, timeline and phase times stay.
- First serial gate (ENG-07 + TLS-23, 2026-11-11; it failed on two ENG-07 pins, nothing of the
  layout): the headroom rule kept, oom 0; `output_cdo_impact`, alone after `output_cdo`, took x3.13
  of its time.
