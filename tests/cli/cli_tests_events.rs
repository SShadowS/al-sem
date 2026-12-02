//! ENG-255 `alsem tests --events` through the SHIPPED binary (design
//! `/work/.al-sem/engine-notes/eng255/design.md` §8): per workspace event publisher, which tests
//! reach a raise of it through product code, the labels and the statuses.
//!
//! Fixture: `tests/fixtures/test-universe-events` (its README has the shapes). Each test copies a
//! chosen set of its folders into a temporary folder with a `.git` marker:
//! - copy A = `Prod`, `Dep`, `ProdTest`, `ProdTest2` (named hubs only, no `h:any`);
//! - copy B = `Prod`, `Dep`, `ProdTest`, `ProdTest3`, plus a `ProdTest3` file with a recovered
//!   parse error written here (its routines call `h:any`);
//! - guard 30's production app with a recovered parse error, written here.
//!
//! Expected labels and statuses are hand-stated from the fixture text. Guards 12, 13, 17, 20,
//! 21 and 27 are lib tests (`test_select::events`, `test_select::events_render`).
//!
//! Byte goldens: `tests/cli-output-goldens/tests/events.*`. Refresh:
//! `REGEN_TEMP_GOLDENS=1 cargo test --test cli cli_tests_events::`, then INSPECT the diff.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use serde_json::Value;

use crate::regen;

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/test-universe-events")
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let t = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &t);
        } else {
            std::fs::copy(e.path(), &t).unwrap();
        }
    }
}

/// The fixture's `folders` in a temporary repository (a `.git` marker).
fn repo(folders: &[&str]) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    for f in folders {
        copy_dir(&fixture().join(f), &t.path().join(f));
    }
    std::fs::create_dir(t.path().join(".git")).unwrap();
    t
}

const COPY_A: [&str; 4] = ["Prod", "Dep", "ProdTest", "ProdTest2"];
const COPY_B: [&str; 4] = ["Prod", "Dep", "ProdTest", "ProdTest3"];

/// Copy B's broken test file: every routine of a file with a recovered parse error calls
/// `h:any` (`parseRecovered`). `T8` also runs a codeunit by a variable (a named hub, three hops
/// to `TUE QRunner`'s `OnRun`; two by `h:any`); `T10` does nothing else.
const BROKEN_TESTS: &str = r#"codeunit 53142 "TUE Broken Tests"
{
    Subtype = Test;

    [Test]
    procedure T8()
    var
        Id: Integer;
    begin
        Codeunit.Run(Id);
    end;

    [Test]
    procedure T10()
    begin
    end;

    procedure Broken()
    var
        X: Integer;
    begin
        X := ;
    end;
}
"#;

/// `alsem tests --events <ws> <args>`: (stdout, exit).
fn events(ws: &Path, args: &[&str]) -> (String, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("tests")
        .arg(ws)
        .arg("--events")
        .args(args)
        .output()
        .expect("spawn alsem");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.trim().is_empty() || out.status.code() != Some(0),
        "stderr: {stderr}"
    );
    (
        String::from_utf8(out.stdout).expect("utf8"),
        out.status.code().unwrap_or(-1),
    )
}

fn json(ws: &Path, args: &[&str]) -> Value {
    let mut a = args.to_vec();
    a.extend(["--format", "json"]);
    let (out, code) = events(ws, &a);
    assert_eq!(code, 0, "{out}");
    serde_json::from_str(&out).expect("al-sem.tests-events JSON")
}

/// Copy A's JSON answer, computed once for every guard that reads it.
fn copy_a() -> &'static Value {
    static A: OnceLock<(tempfile::TempDir, Value)> = OnceLock::new();
    &A.get_or_init(|| {
        let t = repo(&COPY_A);
        let v = json(&t.path().join("Prod"), &[]);
        (t, v)
    })
    .1
}

/// Copy B's JSON answer, computed once.
fn copy_b() -> &'static Value {
    static B: OnceLock<(tempfile::TempDir, Value)> = OnceLock::new();
    &B.get_or_init(|| {
        let t = repo(&COPY_B);
        std::fs::write(t.path().join("ProdTest3/src/Broken.al"), BROKEN_TESTS).unwrap();
        let v = json(&t.path().join("Prod"), &[]);
        (t, v)
    })
    .1
}

