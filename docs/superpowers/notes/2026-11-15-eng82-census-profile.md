# ENG-82: where the bytes and the CPU of the CDO model build go

Measured 2026-11-15 on server1 (kraken tentacle), branch `alsem/eng-82-census-profile` from master
`f912aea8`, on the pinned baseline (`$CDO_WS`). Every run
went through `scripts/cdo-slot run engine …`. Sizes are given as shares of the live bytes after one
build and one ask of each kind; the full measurements are kept privately. The point is to rank the survey's tasks (ENG-83..87,
TLS-66/67, filed from a read-only survey whose gains were estimates) by measured numbers.

## Headline

1. **CPU: one function is 42% of `build_target`**, the first half of a resident first ask (session
   and target, about half of its wall; the fold and cone half was not profiled). `byte_to_pos`
   (`src/program/resolve/extract.rs:338`) turns a byte offset into a line and column by counting
   the newlines in the whole file prefix, and it is called twice per call expression
   (`extract.rs:800-801`, `840-841`; the same pattern in `extract_min.rs`). The cost grows with
   file size times call count. The survey did not list it. **New task, top of the list.**
2. **Bytes: dependency syntax trees (16 % of live) and the cones (13 %) lead.** Then the revision
   store (11 %), dependency routine rows (10 %), model routines (8 %) and dependency
   site facts (7 %, not in the survey). The retained edges are 5 %. The model rows' anchors
   are about 2 %; the survey's larger estimate also covered the dependency rows, whose
   anchors were not counted.
3. **One survey item is too small to matter:** the dependency closure walk (ENG-84's B1, 0.2%).
   The recorder insert itself (B7) is 0.2% too, but the logs' later use may reach ~3%. The
   lowerer's lookups (ENG-83) are 1-5%: small, not nothing.

**Update (ENG-88, same day).** The `byte_to_pos` fix took the model build's CPU to
x0.66 (`cdo-speed`: x0.654). The probe, rerun with a CPU total on the fixed build, kept only
23.7% of the samples its CPU time should give, mostly the main thread's (57% of kept samples).
So the shares below over-weight serial work and under-weight the parallel phases (parsing,
lowering, resolution); read them as a ranking of hot spots, not as fractions of CPU. After the
fix the kept samples rank lowering (16%), parsing (14%), `named_children` (5%), folding (4.9%),
and SipHash about 7% self.

## How it was measured

The inclusive shares by exact frame name come from `tools/census-probe/runs-eng82/shares.sh`.

- **Bytes:** `tools/census-probe resident <ws>` (counting global allocator, `--features
  mimalloc`): one resident build, then one ask of each kind, then live bytes and allocation counts
  per bucket: the size each allocation REQUESTED (so capacity, not length), measured as the drop
  delta of each bucket; allocator overhead not counted. The count probe's shares below
  (edges, routes, anchors, expressions) are lengths × `size_of` instead. The probe had drifted from five API
  changes; this branch fixes it (the only code change, in `tools/`, not part of the shipped crate).
- **Counts and `size_of`:** a scratch probe (not committed) with path dependencies on this tree.
  It counts the parse trees, the retained dependency edges and the model's anchors.
- **CPU:** samply needs `perf_event_paranoid` ≤ 1 and the container has 2. So the profile is an
  in-process SIGPROF sampler (the `pprof` crate, 499 Hz, all threads) in a scratch crate around
  the engine child's own build path (`WorkspaceInputs::read` → `WorkspaceSession` →
  `build_target`), `release` with line tables. One build. Shares,
  not times; the sampler sees CPU across all threads. pprof is not added to the shipped
  `Cargo.toml`.

## Bytes

Live after one build and one ask of each kind = 1. The build alone leaves 0.59 of it. The shares
inside a bucket are of that bucket.

