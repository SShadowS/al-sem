//! ENG-1175: a method that exists in only some builds (`#if OLD` around it, in an app whose
//! manifest does not say whether `OLD` is defined) never takes an unconditional bare call alone:
//! in the other build the call is another object's. Before, a page's `Refresh()` went to its
//! source table's `#if OLD` method only, so `prove` said a firm `no` for the page's own.
//!
//! alc 18.0.41 compiled this workspace twice, with and without `OLD`; each expected set below is
//! what the two builds bind (AL0604 names every call the implicit `Rec` takes).

use crate::cli_eng662_unsure_alone::{alsem, answers, call_targets};

/// The names the page and the page extension declare too, each called by `Pg<name>`/`Px<name>`.
const NAMES: [&str; 5] = ["InIf", "InElse", "BothArms", "Always", "InTabExt"];

/// A procedure that writes `log`.
fn proc(name: &str, log: &str) -> String {
    format!(
        "    procedure {name}()\n    var\n        L: Record \"{log}\";\n    begin\n        L.Insert();\n    end;\n"
    )
}

/// The callers of [`NAMES`], and `InIf` without parentheses and under the call's own `#if`.
fn callers(prefix: &str) -> String {
    let mut s: String = NAMES
        .iter()
        .map(|n| format!("    procedure {prefix}{n}()\n    begin\n        {n}();\n    end;\n"))
        .collect();
    s += &format!(
        "    procedure {prefix}NoParens()\n    begin\n        InIf;\n    end;\n\
         \x20   procedure {prefix}Guarded()\n    begin\n#if OLD\n        InIf();\n#endif\n    end;\n\
         \x20   procedure {prefix}GuardedNot()\n    begin\n#if not OLD\n        InIf();\n#endif\n    end;\n"
    );
    s
}

fn workspace() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e1175000-0000-4000-8000-000000001175","name":"ENG1175","publisher":"t","version":"1.0.0.0","runtime":"15.0"}"#,
    )
    .unwrap();
    let logs: String = [(51190, "TabLog"), (51191, "OwnLog"), (51192, "Tab2Log")]
        .iter()
        .map(|(id, n)| {
            format!(
                "table {id} \"BC {n}\"\n{{\n    fields {{ field(1; K; Integer) {{ }} }}\n    keys {{ key(PK; K) {{ }} }}\n}}\n"
            )
        })
        .collect();
    let tab = |n: &str| proc(n, "BC TabLog");
    let table = format!(
        "table 51175 \"BC Tab\"\n{{\n    fields {{ field(1; K; Integer) {{ }} }}\n    keys {{ key(PK; K) {{ }} }}\n\
         #if OLD\n{}#endif\n\
         #if OLD\n#else\n{}#endif\n\
         #if OLD\n{}#else\n{}#endif\n\
         {}\
         #if OLD\n{}#endif\n}}\n",
        tab("InIf"),
        tab("InElse"),
        tab("BothArms"),
        proc("BothArms", "BC Tab2Log"),
        tab("Always"),
        tab("OldOnly"),
    );
    let ext = format!(
        "tableextension 51176 \"BC TabExt\" extends \"BC Tab\"\n{{\n#if OLD\n{}#endif\n}}\n",
        tab("InTabExt")
    );
    let own = |n: &str| proc(n, "BC OwnLog");
    let owns: String = NAMES.iter().map(|n| own(n)).collect();
    let page = format!(
        "page 51177 \"BC Page\"\n{{\n    SourceTable = \"BC Tab\";\n{owns}{}\
         \x20   procedure PgOldOnly()\n    begin\n        OldOnly();\n    end;\n}}\n",
        callers("Pg")
    );
    let page_ext = format!(
        "page 51178 \"BC Base\"\n{{\n    SourceTable = \"BC Tab\";\n}}\n\
         pageextension 51179 \"BC PageExt\" extends \"BC Base\"\n{{\n{owns}{}}}\n\
         page 51180 \"BC Base2\"\n{{\n    SourceTable = \"BC Tab\";\n{}}}\n\
         pageextension 51181 \"BC PageExt2\" extends \"BC Base2\"\n{{\n    procedure PyInIf()\n    begin\n        InIf();\n    end;\n}}\n",
        callers("Px"),
        own("InIf")
    );
    let others = format!(
        "report 51182 \"BC Rep\"\n{{\n    dataset {{ dataitem(d1; \"BC Tab\") {{\n\
         \x20       trigger OnAfterGetRecord()\n        begin\n            InIf();\n        end;\n\
         \x20       trigger OnPreDataItem()\n        begin\n            Always();\n        end;\n    }} }}\n{0}{1}}}\n\
         codeunit 51183 \"BC Cu\"\n{{\n    TableNo = \"BC Tab\";\n    trigger OnRun()\n    begin\n        InIf();\n    end;\n{0}\
         \x20   procedure CuNoRec()\n    begin\n        InIf();\n    end;\n\
         \x20   procedure CuWith()\n    var\n        T: Record \"BC Tab\";\n    begin\n        with T do\n            InIf();\n    end;\n}}\n\
         codeunit 51184 \"BC Own\"\n{{\n#if OLD\n    procedure Commit()\n    begin\n    end;\n#endif\n\
         \x20   procedure OwnCommit()\n    begin\n        Commit();\n    end;\n}}\n",
        own("InIf"),
        own("Always")
    );
    for (file, text) in [
        ("logs.al", logs),
        ("t.al", table),
        ("x.al", ext),
        ("p.al", page),
        ("b.al", page_ext),
        ("o.al", others),
    ] {
        std::fs::write(ws.join("src").join(file), text).unwrap();
    }
    t
}

