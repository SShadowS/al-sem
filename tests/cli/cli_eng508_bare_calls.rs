//! ENG-508: a BARE call in a table routine to a table procedure runs on the routine's own `Rec`, as
//! `Rec.Proc()` would, so a procedure that loads its `Rec` loads the caller's. d11 (Modify without Get)
//! reads it at the call (`Rec := N; LoadMe(); Modify();`), along the path walk, and through the per-run
//! summary (`X.Wrapper(); X.Modify();` where `Wrapper` calls `LoadMe()` bare). A bare call that loads
//! nothing stays a non-load, and so does one inside `with X do` (ENG-509, folded in: it may run on `X`).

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

    // sol r2: loads `Rec`, then restores the record it was handed, so its caller's `Rec` ends unloaded.
    procedure LoadThenRestore()
    var
        Saved: Record "B Entry";
    begin
        Saved := Rec;
        Rec.Get(1);
        Rec := Saved;
    end;

    procedure WrapperRestore()
    begin
        LoadThenRestore();
    end;

    // Reported (sol r2): the bare callee restores the record after its load.
    procedure BareCalleeRestores()
    var
        N: Record "B Entry";
    begin
        Rec := N;
        LoadThenRestore();
        Modify();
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

    // Reported (sol r1 (1)): the walk counts a bare table-procedure call as a reload only when the
    // procedure loads its `Rec`; `NoLoad` does not, so the `Modify` writes N's state. (`Rec.NoLoad()`, the
    // member spelling, is still silent: master behaviour, carded.)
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

    // d21 reported (sol r1 (1)): the d21 spelling of `BareRunsOnRecInWalk`.
    procedure BareNoLoadInWalkRead()
    var
        N: Record "B Entry";
    begin
        Rec.Get(1);
        Rec := N;
        NoLoad();
        TestField(V);
    end;

    procedure LoadLater(): Boolean
    begin
        Rec.Get(2);
        exit(true);
    end;

    // Reported (sol r1 (2)): the reloading call stands in a `case` label AFTER the write; the statement tree
    // holds no label calls, and the walk's fallback for unseen calls must not count a call after the write.
    procedure CaseLabelAfterWrite()
    var
        N: Record "B Entry";
    begin
        Rec.Get(1);
        Rec := N;
        K := 1;
        Modify();
        case true of
            LoadLater():
                Message('loaded');
        end;
    end;

    // Reported (Fable r3): the reloading `case` label call stands before the write, but `Rec := N` between
    // them discards what it loaded; the walk's fallback must not count it.
    procedure CaseLabelThenKill()
    var
        N: Record "B Entry";
    begin
        case true of
            LoadLater():
                Message('loaded');
        end;
        Rec := N;
        K := 1;
        Modify();
    end;

    // Reported (sol r1 (4), ENG-509): inside `with Other do`, the bare `LoadMe()` runs on `Other`.
    procedure WithOtherLoads()
    var
        N, Other: Record "B Entry";
    begin
        Rec := N;
        K := 1;
        with Other do
            LoadMe();
        Rec.Modify();
    end;

    // Reported (sol r1 (5)): the bare call loads `Rec`, not the local `X`.
    procedure BareLoadThenOtherModify()
    var
        X: Record "B Entry";
    begin
        LoadMe();
        X.Modify();
    end;

    // Reported (sol r1 (5)): the walk's bare rule is about `Rec`, never about another record.
    procedure WalkOtherAfterBare()
    var
        N, X: Record "B Entry";
    begin
        X.Get(1);
        X := N;
        NoLoad();
        X.Modify();
    end;
}

