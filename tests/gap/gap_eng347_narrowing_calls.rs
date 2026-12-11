//! ENG-347: d33/d52 read every narrowing call as a filter.
//!
//! `CopyFilters`, `SetView`, `SetRecFilter` and `MarkedOnly` are not record
//! operations: they reach the model only as member call sites, which the old
//! filter rule (`SetRange`/`SetFilter` record ops) never read. `Copy` is a
//! record operation that was not in the set. So d33 (DEFAULT; `DeleteAll` =
//! critical) and d52 said "no filter" after them. The one shared rule
//! (`last_filter_event` in `src/engine/l5/detectors/mod.rs`) now reads them;
//! a later `Reset` still clears, `MarkedOnly(false)` does not narrow.
//! (`CopyFilter` is left to ENG-577: it narrows its SECOND argument's record,
//! which the lowering does not name.)
//!
//! Drives the REAL detectors over one inline workspace (mirrors
//! `gap_g17_d33_filters.rs`).

use al_sem::engine::l5::detectors::registered_detectors;
use al_sem::engine::l5::finding::Finding;
use al_sem::engine::l5::registry::run_detectors;
use al_sem::program::body::features::PCallee;
use al_sem::program::model::program_calls::assemble_and_resolve_inline_program_default;
use al_sem::program::model::workspace::Model;

const APP_GUID: &str = "11111111-0000-0000-0000-0000000e347a";
const D33: &str = "d33-unfiltered-bulk-write";
const D52: &str = "d52-bulk-write-param-no-temp-guard";

const TABLE_SRC: &str = r#"
table 50347 "E347 Line"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Qty; Integer) { }
    }
    keys { key(PK; "No.") { } }

    procedure OnlyMine()
    begin
        SetRecFilter();
    end;
}
"#;

const CODEUNIT_SRC: &str = r#"
codeunit 50347 "E347 Narrow"
{
    procedure ViaCopyFilters()
    var Src: Record "E347 Line"; DstA: Record "E347 Line";
    begin
        DstA.CopyFilters(Src);
        DstA.DeleteAll();
    end;

    procedure ResetAfterCopyFilters()
    var Src: Record "E347 Line"; DstB: Record "E347 Line";
    begin
        DstB.CopyFilters(Src);
        DstB.Reset();
        DstB.DeleteAll();
    end;

    procedure SourceOfCopyFilters()
    var SrcC: Record "E347 Line"; Dst: Record "E347 Line";
    begin
        Dst.CopyFilters(SrcC);
        SrcC.DeleteAll();
    end;

    procedure ViaSetView()
    var DstD: Record "E347 Line"; ViewText: Text;
    begin
        DstD.SetView(ViewText);
        DstD.DeleteAll();
    end;

    procedure ResetAfterSetView()
    var DstE: Record "E347 Line"; ViewText: Text;
    begin
        DstE.SetView(ViewText);
        DstE.Reset();
        DstE.DeleteAll();
    end;

    procedure ViaSetRecFilter()
    var DstF: Record "E347 Line";
    begin
        DstF.SetRecFilter();
        DstF.DeleteAll();
    end;

    procedure ResetAfterSetRecFilter()
    var DstG: Record "E347 Line";
    begin
        DstG.SetRecFilter();
        DstG.Reset();
        DstG.DeleteAll();
    end;

    procedure ViaCopy()
    var Src: Record "E347 Line"; DstH: Record "E347 Line";
    begin
        DstH.Copy(Src);
        DstH.DeleteAll();
    end;

    procedure ResetAfterCopy()
    var Src: Record "E347 Line"; DstI: Record "E347 Line";
    begin
        DstI.Copy(Src);
        DstI.Reset();
        DstI.DeleteAll();
    end;

    procedure SourceOfCopy()
    var SrcJ: Record "E347 Line"; Dst: Record "E347 Line";
    begin
        Dst.Copy(SrcJ);
        SrcJ.DeleteAll();
    end;

    procedure ViaMarkedOnlyTrue()
    var DstK: Record "E347 Line";
    begin
        DstK.MarkedOnly(true);
        DstK.DeleteAll();
    end;

    procedure ViaMarkedOnlyVar()
    var DstL: Record "E347 Line"; OnlyMarked: Boolean;
    begin
        DstL.MarkedOnly(OnlyMarked);
        DstL.DeleteAll();
    end;

    procedure ResetAfterMarkedOnly()
    var DstM: Record "E347 Line";
    begin
        DstM.MarkedOnly(true);
        DstM.Reset();
        DstM.DeleteAll();
    end;

    procedure ViaMarkedOnlyFalse()
    var DstN: Record "E347 Line";
    begin
        DstN.MarkedOnly(false);
        DstN.DeleteAll();
    end;

    procedure ViaFilterGroup()
    var DstO: Record "E347 Line";
    begin
        DstO.FilterGroup(2);
        DstO.SetRange("No.", 'A');
        DstO.FilterGroup(0);
        DstO.DeleteAll();
    end;

    procedure ViaHelper()
    var Src: Record "E347 Line"; DstP: Record "E347 Line";
    begin
        Narrow(DstP, Src);
        DstP.DeleteAll();
    end;

    local procedure Narrow(var R: Record "E347 Line"; Src: Record "E347 Line")
    begin
        R.CopyFilters(Src);
    end;

    procedure ViaTableMethod()
    var DstQ: Record "E347 Line";
    begin
        DstQ.OnlyMine();
        DstQ.DeleteAll();
    end;

    procedure ParamCopyFilters(var ParamR: Record "E347 Line"; Src: Record "E347 Line")
    begin
        ParamR.CopyFilters(Src);
        ParamR.DeleteAll();
    end;

    procedure ParamUnfiltered(var ParamS: Record "E347 Line")
    begin
        ParamS.DeleteAll();
    end;
}
"#;

