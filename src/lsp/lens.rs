//! `textDocument/codeLens` on the engine-backed `LspSnapshot` (T3 Task 12) —
//! the replacement for `src/handlers.rs`'s `code_lens`, cut over at Task 15.
//!
//! One lens per declaration in the requested file (procedures, triggers, and
//! anything else `decls_by_file` carries — legacy's `get_definitions_in_file`
//! was likewise unfiltered by kind, see `src/graph.rs`'s `get_definitions_in_file`),
//! showing a reference count plus complexity/line-count/parameter-count
//! threshold indicators. Complexity and parameter count are read from the
//! SAME owned-IR walker the `--analyze` CLI path uses
//! ([`crate::analysis::routine_complexity_ir`]) — never re-implemented here.
//!
//! Reference counts use [`effective_incoming_count`], the ONE place this
//! arc generalizes legacy's `CallGraph::get_incoming_call_count` (direct
//! calls + event-subscription count) onto the engine's edge model; see that
//! function's doc and `diagnostics.rs`'s module doc for the full reasoning
//! (both modules share this helper so a routine's "used" evidence is
//! identical whether shown as a codeLens reference count or gating the
//! unused-procedure diagnostic).

use al_syntax::ir::{AlFile, RoutineDecl, RoutineKind};
use lsp_types::{CodeLens, Command};

use crate::config::DiagnosticConfig;
use crate::lsp::encoding::PositionEncoding;
use crate::lsp::handlers::{object_name_for, origin_to_range, resolve_virtual_path};
use crate::lsp::snapshot::{DeclEntry, LspSnapshot};
use crate::program::RoutineNodeId;

/// `textDocument/codeLens`. Returns an empty `Vec` for an unparsable/
/// non-workspace `uri` (fail-closed, mirrors [`crate::lsp::handlers::prepare`]'s
/// `resolve_virtual_path` use) or a file with no declarations.
#[must_use]
pub fn code_lenses(
    snap: &LspSnapshot,
    enc: PositionEncoding,
    uri: &str,
    cfg: &DiagnosticConfig,
) -> Vec<CodeLens> {
    let Some(virtual_path) = resolve_virtual_path(snap, uri) else {
        return Vec::new();
    };
    let Some(entry) = snap.parsed.get(&virtual_path) else {
        return Vec::new();
    };
    let Some(decls) = snap.decls_by_file.get(&virtual_path) else {
        return Vec::new();
    };
    let table = entry.line_table();

    let mut out = Vec::with_capacity(decls.len());
    for decl in decls.iter() {
        let one_body = of_one_body(decls, decl);
        if one_body.clone().next().is_some_and(|d| d.id != decl.id) {
            continue;
        }
        let Some(routine) = find_routine_by_origin(&entry.file, decl.origin.byte().start) else {
            // Structurally shouldn't happen — every `DeclEntry` is built FROM
            // one of `entry.file`'s routines (see `recompute_file`) — but
            // fail closed by skipping rather than guessing at metrics.
            continue;
        };
        let complexity = crate::analysis::routine_complexity_ir(&entry.file.ir, routine);
        let parameter_count = parameter_count_of(routine);
        let line_count = decl.origin.end.row.saturating_sub(decl.origin.start.row) + 1;
        let ref_count: usize = (one_body.clone())
            .map(|d| effective_incoming_count(snap, &d.id))
            .sum();

        let mut title = format_lens_title(ref_count, complexity, line_count, parameter_count, cfg);
        // ENG-312: an expression outside a routine makes no reference al-sem can count.
        if (one_body.clone()).any(|d| snap.expression_may_call(&d.id)) {
            let (shown, said) = match ref_count {
                0 => (
                    "0 references".to_string(),
                    "references not known".to_string(),
                ),
                1 => ("1 reference".to_string(), "1+ references".to_string()),
                n => (format!("{n} references"), format!("{n}+ references")),
            };
            title = title.replacen(&shown, &said, 1);
        }
        let object_name = object_name_for(&snap.graph, &decl.id.object).unwrap_or("Unknown");

        out.push(CodeLens {
            range: origin_to_range(&decl.origin, table, enc),
            command: Some(Command {
                title,
                command: "al-call-hierarchy.showReferences".to_string(),
                arguments: Some(vec![serde_json::json!({
                    "object": object_name,
                    "procedure": decl.name,
                    "uri": uri,
                })]),
            }),
            data: None,
        });
    }
    out
}

