//! ENG-652: a routine of a whole-object `#if` copy exists only in that copy's builds.
//! alc 18.0.41 (`/work/.al-sem/engine-notes/eng652/alc`): with `#if X` and `#else` copies of a
//! table, only the X copy declaring `procedure Insert()`, an unconditional `R.Insert()` binds
//! that procedure with X set (AL0122 on `if R.Insert() then`) and the platform `Insert` without
//! it. The lowerer started each routine's walk with no context, so the procedure read as declared
//! in every build: it hid the platform insert for every call, and `prove writes-table` said a
//! wrong `no`. A call compiles only where its object exists, so the object's own arms are met
//! (`ObjectNode::presence`); an extension's are not (alc probe 2: a `#if Y` table extension's
//! `Insert` hides the platform's only under Y).

use std::path::Path;
use std::process::Command;

const COPIES: &str = r#"#if X
table 50652 "WC Entry"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    // Inserts nothing (the platform insert never runs where this hides it).
    procedure Insert()
    begin
    end;

    procedure Foo()
    begin
    end;
}
#else
table 50652 "WC Entry"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
#endif
"#;

// One copy only: wherever a call to it compiles, the table and its `Insert` exist.
const OLD: &str = r#"#if not CLEAN25
table 50653 "WC Old"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    procedure Insert()
    begin
    end;

    procedure Foo()
    begin
    end;
}
#endif
table 50658 "WC Log"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
"#;

const EXTENDED: &str = r#"table 50654 "WC Base"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
#if Y
tableextension 50655 "WC Ext" extends "WC Base"
{
    procedure Insert()
    begin
    end;
}
#endif
"#;

// Three copies with no `#else`: some build has none, but each copy declares `Insert`, so
// wherever the table exists its `Insert` does.
const THREE: &str = r#"#if A
table 50656 "WC Three"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    procedure Insert()
    begin
    end;
}
#elif B
table 50656 "WC Three"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    procedure Insert()
    begin
    end;
}
#elif C
table 50656 "WC Three"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    procedure Insert()
    begin
    end;
}
#endif
"#;

const CALLER: &str = r#"codeunit 50657 "WC Mgt"
{
    procedure MemberAny()
    var
        R: Record "WC Entry";
    begin
        R.Insert();
    end;

    procedure MemberOff()
    var
        R: Record "WC Entry";
    begin
#if not X
        R.Insert();
#endif
    end;

    procedure MemberOn()
    var
        R: Record "WC Entry";
    begin
#if X
        R.Insert();
#endif
    end;

    procedure WithAny()
    var
        R: Record "WC Entry";
    begin
        with R do
            Insert();
    end;

    procedure OldMember()
    var
        R: Record "WC Old";
    begin
        R.Insert();
    end;

    procedure OldWith()
    var
        R: Record "WC Old";
    begin
        with R do
            Insert();
    end;

    procedure OldWithFoo()
    var
        R: Record "WC Old";
    begin
        with R do
            Foo();
    end;

    procedure WithOnFoo()
    var
        R: Record "WC Entry";
    begin
#if X
        with R do
            Foo();
#endif
    end;

    procedure WithAnyFoo()
    var
        R: Record "WC Entry";
    begin
        with R do
            Foo();
    end;

    local procedure Foo()
    var
        L: Record "WC Log";
    begin
        L.Insert();
    end;

    procedure ExtMember()
    var
        R: Record "WC Base";
    begin
        R.Insert();
    end;

    procedure ThreeMember()
    var
        R: Record "WC Three";
    begin
        R.Insert();
    end;
}
"#;

fn write_workspace(ws: &Path, app_json: &str, files: &[(&str, &str)]) {
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(ws.join("app.json"), app_json).unwrap();
    for (name, text) in files {
        std::fs::write(ws.join("src").join(name), text).unwrap();
    }
}

fn alsem(cwd: &Path, args: &[&str]) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .current_dir(cwd)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "{args:?}: {e}; stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

