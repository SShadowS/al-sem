//! ENG-345: a platform call that raises an error by the value it is given. A value written in code
//! raises none but by a coding mistake (`no`); any other may (`unknown`, never `yes`: what checks
//! or settles it can stand anywhere).
//!
//! Measured on BC 28.4 (Linux): `RecordRef.Open` of a number no table has raises an error.
//! Each routine below does nothing else that can raise one.

use serde_json::Value;
use std::process::Command;

const SOURCE: &str = r#"table 50900 "CR Row"
{
    fields { field(1; K; Integer) { } field(2; "Table No."; Integer) { } field(3; Address; Text[100]) { } }
    keys { key(PK; K) { } }
    procedure OwnField()
    var
        Any: RecordRef;
    begin
        Any.Open("Table No.");
    end;
    procedure OwnFieldTested()
    var
        R: RecordRef;
    begin
        if "Table No." = Database::"CR Row" then
            R.Open("Table No.");
    end;
    procedure HiddenByLocal()
    var
        R: RecordRef;
        "Table No.": Integer;
    begin
        R.Open("Table No.");
    end;
    procedure HiddenByReturn() "Table No.": Integer
    var
        R: RecordRef;
    begin
        R.Open("Table No.");
    end;
}
codeunit 50901 "CR Open"
{
    procedure Fixed()
    var
        R: RecordRef;
    begin
        R.Open(Database::"CR Row");
    end;
    procedure FixedNumber()
    var
        R: RecordRef;
    begin
        R.Open(50900);
    end;
    procedure FromField(Row: Record "CR Row")
    var
        R: RecordRef;
    begin
        R.Open(Row."Table No.");
    end;
    procedure FromFieldFiltered(Row: Record "CR Row")
    var
        R: RecordRef;
    begin
        Row.SetRange("Table No.", Database::"CR Row");
        if Row.FindFirst() then
            R.Open(Row."Table No.");
    end;
    procedure FromFieldCase(Row: Record "CR Row")
    var
        R: RecordRef;
    begin
        case Row."Table No." of
            Database::"CR Row":
                R.Open(Row."Table No.");
        end;
    end;
    procedure ByFixedCallers()
    begin
        OpenFixed(Database::"CR Row");
        OpenFixed(50900);
    end;
    local procedure OpenFixed(No: Integer)
    var
        R: RecordRef;
    begin
        R.Open(No);
    end;
    procedure ByFieldCaller(Row: Record "CR Row")
    begin
        OpenOfField(Row."Table No.");
    end;
    local procedure OpenOfField(No: Integer)
    var
        R: RecordRef;
    begin
        R.Open(No);
    end;
    procedure ByChangingCallee()
    begin
        OpenChanged(Database::"CR Row");
    end;
    local procedure OpenChanged(No: Integer)
    var
        R: RecordRef;
    begin
        No += 1;
        R.Open(No);
    end;
    procedure ByMixedCallers(Row: Record "CR Row")
    begin
        OpenMixed(Database::"CR Row");
        OpenMixed(Row."Table No.");
    end;
    local procedure OpenMixed(No: Integer)
    var
        R: RecordRef;
    begin
        R.Open(No);
    end;
    procedure OpenPublic(No: Integer)
    var
        R: RecordRef;
    begin
        R.Open(No);
    end;
    procedure ByTwoSteps()
    begin
        StepOne(Database::"CR Row");
    end;
    local procedure StepOne(No: Integer)
    begin
        StepTwo(No);
    end;
    local procedure StepTwo(No: Integer)
    var
        R: RecordRef;
    begin
        R.Open(No);
    end;
    procedure ByTwoStepsOfField(Row: Record "CR Row")
    begin
        FieldStepOne(Row."Table No.");
    end;
    local procedure FieldStepOne(No: Integer)
    begin
        FieldStepTwo(No);
    end;
    local procedure FieldStepTwo(No: Integer)
    var
        R: RecordRef;
    begin
        R.Open(No);
    end;
    procedure ByRecursion()
    begin
        OpenAgain(Database::"CR Row", true);
    end;
    local procedure OpenAgain(No: Integer; Again: Boolean)
    var
        R: RecordRef;
    begin
        R.Open(No);
        if Again then
            OpenAgain(No, false);
    end;
    local procedure OnlyItself(No: Integer)
    var
        R: RecordRef;
    begin
        R.Open(No);
        OnlyItself(No);
    end;
    local procedure NoCaller(No: Integer)
    var
        R: RecordRef;
    begin
        R.Open(No);
    end;
    procedure ByVar()
    var
        No: Integer;
    begin
        OpenVar(No);
    end;
    local procedure OpenVar(var No: Integer)
    var
        R: RecordRef;
    begin
        R.Open(No);
    end;
    procedure ByGivenAway()
    begin
        OpenGivenAway(Database::"CR Row");
    end;
    local procedure OpenGivenAway(No: Integer)
    var
        R: RecordRef;
    begin
        Raise(No);
        R.Open(No);
    end;
    local procedure Raise(var No: Integer)
    begin
        No += 1;
    end;
    procedure ByFixedCallersToo(Row: Record "CR Row")
    begin
        OpenShared(Database::"CR Row");
        OpenInWith(50900, Row);
        OpenInLoop(50900);
        OpenNamed(50900);
        OpenNamed(50900, 1, 2);
    end;
    procedure OpenShared(No: Integer)
    var
        R: RecordRef;
    begin
        R.Open(No);
    end;
    procedure FixedInWith(Row: Record "CR Row")
    var
        R: RecordRef;
    begin
        with Row do
            R.Open(50900);
    end;
    local procedure OpenInWith(K: Integer; Row: Record "CR Row")
    var
        R: RecordRef;
    begin
        with Row do
            R.Open(K);
    end;
    local procedure OpenInLoop(No: Integer)
    var
        R: RecordRef;
    begin
        for No := 1 to 3 do
            R.Open(No);
    end;
    local procedure OpenNamed(No: Integer)
    var
        R: RecordRef;
    begin
        R.Open(No);
    end;
    procedure ByBuild()
    begin
        OpenByBuild(Database::"CR Row");
#if CLEAN
        OpenByBuild(50900);
#endif
    end;
    local procedure OpenByBuild(No: Integer)
    var
        R: RecordRef;
    begin
        R.Open(No);
    end;
    procedure Raiser()
    begin
        OnNumber(1);
        OnNumberSub(Database::"CR Row");
    end;
    [IntegrationEvent(false, false)]
    local procedure OnNumber(No: Integer)
    begin
    end;
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"CR Open", OnNumber, '', false, false)]
    local procedure OnNumberSub(No: Integer)
    var
        R: RecordRef;
    begin
        R.Open(No);
    end;
}
page 50902 "CR Page"
{
    SourceTable = "CR Row";
    layout
    {
        area(Content)
        {
            field(Rows; RowsOf(Rec."Table No.")) { }
        }
    }
    trigger OnOpenPage()
    begin
        RowsOf(Database::"CR Row");
    end;
    local procedure RowsOf(No: Integer): Integer
    var
        R: RecordRef;
    begin
        R.Open(No);
        exit(1);
    end;
}
"#;

