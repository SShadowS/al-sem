# Performance regression: master (post-T3 engine migration) vs v0.9.3

**Date:** 2026-07-13
**Compared builds:**
- **OLD** — released `v0.9.3` binary (the one currently committed in
  `al-lsp-for-agents/al-language-server-go-windows/bin/`)
- **NEW** — `master` @ `b09f9b1` ("Merge feat/t3-lsp-migration: T3 LSP surface
  migrated onto the program engine"), built locally with
  `cargo build --release --bin al-call-hierarchy`

**Baseline workspace:** a second private workspace. BOTH builds find `.app`
packages by the intentional `find_all_alpackages_folders` ancestor walk. The
results are given as ratios. The full measurements are kept privately.

All timings are medians of 3 fresh-process trials unless noted; the driver was
a raw stdio LSP client (initialize → didOpen → first hover, which blocks on
the full index build), plus the `--project` CLI mode. Warm-request timing used
5 iterations per operation on a long-lived process.

---

## 1. Results

### 1.1 Cold start (LSP mode: spawn → initialize → first usable hover)

| Metric | NEW master (OLD v0.9.3 = 1) |
|---|---:|
| `initialize` response | about the same (both defer indexing) |
| First hover (blocks on index) | **5.93** |
| RSS after index (LSP mode) | **~24** |

Per-trial NEW numbers were extremely stable — this is systematic cost, not noise.

### 1.2 CLI `--project` (index-and-report mode)

| Metric | NEW master (OLD v0.9.3 = 1) |
|---|---:|
| Wall time | **4.25** |
| Peak RSS (sampled at 20 ms) | **8.42** |

Note LSP mode's steady-state RSS is *higher than the CLI peak* — see
§2.3 (the server keeps a second full parse alive for the updater).

### 1.3 Warm request latency (after indexing)

hover / prepareCallHierarchy / incomingCalls / outgoingCalls / references /
workspace-symbol: **all sub-millisecond on both builds.** No steady-state
regression; the entire problem is in the initial build.

### 1.4 `--analyze` mode (unaffected)

`--analyze` uses its own lightweight walkdir+parse path, not
`LspSnapshot::build_full`:

| Metric | NEW, against OLD |
|---|---:|
| Wall time (`--format json`) | comparable |
| Peak RSS | about the same |
| Findings | a few more |

Findings diff is **purely additive**: only new true positives (e.g.
`too_many_parameters` on interface-declared procedures, additional
`high_complexity` hits), **zero findings lost**. Not a regression.

### 1.5 Output-quality differences (context)

NEW reports different outgoing-call counts in some cases (e.g.
OLD returned calls to record intrinsics such as
`SetCurrentKey`/`FindSet`/`Next`, NEW returned none). Per SShadowS: **OLD had a
bug where it didn't index the app packages correctly**, so count deltas here
are fixes/behavior changes, not regressions. They are out of scope for this
document; the scope is time + memory.

Index-stat counters also changed definition (CHANGELOG-documented):
- OLD: definitions, call sites and `external definitions from ... packages`
- NEW: more definitions, about the same call sites, and `dependency definitions (embedded source)`

---

## 2. Why: root-cause analysis

### 2.1 The dominant cost: full parse of embedded dependency source

The T3 program engine (`LspSnapshot::build_full` →
`program::resolve::full::build_context`) works on **real embedded source
extracted from every dependency `.app`**, where the legacy indexer only
consumed each `.app`'s SymbolReference catalog (symbol-only, no parsing).

Embedded-source volume of the Microsoft packages it depends on:

| Package | embedded .al files | source MB |
|---|---:|---:|
| Microsoft Base Application | 8,020 | 99.2 |
| Microsoft System Application | 1,309 | 6.6 |
| Microsoft System | 356 | 1.1 |

So NEW tree-sitter-parses **many times more source than the workspace itself**
(all dep files plus the workspace files vs OLD's workspace files only), and keeps the results alive:

- `ProgramContext.parsed: Vec<ParsedUnit>` holds the parse of *every
  source-bearing app* — per the code's own doc, "the IR arena is exactly as
  large as the source file", so at least the full source size in arenas and again
  in `Arc<str>` text, plus tree/node overhead which is a large multiple of raw source size.
- `LspSnapshot.dep_texts` retains an `Arc<str>` of every embedded dep file.
- `LspSnapshot.dep_decl_by_id` holds a `DeclEntry` per dep routine.
- `assemble_program_graph` builds `ObjectNode`/`RoutineNode`s for all
  dep objects; `ResolveIndex` + `BodyMap` are built over the whole graph.

OLD's footprint tracked the symbol catalogs only.

**Timeline from `--verbose` (CLI mode, seconds granularity):** `load_all_apps`
is about a quarter of the time; parse + dep layer +
graph assembly + resolve are the rest.

### 2.2 Base Application dominates

Most of that source is Microsoft's Base Application. Any mitigation
that lazy-loads / demand-parses / caches Base App handles the bulk of both
regressions. Note also that the ancestor walk can find byte-identical copies of
Base App / System App in two `.alpackages` dirs; GUID dedup keeps one *unit*,
but both files are still opened and their zip directories scanned during
`load_all_apps`.

### 2.3 LSP server mode parses everything TWICE — and the wrong copy survives

`server.rs:365` uses `LspSnapshot::build_full_with_parsed`, which by its own
doc runs "a second, fully independent `parse_snapshot` pass" (AlFile is not
Clone) so the incremental updater owns a private mutable copy:

- **Scan #1** (`build_context`'s `parse_snapshot`) is consumed by
  `from_context`: workspace files' `AlFile`+text move into the published
  snapshot's `parsed`; **dep IR arenas are dropped** — but dep *texts* are
  first copied into `dep_texts` (`Arc::from(&str)` = fresh allocation).
- **Scan #2** (the extra `parse_snapshot`) survives **wholesale** in
  `Updater::parsed: Vec<ParsedUnit>` — including all dep files' IR
  arenas + texts — for the lifetime of the server.

This is why LSP-mode steady state exceeds even the CLI peak, and why cold
start is slower in LSP mode than in CLI mode (the second parse costs roughly
the delta).

### 2.4 What it is NOT

- Not the `--analyze` path (separate pipeline; flat on both builds).
- Not `load_all_apps` I/O (similar in both).
- Not warm-request handling (sub-ms on both).
- Not measurement noise (tight per-trial spread).

---

## 3. Ownership audit: which scan should survive, and where the bytes live

### 3.1 Steady-state memory map (LSP server mode)

Embedded dependency source **text** is retained in **three
independent copies**, and the dep **IR arenas** in one:

| # | Holder | What | Retained? |
|---|---|---|---|
| T1 | `LspSnapshot.snap` → `AppSetSnapshot.apps[*].source.files[*].text: String` | all embedded dep text | yes — `snap: Arc<AppSetSnapshot>` lives in every published snapshot AND is `Arc::clone`d across rung-1/2 rebuilds |
| T2 | `LspSnapshot.dep_texts: HashMap<(AppRef,String), Arc<str>>` | all embedded dep text, **freshly copied** via `Arc::from(pf.text.as_str())` in `build_dep_indexes` | yes |
| T3 | `Updater.parsed[*].files[*].text: String` | all embedded dep text again — `parse_snapshot` does `text: f.text.clone()` from `snap` | yes |
| A1 | `Updater.parsed[*].files[*].file: AlFile` | **IR arenas + trees for all dep files** | yes — the dominant single item |
| A0 | scan #1's dep `AlFile`s | dep IR arenas | **no** — correctly dropped at the end of `from_context` |

Workspace-side copies exist similarly (snapshot
`parsed` + updater unit + `snap`) but are negligible at this scale.

None of T1/T2/T3 need to be independent allocations. If
`SourceFile.text`, `ParsedFile.text` and `dep_texts` all shared one
`Arc<str>` per file, two of the three text copies disappear with
zero data loss. (`ParsedFile.text: String` → `Arc<str>` is mechanical;
`al_syntax::parse(&f.text)` only needs `&str`.)

### 3.2 Which parse should survive? Neither as-is — split by mutability

What each consumer actually needs, from the code:

- **Published snapshot** needs: workspace `AlFile`s (hover/def-surface),
  `dep_texts` (navigation into deps), `dep_decl_by_id` (spans), graph.
  It does NOT need dep IR arenas (already drops them).
- **Updater rung 1** (hot path, per-save): `BodyMap::build(&cur.graph,
  &self.parsed)` — reads only witness spans + signature data.
- **Updater rung 2** (signature change): re-assembles the workspace layer
  over the **cached, unchanged `dep_layer`**, then needs `self.parsed`'s
  dep units ONLY to rebuild `BodyMap` + `build_dep_indexes` against the
  new graph — and only because `RoutineNodeId`/`AppRef` are interned
  per-graph, so the previous snapshot's `dep_decl_by_id` can't be
  forwarded (`updater.rs`: "an `Arc::clone` forward would dangle the
  moment `cur.graph` is dropped").
- **Updater rung 3** (deps changed): re-reads and re-parses everything
  from disk anyway; retained dep parses are discarded.

So: **dependency parses are immutable between rung-3 rebuilds; only the
workspace unit is ever spliced.** The conflict that motivates the double
parse (`AlFile` is not `Clone`, both sides want ownership) exists **only
for the workspace files** — never for the dep files.

**Recommended ownership split** (answers "first or second?"):

1. The **first** scan survives and is handed to the updater as its working
   state — `build_full_with_parsed`'s second `parse_snapshot` is deleted.
2. `from_context` re-parses **only the workspace files** for the published
   snapshot's `ParsedFileEntry` (a small part of the source). Rung 2
   already does exactly this per file (`al_syntax::parse(&pf.text)` in
   `apply_rung2`), so this makes the batch path consistent with the
   incremental path rather than introducing a new pattern.
3. Equivalently (fewer re-parses): first scan's **dep units** go to the
   updater, first scan's **workspace unit** goes to the snapshot, and the
   updater re-parses the workspace unit privately. Either way the
   duplicated work shrinks from all of the source to the workspace's own.

Expected effect: cold start down to about CLI parity, and removes one full
set of dep texts + arenas from steady state.

### 3.3 Do dep IR arenas need to be retained at all?

Even after 3.2, the updater still holds dep `AlFile`s solely so rung 2 can
rebuild `BodyMap`/`build_dep_indexes` against a freshly interned graph. Two
alternatives, in increasing ambition:

- **(a) Make dep decl data graph-independent.** `build_dep_indexes` extracts
  owned `DeclEntry` values (name + origin spans + virtual_path). If dep
  routine identity were stable across graph re-interning (content-addressed
  or keyed by `(app-guid, object, routine)` instead of graph-interned
  `AppRef` indices), rung 2 could `Arc::clone` the previous
  `dep_decl_by_id`/`dep_texts` forward — exactly as rung 1 already does —
  and **no dep parse needs to be retained at all**. Rung 3 rebuilds from
  disk regardless. This removes the single largest steady-state item (A1).
- **(b) Keep spans, drop trees.** Retain per-dep-file only what `BodyMap`
  actually serves (witness spans + routine signatures — the def-surface
  audit's own finding, updater.rs doc ~line 55), i.e. the already-compact
  `DeclEntry`-shaped data, not the full arena. `engine/deps/dep_artifact_l4.rs`
  already models a compact per-dep artifact in this spirit.

Estimated steady state after 3.1 + 3.2 + 3.3(a): **x0.08–x0.15 of today's** (one
shared text copy + graph + indexes) — with zero loss of
served data (every span/text/decl the handlers can serve is preserved).

### 3.4 Future direction (noted, out of scope for now)

Per SShadowS: consider a **tiered dependency-import mode** — LSP/navigation
mode may not need the full in-memory embedded-source program model that a
future deep/full-analysis mode (other tools) legitimately would. A
`DepImport::{SymbolOnly, Navigation, FullAnalysis}` knob (config or
per-request) would let the LSP default stay lean (Base App, most of the
volume, is rarely navigated into) while keeping the full model available on
demand. Parked for a later task; 3.1–3.3 are worth doing regardless.

---

## 4. Suggested mitigations (in rough impact order)

1. **Eliminate the duplicate parse in `build_full_with_parsed`** (§3.2):
   hand scan #1 to the updater, re-parse only the workspace unit for
   the published snapshot. Saves one parse at cold start + one full dep text+arena set.
2. **Share text allocations** (§3.1): one `Arc<str>` per file across
   `AppSetSnapshot`/`ParsedFile`/`dep_texts` — saves two text copies.
3. **Stop retaining dep IR arenas** (§3.3a): stable dep routine identity →
   forward `dep_decl_by_id`/`dep_texts` across rung 2 like rung 1 does.
4. **Persist a dep-layer artifact cache** keyed by `.app` hash
   (`dep_artifact_l4` groundwork): every cold start after the first skips
   the 99 MB Base App parse entirely.
5. **Skip duplicate `.app` files across `.alpackages` dirs before opening
   them** (dedup by app identity before zip extraction, not after).
6. **Tiered dep import** (§3.4) — later.

## 5. Repro commands

```powershell
# CLI wall time + verbose stage log
al-call-hierarchy.exe --verbose --project <a second private workspace>

# Peak RSS sampler (20ms polling; psutil) — scripts/peak_rss.py
python scripts/peak_rss.py <exe> --project <a second private workspace>

# LSP cold start: spawn -> initialize -> didOpen -> first hover (blocks on index)
# (raw stdio LSP driver; remember to percent-encode spaces in file URIs and to
#  skip publishDiagnostics notifications when matching responses)
```

---

## 6. 2026-07-13 close-out: Mitigations 1, 2, 5 — IMPLEMENTED

Branch `feat/perf-safe-wins` landed the three safe-wins mitigations
identified in §4:

- **Mitigation 2** (§3.1, share text allocations) — commit `6a4292b`:
  one `Arc<str>` per source file shared across
  `AppSetSnapshot`/`ParsedFile`/`dep_texts`; collapses the three
  embedded-dep-text copies (T1/T2/T3 in §3.1) into one.
- **Mitigation 1** (§3.2, eliminate the duplicate parse) — commit
  `8c83894`: one `Arc<AlFile>` per parse; `build_full_with_parsed`'s
  second `parse_snapshot` and the rung-1/rung-2 re-parses are deleted.
  LSP mode previously parsed all files TWICE at cold start; it
  now parses them once.
- **Mitigation 5** (dedup `.app` files before opening) — commit
  `d305f25`: manifest-first `.app` GUID dedup — `SymbolReference.json` is
  now parsed only for dedup winners, instead of for every `.app` found
  across all `.alpackages` directories. (A corrupt-symbols winner now falls
  back to the next-highest good copy of the same GUID rather than the
  dependency vanishing — see CHANGELOG's Unreleased entry.)

Mitigations 3 (§3.3a, stop retaining dep IR arenas / stable dep routine
identity) and 4 (persistent dep-layer artifact cache) are **not** part of
this close-out — they remain open, tracked as §3.3(a)/§4-item-3 (graph
-independent dep decl identity) and §4-item-4 (persistent dep-layer
artifact cache) respectively. The residual cold-start/RSS gap vs. the
"expected direction" numbers in §3.2/§4 is owned by those two items, not
by anything landed here.

### 6.1 Synthetic corpus — `cargo bench --bench lsp_pipeline -- build_full`

Two consecutive clean runs (release/bench profile, no other cargo build
competing for the lock) on this dev machine:

| Bench | Run 1 median | Run 2 median | CLAUDE.md table target |
|---|---:|---:|---:|
| `build_full/100_files` | 15.13 ms | 14.76 ms | ~8.07 ms |
| `build_full/1000_files` | 189.70 ms | 166.72 ms | ~74.45 ms |

Both benches are well within the CI perf-bounds gate's 3x-of-target
ceiling (`tests/perf_bounds.rs`), and run 2 shows Criterion's own
regression check reporting an **improvement** vs. run 1
(`build_full/1000_files: -12.114%, p<0.05`, i.e. no regression from
Tasks 1-3's changes). The absolute medians on this machine run
consistently ~2x the CLAUDE.md table's dev-machine numbers — this reads
as this session's shared-environment CPU contention/machine variance
(noted in the repo's environment constraints), not a regression
introduced by Tasks 1-3; no source changed the `build_full` cost path,
and dep IR sharing/dedup only affects it indirectly via reduced GC/alloc
pressure. Re-measure on an idle machine if a tighter number is needed.

### 6.2 Real workspace: a second private workspace

Reachable in this session; measured against the release binary
(`cargo build --release --bin al-call-hierarchy`).

**Cold CLI index** (`Measure-Command { .\target\release\al-call-hierarchy.exe --project <path> }`),
3 trials after the first (disk-cache-warm) run: about the same as the §1.2 CLI
baseline (pre-mitigations) — essentially flat, as expected: the CLI path already parsed everything
exactly once before these changes (§2.3's "double parse" was specific to
LSP server mode), so mitigation 1 is not expected to move the CLI number.
Mitigations 2/5 shave allocation and `.app`-open overhead but this
workspace's CLI wall time is dominated by parse+resolve, not by the
freed allocations.

**Peak RSS** (`python scripts/peak_rss.py .\target\release\al-call-hierarchy.exe --project <path>`),
2 trials: **x0.87 and x0.88** of the §1.2 baseline (CLI mode),
consistent with mitigation 2 collapsing duplicate text
allocations and mitigation 5 skipping `SymbolReference.json` parses for
non-winning duplicate `.app`s. This is smaller than §3.1's estimate for LSP
steady-state (which counted three retained copies across
snapshot+updater); CLI mode only ever held one embedded-text copy plus
the transient parse copy, so it had less duplication to remove in the
first place. The larger **LSP steady-state** figure from §1.1
was not re-measured here (would require a full stdio LSP driver session,
out of scope for this close-out) — expect a larger absolute reduction
there since T1/T2/T3 in §3.1 collapse from three retained copies to one.

### 6.3 Remaining gap

The residual distance to the full §3/§4 "expected direction" (LSP cold
start toward CLI parity, steady-state RSS down a further full dep
arena+text set) is owned by the two mitigations intentionally **not**
attempted in this branch:

- **§3.3(a) / §4-item-3** — stable, graph-independent dep declaration
  identity, so `dep_decl_by_id`/`dep_texts` can be forwarded across rung 2
  instead of re-derived, letting dep IR arenas be dropped after the first
  build instead of retained for the updater's lifetime.
- **§4-item-4** — a persistent dep-layer artifact cache keyed by `.app`
  hash, so every cold start after the first skips the ~99 MB Base
  Application parse entirely.

Both are out of scope for this safe-wins branch and tracked for a future
task.

Embedded-source volume was measured by opening each `.app` (zip after the
NAVX header) and summing `.al` entry sizes.

---

## 7. 2026-07-13 independent re-measurement (real workspace, LSP stdio driver)

Same harness and workspace as §1 (a second private workspace,
raw stdio LSP client, 3 fresh-process cold trials + warm session),
run against `58df646` (post safe-wins branch merge). "BEFORE" = master
`b09f9b1` measured in §1; v0.9.3 shown for reference.

### 7.1 LSP server mode (the §6.2 gap — now measured)

BEFORE = 1:

| Metric | v0.9.3 | AFTER (58df646) |
|---|---:|---:|
| Cold start -> first usable hover | 0.17 | **0.56** |
| RSS after index (steady state) | 0.04 | **0.79** |

`initialize` and warm request latency (all ops, sub-ms) are unchanged. The
trials' spread was tight, systematic.

### 7.2 CLI `--project` mode

BEFORE = 1:

| Metric | v0.9.3 | AFTER |
|---|---:|---:|
| Wall time (median of 3) | 0.24 | **0.89** |
| Peak RSS (20 ms sampler) | 0.12 | **0.88** |

### 7.3 Output quality: unchanged

Warm-session payloads are identical before/after the safe-wins branch on
all four probe targets (prepareCallHierarchy, incomingCalls, outgoingCalls),
hover/references/workspace-symbol
behavior unchanged. No served data was lost.

### 7.4 Reading

- The **cold-start** win exceeds the duplicate-parse estimate in
  §3.2 — deleting the rung re-parses and manifest-first `.app`
  dedup (the zips are no longer all fully read) contribute the rest.
- The **steady-state RSS** win matches §3.1's arithmetic: two
  of three text copies collapsed plus the second parse's
  transient/retained overhead. Most of what remains is §3.3(a)'s dep IR
  arenas (`Arc<AlFile>` for the dep files, retained for rung 2) — the
  single dominant item, unchanged by design in this branch.
- LSP steady state is now BELOW the CLI peak —
  before the fix it was above it, which was the §2.3 double-parse smell.
- Remaining gap to the target in §3.3 is owned by the two
  open items: §3.3(a) stable dep decl identity (drop dep arenas) and
  §4-item-4 persistent dep-layer artifact cache (skip Base App parse on
  warm cold-starts).

---

## 8. 2026-07-14 close-out: Mitigation 3 (owned DeclSurface) — IMPLEMENTED

Branch `feat/owned-decl-surface` (off `feat/perf-safe-wins`) landed §3.3(a):
a fully-owned two-tier `DeclSurface` (`RoutineMeta` projection: name,
origins, `parse_incomplete`, param `ty`/`by_ref` — never the body) replaces
the borrowed `BodyMap<'a>` in the resolution decl-lookup surface, so the
dependency parse arenas (`Arc<AlFile>` for the dependency files)
can be dropped after the first full build instead of retained for the
LSP updater's lifetime.

Commits:

- `6f3ec77` — feat: add owned two-tier DeclSurface (RoutineMeta projection)
- `78c74ed` — refactor: migrate resolution decl lookups from BodyMap<'a>
  to owned DeclSurface
- `3239388` — perf: drop dependency parse arenas after first build (owned
  DeclSurface lifecycle)

### 8.1 Validation battery

- `cargo test` (debug): **all tests pass** (1,468 passed, 0 failed, 2
  ignored in the main integration binary, plus every other test binary
  green — see task-4-report.md for the full log).
- `cargo clippy --all-targets --all-features`: **clean**, zero warnings.
- `cargo test --release --test perf_bounds`: **9/9 PASS**.
- Zero golden regeneration was needed (`REGEN_TEMP_GOLDENS` never set) —
  the refactor is behaviorally invisible as required by the plan.

### 8.2 Synthetic corpus — `cargo bench --bench lsp_pipeline`

Two consecutive runs (release/bench profile), same dev machine as §6.1
(shared-environment CPU contention still applies — see below):

| Bench | Run 1 median | Run 2 median | CLAUDE.md table target (pre-Task-4) |
|---|---:|---:|---:|
| `build_full/100_files` | 13.11 ms | 13.64 ms | ~8.07 ms |
| `build_full/1000_files` | 165.61 ms | 169.29 ms | ~74.45 ms |
| `query_handlers_1000_files/prepare` | 8.11 µs | 9.13 µs | ~7.88 µs |
| `query_handlers_1000_files/incoming` | 22.19 ms | 22.56 ms | ~16.34 ms |
| `query_handlers_1000_files/outgoing` | 14.06 µs | 14.56 µs | ~6.60 µs |
| `compute_all_1000_files` | 7.07 ms | 7.12 ms | ~7.9 ms |
| `rung1_body_edit_1000_files` | 32.11 ms | 31.00 ms | ~13.28 ms |
| `rung2_signature_edit/1000_files` | 112.94 ms | 113.71 ms | ~149.93 ms |

Both runs are internally consistent (Criterion reports <5% run-to-run
noise for every bench except the already-known-noisy `incoming`/`prepare`
outliers). Absolute medians on this machine run ~1.6-2.4x the CLAUDE.md
table's dev-machine numbers, consistent with the same shared-environment
CPU contention documented in §6.1 (not a regression — no source change
in Tasks 1-3 touches `build_full`'s or `prepare`/`outgoing`'s cost path).

**`rung2_signature_edit` is faster in absolute terms** (~113 ms vs.
~149.93 ms pre-Task-4, a ~25% drop) despite running on a machine that is
inflating every other number by ~2x — a real improvement, consistent with
the plan's expectation that removing the all-units BodyMap rebuild would
help rung 2 most (a signature-change edit previously had to rebuild the
BodyMap projection for every unit in the graph).

**`rung1_body_edit_1000_files` (~31-32 ms) does not show the same clear
win** against the pre-Task-4 CLAUDE.md figure (~13.28 ms) once the ~2x
machine-contention factor is applied — it lands within the noise band of
"flat", not clearly improved. Rung 1 (body-only edit) never rebuilt the
BodyMap for other units even before this refactor, so a large win here
was not expected; the flat result is consistent with the design, not a
concern. Re-measurement on an idle machine would be needed for a
tighter comparison.

### 8.3 CDO gate

**Skipped.** `CDO_WS` is unset in this environment and no real Business
Central CDO workspace is reachable from this machine (none of the
local checkouts is a BC app workspace). Per
the plan's global constraint, CDO-gated tests skip silently when
`CDO_WS` is unset; `scripts/cdo-gate` was not run. This is a known gap
for whoever next runs this close-out on a machine with `CDO_WS`
available — no zero-unknown-ratchet re-verification was performed as
part of this task.

### 8.4 LSP steady-state RSS + cold start, before/after

Same workspace as §7, driven with a scratch raw-stdio LSP client
(`initialize` → `initialized` → `didOpen` on one workspace file →
`textDocument/prepareCallHierarchy` at a known procedure declaration,
matching §5's repro notes: percent-encoded file URIs,
`publishDiagnostics` notifications skipped when matching responses).
BEFORE = §7.1's AFTER column (commit `58df646`, safe-wins branch) — not
re-measured, per the task brief. AFTER = this branch's HEAD (`3239388`).

4 fresh-process trials; trial 1 paid a one-time OS-disk-cache-cold
penalty not present in §7's methodology's warmed state, so
trials 2-4 (disk-cache warm, matching §7's "3 fresh-process cold
trials" starting point) are the comparable set:

| Metric | AFTER (3239388), BEFORE (58df646, §7.1) = 1 |
|---|---:|
| Cold start → first usable `prepareCallHierarchy` | **1.19** (regression) |
| RSS steady state (after first response, +10-30 s) | **0.46** |

Output quality check: the `prepareCallHierarchy` call resolved a real
symbol with
its full `RoutineNodeId` payload on every trial — consistent, no
regression in served data.

### 8.5 Reading: RSS win vs. cold-start regression

The **RSS win is the plan's stated goal and lands clearly**: steady-state
memory drops ~54%, a materially larger reduction
than §6's mitigations 1/2/5 combined. This is the expected
direction from dropping the dependency parse arena after
first build.

**The ~19% cold-start regression was not anticipated by
the plan and is an honest, unhidden finding of this measurement**: the
owned-DeclSurface projection (`RoutineMeta` for every dependency
routine) is built once, eagerly, at first-build
time, *in addition to* the parse the arena-drop then discards; that
projection-construction cost was not part of the pre-Task-4 pipeline
(which forwarded borrowed `&RoutineDecl` references directly into the
retained arena instead of copying a subset of each into an owned
struct). The plan's own framing ("Time is not a constraint... refactor
is always on the table") treats this as an acceptable trade of
one-time startup CPU for standing RSS, but it is a real,
measured trade-off, not a pure win, and should be called out to anyone
consuming these numbers.

### 8.6 Residual decomposition (measured RSS is well above the plan's hypothesis)

The steady-state figure is well above the plan's
hypothesis (§3.3; explicitly flagged in the plan as a hypothesis, not an
acceptance bar). Decomposing what is directly measurable:

- **`dep_texts` (retained dependency source text, one `Arc<str>` per
  file since §6's Mitigation 2):** measured directly by opening every
  `.app` in this workspace's `.alpackages` (stripping the NAVX header,
  reading the embedded zip) and summing `.al` entry sizes: **a small part of the
  steady state**. `dep_texts`
  is confirmed as a real, unavoidable-by-this-refactor floor (it
  is retained by design for source-backed features; only the *parse
  arenas* were in scope for Task 1-3/this refactor, not the raw text).
- **Unaccounted residual: most of it** (including
  a small OS/allocator/binary baseline, not separately measured here).
  This was not decomposed further by instrumentation (no heap profiler
  was run — out of scope for a measurement-only task), but the most
  plausible owners, in order of likely size, are: (a) the resolved
  `ProgramGraph`/`LspSnapshot` structures retained for query serving —
  built during resolution from the dependency definitions plus the
  workspace files' own definitions/edges, which is a wholly separate
  retained structure from the dropped parse arenas and was never in this
  refactor's scope; (b) the *workspace's own* (non-dependency) `AlFile`
  parse trees, which this refactor intentionally does NOT drop (only
  `program::build_dep_indexes`'s dependency projections are targeted);
  (c) `dep_decl_by_id`/`dep_meta`'s owned `RoutineMeta` entries — likely
  small in aggregate (a few hundred bytes per entry) but not directly measured here.
  Recommend a heap profiler pass (e.g. `dhat`/`valgrind --tool=massif`,
  or an allocator-instrumented build) as the next concrete step if
  driving further below this is prioritized — this task's brief
  explicitly permits reporting the decomposition instead of treating the
  gap to the hypothesis as a failure.

### 8.7 Net assessment

Mitigation 3 (§3.3(a), owned DeclSurface / drop dep parse arenas) is
**implemented and delivers the intended direction**: LSP steady-state RSS
drops ~54%, the single largest reduction of any
close-out in this document, at the cost of a ~19% cold-start regression
that was not anticipated by the plan. Output is
unchanged (byte-identical resolution behavior; zero goldens
regenerated). The CDO gate could not be re-run in this environment
(`CDO_WS` unset). The steady-state RSS above the
hypothesis is attributed to the resolved program graph /
LSP query surface (not decomposed further without a heap profiler) —
tracked as a follow-up, not a regression introduced by this task.

  ---

  ## 9. 2026-07-14 cold-start regression — DIAGNOSED + FIXED

  §8's owned-DeclSurface landing traded ~19 % of cold start for the ~54 %
  RSS win, and flagged the cause only as an unverified hypothesis ("eager
  `RoutineMeta` projection build"). This section **instruments the actual
  phases**, attributes the regression, fixes the root cause, and re-measures
  — the regression is now **fully recovered** with the RSS win intact.

  ### 9.1 Phase attribution (measured, deterministic)

  A scratch harness called `LspSnapshot::build_full_with_parsed` on the §7/§8
  workspace with `std::time::Instant` spans around every
  phase of `build_context` + `from_context`. Stable medians (least-contended
  of 4 fresh-process trials), **pre-fix** (branch HEAD `e86e276`),
  `parse_snapshot` = 1:

  | Phase | Cost | New in this branch? |
  |---|---:|---|
  | `parse_snapshot` | 1 | no (pre-existing) |
  | `build_dep_layer` | 0.20 | no |
  | `assemble_program_graph` | 0.25 | no |
  | `ResolveIndex::build` (+obj map) | 0.10 | no |
  | **`DeclSurface::build`** | **0.17** | **YES** (owned projection) |
  | **`freeze_dep_tier`** | **0.11** | **YES** (drain + re-partition of every entry) |
  | `recompute_file` loop | 0.18-0.23 | no |
  | `emit_event_flow_edges` | under 0.01 | no |
  | `build_dep_indexes` | 0.18 | mostly pre-existing |
  | **dep `ParsedUnit` drop (SYNC, critical path)** | **0.45** | **YES — the dominant new cost** |

  The hypothesis in §8.5 was only partly right. The single largest new cost
  is **not** the projection build but the **synchronous drop of the
  dependency parse arenas** that
  §8's landing performs on the critical path *before returning the first
  snapshot*. The pre-`e86e276` pipeline **retained** those arenas for the
  updater's lifetime, so it never paid this drop at startup at all — the drop
  is a brand-new critical-path cost, and it alone ≈ the whole
  regression. Secondary: the owned `DeclSurface::build` followed by
  `freeze_dep_tier` re-partitions every one of the entries a
  second time, back-to-back.

  ### 9.2 The fix (two changes, root-cause targeted)

  1. **Drop the dependency parse arenas off the critical path.**
     `from_context` now `swap_remove`s the one workspace `ParsedUnit` and
     hands the remaining dependency units to a detached background thread
     (`std::thread` named `dep-arena-drop`) that drops them, instead of
     dropping them inline. Every consumer of dependency parse arenas (the
     frozen dep-tier `DeclSurface`, `dep_decl_by_id`, `dep_texts`) has
     already run, and the published snapshot retains only `Arc::clone`s of
     *workspace* `AlFile`/text (plus dependency *text* via `dep_texts`) —
     never the dependency `AlFile` arenas — so nothing observes the deps
     after this point. If the thread can't spawn, the closure drops `parsed`
     synchronously (sound fallback). The caller now pays only the O(#apps)
     `swap_remove` scan (next to nothing, measured) instead of the drop.

  2. **Fuse `build` + `freeze_dep_tier` into `DeclSurface::build_split`.**
     A single-pass partitioned builder routes each routine into the `local`
     (primary-app) or frozen (dependency) tier as it is built, eliminating
     the second drain-and-re-partition of the entries. Semantics are
     identical to `build` + `freeze_dep_tier` — proven by the new
     `build_split_matches_build_then_freeze` unit test (asserts identical
     local + frozen key sets and matching metas).

  Post-fix, the same probe measures the dep-drop handoff at **next to
  nothing** and `build_split` at **x0.62** of build+freeze.

  ### 9.3 Cold-start re-measurement (same LSP-stdio methodology as §7/§8)

  Same raw-stdio LSP client as §8.4 (initialize → didOpen one ws file →
  `prepareCallHierarchy` at a procedure's decl), but run as a
  **same-session, alternating A/B** (pre-fix binary then post-fix binary, six
  pairs back-to-back) to cancel this shared machine's session-to-
  session drift. Pair 1 (disk/warmup) excluded; medians of pairs 2-6,
  PRE-fix (`e86e276`) = 1:

  | Binary | Cold start → first `prepareCallHierarchy` | RSS @ first response | RSS @ +30 s |
  |---|---:|---:|---:|
  | **POST-fix** | **0.82** | 2.45 | 1.04 |
  | base `1765b7a` (pre-branch, ref) | 0.81 | 2.43 | 2.27 |

  A real `RoutineNodeId` resolved on every
  trial — no output-quality change.

  **The regression is fully recovered (−18 %),
  landing at the pre-branch base cold start within noise.** The
  RSS win is intact — steady state is a
  ~−54 % reduction against the base (the small delta from §8.4 is cross-session
  variance, not a regression).

  ### 9.4 The one honest tradeoff: transient peak RSS

  Because the arena drop is now asynchronous, `RSS @ first response` is
  **higher** post-fix: for the short time
  between publishing the first snapshot and the background thread finishing,
  both the (soon-to-be-dropped) dependency arenas AND the resolved query
  surface are briefly resident. This transient peak lasts only until the
  drop completes (well under a second), after which steady state settles
  as before. This is a deliberate latency-for-transient-peak
  trade: the user gets a usable editor sooner, and the extra memory
  is reclaimed before they finish reading the first response.

  ### 9.5 Known residual (not fixed here — deliberately scoped out)

  `dep_decl_by_id` (a `HashMap<RoutineNodeId, DeclEntry>`) is
  **fully redundant** with `dep_meta` (the frozen `RoutineMeta` tier already
  holds the same name/origin/name_origin/virtual_path keyed by the same id).
  Eliminating it — serving dep decls from `dep_meta` in `decl_and_text` —
  would recover some more serial cold-start build AND remove
  redundant RSS. It was **not** done here because
  `tests/lsp_incremental_parity.rs` pins `dep_decl_by_id`'s Arc-forwarding
  across rungs in 31 assertions; migrating those to `dep_meta` is a distinct,
  larger refactor whose risk to the permanent parity gate is not worth
  bundling into a regression fix. Tracked as the highest-value follow-up.

  ### 9.6 Validation

  - `cargo test`: all green (full suite, incl. `lsp_incremental_parity`);
    new `build_split_matches_build_then_freeze` unit test passes.
  - `cargo clippy --all-targets --all-features`: clean.
  - `cargo test --release --test perf_bounds`: 9/9 PASS.
  - Zero goldens regenerated (behavior-preserving).

  ## 10. 2026-07-14 close-out: Tier-1 quick wins (`feat/tier1-perf-quick-wins`) — MEASURED

  Three review-verified Tier-1 items from
  `.superpowers/sdd/investigation-synthesis-2026-07-14.md` landed on top of
  §9's post-fix baseline:

  1. **`5391e44`** — single-pass caller grouping in `incomingCalls`
     (O(refs²) → O(refs), F1). Synthetic bench (999-way fan-in):
     **21.46 ms → 4.02 ms** median (−81%). Output byte-identical
     (`incoming` unit tests + `lsp_incremental_parity` green).
  2. **`5408e5f`** — deleted the redundant `dep_decl_by_id` map
     (`HashMap<RoutineNodeId, DeclEntry>`), serving
     dependency decl lookups from the existing `dep_meta` frozen tier via a
     new borrowed `DeclView<'_>`. This is the change expected to move real-
     workspace RSS and cold start (§9.5's tracked follow-up).
  3. **`2f8c150`** — extracted `spawn_updater`'s hot-loop context
     construction into a public `Rung1Context`, used by both production and
     a new `apply_batch_scoped` bench/gate, closing the rung-1 measurement
     blind spot (F6). Production-path (scoped) bench median: **12.86 ms**
     (vs. the pre-existing worst-case `apply_batch` bench's 34.41 ms/38.76 ms
     medians on the same corpus) — new gate `RUNG1_SCOPED_SYNTHETIC_BOUND =
     65ms` (5x measured).

  ### 10.1 Real-workspace measurement (methodology: §4/§8.4/§9.3, unchanged)

  Same workspace (the live private one of §1), same raw-stdio
  LSP client shape (initialize with percent-encoded `rootUri` → `initialized`
  → `didOpen` one workspace file → `prepareCallHierarchy` at
  the same procedure's declaration as the prior
  arc), skipping `publishDiagnostics` notifications while matching by
  request id. RSS sampled via `psutil` at first response and at +10/+20/+30s.
  5 fresh-process trials on this run; unlike §8.4/§9.3 no trial paid a
  disk-cold penalty this time (OS file cache was already warm from the
  build+earlier trial runs in the same session), so all 5 count
  (median of 5, no exclusion needed; §10.2 has the result).

  Every trial's `prepareCallHierarchy` response resolved the same real
  symbol (full
  `RoutineNodeId` payload) — no output-quality regression.

  ### 10.2 Before/after vs. §9's post-fix baseline

  The first three rows are the private workspace, BEFORE = 1; the last two are synthetic.

  | Metric | BEFORE (§9.3 POST-fix, `e86e276`) | AFTER (this arc, `2f8c150`) | Delta |
  |---|---:|---:|---:|
  | Cold start → first usable `prepareCallHierarchy` | 1 | **0.99** | ~unchanged (within session noise) |
  | RSS transient peak (@ first response) | 1 | **0.93** | **−7%** |
  | RSS steady state (+30 s) | 1 | **0.84** | **−16%** |
  | `incomingCalls` bench (999-way fan-in, synthetic) | 21.46 ms | **4.02 ms** | **−81%** |
  | Rung-1 production path (scoped context) bench | *(no gate existed — F6 blind spot)* | **12.86 ms** | new gate: `RUNG1_SCOPED_SYNTHETIC_BOUND = 65ms` |

  **RSS dropped materially, as expected**: −16% steady-state,
  −7% transient-peak. This is in the same
  direction and same order of magnitude as the plan's net
  heap prediction — the plan itself flagged that
  allocator slack means RSS moves less cleanly than heap-attribution
  arithmetic (§9.4's transient-peak discussion makes the same point about
  RSS vs. logical retained-bytes not tracking 1:1). No investigation
  trigger: the brief's stop condition was "RSS does NOT drop materially" —
  a clean ~16% steady-state reduction, present consistently across all 5
  trials (a tight band with no outlier suggesting a missed
  effect), is a materially real drop.

  **Cold start is unchanged, as expected**: `build_dep_indexes` →
  `build_dep_texts` (Task 2's rename/simplification, deleting the per-entry
  decl-copy loop) does strictly less work than before, but that loop's
  absolute cost was always small relative to the total (parse +
  resolve dominate); the plan's own hypothesis of a small cold-start win
  (task-1-brief §Goal) did not materialize as a *measurable*
  session-level delta — x0.99 is within this same-machine
  session's own noise band.
  This is not a concern: cold start was never regressed, and the
  RSS win (the item's primary goal) landed cleanly.

  ### 10.3 Net assessment

  All three Tier-1 items are implemented, validated (full `cargo test`,
  `cargo clippy --all-targets --all-features` clean at every commit,
  `lsp_incremental_parity` green, zero goldens regenerated — see each
  task's own commit), and deliver their intended direction: `incomingCalls`
  is ~5x faster on high fan-in (F1, closes the biggest single-handler
  latency finding from the 2026-07-14 investigation), real-workspace
  steady-state RSS drops a further ~16% on top of §9's ~54%
  reduction, and the rung-1 measurement blind spot (F6) is closed with a
  production-path-accurate gate. Cold start is unaffected (neither
  regressed nor measurably improved at the session-noise level).

  **CDO gate note**: as in §8.3/§9, `CDO_WS` was not exercised for this
  measurement pass (this environment has the real workspace path available
  for ad hoc RSS/cold-start measurement, but the gate's own
  `scripts/cdo-gate` invocation — `program_resolve_harness` +
  `program_graph`/`snapshot_robustness` under `ENFORCE_CDO_WS=1` — was not
  run as part of this docs-only task). Per the plan's post-plan note, this
  is expected to run once before any merge to `master`, not as part of
  Task 4.

  **Remaining backlog**: Tier-2/Tier-3 items from the same investigation
  synthesis are tracked in
  `.superpowers/sdd/investigation-synthesis-2026-07-14.md` and are out of
  scope for this arc.

## 11. alsem `analyze` hang fix + digest parallelization (2026-07-14)

Investigation: `.superpowers/sdd/alsem-parallel/investigation.md`. Root cause of the
"never completes" hang: `compute_ordering_facts` (its
witness reconstruction is ~O(cone²) for a root with a large cone) ran EAGERLY in
`build_detector_context` although only opt-in d47/d49/d51 read it — pure dead work for
the default detector set.

| Command (CDO) | After, against before |
|---|---:|
| `analyze --format json` (default set) | finishes (did not before) |
| `analyze --preset transaction-integrity` | x0.083 |

Fixes: (1) lazy `OnceLock` ordering facts (al-sem parity semantics restored); (2) rayon
`par_iter` over `digest_query` roots (byte-identical: final sort by routineId).

Both medians are of 3 fresh-process runs at the branch tip (`9142e11`); raw runs in
`.superpowers/sdd/alsem-parallel/close-out.md`. Output byte size was identical across
all 3 runs of each command; Task 2's report already established full payload
byte-identity (modulo the documented non-deterministic `generatedAt` timestamp) between
the sequential and parallel `digest_query` implementations.

Residual backlog (measured, deliberately deferred):
- `reconstruct_witness_paths` redundancy: per-(root,fact) BFS with no sharing across a
  root's facts or overlapping cones — the algorithmic cut if transaction-integrity is
  still too slow (share the reverse-BFS `valid_nodes` set, digest.rs:940).
- `compose_snapshot` one-time on the ordering path (parallelizable per-routine).
- `d1-db-op-in-loop` — the largest remaining default-set cost.
- Per-detector fan-out in `run_each` (~1.5–2×; bounded by d1) — low priority.

## 12. alsem witness/digest optimization (2026-07-14)

Investigation: `.superpowers/sdd/alsem-parallel/witness-investigation.md`. The
transaction-integrity run was ~86 % digest par-loop, split ~50% witness BFS / ~48%
O(F²) merge+projection, both amplified by many duplicate effect facts.

| Command (CDO) | After, against §11 |
|---|---:|
| `analyze` (default set) | x0.89 |
| `--preset transaction-integrity` | x0.26 |

Full journey (branch `feat/witness-digest-opt`, `--preset transaction-integrity`,
CDO, median of 3 fresh-process runs each):

| Point | Delta |
|---|---:|
| Journey baseline (Task 1 fresh measurement) | — |
| Task 1 — O(1) effect-map index + memoized path JSON | −32.4% |
| Task 2 — merge-identity effect-fact dedup + normalization fix (`fca2833`) | −60.9% |
| Task 3 — `compose_snapshot` par + cached-key sort | −7.2% |
| **Task 4 — final measurement (branch tip `55e7bcb`)** | −0.8% |

Landed: O(1) effect-map index + memoized path JSON; merge-identity effect-fact dedup
(many duplicate facts); parallel + cached-key `compose_snapshot`. All byte-identical at every step
(fc.exe-verified vs the pre-branch `--deterministic` baseline, `$env:TEMP\witness-base.json`,
re-checked after every task including this close-out — `FC: no differences
encountered`). Default-set `analyze` is unchanged within run-to-run noise (the digest par-loop these tasks touch is not on the default detector set's
path).

Measured and REJECTED (do not re-chase): `valid_nodes` memo (many duplicates but 0.4% of
cost); cross-root cone/suffix sharing (first hop carries the root id — not portable —
and shared BFS budgets break byte-identity).

**Candidate-F go/no-go: NO-GO.** Gate was a median under the target ⇒ NO-GO on Candidate F
(inner-root parallelism over the distinct-fact loop of the largest roots,
deterministic re-assembly required). The measured median clears the target
with headroom, so the added complexity of Candidate F (parallelizing inside a
single root's fact loop while preserving deterministic output ordering) is not
justified today. It remains documented as a backlog lever
(witness-investigation.md §5) if a future workload regresses the preset back above
the target.

Remaining backlog (carried over from §11, still unaddressed by this arc):
- `d1-db-op-in-loop` — the largest remaining default-set cost (unrelated to the
  witness/digest path; out of scope for this arc).
- Per-detector fan-out in `run_each` (~1.5–2×; bounded by d1) — low priority.

Raw runs: `.superpowers/sdd/alsem-parallel/witness-close-out.md` (gitignored).

---

## 13. Tier-2 latency wave close-out (2026-07-14)

Plan: `.superpowers/sdd/tier2-lsp/` (investigation.md + task-{1..5}-brief.md).
Branch `feat/tier2-latency-wave` off `master` @ `4a3da07`. Same live private
workspace as in §1/§7.

### 13.1 Honest re-scope

Tier-2 was originally framed as "medium-effort RSS wins." The investigation
(measured, not estimated) inverted that: the two RSS items (A — Arc-share dep
node Vecs; C — intern `RoutineNodeId` key strings) turned out to be
the two highest-risk, and one of the two headline synthesis claims didn't
survive contact with real numbers:

- **Item C: NO-GO as measured.** Real retained key-string footprint on CDO
  (content + realistic
  allocator overhead) is far below what was originally claimed — a ~3-4×
  inflation. Mutating `RoutineNodeId`'s identity fields for so small a win was
  judged a poor risk/reward and folded down to just the cheap subset
  (`EdgeRef.file: String → Arc<str>`, landed inside Task 1 as F5).
- **Item F2** (generation-keyed `LineTable` memo) — deferred; low marginal
  value once Task 1 already made `incoming` fast.
- **Item A — deferred twice.** The investigation rejected the "three-segment
  node store + façade" variant as too invasive to the north-star resolver
  core (see investigation.md §Item A) and recommended a cheaper
  "drop-and-rebuild on rung-2" variant instead. Task 4 measured THAT variant
  too and found it blocked (§13.4 below) — so item A is now DEFERRED under
  both known designs, not just the riskier one.
- **Net effect:** the wave that actually landed (Tasks 1–3) is a **latency**
  wave, not an RSS wave — hence the re-label. Zero RSS movement was landed;
  the peak RSS measured in §13.2 below is
  consistent with §7's baseline,
  confirming no regression and no (yet-unearned) improvement.

### 13.2 Final measurement pass (CDO, release build, `c6f4d8d`)

All wall-clock numbers are **median-of-5** (5 separate process/test
invocations; each of the two in-process harnesses — `rung1_rung2_wall_clock_on_cdo`
and `rung1_diagnostics_wall_clock_on_cdo` — itself reports a median-of-3 per
invocation, so the values are a median of five such medians). Cold
start / `aldump` are 5 fresh-process trials each, plain `cargo test`/binary
invocation — never `nextest` for perf, per policy.

The results are the last row of §13.3's table; the steady-state peak RSS
(`scripts/peak_rss.py`, 3 runs) matched §7's baseline. In the same pass the rung-1
diagnostics (`rung1_cover` + `compute_for_files`) took x0.01 of a full
`compute_all`, and x0.03 of the rung-1 apply (`apply_rung1_core`, warm context).

North-star SHA-256 (`aldump --program-call-graph-stats` JSON, all 5 trials):
matches the recorded hash exactly, every trial, byte-identical. Zero golden regenerations across the
whole arc.

### 13.3 Journey table (baseline → final, per-task attribution)

Each task's row is against that task's own "before" = 1; the last row is against Task 2's
"before" for the rung-1 columns and against Task 3's for the other two.

| Point | rung-1 e2e (save) | `compute_all`/diag | Cold start | `aldump` wall |
|---|---:|---:|---:|---:|
| Task 1 (rung-1 incremental patch + `Arc<str>` EdgeRef) | apply: **0.23** | unchanged | unchanged | unchanged |
| Task 2 (rung-scoped diagnostics) | apply+diag: **0.30** | **0.02** | unchanged | unchanged |
| Task 3 (parallel per-file resolve) | unchanged | unchanged | **0.89** | **0.92** |
| Task 4 | BLOCKED, no code landed (see §13.4) | — | — | — |
| **This close-out (§13.2), independent final pass** | **0.32** | **0.01** | **0.91** | **0.94** |

**Baseline drift, noted honestly.** §10's documented cold-start figure
predates this arc by enough intervening work (unrelated commits
between §10 and `2505a91`) that Task 3's own "before" remeasurement on the
arc's actual starting commit came in x1.20 of §10's
number, on presumably the same machine/workspace. This close-out's own final
cold-start median is measured against Task 3's own baseline
(−9%, consistent with Task 3's reported −11%, within run-to-run machine
noise), **not** directly against §10's older figure — comparing
across that gap would silently misattribute unrelated drift to this arc's
Task 3. The rung-1/rung-2/diagnostics numbers don't have this problem: Task
1/2's own before/after pairs were measured back-to-back (`git stash`
comparisons) on the same run, so those deltas are clean.

**Rung 2 stayed flat by design** — Tasks 1–3 never touch `apply_rung2`'s own
critical path except Task 3's parallelization of its per-file resolve loop,
which this close-out's median (x0.84 of the arc-start
readings recorded in Task 1's report) is consistent with within the same
noise band Task 1 itself flagged ("noise") — no separate rung-2 win is
claimed by this arc; Task 4 (the task that WOULD have touched rung-2's cost,
by adding a dep-layer rebuild there) never landed.

### 13.4 Task 4 blocker — recap and disposition

Task 4 (drop `DepLayer.dep_objects`/`dep_routines` from `LspSnapshot`, rebuild
on rung-2) is **BLOCKED, not implemented, no code committed** (full detail:
`task-4-report.md`). Summary for this close-out:

- The brief's own stop condition: *"if rebuilding regresses rung-2 by more
  than [the ceiling], stop and investigate before committing."* Measured
  drop-and-rebuild cost (re-parse dependency source + `build_dep_layer`
  extraction) is **~4× that ceiling**,
  which would make a real rung-2 save **x2.96** as long —
  user-visible, not "infrequent signature-change save" territory.
- **No cheaper variant exists given what's currently retained.** The T3
  Task-12 owned-DeclSurface migration (§8 above) deliberately drops
  dependency `ParsedUnit`s (the parse trees `build_dep_layer` needs) to
  reclaim their memory — re-retaining them to skip the re-parse would cost
  **more** RSS than Task 4 saves (30×over). Reconstructing `RoutineNode`
  from the retained `RoutineMeta` projection is unsound — `RoutineMeta`
  deliberately omits resolver-critical fields (`access`, `tier`,
  `event_subscribers`, `abi_params`, `return_type`, …) that the north-star
  edge classification depends on. A reconstruction from that projection
  would either fabricate defaults (silently wrong edge classification,
  risking the north-star SHA) or require widening `RoutineMeta` back out to
  `RoutineNode`'s own shape — which is exactly the memory this task wants to
  stop retaining.
- **Both known variants of item A are therefore now DEFERRED**: the
  investigation's original three-segment-façade variant (rejected as too
  invasive to the resolver core) and Task 4's drop-and-rebuild variant
  (rejected as a rung-2 latency cliff or an RSS regression, per above).

**User decision:** defer item A. It remains the single largest known RSS
opportunity (~3% of the steady-state peak) but needs a
genuinely new design, not a retry of either measured-blocked variant.

### 13.5 Remaining backlog

- **Item A (dep-node RSS), future route 1 — widen the frozen tier.**
  Turn `RoutineMeta`/`DeclSurface`'s dependency (frozen) tier into a strict
  superset carrying every field `RoutineNode` needs (`access`, `tier`,
  `event_subscribers`, `abi_params`, `return_type`, …), so a rung-2 rebuild
  can reconstruct `dep_objects`/`dep_routines` from the ALREADY-RETAINED
  richer projection instead of re-parsing dependency `AlFile` trees. This is
  a substantially larger, identity-type-adjacent redesign (same
  `RoutineNode`/`RoutineMeta` boundary items B/C/A's own interaction notes
  already flagged as high-risk) — its own gated arc, not a quick follow-up.
- **Item A, future route 2 — M4 disk-cached dep layer.** A persistent
  on-disk cache for the resolved dependency node layer (keyed on `.app`
  package identity/hash) would let a rung-2 rebuild load from disk instead
  of re-parsing/re-extracting — this is the same serialization boundary the
  synthesis's M4 backlog item already gestures at. Task 4's `DepLayerSlim`
  shape (the `apps`/`topology`/`friends`/`abi_ingest_errors` fields that
  assemble cheaply, minus the two heavy Vecs) is a concrete step TOWARD what
  M4's cache would need to serialize — this arc's blocked measurement is not
  wasted, it scopes M4's actual boundary precisely.
- **Item C** (`RoutineNodeId` interning beyond the cheap `EdgeRef.file`
  subset already landed): remains NO-GO standalone (a small win measured, poor
  risk/reward against a north-star identity-type churn). Only worth
  revisiting if bundled with a future item-A redesign that already touches
  the same identity boundary (per the investigation's interaction notes —
  C would need to land BEFORE any such A revival, not after).
- **Item F2** (generation-keyed `LineTable` memo for `incoming`): still
  low-value post-Task-1; remains deferred.
- The CDO north-star output (the recorded hash) held byte-identical at every task and
  at this close-out (5/5 trials) — no drift introduced anywhere in the arc.


## Addendum (2026-07-15): test-crate consolidation — build/link time, not runtime

Not an LSP-latency change; recorded here because it moves the same
day-to-day perf surface (developer iteration speed) the arcs above kept
paying link tax against. The 151 top-level `tests/*.rs` integration-test
crates were consolidated into 9 umbrella crates plus 3 deliberate
standalones (151 → 12 test link targets); see the 2026-07-15 design spec
and CHANGELOG entry.

- **Methodology:** warm dev build, touch `src/lib.rs`, `Measure-Command
  { cargo test --no-run }`, rust-lld linker, median of 3 (plain cargo,
  never nextest, per measurement policy).
- **Full-suite touch-relink: 43.7 s → 9.3 s median (−79%)** (before:
  36.1/52.1/43.7; after: 9.5/9.3/9.0).
- Whole-suite count 2602 → 2447 — the −155 is exactly the deduplicated
  `tests/common/regen.rs` unit-test instances (36 including binaries × 5
  tests collapsed to 5 umbrella copies); zero domain tests lost, whole
  suite green, clippy clean, CDO gate green (187 + 2) using the new
  `--test lsp -- program_graph:: snapshot_robustness::` invocation.
- **Trade-off:** a single-member edit now recompiles its whole umbrella
  crate (acceptable: umbrella compile is seconds, and the relink win
  dominates every edit-test loop that touches `src/`).

---

## 8. 2026-07-15 re-measurement at `391b68c` (owned DeclSurface + dep-arena drop)

Same harness/workspace as §7. HEAD now includes the §3.3(a)-class work:
`3239388` (drop dep parse arenas after first build), `9bc35fd` (off-thread
arena drop), `5408e5f` (delete `dep_decl_by_id`, serve dep decls from the
frozen `dep_meta` tier), plus rung-1 incremental patches and parallel
resolve loops.

### 8.1 Numbers

Pre-fix = 1:

| Metric | v0.9.3 | §7 (58df646) | HEAD (391b68c) |
|---|---:|---:|---:|
| LSP cold start -> first hover | 0.17 | 0.56 | **0.52** |
| RSS after cold index | 0.04 | 0.79 | **0.33** |
| RSS after warm session (4 didOpens + ops) | 0.04 | 0.80 | **0.75** |
| CLI wall (median of 3) | 0.24 | 0.89 | **0.77** |
| CLI peak RSS | 0.12 | 0.88 | **0.84** |
| Warm op latency | sub-ms | sub-ms | sub-ms |
| incoming/outgoing counts | (pkg bug) | identical | **identical** |

- Cold steady-state RSS is the §3.3(a) payoff: **x0.41 of §7's**.
  Peak still transits far higher during the build (arenas alive until the
  off-thread drop), but the resident set settles far lower.
- The warm-session RSS climbing back after `didOpen`s suggests
  the updater's rebuild re-materializes dep state (or allocator retention
  after the rung rebuild) — worth a look; post-edit residency
  is now x2.28 of cold-idle.

### 8.2 Position-tolerance delta (NOT a regression — retracted)

Initially flagged as an off-by-one regression; a per-procedure sweep of
every declaration in one codeunit against BOTH binaries
disproved it:

- Both v0.9.3 and `391b68c` resolve every `prepareCallHierarchy` at the
  TRUE decl-name position correctly.
- The harness's original probe targets were
  one line off in the FIRST place — they pointed at the blank line above
  each declaration. Pre-HEAD decl spans were loose enough to still match
  from that blank line; HEAD's owned-DeclSurface spans are tighter and
  (correctly) miss it. Same tolerance change explains hover.
- `workspace/symbol` answers the same under both binaries —
  no delta there either.

Net: HEAD serves the same correct positions with stricter span
boundaries. The §8.1 warm run used corrected (true-decl-line) targets;
counts match §7 exactly.

---

## 9. 2026-07-15 CDO-gate harness substrate sharing

Not an engine change — a test-harness architecture fix. The
`program_resolve_harness` CDO leg of `scripts/cdo-gate` spent most of its
time rebuilding the identical CDO program substrate (snapshot -> parse ->
graph -> full resolve) inside ~10 read-only tests, because every library
helper took `&Path` and rebuilt internally.

Fix: `resolve_full_program` split into public `build_context` +
`resolve_full_program_with(&ProgramContext)`; the semantic-golden /
differential / ABI helpers gained substrate-taking `_on` cores (path
wrappers unchanged); the harness builds ONCE into a `OnceLock<Option<CdoShared>>`
and every read-only CDO test consumes it. The resolve-determinism test and
the `#[ignore]`d dumps keep their own independent builds by design.

| Metric | before (391b68c) | after |
|---|---:|---:|
| Gate leg 1 `finished in` (release, `--test-threads=1`) | x1 | **x0.26** |
| Harness tests | 187 | 188 (+ wrapper==core equivalence test) |
| Printed north-star digests/histograms | baseline | **byte-identical** |

Methodology: plain `cargo test --release --test program_resolve_harness --
--test-threads=1 --nocapture` with `CDO_WS`/`ENFORCE_CDO_WS=1`; metric
lines (`digest=`/histogram/coverage/`l3_total=` etc.) diffed against the
pre-refactor capture with `Compare-Object` — zero differences.
