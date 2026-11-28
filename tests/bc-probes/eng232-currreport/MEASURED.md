# ENG-74 / ENG-232: may a variable be named `CurrReport`? (compile-only probe)

Measured 2026-11-28 with alc 18.0.41 (no BC run; nothing here is published). Compile ONE `src` file at a time (alc
stops at a declaration error, so `GlobalName.al` hides the others when compiled together):

| File | Shape | alc |
|---|---|---|
| `src/GlobalName.al` | a report global `CurrReport: Integer` | error AL0155 "A member of type GlobalVariable with name 'CurrReport' is already defined in Report ..." |
| `src/LocalReportVar.al` | a local `CurrReport: Report "..."` (in a report trigger, and in a codeunit), then `CurrReport.Skip()` | error AL0161 "'Skip()' is inaccessible due to its protection level" (both) |
| `src/LocalInteger.al` | a report-trigger local and a codeunit global `CurrReport: Integer` | compiles |

For the engine: a report cannot redeclare `CurrReport` as a global, and `Skip` is not callable on any other report
variable, so a `CurrReport.Skip`, `Break` or `Quit` that compiles inside a report is always the report's own current
run (ENG-74). A local of another type may shadow the name; then those calls do not compile on it.
