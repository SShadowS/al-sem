//! Gap G-17 (docs/engine-gaps.md): d33 still misses some one-hop filters +
//! the page row-selection filter.
//!
//! (a) A procedure of the RECEIVER'S TABLE may set the filter: `Seat.Free()`
//! filters the table's implicit self record (a bare `SetFilter(...)` in the
//! method body), which is the caller's receiver. G-3's by-`var`-argument summary
//! can never match this shape, so `Seat.DeleteAll()` after it falsely fired.
//!
//! (b) `CurrPage.SetSelectionFilter(Rec)` — the platform builtin that copies
//! the page's row selection onto the argument record as filters — was not
//! recognized as a filter-setter.
//!
//! Suppression-direction guardrails (controls below): a bulk write with NO
//! prior filter still fires; a receiver method that does NOT filter its self
//! record still fires; a receiver method whose net effect is unfiltered
//! (filter then Reset) still fires; `SetSelectionFilter` on a DIFFERENT
//! record still fires.
//!
//! Drives the REAL detector over inline AL workspaces (mirrors
//! `tests/gap_g3_interproc_filter.rs`).

use al_sem::engine::l5::detectors::registered_detectors;
use al_sem::engine::l5::finding::Finding;
use al_sem::engine::l5::registry::run_detectors;
use al_sem::program::model::program_calls::assemble_and_resolve_inline_program_default;

const APP_GUID: &str = "11111111-0000-0000-0000-000000g17abc";

/// Run d33 over the two tables and one more object, and return all emitted findings.
fn run_g17_detector(object: &str) -> Vec<Finding> {
    let files = [
        ("src/G17Room.al".to_string(), ROOM_SRC.to_string()),
        ("src/G17Seat.al".to_string(), SEAT_SRC.to_string()),
        ("src/G17Object.al".to_string(), object.to_string()),
    ];
    let resolved = assemble_and_resolve_inline_program_default(&files, APP_GUID);
    let detectors: Vec<_> = registered_detectors()
        .into_iter()
        .filter(|d| d.name == "d33-unfiltered-bulk-write")
        .collect();
    assert_eq!(detectors.len(), 1, "d33 must be registered exactly once");
    run_detectors(&resolved, &detectors).findings
}

/// Whether d33 names `what` (a routine or a record variable).
fn fires_on(findings: &[Finding], what: &str) -> bool {
    findings
        .iter()
        .any(|f| f.detector == "d33-unfiltered-bulk-write" && f.root_cause.contains(what))
}

const ROOM_SRC: &str = r#"
table 50170 "G17 Room"
{
    fields
    {
        field(1; Number; Integer) { }
        field(2; Closed; Boolean) { }
    }
    keys { key(PK; Number) { } }
}
"#;

/// The table whose own methods set, skip or lift a filter on their implicit self record.
const SEAT_SRC: &str = r#"
table 50171 "G17 Seat"
{
    fields
    {
        field(1; Id; Guid) { }
        field(2; Guest; Text[80]) { }
    }
    keys { key(PK; Id) { } }

    procedure Free()
    begin
        SetFilter(Guest, '=%1', '');
    end;

    procedure HowMany(): Integer
    begin
        exit(Count());
    end;

    procedure FreeForAMoment()
    begin
        SetFilter(Guest, '=%1', '');
        Reset();
    end;
}
"#;

// --- Suppression (a): a method of the receiver's table filters it ---------------

/// `Free` filters its implicit self record, so the receiver IS filtered at the
/// `DeleteAll` — NO d33.
#[test]
fn receiver_table_method_filter_suppresses_d33() {
    let findings = run_g17_detector(
        r#"
codeunit 50172 "G17 Cleaner"
{
    procedure RemoveFreeSeats()
    var
        Seat: Record "G17 Seat";
    begin
        Seat.Free();
        Seat.DeleteAll();
    end;
}
"#,
    );
    assert!(
        !fires_on(&findings, "Seat"),
        "`Seat.Free()` filters the receiver's implicit self record before the DeleteAll — \
         d33 must not fire on Seat. findings: {findings:#?}"
    );
}

// --- Suppression (b): CurrPage.SetSelectionFilter before the bulk write ---------

