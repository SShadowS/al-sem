# ENG-163: declared field references in `query touches --field` and `explain --field`

Status: revision 1, for review (Fable, sol). Spec only; nothing is implemented.
Task card: `/coord/tasks/ENG-163/task.md`. Owner session on DO, 2026-11-20.

Design principles applied (owner's design mantra, by number): 1, 4, 5, 6, 7, 8, 13, 14,
16, 17, 19, 35. Each is named where it decides something.

## 1. The problem

`alsem query touches --table T --field F` and `alsem explain --table T --field F` list the
**code** that reads, writes, filters or validates a field. They do not list the places that
name the field **outside code**:

- page and page-extension columns that show the field (`field(Ctl; Rec.F)`);
- FlowFields whose `CalcFormula` reads it, or filters on it in its `where(...)`;
- `TableRelation`s that point at it, including conditional `if (...)` relations and their
  `where(...)` filters;
- report columns, query columns and filters, XMLport field elements, page links
  (`SubPageLink`, `RunPageLink`), table views, field groups and others (section 3).

In the owner's DO session he had to find these by reading source. Today both answers already
say so (`not searched: CalcFormula, TableRelation, page/report/query/XMLport columns
(declaration-level)`), so the output is honest, but the work is left to the user.

**Goal.** Both answers list every declared reference to the field that the engine can resolve,
each with its kind and source location, in a **separate "declared references" section**. A
declared reference is metadata: it is never counted, mixed or merged with the runtime reads
and writes (principle 1: a `TableRelation` target is not a read; a page column is not a write).

**Non-goals (v1).** Table-level declared references for `query touches --table T` without
`--field` (pages whose `SourceTable` is `T`, relations to `T`): a separate question, to be filed
as its own task if wanted (principle 35). Reads that happen at run time *through* a FlowField
(`CalcFields(X)` where X's formula sums F): see open question Q4.

## 2. What exists today (read from the source, not assumed; principle 4)

### 2.1 The code path

- `src/engine/l4/field_touches.rs`: `field_touches(model, table, field, in_scope)` scans every
  routine body of the model and returns `FieldAnswer { sites, declared_keys, coverage }`.
  `NOT_SEARCHED` (three entries: `calcformula`, `tablerelation`, `columns`) and
  `search_words(cov, cross_app)` give the "searched / not searched" text, shared by both
  commands. `declared_keys` (keys holding the field) is the one declaration-level fact
  already answered.
- `src/engine/l4/effect_query_cli.rs` `render_field_touches` (about line 6472) renders the
  JSON payload (`fieldTouches`, `counts`, `search.notSearched`, `declaredKeys`, the
  `answer: unknown / no indexed consumer observed` block with reason
  `declaration-consumers-not-searched`) and the human text (the line `not a complete rename
  inventory: page and report columns, CalcFormula and TableRelation are not searched (the
  compiler finds them)`). Query schema `QUERY_SCHEMA_VERSION = "3.10.0"`.
- `src/engine/l5/explain.rs` (`FieldAnswer`, `field_json`, `field_human`): the confirmed
  writers, reference candidates and the same `search_words` sentence.
- The field path is already its own pipeline: the model is scanned only when `--field` is
  given, so no other command pays (field_touches module doc).

### 2.2 What the IR and model carry, per reference kind

The grammar (tree-sitter-al v5.4.0, `88bb6871`) gives every kind a structured node
(`page_field` with `name`/`source`, `report_column`, `query_column`, `query_filter`,
`xmlport_element`, `aggregate_formula`/`lookup_formula` with a `calc_field_reference` target,
`where_condition` with `field`/`value` and a `const`/`field`/`filter`/`upperlimit` keyword,
`simple_table_relation`, `if_table_relation`, `link_value`, `key_declaration`). What the
lowerer keeps today:

| Kind | In the IR today? | Table + field resolvable? | Source location? |
|---|---|---|---|
| Page / page-extension field control | **No.** `ObjectDecl::page_controls` holds only `part` / `systempart` / `usercontrol` (name, kind, target) | — | — |
| Request-page field control | No | — | — |
| `CalcFormula` | Raw text per `#if` arm, `FieldDecl::calc_formula` / `ModelField::calc_formula`; `flow_fields::calc_formula_table` re-parses the text for the **table only** | Table yes (text parse), field no, `where` no | **No** (the field's origin only) |
| `TableRelation` (table field, page/report control, table-extension `modify`) | **No.** Read into the property list in `lower_field`, then dropped | — | — |
| Report column | No (only `dataitems` (name, table) and `dataset_items`) | Dataitem table yes | Dataitem yes |
| Query column | Only columns **without** `Method`, as (name, table, field) | Yes | **No** |
| Query filter, `DataItemLink`, `OrderBy` | No | — | — |
| XMLport `fieldelement` / `fieldattribute` | No (text elements only, as globals) | Table element yes | — |
| `SubPageLink`, `RunPageLink`, `SubPageView`, `RunPageView`, `SourceTableView` | No (`RunObject` text only) | — | — |
| Report `DataItemLink`, `DataItemTableView`, `RequestFilterFields`, `CalcFields` | No | — | — |
| Table keys | Member names (`ObjectDecl::keys`), resolved to field ids in `ModelKey` | Yes | No |
| `SumIndexFields`, field groups, `DataCaptionFields` | No | — | — |

So apart from keys and the table of a `CalcFormula`, nothing a declared reference needs is in
the IR today. The lowerer reads all of it (`collect_properties` sees every property) and drops
it. `ModelField` has no origin at all: `explain` finds the field's declaration line by reading
the file again (`field_declaration_line`).

### 2.3 Scope rule the engine already uses for a bare name

`program/body/ir_walk.rs` `implicit_field_access`: inside an implicit record frame, a bare
identifier is a field of that record unless it is a declared name of the scope
(`scope.declared_names`). Section 4 reuses this rule (principle 14) and has it checked
against the compiler (probe P1).

## 3. Which reference kinds count: census on the pinned CDO baseline

Counted with a text scan (comments removed; property values read up to the closing `;`) over
the pinned baseline `/work/src/cdo-baseline/Cloud` (582 `.al` files: 197 pages, 93 page
extensions, 67 tables, 31 table extensions, 14 reports, 1 query, 0 XMLports), and over the
source the baseline's 11 dependency `.app` files embed (10,881 `.al` files, Base Application
included: 3,011 pages, 214 page extensions, 2,092 tables, 100 table extensions, 675 reports,
14 report extensions, 159 queries, 44 XMLports). Counts only; the source is private. The
scan is a heuristic. The implementation's census (section 9) gives the engine's own numbers,
and any difference from this table is explained there. DO (`/work/src/DO`, `b3b4459`) gives
nearly the same workspace counts (200 pages, 101 page extensions, 1,697 page columns, 101
CalcFormulas, 181 table-field TableRelations), so CDO stands for both.

| Kind | CDO workspace | CDO dependency source | In v1? |
|---|---:|---:|---|
| Page + page-extension field controls | 1,669 (1,604 + 65) | 40,497 | **in** |
| … source `Rec.F` | 306 | 31,417 | resolves directly |
| … bare name `F` | 1,237 | 3,551 | field of `Rec`, or a variable (P1) |
| … `V.F` on another variable | 19 | 1,158 | resolves when `V` is a record global |
| … a call (`GetX()`) | 97 | 590 | not a field reference; counted, see below |
| … any other expression | 10 | 3,781 | field accesses inside it, kind `column-expression` |
| Report / report-extension request-page field controls | 86 | 1,963 | **in** (same rules as page controls) |
| Report / report-extension `column` | 0 (all 14 reports are `ProcessingOnly`) | 22,542 | **in** |
| Query `column` / `filter` | 2 / 0 | 1,339 / 267 | **in** |
| XMLport `fieldelement` / `fieldattribute` | 0 / 0 | 1,535 / 293 | **in** |
| `CalcFormula` (table + table extension) | 101 (lookup 66, count 31, exist 4) | 2,285 (lookup 924, sum 692, count 359, exist 249, max 33, min 23, average 5) | **in** |
| … `where` conditions | 188 (`field()` 124, `const` 64) | 6,580 (`field()` 4,903, `const` 1,363, `filter` 314) | **in** (both sides) |
| `TableRelation` on table fields | 181 (159 + 22) | 8,430 | **in** |
| … conditional (`if (...)`) / if-branches | 21 / 41 | 763 / 1,949 | **in**, per branch |
| … target `T.F` / `T` only (primary key) | 65 / 112 | 3,407 / 5,329 | **in** (P3 for `T` only) |
| … `where` `const` / `field()` / `filter` | 114 / 40 / 19 | 4,826 / 1,715 / 371 | **in** |
| `TableRelation` on page / report controls | 16 | 1,021 | **in** (target side only) |
| Table-extension `modify(F)` with `TableRelation` / `CalcFormula` | 0 | 46 | **in** (same rules) |
| `SubPageLink` (props / `field()` refs) | 155 / 198 | 685 / 1,267 | **in** (both sides) |
| `RunPageLink` (props / `field()` refs) | 74 / 98 | 1,858 / 2,958 | **in** (both sides) |
| `SourceTableView` / `SubPageView` / `RunPageView` | 22 / 1 / 8 | 584 (page 440, XMLport 144) | **in** (`where` and `sorting` fields) |
| Report / query `DataItemLink` | 0 / 1 | 407 / 171 | **in** (both sides) |
| `DataItemTableView` / `RequestFilterFields` / dataitem `CalcFields` | 3 / 17 / 0 | 1,940 / 652 / 23 | **in** |
| Query `OrderBy` | 0 | 21 | **in** |
| Table keys | 104 | 4,043 | already answered (`declaredKeys`); unchanged |
| `SumIndexFields` (props / members) | 0 / 0 | 177 / 413 | **in**, added to the key rows |
| Field groups / `DataCaptionFields` | 7 / 18 | 370 / — | **in** |
| Page-extension `modify(Control)` | 116 | — | **out**: names a control, not a field; the control's row in the base page is the reference |
| `CaptionClass` | 23 | — | **out**: an expression evaluated at run time; named in "not searched" |
| Page / report control bound to a call | 97 + 2 | 590 + 3,546 | **out** as a declared reference: the called procedure's body is code and is already searched as code; the count is named in "not searched" |
| Report layouts (RDLC, Word, Excel) | — | — | **out**: they name report columns, not fields |
| Symbol-only dependencies (no embedded source) | — | 1 app of 11 has none | **out**: no declarations to read; named in "not searched" |

Reasons for the scope:

- Every kind the owner had to find by hand is in (page columns, CalcFormula with its filters,
  TableRelation with its conditions and filters). The other kinds are cheap once those exist:
  they use the same few node shapes (`where_condition`, `link_value`, a field name inside a
  known table scope). Leaving them out would leave the "not searched" line almost as long as
  today (principle 2: the complete answer, not the quick one; principle 13: no new layer per
  kind, one row type for all).
- On CDO the workspace has about 2,700 declared reference rows in all (section 7). XMLport,
  report column and query kinds are 0 or 2 in the CDO workspace but tens of thousands in the
  dependency source, which matters once dependency declarations are searched (section 4.6).

## 4. Resolution rules

The lowerer records each reference **as written**, relative to its scope (it does no
resolution; `al-syntax` stays syntax only). The engine resolves it against the model when a
field answer is computed. One resolver serves both commands (principle 19).

### 4.1 The row the lowerer writes

A new IR list `ObjectDecl::declared_refs: Vec<DeclaredFieldRef>`, document order, every
`#if` arm included:

```text
DeclaredFieldRef {
    kind:   DeclRefKind,   // section 4.3
    table:  TableScope,    // how the table is named, see 4.2
    field:  String,        // the field name as written, unquoted ("" read as ")
    holder: String,        // what declares it: the table field, control, column, dataitem,
                           // key or link's own name, as written
    detail: DeclRefDetail, // kind-specific: CalcFormula function; TableRelation branch
                           // index, branch count and the condition text; link side
    conditional: bool,     // the row sits in an `#if` arm (the ObjectProperty rule, B2)
    origin: Origin,        // the node that names the field (where-condition, link value,
                           // page_field, column, calc_field_reference, qualified_name)
}
```

`TableScope` is one of: `Host` (the table the declaration belongs to: the table or the
table extension's target, a page's `SourceTable`, the dataitem's table), `Named(String)` (a
table named in the text: the CalcFormula or TableRelation target), `Variable(String)` (a
record variable: `V.F`), `PartPage(String)` / `RunPage(String)` (the page a link points at,
as written in the part or `RunObject`), `DataItem(String)` (a named dataitem or table
element) and `ParentDataItem` (the link's other side). A `Rec.F` page column and a bare `F`
both record `Host`; a bare `F` also keeps a flag `bare: true` for the rule in 4.2.

### 4.2 From a row to `Table.Field`

1. **The table.** `Host` is the object's table: a table's own; a table extension's target;
   a page's `SourceTable`; a page extension's base page's `SourceTable` (base page found by
   name, as `flow_fields` already does for an extension's shared `Rec`); the enclosing
   dataitem's or table element's table (innermost first). `Named` resolves by number or by
   name with the model's existing table lookup (`flow_fields`' `Tables`, including its
   namespace rule: a qualified name gives its table segment). `Variable(V)` is `V`'s declared
   `Record T` among the object's globals (a page extension also sees its base page's
   `protected var`s). `PartPage` / `RunPage` resolve the page, then its `SourceTable`.
2. **The field.** By name on that table, compared the AL way (`field_touches::field_key`),
   over the table's fields **with extension fields merged** (the model already merges them,
   `extension_fields::merge_extension_fields`), system fields included.
3. **A bare name** (`field(Ctl; F)`, a report column `F`) is a field of the host record unless
   the object declares a variable of that name; then it is a variable, not a field reference,
   and no row is reported. This is the code walk's rule (2.3). Probe P1 checks it against the
   compiler before the implementation relies on it.
4. **`TableRelation` with a table only** (112 of 218 targets on CDO): the relation is to the
   target table's primary key. The row is reported against the primary key's field, marked
   `implied: primary-key`. Which key field it means when the key has more than one field is
   checked with probe P3 before the implementation relies on it; until then a multi-field key
   gives a candidate row (`relation-key-field-not-decided`), never a match.
5. **Where-conditions.** In `Kind(T.F where(X = field(Y)))` and `T where(X = field(Y))`, `X` is
   a field of the target `T` (kind `...-filter`) and `Y` a field of the host table (kind
   `...-filter-value`). `X = const(...)` and `X = filter(...)` give only the `X` row;
   `upperlimit(field(Y))` gives both. The same holds for `SubPageLink` / `RunPageLink`
   (`X` on the linked page's table, `Y` on the host page's table) and `DataItemLink` (`X` on
   this dataitem's table, `Y` on the parent's or the `DataItemLinkReference`'s).
6. **Conditional `TableRelation`.** Each `if (C = const(V)) T1.F1 where(...) else if ... else T2`
   branch gives its own rows with `branch k of n`. The condition's fields are host fields
   (kind `table-relation-condition`).

### 4.3 Kinds (JSON `kind`, human word)

`page-column` (page column), `column-expression` (in a column's expression),
`request-page-column`, `report-column`, `query-column`, `query-filter`, `xmlport-field`,
`calc-formula-source` (the field a lookup/sum/min/max/average reads), `calc-formula-filter`,
`calc-formula-filter-value`, `table-relation-target`, `table-relation-filter`,
`table-relation-filter-value`, `table-relation-condition`, `link-filter` and `link-value`
(SubPageLink, RunPageLink, DataItemLink; `detail.link` names which), `view` (a
`SourceTableView` / `SubPageView` / `RunPageView` / `DataItemTableView` `where` or `sorting`
field), `request-filter-field`, `calc-fields` (a dataitem's `CalcFields`), `order-by`,
`sum-index-field`, `field-group`, `data-caption-field`.

### 4.4 Unknown is not no (principle 5)

- A row whose table does not resolve (base page not loaded, `SourceTable` missing, a name
  matching no table) **and** whose field name is `F`'s is a **candidate** with its reason
  (`table-not-resolved`, `base-page-not-loaded`, `variable-type-not-resolved`), listed and
  counted apart, like the code side's `table-not-resolved` candidates. It is never a match and
  never dropped.
- A table name matching more than one loaded table (two apps) is a candidate
  (`table-ambiguous`, the candidates listed), never the first one.
- A field name that resolves to no field of a resolved table names some other field (or is
  a compile error) and is not reported for `F`; the census (section 9) counts such rows so a
  resolver bug cannot hide as "no field".
- An empty section says `no declared reference observed (searched: …; not searched: …)`,
  never `none` or `0` alone (output validation V2 wording, `vocab::none_observed`).
- A FlowField whose formula is not readable (an `#if` group inside the value, a shape the
  lowerer does not lower) gives a coverage count `formulas not read`, named in "not
  searched", never silence.