table 50510 "B Valid"
{
    fields
    {
        field(1; K; Integer) { }
        // sol r1 (3): the reload is undone (`Rec := Saved`), so the Modify writes the caller's partial record.
        field(2; Restored; Integer)
        {
            trigger OnValidate()
            begin
                ReloadThenRestore();
                Modify();
            end;
        }
        // ENG-509: `SaveMe()` inside `with Other do` binds to `Other`'s `SaveMe` and writes `Other`. The write path
        // cannot tell the `with` target yet (ENG-595 leaves the call unresolved), so it follows the own `SaveMe`: a
        // possible write of the validated record (precise binding ENG-576).
        field(3; WithSave; Integer)
        {
            trigger OnValidate()
            var
                Other: Record "B Valid";
            begin
                with Other do
                    SaveMe();
            end;
        }
        // `with Rec do SaveMe();` writes the validated record (orch ruling on ENG-508: under `with`, a write is a maybe).
        field(4; WithRecSave; Integer)
        {
            trigger OnValidate()
            begin
                with Rec do
                    SaveMe();
            end;
        }
        // ENG-508 (orch ruling, after ENG-595): "B Entry" has no `SaveMe`, so AL binds the bare name to this table's
        // own `SaveMe`, which writes the validated record. The resolver leaves the call unresolved under `with`;
        // the write path follows the own procedure.
        field(5; WithEntrySave; Integer)
        {
            trigger OnValidate()
            var
                E: Record "B Entry";
            begin
                with E do
                    SaveMe();
            end;
        }
    }
    keys { key(PK; K) { } }

    procedure LoadMe()
    begin
        Rec.Get(2);
    end;

    procedure SaveMe()
    begin
        Rec.Modify();
    end;

    local procedure ReloadThenRestore()
    var
        Saved: Record "B Valid";
    begin
        Saved := Rec;
        LoadMe();
        Rec := Saved;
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

    // Reported (sol r2): `WrapperRestore`'s bare callee ends with its `Rec` restored, as on master.
    procedure ViaWrapperRestore()
    var
        X: Record "B Entry";
    begin
        X.WrapperRestore();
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

    // Reported (ENG-499's Validate; sol r1 (3)): the OnValidate's reload is restored away before its Modify.
    procedure RestoredField()
    var
        A: Record "B Valid";
    begin
        A.K := 1;
        A.Validate(Restored, 5);
    end;

    // Reported, as on master: a bare write under `with` is a possible write of the validated record (ENG-576 will
    // bind it to `Other` and silence this one).
    procedure WithSaveField()
    var
        A: Record "B Valid";
    begin
        A.K := 1;
        A.Validate(WithSave, 5);
    end;

    // Reported: `with Rec do SaveMe();` writes the unloaded validated record.
    procedure WithRecSaveInValidate()
    var
        A: Record "B Valid";
    begin
        A.K := 1;
        A.Validate(WithRecSave, 5);
    end;

    // Reported: the `with E do SaveMe();` in the OnValidate runs this table's `SaveMe` on the unloaded record.
    procedure WithEntrySaveInValidate()
    var
        A: Record "B Valid";
    begin
        A.K := 1;
        A.Validate(WithEntrySave, 5);
    end;
}
"#;

fn reported(dir: &Path, detector: &str) -> BTreeSet<String> {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze", "ws", "--single-app", "--format", "json"])
        .args(["--detector", detector])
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
/// any callee shape (its `PCallee::Bare` test off) drops `MemberCallOnOther`. sol r1 (2026-12-11), each break
/// alone, restored and green: the walk's old bare arm (no load summary) back drops `BareRunsOnRecInWalk` and d21's
/// `BareNoLoadInWalkRead`; the unseen-call fallback counting a bare call after the op drops
/// `CaseLabelAfterWrite`; the bare summary hop without its whole-`Rec`-assignment check drops `RestoredField`;
/// `bare_call_record` ignoring `with` drops `WithOtherLoads` (before the orchestrator's ruling it also reported
/// the then-silent `WithSaveField`); ENG-499's write path using `bare_call_record` (no write under `with`)
/// drops `WithRecSaveInValidate` and `WithSaveField`; after ENG-595 (2026-12-15, restored and green), the write
/// path's arm for a bare call under `with` left unresolved (the own object's procedure) off drops
/// `WithEntrySaveInValidate`, `WithRecSaveInValidate` and `WithSaveField`; the bare tier's
/// identity guard (`== Some(var_lc)` as `.is_some()`) drops `BareLoadThenOtherModify`. `WalkOtherAfterBare` is a
/// regression row only: the walk now asks that same tier, so no break of its own reaches it. Fable r3: the
/// fallback without its check for a whole `Rec` assignment between call and op drops `CaseLabelThenKill`. sol r2:
/// the bare tier reading `param_loads` instead of the at-exit set drops `BareCalleeRestores`; the master set seeding
/// a bare caller without the at-exit check drops `ViaWrapperRestore` (and `ViaWrapperNoLoad`); the at-exit set
/// without its reassignment filter drops both new rows.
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
                "BareCalleeRestores",
                "BareCallNoLoad",
                "BareLoadThenOtherModify",
                "BarePlatformCallInWalk",
                "BareRunsOnRecInWalk",
                "CaseLabelAfterWrite",
                "CaseLabelThenKill",
                "MemberCallOnOther",
                "RestoredField",
                "ViaWrapperNoLoad",
                "ViaWrapperRestore",
                "WalkOtherAfterBare",
                "WithEntrySaveInValidate",
                "WithOtherLoads",
                "WithRecSaveInValidate",
                "WithSaveField"
            ]),
            set(&["BareNoLoadInWalkRead", "ReadAfterBareNoLoad"])
        )
    );
}
