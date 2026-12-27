//! ENG-1178: a method that every build has, but that one build makes `local` (`internal`,
//! `protected`), is absent there for a caller that does not see it: a page's bare call goes to
//! the page's own method in that build. Before, the first `#if` arm's access counted for every
//! build, and an `#if` around the word alone read as public.
//!
//! alc 18.0.41 binds each call below as its row says, once with and once without `OLD`.

use crate::cli_eng662_unsure_alone::{alsem, answers, call_targets};

const DEP: &str = "e1178000-0000-4000-8000-000000001177";

/// One method per shape, each writing a log of its own object.
const TABLE: &str = r#"table 51300 "AV Tab"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
#if OLD
    procedure LocalElse() var L: Record "AV TabLog"; begin L.Insert(); end;
    local procedure LocalIf() var L: Record "AV TabLog"; begin L.Insert(); end;
#else
    local procedure LocalElse() var L: Record "AV TabLog"; begin L.Insert(); end;
    procedure LocalIf() var L: Record "AV TabLog"; begin L.Insert(); end;
#endif
#if OLD
    local
#endif
    procedure SplitLocal() var L: Record "AV TabLog"; begin L.Insert(); end;
#if OLD
    internal
#endif
    procedure SplitInternal() var L: Record "AV TabLog"; begin L.Insert(); end;
    procedure TbLocalElse() begin LocalElse(); end;
    procedure TbLocalIf() begin LocalIf(); end;
    procedure TbSplitLocal() begin SplitLocal(); end;
}
#if OLD
table 51301 "AV Copy"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    local procedure InCopy() begin end;
}
#else
table 51301 "AV Copy"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    procedure InCopy() begin end;
}
#endif
table 51302 "AV TabLog"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 51303 "AV OwnLog"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
"#;

const CALLERS: &str = r#"page 51310 "AV Page"
{
    SourceTable = "AV Tab";
    procedure LocalElse() var L: Record "AV OwnLog"; begin L.Insert(); end;
    procedure LocalIf() var L: Record "AV OwnLog"; begin L.Insert(); end;
    procedure SplitLocal() var L: Record "AV OwnLog"; begin L.Insert(); end;
    procedure SplitInternal() var L: Record "AV OwnLog"; begin L.Insert(); end;
    procedure PgLocalElse() begin LocalElse(); end;
    procedure PgLocalIf() begin LocalIf(); end;
    procedure PgSplitLocal() begin SplitLocal(); end;
    procedure PgSplitInternal() begin SplitInternal(); end;
}
page 51311 "AV Bare"
{
    SourceTable = "AV Tab";
    procedure BrLocalIf() begin LocalIf(); end;
}
page 51312 "AV CopyPage"
{
    SourceTable = "AV Copy";
    procedure InCopy() begin end;
    procedure CpInCopy() begin InCopy(); end;
}
page 51313 "AV DepPage"
{
    SourceTable = "AVD Tab";
    procedure DInternal() begin end;
    procedure DProtected() begin end;
    procedure DpInternal() begin DInternal(); end;
    procedure DpProtected() begin DProtected(); end;
}
tableextension 51314 "AV DepExt" extends "AVD Tab"
{
    procedure XtProtected() begin DProtected(); end;
}
"#;

const DEP_SOURCE: &str = r#"table 71300 "AVD Tab"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
#if OLD
    internal
#endif
    procedure DInternal() begin end;
#if OLD
    protected
#endif
    procedure DProtected() begin end;
}
"#;

fn workspace() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"e1178000-0000-4000-8000-000000001178","name":"ENG1178","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[{{"id":"{DEP}","name":"Dep1178","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(ws.join("t.al"), TABLE).unwrap();
    std::fs::write(ws.join("c.al"), CALLERS).unwrap();
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Tables":[{{"Id":71300,"Name":"AVD Tab","Fields":[{{"Id":1,"Name":"K","TypeDefinition":{{"Name":"Integer"}}}}],"Methods":[{{"Name":"DInternal"}},{{"Name":"DProtected"}}]}}],"AppId":"{DEP}","Name":"Dep1178","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_Dep1178_1.0.0.0.app"),
        DEP,
        "Dep1178",
        "1.0.0.0",
        &symbols,
        &[("src/Tab.Table.al", DEP_SOURCE)],
        "",
    );
    t
}

