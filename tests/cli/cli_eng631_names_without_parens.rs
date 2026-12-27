//! Names written without parentheses (`if MyFlag then`): a value read or a procedure call? One
//! filter decides (`full::resolve_file_obligations`). Each procedure that matters here inserts
//! into "N Log", so prove's `writes-table:N Log` says whether the engine took the name for it.
//!
//! ENG-631: AL looks for the name in the routine's implicit records first, in order (alc 18.0.41,
//! `/work/.al-sem/engine-notes/eng595/SCOPES.md`), and a field of a record takes it there. The
//! call search read only the records' procedures, so it went past the field to a later place's
//! procedure: a false `yes`.

use std::path::Path;
use std::process::Command;

/// A procedure `name` that writes "N Log".
fn writes(name: &str) -> String {
    format!(
        "    procedure {name}(): Boolean\n    var\n        L: Record \"N Log\";\n    begin\n        L.Insert();\n        exit(true);\n    end;\n"
    )
}

/// A procedure `P` that reads `call` as a value.
fn reads(call: &str) -> String {
    format!("    procedure P()\n    begin\n        if {call} then\n            exit;\n    end;\n")
}

fn table(id: u32, name: &str, fields: &str, code: &str) -> String {
    format!(
        "table {id} \"{name}\"\n{{\n    fields\n    {{\n        field(1; Code; Code[20]) {{ }}\n{fields}\n    }}\n    keys {{ key(PK; Code) {{ }} }}\n{code}}}\n"
    )
}

/// A report whose dataitem over `item` reads `call`, with a request page over `request`.
fn report(id: u32, name: &str, item: &str, request: &str, call: &str) -> String {
    format!(
        "report {id} \"{name}\"\n{{\n    dataset\n    {{\n        dataitem(D; \"{item}\")\n        {{\n            trigger OnAfterGetRecord()\n            begin\n                if {call} then\n                    exit;\n            end;\n        }}\n    }}\n    requestpage\n    {{\n        SourceTable = \"{request}\";\n    }}\n}}\n"
    )
}

fn page(id: u32, name: &str, source_table: &str, code: &str) -> String {
    format!("page {id} \"{name}\"\n{{\n    SourceTable = \"{source_table}\";\n{code}}}\n")
}

/// The log, "N Field" (a field `MyFlag`), "N Arm" (the field in some builds only), "N None" (no
/// such name) and "N Proc" (a procedure `MyFlag` that writes).
fn tables() -> String {
    [
        table(50000, "N Log", "", ""),
        table(50001, "N Field", "field(2; MyFlag; Boolean) { }", ""),
        table(
            50002,
            "N Arm",
            "#if CLEAN\n        field(2; MyFlag; Boolean) { }\n#endif",
            "",
        ),
        table(50003, "N None", "", ""),
        table(50004, "N Proc", "", &writes("MyFlag")),
    ]
    .concat()
}

/// prove's answer to `property` for `routine`.
fn answer(ws: &Path, routine: &str, property: &str) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args([
            "prove",
            ws.to_str().unwrap(),
            routine,
            property,
            "--deterministic",
        ])
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{routine}: {e}; {}", String::from_utf8_lossy(&out.stderr)));
    v["payload"]["result"]["answer"]
        .as_str()
        .unwrap_or_else(|| panic!("{routine}: no answer in {v}"))
        .to_string()
}

/// Asserts prove's answer to `property` for each `(routine, answer)` of a workspace of `source`
/// alone, all rows at once.
fn check(source: &str, property: &str, want: &[(&str, &str)]) {
    check_files(&[source], property, want);
}

