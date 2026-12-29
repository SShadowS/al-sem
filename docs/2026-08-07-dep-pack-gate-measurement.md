# Dependency pack format — the measurement gate

The go/no-go for the dependency pack cache's artifact format
(`docs/superpowers/specs/2026-08-07-dependency-pack-cache-design.md` §13). Sizing for
this lever was done in `docs/2026-08-02-dep-parse-sizing.md`, which closed with "it is
not resolvable by reasoning; it needs a round-trip measurement." This is that
measurement.

Reproduce with:

```bash
PACK_BENCH_WS=<bc-workspace-root> \
  cargo bench --profile release-fast --bench dep_pack_roundtrip
```

The bench exits non-zero when `PACK_BENCH_WS` is unset rather than silently passing, so
a missing workspace cannot read as a green run.

**Every timing in this document is transcribed from one log**, the raw stdout of six
consecutive runs of the committed bench. The log is kept outside the repository. Nothing below is quoted from an unretained run.

## Verdict: **PROCEED with postcard**

Every round in the logged 36-round sample was well under the ~200 ms proceed line, and far
under the ~600 ms switch line. With the worst round as 1, the median was 0.77, the mean 0.76
and the best 0.60; the work a load saves on the same corpus was **measured at 10.9–12.1**.
Times are given as ratios in this document; the full measurements are kept privately. The
shared string-table format stays in reserve and is not needed.

**The worst round is a sample maximum on a contended machine, not a bound. Treat it as ±20 %,
and do not let step 5 inherit it as a ceiling.** An independent re-run of the previous
commit's binary, by a reviewer, on the same workspace, produced a worst round
**10 % above this sample's top**, along with a warm read and a
Base Application pack each above this sample's ranges. That reproduction is
recorded rather than discarded: it is an external observation that came in *worse* than
our own and still cleared the gate with room to spare, which is stronger evidence for
PROCEED than any number we generated ourselves.

Even the highest figure observed anywhere, the reviewer's, is well under both lines and
about a tenth of the time saved. The
margin does not depend on any of the residual imprecisions listed under *What this number
does not cover*, one of which (the `Arc<DepMetaMap>` rebuild, about two thirds of a load) is
nonetheless large enough to matter to the seam's own budget.

## Machine and build

| | |
|---|---|
| CPU | AMD Ryzen 9 9950X3D, 16 cores / 32 threads |
| RAM | 93.7 GB |
| OS | Windows 11 Enterprise 10.0.26200 |
| Artifact volume | `C:\Users\SShadowS\AppData\Local\Temp` |
| Profile | `release-fast` (thin LTO, `codegen-units = 4`) — never a debug build |
| Pool | `big_stack::big_stack_pool()`, the same constructor and sizing `snapshot::parse::parse_snapshot` uses (`src/snapshot/parse.rs:86`), not rayon's global pool |
| Date | 2026-08-07 |

**The machine was shared with concurrent agent processes throughout.** That is the most
likely source of the spread, and of the gap between this sample and the reviewer's higher
re-run, but no isolating probe was run and the attribution is not established — it is
offered as the likely cause, not a measured one. What follows from it regardless: no
figure here should be read as precise to better than about ±20 %, and a quiet machine
would sit at the bottom of each range rather than the top.

## Workspace and population

`PACK_BENCH_WS` named a second private workspace ("DO" below): the primary app
plus its dependencies.

The gate measures the dependency source files, the dependency objects
(`DepLayer::dep_objects`), the dependency routines (`DepLayer::dep_routines`) and the
`RoutineMeta` entries (`DeclSurface::build_split` dep tier, one per dependency routine).

Per app, as the gate prints it:

| app | version | files | objects | routines |
|---|---|---:|---:|---:|
| Continia Document Output *(the analyzed app — never packed)* | — | — | — | — |
| Base Application | 28.1.49838.50268 | 8,073 | 7,990 | 100,944 |
| System Application | 28.1.49838.50268 | 1,319 | 1,299 | 8,738 |
| System | 28.0.50197.0 | 361 | 332 | 290 |
| Business Foundation | 28.1.49838.50268 | 96 | 96 | 379 |
| Other apps of the publisher | — | — | — | — |
| Application *(symbol-only: ABI nodes, no `RoutineMeta`)* | 28.1.49838.50268 | 0 | 0 | 0 |

### The population is a little below the figures the plan quoted. What is established, and what is not.

`docs/2026-08-02-dep-parse-sizing.md` sized dependency files, `dep_objects` and
`dep_routines` on "DO" — the same three metrics, read from the same
`DepLayer` fields. This run measures a little less on all three.

**Established, and this is the part that matters for the gate:** the snapshot sees
everything the measured root contains. Unzipping every `.app` in its
`.alpackages` and counting `.al` entries gives **the same number exactly**, app for app,
matching the snapshot's dependency file count. Nothing is dropped.

