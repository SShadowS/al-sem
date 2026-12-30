//! ENG-163: the declared field references (`crate::declared_refs`, a pass of its
//! own since the speed fix), one test per node shape (spec §8, "Lowerer"). Each
//! row is shown as one line:
//! `kind target holder [via] [cond] [detail] @line:col` (1-based line, 0-based column).

use crate::ir::{DeclaredFieldRef, RefTarget};
use crate::parse;

/// The pass's per-object answers for `src`.
fn decl(src: &str) -> Vec<crate::ir::ObjectDeclaredRefs> {
    crate::declared_refs(src)
}

/// One object walk: the pass finds exactly the objects the lowerer lowers,
/// with their kinds and start bytes, in every container shape (a namespace,
/// an `#if` arm, `#else`, a split declaration header).
#[test]
fn the_pass_and_the_lowerer_find_the_same_objects() {
    let src = "namespace A.B;\n\ntable 50100 T { }\n#if X\npage 50101 P { SourceTable = T; }\n#else\npage 50101 P2 { }\n#endif\n#if Y\ntableextension 50102 E extends T { }\n#endif\nreport 50103 R { }\ncodeunit 50104 C { }\n";
    let af = parse(src);
    let lowered: Vec<_> = af
        .objects
        .iter()
        .map(|o| (o.kind, o.origin.byte().start))
        .collect();
    let found: Vec<_> = decl(src).iter().map(|d| (d.kind, d.start)).collect();
    assert_eq!(found, lowered);
    assert_eq!(found.len(), 6, "every object, every container: {found:?}");
}

/// ENG-1201: a comment or a line break inside a `namespace` or `using` name is no part of it, nor is a
/// directive line, which alc 18.0.41 takes there and after `extends`. Break: take the node's text in
/// `namespace_name`.
#[test]
fn a_comment_inside_a_namespace_is_no_part_of_it() {
    for (name, want) in [
        ("A.B", "A.B"),
        ("A./* old */B", "A.B"),
        ("A.\n    B", "A.B"),
        ("A.\n#pragma warning disable\nB", "A.B"),
        ("A", "A"),
    ] {
        let af = parse(&format!(
            "namespace {name};\nusing {name};\ntable 50100 T {{ }}\n"
        ));
        let o = &af.objects[0];
        assert_eq!(o.namespace.as_deref(), Some(want), "{name}");
        assert_eq!(o.using_namespaces, [want], "{name}");
    }
}

fn row(r: &DeclaredFieldRef) -> String {
    let target = match &r.target {
        RefTarget::Host { field, bare } => {
            format!("host:{field}{}", if *bare { "(bare)" } else { "" })
        }
        RefTarget::Dotted { segments } => format!("dotted:{}", segments.join("|")),
        RefTarget::InTarget { segments, field } => {
            format!("in:{}:{field}", segments.join("|"))
        }
        RefTarget::Variable { var, field } => format!("var:{var}.{field}"),
        RefTarget::LinkedPage { pages, field } => format!("page:{}:{field}", pages.join("|")),
        RefTarget::Unread { text } => format!("unread:{text}"),
    };
    let mut s = format!("{} {target} {}", r.kind.as_str(), r.holder);
    if let Some(v) = r.via {
        s += &format!(" [{}]", v.as_str());
    }
    if r.conditional {
        s += " [cond]";
    }
    let d = &r.detail;
    if let Some(f) = d.function {
        s += &format!(" fn={}", f.as_str());
    }
    if let Some((k, n)) = d.branch {
        s += &format!(" branch={k}/{n}");
    }
    if let Some(c) = &d.condition {
        s += &format!(" if=({c})");
    }
    if let Some(f) = d.form {
        s += &format!(" form={}", f.as_str());
    }
    if let Some(l) = d.link {
        s += &format!(" link={}", l.as_str());
    }
    s + &format!(" @{}:{}", r.origin.start.row + 1, r.origin.start.column)
}

fn rows(src: &str) -> Vec<String> {
    decl(src)
        .iter()
        .flat_map(|o| o.refs.iter().map(row))
        .collect()
}

#[test]
fn page_columns_by_expression_shape() {
    let src = r#"page 50100 "P Card"
{
    SourceTable = "P Item";
    layout
    {
        area(Content)
        {
            field(C1; Rec.Code) { }
            field(C2; Code) { }
            field(C3; Format(Rec.Code)) { }
            field(C4; Code + '') { }
            field(C5; V.Code) { }
            field(C6; Rec.Calc(Rec.Code)) { }
            field(C7; Format(Code)) { }
            field(C8; 'x') { }
            field(C9; CurrPage.Caption) { }
        }
    }
    var V: Record "P Item";
}
"#;
    assert_eq!(
        rows(src),
        vec![
            "column host:Code C1 [rec] @8:22",
            "column host:Code(bare) C2 [bare] @9:22",
            "column host:Code C3 [in-call-argument] @10:29",
            "column host:Code(bare) C4 [in-expression] @11:22",
            "column var:V.Code C5 [variable] @12:22",
            "column host:Code C6 [in-call-argument] @13:31",
            "column host:Code(bare) C7 [in-call-argument] @14:29",
        ]
    );
}

