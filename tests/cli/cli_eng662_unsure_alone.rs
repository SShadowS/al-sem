//! ENG-662: a procedure that may be absent from the call's build (`routine_build_unsure`: its
//! `#if` contradicts the call's, but its file sets its own symbols, which the engine does not
//! read: ENG-660) answers the call only where nothing else would if it were absent.
//! alc 18.0.41 (`/work/.al-sem/engine-notes/eng662/alc/RESULTS.md`, probes I and I2): with the
//! call under `#if not FEATURE` and FEATURE in no app.json, a table extension's
//! `#if FEATURE` procedure `P` binds when its file says `#define FEATURE`, and the dependency's
//! `P` binds when it says `#define OTHER`; a table's own `Count` against the platform's alike.
//! The engine cannot tell the two files apart, so every such call reads `unknown` (ENG-659 and
//! ENG-660 lift these rows), where master bound the procedure as an exact route.
//!
//! Each procedure writes its own log table, so `prove writes-table` names the one bound.

use std::path::Path;
use std::process::Command;

const DEP_GUID: &str = "e662e662-0000-4000-8000-0000000000de";

/// Sets OTHER, never FEATURE: every `#if FEATURE` procedure here is absent in every build, but
/// the engine only knows that the file sets symbols.
const TABLE: &str = r#"#define OTHER
table 50662 "OG Tab"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

#if FEATURE
    procedure SetRecFilter()
    var
        L: Record "OG FilterLog";
    begin
        L.Insert();
    end;

    procedure Zed()
    var
        L: Record "OG ZedLog";
    begin
        L.Insert();
    end;

    procedure Calc3()
    var
        L: Record "OG Tab3Log";
    begin
        L.Insert();
    end;

    procedure Calc5(): Integer
    var
        L: Record "OG Tab5Log";
    begin
        L.Insert();
    end;

    procedure Zed2()
    var
        L: Record "OG Zed2Log";
    begin
        L.Insert();
    end;

    procedure Add()
    var
        L: Record "OG AddLog";
    begin
        L.Insert();
    end;

    procedure GetFilters(): Text
    begin
    end;

    procedure GetFilters(i: Integer): Text
    begin
    end;

    procedure Update(b: Boolean)
    begin
    end;

    procedure Zed3(a: Integer)
    begin
    end;

    procedure Zed3(b: Text)
    begin
    end;
#endif

    procedure GoThis()
    begin
#if not FEATURE
        this.SetRecFilter();
#endif
    end;

    procedure GoBareThis()
    begin
#if not FEATURE
        SetRecFilter();
#endif
    end;
}
"#;

const LOGS: &[(u32, &str)] = &[
    (50663, "OG ExtLog"),
    (50664, "OG Ext2Log"),
    (50665, "OG FilterLog"),
    (50666, "OG ZedLog"),
    (50667, "OG PageLog"),
    (50668, "OG BareLog"),
    (50669, "OG Tab3Log"),
    (50677, "OG OwnLog"),
    (50678, "OG SelfLog"),
    (50679, "OG BaseLog4"),
    (50681, "OG OpLog"),
    (50682, "OG ExtLog3"),
    (50683, "OG RunLog"),
    (50684, "OG OnRunLog"),
    (50686, "OG AddLog"),
    (50687, "OG Tab5Log"),
    (50688, "OG OwnLog5"),
    (50689, "OG Zed2Log"),
    (50691, "OG Log7"),
    (50695, "OG ReqLog"),
    (50699, "OG Log7b"),
];

/// Two reports whose dataitem over `OG Tab` calls `Zed()` (maybe absent there); the request page
/// table is the later place (ENG-595's order). `OG Req Tab` declares a `Zed` in every build;
/// `OG ReqLog` declares none.
const REPORTS: &str = r#"table 50696 "OG Req Tab"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    procedure Zed()
    var
        L: Record "OG ReqLog";
    begin
        L.Insert();
    end;

    procedure GetFilters(i: Integer): Text
    begin
    end;
}
report 50697 "OG Rep Later"
{
    dataset
    {
        dataitem(D1; "OG Tab")
        {
            trigger OnAfterGetRecord()
            begin
#if not FEATURE
                Zed();
#endif
            end;
        }
    }
    requestpage
    {
        SourceTable = "OG Req Tab";
    }
}
report 50698 "OG Rep None"
{
    dataset
    {
        dataitem(D1; "OG Tab")
        {
            trigger OnPreDataItem()
            begin
#if not FEATURE
                Zed();
#endif
            end;
        }
    }
    requestpage
    {
        SourceTable = "OG ReqLog";
    }
}
"#;

/// The table extension of the dependency's table (probe I's shape): `P`, `Modify` and `P3(Text)`
/// maybe absent, `P2` and the `local` `P3(Integer)` in every build.
const EXT: &str = r#"#define OTHER
tableextension 50670 "OG X" extends "OGD Entry"
{
#if FEATURE
    procedure P()
    var
        L: Record "OG ExtLog";
    begin
        L.Insert();
    end;

    procedure Modify()
    var
        L: Record "OG OpLog";
    begin
        L.Insert();
    end;

    procedure P3(t: Text)
    var
        L: Record "OG ExtLog3";
    begin
        L.Insert();
    end;
#endif

    local procedure P3(i: Integer)
    begin
    end;

    procedure P2()
    var
        L: Record "OG Ext2Log";
    begin
        L.Insert();
    end;
}
"#;

const PAGES_DEFINED: &str = r#"#define OTHER
page 50671 "OG Page"
{
    SourceTable = "OG Tab";
#if FEATURE
    procedure SetTableView(var R: Record "OG Tab")
    var
        L: Record "OG PageLog";
    begin
        L.Insert();
    end;
#endif
}
page 50672 "OG Page2"
{
#if FEATURE
    procedure Update(b: Boolean)
    var
        L: Record "OG BareLog";
    begin
        L.Insert();
    end;
#endif
}
"#;

