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
//!
//! sol r1 (2026-12-10), same command:
//! - `node_extract` keeping the first `#if` arm's type when the arms disagree: the unsure test
//!   fails (`CondArg` drops `P493 Arg Hi`: the first arm's `Open` is 0);
//! - `after_keyword` not refusing a type text with a comment: the unsure test fails (`NoteArg`
//!   drops both arms: the comment's comma makes `Open` 3);
//! - `same_type_text` comparing the raw texts: the two-spellings test fails (`ModeArg` keeps
//!   `P493 Arg Lo`: one type read as two).
//!
//! Fable r3 (2026-12-10), same command:
//! - `node_extract` grouping the arms by the raw name: the unsure test fails (`KindArg` drops
//!   `P493 Arg Hi`: `Kind`'s first arm binds, `Open` 0);
//! - `same_type_text` reading a quoted comma as a separator: the unsure test fails (`PairArg`
//!   drops `P493 Arg Hi`: `"A,B",Open` read as `A,B,Open`, the first arm binds, `Open` 1).
//!
//! sol r2 (2026-12-10), same command:
//! - `build::dedup_objects` not merging the copies' protected vars: the unsure test fails
//!   (`WholeArg` drops `P493 Arg Hi`: the first copy's `Open` 0 binds);
//! - `project_ir` keeping the inherited vars when the signature varies: the unsure test fails
//!   (`RetIf` drops `P493 Arg Lo`: the base's `Open` 2 binds, not the return's 0).
//!
//! The token rule (`"A""B"`, `"A temporary"`, a quoted `","`) is proven by
//! `node_extract::tests::same_type_text_reads_types_as_al_does` (marker dropped: red).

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
// sol r2 P2-3: the return clause varies by `#if`. LEGACY is not defined, so the return is
// `Status` and AL's `Status::Open` is 0; the lowerer reads the first arm (`Result`). The
// binding refuses every inherited var here: both arms stay live, as on master.
tableextension 52973 "P493 Ext RetIf" extends "P493 Base2"
{
    procedure RetIf()
#if LEGACY
        Result: Option Open,Closed
#else
        Status: Option Open,Closed
#endif
    begin
        RetIfOnInt(Status::Open);
    end;

    local procedure RetIfOnInt(P: Integer)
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
// sol r1 P2-1: the base declares the var in both `#if` arms with other members. LEGACY is not
// defined, so AL's `Open` is 2; the first arm's `Open` is 0. Which arm a build sees is unknown to
// the binding, so it refuses: both arms stay live, as on master.
table 52957 "P493 Base3"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
#if LEGACY
    protected var
        Cond: Option Open,A,B;
#else
    protected var
        Cond: Option A,B,Open;
#endif
}
tableextension 52964 "P493 Ext Cond" extends "P493 Base3"
{
    procedure CondArg()
    begin
        CondOnInt(Cond::Open);
    end;

    local procedure CondOnInt(P: Integer)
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
// sol r2 P2-1: the whole base object in two `#if` arms, the var's members in another order.
// LEGACY is not defined, so AL's `Open` is 2; the first arm's is 0: the binding refuses.
#if LEGACY
table 52974 "P493 Base8"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    protected var
        Whole: Option Open,A,B;
}
#else
table 52974 "P493 Base8"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    protected var
        Whole: Option A,B,Open;
}
#endif
tableextension 52975 "P493 Ext Whole" extends "P493 Base8"
{
    procedure WholeArg()
    begin
        WholeOnInt(Whole::Open);
    end;

    local procedure WholeOnInt(P: Integer)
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
// The same type in both arms, spelled otherwise (case, spaces): AL reads one type, so the
// binding holds (`Open` is 2).
table 52959 "P493 Base5"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
#if LEGACY
    protected var
        Mode: Option A,B,Open;
#else
    protected var
        Mode: option a, b, OPEN;
#endif
}
tableextension 52966 "P493 Ext Mode" extends "P493 Base5"
{
    procedure ModeArg()
    begin
        ModeOnInt(Mode::Open);
    end;

    local procedure ModeOnInt(P: Integer)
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
// Fable r3 P2-1: the name's case differs between the arms (one variable to AL), the members
// differ. Which arm a build sees is unknown: no ordinal.
table 52967 "P493 Base6"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
#if LEGACY
    protected var
        Kind: Option Open,A,B;
#else
    protected var
        KIND: Option A,B,Open;
#endif
}
tableextension 52968 "P493 Ext Kind" extends "P493 Base6"
{
    procedure KindArg()
    begin
        KindOnInt(Kind::Open);
    end;

    local procedure KindOnInt(P: Integer)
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
// Fable r3 P2-2: a quoted member with a comma (`"A,B"` is one member: Open is 1) against three
// plain members (Open is 2). Two types, not one: no ordinal.
table 52969 "P493 Base7"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
#if LEGACY
    protected var
        Pair: Option "A,B",Open;
#else
    protected var
        Pair: Option A,B,Open;
#endif
}
tableextension 52972 "P493 Ext Pair" extends "P493 Base7"
{
    procedure PairArg()
    begin
        PairOnInt(Pair::Open);
    end;

    local procedure PairOnInt(P: Integer)
    var
        A: Record "P493 Arg Lo";
        B: Record "P493 Arg Hi";
    begin
        case P of
            1:
                A.Insert();
            2:
                B.Insert();
        end;
    end;
}
// sol r1 P2-2: a comment with a comma among the members. AL's `Open` is 2; counting the comment's
// comma gives 3. The binding refuses a type text with a comment: both arms stay live.
table 52958 "P493 Base4"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    protected var
        Note: Option A, /* note, not a member */ B,Open;
}
tableextension 52965 "P493 Ext Note" extends "P493 Base4"
{
    procedure NoteArg()
    begin
        NoteOnInt(Note::Open);
    end;

    local procedure NoteOnInt(P: Integer)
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
    expect_in(dir.path(), cases);
}