### 4.5 `#if` arms

Every arm's rows are kept (the lowerer's superset rule). A row in an arm carries
`conditional: true` and the human line says `(in an #if arm)`. Two arms naming the same field
at the same place give two rows; nothing is picked.

### 4.6 Scope of declarations searched

- **Workspace (primary app) source**: always searched.
- **Dependency source** (the `.app`s with embedded source): **recommended in v1**, because a
  Base Application field (`Customer."No."`) is shown by Base Application pages and read by its
  FlowFields too, and principle 17 says the default keeps every fact. It is staged: the
  workspace part lands first; the dependency part lands in the same task only after its memory
  and time are measured (section 7). If the measured cost is real, it becomes owner question
  Q1 rather than a silent cut.
- **Symbol-only dependencies**: not searched (no declarations to read); named in "not
  searched" with the app count.

## 5. Output

The section is separate from runtime uses everywhere: its own JSON object, its own human
block, its own counts. No code-site count includes it and no declared row includes a code
site (principle 1).

### 5.1 `query touches --field`, JSON (query schema 3.10.0 → 3.11.0, additive)

```text
payload.declaredReferences = {
  "statement": "declared references are metadata (page columns, CalcFormula, TableRelation, …): not runtime reads or writes",
  "searched": {
    "workspaceObjects": {"page": 197, "pageextension": 93, "table": 67, ...},
    "dependencyObjects": {...},            // {} when not searched
    "kinds": ["page-column", ...]
  },
  "notSearched": [
    {"kind": "symbol-only-dependencies", "apps": 1},
    {"kind": "call-bound-controls", "controls": 99},
    {"kind": "caption-class", "properties": 23},
    {"kind": "formulas-not-read", "formulas": 0}
  ],
  "counts": {"references": n, "candidates": m, "byKind": {"page-column": a, ...},
             "candidatesByReason": {...}, "objects": k},
  "rows": [ {
      "kind": "table-relation-target",
      "object": "Table \"Y\"", "objectId": "<internal object id>", "role": "workspace",
      "holder": "Customer No.",
      "site": {"file": "ws:src/Y.al", "line": 40, "column": 13},  // 1-based line
      "conditional": false,
      "candidate": null,                    // or {"reason": "...", "tables": [...]}
      "detail": {"branch": 2, "branches": 3, "condition": "Type = const(Item)",
                 "implied": null}           // kind-specific; absent keys omitted
  } ]
}
```

