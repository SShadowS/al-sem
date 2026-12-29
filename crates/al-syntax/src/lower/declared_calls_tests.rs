//! ENG-312: where an expression outside a routine may call, and what is read there.

use super::declared_calls::NAMES_SOMETHING_ELSE;
use crate::casing::IdentifierFoldExt;

/// `holder.property: receiver.name/args` of every entry of the first object.
fn calls(src: &str) -> Vec<String> {
    let af = crate::parse(src);
    af.objects[0]
        .declared_calls
        .iter()
        .map(|c| {
            format!(
                "{}.{}: {}{}/{}",
                c.holder,
                c.property,
                c.receiver
                    .as_deref()
                    .map(|r| format!("{r}."))
                    .unwrap_or_default(),
                c.name,
                c.args.map_or("-".to_string(), |n| n.to_string())
            )
        })
        .collect()
}

/// ENG-581: the calls of every arm, wherever an `#if` stands inside an expression of a routine. Breaks:
/// each kind left out of `Walk::code` fails its row.
#[test]
fn an_if_inside_an_expression_of_a_routine_gives_the_calls_of_every_arm() {
    let of = |object: &str, body: &str| {
        let src = format!(
            "{object}\n{{\n    procedure P()\n    var\n        I: Integer;\n        Ok: Boolean;\n    begin\n{body}\n    end;\n}}\n"
        );
        let status = crate::parse(&src).parse_status;
        assert_eq!(status, crate::ir::ParseStatus::Clean, "{src}");
        calls(&src)
    };
    let mut wrong = Vec::new();
    for (row, body) in [
        (
            "an operand",
            "I := 1 +\n#if X\nOne()\n#else\nTwo()\n#endif\n;",
        ),
        (
            "a tail",
            "I := 1\n#if X\n+ One()\n#endif\n#if Y\n+ Two()\n#endif\n;",
        ),
        (
            "a prefix",
            "I :=\n#if X\nOne() +\n#else\nTwo() +\n#endif\n1;",
        ),
        (
            "a list element",
            "Ok := I in [\n1\n#if X\n, One()\n#else\n, Two()\n#endif\n];",
        ),
        (
            "a case label",
            "case I of\n1,\n#if X\nOne(),\n#else\nTwo(),\n#endif\n2: Ok := true;\nend;",
        ),
        (
            "the last argument with the closing parenthesis",
            "Take(1,\n#if X\nOne());\n#else\nTwo());\n#endif",
        ),
    ] {
        let got = of("codeunit 50100 C", body);
        if got != [".#if: One/0", ".#if: Two/0"] {
            wrong.push((row, got));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // A statement `#if` is read in every arm: its calls are call sites.
    let whole = "One();\n#if X\nTwo();\n#else\nThree();\n#endif";
    assert!(of("codeunit 50100 C", whole).is_empty());
    let operand = "I := 1 +\n#if X\n2\n#else\nOne()\n#endif\n;";
    assert_eq!(of("page 50100 C", operand), [".#if: One/0"]);
    // Where an `#if` splits a statement, only the names the body loses. Breaks: each match arm.
    for (body, want) in [
        (
            "#if X\nOne(I,\n#else\nTwo(I,\n#endif\n2);",
            &[".#if: One/1", ".#if: Two/1"][..],
        ),
        (
            "#if X\nif One then\n#else\nif not Two then\n#endif\nI := 1;",
            &[".#if: One/-", ".#if: Two/-"],
        ),
        (
            "#if X\nif One() then\n#else\nif Two() then\n#endif\nI := 1;",
            &[],
        ),
        (
            "I := 1 +\n#if X\n2\n#else\nOne()::A\n#endif\n;",
            &[".#if: One/0"],
        ),
        ("I := 1 +\n#if X\n2\n#else\nOne::A\n#endif\n;", &[]),
        // Break: without `Pragma` or `Comment` among what the callee may stand behind.
        (
            "#if X\nOne(I,\n#else\n#pragma warning disable AL0432\n// old\nTwo(I,\n#pragma warning restore AL0432\n#endif\n2);",
            &[".#if: One/1", ".#if: Two/1"],
        ),
        // Break: without `LogicalExpression`.
        (
            "#if X\nif One then\n#else\nif Ok and Two then\n#endif\nI := 1;",
            &[".#if: One/-", ".#if: Ok/-", ".#if: Two/-"],
        ),
        // Break: without `IsExpression`.
        (
            "#if X\nif One then\n#else\nif Two is ILogger then\n#endif\nI := 1;",
            &[".#if: One/-", ".#if: Two/-"],
        ),
        // The body holds an array's first index only. Break: without the `SubscriptExpression` arm.
        ("I := M[1, One()];", &[".#if: One/0"]),
        (
            "M[2, 1 + One(), Two()] := I;",
            &[".#if: One/0", ".#if: Two/0"],
        ),
        ("I := M[One()];\nI := M[One(), 1];\nTake(1, One());", &[]),
        // Breaks: each byte left out of `may_index_twice`.
        ("I := M[M[1], One()];", &[".#if: One/0"]),
        ("I := M[1 /*]*/, One()];", &[".#if: One/0"]),
        ("I := M[StrLen(']'), One()];", &[".#if: One/0"]),
        ("I := M[\"]\", One()];", &[".#if: One/0"]),
        (
            "I := M[1\n#region ]\n, One()];\n#endregion",
            &[".#if: One/0"],
        ),
    ] {
        let got = of("codeunit 50100 C", body);
        if got != want {
            wrong.push((body, got));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // As deep as it is long: no recursion, or the stack runs out.
    let long = format!(
        "I := 1 +\n#if X\n2\n#else\nOne(){}\n#endif\n;",
        " + 1".repeat(20_000)
    );
    assert_eq!(of("codeunit 50100 C", &long), [".#if: One/0"]);
}

/// ENG-1226: whether an expression outside the routines divides by something other than a written number
/// that isn't 0.
#[test]
fn a_division_outside_the_routines_is_kept() {
    let of = |field: &str, code: &str| {
        let src = format!(
            "page 50100 P\n{{\n    layout {{ area(Content) {{ field(F; {field}) {{ }} }} }}\n    trigger OnOpenPage() begin {code} end;\n}}\n"
        );
        let af = crate::parse(&src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean, "{src}");
        af.objects[0].expression_divides
    };
    let mut wrong = Vec::new();
    for (field, want) in [
        ("7 / N", true),
        ("7 div N", true),
        ("7 mod N", true),
        ("1 + F(2 * (7 / N))", true),
        ("7 / (3 - N)", true),
        ("7 / 0", true),
        ("7 / -(0.0)", true),
        ("7 / 0L", true),
        ("1 +\n#if X\n2\n#else\n7 / N\n#endif\n", true),
        // Operators that stand beside an `#if`, not in a division's node.
        ("F(7\n#if X\n/ N\n#endif\n)", true),
        ("F(7\n#if X\n* N\n#endif\n)", false),
        ("1 +\n#if X\n7 /\n#endif\nN", true),
        ("1 +\n#if X\n7 +\n#endif\nN", false),
        ("F(7\n#if X\n*\n#else\ndiv\n#endif\nN)", true),
        (
            "1 +\n#if X\n7\n#if Y\n/ N\n#endif\n#else\n1\n#endif\n",
            true,
        ),
        // A divisor that an `#if` changes.
        ("7 /\n#if X\nN +\n#endif\n2", true),
        ("7 / (2\n#if X\n- 2\n#endif\n)", true),
        ("Lines[7 div N].Kind::Item", true),
        ("Lines[7 div 2].Kind::Item", false),
        ("7 * N", false),
        ("N / 100", false),
        ("N / -(0.5)", false),
        ("N / 100L", false),
        ("'7 / N'", false),
        ("N", false),
    ] {
        if of(field, "") != want {
            wrong.push(field);
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // The routines' own divisions are operations of theirs, also in an arm that isn't read.
    assert!(!of("N", "N := 7 div N;"));
    assert!(!of("N", "N := 1 +\n#if X\n2\n#else\n7 div N\n#endif\n;"));
}

#[test]
fn a_page_reads_sources_and_properties_and_no_code() {
    let got = calls(
        r#"
page 50100 P
{
    SourceTable = T;
    PageType = Card;
    DataCaptionExpression = GetCap();
    layout
    {
        area(Content)
        {
            field(A; GetText()) { Visible = CanSee(1, 2); ApplicationArea = All; }
            field(B; Wrap(GetHelper().Total(), (Rec)."My Field")) { }
            field(C; GetBare) { trigger OnValidate() begin InCode(); end; }
            part(Sub; "Sub Page") { Enabled = IsOn(); SubPageLink = "No." = field(GetNo); }
            group(G) { Editable = not Locked(); }
        }
    }
    actions { area(Processing) { action(Post) { RunObject = page Q; Enabled = CanPost(); } } }
    local procedure GetText(): Text begin Other(); end;
}
"#,
    );
    assert_eq!(
        got,
        [
            ".datacaptionexpression: GetCap/0",
            "A.: GetText/0",
            "A.visible: CanSee/2",
            "B.: Wrap/2",
            "B.: GetHelper().Total/0",
            "B.: GetHelper/0",
            "B.: Rec.My Field/-",
            "B.: Rec/-",
            "C.: GetBare/-",
            "Sub.enabled: IsOn/0",
            "G.editable: Locked/0",
            "Post.enabled: CanPost/0",
        ]
    );
}

#[test]
fn extensions_read_their_modify_blocks() {
    assert_eq!(
        calls(
            r#"
pageextension 50101 E extends P
{
    layout
    {
        modify(Amount) { CaptionClass = GetCap(); }
        addlast(Content) { field(X; Extra()) { } }
    }
    actions { modify(Post) { Enabled = CanPost(); } }
}
"#
        ),
        [
            "Amount.captionclass: GetCap/0",
            "X.: Extra/0",
            "Post.enabled: CanPost/0",
        ]
    );
}

#[test]
fn table_fields_report_columns_request_pages_and_xmlports_are_read() {
    assert_eq!(
        calls(
            r#"
table 50100 T { fields { field(1; Price; Decimal) { CaptionClass = GetCap(1); InitValue = 5; } } }
"#
        ),
        ["Price.captionclass: GetCap/1"]
    );
    assert_eq!(
        calls(
            r#"
report 50100 R
{
    dataset { dataitem(Item; T) { column(X; GetX()) { AutoFormatExpression = Fmt(); } } }
    requestpage { layout { area(Content) { field(Y; GetY()) { } } } }
}
"#
        ),
        ["X.: GetX/0", "X.autoformatexpression: Fmt/0", "Y.: GetY/0",]
    );
    assert_eq!(
        calls(
            r#"
xmlport 50100 X
{
    schema { textelement(Root) { tableelement(Item; T) { fieldelement(No; Item."No.") { } } } }
    requestpage { layout { area(Content) { field(Y; GetY()) { } } } }
}
"#
        ),
        ["Y.: GetY/0"],
        "an XmlPort element's source is a field, never a call"
    );
}

#[test]
fn every_arm_is_read_with_its_build() {
    let af = crate::parse(
        r#"
page 50100 P
{
    layout
    {
        area(Content)
        {
#if CLEAN
            field(A; New()) { }
#else
            field(A; Old()) { }
#endif
        }
    }
}
"#,
    );
    let got: Vec<_> = af.objects[0]
        .declared_calls
        .iter()
        .map(|c| (&*c.name, c.build.clone()))
        .collect();
    assert_eq!(
        got,
        [
            ("New", vec![("CLEAN".to_string(), true)]),
            ("Old", vec![("CLEAN".to_string(), false)]),
        ]
    );
}

/// Every property the compiler knows is in one group: its value may be an expression
/// (read), holds no name (read, gives nothing), or names something else (skipped, so it
/// is in [`NAMES_SOMETHING_ELSE`]). A value kind or a property the table gains later
/// fails here until somebody decides.
#[test]
fn every_compiler_property_is_classified() {
    const EXPRESSION: &[&str] = &[
        "ClientSideBooleanExpression",
        "IntegerExpression",
        "StyleExpression",
        "TextExpression",
    ];
    const NO_NAME: &[&str] = &[
        "Boolean",
        "CommaSeparatedStrings",
        "DecimalPlaces",
        "Int32Literal",
        "Label",
        "Multilanguage",
        "StringLiteral",
    ];
    const NAME: &[&str] = &[
        "CalculationFormula",
        "CommaSeparated",
        "CommaSeparatedIdentifierEqualsIdentifierList",
        "CommaSeparatedIdentifierEqualsStringList",
        "CommaSeparatedIdentifierOrLiteral",
        "CommaSeparatedObjectNameReferences",
        "EnumLiteral",
        "Filters",
        "Image",
        "InherentEntitlements",
        "InherentPermissions",
        "Literal",
        "MemberReference",
        "ObjectReference",
        "OptionValues",
        "OrderBy",
        "PageFieldReference",
        "Permission",
        "PermissionSetPermissionList",
        "QualifiedObjectReference",
        "QueryDataItemLink",
        "ReportDataItemLink",
        "TableFilter",
        "TableRelation",
        "TableView",
    ];
    assert!(NAMES_SOMETHING_ELSE.is_sorted(), "binary_search needs it");
    // The folder the build took the grammar from.
    let table = std::path::Path::new(env!("AL_SYNTAX_GRAMMAR_DIR"))
        .join("tools/alc_facts/property-hosts.tsv");
    let text =
        std::fs::read_to_string(&table).unwrap_or_else(|e| panic!("{}: {e}", table.display()));
    let mut kinds = std::collections::BTreeMap::<String, Vec<&str>>::new();
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let cols: Vec<&str> = line.split('\t').collect();
        let &[name, _host, kind, ..] = cols.as_slice() else {
            panic!("not a property row: {line}");
        };
        kinds.entry(name.fold_identifier()).or_default().push(kind);
    }
    assert!(kinds.len() > 300, "the table has {} names", kinds.len());
    for (name, kinds) in &kinds {
        for k in kinds {
            assert!(
                [EXPRESSION, NO_NAME, NAME].iter().any(|g| g.contains(k)),
                "{name}: a new value kind {k}: may its value be an expression?"
            );
        }
        let expression = kinds.iter().any(|k| EXPRESSION.contains(k));
        let skip = !expression && kinds.iter().any(|k| NAME.contains(k));
        assert_eq!(
            NAMES_SOMETHING_ELSE.contains(&name.as_str()),
            skip,
            "{name} ({kinds:?})"
        );
    }
    for skipped in NAMES_SOMETHING_ELSE {
        assert!(kinds.contains_key(*skipped), "{skipped} is no property");
    }
}