fn publisher<'v>(v: &'v Value, event: &str) -> &'v Value {
    v["publishers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["event"] == event)
        .unwrap_or_else(|| panic!("no publisher {event}: {v:#}"))
}

/// The procedure name of a test display `Codeunit "X"::Name`.
fn proc(t: &Value) -> String {
    let d = t["test"].as_str().unwrap_or("");
    d.rsplit("::").next().unwrap_or(d).to_string()
}

/// The tests of `group` of publisher `event`, by procedure name.
fn group(v: &Value, event: &str, group: &str) -> Vec<String> {
    publisher(v, event)[group]
        .as_array()
        .unwrap_or_else(|| panic!("{event}.{group}: {:#}", publisher(v, event)))
        .iter()
        .map(proc)
        .collect()
}

/// The row of test `name` in `group` of publisher `event`.
fn row<'v>(v: &'v Value, event: &str, group: &str, name: &str) -> &'v Value {
    publisher(v, event)[group]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| proc(t) == name)
        .unwrap_or_else(|| panic!("{event}.{group}: no {name}: {:#}", publisher(v, event)))
}

fn status<'v>(v: &'v Value, event: &str) -> &'v str {
    publisher(v, event)["status"].as_str().unwrap()
}

const GROUPS: [&str; 5] = [
    "throughProduct",
    "throughProductConditional",
    "testCodeOnly",
    "testCodeOnlyConditional",
    "dependencyRaiseOnly",
];

/// The golden check: `text` with the temporary root spelled `<root>` and universe keys `<key>`.
fn golden(name: &str, text: &str, root: &Path) {
    let mut text = text.replace(&root.to_string_lossy().to_string(), "<root>");
    let mut from = 0;
    while let Some(i) = text[from..].find("\"tests:").map(|i| from + i + 7) {
        let hex = text[i..]
            .chars()
            .take_while(char::is_ascii_hexdigit)
            .count();
        if hex == 16 {
            text.replace_range(i..i + 16, "<key>");
        }
        from = i;
    }
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/cli-output-goldens/tests")
        .join(name);
    if regen::regen_mode() {
        regen::write_golden(&path, &text).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "golden {}: {e} (REGEN_TEMP_GOLDENS=1 mints it)",
            path.display()
        )
    });
    assert_eq!(text, want, "golden {name} moved");
}

/// Guard 1 (product raise vs test raise): `PostRaisesA` reaches `OnA` through `TUE Post.Post`;
/// `CallsOnADirect` raises it itself and is filed under `testCodeOnly` (`direct`).
/// Red proof: the `test-code` root's tests filed under `throughProduct` -> `CallsOnADirect` moves.
#[test]
fn g01_product_raise_and_test_raise_are_apart() {
    let v = copy_a();
    assert_eq!(status(v, "OnA"), "reached");
    assert_eq!(group(v, "OnA", "throughProduct"), vec!["PostRaisesA"]);
    assert_eq!(
        row(v, "OnA", "testCodeOnly", "CallsOnADirect")["direct"],
        true
    );
}

/// Guard 2 (a test helper counts): `HelperDoesD` -> test-app helper `DoD` -> product `RaiseD`.
/// Red proof: the step stops at test-app nodes that are not tests -> `HelperDoesD` disappears.
#[test]
fn g02_a_test_helper_on_the_path_counts() {
    let v = copy_a();
    let r = row(v, "OnD", "throughProduct", "HelperDoesD");
    assert_eq!(r["hops"], 2, "{r:#}");
}

/// Guard 3 (`direct`): `CallsOnBDirect` raises `OnB` itself; `HelperRaisesB` through a test
/// helper. Red proof: `direct` from reaching any test-code raiser -> `HelperRaisesB` reads true.
#[test]
fn g03_direct_is_the_test_itself() {
    let v = copy_a();
    assert_eq!(
        row(v, "OnB", "testCodeOnly", "CallsOnBDirect")["direct"],
        true
    );
    assert_eq!(
        row(v, "OnB", "testCodeOnly", "HelperRaisesB")["direct"],
        false
    );
    assert_eq!(status(v, "OnB"), "never-raised-in-product");
}

