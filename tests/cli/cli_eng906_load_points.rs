//! ENG-906: a record handed `var` to code the engine cannot see may be loaded there. Such a
//! possible load takes a finding (d40) or a downgrade (d37) away and never keeps one (d39).

use std::path::Path;
use std::process::Command;

const DEP: &str = "e9060906-0000-4000-8000-00000000000d";

/// `Load` and `Show` have no body anywhere: the package carries only symbols.
fn workspace() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path();
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"e9060906-0000-4000-8000-0000000000ab","name":"ENG906","publisher":"t","version":"1.0.0.0","dependencies":[{{"id":"{DEP}","name":"Dep906","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(
        ws.join("src/use.al"),
        r#"codeunit 50906 "Load User"
{
    procedure AfterVar()
    var
        D: Codeunit "Dep Load";
        R: Record "Dep Item";
    begin
        D.Load(R);
        Reader(R);
    end;

    procedure AfterValue()
    var
        D: Codeunit "Dep Load";
        R: Record "Dep Item";
    begin
        D.Show(R);
        Reader(R);
    end;

    procedure OtherRecord()
    var
        D: Codeunit "Dep Load";
        R: Record "Dep Item";
        Other: Record "Dep Item";
    begin
        D.Load(Other);
        Reader(R);
    end;

    procedure AfterMissing()
    var
        M: Codeunit "Not In Any Package";
        R: Record "Dep Item";
    begin
        M.Load(R);
        Reader(R);
    end;

    procedure AfterInterface(I: Interface "ILoad 906")
    var
        R: Record "Dep Item";
    begin
        I.Fill(R);
        Reader(R);
    end;

    procedure AfterWrapper()
    var
        R: Record "Dep Item";
    begin
        Wrap(R);
        Reader(R);
    end;

    procedure AfterPlatform()
    var
        R: Record "Dep Item";
        Ref: RecordRef;
    begin
        Ref.GetTable(R);
        Reader(R);
    end;

    procedure AfterQuiet()
    var
        R: Record "Dep Item";
    begin
        Quiet(R);
        Reader(R);
    end;

    procedure AfterAssign()
    var
        R: Record "Dep Item";
    begin
        Assign(R);
        Reader(R);
    end;

    procedure AfterWith()
    var
        R: Record "Dep Item";
    begin
        UsesWith(R);
        Reader(R);
    end;

    procedure QuotedOwnLoad()
    var
        "R-1": Record "Dep Item";
    begin
        "R-1".Get('A');
        Reader("R-1");
    end;

    local procedure Assign(var R: Record "Dep Item")
    var
        Other: Record "Dep Item";
    begin
        R := Other;
    end;

    local procedure UsesWith(var R: Record "Dep Item")
    var
        Other: Record "Dep Item";
    begin
        with Other do
            Find('-');
    end;

    local procedure Wrap(var R: Record "Dep Item")
    var
        D: Codeunit "Dep Load";
    begin
        D.Load(R);
    end;

    local procedure Quiet(var R: Record "Dep Item")
    begin
        exit;
    end;

    local procedure Reader(var R: Record "Dep Item"): Text
    begin
        exit(R.Name);
    end;

    procedure Dirty(var R: Record "Dep Item")
    begin
        R.Validate(Name, 'x');
    end;
}

interface "ILoad 906"
{
    procedure Fill(var R: Record "Dep Item")
}

codeunit 50908 "Fill Nothing A" implements "ILoad 906"
{
    procedure Fill(var R: Record "Dep Item")
    begin
        exit;
    end;
}

codeunit 50909 "Fill Nothing B" implements "ILoad 906"
{
    procedure Fill(var R: Record "Dep Item")
    begin
        exit;
    end;
}

codeunit 50910 "Load Before Exit"
{
    var
        G: Record "Dep Item";
        D: Codeunit "Dep Load";

    procedure ValidateBeforeLoad()
    begin
        G.Validate(Name, 'x');
    end;

    procedure GetLoaded(): Record "Dep Item"
    begin
        D.Load(G);
        exit(G);
    end;
}

codeunit 50911 "Load After Validate"
{
    var
        G: Record "Dep Item";
        D: Codeunit "Dep Load";

    procedure ValidateKept()
    begin
        G.Validate(Name, 'x');
    end;

    procedure ValidateThenLoad()
    begin
        G.Validate(Name, 'x');
        D.Load(G);
    end;

    procedure GetKept(): Record "Dep Item"
    begin
        exit(G);
    end;
}

codeunit 50912 "Hidden Global"
{
    var
        R: Record "Dep Item";

    procedure HiddenByLocal()
    var
        D: Codeunit "Dep Load";
        R: Record "Dep Item";
    begin
        D.Load(this.R);
        NameOf(R);
    end;

    local procedure NameOf(var R: Record "Dep Item"): Text
    begin
        exit(R.Name);
    end;
}

tableextension 50907 "Load Ext" extends "Dep Item"
{
    procedure QuotedSavedAndReloaded(var "R-1": Record "Dep Item")
    var
        U: Codeunit "Load User";
    begin
        "R-1".Get('A');
        U.Dirty("R-1");
        "R-1".Modify();
        "R-1".Get('B');
        U.Dirty("R-1");
    end;

    procedure DirtyThenUnknown()
    var
        U: Codeunit "Load User";
        D: Codeunit "Dep Load";
    begin
        U.Dirty(Rec);
        D.Load(Rec);
    end;

    procedure DirtyThenGet()
    var
        U: Codeunit "Load User";
    begin
        U.Dirty(Rec);
        Rec.Get('A');
    end;
}
"#,
    )
    .unwrap();
    let record = r#""TypeDefinition":{"Name":"Record","Subtype":{"Name":"Dep Item","Id":70906}}"#;
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Tables":[{{"Id":70906,"Name":"Dep Item","Fields":[{{"Id":1,"Name":"Code","TypeDefinition":{{"Name":"Code"}}}},{{"Id":2,"Name":"Name","TypeDefinition":{{"Name":"Text"}}}}],"Keys":[{{"Name":"PK","FieldNames":["Code"]}}]}}],"Codeunits":[{{"Id":70907,"Name":"Dep Load","Methods":[{{"Name":"Load","Parameters":[{{"Name":"R","IsVar":true,{record}}}]}},{{"Name":"Show","Parameters":[{{"Name":"R",{record}}}]}}]}}],"AppId":"{DEP}","Name":"Dep906","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    crate::symbol_app::write_symbol_app(
        &ws.join(".alpackages/probe_Dep906_1.0.0.0.app"),
        DEP,
        "Dep906",
        "1.0.0.0",
        &symbols,
    );
    tmp
}

fn analyze(ws: &Path, detector: &str, more: &[&str]) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("analyze")
        .arg(ws)
        .args(["--detector", detector, "--format", "json"])
        .args(more)
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)))
}