const PAGES: &str = r#"pageextension 50673 "OG PX2" extends "OG Page2"
{
    procedure Go2()
    begin
#if not FEATURE
        Update(true);
#endif
    end;

    procedure GoWith()
    var
        W: Record "OG Tab";
    begin
#if not FEATURE
        with W do
            Update(true);
#endif
    end;
}
page 50674 "OG Page3"
{
    SourceTable = "OG Tab";

    procedure Calc3()
    var
        L: Record "OG OwnLog";
    begin
        L.Insert();
    end;

    procedure Go3()
    begin
#if not FEATURE
        Calc3();
#endif
    end;
}
page 50675 "OG Page4"
{
    procedure Q()
    var
        L: Record "OG BaseLog4";
    begin
        L.Insert();
    end;
}
page 50693 "OG Page5"
{
    SourceTable = "OG Tab";

    procedure Calc5(): Integer
    var
        L: Record "OG OwnLog5";
    begin
        L.Insert();
    end;

    procedure Go5(): Integer
    begin
#if not FEATURE
        exit(Calc5);
#endif
    end;
}
page 50694 "OG Page6"
{
    SourceTable = "OG Tab";

    procedure Zed2(a: Integer)
    begin
    end;

    procedure Go6()
    begin
#if not FEATURE
        Zed2();
#endif
    end;
}
tableextension 50692 "OG TX" extends "OG Tab"
{
    procedure GoAdd()
    begin
#if not FEATURE
        Add();
#endif
    end;
}
"#;

/// A codeunit whose `Run(var R)` may be absent (sol r1 P1-d), and a page extension of a page no
/// app declares (its base is not known) with an own procedure that may be absent (Opus r1 P2-2).
const RUNNER: &str = r#"#define OTHER
codeunit 50685 "OG Runner"
{
    TableNo = "OG Tab";

    trigger OnRun()
    var
        L: Record "OG OnRunLog";
    begin
        L.Insert();
    end;

#if FEATURE
    procedure Run(var R: Record "OG Tab")
    var
        L: Record "OG RunLog";
    begin
        L.Insert();
    end;
#endif
}
#pragma implicitwith disable
pageextension 50690 "OG PX7" extends "OG Missing"
{
#if FEATURE
    procedure Foo()
    var
        L: Record "OG Log7";
    begin
        L.Insert();
    end;

    procedure Foo2(): Integer
    var
        L: Record "OG Log7b";
    begin
        L.Insert();
    end;
#endif

    procedure Go7()
    begin
#if not FEATURE
        Foo();
#endif
    end;

    procedure Go7b(): Integer
    begin
#if not FEATURE
        exit(Foo2);
#endif
    end;

    procedure Go7c(): Integer
    begin
#if not FEATURE
        exit(this.Foo2);
#endif
    end;
}
"#;

/// ENG-706: a codeunit whose own `GetLastErrorText` may be absent; the bare call's other reading
/// is the platform's (site A in a scope with no implicit record).
const ERR_706: &str = r#"#define OTHER
codeunit 50710 "OG Err"
{
#if FEATURE
    procedure GetLastErrorText(): Text
    begin
    end;
#endif

    procedure GoErr()
    begin
#if not FEATURE
        GetLastErrorText();
#endif
    end;
}
page 50717 "OG PageThree"
{
    SourceTable = "OG Tab";
#if FEATURE
    procedure Update(b: Boolean)
    begin
    end;
#endif

    procedure GoThree()
    begin
#if not FEATURE
        Update(true);
#endif
    end;
}
page 50711 "OG PageFlt"
{
    SourceTable = "OG Tab";

    procedure GoFlt(): Text
    begin
#if not FEATURE
        exit(GetFilters());
#endif
    end;
}
report 50713 "OG Rep Open"
{
    dataset
    {
        dataitem(D1; "OG Tab")
        {
            trigger OnPostDataItem()
            begin
#if not FEATURE
                if GetFilters(1) = '' then;
#endif
            end;
        }
    }
    requestpage
    {
        SourceTable = "OG Req Tab";
    }
}
report 50714 "OG Rep Nope"
{
    dataset
    {
        dataitem(D2; "OG Tab")
        {
            trigger OnAfterGetRecord()
            begin
#if not FEATURE
                Zed();
#endif
            end;
        }
    }
    requestpage
    {
        SourceTable = "OG Nope";
    }
}
report 50716 "OG Rep Same"
{
    dataset
    {
        dataitem(D3; "OG Tab")
        {
            trigger OnAfterGetRecord()
            begin
#if not FEATURE
                Zed();
#endif
            end;

            trigger OnPreDataItem()
            begin
#if not FEATURE
                SetRecFilter();
#endif
            end;

            trigger OnPostDataItem()
            var
                V: Variant;
            begin
#if not FEATURE
                Zed3(V);
#endif
            end;
        }
    }
    requestpage
    {
        SourceTable = "OG Tab";
    }
}
page 50715 "OG PageCol"
{
    SourceTable = "OG Tab";

    procedure GetFilters(i: Integer): Text
    begin
    end;

    procedure GoCol()
    begin
#if not FEATURE
        if GetFilters(1) = '' then;
#endif
    end;
}
"#;

