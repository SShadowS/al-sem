//! ENG-1211: a shape that parses since tree-sitter-al `main` 6b5504fc and is not read whole marks
//! its file as a parse error does; its neighbours, which parsed before, stay clean.

use crate::ir::{AlFile, ParseStatus, Recovery};
use crate::parse;

/// `body` in the dataset of a report.
fn report(body: &str) -> String {
    format!("report 50100 R\n{{\n    dataset\n    {{\n{body}\n    }}\n}}\n")
}

/// `body` in the dataset of a report extension.
fn extension(body: &str) -> String {
    format!("reportextension 50101 E extends R\n{{\n    dataset\n    {{\n{body}\n    }}\n}}\n")
}

/// The tree must be clean, so that the mark comes from the shape alone.
fn read(what: &str, src: &str) -> AlFile {
    let tree = crate::raw::FlatTree::parse(src);
    assert!(!tree.root().has_error(), "{what}: the grammar reads it");
    parse(src)
}

#[test]
fn a_shape_not_read_whole_marks_its_file() {
    for (what, line, src) in [
        (
            "a base name per arm",
            2,
            "tableextension 50110 E extends\n#if A\n\"T1\"\n#else\n\"T2\"\n#endif\n{\n}\n".into(),
        ),
        (
            "a base name per arm, no object number",
            2,
            "permissionsetextension 50110 E extends\n#if A\n\"P1\"\n#endif\n{\n}\n".into(),
        ),
        (
            "two header groups",
            1,
            "#if A\ncodeunit 1 E\n#endif\n#if not A\ncodeunit 1 F\n#endif\n{\n    procedure P() begin end;\n}\n".into(),
        ),
        (
            "an interface header that extends, an empty body",
            1,
            "#if A\ninterface I extends J\n#else\ninterface I\n#endif\n{\n}\n".into(),
        ),
        (
            "a parent only in a group of its own",
            1,
            "#if A\ninterface I extends\n#if B\nK\n#endif\n#else\ninterface I\n#endif\n{\n}\n".into(),
        ),
        (
            "interface headers over an interface's body",
            1,
            "#if A\ninterface I\n#else\ninterface J\n#endif\n{\n    procedure P(): Integer\n}\n".into(),
        ),
        (
            "a data item opened in both arms",
            5,
            report("#if A\ndataitem(X; T)\n{\n#else\ndataitem(Y; U)\n{\n#endif\n}"),
        ),
        (
            "a data item opened in an `#elif` arm",
            5,
            report("#if A\ndataitem(X; T)\n{\n#elif B\ndataitem(Y; U)\n{\n#endif\n}"),
        ),
        (
            "a data item closed by two groups",
            5,
            report("dataitem(X; T)\n{\n#if A\n}\n#endif\n#if not A\n}\n#endif"),
        ),
        (
            "a data item closed in both arms",
            7,
            report("dataitem(X; T)\n{\n#if A\n}\n#else\ncolumn(C; K) { }\n}\n#endif"),
        ),
        (
            "a `modify` in an arm",
            5,
            extension("#if A\nmodify(X) { trigger OnBeforePreDataItem() begin end; }\n#endif"),
        ),
        ("an `add` in an arm", 5, extension("#if A\nadd(X) { column(C; K) { } }\n#endif")),
        ("an `addfirst` in an arm", 5, extension("#if A\naddfirst(X) { dataitem(Y; T) { } }\n#endif")),
        ("an `addlast` in an arm", 5, extension("#if A\naddlast(X) { dataitem(Y; T) { } }\n#endif")),
        ("an `addbefore` in an arm", 5, extension("#if A\naddbefore(X) { dataitem(Y; T) { } }\n#endif")),
        ("an `addafter` in an arm", 5, extension("#if A\naddafter(X) { dataitem(Y; T) { } }\n#endif")),
        (
            "a group in a group",
            5,
            report("#if A\n#if B\ndataitem(X; T) { }\n#endif\n#endif"),
        ),
        (
            "a data item in an arm in an `addlast`",
            6,
            extension("addlast(X) {\n#if A\ndataitem(Y; T) { }\n#endif\n}"),
        ),
        (
            "a data item with two headers in an arm in an `addlast`",
            6,
            extension(
                "addlast(X) {\n#if A\n#if B\ndataitem(Y; T)\n#else\ndataitem(Y; U)\n#endif\n{ }\n#endif\n}",
            ),
        ),
        (
            "a data item opened in an arm in an arm in an `addlast`",
            6,
            extension("addlast(X) {\n#if A\n#if B\ndataitem(Y; T)\n{\n#endif\n}\n#endif\n}"),
        ),
        (
            "a column in an arm in an `add`",
            6,
            extension("add(X) {\n#if A\ncolumn(C; K) { }\n#endif\n}"),
        ),
        (
            "two groups in a group: the line of the first",
            5,
            report("#if A\n#if B\ndataitem(X; T) { }\n#endif\n#endif\n#if C\n#if D\ndataitem(Y; T) { }\n#endif\n#endif"),
        ),
    ] {
        let src: String = src;
        let f = read(what, &src);
        assert_eq!(f.parse_status, ParseStatus::Recovered, "{what}");
        // Code in a plain report's dataset runs with that report only, as with a parse error there. But
        // the triggers of a data item opened per arm are not read, and may call into any file.
        let lost = Recovery {
            line,
            lost: true,
            anywhere: !src.starts_with("report ")
                || [
                    "a data item opened in both arms",
                    "a data item opened in an `#elif` arm",
                ]
                .contains(&what),
        };
        assert_eq!(f.recovery, Some(lost), "{what}");
    }
}