/// The routine each finding blames (the first word of its root cause) and its severity, sorted.
fn blamed(v: &serde_json::Value) -> Vec<(&str, &str)> {
    let mut got: Vec<(&str, &str)> = v["payload"]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| {
            let cause = f["rootCause"].as_str().unwrap();
            (
                cause.split_whitespace().next().unwrap(),
                f["severity"].as_str().unwrap(),
            )
        })
        .collect();
    got.sort_unstable();
    got
}

/// Left out, and counted on the run's line: `AfterVar` (no body), `AfterMissing` (no target),
/// `AfterInterface` (one of several procedures), `AfterWrapper` (a body that hands the record
/// on to `Load`), `AfterAssign` (a body that assigns its parameter) and `AfterWith` (a body whose
/// `with` hides the names). `QuotedOwnLoad` loads the record itself: neither. `HiddenByLocal`
/// loads the object's `R` and reads its own: reported. With `--single-app` no call into the
/// dependency has a target: the same answer, but for `AfterWrapper`. Its finding there is WRONG, and not intended: L4 skips a call without
/// a target, so `Wrap`'s role says "loads nothing" (ENG-967 fixes that and drops the row).
/// DISCRIMINATION: each of the six shapes read as "loads nothing" adds its routine; a point for
/// a by-value argument drops `AfterValue`, one for a platform method `AfterPlatform`.
#[test]
fn d40_takes_a_possible_load_before_the_call_as_loaded() {
    let ws = workspace();
    // ENG-967: `AfterWrapper` is a WRONG finding (see above).
    let wrong_in_single_app = &["AfterWrapper"][..];
    for (more, wrong) in [
        (&[][..], &[][..]),
        (&["--single-app"][..], wrong_in_single_app),
    ] {
        let v = analyze(ws.path(), "d40-transitive-load-missing", more);
        let mut want = vec![
            "AfterPlatform",
            "AfterQuiet",
            "AfterValue",
            "HiddenByLocal",
            "OtherRecord",
        ];
        want.extend(wrong);
        want.sort_unstable();
        let got: Vec<&str> = blamed(&v).iter().map(|b| b.0).collect();
        assert_eq!(got, want, "{more:?}");
        let line = format!(
            "d40-transitive-load-missing: {} arguments that need a loaded record not reported",
            6 - wrong.len()
        );
        assert!(v.to_string().contains(&line), "{more:?}: {v}");
    }
}

/// `ValidateBeforeLoad`'s only hand-out may load G first: `medium`. `ValidateKept` has a clean
/// one: `info`. `ValidateThenLoad` hands G to `Load` itself, which may save it: no finding (what
/// `reset_after_validate` relies on).
#[test]
fn d37_reads_a_callee_without_a_body_in_workspace_code() {
    let ws = workspace();
    let v = analyze(ws.path(), "d37-validate-without-persist", &[]);
    assert_eq!(
        blamed(&v),
        [("ValidateBeforeLoad", "medium"), ("ValidateKept", "info")]
    );
}

/// `DirtyThenGet` drops the dirt itself (a certain reload), so d39 reports it. DISCRIMINATION:
/// `load_point_after` counting a possible load adds `DirtyThenUnknown`; its `Modify` compared with
/// the quotes adds `QuotedSavedAndReloaded`.
#[test]
fn d39_keeps_no_finding_on_a_possible_load() {
    let ws = workspace();
    let v = analyze(ws.path(), "d39-record-left-dirty-across-chain", &[]);
    let routines: Vec<&str> = blamed(&v).iter().map(|b| b.0).collect();
    assert_eq!(routines, ["DirtyThenGet"]);
}
