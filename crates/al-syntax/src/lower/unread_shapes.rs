//! ENG-1211: the shapes tree-sitter-al `main` 6b5504fc (PR 57) parses that this lowerer does not
//! read whole. Each was a parse error before, so its file was `Recovered`, and no `no` was firm
//! there. The file keeps that mark: a clean tree alone must not make a half-read shape certain.

use crate::raw::{FieldName, RawKind, RawNode};

/// The items of a report's dataset.
const ITEMS: [&str; 4] = [
    "report_column",
    "report_dataitem",
    "preproc_split_report_dataitem_header",
    "preproc_split_report_dataitem_open_over_endif",
];

/// The 1-based line of the first such shape under `root`, and whether what one of them loses may
/// reach other files: an object's header, or triggers that are not read and may call any procedure.
pub(super) fn first(root: RawNode, source: &str) -> Option<(u32, bool)> {
    if !super::has_conditional_directive(source) {
        return None;
    }
    let at = root.named_ranges_where(is_unread).first()?.0;
    let anywhere = root.named_ranges_where(|n| {
        matches!(
            n.kind(),
            RawKind::PreprocConditionalBaseObject
                | RawKind::PreprocSplitDeclaration
                | RawKind::PreprocSplitReportDataitemOpenOverEndif
        ) && is_unread(n)
    });
    let line = source[..at].matches('\n').count() as u32 + 1;
    Some((line, !anywhere.is_empty()))
}

pub(super) fn is_unread(n: RawNode) -> bool {
    let has = |kinds: &[RawKind]| n.named_children().any(|c| kinds.contains(&c.kind()));
    match n.kind() {
        // `extends #if A "T1" #else "T2" #endif`.
        RawKind::PreprocConditionalBaseObject => true,
        // Several header groups before one body, or an interface header that `extends`, or
        // procedures of an interface: those have no body, so only an interface's body holds them.
        RawKind::PreprocSplitDeclaration => {
            has(&[RawKind::PreprocConditionalExtends])
                || n.field(FieldName::ExtendsInterface).is_some()
                || header_groups(n) > 1
                || (n.named_children())
                    .filter(|c| c.kind() == RawKind::InterfaceBody)
                    .any(|c| !c.descendants_of_kinds(&["interface_procedure"]).is_empty())
        }
        // A data item that several arms open, each with its own header.
        RawKind::PreprocSplitReportDataitemOpenOverEndif => {
            has(&[RawKind::PreprocElif, RawKind::PreprocElse])
        }
        // A data item that several `#if` groups close, each in its own build ...
        RawKind::ReportDataitem => {
            (n.named_children())
                .filter(|c| c.kind() == RawKind::PreprocSplitReportBraceClose)
                .count()
                > 1
        }
        // ... or both arms of one.
        RawKind::PreprocSplitReportBraceClose => {
            n.children().filter(|c| c.kind_str() == "}").count() > 1
        }
        // An extension's changes to a dataset in an arm, or a group in a group.
        RawKind::PreprocConditionalDataset => has(&[
            RawKind::AddDatasetModification,
            RawKind::AddafterDatasetModification,
            RawKind::AddbeforeDatasetModification,
            RawKind::AddfirstDatasetModification,
            RawKind::AddlastDatasetModification,
            RawKind::ModifyModification,
            RawKind::PreprocConditionalDataset,
        ]),
        // Columns and data items in an arm inside such a change. An arm with neither parsed before.
        RawKind::DatasetModBody => (n.named_children())
            .filter(|c| c.kind() == RawKind::PreprocConditionalReport)
            .any(|c| !c.descendants_of_kinds(&ITEMS).is_empty()),
        _ => false,
    }
}

/// The `#if` groups of a split header, a group nested in an arm not counted.
fn header_groups(n: RawNode) -> usize {
    let (mut groups, mut depth) = (0, 0usize);
    for c in n.named_children() {
        match c.kind() {
            RawKind::PreprocIf => {
                groups += usize::from(depth == 0);
                depth += 1;
            }
            RawKind::PreprocEndif => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    groups
}
