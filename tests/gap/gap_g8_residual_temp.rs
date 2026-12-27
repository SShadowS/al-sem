//! Gap G-8 (docs/engine-gaps.md): residual global / by-var-param temp
//! resolution gaps — INVESTIGATION + regression guard.
//!
//! Two shapes were reported still resolving "uncertain" after the temp-state
//! epoch:
//!
//! 1. **Case A — codeunit-global temporary record**: ops on the global in loops
//!    flagged temp-uncertain. The epoch's
//!    Task-3 object-global promotion (`l3_workspace.rs`) + pass-2a rebind
//!    (`record_types.rs`) should already resolve these `Known(true)` — note the
//!    referenced table ("Reason Code") is a BASE-APP table that is NOT in the
//!    workspace, so the resolution must come from the `temporary` keyword on the
//!    var declaration alone, never from table lookup.
//!
//! 2. **Case B — by-var param**: it is PD(i), with the `temporary` keyword or
//!    without it (ENG-1026: BC writes a physical record passed to it). A PD op
//!    whose path roots in its own routine (no caller hop) is what all its callers
//!    pass, and "uncertain" when they differ or not all are seen (ENG-1073);
//!    with the keyword d1 takes the author's word until a caller is known to
//!    pass a physical record.
//!
//! Asserts both the L3 resolution and the real d1 detector pipeline, mirroring
//! tests/gap_g2_runtime_temp.rs.

use al_sem::engine::l5::detectors::registered_detectors;
use al_sem::engine::l5::finding::Finding;
use al_sem::engine::l5::registry::run_detectors;
use al_sem::program::model::program_calls::assemble_and_resolve_inline_program_default;

const APP_GUID: &str = "11111111-0000-0000-0000-0000000g8abc";

/// The findings of d1.
fn run_d1(files: &[(String, String)]) -> Vec<Finding> {
    let resolved = assemble_and_resolve_inline_program_default(files, APP_GUID);
    let detectors: Vec<_> = registered_detectors()
        .into_iter()
        .filter(|d| d.name == "d1-db-op-in-loop")
        .collect();
    assert_eq!(detectors.len(), 1, "d1 must be registered exactly once");
    run_detectors(&resolved, &detectors).findings
}

fn al(name: &str, body: &str) -> (String, String) {
    (format!("src/{name}.al"), body.to_string())
}

// =============================================================================
// Case A — codeunit-global `temporary` record
// =============================================================================

/// A codeunit-level GLOBAL `temporary` record over a table that is NOT in the
/// workspace: one routine inserts in a loop, another deletes in one.
const GLOBAL_SRC: &str = r#"
codeunit 50980 "G8 Basket"
{
    procedure Fill(Wanted: Integer)
    var
        Nr: Integer;
    begin
        for Nr := 1 to Wanted do begin
            Kept.Code := Format(Nr);
            Kept.Insert();
        end;
    end;

    procedure TakeOut()
    begin
        while Kept.FindFirst() do
            Kept.Delete();
    end;

    var
        Kept: Record "Reason Code" temporary;
}
"#;

/// CONTROL: the global WITHOUT the `temporary` keyword — must stay
/// Known(false) (physical) and d1 must keep firing above info.
const GLOBAL_CONTROL_SRC: &str = r#"
codeunit 50981 "G8 Basket Plain"
{
    procedure Fill(Wanted: Integer)
    var
        Nr: Integer;
    begin
        for Nr := 1 to Wanted do begin
            Stored.Code := Format(Nr);
            Stored.Insert();
        end;
    end;

    var
        Stored: Record "Reason Code";
}
"#;

#[test]
fn case_a_global_temporary_record_ops_resolve_known_true() {
    let files = [al("G8Basket", GLOBAL_SRC)];
    let resolved = assemble_and_resolve_inline_program_default(&files, APP_GUID);

    let fill = resolved
        .routine_by_name("Fill")
        .expect("Fill must be resolved");
    assert_eq!(
        fill.record_var_scope("Kept").as_deref(),
        Some("global"),
        "Kept must be the PROMOTED object-global record var",
    );
    assert_eq!(
        fill.record_var_temp_known("Kept"),
        Some(true),
        "a codeunit-global `Record \"Reason Code\" temporary` var must resolve \
         Known(true) — from the `temporary` keyword alone (the table is NOT in \
         the workspace)",
    );
    assert_eq!(
        fill.first_record_op_temp_known("Kept"),
        Some(true),
        "`Kept.Insert()` in a loop must resolve Known(true) via the \
         Task-3 promotion + pass-2a rebind",
    );

    let take_out = resolved
        .routine_by_name("TakeOut")
        .expect("TakeOut must be resolved");
    assert_eq!(
        take_out.first_record_op_temp_known("Kept"),
        Some(true),
        "`Kept.FindFirst()` must also resolve Known(true) — \
         the promotion reaches EVERY routine of the object",
    );
}