/// Legacy title format, byte-for-byte (`src/handlers.rs`'s `code_lens`):
/// `"{ref_text} | {complexity_text}, {lines_text}, {params_text}"`.
fn format_lens_title(
    ref_count: usize,
    complexity: u32,
    line_count: u32,
    parameter_count: u32,
    cfg: &DiagnosticConfig,
) -> String {
    let ref_text = match ref_count {
        0 => "0 references".to_string(),
        1 => "1 reference".to_string(),
        n => format!("{n} references"),
    };

    let complexity_text = if complexity >= cfg.complexity_critical {
        format!(
            "complexity: {complexity} \u{26a0}\u{fe0f} (>{})",
            cfg.complexity_critical
        )
    } else if complexity >= cfg.complexity_warning {
        format!("complexity: {complexity} (>{})", cfg.complexity_warning)
    } else {
        format!("complexity: {complexity}")
    };

    let lines_text = if line_count > cfg.length_critical {
        format!(
            "lines: {line_count} \u{26a0}\u{fe0f} (>{})",
            cfg.length_critical
        )
    } else {
        format!("lines: {line_count}")
    };

    let params_text = if parameter_count >= cfg.params_critical {
        format!(
            "params: {parameter_count} \u{26a0}\u{fe0f} (>{})",
            cfg.params_critical
        )
    } else if parameter_count >= cfg.params_warning {
        format!("params: {parameter_count} (>{})", cfg.params_warning)
    } else {
        format!("params: {parameter_count}")
    };

    format!("{ref_text} | {complexity_text}, {lines_text}, {params_text}")
}

/// Legacy hardcoded 0 parameters for triggers (a T3-deleted `parser.rs`
/// behavior, kept for continuity) — mirrored here from the raw `RoutineDecl`.
pub(crate) fn parameter_count_of(routine: &RoutineDecl) -> u32 {
    match routine.kind {
        RoutineKind::Trigger => 0,
        RoutineKind::Procedure => routine.params.len() as u32,
    }
}

/// Find the `RoutineDecl` a `DeclEntry` was built from, by matching its whole-
/// declaration span's start byte offset — `DeclEntry.origin` is copied
/// byte-for-byte from `RoutineDecl.origin` in `recompute_file`, and two
/// routines in the same file can never share a span start, so this is an
/// exact, unambiguous correlation. Shared with `diagnostics.rs`, which needs
/// the same routine (for its `kind`/`attributes`) to apply the unused-
/// procedure exclusion rules.
pub(crate) fn find_routine_by_origin(
    file: &AlFile,
    origin_byte_start: usize,
) -> Option<&RoutineDecl> {
    file.objects
        .iter()
        .flat_map(|o| o.routines.iter())
        .find(|r| r.origin.byte().start == origin_byte_start)
}

/// Generalizes legacy's `CallGraph::get_incoming_call_count` (direct calls +
/// event-subscription count, `src/graph.rs:865-886`) onto the engine's edge
/// model:
///
/// - **direct**: `snap.incoming[id]` — every `Call`/`Run`/`ImplicitTrigger`
///   edge targeting `id`, PLUS every `EventFlow` edge targeting `id` (i.e.
///   `id` is a SUBSCRIBER of some publisher — see `LspSnapshot::incoming`'s
///   doc). This is the mechanism that makes an `[EventSubscriber]` routine
///   "used" without any attribute-based special-casing (see `diagnostics.rs`'s
///   module doc, rule R2).
/// - **as-publisher fan-out**: `snap.publisher_fanout[id]` — the REAL
///   resolved-subscriber count when `id` is a PUBLISHER (precomputed once per
///   snapshot rebuild — see [`crate::lsp::snapshot::LspSnapshot::publisher_fanout`]'s
///   doc). O(1): a t3 whole-branch review found the ORIGINAL version of this
///   function scanned ALL of `event_edges` on every single call (`O(event_edges)`
///   per query), and `compute_all` calls it once per declaration on every
///   diagnostics recompute — itself run on every snapshot swap, INCLUDING a
///   rung-1 single-file body edit — making a full diagnostics pass
///   `O(decls × event_edges)`: quadratic in workspace size, measured 3.4x
///   slower for a 2x larger event-bearing corpus. `publisher_fanout` already
///   sums ROUTES (never mere edge presence — `emit_event_flow_edges` emits
///   one `ClassifiedEdge` per publisher UNCONDITIONALLY, even with zero
///   subscribers (the LSP snapshot drops route-less ones), so a publisher's
///   own entry existing is never itself
///   evidence of usage), mirroring legacy's own
///   `event_subscriptions.get(qname).len()` term (rule R5's "subscribed" half).
#[must_use]
pub(crate) fn effective_incoming_count(snap: &LspSnapshot, id: &RoutineNodeId) -> usize {
    let direct = snap.incoming_count(id);
    let as_publisher_fan_out = snap.publisher_fanout(id);
    direct + as_publisher_fan_out
}

