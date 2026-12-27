//! ENG-1187: a bare call named like a record's or an object's own platform method, in an object that
//! declares a procedure of the name. The procedure takes it for certain only with exactly its
//! parameters' types (or no arguments); alc ranks every other pair by conversions the engine doesn't
//! model, so the call is undecided. Before, the procedure took it by name and argument count alone.
//!
//! Every own procedure writes `BF Log`, so `yes` is the own one, `no` the platform's, `unknown` a
//! call the engine leaves open.

use crate::cli_eng662_unsure_alone::{alsem, answers, call_targets};

const SOURCE: &str = r#"table 51500 "BF Tab"
{
    fields { field(1; K; Integer) { } field(2; Nm; Text[20]) { } }
    keys { key(PK; K) { } }
    procedure FieldError(A: Integer) var L: Record "BF Log"; begin L.Insert(); end;
    procedure TestField(A: Integer) var L: Record "BF Log"; begin L.Insert(); end;
    procedure Error(A: Dictionary of [Integer, Integer]) var L: Record "BF Log"; begin L.Insert(); end;
    procedure Insert(A: Integer) var L: Record "BF Log"; begin L.Insert(); end;
    procedure TbField() begin FieldError(Nm); end;
    procedure TbTest() begin TestField(Nm); end;
    procedure TbTestOwn() var I: Integer; begin TestField(I); end;
    procedure TbTestBoth() begin TestField(K); end;
    procedure TbInsert() begin Insert(true); end;
    procedure TbBoth() begin FieldError(K); end;
    procedure TbOwn() var I: Integer; begin FieldError(I); end;
    procedure TbOwnError() var D: Dictionary of [Integer, Integer]; begin Error(D); end;
}
table 51501 "BF Log"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    procedure Modify(var A: Boolean) begin end;
    procedure OmExact() var B: Boolean; begin Modify(B); end;
}
table 51502 "BF Plain"
{
    fields { field(1; K; Integer) { } field(2; Nm; Text[20]) { } }
    keys { key(PK; K) { } }
}
tableextension 51503 "BF Ext" extends "BF Plain"
{
    procedure FieldError(A: Integer) var L: Record "BF Log"; begin L.Insert(); end;
    procedure ExField() begin FieldError(Nm); end;
}
page 51504 "BF Page"
{
    SourceTable = "BF Tab";
    procedure TestField(A: Dictionary of [Integer, Integer]) var L: Record "BF Log"; begin L.Insert(); end;
    procedure PgField() begin FieldError(Rec.Nm); end;
    procedure PgTest() begin TestField(Rec.Nm); end;
}
page 51505 "BF OwnPage"
{
    SourceTable = "BF Plain";
    procedure TestField(A: Integer) var L: Record "BF Log"; begin L.Insert(); end;
    procedure Update(A: Dictionary of [Integer, Integer]) var L: Record "BF Log"; begin L.Insert(); end;
    procedure OpTest() begin TestField(Rec.Nm); end;
    procedure OpUpdate() begin Update(false); end;
    procedure OpUntyped() begin Update(not (Rec.K = 1)); end;
}
codeunit 51506 "BF Cu"
{
    procedure LogMessage(A: Text; B: Text) var L: Record "BF Log"; begin L.Insert(); end;
    procedure IsSessionActive(R: Record "BF Tab") var L: Record "BF Log"; begin L.Insert(); end;
    procedure Caption(): Text var L: Record "BF Log"; begin L.Insert(); end;
    procedure GetUrl(): Text var L: Record "BF Log"; begin L.Insert(); end;
    procedure CuLog() var T: Text; begin LogMessage(T, T); end;
    procedure CuUntyped() var T: Text; begin LogMessage(T, T + T); end;
    procedure CuActive() var R: Record "BF Tab"; begin IsSessionActive(R); end;
    procedure CuCaption() begin Caption(); end;
    procedure CuUrl() begin GetUrl(); end;
}
table 51507 "BF RunTab"
{
    fields { field(1; K; Integer) { } field(2; Nm; Text[20]) { } }
    keys { key(PK; K) { } }
    procedure Run() var L: Record "BF Log"; begin L.Insert(); end;
}
page 51508 "BF RunPage"
{
    SourceTable = "BF RunTab";
    procedure SetSelectionFilter(A: Integer) var L: Record "BF Log"; begin L.Insert(); end;
    procedure RpRun() begin Run(); end;
    procedure RpSelection() begin SetSelectionFilter(1); end;
}
pageextension 51509 "BF PageExt" extends "BF RunPage"
{
    procedure Update(A: Dictionary of [Integer, Integer]) var L: Record "BF Log"; begin L.Insert(); end;
    procedure PxUpdate() begin Update(false); end;
}
report 51510 "BF Rep"
{
    dataset { dataitem(D; "BF Plain") { } }
    requestpage
    {
        trigger OnOpenPage() begin Update(false); end;
    }
    procedure SetTableView(A: Integer) var L: Record "BF Log"; begin L.Insert(); end;
    procedure Update(A: Dictionary of [Integer, Integer]) var L: Record "BF Log"; begin L.Insert(); end;
    procedure ReView() var R: Record "BF Plain"; begin SetTableView(R); end;
    procedure ReOwn() begin SetTableView(1); end;
}
query 51511 "BF Qu"
{
    elements { dataitem(D; "BF Plain") { column(K; K) { } } }
    procedure TopNumberOfRows(A: Dictionary of [Integer, Integer]) var L: Record "BF Log"; begin L.Insert(); end;
    procedure QuTop() begin TopNumberOfRows(1); end;
    procedure QuOwn() var D: Dictionary of [Integer, Integer]; begin TopNumberOfRows(D); end;
}
xmlport 51512 "BF Xml"
{
    schema { textelement(Root) { } }
    procedure SetTableView(A: Integer) var L: Record "BF Log"; begin L.Insert(); end;
    procedure XmView() var R: Record "BF Plain"; begin SetTableView(R); end;
    procedure XmOwn() begin SetTableView(1); end;
}
codeunit 51513 "BF Rec"
{
    TableNo = "BF Plain";
    trigger OnRun() begin FieldError(Nm); end;
    procedure FieldError(A: Integer) var L: Record "BF Log"; begin L.Insert(); end;
    procedure InWith() var R: Record "BF Plain"; begin with R do FieldError(Nm); end;
}
"#;

