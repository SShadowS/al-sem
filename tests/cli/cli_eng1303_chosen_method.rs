//! ENG-1303: a procedure that chooses the HTTP method by a parameter, and what each caller sends with
//! the value it passes: surely (`Get`), possibly (`Get?`), or not at all.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

/// `(procedure, its text, what a policy finds on it)`. `GET` and `PUT` stand for the calls.
type Row = (&'static str, &'static str, &'static str);

const YARD: &[Row] = &[
    // The procedures that choose.
    (
        "Signal",
        "(Move: Enum \"Crane Move\") begin case Move of Move::Lift: GET; Move::Drop: PUT; end; end;",
        "Get? Put?",
    ),
    (
        "OneOrOther",
        "(Kind: Integer) begin if Kind = 1 then GET else PUT; end;",
        "Get? Put?",
    ),
    (
        "LeaveFirst",
        "(Kind: Integer) begin if Kind = 1 then exit; PUT; end;",
        "Put?",
    ),
    (
        "ChangesIt",
        "(Kind: Integer) begin Kind += 1; if Kind = 1 then GET else PUT; end;",
        "Get? Put?",
    ),
    (
        "ByTwoKinds",
        "(Kind: Integer; Load: Integer) begin case Kind of 1: if Load = 1 then GET else PUT; end; end;",
        "Get? Put?",
    ),
    (
        "UnreadLabel",
        "(Kind: Integer) begin case Kind of Height: GET; 2: PUT; end; end;",
        "Get? Put?",
    ),
    (
        "InElse",
        "(Kind: Integer) begin case Kind of 1: GET; 2: ; else PUT; end; end;",
        "Get? Put?",
    ),
    // Every loaded caller passes 1. An app that isn't loaded may pass anything, so PUT stays here.
    (
        "OnlyOneAsked",
        "(Kind: Integer) begin if Kind = 1 then GET else PUT; end;",
        "Get? Put?",
    ),
    ("AsksOnlyOne", "() begin OnlyOneAsked(1); end;", "Get"),
    (
        "NotOne",
        "(Kind: Integer) begin if Kind <> 1 then PUT else GET; end;",
        "Get? Put?",
    ),
    ("NotOneByOne", "() begin NotOne(1); end;", "Get"),
    ("NotOneByThree", "() begin NotOne(3); end;", "Put"),
    // Every value sends GET, so whoever gets there surely does; only PUT is chosen.
    (
        "GetEitherWay",
        "(Kind: Integer) begin if Kind = 1 then GET else GET; if Kind = 2 then PUT; end;",
        "Get Put?",
    ),
    (
        "HandsEitherWay",
        "(Kind: Integer) begin GetEitherWay(Kind); end;",
        "Get Put?",
    ),
    // A Boolean beside the value: `false` stops the call, `true` leaves it possible.
    (
        "WhenHeavy",
        "(Kind: Integer; Heavy: Boolean) begin if Heavy then if Kind = 1 then GET else PUT; end;",
        "Get? Put?",
    ),
    ("OneIsLight", "() begin WhenHeavy(1, false); end;", ""),
    ("OneIsHeavy", "() begin WhenHeavy(1, true); end;", "Get?"),
    // A fixed value at the call.
    (
        "Lifts",
        "() begin Signal(\"Crane Move\"::Lift); end;",
        "Get",
    ),
    (
        "LiftsInFull",
        "() begin Signal(Enum::\"Crane Move\"::Lift); end;",
        "Get",
    ),
    ("Idles", "() begin Signal(\"Crane Move\"::Idle); end;", ""),
    (
        "LiftsAndDrops",
        "() begin Signal(\"Crane Move\"::Lift); Signal(\"Crane Move\"::Drop); end;",
        "Get Put",
    ),
    (
        "DropsAndLifts",
        "() begin Signal(\"Crane Move\"::Drop); Lifts(); end;",
        "Get Put",
    ),
    (
        "LiftsIfLight",
        "(Load: Integer) begin if Load < 5 then Signal(\"Crane Move\"::Lift); Signal(\"Crane Move\"::Drop); end;",
        "Get Put",
    ),
    ("OneIsGet", "() begin OneOrOther(1); end;", "Get"),
    ("ThreeIsOther", "() begin OneOrOther(3); end;", "Put"),
    ("OneLeaves", "() begin LeaveFirst(1); end;", ""),
    ("TwoStays", "() begin LeaveFirst(2); end;", "Put"),
    ("TwoIsEmpty", "() begin InElse(2); end;", ""),
    ("ThreeIsElse", "() begin InElse(3); end;", "Put"),
    // The other parameter still chooses.
    ("FirstKind", "() begin ByTwoKinds(1, 1); end;", "Get? Put?"),
    ("SecondKind", "() begin ByTwoKinds(2, 1); end;", ""),
    // `Height` may be 1, and may be 2.
    ("OneOrHeight", "() begin UnreadLabel(1); end;", "Get?"),
    ("TwoOrHeight", "() begin UnreadLabel(2); end;", "Get? Put?"),
    // The value handed on.
    (
        "HandOn",
        "(Move: Enum \"Crane Move\") begin Signal(Move); end;",
        "Get? Put?",
    ),
    (
        "HandOnAgain",
        "(Load: Integer; Asked: Enum \"Crane Move\") begin HandOn(Asked); end;",
        "Get? Put?",
    ),
    (
        "DropsBelow",
        "() begin HandOn(\"Crane Move\"::Drop); end;",
        "Put",
    ),
    (
        "DropsFarBelow",
        "() begin HandOnAgain(1, \"Crane Move\"::Drop); end;",
        "Put",
    ),
    (
        "GoesRound",
        "(Move: Enum \"Crane Move\"; Load: Integer) begin if Load > 0 then GoesRound(Move, Load - 1); Signal(Move); end;",
        "Get? Put?",
    ),
    (
        "LiftsRound",
        "() begin GoesRound(\"Crane Move\"::Lift, 3); end;",
        "Get",
    ),
    // Two parameters handed on, and the second one chooses.
    (
        "SecondChooses",
        "(Load: Integer; Kind: Integer) begin if Kind = 1 then GET else PUT; end;",
        "Get? Put?",
    ),
    (
        "HandsBoth",
        "(Load: Integer; Kind: Integer) begin SecondChooses(Load, Kind); end;",
        "Get? Put?",
    ),
    ("SecondIsTwo", "() begin HandsBoth(1, 2); end;", "Put"),
    // `Code` makes 'lift' 'LIFT' on the way, so PUT is sent: no value is followed over another type.
    (
        "ByWord",
        "(Word: Text) begin case Word of 'lift': GET; 'LIFT': PUT; end; end;",
        "Get? Put?",
    ),
    (
        "ThroughCode",
        "(Word: Code[10]) begin ByWord(Word); end;",
        "Get? Put?",
    ),
    (
        "SaysLift",
        "() begin ThroughCode('lift'); end;",
        "Get? Put?",
    ),
    ("SaysLiftItself", "() begin ByWord('lift'); end;", "Get"),
    // The value isn't known.
    ("ByVariable", "() begin Signal(Last); end;", "Get? Put?"),
    // Once it is and once it isn't: the sure call stands for the method.
    (
        "SureAndMaybe",
        "() begin Signal(Last); Signal(\"Crane Move\"::Lift); end;",
        "Get Put?",
    ),
    ("ByResult", "() begin Signal(NextMove()); end;", "Get? Put?"),
    ("ByNumber", "() begin OneOrOther(Height); end;", "Get? Put?"),
    ("ChangedInside", "() begin ChangesIt(1); end;", "Get? Put?"),
    (
        "ChangesFirst",
        "(Move: Enum \"Crane Move\") begin Move := \"Crane Move\"::Drop; Signal(Move); end;",
        "Get? Put?",
    ),
    (
        "ByChangesFirst",
        "() begin ChangesFirst(\"Crane Move\"::Lift); end;",
        "Get? Put?",
    ),
    (
        "FillsFirst",
        "(Move: Enum \"Crane Move\") begin Turn(Move); Signal(Move); end;",
        "Get? Put?",
    ),
    (
        "ByFillsFirst",
        "() begin FillsFirst(\"Crane Move\"::Lift); end;",
        "Get? Put?",
    ),
    (
        "TakesVar",
        "(var Move: Enum \"Crane Move\") begin Signal(Move); end;",
        "Get? Put?",
    ),
    ("ByTakesVar", "() begin TakesVar(Last); end;", "Get? Put?"),
    // Other ways in.
    (
        "ByInterface",
        "() var Radio: Interface \"Crane Radio\"; Loud: Codeunit \"Crane Horn\"; begin Radio := Loud; Radio.Send(\"Crane Move\"::Lift); end;",
        "Get",
    ),
    (
        "ByTry",
        "() begin if TrySignal(\"Crane Move\"::Drop) then; end;",
        "Put",
    ),
    (
        "ByEvent",
        "() begin OnMove(\"Crane Move\"::Lift); end;",
        "Get",
    ),
    (
        "ByRun",
        "() begin Codeunit.Run(Codeunit::\"Crane Shift\"); end;",
        "Put",
    ),
    (
        "ByBuild",
        "() begin\n#if OLDYARD\nSignal(\"Crane Move\"::Lift);\n#else\nSignal(\"Crane Move\"::Drop);\n#endif\nend;",
        "Get Put",
    ),
    // An implementation that isn't loaded is not known to exist, as everywhere.
    (
        "ByAnyRadio",
        "(Radio: Interface \"Crane Radio\") begin Radio.Send(\"Crane Move\"::Lift); end;",
        "Get",
    ),
    // `Title` isn't known, so either `Pick` may be meant: not judged, and never "Get" for its 1 (ENG-704).
    (
        "ByOverload",
        "() var Card: Record \"Crane Card\"; begin Pick(1, Card.Title); end;",
        "Get? Put?",
    ),
    // A task runs later, in a session of its own.
    (
        "ByTask",
        "() begin TaskScheduler.CreateTask(Codeunit::\"Crane Shift\", 0); end;",
        "",
    ),
    // Two declarations of the procedure that chooses, or of the one that calls it.
    (
        "ToStandsTwice",
        "() begin StandsTwice(1); end;",
        "Get? Put?",
    ),
    // al-sem reads one build's text of these, and another build sends otherwise.
    (
        "AsksMoreInOne",
        "(Kind: Integer) begin\nif (Kind = 1)\n#if OLDYARD\nor (Kind = 2)\n#endif\nthen PUT; end;",
        "Put?",
    ),
    ("TwoAsksMore", "() begin AsksMoreInOne(2); end;", "Put?"),
    (
        "LeavesLessInOne",
        "(Kind: Integer) begin\nif (Kind = 2)\n#if OLDYARD\nand (Height > 1)\n#endif\nthen exit; PUT; end;",
        "Put?",
    ),
    ("TwoLeavesLess", "() begin LeavesLessInOne(2); end;", "Put?"),
    (
        "AddsInOne",
        "() begin\nOneOrOther(1\n#if OLDYARD\n+ 1\n#endif\n); end;",
        "Get? Put?",
    ),
    (
        "ClosesTwice",
        "() begin\nOneOrOther(\n#if OLDYARD\n1);\n#else\n2);\n#endif\nend;",
        "Get? Put?",
    ),
    // `Lift` is 0 in one build and 1 in the other; `Gear` is declared twice, but the same way.
    (
        "ByMode",
        "() begin OneOrOther(Mode::Lift); end;",
        "Get? Put?",
    ),
    ("ByGear", "() begin OneOrOther(Gear::Lift); end;", "Get"),
    ("ByShape", "() begin Signal(Shape::Lift); end;", "Get? Put?"),
    // A helper that changes the value it is given by `var`, in one build only.
    (
        "MayTurn",
        "(\n#if OLDYARD\nKind: Integer\n#else\nvar Kind: Integer\n#endif\n) begin Kind := 2; end;",
        "",
    ),
    (
        "TurnsThenAsks",
        "(Kind: Integer) begin MayTurn(Kind); if Kind = 2 then PUT; end;",
        "Put?",
    ),
    ("OneIsTurned", "() begin TurnsThenAsks(1); end;", "Put?"),
    (
        "TurnsThenHandsOn",
        "(Kind: Integer) begin MayTurn(Kind); OneOrOther(Kind); end;",
        "Get? Put?",
    ),
    (
        "OneIsHandedOn",
        "() begin TurnsThenHandsOn(1); end;",
        "Get? Put?",
    ),
    // The same with the helper written twice, once per build.
    (
        "TurnsWhole",
        "(Kind: Integer) begin TurnWhole(Kind); OneOrOther(Kind); end;",
        "Get? Put?",
    ),
    (
        "OneIsTurnedWhole",
        "() begin TurnsWhole(1); end;",
        "Get? Put?",
    ),
    // Statements, arms and a label that differ by build.
    (
        "LeavesInOne",
        "(Kind: Integer) begin\n#if OLDYARD\nif Kind = 1 then exit;\n#endif\nPUT; end;",
        "Put?",
    ),
    ("OneLeavesInOne", "() begin LeavesInOne(1); end;", "Put?"),
    (
        "ArmInOne",
        "(Kind: Integer) begin case Kind of\n#if OLDYARD\n1: GET;\n#else\n2: GET;\n#endif\n3: PUT; end; end;",
        "Get? Put?",
    ),
    ("OneInArm", "() begin ArmInOne(1); end;", "Get? Put?"),
    ("TwoInArm", "() begin ArmInOne(2); end;", "Get? Put?"),
    (
        "AsksMode",
        "(Kind: Integer) begin if Kind = Mode::Lift then GET; end;",
        "Get?",
    ),
    ("NoneAsksMode", "() begin AsksMode(0); end;", "Get?"),
    ("OneAsksMode", "() begin AsksMode(1); end;", "Get?"),
    // A label that names a field isn't read here, whether its type differs by build or not.
    (
        "ByField",
        "() var Log: Record \"Crane Log\"; begin Signal(Log.Shape::Lift); end;",
        "Get? Put?",
    ),
    (
        "BySteadyField",
        "() var Log: Record \"Crane Log\"; begin Signal(Log.Move::Lift); end;",
        "Get? Put?",
    ),
    // A variable with two types: its member isn't read here, also where its number is the same.
    (
        "ByGrownWay",
        "() var\n#if OLDYARD\nWay: Option Lift,Drop;\n#else\nWay: Option Lift,Drop,Hold;\n#endif\nbegin OneOrOther(Way::Lift); end;",
        "Get? Put?",
    ),
    // One type in both arms, which hides the global `Gear` with another one.
    (
        "BySameGear",
        "() var\n#if OLDYARD\nGear: Option Lift,Drop;\n#else\nGear: Option Lift,Drop;\n#endif\nbegin OneOrOther(Gear::Lift); end;",
        "Put",
    ),
    // An `#if` in the list of members: which number `Lift` has differs by build (alc 18.0.41 compiles it
    // in a variable, a parameter and a return value). The last of these could be read, as the `#if` stands
    // behind `Lift`, but no such type is read.
    (
        "ByLongerWay",
        "() var Way: Option\n#if OLDYARD\nHold,\n#endif\nDrop,Lift; begin OneOrOther(Way::Lift); end;",
        "Get? Put?",
    ),
    (
        "ByLongerReturn",
        "() Way: Option\n#if OLDYARD\nHold,\n#endif\nDrop,Lift begin OneOrOther(Way::Lift); end;",
        "Get? Put?",
    ),
    (
        "ChoosesByLonger",
        "(Way: Option\n#if OLDYARD\nHold,\n#endif\nDrop,Lift) begin if Way = Way::Lift then GET else PUT; end;",
        "Get? Put?",
    ),
    (
        "OneIsLonger",
        "() begin ChoosesByLonger(1); end;",
        "Get? Put?",
    ),
    (
        "ByWayBefore",
        "() var Way: Option Drop,Lift,\n#if OLDYARD\nHold,\n#endif\nLast; begin OneOrOther(Way::Lift); end;",
        "Get? Put?",
    ),
    // A `#` in a name is no directive.
    (
        "ByNumberedWay",
        "() var Way: Option \"No. #\",Lift; begin OneOrOther(Way::Lift); end;",
        "Get",
    ),
    // A `Gear` of its own, in a nested `#if`, which al-sem doesn't list.
    (
        "ByOwnGear",
        "() var\n#if OLDYARD\n#if OLDGEAR\nGear: Option Lift,Drop;\n#endif\n#endif\nLoad: Integer; begin OneOrOther(Gear::Lift); end;",
        "Get? Put?",
    ),
    // A named return value hides the global `Gear`, whose `Lift` is 1.
    (
        "ByReturnedGear",
        "() Gear: Option Lift,Drop begin OneOrOther(Gear::Lift); end;",
        "Put",
    ),
    (
        "AsksReturnedGear",
        "(Kind: Integer) Gear: Option Lift,Drop begin if Kind = Gear::Lift then GET; end;",
        "Get?",
    ),
    ("NoneAsksGear", "() begin AsksReturnedGear(0); end;", "Get"),
    ("OneAsksGear", "() begin AsksReturnedGear(1); end;", ""),
    // A variable that one build lacks, where the name means something else: a local, a global, and
    // a local with the same global behind it.
    (
        "ByWinch",
        "() var\n#if OLDYARD\nWinch: Option Drop,Lift;\n#endif\nLoad: Integer; begin OneOrOther(Winch::Lift); end;",
        "Get? Put?",
    ),
    (
        "ByHoist",
        "() begin OneOrOther(Hoist::Lift); end;",
        "Get? Put?",
    ),
    (
        "AsksHoist",
        "(Kind: Integer) begin if Kind = Hoist::Lift then GET; end;",
        "Get?",
    ),
    ("NoneAsksHoist", "() begin AsksHoist(0); end;", "Get?"),
    (
        "ByGearBehind",
        "() var\n#if OLDYARD\nGear: Option Drop,Lift;\n#endif\nLoad: Integer; begin OneOrOther(Gear::Lift); end;",
        "Get",
    ),
    // The value changed in one build only.
    (
        "ChangesInOne",
        "(Kind: Integer) begin\n#if OLDYARD\nKind := 2;\n#endif\nif Kind = 1 then GET else PUT; end;",
        "Get? Put?",
    ),
    ("OneChanges", "() begin ChangesInOne(1); end;", "Get? Put?"),
    // A Boolean's condition that differs by build: nothing behind it is certain.
    (
        "WhenHeavyInOne",
        "(Kind: Integer; Heavy: Boolean; Load: Integer) begin\nif Heavy\n#if OLDYARD\nand (Load > 5)\n#endif\nthen OneOrOther(Kind); end;",
        "Get? Put?",
    ),
    (
        "OneIsHeavyInOne",
        "() begin WhenHeavyInOne(1, true, 1); end;",
        "Get? Put?",
    ),
    // An event whose parameters stand in another order in one build.
    ("ByTurnEvent", "() begin OnTurn(1, 2); end;", "Get? Put?"),
    (
        "TurnsInOne",
        "(\n#if OLDYARD\nLoad: Integer; Kind: Integer\n#else\nKind: Integer; Load: Integer\n#endif\n) begin if Kind = 1 then GET; end;",
        "Get?",
    ),
    ("OneTurns", "() begin TurnsInOne(1, 2); end;", "Get?"),
    // A chosen call beside one that only a chance decides.
    (
        "KindAndChance",
        "(Kind: Integer) begin if Kind = 1 then GET; if Random(2) = 1 then PUT; end;",
        "Get? Put?",
    ),
    ("TwoByChance", "() begin KindAndChance(2); end;", "Put?"),
    // A number below zero, a list, and an option by its place.
    (
        "ByMinus",
        "(Kind: Integer) begin if Kind = -1 then GET; end;",
        "Get?",
    ),
    ("MinusOne", "() begin ByMinus(-1); end;", "Get"),
    ("PlusOne", "() begin ByMinus(1); end;", ""),
    (
        "ByList",
        "(Kind: Integer) begin if Kind in [1, 2] then GET; end;",
        "Get?",
    ),
    ("TwoOfList", "() begin ByList(2); end;", "Get"),
    ("ThreeOfList", "() begin ByList(3); end;", ""),
    (
        "ByWay",
        "(Way: Option Lift,Drop) begin if Way = Way::Lift then GET else PUT; end;",
        "Get? Put?",
    ),
    ("SecondWay", "() begin ByWay(1); end;", "Put"),
    // The test in a caller isn't read: no run of `TwoIfOne` sends.
    (
        "OnlyIfOne",
        "(Kind: Integer) begin if Kind = 1 then OneOrOther(Kind); end;",
        "Get? Put?",
    ),
    ("TwoIfOne", "() begin OnlyIfOne(2); end;", "Put"),
    // One method in two arms: each call goes by its own label.
    (
        "SameTwice",
        "(Kind: Integer) begin case Kind of 1: GET; 2: GET; end; end;",
        "Get?",
    ),
    ("TwoOfSame", "() begin SameTwice(2); end;", "Get"),
    ("ThreeOfSame", "() begin SameTwice(3); end;", ""),
    // A `Code` upper-cases what it is given.
    (
        "ByCode",
        "(Word: Code[10]) begin case Word of 'LIFT': GET; 'DROP': PUT; end; end;",
        "Get? Put?",
    ),
    ("LowerLift", "() begin ByCode('lift'); end;", "Get"),
    // Labels: a range isn't read, two in one arm are.
    (
        "RangeFirst",
        "(Kind: Integer) begin case Kind of 1..3: GET; 4: PUT; end; end;",
        "Get? Put?",
    ),
    ("TwoInRange", "() begin RangeFirst(2); end;", "Get?"),
    (
        "FourAfterRange",
        "() begin RangeFirst(4); end;",
        "Get? Put?",
    ),
    (
        "PairFirst",
        "(Kind: Integer) begin case Kind of 1, 2: GET; else PUT; end; end;",
        "Get? Put?",
    ),
    ("TwoOfPair", "() begin PairFirst(2); end;", "Get"),
];

/// What the rows use, with the rows that need an attribute or stand twice.
const REST: &str = r#"
    [TryFunction] local procedure TrySignal(Move: Enum "Crane Move") begin Signal(Move); end;
    [IntegrationEvent(false, false)] local procedure OnMove(Move: Enum "Crane Move") begin end;
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Crane Yard", 'OnMove', '', false, false)] local procedure HearMove(Move: Enum "Crane Move") begin Signal(Move); end;
    [IntegrationEvent(false, false)] local procedure OnTurn(
#if OLDYARD
        Load: Integer; Kind: Integer
#else
        Kind: Integer; Load: Integer
#endif
    ) begin end;
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Crane Yard", 'OnTurn', '', false, false)] local procedure HearTurn(Kind: Integer) begin OneOrOther(Kind); end;
    local procedure Turn(var Move: Enum "Crane Move") begin Move := Last; end;
    local procedure NextMove(): Enum "Crane Move" begin exit(Last); end;
    local procedure Pick(Kind: Integer; Note: Text) CLIENT begin if Kind = 1 then GET; end;
    local procedure Pick(Kind: Integer; Note: Integer) CLIENT begin if Kind = 2 then PUT; end;
#if OLDYARD
    procedure StandsTwice(Kind: Integer) CLIENT begin if Kind = 1 then GET; end;
    procedure CallsTwice() begin Signal("Crane Move"::Lift); end;
#else
    procedure StandsTwice(Kind: Integer) CLIENT begin if Kind = 2 then PUT; end;
    procedure CallsTwice() begin Signal("Crane Move"::Drop); end;
#endif
#if OLDYARD
    local procedure TurnWhole(var Kind: Integer) begin Kind := 2; end;
#else
    local procedure TurnWhole(Kind: Integer) begin Kind := 2; end;
#endif
"#;

/// The findings on [`REST`]'s and the other objects' procedures.
const REST_FOUND: &[(&str, &str)] = &[
    ("TrySignal", "Get? Put?"),
    ("OnMove", "Get? Put?"),
    ("HearMove", "Get? Put?"),
    ("OnTurn", "Get? Put?"),
    ("HearTurn", "Get? Put?"),
    ("StandsTwice", "Get? Put?"),
    ("CallsTwice", "Get? Put?"),
    ("Send", "Get? Put?"),
    ("Pick", "Get? Put?"),
    // Its text can't be read whole.
    ("Wreck", "Get? Put?"),
];

fn yard() -> String {
    let rows: String = (YARD.iter())
        .map(|(name, text, _)| {
            let text = if text.contains("GET") || text.contains("PUT") {
                text.replacen(" begin", " CLIENT begin", 1)
            } else {
                (*text).to_string()
            };
            format!("    procedure {name}{text}\n")
        })
        .collect();
    let calls = |text: &str| {
        text.replace(
            "CLIENT",
            "var Client: HttpClient; Body: HttpContent; Answer: HttpResponseMessage;",
        )
        .replace("GET", "Client.Get('https://example.com/crane', Answer)")
        .replace(
            "PUT",
            "Client.Put('https://example.com/crane', Body, Answer)",
        )
    };
    calls(&format!(
        "enum 50891 \"Crane Move\" {{ value(0; Idle) {{ }} value(1; Lift) {{ }} value(2; Drop) {{ }} }}\n\
         interface \"Crane Radio\" {{ procedure Send(Move: Enum \"Crane Move\"); }}\n\
         codeunit 50892 \"Crane Horn\" implements \"Crane Radio\"\n{{\n    \
         procedure Send(Move: Enum \"Crane Move\") var Yard: Codeunit \"Crane Yard\"; begin Yard.Signal(Move); end;\n}}\n\
         codeunit 50893 \"Crane Shift\"\n{{\n    \
         trigger OnRun() var Yard: Codeunit \"Crane Yard\"; begin Yard.Signal(\"Crane Move\"::Drop); end;\n}}\n\
         enum 50896 \"Crane Turn\" {{ value(0; Lift) {{ }} value(1; Idle) {{ }} }}\n\
         table 50899 \"Crane Log\"\n{{\n    fields\n    {{\n        field(1; Move; Enum \"Crane Move\") {{ }}\n\
         #if OLDYARD\n        field(2; Shape; Enum \"Crane Move\") {{ }}\n\
         #else\n        field(2; Shape; Enum \"Crane Turn\") {{ }}\n\
         #endif\n    }}\n    keys {{ key(PK; Move) {{ }} }}\n}}\n\
         codeunit 50894 \"Crane Yard\"\n{{\n    var Last: Enum \"Crane Move\"; Height: Integer;\n\
         #if OLDYARD\n    Mode: Option Lift,Drop; Gear: Option Drop,Lift; Shape: Enum \"Crane Move\"; Hoist: Option Drop,Lift;\n\
         #else\n    Mode: Option Drop,Lift; Gear: Option Drop,Lift; Shape: Enum \"Crane Turn\";\n\
         #endif\n\n{rows}{REST}}}\n\
         codeunit 50895 \"Crane Pit\"\n{{\n    \
         procedure Wreck() var Yard: Codeunit \"Crane Yard\"; begin Yard.Signal(\"Crane Move\"::Lift); if then ; end;\n}}\n"
    ))
}

fn alsem(args: &[&str]) -> Value {
    let rule = |m: &str| {
        format!(
            "  - {{ id: no-{}, title: t, severity: high, facts: any, when: {{ \
             capability.resourceKind: http, capability.resource.http.method: {m} }} }}\n",
            m.to_lowercase()
        )
    };
    let policy = format!("version: 1\nrules:\n{}{}", rule("Get"), rule("Put"));
    let app = r#"{"id":"50890000-0000-0000-0000-000000001303","name":"Cranes","publisher":"T","version":"1.0.0.0"}"#;
    let t = tempfile::tempdir().unwrap();
    for (name, text) in [
        ("app.json", app),
        ("Yard.al", &yard()),
        ("policy.yaml", &policy),
    ] {
        std::fs::write(t.path().join(name), text).unwrap();
    }
    ask(t.path(), args)
}

fn ask(workspace: &std::path::Path, args: &[&str]) -> Value {
    let out = crate::clean_env::command(env!("CARGO_BIN_EXE_alsem"))
        .current_dir(workspace)
        .args(args)
        .args(["--format", "json", "--deterministic"])
        .output()
        .expect("spawn alsem");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn a_caller_sends_with_the_method_its_value_chooses() {
    let doc = alsem(&["policy", "check", ".", "--policy", "policy.yaml"]);
    let source = yard();
    let mut got: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for f in doc["findings"].as_array().unwrap() {
        let line = f["primaryLocation"]["range"]["startLine"].as_u64().unwrap();
        let text = source.lines().nth(usize::try_from(line).unwrap() - 1);
        let text = text.unwrap();
        let name = match text.split("procedure ").nth(1) {
            Some(name) => name.split('(').next().unwrap(),
            None => "OnRun",
        };
        let method = match f["detector"].as_str().unwrap() {
            "policy-no-get" => "Get",
            "policy-no-put" => "Put",
            other => panic!("{other}"),
        };
        let mark = if f["confidence"]["level"] == "possible" {
            "?"
        } else {
            ""
        };
        got.entry(name.to_string())
            .or_default()
            .push(format!("{method}{mark}"));
    }
    let got: BTreeMap<String, String> = (got.into_iter())
        .map(|(name, mut methods)| {
            methods.sort_unstable();
            (name, methods.join(" "))
        })
        .collect();
    let want: BTreeMap<String, String> = (YARD.iter().map(|r| (r.0, r.2)))
        .chain(REST_FOUND.iter().copied())
        .chain([("OnRun", "Put")])
        .filter(|(_, found)| !found.is_empty())
        .map(|(name, found)| (name.to_string(), found.to_string()))
        .collect();
    let wrong: Vec<String> = (got
        .keys()
        .chain(want.keys())
        .collect::<BTreeSet<_>>()
        .iter())
    .filter(|name| got.get(**name) != want.get(**name))
    .map(|name| format!("{name}: {:?}, not {:?}", got.get(*name), want.get(*name)))
    .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

fn ask_app(files: &[(&str, &str)], args: &[&str]) -> Value {
    let app = r#"{"id":"50890000-0000-0000-0000-000000001316","name":"Slips","publisher":"T","version":"1.0.0.0"}"#;
    let t = tempfile::tempdir().unwrap();
    for (name, text) in files.iter().chain(&[("app.json", app)]) {
        std::fs::write(t.path().join(name), text).unwrap();
    }
    ask(t.path(), args)
}

/// Two enums called `Slip Move`: al-sem tells enums apart by name alone, so no value is certain, also
/// where the enum is written with its namespace. `Dock Turn` stands once.
/// And a `"Dock Turn"::Lift` that in one build is a variable's of the base report, or that names a
/// field of a table's own record, or of the one behind a page or a request page, or a query's column:
/// only an XMLport without such a request page and a codeunit have none (`Flags`: by its kind, with no
/// table at all), and a codeunit with a `TableNo` has them in its `OnRun`. A caller with a nested `#if`
/// among its variables, or a second `var` section (`Piers`) or a go-on of the first (`Jetties`) in an
/// `#if` arm, is refused whole (`Program::once`): its `"Dock Turn"` may be a variable that isn't
/// listed. So `BerthsInFull` stays possible too, though its enum is written in full.
#[test]
fn a_name_that_may_mean_another_enum_chooses_no_method() {
    let hands = r#"namespace Shed;
codeunit 50870 "Slip Hand"
{
    procedure Signal(Move: Enum Harbour."Slip Move") var Client: HttpClient; Answer: HttpResponseMessage; begin if Move = Move::Lift then Client.Get('https://example.com/slip', Answer); end;
    procedure Turn(Move: Enum "Dock Turn") var Client: HttpClient; Answer: HttpResponseMessage; begin if Move = Move::Lift then Client.Get('https://example.com/slip', Answer); end;
    procedure Shove(Kind: Option Drop,Lift) var Client: HttpClient; Answer: HttpResponseMessage; begin if Kind = Kind::Lift then Client.Get('https://example.com/slip', Answer); end;
    procedure Quays() begin Signal(Enum::Quay."Slip Move"::Drop); end;
    procedure Harbours() begin Signal(Enum::Harbour."Slip Move"::Lift); end;
    procedure Turns() begin Turn("Dock Turn"::Lift); end;
    procedure TurnsBack() begin Turn("Dock Turn"::Drop); end;
}
enum 50871 "Dock Turn" { value(0; Drop) { } value(1; Lift) { } }
enum 50872 "Dock Slide" { value(0; Lift) { } value(1; Drop) { } }
report 50873 "Slip List"
{
    protected var
#if OLDSLIP
#if OLDDOCK
        "Dock Turn": Enum "Dock Slide";
#endif
#endif
        Load: Integer;
}
reportextension 50874 "Slip List More" extends "Slip List"
{
    var Hand: Codeunit "Slip Hand";
    procedure Extends() begin Hand.Turn("Dock Turn"::Drop); end;
    procedure ExtendsInFull() begin Hand.Turn(Enum::"Dock Turn"::Drop); end;
}
report 50889 "Slip Roll"
{
    protected var
#if OLDSLIP
        "Dock Turn": Option Lift,Drop;
#endif
        Load: Integer;
}
reportextension 50890 "Slip Roll More" extends "Slip Roll"
{
    var Hand: Codeunit "Slip Hand";
    procedure Rolls() begin Hand.Shove("Dock Turn"::Drop); end;
}
codeunit 50877 "Slip Berth"
{
    var
#if OLDSLIP
#if OLDDOCK
        "Dock Turn": Enum "Dock Slide";
#endif
#endif
        Hand: Codeunit "Slip Hand";
    procedure Berths() begin Hand.Turn("Dock Turn"::Drop); end;
    procedure BerthsInFull() begin Hand.Turn(Enum::"Dock Turn"::Drop); end;
}
codeunit 50883 "Slip Plank"
{
    procedure Planks() var
#if OLDSLIP
#if OLDDOCK
        "Dock Turn": Enum "Dock Slide";
#endif
#endif
        Hand: Codeunit "Slip Hand"; begin Hand.Turn("Dock Turn"::Drop); end;
}
codeunit 50884 "Slip Pier"
{
    var
        Hand: Codeunit "Slip Hand";
#if OLDSLIP
        Cable: Integer;
    var
        "Dock Turn": Enum "Dock Slide";
    procedure Moors() begin end;
#endif
    procedure Piers() begin Hand.Turn("Dock Turn"::Drop); end;
}
codeunit 50892 "Slip Jetty"
{
    var
        Hand: Codeunit "Slip Hand";
#if OLDSLIP
        Cable: Integer;
#if OLDDOCK
        "Dock Turn": Enum "Dock Slide";
    procedure Moors() begin end;
#endif
#endif
    procedure Jetties() begin Hand.Turn("Dock Turn"::Drop); end;
}
table 50878 "Slip Load"
{
    fields { field(1; Mark; Integer) { } field(2; "Dock Turn"; Enum "Dock Slide") { } }
    keys { key(PK; Mark) { } }
    var Hand: Codeunit "Slip Hand";
    procedure Loads() begin Hand.Turn("Dock Turn"::Drop); end;
    procedure LoadsInFull() begin Hand.Turn(Enum::"Dock Turn"::Drop); end;
}
page 50879 "Slip Counter"
{
#if OLDSLIP
    SourceTable = "Slip Load";
#endif
    var Hand: Codeunit "Slip Hand";
    procedure Counts() begin Hand.Turn("Dock Turn"::Drop); end;
    procedure CountsInFull() begin Hand.Turn(Enum::"Dock Turn"::Drop); end;
}
table 50880 "Slip Tide" { fields { field(1; Mark; Integer) { } } keys { key(PK; Mark) { } } }
page 50881 "Slip Swap"
{
#if OLDSLIP
    SourceTable = "Slip Load";
#else
    SourceTable = "Slip Tide";
#endif
    var Hand: Codeunit "Slip Hand";
    procedure Swaps() begin Hand.Turn("Dock Turn"::Drop); end;
    procedure SwapsInFull() begin Hand.Turn(Enum::"Dock Turn"::Drop); end;
}
report 50882 "Slip Round"
{
    requestpage { SourceTable = "Slip Load"; }
    var Hand: Codeunit "Slip Hand";
    procedure Rounds() begin Hand.Turn("Dock Turn"::Drop); end;
    procedure RoundsInFull() begin Hand.Turn(Enum::"Dock Turn"::Drop); end;
}
query 50885 "Slip Ask"
{
    elements { dataitem(Cargo; "Slip Load") { column(Mark; Mark) { } } }
    var Hand: Codeunit "Slip Hand";
    procedure Asks() begin Hand.Turn("Dock Turn"::Drop); end;
    procedure AsksInFull() begin Hand.Turn(Enum::"Dock Turn"::Drop); end;
}
page 50886 "Slip Flag"
{
    var Hand: Codeunit "Slip Hand";
    procedure Flags() begin Hand.Turn("Dock Turn"::Drop); end;
    procedure FlagsInFull() begin Hand.Turn(Enum::"Dock Turn"::Drop); end;
}
xmlport 50887 "Slip Port"
{
    schema { textelement(Root) { } }
    var Hand: Codeunit "Slip Hand";
    procedure Ports() begin Hand.Turn("Dock Turn"::Lift); end;
    procedure PortsBack() begin Hand.Turn("Dock Turn"::Drop); end;
}
xmlport 50888 "Slip Port Asked"
{
    schema { textelement(Root) { } }
    requestpage { SourceTable = "Slip Load"; }
    var Hand: Codeunit "Slip Hand";
    procedure PortsAsked() begin Hand.Turn("Dock Turn"::Drop); end;
}
codeunit 50891 "Slip Run"
{
    TableNo = "Slip Load";
    trigger OnRun() var Hand: Codeunit "Slip Hand"; begin Hand.Turn("Dock Turn"::Drop); end;
}
"#;
    let files = [
        ("Hand.al", hands),
        (
            "Harbour.al",
            "namespace Harbour;\nenum 50875 \"Slip Move\" { value(0; Drop) { } value(1; Lift) { } }\n",
        ),
        (
            "Quay.al",
            "namespace Quay;\nenum 50876 \"Slip Move\" { value(0; Lift) { } value(1; Drop) { } }\n",
        ),
        (
            "policy.yaml",
            "version: 1\nrules:\n  - { id: no-get, title: t, severity: high, facts: any, when: { \
             capability.resourceKind: http, capability.resource.http.method: Get } }\n",
        ),
    ];
    let doc = ask_app(&files, &["policy", "check", ".", "--policy", "policy.yaml"]);
    let mut got = BTreeMap::new();
    for f in doc["findings"].as_array().unwrap() {
        let line = f["primaryLocation"]["range"]["startLine"].as_u64().unwrap();
        let text = hands.lines().nth(usize::try_from(line).unwrap() - 1);
        let name = text.unwrap().split("procedure ").nth(1).unwrap_or("OnRun");
        let sure = f["confidence"]["level"] != "possible";
        got.insert(name.split('(').next().unwrap(), sure);
    }
    let want = BTreeMap::from([
        ("Signal", false),
        ("Turn", false),
        ("Shove", false),
        ("OnRun", false),
        ("Rolls", false),
        ("Quays", false),
        ("Harbours", false),
        ("Turns", true),
        ("Extends", false),
        ("Berths", false),
        ("BerthsInFull", false),
        ("Planks", false),
        ("Piers", false),
        ("Jetties", false),
        ("Loads", false),
        ("Counts", false),
        ("Swaps", false),
        ("Rounds", false),
        ("Asks", false),
        ("Flags", false),
        ("Ports", true),
        ("PortsAsked", false),
    ]);
    assert_eq!(got, want);
}

/// `prove` reads labels in the same place: a named return value by its own type. A variable that some
/// build lacks keeps its value, and what the routine declares without its being listed isn't seen.
#[test]
fn prove_reads_a_label_by_what_it_stands_for() {
    let text = r#"table 50880 "Slip Load" { fields { field(1; Mark; Integer) { } field(2; "Slip Turn"; Enum "Slip Slide") { } } keys { key(PK; Mark) { } } }
enum 50884 "Slip Turn" { value(0; Drop) { } value(1; Lift) { } }
enum 50885 "Slip Slide" { value(0; Lift) { } value(1; Drop) { } }
codeunit 50881 "Slip Winch"
{
    var
#if OLDSLIP
        Hoist: Option Drop,Lift;
#endif
        Gear: Option Drop,Lift;
    procedure Pull(Kind: Integer) var Load: Record "Slip Load"; begin if Kind = 0 then Load.Insert(); end;
    procedure Returned() Gear: Option Lift,Drop begin Pull(Gear::Lift); end;
    procedure ReturnedLow() Gear: Option Lift,Drop begin Pull(Gear::Drop); end;
    procedure Plain() begin Pull(Gear::Lift); end;
    procedure PlainLow() begin Pull(Gear::Drop); end;
    procedure Given(Gear: Option Lift,Drop) begin Pull(Gear::Lift); end;
    procedure Own() var Gear: Option Lift,Drop; begin Pull(Gear::Lift); end;
    procedure InOneBuild() begin Pull(Hoist::Lift); end;
#if OLDSLIP
    procedure InItsBuild() begin Pull(Hoist::Lift); end;
#endif
    procedure Shift(Turn: Enum "Slip Turn") var Load: Record "Slip Load"; begin if Turn = Turn::Drop then Load.Insert(); end;
    procedure Shifts() begin Shift("Slip Turn"::Lift); end;
    procedure OwnNested()
    var
#if OLDSLIP
#if OLDDOCK
        Gear: Option Lift,Drop;
#endif
#endif
        Load: Integer;
    begin Pull(Gear::Lift); end;
    procedure OtherNested()
    var
#if OLDSLIP
#if OLDDOCK
        Cable: Option Lift,Drop;
#endif
#endif
        Load: Integer;
    begin Pull(Gear::Lift); end;
    procedure SwingsGear()
    var
#if OLDSLIP
#if OLDDOCK
        Cable: Integer;
#endif
#endif
        Load: Integer;
    begin Pull(Gear::Lift); end;
    procedure OwnInOneBuild()
    var
#if OLDSLIP
#if OLDDOCK
        Cable: Integer;
#endif
        Winch: Option Drop,Lift;
#endif
        Load: Integer;
    begin Pull(Winch::Lift); end;
    procedure ReturnedNested() Gear: Option Lift,Drop
    var
#if OLDSLIP
#if OLDDOCK
        Cable: Integer;
#endif
#endif
        Load: Integer;
    begin Pull(Gear::Drop); end;
    procedure Grown()
    var
#if OLDSLIP
        Way: Option Lift,Drop;
#else
        Way: Option Lift,Drop,Hold;
#endif
    begin Pull(Way::Drop); end;
    procedure Swapped()
    var
#if OLDSLIP
        Way: Option Drop,Lift;
#else
        Way: Option Lift,Drop;
#endif
    begin Pull(Way::Lift); end;
    procedure SplitBody()
#if OLDSLIP
    var
        Gear: Option Lift,Drop;
    begin
        Pull(Gear::Lift);
    end;
#else
    begin
        Pull(Gear::Lift);
    end;
#endif
    procedure ReturnsByBuild() Gear:
#if OLDSLIP
        Option Lift,Drop
#else
        Option Drop,Lift
#endif
    begin Pull(Gear::Lift); end;
    procedure NamedByBuild()
#if OLDSLIP
        Load: Integer
#else
        Gear: Option Lift,Drop
#endif
    begin Pull(Gear::Lift); end;
}
page 50882 "Slip Desk"
{
    SourceTable = "Slip Load";
    var Winch: Codeunit "Slip Winch";
    procedure Always() begin Winch.Shift("Slip Turn"::Lift); end;
}
page 50883 "Slip Counter"
{
#if OLDSLIP
    SourceTable = "Slip Load";
#endif
    var Winch: Codeunit "Slip Winch";
    procedure InOne() begin Winch.Shift("Slip Turn"::Lift); end;
}
"#;
    let roots = r#"{"version":1,"roots":[]}"#;
    // On `Slip Desk` the label is the field's, of the other enum. The last six are read by one build
    // (ENG-1313): right for the first five would be `yes`.
    let want = [
        ("Slip Winch::Returned", "yes"),
        ("Slip Winch::ReturnedLow", "no"),
        ("Slip Winch::Plain", "no"),
        ("Slip Winch::PlainLow", "yes"),
        ("Slip Winch::Given", "yes"),
        ("Slip Winch::Own", "yes"),
        ("Slip Winch::InItsBuild", "no"),
        ("Slip Winch::Shifts", "no"),
        ("Slip Winch::InOneBuild", "no"),
        ("Slip Winch::OtherNested", "no"),
        ("Slip Winch::SwingsGear", "no"),
        ("Slip Winch::OwnInOneBuild", "no"),
        ("Slip Winch::ReturnedNested", "no"),
        ("Slip Winch::Grown", "no"),
        ("Slip Desk::Always", "yes"),
        ("Slip Winch::Swapped", "no"),
        ("Slip Winch::OwnNested", "no"),
        ("Slip Winch::SplitBody", "no"),
        ("Slip Winch::ReturnsByBuild", "no"),
        ("Slip Winch::NamedByBuild", "no"),
        ("Slip Counter::InOne", "yes"),
    ]
    .map(|(routine, answer)| (routine, answer.to_string()));
    let files = [("Slip.al", text), ("roots.config.json", roots)];
    let got = want.clone().map(|(routine, _)| {
        let doc = ask_app(&files, &["prove", ".", routine, "writes-table:Slip Load"]);
        let answer = doc["payload"]["result"]["answer"].as_str();
        (routine, answer.unwrap_or("none").to_string())
    });
    assert_eq!(got, want);
}

/// The path under a row is one that passes the row's value, also where a call with another value is
/// nearer (`DropsAndLifts`) or stands beside it (`LiftsIfLight`).
#[test]
fn a_digest_leads_over_the_call_that_passes_the_value() {
    let digest = |name: &str| {
        let routine = format!("Crane Yard::{name}");
        let doc = alsem(&["digest", ".", "--schema", "2", "--routine", &routine]);
        let mut paths: BTreeMap<String, Vec<Vec<(String, String)>>> = BTreeMap::new();
        for e in doc["payload"]["entries"][0]["effects"].as_array().unwrap() {
            if e["type"] == "HTTP" {
                let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
                let hop = |h: &Value| (text(&h["toDisplay"]), text(&h["callsiteId"]));
                let path = |p: &Value| p.as_array().unwrap().iter().map(hop).collect();
                let all = e["viaPaths"].as_array().unwrap().iter().map(path);
                (paths.entry(text(&e["detail"]["method"])).or_default()).extend(all);
            }
        }
        paths
    };
    let names = |paths: &[Vec<(String, String)>]| -> Vec<Vec<String>> {
        let name = |p: &Vec<(String, String)>| p.iter().map(|h| h.0.clone()).collect();
        paths.iter().map(name).collect()
    };
    let far = digest("DropsAndLifts");
    assert_eq!(names(&far["Get"]), [["Lifts", "Signal"]]);
    assert_eq!(names(&far["Put"]), [["Signal"]]);
    let beside = digest("LiftsIfLight");
    assert_eq!(names(&beside["Get"]), [["Signal"]]);
    assert_eq!(names(&beside["Put"]), [["Signal"]]);
    assert_ne!(beside["Get"], beside["Put"], "each has its own call");
}

/// The detectors that look for HTTP calls follow the passed value too: 1 posts, 3 sends nothing.
/// Discrimination: with no method chosen, the routines that pass 3 are found as well.
#[test]
fn detectors_follow_the_value_that_is_passed() {
    let app = r#"{"id":"50890000-0000-0000-0000-000000001315","name":"Hoist","publisher":"T","version":"1.0.0.0"}"#;
    let text = r#"codeunit 50887 "Hoist Desk"
{
    procedure Pick(Kind: Integer) var Client: HttpClient; Body: HttpContent; Answer: HttpResponseMessage; begin if Kind = 1 then Client.Post('https://example.com/crane', Body, Answer); end;
    local procedure HandsOne() begin Pick(1); end;
    local procedure HandsThree() begin Pick(3); end;
    procedure SavesOne() begin HandsOne(); Commit(); end;
    procedure SavesThree() begin HandsThree(); Commit(); end;
    procedure LoopsOne() var N: Integer; begin for N := 1 to 5 do HandsOne(); end;
    procedure LoopsThree() var N: Integer; begin for N := 1 to 5 do HandsThree(); end;
    procedure LoopsItself() var N: Integer; begin for N := 1 to 5 do Pick(3); end;
}"#;
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("app.json"), app).unwrap();
    std::fs::write(t.path().join("Hoist.al"), text).unwrap();
    let mut wrong: Vec<String> = Vec::new();
    // Not `d51`: it only looks at a request that stands in the routine itself.
    for (detector, verb) in [("d47-io-unsafe-txn", "Saves"), ("d48-io-in-loop", "Loops")] {
        let doc = ask(t.path(), &["analyze", ".", "--detector", detector]);
        let found = doc["payload"]["findings"].as_array().unwrap();
        let has = |name: String| {
            let mut causes = found.iter().map(|f| f["rootCause"].as_str().unwrap());
            causes.any(|c| c.contains(&name))
        };
        let got = ["One", "Three", "Itself"].map(|n| has(format!("{verb}{n}")));
        // `d48` doesn't read the value of the call that leads into the choosing procedure.
        if got != [true, false, verb == "Loops"] {
            wrong.push(format!("{detector}: {got:?} {found:#?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The shortest path is found behind more longer ones than `digest` keeps (256).
#[test]
fn a_digest_finds_the_shortest_path_behind_many_longer_ones() {
    let app = r#"{"id":"50890000-0000-0000-0000-000000001314","name":"Queue","publisher":"T","version":"1.0.0.0"}"#;
    // So the call of `Quick` is number 999 from 0: the last one, sorted as a number or as text.
    let detours: String = (1..=999)
        .map(|n| format!("    procedure Detour{n}(Kind: Integer) begin Slow(Kind); end;\n"))
        .collect();
    let calls: String = (1..=999).map(|n| format!("Detour{n}(1); ")).collect();
    let text = format!(
        "codeunit 50888 \"Long Queue\"\n{{\n\
         {detours}    procedure Slow(Kind: Integer) begin Ends(Kind); end;\n    \
         procedure Quick(Kind: Integer) begin Ends(Kind); end;\n    \
         procedure Ends(Kind: Integer) var Client: HttpClient; Answer: HttpResponseMessage; begin \
         if Kind = 1 then Client.Get('https://example.com/crane', Answer); end;\n    \
         procedure Waits() begin {calls}Quick(1); end;\n}}\n"
    );
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("app.json"), app).unwrap();
    std::fs::write(t.path().join("Queue.al"), text).unwrap();
    let args = ["digest", ".", "--schema", "2", "--routine"];
    let doc = ask(t.path(), &[&args[..], &["Long Queue::Waits"]].concat());
    let effects = doc["payload"]["entries"][0]["effects"].as_array().unwrap();
    let http: Vec<&Value> = effects.iter().filter(|e| e["type"] == "HTTP").collect();
    assert_eq!(http.len(), 1);
    let paths = http[0]["viaPaths"].as_array().unwrap().iter();
    let names: Vec<Vec<&str>> = paths
        .map(|p| (p.as_array().unwrap().iter()).filter_map(|h| h["toDisplay"].as_str()))
        .map(Iterator::collect)
        .collect();
    assert_eq!(names, [["Quick", "Ends"]]);
}

/// `yard` as an app of its own, and `boss` as one that needs it (folder `boss`).
fn two_apps(yard: &str, boss: &str) -> tempfile::TempDir {
    let app = |n: u8, needs: &str| {
        format!(
            r#"{{"id":"50890000-0000-0000-0000-00000000131{n}","name":"Far {n}","publisher":"T","version":"1.0.0.0","dependencies":[{needs}]}}"#
        )
    };
    let needs = r#"{"id":"50890000-0000-0000-0000-000000001311","name":"Far 1","publisher":"T","version":"1.0.0.0"}"#;
    let t = tempfile::tempdir().unwrap();
    for (name, text) in [
        ("yard/app.json", app(1, "").as_str()),
        ("yard/Yard.al", yard),
        ("boss/app.json", app(2, needs).as_str()),
        ("boss/Boss.al", boss),
        (
            "boss/al-sem.dependencies.json",
            r#"{"sources":["../yard"]}"#,
        ),
    ] {
        let path = t.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    t
}

/// A call that the value rules out says nothing about the writes and commits around it: they read as
/// in the same procedure without that call.
/// Discrimination: with the ruled-out calls among the rows that the ordering sees (`digest_one_root`),
/// `EndsNone` has another label than `Ends`.
#[test]
fn a_ruled_out_call_changes_nothing_around_it() {
    const YARD: &str = r#"codeunit 50897 "Tide Yard"
{
    procedure Sign(Kind: Integer) var Client: HttpClient; Answer: HttpResponseMessage; begin if Kind = 1 then Client.Get('https://example.com/tide', Answer); end;
    procedure Relay(Kind: Integer) begin Sign(Kind); end;
}"#;
    const DESK: &str = r#"codeunit 50898 "Tide Desk"
{
    var Yard: Codeunit "Tide Yard";
    procedure Hoist(Kind: Integer; Link: Text) var Client: HttpClient; Body: HttpContent; Answer: HttpResponseMessage; begin case Kind of 1: Client.Get(Link, Answer); 2: Client.Put(Link, Body, Answer); end; end;
    procedure Ends() begin Commit(); end;
    procedure EndsNone(Link: Text) begin Hoist(3, Link); Commit(); end;
    procedure EndsSends(Link: Text) begin Hoist(1, Link); Commit(); end;
    procedure FarNone() begin Yard.Relay(3); Commit(); end;
    procedure FarSends() begin Yard.Relay(1); Commit(); end;
    procedure DeepNone() begin Deep3(); Commit(); end;
    procedure DeepSends() begin Deep1(); Commit(); end;
    local procedure Deep3() begin Yard.Relay(3); end;
    local procedure Deep1() begin Yard.Relay(1); end;
    procedure Stores() var Log: Record "Tide Log"; begin Log.Insert(); Commit(); end;
    procedure StoresNone(Link: Text) var Log: Record "Tide Log"; begin Log.Insert(); Hoist(3, Link); Commit(); end;
    procedure StoresSends(Link: Text) var Log: Record "Tide Log"; begin Log.Insert(); Hoist(1, Link); Commit(); end;
    procedure LoopsNone(Link: Text) var Log: Record "Tide Log"; I: Integer; begin Log.Insert(); for I := 1 to 3 do Turn3(Link); Commit(); end;
    procedure LoopsSends(Link: Text) var Log: Record "Tide Log"; I: Integer; begin Log.Insert(); for I := 1 to 3 do Turn1(Link); Commit(); end;
    local procedure Turn3(Link: Text) begin Hoist(3, Link); end;
    local procedure Turn1(Link: Text) begin Hoist(1, Link); end;
    procedure Mixed(Link: Text) begin Yard.Relay(3); Hoist(3, Link); Hoist(1, Link); Commit(); end;
}
table 50899 "Tide Log" { fields { field(1; Id; Integer) { } } }"#;
    let t = two_apps(YARD, DESK);
    let labels = |name: &str| -> Vec<String> {
        let routine = format!("Tide Desk::{name}");
        let args = ["digest", ".", "--schema", "2", "--routine", &routine];
        let doc = ask(&t.path().join("boss"), &args);
        let effects = doc["payload"]["entries"][0]["effects"].as_array().unwrap();
        let ids: Vec<&Value> = (effects.iter())
            .filter(|e| e["literalUnreachable"] != true)
            .map(|e| &e["factId"])
            .collect();
        let mut got = Vec::new();
        for e in effects {
            for g in e["scopedGuarantees"].as_array().into_iter().flatten() {
                for key in ["ioOccurrenceId", "commitOccurrenceId", "writeOccurrenceId"] {
                    let named = g.get(key).is_none_or(|id| ids.contains(&id));
                    assert!(named, "{name}, {key} names no row: {doc}");
                }
            }
            if e["type"] == "COMMIT" || e["type"] == "DB_INSERT" {
                got.push(format!("{}: {}", e["type"], e["guarantees"]));
            }
        }
        got
    };
    for (plain, with_a_call) in [
        ("Ends", ["Ends", "Far", "Deep"].as_slice()),
        ("Stores", ["Stores", "Loops"].as_slice()),
    ] {
        let want = labels(plain);
        assert!(!want.is_empty(), "{plain}");
        for name in with_a_call {
            assert_eq!(labels(&format!("{name}None")), want, "{name}None");
            assert_ne!(labels(&format!("{name}Sends")), want, "{name}Sends");
        }
    }
    for (name, before_commit) in [("EndsSends", true), ("EndsNone", false)] {
        let got = labels(name).join(" ");
        assert_eq!(
            got.contains("EXTERNAL_IO_BEFORE_COMMIT"),
            before_commit,
            "{got}"
        );
    }
    assert_eq!(labels("Mixed"), labels("EndsSends"));
}

/// `Keep` and `KeepAndRelay` write the same table, and one row, at the nearer call, stands for both. So
/// the calls into the other app that `digest` counts are a lower bound, and a call that the value rules
/// out doesn't make them exact. (Each result is used, so that no call may raise an error, whose row
/// would count.)
/// Discrimination: with the ruled-out calls among the rows given to `entry_points_partial`, `Twice` has
/// no "at least".
#[test]
fn a_ruled_out_call_leaves_a_lower_bound() {
    const YARD: &str = r#"codeunit 50897 "Ebb Yard"
{
    procedure Relay(Kind: Integer) begin Sign(Kind); end;
    local procedure Sign(Kind: Integer) var Client: HttpClient; Answer: HttpResponseMessage; begin if Kind = 1 then if Client.Get('https://example.com/ebb', Answer) then; end;
    procedure Keep() var Mark: Record "Ebb Mark"; begin if Mark.Insert() then; end;
    procedure KeepAndRelay(Kind: Integer) begin Keep(); Relay(Kind); end;
}
table 50896 "Ebb Mark" { fields { field(1; Id; Integer) { } } }"#;
    const DESK: &str = r#"codeunit 50898 "Ebb Desk"
{
    var Yard: Codeunit "Ebb Yard";
    procedure Once() begin Yard.Keep(); end;
    procedure Twice() begin Yard.Keep(); Further(); end;
    local procedure Further() begin Yard.KeepAndRelay(3); end;
}"#;
    let t = two_apps(YARD, DESK);
    for (name, bound) in [("Once", false), ("Twice", true)] {
        let routine = format!("Ebb Desk::{name}");
        let args = ["digest", ".", "--detail", "--routine", &routine];
        let doc = ask(&t.path().join("boss"), &args);
        let calls = &doc["payload"]["entries"][0]["summary"]["dependencyCalls"];
        assert_eq!(calls["count"], 1, "{name}: {calls}");
        assert_eq!(calls["atLeast"] == true, bound, "{name}: {calls}");
    }
}

/// Where the choosing procedure is in another app, `digest` lists the procedures of that app over
/// which the routine sends, and no other: `Sign` and `Relay` choose and send nothing with 3,
/// `Always` also sends with `Get` whatever it is given. Such a row never names a method.
#[test]
fn a_digest_enters_another_app_where_the_value_picks_the_method() {
    const YARD: &str = r#"codeunit 50897 "Far Yard"
{
    procedure Sign(Kind: Integer) var Client: HttpClient; Body: HttpContent; Answer: HttpResponseMessage; begin case Kind of 1: Client.Get('https://example.com/crane', Answer); 2: Client.Put('https://example.com/crane', Body, Answer); end; end;
    procedure Relay(Kind: Integer) begin Sign(Kind); end;
    procedure Always(Kind: Integer) var Client: HttpClient; Answer: HttpResponseMessage; begin Sign(Kind); Client.Get('https://example.com/crane', Answer); end;
    procedure Announce(Kind: Integer) begin OnAnnounce(Kind); end;
    [IntegrationEvent(false, false)] procedure OnAnnounce(Kind: Integer) begin end;
}"#;
    const BOSS: &str = r#"codeunit 50898 "Far Boss"
{
    var Yard: Codeunit "Far Yard";
    procedure SignsThenRelays() begin Yard.Sign(1); Yard.Relay(2); end;
    procedure SignsNotRelays() begin Yard.Sign(1); Yard.Relay(3); end;
    procedure RelaysNotSigns() begin Yard.Sign(3); Yard.Relay(1); end;
    procedure SignsAndAlways() begin Yard.Sign(2); Yard.Always(3); end;
    procedure SignsNothing() begin Yard.Sign(3); end;
    procedure OverOwn() begin Own(2); Yard.Relay(1); end;
    local procedure Own(Kind: Integer) begin Yard.Sign(Kind); end;
    procedure OverHalf() begin Half(3); end;
    local procedure Half(Kind: Integer) begin Yard.Sign(Kind); Yard.Relay(1); end;
    procedure SignsSecond()
    begin
        Yard.Sign(3);
        Yard.Sign(1); // sends
    end;
    procedure Announces() begin Yard.Announce(1); end;
    procedure AnnouncesAndHears() begin Yard.Announce(1); HearAnnounce(3); end;
    procedure AnnouncesAndWalks() begin Yard.Announce(1); Walk(1); end;
    local procedure Walk(Kind: Integer) begin WalkOn(Kind); end;
    local procedure WalkOn(Kind: Integer) begin WalkFar(Kind); end;
    local procedure WalkFar(Kind: Integer) begin HearAnnounce(Kind); end;
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Far Yard", 'OnAnnounce', '', false, false)] local procedure HearAnnounce(Kind: Integer) var Client: HttpClient; Answer: HttpResponseMessage; begin if Kind = 1 then Client.Get('https://example.com/crane', Answer); end;
}"#;
    let t = two_apps(YARD, BOSS);
    for (name, want) in [
        ("SignsThenRelays", vec!["Relay", "Sign"]),
        // `never`: a way that sends nothing. The step that names it doesn't follow a value through
        // `Relay`, so that way isn't listed at all.
        ("SignsNotRelays", vec!["Sign"]),
        ("RelaysNotSigns", vec!["Relay", "Sign never"]),
        ("SignsAndAlways", vec!["Always", "Sign"]),
        ("SignsNothing", vec!["Sign never"]),
        ("OverOwn", vec!["Relay", "Sign"]),
        ("Own", vec!["Sign"]),
        // `Half` hands 3 on to `Sign`, which sends nothing with it.
        ("OverHalf", vec!["Relay", "Sign never"]),
        ("SignsSecond", vec!["Sign", "Sign never"]),
        ("Announces", vec!["Announce"]),
        // Its own call sends nothing, so the row of `HearAnnounce` has no path: the one that sends
        // leads through the other app.
        ("AnnouncesAndHears", vec!["Announce", "own, without a path"]),
        // A longer way of its own sends too, and that one can be shown.
        ("AnnouncesAndWalks", vec!["Announce", "own"]),
    ] {
        let routine = format!("Far Boss::{name}");
        // Version 2 keeps the procedure entered in the row; later ones have a table for it.
        let args = ["digest", ".", "--schema", "2", "--routine", &routine];
        let doc = ask(&t.path().join("boss"), &args);
        let mut got = Vec::new();
        for e in doc["payload"]["entries"][0]["effects"].as_array().unwrap() {
            if e["type"] == "HTTP" {
                let entry = match e["detail"]["boundary"].as_str() {
                    Some(entry) => entry.rsplit("::").next().unwrap(),
                    None if e["viaPaths"].as_array().unwrap().is_empty() => "own, without a path",
                    None => "own",
                };
                let never = e["literalUnreachable"] == true;
                got.push(format!("{entry}{}", if never { " never" } else { "" }));
                if name == "SignsSecond" && !never {
                    let sends = BOSS.lines().position(|l| l.ends_with("// sends")).unwrap() + 1;
                    assert_eq!(e["evidence"]["line"], sends, "{doc}");
                }
            }
        }
        got.sort_unstable();
        assert_eq!(got, want, "{name}: {doc}");
    }
}

/// `digest` says the same, still leads to the `HttpClient` call, and marks (`never`) the calls that
/// the value rules out.
#[test]
fn a_digest_has_the_chosen_method_only() {
    for (name, want) in [
        ("Lifts", ["Get", "Put? never"]),
        ("DropsFarBelow", ["Get? never", "Put"]),
        ("Idles", ["Get? never", "Put? never"]),
        ("ByVariable", ["Get?", "Put?"]),
        ("SureAndMaybe", ["Get", "Put?"]),
    ] {
        let routine = format!("Crane Yard::{name}");
        let doc = alsem(&["digest", ".", "--detail", "--routine", &routine]);
        let mut got = Vec::new();
        for x in doc["payload"]["entries"][0]["effects"].as_array().unwrap() {
            let e = &doc["payload"]["effects"][x["effect"].as_str().unwrap()];
            if e["type"] == "HTTP" {
                let method = e["detail"]["method"].as_str().unwrap();
                let possible = e["detail"]["possible"] == "true";
                let mark = if possible { "?" } else { "" };
                let never = x["status"] == "literal-dead";
                let never = if never { " never" } else { "" };
                got.push(format!("{method}{mark}{never}"));
            }
        }
        got.sort_unstable();
        assert_eq!(got, want, "{name}: {doc}");
    }
}

/// ENG-1331 lists every call with a method, wherever its URL comes from; the value that is passed still
/// decides about each one, and one that it rules out is still named as such. (Each program above has
/// one URL per method.)
/// Discrimination: with the kept call's URL in the search again (`reconstruct_site_witnesses`),
/// `HoistsAndWeighs` lists one call; with no value asked (`sends` answers `None`), its `Get` in
/// `Hoist` is only possible. With no call for a method that has no fact (`ruled_out` in
/// `digest_one_root`), its `Put` is missing; with no such row beside a fact, the `Get` in `Hoist` of
/// `DropsAndWeighs` is.
#[test]
fn a_digest_judges_each_call_with_a_method_by_itself() {
    let quay = r#"codeunit 50890 "Slip Quay"
{
    procedure Hoist(Kind: Integer; Link: Text) var Client: HttpClient; Body: HttpContent; Answer: HttpResponseMessage; begin case Kind of 1: Client.Get(Link, Answer); 2: Client.Put(Link, Body, Answer); end; end;
    procedure Weigh() var Client: HttpClient; Answer: HttpResponseMessage; begin Client.Get('https://example.com/scale', Answer); end;
    procedure Pass() begin Weigh(); end;
    procedure HoistsAndWeighs(Link: Text) begin Hoist(1, Link); Pass(); end;
    procedure WeighsAndHoists(Link: Text) begin Weigh(); Hoist(1, Link); end;
    procedure DropsAndWeighs(Link: Text) begin Hoist(2, Link); Pass(); end;
    procedure WeighsAndDrops(Link: Text) begin Weigh(); Hoist(2, Link); end;
    procedure MaybeAndWeighs(Kind: Integer; Link: Text) begin Hoist(Kind, Link); Pass(); end;
    procedure SendsAndDrops(Link: Text) var Client: HttpClient; Answer: HttpResponseMessage; begin Client.Get('https://example.com/scale', Answer); Hoist(2, Link); end;
}
"#;
    let hoists = ["Get in Hoist", "Get in Weigh", "Put? in Hoist never"];
    let drops = ["Get in Weigh", "Get? in Hoist never", "Put in Hoist"];
    for (name, want) in [
        ("HoistsAndWeighs", hoists),
        ("WeighsAndHoists", hoists),
        ("DropsAndWeighs", drops),
        ("WeighsAndDrops", drops),
        (
            "MaybeAndWeighs",
            ["Get in Weigh", "Get? in Hoist", "Put? in Hoist"],
        ),
        // A `Get` of its own says nothing about the one in `Hoist`.
        (
            "SendsAndDrops",
            [
                "Get in SendsAndDrops",
                "Get? in Hoist never",
                "Put in Hoist",
            ],
        ),
    ] {
        let routine = format!("Slip Quay::{name}");
        let args = ["digest", ".", "--detail", "--routine", &routine];
        let doc = ask_app(&[("Quay.al", quay)], &args);
        let entries = doc["payload"]["entries"][0]["effects"].as_array().unwrap();
        let mut got: Vec<String> = (entries.iter())
            .map(|x| (&doc["payload"]["effects"][x["effect"].as_str().unwrap()], x))
            .filter(|(e, _)| e["type"] == "HTTP")
            .map(|(e, x)| {
                let line = usize::try_from(e["evidence"]["line"].as_u64().unwrap()).unwrap();
                let text = quay.lines().nth(line - 1).unwrap();
                let at = text.split("procedure ").nth(1).unwrap();
                let possible = e["detail"]["possible"] == "true";
                let mark = if possible { "?" } else { "" };
                let method = e["detail"]["method"].as_str().unwrap();
                let never = match x["status"].as_str().unwrap() {
                    "live" => "",
                    "literal-dead" => " never",
                    other => panic!("{other}: {doc}"),
                };
                format!("{method}{mark} in {}{never}", at.split('(').next().unwrap())
            })
            .collect();
        got.sort_unstable();
        assert_eq!(got, want, "{name}: {doc}");
    }
}
