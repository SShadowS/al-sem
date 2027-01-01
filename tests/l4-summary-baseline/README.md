# L4 summary frozen baseline (Task B1 — old-Jacobi retirement)

These files are the **complete-internal-surface** `RoutineSummary` baseline that
`tests/l4_summary_differential.rs` asserts the v2 interned-columnar
`EffectStore` solver against, after the old Jacobi solver was retired (spec
`docs/superpowers/specs/2026-07-22-l4-dbeffect-store-and-retirement-design.md`,
Part B).

## What is frozen

Each `<fixture>.baseline.txt` is the pretty-`Debug` (`{:#?}`) rendering of the
fixture's v2 output `HashMap<String, RoutineSummary>`, with the outer map sorted
by `routine_id` for determinism. This captures **every** `RoutineSummary`
field — `db_effects` (sequence + order, `effect_key`, op/table/operation, temp,
via, `record_variable_id`), `uncertainties`, `has_unresolved_calls`,
`parameter_roles`, `in_recursive_cycle` — i.e. the complete internal surface,
NOT the `stable_summary_fingerprint` (which omits internal fields).

`cdo-whole-program-digest.txt` is the SHA-256 (hex) over the same canonical
`{:#?}` rendering of the CDO whole-program v2 output (every routine of the
DO source-only workspace — too large to commit readably, so frozen
as a digest).

`cdo-reverse-index-digest.txt` is the SHA-256 (hex) over a *different*
canonical serialization: `ReverseEffectIndex::build`'s answer, not
`RoutineSummary`. For every table id in the frozen effect universe (sorted),
the sorted list of `bundle.routine_id(ix)` that `up_table(table_id)` returns,
rendered as a `BTreeMap<String, Vec<String>>` (`{:#?}`) so ordering is
unambiguous both across table ids and within each table's routine list. See
"The reverse-index digest" section below for corpus, coverage, and the
regeneration command — it follows a different (stronger) capture discipline
than the `RoutineSummary` baselines above.

## Provenance — captured at parity with the old Jacobi solver

- **Pre-deletion tag (old oracle one `git checkout` away):** `l4-pre-jacobi-deletion`
  (an annotated tag pointing at `f295ef8`, `docs(l4): 8020/CDO re-measure note —
  Part A store redesign`), the HEAD of `feat/l4-summary-redesign` immediately
  before Part B began. Citing the tag rather than the bare SHA keeps this
  instruction reachable across a squash-merge, which would otherwise leave
  `f295ef8` unreferenced by any branch and eligible for GC. `git checkout
  l4-pre-jacobi-deletion -- src/engine/l4/summary_runner.rs` restores the old
  `compute_summaries_with_leaves` for forensic re-differencing.
- The baselines were regenerated from **v2** while the old solver still existed.
  In the same working tree the differential's `cross_check_v2_equals_old_*`
  tests (fixtures) and `cdo_whole_program_v2_parity` (CDO) were **green** — so
  at capture `baseline == old == v2`. Those two v2==old cross-checks were kept
  live through the R3b/aldump-cut steps and deleted only in the final commit
  that deletes the old solver, leaving `v2 == frozen-baseline` as the permanent
  regression anchor.

## Re-freeze log — `cdo-whole-program-digest.txt`

Every regeneration of the CDO digest is recorded here, with the evidence that
root-caused the movement. The frozen baseline's independent oracle (the old
Jacobi solver) was retired, so a bare "regenerated, tests green" entry proves
nothing — see the warning at the end of this file.

### 2026-07-25 — `d3fc4f0e…d42d401` → `d9eac0c7…37def214` (more routines)

**Cause:** the conditional enclosing-member discriminator on the INTERNAL routine
id (commit `c4c3d03`, `feat/l3-substrate-and-parked-items` task 3). `canonical()`
sorts the summary map by `routine_id` and the map is KEYED by it, so this moves
both the ordering and the population: member triggers that previously collided on
one id now get one entry each.

**Evidence — exact single-variable attribution, not a masked-diff argument.**
Disabling the one behaviour this task added (short-circuiting the conditional
7th-key-part append in `ids::encode_canonical_routine_key`, leaving the rest of
the tree at `c4c3d03`) reproduces the OLD frozen digest `d3fc4f0e…` **byte for
byte**, with the routine count back at its old value. Nothing else in the tree contributes
to the movement — an unrelated regression could not have hidden, because it would
have moved that run too. This is strictly stronger than the "mask the ids and
compare the remainder" method used for the committed goldens, which is available
only when you cannot toggle the schema.

