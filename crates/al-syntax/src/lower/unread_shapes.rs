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

/// The `#if` groups that choose one part of an object's header: number and name, the name,
/// `extends` and the base, the base (main 8abd83e3, PR 58; the last PR 57).
const HEADER_PARTS: [RawKind; 4] = [
    RawKind::PreprocConditionalObjectIdName,
    RawKind::PreprocConditionalObjectName,
    RawKind::PreprocConditionalBaseClause,
    RawKind::PreprocConditionalBaseObject,
];

/// ENG-1237: whether `#if` cuts the header of `object`: arms that hold a part of it, or that each
/// open the body (`#if A table 1 T { #else table 2 U { #endif`). Such an object is not read. Its
/// number, name and base are not those of every build, and a caller's `#if` is not compared with
/// them, so its code would be found under a number or a base that it does not have there. The usual
/// form, the whole header in arms before one `{`, is read.
pub(super) fn cut_header(object: RawNode) -> bool {
    (object.named_children()).any(|c| HEADER_PARTS.contains(&c.kind()))
        || object.kind() == RawKind::PreprocSplitDeclaration
            && (object.children())
                .take_while(|c| c.kind_str() != "preproc_endif")
                .any(|c| c.kind_str() == "{")
}

/// The 1-based line of the first such shape under `root`, and whether what one of them loses may
/// reach other files: an object's header, or triggers that are not read and may call any procedure.
pub(super) fn first(root: RawNode, source: &str) -> Option<(u32, bool)> {
    if !super::has_conditional_directive(source) {
        return None;
    }
    let at = root.named_ranges_where(is_unread).first()?.0;
    let anywhere = root.named_ranges_where(|n| {
        HEADER_PARTS.contains(&n.kind())
            || matches!(
                n.kind(),
                RawKind::PreprocSplitDeclaration | RawKind::PreprocSplitReportDataitemOpenOverEndif
            ) && is_unread(n)
    });
    Some((line_at(source, at), !anywhere.is_empty()))
}

/// The 1-based line of the first object under `root` with a [`cut_header`].
pub(super) fn first_cut_header(root: RawNode, source: &str) -> Option<u32> {
    let at = root.named_ranges_where(cut_header).first()?.0;
    Some(line_at(source, at))
}

fn line_at(source: &str, at: usize) -> u32 {
    source[..at].matches('\n').count() as u32 + 1
}

pub(super) fn is_unread(n: RawNode) -> bool {
    let has = |kinds: &[RawKind]| n.named_children().any(|c| kinds.contains(&c.kind()));
    match n.kind() {
        k if HEADER_PARTS.contains(&k) => true,
        // Several header groups before one body, or an interface header that `extends`, or
        // procedures of an interface: those have no body, so only an interface's body holds them.
        RawKind::PreprocSplitDeclaration => {
            cut_header(n)
                || has(&[RawKind::PreprocConditionalExtends])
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
