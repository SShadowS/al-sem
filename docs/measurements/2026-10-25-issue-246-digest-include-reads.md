# #246 `alsem digest --include-reads`: the CDO cost (plan Task 2)

Measured 2026-10-25 on the pinned CDO workspace (`<CDO_WS>`, clean). Head `953a8e0e`, profile
`release-fast` (`--bin alsem`, built in a clean detached worktree), mimalloc as built. Peaks are kernel `VmHWM` through
`maxrss.py`. `Up` peak = the batch process's `VmHWM` (one worker). No source file was edited.

Method: 3 rounds, alternating flag off / on, one process at a time. The host load came from outside the container and
varied. Peaks barely move with load. Walls do, so CPU time (user+sys) is the primary cost figure. The full measurements
are kept privately.

## Argv

`F` = a file with a few roots, `G` = a file with many roots. "+R" = `--include-reads` appended.

| key | argv |
|---|---|
| d | `digest <CDO_WS> --file $F --format json` [+R] |
| h | `digest <CDO_WS> --file $G --format json` [+R] |
| ds | `digest <CDO_WS> --single-app --file $F --format json` [+R] |
| Up | `batch <manifest>`, jobs [a, d, h, ev, qt], `ALSEM_RETAINED_CENSUS=1`; a = `analyze <CDO_WS> --format sarif`; ev = `events fanout <CDO_WS> --format json`; qt = `query touches <CDO_WS> --table 18 --format json`; flag-on adds +R to d and h only |

## Results

Flag on over flag off (medians of 3):

| shape | CPU | wall | peak |
|---|---|---|---|
| d | 1.02 | 1.00 | 1.00 |
| h | 1.17 | 1.22 (load-noisy) | 1.07 |
| ds | 1.00 | 0.95 | 1.01 |
| Up | 1.10 | 1.09 | 1.09 |

The digest outputs grow in every shape.

## Admission

- `d`, `h` and `ds` with the flag stay below their rows in `src/engine/batch/admission.rs`. `Up` with the flag is above
  the `("digest", X)` row, so the rule fires.
- The raised row belongs to `--include-reads` alone, so it is a new kind with two rows, `("digest reads", X)` and
  `("digest reads", S)`. `("digest", X)` stays as it was, and W stays 4.

## Notes

- Most of the reads on `d` and `h` carry a `temp-state-incoherent` diagnostic, reason `no-l4-row`: the capability cone
  reaches far more code than the L4 summary, so the temp-state join finds no L4 row for the operation. Writes in the
  default output fail the join the same way.
- The witness can land a read on a resource-less `RecordRef` read: `fact_equivalent` compares `resourceId`
  only when both facts have one, so a RecordRef fact with no resolved table is a carrier for a read of ANY table. The
  evidence line is then not where the table is read.
- Both are older than this change (#69's join, the witness carrier rule); recorded as discoveries.
- With `--deterministic`, `events fanout` and `query touches` in a batch beside `digest --include-reads` are byte-equal
  to their standalone runs.