/// - `Pg*`, `CpInCopy`: `local` in one build, called from another object: both objects' methods.
/// - `Tb*`: the same methods called in their own table: always there.
/// - `PgSplitInternal`: `internal` in one build, called from the same app: always seen.
///   `DpInternal`: from another app: not.
/// - `DpProtected`: `protected` in one build, called from a page: not seen there; `XtProtected`:
///   from the table's extension: always seen.
/// - `BrLocalIf`: no other method of the name: the call compiles only where the table's is seen.
#[test]
fn a_method_local_in_one_build_leaves_the_call_its_other_target() {
    let t = workspace();
    let one = |a: &str| vec![(format!("{a}/0"), "none".to_string())];
    let both = |a: &str, b: &str| {
        let some = |x: &str| (format!("{x}/0"), "some_builds".to_string());
        let mut v = vec![some(a), some(b)];
        v.sort();
        v
    };
    let rows = [
        (
            "pglocalelse",
            both("table/51300#localelse", "page/51310#localelse"),
        ),
        (
            "pglocalif",
            both("table/51300#localif", "page/51310#localif"),
        ),
        (
            "pgsplitlocal",
            both("table/51300#splitlocal", "page/51310#splitlocal"),
        ),
        ("pgsplitinternal", one("table/51300#splitinternal")),
        ("tblocalelse", one("table/51300#localelse")),
        ("tblocalif", one("table/51300#localif")),
        ("tbsplitlocal", one("table/51300#splitlocal")),
        ("brlocalif", one("table/51300#localif")),
        ("cpincopy", both("table/51301#incopy", "page/51312#incopy")),
        (
            "dpinternal",
            both("table/71300#dinternal", "page/51313#dinternal"),
        ),
        (
            "dpprotected",
            both("table/71300#dprotected", "page/51313#dprotected"),
        ),
        ("xtprotected", one("table/71300#dprotected")),
    ];
    let wrong: Vec<String> = rows
        .iter()
        .map(|(from, want)| (from, call_targets(t.path(), from), want))
        .filter(|(_, got, want)| got != *want)
        .map(|(from, got, want)| format!("{from}: got {got:?}, want {want:?}"))
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// An extension's `Foo(Integer)` in an `#if`, beside its `Foo(Record)` in every build, over the
/// `Foo(Integer)` of another app's table. `Foo(1)` runs the table's in the build without `OLD`
/// (alc 18.0.41, each of the three calls).
#[test]
fn an_overload_in_every_build_does_not_make_the_one_in_an_if_hide_the_base() {
    const DEP5: &str = "e1178000-0000-4000-8000-0000000011a7";
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"e1178000-0000-4000-8000-0000000011a8","name":"P5","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[{{"id":"{DEP5}","name":"DepP5","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(
        ws.join("a.al"),
        r#"tableextension 51350 "P5 Ext" extends "P5 Tab"
{
#if OLD
    procedure Foo(I: Integer) begin end;
#endif
    procedure Foo(R: Record "P5 Tab") begin end;
    procedure InExt() begin Foo(1); end;
#if OLD
    local
#endif
    procedure Bar(I: Integer) begin end;
    procedure Bar(D: Decimal) begin end;
}
page 51351 "P5 Page"
{
    SourceTable = "P5 Tab";
    procedure InPage() begin Foo(1); end;
}
codeunit 51352 "P5 Cu"
{
    procedure InCu() var T: Record "P5 Tab"; begin T.Foo(1); end;
    procedure InBar() var T: Record "P5 Tab"; I: Integer; begin T.Bar(I); end;
}
"#,
    )
    .unwrap();
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Tables":[{{"Id":71350,"Name":"P5 Tab","Fields":[{{"Id":1,"Name":"K","TypeDefinition":{{"Name":"Integer"}}}}],"Methods":[{{"Name":"Foo","Parameters":[{{"Name":"I","TypeDefinition":{{"Name":"Integer"}}}}]}},{{"Name":"Bar","Parameters":[{{"Name":"I","TypeDefinition":{{"Name":"Integer"}}}}]}}]}},{{"Id":71351,"Name":"P5 Log","Fields":[{{"Id":1,"Name":"K","TypeDefinition":{{"Name":"Integer"}}}}]}}],"AppId":"{DEP5}","Name":"DepP5","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_DepP5_1.0.0.0.app"),
        DEP5,
        "DepP5",
        "1.0.0.0",
        &symbols,
        &[(
            "src/Tab.Table.al",
            r#"table 71350 "P5 Tab"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    procedure Foo(I: Integer) var L: Record "P5 Log"; begin L.Insert(); end;
    procedure Bar(I: Integer) var L: Record "P5 Log"; begin L.Insert(); end;
}
table 71351 "P5 Log"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
"#,
        )],
        "",
    );
    let asked = [
        ("InExt", "P5 Log"),
        ("InPage", "P5 Log"),
        ("InCu", "P5 Log"),
    ];
    assert_eq!(answers(t.path(), &asked), ["unknown"; 3]);

    // The extension's `Bar(Integer)` is the better match, and `local` with `OLD`: the table's own
    // runs there (alc 18.0.41), though the extension's `Bar(Decimal)` is always seen.
    let got = call_targets(t.path(), "inbar");
    assert!(
        got.contains(&("table/71350#bar/1".to_string(), "some_builds".to_string())),
        "{got:?}"
    );
}