/// Arguments that are nearly the own procedure's type, or whose type hangs on more than one
/// declaration. alc 18.0.41 takes the own one in some and the platform's in others.
const NEARLY: &str = r#"interface "BF I" { procedure Go(); }
codeunit 51520 "BF Impl" implements "BF I" { procedure Go() begin end; }
enum 51521 "BF E" implements "BF I" { value(0; A) { Implementation = "BF I" = "BF Impl"; } }
table 51522 "BF Many"
{
    fields { field(1; K; Integer) { } field(2; Nm; Text[20]) { } field(3; Bo; Boolean) { } field(4; En; Enum "BF E") { } }
    keys { key(PK; K) { } }
    procedure SetView(var A: Text[50]) var L: Record "BF Log"; begin L.Insert(); end;
    procedure FieldError(A: Interface "BF I") var L: Record "BF Log"; begin L.Insert(); end;
    procedure Mark(
#if X
        A: Boolean
#else
        A: Variant
#endif
    ) var L: Record "BF Log"; begin L.Insert(); end;
    procedure MaMark() begin Mark(true); end;
    procedure MaView() var T: Text[30]; begin SetView(T); end;
    procedure MaEnum() begin FieldError(En); end;
}
page 51523 "BF VarText"
{
    procedure Update(var A: Text[50]) var L: Record "BF Log"; begin L.Insert(); end;
    procedure VtOther() var T: Text[30]; begin Update(T); end;
    procedure VtSame() var T: Text[50]; begin Update(T); end;
}
page 51524 "BF VarCode"
{
    procedure Update(var A: Code[20]) var L: Record "BF Log"; begin L.Insert(); end;
    procedure VcOther() var C: Code[10]; begin Update(C); end;
}
page 51525 "BF ValText"
{
    procedure Update(A: Text[50]) var L: Record "BF Log"; begin L.Insert(); end;
    procedure XtOther() var T: Text[30]; begin Update(T); end;
    procedure XtSame() var T: Text[50]; begin Update(T); end;
}
page 51526 "BF VarOption"
{
    procedure Update(var A: Option X,Y,Z) var L: Record "BF Log"; begin L.Insert(); end;
    procedure VoOther() var O: Option X,Y; begin Update(O); end;
}
page 51527 "BF Iface"
{
    procedure Update(A: Interface "BF I") var L: Record "BF Log"; begin L.Insert(); end;
    procedure IfEnum() var E: Enum "BF E"; begin Update(E); end;
    procedure IfVariant() var V: Variant; begin Update(V); end;
    procedure IfSame() var I: Interface "BF I"; begin Update(I); end;
}
page 51528 "BF VarGuid"
{
    SourceTable = "BF Many";
    procedure Update(var A: Guid) var L: Record "BF Log"; begin L.Insert(); end;
    procedure VgSystem() begin Update(Rec.SystemId); end;
    procedure VgSame() var G: Guid; begin Update(G); end;
    procedure VgArm()
    var
#if X
        Bo: Guid;
#endif
        L: Record "BF Log";
    begin
        Update(Bo);
    end;
}
page 51529 "BF Base" { SourceTable = "BF Many"; }
pageextension 51530 "BF TextExt" extends "BF Base"
{
    var Nm: Integer; Bo: Text;
    procedure Update(A: Text) var L: Record "BF Log"; begin L.Insert(); end;
    procedure TeField() begin Update(Nm); end;
    procedure TeHidden() begin Update(Bo); end;
}
page 51531 "BF SysName"
{
    SourceTable = "BF Many";
    var SystemId: Boolean;
    procedure Update(A: Guid) var L: Record "BF Log"; begin L.Insert(); end;
    procedure SnSystem() begin Update(SystemId); end;
}
page 51532 "BF IfParam"
{
    procedure Update(
#if X
        A: Boolean
#else
        A: Variant
#endif
    ) var L: Record "BF Log"; begin L.Insert(); end;
    procedure IpBool() begin Update(false); end;
}
page 51533 "BF Any"
{
    procedure Update(A: Variant) var L: Record "BF Log"; begin L.Insert(); end;
    procedure SetSelectionFilter(A: Variant) var L: Record "BF Log"; begin L.Insert(); end;
    procedure AnBool() begin Update(false); end;
    procedure AnVariant() var V: Variant; begin Update(V); end;
    procedure AnRecord() var R: Record "BF Log"; begin SetSelectionFilter(R); end;
}
report 51534 "BF AnyRep"
{
    dataset { dataitem(D; "BF Log") { } }
    procedure SetTableView(A: Variant) var L: Record "BF Log"; begin L.Insert(); end;
    procedure ArRecord() var R: Record "BF Log"; begin SetTableView(R); end;
}
query 51535 "BF Wide"
{
    elements { dataitem(D; "BF Log") { column(K; K) { } } }
    procedure TopNumberOfRows(A: Decimal) var L: Record "BF Log"; begin L.Insert(); end;
    procedure WiInteger() begin TopNumberOfRows(1); end;
    procedure WiSame() var X: Decimal; begin TopNumberOfRows(X); end;
}
query 51536 "BF VarWide"
{
    elements { dataitem(D; "BF Log") { column(K; K) { } } }
    procedure TopNumberOfRows(var A: Decimal) var L: Record "BF Log"; begin L.Insert(); end;
    procedure VwInteger() var I: Integer; begin TopNumberOfRows(I); end;
}
page 51537 "BF Char"
{
    procedure Caption(A: Char) var L: Record "BF Log"; begin L.Insert(); end;
    procedure ChText() var T: Text; begin Caption(T); end;
}
page 51538 "BF Bool"
{
    SourceTable = "BF Many";
    procedure Update(A: Boolean) var L: Record "BF Log"; begin L.Insert(); end;
    procedure BoCompare() begin Update(Rec.K = 1); end;
    procedure BoField() begin Update(Bo); end;
    procedure BoCall() begin Update(Rec.IsEmpty()); end;
}
page 51539 "BF Field"
{
    SourceTable = "BF RunTab";
    var K: Text;
    procedure FieldError(A: Text) var L: Record "BF Log"; begin L.Insert(); end;
    procedure FiField() begin FieldError(Nm); end;
    procedure FiHidden() begin FieldError(K); end;
}
report 51540 "BF Execute"
{
    dataset { dataitem(D; "BF Log") { } }
    trigger OnPreReport() var L: Record "BF Log"; begin L.Insert(); end;
    procedure Execute(A: Dictionary of [Integer, Integer]) begin end;
    procedure ExText() begin Execute('x'); end;
}
"#;