/// [`check`] for a workspace of several files.
fn check_files(sources: &[&str], property: &str, want: &[(&str, &str)]) {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"63163163-0000-4000-8000-000000000631","name":"N631","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[]}"#,
    )
    .unwrap();
    for (i, source) in sources.iter().enumerate() {
        std::fs::write(t.path().join(format!("src/a{i}.al")), source).unwrap();
    }
    let got: Vec<(&str, String)> = want
        .iter()
        .map(|(r, _)| (*r, answer(t.path(), r, property)))
        .collect();
    let got: Vec<(&str, &str)> = got.iter().map(|(r, a)| (*r, a.as_str())).collect();
    assert_eq!(got, want);
}

/// DISCRIMINATION, each in `full::field_takes_bare_name`:
/// - return `None` always: `N R Field` reads `yes`;
/// - do not stop at a place whose procedure takes the name: `N R Earlier` reads `no`;
/// - take every field as sure: `N R Arm` reads `no`.
#[test]
fn a_dataitems_field_takes_the_name_before_a_later_places_procedure() {
    let source = [
        tables(),
        report(50010, "N R Field", "N Field", "N Proc", "MyFlag"),
        report(50011, "N R Arm", "N Arm", "N Proc", "MyFlag"),
        report(50012, "N R Absent", "N None", "N Proc", "MyFlag"),
        report(50013, "N R Parens", "N Field", "N Proc", "MyFlag()"),
        report(50014, "N R Earlier", "N Proc", "N Field", "MyFlag"),
    ]
    .concat();
    check(
        &source,
        "writes-table:N Log",
        &[
            ("N R Field::OnAfterGetRecord", "no"),
            // The field in the build that has it, the procedure in the other.
            ("N R Arm::OnAfterGetRecord", "unknown"),
            ("N R Absent::OnAfterGetRecord", "yes"),
            // Parentheses make it a call, never a field read.
            ("N R Parens::OnAfterGetRecord", "yes"),
            // The first place that has the name decides, here with its procedure.
            ("N R Earlier::OnAfterGetRecord", "yes"),
        ],
    );
}

/// ENG-197, its call half: on a page, a page extension and in a `TableNo` codeunit's `OnRun`, the
/// record's field takes the name before the object's OWN procedure (alc 18.0.41, probes P1a, P1c
/// and `engine-notes/eng628/proofs.md` for `GuiAllowed`). Not where implicit `with` is off, nor in
/// a routine with no implicit record.
/// DISCRIMINATION, in `full::field_takes_bare_name`: return `None` always: the four `no` rows
/// read `yes`; do not skip a place whose implicit `with` is off: `N P Off` does not read `yes`.
#[test]
fn a_source_table_field_takes_the_name_before_the_own_procedure() {
    let own = |name: &str| reads(name) + &writes(name);
    let codeunit = format!(
        "codeunit 50036 \"N Cu\"\n{{\n    TableNo = \"N Field\";\n    trigger OnRun()\n    begin\n        if MyFlag then\n            exit;\n    end;\n{}}}\n",
        own("MyFlag")
    );
    let source = [
        tables(),
        table(50030, "N Gui", "field(2; GuiAllowed; Boolean) { }", ""),
        page(50031, "N P Field", "N Field", &own("MyFlag")),
        page(50032, "N P None", "N None", &own("MyFlag")),
        page(50033, "N P Gui", "N Gui", &own("GuiAllowed")),
        page(50034, "N P Base", "N Field", ""),
        format!(
            "pageextension 50035 \"N P Ext\" extends \"N P Base\"\n{{\n{}}}\n",
            own("MyFlag")
        ),
        codeunit,
        "#pragma implicitwith disable\n".to_string(),
        page(50037, "N P Off", "N Field", &own("MyFlag")),
        "#pragma implicitwith restore\n".to_string(),
    ]
    .concat();
    check(
        &source,
        "writes-table:N Log",
        &[
            ("N P Field::P", "no"),
            ("N P Gui::P", "no"),
            ("N P Ext::P", "no"),
            ("N Cu::OnRun", "no"),
            ("N P None::P", "yes"),
            ("N P Off::P", "yes"),
            ("N Cu::P", "yes"),
        ],
    );
}

