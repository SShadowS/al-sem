# ENG-559 probe: which codeunits can `Codeunit.Run(<id variable>, Rec)` start?

BC 28.4 Linux sidecar (http://bc, instance BC), 2026-12-12. Compiled with alc 18.0.41, no errors or warnings.
Source: src/Probe.al. No test handler. Each test reports through `Error('MEASURED ...')` (red by design), or fails
with BC's own error when the run is refused (that error is the answer). The app was uninstalled (data deleted) and
unpublished after the run.

| Test | Shape | Result |
|---|---|---|
| A | `Codeunit.Run(Id, T)`, the codeunit's `TableNo` is T's table | runs: `same ran Rec.K=7` (Rec is the passed record) |
| B | `Codeunit.Run(Id, T)`, the codeunit has **no** `TableNo` | **runs**: `none ran` |
| C | `Codeunit.Run(Id, T)`, the codeunit's `TableNo` is another table | refused at runtime: `Record(71770) is not compatible with Codeunit.Run(Record(71771)).` |
| D | `Codeunit.Run(Id)` (no record) on a codeunit with a `TableNo` | runs: `same ran Rec.K=0` (an empty Rec) |

Reading:
- A run by id with a record may start a codeunit whose `TableNo` is that record's table **or a codeunit with no
  `TableNo`**. Only a codeunit with another `TableNo` is refused, with a runtime error.
- So the candidate set is: codeunits whose `TableNo` is the table, plus every codeunit without one.

What it means for the engine (ENG-559, settled): a `Codeunit.Run(<id variable>, Rec)` stays a dynamic run
(`honestDynamic`), as before. A codeunit without a `TableNo` may run on any table, including one it cannot name,
and a symbol-only codeunit's `TableNo` is not in its symbols. So narrowing the run to "the codeunits of Rec's
table" would drop real targets, and the only sound narrowing (leaving out codeunits whose `TableNo` names another
table) closes nothing. The resolution change was abandoned (kept on branch `eng/ENG-559-resolution-abandoned`).