/// ENG-659's rows (review r1): a report with a maybe-absent `SetTableView`, a page whose
/// `Update` may be absent, and a page with no procedure of the extension's name. The file sets
/// its own symbols, so each `#if FEATURE` procedure is build-unsure (ENG-662).
const BASES_659: &str = r#"#define OTHER
report 50700 "OG Rep"
{
    ProcessingOnly = true;
    dataset
    {
        dataitem(D; "OG Tab") { }
    }
#if FEATURE
    procedure SetTableView(var R: Record "OG Tab")
    begin
    end;
#endif
}
page 50701 "OG Page7"
{
    SourceTable = "OG Tab";
#if FEATURE
    procedure Update(b: Boolean)
    begin
    end;
#endif
}
page 50704 "OG Page8"
{
    SourceTable = "OG Tab";
}
page 50706 "OG Page9"
{
    SourceTable = "OGD Entry";

    procedure GoRec()
    begin
#if not FEATURE
        P();
#endif
    end;
}
codeunit 50707 "OG BgTask"
{
    trigger OnRun()
    begin
    end;
}
page 50708 "OG Page10"
{
    SourceTable = "OG Tab";
#if FEATURE
    procedure EnqueueBackgroundTask(var TaskId: Integer; CodeunitId: Integer)
    begin
    end;
#endif

    procedure GoBg()
    var
        TaskId: Integer;
    begin
#if not FEATURE
        this.EnqueueBackgroundTask(TaskId, Codeunit::"OG BgTask");
#endif
    end;

    procedure GoBareBg()
    var
        TaskId: Integer;
    begin
#if not FEATURE
        EnqueueBackgroundTask(TaskId, Codeunit::"OG BgTask");
#endif
    end;
}
page 50709 "OG Page11"
{
    SourceTable = "OG Tab";
#if FEATURE
    procedure Editable(): Boolean
    begin
    end;
#endif
}
codeunit 50705 "OG Mgt7"
{
    procedure EditOff(): Boolean
    var
        P: Page "OG Page11";
    begin
#if not FEATURE
        exit(P.Editable);
#endif
    end;

    procedure RepOff()
    var
        R: Record "OG Tab";
        Rep: Report "OG Rep";
    begin
#if not FEATURE
        Rep.SetTableView(R);
#endif
    end;
}
"#;

const EXTS_659: &str = r#"#define OTHER
pageextension 50702 "OG PX7" extends "OG Page7"
{
#if FEATURE
    procedure Update(b: Boolean)
    begin
    end;
#endif

    procedure GoBoth()
    begin
#if not FEATURE
        this.Update(true);
#endif
    end;
}
pageextension 50703 "OG PX8" extends "OG Page8"
{
#if FEATURE
    procedure SetTableView(var R: Record "OG Tab")
    begin
    end;
#endif

    procedure GoExtPage()
    var
        R: Record "OG Tab";
    begin
#if not FEATURE
        this.SetTableView(R);
#endif
    end;
}
"#;

const SELF_EXT: &str = r#"#define OTHER
pageextension 50676 "OG PX4" extends "OG Page4"
{
#if FEATURE
    procedure Q()
    var
        L: Record "OG SelfLog";
    begin
        L.Insert();
    end;
#endif

    procedure Go4()
    begin
#if not FEATURE
        this.Q();
#endif
    end;
}
"#;

const CALLER: &str = r#"codeunit 50680 "OG Mgt"
{
    procedure ExtP()
    var
        R: Record "OGD Entry";
    begin
#if not FEATURE
        R.P();
#endif
    end;

    procedure ExtP2()
    var
        R: Record "OGD Entry";
    begin
#if not FEATURE
        R.P2();
#endif
    end;

    procedure FilterOff()
    var
        W: Record "OG Tab";
    begin
#if not FEATURE
        W.SetRecFilter();
#endif
    end;

    procedure ZedOff()
    var
        W: Record "OG Tab";
    begin
#if not FEATURE
        W.Zed();
#endif
    end;

    procedure PageOff()
    var
        W: Record "OG Tab";
        P: Page "OG Page";
    begin
#if not FEATURE
        P.SetTableView(W);
#endif
    end;

    procedure ExtOp()
    var
        R: Record "OGD Entry";
    begin
#if not FEATURE
        R.Modify();
#endif
    end;

    procedure ExtP3()
    var
        R: Record "OGD Entry";
    begin
#if not FEATURE
        R.P3('x');
#endif
    end;

    procedure CuRun()
    var
        W: Record "OG Tab";
        Cu: Codeunit "OG Runner";
    begin
#if not FEATURE
        Cu.Run(W);
#endif
    end;
}
"#;

pub(crate) fn alsem(cwd: &Path, args: &[&str]) -> serde_json::Value {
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

/// `prove <routine> writes-table:<table>` for each case, in workspace `ws` under `root`.
pub(crate) fn answers(root: &Path, cases: &[(&str, &str)]) -> Vec<String> {
    let inv = alsem(
        root,
        &["fingerprint", "ws", "--inventory-only", "--format", "json"],
    );
    cases
        .iter()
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
            let writes = format!("writes-table:{table}");
            let answer = alsem(root, &["prove", "ws", &id, &writes, "--deterministic"]);
            answer["payload"]["result"]["answer"]
                .as_str()
                .unwrap_or_else(|| panic!("an answer: {answer:#}"))
                .to_string()
        })
        .collect()
}

fn log(id: u32, name: &str) -> String {
    format!(
        "table {id} \"{name}\"\n{{\n    fields {{ field(1; K; Integer) {{ }} }}\n    keys {{ key(PK; K) {{ }} }}\n}}\n"
    )
}

