# ENG-139: does `RecordRef.SetTable` write its argument? Does `GetTable`? (BC probe pack, ENG-232)

Measured 2026-11-28 on BC 28.4, the kraken Linux sidecar (`http://bc`, instance `BC`, tenant `default`),
alc 18.0.41 (`src/Probe.al`, compiled clean; app 1.0.0.2). Not yet confirmed on Windows (ENG-234).

alc's symbol for `RecordRef.SetTable` has no `var` on its parameter, so the platform write table
(`src/program/resolve/platform_var_params.rs`, `var` mask) said it writes nothing. Each test seeds one row in
"PS A" (K 7, Name `seeded`) and one in "PS B" (K 9, `other`), has its own variables, and reports through
`Error()` (a red test is expected) or fails with BC's own error. Raw failure messages:

| Test | Result |
|------|--------|
| SetTableWritesItsArgument | `MEASURED control=0/ \| record=7/seeded \| variant=7/seeded \| rec2-after=0/` |
| SetTableOnAVariantHoldingAnInteger | error `Unable to convert from ...NavInteger to ...INavRecordHandle.` |
| SetTableOnAnEmptyVariant | error `...NavVariant variable not initialized.` |
| SetTableOnAVariantOfAnotherTable | error `The table IDs do not match.` |
| SetTableWithNoRow | `MEASURED no-row: 0/` (the record held 3/`before`) |
| SetTableShareTable | error `The COPY function can only be used with the shareTable argument set to true if both records are temporary.` |
| GetTableLeavesItsArgument | `MEASURED gettable: record=3/mine variant=3/mine` |
| CaughtSetTableOnAVariantOfAnotherTable (sol r2: inside a `[TryFunction]`) | `MEASURED caught-other-table: ok=No table=71662 row=9/other` |
| CaughtSetTableOnAVariantHoldingAnInteger (sol r2) | `MEASURED caught-int: ok=No IsInteger=Yes IsRecord=No` |

What follows:
- `RecRef.SetTable(Rec)` WRITES Rec: a fresh local holds the RecordRef's current row (the control stays empty).
  From a RecordRef with no row (opened, never read) it overwrites Rec with an empty row.
- `RecRef.SetTable(V)` WRITES a Variant holding a record of the RecordRef's table: V holds the row; the record
  copied into V before (`V := Rec2`) is unchanged (V held a copy).
- It never changes WHAT a Variant holds: a Variant of another table, holding an Integer, or empty, makes the
  call fail with a runtime error, and when that error is caught (`[TryFunction]`) the Variant still holds
  what it held before (the other table's row; the Integer).
- `SetTable(Rec, true)` on a non-temporary record fails.
- `RecRef.GetTable(R)` and `RecRef.GetTable(V)` leave their argument unchanged (it reads it).

For the engine:
- the fail-safe by-reference mask says `settable` may write argument 0: measured right. `gettable` is in
  `tools/gen-al-var-params/byref-overrides.tsv` (measured no write), so it keeps no by-reference bit;
- ENG-179's rule "`RecRef.SetTable(X)` loads X" (d11/d21): X gets the RecordRef's row, or an empty row from a
  RecordRef with no row; either way a well-defined state;
- `recref_flow` tracks the table a Variant holds: SetTable cannot change it (another table errors), so it is
  not in that flow's rebinding list. The literal flow's Variant type (`IsRecord`...) cannot change either,
  but the flow asks the general by-reference view, which says "may write" (sound, a little imprecise here).

Scope: one shape per case, one session, BC 28.4 Linux. `CopyArray`, `CompressArray`, `CreateInStream`,
`CreateOutStream` and the rest of `src/program/resolve/platform_byref_params.tsv` are still to measure (ENG-232).
