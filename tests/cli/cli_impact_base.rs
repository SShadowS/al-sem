//! `alsem impact --base` with a before/after delta (agent-tasks design §10,
//! milestone B2), through the SHIPPED binary, one honesty rule per test.
//!
//! Each test makes a real git repository in a temporary folder: the base
//! text committed, the change written to the working tree (not committed),
//! then `alsem impact <ws> --base HEAD --no-tests --format json`. The
//! impact-base cache goes to a folder of the test's own
//! (`AL_SEM_IMPACT_BASE_CACHE`), never to the user's. Expected values are
//! hand-stated from the two texts below each test.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

const APP_JSON: &str = r#"{
  "id": "7d3c1a20-5b8e-4f61-9a2d-0c4e6b1f8a01",
  "name": "B2 Fixture",
  "publisher": "al-sem tests",
  "version": "1.0.0.0",
  "runtime": "17.0",
  "idRanges": [{"from": 50800, "to": 50849}]
}
"#;

/// The tables every fixture declares.
const TABLES: &str = r#"table 50800 "FX One"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Qty; Decimal) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
    }
}

table 50801 "FX Two"
{
    fields
    {
        field(1; "No."; Code[20]) { }
    }
}
"#;

pub(crate) struct Repo {
    dir: tempfile::TempDir,
}

impl Repo {
    pub(crate) fn ws(&self) -> PathBuf {
        self.dir.path().join("ws")
    }
    pub(crate) fn cache(&self) -> PathBuf {
        self.dir.path().join("cache")
    }
    pub(crate) fn write(&self, rel: &str, text: &str) {
        let p = self.ws().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
}

/// `git <args>` in the test's own repository (`tests/common/git.rs`: never a
/// hook's `GIT_DIR`, never the machine's config).
fn git(dir: &Path, args: &[&str]) {
    crate::git::run(dir, args);
}

/// A repository whose top is `ws/`, holding `app.json`, the tables and
/// `src/Core.al` = `base`, committed.
pub(crate) fn repo(base: &str) -> Repo {
    let r = Repo {
        dir: tempfile::tempdir().unwrap(),
    };
    r.write("app.json", APP_JSON);
    r.write("src/Tables.al", TABLES);
    r.write("src/Core.al", base);
    git(&r.ws(), &["init", "-q"]);
    git(&r.ws(), &["add", "."]);
    git(&r.ws(), &["commit", "-qm", "base"]);
    r
}

/// `alsem impact <ws> --base HEAD --no-tests --format json <extra>`.
pub(crate) fn impact(r: &Repo, extra: &[&str]) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("impact")
        .arg(r.ws())
        .args(["--base", "HEAD", "--no-tests", "--format", "json"])
        .args(extra)
        .env("AL_SEM_IMPACT_BASE_CACHE", r.cache())
        .output()
        .expect("spawn alsem");
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        out.status.code() == Some(0) || out.status.code() == Some(2),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"))
}

/// The root of `name` (`…::name`) in the answer.
fn root<'a>(v: &'a Value, name: &str) -> &'a Value {
    v["roots"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| {
            r["display"]
                .as_str()
                .is_some_and(|d| d.ends_with(&format!("::{name}")))
        })
        .unwrap_or_else(|| panic!("no root {name}: {v:#}"))
}