/// One row per shape. `one`: a method in every build, or the only one of the name in the call's
/// own build, stays the one firm target. `both`: the two builds bind two objects' methods.
/// - `InIf`, `InElse`: the table's method in one arm; `InTabExt`: in a table extension's.
/// - `BothArms`, `Always`: in every build (the control).
/// - `Guarded`, `GuardedNot`: the call's own `#if` says which build it is.
/// - `PgOldOnly`: nothing else has the name, so the call compiles only where the method exists.
/// - `CuNoRec`: a codeunit's `TableNo` record is implicit in `OnRun` only.
/// - `CuWith`: `with T do` answers for itself: one unknown, never the table's alone.
/// - `OwnCommit`: an own procedure in one arm, against the platform's `Commit`: one unknown, as
///   for the other platform names whose verdict a reader needs whole (ENG-706's `GoErr`).
#[test]
fn a_method_in_one_build_leaves_the_bare_call_its_other_target() {
    let t = workspace();
    let one = |a: &str| vec![(a.to_string(), "none".to_string())];
    let both = |a: &str, b: &str| {
        let mut v = vec![
            (a.to_string(), "some_builds".to_string()),
            (b.to_string(), "some_builds".to_string()),
        ];
        v.sort();
        v
    };
    let mut rows: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for (prefix, page) in [("pg", "page/51177"), ("px", "pageextension/51179")] {
        for n in ["inif", "inelse"] {
            rows.push((
                format!("{prefix}{n}"),
                both(&format!("table/51175#{n}/0"), &format!("{page}#{n}/0")),
            ));
        }
        rows.push((
            format!("{prefix}intabext"),
            both(
                "tableextension/51176#intabext/0",
                &format!("{page}#intabext/0"),
            ),
        ));
        for n in ["botharms", "always"] {
            rows.push((format!("{prefix}{n}"), one(&format!("table/51175#{n}/0"))));
        }
        rows.push((
            format!("{prefix}noparens"),
            both("table/51175#inif/0", &format!("{page}#inif/0")),
        ));
        rows.push((format!("{prefix}guarded"), one("table/51175#inif/0")));
        rows.push((
            format!("{prefix}guardednot"),
            one(&format!("{page}#inif/0")),
        ));
    }
    rows.extend([
        ("pgoldonly".to_string(), one("table/51175#oldonly/0")),
        (
            "pyinif".to_string(),
            both("table/51175#inif/0", "page/51180#inif/0"),
        ),
        (
            "d1.onaftergetrecord".to_string(),
            both("table/51175#inif/0", "report/51182#inif/0"),
        ),
        ("d1.onpredataitem".to_string(), one("table/51175#always/0")),
        (
            "onrun".to_string(),
            both("table/51175#inif/0", "codeunit/51183#inif/0"),
        ),
        ("cunorec".to_string(), one("codeunit/51183#inif/0")),
        ("cuwith".to_string(), one("unresolved")),
        ("owncommit".to_string(), one("unresolved")),
    ]);
    let got: Vec<(String, Vec<(String, String)>)> = rows
        .iter()
        .map(|(from, _)| (from.clone(), call_targets(t.path(), from)))
        .collect();
    let wrong: Vec<_> = got
        .iter()
        .zip(&rows)
        .filter(|(g, w)| g != w)
        .map(|(g, w)| format!("{}: got {:?}, want {:?}", g.0, g.1, w.1))
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// What a bare call returns types the call around it, and is asked with the call's own `#if`:
/// under `#if OLD` the table's methods are the ones (`TyGuarded*`: firm answers); outside it
/// either object's may be (`TyOpen*`).
const TYPED: &str = r#"table 51185 "BC Ty"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
#if OLD
    procedure Tgt(): Codeunit "BC TyTab"
    begin
    end;

    procedure Num(): Integer
    begin
    end;
#endif
}
codeunit 51186 "BC TyTab"
{
    procedure Hit()
    var
        L: Record "BC TabLog";
    begin
        L.Insert();
    end;

    procedure Take(V: Integer)
    begin
        Hit();
    end;

    procedure Take(V: Text)
    var
        L: Record "BC OwnLog";
    begin
        L.Insert();
    end;
}
codeunit 51187 "BC TyOwn"
{
    procedure Hit()
    var
        L: Record "BC OwnLog";
    begin
        L.Insert();
    end;
}
page 51188 "BC TyPage"
{
    SourceTable = "BC Ty";

    procedure Tgt(): Codeunit "BC TyOwn"
    begin
    end;

    procedure Num(): Text
    begin
    end;

    procedure TyGuardedChain()
    begin
#if OLD
        Tgt().Hit();
#endif
    end;

    procedure TyOpenChain()
    begin
        Tgt().Hit();
    end;

    procedure TyGuardedArg()
    var
        C: Codeunit "BC TyTab";
    begin
#if OLD
        C.Take(Num());
#endif
    end;

    procedure TyOpenArg()
    var
        C: Codeunit "BC TyTab";
    begin
        C.Take(Num());
    end;
}
"#;

