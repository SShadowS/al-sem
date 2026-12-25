//! ENG-1024: one d1 finding per loop.
//!
//! d1 finds operations, and chooses for each the loop that stands for it (the winner of
//! `assemble_cohort_findings`). [`one_per_loop`] makes one finding of the operations of a loop, placed on
//! the loop. Its severity, title, text and evidence are those of the worst operation; the text then lists
//! the lines in the loop that lead to the database, and names the loops that have no finding because
//! this one took their operations.
//!
//! The id and the fingerprint name the routine and the loop, nothing in it: no line, call, operation or
//! table. A worse loop, or an equal one that sorts first, takes an operation with it.
//!
//! d1 keeps one path per loop and operation, so of two calls in a loop that reach the same operation
//! only one lists it.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::Arc;

use crate::engine::gate::baseline::SinceAccepted;
use crate::engine::l5::d1_cohort::{LoopSetId, LoopSetRegistry};
use crate::engine::l5::d1_witness::WitnessSummary;
use crate::engine::l5::detectors::d1::TempVerdict;
use crate::engine::l5::finding::{
    D1CohortIndex, D1LoopFinding, D1Operation, EvidenceStep, Finding, LoopCatalogEntry,
    LooseSubject, SourceAnchor,
};
use crate::engine::l5::fingerprint::FingerprintIndex;
use crate::engine::l5::op_classification::is_db_write;
use crate::engine::l5::path_merge::{conf_rank, sev_rank};

/// How many entries, and how many other loops, the text names. The JSON has them all.
const SHOWN: usize = 5;

impl D1Operation {
    /// `finding` is d1's finding of the one operation.
    fn new(finding: Finding, primary: &HashSet<&str>) -> Self {
        let mut o = D1Operation {
            finding,
            severity: String::new(),
            on_call: false,
        };
        o.on_call = primary.contains(o.in_loop().routine_id.as_str())
            && !primary.contains(o.finding.primary_location.enclosing_routine_id.as_str());
        o.severity = counted_severity(&o).to_string();
        o
    }

    /// The path from the loop to the operation.
    pub fn witness(&self) -> &WitnessSummary {
        &self.finding.cohort_contexts.as_ref().expect("d1's")[0].witness
    }

    /// `TempVerdict::label`.
    pub fn verdict(&self) -> &str {
        &self.finding.cohort_contexts.as_ref().expect("d1's")[0].verdict
    }

    /// `severity`, as a report prints it.
    pub fn shown_severity(&self) -> &str {
        crate::engine::l5::detectors::shown_severity(&self.finding.detector, &self.severity)
    }

    /// `<operation> on <table>`.
    pub fn note(&self) -> &str {
        &self.witness().terminal_step.note
    }

    /// The step in the loop's own code that leads to the operation: a call, or the operation itself.
    pub fn in_loop(&self) -> &EvidenceStep {
        let w = self.witness();
        let call = w.first_steps.iter().find(|s| s.callsite_id.is_some());
        call.unwrap_or(&w.terminal_step)
    }

    /// The loops that reach the operation, each with the verdict it reaches it with; first the one its
    /// finding stands on.
    fn loops<'a>(
        &'a self,
        index: &'a D1CohortIndex,
    ) -> impl Iterator<Item = (&'a str, &'a LoopCatalogEntry)> {
        let contexts = self.finding.cohort_contexts.iter().flatten();
        contexts.flat_map(|c| {
            let loops = index.registry.iter(c.loop_set);
            loops.map(|g| (c.verdict.as_str(), &index.catalog[g as usize]))
        })
    }

    /// Where an `al-sem-ignore` comment silences the operation: where its finding stood before a loop
    /// had one finding.
    fn comment_site(&self) -> &SourceAnchor {
        if self.on_call {
            &self.in_loop().source_anchor
        } else {
            &self.finding.primary_location
        }
    }
}

/// The severity one operation gives the finding of its loop. ENG-398: for an operation in a dependency
/// that a workspace loop reaches, one level lower when it is not decided whether the record is
/// temporary, and never `critical` at confidence `possible`.
fn counted_severity(o: &D1Operation) -> &str {
    let uncertain = o.verdict() == TempVerdict::Uncertain.label();
    match o.finding.severity.as_str() {
        own if !o.on_call => own,
        "critical" if uncertain => "high",
        "high" if uncertain => "medium",
        "medium" if uncertain => "low",
        "low" if uncertain => "info",
        "critical" if o.finding.confidence.level == "possible" => "high",
        own => own,
    }
}