#[test]
fn case_a_d1_leaves_out_global_temp_in_loop_insert() {
    let findings = run_d1(&[al("G8Basket", GLOBAL_SRC)]);
    assert!(
        findings.is_empty(),
        "d1 must leave out in-loop ops on the codeunit-global temporary record \
         (Known(true) tempness, ENG-754); got: {findings:#?}"
    );
}

#[test]
fn case_a_control_non_temp_global_stays_physical_and_d1_fires() {
    let files = [al("G8BasketPlain", GLOBAL_CONTROL_SRC)];
    let resolved = assemble_and_resolve_inline_program_default(&files, APP_GUID);

    let fill = resolved
        .routine_by_name("Fill")
        .expect("Fill must be resolved");
    assert_eq!(
        fill.first_record_op_temp_known("Stored"),
        Some(false),
        "a codeunit-global record WITHOUT `temporary` must resolve Known(false)",
    );

    let findings = run_d1(&files);
    assert!(
        findings.iter().any(|f| f.severity != "info"),
        "d1 must keep firing (above info) on the non-temp global's in-loop Insert",
    );
}

/// The FORWARDED global: the temp global is passed BY-VAR into a local helper
/// whose keyword-less by-var param does the op, with the CALL inside the
/// caller's loop. The d1 transitive path is
/// `FillByHelper(loop) → PutIn → Target.Insert()`; the terminal op is
/// parameter-dependent and per-path resolution must chase the hop binding back
/// to the PROMOTED global's Known(true).
const FORWARDING_SRC: &str = r#"
codeunit 50985 "G8 Fwd Basket"
{
    procedure FillByHelper(Wanted: Integer)
    var
        Nr: Integer;
    begin
        while Nr < Wanted do begin
            Nr += 1;
            PutIn(Format(Nr), Kept);
        end;
    end;

    local procedure PutIn(NewCode: Code[10]; var Target: Record "Reason Code")
    begin
        Target.Code := NewCode;
        Target.Insert();
    end;

    var
        Kept: Record "Reason Code" temporary;
}
"#;

/// CONTROL: the same helper, but the global is NOT temporary — the
/// transitive finding must keep firing above info.
const FORWARDING_CONTROL_SRC: &str = r#"
codeunit 50986 "G8 Fwd Basket Plain"
{
    procedure FillByHelper(Wanted: Integer)
    var
        Nr: Integer;
    begin
        while Nr < Wanted do begin
            Nr += 1;
            PutIn(Format(Nr), Stored);
        end;
    end;

    local procedure PutIn(NewCode: Code[10]; var Target: Record "Reason Code")
    begin
        Target.Code := NewCode;
        Target.Insert();
    end;

    var
        Stored: Record "Reason Code";
}
"#;

#[test]
fn case_a_forwarded_global_temp_is_left_out_along_path() {
    let findings = run_d1(&[al("G8FwdBasket", FORWARDING_SRC)]);
    assert!(
        findings.is_empty(),
        "the by-var-forwarded GLOBAL temp record must resolve Known(true) along \
         the path (promoted-global binding → PD substitution), so d1 leaves it \
         out (ENG-754); got: {findings:#?}"
    );
}

#[test]
fn case_a_control_forwarded_non_temp_global_keeps_firing() {
    let findings = run_d1(&[al("G8FwdBasketPlain", FORWARDING_CONTROL_SRC)]);
    assert!(
        findings.iter().any(|f| f.severity != "info"),
        "forwarding a NON-temp global into the helper must keep the transitive \
         d1 finding above info; all: {:?}",
        findings
            .iter()
            .map(|f| (&f.severity, &f.title))
            .collect::<Vec<_>>()
    );
}

// =============================================================================
// Case B — by-var params
// =============================================================================

/// The table is in-workspace and NOT TableType=Temporary, so no table-level
/// override can mask the param-level resolution.
const SHELF_SRC: &str = r#"
table 50982 "G8 Shelf"
{
    fields { field(1; Level; Integer) { } }
}
"#;

