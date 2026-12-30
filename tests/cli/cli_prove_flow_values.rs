//! r3 E2 (spec `2026-11-08-output-validation-r3.md` §1 E2): values inside a
//! routine and `var` parameters passed to an event publisher (n01).
//!
//! A value passed `var` to a publisher that no loaded subscriber listens to
//! keeps its value, so a COMMIT behind its negation is ruled out. In `FV
//! Ferry`, `CallAtPier` takes `Foggy` by value, passes it `var` to the
//! publisher `OnApproachPier`, derives `MayDock := not Foggy`, and reaches a
//! COMMIT only under `if MayDock`. Each other case states its precondition in
//! `SOURCE` and asks `prove … writes-table:<T>` (one table per guarded
//! write); the controls keep every write that can still run a `yes`.

use std::path::Path;
use std::process::Command;

const SOURCE: &str = r#"table 50300 "FV T1" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
table 50301 "FV T2" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
table 50302 "FV T3" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
table 50303 "FV T4" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
table 50304 "FV T5" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
table 50305 "FV T6" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
table 50306 "FV T7" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
table 50307 "FV T8" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
table 50308 "FV T9" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
table 50309 "FV T10" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
table 50310 "FV T11" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
table 50311 "FV T12" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
table 50312 "FV T13" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
table 50313 "FV T14" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
table 50314 "FV T15" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
table 50315 "FV T16" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
table 50316 "FV T17" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
table 50317 "FV T18" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
table 50318 "FV T19" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
table 50319 "FV T20" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
table 50320 "FV T21" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
table 50321 "FV T22" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
table 50322 "FV T23" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
table 50323 "FV T24" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
table 50324 "FV T25" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
table 50325 "FV T26" { fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } } }
codeunit 50330 "FV Flow"
{
    var
        GFlag: Boolean;

    // ---- a literal assigned to a local (not its default value) ----
    procedure LitDead()
    var
        X: Boolean;
    begin
        X := true;
        if not X then
            W(1);
    end;

    // ---- a value derived with `not` from a reassigned parameter (n01) ----
    procedure NotFromTrue()
    begin
        Derived(true, true);
    end;

    procedure NotFromFalse()
    begin
        Derived(true, false);
    end;

    procedure NotFromBranch()
    begin
        Derived(false, false);
    end;

    local procedure Derived(Windy: Boolean; Sheltered: Boolean)
    var
        Rough: Boolean;
    begin
        if not Windy then
            Sheltered := true;
        Rough := not Sheltered;
        if Rough then
            W(2);
    end;

    // ---- branches join ----
    procedure JoinSame()
    var
        X: Boolean;
    begin
        if Unknown() then
            X := true
        else
            X := true;
        if not X then
            W(3);
    end;

    procedure JoinDiffer()
    var
        X: Boolean;
    begin
        // The first branch's value alone would rule the write out.
        if Unknown() then
            X := false
        else
            X := true;
        if X then
            W(4);
    end;

    // ---- a loop-carried value ----
    procedure LoopCarried()
    var
        X: Boolean;
    begin
        X := false;
        repeat
            if X then
                W(5);
            X := true;
        until Unknown();
    end;

    procedure LoopUnwritten()
    var
        X: Boolean;
    begin
        X := false;
        repeat
            if X then
                W(6);
        until Unknown();
    end;

    // ---- a var parameter from its first assignment ----
    procedure VarAssigned()
    var
        V: Boolean;
    begin
        VarFirst(V);
    end;

    local procedure VarFirst(var V: Boolean)
    begin
        if V then
            W(7);
        V := false;
        if V then
            W(8);
    end;

    // ---- two var formals called with the same actual ----
    procedure SameActual()
    var
        X: Boolean;
    begin
        TwoFormals(X, X);
    end;

    local procedure TwoFormals(var A: Boolean; var B: Boolean)
    begin
        A := true;
        B := false;
        if not A then
            W(9);
    end;

    // ---- a var formal naming a global the routine writes ----
    procedure GlobalActual()
    begin
        FormalAndGlobal(GFlag);
    end;

    local procedure FormalAndGlobal(var V: Boolean)
    begin
        V := true;
        GFlag := false;
        if not V then
            W(10);
    end;

    // ---- a var formal across a call ----
    procedure CallActual()
    var
        X: Boolean;
    begin
        FormalAcrossCall(X);
    end;

    local procedure FormalAcrossCall(var V: Boolean)
    begin
        V := true;
        Touch();
        if not V then
            W(11);
    end;

    local procedure Touch()
    begin
        GFlag := true;
    end;

    // ---- a global is never tracked ----
    procedure GlobalNever()
    begin
        GFlag := false;
        if GFlag then
            W(12);
    end;

    // ---- E1's binding from a caller's tracked local ----
    procedure FromLocal()
    var
        K: Integer;
    begin
        K := 2;
        Pick(K);
    end;

    local procedure Pick(N: Integer)
    begin
        case N of
            1:
                W(13);
            2:
                W(14);
        end;
    end;

    // ---- publishers ----
    procedure PubNone()
    var
        U: Boolean;
    begin
        U := true;
        OnNoSubscriber(U);
        if not U then
            W(15);
    end;

    procedure PubAssigning()
    var
        U: Boolean;
    begin
        U := true;
        OnAssigned(U);
        if not U then
            W(16);
    end;

    procedure PubForwarding()
    var
        U: Boolean;
    begin
        U := true;
        OnForwarded(U);
        if not U then
            W(17);
    end;

    procedure PubTwoReaders()
    var
        U: Boolean;
    begin
        U := true;
        OnTwoReaders(U);
        if not U then
            W(18);
    end;

    procedure PubReaderAndWriter()
    var
        U: Boolean;
    begin
        U := true;
        OnReaderAndWriter(U);
        if not U then
            W(19);
    end;

    // The loaded subscriber takes the parameter by value: it cannot change it.
    procedure PubByValueSubscriber()
    var
        U: Boolean;
    begin
        U := true;
        OnByValueSubscriber(U);
        if not U then
            W(20);
    end;

    // ---- a guard the flow cannot evaluate stays in the condition ----
    procedure Unevaluated(Flag: Boolean)
    var
        On: Boolean;
        Both: Boolean;
    begin
        On := true;
        // Both may hold either value: known values, but not one.
        if Unknown() then
            Both := true
        else
            Both := false;
        if On then
            if Flag then
                if Both then
                    W(21);
    end;

    // ---- a value passed to Evaluate is written ----
    procedure EvaluateWrites()
    var
        X: Boolean;
    begin
        X := false;
        Evaluate(X, 'Yes');
        if X then
            W(22);
    end;

    // ---- a call not resolved may write a variable passed to it ----
    procedure UnresolvedWrites()
    var
        X: Boolean;
    begin
        X := false;
        NoSuchProcedure(X);
        if X then
            W(23);
    end;

    // ---- an exit guard on a derived value ----
    procedure ExitGuardTrue()
    begin
        ExitGuard(true);
    end;

    local procedure ExitGuard(Anchored: Boolean)
    var
        Drifting: Boolean;
    begin
        Drifting := not Anchored;
        if not Drifting then
            exit;
        W(24);
    end;

    // ---- a for loop's counter is written ----
    procedure ForCounter()
    var
        I: Integer;
    begin
        I := 0;
        for I := 1 to 3 do
            if I <> 0 then
                W(25);
    end;

    local procedure Unknown(): Boolean
    var
        T: Record "FV T26";
    begin
        exit(T.FindFirst());
    end;

    [IntegrationEvent(false, false)]
    local procedure OnNoSubscriber(var Value: Boolean)
    begin
    end;

    [IntegrationEvent(false, false)]
    local procedure OnAssigned(var Value: Boolean)
    begin
    end;

    [IntegrationEvent(false, false)]
    local procedure OnForwarded(var Value: Boolean)
    begin
    end;

    [IntegrationEvent(false, false)]
    local procedure OnTwoReaders(var Value: Boolean)
    begin
    end;

    [IntegrationEvent(false, false)]
    local procedure OnReaderAndWriter(var Value: Boolean)
    begin
    end;

    [IntegrationEvent(false, false)]
    local procedure OnByValueSubscriber(var Value: Boolean)
    begin
    end;

    local procedure W(Which: Integer)
    var
        T1: Record "FV T1";
        T2: Record "FV T2";
        T3: Record "FV T3";
        T4: Record "FV T4";
        T5: Record "FV T5";
        T6: Record "FV T6";
        T7: Record "FV T7";
        T8: Record "FV T8";
        T9: Record "FV T9";
        T10: Record "FV T10";
        T11: Record "FV T11";
        T12: Record "FV T12";
        T13: Record "FV T13";
        T14: Record "FV T14";
        T15: Record "FV T15";
        T16: Record "FV T16";
        T17: Record "FV T17";
        T18: Record "FV T18";
        T19: Record "FV T19";
        T20: Record "FV T20";
        T21: Record "FV T21";
        T22: Record "FV T22";
        T23: Record "FV T23";
        T24: Record "FV T24";
        T25: Record "FV T25";
    begin
        case Which of
            1:
                T1.Insert();
            2:
                T2.Insert();
            3:
                T3.Insert();
            4:
                T4.Insert();
            5:
                T5.Insert();
            6:
                T6.Insert();
            7:
                T7.Insert();
            8:
                T8.Insert();
            9:
                T9.Insert();
            10:
                T10.Insert();
            11:
                T11.Insert();
            12:
                T12.Insert();
            13:
                T13.Insert();
            14:
                T14.Insert();
            15:
                T15.Insert();
            16:
                T16.Insert();
            17:
                T17.Insert();
            18:
                T18.Insert();
            19:
                T19.Insert();
            20:
                T20.Insert();
            21:
                T21.Insert();
            22:
                T22.Insert();
            23:
                T23.Insert();
            24:
                T24.Insert();
            25:
                T25.Insert();
        end;
    end;
}
codeunit 50331 "FV Subscribers"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"FV Flow", 'OnAssigned', '', false, false)]
    local procedure AssignIt(var Value: Boolean)
    begin
        Value := false;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"FV Flow", 'OnForwarded', '', false, false)]
    local procedure ForwardIt(var Value: Boolean)
    begin
        SetIt(Value);
    end;

    local procedure SetIt(var V: Boolean)
    begin
        V := false;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"FV Flow", 'OnTwoReaders', '', false, false)]
    local procedure ReadOne(var Value: Boolean)
    var
        T: Record "FV T26";
    begin
        if Value then
            T.Insert();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"FV Flow", 'OnTwoReaders', '', false, false)]
    local procedure ReadTwo(var Value: Boolean)
    var
        T: Record "FV T26";
    begin
        if not Value then
            T.Insert();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"FV Flow", 'OnReaderAndWriter', '', false, false)]
    local procedure ReadThree(var Value: Boolean)
    var
        T: Record "FV T26";
    begin
        if Value then
            T.Insert();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"FV Flow", 'OnReaderAndWriter', '', false, false)]
    local procedure WriteThree(var Value: Boolean)
    begin
        Value := false;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"FV Flow", 'OnByValueSubscriber', '', false, false)]
    local procedure ByValue(Value: Boolean)
    var
        T: Record "FV T26";
    begin
        if Value then
            T.Insert();
    end;
}
codeunit 50332 "FV Ferry"
{
    [IntegrationEvent(false, false)]
    local procedure OnApproachPier(var IsHandled: Boolean; Knots: Integer; var Foggy: Boolean)
    begin
    end;

    // The COMMIT runs only when the ferry may dock, and a caller passing
    // Foggy = true cannot reach it unless a subscriber changes Foggy.
    local procedure CallAtPier(Foggy: Boolean)
    var
        MayDock: Boolean;
        IsHandled: Boolean;
    begin
        OnApproachPier(IsHandled, 3, Foggy);
        if IsHandled then
            exit;
        MayDock := not Foggy;
        if MayDock then
            BoardCars();
    end;

    // The last guard stands in a called routine: the condition line collects
    // guards across the call.
    local procedure BoardCars()
    var
        Car: Record "FV T26";
        CarsWaiting: Boolean;
    begin
        CarsWaiting := Car.FindFirst();
        if CarsWaiting then
            Commit();
    end;

    procedure SailClear()
    begin
        CallAtPier(false);
    end;

    procedure SailInFog()
    begin
        CallAtPier(true);
    end;
}
codeunit 50333 "FV Kiln"
{
    [IntegrationEvent(false, false)]
    local procedure OnPotPlaced(var Raw: Boolean)
    begin
    end;

    // The by-value flag may change under a condition before a publisher takes it `var`.
    local procedure PlacePot(Raw: Boolean; Soaked: Boolean)
    begin
        if Soaked then
            Raw := true;
        OnPotPlaced(Raw);
        if not Raw then
            Commit();
    end;

    procedure PlaceDryPot()
    begin
        PlacePot(false, false);
    end;

    procedure PlaceSoakedPot()
    begin
        PlacePot(false, true);
    end;

    // The guard is a parameter, and its argument is the result of a call.
    procedure StampNextPot()
    begin
        StampPot(PotOnShelf());
    end;

    local procedure StampPot(Ready: Boolean)
    begin
        if Ready then
            Commit();
    end;

    local procedure PotOnShelf(): Boolean
    var
        Pot: Record "FV T26";
    begin
        exit(Pot.FindLast());
    end;
}
"#;

