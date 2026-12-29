# ENG-89: what the bytes of dependency site facts are

Measured 2026-11-15 on server1 (kraken tentacle), master `4dcf4b44`, on the pinned baseline
(`$CDO_WS`), under `scripts/cdo-slot`. Sizes are given as shares of the measured drop of the
site-facts bucket (= 1) unless said otherwise; the full measurements are kept privately. Tool:
`tools/census-probe resident` (counting allocator, requested sizes), which now splits
`session.dep_resolution.site_facts` by part.
Only the dependency side was measured; the workspace's own site facts (in the model build) use
the same type and would gain in proportion.

## Headline

**The bytes are the map's layout, not facts.** `site_facts` is a
`HashMap<ObligationId, SiteFacts>` whose table is far from full (hashbrown doubles it when it
is 7/8 full). Each slot is a 128 B key
and a 592 B `SiteFacts` plus a control byte, so the table alone is **0.94** of the measured
bytes. All the fields' heap together is 0.02. Most fields are empty on most sites.

## The split

| Part | Share |
|---|---:|
| table: (128 + 592 + 1) B per slot | 0.94 |
| keys' file path (`span.unit`, one `String` per key) | 0.04 |
| fields' heap (all of them) | 0.02 |
| remainder (heap the probe does not walk) | under 0.01 |

Every key is `ObligationId::CallSite`; caller ids are shared strings (`SharedStr`), so they cost
no heap here. `shrink_to_fit` would not help: the slots the entries need round
up to the same power of two.

`SiteFacts` has 23 fields: `receiver` (`Option<ReceiverFact>`, 56 B), 5 bools, `starts_object`
(a one-byte enum) and 16 others. By use, most used first (heap as a share of the fields'
heap):

| Field | Heap share |
|---|---:|
| `bare_scope_complete` (bool) | 0 |
| `receiver` (type text and object name) | 0.74 |
| `unqualified_record_op` (bool) | 0 |
| `validate_field` | 0.01 |
| `starts_object` (not `No`) | 0 |
| `start_method` | 0.0 |
| `run_trigger_excluded` | 0.14 |
| `table_event_raise` | 0 |
| `build_context` | 0.01 |
| `interface` | 0.0 |
| `run_target` | 0 |
| `dataset_run` | 0.07 |
| `open` | 0.01 |
| `request_page_may_cancel` (bool) | 0 |
| `record_table_unresolved` | (not walked) |
| `argument_codeunits` | 0.0 |
| `field_ref_validate` | (not walked) |
| `interface_closed_over` | 0.0 |
| `interface_holder` | 0.0 |
| `call_result_record` | (not walked) |
| `inherited_protected` (bool) | 0 |
| `interface_unmapped_enums` | 0 |
| `record_op_field_named` (bool) | 0 |

**Few sites** use any field beyond `receiver` and `bare_scope_complete`. So few sites would need
a box for the 16 fields proposal 1 would box (not the bools or `starts_object`).

## Who reads it

Lookups by `ObligationId`: `program_calls.rs` (the model's adapter, through `SiteFactsRef`),
`compiler_golden.rs:377` (`ProgramReport.site_facts`, a raw map), `impact_graph/project.rs:553`
and `:687-699` (which rebuilds a `CallSite` key from a `TableEvent` edge's caller, span and
callee fingerprint), `interface_holder.rs:233` and `:320` (other edges' ids), `aldump.rs:1827`.
Writers and raw-map holders: `interface_holder.rs:218` (mutates, `&mut HashMap`),
`session/dep_record.rs:343-368` and `:437`, `full.rs:3285-3303` and `:3382`
(`Arc<HashMap>`). So not every access goes through `SiteFactsMap`/`SiteFactsRef`
(`src/program/resolved.rs`). The census tallies at `resolved.rs:495` and
`session/workspace.rs:758` size `(ObligationId, SiteFacts)`; they encode nothing, but must follow
a layout change. (`prove_slice.rs` has its own, unrelated `SiteFacts`.)

## Shrink proposals

1. **A hot record and a boxed cold part** (the big one). Keep `receiver`, the 5 bools and
   `starts_object` inline, and move the other 16 fields into one
   `Option<Box<RareSiteFacts>>`. The record goes from 592 B to about 72 B (56 + 8 + the small
   fields). In today's table (520 B less per slot) that is ≈ **0.68**, less at most ~0.04 of boxes
   (~536 B each): **at least ~0.64**.
2. **No second copy of the key.** Every `ClassifiedEdge` already carries its `ObligationId`.
   Facts in a `Vec` indexed by a `u32` on the edge would drop the 128 B key, the table's empty
   slots, and the keys' file paths: after proposal 1, the table's 0.26 becomes ~0.06 of values
   plus under 0.01 of edge indices, and the paths' 0.04 go too, **about 0.24**. The catch: the
   lookups that rebuild or borrow another edge's key (`project.rs:687-699`,
   `interface_holder.rs:320`) need the index on those edges too (`TableEvent`, `Background`).
   The simpler alternative, a `Vec` sorted by key with a binary search, keeps the key and saves
   only the empty slots: about 0.10.
3. **Not worth it on its own:** interning `build_context` (few distinct contexts, very little heap)
   and the field strings (0.02 in all).

With 1 and 2 the bucket falls to at most about 0.12 of itself (values 0.06, boxes ≤ 0.04, field
heap 0.02, the rest under 0.01): **about 6 % off live memory** (the census after the asks, with
ENG-86), or a saving of 0.74 of the bucket with the sorted-`Vec` variant of 2. After the dependency
syntax trees (13 % of live), the cones (14 %) and the revision store (11 %), this is the largest
item left. Filed as ENG-91.
