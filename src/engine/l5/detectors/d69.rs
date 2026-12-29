//! D69 — `FindFirst` before a `Next` loop (ENG-719, CentralGauge Q-3 (d)). A
//! `repeat .. until R.Next() = 0` loop that starts from `R.FindFirst()`: `FindFirst` fetches one
//! row, so the loop's `Next` calls fetch the rest one by one, where `FindSet` fetches them in one go.
//!
//! **Pairing** is by tree parentage in the statement tree, never "the nearest FindFirst" by line:
//! the loop's own advance is proven by `PLoop::exhausting_advance` (its `until` exhausts the
//! record's cursor), and the `FindFirst` on the SAME record is either
//! - (a) the statement right before the loop at the same level, as a bare statement
//!   (`R.FindFirst(); repeat .. until R.Next() = 0;`), or
//! - (b) the whole condition of the `if` whose then-branch is exactly the loop
//!   (`if R.FindFirst() then repeat .. until R.Next() = 0;`).
//!
//! `FindLast` is not a form: with `Next()` it walks off the end after one row. Known temporary
//! records are skipped (`tempRecord`): an in-memory table fetches nothing.
//!
//! **Overlap.** CodeCop AA0233 reports the same shape; the `overlapsRule` tag is added with
//! ENG-718's table.

use std::collections::HashMap;

use al_syntax::IdentifierFoldExt;

use crate::engine::l5::confidence::to_confidence;
use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::detectors::{anchor_of, is_known_temp, lower_if_expected_temporary};
use crate::engine::l5::finding::{Evidence, EvidenceStep, Finding, FixOption, id_list};
use crate::engine::l5::registry::{DetectorError, DetectorOutput, DetectorStats};
use crate::program::body::features::{PCFNNode, PLoop};
use crate::program::model::role::Role;
use crate::program::model::workspace::{
    Model, ModelRecordOperation, ModelRoutine, table_by_id_preferring_real,
};

pub(crate) const DETECTOR: &str = "d69-findfirst-before-next-loop";

/// A `FindFirst` paired with the loop it starts: (FindFirst op id, loop).
type Pair<'r> = (String, &'r PLoop);

/// The routine's facts the pairing reads.
struct Cx<'r> {
    ops: HashMap<&'r str, &'r ModelRecordOperation>,
    /// Each exhausting `repeat` loop by the id of its own `Next`.
    loops_by_next: HashMap<&'r str, &'r PLoop>,
}

impl<'r> Cx<'r> {
    /// The loop `n` is, when it is a `repeat` whose `until` holds its own exhausting `Next`.
    fn exhausting_loop(&self, n: &PCFNNode) -> Option<&'r PLoop> {
        if n.kind != "repeat" {
            return None;
        }
        n.condition_leaves.as_deref()?.iter().find_map(|l| {
            (l.kind == "op")
                .then_some(l.operation_id.as_deref())
                .flatten()
                .and_then(|id| self.loops_by_next.get(id).copied())
        })
    }

    /// The `FindFirst` operation that leaf `l` is, when it starts loop `lp` (the same record).
    fn find_first_for(&self, l: &PCFNNode, lp: &PLoop) -> Option<String> {
        if l.kind != "op" {
            return None;
        }
        let op = self.ops.get(l.operation_id.as_deref()?)?;
        let next = self.ops.get(lp.exhausting_advance.as_ref()?.1.as_str())?;
        (op.op == "FindFirst"
            && op
                .record_variable_name
                .eq_fold_identifier(&next.record_variable_name))
        .then(|| op.id.clone())
    }

    /// Every pair under `list`, a sibling list of the tree.
    fn pairs(&self, list: &[PCFNNode], out: &mut Vec<Pair<'r>>) {
        for (i, n) in list.iter().enumerate() {
            // (a) a bare `R.FindFirst();` right before the loop.
            if let Some(lp) = self.exhausting_loop(n)
                && let Some(prev) = i.checked_sub(1).map(|p| &list[p])
                && let Some(ff) = self.find_first_for(prev, lp)
            {
                out.push((ff, lp));
            }
            // (b) `if R.FindFirst() then <the loop>`: the found branch is exactly the loop.
            let leaves = n.condition_leaves.iter().flatten();
            let leaves: Vec<_> = leaves.filter(|l| !l.is_division()).collect();
            if n.kind == "if"
                && let [leaf] = leaves[..]
                && leaf.missed_on() == Some((false, true))
                && let Some([then_block]) = n.children.as_deref()
                && let Some([only]) = then_block.children.as_deref()
                && let Some(lp) = self.exhausting_loop(only)
                && let Some(ff) = self.find_first_for(leaf, lp)
            {
                out.push((ff, lp));
            }
            for c in [&n.children, &n.else_children].into_iter().flatten() {
                self.pairs(c, out);
            }
        }
    }
}

