# S9 oracle triage: compiler call graph vs program resolver (pinned baseline workspace)

Every pair of caller and target on which the two graphs disagreed (object runs left out) was opened
at its source line. This page keeps what was learned: the shapes, their causes in our code and the
rules for the comparison. The AL lines are examples with the shape of the real ones.

## Verdicts

| Verdict | Share of the pairs |
|---|---:|
| PROGRAM BUG | 15 % |
| COMPILER LIMIT | 47 % |
| MAPPING (the two graphs name the same fact differently) | 38 % |

No pair was left unverified.

| Shape | Verdict | Class | Side |
|---|---|---|---|
| S1 parens-less call in an expression | PROGRAM BUG | Call | compiler-only |
| S3 call inside a ternary `c ? a : b` | PROGRAM BUG | Call | compiler-only |
| S8 `DeleteAll(true)` fires no OnDelete | PROGRAM BUG | Trigger | compiler-only |
| S10 `Insert()`/`Modify()` with no RunTrigger treated as firing | PROGRAM BUG | Trigger | program-only |
| S4 `[EventSubscriber]` attribute counted as a call | COMPILER LIMIT | Call | compiler-only |
| S9 trigger edge despite RunTrigger absent/false | COMPILER LIMIT | Trigger | compiler-only |
| S11 implicit-Rec `Insert(true)`/`Delete(true)` not modeled | COMPILER LIMIT | Trigger | program-only |
| S12 `Validate` → field `OnValidate` not modeled | COMPILER LIMIT | Trigger | program-only |
| S13 built-in trigger event `OnOpenPageEvent` not modeled | COMPILER LIMIT | Event | program-only |
| S5 interface member → implementer edges | MAPPING | Call | compiler-only |
| S6 instance `X.Run()`/`X.RunModal()` classed as Call | MAPPING | Call | program-only |
| S7 call inside an inactive `#if` arm | MAPPING | Call | program-only |

---

## PROGRAM BUG shapes

### S1 — parens-less zero-argument call used inside an expression (Call, compiler-only)

AL allows a zero-argument call without `()`. When such a call sits inside an expression
(an argument, an `if` condition, `not X.M`, `exit(M)`), the program makes no call site:

```al
Dimensions.Add('Area', Facade.GetSetup);   // an argument
if Setup.IsEnabled then                     // a condition
exit(WasSent);                              // a bare name, no receiver
```

Cause in our code: `collect_calls_v2` emits a site only for `ExprKind::Call`. Its
`ExprKind::Member` arm only recurses into the receiver (`src/program/resolve/extract.rs:699-702`),
and a bare `Identifier` falls to `_ => {}` (`extract.rs:730-732`). So `X.M` and `M` used as a
value are never call sites. (The parens-optional handling in `receiver.rs` only types receivers
of calls that were already extracted.) The fix must stay field-shadow-safe: a bare `X.M` is a
call only when `M` resolves to a procedure and not a field/property of `X`'s type.

### S3 — call inside a ternary expression (Call, compiler-only)

```al
Kind := Feature.IsOn() ? Kind::New : Kind::Old;          // a call in the condition
Dispatcher := UseNew ? Factory.CreateNew() : Factory.CreateOld();   // calls in the arms
```

Cause: the lowerer turns a ternary into `ExprKind::Unknown`. It lowers the children into the
arena but does not link them (`crates/al-syntax/src/lower/mod.rs:1975-1982`, comment names
"ternary"), and `collect_calls_v2` does not descend into `Unknown`. The same comment lists
`in`/`is`/`as` expressions and list literals as unlinked containers, so calls inside those are
lost the same way (no instance in this diff). The fix is an IR `Ternary {cond, then, else}`
variant (or linking the children of `Unknown`).

### S8 — `DeleteAll(true)` does not fire OnDelete in the program (Trigger, compiler-only)