/// Guard 4 (re-entry): `RaisesE` raises `OnE`; product subscriber `OnEHandler` calls `PostE`,
/// which raises `OnE`; `PostsE` calls `PostE`. Only `PostsE` is through product code.
/// Red proofs: (a) the re-entry walk skipped -> `RaisesE` reads through product; (b) every test
/// of a re-entry root dropped -> `PostsE` disappears.
#[test]
fn g04_a_path_through_the_publisher_is_not_through_product() {
    let v = copy_a();
    assert_eq!(group(v, "OnE", "throughProduct"), vec!["PostsE"]);
    assert_eq!(row(v, "OnE", "testCodeOnly", "RaisesE")["direct"], true);
}

/// Guard 5 (product excludes `Subtype = Test`; a Normal helper is product): `OnH` is raised
/// only by a workspace test codeunit's helper; `OnH2` by the Normal `TUE Library`.
/// Red proofs: (a) the subtype filter dropped -> `OnH` reads `reached`; (b) a `Subtype = Normal`
/// codeunit treated as test code -> `OnH2` reads `never-raised-in-product`.
#[test]
fn g05_product_code_is_the_app_without_its_test_codeunits() {
    let v = copy_a();
    assert_eq!(status(v, "OnH"), "never-raised-in-product");
    assert_eq!(group(v, "OnH", "testCodeOnly"), vec!["WsCallsH"]);
    assert_eq!(status(v, "OnH2"), "reached");
    assert_eq!(group(v, "OnH2", "throughProduct"), vec!["CallsLibrary"]);
}

/// Guard 6 (inexact is conditional): `OnF` is raised only through an interface dispatch,
/// `OnF2` only by an ambiguous call (two `#if` declarations).
/// Red proof: `product-inexact` merged into `product-exact` -> `reached`.
#[test]
fn g06_an_inexact_raise_is_conditional() {
    let v = copy_a();
    assert_eq!(status(v, "OnF"), "reached-conditional");
    let r = row(v, "OnF", "throughProductConditional", "CallsF");
    assert_eq!(r["reason"], "inexact", "{r:#}");
    assert_eq!(r["resolution"], "interface-dispatch", "{r:#}");
    assert_eq!(status(v, "OnF2"), "reached-conditional");
    assert_eq!(
        row(v, "OnF2", "throughProductConditional", "CallsF2")["resolution"],
        "ambiguous-overload"
    );
}

/// Code review r1 P3-3: a test that calls an interface method with `OnF` among the
/// implementations (`TestCallsF`) only MAY raise it: `testCodeOnlyConditional`, reason
/// `inexact`, never "calls the publisher directly".
/// Red proof: interface sites read as exact in `raise_callers` -> `TestCallsF` is in
/// `testCodeOnly` with `direct: true`.
#[test]
fn g06b_a_test_calling_an_interface_may_raise_only() {
    let v = copy_a();
    let r = row(v, "OnF", "testCodeOnlyConditional", "TestCallsF");
    assert_eq!(r["reason"], "inexact", "{r:#}");
    assert_eq!(r["direct"], false, "{r:#}");
}

/// Guard 7 (a named open site is conditional): `RunsDynamic` (ProdTest2) runs a codeunit by a
/// variable; `TUE JRunner`'s `OnRun` raises `OnJ`.
/// Red proof: `onlyOpen` counted as `throughProduct` -> `OnJ` reads `reached`.
#[test]
fn g07_a_named_open_site_is_conditional() {
    let v = copy_a();
    assert_eq!(status(v, "OnJ"), "reached-conditional");
    assert_eq!(
        row(v, "OnJ", "throughProductConditional", "RunsDynamic")["reason"],
        "openSite"
    );
    assert!(
        !publisher(v, "OnJ")["openSites"]
            .as_array()
            .unwrap()
            .is_empty(),
        "the open site is named"
    );
}

/// Guard 8 (incomplete is not no): `OnG`'s raiser subscribes to `OnZ`, which no site raises
/// (a selection-relevant hidden channel in its cone); no test.
/// Red proof: `relevant_hidden` dropped -> `OnG` flagged `no-known-path`.
#[test]
fn g08_a_hidden_channel_is_incomplete_not_no() {
    let v = copy_a();
    assert_eq!(status(v, "OnG"), "analysis-incomplete");
    assert!(
        !publisher(v, "OnG")["reasons"]
            .as_array()
            .unwrap()
            .is_empty(),
        "the reason is listed"
    );
}