/// A value another place checks or settles: the shapes two reviews of a firm `yes` found.
const FAR: &str = r#"table 50930 "CR Far"
{
    fields { field(1; K; Integer) { } field(2; "Open No."; Integer) { } field(3; Given; Integer) { } field(4; Company; Text[30]) { } }
    keys { key(PK; K) { } }
    procedure Fill()
    begin
        Rec.Given := 18;
    end;
}
page 50934 "CR Filtered"
{
    SourceTable = "CR Far";
    trigger OnOpenPage()
    begin
        Rec.SetRange("Open No.", 18);
    end;
    procedure OpenOne()
    var
        R: RecordRef;
    begin
        R.Open(Rec."Open No.");
    end;
}
codeunit 50935 "CR Run"
{
    TableNo = "CR Far";
    trigger OnRun()
    var
        R: RecordRef;
    begin
        R.Open(Rec."Open No.");
    end;
}
codeunit 50931 "CR Reader"
{
    procedure Copied()
    var
        Row: Record "CR Far";
    begin
        Row."Open No." := 18;
        OpenCopy(Row);
    end;
    local procedure OpenCopy(Row: Record "CR Far")
    var
        Row2: Record "CR Far";
        R: RecordRef;
    begin
        Row2 := Row;
        R.Open(Row2."Open No.");
    end;
    procedure Runs()
    var
        Row: Record "CR Far";
    begin
        FillIt(Row);
        Codeunit.Run(Codeunit::"CR Run", Row);
    end;
    procedure AskedInHelper(S: Text)
    var
        J: JsonObject;
        T: JsonToken;
    begin
        if not J.ReadFrom(S) then
            exit;
        if not HasKeys(J) then
            exit;
        J.Get('k', T);
    end;
    local procedure HasKeys(J: JsonObject): Boolean
    begin
        exit(J.Contains('k'));
    end;
    procedure InCompany(Row: Record "CR Far")
    var
        R: RecordRef;
    begin
        R.Open(18, false, Row.Company);
    end;
    procedure InThisCompany()
    var
        R: RecordRef;
    begin
        R.Open(18, false, CompanyName());
    end;
    procedure ByKey(Row: Record "CR Far")
    var
        R: RecordRef;
    begin
        if Row.Get(18) then
            R.Open(Row.K);
    end;
    procedure Filled(Row: Record "CR Far")
    var
        R: RecordRef;
    begin
        FillIt(Row);
        R.Open(Row."Open No.");
    end;
    local procedure FillIt(var Row: Record "CR Far")
    begin
        Row.Next();
    end;
    procedure FilledByMethod()
    var
        Row: Record "CR Far";
        R: RecordRef;
    begin
        Row.Fill();
        R.Open(Row.Given);
    end;
    procedure Tested(Row: Record "CR Far")
    begin
        OpenTested(Row."Open No.");
    end;
    local procedure OpenTested(No: Integer)
    var
        R: RecordRef;
    begin
        if No <> Database::"CR Far" then
            exit;
        R.Open(No);
    end;
    procedure OfRow(Row: Record "CR Far")
    var
        R: RecordRef;
    begin
        R.Open(Row.Given);
    end;
    procedure HandsOn(Row: Record "CR Far")
    begin
        OfRow(Row);
    end;
}
codeunit 50932 "CR Setter"
{
    procedure Sets()
    var
        Row: Record "CR Far";
        Reader: Codeunit "CR Reader";
    begin
        Row.Given := 18;
        Reader.HandsOn(Row);
    end;
}
"#;

/// What another place may settle or check: a routine the record is given to, a procedure of its
/// table, a caller, a `Get` by that key field, a filter in another trigger, a copy, a test in the
/// procedure the value is passed to or in a helper. The current company's name is a fixed one.
#[test]
fn a_value_another_place_may_settle_is_unknown() {
    let rows = [
        "ByKey",
        "Filled",
        "FilledByMethod",
        "Tested",
        "OfRow",
        "HandsOn",
        "Copied",
        "OpenCopy",
        "Runs",
        "AskedInHelper",
        "InCompany",
    ]
    .map(|r| format!("CR Reader::{r}"));
    all_answer("unknown", rows);
    all_answer("unknown", ["CR Setter::Sets", "CR Filtered::OpenOne"]);
    all_answer("no", ["CR Reader::InThisCompany"]);
}

/// Each routine of `rows` answers `answer`; every one that does not is named.
fn all_answer<S: AsRef<str>>(answer: &str, rows: impl IntoIterator<Item = S>) {
    let wrong: Vec<String> = rows
        .into_iter()
        .map(|r| (result_of(r.as_ref()), r))
        .filter(|(got, _)| got["answer"] != answer)
        .map(|(got, r)| format!("{}: {} {}", r.as_ref(), got["answer"], got["blockedBy"]))
        .collect();
    assert!(wrong.is_empty(), "not `{answer}`: {wrong:#?}");
}

