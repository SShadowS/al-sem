# TLS-21: impact's up walk over several roots at once (measured, 2026-11-12)

**What changed.** The one-shot CLI (`alsem impact`, `--part up`) walks the up part's roots 8 at a
time, the same count and thread pool as TLS-22's literal pass (`AL_SEM_REACH_WORKERS`, 8 capped by
the cores). The resident engine (`alsem mcp`, `engine-host`) still walks one root at a time.
Output is byte-identical at any count. Spec: `docs/superpowers/specs/2026-11-12-parallel-up-walk.md`;
plan: `docs/superpowers/plans/2026-11-12-parallel-up-walk.md`.

Host: server1, 22 cores. Workspace: the pinned baseline (`$CDO_WS`). Times and sizes are given
as ratios; the full measurements are kept privately. `release-fast` binaries:
- the head: branch `tools/tls-21-parallel-up` at `b6536ae0`;
- master: `4f2459a6` plus step 0's trace-only spans, the build that minted the fixture golden.

One process at a time, in slots the orchestrator gave. The run scripts,
`step0.sh` and `measure.sh`, are in `parallel-up-walk/` next to this note; their paths point at
the session's scratchpad. The log of time, load and free memory before each run (`env.log`) is
kept privately.

The traces are summarized with `scripts/trace_summary.py`; the counters are `impact.up.*`.

## 1. Step 0: where the up part's time went (master)

One traced `impact --diff` (the TLS-16 input, `HEAD~5..HEAD` in the pinned baseline, many roots), 13:43-13:46 UTC,
on a busy host (load 305 at the start), so the split is the point, not the times:

| Part of `job.0.impact-up` | Share |
|---|---:|
| per-root walks | 93 % |
| per-root summaries | 6 % |
| union walk + union summary | 0.2 % |
| caption parses (inside the summaries) | 0.2 % |

So the per-root walks were worth spreading. The union walk stays serial.

## 2. Composite `impact --diff` at 1, 2, 4, 8 and 16 workers (chunk a)

2026-11-12 15:28-16:10 UTC, no other CDO job, at least 35 GB free before each run. Each count was
run twice:
- **traced**, with `AL_SEM_UP_WALK_WINDOW=1`, for the spans and the walk window;
- **untraced**, with `timeit.py`, for wall, CPU and process peak.

Before every untraced run, `timeit.py` waited its full 180 s for an idle host. The load at the
start was 2.8-3.8 and the host 86-88 % idle, so each record is flagged "noisy" by its 90 % bar.
All 10 outputs are byte-identical to the 1-worker run.

The 1-worker run = 1; the walk window is its peak over its own start:

| Workers | Up part (`job.0.impact-up`) | Literal pass (`prove.reach_effects`) | Wall | CPU | Process peak | Walk window: peak / start |
|---|---:|---:|---:|---:|---:|---:|
| 1 | 1 | 1 | 1 | 1 | 1 | 1.03 |
| 2 | 0.51 | 0.55 | 0.80 | 1.02 | 1.01 | 1.02 |
| 4 | 0.30 | 0.40 | 0.68 | 1.06 | 1.03 | 1.02 |
| **8** | **0.21** | 0.36 | **0.61** | 1.07 | 1.06 | 1.02 |
| 16 | 0.14 | 0.35 | 0.69 | 1.23 | 1.10 | 1.02 |

- **The up part at 8 is 4.8 times faster.** The union walk is negligible at
  every count.
- **The walk's own memory is small.** The walk window, with the peak mark reset after the entry
  inventory is built, grows by 2-3 % at any count. `scratchBytes` is one
  `seen` word per graph node for each scratch.
- **The whole-command numbers mix two changes.** `AL_SEM_REACH_WORKERS` also sets TLS-22's literal
  pass. The up part's own time is its span. The comparison with master at the same count is
  section 3.
- **8 stays the count.** At 16 the up part is faster, but the command is slower (x1.13 of
  the wall at 8) and uses more CPU and memory.
- `timeit.py`'s peak is the largest single process's `ru_maxrss`.

## 3. Master against the head at 8 (chunk c)

The spec's memory bar compares the head at 8 with master at 8 on the same input. Master already
runs TLS-22's literal pass at 8. Master's composite `impact --diff`, untraced, ran at 16:50 UTC,
load 6.7 at the start:

| `impact --diff`, 8 workers | Wall | CPU | Process peak |
|---|---:|---:|---:|
| master `4f2459a6` | 1 | 1 | 1 |
| head `b6536ae0` (section 2) | 0.78 | 1.00 | 1.01 |

- **The whole answer is unchanged:** master's composite output is byte-identical to the head's,
  the whole JSON of the full `impact --diff`.
- **The peak is +1.4 % over master**, under the spec's 5 % bar.
- The wall times come from separate runs at different loads (6.7 against 2.9), so they are not a
  clean comparison. The up part's own span is the clean number (section 2).

## 4. `--part up` at each count, and the byte comparison with master (chunk c)

`alsem impact --part up` over the same roots, given as `--root-id`s and taken from the
1-worker composite run. The head ran at 1, 2, 4, 8 and 16 workers, traced and untraced. Master
ran once. 16:47-17:14 UTC.