fn workspace() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e1187000-0000-4000-8000-000000001187","name":"BF","publisher":"t","version":"1.0.0.0","runtime":"15.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("a.al"), SOURCE).unwrap();
    std::fs::write(ws.join("b.al"), NEARLY).unwrap();
    std::fs::write(ws.join("c.al"), NAMES).unwrap();
    std::fs::write(ws.join("d.al"), LOOKALIKES).unwrap();
    std::fs::write(ws.join("e.al"), PLACES).unwrap();
    t
}

/// Names that aren't what they look like, the record's method beside an own procedure, and own
/// procedures of one build.
const NAMES: &str = r#"table 51550 "BF Wide"
{
    fields
    {
        field(1; K; Integer) { }
        field(2; Nm; Text[20]) { }
#if X
        field(3; Vf; Text[50]) { }
#else
        field(3; Vf; Boolean) { }
#endif
    }
    keys { key(PK; K) { } }
    procedure Rt(): Boolean begin end;
}
page 51551 "BF WideBase" { SourceTable = "BF Wide"; }
pageextension 51552 "BF WideExt" extends "BF WideBase"
{
    var Nm: Integer; Rt: Text; Sh: Boolean;
    procedure FieldError(A: Integer) var L: Record "BF Log"; begin L.Insert(); end;
    procedure Update(A: Text) var L: Record "BF Log"; begin L.Insert(); end;
    procedure WeField() begin FieldError(Nm); end;
    procedure WeRoutine() begin Update(Rt); end;
    procedure WeLocal() var Sh: Text; begin Update(Sh); end;
}
page 51553 "BF Two"
{
    SourceTable = "BF Wide";
    var SystemId: Text;
    procedure Update(A: Text) var L: Record "BF Log"; begin L.Insert(); end;
    procedure Update(A: Guid) var L: Record "BF Tab"; begin L.Insert(); end;
    procedure TwSystem() begin Update(SystemId); end;
}
page 51554 "BF Arms"
{
    SourceTable = "BF Wide";
    procedure Update(A: Text[50]) var L: Record "BF Log"; begin L.Insert(); end;
    procedure ArField() begin Update(Vf); end;
    procedure ArParam(
#if X
        A: Text[50]
#else
        A: Boolean
#endif
    ) begin Update(A); end;
}
page 51555 "BF RecPage"
{
    SourceTable = "BF Wide";
    procedure SetView(A: Integer) var L: Record "BF Log"; begin L.Insert(); end;
    procedure Mark(A: Integer) var L: Record "BF Log"; begin L.Insert(); end;
    procedure RpText() var T: Text; begin SetView(T); end;
    procedure RpLength() var T: Text[30]; begin SetView(T); end;
    procedure RpTrue() begin Mark(true); end;
    procedure RpVariant() var V: Variant; begin Mark(V); end;
}
page 51556 "BF Maybe"
{
#if X
    procedure Update(A: Variant) var L: Record "BF Log"; begin L.Insert(); end;
#endif
    procedure MyBool() begin Update(false); end;
}
page 51557 "BF MaybeRec"
{
    SourceTable = "BF Wide";
#if X
    procedure Update(A: Variant) var L: Record "BF Log"; begin L.Insert(); end;
#endif
    procedure MsBool() begin Update(false); end;
}
table 51558 "BF MaybeTab"
{
    fields { field(1; K; Integer) { } field(2; Nm; Text[20]) { } }
    keys { key(PK; K) { } }
#if X
    procedure FieldError(A: Integer) var L: Record "BF Log"; begin L.Insert(); end;
#endif
}
page 51559 "BF MaybePage"
{
    SourceTable = "BF MaybeTab";
    procedure MtField() begin FieldError(Nm); end;
}
"#;

