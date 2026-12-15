# P187 record state probe (d11/d21 cluster step 0, ENG-188 / ENG-187)

Measured 2026-12-07 on the kraken sidecar: BC 28.4 on Linux (`http://bc`, instance `BC`, tenant `default`), the
bc-dev test runner (`bcdev_test_run`), compiled with alc 18.0.41.62505 against `Microsoft_System_28.0.50197.0`.
Windows Cronus confirmation pending. Design: `/work/.al-sem/engine-notes/d11-d21-cluster/design.md` §3.2. Batch 1
(codeunit 71740): the record-level probes. Batch 2 (codeunit 71750, below): pages, report, XMLport.

Every test is red by design: it reports through `Error('MEASURED ...')`, or BC's own error is the result. Each test
seeds its own rows: `P187 T` K=1 V=10 and K=2 V=20; `P187 B` K=1 V=100; `P187 L` K=1 amounts 1 and 2, K=2 amount
4 (T's FlowField F = sum of L.Amount for the record's K). "rows" is T as stored after the operation. Raw lines:
`RESULTS.tsv`.

| probe | shape | result | what it means for the design |
|---|---|---|---|
| P1 | `Init; K := 1 (existing); Modify` | no error; row 1 overwritten with init values (V 10 → 0) | d66's class is real: silent overwrite with blanks, not an error |
| P1b | `Get(1); Init; Modify` | Init keeps the key (K=1), blanks V; Modify writes the blanks | `Init` keeps the key of the loaded row and blanks the rest |
| P3 | key 99 (no row), never loaded, `Modify` | error "The P187 T does not exist" | Modify needs the key's row to exist |
| P18 | `K := 1 (existing); V := 55; Modify`, no Init, never loaded | no error; row 1 V = 55 | d11's core shape does not fail when the row exists: Modify writes the variable's values over the stored row |
| P19 | `Get(1); Clear; Modify` | error, K = 0 does not exist | `Clear` empties the key |
| P19b | `Get(1); Clear; K := 1; Modify` | no error; row 1 blanked (V 0) | as P1 |
| P20 | `Init; V := 5; TestField(V)` | no error | reads work on the in-memory values whatever the origin |
| P20b | `Init; CalcFields(F)`, then `K := 1; CalcFields(F)` | F = 0, then F = 3 | CalcFields reads the record's in-memory key, loaded or not |
| P4 | `E.K := 1; E.V := 77` (never loaded); `RR.GetTable(E); RR.Modify` | no error; row 1 V = 77 | `GetTable` carries the source record's state |
| P4b | `RR.GetTable(E)` of an empty record; `RR.Modify` | error, K = 0 does not exist | as P19 |
| P5a | `A.Get(2); B.Get(1); A.TransferFields(B); A.Modify` | A.K = 1, V = 100; row 1 written, row 2 untouched | default `TransferFields` copies the key: A takes B's key and Modify writes B's key's row |
| P5b | `A.Get(1); B.K := 2, B.V := 200` (B never loaded); `TransferFields(B); Modify` | A.K = 2; row 2 written (200) | copies in-memory values; the row written is the source's key |
| P5c | `A.Get(2); B.Get(1); TransferFields(B, false); Modify` | A.K = 2, V = 100; row 2 written | with `false` A keeps its own key and row |
| P5d | `A.Get(2); B.K := 7, V := 300` (never loaded); `TransferFields(B, false); Modify` | A.K = 2, V = 300; row 2 written | as P5c, from an unloaded source |
| P5e | A never loaded; `B.Get(1); A.TransferFields(B); Modify` | A.K = 1; row 1 written (100) | as P5a |
| P5f | `A.K := 2` (never loaded); `B.Get(1); TransferFields(B, false); Modify` | A.K = 2; row 2 written (100) | as P5c |
| P6a-d | `A.Copy(B)` / `A := B`, B loaded (row 2) or never loaded (K = 1 set by hand), then Modify | no error; the row of B's key written with A's values | `Copy` and `:=` carry the source's state (key and values) |
| P6e | `A.Get(1); B.K := 98; A := B; A.Modify` | error, 98 does not exist | the assignment replaces A's loaded key |
| P7 | `A.Get(1); A.V := 11; if not A.Get(99) then;` | A unchanged: K = 1, V = 11 | a failed, tested `Get` leaves the record as it was (the loaded row stays, unsaved changes too) |
| P8a | `case true of F1(true): ..; F2(true): .. end` | branch 1; only F1 called | patterns run in order and stop at the first match |
| P8b | `case true of F1(true), F2(true): .. end` | only F1 called | within one branch too |
| P8c | `case true of F1(false); F2(true); F3(true)` | branch 2; F1, F2 called, F3 not | ENG-181: a later pattern runs only when every earlier one failed |
| P9 | `R.Get(1); asserterror ChangeAndFail(R)` (by var: `V := 5; Modify; Get(2); Error`) | R after: K = 2, V = 20; every row of the test gone | `asserterror` keeps the by-var variable's state at the error (the later `Get(2)` included) and rolls back the database, the test's own seeding included |
| P10 | `CalcSums(Amount)` on never-loaded L, unfiltered and `SetRange(K, 1)`; `CalcFields(F)` on never-loaded T, plain and with `SetRange(K, 2)` | 7 and 3; F = 0 and F = 0 | CalcSums needs no loaded row (it reads the filters); CalcFields uses the in-memory key, not the filters |
| P14 | `CU.Seed()` (`G.Get(1)`), then `CU.Run()`; then `Codeunit.Run(Id)` | OnRun via the instance sees G (K = 1, V = 10); `Codeunit.Run(Id)` sees K = 0 | ENG-240 (1): an instance keeps its globals into its own OnRun; `Codeunit.Run(Id)` is a fresh instance |
| P15a | by-value `RecordRef` loaded by `FindFirst` in the callee | caller sees K = 1, V = 10 | ENG-243: a by-value RecordRef shares its record with the caller |
| P15b | then the caller sets V := 12 and `RR.Modify` | row 1 V = 12 | as P15a |
| P15c | control: by-value `Record` loaded in the callee | caller K = 0 | a by-value Record is a copy |
| P15d | the caller never opens `RR`; the callee does `R.Open(T); R.FindFirst()` (added 2026-12-08, ENG-243 Fable r1 F1) | caller sees table T, K = 1, V = 10 | the callee's `Open` reaches the caller too |
| P15e | as P15d, then the caller sets V := 13 and `RR.Modify` | row 1 V = 13 | as P15d |
| P15f | the caller opens `RR` on T; the callee does `Other.Open(T); Other.FindLast(); R := Other` | caller: table T, K = 0 (not loaded) | an assignment to the parameter ends the sharing |
| P15g | the caller opens `RR` on B; the callee does `R.Close(); R.Open(T); R.FindFirst()` | caller: table B, K = 0 | `Close` ends the sharing |
| P15h | as P15g with `Clear(R)` instead of `Close` | caller: table B, K = 0 | `Clear` ends the sharing |
| P16 | `A.Get(1); A.V := 42; Message('%1', A); Format(A); StrSubstNo('%1', A)` | A still K = 1, V = 42 | ENG-182 (3): these leave the record unchanged |
| P21 | `[TryFunction]` doing `R.Get(2)` then `Error` on a by-var R; caller tests the result | false; caller R = row 2 | a TryFunction's load survives its failure |