#[test]
fn a_bare_calls_type_is_the_one_of_the_calls_own_build() {
    let t = workspace();
    std::fs::write(t.path().join("ws/src/ty.al"), TYPED).unwrap();
    let mut asked = Vec::new();
    for from in ["TyGuardedChain", "TyGuardedArg", "TyOpenChain", "TyOpenArg"] {
        asked.extend([(from, "BC TabLog"), (from, "BC OwnLog")]);
    }
    let want = [
        "yes", "no", "yes", "no", "unknown", "unknown", "unknown", "unknown",
    ];
    assert_eq!(answers(t.path(), &asked), want, "{asked:?}");
}

/// The common form: a table procedure on its way out (`#if not CLEAN27`), and an object on that
/// table with an own procedure of the name. One object per place a record is implicit; `Whole` is
/// in a table extension that stands in an `#if` whole.
const RETIRED: &str = r#"table 51170 "BC Ret"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
#if not CLEAN27
    procedure DoIt()
    begin
    end;

    procedure WithArg(N: Integer)
    begin
    end;
#endif
}
#if not CLEAN27
tableextension 51176 "BC Ret Ext" extends "BC Ret"
{
    procedure Whole()
    begin
    end;
}
#endif
table 51171 "BC RetLog"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
report 51172 "BC RetRep"
{
    dataset
    {
        dataitem(D; "BC Ret")
        {
            trigger OnPreDataItem()
            begin
                Whole();
            end;

            trigger OnAfterGetRecord()
            var
                L: Record "BC RetLog";
            begin
                L.Insert();
                DoIt();
            end;

            trigger OnPostDataItem()
            begin
                WithArg(1);
            end;
        }
    }
    @DoIt()@
    @WithArg(N: Integer)@
    @Whole()@
}
report 51173 "BC RetReq"
{
    requestpage
    {
        SourceTable = "BC Ret";

        trigger OnOpenPage()
        begin
            DoIt();
        end;
    }
    @DoIt()@
}
xmlport 51174 "BC RetXml"
{
    schema { textelement(Root) { } }
    requestpage
    {
        SourceTable = "BC Ret";

        trigger OnOpenPage()
        begin
            DoIt();
        end;
    }
    @DoIt()@
}
codeunit 51175 "BC RetCu"
{
    TableNo = "BC Ret";

    trigger OnRun()
    begin
        DoIt();
    end;
    @DoIt()@
}
"#;

