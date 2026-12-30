//! G23: `prove … writes-table` on a write behind `if P then` that every call
//! path binds `P` to `false`.
//!
//! `WaterRow` calls `TendRow(false)`, which passes `PickNow` on to `TendPlant`,
//! where `CarryToShed` (the `G23 Basket` insert) sits under `if PickNow then`.
//! Outside a recursive SCC (a group of routines that call each other) the
//! cone's `param_guard` drops the insert (`WaterRow`). A recursive SCC shares
//! one cone, which keeps no guard (`WaterWholeGarden`, where `WalkGarden`,
//! `TendBed` and `NextBed` call each other in a ring): there `literal_reach`
//! follows the literals per root.
//!
//! The controls keep every case that can still run a `yes`: a literal `true`
//! (also in the recursive SCC), the root's own parameter, a reassigned
//! parameter, one passed to a `var`.

use std::path::Path;
use std::process::Command;

/// `query effects` names the first callee in the order of the routines' ids (a
/// hash over app, object, name and signature): `WalkGarden` sorts before
/// `RestInShade`, which `WaterThenPick`'s `otherRoute` row needs. Renaming or
/// renumbering can turn the order round.
const SOURCE: &str = r#"table 50230 "G23 Basket"
{
    fields { field(1; Crop; Code[20]) { } field(2; Kilos; Decimal) { } }
    keys { key(PK; Crop) { } }
}
codeunit 50231 "G23 Garden"
{
    local procedure CarryToShed()
    var
        Basket: Record "G23 Basket";
    begin
        Basket.Crop := 'LEEK';
        Basket.Kilos := 2;
        Basket.Insert();
    end;

    // One row: no routine here is recursive.
    local procedure TendPlant(PickNow: Boolean)
    begin
        if PickNow then
            CarryToShed();
    end;

    local procedure TendRow(PickNow: Boolean)
    begin
        TendPlant(PickNow);
    end;

    procedure WaterRow()
    begin
        TendRow(false);
    end;

    procedure PickRow()
    begin
        TendRow(true);
    end;

    procedure TendRowAsAsked(PickNow: Boolean)
    begin
        TendRow(PickNow);
    end;

    // The whole garden: three routines in a ring, one round per bed.
    local procedure WalkGarden(BedsLeft: Integer; PickNow: Boolean)
    begin
        TendBed(PickNow, BedsLeft);
    end;

    local procedure TendBed(PickNow: Boolean; BedsLeft: Integer)
    begin
        if PickNow then
            CarryToShed();
        NextBed(BedsLeft, PickNow);
    end;

    local procedure NextBed(BedsLeft: Integer; PickNow: Boolean)
    begin
        if BedsLeft > 1 then
            WalkGarden(BedsLeft - 1, PickNow);
    end;

    procedure WaterWholeGarden()
    begin
        WalkGarden(4, false);
    end;

    procedure PickWholeGarden()
    begin
        WalkGarden(4, true);
    end;

    // Both through the ring (where the cone keeps no guard): the watering
    // round is the short way to the basket and never fills it, the picking
    // round is the long way, so the witness search lists the dead way first.
    procedure WaterThenPick()
    begin
        RestInShade();
        WalkGarden(4, false); // the dead call
    end;

    local procedure RestInShade()
    begin
        ReturnToBeds();
    end;

    local procedure ReturnToBeds()
    begin
        WalkGarden(4, true);
    end;

    // The flag does not keep the caller's value.
    procedure PickAfterAll()
    begin
        TendRowAfterRain(false);
    end;

    local procedure TendRowAfterRain(PickNow: Boolean)
    begin
        PickNow := true;
        if PickNow then
            CarryToShed();
    end;

    procedure PickOnAdvice()
    begin
        TendRowWithGardener(false);
    end;

    local procedure TendRowWithGardener(PickNow: Boolean)
    begin
        AskGardener(PickNow);
        if PickNow then
            CarryToShed();
    end;

    local procedure AskGardener(var Advice: Boolean)
    begin
        Advice := not Advice;
    end;
}
"#;

fn alsem(cwd: &Path, args: &[&str]) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .current_dir(cwd)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    crate::as_v3(serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "{args:?}: {e}; stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        )
    }))
}

#[test]
fn a_write_behind_a_literal_false_guard_is_not_a_write() {
    dead_path_answers(SOURCE);
}

/// TLS-43: the same answers when the flag carries a non-ASCII capital
/// (`ÆPickNow`). The literal-value pass (`literal_values::fold`) and the cone's
/// `param_guard` match the parameter's name against the L2 rows (guards,
/// assignments, argument bindings), which fold with `fold_identifier`.
///
/// Discrimination (2026-12-29): `literal_values::fold` back on
/// `to_ascii_lowercase` fails this test (`PickOnAdvice` answers a wrong `no`);
/// restored, it passes. **Limit** (2026-11-13): `param_guard::frame_guards`' two compares
/// back on the ASCII fold, alone, still pass: on these shapes the literal-value
/// pass decides the same answers. Both broken together fail as above.
#[test]
fn a_write_behind_a_nordic_flag_is_read_alike() {
    let nordic = SOURCE.replace("PickNow", "ÆPickNow");
    assert_ne!(nordic, SOURCE, "precondition: the names were renamed");
    dead_path_answers(&nordic);
}

