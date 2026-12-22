//! Which operations of one loop the ordering labels take for "one after the other".
//!
//! ENG-948: an arm that ends in `break` or `continue` skips the rest of the pass.
//! ENG-938: else one pass of a loop runs in source order, as code outside a loop does.

use std::process::Command;

/// A row: the name, the statements, whether a write is reported open at the request, and whether
/// the request is reported as followed by a commit.
type Row = (&'static str, &'static str, bool, bool);

/// An app with one procedure per row (name, statements). `S` writes, `G` is a request, `C` commits.
fn workspace(rows: &[(&str, &str)]) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"c0c00938-0000-4000-8000-000000000938","name":"Loops","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    let mut source = String::from(
        "table 50938 \"Loop Log\" { fields { field(1; \"Entry No.\"; Integer) { } } }\n\
         codeunit 50938 \"Loop Order\"\n{\n",
    );
    for (name, body) in rows {
        let body = body
            .replace("S;", "L.Insert();")
            .replace("G;", "H.Get('https://example.com', R);")
            .replace("until G", "until H.Get('https://example.com', R);")
            .replace("if G ", "if H.Get('https://example.com', R) ")
            .replace("C;", "Commit();");
        source += &format!(
            "procedure {name}(A: Boolean; B: Boolean; N: Integer)\n\
             var L: Record \"Loop Log\"; H: HttpClient; K: HttpContent; R: HttpResponseMessage; I: Integer; J: Integer;\n\
             begin\n{body}\nend;\n"
        );
    }
    std::fs::write(t.path().join("LoopOrder.Codeunit.al"), source + "}\n").unwrap();
    t
}

/// The effect types and the labels of each procedure.
fn digest(rows: &[(&str, &str)]) -> Vec<Vec<String>> {
    let t = workspace(rows);
    let mut found = Vec::new();
    for (name, _) in rows {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args(["digest", t.path().to_str().unwrap()])
            .args(["--routine", &format!("Loop Order::{name}")])
            .args(["--single-app", "--detail", "--compact=false"])
            .env("RUST_LOG", "off")
            .output()
            .expect("spawn alsem");
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "{name}: {err}");
        let doc = crate::as_v3(serde_json::from_slice(&out.stdout).expect("json"));
        let effects = doc["payload"]["entries"][0]["effects"].as_array().unwrap();
        let labels = effects
            .iter()
            .flat_map(|e| e["scopedGuarantees"].as_array().into_iter().flatten())
            .map(|g| format!("{} {}", text(&g["label"]), text(&g["scope"])));
        let types = effects.iter().map(|e| text(&e["type"]).to_string());
        found.push(types.chain(labels).collect());
    }
    found
}

fn text(v: &serde_json::Value) -> &str {
    v.as_str().unwrap()
}

/// Whether `label` is given, by both places that decide it: for the routine, and for the root.
fn pending(label: &str, words: &[String]) -> bool {
    let [routine, root] = ["owning-routine", "root"]
        .map(|scope| words.iter().any(|w| *w == format!("{label} {scope}")));
    assert_eq!(
        routine, root,
        "{label} in the routine, at the root: {words:?}"
    );
    root
}