/// `prove <routine> writes-table:<table>` for each `(routine, table)`, in workspace `ws`
/// under `cwd`.
fn writes(cwd: &Path, asks: &[(&str, &str)]) -> Vec<String> {
    let inv = alsem(
        cwd,
        &["fingerprint", "ws", "--inventory-only", "--format", "json"],
    );
    asks.iter()
        .map(|(routine, table)| {
            let id = inv["payload"]["routineInventory"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["routineName"] == *routine)
                .unwrap_or_else(|| panic!("precondition: {routine} is in the inventory"))
                ["stableRoutineId"]
                .as_str()
                .unwrap()
                .to_string();
            let v = alsem(
                cwd,
                &[
                    "prove",
                    "ws",
                    &id,
                    &format!("writes-table:{table}"),
                    "--deterministic",
                ],
            );
            crate::cli_prove_unknown_record::answer_or_not_known(&v["payload"]["result"])
        })
        .collect()
}

/// Rows A (`MemberAny`, `WithAny`, `WithAnyFoo`), B (`MemberOff`), C (`OldMember`), C''
/// (`OldWith`, `OldWithFoo`), D (`MemberOn`, `WithOnFoo`), E (`ExtMember`) and F (`ThreeMember`)
/// of the plan
/// (`/work/.al-sem/engine-notes/eng652/plan.md`). The table's `Insert` writes nothing, so `no`
/// is "it hides the platform insert in every build of the call", `yes` "the platform insert is
/// one reading".
///
/// Discrimination (2026-12-17): see each assertion's message.
#[test]
fn a_whole_object_copys_procedure_exists_only_in_its_builds() {
    let t = tempfile::tempdir().unwrap();
    write_workspace(
        &t.path().join("ws"),
        r#"{"id":"e652e652-0000-4000-8000-000000000652","name":"ENG652","publisher":"t","version":"1.0.0.0"}"#,
        &[
            ("copies.al", COPIES),
            ("old.al", OLD),
            ("extended.al", EXTENDED),
            ("three.al", THREE),
            ("caller.al", CALLER),
        ],
    );
    let got = writes(
        t.path(),
        &[
            ("MemberAny", "WC Entry"),
            ("WithAny", "WC Entry"),
            ("MemberOff", "WC Entry"),
            ("MemberOn", "WC Entry"),
            ("OldMember", "WC Old"),
            ("OldWith", "WC Old"),
            ("OldWithFoo", "WC Log"),
            ("ExtMember", "WC Base"),
            ("ThreeMember", "WC Three"),
            ("WithOnFoo", "WC Log"),
            ("WithAnyFoo", "WC Log"),
        ],
    );
    // All at once, so a break shows each row's answer:
    // - MemberAny, WithAny, MemberOff write: the X copy's Insert is one reading only, or in no
    //   build of the call. The lowerer's object arms off (`collect_routines` started with
    //   `&[]`) makes them `no`, as before ENG-652. (`with R do Insert()` on a record this file
    //   knows is the record operation `R.Insert()`, not a with-frame name.)
    // - MemberOn `no`: under `#if X` the X copy's Insert hides the platform's for certain.
    // - OldMember, OldWith `no`: a single copy's Insert exists wherever the call does.
    //   `build_conditions` not meeting the object's presence makes them `yes`.
    // - OldWithFoo `no`: `with R do Foo()` takes the single copy's `Foo`, never the codeunit's
    //   (which writes `WC Log`). full.rs's with-frame check on the raw context reads it
    //   unsure: `yes`.
    // - ExtMember `yes`: a `#if Y` extension's Insert is one reading only. `build_conditions`
    //   meeting an extension's arms too makes it `no` (the ENG-652 bug again).
    // - ThreeMember `no`: every copy declares Insert. Without `dedup_objects`' presence over the
    //   whole run, the routine's opaque entry is not the object's: `yes`.
    // - WithOnFoo `no` (sol r1): under `#if X`, `with R do Foo()` takes the X copy's `Foo`, never
    //   the codeunit's. full.rs's with-frame check ignoring the call's own `#if` (conditions
    //   less presence must be empty) reads it unsure: `unknown`.
    // - WithAnyFoo `unknown`: with X the member `Foo` (writes nothing), without it the
    //   codeunit's (writes `WC Log`). The workspace's app.json symbols are not the build
    //   (`/define` may add X, ENG-618), so both builds count. Honest, yet MemberAny's same
    //   two-build shape answers `yes` (one reading writes); the with-frame keeps no readings
    //   for an unsure name: ENG-698 (sol and Opus r2).
    assert_eq!(
        got,
        [
            "yes",
            // Found, on a `with` record not known to be stored (ENG-1026).
            "record-not-known",
            "yes",
            "no",
            "no",
            "no",
            "no",
            "yes",
            "no",
            "no",
            "unknown"
        ],
        "MemberAny, WithAny, MemberOff, MemberOn, OldMember, OldWith, OldWithFoo, ExtMember, \
         ThreeMember, WithOnFoo, WithAnyFoo"
    );
}

