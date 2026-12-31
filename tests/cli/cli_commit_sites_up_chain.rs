//! Commit sites are not dropped going up the call chain (fact 1 of the
//! 2026-11-05 MCP output review).
//!
//! A routine that commits, itself and through dependency code, had both commits
//! in `prove may-commit`'s answer; a caller several hops up had neither: a
//! nearer `Commit()` reached through another callee was the only row, and
//! `explain` printed its count as exact.
//! The cone keeps ONE inherited fact per key, and for a COMMIT that is one per
//! root (the nearest); its witness reached only the nearest carrier. The digest
//! now lists every commit site the root reaches, and every crossing into
//! dependency code behind which a commit lies (`digest::SITE_ENUMERATED`).
//!
//! The program: `Morning` calls `VisitBeds`, which calls the table's `Tend`,
//! which calls the local `OpenTap`, which under one `if` commits and then runs
//! the dependency codeunit `Tap Driver` (its `OnRun` commits). After that
//! `Morning` calls `SignIn`, which commits one hop away.
//!
//! With one row per site, a site is also judged by itself under literal
//! arguments (`literal_reach::unreachable_effects`'s `per_site`), and
//! `commits-on-success-path` ignores a COMMIT the root cannot reach, as the
//! MAY questions do (G23): the `Lit Mgt` workspace below.

use std::path::Path;
use std::process::Command;

use serde_json::Value;

const DEP_GUID: &str = "c0c00001-0000-4000-8000-0000000000c1";

const DEP_SYMBOLS: &str = r#"{"RuntimeVersion":"13.0","Codeunits":[{"Id":50400,"Name":"Tap Driver","Methods":[]}],"AppId":"c0c00001-0000-4000-8000-0000000000c1","Name":"TapDriver","Publisher":"probe","Version":"1.0.0.0"}"#;

const DEP_SOURCE: &str = r#"codeunit 50400 "Tap Driver"
{
    trigger OnRun()
    begin
        Commit();
    end;
}
"#;

/// Line 13 is `OpenTap`'s `Commit()`, line 14 its `Codeunit.Run`.
const WS_TABLE: &str = r#"table 50410 "Flower Bed"
{
    fields
    {
        field(1; "Bed Code"; Code[10]) { }
        field(2; "Dry Area"; Decimal) { }
    }
    keys { key(PK; "Bed Code") { } }

    local procedure OpenTap()
    begin
        if Rec."Dry Area" > 0 then begin
            Commit();
            Codeunit.Run(Codeunit::"Tap Driver");
        end;
    end;

    procedure Tend()
    begin
        OpenTap();
    end;
}
"#;

/// Line 18 is `SignIn`'s `Commit()`.
const WS_CODEUNIT: &str = r#"codeunit 50411 "Garden Round"
{
    local procedure VisitBeds()
    var
        Bed: Record "Flower Bed";
    begin
        Bed.Tend();
    end;

    procedure Morning()
    begin
        VisitBeds();
        SignIn();
    end;

    local procedure SignIn()
    begin
        Commit();
    end;
}
"#;

