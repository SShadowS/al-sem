//! ENG-27: d56 reported a copy into a TEMPORARY buffer as "an extra SQL
//! round-trip", and twice when two copies preceded one write; d14 reported a
//! procedure once per `#if` arm under one id (seen in Base App's
//! `PageManagement`).

use std::process::Command;

const SOURCE: &str = r#"
table 52800 "E27 Row"
{
    fields
    {
        field(1; K; Integer) { }
        field(2; Code; Code[20]) { }
    }
    keys { key(PK; K) { } }
}
table 52808 "E27 Plant"
{
    fields
    {
        field(1; Pot; Integer) { }
        field(2; Species; Text[50]) { }
        field(3; "Dry Days"; Integer) { }
    }
    keys { key(PK; Pot) { } }
}
page 52801 "E27 Temp Page"
{
    PageType = List;
    SourceTable = "E27 Plant";
    SourceTableTemporary = true;
    layout { area(Content) { repeater(G) { field(Pot; Rec.Pot) { } } } }

    // Brings the listed rows up to date; the write is to the page's own temporary `Rec`.
    // It must be a Modify or Delete: d56 looks at no Insert.
    procedure RefreshPlants()
    var
        Plant: Record "E27 Plant";
    begin
        if Plant.FindSet() then
            repeat
                Rec := Plant;
                Rec.Modify();
            until Plant.Next() = 0;
    end;
}
page 52802 "E27 Real Page"
{
    PageType = List;
    SourceTable = "E27 Plant";
    layout { area(Content) { repeater(G) { field(Pot; Rec.Pot) { } } } }

    // The first copy is only looked at; the Modify writes the second, in the same `if` arm.
    procedure WaterDryPlants()
    var
        Plant: Record "E27 Plant";
        Watered: Record "E27 Plant";
    begin
        Plant.SetFilter("Dry Days", '>7');
        if Plant.FindSet() then
            repeat
                Watered := Plant;
                Watered.TestField(Species);
                if Watered."Dry Days" < 30 then begin
                    Watered := Plant;
                    Watered."Dry Days" := 0;
                    Watered.Modify();
                end;
            until Plant.Next() = 0;
    end;
}
codeunit 52803 "E27 Temp Local"
{
    procedure Fill()
    var
        Src: Record "E27 Row";
        Buf: Record "E27 Row" temporary;
    begin
        if Src.FindSet() then
            repeat
                Buf := Src;
                Buf.Modify();
            until Src.Next() = 0;
    end;
}
codeunit 52805 "E27 Overwrite"
{
    procedure Fill()
    var
        Src: Record "E27 Row";
        TempBuf: Record "E27 Row" temporary;
        Copy: Record "E27 Row";
    begin
        if Src.FindSet() then
            repeat
                Copy := Src;
                Copy := TempBuf;
                Copy.Modify();
            until Src.Next() = 0;
    end;

    // The same inside one branch: the temp copy runs whenever the write does.
    procedure SameBranch()
    var
        Src: Record "E27 Row";
        TempBuf: Record "E27 Row" temporary;
        Copy: Record "E27 Row";
    begin
        if Src.FindSet() then
            repeat
                if Src.K > 0 then begin
                    Copy := Src;
                    Copy := TempBuf;
                    Copy.Modify();
                end;
            until Src.Next() = 0;
    end;

    // The temp copy and the write in a NESTED loop: it overwrites the outer copy.
    procedure InnerBuffer()
    var
        Src: Record "E27 Row";
        TempBuf: Record "E27 Row" temporary;
        Copy: Record "E27 Row";
    begin
        if Src.FindSet() then
            repeat
                Copy := Src;
                repeat
                    Copy := TempBuf;
                    Copy.Modify();
                until true;
            until Src.Next() = 0;
    end;
}
table 52806 "E27 Other"
{
    fields
    {
        field(1; K; Integer) { }
        field(2; Copy; Integer) { }
    }
    keys { key(PK; K) { } }
}
codeunit 52807 "E27 Not Overwritten"
{
    // A FIELD named like the clone is no overwrite.
    procedure FieldNamed()
    var
        Src: Record "E27 Row";
        Other: Record "E27 Other";
        Copy: Record "E27 Row";
    begin
        if Src.FindSet() then
            repeat
                Copy := Src;
                Other.Copy := 1;
                Copy.Modify();
            until Src.Next() = 0;
    end;

    // A copy only in a BRANCH is no overwrite: when K <= 0 the write writes
    // the cursor copy.
    procedure Conditional()
    var
        Src: Record "E27 Row";
        TempBuf: Record "E27 Row" temporary;
        Copy: Record "E27 Row";
    begin
        if Src.FindSet() then
            repeat
                Copy := Src;
                if Src.K > 0 then
                    Copy := TempBuf;
                Copy.Modify();
            until Src.Next() = 0;
    end;

    // Two cursor copies, the second only in a branch: it overwrites nothing,
    // so both reach the write, and that is still ONE finding.
    procedure CondPersist()
    var
        Src: Record "E27 Row";
        Copy: Record "E27 Row";
    begin
        if Src.FindSet() then
            repeat
                Copy := Src;
                if Src.K > 0 then
                    Copy := Src;
                Copy.Modify();
            until Src.Next() = 0;
    end;

    // A copy and a write in a NESTED loop under an outer copy: the inner copy
    // overwrites the outer one, so one finding.
    procedure NestedWrite()
    var
        Src: Record "E27 Row";
        Copy: Record "E27 Row";
    begin
        if Src.FindSet() then
            repeat
                Copy := Src;
                repeat
                    Copy := Src;
                    Copy.Modify();
                until true;
            until Src.Next() = 0;
    end;

    // A copy in a NESTED loop is no overwrite for the outer loop's write.
    procedure Nested()
    var
        Src: Record "E27 Row";
        Copy: Record "E27 Row";
    begin
        if Src.FindSet() then
            repeat
                Copy := Src;
                repeat
                    Copy := Src;
                until true;
                Copy.Modify();
            until Src.Next() = 0;
    end;
}
codeunit 52804 "E27 Arms"
{
#if not CLEAN99
    local procedure SameClaim(X: Integer) Result: Integer
    begin
        Result := X;
    end;
#else
    local procedure SameClaim(X: Integer): Integer
    begin
        exit(X);
    end;
#endif

#if not CLEAN99
    local procedure TwoClaims(X: Integer): Integer
    begin
        exit(X);
    end;
#else
    internal procedure TwoClaims(X: Integer): Integer
    begin
        exit(X + 1);
    end;
#endif
}
"#;

