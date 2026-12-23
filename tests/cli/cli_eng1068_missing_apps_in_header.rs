//! ENG-1068: the header's `limits:` names the declared apps that are not loaded, in the text and
//! in `result.scope.limits`, for every command that prints the header. It said `limits: none`.

use std::path::Path;
use std::process::Command;

use crate::symbol_app::write_symbol_app;

const SRC: &str = r#"table 50100 "L" { fields { field(1; Id; Integer) { } } }
codeunit 50100 "C" { procedure Root() var L: Record "L"; begin L.Insert(); end; }
"#;
const TEST_SRC: &str = r#"codeunit 50200 "T"
{
    Subtype = Test;
    [Test] procedure Calls() var C: Codeunit "C"; begin C.Root(); end; }
"#;
const APP: &str = "10681068-0000-4000-8000-0000000000a0";
const NO_SYMBOLS: &str = r#"{"RuntimeVersion":"13.0"}"#;

/// An app that declares apps of these names, with these further keys in its app.json.
fn app(dir: &Path, id: &str, source: &str, names: &[&str], extra: serde_json::Value) {
    let deps: Vec<_> = names
        .iter()
        .map(|n| {
            serde_json::json!({"id": id_of(n), "name": n, "publisher": "t", "version": "1.0.0.0"})
        })
        .collect();
    let mut app = serde_json::json!({"id": id, "name": "W", "publisher": "t",
        "version": "1.0.0.0", "runtime": "15.0", "dependencies": deps});
    app.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("app.json"), app.to_string()).unwrap();
    std::fs::write(dir.join("src/a.al"), source).unwrap();
}

fn workspace(ws: &Path, names: &[&str]) {
    app(ws, APP, SRC, names, serde_json::json!({}));
}

/// One id per first letter of a name.
fn id_of(name: &str) -> String {
    match name {
        "W" => APP.to_string(),
        _ => format!(
            "10681068-0000-4000-8000-0000000000{:02x}",
            name.as_bytes()[0]
        ),
    }
}

fn package(ws: &Path, name: &str, xml_name: &str, symbols: &str) {
    let path = ws.join(format!(".alpackages/{}.app", id_of(name)));
    write_symbol_app(&path, &id_of(name), xml_name, "1.0.0.0", symbols);
}

