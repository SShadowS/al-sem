//! D32 — a `local procedure` parameter of type `Boolean` is passed the same
//! literal (`true` or `false`) at every resolved primary-app call site. The
//! parameter is dead: either the value is never actually variable, or the
//! branches it gates can be flattened out of the procedure.
//!
//! Port of al-sem `src/detectors/d32-constant-boolean-parameter.ts`.
//!
//! Tight scope (mirrors al-sem):
//!  - `local` in every build only — public/internal/protected
//!    procedures may have callers outside the workspace; non-local stay out.
//!  - `kind == "procedure"` only — triggers and event subscribers have
//!    publisher-dictated signatures; flattening is not an option.
//!  - `body_available` — bodyless routines have no callsite evidence.
//!  - parameter `type_text` contains "boolean" (case-insensitive word-boundary
//!    check — hand-rolled without regex).
//!  - at least 2 resolved primary-app call sites (direct kind only).
//!  - every reaching edge must be `direct`; mixed call shapes leave too much
//!    uncertainty — bail rather than risk a false positive.
//!  - each direct-edge callsite `argument_texts[param.index]` must exist and
//!    be a boolean literal (`true`/`false`, trimmed + lowercased, exact match).
//!  - all resolved callers must agree on the SAME literal; any divergence skips
//!    that parameter.
//!  - ENG-1014: the body leaves the parameter as the caller passed it (`unchanged_parameters`), and no
//!    call al-sem could not decide may be one to the procedure (`UndecidedCalls`).
//!
//! Within-detector sort: `a.id.cmp(&b.id)`.

use al_syntax::IdentifierFoldExt;
use std::collections::BTreeSet;

use crate::engine::l4::param_guard::{SiteCallees, frame_guards_over};
use crate::engine::l5::confidence::to_confidence;
use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::detectors::anchor_of;
use crate::engine::l5::finding::{Evidence, EvidenceStep, Finding, FindingConfidence, FixOption};
use crate::engine::l5::fingerprint::FingerprintIndex;
use crate::engine::l5::registry::{DetectorError, DetectorOutput, DetectorStats};
use crate::engine::l5::undecided_calls::UndecidedCalls;
use crate::program::model::workspace::{Model, ModelParameter, ModelRoutine};

pub(crate) const DETECTOR: &str = "d32-constant-boolean-parameter";

/// `isBooleanLiteral` — matches exactly "true" or "false" (case-insensitive,
/// after trimming). Returns the canonical lowercase form, or `None`.
fn is_boolean_literal(arg: &str) -> Option<&'static str> {
    match arg.trim().fold_identifier().as_str() {
        "true" => Some("true"),
        "false" => Some("false"),
        _ => None,
    }
}

/// Hand-rolled word-boundary check for "boolean" (case-insensitive) in
/// `type_text`. Mirrors al-sem `/\bBoolean\b/i`.
///
/// A "word boundary" here means: the character before the match (if any) and
/// the character after the match (if any) must each be a non-alphanumeric,
/// non-underscore character (i.e. NOT `[A-Za-z0-9_]`).
fn has_boolean_word(type_text: &str) -> bool {
    let needle = "boolean";
    let lower = type_text.fold_identifier();
    let bytes = lower.as_bytes();
    let nlen = needle.len();
    let tlen = bytes.len();
    if tlen < nlen {
        return false;
    }
    for i in 0..=(tlen - nlen) {
        if &bytes[i..i + nlen] != needle.as_bytes() {
            continue;
        }
        // Word-boundary check before the match.
        if i > 0 {
            let b = bytes[i - 1];
            if b.is_ascii_alphanumeric() || b == b'_' {
                continue;
            }
        }
        // Word-boundary check after the match.
        let after = i + nlen;
        if after < tlen {
            let b = bytes[after];
            if b.is_ascii_alphanumeric() || b == b'_' {
                continue;
            }
        }
        return true;
    }
    false
}