/// `(change, label)` of a root's own changes.
fn own(r: &Value) -> Vec<(String, String)> {
    r["delta"]["own"]
        .as_array()
        .unwrap_or_else(|| panic!("no delta: {r:#}"))
        .iter()
        .map(|c| {
            (
                c["change"].as_str().unwrap().to_string(),
                c["label"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter()
        .map(|(a, b)| ((*a).to_string(), (*b).to_string()))
        .collect()
}

pub(crate) const BASE_POST: &str = r#"codeunit 50810 "FX Core"
{
    procedure Post()
    var
        One: Record "FX One";
    begin
        One.Modify();
        Commit();
    end;

    procedure Calm()
    begin
        Message('unchanged');
    end;
}
"#;

/// B-3: an added `Insert` on a table shows `+ write … Insert`, a removed
/// `Commit` shows `- commit`, and a routine the change does not touch has no
/// delta (it is not a root at all).
///
/// Break: compare `effects` totals instead of keys → `commits: yes → no`
/// is no key change; the own list is empty.
#[test]
fn b3_added_and_removed_keys() {
    let r = repo(BASE_POST);
    r.write(
        "src/Core.al",
        &BASE_POST.replace(
            "        One.Modify();\n        Commit();\n",
            "        One.Modify();\n        One.Insert();\n",
        ),
    );
    let v = impact(&r, &[]);
    assert_eq!(v["roots"].as_array().unwrap().len(), 1, "only Post changed");
    let post = root(&v, "Post");
    assert_eq!(post["delta"]["pairing"], "id");
    assert_eq!(
        own(post),
        pairs(&[
            ("removed", "commit"),
            // The statement `One.Insert();` is a second implicit error site
            // beside `One.Modify();` (G20): the error count moves.
            ("count", "error implicit"),
            ("added", "write FX One Insert (physical)"),
        ])
    );
    assert_eq!(v["behavior"]["behaviorChanged"], 1);
}

/// TLS-249's contract on a before/after answer (B-3's change, a deleted
/// routine, the base cached on the second call): the JSON answer rendered by
/// `--from-json` is the human answer byte for byte, with its exit code.
#[test]
fn from_json_prints_the_same_base_answer() {
    let r = repo(BASE_POST);
    r.write(
        "src/Core.al",
        &BASE_POST
            .replace(
                "        One.Modify();\n        Commit();\n",
                "        One.Modify();\n        One.Insert();\n",
            )
            .replace(
                "    procedure Calm()\n    begin\n        Message('unchanged');\n    end;\n",
                "",
            ),
    );
    let run = |extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_alsem"))
            .arg("impact")
            .arg(r.ws())
            .args(["--base", "HEAD"])
            .args(extra)
            .env("AL_SEM_IMPACT_BASE_CACHE", r.cache())
            .output()
            .expect("spawn alsem")
    };
    // The base line names the cache's status: both calls below read the base
    // this one caches.
    assert!(run(&["--no-tests", "--format", "json"]).status.success());
    for extra in [&[][..], &["--no-tests"][..], &["--detail"][..]] {
        let mut ja = extra.to_vec();
        ja.extend(["--format", "json"]);
        let j = run(&ja);
        let h = run(extra);
        assert_eq!(j.status.code(), h.status.code(), "{extra:?}");
        let p = r.dir.path().join("answer.json");
        std::fs::write(&p, &j.stdout).unwrap();
        let (text, err, code) = crate::cli_impact::from_json(&p);
        assert_eq!(Some(code), h.status.code(), "{extra:?}: {err}");
        assert_eq!(text, String::from_utf8(h.stdout).unwrap(), "{extra:?}");
        assert!(text.contains("deleted: 1 routine"), "{extra:?}: {text}");
    }
}

/// B-3c: a comment inserted above an unchanged `Commit()` moves it a line
/// down and gives no delta (the routine is a root: its body lines changed).
///
/// Break: key own sites by `file:line` (`Site::ident` = the line) → a
/// removed and an added commit.
#[test]
fn b3c_comment_above_an_unchanged_commit_is_no_delta() {
    let r = repo(BASE_POST);
    r.write(
        "src/Core.al",
        &BASE_POST.replace(
            "        Commit();\n",
            "        // the commit closes the posting\n        Commit();\n",
        ),
    );
    let v = impact(&r, &[]);
    let post = root(&v, "Post");
    assert_eq!(own(post), vec![]);
    assert_eq!(post["delta"]["cone"], serde_json::json!([]));
    assert_eq!(v["behavior"]["behaviorChanged"], 0);
}

/// B-3d: `Modify` on FX One replaced by `Modify` on FX Two (one write
/// before, one after) shows both tables.
///
/// Break: compare write counts per routine → no change.
#[test]
fn b3d_a_count_preserving_table_swap_shows_both() {
    let base = r#"codeunit 50810 "FX Core"
{
    procedure Swap()
    var
        One: Record "FX One";
        Two: Record "FX Two";
    begin
        One.Modify();
    end;
}
"#;
    let r = repo(base);
    r.write(
        "src/Core.al",
        &base.replace("One.Modify();", "Two.Modify();"),
    );
    let v = impact(&r, &[]);
    assert_eq!(
        own(root(&v, "Swap")),
        pairs(&[
            ("removed", "write FX One Modify (physical)"),
            ("added", "write FX Two Modify (physical)"),
        ])
    );
}

/// A call moved from one overload to another names each by its parameter
/// types (V3 §2.1; was the short handle `Note/1`, `Note/2`), so the removed
/// call and the added one never print alike.
///
/// Break: label a callee without its parameter list (no stable id marked
/// overloaded in `RoutineNames::new`) → both read `calls Codeunit "FX
/// Core"::Note`.
#[test]
fn a_call_moved_between_overloads_names_each_overload() {
    let base = r#"codeunit 50810 "FX Core"
{
    procedure Caller()
    begin
        Note('x');
    end;

    procedure Note(Msg: Text)
    begin
    end;

    procedure Note(Msg: Text; Level: Integer)
    begin
    end;
}
"#;
    let r = repo(base);
    r.write("src/Core.al", &base.replace("Note('x');", "Note('x', 1);"));
    let v = impact(&r, &[]);
    let mut got = own(root(&v, "Caller"));
    got.sort();
    assert_eq!(
        got,
        pairs(&[
            ("added", "calls Codeunit \"FX Core\"::Note(Text, Integer)"),
            ("removed", "calls Codeunit \"FX Core\"::Note(Text)"),
        ])
    );
}

/// B-3e (and the incomplete new side): the working tree drops a `Modify`
/// and adds a call the engine cannot resolve: the lost write is "no longer
/// observed", with the reason, not "removed".
///
/// Break: word every loss "removed" (`policy::loss_kind(false)`).
#[test]
fn b3e_a_loss_under_an_incomplete_new_side_is_no_longer_observed() {
    let base = r#"codeunit 50810 "FX Core"
{
    procedure Lossy()
    var
        One: Record "FX One";
    begin
        One.Modify();
    end;
}
"#;
    let r = repo(base);
    r.write(
        "src/Core.al",
        &base.replace(
            "    var\n        One: Record \"FX One\";\n    begin\n        One.Modify();\n",
            "    var\n        One: Record \"FX One\";\n        Ext: Codeunit \"FX Not Loaded\";\n    begin\n        Ext.Handle(One);\n",
        ),
    );
    let v = impact(&r, &[]);
    let lossy = root(&v, "Lossy");
    let changes = lossy["delta"]["own"].as_array().unwrap();
    let lost = changes
        .iter()
        .find(|c| c["label"] == "write FX One Modify (physical)")
        .unwrap_or_else(|| panic!("{lossy:#}"));
    assert_eq!(lost["change"], "no-longer-observed", "{lost:#}");
    assert!(
        lost["reason"].as_str().unwrap().contains("unresolved"),
        "{lost:#}"
    );
    assert!(
        lossy["delta"]["coverage"]["new"]["unresolved"]
            .as_u64()
            .unwrap()
            > 0
    );
}

/// B-4: a routine deleted together with its call is listed as deleted
/// (complete inventories), resolved in the base, with its base caller.
///
/// Break: classify deleted from the new model (no base inventory) → no
/// `deleted` row.
#[test]
fn b4_a_deleted_routine_is_listed_with_its_base_callers() {
    let base = r#"codeunit 50810 "FX Core"
{
    procedure Caller()
    begin
        Gone();
    end;

    procedure Gone()
    var
        One: Record "FX One";
    begin
        One.Delete();
    end;
}
"#;
    let r = repo(base);
    r.write(
        "src/Core.al",
        r#"codeunit 50810 "FX Core"
{
    procedure Caller()
    begin
    end;
}
"#,
    );
    let v = impact(&r, &[]);
    let deleted = v["deleted"].as_array().unwrap();
    assert_eq!(deleted.len(), 1, "{v:#}");
    assert_eq!(deleted[0]["display"], "Codeunit \"FX Core\"::Gone");
    assert_eq!(deleted[0]["baseCallers"]["count"], 1);
    assert_eq!(
        deleted[0]["baseCallers"]["first"][0]["display"],
        "Codeunit \"FX Core\"::Caller"
    );
    // The caller lost its callee.
    let caller = root(&v, "Caller");
    assert_eq!(
        own(caller),
        pairs(&[("removed", "calls Codeunit \"FX Core\"::Gone")])
    );
}

/// ENG-1243: a deleted overload that the base called in some build only is not "called by 0 routines"
/// and nothing more: the calls that may have run it are counted apart.
///
/// DISCRIMINATION: with `sites_by_build` left empty in `Names::new`, `possible` is missing in the
/// `missing` form.
#[test]
fn a_deleted_overload_that_some_build_called_says_so() {
    for (form, count) in [
        ("every", "procedure Count(): Text begin end;"),
        (
            "missing",
            "\n#if OLD\n    procedure Count(): Text begin end;\n#endif\n",
        ),
    ] {
        let crate_table = format!(
            "table 50802 \"FX Crate\" {{ fields {{ field(1; K; Integer) {{ }} }} {count} }}\n"
        );
        let r = repo(&format!(
            "{crate_table}codeunit 50810 \"FX Core\"\n{{\n    procedure Caller()\n    var\n        C: \
             Record \"FX Crate\";\n    begin\n        Gone(C.Count());\n    end;\n\n    procedure \
             Gone(T: Text)\n    begin\n    end;\n\n    procedure Gone(N: Integer)\n    begin\n    \
             end;\n}}\n"
        ));
        r.write(
            "src/Core.al",
            &format!(
                "{crate_table}codeunit 50810 \"FX Core\"\n{{\n    procedure Caller()\n    begin\n    end;\n}}\n"
            ),
        );
        let v = impact(&r, &[]);
        let mut callers: Vec<(u64, u64)> = (v["deleted"].as_array().unwrap().iter())
            .map(|d| &d["baseCallers"])
            .map(|c| {
                (
                    c["count"].as_u64().unwrap(),
                    c["possible"].as_u64().unwrap_or(0),
                )
            })
            .collect();
        callers.sort_unstable();
        let right = match form {
            "every" => [(0, 0), (1, 0)],
            _ => [(0, 1), (0, 1)],
        };
        assert_eq!(callers, right, "{form}: {v:#}");
        let p = r.dir.path().join("answer.json");
        std::fs::write(&p, v.to_string()).unwrap();
        let (text, ..) = crate::cli_impact::from_json(&p);
        for said in [
            "0 still called in the base, 2 more in some build only",
            "called in the base by 0 routines; 1 call more may run it (the build decides which overload)",
        ] {
            assert_eq!(text.contains(said), form != "every", "{form}: {text}");
        }
    }
}

/// B-5: a parameter added to a routine pairs it with its base self by
/// `renames.rs` (`signatureChanged`, pairing `signature`); two overloads
/// changed at once stay unpaired: one deleted, one added, with the reason.
///
/// A caller of the paired routine keeps the same call (its callee key read
/// through the pairing).
///
/// Breaks: pair by name alone → the overloads pair too; compare callee keys
/// without the pairing (`root_delta` for `root_delta_with`) → UsesSig shows
/// a removed and an added call.
#[test]
fn b5_signature_change_pairs_and_changed_overloads_do_not() {
    let base = r#"codeunit 50810 "FX Core"
{
    procedure Sig(A: Integer)
    begin
        Commit();
    end;

    procedure UsesSig()
    begin
        Sig(1);
    end;

    procedure Over(A: Integer)
    begin
    end;

    procedure Over(A: Text)
    begin
    end;
}
"#;
    let r = repo(base);
    r.write(
        "src/Core.al",
        r#"codeunit 50810 "FX Core"
{
    procedure Sig(A: Integer; B: Integer)
    begin
        Commit();
    end;

    procedure UsesSig()
    begin
        Sig(1, 2);
    end;

    procedure Over(A: Decimal)
    begin
    end;

    procedure Over(A: Code[20])
    begin
    end;
}
"#,
    );
    let v = impact(&r, &[]);
    let sig = root(&v, "Sig");
    assert_eq!(sig["status"], "signatureChanged");
    assert_eq!(sig["delta"]["pairing"], "signature");
    assert_eq!(own(sig), vec![], "Sig's behavior is unchanged");
    // The call to Sig is the same call (its callee paired by signature).
    assert_eq!(own(root(&v, "UsesSig")), vec![], "UsesSig still calls Sig");
    let overs: Vec<&Value> = v["roots"]
        .as_array()
        .unwrap()
        .iter()
        // V3 §2.1: an overloaded name prints its parameter types.
        .filter(|r| {
            r["display"]
                .as_str()
                .is_some_and(|d| d.starts_with("Codeunit \"FX Core\"::Over("))
        })
        .collect();
    assert_eq!(overs.len(), 2);
    for o in overs {
        assert_eq!(o["status"], "added", "{o:#}");
        assert!(
            o["delta"]["reason"]
                .as_str()
                .unwrap()
                .contains("2 routines of the same object and name only on the other side")
        );
    }
    let deleted = v["deleted"].as_array().unwrap();
    assert_eq!(deleted.len(), 2, "{v:#}");
    assert!(deleted.iter().all(|d| {
        d["display"]
            .as_str()
            .is_some_and(|d| d.starts_with("Codeunit \"FX Core\"::Over("))
    }));
}

/// A workspace in a subfolder of its repository (as CDO's `Cloud`): the
/// base copy holds that folder's files at the commit (`git archive` run at
/// the top; run in the subfolder it keeps nothing of a subfolder tree).
///
/// Break: run `git archive` in the workspace folder → the copy is empty and
/// the base is refused ("holds no app.json").
#[test]
fn a_workspace_in_a_subfolder_of_its_repository() {
    let r = Repo {
        dir: tempfile::tempdir().unwrap(),
    };
    let top = r.dir.path().join("ws");
    let sub = top.join("Cloud");
    std::fs::create_dir_all(sub.join("src")).unwrap();
    std::fs::write(sub.join("app.json"), APP_JSON).unwrap();
    std::fs::write(sub.join("src/Tables.al"), TABLES).unwrap();
    std::fs::write(sub.join("src/Core.al"), BASE_POST).unwrap();
    git(&top, &["init", "-q"]);
    git(&top, &["add", "."]);
    git(&top, &["commit", "-qm", "base"]);
    std::fs::write(
        sub.join("src/Core.al"),
        BASE_POST.replace("Commit();", "Commit();\n        Commit();"),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("impact")
        .arg(&sub)
        .args(["--base", "HEAD", "--no-tests", "--format", "json"])
        .env("AL_SEM_IMPACT_BASE_CACHE", r.cache())
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    assert!(v["base"]["notComputed"].is_null(), "{:#}", v["base"]);
    let post = root(&v, "Post");
    let changes = post["delta"]["own"].as_array().unwrap();
    assert_eq!(changes.len(), 1, "{post:#}");
    assert_eq!(changes[0]["change"], "count");
    assert_eq!(changes[0]["label"], "commit");
}

/// A routine renamed (its name changed) is not a signature change:
/// `renames.rs` pairs one name only, so it is deleted plus added.
#[test]
fn a_renamed_routine_is_deleted_and_added() {
    let base = r#"codeunit 50810 "FX Core"
{
    procedure OldName()
    begin
        Commit();
    end;
}
"#;
    let r = repo(base);
    r.write("src/Core.al", &base.replace("OldName", "NewName"));
    let v = impact(&r, &[]);
    assert_eq!(root(&v, "NewName")["status"], "added");
    let deleted = v["deleted"].as_array().unwrap();
    assert_eq!(deleted.len(), 1);
    assert_eq!(deleted[0]["display"], "Codeunit \"FX Core\"::OldName");
}

/// B-6: a second run with the same key reads the cache (no base build);
/// another option builds again; a corrupted entry is rebuilt.
///
/// Break: key by commit id only → the `--single-app` run is a hit.
#[test]
fn b6_the_cache_hits_misses_and_rebuilds() {
    let r = repo(BASE_POST);
    r.write(
        "src/Core.al",
        &BASE_POST.replace("Commit();", "Commit();\n        Commit();"),
    );
    let first = impact(&r, &[]);
    assert_eq!(first["base"]["cache"]["status"], "miss");
    assert!(first["base"]["ms"]["build"].is_u64());
    let second = impact(&r, &[]);
    assert_eq!(second["base"]["cache"]["status"], "hit");
    assert!(second["base"]["ms"]["build"].is_null(), "no build on a hit");
    assert_eq!(second["roots"][0]["delta"], first["roots"][0]["delta"]);
    let other = impact(&r, &["--single-app"]);
    assert_eq!(other["base"]["cache"]["status"], "miss");
    // Corrupt every entry: the next run rebuilds.
    for e in std::fs::read_dir(r.cache()).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_some_and(|x| x == "ib") {
            let mut b = std::fs::read(&p).unwrap();
            let n = b.len();
            b[n - 5] ^= 0xff;
            std::fs::write(&p, b).unwrap();
        }
    }
    let rebuilt = impact(&r, &[]);
    assert_eq!(rebuilt["base"]["cache"]["status"], "rebuilt");
    assert_eq!(rebuilt["roots"][0]["delta"], first["roots"][0]["delta"]);
}

/// Every file under `dir` with its bytes (`.git` left out).
fn tree(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.file_name().is_some_and(|n| n == ".git") {
                continue;
            }
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push((p.clone(), std::fs::read(&p).unwrap()));
            }
        }
    }
    out.sort();
    out
}

