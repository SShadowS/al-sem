//! ENG-1271: two apps each have test codeunit 53680 "Cooper Tests" with the same twelve tests, and one test app
//! needs both. The two tests of each name tie in all that ranks them, so the answer must order them by something
//! else than the hash map they come from.

use std::path::Path;

use serde_json::{Value, json};

const NAMES: [&str; 5] = ["", "Cooperage", "East", "West", "Yard Tests"];
const PAIRS: usize = 12;

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn reference(i: usize) -> Value {
    json!({"id": format!("12710000-0000-4000-8000-00000000000{i}"), "name": NAMES[i], "publisher": "t",
           "version": "1.0.0.0"})
}

/// App `i` in `dir`; it needs `deps`, given with source.
fn app(root: &Path, dir: &str, i: usize, deps: &[(usize, &str)], al: &str) {
    let mut manifest = reference(i);
    manifest["runtime"] = json!("15.0");
    manifest["platform"] = json!("27.0.0.0");
    manifest["dependencies"] = deps.iter().map(|&(d, _)| reference(d)).collect();
    let sources: Vec<String> = deps.iter().map(|(_, d)| format!("../{d}")).collect();
    write(&root.join(dir).join("app.json"), &manifest.to_string());
    if !sources.is_empty() {
        write(
            &root.join(dir).join("al-sem.dependencies.json"),
            &json!({ "sources": sources }).to_string(),
        );
    }
    write(&root.join(dir).join("src/a.al"), al);
}

fn test_codeunit(number: u32, name: &str, tests: usize) -> String {
    let tests: String = (0..tests)
        .map(|k| {
            format!(
                "    [Test]\n    procedure T{k:02}()\n    var C: Codeunit \"Cooper\";\n    begin\n        C.Hoop();\n    end;\n"
            )
        })
        .collect();
    format!("codeunit {number} \"{name}\"\n{{\n    Subtype = Test;\n{tests}}}\n")
}

/// The answer's bytes, and the stable ids of the tests in it. `args`: the command, then its own options.
fn ask(root: &Path, args: &[&str]) -> (Vec<u8>, Vec<String>) {
    let out = crate::clean_env::command(env!("CARGO_BIN_EXE_alsem"))
        .current_dir(root)
        .args([args[0], "ws", "--routine", "Cooper::Hoop"])
        .args(["--test-app", "yard", "--format", "json"])
        .args(&args[1..])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    let tests = v.get("tests").unwrap_or(&v);
    let ids = (tests["runFirst"].as_array().unwrap().iter())
        .map(|t| t["stableId"].as_str().unwrap().to_string())
        .collect();
    (out.stdout, ids)
}

#[test]
fn tests_that_tie_in_all_that_ranks_them_keep_one_order() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    app(
        root,
        "ws",
        1,
        &[],
        "codeunit 53690 \"Cooper\"\n{\n    procedure Hoop() begin end;\n}\n",
    );
    let twin = test_codeunit(53680, "Cooper Tests", PAIRS);
    app(root, "east", 2, &[(1, "ws")], &twin);
    app(root, "west", 3, &[(1, "ws")], &twin);
    let own = test_codeunit(53681, "Yard Tests", 1);
    app(
        root,
        "yard",
        4,
        &[(1, "ws"), (2, "east"), (3, "west")],
        &own,
    );

    let all = ["tests", "--tier", "all"];
    for args in [&all[..], &["impact"]] {
        let (_, ids) = ask(root, args);
        // The app of each twin, in the answer's order.
        let app_of = |i: usize| format!("12710000-0000-4000-8000-00000000000{i}:");
        let apps: Vec<bool> = (ids.iter())
            .filter(|id| !id.starts_with(&app_of(4)))
            .map(|id| id.starts_with(&app_of(2)))
            .collect();
        assert_eq!(apps.len(), 2 * PAIRS, "{args:?}: {ids:?}");
        for pair in apps.chunks(2) {
            assert_ne!(
                pair[0], pair[1],
                "{args:?}: a pair stands together: {ids:?}"
            );
            assert_eq!(
                pair[0], apps[0],
                "{args:?}: each pair has the same app first: {ids:?}"
            );
        }
    }
    assert_eq!(ask(root, &all).0, ask(root, &all).0);

    // With a limit, the order also decides which of the two is named.
    let few = ["tests", "--tier", "all", "--max-tests", "7"];
    assert_eq!(ask(root, &few).0, ask(root, &few).0);
}
