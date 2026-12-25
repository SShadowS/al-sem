//! ENG-487: what a window-opening UI sink's call is, read off its call site.
//!
//! The capability cone gives `StrMenu`, page runs and report runs one op,
//! `ui-window-open` (`l4::capability_cone`, the ui-window-open family). BC treats
//! them differently inside a write transaction (BC 28.4 sidecar, test runner, no
//! handler: `engine-notes/eng487/bc-probe/MEASURED.md` "Round 2", ENG-165 T18,
//! ENG-188 P17): it refuses `Page.RunModal` (H4, T18) and a report run that shows
//! its request page (H6, P17, R1, R4) at the call; the runner does not refuse
//! `StrMenu` or `Page.Run` (H3, H5); a report run with the request page off runs
//! (H7, H8), but its triggers run with the write pending (S2). d49 words its
//! finding from [`window_call`]; a provably-off run keeps master's finding as it
//! was (what its report's triggers reach is ENG-553). The one classification, so
//! a later op split (ENG-517) can reuse it.

use al_syntax::IdentifierFoldExt;
use al_syntax::ir::ObjectKind;

use crate::program::body::features::{PCallSite, PCallee, PExpressionInfo};
use crate::program::model::workspace::ModelRoutine;

/// The kind of a window-opening call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowCall {
    StrMenu,
    PageRun,
    PageRunModal,
    Report(RequestPage),
}

/// Whether a report run shows its request page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RequestPage {
    /// The keyword's request-page argument is left out or the literal `true`.
    Shown,
    /// Anything not proven either way (a variable, `Report.Run(Id, SomeVar)`).
    MayShow,
    /// Provably off ([`request_page_provably_off`]).
    Off,
}

/// ENG-876: [`window_call`] of each of `sites` (call-site ids, `{routine id}/cs{N}`; the `#if`
/// arms of one routine have ids of their own) in `model`.
pub(crate) fn window_calls_of<'a>(
    sites: impl Iterator<Item = &'a str>,
    model: &crate::program::model::workspace::Model,
) -> std::collections::HashMap<String, WindowCall> {
    calls_of(sites, model, |r, cs| window_call(cs, r))
}

/// What `read` says of each of `sites` (call-site ids) in `model`.
pub(crate) fn calls_of<'a, T>(
    sites: impl Iterator<Item = &'a str>,
    model: &crate::program::model::workspace::Model,
    read: impl Fn(&ModelRoutine, &PCallSite) -> Option<T>,
) -> std::collections::HashMap<String, T> {
    let sites: std::collections::HashSet<&str> = sites.collect();
    // Only the routines that hold one: the model has every routine of every loaded app.
    let holders: std::collections::HashSet<&str> = sites
        .iter()
        .filter_map(|s| Some(s.rsplit_once("/cs")?.0))
        .collect();
    if holders.is_empty() {
        return Default::default();
    }
    model
        .workspace
        .routines
        .iter()
        .filter(|r| holders.contains(r.id.as_str()))
        .flat_map(|r| r.call_sites.iter().map(move |cs| (r, cs)))
        .filter(|(_, cs)| sites.contains(cs.id.as_str()))
        .filter_map(|(r, cs)| Some((cs.id.clone(), read(r, cs)?)))
        .collect()
}