/// B-7: the base never writes into the workspace (every file and byte the
/// same after), reads the CURRENT workspace's packages (the base side read
/// the same package files as the working tree, from the workspace's
/// `.alpackages`), and a changed package is a cache miss.
///
/// Break: read the base's own (empty) package discovery (drop
/// `--package-root`) → the base side reads no package.
#[test]
fn b7_the_base_reads_todays_packages_and_writes_nothing() {
    let r = repo(BASE_POST);
    let pkgs = r.ws().join(".alpackages");
    std::fs::create_dir_all(&pkgs).unwrap();
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/r3a5-fixtures/cccccccc-0001-0000-0000-000000000001.app");
    std::fs::copy(&fixture, pkgs.join("dep.app")).unwrap();
    std::fs::write(r.ws().join(".gitignore"), ".alpackages/\n").unwrap();
    r.write(
        "src/Core.al",
        &BASE_POST.replace("Commit();", "Commit();\n        Commit();"),
    );
    let before = tree(&r.ws());
    let v = impact(&r, &[]);
    assert_eq!(tree(&r.ws()), before, "the workspace is unchanged");
    let read = &v["base"]["packagesRead"];
    assert_eq!(read["base"].as_array().unwrap().len(), 1, "{read:#}");
    assert_eq!(read["same"], true);
    assert!(read["base"][0].as_str().unwrap().ends_with("dep.app"));
    // Another package: another key.
    let other = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/r3a5-fixtures/55555555-0005-0000-0000-000000000001.app");
    std::fs::copy(&other, pkgs.join("dep.app")).unwrap();
    let again = impact(&r, &[]);
    assert_eq!(again["base"]["cache"]["status"], "miss");
}

