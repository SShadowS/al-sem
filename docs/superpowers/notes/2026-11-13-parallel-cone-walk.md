# The capability-cone walk runs SCCs in parallel: CDO measurement (TLS-29)

Spec: `docs/superpowers/specs/2026-11-13-parallel-cone-walk.md` (panel READY after three rounds;
code review READY after two). Branch `tools/tls-29-cone-walk-r2`.

## The census (before)

`ALSEM_CONES_CENSUS=1` on the pinned baseline (`analyze --scope all`, release-fast, two runs agree;
the full measurements are kept privately). With the sum of the SCCs' times = 1, the critical
path is 0.08 and the slowest SCC (the largest) 0.02. `fact_cone_for_scc` is 55% of the sum,
the closed-set memo rows 22%. The raw half's scan is 0 in analyze, so the backlog item "The cone
singleton walk" (`docs/OUTSTANDING.md`) does not apply to it and was not folded in.

## The schedule (simulated)

From the walk's dump (`ALSEM_CONES_SCHEDULE_FILE`), a ready queue taking the lowest ready index:

| workers | walk (1 worker = 1) | peak live fact-cone entries |
|---:|---:|---|
| 1 | 1 | the reference |
| 8 | 0.14 | slightly more |

A window was worse at 8 workers (W = 2,048: walk 0.16, and more entries); level by level held far
more entries.
**Chosen: no window, 8 workers** (`default_reach_workers()`, `REACH_WORKERS` capped by the
cores), approved by the orchestrator on the condition that the measured peak stays within a few
percent of master.

## Measured (2026-11-13)

Setup:
- binaries: master `60981a1f` (cdo-speed's release-fast build) against head `d884b287`
  (release-fast);
- workspace: the pinned baseline (`$CDO_WS`);
- each run starts at MemAvailable ≥ 35 GiB and 1-minute load < 10, under `timeit.py`;
- the host had other projects' load (3-10 between runs).

`analyze --scope all --format json --deterministic`, three runs each, interleaved. Master's
median (the span: master's run) = 1 in each row:

| | master | head |
|---|---|---|
| wall (runs; median) | 1.05 / 1 / 0.90; **1** | 0.93 / 0.78 / 0.84; **0.84** |
| CPU (median) | 1 | 1.05 |
| peak RSS (median) | 1 (0.99-1.00) | 1.00 (0.99-1.00) |
| `cone.walk` span (one traced run) | 1 | 0.16 |

- **Walk:** 6.3× faster; analyze's median wall is 16% shorter.
- **CPU:** +5%. That is the cost of the 8 threads (wakeups, the per-task maps, the pre-intern
  pass). It is within the run-to-run spread of 0.98-1.07.
- **Peak:** no rise; the head's runs fall inside master's range. So the condition holds and no
  fallback is needed.
- **Output:** all eight outputs are byte-identical: the six untraced and the two traced.

`digest --diff` and `impact --diff` (the TLS-28 range), once each. Their walk stays serial
(`raw = Subjects(roots)`), so this is a no-regression check
(head, with master = 1):

| | wall | CPU | peak | output |
|---|---:|---:|---:|---|
| digest | 1.05 | 1.03 | 0.99 | byte-identical |
| impact | 1.01 | 1.01 | 1.01 | byte-identical |

Single runs; both differences are within noise.

## Follow-up (not in this task)

`digest`, `impact` and `prove` keep the serial walk because they ask for raw facts for their
roots. A parallel raw half needs a task-local raw builder per SCC, re-interned at the merge in
SCC order. impact's main part is cdo-gate's long pole, so this is the next candidate. Proposed
to the orchestrator as a task.
