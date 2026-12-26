//! ENG-28: the stable key of a routine's site ids, so a finding's fingerprint does not move when an unrelated site is
//! added above it.
//!
//! The body walk names a routine's sites by ordinals in source order (`{routine}/op{n}`, `/cs{n}`, `/loop{n}`,
//! `/u{n}`, `program/body/ir_walk.rs`), and the model mints rows on a call site (`{cs}/dataset{n}`,
//! `{cs}/callresult`, `{cs}/fieldref`). So one added op renumbers every later op and, through a call site's
//! `operation_id` (`op{op_count + i}`), every call site. The internal ids stay as they are (every reader of the model
//! keeps them); only the fingerprint maps a site id to what the site is (owner, 2026-11-13: (kind, receiver, nth); no
//! loose fallback):
//!
//! | site | key |
//! |---|---|
//! | record op written in the body | `op:{operation}:{receiver}#{n}` |
//! | other operation site (`commit`, `error`, …) | `op:{kind}#{n}` |
//! | a call site's `operation_id` | `cso:{callee}#{n}` |
//! | call site | `cs:{callee}#{n}` |
//! | loop | `loop:{type}#{n}` |
//! | unreachable statement | `u#{n}` |
//! | a row on a call site | the call site's key + `/callresult`, `/fieldref`, or `/ds:{op}:{item}#{k}` |
//!
//! `n` counts per final class string (the text before `#`), over every model row of the routine id (`#if` arms, a
//! declaration split over files), sites in internal-number order; so a site's key moves only when one of its own class
//! is added above it. The receiver is the variable it names in the routine's scope (`HolderScope::text`: quoting,
//! `this.`, parentheses and spacing read the same; an array element is `[]`), else its canonical text; never a
//! position. The callee is the written callee, never the resolved target (a resolution change must not move an
//! unchanged finding). A keyword run (`Codeunit.Run`, `Page.RunModal`, `Report.Execute`, `Xmlport.Import`, …) is keyed
//! by kind, method and target. No table is in any key. `#` and `%` in free text are escaped, so `class#n` reads back
//! exactly. Design and reviews: `/work/.al-sem/engine-notes/eng28/`.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};

use al_syntax::IdentifierFoldExt;

use crate::program::body::features::{PCallSite, PCallee};
use crate::program::model::holder_key::canonical;
use crate::program::model::recref_alias::HolderScope;
use crate::program::model::workspace::{
    CALL_RESULT_OP_SUFFIX, FIELD_REF_OP_SUFFIX, MEDIA_IMPORT_OP_SUFFIX, ModelRoutine,
    PAGE_SAVE_OP_SUFFIX,
};

/// The dataset tail a report or XmlPort run mints on its call site (`program_calls`' `DATASET_OP`).
const DATASET_TAIL: &str = "dataset";

/// Why a site id in a key had no stable key (counted, never a panic: `release-ship` aborts on one).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unmapped {
    /// The routine is known, but none of its rows holds a site of that id.
    NoSuchSite,
    /// A site segment follows an id that is not in the stable routine map.
    UnknownRoutine,
    /// A site segment is followed by a character no key format uses after it (only `/`, `|` or the key's end are
    /// read), so it may be an ordinal hashed as written.
    UnknownBoundary,
    /// A routine-minted ordinal no site key covers (`rule{n}`, `rules.rs`): no key carries one today.
    UnkeyedOrdinal,
}

impl Unmapped {
    /// Every cause, once: the length of [`UnmappedCounts`]' array.
    const ALL: [Unmapped; 4] = [
        Unmapped::NoSuchSite,
        Unmapped::UnknownRoutine,
        Unmapped::UnknownBoundary,
        Unmapped::UnkeyedOrdinal,
    ];

    /// This cause's slot. Exhaustive, so a new cause does not compile until it has one (an out-of-range index would
    /// panic, which `release-ship` turns into an abort).
    const fn slot(self) -> usize {
        match self {
            Unmapped::NoSuchSite => 0,
            Unmapped::UnknownRoutine => 1,
            Unmapped::UnknownBoundary => 2,
            Unmapped::UnkeyedOrdinal => 3,
        }
    }
}

