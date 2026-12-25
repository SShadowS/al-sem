//! ENG-651: a table procedure named like a record built-in counts only in the builds that
//! declare it. alc 18.0.41 (`/work/.al-sem/engine-notes/eng651/alc`): with `#if FEATURE
//! procedure Insert()` on the table, a call under `#if not FEATURE` binds the platform `Insert`;
//! under `#if FEATURE` the procedure hides it (AL0524); a call with no `#if` is either, by build.
//! The resolver took the lone procedure for every call, so the platform insert, its trigger and
//! its table events were lost: `prove` said a wrong `no`.

use std::path::Path;
use std::process::Command;

const SOURCE: &str = r#"table 50651 "CP Entry"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

#if FEATURE
    // Inserts nothing (the platform insert never runs where this hides it).
    procedure Insert()
    begin
    end;
#endif
}
codeunit 50652 "CP Mgt"
{
    procedure WithOff()
    var
        R: Record "CP Entry";
    begin
#if not FEATURE
        with R do
            Insert();
#endif
    end;

    procedure MemberOff()
    var
        R: Record "CP Entry";
    begin
#if not FEATURE
        R.Insert();
#endif
    end;

    procedure WithOn()
    var
        R: Record "CP Entry";
    begin
#if FEATURE
        with R do
            Insert();
#endif
    end;

    procedure MemberOn()
    var
        R: Record "CP Entry";
    begin
#if FEATURE
        R.Insert();
#endif
    end;

    procedure WithAny()
    var
        R: Record "CP Entry";
    begin
        with R do
            Insert();
    end;

    procedure MemberAny()
    var
        R: Record "CP Entry";
    begin
        R.Insert();
    end;

    // sol r1: a call result takes the member arm of its own.
    procedure ResultOff()
    begin
#if not FEATURE
        GetEntry().Insert();
#endif
    end;

    procedure ResultAny()
    begin
        GetEntry().Insert();
    end;

    // sol r1: `CP Defined`'s file defines FEATURE itself, so its `Insert` is in every build
    // and hides the platform's here too (alc 18.0.41: AL0524; `alc-define`).
    procedure DefinedOff()
    var
        R: Record "CP Defined";
    begin
#if not FEATURE
        R.Insert();
#endif
    end;

    local procedure GetEntry(): Record "CP Entry"
    var
        R: Record "CP Entry";
    begin
        exit(R);
    end;
}
"#;

// Opus r2: the CALLER's file sets its symbols: its `#if not FEATURE` code is live in every
// build, the ones where the app defines FEATURE (and `CP Entry` has `Insert`) included.
const UNDEF_CALLER: &str = r#"#undef FEATURE
codeunit 50654 "CP Undef"
{
    procedure UndefOff()
    var
        R: Record "CP Entry";
    begin
#if not FEATURE
        R.Insert();
#endif
    end;
}
"#;

const DEFINED: &str = r#"#define FEATURE
table 50653 "CP Defined"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

#if FEATURE
    procedure Insert()
    begin
    end;
#endif
}
"#;

fn workspace() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e651e651-0000-4000-8000-000000000651","name":"ENG651","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/a.al"), SOURCE).unwrap();
    std::fs::write(ws.join("src/b.al"), DEFINED).unwrap();
    std::fs::write(ws.join("src/c.al"), UNDEF_CALLER).unwrap();
    t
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

/// Discrimination (2026-12-16): the every-build condition on the hiding rule (full.rs) off fails
/// `WithAny` here (a definite `no`); restored, passes. The build filter is pinned by the graph
/// test below: these answers stay `yes` without it, since the hiding rule alone keeps the
/// platform reading.
#[test]
fn a_table_procedure_counts_only_in_the_builds_that_declare_it() {
    let t = workspace();
    let inv = alsem(
        t.path(),
        &["fingerprint", "ws", "--inventory-only", "--format", "json"],
    );
    let answer = |name: &str| -> String {
        let id = inv["payload"]["routineInventory"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["routineName"] == name)
            .unwrap_or_else(|| panic!("precondition: {name} is in the inventory"))
            ["stableRoutineId"]
            .as_str()
            .unwrap()
            .to_string();
        let v = alsem(
            t.path(),
            &[
                "prove",
                "ws",
                &id,
                "writes-table:CP Entry",
                "--deterministic",
            ],
        );
        crate::cli_prove_unknown_record::answer_or_not_known(&v["payload"]["result"])
    };
    // The found insert under a `with` is on a record not known to be stored (ENG-1026).
    let cases = [
        // No build of the call has the procedure: the platform insert runs.
        ("WithOff", "record-not-known"),
        ("MemberOff", "yes"),
        // Every build of the call has it: it hides the platform insert and writes nothing.
        ("WithOn", "no"),
        ("MemberOn", "no"),
        // Some builds have it, some do not: the platform insert is one reading.
        ("WithAny", "record-not-known"),
        ("MemberAny", "yes"),
        // The same for a call result (sol r1: the member arm's own hiding rule).
        // Nothing says whether the returned record is stored (ENG-1026).
        ("ResultOff", "record-not-known"),
        ("ResultAny", "record-not-known"),
    ];
    let got = cases.map(|(name, _)| (name, answer(name)));
    assert_eq!(got, cases.map(|(name, want)| (name, want.to_string())));
}

