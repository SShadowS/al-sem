//! ENG-1100: a `Dictionary` call behind its own `ContainsKey` raises no error (`throws-error` is
//! `no`). Where something in between may undo the check, or the check does not cover the call, the
//! answer stays `unknown`.
//!
//! Every routine below does nothing else that can raise an error.

use serde_json::Value;
use std::process::Command;

/// `(name, parameters, local variables, statements)`.
type Row = (&'static str, &'static str, &'static str, &'static str);

const DICT: &str = "D: Dictionary of [Text, Text]; T: Text";

const SHORT: &str = "D: Dictionary of [Text[20], Text]; T: Text";

const CHECKED: &[Row] = &[
    // The key is never too long for the dictionary.
    (
        "SameLength",
        "K: Text[20]",
        SHORT,
        "if not D.ContainsKey(K) then D.Add(K, 'x')",
    ),
    (
        "ShorterCode",
        "K: Code[10]",
        SHORT,
        "if D.ContainsKey(K) then T := D.Get(K)",
    ),
    (
        "FittingText",
        "",
        SHORT,
        "if not D.ContainsKey('12345678901234567890') then D.Add('12345678901234567890', 'x')",
    ),
    (
        "IntegerKey",
        "K: Integer",
        "D: Dictionary of [Integer, Text[20]]; T: Text",
        "if D.ContainsKey(K) then T := D.Get(K)",
    ),
    (
        "Missing",
        "K: Text",
        DICT,
        "if not D.ContainsKey(K) then D.Add(K, 'x')",
    ),
    (
        "There",
        "K: Text",
        DICT,
        "if D.ContainsKey(K) then T := D.Get(K)",
    ),
    (
        "ThereByVar",
        "K: Text",
        DICT,
        "if D.ContainsKey(K) then D.Get(K, T)",
    ),
    (
        "Else",
        "K: Text",
        DICT,
        "if D.ContainsKey(K) then T := D.Get(K) else D.Add(K, 'x')",
    ),
    (
        "Exit",
        "K: Text",
        DICT,
        "if D.ContainsKey(K) then exit; D.Add(K, 'x')",
    ),
    (
        "ExitMissing",
        "K: Text",
        DICT,
        "if not D.ContainsKey(K) then exit; T := D.Get(K)",
    ),
    (
        "NextOfLoop",
        "Keys: List of [Text]",
        "D: Dictionary of [Text, Text]; K: Text",
        "foreach K in Keys do begin if D.ContainsKey(K) then continue; D.Add(K, 'x'); end",
    ),
    (
        "Global",
        "K: Text",
        "T: Text",
        "if not GD.ContainsKey(K) then GD.Add(K, 'x')",
    ),
    (
        "ByField",
        "Row: Record \"CK Row\"",
        DICT,
        "if not D.ContainsKey(Row.Name) then D.Add(Row.Name, Row.Other)",
    ),
    (
        "Counted",
        "I: Integer",
        "D: Dictionary of [Integer, Text]; T: Text",
        "if D.ContainsKey(I - 1) then T := D.Get(I - 1)",
    ),
    (
        "OtherLetters",
        "K: Text",
        DICT,
        "if d.containskey(k) then T := D.Get((K))",
    ),
    // One part of the condition covers the branch.
    (
        "AndPart",
        "K: Text",
        DICT,
        "if (K <> '') and (not D.ContainsKey(K)) then D.Add(K, 'x')",
    ),
    (
        "OrPart",
        "K: Text",
        DICT,
        "if (K = '') or D.ContainsKey(K) then exit; D.Add(K, 'x')",
    ),
    // Nothing in between touches either.
    (
        "AfterWrite",
        "K: Text",
        DICT,
        "if D.ContainsKey(K) then begin T := 'y'; T := D.Get(K); end",
    ),
    (
        "AfterRead",
        "K: Text",
        "D, E: Dictionary of [Text, Text]; T: Text",
        "if D.ContainsKey(K) then if E.ContainsKey(K) then T := D.Get(K)",
    ),
    (
        "BeforeCall",
        "K: Text",
        DICT,
        "if D.ContainsKey(K) then Use(D.Get(K))",
    ),
    (
        "InLoop",
        "K: Text",
        "D: Dictionary of [Text, Text]; T: Text; I: Integer",
        "if D.ContainsKey(K) then for I := 1 to 3 do T := D.Get(K)",
    ),
    (
        "InCase",
        "K: Text",
        DICT,
        "if D.ContainsKey(K) then case D.Get(K) of 'x': T := D.Get(K); end",
    ),
    // What is read of a variable, by a dot or an index.
    (
        "AfterFieldRead",
        "K: Text; Row: Record \"CK Row\"",
        DICT,
        "if D.ContainsKey(K) then begin T := Row.Name; T := D.Get(K); end",
    ),
    (
        "AfterIndexRead",
        "K: Text; L: Text",
        DICT,
        "if D.ContainsKey(K) then begin T := L[1]; T := D.Get(K); end",
    ),
    (
        "AfterCount",
        "K: Text",
        "D: Dictionary of [Text, Text]; T: Text; I: Integer",
        "if D.ContainsKey(K) then begin I := D.Count; T := D.Get(K); end",
    ),
    (
        "LoopEnd",
        "K: Text; I: Integer",
        "T: Text",
        "if GN.ContainsKey(K) then for I := 1 to GN.Get(K) do T := 'x'",
    ),
    (
        "IndexOfTarget",
        "K: Text",
        "A: array[3] of Text",
        "if GN.ContainsKey(K) then A[GN.Get(K)] := 'x'",
    ),
];