/// One routine per call: `("name", "local variables", "statement")`.
type Call = (&'static str, &'static str, &'static str);

/// No value in the code decides it: the network, a method that is there to raise.
const ON_DATA: &[Call] = &[
    ("TestField", "R: RecordRef; F: FieldRef", "F.TestField()"),
    ("FieldError", "R: RecordRef; F: FieldRef", "F.FieldError()"),
    (
        "HttpGet",
        "C: HttpClient; A: HttpResponseMessage",
        "C.Get('https://a.example', A)",
    ),
    (
        "HttpPut",
        "C: HttpClient; B: HttpContent; A: HttpResponseMessage",
        "C.Put('https://a.example', B, A)",
    ),
    (
        "HttpPatch",
        "C: HttpClient; B: HttpContent; A: HttpResponseMessage",
        "C.Patch('https://a.example', B, A)",
    ),
    (
        "HttpDelete",
        "C: HttpClient; A: HttpResponseMessage",
        "C.Delete('https://a.example', A)",
    ),
];

/// It depends on a value or on what the receiver holds.
const NOT_FOLLOWED: &[Call] = &[
    (
        "JsonSelect",
        "J: JsonObject; T: JsonToken; S: Text",
        "if J.ReadFrom(S) then J.SelectToken('k', T)",
    ),
    // A text the code builds, a value it checked just before, a second name for the same object.
    (
        "JsonOfBuiltText",
        "J: JsonObject; T: JsonToken; N: Integer",
        "if J.ReadFrom(StrSubstNo('{\"k\":%1}', N)) then J.Get('k', T)",
    ),
    (
        "JsonReplaceChecked",
        "J: JsonObject; T: JsonToken; S: Text",
        "if J.ReadFrom(S) then if J.Get('k', T) then J.Replace('k', 1)",
    ),
    (
        "JsonAlias",
        "J, J2: JsonObject; T: JsonToken; S: Text",
        "if J.ReadFrom(S) then begin J2 := J; J2.Add('k', 1); J.Get('k', T); end",
    ),
    (
        "XmlOfFixedText",
        "D: XmlDocument; N: XmlNode",
        "if XmlDocument.ReadFrom('<a><k/></a>', D) then D.SelectSingleNode('//k', N)",
    ),
    ("StorageGet", "T: Text", "IsolatedStorage.Get('k', T)"),
    (
        "XmlStatic",
        "D: XmlDocument; T: Text",
        "XmlDocument.ReadFrom(T, D)",
    ),
    (
        "FieldOfField",
        "R: RecordRef; F: FieldRef; Row: Record \"CR Row\"",
        "F := R.Field(Row.\"Table No.\")",
    ),
    (
        "AddressOfField",
        "C: HttpClient; Row: Record \"CR Row\"",
        "C.SetBaseAddress(Row.Address)",
    ),
    (
        "HeaderValueOfField",
        "H: HttpHeaders; Row: Record \"CR Row\"",
        "H.Add('x-name', Row.Address)",
    ),
    (
        "ListGet",
        "L: List of [Text]; T: Text; I: Integer",
        "T := L.Get(I)",
    ),
    (
        "DictionaryAdd",
        "D: Dictionary of [Text, Text]; T: Text",
        "D.Add(T, T)",
    ),
    (
        "AsInteger",
        "V: JsonValue; I: Integer",
        "I := V.AsInteger()",
    ),
    ("Validate", "F: FieldRef; T: Text", "F.Validate(T)"),
    (
        "FieldOfVariable",
        "R: RecordRef; F: FieldRef; I: Integer",
        "F := R.Field(I)",
    ),
    // A fixed name does not settle the value.
    (
        "HeaderValue",
        "H: HttpHeaders; T: Text",
        "H.Add('x-name', T)",
    ),
    ("GetRoot", "D: XmlDocument; E: XmlElement", "D.GetRoot(E)"),
    (
        "Sequence",
        "T: Text; I: BigInteger",
        "I := NumberSequence.Next(T)",
    ),
    // Asked first: the call may be the checked one.
    (
        "JsonAsked",
        "J: JsonObject; T: JsonToken; S: Text",
        "if J.ReadFrom(S) then if J.Contains('k') then J.Get('k', T)",
    ),
    (
        "JsonKeys",
        "J: JsonObject; T: JsonToken; K, S: Text",
        "if J.ReadFrom(S) then foreach K in J.Keys() do J.Get(K, T)",
    ),
    (
        "JsonPut",
        "J: JsonObject; T: JsonToken; S: Text",
        "if J.ReadFrom(S) then begin J.Add('k', 1); J.Get('k', T); end",
    ),
    // The default covers a missing key, not a value of another type.
    (
        "JsonTypedDefault",
        "J: JsonObject; I: Integer",
        "I := J.GetInteger('k', true)",
    ),
    // What the receiver holds decides, also for a key or an index written in code.
    (
        "JsonAddFixed",
        "J: JsonObject; S: Text",
        "if J.ReadFrom(S) then J.Add('k', 1)",
    ),
    (
        "KeyAddFixed",
        "D: Dictionary of [Text, Text]",
        "D.Add('k', 'x')",
    ),
    (
        "FieldFixed",
        "R: RecordRef; F: FieldRef",
        "F := R.Field(50)",
    ),
    (
        "FieldIndexFixed",
        "R: RecordRef; F: FieldRef",
        "F := R.FieldIndex(2)",
    ),
    (
        "KeyIndexFixed",
        "R: RecordRef; K: KeyRef",
        "K := R.KeyIndex(2)",
    ),
    (
        "KeyFieldFixed",
        "K: KeyRef; F: FieldRef",
        "F := K.FieldIndex(2)",
    ),
    ("ListFixed", "L: List of [Text]; T: Text", "T := L.Get(1)"),
    ("ArrayFixed", "A: JsonArray; T: JsonToken", "A.Get(0, T)"),
    (
        "KeyFixed",
        "D: Dictionary of [Text, Text]; T: Text",
        "T := D.Get('k')",
    ),
    ("ListInsert", "L: List of [Text]", "L.Insert(3, 'x')"),
    ("ArrayInsert", "A: JsonArray", "A.Insert(3, 'x')"),
    // A bad name raises: empty, with a space or a colon, or starting with a digit.
    (
        "XmlElementName",
        "E: XmlElement; T: Text",
        "E := XmlElement.Create(T)",
    ),
    (
        "XmlElementNameChained",
        "N: XmlNode; T: Text",
        "N := XmlElement.Create(T, '', 'x').AsXmlNode()",
    ),
    (
        "XmlAttributeName",
        "A: XmlAttribute; T: Text",
        "A := XmlAttribute.Create(T, 'x')",
    ),
    (
        "XmlPrefix",
        "A: XmlAttribute; T: Text",
        "A := XmlAttribute.CreateNamespaceDeclaration(T, 'urn:x')",
    ),
    (
        "XmlTarget",
        "P: XmlProcessingInstruction; T: Text",
        "P := XmlProcessingInstruction.Create(T, 'x')",
    ),
    // Written in code, and still no name.
    (
        "XmlNameEmpty",
        "E: XmlElement",
        "E := XmlElement.Create('')",
    ),
    (
        "XmlNameSpace",
        "E: XmlElement",
        "E := XmlElement.Create('a b')",
    ),
    (
        "XmlNameColon",
        "A: XmlAttribute",
        "A := XmlAttribute.Create('a:b', 'x')",
    ),
    (
        "XmlNameDigit",
        "E: XmlElement",
        "E := XmlElement.Create('1a')",
    ),
    (
        "XmlTargetKept",
        "P: XmlProcessingInstruction",
        "P := XmlProcessingInstruction.Create('Xml', 'x')",
    ),
    (
        "XmlNodeAsElement",
        "N: XmlNode; E: XmlElement",
        "E := N.AsXmlElement()",
    ),
];

/// A coding mistake only, no error at all, or a Boolean result the caller reads.
const NONE: &[Call] = &[
    // Every table has a first field and key, every key a first field.
    ("KeyIndex", "R: RecordRef; K: KeyRef", "K := R.KeyIndex(1)"),
    (
        "FieldIndex",
        "R: RecordRef; F: FieldRef",
        "F := R.FieldIndex(1)",
    ),
    ("KeyField", "K: KeyRef; F: FieldRef", "F := K.FieldIndex(1)"),
    (
        "XmlFixed",
        "D: XmlDocument",
        "XmlDocument.ReadFrom('<a/>', D)",
    ),
    (
        "JsonTextDefault",
        "J: JsonObject; T: Text",
        "T := J.GetText('k', true)",
    ),
    (
        "RemoveMissing",
        "D: Dictionary of [Text, Text]; T: Text",
        "D.Remove(T)",
    ),
    (
        "JsonGetUsed",
        "J: JsonObject; T: JsonToken",
        "if J.Get('k', T) then",
    ),
    (
        "HttpGetUsed",
        "C: HttpClient; A: HttpResponseMessage",
        "if not C.Get('https://a.example', A) then",
    ),
    (
        "HttpPutUsed",
        "C: HttpClient; B: HttpContent; A: HttpResponseMessage",
        "if not C.Put('https://a.example', B, A) then",
    ),
    ("HeaderFixed", "H: HttpHeaders", "H.Add('x-name', 'x')"),
    (
        "HeaderUsed",
        "H: HttpHeaders; Row: Record \"CR Row\"",
        "if H.Add('x-name', Row.Address) then",
    ),
    (
        "SequenceFixed",
        "I: BigInteger",
        "I := NumberSequence.Next('CR')",
    ),
    (
        "XmlElementAsNode",
        "E: XmlElement; N: XmlNode",
        "N := E.AsXmlNode()",
    ),
    (
        "XmlAttributeValue",
        "A: XmlAttribute; T: Text",
        "A := XmlAttribute.Create('a', T)",
    ),
    (
        "XmlNameFixed",
        "E: XmlElement",
        "E := XmlElement.Create('_a-1.b')",
    ),
    // Only a processing instruction may not be called so.
    (
        "XmlElementXml",
        "E: XmlElement",
        "E := XmlElement.Create('xml')",
    ),
    (
        "XmlTargetFixed",
        "P: XmlProcessingInstruction",
        "P := XmlProcessingInstruction.Create('xml-stylesheet', 'x')",
    ),
    (
        "XmlDocumentEmpty",
        "D: XmlDocument",
        "D := XmlDocument.Create()",
    ),
];

/// Calls a `no` names as not checked, by reason (`l5::not_checked`).
const NAMED: &[(&str, &[Call])] = &[
    (
        "filter-text",
        &[
            (
                "FilterOfData",
                "Row: Record \"CR Row\"; T: Text",
                "Row.SetFilter(Address, T)",
            ),
            (
                "FilterJoined",
                "Row: Record \"CR Row\"; T: Text",
                "Row.SetFilter(Address, '%1|' + T, 'X')",
            ),
            // `StrSubstNo` puts the value into the filter text itself.
            (
                "FilterSubstituted",
                "Row: Record \"CR Row\"; T: Text",
                "Row.SetFilter(Address, StrSubstNo('%1', T))",
            ),
            (
                "FilterVariant",
                "Row: Record \"CR Row\"; V: Variant",
                "Row.SetFilter(\"Table No.\", '%1', V)",
            ),
            (
                "ViewOfData",
                "Row: Record \"CR Row\"; T: Text",
                "Row.SetView(T)",
            ),
            ("RefFilter", "F: FieldRef; T: Text", "F.SetFilter(T)"),
        ],
    ),
    (
        "range-value",
        &[("RefRange", "F: FieldRef; T: Text", "F.SetRange(T)")],
    ),
    (
        "number-sequence",
        &[(
            "SequenceMissing",
            "I: BigInteger",
            "I := NumberSequence.Next('CR missing')",
        )],
    ),
    (
        "not-measured",
        &[
            ("NeverMeasured", "R: RecordRef; T: Text", "T := R.GetView()"),
            (
                "XmlNodeContent",
                "E, F: XmlElement",
                "E := XmlElement.Create('a', '', F)",
            ),
            (
                "NamespaceOfData",
                "A: XmlAttribute; T: Text",
                "A := XmlAttribute.CreateNamespaceDeclaration('x', T)",
            ),
            (
                "NamespaceEmpty",
                "A: XmlAttribute",
                "A := XmlAttribute.CreateNamespaceDeclaration('x', '')",
            ),
            (
                "EnumOfData",
                "K: Enum \"CR Kind\"; I: Integer",
                "K := Enum::\"CR Kind\".FromInteger(I)",
            ),
            (
                "VersionOfData",
                "V: Version; T: Text",
                "V := Version.Create(T)",
            ),
        ],
    ),
];

/// And calls it does not name.
const UNNAMED: &[Call] = &[
    (
        "FilterFixed",
        "Row: Record \"CR Row\"; T: Text",
        "Row.SetFilter(Address, '%1|%2', T, 'X')",
    ),
    (
        "FilterLabel",
        "Row: Record \"CR Row\"; T: Text; L: Label '<>%1'",
        "Row.SetFilter(Address, L, T)",
    ),
    (
        "RangeOfRecord",
        "Row: Record \"CR Row\"; T: Text",
        "Row.SetRange(Address, T)",
    ),
    (
        "ViewFixed",
        "Row: Record \"CR Row\"",
        "Row.SetView('SORTING(K)')",
    ),
    (
        "SequenceCreated",
        "I: BigInteger",
        "I := NumberSequence.Next('CR made')",
    ),
    (
        "XmlTextContent",
        "E: XmlElement; T: Text",
        "E := XmlElement.Create('a', '', T)",
    ),
    // No name: `XmlText` takes any text.
    (
        "XmlTextOfData",
        "X: XmlText; T: Text",
        "X := XmlText.Create(T)",
    ),
    (
        "NamespaceFixed",
        "A: XmlAttribute",
        "A := XmlAttribute.CreateNamespaceDeclaration('x', 'urn:x')",
    ),
];

/// A `no` says what it did not check: the kinds that hold for every one, and by reason the calls
/// on its own walk. An answer that claims no absence says nothing.
#[test]
fn a_no_names_what_it_did_not_check() {
    let mut wrong = Vec::new();
    let named = NAMED
        .iter()
        .flat_map(|(why, calls)| calls.iter().map(move |c| (Some(*why), c)));
    for (why, (name, _, statement)) in named.chain(UNNAMED.iter().map(|c| (None, c))) {
        let got = result_of(&format!("CR Calls::{name}"));
        let calls = got["notChecked"]["calls"].as_array();
        let reasons: Option<Vec<&str>> =
            calls.map(|c| c.iter().filter_map(|r| r["reason"].as_str()).collect());
        if got["answer"] != "no" || reasons != Some(why.into_iter().collect()) {
            wrong.push(format!(
                "{name}: {statement}: {} {reasons:?}",
                got["answer"]
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(
        result_of("CR Open::FromField").get("notChecked").is_none(),
        "an `unknown` claims no absence"
    );

    let place = &result_of("CR Calls::FilterOfData")["notChecked"];
    assert_eq!(place["always"][0], "arithmetic");
    assert_eq!(place["calls"][0]["count"], 1);
    assert_eq!(place["calls"][0]["places"][0]["call"], "Row.SetFilter");
    let line = calls_source()
        .lines()
        .position(|l| l.contains("Row.SetFilter(Address, T);"));
    assert_eq!(
        place["calls"][0]["places"][0]["line"],
        line.expect("the call") + 1
    );
}

/// Only what the answer's walk runs is named: `Pick(false)` never reaches the filter, one call on
/// or in `Pick` itself. Of a routine declared in two `#if` arms, both count.
#[test]
fn a_no_names_only_the_calls_that_run() {
    let reasons = |r: &str| {
        let got = result_of(r);
        assert_eq!(got["answer"], "no", "{r}: {got}");
        got["notChecked"]["calls"].as_array().unwrap().len()
    };
    let got = [
        "CR Calls::PickNot",
        "CR Calls::PickIt",
        "CR Here::HereNot",
        "CR Here::HereIt",
        "CR Here::Arms",
    ]
    .map(reasons);
    assert_eq!(got, [0, 1, 0, 1, 1]);
}

fn calls_source() -> String {
    let mut s = String::from("codeunit 50910 \"CR Calls\"\n{\n");
    let named = NAMED.iter().flat_map(|(_, calls)| calls.iter());
    let rows = [ON_DATA, NOT_FOLLOWED, NONE, UNNAMED].concat();
    for (name, vars, statement) in rows.iter().chain(named) {
        s.push_str(&format!(
            "    procedure {name}()\n    var\n        {vars};\n    begin\n        {statement};\n    end;\n"
        ));
    }
    s.push_str(
        "    procedure MakeSequence()\n    begin\n        NumberSequence.Insert('CR made');\n    end;\n
    procedure PickNot()\n    begin\n        Pick(false);\n    end;\n
    procedure PickIt()\n    begin\n        Pick(true);\n    end;\n
    local procedure Pick(Go: Boolean)\n    begin\n        if Go then\n            FilterOfData();\n    end;\n}\n",
    );
    s
}

/// Each class of `raise_class::builtin_raise_class`, by calls BC 28.4 was measured on.
#[test]
fn each_call_answers_by_its_class() {
    let mut wrong = Vec::new();
    for (calls, answer) in [(ON_DATA, "yes"), (NOT_FOLLOWED, "unknown"), (NONE, "no")] {
        for (name, _, statement) in calls {
            let got = throws_of(&format!("CR Calls::{name}"));
            if got != answer {
                wrong.push(format!("{name}: {statement}: {got}, not {answer}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

fn throws(routine: &str) -> String {
    throws_of(&format!("CR Open::{routine}"))
}

fn throws_of(routine: &str) -> String {
    let result = result_of(routine);
    let answer = result["answer"].as_str();
    answer
        .unwrap_or_else(|| panic!("no answer: {result}"))
        .to_string()
}

fn result_of(routine: &str) -> Value {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"e3450000-0000-4000-8000-0000000000aa","name":"ENG345","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("cr.al"), SOURCE).unwrap();
    std::fs::write(t.path().join("far.al"), FAR).unwrap();
    std::fs::write(t.path().join("calls.al"), calls_source()).unwrap();
    std::fs::write(t.path().join("names.al"), NAMES).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["prove", t.path().to_str().unwrap()])
        .args([routine, "throws-error"])
        .arg("--single-app")
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut v: Value = serde_json::from_slice(&out.stdout).expect("json");
    v["payload"]["result"].take()
}

/// An object with no call but XML ones: its names are followed all the same.
const NAMES: &str = r#"codeunit 50911 "CR Names"
{
    procedure Good() begin NamedGood('a'); NamedGood('b'); end;
    local procedure NamedGood(N: Text) var E: XmlElement; begin E := XmlElement.Create(N); end;
    procedure BadLast() begin NamedLast('a'); NamedLast('a b'); end;
    local procedure NamedLast(N: Text) var E: XmlElement; begin E := XmlElement.Create(N); end;
    procedure BadFirst() begin NamedFirst('a b'); NamedFirst('a'); end;
    local procedure NamedFirst(N: Text) var E: XmlElement; begin E := XmlElement.Create(N); end;
}

enum 50912 "CR Kind"
{
    value(0; A) { }
}

codeunit 50913 "CR Here"
{
    procedure HereNot() begin Here(false); end;
    procedure HereIt() begin Here(true); end;
    local procedure Here(Go: Boolean) var Row: Record "CR Row"; T: Text; begin if Go then Row.SetFilter(Address, T); end;
#if CR_FIRST
    procedure Arms() begin end;
#else
    procedure Arms() var Row: Record "CR Row"; T: Text; begin Row.SetFilter(Address, T); end;
#endif
}
"#;

/// An XML name through a `local` procedure is only as good as the worst one a caller passes.
#[test]
fn an_xml_name_is_followed_to_all_callers() {
    assert_eq!(throws_of("CR Names::Good"), "no");
    assert_eq!(throws_of("CR Names::BadLast"), "unknown");
    assert_eq!(throws_of("CR Names::BadFirst"), "unknown");
}

/// A number written in code is a table's, also through a `local` procedure all of whose callers
/// pass one, asked at the caller and at that procedure itself.
#[test]
fn a_fixed_table_number_raises_nothing() {
    for r in [
        "Fixed",
        "FixedNumber",
        "FixedInWith",
        "ByFixedCallers",
        "OpenFixed",
        "ByTwoSteps",
        "StepTwo",
    ] {
        assert_eq!(throws(r), "no", "{r}");
    }
}

/// A number out of a table field may be no table's, or the routine filters on it or tests it.
#[test]
fn a_table_number_out_of_a_field_is_unknown() {
    let rows = [
        "CR Open::FromField",
        "CR Open::ByFieldCaller",
        "CR Open::OpenOfField",
        "CR Open::ByTwoStepsOfField",
        "CR Open::FromFieldFiltered",
        "CR Open::FromFieldCase",
        "CR Row::OwnFieldTested",
    ];
    all_answer("unknown", rows);
}

/// The reason names the call, and the field or parameter its value comes from. A variable or return
/// value of the field's name hides the field.
#[test]
fn the_reason_names_where_the_value_comes_from() {
    const FIELD: &str = "the value from the field \"Table No.\"";
    const PLAIN: &str = "a value it is given or reads";
    let mut wrong = Vec::new();
    for (routine, from) in [
        ("CR Open::FromField", FIELD),
        ("CR Row::OwnField", FIELD),
        ("CR Open::OpenPublic", "the value from the parameter \"No\""),
        ("CR Row::HiddenByLocal", PLAIN),
        ("CR Row::HiddenByReturn", PLAIN),
    ] {
        let result = result_of(routine);
        let var = if routine == "CR Row::OwnField" {
            "Any"
        } else {
            "R"
        };
        let want = format!(
            "{var}.Open can raise an error if {from} does not fit, and whether that happens here is not known"
        );
        if result["answer"] != "unknown" || result["blockedBy"][0]["detail"] != want.as_str() {
            wrong.push(format!("{routine}: {}", result["blockedBy"]));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Neither `no` nor `yes`: a parameter the procedure changes (also as a loop variable), is given by
/// `var` or gives away by `var`, or that a `with` may hide; callers that differ, or one of them in
/// some builds only, or bound to nothing; a procedure other apps can call; one with no caller, or
/// none but itself; a subscriber (the event fills it, whatever a call passes); a page's procedure
/// its field's source expression calls too.
#[test]
fn a_table_number_not_followed_is_unknown() {
    let rows = [
        "OpenShared",
        "OpenInWith",
        "OpenInLoop",
        "OpenNamed",
        "ByChangingCallee",
        "ByVar",
        "ByGivenAway",
        "ByMixedCallers",
        "ByBuild",
        "OpenPublic",
        "NoCaller",
        "OnlyItself",
        "ByRecursion",
        "OnNumberSub",
    ]
    .map(|r| format!("CR Open::{r}"));
    let page = "CR Page::RowsOf".to_string();
    all_answer("unknown", rows.into_iter().chain([page]));
}

/// Inside a dependency the evidence is the call that enters it, so the reason names the platform
/// call and its place, for a reader to settle it.
#[test]
fn the_reason_names_a_call_inside_a_dependency() {
    const DEP: &str = "e3450000-0000-4000-8000-0000000000dd";
    let t = tempfile::tempdir().unwrap();
    std::fs::write(
        t.path().join("app.json"),
        format!(
            r#"{{"id":"e3450000-0000-4000-8000-0000000000ab","name":"ENG345","publisher":"t","version":"1.0.0.0",
            "dependencies":[{{"id":"{DEP}","name":"DepOpen","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    // Three calls that raise for some values, each in between the eight errors.
    let mixed = |head: &str, first: &str| {
        let body: String = (1..=8)
            .map(|k| {
                let open = format!("        if No = {k} then R.Open(No);\n");
                let some = if k <= 3 { open.as_str() } else { "" };
                format!("{some}        if No = {k} then Error('x');\n")
            })
            .collect();
        format!(
            "\n    {head}(No: Integer)\n    var\n        R: RecordRef;\n    begin\n{first}{body}    end;\n"
        )
    };
    let near = "codeunit 50921 \"CR Near\"\n{\n    procedure Ask()\n    var\n        D: Codeunit \"Dep Open\";\n    begin\n        D.Step(5);\n    end;\n
    procedure Both(No: Integer)\n    var\n        D: Codeunit \"Dep Open\";\n        R: RecordRef;\n    begin\n        D.Step(5);\n        R.Open(No);\n        Error('x');\n    end;\n"
        .to_string()
        + &mixed("procedure Many", "        if not TryMany(No) then;\n")
        + &mixed("[TryFunction]\n    local procedure TryMany", "")
        + "
    procedure Implicit(No: Integer)
    var
        L: Record \"CR Near Log\";
        R: RecordRef;
    begin
        R.Open(No); // some 0
        L.Insert();
        Commit();
        R.Open(No); // some 1
        L.Get(1);
        R.Open(No); // some 2
        L.Modify();
    end;

    procedure Quiet(No: Integer)
    begin
        if not TryMany(No) then;
    end;

    procedure Named(Txt: Text)
    var
        XmlDocument: XmlDocument;
    begin
        XmlDocument.ReadFrom(Txt, XmlDocument);
    end;
}

table 50922 \"CR Near Log\"
{
    fields { field(1; Id; Integer) { } }
}
";
    std::fs::write(t.path().join("near.al"), &near).unwrap();
    let line = |mark: &str| near.lines().position(|l| l.contains(mark)).unwrap() + 1;
    crate::symbol_app::write_source_app(
        &t.path().join(".alpackages/probe_DepOpen_1.0.0.0.app"),
        DEP,
        "DepOpen",
        "1.0.0.0",
        &format!(
            r#"{{"RuntimeVersion":"13.0","Codeunits":[{{"Id":50920,"Name":"Dep Open","Methods":[{{"Id":1,"Name":"Step","Parameters":[{{"Name":"No","TypeDefinition":{{"Name":"Integer"}}}}]}}]}}],"AppId":"{DEP}","Name":"DepOpen","Publisher":"probe","Version":"1.0.0.0"}}"#
        ),
        &[(
            "src/DepOpen.Codeunit.al",
            "codeunit 50920 \"Dep Open\"\n{\n    procedure Step(No: Integer)\n    begin\n        OpenIt(No);\n    end;\n\n    procedure OpenIt(No: Integer)\n    var\n        R: RecordRef;\n    begin\n        R.Open(No);\n    end;\n}\n",
        )],
        "",
    );
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["prove", t.path().to_str().unwrap()])
        .args(["CR Near::Ask", "throws-error"])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let v: Value = serde_json::from_slice(&out.stdout).expect("json");
    let result = &v["payload"]["result"];
    assert_eq!(result["answer"], "unknown", "{result}");
    let reason = result["blockedBy"][0]["detail"].as_str().unwrap();
    assert!(
        reason.contains("R.Open at ") && reason.contains("DepOpen.Codeunit.al:12 "),
        "{reason}"
    );
    // The cards count such places apart from the errors known to be raised, own or beyond a call.
    let card = |cmd: &str, routine: &str, format: &str| -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args([cmd, t.path().to_str().unwrap(), "--routine", routine])
            .arg("--format")
            .args(format.split(' '))
            .env("RUST_LOG", "off")
            .output()
            .expect("spawn alsem");
        String::from_utf8(out.stdout).unwrap()
    };
    for cmd in ["explain", "digest"] {
        let ask = card(cmd, "CR Near::Ask", "human");
        assert!(
            ask.contains("; errors at 1 place for some values\n"),
            "{ask}"
        );
        assert!(
            ask.contains("errors at 1 place for some values: ERROR (a platform call or division, for some values; not known whether it meets one) beyond "),
            "{ask}"
        );
        let both = card(cmd, "CR Near::Both", "human");
        assert!(
            both.contains("; errors at 1 place, at 2 more for some values\n"),
            "{both}"
        );
        let json = card(cmd, "CR Near::Both", "json").replace([' ', '\n'], "");
        assert!(json.contains(r#""errorsForSomeValues":2"#), "{json}");
        assert!(json.contains(r#""kinds":{"errors":1}"#), "{json}");
        // The errors known to be raised come first, each kind is counted; `--detail` names all.
        const FIRM: &str = "ERROR_THROW at ws:near.al";
        const SOME: &str = "ERROR (a platform call or division, for some values";
        let many = card(cmd, "CR Near::Many", "human");
        for head in [
            "  errors at 8 places, at 3 more for some values: ",
            "): 8 places, 3 more for some values: ",
            "; 8 error places, 3 more for some values caught on every route by a trap",
        ] {
            if head.starts_with(';') {
                assert!(many.contains(head), "{many}");
                continue;
            }
            let line = many.lines().find(|l| l.contains(head));
            let line = line.unwrap_or_else(|| panic!("{head}: {many}"));
            assert!(
                line.contains("; … +2 places and 3 for some values ("),
                "{line}"
            );
            assert!(line.contains(FIRM) && !line.contains(SOME), "{line}");
        }
        let all = card(cmd, "CR Near::Many", "human --detail");
        let line = all
            .lines()
            .find(|l| l.contains("  errors at 8 places"))
            .unwrap();
        assert!(
            line.rfind(FIRM) < line.find(SOME) && !line.contains('…'),
            "{line}"
        );
    }
    // The JSON lists them apart too: three errors known to be raised, three for some values.
    let json = |cmd: &str, routine: &str| -> Value {
        serde_json::from_str(&card(cmd, routine, "json")).unwrap()
    };
    let explain = json("explain", "CR Near::Implicit");
    let effects = &explain["cards"][0]["effects"];
    let count = |key: &str| effects[key].as_array().map_or(0, Vec::len);
    assert_eq!(
        (count("errors"), count("errorsForSomeValues")),
        (3, 3),
        "{effects}"
    );
    let digest = json("digest", "CR Near::Implicit");
    let entry = &digest["payload"]["entries"][0];
    let lines = |key: &str| -> Vec<usize> {
        let items = entry[key]["ERROR_IMPLICIT"]["ws:near.al"].as_str().unwrap();
        let first = |i: &str| i.split(' ').next().unwrap().parse().unwrap();
        items.split("; ").map(first).collect()
    };
    let some = ["// some 0", "// some 1", "// some 2"].map(line);
    assert_eq!(lines("moreSitesForSomeValues"), some, "{entry}");
    let firm = lines("moreSites");
    assert!(
        firm.len() == 2 && !firm.iter().any(|l| some.contains(l)),
        "{entry}"
    );
    // The one row a type keeps whole is an error known to be raised; with none, it says so.
    let whole = |v: &Value| -> Vec<bool> {
        let shared = &v["payload"]["effects"];
        let rows = v["payload"]["entries"][0]["effects"].as_array().unwrap();
        let rows = rows.iter().map(|r| &shared[r["effect"].as_str().unwrap()]);
        rows.filter(|e| e["type"] == "ERROR_IMPLICIT")
            .map(|e| e["detail"]["resourceId"] == "call-may-raise")
            .collect()
    };
    assert_eq!(whole(&digest), [false], "{digest}");
    let both = json("digest", "CR Near::Both");
    assert_eq!(whole(&both), [true], "{both}");
    let many = json("digest", "CR Near::Many");
    // So are the errors a trap catches, in the summary and in `prove`.
    let summary = &many["payload"]["entries"][0]["summary"];
    assert_eq!(summary["caughtErrors"], 8, "{summary}");
    assert_eq!(summary["caughtErrorsForSomeValues"], 3, "{summary}");
    let prove = |args: &[&str]| -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args(["prove", t.path().to_str().unwrap()])
            .args(args)
            .env("RUST_LOG", "off")
            .output()
            .expect("spawn alsem");
        String::from_utf8(out.stdout).unwrap()
    };
    let quiet = prove(&["CR Near::Quiet", "throws-error", "--format", "human"]);
    for words in [
        "8 error sites, 3 more for some values caught on every route by a trap",
        "caught on every route by a trap: 8 error sites, 3 more for some values (first: ",
    ] {
        assert!(quiet.contains(words), "{words}: {quiet}");
    }
    let ask = |routine: &str, op: &str| [routine, "throws-error", "--op", op].map(String::from);
    let filtered = |routine: &str, op: &str| -> Value {
        let args = ask(routine, op);
        serde_json::from_str(&prove(&args.each_ref().map(String::as_str))).expect("json")
    };
    let marked = |rows: &Value| -> usize {
        let rows = rows.as_array().unwrap().iter();
        rows.filter(|r| r["forSomeValues"] == true).count()
    };
    let caught = filtered("CR Near::Many", "Error");
    let caught = &caught["payload"]["slice"]["caught"];
    assert_eq!(
        (caught.as_array().unwrap().len(), marked(caught)),
        (11, 3),
        "{caught}"
    );
    // A site outside the filter names itself so.
    let others = filtered("CR Near::Implicit", "Get");
    let others = &others["payload"]["result"]["otherSites"];
    assert_eq!(marked(others), 3, "{others}");
    let text = prove(&[
        "CR Near::Implicit",
        "throws-error",
        "--op",
        "Get",
        "--format",
        "human",
    ]);
    assert!(
        text.contains("Open (implicit error, for some values) at "),
        "{text}"
    );
    // A statement `ReadFrom` whose failure is known to be raised is one error, not one of each.
    let named = json("digest", "CR Near::Named");
    assert_eq!(whole(&named), [false], "{named}");
    let entry = &named["payload"]["entries"][0];
    assert!(entry["moreSitesForSomeValues"].is_null(), "{entry}");
    // `commit-between` labels them, in its list and among the conditional ones.
    let out = prove(&[
        "CR Near::Implicit",
        "commit-between",
        "--after",
        &format!("near.al:{}", line("L.Insert();")),
        "--before",
        &format!("near.al:{}", line("L.Modify();")),
    ]);
    let v: Value = serde_json::from_str(&out).expect("json");
    let mut found = 0;
    for e in v["payload"]["slice"]["errors"].as_array().unwrap() {
        let is = e["line"]
            .as_u64()
            .is_some_and(|l| some.contains(&(l as usize)));
        for key in ["labels", "conditional"] {
            let marked = e[key].as_array().unwrap().iter();
            assert_eq!(
                marked.filter(|l| *l == "for-some-values").count() == 1,
                is,
                "{e}"
            );
        }
        found += usize::from(is);
    }
    assert_eq!(found, 2, "{v}");
}
