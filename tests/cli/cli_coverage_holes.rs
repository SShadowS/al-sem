//! ENG-283: every call-site hole lowers the coverage record, and `prove`,
//! `impact` and `diff` agree on it.
//!
//! One inline workspace pair (no fixture directory, so no golden family and no
//! fixture count). In `old` every `SendX` raises `OnBeforeSend` through
//! `Helper.Raise`. In `new` each one loses that call. Two controls have no
//! hole: `SendA` (an empty body) and `SendG` (`Modify` on a `RecordRef`: the
//! program has no table trigger or table-event subscriber that the write could
//! run, so it is no hole, and all three commands say so). Every other one gets
//! exactly one hole of a different kind:
//!
//! | routine | hole in `new` | coverage reason |
//! |---------|---------------|-----------------|
//! | SendB | `NoSuchProc();` beside a builtin `Message` | `unresolved-call` |
//! | SendF | a method call on a `Variant` | `dynamic-dispatch` |
//! | SendD | `Codeunit.Run(Id)` | `object-run-unresolved` |
//! | SendR | `Codeunit.Run` of a codeunit that is not loaded | `object-run-unresolved` |
//! | SendE | an interface call | `interface-open-world` |
//! | SendC | a call into a codeunit that is not loaded | `external-target` |
//! | SendH | `Deep()`, whose body has the unresolved call | rolled up |
//!
//! An unresolved object run also carries an uncertainty edge (`dynamic-dispatch`
//! for SendD, `unresolved-call` for SendR), so after ENG-283 its routine is in
//! its own `unknownTargets` through the one rule, with no object-run special
//! case.
//!
//! Before ENG-283 SendB, SendF and SendH read `complete`: `diff` said
//! `capability-lost` and impact's `analysis` said `complete` while `prove` said
//! `unknown`. The break for every test here: put the `is_callsite_local_kind`
//! filter back in `capability_cone::coverage_hole_reasons`.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

const APP_JSON: &str = r#"{"id":"28300000-0000-0000-0000-000000000283","name":"Coverage Holes","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{"from":50100,"to":50199}],"dependencies":[]}"#;

const EVENTS: &str = r#"codeunit 50100 "Hole Events"
{
    [IntegrationEvent(false, false)]
    procedure OnBeforeSend()
    begin
    end;
}

codeunit 50101 "Hole Helper"
{
    procedure Raise()
    var
        Ev: Codeunit "Hole Events";
    begin
        Ev.OnBeforeSend();
    end;
}

interface "Hole IGo"
{
    procedure Go();
}
"#;

const OLD_SEND: &str = r#"codeunit 50102 "Hole Send"
{
    procedure SendA()
    var H: Codeunit "Hole Helper";
    begin
        H.Raise();
    end;

    procedure SendB()
    var H: Codeunit "Hole Helper";
    begin
        H.Raise();
    end;

    procedure SendF(V: Variant)
    var H: Codeunit "Hole Helper";
    begin
        H.Raise();
    end;

    procedure SendD(Id: Integer)
    var H: Codeunit "Hole Helper";
    begin
        H.Raise();
    end;

    procedure SendR()
    var H: Codeunit "Hole Helper";
    begin
        H.Raise();
    end;

    procedure SendE(I: Interface "Hole IGo")
    var H: Codeunit "Hole Helper";
    begin
        H.Raise();
    end;

    procedure SendC()
    var H: Codeunit "Hole Helper";
    begin
        H.Raise();
    end;

    procedure SendG(var R: RecordRef)
    var H: Codeunit "Hole Helper";
    begin
        H.Raise();
    end;

    procedure SendH()
    var H: Codeunit "Hole Helper";
    begin
        H.Raise();
    end;
}
"#;