`payload.search.notSearched` loses the three entries `calcformula`, `tablerelation`,
`columns`. The `answer` block's reason `declaration-consumers-not-searched` goes; the
`answer: unknown / no indexed consumer observed` statement stays about **code** consumers
only, and a new `answer.declared` gives `{"references": n, "candidates": m}`. Rows sort by
object display, file, line, column, kind.

With `--from` (a routine's cone), declarations are in no routine's cone. The section is
then listed in full, unchanged, under the label `not scoped by --from: declarations are not
code` (my call, principle 6: label, never hide; see Q3).

### 5.2 `query touches --field`, human text

After the code consumers block, a new block (folded to 10 rows per object and 30 in all by
default, like the code sites; `--format json` or the existing "more" line for every row):

```text
  declared references (metadata, not runtime reads or writes): 7 in 4 objects — page column 3, CalcFormula source 1, CalcFormula filter 1, TableRelation target 2; candidates: 1 (table-not-resolved 1)
    Page "Y Card": column "Customer No." ws:src/YCard.al:23 [Rec]
    Table "Y Ledger": FlowField "Balance" CalcFormula sum source ws:src/YLedger.al:40
    Table "Y Line": field "No." TableRelation target, branch 2 of 3 (if Type = const(Item)) ws:src/YLine.al:18
  declared references searched: 290 workspace pages and page extensions, 98 tables and table extensions, 14 reports, 1 query, 0 XMLports, dependency source of 10 apps; not searched: 1 symbol-only dependency, 99 controls bound to a call (their code is searched as code), CaptionClass
```

The `searched: …; not searched: …` line of the code consumers drops `CalcFormula,
TableRelation, page/report/query/XMLport columns (declaration-level)` (`search_words`). The
line `not a complete rename inventory: …` becomes `not a complete rename inventory:
CaptionClass, report layouts and symbol-only dependencies are not searched; declared
references are listed above`. No toggle keeps the old text (principle 16).

### 5.3 `explain --field`

The field card adds one line after the writers, with the same counts and wording as 5.2, and
lists rows only under `--detail` (the card stays short):

```text
  declared references (metadata, not code): 7 — page column 3, CalcFormula 2, TableRelation 2 (all: --detail, or alsem query touches --field …)
```

JSON: `field.declaredReferences`, the same object as 5.1 (one builder). The `analysis partial
(not searched: …)` header loses the declaration-level words. The writers are unchanged: a
declared reference is never a writer.

### 5.4 Digest, analyze, prove, impact

No change. None of them answers a per-field question.

## 6. Ids, fingerprints, consumers

- **Ids and fingerprints: none change.** No finding, detector, routine id or fingerprint
  reads the new rows; rows are keyed in output by the object's existing id and an anchor, no
  new id scheme. `cdo-before-after` must show 0 fingerprints added or removed (section 9).
- **MCP** (`alsem_query_touches`, `alsem_explain`): they return the CLI's stdout byte for byte,
  so the section appears with no front-end change. The tool descriptions in
  `src/mcp/tools.rs` say `never declaration-level consumers (CalcFormula, TableRelation, page
  and report columns)`; that text is rewritten to describe the new section.
- **LSP** (`al-call-hierarchy/queryTouches`, `/explain`): proxies to the same engine child; no
  change.
- **bc-dev-mcp** reads `alsem graph` (schema `al-sem.callgraph`), not these documents: no
  change. Any outside reader of `query.touches` JSON (the memory note on outside consumers
  names ConTinAI) sees only new keys and three fewer `notSearched` entries; the schema bump is
  minor.

## 7. Build profile, declared needs, cost

Following the `declared-needs` skill:

- **Level 1 (IR / model).** Workspace rows: on CDO about 2,700 rows (1,755 controls, about
  400 CalcFormula rows, about 450 TableRelation rows, about 300 link rows, under 100 others).
  At about 100 bytes each (two short strings, a small enum, an origin) that is about 0.3 MB.
  The skill's rule: a cheap fact is a plain IR field every profile keeps, no gate (measure
  before you gate). So `ObjectDecl::declared_refs` is plain, and model assembly copies the
  workspace objects' rows onto `ModelObject` (raw, unresolved).
