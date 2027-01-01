//! ENG-1379: the platform adds fields such as `SystemId` to every table. No table declares them, so a write to one
//! was no write of any field, and a rule on it passed without having checked anything.

use std::path::Path;

use serde_json::Value;

const CODE: &str = r#"table 53950 "Crock"
{
    fields { field(1; Shelf; Integer) { } field(2; Glaze; Code[10]) { } }
    keys { key(PK; Shelf) { } }
    procedure ByRec(G: Guid) begin Rec.SystemId := G; end;
    procedure Bare(G: Guid) begin SystemId := G; end;
    procedure OwnVariable(G: Guid) var SystemId: Guid; begin SystemId := G; end;
}
codeunit 53952 "Potter"
{
    procedure Named(var C: Record "Crock"; G: Guid) begin C.SystemId := G; end;
    procedure Quoted(var C: Record "Crock"; G: Guid) begin C."systemid" := G; end;
    procedure InWith(var C: Record "Crock"; G: Guid) begin with C do SystemId := G; end;
    procedure Dated(var C: Record "Crock") begin C.SystemCreatedAt := CurrentDateTime(); end;
    procedure Checked(var C: Record "Crock"; G: Guid) begin C.TestField(Glaze); C.SystemId := G; end;
    procedure Reads(var C: Record "Crock"): Guid begin exit(C.SystemId); end;
    procedure OfAnError(G: Guid) var I: ErrorInfo; begin I.SystemId := G; end;
    procedure CopyId(var C: Record "Crock"; var B: Record "Crock") begin C.TestField(C.Glaze); C.SystemId := B.SystemId; end;
    procedure FromGlobal(var C: Record "Crock") begin C.TestField(C.Glaze); C.SystemId := Held.SystemId; end;
    procedure FromUnknown(var C: Record "Crock"; var N: Record "Not Loaded") begin C.TestField(C.Glaze); C.SystemId := N.SystemId; end;
    procedure Validated(var C: Record "Crock"; G: Guid) begin C.Validate(SystemId, G); end;
    procedure Bulk(var C: Record "Crock") begin C.ModifyAll(SystemModifiedAt, CurrentDateTime()); end;
    procedure Saved(G: Guid) var C: Record "Crock"; begin C.SystemId := G; C.Insert(); end;
    procedure Shelves(var C: Record "Crock") begin C.Shelf := 1; end;
    procedure Far(var F: Record "Far Crock"; G: Guid) begin F.SystemId := G; end;
    procedure FarUser(var F: Record "Far Crock"; G: Guid) begin F.SystemModifiedBy := G; end;
    var Held: Record "Crock";
}
table 53953 "Lid"
{
    fields { field(1; Shelf; Integer) { } field(2; Glaze; Code[10]) { } }
    keys { key(PK; Shelf) { } }
}
codeunit 53954 "Lid Setter"
{
    procedure One(var L: Record "Lid"; G: Guid) begin L.TestField(Glaze); L.SystemId := G; end;
    procedure Two(var L: Record "Lid"; G: Guid) begin L.TestField(Glaze); L.SystemId := G; end;
    procedure Three(var L: Record "Lid"; G: Guid) begin L.TestField(Glaze); L.SystemId := G; end;
    procedure Without(var L: Record "Lid"; G: Guid) begin L.SystemId := G; end;
}
"#;

const ROUTINES: u64 = 23;

/// `Urn`'s own procedure has the name of a platform field (alc 18.0.41: only the warning AL0486). Reading it runs code,
/// so the check before doesn't count. In a program of its own: with such a procedure in the project, no
/// `C.TestField(C.F)` counts for a write to a field of that name.
const OWN_PROCEDURE: &str = r#"table 53951 "Jug"
{
    fields { field(1; Shelf; Integer) { } field(2; Glaze; Code[10]) { } field(3; Mark; Guid) { } }
    keys { key(PK; Shelf) { } }
}
table 53955 "Urn"
{
    fields { field(1; Shelf; Integer) { } }
    keys { key(PK; Shelf) { } }
    procedure SystemId(): Guid begin Next(); end;
}
codeunit 53956 "Jug Setter"
{
    procedure FromField(var C: Record "Jug"; var B: Record "Jug") begin C.TestField(C.Glaze); C.Mark := B.SystemId; end;
    procedure FromProcedure(var C: Record "Jug"; var U: Record "Urn") begin C.TestField(C.Glaze); C.Mark := U.SystemId; end;
}
"#;

fn workspace(code: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"id":"13790000-0000-4000-8000-000000000001","name":"Pottery","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[{"id":"13790000-0000-4000-8000-000000000002","name":"Far","publisher":"probe","version":"1.0.0.0"}]}"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("Code.al"), code).unwrap();
    crate::symbol_app::write_symbol_app(
        &dir.path().join(".alpackages/Far.app"),
        "13790000-0000-4000-8000-000000000002",
        "Far",
        "1.0.0.0",
        r#"{"RuntimeVersion":"13.0","Tables":[{"Id":53960,"Name":"Far Crock","Fields":[{"Id":1,"Name":"Shelf","TypeDefinition":{"Name":"Integer"}}]}],"AppId":"13790000-0000-4000-8000-000000000002","Name":"Far","Publisher":"probe","Version":"1.0.0.0"}"#,
    );
    dir
}