/// ENG-1014: the by-value Booleans of `callee` that hold the caller's argument for the whole body:
/// never assigned, never handed to a `var` parameter (an event's `var IsHandled`) or to a call
/// al-sem can't place. The rule is `param_guard`'s; a routine it can't read (no statement tree, a
/// `with`) has none. A routine declared in several `#if` arms: in every arm.
fn unchanged_parameters(
    callee: &ModelRoutine,
    resolved: &Model,
    ctx: &DetectorContext,
) -> Vec<u32> {
    let edges = ctx
        .graph
        .edges_by_from
        .get(&callee.id)
        .map_or(&[][..], Vec::as_slice);
    let callees_at = |cs: &str| {
        SiteCallees::of(
            edges
                .iter()
                // ENG-691: a platform event's subscriber shares the call-site id but takes none
                // of the call's arguments.
                .filter(|e| e.kind != "platform-event" && e.callsite_id.as_deref() == Some(cs))
                .map(|e| e.to.as_str())
                .collect(),
            resolved.calls.platform_sites.contains(cs),
        )
    };
    let mut rows = ctx
        .arm_rows
        .rows_or(&callee.id, callee)
        .into_iter()
        .map(|r| {
            // The guard reads `Rec.Flag := Flag` as a write of the parameter `Flag`, for it goes by
            // the target's last name. That is a field's write, and common.
            let mut r = r.clone();
            r.var_assignments.retain(|a| !a.lhs_is_member);
            frame_guards_over(&r, callees_at, &ctx.routine_by_id)
                .map(|f| f.usable)
                .unwrap_or_default()
        });
    let mut unchanged = rows.next().unwrap_or_default();
    for row in rows {
        unchanged.retain(|i| row.contains(i));
    }
    unchanged
}