/// A diff whose pre-images are not the base's text is refused with the
/// files named; the current side still answers.
#[test]
fn a_diff_not_matching_the_base_is_refused() {
    let r = repo(BASE_POST);
    let diff = "diff --git a/src/Core.al b/src/Core.al\n--- a/src/Core.al\n+++ b/src/Core.al\n@@ -7,2 +7,2 @@\n-        One.Insert();\n+        One.Modify();\n         Commit();\n";
    let p = r.dir.path().join("change.diff");
    std::fs::write(&p, diff).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("impact")
        .arg(r.ws())
        .args(["--base", "HEAD", "--diff"])
        .arg(&p)
        .args(["--no-tests", "--format", "json"])
        .env("AL_SEM_IMPACT_BASE_CACHE", r.cache())
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    let why = v["base"]["notComputed"]
        .as_str()
        .unwrap_or_else(|| panic!("{v:#}"));
    assert!(why.contains("pre-images do not match"), "{why}");
    assert!(why.contains("src/Core.al"), "{why}");
    assert!(
        !v["roots"].as_array().unwrap().is_empty(),
        "the current side stands"
    );
}

// #363: an absolute diff header names the live workspace's file on BOTH
// sides of a base (the base run reads it through the live workspace's
// anchors, `--path-anchor`), and the base cache key holds the workspace's
// layout. Spec `docs/superpowers/specs/2026-11-10-issue-363-absolute-paths.md`
// §5, §7 rows A8b and A8d (the other rows are in `cli_digest_changed_spans`).

/// B-4's base: `Caller` calls `Gone`, which deletes from FX One.
const BASE_GONE: &str = r#"codeunit 50810 "FX Core"
{
    procedure Caller()
    begin
        Gone();
    end;

    procedure Gone()
    var
        One: Record "FX One";
    begin
        One.Delete();
    end;
}
"#;

/// [`BASE_GONE`] with `Gone` and its call deleted.
const GONE_REMOVED: &str = r#"codeunit 50810 "FX Core"
{
    procedure Caller()
    begin
    end;
}
"#;

/// `git diff` of the working tree against HEAD in `dir` as a plain `diff -u`
/// text: the `diff --git`, `index` and file-mode lines dropped, so the `---`
/// and `+++` headers alone name each file (and can be respelled).
fn plain_diff(dir: &Path) -> String {
    let out = crate::git::run(dir, &["diff", "--no-color", "--no-ext-diff"]);
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .filter(|l| {
            ![
                "diff --git ",
                "index ",
                "deleted file mode ",
                "new file mode ",
            ]
            .iter()
            .any(|p| l.starts_with(p))
        })
        .map(|l| format!("{l}\n"))
        .collect()
}

