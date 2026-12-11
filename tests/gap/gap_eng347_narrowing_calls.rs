//! ENG-347: d33/d52 read every narrowing call as a filter.
//!
//! `CopyFilters`, `SetView`, `SetRecFilter` and `MarkedOnly` are not record
//! operations: they reach the model only as member call sites, which the old
//! filter rule (`SetRange`/`SetFilter` record ops) never read. `Copy` is a
//! record operation that was not in the set. So d33 (DEFAULT; `DeleteAll` =
//! critical) and d52 said "no filter" after them. The one shared rule
//! (`last_filter_event` in `src/engine/l5/detectors/mod.rs`) now reads them.
//! A record has two filter states, its field filters and `MarkedOnly`; it is
//! narrowed when either is on at the write. `Reset` clears both;
//! `MarkedOnly(false)` clears the second, `SetView('')` the first.
//! `CopyFilters(Src)`/`Copy(Src)` REPLACE the field filters with `Src`'s, so a
//! local `Src` with no filter clears them. A call that resolves to a user
//! procedure is not the builtin. A bare call in a table method counts for its
//! own record with `SetRange`/`SetFilter`/`Reset` only (`with X do` may put it
//! on `X`). (`CopyFilter` is left to ENG-577: it narrows its SECOND
//! argument's record, which the lowering does not name.)
//!
//! Drives the REAL detectors over one inline workspace (mirrors
//! `gap_g17_d33_filters.rs`).

use al_sem::engine::l5::detectors::registered_detectors;
use al_sem::engine::l5::finding::Finding;
use al_sem::engine::l5::registry::run_detectors;
use al_sem::program::body::features::PCallee;
use al_sem::program::model::program_calls::assemble_and_resolve_inline_program_default;
use al_sem::program::model::workspace::{Model, ModelRoutine};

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
        Rec.SetRecFilter();
    end;

    procedure OnlyMineBare()
    begin
        SetRecFilter();
    end;

    procedure ScopeOther()
    var Other: Record "E347 Line";
    begin
        with Other do
            SetRecFilter();
    end;
}
"#;

/// A table whose own procedure shares a builtin's name (fix 4).
const OWN_TABLE_SRC: &str = r#"
table 50348 "E347 Own"
{
    fields
    {
        field(1; "No."; Code[20]) { }
    }
    keys { key(PK; "No.") { } }

    procedure SetRecFilter(Enable: Boolean)
    begin
    end;
}
"#;

