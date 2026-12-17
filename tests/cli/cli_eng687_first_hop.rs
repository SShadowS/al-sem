//! ENG-687: `query effects`' `firstHop` is the first direct callee, in
//! `DbEffectQuery::direct_callees`' order (sorted by INTERNAL routine id), whose summary holds the
//! row's whole contribution; never the call order. (ENG-687 tried a per-routine cache in
//! `FirstHops` and dropped it: it re-read a shared callee once per asking routine, O(N*M) on
//! `query touches --direction up --all`. This test is what it left.)
//!
//! Shape: `Go` calls `HopA` and `HopB` (both call orders are run); both call `Write`, which inserts
//! into `H Log`. `Go`'s one row is held by BOTH callees, so the order decides. Both call orders must
//! give the same hop. The hop itself is `HopB` because HopB's internal id sorts first; the internal
//! id is a hash the answer does not print, so it cannot be derived from the payload: a change to the
//! internal id scheme may flip it to `HopA` (re-pin then; the equality across call orders stays).
//!
//! Discrimination (made by hand, run, restored): `FirstHops::of` reading the callees from the end
//! (`callees.iter().rev()`) answered `HopA`, failing the pin.

use std::process::Command;

fn al(first: &str, second: &str) -> String {
    format!(
        r#"table 50871 "H Log"
{{
    fields {{ field(1; K; Integer) {{ }} }}
    keys {{ key(PK; K) {{ }} }}
}}
codeunit 50870 "H Hop"
{{
    procedure Go()
    begin
        {first}();
        {second}();
    end;

    procedure HopA()
    begin
        Write();
    end;

    procedure HopB()
    begin
        Write();
    end;

    procedure Write()
    var
        L: Record "H Log";
    begin
        L.Insert();
    end;
}}
"#
    )
}

/// `Go`'s one row's first hop, as a selector.
fn first_hop(first: &str, second: &str) -> String {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e687e687-0000-4000-8000-000000000687","name":"ENG687","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src").join("h.al"), al(first, second)).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args([
            "query",
            "effects",
            "ws",
            "--routine",
            "H Hop::Go",
            "--format",
            "json",
            "--deterministic",
        ])
        .current_dir(t.path())
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "query effects failed: {:?}; stderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}; stderr: {}", String::from_utf8_lossy(&out.stderr)));
    let payload = &doc["payload"];
    let effects = payload["effects"].as_array().expect("effects");
    assert_eq!(
        effects.len(),
        1,
        "precondition: Go has one row: {payload:#}"
    );
    let hop = effects[0]["firstHop"].as_str().expect("a first hop");
    payload["routines"][hop]["selector"]
        .as_str()
        .expect("the hop's selector")
        .to_string()
}

#[test]
fn first_hop_is_the_first_callee_holding_the_row() {
    let ab = first_hop("HopA", "HopB");
    let ba = first_hop("HopB", "HopA");
    assert_eq!(ab, ba, "the first hop must not follow the call order");
    assert_eq!(ab, "Codeunit \"H Hop\"::HopB");
}
