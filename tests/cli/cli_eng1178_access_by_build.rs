//! ENG-1178: a method that every build has, but that one build makes `local` (`internal`,
//! `protected`), is absent there for a caller that does not see it: a page's bare call goes to
//! the page's own method in that build. Before, the first `#if` arm's access counted for every
//! build, and an `#if` around the word alone read as public.
//!
//! alc 18.0.41 binds each call below as its row says, once with and once without `OLD`.

use crate::clean_env::command;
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

const TILL: &str = r#"table 51380 "MT Mark" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 51381 "MT Hard" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
codeunit 51382 "MT Till"
{
    procedure Ring() var H: Record "MT Hard"; begin H.Insert(); end;
    procedure TableNo(): Integer begin Ring(); end;
}
codeunit 51383 "MT Board"
{
    procedure Show(X: Text) var T: Codeunit "MT Till"; begin T.Ring(); end;
    procedure Show(X: Integer) begin end;
    procedure Take(X: Variant) var T: Codeunit "MT Till"; begin T.Ring(); end;
    procedure Never(X: Text) var T: Codeunit "MT Till"; begin T.Ring(); end;
    procedure Never(X: Integer) begin end;
    procedure Never(X: Boolean) begin end;
    procedure Other(X: Variant) var T: Codeunit "MT Till"; begin T.Ring(); end;
    procedure Other(X: Integer) begin end;
}
"#;

/// The workspace of [`TILL`] and `files`.
fn till(files: &[&str]) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e1178000-0000-4000-8000-0000000011c8","name":"MT","publisher":"t","version":"1.0.0.0","runtime":"15.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("till.al"), TILL).unwrap();
    for (i, text) in files.iter().enumerate() {
        std::fs::write(ws.join(format!("f{i}.al")), text).unwrap();
    }
    t
}

/// What `MT Go` writes (down), and whether `Ring` runs with a write open (up).
fn down_and_up(files: &[&str]) -> [String; 2] {
    let t = till(files);
    let up = "callers-have-pending-writes";
    let ring = "Codeunit \"MT Till\"::Ring";
    let r = &alsem(t.path(), &["prove", "ws", ring, up, "--no-dependents"])["payload"]["result"];
    // An `unknown` says why.
    let why = r["blockedBy"].as_array().is_some_and(|b| !b.is_empty());
    assert_eq!(why, r["answer"] == "unknown", "{files:?}: {r:#}");
    [
        answers(t.path(), &[("GoMt", "MT Hard")]).remove(0),
        r["answer"].as_str().unwrap().into(),
    ]
}