/// Whether an earlier place, or its field, surely takes the name.
/// DISCRIMINATION: in `resolver::table_scope_takes_bare_name`, answer `Some(true)` for a candidate
/// access sets aside: `N R Local` reads `yes`; `Some(true)` for every resolved procedure:
/// `N R Cond` reads `yes`. In `full::field_takes_bare_name`, drop `with == On`: `N P Maybe` reads
/// `no`.
#[test]
fn a_place_that_may_not_take_the_name_leaves_it_open() {
    // A report with a procedure `MyFlag` of its own.
    let own_report = report(50016, "N R Local", "N Local", "N Field", "MyFlag");
    let own_report = own_report.trim_end().strip_suffix('}').unwrap().to_string();
    let source = [
        tables(),
        table(
            50005,
            "N Local",
            "",
            &format!("    local{}", &writes("MyFlag")[3..]),
        ),
        table(
            50006,
            "N Cond",
            "",
            &format!("#if CLEAN\n{}#endif\n", writes("MyFlag")),
        ),
        own_report + &writes("MyFlag") + "}\n",
        report(50017, "N R Cond", "N Cond", "N Field", "MyFlag"),
        report(50018, "N R Cond Only", "N Cond", "N None", "MyFlag"),
        // Only some builds switch the page's implicit `with` off.
        "#if CLEAN\n#pragma implicitwith disable\n#endif\n".to_string(),
        page(
            50019,
            "N P Maybe",
            "N Field",
            &(reads("MyFlag") + &writes("MyFlag")),
        ),
    ]
    .concat();
    check(
        &source,
        "writes-table:N Log",
        &[
            // The dataitem table's procedure is not visible here; the request page's field is next.
            ("N R Local::OnAfterGetRecord", "no"),
            // Without CLEAN the request page table's field takes the name.
            ("N R Cond::OnAfterGetRecord", "unknown"),
            ("N R Cond Only::OnAfterGetRecord", "yes"),
            ("N P Maybe::P", "unknown"),
        ],
    );
}

/// In one table a procedure without parameters takes the name before a field, on a page and in
/// table code (alc 18.0.41, probes b6page, b6proc). A field the page cannot see (`Local`,
/// `Protected`) does not take it (c3local, c3protected); the app's own `Internal` one does
/// (c3internal). Not known: an access only some builds have, and (alc is not asked) either rule
/// inside a `with`.
/// DISCRIMINATION: in `full::field_takes_bare_name`, ask for the field first: `N P Twin` reads
/// `no`. In `full::table_field_takes_name`, see every field: the `Local` and `Protected` pages
/// read `no`; see an unknown access too: `N P Access Arm` does. In `full::with_frame`, `Field`
/// also beside a procedure: `WithTwin` reads `no`.
#[test]
fn a_table_procedure_or_an_unseen_field_leaves_the_field_aside() {
    let field = |access: &str| format!("field(2; MyFlag; Boolean) {{\n{access}\n}}");
    let own = reads("MyFlag") + &writes("MyFlag");
    let with = |name: &str, table: &str| {
        format!(
            "    procedure {name}()\n    var\n        R: Record \"{table}\";\n    begin\n        with R do\n            if MyFlag then\n                exit;\n    end;\n"
        )
    };
    let mut source = [
        tables(),
        table(50050, "N Twin", &field(""), &own),
        page(50051, "N P Twin", "N Twin", &reads("MyFlag")),
        format!(
            "codeunit 50052 \"N With\"\n{{\n{}{}}}\n",
            with("WithTwin", "N Twin"),
            with("WithLocal", "N Local")
        ),
    ]
    .concat();
    for (id, name, access) in [
        (50053, "Local", "Access = Local;"),
        (50055, "Protected", "Access = Protected;"),
        (50057, "Internal", "Access = Internal;"),
        (50059, "Access Arm", "#if CLEAN\nAccess = Local;\n#endif"),
    ] {
        source += &table(id, &format!("N {name}"), &field(access), "");
        source += &page(id + 1, &format!("N P {name}"), &format!("N {name}"), &own);
    }
    check(
        &source,
        "writes-table:N Log",
        &[
            ("N P Twin::P", "yes"),
            ("N Twin::P", "yes"),
            ("N P Local::P", "yes"),
            ("N P Protected::P", "yes"),
            ("N P Internal::P", "no"),
            ("N P Access Arm::P", "unknown"),
            ("N With::WithTwin", "unknown"),
            ("N With::WithLocal", "unknown"),
        ],
    );
}