- **Dependency rows** (stage B): about 120,000 rows on CDO's dependency source (≈40,500
  controls, ≈22,500 report columns, ≈8,400 relations with ≈7,000 where rows, ≈2,300 formulas
  with ≈6,600 where rows, the rest smaller): at a few hundred bytes with strings, an
  estimated 15–40 MB in the cross-app model. The resident server's budget is 8 GiB
  cross-app and it runs at about 6.0 GB. This must be **measured**, not estimated, before
  stage B lands: `aldump --snapshot-memory` before and after, and the cdo-speed memory ratio.
  If dependency rows must be kept by the dependency tier (`PackedFile`), the `DepKey` /
  summary format changes (skill rule 6, `CACHE_VERSION_SUMMARY_SCHEMA` bump). If the measured
  cost is real, the rows become a `ViewNeeds` field set only by the two field commands (a
  level-1 view need), not a deletion (principle 17), and Q1 asks the owner.
- **Level 3 (the computation).** Resolution runs only on the `--field` path, inside the query
  and explain field renderers, over the rows once: linear in the row count, microseconds to a
  few milliseconds. No substrate bit, no new `Plan` field: the field path already owns its
  pipeline.
- **IR cache** (ENG-110): a new IR field changes the encoded IR, so `ir_cache::IR_FORMAT` is
  bumped in the same change.
