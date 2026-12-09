//! ENG-493: a label `V::M` in a table or page extension, `V` a `protected var` Option of the
//! base object, binds to that variable's member ordinal (the model's label scope holds the
//! base's protected vars, from the resolver's own read of them). The protected var is named
//! `Verbosity`, like the platform option type, so the old fallback took the label for the
//! platform type's value: no Integer, the label unresolved, every arm live.
//!
//! Each row states its precondition in `SOURCE` (the base's protected Option, the literal or
//! label passed, the arms) and asks `prove … writes-table:<T>`.
//!
//! Breaks (2026-12-09, `cargo test --test cli cli_eng493_inherited_protected_labels::`), each
//! red, then reverted and green:
//! - `resolve_label` reading `r.variables.iter()` (no inherited vars): the ordinal test fails
//!   (`TCaseHi` / `PCaseHi` reach `P493 Lo` and `P493 Else`, `TArgHi` / `PArgHi` reach
//!   `P493 Arg Lo`);
//! - `resolve_file_obligations` not handing over the base's list: the same six rows fail;
//! - `RoutineVariables::find` reading the inherited vars first: the shadow test fails
//!   (`TArgShadow` reaches `P493 Arg Lo`, not `P493 Arg Hi`).
//!
//! Round 2 (2026-12-09), same command:
//! - `project_ir` keeping the base var a named return shadows (`if false && …` on the filter):
//!   the named-return test fails (`RetF` drops `P493 Arg Lo`: the label took the base's `Open`);
//! - `RoutineVariables::find` reading own, then inherited, then globals: the own-global test
//!   fails (`GlobArg` drops `P493 Arg Lo` and reaches `P493 Arg Hi`).

use std::path::Path;
use std::process::Command;

const SOURCE: &str = r#"table 52950 "P493 Base"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    protected var
        "Verbosity": Option Lo,Mid,Hi;
}
table 52951 "P493 Lo" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 52952 "P493 Hi" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 52953 "P493 Else" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 52954 "P493 Arg Lo" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 52955 "P493 Arg Hi" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
tableextension 52960 "P493 Ext" extends "P493 Base"
{
    // A `case` label of the inherited Option: Hi is 2.
    procedure TCaseHi()
    begin
        TOnLevel(2);
    end;

    local procedure TOnLevel(P: Integer)
    var
        TLo: Record "P493 Lo";
        THi: Record "P493 Hi";
        TElse: Record "P493 Else";
    begin
        case P of
            Verbosity::Lo:
                TLo.Insert();
            Verbosity::Hi:
                THi.Insert();
            else
                TElse.Insert();
        end;
    end;

    // A literal argument: the inherited Option's Hi is 2.
    procedure TArgHi()
    begin
        TOnInt(Verbosity::Hi);
    end;

    // A local of the same name comes first: its Lo is 2.
    procedure TArgShadow()
    var
        Verbosity: Option X,Y,Lo;
    begin
        TOnInt(Verbosity::Lo);
    end;

    local procedure TOnInt(P: Integer)
    var
        A: Record "P493 Arg Lo";
        B: Record "P493 Arg Hi";
    begin
        case P of
            0:
                A.Insert();
            2:
                B.Insert();
        end;
    end;
}
table 52956 "P493 Base2"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    protected var
        Status: Option A,B,Open;
}
// Fable r1 P3-1: a named return value of the base var's name shadows it. AL binds
// `Status::Open` to the return value (0); the model has no named returns yet (ENG-529), so
// the label stays unresolved, as on master, and never takes the base var's Open (2).
tableextension 52962 "P493 Ext Ret" extends "P493 Base2"
{
    procedure RetF() Status: Option Open,Closed
    begin
        RetOnInt(Status::Open);
    end;

    // Fable r2 P3-1: a sibling with no named return still sees the base var (Open = 2).
    procedure Other()
    begin
        RetOnInt(Status::Open);
    end;

    local procedure RetOnInt(P: Integer)
    var
        A: Record "P493 Arg Lo";
        B: Record "P493 Arg Hi";
    begin
        case P of
            0:
                A.Insert();
            2:
                B.Insert();
        end;
    end;
}
// P3-4: an extension's own global of the base var's name comes first (alc 18.0.41 accepts the
// declaration and binds the label to the own global: engine-notes/eng493/alc-p34*). Own Open is 0.
tableextension 52963 "P493 Ext Glob" extends "P493 Base2"
{
    var
        Status: Option Open,Closed;

    procedure GlobArg()
    begin
        GlobOnInt(Status::Open);
    end;

    local procedure GlobOnInt(P: Integer)
    var
        A: Record "P493 Arg Lo";
        B: Record "P493 Arg Hi";
    begin
        case P of
            0:
                A.Insert();
            2:
                B.Insert();
        end;
    end;
}
page 52970 "P493 Base Page"
{
    SourceTable = "P493 Base";
    layout { area(Content) { repeater(G) { field(K; Rec.K) { } } } }
    protected var
        "Verbosity": Option Lo,Mid,Hi;
}
pageextension 52971 "P493 Page Ext" extends "P493 Base Page"
{
    procedure PCaseHi()
    begin
        POnLevel(2);
    end;

    local procedure POnLevel(P: Integer)
    var
        TLo: Record "P493 Lo";
        THi: Record "P493 Hi";
        TElse: Record "P493 Else";
    begin
        case P of
            Verbosity::Lo:
                TLo.Insert();
            Verbosity::Hi:
                THi.Insert();
            else
                TElse.Insert();
        end;
    end;

    procedure PArgHi()
    begin
        POnInt(Verbosity::Hi);
    end;

    local procedure POnInt(P: Integer)
    var
        A: Record "P493 Arg Lo";
        B: Record "P493 Arg Hi";
    begin
        case P of
            0:
                A.Insert();
            2:
                B.Insert();
        end;
    end;
}
"#;

