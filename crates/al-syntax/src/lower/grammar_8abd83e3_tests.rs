//! ENG-1237: what tree-sitter-al `main` 8abd83e3 (PR 58, package still v5.4.0) parses for the first
//! time: an object's header with a part of it in `#if` arms, and arms that each open the body. Such
//! an object is not read, and its file stays marked as not read whole.

use crate::ir::{AlFile, ParseStatus};
use crate::parse;

/// An object as its header gives it: its number, name and base.
type Head = (Option<i64>, &'static str, Option<&'static str>);

const BODY: &str = "    procedure P()\n    begin\n    end;\n";

fn heads(f: &AlFile) -> Vec<(Option<i64>, &str, Option<&str>)> {
    (f.objects.iter())
        .map(|o| (o.id, o.name.as_str(), o.extends_target.as_deref()))
        .collect()
}

fn arms(a: &str, b: &str) -> String {
    format!("#if A\n{a}\n#else\n{b}\n#endif")
}

/// No object comes from a cut header, whatever its arms differ in, and the file is marked. The other
/// objects of the file are read.
///
/// DISCRIMINATION, one at a time: `cut_header` without its first half, and without its second;
/// `object_nodes` without the call of it; `anywhere` without `HEADER_PARTS`.
#[test]
fn an_object_with_a_cut_header_is_not_read_and_the_file_is_marked() {
    let split = |head: String| format!("{head}\n{{\n{BODY}}}\n");
    let open = |a: &str, b: &str| format!("{}\n{BODY}}}\n", arms(a, b));
    let yard = "tableextension 50110 Yard";
    for (what, cut) in [
        (
            "the name",
            split(format!("table 50100\n{}", arms("Depot", "\"Depot Old\""))),
        ),
        (
            "number and name",
            split(format!(
                "table\n{}",
                arms("50100 Depot", "50101 \"Depot Old\"")
            )),
        ),
        (
            "`extends` and the base",
            split(format!("{yard}\n{}", arms("extends Depot", "extends Shed"))),
        ),
        (
            "the base",
            split(format!("{yard} extends\n{}", arms("Depot", "Shed"))),
        ),
        (
            "the base, three arms",
            split(format!(
                "{yard} extends\n#if A\nDepot\n#elif B\nShed\n#else\nCrate\n#endif"
            )),
        ),
        (
            "one base, with its namespace and without",
            split(format!(
                "{yard} extends\n{}",
                arms("Depot", "Acme.Near.Depot")
            )),
        ),
        (
            "the name of an extension",
            split(format!(
                "tableextension 50110\n{}\nextends Depot",
                arms("Yard", "Court")
            )),
        ),
        (
            "the name and the base",
            split(format!(
                "tableextension 50110\n{}\nextends\n{}",
                arms("Yard", "Court"),
                arms("Depot", "Shed")
            )),
        ),
        (
            "the name, in one arm of a split header",
            "#if A\ninterface\n#if B\nOne\n#else\nTwo\n#endif\n#else\ninterface Three\n#endif\n{\n    procedure P();\n}\n".into(),
        ),
        (
            "arms that open the body, two names",
            open("table 50100 Depot {", "table 50100 \"Depot Old\" {"),
        ),
        (
            "arms that open the body, two numbers",
            open("table 50100 Depot {", "table 50101 \"Depot Old\" {"),
        ),
        (
            "arms that open the body, one header",
            open("table 50100 Depot {", "table 50100 Depot {"),
        ),
        (
            "arms that open the body, two bases",
            open(
                &format!("{yard} extends Depot {{"),
                &format!("{yard} extends Shed {{"),
            ),
        ),
    ] {
        let near = |n: u32| format!("codeunit {n} Near{n}\n{{\n{BODY}}}\n");
        let src = format!("{}{cut}{}", near(50120), near(50121));
        let tree = crate::raw::FlatTree::parse(&src);
        assert!(!tree.root().has_error(), "{what}: the grammar reads it");
        let f = parse(&src);
        let read: &[Head] = &[
            (Some(50120), "Near50120", None),
            (Some(50121), "Near50121", None),
        ];
        assert_eq!(heads(&f), read, "{what}");
        assert_eq!(f.parse_status, ParseStatus::Recovered, "{what}: marked");
        let r = f.recovery.unwrap();
        assert!(r.lost && r.anywhere, "{what}");
        // `near` is six lines.
        assert_eq!(r.cut_header, Some(7), "{what}");
    }
}