/// The search answers with no procedure when a record's table is not loaded, or when an extension
/// that may sit beside this one declares the name too. The own object, its base or another
/// extension of the base declares it as well, so the read may be that call: `unknown`, where the
/// site was dropped (`no`).
/// DISCRIMINATION: `own_undecided` always false in `full::field_takes_bare_name`: every row reads
/// `no`; without `base_or_sibling_declares` there: `N Reads Base` and `N Reads Sibling` do; without
/// its base half: `N Reads Base`; without its `siblings.found` half: `N Reads Sibling`.
#[test]
fn an_own_procedure_beside_an_unseen_place_is_undecided() {
    let source = [
        tables(),
        page(
            50020,
            "N P Missing",
            "N Not Loaded",
            &(reads("MyFlag") + &writes("MyFlag")),
        ),
        page(50021, "N Base Writes", "N Not Loaded", &writes("MyFlag")),
        page(50026, "N Base Plain", "N Not Loaded", ""),
        format!(
            "pageextension 50027 \"N Reads Base\" extends \"N Base Writes\"\n{{\n{}}}\n",
            reads("MyFlag")
        ),
        format!(
            "pageextension 50028 \"N Reads Sibling\" extends \"N Base Plain\"\n{{\n{}}}\n",
            reads("MyFlag")
        ),
        format!(
            "pageextension 50029 \"N Sibling\" extends \"N Base Plain\"\n{{\n{}}}\n",
            writes("MyFlag")
        ),
        "page 50022 \"N Base\" { }\npage 50023 \"N Other\" { }\n".to_string(),
        format!(
            "pageextension 50024 \"N Own Ext\" extends \"N Base\"\n{{\n{}{}}}\n",
            reads("MyFlag"),
            writes("MyFlag")
        ),
        format!(
            "#if CLEAN\npageextension 50025 \"N Unplaced\" extends \"N Base\"\n{{\n{0}}}\n#else\npageextension 50025 \"N Unplaced\" extends \"N Other\"\n{{\n{0}}}\n#endif\n",
            writes("MyFlag")
        ),
    ]
    .concat();
    check(
        &source,
        "writes-table:N Log",
        &[
            ("N P Missing::P", "unknown"),
            ("N Own Ext::P", "unknown"),
            ("N Reads Base::P", "unknown"),
            ("N Reads Sibling::P", "unknown"),
        ],
    );
}

/// ENG-603's callers.
const UNSEEN: &str = r#"interface "N Lonely"
{
    procedure Name(): Text
}
interface "N Named"
{
    procedure Name(): Text
}
codeunit 50040 "N Impl" implements "N Named"
{
    procedure Name(): Text
    var
        L: Record "N Log";
    begin
        L.Insert();
        exit('x');
    end;
}
codeunit 50041 "N Caller"
{
    procedure LonelyParens(I: Interface "N Lonely")
    var
        X: Text;
    begin
        X := I.Name();
    end;

    procedure Lonely(I: Interface "N Lonely")
    var
        X: Text;
    begin
        X := I.Name;
    end;

    procedure LonelyInArgument(I: Interface "N Lonely")
    var
        X: Text;
    begin
        X := StrSubstNo('%1', I.Name);
    end;

    procedure Named(I: Interface "N Named")
    var
        X: Text;
    begin
        X := I.Name;
    end;

    procedure NamedInArgument(I: Interface "N Named")
    var
        X: Text;
    begin
        X := StrSubstNo('%1', I.Name);
    end;

    procedure MissingCodeunit()
    var
        C: Codeunit "N Not Loaded";
    begin
        if C.Flag then
            exit;
    end;

    procedure MissingPage()
    var
        P: Page "N Not Loaded";
    begin
        if P.Flag then
            exit;
    end;

    procedure MissingReport()
    var
        R: Report "N Not Loaded";
    begin
        if R.Flag then
            exit;
    end;

    procedure FieldRead()
    var
        R: Record "N Field";
    begin
        if R.MyFlag then
            exit;
    end;
}
"#;

