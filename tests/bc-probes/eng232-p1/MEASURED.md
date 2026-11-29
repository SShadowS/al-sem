# ENG-232 P1: write transactions, checked XMLport runs, CurrReport and currXMLport Skip/Break/Quit (BC probe pack)

Measured 2026-11-29 on BC 28.4, the kraken Linux sidecar (`http://bc`, instance `BC`, tenant `default`), alc 18.0.41
(`src/*.al`, compiled clean, no dependencies; app 1.0.0.5), test codeunits 71675 (ENG-61), 71677 (ENG-59), 71679
(ENG-74), run in that order in one `bcdev_test_run` call; inside a codeunit the tests run in declared order (the order
of `RESULTS.tsv`). 87 tests: 86 red by design (each reports through `Error('MEASURED ...')`, or fails with BC's own
error, which is then the result), 1 green (`Set02`, by design). `RESULTS.tsv` holds the raw first line of every
result, one line per test; a rerun elsewhere is compared by diffing it. Two runs of one publish of app 1.0.0.5 gave
identical files (as did two runs of one publish of 1.0.0.4 before the last tests were added); the raw run output is
kept outside the repo, on the machine that ran it (server1, the engine lane's notes).
Not yet run on Windows or online (ENG-234).

## The test runner and settings, as measured

- **Runner:** bc-dev MCP's `bcdev_test_run` (TestRunnerHub). It ignores `TestPermissions` (the codeunits declare the
  default, Restrictive): every test ran with the caller's own permissions (SUPER). No probe here depends on a
  permission.
- **Isolation: per codeunit, not per test.** A row a passing test leaves, or a test commits, is visible to the later
  tests of the same codeunit (`Set02` inserts row 990 and passes; `Set03` finds it), and not to the next codeunit
  (`Wtx15` commits row 1 in 71675; 71679, run after it, inserts row 1 with no duplicate error). A red test's own
  uncommitted writes are rolled back by its error. So every test that commits uses keys no other test of its codeunit
  depends on, except where a later test reads them on purpose (`Wtx16` and every 71675 test after `Wtx15` run on the
  table holding `Wtx15`'s row 1, which `Wtx16` reports finding); the three exports pass over the committed rows but
  trace none of them. A second run of the same publish found none of the first run's committed keys (no duplicate
  key error, identical results): the runner undoes the commits when each codeunit ends.
- **TransactionModel:** no test sets one (the AL default). What that gives under this runner is the isolation above.
- **DisableWriteInsideTryFunctions: on.** `Set01`: an `Insert` inside a `[TryFunction]` raises "Call to the function
  'INSERT' is not allowed inside the call to 'RootMethodScope' when it is used as a TryFunction." out of the call: the
  try function does not trap it and returns no `false`.
- **How a commit is read back:** `asserterror Error(..)` rolls the transaction back to the last commit, so a row that
  survives it was committed. Controls: `Run13` (an inserted, uncommitted row does not survive it) and `Exp03`. These
  commits are inside the runner's isolation (rolled back when the codeunit ends); a commit seen from outside the
  runner (another session, after the run) is ENG-234's to confirm.

## ENG-61: which operations open a write transaction; a checked `Codeunit.Run` after each (`src/Eng61.al`)

`Database.IsInWriteTransaction()` after the operation, in a fresh test; then (a separate test) `Ok := Codeunit.Run(Noop)`.
The `Wtx01`-`Wtx14` reads ran on an empty table; `Wtx15` commits row 1, so `Wtx16`-`Wtx20` and every `Run` test ran
on a table holding that one row.

| Operation | write transaction | checked `Codeunit.Run` after it |
|---|---|---|
| (nothing) | No | ok = Yes (`Run01`) |
| plain read (`FindFirst`): of an empty table (`Wtx01`), of a committed row (`Wtx16`) | No / No | |
| `Insert` | Yes | error `An error occurred and the transaction is stopped.` (`Run02`) |
| `FindSet(true)` (`Wtx02`: on an empty table) | Yes | error (same) |
| `LockTable` (before any read) | Yes | error (same, after LockTable + read) |
| `ReadIsolation := UpdLock`, no read yet (`Wtx12`) | Yes | error (same) (`Run14`) |
| `ReadIsolation := UpdLock` read; also of a committed row with nothing pending (`Wtx15`) | Yes | error (same) |
| `ReadIsolation := RepeatableRead`, no read yet (`Wtx19`) | Yes | error (same) (`Run15`) |
| `ReadIsolation := RepeatableRead` read | Yes | error (same) |
| `ReadIsolation := ReadCommitted` / `ReadUncommitted` read: of an empty table (`Wtx13`, `Wtx14`), of a committed row (`Wtx16`) | No / No | |
| `IsolatedStorage.Set` (Module scope) | Yes | error (same) |
| `Media.ImportStream` on a record not inserted | Yes | error (same) (`Run12`) |
| the same Blob writes and reads, no Media import (control) | No (`Wtx09`) | |
| `Session.LogMessage` | No | ok = Yes |
| a temporary record: `Insert` + `FindSet(true)`; `LockTable` + read; `Insert` + UpdLock read; `Insert` + RepeatableRead read; UpdLock set, no read (`Wtx10`, `Wtx11`, `Wtx17`, `Wtx18`, `Wtx20`) | No in each | |