const DEP_GUID: &str = "e652e652-0000-4000-8000-0000000000de";

/// Rows E' and E'' of the plan: a dependency (built without `CLEAN25`) with a single
/// `#if not CLEAN25` copy of a table whose `Insert` writes `WD Log`, and a plain
/// `#if not CLEAN25` table the workspace extends under its own `#if not CLEAN25`. The workspace
/// defines `CLEAN25`.
/// - E'': the workspace's `#if CLEAN25` call `R.Insert()` binds the dependency's procedure (the
///   package has it; its arm is met by its table's presence): a definite `yes` for `WD Log`, as
///   before ENG-652 (`DepClean`). And `C.P(1)` on the dependency's `#if not CLEAN25` codeunit
///   picks `P(Integer)` by its argument, as before (`DepOverload`: `P(Text)` writes `WD Log`,
///   `P(Integer)` nothing). Their arms read against the call's build make the candidates
///   "build unsure" (ENG-662), never picked by argument types.
/// - E': the workspace extension's `Insert` exists in no build of the workspace (CLEAN25 is
///   defined), so the platform insert stays a reading: `yes` for `WD T2`.
/// - C': E'' also pins that the presence step comes before `same_symbols`: another app's
///   routine never reads the caller's symbols, yet its table's presence is met. (A bare
///   `Insert()` inside the dependency's own table binds the procedure by the own-object scope,
///   which reads neither: tried 2026-12-17, it stayed `no` under every break, so it pins
///   nothing and is not a row.)
///
/// Discrimination (2026-12-17): see each assertion's message.
#[test]
fn a_dependencys_whole_object_copy_is_judged_by_its_own_presence() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    write_workspace(
        &ws,
        &format!(
            r#"{{"id":"e652e652-0000-4000-8000-000000000653","name":"ENG652X","publisher":"t","version":"1.0.0.0","runtime":"13.0","preprocessorSymbols":["CLEAN25"],"dependencies":[{{"id":"{DEP_GUID}","name":"Dep652","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
        &[
            (
                "ext.al",
                r#"#if not CLEAN25
tableextension 50662 "WX Ext" extends "WD T2"
{
    procedure Insert()
    begin
    end;
}
#endif
"#,
            ),
            (
                "caller.al",
                r#"codeunit 50660 "WX Mgt"
{
    procedure DepClean()
    var
        R: Record "WD T";
    begin
#if CLEAN25
        R.Insert();
#endif
    end;

    procedure ExtOther()
    var
        R: Record "WD T2";
    begin
        R.Insert();
    end;

    procedure DepOverload()
    var
        C: Codeunit "WD C";
    begin
#if CLEAN25
        C.P(1);
#endif
    end;
}
"#,
            ),
        ],
    );
    let field = r#"[{"Id":1,"Name":"K","TypeDefinition":{"Name":"Integer"}}]"#;
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Tables":[{{"Id":70652,"Name":"WD T","Fields":{field},"Methods":[{{"Name":"Insert","Parameters":[]}}]}},{{"Id":70653,"Name":"WD Log","Fields":{field}}},{{"Id":70654,"Name":"WD T2","Fields":{field}}}],"Codeunits":[{{"Id":70655,"Name":"WD C","Methods":[]}}],"AppId":"{DEP_GUID}","Name":"Dep652","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    let plain = |id: u32, name: &str| {
        format!(
            "table {id} \"{name}\"\n{{\n    fields {{ field(1; K; Integer) {{ }} }}\n    keys {{ key(PK; K) {{ }} }}\n}}\n"
        )
    };
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_Dep652_1.0.0.0.app"),
        DEP_GUID,
        "Dep652",
        "1.0.0.0",
        &symbols,
        &[
            (
                "src/T.Table.al",
                r#"#if not CLEAN25
table 70652 "WD T"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    procedure Insert()
    var
        L: Record "WD Log";
    begin
        L.Insert();
    end;
}
#endif
"#,
            ),
            ("src/Log.Table.al", &plain(70653, "WD Log")),
            (
                "src/C.Codeunit.al",
                r#"#if not CLEAN25
codeunit 70655 "WD C"
{
    procedure P(a: Integer)
    begin
    end;

    procedure P(a: Text)
    var
        L: Record "WD Log";
    begin
        L.Insert();
    end;
}
#endif
"#,
            ),
            (
                "src/T2.Table.al",
                &format!("#if not CLEAN25\n{}#endif\n", plain(70654, "WD T2")),
            ),
        ],
        "",
    );
    let got = writes(
        t.path(),
        &[
            ("DepClean", "WD Log"),
            ("ExtOther", "WD T2"),
            ("DepOverload", "WD Log"),
        ],
    );
    // All at once, so a break shows each row's answer:
    // - DepClean, `yes`: the dependency's Insert binds, as before. The presence step run only
    //   after `same_symbols`, which another app's routine never passes (row C', Opus r1
    //   P1-1), makes it `unknown`.
    // - ExtOther, `yes`: the extension's Insert is not in the workspace's build.
    //   `build_conditions` meeting an extension's arms through any presence makes it `no`.
    // - DepOverload, `no`: `P(Integer)` by its argument. `routine_outside_build` on the raw
    //   context (Opus r2 P2-b) leaves both overloads build-unsure, never picked by type.
    assert_eq!(got, ["yes", "yes", "no"], "DepClean, ExtOther, DepOverload");
}