/// The routine's (FindFirst, loop) pairs, sorted by op id.
fn pairs_of(r: &ModelRoutine) -> Vec<Pair<'_>> {
    let Some(tree) = r.statement_tree.as_deref() else {
        return Vec::new();
    };
    let cx = Cx {
        ops: r
            .record_operations
            .iter()
            .map(|o| (o.id.as_str(), o))
            .collect(),
        loops_by_next: r
            .loops
            .iter()
            .filter_map(|l| Some((l.exhausting_advance.as_ref()?.1.as_str(), l)))
            .collect(),
    };
    let mut out = Vec::new();
    cx.pairs(std::slice::from_ref(tree), &mut out);
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out.dedup_by(|a, b| a.0 == b.0);
    out
}

/// Whether loop `lp`'s body moves, re-filters or re-keys `var`, its own record (ENG-719 triage:
/// a `RecRef.SetRecFilter()` mid-loop): FindFirst and FindSet are then not shown equivalent. A
/// repositioning record operation (d10's list), a `Next` besides the loop's own advance, or a
/// member call on the record that is not a read-only record method, or a bare call that may act on
/// it (ENG-858).
fn loop_repositions(
    r: &ModelRoutine,
    lp: &PLoop,
    var: &str,
    platform: &crate::program::model::calls::PlatformSites,
) -> bool {
    use crate::engine::l5::detectors::anchor_within;
    use crate::engine::l5::detectors::d10::{READ_ONLY_RECORD_METHODS, REPOSITIONING_OPS};
    use crate::program::body::features::PCallee;
    use crate::program::resolve::member_catalog::{MemberCatalogKind, member_builtin};
    let is_implicit_rec_name = |v: &str| {
        v.eq_fold_identifier("rec")
            || crate::program::body::ir_walk::is_reserved_implicit_rec_name(v)
    };
    let own_next = lp.exhausting_advance.as_ref().map(|(_, id)| id.as_str());
    let in_loop = |a: &crate::program::body::features::PAnchor| anchor_within(a, &lp.source_anchor);
    r.record_operations.iter().any(|o| {
        o.record_variable_name.eq_fold_identifier(var)
            && in_loop(&o.source_anchor)
            && (REPOSITIONING_OPS.contains(&o.op.as_str())
                || (o.op == "Next" && Some(o.id.as_str()) != own_next))
    }) || r.call_sites.iter().any(|c| {
        in_loop(&c.source_anchor)
            && match &c.callee {
                PCallee::Member { receiver, method } => {
                    receiver.eq_fold_identifier(var)
                        && !READ_ONLY_RECORD_METHODS.contains(&method.fold_identifier().as_str())
                }
                // ENG-858: a bare call may act on the loop's record too: a record method through
                // the implicit `Rec` or a `with` frame, or, on the object's own `Rec`, any code
                // the call may run (its own procedure, a call that did not resolve).
                PCallee::Bare { name } => {
                    let name = name.fold_identifier();
                    if platform.contains(c.id.as_str()) {
                        member_builtin(MemberCatalogKind::Record, &name)
                            && !READ_ONLY_RECORD_METHODS.contains(&name.as_str())
                    } else {
                        is_implicit_rec_name(var)
                    }
                }
                _ => false,
            }
    })
}