/// The findings of the loops, by id, from d1's finding of each operation, with what each stands for.
/// The operations are the worst first: by the severity they count with, then the one d1 is surer of, then
/// the one whose own severity is higher, then the shorter path. A loop without a finding is named once,
/// by the finding that took most of its operations (of two, the first id).
pub(crate) fn one_per_loop(
    findings: Vec<Finding>,
    primary: &HashSet<&str>,
    catalog: &[LoopCatalogEntry],
    registry: &LoopSetRegistry,
    fp_index: &FingerprintIndex,
) -> (Vec<Finding>, BTreeMap<String, D1LoopFinding>) {
    let mut by_loop: BTreeMap<u32, Vec<D1Operation>> = BTreeMap::new();
    for f in findings {
        // The winner class comes first, and it shows its first loop.
        let first = f.cohort_contexts.iter().flatten().next();
        let standing = first.and_then(|c| registry.iter(c.loop_set).next());
        by_loop
            .entry(standing.expect("a loop reaches every d1 operation"))
            .or_default()
            .push(D1Operation::new(f, primary));
    }
    let has_finding: HashSet<u32> = by_loop.keys().copied().collect();
    let mut loops: BTreeMap<String, D1LoopFinding> = BTreeMap::new();
    for (g, mut operations) in by_loop {
        operations.sort_by(|a, b| {
            let (fa, fb) = (&a.finding, &b.finding);
            sev_rank(&b.severity)
                .cmp(&sev_rank(&a.severity))
                .then_with(|| conf_rank(&fb.confidence.level).cmp(&conf_rank(&fa.confidence.level)))
                .then_with(|| sev_rank(&fb.severity).cmp(&sev_rank(&fa.severity)))
                .then_with(|| a.witness().total_hops.cmp(&b.witness().total_hops))
                .then_with(|| line(a).cmp(&line(b)))
                .then_with(|| fa.id.cmp(&fb.id))
        });
        let entry = &catalog[g as usize];
        let (key, loose_key) = fp_index
            .loop_key(&entry.loop_routine_id, &entry.loop_id)
            .expect("the model holds the loop");
        let id = format!("d1/{}/{key}", entry.loop_routine_id);
        let shown = D1LoopFinding {
            anchor: entry.anchor.clone(),
            loose_key,
            operations,
            silenced: 0,
            other_loops: Vec::new(),
        };
        assert!(loops.insert(id, shown).is_none(), "one key per loop");
    }
    // Per loop without a finding: how many of its operations the finding with the most of them took.
    let mut most: Vec<(u64, usize)> = vec![(0, 0); catalog.len()];
    for (at, l) in loops.values().enumerate() {
        let mut sets: HashMap<LoopSetId, u64> = HashMap::new();
        for c in l
            .operations
            .iter()
            .flat_map(|o| o.finding.cohort_contexts.iter().flatten())
        {
            *sets.entry(c.loop_set).or_default() += 1;
        }
        let mut taken: BTreeMap<u32, u64> = BTreeMap::new();
        for (set, n) in sets {
            for g in registry.iter(set).filter(|g| !has_finding.contains(g)) {
                *taken.entry(g).or_default() += n;
            }
        }
        for (g, n) in taken {
            if n > most[g as usize].0 {
                most[g as usize] = (n, at);
            }
        }
    }
    let mut names: Vec<Vec<SourceAnchor>> = vec![Vec::new(); loops.len()];
    for (entry, (n, at)) in catalog.iter().zip(most) {
        if n > 0 {
            names[at].push(entry.anchor.clone());
        }
    }
    for (l, names) in loops.values_mut().zip(names) {
        l.other_loops = names;
    }
    let findings = loops.iter().map(|(id, l)| l.finding(id)).collect();
    (findings, loops)
}

fn line(o: &D1Operation) -> u32 {
    o.in_loop().source_anchor.start_line + 1
}

