# One-shot impact keeps the sited graph between its parts: CDO measurement (TLS-28)

Spec: `docs/superpowers/specs/2026-11-12-impact-shared-sited.md`. Branch
`tools/tls-28-impact-sited`.

## Setup

- Workspace: the pinned CDO baseline, `$CDO_WS`.
- Binaries (all `release-fast`):
  - **master**: TLS-27's head, no source difference from `26526e7c`;
  - **step1**: the branch with step 2 turned off by a temporary edit (reverted);
  - **head**: the branch, steps 1 and 2 (`ff733dc5`).
- Shapes are the ones `cdo-gate`'s impact phase runs:
  - `--diff` of `HEAD~5..HEAD` in the pinned baseline (histogram, JSON);
  - `--base HEAD~5 --no-tests` (JSON, a fresh base cache each run, so a miss, as in the gate);
  - `--routine <one routine>` (JSON).
- Each run starts at MemAvailable ≥ 35 GiB and 1-minute load < 10, under
  `docs/superpowers/notes/crate-split-phase0/timeit.py` (wall, CPU, peak RSS).
- Other projects loaded the host the whole time (load 3-11 between runs, much higher in the
  first pass). **Walls are not usable; CPU is a guide; one run per cell.**

## Results (2026-11-13, second pass, binaries interleaved per shape)

Each figure is over master's for the same shape.

| shape | binary | peak | CPU | wall |
|---|---|---:|---:|---:|
| `--diff` | step1 | x0.99 | x0.98 | x1.01 |
| `--diff` | head | x1.00 | x0.83 | x0.92 |
| `--base` | step1 | x0.99 | x1.00 | x1.01 |
| `--base` | head | x0.95 | x0.90 | x0.97 |
| `--routine` | head | x1.02 | x0.70 | x0.81 |

First pass (2026-11-12, heavier outside load, master and head only): `--diff` peak x1.06,
CPU x0.93; `--base` peak x0.96, CPU x0.88.

**Peak memory.** master's own `--diff` peak moved x1.07 between the two passes,
so peak noise across runs is several percent. Within one pass, head against master is +0.0%
(`--diff`), −5.2% (`--base`) and +1.6% (`--routine`); step 2 against step 1 is +1.2% (`--diff`)
and −4.4% (`--base`). Step 2's cost is within the noise and at most about 1%: **step 2 stays**
(the spec's rule: drop it only above a few percent).

**CPU.** head against master: −17% (`--diff`), −10% (`--base`), −30% (`--routine`). step1 is
master's CPU within 2% on CDO; the saving there is step 2's (see below).

**Output.** Every `--diff` output (master, step1, head, traced and untraced) is byte-identical.
`--routine` is byte-identical. `--base` differs only in the base cache folder path
(`dir`, a fresh temporary folder per run) and the base build's own timings.

## Program builds (traced `--diff`, `ALSEM_TRACE=1`)

- master: 3 `crossapp.program_build_full` spans (main, up, tests-select).
- head: 2 (main, tests-select). The up part ran on the graph the main part kept; its
  `batch.sited_cache.stamp` span took next to no time, like the other two stamps.

The tests-select part does not hit on CDO, and that is correct: the tests live in another
app, so the select part runs on a test universe that is a different
program (a probe printed its `ViewKey` workspace and a different manifest stamp). Step 1's up →
tests-select reuse applies only when the test universe is the workspace itself. On CDO all of the
saving comes from step 2 (main → up), which is why step1 alone measures as master.

## The landing gate (follow-up, 2026-11-13)

TLS-28's landing `cdo-gate` (tree `bf2097d2`, landed as master `60981a1f`) ran the impact phase
(`output_cdo_impact`) in x0.77-x0.90 of the time it took without TLS-28 in the 2026-11-12
gates, and x0.67-x0.93 of the 2026-11-13 gates before this one. One gate under the usual outside
load, so read it as consistent with the CPU saving above, not as a measured speedup.