const OPEN: &[Row] = &[
    // `ContainsKey` itself raises for a key that is too long.
    (
        "LongerKey",
        "K: Text[21]",
        SHORT,
        "if not D.ContainsKey(K) then D.Add(K, 'x')",
    ),
    (
        "KeyWithoutLength",
        "K: Text",
        SHORT,
        "if not D.ContainsKey(K) then D.Add(K, 'x')",
    ),
    (
        "FieldAsShortKey",
        "Row: Record \"CK Row\"",
        SHORT,
        "if D.ContainsKey(Row.Name) then T := D.Get(Row.Name)",
    ),
    (
        "LongerByVar",
        "var K: Text[20]",
        SHORT,
        "if not D.ContainsKey(K) then D.Add(K, 'x')",
    ),
    (
        "LongText",
        "",
        SHORT,
        "if not D.ContainsKey('123456789012345678901') then D.Add('123456789012345678901', 'x')",
    ),
    // A key of another type may not convert.
    (
        "OtherType",
        "K: BigInteger",
        "D: Dictionary of [Integer, Text]; T: Text",
        "if D.ContainsKey(K) then T := D.Get(K)",
    ),
    (
        "FieldAsOtherType",
        "Row: Record \"CK Row\"",
        "D: Dictionary of [Integer, Text]; T: Text",
        "if D.ContainsKey(Row.Big) then T := D.Get(Row.Big)",
    ),
    // The check does not cover the call.
    ("Unchecked", "K: Text", DICT, "D.Add(K, 'x')"),
    (
        "WrongWay",
        "K: Text",
        DICT,
        "if D.ContainsKey(K) then D.Add(K, 'x')",
    ),
    (
        "WrongWayGet",
        "K: Text",
        DICT,
        "if not D.ContainsKey(K) then T := D.Get(K)",
    ),
    (
        "OtherKey",
        "K: Text; L: Text",
        DICT,
        "if not D.ContainsKey(K) then D.Add(L, 'x')",
    ),
    (
        "OtherText",
        "K: Text",
        DICT,
        "if D.ContainsKey('a') then T := D.Get('A')",
    ),
    (
        "OtherField",
        "Row: Record \"CK Row\"",
        DICT,
        "if D.ContainsKey(Row.Name) then T := D.Get(Row.Other)",
    ),
    (
        "OtherDictionary",
        "K: Text",
        "D, E: Dictionary of [Text, Text]; T: Text",
        "if not D.ContainsKey(K) then E.Add(K, 'x')",
    ),
    (
        "AfterIf",
        "K: Text",
        DICT,
        "if D.ContainsKey(K) then T := 'x'; T := D.Get(K)",
    ),
    // AL runs both parts of `and` and `or`.
    (
        "SameCondition",
        "K: Text",
        DICT,
        "if D.ContainsKey(K) and (D.Get(K) = 'x') then T := 'y'",
    ),
    (
        "SameConditionOr",
        "K: Text",
        DICT,
        "if (not D.ContainsKey(K)) or (D.Get(K) = 'x') then T := 'y'",
    ),
    (
        "OrThen",
        "K: Text",
        DICT,
        "if D.ContainsKey(K) or (T = 'x') then T := D.Get(K)",
    ),
    (
        "AndElse",
        "K: Text",
        DICT,
        "if D.ContainsKey(K) and (T = 'x') then exit; D.Add(K, 'x')",
    ),
    // Something in between ends it.
    (
        "AddedTwice",
        "K: Text",
        DICT,
        "if not D.ContainsKey(K) then begin D.Add(K, 'x'); D.Add(K, 'y'); end",
    ),
    (
        "Removed",
        "K: Text",
        DICT,
        "if D.ContainsKey(K) then begin D.Remove(K); T := D.Get(K); end",
    ),
    (
        "Cleared",
        "K: Text",
        DICT,
        "if D.ContainsKey(K) then begin Clear(D); T := D.Get(K); end",
    ),
    (
        "ReplacedDictionary",
        "K: Text",
        "D, E: Dictionary of [Text, Text]; T: Text",
        "if D.ContainsKey(K) then begin D := E; T := D.Get(K); end",
    ),
    (
        "KeyChanged",
        "K: Text",
        DICT,
        "if D.ContainsKey(K) then begin K := 'z'; T := D.Get(K); end",
    ),
    (
        "ReplacedDictionaryAdd",
        "K: Text",
        "D, E: Dictionary of [Text, Text]; T: Text",
        "if not D.ContainsKey(K) then begin D := E; D.Add(K, 'x'); end",
    ),
    (
        "KeyChangedAdd",
        "K: Text",
        DICT,
        "if not D.ContainsKey(K) then begin K := 'z'; D.Add(K, 'x'); end",
    ),
    (
        "KeyRead",
        "K: Text",
        "D, E: Dictionary of [Text, Text]; T: Text",
        "if D.ContainsKey(K) then if E.ContainsKey('a') then begin E.Get('a', K); T := D.Get(K); end",
    ),
    (
        "KeyOfChangedRow",
        "Row: Record \"CK Row\"",
        DICT,
        "if D.ContainsKey(Row.Name) then begin Row.Name := 'z'; T := D.Get(Row.Name); end",
    ),
    (
        "GivenDictionary",
        "K: Text",
        DICT,
        "if D.ContainsKey(K) then begin Empty(D); T := D.Get(K); end",
    ),
    (
        "GivenKey",
        "K: Text",
        DICT,
        "if D.ContainsKey(K) then begin Change(K); T := D.Get(K); end",
    ),
    (
        "GlobalAndCall",
        "K: Text",
        "T: Text",
        "if GD.ContainsKey(K) then begin EmptyGlobal(); T := GD.Get(K); end",
    ),
    (
        "GlobalInArgument",
        "K: Text",
        "T: Text",
        "if not GD.ContainsKey(K) then GD.Add(K, Fills(K))",
    ),
    (
        "GlobalInOwnCondition",
        "K: Text",
        "T: Text",
        "if (not GD.ContainsKey(K)) and (Fills(K) = 'x') then GD.Add(K, 'x')",
    ),
    (
        "KeyByOtherName",
        "var K: Text",
        DICT,
        "if D.ContainsKey(K) then begin GK := 'z'; T := D.Get(K); end",
    ),
    (
        "LoopRound",
        "K: Text",
        "D: Dictionary of [Text, Text]; T: Text; I: Integer",
        "if D.ContainsKey(K) then for I := 1 to 2 do begin T := D.Get(K); D.Remove(K); end",
    ),
    (
        "LoopVariable",
        "Keys: List of [Text]; K: Text",
        DICT,
        "if D.ContainsKey(K) then foreach K in Keys do T := D.Get(K)",
    ),
    (
        "AddedInLoop",
        "K: Text",
        "D: Dictionary of [Text, Text]; I: Integer",
        "if not D.ContainsKey(K) then for I := 1 to 2 do D.Add(K, 'x')",
    ),
    // The key is not the same value twice.
    (
        "KeyOfCall",
        "K: Text",
        DICT,
        "if D.ContainsKey(Fills(K)) then T := D.Get(Fills(K))",
    ),
    (
        "NoExit",
        "K: Text",
        DICT,
        "if D.ContainsKey(K) then T := 'x'; D.Add(K, 'x')",
    ),
    // Another build runs something else.
    (
        "BuildDecides",
        "K: Text",
        DICT,
        "if D.ContainsKey(K) then begin\n#if CK_ONE\n D.Remove(K);\n#endif\n T := D.Get(K); end",
    ),
    (
        "BuildGetsOther",
        "K: Text; L: Text",
        DICT,
        "if D.ContainsKey(K) then begin T := D.Get(\n#if CK_ONE\n K\n#else\n L\n#endif\n ); T := D.Get(K); end",
    ),
    (
        "BuildAddsPart",
        "K: Text",
        DICT,
        "if D.ContainsKey(K)\n#if CK_ONE\n or (T = 'x')\n#endif\n then T := D.Get(K)",
    ),
    (
        "BuildHasCheck",
        "K: Text",
        DICT,
        "\n#if CK_ONE\n if D.ContainsKey(K) then\n#else\n if K <> '' then\n#endif\n T := D.Get(K)",
    ),
    // A procedure called without parentheses.
    (
        "BareCall",
        "K: Text",
        "T: Text",
        "if GD.ContainsKey(K) then begin T := Filled; T := GD.Get(K); end",
    ),
    (
        "BareTableCall",
        "K: Text; Row: Record \"CK Row\"",
        "T: Text",
        "if GD.ContainsKey(K) then begin T := Row.Label; T := GD.Get(K); end",
    ),
    // And what it gives is read further: no call of it is listed.
    (
        "BareCallField",
        "K: Text",
        "T: Text",
        "if GD.ContainsKey(K) then begin T := FirstRow.Name; T := GD.Get(K); end",
    ),
    (
        "BareCallInAdd",
        "K: Text",
        "T: Text",
        "if not GD.ContainsKey(K) then GD.Add(K, FirstRow.Name)",
    ),
    (
        "BareCallIndex",
        "K: Text",
        "T: Text",
        "if GD.ContainsKey(K) then begin T := Filled[1]; T := GD.Get(K); end",
    ),
    // A test page runs its page's triggers and the test's handlers.
    (
        "TestPageRead",
        "K: Text; P: TestPage \"CK Page\"",
        "T: Text; Ok: Boolean",
        "if GD.ContainsKey(K) then begin Ok := P.Next; T := GD.Get(K); end",
    ),
    (
        "TestPageWrite",
        "K: Text; P: TestPage \"CK Page\"",
        "T: Text",
        "if GD.ContainsKey(K) then begin P.Shown.Value := 'n'; T := GD.Get(K); end",
    ),
    // The table is not loaded: `Advance` may be its procedure, and so may `Name`.
    (
        "UnknownTable",
        "K: Text; Row: Record \"CK Not Here\"",
        "D: Dictionary of [Text, Text]; T: Text; Ok: Boolean",
        "if D.ContainsKey(K) then begin Ok := Row.Advance; T := D.Get(K); end",
    ),
    (
        "UnknownTableKey",
        "Row: Record \"CK Not Here\"",
        DICT,
        "if D.ContainsKey(Row.Name) then T := D.Get(Row.Name)",
    ),
    // A procedure of that table may hide the platform's method.
    (
        "UnknownTableMethod",
        "K: Text; Row: Record \"CK Not Here\"",
        DICT,
        "if D.ContainsKey(K) then begin T := Row.GetFilters; T := D.Get(K); end",
    ),
    // `Kind` may be a procedure that returns an enum.
    (
        "UnknownEnumName",
        "K: Text",
        "D: Dictionary of [Text, Text]; T: Text; N: Integer",
        "if D.ContainsKey(K) then begin N := Kind::Open; T := D.Get(K); end",
    ),
    // Declared nowhere alsem sees.
    (
        "UnknownName",
        "K: Text",
        DICT,
        "if D.ContainsKey(K) then begin T := NotHere; T := D.Get(K); end",
    ),
    // `Get` of a record reads another row into it.
    (
        "RowGet",
        "Row: Record \"CK Row\"",
        DICT,
        "if D.ContainsKey(Row.Name) then begin if Row.Get(2) then; T := D.Get(Row.Name); end",
    ),
    (
        "ChangedInIf",
        "K: Text",
        DICT,
        "if D.ContainsKey(K) then begin if T = 'x' then K := 'z'; T := D.Get(K); end",
    ),
    (
        "ChangedInCase",
        "K: Text",
        DICT,
        "if D.ContainsKey(K) then begin case T of 'x': K := 'z'; end; T := D.Get(K); end",
    ),
    (
        "WhileRound",
        "K: Text",
        DICT,
        "if D.ContainsKey(K) then while T <> 'x' do begin T := D.Get(K); D.Remove(K); end",
    ),
    (
        "RepeatRound",
        "K: Text",
        DICT,
        "if D.ContainsKey(K) then repeat T := D.Get(K); D.Remove(K); until T = 'x'",
    ),
    // The bare name is the field of `Row`, not the parameter.
    (
        "InWith",
        "Name: Text; Row: Record \"CK Row\"",
        DICT,
        "with Row do if D.ContainsKey(Name) then T := D.Get(Name)",
    ),
    (
        "WithInside",
        "Name: Text; Row: Record \"CK Row\"",
        DICT,
        "if D.ContainsKey(Name) then with Row do T := D.Get(Name)",
    ),
    // What runs first is not measured: the loop's first value or its end, the index or the value.
    (
        "LoopEndByKey",
        "K: Integer",
        "D: Dictionary of [Integer, Integer]; T: Text",
        "if D.ContainsKey(K) then for K := 1 to D.Get(K) do T := 'x'",
    ),
    (
        "IndexThenCall",
        "K: Text",
        "A: array[3] of Text",
        "if GN.ContainsKey(K) then A[GN.Get(K)] := Fills(K)",
    ),
    (
        "SumWithCall",
        "K: Text",
        "T: Text",
        "if GD.ContainsKey(K) then T := GD.Get(K) + Fills(K)",
    ),
    (
        "ObjectThenCall",
        "K: Text",
        "T: Text",
        "if GD.ContainsKey(K) then T := GD.Get(K).Substring(StrLen(Fills(K)))",
    ),
    (
        "LoopStartThenCall",
        "K: Text; I: Integer",
        "T: Text",
        "if GN.ContainsKey(K) then for I := GN.Get(K) to StrLen(Fills(K)) do T := 'x'",
    ),
    // It may hold a value that is no text.
    (
        "VariantValue",
        "K: Text; V: Variant",
        DICT,
        "if not D.ContainsKey(K) then D.Add(K, V)",
    ),
    (
        "VariantOfMany",
        "K: Text; V: array[2] of\tVariant",
        DICT,
        "if not D.ContainsKey(K) then D.Add(K, V[1])",
    ),
    // How long a key it takes is not measured.
    (
        "CodeWithoutLength",
        "K: Code[10]",
        "D: Dictionary of [Code, Text]; T: Text",
        "if D.ContainsKey(K) then T := D.Get(K)",
    ),
];

