//! ENG-1365: the routines that pass a rule although alsem didn't see everything they run. They showed
//! nothing that the rule forbids; what alsem didn't see may still do it.

use std::collections::{BTreeMap, BTreeSet};

use crate::engine::gate::ordered_json::Jv;
use crate::engine::l4::capability_cone::{CoverageRecord, direct_coverage_gap};
use crate::engine::l4::combined_graph as graph;
use crate::program::model::workspace::{ModelRoutine, NamesVary};

/// How many routines are named, and how many reasons the text has.
const MAX_NAMED: usize = 100;
const MAX_REASONS_IN_TEXT: usize = 3;
/// The reason of a routine whose record has none.
const NO_REASON: &str = "not-known";

#[derive(Debug, Clone, Default)]
pub struct NotFullySeen {
    pub routines: usize,
    /// The app needs other apps, and the run left them out (`--single-app`).
    pub single_app: bool,
    /// For one of them, what it calls counted too, and not only its own body.
    asks_about_calls: bool,
    /// The rule has `requires`, and such a rule can't ask for a full view.
    pin: bool,
    /// How many routines have each reason; one routine can have several.
    reasons: BTreeMap<String, usize>,
    /// The same in the text's words, a routine once under each: two reasons can have the same words.
    worded: BTreeMap<String, usize>,
    /// The first routines, in the order they were checked.
    first: Vec<String>,
}

impl NotFullySeen {
    pub fn new(pin: bool) -> Self {
        Self {
            pin,
            ..Default::default()
        }
    }

    /// Counts a routine that passed. `own_body_only`: the rule asks for nothing that the routine calls.
    pub fn passed(
        &mut self,
        routine: &ModelRoutine,
        coverage: Option<&CoverageRecord>,
        own_body_only: bool,
        name: impl FnOnce() -> String,
    ) {
        let reasons: Vec<&str> = if own_body_only {
            let gaps = own_body_gaps(routine);
            if gaps.is_empty() {
                return;
            }
            gaps
        } else {
            if coverage.is_some_and(|c| c.inherited_status.as_str() == "complete") {
                return;
            }
            let all = coverage.into_iter().flat_map(|c| &c.reasons);
            all.map(|r| r.as_str()).collect()
        };
        self.routines += 1;
        self.asks_about_calls |= !own_body_only;
        if self.first.len() < MAX_NAMED {
            self.first.push(name());
        }
        let reasons = if reasons.is_empty() {
            vec![NO_REASON]
        } else {
            reasons
        };
        // A run that isn't followed has a second reason, which says more.
        let says_more = |r: &&str| ["dynamic-dispatch", "unresolved-call"].contains(r);
        let run_is_told = reasons.iter().any(says_more);
        let words: BTreeSet<&str> = (reasons.iter())
            .filter(|&&r| !(run_is_told && r == "object-run-unresolved"))
            .map(|r| in_words(r))
            .collect();
        count(&mut self.worded, words);
        count(&mut self.reasons, reasons);
    }

    /// The line under the rule; `None` when every routine that passed was fully seen.
    pub fn note(&self, passed: usize) -> Option<String> {
        if self.routines == 0 {
            return None;
        }
        let rows = by_count(&self.worded);
        let mut why: Vec<String> = (rows.iter().take(MAX_REASONS_IN_TEXT))
            .map(|&(words, n)| format!("{words} ({n})"))
            .collect();
        if rows.len() > MAX_REASONS_IN_TEXT {
            let more = rows.len() - MAX_REASONS_IN_TEXT;
            why.push(format!(
                "{more} more reason{}",
                if more == 1 { "" } else { "s" }
            ));
        }
        let alone = if self.single_app && self.asks_about_calls {
            " With --single-app, calls into other apps are not followed."
        } else {
            ""
        };
        let strict = if self.pin {
            ""
        } else {
            " With `requireCoverage: complete` they don't pass."
        };
        Some(format!(
            "For {} of {passed} passed procedures, alsem didn't see everything they run: {}.{alone}{strict}",
            self.routines,
            why.join(", "),
        ))
    }

    /// The field's value; `None` when every routine that passed was fully seen.
    pub fn to_jv(&self) -> Option<Jv> {
        if self.routines == 0 {
            return None;
        }
        let reasons = (by_count(&self.reasons).into_iter())
            .map(|(r, n)| {
                Jv::Obj(vec![
                    ("reason".to_string(), Jv::s(r)),
                    ("routines".to_string(), Jv::Num(n as i64)),
                ])
            })
            .collect();
        let mut pairs = vec![
            ("routines".to_string(), Jv::Num(self.routines as i64)),
            ("reasons".to_string(), Jv::Arr(reasons)),
            (
                "first".to_string(),
                Jv::Arr(self.first.iter().map(|n| Jv::s(n)).collect()),
            ),
        ];
        if self.routines > self.first.len() {
            let left_out = self.routines - self.first.len();
            pairs.push(("routinesNotListed".to_string(), Jv::Num(left_out as i64)));
        }
        Some(Jv::Obj(pairs))
    }
}

