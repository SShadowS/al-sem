# ENG-163: declared field references in `query touches --field` and `explain --field`

Status: revision 2, after review r1 (Fable, relayed by the orchestrator, 2026-11-24). Spec only;
nothing is implemented. Task card: `/coord/tasks/ENG-163/task.md`. Owner session on DO,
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
  `PACK_SCHEMA = 24`, `src/program/pack/mod.rs`) and kept by every profile.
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
   (`target-reading-ambiguous`), both listed. Neither → no row for `F` unless a reading names a
   field spelled like `F` on a table not loaded (candidate, 4.4). Table lookup by number or name
   reuses `flow_fields`' `Tables` (its namespace rule and its "more than one loaded table"
   reason).
3. **The field.** By name on the resolved table, compared the AL way (`field_touches::field_key`),
   over the table's fields with **extension fields merged** (`merge_extension_fields`), system
   fields included.
4. **A bare column name** (probes P1a–P1f, alc 18.0.41; Windows confirmation pending):
   - in a page or page extension, a bare name in a column binds the source table's field when
     the table has one, even when the object declares a global or procedure of that name and
     even over a built-in (`Today`, `UserId`); the AL0604 warning confirms the `Rec` binding;
   - a bare name that is no field of the source table is a variable, procedure or built-in: no
     row (a procedure named without brackets is a call, probe P1b, so its body is code);
   - in a request page with no `SourceTable`, a bare name is never a field;
   - with the app feature **`NoImplicitWith`** (read from the app manifest), a bare name never
     binds to `Rec` (probe P1e); none of CDO, DO Cloud or the 11 CDO dependency manifests
     declares it, and the engine does not read it today (finding F4).

   This is NOT the code walk's rule: `ir_walk.rs` `declared_names` lets every global and
   procedure shadow the field. alc says the field wins in a page's code and in a `TableNo`
   codeunit's `OnRun`, and the global wins in a table's code and in a page extension's own code
   (P1a, P1c, P1d). That is a code-side defect, filed as finding F3, not fixed here. The
   resolver introduces one precedence function per object kind and context (column, code),
   written from the probes, which F3 then reuses (principle 19); this task changes no code-side
   answer.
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
    `Rec.Calc(Rec.F)`, probe P7). Only the callee itself is out; its body is code.

### 4.3 Kinds (JSON `kind`, human word)

`column` (page or page-extension column), `request-page-column`, `calc-formula-source` (the field
a lookup/sum/min/max/average reads), `calc-formula-filter`, `calc-formula-filter-value`,
`table-relation-target`, `table-relation-filter`, `table-relation-filter-value`,
`table-relation-condition`, `link-filter`, `link-value` (`detail.link`: `SubPageLink` or
`RunPageLink`).

### 4.4 Unknown is not no (principle 5)

A row is a **candidate** (listed, counted apart, never a match, never dropped) when it names a
field spelled like `F` and:

- its table is not resolved: `SourceTable` missing or not loaded, base page not loaded, a name
  matching no table (`table-not-resolved`);
- `SourceTable` differs between `#if` arms (`source-table-differs-by-arm`); each arm's table is
  tried, and a row is a match only when every arm resolves to `T`;
- the base page name matches two pages in two apps (`base-page-ambiguous`), a table name matches
  two tables (`table-ambiguous`), or a dotted target resolves both ways
  (`target-reading-ambiguous`);
- `V` of `V.F` is declared in two `#if` arms with different types, or its type does not resolve
  (`variable-type-not-resolved`);
- a relation to a multi-field primary key (`relation-key-field-not-decided`, rule 4.2.5);
- the resolved table's field list is not complete: an extension of `T` sits in an app that is
  not loaded, or the table comes from symbols with fields missing (`field-list-incomplete`).
  "Names no field of the table, so not `F`" is concluded only when the list is complete.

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
no `PACK_SCHEMA` bump, nothing in the LSP's own graph.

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

## 5. Output

Separate from runtime uses everywhere: its own JSON object, its own human block, its own counts.

### 5.1 `query touches --field`, JSON (schema 3.10.0 → 3.11.0, additive)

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
  memory ratio passes x1.01, the model copy for dependency objects moves behind a level-1 view
  need (`ViewNeeds::declared_refs`, set only by `query touches --field` and `explain --field`),
  not deleted (principle 17), and Q1 goes to the owner with the numbers.