/// Pairs that look exact, and still alc 18.0.41 takes the platform's method.
const LOOKALIKES: &str = r#"page 51560 "BF Caption"
{
    procedure Caption(A: Text) var L: Record "BF Log"; begin L.Insert(); end;
    procedure CaLiteral() begin Caption('x'); end;
    procedure CaMethod() var X: RecordRef; begin Caption(X.Name); end;
    procedure CaVariable() var T: Text; begin Caption(T); end;
}
report 51561 "BF ReqReport"
{
    dataset { dataitem(D; "BF Wide") { } }
    requestpage
    {
        actions { area(Processing) { action(Ac) { trigger OnAction() begin Update(true); end; } } }
        trigger OnClosePage() begin Close(); end;
    }
    procedure Update(A: Boolean) var L: Record "BF Log"; begin L.Insert(); end;
    procedure Close() var L: Record "BF Log"; begin L.Insert(); end;
    procedure RrOutside() begin Update(true); end;
}
xmlport 51562 "BF ReqXml"
{
    schema { textelement(Root) { } }
    requestpage { trigger OnInit() begin Update(false); end; }
    procedure Update(A: Dictionary of [Integer, Integer]) var L: Record "BF Log"; begin L.Insert(); end;
}
page 51563 "BF Global"
{
    SourceTable = "BF Wide";
    var HasFilter: Integer; J: Integer;
    procedure Update(A: Integer) var L: Record "BF Log"; begin L.Insert(); end;
    procedure GlMethod() begin Update(HasFilter); end;
    procedure GlOther() begin Update(J); end;
    procedure GlLocal() var HasFilter: Integer; begin Update(HasFilter); end;
}
table 51564 "BF Option"
{
    fields { field(1; K; Integer) { } field(2; Opt; Option) { OptionMembers = A,B; } }
    keys { key(PK; K) { } }
    procedure FilterGroup(A: Option) var L: Record "BF Log"; begin L.Insert(); end;
    procedure OpField() begin FilterGroup(Opt); end;
}
table 51565 "BF ByRef"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    procedure FilterGroup(var A: Integer) var L: Record "BF Log"; begin L.Insert(); end;
    procedure BrByte() var X: Byte; begin FilterGroup(X); end;
}
"#;