const NEW_SEND: &str = r#"codeunit 50102 "Hole Send"
{
    procedure SendA()
    begin
    end;

    procedure SendB()
    begin
        Message('sent');
        NoSuchProc();
    end;

    procedure SendF(V: Variant)
    begin
        V.Foo();
    end;

    procedure SendD(Id: Integer)
    begin
        Codeunit.Run(Id);
    end;

    procedure SendR()
    begin
        Codeunit.Run(Codeunit::"Hole Not Loaded");
    end;

    procedure SendE(I: Interface "Hole IGo")
    begin
        I.Go();
    end;

    procedure SendC()
    var Missing: Codeunit "Hole Not Loaded";
    begin
        Missing.DoIt();
    end;

    procedure SendG(var R: RecordRef)
    begin
        R.Modify();
    end;

    procedure SendH()
    begin
        Deep();
    end;

    local procedure Deep()
    begin
        NoSuchDeep();
    end;
}
"#;

/// Every routine that has a hole in `new`.
const HOLED: [&str; 7] = [
    "SendB", "SendF", "SendD", "SendR", "SendE", "SendC", "SendH",
];

/// The routines with no hole in `new`.
const CONTROLS: [&str; 2] = ["SendA", "SendG"];

fn side(root: &Path, name: &str, send: &str) -> PathBuf {
    let ws = root.join(name);
    std::fs::create_dir_all(ws.join("src")).expect("mkdir src");
    std::fs::write(ws.join("app.json"), APP_JSON).expect("write app.json");
    std::fs::write(ws.join("src/Events.al"), EVENTS).expect("write Events.al");
    std::fs::write(ws.join("src/Send.al"), send).expect("write Send.al");
    ws
}

fn pair() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let old = side(dir.path(), "old", OLD_SEND);
    let new = side(dir.path(), "new", NEW_SEND);
    (dir, old, new)
}

/// `alsem <args>` -> parsed stdout (exit 0 asserted).
fn alsem_json(args: &[&std::ffi::OsStr]) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .output()
        .expect("spawn alsem");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let code = out.status.code().unwrap_or(-1);
    assert_eq!(code, 0, "{args:?}: exit {code}, stderr {stderr}");
    let doc = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("{e}: {args:?}: stdout {stdout:?} stderr {stderr}"));
    crate::as_v3(doc)
}

fn os(s: &str) -> &std::ffi::OsStr {
    std::ffi::OsStr::new(s)
}

/// The new side's snapshot: routine display -> its coverage record.
fn coverage_by_name(ws: &Path) -> std::collections::HashMap<String, Value> {
    let doc = alsem_json(&[
        os("fingerprint"),
        ws.as_os_str(),
        os("--format"),
        os("json"),
        os("--deterministic"),
    ]);
    let p = &doc["payload"];
    let ids = p["identities"]["stableIds"].as_array().expect("stableIds");
    let names = p["identities"]["displayNames"]
        .as_array()
        .expect("displayNames");
    let name_of = |id: &str| {
        ids.iter()
            .position(|x| x == id)
            .and_then(|i| names[i].as_str())
            .unwrap_or(id)
            .to_string()
    };
    p["coverage"]
        .as_array()
        .expect("coverage")
        .iter()
        .map(|c| (name_of(c["subject"].as_str().expect("subject")), c.clone()))
        .collect()
}