/// Guard 9 (the flag): `OnK` is raised in product, no test reaches it.
/// Red proof: never flagged -> `OnK` not flagged.
#[test]
fn g09_no_test_through_product_is_flagged() {
    let v = copy_a();
    assert_eq!(status(v, "OnK"), "no-known-path");
    assert!(v["summary"]["flagged"]["noKnownPath"].as_u64().unwrap() >= 1);
}

/// Guard 10 (never raised): `OnC` has no raise; `OnC2` is raised only by a test.
/// Red proof: publishers without raisers skipped -> `OnC` missing.
#[test]
fn g10_never_raised_in_product_is_a_row() {
    let v = copy_a();
    assert_eq!(status(v, "OnC"), "never-raised-in-product");
    assert_eq!(status(v, "OnC2"), "never-raised-in-product");
    assert_eq!(group(v, "OnC2", "testCodeOnly"), vec!["RaisesC2"]);
    assert!(
        v["summary"]["flagged"]["neverRaisedInProduct"]
            .as_u64()
            .unwrap()
            >= 2
    );
}

/// Guard 11 (no scope): the production app alone, without its workspace tests: exit 2 and the
/// "no test code" line; JSON lists no publisher.
/// Red proof: the walk's empty answer returned -> exit 0, publishers flagged.
#[test]
fn g11_no_test_code_is_exit_2() {
    let t = repo(&["Prod", "Dep"]);
    std::fs::remove_file(t.path().join("Prod/src/WsTests.al")).unwrap();
    let ws = t.path().join("Prod");
    let (out, code) = events(&ws, &[]);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("no test code found"), "{out}");
    let (out, code) = events(&ws, &["--format", "json"]);
    assert_eq!(code, 2, "{out}");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["publishers"], Value::Array(vec![]), "{v:#}");
}

/// Guard 14 (candidate is conditional; relation read per kind): `NewOnRec2` reaches `OnI2`
/// only through a page that code may make editable (a candidate UI step); `I3Both` reaches
/// `OnI3`'s raiser by code only over `Codeunit.Run(Id)` (`namedOpen`) and by a candidate step at
/// tier `local`. `OpensNavPage` reaches `OnI` by UI navigation (select's rule, no own proof).
/// Red proofs: (a) `candidate` counted as `throughProduct` -> `OnI2` reads `reached`; (b)
/// relation and kind kept in two tables -> `OnI3` reads `reached`.
#[test]
fn g14_a_candidate_step_is_conditional() {
    let v = copy_a();
    assert_eq!(status(v, "OnI2"), "reached-conditional");
    assert_eq!(
        row(v, "OnI2", "throughProductConditional", "NewOnRec2")["reason"],
        "candidate"
    );
    assert_eq!(status(v, "OnI3"), "reached-conditional");
    assert!(group(v, "OnI3", "throughProductConditional").contains(&"I3Both".to_string()));
    assert_eq!(status(v, "OnI"), "reached");
    assert_eq!(
        row(v, "OnI", "throughProduct", "OpensNavPage")["relation"],
        "ui-navigation"
    );
}

/// Guard 16 (dependency raiser): `Dep Runner.RunM` (a source dependency) calls `OnM` through
/// interface `IDep`, which `TUE MImpl` implements; `DepRaisesM` calls `RunM`.
/// Red proof: `dependency` tests filed under `testCodeOnly` -> `DepRaisesM` moves.
#[test]
fn g16_a_dependency_raise_is_apart() {
    let v = copy_a();
    assert_eq!(group(v, "OnM", "dependencyRaiseOnly"), vec!["DepRaisesM"]);
    assert_eq!(status(v, "OnM"), "never-raised-in-product");
}

