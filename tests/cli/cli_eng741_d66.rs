//! ENG-741: d66 (a hard-coded value for a related field, opt-in).
//!
//! One workspace; each routine of codeunit "D66 Calls" holds one site (or one group of sites
//! that must not fire), so a routine names its row. The test asserts the exact set of
//! (routine, literal or token, confidence) d66 fires on, and the skip counters of the sites
//! that must not fire. A dependency table's field is not in the fixture: the detector reads a
//! symbol-only field's relation and members the same way (`ModelField`, step A), which step A's
//! tests cover.

use std::collections::BTreeSet;
use std::process::Command;

const DETECTOR: &str = "d66-hard-coded-related-value";

const SOURCE: &str = r#"enum 50660 "D66 Kind"
{
    value(0; A) { Caption = 'Alpha'; }
    value(1; B) { Caption = 'Beta'; }
}
table 50661 "D66 Branch"
{
    fields
    {
        field(1; Code; Code[10]) { }
        field(2; Type; Code[10]) { }
    }
    keys
    {
        key(PK; Code) { Clustered = true; }
    }
}
table 50662 "D66 Contract"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; "Branch Code"; Code[10]) { TableRelation = "D66 Branch"; }
        field(3; Status; Option)
        {
            OptionMembers = Open,Closed;
            OptionCaption = 'Opened,Shut';
        }
        field(4; Kind; Enum "D66 Kind") { }
        // The const is on Type, not on the code the field holds.
        field(5; "Sub Code"; Code[10]) { TableRelation = "D66 Branch" where(Type = const(HQ)); }
        // The relation fixes the code itself.
        field(6; "Head Code"; Code[10]) { TableRelation = "D66 Branch".Code where(Code = const(MAIN)); }
        // An `if` without a final `else`: other kinds hold free text.
        field(7; Cond; Code[10]) { TableRelation = if (Kind = const(A)) "D66 Branch"; }
        field(8; Plain; Code[10]) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
    }
}
codeunit 50663 "D66 Calls"
{
    // ---- must fire ----

    procedure AssignBranch()
    var
        C: Record "D66 Contract";
    begin
        C."Branch Code" := 'MAIN';
    end;

    procedure FilterBranch()
    var
        C: Record "D66 Contract";
    begin
        C.SetRange("Branch Code", 'HQ');
    end;

    // A SetFilter on a related Code field: its literal tokens are values (orchestrator, ENG-741).
    procedure SetFilterBranch()
    var
        C: Record "D66 Contract";
    begin
        C.SetFilter("Branch Code", '%1|NORTH', 'EAST');
    end;

    // Filter syntax in a related-field filter: the WHOLE filter is skipped (filterSyntax), so
    // the plain 'EAST' beside 'N*' does not fire either (stated choice: a miss, never a guess).
    procedure SetFilterBranchWild()
    var
        C: Record "D66 Contract";
    begin
        C.SetFilter("Branch Code", 'N*|EAST');
    end;

    // The %1 argument is no literal: the filter is not read (filterUnread).
    procedure SetFilterBranchVar(B: Code[10])
    var
        C: Record "D66 Contract";
    begin
        C.SetFilter("Branch Code", '%1', B);
    end;

    procedure ValidateBranch()
    var
        C: Record "D66 Contract";
    begin
        C.Validate("Branch Code", 'NORTH');
    end;

    procedure TestBranch()
    var
        C: Record "D66 Contract";
    begin
        C.TestField("Branch Code", 'SOUTH');
    end;

    // 'HQ' is a Type the relation filters on, not a branch code: it fires.
    procedure AssignSubCode()
    var
        C: Record "D66 Contract";
    begin
        C."Sub Code" := 'HQ';
    end;

    procedure FilterStatusTypo()
    var
        C: Record "D66 Contract";
    begin
        C.SetFilter(Status, 'Clsed');
    end;

    procedure FilterKindBad()
    var
        C: Record "D66 Contract";
    begin
        C.SetFilter(Kind, '<>Nope');
    end;

    // ---- must NOT fire ----

    procedure FilterStatusOk()
    var
        C: Record "D66 Contract";
    begin
        C.SetFilter(Status, 'Closed');
        C.SetFilter(Status, 'Shut');
        C.SetFilter(Status, '1');
        C.SetFilter(Status, '<>Open|Closed');
    end;

    procedure FilterKindOk()
    var
        C: Record "D66 Contract";
    begin
        C.SetFilter(Kind, 'B');
        C.SetFilter(Kind, 'Alpha|%1', 'beta');
    end;

    // blankLiteral
    procedure AssignBlank()
    var
        C: Record "D66 Contract";
    begin
        C."Branch Code" := '';
    end;

    // tempRecord
    procedure AssignTemp()
    var
        T: Record "D66 Contract" temporary;
    begin
        T."Branch Code" := 'MAIN';
    end;

    // relationConst
    procedure AssignHeadCode()
    var
        C: Record "D66 Contract";
    begin
        C."Head Code" := 'MAIN';
    end;

    // relationConditional
    procedure AssignCond()
    var
        C: Record "D66 Contract";
    begin
        C.Cond := 'X';
    end;

    // Not a literal: no site.
    procedure AssignVar(V: Code[10])
    var
        C: Record "D66 Contract";
    begin
        C."Branch Code" := V;
    end;

    // No relation: no site.
    procedure AssignPlain()
    var
        C: Record "D66 Contract";
    begin
        C.Plain := 'X';
    end;
}
codeunit 50664 "D66 Helper"
{
    // setupOnly: reached only from the install trigger.
    procedure ForSetup()
    var
        C: Record "D66 Contract";
    begin
        C."Branch Code" := 'MAIN';
    end;

    // setupOnly: reached only from a test codeunit.
    procedure ForTest()
    var
        C: Record "D66 Contract";
    begin
        C."Branch Code" := 'MAIN';
    end;
}
codeunit 50665 "D66 Install"
{
    Subtype = Install;

    trigger OnInstallAppPerCompany()
    var
        H: Codeunit "D66 Helper";
    begin
        H.ForSetup();
    end;
}
codeunit 50666 "D66 Tests"
{
    Subtype = Test;

    [Test]
    procedure SetsUp()
    var
        H: Codeunit "D66 Helper";
    begin
        H.ForTest();
    end;
}
"#;