fn findings(source: &str) -> Vec<serde_json::Value> {
    run(source, "json")["payload"]["findings"]
        .as_array()
        .unwrap()
        .clone()
}

/// The analyzer's output in `format` for a one-file workspace of `source`.
fn run(source: &str, format: &str) -> serde_json::Value {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"e27e27e0-0000-4000-8000-0000000000aa","name":"E27","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("src/a.al"), source).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args([
            "analyze",
            t.path().to_str().unwrap(),
            "--format",
            format,
            "--deterministic",
            "--detector",
            "d14-dead-routine,d56-clone-before-write-in-loop",
        ])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)))
}

fn of<'a>(fs: &'a [serde_json::Value], detector: &str, object: &str) -> Vec<&'a serde_json::Value> {
    fs.iter()
        .filter(|f| f["detector"] == detector && f["primaryLocation"]["objectName"] == object)
        .collect()
}

/// d56: a copy into a temporary buffer is no round-trip (the temp page's
/// `Rec`, a `temporary` local); on a real record two copies before one write
/// are ONE finding, naming the copy nearest the write.
/// An earlier copy that a later one overwrites before the write is not what
/// the write writes: `Copy := Src; Copy := TempBuf; Copy.Modify()` writes the
/// temporary copy, so nothing is reported.
/// Breaks (2026-11-13; the first two and Round 3 again 2026-12-30): drop the target-temp
/// skip in `detect_d56` -> "E27 Temp Page" and "E27 Temp Local" report; drop the
/// overwritten-copy skip -> "E27 Overwrite" reports ("E27 Real Page" stays at 1: the per-write map keeps the copy
/// nearest the write). Round 2: count a field write as an overwrite -> `FieldNamed` is
/// lost; count an inner loop's copy -> `Nested` is lost. Round 3: count only
/// copies in the copy's own innermost loop -> `InnerBuffer` ("E27 Overwrite")
/// reports (`NestedWrite` stays at 1 since the per-write map).
/// Round 4: drop `unconditional_before` from the overwrite check ->
/// `Conditional` is lost; make every copy conditional -> "E27 Overwrite"
/// reports. Round 5: drop the per-write map -> `CondPersist`
/// reports twice. Each fails; restored, it passes.
#[test]
fn d56_skips_a_temporary_target_and_reports_one_finding_per_write() {
    let fs = findings(SOURCE);
    assert!(of(&fs, "d56-clone-before-write-in-loop", "E27 Temp Page").is_empty());
    assert!(of(&fs, "d56-clone-before-write-in-loop", "E27 Temp Local").is_empty());
    assert!(of(&fs, "d56-clone-before-write-in-loop", "E27 Overwrite").is_empty());
    let kept = of(&fs, "d56-clone-before-write-in-loop", "E27 Not Overwritten");
    let mut names: Vec<&str> = kept
        .iter()
        .map(|f| f["primaryLocation"]["routineName"].as_str().unwrap())
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "CondPersist",
            "Conditional",
            "FieldNamed",
            "Nested",
            "NestedWrite"
        ],
        "{kept:#?}"
    );
    let real = of(&fs, "d56-clone-before-write-in-loop", "E27 Real Page");
    assert_eq!(real.len(), 1, "{real:#?}");
    // The evidence's first step is the copy; only SARIF prints it.
    let sarif = run(SOURCE, "sarif");
    let d56: Vec<&serde_json::Value> = sarif["runs"][0]["results"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| {
            r["ruleId"].as_str().is_some_and(|id| id.contains("d56"))
                && r["message"]["text"]
                    .as_str()
                    .is_some_and(|m| m.contains("— WaterDryPlants copies"))
        })
        .collect();
    assert_eq!(d56.len(), 1, "{d56:#?}");
    let copy_line = &d56[0]["codeFlows"][0]["threadFlows"][0]["locations"][0]["location"]["physicalLocation"]
        ["region"]["startLine"];
    // The second `Watered := Plant;`, the copy the Modify writes.
    let nearest = SOURCE
        .lines()
        .enumerate()
        .filter(|(_, l)| l.trim() == "Watered := Plant;")
        .nth(1)
        .unwrap()
        .0
        + 1;
    assert_eq!(*copy_line, serde_json::json!(nearest), "{:#?}", d56[0]);
}