/// [`expect`] over the workspace `<dir>/ws`.
fn expect_in(dir: &Path, cases: &[(&str, &str, &str)]) {
    let inv = alsem(
        dir,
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
                dir,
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

/// sol r1: no member ordinal is proven from a base var declared in two `#if` arms with other
/// members (`CondArg`), nor from a type text with a comment in it (`NoteArg`): both arms live.
/// Fable r3: nor when the arms spell the name in another case (`KindArg`), nor when a quoted
/// member holds a comma (`PairArg`: `"A,B",Open` against `A,B,Open`).
#[test]
fn an_unsure_inherited_type_proves_no_ordinal() {
    expect(&[
        ("CondArg", "P493 Arg Lo", "yes"),
        ("CondArg", "P493 Arg Hi", "yes"),
        ("NoteArg", "P493 Arg Lo", "yes"),
        ("NoteArg", "P493 Arg Hi", "yes"),
        ("KindArg", "P493 Arg Lo", "yes"),
        ("KindArg", "P493 Arg Hi", "yes"),
        ("PairArg", "P493 Arg Lo", "yes"),
        ("PairArg", "P493 Arg Hi", "yes"),
        ("WholeArg", "P493 Arg Lo", "yes"),
        ("WholeArg", "P493 Arg Hi", "yes"),
        ("RetIf", "P493 Arg Lo", "yes"),
        ("RetIf", "P493 Arg Hi", "yes"),
    ]);
}

/// Both `#if` arms declare the same type, spelled otherwise: AL reads one type, so the label
/// binds its ordinal (`Open` is 2).
#[test]
fn one_type_spelled_two_ways_still_binds() {
    expect(&[
        ("ModeArg", "P493 Arg Lo", "no"),
        ("ModeArg", "P493 Arg Hi", "yes"),
    ]);
}

/// ENG-566: base and extension in a dependency package that ships its source. The dependency
/// bodies' own hand-off (`resolve_dependency_bodies`) gives the label scope the base's list:
/// `Open` is 2, and 0 once the package's base declares it first. The session's hand-off is
/// pinned by `program::session` (`inherited_protected_vars_of_a_dependency_follow_the_package`).
///
/// DISCRIMINATION: `inherited_protected` left empty in `resolve_dependency_bodies`: both tables
/// answer `yes` in both rows.
#[test]
fn a_dependency_extension_binds_its_base_protected_option() {
    let dep = "e4930000-0000-4000-8000-0000000005d6";
    let symbols = format!(
        r#"{{"RuntimeVersion":"15.0","Tables":[{{"Id":70950,"Name":"P566 Base","Fields":[{{"Id":1,"Name":"K","TypeDefinition":{{"Name":"Integer"}}}}]}},{{"Id":70951,"Name":"P566 Lo","Fields":[{{"Id":1,"Name":"K","TypeDefinition":{{"Name":"Integer"}}}}]}},{{"Id":70952,"Name":"P566 Hi","Fields":[{{"Id":1,"Name":"K","TypeDefinition":{{"Name":"Integer"}}}}]}}],"TableExtensions":[{{"Id":70953,"Name":"P566 Ext","TargetObject":"P566 Base","Methods":[{{"Name":"Other","Parameters":[]}}]}}],"AppId":"{dep}","Name":"P566 Dep","Publisher":"t","Version":"1.0.0.0"}}"#
    );
    for (members, lo, hi) in [("A,B,Open", "no", "yes"), ("Open,A,B", "yes", "no")] {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(ws.join("src")).unwrap();
        std::fs::write(
            ws.join("app.json"),
            format!(
                r#"{{"id":"e4930000-0000-4000-8000-000000000566","name":"P566","publisher":"t","version":"1.0.0.0","dependencies":[{{"id":"{dep}","name":"P566 Dep","publisher":"t","version":"1.0.0.0"}}]}}"#
            ),
        )
        .unwrap();
        std::fs::write(
            ws.join("src/Use.al"),
            "codeunit 50566 \"P566 Use\"\n{\n    procedure CallsOther()\n    var\n        B: Record \"P566 Base\";\n    begin\n        B.Other();\n    end;\n}\n",
        )
        .unwrap();
        let base = format!(
            "table 70950 \"P566 Base\"\n{{\n    fields {{ field(1; K; Integer) {{ }} }}\n    keys {{ key(PK; K) {{ }} }}\n    protected var\n        Status: Option {members};\n}}\n"
        );
        crate::symbol_app::write_source_app(
            &ws.join(".alpackages/t_P566 Dep_1.0.0.0.app"),
            dep,
            "P566 Dep",
            "1.0.0.0",
            &symbols,
            &[
                ("src/Base.Table.al", &base),
                ("src/Ext.TableExt.al", P566_EXT),
            ],
            "",
        );
        expect_in(
            dir.path(),
            &[("CallsOther", "P566 Lo", lo), ("CallsOther", "P566 Hi", hi)],
        );
    }
}

const P566_EXT: &str = r#"table 70951 "P566 Lo" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 70952 "P566 Hi" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
tableextension 70953 "P566 Ext" extends "P566 Base"
{
    procedure Other()
    begin
        OnInt(Status::Open);
    end;

    local procedure OnInt(P: Integer)
    var
        A: Record "P566 Lo";
        B: Record "P566 Hi";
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