pub fn detect_d32(
    resolved: &Model,
    ctx: &DetectorContext,
) -> Result<DetectorOutput, DetectorError> {
    let ws = &resolved.workspace;
    let fp_index = &ctx.fingerprint_index;
    let undecided = UndecidedCalls::of(resolved);
    let mut findings: Vec<Finding> = Vec::new();
    let mut candidates_considered = 0usize;
    let mut skipped_non_local = 0u64;
    let mut skipped_no_boolean_params = 0u64;
    let mut skipped_too_few_callers = 0u64;
    let mut skipped_unresolved_or_mixed_edges = 0u64;
    let mut skipped_varies = 0u64;

    for callee in &ws.routines {
        // roleOf(callee) !== "primary" → skip. Source-only: every routine is
        // primary (mirrors al-sem semantics).
        if !callee.body_available {
            continue;
        }
        // kind == "procedure" only.
        if callee.kind != "procedure" {
            continue;
        }
        // `local` in every build only: all its callers are in its object.
        if callee.widest_access() != Some("local") {
            skipped_non_local += 1;
            continue;
        }

        // Boolean parameters.
        let bool_params: Vec<&ModelParameter> = callee
            .parameters
            .iter()
            .filter(|p| has_boolean_word(&p.type_text))
            .collect();
        if bool_params.is_empty() {
            skipped_no_boolean_params += 1;
            continue;
        }

        // Incoming edges from the reverse call graph.
        let incoming: &[crate::engine::l4::combined_graph::CombinedEdge] = ctx
            .reverse_call_graph
            .get(&callee.id)
            .map(|v| v.as_slice())
            .unwrap_or(&[]);

        let direct_edges: Vec<_> = incoming.iter().filter(|e| e.kind == "direct").collect();

        if direct_edges.len() < 2 {
            skipped_too_few_callers += 1;
            continue;
        }

        // Any non-direct edge → mixed → bail.
        if incoming.iter().any(|e| e.kind != "direct") {
            skipped_unresolved_or_mixed_edges += 1;
            continue;
        }

        // ENG-312: a page field's expression may pass another value. ENG-1014: so may a call that
        // could not be decided.
        if resolved.may_have_unseen_caller(callee) || undecided.may_call(callee) {
            skipped_unresolved_or_mixed_edges += 1;
            continue;
        }

        candidates_considered += 1;
        let mut unchanged: Option<Vec<u32>> = None;

        for param in bool_params {
            let mut values: BTreeSet<&'static str> = BTreeSet::new();
            let mut bailed = false;

            for e in &direct_edges {
                // Resolve caller.
                let caller = match ctx.routine_by_id.get(e.from.as_str()) {
                    Some(r) => r,
                    None => {
                        bailed = true;
                        break;
                    }
                };
                // roleOf(caller) !== "primary" → bail. Source-only: always primary.
                // (Mirrors al-sem's `roleOf(caller) !== "primary"` check.)
                // For completeness: body_available is not required of the CALLER
                // (only that we can find the call site).

                // Find the call site by callsite_id.
                let callsite_id = match e.callsite_id.as_deref() {
                    Some(id) => id,
                    None => {
                        bailed = true;
                        break;
                    }
                };
                // Engine limits B2: in the caller's row (its `#if` arm) that
                // holds the call.
                let caller = ctx.arm_rows.row_for(&e.from, callsite_id, caller);
                let cs = caller.call_sites.iter().find(|cs| cs.id == callsite_id);
                let cs = match cs {
                    Some(c) => c,
                    None => {
                        bailed = true;
                        break;
                    }
                };

                // argument_texts[param.index]
                let arg_text = cs.argument_texts.get(param.index as usize);
                let arg_text = match arg_text {
                    Some(t) => t,
                    None => {
                        bailed = true;
                        break;
                    }
                };

                let lit = match is_boolean_literal(arg_text) {
                    Some(l) => l,
                    None => {
                        bailed = true;
                        break;
                    }
                };

                values.insert(lit);
                if values.len() > 1 {
                    bailed = true;
                    break;
                }
            }

            if bailed {
                skipped_varies += 1;
                continue;
            }

            let constant = match values.into_iter().next() {
                Some(v) => v,
                None => continue,
            };

            // Asked only here: few routines get this far.
            if !unchanged
                .get_or_insert_with(|| unchanged_parameters(callee, resolved, ctx))
                .contains(&param.index)
            {
                skipped_varies += 1;
                continue;
            }

            emit(
                callee,
                param,
                constant,
                direct_edges.len(),
                &mut findings,
                fp_index,
            );
        }
    }

    findings.sort_by(|a, b| a.id.cmp(&b.id));

    let emitted = findings.len();
    let mut stats = DetectorStats::new(DETECTOR, candidates_considered, emitted);
    stats.add_skip("nonLocal", skipped_non_local);
    stats.add_skip("noBooleanParams", skipped_no_boolean_params);
    stats.add_skip("tooFewCallers", skipped_too_few_callers);
    stats.add_skip("unresolvedOrMixedEdges", skipped_unresolved_or_mixed_edges);
    stats.add_skip("varies", skipped_varies);
    Ok(DetectorOutput::no_diag(findings, stats))
}

fn emit(
    callee: &ModelRoutine,
    param: &ModelParameter,
    constant_value: &str,
    caller_count: usize,
    findings: &mut Vec<Finding>,
    fp_index: &FingerprintIndex,
) {
    let path = vec![EvidenceStep {
        routine_id: callee.id.clone(),
        operation_id: None,
        callsite_id: None,
        loop_id: None,
        source_anchor: anchor_of(&callee.source_anchor, callee),
        note: format!(
            "local procedure {}({}: {}) — parameter at position {}",
            callee.name, param.name, param.type_text, param.index
        ),
    }];

    let id = format!("d32/{}/p{}", callee.id, param.index);
    let root_cause_key = id.clone();

    let confidence: FindingConfidence = to_confidence(&[], "likely");

    let root_cause = format!(
        "{} declares Boolean parameter '{}' at position {}, but all {} resolved primary-app \
         callers pass `{}` — the parameter is dead.",
        callee.name, param.name, param.index, caller_count, constant_value
    );

    let fix_description = format!(
        "Flatten the procedure: assume '{} = {}' at every site, simplify the body, and remove \
         the parameter. If the parameter is intended for future use, leave a TODO documenting it.",
        param.name, constant_value
    );

    let mut finding = Finding {
        id,
        root_cause_key,
        detector: DETECTOR.to_string(),
        title: "Boolean parameter is always passed the same literal".into(),
        root_cause,
        severity: "info".to_string(),
        confidence,
        primary_location: anchor_of(&callee.source_anchor, callee),
        evidence_path: path,
        additional_paths: None,
        affected_objects: vec![callee.object_id.as_str().into()],
        affected_tables: Vec::new(),
        fix_options: vec![FixOption {
            description: fix_description.into(),
            safety: "medium".into(),
        }],
        provenance: vec![Evidence {
            source: "tree-sitter",
            note: None,
        }],
        actionable_anchor: None,
        fingerprint: None,
        event_kind: None,
        cross_extension_subscribers: None,
        cohort_contexts: None,
        loose_subject: None,
    };
    finding.fingerprint = Some(fp_index.fingerprint_of(&finding));
    findings.push(finding);
}