/// Each place of [`RETIRED`]: whether the caller writes the log is not known. `OnAfterGetRecord`
/// writes it itself, so the question there is the own procedure's: with `CLEAN27` its caller
/// holds an open write, so `yes` (it was a firm `no`).
#[test]
fn a_retired_table_method_leaves_every_record_place_undecided() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e1175000-0000-4000-8000-000000001176","name":"ENG1175R","publisher":"t","version":"1.0.0.0","runtime":"15.0"}"#,
    )
    .unwrap();
    let src: String = RETIRED
        .split('@')
        .enumerate()
        .map(|(i, part)| match i % 2 {
            0 => part.to_string(),
            _ => format!(
                "procedure {part}\n    var\n        L: Record \"BC RetLog\";\n    begin\n        L.Insert();\n    end;\n"
            ),
        })
        .collect();
    std::fs::write(ws.join("r.al"), src).unwrap();
    let writes = "writes-table:BC RetLog";
    let answer = |args: &[&str]| alsem(t.path(), args)["payload"]["result"]["answer"].to_string();
    let got: Vec<String> = [
        "BC RetRep::OnPreDataItem",
        "BC RetRep::OnPostDataItem",
        "BC RetReq::OnOpenPage",
        "BC RetXml::OnOpenPage",
        "BC RetCu::OnRun",
    ]
    .iter()
    .map(|r| format!("{r}: {}", answer(&["prove", "ws", r, writes])))
    .collect();
    assert!(
        got.iter().all(|a| a.ends_with("\"unknown\"")),
        "{}",
        got.join("\n")
    );
    let pending = "callers-have-pending-writes";
    let args = ["prove", "ws", "BC RetRep::DoIt", pending, "--no-dependents"];
    assert_eq!(answer(&args), "\"yes\"");
}