fn alsem_raw(cwd: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .current_dir(cwd)
        .env("RUST_LOG", "off")
        .output()
        .unwrap()
}

fn alsem(cwd: &Path, args: &[&str]) -> serde_json::Value {
    let out = alsem_raw(cwd, args);
    crate::as_v3(serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "{args:?}: {e}; stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        )
    }))
}

/// The workspace and its routines' stable ids.
struct Ws {
    dir: tempfile::TempDir,
    ids: Vec<(String, String, String)>,
}

impl Ws {
    fn new() -> Ws {
        Ws::with_source(SOURCE)
    }

    fn with_source(source: &str) -> Ws {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(ws.join("src")).unwrap();
        std::fs::write(
            ws.join("app.json"),
            r#"{"id":"e2e2e2e2-0000-4000-8000-0000000000e2","name":"E2","publisher":"t","version":"1.0.0.0"}"#,
        )
        .unwrap();
        std::fs::write(ws.join("src/Flow.al"), source).unwrap();
        let inv = alsem(
            dir.path(),
            &["fingerprint", "ws", "--inventory-only", "--format", "json"],
        );
        let ids = inv["payload"]["routineInventory"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                (
                    r["objectName"].as_str().unwrap_or_default().to_string(),
                    r["routineName"].as_str().unwrap().to_string(),
                    r["stableRoutineId"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        Ws { dir, ids }
    }

    fn id(&self, routine: &str) -> &str {
        &self
            .ids
            .iter()
            .find(|(_, n, _)| n == routine)
            .unwrap_or_else(|| panic!("precondition: routine {routine} is in the inventory"))
            .2
    }

    fn prove(&self, routine: &str, question: &str) -> serde_json::Value {
        alsem(
            self.dir.path(),
            &["prove", "ws", self.id(routine), question, "--deterministic"],
        )["payload"]["result"]
            .clone()
    }

    fn prove_human(&self, routine: &str, question: &str) -> String {
        let out = alsem_raw(
            self.dir.path(),
            &[
                "prove",
                "ws",
                self.id(routine),
                question,
                "--format",
                "human",
            ],
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn answer(&self, routine: &str, table: &str) -> String {
        self.prove(routine, &format!("writes-table:{table}"))["answer"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    /// Every `(routine, table, answer)` holds; all mismatches in one message.
    fn expect(&self, cases: &[(&str, &str, &str)]) {
        let wrong: Vec<String> = cases
            .iter()
            .filter_map(|(r, t, want)| {
                let got = self.answer(r, t);
                (got != *want).then(|| format!("{r} writes {t}: got {got}, want {want}"))
            })
            .collect();
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}

/// A literal assigned to a local decides its `if`. Break: a local starting
/// unknown and an assignment not evaluated (no value is ever known).
#[test]
fn a_literal_assigned_to_a_local_decides_its_branch() {
    let ws = Ws::new();
    ws.expect(&[("LitDead", "FV T1", "no")]);
}

/// A derived value: `Rough := not Sheltered` after `if not Windy then
/// Sheltered := true` (a by-value parameter that changes, which E1 cannot
/// bind). Break: `not` evaluated as the identity.
#[test]
fn a_value_derived_with_not_follows_a_reassigned_parameter() {
    let ws = Ws::new();
    ws.expect(&[
        ("NotFromTrue", "FV T2", "no"),
        ("NotFromFalse", "FV T2", "yes"),
        ("NotFromBranch", "FV T2", "no"),
    ]);
}

/// Every feasible branch joins: two branches assigning `true` leave `true`,
/// two different values leave both. Break: the join keeps the first
/// branch's value only.
#[test]
fn branches_join() {
    let ws = Ws::new();
    ws.expect(&[("JoinSame", "FV T3", "no"), ("JoinDiffer", "FV T4", "yes")]);
}

/// A variable assigned anywhere in a loop is unknown at every read inside it,
/// before the assignment too (the spec's `X := false; repeat if X then …; X
/// := true; until …`), while one the loop never writes keeps its value.
/// Break: no loop widening.
#[test]
fn a_loop_carried_value_is_unknown_in_the_loop() {
    let ws = Ws::new();
    ws.expect(&[
        ("LoopCarried", "FV T5", "yes"),
        ("LoopUnwritten", "FV T6", "no"),
    ]);
}

/// A `var` parameter is tracked from its first assignment only: before it,
/// its value is the caller's. Break: a `var` formal starting at its type's
/// default (`false`).
#[test]
fn a_var_parameter_is_tracked_from_its_first_assignment() {
    let ws = Ws::new();
    ws.expect(&[
        ("VarAssigned", "FV T7", "yes"),
        ("VarAssigned", "FV T8", "no"),
    ]);
}

/// Alias safety: `TwoFormals(X, X)` makes `B := false` write `A` too, a `var`
/// formal naming a global the routine writes changes with it, and a call may
/// write the actual. One break each: no reset at a write to another formal;
/// at a write to a compatible global; at a call.
#[test]
fn a_var_formal_may_alias_another_formal_a_global_or_a_callee() {
    let ws = Ws::new();
    ws.expect(&[
        ("SameActual", "FV T9", "yes"),
        ("GlobalActual", "FV T10", "yes"),
        ("CallActual", "FV T11", "yes"),
    ]);
}

/// A global is never tracked. Break: tracking globals as locals.
#[test]
fn a_global_is_never_tracked() {
    let ws = Ws::new();
    ws.expect(&[("GlobalNever", "FV T12", "yes")]);
}

/// r3 E1's last rule, wired by E2: a caller's tracked local binds a callee's
/// Integer parameter. Break: no binding from the caller's flow.
#[test]
fn a_callers_tracked_local_binds_a_value_parameter() {
    let ws = Ws::new();
    ws.expect(&[
        ("FromLocal", "FV T13", "no"),
        ("FromLocal", "FV T14", "yes"),
    ]);
}

/// Publisher `var` parameters keep a value only when every loaded subscriber
/// is proven unable to change it: no subscriber, two that only read it, or
/// one taking it by value keep it; one that assigns it, one that forwards it
/// `var` to a helper, or one writer among readers do not. Breaks: a publisher
/// pass always keeping the value (the writers' rows turn `no`); never keeping
/// it (the readers' rows turn `yes`).
#[test]
fn a_publisher_keeps_a_value_only_when_no_loaded_subscriber_changes_it() {
    let ws = Ws::new();
    ws.expect(&[
        ("PubNone", "FV T15", "no"),
        ("PubAssigning", "FV T16", "yes"),
        ("PubForwarding", "FV T17", "yes"),
        ("PubTwoReaders", "FV T18", "no"),
        ("PubReaderAndWriter", "FV T19", "yes"),
        ("PubByValueSubscriber", "FV T20", "no"),
    ]);
}

/// A `no` that rests on the publisher keep holds only in the
/// loaded-subscribers world: it says so, and names the subscribers
/// considered. Break: the strict world counting the row as ruled out too
/// (the answer is no longer labelled).
#[test]
fn a_no_that_rests_on_loaded_subscribers_states_it() {
    let ws = Ws::new();
    let r = ws.prove("PubNone", "writes-table:FV T15");
    assert_eq!(r["answer"], "no", "{r:#}");
    assert_eq!(
        r["assumptions"],
        serde_json::json!(["loaded-subscribers"]),
        "{r:#}"
    );
    let a = &r["subscriberAssumptions"][0];
    assert_eq!(a["parameter"], "Value", "{r:#}");
    assert!(
        a["publisher"]
            .as_str()
            .unwrap_or_default()
            .ends_with("::OnNoSubscriber"),
        "{r:#}"
    );
    assert_eq!(a["subscribers"], serde_json::json!([]), "{r:#}");
    let r = ws.prove("PubTwoReaders", "writes-table:FV T18");
    let subs = &r["subscriberAssumptions"][0]["subscribers"];
    assert_eq!(subs.as_array().map(Vec::len), Some(2), "{r:#}");
}

/// Other writes: `Evaluate`, a call not resolved, and a `for` counter make a
/// value unknown. One break each.
#[test]
fn evaluate_an_unresolved_call_and_a_for_counter_write_a_value() {
    let ws = Ws::new();
    ws.expect(&[
        ("EvaluateWrites", "FV T22", "yes"),
        ("UnresolvedWrites", "FV T23", "yes"),
        ("ForCounter", "FV T25", "yes"),
    ]);
}

/// `if not Drifting then exit;` on a derived value guards what follows.
#[test]
fn an_exit_guard_on_a_derived_value_prunes_what_follows() {
    let ws = Ws::new();
    ws.expect(&[("ExitGuardTrue", "FV T24", "no")]);
}

/// n01: the COMMIT behind `if MayDock` cannot run from `SailInFog` (Foggy =
/// true, no loaded subscriber of the publisher), and the answer names the
/// assumption; from `SailClear` it can, and its condition names the route's
/// guards: the evaluated ones by value, the others not evaluated (never the
/// `IsHandled pattern` class label).
#[test]
fn n01_the_guarded_commit_follows_the_publishers_var_parameter() {
    let ws = Ws::new();
    let fog = ws.prove("SailInFog", "may-commit");
    assert_eq!(fog["answer"], "no", "{fog:#}");
    assert_eq!(
        fog["assumptions"],
        serde_json::json!(["loaded-subscribers"]),
        "{fog:#}"
    );
    let clear = ws.prove("SailClear", "may-commit");
    assert_eq!(clear["answer"], "yes", "{clear:#}");
    let text = ws.prove_human("SailClear", "may-commit");
    let cond = text
        .lines()
        .find(|l| l.trim_start().starts_with("condition:"))
        .unwrap_or_else(|| panic!("a condition line: {text}"));
    // `IsHandled` is a local passed `var` to a publisher no loaded subscriber
    // changes: still `false`.
    for want in [
        "IsHandled: false, evaluated",
        "MayDock: true, evaluated",
        "CarsWaiting: must be true, not evaluated",
    ] {
        assert!(cond.contains(want), "{want}: {cond}");
    }
    assert!(!cond.contains("IsHandled pattern"), "{cond}");
    let fog_text = ws.prove_human("SailInFog", "may-commit");
    assert!(
        fog_text.contains("OnApproachPier has no loaded subscriber, so Foggy keeps its value"),
        "{fog_text}"
    );
}

/// The flag a publisher takes `var` was set again under a condition just
/// before: the publisher starts from the new value, not from the caller's.
#[test]
fn a_flag_set_before_the_publisher_reaches_the_guard_behind_it() {
    let ws = Ws::new();
    let soaked = ws.prove("PlaceSoakedPot", "may-commit");
    assert_eq!(soaked["answer"], "no", "{soaked:#}");
    assert_eq!(
        soaked["assumptions"],
        serde_json::json!(["loaded-subscribers"]),
        "{soaked:#}"
    );
    let dry = ws.prove("PlaceDryPot", "may-commit");
    assert_eq!(dry["answer"], "yes", "{dry:#}");
}

/// A guard on a parameter whose argument is a call the flow cannot evaluate
/// is named by the parameter, as not evaluated.
#[test]
fn a_parameter_bound_to_an_unknown_call_result_is_not_evaluated() {
    let ws = Ws::new();
    let stamp = ws.prove("StampNextPot", "may-commit");
    assert_eq!(stamp["answer"], "yes", "{stamp:#}");
    let text = ws.prove_human("StampNextPot", "may-commit");
    assert!(
        text.contains("Ready: must be true, not evaluated"),
        "{text}"
    );
}

/// A guard the flow cannot evaluate stays in the condition as not evaluated;
/// one it evaluates is printed by value; one whose value may be either is
/// not evaluated. Break: a guard counted evaluated when its value merely
/// may let the route run (`Both`).
#[test]
fn an_unevaluated_guard_stays_in_the_condition() {
    let ws = Ws::new();
    let r = ws.prove("Unevaluated", "writes-table:FV T21");
    assert_eq!(r["answer"], "yes", "{r:#}");
    let text = ws.prove_human("Unevaluated", "writes-table:FV T21");
    let cond = text
        .lines()
        .find(|l| l.trim_start().starts_with("condition:"))
        .unwrap_or_else(|| panic!("a condition line: {text}"));
    assert!(cond.contains("On: true, evaluated"), "{cond}");
    assert!(cond.contains("Flag: must be true, not evaluated"), "{cond}");
    // A guard whose value may be either is not evaluated either.
    assert!(cond.contains("Both: must be true, not evaluated"), "{cond}");
}

/// r3 §7 R1: two COMMITs ruled out by ONE publisher assumption. Hand-stated:
/// `U := true`, passed `var` to `OnKeep` (no subscriber), then `if not U
/// then Commit();` twice, on lines 10 and 12.
const TWO_COMMITS: &str = r#"codeunit 50340 "AR Flow"
{
    procedure TwoCommits()
    var
        U: Boolean;
    begin
        U := true;
        OnKeep(U);
        if not U then
            Commit();
        if not U then
            Commit();
    end;

    [IntegrationEvent(false, false)]
    local procedure OnKeep(var Value: Boolean)
    begin
    end;
}
"#;

/// r3 §7 R1: the publisher assumption in words, in prove's assumptions line,
/// explain's commits line and digest alike (never the bare
/// `loaded-subscribers` token), and as one `assumptionRecords` entry with
/// its universe, the subscribers considered and every site it rules out;
/// the existing strings stay. Digest 5.x carries the records, `--schema 4`
/// does not, and the 4.0.0 rebuild of the 5.x document equals it.
///
/// DISCRIMINATION (2026-11-08): `AssumptionRecord::collect` keeping one
/// record per (assumption, site) pair instead of one per assumption fails
/// the `assumptionRecords` length assert (2 records); restored, passes.
#[test]
fn r1_a_publisher_assumption_names_its_universe_and_the_sites_it_rules_out() {
    let lines: Vec<&str> = TWO_COMMITS.lines().collect();
    assert_eq!(
        (lines[9].trim(), lines[11].trim()),
        ("Commit();", "Commit();"),
        "precondition: the commits are on lines 10 and 12"
    );
    let ws = Ws::with_source(TWO_COMMITS);
    let r = ws.prove("TwoCommits", "may-commit");
    assert_eq!(r["answer"], "no", "{r:#}");
    // The existing strings stay.
    assert_eq!(
        r["assumptions"],
        serde_json::json!(["loaded-subscribers"]),
        "{r:#}"
    );
    assert_eq!(r["subscriberAssumptions"][0]["parameter"], "Value", "{r:#}");
    let recs = r["assumptionRecords"]
        .as_array()
        .unwrap_or_else(|| panic!("{r:#}"));
    assert_eq!(recs.len(), 1, "one record per assumption: {r:#}");
    let rec = &recs[0];
    assert_eq!(rec["publisher"], "Codeunit \"AR Flow\"::OnKeep", "{r:#}");
    assert_eq!(rec["parameter"], "Value", "{r:#}");
    assert_eq!(rec["universe"], "E2 alone", "{r:#}");
    assert_eq!(rec["subscribersConsidered"], serde_json::json!([]), "{r:#}");
    assert_eq!(
        rec["rulesOut"],
        serde_json::json!(["ws:src/Flow.al:10", "ws:src/Flow.al:12"]),
        "{r:#}"
    );
    let sentence = "assumes Codeunit \"AR Flow\"::OnKeep has no loaded subscriber, so Value keeps \
                    its value (E2 alone; no additional subscribers assumed); rules out 2 sites \
                    (first: ws:src/Flow.al:10)";
    let prove = ws.prove_human("TwoCommits", "may-commit");
    assert!(prove.contains(sentence), "{prove}");
    assert!(!prove.contains("loaded-subscribers"), "{prove}");
    let explain = String::from_utf8_lossy(
        &alsem_raw(
            ws.dir.path(),
            &[
                "explain",
                "ws",
                "--routine",
                ws.id("TwoCommits"),
                "--format",
                "human",
            ],
        )
        .stdout,
    )
    .into_owned();
    let commits = explain
        .lines()
        .find(|l| l.contains("commits:"))
        .unwrap_or_else(|| panic!("a commits line: {explain}"));
    assert!(commits.contains(sentence), "{commits}");
    // Digest: 5.x has the records beside the rows' `assumes`; 4.0.0 has no
    // records, and the 5.x document read back through `to_v4` equals it.
    let digest = |extra: &[&str]| -> serde_json::Value {
        let mut args = vec![
            "digest",
            "ws",
            "--routine",
            ws.id("TwoCommits"),
            "--format",
            "json",
        ];
        args.extend_from_slice(extra);
        let out = alsem_raw(ws.dir.path(), &args);
        serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{args:?}: {e}; {}", String::from_utf8_lossy(&out.stderr)))
    };
    let v5 = digest(&[]);
    let entry = &v5["payload"]["entries"][0];
    assert_eq!(
        entry["assumptionRecords"][0]["rulesOut"], rec["rulesOut"],
        "{entry:#}"
    );
    assert!(
        v5.to_string().contains("\"assumes\""),
        "the rows' strings stay: {v5:#}"
    );
    let v4 = digest(&["--schema", "4"]);
    assert!(!v4.to_string().contains("assumptionRecords"), "{v4:#}");
    // `dependencies.apps` is the one field 5.0.0 does not rebuild (round-2
    // W5, `output_shared_evidence`).
    let mut want = v4["payload"].clone();
    let empty = want
        .get_mut("dependencies")
        .and_then(|d| d.as_object_mut())
        .map(|d| {
            d.remove("apps");
            d.is_empty()
        });
    if empty == Some(true)
        && let Some(m) = want.as_object_mut()
    {
        m.remove("dependencies");
    }
    assert_eq!(
        al_sem::engine::l5::digest_v5::document_to_v4(v5)["payload"],
        want,
        "the 4.0.0 rebuild drops the records and nothing else"
    );
}

/// r3 §7 R1, round-4 c25: ONE commit (in `Log`, line 20) reached by two
/// routes, each cut by its own publisher. Hand-stated: `H1 := true`, passed
/// `var` to `OnFirst` (no subscriber, line 9), then `if not H1 then Log();`;
/// `H2 := true`, passed `var` to `OnSecond` (no subscriber, line 13), then
/// `if not H2 then Log();`. A subscriber to either publisher reaches the
/// commit, so ruling it out needs both keeps. (Master at 669879ff followed
/// one route only and named `OnSecond` alone here.)
const TWO_PUBLISHERS: &str = r#"codeunit 50341 "AR Two"
{
    procedure Start()
    var
        H1: Boolean;
        H2: Boolean;
    begin
        H1 := true;
        OnFirst(H1);
        if not H1 then
            Log();
        H2 := true;
        OnSecond(H2);
        if not H2 then
            Log();
    end;

    local procedure Log()
    begin
        Commit();
    end;

    [IntegrationEvent(false, false)]
    local procedure OnFirst(var Value: Boolean)
    begin
    end;

    [IntegrationEvent(false, false)]
    local procedure OnSecond(var Value: Boolean)
    begin
    end;
}
"#;

/// r3 §7 R1, round-4 c25: a site ruled out only by two publishers' keeps
/// together names both, everywhere: one record per publisher in prove's
/// `assumptionRecords`, digest 5.x's `entries[].assumptionRecords` and
/// `summary.commits.literalDead.assumptionRecords`, each listing the site;
/// both in the rows' `assumes` strings; and one sentence naming both
/// publishers in prove's assumptions line and explain's commits line
/// (never two sentences that each read as enough alone).
///
/// DISCRIMINATION (2026-11-09): `LiteralReach::relied_keeps` returning only
/// the first needed keep (`needed[..1]`) fails the record count assert (1
/// record, `OnFirst` alone; round 4's c25 showed one publisher alone the
/// same way); restored, passes. The 669879ff binary on this fixture names
/// `OnSecond` alone.
/// `AssumptionRecord::sentences` grouping each site by its first record only
/// (one sentence per record) fails the prove sentence assert; restored,
/// passes.
#[test]
fn r1_a_site_ruled_out_by_two_publishers_names_both() {
    let lines: Vec<&str> = TWO_PUBLISHERS.lines().collect();
    assert_eq!(
        (lines[8].trim(), lines[12].trim(), lines[19].trim()),
        ("OnFirst(H1);", "OnSecond(H2);", "Commit();"),
        "precondition: the publishers on lines 9 and 13, the commit on line 20"
    );
    let ws = Ws::with_source(TWO_PUBLISHERS);
    let r = ws.prove("Start", "may-commit");
    assert_eq!(r["answer"], "no", "{r:#}");
    let site = serde_json::json!(["ws:src/Flow.al:20"]);
    let records = |recs: &serde_json::Value, ctx: &dyn std::fmt::Display| {
        let recs = recs.as_array().unwrap_or_else(|| panic!("records: {ctx}"));
        let mut pubs: Vec<&str> = recs
            .iter()
            .map(|x| x["publisher"].as_str().unwrap_or_default())
            .collect();
        pubs.sort_unstable();
        assert_eq!(
            pubs,
            vec![
                "Codeunit \"AR Two\"::OnFirst",
                "Codeunit \"AR Two\"::OnSecond"
            ],
            "one record per publisher the ruling needs: {ctx}"
        );
        for x in recs {
            assert_eq!(x["rulesOut"], site, "{ctx}");
            assert_eq!(x["parameter"], "Value", "{ctx}");
        }
    };
    records(&r["assumptionRecords"], &format!("{r:#}"));
    let sentence = "assumes Codeunit \"AR Two\"::OnFirst and Codeunit \"AR Two\"::OnSecond have \
                    no loaded subscriber, so Value keeps its value (E2 alone; no additional \
                    subscribers assumed); rules out ws:src/Flow.al:20";
    let prove = ws.prove_human("Start", "may-commit");
    assert!(prove.contains(sentence), "{prove}");
    assert!(
        !prove.contains("::OnFirst has no loaded subscriber"),
        "no sentence reads as if one publisher were enough: {prove}"
    );
    let explain = String::from_utf8_lossy(
        &alsem_raw(
            ws.dir.path(),
            &[
                "explain",
                "ws",
                "--routine",
                ws.id("Start"),
                "--format",
                "human",
            ],
        )
        .stdout,
    )
    .into_owned();
    let commits = explain
        .lines()
        .find(|l| l.contains("commits:"))
        .unwrap_or_else(|| panic!("a commits line: {explain}"));
    assert!(commits.contains(sentence), "{commits}");
    let out = alsem_raw(
        ws.dir.path(),
        &[
            "digest",
            "ws",
            "--routine",
            ws.id("Start"),
            "--format",
            "json",
        ],
    );
    let v5: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}; {}", String::from_utf8_lossy(&out.stderr)));
    let entry = &v5["payload"]["entries"][0];
    records(&entry["assumptionRecords"], &format!("{entry:#}"));
    records(
        &entry["summary"]["commits"]["literalDead"]["assumptionRecords"],
        &format!("{entry:#}"),
    );
    assert_eq!(
        entry["summary"]["commits"]["literalDead"]["assumes"]
            .as_array()
            .map(Vec::len),
        Some(2),
        "both publishers in the `assumes` strings: {entry:#}"
    );
}

/// r3 §7 R1: a commit ruled out by `OnA`'s keep AND either of `OnB`'s or
/// `OnC`'s. Hand-stated: route 1 is `if not H then Log();` with `H` kept by
/// `OnA`; route 2 is `if not (G1 or G2) then Log();` with `G1` kept by
/// `OnB` and `G2` by `OnC`, so either one alone keeps route 2 cut. No keep
/// but `OnA` is needed alone, and `OnA` alone does not rule the commit out.
const NEEDED_TOGETHER: &str = r#"codeunit 50342 "AR Three"
{
    procedure Start()
    var
        H: Boolean;
        G1: Boolean;
        G2: Boolean;
    begin
        H := true;
        OnA(H);
        if not H then
            Log();
        G1 := true;
        OnB(G1);
        G2 := true;
        OnC(G2);
        if not (G1 or G2) then
            Log();
    end;

    local procedure Log()
    begin
        Commit();
    end;

    [IntegrationEvent(false, false)]
    local procedure OnA(var Value: Boolean)
    begin
    end;

    [IntegrationEvent(false, false)]
    local procedure OnB(var Value: Boolean)
    begin
    end;

    [IntegrationEvent(false, false)]
    local procedure OnC(var Value: Boolean)
    begin
    end;
}
"#;

/// r3 §7 R1: when the keeps needed alone (`OnA`) do not rule a site out by
/// themselves, the records name a smallest set that does, every member
/// needed: `OnA` and one of `OnB`/`OnC` (`OnC`: `OnB` is tried first and
/// is not needed beside `OnC`), never `OnA` alone (a subscriber to `OnB`
/// and `OnC` together would reach the commit) and never all three.
///
/// DISCRIMINATION (2026-11-09): `relied_keeps` returning the needed-alone
/// set without checking that it rules the site out (`OnA` alone) fails the
/// publishers assert; restored, passes.
#[test]
fn r1_keeps_needed_only_together_are_all_named() {
    let ws = Ws::with_source(NEEDED_TOGETHER);
    let r = ws.prove("Start", "may-commit");
    assert_eq!(r["answer"], "no", "{r:#}");
    let pubs: Vec<&str> = r["assumptionRecords"]
        .as_array()
        .unwrap_or_else(|| panic!("{r:#}"))
        .iter()
        .map(|x| x["publisher"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(
        pubs,
        vec!["Codeunit \"AR Three\"::OnA", "Codeunit \"AR Three\"::OnC"],
        "{r:#}"
    );
}
