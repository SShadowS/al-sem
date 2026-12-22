//! ENG-909: what runs before an `if` is paired with what runs in an arm that always leaves: with
//! the condition true, both run. The other way round (the earlier op in the leaving arm, the later
//! one after it) no run does both.

use std::process::Command;

const SOURCE: &str = r#"codeunit 50909 "Leaving Arm"
{
    procedure CommitInLeavingArm(B: Boolean)
    var
        C: HttpClient;
        R: HttpResponseMessage;
    begin
        C.Get('https://example.com', R);
        if B then begin
            Commit();
            exit;
        end;
    end;

    procedure CommitInLeavingCase(N: Integer)
    var
        C: HttpClient;
        R: HttpResponseMessage;
    begin
        C.Get('https://example.com', R);
        case N of
            0:
                begin
                    Commit();
                    exit;
                end;
        end;
    end;

    procedure RequestInLeavingArm(B: Boolean)
    var
        C: HttpClient;
        R: HttpResponseMessage;
    begin
        if B then begin
            C.Get('https://example.com', R);
            exit;
        end;
        Commit();
    end;
}
"#;

/// The labels of each effect of `routine`, one list per effect.
fn labels(ws: &str, routine: &str) -> Vec<Vec<String>> {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["digest", ws, "--routine", routine])
        .args(["--single-app", "--detail", "--compact=false"])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
    let doc = crate::as_v3(doc);
    let effects = doc["payload"]["entries"][0]["effects"]
        .as_array()
        .expect("effects");
    assert!(!effects.is_empty(), "{routine} has effects");
    effects
        .iter()
        .map(|e| {
            let rows = e["scopedGuarantees"].as_array().into_iter().flatten();
            rows.filter_map(|g| g["label"].as_str().map(str::to_string))
                .collect()
        })
        .collect()
}

#[test]
fn a_request_is_paired_with_a_commit_in_a_later_arm_that_leaves() {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"c0c00909-0000-4000-8000-000000000909","name":"Leaving","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("LeavingArm.Codeunit.al"), SOURCE).unwrap();
    let ws = t.path().to_str().unwrap();
    for (routine, paired) in [
        ("CommitInLeavingArm", true),
        ("CommitInLeavingCase", true),
        ("RequestInLeavingArm", false),
    ] {
        let found = labels(ws, &format!("Leaving Arm::{routine}"));
        assert_eq!(
            found
                .iter()
                .filter(|e| e.iter().any(|l| l == "EXTERNAL_IO_BEFORE_COMMIT"))
                .count(),
            if paired { 2 } else { 0 },
            "{routine}, on the request and on the commit: {found:?}"
        );
    }
}