/// An own table extension's method goes before the one of another app's table, but only where it
/// is there to take the call:
/// - `ExPlain`: in one arm. `ExArms`: a method in both arms, but only `OLD`'s takes an integer;
///   without it the base's runs.
/// - `ExBoth`: the same method in both arms hides the base's in every build.
/// - `InPlain`, `InBoth`: the same two, called bare in the extension itself.
#[test]
fn an_own_extension_hides_the_base_only_where_its_method_takes_the_call() {
    const DEP: &str = "e1175000-0000-4000-8000-000000001177";
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"e1175000-0000-4000-8000-000000001178","name":"ENG1175X","publisher":"t","version":"1.0.0.0","dependencies":[{{"id":"{DEP}","name":"Dep1175","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    let table = |id: u32, name: &str, methods: &str| {
        format!(
            "table {id} \"{name}\"\n{{\n    fields {{ field(1; K; Integer) {{ }} }}\n    keys {{ key(PK; K) {{ }} }}\n{methods}}}\n"
        )
    };
    let writes =
        |name: &str, log: &str| proc(name, log).replace("()\n    var", "(V: Integer)\n    var");
    let of_ext = |name: &str| writes(name, "BC ExtLog");
    let base: String = ["Plain", "Arms", "Both"]
        .iter()
        .map(|n| writes(n, "BCD Log"))
        .collect();
    let calls: String = ["Plain", "Arms", "Both"]
        .iter()
        .map(|n| {
            format!("    procedure Ex{n}()\n    var\n        E: Record \"BCD Tab\";\n        I: Integer;\n    begin\n        E.{n}(I);\n    end;\n")
        })
        .collect();
    let bare: String = ["Plain", "Both"]
        .iter()
        .map(|n| {
            format!("    procedure In{n}()\n    var\n        I: Integer;\n    begin\n        {n}(I);\n    end;\n")
        })
        .collect();
    let ext = format!(
        "{}tableextension 51190 \"BC DepExt\" extends \"BCD Tab\"\n{{\n\
         #if OLD\n{}{}{}#else\n    procedure Arms(R: Record \"BC ExtLog\")\n    begin\n    end;\n{}#endif\n{bare}}}\n\
         codeunit 51191 \"BC ExCu\"\n{{\n{calls}}}\n",
        table(51192, "BC ExtLog", ""),
        of_ext("Plain"),
        of_ext("Arms"),
        of_ext("Both"),
        of_ext("Both"),
    );
    std::fs::write(ws.join("x.al"), ext).unwrap();
    let method = |n: &str| {
        format!(
            r#"{{"Name":"{n}","Parameters":[{{"Name":"V","TypeDefinition":{{"Name":"Integer"}}}}]}}"#
        )
    };
    let field = r#""Fields":[{"Id":1,"Name":"K","TypeDefinition":{"Name":"Integer"}}]"#;
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Tables":[{{"Id":71175,"Name":"BCD Tab",{field},"Methods":[{},{},{}]}},{{"Id":71176,"Name":"BCD Log",{field}}}],"AppId":"{DEP}","Name":"Dep1175","Publisher":"probe","Version":"1.0.0.0"}}"#,
        method("Plain"),
        method("Arms"),
        method("Both"),
    );
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_Dep1175_1.0.0.0.app"),
        DEP,
        "Dep1175",
        "1.0.0.0",
        &symbols,
        &[
            ("src/Tab.Table.al", table(71175, "BCD Tab", &base).as_str()),
            ("src/Log.Table.al", table(71176, "BCD Log", "").as_str()),
        ],
        "",
    );
    let mut asked = Vec::new();
    for from in ["ExPlain", "ExArms", "InPlain", "ExBoth", "InBoth"] {
        asked.extend([(from, "BC ExtLog"), (from, "BCD Log")]);
    }
    let mut want = vec!["unknown"; 6];
    want.extend(["yes", "no", "yes", "no"]);
    assert_eq!(answers(t.path(), &asked), want, "{asked:?}");
}