impl D1LoopFinding {
    /// The loop's finding, without its fingerprint, which only the id decides.
    fn finding(&self, id: &str) -> Finding {
        let mut f = self.operations[0].finding.clone();
        let all = || self.operations.iter().map(|o| &o.finding);
        let objects: BTreeSet<&Arc<str>> = all().flat_map(|f| &f.affected_objects).collect();
        let tables: BTreeSet<&Arc<str>> = all().flat_map(|f| &f.affected_tables).collect();
        f.affected_objects = objects.into_iter().cloned().collect();
        // The worst operation's table first: `--group-by table` groups by the first.
        let (worst, rest): (Vec<_>, Vec<_>) = tables
            .into_iter()
            .cloned()
            .partition(|t| f.affected_tables.contains(t));
        f.affected_tables = worst.into_iter().chain(rest).collect();
        f.id = id.to_string();
        f.root_cause_key = id.to_string();
        // The same loop in another routine of the object.
        f.loose_subject = Some(LooseSubject {
            object_id: None,
            key: format!("d1/{}", self.loose_key),
            own_table: false,
        });
        f.severity = self.operations[0].severity.clone();
        f.primary_location = self.anchor.clone();
        self.list(&mut f.root_cause);
        f
    }

    /// Adds one line of text per entry (a line in the loop and a table it reaches), the worst first, and
    /// what is left out. Every line in the loop shows its worst table before one shows its second.
    fn list(&self, text: &mut String) {
        let mut entries: Vec<Entry> = Vec::new();
        let mut at: HashMap<(u32, &str), usize> = HashMap::new();
        for o in &self.operations {
            let (kind, table) = o.note().split_once(" on ").unwrap_or((o.note(), ""));
            let i = *at.entry((line(o), table)).or_insert_with(|| {
                entries.push(Entry {
                    line: line(o),
                    first: o,
                    table,
                    kinds: BTreeMap::new(),
                    temporary: BTreeMap::new(),
                });
                entries.len() - 1
            });
            let kinds = if o.verdict() == TempVerdict::Temporary.label() {
                &mut entries[i].temporary
            } else {
                // One on a temporary record can come before it, both at `info`: name the call to this one.
                if entries[i].kinds.is_empty() {
                    entries[i].first = o;
                }
                &mut entries[i].kinds
            };
            *kinds.entry(kind).or_default() += 1;
        }
        let mut lines: HashSet<u32> = HashSet::new();
        let (first, rest): (Vec<usize>, Vec<usize>) =
            (0..entries.len()).partition(|&i| lines.insert(entries[i].line));
        let mut shown: Vec<usize> = first.iter().copied().chain(rest).take(SHOWN).collect();
        shown.sort_unstable();
        for &i in &shown {
            entries[i].write(text);
        }
        let more_lines = first.len().saturating_sub(SHOWN);
        let shown_lines: HashSet<u32> = shown.iter().map(|&i| entries[i].line).collect();
        let behind = entries.iter().filter(|e| shown_lines.contains(&e.line));
        let more_tables = behind.count() - shown.len();
        let s = |n: usize| if n == 1 { "" } else { "s" };
        if more_tables > 0 {
            let these = if shown_lines.len() == 1 {
                "the same line"
            } else {
                "these lines"
            };
            let _ = write!(
                text,
                "\n{more_tables} more table{} behind {these}",
                s(more_tables)
            );
        }
        if more_lines > 0 {
            let _ = write!(
                text,
                "\n{more_lines} more line{} in the loop with database operations",
                s(more_lines)
            );
        }
        if self.silenced > 0 {
            let _ = write!(
                text,
                "\n{} more operation{} silenced by al-sem-ignore comments",
                self.silenced,
                s(self.silenced)
            );
        }
        if !self.other_loops.is_empty() {
            text.push_str("\nAlso reached from loops without a finding of their own: ");
            for (i, a) in self.other_loops.iter().take(SHOWN).enumerate() {
                let sep = if i > 0 { ", " } else { "" };
                let _ = write!(text, "{sep}{}:{}", a.source_unit_id, a.start_line + 1);
            }
            if let Some(n @ 1..) = self.other_loops.len().checked_sub(SHOWN) {
                let _ = write!(text, " and {n} more");
            }
        }
    }
}