/// The unmapped site ids one [`FingerprintIndex`](crate::engine::l5::fingerprint::FingerprintIndex) met, by cause.
/// Owned by the index (one per run), so a process that runs several jobs (`alsem batch`, the context server) reports
/// each run's own count.
#[derive(Debug, Default)]
pub struct UnmappedCounts {
    counts: [AtomicUsize; Unmapped::ALL.len()],
    /// Tests that exercise the counted fallback set this; everywhere else a miss is a `debug_assert!` failure.
    allow: std::sync::atomic::AtomicBool,
}

impl UnmappedCounts {
    /// Count one unmapped site id; loud in a debug build unless [`Self::allow_in_test`] was called.
    pub fn note(&self, why: Unmapped, id: &str) {
        self.counts[why.slot()].fetch_add(1, Ordering::Relaxed);
        debug_assert!(
            self.allow.load(Ordering::Relaxed),
            "ENG-28: site id with no stable key ({why:?}): {id}"
        );
    }

    /// For a test of the fallback: count misses without the debug assertion.
    pub fn allow_in_test(&self) {
        self.allow.store(true, Ordering::Relaxed);
    }

    /// The count of one cause.
    #[must_use]
    pub fn get(&self, why: Unmapped) -> usize {
        self.counts[why.slot()].load(Ordering::Relaxed)
    }

    /// All causes together.
    #[must_use]
    pub fn total(&self) -> usize {
        self.counts.iter().map(|c| c.load(Ordering::Relaxed)).sum()
    }

    /// The warning a run reports when any site id was hashed as written; `None` when there was none.
    #[must_use]
    pub fn diagnostic(&self) -> Option<crate::engine::l5::registry::Diagnostic> {
        (self.total() > 0).then(|| crate::engine::l5::registry::Diagnostic {
            severity: "warning".to_string(),
            stage: "fingerprint".to_string(),
            message: format!(
                "{} site id occurrence(s) in finding keys had no stable site key ({} with no such site, {} after an unknown \
                 routine id, {} at an unknown boundary, {} unkeyed ordinals); their fingerprints hash the id as written",
                self.total(),
                self.get(Unmapped::NoSuchSite),
                self.get(Unmapped::UnknownRoutine),
                self.get(Unmapped::UnknownBoundary),
                self.get(Unmapped::UnkeyedOrdinal),
            ),
        })
    }
}

/// The stable keys of one routine id's sites, by the site id's suffix after `{routine id}/` (`op3`, `cs1`,
/// `cs1/dataset2`, `cs1/callresult`, …).
#[derive(Debug, Default)]
pub struct SiteKeys {
    by_suffix: HashMap<String, String>,
}

impl SiteKeys {
    /// The stable key of the site whose id is `{routine id}/{suffix}`.
    #[must_use]
    pub fn get(&self, suffix: &str) -> Option<&str> {
        self.by_suffix.get(suffix).map(String::as_str)
    }

    /// Every (suffix, key) pair.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.by_suffix.iter().map(|(s, k)| (s.as_str(), k.as_str()))
    }
}

/// The suffix after `{routine}/` of a site id, and its number when the suffix is exactly `{tag}{n}`.
fn ordinal<'a>(id: &'a str, routine: &str, tag: &str) -> Option<(u32, &'a str)> {
    let suffix = id.strip_prefix(routine)?.strip_prefix('/')?;
    let digits = suffix.strip_prefix(tag)?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((digits.parse().ok()?, suffix))
}

/// Free text in a key, with `#` and `%` escaped so `class#n` reads back exactly.
fn esc(s: &str) -> String {
    s.replace('%', "%25").replace('#', "%23")
}

/// The receiver of a record op or member call: the variable it names in `row`'s scope, else its canonical text.
fn receiver(row: &ModelRoutine, raw: &str) -> String {
    let scope = HolderScope::of(row);
    match scope.text(raw) {
        Some(h) => {
            let name = &scope.variable(h.key).name;
            if h.indexed {
                format!("{name}[]")
            } else {
                name.clone()
            }
        }
        None => canonical(raw).fold_identifier(),
    }
}