const CODEUNIT_SRC: &str = r#"
codeunit 50347 "E347 Narrow"
{
    procedure ViaCopyFilters(SrcP: Record "E347 Line")
    var DstA: Record "E347 Line";
    begin
        DstA.CopyFilters(SrcP);
        DstA.DeleteAll();
    end;

    procedure ResetAfterCopyFilters()
    var Src: Record "E347 Line"; DstB: Record "E347 Line";
    begin
        Src.SetRange("No.", 'A');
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

    procedure ViaCopy(SrcQ: Record "E347 Line")
    var DstH: Record "E347 Line";
    begin
        DstH.Copy(SrcQ);
        DstH.DeleteAll();
    end;

    procedure ResetAfterCopy()
    var Src: Record "E347 Line"; DstI: Record "E347 Line";
    begin
        Src.SetRange("No.", 'A');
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

    procedure MarkedOnlyOnThenOff()
    var MkA: Record "E347 Line";
    begin
        MkA.MarkedOnly(true);
        MkA.MarkedOnly(false);
        MkA.DeleteAll();
    end;

    procedure SetRangeThenMarkedOnlyOff()
    var MkB: Record "E347 Line";
    begin
        MkB.SetRange("No.", 'A');
        MkB.MarkedOnly(false);
        MkB.DeleteAll();
    end;

    procedure MarkedOnlyParenFalse()
    var MkC: Record "E347 Line";
    begin
        MkC.MarkedOnly((false));
        MkC.DeleteAll();
    end;

    procedure MarkedOnlyUpperFalse()
    var MkD: Record "E347 Line";
    begin
        MkD.MarkedOnly(FALSE);
        MkD.DeleteAll();
    end;

    procedure SetViewEmpty()
    var VwA: Record "E347 Line";
    begin
        VwA.SetRange("No.", 'A');
        VwA.SetView('');
        VwA.DeleteAll();
    end;

    procedure SetViewParenReceiver()
    var VwB: Record "E347 Line"; ViewText: Text;
    begin
        (VwB).SetView(ViewText);
        VwB.DeleteAll();
    end;

    procedure CopyFiltersFreshLocal()
    var SrcA: Record "E347 Line"; CfA: Record "E347 Line";
    begin
        CfA.CopyFilters(SrcA);
        CfA.DeleteAll();
    end;

    procedure CopyFiltersResetLocal()
    var SrcB: Record "E347 Line"; CfB: Record "E347 Line";
    begin
        SrcB.SetRange("No.", 'A');
        SrcB.Reset();
        CfB.CopyFilters(SrcB);
        CfB.DeleteAll();
    end;

    procedure CopyFiltersFilteredLocal()
    var SrcC2: Record "E347 Line"; CfC: Record "E347 Line";
    begin
        SrcC2.SetRange("No.", 'A');
        CfC.CopyFilters(SrcC2);
        CfC.DeleteAll();
    end;

    procedure CopyFiltersReplaces()
    var SrcD: Record "E347 Line"; CfD: Record "E347 Line";
    begin
        CfD.SetRange("No.", 'A');
        CfD.CopyFilters(SrcD);
        CfD.DeleteAll();
    end;

    procedure CopyFreshLocal()
    var SrcE: Record "E347 Line"; CpA: Record "E347 Line";
    begin
        CpA.Copy(SrcE);
        CpA.DeleteAll();
    end;

    procedure CopyResetLocal()
    var SrcF: Record "E347 Line"; CpB: Record "E347 Line";
    begin
        SrcF.SetRange("No.", 'A');
        SrcF.Reset();
        CpB.Copy(SrcF);
        CpB.DeleteAll();
    end;

    procedure CopyFilteredLocal()
    var SrcG: Record "E347 Line"; CpC: Record "E347 Line";
    begin
        SrcG.SetRange("No.", 'A');
        CpC.Copy(SrcG);
        CpC.DeleteAll();
    end;

    procedure CopyReplaces()
    var SrcH: Record "E347 Line"; CpD: Record "E347 Line";
    begin
        CpD.SetRange("No.", 'A');
        CpD.Copy(SrcH);
        CpD.DeleteAll();
    end;

    procedure UserSetRecFilter()
    var OwnA: Record "E347 Own";
    begin
        OwnA.SetRecFilter(true);
        OwnA.DeleteAll();
    end;

    procedure NarrowAfterWrite()
    var OrA: Record "E347 Line";
    begin
        OrA.DeleteAll();
        OrA.SetRecFilter();
    end;

    procedure ResetThenNarrow()
    var OrB: Record "E347 Line";
    begin
        OrB.Reset();
        OrB.SetRecFilter();
        OrB.DeleteAll();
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

    procedure ViaBareTableMethod()
    var TmA: Record "E347 Line";
    begin
        TmA.OnlyMineBare();
        TmA.DeleteAll();
    end;

    procedure ViaWithTableMethod()
    var TmB: Record "E347 Line";
    begin
        TmB.ScopeOther();
        TmB.DeleteAll();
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

    procedure ParamCopyFiltersReset(var ParamT: Record "E347 Line"; Src: Record "E347 Line")
    begin
        ParamT.CopyFilters(Src);
        ParamT.Reset();
        ParamT.DeleteAll();
    end;

    procedure ThisShadow()
    var G: Record "E347 Line";
    begin
        this.G.SetRecFilter();
        G.DeleteAll();
    end;

    procedure CopyFromHelperScoped()
    var SrcK: Record "E347 Line"; CpE: Record "E347 Line";
    begin
        Scope(SrcK);
        CpE.SetRange("No.", 'B');
        CpE.Copy(SrcK);
        CpE.DeleteAll();
    end;

    local procedure Scope(var V: Record "E347 Line")
    begin
        V.SetRange("No.", 'A');
    end;

    procedure CopyQuotedSource()
    var "My Source": Record "E347 Line"; CpF: Record "E347 Line";
    begin
        "My Source".SetRange("No.", 'A');
        CpF.SetRange("No.", 'B');
        CpF.Copy("My Source");
        CpF.DeleteAll();
    end;

    procedure MarksViaHelper()
    var MkE: Record "E347 Line";
    begin
        EnableMarks(MkE);
        MkE.MarkedOnly(false);
        MkE.DeleteAll();
    end;

    local procedure EnableMarks(var V: Record "E347 Line")
    begin
        V.MarkedOnly(true);
    end;

    procedure CopyFromTableMethodScoped()
    var SrcL: Record "E347 Line"; CpG: Record "E347 Line";
    begin
        SrcL.OnlyMine();
        CpG.SetRange("No.", 'B');
        CpG.Copy(SrcL);
        CpG.DeleteAll();
    end;

    procedure CopyFromThisGlobal()
    var G: Record "E347 Line"; CpH: Record "E347 Line";
    begin
        CpH.SetRange("No.", 'B');
        CpH.Copy(this.G);
        CpH.DeleteAll();
    end;

    procedure CopyFromAssigned(ParamU: Record "E347 Line")
    var SrcM: Record "E347 Line"; CpI: Record "E347 Line";
    begin
        SrcM := ParamU;
        CpI.SetRange("No.", 'B');
        CpI.Copy(SrcM);
        CpI.DeleteAll();
    end;

    var
        G: Record "E347 Line";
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
        ("src/E347Own.al", OWN_TABLE_SRC),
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

fn routine<'m>(model: &'m Model, name: &str) -> &'m ModelRoutine {
    model
        .workspace
        .routines
        .iter()
        .find(|r| r.name == name)
        .unwrap_or_else(|| panic!("routine {name} not in the model"))
}