impl D1LoopFinding {
    /// Before `cap_severity`, as each operation's is.
    pub(crate) fn own_severity(&self) -> &str {
        &self.operations[0].severity
    }
}

/// ENG-963: a finding of the baseline that is more than what was accepted.
pub(crate) struct Changed {
    /// The finding, with a line that says so.
    pub finding: Finding,
    new_operations: Vec<String>,
    maybe_renamed: bool,
    worse_operations: Vec<String>,
    ranks_higher: bool,
}

impl Changed {
    /// `operations`: those `since` counts, of a d1 finding.
    pub(crate) fn of(finding: &Finding, operations: &[D1Operation], since: &SinceAccepted) -> Self {
        let mut finding = finding.clone();
        let mut why: Vec<String> = Vec::new();
        let named = |at: &[usize]| {
            let named = at.iter().take(SHOWN).map(|&i| &operations[i]);
            let named: Vec<String> = named
                .map(|o| format!("line {} {}", line(o), o.note()))
                .collect();
            let more = match at.len().checked_sub(SHOWN) {
                Some(n @ 1..) => format!(" and {n} more"),
                _ => String::new(),
            };
            format!("({}{more})", named.join(", "))
        };
        let s = |n: usize| if n == 1 { "" } else { "s" };
        if let new @ [_, ..] = &since.new_operations[..] {
            let n = new.len();
            let renamed = if since.maybe_renamed {
                ", which may only have been renumbered or renamed: as many accepted ones are gone"
            } else {
                ""
            };
            why.push(format!("{n} new operation{} {}{renamed}", s(n), named(new)));
        }
        if let worse @ [_, ..] = &since.worse_operations[..] {
            let n = worse.len();
            why.push(format!(
                "{n} operation{} worse than accepted {}",
                s(n),
                named(worse)
            ));
        }
        if since.ranks_higher {
            why.push("ranks higher than when it was accepted".to_string());
        }
        let ids = |at: &[usize]| {
            at.iter()
                .map(|&i| operations[i].finding.id.clone())
                .collect()
        };
        let _ = write!(
            finding.root_cause,
            "\nChanged since the baseline: {}",
            why.join("; ")
        );
        Changed {
            finding,
            new_operations: ids(&since.new_operations),
            maybe_renamed: since.maybe_renamed,
            worse_operations: ids(&since.worse_operations),
            ranks_higher: since.ranks_higher,
        }
    }

    pub(crate) fn to_value(&self) -> serde_json::Value {
        serde_json::json!({
            "newOperations": self.new_operations,
            "maybeRenamed": self.maybe_renamed,
            "worseOperations": self.worse_operations,
            "ranksHigher": self.ranks_higher,
        })
    }
}

struct Entry<'a> {
    line: u32,
    /// The worst; not one on a temporary record while there is another.
    first: &'a D1Operation,
    table: &'a str,
    kinds: BTreeMap<&'a str, usize>,
    /// Those on temporary records: the severity shown is not theirs (ENG-1110).
    temporary: BTreeMap<&'a str, usize>,
}

impl Entry<'_> {
    /// `line 12, calls Post: Item Ledger Entry (Insert 2, Get 1) [critical]`, the writes first; then
    /// `; 3 more on temporary records`, unless all of them are.
    fn write(&self, text: &mut String) {
        let _ = write!(text, "\nline {}", self.line);
        let step = self.first.in_loop();
        if step.callsite_id.is_some() {
            let _ = write!(text, ", {}", step.note);
        }
        let (kinds, more) = if self.kinds.is_empty() {
            (&self.temporary, 0)
        } else {
            (&self.kinds, self.temporary.values().sum())
        };
        let mut kinds: Vec<(&str, usize)> = kinds.iter().map(|(k, n)| (*k, *n)).collect();
        kinds.sort_by_key(|&(k, n)| (!is_db_write(k), std::cmp::Reverse(n)));
        let kinds: Vec<String> = kinds.iter().map(|(k, n)| format!("{k} {n}")).collect();
        let _ = write!(
            text,
            ": {} ({}) [{}]",
            self.table,
            kinds.join(", "),
            self.first.shown_severity()
        );
        if more > 0 {
            let records = if more == 1 {
                "a temporary record"
            } else {
                "temporary records"
            };
            let _ = write!(text, "; {more} more on {records}");
        }
    }
}