/// `text` with its one `from` replaced by `to` (asserted to occur once, so a
/// respelling never silently does nothing).
fn respell(text: &str, from: &str, to: &str) -> String {
    assert_eq!(text.matches(from).count(), 1, "one {from:?} in: {text}");
    text.replace(from, to)
}

/// `alsem impact <ws> --base HEAD --diff <diff> --no-tests --format json
/// <extra>`, the cache in the test's own folder (exit 0 or 2).
fn impact_diff(r: &Repo, ws: &Path, diff: &str, extra: &[&str]) -> Value {
    let p = r.dir.path().join("change.diff");
    std::fs::write(&p, diff).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("impact")
        .arg(ws)
        .args(["--base", "HEAD", "--diff"])
        .arg(&p)
        .args(["--no-tests", "--format", "json"])
        .args(extra)
        .env("AL_SEM_IMPACT_BASE_CACHE", r.cache())
        .output()
        .expect("spawn alsem");
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        matches!(out.status.code(), Some(0 | 2)),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"))
}

/// What a before/after answer says, without its timings, cache block or the
/// input's spelling: per root its id, display, status and delta; the deleted
/// routines; the behavior counts; the base side's pre-image mismatches and
/// refusal.
fn delta_view(v: &Value) -> Value {
    let roots: Vec<Value> = v["roots"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            serde_json::json!({
                "stableId": r["stableId"],
                "display": r["display"],
                "status": r["status"],
                "delta": r["delta"],
            })
        })
        .collect();
    serde_json::json!({
        "roots": roots,
        "deleted": v["deleted"],
        "behavior": v["behavior"],
        "preimageMismatches": v["base"]["preimageMismatches"],
        "notComputed": v["base"]["notComputed"],
    })
}

/// #363 A8b (I1, sol r2, Opus r2 N2). `impact --base --diff` with ABSOLUTE
/// headers (`---` and `+++` both `<ws-abs>/src/Core.al`), cache off
/// (`--no-base-cache`, so every run builds its base).
/// (i) A diff that deletes `Gone`, a routine only the base has (so the
/// working tree's roots, passed as `--root-id`, cannot supply it): the delta
/// view (each root with its delta, `deleted`, the behavior counts, no
/// mismatch) equals the relative-header run's, which deletes `Gone`.
/// (ii) That diff with one pre-image line the base does not have: refused with
/// the relative run's pre-image mismatch, the file named as the diff spells it.
///
/// Mutation: `base_side` passes no `--path-anchor` (the base run on the copy
/// gets the copy's own anchors) -> (i) `Gone` and its delta are missing, (ii)
/// no mismatch is reported and the delta is computed.
#[test]
fn absolute_headers_map_on_both_sides_of_a_base() {
    let r = repo(BASE_GONE);
    r.write("src/Core.al", GONE_REMOVED);
    let rel = plain_diff(&r.ws());
    let abs_path = r.ws().join("src/Core.al").to_string_lossy().into_owned();
    let abs = respell(
        &respell(&rel, "--- a/src/Core.al\n", &format!("--- {abs_path}\n")),
        "+++ b/src/Core.al\n",
        &format!("+++ {abs_path}\n"),
    );
    let off = ["--no-base-cache"];

    // (i)
    let want = impact_diff(&r, &r.ws(), &rel, &off);
    assert_eq!(want["base"]["cache"]["status"], "off", "{:#}", want["base"]);
    let deleted = want["deleted"].as_array().unwrap();
    assert_eq!(deleted.len(), 1, "precondition: {want:#}");
    assert_eq!(deleted[0]["display"], "Codeunit \"FX Core\"::Gone");
    let got = impact_diff(&r, &r.ws(), &abs, &off);
    assert_eq!(got["base"]["cache"]["status"], "off", "{:#}", got["base"]);
    assert_eq!(delta_view(&got), delta_view(&want), "{got:#}");

    // (ii)
    let (old, new) = ("-        One.Delete();\n", "-        One.Insert();\n");
    for (diff, file) in [
        (respell(&rel, old, new), "src/Core.al"),
        (respell(&abs, old, new), abs_path.as_str()),
    ] {
        let v = impact_diff(&r, &r.ws(), &diff, &off);
        assert_eq!(
            v["base"]["notComputed"],
            format!(
                "refused: the diff's pre-images do not match the comparison base in 1 file ({file})"
            ),
            "{diff}: {:#}",
            v["base"]
        );
    }
}

/// A8d's `src/A.al`: `Keep` commits.
const KEEP: &str = r#"codeunit 50811 "FX Keep"
{
    procedure Keep()
    begin
        Commit();
    end;
}
"#;

/// A8d's `src/B.al`, deleted by the change: `Gone` deletes from FX One.
const GONE_FILE: &str = r#"codeunit 50812 "FX Gone"
{
    procedure Gone()
    var
        One: Record "FX One";
    begin
        One.Delete();
    end;
}
"#;