const PAGE_SRC: &str = r#"
page 50347 "E347 Lines"
{
    PageType = List;
    SourceTable = "E347 Line";

    actions
    {
        area(Processing)
        {
            action(DeleteSelected)
            {
                trigger OnAction()
                var
                    SelV: Record "E347 Line";
                    OtherW: Record "E347 Line";
                begin
                    CurrPage.SetSelectionFilter(SelV);
                    SelV.DeleteAll();
                    OtherW.DeleteAll();
                end;
            }
        }
    }
}
"#;

fn model() -> Model {
    let files = [
        ("src/E347Line.al", TABLE_SRC),
        ("src/E347Narrow.al", CODEUNIT_SRC),
        ("src/E347Lines.al", PAGE_SRC),
    ]
    .map(|(p, s)| (p.to_string(), s.to_string()));
    assemble_and_resolve_inline_program_default(&files, APP_GUID)
}

fn findings(model: &Model) -> Vec<Finding> {
    let detectors: Vec<_> = registered_detectors()
        .into_iter()
        .filter(|d| d.name == D33 || d.name == D52)
        .collect();
    assert_eq!(
        detectors.len(),
        2,
        "d33 and d52 must each be registered once"
    );
    run_detectors(model, &detectors).findings
}

/// Does `detector` report a bulk write in `routine` on `var`?
fn fires(findings: &[Finding], detector: &str, routine: &str, var: &str) -> bool {
    findings.iter().any(|f| {
        f.detector == detector
            && f.root_cause.starts_with(&format!("{routine} calls "))
            && f.root_cause.contains(&format!(" {var} ("))
    })
}

/// Precondition: in `routine`, `method` on `receiver` is a member CALL SITE
/// and no record operation (the shape the old rule never read).
fn assert_call_site_only(model: &Model, routine: &str, receiver: &str, method: &str) {
    let r = model
        .workspace
        .routines
        .iter()
        .find(|r| r.name == routine)
        .unwrap_or_else(|| panic!("routine {routine} not in the model"));
    assert!(
        r.call_sites.iter().any(|cs| matches!(&cs.callee,
            PCallee::Member { receiver: rc, method: m } if rc == receiver && m == method)),
        "{routine}: {receiver}.{method} must be a member call site"
    );
    assert!(
        !r.record_operations.iter().any(|op| op.op == method),
        "{routine}: {method} must not be a record operation"
    );
}