/// Two extensions of another app's table: A has `Foo(Integer)` in every build, B `Foo(Boolean)` in
/// an `#if`. `Foo(true)` compiles only with `OLD` and runs B's, `Foo(1)` runs A's (alc 18.0.41,
/// from each of the four places). So no firm `no` for what the running one writes.
#[test]
fn a_sure_extension_does_not_take_the_call_from_one_in_an_if() {
    const DEP: &str = "e1175000-0000-4000-8000-0000000011b1";
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"e1175000-0000-4000-8000-0000000011b2","name":"ENG1175E","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[{{"id":"{DEP}","name":"DepTE","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(
        ws.join("a.al"),
        r#"tableextension 51360 "TE A" extends "TE Tab"
{
    procedure Foo(I: Integer) var L: Record "TE LogA"; begin L.Insert(); end;
    procedure InA() begin Foo(true); end;
    procedure InA1() begin Foo(1); end;
}
tableextension 51361 "TE B" extends "TE Tab"
{
#if OLD
    procedure Foo(I: Boolean) var L: Record "TE LogB"; begin L.Insert(); end;
#endif
    procedure InB() begin Foo(true); end;
    procedure InB1() begin Foo(1); end;
}
page 51362 "TE Page"
{
    SourceTable = "TE Tab";
    procedure InPage() begin Foo(true); end;
    procedure InPage1() begin Foo(1); end;
}
codeunit 51363 "TE Cu"
{
    procedure InCu() var T: Record "TE Tab"; begin T.Foo(true); end;
    procedure InCu1() var T: Record "TE Tab"; begin T.Foo(1); end;
}
table 51364 "TE LogA"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 51365 "TE LogB"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
"#,
    )
    .unwrap();
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Tables":[{{"Id":71360,"Name":"TE Tab","Fields":[{{"Id":1,"Name":"K","TypeDefinition":{{"Name":"Integer"}}}}],"Methods":[{{"Name":"Foo"}}]}}],"AppId":"{DEP}","Name":"DepTE","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_DepTE_1.0.0.0.app"),
        DEP,
        "DepTE",
        "1.0.0.0",
        &symbols,
        &[(
            "src/Tab.Table.al",
            r#"table 71360 "TE Tab"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    procedure Foo() begin end;
}
"#,
        )],
        "",
    );
    let asked = [
        ("InA", "TE LogB"),
        ("InB", "TE LogB"),
        ("InPage", "TE LogB"),
        ("InCu", "TE LogB"),
        ("InA1", "TE LogA"),
        ("InB1", "TE LogA"),
        ("InPage1", "TE LogA"),
        ("InCu1", "TE LogA"),
    ];
    let got = answers(t.path(), &asked);
    assert!(!got.iter().any(|a| a == "no"), "{asked:?}: {got:?}");
    // A third extension, in an `#if` of its own.
    std::fs::write(
        ws.join("c.al"),
        r#"tableextension 51366 "TE C" extends "TE Tab"
{
#if NEW
    procedure Foo(D: Date) var L: Record "TE LogB"; begin L.Insert(); end;
#endif
}
codeunit 51367 "TE CuC"
{
    procedure InCuC() var T: Record "TE Tab"; begin T.Foo(Today()); end;
}
"#,
    )
    .unwrap();
    let got = answers(t.path(), &asked);
    assert!(!got.iter().any(|a| a == "no"), "three: {asked:?}: {got:?}");
    assert_ne!(answers(t.path(), &[("InCuC", "TE LogB")]), ["no"]);
}

/// Two overloads that both take the argument, one in each arm: every build's table has one, so
/// the page's own `Two` is never a target. `One` stands in one arm only: in the other build the
/// page's own runs (alc 18.0.41), so neither object's write is a firm `no`.
#[test]
fn overloads_that_cover_every_build_keep_the_call() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e1175000-0000-4000-8000-000000001179","name":"ENG1175C","publisher":"t","version":"1.0.0.0","runtime":"15.0"}"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("c.al"),
        r#"table 51200 "BC CvLog"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 51201 "BC CvOwn"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 51202 "BC CvTab"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
#if OLD
    procedure Two(I: Integer) begin end;
    procedure One(I: Integer) var L: Record "BC CvLog"; begin L.Insert(); end;
#else
    procedure Two(T: Text) begin end;
#endif
}
page 51203 "BC CvPage"
{
    SourceTable = "BC CvTab";
    procedure Two(V: Variant) begin end;
    procedure One(V: Variant) var L: Record "BC CvOwn"; begin L.Insert(); end;
    procedure CvTwo() var V: Variant; begin Two(V); end;
    procedure CvOne() var V: Variant; begin One(V); end;
}
"#,
    )
    .unwrap();
    let table = (
        "table/51202#two/1".to_string(),
        "ambiguous_dispatch".to_string(),
    );
    assert_eq!(call_targets(t.path(), "cvtwo"), [table.clone(), table]);
    let some = |a: &str| (format!("{a}#one/1"), "some_builds".to_string());
    let both = [some("page/51203"), some("table/51202")];
    assert_eq!(call_targets(t.path(), "cvone"), both);
    let asked = [("CvOne", "BC CvLog"), ("CvOne", "BC CvOwn")];
    assert_eq!(answers(t.path(), &asked), ["unknown"; 2]);
}

