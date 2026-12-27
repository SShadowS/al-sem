//! ENG-1202: a procedure whose `#if` copies differ in access. `alsem diff` and `alsem impact` compare
//! every copy, and d13 reads the widest access. Before, all three read the last copy's word only.
//!
//! alc 18.0.41 compiles the removal's sources with and without the symbol.

use crate::cli_eng662_unsure_alone::alsem;
use serde_json::Value;
use std::path::Path;

fn app(dir: &Path, id: &str, name: &str, dependencies: &str, source: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(
        dir.join("app.json"),
        format!(
            r#"{{"id":"e1202000-0000-4000-8000-00000000{id}","name":"{name}","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[{dependencies}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(dir.join("a.al"), source).unwrap();
}

/// `First` is `wide` in the first arm, `Last` in the second, `Never` in none.
fn copies(narrow: &str, wide: &str) -> String {
    format!(
        r#"#if OLD
    {wide} procedure First() begin end;
    {narrow} procedure Last() begin end;
    {narrow} procedure Never() begin end;
#else
    {narrow} procedure First() begin end;
    {wide} procedure Last() begin end;
    {narrow} procedure Never() begin end;
#endif
"#
    )
}

fn codeunit(body: &str) -> String {
    format!("codeunit 50800 \"AA Cu\"\n{{\n{body}    procedure Stays() begin end;\n}}\n")
}

/// `(findings, notes)` of `alsem diff` and of `alsem impact`, each from `old` to `new`: a finding as
/// `kind name old>new`, a note as the procedures it names.
fn both(old: &str, new: &str) -> [(Vec<String>, Vec<String>); 2] {
    use crate::cli_impact_base::{impact, repo};
    let read = |findings: &Value, diagnostics: &Value| {
        let mut found: Vec<String> = (findings.as_array().unwrap().iter())
            .filter(|f| f["category"] == "abi")
            .map(|f| {
                let d = &f["details"];
                let mut line = format!(
                    "{} {}",
                    f["kind"].as_str().unwrap(),
                    f["subject"]["displayName"].as_str().unwrap()
                );
                if let Some(o) = d["oldAccessibility"].as_str() {
                    line += &format!(" {o}>{}", d["newAccessibility"].as_str().unwrap());
                }
                line
            })
            .collect();
        found.sort_unstable();
        let notes: Vec<&Value> = (diagnostics.as_array().unwrap().iter())
            .filter(|d| d["kind"] == "if-copies-undecided")
            .collect();
        assert!(notes.len() < 2, "one note for the whole diff");
        let named = notes.first().map_or(vec![], |n| {
            let names = n["procedures"].as_array().unwrap();
            assert_eq!(n["count"], names.len());
            (names.iter())
                .map(|p| p.as_str().unwrap().to_string())
                .collect()
        });
        (found, named)
    };
    let t = tempfile::tempdir().unwrap();
    app(&t.path().join("old"), "1202", "AA", "", old);
    app(&t.path().join("new"), "1202", "AA", "", new);
    let args = ["diff", "old", "new", "--format", "json", "--deterministic"];
    let d = alsem(t.path(), &args)["payload"].take();
    let r = repo(old);
    r.write("src/Core.al", new);
    let i = impact(&r, &[])["schemaChanges"].take();
    [
        read(&d["findings"], &d["diagnostics"]),
        read(&i["findings"], &i["diagnostics"]),
    ]
}

#[test]
fn the_removal_of_a_procedure_one_build_makes_public_is_reported() {
    for narrow in ["local", "internal"] {
        let old = codeunit(&copies(narrow, ""));
        for (found, notes) in both(&old, &codeunit("")) {
            let want = ["procedure-removed First", "procedure-removed Last"];
            assert_eq!(found, want, "{narrow}");
            assert!(notes.is_empty(), "{narrow}: {notes:?}");
        }
    }
}

const WORDS: [&str; 4] = ["local", "internal", "protected", "public"];

/// A procedure with one plain copy, or one in each arm of an `#if`; an index into `WORDS` each.
fn procedure(name: &str, words: &[usize]) -> String {
    let line = |w: usize| {
        let word = if WORDS[w] == "public" { "" } else { WORDS[w] };
        format!("    {word} procedure {name}() begin end;\n")
    };
    match words {
        [w] => line(*w),
        [a, b] => format!("#if OLD\n{}#else\n{}#endif\n", line(*a), line(*b)),
        _ => unreachable!(),
    }
}

/// Every access of one or two copies before against every one after. What is right follows from the
/// builds: a build loses the procedure when another app could call it there and now cannot, or can
/// from fewer places; a build gains it when another app could not call it there and now can (not said
/// beside a loss). The sources here keep their condition, so with as many copies as before each
/// build has the copy in the same place. With one copy on one side and two on the other, a build has
/// the one plain copy and either of the two; but a snapshot does not say that the one copy is plain,
/// so where no build loses anything the note names the procedure.
#[test]
fn every_change_of_access_is_reported_named_or_none() {
    let mut states: Vec<Vec<usize>> = (0..4).map(|w| vec![w]).collect();
    states.extend((0..16).map(|i| vec![i / 4, i % 4]));
    let callable = |w: &usize| *w >= 2;
    let lost = |o: &usize, n: &usize| callable(o) && n < o;
    let (mut old_body, mut new_body) = (String::new(), String::new());
    let (mut want, mut noted) = (Vec::new(), Vec::new());
    let mut counts = [0; 4];
    for (i, (old, new)) in (states.iter())
        .flat_map(|o| states.iter().map(move |n| (o, n)))
        .enumerate()
    {
        let name = format!("P{i:03}");
        old_body += &procedure(&name, old);
        new_body += &procedure(&name, new);
        // The copy that the build with `OLD` has, and the one that the build without it has.
        let builds = |s: &[usize]| (s[0], s[s.len() - 1]);
        let ((o1, o2), (n1, n2)) = (builds(old), builds(new));
        let a_build_lost = lost(&o1, &n1) || lost(&o2, &n2);
        let gained = |o: &usize, n: &usize| !callable(o) && callable(n);
        let a_build_gained = gained(&o1, &n1) || gained(&o2, &n2);
        if !old.iter().any(callable) {
            if new.iter().any(callable) {
                want.push(format!("procedure-added {name}"));
                counts[0] += 1;
            }
        } else if a_build_lost {
            want.push(format!("object-accessibility-narrowed {name}"));
            counts[1] += 1;
        } else if old.len() == new.len() && a_build_gained {
            want.push(format!("procedure-added {name}"));
            counts[0] += 1;
        } else if old.len() == new.len() {
            counts[2] += 1;
        } else {
            noted.push(format!("AA Cu.{name}"));
            counts[3] += 1;
        }
    }
    assert!(counts.iter().all(|n| *n > 10), "{counts:?}");
    want.sort_unstable();
    for (found, notes) in both(&codeunit(&old_body), &codeunit(&new_body)) {
        let kinds: Vec<&str> = (found.iter())
            .map(|f| match f.rsplit_once(' ') {
                Some((kind_and_name, words)) if words.contains('>') => kind_and_name,
                _ => f,
            })
            .collect();
        assert_eq!(kinds, want);
        assert_eq!(notes, noted);
    }
}

/// The finding names the words that a build lost, not a word of another copy.
#[test]
fn a_narrowing_names_the_words_that_changed() {
    let rows: [(&[usize], &[usize], &str); 4] = [
        (&[3], &[3, 0], "public>local"),
        (&[3], &[0, 3], "public>local"),
        (&[2, 3], &[2, 1], "public>internal"),
        (&[0, 3], &[0], "public>local"),
    ];
    for (old, new, words) in rows {
        let source = |w| codeunit(&procedure("P", w));
        for (found, _) in both(&source(old), &source(new)) {
            let want = format!("object-accessibility-narrowed P {words}");
            assert_eq!(found, [want], "{old:?} {new:?}");
        }
    }
}

/// Three arms: the one in the middle lost its access, and neither the widest nor the narrowest moved.
#[test]
fn a_loss_in_the_middle_of_three_arms_is_reported() {
    let source = |words: [&str; 3]| {
        let [a, b, c] = words.map(|w| format!("    {w} procedure P() begin end;\n"));
        codeunit(&format!("#if A\n{a}#elif B\n{b}#else\n{c}#endif\n"))
    };
    let (old, new) = (
        source(["", "protected", "local"]),
        source(["", "local", "local"]),
    );
    for (found, notes) in both(&old, &new) {
        assert_eq!(found, ["object-accessibility-narrowed P protected>local"]);
        assert!(notes.is_empty(), "{notes:?}");
    }
    // Two copies became three: the first of each need not belong together.
    let old = codeunit(&procedure("P", &[3, 0]));
    for (found, notes) in both(&old, &source(["local", "", "local"])) {
        assert!(found.is_empty(), "{found:?}");
        assert_eq!(notes, ["AA Cu.P"]);
    }
}

/// KNOWN WRONG (ENG-1220): the condition is turned round and the arms with it, so no build lost
/// anything. The snapshots are those of two swapped words, where a build did lose the procedure, so
/// the finding stays and its text says when it does not hold.
#[test]
fn a_turned_condition_is_reported_with_a_remark() {
    let old = codeunit(&procedure("P", &[0, 3]));
    let turned = codeunit(&procedure("P", &[3, 0])).replace("#if OLD", "#if not OLD");
    let swapped = codeunit(&procedure("P", &[3, 0]));
    let remark =
        "[if the #if condition was turned round too, or the copies only moved, nothing changed]";
    for (new, what) in [(&turned, "turned"), (&swapped, "swapped")] {
        for (found, _) in both(&old, new) {
            let want = ["object-accessibility-narrowed P public>local"];
            assert_eq!(found, want, "{what}");
        }
        let text = diff_text(&old, new);
        assert!(text.contains(remark), "{what}: {text}");
    }
    let plain = diff_text(&codeunit(&procedure("P", &[3])), &old);
    assert!(
        plain.contains("object-accessibility-narrowed: P\n"),
        "{plain}"
    );
}

/// `alsem diff old new` as text.
fn diff_text(old: &str, new: &str) -> String {
    let t = tempfile::tempdir().unwrap();
    app(&t.path().join("old"), "1202", "AA", "", old);
    app(&t.path().join("new"), "1202", "AA", "", new);
    let out = crate::clean_env::command(env!("CARGO_BIN_EXE_alsem"))
        .args(["diff", "old", "new"])
        .current_dir(t.path())
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap()
}

/// `alsem impact` names five of the undecided procedures in its text, and all with `--detail`.
#[test]
fn the_text_of_impact_names_the_undecided_procedures() {
    let body = |words: &[usize]| -> String {
        (1..=6)
            .map(|i| procedure(&format!("P{i}"), words))
            .collect()
    };
    let r = crate::cli_impact_base::repo(&codeunit(&body(&[3, 3])));
    r.write("src/Core.al", &codeunit(&body(&[3])));
    let text = |extra: &[&str]| {
        let out = crate::clean_env::command(env!("CARGO_BIN_EXE_alsem"))
            .arg("impact")
            .arg(r.ws())
            .args(["--base", "HEAD", "--no-tests"])
            .args(extra)
            .env("AL_SEM_IMPACT_BASE_CACHE", r.cache())
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    let short = text(&[]);
    let five = "(6): AA Cu.P1, AA Cu.P2, AA Cu.P3, AA Cu.P4, AA Cu.P5";
    assert!(short.contains(&format!("{five} and 1 more\n")), "{short}");
    let all = text(&["--detail"]);
    assert!(all.contains(&format!("{five}, AA Cu.P6\n")), "{all}");
}

/// Another parameter at the end of an event is no break where only its own app can raise it. Here one
/// build lets other apps raise it.
#[test]
fn a_new_event_parameter_breaks_the_callers_of_a_public_copy() {
    let event = |first: &str, last: &str, params: &str| {
        let copy = |word: &str| {
            format!(
                "    [IntegrationEvent(false, false)]\n    {word} procedure OnE({params}) begin end;\n"
            )
        };
        codeunit(&format!(
            "#if OLD\n{}#else\n{}#endif\n",
            copy(first),
            copy(last)
        ))
    };
    for (first, last, want) in [
        ("", "local", vec!["procedure-signature-changed OnE"]),
        ("local", "", vec!["procedure-signature-changed OnE"]),
        ("local", "local", vec![]),
    ] {
        let (old, new) = (
            event(first, last, "A: Integer"),
            event(first, last, "A: Integer; B: Integer"),
        );
        for (found, _) in both(&old, &new) {
            assert_eq!(found, want, "{first}/{last}");
        }
    }
}

/// Only one copy is an event, and none can be called by another app: subscribers of the event take a
/// new parameter at its end, whichever arm holds it.
#[test]
fn a_new_parameter_is_judged_on_the_copy_that_is_an_event() {
    let source = |event_first: bool, params: &str| {
        let copy = |event: bool| {
            let attribute = if event {
                "    [IntegrationEvent(false, false)]\n"
            } else {
                ""
            };
            format!("{attribute}    local procedure OnE({params}) begin end;\n")
        };
        codeunit(&format!(
            "#if OLD\n{}#else\n{}#endif\n",
            copy(event_first),
            copy(!event_first)
        ))
    };
    for first in [true, false] {
        let (old, new) = (
            source(first, "A: Integer"),
            source(first, "A: Integer; B: Integer"),
        );
        for (found, _) in both(&old, &new) {
            assert!(found.is_empty(), "event first: {first}: {found:?}");
        }
    }
}

/// An `internal` event that becomes `local` is reported, also where the other copy stays `internal`;
/// a procedure is not, because no other app could call it.
#[test]
fn an_internal_event_that_one_build_makes_local_is_reported() {
    let event = "    [IntegrationEvent(false, false)]\n";
    let source = |attribute: &str, words: [&str; 2]| {
        let [a, b] = words.map(|w| format!("{attribute}    {w} procedure OnE() begin end;\n"));
        codeunit(&format!("#if OLD\n{a}#else\n{b}#endif\n"))
    };
    let two = |attribute| source(attribute, ["internal", "internal"]);
    let one = |attribute| {
        codeunit(&format!(
            "{attribute}    internal procedure OnE() begin end;\n"
        ))
    };
    for new in [["local", "internal"], ["internal", "local"]] {
        for old in [two(event), one(event)] {
            for (found, _) in both(&old, &source(event, new)) {
                let want = ["object-accessibility-narrowed OnE internal>local"];
                assert_eq!(found, want, "{new:?}\n{old}");
            }
        }
        for old in [two(""), one("")] {
            for (found, _) in both(&old, &source("", new)) {
                assert!(found.is_empty(), "{new:?}: {found:?}\n{old}");
            }
        }
    }
    // Only the first copy is an event.
    let one_event = |word: &str| {
        codeunit(&format!(
            "#if OLD\n{event}    {word} procedure OnE() begin end;\n#else\n    internal procedure OnE() begin end;\n#endif\n"
        ))
    };
    for (found, _) in both(&one_event("internal"), &one_event("local")) {
        assert_eq!(found, ["object-accessibility-narrowed OnE internal>local"]);
    }
}

/// The attribute moves from one arm to the other: one build gains the event and the other loses it,
/// or the arms only moved. Neither is an added procedure.
#[test]
fn an_event_that_changes_arms_is_not_added() {
    let event = "    [IntegrationEvent(false, false)]\n";
    let copy = "    local procedure OnE() begin end;\n";
    let first = codeunit(&format!("#if OLD\n{event}{copy}#else\n{copy}#endif\n"));
    let last = codeunit(&format!("#if OLD\n{copy}#else\n{event}{copy}#endif\n"));
    for (old, new) in [(&first, &last), (&last, &first)] {
        for (found, _) in both(old, new) {
            assert!(found.is_empty(), "{found:?}\n{old}");
        }
    }
}

/// The note names procedures: an object with two copies is a contract of the same id twice too.
#[test]
fn the_note_does_not_name_an_object() {
    let one = codeunit("");
    let two = format!("#if OLD\n{one}#else\n{one}#endif\n");
    for (found, notes) in both(&two, &one) {
        assert!(found.is_empty(), "{found:?}");
        assert_eq!(notes, ["AA Cu.Stays"]);
    }
}

/// Copies with different return types are a contract each: the `local` one stays out of the ABI.
#[test]
fn copies_with_another_return_type_are_judged_apart() {
    let source =
        |first: &str, last: &str| codeunit(&format!("#if OLD\n{first}#else\n{last}#endif\n"));
    let int = "    procedure F(): Integer begin end;\n";
    let text = "    local procedure F(): Text begin end;\n";
    let code = "    local procedure F(): Code[20] begin end;\n";
    let rows = [
        (
            "the local copy is gone",
            source(int, text),
            codeunit(int),
            vec![],
        ),
        (
            "its return type changed",
            source(int, text),
            source(int, code),
            vec![],
        ),
        (
            "the public copy is gone",
            source(int, text),
            codeunit(text),
            vec!["procedure-removed F"],
        ),
    ];
    for (what, old, new, want) in rows {
        for (found, notes) in both(&old, &new) {
            assert_eq!(found, want, "{what}");
            assert!(notes.is_empty(), "{what}: {notes:?}");
        }
    }
    // Public in both builds, and one gets another return type: the old one is left in one build only.
    let public_text = "    procedure F(): Text begin end;\n";
    for (found, notes) in both(&source(int, int), &source(int, public_text)) {
        assert_eq!(found, ["procedure-added F"]);
        assert_eq!(notes, ["AA Cu.F"]);
    }
}

/// d13 reports a call only where no build allows it. A call to a procedure that is `internal` in
/// every build has no edge, so the rows that it reports do not compile.
#[test]
fn d13_is_silent_on_a_call_that_one_build_allows() {
    let t = tempfile::tempdir().unwrap();
    let dep = format!(
        "codeunit 51401 \"AA Dep\"\n{{\n{}{}    [InternalProc]\n    procedure Marked() begin end;\n}}\n",
        copies("internal", ""),
        procedure("Half", &[1, 0]),
    );
    app(&t.path().join("dep"), "1203", "AADep", "", &dep);
    app(
        &t.path().join("ws"),
        "1204",
        "AAWs",
        r#"{"id":"e1202000-0000-4000-8000-000000001203","name":"AADep","publisher":"t","version":"1.0.0.0"}"#,
        r#"codeunit 51402 "AA Ws"
{
    procedure GoFirst() var C: Codeunit "AA Dep"; begin C.First(); end;
    procedure GoLast() var C: Codeunit "AA Dep"; begin C.Last(); end;
    procedure GoHalf() var C: Codeunit "AA Dep"; begin C.Half(); end;
    procedure GoMarked() var C: Codeunit "AA Dep"; begin C.Marked(); end;
}
"#,
    );
    std::fs::write(
        t.path().join("ws/al-sem.dependencies.json"),
        serde_json::json!({ "sources": [t.path().join("dep").to_str().unwrap()] }).to_string(),
    )
    .unwrap();
    let got = alsem(
        t.path(),
        &[
            "analyze",
            "ws",
            "--format",
            "json",
            "--deterministic",
            "--detector",
            "d13-cross-app-internal-call",
        ],
    );
    let mut callers: Vec<&str> = (got["payload"]["findings"].as_array().unwrap().iter())
        .map(|f| f["primaryLocation"]["routineName"].as_str().unwrap())
        .collect();
    callers.sort_unstable();
    assert_eq!(callers, ["GoHalf", "GoMarked"], "{got:#}");
}