/// Precondition: in `routine`, `method` on `receiver` is a member CALL SITE
/// and no record operation (the shape the old rule never read).
fn assert_call_site_only(model: &Model, routine_name: &str, receiver: &str, method: &str) {
    let r = routine(model, routine_name);
    assert!(
        r.call_sites.iter().any(|cs| matches!(&cs.callee,
            PCallee::Member { receiver: rc, method: m } if rc == receiver && m == method)),
        "{routine_name}: {receiver}.{method} must be a member call site"
    );
    assert!(
        !r.record_operations.iter().any(|op| op.op == method),
        "{routine_name}: {method} must not be a record operation"
    );
}

/// Precondition: in `routine`, `name` is a BARE call site.
fn assert_bare_call_site(model: &Model, routine_name: &str, name: &str) {
    let r = routine(model, routine_name);
    assert!(
        r.call_sites
            .iter()
            .any(|cs| matches!(&cs.callee, PCallee::Bare { name: n } if n == name)),
        "{routine_name}: {name} must be a bare call site"
    );
}

/// Precondition: in `routine`, `Copy` is a record operation on `receiver`
/// whose source argument the model keeps as `src`.
fn assert_copy_op(model: &Model, routine_name: &str, receiver: &str, src: &str) {
    let r = routine(model, routine_name);
    assert!(
        r.record_operations.iter().any(|op| op.op == "Copy"
            && op.record_variable_name == receiver
            && op.transfer_fields_source.as_deref() == Some(src)),
        "{routine_name}: {receiver}.Copy({src}) must be a record operation with its source"
    );
}

