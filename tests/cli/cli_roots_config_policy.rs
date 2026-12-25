//! ENG-1094: `alsem policy check` applies `roots.config.json`. A codeunit procedure published as a web
//! service is an exposed root only there, so without the file no `web-service-exposed` rule can match.

use std::process::Command;

const CODE: &str = r#"codeunit 50100 "Exposed"
{
    procedure Ask()
    begin
        if Confirm('Sure?') then;
    end;

    procedure Dispatch(Id: Integer)
    var
        S: Record "Dispatch Setup";
    begin
        S.Get(Id);
        Codeunit.Run(S."Codeunit Id");
    end;

    procedure Store()
    begin
        IsolatedStorage.Set('key', 'value', DataScope::Module);
    end;

    procedure Post()
    var
        E: Record "Sales Ledger Entry";
    begin
        E.Insert();
    end;

    procedure Quiet()
    begin
        if Confirm('Not exposed') then;
    end;
}
table 50101 "Dispatch Setup"
{
    fields { field(1; "No."; Integer) { } field(2; "Codeunit Id"; Integer) { } }
}
table 50102 "Sales Ledger Entry"
{
    fields { field(1; "Entry No."; Integer) { } }
}
"#;

const APP: &str = "10940000-0000-4000-8000-00000000abcd";

fn check(ws: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["policy", "check"])
        .arg(ws)
        .args(["--format", "json", "--deterministic"])
        .args(args)
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem")
}

/// `(rule, routine)` of every finding of `policy check`.
fn findings(ws: &std::path::Path) -> Vec<(String, String)> {
    let out = check(ws, &[]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{err}");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
    let mut got: Vec<(String, String)> = v["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| {
            let line = f["primaryLocation"]["range"]["startLine"].as_u64().unwrap() as usize;
            let head = CODE.lines().nth(line - 1).unwrap_or_default().trim();
            (
                f["detector"].as_str().unwrap_or("?").to_string(),
                head.to_string(),
            )
        })
        .collect();
    got.sort();
    got
}

fn project(ws: &std::path::Path) {
    let app = format!(
        r#"{{"id": "{APP}", "name": "T1094", "publisher": "probe", "version": "1.0.0.0",
            "runtime": "13.0", "idRanges": [{{"from": 50100, "to": 50149}}]}}"#
    );
    std::fs::write(ws.join("app.json"), app).unwrap();
    std::fs::write(ws.join("Code.al"), CODE).unwrap();
}

#[test]
fn policy_check_applies_the_roots_config_overlay() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path();
    project(ws);
    assert_eq!(findings(ws), [], "without the file nothing is exposed");

    let roots: Vec<_> = ["Ask", "Dispatch", "Store", "Post"]
        .iter()
        .map(|name| {
            serde_json::json!({
                "id": name,
                "target": {"objectId": format!("{APP}/Codeunit/50100"), "routineName": name},
                "kinds": ["web-service-exposed"],
            })
        })
        .collect();
    let config = serde_json::json!({"version": 1, "roots": roots});
    std::fs::write(ws.join("roots.config.json"), config.to_string()).unwrap();
    let want = [
        ("policy-api-no-interactive-ui", "procedure Ask()"),
        (
            "policy-api-no-user-dynamic-dispatch",
            "procedure Dispatch(Id: Integer)",
        ),
        (
            "policy-exposed-root-no-direct-ledger-write",
            "procedure Post()",
        ),
        (
            "policy-exposed-root-no-isolated-storage-write",
            "procedure Store()",
        ),
    ];
    let want = want.map(|(rule, head)| (rule.to_string(), head.to_string()));
    assert_eq!(
        findings(ws),
        want,
        "one per exposed procedure, none for `Quiet`"
    );

    // A second entry for the same routine takes nothing away, in either order.
    let entry = |id: &str, kind: &str| {
        serde_json::json!({
            "id": id,
            "target": {"objectId": format!("{APP}/Codeunit/50100"), "routineName": "Ask"},
            "kinds": [kind],
        })
    };
    let web = entry("web", "web-service-exposed");
    let job = entry("job", "job-queue-entrypoint");
    for roots in [[&web, &job], [&job, &web]] {
        let config = serde_json::json!({"version": 1, "roots": roots});
        std::fs::write(ws.join("roots.config.json"), config.to_string()).unwrap();
        assert_eq!(findings(ws), want[..1], "{config}");
    }
}

