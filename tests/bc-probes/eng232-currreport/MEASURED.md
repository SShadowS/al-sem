# ENG-74 / ENG-232: may a variable be named `CurrReport`? (compile-only probe)

Measured 2026-11-29 with alc 18.0.41 (no BC run; nothing here is published; the `LocalCodeunitVar` shape's `Skip` also
ran on BC inside `../eng232-p1`, `R21`). Compile ONE `src` file at a time (alc
stops at a declaration error, so `GlobalName.al` hides the others when compiled together). alc's output per file:

| File | Shape | alc |
|---|---|---|
| `src/GlobalName.al` | a report global `CurrReport: Integer` | `GlobalName.al(7,9): error AL0155: A member of type GlobalVariable with name 'CurrReport' is already defined in Report 'PP CurrReport Global'` |
| `src/LocalReportVar.al` | a local `CurrReport: Report "..."` (in a report trigger, and in a codeunit), then `Skip()`, `Break()`, `Quit()` on it | `error AL0161: 'Skip()' is inaccessible due to its protection level`, and the same for `Break()` and `Quit()`, at each of the 6 calls (lines 11-13, 23-25) |
| `src/LocalInteger.al` | a report-trigger local and a codeunit global `CurrReport: Integer` | compiles |
| `src/LocalCodeunitVar.al` | a report-trigger local `CurrReport: Codeunit "..."` whose codeunit has its own `Skip`, `Break`, `Quit`, then those three calls | compiles |
| `src/ParamName.al` | a report procedure's parameter `CurrReport: Codeunit "..."` whose codeunit has its own `Skip`, `Break`, `Quit`, by value and by `var`, then those three calls | compiles |

For the engine: a report cannot redeclare `CurrReport` as a global, and `Skip`/`Break`/`Quit` are not callable on
another report variable. But a local or a parameter of a codeunit type named `CurrReport` with methods of those
names shadows the report's own: `CurrReport.Skip()` is then an ordinary call to that codeunit, and at runtime it ends
nothing (`../eng232-p1`, `R21`). So `CurrReport.Skip`/`Break`/`Quit` is the platform's only when the name resolves to
the report's own `CurrReport`, not to a local or a parameter (ENG-74; the engine's name-only reading is ENG-246).