/// Names and places where alc 18.0.41 takes the platform's method although the own one fits.
const PLACES: &str = r#"page 51566 "BF OptCaption"
{
    procedure Caption(A: Option) var L: Record "BF Log"; begin L.Insert(); end;
    procedure OcVariable() var O: Option; begin Caption(O); end;
}
table 51567 "BF ArmLocal"
{
    fields { field(1; K; Integer) { } field(2; Nm; Text[20]) { } }
    keys { key(PK; K) { } }
    procedure FieldError(A: Integer) var L: Record "BF Log"; begin L.Insert(); end;
    procedure AlLocal()
    var
#if X
        Nm: Integer;
#endif
        Dummy: Integer;
    begin
        FieldError(Nm);
    end;
}
report 51569 "BF GlobalPage"
{
    dataset { dataitem(D; "BF Log") { } }
    requestpage { procedure GaPage() begin UseRequestPage(Activate); end; }
    var Activate: Integer; Other: Integer;
    procedure UseRequestPage(A: Integer) var L: Record "BF Log"; begin L.Insert(); end;
}
codeunit 51570 "BF OwnRun"
{
    TableNo = "BF Wide";
    procedure Run(A: Variant) var L: Record "BF Log"; begin L.Insert(); end;
    procedure RuRecord() var R: Record "BF Wide"; begin Run(R); end;
}
codeunit 51571 "BF PlainRun"
{
    procedure Run(A: Guid) var L: Record "BF Log"; begin L.Insert(); end;
    procedure RuPlain() begin Run(CreateGuid()); end;
}
table 51572 "BF ToText"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    procedure ToText(): Text var L: Record "BF Log"; begin L.Insert(); end;
    procedure TtBare() begin Message(ToText()); end;
    procedure TtThis() begin Message(this.ToText()); end;
}
page 51573 "BF Dirty"
{
    SourceTable = "BF Wide";
    procedure IsDirty(): Boolean var L: Record "BF Log"; begin L.Insert(); end;
    procedure IdBare() begin if IsDirty() then; end;
}
report 51574 "BF PageOwn"
{
    dataset { dataitem(D; "BF Log") { } }
    requestpage
    {
        procedure UseRequestPage() var L: Record "BF Log"; begin L.Insert(); end;
    }
    procedure PoReport() var B: Boolean; begin B := UseRequestPage(); end;
}
reportextension 51580 "BF PageOwnExt" extends "BF PageOwn"
{
    procedure PoExtension() var B: Boolean; begin B := UseRequestPage(); end;
}
xmlport 51575 "BF PageVar"
{
    schema { textelement(Root) { } }
    requestpage
    {
        procedure PvPage() begin SetSource(H); end;
        var H: InStream;
    }
    var H: Integer;
    procedure SetSource(A: Integer) var L: Record "BF Log"; begin L.Insert(); end;
    procedure PvOutside() begin SetSource(H); end;
}
table 51576 "BF RecField"
{
    fields { field(1; K; Integer) { } field(2; Rec; Boolean) { } field(3; D; Boolean) { } }
    keys { key(PK; K) { } }
}
page 51577 "BF FieldRec"
{
    SourceTable = "BF RecField";
    procedure Update(A: Record "BF RecField") var L: Record "BF Log"; begin L.Insert(); end;
    procedure RfRec() begin Update(Rec); end;
    procedure RfLocal() var X: Record "BF RecField"; begin Update(X); end;
}
table 51581 "BF ArmRef"
{
    fields { field(1; K; Integer) { } field(2; Nm; Boolean) { } }
    keys { key(PK; K) { } }
    procedure Mark(A: RecordRef) var L: Record "BF Log"; begin L.Insert(); end;
    procedure ArRef()
    var
#if X
        Nm: RecordRef;
#endif
        Dummy: Integer;
    begin
        Mark(Nm);
    end;
}
report 51578 "BF RecItem"
{
    dataset { dataitem(D; "BF RecField") { trigger OnPreDataItem() begin UseRequestPage(D); end; } }
    procedure UseRequestPage(A: Record "BF RecField") var L: Record "BF Log"; begin L.Insert(); end;
}
"#;