/// A by-var param is its caller's record, with the keyword or without it: PD,
/// unproven in isolation (ENG-1026).
const MARKED_SRC: &str = r#"
codeunit 50983 "G8 Marked Builder"
{
    procedure BuildMarked(Levels: Integer; var Shelf: Record "G8 Shelf" temporary)
    begin
        for Shelf.Level := 1 to Levels do
            Shelf.Insert();
    end;
}
"#;

const PLAIN_SRC: &str = r#"
codeunit 50984 "G8 Plain Builder"
{
    procedure BuildPlain(Levels: Integer; var Shelf: Record "G8 Shelf")
    begin
        for Shelf.Level := 1 to Levels do
            Shelf.Insert();
    end;
}
"#;

/// Callers that pass a temporary LOCAL.
const MARKED_CALLER_SRC: &str = r#"
codeunit 50987 "G8 Marked Caller"
{
    trigger OnRun()
    var
        Builder: Codeunit "G8 Marked Builder";
        Draft: Record "G8 Shelf" temporary;
    begin
        Builder.BuildMarked(4, Draft);
    end;
}
"#;

const PLAIN_CALLER_SRC: &str = r#"
codeunit 50988 "G8 Plain Caller"
{
    trigger OnRun()
    var
        Builder: Codeunit "G8 Plain Builder";
        Draft: Record "G8 Shelf" temporary;
    begin
        Builder.BuildPlain(4, Draft);
    end;
}
"#;

#[test]
fn case_b_keyword_temp_by_var_param_is_its_callers_record() {
    let files = [al("G8Shelf", SHELF_SRC), al("G8Marked", MARKED_SRC)];
    let resolved = assemble_and_resolve_inline_program_default(&files, APP_GUID);

    let routine = resolved
        .routine_by_name("BuildMarked")
        .expect("BuildMarked must be resolved");
    // ENG-1026: BC writes a physical record passed to it, whatever the keyword says.
    assert_eq!(routine.record_var_temp_known("Shelf"), None);
    assert_eq!(routine.first_record_op_temp_known("Shelf"), None);
}

#[test]
fn case_b_d1_leaves_out_a_keyword_temp_param_only_for_a_temporary_caller() {
    // ENG-754: BC takes a physical record for a `var ... temporary` parameter and
    // writes it, so the keyword alone proves nothing: the callers decide.
    let files = [
        al("G8Shelf", SHELF_SRC),
        al("G8Marked", MARKED_SRC),
        al("G8MarkedCaller", MARKED_CALLER_SRC),
    ];
    let kept = run_d1(&files[..2]);
    assert_eq!(kept.len(), 1, "no caller seen keeps it; got: {kept:#?}");

    let findings = run_d1(&files);
    assert!(
        findings.is_empty(),
        "a temporary caller drops it; got: {findings:#?}"
    );
}

#[test]
fn case_b_keywordless_by_var_param_is_pd_and_its_callers_decide_in_d1() {
    // The keyword-LESS by-var param is parameter-dependent in the model. d1's path
    // starts in BuildPlain itself, so d1 asks its callers (ENG-1073): without one
    // the record is uncertain, and with only the temporary local it is temporary.
    let files = [
        al("G8Shelf", SHELF_SRC),
        al("G8Plain", PLAIN_SRC),
        al("G8PlainCaller", PLAIN_CALLER_SRC),
    ];
    let resolved = assemble_and_resolve_inline_program_default(&files, APP_GUID);

    let plain = resolved
        .routine_by_name("BuildPlain")
        .expect("BuildPlain must be resolved");
    assert_ne!(
        plain.record_var_temp_known("Shelf"),
        Some(true),
        "a by-var param WITHOUT the temporary keyword must NOT be Known(true) \
         in isolation (it is parameter-dependent)",
    );
    assert_ne!(
        plain.first_record_op_temp_known("Shelf"),
        Some(true),
        "`Shelf.Insert()` must stay parameter-dependent/unknown — only a caller \
         path can bind it",
    );

    let severities = |files: &[(String, String)]| {
        run_d1(files)
            .iter()
            .filter(|f| f.root_cause.contains("BuildPlain"))
            .map(|f| f.severity.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(severities(&files[..2]), ["medium"], "no caller seen");
    assert!(severities(&files).is_empty(), "the caller's is temporary");
}
