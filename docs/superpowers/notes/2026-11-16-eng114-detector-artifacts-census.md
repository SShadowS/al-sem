# ENG-114: the detector artifacts and the sited graph, split

**Measured** 2026-11-16 on the pinned baseline (`$CDO_WS`),
master `82b75594` plus this branch's census additions (no behaviour change: a read-only
`ConeDerivedStore` census hook and probe code), `tools/census-probe resident --sited`, release,
one run. `--sited` builds the
sited graph from the same program the way the session does (`build_target_with` + `build_sited`)
and attaches it with `Revision::with_sited`, so this run's live total is
not comparable with censuses made without it; the default stays without. Sizes are given as
shares; the full measurements are kept privately.

Accounting as in ENG-107: drop deltas, a shared allocation on its last holder, counts taken
before any drop, allocator overhead excluded.

## What the three detector buckets and the sited graph hold

Each part's share is of its bucket:

| Bucket (share of live) | Part | Share |
|---|---|---:|
| `det.cone_derived` (0.02) | `events_pool` (ids of 4 B) | **0.69** |
| | `phys_writes_pool` / `phys_reads_pool` / `writes_all_pool` | 0.09 / 0.09 / 0.04 |
| | rows (36 B each, with their keys) / interner (strings stored twice) | 0.07 / 0.03 |
| `det.summaries` (0.02) | coverage records | **0.46** |
| | direct facts (416 B each) | 0.34 |
| | the map and its ids | 0.20 |
| `det.transaction_spans` (0.01) | `publishes_events` (many strings, few distinct texts) | **0.54** |
| | `pending_events` (many strings, few distinct) | **0.40** |
| | the rest (routines, tables, roots, ids, other lists) | 0.06 |
| sited graph (0.01, not measured before) | `node_ix` (a hash map node key → index) | **0.36** |
| | sites / nodes / stable ids / names | 0.21 / 0.16 / 0.13 / 0.07 |

The capacity lines say what the pools waste: unused slots in `events_pool` (0.07 of the pool),
`phys_reads_pool` (0.30) and `phys_writes_pool` (0.20), the doubling slack of a
pushed `Vec`.

## Levers, with bars

1. **Transaction spans' event names: share the texts (do in ENG-114).** Many event-name
   strings over few distinct texts hold 0.94 of the bucket; as shared strings (`SharedStr`, 16 B
   each, one text per name) they hold about 0.15 of what they hold now. **Bar: at least about
   0.75 of the bucket.** Output: the strings compare, sort, hash and print as before (`SharedStr` is the text).
2. **`det.cone_derived`'s event pool (file as a task).** Many ids a
   routine: every routine's window lists the events of its whole cone, and routines that reach
   the same publishers repeat the same window. How many windows are distinct is not measured: the
   task's first step counts them; sharing identical windows (one copy, many rows) could save most
   of the pool. Exact-size pools alone save about 0.10 of the bucket. Bar: set from the distinct-window count.
3. **`det.summaries`' coverage records (fold into ENG-108).** Many
   allocations a record: the same shape as `fold.coverage`
   and `tree_base.coverage` (each somewhat larger), the coverage strings ENG-108 was re-scoped to cover.
   A third copy of them, so ENG-108's census should include it.
4. **`det.summaries`' direct facts (file as a task).** Held by value. The
   fold keeps its own direct facts (`fold.direct_full`; these are 0.52 of its bytes); whether these are copies of
   those (shareable as `Arc<CapabilityFact>`) is not measured here. Bar: from that check.
5. **The sited graph's `node_ix` (file as a task).** A hash map from node key to index
   beside a node list less than half its size; if the nodes are sorted by key (or can be), a binary
   search replaces it. Bar: most of the map's bytes, after checking the lookup's hot-path cost.

## Limits

- One run. Byte counts are deterministic for one input.
- The summaries' "rest" line holds the map, its keys and every summary's routine id; not split.
- Lever 2's saving depends on a count this census does not make.