/// Whose `#if` symbols a call shares. alc 18.0.41 built the dependency with `OLD`.
/// - `ShGuarded`: the workspace's own `#if OLD` says nothing about the dependency's build, so the
///   page's own `Foo` may run. `ShTwo`: nor do the two apps' `NEW` arms cover every build together.
/// - `DepGuarded`: a call in the dependency's own `#if OLD` reads the symbols of its table, whose
///   `Foo` writes nothing; `DepOpen` has no `#if`.
/// - `OwnGuarded`: one file reads one set of symbols, also where it has a `#define` itself.
#[test]
fn a_call_shares_the_symbols_of_its_own_file_and_app_only() {
    const DEP: &str = "e1175000-0000-4000-8000-000000001180";
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"e1175000-0000-4000-8000-000000001181","name":"ENG1175S","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[{{"id":"{DEP}","name":"DepSh","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(
        ws.join("a.al"),
        r#"page 51210 "BC ShPage"
{
    SourceTable = "BCS Tab";
    procedure Foo() var L: Record "BC ShLog"; begin L.Insert(); end;
    procedure Two(V: Variant) var L: Record "BC ShLog"; begin L.Insert(); end;
    procedure ShGuarded()
    begin
#if OLD
        Foo();
#endif
    end;
    procedure ShTwo() var V: Variant; begin Two(V); end;
}
tableextension 51211 "BC ShExt" extends "BCS Tab"
{
#if NEW
    procedure Two(I: Integer) begin end;
#endif
}
codeunit 51212 "BC ShCu"
{
    procedure ViaGuarded() var P: Page "BCS Page"; begin P.DepGuarded(); end;
    procedure ViaOpen() var P: Page "BCS Page"; begin P.DepOpen(); end;
}
table 51214 "BC ShLog"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("d.al"),
        r#"#define ZZ
table 51213 "BC ShOwn"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
#if OLD
    procedure Count(): Integer begin end;
#endif
    procedure OwnGuarded()
    begin
#if OLD
        if Count() = 0 then;
#endif
    end;
    procedure OwnOpen()
    begin
        if Count() = 0 then;
    end;
}
"#,
    )
    .unwrap();
    let source = r#"table 71185 "BCS Tab"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
#if OLD
    procedure Foo() begin end;
#endif
#if not NEW
    procedure Two(T: Text) begin end;
#endif
}
page 71186 "BCS Page"
{
    SourceTable = "BCS Tab";
    procedure Foo() var L: Record "BCS Log"; begin L.Insert(); end;
    procedure DepGuarded()
    begin
#if OLD
        Foo();
#endif
    end;
    procedure DepOpen()
    begin
        Foo();
    end;
}
table 71187 "BCS Log"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
"#;
    let field = r#""Fields":[{"Id":1,"Name":"K","TypeDefinition":{"Name":"Integer"}}]"#;
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Tables":[{{"Id":71185,"Name":"BCS Tab",{field},"Methods":[{{"Name":"Foo"}},{{"Name":"Two","Parameters":[{{"Name":"T","TypeDefinition":{{"Name":"Text"}}}}]}}]}},{{"Id":71187,"Name":"BCS Log",{field}}}],"Pages":[{{"Id":71186,"Name":"BCS Page","Properties":[{{"Name":"SourceTable","Value":"BCS Tab"}}],"Methods":[{{"Name":"Foo"}},{{"Name":"DepGuarded"}},{{"Name":"DepOpen"}}]}}],"AppId":"{DEP}","Name":"DepSh","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_DepSh_1.0.0.0.app"),
        DEP,
        "DepSh",
        "1.0.0.0",
        &symbols,
        &[("src/a.al", source)],
        "",
    );
    let some = |a: &str| (a.to_string(), "some_builds".to_string());
    let firm = |a: &str| (a.to_string(), "none".to_string());
    let rows = [
        (
            "shguarded",
            vec![some("page/51210#foo/0"), some("table/71185#foo/0")],
        ),
        (
            "shtwo",
            vec![
                some("page/51210#two/1"),
                some("table/71185#two/1"),
                some("tableextension/51211#two/1"),
            ],
        ),
        ("ownguarded", vec![firm("table/51213#count/0")]),
        ("ownopen", vec![firm("unresolved")]),
    ];
    for (from, want) in rows {
        assert_eq!(call_targets(t.path(), from), want, "{from}");
    }
    let asked = [
        ("ShGuarded", "BC ShLog"),
        ("ShTwo", "BC ShLog"),
        ("ViaOpen", "BCS Log"),
        ("ViaGuarded", "BCS Log"),
    ];
    assert_eq!(
        answers(t.path(), &asked),
        ["unknown", "unknown", "unknown", "no"]
    );
}