/// Guard 18 (statuses over two universes; one row per test): `OnA` is reached in ProdTest and
/// not in ProdTest2; the workspace test `WsCallsD` reaches `OnD` in every universe and is one
/// row naming them all.
/// Red proofs: (a) the last universe wins -> `OnA` not reached; (b) a row per universe ->
/// `WsCallsD` printed three times.
#[test]
fn g18_universes_merge_into_one_row_per_test() {
    let v = copy_a();
    assert_eq!(status(v, "OnA"), "reached");
    let d = group(v, "OnD", "throughProduct");
    assert_eq!(
        d.iter().filter(|t| *t == "WsCallsD").count(),
        1,
        "one row: {d:?}"
    );
    let r = row(v, "OnD", "throughProduct", "WsCallsD");
    assert_eq!(r["universes"].as_array().unwrap().len(), 3, "{r:#}");
}

/// Guard 19 (scope incomplete, and §3's order): with the discovery cap forced, `OnK` (no test)
/// is `analysis-incomplete`, `OnA` stays `reached`, and `OnC` stays `never-raised-in-product`.
/// Red proofs: (a) `scope.complete` ignored -> `OnK` flagged; (b) `analysis-incomplete` put
/// first -> `OnA` reads it; (c) the scope blocking row 3 -> `OnC` reads `analysis-incomplete`.
#[test]
fn g19_an_incomplete_scope_blocks_only_no_path() {
    let t = repo(&COPY_A);
    for i in 0..70 {
        let d = t.path().join(format!("n{i:03}"));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("app.json"),
            format!(
                r#"{{"id": "{i:08}-0000-0000-0000-000000000000", "name": "n", "publisher": "p", "version": "1.0.0.0"}}"#
            ),
        )
        .unwrap();
    }
    let v = json(&t.path().join("Prod"), &[]);
    assert_eq!(
        v["scope"]["complete"], false,
        "precondition: {:#}",
        v["scope"]
    );
    assert_eq!(status(&v, "OnK"), "analysis-incomplete");
    assert_eq!(status(&v, "OnA"), "reached");
    assert_eq!(status(&v, "OnC"), "never-raised-in-product");
}

/// Guard 22 (test-code publishers are not rows): `OnT` is declared in the workspace test
/// codeunit `TUE WS Tests`: counted, not listed.
/// Red proof: listed -> `OnT` flagged `never-raised-in-product`.
#[test]
fn g22_a_test_code_publisher_is_counted_not_listed() {
    let v = copy_a();
    assert!(
        !v["publishers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["event"] == "OnT")
    );
    assert_eq!(v["summary"]["testCodePublishers"], 1);
}

/// Guard 23 (`raiser` is the lane's raiser): `OnP` has two exact raisers, `RaiseP1` and
/// `RaiseP2`; `CallsP2` reaches only `RaiseP2`.
/// Red proof: every lane mapped to lane 0 -> `CallsP2`'s raiser reads `RaiseP1`'s id.
#[test]
fn g23_the_raiser_is_the_lanes() {
    let v = copy_a();
    let p = publisher(v, "OnP");
    let p2 = p["raisers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["routine"].as_str().unwrap().contains("RaiseP2"))
        .unwrap_or_else(|| panic!("{p:#}"));
    assert_eq!(
        row(v, "OnP", "throughProduct", "CallsP2")["raiser"],
        p2["stableId"]
    );
}

/// Guard 25 (a test-code raiser over a named hub): `RunsDynamic` runs ProdTest2's own
/// `TUE2 RRunner` (which raises `OnR`) by a variable. Every reached test has exactly one label.
/// Red proof: label row 4 deleted -> `RunsDynamic` in no group.
#[test]
fn g25_test_code_over_a_named_hub_and_one_label_each() {
    let v = copy_a();
    assert_eq!(
        row(v, "OnR", "testCodeOnlyConditional", "RunsDynamic")["reason"],
        "openSite"
    );
    for p in v["publishers"].as_array().unwrap() {
        let mut ids: Vec<&str> = GROUPS
            .iter()
            .flat_map(|g| p[*g].as_array().unwrap().iter())
            .map(|t| t["stableId"].as_str().unwrap())
            .collect();
        let n = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), n, "a test under two labels: {p:#}");
    }
}