/// An error that alone loses no code (`recovery_of`'s whole subscriber) does not hide the shape.
#[test]
fn the_mark_stands_beside_a_harmless_error() {
    let src = "codeunit 1 C\n{\n    [EventSubscriber(ObjectType::Codeunit, (Codeunit::X), 'OnX', '', false, false)]\n    procedure H()\n    begin\n    end;\n}\n";
    assert!(!parse(src).recovery.expect("an error").lost);
    let base = "tableextension 50110 E extends\n#if A\n\"T1\"\n#endif\n{\n}\n";
    let r = parse(&format!("{src}{base}")).recovery.expect("recovered");
    assert_eq!((r.line, r.lost, r.anywhere), (9, true, true));
}

/// A header read whole beside the shape does not widen the mark.
#[test]
fn a_header_read_whole_keeps_the_reach_of_the_shape() {
    let shape = report("#if A\n#if B\ndataitem(X; T) { }\n#endif\n#endif");
    let header = "#if A\ncodeunit 1 E\n#else\ncodeunit 1 F\n#endif\n{\n}\n";
    let r = parse(&format!("{shape}{header}"))
        .recovery
        .expect("recovered");
    assert_eq!((r.line, r.lost, r.anywhere), (5, true, false));
}

/// An error whose lost code may run anywhere stays so beside a shape that alone reaches one report.
#[test]
fn the_mark_keeps_the_reach_of_an_error() {
    let shape = report("#if A\n#if B\ndataitem(X; T) { }\n#endif\n#endif");
    let r = parse(&format!("{shape})\n")).recovery.expect("recovered");
    assert_eq!((r.line, r.lost, r.anywhere), (5, true, true));
}

/// The line named is the first where code may be lost.
#[test]
fn an_error_before_the_shape_gives_the_line() {
    let shape = report("#if A\n#if B\ndataitem(X; T) { }\n#endif\n#endif");
    let r = parse(&format!(
        "codeunit 1 C\n{{\n    procedure P() begin ) end;\n}}\n{shape}"
    ));
    assert_eq!(r.recovery.map(|r| r.line), Some(3));
}

/// Each trigger's data item and its table.
fn triggers(inside: &str) -> Vec<(String, Option<String>)> {
    let f = parse(&report(&format!(
        "dataitem(P; V)\n{{\n{inside}\ntrigger OnPostDataItem()\nbegin\nend;\n}}"
    )));
    (f.objects[0].routines.iter())
        .map(|r| {
            let member = r.enclosing_member.as_ref().map_or("", |(m, _)| m);
            let table = r.dataitem_source_table().map(str::to_string);
            (member.to_string(), table)
        })
        .collect()
}