/// ENG-1243: the type that a call returns is not certain where a build hides the table's procedure or
/// lacks it: the platform's `Count` returns an Integer, so another `Show` runs, and its `RecordId` has a
/// `TableNo` of its own. It was a firm `yes`, down and up. It stays one where every build of the call has
/// the procedure and sees it, and where only one procedure can take the call (`Take`).
///
/// DISCRIMINATION: without `result_varies_by_build` in `type_call_result_arg_member`, `C.Count()` is a
/// firm `yes`; in `type_call_result_arg_bare`, `Count()`; in `infer_cross_object_chain_receiver`,
/// `C.RecordId()`; in `infer_call_result_receiver`, `RecordId()`. Without `overloads_by_build` in
/// `select_overload`, `Show` is a firm `yes` going up; without `sure_type` in
/// `position_provably_incompatible`, `Other(Variant)` is one, down too.
#[test]
fn the_type_of_a_method_that_one_build_hides_or_lacks_is_not_certain() {
    const SURE: [&str; 2] = ["yes", "yes"];
    const OPEN: [&str; 2] = ["unknown", "unknown"];
    const COUNT: &str = "procedure Count(): Text";
    const ID: &str = "procedure RecordId(): Codeunit \"MT Till\"";
    // Only `Never(Text)` calls `Ring`, and no build runs it.
    const NEVER: &str = "procedure Count(): Boolean";
    let mut wrong = Vec::new();
    for (head, call, in_extension, sure, open) in [
        (COUNT, "V.Show(C.Count())", false, SURE, OPEN),
        (COUNT, "V.Show(Count())", true, SURE, OPEN),
        (COUNT, "V.Take(C.Count())", false, SURE, SURE),
        (COUNT, "V.Other(C.Count())", false, SURE, OPEN),
        (NEVER, "V.Never(C.Count())", false, ["no", "no"], OPEN),
        (ID, "I := C.RecordId().TableNo()", false, SURE, OPEN),
        (ID, "I := RecordId().TableNo()", true, SURE, OPEN),
    ] {
        let body = "begin\n    end;";
        let in_old = format!("#if OLD\n{call};\n#endif\n        I := 0");
        let call = call.to_string();
        for (methods, call, right) in [
            // In every build.
            (
                format!("#if OLD\n    {head}\n#else\n    {head}\n#endif\n    {body}"),
                &call,
                sure,
            ),
            // Hidden in one build.
            (
                format!("#if OLD\n    local {head}\n#else\n    {head}\n#endif\n    {body}"),
                &call,
                open,
            ),
            // Missing in one build.
            (
                format!("#if OLD\n    {head}\n    {body}\n#endif"),
                &call,
                open,
            ),
            // Missing in one build, and the call with it.
            (
                format!("#if OLD\n    {head}\n    {body}\n#endif"),
                &in_old,
                sure,
            ),
        ] {
            let table = format!(
                "table 51384 \"MT Crate\"\n{{\n    fields {{ field(1; K; Integer) {{ }} }}\n{methods}\n}}\n"
            );
            let object = match in_extension {
                true => "tableextension 51385 \"MT Ext\" extends \"MT Crate\"",
                false => "codeunit 51385 \"MT Use\"",
            };
            let user = format!(
                "{object}\n{{\n    procedure GoMt()\n    var\n        C: Record \"MT Crate\";\n        M: \
                 Record \"MT Mark\";\n        V: Codeunit \"MT Board\";\n        I: Integer;\n    begin\n        \
                 M.Insert();\n        {call};\n    end;\n}}\n"
            );
            let got = down_and_up(&[&table, &user]);
            if got != right {
                wrong.push(format!("{call}: {got:?}, right: {right:?}: {methods}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// ENG-1243: an ordinary call without `#if` has one type in every build, so its caller stays certain.
/// A `[TryFunction]` and the run of a codeunit or page return a value without naming a type, and an
/// overload without a return type (`Load(Text)`) says nothing about builds.
///
/// DISCRIMINATION: with a missing return type read as one that varies in
/// `call_result_arg_from_routine_node`, `TryPost()`, the runs and `Load(1)` are `unknown`.
#[test]
fn the_type_of_an_ordinary_call_does_not_depend_on_the_build() {
    const LOG: &str = r#"codeunit 51384 "MT Log"
{
    procedure Note(Ok: Boolean) var T: Codeunit "MT Till"; begin T.Ring(); end;
    procedure Note(Msg: Text) begin end;
    procedure Close(How: Action) var T: Codeunit "MT Till"; begin T.Ring(); end;
    procedure Close(Msg: Text) begin end;
}
codeunit 51386 "MT Post"
{
    trigger OnRun() begin end;
    [TryFunction] procedure TryPost() begin end;
    procedure Posted(): Boolean begin end;
    procedure Load(Id: Integer): Boolean begin end;
    procedure Load(Name: Text) begin end;
}
page 51387 "MT Sheet" { trigger OnOpenPage() begin end; }
"#;
    for call in [
        "L.Note(P.TryPost())",
        "L.Note(P.Run())",
        "L.Note(Codeunit.Run(Codeunit::\"MT Post\"))",
        "L.Note(P.Posted())",
        "L.Note(P.Load(1))",
        "L.Note(M.IsEmpty())",
        "L.Note(Confirm('Post?'))",
        "L.Close(S.RunModal())",
        "L.Close(Page.RunModal(Page::\"MT Sheet\"))",
    ] {
        let user = format!(
            "codeunit 51385 \"MT Use\" {{ procedure GoMt() var M: Record \"MT Mark\"; L: Codeunit \"MT \
             Log\"; P: Codeunit \"MT Post\"; S: Page \"MT Sheet\"; begin M.Insert(); {call}; end; }}"
        );
        assert_eq!(down_and_up(&[LOG, &user])[1], "yes", "{call}");
    }
}

/// ENG-1243: a table's own `Modify` that the platform can't take, called with an argument whose type
/// depends on the build: which one runs isn't known, and the caller is still shown.
///
/// DISCRIMINATION: with `TableProcedure::shape` always `Exact`, up is a firm `yes`.
#[test]
fn a_caller_of_a_tables_own_modify_is_not_lost_where_its_argument_depends_on_the_build() {
    const DOC: &str = r#"table 51386 "MT Doc"
{
    fields { field(1; K; Integer) { } }
    procedure Modify(Note: Text; Force: Boolean) var T: Codeunit "MT Till"; begin T.Ring(); end;
    procedure Modify(Qty: Integer; Force: Boolean) begin end;
}
"#;
    let user = "codeunit 51385 \"MT Use\" { procedure GoMt() var M: Record \"MT Mark\"; D: Record \"MT \
                Doc\"; C: Record \"MT Crate\"; begin M.Insert(); D.Modify(C.Count(), true); end; }";
    for (count, right) in [
        ("procedure Count(): Text begin end;", ["yes", "yes"]),
        (
            "\n#if OLD\n    procedure Count(): Text begin end;\n#endif\n",
            ["unknown", "unknown"],
        ),
    ] {
        let table = format!(
            "table 51384 \"MT Crate\" {{ fields {{ field(1; K; Integer) {{ }} }} {count} }}"
        );
        assert_eq!(down_and_up(&[DOC, &table, user]), right, "{count}");
    }
}

/// `MT Crate` with a `Count(): Text` in every build, hidden in one, and missing in one.
const CRATES: [(&str, &str); 3] = [
    ("every", "procedure Count(): Text begin end;"),
    (
        "hidden",
        "\n#if OLD\n    local procedure Count(): Text begin end;\n#else\n    procedure Count(): Text begin end;\n#endif\n",
    ),
    (
        "missing",
        "\n#if OLD\n    procedure Count(): Text begin end;\n#endif\n",
    ),
];

fn crate_table(count: &str) -> String {
    format!("table 51384 \"MT Crate\" {{ fields {{ field(1; K; Integer) {{ }} }} {count} }}")
}

/// ENG-1243: where the type of an argument depends on the build, each overload that some build may run
/// stays a target, in every way to call it: none is certain, down or up, and none is lost.
///
/// DISCRIMINATION: with `overloads_by_build` always `None`, `second` is a firm `no` in the hidden and
/// the missing form; with `DispatchShape::OverloadByBuild` read as `AmbiguousOverload` in `project.rs`,
/// up is a firm `yes`, as with `is_by_build_call` always `false`; without the implementer's
/// routes in `interface_delegate_routes`, `implementer` loses its caller; without `by_build` in the
/// adapter's `interface`, it is a firm `yes` going down.
#[test]
fn every_overload_that_some_build_runs_stays_a_target_and_none_is_certain() {
    const RING: &str = "var T: Codeunit \"MT Till\"; begin T.Ring(); end;";
    let bell = |head: &str, rest: &str| {
        format!("codeunit 51386 \"MT Bell\" {head} {{ {} }}", {
            rest.replace("RING", RING)
        })
    };
    let two = "procedure Say(X: Text) begin end; procedure Say(X: Integer) RING";
    let interface = "interface \"IMtBell\" { procedure Say(X: Text); procedure Say(X: Integer); }";
    let holder = r#"interface "IMtStep" { procedure Act(); }
codeunit 51388 "MT Quiet" implements "IMtStep" { procedure Act() begin end; }
codeunit 51389 "MT Loud" implements "IMtStep" { procedure Act() var T: Codeunit "MT Till"; begin T.Ring(); end; }
codeunit 51387 "MT Host"
{
    Access = Internal;
    var Step: Interface "IMtStep";
    internal procedure Keep(S: Interface "IMtStep"; Note: Text) begin Step := S; end;
    internal procedure Keep(S: Interface "IMtStep"; Size: Integer) begin Step := S; end;
    internal procedure Act() begin Step.Act(); end;
}
codeunit 51390 "MT One" { procedure A() var H: Codeunit "MT Host"; Q: Codeunit "MT Quiet"; begin H.Keep(Q, 'x'); H.Act(); end; }
"#;
    let open = ["unknown", "unknown"];
    let mut wrong = Vec::new();
    // `sure`: with the table's `Count` in every build; `varies`: hidden or missing in one.
    for (name, files, call, sure, varies) in [
        // Every build with the table's `Count` runs `Say(Text)`, the others `Say(Integer)`.
        (
            "second",
            bell("", two),
            "B.Say(C.Count())",
            ["no", "no"],
            open,
        ),
        (
            "all",
            bell(
                "",
                "procedure Say(X: Text) RING procedure Say(X: Integer) RING",
            ),
            "B.Say(C.Count())",
            ["yes", "yes"],
            open,
        ),
        // The first argument picks, and the overloads agree on the one that depends on the build.
        (
            "agree",
            bell(
                "",
                "procedure Say(X: Integer; Y: Variant) RING procedure Say(X: Text; Y: Variant) begin end;",
            ),
            "B.Say(1, C.Count())",
            ["yes", "yes"],
            ["yes", "yes"],
        ),
        // The first argument rules `Say(Text; ..)` out; which of the other two runs is a gap going down.
        (
            "ruled-out",
            bell(
                "",
                "procedure Say(X: Text; Y: Text) RING procedure Say(X: Integer; Y: Text) begin end; procedure Say(X: Integer; Y: Integer) begin end;",
            ),
            "B.Say(1, C.Count())",
            ["no", "no"],
            ["unknown", "no"],
        ),
        // Another app may implement the interface: never a `no` going down.
        (
            "implementer",
            format!("{interface}\n{}", bell("implements \"IMtBell\"", two)),
            "I := B; I.Say(C.Count())",
            ["unknown", "no"],
            open,
        ),
        // Both `Keep` store the codeunit, so every build runs `MT Loud`.
        (
            "holder",
            holder.to_string(),
            "H.Keep(L, C.Count()); H.Act()",
            ["yes", "yes"],
            ["yes", "unknown"],
        ),
    ] {
        let vars = match name {
            "implementer" => "B: Codeunit \"MT Bell\"; I: Interface \"IMtBell\";",
            "holder" => "H: Codeunit \"MT Host\"; L: Codeunit \"MT Loud\";",
            _ => "B: Codeunit \"MT Bell\";",
        };
        let user = format!(
            "codeunit 51385 \"MT Use\" {{ procedure GoMt() var M: Record \"MT Mark\"; C: Record \"MT \
             Crate\"; {vars} begin M.Insert(); {call}; end; }}"
        );
        for (form, count) in CRATES {
            let right = if form == "every" { sure } else { varies };
            let got = down_and_up(&[&files, &crate_table(count), &user]);
            if got != right {
                wrong.push(format!("{name}, {form}: {got:?}, right: {right:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// ENG-1243: a call on an internal interface is closed: al-sem knows every procedure it may run. Where
/// the build chooses the overload of one implementer, both are named beside the other implementer's
/// procedure, and the call stays open. With no other implementer the row is `ambiguous`, which counts as
/// not resolved.
///
/// DISCRIMINATION: without `by_build` in `derive_callsite_resolutions`, the row names one; without
/// `undecided` there, it is closed.
#[test]
fn a_closed_interface_call_names_the_overloads_that_some_build_runs() {
    use al_sem::program::model::program_calls::assemble_and_resolve_workspace_program;
    let bell = "interface \"IMtBell\" { Access = Internal; procedure Say(X: Variant); }\ncodeunit 51386 \
                \"MT Bell\" implements \"IMtBell\" { procedure Say(X: Variant) begin end; procedure \
                Say(X: Integer) begin end; }";
    let chime = "codeunit 51387 \"MT Chime\" implements \"IMtBell\" { procedure Say(X: Variant) begin \
                 end; }";
    let user = "codeunit 51385 \"MT Use\" { procedure GoMt(I: Interface \"IMtBell\") var C: Record \"MT \
                Crate\"; begin I.Say(C.Count()); end; }";
    for ((form, count), others) in (CRATES.iter()).flat_map(|c| [(c, ""), (c, chime)]) {
        let t = till(&[bell, others, &crate_table(count), user]);
        let inputs = al_sem::program::inputs::WorkspaceInputs::read(
            &t.path().join("ws"),
            &crate::fingerprint_needs(),
        );
        let needs = al_sem::program::model::workspace::AssemblyNeeds::BASE;
        let model = assemble_and_resolve_workspace_program(&inputs, false, needs).unwrap();
        let snapshot = al_sem::engine::l5::snapshot::compose_snapshot(&model);
        let rows: Vec<_> = (snapshot.callsite_resolutions.iter())
            .filter(|r| r.callee_display == "I.Say")
            .collect();
        assert_eq!(rows.len(), 1, "{form}: {rows:#?}");
        let named = rows[0].candidates.as_ref().map_or(0, Vec::len);
        let is = (rows[0].status.as_str(), named, rows[0].open_world);
        let right = match (*form, others) {
            ("every", "") => ("polymorphic", 1, Some(false)),
            ("every", _) => ("polymorphic", 2, Some(false)),
            (_, "") => ("ambiguous", 2, None),
            _ => ("polymorphic", 3, Some(true)),
        };
        assert_eq!(is, right, "{form}: {rows:#?}");
    }
}

/// ENG-1243: a procedure that only such a call may run is not dead: neither for d14 nor for the
/// editor's `--analyze`. A sibling that nobody calls still is.
///
/// DISCRIMINATION: without `one_of_several` in `UndecidedCalls::may_call`, d14 names both `Say`.
#[test]
fn an_overload_that_some_build_runs_is_not_dead() {
    let user = "codeunit 51385 \"MT Use\" { trigger OnRun() var C: Record \"MT Crate\"; begin \
                Say(C.Count()); end; local procedure Say(X: Text) begin end; local procedure Say(X: \
                Integer) begin end; local procedure Idle() begin end; }";
    for (form, count) in &CRATES[1..] {
        let t = till(&[&crate_table(count), user]);
        let d14 = [
            "analyze",
            "ws",
            "--detector",
            "d14-dead-routine",
            "--format",
            "json",
        ];
        let found = alsem(t.path(), &d14)["payload"]["findings"].to_string();
        assert!(found.contains("Idle"), "{form}: {found}");
        assert!(!found.contains("Say"), "{form}: {found}");
        let out = command(env!("CARGO_BIN_EXE_al-call-hierarchy"))
            .args(["--project", "ws", "--analyze", "--format", "json"])
            .arg("--no-telemetry")
            .current_dir(t.path())
            .output()
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let unused = v.to_string();
        assert!(unused.contains("Idle' is never called"), "{form}: {unused}");
        assert!(!unused.contains("Say' is never called"), "{form}: {unused}");
    }
}

/// ENG-1243: the same where the procedure stands in a dependency, read from its source and again from
/// the stored copy. And a codeunit's procedure whose arms return different types: `Show(Text)` runs in
/// one build only, so asked who calls `Ring`, a firm `yes` was wrong.
///
/// DISCRIMINATION: without the build's mark for a missing return type in
/// `call_result_arg_from_routine_node`, `M.Coin()` is a firm `yes` going up; without `varies` in
/// `type_call_result_arg_member`, `M.Weigh(1)`.
#[test]
fn the_result_of_a_procedure_that_varies_by_build_is_not_certain_in_a_dependency_either() {
    const SHELF: &str = r#"table 51386 "MT Shelf"
{
    fields { field(1; K; Integer) { } }
#if OLD
    procedure Count(): Text begin end;
    internal procedure Mark(): Text begin end;
#else
    procedure Mark(): Text begin end;
#endif
    procedure Label(): Text begin end;
}
codeunit 51387 "MT Mint"
{
#if OLD
    procedure Coin(): Text begin end;
#else
    procedure Coin(): Integer begin end;
#endif
#if OLD
    procedure Melt(X: Integer): Text begin end;
#else
    procedure Melt(X: Integer): Integer begin end;
#endif
    procedure Melt(X: Decimal): Text begin end;
#if OLD
    procedure Weigh(X: Integer): Text begin end;
#endif
    procedure Weigh(X: Decimal): Integer begin end;
}
"#;
    for (call, in_dependency, right) in [
        ("S.Label()", true, "yes"),
        ("S.Count()", true, "unknown"),
        ("S.Mark()", true, "unknown"),
        ("M.Coin()", true, "unknown"),
        ("M.Coin()", false, "unknown"),
        ("M.Weigh(1)", true, "unknown"),
        ("M.Weigh(1)", false, "unknown"),
        ("M.Melt(1)", false, "unknown"),
    ] {
        let user = format!(
            "codeunit 51385 \"MT Use\" {{ procedure GoMt() var S: Record \"MT Shelf\"; K: Record \"MT \
             Mark\"; M: Codeunit \"MT Mint\"; V: Codeunit \"MT Board\"; begin K.Insert(); V.Show({call}); \
             end; }}"
        );
        let own = if in_dependency { "" } else { SHELF };
        let t = till(&[&user, own]);
        let ws = t.path().join("ws");
        if in_dependency {
            std::fs::write(
                ws.join("app.json"),
                format!(
                    r#"{{"id":"e1178000-0000-4000-8000-0000000011c8","name":"MT","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[{{"id":"{DEP}","name":"Dep1178","publisher":"probe","version":"1.0.0.0"}}]}}"#
                ),
            )
            .unwrap();
            // The IR cache keeps no package of fewer than 8 files.
            let more: Vec<_> = (51390..51398)
                .map(|n| {
                    let text = format!("codeunit {n} \"MT More {n}\" {{ }}");
                    (format!("src/More{n}.al"), text)
                })
                .collect();
            let mut files = vec![("src/Shelf.al", SHELF)];
            files.extend(more.iter().map(|(p, t)| (p.as_str(), t.as_str())));
            crate::symbol_app::write_source_app(
                &ws.join(".alpackages/probe_Dep1178_1.0.0.0.app"),
                DEP,
                "Dep1178",
                "1.0.0.0",
                "{}",
                &files,
                "",
            );
        }
        for warm in [false, true] {
            for (routine, question) in [
                ("Codeunit \"MT Use\"::GoMt", "writes-table:MT Hard"),
                ("Codeunit \"MT Till\"::Ring", "callers-have-pending-writes"),
            ] {
                let report = t.path().join("report.jsonl");
                let _ = std::fs::remove_file(&report);
                let out = command(env!("CARGO_BIN_EXE_alsem"))
                    .args(["prove", "ws", routine, question])
                    .args(question.starts_with("callers").then_some("--no-dependents"))
                    .current_dir(t.path())
                    .env("RUST_LOG", "off")
                    .env("XDG_CACHE_HOME", t.path().join("xdg"))
                    .env("ALSEM_IR_CACHE", "on")
                    .env(
                        "ALSEM_IR_CACHE_DIR",
                        t.path().join("ir").join(question.replace(':', "-")),
                    )
                    .env("ALSEM_IR_CACHE_REPORT", &report)
                    .output()
                    .unwrap();
                let what =
                    format!("{call}, in a dependency: {in_dependency}, warm: {warm}, {question}");
                let v: serde_json::Value =
                    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
                        panic!("{what}: {e}: {}", String::from_utf8_lossy(&out.stderr))
                    });
                assert_eq!(v["payload"]["result"]["answer"], right, "{what}: {v}");
                if in_dependency && cfg!(target_os = "linux") {
                    let hits = std::fs::read_to_string(&report)
                        .unwrap()
                        .lines()
                        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
                        .filter_map(|l| l["counters"]["disk_hits"].as_u64())
                        .sum::<u64>();
                    assert_eq!(hits > 0, warm, "{what}: precondition, hits: {hits}");
                }
            }
        }
    }
}

/// ENG-1243: `tests` and `impact` don't lose the caller whose overload depends on the build, and show it
/// as possible: behind the overload, and as the direct caller of the overload itself.
///
/// DISCRIMINATION: with `is_by_build_call` always `false`, no caller is possible and the way is
/// `onlyOpen`; with a boundary of its own, the overload has no direct caller.
#[test]
fn a_caller_whose_overload_depends_on_the_build_is_still_shown() {
    for (open, table) in [
        (false, "procedure Count(): Text begin end;"),
        (
            true,
            "\n#if OLD\n    procedure Count(): Text begin end;\n#endif\n",
        ),
    ] {
        let table = format!(
            "table 51384 \"MT Crate\" {{ fields {{ field(1; K; Integer) {{ }} }} {table} }}"
        );
        let test = r#"codeunit 51385 "MT Test"
{
    Subtype = Test;
    [Test] procedure Goes() var C: Record "MT Crate"; V: Codeunit "MT Board"; begin V.Show(C.Count()); end;
}"#;
        let t = till(&[&table, test]);
        let ask = |command: &str, routine: &str, more: &[&str]| {
            let args = [
                &[command, "ws", "--routine", routine, "--format", "json"],
                more,
            ];
            let v = alsem(t.path(), &args.concat());
            v.get("payload").unwrap_or(&v).clone()
        };
        let ring = "Codeunit \"MT Till\"::Ring";
        let show = "Codeunit \"MT Board\"::Show(Text)";
        for routine in [ring, show] {
            for tier in [&[][..], &["--tier", "local"]] {
                let v = ask("tests", routine, tier);
                let selected = v["runFirst"].as_array().unwrap();
                let goes = selected.iter().find(|r| r["procedure"] == "Goes");
                let goes = goes.unwrap_or_else(|| panic!("{routine}, {tier:?}: {v:#}"));
                assert_eq!(goes["class"] == "possible", open, "{routine}: {goes:#}");
            }
            let up = &ask("impact", routine, &[])["roots"][0]["up"];
            assert_eq!(up["ancestors"]["onlyOpen"], 0, "{routine}: {up:#}");
            if routine == show {
                assert_eq!(up["callers"]["count"], 1, "{up:#}");
                let first = &up["callers"]["first"][0];
                assert_eq!(first["possible"] == true, open, "{up:#}");
            }
        }
    }
}

/// ENG-1243: an error raised behind a call of which the build chooses the target still passes the
/// `[TryFunction]` around that call, so an unprotected way is never ruled out for want of a caller.
///
/// DISCRIMINATION: with a boundary of its own for such a call, the way ends at the call.
#[test]
fn who_catches_the_error_is_asked_past_a_call_of_which_the_build_chooses_the_target() {
    let user = "codeunit 51385 \"MT Use\" { procedure GoMt() var C: Record \"MT Crate\"; B: Codeunit \
                \"MT Bell\"; begin B.Say(C.Count()); end; [TryFunction] procedure TryGo() begin \
                GoMt(); end; procedure Bare() begin if TryGo() then; end; }";
    let bell = "codeunit 51386 \"MT Bell\" { procedure Say(X: Text) var T: Codeunit \"MT Till\"; begin \
                T.Ring(); end; procedure Say(X: Integer) begin end; }";
    for (form, count) in CRATES {
        let t = till(&[&crate_table(count), bell, user]);
        let ring = "Codeunit \"MT Till\"::Ring";
        let ask = "callers-intercept-errors";
        let v = alsem(t.path(), &["prove", "ws", ring, ask, "--no-dependents"]);
        let answer = &v["payload"]["result"]["answer"];
        let right = if form == "every" { "yes" } else { "unknown" };
        assert_eq!(answer, right, "{form}: {v:#}");
    }
}

/// ENG-1243: the same past a page. Where some build opens the page over an overload that is a
/// `[TryFunction]`, or that a procedure calls which collects errors, `no` is not certain: not even one
/// with a condition.
///
/// DISCRIMINATION: with the steps of `is_by_build_call` left out in `site_guard` or in
/// `collecting_openers`, or with a boundary of their own, such a row says `no`.
#[test]
fn who_catches_the_error_of_a_page_is_asked_past_such_a_call_too() {
    let page = "codeunit 51388 \"MT Raise\" { procedure Raise() var Info: ErrorInfo; begin \
                Info.Message := 'x'; Info.Collectible(true); Error(Info); end; }\npage 51389 \"MT \
                Leaf\" { trigger OnOpenPage() var R: Codeunit \"MT Raise\"; begin R.Raise(); end; }";
    let bell = |attribute: &str| {
        format!(
            "codeunit 51386 \"MT Bell\" {{ {attribute} procedure Say(X: Text) begin end; {attribute} \
             procedure Say(X: Integer) begin Page.RunModal(Page::\"MT Leaf\"); end; }}"
        )
    };
    let user = |attribute: &str, call: &str| {
        format!(
            "codeunit 51385 \"MT Use\" {{ {attribute} procedure GoMt() var C: Record \"MT Crate\"; B: \
             Codeunit \"MT Bell\"; begin {call} end; }}"
        )
    };
    let collect = "[ErrorBehavior(ErrorBehavior::Collect)]";
    for (name, bell, user) in [
        ("collect", bell(""), user(collect, "B.Say(C.Count());")),
        (
            "try",
            bell("[TryFunction]"),
            user("", "if B.Say(C.Count()) then;"),
        ),
    ] {
        for (form, count) in CRATES {
            let t = till(&[&crate_table(count), page, &bell, &user]);
            let ask = "callers-intercept-errors";
            let raise = "Codeunit \"MT Raise\"::Raise";
            let v = alsem(t.path(), &["prove", "ws", raise, ask, "--no-dependents"]);
            let answer = &v["payload"]["result"]["answer"];
            let right = if form == "every" { "no" } else { "unknown" };
            assert_eq!(answer, right, "{name}, {form}: {v:#}");
        }
    }
}

/// ENG-1243: a table's procedure with exactly the type of the platform's method leaves the argument's
/// type certain, whichever of the two runs. A BigInteger where the platform returns an Integer does not.
///
/// DISCRIMINATION: with `same_result_in_every_build` always `None`, `Integer` is `unknown`; without its
/// comparison of the types, `BigInteger` is certain.
#[test]
fn the_same_type_in_every_build_is_certain() {
    let bell = "codeunit 51386 \"MT Bell\" { procedure Say(X: Integer) var T: Codeunit \"MT Till\"; begin \
                T.Ring(); end; procedure Say(X: BigInteger) begin end; }";
    let user = "codeunit 51385 \"MT Use\" { procedure GoMt() var M: Record \"MT Mark\"; C: Record \"MT \
                Crate\"; B: Codeunit \"MT Bell\"; begin M.Insert(); B.Say(C.Count()); end; }";
    for (ty, right) in [("Integer", "yes"), ("BigInteger", "unknown")] {
        for count in [
            format!("\n#if OLD\n    procedure Count(): {ty} begin end;\n#endif\n"),
            format!(
                "\n#if OLD\n    local procedure Count(): {ty} begin end;\n#else\n    procedure Count(): {ty} begin end;\n#endif\n"
            ),
        ] {
            let got = down_and_up(&[bell, &crate_table(&count), user]);
            assert_eq!(got, [right, right], "{count}");
        }
    }
}

/// ENG-1243: an overload whose parameter list holds an `#if` stays a target: which types it takes
/// depends on the build too.
///
/// DISCRIMINATION: without the test of `params_vary` in `overloads_by_build`, going up says `no`.
#[test]
fn an_overload_with_an_if_in_its_parameters_stays_a_target() {
    let bell = "codeunit 51386 \"MT Bell\" { procedure Say(\n#if OLD\n X: Guid\n#else\n X: Text\n#endif\n) \
                var T: Codeunit \"MT Till\"; begin T.Ring(); end; procedure Say(X: Integer) begin end; }";
    let user = "codeunit 51385 \"MT Use\" { procedure GoMt() var M: Record \"MT Mark\"; C: Record \"MT \
                Crate\"; B: Codeunit \"MT Bell\"; begin M.Insert(); B.Say(C.Count()); end; }";
    for (form, count) in &CRATES[1..] {
        let got = down_and_up(&[bell, &crate_table(count), user]);
        assert_eq!(got, ["unknown", "unknown"], "{form}");
    }
}

/// A table's own `SetRecFilter()` runs where the caller sees it, with and without parentheses, in the
/// table and in its extension. A codeunit doesn't see a `protected` one, and the platform's runs there
/// (measured on BC 28.4).
#[test]
fn a_tables_own_method_runs_where_it_is_seen() {
    for call in ["SetRecFilter()", "Rec.SetRecFilter()", "C.SetRecFilter"] {
        let go = |call: &str| {
            format!(
                "    procedure GoMt()\n    var\n        C: Record \"MT Crate\";\n        M: Record \
                 \"MT Mark\";\n    begin\n        M.Insert();\n        {call};\n    end;\n}}\n"
            )
        };
        let table = "table 51384 \"MT Crate\"\n{\n    fields { field(1; K; Integer) { } }\n    protected \
                     procedure SetRecFilter()\n    var\n        T: Codeunit \"MT Till\";\n    begin\n        \
                     T.Ring();\n    end;\n";
        let alone = format!("{table}}}\n");
        let inside = format!("{table}{}", go(call));
        let extension = format!(
            "tableextension 51385 \"MT Ext\" extends \"MT Crate\"\n{{\n{}",
            go(call)
        );
        let outside = format!("codeunit 51385 \"MT Use\"\n{{\n{}", go("C.SetRecFilter()"));
        assert_eq!(
            down_and_up(&[&inside]),
            ["yes", "yes"],
            "in the table: {call}"
        );
        assert_eq!(
            down_and_up(&[&alone, &extension]),
            ["yes", "yes"],
            "in its extension: {call}"
        );
        assert_eq!(down_and_up(&[&alone, &outside]), ["no", "no"], "outside");
    }
}