/// A file that can't be used at all stops the check, as a broken policy file does. It used to count
/// as no file.
#[test]
fn a_roots_config_that_cannot_be_used_stops_policy_check() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path();
    project(ws);
    let file = ws.join("roots.config.json");
    for (text, why) in [
        ("{ not json", "not valid JSON"),
        ("", "not valid JSON"),
        ("[]", "not a JSON object"),
        (r#"{"version": 2, "roots": []}"#, "\"version\" is not 1"),
        (r#"{"roots": []}"#, "\"version\" is not 1"),
        (r#"{"version": 1}"#, "no \"roots\" list"),
        (r#"{"version": 1, "roots": {}}"#, "no \"roots\" list"),
    ] {
        std::fs::write(&file, text).unwrap();
        stops(ws, why);
    }
    assert_eq!(
        check(ws, &["--no-policy"]).status.code(),
        Some(0),
        "no rule runs, so nothing reads the file"
    );
    // A folder of that name can't be read as a file.
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    stops(ws, "can't be read");
    std::fs::remove_dir(&file).unwrap();
    std::fs::write(&file, r#"{"version": 1, "roots": []}"#).unwrap();
    assert_eq!(findings(ws), [], "an empty list is a valid file");
}

fn stops(ws: &std::path::Path, why: &str) {
    let out = check(ws, &[]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{why}: {err}");
    assert!(out.stdout.is_empty(), "{why}: no result to read as clean");
    let want = format!("roots.config.json error: {why}");
    assert!(err.contains(&want), "want {want}: {err}");
}

const SOURCE_DEP: &str = "11080000-0000-4000-8000-000000000001";
const SYMBOL_DEP: &str = "11080000-0000-4000-8000-000000000002";
/// No AL source, but the C# of a runtime package, from which the engine writes AL that leaves things out.
const RUNTIME_DEP: &str = "11080000-0000-4000-8000-000000000003";
const RUNTIME_CS: &str = r#"
public sealed class Codeunit50602 : NavCodeunit
{
    [NavName("Listed")]
    [MethodId(1175451114)]
    public async ValueTask Listed()
    {
        ALMethodScope<(bool γfiller)> γscope = default;
        try
        {
            γscope = new ALMethodScope<(bool γfiller)>(this, "Listed", MethodScopeFlags.None, 1175451114);
            {
                γscope.StmtHit(0);
                ALDatabase.ALCommit();
            }
        }
        finally
        {
            ALMethodScope.ALFinally(γscope);
        }
    }
}
"#;

/// [`project`] with a dependency that has source (one overload of `Post` is called), one with symbols
/// only and one runtime package, a procedure with two overloads, and an interface.
fn project_with_dependencies(ws: &std::path::Path) {
    project(ws);
    let more =
        "codeunit 50103 More { procedure Two() begin end; procedure Two(I: Integer) begin end;
        procedure Call() var D: Codeunit SourceDep; begin D.Post(); end; }
        interface IThing { procedure Do(); }
        controladdin Box { Scripts = 'x.js'; procedure Show(); event Ready(); }";
    std::fs::write(ws.join("More.al"), more).unwrap();
    let dep = |id: &str, name: &str| serde_json::json!({"id": id, "name": name, "publisher": "probe", "version": "1.0.0.0"});
    let app = serde_json::json!({
        "id": APP, "name": "T1094", "publisher": "probe", "version": "1.0.0.0", "runtime": "13.0",
        "idRanges": [{"from": 50100, "to": 50149}],
        "dependencies": [dep(SOURCE_DEP, "SourceDep"), dep(SYMBOL_DEP, "SymbolDep"), dep(RUNTIME_DEP, "RuntimeDep")],
    });
    std::fs::write(ws.join("app.json"), app.to_string()).unwrap();
    let symbols = |id: &str, name: &str, number: u32| {
        serde_json::json!({
            "AppId": id, "Name": name, "Publisher": "probe", "Version": "1.0.0.0",
            "Codeunits": [{"Id": number, "Name": name, "Methods": [{"Id": 1175451114, "Name": "Listed", "Parameters": []}]}],
        })
        .to_string()
    };
    let al = "codeunit 50600 SourceDep { procedure Listed() begin end; local procedure Hidden() begin end;
        procedure Post() begin end; procedure Post(I: Integer) begin end; }";
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_SourceDep_1.0.0.0.app"),
        SOURCE_DEP,
        "SourceDep",
        "1.0.0.0",
        &symbols(SOURCE_DEP, "SourceDep", 50600),
        &[("src/SourceDep.Codeunit.al", al)],
        "",
    );
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_RuntimeDep_1.0.0.0.app"),
        RUNTIME_DEP,
        "RuntimeDep",
        "1.0.0.0",
        &symbols(RUNTIME_DEP, "RuntimeDep", 50602),
        &[("bin/COD50602.cs", RUNTIME_CS)],
        "",
    );
    crate::symbol_app::write_symbol_app(
        &ws.join(".alpackages/probe_SymbolDep_1.0.0.0.app"),
        SYMBOL_DEP,
        "SymbolDep",
        "1.0.0.0",
        &symbols(SYMBOL_DEP, "SymbolDep", 50601),
    );
}

/// ENG-1109: a runtime package's `[Test]` procedure is a test, so an entry that says so is right. The
/// package is made up here: only a BC server makes a real one.
#[test]
fn a_runtime_packages_test_is_a_test() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path();
    project_with_dependencies(ws);
    let more = "codeunit 50104 Runs { procedure All() var D: Codeunit RuntimeDep; begin D.Listed(); end; }";
    std::fs::write(ws.join("Runs.al"), more).unwrap();
    let symbols = serde_json::json!({
        "AppId": RUNTIME_DEP, "Name": "RuntimeDep", "Publisher": "probe", "Version": "1.0.0.0",
        "Codeunits": [{"Id": 50602, "Name": "RuntimeDep", "Properties": [{"Name": "Subtype", "Value": "Test"}],
            "Methods": [{"Id": 1175451114, "Name": "Listed", "Parameters": [], "Attributes": [{"Name": "Test"}]}]}],
    });
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_RuntimeDep_1.0.0.0.app"),
        RUNTIME_DEP,
        "RuntimeDep",
        "1.0.0.0",
        &symbols.to_string(),
        &[("bin/COD50602.cs", RUNTIME_CS)],
        "",
    );
    for (kind, want) in [
        ("test-procedure", None),
        (
            "event-subscriber",
            Some("does not show event-subscriber; al-sem sees it as test-procedure"),
        ),
    ] {
        let config = serde_json::json!({"version": 1, "roots": [{"id": "x", "kinds": [kind],
            "target": {"objectId": format!("{RUNTIME_DEP}/Codeunit/50602"), "routineName": "Listed"}}]});
        std::fs::write(ws.join("roots.config.json"), config.to_string()).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args(["analyze", ws.to_str().unwrap(), "--format", "json"])
            .env("RUST_LOG", "off")
            // Its own text cache, so that the AL is written by this build.
            .env("XDG_CACHE_HOME", ws.join("cache"))
            .output()
            .unwrap();
        let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let said: Vec<&str> = doc["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|d| d["message"].as_str())
            .filter(|m| m.contains("[roots-config/"))
            .collect();
        assert_eq!(said.len(), usize::from(want.is_some()), "{kind}: {said:?}");
        assert!(
            said.iter().all(|m| m.contains(want.unwrap())),
            "{kind}: {said:?}"
        );
    }
}

