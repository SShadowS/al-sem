# ENG-167: who runs code when table T is inserted, modified, deleted or renamed (design note)

**Status:** decided (§8), implemented. **Date:** 2026-11-25.
**Based on:** master `c6f61f04d`. **Task:** ENG-167 (from the owner's DO session, 2026-11-20: a
negative answer for 18 tables took a hand search per table).

## 1. The question

"Does any code subscribe to table T's insert, modify, delete or rename?" — asked for many tables
at once, answered per table and per operation, with "none" as a **checked negative**: what was
searched, and what the engine could not see (principle 5: unknown is not no).

## 2. What exists today (measured, step 1)

Fixture: a scratch workspace (3 tables, a table extension, 4 table-event subscribers, one
`EventSubscriberInstance = Manual` subscriber, two `"Global Triggers"` subscribers whose
`GetDatabaseTableTriggerSetup` enables `OnDatabaseInsert` for one table by a literal
`TableId = Database::"T Lone"` test, a writer codeunit; compiles clean with alc 18.0.41). CDO:
`/work/src/cdo-baseline/Cloud`, counts only (§2.3).

| Command | What it answers about a table's trigger events | Gap |
|---------|-------------------------------------------|-----|
| `events fanout` | One row per event whose publisher is a **model routine**. It skips every event whose symbol has no publisher routine (`compute_fanout`: `let Some(publisher) = &ev.publisher_routine_id else { continue }`), i.e. every platform table event (`OnAfterInsertEvent`, …) and every dependency publisher not in the model. On the fixture it lists only the two `Global Triggers` events (their System publisher is in the model), never a table event. No table filter, no per-table answer, no negative. | does not answer |
| `events chains` | The same roots as fanout, walked; ids only (hashes). | does not answer |
| `query touches --table T` | The record-operation SITES on T (who inserts/deletes it), never who subscribes. | does not answer |
| `query effects --routine R` | R's operations; does not name subscribers. | does not answer |
| `explain --routine R` | Per table R's cone writes: `table-event subscribers: N (followed: …)` or `no table-event subscriber loaded`, and the table / table-extension triggers that run (`runs: OnAfterDelete trigger`). Correct counts on the fixture (manual subscriber counted, not labelled). **Only for operations some routine performs**, aggregated over the ops of that routine; no names; no answer for a table nobody in the workspace writes, or for an operation (e.g. rename) nobody performs. | partial, not per table |
| `explain --routine <subscriber>` | `run by: the publisher: Table "T Doc"::OnAfterInsertEvent`. The reverse direction, per subscriber. | reverse only |
| MCP | No `events` tool at all; `alsem_query_touches`/`alsem_explain` as above. | — |
| LSP | `eventPublishersInFile`, `eventReferenceAtPosition`: per file/position, not per table. | — |

### 2.1 Where the facts live

- `program::resolve::index::SubscriberIndex::subscriptions()`: every `[EventSubscriber]` of every
  app whose source the program graph holds, with its binding (`Bound` to the table's synthetic
  platform publisher when `platform`), its `element`, its dispatch `conditions` (manual binding,
  skip-on-missing-license/permission) and `conditional_any` (an `#if` reading).
- `program::model::events::program_event_graph` turns only the **model's** subscriber rows into
  edges. In the default cross-app model the dependency rows are the demanded ones
  (`program::resolve::demand`): a dependency subscriber to T's event is loaded only when a
  workspace operation raises that event. So a per-table answer must read the program graph's
  index, not the model's event graph, or a dependency subscriber to a table nobody in the
  workspace writes is missed.
- Unreadable subscriber attributes: `UnreadableGap::may_match` / `may_match_table_op`.
- Table and table-extension triggers: the program graph's trigger nodes
  (`edge::trigger_family`: `On<Op>`, `OnBefore<Op>`, `OnAfter<Op>`; alc 18.0.41 accepts all
  three in a table extension).

### 2.2 What the engine cannot see (today, for any command)

1. **Subscribers in apps loaded from symbols only**: ABI ingestion gives a symbol-only routine
   no subscriptions (`abi_ingest.rs`: `event_subscribers: vec![]`). On CDO that is
   `Microsoft_Application` only (no code of its own); elsewhere it can be the Base Application.
2. **Apps not loaded at all**: apps that depend on the workspace (downstream extensions), other
   extensions installed in a tenant, missing or encrypted packages.