/// What a user sees: no firm answer about either object's write where a build decides.
#[test]
fn prove_gives_no_firm_answer_where_a_build_hides_the_method() {
    let t = workspace();
    let mut asked = Vec::new();
    for from in [
        "PgLocalElse",
        "PgLocalIf",
        "PgSplitLocal",
        "PgSplitInternal",
    ] {
        asked.extend([(from, "AV TabLog"), (from, "AV OwnLog")]);
    }
    let mut want = vec!["unknown"; 6];
    want.extend(["yes", "no"]);
    assert_eq!(answers(t.path(), &asked), want, "{asked:?}");
}

/// An overload in another extension of the table counts where one build shows it: beside the
/// table's own `Half(Integer)`, `Half('x')` runs the extension's (alc 18.0.41). Which overload a
/// call takes isn't settled there, so `unknown`, never `no`.
#[test]
fn another_extensions_overload_public_in_one_build_is_a_candidate() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e1178000-0000-4000-8000-0000000011c9","name":"SB","publisher":"t","version":"1.0.0.0","runtime":"15.0"}"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("a.al"),
        r#"table 51390 "SB Tab"
{
    fields { field(1; K; Integer) { } }
    keys { key(P; K) { } }
    procedure Half(I: Integer) begin end;
}
table 51391 "SB Log" { fields { field(1; K; Integer) { } } keys { key(P; K) { } } }
tableextension 51392 "SB One" extends "SB Tab"
{
#if OLD
    local procedure Half(T: Text) begin end;
#else
    procedure Half(T: Text) var L: Record "SB Log"; begin L.Insert(); end;
#endif
}
tableextension 51393 "SB Two" extends "SB Tab"
{
    procedure GoText()
    begin
#if not OLD
        Half('x');
#endif
    end;
    procedure GoInt() begin Half(1); end;
}
"#,
    )
    .unwrap();
    let asked = [("GoText", "SB Log"), ("GoInt", "SB Log")];
    assert_eq!(answers(t.path(), &asked), ["unknown", "no"]);
}