/// `alsem events table`'s answer for operation `op` on `table` in workspace `ws`.
fn events_op(ws: &Path, table: &str, op: &str) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["events", "table", "--format=json"])
        .arg(format!("--table={table}"))
        .arg("--")
        .arg(ws)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    v["tables"][0]["operations"][op].clone()
}

/// Opus r1 P3-2, on `alsem events table`: a dependency (its build's symbols not known) with
/// subscribers in single-copy `#if not CLEAN25` codeunits. "WD Sub", listed in the package's
/// symbols, was compiled: its subscriber runs on `WD T3`'s insert, labelled with the listing
/// as its reason. "WD Sub2", not listed, was not compiled (sol r2; alc 18.0.41 lists every
/// codeunit it compiles, internal ones too, and leaves out a `#if` copy its build skipped,
/// engine-notes/eng652/alc-symref): `WD T4`'s insert is `none-observed`. "WS Sub", the
/// workspace's own `#if not CLEAN25` codeunit: no compiled fact decides its arm (`app.json`
/// is not the build, ENG-618), and `WS T5` exists either way: `conditional`.
///
/// Discrimination (2026-12-17): `NodeDecls::own_verdicts` judging the whole-object arm with
/// the routine's own fails "WD T3" (`conditional`); `NodeDecls::not_compiled` never set fails
/// "WD T4" (`runs`); its subscriber still listed when not compiled fails "WD T4"
/// (`conditional`); `NodeDecls::object_arm_open` never capping fails "WS T5" (`runs`);
/// `NodeDecls::listed` never set fails "WD T3" (`conditional`).
#[test]
fn a_dependencys_subscriber_codeunit_is_judged_by_its_package_symbols() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    write_workspace(
        &ws,
        &format!(
            r#"{{"id":"e652e652-0000-4000-8000-000000000655","name":"ENG652S","publisher":"t","version":"1.0.0.0","runtime":"13.0","dependencies":[{{"id":"{DEP_GUID}","name":"Dep652","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
        &[
            (
                "c.al",
                "codeunit 50680 \"WS Mgt\"\n{\n    procedure P()\n    begin\n    end;\n}\n",
            ),
            (
                "t5.al",
                "table 50681 \"WS T5\"\n{\n    fields { field(1; K; Integer) { } }\n    keys { key(PK; K) { } }\n}\n",
            ),
            (
                "sub.al",
                "#if not CLEAN25\ncodeunit 50682 \"WS Sub\"\n{\n    [EventSubscriber(ObjectType::Table, Database::\"WS T5\", 'OnAfterInsertEvent', '', false, false)]\n    local procedure AfterInsert(var Rec: Record \"WS T5\"; RunTrigger: Boolean)\n    begin\n    end;\n}\n#endif\n",
            ),
        ],
    );
    let field = r#"[{"Id":1,"Name":"K","TypeDefinition":{"Name":"Integer"}}]"#;
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Tables":[{{"Id":70656,"Name":"WD T3","Fields":{field}}},{{"Id":70657,"Name":"WD T4","Fields":{field}}}],"Codeunits":[{{"Id":70658,"Name":"WD Sub","Methods":[]}}],"AppId":"{DEP_GUID}","Name":"Dep652","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    let table = |id: u32, name: &str| {
        format!(
            "table {id} \"{name}\"\n{{\n    fields {{ field(1; K; Integer) {{ }} }}\n    keys {{ key(PK; K) {{ }} }}\n}}\n"
        )
    };
    let sub = |id: u32, name: &str, on: &str| {
        format!(
            "#if not CLEAN25\ncodeunit {id} \"{name}\"\n{{\n    [EventSubscriber(ObjectType::Table, Database::\"{on}\", 'OnAfterInsertEvent', '', false, false)]\n    local procedure AfterInsert(var Rec: Record \"{on}\"; RunTrigger: Boolean)\n    begin\n    end;\n}}\n#endif\n"
        )
    };
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_Dep652_1.0.0.0.app"),
        DEP_GUID,
        "Dep652",
        "1.0.0.0",
        &symbols,
        &[
            ("src/T3.Table.al", &table(70656, "WD T3")),
            ("src/T4.Table.al", &table(70657, "WD T4")),
            ("src/Sub.Codeunit.al", &sub(70658, "WD Sub", "WD T3")),
            ("src/Sub2.Codeunit.al", &sub(70659, "WD Sub2", "WD T4")),
        ],
        "",
    );
    let listed = events_op(&ws, "WD T3", "insert");
    assert_eq!(listed["answer"], "runs", "WD T3: {listed:#}");
    assert_eq!(
        listed["tableEvents"][0]["labels"],
        serde_json::json!(["under #if not CLEAN25: compiled (listed in its package's symbols)"]),
        "WD T3: {listed:#}"
    );
    let unlisted = events_op(&ws, "WD T4", "insert");
    assert_eq!(unlisted["answer"], "none-observed", "WD T4: {unlisted:#}");
    let open = events_op(&ws, "WS T5", "insert");
    assert_eq!(open["answer"], "conditional", "WS T5: {open:#}");
    assert_eq!(
        open["tableEvents"][0]["labels"],
        serde_json::json!(["conditional (#if): compiled only when not CLEAN25"]),
        "WS T5: {open:#}"
    );
}