**Characterization** (canonical `{:#?}` renderings dumped with and without the
discriminator, then compared):

| measurement | value |
|---|---|
| routine ids unchanged (member-less: procedures, object-level triggers) | most of the old ids |
| member-bearing ids replaced | the rest of the old ids |
| member-discriminated ids minted | more than were replaced |
| population delta | up |
| ids violating the `{modelInstanceId}/{64 lowercase hex}` shape | **none** |
| lines retaining a BARE 64-hex run after masking `r0/`-prefixed ids | **none** (both dumps) |
| unchanged-id records byte-identical after masking | nearly all |
| unchanged-id records that differ | a few |
| new struct/variant shapes, new `via` / `op` / uncertainty-`kind` values | **none** — the value domains are identical |

- The delta matches a figure measured by a different route before this change
  existed.
- The replaced and minted ids reconcile with the CHANGELOG's independently-measured
  DO collision groups, none of which is left: of the member-bearing ids that moved, only some
  actually COLLIDED (a member-bearing id with no same-named sibling moves without
  ever having collided); the delta equals the routines in those groups less one
  per group, which is consistent with the remaining ids being singletons.
- The differing records change ONLY `DbEffect` membership (more lines
  removed than added — a cone SHRINK, mostly `via: "implicit-trigger"`
  entries) and `has_unresolved_calls`. That is the documented mechanism: a
  colliding id's cone was `(one sibling's direct facts) ∪ (cone over ALL
  siblings' callees)`, so de-colliding removes cross-body splices. No field, no
  shape, and no value domain moved.

**Note on what runs this.** This paragraph is stale as written above (kept for
history) — a later fix wave (`scripts/cdo-gate`'s own `⟨task-3 fix wave, review
I-2⟩` comment) added `--test l4_summary_differential` to `cdo-gate` precisely
because this digest had no runner. As of this writing `scripts/cdo-gate`
DOES execute the whole `l4_summary_differential` binary (no test filter) under
`ENFORCE_CDO_WS=1`, so both `cdo-whole-program-digest.txt` and
`cdo-reverse-index-digest.txt` below run there, in addition to
`scripts/check-goldens` (whenever `CDO_WS` is set) and the explicit commands
below.

## The reverse-index digest — `cdo-reverse-index-digest.txt`

Added closing scope-reverse-index-consumer.md §4.2 level 2's third bullet (the
task-6 report flagged it as deliberately not done — no `CDO_WS` on that
machine, and this repo's `CDO_WS` **is** the DO workspace, so a capture against
it is honestly labelled `cdo-`, not a mislabelled DO capture).

- **Corpus:** the private workspace `CDO_WS` named at capture (this
  repo's only `CDO_WS`), assembled the same way as
  `cdo_whole_program_v2_matches_frozen_digest` (at capture: L3's
  `assemble_and_resolve_workspace_default` → `SymbolTable::build` → `resolve_calls`
  → `build_event_graph` → `build_combined_graph` → `tarjan_scc`; since engine-switch
  S9.5d the production model's own calls and events, re-frozen then), then
  `compute_summaries_v2_bundle_with_leaves` to get the compact `SummaryBundle`
  `ReverseEffectIndex::build` reads. At capture: every routine with rows, and
  every table and effect in the frozen universe.
- **What it covers:** `ReverseEffectIndex::up_table`, exhaustively over every
  table id in the universe — the same `up_table` the exhaustive oracle
  comparison already checked table-by-table in the same test run. It does NOT
  additionally freeze `up_effect`/`touches_effect`/`ancestors_touching`/`down`;
  those stay under the LIVE oracle (§4.2 level 2's other bullets, in the same
  test), which is the stronger mechanism — see `scope-reverse-index-consumer.md`
  §4.4 for why a golden/digest with no oracle is explicitly NOT recommended as
  the sole mechanism. The digest exists only to additionally pin that this one
  answer does not drift silently between runs where nobody happened to break
  the oracle comparison's assertions but the OUTPUT still moved (e.g. an
  ordering change that both sides of a diff happen to agree on).
- **Capture is mismatch-guarded, not just at digest-write time but by
  construction:** the digest computation lives at the TAIL of
  `cdo_reverse_index_matches_slow_oracle`, textually after every exhaustive and
  sampled oracle assertion in that same function. Since Rust runs a test
  function's statements sequentially within itself (unlike separate `#[test]`
  functions, which may run in parallel or any order), reaching the digest code
  at all is proof the oracle already agreed in this run — a panic anywhere
  above prevents the digest from ever being read OR written. This is a
  same-run version of this file's own `baseline == old == v2`-at-capture
  discipline above, using the still-live oracle in place of the now-deleted old
  Jacobi solver.
- **Where it's minted/checked:** `tests/l4_summary_differential.rs`,
  `cdo_reverse_index_matches_slow_oracle` (the same function as the oracle
  differential — see its doc comment). Gated by `cdo_ws_or_enforce()`: skips
  silently when `CDO_WS` is unset, panics under `ENFORCE_CDO_WS=1`.
- **Regenerate:**
  ```bash
  CDO_WS=<path> ENFORCE_CDO_WS=1 REGEN_TEMP_GOLDENS=1 \
    cargo test --profile release-fast --test l4_summary_differential \
    cdo_reverse_index_matches_slow_oracle -- --nocapture
  ```
  Regen is a measurement: it re-runs the full oracle comparison first (so a
  regen against a broken index fails before it can write a new digest) and
  only then writes. Inspect why the digest moved before committing a new one —
  the table-touch population is real BC source, so a movement means either a
  real workspace change (DO/CDO app version bump) or an engine behaviour
  change, never a formatting artifact.

## Regenerating the `RoutineSummary` baselines (a deliberate, engine-intended re-freeze)

```bash
REGEN_TEMP_GOLDENS=1 cargo test -p al-call-hierarchy --test l4_summary_differential
# CDO digest additionally needs the workspace:
CDO_WS=<path> REGEN_TEMP_GOLDENS=1 cargo test -p al-call-hierarchy --test l4_summary_differential cdo_
```

Regen is a **measurement**, never a blind bless — inspect the diff and
root-cause any movement before committing (the old solver is at the
`l4-pre-jacobi-deletion` tag, `f295ef8`, for re-differencing).

**Dumping the CDO rendering for an attribution.** The CDO digest is a hash, so
a re-freeze compares the canonical `{:#?}` renderings themselves:
`L4_CANONICAL_DUMP=<file>` makes `cdo_whole_program_v2_matches_frozen_digest`
write the rendering it hashes (it still checks or regenerates the digest as
usual). Dump the tree under test and the same tree with the one behaviour
switched off, then compare record by record; the switched-off run must
reproduce the frozen digest byte for byte.

```bash
CDO_WS=<path> ENFORCE_CDO_WS=1 L4_CANONICAL_DUMP=/tmp/l4-cdo.txt \
  cargo test --profile cdo --test l4_summary_differential \
  cdo_whole_program_v2_matches_frozen_digest -- --nocapture
```

## Re-freeze log

- **2027-01-01, ENG-759** (a guard that asks `IsTemporary` without `Rec.` counts as one).
  The whole-program value moved; the reverse index didn't. Measured by dumping the canonical
  serialization with the program before the change (reproduces the old digest exactly) and with the
  new one. A few routines moved, none added or removed, and only in the temp state of `db_effects`
  rows: every moved row goes `|pN` -> `|t`. Each was read at the source: a procedure that starts
  with such a guard, or one that calls it on its own record. (The digest was written from the dump's
  printed value, not by a regen.)
- **2026-12-30, ENG-1306** (a table's procedure called without `Rec.` on a page with
  `SourceTableTemporary` runs on the page's temporary record). Whole-program `f823a8ba…` ->
  `3b3adceb…`; reverse index unchanged. Measured by dumping the canonical serialization with the
  program before the change (reproduces the old digest exactly) and with the new one. A few routines
  moved, none added or removed, and only in `db_effects`: every moved row is a stored one that is
  temporary now, or a stored one that went because the same row was there as temporary already.
  ENG-1307, in the same commit, moves nothing here. (The digest was written from the dump's printed
  value, not by a regen.)
- **2026-12-26, ENG-1126** (a page saved from code writes its row and runs its modify triggers).
  Whole-program `57493716…` -> `f823a8ba…`; reverse index `d37af63c…` -> `b6f1d4cb…`. Measured by
  dumping the canonical serialization with the program before the change (reproduces the old digest
  exactly) and with the new one. Routines above a page save got the save's effect; no effect was
  lost, and no routine was added or removed. Where it isn't known whether the save writes, the
  routine got the reason `page-save-undecided` instead. The reverse index follows from the new
  effects, and its check against the slow oracle passed.
- **2026-12-25, ENG-1090** (a guard at the start of a routine also covers the record it hands on).
  Whole-program `859ea94c…` -> `57493716…`; reverse index unchanged. Measured by dumping the
  canonical serialization with the program before the change (reproduces the old digest exactly) and
  with the new one. A few routines moved, none added or removed, and only in the temp
  state of `db_effects` rows: every moved row goes `|pN` -> `|t`. Each was read at the source. A
  routine that starts with a guard that stops when the record isn't temporary, and then passes it on,
  hands on a temporary record; its callers move with it.
- **2026-12-24, ENG-1026** (`temporary` on a `var` parameter is no proof). Whole-program
  `35338170…` -> `859ea94c…`; reverse index unchanged. Measured by dumping the canonical
  serialization with master's program (reproduces the old digest exactly) and with the new one.
  Some of the routines moved, none added or removed, and only in the temp state of `db_effects`
  rows. Every moved row has one of three causes, each read at the source:
  - `|u` -> `|f`: reads in a body that an `#if` splits. Their records are
    local and stored, and the body has no `with`, so the declarations count again.
  - `|u` -> `|t`: inserts reached only through an interface call, which hands over a
    local temporary record. The records a call through an interface hands over are now followed.
  - The fewest rows, `|t` -> `|pN`, or `|pN` beside `|t`, or `|f`: the record is a parameter declared
    `var ... temporary`, or is handed on to one, so its state is the caller's. The `|f` rows are a
    stored record that a caller hands to such a parameter, the defect this change is about.
- **2026-10-07, engine-switch S8 gap 1** (`408926b3`, a table method's `Rec` follows its
  receiver's temp state). `90d246d6…` -> `c771d616…`. Measured by dumping the canonical
  serialization at `f221d190` (matches the old digest) and at the branch head. Some
  routines moved; no routine was added or removed; every moved effect was `|f`
  (Known(false)) on an operation inside a table method. They are now
  `|p4294967295` (the method's own `Rec`, the receiver index), `|t` (a temporary
  receiver), `|pN` (the caller's own `var` parameter is the receiver), or `|u` (a few, a
  receiver that is not a declared record variable). The event-edge substitution
  (`239a157d`) moved nothing here.
- **2026-10-07, engine-switch S9.0c** (the lowerer models ternary, `is`/`as` and the list
  literal instead of an opaque `Unknown`). `c771d616…` -> `9e72fb92…`. Measured by dumping
  the canonical serialization with the three new lowering arms disabled (reproduces
  `c771d616…` exactly) and enabled. A few routines moved, none added or removed: they gain the
  calls inside their ternaries, with those calls' uncertainties. L3's legacy resolver, which this
  digest still uses, cannot resolve every one of them.
- **2026-10-31, the `continai-gaps` merge** (be30f123, 2026-10-28). Whole-program
  `eb68cefc…` -> `e58ca2fb…`; reverse index `ca9a0a94…` -> `9addc20a…`. Measured on the
  pinned `bc3ccb18` baseline by dumping the canonical serializations (a throwaway hook)
  at the commits named below. No routine was added or removed.
  - e28ae5be (G10, `[InternalEvent]` routines are event publishers) is the first move of
    the whole-program digest (bisected; 39943661 matches `eb68cefc…`). It is a re-key
    only: DO's `[InternalEvent]` routines are now `event-publisher`s, which their
    routine id hashes, and their
    summaries are unchanged (empty). No other routine moved.
  - 2a34ae70 -> 2efe7b6a: many routines moved. Far more effect keys were added than gone.
    Nearly all the gone keys are the same effect with temp state `u` now `t` (b582bf82:
    a local RecordRef opened only temporary is temporary under branching) and the rest are
    operations renumbered by one (G41,
    3cb3d4ea: a bare dataitem `CalcFields` is now an operation). The added keys come from
    new combined-graph edges (none removed): mostly page/report runs into lifecycle
    triggers (354f4618, 1176934a, cb4e95b3), then calls the once-ambiguous overload
    sites now bind (b582bf82 and the argument-typing commits), and an implicit
    `OnValidate` trigger (G41). A few routines lose `has_unresolved_calls`.
  - The reverse index's oracle comparison passed in the re-freezing run (it runs before
    the digest). Per table, the ancestor lists only grew (nothing
    removed, the same tables), from the same new edges.
- **2026-11-01, the routine-id migration** (context-server design r3 §6.7: internal
  routine ids are `{app scope}/{64 hex}`, no longer `{modelInstanceId}/{64 hex}`).
  Whole-program `e58ca2fb…` -> `68cb79be…`; reverse index `9addc20a…` -> `ebe586c3…`.
  Exact single-variable attribution on the pinned `bc3ccb18` baseline: with
  `ids::routine_app_scope` temporarily returning `"r0"` (the prefix this source-only path
  used before) and nothing else changed, both tests reproduce the OLD digests byte for
  byte; with the app scope they give the new ones. CDO is one app, so every id keeps one
  common prefix and `canonical()`'s sort by `routine_id` is unchanged; only the id text
  moved. The reverse index's oracle comparison passed in the re-freezing run.
- **2026-11-11, ENG-07** (`alsem/eng-07-request-page-triggers`, engine limits L20).
  Whole-program `a0ce2366…` -> `f9c5d1e1…`; reverse index unchanged. No routine
  was added or removed. Single-variable attribution on the pinned baseline
  (`cdo` profile): the branch head `a4ed771e` gives `f9c5d1e1`; the same tree with only the
  report and XmlPort request-page names removed from `resolver::run_triggers` (the
  `is_trigger` filter kept) gives `a0ce2366` byte for byte. So the request-page triggers
  alone move it, and the trigger filter moves nothing on CDO. Dumps (`L4_CANONICAL_DUMP`,
  branch against switched-off): a few routines moved, each gaining only `opaque-callee`
  uncertainties already present in many other summaries. They reach
  a report's request-page trigger, whose cone carries them. No `db_effects`
  change, no uncertainty removed, no new shape or value domain. Pages
  that run a Base App report gain a run pair but no
  summary change.
- **2026-11-12, ENG-12** (`alsem/eng-12-record-ops`, engine limits L35/L36/B10). Whole-program
  `f9c5d1e1…` -> `8e952ad5…`; reverse index `bf331871…` -> `b7a20797…`. Measured by dumping the
  canonical serialization (`L4_CANONICAL_DUMP`) at master `26526e7c` (matches the old digest)
  and at the branch head. A few routines moved, none added or removed; every change is the
  new `GetBySystemId` record read (L35): `GetBySystemId` read effects added, and the same
  `Modify` effects under renumbered operation ids (the reads come first in their
  routines). Some of them own the CDO sites, the callers inherit their effects. The table is
  `unknown` because this model is single-app. The reverse index moves with the same reads.
- **2026-11-13, ENG-25** (`alsem/eng-25-parenless-record-ops`). Whole-program `8e952ad5…` ->
  `fde6e4f3…`; reverse index `b7a20797…` -> `e35456be…`. Measured by dumping the canonical
  serialization (`L4_CANONICAL_DUMP`) at the old digest (master `60981a1f`'s tree, unchanged
  since ENG-12) and at the branch head `dea62b43`, and comparing each routine's records with
  the operation and loop ordinals (`/opN`, `/loopN`) stripped, since a new operation renumbers
  every later one in its routine. No routine was added or removed. Many of them move,
  all in their effects, none in any other field. (A first freeze at `2c867002`, `e8f8074c…`,
  also moved ordinals where a local record with the name of a record method was read as a call on
  `Rec`, the review-round-1 defect; the effects were the same.) No effect is
  removed and no write operation's effect changes. Every added effect is a read or a cursor
  step written without parentheses in expression position (`if R.IsEmpty then`,
  `exit(R.Count)`, `if Setup.Get then`): mostly IsEmpty and Count,
  then FindFirst, Get, Next, FindSet, FindLast and Find. The
  operations sit in few of the routines; the other routines inherit them through their calls.
  `unknown` tables come from RecordRef `Count`/`IsEmpty`. The reverse
  index moves with the same reads.
- **2026-11-16, ENG-99** (`alsem/eng-99-shared-globals`, owner-approved id change). Whole-program
  `b2624796…` -> `ddec4d61…`; reverse index unchanged (`cdo_reverse_index_matches_slow_oracle`
  passed in the landing run). Measured by dumping the canonical serialization
  (`L4_CANONICAL_DUMP`, `cdo` profile) at master `77ed235b` (matches the old digest) and at the
  branch head `145f84ca`. The same routines and line count on both sides. Few lines differ,
  each a record-variable id of an object global, `{routine}/rv/{name}` ->
  `{object}/grv/{name}`. With every
  `…/rv/<name>` and `…/grv/<name>` reduced to its name, the two renderings are byte-identical, so
  no effect, uncertainty, temp state, table or ordering moved: only the id.
  (The digest was written from the head dump's printed value, not by a regen.)
- **2026-11-20, ENG-30** (`alsem/eng-30-p1-fixes`, the `with`/untrusted opacity rule, sol
  rounds 7 to 10). Whole-program `f0ce9548…` -> `79c0363f…`. Measured by dumping the canonical
  serialization (`L4_CANONICAL_DUMP`, `cdo` profile) at master + the counter `b46e6174`
  (matches the old digest) and at the branch head `d6cba139`. The same routines on both sides,
  none added or removed. Some of them differ, each only in effects whose temp state goes from
  `Known(false)` to `Unknown` (each with its `effectKey` suffix `|f` -> `|u`).
  They come from operations of a routine opaque to names (its body is untrusted, ENG-14/ENG-79: no
  tree), which are now `Unknown`
  (`OpTemp::get` answers `unknown` for an opaque routine), carried into its callers. No
  effect, table or ordering moved otherwise. (The digest was written from the head dump's
  printed value, not by a regen.)
- **2026-11-20, ENG-145** (`alsem/eng-145-aliases`, RecordRef aliases end G36 guards and the
  RecordRef temp derivation). Whole-program `79c0363f…` -> `4041daeb…`. Measured by dumping the
  canonical serialization (`L4_CANONICAL_DUMP`, `cdo` profile) at master `425c108d` (matches the
  old digest) and at the branch head `62e8c9b6`. The same routines on both sides, none added or
  removed. A few of them differ, each only in one effect whose temp state goes from `Known(false)`
  to `Unknown` (`effectKey` suffix `|f` -> `|u`): `Count` (nearly all) and `FindFirst` reads on a
  RecordRef whose table is not resolved, from a few distinct operations. Their `Known(false)` was
  `record_types`' RecordRef derivation (`RR.Open(n)` with no temporary flag); ENG-145's one
  predicate (`may_be_rebound_elsewhere`) withholds it when the RecordRef is a parameter or global
  joined with another, aliased, assigned, or passed to a call. No write, table or ordering moved.
  (The digest was written from the head dump's printed value, not by a regen.)
- **2026-11-23, ENG-177** (`alsem/eng-177-loaded-every-assignment`, head `9300584d`; a parens-less
  record operation in a condition is an operation leaf of the statement tree). Whole-program
  `4041daeb…` -> `28079474…`; reverse index unchanged. No routine was added or
  removed. Exact single-variable attribution: with only the new leaf disabled
  (`ir_walk::harvest`'s `op_id_by_expr` lookup filtered out), the test passes against the old
  digest. The canonical dumps (`L4_CANONICAL_DUMP`, off against on) differ in
  a few routines, and `aldump --r3a2-summary-core` moves the same ones, named through the fingerprint
  inventory. Each loads its own `var` parameter in a condition before it reads it, so
  `requires_loaded_at_entry` and `mutates_before_load` go to `No`; the tree used to leave that load
  out.
- **2026-11-14, ENG-19** (`alsem/eng-19-request-page-runs`, engine limits L20). Whole-program
  `fde6e4f3…` -> `b2624796…`; reverse index unchanged. Measured by dumping the canonical
  serialization (`L4_CANONICAL_DUMP`) at master `6852a891` (matches the old digest) and at the
  branch head `bc332bee`. No routine was added or removed. Some of them move, each by
  exactly one added `dynamic-dispatch` uncertainty and nothing else: no effect is added or removed.
  The uncertainty sits on `Report.RunRequestPage(<run-time id>, …)` operations, which
  ENG-19 turns from a built-in into a dynamic run; nearly all of the moved routines are
  callers that inherit it.
- **2026-11-18, ENG-20** (`alsem/eng-20-request-page-trigger-id`, engine limits L20; owner
  decision q-20261118T113518-4b94aa60, option C). Whole-program `ddec4d61…` -> `f0ce9548…`;
  reverse index `e35456be…` -> `c62fae9b…`. A request page's own trigger gets its own id part,
  so its internal routine id moves. Measured by dumping the canonical serialization
  (`L4_CANONICAL_DUMP`) at master `a73b4bf6` and at the branch: the two renderings are the same
  size, with as many `routine_id` lines each, and the line-sorted diff is exactly the
  `routine_id` lines renamed (CDO's request-page triggers; `cdo-before-after` counts the same
  stable ids). Every summary byte is otherwise unchanged; records re-sort by the new ids. The
  reverse index maps tables to the same routine ids, so the same renames move it.
- **2026-11-11, ENG-06** (`alsem/eng-06-b9-fieldref-validate`, engine limits B9/B10).
  Whole-program `46ef73cc…` -> `a0ce2366…`; reverse index unchanged. No routine
  was added or removed. Exact single-variable attribution on the pinned
  baseline, by switching off ENG-06's two summary-moving behaviours, (A) the open record
  edge (`program_calls::open_record_edge` emitted at neither site) and (B) the decided
  `FieldRef.Validate` operation (`SiteFacts::field_ref_validate` never set):
  branch `a0ce2366`; A off `46ef73cc`; B off `a0ce2366`; both off `46ef73cc`. Both-off and
  A-off reproduce the frozen digest byte for byte, so (A) alone moves it and (B) moves
  nothing on CDO. Dumps (`L4_CANONICAL_DUMP`, branch against both-off): a few routines moved;
  some of those gain exactly one `record-table-unresolved` uncertainty (a RecordRef
  `Modify()`/`Modify(false)`/`Insert(false)` on a table not known, which raise any table's
  events: loaded code subscribes and symbol-only tables are loaded); nearly all flip
  `has_unresolved_calls` false -> true (those owners and their callers); no `db_effects`
  change, no uncertainty removed, no new shape or value domain.
- **2026-11-10, engine limits wave 2** (`integrate/w2`). Whole-program `46c002a2…` -> `46ef73cc…`;
  reverse index `ce2b1abf…` -> `bf331871…`. Exact attribution on the pinned
  `bc3ccb18` baseline, on the wave-2 head: with three things switched off together, and nothing
  else changed, both tests reproduce the OLD digests byte for byte. The three are `dataset::starts_object`
  answering no for a report's SaveAs*/Execute/Print and a query's Open/SaveAs* (B6), `dataset_operations`
  returning nothing (B6: the platform's dataset reads and XmlPort writes), and
  `attach_flow_field_reads` doing nothing (B5: reads through a FlowField's CalcFormula). The first alone
  moved both digests but did not restore them. So no other wave-2 change moves a DB effect here.
- **2026-11-07, the round-2 fix branches** (`integrate/r2-fixes`, head `cb123d31`).
  Whole-program `b696264e…` -> `46c002a2…`; reverse index `9576f2c0…` -> `ce2b1abf…`. (The
  `b696264e…`/`9576f2c0…` pair was minted by F1, `58dc4781`, and recorded only in
  CHANGELOG.) Measured on the pinned `bc3ccb18` baseline by dumping both canonical
  serializations (a throwaway hook, not committed) at master `bd67f4df` (reproduces the old
  digests), at each fix branch alone, and at the integration head (reproduces the new
  ones). No routine was added or removed, no field other than `db_effects`
  moved. The head is exactly the two branches' changes added together (routines moved by
  one branch are byte-identical to that branch; the ones moved by both carry the union).
  - `fix/r2-counts` (`5669e80b`): moves neither digest (both byte-identical to master).
  - `fix/r2-inventory` (`31268307`, a named return value of a record type is a record
    variable): a few routines, many more effect keys added than gone. The new operations are
    the `Get`s and `Insert`s that procedures do on their own named return record (a later
    operation in one of them is renumbered `op0` -> `op1`). `Get(…)` calls that a table
    procedure does on its own `Rec` go from temp state `u` to `f` where a caller
    passes its named return as the `var` receiver, which
    is now a declared, non-temporary record. The Temp Blob half of the branch touches no DB
    effect, so it moves nothing here. Reverse index: one table gains a few routines.
  - `fix/r2-temp-events` (`88ba4f76`): some routines, about as many effect keys added as gone.
    A RecordRef opened from a table's own record is now typed to that table instead of `unknown`
    (temp state stays `u`). Temp-record guard: deleting a temporary record with `RunTrigger` false
    no longer enters subscribers that leave at once for such a delete, so the routines that reach it
    lose those subscribers' effects. The reverse index follows from both. The per-table changes equal the ones computed from the
    whole-program dump.
  - The reverse index's oracle comparison passed in the re-freezing run.