fn check(rows: &[Row]) {
    let bodies: Vec<_> = rows.iter().map(|r| (r.0, r.1)).collect();
    let mut wrong = Vec::new();
    for ((name, body, open, paired), words) in rows.iter().zip(digest(&bodies)) {
        let has = |w: &str| words.iter().any(|x| x == w);
        // The request and the commit are both read, whatever is said about them.
        assert!(has("HTTP") && has("COMMIT"), "{name}: {words:?}");
        let found = (
            pending("WRITE_PENDING_AT_EXTERNAL_IO", &words),
            words
                .iter()
                .any(|w| w.starts_with("EXTERNAL_IO_BEFORE_COMMIT ")),
        );
        if found != (*open, *paired) {
            wrong.push(format!("{name}: (open, paired) is {found:?} for\n{body}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// ENG-948: `break` skips the `until`, `continue` goes to it. A request in the `until` or after the
/// loop is not in the loop's own frame, so a commit of only some passes still closes the write
/// there: those rows change with ENG-969.
#[test]
fn a_break_skips_the_until_and_a_continue_does_not() {
    check(&[
        (
            "CommitThenBreak",
            "S; repeat if A then begin C; break; end; until G",
            true,
            false,
        ),
        (
            "CommitThenBreakInACase",
            "S; repeat case N of 1: begin C; break; end; end; until G",
            true,
            false,
        ),
        (
            "CommitThenBreakOrExit",
            "S; repeat if A then begin C; if B then break else exit; end; until G",
            true,
            false,
        ),
        (
            "CommitThenBreakOrContinue",
            "S; repeat if A then begin C; if B then break else continue; end; until G",
            false,
            false,
        ),
        (
            "CommitThenContinue",
            "S; repeat if A then begin C; continue; end; until G",
            false,
            false,
        ),
        (
            "CommitThenMaybeBreak",
            "S; repeat if A then begin C; if B then break; end; until G",
            false,
            false,
        ),
        (
            "BreakOfAnInnerLoop",
            "S; repeat for I := 1 to N do if A then begin C; break; end; until G",
            false,
            false,
        ),
        (
            "BreakThenAfterTheLoop",
            "S; repeat if A then begin C; break; end; until B; G;",
            false,
            false,
        ),
        // What counts is the way out after the commit, not one before it.
        (
            "ContinueThenCommitBreak",
            "S; repeat if A then begin if B then continue; C; break; end; until G",
            true,
            false,
        ),
        (
            "ContinueThenCommitExit",
            "S; repeat if A then begin if B then continue; C; exit; end; until G",
            true,
            false,
        ),
        (
            "ContinueInTheBody",
            "S; repeat if A then continue; C; break; until G",
            true,
            false,
        ),
        (
            "ContinueInTheBodyInALoop",
            "for I := 1 to N do begin S; repeat if A then continue; C; break; until G; end;",
            true,
            false,
        ),
        (
            "BreakOfAnInnerRepeat",
            "S; repeat repeat if A then begin C; break; end; until B; until G",
            false,
            false,
        ),
        (
            "CommitInALoopThenBreak",
            "S; repeat if A then begin repeat C; until B; break; end; until G",
            true,
            false,
        ),
        (
            "BreakInAWith",
            "S; repeat if A then begin C; with L do begin Init(); break; end; end; until G",
            true,
            false,
        ),
        (
            "CommitThenBreakOrError",
            "S; repeat if A then begin C; if B then break; Error('x'); end; until G",
            true,
            false,
        ),
        (
            "ContinueThenCommitBreakInABlock",
            "S; repeat if A then begin begin if B then continue; C; break; end; end; until G",
            true,
            false,
        ),
        // A `continue` that the run never gets to, or that belongs to an inner loop.
        (
            "ContinueAfterTheBreakingArm",
            "S; repeat if A then begin C; break; end; if B then continue; until G",
            true,
            false,
        ),
        (
            "ContinueOfAnInnerLoop",
            "S; repeat if A then begin for I := 1 to N do begin C; if B then continue; end; break; end; until G",
            true,
            false,
        ),
        (
            "BreakInAPreprocArm",
            "S; repeat\n#if X\nC; break;\n#else\nI := 1;\n#endif\nuntil G",
            true,
            false,
        ),
        (
            "BreakInACaseElse",
            "S; repeat case N of 1: S; else begin C; break; end; end; until G",
            true,
            false,
        ),
    ]);
}

/// ENG-938: a request and a commit of one pass are a pair, and a commit between a write and a
/// request closes the write. What an arm skips by `break`, `continue` or `exit` does neither.
#[test]
fn one_pass_of_a_loop_runs_in_source_order() {
    check(&[
        (
            "Straight",
            "for I := 1 to N do begin G; C; end;",
            false,
            true,
        ),
        ("InARepeat", "repeat G; C; until B;", false, true),
        (
            "WriteCommitRequest",
            "for I := 1 to N do begin S; C; G; end;",
            false,
            false,
        ),
        (
            "WriteRequestCommit",
            "for I := 1 to N do begin S; G; C; end;",
            true,
            true,
        ),
        // Whoever gets to the request has committed.
        (
            "ContinueBeforeCommit",
            "for I := 1 to N do begin S; if A then continue; C; G; end;",
            false,
            false,
        ),
        (
            "ExitBeforeCommit",
            "for I := 1 to N do begin S; if A then exit; C; G; end;",
            false,
            false,
        ),
        // Whoever gets to the request has not.
        (
            "CommitBreak",
            "for I := 1 to N do begin S; if A then begin C; break; end; G; end;",
            true,
            false,
        ),
        (
            "CommitContinue",
            "for I := 1 to N do begin S; if A then begin C; continue; end; G; end;",
            true,
            false,
        ),
        (
            "CommitExit",
            "for I := 1 to N do begin S; if A then begin C; exit; end; G; end;",
            true,
            false,
        ),
        (
            "CommitInALoopThenBreakBeforeRequest",
            "for I := 1 to N do begin S; if A then begin for J := 1 to N do C; break; end; G; end;",
            true,
            false,
        ),
        // The request is reached only when the inner loop runs no pass.
        (
            "ALoopThatAlwaysExits",
            "for I := 1 to N do begin S; for J := 1 to N do begin C; exit; end; G; end;",
            true,
            false,
        ),
        // Most passes get to the request without a commit.
        (
            "CommitEveryHundred",
            "for I := 1 to N do begin S; if I mod 100 = 0 then C; G; end;",
            true,
            false,
        ),
        // Every pass has committed, but the engine sees that only for a commit outside any arm
        // (ENG-969): the warning stays.
        (
            "CommitInBothArms",
            "for I := 1 to N do begin S; if A then begin C; end else begin C; end; G; end;",
            true,
            false,
        ),
        (
            "RequestThenMaybeCommit",
            "for I := 1 to N do begin G; if A then C; end;",
            false,
            true,
        ),
        (
            "RequestBreak",
            "for I := 1 to N do begin if A then begin G; break; end; C; end;",
            false,
            false,
        ),
        // A next pass may commit (ENG-968).
        (
            "RequestContinue",
            "for I := 1 to N do begin if A then begin G; continue; end; C; end;",
            false,
            false,
        ),
        (
            "RequestExit",
            "for I := 1 to N do begin if A then begin G; exit; end; C; end;",
            false,
            false,
        ),
        (
            "RequestInOneArm",
            "for I := 1 to N do if A then begin G; end else begin C; end;",
            false,
            false,
        ),
        // Whoever sends the request exits; the `break` before it changes nothing.
        (
            "ExitAfterABreak",
            "for I := 1 to N do if A then begin if B then break; G; exit; end; C;",
            false,
            false,
        ),
        (
            "ExitAfterAnInnerBreak",
            "for I := 1 to N do begin for J := 1 to N do begin G; break; end; exit; end; C;",
            false,
            false,
        ),
        // The error is trapped, so the run goes on.
        (
            "ErrorInALoopInAssertError",
            "asserterror begin for I := 1 to N do begin G; Error('x'); end; end; C;",
            false,
            true,
        ),
        (
            "ElseOfABreak",
            "for I := 1 to N do if A then begin if B then break else begin G; end; exit; end; C;",
            false,
            false,
        ),
        (
            "ConditionOfABreak",
            "for I := 1 to N do if A then begin if G then break; exit; end; C;",
            false,
            true,
        ),
        (
            "BreakBeforeARaise",
            "for I := 1 to N do if A then begin if B then begin G; if N = 1 then break; end; C; Error('x'); end;",
            false,
            true,
        ),
        // The `break` ends the loop, not the arm before it, nor the code after the loop.
        (
            "BothInTheBreakingArm",
            "for I := 1 to N do if A then begin G; C; break; end;",
            false,
            true,
        ),
        (
            "CommitAfterTheLoop",
            "for I := 1 to N do if A then begin G; break; end; C;",
            false,
            true,
        ),
        (
            "BreakOfTheInnerLoop",
            "for I := 1 to N do begin for J := 1 to N do if A then begin G; break; end; C; end;",
            false,
            true,
        ),
    ]);
}

/// ENG-938: a window (a page, a question) in a loop follows the same order.
#[test]
fn a_window_in_a_loop_follows_the_same_order() {
    let rows = [
        (
            "WindowClosed",
            "for I := 1 to N do begin S; C; if Confirm('x') then; end;",
            false,
        ),
        (
            "WindowOpen",
            "for I := 1 to N do begin S; if Confirm('x') then; C; end;",
            true,
        ),
        (
            "WindowAfterABreak",
            "for I := 1 to N do begin S; if A then begin C; break; end; if Confirm('x') then; end;",
            true,
        ),
        (
            "WindowAfterSomeCommits",
            "for I := 1 to N do begin S; if A then C; if Confirm('x') then; end;",
            true,
        ),
    ];
    let bodies: Vec<_> = rows.iter().map(|r| (r.0, r.1)).collect();
    let mut wrong = Vec::new();
    for ((name, _, open), words) in rows.iter().zip(digest(&bodies)) {
        if pending("WRITE_PENDING_AT_UI", &words) != *open {
            wrong.push(format!("{name}: open should be {open}: {words:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// ENG-938: d51 pairs a request with an error later in the same pass.
#[test]
fn d51_pairs_a_request_and_an_error_of_one_pass() {
    let t = workspace(&[
        (
            "ErrorAfterThePost",
            "for I := 1 to N do begin H.Post('u', K, R); if A then Error('x'); end;",
        ),
        (
            "PostThenContinue",
            "for I := 1 to N do begin if B then begin H.Post('u', K, R); continue; end; Error('x'); end;",
        ),
    ]);
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze", t.path().to_str().unwrap(), "--format", "json"])
        .args(["--detector", "d51-retry-side-effect-duplication"])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
    let routines: Vec<_> = doc["payload"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["primaryLocation"]["routineName"].as_str().unwrap())
        .collect();
    assert_eq!(routines, ["ErrorAfterThePost"]);
}
