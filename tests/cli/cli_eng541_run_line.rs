//! ENG-541: a run that lowered findings on a table that expects temporary records says so, in every
//! output format, also when `--min-severity` hides the findings; a run that lowered none does not.

use std::process::Command;

const LINE: &str = "1 finding is at info because its table's OnInsert refuses real records.";

fn workspace(guard: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{ "id": "11111111-0000-0000-0000-000000000541", "name": "E541", "publisher": "T",
  "version": "1.0.0.0", "idRanges": [{ "from": 50900, "to": 50999 }], "runtime": "14.0" }"#,
    )
    .unwrap();
    let source = format!(
        r#"table 50900 "E541 T"
{{
    fields
    {{
        field(1; "No."; Code[20]) {{ }}
        field(2; Amount; Decimal) {{ }}
    }}
    keys
    {{
        key(PK; "No.") {{ }}
        key(ByAmount; Amount) {{ }}
    }}
    trigger OnInsert()
    begin
        {guard}
    end;
}}
codeunit 50901 "E541 C"
{{
    procedure Walk(var R: Record "E541 T")
    begin
        if R.FindFirst() then
            repeat
            until R.Next() = 0;
    end;

    procedure Go()
    var
        X: Record "E541 T" temporary;
    begin
        Walk(X);
    end;
}}
"#
    );
    std::fs::write(dir.path().join("E541.al"), source).unwrap();
    dir
}

/// (stdout, stderr) of `alsem analyze` with only d69.
fn analyze(ws: &tempfile::TempDir, extra: &[&str]) -> (String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze", "--detector", "d69-findfirst-before-next-loop"])
        .args(extra)
        .arg(ws.path())
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    assert_eq!(out.status.code(), Some(0), "{extra:?}");
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

const FORMATS: &[(&[&str], bool)] = &[
    // (arguments, the line is in the output itself; else on stderr)
    (&["--format", "json"], true),
    (&["--format", "terminal"], true),
    (&["--format", "terminal", "--group-by", "detector"], false),
    (&["--format", "sarif"], false),
    (&["--format", "html"], false),
    (&["--format", "pr-summary"], false),
];

#[test]
fn every_format_says_what_was_lowered_once() {
    let ws = workspace("if not IsTemporary then Error('refused');");
    for (args, in_output) in FORMATS {
        for hide in [&[][..], &["--min-severity", "high"][..]] {
            let (out, err) = analyze(&ws, &[args, hide].concat());
            let at = (out.matches(LINE).count(), err.matches(LINE).count());
            let want = if *in_output { (1, 0) } else { (0, 1) };
            assert_eq!(at, want, "{args:?} {hide:?}\n{err}");
        }
    }
}

#[test]
fn nothing_lowered_says_nothing() {
    let ws = workspace("");
    for (args, _) in FORMATS {
        let (out, err) = analyze(&ws, args);
        assert!(!out.contains("refuses real records"), "{args:?}");
        assert!(!err.contains("refuses real records"), "{args:?}");
    }
}
