# TLS-27: the findings sort builds each key once

Task: TLS-27 (backlog entry in `docs/OUTSTANDING.md`, from the 2026-07-31 attribution work).
Branch `tools/tls-27-findings-sort`, base master `af0612da`.

## What changed

The findings sort (detector name in natural order, then location text, then root cause) used a
comparator that ran `compare_natural` and formatted both location strings on every comparison.
With many findings that is a great many tokenizations and string builds.

`sort_by_detector_location_cause` (`src/engine/l5/registry.rs`):
- `natural_ranks` sorts the distinct detector names once with `compare_natural` and gives each a
  `usize` rank; names that compare Equal share a rank, so ties fall through to the next key
  exactly as before.
- `sort_by_cached_key` builds each finding's key `(rank, location, root cause)` once. It is a
  stable sort, so ties on all three keys keep input order, as the old `sort_by` did.

Used by `role_scope_and_sort` and by `project_r4_findings` / `project_r4_findings_cross_app`
(`src/engine/l5/finding.rs`, each with its own location helper, unchanged).

## Tests (registry tests module, each with a discrimination proof)

- `natural_ranks_are_an_exact_monotone_image_of_compare_natural`: all pairs of 14 names,
  including Equal spellings (`d1`/`d01`).
- `findings_sort_by_natural_detector_then_location_text_then_cause`: the production path through
  `role_scope_and_sort`.
- `decorated_sort_equals_the_old_comparator`: 2,000 generated items against the old comparator,
  input index included.

Review: gpt sol and local Opus, two rounds each, both READY; no input found where the order
differs. Folded in: no second findings buffer (`sort_by_cached_key`), `usize` rank, `HashSet` of
names, test rework.

## Measurement (2026-11-12, the pinned baseline `$CDO_WS`, release-fast, 22 cores)

Command: `alsem analyze $CDO_WS --scope all --format json --deterministic`. Per binary 3 traced
runs (`ALSEM_TRACE=1`) and 1 untraced run under `timeit.py`; master first, then head. Before each
run: MemAvailable ≥ 35 GiB (it was ~51-53 GB) and 1-minute load < 10 (6.5-9.9).

Under `--scope all` (cross-app, the default) the sort runs inside the `crossapp.role_scope` span,
which wraps only `role_scope_and_sort`; the `l4_l5.role_scope_and_sort` span is the single-app
path and does not fire here.

Head `d14dd1c7`, with master `af0612da` = 1 (the full measurements are kept privately):

| | head |
|---|---|
| `crossapp.role_scope`, median of 3 runs | **0.09** |
| untraced wall | 0.95 |
| untraced CPU | 0.96 |
| untraced peak RSS | 1.00 |

The wall, CPU and peak rows are one run each, so their differences are within noise; the sort
was ~1 % of the run. All 8 stdout files are identical.