fn workspace(root: &Path) -> std::path::PathBuf {
    let ws = root.join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"c0c00002-0000-4000-8000-0000000000c2","name":"Garden","publisher":"t","version":"1.0.0.0",
            "dependencies":[{{"id":"{DEP_GUID}","name":"TapDriver","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(ws.join("src/FlowerBed.Table.al"), WS_TABLE).unwrap();
    std::fs::write(ws.join("src/GardenRound.Codeunit.al"), WS_CODEUNIT).unwrap();
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_TapDriver_1.0.0.0.app"),
        DEP_GUID,
        "TapDriver",
        "1.0.0.0",
        DEP_SYMBOLS,
        &[("src/TapDriver.Codeunit.al", DEP_SOURCE)],
        "",
    );
    ws
}

fn alsem(args: &[&str]) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

/// A COMMIT row's place: `file:line` of a site, or `beyond <boundary>`.
fn place(e: &Value) -> String {
    match e["detail"]["boundary"].as_str() {
        Some(b) => format!("beyond {b}"),
        None => format!(
            "{}:{}",
            e["evidence"]["file"].as_str().unwrap_or("?"),
            e["evidence"]["line"]
        ),
    }
}

fn commit_places(ws: &Path, routine: &str) -> Vec<String> {
    let (code, stdout) = alsem(&["prove", ws.to_str().unwrap(), routine, "may-commit"]);
    assert_eq!(code, Some(0), "prove {routine}: {stdout}");
    places_of(&serde_json::from_str(&stdout).expect("prove JSON"))
}

/// A may-commit prove document's COMMIT rows, sorted (its answer must be yes).
fn places_of(v: &Value) -> Vec<String> {
    assert_eq!(v["payload"]["result"]["answer"], "yes", "{v}");
    let mut places: Vec<String> = v["payload"]["result"]["evidence"]
        .as_array()
        .expect("evidence")
        .iter()
        .filter(|e| e["type"] == "COMMIT")
        .map(place)
        .collect();
    places.sort();
    places
}

const OPEN_TAP_COMMIT: &str = "ws:src/FlowerBed.Table.al:13";
const SIGN_IN_COMMIT: &str = "ws:src/GardenRound.Codeunit.al:18";
const BEYOND_DEP: &str = "beyond Codeunit Tap Driver::OnRun";

/// The precondition: from the table procedure itself, both of its commits.
#[test]
fn the_table_procedure_lists_its_own_commit_and_the_dependency_one() {
    let t = tempfile::tempdir().unwrap();
    let ws = workspace(t.path());
    assert_eq!(
        commit_places(&ws, "Flower Bed::OpenTap"),
        vec![BEYOND_DEP.to_string(), OPEN_TAP_COMMIT.to_string()]
    );
}

/// The bug: two hops above `OpenTap` (three from `Morning`), with a nearer
/// commit through `SignIn`, every commit is still a row.
#[test]
fn a_root_above_a_nearer_commit_lists_every_commit_site() {
    let t = tempfile::tempdir().unwrap();
    let ws = workspace(t.path());
    let all = vec![
        BEYOND_DEP.to_string(),
        OPEN_TAP_COMMIT.to_string(),
        SIGN_IN_COMMIT.to_string(),
    ];
    assert_eq!(commit_places(&ws, "Garden Round::Morning"), all);
    // Two hops above the table procedure, with no nearer commit.
    assert_eq!(
        commit_places(&ws, "Garden Round::VisitBeds"),
        vec![BEYOND_DEP.to_string(), OPEN_TAP_COMMIT.to_string()]
    );
}

/// `explain`'s counts agree with the rows, and claim no more than they know.
#[test]
fn explain_counts_every_commit_site_and_entry_point() {
    let t = tempfile::tempdir().unwrap();
    let ws = workspace(t.path());
    let (code, stdout) = alsem(&[
        "explain",
        ws.to_str().unwrap(),
        "--routine",
        "Garden Round::Morning",
    ]);
    assert_eq!(code, Some(0), "{stdout}");
    // `yes`: `SignIn` commits unconditionally.
    assert!(
        stdout.contains("commits: yes (2 sites; 1 dependency routine entered that commits)"),
        "{stdout}"
    );
    assert!(
        stdout.contains(
            "commits: yes — 2 sites in workspace code; 1 dependency routine entered that commits:"
        ),
        "{stdout}"
    );
    // r3 §7 R5: a replayed route's guards, as prove prints them.
    assert!(
        stdout
            .contains("COMMIT at ws:src/FlowerBed.Table.al:13 (1 guard on the route, 0 evaluated)"),
        "{stdout}"
    );
    assert!(
        stdout.contains("COMMIT at ws:src/GardenRound.Codeunit.al:18"),
        "{stdout}"
    );
    assert!(
        stdout.contains(
            "Codeunit \"Tap Driver\" (50400)::OnRun, entered at ws:src/FlowerBed.Table.al:14"
        ),
        "{stdout}"
    );
    assert!(
        !stdout.contains("at least"),
        "a finished search is exact: {stdout}"
    );
}

/// `Loop` is self-recursive, so the cone keeps its guarded `Commit()` (a
/// recursive SCC has nowhere to keep the requirement); only the literal pass
/// sees that both roots pass `false`. Line 16 is `Near`'s `Commit()`, line 22
/// `Loop`'s.
const LIT_CODEUNIT: &str = r#"codeunit 50420 "Lit Mgt"
{
    procedure RootDead()
    begin
        Loop(false, 0);
    end;

    procedure RootMixed()
    begin
        Near();
        Loop(false, 0);
    end;

    local procedure Near()
    begin
        Commit();
    end;

    local procedure Loop(DoCommit: Boolean; Depth: Integer)
    begin
        if DoCommit then
            Commit();
        if Depth < 3 then
            Loop(DoCommit, Depth + 1);
    end;
}
"#;

fn lit_workspace(root: &Path) -> std::path::PathBuf {
    let ws = root.join("lit");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"c0c00003-0000-4000-8000-0000000000c3","name":"Lit","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/LitMgt.Codeunit.al"), LIT_CODEUNIT).unwrap();
    ws
}