/// `CurrPage.SetSelectionFilter(Room)` copies the page's row selection onto
/// `Room` as filters — the subsequent `Room.ModifyAll(..)` is scoped to the
/// selected rows. NO d33.
#[test]
fn currpage_setselectionfilter_suppresses_d33() {
    let findings = run_g17_detector(
        r#"
page 50173 "G17 Rooms"
{
    PageType = List;
    SourceTable = "G17 Room";

    actions
    {
        area(Processing)
        {
            action(CloseThem)
            {
                trigger OnAction()
                var
                    Room: Record "G17 Room";
                begin
                    CurrPage.SetSelectionFilter(Room);
                    Room.ModifyAll(Closed, true);
                end;
            }
        }
    }
}
"#,
    );
    assert!(
        findings.is_empty(),
        "CurrPage.SetSelectionFilter(Room) scopes the ModifyAll to the user's \
         selected rows — d33 must not fire. findings: {findings:#?}"
    );
}

// --- CONTROL: no filter of any kind still fires ----------------------------------

/// `DeleteAll` with NO prior filter — d33 must STILL fire
/// (suppression-direction guard).
#[test]
fn control_no_filter_still_fires() {
    let findings = run_g17_detector(
        r#"
codeunit 50174 "G17 NoFilter"
{
    procedure DeleteBlind()
    var
        Seat: Record "G17 Seat";
    begin
        Seat.DeleteAll();
    end;
}
"#,
    );
    assert!(
        fires_on(&findings, "DeleteBlind"),
        "d33 must still fire on DeleteAll with no prior filter. findings: {findings:#?}"
    );
}

// --- CONTROL: receiver method that does NOT filter its self record still fires ---

/// The receiver method only READS the record (`Count`) — it leaves no
/// filter on the receiver. d33 must STILL fire.
#[test]
fn control_non_filtering_receiver_method_still_fires() {
    let findings = run_g17_detector(
        r#"
codeunit 50175 "G17 NonFiltering"
{
    procedure DeleteAfterCount()
    var
        Seat: Record "G17 Seat";
    begin
        if Seat.HowMany() > 0 then
            Seat.DeleteAll();
    end;
}
"#,
    );
    assert!(
        fires_on(&findings, "DeleteAfterCount"),
        "d33 must still fire when the receiver method never filters its self record. \
         findings: {findings:#?}"
    );
}

// --- CONTROL: receiver method whose NET effect is unfiltered still fires ---------

/// The receiver method filters its self record but then `Reset`s it — its net
/// effect leaves the receiver unfiltered. d33 must STILL fire.
#[test]
fn control_receiver_method_filter_then_reset_still_fires() {
    let findings = run_g17_detector(
        r#"
codeunit 50176 "G17 SelfClearing"
{
    procedure DeleteAfterSelfClearing()
    var
        Seat: Record "G17 Seat";
    begin
        Seat.FreeForAMoment();
        Seat.DeleteAll();
    end;
}
"#,
    );
    assert!(
        fires_on(&findings, "DeleteAfterSelfClearing"),
        "d33 must still fire when the receiver method's net effect is unfiltered \
         (filter then Reset). findings: {findings:#?}"
    );
}

// --- CONTROL: SetSelectionFilter on a DIFFERENT record still fires ---------------

/// `CurrPage.SetSelectionFilter` targets ANOTHER record — the bulk-op record
/// stays unfiltered. d33 must STILL fire.
#[test]
fn control_setselectionfilter_other_record_still_fires() {
    let findings = run_g17_detector(
        r#"
page 50177 "G17 Other Selection"
{
    PageType = List;
    SourceTable = "G17 Room";

    actions
    {
        area(Processing)
        {
            action(ClearOthers)
            {
                trigger OnAction()
                var
                    Room: Record "G17 Room";
                    Seat: Record "G17 Seat";
                begin
                    CurrPage.SetSelectionFilter(Room);
                    Seat.DeleteAll();
                end;
            }
        }
    }
}
"#,
    );
    assert!(
        fires_on(&findings, "Seat"),
        "d33 must still fire when SetSelectionFilter targets a different record than \
         the bulk op. findings: {findings:#?}"
    );
}
