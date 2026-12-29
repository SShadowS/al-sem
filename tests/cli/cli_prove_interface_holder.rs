//! G30: an interface call on an object global that only its own codeunit
//! writes, from an `internal` setter whose every caller passes a codeunit
//! variable, dispatches over those codeunits alone: a closed site, in the
//! default world, with no assumption.
//!
//! Here an alarm clock sounds the alarm plugged into it. A second implementer
//! (`G30 Diary Alarm`) writes the table, but no `Plug` call stores it: the
//! site's routes narrow to `G30 Radio Alarm`, so `writes-table` is `no`. The
//! site stays open (an open-world row, and a MAY `yes` through the writing
//! implementer) when the setter is public (code that is not loaded may call
//! it), or when a caller passes an interface value (any implementation).

use std::path::Path;
use std::process::Command;

fn source(setter_access: &str, caller: &str) -> String {
    format!(
        r#"table 50310 "G30 T"
{{
    fields {{ field(1; Code; Code[20]) {{ }} }}
    keys {{ key(PK; Code) {{ }} }}
}}
interface "G30 Alarm"
{{
    procedure Sound(Minutes: Integer);
}}
codeunit 50311 "G30 Radio Alarm" implements "G30 Alarm"
{{
    procedure Sound(Minutes: Integer)
    begin
        Message('Music for %1 minutes.', Minutes);
    end;
}}
codeunit 50312 "G30 Diary Alarm" implements "G30 Alarm"
{{
    procedure Sound(Minutes: Integer)
    var
        T: Record "G30 T";
    begin
        T.Code := 'WOKEN';
        T.Insert();
    end;
}}
codeunit 50313 "G30 Clock"
{{
    Access = Internal;

    var
        WakeHour: Integer;
        Plugged: Interface "G30 Alarm";

    internal procedure StrikeHour(Hour: Integer)
    begin
        if Hour = WakeHour then
            Plugged.Sound(10);
    end;

    {setter_access} procedure Plug(AtHour: Integer; Alarm: Interface "G30 Alarm")
    begin
        WakeHour := AtHour;
        Plugged := Alarm;
    end;
}}
codeunit 50314 "G30 Bedroom"
{{
{caller}
}}
"#
    )
}

const PASSES_CODEUNIT: &str = r#"    procedure WakeAtSeven(Hour: Integer)
    var
        Clock: Codeunit "G30 Clock";
        Radio: Codeunit "G30 Radio Alarm";
    begin
        Clock.Plug(7, Radio);
        Clock.StrikeHour(Hour);
    end;"#;

/// One caller passes a codeunit, another an interface value: the second alone
/// keeps the site open.
const PASSES_INTERFACE: &str = r#"    procedure WakeAtSeven(Hour: Integer)
    var
        Clock: Codeunit "G30 Clock";
        Radio: Codeunit "G30 Radio Alarm";
    begin
        Clock.Plug(7, Radio);
        Clock.StrikeHour(Hour);
    end;

    procedure WakeGuest(OwnAlarm: Interface "G30 Alarm")
    var
        Clock: Codeunit "G30 Clock";
    begin
        Clock.Plug(9, OwnAlarm);
        Clock.StrikeHour(9);
    end;"#;

fn alsem(cwd: &Path, args: &[&str]) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .current_dir(cwd)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "{args:?}: {e}; stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

/// `prove <routine> writes-table:G30 T` on a workspace of `source(..)`.
fn prove(setter_access: &str, caller: &str, routine: &str) -> serde_json::Value {
    prove_in(&source(setter_access, caller), routine)
}

/// The same on a workspace of `src`.
fn prove_in(src: &str, routine: &str) -> serde_json::Value {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"30303030-0000-4000-8000-000000000030","name":"G30","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/Shapes.al"), src).unwrap();
    let inv = alsem(
        t.path(),
        &["fingerprint", "ws", "--inventory-only", "--format", "json"],
    );
    let id = inv["payload"]["routineInventory"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["routineName"] == routine)
        .unwrap_or_else(|| panic!("precondition: {routine} is in the inventory"))["stableRoutineId"]
        .as_str()
        .unwrap()
        .to_string();
    alsem(
        t.path(),
        &["prove", "ws", &id, "writes-table:G30 T", "--deterministic"],
    )["payload"]["result"]
        .clone()
}