/// A site is judged by its own operation: `RootMixed` reaches two commits,
/// and the one in `Loop` cannot run (`false` reaches `if DoCommit`). Judged
/// by its kind, it was live because `Near`'s is.
#[test]
fn a_literal_dead_site_is_not_counted_beside_a_live_one() {
    let t = tempfile::tempdir().unwrap();
    let ws = lit_workspace(t.path());
    let (code, stdout) = alsem(&[
        "explain",
        ws.to_str().unwrap(),
        "--routine",
        "Lit Mgt::RootMixed",
    ]);
    assert_eq!(code, Some(0), "{stdout}");
    assert!(
        stdout.contains(
            "commits: yes — 1 site in workspace code; 0 dependency routines entered that commit:"
        ),
        "{stdout}"
    );
    assert!(
        stdout.contains("COMMIT at ws:src/LitMgt.Codeunit.al:16"),
        "{stdout}"
    );
    assert!(
        !stdout.contains("COMMIT at ws:src/LitMgt.Codeunit.al:22"),
        "{stdout}"
    );
}

/// `commits-on-success-path` counts no COMMIT the root cannot reach under
/// literal arguments, as `may-commit` does not: both answer `no`.
#[test]
fn commits_on_success_path_ignores_a_literal_dead_commit() {
    let t = tempfile::tempdir().unwrap();
    let ws = lit_workspace(t.path());
    for question in ["may-commit", "commits-on-success-path"] {
        let (code, stdout) = alsem(&["prove", ws.to_str().unwrap(), "Lit Mgt::RootDead", question]);
        let v: Value = serde_json::from_str(&stdout).expect("prove JSON");
        assert_eq!(v["payload"]["result"]["answer"], "no", "{question}: {v}");
        assert_eq!(code, Some(0), "{question}: {stdout}");
    }
}

/// A commit deeper than the site search's depth bound (64 calls) is not
/// listed, so the counts say "at least": `Root` calls `Near` (commits) and a
/// chain of 70 procedures whose last one commits.
#[test]
fn a_site_beyond_the_depth_bound_makes_the_counts_a_lower_bound() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("deep");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"c0c00004-0000-4000-8000-0000000000c4","name":"Deep","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    let mut src = String::from(
        "codeunit 50430 \"Deep Mgt\"\n{\n    procedure Root()\n    begin\n        Near();\n        P0();\n    end;\n\n    local procedure Near()\n    begin\n        Commit();\n    end;\n",
    );
    for i in 0..70 {
        let body = if i == 69 {
            "Commit();".to_string()
        } else {
            format!("P{}();", i + 1)
        };
        src.push_str(&format!(
            "\n    local procedure P{i}()\n    begin\n        {body}\n    end;\n"
        ));
    }
    src.push_str("}\n");
    std::fs::write(ws.join("src/DeepMgt.Codeunit.al"), src).unwrap();
    let (code, stdout) = alsem(&[
        "explain",
        ws.to_str().unwrap(),
        "--routine",
        "Deep Mgt::Root",
    ]);
    assert_eq!(code, Some(0), "{stdout}");
    assert!(
        stdout.contains("commits: yes (at least 1 site)"),
        "{stdout}"
    );
    assert!(
        stdout.contains(
            "commits: yes — at least 1 site in workspace code; at least 0 dependency routines entered that commit:"
        ),
        "{stdout}"
    );
}

/// The reported case on the CDO baseline (skipped unless `CDO_WS` names it;
/// run by `output_cdo::cdo_far_commit_sites_are_listed`, the module
/// `scripts/cdo-gate` runs): a `Commit()` further down the call chain and one
/// inside a dependency are rows beside the nearest one. Before the fix only the
/// nearest was. The routine asked and the places are in the private case file
/// `commit-sites`: `routine <selector>`, `commit <object> <procedure>` (its first
/// `Commit()`), `place <text>`.
pub(crate) fn cdo_far_commit_sites_are_listed() {
    let Some(ws) = crate::cdo::cdo_ws_or_enforce() else {
        return;
    };
    let rows = crate::cdo_goldens::cases(&ws, "commit-sites");
    let Some((asked, wanted)) = rows.as_ref().and_then(|r| r.split_first()) else {
        crate::output_cdo::release_cdo_server("cdo_far_commit_sites_are_listed");
        return;
    };
    let has = |kind: &str| wanted.iter().any(|r| r[0].expose() == kind);
    let whole = asked.len() == 2 && asked[0].expose() == "routine" && has("commit") && has("place");
    if !whole {
        crate::output_cdo::release_cdo_server("cdo_far_commit_sites_are_listed");
        panic!("commit-sites: not a `routine` row first, then `commit` and `place` rows");
    }
    let routine = asked[1].expose();
    // TLS-75: asked of the CDO server `output_cdo`'s tests share (one model).
    let r = crate::output_cdo::with_cdo_server(&ws, |s| {
        s.call(
            9200,
            "alsem_prove",
            serde_json::json!({"routine": routine, "question": "may-commit", "format": "json"}),
        )
    });
    // Read the bytes first: the last release ends the server and deletes its output
    // folder, where a long answer is spilled (review TLS-75, sol).
    let (stdout, _, exit) = crate::mcp_server::cli_bytes(&crate::mcp_server::envelope(&r));
    crate::output_cdo::release_cdo_server("cdo_far_commit_sites_are_listed");
    // Its stderr names the routine asked, a row of the private case file.
    assert_eq!(exit, 0, "commit-sites, row 1: prove failed");
    let doc: Value = serde_json::from_slice(&stdout).expect("prove JSON");
    // Before `places_of`, whose message prints the whole answer.
    assert!(
        doc["payload"]["result"]["answer"] == "yes",
        "commit-sites, row 1: the answer is not `yes`"
    );
    let places = places_of(&doc);
    for (i, row) in wanted.iter().enumerate() {
        let at = format!("commit-sites, row {}", i + 2);
        let want = match row.iter().map(|f| f.expose()).collect::<Vec<_>>()[..] {
            ["commit", object, procedure] => {
                let place = crate::output_cdo::cdo_first_commit(&ws, object, procedure);
                format!("ws:{place}")
            }
            ["place", text] => text.to_string(),
            _ => panic!("{at}: neither a commit nor a place"),
        };
        assert!(places.contains(&want), "{at}: missing");
    }
}

