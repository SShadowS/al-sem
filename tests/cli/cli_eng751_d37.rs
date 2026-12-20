//! ENG-751: d37 (Validate without persist) skips a page `Rec` the platform writes after the
//! trigger, and DOWNGRADES (to `info`, naming the witness) a Validate on an object-global record
//! that another exposed routine of its object hands out or persists.
//!
//! One workspace; each object holds one case (globals are per object), and each `Validate`'s
//! routine names its row. The test asserts the exact rows d37 fires on, as (routine, record,
//! severity), that every `info` row's root cause and second evidence step name its witness
//! routine, and the skip and downgrade counters.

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

    // medium: the platform writes nothing after OnOpenPage.
    trigger OnOpenPage()
    begin
        Rec.Validate(Name, 'Open');
    end;
}
page 50761 "D37 Card Reset"
{
    PageType = Card;
    SourceTable = "D37 Item";

    // medium: Rec.Init discards the Validate before the platform inserts Rec.
    trigger OnNewRecord(BelowxRec: Boolean)
    begin
        Rec.Validate(Name, 'Reset');
        Rec.Init();
    end;
}
page 50752 "D37 Dialog"
{
    PageType = StandardDialog;

    var
        DataRecord: Record "D37 Item";

    // info: GetDataRecord hands DataRecord to its caller.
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

    // info: GetG returns G.
    procedure ValidateExit()
    begin
        G.Validate(Name, 'Exit');
    end;

    procedure GetG(): Record "D37 Item"
    begin
        exit(G);
    end;
}
codeunit 50762 "D37 Transfer Global"
{
    var
        G: Record "D37 Item";

    // info: TransferOut copies G's fields into its var parameter.
    procedure ValidateTransfer()
    begin
        G.Validate(Name, 'Transfer');
    end;

    procedure TransferOut(var R: Record "D37 Item")
    begin
        R.TransferFields(G);
    end;
}
codeunit 50755 "D37 Persist Elsewhere"
{
    var
        G: Record "D37 Item";

    // info: the OnRun trigger persists the same G.
    trigger OnRun()
    begin
        G.Modify();
    end;

    procedure ValidatePersisted()
    begin
        G.Validate(Name, 'Saved');
    end;
}
codeunit 50754 "D37 Copy Global"
{
    var
        G: Record "D37 Item";

    // medium: R.Copy(G) is no hand-out.
    procedure ValidateCopy()
    begin
        G.Validate(Name, 'Copy');
    end;

    procedure CopyOut(var R: Record "D37 Item")
    begin
        R.Copy(G);
    end;
}
codeunit 50763 "D37 By Var"
{
    var
        G: Record "D37 Item";
        Helper: Codeunit "D37 Var Helper";

    // medium: passing G by var to another object's routine is no hand-out.
    procedure ValidateByVar()
    begin
        G.Validate(Name, 'ByVar');
    end;

    procedure PassOut()
    begin
        Helper.Touch(G);
    end;
}
codeunit 50764 "D37 Var Helper"
{
    procedure Touch(var R: Record "D37 Item")
    begin
        R.Name := R.Name;
    end;
}
codeunit 50765 "D37 Reload"
{
    var
        G: Record "D37 Item";

    // medium: GetReloaded reloads G before it hands it out.
    procedure ValidateReload()
    begin
        G.Validate(Name, 'Reload');
    end;

    procedure GetReloaded(): Record "D37 Item"
    begin
        G.Get('X');
        exit(G);
    end;
}
codeunit 50766 "D37 Loop"
{
    var
        G: Record "D37 Item";

    // medium: Next overwrites the Validated record on every round.
    procedure Reprice()
    begin
        if G.FindSet() then
            repeat
                G.Validate(Name, 'Loop');
            until G.Next() = 0;
    end;

    procedure GetLooped(): Record "D37 Item"
    begin
        exit(G);
    end;
}
codeunit 50770 "D37 Clear Sibling"
{
    var
        G: Record "D37 Item";

    // medium: the only hand-out clears G first (sol r2).
    procedure ValidateClearSib()
    begin
        G.Validate(Name, 'C');
    end;

    procedure GetCleared(): Record "D37 Item"
    begin
        Clear(G);
        exit(G);
    end;
}
codeunit 50771 "D37 ClearAll After"
{
    var
        G: Record "D37 Item";

    // medium: ClearAll() replaces every global after the Validate.
    procedure ValidateClearAll()
    begin
        G.Validate(Name, 'CA');
        ClearAll();
    end;

    procedure GetAfterClearAll(): Record "D37 Item"
    begin
        exit(G);
    end;
}
codeunit 50772 "D37 Assign Sibling"
{
    var
        G: Record "D37 Item";
        Other: Record "D37 Item";

    // medium: the only hand-out assigns G first (Opus r2 I1).
    procedure ValidateAssignSib()
    begin
        G.Validate(Name, 'AS');
    end;

    procedure GetAssigned(): Record "D37 Item"
    begin
        G := Other;
        exit(G);
    end;
}
codeunit 50773 "D37 Reload Persist"
{
    var
        G: Record "D37 Item";

    // medium: the only persisting sibling reloads G first (Opus r2 I1).
    procedure ValidateReloadPersist()
    begin
        G.Validate(Name, 'RP');
    end;

    procedure SaveReloaded()
    begin
        G.Get('X');
        G.Modify();
    end;
}
codeunit 50769 "D37 Reassign"
{
    var
        G: Record "D37 Item";
        Other: Record "D37 Item";

    // medium: `G := Other` replaces the Validated record before anything hands it out.
    procedure ValidateThenAssign()
    begin
        G.Validate(Name, 'Gone');
        G := Other;
    end;

    procedure GetReassigned(): Record "D37 Item"
    begin
        exit(G);
    end;
}
codeunit 50767 "D37 Self"
{
    var
        G: Record "D37 Item";

    // medium: only ANOTHER routine's hand-out counts.
    procedure ValidateAndExit(): Record "D37 Item"
    begin
        G.Validate(Name, 'Self');
        exit(G);
    end;
}
codeunit 50756 "D37 Local Helper"
{
    var
        G: Record "D37 Item";

    // medium: only a `local` helper persists G, and nothing outside the object reaches it.
    procedure ValidateLocalHelper()
    begin
        G.Validate(Name, 'Local');
    end;

    local procedure SaveLocal()
    begin
        G.Modify();
    end;
}
codeunit 50757 "D37 Other Global"
{
    var
        G: Record "D37 Item";
        H: Record "D37 Item";

    // medium: SaveH persists H, another global of the same table, and the local helper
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
codeunit 50768 "D37 Shadow"
{
    var
        G: Record "D37 Item";

    // medium: Shadowed returns its own scalar G, not the global.
    procedure ValidateShadow()
    begin
        G.Validate(Name, 'Shadow');
    end;

    procedure Shadowed(): Integer
    var
        G: Integer;
    begin
        exit(G);
    end;
}
codeunit 50758 "D37 Unused Global"
{
    var
        G: Record "D37 Item";

    // medium: G is used nowhere else.
    procedure ValidateOnly()
    begin
        G.Validate(Name, 'Only');
    end;
}
codeunit 50759 "D37 Local Rec"
{
    // medium: a local record, never persisted.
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

/// The exact rows d37 fires on, (routine, record, severity), the witness each `info` row
/// names, and the skip and downgrade counters.
#[test]
fn d37_skips_page_persisted_rec_and_downgrades_handed_out_globals() {
    let t = workspace();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze"])
        .arg(t.path())
        .args(["--detector", DETECTOR, "--format", "json", "--scope", "all"])
        // the evidence path is only in the JSON under --with-evidence
        .arg("--with-evidence")
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    // (routine, record, severity, witness routine of an `info` row)
    let mut want: Vec<(String, String, String, Option<String>)> = [
        ("OnOpenPage", "Rec", "medium", None),
        ("OnNewRecord", "Rec", "medium", None),
        ("OnOpenPage", "DataRecord", "info", Some("GetDataRecord")),
        ("ValidateExit", "G", "info", Some("GetG")),
        ("ValidateTransfer", "G", "info", Some("TransferOut")),
        ("ValidatePersisted", "G", "info", Some("OnRun")),
        ("ValidateCopy", "G", "medium", None),
        ("ValidateByVar", "G", "medium", None),
        ("ValidateReload", "G", "medium", None),
        ("Reprice", "G", "medium", None),
        ("ValidateThenAssign", "G", "medium", None),
        ("ValidateClearSib", "G", "medium", None),
        ("ValidateClearAll", "G", "medium", None),
        ("ValidateAssignSib", "G", "medium", None),
        ("ValidateReloadPersist", "G", "medium", None),
        ("ValidateAndExit", "G", "medium", None),
        ("ValidateLocalHelper", "G", "medium", None),
        ("ValidateOther", "G", "medium", None),
        ("ValidateShadow", "G", "medium", None),
        ("ValidateOnly", "G", "medium", None),
        ("ValidateLocal", "L", "medium", None),
    ]
    .into_iter()
    .map(|(r, n, s, w)| {
        (
            r.to_string(),
            n.to_string(),
            s.to_string(),
            w.map(str::to_string),
        )
    })
    .collect();
    want.sort();

    let mut got: Vec<(String, String, String, Option<String>)> = Vec::new();
    for f in v["payload"]["findings"].as_array().expect("findings") {
        assert_eq!(f["detector"], DETECTOR);
        let root_cause = f["rootCause"].as_str().unwrap();
        // "<routine> calls Validate on <record> but ..."
        let words: Vec<&str> = root_cause.split_whitespace().collect();
        let severity = f["severity"].as_str().unwrap().to_string();
        let path = f["evidencePath"].as_array().unwrap();
        // An `info` row names its witness: "... through <W> (" or "... in <W> (", and a
        // second evidence step whose note starts with "<W> ".
        let witness = (severity == "info").then(|| {
            assert_eq!(path.len(), 2, "{f}");
            let note = path[1]["note"].as_str().unwrap();
            let w = note.split_whitespace().next().unwrap().to_string();
            assert!(
                root_cause.contains(" — but ")
                    && (root_cause.contains(&format!(" through {w} ("))
                        || root_cause.contains(&format!(" in {w} ("))),
                "{root_cause}"
            );
            w
        });
        if witness.is_none() {
            assert_eq!(path.len(), 1, "{f}");
            assert!(!root_cause.contains(" — but "), "{root_cause}");
        }
        got.push((
            words[0].to_string(),
            words[4].to_string(),
            severity,
            witness,
        ));
    }
    got.sort();
    assert_eq!(got, want);

    let stats = v["payload"]["summary"]["detectorStats"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["detector"] == DETECTOR)
        .expect("d37 stats");
    for (counter, n) in [
        ("pagePersistsRec", 1),
        ("downgradedHandedOut", 3),
        ("downgradedPersistedElsewhere", 1),
    ] {
        assert_eq!(stats["skipped"][counter], n, "{counter}: {stats}");
    }
    for gone in ["globalHandedOut", "globalPersistedElsewhere"] {
        assert!(stats["skipped"].get(gone).is_none(), "{gone}: {stats}");
    }
}
