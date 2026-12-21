//! ENG-798: `alsem diff` compares all the rights a routine needs on a target. A snapshot has one
//! row per right; diff kept the last row only, so a right gained or lost beside one that stayed
//! was not reported. The workspace is `tests/fixtures/configured-detectors` (see
//! `cli_eng762_configured_readers`), so a right may also be one only a configured workflow needs:
//! `PostIt` (the arm) calls `Deep.Work`, as `BothRoot` does by code. The sides are written by the
//! shipped binary.

use serde_json::Value;

use crate::cli_eng762_configured_readers::{ARM_CALL, TWO_CALLS, alsem, edited};

const INSERT: &str = "        DeepLog.Insert();\n";
const READ: &str = "        if DeepLog.FindFirst() then;\n";

/// `alsem diff`'s permission findings: (kind, subject, old rights, new rights, whether only a
/// configured workflow needs what changed), sorted.
fn rights(old: &str, new: &str) -> Vec<(String, String, String, String, bool)> {
    let doc: Value = serde_json::from_str(&alsem(&["diff", old, new, "--format", "json"])).unwrap();
    let mut got: Vec<_> = doc["payload"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["category"] == "permissions")
        .map(|f| {
            let text = |v: &Value| v.as_str().unwrap().to_string();
            let d = &f["details"];
            (
                text(&f["kind"]),
                text(&f["subject"]["displayName"]),
                d["oldRights"].to_string(),
                d["newRights"].to_string(),
                d["condition"] == "configuredDispatch",
            )
        })
        .collect();
    got.sort();
    got
}

/// `Work` reads and inserts "WF Deep Log", then only reads it, and the other way round: each
/// routine that needs the rights says which one it lost or gained.
#[test]
fn a_right_lost_or_gained_beside_one_that_stays_is_reported() {
    let both = format!("{INSERT}{READ}");
    let (_both, both) = edited(&[(INSERT, both.as_str())]);
    let (_read, read) = edited(&[(INSERT, READ)]);
    let want = |kind: &str, from: &str, to: &str| {
        let by_arm = ["ArmRoot", "ExecuteResponse", "HandleStep", "LoopArm"];
        let by_arm = by_arm.into_iter().chain(["LoopEvent", "OnStep"]);
        let by_code = ["BothRoot", "LoopBoth", "PostIt", "Work"];
        let mut v: Vec<_> = by_arm
            .map(|s| (s, true))
            .chain(by_code.map(|s| (s, false)))
            .map(|(s, arm)| {
                let text = str::to_string;
                (text(kind), text(s), text(from), text(to), arm)
            })
            .collect();
        v.sort();
        v
    };
    assert_eq!(
        rights(&both, &read),
        want("permission-rights-contracted", r#"["I","R"]"#, r#"["R"]"#)
    );
    assert_eq!(
        rights(&read, &both),
        want("permission-rights-expanded", r#"["R"]"#, r#"["I","R"]"#)
    );
}

/// `BothRoot` reads "WF Deep Log" by code on both sides. The mark is about the right that
/// changed: gained through the arm only, marked; gained beside one its code gains, not marked. A
/// right that stays while only an arm needs it from now on is no finding.
#[test]
fn the_mark_is_for_the_rights_that_changed() {
    let helpers = (
        "    procedure CommitIt()\n",
        "    procedure Peek()\n    var\n        DeepLog: Record \"WF Deep Log\";\n    begin\n        if DeepLog.FindFirst() then;\n    end;\n\n    procedure Touch()\n    var\n        DeepLog: Record \"WF Deep Log\";\n    begin\n        DeepLog.Modify();\n    end;\n\n    procedure CommitIt()\n",
    );
    let no_arm_write = (
        "        Deep.Work();\n        Deep.CommitIt();\n",
        "        Deep.CommitIt();\n",
    );
    let peek = format!("{ARM_CALL}        Deep.Peek();\n");
    let peek_touch = format!("{peek}        Deep.Touch();\n");
    let peek_work = format!("{peek}        Deep.Work();\n");
    let of_both_root = |old: &str, new: &str| -> Vec<(String, String, String, bool)> {
        rights(old, new)
            .into_iter()
            .filter(|(_, s, ..)| s == "BothRoot")
            .map(|(k, _, from, to, arm)| (k, from, to, arm))
            .collect()
    };
    let gained = |to: &str, arm: bool| {
        let kind = "permission-rights-expanded".to_string();
        vec![(kind, r#"["R"]"#.to_string(), to.to_string(), arm)]
    };

    let (_old, old) = edited(&[no_arm_write, helpers, (TWO_CALLS, peek.as_str())]);
    let (_arm, by_arm) = edited(&[helpers, (TWO_CALLS, peek.as_str())]);
    assert_eq!(of_both_root(&old, &by_arm), gained(r#"["I","R"]"#, true));
    let (_code, beside_code) = edited(&[helpers, (TWO_CALLS, peek_touch.as_str())]);
    assert_eq!(
        of_both_root(&old, &beside_code),
        gained(r#"["I","M","R"]"#, false)
    );
    let (_work, by_code) = edited(&[helpers, (TWO_CALLS, peek_work.as_str())]);
    let stays = of_both_root(&by_code, &by_arm);
    assert!(stays.is_empty(), "{stays:?}");
}
