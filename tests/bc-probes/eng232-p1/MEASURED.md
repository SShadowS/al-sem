# ENG-232 P1: write transactions, checked XMLport runs, CurrReport.Skip/Break/Quit (BC probe pack)

Measured 2026-11-28 on BC 28.4, the kraken Linux sidecar (`http://bc`, instance `BC`, tenant `default`), alc 18.0.41
(`src/*.al`, compiled clean, no dependencies; app 1.0.0.1). Run through the test runner: each `[Test]` is its own
transaction, rolled back after. Every test has its own variables and reports through `Error()` (a red test is expected)
or fails with BC's own error. Not yet confirmed on Windows or online (ENG-234). Server settings
(DisableWriteInsideTryFunctions, isolation defaults) were not read on this run: ENG-234 records them with the Windows
run.

## ENG-61: which operations open a write transaction; a checked `Codeunit.Run` after each (`src/Eng61.al`)

`Database.IsInWriteTransaction()` after the operation, in a fresh test; then (a separate test) `Ok := Codeunit.Run(Noop)`.

| Operation | write transaction | checked `Codeunit.Run` after it |
|---|---|---|
| (nothing) | No | ok = Yes |
| plain read (`FindFirst`) | No | |
| `Insert` | Yes | error `An error occurred and the transaction is stopped.` |
| `FindSet(true)` (even on an empty table) | Yes | error (same) |
| `LockTable` (before any read) | Yes | error (same, after LockTable + read) |
| `ReadIsolation := UpdLock` read | Yes | error (same) |
| `ReadIsolation := RepeatableRead` read | Yes | error (same) |
| `IsolatedStorage.Set` (Module scope) | Yes | error (same) |
| `Media.ImportStream` on a record not inserted | Yes | (not run) |
| `Session.LogMessage` | No | ok = Yes |

- An UNCHECKED `Codeunit.Run` with a write pending runs and returns; the write is still pending after it.
- A checked run whose callee inserts and then runs another codeunit CHECKED (refused, as above) is caught by the outer
  checked run: `ok = No`, last error the same "transaction is stopped" text.
- A checked run of a codeunit that inserts: `ok = Yes`, and no write transaction after it (committed at its end).

For the engine: the pending-write rule (`op_may_leave_write_pending`: insert, modify, delete, lock) misses
`FindSet(true)`, an UpdLock or RepeatableRead read, `IsolatedStorage.Set` and a Media import. A checked run after any
of them is refused with an error where the engine's answer says it runs (ENG-61). `Session.LogMessage` opens none.

## ENG-59: checked `Xmlport.Import` / `Export` (`src/Eng59.al`)

XMLport "PP Rows" (Direction Both) imports into "PP Row"; its `OnAfterInsertRecord` / `OnAfterGetRecord` fail on demand.

| Shape | Result |
|---|---|
| `Ok := Xmlport.Import(X, IS)`, nothing written before | ok = Yes; the row imported; NO write transaction after (committed, as a checked `Codeunit.Run` commits) |
| the same after an `Insert` (a write pending) | ok = No; the XMLport never started (empty trace); NO error raised, the caller goes on (a checked `Codeunit.Run` raises one here) |
| checked, its own trigger fails | ok = No; the row it inserted is rolled back; last error = the trigger's |
| UNCHECKED, its own trigger fails | the trigger's error reaches the caller |
| `Ok := Xmlport.Export(X, OS)`, its trigger fails | ok = No; last error `Could not process node Row. The following error occurred: ...` |
| checked export, nothing before | ok = Yes; no write transaction after |

For the engine: a checked import traps its own errors (`Ok = false`), commits on success like a checked run, and in a
write transaction is a silent `false` (no error, nothing runs). A checked export traps its errors too (ENG-59).

## ENG-74: `CurrReport.Skip` / `Break` / `Quit` (`src/Eng74.al`)

A processing-only report with data items D1 and D2 over 3 rows traces each trigger; "after-<call>" marks code after
the call.

| Call, where | What runs |
|---|---|
| none | prereport pre1 agr1:1 agr1:2 agr1:3 post1 pre2 agr2:1..3 post2 postreport |
| `Skip` in D1 `OnAfterGetRecord` (row 1) | the rest of that trigger does not run; rows 2-3 and everything after run |
| `Break` in D1 `OnAfterGetRecord` (row 1) | the rest of the trigger and rows 2-3 do not run; post1, D2 and postreport run |
| `Quit` in D1 `OnAfterGetRecord` (row 1) | nothing after it: no post1, no D2, no postreport; `Report.Run` returns normally (no error) |
| `Skip` in D1 `OnPreDataItem` | only the rest of the trigger is skipped: all D1 rows run |
| `Break` in D1 `OnPreDataItem` | no D1 rows; post1, D2, postreport run |
| `Quit` in D1 `OnPreDataItem` | nothing after it |
| `Break` in D1 `OnPostDataItem` | the rest of the trigger only; D2 and postreport run |
| `Quit` in D1 `OnPostDataItem` | no D2, no postreport |
| `Skip` / `Break` in `OnPreReport` | the rest of the trigger only; the whole dataset and postreport run |
| `Quit` in `OnPreReport` | nothing after it: no data item, no postreport |
| `Skip` in a report procedure called from D1 `OnAfterGetRecord` | the rest of the procedure AND of the calling trigger do not run; rows 2-3 run |
| `Skip` in a report procedure called from a test through a report variable, no run | runtime error `An unimplemented method was called` (NavReport.Skip) |

For the engine: all three end the trigger they run in (and a helper's calling trigger) without an error; code after
them is unreachable on that path. `Quit` also skips every later trigger, `OnPostReport` included; `Break` ends the
data item's rows (`OnPostDataItem` still runs); `Skip` ends only the current trigger (ENG-74). Not measured:
`currXMLport.Skip` / `Break` / `Quit`.

Scope: one session, one shape each.