/// What the `al-sem-ignore` comments on operations silence.
#[derive(Default)]
pub(crate) struct Silenced<'a> {
    /// The findings that lose every operation, by id.
    pub all: HashSet<String>,
    /// By id: the findings that lose some, made again from what remains.
    pub some: HashMap<String, (Finding, D1LoopFinding)>,
    /// The operations silenced at a call in their loop's own code, where another loop does not pass.
    pub at_call: Vec<&'a D1Operation>,
}

/// `covered` answers whether a comment covers a site.
pub(crate) fn silence<'a>(
    index: &'a D1CohortIndex,
    findings: &[Finding],
    covered: impl Fn(&SourceAnchor) -> bool,
) -> Silenced<'a> {
    let mut out = Silenced::default();
    for f in findings {
        let Some(l) = index.loops.get(&f.id) else {
            continue;
        };
        let (gone, left): (Vec<&D1Operation>, Vec<&D1Operation>) =
            l.operations.iter().partition(|o| covered(o.comment_site()));
        if gone.is_empty() {
            continue;
        }
        out.at_call.extend(gone.iter().filter(|o| o.on_call));
        if left.is_empty() {
            out.all.insert(f.id.clone());
        } else {
            let reach: HashSet<&SourceAnchor> = left
                .iter()
                .flat_map(|o| o.loops(index))
                .map(|(_, l)| &l.anchor)
                .collect();
            let others = l.other_loops.iter().filter(|a| reach.contains(a));
            let l = D1LoopFinding {
                anchor: l.anchor.clone(),
                loose_key: l.loose_key.clone(),
                silenced: gone.len(),
                other_loops: others.cloned().collect(),
                operations: left.into_iter().cloned().collect(),
            };
            let mut again = l.finding(&f.id);
            crate::engine::l5::detectors::cap_severity(std::slice::from_mut(&mut again));
            again.fingerprint = f.fingerprint.clone();
            out.some.insert(f.id.clone(), (again, l));
        }
    }
    out
}

/// The sites [`silence`] asks for: file and 1-based line. A comment that covers one speaks for the
/// operations there, and not for a loop.
pub(crate) fn operation_sites(index: &D1CohortIndex) -> HashSet<(&str, u32)> {
    let operations = index.loops.values().flat_map(|l| &l.operations);
    operations
        .map(|o| {
            let site = o.comment_site();
            (site.source_unit_id.as_str(), site.start_line + 1)
        })
        .collect()
}

/// A note on those of `gone`, the operations a comment at their loop or at its call silences, that
/// another loop reaches too, not only with a temporary record: d1 shows them at no loop. Loops around
/// the same code are no others. `in_scope`: whether the run would report the loop there.
pub(crate) fn silenced_elsewhere_note(
    index: &D1CohortIndex,
    gone: &[&D1Operation],
    in_scope: impl Fn(&SourceAnchor) -> bool,
) -> Option<String> {
    const NAMED: usize = 3;
    let place = |a: &SourceAnchor| format!("{}:{}", a.source_unit_id, a.start_line + 1);
    let places: Vec<String> = gone
        .iter()
        .filter_map(|o| {
            let step = &o.in_loop().source_anchor;
            let (_, other) = o.loops(index).find(|(verdict, l)| {
                let around = l.anchor.source_unit_id == step.source_unit_id
                    && (l.anchor.start_line..=l.anchor.end_line).contains(&step.start_line);
                !around && *verdict != TempVerdict::Temporary.label() && in_scope(&l.anchor)
            })?;
            Some(format!(
                "{} at {}, also from the loop at {}",
                o.note(),
                place(o.comment_site()),
                place(&other.anchor)
            ))
        })
        .collect();
    let (n, s) = match places.len() {
        0 => return None,
        1 => (1, ""),
        n => (n, "s"),
    };
    let more = match n.checked_sub(NAMED) {
        Some(m @ 1..) => format!("; and {m} more"),
        _ => String::new(),
    };
    Some(format!(
        "al-sem-ignore comments in loops silence {n} d1 operation{s} that other loops reach too, so no loop shows \
         {}: {}{more}",
        if n == 1 { "it" } else { "them" },
        places[..n.min(NAMED)].join("; ")
    ))
}
