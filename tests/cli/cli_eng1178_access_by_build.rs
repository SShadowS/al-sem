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
/// `C.RecordId()`. Without `overloads_by_build` in
/// `select_overload`, `Show` is a firm `yes` going up; without `sure_type` in
/// `position_provably_incompatible`, `Other(Variant)` is one, down too.
#[test]
fn the_type_of_a_method_that_one_build_hides_or_lacks_is_not_certain() {
    const SURE: [&str; 2] = ["yes", "yes"];
    const OPEN: [&str; 2] = ["unknown", "unknown"];
    const COUNT: &str = "procedure Count(): Text";
    const ID: &str = "procedure RecordId(): Codeunit \"MT Till\"";
    const NONE: [&str; 2] = ["no", "no"];
    // Only `Never(Text)` calls `Ring`, and no build runs it.
    const NEVER: &str = "procedure Count(): Boolean";
    let mut wrong = Vec::new();
    for (head, call, in_extension, sure, open) in [
        (COUNT, "V.Show(C.Count())", false, SURE, OPEN),
        (COUNT, "V.Show(Count())", true, SURE, OPEN),
        (COUNT, "V.Take(C.Count())", false, SURE, SURE),
        (COUNT, "V.Other(C.Count())", false, SURE, OPEN),
        (NEVER, "V.Never(C.Count())", false, NONE, OPEN),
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

/// ENG-1243: a table's `RecordId` that returns what the platform's returns has one type in every build,
/// so what is called on it is known. Only the call of `RecordId` itself is open: which one runs.
///
/// DISCRIMINATION: with `same_result_in_every_build` always `None`, the call of `TableNo` is open too;
/// without its use in `infer_call_result_receiver`, after the bare `RecordId()`.
#[test]
fn a_method_with_the_platforms_type_has_one_type_in_every_build() {
    const ID: &str = "procedure RecordId(): RecordId begin end;";
    for methods in [
        format!("#if OLD\n    local {ID}\n#else\n    {ID}\n#endif"),
        format!("#if OLD\n    {ID}\n#endif"),
    ] {
        let user = "codeunit 51385 \"MT Use\" { procedure GoMt() var C: Record \"MT Crate\"; I: Integer; \
                    begin I := C.RecordId().TableNo(); end; }";
        let bare = "tableextension 51386 \"MT Ext\" extends \"MT Crate\" { procedure GoExt() var I: \
                    Integer; begin I := RecordId().TableNo(); end; }";
        let t = till(&[&crate_table(&format!("\n{methods}\n")), user, bare]);
        for (go, right) in [
            ("Codeunit \"MT Use\"::GoMt", "C.RecordId in GoMt"),
            ("TableExtension \"MT Ext\"::GoExt", "RecordId in GoExt"),
        ] {
            let v = alsem(t.path(), &["prove", "ws", go, "writes-table:MT Hard"]);
            let open = v["payload"]["result"]["blockedBy"].as_array().unwrap();
            let open: Vec<&str> = open.iter().filter_map(|b| b["detail"].as_str()).collect();
            assert_eq!(open, [right], "{methods}");
        }
    }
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

/// ENG-1243: which call counts as one of which the build chooses the overload, seen in `impact`'s
/// `possible`. `Paged`, `Sorted` and `Going` pass on the result of a call whose own type the build
/// decides; in `Alike` it is another argument that leaves the overload open, in every build.
///
/// DISCRIMINATION: `Paged` is not possible without the test of `Condition::SomeBuilds` in
/// `result_varies_by_build`; `Sorted` and `Going` without the two halves of `varies` in
/// `type_call_result_arg_member`; `Alike` is without the test of `differ` in `overloads_by_build`.
#[test]
fn only_a_call_that_the_build_decides_makes_its_caller_a_possible_one() {
    let source = r#"codeunit 51391 "MT Pick"
{
#if OLD
    procedure Sort(X: Text): Text begin end;
#else
    procedure Sort(X: Text): Integer begin end;
#endif
    procedure Sort(X: Integer): Text begin end;
    procedure Gone(X: Text): Text begin end;
#if OLD
    procedure Gone(X: Integer): Integer begin end;
#endif
}
page 51393 "MT Pane"
{
#if OLD
    local procedure Caption(): Integer begin end;
#else
    procedure Caption(): Integer begin end;
#endif
}
codeunit 51385 "MT Use"
{
    var P: Codeunit "MT Pick"; D: DotNet "MtThing"; B: Codeunit "MT Bell";
    procedure Paged() var G: Page "MT Pane"; begin B.Say('', G.Caption()); end;
    procedure Sorted() begin B.Say('', P.Sort(D.Size())); end;
    procedure Going() begin B.Say('', P.Gone(D.Size())); end;
    procedure Alike() var C: Record "MT Crate"; begin B.Say(C.Count(), D.Size()); end;
}
codeunit 51386 "MT Bell"
{
    procedure Say(X: Text; Y: Text) begin end;
    procedure Say(X: Text; Y: Integer) begin end;
}"#;
    let count = "\n#if OLD\n    procedure Count(): Text begin end;\n#endif\n";
    let t = till(&[&crate_table(count), source]);
    for overload in ["Say(Text, Text)", "Say(Text, Integer)"] {
        let routine = format!("Codeunit \"MT Bell\"::{overload}");
        let args = ["impact", "ws", "--routine", &routine, "--detail"];
        let v = alsem(t.path(), &[&args[..], &["--format", "json"]].concat());
        let up = &v.get("payload").unwrap_or(&v)["roots"][0]["up"]["callers"];
        let possible = |name: &str| {
            let first = up["first"].as_array().unwrap();
            let c = first.iter().find(|c| c.to_string().contains(name));
            c.unwrap_or_else(|| panic!("{name}: {up:#}"))["possible"] == true
        };
        let got = ["Paged", "Sorted", "Going", "Alike"].map(possible);
        assert_eq!(got, [true, true, true, false], "{overload}: {up:#}");
    }
}

/// ENG-1243: `query touches` going up names such a caller too, as a possible one: right behind the call
/// and further up, past it and before it.
///
/// DISCRIMINATION: without `possible_callers` in `render_touches_up_solve`, "no transitive callers";
/// with one step of it only, `Outer` or `Ring`'s callers are missing.
#[test]
fn query_touches_names_a_caller_that_only_some_build_has() {
    let user = "codeunit 51385 \"MT Use\" { procedure GoMt() var C: Record \"MT Crate\"; V: Codeunit \
                \"MT Board\"; begin V.Show(C.Count()); end; procedure Outer() begin GoMt(); end; }";
    for (form, count) in CRATES {
        let t = till(&[&crate_table(count), user]);
        for (routine, runs) in [
            ("Codeunit \"MT Board\"::Show(Text)", true),
            ("Codeunit \"MT Board\"::Show(Integer)", false),
            ("Codeunit \"MT Till\"::Ring", true),
        ] {
            let ask = ["query", "touches", "ws", "--table", "MT Hard", "--from"];
            let up = [routine, "--direction", "up", "--callers"];
            let v = alsem(t.path(), &[&ask[..], &up, &["--format", "json"]].concat());
            let v = v.get("payload").unwrap_or(&v);
            // A row names its routine by its key in `routines`.
            let named = |key: &str, name: &str| {
                let rows = v["up"][key].as_array().into_iter().flatten();
                let mut keys = rows.map(|r| r["routine"].as_str().expect("a key"));
                keys.any(|k| v["routines"][k].to_string().contains(name))
            };
            let (certain, possible) = match form {
                "every" => (runs, false),
                _ => (false, true),
            };
            for name in ["GoMt", "Outer"] {
                let got = (named("callers", name), named("possibleCallers", name));
                assert_eq!(got, (certain, possible), "{form}, {routine}, {name}: {v:#}");
            }
        }
    }
}

/// ENG-1243, ENG-1222: a call can be undecided because the build chooses the overload (`Named`), or
/// because the page's record is not known (`Plain`: `Show` may be that record's own). `Both` has one of
/// each to the same procedure. Each caller, and each test behind it, is named once and as possible, and
/// what `Both` wrote is not pending for certain; in the `every` form the call over `this` is certain, and
/// so are `Named` and `Both`.
///
/// DISCRIMINATION: with `is_by_build_call` always `false`, `Named` is not possible.
#[test]
fn a_caller_with_two_undecided_ways_is_named_once_and_never_certain() {
    let page = "page 51386 \"MT Card\" { SourceTable = \"MT Not Here\";\n\
                procedure Plain() var C: Record \"MT Crate\"; begin Show(C.Count()); end;\n\
                procedure Named() var C: Record \"MT Crate\"; begin this.Show(C.Count()); end;\n\
                procedure Both() var C: Record \"MT Crate\"; G: Codeunit \"MT Goal\"; begin \
                Show(C.Count()); this.Show(C.Count()); G.After(); end;\n\
                local procedure Show(T: Text) var L: Codeunit \"MT Till\"; begin L.Ring(); end;\n\
                local procedure Show(N: Integer) begin end; }";
    let tests = "codeunit 51387 \"MT Test\" { Subtype = Test;\n\
                 [Test] procedure RunsPlain() var P: Page \"MT Card\"; begin P.Plain(); end;\n\
                 [Test] procedure RunsNamed() var P: Page \"MT Card\"; begin P.Named(); end;\n\
                 [Test] procedure RunsBoth() var P: Page \"MT Card\"; begin P.Both(); end; }\n\
                 codeunit 51388 \"MT Goal\" { procedure After() begin end; }";
    let show = "Page \"MT Card\"::Show(Text)";
    for (form, count) in CRATES {
        let t = till(&[&crate_table(count), page, tests]);
        let ask = |command: &str, more: &[&str]| {
            let args = [
                &[command, "ws", "--routine", show, "--format", "json"],
                more,
            ];
            let v = alsem(t.path(), &args.concat());
            v.get("payload").unwrap_or(&v).clone()
        };
        let sure = |name: &str| form == "every" && !name.ends_with("Plain");
        let v = ask("tests", &[]);
        let mut found: Vec<(&str, bool)> = (v["runFirst"].as_array().unwrap().iter())
            .map(|r| (r["procedure"].as_str().unwrap(), r["class"] != "possible"))
            .collect();
        found.sort_unstable();
        let right = ["RunsBoth", "RunsNamed", "RunsPlain"].map(|n| (n, sure(n)));
        assert_eq!(found, right, "{form}: {v:#}");
        let v = ask("impact", &["--detail"]);
        let callers = &v["roots"][0]["up"]["callers"];
        let mut found: Vec<(&str, bool)> = (callers["first"].as_array().unwrap().iter())
            .map(|c| {
                let name = c["display"].as_str().unwrap();
                (name.rsplit("::").next().unwrap(), c["possible"] != true)
            })
            .collect();
        found.sort_unstable();
        let right = ["Both", "Named", "Plain"].map(|n| (n, sure(n)));
        assert_eq!(found, right, "{form}: {v:#}");
        assert_eq!(callers["count"], 3, "{form}: {v:#}");
        let c = &ask("digest", &["--tests"])["testCoverage"];
        let covered = c["covered"].as_array().unwrap().len();
        assert_eq!(covered, usize::from(form == "every"), "{form}: {c:#}");
        // Both calls stand before the site, the one over `this` last.
        let up = "callers-have-pending-writes";
        let ask = ["prove", "ws", "Codeunit \"MT Goal\"::After", up];
        let v = alsem(t.path(), &[&ask[..], &["--no-dependents"]].concat());
        let right = if form == "every" { "yes" } else { "unknown" };
        assert_eq!(v["payload"]["result"]["answer"], right, "{form}: {v:#}");
    }
}

/// ENG-1243, ENG-1258: more tests than the answer lists, and most reach the overload only over a call
/// of which the build chooses the target. Each is named or counted as only possible, a cut is said, and
/// the known ones come first.
///
/// DISCRIMINATION, each fails it: `possible_bit` with `has_hub_beside` for `is_possible_call` (the walk's own
/// `debug_assert`); `possible` counted over `shown` for `picked`; `with_index` that drops rows without
/// noting them.
#[test]
fn far_more_tests_than_the_limit_still_say_which_are_only_possible() {
    use crate::mcp_server::{Server, envelope};
    const SURE: usize = 3;
    const MAYBE: usize = 57;
    let mut tests = String::from("codeunit 51387 \"MT Test\" { Subtype = Test;\n");
    for i in 0..SURE {
        tests += &format!(
            "[Test] procedure Sure{i:02}() var B: Codeunit \"MT Board\"; begin B.Show('x'); end;\n"
        );
    }
    for i in 0..MAYBE {
        tests += &format!(
            "[Test] procedure Maybe{i:02}() var B: Codeunit \"MT Board\"; C: Record \"MT Crate\"; \
             begin B.Show(C.Count()); end;\n"
        );
    }
    tests += "}\n";
    let show = "Codeunit \"MT Board\"::Show(Text)";
    for (form, count) in CRATES {
        let t = till(&[&crate_table(count), &tests]);
        let possible = if form == "every" { 0 } else { MAYBE };
        for limit in [None, Some(20)] {
            let what = format!("{form}, limit {limit:?}");
            let mut args = vec!["tests", "ws", "--routine", show, "--format", "json"];
            args.extend(limit.map(|_| "--max-tests=20"));
            let v = alsem(t.path(), &args);
            let v = v.get("payload").unwrap_or(&v);
            let rows = v["runFirst"].as_array().unwrap();
            assert_eq!(rows.len(), limit.unwrap_or(SURE + MAYBE), "{what}");
            for (i, r) in rows.iter().enumerate() {
                let sure = r["procedure"].as_str().unwrap().starts_with("Sure");
                if possible > 0 {
                    assert_eq!(sure, i < SURE, "the known ones first, {what}: {r:#}");
                }
                assert_eq!(
                    r["class"] == "possible",
                    !sure && possible > 0,
                    "{what}: {r:#}"
                );
            }
            let said = v["result"]["selection"]["possible"].as_u64().unwrap_or(0);
            assert_eq!(said, possible as u64, "{what}: {:#}", v["result"]);
        }
        let mut server = Server::ready(&t.path().join("ws"), None);
        let ask = serde_json::json!({"routines": [show], "format": "json"});
        let env = envelope(&server.call(1, "alsem_tests", ask));
        let summary = &env["summary"];
        let listed = summary["selectedTests"].as_array().unwrap();
        let cut = &summary["summaryTruncated"];
        assert!(
            SURE < listed.len() && listed.len() < SURE + MAYBE,
            "precondition, some rows are cut: {summary:#}"
        );
        assert_eq!(cut["rowsListed"], listed.len(), "{form}: {cut:#}");
        assert_eq!(cut["rowsTotal"], SURE + MAYBE, "{form}: {cut:#}");
        assert_eq!(
            summary["possible"].as_u64().unwrap_or(0),
            possible as u64,
            "{form}: {summary:#}"
        );
        for r in listed {
            let maybe = r["procedure"].as_str().unwrap().starts_with("Maybe");
            assert_eq!(
                r["possible"] == true,
                maybe && possible > 0,
                "{form}: {r:#}"
            );
        }
    }
}

/// ENG-1243, ENG-427, ENG-452: what `callers-have-pending-writes` reads below a call before the site.
/// `Late` runs `Fill`, whose write may stand behind a table event that a temporary record leaves, and
/// behind the call of which the build chooses the overload: neither is sure. `Kept` runs `Save`, which
/// commits and then makes that call. `Closed` runs the overload that commits, or the one that doesn't:
/// what is still open is not known. In the `every` form `Fill` and `Save` write for certain.
///
/// Two guards see such a call here, `caller_facts` and `is_unknown_alternative`: either one alone is enough.
/// `a_call_that_the_build_decides_may_write_before_a_checked_run` sees the second by itself.
#[test]
fn a_write_behind_a_call_that_the_build_decides_is_not_pending_for_certain() {
    let code = "codeunit 51386 \"MT Filler\" {\n\
                procedure Fill(var M: Record \"MT Mark\") var C: Record \"MT Crate\"; V: Codeunit \"MT \
                Board\"; begin M.Insert(); V.Show(C.Count()); end;\n\
                procedure Save() var M: Record \"MT Mark\"; C: Record \"MT Crate\"; V: Codeunit \"MT \
                Board\"; begin M.Insert(); Commit(); V.Show(C.Count()); end;\n\
                procedure Close(T: Text) begin Commit(); end;\n\
                procedure Close(N: Integer) begin end;\n\
                [EventSubscriber(ObjectType::Table, Database::\"MT Mark\", 'OnAfterInsertEvent', '', \
                false, false)] local procedure OnMark(var Rec: Record \"MT Mark\") var H: Record \"MT \
                Hard\"; begin if Rec.IsTemporary() then exit; H.Insert(); end; }\n\
                codeunit 51387 \"MT Goal\" { procedure Late() begin end; procedure Kept() begin end; \
                procedure Closed() begin end; }\n\
                codeunit 51388 \"MT User\" {\n\
                procedure Late(var M: Record \"MT Mark\") var F: Codeunit \"MT Filler\"; G: Codeunit \
                \"MT Goal\"; begin F.Fill(M); G.Late(); end;\n\
                procedure Kept() var F: Codeunit \"MT Filler\"; G: Codeunit \"MT Goal\"; begin \
                F.Save(); G.Kept(); end;\n\
                procedure Closed() var F: Codeunit \"MT Filler\"; G: Codeunit \"MT Goal\"; C: Record \
                \"MT Crate\"; M: Record \"MT Mark\"; begin M.Insert(); F.Close(C.Count()); G.Closed(); \
                end; }";
    let mut wrong = Vec::new();
    for (form, count) in CRATES {
        let t = till(&[&crate_table(count), code]);
        for name in ["Late", "Kept", "Closed"] {
            let goal = format!("Codeunit \"MT Goal\"::{name}");
            let up = "callers-have-pending-writes";
            let v = alsem(t.path(), &["prove", "ws", &goal, up, "--no-dependents"]);
            let answer = v["payload"]["result"]["answer"].as_str().unwrap();
            let right = match (form, name) {
                ("every", "Late" | "Kept") => "yes",
                // Two overloads with as many parameters: `committing_calls` doesn't read such a call.
                ("every", _) => continue,
                _ => "unknown",
            };
            if answer != right {
                let blocked = &v["payload"]["result"]["blockedBy"];
                wrong.push(format!(
                    "{form}, {name}: {answer}, right: {right}: {blocked}"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// ENG-1243: `digest --tests` doesn't say "no path" where a test reaches the routine in some build, nor
/// that a test covers it: straight, behind the call, and past an interface with a second implementer.
///
/// DISCRIMINATION: without `possible` in `CoverageGraph::from_snapshot`, the reason is `no-path`; with
/// its overloads among the edges, the routine is covered.
#[test]
fn a_test_that_only_some_build_runs_covers_nothing_for_certain() {
    let bell = "interface \"IMtBell\" { Access = Internal; procedure Say(X: Variant); }\ncodeunit 51386 \
                \"MT Bell\" implements \"IMtBell\" { procedure Say(X: Variant) begin end; procedure \
                Say(X: Integer) begin end; }\ncodeunit 51387 \"MT Chime\" implements \"IMtBell\" { \
                procedure Say(X: Variant) begin end; }";
    let test = "codeunit 51389 \"MT Test\" { Subtype = Test; [Test] procedure Goes() var C: Record \"MT \
                Crate\"; V: Codeunit \"MT Board\"; B: Codeunit \"MT Bell\"; begin V.Show(C.Count()); \
                Past(B); end; local procedure Past(I: Interface \"IMtBell\") var C: Record \"MT Crate\"; \
                begin I.Say(C.Count()); end; }";
    for (form, count) in CRATES {
        let t = till(&[&crate_table(count), bell, test]);
        for (routine, runs) in [
            ("Codeunit \"MT Board\"::Show(Text)", true),
            ("Codeunit \"MT Board\"::Show(Integer)", false),
            ("Codeunit \"MT Till\"::Ring", true),
            ("Codeunit \"MT Bell\"::Say(Variant)", true),
            ("Codeunit \"MT Bell\"::Say(Integer)", false),
        ] {
            let ask = ["digest", "ws", "--routine", routine, "--tests"];
            let v = alsem(t.path(), &[&ask[..], &["--format", "json"]].concat());
            let c = &v["payload"]["testCoverage"];
            let reason = c["uncovered"][0]["reason"].as_str().unwrap_or("covered");
            let right = match (form, runs) {
                ("every", true) => ("covered", "complete"),
                ("every", false) => ("no-path", "complete"),
                _ => ("possible-path", "partial"),
            };
            let status = c["coverage"]["status"].as_str().unwrap();
            assert_eq!((reason, status), right, "{form}, {routine}: {c:#}");
        }
    }
}

/// ENG-1243: d50 names a call of which the build chooses the overload as unknown code before a checked run.
/// The control: one certain overload that writes nothing gives no finding.
///
/// DISCRIMINATION: with `OneOf` not unknown in `is_unknown_alternative`, no form has a finding.
#[test]
fn a_call_that_the_build_decides_may_write_before_a_checked_run() {
    let user = "codeunit 51386 \"MT Runner\" { procedure Go() var C: Record \"MT Crate\"; begin \
                Pick(C.Count()); if Codeunit.Run(Codeunit::\"MT Job\") then; end;\n\
                local procedure Pick(T: Text) begin end; local procedure Pick(N: Integer) begin end; }\n\
                codeunit 51387 \"MT Job\" { trigger OnRun() begin end; }";
    for (form, count) in CRATES {
        let t = till(&[&crate_table(count), user]);
        let which = "d50-checked-run-implicit-commit";
        let v = alsem(
            t.path(),
            &["analyze", "ws", "--detector", which, "--format", "json"],
        );
        let found = v["payload"]["findings"].as_array().unwrap();
        assert_eq!(found.len(), usize::from(form != "every"), "{form}: {v:#}");
        let named = (found.iter()).all(|f| {
            let cause = f["rootCause"].as_str().unwrap();
            cause.contains("unknown code at Pick")
        });
        assert!(named, "{form}: {v:#}");
    }
}

/// ENG-1243: the same where the call stands in a dependency, whose calls a cross-app model does not keep:
/// the test calls the dependency, and the overload it runs raises an event that the workspace handles.
/// Neither handler is ever covered, or without a way, for certain.
///
/// DISCRIMINATION: with the calls that the model keeps in place of `PlatformSites::chosen`, the reason is
/// `dependency-event-subscriber`.
#[test]
fn a_test_that_runs_a_handler_through_a_dependency_in_some_build_only_is_possible() {
    let app = |own: &str| {
        format!(
            r#"{{"id":"e1178000-0000-4000-8000-0000000013cf","name":"MT","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[{own}]}}"#
        )
    };
    let user = "codeunit 51387 \"MT Ear\" { \
                [EventSubscriber(ObjectType::Codeunit, Codeunit::\"MT Post\", 'OnText', '', false, false)] \
                local procedure HearText() var H: Record \"MT Hard\"; begin H.Insert(); end; \
                [EventSubscriber(ObjectType::Codeunit, Codeunit::\"MT Post\", 'OnNumber', '', false, false)] \
                local procedure HearNumber() var H: Record \"MT Hard\"; begin H.Insert(); end; }\n\
                codeunit 51388 \"MT Test\" { Subtype = Test; [Test] procedure Goes() var P: Codeunit \"MT \
                Post\"; begin P.Go(); end; }";
    for (form, count) in CRATES {
        let t = till(&[user]);
        let ws = t.path().join("ws");
        let dep =
            format!(r#"{{"id":"{DEP}","name":"Dep1178","publisher":"probe","version":"1.0.0.0"}}"#);
        std::fs::write(ws.join("app.json"), app(&dep)).unwrap();
        let post = format!(
            "{}\ncodeunit 51386 \"MT Post\" {{ procedure Go() var C: Record \"MT Crate\"; begin \
             Show(C.Count()); end; local procedure Show(T: Text) begin OnText(); end; local procedure \
             Show(N: Integer) begin OnNumber(); end; [IntegrationEvent(false, false)] procedure OnText() \
             begin end; [IntegrationEvent(false, false)] procedure OnNumber() begin end; }}",
            crate_table(count)
        );
        crate::symbol_app::write_source_app(
            &ws.join(".alpackages/probe_Dep1178_1.0.0.0.app"),
            DEP,
            "Dep1178",
            "1.0.0.0",
            "{}",
            &[("src/Post.al", &post)],
            "",
        );
        for (name, runs) in [("HearText", true), ("HearNumber", false)] {
            let routine = format!("Codeunit \"MT Ear\"::{name}");
            let v = alsem(
                t.path(),
                &[
                    "digest",
                    "ws",
                    "--routine",
                    &routine,
                    "--tests",
                    "--format",
                    "json",
                ],
            );
            let c = &v["payload"]["testCoverage"];
            let reason = c["uncovered"][0]["reason"].as_str().unwrap_or("covered");
            let right = match (form, runs) {
                ("every", true) => "covered",
                ("every", false) => "dependency-event-subscriber",
                _ => "possible-path",
            };
            assert_eq!(reason, right, "{form}, {name}: {c:#}");
        }
    }
}

/// ENG-1243: `explain` names both overloads at the caller, and doesn't say that no test reaches one of
/// them. A check after such a call isn't one before the first write: the call may write.
///
/// DISCRIMINATION: without `by_build` in `direct_callees`, the call is missing from `calls:`; without
/// `possibly_reached`, "none reaches it" stands alone; without `possible` in `CrossRules::first_write`,
/// the check of `Checked` is inherited, and without `possible_callers` in `may_write` that of `Deep`.
#[test]
fn explain_names_the_overloads_that_only_some_build_runs() {
    let user = r#"codeunit 51385 "MT Use" { Subtype = Test;
[Test] procedure GoMt() var C: Record "MT Crate"; V: Codeunit "MT Board"; begin V.Show(C.Count()); end;
procedure Checked(K: Integer) var C: Record "MT Crate"; V: Codeunit "MT Board"; M: Record "MT Mark"; begin V.Show(C.Count()); Check(K); M.Insert(); end;
procedure Deep(K: Integer) var M: Record "MT Mark"; begin GoMt(); Check(K); M.Insert(); end;
procedure First(K: Integer) var M: Record "MT Mark"; begin Check(K); M.Insert(); end;
local procedure Check(K: Integer) begin if K = 0 then Error('No key.'); end; }"#;
    for (form, count) in CRATES {
        let t = till(&[&crate_table(count), user]);
        let every = form == "every";
        let text = |routine: &str| {
            let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_alsem"));
            let c = c.args(["explain", "ws", "--routine", routine]);
            let out = c.env("RUST_LOG", "off").current_dir(t.path()).output();
            String::from_utf8(out.unwrap().stdout).unwrap()
        };
        let go = text("Codeunit \"MT Use\"::GoMt");
        let calls = go.lines().find(|l| l.contains("calls: ")).unwrap_or(&go);
        for (name, runs) in [("Show(Text)", true), ("Show(Integer)", false)] {
            assert_eq!(calls.contains(name), runs || !every, "{form}, {name}: {go}");
        }
        assert_eq!(
            calls.contains("(the build decides)"),
            !every,
            "{form}: {go}"
        );
        for (overload, runs) in [("Text", true), ("Integer", false)] {
            let show = text(&format!("Codeunit \"MT Board\"::Show({overload})"));
            let may = show.contains("a call whose overload depends on the build may");
            assert_eq!(may, !every, "{form}, {overload}: {show}");
            let none = show.contains("none reaches it (");
            assert_eq!(none, every && !runs, "{form}, {overload}: {show}");
        }
        for (name, inherited) in [("Checked", false), ("Deep", false), ("First", true)] {
            let routine = format!("Codeunit \"MT Use\"::{name}");
            let ask = ["explain", "ws", "--routine", &routine, "--format", "json"];
            let v = alsem(t.path(), &ask);
            let card = &v.get("payload").unwrap_or(&v)["cards"][0];
            let rules = &card["rules"]["inherited"];
            assert!(rules.is_array(), "{card:#}");
            let got = rules.to_string().contains("No key.");
            assert_eq!(got, inherited, "{form}, {name}: {rules:#}");
        }
    }
}

/// ENG-1243: a `Commit` below such a call isn't trusted where a `CommitBehavior::Ignore` above it may
/// stop it: the write before it may still be open.
///
/// DISCRIMINATION: with `is_by_build_call` left out of `AssumedLink::of`, a `no` with an assumption.
#[test]
fn a_commit_that_some_build_ignores_ends_nothing_for_certain() {
    let user = "codeunit 51385 \"MT Use\" { [CommitBehavior(CommitBehavior::Ignore)] procedure Outer() \
                begin Middle(); end; local procedure Middle() var C: Record \"MT Crate\"; begin \
                Show(C.Count()); end; local procedure Show(T: Text) begin end; local procedure Show(I: \
                Integer) var M: Record \"MT Mark\"; begin M.Insert(); Commit(); Target(); end; local \
                procedure Target() begin end; }";
    for (form, count) in CRATES {
        let t = till(&[&crate_table(count), user]);
        let target = "Codeunit \"MT Use\"::Target";
        let ask = "callers-have-pending-writes";
        let v = alsem(t.path(), &["prove", "ws", target, ask, "--no-dependents"]);
        let r = &v["payload"]["result"];
        let right = if form == "every" { "no" } else { "unknown" };
        assert_eq!(r["answer"], right, "{form}: {r:#}");
        let why = r["blockedBy"].to_string();
        let named = why.contains("a call whose overload depends on the build");
        assert_eq!(named, form != "every", "{form}: {why}");
    }
}

/// ENG-1243: `alsem graph` lists every overload of such a call as one of a closed set, not as a target
/// that can't be listed (`Open`): straight, and past an interface.
///
/// DISCRIMINATION: without the `is_by_build_call` arm in `project`, the confidence is `Open`.
#[test]
fn the_graph_export_lists_the_overloads_as_a_closed_set() {
    let user = "interface \"IMtBell\" { Access = Internal; procedure Say(X: Variant); }\ncodeunit 51386 \
                \"MT Bell\" implements \"IMtBell\" { procedure Say(X: Variant) begin end; procedure Say(X: \
                Integer) begin end; }\ncodeunit 51385 \"MT Use\" { procedure GoMt(I: Interface \
                \"IMtBell\") var C: Record \"MT Crate\"; V: Codeunit \"MT Board\"; begin \
                V.Show(C.Count()); I.Say(C.Count()); end; }";
    let edges = |count: &str| {
        let t = till(&[&crate_table(count), user]);
        let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_alsem"));
        let out = c.args(["graph", "ws"]).current_dir(t.path()).output();
        let text = String::from_utf8(out.unwrap().stdout).unwrap();
        let rows = text.lines().map(|l| serde_json::from_str(l).unwrap());
        let rows: Vec<serde_json::Value> = rows.collect();
        let named = |id: &serde_json::Value, name: &str| {
            let node = rows
                .iter()
                .find(|r| r["t"] == "node" && &r["v"]["id"] == id);
            node.is_some_and(|n| n["v"]["memberName"] == name)
        };
        let of = |r: &&serde_json::Value, to: &str| {
            r["t"] == "edge" && named(&r["v"]["caller"], "GoMt") && named(&r["v"]["callee"], to)
        };
        ["Show", "Say"].map(|to| {
            let found = rows.iter().filter(|r| of(r, to)).map(|r| r["v"].clone());
            found.collect::<Vec<_>>()
        })
    };
    for (form, count) in &CRATES[1..] {
        for of_name in edges(count) {
            assert_eq!(of_name.len(), 2, "{form}: {of_name:#?}");
            for e in of_name {
                assert_eq!(e["confidence"], "OverApprox", "{form}: {e:#}");
                let conditions = e["conditions"].to_string();
                assert!(conditions.contains("someBuilds"), "{form}: {e:#}");
            }
        }
    }
    let [show, _] = edges(CRATES[0].1);
    assert_eq!(
        (show.len(), &show[0]["confidence"]),
        (1, &"Resolved".into())
    );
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
/// DISCRIMINATION: with the steps of `is_by_build_call` left out in `site_guard`, or with a boundary of
/// their own, such a row says `no`; left out in `collecting_openers`, "an action" does.
#[test]
fn who_catches_the_error_of_a_page_is_asked_past_such_a_call_too() {
    let raise = "codeunit 51388 \"MT Raise\" { procedure Raise() var Info: ErrorInfo; begin \
                 Info.Message := 'x'; Info.Collectible(true); Error(Info); end; }\npage 51389 \"MT \
                 Leaf\"";
    let run = "var R: Codeunit \"MT Raise\"; begin R.Raise(); end;";
    let opened = format!("{raise} {{ trigger OnOpenPage() {run} }}");
    let action = format!(
        "{raise} {{ actions {{ area(Processing) {{ action(Act) {{ trigger OnAction() {run} }} }} }} }}"
    );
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
    let collecting = || user(collect, "B.Say(C.Count());");
    for (name, page, bell, user) in [
        ("collect", &opened, bell(""), collecting()),
        ("an action", &action, bell(""), collecting()),
        (
            "try",
            &opened,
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

/// ENG-1243: one interface call with an implementer whose overload is certain beside one whose overload
/// the build chooses, whichever of them comes first: what the second one writes is neither certain nor
/// lost.
///
/// DISCRIMINATION: with `Index`'s known calls holding this one, with `facts.open` not set for it, or
/// without `by_build` in the callers' walk, an answer is firm or names another reason.
#[test]
fn an_interface_call_with_a_certain_and_an_undecided_implementer_stays_open() {
    let till = r#"table 51381 "MT Hard" { fields { field(1; K; Integer) { } } }
table 51383 "MT Mark" { fields { field(1; K; Integer) { } } }
codeunit 51382 "MT Till" {
    procedure Ring() var H: Record "MT Hard"; begin H.Insert(); end;
    procedure Late() var M: Record "MT Mark"; begin M.Insert(); end;
}
interface "IMtBell" { Access = Internal; procedure Say(X: Variant; Skip: Boolean); }"#;
    let user = r#"codeunit 51385 "MT Use" {
    procedure Go(I: Interface "IMtBell"; Skip: Boolean) var M: Record "MT Mark"; C: Record "MT Crate"; T: Codeunit "MT Till"; begin M.Insert(); I.Say(C.Count(), Skip); if not Skip then T.Late(); end;
    procedure Start(I: Interface "IMtBell") begin Go(I, true); end;
}"#;
    for (chime, bell) in [(51386, 51387), (51387, 51386)] {
        let certain = format!(
            "codeunit {chime} \"MT Chime\" implements \"IMtBell\" {{ procedure Say(X: Variant; Skip: \
             Boolean) begin end; }}"
        );
        let undecided = format!(
            "codeunit {bell} \"MT Bell\" implements \"IMtBell\" {{ procedure Say(X: Variant; Skip: \
             Boolean) var T: Codeunit \"MT Till\"; begin T.Ring(); end; procedure Say(X: Integer; var \
             Skip: Boolean) begin Skip := false; end; }}"
        );
        for (form, count) in CRATES {
            let t = tempfile::tempdir().unwrap();
            let src = t.path().join("ws/src");
            std::fs::create_dir_all(&src).unwrap();
            let app = r#"{"id":"e1178000-0000-4000-8000-0000000012c8","name":"MT","publisher":"t","version":"1.0.0.0","runtime":"15.0"}"#;
            std::fs::write(t.path().join("ws/app.json"), app).unwrap();
            let all = [till, &crate_table(count), &certain, &undecided, user].join("\n");
            std::fs::write(src.join("a.al"), all).unwrap();
            let right = if form == "every" { "yes" } else { "unknown" };
            for (routine, question) in [
                ("Codeunit \"MT Use\"::Start", "writes-table:MT Hard"),
                ("Codeunit \"MT Till\"::Ring", "callers-have-pending-writes"),
                ("Codeunit \"MT Till\"::Late", "callers-have-pending-writes"),
            ] {
                let v = alsem(t.path(), &["prove", "ws", routine, question]);
                let answer = &v["payload"]["result"]["answer"];
                assert_eq!(answer, right, "{chime}, {form}, {routine}: {v:#}");
                if right == "unknown" && routine.ends_with("Late") {
                    let why = v["payload"]["result"]["blockedBy"].to_string();
                    assert!(
                        why.contains("a call before the site is not resolved"),
                        "{why}"
                    );
                }
            }
        }
    }
}

/// ENG-1243: a detector that keeps its finding unless a call proves otherwise takes a call of which the
/// build chooses the overload as one that may: here every overload does.
///
/// DISCRIMINATION: each reader of `SiteEdge::ByBuild` brings its own finding when it reads the call as
/// none or as one that may undo: `Again` (the bare call's own record), `Loaded` (`call_site_loads`),
/// `ByWrap` and `ByPass` (`load_summary`), `ByRef` (`rebinds_record_ref`), `Narrowed`
/// (`callee_applies_op_to_by_var_arg`), `ByOpen` (`filter_state`), `Kept` and `Saved` (d39).
#[test]
fn a_call_of_which_the_build_chooses_the_overload_makes_no_finding_certain() {
    let two = |head: &str, body: &str| {
        let of = |t: &str| format!(" procedure {head}X: {t}) begin {body} end;\n");
        of("Text") + &of("Integer")
    };
    let table = [
        two("Refresh(", "Rec.Get('A');"),
        two("Widen(", "Rec.Reset();"),
        two("Keep(", "Rec.Modify();"),
    ];
    let help = [
        two("Load(var O: Record \"MT Order\"; ", "O.Get('A');"),
        two("Save(var O: Record \"MT Order\"; ", "O.Modify();"),
        two(
            "Narrow(var O: Record \"MT Order\"; ",
            "O.SetRange(Open, true);",
        ),
        two("Look(R: RecordRef; ", ""),
    ];
    let source = r#"table 51380 "MT Order" { fields { field(1; K; Code[20]) { } field(2; Open; Boolean) { } field(3; Amount; Decimal) { } } keys { key(PK; K) { } }
TABLE
 procedure Again() var N: Record "MT Order"; C: Record "MT Crate"; begin Rec := N; Refresh(C.Count()); Rec.Modify(); end;
 procedure Wrap() var C: Record "MT Crate"; begin Refresh(C.Count()); end;
}
codeunit 51382 "MT Help" {
HELP
 procedure Pass(var O: Record "MT Order") var C: Record "MT Crate"; begin Load(O, C.Count()); end;
 procedure Fetch(R: RecordRef) var C: Record "MT Crate"; begin Look(R, C.Count()); R.FindFirst(); end;
 procedure Unlock(var O: Record "MT Order") var C: Record "MT Crate"; begin O.SetRange(Open, true); O.Widen(C.Count()); end;
 procedure Price(var O: Record "MT Order") begin O.Validate(Amount, 1); end;
}
codeunit 51385 "MT Use" {
 var H: Codeunit "MT Help";
 procedure Unloaded() var R: RecordRef; begin R.Open(51380); R.Modify(); end;
 procedure Unfiltered() var O: Record "MT Order"; begin O.DeleteAll(); end;
 procedure Unsaved() var O: Record "MT Order"; begin if O.Get('B') then; H.Price(O); end;
 procedure Loaded() var O: Record "MT Order"; C: Record "MT Crate"; begin H.Load(O, C.Count()); O.Amount := 1; O.Modify(); end;
 procedure ByWrap() var O: Record "MT Order"; begin O.Wrap(); O.Amount := 1; O.Modify(); end;
 procedure ByPass() var O: Record "MT Order"; begin H.Pass(O); O.Amount := 1; O.Modify(); end;
 procedure ByRef() var R: RecordRef; begin R.Open(51380); H.Fetch(R); R.Modify(); end;
 procedure Narrowed() var O: Record "MT Order"; C: Record "MT Crate"; begin H.Narrow(O, C.Count()); O.DeleteAll(); end;
 procedure ByOpen() var O: Record "MT Order"; begin H.Unlock(O); O.DeleteAll(); end;
 procedure Kept() var O: Record "MT Order"; C: Record "MT Crate"; begin if O.Get('B') then; H.Price(O); O.Keep(C.Count()); end;
 procedure Saved() var O: Record "MT Order"; C: Record "MT Crate"; begin if O.Get('B') then; H.Price(O); H.Save(O, C.Count()); end;
}"#
    .replace("TABLE", &table.concat())
    .replace("HELP", &help.concat());
    let detectors =
        "d11-modify-without-get,d33-unfiltered-bulk-write,d39-record-left-dirty-across-chain";
    for (form, count) in CRATES {
        let t = tempfile::tempdir().unwrap();
        let ws = t.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let app = r#"{"id":"e1178000-0000-4000-8000-0000000012cb","name":"MT","publisher":"t","version":"1.0.0.0","runtime":"15.0"}"#;
        std::fs::write(ws.join("app.json"), app).unwrap();
        std::fs::write(ws.join("a.al"), [&*source, &crate_table(count)].join("\n")).unwrap();
        let v = alsem(t.path(), &["analyze", "ws", "--detector", detectors]);
        let mut found: Vec<&str> = v["payload"]["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["primaryLocation"]["routineName"].as_str().unwrap())
            .collect();
        found.sort_unstable();
        // The three controls, in which no such call stands.
        assert_eq!(found, ["Unfiltered", "Unloaded", "Unsaved"], "{form}");
    }
}

/// ENG-1243: the event passes its subscriber a temporary record, and an interface call that may run the
/// same procedure a real one. That call has a certain target too, the other implementer's.
///
/// DISCRIMINATION: without `build_chooses` in `UnresolvedCalls::among`, `Handle` writes nothing (`no`).
#[test]
fn a_subscriber_that_an_undecided_interface_call_may_run_gets_a_real_record() {
    let other = r#"table 51381 "MT Doc" { fields { field(1; K; Integer) { } } }
interface "IMtBell" { Access = Internal; procedure Handle(var Rec: Record "MT Doc"; X: Variant); }
codeunit 51386 "MT Chime" implements "IMtBell" { procedure Handle(var Rec: Record "MT Doc"; X: Variant) begin end; }
codeunit 51387 "MT Bell" implements "IMtBell" {
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"MT Pub", 'OnX', '', false, false)]
    procedure Handle(var Rec: Record "MT Doc"; X: Variant) begin Rec.Insert(); end;
    procedure Handle(var Rec: Record "MT Doc"; X: Integer) begin end;
}
codeunit 51388 "MT Pub" {
    [IntegrationEvent(false, false)] local procedure OnX(var Rec: Record "MT Doc"; X: Variant) begin end;
    procedure Raise(X: Variant) var T: Record "MT Doc" temporary; begin OnX(T, X); end;
}
codeunit 51385 "MT Use" { procedure Go(I: Interface "IMtBell") var D: Record "MT Doc"; C: Record "MT Crate"; begin I.Handle(D, C.Count()); end; }"#;
    for (form, count) in CRATES {
        let t = tempfile::tempdir().unwrap();
        let ws = t.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let app = r#"{"id":"e1178000-0000-4000-8000-0000000012ca","name":"MT","publisher":"t","version":"1.0.0.0","runtime":"15.0"}"#;
        std::fs::write(ws.join("app.json"), app).unwrap();
        std::fs::write(ws.join("a.al"), [other, &crate_table(count)].join("\n")).unwrap();
        let ask = |routine: &str| {
            let v = alsem(t.path(), &["prove", "ws", routine, "writes-table:MT Doc"]);
            v["payload"]["result"]["answer"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let handle = ask("Codeunit \"MT Bell\"::Handle(Record \"MT Doc\", Variant)");
        assert_ne!(handle, "no", "{form}");
        assert_eq!(handle == "yes", form == "every", "{form}: {handle}");
        // What the event hands over stays a temporary record.
        assert_eq!(ask("Codeunit \"MT Pub\"::Raise"), "no", "{form}");
    }
}

/// ENG-1243: d1 asks twice whether a call not decided may run a procedure: whether a parameter written
/// `temporary` gets a real record, and whether an obsolete procedure still has a caller.
///
/// DISCRIMINATION: without `build_chooses` in `UnresolvedCalls::among`, the first form has no finding and
/// the second names `Zed`.
#[test]
fn d1_counts_an_undecided_interface_call_as_a_possible_caller() {
    let implementers = |params: &str, attribute: &str, body: &str| {
        format!(
            r#"table 51381 "MT Doc" {{ fields {{ field(1; K; Integer) {{ }} }} }}
interface "IMtBell" {{ Access = Internal; procedure Handle({params}X: Variant); }}
codeunit 51386 "MT Chime" implements "IMtBell" {{ procedure Handle({params}X: Variant) begin end; }}
codeunit 51387 "MT Bell" implements "IMtBell" {{ Access = Internal;
 {attribute} procedure Handle({params}X: Variant) {body}
 procedure Handle({params}X: Integer) begin end;
}}
"#
        )
    };
    let word = implementers(
        r#"var Rec: Record "MT Doc" temporary; "#,
        "",
        "begin if Rec.FindSet() then repeat Rec.Modify(); until Rec.Next() = 0; end;",
    ) + r#"codeunit 51388 "MT Raise" { procedure Raise(X: Variant) var T: Record "MT Doc" temporary; B: Codeunit "MT Bell"; begin B.Handle(T, X); end; }
codeunit 51385 "MT Use" { procedure Go(I: Interface "IMtBell") var D: Record "MT Doc"; C: Record "MT Crate"; begin I.Handle(D, C.Count()); end; }"#;
    let each = r#"var D: Record "MT Doc"; W: Codeunit "MT Work"; begin if D.FindSet() then repeat W.Put(D); until D.Next() = 0; end;"#;
    let old = implementers("", "[Obsolete('x', '1')]", each)
        + &r#"codeunit 51384 "MT Work" { procedure Put(var D: Record "MT Doc") begin D.Modify(); end; }
codeunit 51389 "MT Zed" { procedure Zed() EACH }
codeunit 51385 "MT Use" { procedure Go(I: Interface "IMtBell") var C: Record "MT Crate"; begin I.Handle(C.Count()); end; }"#
            .replace("EACH", each);
    for (form, count) in CRATES {
        for (source, right) in [
            (&word, if form == "every" { "medium" } else { "info" }),
            (&old, "medium"),
        ] {
            let t = tempfile::tempdir().unwrap();
            let ws = t.path().join("ws");
            std::fs::create_dir_all(&ws).unwrap();
            let app = r#"{"id":"e1178000-0000-4000-8000-0000000012cc","name":"MT","publisher":"t","version":"1.0.0.0","runtime":"15.0"}"#;
            std::fs::write(ws.join("app.json"), app).unwrap();
            std::fs::write(ws.join("a.al"), [&**source, &crate_table(count)].join("\n")).unwrap();
            let v = alsem(
                t.path(),
                &["analyze", "ws", "--detector", "d1-db-op-in-loop"],
            );
            let found: Vec<_> = (v["payload"]["findings"].as_array().unwrap().iter())
                .map(|f| (&f["primaryLocation"]["routineName"], &f["severity"]))
                .collect();
            assert_eq!(found.len(), 1, "{form}: {v:#}");
            assert_eq!(found[0].0, "Handle", "{form}: {v:#}");
            assert_eq!(found[0].1, right, "{form}: {v:#}");
        }
    }
}

/// ENG-1243: a write isn't known to be open at a web call or a question to the user when a call in
/// between, one routine below, may run a Commit in some build. The controls: a call that commits in no
/// build leaves the finding.
///
/// The same where the web call stands in a subscriber: the undecided call before the event (`PostFirst`),
/// in the subscriber before the web call (`PostIn`), or on the way back from the write (`PostDeep`).
/// And where no call to it stands between the two, but something that runs it does: a table trigger
/// (`WebTrigger`, `BoxTrigger`, `PostTrigger`), a subscriber of the write's own table event (`WebTable`), one of
/// an own event (`WebAsk`) or of a platform event (`WebRound`), a codeunit's run (`WebRun`), an extension's
/// trigger after the write (`WebAfter`). `WebLate`'s trigger runs after the web call, `WebBefore`'s before the
/// write.
///
/// DISCRIMINATION: without `by_build_between` in `derive_pending_at_sink`, `ByWeb` and `ByBox` are found
/// in the hidden and the missing form; without `by_build_on_the_way`, the three posts are; without its
/// second part `PostDeep` is, without its third `PostIn`. With no place for a record operation's edges
/// (`to_by_build`), the three triggers are found; without `after_too` for table events `WebTable`, for
/// `OnAfter…` triggers `WebAfter`; with it for every trigger `WebBefore` is lost.
#[test]
fn a_commit_that_some_build_runs_below_a_call_leaves_no_open_write_for_certain() {
    let user = r#"codeunit 51386 "MT Sender" {
procedure ByWeb() var M: Record "MT Mark"; H: HttpClient; R: HttpResponseMessage; begin M.Get(1); M.Modify(); Middle(); H.Get('x', R); end;
procedure ByBox() var M: Record "MT Mark"; begin M.Get(1); M.Modify(); Middle(); if Confirm('Go?') then; end;
procedure WebOnly() var M: Record "MT Mark"; H: HttpClient; R: HttpResponseMessage; begin M.Get(1); M.Modify(); Nothing(); H.Get('x', R); end;
procedure BoxOnly() var M: Record "MT Mark"; begin M.Get(1); M.Modify(); Nothing(); if Confirm('Go?') then; end;
procedure Above() begin ByWeb(); ByBox(); end;
procedure PostFirst() var M: Record "MT Mark"; begin M.Get(1); M.Modify(); Middle(); OnPlain(); end;
procedure PostIn() var M: Record "MT Mark"; begin M.Get(1); M.Modify(); OnOther(); end;
procedure PostDeep() begin WriteFirst(); OnPlain(); end;
procedure PostOnly() var M: Record "MT Mark"; begin M.Get(1); M.Modify(); Nothing(); OnPlain(); end;
local procedure WriteFirst() var M: Record "MT Mark"; begin M.Get(1); M.Modify(); Middle(); end;
local procedure Nothing() begin end;
procedure Middle() var C: Record "MT Crate"; begin Note(C.Count()); end;
local procedure Note(T: Text) begin Commit(); end;
local procedure Note(N: Integer) begin end;
[IntegrationEvent(false, false)] procedure OnPlain() begin end;
[IntegrationEvent(false, false)] procedure OnOther() begin end;
[IntegrationEvent(false, false)] procedure OnAsk() begin end;
procedure WebStraight() var M: Record "MT Mark"; C: Record "MT Crate"; H: HttpClient; R: HttpResponseMessage; begin M.Get(1); M.Modify(); Note(C.Count()); H.Get('x', R); end;
procedure WebTrigger() var M: Record "MT Mark"; S: Record "MT Slip"; H: HttpClient; R: HttpResponseMessage; begin M.Get(1); M.Modify(); S.Validate(No, 1); H.Get('x', R); end;
procedure WebLate() var M: Record "MT Mark"; S: Record "MT Slip"; H: HttpClient; R: HttpResponseMessage; begin M.Get(1); M.Modify(); H.Get('x', R); S.Validate(No, 1); end;
procedure WebTable() var S: Record "MT Slip"; H: HttpClient; R: HttpResponseMessage; begin S.Get(1); S.Modify(); H.Get('x', R); end;
procedure WebAsk() var M: Record "MT Mark"; H: HttpClient; R: HttpResponseMessage; begin M.Get(1); M.Modify(); OnAsk(); H.Get('x', R); end;
procedure WebRun() var M: Record "MT Mark"; H: HttpClient; R: HttpResponseMessage; begin M.Get(1); M.Modify(); Codeunit.Run(Codeunit::"MT Runner"); H.Get('x', R); end;
procedure BoxTrigger() var M: Record "MT Mark"; S: Record "MT Slip"; begin M.Get(1); M.Modify(); S.Validate(No, 1); if Confirm('Go?') then; end;
procedure PostTrigger() var M: Record "MT Mark"; S: Record "MT Slip"; begin M.Get(1); M.Modify(); S.Validate(No, 1); OnPlain(); end; }
codeunit 51391 "MT Rounder" { procedure WebRound() var M: Record "MT Mark"; H: HttpClient; R: HttpResponseMessage; begin M.Get(1); M.Modify(); if Round(1.5) > 1 then; H.Get('x', R); end; }
table 51392 "MT Tag" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } trigger OnInsert() var S: Codeunit "MT Sender"; begin S.Middle(); end; }
tableextension 51393 "MT Tag Ext" extends "MT Tag" { trigger OnAfterModify() var S: Codeunit "MT Sender"; begin S.Middle(); end; }
codeunit 51394 "MT Tagger" {
procedure WebAfter() var T: Record "MT Tag"; H: HttpClient; R: HttpResponseMessage; begin T.Get(1); T.Modify(true); H.Get('x', R); end;
procedure WebBefore() var T: Record "MT Tag"; H: HttpClient; R: HttpResponseMessage; begin T.Insert(true); H.Get('x', R); end; }
codeunit 2000000004 "UI Helper Triggers" { [BusinessEvent(false)] procedure GetDefaultRoundingPrecision(var AmountRoundingPrecision: Decimal) begin end; }
table 51388 "MT Slip" { fields { field(1; K; Integer) { } field(2; No; Integer) { trigger OnValidate() var S: Codeunit "MT Sender"; begin S.Middle(); end; } } keys { key(PK; K) { } } }
codeunit 51389 "MT Runner" { trigger OnRun() var S: Codeunit "MT Sender"; begin S.Middle(); end; }
codeunit 51387 "MT Listener" {
[EventSubscriber(ObjectType::Codeunit, Codeunit::"MT Sender", 'OnAsk', '', false, false)] local procedure HearAsk() var S: Codeunit "MT Sender"; begin S.Middle(); end;
[EventSubscriber(ObjectType::Codeunit, Codeunit::"UI Helper Triggers", 'GetDefaultRoundingPrecision', '', false, false)] local procedure HearRound(var AmountRoundingPrecision: Decimal) var S: Codeunit "MT Sender"; begin S.Middle(); end;
[EventSubscriber(ObjectType::Table, Database::"MT Slip", 'OnAfterModifyEvent', '', false, false)] local procedure HearSlip(var Rec: Record "MT Slip") var S: Codeunit "MT Sender"; begin S.Middle(); end;
[EventSubscriber(ObjectType::Codeunit, Codeunit::"MT Sender", 'OnPlain', '', false, false)] local procedure HearPlain() var H: HttpClient; R: HttpResponseMessage; begin H.Get('x', R); end;
[EventSubscriber(ObjectType::Codeunit, Codeunit::"MT Sender", 'OnOther', '', false, false)] local procedure HearOther() var S: Codeunit "MT Sender"; H: HttpClient; R: HttpResponseMessage; begin S.Middle(); H.Get('x', R); end; }"#;
    let found = CRATES.map(|(form, count)| {
        let t = till(&[&crate_table(count), user]);
        let which = "d47-io-unsafe-txn,d49-uncommitted-write-before-ui";
        let v = alsem(
            t.path(),
            &["analyze", "ws", "--detector", which, "--format", "json"],
        );
        let mut found: Vec<String> = (v["payload"]["findings"].as_array().unwrap().iter())
            .filter_map(|f| f["primaryLocation"]["routineName"].as_str())
            .map(String::from)
            .collect();
        found.sort_unstable();
        (form, found.join(" "))
    });
    let open = "BoxOnly PostOnly WebBefore WebLate WebOnly";
    // Older gap, not mended here: a certain commit at the write itself, in an `OnAfter…` trigger or
    // subscriber, isn't seen, so `every` has two findings too many.
    let every = "BoxOnly PostOnly WebAfter WebBefore WebLate WebOnly WebTable";
    let right =
        CRATES.map(|(form, _)| (form, if form == "every" { every } else { open }.to_string()));
    assert_eq!(found, right);
}

/// ENG-1243: `alsem diff` says that a side is covered in part only, where that side may still need the
/// permission, or its subscriber still do the write, in some build. `strict` then leaves the finding
/// out. The control: a write that is really gone states no coverage, and stays under `strict`.
///
/// DISCRIMINATION: with `some_build_has` always false, no finding of `Caller` or the event has a
/// `coverageState`, and `strict` keeps them; always true for a side with any marked call, `Apart` has
/// one too.
#[test]
fn a_diff_states_the_coverage_where_the_build_decides() {
    let side = |count: &str, plain: &str| {
        let user = format!(
            r#"codeunit 51393 "MT Core" {{
procedure Caller() var C: Record "MT Crate"; begin Gone(C.Count()); end;
procedure Gone(T: Text) var M: Record "MT Mark"; begin M.Insert(); end;
procedure Gone(N: Integer) begin end;
procedure Plain() var C: Record "MT Crate"; M: Record "MT Mark"; begin Gone(C.Count()); {plain} end;
procedure Apart() var M: Record "MT Mark"; begin {plain} end; }}
codeunit 51394 "MT Pub" {{ [IntegrationEvent(false, false)] procedure OnShip() begin end; }}
codeunit 51395 "MT Sub" {{ [EventSubscriber(ObjectType::Codeunit, Codeunit::"MT Pub", 'OnShip', '', false, false)] local procedure HandleShip() var O: Codeunit "MT Core"; begin O.Caller(); end; }}"#
        );
        till(&[&crate_table(count), &user])
    };
    let found = |old: &tempfile::TempDir, new: &tempfile::TempDir, policy: &str| {
        let ws = |t: &tempfile::TempDir| t.path().join("ws").to_string_lossy().to_string();
        let args = [&ws(old), &ws(new), "--format", "json", "--coverage-policy"];
        let out = crate::cli_diff_strict::alsem_diff(&[&args[..], &[policy]].concat());
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
        let mut rows: Vec<String> = (v["payload"]["findings"].as_array().unwrap().iter())
            .filter(|f| {
                let kind = f["kind"].as_str().unwrap();
                kind.starts_with("permission-") || kind.starts_with("event-subscriber-induced")
            })
            .map(|f| {
                let (kind, on) = (&f["kind"], &f["subject"]["displayName"]);
                let state = &f["coverageState"];
                format!("{kind} {on} {} {}", state["old"], state["new"]).replace('"', "")
            })
            .collect();
        rows.sort_unstable();
        rows
    };
    let [(_, every), rest @ ..] = CRATES;
    // `Plain` deletes in the old side only: that right is gone in every build, its insert is not.
    let old = side(every, "M.Delete();");
    for (form, count) in rest {
        let new = side(count, "");
        let removed = "permission-target-removed";
        let lost = "event-subscriber-induced-capability-lost OnShip complete partial";
        let rows = found(&old, &new, "loose");
        assert!(rows.iter().any(|r| r == lost), "{form}: {rows:#?}");
        for on in ["Caller", "HandleShip"] {
            let row = format!("{removed} {on} complete partial");
            assert!(rows.contains(&row), "{form}: {rows:#?}");
        }
        let strict = found(&old, &new, "strict");
        assert!(
            !strict.iter().any(|r| r.contains("partial")),
            "{form}: {strict:#?}"
        );
        assert!(!strict.contains(&lost.to_string()), "{form}");
        // No build runs anything below `Apart`: its right is gone, whatever the side's other calls do.
        let row = format!("{removed} Apart null null");
        assert!(strict.contains(&row), "{form}: {strict:#?}");
        // The way back: the old side is the one that may have it already.
        let back = found(&new, &old, "loose");
        let row = "permission-target-added Caller partial complete".to_string();
        assert!(back.contains(&row), "{form}: {back:#?}");
        // The control.
        let gone = found(&side(every, "M.Delete();"), &side(every, ""), "strict");
        let row = "permission-rights-contracted Plain null null".to_string();
        assert!(gone.contains(&row), "{form}: {gone:#?}");
    }
}

/// ENG-1243: a routine doesn't pass a rule for certain, nor break it, when only some build runs the
/// overload that does what the rule forbids: `onUnknown` decides. That holds at any depth above the call
/// (`Above`) and below it (`Deep`). A rule on direct facts, and what `except` allows, don't change, and
/// `Clean`, which has no such call, passes: 5 are unknown, never 6. `Twice` is two such calls away.
///
/// DISCRIMINATION: with `may_match` always false, all 5 pass; without `done_by_build`, all but `FlipDoc`
/// do; without the overload's inherited facts, `FlipDoc` does; without `possible` in `runs_by_build`,
/// `Twice` does. Without the test of `except` in `may_match`, `allowed` counts 5 as unknown.
#[test]
fn a_rule_is_not_passed_where_some_build_runs_what_it_forbids() {
    let user = "codeunit 51386 \"MT Desk\" { procedure Above() begin NoteDoc(); end;\n\
                procedure NoteDoc() var C: Record \"MT Crate\"; begin Put(C.Count()); end;\n\
                procedure FlipDoc() var C: Record \"MT Crate\"; begin Turn(C.Count()); end;\n\
                local procedure Put(T: Text) var M: Record \"MT Mark\"; begin M.Insert(); end;\n\
                local procedure Put(N: Integer) begin end;\n\
                local procedure Turn(T: Text) begin end;\n\
                local procedure Turn(N: Integer) begin Deep(); end;\n\
                procedure Clean() begin Turn('x'); end;\n\
                procedure Twice() var C: Record \"MT Crate\"; begin Far(C.Count()); end;\n\
                local procedure Far(T: Text) begin NoteDoc(); end;\n\
                local procedure Far(N: Integer) begin end;\n\
                local procedure Deep() var M: Record \"MT Mark\"; begin M.Insert(); end; }";
    let rule = |id: &str, facts: &str, more: &str| {
        format!(
            "  - {{ id: {id}, severity: high, facts: {facts}, {more} when: {{ capability.op: insert, \
             capability.resource.table.name: \"MT Mark\" }} }}\n"
        )
    };
    // Without `onUnknown` a rule is closed.
    let policy = [
        "version: 1\nrules:\n".to_string(),
        rule("open", "inherited", "onUnknown: fail-open,"),
        rule(
            "partial",
            "any",
            "onUnknown: fail-open, requireCoverage: partial,",
        ),
        rule("closed", "inherited", "onUnknown: fail-closed,"),
        rule("unset", "inherited", ""),
        rule("whole", "inherited", "requireCoverage: complete,"),
        rule("direct", "direct", ""),
        rule("allowed", "inherited", "except: { capability.via: call },"),
    ]
    .concat();
    for (form, count) in CRATES {
        let t = till(&[&crate_table(count), user]);
        std::fs::write(t.path().join("p.yaml"), &policy).unwrap();
        let ask = [
            "policy", "check", "ws", "--policy", "p.yaml", "--format", "json",
        ];
        let v = alsem(t.path(), &ask);
        let found: Vec<String> = (v["ruleSummaries"].as_array().unwrap().iter())
            .map(|s| {
                let n = |k: &str| s[k].as_u64().unwrap();
                format!(
                    "{}: {} matched, {} unknown, {} not covered, {} reported",
                    s["ruleId"].as_str().unwrap(),
                    n("routinesMatched"),
                    n("routinesSkippedUnknown"),
                    n("routinesSkippedCoverage"),
                    n("findingsEmitted")
                )
            })
            .collect();
        // `Turn(Integer)` calls `Deep` in every build, and `Put(Text)` and `Deep` insert themselves.
        let mut right = match form {
            "every" => [
                "open: 5 matched, 0 unknown, 0 not covered, 5 reported",
                "partial: 7 matched, 0 unknown, 0 not covered, 7 reported",
                "closed: 5 matched, 0 unknown, 0 not covered, 5 reported",
                "unset: 5 matched, 0 unknown, 0 not covered, 5 reported",
                "whole: 5 matched, 0 unknown, 0 not covered, 5 reported",
                "direct: 2 matched, 0 unknown, 0 not covered, 2 reported",
                "allowed: 0 matched, 0 unknown, 0 not covered, 0 reported",
            ],
            _ => [
                "open: 1 matched, 5 unknown, 0 not covered, 1 reported",
                "partial: 3 matched, 5 unknown, 0 not covered, 3 reported",
                "closed: 1 matched, 5 unknown, 0 not covered, 6 reported",
                "unset: 1 matched, 5 unknown, 0 not covered, 6 reported",
                "whole: 1 matched, 0 unknown, 5 not covered, 6 reported",
                "direct: 2 matched, 0 unknown, 0 not covered, 2 reported",
                "allowed: 0 matched, 0 unknown, 0 not covered, 0 reported",
            ],
        };
        // The report is in the order of the rules' names.
        right.sort_unstable();
        assert_eq!(found, right, "{form}");
    }
}

/// ENG-1243: `capability.via` is the first step that the routine itself takes, also where the build
/// chooses the overload that does what the rule forbids. `Go..` calls it, `Run..` runs an object that
/// does, `Ring..` inserts a row whose table event has a subscriber that does, `Add..` inserts a row whose
/// trigger does. The overload inserts by itself (`Own`) or runs an object that does (`Far`). `Both` calls
/// it, and runs an object that leads to another table's insert.
///
/// DISCRIMINATION, in the hidden form: with `via: None` in `may_match`, `AddFar` passes the rule on
/// `implicit-trigger`; without the steps of `cone`, it passes the one that allows `call`; with every step
/// of the routine in `vias`, `Both` doesn't pass that one.
#[test]
fn a_rule_on_the_first_step_sees_the_routines_own_step() {
    let mut code = String::from(
        "codeunit 51386 \"MT Bell\" { trigger OnRun() var M: Record \"MT Mark\"; begin M.Insert(); \
         end; }\n",
    );
    let ways = [
        ("Own", "var M: Record \"MT Mark\"; begin M.Insert(); end;"),
        ("Far", "begin Codeunit.Run(Codeunit::\"MT Bell\"); end;"),
    ];
    for (n, (way, body)) in ways.iter().enumerate() {
        let id = 51390 + 10 * n;
        let call = format!(
            "var C: Record \"MT Crate\"; S: Codeunit \"MT Show {way}\"; begin S.Show(C.Count()); end;"
        );
        code += &format!(
            "codeunit {id} \"MT Show {way}\" {{ procedure Show(T: Text) {body}\n\
             procedure Show(N: Integer) begin end; }}\n\
             codeunit {} \"MT Start {way}\" {{ trigger OnRun() {call} }}\n\
             table {} \"MT Row {way}\" {{ fields {{ field(1; K; Integer) {{ }} }} trigger OnInsert() \
             {call} }}\n\
             codeunit {} \"MT Use {way}\" {{ procedure Go{way}() {call}\n\
             procedure Run{way}() begin Codeunit.Run(Codeunit::\"MT Start {way}\"); end;\n\
             procedure Ring{way}() var S: Record \"MT Slip {way}\"; begin S.Insert(); end;\n\
             procedure Add{way}() var R: Record \"MT Row {way}\"; begin R.Insert(true); end;\n\
             [EventSubscriber(ObjectType::Table, Database::\"MT Slip {way}\", 'OnAfterInsertEvent', '', \
             false, false)] local procedure Hear(var Rec: Record \"MT Slip {way}\") {call} }}\n\
             table {} \"MT Slip {way}\" {{ fields {{ field(1; K; Integer) {{ }} }} }}\n",
            id + 1,
            id + 2,
            id + 3,
            id + 4
        );
    }
    let steps = [
        ("Go", "call"),
        ("Run", "object-run"),
        ("Ring", "event-dispatch"),
        ("Add", "implicit-trigger"),
    ];
    code += "codeunit 51387 \"MT Show Else\" { procedure Show(T: Text) var H: Record \"MT Hard\"; begin \
             H.Insert(); end; procedure Show(N: Integer) begin end; }\n\
             codeunit 51388 \"MT Start Else\" { trigger OnRun() var C: Record \"MT Crate\"; S: Codeunit \
             \"MT Show Else\"; begin S.Show(C.Count()); end; }\n\
             codeunit 51389 \"MT Use Both\" { procedure Both() var C: Record \"MT Crate\"; S: Codeunit \
             \"MT Show Own\"; begin S.Show(C.Count()); Codeunit.Run(Codeunit::\"MT Start Else\"); end; }\n";
    let mut routines = vec![("Both".to_string(), "call")];
    for (start, step) in steps {
        routines.extend(ways.map(|(way, _)| (format!("{start}{way}"), step)));
    }
    // A rule's id -> its text (the rule, and the same as an `except`), and whether it is on the right step.
    let mut rules = std::collections::BTreeMap::new();
    for (name, step) in &routines {
        for (_, via) in steps {
            let id = format!("{}-{via}", name.to_lowercase());
            let on = format!(
                "routine.name: {name}, capability.op: insert, capability.resource.table.name: \
                 \"MT Mark\""
            );
            let text = format!(
                "  - {{ id: {id}, severity: high, facts: inherited, when: {{ {on}, capability.via: \
                 {via} }} }}\n  - {{ id: {id}-not, severity: high, facts: inherited, except: {{ \
                 capability.via: {via} }}, when: {{ {on} }} }}\n"
            );
            rules.insert(id.clone(), (text, *step == via));
        }
    }
    let texts: String = rules.values().map(|(text, _)| text.as_str()).collect();
    for (form, count) in CRATES {
        let t = till(&[&crate_table(count), &code]);
        std::fs::write(
            t.path().join("p.yaml"),
            format!("version: 1\nrules:\n{texts}"),
        )
        .unwrap();
        let ask = [
            "policy", "check", "ws", "--policy", "p.yaml", "--format", "json",
        ];
        let v = alsem(t.path(), &ask);
        let hit = if form == "every" {
            "routinesMatched"
        } else {
            "routinesSkippedUnknown"
        };
        let found = v["ruleSummaries"].as_array().unwrap();
        assert_eq!(found.len(), 2 * rules.len(), "{form}");
        for s in found {
            let id = s["ruleId"].as_str().unwrap();
            let (key, not) = id.strip_suffix("-not").map_or((id, false), |k| (k, true));
            let field = if rules[key].1 != not {
                hit
            } else {
                "routinesPassed"
            };
            assert_eq!(s[field], 1, "{form}, {id}: {s:#}");
        }
    }
}

/// ENG-1243: the same rule, where the call with the undecided overload is in a dependency's code.
///
/// DISCRIMINATION: with the calls taken from the model's kept edges, which hold the workspace's callers
/// only, `GoMt` passes in the hidden and the missing form.
#[test]
fn a_rule_is_not_passed_where_a_dependencys_call_depends_on_the_build() {
    let user = "codeunit 51385 \"MT Use\" { procedure GoMt() var D: Codeunit \"MT Depot\"; begin \
                D.Store(); end; }";
    let depot = "table 51390 \"MT Stock\" { fields { field(1; K; Integer) { } } }\n\
                 codeunit 51391 \"MT Depot\" { procedure Store() var C: Record \"MT Crate\"; begin \
                 Put(C.Count()); end; local procedure Put(T: Text) var S: Record \"MT Stock\"; begin \
                 S.Insert(); end; local procedure Put(N: Integer) begin end; }";
    let policy = "version: 1\nrules:\n  - { id: stock, severity: high, facts: inherited, when: { \
                  capability.op: insert, capability.resource.table.name: \"MT Stock\" } }\n";
    for (form, count) in CRATES {
        let t = till(&[user]);
        let ws = t.path().join("ws");
        std::fs::write(
            ws.join("app.json"),
            format!(
                r#"{{"id":"e1178000-0000-4000-8000-0000000011c8","name":"MT","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[{{"id":"{DEP}","name":"Dep1178","publisher":"probe","version":"1.0.0.0"}}]}}"#
            ),
        )
        .unwrap();
        crate::symbol_app::write_source_app(
            &ws.join(".alpackages/probe_Dep1178_1.0.0.0.app"),
            DEP,
            "Dep1178",
            "1.0.0.0",
            "{}",
            &[
                ("src/Crate.al", &crate_table(count)),
                ("src/Depot.al", depot),
            ],
            "",
        );
        std::fs::write(t.path().join("p.yaml"), policy).unwrap();
        let ask = [
            "policy", "check", "ws", "--policy", "p.yaml", "--format", "json",
        ];
        let v = alsem(t.path(), &ask);
        let s = &v["ruleSummaries"][0];
        let found = [&s["routinesMatched"], &s["routinesSkippedUnknown"]];
        let right = if form == "every" { [1, 0] } else { [0, 1] };
        assert_eq!(found, right, "{form}: {v:#}");
    }
}

/// ENG-1243: what only some build does behind a call is answered `unknown`, or with the gap named, in
/// each way to ask that can give a firm answer: `prove` with its narrower forms, `digest`'s guarantees,
/// the text of `query`, `events contract` and `diff --raises`. `Note…` does it in the `Text` overload,
/// `Flip…` in the `Integer` one.
///
/// DISCRIMINATION: with `overloads_by_build` always `None`, `Note…` is firm in the hidden and the
/// missing form.
#[test]
fn no_way_to_ask_is_firm_about_what_only_some_build_does() {
    const USE: &str = r#"codeunit 51386 "MT Desk" {
procedure NoteMid() var M: Record "MT Mark"; C: Record "MT Crate"; begin
M.Insert();
Note(C.Count());
M.Delete(); end;
procedure FlipMid() var M: Record "MT Mark"; C: Record "MT Crate"; begin
M.Insert();
Flip(C.Count());
M.Delete(); end;
local procedure Note(T: Text) begin Commit(); end;
local procedure Note(N: Integer) begin end;
local procedure Flip(T: Text) begin end;
local procedure Flip(N: Integer) begin Commit(); end;
procedure NoteDoc() var C: Record "MT Crate"; begin Put(C.Count()); end;
procedure FlipDoc() var C: Record "MT Crate"; begin Turn(C.Count()); end;
local procedure Put(T: Text) var H: Record "MT Hard"; begin H.Insert(); Error('boom'); end;
local procedure Put(N: Integer) begin end;
local procedure Turn(T: Text) begin end;
local procedure Turn(N: Integer) var H: Record "MT Hard"; begin H.Insert(); Error('boom'); end;
procedure NoteShip() var C: Record "MT Crate"; begin Ship(C.Count()); end;
procedure FlipShip() var C: Record "MT Crate"; begin Send(C.Count()); end;
local procedure Ship(T: Text) var P: Codeunit "MT Pub"; begin P.OnShip(); end;
local procedure Ship(N: Integer) begin end;
local procedure Send(T: Text) begin end;
local procedure Send(N: Integer) var P: Codeunit "MT Pub"; begin P.OnShip(); end;
procedure PubTwo() var P: Codeunit "MT Pub"; C: Record "MT Crate"; begin P.OnTwo(C.Count()); end; }"#;
    const PUB: &str = r#"codeunit 51387 "MT Pub" {
[IntegrationEvent(false, false)] procedure OnShip() begin end;
[IntegrationEvent(false, false)] procedure OnTwo(T: Text) begin end;
[IntegrationEvent(false, false)] procedure OnTwo(N: Integer) begin end; }"#;
    for (form, count) in CRATES {
        let every = form == "every";
        let t = till(&[&crate_table(count), USE, PUB]);
        let text = |args: &[&str]| {
            let out = command(env!("CARGO_BIN_EXE_alsem"))
                .args(args)
                .current_dir(t.path())
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap()
        };
        for (kind, sure, mid, doc) in [
            ("Note", "yes", "f1.al:3", "f1.al:16"),
            ("Flip", "no", "f1.al:7", "f1.al:19"),
        ] {
            let last = if kind == "Note" { "f1.al:5" } else { "f1.al:9" };
            let asks: [(&str, &[&str]); 6] = [
                ("Mid", &["commit-between", "--after", mid, "--before", last]),
                ("Mid", &["commits-on-success-path"]),
                ("Doc", &["writes-table:51381", "--op", "Insert"]),
                ("Doc", &["throws-error"]),
                ("Doc", &["throws-error", "--match", "boom"]),
                ("Doc", &["throws-error", "--site", doc]),
            ];
            for (what, ask) in asks {
                let routine = format!("Codeunit \"MT Desk\"::{kind}{what}");
                let args = [&["prove", "ws", &routine], ask, &["--format", "json"]].concat();
                let r = &alsem(t.path(), &args)["payload"]["result"];
                let right = if every { sure } else { "unknown" };
                assert_eq!(r["answer"], right, "{form}, {routine} {ask:?}: {r:#}");
            }
            let mid = format!("Codeunit \"MT Desk\"::{kind}Mid");
            let v = alsem(
                t.path(),
                &["digest", "ws", "--routine", &mid, "--format", "json"],
            );
            let entry = &v["payload"]["entries"][0];
            assert!(entry["effects"].is_array(), "{v:#}");
            let sure = entry["effects"].to_string().contains("COMMIT_REACHABLE");
            assert_eq!(sure, every && kind == "Note", "{form}, {mid}: {entry:#}");

            let doc = format!("Codeunit \"MT Desk\"::{kind}Doc");
            let down = text(&[
                "query",
                "touches",
                "ws",
                "--table",
                "MT Hard",
                "--from",
                &doc,
                "--direction",
                "down",
            ]);
            let right = match (every, kind) {
                (true, "Note") => "answer: down: yes",
                (true, _) => "answer: down: no",
                _ => "answer: down: unknown",
            };
            assert!(down.contains(right), "{form}, {doc}: {down}");
            let effects = text(&["query", "effects", "ws", "--routine", &doc]);
            let gap = effects.contains("not searched: calls not resolved");
            assert_eq!(gap, !every, "{form}, {doc}: {effects}");
        }

        let contract = text(&["events", "contract", "ws"]);
        let two = contract.split("::OnTwo").nth(1).expect("OnTwo");
        let right = ["1 call that may raise it", "raised at 1 site"][usize::from(every)];
        assert!(two.contains(right), "{form}: {contract}");

        let old = USE.replace("P.OnShip();", "");
        let old = till(&[&crate_table(CRATES[0].1), &old, PUB]);
        let old = old.path().join("ws").to_string_lossy().into_owned();
        for (entry, sure) in [("NoteShip", "gained"), ("FlipShip", "no change")] {
            let out = text(&["diff", &old, "ws", "--raises", "--entry", entry]);
            let right = if every { sure } else { "may be raised there" };
            let row = out.split("\n\n").next().unwrap();
            assert!(row.contains(right), "{form}, {entry}: {out}");
        }
    }
}

/// ENG-1243: a Commit's transaction isn't known to be without writes when a caller that some build runs
/// may have written before: the span holds only the callers an edge names.
///
/// DISCRIMINATION: without the test of `may_run_by_build` in `span_template`, the hidden and the missing
/// form say `span-has-no-known-writes`.
#[test]
fn a_commit_below_an_undecided_call_is_in_no_transaction_without_writes() {
    let user = "codeunit 51386 \"MT Closer\" { procedure Finish(N: Text) begin Settle(); end; procedure \
                Finish(N: Integer) begin Settle(); end; procedure Settle() begin Commit(); end; }\n\
                codeunit 51385 \"MT Use\" { procedure GoMt() var M: Record \"MT Mark\"; C: Record \"MT \
                Crate\"; L: Codeunit \"MT Closer\"; begin M.Insert(); L.Finish(C.Count()); end; }";
    for (form, count) in CRATES {
        let t = till(&[&crate_table(count), user]);
        let settle = "Codeunit \"MT Closer\"::Settle";
        let v = alsem(
            t.path(),
            &["digest", "ws", "--routine", settle, "--format", "json"],
        );
        let effects = v["payload"]["effects"].as_object().unwrap();
        let found: Vec<&str> = (effects.values())
            .filter_map(|e| e["transactionContext"].as_str())
            .collect();
        let right = match form {
            "every" => "span-has-known-writes",
            _ => "unknown",
        };
        assert_eq!(found, [right], "{form}: {v:#}");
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
    // The `#if` in another parameter than the one whose argument depends on the build.
    let second = "codeunit 51386 \"MT Bell\" { procedure Say(X: Text;\n#if OLD\n N: Integer\n#else\n N: \
                  Text\n#endif\n) var T: Codeunit \"MT Till\"; begin T.Ring(); end; procedure Say(X: \
                  Integer; N: Guid) begin end; procedure Say(X: Integer; N: Text) begin end; }";
    let two = user.replace("C.Count())", "C.Count(), 'x')");
    for (form, count) in &CRATES[1..] {
        for (bell, user) in [(bell, user), (second, two.as_str())] {
            let got = down_and_up(&[bell, &crate_table(count), user]);
            assert_eq!(got, ["unknown", "unknown"], "{form}: {bell}");
        }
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