/// ENG-603: a member of an interface or object whose code is not loaded was dropped as a value
/// read when written without parentheses, so prove said `no` where the call with parentheses said
/// `unknown`. A field read stays no call.
/// DISCRIMINATION, in `full::resolve_file_obligations`'s `unseen_call`: the interface half false:
/// `Lonely` and `LonelyInArgument` read `no`; the object half false: the three `Missing` rows
/// read `no`.
#[test]
fn a_member_whose_code_is_not_loaded_is_a_call() {
    check(
        &(tables() + UNSEEN),
        "writes-table:N Log",
        &[
            ("N Caller::LonelyParens", "unknown"),
            ("N Caller::Lonely", "unknown"),
            ("N Caller::LonelyInArgument", "unknown"),
            ("N Caller::Named", "yes"),
            ("N Caller::NamedInArgument", "yes"),
            ("N Caller::MissingCodeunit", "unknown"),
            ("N Caller::MissingPage", "unknown"),
            ("N Caller::MissingReport", "unknown"),
            ("N Caller::FieldRead", "no"),
        ],
    );
}

/// `first` and `second`, two whole copies of one object in the two arms of an `#if`.
fn copies(first: &str, second: &str) -> String {
    format!("#if CLEAN\n{first}#else\n{second}#endif\n")
}

/// ENG-682 (review): a query declared as two whole `#if` copies keeps the columns of both.
/// `build::dedup_objects` kept the first copy's only: a column `Open` in the second one did not
/// take the value, so the query surely ran, and `Kind` had the first copy's type.
/// DISCRIMINATION, in `build::dedup_objects`: do not merge `query_columns`: `Second` and `Kind`
/// read `no`.
#[test]
fn whole_copies_of_a_query_keep_the_columns_of_each() {
    let query = |id: u32, name: &str, column: &str| {
        format!(
            "query {id} \"{name}\"\n{{\n    elements\n    {{\n        dataitem(D; \"N Kinds\")\n        {{\n            column({column}) {{ }}\n        }}\n    }}\n}}\n"
        )
    };
    let source = [
        tables(),
        "enum 50080 \"N Kind\"\n{\n    value(0; A) { }\n}\n".into(),
        table(
            50080,
            "N Kinds",
            "field(2; E; Enum \"N Kind\") { }\n        field(3; N; Integer) { }",
            "",
        ),
        copies(
            &query(50080, "N Second", "Other; N"),
            &query(50080, "N Second", "Open; N"),
        ),
        copies(
            &query(50081, "N First", "Open; N"),
            &query(50081, "N First", "Other; N"),
        ),
        copies(
            &query(50082, "N Types", "Kind; E"),
            &query(50082, "N Types", "Kind; N"),
        ),
        r#"codeunit 50086 "N Copies"
{
    procedure Second()
    var
        Q: Query "N Second";
    begin
        if Q.Open then
            exit;
    end;

    procedure First()
    var
        Q: Query "N First";
    begin
        if Q.Open then
            exit;
    end;

    procedure Kind()
    var
        Q: Query "N Types";
    begin
        if Q.Kind.AsInteger() = 1 then
            exit;
    end;
}
"#
        .into(),
    ]
    .concat();
    check(
        &source,
        "writes-table:N Log",
        &[
            ("N Copies::Second", "unknown"),
            ("N Copies::First", "unknown"),
            ("N Copies::Kind", "unknown"),
        ],
    );
}