/// The unconditional call keeps both readings: `alsem graph` still has its edge to the table's
/// procedure, as an over-approximate one (the platform may run instead), while a call no build
/// of which has the procedure has no edge to it.
///
/// Discrimination (2026-12-16): the build filter in `resolve_in_extendable_scope` off fails
/// `MemberOff` (an `OverApprox` edge to the procedure); the every-build condition off fails
/// `WithAny` (`Resolved`); `same_symbols` without its `#define` checks fails `DefinedOff`
/// (no edge); without only its caller-side check, `UndefOff`; each restored, passes.
#[test]
fn an_unconditional_call_keeps_the_procedure_as_one_reading() {
    let t = workspace();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("graph")
        .arg(t.path().join("ws"))
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let rows: Vec<serde_json::Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let node = |object: &str, member: &str| -> String {
        rows.iter()
            .find(|r| {
                r["t"] == "node" && r["v"]["objectName"] == object && r["v"]["memberName"] == member
            })
            .unwrap_or_else(|| panic!("precondition: node {object}.{member}"))["v"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let edge_from = |object: &str, caller: &str, table: &str| -> Option<String> {
        let (from, to) = (node(object, caller), node(table, "Insert"));
        rows.iter()
            .find(|r| r["t"] == "edge" && r["v"]["caller"] == from && r["v"]["callee"] == to)
            .map(|r| r["v"]["confidence"].as_str().unwrap().to_string())
    };
    let edge = |caller: &str, table: &str| edge_from("CP Mgt", caller, table);
    let confidence = |caller: &str| edge(caller, "CP Entry");
    assert_eq!(
        confidence("MemberOn").as_deref(),
        Some("Resolved"),
        "precondition"
    );
    assert_eq!(confidence("MemberOff"), None);
    assert_eq!(confidence("WithOff"), None);
    assert_eq!(confidence("ResultOff"), None);
    // sol r1: a file that defines its symbols itself is not compared with the caller's
    // build: its procedure stays a reading of the call.
    assert!(edge("DefinedOff", "CP Defined").is_some(), "DefinedOff");
    // Opus r2: the same when the caller's file sets its symbols.
    assert!(
        edge_from("CP Undef", "UndefOff", "CP Entry").is_some(),
        "UndefOff"
    );
    // A call result's platform operation is a record operation of its own (ENG-479), so its
    // edge to the procedure stays `Resolved`; `prove` above pins its both readings.
    for caller in ["WithAny", "MemberAny"] {
        let c = confidence(caller);
        assert!(
            c.as_deref().is_some_and(|c| c != "Resolved"),
            "{caller} -> Insert: {c:?}"
        );
    }
}

const DEP_GUID: &str = "e651e651-0000-4000-8000-0000000000de";

/// Opus r1: a source dependency's `#if` reads the symbols that app was built with, not the
/// caller's. `CP Dep` (built without `CLEAN25`) declares `Insert` under `#if not CLEAN25`; a
/// workspace call under `#if CLEAN25` still binds it (the package has it), so the build filter
/// must not compare the two: the procedure stays a reading of the call, and its write of
/// `CP Dep Log` is seen.
///
/// Discrimination (2026-12-16): `same_symbols` without its app check fails this (the
/// procedure dropped: `no`); restored, passes.
#[test]
fn a_dependencys_conditional_procedure_is_not_judged_by_the_callers_build() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"e651e651-0000-4000-8000-000000000652","name":"ENG651X","publisher":"t","version":"1.0.0.0","runtime":"13.0","preprocessorSymbols":["CLEAN25"],"dependencies":[{{"id":"{DEP_GUID}","name":"Dep651","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(
        ws.join("src/a.al"),
        r#"codeunit 50660 "CPX Mgt"
{
    procedure DepClean()
    var
        R: Record "CP Dep";
    begin
#if CLEAN25
        R.Insert();
#endif
    end;
}
"#,
    )
    .unwrap();
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Tables":[{{"Id":70650,"Name":"CP Dep","Fields":[{{"Id":1,"Name":"K","TypeDefinition":{{"Name":"Integer"}}}}],"Methods":[{{"Name":"Insert","Parameters":[]}}]}},{{"Id":70651,"Name":"CP Dep Log","Fields":[{{"Id":1,"Name":"K","TypeDefinition":{{"Name":"Integer"}}}}]}}],"AppId":"{DEP_GUID}","Name":"Dep651","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_Dep651_1.0.0.0.app"),
        DEP_GUID,
        "Dep651",
        "1.0.0.0",
        &symbols,
        &[
            (
                "src/Dep.Table.al",
                r#"table 70650 "CP Dep"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

#if not CLEAN25
    procedure Insert()
    var
        L: Record "CP Dep Log";
    begin
        L.Insert();
    end;
#endif
}
"#,
            ),
            (
                "src/DepLog.Table.al",
                "table 70651 \"CP Dep Log\"\n{\n    fields { field(1; K; Integer) { } }\n    keys { key(PK; K) { } }\n}\n",
            ),
        ],
        "",
    );
    let inv = alsem(
        t.path(),
        &["fingerprint", "ws", "--inventory-only", "--format", "json"],
    );
    let id = inv["payload"]["routineInventory"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["routineName"] == "DepClean")
        .expect("precondition: DepClean is in the inventory")["stableRoutineId"]
        .as_str()
        .unwrap()
        .to_string();
    let answer = alsem(
        t.path(),
        &[
            "prove",
            "ws",
            &id,
            "writes-table:CP Dep Log",
            "--deterministic",
        ],
    );
    // Never a definite `no`: the procedure (and its write) stays a reading. The call reads
    // `unknown`: a dependency's procedure that is only one reading of a call goes out as an
    // unresolved site (ENG-654; unconditional, it hides the platform method: `yes`).
    assert_ne!(answer["payload"]["result"]["answer"], "no", "{answer:#}");
    assert!(
        answer["payload"]["result"]["answer"].is_string(),
        "an answer: {answer:#}"
    );
}

const DEP2_GUID: &str = "e651e651-0000-4000-8000-0000000000df";

/// sol r2: a call INSIDE a dependency, to a table procedure of the same dependency. The table's
/// file sets `#define FEATURE` itself and declares `Insert` under `#if FEATURE`, so alc puts the
/// procedure in every build (AL0524) and the call under `#if not FEATURE` in another file binds
/// it. Only workspace files are scanned for `#define`, so `same_symbols` must not compare a
/// dependency's guards (its Workspace-tier check): the procedure stays a reading, and its write
/// of `CP Dep2 Log` is seen.
///
/// Discrimination (2026-12-16): `same_symbols` without its Workspace-tier check fails this
/// (the procedure dropped: `no`); restored, passes.
#[test]
fn a_dependencys_own_define_is_not_judged_without_its_text() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"e651e651-0000-4000-8000-000000000653","name":"ENG651Y","publisher":"t","version":"1.0.0.0","runtime":"13.0","dependencies":[{{"id":"{DEP2_GUID}","name":"Dep651b","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(
        ws.join("src/a.al"),
        r#"codeunit 50661 "CPY Mgt"
{
    procedure ViaDep()
    var
        M: Codeunit "CP Dep2 Mgt";
    begin
        M.DoInsert();
    end;
}
"#,
    )
    .unwrap();
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Tables":[{{"Id":70660,"Name":"CP Dep2","Fields":[{{"Id":1,"Name":"K","TypeDefinition":{{"Name":"Integer"}}}}],"Methods":[{{"Name":"Insert","Parameters":[]}}]}},{{"Id":70661,"Name":"CP Dep2 Log","Fields":[{{"Id":1,"Name":"K","TypeDefinition":{{"Name":"Integer"}}}}]}}],"Codeunits":[{{"Id":70662,"Name":"CP Dep2 Mgt","Methods":[{{"Name":"DoInsert","Parameters":[]}}]}}],"AppId":"{DEP2_GUID}","Name":"Dep651b","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_Dep651b_1.0.0.0.app"),
        DEP2_GUID,
        "Dep651b",
        "1.0.0.0",
        &symbols,
        &[
            (
                "src/Dep2.Table.al",
                r#"#define FEATURE
table 70660 "CP Dep2"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

#if FEATURE
    procedure Insert()
    var
        L: Record "CP Dep2 Log";
    begin
        L.Insert();
    end;
#endif
}
"#,
            ),
            (
                "src/Dep2Log.Table.al",
                "table 70661 \"CP Dep2 Log\"\n{\n    fields { field(1; K; Integer) { } }\n    keys { key(PK; K) { } }\n}\n",
            ),
            (
                "src/Dep2Mgt.Codeunit.al",
                r#"codeunit 70662 "CP Dep2 Mgt"
{
    procedure DoInsert()
    var
        R: Record "CP Dep2";
    begin
#if not FEATURE
        R.Insert();
#endif
    end;
}
"#,
            ),
        ],
        "",
    );
    let inv = alsem(
        t.path(),
        &["fingerprint", "ws", "--inventory-only", "--format", "json"],
    );
    let id = inv["payload"]["routineInventory"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["routineName"] == "ViaDep")
        .expect("precondition: ViaDep is in the inventory")["stableRoutineId"]
        .as_str()
        .unwrap()
        .to_string();
    let answer = alsem(
        t.path(),
        &[
            "prove",
            "ws",
            &id,
            "writes-table:CP Dep2 Log",
            "--deterministic",
        ],
    );
    // Never a definite `no` (ENG-654 may leave it `unknown` rather than `yes`).
    assert_ne!(answer["payload"]["result"]["answer"], "no", "{answer:#}");
    assert!(
        answer["payload"]["result"]["answer"].is_string(),
        "an answer: {answer:#}"
    );
}