/// TLS-43 review (sol r1): `prove throws-error --match` searches message
/// TEXT, which is prose, not an identifier: it keeps Unicode's full
/// lowercase, so a typed `ος` finds a message `ΟΣ` (whose word-final `Σ`
/// lowercases to `ς`; the identifier fold would give `σ` and miss).
///
/// DISCRIMINATION (2026-11-13): `match_text_on` folding the message text and
/// the needle with `fold_identifier` (TLS-43's earlier head) answers `no`
/// here; restored, `yes`.
#[test]
fn a_message_match_lowercases_prose_not_identifiers() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"23232323-0000-4000-8000-000000000043","name":"G43","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("src/Greek.al"),
        "codeunit 50430 \"G43 Greek\"\n{\n    procedure Fail()\n    begin\n        Error('ΟΣ');\n    end;\n\n    procedure FailLabel()\n    var\n        µLetiErr: Label 'x';\n    begin\n        Error(µLetiErr);\n    end;\n}\n",
    )
    .unwrap();
    let inv = alsem(
        t.path(),
        &["fingerprint", "ws", "--inventory-only", "--format", "json"],
    );
    let id_of = |name: &str| -> String {
        inv["payload"]["routineInventory"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["routineName"] == name)
            .unwrap_or_else(|| panic!("precondition: {name} is in the inventory"))
            ["stableRoutineId"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let matched = |routine: &str, needle: &str| -> serde_json::Value {
        alsem(
            t.path(),
            &[
                "prove",
                "ws",
                &id_of(routine),
                "throws-error",
                "--match",
                needle,
                "--deterministic",
            ],
        )["payload"]["result"]
            .clone()
    };
    let r = matched("Fail", "ος");
    assert_eq!(r["answer"], "yes", "the message matches: {r}");
    // The variable holding the message is an identifier: micro `µLetiErr` folds to
    // `μletierr` (Greek mu: one identifier char to the compiler, ENG-131), so the
    // Greek `μleti` finds it (its text 'x' cannot match), where `to_lowercase`
    // keeps `µ` and `μ` apart. Fable r6 P2 (it was `İletiErr` and `ileti`, which
    // the compiler keeps apart).
    assert_ne!("µ".to_lowercase(), "μ".to_lowercase(), "precondition");
    let r = matched("FailLabel", "μleti");
    assert_eq!(r["answer"], "yes", "the message variable matches: {r}");
}

fn dead_path_answers(source: &str) {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"23232323-0000-4000-8000-000000000023","name":"G23","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/Shapes.al"), source).unwrap();
    let inv = alsem(
        t.path(),
        &["fingerprint", "ws", "--inventory-only", "--format", "json"],
    );
    let id_of = |name: &str| -> String {
        inv["payload"]["routineInventory"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["routineName"] == name)
            .unwrap_or_else(|| panic!("precondition: routine {name} is in the inventory"))
            ["stableRoutineId"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let prove = |name: &str| -> serde_json::Value {
        alsem(
            t.path(),
            &[
                "prove",
                "ws",
                &id_of(name),
                "writes-table:G23 Basket",
                "--deterministic",
            ],
        )["payload"]["result"]
            .clone()
    };

    for routine in ["WaterRow", "WaterWholeGarden"] {
        let r = prove(routine);
        assert_eq!(r["answer"], "no", "{routine}: the only path is dead: {r}");
        assert_eq!(r["obligations"]["coverageComplete"], true, "{r}");
    }

    for routine in [
        "PickRow",
        "PickWholeGarden",
        "TendRowAsAsked",
        "PickAfterAll",
        "PickOnAdvice",
    ] {
        let r = prove(routine);
        assert_eq!(r["answer"], "yes", "{routine}: the path can run: {r}");
    }

    // The evidence lists only paths that can run, never one through the dead
    // `WalkGarden(4, false)` call; with the live path left unlisted (the
    // witness search took the short dead one), it says so (`viaPathsTruncated`).
    let dead_line = source
        .lines()
        .position(|l| l.contains("// the dead call"))
        .expect("the dead call is in SOURCE");
    let both = prove("WaterThenPick");
    assert_eq!(both["answer"], "yes", "{both}");
    let evidence = both["evidence"]
        .as_array()
        .unwrap_or_else(|| panic!("evidence: {both}"));
    let first_hop_lines: Vec<u64> = evidence
        .iter()
        .flat_map(|e| e["viaPaths"].as_array().cloned().unwrap_or_default())
        .filter_map(|p| p[0]["anchor"]["line"].as_u64())
        .collect();
    assert!(
        evidence
            .iter()
            .all(|e| e["viaPaths"].as_array().is_some_and(|p| !p.is_empty())
                || e["viaPathsTruncated"] == true),
        "an effect with no listed path says a live one went unlisted: {both}"
    );
    assert!(
        !first_hop_lines.contains(&(dead_line as u64)),
        "no listed path starts at the dead call (0-based line {dead_line}): {first_hop_lines:?}"
    );
}

/// MCP output wave 2, W2-1 (design §3.1): digest reads its effects after
/// the same literal pass as prove, and keeps a literal-dead row (raw) marked
/// `literalUnreachable` (refined): the `G23 Basket` insert of
/// `WaterWholeGarden` (prove: `no`) is listed, marked, and is no table its
/// 1b summary counts; `PickWholeGarden`'s live one is unmarked.
/// Break: dropping the pass from digest's read (the row loses its mark).
#[test]
fn digest_marks_a_literal_dead_write_as_prove_judges_it() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"23232323-0000-4000-8000-000000000023","name":"G23","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/Shapes.al"), SOURCE).unwrap();
    let digest = |routine: &str| -> serde_json::Value {
        alsem(
            t.path(),
            &[
                "digest",
                "ws",
                "--routine",
                routine,
                "--format",
                "json",
                "--deterministic",
                // W2-2: the 2.x document's fields.
                "--schema",
                "2",
            ],
        )
    };
    let basket_inserts = |d: &serde_json::Value| -> Vec<serde_json::Value> {
        d["payload"]["entries"][0]["effects"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["type"] == "DB_INSERT" && e["detail"]["resourceDisplay"] == "G23 Basket")
            .cloned()
            .collect()
    };
    let dead = basket_inserts(&digest("WaterWholeGarden"));
    assert!(!dead.is_empty(), "precondition: the cone lists the insert");
    assert!(
        dead.iter().all(|e| e["literalUnreachable"] == true),
        "every listed insert is marked: {dead:?}"
    );
    let live = basket_inserts(&digest("PickWholeGarden"));
    assert!(!live.is_empty(), "precondition");
    assert!(
        live.iter().all(|e| e.get("literalUnreachable").is_none()),
        "{live:?}"
    );
}