/// #363 A8d (sol r3, Opus r3 I-A). The base cache key holds `rel`, the
/// workspace's path below the diff's root: one diff text maps differently in
/// two layouts. The workspace is `Cloud` below the git top; the diff changes
/// `src/A.al` (`Keep`, the same file under either root) and deletes the file
/// `Cloud/src/B.al` (`Gone`). Run warm (one cache folder) first with
/// `--diff-root <ws>` (`rel` empty: `Cloud/src/B.al` names no file, nothing
/// is deleted), then with the git-top default (`rel` = `Cloud`: it names
/// `src/B.al`, so `Gone` is deleted). Each warm run's delta view equals its
/// own cold run's (`--no-base-cache`); the second warm run finds the first's
/// entry (`partial`, its diff not known) and builds the base again.
///
/// Fixture: spec A8d names `Cloud/src/posting.al` rooting `PostSalesDoc` on
/// the base side. That cannot go wrong through the cache: a cached base
/// answers only with a summary of every working-tree root, so a root the first
/// run lacked always rebuilds. Here both runs' working-tree roots are `Keep`,
/// and what depends on the layout is a base-only DELETED routine.
///
/// Mutation: `base_diff_key` drops `rel` -> the second warm run is a cache
/// `hit` on the first's base mapping: no `Gone` in `deleted`.
#[test]
fn the_base_cache_key_holds_the_workspaces_layout() {
    let r = Repo {
        dir: tempfile::tempdir().unwrap(),
    };
    let (top, ws) = (r.ws(), r.ws().join("Cloud"));
    r.write("Cloud/app.json", APP_JSON);
    r.write("Cloud/src/Tables.al", TABLES);
    r.write("Cloud/src/A.al", KEEP);
    r.write("Cloud/src/B.al", GONE_FILE);
    git(&top, &["init", "-q"]);
    git(&top, &["add", "."]);
    git(&top, &["commit", "-qm", "base"]);
    r.write(
        "Cloud/src/A.al",
        &KEEP.replace(
            "        Commit();\n",
            "        Commit();\n        Commit();\n",
        ),
    );
    std::fs::remove_file(ws.join("src/B.al")).unwrap();
    let diff = respell(
        &respell(
            &plain_diff(&top),
            "--- a/Cloud/src/A.al\n",
            "--- a/src/A.al\n",
        ),
        "+++ b/Cloud/src/A.al\n",
        "+++ b/src/A.al\n",
    );
    assert_eq!(
        diff.matches("Cloud/src/B.al").count(),
        1,
        "the deleted file keeps its git-top path: {diff}"
    );
    let ws_s = ws.to_str().unwrap();
    let below_ws = ["--diff-root", ws_s];

    // The cold runs: each layout's own answer.
    let cold_ws = impact_diff(
        &r,
        &ws,
        &diff,
        &[below_ws[0], below_ws[1], "--no-base-cache"],
    );
    let cold_top = impact_diff(&r, &ws, &diff, &["--no-base-cache"]);
    assert_eq!(
        cold_ws["deleted"],
        serde_json::json!([]),
        "precondition: {cold_ws:#}"
    );
    let deleted = cold_top["deleted"].as_array().unwrap();
    assert_eq!(deleted.len(), 1, "precondition: {cold_top:#}");
    assert_eq!(deleted[0]["display"], "Codeunit \"FX Gone\"::Gone");

    // Warm, in that order, one cache folder.
    let warm_ws = impact_diff(&r, &ws, &diff, &below_ws);
    assert_eq!(
        warm_ws["base"]["cache"]["status"], "miss",
        "{:#}",
        warm_ws["base"]
    );
    assert_eq!(delta_view(&warm_ws), delta_view(&cold_ws), "{warm_ws:#}");
    let warm_top = impact_diff(&r, &ws, &diff, &[]);
    let cache = &warm_top["base"]["cache"];
    assert_eq!(cache["status"], "partial", "{cache:#}");
    assert_eq!(cache["diffKnown"], false, "{cache:#}");
    assert_eq!(delta_view(&warm_top), delta_view(&cold_top), "{warm_top:#}");
}

/// #363 (Opus code r1 M2). For a diff holding an absolute path the base cache
/// key holds the anchors, at the call site: the same text and `rel` map
/// differently under another set of anchors. The repo is also reached through
/// a symlink `<t2>/link` -> the git top; the diff deletes the file spelled
/// `<t2>/link/Cloud/src/B.al`. Run from the real path (anchors: the real path)
/// that names no file, so nothing is deleted; run through the link (anchors:
/// the link and the real path) it names `src/B.al`, so `Gone` is deleted.
/// Warm, real path first: the link run must not reuse the first entry's
/// mapping; its delta view equals its own cold run's.
///
/// Mutation: the call site passes no anchors to `base_diff_key` -> the link
/// run is a cache `hit` on the real-path mapping: no `Gone` in `deleted`.
#[cfg(unix)]
#[test]
fn the_base_cache_key_holds_the_anchors_of_an_absolute_diff() {
    let r = Repo {
        dir: tempfile::tempdir().unwrap(),
    };
    let (top, ws) = (r.ws(), r.ws().join("Cloud"));
    r.write("Cloud/app.json", APP_JSON);
    r.write("Cloud/src/Tables.al", TABLES);
    r.write("Cloud/src/A.al", KEEP);
    r.write("Cloud/src/B.al", GONE_FILE);
    git(&top, &["init", "-q"]);
    git(&top, &["add", "."]);
    git(&top, &["commit", "-qm", "base"]);
    r.write(
        "Cloud/src/A.al",
        &KEEP.replace(
            "        Commit();\n",
            "        Commit();\n        Commit();\n",
        ),
    );
    std::fs::remove_file(ws.join("src/B.al")).unwrap();
    let t2 = tempfile::tempdir().unwrap();
    let link = t2.path().join("link");
    std::os::unix::fs::symlink(&top, &link).unwrap();
    let link_ws = link.join("Cloud");
    let diff = respell(
        &respell(
            &respell(
                &plain_diff(&top),
                "--- a/Cloud/src/A.al\n",
                "--- a/src/A.al\n",
            ),
            "+++ b/Cloud/src/A.al\n",
            "+++ b/src/A.al\n",
        ),
        "--- a/Cloud/src/B.al\n",
        &format!("--- {}/src/B.al\n", link_ws.to_str().unwrap()),
    );

    // The cold runs: each spelling's own answer.
    let cold_real = impact_diff(&r, &ws, &diff, &["--no-base-cache"]);
    let cold_link = impact_diff(&r, &link_ws, &diff, &["--no-base-cache"]);
    assert_eq!(
        cold_real["deleted"],
        serde_json::json!([]),
        "precondition: {cold_real:#}"
    );
    let deleted = cold_link["deleted"].as_array().unwrap();
    assert_eq!(deleted.len(), 1, "precondition: {cold_link:#}");
    assert_eq!(deleted[0]["display"], "Codeunit \"FX Gone\"::Gone");

    // Warm, in that order, one cache folder.
    let warm_real = impact_diff(&r, &ws, &diff, &[]);
    assert_eq!(
        delta_view(&warm_real),
        delta_view(&cold_real),
        "{warm_real:#}"
    );
    let warm_link = impact_diff(&r, &link_ws, &diff, &[]);
    let cache = &warm_link["base"]["cache"];
    assert_ne!(cache["status"], "hit", "{cache:#}");
    assert_eq!(
        delta_view(&warm_link),
        delta_view(&cold_link),
        "{warm_link:#}"
    );
}

/// `(kind, normalizedStableId)` of the schema findings of a findings list.
fn schema_findings(findings: &Value) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = findings
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["category"] == "schema")
        .map(|f| {
            (
                f["kind"].as_str().unwrap().to_string(),
                f["subject"]["normalizedStableId"]
                    .as_str()
                    .unwrap()
                    .to_string(),
            )
        })
        .collect();
    v.sort();
    v
}