/// The workspace, and a source dependency whose table `OGD Entry` declares `P` and `P2` in
/// every build, each writing `OGD BaseLog`.
fn workspace() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"e662e662-0000-4000-8000-000000000662","name":"ENG662","publisher":"t","version":"1.0.0.0","dependencies":[{{"id":"{DEP_GUID}","name":"Dep662","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    let logs: String = LOGS.iter().map(|(id, name)| log(*id, name)).collect();
    for (file, text) in [
        ("t.al", TABLE),
        ("logs.al", logs.as_str()),
        ("x.al", EXT),
        ("pages-defined.al", PAGES_DEFINED),
        ("pages.al", PAGES),
        ("px4.al", SELF_EXT),
        ("c.al", CALLER),
        ("runner.al", RUNNER),
        ("reports.al", REPORTS),
        ("bases659.al", BASES_659),
        ("exts659.al", EXTS_659),
        ("err706.al", ERR_706),
    ] {
        std::fs::write(ws.join("src").join(file), text).unwrap();
    }
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Tables":[{{"Id":70662,"Name":"OGD Entry","Fields":[{{"Id":1,"Name":"K","TypeDefinition":{{"Name":"Integer"}}}}],"Methods":[{{"Name":"P","Parameters":[]}},{{"Name":"P2","Parameters":[]}},{{"Name":"Modify","Parameters":[]}},{{"Name":"P3","Parameters":[{{"Name":"t","TypeDefinition":{{"Name":"Text"}}}}]}}]}},{{"Id":70663,"Name":"OGD BaseLog","Fields":[{{"Id":1,"Name":"K","TypeDefinition":{{"Name":"Integer"}}}}]}}],"AppId":"{DEP_GUID}","Name":"Dep662","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_Dep662_1.0.0.0.app"),
        DEP_GUID,
        "Dep662",
        "1.0.0.0",
        &symbols,
        &[
            (
                "src/Entry.Table.al",
                r#"table 70662 "OGD Entry"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    procedure P()
    var
        L: Record "OGD BaseLog";
    begin
        L.Insert();
    end;

    procedure P2()
    var
        L: Record "OGD BaseLog";
    begin
        L.Insert();
    end;

    procedure Modify()
    var
        L: Record "OGD BaseLog";
    begin
        L.Insert();
    end;

    procedure P3(t: Text)
    var
        L: Record "OGD BaseLog";
    begin
        L.Insert();
    end;
}
"#,
            ),
            ("src/BaseLog.Table.al", log(70663, "OGD BaseLog").as_str()),
        ],
        "",
    );
    t
}

/// G1, the own-extension preference (probe I): the own table extension's `P` may be absent, so
/// it no longer hides the dependency's `P`, and the pair reads `unknown`. Master bound the
/// extension's (`OG ExtLog` yes, `OGD BaseLog` no). `P2`, in every build, still wins (the
/// control: `OG Ext2Log` yes, `OGD BaseLog` no).
///
/// Discrimination (2026-12-16): the own-extension preference without its "sure" test fails
/// this (`yes`, `no`, master's answer); restored, passes.
#[test]
fn a_maybe_absent_own_extension_procedure_hides_no_base() {
    let t = workspace();
    let got = answers(
        t.path(),
        &[
            ("ExtP", "OG ExtLog"),
            ("ExtP", "OGD BaseLog"),
            ("ExtP2", "OG Ext2Log"),
            ("ExtP2", "OGD BaseLog"),
        ],
    );
    assert_eq!(
        got,
        ["unknown", "unknown", "yes", "no"],
        "ExtP, then ExtP2 (ENG-660 reads ExtP: no, yes)"
    );
}

/// The Record row (probe I's `Count` shape, with `SetRecFilter`) and G4 (the page arm): a lone
/// procedure that may be absent leaves the platform method as the other reading. The Record
/// row was already `unknown` on master: `full.rs`'s `table_procedure_hides` (ENG-173/651)
/// takes a procedure missing from some build of the call as hiding nothing, so this row pins
/// that path. Master bound the page's procedure (`yes`). `Zed` has no platform namesake:
/// nothing else could take the call, so it still binds (the call compiles only where `Zed`
/// exists).
///
/// Discrimination (2026-12-16): the page arm's gate off fails `PageOff` (`yes`); restored,
/// passes.
#[test]
fn a_maybe_absent_procedure_leaves_the_platform_method_as_a_reading() {
    let t = workspace();
    let got = answers(
        t.path(),
        &[
            ("FilterOff", "OG FilterLog"),
            ("PageOff", "OG PageLog"),
            ("ZedOff", "OG ZedLog"),
        ],
    );
    assert_eq!(
        got,
        ["unknown", "unknown", "yes"],
        "FilterOff, PageOff, ZedOff"
    );
}

/// G3, the bare call: `Update(true)` in a page extension whose base's `Update` may be absent
/// leaves the page's own instance method as the other reading; `Calc3()` in a page whose
/// source table's `Calc3` may be absent leaves the page's own `Calc3`. Master bound the maybe
/// absent procedure (`OG BareLog` yes; `OG Tab3Log` yes, `OG OwnLog` no).
///
/// Discrimination (2026-12-16): the own-hit gate off fails `Go2` (`yes`); the place gate off,
/// `Go3` (`yes`, `no`); each restored, passes.
#[test]
fn a_maybe_absent_procedure_does_not_end_a_bare_call_search() {
    let t = workspace();
    let got = answers(
        t.path(),
        &[
            ("Go2", "OG BareLog"),
            ("Go3", "OG Tab3Log"),
            ("Go3", "OG OwnLog"),
        ],
    );
    assert_eq!(got, ["unknown", "unknown", "unknown"], "Go2, Go3, Go3");
}