/// The whole table stands once per `#if` arm, and its `Upd` in some copies only: the page's own
/// `Upd` runs in the other builds. Where every copy has it, the table's always runs (alc 18.0.41
/// compiles all four in each build).
#[test]
fn a_method_in_one_copy_of_a_table_leaves_the_call_its_other_target() {
    let body = "    fields { field(1; K; Integer) { } }\n    keys { key(PK; K) { } }\n";
    let copy = |id: u32, name: &str, has: bool| {
        let upd = if has {
            "    procedure Upd() begin end;\n"
        } else {
            ""
        };
        format!("table {id} \"{name}\"\n{{\n{body}{upd}}}\n")
    };
    let page = |id: u32, name: &str| {
        format!(
            "page {id} \"P {name}\"\n{{\n    SourceTable = \"{name}\";\n\
             \x20   procedure Call{name}() begin Upd(); end;\n\
             \x20   procedure Bare{name}() begin Upd; end;\n\
             \x20   procedure Upd() var L: Record \"CpLog\"; begin L.Insert(); end;\n}}\n"
        )
    };
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e1175000-0000-4000-8000-0000000012d3","name":"ENG1175H","publisher":"t","version":"1.0.0.0","runtime":"15.0"}"#,
    )
    .unwrap();
    let source = [
        format!("table 51400 \"CpLog\"\n{{\n{body}}}\n#if A\n"),
        copy(51401, "CpIf", true),
        "#else\n".into(),
        copy(51401, "CpIf", false),
        "#endif\n#if A\n".into(),
        copy(51402, "CpElse", false),
        "#else\n".into(),
        copy(51402, "CpElse", true),
        "#endif\n#if A\n".into(),
        copy(51403, "CpMiddle", false),
        "#elif B\n".into(),
        copy(51403, "CpMiddle", true),
        "#else\n".into(),
        copy(51403, "CpMiddle", false),
        "#endif\n#if A\n".into(),
        copy(51404, "CpBoth", true),
        "#else\n".into(),
        copy(51404, "CpBoth", true),
        "#endif\n".into(),
        page(51411, "CpIf"),
        page(51412, "CpElse"),
        page(51413, "CpMiddle"),
        page(51414, "CpBoth"),
    ]
    .concat();
    std::fs::write(ws.join("a.al"), source).unwrap();
    let asked = [
        ("CallCpIf", "CpLog"),
        ("BareCpIf", "CpLog"),
        ("CallCpElse", "CpLog"),
        ("BareCpElse", "CpLog"),
        ("CallCpMiddle", "CpLog"),
        ("BareCpMiddle", "CpLog"),
        ("CallCpBoth", "CpLog"),
        ("BareCpBoth", "CpLog"),
    ];
    assert_eq!(
        answers(t.path(), &asked),
        [
            "unknown", "unknown", "unknown", "unknown", "unknown", "unknown", "no", "no"
        ]
    );
}

/// What a user sees: no firm `no` for either object's write, and a method in every build keeps
/// its firm answers.
#[test]
fn prove_gives_no_firm_no_for_the_other_builds_method() {
    let t = workspace();
    let got = answers(
        t.path(),
        &[
            ("PgInIf", "BC OwnLog"),
            ("PgInIf", "BC TabLog"),
            ("PxInTabExt", "BC OwnLog"),
            ("PgAlways", "BC TabLog"),
            ("PgAlways", "BC OwnLog"),
        ],
    );
    assert_eq!(got, ["unknown", "unknown", "unknown", "yes", "no"]);
}