#[cfg(test)]
mod tests {
    use super::detect_d32;
    use crate::engine::l5::detector_context::build_detector_context;
    use crate::engine::l5::registry::substrate;
    use crate::program::model::program_calls::assemble_and_resolve_inline_program_default;

    /// The `(routine, parameter index)` pairs d32 reports in a codeunit with `members`, sorted, and
    /// its `varies` count. `Root` calls each of `calls` twice, so every call site agrees.
    fn reported(calls: &[&str], members: &str) -> (Vec<(String, String)>, u64) {
        let calls: String = calls.iter().map(|c| format!("{c}; {c};\n")).collect();
        let src = format!(
            "interface \"D32 I\" {{ procedure Update(var B: Boolean); }}\n\
             codeunit 50100 \"D32 C\"\n{{\n    procedure Root(I: Interface \"D32 I\")\n    begin\n\
             {calls}    end;\n{members}}}\n"
        );
        let m = assemble_and_resolve_inline_program_default(
            &[("src/C.al".to_string(), src)],
            "11111111-0000-0000-0000-000000001014",
        );
        let owned = build_detector_context(&m, substrate::ALL);
        let out = detect_d32(&m, &owned.ctx()).expect("d32 runs");
        let mut pairs: Vec<(String, String)> = out
            .findings
            .iter()
            .map(|f| {
                let name = f.root_cause.split(' ').next().unwrap_or_default();
                let index = f.id.rsplit("/p").next().unwrap_or_default();
                (name.to_string(), index.to_string())
            })
            .collect();
        pairs.sort();
        let varies = out.stats.skipped.get("varies").copied().unwrap_or(0);
        (pairs, varies)
    }

    /// ENG-1014: every caller passes `false`, but the body may change the parameter before it is
    /// tested, so it is not dead. Discrimination (2026-12-26): without the `unchanged_parameters`
    /// check every row is reported; with only the callee's own row read, the first `#if` row is;
    /// with only the first arm read, the `#else` row is; with a call al-sem can't place taken for
    /// one that only reads, the interface's and the unloaded codeunit's rows are.
    #[test]
    fn a_parameter_the_body_may_change_is_not_dead() {
        let rows = [
            (
                "handed to an event as `var`",
                "Post(false)",
                "local procedure Post(IsHandled: Boolean) begin OnBeforePost(IsHandled); if IsHandled then exit; Message('x'); end;
                 [IntegrationEvent(false, false)] local procedure OnBeforePost(var IsHandled: Boolean) begin end;",
            ),
            (
                "assigned, another letter case",
                "Set(false)",
                "local procedure Set(Done: Boolean) begin DONE := Today() > 20260101D; if Done then Message('x'); end;",
            ),
            (
                "a quoted name, assigned",
                "Quoted(false)",
                "local procedure Quoted(\"Is Done\": Boolean) begin \"Is Done\" := Today() > 20260101D; if \"Is Done\" then Message('x'); end;",
            ),
            (
                "written by a platform method",
                "Eval(false)",
                "local procedure Eval(Done: Boolean) begin Evaluate(Done, 'true'); if Done then Message('x'); end;",
            ),
            (
                "handed to an interface nobody here implements",
                "Open(I, false)",
                "local procedure Open(I: Interface \"D32 I\"; Done: Boolean) begin I.Update(Done); if Done then Message('x'); end;",
            ),
            (
                "assigned in one `#if` arm only",
                "Arm(false)",
                "#if A
                 local procedure Arm(Done: Boolean) begin Done := Today() > 20260101D; if Done then Message('x'); end;
                 #else
                 local procedure Arm(Done: Boolean) begin if Done then Message('x'); end;
                 #endif\n",
            ),
            (
                "assigned in the `#else` arm only",
                "Arm(false)",
                "#if A
                 local procedure Arm(Done: Boolean) begin if Done then Message('x'); end;
                 #else
                 local procedure Arm(Done: Boolean) begin Done := Today() > 20260101D; if Done then Message('x'); end;
                 #endif\n",
            ),
            (
                "handed to a codeunit that isn't loaded, which may take it as `var`",
                "Away(false)",
                "local procedure Away(Done: Boolean) var Gone: Codeunit \"D32 Gone\"; begin Gone.Take(Done); if Done then Message('x'); end;",
            ),
        ];
        let wrong: Vec<&str> = rows
            .iter()
            .filter(|(_, call, members)| {
                let (pairs, varies) = reported(&[call], members);
                !pairs.is_empty() || varies == 0
            })
            .map(|(what, ..)| *what)
            .collect();
        assert_eq!(wrong, [""; 0], "reported, or not counted as `varies`");
    }