/// The `this.` arm: the page extension's own `Q` may be absent, which leaves its base page's.
/// Master bound the extension's (`OG SelfLog` yes, `OG BaseLog4` no). alc 18.0.41 (probe J2)
/// refuses a page extension's procedure with its base page's parameter types (AL0440), so
/// here the base's is alc's answer; ENG-672's AL0440 rule, or ENG-660's same-object judgment,
/// lifts this row to `no`, `yes`.
///
/// Discrimination (2026-12-16): the `this.` gate off fails this (`yes`, `no`); restored,
/// passes.
#[test]
fn a_maybe_absent_own_procedure_leaves_the_base_as_a_reading() {
    let t = workspace();
    let got = answers(t.path(), &[("Go4", "OG SelfLog"), ("Go4", "OG BaseLog4")]);
    assert_eq!(got, ["unknown", "unknown"], "Go4");
}

/// F1 (sol r1 P1-a, Opus r1 P1-1): `R.Modify()` on the dependency's table, whose own extension's
/// `Modify` may be absent. The record operation keeps a procedure reading: the site never reads
/// as the platform `Modify` alone (bbc828ee8 answered a firm `no` for `OG OpLog`).
///
/// Discrimination (2026-12-16, two steps): G1's `buildUnsure` early return off alone still
/// passes (the scope's ambiguity reads `unknown` too; G1 only names the reason); with
/// `table_procedure_routes` also mapping `Ambiguous` to `None` again, fails (`no`); restored,
/// passes. G1's "sure" filter off fails `ExtP` (`yes`, `no`) and `ExtP3` (`yes`).
#[test]
fn a_record_operation_keeps_its_maybe_absent_procedure_as_a_reading() {
    let t = workspace();
    let got = answers(t.path(), &[("ExtOp", "OG OpLog")]);
    assert_eq!(got, ["unknown"], "ExtOp");
}

/// F2 (sol r1 P1-b): `exit(Calc5)` without parentheses, the source table's `Calc5` maybe absent
/// and the page's own `Calc5` the other reading: a call, never a value read dropped (both logs
/// read `no` when dropped).
///
/// Discrimination (2026-12-16): the `full.rs` parens-less check off fails this (`no`, `no`);
/// restored, passes.
#[test]
fn a_call_without_parentheses_to_a_maybe_absent_procedure_stays_a_call() {
    let t = workspace();
    let got = answers(t.path(), &[("Go5", "OG Tab5Log"), ("Go5", "OG OwnLog5")]);
    assert_eq!(got, ["unknown", "unknown"], "Go5");
}

/// F3 (sol r1 P1-c, Opus r1 P3-3): the own extension's sure `P3(Integer)` is `local`, so it
/// cannot justify the own-extension preference: its public `P3(Text)` may be absent, and the
/// base's `P3(Text)` is the other reading (`OG ExtLog3` read `yes` when it could).
///
/// Discrimination (2026-12-16): the visibility test in G1's filter off fails this (`yes`);
/// restored, passes.
#[test]
fn an_invisible_sure_overload_does_not_make_the_own_extension_win() {
    let t = workspace();
    let got = answers(t.path(), &[("ExtP3", "OG ExtLog3")]);
    assert_eq!(got, ["unknown"], "ExtP3");
}

/// F4 (sol r1 P1-d): `Cu.Run(W)` on a `TableNo` codeunit whose `Run(var R)` may be absent: the
/// platform run (its `OnRun`) is the other reading (`OG RunLog` read `yes`, `OG OnRunLog` `no`).
///
/// Discrimination (2026-12-16): `member_starts_object`'s build-unsure `Undecided` off fails this
/// (`yes`, `no`); restored, passes.
#[test]
fn a_maybe_absent_run_procedure_leaves_the_platform_run_as_a_reading() {
    let t = workspace();
    let got = answers(
        t.path(),
        &[("CuRun", "OG RunLog"), ("CuRun", "OG OnRunLog")],
    );
    assert_eq!(got, ["unknown", "unknown"], "CuRun");
}

/// Nothing else would take these calls, so the maybe-absent procedure still binds (the call
/// compiles only where it exists):
/// - F5 (sol r1 P2, Opus r1 P3-2): the page's own `Zed2(Integer)` is only an arity diagnostic
///   for `Zed2()`, never the other reading;
/// - F6 (sol and Opus r1 P2): `Add` is no bare-callable platform method (AL0118), though the
///   global catalog (every type's methods) lists it.
///
/// Discrimination (2026-12-16): an own arity diagnostic counted as an answer fails `Go6`
/// (`unknown`); any name counted as a bare-callable platform method fails both (`unknown`,
/// `unknown`); each restored, passes.
#[test]
fn a_maybe_absent_procedure_with_no_real_rival_still_binds() {
    let t = workspace();
    let got = answers(t.path(), &[("Go6", "OG Zed2Log"), ("GoAdd", "OG AddLog")]);
    assert_eq!(got, ["yes", "yes"], "Go6, GoAdd");
}

/// F5's later place (sol r1 P2, Opus r1 P3-1): a dataitem trigger's bare `Zed()`, its table's
/// `Zed` maybe absent. The request page table's `Zed` would take the call, so both read
/// `unknown`; a request page table with no `Zed` searched is no other reading, so the dataitem's
/// binds.
///
/// Discrimination (2026-12-16): no later place answering fails `OnAfterGetRecord` (`yes`,
/// `no`); every searched later place answering fails `OnPreDataItem` (`unknown`); each restored,
/// passes.
#[test]
fn a_later_place_with_the_name_is_the_other_reading() {
    let t = workspace();
    let got = answers(
        t.path(),
        &[
            ("OnAfterGetRecord", "OG ZedLog"),
            ("OnAfterGetRecord", "OG ReqLog"),
            ("OnPreDataItem", "OG ZedLog"),
        ],
    );
    assert_eq!(
        got,
        ["unknown", "unknown", "yes"],
        "OnAfterGetRecord (later place), OnPreDataItem (none)"
    );
}

