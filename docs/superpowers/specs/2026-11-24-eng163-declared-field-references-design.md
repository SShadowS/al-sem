# ENG-163: declared field references in `query touches --field` and `explain --field`

Status: revision 3, after review r2 (Fable: ready to implement after edits N1–N4, the minor
points and re-run probes with raw output). Revision 2 answered review r1. Spec only; nothing is
implemented. Task card: `/coord/tasks/ENG-163/task.md`. Owner session on DO,
2026-11-20.

Design principles applied (owner's design mantra, by number): 1, 4, 5, 6, 7, 8, 9, 13, 14, 16,
17, 19, 35. Each is named where it decides something. Section 11 maps every r1 finding to its
change.

## 1. The problem

`alsem query touches --table T --field F` and `alsem explain --table T --field F` list the
**code** that reads, writes, filters or validates a field. They do not list the places that name
the field **outside code**: page columns that show it, FlowFields whose `CalcFormula` reads or
filters on it, `TableRelation`s that point at it or filter on it, page links. In the owner's DO
session he found these by reading source. Today both answers say so (`not searched:
CalcFormula, TableRelation, page/report/query/XMLport columns (declaration-level)`).

**Goal.** Both answers list every declared reference to the field the engine can resolve, each
with its kind and source location, in a **separate "declared references" section**. A declared
reference is metadata, never counted, mixed or merged with the runtime reads and writes
(principle 1: a `TableRelation` target is not a read; a page column is not a write).

**First landing (scope agreed in review r1, principle 13):**

- page, page-extension and report request-page **columns**, their source expressions included
  (a field inside an expression, the arguments and receiver of a call);
- **`CalcFormula`** with its `where` conditions;
- **`TableRelation`** on table fields, table-extension `modify` blocks and page/request-page
  controls, with conditional branches and `where` conditions;
- **`SubPageLink`** and **`RunPageLink`**.

**Follow-up (card F1 in `/work/.al-sem/tools-notes/ENG-163-followups.md`):** report columns and
links, query columns, filters and links, XMLport field elements, table views, field groups,
`DataCaptionFields`, `SumIndexFields`. They stay named in `notSearched` until F1 lands.

**Non-goals.** Table-level declared references for `query touches --table T` without `--field`.
Runtime reads through a FlowField (card F5).

## 2. What exists today (read from the source; principle 4)

### 2.1 The code path

- `src/engine/l4/field_touches.rs`: `field_touches(model, table, field, in_scope)` scans every
  routine body of the model; `FieldAnswer { sites, declared_keys, coverage }`. `NOT_SEARCHED`
  (`calcformula`, `tablerelation`, `columns`) and `search_words` give the "searched / not
  searched" text shared by both commands. `declared_keys` is the one declaration-level fact
  answered today.
- `src/engine/l4/effect_query_cli.rs` `render_field_touches`: the JSON (`fieldTouches`,
  `counts`, `search.notSearched`, `declaredKeys`, the `answer: unknown / no indexed consumer
  observed` block with reason `declaration-consumers-not-searched`) and the human text (`not a
  complete rename inventory: …`). Query schema `3.10.0`.
- `src/engine/l5/explain.rs`: the field card (`FieldAnswer`, `field_json`, `field_human`),
  schema `al-sem.explain/4`.
- The field path is already its own pipeline: the model is scanned only with `--field`.

### 2.2 What the IR carries per kind

The grammar (tree-sitter-al v5.4.0, `88bb6871`) gives each kind a structured node: `page_field`
(`name`, `source`), `aggregate_formula` / `lookup_formula` with a `calc_field_reference` target,
`where_condition` (`field`, `value`, a `const`/`field`/`filter`/`upperlimit` keyword),
`simple_table_relation` (`target`: a `qualified_name`), `if_table_relation`, `link_value`. What the
lowerer keeps today:

| Kind | In the IR today? | Location? |
|---|---|---|
| Page / page-extension / request-page field control | **No** (`ObjectDecl::page_controls` holds only part, systempart, usercontrol) | — |
| `CalcFormula` | raw text per `#if` arm (`FieldDecl::calc_formula`, `ModelField::calc_formula`); `flow_fields::calc_formula_table` re-parses it for the table only | **No** (only the field's) |
| `TableRelation` | **No** (read by `collect_properties` in `lower_field`, dropped) | — |
| `SubPageLink`, `RunPageLink` | **No** | — |

`ModelField` has no origin; `explain` finds a field's line by reading the file again.

A dotted target cannot be split by the lowerer: `A.B` is `table.field` or `namespace.table`
(the grammar's `qualified_name`, and `calc_field_reference` is a flat list of segments; probe
P6 shows both shapes compile). Section 4 keeps every segment and lets the resolver decide.

### 2.3 How object facts reach the model, per mode (read for finding r1-2)

- Object facts used by the resolver live on `ObjectNode` (`src/program/node_extract.rs`, e.g.
  `lookup_pages`, `page_ui`), stored in the dependency pack (`PackedFile`, format
  `PACK_SCHEMA = 26` since Fable r16's `ObjectNode::symbol_internal`, `src/program/pack/mod.rs`)
  and kept by every profile.
- The model (`ModelObject`, `ModelTable`, …) is projected from the syntax trees at assembly. In
  cross-app mode `append_dependency_rows` (`src/program/model/workspace.rs`) projects **every
  object of every file of every required dependency app**, with only the demanded routines
  (`demanded_population_from_ids`: "Every object of a dependency file, with only its demanded
  routines"). So undemanded dependency pages and tables ARE in the cross-app model; only their
  routines are cut.
- Trees per profile (`src/program/profile.rs`): `FULL` (`DependencyBodies::Keep`) keeps every
  dependency tree in the tier; `ON_DEMAND` (`--low-mem`) re-parses on a model-row cache miss and
  drops the trees with the build; `LIGHT` (LSP, `Summary`) drops each tree once summarized. A
  `--single-app` model (`ProgramScope::Workspace`, summary bodies) holds no dependency object.
- Dependency IR is also cached on disk by ENG-110 (`src/program/ir_cache`, `IR_FORMAT = 1`; its
  image key changes with any code change).

### 2.4 Symbol-only dependencies DO carry declarations (finding r1-3)

`SymbolReference.json` keeps declaration properties as text. Measured on the Base Application
28.1 symbols in the CDO `.alpackages`: `SourceExpression` 39,518, `TableRelation` 8,960,
`CalcFormula` 2,094, `RunPageLink` 1,820, `SubPageLink` 627. Probes P5 and P7: the text is as
written (`Rec.Code`, `Format(Rec.Amount)`, `field(upperlimit(filter(…)))`), one build, no `#if`.
`symbol_reference.rs` `parse_field` reads only `CalcFormula` and `FieldClass` of a field today.
Symbols lack nothing this spec needs; reading them needs a text parser (section 4.7).

## 3. Census on the pinned CDO baseline

A text scan (comments removed; property values read to the closing `;`) over
`/work/src/cdo-baseline/Cloud` (582 `.al` files: 197 pages, 93 page extensions, 67 tables, 31
table extensions, 14 reports, 1 query) and over the source the 11 dependency `.app`s embed (10,881
`.al` files, Base Application included). Counts only. The scan is a heuristic; the engine census
(section 9) gives the authoritative numbers and every difference is explained there. DO
(`/work/src/DO`, `b3b4459`) gives nearly the same workspace counts (1,697 page columns, 101
CalcFormulas, 181 table-field TableRelations).

### 3.1 First-landing kinds

| Kind | CDO workspace | CDO dependency source |
|---|---:|---:|
| Page + page-extension columns | 1,669 | 40,497 |
| … `Rec.F` | 306 | 31,417 |
| … bare name | 1,237 | 3,551 |
| … `V.F` on another variable | 19 | 1,158 |
| … a call | 97 (6 with a `Rec.` member in it) | 590 (316) |
| … other expression | 10 (2 with a `Rec.` member) | 3,781 (43) |
| Request-page columns | 86 | 1,963 |
| `CalcFormula` | 101 (lookup 66, count 31, exist 4) | 2,285 (lookup 924, sum 692, count 359, exist 249, max 33, min 23, average 5) |
| … target segments 1 / 2 / ≥3 | 35 / 66 / 0 | 606 / 1,675 / 4 |
| … `where` `field(Y)` / `field(filter(Y))` / `field(upperlimit(Y))` | 124 / 0 / 0 | 4,798 / 78 / 27 |
| … `where` `const` / literal `filter` | 64 / 0 | 1,363 / 314 |
| `TableRelation` on table fields | 181 | 8,430 |
| … conditional / if-branches | 21 / 41 | 763 / 1,949 |
| … target segments 1 / 2 / ≥3 | 125 / 93 / 0 | 6,413 / 4,206 / 66 |
| … `where` `field(Y)` / `const` / literal `filter` | 40 / 114 / 19 | 1,715 / 4,826 / 371 |
| `TableRelation` on page / request-page controls | 16 | 1,021 |
| Table-extension `modify(F)` with `TableRelation` / `CalcFormula` | 0 | 46 |
| `SubPageLink` props / `field(Y)` refs | 155 / 198 | 685 / 1,267 (+1 `field(filter(Y))`) |
| `RunPageLink` props / `field(Y)` refs | 74 / 98 | 1,858 / 2,938 (+20 `field(filter(Y))`) |

A one-segment target is a table (`count`/`exist`, or a relation to a table's primary key). A
two-segment target is `T.F` or `Ns.T` by text alone: the resolver decides (rule 4.2.2). Kinds that
name a field (`sum`, `lookup`, …) always end in the field, so only `count`/`exist` and
`TableRelation` targets are open. r1's split into "T.F 65 / T only 112" made the same error and is
replaced by the segment counts. CDO's workspace uses no namespace-qualified target and no
`field(filter(…))` / `field(upperlimit(…))` form; the dependency source has the namespace-qualified
targets and those two forms. `field(upperlimit(filter(Y)))` occurs 0 times in both (it compiles,
probe P5, so it is still handled and tested).

### 3.2 Out of the first landing (follow-up F1 or out for good)

| Kind | CDO workspace | Dependency source | Decision |
|---|---:|---:|---|
| Report / report-extension columns | 0 (all 14 reports `ProcessingOnly`) | 22,542 | F1 |
| Query columns / filters / `DataItemLink` | 2 / 0 / 1 | 1,339 / 267 / 171 | F1 |
| XMLport field elements / attributes | 0 / 0 | 1,535 / 293 | F1 |
| Report `DataItemLink` / `DataItemTableView` / `RequestFilterFields` | 0 / 3 / 17 | 407 / 1,940 / 652 | F1 |
| `SourceTableView` / `SubPageView` / `RunPageView` | 22 / 1 / 8 | 584 | F1 |
| Field groups / `DataCaptionFields` / `SumIndexFields` | 7 / 18 / 0 | 370 / — / 177 | F1 |
| Table keys | 104 | 4,043 | already answered (`declaredKeys`); unchanged |
| Page-extension `modify(Control)` | 116 | — | **out**: names a control, not a field; the control's base-page row is the reference |
| `CaptionClass` | 23 | — | **out**: a run-time expression; named in `notSearched` |
| Report layouts (RDLC, Word, Excel) | — | — | **out**: they name report columns, not fields |

## 4. Resolution rules

The lowerer records each reference **as written**, relative to its scope; it does no
resolution (`al-syntax` stays syntax only). One engine resolver turns rows into `Table.Field`
for both commands (principle 19).

### 4.1 The row the lowerer writes

`ObjectDecl::declared_refs: Vec<DeclaredFieldRef>`, document order, every `#if` arm included:

```text
DeclaredFieldRef {
    kind:   DeclRefKind,       // 4.3
    target: RefTarget,         // how the table and field are named, see below
    holder: String,            // the table field, control or link's own name, as written
    detail: DeclRefDetail,     // CalcFormula function; TableRelation branch k of n and the
                               // condition text; link kind and side; the where-value form
    via:    Via,               // columns: Rec | Bare | Variable(V) | InExpression | InCallArgument
    conditional: bool,         // in an `#if` arm (the ObjectProperty rule, B2)
    origin: Origin,            // the node that names the field: the where_condition's field or
                               // value, the link_value, the page_field source (or the member
                               // expression inside it), the calc_field_reference, the qualified_name
}
RefTarget =
    Host { field }                      // the declaration's own table (the table field's table,
                                        //   the page's source table)
  | Dotted { segments: Vec<String> }    // a CalcFormula / TableRelation target, every segment
                                        //   unquoted, nothing split
  | Variable { var, field }             // V.F in a column
  | LinkedPage { page, field }          // the left side of SubPageLink (page = the part's
                                        //   target) or RunPageLink (page = the action's RunObject)
  | Unread { text }                     // a value the lowerer cannot read (an `#if` inside the
                                        //   value, an unknown shape): counted, never dropped
```

### 4.2 From a row to `Table.Field`

1. **The host table.** A table's own; a table extension's target; a page's `SourceTable`; a page
   extension's base page's `SourceTable` (base page found by name, as `flow_fields` does for an
   extension's shared `Rec`); a request page's `SourceTable` (most have none: then a bare name
   is never a field, probe P1f).
2. **Dotted targets.** For `sum`/`average`/`min`/`max`/`lookup` the last segment is the field and
   the rest name the table (with any namespace). For `count`, `exist` and a `TableRelation`
   target, the resolver tries both readings: all segments as a (namespace-qualified) table (for a
   relation: its primary key, rule 5), or all but the last as the table and the last as its
   field. Exactly one reading resolves → that one. Both resolve → a candidate
   (`target-reading-ambiguous`), both listed. Neither → no row for an asked `F` (a table not
   loaded is not the asked table, 4.4); a reading that may still apply with a package missing
   keeps the row a candidate (`field-list-incomplete`), and the census lists the rest as
   `table-not-resolved`. Table lookup by number or name
   reuses `flow_fields`' `Tables` (its "more than one loaded table" reason).

   **What that lookup can and cannot tell (N3).** `Tables` keeps no namespace: a qualified name
   is looked up by its table segment alone. So the "all segments as a table" reading resolves
   whenever the **last** segment names a loaded table, whatever the leading segments are. A
   `T.F` target whose field name `F` is also the name of some loaded table therefore resolves
   both ways and is reported `target-reading-ambiguous`, although the compiler reads it as
   `T.F` (probe P6c: a leading segment is a namespace only when it is a whole declared
   namespace; `Ns."P One"` under `namespace Probe.Ns` is AL0185 "Table 'Ns' is missing"). This
   is a candidate, never a wrong match (principle 5). The engine census (9.1) counts this reason
   on CDO; if it is not rare, the fix is to keep each table's declared namespace in the model
   and accept the namespace reading only when the leading segments equal it, filed as its own
   task with the count.
3. **The field.** By name on the resolved table, compared the AL way (`field_touches::field_key`),
   over the table's fields with **extension fields merged** (`merge_extension_fields`), system
   fields included.
4. **A bare column name** (probes P1a–P1f, alc 18.0.41; Windows confirmation pending):
   - in a page or page extension, a bare name in a column binds the source table's field when
     the table has one, even when the object declares a global or procedure of that name and
     even over a built-in (`Today`, `UserId`); the AL0604 warning on the column's own line
     confirms the `Rec` binding (P1a line 33; P1c line 31, with the extension's global a
     Codeunit, so no other binding could compile);
   - a bare name that is no field of the source table is a variable, procedure or built-in: no
     row (a procedure named without brackets is a call, probe P1b, so its body is code);
   - in a request page with no `SourceTable`, a bare name is never a field (P1f);
   - **`NoImplicitWith` is read in this landing, for this resolver only (N1).** The resolver
     reads one key, the app's `features` list, from the workspace `app.json` and from each
     dependency's manifest. When the app declaring the column lists `NoImplicitWith`, a bare
     column name gives **no row**: it never binds to `Rec` (P1e: a bare field name is AL0118, a
     bare name equal to a global binds the global). Without the key the rules above apply.
     Reading it avoids a false row at the cost of one manifest key. The code walk is not
     changed here: card F4 applies the same reading there. None of CDO, DO Cloud or the 11 CDO
     dependency manifests declares it, so CDO moves nothing.

   This is NOT the code walk's rule: `ir_walk.rs` `declared_names` lets every global and
   procedure shadow the field. alc says the field beats a same-named global in a page's code, a
   page extension's code and a `TableNo` codeunit's `OnRun`, and beats a procedure in a page's
   code; the table global wins in a table's code; a routine's local beats the field (P1a,
   P1a-local, P1c, P1d). So the walk is right for locals and for table globals and wrong for the
   other three contexts: a code-side defect, filed as finding F3, not fixed here. The resolver
   introduces one precedence function per object kind and context (column, code), written from
   the probes, which F3 then reuses (principle 19); this task changes no code-side answer.
5. **`TableRelation` to a table only.** The relation is to the target table's primary key. With
   a one-field key the row is the key field, `detail.implied = primary-key`. With a key of two or
   more fields the row is a **candidate** (`relation-key-field-not-decided`) for every key field:
   alc accepts such a relation on Code, Date and Integer fields alike (probe P3), so compiling
   cannot say which field is meant. The BC sidecar probe (and a Windows Cronus confirmation before
   it is recorded as a platform fact, per CLAUDE.md) is pending under the owner's wind-down
   (card F6); until then the candidate stands.
6. **Where conditions** (`CalcFormula`, `TableRelation`; probe P5). In `X = <value>`:
   - `X` is a field of the target table: kind `…-filter`;
   - the value forms `field(Y)`, `field(upperlimit(Y))`, `field(filter(Y))` and
     `field(upperlimit(filter(Y)))` all name `Y`, a field of the **host** table (often a
     FlowFilter): kind `…-filter-value`, `detail.form` keeps which form;
   - `const(…)` and a literal `filter(<> '')` name no host field: only the `X` row.
7. **`SubPageLink` / `RunPageLink`** use the same value forms. `X` is a field of the linked page's
   source table (`link-filter`); `Y` a field of the host page's source table (`link-value`).
8. **Conditional `TableRelation`.** Each `if (C = const(V)) <target> where(…) else …` branch gives
   its own rows with `branch k of n`; `C` is a host field (`table-relation-condition`).
9. **Table-extension `modify(F) { TableRelation = … }` and page-control `TableRelation`.** Every
   declaration is reported as written: the base relation and the extension's, the table field's
   and the control's, each its own row. Which one the client applies at run time is not claimed
   (probe P4: both compile; runtime pending, F6). A declared reference is a declaration, so this
   needs no runtime answer.
10. **Column expressions.** The `page_field` source is lowered with the existing expression
    lowerer. The walk records every field access in it: the whole expression a field
    (`via = Rec | Bare | Variable`), a field inside a larger expression (`InExpression`), a field
    passed to a call or used as its receiver (`InCallArgument`: `Format(Rec.Amount)`,
    `Rec.Calc(Rec.F)`, probe P7). Only the callee itself is out; its body is code. A **bare**
    name anywhere inside the expression follows rule 4 exactly as a whole-column bare name does
    (P1c line 32: `Format(Amount)` binds the field over the extension's Codeunit global,
    AL0604), `NoImplicitWith` included.

### 4.3 Kinds (JSON `kind`, human word)

`column` (page or page-extension column), `request-page-column`, `calc-formula-source` (the field
a lookup/sum/min/max/average reads), `calc-formula-filter`, `calc-formula-filter-value`,
`table-relation-target`, `table-relation-filter`, `table-relation-filter-value`,
`table-relation-condition`, `link-filter`, `link-value` (`detail.link`: `SubPageLink` or
`RunPageLink`).

### 4.4 Unknown is not no (principle 5)

A row is a **candidate** (listed, counted apart, never a match, never dropped) when it names a
field spelled like `F` and:

- its host is not known: a page extension whose base page is not loaded
  (`base-page-not-resolved`);
- its table reference is not positively one name or one number (`table-not-resolved`; for an
  asked field it names no table). Revised 2026-11-27: a reference that IS one name or number and
  resolves to no table, by name or by number, is no candidate for an asked field. The asked
  table is loaded and the lookup reads such a reference as what its spelling says, a name by
  its key or a number by the object number, so a miss proves it is not the asked table. Only
  then: the rule is an allowlist (review sol r7). Every reference is typed once, from its
  spelling, and looked up by that type, never re-quoted and parsed again (review sol r9, Fable
  r9). alc 18.0.41 fixes the spelling rules: in an object reference (`SourceTable`, a `Record`
  type, a dataitem's table, `RunObject`, a part target) unquoted digits are the object number
  and quoted digits do not compile (AL0806); in a dotted target (`TableRelation`,
  `CalcFormula`) a number does not compile (AL0107), so a segment is a NAME only (`"50100".Code`
  is the table named 50100). So nothing is read both ways: a name never reads a number and a
  number never a name, for tables and pages alike (`page 50370` is page 50370, never a page
  named "50370"). One name or number means, after the model strips a namespace (`Ns."T"`,
  quote-aware): one quoted name (`"Item (Old)"`, `"Q ""X"" T"`), one plain identifier, or
  unquoted digits; or a segment of a dotted target, which the lowerer splits from the syntax
  (comments are trivia there). Where the lowerer dropped the quotes (a dataitem's table, a part
  target), digits are a number (a quoted number does not compile there) and anything else one
  name, except a dotted text, which stays a candidate (ENG-222). A quoted number in an object
  reference does not compile and stays a candidate. Anything else, a comment inside a
  `SourceTable` (`Ns./* c */ "T"`), a space or `.` outside
  quotes, a name whose quotes the lowerer dropped (`Sales Cr.Memo Header`), stays a candidate:
  a miss proves nothing about it, and it is never proof that the table lacks a field either, so
  a host like that may hold a field named like a global and still shadows it (the global's
  `V.F` is a `table-not-resolved` candidate, review sol r8).
  The old rule made such a row a candidate for every
  table's field of that name (the ENG-163 generated invariants counted 7,203 in 145 cases). The
  census, which asks about every table, still counts these rows as `table-not-resolved`;
- `SourceTable` differs between `#if` arms (`source-table-differs-by-arm`); each arm's table is
  tried, and a row is a match only when every arm resolves to `T`. A build that sets no
  `SourceTable` at all (an `#if` without `#else`, or a whole-value `#if` without one, on a page
  or a request page) is one of those arms: its columns have no host there, so a bare name or
  `Rec.F` names nothing in it and `V.F` reads the global `V` (review sol r9). The lowerer marks
  such a host (`ObjectDecl::host_table_absent`), by the one rule that also decides a link's
  `RunObject`: a property is set in every build only when it is set outside any `#if`, or in
  every arm of a chain with an `#else`, with a value in every build. A page extension's base
  page and a linked page carry their own mark;
- the base page name matches two pages in two apps (`base-page-ambiguous`), a table name matches
  two tables (`table-ambiguous`), or a dotted target resolves both ways
  (`target-reading-ambiguous`);
- `V` of `V.F` is declared in two `#if` arms with different types, or its type does not resolve
  (`variable-type-not-resolved`);
- the **linked page** of a `SubPageLink` (the part's target) or `RunPageLink` (the action's
  `RunObject`) is not resolved or not loaded (`linked-page-not-resolved`), its name matches two
  pages (`linked-page-ambiguous`), or it or its `SourceTable` differs between `#if` arms
  (`linked-page-differs-by-arm`); a `RunObject` that is not a page gives no row (there is no
  page to link). The same reason holds when some builds that hold the link run a page and others
  run another object kind or no `RunObject` at all (an `#if` chain without `#else`, or an arm
  without one): the page's field is never confirmed by a link some builds do not make. Only the
  builds that hold the link count, both for the pages it may run and for a build without one: in
  an `#if` chain with an arm holding the link, that arm alone is read, so a `RunObject` there
  runs in every such build, and a sibling arm's `RunObject` (another kind, another page, or
  none) neither downgrades the link nor adds a row for its page. A whole-value `#if` inside the
  value (`RunObject = #if X page "P" #endif ;`) is read the same way: without an `#else` whose
  every arm holds a value, some build runs no page (review sol r8);
- a relation to a multi-field primary key (`relation-key-field-not-decided`, rule 4.2.5);
- the host's field named like a variable is declared in some builds only: the host field binds
  in those, the variable in the others (`host-field-differs-by-arm`, review sol r10);
- a table or page of the name cannot be shown to be the one referenced
  (`namespace-not-decided`, review sol r10): a qualified name whose object's namespace is not
  known, an unqualified one a missing package's object in a better tier (own namespace, then
  `using`s) would take, a linked page found only so, a file whose namespace line sits only in
  an `#if` arm (§4.7, review sol r11), a `using` in an `#if` arm that changes the answer, or an
  object or field of an app outside the referring app's declared dependencies (seen only
  transitively; review sol r12, Fable r13);
- the host field may come from a table extension the extension-field merge placed nowhere (a
  name two tables share in its app's view), or placed by name with a package missing, and the
  answer differs with and without it
  (`extension-base-not-decided`, review sol r11; removed with the merge's fix);
- whether implicit `with` applies is not known: the last `#pragma implicitwith` before the
  object sits in an `#if` arm or names no known state, and the reading differs with and
  without it (`implicit-with-not-decided`, Fable r15; `#pragma implicitwith disable` in effect
  at the object's header is read like the app's `NoImplicitWith`). ENG-595: a pragma inside the
  object does not change the state (alc 18.0.41, probes `fr4/inside`, `partial`, `partial2`),
  except that a request page reads its own at its `requestpage` keyword. A report's rows all
  sit in its request page, so they read implicit `with` on when the request page's state OR
  the report's is on, off when both are off, and not known otherwise;
- the field named is `Access = Protected` and the referrer is another object
  (`access-not-decided`, Fable r16): alc allows it from the table's extensions only, and the
  engine does not resolve the referrer's `extends` for this (ENG-245). Or the builds disagree:
  `Access` is written in only some of them (an `#if` around the line, one arm of a split
  header; a build without the line has `Public`) or differs by arm, and the referrer may
  access the field in some builds and not in others (Fable r17). `Internal` (outside its app
  and the apps its `internalsVisibleTo` lists, an entry counting only when its id and its
  publisher match, ignoring case, the name not read, as an alc probe shows, Fable r17) and
  `Local` (outside its own object) are decided: such a
  field, table or page is not the one named, before any tier. Except an internal *table* in a
  `TableRelation` or `CalcFormula` when no accessible table has the name: alc names it there
  with warning AL0602 only, so it counts (r17 census, 3 rows; alc probe `r17-meta-probe.sh`);
  beside an accessible table of the name the file reaches, in any namespace tier, alc takes
  the accessible one (Fable r18, r19; `r18-calc-probe.sh`, `r19-tier-probe.sh`), and an
  accessible one it cannot reach (no `using`) hides nothing, nor does a Moved/Removed one
  (alc binds the live internal table, AL0602; Fable r20, `r20-moved-probe.sh`). The
  internal table is never certain while a package is missing: an accessible twin there would
  win (Fable r20). An internal field there is an error (AL0161, AL0186) and stays dropped;
- the resolved table's field list may be incomplete (`field-list-incomplete`), judged only by
  what the engine can see: the name resolves to a table-extension stub
  (`ModelTable::is_extension_stub`) and no real table of that name is loaded, or the snapshot
  reports a package the workspace depends on that it could not load (an extension of `T` there
  would be invisible). "Names no field of the table, so not `F`" is concluded only when neither
  holds.

Values the lowerer cannot read (`RefTarget::Unread`: an `#if` inside a value, an unknown shape)
and column expressions it cannot lower are counted (`not read`) and named in `notSearched`. An
empty section says `no declared reference observed (searched: …; not searched: …)`, never `none`
or `0` alone (`vocab::none_observed`).

### 4.5 `#if` arms

Every arm's rows are kept. A row in an arm has `conditional: true` and the human line says `(in
an #if arm)`. Two arms naming the field at one place give two rows; nothing is picked.

### 4.6 Where the rows live, per mode (findings r1-1, r1-2)

**One holder: the IR, projected into the model.** `ObjectDecl::declared_refs` is lowered for
every source file. Model assembly copies each object's rows onto `ModelObject::declared_refs`
(raw, unresolved), for workspace objects and, in cross-app mode, for every object of every
required dependency source app (2.3: those objects are already in the model). The session row
cache keeps them with the other projected rows. `ObjectNode` and the pack do **not** hold them:
no `PACK_SCHEMA` bump for the rows, nothing in the LSP's own graph (the bump to 26 is Fable
r16's object `Access`, 2.3).

| Mode | Declared references searched | `notSearched` adds |
|---|---|---|
| default cross-app (`FULL`) | workspace + every required dependency source app | symbol-only apps (count), F1 kinds |
| `--low-mem` (`ON_DEMAND`) | the same answer: rows come from the re-parsed trees or the row cache | the same |
| `--single-app` | workspace only | `dependency-declarations` ("single-app: dependency objects are not in the model") |
| LSP's own build (`LIGHT`) | never asked (it proxies field questions to the engine child, which is `FULL`) | — |

### 4.7 Symbol-only dependencies

They carry the declarations as text (2.4). The first landing does not parse them: they are named
in `notSearched` as `symbol-only-dependency-declarations` with the app count and the sentence
"their symbols carry these properties as text; not parsed yet". Card F2 adds ONE engine-side text
parser for `CalcFormula` / `TableRelation` / link values, which `flow_fields::calc_formula_table`
then also uses (r1's Q5 folded into F2: one home for the formula grammar). The baseline has one
symbol-only app (0 `.al` files, 18 KiB), so CDO loses little; other workspaces may lose more,
which is why it is labelled, not silent (principle 6).

### 4.7 Self-audit matrix (review sol r10, r11, r12; Fable r12 adversarial pass)

Every input a verdict reads, against every hazard a review round has found. A cell says
**H** (handled: the answer is right), **C** (fails to a candidate, never a match or a drop, and
why), **—** (the hazard cannot reach this input, and why), or **W** (could confirm or drop
wrongly). Each H or C cell names the code that enforces it (functions of
`src/engine/l4/declared_refs.rs` unless prefixed: `L:` the lowerer, `crates/al-syntax/src/lower/`;
`P:` the model projection, `src/program/model/workspace.rs`) and the check that exercises it (the
generated test's `(x)` checks, `generated_workspaces_keep_the_invariants`; `r12` is
`review_r12_probes`, `r12-vis` `review_r12_app_visibility`, `r12-fvis`
`review_r12_field_visibility`, `r12-sym` `review_r12_symbol_only_linked_page`); a cell
without both is W until fixed. A label names only the forms its check covers. The cells the
rounds found W are fixed (marked †, the round in brackets). One cell is W, from the grammar,
not the resolver: a part target by number (https://github.com/SShadowS/tree-sitter-al/issues/51).

"App visibility" is which app can see the object or field: an object or field of an app
outside the referring object's app's dependency closure is never the one named (`RefCtx::sees`,
`TableScope::sees`; `Model::table_scope` from the program build; a model built without one
counts every app). **C for a transitive-only app** (every App-visibility cell): the engine's
closure is transitive, but alc lets an app name only its declared dependencies' objects and what
those propagate (alc 18.0.41: A → B → C, A naming C's table is AL0185; with B's
`propagateDependencies` it compiles; probe `r13-trans`). The engine reads no
`propagateDependencies`, and a declared-only filter would drop everything an app reaches through
Microsoft's propagating `Application`, so an object or field of an app outside the referring
app's declared dependencies (implicit Microsoft-tier ones included, and through a propagating
dependency its own: Application and Base Application, whose BC 28.1 manifests carry
`PropagateDependencies="True"`, a fixed list `PROPAGATING_APPS` until the loader keeps the flag;
`TableScope::sees_directly`, `RefCtx::sees_directly`) is never proof: a lookup is `namespace-not-decided` (`Lookup::Unchecked`),
a field a maybe (`Unsure::holds`), the asked field `namespace-not-decided` in `judge`
(`review_r13_transitive_visibility`). Card `ENG-163-followup-visibility-declared-dependencies`
(engine lane: the program resolver shares the closure; reading propagation makes these exact).

| Input | Access (`Internal` / `Local` / `Protected`) | Conditional (in an `#if` arm) | Absent in some build | Missing package | Namespace | App visibility | Escaped quote | Digits / id | Commented text | Multi-arm |
|---|---|---|---|---|---|---|---|---|---|---|
| Asked table / field | H †[r16] `judge`: an asked field the referrer may not access (`RefCtx::field_access`) is not the one named; `Protected` from another object C `access-not-decided` · `review_r16_access` | H †[r14] a table declared once per arm under another name, or a field only another copy declares: the selectors read every copy (`resolve_table_selector_in`, `query touches`' field lookup, `explain::find_field`) · r14 `n1.al` by both names | — | H `holds` (incomplete is a maybe) · (b), (c), (s), (d) | — the CLI names the asked table | H †[r12] `judge`: an asked field of an app the referrer cannot see is not named · r12-fvis | H `ObjRef::token`/`spelled` keys · (n) escaped forms | H `ObjRef` · (x1), (z) | — | — |
| Host `SourceTable` (page, request page) | H †[r16] `Tables::lookup` drops an `Access = Internal` table outside its app and its `internalsVisibleTo` friends, source or symbols (`TableScope::object_accessible`), before the tiers · `review_r16_access` (`access/`); †[r17] a friend only by id and publisher, as alc (`build::loaded_friend`) · `review_r17_access` (`friend/`) | H `on_host`/`arm` per arm · (m), `DR Arms`; †[r14] a table renamed per arm: every copy's name finds the indexed copy (`Tables::new`) · (q15), r14 `n1.al` | H L:`every_build_sets` + `Host::Arms(_, absent)` · (y) | H `holds` · hosts `Missing`, (s) | H †[r10] `by_namespace` qualified · (v3); †[r11] tiers, unconditional `using` · (v2), (q3), (q3b); C †[r12] a `using` in an arm (both tier sets) → `namespace-not-decided` · (q8) | H †[r12] `Tables::lookup` keeps visible tables (`RefCtx::sees`) · r12-vis (a dependency's page) | H `ObjRef::spelled` · (n) escaped hosts | H `ObjRef::Id` · `ByNumber` hosts, (x1); quoted digits C `spelled` → `Unread` (AL0806) · none needed (not valid AL) | C `spelled` allowlist + `holds` maybe · (u), (k), `review_r8_probes` | H `on_host` · (m) |
| Host field `V` (before a global) | H †[r16] `fields_named` drops a field the referrer may not access (`Internal` outside its app and friends, `Local` from another object); `Protected` from another object a maybe (`Unsure::holds`) · `review_r16_access` (`fieldaccess/`, the friend variant); †[r17] a stale friend entry grants nothing · `review_r17_access` (`friend/`); C †[r17] `Access` in some builds only (L: the arm's `Public` added, `ModelField::access` per build) → `access-not-decided` unless every build agrees · `review_r17_access`, (q18) `ZQ`, `ZS` | C †[r10] a field in an arm: `field_in_some_builds` + `arm` two-way · (h); †[r11, r12] a split header, every arm's name a conditional field (L:`split_header_names`), two orders and three arms · (q5), r12 `s.al` both orders; †[r12] a whole object in an arm (L:`collect_objects` `in_arm`) · r12 `e1.al`, `t1.al`; †[r13] a table declared once per arm, either order: the names of every copy (`Unsure::copies`, `in_some_copies`) · (q13), r12 `t1.al` reversed, r13 `t1-rev.al`; †[r13] whatever else binds `V` without the field (a global, a base page's `protected var`, …): one rule in `arm` · (q14), r13 `p1.al` | H `precedence` (host `No` reads the global) · hosts `LoadedWithout` | H `holds` · hosts `Missing`/`Stub`, (s) | — a field has no namespace | H †[r12] `fields_named` keeps fields the referrer's app sees · r12-fvis | H `field_key` on both sides · (hq) | — | — | H `arm` per arm · (y), (m) |
| Bare column name (host field or global) | H as the host field (`fields_named`) · `review_r16_access` by the same filter | C †[r12, r13] a host field in some builds only, whatever else binds the name without it (a global, a built-in such as `Today`, a page procedure) → `host-field-differs-by-arm` (the bare branch, per-arm copies too) · (q10), (q12), r12 `Today`, r13 `p1.al` `Calc`; †[r15] `#pragma implicitwith disable` at the object's header: never the host's field (L:`implicit_with_at`, P:`mark_no_implicit_with`) · r15 `i1.al` `C2`; the last pragma before the object in an `#if` arm: `implicit-with-not-decided`; a pragma inside the object does not change the state (ENG-595), a report's rows read their request page's (on when it OR the report is on, P:`project_declared_refs`) · `cli_declared_refs` | H the host · (y) | H `holds` · (s) | — a field | H `fields_named` · r12-fvis (by the same `judge`) | H `field_key` · (n) | — | — | H `on_host` per arm · (m) |
| Host field from an extension | H the merged field keeps its `Access` (`merge_extension_fields`), then as the host field · `review_r16_access` by the same filter | C †[r12] an extension in an arm: its fields conditional (L:`collect_objects`), merged so (`merge_extension_fields` keeps `conditional`) · (q9), r12 `e1.al`; †[r13] two arms' fields under one number, a split header's names, or an extension declared once per arm: every name merges · (q11) four forms, r13 `x1.al`; †[r14] two DIFFERENT extensions in `#if`/`#else` under one number: a conditional field whose number only conditional fields hold merges as a twin, whichever object declared it (`merge_extension_fields`) · (q16), r14 `x2.al` | — | C †[r11, r12] `Unsure::of` (placed by name, package missing), in `holds` and in `judge`'s direct match → `extension-base-not-decided` · (q7) | C †[r11] `Unsure::of` (merge placed no base: a name two namespaces share) → `extension-base-not-decided` · (q4b) | H †[r12] `fields_named`: an extension of an app the referrer cannot see adds nothing · r12-fvis | — | H the merge binds a number (`merge_extension_fields`, ENG-194/ENG-218) · (q4), `review_r11_probes` | — | — |
| Global `Record` type | H `Tables::lookup` · `review_r16_access` by the same lookup | — one declaration per arm: `variable-type-not-resolved` | — no global: the host field, or no compile | H `holds` · (s) | H `by_namespace` · (n), †[r10] (v4) | H `Tables::lookup` (`RefCtx::sees`) · r12-vis by the same lookup | H `spelled` · (n) escaped globals | H `ObjRef::Id` · `ByNumber` globals | C `spelled` → `Unread` · (c1) | C `var_reading` `variable-type-not-resolved` · `DR` fixture |
| Dataitem's table | H `Tables::lookup` · by the same lookup | — | — | H `holds` · (s) | H †[r11] L:`dataitem_tables_written` keeps the qualifier (the lowerer took the namespace for the table) + P:`spelled` · (d1); C unquoted qualifier → `?` unread (ENG-222) · (d2) | H `Tables::lookup` · r12-vis by the same lookup | H P:`spelled` re-quotes · (d4) | H P:`spelled` digits a number · (d3) | C `spelled` allowlist · (d2) shape | — |
| Table-extension target (`extends`) | H `Tables::lookup` · by the same lookup | — (an extension in an arm: see "Host field from an extension") | — | H stub `holds` · stub cases, (a), (s) | H †[r10] `ObjRef::unquoted` with `namespace.extends` · (e3) | H `Tables::lookup` · r12-vis by the same lookup | — `extends` texts are logical names | H †[r10] `ObjRef::unquoted` · (e1), `review_r10_probes` | — trivia | — |
| Page-extension base (`extends`) | H `find_page` drops an internal page outside its app and friends · by the same filter as the link target | — | H `page_tables` absent mark · (y) via base | H `find_page` + `holds` · (s) | C †[r10] `find_page` uncertain → `Host::Unresolved` · (e) cases | H †[r12] `find_page` keeps visible pages · (code; no separate check: the same filter as r12-vis) | — | H †[r10] `find_page` by number · (e2), `review_r10_probes` | — | H through the base page · (y) |
| Link target (`RunObject` page) | H †[r16] `find_page` drops an internal page outside its app and friends · `review_r16_access` (`"Acc P"`: the public twin's table) | H L:`values_of` the link's arm · (p), (o) | H L:`every_build_sets` · (p) whole-value, sibling arms | H `linked_page` · (p) in every workspace; †[r11] an uncertain page is a candidate · (q2) | H `find_page` + `by_namespace` · (p) qualified spellings, (q2) | H †[r12] `find_page` keeps visible pages (as above) | — | H `find_page` by number · (p) `page N`, (x2); quoted digits C (AL0806) | C `spelled` → `Unread` → `linked-page-not-resolved` · (c2) | H `linked_page` · (p), (o) |
| Part target | H `find_page` · by the same filter | — split parts give one target per arm | — | H `holds` · (s) | H `ObjRef::unquoted` + `find_page` · (p2) | H `find_page` (as above) | — | **W** (grammar): tree-sitter-al `88bb6871` parses `part(X; 50162)` as an ERROR that swallows the NEXT object, though alc compiles it (probe r11b-part-number); tree-sitter-al #51, the resolver's `ObjRef::unquoted` reads digits once it parses | — trivia | H split parts · `DR` fixture |
| Linked page's `SourceTable` | H `Tables::lookup`, read in the linked page's own app · by the same lookup | H the page's rows · (p) | H its `host_absent` · (p) | H `holds` · (s) | H †[r11] P: rows for every page with a `SourceTable`, read in its own namespace · (q1), `review_r11_probes`; C †[r12] a symbol-only page (no `using` list): its own namespace not known (`ctx_of`) · r12-sym | H `Tables::lookup` · r12-vis by the same lookup | — | H as host · (x2) | C `spelled` → `Unread` · (c3) | H `linked-page-differs-by-arm` · (p) |
| Dotted segment (target table) | H `Tables::lookup` + `fields_named` · by the same filters; †[r17] in a `TableRelation` or `CalcFormula` an internal table counts when no accessible one has the name (alc AL0602 only, `RefCtx::metadata`); †[r18, r19] an accessible one the file reaches wins, in any tier; one it cannot reach hides nothing (`RefCtx::pick_accessible`: the tiers over the accessible tables, then over the internal ones); an internal field does not count · `review_r17_metadata_access` (twin, no `using`, global), census r17 (3 rows) | — a row per arm | — | H `readings` + `holds` · (s), (z) | H †[r10] `lookup_name` qualifier · (v1), (n) qualified forms, fixture respellings; †[r15] a Moved/Removed copy (its file in an `#if` arm, so its namespace not known) beside a live one: the resolver's "gone" rule (`TableScope::retain_live`) before the tiers · `review_r15_moved_table`; C the only table of the name, its declaration in an `#if` arm (namespace not known): `namespace-not-decided`, since another build may lack it (`by_namespace`'s unknown-namespace hit) · `review_r15_moved_table` (`R2`), census r15 (8 rows) | H `Tables::lookup` · r12-vis by the same lookup | H `ObjRef::token` · (n), `review_r9_probes` | H `lookup_name` a name only (AL0107) · (z) | — trivia | — a row per arm |
| Formula source / relation field (last segment) | H `fields_named` · by the same filter | — a row per arm | — | H `holds` · (s); †[r15] an AL system field (`SystemId`, `SystemCreatedAt`, …) every table has but no field list carries: present (`is_system_field`, the model's `SYSTEM_FIELDS`) · `system_fields_are_never_no_field` | — | H `fields_named` · r12-fvis by the same check | H `field_key` · (n) | — | — | — |
| `where` field (filter left side) | H `fields_named` · by the same filter | — a row per arm | — | H `holds` · (s) | — | H `fields_named` (as above) | H `field_key` · (n) | — | — | — |
| Key field (relation to a table alone) | as its table | C †[r11] `primary_key` on a conditional key (L:`key_members` flag, `ModelKey::conditional`; †[r12] every key of an object in an arm) → `relation-key-field-not-decided` · (q6), r12 `t1.al` | — | H `holds` · (s) | as its table (dotted segment) | as its table | H `field_key` · (n) | — | — | C †[r11] as Conditional · (q6) |
| `field(X)` value (host field) | H as the host field | — the value is the linking page's host field, read as the host (a bare name in an arm: the bare-name row) | H the host · (y) | H `holds` · (s) | — | H as the host | — | — | — | H the host · (m) |

How the † cells were fixed: a field in an `#if` arm is `FieldDecl::conditional`
(`ModelField::conditional`), and a host whose `V` is conditional reads both builds (one with
the host field, one with the global) and confirms only when they agree
(`host-field-differs-by-arm` otherwise). Each source object carries its file's namespace and its
`extends` qualifier (`ModelObject::namespace`); a qualified reference keeps only tables and pages
of that namespace, and one whose namespace is not known is `namespace-not-decided`. A
symbol-only object's namespace is known too: the symbol loader already walked
`SymbolReference.json`'s `Namespaces[]` nodes for their objects, and now keeps their `Name`s as
the object's namespace (`AbiObject::namespace` → `ProjectedObject` → `ModelObject`), so a
qualified reference to a base-app table is checked, not left a candidate. An unqualified name takes a table of the file's own
namespace first (alc 18.0.41: own beats `using`, two `using`s holding the name are AL0275), so a
missing package may hold such a table when the hit is not in the file's own namespace: then
`namespace-not-decided` too. An `extends` target is typed like any reference whose quotes are
gone: digits are a number.

Round 11 (sol r11, Fable r11), each case probed with alc 18.0.41 (probes under
`/work/.al-sem/tools-notes/eng163/`):

- **Visibility by namespace** (`by_namespace`). A file with a namespace sees its own namespace
  (tier 0), its `using`s (tier 1) and the global namespace (tier 2), nothing else (AL0185,
  AL0132: probe r11-using, r11-global). The best tier wins; two `using`s holding the name are
  AL0275. With a package missing, a hit outside tier 0 is uncertain (the package may hold a
  better tier). A file with no namespace sees every namespace in one tier and ignores `using`s
  (AL0789; a global `X` beside `B.X` is AL0275, probe r11-xapp), so a missing twin anywhere
  makes the reference not compile: its hit stays certain. Fable r11 asked to drop this
  exemption; the probe says the hit is the only compiling answer, so it stays. A file whose
  `namespace` line sits only in an `#if` arm has no known namespace
  (`ObjectDecl::namespace = None`): its lookups are uncertain.
- **Linked page with no rows.** The projection now keeps every page with a `SourceTable`, so its
  typed host is known whether or not the page writes any reference (q1).
- **Uncertain linked page** (`linked_page`). A page found only uncertainly (by namespace, with a
  package missing) gives `namespace-not-decided` for any answer, a `No` included (q2).
- **Host field from an extension** (`Unsure`). The extension-field merge binds `extends
  <number>` by number (ENG-194/ENG-218: `m.al` merges right, q4) but a name without its
  namespace (card `ENG-163-followup-extension-field-base`). An extension it placed nowhere (two
  tables of the name in its app's view) makes every table its target may name a maybe for a
  missing field (q4b); with a package missing, the fields of an extension placed by name are a
  maybe (its true base may be in that package). Where that changes the answer (with and without
  the field), the reference is `extension-base-not-decided`. Removed when the card lands.
- **Split field header and conditional key** (lowerer). A field whose header is split by `#if`
  is conditional (q5); a key declared in an `#if` arm, split, or with a grouped member list is
  `ModelKey::conditional`, and a relation to that table alone is
  `relation-key-field-not-decided` (q6).

Round 12 (sol r12, Fable r12 and its adversarial pass; probes under
`/work/.al-sem/tools-notes/eng163/r12-probe/` and `adv-r12/`, each compiling with alc 18.0.41):

- **A mismerged extension field confirms directly** (`judge`). `Unsure` reached `holds` and the
  receiver precedence, not `judge`'s direct match on `Rec.X`: a field from an extension the
  merge placed by name with a package missing is now `extension-base-not-decided` there too
  (q7).
- **App visibility** (`RefCtx::sees`, `TableScope::sees`, `Model::table_scope`). Tables, stubs
  and pages a lookup finds are kept only when the referring object's app sees their app (its
  dependency closure), before the namespace tiers; a field (merged from an extension) counts
  only when the referring app sees the extension's app (`fields_named`), in `holds`, the host
  checks and `judge`. A model built without a program build counts every app.
- **A `using` in an `#if` arm** (`ObjectDecl::using_namespaces_in_arms`,
  `ObjectNamespace::usings_in_arms`). The tiers are worked out with and without those `using`s;
  when the best tier's objects differ, both are kept and the lookup is uncertain
  (`namespace-not-decided`, q8).
- **Every arm's header of a split field** (L:`split_header_names`): one conditional field per
  name, sharing the first arm's number, type and body, so a name only a later arm declares is in
  the model and shadows (q5 in two orders and three arms; `s.al` in both orders).
- **An object inside an `#if` arm** (L:`collect_objects` `in_arm`): every field and key of it is
  conditional, so a table extension behind a feature symbol or a table declared once per arm
  never makes the host field certain (q9, `e1.al`, `t1.al`).
- **A bare column name** over a host field some builds lack: `host-field-differs-by-arm` (q10,
  `e1.al`'s `Flag`; since r13 whatever the other binding is, below).
- **A symbol-only linked page** keeps its namespace but not its file's `using`s: its own
  namespace counts as not known when its source table is looked up (`ctx_of`;
  `review_r12_symbol_only_linked_page`).
- **Which package is missing.** While `Model::dependency_package_not_loaded` holds, the section
  names the `dependencies` warnings (`packagesNotLoaded` in JSON, the not-searched sentence in
  text), so the candidates it causes are explained. Fable's alc-built two-app probe was counted
  "package missing" by the engine; the likely cause is the loader's implicit platform-tier
  dependency on System Application (`dependencies::MS_PLATFORM_TIER`), which a probe's package
  folder lacks; the output now names it, and the count on CDO is taken before landing.
  Confirmed by a probe (card `ENG-163-followup-platform-implies-system-application`).

Round 13 (sol r13, Fable r13; probes under `adv-r13/`, each compiling with alc 18.0.41):

- **A table declared once per arm** (`Unsure::copies`). The lookups index one copy per id
  (`table_by_id_preferring_real`, the last real row). Every copy's field names count: a name
  some copies lack is in some builds only (`in_some_copies`: `holds` a maybe, the receiver and
  bare-name rules a candidate), in either arm order (q13, `t1.al` reversed, `t1-rev.al`).
- **Fields sharing a number in one extension's arms** (`merge_extension_fields`). The merge's
  first-wins by number kept only the first name of a split header, of two whole `#if`/`#else`
  fields, or of an extension declared once per arm. A conditional field whose number the SAME
  extension (any copy) added as a conditional field under another name now merges too; a number
  the base or another extension holds stays first-wins (q11 in four forms, `x1.al`). This is in
  the shared model (check-goldens at the build turn says whether anything else moves).
- **One rule for a host field some builds lack.** The receiver rule (`V.F`) and the bare-name
  rule no longer ask what else binds `V` (a global, a base page's `protected var`, a page
  procedure, a built-in): a reading that names the field in either build is
  `host-field-differs-by-arm` (q12 `Today` and a procedure, q14 an inherited `protected var`,
  `p1.al`).
- **Visibility is the transitive closure** (Fable r13, argued; confirmed with alc, see the
  App-visibility note above): an app seen only transitively gives candidates, not proof
  (`sees_directly`); exact once the engine reads propagation (carded for the engine lane).

Round 14 (Fable r14; probes under `adv-r14/`, each compiling with alc 18.0.41):

- **A table renamed per `#if` arm** (one id, `"New Name"` / `"Old Name"`). The lookups index
  one copy per id, so a reference by the other copy's name was silently missing. Every copy's
  name now finds the indexed copy (`Tables::new`), and the selectors read every copy: `--table`
  by any copy's name (`resolve_table_selector_in`), `--field` of a field only another copy
  declares (`query touches`' field lookup, `explain::find_field`) (q15, `n1.al`).
- **Two different extensions in `#if`/`#else` sharing a field number.** The merge took a twin
  only from the same extension. A conditional field whose number only conditional fields hold,
  under other names, now merges as a twin, whichever object declared it; a number an
  unconditional field holds stays first-wins (q16, `x2.al`).

Round 15 (Fable r15, `adv-r15/i1.al`; the CDO census sample):

- **`#pragma implicitwith disable`.** Implicit `with` was read from the app's `NoImplicitWith`
  only. The lowerer now records each object's pragma state where it starts
  (`ObjectDecl::implicit_with_off`: the last `implicitwith` pragma before the object; not known
  when it sits in an `#if` arm), and `mark_no_implicit_with` joins it with the app's feature.
  A state not known gives `implicit-with-not-decided` where the readings differ (q17, `i1.al`
  and its variants, the lowerer test `implicit_with_pragma_state_per_object`). ENG-595 changed
  two things: a pragma inside the object no longer makes the state not known (alc keeps the
  header's state; bare calls read it too now), and a report's rows, all in its request page,
  read the request page's own state (`ObjectDecl::request_page_implicit_with_off`) joined with
  the report's: on when either is on.
- **Moved tables** (the census: 604 of the 612 dependency `namespace-not-decided` rows, none
  from a missing package). Base Application keeps a `ObsoleteState = Moved` copy of each table
  it moved to Business Foundation, its file inside `#if not CLEANSCHEMA27`, so the copy's
  namespace is not known and every relation to the name was uncertain. The lookups now apply
  the resolver's own "gone" rule before the namespace tiers (one definition,
  `TableScope::retain_live`, which `SymbolTable` uses too): a Moved/Removed object gives way to
  a live one of the name (`review_r15_moved_table`).
- **Kept as candidates** (owner's coordinator decision, 2026-11-28): a table or page that is the
  only one of its name but whose namespace is not known because its declaration (its namespace
  line, or the whole object) sits in an `#if not CLEAN…` arm stays `namespace-not-decided`, even
  with every package loaded: in the other build the object may not exist, so the single hit is
  not proof. On the CDO baseline this is 8 dependency rows after r15 (Microsoft source: 5
  CalcFormula, 2 TableRelation, 1 RunPageLink).
- **System fields are fields** (found by the census: the moved-table fix turned 2 relations
  `"Reason Code".SystemId` from candidates into "names no field"). The tables' field lists do
  not carry the AL system fields every table has; a reference to one (`SystemId`,
  `SystemCreatedAt`, `SystemCreatedBy`, `SystemModifiedAt`, `SystemModifiedBy`: the model's
  one list `SYSTEM_FIELDS`) now counts as present (`is_system_field` in `holds` and
  `has_field`), so it is never a wrong "no field".

## 5. Output

Separate from runtime uses everywhere: its own JSON object, its own human block, its own counts.

### 5.1 `query touches --field`, JSON (schema 3.11.0 → 3.12.0, additive; ENG-217 took 3.11.0)

```text
payload.declaredReferences = {
  "statement": "declared references are metadata (page columns, CalcFormula, TableRelation, page links): not runtime reads or writes",
  "searched": {"workspaceObjects": {"page": 197, ...}, "dependencyObjects": {...}, "kinds": [...]},
  "notSearched": [ ... the declaration entries of payload.search.notSearched, below ... ],
  "counts": {"references": n, "candidates": m, "byKind": {...}, "candidatesByReason": {...},
             "objects": k, "notRead": r},
  "rows": [ {
      "kind": "table-relation-target",
      "object": "Table \"Y\"", "objectId": "<internal object id>", "role": "workspace",
      "holder": "Customer No.",
      "via": null,                          // columns: "rec" | "bare" | "variable" | "in-expression" | "in-call-argument"
      "site": {"file": "ws:src/Y.al", "line": 40, "column": 13},
      "conditional": false,
      "candidate": null,                    // or {"reason": "...", "tables": [...]}
      "detail": {"branch": 2, "branches": 3, "condition": "Type = const(Item)",
                 "implied": null, "form": null, "link": null}
  } ]
}
```

- `site` is the naming node of 4.1: `line` 1-based (as every other `site` in the document),
  `column` as the code sites give it. A test pins one row's line and column per kind.
- JSON rows are never folded; the fold (5.2) is text only.
- **No key removed (finding r1-9).** `payload.search.notSearched` keeps its entry kinds,
  narrowed by their `what` text: `columns` → "report, query and XMLport columns (page and
  request-page columns are searched)"; `calcformula` and `tablerelation` → present only for the
  scopes not searched (symbol-only dependency apps; with `--single-app`, dependency code), with
  that scope in `what`. New entries: `declared-kinds-not-searched` (the F1 kinds, listed),
  `symbol-only-dependency-declarations` (`apps`), `dependency-declarations` (single-app, or no
  dependency loaded: `cross_app` false), `declarations-not-read` (`values`).
- The `answer` block keeps reason `declaration-consumers-not-searched` while any declaration kind
  or scope is not searched (always, until F1 and F2), now with a `kinds` list; it stays about
  code consumers. A new `answer.declared` gives `{"references": n, "candidates": m}`.
- Rows sort by object display, file, line, column, kind.
- With `--from` (a routine's cone): declarations belong to no routine's cone. The section is
  listed in full, unchanged, labelled `not scoped by --from: declarations are not code` (my call,
  principle 6; Q2).

### 5.2 `query touches --field`, human text

A new block after the code consumers, folded to 10 rows per object and 30 in all (text only):

```text
  declared references (metadata, not runtime reads or writes): 7 in 4 objects — column 3, CalcFormula source 1, CalcFormula filter value 1, TableRelation target 2; candidates: 1 (table-not-resolved 1)
    Page "Y Card": column "Customer No." ws:src/YCard.al:23 [Rec]
    Page "Y List": column "Amount Text" ws:src/YList.al:31 [in a call argument]
    Table "Y Ledger": FlowField "Balance" CalcFormula sum source ws:src/YLedger.al:40
    Table "Y Line": field "No." TableRelation target, branch 2 of 3 (if Type = const(Item)) ws:src/YLine.al:18
  declared references searched: 290 workspace pages and page extensions, 98 tables and table extensions, 14 report request pages, dependency source of 10 apps; not searched: 1 symbol-only dependency (its symbols carry these properties as text; not parsed yet), report/query/XMLport columns and links, table views, field groups, SumIndexFields, CaptionClass
```

The bracket says how a column names the field: `[Rec]` (`Rec.F`), `[bare name]`, `[variable
V]`, `[in an expression]`, `[in a call argument]`. The code consumers' `not searched` sentence
(`search_words`) names only what is still not searched, and `not a complete rename inventory`
lists the same. No toggle keeps the old text (principle 16).

### 5.3 `explain --field`

One line after the writers, the same counts and words as 5.2; rows only under `--detail`:

```text
  declared references (metadata, not code): 7 — column 3, CalcFormula 2, TableRelation 2 (all: --detail, or alsem query touches --field …)
```

JSON: `field.declaredReferences`, the object of 5.1 (one builder). Additive keys within
`al-sem.explain/4`, as output validation V2's additions were; no schema step. The `analysis
partial (not searched: …)` header names only what is still not searched. A declared reference is
never a writer.

### 5.4 Digest, analyze, prove, impact

No change; none answers a per-field question.

## 6. Ids, fingerprints, consumers

- **Ids and fingerprints: none change.** No finding, detector, routine id or fingerprint reads
  the rows; output keys them by the object's existing id and an anchor. `cdo-before-after` must
  show 0 fingerprints added or removed and 0 detector moves (section 9).
- **MCP** (`alsem_query_touches`, `alsem_explain`): byte-for-byte CLI stdout, so the section
  appears with no front-end change; the tool descriptions in `src/mcp/tools.rs` (`never
  declaration-level consumers …`) are rewritten.
- **LSP** (`al-call-hierarchy/queryTouches`, `/explain`): proxies to the engine child; no change.
- **bc-dev-mcp** reads `alsem graph`, not these documents. Outside readers of `query.touches`
  JSON (ConTinAI, per the outside-consumers note) see new keys and narrowed `what` texts; no key
  or entry kind disappears (5.1).

## 7. Cost and declared needs

Estimates here are for planning only; the numbers that decide are measured (principle 4).

- **Rows.** CDO workspace, first-landing kinds: about 2,600 rows (1,755 columns, about 400
  CalcFormula, about 450 TableRelation, about 300 link rows). Dependency source: about 85,000
  rows (40,500 + 2,000 columns, 2,300 formulas with 6,600 where rows, 8,400 relations with about
  7,000 where rows and 2,000 conditions, about 4,200 link value pairs).
- **Stage A pays most of the dependency cost (finding r1-1).** The lowerer runs on every
  dependency file, and `FULL` keeps every dependency tree, so under `FULL` the dependency rows sit
  in the kept trees **and** in the model copy; they also enlarge the ENG-110 IR cache on disk. At
  an estimated 120–180 bytes per row that is about 20–30 MB in a cross-app resident model of about
  6.0 GB. This is measured before the task is submitted (section 9): `aldump --snapshot-memory`
  before and after, the cdo-speed memory ratio, the IR cache's size on disk, and model build
  instructions.
- **Stop rule (my call).** If the resident CDO model grows by more than 1 % or the cdo-speed
  memory ratio passes x1.01, two steps, each measured again (N4):
  1. the model copy for dependency objects moves behind a level-1 view need
     (`ViewNeeds::declared_refs`, set only by `query touches --field` and `explain --field`), not
     deleted (principle 17). Under `FULL` this recovers **at most about half** of the growth: the
     rows in the kept dependency trees stay;
  2. if that is not enough, a lowerer switch (a `BuildProfile` field joining the IR cache key)
     skips lowering dependency rows for the profiles and views that do not ask for them, so the
     kept trees carry none.

  Q1 goes to the owner with the numbers before step 1 lands.
- **Declared-needs rule 4 for `LIGHT` (lowered, then dropped with the tree): measure and
  accept.** The rows are lowered only on a pack miss (a cold or changed dependency), and the
  cost is lowering time plus short-lived memory. Accept if a cold dependency parse's
  instructions rise by at most 1 % (cdo-speed's build row, and `aldump` on a cold pack);
  otherwise add a lowerer switch (a `BuildProfile` field that joins the IR cache key and, if the
  pack ever held rows, `DepKey`). A gate costs code in the lowerer, the cache key and the tests,
  so it is added only for a measured cost (the skill's "measure before you gate").
  **As built (deviation, 2026-11-25):** the cold dependency parse measured +2.20 % instructions
  (`aldump --program-call-graph-stats`, empty cache home, IR cache off, two runs per side within
  0.01 %), over the 1 % line; the switch is not built, because the cost is a cache miss only
  (IR cache warm: model build x1.0032, rounds x0.9998) and the settled rule for this task is no
  slim switch until a measured limit asks for one. `LIGHT` and `FULL` share the ENG-110 IR cache
  today (its key is the running image and the text digest, no profile: `ir_cache::key`), so a
  profile field in that key would split the cache and lower each dependency file once per
  profile. It is added if a measured cold-start budget asks for it.
- **Level 3.** Resolution runs only on the `--field` path, once over the rows (linear,
  milliseconds). No substrate bit, no new `Plan` field.
- **Caches.** The IR codec's bytes change for an unchanged IR, so `ir_cache::IR_FORMAT` is bumped.
  The rows are not in the pack; `PACK_SCHEMA` moves to 26 for `ObjectNode::symbol_internal`
  (Fable r16), so every cached dependency pack is rebuilt once after landing (a cold pack build
  on each workspace's first run). The session row cache stores the new field with
  the projected rows.
- **Incremental session.** Editing a column or a relation is a declaration-level change (S/F);
  the refreshed model must carry the new rows. The session tests compare every refresh with a cold
  build, in both modes (`default_mode`, `low_mem`); they get a case that edits a column and one
  that edits a `TableRelation`. `aldump --session-refresh --verify` timing before and after
  (section 9).

## 8. Tests

- **Fixture** `tests/fixtures/declared-refs/ws/` (not `tests/r0-corpus/`, so r4, r2c and the l2
  snapshot do not move). A table `DR Item` with field `Code` and, per first-landing rule, one
  declaration naming it. The hand counts per kind go in the fixture header before the first run
  (principle 9). Cases:
  - columns: `Rec.Code`; bare `Code`; bare `Code` with a page global `Code` (expected: the field,
    P1a); a bare name equal to a procedure and no field (no row); `V.Code` on a record global;
    `Code + ''` (in an expression); `Format(Rec.Code)` and `Rec.Calc(Rec.Code)` (in a call
    argument); `Format(Code)` with a page global `Code` (a bare name in a call argument:
    expected the field, P1c line 32); a page-extension column; a page-extension column with an
    own global `Code` (expected: the field, P1c); a request-page column with no `SourceTable`
    (no row) and one with `SourceTable`; a second fixture app declaring `NoImplicitWith` with a
    bare column `Code` and a global `Code` (no row, P1e);
  - `CalcFormula`: one per function; `where` with all four `field(…)` forms (`Y` a FlowFilter
    in two of them), `const` and literal `filter(<> '')`; a namespace-qualified target
    (`Ns."DR Entry".Amount`) and a `count(Ns."DR Entry" …)`;
  - `TableRelation`: a field target; a one-field-key table only; a two-field-key table only
    (candidate); a three-branch conditional with `where`; a two-segment target that is a
    namespace-qualified table; a page-control relation; a table-extension `modify` relation;
  - links: `SubPageLink` and `RunPageLink` with `field(Y)`, `field(filter(Y))`, `const`; a
    `RunPageLink` whose `RunObject` page is not loaded (candidate `linked-page-not-resolved`);
  - a `T.F` relation target whose field name is also a loaded table's name (expected
    `target-reading-ambiguous`, rule 4.2.2, N3);
  - unknown: `SourceTable` differing by `#if` arm; two same-named base pages in two apps (needs
    an embedded-source dependency, as `cli_query_field`'s D-4); a table not loaded; a table name
    two apps declare; a row in an `#if` arm;
  - a symbol-only dependency with a FlowField whose formula names the field: expected NOT in the
    rows and the app named in `notSearched` (pins 4.7's label until F2).
- **An embedded-source dependency** page showing a workspace-extended field (dependency rows).
- **Through the binary** (principle 8): `tests/cli/cli_query_field.rs` and `cli_field_writers.rs`
  run `alsem query touches` and `alsem explain`, assert each case's row at its fixture line and
  column (`line_of`), the counts, the candidates with reasons, that no declared row appears in
  `fieldTouches` or the writers and no code site in `declaredReferences`, and the `notSearched`
  entries per mode (`--single-app`, default, and the `--low-mem` engine through `engine-ask`).
- **Lowerer**: `crates/al-syntax` unit tests per node shape, `preproc_conditional_table_relation`
  and `preproc_conditional_where` included, and the `Unread` row.
- **Profile test** (declared-needs rule 3): LIGHT against FULL gives identical other facts; the
  rows themselves are compared field by field on the lowered `AlFile`.
- **Discrimination proofs** (correctness guards only; each break made with Edit, the narrowest
  command, reverted, both outcomes recorded): (1) column precedence: let a page global shadow the
  field, the P1a case must fail; (2) where sides: swap host and target, the filter/filter-value
  cases must fail; (3) value forms: drop the `filter(…)` unwrap, the `field(filter(Y))` case must
  fail; (4) dotted targets: always split the last segment off as the field, the
  namespace-qualified-table case must fail; (5) call arguments: skip the call's arguments, the
  `Format(Rec.Code)` case must fail; (6) branches: keep the first branch only, the branch-3 case
  must fail; (7) candidates: resolve an ambiguous table to its first match, the ambiguity case
  must fail; (8) separation: append the declared rows to the code sites, the separation
  assertion must fail; (9) extension fields: skip the merge, the extension-field column must
  fail; (10) session: skip the rows on refresh, the session case must fail.
- **Goldens that move** (`scripts/check-goldens --regen`, inspected): the five
  `tests/cli-query-goldens/ft.*` field goldens and the two `tests/cli-explain-goldens/
  explain.field-status.*` (narrowed not-searched text, the new section), and the new fixture's.
  The CDO output goldens and the `mcp-surface` golden are table-level queries and must not move
  (grep: none asks `--field`). `l2_features.snapshot` is checked for whether it prints object
  declarations; if it does, it moves too.

## 9. CDO before / after (after the owner's wind-down ends; slot rules as usual)

1. **Engine census**: `aldump`'s `field_touches::census` gains a declared-reference census: rows
   per kind, resolved / candidate (by reason) / naming no field / not read, per role. Run in the
   CDO slot. Candidate reasons are counted one by one, `target-reading-ambiguous` (rule 4.2.2)
   and `field-list-incomplete` among them, so a reason that is not rare is seen. Each number is
   compared with section 3; the text scan now counts target segments,
   the `field(…)` value forms and `Rec` members inside calls, and every remaining difference is
   explained in the CHANGELOG.
2. **Ten sampled fields** covering the kinds (a workspace field on pages and a page extension, a
   FlowField source, a conditional-relation target, a `SubPageLink` key field, a Base Application
   field the workspace extends). Expected per-kind counts written from a hand read first
   (principle 9), then compared with both commands. Only counts go into the repo.
3. **Cost of stage A** (7): `aldump --snapshot-memory` before and after; the cdo-speed phase
   (memory ratio, build instructions); the ENG-110 IR cache size on disk before and after;
   `aldump --session-refresh <copy> --verify` timing before and after.
4. **`scripts/cdo-before-after master .`**: 0 fingerprints added or removed, 0 detector moves.
5. **`scripts/cdo-gate --only harness,l4,output`** before submit (the presubmit record).

## 10. Probes (alc 18.0.41.62505 at `/opt/al-tool`, System 28.0 symbols; Linux; Windows confirmation pending)

Each probe source is compiled **alone** by `run-probe.sh`; its raw alc output (diagnostics with
line and column, last line `exit <code>`) is saved as `probes/<name>.out` under
`/work/.al-sem/tools-notes/eng163/`, line numbers referring to `<name>.al` beside it;
`results.txt` maps each. Reading rule: only a diagnostic that is **present** is evidence of a
binding; "no diagnostic" counts only in a file that exits 0 or whose only errors are the probed
ones. Round 2's P1c code result broke that rule (an absent diagnostic in a file with unrelated
errors) and was wrong; round 3 corrects it. No BC runtime probe ran: the owner's wind-down
(2026-11-24) forbids starting the sidecar.

| Probe (raw output) | Result | Rule |
|---|---|---|
| P1a page: bare name vs same-named global, built-in, procedure (`p1a-page.out`) | AL0604 on the column lines 33 (`Ctl1`, page global `Amount: Text`), 35 (`Today`), 36 (`UserId`), 37 (`DoIt`, also a procedure): the field. Page code line 43: AL0604 + AL0122 Text→Decimal: the field over the global. Line 47: the field over the procedure | 4.2.4 |
| P1a-local: a page procedure's local named like a field (`p1a-page-local.out`, exit 0) | line 17 (local `Amount: Boolean := true`): no diagnostic in an exit-0 file: the local wins; line 21 (no local): AL0604 | F3 |
| P1b column naming a procedure without brackets (`p1a-page.out` line 38) | compiles: a call | 4.2.4 |
| P1c page extension whose global (a Codeunit) is named like a base field (`p1c-pageext.out`) | column line 31: AL0604 (the field); column `Format(Amount)` line 32: AL0604 (bare name in a call argument: the field); extension code `Amount.Run()` line 37: AL0604 + AL0132 "'Decimal' does not contain a definition for 'Run'": the extension's code binds the field too. Text-global variant `p1c-pageext-text.out`: AL0122 Text→Decimal on line 37 | 4.2.4, 4.2.10; F3 |
| P1d table code (`p1d-table.out`, exit 0) | line 11: the table global wins; line 17: the local wins | F3 |
| `TableNo` codeunit `OnRun` (`p1a-page.out` line 65) | AL0558 + AL0604 + AL0122: the field over the codeunit global | F3 |
| P1e `NoImplicitWith` (`p1e-noimplicitwith.out`, `p1e-noimplicitwith-global.out` exit 0, control `p1e-control-without-feature.out`) | with the feature: bare field name AL0118; a bare name equal to a global binds the global in column and code; the same file without the feature: AL0604 on both, AL0122 in code | 4.2.4 (N1); F4 |
| P1f request page without `SourceTable` (`p1f-requestpage.out`) | line 24: AL0118 | 4.2.1 |
| P2 report nested dataitems (`p2-report-nested.out`) | line 33 (only the outer table has the field): AL0118: innermost only; `Outer.F` lines 28, 34 compile | F1 |
| P3 `TableRelation = T`, two-field key (`p3-code.out`, `p3-date.out`, `p3-integer.out`, each exit 0) | accepted on Code, Date and Integer fields: undecidable at compile time | 4.2.5 candidate; BC pending (F6) |
| P4 table-extension `modify` relation; page-control relation over a table field's (`p4-modify-and-control.out`, exit 0) | both compile | 4.2.9 (both reported); runtime pending (F6) |
| P5 where value forms (`p5-whereforms.out`, exit 0; `p5-whereforms.SymbolReference.json`) | all four `field(…)` forms, `filter(<> '')`, `const` and a three-branch relation compile; symbols keep the text | 4.2.6 |
| P6 namespace-qualified targets (`p6-namespace.out`, `p6-namespace-1seg.out`, both exit 0) | `sum(Ns."T".F …)`, `count(Ns."T" …)`, `TableRelation = Ns."T".F` compile; with a one-segment namespace `NsX."P One"` (namespace.table) and `"P One".Code` (table.field) both compile | 4.2.2 |
| P6c partial namespace (`p6-partial-namespace.out`) | `Ns."P One"` under `namespace Probe.Ns`: AL0185 "Table 'Ns' is missing" | 4.2.2 (N3) |
| P7 column bound to `Format(Rec.Amount)` (`p4-modify-and-control.out`, `p1-p4.al` line 37) | compiles; symbols keep `SourceExpression` text | 4.2.10; 2.4 |
| query `DataItemLink = "F" = Dataitem.G` (first-round file, superseded) | compiles (value is dataitem-qualified) | F1 |

## 11. Review r1 findings and how each is handled

| # | Finding | Handling |
|---|---|---|
| 1 | stage A pays most of stage B's cost; rule 4 for LIGHT | 7: FULL holds rows in kept trees and the model, the IR cache grows; measured (9.3) with a stop rule; LIGHT: measure-and-accept with a 1 % threshold, else a lowerer switch |
| 2 | IR→model route undesigned | 2.3 read; 4.6 picks ONE holder (IR projected into the model, not `ObjectNode`/pack), answer and `notSearched` per mode |
| 3 | symbol-only dependencies carry declarations | 2.4 measured; 4.7: not parsed in the first landing, labelled; F2 adds one text parser and takes r1's Q5 |
| 4 | the lowerer cannot split a dotted target | 4.1 `Dotted { segments }`; 4.2.2 the resolver tries both readings, ambiguous → candidate; 3.1 counts segments |
| 5 | where value forms | 4.2.6 / 4.2.7: all four `field(…)` forms name a host field, a literal `filter` none; P5; fixture and proof (3) |
| 6 | bare-name rule vs `declared_names`; precedence by probe | P1a–P1f run; 4.2.4 follows alc, which disagrees with `ir_walk` for pages and `TableNo` codeunits: finding F3 (code side), F4 (`NoImplicitWith`) |
| 7 | walk a call's arguments and receiver | 4.2.10 `InCallArgument`; P7; fixture and proof (5) |
| 8 | unknown-is-not-no gaps (a)–(e) | 4.4: `source-table-differs-by-arm`, `base-page-ambiguous`, `variable-type-not-resolved` (arms), `not read` counts, `field-list-incomplete` |
| 9 | removing reasons and entries | 5.1: no key or entry kind removed; entries narrowed by `what`; new reasons; single-app reason; explain additive within `/4` |
| 10 | `[Rec]`, 1-based line, folding | 5.1 / 5.2: bracket words defined; `site.line` 1-based of the naming node, pinned by a test; fold is text only |
| 11 | P3 on BC, Windows confirmation; P4 page-control | P3 compile result recorded, runtime pending with the Windows rule stated; P4 covers both; F6 |
| 12 | query `DataItemLink` value; report dataitem-qualified column; P2 | P2 run and the query form probed; both kinds go to F1 with the rules recorded there |
| scope | first landing reduced | 1, 3.2; follow-up card F1 written |

Review r2 (revision 3):

| Point | Handling |
|---|---|
| raw probe output | every probe re-run alone; `probes/<name>.out` beside each source (10) |
| P1a AL0604 line | on the `Ctl1` column line 33 (10) |
| P1c second discriminator | the extension's global made a Codeunit: AL0604 on the `ExtCtl1` line 31; extension code binds the field too (AL0132), which corrects round 2 (10, 4.2.4, F3 card) |
| page local probe | P1a-local: the local wins in a page (10) |
| P3 variants | `p3-code.al`, `p3-date.al`, `p3-integer.al` saved with outputs (10) |
| bare name in an expression | P1c line 32; rule 4.2.4 applies inside expressions (4.2.10); fixture case `Format(Code)` (8) |
| N1 `NoImplicitWith` | read in this landing for the resolver only; F4 keeps the code walk (4.2.4; F4 card) |
| N2 "a local beats the field" | wording fixed in 10 and in the F3 card to what P1a-local and P1d show |
| N3 namespace-blind lookup | stated in 4.2.2; `T.F` with `F` a table name → `target-reading-ambiguous`; counted in the census (9.1); fixture case (8) |
| N4 stop rule | step 1 (view need) recovers at most about half under `FULL`; step 2 the lowerer switch (7) |
| minor: linked page reasons | `linked-page-not-resolved`, `linked-page-ambiguous`, `linked-page-differs-by-arm` (4.4); fixture case (8) |
| minor: `field-list-incomplete` | defined by what the engine sees: an extension stub with no real table, or a dependency package the snapshot could not load (4.4) |

## 12. Open questions

- **Q1 (owner, only if the stop rule in 7 fires).** Dependency declared references by default
  (principle 17) or behind a view need set only by the field commands? Recommendation: default,
  if the measured growth is under 1 %.
- **Q2.** With `--from`, list declared references unscoped with a label (this spec) or leave them
  out and name them in `notSearched`? Recommendation: list them; a cone does not narrow metadata.
- **Q3.** F3 (the code walk's precedence) will move code-side answers and possibly detector
  findings on any workspace with a page global or procedure named like a source-table field.
  Should it land before ENG-163, so the two sides never disagree in one release?
  Recommendation: after, as its own task with its own CDO before/after; ENG-163 does not touch
  the code side.
