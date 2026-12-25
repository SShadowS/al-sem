//! ENG-800: one variable name with several `#if` declarations. A record is temporary only where every
//! build declares it so, whichever arm stands first; a codeunit parameter may be another codeunit in
//! another build. No answer rests on the one arm al-sem reads.

use std::process::Command;

const TEMPORARY: &str = r#"C: Record "ID Row" temporary"#;
const STORED: &str = r#"C: Record "ID Row""#;

/// `Walk` modifies the record it is handed, then calls `Inner`. Without its keyword no temporary record
/// would rule the write out.
const SOURCE: &str = r#"table 50890 "ID Row"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 50891 "ID Quiet"
{
    procedure Walk(var C: Record "ID Row")
    begin
    end;
}
codeunit 50892 "ID Loops"
{
    procedure Walk(var C: Record "ID Row" temporary)
    begin
        C.Modify();
        Inner();
    end;

    local procedure Inner()
    begin
    end;

{body}
}
"#;

fn arms(a: &str, b: &str) -> String {
    format!("\n#if CLEAN\n{a}\n#else\n{b}\n#endif\n")
}

fn local(declared: &str) -> String {
    format!("procedure Go()\nvar\n{declared}\nbegin\nWalk(C);\nend;\n")
}

fn global(declared: &str) -> String {
    format!("procedure Go()\nbegin\nWalk(C);\nend;\nvar\n{declared}\n")
}

fn parameter(a: &str, b: &str) -> String {
    let header = arms(a, b);
    format!(
        "procedure Go({header})\nbegin\nWalk(C);\nend;\n\
         procedure Outer()\nvar\nStored: Record \"ID Row\";\nbegin\nGo(Stored);\nend;\n"
    )
}

fn codeunit_parameter(a: &str, b: &str) -> String {
    let header = arms(
        &format!("M: Codeunit \"{a}\""),
        &format!("M: Codeunit \"{b}\""),
    );
    format!(
        "procedure Direct()\nvar\n{TEMPORARY};\nbegin\nWalk(C);\nend;\n\
         procedure Go({header})\nvar\n{STORED};\nbegin\nM.Walk(C);\nend;\n"
    )
}

/// May `Inner` be called with a write pending, and may `Go` write the table.
fn answers(body: &str) -> [String; 2] {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"id":"37373737-0000-4000-8000-000000000800","name":"ID","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    let source = SOURCE.replace("{body}", body);
    assert!(al_syntax::parse(&source).recovery.is_none(), "{source}");
    std::fs::write(dir.path().join("a.al"), source).unwrap();
    [
        ("ID Loops.Inner", "callers-have-pending-writes"),
        ("ID Loops.Go", "writes-table:ID Row"),
    ]
    .map(|(routine, question)| {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args(["prove", dir.path().to_str().unwrap(), routine, question])
            .args((question == "callers-have-pending-writes").then_some("--no-dependents"))
            .args(["--format", "json"])
            .env("RUST_LOG", "off")
            .output()
            .expect("spawn alsem");
        let doc: serde_json::Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
        doc["payload"]["result"]["answer"].to_string()
    })
}

#[test]
fn no_answer_rests_on_one_arms_declaration() {
    let (t, s) = (format!("{TEMPORARY};"), format!("{STORED};"));
    let var_stored = format!("var {STORED}");
    let nested = arms(&arms(&s, ""), "");
    let array = |v: &str| v.replace("C: ", "C: array[2] of ");
    let element = |a: &str, b: &str| {
        let body = local(&arms(&array(a), &array(b)));
        body.replace("Walk(C);", "Walk(C[1]);")
    };
    // Break (2026-12-24): `type_in_every_build` gives back the type it was asked for.
    let written = |a: &str, b: &str| {
        let declared = format!(
            "{}T: Record \"ID Row\" temporary;",
            arms(&array(a), &array(b))
        );
        local(&declared).replace("Walk(C);", "Walk(T);\nC[1].Modify();\nInner();")
    };
    let mut wrong = Vec::new();
    for (shape, body, want) in [
        ("array's own write, temporary first", written(&t, &s), None),
        ("array's own write, stored first", written(&s, &t), None),
        (
            "array's own write, temporary in both",
            written(&t, &t),
            Some("no"),
        ),
        ("array, temporary first", element(&t, &s), None),
        ("array, stored first", element(&s, &t), None),
        // Nobody follows an array's element into a call.
        ("array, temporary in both", element(&t, &t), Some("unknown")),
        ("local, temporary first", local(&arms(&t, &s)), None),
        ("local, stored first", local(&arms(&s, &t)), None),
        ("local, temporary in both", local(&arms(&t, &t)), Some("no")),
        ("local, stored in both", local(&arms(&s, &s)), Some("yes")),
        ("global, temporary first", global(&arms(&t, &s)), None),
        ("global, stored first", global(&arms(&s, &t)), None),
        (
            "global, temporary in both",
            global(&arms(&t, &t)),
            Some("no"),
        ),
        ("global, stored in both", global(&arms(&s, &s)), Some("yes")),
        (
            "parameter, temporary first",
            parameter(TEMPORARY, &var_stored),
            None,
        ),
        (
            "parameter, stored first",
            parameter(&var_stored, TEMPORARY),
            None,
        ),
        (
            "a temporary local of one build over a stored global",
            format!("{}\nvar\n{s}\n", local(&arms(&t, ""))),
            None,
        ),
        (
            "a temporary local of one build over a temporary global",
            format!("{}\nvar\n{t}\n", local(&arms(&t, ""))),
            Some("no"),
        ),
        (
            "a stored local of a nested arm over a temporary global",
            format!("{}\nvar\n{t}\n", local(&nested)),
            None,
        ),
    ] {
        let got = answers(&body);
        let fits = |answer: &String| match want {
            Some(want) => answer == &format!("\"{want}\""),
            None => answer != "\"no\"" && answer != "null",
        };
        if !got.iter().all(fits) {
            wrong.push(format!("{shape}: {got:?}, wanted {want:?}"));
        }
    }
    // What `Go` itself writes through the codeunit of another build is not known to it (as before).
    for (a, b) in [("ID Quiet", "ID Loops"), ("ID Loops", "ID Quiet")] {
        let [pending, _] = answers(&codeunit_parameter(a, b));
        if pending == "\"no\"" || pending == "null" {
            wrong.push(format!("codeunit parameter, {a} first: {pending}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
