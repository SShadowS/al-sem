//! ENG-361: d1's texts for a `Get` on a setup table in a loop. Without a key it is read once; with one,
//! once per different key. Both stay `info`.

use std::process::Command;

const SOURCE: &str = r#"table 50361 "E361 Setup"
{
    fields
    {
        field(1; "Primary Key"; Code[10]) { }
    }
    keys
    {
        key(PK; "Primary Key") { Clustered = true; }
    }
}

codeunit 50362 "E361 Loops"
{
    procedure Keyless()
    var
        S: Record "E361 Setup";
        i: Integer;
    begin
        for i := 1 to 9 do
            S.Get();
    end;

    procedure Keyed(C: Code[10])
    var
        S: Record "E361 Setup";
        i: Integer;
    begin
        for i := 1 to 9 do
            S.Get(C);
    end;

    // The engine does not record this Get's arguments.
    procedure OnResult(C: Code[10])
    var
        i: Integer;
    begin
        for i := 1 to 9 do
            Setup().Get(C);
    end;

    procedure Setup() S: Record "E361 Setup"
    begin
    end;

    local procedure NeverCalled(C: Code[10])
    var
        S: Record "E361 Setup";
        i: Integer;
    begin
        for i := 1 to 9 do
            S.Get(C);
    end;
}
"#;

#[test]
fn a_keyed_setup_get_is_said_to_cost_one_read_per_key() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"id":"e8040361-0000-4000-8000-0000000000aa","name":"E361","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("E361.al"), SOURCE).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args([
            "analyze",
            "--detector",
            "d1-db-op-in-loop",
            "--format",
            "json",
        ])
        .arg(dir.path())
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    let findings = v["payload"]["findings"].as_array().expect("findings");
    let mut got: Vec<_> = findings
        .iter()
        .map(|f| {
            let says = |text: &serde_json::Value| {
                let text = text.as_str().unwrap();
                match (
                    text.contains("one round trip per different key"),
                    text.contains("at most once") || text.contains("after the first hit"),
                ) {
                    (true, false) => "per key",
                    (false, true) => "once",
                    _ => panic!("{text}"),
                }
            };
            (
                f["primaryLocation"]["routineName"].as_str().unwrap(),
                f["severity"].as_str().unwrap(),
                says(&f["rootCause"]),
                says(&f["fixHint"]["description"]),
            )
        })
        .collect();
    got.sort_unstable();
    assert_eq!(
        got,
        [
            ("Keyed", "info", "per key", "per key"),
            ("Keyless", "info", "once", "once"),
            ("NeverCalled", "info", "per key", "per key"),
            ("OnResult", "info", "per key", "per key"),
        ]
    );

    // The dead-routine note goes before the setup note, as it does with the keyless one.
    let dead = findings
        .iter()
        .find(|f| f["primaryLocation"]["routineName"] == "NeverCalled")
        .unwrap()["rootCause"]
        .as_str()
        .unwrap();
    let at = |text: &str| dead.find(text).unwrap_or_else(|| panic!("{text}: {dead}"));
    assert!(at("appears unreachable") < at("(Setup table"), "{dead}");

    let stats = v["payload"]["summary"]["detectorStats"].as_array().unwrap();
    let d1 = stats
        .iter()
        .find(|s| s["detector"] == "d1-db-op-in-loop")
        .unwrap();
    assert_eq!(d1["skipped"]["downgradedSetupSingleton"], 4, "{d1}");
}