/// ENG-682 (review): a query whose column `Open` was lost to a syntax error. It may take the
/// value, so `if Q.Open then` is not surely the run; `Q.Open()` is.
/// DISCRIMINATION, in `full::query_column_takes_name`: drop `node.parse_incomplete`: `Value`
/// reads `yes`.
#[test]
fn a_query_with_a_syntax_error_may_have_lost_the_column() {
    let source = tables()
        + r#"query 50083 "N Damaged"
{
    elements
    {
        dataitem(D; "N Log")
        {
            column(Open; K { }
        }
    }

    trigger OnBeforeOpen()
    var
        L: Record "N Log";
    begin
        L.Insert();
    end;
}
codeunit 50084 "N Reads Damaged"
{
    procedure Value()
    var
        Q: Query "N Damaged";
    begin
        if Q.Open then
            exit;
    end;

    procedure Run()
    var
        Q: Query "N Damaged";
    begin
        Q.Open();
    end;
}
"#;
    check(
        &source,
        "writes-table:N Log",
        &[
            ("N Reads Damaged::Value", "unknown"),
            ("N Reads Damaged::Run", "yes"),
        ],
    );
}

/// ENG-1034: the grammar has no `#if` directly under a query's `elements`, so its directives are
/// parse errors and both arms' dataitems look like plain ones. In the build without the column
/// `Open` the value is the run, which writes. The callers stand in a file of their own: an error
/// in the caller's file makes every answer there `unknown`.
/// `Across`: the arms are cut across the objects of the file, so one copy of the query is lost and
/// the other one is whole.
/// DISCRIMINATION, in `node_extract`'s `query_columns`: drop `|| parse_incomplete`: all but `Always`
/// read `no`.
#[test]
fn a_column_of_one_arm_under_elements_is_not_in_every_build() {
    let query = |id: u32, name: &str, elements: &str| {
        format!(
            "query {id} \"{name}\"\n{{\n    elements\n    {{\n{elements}    }}\n    trigger OnBeforeOpen()\n    var\n        L: Record \"N Log\";\n    begin\n        L.Insert();\n    end;\n}}\n"
        )
    };
    let item = |column: &str| {
        format!("        dataitem(D; \"N Field\") {{ column({column}; MyFlag) {{ }} }}\n")
    };
    let arms = |condition: &str, first: &str, second: &str| {
        format!(
            "#if {condition}\n{}#else\n{}#endif\n",
            item(first),
            item(second)
        )
    };
    let queries = [
        query(50085, "N Open First", &arms("CLEAN", "Open", "Other")),
        query(50086, "N Open Second", &arms("not CLEAN", "Other", "Open")),
    ]
    .concat();
    let next = |column: &str| {
        format!(
            "}}\n{}codeunit 50089 \"N After\"\n{{\n    procedure P()\n    begin\n",
            query(50088, "N Open Across", &item(column))
        )
    };
    let across = format!(
        "codeunit 50088 \"N Before\"\n{{\n    procedure P()\n    begin\n    end;\n#if CLEAN\n{}#endif\n#if not CLEAN\n{}#endif\n    end;\n}}\n",
        next("Open"),
        next("Other")
    );
    let callers = [
        tables(),
        query(50087, "N Open Always", &item("Open")),
        "codeunit 50087 \"N Reads Arms\"\n{\n".into(),
        ["First", "Second", "Across", "Always"]
            .map(|name| {
                format!(
                    "    procedure {name}()\n    var\n        Q: Query \"N Open {name}\";\n    begin\n        if Q.Open then\n            exit;\n    end;\n"
                )
            })
            .concat(),
        "}\n".into(),
    ]
    .concat();
    check_files(
        &[&queries, &across, &callers],
        "writes-table:N Log",
        &[
            ("N Reads Arms::First", "unknown"),
            ("N Reads Arms::Second", "unknown"),
            ("N Reads Arms::Across", "unknown"),
            // The column of every build takes the value: nothing runs.
            ("N Reads Arms::Always", "no"),
        ],
    );
}

/// ENG-1176: the grammar has no form for an `#if` that opens a table's `fields` section, or that
/// closes one field and opens the next, so its directives are parse errors and the field `MyFlag`
/// of one arm looks like a plain one. In the build without it the bare name on a page is the page's
/// own procedure, which writes. The pages stand in a file of their own.
/// DISCRIMINATION, in `node_extract`'s `fields`: drop `|| parse_incomplete`: all but `Always` read
/// `no`.
#[test]
fn a_field_of_one_arm_that_opens_the_section_is_not_in_every_build() {
    const HEAD: &str = "    fields\n    {\n";
    const FLAG: &str = "        field(2; MyFlag; Boolean) { }\n";
    const NEXT: &str = "        }\n        field(1; Code; Code[20])\n        {\n";
    let access = |first: &str, second: &str| {
        format!(
            "{HEAD}        field(2; MyFlag; Boolean)\n        {{\n#if CLEAN\n{first}{NEXT}#else\n{second}{NEXT}#endif\n        }}\n    }}\n"
        )
    };
    let shapes = [
        (
            "First",
            format!(
                "#if CLEAN\n{HEAD}{FLAG}#else\n{HEAD}#endif\n        field(1; Code; Code[20]) {{ }}\n    }}\n"
            ),
        ),
        (
            "Second",
            format!(
                "#if not CLEAN\n{HEAD}#else\n{HEAD}{FLAG}#endif\n        field(1; Code; Code[20]) {{ }}\n    }}\n"
            ),
        ),
        (
            "Next",
            format!(
                "{HEAD}        field(1; Code; Code[20])\n        {{\n#if CLEAN\n            Caption = 'A';\n        }}\n        field(2; MyFlag; Boolean)\n        {{\n#endif\n        }}\n    }}\n"
            ),
        ),
        (
            "Property",
            format!(
                "#if CLEAN\n    Caption = 'A';\n{HEAD}{FLAG}#else\n{HEAD}#endif\n        field(1; Code; Code[20]) {{ }}\n    }}\n"
            ),
        ),
        // The field's own `Access` in the arm that closes it: where it is `Local`, the page can't
        // see the field.
        ("Access If", access("            Access = Local;\n", "")),
        ("Access Else", access("", "            Access = Local;\n")),
        (
            "Always",
            format!("{HEAD}        field(1; Code; Code[20]) {{ }}\n{FLAG}    }}\n"),
        ),
    ];
    let mut sources = Vec::new();
    let mut pages = tables();
    for (i, (name, body)) in shapes.iter().enumerate() {
        let id = 50090 + i as u32;
        sources.push(format!("table {id} \"N Flag {name}\"\n{{\n{body}}}\n"));
        pages += &page(
            id,
            &format!("N Shows {name}"),
            &format!("N Flag {name}"),
            &(reads("MyFlag") + &writes("MyFlag")),
        );
    }
    sources.push(pages);
    let sources: Vec<&str> = sources.iter().map(String::as_str).collect();
    check_files(
        &sources,
        "writes-table:N Log",
        &[
            ("N Shows First::P", "unknown"),
            ("N Shows Second::P", "unknown"),
            ("N Shows Next::P", "unknown"),
            ("N Shows Property::P", "unknown"),
            ("N Shows Access If::P", "unknown"),
            ("N Shows Access Else::P", "unknown"),
            // The field of every build takes the name: nothing runs.
            ("N Shows Always::P", "no"),
        ],
    );
}