/// ENG-1108: every entry that is not used is named, with the reason. `policy check` stops on a wrong
/// one, and only there; every other command keeps its exit code.
#[test]
fn an_entry_that_is_not_used_is_named() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path();
    project_with_dependencies(ws);
    let on =
        |object: &str, name: &str| serde_json::json!({"objectId": object, "routineName": name});
    let own = |name: &str| on(&format!("{APP}/Codeunit/50100"), name);
    let source = |name: &str| on(&format!("{SOURCE_DEP}/Codeunit/50600"), name);
    let symbol = |name: &str| on(&format!("{SYMBOL_DEP}/Codeunit/50601"), name);
    let id = |guid: &str| {
        let scope = al_sem::engine::ids::routine_app_scope(guid);
        serde_json::json!({"routineId": format!("{scope}/{}", "0".repeat(64))})
    };
    let nowhere = "11080000-0000-4000-8000-00000000000f";
    let web = "web-service-exposed";
    let w = ws.to_str().unwrap();
    let commands: [&[&str]; 10] = [
        &["analyze", w, "--format", "json"],
        &["analyze", w, "--format", "json", "--single-app"],
        &["analyze", w, "--format", "sarif"],
        &["analyze", w, "--group-by", "detector"],
        &["events", "fanout", w, "--format", "json", "--strict"],
        &["impact", w, "--format", "json", "--routine", "Exposed::Ask"],
        &["digest", w, "--format", "json", "--routine", "Exposed::Ask"],
        &["fingerprint", w],
        &["prove", w, "Exposed::Ask", "may-commit"],
        &["diff", w, w],
    ];
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args(args)
            .env("RUST_LOG", "off")
            .output()
            .expect("spawn alsem");
        let text = [out.stdout, out.stderr].map(|b| String::from_utf8_lossy(&b).into_owned());
        (out.status.code(), text.concat())
    };
    let write = |target: &serde_json::Value, kind: &str| {
        let entry = serde_json::json!({"id": "x", "target": target, "kinds": [kind]});
        let config = serde_json::json!({"version": 1, "roots": [entry]});
        std::fs::write(ws.join("roots.config.json"), config.to_string()).unwrap();
    };
    let mark = "[roots-config/not-used]";
    // The guid's case doesn't matter.
    for guid in [APP.to_string(), APP.to_uppercase()] {
        write(&on(&format!("{guid}/Codeunit/50100"), "Ask"), web);
        let out = check(ws, &[]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "{guid}: {err}");
        assert!(!err.contains(mark), "{guid}: {err}");
    }
    let before = commands.map(|c| run(c).0);

    // (the entry, its kind, does `policy check` stop, severity, the reason)
    let rows = [
        (
            own("Askk"),
            web,
            true,
            "warning",
            "there is no routine Askk of",
        ),
        (
            on(&format!("{APP}/Codeunit/50199"), "Ask"),
            web,
            true,
            "warning",
            "there is no routine Ask of",
        ),
        (
            on(&format!("{APP}/Table/50100"), "Ask"),
            web,
            true,
            "warning",
            "there is no routine Ask of",
        ),
        (
            own("Listed"),
            web,
            true,
            "warning",
            "there is no routine Listed of",
        ),
        (
            on(&format!("{APP}/Codeunit/50600"), "Listed"),
            web,
            true,
            "warning",
            "there is no routine Listed of",
        ),
        (
            source("Post"),
            web,
            false,
            "warning",
            "never reaches 1 of them",
        ),
        (
            on(&format!("{RUNTIME_DEP}/Codeunit/50602"), "Listed"),
            web,
            false,
            "info",
            "is not in the code analysed here, so",
        ),
        (
            on(&format!("{RUNTIME_DEP}/Report/50603"), "OnAfterGetRecord"),
            web,
            false,
            "warning",
            "has no source here",
        ),
        (
            on(&format!("{APP}/Interface/@ithing"), "Do"),
            web,
            false,
            "warning",
            "has no code",
        ),
        (
            on(&format!("{APP}/ControlAddIn/@box"), "Show"),
            web,
            false,
            "warning",
            "has no code",
        ),
        (
            on(&format!("{APP}/ControlAddIn/@box"), "Ready"),
            web,
            false,
            "warning",
            "al-sem does not read the events of a control add-in",
        ),
        (
            on(&format!("{APP}/ControlAddIn/@boxx"), "Ready"),
            web,
            true,
            "warning",
            "there is no routine",
        ),
        (own("Ask"), "web-service", true, "warning", "unknown kind"),
        (
            serde_json::json!({"routineName": "Ask"}),
            web,
            true,
            "warning",
            "needs a",
        ),
        (
            on("Codeunit 50100", "Ask"),
            web,
            true,
            "warning",
            "is no object id",
        ),
        (
            serde_json::json!({"routineId": "Ask"}),
            web,
            true,
            "warning",
            "is no routine id",
        ),
        (id(APP), web, true, "warning", "there is no routine"),
        (
            source("Lissted"),
            web,
            true,
            "warning",
            "there is no routine Lissted of",
        ),
        (
            source("Listed"),
            web,
            false,
            "info",
            "is not in the code analysed here, so",
        ),
        (
            source("Hidden"),
            web,
            false,
            "info",
            "is not in the code analysed here, so",
        ),
        (
            id(SOURCE_DEP),
            web,
            false,
            "warning",
            "to learn whether it exists",
        ),
        (symbol("Listed"), web, false, "", ""),
        (symbol("OnRun"), web, false, "warning", "OnRun of"),
        (
            on(&format!("{nowhere}/Codeunit/50100"), "Ask"),
            web,
            false,
            "warning",
            "is not loaded",
        ),
        (id(nowhere), web, false, "warning", "is not loaded"),
        (
            on(&format!("{APP}/Codeunit/50103"), "Two"),
            web,
            false,
            "warning",
            "2 routines are Two of",
        ),
    ];
    for (target, kind, stops_check, severity, why) in rows {
        write(&target, kind);
        let out = check(ws, &[]);
        let err = String::from_utf8_lossy(&out.stderr);
        let line = err
            .lines()
            .find(|l| l.contains("roots.config.json error") || l.contains(mark));
        if stops_check {
            assert_eq!(out.status.code(), Some(1), "{target}: {err}");
            assert!(
                out.stdout.is_empty(),
                "{target}: no result to read as clean"
            );
            let line = line.unwrap_or_default();
            assert!(
                line.contains("roots.config.json error: entry \"x\"") && line.contains(why),
                "{target}: {err}"
            );
        } else {
            assert_eq!(out.status.code(), Some(0), "{target}: {err}");
            let want = (!why.is_empty()).then(|| format!("{severity}: {mark}"));
            assert_eq!(line.is_some(), want.is_some(), "{target}: {err}");
            if let (Some(line), Some(want)) = (line, want) {
                assert!(
                    line.starts_with(&want) && line.contains(why),
                    "{target}: {err}"
                );
            }
        }
        if why.is_empty() {
            continue;
        }
        let single = check(ws, &["--single-app"]).status.code();
        assert_eq!(single, out.status.code(), "--single-app {target}");
        // The single-app model has no dependency routine, so its reason can be another one.
        let single_app =
            |c: &[&str]| c.contains(&"--single-app") || ["fingerprint", "diff"].contains(&c[0]);
        for (c, code) in commands.iter().zip(before) {
            let (got, text) = run(c);
            assert_eq!(got, code, "{c:?} {target}: {text}");
            assert!(
                text.contains(mark) && (text.contains(why) || single_app(c)),
                "{c:?} {target}: {text}"
            );
        }
    }
    // With a syntax error in the app the routine may be in what was lost.
    write(&own("Lost"), web);
    // The message names the first such file by path, whatever the order they were written in.
    let broken = [
        ("Broken2.al", "Broken2.al"),
        ("Broken1.al", "Broken1.al (and 1 more file)"),
        ("Broken3.al", "Broken1.al (and 2 more files)"),
    ];
    for (n, (file, named)) in broken.iter().enumerate() {
        let al = format!(
            "codeunit {} Broken{n} {{ procedure Lost() begin if if; end; ",
            50110 + n
        );
        std::fs::write(ws.join(file), al).unwrap();
        let out = check(ws, &[]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "{err}");
        let want = format!("was found, but it may be in a file with a syntax error: {named}\n");
        assert!(err.contains(&want), "want {want}: {err}");
    }
    for (file, _) in broken {
        std::fs::remove_file(ws.join(file)).unwrap();
    }

    // A part of an entry that is ignored: named, and the entry counts.
    let both = serde_json::json!({"routineId": id(APP)["routineId"], "routineName": "Ask"});
    let whole =
        serde_json::json!({"objectId": format!("{APP}/Codeunit/50100"), "routineName": "Ask"});
    for (target, reachable, code, why) in [
        (
            both,
            serde_json::json!(true),
            1,
            "only the \"routineId\" counts",
        ),
        (whole, serde_json::json!("yes"), 0, "neither true nor false"),
    ] {
        let entry = serde_json::json!({"id": "x", "target": target, "kinds": [web], "externallyReachable": reachable});
        let config = serde_json::json!({"version": 1, "roots": [entry]});
        std::fs::write(ws.join("roots.config.json"), config.to_string()).unwrap();
        let out = check(ws, &[]);
        assert_eq!(out.status.code(), Some(code), "{config}");
        let out = check(ws, &["--no-policy"]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "{config}: {err}");
        assert!(err.contains(why), "{config}: {err}");
    }

    // The overload message says which one counts and how to name the other.
    write(&on(&format!("{APP}/Codeunit/50103"), "Two"), web);
    let out = check(ws, &[]);
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    let (_, rest) = err.split_once("Name another by its").expect(&err);
    let other = rest.split('"').find(|p| p.len() == 81).expect(&err);
    write(&serde_json::json!({"routineId": other}), web);
    let out = check(ws, &[]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{err}");
    assert!(!err.contains(mark), "the id from the message works: {err}");
}