/// F7 (Opus r1 P2-2): a page extension of a page no app declares; its own `Foo()` may be absent,
/// so it does not stand over the unknown base (`OG Log7` read `yes` when it did). Implicit `with`
/// is off, as in ENG-613's fixtures: with it on, the unknown page's source table is a place that
/// cannot be searched, and the call is undecided before this check.
///
/// Discrimination (2026-12-16): the check off in `hit_stands_over_unknown_base` fails this
/// (`yes`); restored, passes. (Without the pragma the break stayed green.)
#[test]
fn a_maybe_absent_own_procedure_does_not_stand_over_an_unknown_base() {
    let t = workspace();
    let got = answers(t.path(), &[("Go7", "OG Log7")]);
    assert_eq!(got, ["unknown"], "Go7");
}

/// sol r2 P1: the same extension's `exit(Foo2)` and `exit(this.Foo2)`, without parentheses: the
/// maybe-absent `Foo2` makes each a call (`unknown`), never a value read dropped (`no`).
///
/// Discrimination (2026-12-16): the bare site's `buildUnsure` back to `receiverOutOfClosure`
/// fails `Go7b` (`no`); the `this.` site's, `Go7c` (`no`); each restored, passes.
#[test]
fn a_call_without_parentheses_over_an_unknown_base_stays_a_call() {
    let t = workspace();
    let got = answers(t.path(), &[("Go7b", "OG Log7b"), ("Go7c", "OG Log7b")]);
    assert_eq!(got, ["unknown", "unknown"], "Go7b, Go7c");
}

/// F9 (Opus r1 P3-5): `this.SetRecFilter()` in a table whose own `SetRecFilter` may be absent:
/// the platform Record method is the other reading (`OG FilterLog` read `yes`).
///
/// Discrimination (2026-12-16): the table's Record-method test off fails this (`yes`); restored,
/// passes.
#[test]
fn this_call_to_a_maybe_absent_procedure_leaves_the_platform_method() {
    let t = workspace();
    let got = answers(t.path(), &[("GoThis", "OG FilterLog")]);
    assert_eq!(got, ["unknown"], "GoThis");
}

/// The graphify export's call targets of routine `from` (its folded name): each target as
/// `kind/id#name` (a routine) or the platform method's catalog id, with the route's condition,
/// sorted. graphify lists every route of an edge, a platform method's too.
pub(crate) fn call_targets(root: &Path, from: &str) -> Vec<(String, String)> {
    let out = Command::new(env!("CARGO_BIN_EXE_aldump"))
        .arg("--graphify-export")
        .arg(root.join("ws"))
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    let short = |id: &str| -> String {
        if id.starts_with("al:unresolved:") {
            return "unresolved".to_string();
        }
        if let Some(b) = id.strip_prefix("al:builtin:") {
            return b.to_string();
        }
        // al:rtn:<app>/<kind>/<id>#<name>/<arity>/<fp>
        let rest = id.strip_prefix("al:rtn:").unwrap_or(id);
        let rest = rest.split_once('/').map_or(rest, |(_, r)| r);
        rest.split('/').take(3).collect::<Vec<_>>().join("/")
    };
    let mut out: Vec<(String, String)> = v["edges"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| {
            matches!(
                e["relation"].as_str(),
                Some("calls" | "calls_builtin" | "calls_external" | "starts_background")
            )
        })
        .filter(|e| {
            e["source"]
                .as_str()
                .is_some_and(|s| s.contains(&format!("#{from}/")))
        })
        .map(|e| {
            (
                short(e["target"].as_str().unwrap_or_default()),
                e["condition"].as_str().unwrap_or("none").to_string(),
            )
        })
        .collect();
    out.sort();
    out
}