/// ENG-1186: `d` and the declarations of the same routine under another object number: a header that
/// `#if` splits can give one body an object per build. `decls` is the file's, sorted by place. Listed
/// once, at the first, with the callers of all.
pub(crate) fn of_one_body<'a>(
    decls: &'a [DeclEntry],
    d: &'a DeclEntry,
) -> impl Iterator<Item = &'a DeclEntry> + Clone {
    let start = d.origin.byte().start;
    let first = decls.partition_point(|x| x.origin.byte().start < start);
    decls[first..]
        .iter()
        .take_while(move |x| x.origin.byte().start == start)
        .filter(move |x| {
            x.id == d.id
                || x.id.object != d.id.object
                    && x.id.name_lc == d.id.name_lc
                    && x.id.params_count == d.id.params_count
        })
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::program::resolve::full::OnDuplicate;
    use crate::protocol::path_to_uri;

    const ALPHA_SRC: &str = r#"codeunit 50100 "LensAlpha"
{
    procedure Caller1()
    begin
        CalledProc();
    end;

    procedure Caller2()
    begin
        CalledProc();
    end;

    procedure CalledProc()
    begin
    end;

    procedure Branchy(X: Integer; Y: Integer)
    begin
        if X > 0 then begin
            if Y > 0 then begin
            end;
        end;
    end;

    trigger OnRun()
    begin
    end;
}
"#;

    fn write_fixture(dir: &std::path::Path) {
        std::fs::write(
            dir.join("app.json"),
            r#"{
    "id": "77777777-0000-0000-0000-000000000012",
    "name": "Task12 Lens Fixture",
    "publisher": "probe",
    "version": "1.0.0.0"
}"#,
        )
        .expect("write app.json");
        std::fs::write(dir.join("Alpha.al"), ALPHA_SRC).expect("write Alpha.al");
    }

    fn fixture_dir() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("tempdir");
        write_fixture(dir.path());
        dir
    }

    fn uri_string(dir: &std::path::Path, file: &str) -> String {
        path_to_uri(&dir.join(file)).as_str().to_string()
    }

    fn lens_for<'a>(lenses: &'a [CodeLens], proc_name: &str) -> &'a CodeLens {
        lenses
            .iter()
            .find(|l| {
                l.command.as_ref().is_some_and(|c| {
                    c.arguments
                        .as_ref()
                        .is_some_and(|a| a[0]["procedure"].as_str() == Some(proc_name))
                })
            })
            .unwrap_or_else(|| panic!("no lens for {proc_name}; got {lenses:#?}"))
    }

    // ── one lens per declaration, unfiltered by kind (procs + trigger) ─────

    #[test]
    fn code_lenses_one_per_declaration_including_triggers() {
        let dir = fixture_dir();
        let snap = LspSnapshot::build_full(dir.path(), OnDuplicate::Label).expect("build_full");
        let uri = uri_string(dir.path(), "Alpha.al");
        let cfg = DiagnosticConfig::default();

        let lenses = code_lenses(&snap, PositionEncoding::Utf16, &uri, &cfg);
        assert_eq!(
            lenses.len(),
            5,
            "Caller1, Caller2, CalledProc, Branchy, OnRun — got {lenses:#?}"
        );
        // The trigger must ALSO get a lens (legacy's get_definitions_in_file
        // was unfiltered by DefinitionKind).
        assert!(
            lenses.iter().any(
                |l| l.command.as_ref().unwrap().title.contains("complexity:")
                    && l.command.as_ref().unwrap().arguments.as_ref().unwrap()[0]["procedure"]
                        .as_str()
                        == Some("OnRun")
            ),
            "OnRun trigger must have a lens too; got {lenses:#?}"
        );
    }

    // ── ref count matches `incoming` exactly (Task 11 fixture numbers) ─────

    #[test]
    fn code_lenses_ref_count_matches_incoming() {
        let dir = fixture_dir();
        let snap = LspSnapshot::build_full(dir.path(), OnDuplicate::Label).expect("build_full");
        let uri = uri_string(dir.path(), "Alpha.al");
        let cfg = DiagnosticConfig::default();

        let lenses = code_lenses(&snap, PositionEncoding::Utf16, &uri, &cfg);
        let called = lens_for(&lenses, "CalledProc");
        let title = &called.command.as_ref().unwrap().title;
        assert!(
            title.starts_with("2 references"),
            "CalledProc has 2 callers; got title {title:?}"
        );

        let called_decl = snap.decls_by_file["Alpha.al"]
            .iter()
            .find(|d| d.name == "CalledProc")
            .expect("CalledProc decl");
        assert_eq!(
            snap.incoming_count(&called_decl.id),
            2,
            "sanity: snap.incoming must agree with the lens's own count"
        );

        let caller1 = lens_for(&lenses, "Caller1");
        assert!(
            caller1
                .command
                .as_ref()
                .unwrap()
                .title
                .starts_with("0 references"),
            "Caller1 has no callers; got {:?}",
            caller1.command
        );

        let one_ref_dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            one_ref_dir.path().join("app.json"),
            r#"{"id":"88888888-0000-0000-0000-000000000012","name":"OneRef","publisher":"p","version":"1.0.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            one_ref_dir.path().join("One.al"),
            r#"codeunit 50200 "One"
{
    procedure Caller()
    begin
        Callee();
    end;

    procedure Callee()
    begin
    end;
}
"#,
        )
        .unwrap();
        let one_snap =
            LspSnapshot::build_full(one_ref_dir.path(), OnDuplicate::Label).expect("build_full");
        let one_uri = uri_string(one_ref_dir.path(), "One.al");
        let one_lenses = code_lenses(&one_snap, PositionEncoding::Utf16, &one_uri, &cfg);
        let callee_lens = lens_for(&one_lenses, "Callee");
        assert!(
            callee_lens
                .command
                .as_ref()
                .unwrap()
                .title
                .starts_with("1 reference "),
            "singular form for exactly 1 reference; got {:?}",
            callee_lens.command
        );
    }

    /// ENG-312: a routine a page field may call has no complete reference count:
    /// `Shown` only from the field, `Both` from the field and one call site.
    #[test]
    fn code_lenses_say_a_count_an_expression_may_add_to_is_not_complete() {
        let titles = |source: &str| {
            let dir = tempfile::tempdir().expect("tempdir");
            std::fs::write(
                dir.path().join("app.json"),
                r#"{"id":"88888888-0000-0000-0000-000000000312","name":"E312","publisher":"p","version":"1.0.0.0"}"#,
            )
            .unwrap();
            let page = format!(
                "table 50300 T {{ fields {{ field(1; A; Integer) {{ }} }} }}\n\
                 page 50301 P\n{{\n    SourceTable = T;\n    layout {{ area(Content) {{ field(F; {source}) {{ }} field(G; {source2}) {{ }} }} }}\n\
                 \n    trigger OnOpenPage()\n    begin\n        Both();\n    end;\n\n    procedure Shown(): Integer\n    begin\n    end;\n\n    procedure Both(): Integer\n    begin\n    end;\n}}\n",
                source2 = source.replace("Shown", "Both"),
            );
            std::fs::write(dir.path().join("P.al"), page).unwrap();
            let snap = LspSnapshot::build_full(dir.path(), OnDuplicate::Label).expect("build_full");
            let uri = uri_string(dir.path(), "P.al");
            let lenses = code_lenses(
                &snap,
                PositionEncoding::Utf16,
                &uri,
                &DiagnosticConfig::default(),
            );
            let title = |name: &str| {
                lens_for(&lenses, name)
                    .command
                    .as_ref()
                    .unwrap()
                    .title
                    .clone()
            };
            (title("Shown"), title("Both"))
        };
        let (shown, both) = titles("0");
        assert!(shown.starts_with("0 references"), "control: {shown}");
        assert!(both.starts_with("1 reference "), "control: {both}");
        let (shown, both) = titles("Shown()");
        assert!(shown.starts_with("references not known"), "{shown}");
        assert!(both.starts_with("1+ references"), "{both}");
    }

    /// ENG-1243: where the build chooses the overload, the caller is listed at each, and counted there.
    /// DISCRIMINATION: with `overloads_by_build` always `None`, the second one has 0 references.
    #[test]
    fn each_overload_that_some_build_runs_counts_its_caller() {
        let asked = |count: &str| {
            let dir = tempfile::tempdir().expect("tempdir");
            std::fs::write(
                dir.path().join("app.json"),
                r#"{"id":"88888888-0000-0000-0000-000000001243","name":"E1243","publisher":"p","version":"1.0.0.0"}"#,
            )
            .unwrap();
            let user = format!(
                "table 50300 T {{ fields {{ field(1; A; Integer) {{ }} }}\n{count}\n}}\n\
                 codeunit 50301 U {{\nprocedure Go() var R: Record T; begin Show(R.Count()); end;\n\
                 procedure Show(X: Text) begin end;\nprocedure Show(X: Integer) begin end;\n}}\n"
            );
            std::fs::write(dir.path().join("U.al"), user).unwrap();
            let snap = LspSnapshot::build_full(dir.path(), OnDuplicate::Label).expect("build_full");
            let decls = snap.decls_by_file["U.al"].iter();
            decls
                .filter(|d| d.name == "Show")
                .map(|d| {
                    let callers = crate::lsp::handlers::incoming_callers(&snap, &d.id);
                    (effective_incoming_count(&snap, &d.id), callers.len())
                })
                .collect::<Vec<_>>()
        };
        let one = "procedure Count(): Text begin end;";
        assert_eq!(asked(one), [(1, 1), (0, 0)], "control");
        for form in [
            format!("#if OLD\nlocal {one}\n#else\n{one}\n#endif"),
            format!("#if OLD\n{one}\n#endif"),
        ] {
            assert_eq!(asked(&form), [(1, 1), (1, 1)], "{form}");
        }
    }

    // ── complexity delegates to the canonical IR walker, never re-derived ──

    #[test]
    fn code_lenses_complexity_matches_routine_complexity_ir() {
        let dir = fixture_dir();
        let snap = LspSnapshot::build_full(dir.path(), OnDuplicate::Label).expect("build_full");
        let uri = uri_string(dir.path(), "Alpha.al");
        let cfg = DiagnosticConfig::default();

        let entry = snap.parsed.get("Alpha.al").expect("Alpha.al parsed");
        let branchy_decl = snap.decls_by_file["Alpha.al"]
            .iter()
            .find(|d| d.name == "Branchy")
            .expect("Branchy decl");
        let routine = find_routine_by_origin(&entry.file, branchy_decl.origin.byte().start)
            .expect("Branchy routine");
        let expected_complexity = crate::analysis::routine_complexity_ir(&entry.file.ir, routine);
        // Sanity: this fixture's nested-if body must have complexity > 1 so
        // the assertion below is non-trivial (base 1 + 2 nested ifs = 3).
        assert_eq!(expected_complexity, 3, "fixture assumption");

        let lenses = code_lenses(&snap, PositionEncoding::Utf16, &uri, &cfg);
        let branchy_lens = lens_for(&lenses, "Branchy");
        let title = &branchy_lens.command.as_ref().unwrap().title;
        assert!(
            title.contains(&format!("complexity: {expected_complexity}")),
            "title must show the SAME complexity routine_complexity_ir computes; got {title:?}"
        );
        // 2 declared parameters.
        assert!(title.contains("params: 2"), "{title:?}");
    }

    // ── threshold indicator (⚠️) appears once a metric crosses `critical` ──

    #[test]
    fn code_lenses_shows_warning_marker_past_critical_threshold() {
        let dir = fixture_dir();
        let snap = LspSnapshot::build_full(dir.path(), OnDuplicate::Label).expect("build_full");
        let uri = uri_string(dir.path(), "Alpha.al");

        let cfg = DiagnosticConfig {
            complexity_critical: 2, // Branchy's complexity (3) now exceeds it.
            ..DiagnosticConfig::default()
        };

        let lenses = code_lenses(&snap, PositionEncoding::Utf16, &uri, &cfg);
        let branchy_lens = lens_for(&lenses, "Branchy");
        let title = &branchy_lens.command.as_ref().unwrap().title;
        assert!(
            title.contains('\u{26a0}'),
            "complexity past critical threshold must show the warning marker; got {title:?}"
        );
    }

    // ── a header `#if` splits over two bases: one body, listed once ────────

    /// ENG-1186: such an object is one per base over one body. Each list shows a routine and a call
    /// of the body once, and what only one arm of the body has is still there.
    ///
    /// DISCRIMINATION, one at a time: without `recompute_file`'s `decls.dedup_by` there are seven
    /// lenses, and two unused hints at one place; without its `edges.retain` `Called` has two
    /// references; without `listed` in `event_publishers_in_file` there are two events.
    #[test]
    fn a_split_headers_shared_body_is_listed_once() {
        const SRC: &str = r#"table 50101 "T1" { fields { field(1; K; Integer) { } } }
table 50102 "T2" { fields { field(1; K; Integer) { } } }
#if A
tableextension 50110 "E" extends "T1"
#else
tableextension 50110 "E" extends "T2"
#endif
{
    local procedure Called()
    begin
    end;

    local procedure Unused()
    begin
        Called();
    end;

    [IntegrationEvent(false, false)]
    local procedure Raise()
    begin
    end;

#if not A
    local procedure Second()
    begin
    end;
#endif
}
"#;
        let dir = fixture_dir();
        std::fs::write(dir.path().join("Ext.al"), SRC).unwrap();
        let snap = LspSnapshot::build_full(dir.path(), OnDuplicate::Label).expect("build_full");
        let (uri, enc) = (uri_string(dir.path(), "Ext.al"), PositionEncoding::Utf16);
        let cfg = DiagnosticConfig::default();

        let lenses = code_lenses(&snap, enc, &uri, &cfg);
        assert_eq!(lenses.len(), 4, "{lenses:#?}");
        let title = &lens_for(&lenses, "Called").command.as_ref().unwrap().title;
        // `+`: what else a name in this body means depends on the build.
        assert!(title.starts_with("1+ references |"), "{title}");
        lens_for(&lenses, "Second");

        let decl = |name: &str| {
            let decls = &snap.decls_by_file["Ext.al"];
            decls.iter().find(|d| d.name == name).unwrap().id.clone()
        };
        let node = decl("Called");
        let calls =
            crate::lsp::handlers::incoming(&snap, enc, &crate::lsp::handlers::ItemData { node });
        assert_eq!(calls.len(), 1, "{calls:#?}");
        assert_eq!(calls[0].from_ranges.len(), 1, "{calls:#?}");
        let node = decl("Unused");
        let calls =
            crate::lsp::handlers::outgoing(&snap, enc, &crate::lsp::handlers::ItemData { node });
        assert_eq!(calls.len(), 1, "{calls:#?}");
        assert_eq!(calls[0].from_ranges.len(), 1, "{calls:#?}");

        let events = crate::lsp::custom::event_publishers_in_file(&snap, enc, &uri);
        assert_eq!(events.len(), 1, "{events:#?}");

        let hints = crate::lsp::diagnostics::compute_all(&snap, enc, &cfg);
        let (_, hints) = (hints.iter())
            .find(|(uri, _)| uri.ends_with("Ext.al"))
            .unwrap();
        let hints: Vec<_> = hints
            .iter()
            .map(|d| (d.range.start.line, &d.message))
            .collect();
        assert_eq!(hints.len(), 2, "`Unused` and `Second`: {hints:#?}");
    }

    // ── unknown uri / no declarations → empty, never a panic ───────────────

    #[test]
    fn code_lenses_empty_for_unknown_uri_and_declaration_free_file() {
        let dir = fixture_dir();
        std::fs::write(dir.path().join("Empty.al"), "// no declarations here\n").unwrap();
        let snap = LspSnapshot::build_full(dir.path(), OnDuplicate::Label).expect("build_full");
        let cfg = DiagnosticConfig::default();

        let bogus_uri = path_to_uri(&dir.path().join("DoesNotExist.al"))
            .as_str()
            .to_string();
        assert!(code_lenses(&snap, PositionEncoding::Utf16, &bogus_uri, &cfg).is_empty());

        let empty_uri = uri_string(dir.path(), "Empty.al");
        assert!(code_lenses(&snap, PositionEncoding::Utf16, &empty_uri, &cfg).is_empty());
    }
}
