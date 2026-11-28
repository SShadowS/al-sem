# ENG-232 P1: write transactions, checked XMLport runs, CurrReport and currXMLport Skip/Break/Quit (BC probe pack)

Measured 2026-11-28 on BC 28.4, the kraken Linux sidecar (`http://bc`, instance `BC`, tenant `default`), alc 18.0.41
(`src/*.al`, compiled clean, no dependencies; app 1.0.0.3), test codeunits 71675 (ENG-61), 71677 (ENG-59), 71679
(ENG-74). 69 tests: 68 red by design (each reports through `Error('MEASURED ...')`, or fails with BC's own error,
which is then the result), 1 green (`Set02`, by design). The raw first line of every result is in `RESULTS.tsv`, one
line per test; a rerun elsewhere is compared by diffing that file. Two runs on the sidecar gave the same 65 lines; the
other 4 (`Imp08`-`Imp11`) changed only because the first run's keys collided (fixed, see "The test runner"). Not
yet run on Windows or online (ENG-234).

## The test runner and settings, as measured

- **Runner:** bc-dev MCP's `bcdev_test_run` (TestRunnerHub). It ignores `TestPermissions` (the codeunits declare the
  default, Restrictive): every test ran with the caller's own permissions (SUPER). No probe here depends on a
  permission.
- **Isolation: per codeunit, not per test.** A row a passing test leaves, or a test commits, is visible to the later
  tests of the same codeunit (`Set02` inserts row 990 and passes; `Set03` finds it), and not to the next codeunit
  (`Wtx15` commits row 1; codeunit 71679 then inserts row 1 without a duplicate error). A red test's own uncommitted
  writes are rolled back by its error. So every test that commits uses keys no other test of its codeunit reads.
- **TransactionModel:** no test sets one (the AL default).
- **DisableWriteInsideTryFunctions: on.** `Set01`: an `Insert` inside a `[TryFunction]` fails with "Call to the
  function 'INSERT' is not allowed inside the call to 'RootMethodScope' when it is used as a TryFunction."
- **How a commit is read back:** `asserterror Error(..)` rolls the transaction back to the last commit, so a row that
  survives it was committed. Control `Run13`: an inserted, uncommitted row does not survive it.

## ENG-61: which operations open a write transaction; a checked `Codeunit.Run` after each (`src/Eng61.al`)

`Database.IsInWriteTransaction()` after the operation, in a fresh test; then (a separate test) `Ok := Codeunit.Run(Noop)`.

| Operation | write transaction | checked `Codeunit.Run` after it |
|---|---|---|
| (nothing) | No | ok = Yes (`Run01`) |
| plain read (`FindFirst`) | No | |
| `Insert` | Yes | error `An error occurred and the transaction is stopped.` (`Run02`) |
| `FindSet(true)` (even on an empty table) | Yes | error (same) |
| `LockTable` (before any read) | Yes | error (same, after LockTable + read) |
| `ReadIsolation := UpdLock`, no read yet | Yes (`Wtx12`) | |
| `ReadIsolation := UpdLock` read | Yes; also of a committed row with nothing pending (`Wtx15`) | error (same) |
| `ReadIsolation := RepeatableRead` read | Yes | error (same) |
| `ReadIsolation := ReadCommitted` / `ReadUncommitted` read | No / No | |
| `IsolatedStorage.Set` (Module scope) | Yes | error (same) |
| `Media.ImportStream` on a record not inserted | Yes | error (same) (`Run12`) |
| the same Blob writes and reads, no Media import (control) | No (`Wtx09`) | |
| `Session.LogMessage` | No | ok = Yes |
| a temporary record: `Insert` + `FindSet(true)`; `LockTable` + read | No; No (`Wtx10`, `Wtx11`) | |

- An UNCHECKED `Codeunit.Run` with a write pending runs its target (trace `noop-ran`) and returns; the write is still
  pending after it (`Run09`).
- A checked run whose callee inserts row 901 and then runs another codeunit CHECKED (refused, as above): the outer
  checked run catches it (`ok = No`, last error the same "transaction is stopped" text) and row 901 is rolled back
  (`Run10`).
- A checked run of a codeunit that inserts row 902: `ok = Yes`, no write transaction after it, and row 902 survives a
  rollback: committed (`Run11`).

For the engine: the pending-write rule (`op_may_leave_write_pending`: insert, modify, delete, lock) misses
`FindSet(true)`, a `ReadIsolation := UpdLock` (set, or read with), a RepeatableRead read, `IsolatedStorage.Set` and a
Media import: a checked run after any of them is refused with an error where the engine's answer says it runs
(ENG-61). On a temporary record none of the locking shapes opens one; ReadCommitted, ReadUncommitted, a Blob write and
`Session.LogMessage` open none.

## ENG-59: checked `Xmlport.Import` / `Export`, and `currXMLport` (`src/Eng59.al`)

XMLport "PP Rows" (Direction Both) imports into "PP Row" and traces `pre` (OnPreXmlPort), `before-insert:K`,
`inserted:K` and `post` (OnPostXmlPort); its triggers fail, or call `currXMLport`, on demand.