3. **Global triggers** (`"Global Triggers"` 2000000002: `GetDatabaseTableTriggerSetup`,
   `OnDatabaseInsert/Modify/Delete/Rename`, `GetGlobalTableTriggerMask`, `OnGlobal*`; re-published
   by Base Application codeunit 49): not modelled (F1 spec §6, export gap F8). Found while
   measuring: on the fixture `explain` says `T Lone: Insert 1 — … no table-event subscriber
   loaded`, and its assumptions do not name global triggers, though the setup subscriber enables
   `OnDatabaseInsert` for `T Lone` and `DbInsert` then runs. Literally true ("table-event"), but
   prove/effects silently miss that code. **To file as its own task** (not ENG-167's scope).
4. Manual subscribers run only while bound (`BindSubscription`); the engine knows the flag but
   not, per site, whether an instance is bound.

### 2.3 CDO (counts only)

Master `c6f61f04d`, release-fast, in the CDO slot (`/work/.al-sem/tools-notes/eng167/`):

- `events fanout --scope all`: 10,146 events (9,420 with zero subscribers, 24 hot, 111 partial),
  **0** of them a table event (`On{Before,After}{Insert,Modify,Delete,Rename,Validate}Event`)
  and 0 a global-trigger event. `events chains --scope all`: 10,146 roots, the same set.
- Source text (regex, one-line attributes only, so lower bounds): workspace (582 `.al` files)
  17 `[EventSubscriber(ObjectType::Table, …)]`, 5 of them on insert/modify/delete/rename
  events, 0 on global triggers, 1 `EventSubscriberInstance = Manual` codeunit, 31 table
  extensions. Source dependencies: 675 insert/modify/delete/rename table-event subscribers and
  14 subscribers to `"Global Triggers"`/codeunit 49, all 14 in the Base Application. One
  package has no source (symbols only).
- So today a CDO user gets no table-event row from `events`, and the 14 global-trigger
  subscribers decide how noisy §7 Q3 (a) would be.

## 3. Decision: a new per-table report

No command answers it; `explain` holds the right counts for operations that exist, which proves
the substrate is there. Add one report that reads the program graph's subscription index per
table, for several tables in one call.

## 4. Command shape (proposed)

```
alsem events table <ws> --table <T> [--table <T2> ...] [--format human|json] [--single-app]
```

- `--table` takes what `query touches --table` takes (number, name, internal id), repeatable;
  an unknown or ambiguous selector is a per-table diagnostic, never a silent skip; exit 0 when
  any table resolved, 2 when none.
- One block per table, in argument order; per operation family (insert, modify, delete, rename;
  §7 Q2 for validate):
  - `table events`: each `OnBefore<Op>Event` / `OnAfter<Op>Event` subscriber: routine, app,
    location, and labels: `manual (runs only while bound: EventSubscriberInstance = Manual)`,
    `conditional (#if)`, `skips without license/permission`.
  - `triggers`: the table's own `On<Op>` and each table extension's `On<Op>`/`OnBefore<Op>`/
    `OnAfter<Op>` (labelled: run only when the operation passes RunTrigger true — they are
    triggers, not subscribers, listed because they are the other code that runs).
  - `global triggers`: §7 Q3.
  - `may match (unknown)`: unreadable `[EventSubscriber]` attributes whose readable parts may
    match T and the event.
- The negative, per (table, operation): `none observed` followed by `searched:` (the apps whose
  source was read, by name: workspace + source dependencies) and `not searched:` (symbol-only
  apps by name; missing/encrypted packages by name; apps not loaded (downstream/tenant
  extensions); global-trigger enablement if not decided). With any `may match`, the answer is
  `unknown`, never `none`.
- A header line per table: `T: insert 2, modify 0, delete 1, rename none observed` so 18 tables
  read in 18 lines; details below (folded by default; `--detail`).
- JSON: schema `al-sem.table-events/1`: `tables[] { selector, table{id,name,number,app},
  operations{insert|modify|delete|rename: {answer: "subscribers"|"none-observed"|"unknown",
  subscribers[], triggers[], globalTriggers[], mayMatch[]}}, searched[], notSearched[] }`, plus
  the standard `dependencies` statement.
- Cross-app by default; `--single-app` searches the workspace only and says so in `not searched`.

## 5. Consumers

- MCP: a tool `alsem_events_table` (`tables: [..]`), CLI argv, exact stdout (contract test like
  the others), and the `mod.rs` "which tool" line.
- LSP: none in this task.
- Docs: CLAUDE.md's command list, README, `docs/engine-limits.md` row for what is not searched.

## 6. Tests

- A committed fixture (`tests/fixtures/table-events/`): the scratch probe's cases plus a
  source-included dependency with a subscriber to a workspace-independent table (the demand
  case of §2.1) and a symbol-only dependency (named under `not searched`).
- Pins: `none observed` for a table with no subscriber, with its searched/not-searched lists;
  `unknown` when an unreadable attribute may match; the manual label; the dependency subscriber
  to a table no workspace op writes (the model-vs-index choice; discrimination: read the model's
  event graph instead and watch it fail).

## 7. Open choices

1. **Name and home.** `alsem events table` (events group; recommended: the question is about
   events, and it keeps `query touches` about operations) vs a `query subscribers` sub-kind vs
   a section in `query touches --table` (one table per call; touches' output is already long).
2. **Validate events.** Include `OnBefore/OnAfterValidateEvent` per field (many rows per table)
   by default, behind `--validate`, or not at all (the owner's ask was insert/delete/rename).
3. **Global triggers.** On CDO 14 Base Application subscribers exist, so this decides whether
   every CDO table reads `unknown`. (a) Under every table, a separate `global triggers` line:
   `N subscribers may run for any table GetDatabaseTableTriggerSetup enables (not decided per
   table)`; the table-event answer stays `none observed` but the operation's overall answer is
   `unknown` (principle 5) — honest, and on CDO every table then says unknown. (b) Decide per
   table from the setup subscribers' bodies when they test `TableId` against literals (the
   fixture's shape; a setup subscriber that decides from data read at run time stays
   `unknown`; how many of the 14 do is not measured yet).
   Recommendation: (a) now, worded so the table-event part is still a clean `none observed`,
   and (b) as a follow-up task. Either way the engine-wide gap (§2.2.3) is its own task.
4. **Triggers in the report.** List table and extension triggers (recommended: "is there code on
   delete?" is the real question) or subscribers only, as the card says.

## 8. Decisions (decided by the tools lane, with the orchestrator, 2026-11-25)

1. **`alsem events table <ws> --table T [--table T2 …]`**, human and JSON
   (`al-sem.table-events/1`), cross-app by default, MCP tool `alsem_events_table`.
   `query touches` takes one table per call; the owner needed 18. (Principles 13, 14.)
2. **Validate events are included by default**, grouped under their field, with the field
   `OnValidate` triggers and extension `OnBefore/OnAfterValidate`. (Principle 17: keep every
   fact.)
3. **Global triggers are decided per table** by one shared decider in the model layer,
   `src/program/model/global_triggers.rs` (ENG-201 builds explain/prove/query effects on the
   same function): per (table, insert|modify|delete|rename) `On` / `Conditional(reason)` /
   `Off` / `Unknown(reason)`, with the deciding setup subscribers and the subscribers that run.
   Both channels: codeunit 2000000002 "Global Triggers" and the Base Application's codeunit 49
   re-publication (`OnAfterGetDatabaseTableTriggerSetup` a second setup source, its
   `OnBefore/OnAfterOnDatabase<Op>` runners). A setup's literal `TableId` tests decide per
   table; "no table filter" stays its own state. `Unknown` is kept for what the engine could
   not read (a setup body, an unreadable `[EventSubscriber]`, a public setup subscriber in a
   symbol-only app); a symbol-only app with no such subscriber does not change a verdict (a
   blanket unknown is not an answer). The BC 28.4 facts are in the module doc (eng201 probe).
   Each operation's answer: `runs` > `unknown` > `conditional` > `none-observed`.
   (Principles 5, 6, 19.)
4. **Table and table-extension triggers are included** (the real question is "what runs on
   insert"); they are labelled as running only with RunTrigger true.
5. **Read from the program graph's subscription index**, built once per model into
   `model.events.tables` (`src/program/model/table_events.rs`), not the demand-trimmed event
   graph, so a dependency subscriber to a table the workspace never writes is found.
   Symbol-only apps: their public subscribers are read from the symbols (a symbol file has
   no local methods, measured with alc 18.0.41), and the apps are named under "not searched".
6. **A conditional global trigger is one labelled section per answer** (owner, design-mantra
   17 extended 2026-11-25: a conditional fact is followed, kept as its own labelled class and
   shown once per answer). On CDO every table and operation has the same `Conditional`
   verdict; an operation's answer is its own code's, with a reference to the section
   ("Conditional — may run depending on runtime setup"; JSON `conditional`,
   `al-sem.table-events/2`). An `On` global trigger still counts as `runs` per operation, and
   `Unknown` stays per operation. The header marks such an operation `(+c1)`.
7. **A subscriber under `#if` is judged against its own app's symbols** (review r2): the
   `app.json` `preprocessorSymbols` of the app that declares it. An arm they compile is
   `runs`, labelled "under #if X"; an arm they do not compile is `conditional (#if)`. When the
   symbols are not known (a dependency package does not record them), the file has a
   `#define`/`#undef`, or the condition is compound, the arm stays `conditional (#if)`.
8. **Global-trigger enablement and dispatch are separate facts** (sol review r1). A setup
   decides whether the platform raises an operation's event; a runner is then dispatched
   like any subscriber. Each carries its own `#if` arm and binding (manual), and each family
   (database, mask) its own runners: a verdict names only the runners that may run for that
   (table, operation), the ones that only may with why (`OpVerdict::conditional_runners`).
   Only a bound Base Application codeunit 49 is channel 2.