## Batch 2: pages, report, XMLport (codeunit 71750)

Each trigger logs `<trigger> K=<Rec.K> V=<Rec.V>`: K = 0 V = 0 is an empty record, K = 1 V = 10 / K = 2 V = 20 a
seeded row. Pages run through TestPage.

| probe | shape | result | what it means for the design |
|---|---|---|---|
| P2 | `TestPage.OpenNew()`; `Rec.Modify()` (boolean form) in `OnNewRecord` | OnInit, OnOpenPage, OnNewRecord all see K = 0; `Rec.Modify()` returns false | `OnNewRecord`'s Rec is a new record with no row (`{Hollow}`); a plain `Rec.Modify()` there fails |
| P2b | enter K = 5, V = 50 on a new card, close; `Rec.Modify()` in `OnInsertRecord` | OnInsertRecord sees K = 5, V = 0 (before its insert); `Rec.Modify()` returns false; the row is inserted, then V validated on it | `OnInsertRecord`'s Rec is built, not yet stored: no row |
| P11 | card on row 1; `V.SetValue(33)`; `Act.Invoke()`; page-extension `OnBeforeValidate`, `OnAfterValidate`, `OnBeforeAction`, `OnAfterAction` | every extension trigger sees K = 1 (V = 33 after the edit) | ENG-264 (1): the page-extension field and action triggers see the page's current row |
| P12a | page variable, not running: a page procedure doing `CurrPage.SetRecord(E)` (E = row 2), then reading Rec | Rec = K 2, V 20 | `CurrPage.SetRecord` sets Rec to the given record, even on a page that is not running |
| P12b | `P.SetRecord(E)` from the caller, then a page procedure reads Rec | Rec = K 2, V 20 | as P12a |
| P13a | `Page.Run(Id, R)` with R = row 2 | OnInit, OnOpenPage and OnAfterGetRecord all see row 2 | with a record handed to `Page.Run`, Rec holds it from OnInit on |
| P13b | `P.SetRecord(R)` (row 2), then `P.Run()` | OnInit K = 0; OnOpenPage row 2 | after SetRecord, Rec holds the row from OnOpenPage on (not in OnInit) |
| P13c | `P.SetTableView(R)` (filter K = 2), then `P.Run()` | OnInit and OnOpenPage K = 0; OnAfterGetRecord row 2 | a filter alone loads nothing before the first OnAfterGetRecord |
| P13d | `TestPage.OpenView()`, no record | OnInit and OnOpenPage K = 0; OnAfterGetRecord row 1 | no row in OnInit or OnOpenPage |
| P24 | list with `OnFindRecord`/`OnNextRecord` overridden: open, `First`, `Next`, `Close` | OnFindRecord sees K = 0 (it runs before the find); OnNextRecord sees the current row; OnQueryClosePage and OnClosePage see a row (K = 2) | OnFindRecord: no row yet; OnNextRecord, OnQueryClosePage, OnClosePage: the current row |
| P22 | processing-only report, `Parent` ("P187 T") with linked `Child` ("P187 L") | OnPreReport and Parent's OnPreDataItem: K = 0; Child's OnPreDataItem and OnAfterGetRecord see the parent's current row; Parent's OnPostDataItem sees the LAST row (K = 2, V = 20) | ENG-186 (1): a child's triggers see the parent dataitem's row; a dataitem's pre trigger has no row; its post trigger still holds the last row |
| P17, P17b | request page `OnOpenPage`/`OnQueryClosePage` logging the dataitem records; `Report.Run(Id, true)` / `Report.RunModal(Id, true)` right after the test's (uncommitted) seeding | both fail at the `Report.Run` call, before any trigger or handler, with BC's generic "An error occurred and the transaction is stopped" (sidecar and Windows alike) | see P17c-g: the open write transaction, not the request page |
| P17c-e | the same call on reduced reports: a request page with no triggers (c), with a trigger touching no dataitem (d), and NO request page at all (e) | all three fail the same way | the failure needs neither a request page nor its triggers: `Run(Id, true)` (request page asked for) inside an open write transaction fails; P22's `Run(Id, false)` in the same state runs |
| P17f | P17d with `Commit()` before the call | runs: request page OnOpenPage, then the handler, then OnPreReport | root cause confirmed: a request-page run is refused while a write transaction is open, with the generic message |
| P17g | P17's own report with `Commit()` before the call | order: request page OnOpenPage, handler, OnQueryClosePage, OnPreReport, then the dataitems as in P22. In both request-page triggers `Parent` is K = 0 and `Child` E = 0 | the request page's triggers run before any dataitem has a row; `Rec` is not in scope there at all (alc: `AL0118: The name 'Rec' does not exist in the current context`) |
| P23 | XMLport import of `<T><K>5</K><V>50</V></T>` | OnBeforeInsertRecord: T = K 5, V 50, no stored row; OnAfterInsertRecord: the row exists | the table element's record in OnBeforeInsertRecord is built from the file, with no row (`{Hollow}`-like) |