/// B-9: impact's schema findings are `alsem diff <base> <new> --format
/// json`'s (one shared engine), the table key passes included: a key's
/// fields changed, a key added, a field added and a field's type changed.
///
/// Break: drop the key passes from `diff_schema` → the key findings vanish
/// from both, and the hand-stated list fails.
#[test]
fn b9_schema_findings_are_alsem_diffs_keys_included() {
    let r = repo(BASE_POST);
    // The base, as a plain folder for `alsem diff`: its files, never `.git`
    // (TLS-257: git may still be writing there). A FILE at `old/.git` makes a
    // copy that descends into `.git` fail every time, on any OS and as any
    // user: it cannot make that folder (sol r1, r2).
    let old = r.dir.path().join("old");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join(".git"), "not a folder").unwrap();
    crate::copy_dir(&r.ws().join("src"), &old.join("src"));
    std::fs::copy(r.ws().join("app.json"), old.join("app.json")).unwrap();
    std::fs::remove_file(old.join(".git")).unwrap();
    r.write(
        "src/Tables.al",
        &TABLES
            .replace(
                "        field(2; Qty; Decimal) { }\n",
                "        field(2; Qty; Integer) { }\n        field(3; Note; Text[50]) { }\n",
            )
            .replace(
                "        key(PK; \"No.\") { Clustered = true; }\n",
                "        key(PK; \"No.\", Qty) { Clustered = true; }\n        key(ByNote; Note) { }\n",
            ),
    );
    r.write(
        "src/Core.al",
        &BASE_POST.replace("Commit();", "Commit();\n        Commit();"),
    );
    let v = impact(&r, &[]);
    let mine = schema_findings(&v["schemaChanges"]["findings"]);
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["diff"])
        .arg(&old)
        .arg(r.ws())
        .args(["--format", "json"])
        .output()
        .unwrap();
    let d: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    let theirs = schema_findings(&d["payload"]["findings"]);
    assert_eq!(mine, theirs);
    let t = "7d3c1a20-5b8e-4f61-9a2d-0c4e6b1f8a01:Table:50800";
    assert_eq!(
        mine,
        vec![
            ("table-field-added".to_string(), format!("{t}#3")),
            ("table-field-type-narrowed".to_string(), format!("{t}#2")),
            ("table-key-added".to_string(), format!("{t}#K1")),
            ("table-key-fields-changed".to_string(), format!("{t}#K0")),
        ]
    );
}

/// The dependency declaration changed: the label says so and the base
/// block names the change.
#[test]
fn a_changed_dependency_declaration_is_named() {
    let r = repo(BASE_POST);
    r.write(
        "app.json",
        &APP_JSON.replace(
            "\"idRanges\"",
            "\"dependencies\": [{\"id\": \"cccccccc-0001-0000-0000-000000000001\", \"name\": \"Dep\", \"publisher\": \"x\", \"version\": \"1.0.0.0\"}],\n  \"idRanges\"",
        ),
    );
    r.write(
        "src/Core.al",
        &BASE_POST.replace("Commit();", "Commit();\n        Commit();"),
    );
    let v = impact(&r, &[]);
    let changed = v["base"]["dependencyDeclarationChanged"]
        .as_array()
        .unwrap();
    assert_eq!(changed.len(), 1, "{:#}", v["base"]);
    assert!(changed[0].as_str().unwrap().starts_with("added Dep"));
}

/// TLS-114 (sol r2): untracked files whose names hold an LF and a TAB are
/// read under their own names: each one's new routine is a root, and the
/// accounting names each file exactly. The synthetic diff header quotes such
/// a name the way git does; written raw, an LF split the header and a TAB
/// ended the name, so the lines went to another path. Linux: macOS and
/// Windows refuse such names or the tools around them.
///
/// DISCRIMINATION (2026-11-25): `new_file_section` writing the raw name
/// (`format!("a/{}", lossy)`) instead of `quoted_path` fails (no root
/// `LfProc`); restored, passes.
#[cfg(target_os = "linux")]
#[test]
fn untracked_names_with_lf_and_tab_resolve_to_their_routines() {
    let r = repo(BASE_POST);
    r.write(
        "src/a\nb.Codeunit.al",
        "codeunit 50811 \"FX Lf\"\n{\n    procedure LfProc()\n    begin\n        Message('lf');\n    end;\n}\n",
    );
    r.write(
        "src/c\td.Codeunit.al",
        "codeunit 50812 \"FX Tab\"\n{\n    procedure TabProc()\n    begin\n        Message('tab');\n    end;\n}\n",
    );
    let v = impact(&r, &[]);
    assert_eq!(
        v["comparison"]["layers"]["untracked"],
        serde_json::json!(["src/a\nb.Codeunit.al", "src/c\td.Codeunit.al"])
    );
    root(&v, "LfProc");
    root(&v, "TabProc");
    let files: Vec<&str> = v["input"]["accounting"]["files"]
        .as_array()
        .unwrap_or_else(|| panic!("no accounting: {v:#}"))
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    assert!(files.contains(&"src/a\nb.Codeunit.al"), "{files:?}");
    assert!(files.contains(&"src/c\td.Codeunit.al"), "{files:?}");
}

/// ENG-482 (Fable r1 P3-5): a new `Truncate` of a table with a delete-event
/// subscriber is one change: its own key (`error|error-implicit|truncate-subscribed`)
/// explains its cone row (`ERROR_IMPLICIT|truncate-subscribed`, `delta::cone_twin`),
/// so the cone row is not listed again.
#[test]
fn eng482_a_new_truncate_error_is_one_change() {
    const BASE: &str = r#"codeunit 50840 "FX Truncate"
{
    [EventSubscriber(ObjectType::Table, Database::"FX One", 'OnAfterDeleteEvent', '', false, false)]
    local procedure AfterDelete(var Rec: Record "FX One"; RunTrigger: Boolean)
    begin
    end;

    procedure Wipe()
    var
        R: Record "FX One";
    begin
    end;
}
"#;
    let empty = "    begin\n    end;\n}\n";
    assert_eq!(BASE.matches(empty).count(), 1, "Wipe's body only");
    let r = repo(BASE);
    r.write(
        "src/Core.al",
        &BASE.replace(empty, "    begin\n        R.Truncate();\n    end;\n}\n"),
    );
    let v = impact(&r, &[]);
    let wipe = root(&v, "Wipe");
    let keys = |side: &str| -> Vec<String> {
        wipe["delta"][side]
            .as_array()
            .unwrap_or_else(|| panic!("no delta {side}: {wipe:#}"))
            .iter()
            .filter_map(|c| c["key"].as_str().map(str::to_string))
            .collect()
    };
    assert!(
        keys("own").contains(&"error|error-implicit|truncate-subscribed".to_string()),
        "{wipe:#}"
    );
    assert!(
        !keys("cone").contains(&"ERROR_IMPLICIT|truncate-subscribed".to_string()),
        "the own key explains its cone row: {wipe:#}"
    );
}