/// Nobody calls `P`. Is a write of a caller open there? `no` only where both copies are `local`:
/// public in one, another app may call it, as one that is always public. d14 likewise calls only a
/// `P` dead that no build makes public.
#[test]
fn a_procedure_public_in_one_build_has_callers_nobody_sees() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e1178000-0000-4000-8000-0000000011c8","name":"WC","publisher":"t","version":"1.0.0.0","runtime":"15.0"}"#,
    )
    .unwrap();
    let copies = |old: &str, new: &str, name: &str| {
        format!(
            "#if OLD\n    {old} procedure P{name}() begin end;\n#else\n    {new} procedure P{name}() begin Commit(); end;\n#endif\n"
        )
    };
    std::fs::write(
        ws.join("a.al"),
        format!(
            "codeunit 51380 \"WC Cu\"\n{{\n{}{}{}{}}}\n",
            copies("local", "local", "Local"),
            copies("local", "", "Half"),
            copies("", "", "Public"),
            copies("local", "internal", "Inner"),
        ),
    )
    .unwrap();
    let open = |p: &str| {
        let id = format!("WC Cu.{p}");
        let args = ["prove", "ws", &id, "callers-have-pending-writes"];
        let got = alsem(t.path(), &args);
        got["payload"]["result"]["answer"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let got = ["PLocal", "PHalf", "PPublic", "PInner"].map(open);
    assert_eq!(got, ["no", "unknown", "unknown", "unknown"]);

    let d14 = alsem(
        t.path(),
        &[
            "analyze",
            "ws",
            "--format",
            "json",
            "--deterministic",
            "--detector",
            "d14-dead-routine",
        ],
    );
    let mut dead: Vec<&str> = (d14["payload"]["findings"].as_array().unwrap().iter())
        .map(|f| f["primaryLocation"]["routineName"].as_str().unwrap())
        .collect();
    dead.sort_unstable();
    // `PInner`'s copies say different things: one finding each.
    assert_eq!(dead, ["PInner", "PInner", "PLocal"], "{d14:#}");
}

/// The same method called on a variable or in a `with`. Where a build hides it, the platform's
/// `Insert`, `SaveAsPdf`, `Close` or `SetTableView` runs, the codeunit's own `Refresh`, or `Pick(Decimal)` (alc 18.0.41,
/// every call with and without `OLD`). Each shape has a control: `MB RepSame` and `MB Same`'s
/// `Insert` and `Refresh` are public in every build, `Sure(I)` takes the visible overload in both,
/// and `InTable` sees its own table's method.
#[test]
fn a_method_hidden_in_one_build_leaves_a_member_call_its_other_target() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e1178000-0000-4000-8000-0000000011b8","name":"MB","publisher":"t","version":"1.0.0.0","runtime":"15.0"}"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("m.al"),
        r#"table 51360 "MB Word"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
#if OLD
    local
#endif
    procedure Insert() begin end;
#if OLD
    local
#endif
    procedure Refresh() var L: Record "MB TabLog"; begin L.Insert(); end;
    procedure InTable() var W: Record "MB Word"; begin W.Insert(); end;
}
table 51361 "MB Copies"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
#if OLD
    local procedure Insert() begin end;
#else
    procedure Insert() begin end;
#endif
}
table 51362 "MB Same"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    procedure Insert() begin end;
    procedure Refresh() var L: Record "MB TabLog"; begin L.Insert(); end;
#if OLD
    local
#endif
    procedure Pick(X: Integer) var L: Record "MB TabLog"; begin L.Insert(); end;
    procedure Pick(X: Decimal) var L: Record "MB OwnLog"; begin L.Insert(); end;
    procedure Sure(X: Integer) var L: Record "MB TabLog"; begin L.Insert(); end;
#if OLD
    local