/// Output step 1b (astra top 5): `query effects` keeps every L4 row and its
/// `via` (spec §12.2; another program reads them), and marks each row's route as
/// the cone judges it after the literal pass (`literalRoute`):
/// - `WaterWholeGarden`: the insert is literal-dead in the cone (recursive
///   SCC, `literal_reach`): `ruledOut`;
/// - `WaterRow`: the cone's parameter guard drops it (singleton SCCs), so no
///   cone effect originates from it: `notInCone`;
/// - `WaterThenPick`: the index's first hop is the dead `WalkGarden(4, false)`
///   call, the cone's live route enters through `RestInShade`: `otherRoute`;
/// - `PickRow`, `PickWholeGarden`, `TendRowAsAsked`: the cone's route enters
///   through the row's first hop: `coneRoute`, no human mark.
///
/// Discrimination (2026-12-29), each break in `ConeRoutes::judge`, each
/// restored: dropping the `literal_unreachable` check fails at
/// `WaterWholeGarden` (`coneRoute`); dropping the `NotInCone` check fails at
/// `WaterRow` (not judged, `null`); comparing the witness's first step as
/// always equal fails at `WaterThenPick` (`coneRoute`).
#[test]
fn query_effects_marks_routes_the_literal_arguments_rule_out() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"23232323-0000-4000-8000-000000000023","name":"G23","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/Shapes.al"), SOURCE).unwrap();
    let query = |routine: &str| -> serde_json::Value {
        alsem(
            t.path(),
            &[
                "query",
                "effects",
                "ws",
                "--routine",
                routine,
                "--format",
                "json",
                "--deterministic",
            ],
        )["payload"]
            .clone()
    };
    let human = |routine: &str| -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args(["query", "effects", "ws", "--routine", routine])
            .current_dir(t.path())
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    for (routine, status, hop, cone_hop) in [
        ("WaterWholeGarden", "ruledOut", "WalkGarden", None),
        ("WaterRow", "notInCone", "TendRow", None),
        (
            "WaterThenPick",
            "otherRoute",
            "WalkGarden",
            Some("Codeunit \"G23 Garden\"::RestInShade"),
        ),
        ("PickRow", "coneRoute", "TendRow", None),
        ("PickWholeGarden", "coneRoute", "WalkGarden", None),
        ("TendRowAsAsked", "coneRoute", "TendRow", None),
    ] {
        let p = query(routine);
        let rows = p["effects"].as_array().unwrap();
        assert_eq!(rows.len(), 1, "{routine}: the row is kept: {p}");
        let row = &rows[0];
        assert_eq!(row["op"], "Insert", "{routine}: {row}");
        assert_eq!(row["via"], "inherited", "{routine}: `via` unchanged: {row}");
        assert_eq!(row["firstHop"]["display"], hop, "{routine}: {row}");
        assert_eq!(row["literalRoute"]["status"], status, "{routine}: {row}");
        assert_eq!(
            row["literalRoute"]["coneFirstHop"]["display"].as_str(),
            cone_hop,
            "{routine}: {row}"
        );
        let text = human(routine);
        let marked = text.contains("ruled out by the root's literal arguments")
            || text.contains("the cone keeps no live route through it");
        assert_eq!(marked, status != "coneRoute", "{routine}: {text}");
    }
}