/// B2's CDO acceptance (`scripts/cdo-gate`, via `output_cdo`): `--base
/// bc3ccb18~5` on the pinned baseline (git is only read; the base copy and
/// the cache go to a temporary folder). Hand-checked against both commits'
/// source (2026-11-05):
/// - `CDO Ver. 2.0 Convert::ConvertTemplate`: base line 158
///   `EMailTemplateLine.Insert()` became line 160
///   `DocumentTemplateLine.Insert(true)`: a count-preserving table swap,
///   both tables shown;
/// - `CDO Azure Blob Storage::FileExists`: line 30 now calls `ResolvePath`;
/// - `Table CDO E-Mail Log::InitNewEntry`: its body moved into
///   `InitNewEntryCore` (added call) and no longer calls `SetTo`/`SetCc`/
///   `SetBcc` itself (removed calls);
/// - the base: 11 package files, the same on both sides, and app.json's
///   dependency versions 29 → 30 named;
/// - no routine's added and removed changes print alike (before the short
///   handles, `CDO eDocs Sending Profile Subs::ReportSupersededSend` read
///   `+ calls Codeunit CDO Log Management::CreateSkipLogEntries; - calls
///   Codeunit CDO Log Management::CreateSkipLogEntries`: two overloads);
/// - the default human answer (tests on) is at most 40 KiB, its routine
///   list folded with the hidden count (before: 46.5 KB with `--no-tests`).
///
/// TLS-249: one call (the default answer, tests on, as JSON); the human answer
/// is rendered from it by `--from-json`.
pub(crate) fn cdo_impact_base_ratchets() {
    let Some(ws) = crate::cdo::cdo_ws_or_enforce() else {
        return;
    };
    let cache = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_alsem"))
            .arg("impact")
            .arg(&ws)
            .args(args)
            .env("AL_SEM_IMPACT_BASE_CACHE", cache.path())
            .output()
            .unwrap()
    };
    // TLS-249 (owner, 2026-12-06): one call, the default answer (tests on) as
    // JSON; its human answer is rendered from it (`--from-json`). Until then
    // two calls computed it twice (a `--no-tests` JSON and the human answer).
    let out = run(&["--base", "bc3ccb18~5", "--format", "json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).expect("utf8");
    let v: Value = serde_json::from_str(&text).expect("al-sem.impact JSON");
    let dir = tempfile::tempdir().unwrap();
    let saved = crate::cli_impact::keep_answer(dir.path(), "base.json", &text);
    assert!(v["base"]["notComputed"].is_null(), "{:#}", v["base"]);
    assert_eq!(
        v["base"]["environment"]["packages"]
            .as_array()
            .unwrap()
            .len(),
        11
    );
    assert_eq!(v["base"]["packagesRead"]["same"], true);
    assert_eq!(
        v["base"]["dependencyDeclarationChanged"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
    // Every root of that name (an overloaded name has one per overload).
    let changes = |name: &str| -> Vec<(String, String)> {
        v["roots"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| {
                // V3 §2.1: an overloaded name carries its parameter types.
                r["display"].as_str().is_some_and(|d| {
                    d.ends_with(&format!("::{name}")) || d.contains(&format!("::{name}("))
                }) && r["delta"]["own"].is_array()
            })
            .flat_map(own)
            .collect()
    };
    let convert = changes("ConvertTemplate");
    for want in [
        (
            "removed",
            "write CDO E-Mail Template Line Insert (physical)",
        ),
        (
            "added",
            "write CDO Document Template Line Insert (physical)",
        ),
    ] {
        assert!(
            convert.contains(&(want.0.to_string(), want.1.to_string())),
            "{convert:?}"
        );
    }
    assert_eq!(
        changes("FileExists"),
        pairs(&[(
            "added",
            "calls Codeunit \"CDO Azure Blob Storage\"::ResolvePath"
        )])
    );
    let init = changes("InitNewEntry");
    for want in [
        ("added", "calls Table \"CDO E-Mail Log\"::InitNewEntryCore"),
        ("removed", "calls Table \"CDO E-Mail Log\"::SetTo"),
        ("removed", "calls Table \"CDO E-Mail Log\"::SetCc"),
        ("removed", "calls Table \"CDO E-Mail Log\"::SetBcc"),
    ] {
        assert!(
            init.contains(&(want.0.to_string(), want.1.to_string())),
            "{init:?}"
        );
    }
    // Two overloads never print alike (a label names each by its handle).
    let mut alike: Vec<String> = Vec::new();
    for r in v["roots"].as_array().unwrap() {
        let own = r["delta"]["own"].as_array().cloned().unwrap_or_default();
        let mut seen = std::collections::BTreeMap::new();
        for c in &own {
            let (ch, label) = (c["change"].as_str().unwrap(), c["label"].as_str().unwrap());
            if let Some(other) = seen.insert(label.to_string(), ch.to_string())
                && other != ch
            {
                alike.push(format!("{}: {label}", r["display"]));
            }
        }
    }
    assert!(alike.is_empty(), "added and removed print alike: {alike:?}");

    let (human, err, code) = crate::cli_impact::from_json(&saved);
    assert_cdo_base_human(&human, &err, code, v["roots"].as_array().unwrap().len());
}

/// The base's default human answer (tests on, as MCP's): exit 0, under the
/// MCP tool's 40 KiB inline cap, folded with the routines it hides counted,
/// and the base line stated.
pub(crate) fn assert_cdo_base_human(human: &str, err: &str, code: i32, roots: usize) {
    assert_eq!(code, 0, "{err}");
    assert!(human.len() <= 40 * 1024, "{} bytes", human.len());
    let shown = human
        .lines()
        .find_map(|l| {
            l.rsplit_once("; first ")
                .and_then(|(_, n)| n.trim_end_matches(':').parse::<usize>().ok())
        })
        .unwrap_or_else(|| panic!("a folded routine list: {human}"));
    assert!(
        human.contains(&format!("  … +{} routines (", roots - shown)),
        "{human}"
    );
    // The base line itself: the assumptions line says the same words (TLS-249's
    // proof found the old `contains` passing on it with the base line gone).
    assert!(
        human.lines().any(|l| l.starts_with("base ")
            && l.contains(" analyzed under the current dependency environment (packages: ")),
        "the base line: {human}"
    );
}