const REST: &str = r#"
    local procedure Use(V: Text) begin end;
    local procedure Empty(var E: Dictionary of [Text, Text]) begin Clear(E); end;
    local procedure Change(var V: Text) begin V := 'z'; end;
    local procedure EmptyGlobal() begin Clear(GD); end;
    local procedure Fills(V: Text): Text begin Clear(GD); Clear(GN); GK := V; exit(GK); end;
    local procedure Filled(): Text begin Clear(GD); exit('x'); end;
    local procedure FirstRow() Row: Record "CK Row" begin Clear(GD); GD.Set('a', 'x'); end;
}
codeunit 50908 "CK Run"
{
    TableNo = "CK Row";
    var
        Name: Text[20];
        SD: Dictionary of [Text[20], Text];
    trigger OnRun()
    var
        T: Text;
    begin
        if SD.ContainsKey(Name) then T := SD.Get(Name);
    end;
}
page 50904 "CK Page"
{
    SourceTable = "CK Row";
    layout { area(Content) { field(Shown; Rec.Name) { } } }
    var
        Name: Text[20];
    procedure FieldHidesGlobal()
    var
        D: Dictionary of [Text[20], Text];
        T: Text;
    begin
        if D.ContainsKey(Name) then T := D.Get(Name);
    end;
}
codeunit 50905 "CK Names"
{
    var
        K: Text[20];
        SD: Dictionary of [Text[20], Text];
    procedure GlobalKey()
    var
        T: Text;
    begin
        if SD.ContainsKey(K) then T := SD.Get(K);
    end;
    procedure ReturnHidesGlobal() K: Text[50]
    var
        T: Text;
    begin
        if SD.ContainsKey(K) then T := SD.Get(K);
    end;
}
codeunit 50906 "CK Builds"
{
    var
#if CK_ONE
        K: Text[20];
#else
        K: Text[50];
#endif
#if CK_ONE
        Both: Text[20];
        Word: Text;
#else
        Both: Text[20];
#endif
        SD: Dictionary of [Text[20], Text];
    procedure TwoGlobals()
    var
        T: Text;
    begin
        if SD.ContainsKey(K) then T := SD.Get(K);
    end;
    procedure SameGlobal()
    var
        T: Text;
    begin
        if SD.ContainsKey(Both) then T := SD.Get(Both);
    end;
    procedure VariableOrCall(L: Text[20])
    var
        T: Text;
    begin
        if SD.ContainsKey(L) then begin T := Word; T := SD.Get(L); end;
    end;
#if not CK_ONE
    local procedure Word(): Text begin Clear(SD); exit('x'); end;
#endif
}
codeunit 50907 "CK Nested"
{
    var
#if CK_ONE
        K: Text[20];
#else
#if CK_TWO
        K: Text[50];
#else
        K: Text[60];
#endif
#endif
        SD: Dictionary of [Text[20], Text];
    procedure HiddenGlobal()
    var
        T: Text;
    begin
        if SD.ContainsKey(K) then T := SD.Get(K);
    end;
}
table 50901 "CK Row"
{
    fields { field(1; K; Integer) { } field(2; Name; Text[50]) { } field(3; Other; Text[50]) { } field(4; Big; BigInteger) { } }
    keys { key(PK; K) { } }
    procedure Label(): Text begin exit('x'); end;
}
"#;