/// ENG-659: where ENG-662 read a maybe-absent procedure beside another reading as one unknown,
/// the edge now carries every reading, each `someBuilds` (ENG-707's `mark_two_readings`), on an
/// `Exact` edge. `prove` still reads the set as unknown (the model takes a multi-route edge as
/// ambiguous), so the rows above keep their answers. On master each site was one `buildUnsure`
/// unknown, with no target.
/// - `PageOff`, `RepOff`: a page's / report's member call: the procedure and the instance method.
/// - `GoThis`: `this.SetRecFilter` in a table: the procedure and the Record method.
/// - `Go4`: `this.Q` in a page extension: its own `Q` and the base page's (review r1, Opus P2-2:
///   pins the second reading).
/// - `GoBoth`: `this.Update` in a page extension whose base page's `Update` may be absent too:
///   three readings, the platform method the third (review r1, sol P1 / Opus P2-3).
/// - `GoExtPage`: `this.SetTableView` in a page extension whose base declares none: the page's
///   instance method (review r1, sol P1 / Opus P3-3: an extension's `this` is its page's
///   instance; on master the procedure alone, a definite answer where two readings exist).
/// - `ExtP`: the own table extension's `P` and the dependency's.
/// - `GoRec`: a bare `P()` in a page whose source table is the dependency's: through the implicit
///   `Rec`, the same pair as `ExtP` (review r1, Opus P3-2: site 3's other path).
/// - `GoBg`: the platform `EnqueueBackgroundTask` beside a procedure of its name: no start.
/// - `EditOff`: `exit(P.Editable)`, a call read as a value without parentheses: the pair kept as
///   the call it is (a parenless site whose routes hold a user procedure).
///
/// Discrimination (2026-12-18): each site's `mark_two_readings` left out fails its rows (no
/// condition); the base-unsure arm left out fails `GoBoth` (no `PageInstance::update`); the
/// extension kind not mapped to its base fails `GoExtPage` (the procedure alone, no condition);
/// `full.rs`'s parenless rule dropping a two-reading site fails `EditOff` (no target: the call
/// vanished, so its procedure's effects would too); `full.rs`'s `bg_start` reading every route
/// fails `GoBg` (an unconditional start of
/// `codeunit/50707#onrun`). The other reading's `extend` at each site is what `PageOff`/`RepOff`,
/// `Go4` and `ExtP`/`GoRec` list as their second target.
#[test]
fn a_maybe_absent_procedure_and_its_other_reading_are_both_on_the_edge() {
    let t = workspace();
    let rows = [
        "PageOff",
        "RepOff",
        "GoThis",
        "Go4",
        "GoBoth",
        "GoExtPage",
        "ExtP",
        "GoRec",
        "GoBg",
        "EditOff",
    ];
    let got: Vec<Vec<(String, String)>> = rows
        .iter()
        .map(|r| call_targets(t.path(), &r.to_lowercase()))
        .collect();
    let some = |targets: &[&str]| -> Vec<(String, String)> {
        targets
            .iter()
            .map(|t| (t.to_string(), "some_builds".to_string()))
            .collect()
    };
    let want = vec![
        some(&["PageInstance::settableview", "page/50671#settableview/1"]),
        some(&[
            "ReportInstance::settableview",
            "report/50700#settableview/1",
        ]),
        some(&["Record::setrecfilter", "table/50662#setrecfilter/0"]),
        some(&["page/50675#q/0", "pageextension/50676#q/0"]),
        some(&[
            "PageInstance::update",
            "page/50701#update/1",
            "pageextension/50702#update/1",
        ]),
        some(&[
            "PageInstance::settableview",
            "pageextension/50703#settableview/1",
        ]),
        some(&["table/70662#p/0", "tableextension/50670#p/0"]),
        some(&["table/70662#p/0", "tableextension/50670#p/0"]),
        // Two readings and no background start: the platform's start is one reading only.
        some(&[
            "PageInstance::enqueuebackgroundtask",
            "page/50708#enqueuebackgroundtask/2",
        ]),
        // `exit(P.Editable)` without parentheses: still the call (ENG-706 plan review r1, P1-3).
        some(&["PageInstance::editable", "page/50709#editable/0"]),
    ];
    assert_eq!(got, want, "{rows:?}");
}