fn check(rows: &[(&str, &str)]) {
    let t = workspace();
    let asked: Vec<_> = rows.iter().map(|(from, _)| (*from, "BF Log")).collect();
    let want: Vec<_> = rows.iter().map(|r| r.1).collect();
    assert_eq!(answers(t.path(), &asked), want, "{asked:?}");
}

#[test]
fn an_own_procedure_with_a_platform_methods_name_takes_only_its_own_types() {
    check(&[
        // The argument has another type, in each place the search looks.
        ("TbField", "unknown"),
        ("ExField", "unknown"),
        ("PgField", "unknown"),
        ("OpUpdate", "unknown"),
        ("PxUpdate", "unknown"),
        ("OnRun", "unknown"),
        ("QuTop", "unknown"),
        ("TbTest", "unknown"),
        ("OpTest", "unknown"),
        ("PgTest", "unknown"),
        ("OpUntyped", "unknown"),
        ("TbInsert", "unknown"),
        ("InWith", "unknown"),
        ("OnOpenPage", "unknown"),
        ("ReView", "unknown"),
        ("XmView", "unknown"),
        // Exactly its type: the own one.
        ("ReOwn", "yes"),
        ("QuOwn", "yes"),
        ("XmOwn", "yes"),
        // A variable is no field, which the platform's method asks for.
        ("TbOwn", "yes"),
        ("TbTestOwn", "yes"),
        ("RpRun", "yes"),
        ("RpSelection", "yes"),
        // Named like a global function: always the own one.
        ("TbOwnError", "yes"),
        ("CuLog", "yes"),
        ("CuUntyped", "yes"),
        ("CuActive", "yes"),
        ("CuCaption", "yes"),
        ("CuUrl", "yes"),
    ]);
    // `Insert(true)` is the platform's, which writes the table itself: never a `no`.
    assert_eq!(
        answers(workspace().path(), &[("TbInsert", "BF Tab")]),
        ["unknown"],
        "the record's own table"
    );
}