/// ENG-595: a report's request page tables are read twice, by this pass and by the lowerer
/// (`ObjectDecl::request_page_tables`, for the resolver). Both copies agree on every report of
/// the corpus fixtures and on each `#if` shape (an arm around the property, around the request
/// page, in the value, in a split declaration, in a var-section tail). Break: in
/// `schema/kind_policy.rs`, take `PreprocSplitVarSectionTail` out of `Arms` -> the var-tail shape fails.
#[test]
fn the_lowerer_reads_the_same_request_page_tables() {
    let shapes = [
        "namespace My.Ns;\nreport 50100 \"R A\"\n{\n    requestpage\n    {\n#if CLEAN\n        SourceTable = \"Sales Header\";\n#else\n        SourceTable = Ns.\"Sales Line\";\n#endif\n    }\n}\n",
        "report 50101 \"R B\"\n{\n#if CLEAN\n    requestpage\n    {\n        SourceTable = Customer;\n    }\n#else\n    requestpage\n    {\n        SourceTable = Vendor;\n    }\n#endif\n}\n",
        "#if CLEAN\nreport 50102 \"R C\"\n#else\nreport 50102 \"R C Old\"\n#endif\n{\n    requestpage\n    {\n        SourceTable = \"Item\";\n    }\n}\n",
        "report 50105 \"R F\"\n{\n    var\n        X: Integer;\n#if CLEAN\n        Y: Integer;\n\n    requestpage\n    {\n        SourceTable = \"Item\";\n    }\n#else\n        Y: Decimal;\n\n    requestpage\n    {\n        SourceTable = \"Vendor\";\n    }\n#endif\n}\n",
        "report 50107 \"R H\"\n{\n    requestpage\n    {\n        SourceTable =\n#if CLEAN\n            \"Item\"\n#else\n            \"Vendor\"\n#endif\n            ;\n    }\n}\n",
    ];
    let mut sources: Vec<(String, String)> = shapes
        .iter()
        .enumerate()
        .map(|(i, s)| (format!("shape {i}"), s.to_string()))
        .collect();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests");
    let mut dirs = vec![root.join("r0-corpus"), root.join("fixtures")];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(&d).expect("a readable dir") {
            let p = e.expect("an entry").path();
            if p.is_dir() {
                dirs.push(p);
            } else if p.extension().is_some_and(|x| x == "al")
                && let Ok(src) = std::fs::read_to_string(&p)
            {
                sources.push((p.display().to_string(), src));
            }
        }
    }
    let (mut reports, mut with_tables, mut wrong) = (0, 0, Vec::new());
    for (name, src) in &sources {
        let refs = decl(src);
        for o in parse(src).objects {
            if o.kind != crate::ir::ObjectKind::Report {
                continue;
            }
            reports += 1;
            let pass = refs
                .iter()
                .find(|d| d.kind == o.kind && d.start == o.origin.byte().start)
                .map(|d| d.request_page_tables.clone())
                .unwrap_or_default();
            with_tables += usize::from(!pass.is_empty());
            if pass != o.request_page_tables {
                wrong.push(format!(
                    "{name}: pass {pass:?}, lowerer {:?}",
                    o.request_page_tables
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
    assert!(
        with_tables > shapes.len() && reports > with_tables,
        "precondition: reports with and without a request page table ({reports}, {with_tables})"
    );
}

#[test]
fn request_page_columns_and_their_source_table() {
    let src = r#"report 50104 R
{
    requestpage
    {
        SourceTable = "P Item";
        layout { area(Content) { field(RC; Rec.Code) { } } }
    }
}
"#;
    assert_eq!(
        decl(src)[0].request_page_tables,
        vec!["\"P Item\"".to_string()]
    );
    assert_eq!(
        rows(src),
        vec!["request-page-column host:Code RC [rec] @6:43"]
    );
}

#[test]
fn calc_formula_target_and_where_value_forms() {
    let src = r#"table 50100 "P Item"
{
    fields
    {
        field(3; Total; Decimal)
        {
            FieldClass = FlowField;
            CalcFormula = sum("P Entry".Amount where("Item Code" = field(Code), "Date" = field(upperlimit("Date Filter")), Code2 = field(filter("Code Filter")), Code3 = field(upperlimit(filter("Code Filter"))), Code4 = filter(<> ''), Code5 = const('X')));
        }
        field(4; N; Integer) { FieldClass = FlowField; CalcFormula = count(Ns."P Entry" where("Item Code" = field(Code))); }
        field(5; L; Code[20]) { FieldClass = FlowField; CalcFormula = lookup(Ns."P Entry".Amount); }
    }
}
"#;
    let s = "P Entry|Amount";
    assert_eq!(
        rows(src),
        vec![
            format!("calc-formula-source dotted:{s} Total fn=sum @8:30"),
            format!("calc-formula-filter in:{s}:Item Code Total fn=sum @8:53"),
            "calc-formula-filter-value host:Code Total fn=sum form=field @8:73".to_string(),
            format!("calc-formula-filter in:{s}:Date Total fn=sum @8:80"),
            "calc-formula-filter-value host:Date Filter Total fn=sum form=upperlimit @8:106"
                .to_string(),
            format!("calc-formula-filter in:{s}:Code2 Total fn=sum @8:123"),
            "calc-formula-filter-value host:Code Filter Total fn=sum form=filter @8:144"
                .to_string(),
            format!("calc-formula-filter in:{s}:Code3 Total fn=sum @8:161"),
            "calc-formula-filter-value host:Code Filter Total fn=sum form=upperlimit-filter @8:193"
                .to_string(),
            format!("calc-formula-filter in:{s}:Code4 Total fn=sum @8:211"),
            format!("calc-formula-filter in:{s}:Code5 Total fn=sum @8:234"),
            "calc-formula-source dotted:Ns|P Entry N fn=count @10:75".to_string(),
            "calc-formula-filter in:Ns|P Entry:Item Code N fn=count @10:94".to_string(),
            "calc-formula-filter-value host:Code N fn=count form=field @10:114".to_string(),
            "calc-formula-source dotted:Ns|P Entry|Amount L fn=lookup @11:77".to_string(),
        ]
    );
}

#[test]
fn table_relation_branches_conditions_and_where() {
    let src = r#"table 50100 "P Item"
{
    fields
    {
        field(6; Rel; Code[20]) { TableRelation = "P Entry"; }
        field(8; Rel2; Code[20]) { TableRelation = if (Kind = const(A)) "P Entry"."Item Code" where(Code2 = field(Code)) else if (Kind = const(B)) "P Item".Code else "P Item"; }
    }
}
"#;
    assert_eq!(
        rows(src),
        vec![
            "table-relation-target dotted:P Entry Rel @5:50",
            "table-relation-target dotted:P Entry|Item Code Rel2 branch=1/3 if=(Kind = const(A)) @6:72",
            "table-relation-condition host:Kind Rel2 branch=1/3 if=(Kind = const(A)) @6:55",
            "table-relation-filter in:P Entry|Item Code:Code2 Rel2 branch=1/3 if=(Kind = const(A)) @6:100",
            "table-relation-filter-value host:Code Rel2 branch=1/3 if=(Kind = const(A)) form=field @6:114",
            "table-relation-target dotted:P Item|Code Rel2 branch=2/3 if=(Kind = const(B)) @6:147",
            "table-relation-condition host:Kind Rel2 branch=2/3 if=(Kind = const(B)) @6:130",
            "table-relation-target dotted:P Item Rel2 branch=3/3 @6:166",
        ]
    );
}

#[test]
fn page_control_relation_table_extension_modify_and_links() {
    let src = r#"page 50100 "P Card"
{
    SourceTable = "P Item";
    layout
    {
        area(Content)
        {
            field(C1; Rec.Code) { TableRelation = "P Entry"."Item Code" where(Code2 = const('X')); }
            part(Lines; "P Lines") { SubPageLink = "Item Code" = field(Code), Code2 = field(filter(Code)), Code3 = const('A'); }
        }
    }
    actions
    {
        area(Processing)
        {
            action(A1) { RunObject = page "P Lines"; RunPageLink = "Item Code" = field(Code); }
        }
    }
}
tableextension 50103 TX extends "P Item"
{
    fields
    {
        modify(Code) { TableRelation = "P Entry"; }
    }
}
pageextension 50104 PX extends "P Card"
{
    layout
    {
        modify(C1) { TableRelation = "P Other"; }
    }
}
"#;
    assert_eq!(
        rows(src),
        vec![
            "column host:Code C1 [rec] @8:22",
            "table-relation-target dotted:P Entry|Item Code C1 @8:50",
            "table-relation-filter in:P Entry|Item Code:Code2 C1 @8:78",
            "link-filter page:\"P Lines\":Item Code Lines link=SubPageLink @9:51",
            "link-value host:Code Lines form=field link=SubPageLink @9:71",
            "link-filter page:\"P Lines\":Code2 Lines link=SubPageLink @9:78",
            "link-value host:Code Lines form=filter link=SubPageLink @9:99",
            "link-filter page:\"P Lines\":Code3 Lines link=SubPageLink @9:107",
            "link-filter page:page \"P Lines\":Item Code A1 link=RunPageLink @16:67",
            "link-value host:Code A1 form=field link=RunPageLink @16:87",
            "table-relation-target dotted:P Entry Code @24:39",
        ]
    );
}

#[test]
fn preproc_conditional_table_relation() {
    let src = r#"table 50100 "P Item"
{
    fields
    {
        field(1; A; Code[20])
        {
            TableRelation =
#if X
                "P Entry"
#else
                "P Other"
#endif
                ;
        }
        field(2; B; Code[20])
        {
            TableRelation = if (Kind = const(A)) "P Entry"
#if X
            else if (Kind = const(B)) "P Item".Code
#endif
            else "P Item";
        }
    }
}
"#;
    assert_eq!(
        rows(src),
        vec![
            "table-relation-target dotted:P Entry A [cond] @9:16",
            "table-relation-target dotted:P Other A [cond] @11:16",
            "table-relation-target dotted:P Entry B branch=1/3 if=(Kind = const(A)) @17:49",
            "table-relation-condition host:Kind B branch=1/3 if=(Kind = const(A)) @17:32",
            "table-relation-target dotted:P Item|Code B [cond] branch=2/3 if=(Kind = const(B)) @19:38",
            "table-relation-condition host:Kind B [cond] branch=2/3 if=(Kind = const(B)) @19:21",
            "table-relation-target dotted:P Item B branch=3/3 @21:17",
        ]
    );
}

#[test]
fn preproc_conditional_where_and_link_values() {
    let src = r#"table 50100 "P Item"
{
    fields
    {
        field(3; C; Decimal)
        {
            CalcFormula = sum("P Entry".Amount where("Item Code" = field(Code)
#if X
            , Code2 = const('X')
#endif
            ));
        }
    }
}
page 50101 P
{
    layout { area(Content) { part(L; "P Lines") { SubPageLink = A = field(A)
#if X
        , B = field(B)
#endif
        ; } } }
}
"#;
    assert_eq!(
        rows(src),
        vec![
            "calc-formula-source dotted:P Entry|Amount C fn=sum @7:30",
            "calc-formula-filter in:P Entry|Amount:Item Code C fn=sum @7:53",
            "calc-formula-filter-value host:Code C fn=sum form=field @7:73",
            "calc-formula-filter in:P Entry|Amount:Code2 C [cond] fn=sum @9:14",
            "link-filter page:\"P Lines\":A L link=SubPageLink @17:64",
            "link-value host:A L form=field link=SubPageLink @17:74",
            "link-filter page:\"P Lines\":B L [cond] link=SubPageLink @19:10",
            "link-value host:B L [cond] form=field link=SubPageLink @19:20",
        ]
    );
}

#[test]
fn a_column_in_an_if_arm_and_an_unread_value() {
    let src = r#"page 50100 "P Card"
{
    SourceTable = "P Item";
    layout
    {
        area(Content)
        {
#if X
            field(C5; V.Code) { }
#endif
            field(C6; Enum::"X Kind"::A) { }
            field(C7; Rec.Code) { TableRelation = "P Entry" where(Code2 = ; }
        }
    }
}
"#;
    let got = rows(src);
    // An enum literal names no field: no row, not an unread one (lowerer review).
    assert_eq!(got[0], "column var:V.Code C5 [variable] [cond] @9:22");
    assert_eq!(got[1], "column host:Code C7 [rec] @12:22");
    assert_eq!(got.len(), 3, "{got:?}");
    assert!(
        got[2].starts_with("table-relation-target unread:"),
        "a value holding a parse error is unread: {got:?}"
    );
}

/// Lowerer review (ENG-163): headers chosen per `#if` arm with one shared body
/// (`preproc_split_field`, `preproc_split_part`, `preproc_split_table_field`):
/// every arm's column, the body's properties under the first arm's name, all
/// conditional; a split part links to each arm's target.
#[test]
fn split_headers_give_every_arm() {
    let src = r#"page 50100 "P Card"
{
    SourceTable = "P Item";
    layout
    {
        area(Content)
        {
#if A
            field(F1; Rec.NameA)
#else
            field(F2; Rec.NameB)
#endif
            { TableRelation = Item; }
#if A
            part(P1; "Pg A")
#else
            part(P2; "Pg B")
#endif
            { SubPageLink = K = field(Code); }
        }
    }
}
table 50101 T
{
    fields
    {
#if A
        field(1; F1; Code[20])
#else
        field(1; F2; Code[20])
#endif
        { TableRelation = Item; }
    }
}
"#;
    assert_eq!(
        rows(src),
        vec![
            "column host:NameA F1 [rec] [cond] @9:22",
            "column host:NameB F2 [rec] [cond] @11:22",
            "table-relation-target dotted:Item F1 [cond] @13:30",
            "link-filter page:\"Pg A\"|\"Pg B\":K P1 [cond] link=SubPageLink @19:28",
            "link-value host:Code P1 [cond] form=field link=SubPageLink @19:38",
            "table-relation-target dotted:Item F1 [cond] @32:26",
        ]
    );
}

/// Lowerer review (ENG-163): a `where` an `#if` group adds after a relation's
/// target belongs to that branch, conditional.
#[test]
fn a_where_added_by_an_if_group() {
    let src = r#"table 50101 T
{
    fields
    {
        field(1; A; Code[20])
        {
            TableRelation = Customer
#if Q
                where (X = field(Y))
#endif
                ;
        }
    }
}
"#;
    assert_eq!(
        rows(src),
        vec![
            "table-relation-target dotted:Customer A @7:28",
            "table-relation-filter in:Customer:X A [cond] @9:23",
            "table-relation-filter-value host:Y A [cond] form=field @9:33",
        ]
    );
}

/// Lowerer review r2 (ENG-163), findings 1, 3-5: columns inside a split brace
/// close are in an arm; a page extension's `modify(Action)` gives no row; an
/// `#if` inside a column's call arguments gives each arm's field; a field named
/// like a keyword is a bare column.
///
/// DISCRIMINATION (2026-11-24): break: `walk_split` never sets `conditional`
/// (`ctx.conditional` alone): fails here (B and C lose `[cond]`); reverted,
/// passes.
#[test]
fn split_brace_close_action_modify_if_arguments_and_keyword_names() {
    let src = r#"page 50000 P
{
    layout
    {
        area(Content)
        {
            field(A; Rec.A) { }
#if X
            field(B; Rec.B) { }
        }
#else
            field(C; Rec.C) { }
        }
#endif
        area(FactBoxes) { }
    }
}
page 50001 Q
{
    layout
    {
        area(Content)
        {
            field(D; Foo(
#if X
                Rec.D
#else
                Rec.E
#endif
                )) { }
            field(K; Action) { }
        }
    }
}
pageextension 50002 PE extends P
{
    actions
    {
        modify(Act) { RunPageLink = A = field(B); }
    }
}
"#;
    assert_eq!(
        rows(src),
        vec![
            "column host:A A [rec] @7:21",
            "column host:B B [rec] [cond] @9:21",
            "column host:C C [rec] [cond] @12:21",
            "column host:D D [in-call-argument] [cond] @26:16",
            "column host:E D [in-call-argument] [cond] @28:16",
            "column host:Action(bare) K [bare] @31:21",
        ]
    );
}

/// Lowerer review r2 (ENG-163), finding 2: an `#if` group as an `if`'s `then`
/// relation keeps the `if`'s condition on each arm.
///
/// DISCRIMINATION (2026-11-24): break: the `then` relation walked with no
/// condition (`walk(then, cond, None, out)`): fails here, and in
/// `table_relation_branches_conditions_and_where` and
/// `preproc_conditional_table_relation`; reverted, passes.
#[test]
fn an_if_group_as_then_relation_keeps_the_condition() {
    let src = r#"table 50000 T
{
    fields
    {
        field(1; A; Code[20])
        {
            TableRelation = if (T = const(1))
#if X
              U.X
#else
              U.Y
#endif
              else V;
        }
    }
}
"#;
    assert_eq!(
        rows(src),
        vec![
            "table-relation-target dotted:U|X A [cond] branch=1/3 if=(T = const(1)) @9:14",
            "table-relation-condition host:T A [cond] branch=1/3 if=(T = const(1)) @7:32",
            "table-relation-target dotted:U|Y A [cond] branch=2/3 if=(T = const(1)) @11:14",
            "table-relation-condition host:T A [cond] branch=2/3 if=(T = const(1)) @7:32",
            "table-relation-target dotted:V A branch=3/3 @13:19",
        ]
    );
}

/// Code review r1 (finding 3, confirmation 5c): `Recs[i, j].F` names field `F`
/// of the array variable `Recs`, and every index is an expression of its own.
///
/// DISCRIMINATION (2026-11-25): break: only the first index walked (the loop
/// over the subscript's children `take(2)`: the array and one index): fails here
/// (`Rec.B`'s row gone); reverted, passes.
#[test]
fn a_subscripted_receiver_walks_every_index() {
    let src = r#"page 50000 P
{
    SourceTable = T;
    layout { area(Content) { field(X; Recs[Rec.A, Rec.B].Name) { } } }
}
"#;
    assert_eq!(
        rows(src),
        vec![
            "column host:A X [in-expression] @4:43",
            "column host:B X [in-expression] @4:50",
            "column var:Recs.Name X [variable] @4:38",
        ]
    );
}

/// Review sol r6, finding 4: when a build may take no `RunObject`, an empty
/// entry stands for it: an `#if` chain without `#else` (A1, A4). An
/// unconditional `RunObject` (A2), or a chain with `#else` whose every arm has
/// one (A3), adds none.
///
/// DISCRIMINATION (2026-11-26): break: `absent_arm` always false: fails at
/// "only in an arm" (no empty entry); reverted, passes.
/// DISCRIMINATION (else arm, 2026-11-27): break: `every_build_runs` ignores
/// `#else` (a chain never covers every build): fails at "every arm" (an empty
/// entry); reverted, passes.
#[test]
fn a_build_without_run_object_is_an_entry() {
    let src = r#"page 50100 "P Card"
{
    actions
    {
        area(Processing)
        {
            action(A1)
            {
#if X
                RunObject = page "P Lines";
#endif
                RunPageLink = Code = field(Id);
            }
            action(A2) { RunObject = page "P Lines"; RunPageLink = Code = field(Id); }
            action(A3)
            {
#if X
                RunObject = page "P Lines";
#elif Y
                RunObject = page "P Lines";
#else
                RunObject = page "P Lines";
#endif
                RunPageLink = Code = field(Id);
            }
            action(A4)
            {
#if X
                RunObject = page "P Lines";
#elif Y
                RunObject = page "P Lines";
#endif
                RunPageLink = Code = field(Id);
            }
            action(A5)
            {
#if X
                RunObject = page "P Lines";
                RunPageLink = Code = field(Id);
#endif
            }
            action(A6)
            {
#if X
                RunObject = page "P Lines";
                RunPageLink = Code = field(Id);
#else
                RunObject = codeunit "P Cu";
#endif
            }
            action(A7)
            {
#if X
                RunObject = page "P Other";
#else
                RunObject = page "P Lines";
                RunPageLink = Code = field(Id);
#endif
            }
            action(A8)
            {
                RunObject =
#if X
                    page "P Lines";
#endif
                RunPageLink = Code = field(Id);
            }
            action(A9)
            {
                RunObject =
#if X
                    page "P Lines";
#else
                    page "P Lines";
#endif
                RunPageLink = Code = field(Id);
            }
            action(A10)
            {
                RunObject =
#if X
                    page "P Lines"
#endif
                    ;
                RunPageLink = Code = field(Id);
            }
        }
    }
}
"#;
    let got = rows(src);
    let pages = |holder: &str| -> Vec<String> {
        got.iter()
            .filter(|r| r.starts_with("link-filter") && r.contains(&format!(" {holder} ")))
            .map(|r| r.split(':').nth(1).unwrap_or("").to_string())
            .collect()
    };
    assert_eq!(
        pages("A1"),
        ["page \"P Lines\"|"],
        "only in an arm: {got:?}"
    );
    assert_eq!(pages("A2"), ["page \"P Lines\""], "unconditional: {got:?}");
    assert_eq!(
        pages("A3"),
        ["page \"P Lines\"|page \"P Lines\"|page \"P Lines\""],
        "every arm: {got:?}"
    );
    assert_eq!(
        pages("A4"),
        ["page \"P Lines\"|page \"P Lines\"|"],
        "no else: {got:?}"
    );
    // The link in the RunObject's own arm: every build with the link runs
    // the page (review Fable r7, finding 3).
    assert_eq!(pages("A5"), ["page \"P Lines\""], "one arm: {got:?}");
    // A sibling arm cannot coexist with the link: its codeunit does not
    // downgrade it, and its page is no target (review sol r7, finding 2).
    assert_eq!(
        pages("A6"),
        ["page \"P Lines\""],
        "sibling codeunit: {got:?}"
    );
    assert_eq!(pages("A7"), ["page \"P Lines\""], "sibling page: {got:?}");
    assert!(
        !got.iter().any(|r| r.contains("P Other")),
        "a sibling-only target gives no row: {got:?}"
    );
    // A whole-value `#if` without `#else` leaves a build with no `RunObject`;
    // with one, every build runs the page (review sol r8, finding 3). alc
    // 18.0.41: A9 compiles with and without `X`; A8 and A10 compile only with
    // `X` defined (without it the build reads `RunObject = …;` with no value,
    // AL0198/AL0104), as every such no-`#else` spelling does.
    assert_eq!(
        pages("A8"),
        ["page \"P Lines\"|"],
        "whole value, no else: {got:?}"
    );
    assert_eq!(
        pages("A9"),
        ["page \"P Lines\"|page \"P Lines\""],
        "whole value, else: {got:?}"
    );
    // Fable r8's probe spelling: the `;` after `#endif`.
    assert_eq!(
        pages("A10"),
        ["page \"P Lines\"|"],
        "whole value, `;` after: {got:?}"
    );
}

/// Review sol r9, finding 1: a page's or request page's `SourceTable` set in
/// some builds only is marked; set in every build (unconditional, or every
/// arm of a chain with `#else`), or not at all, it is not.
#[test]
fn a_source_table_in_some_builds_is_marked() {
    let absent = |src: &str| decl(src)[0].host_table_absent;
    let page = |props: &str| format!("page 50100 P\n{{\n{props}\n}}\n");
    assert!(!absent(&page("    SourceTable = \"T\";")), "unconditional");
    assert!(!absent(&page("")), "none");
    assert!(
        absent(&page("#if X\n    SourceTable = \"T\";\n#endif")),
        "#if, no #else"
    );
    assert!(
        !absent(&page(
            "#if X\n    SourceTable = \"T\";\n#else\n    SourceTable = \"U\";\n#endif"
        )),
        "every arm"
    );
    assert!(
        absent(&page(
            "#if X\n    SourceTable = \"T\";\n#elif Y\n    SourceTable = \"U\";\n#endif"
        )),
        "#elif, no #else"
    );
    assert!(
        absent(&page(
            "    SourceTable =\n#if X\n        \"T\"\n#endif\n        ;"
        )),
        "whole value, no #else"
    );
    assert!(
        !absent(&page(
            "    SourceTable =\n#if X\n        \"T\"\n#else\n        \"U\"\n#endif\n        ;"
        )),
        "whole value, #else"
    );
    let report =
        |props: &str| format!("report 50101 R\n{{\n    requestpage\n    {{\n{props}\n    }}\n}}\n");
    assert!(
        absent(&report("#if X\n        SourceTable = \"T\";\n#endif")),
        "request page, #if, no #else"
    );
    assert!(
        !absent(&report("        SourceTable = \"T\";")),
        "request page"
    );
}

/// Review sol r10: a file's namespace on each object, an `extends` target's
/// qualifier, and a table field declared in an `#if` arm (alone `conditional`).
#[test]
fn namespaces_and_conditional_fields_are_read() {
    let src = r#"namespace A.B;

table 50100 T
{
    fields
    {
        field(1; Code; Code[20]) { }
#if X
        field(2; Pic; Media) { }
#endif
    }
}

tableextension 50101 TX extends C.D."Base T"
{
}

pageextension 50102 PX extends 50103
{
}
"#;
    let af = parse(src);
    assert!(
        af.objects
            .iter()
            .all(|o| o.namespace.as_deref() == Some("A.B")),
        "namespace"
    );
    let flags: Vec<(String, bool)> = af.objects[0]
        .fields
        .iter()
        .map(|f| (f.name.clone(), f.conditional))
        .collect();
    assert_eq!(
        flags,
        [("Code".to_string(), false), ("Pic".to_string(), true)]
    );
    assert_eq!(af.objects[1].extends_target.as_deref(), Some("Base T"));
    assert_eq!(af.objects[1].extends_namespace.as_deref(), Some("C.D"));
    assert_eq!(af.objects[2].extends_target.as_deref(), Some("50103"));
    assert_eq!(af.objects[2].extends_namespace, None);
    assert_eq!(
        parse("table 50104 U { }").objects[0].namespace.as_deref(),
        Some("")
    );
}

/// ENG-1285: the namespace of a file that one `#if` holds whole. `namespace` stays not known.
///
/// Break, one at a time in `namespace_with_the_file`: each condition; its own row fails.
#[test]
fn the_namespace_inside_the_if_that_holds_the_whole_file_is_read() {
    let table = "table 50100 T { }\n";
    for (what, src, right) in [
        (
            "whole",
            format!("#if not X\nnamespace A.B;\nusing C;\n{table}#endif\n"),
            Some("A.B"),
        ),
        (
            "comments and a pragma outside",
            format!(
                "// licence\n#pragma warning disable AL0432\n#if X\nnamespace A.B;\n{table}#endif\n/* end */\n"
            ),
            Some("A.B"),
        ),
        (
            "another arm",
            format!("#if X\nnamespace A;\n{table}#else\nnamespace B;\n{table}#endif\n"),
            None,
        ),
        (
            "an empty other arm",
            format!("#if X\nnamespace A;\n{table}#else\n#endif\n"),
            None,
        ),
        (
            "another arm by `#elif`",
            format!("#if X\nnamespace A;\n{table}#elif Y\n{table}#endif\n"),
            None,
        ),
        (
            "the line alone",
            format!("#if X\nnamespace A;\n#endif\n{table}"),
            None,
        ),
        (
            "an object after it",
            format!("#if X\nnamespace A;\n{table}#endif\ntable 50101 U {{ }}\n"),
            None,
        ),
        (
            "two groups",
            format!("#if X\nnamespace A;\n{table}#endif\n#if Y\ntable 50101 U {{ }}\n#endif\n"),
            None,
        ),
        (
            "an `#if` round the line inside",
            format!("#if X\n#if Y\nnamespace A;\n#else\nnamespace B;\n#endif\n{table}#endif\n"),
            None,
        ),
    ] {
        let af = parse(&src);
        let o = &af.objects[0];
        assert_eq!(o.namespace, None, "{what}");
        assert_eq!(o.namespace_with_the_file.as_deref(), right, "{what}");
    }
    // Without its `#endif` the file is one error node: no object is lowered from it today, so ask the reader.
    let src = format!("#if X\nnamespace A;\n{table}");
    let tree = crate::raw::FlatTree::parse(&src);
    assert_eq!(super::namespace_with_the_file(tree.root(), &src), None);
}

/// Review sol r11 / Fable r11: a file's `using` lines; a `namespace` line in
/// an `#if` arm only (not known: `None`); a split field header (its first
/// arm's name only: conditional); a key whose member list holds an `#if`
/// group, and a key in an arm (conditional), against a plain one.
#[test]
fn usings_conditional_namespace_split_fields_and_keys_are_read() {
    let src = r#"namespace A;

using B.C;
using D;
#if Y
using E;
#endif

table 50100 T
{
    fields
    {
        field(1; Code; Code[20]) { }
        field(2; Id; Code[20]) { }
#if X
        field(3; V; Code[20])
#else
        field(3; W; Code[20])
#endif
        {
        }
    }
    keys
    {
        key(PK;
#if X
            Code
#else
            Id
#endif
            )
        {
        }
        key(K2; Id) { }
#if X
        key(K3; Code) { }
#endif
    }
}
"#;
    let af = parse(src);
    assert_eq!(af.objects[0].using_namespaces, ["B.C", "D"]);
    assert_eq!(
        af.objects[0].using_namespaces_in_arms,
        ["E"],
        "a using in an arm (sol r12)"
    );
    let split: Vec<(String, bool)> = af.objects[0]
        .fields
        .iter()
        .map(|f| (f.name.clone(), f.conditional))
        .collect();
    assert_eq!(
        split,
        [
            ("Code".to_string(), false),
            ("Id".to_string(), false),
            ("V".to_string(), true),
            ("W".to_string(), true)
        ],
        "every arm's header is a conditional field (sol r12)"
    );
    assert_eq!(af.objects[0].keys_conditional, [true, false, true]);
    let in_arm = parse("#if X\nnamespace A;\n#endif\n\ntable 50101 U { }\n");
    assert_eq!(in_arm.objects[0].namespace, None, "a namespace in an arm");
}

/// Fable r15: `#pragma implicitwith disable` / `restore` decide each object's
/// implicit-`with` state where it starts; a pragma in an `#if` arm before it
/// leaves it not known. ENG-595: a pragma inside an object does not change that
/// object's state (it does count for the objects after it).
///
/// The walk that finds the pragmas is a loop (a recursive one overflowed
/// `parse::tests`' 1 MiB-stack deep-expression tests from r15 to r17, found by
/// the full task gate). DISCRIMINATION P65 (2026-11-29): break: the found
/// pragmas are not sorted into document order: fails (`E` reads `Some(true)`:
/// in the walk's order a top-level `disable` comes after the `#if` arm's
/// pragma); reverted, passes.
#[test]
fn implicit_with_pragma_state_per_object() {
    let src = r#"table 50100 A { }
#pragma implicitwith disable
table 50101 B { }
#pragma implicitwith restore
table 50102 C { }
page 50103 D
{
#pragma implicitwith disable
}
#if X
#pragma implicitwith disable
#endif
table 50104 E { }
#pragma implicitwith disable
table 50105 F { }
"#;
    let af = parse(src);
    let got: Vec<(String, Option<bool>)> = af
        .objects
        .iter()
        .map(|o| (o.name.clone(), o.implicit_with_off))
        .collect();
    assert_eq!(
        got,
        [
            ("A".to_string(), Some(false)),
            ("B".to_string(), Some(true)),
            ("C".to_string(), Some(false)),
            // ENG-595: a pragma inside the object leaves its header's state (alc 18.0.41,
            // probe `partial2`); was `None`.
            ("D".to_string(), Some(false)),
            ("E".to_string(), None),
            ("F".to_string(), Some(true)),
        ]
    );
}

/// ENG-595 (alc 18.0.41, probe `partial2`): the object's state is the one at its
/// header, the request page's the one at `requestpage`, and the request pages
/// are recorded. Shapes R1 (off at the header, restored before `requestpage`),
/// R2 (on at the header, off before `requestpage`), P2 (a pragma between the
/// header and `{`), and two request pages in `#if` arms that read differently.
#[test]
fn implicit_with_state_at_header_and_request_page() {
    let src = r#"#pragma implicitwith disable
report 50130 R1
{
#pragma implicitwith restore
    requestpage
    {
    }
}
report 50131 R2
{
#pragma implicitwith disable
    requestpage
    {
    }
#pragma implicitwith restore
}
page 50121 P2
#pragma implicitwith disable
{
}
#pragma implicitwith restore
report 50132 R3
{
#if X
    requestpage
    {
    }
#else
#pragma implicitwith disable
    requestpage
    {
    }
#endif
}
"#;
    let af = parse(src);
    let got: Vec<(&str, Option<bool>, Option<bool>, usize)> = af
        .objects
        .iter()
        .map(|o| {
            (
                o.name.as_str(),
                o.implicit_with_off,
                o.request_page_implicit_with_off,
                o.request_pages.len(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            ("R1", Some(true), Some(false), 1),
            ("R2", Some(false), Some(true), 1),
            // The `disable` after P2's header is in force from there on.
            ("P2", Some(false), Some(false), 0),
            ("R3", Some(false), None, 2),
        ]
    );
}

/// ENG-1177: a pragma in an `#if` is in some builds only, whatever node the grammar makes of the
/// `#if`: one that holds nothing else and stands above `namespace` (`preproc_pragma_only`) and one
/// that splits an object's header were read as in every build. Closed again, the next one counts.
#[test]
fn an_implicit_with_pragma_in_any_if_is_not_known() {
    let object = "namespace X.Y;\npage 50100 P { }\n";
    for (text, want) in [
        ("#if A\n#pragma implicitwith disable\n#endif\n", None),
        (
            "#if not A\n#pragma implicitwith disable\n#else\n#pragma implicitwith restore\n#endif\n",
            None,
        ),
        (
            "#pragma implicitwith disable\n#if A\n#pragma implicitwith restore\n#endif\n",
            None,
        ),
        (
            "#if A\n#if B\n#endif\n#pragma implicitwith disable\n#endif\n",
            None,
        ),
        (
            "#if A\n#pragma implicitwith disable\n#endif\n#pragma implicitwith restore\n",
            Some(false),
        ),
        (
            "#if A\n#pragma warning disable AL0432\n#endif\n#pragma implicitwith disable\n",
            Some(true),
        ),
        (
            "#pragma implicitwith disable\n#if A\n#pragma warning disable AL0432\n#endif\n",
            Some(true),
        ),
        // Nested: in the inner one, and behind both.
        (
            "#if A\n#if B\n#pragma implicitwith disable\n#endif\n#endif\n",
            None,
        ),
        (
            "#if A\n#if B\n#pragma implicitwith disable\n#endif\n#endif\n#pragma implicitwith disable\n",
            Some(true),
        ),
        // A directive in a comment is none.
        (
            "// #if A\n/*\n#if A\n*/\n#pragma implicitwith disable\n",
            Some(true),
        ),
        (
            "#if A\n// #endif\n/*\n#endif\n*/\n#pragma implicitwith disable\n#endif\n",
            None,
        ),
    ] {
        let af = parse(&format!("{text}{object}"));
        assert_eq!(af.objects[0].implicit_with_off, want, "{text}");
    }
    // Nor one in a string.
    let string = "codeunit 50101 C\n{\n    var\n        T: Label '#if A';\n        V: Label @'\n#if A\n';\n}\n";
    let af = parse(&format!(
        "{string}#pragma implicitwith disable\npage 50100 P {{ }}\n"
    ));
    assert_eq!(af.objects[1].implicit_with_off, Some(true), "a string");
    for (first, second, want) in [
        ("#pragma implicitwith disable\n", "", None),
        ("", "#pragma implicitwith disable\n", None),
        (
            "#pragma implicitwith disable\n",
            "#pragma implicitwith disable\n",
            None,
        ),
        ("", "", Some(false)),
    ] {
        let split =
            format!("#if A\n{first}page 50100 P\n#else\n{second}page 50101 P\n#endif\n{{\n}}\n");
        let af = parse(&split);
        assert_eq!(af.objects.len(), 1, "{split}");
        assert!(af.objects[0].conditional, "one split header: {split}");
        assert_eq!(af.objects[0].implicit_with_off, want, "{split}");
    }
    // A header split again in its `#else`: it is over at the outer `#endif`.
    let af = parse(
        "#if A\npage 50100 P\n#else\n#if B\npage 50101 P\n#else\npage 50102 P\n#endif\n\
         #pragma implicitwith disable\n#endif\n{\n}\n",
    );
    assert_eq!(af.objects.len(), 1);
    assert_eq!(af.objects[0].implicit_with_off, None, "nested header");
    // Inside an object, between a trigger's header and its body, before the request page.
    let af = parse(
        "report 50100 R\n{\n    dataset\n    {\n        dataitem(D; T)\n        {\n            \
         trigger OnPreDataItem()\n#if A\n#pragma implicitwith disable\n#endif\n            begin\n            \
         end;\n        }\n    }\n    requestpage\n    {\n    }\n}\n",
    );
    let r = &af.objects[0];
    assert_eq!(r.request_pages.len(), 1);
    assert_eq!(r.implicit_with_off, Some(false), "the header is before it");
    assert_eq!(r.request_page_implicit_with_off, None, "the request page");
}

/// ENG-595: a codeunit's `TableNo` set in some builds only is marked as a page's
/// `SourceTable` is (`ObjectDecl::source_table_in_some_builds`); set in every
/// build, or not at all, it is not.
#[test]
fn a_table_no_in_some_builds_is_marked() {
    let marked = |props: &str| {
        parse(&format!("codeunit 50100 C\n{{\n{props}\n}}\n")).objects[0]
            .source_table_in_some_builds
    };
    assert!(!marked("    TableNo = \"T\";"), "unconditional");
    assert!(!marked(""), "none");
    assert!(
        marked("#if X\n    TableNo = \"T\";\n#endif"),
        "#if, no #else"
    );
    assert!(
        !marked("#if X\n    TableNo = \"T\";\n#else\n    TableNo = \"U\";\n#endif"),
        "every arm"
    );
}

/// ENG-163 speed fix: the pragma walk runs only in a file whose text names
/// `implicitwith`, found in any case. alc honours every spelling below
/// (`r22-pragma-probe.sh`: each turns implicit `with` off, AL0118 on a bare
/// field), and `implicit with` as two words is another pragma (AL0628).
/// DISCRIMINATION P71 (2026-11-30): break: the prefilter matches the word
/// case-sensitively: fails (the mixed-case and upper-case files read
/// `Some(false)`); reverted, passes.
#[test]
fn implicit_with_pragma_any_case_and_spacing() {
    for (label, line, want) in [
        ("plain", "#pragma implicitwith disable", Some(true)),
        ("mixed case", "#Pragma ImplicitWith Disable", Some(true)),
        ("upper case", "#PRAGMA IMPLICITWITH DISABLE", Some(true)),
        ("spaces", "#pragma   implicitwith    disable", Some(true)),
        ("tabs", "#pragma\timplicitwith\tdisable", Some(true)),
        ("hash space", "# pragma implicitwith disable", Some(true)),
        ("indented", "   #pragma implicitwith disable", Some(true)),
        ("two words", "#pragma implicit with disable", Some(false)),
        ("none", "", Some(false)),
    ] {
        let af = parse(&format!("{line}\ntable 50100 A {{ }}\n"));
        assert_eq!(af.objects[0].implicit_with_off, want, "{label}: {line:?}");
    }
}

/// Review sol r11, matrix check d1: a qualified dataitem table gives the
/// grammar one `table_name` per segment; the table is the name, never the
/// namespace, and the declared-reference text keeps the qualifier.
#[test]
fn qualified_dataitem_table_is_its_name() {
    let src = r#"report 50100 R
{
    dataset
    {
        dataitem(D; Ns."My T") { }
        dataitem(E; "Plain T") { }
    }
}
"#;
    let af = parse(src);
    let o = &af.objects[0];
    assert_eq!(
        o.dataitems,
        [
            ("D".to_string(), "My T".to_string()),
            ("E".to_string(), "Plain T".to_string())
        ]
    );
    assert_eq!(o.dataitem_tables_written, ["Ns.\"My T\"", "Plain T"]);
    let tables: Vec<&str> = o.dataset_items.iter().map(|d| d.table.as_str()).collect();
    assert_eq!(tables, ["My T", "Plain T"]);
}