Cause: `resolve_implicit_trigger` maps only `insert/modify/delete/validate/rename`
(`src/program/resolve/resolver.rs:2015-2021`); `deleteall` and `modifyall` fall to "unrecognised
op: honest empty". `DeleteAll(true)` runs OnDelete per record; `ModifyAll(F, V, true)` runs OnModify
per record. An implicit-Rec `DeleteAll(true)` on a page has the same bug, but the diff hides it,
because the compiler also misses implicit-Rec ops (see S11).

### S10 — `Insert()` / `Modify()` without RunTrigger treated as firing the trigger (Trigger, program-only)

AL's RunTrigger parameter defaults to **false**. `Modify();` and `INSERT;` do not run OnModify/OnInsert.
Most of the pairs were small setter procedures of one table that end in a bare `Modify();`; the rest
were page procedures that insert into their (temporary) source table.

Cause: `TriggerSiteRule::of` (`src/program/resolve/applicability.rs:172-178`) reads a literal
only for `modify`/`delete`, and maps "no argument" to `None` = may fire; `Insert`'s slot is never
read, so even `Insert(false)` fires. Correct rule: no argument ⇒ `false`; read slot 0 for
`insert`/`modify`/`delete`/`deleteall` and slot 2 for `modifyall`; a non-literal ⇒ may fire.
Note: the same bug also produces **hidden agreements** — for qualified `X.Insert()`,
`X.Insert(false)`, `X.Modify()`, `X.Delete()` the compiler over-approximates too (S9), so both
graphs carry the same wrong edge and the diff cannot see it. There are several times as many of
those as there are S10 pairs; the program fix turns them into new compiler-only pairs that are S9.

---

## COMPILER LIMIT shapes

### S4 — the event name in `[EventSubscriber(…)]` becomes a Direct "call" to the publisher (Call, compiler-only)

The subscriber does not call its publisher. The compiler records the identifier-form event name in
the attribute as a Direct edge at the attribute line (one line above the procedure). It does so for
publishers in the Base App, in the system app and in other dependencies alike.

Program is right (the real edge is publisher → subscriber, class Event, which both graphs carry).

### S9 — trigger edge emitted although RunTrigger is absent or false (Trigger, compiler-only)

The compiler's `Trigger` edges are `OverApprox` and ignore the RunTrigger argument. The shapes seen,
none of which runs the trigger: `DeleteAll()` with no argument (most of them), `Modify(false)`, and
`ModifyAll(Field, Value)` with no third argument.

Program is right in all of them (it reads the literal `false`; it has no `deleteall`/`modifyall` rule,
which happens to be right for the no-`true` form).

### S11 — unqualified (implicit `Rec`) `Insert(true)` / `Delete(true)` has no trigger edge (Trigger, program-only)

Across all workspace callers the compiler's `Trigger` edges come only from qualified receivers
(`X.Insert…`); there are zero from an unqualified call. The program is right. The callers were
pages acting on their source table and table procedures acting on their own record.

### S12 — `Validate(Field, …)` does not produce an OnValidate edge (Trigger, program-only)

The compiler graph has **zero** `Trigger` edges into any `OnValidate` (it only records
`BuiltIn Table # Validate`). The program's rule is field-precise (`TriggerSiteRule::admits`,
`applicability.rs:199-206`), and spot checks confirm the validated field has an OnValidate, for
example table 133 "File Extension" (BaseApp `IncomingDocumentAttachment.Table.al:57`),
table 700 "Record ID" (`ErrorMessage.Table.al:24`) and table 472 "Object ID to Run"
(`JobQueueEntry.Table.al:102`), and fields of the workspace's own tables.

### S13 — built-in page trigger event `OnOpenPageEvent` (Event, program-only)