/// d14: `#if` arms of one procedure share its id. Arms that say the same thing
/// are one finding; arms that say different things (`local` / `internal`) are
/// two, `@arm1` and `@arm2`, keyed by order, never by line: blank lines above
/// change neither id nor fingerprint.
/// Breaks (2026-11-13): skip `one_finding_per_arm_claim` -> `SameClaim`
/// reports 2 with one id; collapse every same-id group -> `TwoClaims` reports
/// 1. Each fails; restored, it passes.
#[test]
fn d14_reports_one_finding_per_distinct_arm_claim() {
    let fs = findings(SOURCE);
    let named = |name: &str| -> Vec<(String, String)> {
        of(&fs, "d14-dead-routine", "E27 Arms")
            .into_iter()
            .filter(|f| f["primaryLocation"]["routineName"] == name)
            .map(|f| {
                (
                    f["id"].as_str().unwrap().to_string(),
                    f["fingerprint"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    };
    let same = named("SameClaim");
    assert_eq!(same.len(), 1, "{same:?}");
    let two = named("TwoClaims");
    assert_eq!(two.len(), 2, "{two:?}");
    assert!(
        two[0].0.ends_with("@arm1") && two[1].0.ends_with("@arm2"),
        "{two:?}"
    );
    assert_ne!(two[0].1, two[1].1);

    let moved = SOURCE.replace(
        "codeunit 52804 \"E27 Arms\"",
        "\n\n\ncodeunit 52804 \"E27 Arms\"",
    );
    assert_ne!(moved, SOURCE);
    let fs2 = findings(&moved);
    let mut ids: Vec<(String, String)> = of(&fs2, "d14-dead-routine", "E27 Arms")
        .into_iter()
        .map(|f| {
            (
                f["id"].as_str().unwrap().to_string(),
                f["fingerprint"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    let mut before: Vec<(String, String)> = same.into_iter().chain(two).collect();
    ids.sort();
    before.sort();
    assert_eq!(ids, before);
}