/// The comment is what alc binds.
#[test]
fn nearly_the_own_procedures_type_is_not_its_type() {
    check(&[
        ("MaView", "unknown"),    // own
        ("MaEnum", "unknown"),    // own
        ("VtOther", "unknown"),   // own
        ("VtSame", "yes"),        // own
        ("VcOther", "unknown"),   // own
        ("XtOther", "unknown"),   // own
        ("XtSame", "yes"),        // own
        ("VoOther", "unknown"),   // own
        ("IfEnum", "unknown"),    // own
        ("IfVariant", "unknown"), // the platform's
        ("IfSame", "yes"),        // own
        ("VgSystem", "unknown"),  // own
        ("VgSame", "yes"),        // own
        ("IpBool", "unknown"),    // own with X, else the platform's
        ("MaMark", "unknown"),    // the same, where a `Mark(Boolean)` hides the platform's
        ("AnBool", "unknown"),    // the platform's
        ("AnVariant", "unknown"), // own
        ("AnRecord", "unknown"),  // the platform's
        ("ArRecord", "unknown"),  // the platform's
        ("WiInteger", "unknown"), // the platform's
        ("WiSame", "yes"),        // own
        ("VwInteger", "unknown"), // the platform's
        ("ChText", "unknown"),    // the platform's
        ("BoCompare", "yes"),     // own
        ("BoCall", "unknown"),    // own: a call's result is not certain
        ("ExText", "unknown"),    // the platform's, which runs `OnPreReport`
    ]);
}

/// A name that a field and a variable share, a system field's name, and a field alone. The
/// comment is what alc binds.
#[test]
fn an_argument_that_may_be_a_field_or_a_variable_has_no_certain_type() {
    check(&[
        ("TeField", "unknown"),  // own: the field
        ("TeHidden", "unknown"), // the platform's: the field
        ("SnSystem", "unknown"), // own: the field
        ("VgArm", "unknown"),    // own with X (the variable), else the platform's (the field)
        ("FiHidden", "unknown"), // the platform's: the field
        ("BoField", "yes"),      // own
        ("FiField", "no"),       // the platform's: the record comes before the page
    ]);
}

/// The comment is what alc binds.
#[test]
fn a_name_the_record_a_build_or_a_local_changes() {
    check(&[
        ("WeField", "unknown"),    // the platform's: the field
        ("WeRoutine", "unknown"),  // the platform's: the table's procedure
        ("WeLocal", "yes"),        // own: the local
        ("TwSystem", "unknown"),   // the other own one: the field
        ("ArField", "unknown"),    // own with X, else the platform's
        ("ArParam", "unknown"),    // the same
        ("RpText", "no"),          // the record's
        ("RpLength", "unknown"),   // the record's
        ("RpTrue", "no"),          // the record's
        ("RpVariant", "unknown"),  // the record's
        ("MyBool", "unknown"),     // the platform's
        ("MsBool", "unknown"),     // the platform's
        ("MtField", "unknown"),    // the platform's
        ("TbTestBoth", "unknown"), // own
    ]);
}

/// The comment is what alc binds.
#[test]
fn a_pair_that_looks_exact_is_not_always_the_own_procedures() {
    check(&[
        ("CaLiteral", "unknown"), // the platform's: a literal is the compiler's `String`
        ("CaMethod", "unknown"),  // the platform's
        ("CaVariable", "yes"),    // own
        ("OnAction", "unknown"),  // the request page's
        ("OnClosePage", "unknown"), // the request page's
        ("OnInit", "unknown"),    // the request page's
        ("RrOutside", "yes"),     // own: the report has no `Update`
        ("GlMethod", "unknown"),  // the platform's: `Rec.HasFilter`, a Boolean
        ("GlOther", "yes"),       // own
        ("GlLocal", "yes"),       // own
        ("OpField", "unknown"),
        ("BrByte", "unknown"), // the platform's
    ]);
}

/// The comment is what alc binds.
#[test]
fn a_platform_method_that_comes_first_leaves_the_call_undecided() {
    check(&[
        ("OcVariable", "unknown"),    // own; an `Option` is never certain
        ("AlLocal", "unknown"),       // own with X (the variable), else the platform's (the field)
        ("OmExact", "unknown"),       // own; a record operation
        ("GaPage", "unknown"),        // the platform's: `Activate` is the page's method
        ("RuRecord", "unknown"),      // the platform's: it runs `OnRun`
        ("RuPlain", "yes"),           // own: without a `TableNo` there is no other
        ("TtBare", "unknown"),        // the platform's: `CurrFieldNo.ToText()`
        ("TtThis", "yes"),            // own
        ("IdBare", "unknown"),        // the platform's, from runtime 18
        ("PoReport", "unknown"),      // the platform's: the own one is seen in the page alone
        ("PoExtension", "unknown"),   // the same
        ("PvPage", "unknown"),        // the platform's: `H` is the page's variable
        ("PvOutside", "yes"),         // own
        ("RfRec", "unknown"),         // the platform's: `Rec` is the field
        ("RfLocal", "yes"),           // own
        ("OnPreDataItem", "unknown"), // the platform's: `D` is the field
        ("ArRef", "unknown"),         // own with X, else the platform's, which takes no `RecordRef`
    ]);
    // Undecided, not both: what a record operation does hangs on its receiver.
    assert_eq!(
        call_targets(workspace().path(), "omexact"),
        [("unresolved".to_string(), "none".to_string())]
    );
}