- **Incremental session** (`program/session`): editing a page column or a `TableRelation` is a
  declaration-level change (S/F); the refreshed model must carry the new rows. The session
  tests already compare each refresh with a cold build; they get a case that edits a column.
- **Rule 3 (a skip changes no other fact)**: no profile skips the workspace rows, so nothing to
  extend in stage A; stage B's gate, if one is needed, extends the LIGHT-against-FULL tests
  with a row-by-row assertion.

## 8. Tests

- **Fixture** `tests/fixtures/declared-refs/ws/` (not `tests/r0-corpus/`, so the r4, r2c and
  l2 snapshot families do not move). One small table `DR Item` with field `Code` and, per
  kind in section 4.3, one declaration naming it: a page column by `Rec.Code`, by bare `Code`,
  a bare name that is a page global of the same name (no row expected), `V.Code` on a record
  global, a column expression; a page extension column; a request-page column; a report
  column inside nested dataitems; a query column and filter; an XMLport field element; a
  FlowField per CalcFormula function with `where` rows on both sides (`const`, `field`,
  `filter`, `upperlimit`); a `TableRelation` with a field target, one with the table only, a
  three-branch conditional one with `where`; a page-control `TableRelation`; `SubPageLink`,
  `RunPageLink`, `DataItemLink` both sides; views; `RequestFilterFields`; `SumIndexFields`; a
  field group; `DataCaptionFields`; one row in an `#if` arm; one reference to a table that is
  not loaded (candidate); one to a table name two apps declare (candidate). The fixture header
  holds the hand counts per kind, committed before the first run (principle 9).