| Shape | Result |
|---|---|
| `Ok := Xmlport.Import(X, IS)`, nothing written before (`Imp01`) | ok = Yes; the row imported; no write transaction after; the row survives a rollback: committed |
| the same after an `Insert` (a write pending) (`Imp02`) | ok = No; the XMLport never started (trace empty: no `pre`); last error "An error occurred and the transaction is stopped."; NO error raised, the caller goes on; its own pending row is kept and still pending |
| the instance form `X.SetSource(IS); Ok := X.Import()` after an `Insert` (`Imp07`) | the error IS raised: "An error occurred and the transaction is stopped." (unlike the static form) |
| checked, its own trigger fails (`Imp03`) | ok = No; the row it inserted is rolled back; last error = the trigger's |
| UNCHECKED, its own trigger fails (`Imp04`) | the trigger's error reaches the caller |
| checked, a value that does not convert (`Imp05`) | ok = No; started (`pre`); last error `The value "abc" can't be evaluated into type Integer.` |
| checked, malformed XML (`Imp06`) | ok = No; started (`pre`); last error `Unexpected end of file has occurred. ...` |
| `Ok := Xmlport.Export(X, OS)` after an `Insert`, its trigger fails (`Exp01`) | ok = No (not refused: it started); last error `Could not process node Row. The following error occurred: ...` |
| checked export, nothing before (`Exp02`) | ok = Yes; no write transaction after |
| checked export after an `Insert`, succeeds (`Exp03`) | ok = Yes (not refused); the write is still pending after it and does not survive a rollback: an export does NOT commit |

`currXMLport` in `OnBeforeInsertRecord` of the first of two imported rows (each test its own free keys):

| Call | Result |
|---|---|
| none (`Imp08`) | both rows; `pre ... post`; ok = Yes |
| `Skip` (`Imp09`) | the rest of the trigger does not run; that row is not inserted; the second row is; `post` runs; ok = Yes |
| `Break` (`Imp10`) | the rest of the trigger does not run; no row inserted, the second not read; `post` runs; ok = Yes |
| `Quit` (`Imp11`) | the rest of the trigger does not run; no row; `post` does NOT run; ok = Yes (no error) |

For the engine: a checked static import traps its own errors (`Ok = false`, conversion and XML errors included),
commits on success like a checked run, and in a write transaction is a silent `false` (no error, nothing runs); the
instance form raises there instead. A checked export traps its errors, is not refused under a pending write and
commits nothing (ENG-59). `currXMLport.Skip`/`Break`/`Quit` end their trigger without an error, as `CurrReport`'s do
(ENG-74).

## ENG-74: `CurrReport.Skip` / `Break` / `Quit` (`src/Eng74.al`)

Processing-only report "PP Rep": data items D1 and D2 over 3 rows; each trigger traced; `after-<call>` marks code
after the call, `after-act-<trigger>` code after the helper call in that trigger.

| Call, where | What runs |
|---|---|
| none (`R00`) | prereport pre1 agr1:1 agr1:2 agr1:3 post1 pre2 agr2:1..3 post2 postreport |
| `Skip` in D1 `OnAfterGetRecord`, row 1: direct (`R15`) or from a helper (`R01`) | the rest of that trigger does not run; rows 2-3 and everything after run |
| `Break` there: direct (`R16`) or helper (`R02`) | the rest of the trigger and rows 2-3 do not run; post1, D2 and postreport run |
| `Quit` there: direct (`R17`) or helper (`R03`) | nothing after it: no post1, no D2, no postreport; `Report.Run` returns normally (no error) |
| `Skip` in D1 `OnPreDataItem`, helper (`R04`) | the rest of the trigger only: all D1 rows run |
| `Break` there: direct (`R18`) or helper (`R05`) | no D1 rows; post1, D2, postreport run |
| `Quit` there: direct (`R19`) or helper (`R06`) | nothing after it |
| `Skip` / `Break` in D1 `OnPostDataItem`, helper (`R14`, `R07`) | the rest of the trigger only; D2 and postreport run |
| `Quit` there, helper (`R08`) | no D2, no postreport |
| `Skip` / `Break` in `OnPreReport`, helper (`R09`, `R10`) | the rest of the trigger only; the whole dataset and postreport run |
| `Quit` there: direct (`R20`) or helper (`R11`) | nothing after it: no data item, no postreport |
| `Skip` in a report procedure called from D1 `OnAfterGetRecord` (`R12`) | the rest of the procedure AND of the calling trigger do not run; rows 2-3 run |
| `Skip` in a report procedure called from a test through a report variable, no run (`R13`) | runtime error `An unimplemented method was called` (NavReport.Skip) |

In every helper case the calling trigger's `after-act-<trigger>` is missing: a helper's `Skip`, `Break` or `Quit`
ends its calling trigger too, for all three and in every trigger measured.

"PP Rep Nested": D2 nested under D1, 2 rows each; the call on D2's first row of D1's first row:

| Call | What runs |
|---|---|
| none (`N00`) | agr1:1 agr2:1.1 agr2:1.2 post2:1 agr1:2 agr2:2.1 agr2:2.2 post2:2 post1 postreport |
| `Break` in D2 `OnAfterGetRecord` (`N01`) | the rest of D2's rows for that D1 row do not run, D2's `OnPostDataItem` does; D1's next row runs D2 again in full |
| `Quit` there (`N02`) | nothing after it |

For the engine: all three end the trigger they run in (and a helper's calling trigger) without an error; code after
them is unreachable on that path. `Quit` also skips every later trigger, `OnPostReport` included; `Break` ends the
current data item's rows for this pass (its `OnPostDataItem` still runs; a nested item runs again for the parent's
next row); `Skip` ends only the current trigger (ENG-74). Whether a name other than the report's own can be
`CurrReport`: `../eng232-currreport/MEASURED.md`.

Scope: one session, one shape each, the shapes named above.
