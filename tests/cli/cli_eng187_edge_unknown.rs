//! ENG-187 step 1 (d11/d21 cluster design §2.4, ENG-264 (3)): `edge_unknown` pinned through
//! `alsem analyze`, not only at unit level (`mod.rs`'s `edge_unknown_tests`). In dependency code the
//! detectors' model keeps no call edges, so "no edge" is no fact there: a call may load what it is
//! handed. `NoEdge` (dependency) hands its record to a helper that does NOT load it, then modifies:
//! silent today. The same shape in the workspace (`WsNoLoad`, a resolved helper that does not load)
//! and a dependency routine with no call (`Control`) report d11, so only the dependency side differs.
//! Step 4a keeps `NoEdge` silent (an unresolved call is unknown); this pins it until then.

use al_sem::engine::gate::filter::Scope;
use al_sem::engine::gate::run::{AnalyzeArgs, OutputFormat, run_analyze_with_exit};

const DEP_GUID: &str = "18718718-0000-4000-8000-0000000000d1";
const D11: &str = "d11-modify-without-get";

const DEP_SYMBOLS: &str = r#"{"RuntimeVersion":"13.0","Codeunits":[{"Id":72950,"Name":"E187 Dep Cu","Methods":[{"Name":"NoEdge","Parameters":[]},{"Name":"Control","Parameters":[]}]}],"AppId":"18718718-0000-4000-8000-0000000000d1","Name":"E187Dep","Publisher":"probe","Version":"1.0.0.0"}"#;

const DEP_SOURCE: &str = r#"table 72940 "E187 Dep T"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; V; Integer) { }
    }
    keys { key(PK; "No.") { } }
}
codeunit 72950 "E187 Dep Cu"
{
    procedure NoEdge()
    var R: Record "E187 Dep T";
    begin
        Touch(R);
        R.Modify();
    end;

    procedure Control()
    var R: Record "E187 Dep T";
    begin
        R.Modify();
    end;

    local procedure Touch(var R: Record "E187 Dep T")
    begin
        R.V := 1;
    end;
}
"#;

const WS_SOURCE: &str = r#"codeunit 72960 "E187 Ws"
{
    procedure Go()
    var D: Codeunit "E187 Dep Cu";
    begin
        D.NoEdge();
        D.Control();
    end;

    procedure WsNoLoad()
    var R: Record "E187 Dep T";
    begin
        Touch(R);
        R.Modify();
    end;

    local procedure Touch(var R: Record "E187 Dep T")
    begin
        R.V := 1;
    end;
}
"#;

fn workspace() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path();
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"18718718-0000-4000-8000-0000000000d2","name":"E187Ws","publisher":"t","version":"1.0.0.0",
            "dependencies":[{{"id":"{DEP_GUID}","name":"E187Dep","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(ws.join("src/Ws.al"), WS_SOURCE).unwrap();
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_E187Dep_1.0.0.0.app"),
        DEP_GUID,
        "E187Dep",
        "1.0.0.0",
        DEP_SYMBOLS,
        &[("src/Dep.al", DEP_SOURCE)],
        "",
    );
    t
}

/// The routine names d11 reports at `--scope all`, sorted.
fn d11_routines(ws: &std::path::Path) -> Vec<String> {
    let args = AnalyzeArgs {
        workspace: ws.to_string_lossy().to_string(),
        min_severity: None,
        detector: Some(D11.to_string()),
        preset: None,
        scope: Scope::All,
        limit: None,
        format: OutputFormat::Json,
        sarif_version_override: None,
        fail_on: None,
        require_dependencies: false,
        baseline: None,
        update_baseline: false,
        disable_inline_suppression: false,
        group_by: None,
        deterministic: true,
        single_app: false,
        focus: None,
        with_evidence: false,
    };
    let (out, _, stderr, _) = run_analyze_with_exit(
        &args.read_inputs(),
        &args.read_request(),
        &args,
        "eng187-test",
    )
    .unwrap_or_else(|e| panic!("run_analyze failed: {e}"));
    assert!(stderr.is_empty(), "no warning expected: {stderr:?}");
    let json: serde_json::Value = serde_json::from_str(&out).expect("analyze JSON");
    let mut names: Vec<String> = json["payload"]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|f| f["detector"] == D11)
        .map(|f| {
            f["primaryLocation"]["routineName"]
                .as_str()
                .expect("routineName")
                .to_string()
        })
        .collect();
    names.sort();
    names
}

#[test]
fn a_dependency_call_with_no_edge_keeps_d11_silent() {
    let t = workspace();
    assert_eq!(
        d11_routines(t.path()),
        vec!["Control".to_string(), "WsNoLoad".to_string()],
        "NoEdge (dependency, call with no edge) must stay silent; Control and WsNoLoad report"
    );
}