- **An embedded-source dependency** (as `cli_query_field`'s D-4) for stage B: a dependency
  page showing a workspace-extended field.
- **Through the binary** (principle 8): `tests/cli/cli_query_field.rs` and
  `cli_field_writers.rs` get cases that run `alsem query touches` and `alsem explain` and
  assert each kind's row at its fixture line (`line_of`), the counts, the candidates, and that
  no declared row appears in `fieldTouches` or in the writers and no code site in
  `declaredReferences`.
- **Lowerer**: `crates/al-syntax` unit tests per node shape, including `#if` arms inside a
  `TableRelation` (`preproc_conditional_table_relation`) and a `where` list
  (`preproc_conditional_where`).
- **Discrimination proofs** (CLAUDE.md scope: correctness guards only), each break made with
  Edit, run with the narrowest command, reverted, both outcomes recorded: (1) the bare-name
  rule: drop the declared-name check, the page-global case must fail; (2) where-condition
  sides: swap host and target, the `filter` / `filter-value` cases must fail; (3) conditional
  branches: keep only the first branch, the branch-3 case must fail; (4) candidates: resolve an
  ambiguous table to its first match, the ambiguity case must fail; (5) separation: append the
  declared rows to the code sites, the separation assertion must fail; (6) extension fields:
  skip the merge, the page-extension column on an extension field must fail; (7) the session
  refresh: skip copying the rows on refresh, the session case must fail.
- **Goldens that move** (`scripts/check-goldens --regen`, then inspected): the five
  `tests/cli-query-goldens/ft.*` field goldens and the two `tests/cli-explain-goldens/
  explain.field-status.*` (not-searched text, the new section); the new fixture's goldens.
  The CDO output goldens (`tests/cli-output-goldens/cdo/*.query-touches.*`) and the
  `mcp-surface` golden are table-level queries and must **not** move (checked by grep: none
  asks `--field`). `l2_features.snapshot` is checked for whether it prints object
  declarations; if it does it moves too.

## 9. CDO before / after

1. **Census mode**: `aldump`'s existing `field_touches::census` gains a declared-reference
   census: rows per kind, resolved / candidate (by reason) / naming no field, per role. Run on
   CDO in the CDO slot (`scripts/cdo-slot run tools "ENG-163 census" -- …`). Each count is
   compared with section 3's text census; every difference is explained in the CHANGELOG (the
   text scan is a heuristic, so differences are expected, but each one is read).