fn alsem(cwd: &Path, args: &[&str]) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .current_dir(cwd)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    crate::as_v3(serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "{args:?}: {e}; stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        )
    }))
}

/// Every `(routine, table, answer)` of `prove <routine> writes-table:<table>` holds; all
/// mismatches in one message.
fn expect(cases: &[(&str, &str, &str)]) {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e4930000-0000-4000-8000-000000000493","name":"P493","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/Ext.al"), SOURCE).unwrap();
    let inv = alsem(
        dir.path(),
        &["fingerprint", "ws", "--inventory-only", "--format", "json"],
    );
    let ids: Vec<(String, String)> = inv["payload"]["routineInventory"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["routineName"].as_str().unwrap().to_string(),
                r["stableRoutineId"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    let wrong: Vec<String> = cases
        .iter()
        .filter_map(|(routine, table, want)| {
            let id = &ids
                .iter()
                .find(|(n, _)| n == routine)
                .unwrap_or_else(|| panic!("precondition: routine {routine} is in the inventory"))
                .1;
            let got = alsem(
                dir.path(),
                &[
                    "prove",
                    "ws",
                    id,
                    &format!("writes-table:{table}"),
                    "--deterministic",
                ],
            )["payload"]["result"]["answer"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            (got != *want).then(|| format!("{routine} writes {table}: got {got}, want {want}"))
        })
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A table extension and a page extension read the base's protected Option `Verbosity` in a
/// `case` label and in a literal argument: the member's ordinal (Hi = 2) prunes the other arms.
/// The platform option type of the same name is not taken.
#[test]
fn an_inherited_protected_option_binds_its_member_ordinal() {
    expect(&[
        ("TCaseHi", "P493 Lo", "no"),
        ("TCaseHi", "P493 Hi", "yes"),
        ("TCaseHi", "P493 Else", "no"),
        ("TArgHi", "P493 Arg Lo", "no"),
        ("TArgHi", "P493 Arg Hi", "yes"),
        ("PCaseHi", "P493 Lo", "no"),
        ("PCaseHi", "P493 Hi", "yes"),
        ("PCaseHi", "P493 Else", "no"),
        ("PArgHi", "P493 Arg Lo", "no"),
        ("PArgHi", "P493 Arg Hi", "yes"),
    ]);
}

/// A local of the same name comes before the inherited protected var (AL: local, then the
/// object's globals, then the base's protected vars): the local's `Lo` is 2.
#[test]
fn a_local_of_the_same_name_comes_before_the_inherited_var() {
    expect(&[
        ("TArgShadow", "P493 Arg Lo", "no"),
        ("TArgShadow", "P493 Arg Hi", "yes"),
    ]);
}

/// The extension's own global of the base var's name comes before the base var (alc 18.0.41:
/// the label binds to the own global): its `Open` is 0.
#[test]
fn an_own_global_of_the_same_name_comes_before_the_inherited_var() {
    expect(&[
        ("GlobArg", "P493 Arg Lo", "yes"),
        ("GlobArg", "P493 Arg Hi", "no"),
    ]);
}

/// A named return value of the base var's name shadows it: the label is never the base var's
/// `Open` (2). The model has no named returns yet (ENG-529), so both arms stay live, as on
/// master.
#[test]
fn a_named_return_of_the_same_name_hides_the_inherited_var() {
    expect(&[
        ("RetF", "P493 Arg Lo", "yes"),
        ("RetF", "P493 Arg Hi", "yes"),
        ("Other", "P493 Arg Lo", "no"),
        ("Other", "P493 Arg Hi", "yes"),
    ]);
}