fn alsem(ws: &Path, command: &str, args: &[&str]) -> String {
    let (command, sub) = command.split_once(' ').unwrap_or((command, ""));
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg(command)
        .args((!sub.is_empty()).then_some(sub))
        .arg(ws)
        .args(args)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{command} {sub}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// `limits` in the text's header line and in the JSON, for one command.
fn limits(ws: &Path, command: &str, args: &[&str]) -> (String, serde_json::Value) {
    let text = alsem(ws, command, &[args, &["--format", "human"]].concat());
    let line = text.lines().nth(2).unwrap_or_default();
    let (_, l) = line
        .split_once(" · limits: ")
        .unwrap_or_else(|| panic!("{command}: {text}"));
    let l = l.split(" · scope: ").next().unwrap().to_string();
    let json = alsem(ws, command, &[args, &["--format", "json"]].concat());
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    let found = ["/payload/result/scope/limits", "/result/scope/limits"]
        .iter()
        .find_map(|p| v.pointer(p))
        .unwrap_or_else(|| panic!("{command}: no scope.limits in {json}"));
    (l, found.clone())
}

/// `prove`'s limits, the same in the text and the JSON.
fn proved(ws: &Path) -> String {
    let (text, json) = limits(ws, "prove", &["C::Root", "may-commit"]);
    let want: &[&str] = if text == "none" { &[] } else { &[&text] };
    assert_eq!(json, serde_json::json!(want));
    text
}

#[test]
fn every_header_names_the_apps_that_are_not_loaded() {
    let dir = tempfile::tempdir().unwrap();
    let ws = &dir.path().join("App");
    // A name with quotes and a semicolon stays one entry.
    workspace(ws, &["Lib \"A\"; B", "Zed"]);
    package(ws, "Lib \"A\"; B", "Lib &quot;A&quot;; B", "{");
    let want = r#"2 apps not loaded: "Lib \"A\"; B" (could not be read), "Zed" (not found)"#;
    let root: &[&str] = &["--routine", "C::Root"];
    for (command, args) in [
        ("prove", &["C::Root", "may-commit"][..]),
        ("prove", &["C::Root", "callers-have-pending-writes"]),
        ("explain", root),
        ("digest", root),
        ("query effects", root),
        ("query touches", &["--table", "L"]),
        ("impact", root),
        ("tests", root),
    ] {
        let (text, json) = limits(ws, command, args);
        assert!(text.starts_with(want), "{command} {args:?}: {text}");
        assert_eq!(json[0], want, "{command} {args:?}");
        if args.contains(&"callers-have-pending-writes") {
            continue; // Refuses `--single-app`.
        }
        // By choice, not a limit: the header says `[single-app]`.
        let (text, json) = limits(ws, command, &[args, &["--single-app"]].concat());
        assert!(!text.contains("not loaded: "), "{command} {args:?}: {text}");
        assert!(
            !json.to_string().contains("not loaded: "),
            "{command}: {json}"
        );
    }
    let text = alsem(ws, "prove", &["C::Root", "may-commit", "--format", "human"]);
    assert!(text.contains("dependencies: 0 apps"), "{text}");
    for command in ["query effects", "digest"] {
        let json = alsem(ws, command, &[root, &["--format", "json"]].concat());
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let count = ["/dependencyCount", "/payload/dependencyCount"]
            .iter()
            .find_map(|p| v.pointer(p));
        assert_eq!(count, Some(&serde_json::json!(0)), "{command}: {json}");
    }
}

#[test]
fn the_limit_folds_after_three_apps_and_is_absent_without_one() {
    let dir = tempfile::tempdir().unwrap();
    let ask = |names: &[&str]| {
        workspace(dir.path(), names);
        proved(dir.path())
    };
    assert_eq!(
        ask(&["A", "B", "C", "D", "E"]),
        r#"5 apps not loaded: "A" (not found), "B" (not found), "C" (not found) and 2 more"#
    );
    assert_eq!(ask(&["A"]), r#"1 app not loaded: "A" (not found)"#);
    assert_eq!(ask(&[]), "none");
}

#[test]
fn the_reason_says_what_is_known() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path();
    // The platform's own app, which only the `platform` field asks for.
    app(
        ws,
        APP,
        SRC,
        &[],
        serde_json::json!({"platform": "23.0.0.0"}),
    );
    assert_eq!(proved(ws), r#"1 app not loaded: "System" (not found)"#);
    // A package that cannot be opened may be any app.
    workspace(ws, &["A"]);
    std::fs::create_dir_all(ws.join(".alpackages")).unwrap();
    std::fs::write(ws.join(".alpackages/broken.app"), "no zip").unwrap();
    assert_eq!(
        proved(ws),
        r#"1 app not loaded: "A" (not found, but 1 package could not be read)"#
    );
    // The export's schema is bc-dev-mcp's to read too: no new key there.
    let graph = alsem(ws, "graph", &[]);
    let meta: serde_json::Value = serde_json::from_str(graph.lines().next().unwrap()).unwrap();
    assert_eq!(meta["v"]["apps"][0]["source"], "missing", "{meta}");
    assert!(meta["v"]["apps"][0].get("reason").is_none(), "{meta}");
    std::fs::remove_file(ws.join(".alpackages/broken.app")).unwrap();
    // The loader takes this one, the symbol reader does not: the app looks empty.
    package(ws, "A", "A", r#"{"RuntimeVersion":"13.0","Junk":1e400}"#);
    assert_eq!(
        proved(ws),
        r#"1 app not loaded: "A" (its symbols could not be read)"#
    );
    package(ws, "A", "A", NO_SYMBOLS);
    assert_eq!(proved(ws), "none");
}

/// `tests` names what the production app lacks, what a test app lacks, and no loaded app: it took
/// an app without code (Microsoft's "Application") for a missing one.
#[test]
fn tests_names_the_apps_of_both_programs() {
    let dir = tempfile::tempdir().unwrap();
    // The search for test apps starts at the git top level.
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    let (ws, tests) = (&dir.path().join("App"), &dir.path().join("Test"));
    app(
        ws,
        APP,
        SRC,
        &["Zed"],
        serde_json::json!({"platform": "23.0.0.0"}),
    );
    let id = "10681068-0000-4000-8000-0000000000a1";
    app(
        tests,
        id,
        TEST_SRC,
        &["W", "Umbrella", "Gone"],
        serde_json::json!({}),
    );
    package(tests, "Umbrella", "Umbrella", NO_SYMBOLS);
    let args = ["--routine", "C::Root"];
    let (text, json) = limits(ws, "tests", &args);
    let want = r#"3 apps not loaded: "System" (not found), "Zed" (not found), "Gone" (not found)"#;
    assert_eq!(text, want);
    assert_eq!(json, serde_json::json!([want]));
    let json = alsem(ws, "tests", &[&args[..], &["--format", "json"]].concat());
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    let next = v["next"].as_str().unwrap_or_default();
    assert!(
        next.starts_with("missing test-library symbols: 1 app (Gone) "),
        "{json}"
    );
    // The test app's program is cross-app here too, but the header says `[single-app]`.
    let (text, json) = limits(ws, "tests", &["--routine", "C::Root", "--single-app"]);
    assert!(!text.contains("not loaded: "), "{text}");
    assert!(!json.to_string().contains("not loaded: "), "{json}");
}