/// Who writes what of `table` without a check of `Glaze`, in a program of `routines`; `field`: a rule on this one only.
fn unchecked(ws: &Path, routines: u64, table: &str, field: Option<&str>) -> Vec<String> {
    let field = field.map_or_else(String::new, |f| format!("      write.field: {f}\n"));
    let policy = ws.join("own.yaml");
    std::fs::write(
        &policy,
        format!(
            "version: 2\nrules:\n  - id: pin\n    severity: medium\n    onUnknown: fail-open\n    when:\n      write.table: \"{table}\"\n{field}    requires:\n      rule.kind: TestField\n      rule.atoms: \"glaze is empty\"\n"
        ),
    )
    .unwrap();
    let out = crate::clean_env::command(env!("CARGO_BIN_EXE_alsem"))
        .args(["policy", "check"])
        .arg(ws)
        .arg("--policy")
        .arg(&policy)
        .args(["--format", "json"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{err}");
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    // One that isn't judged must not look right.
    let count = |key: &str| v["ruleSummaries"][0][key].as_u64().unwrap();
    assert_eq!(
        count("routinesPassed") + count("routinesMatched"),
        routines,
        "{v}"
    );
    let mut found: Vec<String> = (v["findings"].as_array().unwrap().iter())
        .map(|f| {
            let cause = f["rootCause"].as_str().unwrap();
            let said = cause.strip_suffix(" without the rule this policy pins");
            said.unwrap_or_else(|| panic!("{f}")).to_string()
        })
        .collect();
    found.sort();
    found
}

#[test]
fn a_write_to_a_platform_field_is_a_write_of_its_table() {
    let ws = workspace(CODE);
    let ids = [
        "Bare writes Crock.SystemId",
        "ByRec writes Crock.SystemId",
        "FromGlobal writes Crock.SystemId",
        "FromUnknown writes Crock.SystemId",
        "InWith writes Crock.SystemId",
        "Named writes Crock.SystemId",
        "Quoted writes Crock.SystemId",
        "Saved writes Crock.SystemId",
        "Validated writes Crock.SystemId",
    ];
    // Not `CopyId`: the value reads a field of the platform, which runs no code, so its check counts (ENG-1296).
    // The two `From...` may run code between the check and the write, as far as alsem can tell.
    assert_eq!(
        unchecked(ws.path(), ROUTINES, "Crock", Some("SystemId")),
        ids
    );
    // A rule on the whole table.
    let mut all = ids.to_vec();
    all.extend([
        "Bulk writes Crock.SystemModifiedAt",
        "Dated writes Crock.SystemCreatedAt",
        "Shelves writes Crock.Shelf",
    ]);
    all.sort_unstable();
    assert_eq!(unchecked(ws.path(), ROUTINES, "Crock", None), all);
    // Another app's table, known by its symbols only.
    assert_eq!(
        unchecked(ws.path(), ROUTINES, "Far Crock", None),
        [
            "Far writes Far Crock.SystemId",
            "FarUser writes Far Crock.SystemModifiedBy",
        ]
    );
}

#[test]
fn a_procedure_named_like_a_platform_field_is_no_field() {
    let ws = workspace(OWN_PROCEDURE);
    assert_eq!(
        unchecked(ws.path(), 3, "Jug", None),
        ["FromProcedure writes Jug.Mark"]
    );
}

/// The other readers of the same list: what `explain` and `impact` say a procedure sets, and d65's majority.
#[test]
fn explain_impact_and_d65_count_it_too() {
    let ws = workspace(CODE);
    let run = |args: &[&str]| {
        let out = crate::clean_env::command(env!("CARGO_BIN_EXE_alsem"))
            .arg(args[0])
            .arg(ws.path())
            .args(&args[1..])
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(!text.is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
        text
    };
    let saved = "\"Potter\"::Saved";
    let text = run(&["explain", "--routine", saved]);
    let want = "fields Saved assigns on this table (not operation-specific): SystemId";
    assert!(text.contains(want), "{text}");
    let text = run(&["impact", "--routine", saved, "--no-tests"]);
    assert!(text.contains("the routine assigns \"SystemId\""), "{text}");
    let text = run(&[
        "analyze",
        "--detector",
        "d65-guard-bypass",
        "--format",
        "json",
    ]);
    let v: Value = serde_json::from_str(&text).unwrap();
    let found = v["payload"]["findings"].as_array().unwrap();
    assert_eq!(found.len(), 1, "{v:#}");
    assert!(found[0].to_string().contains("Without"), "{v:#}");
}