/// Guard 29 (a name-hub product raiser, r2 P2-4): `CallsS` calls `X.OnS()` on a receiver of a
/// codeunit no app declares (a missing package's), so the call is unresolved, bounded by its
/// name: a named hub that expands to `OnS`. `CallsOpenS` calls `CallsS`. `CallsS2` raises `OnS2`
/// the same way; no test calls it.
/// Red proof: `product-open` ignored -> `OnS2` reads `never-raised-in-product` and `OnS`
/// `no-known-path`.
#[test]
fn g29_a_raise_through_a_named_hub_is_a_product_open_raiser() {
    let v = copy_a();
    let p = publisher(v, "OnS");
    assert!(
        p["raisers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["class"] == "product-open"),
        "precondition, a named hub: {p:#}"
    );
    assert_eq!(status(v, "OnS"), "reached-conditional");
    assert_eq!(
        row(v, "OnS", "throughProductConditional", "CallsOpenS")["reason"],
        "openRaise"
    );
    assert_eq!(status(v, "OnS2"), "no-known-path");
}

/// Guard 28 (a sibling test calls a workspace test helper): `SiblingCallsWsHelper` (ProdTest)
/// calls `TUE WS Tests.RaiseU`, which raises `OnU`.
/// Red proof: workspace test-code raisers rooted in the workspace universe only -> the test is
/// in no group.
#[test]
fn g28_a_workspace_test_helper_is_rooted_in_every_universe() {
    let v = copy_a();
    assert_eq!(
        row(v, "OnU", "testCodeOnly", "SiblingCallsWsHelper")["direct"],
        false
    );
}

/// Code review r1 P2-1: the flagged `no-resolved-path` line says what the universal hub stands
/// for, per universe that has it: the sites into `h:any` by `via`. Copy B's are the three
/// routines of the recovered file (`T8`, `T10`, `Broken`), `parseRecovered`; the unresolved test
/// calls are another count.
/// Red proof: the line printing `unresolvedTestCalls` (the earlier text) -> the count moves.
#[test]
fn g15b_the_universal_hub_line_counts_its_sites() {
    let t = repo(&COPY_B);
    std::fs::write(t.path().join("ProdTest3/src/Broken.al"), BROKEN_TESTS).unwrap();
    let (human, code) = events(&t.path().join("Prod"), &["--event", "OnL"]);
    assert_eq!(code, 0, "{human}");
    assert!(
        human.contains(
            "OnL (integration): FLAGGED, no resolved test path (only through the universal hub: \
             3 sites into it in \"TUE Production Tests 3\" (parseRecovered 3))"
        ),
        "{human}"
    );
}

/// Guards 15, 24, 26 (copy B: `h:any` in the ProdTest3 universe).
/// - 15: `OnL` is raised in product and reached by no test but through `h:any`:
///   `no-resolved-path`, flagged under its own key; `OnK` moves to `noResolvedPath` too.
/// - 24 (the hub bit): `T8` holds the `h:any` site itself (two hops) and runs `TUE QRunner` by a
///   variable (three hops): `throughProductConditional` (`openSite`), `OnQ` `reached-conditional`.
/// - 26 (label 5's tier rule): `OnM2`'s dependency raiser is reached by `T10` only through
///   `h:any`: counted in `universalHubOnly`, not `dependencyRaiseOnly`.
///
/// Red proofs: 15, a hub-only reach treated as conditional -> `OnL` reads `reached-conditional`;
/// 24, the bit dropped and the kind judged by the first parent -> `T8` in `universalHubOnly`,
/// `OnQ` `no-resolved-path`; 26, label 5 taking any kind -> `T10` in `dependencyRaiseOnly`.
#[test]
fn g15_g24_g26_the_universal_hub() {
    let v = copy_b();
    assert_eq!(status(v, "OnL"), "no-resolved-path");
    assert_eq!(status(v, "OnK"), "no-resolved-path");
    assert!(v["summary"]["flagged"]["noResolvedPath"].as_u64().unwrap() >= 2);
    assert_eq!(status(v, "OnQ"), "reached-conditional");
    assert_eq!(
        row(v, "OnQ", "throughProductConditional", "T8")["reason"],
        "openSite"
    );
    assert!(group(v, "OnM2", "dependencyRaiseOnly").is_empty());
    assert!(
        publisher(v, "OnM2")["universalHubOnly"]["tests"]
            .as_u64()
            .unwrap()
            >= 1
    );
}

/// Guard 30 (a product caller of `h:any`): a production app whose routine has a recovered parse
/// error and a publisher `OnV` no code raises: `OnV` is `analysis-incomplete` (it cannot read
/// "never raised" while product code calls the universal hub), and the caller is printed once.
/// Red proof: `productAnyCallers` ignored -> `OnV` reads `never-raised-in-product`.
#[test]
fn g30_a_product_caller_of_the_universal_hub_blocks_never_raised() {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir(t.path().join(".git")).unwrap();
    let prod = t.path().join("P");
    std::fs::create_dir_all(prod.join("src")).unwrap();
    std::fs::write(
        prod.join("app.json"),
        r#"{"id": "e5e70000-0000-4000-8000-000000000011", "name": "TUEA Production", "publisher": "al-sem tests", "version": "1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(
        prod.join("src/Events.al"),
        r#"codeunit 53300 "TUEA Events"
{
    [IntegrationEvent(false, false)]
    procedure OnV()
    begin
    end;
}
"#,
    )
    .unwrap();
    std::fs::write(
        prod.join("src/Broken.al"),
        r#"codeunit 53301 "TUEA Broken"
{
    procedure Broken()
    var
        X: Integer;
    begin
        X := ;
    end;
}
"#,
    )
    .unwrap();
    let test = t.path().join("T");
    std::fs::create_dir_all(test.join("src")).unwrap();
    std::fs::write(
        test.join("app.json"),
        r#"{"id": "e5e70000-0000-4000-8000-000000000012", "name": "TUEA Tests", "publisher": "al-sem tests", "version": "1.0.0.0",
            "dependencies": [{"id": "e5e70000-0000-4000-8000-000000000011", "name": "TUEA Production", "publisher": "al-sem tests", "version": "1.0.0.0"}]}"#,
    )
    .unwrap();
    std::fs::write(
        test.join("src/Tests.al"),
        r#"codeunit 53350 "TUEA Tests"
{
    Subtype = Test;

    [Test]
    procedure Nothing()
    begin
    end;
}
"#,
    )
    .unwrap();
    let v = json(&prod, &[]);
    assert!(
        !v["productAnyCallers"].as_array().unwrap().is_empty(),
        "precondition: {v:#}"
    );
    assert_eq!(status(&v, "OnV"), "analysis-incomplete");
    let (human, _) = events(&prod, &[]);
    assert_eq!(
        human
            .matches("product code calls the universal hub")
            .count(),
        1,
        "{human}"
    );
}