**Not established: the cause.** An earlier revision of this ledger asserted that the
`.alpackages` contents had changed since August 2. That is contradicted by the
packages' own dates, and the assertion is withdrawn. What the record actually supports:

- `docs/2026-08-02-dep-parse-sizing.md` names no workspace path, only "DO".
- Another root of the checkout, measured with this same bench, gives more on all three
  metrics.
- **Neither root reproduces the sizing doc's triple.** The other root is a better fit on
  one metric and a worse fit on the other two, so "it was the other root" is not asserted
  here either.

The honest conclusion is that the sizing figures came from a workspace root, checkout, or
engine revision that the record does not pin down, and recovering it is not worth the
effort — because it cannot change this gate. So small a population difference cannot close
the margin: at the sizing doc's larger routine count the worst observed round
is still inside the proceed band. **That scaling remark is context for the
margin, not an adjustment — the verdict is taken from the measured rounds.**

## What the pack contains

Spec §6 lists what a pack must persist. Every item is in the measured payload except one:

| §6 item | in the measured pack |
|---|---|
| format version | yes — `PACK_SCHEMA`, in the header and again in the hashed body |
| self-hash | yes — blake3 over the body bytes, verified on every decode in the timed rounds |
| key echo | **no** — the pack key is spec §7/step 4, not yet designed. A short string; it cannot move the number |
| app identity, symbolically | yes — real guid / name / publisher / version per pack, re-interned in the timed rounds |
| per file: virtual path | yes |
| per file: `ParseStatus` | yes — as `PackedFile::parse_status_recovered`, on the wire and priced by every timed round; the bench hardcodes it `false` for every file in both shapes rather than reading a real per-file value, so the byte/time cost is exact but the value itself is synthetic |
| per file: `ObjectNode` / `RoutineNode` | yes — all of them |
| `DeclSurface` contribution, `RoutineMeta` per routine | yes — all of them |
| recovered-file paths | yes — derivable from the per-file bool above |

`RoutineMeta` is the point worth being explicit about: it is over half the payload, it is
not derivable on a hit (`RoutineMeta::from_decl` consumes a `RoutineDecl`, and the
`ParsedUnit`s those come from are exactly what a hit avoids building), and a run without
it measures roughly a third of the real bytes. It is in. The gate asserts the tier is
non-empty before it measures anything, and its presence was independently confirmed from
the artifact bytes in review (a `.al`-path census of the per-app packs, where the only
possible source of a real path is `RoutineMeta::virtual_path`, returned the per-app
routine counts exactly, 9 apps of 9).

All three `AppRef` sites per routine are re-interned inside the timed region —
`ObjectNode.id`, `RoutineNode.id`, and the `routine_meta` key, which embeds an
`ObjectNodeId` of its own. Missing any one of them would make this a floor rather than
the cost of a hit (spec §13).

## Artifact