2. **Sampled fields**: 10 CDO fields chosen to cover the kinds (a workspace field shown on
   pages and in a page-extension, a FlowField source, a `TableRelation` target with a
   conditional relation, a `SubPageLink` key field, a Base Application field the workspace
   extends). For each, the expected per-kind count is written down from a hand read first
   (principle 9), then compared with `query touches --field` and `explain --field`. Only
   counts go into the repo.
3. **`scripts/cdo-before-after master .`**: 0 fingerprints added or removed, 0 detector moves.
4. **Cost**: the cdo-speed phase of `cdo-gate` (model build instructions expected within the
   ±0.1 % band for stage A), and `aldump --snapshot-memory` before and after for stage B.
5. **`scripts/cdo-gate --only harness,l4,output`** before submit (the presubmit record).

## 10. Open questions for review

- **Q1 (owner, if stage B's measured cost is real).** Dependency declarations by default
  (principle 17) or behind a view need set only by the field commands? Recommendation: default,
  if the measured memory is under 1 % of the resident model.
- **Q2.** `TableRelation` to a table with a composite primary key: which key field does the
  relation name? Probe P3 (alc 18.0.41 at `/opt/al-tool`, or BC 28 on the sidecar) decides
  before implementation; until then a candidate row.
- **Q3.** With `--from`, list declared references unscoped with a label (this spec), or leave
  them out and name them in "not searched"? Recommendation: list them; the owner's question was
  "where is this field used", which a cone does not narrow for metadata.
- **Q4.** Runtime reads through a FlowField: `CalcFields(X)` where X's CalcFormula reads F
  reads F at run time. Today the code side counts it as a `calc` use of X, not of F. Should the
  code side gain `reads F through FlowField X` sites? That is a runtime read (the code
  section), built from this spec's `calc-formula-source` rows. Recommendation: a follow-up task
  (filed when this spec is accepted, principle 35), not v1; v1's human text names the next
  command (`FlowField X reads it: alsem query touches --field X`).
- **Q5.** Should `flow_fields` move from re-parsing `calc_formula` text to the structured rows
  (one home for the formula's table, principle 19)? The symbol-only path still has text only,
  so the text parser stays for it. Recommendation: a follow-up, not v1.

### Probes before implementation (principle 4)

- **P1** page column bare name equal to a page global's name: does the compiler bind the
  control to the variable or to `Rec`'s field? Same for a page extension and a base page's
  `protected var`, and for a request page with no `SourceTable`.
- **P2** report column bare name inside nested dataitems where an outer dataitem's table has
  the same field: innermost first?
- **P3** `TableRelation = T` with a composite primary key (Q2).
- **P4** table-extension `modify(F) { TableRelation = … }`: does it replace the base relation
  or add to it (decides whether the base row stays a reference)?