The memory check before each run waits for 35 GiB. That held off the head's runs for the first
ten minutes (16:34-16:44), and they ran at 16:54.

**All 10 head outputs are byte-identical to master's** (`cost.walkMs`, `walksUs` and
`scratchBytes` blanked). This is the outside reference on real data: the parallel and the serial
path share the new code, and master's output does not.

Master = 1; the walk window is its peak over its own start:

| `--part up` | Up part (span) | Wall (untraced) | CPU | Process peak | Walk window: peak / start |
|---|---:|---:|---:|---:|---:|
| master | 1 | 1 | 1 | 1 | (no window on master) |
| head, 1 | 0.84 | 0.66 | 0.86 | 1.00 | 1.03 |
| head, 2 | 0.54 | 0.68 (load 15.4) | 1.09 | 1.02 | 1.04 |
| head, 4 | 0.27 | 0.32 | 0.90 | 1.01 | 1.04 |
| **head, 8** | **0.18** | **0.28** | 1.01 | 1.01 | 1.05 |
| head, 16 | 0.13 | 0.24 | 1.13 | 1.03 | 1.07 |

- **Process peak at 8: +1.5 % over master.** Here the walk is the
  only thing that changes with the count (`--part up` runs no literal pass). The walk window
  grows with the count: per walk in flight, a scratch
  and a visitor and summary.
- **Noisy rows:** the head's 2-worker untraced run started at load 15.4 (56 % idle after
  `timeit.py`'s wait), so its wall time is high. Master's single run started at load 5.8. The
  spans are the cleaner numbers: x0.84 for the head at 1 is the spread between two
  runs of the same serial work.

## 5. `impact --base` at 1 and 8 (chunk b)

`impact --base HEAD~5 --no-tests --format json`, each run with a fresh base cache, traced and
untraced. 17:44-18:09 UTC, load 2.5-3.0 at the untraced starts. The plan was five counts; it was
cut to two for time, and the orchestrator agreed (2026-11-12).

| Workers | Up part (span) | Literal pass (span) | Wall | CPU | Process peak | Walk window: peak / start |
|---|---:|---:|---:|---:|---:|---:|
| 1 | 1 | 1 | 1 | 1 | 1 | 1.02 |
| 8 | 0.17 | 0.34 | 0.61 | 1.06 | 1.07 | 1.01 |

- **The up part at 8 is 6 times faster.**
- **The outputs are the same answer.** They differ only in two fields of every `--base` run: the
  base cache's folder (each run got a fresh temporary one) and the base build's millisecond
  timings. The two 1-worker runs differ from each other in exactly the same two fields.
- The process peak at 8 against 1 mixes in the literal pass (TLS-22), as in section 2. No master
  `--base` run was made. The comparison with master is the `--diff` one (section 3).

## 6. The resident engine (`cdo-speed`, chunk d)

The resident engine walks one root at a time, but it runs the reorganised code: the task
function, the shared captions with their lock, the scratch stash. Check: `scripts/cdo-speed
<CDO> --base-exe <master> --head-exe <head> --rounds 5`, 18:09-18:14 UTC, load 7.7 at the start
and 5.3 at the end. The full measurements are kept privately.

**PASS.**

| Row | CPU ratio, head/master | Wall ratio | Per-round spread |
|---|---:|---:|---:|
| round total (median) | 0.990 | 0.996 | 1.07 |
| impact (the up part runs here) | 0.932 | 0.929 | 1.56 |
| prove / explain / digest / query / tests | 0.99 / 1.20 / 1.02 / 0.94 / 1.10 | | 1.10-2.17 |
| warm-up: model build | 1.256 | 1.423 | one sample |
| warm-up: test universe | 0.962 | 1.018 | one sample |
| peak memory (VmHWM summed), ratio | 0.988 | | |

- The model build's ×1.256 CPU and ×1.42 wall are within the gate's 1.3 / 1.6 limits.
- They are noise, for two reasons. TLS-09's same-binary check on this host gave ×1.18 CPU and
  ×1.28 wall for the build (one sample each), and this change does not touch the model build.
- The per-call ratios scatter as TLS-09's same-binary check showed: about ±10 % per round, and
  more for the short calls.

## 7. Verdict

The change stays. Against the spec's keep-or-drop list (section 5):
- **Faster:** the up part at 8 is 4.8-6 times faster: 4.8 (`--diff`), 6.0
  (`--base`), 4.8 (`--part up`).
- **Walk window:** +1 to +5 % at 8 workers, depending on the run.
- **Peak against master:** +1.4 % (`impact --diff`) and +1.5 % (`--part up`) at 8, under the 5 %
  bar.
- **Same answer:**
  - every head output equals master's: `--part up` at every count, and the whole `impact --diff`
    at 8;
  - `--base` gives the same answer at 1 and 8.
- **The resident engine:** `cdo-speed` passes at about 1.00, memory ×0.988.

The count stays 8, shared with the literal pass. At 16 the command is slower and heavier
(section 2), so there is no case for a second setting.