pub(crate) fn workspace() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"e7410741-0000-4000-8000-0000000000aa","name":"ENG741","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("src/d66.al"), SOURCE).unwrap();
    t
}

/// The exact rows d66 fires on: (routine, the literal or token it names, confidence), all
/// low; and the skip counters of the sites that must not fire.
///
/// Discrimination (2026-12-19; each break alone, failing exactly its rows, restored and passing):
/// the const exemption off (`relation_const` always false) fires `AssignHeadCode`; the exemption
/// comparing every predicate whatever its field exempts `AssignSubCode`; `relation_skip`'s
/// final-else check off fires `AssignCond`; the temp check off fires `AssignTemp`; the blank check
/// off fails the `blankLiteral` counter only (the blank site then ends as `relationConst`, as
/// the value filter drops blanks: the guard decides which counter, not whether it fires);
/// `setup_only` always No fires `ForSetup` and `ForTest`; captions not accepted fires
/// `FilterStatusOk` ('Shut') and `FilterKindOk` ('Alpha'); ordinals not accepted fires
/// `FilterStatusOk` ('1'); `%n` not substituted fires `FilterKindOk` ('%1'); the assignment arm
/// off drops `AssignBranch` and `AssignSubCode`. The walk's cap (`setupWalkCut`) is pinned by
/// the d66 unit test `setup_walk_is_unknown_when_cut`. The SetFilter arms (2026-12-19): filter
/// syntax let through the strict reader fires `SetFilterBranchWild` on `N*`; a SetFilter on a
/// related field sent to the members path only drops `SetFilterBranch`; wildcards read as
/// characters on the Option path fail the unit test `filter_tokens_read_every_shape`.
#[test]
fn d66_fires_on_literal_values_of_related_fields_only() {
    let t = workspace();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze"])
        .arg(t.path())
        .args(["--detector", DETECTOR, "--format", "json", "--scope", "all"])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    let mut got: BTreeSet<(String, String, String)> = BTreeSet::new();
    for f in v["payload"]["findings"].as_array().expect("findings") {
        assert_eq!(f["detector"], DETECTOR);
        assert_eq!(f["severity"], "low");
        let rc = f["rootCause"].as_str().unwrap();
        let routine = rc.split_whitespace().next().unwrap_or_default().to_string();
        let literal = rc.split('\'').nth(1).unwrap_or_default().to_string();
        got.insert((
            routine,
            literal,
            f["confidence"]["level"].as_str().unwrap().to_string(),
        ));
    }
    let want: BTreeSet<(String, String, String)> = [
        ("AssignBranch", "MAIN", "likely"),
        ("FilterBranch", "HQ", "likely"),
        ("SetFilterBranch", "EAST", "likely"),
        ("ValidateBranch", "NORTH", "likely"),
        ("TestBranch", "SOUTH", "likely"),
        ("AssignSubCode", "HQ", "likely"),
        ("FilterStatusTypo", "Clsed", "possible"),
        ("FilterKindBad", "Nope", "possible"),
    ]
    .into_iter()
    .map(|(r, l, c)| (r.to_string(), l.to_string(), c.to_string()))
    .collect();
    assert_eq!(got, want);

    let stats = v["payload"]["summary"]["detectorStats"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["detector"] == DETECTOR)
        .expect("d66 stats");
    for (counter, n) in [
        ("blankLiteral", 1),
        ("tempRecord", 1),
        ("relationConst", 1),
        ("relationConditional", 1),
        ("setupOnly", 2),
        ("filterUnread", 1),
        ("filterSyntax", 1),
    ] {
        assert_eq!(stats["skipped"][counter], n, "{counter}: {stats}");
    }
}