fn count<'r>(into: &mut BTreeMap<String, usize>, names: impl IntoIterator<Item = &'r str>) {
    for name in names {
        *into.entry(name.to_string()).or_default() += 1;
    }
}

/// What alsem doesn't know of the routine's own body.
fn own_body_gaps(routine: &ModelRoutine) -> Vec<&'static str> {
    let varies = |is: bool, reason| is.then_some(reason);
    let calls = &routine.call_sites;
    (direct_coverage_gap(routine).into_iter())
        .chain(varies(
            routine.varying_line.is_some(),
            graph::STATEMENT_VARIES_BY_BUILD,
        ))
        .chain(varies(
            calls.iter().any(|c| !c.varying_names().is_empty()),
            graph::CALL_VARIES_BY_BUILD,
        ))
        .chain(routine.names_vary.map(NamesVary::kind))
        .collect()
}

/// The most frequent first.
fn by_count(counts: &BTreeMap<String, usize>) -> Vec<(&str, usize)> {
    let mut rows: Vec<(&str, usize)> = counts.iter().map(|(r, n)| (r.as_str(), *n)).collect();
    rows.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
    rows
}

/// A coverage reason in plain words; one without words stays as it is.
fn in_words(reason: &str) -> &str {
    if let Some(varies) = NamesVary::of_reason(reason) {
        return varies.text();
    }
    match reason {
        "external-target" => "a call into an app that isn't read",
        "opaque-dependency" => "a procedure without source",
        "interface-open-world" => "an interface that other code may implement",
        "dynamic-dispatch" => "an object that is only known at run time",
        "object-run-unresolved" => "a run of an object that alsem can't follow",
        "ambiguous-overload" => "a call that fits several overloads",
        "member-not-found" => "a procedure that its object doesn't have",
        "unresolved-call" => "a call that alsem can't follow",
        "parse-incomplete" | graph::SOURCE_LOST => "code lost to a parse error",
        graph::UNREADABLE_SUBSCRIBER => "an event subscriber that alsem can't read",
        graph::RECORD_TABLE_UNRESOLVED => "a record operation whose table or triggers aren't known",
        graph::PAGE_SAVE_UNDECIDED => "a page that may save its row",
        graph::BINDING_UNDECIDED | graph::METHOD_MAYBE_NOT_FOLLOWED => {
            "a call that may be the platform's or a procedure's"
        }
        graph::CALL_VARIES_BY_BUILD => "a call that varies by build",
        graph::STATEMENT_VARIES_BY_BUILD => "a statement that varies by build",
        graph::EXPRESSION_NOT_FOLLOWED => "an object whose expressions alsem doesn't follow",
        NO_REASON => "nothing is known about it",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A routine without a coverage record, or with one that gives no reason, is counted too.
    #[test]
    fn a_gap_without_a_reason_is_counted() {
        let code = "codeunit 50910 \"Peat Work\" { procedure Dig() begin end; }";
        let m = crate::program::model::program_calls::assemble_and_resolve_inline_program_default(
            &[("Peat.al".to_string(), code.to_string())],
            "70470470-0000-4000-8000-000000001366",
        );
        let record = CoverageRecord {
            subject: String::new(),
            direct_status: "partial".into(),
            inherited_status: "partial".into(),
            reasons: Vec::new(),
            unknown_targets: Vec::new(),
        };
        let mut seen = NotFullySeen::default();
        for coverage in [None, Some(&record)] {
            seen.passed(&m.workspace.routines[0], coverage, false, String::new);
        }
        let want = BTreeMap::from([(NO_REASON.to_string(), 2)]);
        assert_eq!((seen.routines, seen.reasons), (2, want));
    }

    /// The text has the three most frequent reasons and says how many more there are; the JSON has them all.
    #[test]
    fn reasons_that_are_left_out_are_counted() {
        let rows = [
            ("parse-incomplete", 4),
            ("member-not-found", 3),
            ("unresolved-call", 2),
        ];
        let more = [("ambiguous-overload", 1), ("opaque-dependency", 1)];
        for (rows, end) in [
            (rows.to_vec(), "a call that alsem can't follow (2). With"),
            (
                [&rows[..], &more].concat(),
                "a call that alsem can't follow (2), 2 more reasons. With",
            ),
        ] {
            let mut seen = NotFullySeen {
                routines: 4,
                ..Default::default()
            };
            for &(reason, n) in &rows {
                seen.reasons.insert(reason.to_string(), n);
                seen.worded.insert(in_words(reason).to_string(), n);
            }
            let text = seen.note(9).unwrap();
            assert!(
                text.starts_with("For 4 of 9 passed procedures, alsem"),
                "{text}"
            );
            assert!(text.contains(end), "{text}");
            let Some(Jv::Obj(json)) = seen.to_jv() else {
                panic!()
            };
            let Jv::Arr(all) = &json[1].1 else { panic!() };
            assert_eq!(all.len(), rows.len());
        }
    }
}