/// ENG-706: a bare call's maybe-absent procedure is set aside and the search goes on as if it
/// were absent; the edge carries the procedure and what the search found, each `someBuilds`.
/// On master (ENG-662) each site was one `buildUnsure` unknown, with no target; `prove` still
/// reads the set as unknown (the rows above keep their answers).
/// - `Go2`: `Update(true)` in a page extension, its base's `Update` maybe absent (site A, no
///   implicit record): the base's procedure and the page's instance method (Step 4a).
/// - `Go3`: `Calc3()` in a page, its source table's `Calc3` maybe absent (site B): the table's
///   procedure and the page's own.
/// - `Go5`: the same as `exit(Calc5)`, without parentheses: kept as the call it is.
/// - `d1.OnAfterGetRecord`: a dataitem's `Zed()`, its table's maybe absent (site B): the dataitem
///   table's and the request page table's (the later place).
/// - `GoErr`: a codeunit's `GetLastErrorText()`, its own maybe absent (site A): the resolver pairs
///   the procedure with the platform's, and the verdict reader of the listed platform names
///   (`full.rs`'s `PlatformVerdict`) reads the pair as undecided: one `bindingUndecided` unknown.
/// - `Go7`: a page extension of a page no app declares: its base may hold any name, so the
///   maybe-absent `Foo` stays one unknown with no target.
/// - `GoFlt`: `GetFilters()` in a page, its source table's maybe absent (site B): the record's own
///   method takes the call where the procedure is absent, as `Rec.GetFilters()` would.
/// - `GoBareThis`: `SetRecFilter()` in a table, its own maybe absent: set aside as the own hit
///   and again as its record's, it is one target beside the Record method.
/// - `GoWith`: `Update(true)` inside `with W do`: `W` may hold `Update`, so the `with` guard
///   answers before anything is set aside (`withScopeGuard`).
/// - `d1.OnPostDataItem` (the `open` flag): `GetFilters(1)` in a dataitem, its table's maybe
///   absent; the record's own `GetFilters` takes no argument, so the search stops unsure at that
///   place, and the request page table's `GetFilters` behind it is never asked: one
///   `buildUnsure`, never the global builtin beside the procedure.
/// - `d2.OnAfterGetRecord`: `Zed()`, the request page table not known (`OG Nope`): the rest of
///   the search cannot be done (out of closure), so one `buildUnsure`.
/// - `GoCol` (the answer not concrete): `GetFilters(1)` in a page that declares one too, its
///   source table's maybe absent: with the table's set aside, the page's and the record's
///   method collide (`builtinPrecedenceCollision`), no answer to pair: one `buildUnsure`.
/// - `GoBareBg`: a bare `EnqueueBackgroundTask(..)` in a page whose own procedure of the name may
///   be absent: the procedure and the page's instance method, and no background start (the
///   platform's start is one reading only).
/// - `d3.OnAfterGetRecord` (review r1, sol P2): `Zed()` in a dataitem whose request page is over
///   the same table: the later place finds the same procedure, so there is no other reading and
///   it binds unmarked (marked alone, the model would read it as definite anyway). Its
///   `d3.OnPreDataItem` (orchestrator): `SetRecFilter()` there, a name the record's type also
///   has: the first place's Record method answers, so it stays two readings. A single route is
///   left only when nothing else takes the name: a Record method the bind is not sure of stops
///   the search unsure (`d1.OnPostDataItem`); a method of a bare-callable kind (System, Text, ..)
///   pairs at step 4; a global-catalog name of another kind (`Add`) collides at the later place,
///   so one `buildUnsure` (review r2, Opus P3-3). `d3.OnPostDataItem` (review r2, Opus P3-1):
///   `Zed3(V)` with a `Variant`, an overload set found at both places: the search's own answer
///   stands, the set as the arguments leave it, unmarked.
/// - `GoThree` (review r1, Opus): `Update(true)` in a page whose source table's `Update` and own
///   `Update` may both be absent: the table's (site B), then the page's (site A, at the final
///   return), then the page's instance method: three readings.
///
/// Discrimination (2026-12-18): no setting aside at site A fails `Go2` and `GoBareThis` (the
/// procedure alone, no condition); site B's `buildUnsure` return back fails `Go3`, `Go5`,
/// `d1.OnAfterGetRecord`, `GoFlt` and `GoBareThis` (unresolved); the wrapper not marking fails
/// every two-target row (no condition); no dedup by target fails `GoBareThis` (its procedure
/// twice). Each restored, passes. Turn 2 (2026-12-18): `d.open` never set fails
/// `d1.OnPostDataItem` (the procedure beside the kindless global `getfilters`, the request page
/// table never asked); the wrapper's `concrete` test off fails `GoCol` (the procedure kept,
/// marked, beside the collision); `full.rs`'s `bg_start` reading every route fails `GoBareBg`
/// (and ENG-659's `GoBg`: an unconditional start of `codeunit/50707#onrun`); the lone-route
/// return off fails `d3.OnAfterGetRecord` (the one route marked `some_builds`). Each restored,
/// passes. `d2.OnAfterGetRecord`'s unknown is caught by both `!scope_complete` and `concrete`
/// (the out-of-closure return sets the one and returns the other): the two off together fail it
/// (the procedure kept, marked, beside the unknown); restored, passes. Review r2 (Opus P3-1):
/// the search's own answer kept only for one route (the r1 rule) fails `d3.OnPostDataItem` (the
/// overload set marked `some_builds`); restored, passes.
#[test]
fn a_bare_call_keeps_its_maybe_absent_procedure_beside_what_the_search_finds() {
    let t = workspace();
    let rows = [
        "Go2",
        "Go3",
        "Go5",
        "d1.OnAfterGetRecord",
        "GoErr",
        "Go7",
        "GoFlt",
        "GoBareThis",
        "GoWith",
        "d1.OnPostDataItem",
        "d2.OnAfterGetRecord",
        "GoCol",
        "GoBareBg",
        "d3.OnAfterGetRecord",
        "GoThree",
        "d3.OnPreDataItem",
        "d3.OnPostDataItem",
    ];
    let got: Vec<Vec<(String, String)>> = rows
        .iter()
        .map(|r| call_targets(t.path(), &r.to_lowercase()))
        .collect();
    let some = |targets: &[&str]| -> Vec<(String, String)> {
        targets
            .iter()
            .map(|t| (t.to_string(), "some_builds".to_string()))
            .collect()
    };
    let unresolved = || vec![("unresolved".to_string(), "none".to_string())];
    let want = vec![
        some(&["PageInstance::update", "page/50672#update/1"]),
        some(&["page/50674#calc3/0", "table/50662#calc3/0"]),
        some(&["page/50693#calc5/0", "table/50662#calc5/0"]),
        some(&["table/50662#zed/0", "table/50696#zed/0"]),
        unresolved(),
        unresolved(),
        some(&["Record::getfilters", "table/50662#getfilters/0"]),
        some(&["Record::setrecfilter", "table/50662#setrecfilter/0"]),
        unresolved(),
        unresolved(),
        unresolved(),
        unresolved(),
        // Two readings and no background start (`starts_background` would list the codeunit).
        some(&[
            "PageInstance::enqueuebackgroundtask",
            "page/50708#enqueuebackgroundtask/2",
        ]),
        // One procedure, found at both places: no other reading, so it binds, unmarked.
        vec![("table/50662#zed/0".to_string(), "none".to_string())],
        some(&[
            "PageInstance::update",
            "page/50717#update/1",
            "table/50662#update/1",
        ]),
        // The same report, a name the record's type also has: its Record method answers at the
        // first place, so two readings (the later place is never reached).
        some(&["Record::setrecfilter", "table/50662#setrecfilter/0"]),
        // An overload set found at both places (review r2, Opus P3-1): the later place's own
        // answer, the set as the argument types leave it, never marked `some_builds`.
        vec![
            (
                "table/50662#zed3/1".to_string(),
                "ambiguous_dispatch".to_string(),
            ),
            (
                "table/50662#zed3/1".to_string(),
                "ambiguous_dispatch".to_string(),
            ),
        ],
    ];
    assert_eq!(got, want, "{rows:?}");
    // GoErr's unknown is the verdict reader's (`bindingUndecided`, ENG-382: the edge holds two
    // readings of a listed platform name), no longer `buildUnsure`; Go7, Go7b and Go7c keep
    // theirs, and the three fallbacks (`d1.OnPostDataItem`, `d2.OnAfterGetRecord`, `GoCol`) give
    // it. `GoWith` is the `with` guard's. The fixture holds no other site of these reasons.
    let out = Command::new(env!("CARGO_BIN_EXE_aldump"))
        .arg("--program-call-graph-stats")
        .arg(t.path().join("ws"))
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let by = &v["primaryScoped"]["unknownByReason"];
    assert_eq!(
        (
            by["bindingUndecided"].as_u64(),
            by["buildUnsure"].as_u64(),
            by["withScopeGuard"].as_u64(),
        ),
        (Some(1), Some(6), Some(1)),
        "{by:#}"
    );
}