/// The snapshot's coverage record: each hole routine is not `complete`, names
/// its reason, and is named in `unknownTargets` (the object runs too, which
/// were not named before ENG-283); the controls are `complete`. Break (the
/// filter back): SendB, SendF and SendH read `complete`, and SendD and SendR
/// are not in their own `unknownTargets`.
#[test]
fn eng283_every_hole_lowers_the_coverage_record() {
    let (_dir, _old, new) = pair();
    let cov = coverage_by_name(&new);
    let status = |n: &str| cov[n]["inheritedStatus"].as_str().unwrap_or("").to_string();
    let reasons = |n: &str| cov[n]["reasons"].to_string();
    let targets = |n: &str| cov[n]["unknownTargets"].to_string();
    let mut failures = Vec::new();
    for n in CONTROLS {
        if status(n) != "complete" {
            failures.push(format!("control {n}: {}", cov[n]));
        }
    }
    for n in HOLED {
        if status(n) == "complete" {
            failures.push(format!("{n}: complete: {}", cov[n]));
        }
    }
    for (n, reason) in [
        ("SendB", "unresolved-call"),
        ("SendF", "dynamic-dispatch"),
        ("SendD", "object-run-unresolved"),
        ("SendR", "object-run-unresolved"),
        ("SendH", "unresolved-call"),
    ] {
        if !reasons(n).contains(reason) {
            failures.push(format!("{n}: no reason {reason}: {}", cov[n]));
        }
    }
    // Each routine with a hole of its own is named by its own record's targets.
    let own_id = |n: &str| cov[n]["subject"].as_str().unwrap_or("").to_string();
    for n in ["SendB", "SendF", "SendD", "SendR"] {
        if !targets(n).contains(&own_id(n)) {
            failures.push(format!("{n}: not in its own unknownTargets: {}", cov[n]));
        }
    }
    if !targets("SendH").contains(&own_id("Deep")) {
        failures.push(format!("SendH: Deep not named: {}", cov["SendH"]));
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// The contract: for each routine, `diff`, `prove` and `impact` agree. A hole
/// routine gives `capability-lost-under-coverage`, prove `unknown`, impact's
/// analysis not `complete`; each control gives `capability-lost`, `no`,
/// `complete`. Break (the filter back): SendB/SendF/SendH give
/// `capability-lost` and `complete` while prove stays `unknown`.
#[test]
fn eng283_prove_impact_and_diff_agree() {
    let (_dir, old, new) = pair();

    let diff = alsem_json(&[
        os("diff"),
        old.as_os_str(),
        new.as_os_str(),
        os("--format"),
        os("json"),
        os("--deterministic"),
    ]);
    let lost_kind = |n: &str| -> Vec<String> {
        diff["payload"]["findings"]
            .as_array()
            .expect("findings")
            .iter()
            .filter(|f| f["subject"]["displayName"] == n && f["details"]["op"] == "publish")
            .map(|f| f["kind"].as_str().unwrap_or("").to_string())
            .collect()
    };

    let mut impact_args = vec![os("impact"), new.as_os_str()];
    for n in CONTROLS.into_iter().chain(HOLED) {
        impact_args.extend([os("--routine"), os(n)]);
    }
    impact_args.extend([
        os("--format"),
        os("json"),
        os("--single-app"),
        os("--no-tests"),
    ]);
    let impact = alsem_json(&impact_args);
    let analysis = |n: &str| -> String {
        impact["roots"]
            .as_array()
            .expect("roots")
            .iter()
            .find(|r| r["selector"].as_str().is_some_and(|s| s.ends_with(n)))
            .map(|r| r["effects"]["analysis"]["status"].to_string())
            .unwrap_or_else(|| format!("<no root {n}>"))
    };

    let prove = |n: &str| -> String {
        let doc = alsem_json(&[
            os("prove"),
            new.as_os_str(),
            os(n),
            os("publishes-event:OnBeforeSend"),
            os("--format"),
            os("json"),
        ]);
        doc["payload"]["result"]["answer"]
            .as_str()
            .unwrap_or("")
            .to_string()
    };

    let mut failures = Vec::new();
    for n in CONTROLS {
        let got = (lost_kind(n), prove(n), analysis(n));
        let want = (
            vec!["capability-lost".to_string()],
            "no".to_string(),
            "\"complete\"".to_string(),
        );
        if got != want {
            failures.push(format!("control {n}: {got:?}"));
        }
    }
    for n in HOLED {
        let got = (lost_kind(n), prove(n), analysis(n));
        let agree = got.0 == vec!["capability-lost-under-coverage".to_string()]
            && got.1 == "unknown"
            && got.2 != "\"complete\"";
        if !agree {
            failures.push(format!("{n}: (diff, prove, impact analysis) = {got:?}"));
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}
