# ENG-139: does `RecordRef.SetTable` write its argument? (BC probe pack, ENG-232)

Measured 2026-11-28 on BC 28.4, the kraken Linux sidecar (`http://bc`, instance `BC`, tenant `default`),
alc 18.0.41 (`src/Probe.al`, compiled clean). Not yet confirmed on Windows (ENG-234).

alc's symbol for `RecordRef.SetTable` has no `var` on its parameter, so the platform write table
(`src/program/resolve/platform_var_params.rs`, `var` mask) said it writes nothing. The probe seeds one row
(K 7, Name `seeded`), reads it into a RecordRef with `FindFirst`, and hands `SetTable` a fresh local record,
and separately a Variant holding a fresh record. Each scenario has its own variables. The numbers travel in
`Error()`: the red test is expected.

```
MEASURED control=0/ | record=7/seeded | variant=7/seeded | rec2-after=0/
```

- `RecRef.SetTable(Rec)` WRITES Rec: a fresh local holds the RecordRef's current row afterwards (the control,
  never handed to SetTable, stays empty).
- `RecRef.SetTable(V)` with a Variant WRITES V: read back into a record it holds the row.
- The record copied into V before (`V := Rec2`) is unchanged: V held a copy, not Rec2 itself.

For the engine:
- the fail-safe second mask (`may_write_ref_arg`, ENG-139) says `settable` may write argument 0, a record or
  Variant: measured right;
- ENG-179's rule "`RecRef.SetTable(X)` loads X" (d11/d21) is right for a RecordRef that has a row; a
  RecordRef without one hands X an empty row (a well-defined state, as `Init`), not measured here;
- `may_write_arg` (the value view) still says no, which is right for a value argument (none can be handed
  to SetTable).

Scope: one shape per argument kind, one session. `CopyArray`, `CompressArray`, `CreateInStream` and
`CreateOutStream` (the rest of ENG-139's class, `platform_byref_params.tsv`) are still to measure (ENG-232).