/// A call site's callee as written (never the resolved target).
fn callee(row: &ModelRoutine, cs: &PCallSite) -> String {
    let first_arg = || {
        cs.argument_texts
            .first()
            .map(|a| canonical(a).fold_identifier())
            .unwrap_or_default()
    };
    match &cs.callee {
        PCallee::Bare { name } => name.fold_identifier(),
        PCallee::Member {
            receiver: r,
            method,
        } => {
            let (r_lc, m_lc) = (r.fold_identifier(), method.fold_identifier());
            if crate::program::resolve::dataset::keyword_run_kind(&r_lc, &m_lc).is_some() {
                format!("run:{r_lc}.{m_lc}:{}", first_arg())
            } else {
                format!("{}.{m_lc}", receiver(row, r))
            }
        }
        PCallee::ObjectRun { object_kind, .. } => {
            format!("run:{}.run:{}", object_kind.fold_identifier(), first_arg())
        }
        PCallee::Unknown => canonical(&cs.callee_text).fold_identifier(),
    }
}

/// Give each site `class#n`, `n` per class in internal-number order; a site id seen twice (rows that share one site)
/// keeps its first key.
fn number(mut sites: Vec<(u32, &str, String)>, out: &mut HashMap<String, String>) {
    sites.sort_by_key(|(n, _, _)| *n);
    let mut seen: HashMap<String, u32> = HashMap::new();
    for (_, suffix, class) in sites {
        if out.contains_key(suffix) {
            continue;
        }
        let k = seen.entry(class.clone()).or_insert(0);
        out.insert(suffix.to_string(), format!("{class}#{k}"));
        *k += 1;
    }
}

/// ENG-1024: d1's keys for the loops of routine id `id`, by the loop id's part after the routine: as in
/// [`site_keys`], but a `repeat` that visits every row of a record names it (`loop:repeat:item#0`), so
/// only another loop over that record above it moves the key. With each its loose form: the record's
/// table, when known, in place of its name, and no number.
#[must_use]
pub(crate) fn loop_keys_by_record(
    id: &str,
    rows: &[&ModelRoutine],
) -> HashMap<String, (String, String)> {
    let mut loops: Vec<(u32, &str, String)> = Vec::new();
    let mut loose: HashMap<&str, String> = HashMap::new();
    for (row, l) in rows
        .iter()
        .flat_map(|row| row.loops.iter().map(move |l| (row, l)))
    {
        if let Some((n, s)) = ordinal(&l.id, id, "loop") {
            let mut class = format!("loop:{}", esc(&l.loop_type.fold_identifier()));
            let mut by_table = class.clone();
            if let Some((record, _)) = &l.exhausting_advance {
                let name = record.fold_identifier();
                let mut variables = row.record_variables.iter();
                let variable = variables.find(|v| v.name.fold_identifier() == name);
                let table = variable.and_then(|v| v.table_id.as_deref());
                by_table = format!("{class}:{}", table.unwrap_or(&name));
                class = format!("{class}:{}", esc(&name));
            }
            loops.push((n, s, class));
            loose.entry(s).or_insert(by_table);
        }
    }
    let mut keys = HashMap::new();
    number(loops, &mut keys);
    keys.into_iter()
        .map(|(s, key)| {
            let loose = loose[s.as_str()].clone();
            (s, (key, loose))
        })
        .collect()
}

