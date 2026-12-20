//! ENG-751: d37 (Validate without persist) skips a page `Rec` the platform writes after the
//! trigger, and an object-global record that another exposed routine of its object hands out
//! or persists.
//!
//! One workspace; each object holds one case (globals are per object), and each `Validate`'s
//! routine names its row. The test asserts the exact set of (routine, record) d37 fires on, and
//! the skip counters of the sites that must not fire.

use std::collections::BTreeSet;
use std::process::Command;

const DETECTOR: &str = "d37-validate-without-persist";

const SOURCE: &str = r#"table 50750 "D37 Item"
{
    fields
    {
        field(1; Code; Code[20]) { }
        field(2; Name; Text[50]) { }
    }
    keys
    {
        key(PK; Code) { Clustered = true; }
    }
}
page 50751 "D37 Card"
{
    PageType = Card;
    SourceTable = "D37 Item";

    // pagePersistsRec: the platform inserts the new Rec after OnNewRecord.
    trigger OnNewRecord(BelowxRec: Boolean)
    begin
        Rec.Validate(Name, 'New');
    end;

    // Fires: the platform writes nothing after OnOpenPage.
    trigger OnOpenPage()
    begin
        Rec.Validate(Name, 'Open');
    end;
}
page 50752 "D37 Dialog"
{
    PageType = StandardDialog;

    var
        DataRecord: Record "D37 Item";

    // globalHandedOut: GetDataRecord hands DataRecord to its caller.
    trigger OnOpenPage()
    begin
        DataRecord.Validate(Name, 'Dialog');
    end;

    procedure GetDataRecord(var R: Record "D37 Item")
    begin
        R := DataRecord;
    end;
}
codeunit 50753 "D37 Exit Global"
{
    var
        G: Record "D37 Item";

    // globalHandedOut: GetG returns G.
    procedure ValidateExit()
    begin
        G.Validate(Name, 'Exit');
    end;

    procedure GetG(): Record "D37 Item"
    begin
        exit(G);
    end;
}
codeunit 50754 "D37 Copy Global"
{
    var
        G: Record "D37 Item";

    // globalHandedOut: CopyOut copies G into its var parameter.
    procedure ValidateCopy()
    begin
        G.Validate(Name, 'Copy');
    end;

    procedure CopyOut(var R: Record "D37 Item")
    begin
        R.Copy(G);
    end;
}
codeunit 50755 "D37 Persist Elsewhere"
{
    var
        G: Record "D37 Item";

    // globalPersistedElsewhere: SaveG persists the same G.
    procedure ValidatePersisted()
    begin
        G.Validate(Name, 'Saved');
    end;

    procedure SaveG()
    begin
        G.Modify();
    end;
}
codeunit 50756 "D37 Local Helper"
{
    var
        G: Record "D37 Item";

    // Fires: only a `local` helper persists G, and nothing outside the object reaches it.
    procedure ValidateLocalHelper()
    begin
        G.Validate(Name, 'Local');
    end;

    local procedure SaveLocal()
    begin
        G.Modify();
    end;
}
codeunit 50760 "D37 Same Object Pass"
{
    var
        G: Record "D37 Item";

    // Fires: a public routine passes G by var, but only to a helper of the SAME
    // object, so G never leaves the object.
    procedure ValidateSamePass()
    begin
        G.Validate(Name, 'Same');
    end;

    procedure PassInside()
    begin
        Touch(G);
    end;

    local procedure Touch(var R: Record "D37 Item")
    begin
        R.Name := R.Name;
    end;
}
codeunit 50757 "D37 Other Global"
{
    var
        G: Record "D37 Item";
        H: Record "D37 Item";

    // Fires: SaveH persists H, another global of the same table, and the local helper
    // another (local) variable of it.
    procedure ValidateOther()
    begin
        G.Validate(Name, 'Other');
    end;

    procedure SaveH()
    begin
        H.Modify();
    end;

    local procedure SaveLocalVar()
    var
        L: Record "D37 Item";
    begin
        L.Modify();
    end;
}
codeunit 50758 "D37 Unused Global"
{
    var
        G: Record "D37 Item";

    // Fires: G is used nowhere else.
    procedure ValidateOnly()
    begin
        G.Validate(Name, 'Only');
    end;
}
codeunit 50759 "D37 Local Rec"
{
    // Fires: a local record, never persisted.
    procedure ValidateLocal()
    var
        L: Record "D37 Item";
    begin
        L.Validate(Name, 'Local');
    end;
}
"#;

pub(crate) fn workspace() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"e7510751-0000-4000-8000-0000000000aa","name":"ENG751","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("src/d37.al"), SOURCE).unwrap();
    t
}

/// The exact rows d37 fires on: (routine, record), and the skip counters of the sites that
/// must not fire.
#[test]
fn d37_skips_page_persisted_rec_and_handed_out_globals_only() {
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
    let mut got: BTreeSet<(String, String)> = BTreeSet::new();
    for f in v["payload"]["findings"].as_array().expect("findings") {
        assert_eq!(f["detector"], DETECTOR);
        // "<routine> calls Validate on <record> but ..."
        let words: Vec<&str> = f["rootCause"]
            .as_str()
            .unwrap()
            .split_whitespace()
            .collect();
        got.insert((words[0].to_string(), words[4].to_string()));
    }
    let want: BTreeSet<(String, String)> = [
        ("OnOpenPage", "Rec"),
        ("ValidateLocalHelper", "G"),
        ("ValidateSamePass", "G"),
        ("ValidateOther", "G"),
        ("ValidateOnly", "G"),
        ("ValidateLocal", "L"),
    ]
    .into_iter()
    .map(|(r, n)| (r.to_string(), n.to_string()))
    .collect();
    assert_eq!(got, want);

    let stats = v["payload"]["summary"]["detectorStats"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["detector"] == DETECTOR)
        .expect("d37 stats");
    for (counter, n) in [
        ("pagePersistsRec", 1),
        ("globalHandedOut", 3),
        ("globalPersistedElsewhere", 1),
    ] {
        assert_eq!(stats["skipped"][counter], n, "{counter}: {stats}");
    }
}