/// An `#if` around the object rules out the first arm of its header: name, number, base and
/// namespace are the arms' that some build has.
///
/// DISCRIMINATION: without `.filter(|_| live)` in `header_copies`.
#[test]
fn an_arm_that_no_build_has_gives_no_name_and_no_base() {
    let shed: &[Head] = &[(Some(50110), "Yard", Some("Shed"))];
    let real: &[Head] = &[(Some(50112), "Real", None)];
    for (head, want) in [
        (arms("codeunit 50111 Ghost", "codeunit 50112 Real"), real),
        (
            arms(
                "tableextension 50110 Yard extends Depot",
                "tableextension 50110 Yard extends Shed",
            ),
            shed,
        ),
        (
            arms(
                "tableextension 50110 Yard extends Acme.Far.Shed",
                "tableextension 50110 Yard extends Shed",
            ),
            shed,
        ),
    ] {
        let f = parse(&format!("#if not A\n{head}\n{{\n{BODY}}}\n#endif\n"));
        assert_eq!(heads(&f), want, "{head}");
        assert!(f.objects[0].conditional, "{head}");
        assert_eq!(f.objects[0].extends_namespace, None, "{head}");
        assert_eq!(f.parse_status, ParseStatus::Clean, "{head}");
    }
    // Only `live` drops this arm: no symbol of its `or` has the other value outside.
    let head = "#if not A or not B\ncodeunit 50111 Ghost\n#else\ncodeunit 50112 Real\n#endif";
    let f = parse(&format!("#if A and B\n{head}\n{{\n{BODY}}}\n#endif\n"));
    assert_eq!(heads(&f), real);
}

/// An arm that some build has stays, whatever stands around the object: each outer condition with the
/// bases it leaves possible.
#[test]
fn an_arm_that_some_build_has_stays() {
    let header = arms(
        "tableextension 50110 Yard extends Depot",
        "tableextension 50110 Yard extends Shed",
    );
    for (before, after, depot, shed) in [
        ("#if A or B\n", "#endif\n", true, true),
        ("#if not (A and B)\n", "#endif\n", true, true),
        ("#if B\n", "#endif\n", true, true),
        ("#if C\n#elif B\n", "#endif\n", true, true),
        ("#if B\n#if C or A\n", "#endif\n#endif\n", true, true),
        ("#if A and B\n#else\n", "#endif\n", true, true),
        ("#define A\n#if B\n", "#endif\n", true, true),
        ("#if A and B\n", "#endif\n", true, false),
        ("#if A or B\n#else\n", "#endif\n", false, true),
        ("#if A\n#elif B\n", "#endif\n", false, true),
        ("#if B\n#if not A\n", "#endif\n#endif\n", false, true),
    ] {
        let f = parse(&format!("{before}{header}\n{{\n{BODY}}}\n{after}"));
        let has = |base: &str| heads(&f).iter().any(|h| h.2 == Some(base));
        assert_eq!((has("Depot"), has("Shed")), (depot, shed), "{before}");
    }
}

/// The usual form, the whole header in arms, is read whole, as before.
#[test]
fn a_whole_header_in_arms_stays_as_it_was() {
    let header = arms("table 50100 Depot", "table 50100 \"Depot Old\"");
    let f = parse(&format!("{header}\n{{\n{BODY}}}\n"));
    let depot: &[Head] = &[(Some(50100), "Depot", None)];
    assert_eq!(heads(&f), depot);
    assert_eq!(f.parse_status, ParseStatus::Clean);
}

/// The neighbours alc takes and the grammar still gives as an error: the file is marked.
#[test]
fn the_cuts_the_grammar_does_not_read_stay_marked() {
    for (what, src) in [
        (
            "the number",
            "codeunit\n#if A\n50100\n#else\n50101\n#endif\nYard\n{\n}\n",
        ),
        (
            "the name, `extends` and the base",
            "tableextension 50110\n#if A\nYard extends Depot\n#else\nCourt extends Shed\n#endif\n{\n}\n",
        ),
        (
            "two groups for the name",
            "codeunit 50100\n#if A\nYard\n#endif\n#if not A\nCourt\n#endif\n{\n}\n",
        ),
        (
            "two groups for the base",
            "tableextension 50110 Yard extends\n#if A\nDepot\n#endif\n#if not A\nShed\n#endif\n{\n}\n",
        ),
        (
            "two groups that open the body",
            "#if A\ncodeunit 50100 Yard {\n#endif\n#if not A\ncodeunit 50101 Court {\n#endif\n    procedure P() begin end;\n}\n",
        ),
        (
            "interface arms that open the body",
            "#if A\ninterface Yard {\n#else\ninterface Court {\n#endif\n    procedure P();\n}\n",
        ),
    ] {
        let f = parse(src);
        assert_eq!(f.parse_status, ParseStatus::Recovered, "{what}");
        assert!(f.recovery.is_some_and(|r| r.lost), "{what}");
    }
}