/// The stable keys of every site of routine id `id`, over all of its model rows `rows`.
#[must_use]
pub fn site_keys(id: &str, rows: &[&ModelRoutine]) -> SiteKeys {
    let mut out: HashMap<String, String> = HashMap::new();
    let mut ops: Vec<(u32, &str, String)> = Vec::new();
    let mut calls: Vec<(u32, &str, String)> = Vec::new();
    let mut call_ops: Vec<(u32, &str, String)> = Vec::new();
    let mut loops: Vec<(u32, &str, String)> = Vec::new();
    let mut unreachable: Vec<(u32, &str, String)> = Vec::new();
    // A written record op's id is also an operation site's: the record op's key wins.
    let mut written: HashSet<&str> = HashSet::new();
    for row in rows {
        for op in &row.record_operations {
            if let Some((n, s)) = ordinal(&op.id, id, "op") {
                written.insert(s);
                let class = format!(
                    "op:{}:{}",
                    esc(&op.op.fold_identifier()),
                    esc(&receiver(row, &op.record_variable_name))
                );
                ops.push((n, s, class));
            }
        }
    }
    for row in rows {
        for site in &row.operation_sites {
            if let Some((n, s)) = ordinal(&site.id, id, "op")
                && !written.contains(s)
            {
                ops.push((n, s, format!("op:{}", esc(&site.kind))));
            }
        }
        for cs in &row.call_sites {
            let c = esc(&callee(row, cs));
            if let Some((n, s)) = ordinal(&cs.id, id, "cs") {
                calls.push((n, s, format!("cs:{c}")));
            }
            if let Some((n, s)) = ordinal(&cs.operation_id, id, "op") {
                call_ops.push((n, s, format!("cso:{c}")));
            }
        }
        for l in &row.loops {
            if let Some((n, s)) = ordinal(&l.id, id, "loop") {
                loops.push((
                    n,
                    s,
                    format!("loop:{}", esc(&l.loop_type.fold_identifier())),
                ));
            }
        }
        for u in &row.unreachable_statements {
            if let Some((n, s)) = ordinal(&u.id, id, "u") {
                unreachable.push((n, s, "u".to_string()));
            }
        }
    }
    for list in [ops, calls, call_ops, loops, unreachable] {
        number(list, &mut out);
    }
    // Rows minted on a call site: its key plus a tail. A dataset row is keyed by its operation and item, numbered
    // within its call site (an XmlPort tableelement gives several rows of one item).
    let mut datasets: HashMap<&str, Vec<(u32, &str, String)>> = HashMap::new();
    let mut tails: Vec<(String, String)> = Vec::new();
    for row in rows {
        for op in row
            .record_operations
            .iter()
            .chain(&row.field_ref_operations)
        {
            let Some(rest) = op.id.strip_prefix(id).and_then(|r| r.strip_prefix('/')) else {
                continue;
            };
            let Some((cs, tail)) = rest.split_once('/') else {
                continue;
            };
            let Some(cs_key) = out.get(cs) else { continue };
            if let Some(n) = tail
                .strip_prefix(DATASET_TAIL)
                .and_then(|d| d.parse::<u32>().ok())
            {
                let class = format!(
                    "{}:{}",
                    esc(&op.op.fold_identifier()),
                    esc(&op.record_variable_name.fold_identifier())
                );
                datasets.entry(cs).or_default().push((n, rest, class));
            } else if format!("/{tail}") == CALL_RESULT_OP_SUFFIX
                || format!("/{tail}") == FIELD_REF_OP_SUFFIX
                || format!("/{tail}") == MEDIA_IMPORT_OP_SUFFIX
                || format!("/{tail}") == PAGE_SAVE_OP_SUFFIX
            {
                tails.push((rest.to_string(), format!("{cs_key}/{tail}")));
            }
        }
    }
    for (cs, mut list) in datasets {
        list.sort_by_key(|(n, _, _)| *n);
        let cs_key = out[cs].clone();
        let mut seen: HashMap<String, u32> = HashMap::new();
        let mut done: HashSet<&str> = HashSet::new();
        for (_, rest, class) in list {
            if !done.insert(rest) {
                continue;
            }
            let k = seen.entry(class.clone()).or_insert(0);
            tails.push((rest.to_string(), format!("{cs_key}/ds:{class}#{k}")));
            *k += 1;
        }
    }
    out.extend(tails);
    SiteKeys { by_suffix: out }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::l5::test_support::{call_site, loop_def, record_op, routine};
    use crate::program::body::features::PCallSite;

    const R: &str = "r";

    fn op(
        n: u32,
        operation: &str,
        receiver: &str,
    ) -> crate::program::model::workspace::ModelRecordOperation {
        record_op(
            &format!("{R}/op{n}"),
            operation,
            receiver,
            None,
            Vec::new(),
            false,
        )
    }

    /// A call of `callee` with id `cs{n}` and operation id `op{opn}`.
    fn call(n: u32, opn: u32, callee: &str) -> PCallSite {
        let mut c = call_site(&format!("{R}/cs{n}"), callee, Vec::new());
        c.operation_id = format!("{R}/op{opn}");
        c
    }

    fn member_call(n: u32, opn: u32, receiver: &str, method: &str, arg: &str) -> PCallSite {
        let mut c = call(n, opn, &format!("{receiver}.{method}"));
        c.callee = PCallee::Member {
            receiver: receiver.to_string(),
            method: method.to_string(),
        };
        c.argument_texts = vec![arg.to_string()];
        c
    }

    fn keys(rows: &[&ModelRoutine]) -> SiteKeys {
        site_keys(R, rows)
    }

    /// The owner's rule: an op of another kind, or on another receiver, added above leaves a site's key as it was;
    /// one of the same class added above moves it (the counted case, sized on CDO).
    #[test]
    fn an_unrelated_op_above_keeps_the_key_and_a_same_class_one_moves_it() {
        let mut before = routine(R, "procedure");
        before.record_operations = vec![op(0, "Modify", "Cust")];
        let mut after = routine(R, "procedure");
        after.record_operations = vec![
            op(0, "Get", "Cust"),
            op(1, "Modify", "Item"),
            op(2, "Modify", "Cust"),
        ];
        let (b, a) = (keys(&[&before]), keys(&[&after]));
        assert_eq!(b.get("op0"), Some("op:modify:cust#0"));
        assert_eq!(
            a.get("op2"),
            b.get("op0"),
            "another kind and another receiver above"
        );
        let mut same = routine(R, "procedure");
        same.record_operations = vec![op(0, "Modify", "Cust"), op(1, "Modify", "Cust")];
        assert_eq!(
            keys(&[&same]).get("op1"),
            Some("op:modify:cust#1"),
            "a same-class op above moves it"
        );
    }

    /// A call site's id and its `operation_id` (`op{op_count + i}`) keep their keys when a record op is added above,
    /// which today renumbers every call site's `operation_id`.
    #[test]
    fn a_record_op_above_keeps_a_call_sites_keys() {
        let mut before = routine(R, "procedure");
        before.call_sites = vec![call(0, 0, "Foo")];
        let mut after = routine(R, "procedure");
        after.record_operations = vec![op(0, "Modify", "Cust")];
        after.call_sites = vec![call(0, 1, "Foo")];
        let (b, a) = (keys(&[&before]), keys(&[&after]));
        assert_eq!(b.get("cs0"), Some("cs:foo#0"));
        assert_eq!(a.get("cs0"), b.get("cs0"));
        assert_eq!(b.get("op0"), Some("cso:foo#0"));
        assert_eq!(
            a.get("op1"),
            b.get("op0"),
            "the call's operation id after the shift"
        );
        assert_eq!(a.get("op0"), Some("op:modify:cust#0"));
    }

    /// Every model row of a routine id counts together (`#if` arms): two arms' `Modify` on one receiver get two
    /// keys, as they had two ids.
    #[test]
    fn the_rows_of_one_id_count_together() {
        let mut arm1 = routine(R, "procedure");
        arm1.record_operations = vec![op(0, "Modify", "Cust")];
        let mut arm2 = routine(R, "procedure");
        arm2.record_operations = vec![op(1, "Modify", "Cust")];
        let k = keys(&[&arm1, &arm2]);
        assert_eq!(k.get("op0"), Some("op:modify:cust#0"));
        assert_eq!(k.get("op1"), Some("op:modify:cust#1"));
        // A site id two rows share is one site: one key.
        let k = keys(&[&arm1, &arm1]);
        assert_eq!(k.get("op0"), Some("op:modify:cust#0"));
        assert!(k.get("op1").is_none());
    }

    /// Rows minted on a call site: several rows of one dataset item stay distinct (Fable design r2, R1); a call
    /// result keeps its call site's key plus its tail.
    #[test]
    fn rows_on_a_call_site_are_keyed_under_it() {
        let mut r = routine(R, "procedure");
        r.call_sites = vec![member_call(0, 0, "Xmlport", "Import", "Xmlport::\"X\"")];
        let item = "Xmlport \"X\".Item";
        r.record_operations = vec![
            record_op(
                &format!("{R}/cs0/dataset0"),
                "Insert",
                item,
                None,
                Vec::new(),
                false,
            ),
            record_op(
                &format!("{R}/cs0/dataset1"),
                "Insert",
                item,
                None,
                Vec::new(),
                false,
            ),
            record_op(
                &format!("{R}/cs0/dataset2"),
                "Modify",
                item,
                None,
                Vec::new(),
                false,
            ),
            record_op(
                &format!("{R}/cs0{CALL_RESULT_OP_SUFFIX}"),
                "Get",
                "x",
                None,
                Vec::new(),
                false,
            ),
            record_op(
                &format!("{R}/cs0{PAGE_SAVE_OP_SUFFIX}"),
                "Modify",
                "Rec",
                None,
                Vec::new(),
                false,
            ),
        ];
        let k = keys(&[&r]);
        let cs = k.get("cs0").unwrap().to_string();
        assert_eq!(cs, "cs:run:xmlport.import:xmlport::\"x\"#0");
        let (d0, d1, d2) = (
            k.get("cs0/dataset0").unwrap(),
            k.get("cs0/dataset1").unwrap(),
            k.get("cs0/dataset2").unwrap(),
        );
        assert_eq!(d0, format!("{cs}/ds:insert:xmlport \"x\".item#0"));
        assert_eq!(d1, format!("{cs}/ds:insert:xmlport \"x\".item#1"));
        assert_eq!(d2, format!("{cs}/ds:modify:xmlport \"x\".item#0"));
        assert_eq!(k.get("cs0/callresult").unwrap(), format!("{cs}/callresult"));
        assert_eq!(k.get("cs0/pagesave").unwrap(), format!("{cs}/pagesave"));
    }

    /// A keyword run is keyed by kind, method and target, so two runs of different objects are two classes.
    #[test]
    fn keyword_runs_are_keyed_by_target() {
        let mut r = routine(R, "procedure");
        r.call_sites = vec![
            member_call(0, 0, "Codeunit", "Run", "Codeunit::\"A\""),
            member_call(1, 1, "Codeunit", "Run", "Codeunit::\"B\""),
        ];
        let k = keys(&[&r]);
        assert_eq!(k.get("cs0"), Some("cs:run:codeunit.run:codeunit::\"a\"#0"));
        assert_eq!(k.get("cs1"), Some("cs:run:codeunit.run:codeunit::\"b\"#0"));
    }

    /// Loops are keyed by type; unreachable statements by their own ordinal; `#` in free text is escaped.
    #[test]
    fn loops_unreachable_and_escapes() {
        let mut r = routine(R, "procedure");
        r.loops = vec![
            loop_def(&format!("{R}/loop0")),
            loop_def(&format!("{R}/loop1")),
        ];
        r.record_operations = vec![op(0, "Modify", "\"A#B\"")];
        let k = keys(&[&r]);
        assert_eq!(k.get("loop0"), Some("loop:for#0"));
        assert_eq!(k.get("loop1"), Some("loop:for#1"));
        assert_eq!(k.get("op0"), Some("op:modify:\"a%23b\"#0"));
    }

    /// Invariant (a): no two sites of one routine share a key, over a routine with every kind of site.
    #[test]
    fn no_two_sites_share_a_key() {
        let mut r = routine(R, "procedure");
        r.record_operations = vec![
            op(0, "Modify", "Cust"),
            op(1, "Modify", "Cust"),
            op(3, "Get", "Item"),
        ];
        r.call_sites = vec![call(0, 2, "Foo"), call(1, 4, "Foo")];
        r.loops = vec![loop_def(&format!("{R}/loop0"))];
        let k = keys(&[&r]);
        let mut seen = std::collections::HashSet::new();
        for (s, key) in k.iter() {
            assert!(seen.insert(key.to_string()), "{s} shares {key}");
        }
        assert_eq!(seen.len(), 8);
    }
}
