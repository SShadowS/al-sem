# ENG-246: a bare field or record method in a table procedure that declares a local named `Rec`

Measured 2026-11-29 on BC 28.4, the kraken Linux sidecar (`http://bc`, instance `BC`, tenant `default`), alc 18.0.41
(`src/Probe.al`, compiled clean, no dependencies; app 1.0.0.0), test codeunit 71722, run through bc-dev's
`bcdev_test_run` (each test reports through `Error('MEASURED ...')`). Not yet run on Windows or online (ENG-234).

Table "PB T" row 1 has V = 10; table "PB O" row 1 has V = 20. A procedure of "PB T", called on row 1, declares a local
`Rec: Record "PB O"` and loads it with row 1 of "PB O".

| Test | Result |
|---|---|
| `B01_ReadBoth`: bare `V`, and `Rec.V` | `bare V=10 Rec.V=20`: the bare field is the table's own record, `Rec.V` the local |
| `B02_BareTestField`: bare `TestField(V, 20)` | fails: `V must be equal to '20' in PB T: K=1. Current value is '10'.`: the table's own record |
| `B03_BareWrite`: bare `V := 99; Modify();` | the own row's V is 99, the other table's row stays 20, the caller's `T.V` is 99: the table's own record |

For the engine: a bare field or bare record method in a table procedure works on the table's own record (the one the
procedure is called on) even when a local named `Rec` is declared; only `Rec.X` names the local. So the implicit record
of bare record operations must not be resolved through the name `Rec` (ENG-246). Measured for a local only; a
parameter or a named return value `Rec` is taken to bind the same way from alc (`Rec.X` compiles against the declared
type, a bare field against the object's own: Fable r1 on ENG-246), not run on BC.
