# The cone walk's raw half on CDO: measured, not built (TLS-31)

TLS-29 (`docs/superpowers/notes/2026-11-13-parallel-cone-walk.md`) runs the capability-cone walk
in parallel only when no member wants raw facts. `digest`, `impact` and `prove` ask for raw facts
for their roots (`raw = Subjects(roots)`), so their walk stays serial. TLS-31 asked whether a
parallel raw half would pay. It would pay little. The orchestrator stopped the task at the census
(2026-11-13): a 3-6% saving per process is not worth a concurrency change and its review.

## The census

Setup:
- binary: master `2564958b` (TLS-29 landed), release-fast;
- workspace: the pinned baseline;
- one traced run each, with `ALSEM_CONES_CENSUS=1`;
- inputs: the TLS-28 diff (`HEAD~5..HEAD` in the pinned baseline);
- host: MemAvailable ≥ 35 GiB and load < 10 at the start, under outside load.

Times, with each command's `cone.walk` span = 1 (the full measurements are kept privately):

| | `impact --diff` | `digest --diff` |
|---|---:|---:|
| `cone.walk` span (one walk; the serial loop) | 1 (4.5% of the wall) | 1 (7.6% of the wall) |
| `context.capability_cones` (with `pd.solve`) | 1.23 | 1.24 |
| SCC times summed | 1.00 | 1.00 |
| critical path (the bound for any scheduler) | 0.21 | 0.23 |
| slowest SCC (the one with the raw walks) | 0.17 | 0.19 |
| raw BFS member walks | 0.11 | 0.13 |
| singleton raw scan + emission | 0.02 + 0.02 | 0.02 + 0.02 |

Each command composes cones once. The raw half itself is small: x0.16 of the walk in impact,
x0.18 in digest.

## The finding: the raw walks sit in one SCC

The raw BFS member walks fall in one recursive SCC. That one SCC therefore takes
nearly ten times as long in these commands as in `analyze`. It sets the critical path at x3.7-x3.9 of analyze's.

A parallel walk like TLS-29's would take the walk to about x0.24 at 8 workers.
- That saves about 3.4% of an `impact`'s wall and about 5.6% of a `digest`'s.
- cdo-gate's impact phase (five `impact` processes) might drop by 3-6%.
- Running that SCC's member walks on several workers would save a little more.

## What would make it worth revisiting

- **A workspace where the raw half dominates:** many raw subjects, as when `prove` or `digest`
  get hundreds of roots, or roots spread over many SCCs. The census line `cone_scc:` …
  `member_walks=` and `walk_total=` shows it.
- **A walk that becomes a large share of the wall:** for example after `digest`'s batches
  (about x0.43 of impact) get faster. The walk would then weigh more.
- **The resident engine's walk going parallel** (the TLS-22 rule: `cdo-speed` passes, memory
  within 1.10). Its raw emission would need the same task-local raw sink.

## How it would be built (for the record)

- **Reuse TLS-29's driver:** the ready queue, freeing at the last reader, and merging in SCC
  order.
- **Raw tail:** the raw half ends in one short tail (`emit_picks`, and the singleton scan's tail:
  intern the subject, intern each pick's rep and first hop, sort). With few raw subjects, tasks
  can compute their picks unlocked and intern them into the one `InheritedBuilder` under a short
  lock.
- **Why the output would not change:** each subject's refs are sorted by content (`cmp_joined`
  over the rep's and hop's fields), and a subject is emitted by one task. So a different table
  order changes no output.
- **Also needed:** split that SCC's member walks across workers, then the guards and the
  review.