| Bucket | Share of live | What is inside |
|---|---:|---|
| `session.tier.bodies` | 0.16 | dependency syntax trees (IR), source text (0.12) included |
| `fold.cones` | 0.13 | capability cones |
| `revision.store` | 0.11 | the resident revision's artifacts |
| `session.rows.dependency.routines` | 0.10 | statement_tree 0.26, call_sites 0.22, record_variables 0.15 |
| `model.routines` | 0.08 | call_sites 0.32, record_variables 0.21, record_operations 0.08 |
| `session.dep_resolution.site_facts` | 0.07 | per-site facts (`SiteFacts`); composition not measured |
| `artifact.det` | 0.05 | detector context |
| `session.dep_resolution.edges` | 0.05 | retained dependency call edges |
| `fold.pd.states` | 0.05 | |
| `dependency_record` | 0.02 | |
| `artifact.l4`, `session.rows.workspace`, base (the rest), `base.dependency_calls`, `fold.pd.links`, `session.tier.dep_meta`, `fold.direct_full`, `base.direct_full` | 0.01 each | |

**Counts** (cross-app, the dependencies; the workspace is small beside them): expressions
are the most numerous, then identifier uses (one owned String each), statements and blocks.

- Retained dependency edges: most have exactly one route.
  Route conditions: **very few in the whole graph**. Inline size: edges 0.53 of the bucket,
  routes 0.26.