- An UNCHECKED `Codeunit.Run` with a write pending runs its target (trace `noop-ran`) and returns; the write is still
  pending after it (`Run09`).
- A checked run whose callee inserts row 901 and then runs another codeunit CHECKED (refused, as above): the outer
  checked run catches it (`ok = No`, last error the same "transaction is stopped" text) and row 901 is rolled back
  (`Run10`).
- A checked run of a codeunit that inserts row 902: `ok = Yes`, no write transaction after it, and row 902 survives a
  rollback: committed (`Run11`).

For the engine: the pending-write rule (`op_may_leave_write_pending`: insert, modify, delete, lock) misses
`FindSet(true)`, setting `ReadIsolation` to UpdLock or RepeatableRead (with or without a read), `IsolatedStorage.Set`
and a Media import: a checked run after each is refused with an error where the engine's answer says it runs (ENG-61).
On a temporary record none of the locking shapes measured opens one; ReadCommitted, ReadUncommitted, a plain read, a
Blob write and `Session.LogMessage` open none. The rule counts every `lock` as pending, also on a known temporary
record, where `Wtx11` measured none: an over-report there, for ENG-61 to fix with the misses.

## ENG-59: checked `Xmlport.Import` / `Export`, and `currXMLport` (`src/Eng59.al`)

XMLport "PP Rows" (Direction Both) imports into "PP Row" and traces `init` (OnInitXmlPort), `pre` (OnPreXmlPort),
`before-insert:K`, `inserted:K` and `post` (OnPostXmlPort); its triggers fail, or call `currXMLport`, on demand.

| Shape | Result |
|---|---|
| `Ok := Xmlport.Import(X, IS)`, nothing written before (`Imp01`) | ok = Yes; the row imported; no write transaction after; the row survives a rollback: committed |
| the same after an `Insert` (a write pending) (`Imp02`) | ok = No; `OnInitXmlPort` ran, `OnPreXmlPort` and the rows did not; last error "An error occurred and the transaction is stopped."; NO error raised, the caller goes on; its own row is kept and still pending, and the caller can then `Commit` it (it survives a rollback after that) |
| the instance form `X.SetSource(IS); Ok := X.Import()`, nothing before (`Imp12`) | ok = Yes; committed (survives a rollback), as the static form |
| the instance form after an `Insert` (`Imp07`) | the error IS raised: "An error occurred and the transaction is stopped." (unlike the static form; the test does not read the trace after the error, so how far the XMLport got is not reported) |
| the instance form, its own trigger fails (`Imp13`) | ok = No; the row it inserted is rolled back; last error = the trigger's (trapped, as the static form) |
| the instance form: a value that does not convert, malformed XML, the same key twice (`Imp15`, `Imp16`, `Imp17`) | ok = No in each, with the same last errors as the static form's `Imp05`, `Imp06`, `Imp14`; the duplicate's first row rolled back |
| checked, its own trigger fails (`Imp03`) | ok = No; the row it inserted is rolled back; last error = the trigger's |
| UNCHECKED, its own trigger fails (`Imp04`) | the trigger's error reaches the caller |
| checked, a value that does not convert (`Imp05`) | ok = No; started (`pre`); last error `The value "abc" can't be evaluated into type Integer.` |
| checked, malformed XML (`Imp06`) | ok = No; started (`pre`); last error `Unexpected end of file has occurred. ...` |
| checked, the same key twice in one file (`Imp14`) | ok = No; the first row's insert is rolled back too; last error `The record in table PP Row already exists. ...` |
| `Ok := Xmlport.Export(X, OS)` after an `Insert`, its trigger fails (`Exp01`) | ok = No (not refused: `pre` ran); the caller's row is kept and still pending; last error `Could not process node Row. The following error occurred: ...` |
| checked export, nothing before (`Exp02`) | ok = Yes; no write transaction after |
| checked export after an `Insert`, succeeds (`Exp03`) | ok = Yes (not refused); the write is still pending after it and does not survive a rollback: an export does NOT commit |