/// Row G of the plan, on `alsem events table`. A copy's whole-object `#if` is decided only by
/// the symbols its app WAS compiled with (a package manifest's, ENG-618), never by a
/// workspace's `app.json` (not its build: `alc /define` may add symbols; the orchestrator's
/// rule for ENG-652).
///
/// The workspace (`app.json` defines CLEAN25), as before ENG-652:
/// - "G Copies": the `#if X` copy has an `OnInsert` trigger, the `#else` copy none. Either may
///   be the one compiled: insert `unknown`.
/// - "G Old": a single `#if not CLEAN25` copy with `OnInsert`: wherever the table's insert
///   compiles, the table and its trigger exist: `runs`.
/// - "G Def" (sol r1): an `OnInsert` trigger under a routine-level `#if ZZ` in a file that
///   has `#DEFINE ZZ` (alc 18.0.41 reads it as `#define`): not decided by `app.json` (which
///   lacks ZZ), insert `unknown`. (A trigger, not a subscriber: a subscriber decided false is
///   still listed as conditional, so only a trigger row tells the two apart.)
///
/// A dependency compiled with CLEAN25 (its manifest's `<PreprocessorSymbols>`):
/// - "GD Copies", as "G Copies": its X copy is not compiled, insert `none-observed`.
/// - "GD Ext": `#if X` / `#else` table extension copies extending "GD A" / "GD B", each with
///   `OnAfterDelete`: only the `#else` one is compiled, delete `runs` on "GD B" and is
///   `none-observed` on "GD A".
/// - "GD Def", as "GD Copies" in one file that has a `#DEFINE`: not decided, insert `unknown`.
///
/// Discrimination (2026-12-17): `NodeDecls::copy_dead` deciding nothing fails "GD Copies",
/// "GD B" and "GD A" (`unknown`); deciding from `app.json` too (`preproc_symbols_known` for
/// `_compiled`) fails "G Copies" and "G Old" (`none-observed`); `own_verdicts` judging the
/// whole-object arm with the routine's own fails the same two; `copy_dead` ignoring a file's
/// own `#define` fails "GD Def" (`none-observed`); `preproc_active` finding only a lower-case
/// `#define` fails "G Def" (`none-observed`).
#[test]
fn a_whole_object_copys_trigger_runs_only_in_its_builds() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    write_workspace(
        &ws,
        &format!(
            r#"{{"id":"e652e652-0000-4000-8000-000000000654","name":"ENG652G","publisher":"t","version":"1.0.0.0","runtime":"13.0","preprocessorSymbols":["CLEAN25"],"dependencies":[{{"id":"{DEP_GUID}","name":"Dep652","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
        &[
            (
                "def.al",
                r#"#DEFINE ZZ
table 50672 "G Def"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

#if ZZ
    trigger OnInsert()
    begin
    end;
#endif
}
"#,
            ),
            (
                "copies.al",
                r#"#if X
table 50670 "G Copies"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    trigger OnInsert()
    begin
    end;
}
#else
table 50670 "G Copies"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
#endif
"#,
            ),
            (
                "old.al",
                r#"#if not CLEAN25
table 50671 "G Old"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    trigger OnInsert()
    begin
    end;
}
#endif
"#,
            ),
        ],
    );
    let field = r#"[{"Id":1,"Name":"K","TypeDefinition":{"Name":"Integer"}}]"#;
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Tables":[{{"Id":70690,"Name":"GD Copies","Fields":{field}}},{{"Id":70691,"Name":"GD A","Fields":{field}}},{{"Id":70692,"Name":"GD B","Fields":{field}}},{{"Id":70693,"Name":"GD Def","Fields":{field}}}],"TableExtensions":[{{"Id":70694,"Name":"GD Ext","TargetObject":"GD B"}}],"AppId":"{DEP_GUID}","Name":"Dep652","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    let table = |id: u32, name: &str, body: &str| {
        format!(
            "table {id} \"{name}\"\n{{\n    fields {{ field(1; K; Integer) {{ }} }}\n    keys {{ key(PK; K) {{ }} }}\n{body}}}\n"
        )
    };
    let on_insert = "\n    trigger OnInsert()\n    begin\n    end;\n";
    let copies = |id: u32, name: &str| {
        format!(
            "#if X\n{}#else\n{}#endif\n",
            table(id, name, on_insert),
            table(id, name, "")
        )
    };
    let ext = |target: &str| {
        format!(
            "tableextension 70694 \"GD Ext\" extends \"{target}\"\n{{\n    trigger OnAfterDelete()\n    begin\n    end;\n}}\n"
        )
    };
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_Dep652_1.0.0.0.app"),
        DEP_GUID,
        "Dep652",
        "1.0.0.0",
        &symbols,
        &[
            ("src/Copies.Table.al", &copies(70690, "GD Copies")),
            ("src/A.Table.al", &table(70691, "GD A", "")),
            ("src/B.Table.al", &table(70692, "GD B", "")),
            (
                "src/Ext.TableExt.al",
                &format!("#if X\n{}#else\n{}#endif\n", ext("GD A"), ext("GD B")),
            ),
            (
                "src/Def.Table.al",
                &format!("#DEFINE UNUSED\n{}", copies(70693, "GD Def")),
            ),
        ],
        r#"<PreprocessorSymbols><PreprocessorSymbol Name="CLEAN25" /></PreprocessorSymbols>"#,
    );
    // All at once, so a break shows each row's answer.
    let got: Vec<String> = [
        ("G Copies", "insert"),
        ("G Old", "insert"),
        ("G Def", "insert"),
        ("GD Copies", "insert"),
        ("GD B", "delete"),
        ("GD A", "delete"),
        ("GD Def", "insert"),
    ]
    .iter()
    .map(|(t, op)| {
        events_op(&ws, t, op)["answer"]
            .as_str()
            .unwrap_or_else(|| panic!("{t}: no answer"))
            .to_string()
    })
    .collect();
    assert_eq!(
        got,
        [
            "unknown",
            "runs",
            "unknown",
            "none-observed",
            "runs",
            "none-observed",
            "unknown"
        ],
        "G Copies, G Old, G Def, GD Copies, GD B delete, GD A delete, GD Def"
    );
}