#[test]
fn narrowing_calls_suppress_d33_and_reset_clears_them() {
    let m = model();
    assert_call_site_only(&m, "ViaCopyFilters", "DstA", "CopyFilters");
    assert_call_site_only(&m, "ViaSetView", "DstD", "SetView");
    assert_call_site_only(&m, "ViaSetRecFilter", "DstF", "SetRecFilter");
    assert_call_site_only(&m, "ViaMarkedOnlyTrue", "DstK", "MarkedOnly");
    assert_copy_op(&m, "ViaCopy", "DstH", "SrcQ");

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
    // The copy rows copy from a FILTERED local, so without the Reset they
    // would not fire: the Reset is what these rows test.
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

/// Fix 1: `MarkedOnly` is its own state; `MarkedOnly(false)` turns it off and
/// leaves the field filters alone.
#[test]
fn marked_only_is_its_own_state() {
    let m = model();
    assert_call_site_only(&m, "MarkedOnlyOnThenOff", "MkA", "MarkedOnly");
    let r = routine(&m, "MarkedOnlyParenFalse");
    assert!(
        r.call_sites
            .iter()
            .any(|cs| cs.argument_texts.first().map(String::as_str) == Some("(false)")),
        "precondition: the argument text keeps its parentheses"
    );
    let f = findings(&m);
    assert!(fires(&f, D33, "MarkedOnlyOnThenOff", "MkA"), "{f:#?}");
    assert!(
        !fires(&f, D33, "SetRangeThenMarkedOnlyOff", "MkB"),
        "{f:#?}"
    );
    assert!(fires(&f, D33, "MarkedOnlyParenFalse", "MkC"), "{f:#?}");
    assert!(fires(&f, D33, "MarkedOnlyUpperFalse", "MkD"), "{f:#?}");
}

/// Fix 2: `SetView('')` clears the field filters; `SetView(V)` narrows.
#[test]
fn empty_set_view_clears() {
    let m = model();
    let r = routine(&m, "SetViewEmpty");
    assert!(
        r.call_sites
            .iter()
            .any(|cs| cs.argument_texts.first().map(String::as_str) == Some("''")),
        "precondition: SetView('') keeps its argument as ''"
    );
    let f = findings(&m);
    assert!(fires(&f, D33, "SetViewEmpty", "VwA"), "{f:#?}");
    assert!(!fires(&f, D33, "ViaSetView", "DstD"), "{f:#?}");
}

/// Also: a call-site receiver is keyed as record operations are.
#[test]
fn parenthesized_receiver_narrows() {
    let m = model();
    assert_call_site_only(&m, "SetViewParenReceiver", "(VwB)", "SetView");
    let f = findings(&m);
    assert!(
        fires(&f, D33, "CopyFiltersFreshLocal", "CfA"),
        "control: {f:#?}"
    );
    assert!(!fires(&f, D33, "SetViewParenReceiver", "VwB"), "{f:#?}");
}

/// Fix 3: `CopyFilters`/`Copy` from a local with no filter clears; from a
/// filtered local or a parameter narrows.
#[test]
fn copy_from_an_unfiltered_local_clears() {
    let m = model();
    assert_call_site_only(&m, "CopyFiltersFreshLocal", "CfA", "CopyFilters");
    assert_copy_op(&m, "CopyFreshLocal", "CpA", "SrcE");
    let f = findings(&m);
    for (routine, var) in [
        ("CopyFiltersFreshLocal", "CfA"),
        ("CopyFiltersResetLocal", "CfB"),
        ("CopyFiltersReplaces", "CfD"),
        ("CopyFreshLocal", "CpA"),
        ("CopyResetLocal", "CpB"),
        ("CopyReplaces", "CpD"),
    ] {
        assert!(
            fires(&f, D33, routine, var),
            "{routine}: the source has no filter; d33 must fire. {f:#?}"
        );
    }
    for (routine, var) in [
        ("CopyFiltersFilteredLocal", "CfC"),
        ("CopyFilteredLocal", "CpC"),
        ("ViaCopyFilters", "DstA"),
        ("ViaCopy", "DstH"),
    ] {
        assert!(
            !fires(&f, D33, routine, var),
            "{routine}: the source may carry a filter; d33 must not fire. {f:#?}"
        );
    }
}

/// Fix 4: a user procedure with a builtin's name is not the builtin.
#[test]
fn user_procedure_named_like_a_builtin_does_not_narrow() {
    let m = model();
    assert_call_site_only(&m, "UserSetRecFilter", "OwnA", "SetRecFilter");
    let f = findings(&m);
    assert!(fires(&f, D33, "UserSetRecFilter", "OwnA"), "{f:#?}");
}

/// Also: only events BEFORE the write count, ordered together.
#[test]
fn order_decides() {
    let f = findings(&model());
    assert!(fires(&f, D33, "NarrowAfterWrite", "OrA"), "{f:#?}");
    assert!(!fires(&f, D33, "ResetThenNarrow", "OrB"), "{f:#?}");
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
    assert_call_site_only(&m, "OnlyMine", "Rec", "SetRecFilter");
    let f = findings(&m);
    assert!(!fires(&f, D33, "ViaHelper", "DstP"), "{f:#?}");
    assert!(!fires(&f, D33, "ViaTableMethod", "DstQ"), "{f:#?}");
}

/// Fix 5: a BARE new-name call in a table method does not count for its own
/// record (under `with Other do` it is on `Other`).
#[test]
fn bare_new_names_in_a_table_method_do_not_narrow_self() {
    let m = model();
    assert_bare_call_site(&m, "ScopeOther", "SetRecFilter");
    assert_bare_call_site(&m, "OnlyMineBare", "SetRecFilter");
    let f = findings(&m);
    assert!(fires(&f, D33, "ViaWithTableMethod", "TmB"), "{f:#?}");
    assert!(fires(&f, D33, "ViaBareTableMethod", "TmA"), "{f:#?}");
}

#[test]
fn d52_reads_the_same_rule() {
    let f = findings(&model());
    assert!(fires(&f, D52, "ParamUnfiltered", "ParamS"), "{f:#?}");
    assert!(!fires(&f, D52, "ParamCopyFilters", "ParamR"), "{f:#?}");
    // The source is a parameter (may filter), so only the Reset makes it fire.
    assert!(fires(&f, D52, "ParamCopyFiltersReset", "ParamT"), "{f:#?}");
}

/// Review r2 (a): `this.G`'s filter is the global's, not a shadowing local `G`'s.
#[test]
fn this_receiver_is_not_a_shadowing_local() {
    let m = model();
    assert_call_site_only(&m, "ThisShadow", "this.G", "SetRecFilter");
    let r = routine(&m, "ThisShadow");
    assert!(
        r.record_variables
            .iter()
            .any(|rv| rv.name == "G" && rv.scope.is_none() && !rv.is_parameter),
        "precondition: a local G shadows the global G"
    );
    let f = findings(&m);
    assert!(fires(&f, D33, "ThisShadow", "G"), "{f:#?}");
}

/// Review r2 (b): a local copy source passed to a helper before the copy may
/// carry the helper's filter.
#[test]
fn copy_source_passed_to_a_helper_may_filter() {
    let m = model();
    assert_copy_op(&m, "CopyFromHelperScoped", "CpE", "SrcK");
    let r = routine(&m, "CopyFromHelperScoped");
    assert!(
        r.call_sites.iter().any(|cs| matches!(&cs.callee,
            PCallee::Bare { name } if name == "Scope")
            && cs.argument_texts.iter().any(|a| a == "SrcK")),
        "precondition: SrcK is an argument of Scope"
    );
    let f = findings(&m);
    assert!(!fires(&f, D33, "CopyFromHelperScoped", "CpE"), "{f:#?}");
}

/// Review r2 (c): a quoted local source is the same record as its ops.
#[test]
fn quoted_copy_source_is_found() {
    let m = model();
    assert_copy_op(&m, "CopyQuotedSource", "CpF", "\"My Source\"");
    let r = routine(&m, "CopyQuotedSource");
    assert!(
        r.record_operations
            .iter()
            .any(|op| op.op == "SetRange" && op.record_variable_name == "\"My Source\""),
        "precondition: the source's SetRange is keyed with its quotes"
    );
    let f = findings(&m);
    assert!(!fires(&f, D33, "CopyQuotedSource", "CpF"), "{f:#?}");
}

/// Fix f: a local copy source is unfiltered only when nothing before the copy
/// may have filtered it: no call on it (f1), not `this.G` (f2, the global), no
/// whole assignment to it (f3).
#[test]
fn copy_source_maybe_filtered_by_method_this_or_assignment() {
    let m = model();
    assert_copy_op(&m, "CopyFromTableMethodScoped", "CpG", "SrcL");
    let r = routine(&m, "CopyFromTableMethodScoped");
    assert!(
        r.call_sites.iter().any(|cs| matches!(&cs.callee,
            PCallee::Member { receiver, method } if receiver == "SrcL" && method == "OnlyMine")),
        "precondition: SrcL.OnlyMine() is a member call site"
    );
    assert_copy_op(&m, "CopyFromThisGlobal", "CpH", "this.G");
    let r = routine(&m, "CopyFromThisGlobal");
    assert!(
        r.record_variables
            .iter()
            .any(|rv| rv.name == "G" && rv.scope.is_none() && !rv.is_parameter),
        "precondition: a local G shadows the global G"
    );
    assert_copy_op(&m, "CopyFromAssigned", "CpI", "SrcM");
    let r = routine(&m, "CopyFromAssigned");
    assert!(
        r.var_assignments
            .iter()
            .any(|a| a.lhs_text == "SrcM" && !a.lhs_is_member),
        "precondition: SrcM := ParamU is a whole-variable assignment row"
    );
    let f = findings(&m);
    for (routine, var) in [
        ("CopyFromTableMethodScoped", "CpG"),
        ("CopyFromThisGlobal", "CpH"),
        ("CopyFromAssigned", "CpI"),
    ] {
        assert!(
            !fires(&f, D33, routine, var),
            "{routine}: the source may carry a filter; d33 must not fire. {f:#?}"
        );
    }
}

/// Review r2 (d): a helper's `MarkedOnly` does not count across the call (as
/// on master); the caller's `MarkedOnly(false)` leaves the record unfiltered.
#[test]
fn marks_do_not_cross_a_helper() {
    let m = model();
    assert_call_site_only(&m, "EnableMarks", "V", "MarkedOnly");
    let f = findings(&m);
    assert!(fires(&f, D33, "MarksViaHelper", "MkE"), "{f:#?}");
}