`currXMLport` in `OnBeforeInsertRecord` of the first of two imported rows, checked static import (each test its own
free keys):

| Call | Result |
|---|---|
| none (`Imp08`) | both rows; `init pre ... post`; ok = Yes |
| `Skip` (`Imp09`) | the rest of the trigger does not run; that row is not inserted; the second row is; `post` runs; ok = Yes |
| `Break` (`Imp10`) | the rest of the trigger does not run; no row inserted, the second not read; `post` runs; ok = Yes |
| `Quit` (`Imp11`) | the rest of the trigger does not run; no row; `post` does NOT run; ok = Yes (no error) |

For the engine: a checked import traps its own errors (`Ok = false`: a trigger's, a value that does not convert,
malformed XML, a duplicate key) and commits on success like a checked run, in both forms. In a write transaction the
static form is a silent `false` (no error; only `OnInitXmlPort` runs), while the instance form raises the error. A
checked export traps its errors, is not refused under a pending write and commits nothing (ENG-59). `currXMLport`'s
`Skip`, `Break` and `Quit` end the trigger they are called in without an error. Measured in `OnBeforeInsertRecord` of
an import only: the other XMLport triggers, a helper's call and an export are not run here, and stay open on ENG-74.
Of these calls the engine today ends a path only at `CurrReport.Quit` (`src/program/body/ir_walk.rs`, `currreport-quit`,
beside `exit`, `break` and a proven `Error`), so it reads
every `currXMLport` call as an ordinary call that returns.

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
| `CurrReport.Skip()` on a local named `CurrReport` of a codeunit type with its own `Skip` (`R21`) | the codeunit's `Skip` runs (`fake-skip`) and returns; everything after it runs: no platform skip |
| `Skip`, `Break`, `Quit` in a report procedure called from a test through a report variable, no run (`R13`, `R13b`, `R13c`) | runtime error `An unimplemented method was called` in each (call stacks: `NavReport.Skip`, `NavReport.Break`, `NavReport.Quit`) |

In every helper case the calling trigger's `after-act-<trigger>` is missing: a helper's `Skip`, `Break` or `Quit`
ends its calling trigger too, for all three and in every trigger measured.

"PP Rep Nested": D2 nested under D1, 2 rows each; the call on D2's first row of D1's first row, or on D1's first row:

| Call | What runs |
|---|---|
| none (`N00`) | agr1:1 agr2:1.1 agr2:1.2 post2:1 agr1:2 agr2:2.1 agr2:2.2 post2:2 post1 postreport |
| `Break` in D2 `OnAfterGetRecord` (`N01`) | the rest of D2's rows for that D1 row do not run, D2's `OnPostDataItem` does; D1's next row runs D2 again in full |
| `Quit` there (`N02`) | nothing after it |
| `Skip` in D1 `OnAfterGetRecord`, row 1 (`N03`) | the rest of the trigger, AND the nested D2 for that row (rows and `OnPostDataItem`), do not run; D1's next row runs D2 in full |
| `Break` there (`N04`) | the rest of the trigger, the nested D2 for that row and D1's remaining rows do not run; D1's `OnPostDataItem` and `OnPostReport` run |

For the engine: the report's own `Skip`, `Break` and `Quit` end the trigger they run in (and a helper's calling
trigger) without an error; code after them is unreachable on that path. `Quit` also skips every later trigger,
`OnPostReport` included; `Break` ends the current data item's rows for this pass, its nested items with them (its
`OnPostDataItem` still runs; a nested item broken on its own runs again for its parent's next row); `Skip` ends the
current trigger and, on a parent row, that row's nested items (ENG-74). Outside a running report each of the three
raised an error here (`R13`-`R13c`, a CLR "unimplemented method" error), so on this image the code after them did not
run on that path either; whether that error is the Linux image's form is ENG-234's to confirm on Windows. Of these
three calls the engine today ends a path at `CurrReport.Quit` only, by the name `CurrReport` alone
(`src/program/body/ir_walk.rs`, `currreport-quit`); that name can be shadowed by a local or a parameter of a codeunit
type (`R21`; `../eng232-currreport/MEASURED.md`, both compiled with `Skip`, `Break` and `Quit`), and then
`CurrReport.Quit()` is an ordinary call that ends nothing (run for the local's `Skip`; the shadowed `Quit` is the same
call shape, compiled, not run). The engine's name-only reading is ENG-246.

Scope: one session, one shape each, the shapes named above.