#[test]
fn narrowing_calls_suppress_d33_and_reset_clears_them() {
    let m = model();
    assert_call_site_only(&m, "ViaCopyFilters", "DstA", "CopyFilters");
    assert_call_site_only(&m, "ViaSetView", "DstD", "SetView");
    assert_call_site_only(&m, "ViaSetRecFilter", "DstF", "SetRecFilter");
    assert_call_site_only(&m, "ViaMarkedOnlyTrue", "DstK", "MarkedOnly");
    let r = m
        .workspace
        .routines
        .iter()
        .find(|r| r.name == "ViaCopy")
        .unwrap();
    assert!(
        r.record_operations.iter().any(|op| op.op == "Copy"),
        "precondition: Copy is a record operation"
    );

    let f = findings(&m);
    // Control: d33 sees this workspace at all.
    assert!(fires(&f, D33, "SourceOfCopyFilters", "SrcC"), "{f:#?}");
    for (routine, var) in [
        ("ViaCopyFilters", "DstA"),
        ("ViaSetView", "DstD"),
        ("ViaSetRecFilter", "DstF"),
        ("ViaCopy", "DstH"),
        ("ViaMarkedOnlyTrue", "DstK"),
        ("ViaMarkedOnlyVar", "DstL"),
        ("ViaFilterGroup", "DstO"),
    ] {
        assert!(
            !fires(&f, D33, routine, var),
            "{routine}: a narrowing call before the DeleteAll; d33 must not fire. {f:#?}"
        );
    }
    for (routine, var) in [
        ("ResetAfterCopyFilters", "DstB"),
        ("ResetAfterSetView", "DstE"),
        ("ResetAfterSetRecFilter", "DstG"),
        ("ResetAfterCopy", "DstI"),
        ("ResetAfterMarkedOnly", "DstM"),
    ] {
        assert!(
            fires(&f, D33, routine, var),
            "{routine}: a Reset after the narrowing call clears it; d33 must fire. {f:#?}"
        );
    }
}

#[test]
fn marked_only_false_does_not_narrow() {
    let m = model();
    assert_call_site_only(&m, "ViaMarkedOnlyFalse", "DstN", "MarkedOnly");
    let f = findings(&m);
    assert!(fires(&f, D33, "ViaMarkedOnlyFalse", "DstN"), "{f:#?}");
}

#[test]
fn copy_narrows_the_receiver_not_the_source() {
    let f = findings(&model());
    assert!(!fires(&f, D33, "ViaCopyFilters", "DstA"), "{f:#?}");
    assert!(fires(&f, D33, "SourceOfCopyFilters", "SrcC"), "{f:#?}");
    assert!(!fires(&f, D33, "ViaCopy", "DstH"), "{f:#?}");
    assert!(fires(&f, D33, "SourceOfCopy", "SrcJ"), "{f:#?}");
}

#[test]
fn set_selection_filter_narrows_its_argument_only() {
    let f = findings(&model());
    assert!(!fires(&f, D33, "OnAction", "SelV"), "{f:#?}");
    assert!(fires(&f, D33, "OnAction", "OtherW"), "{f:#?}");
}

#[test]
fn one_hop_narrowing_calls_suppress_d33() {
    let m = model();
    assert_call_site_only(&m, "Narrow", "R", "CopyFilters");
    let f = findings(&m);
    assert!(!fires(&f, D33, "ViaHelper", "DstP"), "{f:#?}");
    assert!(!fires(&f, D33, "ViaTableMethod", "DstQ"), "{f:#?}");
}

#[test]
fn d52_reads_the_same_rule() {
    let f = findings(&model());
    assert!(fires(&f, D52, "ParamUnfiltered", "ParamS"), "{f:#?}");
    assert!(!fires(&f, D52, "ParamCopyFilters", "ParamR"), "{f:#?}");
}