- Model rows (cross-app, what `explain` needs; the probe's own build, not the resident one):
  call and operation sites, control-flow nodes and their **anchors**: of the anchors' bytes, the
  file-id strings are 0.53, the syntax-kind strings 0.09 and the inline part 0.38. The retained
  dependency rows (most of the routines) hold a second set, not counted. The survey's estimate
  covered both; A4 can remove only the strings (about 1 % of live per copy).

**`size_of`** (bytes): Origin 48, Expr 128, ExprKind 80, Stmt 88, Block 72, PAnchor 64,
PCFNNode 424, PCallSite 432, POperationSite 184, ClassifiedEdge 368, Edge 224, Route 240,
Condition 1, RoutineNodeId 72, ModelRoutine 1,064.

Dependency expressions alone (128 B each, inline) are the largest counted part of the dependency
trees (36%). With identifier bytes, statements and blocks about 46% is
explained; about 41% of the bucket is not broken down yet.

## CPU

Shares of the kept samples in one `build_target` (inclusive = any frame on the stack with that
exact name):

| | Share | Kind |
|---|---:|---|
| `dep_record::resolve_recorded` (dependency body resolution) | 44.4% | inclusive |
| `byte_to_pos`'s newline count, under it | 42.2% | inclusive |
| allocator (mimalloc, memcpy) | 10.7-16.2% | self (strict leaf names to a looser name match) |
| `lower_file` (lowering, including its tree-sitter cursor walks) | 9.1% | inclusive |
| tree-sitter parsing (`ts_parser_parse`) | 8.4% | inclusive |
| SipHash | 7.1% (9.4% inclusive) | self |
| identifier folding (`fold_identifier`, `eq_fold_identifier`) | 2.5-3.6% | inclusive |
| lowerer lookups: kind and field (`from_raw`, `field`) / with `named_children` | 1.1% / 4.6% | inclusive |
| serde_json (package manifests and symbols) | 2.3% | self |
| recorder insert (`note`) | 0.24% | inclusive, a floor (key clones are inlined) |
| dependency closure walk (`closure`) | 0.18% | inclusive |

So almost all of dependency body resolution is `byte_to_pos`. With it fixed (for example from
the tree-sitter `Point` each `Origin` already carries, or a per-file line-start table with a
binary search), `build_target`'s CPU falls by up to about 40%. The wall gain is smaller: it runs
in the parallel dependency-resolution phase (under a fifth of the first ask's wall). Every other
share then grows by about 1.7×: SipHash would be about 12%.

**Limits of this profile.** One build, one corpus, one path: CLI `analyze` (no recorder), a
`--low-mem` S refresh (which parses again), the test universe and the fold and cone half of the
first ask were not profiled; a "drop" here holds for cold `build_target` on this workspace only. Shares under
1% rest on a few dozen samples (about ±20%). The kept samples stand for few CPU-seconds per
second of wall, which is low for a 22-thread pool: either the parallel work sits on a few big files, or the
process-wide `ITIMER_PROF` lost samples while many threads ran. No CPU total was recorded to
tell them apart. Lost samples can bias any share either way (parsing and lowering run in
parallel too), so the 42% is a share of the kept samples, and the "up to about 40%" saving and
the 1.7× growth of the other shares are conditional until a rerun records the CPU total
(`getrusage`) beside the sample count. The sampler's blocklist drops samples inside libc
(`memcpy`, system calls).

**Later (TLS-66, TLS-70).** TLS-66's rerun recorded the CPU total: 31% of the samples
expected at 499 Hz were kept. So the loss is real, and these
shares rank parallel work poorly. samply samples every thread through perf and is in the image
since TLS-70: `samply record --save-only -o prof.json.gz -- <cmd>`. Recording needs
`perf_event_open`, and two gates must allow it:
- the host's `kernel.perf_event_paranoid` at 1 or below. server1 was set to 1 host-side on
  2026-11-15; a reboot may revert it.
- the container letting the call through. On 2026-11-15 the call still failed with EPERM at
  paranoid 1, so samply cannot record here yet. The likely cause is the seccomp filter
  (`Seccomp: 2`; Docker's default filter allows the call only with CAP_PERFMON or
  CAP_SYS_ADMIN), though a security module refusing with EPERM would look the same from
  inside. The expected fix is PERFMON or a seccomp profile that allows `perf_event_open`
  (owner ask q-20261115T112118-0e8509a6).

`scripts/perf-probe` checks the call itself: a sampling event on itself, kernel included,
with its ring buffer mapped. It exits 0 when samply can record; otherwise it lists the likely
causes from the settings it reads. It also confirms whether the fix worked.

## The survey's tasks, re-ranked

| Rank | Task | Measured size | Verdict |
|---:|---|---|---|
| 1 | **new: `byte_to_pos`** | ~42% of build CPU | file it; byte-identical positions must be proven |
| 2 | ENG-86 slimmer IR nodes (A3) | dependency trees 16% of live, ~36% of them inline expressions, then the identifier strings | keep, the biggest memory item in reach |
| 3 | **dependency site facts** (not filed) | 7% of live, ~700 B per allocation; no per-field split | split it by field first, then decide |
| 4 | ENG-87 smaller retained edges (A2) | 5% of live; most edges have exactly one route, very few route conditions in the whole graph | keep; but a `Route` is 240 B, so storing one inline in every edge would add more than the route storage takes today (x1.22). Shrink `Route` first and compute the net size; empty condition vectors already cost no heap |
| 5 | TLS-66 fast hasher (A1) | SipHash 7-9% now, ~12% after rank 1 | keep, after rank 1 |
| 6 | ENG-85 strings in anchors and rows (A4, A5 step 1) | anchor strings about 1% of live per copy of the rows | shrink: keep the row-string half, the anchor half is small |
| 7 | ENG-84 cheap CPU batch (B1, B2, B7) | B2 folding 2.5-3.6%; B7 insert 0.24%, the logs' later use up to ~3%; B1 0.18% | **drop B1** (for a cold build; an S refresh asks every kept query again and was not profiled); keep B2; narrow B7 to what is done with the logs, measured first |
| 8 | ENG-83 lowerer lookup by id (A6) | 1.1% (kind and field) to 4.6% (with `named_children`), about half of lowering | keep, small; after rank 1 it is 2-8% |
| 9 | TLS-67 test selection, parser reuse (B3, B6) | not in the model build; parsing proper 8.4%, of which the parser setup per file is a small part | keep as tools work; measure on test selection, not here |

Not in the survey and large enough to look at later: the cones (13% of live), the revision store
(11%) and `PCFNNode` at 424 bytes (statement trees are 26% of the dependency rows; boxing its
rare fields, the survey's B5).

## Tooling notes

- **samply is not in the kraken image.** It was installed with `cargo install samply`
  (`~/.cache/cargo/bin/samply`, 0.13.1, not on `PATH`); an image rebuild loses it.
- **perf and samply need `perf_event_paranoid` ≤ 1**; the container has 2. If the owner wants
  system profilers in the kraken image, that setting must change on the host. Without it, an
  in-process sampler (pprof in a scratch crate) works unprivileged.
- `ALSEM_RETAINED_CENSUS` prints nothing on the resident path; use `census-probe resident`.
- `release-fast` strips symbols. A profiling build needs `CARGO_PROFILE_RELEASE_FAST_STRIP=false
  CARGO_PROFILE_RELEASE_FAST_DEBUG=line-tables-only`.