/// The kind of the window-opening call `cs` in `routine`; `None` for any other call. The one
/// rule: the cone's ui-window-open family and `commit_between` ask it too. A declaration that
/// takes the name (ENG-266), or may (ENG-382), switches off only the keyword readings: a
/// declared receiver still opens a window when its type is a page or report (`Page: Page X`).
pub(crate) fn window_call(cs: &PCallSite, routine: &ModelRoutine) -> Option<WindowCall> {
    let declared = !cs.platform_firm();
    let report = |var: Option<&str>| {
        WindowCall::Report(if request_page_provably_off(cs, var, routine) {
            RequestPage::Off
        } else if var.is_none()
            && cs
                .argument_infos
                .get(1)
                .is_none_or(|i| is_bool_literal(i, "true"))
        {
            RequestPage::Shown
        } else {
            RequestPage::MayShow
        })
    };
    // ENG-1059: the object runs itself. Whether its request page shows is not read.
    if let Some(kind) = cs.own_run() {
        let method = match &cs.callee {
            PCallee::Bare { name } => name,
            PCallee::Member { method, .. } => method,
            _ => return None,
        }
        .fold_identifier();
        return match (kind, method.as_str()) {
            (ObjectKind::Page, "runmodal") => Some(WindowCall::PageRunModal),
            (ObjectKind::Page, "run") => Some(WindowCall::PageRun),
            (ObjectKind::Report, "run" | "runmodal") => {
                Some(WindowCall::Report(RequestPage::MayShow))
            }
            _ => None,
        };
    }
    match &cs.callee {
        PCallee::Bare { name } if !declared && name.fold_identifier() == "strmenu" => {
            Some(WindowCall::StrMenu)
        }
        PCallee::ObjectRun { object_kind, .. } if !declared && object_kind == "Page" => {
            Some(WindowCall::PageRun)
        }
        PCallee::ObjectRun { object_kind, .. } if !declared && object_kind == "Report" => {
            Some(report(None))
        }
        PCallee::Member { receiver, method } => {
            let method = method.fold_identifier();
            if (method != "runmodal" && method != "run") || cs.runs_own_procedure {
                return None;
            }
            let page = if method == "runmodal" {
                WindowCall::PageRunModal
            } else {
                WindowCall::PageRun
            };
            let r = receiver.fold_identifier();
            if !declared && r == "page" {
                return Some(page);
            }
            if !declared && r == "report" {
                return Some(report(None));
            }
            // Two `#if` arms may declare one local twice: the last, as the cone's variable map.
            let ty = routine
                .variables
                .iter()
                .filter(|v| v.name.fold_identifier() == r)
                .last()?
                .declared_type
                .fold_identifier();
            if ty == "report" || ty.starts_with("report ") {
                Some(report(Some(&r)))
            } else if ty == "page" || ty.starts_with("page ") {
                Some(page)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// The `Report` variable methods that run the report: an earlier call to any of
/// them breaks "provably off". Measured (MEASURED.md round 3, U rows): a save that
/// returns true, `Execute` and `RunRequestPage` mark the variable as run (U2b, U5b,
/// U3, U4), and so does a `SaveAsPdf` that fails for want of a layout (U1b), so a
/// later `R.Run()` fails with "The object has been run"; a save refused on a
/// processing-only report leaves it unrun (U1, U2, U5). "May show" is kept there
/// anyway (conservative; the ordering engine suppresses that sink today); its
/// wording follows ENG-516.
const REPORT_RUN_METHODS: &[&str] = &[
    "SaveAsPdf",
    "SaveAsExcel",
    "SaveAsWord",
    "SaveAsHtml",
    "SaveAsXml",
    "SaveAs",
    "Execute",
    "Print",
    "RunRequestPage",
    "Run",
    "RunModal",
];

fn is_bool_literal(i: &PExpressionInfo, value: &str) -> bool {
    i.kind.as_str() == "boolean" && i.text.eq_fold_identifier(value)
}

/// Whether a report run provably shows no request page. `var` is the folded name
/// of the `Report` variable run, `None` for the keyword. Provably off is exactly:
/// - the keyword form with the literal `false` as its second argument
///   (`Report.Run(Id, false)`, `Report.RunModal(Id, false, ...)`): each such call
///   is its own run;
/// - the FIRST run of a `Report` variable that is a LOCAL of this routine, where:
///   the variable's only `UseRequestPage` call in the routine takes the literal
///   `false`, sits at the routine's top level (no branch or loop around it) and
///   comes before the run in the source; no other run of the variable (any of
///   [`REPORT_RUN_METHODS`]) comes before the run in the source; the run is in no loop body
///   (`UseRequestPage(false)` holds for ONE run, R1 and R4); no call takes the
///   variable as an argument (`Clear(R)`, a helper); no assignment targets it.
///   `ClearAll` is not read as a reset.
fn request_page_provably_off(cs: &PCallSite, var: Option<&str>, routine: &ModelRoutine) -> bool {
    let Some(var) = var else {
        return cs
            .argument_infos
            .get(1)
            .is_some_and(|i| is_bool_literal(i, "false"));
    };
    let is_var = |name: &str| name.fold_identifier() == var;
    let on_var = |c: &PCallSite, methods: &[&str]| {
        matches!(&c.callee, PCallee::Member { receiver, method }
            if is_var(receiver) && methods.iter().any(|m| method.eq_fold_identifier(m)))
    };
    let local = routine
        .variables
        .iter()
        .any(|v| is_var(&v.name) && v.scope.as_deref() == Some("local"));
    let mut sets = routine
        .call_sites
        .iter()
        .filter(|c| on_var(c, &["UseRequestPage"]));
    let (Some(set), None) = (sets.next(), sets.next()) else {
        return false;
    };
    let at = |c: &PCallSite| (c.source_anchor.start_line, c.source_anchor.start_column);
    let unquote = |t: &str| t.trim().trim_matches('"').to_string();
    local
        && set
            .argument_infos
            .first()
            .is_some_and(|i| is_bool_literal(i, "false"))
        && set.control_context.as_deref() == Some("top-level")
        && at(set) < at(cs)
        && cs.loop_stack.is_empty()
        && !routine
            .call_sites
            .iter()
            .any(|c| on_var(c, REPORT_RUN_METHODS) && at(c) < at(cs))
        && !routine
            .call_sites
            .iter()
            .any(|c| c.argument_texts.iter().any(|t| is_var(&unquote(t))))
        && !routine.var_assignments.iter().any(|a| is_var(&a.lhs_name))
}
