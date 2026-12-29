# ENG-107: the three unsplit resident buckets, split

**Measured** 2026-11-16 on the pinned baseline (`$CDO_WS`),
master `bbcbd603` plus this branch's census hooks (no behaviour change), `tools/census-probe
resident`, release, one run. Sizes
are given as shares, of the live bytes after one ask of each kind ("of live") or of the named
bucket; the full measurements are kept privately. The survey estimates quoted below come from Fable's
optimization survey 2 (2026-11-16; read-only, estimates; the copy the coord tasks name).

Accounting: each line is a drop delta, the bytes and allocations freed by dropping that part.
A shared allocation falls to the LAST holder dropped. Counts are taken before anything drops.
Allocator overhead is not included. Drop orders:
- **`fold.cones`:** the emit source's cone list, the records' fact cones, the records' coverage
  cones, the record map, then the emit source's graph, SCCs, `succ`, frames and `changed`. The
  fact cones are held by the records and the emit source, so they fall on the records' line.
- **`artifact.det`:** in the order of its table rows below (the probe's `eng107_split`).
- **`revision.store`:** the tree, then its base (the tree shares sections with the base), then
  the sited graph.

## What the three buckets hold

Each part's share is of its bucket:

| Bucket (share of live) | Part | Share |
|---|---|---:|
| `fold.cones` (0.16) | fact cones (`SccRecord.fact`) | **0.89** |
| | coverage cones (`SccRecord.cov`) | 0.02 |
| | record map (table and digests) | 0.01 |
| | emit source: typed-edge graph out-edges / nodes / unresolved | 0.06 / 0.00 / 0.00 |
| | emit source: SCCs / `succ` / frames / `changed` | 0.02 / 0.00 / 0.00 / 0.00 |
| | emit source: its cone list (no cone is held only there) | 0.00 |
| `revision.store` (0.13) | the tree (`CapabilitySnapshot`): `pd_solution` | **0.41** |
| | the tree: callsite index / operation index / facts / commit scopes / own `boundary` | 0.05 / 0.02 / 0.02 / 0.00 / 0.01 |
| | the tree base: `view` | **0.17** |
| | the tree base: coverage / typed edges / callsite resolutions | 0.09 / 0.08 / 0.08 |
| | the tree base: routine-order frames / event declarations / root classes / identities / boundary | 0.03 / 0.01 / 0.01 / 0.01 / 0.01 |
| | the sited graph | not measured (see Limits) |
| `artifact.det` (0.07) | `cone_derived` | **0.30** |
| | `summaries` | 0.26 |
| | `transaction_spans` | 0.19 |
| | upgraded bindings / event graph / resolved call edges / parameter roles | 0.06 / 0.04 / 0.03 / 0.03 |
| | reverse call graph / event-flow indexes / root classes / dependency routine ids | 0.03 / 0.03 / 0.02 / 0.01 |

The fact-cone and coverage-cone lines are shown with the hook's own bytes taken out: the hook
moves the cones into two new exact-size lists, freed on those two
lines. The `fold.cones` parts sum to slightly more than the old
bucket: those two lists and the part boxes. `artifact.det` sums to the same as
before; the tree and its base make the old `revision.store` (now
empty), and their allocations match it exactly.

Behind the cone lines (counted before any drop): most SCC records have a fact cone
and a coverage cone; every fact cone is also held by the emit source;
a fact-cone entry is 56 B (key `Arc<str>` 16 + `ConeFactEntry` 40); the distinct
keys' text is 0.05 of the fact cones. Coverage cones: reason strings and
unknown-target strings, both with few distinct texts.

## What it means for the queued tasks

- **ENG-108, coverage cones as bitsets: the retained cones are small; the copies are not
  measured.** The retained coverage cones are under 1 % of live, so a layout change to
  `CoverageCone` alone saves at most that (the survey estimated far more). But `coverage_record`
  (`capability_cone.rs`, `fn coverage_record`) clones each cone's `reasons` and
  `unknown_targets` into every member routine's row, and those rows are retained twice:
  `fold.coverage` and the tree base's `coverage`, about 1 % of live each. Those rows hold copies of the same few texts; how much of them is
  those strings is not measured here. The fold's transient unions are not measured either (a
  resident census cannot see a build transient). **Recommendation:** re-scope ENG-108 to the
  coverage strings end to end (the cones and both row stores), share the texts, and census
  `fold.coverage` and `tree_base.coverage` by field first. Bar: set from that census; a change to
  the retained cones alone is not worth an M task.
- **ENG-109, frozen fact cones as flat arrays: larger than estimated, bar from a ceiling.** The
  fact cones are 14 % of live. Their payload as a flat array is 0.45 of that, and
  the keys' text (0.05) stays wherever the entries live. That leaves **at most 0.50**
  for the B-tree layout, and it is a ceiling: the remainder also holds what only the entries
  own, namely the `Arc<CapabilityFact>` reps (a deep clone per direct fact, a separate copy from
  `fold.direct_full`), one joined `rep_key` per direct fact, the guards, and the key `Arc`
  headers (about 0.01). An estimate from the allocation count: without the keys and the
  cone `Arc`s, and with the nodes at two-thirds fill, many of the remaining
  allocations are entry-owned heap that a flat array keeps. Narrowing `dist` to
  `u32` alone saves **nothing** (36 B pads back to 40); it saves 0.03 only if `dist` becomes
  its own column, and 0.06 only if a second 4 B field (such as `guard` as a `u32` index) pairs
  with it. **Bar: at least about 0.23 of the fact cones' bytes**, to be confirmed by ENG-109's own first census, which
  splits the nodes from the entries' heap.
- **ENG-111, tree and tree-base stable-id strings: two large parts.** The tree's `pd_solution`
  (the survey's `derive_pd_arena`, which clones a stable id into
  every state) and the base's `view` are 8 % of live between them.
  How much is repeated id text is not measured: ENG-111's first step is a census of the strings
  in `pd_solution` and `view` (count, distinct, bytes). **Bar: at least 100 MiB live**, confirmed
  or adjusted by that census. The sited graph was not measured (see Limits); read it before
  choosing what to share, as the task says.
- **ENG-112, dense node ids and CSR in the cone layer: memory is modest.** The cone layer's graph
  is 1.3 % of live (of it, out-edges 0.70, SCCs 0.20, nodes 0.06, `succ` 0.04), plus the detector
  context's event graph (0.3 % of live) and reverse call graph (0.2 %). Memory alone does not justify an M-L change.
  **Bar:** the CPU case (survey: 3-6 % of analyze CPU, not measured here), at least 3 % measured
  twice, with at least 30 MiB live as a secondary.
- **ENG-113, memory-mapped dependency source text: the bucket is unchanged.** `bodies: source
  text + paths + provenance` is 2.6 % of live, the same bytes as in ENG-94's run.
  **Bar:** most of this census bucket goes, and `/proc/<pid>/smaps` shows the text
  as shared file-backed pages across two engine processes (the census cannot see a mapping, and
  RSS alone is not size evidence).

## New candidates (not in survey 2)

- In `artifact.det`: `cone_derived` (2.0 % of live, in larger allocations than the others on
  average; whether that is a few large blocks is an inference, not measured), `summaries` (1.7 %)
  and `transaction_spans` (1.3 %, in many small allocations).
- The coverage rows: `fold.coverage` and the tree base's `coverage` (about 1 % of live each), see
  ENG-108.

## Limits

- One run. The bytes are deterministic counts, but which artifacts are filled follows the
  probe's fixed asks.
- **The sited graph is not measured.** The probe builds its revision without seeding one, and a
  revision refuses to fill `Sited` afterwards (`src/engine/resident/revision.rs`), so no ask mix
  fills it. Measuring it needs the probe to seed one at construction. `SitedGraph`'s census hook
  compiles but has not run.
- `det.graph` and `det.cone` print zero: they are `Arc`s another holder still keeps, so
  their bytes fall on a later line (not the det total).
- The tree's sections it shares with its base are dropped with the tree's own `boundary` as one
  line (the tree's own boundary); the shared sections' bytes fall on the base lines.
- The B-tree node bytes inside the fact cones are not split from the entries' own heap.
- The CPU figures quoted as bars (ENG-108, ENG-112) have no artifact here.