pub fn detect_d69(
    resolved: &Model,
    ctx: &DetectorContext,
) -> Result<DetectorOutput, DetectorError> {
    let ws = &resolved.workspace;
    let fp_index = &ctx.fingerprint_index;
    let tables = table_by_id_preferring_real(&ws.tables);

    let mut findings: Vec<Finding> = Vec::new();
    let mut candidates = 0usize;
    let mut skipped_parse_incomplete = 0u64;
    let mut skipped_temp = 0u64;
    let mut skipped_repositions = 0u64;
    let mut lowered = 0u64;

    for routine in &ws.routines {
        if resolved.routine_role(routine) != Role::Primary || !routine.body_available {
            continue;
        }
        if routine.parse_incomplete {
            skipped_parse_incomplete += 1;
            continue;
        }
        for (ff_id, lp) in pairs_of(routine) {
            let Some(op) = routine.record_operations.iter().find(|o| o.id == ff_id) else {
                continue;
            };
            candidates += 1;
            if is_known_temp(op, routine) {
                skipped_temp += 1;
                continue;
            }
            if loop_repositions(
                routine,
                lp,
                &op.record_variable_name,
                &resolved.calls.platform_sites,
            ) {
                skipped_repositions += 1;
                continue;
            }
            let table = op
                .table_id
                .as_deref()
                .and_then(|t| tables.get(t))
                .map_or(op.record_variable_name.as_str(), |t| t.name.as_str());
            let anchor = anchor_of(&op.source_anchor, routine);
            let mut finding = Finding {
                id: format!("d69/{}/{}", routine.id, op.id),
                root_cause_key: format!("d69/{}/{}", routine.id, op.id),
                detector: DETECTOR.to_string(),
                title: "FindFirst before a Next() loop".into(),
                root_cause: format!(
                    "{} starts a Next() loop over {table} with FindFirst: FindSet fetches the \
                     rows in one go.",
                    routine.name
                ),
                severity: "low".to_string(),
                confidence: to_confidence(&[], "likely"),
                primary_location: anchor.clone(),
                evidence_path: vec![
                    EvidenceStep {
                        routine_id: routine.id.clone(),
                        operation_id: Some(op.id.clone()),
                        callsite_id: None,
                        loop_id: None,
                        source_anchor: anchor,
                        note: format!("{}.FindFirst() starts the loop", op.record_variable_name),
                    },
                    EvidenceStep {
                        routine_id: routine.id.clone(),
                        operation_id: None,
                        callsite_id: None,
                        loop_id: Some(lp.id.clone()),
                        source_anchor: anchor_of(&lp.source_anchor, routine),
                        note: format!("loop advanced by {}.Next()", op.record_variable_name),
                    },
                ],
                additional_paths: None,
                affected_objects: id_list(vec![routine.object_id.clone()]),
                affected_tables: id_list(op.table_id.iter().cloned().collect::<Vec<_>>()),
                fix_options: vec![FixOption {
                    description: "Use FindSet".into(),
                    safety: "high".into(),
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
            lowered += u64::from(lower_if_expected_temporary(
                &mut finding,
                [op],
                routine,
                ctx,
                "If a caller passes a real one, the advice applies.",
            ));
            finding.fingerprint = Some(fp_index.fingerprint_of(&finding));
            findings.push(finding);
        }
    }

    findings.sort_by(|a, b| a.id.cmp(&b.id));
    let emitted = findings.len();
    let mut stats = DetectorStats::new(DETECTOR, candidates, emitted);
    stats.add_skip("parseIncomplete", skipped_parse_incomplete);
    stats.add_skip("tempRecord", skipped_temp);
    stats.add_skip("loopRepositions", skipped_repositions);
    // Not skips: emitted, at `info` (d1's `downgradedSetupSingleton` precedent).
    stats.add_skip("expectedTemporaryToInfo", lowered);
    Ok(DetectorOutput::no_diag(findings, stats))
}

#[cfg(test)]
mod tests {
    use crate::program::model::program_calls::assemble_and_resolve_inline_program_default;
    use crate::program::model::workspace::Model;

    fn model(source: &str) -> Model {
        assemble_and_resolve_inline_program_default(
            &[("src/T.al".to_string(), source.to_string())],
            "11111111-0000-0000-0000-000000000858",
        )
    }

    /// The loop routine's `exhausting_advance` (record, the advance's op name) and d69's pairs.
    fn walk(m: &Model) -> (Vec<Option<(String, String)>>, usize) {
        let r = m.workspace.routines.iter().find(|r| r.name == "WalkRec");
        let r = r.expect("WalkRec");
        let op = |id: &str| {
            let o = r.record_operations.iter().find(|o| o.id == id);
            o.map_or("not an operation", |o| o.op.as_str()).to_string()
        };
        let advances = r.loops.iter().map(|l| {
            let (var, id) = l.exhausting_advance.as_ref()?;
            Some((var.clone(), op(id)))
        });
        (advances.collect(), super::pairs_of(r).len())
    }

    const LOOP: &str = "    procedure WalkRec()\n    begin\n        if {q}FindFirst() then\n            repeat\n            until {q}Next() = 0;\n    end;\n";

    fn table(q: &str, own: &str) -> String {
        format!(
            "table 50900 \"E T\"\n{{\n    fields {{ field(1; \"No.\"; Code[20]) {{ }} }}\n{}{own}}}\n",
            LOOP.replace("{q}", q)
        )
    }

    /// ENG-858: a table method's bare `FindFirst()` / `Next()` is the loop on its own `Rec`, as
    /// `Rec.FindFirst()` / `Rec.Next()` is.
    #[test]
    fn a_bare_next_on_the_tables_own_rec_exhausts_the_loop() {
        let want = (vec![Some(("rec".to_string(), "Next".to_string()))], 1);
        assert_eq!(walk(&model(&table("Rec.", ""))), want, "the Rec. spelling");
        assert_eq!(walk(&model(&table("", ""))), want, "the bare spelling");
    }

    /// The walk's binding decides what a bare call is: another record method is no advance, and a
    /// `with` frame's record is the one advanced.
    #[test]
    fn a_bare_advance_is_the_recorded_next_of_its_record() {
        let count = table("", "").replace("until Next() = 0", "until Count() = 0");
        assert_eq!(walk(&model(&count)), (vec![None], 0), "Count");
        let with = format!(
            "{}codeunit 50901 \"E C\"\n{{\n    procedure WalkRec()\n    var\n        R: Record \"E T\";\n    begin\n        with R do\n            if FindFirst() then\n                repeat\n                until Next() = 0;\n    end;\n}}\n",
            "table 50900 \"E T\"\n{\n    fields { field(1; \"No.\"; Code[20]) { } }\n}\n"
        );
        let want = (vec![Some(("r".to_string(), "Next".to_string()))], 1);
        assert_eq!(walk(&model(&with)), want, "with R do");
    }

    /// Every spelling the walk binds to a record's `Next` gives the name the readers compare with
    /// the op's record name; a record that is not a plain variable is no advance.
    #[test]
    fn every_spelling_of_the_advance_names_the_ops_record() {
        let advance = |var: &str| (vec![Some((var.to_string(), "Next".to_string()))], 1);
        let parenless = table("", "")
            .replace("FindFirst()", "FindFirst")
            .replace("Next()", "Next");
        assert_eq!(walk(&model(&parenless)), advance("rec"), "no parentheses");
        let codeunit = |decl: &str, find: &str, next: &str| {
            format!(
                "table 50900 \"E T\"\n{{\n    fields {{ field(1; \"No.\"; Code[20]) {{ }} }}\n}}\ncodeunit 50901 \"E C\"\n{{\n    procedure WalkRec()\n    var\n        {decl}\n    begin\n        if {find}.FindFirst() then\n            repeat\n            until {next}.Next() = 0;\n    end;\n}}\n"
            )
        };
        let quoted = codeunit("\"My Rec\": Record \"E T\";", "\"My Rec\"", "\"My Rec\"");
        assert_eq!(
            walk(&model(&quoted)),
            advance("\"my rec\""),
            "a quoted name"
        );
        let array = codeunit("Recs: array[2] of Record \"E T\";", "Recs[1]", "Recs[1]");
        assert_eq!(walk(&model(&array)).0, vec![None], "an array element");
        let done = table("", "")
            .replace(
                "    procedure WalkRec()\n",
                "    procedure WalkRec()\n    var\n        Done: Boolean;\n",
            )
            .replace(
                "            until Next() = 0;",
                "                Done := Next() = 0;\n            until Done;",
            );
        assert_eq!(walk(&model(&done)).0, advance("rec").0, "until Done");
    }

    /// d69's findings on `source`.
    fn d69(source: &str) -> usize {
        let m = model(source);
        let one: Vec<_> = crate::engine::l5::detectors::registered_detectors()
            .into_iter()
            .filter(|d| d.name == super::DETECTOR)
            .collect();
        assert_eq!(one.len(), 1);
        crate::engine::l5::registry::run_detectors(&m, &one)
            .findings
            .len()
    }

    /// ENG-858 (Opus r1): in a bare loop the body's calls are bare too. One that may move, filter
    /// or re-key the loop's record ends the finding, as its `R.` spelling does.
    #[test]
    fn a_bare_call_that_may_move_the_record_ends_the_finding() {
        let narrow =
            "    procedure NarrowToMine()\n    begin\n        SetRange(\"No.\", 'A');\n    end;\n";
        let in_loop = |q: &str, call: &str| {
            table(q, narrow).replace(
                "            until",
                &format!("                {call}\n            until"),
            )
        };
        for (q, call, want) in [
            ("", "", 1),
            ("", "SetRecFilter();", 0),
            ("", "NarrowToMine();", 0),
            ("Rec.", "NarrowToMine();", 0),
            ("", "Message('x');", 1),
        ] {
            assert_eq!(d69(&in_loop(q, call)), want, "{q:?} {call:?}");
        }
        let with = |call: &str| {
            format!(
                "table 50900 \"E T\"\n{{\n    fields {{ field(1; \"No.\"; Code[20]) {{ }} }}\n}}\ncodeunit 50901 \"E C\"\n{{\n    procedure WalkRec()\n    var\n        R: Record \"E T\";\n    begin\n        with R do\n            if FindFirst() then\n                repeat\n                    {call}\n                until Next() = 0;\n    end;\n\n    procedure Helper()\n    begin\n    end;\n}}\n"
            )
        };
        assert_eq!(d69(&with("SetRecFilter();")), 0, "with: a record method");
        assert_eq!(
            d69(&with("Helper();")),
            1,
            "with: a procedure that can't reach R"
        );
    }

    /// The walk's binding decides what a bare `Next()` is: a procedure of that name is no record
    /// `Next`, so the loop is not shown to visit the whole set.
    #[test]
    fn a_procedure_named_next_is_no_advance() {
        let own = "    procedure Next(): Integer\n    begin\n        exit(0);\n    end;\n";
        assert_eq!(
            walk(&model(&table("", own))),
            (vec![None], 0),
            "the table's own"
        );
        let codeunit = format!(
            "codeunit 50901 \"E C\"\n{{\n{}{own}}}\n",
            LOOP.replace("{q}FindFirst()", "true").replace("{q}", "")
        );
        assert_eq!(walk(&model(&codeunit)), (vec![None], 0), "a codeunit's");
    }
}