- **Declared-needs rule 4 for `LIGHT` (lowered, then dropped with the tree): measure and
  accept.** The rows are lowered only on a pack miss (a cold or changed dependency), and the
  cost is lowering time plus short-lived memory. Accept if a cold dependency parse's
  instructions rise by at most 1 % (cdo-speed's build row, and `aldump` on a cold pack);
  otherwise add a lowerer switch (a `BuildProfile` field that joins the IR cache key and, if the
  pack ever held rows, `DepKey`). A gate costs code in the lowerer, the cache key and the tests,
  so it is added only for a measured cost (the skill's "measure before you gate").
- **Level 3.** Resolution runs only on the `--field` path, once over the rows (linear,
  milliseconds). No substrate bit, no new `Plan` field.
- **Caches.** The IR codec's bytes change for an unchanged IR, so `ir_cache::IR_FORMAT` is bumped.
  The pack is untouched (`PACK_SCHEMA` stays 24). The session row cache stores the new field with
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
    argument); a page-extension column; a page-extension column with an own global `Code`
    (expected: the field, P1c); a request-page column with no `SourceTable` (no row) and one
    with `SourceTable`;
  - `CalcFormula`: one per function; `where` with all four `field(…)` forms (`Y` a FlowFilter
    in two of them), `const` and literal `filter(<> '')`; a namespace-qualified target
    (`Ns."DR Entry".Amount`) and a `count(Ns."DR Entry" …)`;
  - `TableRelation`: a field target; a one-field-key table only; a two-field-key table only
    (candidate); a three-branch conditional with `where`; a two-segment target that is a
    namespace-qualified table; a page-control relation; a table-extension `modify` relation;
  - links: `SubPageLink` and `RunPageLink` with `field(Y)`, `field(filter(Y))`, `const`;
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
   CDO slot. Each number is compared with section 3; the text scan now counts target segments,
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

Probe apps and outputs: `/work/.al-sem/tools-notes/eng163/` (`results.txt` lists each with its
file). No BC runtime probe ran: the owner's wind-down (2026-11-24) forbids starting the sidecar.

| Probe | Result | Rule |
|---|---|---|
| P1a page: bare name vs same-named global, built-in, procedure | the source table's field wins in columns (AL0604) and in the page's code (AL0122 names the field's type); a local beats the field | 4.2.4 |
| P1b column naming a procedure without brackets | compiles: a call | 4.2.4 |
| P1c page extension with an own global of a base field's name | the column binds the field (AL0604); the extension's own code binds the global | 4.2.4; F3 |
| P1d table code; `TableNo` codeunit `OnRun` | table: the global wins; codeunit: the field wins (AL0558) | F3 (code side) |
| P1e `NoImplicitWith` feature | a bare field name is AL0118; a bare global binds the global | 4.2.4; F4 |
| P1f request page without `SourceTable` | a bare name that is no global is AL0118 | 4.2.1 |
| P2 report nested dataitems | a bare column naming only the outer dataitem's field is AL0118: innermost only; `Outer.F` compiles | F1 |
| P3 `TableRelation = T`, two-field key | alc accepts it on Code, Date and Integer fields: undecidable at compile time | 4.2.5 candidate; BC pending (F6) |
| P4 table-extension `modify` relation; page-control relation over a table field's | both compile | 4.2.9 (both reported); runtime pending (F6) |
| P5 where value forms | `field(Y)`, `field(upperlimit(Y))`, `field(filter(Y))`, `field(upperlimit(filter(Y)))`, `filter(<> '')`, `const` all compile; symbols keep the text | 4.2.6 |
| P6 namespace-qualified targets | `sum(Ns."T".F …)`, `count(Ns."T" …)`, `TableRelation = Ns."T".F` compile | 4.2.2 |
| P7 column bound to `Format(Rec.Amount)` | compiles; symbols keep `SourceExpression` text | 4.2.10; 2.4 |
| query `DataItemLink = "F" = Dataitem.G` | compiles (value is dataitem-qualified) | F1 |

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