/// The page's table isn't there: it may have a field of the global's name.
#[test]
fn a_global_beside_a_missing_table_has_no_certain_type() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e1187000-0000-4000-8000-000000001190","name":"NT","publisher":"t","version":"1.0.0.0","runtime":"15.0"}"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("a.al"),
        r#"table 51501 "BF Log" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
page 51579 "BF NoTable"
{
    SourceTable = "BF Missing";
    var G: Integer;
    procedure Update(A: Integer) var L: Record "BF Log"; begin L.Insert(); end;
    procedure NtGlobal() begin Update(G); end;
}
"#,
    )
    .unwrap();
    assert_eq!(answers(t.path(), &[("NtGlobal", "BF Log")]), ["unknown"]);
}

/// The table is another app's, loaded below the version required: the field may have another type.
#[test]
fn a_field_of_an_app_loaded_too_old_has_no_certain_type() {
    let app = |id: &str, name: &str, deps: &str| {
        format!(
            r#"{{"id":"11870000-0000-4000-8000-00000000{id}","name":"{name}","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[{deps}]}}"#
        )
    };
    for (required, want) in [("1.0.0.0", "yes"), ("2.0.0.0", "unknown")] {
        let t = tempfile::tempdir().unwrap();
        let (ws, far) = (t.path().join("ws"), t.path().join("far"));
        for d in [&ws, &far] {
            std::fs::create_dir_all(d).unwrap();
        }
        let dep = format!(
            r#"{{"id":"11870000-0000-4000-8000-000000001188","name":"Far","publisher":"t","version":"{required}"}}"#
        );
        std::fs::write(far.join("app.json"), app("1188", "Far", "")).unwrap();
        std::fs::write(ws.join("app.json"), app("1189", "Near", &dep)).unwrap();
        std::fs::write(
            ws.join("al-sem.dependencies.json"),
            serde_json::json!({ "sources": [far.to_str().unwrap()] }).to_string(),
        )
        .unwrap();
        std::fs::write(
            far.join("a.al"),
            r#"table 51600 "BF Far"
{
    fields { field(1; K; Integer) { } field(2; Nm; Text[20]) { } }
    keys { key(PK; K) { } }
}
table 51601 "BF Log" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
"#,
        )
        .unwrap();
        std::fs::write(
            ws.join("a.al"),
            r#"page 51603 "BF FarPage"
{
    SourceTable = "BF Far";
    procedure Caption(A: Text[20]) var L: Record "BF Log"; begin L.Insert(); end;
    procedure FpBare() begin Caption(Nm); end;
    procedure FpLocal() var T: Text[20]; begin Caption(T); end;
}
"#,
        )
        .unwrap();
        let got = answers(t.path(), &[("FpBare", "BF Log"), ("FpLocal", "BF Log")]);
        assert_eq!(got, [want, "yes"], "{required}");
    }
}

/// `FieldError(K)` beside an own `FieldError(A: Integer)`: a field and a value fit both, so the
/// call is no sure error.
#[test]
fn a_bare_call_both_can_take_is_no_sure_error() {
    let t = workspace();
    let inv = alsem(
        t.path(),
        &["fingerprint", "ws", "--inventory-only", "--format", "json"],
    );
    let id = inv["payload"]["routineInventory"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["routineName"] == "TbBoth")
        .and_then(|r| r["stableRoutineId"].as_str())
        .expect("TbBoth is in the inventory");
    let got = alsem(
        t.path(),
        &["prove", "ws", id, "throws-error", "--deterministic"],
    );
    assert_eq!(got["payload"]["result"]["answer"], "unknown", "{got:#}");
}