A subscriber such as `[EventSubscriber(ObjectType::Page, Page::"My List", OnOpenPageEvent, …)]`.
The compiler graph has no publisher node for platform trigger events and no `Event` edge into these
subscribers (only the subscriber's own self-reference). Program is right.

---

## MAPPING shapes

### S5 — interface member → implementer edges (Call, compiler-only)

Callers are interface declarations. The edges have compiler kind `Interface`, no line. They are
dispatch-table facts, not calls. The program models the same thing as call-site → implementer
(`conditionalResolved`) and those agree.

### S6 — instance run `Var.Run()` / `Var.RunModal()` / `Var.RUN` (Call, program-only)

Program emits caller → `OnOpenPage` / `OnRun` / `OnPreReport` of the variable's object; the compiler
records only `BuiltIn Page # RunModal` / `BuiltIn <codeunit> # Run`. These are object runs, which the
brief excludes, but the comparison only classes static `Page.Run(Page::X)` as `Run`. The variables were
pages, codeunits and reports, the target sometimes a Base App object.

### S7 — call inside an inactive `#if` arm (Call, program-only)

A call inside `#if <symbol>`, where `app.json` defines no `preprocessorSymbols`, so the compiler
builds the `#else` arm. The program union-reads all arms by design. Both are right for their own
policy.

---

## PROGRAM BUG causes, ranked by pairs

1. **Missing RunTrigger argument is read as "may fire"; `Insert`'s slot is never read** (S10).
   AL construct: `Rec.Modify()`, `Modify;`, `Insert()`, `INSERT;` (RunTrigger defaults to false).
   `src/program/resolve/applicability.rs:172-178`. Also hides wrong agreeing edges (see S10 note).
2. **Parens-less zero-argument call inside an expression is not a call site** (S1).
   AL construct: `X.M` / `M` as an argument, `if` condition, `not` operand, `exit` value.
   `src/program/resolve/extract.rs:699-702, 730-732`.
3. **`DeleteAll(true)` (and `ModifyAll(F, V, true)`) not mapped to OnDelete/OnModify** (S8).
   `src/program/resolve/resolver.rs:2015-2021`.
4. **Ternary `c ? a : b` lowered to opaque `Unknown`; calls inside are lost** (S3).
   `crates/al-syntax/src/lower/mod.rs:1975-1982` (same for `in`/`is`/`as`/list literal).

## MAPPING rules to add to the comparison

1. Drop compiler edges of kind `Interface` whose **caller is an interface member** (object type
   `Interface`); keep call-site → implementer `Interface` edges (they match the program's
   conditional routes). (S5)
2. Class a program edge as `Run` (and exclude it) when its target is an object entry trigger
   (`OnOpenPage`, `OnRun`, `OnPreReport`, `OnInitReport`, xmlport/query equivalents) reached from a
   `.Run`/`.RunModal`/`.RunRequestPage` call on a Page/Codeunit/Report/XmlPort **variable**, not only from
   static `Page.Run(Page::X)`. (S6)
3. Drop program call sites that lie inside an `#if` arm that is inactive for the app's
   `preprocessorSymbols` (here: none defined). (S7)
4. Key targets by object **type + number**, not number alone: a codeunit and a table extension can
   share a number. No false match was found in this run, but the key can collide.

## COMPILER LIMIT rules (filter or annotate compiler edges)

1. Drop a compiler `Direct` edge from subscriber S to publisher P when its line is S's
   `[EventSubscriber(…)]` attribute line (line < S's declaration line; callee = the subscribed event). (S4)
2. Drop compiler `Trigger` edges for `Insert`/`Modify`/`Delete`/`DeleteAll` with no argument or literal
   `false`, and for `ModifyAll` with fewer than 3 arguments or a literal `false` third argument. (S9;
   more after the program fix to cause 1)
3. Do not count missing compiler trigger edges for **unqualified** record ops (implicit `Rec` /
   `CurrPage` source record): the compiler models none. Accept program-only `OnInsert`/`OnModify`/
   `OnDelete` from unqualified `…(true)` as unconfirmable. (S11)
4. Do not count missing compiler `OnValidate` edges: the compiler models no `Validate` → `OnValidate`
   trigger at all. Program-only `onvalidate` pairs are unconfirmable by this oracle. (S12)
5. Do not count missing compiler `Event` edges from built-in trigger events (`OnOpenPageEvent`,
   `OnAfter/BeforeInsertEvent`, …): the compiler has no publisher node for them. (S13)