## Windows Cronus run (done 2026-12-07 ~14:56Z by kraken)

Cronus28: Windows BC 28.4.53241.56590-DK, en-US, alc 30.0.47.48228 against BC 28.0 symbols, `Run-TestsInBcContainer`
(Test Runner - Isol. Disabled, 130451), app at commit 6123e4f6d. Raw output: `/work/.al-sem/eng188-cronus28-output.txt`.
- Run 1, app unchanged: all 14 tests failed before any trigger ("Sorry, the current permissions prevented the action.
  (TableData 71730 P187 T Insert ...)"): the runner applies restrictive test permissions to a codeunit without
  `TestPermissions`. Both test codeunits now declare `TestPermissions = Disabled`.
- Run 2, with that one line: the 12 methods P2-P13d, P24, P22, P23 gave the same `MEASURED` lines as the sidecar,
  character for character. P17/P17b failed the same generic way, which led to P17c-g (sidecar, above): the cause is
  the open write transaction. P17c-g were not run on Windows.

The list below is what the run was asked to confirm (kept for the record).

| probe | method(s) | why Windows | what to confirm |
|---|---|---|---|
| P2, P2b | `P2_ModifyInOnNewRecord`, `P2b_ModifyInOnInsertRecord` | TestPage trigger order and Rec state may differ from the sidecar's client | OnNewRecord/OnInsertRecord see no stored row; `Rec.Modify()` returns false there |
| P11 | `P11_PageExtTriggers` | TestPage + page extension triggers | every extension field/action trigger sees the current row |
| P13a-d | `P13a_RunWithRecord` .. `P13d_OpenNoRecord` | TestPage `Trap` + `Page.Run` | the trigger at which Rec first holds a row: OnInit (`Page.Run(Id, Rec)`), OnOpenPage (`SetRecord`), OnAfterGetRecord (`SetTableView`, none) |
| P24 | `P24_ListFindNextClose` | TestPage list navigation | OnFindRecord has no row; OnNextRecord, OnQueryClosePage, OnClosePage see the current row |
| P17 | `P17_RequestPage`, `P17b_RequestPageRunModal` | failed on the sidecar with BC's generic "An error occurred and the transaction is stopped" before any trigger logged | the request page's OnOpenPage and OnQueryClosePage run, and what `Parent`/`Child` hold there (expected: no row). If it fails the same way on Windows, the failure itself is the finding to chase (debugger: `bcdev_debug_run_tests`) |

P12a/b, P22 and P23 need no Windows run (no TestPage, no request page).

ENG-172 (b), compile-time (alc 18.0.41): a table has no `OnInit` trigger (`AL0162: 'OnInit' is not a valid
trigger for this object type`). So `Init` has no table trigger it could fire.

Settings as measured: the runner's isolation is per test method's transaction (P9's rollback removed rows the test
itself seeded before `asserterror`). `DisableWriteInsideTryFunctions` was not needed: P21's TryFunction only reads.