| shape | size (A = 1) |
|---|---:|
| A — one `PackedFile` per source file (spec §6 shape) | **1** |
| B — one synthetic `PackedFile` per app (the brief's shape) | **0.99** |

Both shapes were built and timed. The brief specified shape B on the grounds that the
gate prices record cost rather than per-file framing, which makes it a floor: spec §6
stores contributions per source file. Since the omission can only add cost, measuring
both and taking the worse keeps the decision on measured ground rather than on an
estimate of what framing "would have" cost.

Measured, per-file framing costs about 59 bytes per extra file frame,
and it does not cost time: shape A decoded faster than shape B in all six logged
runs, because many moderate `Vec`s allocate better than three enormous ones. Shape B is
therefore the slower shape, and every worst round in the logged sample comes from it.

One residual: the per-file grouping is reconstructed from `RoutineMeta::virtual_path`, the
only path any packed record type carries, so the dependency files that declare no
routines never become buckets, and shape A has fewer frames than there are files. At the measured
59 bytes per frame that is under 1 % of unrepresented framing, and since framing
measured as a time *win*, it cannot push the number up.

## The measurement

Three rounds per shape per run, six runs. Each round is the hit-path shape end to end:
parallel read + `decode` (schema check, blake3 verify, postcard parse) + `AppRef`
re-intern, across per-app pack files, on `parse_snapshot`'s own pool.

**The table covers every round of every run in the log**; no run is omitted. The worst round
overall = 1.

| | shape A | shape B | overall |
|---|---:|---:|---:|
| best round | 0.60 | 0.72 | **0.60** |
| worst round | 0.82 | 1 | **1** |
| median of all 36 rounds | | | **0.77** |
| mean of all 36 rounds | | | **0.76** |

Round ordering within a shape carries no information: **round 0 is not a cold round.**
`encode` wrote every pack file moments before the rounds begin, so their pages are already
resident. (An earlier revision of the bench made this worse still by running its read
probe immediately before round 0; that probe now runs after the rounds.) A run whose
round 0 is the fastest, or the slowest, is showing noise.

### What a hit replaces, on this same corpus

Measured in every run rather than quoted from elsewhere: `parse_snapshot` +
`build_dep_layer` together take **10.9–12.1 times** the worst load on the measured root.

This matters because the saving in spec §13 comes from
`docs/2026-08-02-dep-parse-sizing.md`, i.e. from the *unidentified larger corpus* discussed
above, while the load cost here is this root's. A ratio across the two would cross
populations. The same-corpus figure removes that problem: **the mean saving is 11.5× the
worst load**, and 10.4× the reviewer's. Both are like-for-like.

### Where the time goes

Microsoft's packs on their own, decode + re-intern: Base Application's took about ten times as
long as System Application's, in the logged sample and in the reviewer's re-run. The warm parallel read of all the packs and blake3 over every pack are both small beside that.

**The wall time is one pack.** Packs are per-app files decoded concurrently, and Base
Application holds most of the routines, in a single
serial unit. It accounted for by far the largest part of the round's wall time in all twelve
shape-runs logged here, and for less in one shape of the reviewer's re-run, so treat the
share as high but variable rather than as a fixed ratio. Two consequences worth recording
before step 5 is built:

- More cores will not help. The parallelism the spec leaned on to carry postcard is real
  but nearly exhausted at a few packs of wildly unequal size; the critical path is
  effectively serial.
- The number scales with Base Application, roughly one-for-one, not with workspace size.
  A future BC release with a larger Base Application moves this figure directly. With the
  headroom left on the worst figure observed anywhere that is a comfortable position,
  not a fragile one, but it is the variable to watch — re-run the gate on a major BC
  version bump.

I/O and integrity are both small: verification is about 4 % of a round, which also
bounds what any format change could win. A shared string table would change the parse,
not the hash and not the read.

## Cold cache — spec §13's one unmet clause

**Spec §13 requires at least one round from a cold OS file cache. That was not done, and
no substitute is offered.** Every round above read from a warm page cache.

The reason is structural, not a Windows limitation: the bench `encode`s the packs and
writes them to disk moments before the rounds run, so their pages are resident before any
round begins. No ordering change inside the bench can make round 0 cold. (An earlier
revision compounded it by reading every pack file in a probe immediately before round 0;
that probe has been moved to after the rounds, which removes the bench's own contribution
but not the write's.)

An earlier revision of this ledger offered a derived penalty in place of the missing
measurement, from the read speeds of a first read and a second one. **That has been
withdrawn.** It had no retained artifact, and the inference does not hold: a 1.6× ratio
between a first read and an immediate re-read does not discriminate a cold device read
from a first-touch penalty, and the reviewer's *warm* read of the real artifact
was slower than the figure that had been offered as proof of
coldness. The warm reads vary so much that the difference can take either sign.

What can be said from measured data: the whole read is about a tenth of a
round. Even if a genuinely cold read were twice the slowest warm one, it would add far less
than the headroom to the proceed line. The gap is immaterial to the
verdict; it is simply not quantified, and the clause is not met.

Getting the real number needs a read that bypasses the cache manager — on Windows a
`FILE_FLAG_NO_BUFFERING` handle with sector-aligned buffers. That is the route if a future
revision judges a term this small worth unsafe FFI in a bench. It was not judged worth it
here.

## What this number does not cover

It is a **pack-load** number, not a full cache-hit cost. Named explicitly so no one reads
it as the latter:

1. **The engine-side `AppRef` re-intern does not exist yet** — that is the ingestion seam,
   spec step 5. The bench performs its own remap of all three id sites so the cost is
   inside the measurement, but what it times is the bench's loop, not a shipped loader.
2. **Rebuilding `Arc<DepMetaMap>` costs x0.62–0.67 of the worst load here (x0.71 in the
   reviewer's re-run) and is NOT in the gate number.** A pack stores the `RoutineMeta` tier as a
   `Vec`; `DeclSurface`/`LspSnapshot` need a `HashMap<RoutineNodeId, RoutineMeta>`, and
   hashing a `String`-bearing key once per routine is not free. Measured separately and
   excluded from the verdict because the format choice does not turn on it — a shared
   string table would not make a `HashMap` build any faster. It is real work step 5 must
   budget: in the worst **single run** observed anywhere, load and map build together
   cost **x0.16 of the mean saving** (the reviewer's run — a genuinely observed
   pairing, not a sum of maxima from different runs). Still
   decisive, but step 5 should check whether the seam can consume the `Vec` directly or
   build the map in parallel rather than inherit this serially.
3. **The pack key and its computation** (spec §7) and the `EXTRACTION_FINGERPRINT` canary
   (§8) are step 4 and contribute nothing here.
4. **`build_dep_layer`'s Step 4 sort and dedup still run on a hit** — spec §6 stores packs
   pre-dedup precisely so they do. Unchanged by packs, so not a new cost, but also not
   part of the saving.

## Decision

**PROCEED with postcard.** Spec steps 4, 5 and 6 are built against this format. The
shared string-table alternative in §13 is not needed and is left in reserve; re-open it
only if a re-run on a materially larger Base Application approaches the switch line.
