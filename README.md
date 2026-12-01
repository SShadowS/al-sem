# al-sem

Static analysis for Business Central AL that understands your whole solution — your
workspace *and* every extension in your `.alpackages` — as one program. It finds the
performance and transaction bugs your customers report, and it answers "who calls this?"
and "what breaks if I change this?" across app boundaries.

[![Rust](https://img.shields.io/badge/rust-1.85+-orange)](https://rust-lang.org)
[![GitHub release](https://img.shields.io/github/v/release/SShadowS/al-sem)](https://github.com/SShadowS/al-sem/releases)
[![License: GPL-3.0](https://img.shields.io/badge/license-GPL--3.0-blue.svg)](LICENSE)

## What's in the box

**`alsem analyze` — the code checker. Start here.**
Scans a workspace and reports the problems that actually bite BC projects: a database
call inside a `FindSet` loop, a `Commit` in the wrong place, a missing `SetLoadFields`,
a `TryFunction` whose result nobody checks, an `IntegrationEvent` nobody subscribes to,
and 49 more.
*Why: it catches the performance and transaction bugs customers report — before they do.
Reads well in a terminal, and produces reports your build pipeline can display.*

```bash
alsem analyze path/to/workspace
```

**`al-call-hierarchy` — the editor server.**
Real "who calls this procedure?" and "what does this procedure call?" for AL in your
editor, including calls that come from your dependencies. Plus reference counts above
each procedure, and warnings for unused procedures and overly complex code.
*Why: Find References in the AL extension stops at the edge of your workspace. This
doesn't.*

```bash
al-call-hierarchy      # speaks LSP over stdio — point your editor's LSP client at it
```

**`alsem query`, `digest`, `prove`, `diff`, `events` — impact analysis.**
Answer questions like "which code writes to this table, anywhere up or down the call
chain?", "what does the code I just changed actually touch?", "did this release change
any event or table another extension depends on?"
*Why: refactoring and upgrades in a big BC codebase are scary because you can't see the
blast radius. These show it to you.*

```bash
alsem query touches path/to/workspace --table "Sales Header"
```

**`al-call-hierarchy --project <ws>` — a one-shot health snapshot.**
Index a workspace from the command line and print definition/call-site counts. Add
`--analyze` for a per-procedure quality report (cyclomatic complexity, parameter counts,
line counts, fan-in, unused procedures, and in JSON the test assert counts, keyed per
object by `<appId>/Codeunit/<n>`, not the `routine_id` colon form) as `text`, `json`, or
`csv`.
*Why: a fast look at a codebase with no editor and no setup.*

```bash
al-call-hierarchy --project path/to/workspace --analyze --format text
```

The editor server's binary is called `al-call-hierarchy` rather than `al-sem`: it was this
project's original name, and editor integrations spawn it by that name, so it kept it when
the project was renamed.

`aldump` also ships in the repo. It dumps this engine's own internals and exists for
developing this project — you don't need it.

## Install

Prebuilt binaries for each release are on the
[releases page](https://github.com/SShadowS/al-sem/releases).

From source (Rust 1.85 or newer — the crates use edition 2024):

```bash
git clone https://github.com/SShadowS/al-sem
cd al-sem
git clone https://github.com/SShadowS/tree-sitter-al
cargo build --release
```

The second clone is the AL grammar. It is not pinned: the build uses whatever is on its
`main` branch, the same as CI. Run `git -C tree-sitter-al pull` to update it.

On Windows you need the MSVC C++ build tools and a Windows SDK. cmake and MSBuild are not
needed. If a path is long, in PowerShell:

```powershell
git config --global core.longpaths true   # before cloning into a deep path
$env:CARGO_TARGET_DIR = 'C:\t'            # short build-output path
$env:CMAKE_GENERATOR = 'Visual Studio 17 2022'   # only for an older tree that still builds zlib-ng
```

A short target directory fixes long build-output paths only. It cannot fix a failing
checkout or a long source path: use `core.longpaths` or clone nearer the drive root.

Point any command at the directory containing `app.json`. Dependencies are read from
`.alpackages/` — embedded source is used when a dependency ships it, and the
`SymbolReference.json` inside the `.app` otherwise. The highest compatible version wins.

## What `alsem analyze` finds

55 checks in total: 40 run by default, 15 more are opt-in. A sample of what they cover:

| Check | Plain English |
|-------|---------------|
| `d1-db-op-in-loop` | A database call runs once per loop iteration — including when the loop is in a *caller*, several procedures up |
| `d3-missing-setloadfields` | A record is read, only a couple of its fields are used, and no `SetLoadFields` narrowed the read |
| `d8-commit-in-transaction` | A `Commit` runs partway through a posting transaction, so a later failure leaves data half-written (opt-in) |
| `d34-commit-in-loop` / `d35-commit-in-event-subscriber` | `Commit` inside a loop; `Commit` reachable from an event subscriber, where the publisher can no longer roll back |
| `d11-modify-without-get` | `Modify` or `Validate` on a record variable that was never loaded first — nothing in the procedure, or anything it calls, ever read it |
| `d12-dead-integration-event` | A published event nobody subscribes to |
| `d22-flowfield-without-calcfields` | A FlowField is read without `CalcFields`, so it silently reads zero |
| `d53-ignored-tryfunction-result` | A `TryFunction` is called and its boolean result is thrown away — the error is swallowed |
| `d16-obsolete-routine-call` | Code still calls something marked `Obsolete` |
| `d60-upgrade-loop-should-be-datatransfer` | An upgrade codeunit loops row by row where `DataTransfer` would do it in one statement |

Every finding names the routine, the file and line, how confident the engine is, and a
concrete fix. Real output, from a small test workspace:

```
Analysed 4 routines (4 with bodies, 0 parse-incomplete); 1/1 source units parsed; 0 opaque app(s).

HIGH (1):
  [d1-db-op-in-loop] Database operation inside a loop — A loop in CallerA reaches Modify on MC Customer in ModifyHelper, which has no loop of its own — the operation runs once per iteration of that loop. (Also reached from 2 other in-loop ancestors.)
    ws:src/D1MultiCaller.al:19:9 in D1 Multi Caller :: ModifyHelper
    confidence: likely
    fix (medium): Move the database operation outside the loop, or batch it into a set-based operation.
```

Note the "Also reached from 2 other in-loop ancestors" — the loop and the database call
are in **different procedures**. Finding that is the whole point of resolving the call
graph properly.

Useful flags:

| Flag | What it does |
|------|--------------|
| `--format terminal \| json \| sarif \| html \| pr-summary` | Default `auto`: terminal when you run it by hand, JSON when piped |
| `--preset transaction-integrity` \| `--preset bcquality` \| `--preset business-rules` | Run a themed bundle instead of the defaults |
| `--detector d1-db-op-in-loop,d8-commit-in-transaction` | Run only the checks you name. This and `--preset` are how you reach the 15 opt-in checks; they're mutually exclusive |
| `--min-severity high` | Drop everything below a severity |
| `--group-by object \| routine \| table \| detector \| file` | Reorganize terminal output |
| `--baseline al-sem.baseline.json` | Suppress findings listed in the file — adopt the tool on an old codebase without fixing 500 things first. `--update-baseline` adds the current findings and drops only those the run proves fixed (a filtered run keeps what it did not look at). A baseline written before the `al-sem/v2` fingerprints is refused with the steps to re-mint it: on the commit it was valid for, move it aside and run `--update-baseline` again |
| `--fail-on high` | Exit 1 when anything at or above that severity survives filtering — this is the CI gate |
| `--require-dependencies` | Exit 4 if dependencies are missing, instead of quietly analyzing less code |

That last one matters more than it looks. If a dependency can't be read, the engine sees
less of your program and therefore reports fewer problems. By default it warns; with this
flag a CI build fails instead of going green for the wrong reason.

### Comparing two reports: `fingerprint` and `looseFingerprint`

Each finding in `--format json` carries two keys:

- `fingerprint` — the same problem **in the same routine**. Baselines use it.
- `looseFingerprint` — the same problem **in the same object**, with the routine ignored.
  Move the code into another procedure of the same object and it stays the same. For
  d4, d18, d22 and d60 a renamed record variable does not matter either (when its table
  is known), and for d59 neither does a parameter that changes position. It is **not
  unique**: several findings can share one (same check, object and loose key below).

Neither key holds a count or a set of tables that a more precise analysis can change:
`affectedTables` is in the report, not in `fingerprint`. A check whose finding is about
one table keeps that table in its key.

The report's `fingerprintScheme` (`al-sem/v2`) names how both keys are built. **Compare
two reports only when their `fingerprintScheme` is equal**: across schemes every key
differs, so every finding would look new. SARIF carries the same name as its
`fingerprints` key.

Neither key drives inline `// al-sem-ignore` suppression; that matches check, file and line.

To count **new** findings between a before and an after report, count per
`looseFingerprint` value k: **new = Σ max(0, after(k) − before(k))**. To say *which*
findings are new, first pair findings equal on **both** keys, then pair the rest on
`looseFingerprint`; what is left unpaired in the after report is new. Pair in that order:
an equal `fingerprint` does not always mean an equal `looseFingerprint`.

Compare like with like: no `--baseline` and no `--limit`, and the same `--scope`,
`--min-severity`, `--detector`/`--preset` and dependencies on both sides. Inline
`// al-sem-ignore` suppression is always on, so a suppression comment added or removed
between the two runs also makes a finding look fixed or new. Otherwise findings drop out
before the JSON is written and look new or fixed.

Limits:

- Counting cancels out: fix one problem and add another with the same key in the same
  object, and you get 0 new.
- Each check below keeps these parts in its loose key, on top of the check and the
  object. The object is the anchor's object, except for d7 (the cycle's first object)
  and d45 (the publisher's object).
  - d4, d18, d22, d60: the table (and the literal key or field). The record variable
    name only when the table is unknown.
  - d9, d8, d50: nothing more. Their tables are every table a transaction span writes,
    which a more precise analysis can change, so all such findings of one object share
    one loose key (the `fingerprint` still tells them apart). The same for a policy
    pin's tables (its loose key is the rule). d2: the event raised in the loop.
  - d39–d42: the called routine, its parameter position and the caller's record table.
    When the caller's table does not resolve it is `?`, so two such findings through
    one called routine and parameter position share a key.
  - d16: the obsolete routine called. d57: the global variable.
  - d43: the event, the object of the code that raises it, and the table.
  - d12, d45, d59: the event (the event is the routine, so renaming it is a new key;
    d45 also the exposed table);
    d59 also the parameter name; two overloads of one event whose guard parameter has
    the same name share a d59 key.
  - d48: the object that holds the loop, and the IO kind and method.
  - d7: the events and objects of the cycle.
- Every other check builds its loose key by cutting the routine out of `rootCauseKey`,
  and adds the table of the finding's own operation.
  What is left can still hold text that belongs to the routine, so for these a move can
  change `looseFingerprint`: a parameter that changes position (d19, d32) and the event
  (d38).

## In your editor

`al-call-hierarchy` is an LSP server, so any editor with an LSP client can drive it. It
handles `textDocument/prepareCallHierarchy`, `callHierarchy/incomingCalls`,
`callHierarchy/outgoingCalls`, `textDocument/codeLens`, and pushes
`textDocument/publishDiagnostics`. See [LSP.md](LSP.md) for wiring it into an extension.

What you get:

- **Call hierarchy** that crosses app boundaries — including callers inside a dependency,
  when that dependency ships source.
- **Code lens** with reference counts, plus complexity/length/parameter-count warnings
  above procedures that cross your configured thresholds.
- **Diagnostics** for unused procedures and code-quality problems, refreshed on save.
- **Multi-root workspaces**: each folder is indexed separately, and one broken folder
  degrades only itself.
- **Correct AL casing**, including outside ASCII — `Løbenr` and `LØBENR` are the same
  identifier, matching the compiler.

Editing a procedure body reparses just that file (about 13 ms on a 1000-file benchmark);
changing a signature reparses what depends on it. You keep working while it happens.

## The rest of the toolbox

Grouped by the question you're trying to answer, not by command name.

**"What touches this table?"**

```bash
alsem query touches <ws> --table "Sales Header"              # every routine, transitively
alsem query touches <ws> --table "Sales Header" --from PostDocument --direction up
alsem query effects <ws> --routine PostDocument               # everything this routine touches, and via what
```

`--direction up` is the interesting one: which of this routine's callers reach the table
through some *other* branch.

**"What breaks if I change this?"**

```bash
alsem digest <ws> --file src/Posting.al       # what the code in this file actually touches
alsem digest <ws> --diff my.patch             # same, resolved straight from a diff (or `-` for stdin)
alsem digest <ws> --diff my.patch --tests     # also: which changed routines a [Test] reaches
alsem digest <ws> --diff my.patch --diff-root <repo> # diff paths relative to <repo> (default: the git top level)
alsem prove <ws> PostDocument may-commit      # yes / no / unknown, with the reason
```

`prove` answers one question about one routine: `may-commit`,
`commits-on-success-path`, `writes-table:<table>`, `publishes-event:<event>`,
`reaches-ui`, `throws-error`.

**"Why is this code shaped like this?"** (for a person or an AI agent about to edit it)

```bash
alsem explain <ws> --routine PostDocument                  # the evidence card of one routine
alsem explain <ws> --diff my.patch                         # one card per routine the diff changes
alsem explain <ws> --table "Sales Header" --field Status   # every routine that writes the field, with its rules
alsem explain <ws> --routine PostDocument --format json    # schema al-sem.explain/1, for agents
```

A card lists the routine's own checks as rules ("rejects when `Status <> Released`:
'You cannot post…'", with the label text and its comment), the checks it inherits from
the routines it always calls before its first write (with the call path, and with
`true`/`false` arguments filled in), the table-trigger checks its `Validate` and
`Modify(true)` run, the checks its callers make before calling it (and which callers
skip them), what it writes (with field captions), whether it commits, the events it
raises and their subscribers' own checks, the page actions that reach it (also through
`RunObject`), the tests that reach it, and every gap: calls into apps without source,
unresolved calls, unparsed code, table-trigger checks a plain assignment or `Modify()`
skips, and calls to an error collector. `--diff` resolves the same routines
`digest --diff` does. A name no routine has, or one that names several, exits 2.
A caller's check counts only when every path to its call passes it: a check in the
other branch of an `if`, or in a loop body, does not. `--table/--field` lists, for
each write (assignment, `Validate` or `ModifyAll`), the checks in force at it, and the
checks every caller makes.

The same index drives an opt-in check, `d65-guard-bypass` (`--preset business-rules`):
for each table field, a check that at least 3 writers and at least 75 % of all writers
apply, and one writer does not, is reported at that writer. It is either a bug or a
deliberate exception; mark an exception with
`// al-sem-ignore d65-guard-bypass: <reason>` on the line above the write. Only
writers in your own app are counted.

A rule you have confirmed can be pinned, so every later writer must apply it:

```bash
alsem explain <ws> --table "Sales Header" --field Status --emit-policy > al-sem.policy.yaml
alsem explain <ws> --emit-policy                           # the majority rules of every field
alsem policy check <ws>                                    # reports each writer that skips a pinned rule
```

`--emit-policy` writes each majority rule (the same rule and the same bar as
`d65-guard-bypass`) as a policy entry; with `--table/--field` it also writes the
rules fewer writers apply, commented out, so you can confirm one by hand. Delete the
entries that are not real rules, and record a deliberate exception with
`except: { routine.name: <name> }`.

**"Can my AI agent ask these questions itself?"**

```bash
alsem mcp --workspace <ws>                     # an MCP server on stdin/stdout
claude mcp add alsem -- alsem mcp --workspace <ws>   # register it with Claude Code
```

`alsem mcp` speaks the Model Context Protocol, so an agent (Claude Code and others) can
call `alsem_explain`, `alsem_prove`, `alsem_digest`, `alsem_query_effects` and
`alsem_query_touches` as tools, plus `alsem_status` and `alsem_refresh`. Each answer is
the exact output of the matching `alsem` command, with its exit code. Explain answers
the human card by default (`format: json` for the schema); a digest always goes to a
file, with a short summary in the answer; any output over 64 KiB goes to a file. Files
are written only into a private folder the server makes under `--output-root`
(default `~/.al-sem/mcp-out`). The server keeps the built model between calls: the first
call on a workspace builds it (as the command would), later calls answer from it, and an
edited file is picked up by an incremental refresh before the next answer. On the CDO
workspace a repeated `query` answers in about 0.04 s instead of 12 s.

**"What changed between two versions?"**

```bash
alsem diff <old-ws-or-snapshot> <new-ws-or-snapshot>   # ABI, table schema, events, capabilities, permissions
alsem events fanout <ws>                               # publishers, subscriber counts, coverage
alsem events chains <ws>                               # follow each publisher through its subscribers
```

**"Does anything run when this table's records are inserted, modified, deleted or renamed?"**

```bash
alsem events table <ws> --table "Sales Header" --table 36 --table "Gen. Journal Line"
```

Per table and operation (and per field for validate): the table-event subscribers (manual ones
labelled), the table's and its extensions' triggers, and the global database triggers
(`Global Triggers` and the Base Application's codeunit 49: on, conditional on run-time setup,
off or unknown, with the setup subscribers that decide it). Every app whose source is loaded is
searched, also subscribers to tables your code never writes. Each answer is `runs`,
`unknown`, `conditional` or `none-observed`, and names what was not searched (a symbol-only
package's local subscribers, missing packages, apps not loaded), so `none-observed` is a
checked negative, not a guess. A global trigger that depends on run-time setup (on a Base
Application workspace: every table, through Change Log, CRM and webhooks) is listed once, in its
own "Conditional" section, not under every operation, and marked `(+c1)` on the operations it
applies to. A subscriber under `#if` runs when its app's `app.json` `preprocessorSymbols`
compile that arm; otherwise (or when its symbols are unknown) it is `conditional`. `events fanout` lists only events whose publisher is a routine,
so it never shows a table's trigger events. MCP: `alsem_events_table`.

**Plumbing.**

```bash
alsem policy check <ws>                                 # bundled default rules, or your own al-sem.policy.yaml
alsem policy check <ws> --policy team-rules.yaml         # an explicit rule file
alsem policy explain no-commit-in-event-subscribers      # what one rule actually says
alsem fingerprint <ws>                                  # capability summary per entry point
alsem cache prune --dry-run                             # tidy ~/.al-sem/cache/
```

`policy` is worth a look even though the name is dull: it enforces team rules that no
generic checker knows about — "no `Commit` in an event subscriber", "no HTTP calls from a
table trigger", "install codeunits must not write business data". Those three ship in the
bundled default rule set; you can add your own in a YAML file. Format version 2 adds
pins: a rule with `requires:` that every writer of a field must apply (see
`explain --emit-policy` above). Version 1 files still load.

## Why you can trust the answers

Most analysis tools stop at your workspace boundary, or start guessing once code gets
indirect. This one doesn't do either.

On a real ~18,000-call Business Central workspace, the engine resolves **every single
call** — through interfaces, event publishers, record and page built-ins, and into
dependencies that ship only symbols. Nothing lands in an "I couldn't work this out"
bucket. Calls that genuinely can't be known before runtime are reported as exactly that,
never guessed at and never silently dropped.

That's what makes the rest of it worth using. When `alsem query touches` says nothing
else writes to your table, or the code lens says a procedure has no callers, it's a
measured statement about your whole program — not a best effort.

Full breakdown, the measurement method, and how to reproduce it:
[docs/resolution.md](docs/resolution.md).

## Speed

Numbers below are medians from a 1000-file synthetic benchmark on a dev machine. A
release-mode CI gate (`tests/perf_bounds.rs`) runs on every pull request and fails if any
of them exceeds 3x its target — the targets sit well above the measurements, so the gate
catches an order-of-magnitude regression rather than ordinary noise.

| Operation | Measured |
|-----------|----------|
| Index 1000 files from scratch | ~75 ms |
| "Who calls this?" / "what does this call?" | ~8 µs / ~7 µs |
| "Who calls this?" on a procedure with 999 callers | ~16 ms |
| Reparse after a body edit | ~13 ms, plus ~8 ms to refresh diagnostics |

The 999-caller case is slower on purpose: every caller's position is re-read from that
file's current text rather than served from a stored range, so the answer can't be stale.
16 ms is still invisible in a "who calls this" panel.

## Configuration

| Location | Purpose |
|----------|---------|
| `~/.al-sem/config.json` | Diagnostic thresholds, telemetry opt-out |
| `<workspace>/.al-sem.json` | Per-workspace overrides |
| `--no-watcher`, `--no-telemetry`, `--verbose` | Runtime flags (see `--help`) |

If you used this before it was renamed, your existing `~/.al-call-hierarchy/config.json`
and `<workspace>/.al-call-hierarchy.json` are still read when the new files are absent, so
nothing resets. `AL_CH_TELEMETRY` keeps working alongside `AL_SEM_TELEMETRY` too.

## Telemetry

Anonymous, opt-out failure-diagnostics telemetry helps find resolution gaps hit by real
projects. **No raw identifiers, paths, or source leave your machine** — identifier names
are salted-hashed per installation. Off by default in debug builds, tests, and CI.
Disable via `AL_SEM_TELEMETRY=0` / `DO_NOT_TRACK=1`, `--no-telemetry`, or the config file.
Details: [docs/telemetry.md](docs/telemetry.md); auditable source:
[src/telemetry/](src/telemetry/).

## Working on the engine itself

- [docs/architecture.md](docs/architecture.md) — how the pieces fit together, and where
  to find them
- [docs/resolution.md](docs/resolution.md) — the call-resolution taxonomy and its
  measurement
- [CLAUDE.md](CLAUDE.md) — build commands, testing rules, golden-file workflow
- [CHANGELOG.md](CHANGELOG.md) — full history

---

**Author**: Torben Leth
**License**: GPL-3.0 (see [LICENSE](LICENSE))