#endif
    procedure Sure(X: Decimal) var L: Record "MB OwnLog"; begin L.Insert(); end;
}
table 51363 "MB TabLog" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 51364 "MB OwnLog" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 51365 "MB RepLog" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
report 51366 "MB RepWord"
{
    trigger OnPreReport() var L: Record "MB RepLog"; begin L.Insert(); end;
#if OLD
    local
#endif
    procedure SaveAsPdf(T: Code[250]) begin end;
}
report 51367 "MB RepSame"
{
    trigger OnPreReport() var L: Record "MB RepLog"; begin L.Insert(); end;
    procedure SaveAsPdf(T: Code[250]) begin end;
}
query 51369 "MB Qu"
{
    elements { dataitem(D; "MB OwnLog") { column(K; K) { } } }
#if OLD
    local
#endif
    procedure Close() var L: Record "MB TabLog"; begin L.Insert(); end;
}
query 51370 "MB QuSame"
{
    elements { dataitem(D; "MB OwnLog") { column(K; K) { } } }
    procedure Close() var L: Record "MB TabLog"; begin L.Insert(); end;
}
query 51372 "MB QuIf"
{
    elements { dataitem(D; "MB OwnLog") { column(K; K) { } } }
#if not OLD
    procedure Close() var L: Record "MB TabLog"; begin L.Insert(); end;
#endif
}
xmlport 51371 "MB Xml"
{
    schema { textelement(Root) { } }
#if OLD
    local
#endif
    procedure SetTableView(var W: Record "MB Word") var L: Record "MB TabLog"; begin L.Insert(); end;
}
codeunit 51368 "MB Cu"
{
    procedure CloseQu() var Q: Query "MB Qu"; begin Q.Close(); end;
    procedure CloseSame() var Q: Query "MB QuSame"; begin Q.Close(); end;
    procedure CloseIf() var Q: Query "MB QuIf"; begin Q.Close(); end;
    procedure ViewXml() var X: XmlPort "MB Xml"; W: Record "MB Word"; begin X.SetTableView(W); end;
    procedure Refresh() var L: Record "MB OwnLog"; begin L.Insert(); end;
    procedure OnWord() var W: Record "MB Word"; begin W.Insert(); end;
    procedure OnCopies() var C: Record "MB Copies"; begin C.Insert(); end;
    procedure OnSame() var S: Record "MB Same"; begin S.Insert(); end;
    procedure WithWord() var W: Record "MB Word"; begin with W do Refresh(); end;
    procedure WithSame() var S: Record "MB Same"; begin with S do Refresh(); end;
    procedure OnPick() var S: Record "MB Same"; I: Integer; begin S.Pick(I); end;
    procedure OnSure() var S: Record "MB Same"; I: Integer; begin S.Sure(I); end;
    procedure RunWord() var R: Report "MB RepWord"; T: Code[250]; begin R.SaveAsPdf(T); end;
    procedure RunSame() var R: Report "MB RepSame"; T: Code[250]; begin R.SaveAsPdf(T); end;
}
"#,
    )
    .unwrap();
    let rows = [
        // `yes` as for an `Insert` that is missing in one build (ENG-651's `MemberAny`): one of
        // the two writes. It was a firm `no`.
        ("OnWord", "MB Word", "yes"),
        ("OnCopies", "MB Copies", "yes"),
        ("OnSame", "MB Same", "no"),
        ("InTable", "MB Word", "no"),
        ("WithWord", "MB TabLog", "unknown"),
        ("WithWord", "MB OwnLog", "unknown"),
        ("WithSame", "MB TabLog", "yes"),
        ("WithSame", "MB OwnLog", "no"),
        ("OnPick", "MB TabLog", "unknown"),
        ("OnPick", "MB OwnLog", "unknown"),
        ("OnSure", "MB TabLog", "yes"),
        ("OnSure", "MB OwnLog", "no"),
        ("RunWord", "MB RepLog", "unknown"),
        ("RunSame", "MB RepLog", "no"),
        ("CloseQu", "MB TabLog", "unknown"),
        ("CloseSame", "MB TabLog", "yes"),
        ("CloseIf", "MB TabLog", "unknown"),
        ("ViewXml", "MB TabLog", "unknown"),
    ];
    let asked = rows.map(|(from, table, _)| (from, table));
    assert_eq!(answers(t.path(), &asked), rows.map(|r| r.2), "{asked:?}");
}