/// `--event` filters by name; a name that is no workspace publisher is exit 2 with its
/// diagnostic; `--events` refuses the change selectors.
#[test]
fn event_filter_and_refusals() {
    let t = repo(&COPY_A);
    let ws = t.path().join("Prod");
    let v = json(&ws, &["--event", "OnA"]);
    assert_eq!(v["publishers"].as_array().unwrap().len(), 1, "{v:#}");
    let (out, code) = events(&ws, &["--event", "OnNope"]);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("no workspace event 'OnNope'"), "{out}");
    // Code review r1 P3-9: a publisher of a test codeunit is named, not passed in silence.
    let (out, code) = events(&ws, &["--event", "OnT"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("event 'OnT' is declared in a test codeunit"),
        "{out}"
    );
    let (_, code) = events(&ws, &["--routine", "TUE Post::Post"]);
    assert_eq!(code, 1);
    let (_, code) = events(&ws, &["--tier", "all"]);
    assert_eq!(code, 1);
    // Code review r1 P3-9: one JSON document, so no `--schema`.
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["tests", ws.to_str().unwrap(), "--events", "--schema", "2"])
        .output()
        .expect("spawn alsem");
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("--events does not take --schema"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The answer's bytes on copy A, human and JSON.
#[test]
fn copy_a_goldens() {
    let t = repo(&COPY_A);
    let ws = t.path().join("Prod");
    let (human, code) = events(&ws, &[]);
    assert_eq!(code, 0, "{human}");
    golden("events.copy-a.human.txt", &human, t.path());
    let (json, code) = events(&ws, &["--format", "json"]);
    assert_eq!(code, 0, "{json}");
    golden("events.copy-a.json", &json, t.path());
}