fn source() -> String {
    let mut s = String::from(
        "codeunit 50900 \"CK\"\n{\n    var\n        GD: Dictionary of [Text, Text];\n        GN: Dictionary of [Text, Integer];\n        GK: Text;\n",
    );
    for (name, params, vars, body) in [CHECKED, OPEN].concat() {
        s.push_str(&format!(
            "    procedure {name}({params})\n    var\n        {vars};\n    begin\n        {body};\n    end;\n"
        ));
    }
    s + REST
}

/// The routines of `rows` whose `throws-error` is not `expected`.
fn wrong(rows: &[&str], expected: &str) -> Vec<String> {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"e1100000-0000-4000-8000-0000000000aa","name":"ENG1100","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("ck.al"), source()).unwrap();
    let mut wrong = Vec::new();
    for routine in rows {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args(["prove", t.path().to_str().unwrap()])
            .args([routine, "throws-error", "--single-app"])
            .env("RUST_LOG", "off")
            .output()
            .expect("spawn alsem");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{routine}: {err}");
        let v: Value = serde_json::from_slice(&out.stdout).expect("json");
        let result = &v["payload"]["result"];
        // `unknown` counts only when such a call is among its reasons.
        let reasons = result["blockedBy"].as_array().cloned().unwrap_or_default();
        let by_call = reasons.iter().any(|b| b["kind"] == "call-may-raise");
        if result["answer"] != expected || by_call != (expected == "unknown") {
            wrong.push(format!("{routine}: {result}"));
        }
    }
    wrong
}

fn all_answer(rows: &[Row], expected: &str) {
    let names: Vec<String> = rows.iter().map(|r| format!("CK::{}", r.0)).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let wrong = wrong(&names, expected);
    assert!(wrong.is_empty(), "not {expected}: {wrong:#?}");
}

#[test]
fn a_call_behind_its_own_check_raises_nothing() {
    all_answer(CHECKED, "no");
    let global = wrong(&["CK Names::GlobalKey", "CK Builds::SameGlobal"], "no");
    assert!(global.is_empty(), "{global:?}");
}

#[test]
fn a_check_that_may_not_hold_settles_nothing() {
    all_answer(OPEN, "unknown");
    let names = [
        "CK Page::FieldHidesGlobal",
        "CK Run::OnRun",
        "CK Names::ReturnHidesGlobal",
        "CK Builds::TwoGlobals",
        "CK Builds::VariableOrCall",
        "CK Nested::HiddenGlobal",
    ];
    let names = wrong(&names, "unknown");
    assert!(names.is_empty(), "{names:?}");
}