const KIND_DEP_GUID: &str = "c0c00005-0000-4000-8000-0000000000c5";

const KIND_DEP_SYMBOLS: &str = r#"{"RuntimeVersion":"13.0","Tables":[{"Id":50500,"Name":"Kind Log","Fields":[{"Id":1,"Name":"K","TypeDefinition":{"Name":"Integer"}}]}],"Codeunits":[{"Id":50501,"Name":"Kind Writer","Methods":[{"Name":"Write","Parameters":[]}]}],"AppId":"c0c00005-0000-4000-8000-0000000000c5","Name":"KindDep","Publisher":"probe","Version":"1.0.0.0"}"#;

const KIND_DEP_SOURCE: &str = r#"table 50500 "Kind Log"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 50501 "Kind Writer"
{
    // `if … then;`: the Insert's Boolean is consumed, so it raises no
    // implicit error (G20), whose resource-less row at each crossing would
    // leave no crossing without a row.
    procedure Write()
    var
        Log: Record "Kind Log";
    begin
        if Log.Insert() then;
    end;
}
"#;

/// `Root` shows a message through `Near` (line 14) and through `Middle →
/// Deeper` (line 27), and calls `Kind Writer.Write` itself (line 7) and
/// through `Middle` (line 21): two crossings into one dependency routine
/// that inserts one table.
const KIND_WS: &str = r#"codeunit 50510 "Kind Mgt"
{
    procedure Root()
    var
        Writer: Codeunit "Kind Writer";
    begin
        Writer.Write();
        Near();
        Middle();
    end;

    local procedure Near()
    begin
        Message('near');
    end;

    local procedure Middle()
    var
        Writer: Codeunit "Kind Writer";
    begin
        Writer.Write();
        Deeper();
    end;

    local procedure Deeper()
    begin
        Message('deeper');
    end;
}
"#;

fn kind_workspace(root: &Path) -> std::path::PathBuf {
    let ws = root.join("kind");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"c0c00006-0000-4000-8000-0000000000c6","name":"Kind","publisher":"t","version":"1.0.0.0",
            "dependencies":[{{"id":"{KIND_DEP_GUID}","name":"KindDep","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(ws.join("src/KindMgt.Codeunit.al"), KIND_WS).unwrap();
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_KindDep_1.0.0.0.app"),
        KIND_DEP_GUID,
        "KindDep",
        "1.0.0.0",
        KIND_DEP_SYMBOLS,
        &[("src/KindDep.al", KIND_DEP_SOURCE)],
        "",
    );
    ws
}

/// Every resource-less kind is listed per site, like COMMIT: both messages
/// are places. And the table write keeps one row (at the nearer crossing),
/// so the second crossing into `Kind Writer.Write` has none: the entry-point
/// counts say "at least".
#[test]
fn every_resource_less_site_is_a_place_and_entry_points_say_at_least() {
    let t = tempfile::tempdir().unwrap();
    let ws = kind_workspace(t.path());
    let (code, stdout) = alsem(&[
        "explain",
        ws.to_str().unwrap(),
        "--routine",
        "Kind Mgt::Root",
    ]);
    assert_eq!(code, Some(0), "{stdout}");
    assert!(stdout.contains("UI at 2 places:"), "{stdout}");
    // Engine limits wave 2 (compact card): both places, their file once.
    assert!(
        stdout.contains("UI_MESSAGE at ws:src/KindMgt.Codeunit.al lines 14, 27"),
        "{stdout}"
    );
    assert!(
        // Output validation §5.2: the header's scope clause.
        stdout.contains("(at least 1 dependency routine entered at at least 1 dependency call)"),
        "{stdout}"
    );
}