/// No trigger in a data item that each arm opens itself is read, in an arm or after the group, nor one
/// in a data item inside it. Those round it, and of a data item that one arm opens, are as before.
#[test]
fn no_trigger_in_a_data_item_opened_per_arm_is_read() {
    const T: &str = "trigger OnPreDataItem()\nbegin\nend;";
    let is = |member: &str, table: &str| (member.to_string(), Some(table.to_string()));
    let per_arm = format!(
        "#if A\ndataitem(X; T)\n{{\n{T}\n#elif B\ndataitem(Y; T)\n{{\n#else\ndataitem(Z; U)\n{{\n{T}\n#endif\ndataitem(In; T)\n{{\n{T}\n}}\n}}"
    );
    assert_eq!(triggers(&per_arm), [is("P", "V")]);
    let one = format!("#if A\ndataitem(X; T)\n{{\n#endif\n{T}\n}}");
    assert_eq!(triggers(&one), [is("X", "V"), is("P", "V")]);
    // Another shape that is not read whole: the trigger is of this data item in its build.
    let closed = format!("dataitem(X; T)\n{{\n#if A\n{T}\n}}\n#else\n{T}\n}}\n#endif");
    assert_eq!(
        triggers(&closed),
        [is("X", "T"), is("X", "T"), is("P", "V")]
    );
}

/// No text of the group is taken for the base's name.
#[test]
fn a_base_name_per_arm_names_no_base() {
    let f = parse("tableextension 50110 E extends\n#if A\n\"T1\"\n#else\n\"T2\"\n#endif\n{\n}\n");
    assert_eq!(f.objects[0].name, "E");
    assert_eq!(f.objects[0].extends_target, None);
}

/// Shapes of the same nodes that are read whole. (2026-12-27: each arm and condition of `is_unread`, and both
/// uses in `lower_file`, taken out or widened alone turned a row of this file red.)
#[test]
fn a_shape_read_before_stays_clean() {
    for (what, src) in [
        (
            "one header group",
            "#if A\ncodeunit 1 E\n#else\ncodeunit 1 F\n#endif\n{\n    procedure P() begin end;\n}\n".to_string(),
        ),
        (
            "a header group nested in an arm",
            "#if A\ncodeunit 1 E\n#else\n#if B\ncodeunit 1 F\n#else\ncodeunit 1 G\n#endif\n#endif\n{\n}\n".into(),
        ),
        (
            "interface headers, an empty body",
            "#if A\ninterface I\n#else\ninterface J\n#endif\n{\n}\n".into(),
        ),
        // An error before 6b5504fc, and read whole since: no parent in either build.
        (
            "an interface header whose `extends` names nobody",
            "#if A\ninterface I extends\n#else\ninterface I\n#endif\n{\n}\n".into(),
        ),
        (
            "interface headers, a body with a property only",
            "#if A\ninterface I\n#else\ninterface J\n#endif\n{\n    Access = Internal;\n}\n".into(),
        ),
        (
            "an arm with no item in an `add`",
            extension("add(X) {\ncolumn(C; K) { }\n#if A\n#endif\n}"),
        ),
        ("a base name", "tableextension 50110 E extends T1\n{\n}\n#if A\n#endif\n".into()),
        (
            "a data item opened in the one arm",
            report("#if A\ndataitem(X; T)\n{\n#endif\ncolumn(C; K) { }\n}"),
        ),
        (
            "a data item closed by one group",
            report("dataitem(X; T)\n{\n#if A\n}\n#endif"),
        ),
        ("data items in arms", report("#if A\ndataitem(X; T) { }\n#else\ndataitem(Y; T) { }\n#endif")),
        (
            "a data item in an arm in a data item",
            report("dataitem(X; T) {\n#if A\ndataitem(Y; T) { }\n#endif\n}"),
        ),
        ("an `add` with no arm", extension("add(X) { column(C; K) { } }\n#if A\n#endif")),
    ] {
        let f = read(what, &src);
        assert_eq!(f.parse_status, ParseStatus::Clean, "{what}");
        assert_eq!(f.recovery, None, "{what}");
    }
}