/// The presubmit's CDO find (a dependency's codeunit id held by two objects in opposite builds):
/// "WB Azure" under `#if USEX` and "WB Other", unguarded, in another file, share codeunit
/// 70710, so the object's presence (what every copy shares) is empty. A bare call in "WB Azure"
/// to its own local `GetLastErrorText` is in the same object copy, in the same file: wherever the
/// call compiles, so does the procedure, and it binds there, never the platform's
/// `GetLastErrorText`. A dependency reads no `same_symbols`, so only the copy rule decides it.
///
/// "WB Azure2" (same id as "WB Other2", opposite files) calls a procedure only "WB Other2"
/// declares: not its own copy, so the rule does not bind it: one undecided site.
///
/// Discrimination (2026-12-17): the bare-call check without the same-copy rule fails it (the
/// two "WB Azure" calls `bindingUndecided` too); the rule reading every declaration of the
/// target, not only the caller's copy, fails it ("WB Azure2"'s call bound).
#[test]
fn a_bare_call_to_a_procedure_of_its_own_object_copy_binds_it() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    write_workspace(
        &ws,
        &format!(
            r#"{{"id":"e652e652-0000-4000-8000-000000000656","name":"ENG652B","publisher":"t","version":"1.0.0.0","runtime":"13.0","dependencies":[{{"id":"{DEP_GUID}","name":"Dep652","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
        &[(
            "c.al",
            "codeunit 50690 \"WB Mgt\"\n{\n    procedure P()\n    begin\n    end;\n}\n",
        )],
    );
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Codeunits":[{{"Id":70710,"Name":"WB Other","Methods":[]}}],"AppId":"{DEP_GUID}","Name":"Dep652","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    let azure = "#if USEX\ncodeunit 70710 \"WB Azure\"\n{\n    procedure Save(): Text\n    begin\n        exit(GetLastErrorText());\n    end;\n\n    procedure Log(): Text\n    begin\n        exit(GetLastErrorText());\n    end;\n\n    local procedure GetLastErrorText(): Text\n    begin\n        exit('');\n    end;\n}\n#endif\n";
    let other = "codeunit 70710 \"WB Other\"\n{\n    procedure Q()\n    begin\n    end;\n}\n";
    // Not its own copy: "WB Azure2"'s call names a procedure only "WB Other2" declares (under
    // the same `#if USEX`, so no other rule binds it in a dependency): undecided, never bound.
    let azure2 = "#if USEX\ncodeunit 70711 \"WB Azure2\"\n{\n    procedure Save(): Text\n    begin\n        exit(GetLastErrorText());\n    end;\n}\n#endif\n";
    let other2 = "codeunit 70711 \"WB Other2\"\n{\n#if USEX\n    procedure GetLastErrorText(): Text\n    begin\n        exit('');\n    end;\n#endif\n}\n";
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_Dep652_1.0.0.0.app"),
        DEP_GUID,
        "Dep652",
        "1.0.0.0",
        &symbols,
        &[
            ("src/Azure.Codeunit.al", azure),
            ("src/Other.Codeunit.al", other),
            ("src/Azure2.Codeunit.al", azure2),
            ("src/Other2.Codeunit.al", other2),
        ],
        r#"<PreprocessorSymbols><PreprocessorSymbol Name="BC25" /></PreprocessorSymbols>"#,
    );
    let out = Command::new(env!("CARGO_BIN_EXE_aldump"))
        .arg("--dependency-bodies-stats")
        .arg("--sites")
        .arg(&ws)
        .env("RUST_LOG", "off")
        .output()
        .expect("run aldump");
    assert!(
        out.status.success(),
        "aldump failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
    let sites: Vec<(String, String)> = v["unknownSites"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["file"].as_str().unwrap_or_default().to_string(),
                s["reason"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    assert_eq!(
        sites,
        [(
            "src/Azure2.Codeunit.al".to_string(),
            "bindingUndecided".to_string()
        )],
        "{v:#}"
    );
    assert!(
        v["all"]["resolvedSource"].as_u64().unwrap_or(0) >= 2,
        "precondition: the two calls bind the local procedure: {v:#}"
    );
}