    /// The other side: a parameter that is only read stays reported, also beside one the body
    /// changes, when it goes on to a by-value parameter or a platform method that reads it, and
    /// when a field of the same name takes its value. Discrimination (2026-12-26): with the field
    /// writes left in the row, `Kept` is not reported.
    #[test]
    fn a_parameter_the_body_only_reads_is_still_dead() {
        let (pairs, varies) = reported(
            &["Plain(false)", "On(true)", "Shown(false)", "Two(false, true)", "Kept(false)"],
            "local procedure Plain(Flag: Boolean) begin if Flag then Message('x'); end;
             local procedure On(Flag: Boolean) begin Take(Flag); Take(not Flag); end;
             local procedure Take(Flag: Boolean) begin if Flag then Message('x'); end;
             local procedure Shown(Flag: Boolean) begin Message('%1', Flag); Message(Format(Flag)); end;
             local procedure Two(Done: Boolean; Flag: Boolean) begin Done := not Done; if Done and Flag then Message('x'); end;
             local procedure Kept(Flag: Boolean) var R: Record \"D32 T\"; begin R.Flag := Flag; R.Insert(); end;
}
table 50100 \"D32 T\" { fields { field(1; Flag; Boolean) { } }
",
        );
        let want = [
            ("Kept", "0"),
            ("On", "0"),
            ("Plain", "0"),
            ("Shown", "0"),
            ("Two", "1"),
        ];
        assert_eq!(
            pairs,
            want.map(|(n, i)| (n.to_string(), i.to_string())),
            "the read-only parameters"
        );
        assert_eq!(
            varies, 2,
            "Two's `Done`, and Take's (its callers pass no literal)"
        );
    }

    /// A filter's token raises `MakeTextFilter`, whose subscriber takes none of `SetFilter`'s
    /// arguments (ENG-691): the parameter is only read. Discrimination (2026-12-26): with the
    /// platform event's edge read as a callee of the call, nothing is reported.
    #[test]
    fn a_platform_events_subscriber_changes_no_argument() {
        let (pairs, _) = reported(
            &["Narrow(false)"],
            "local procedure Narrow(Flag: Boolean) var F: FieldRef; begin F.SetFilter('%1|%me', Flag); end;
}
codeunit 2000000007 \"Filter Helper Triggers\"
{
    [BusinessEvent(false)]
    procedure MakeTextFilter(var TextFilterText: Text) begin end;
}
codeunit 50101 \"D32 S\"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Filter Helper Triggers\", 'MakeTextFilter', '', false, false)]
    local procedure OnMakeTextFilter(var TextFilterText: Text) begin end;
",
        );
        assert_eq!(pairs, [("Narrow".to_string(), "0".to_string())]);
    }
}
