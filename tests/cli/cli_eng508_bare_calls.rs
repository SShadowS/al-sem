//! ENG-508: a BARE call in a table routine to a table procedure runs on the routine's own `Rec`, as
//! `Rec.Proc()` would, so a procedure that loads its `Rec` loads the caller's. d11 (Modify without Get)
//! reads it at the call (`Rec := N; LoadMe(); Modify();`), along the path walk, and through the per-run
//! summary (`X.Wrapper(); X.Modify();` where `Wrapper` calls `LoadMe()` bare). A bare call that loads
//! nothing stays a non-load.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

const SOURCE: &str = r#"table 50508 "B Entry"
{
    fields { field(1; K; Integer) { } field(2; V; Integer) { } }
    keys { key(PK; K) { } }

    procedure LoadMe()
    begin
        Rec.Get(1);
    end;

    procedure NoLoad()
    begin
        V := 1;
    end;

    // Its `Rec` is loaded through the bare call: callers' `X.Wrapper()` loads X.
    procedure Wrapper()
    begin
        LoadMe();
    end;

    procedure WrapperNoLoad()
    begin
        NoLoad();
    end;

    // Silent: the copy unloads `Rec`, the bare call loads it again.
    procedure ReloadByBareCall()
    var
        N: Record "B Entry";
    begin
        Rec := N;
        LoadMe();
        Modify();
    end;

    // Reported: the bare call loads nothing.
    procedure BareCallNoLoad()
    var
        N: Record "B Entry";
    begin
        Rec := N;
        NoLoad();
        Modify();
    end;

    // Reported: the reload runs after the write.
    procedure BareCallAfter()
    var
        N: Record "B Entry";
    begin
        Rec := N;
        Modify();
        LoadMe();
    end;

    // Silent: the path walk's may-rule reads a bare table-procedure call as run ON `Rec` (as it reads
    // `Rec.NoLoad()`), so it may leave `Rec` loaded; the text-order rule has the `Get`. This pins the walk's
    // rule, not the ideal verdict: `NoLoad` loads nothing, so the `Modify` writes N's state (Fable r1 F4).
    // `Rec.NoLoad()` is silent today for the same reason.
    procedure BareRunsOnRecInWalk()
    var
        N: Record "B Entry";
    begin
        Rec.Get(1);
        Rec := N;
        NoLoad();
        Modify();
    end;

    // Reported: a member call runs on its receiver, not on `Rec` (Fable r2 N1: only a BARE call is `Rec`'s).
    procedure MemberCallOnOther()
    var
        N, Other: Record "B Entry";
    begin
        Rec := N;
        Other.LoadMe();
        Modify();
    end;

    // Reported: a bare platform call (`Message`) is no table procedure, so the walk's may-rule does not apply
    // (Fable r1 F2).
    procedure BarePlatformCallInWalk()
    var
        N: Record "B Entry";
    begin
        Rec.Get(1);
        Rec := N;
        Message('x');
        Modify();
    end;

    // d21: silent, the bare call loads `Rec` before the read.
    procedure ReadAfterBareReload()
    var
        N: Record "B Entry";
    begin
        Rec := N;
        LoadMe();
        TestField(V);
    end;

    // d21: reported, the bare call loads nothing.
    procedure ReadAfterBareNoLoad()
    var
        N: Record "B Entry";
    begin
        Rec := N;
        NoLoad();
        TestField(V);
    end;

    // Silent: the path walk sees the bare reload on the only path to the write.
    procedure BareReloadInBranch(B: Boolean)
    var
        N: Record "B Entry";
    begin
        Rec := N;
        if B then
            LoadMe()
        else
            LoadMe();
        Modify();
    end;
}

codeunit 50509 "B Mgt"
{
    // Silent: `Wrapper` loads its `Rec` through a bare call.
    procedure ViaWrapper()
    var
        X: Record "B Entry";
    begin
        X.Wrapper();
        X.Modify();
    end;

    // Reported: `WrapperNoLoad` loads nothing.
    procedure ViaWrapperNoLoad()
    var
        X: Record "B Entry";
    begin
        X.WrapperNoLoad();
        X.Modify();
    end;
}
"#;

fn reported(dir: &Path, detector: &str) -> BTreeSet<String> {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze", "ws", "--single-app", "--format", "json"])
        .current_dir(dir)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}; stderr: {}", String::from_utf8_lossy(&out.stderr)));
    v["payload"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["detector"] == detector)
        .map(|f| {
            f["primaryLocation"]["routineName"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect()
}

/// DISCRIMINATION (2026-12-08, each break restored and green): `call_site_loads` without its bare tier 3
/// reports `ReloadByBareCall` and `BareReloadInBranch` (and ENG-499's `ReloadByCallField`, whose own helper
/// this replaced); `call_may_load` without its bare arm reports `BareRunsOnRecInWalk`; `param_loads` without
/// its bare callers entry reports `ViaWrapper`. Fable r1 round (2026-12-08, each restored and green): the bare
/// tier 3 off also reports d21's `ReadAfterBareReload`; `call_may_load`'s bare arm without its table-procedure
/// check (`receiver_procedure`) drops `BarePlatformCallInWalk`. Fable r2 N1: `bare_call_record` answering for
/// any callee shape (its `PCallee::Bare` test off) drops `MemberCallOnOther`.
#[test]
fn a_bare_call_in_a_table_routine_loads_its_own_rec() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e508e508-0000-4000-8000-000000000508","name":"E508","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/a.al"), SOURCE).unwrap();
    let set = |names: &[&str]| names.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
    assert_eq!(
        (
            reported(t.path(), "d11-modify-without-get"),
            reported(t.path(), "d21-read-without-load")
        ),
        (
            set(&[
                "BareCallAfter",
                "BareCallNoLoad",
                "BarePlatformCallInWalk",
                "MemberCallOnOther",
                "ViaWrapperNoLoad"
            ]),
            set(&["ReadAfterBareNoLoad"])
        )
    );
}