/// ENG-1026: an interface call hands its record to the implementation's parameter in the same place.
#[test]
fn an_interface_call_hands_over_the_records_state() {
    let answer = |parameters: &str, body: &str| {
        let src = format!(
            r#"table 50310 "G30 T"
{{
    fields {{ field(1; Code; Code[20]) {{ }} }}
    keys {{ key(PK; Code) {{ }} }}
}}
interface "G30 Sink"
{{
    procedure Put(Note: Text; var R: Record "G30 T");
}}
codeunit 50311 "G30 One" implements "G30 Sink"
{{
    procedure Put(Note: Text; var R: Record "G30 T")
    begin
        R.Insert();
    end;
}}
codeunit 50312 "G30 Two" implements "G30 Sink"
{{
    procedure Put(Other: Text; var Row: Record "G30 T")
    begin
        Row.Modify();
    end;
}}
codeunit 50313 "G30 Holder"
{{
    Access = Internal;

    var
        Sink: Interface "G30 Sink";

    internal procedure Set(NewSink: Interface "G30 Sink")
    begin
        Sink := NewSink;
    end;

    internal procedure Pass(var R: Record "G30 T")
    begin
        Sink.Put('', R);
    end;
}}
codeunit 50314 "G30 Caller"
{{
    procedure Go({parameters})
    var
        TempT: Record "G30 T" temporary;
        T: Record "G30 T";
        One: Codeunit "G30 One";
        Holder: Codeunit "G30 Holder";
    begin
        {body}
    end;
}}
"#
        );
        let r = prove_in(&src, "Go");
        let of = |list: &str, what: &str| -> Vec<String> {
            let rows = r[list].as_array().into_iter().flatten();
            rows.filter_map(|b| Some(b.pointer(what)?.as_str()?.to_string()))
                .collect()
        };
        let by_caller = "temp-state-depends-on-caller";
        let mut why = of("evidence", "/detail/tempState");
        why.extend(
            of("blockedBy", "/kind")
                .into_iter()
                .filter(|k| k == by_caller),
        );
        (r["answer"].as_str().expect("answered").to_string(), why)
    };
    let is = |answer: &str, why: &[&str]| {
        let why: Vec<String> = why.iter().map(|w| w.to_string()).collect();
        (answer.to_string(), why)
    };
    let physical = "known(false)";
    // `One` alone stands behind the holder's interface.
    let held = "Holder.Set(One); Holder.Pass(";
    assert_eq!(answer("", &format!("{held}TempT);")), is("no", &[]));
    assert_eq!(answer("", &format!("{held}T);")), is("yes", &[physical]));
    // Any implementation may stand behind a parameter, a loaded one or not.
    let any = "Any: Interface \"G30 Sink\"";
    assert_eq!(
        answer(any, "Any.Put('', TempT);"),
        is("unknown", &[]),
        "one that is not loaded may write"
    );
    let both = [physical, physical];
    assert_eq!(answer(any, "Any.Put('', T);"), is("yes", &both));
    assert_eq!(
        answer("var Own: Record \"G30 T\"", &format!("{held}Own);")),
        is("unknown", &["temp-state-depends-on-caller"]),
        "its own caller decides"
    );
}

fn blocks_on_dispatch(r: &serde_json::Value) -> bool {
    r["blockedBy"].as_array().is_some_and(|a| {
        a.iter()
            .any(|b| b["kind"].as_str() == Some("open-world-dispatch"))
    })
}

#[test]
fn a_global_set_only_from_codeunit_variables_is_closed() {
    for routine in ["WakeAtSeven", "StrikeHour"] {
        let r = prove("internal", PASSES_CODEUNIT, routine);
        assert_eq!(r["answer"], "no", "{routine}: {r}");
        assert!(!blocks_on_dispatch(&r), "{routine}: {r}");
        assert!(r.get("assumptions").is_none(), "{routine}: {r}");
    }
}

#[test]
fn a_public_setter_or_an_interface_argument_keeps_it_open() {
    for (case, r) in [
        ("public setter", prove("", PASSES_CODEUNIT, "StrikeHour")),
        (
            "interface argument",
            prove("internal", PASSES_INTERFACE, "StrikeHour"),
        ),
    ] {
        assert_eq!(r["answer"], "yes", "{case}: every implementer: {r}");
        assert_eq!(r["obligations"]["openWorldRows"], 1, "{case}: {r}");
    }
}
