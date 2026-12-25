//! ENG-345: what a `no` to `throws-error` did not check. The kinds of [`ALWAYS`] hold for every
//! `no`; the calls of [`NotCheckedCalls`] are the ones on this answer's own walk that may raise
//! an error by a value or a state nothing follows.

use crate::engine::l5::literal_reach::{LiteralReach, LiveTree};
use crate::program::body::features::{CallRaises, NotChecked};
use crate::program::model::call_raises::{call_text, filter_text_is_data};

/// Errors of the language and the platform no answer looks for.
const ALWAYS: [&str; 6] = [
    "arithmetic",
    "text length",
    "array index",
    "date and text functions",
    "filter texts",
    "rights and locks",
];

/// The most places a JSON row lists; the rest is a count.
const LISTED: usize = 20;

/// The calls a `no` names, by why, then file and line, each place once; and whether the walk hit
/// its limit, so there are none because nobody knows them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NotCheckedCalls(Vec<(NotChecked, String, u32, String)>, bool);

fn words(why: NotChecked) -> &'static str {
    match why {
        NotChecked::FilterText => "filter text from data",
        NotChecked::RangeValue => "range value for a field known only at run time",
        NotChecked::Sequence => "number sequence no code of the app creates by that name",
        NotChecked::NotMeasured => "method never measured for errors",
    }
}

fn key(why: NotChecked) -> &'static str {
    match why {
        NotChecked::FilterText => "filter-text",
        NotChecked::RangeValue => "range-value",
        NotChecked::Sequence => "number-sequence",
        NotChecked::NotMeasured => "not-measured",
    }
}

impl NotCheckedCalls {
    /// The calls `walk` runs, the answer's own; `None`: its search hit the limit.
    pub(crate) fn of<'a>(walk: Option<(&LiteralReach<'a>, &LiveTree<'a>)>) -> Self {
        let Some((reach, live)) = walk else {
            return Self(Vec::new(), true);
        };
        let mut out = Vec::new();
        for r in reach.live_routines(live) {
            let runs = |site: &str| reach.tree_runs(live, &r.stable_routine_id, site);
            for op in r.record_operations.iter().filter(|o| o.op == "SetFilter") {
                let args = op.field_argument_infos.as_deref().unwrap_or_default();
                if filter_text_is_data(r, args, 1, || false) && runs(&op.id) {
                    let at = &op.source_anchor;
                    out.push((
                        NotChecked::FilterText,
                        at.source_unit_id.to_string(),
                        at.start_line,
                        op.evidence_text(),
                    ));
                }
            }
            for s in &r.call_sites {
                if let Some(CallRaises::NotChecked(why)) =
                    s.rare.as_ref().and_then(|x| x.raises.as_ref())
                    && runs(&s.id)
                {
                    let at = &s.source_anchor;
                    out.push((
                        *why,
                        at.source_unit_id.to_string(),
                        at.start_line,
                        call_text(s),
                    ));
                }
            }
        }
        // The workspace's own first: `ws:` sorts after every `dep:`.
        out.sort_by(|a, b| {
            let own = |x: &(NotChecked, String, u32, String)| !x.1.starts_with("ws:");
            (a.0, own(a), &a.1, a.2, &a.3).cmp(&(b.0, own(b), &b.1, b.2, &b.3))
        });
        out.dedup();
        Self(out, false)
    }

    fn by_why(&self) -> impl Iterator<Item = &[(NotChecked, String, u32, String)]> {
        self.0.chunk_by(|a, b| a.0 == b.0)
    }

    /// The human `limits:` parts.
    pub(crate) fn limits(&self) -> Vec<String> {
        let mut out = vec![format!("not checked: {}", ALWAYS.join(", "))];
        out.extend(self.by_why().map(|rows| {
            let (why, file, line, call) = &rows[0];
            let more = match rows.len() - 1 {
                0 => String::new(),
                n => format!(" and {n} more"),
            };
            format!("{}: {call} at {file}:{}{more}", words(*why), line + 1)
        }));
        if self.1 {
            out.push("calls not checked are not listed: the search hit its limit".to_string());
        }
        out
    }

    /// `payload.result.notChecked`.
    pub(crate) fn json(&self) -> serde_json::Value {
        let calls: Vec<_> = self
            .by_why()
            .map(|rows| {
                let places: Vec<_> = rows
                    .iter()
                    .take(LISTED)
                    .map(|(_, file, line, call)| {
                        serde_json::json!({"call": call, "file": file, "line": line + 1})
                    })
                    .collect();
                let mut row = serde_json::json!({
                    "count": rows.len(),
                    "places": places,
                    "reason": key(rows[0].0),
                });
                if rows.len() > LISTED {
                    row["placesNotListed"] = (rows.len() - LISTED).into();
                }
                row
            })
            .collect();
        let mut out = serde_json::json!({"always": ALWAYS, "calls": calls});
        if self.1 {
            out["callsNotListed"] = "search-limit".into();
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No list because the walk hit its limit never reads as "there are none".
    #[test]
    fn a_walk_past_its_limit_says_so() {
        let cut = NotCheckedCalls::of(None);
        assert_eq!(cut.json()["callsNotListed"], "search-limit");
        assert_eq!(cut.limits().len(), 2);
        let none = NotCheckedCalls::default();
        assert!(none.json().get("callsNotListed").is_none());
        assert_eq!(none.limits().len(), 1);
    }
}
