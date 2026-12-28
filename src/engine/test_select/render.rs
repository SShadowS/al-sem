//! **The tests answer** (agent-tasks design §4.6): the roots part and every
//! select part, rendered as human text or as `al-sem.tests/1` JSON. The CLI
//! and the MCP tool call this one function on the same parts, so their
//! stdout is the same bytes.
//!
//! Honesty rules (§4.9), each a line of the human text:
//! - the scope comes first, with counts, how each app was found and what was
//!   skipped;
//! - "no test found" never means "no test needed";
//! - a root that is not loaded or not in the graph is never "not reached";
//! - `selection complete: no` always comes with the fallback's reasons, and
//!   is printed before the `run first` filter;
//! - static reachability is not coverage, said once at the end.

use al_syntax::IdentifierFoldExt;
use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::select::Class;
use super::way::{CODE_PATH, Keys, NEAREST, PATH, REACH, Way};
use crate::program::impact_graph::reverse::Tier;

/// Which tiers `runFirst` takes (`--tier`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TierPick {
    /// Local paths only (the default).
    Local,
    /// Local and through-dependency paths.
    Dependency,
    /// Every reached test, open paths included.
    All,
}

impl TierPick {
    /// `--tier`'s values.
    pub fn parse(s: &str) -> Result<TierPick, String> {
        match s {
            "local" => Ok(TierPick::Local),
            "dependency" => Ok(TierPick::Dependency),
            "all" => Ok(TierPick::All),
            other => Err(format!(
                "al-sem tests: invalid --tier '{other}'. Expected: local | dependency | all"
            )),
        }
    }

    pub(super) fn takes(self, tier: Tier) -> bool {
        match self {
            TierPick::Local => tier == Tier::Local,
            TierPick::Dependency => tier != Tier::OnlyOpen,
            TierPick::All => true,
        }
    }

    fn words(self) -> &'static str {
        match self {
            TierPick::Local => "local path",
            TierPick::Dependency => "local or via-dependency path",
            TierPick::All => "any path, via-hub included",
        }
    }
}

/// One path of a test, with the way it is.
struct Path {
    way: Way,
    /// The printed names, the test first.
    names: Vec<String>,
    /// The entries of `names` that only a possible call leads to (ENG-1222).
    possible: Vec<usize>,
    /// The JSON's `class` (`direct`, `event`, …).
    class: Value,
}

impl Path {
    /// Takes the path under `key` out of a part's row. It opens a page when a
    /// hop is one ([`is_navigation_hop`]).
    fn take(v: &mut Value, key: &str, keys: &Keys) -> Option<Path> {
        let names: Vec<String> = (v.get(key)?.as_array()?.iter())
            .filter_map(|n| n.as_str().map(str::to_string))
            .collect();
        let possible = (v[keys.possible].as_array().into_iter().flatten())
            .filter_map(|i| i.as_u64().map(|i| i as usize))
            .collect();
        let class = match names.iter().skip(1).any(|n| is_navigation_hop(n)) {
            false => Class::Code,
            true if v["pathCandidate"].is_null() => Class::Navigation,
            true => Class::Candidate,
        };
        Some(Path {
            way: Way::take(v, keys)?.of_class(class),
            names,
            possible,
            class: v["class"].clone(),
        })
    }

    /// Writes the path under `key`, its way, and which entries are possible.
    fn put(&self, v: &mut Value, key: &str, keys: &Keys) {
        self.way.put(v, keys);
        v[key] = json!(self.names);
        if !self.possible.is_empty() {
            v[keys.possible] = json!(self.possible);
        }
    }

    /// The hops after the test, each one that only a possible call leads to marked.
    fn hops(&self) -> Vec<String> {
        (self.names.iter().enumerate().skip(1))
            .map(|(i, n)| {
                let mark = if self.possible.contains(&i) {
                    POSSIBLE
                } else {
                    ""
                };
                format!("{mark}{n}")
            })
            .collect()
    }
}

/// A test as one answer sees it: of its ways the ones that the answer's tiers
/// give it (ENG-1222). `row` has none of them any more, so whoever prints or
/// ranks a test takes a [`Way`], which says when it is only possible.
struct Test {
    row: Value,
    /// The path it is shown by ([`Way::shown`]).
    path: Path,
    /// Its best code path in the tiers, when `path` opens a page and it is no less
    /// sure (round-4 c28).
    code: Option<Path>,
    /// Per changed routine it reaches, what is said of the way it counts by ([`Way::told`]).
    reaches: Vec<(String, Way)>,
    /// The way it counts by as a whole: the one rule for a row's `relation`,
    /// the ranking, `byRelation` and the headline (r3 T1).
    counts: Way,
    /// Its part's reach inventory is incomplete (r3 §7 B1, L4): its
    /// UI-navigation relation holds for the changed routines its walks reached,
    /// so the answer never calls it "navigation only".
    partial: bool,
}

impl Test {
    fn of(mut row: Value, partial: bool, pick: TierPick) -> Option<Test> {
        let every = |row: &mut Value, key: &str, keys: &Keys, other: &str| -> Vec<Path> {
            let mut other = row[other].take();
            [
                Path::take(row, key, keys),
                Path::take(&mut other, key, keys),
            ]
            .into_iter()
            .flatten()
            .collect()
        };
        let best = |paths: Vec<Path>, pick: TierPick| {
            let way = Way::shown(paths.iter().map(|p| p.way), pick)?;
            paths.into_iter().find(|p| p.way == way)
        };
        let code = every(&mut row, "codePath", &CODE_PATH, "otherCodePath");
        let paths = every(&mut row, "path", &PATH, "otherWay");
        // A test outside the pick (counted apart) is described over all tiers.
        let pick = match paths.iter().any(|p| p.way.within(pick)) {
            true => pick,
            false => TierPick::All,
        };
        let path = best(paths, pick)?;
        let code = best(code, pick).filter(|c| c.way.within(pick) && c.way.as_sure_as(path.way));
        let (reaches, counts) = match row["reachesAll"].take() {
            Value::Array(all) if !all.is_empty() => {
                let mut counted = Vec::new();
                let reaches: Vec<(String, Way)> = (all.into_iter())
                    .filter_map(|mut r| {
                        let id = s(&r, "stableId").to_string();
                        let ways = match r["ways"].take() {
                            Value::Array(ways) => ways,
                            _ => vec![r],
                        };
                        let ways: Vec<Way> = (ways.into_iter())
                            .filter_map(|mut w| Way::take(&mut w, &REACH))
                            .collect();
                        counted.push(Way::counted(ways.iter().copied(), pick)?);
                        Some((id, Way::told(&ways, pick)?))
                    })
                    .collect();
                let counts = Way::counted_of_all(counted, pick)?;
                (reaches, counts)
            }
            // A hand-built part: its label only, reached by its one path.
            _ => {
                let ids = match row["reaches"].take() {
                    Value::Array(ids) => ids,
                    id => vec![id],
                };
                let of = |id: Value| Some((id.as_str()?.to_string(), path.way));
                (ids.into_iter().filter_map(of).collect(), path.way)
            }
        };
        Some(Test {
            row,
            path,
            code,
            reaches,
            counts,
            partial,
        })
    }

    fn relation(&self) -> &'static str {
        self.counts.class().relation()
    }

    /// Whether a page is on its shown path while it counts as code.
    fn mismatch(&self) -> bool {
        self.counts.class() == Class::Code && self.path.way.class() != Class::Code
    }

    /// The path the human text prints (round-4 c28): the shown one, unless that
    /// one opens a page while the test counts as code; then its code path, so the
    /// line never shows a UI path under `code`. The last value is the label of the
    /// path line (`path: `, or, r3 §7 B1, the tagged one when a code test has no
    /// code path to show: its relation stays code, the path carries its own).
    fn line(&self) -> (&Path, &'static str) {
        match &self.code {
            Some(code) if self.mismatch() => (code, "path: "),
            None if self.mismatch() => (
                &self.path,
                "path [UI navigation; the test's code path is not kept]: ",
            ),
            _ => (&self.path, "path: "),
        }
    }

    /// The relation as the human text prints it: `UI navigation (candidate)`
    /// when its path's only UI step may be blocked at runtime (r3 L3).
    fn relation_words(&self) -> String {
        let r = self.relation();
        if self.counts.class() != Class::Code && self.path.way.class() == Class::Candidate {
            format!("{r} (candidate)")
        } else {
            r.to_string()
        }
    }
}

/// The words after a count of UI-navigation tests (r3 §7 B1): ` by UI
/// navigation only` when every one's reach inventory is complete; otherwise
/// the reach is named as incomplete (`not_expanded` changed routines past the
/// limit), never "only".
fn navigation_words(nav_tests: &[&Test], not_expanded: usize) -> String {
    if nav_tests.iter().any(|t| t.partial) && not_expanded == 0 {
        // TLS-53: no routine is left unexpanded any more; a reach is
        // incomplete where a routine's own walk stopped at its state budget.
        " by UI navigation on the reaches computed (reach incomplete: a changed routine's \
         walk stopped at its state budget, so a code path may reach it)"
            .to_string()
    } else if nav_tests.iter().any(|t| t.partial) {
        format!(
            " by UI navigation on the reaches computed (reach incomplete: {} not expanded, \
             which a code path may reach)",
            n_of(not_expanded, "changed routine", "changed routines")
        )
    } else {
        " by UI navigation only".to_string()
    }
}

/// Before a procedure that a call may run, where the call isn't decided (ENG-1222).
pub(crate) const POSSIBLE: &str = "[possible] ";

/// Whether a path hop's printed name is a page the path opens: a bare page
/// object (no `::`), the page's lifecycle edge. The one rule for a path's
/// relation, here and in the select part's per-root relations.
pub(crate) fn is_navigation_hop(h: &str) -> bool {
    (h.starts_with("Page ") || h.starts_with("PageExtension ")) && !h.contains("::")
}

/// The pages the navigation-only tests open (round-3 n02): each test's
/// first page hop, distinct, in rank order.
fn opened_pages(nav_tests: &[&Test]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in nav_tests {
        let first = (t.path.names.iter().skip(1)).find(|h| is_navigation_hop(h));
        if let Some(p) = first
            && !out.contains(p)
        {
            out.push(p.clone());
        }
    }
    out
}

/// The changed routine's own object part and trigger name, when the answer
/// has exactly one (`Table "T"."F"`, `OnValidate`).
fn one_target(changed: &[Value]) -> Option<(&str, &str)> {
    match changed {
        [one] => s(one, "display").rsplit_once("::"),
        _ => None,
    }
}

/// What the navigation-only tests reach, for the headline (round-2 r2
/// §2.2): `this trigger`, `this routine`, or `the change`.
fn navigation_target(changed: &[Value]) -> &'static str {
    match one_target(changed) {
        Some((_, name)) if name.starts_with("On") => "this trigger",
        Some(_) => "this routine",
        None => "the change",
    }
}

/// The navigation caveat, once, in the headline (round-2 r2 §2.2): which
/// pages the tests open, from their paths, and the user step the target
/// still needs, from its routine kind. Round-3 n02: it says only what is
/// computed: the pages each test opens (its path's first page hop: named, at
/// most three, then counted), never which table they are on.
fn navigation_caveat(changed: &[Value], nav_tests: &[&Test]) -> String {
    let pages = opened_pages(nav_tests);
    let opened = match pages.len() {
        0 => "each path opens a page".to_string(),
        n => format!(
            "the first page each path opens: {}{}",
            pages[..n.min(3)].join(", "),
            if n > 3 {
                format!(", … +{}", n_of(n - 3, "page", "pages"))
            } else {
                String::new()
            }
        ),
    };
    let generic =
        format!("{opened}; whether a test takes the step each path needs is not established");
    let Some((object, name)) = one_target(changed) else {
        return generic;
    };
    let field_step = match name.fold_identifier().as_str() {
        "onvalidate" => Some("edits"),
        "onlookup" => Some("looks up"),
        "onassistedit" => Some("assist-edits"),
        _ => None,
    };
    let table = object.starts_with("Table ") || object.starts_with("TableExtension ");
    let page = object.starts_with("Page ") || object.starts_with("PageExtension ");
    match (table, page, field_step) {
        (_, true, _) if object.contains(".action(") => {
            format!("{opened}; whether a test invokes the action is not established")
        }
        (true, _, Some(step)) | (_, true, Some(step)) => {
            format!("{opened}; whether a test {step} the field is not established")
        }
        _ => generic,
    }
}

/// The `al-sem.tests/2` document of a version 1 one (output validation
/// V5, §7.4, F44; §8.3 for the words):
/// - `hidden` is `{"<class>": {"reason", "channel", "selectionRelevant",
///   "nodes": [{node, nodeId}]}}`: the class carries its most common reason,
///   channel and relevance once, and a node whose own differs keeps it (the
///   grouping loses nothing: [`hidden_v1`] gives the list back);
/// - `changed[].nearestTestedCaller` is left out when null;
/// - the legacy values leave: `changed[].status` (its §8.1 word is
///   `testStatus`), `runFirst[].tier` (its word is `pathTier`); `byTier`'s
///   keys and `changed[].nearest.tier` are the §8.1 tier words; a part's
///   `productionTier: "localApproximate"` is `"local"` with
///   `productionApproximate: true` (§8.1 projection).
#[must_use]
pub fn v2_of(mut doc: Value) -> Value {
    doc["version"] = json!(2);
    if let Some(Value::Array(h)) = doc.get("hidden").cloned() {
        doc["hidden"] = hidden_v2(&h);
    }
    if let Some(Value::Array(changed)) = doc.get_mut("changed") {
        for c in changed {
            let Value::Object(m) = c else { continue };
            m.remove("status");
            if m.get("nearestTestedCaller").is_some_and(Value::is_null) {
                m.remove("nearestTestedCaller");
            }
            if let Some(Value::String(t)) = m.get_mut("nearest").and_then(|n| n.get_mut("tier")) {
                *t = crate::engine::vocab::tier_key(t).to_string();
            }
        }
    }
    if let Some(Value::Array(rows)) = doc.get_mut("runFirst") {
        for r in rows {
            if let Value::Object(m) = r {
                m.remove("tier");
            }
        }
    }
    if let Some(Value::Object(by)) = doc.get("byTier").cloned() {
        doc["byTier"] = Value::Object(
            by.into_iter()
                .map(|(k, v)| (crate::engine::vocab::tier_key(&k).to_string(), v))
                .collect(),
        );
    }
    if let Some(Value::Array(apps)) = doc.pointer_mut("/scope/apps") {
        for a in apps {
            if a["productionTier"] == "localApproximate" {
                a["productionTier"] = json!("local");
                a["productionApproximate"] = json!(true);
            }
        }
    }
    doc
}

/// The fields a hidden node shares with its class when they agree.
const HIDDEN_SHARED: &[&str] = &["reason", "channel", "selectionRelevant"];

/// Version 1's `hidden` list grouped by class (§7.4): each shared field's
/// most common value (ties: the first met) on the class, the rest on the
/// node.
fn hidden_v2(rows: &[Value]) -> Value {
    let mut classes: BTreeMap<String, Vec<&Value>> = BTreeMap::new();
    for r in rows {
        classes
            .entry(r["class"].as_str().unwrap_or("").to_string())
            .or_default()
            .push(r);
    }
    let mut out = serde_json::Map::new();
    for (class, nodes) in classes {
        let mut group = serde_json::Map::new();
        for f in HIDDEN_SHARED {
            let mut count: Vec<(Value, usize)> = Vec::new();
            for n in &nodes {
                let v = n.get(*f).cloned().unwrap_or(Value::Null);
                match count.iter_mut().find(|(x, _)| *x == v) {
                    Some((_, c)) => *c += 1,
                    None => count.push((v, 1)),
                }
            }
            // The first of the largest counts.
            let best = count
                .iter()
                .fold(None::<&(Value, usize)>, |b, x| match b {
                    Some(b) if b.1 >= x.1 => Some(b),
                    _ => Some(x),
                })
                .map(|(v, _)| v.clone())
                .unwrap_or(Value::Null);
            group.insert((*f).to_string(), best);
        }
        let listed: Vec<Value> = nodes
            .iter()
            .map(|n| {
                let mut m = serde_json::Map::new();
                for (k, v) in n.as_object().into_iter().flatten() {
                    let shared = HIDDEN_SHARED.contains(&k.as_str()) && group.get(k) == Some(v);
                    if k != "class" && !shared {
                        m.insert(k.clone(), v.clone());
                    }
                }
                // A node that lacks a field its class carries says so.
                for f in HIDDEN_SHARED {
                    if n.get(*f).is_none() && !group[*f].is_null() {
                        m.insert((*f).to_string(), Value::Null);
                    }
                }
                Value::Object(m)
            })
            .collect();
        group.insert("nodes".into(), Value::Array(listed));
        out.insert(class, Value::Object(group));
    }
    Value::Object(out)
}

/// [`hidden_v2`]'s inverse: the version 1 list, class by class in key
/// order, each node with its class's fields unless it has its own.
#[must_use]
pub fn hidden_v1(grouped: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    for (class, g) in grouped.as_object().into_iter().flatten() {
        for n in g["nodes"].as_array().into_iter().flatten() {
            let mut m = n.as_object().cloned().unwrap_or_default();
            m.insert("class".into(), class.clone().into());
            for f in HIDDEN_SHARED {
                match m.get(*f) {
                    Some(Value::Null) => {
                        m.remove(*f);
                    }
                    Some(_) => {}
                    None if !g[*f].is_null() => {
                        m.insert((*f).to_string(), g[*f].clone());
                    }
                    None => {}
                }
            }
            out.push(Value::Object(m));
        }
    }
    out
}

/// What schema 3 adds that the version 2 document does not hold (output
/// validation r3 T1, L3, L4, §5.2).
struct V3Extra {
    /// Per `changed[]` entry: its selector when its display is not one, and
    /// its nearest test's candidate step.
    changed: Vec<(Option<String>, Option<String>)>,
    /// Per `runFirst` row: every changed routine it reaches (in `changed[]`
    /// order) and the test's selector.
    rows: Vec<(Vec<(String, Way)>, String)>,
    reach_limit: Option<u64>,
    not_expanded: Vec<String>,
}

/// The `al-sem.tests` version of schema 3.
pub const V3_VERSION: u64 = 3;

/// The schema 3 document of a version 2 one (output validation r3 T1):
/// - `changed[]` entries carry `key` (`c:1`, `c:2`, … in `changed[]` order;
///   unique within the document, not stable across calls); an entry whose
///   `display` is not a selector also carries `selector` (§5.2: `display` is
///   the selector otherwise); `nearest.candidate` when the nearest test's
///   only path is a candidate page path (L3);
/// - a `runFirst` row's `reaches` is one object per reached changed routine,
///   in `changed[]` order: `{"changed": "<key>", "hops", "relation"}`, plus
///   `candidate` (L3) and `possible` (ENG-1222); `reachesHops`, `reachesByNavigationOnly` and
///   `reachesOnlyPossible` leave; each row carries `selector` (the test's own display);
/// - `result.selection` carries `reachLimit` and, when some changed routine
///   was past it, `notExpanded` (their keys; L4).
fn v3_of(mut doc: Value, extra: &V3Extra) -> Value {
    doc["version"] = json!(V3_VERSION);
    let mut key_of: BTreeMap<String, String> = BTreeMap::new();
    if let Some(Value::Array(changed)) = doc.get_mut("changed") {
        for (i, c) in changed.iter_mut().enumerate() {
            let key = format!("c:{}", i + 1);
            key_of.insert(s(c, "stableId").to_string(), key.clone());
            c["key"] = json!(key);
            let (selector, candidate) = extra.changed.get(i).cloned().unwrap_or_default();
            if let Some(sel) = selector {
                c["selector"] = json!(sel);
            }
            if let Some(cand) = candidate
                && c.get("nearest").is_some_and(Value::is_object)
            {
                c["nearest"]["candidate"] = json!(cand);
            }
        }
    }
    let key = |id: &str| key_of.get(id).cloned().unwrap_or_else(|| id.to_string());
    if let Some(Value::Array(rows)) = doc.get_mut("runFirst") {
        for (row, (reaches, selector)) in rows.iter_mut().zip(&extra.rows) {
            let Value::Object(m) = row else { continue };
            m.remove("reachesHops");
            m.remove("reachesByNavigationOnly");
            m.remove("reachesOnlyPossible");
            let objs: Vec<Value> = reaches
                .iter()
                .map(|(id, way)| {
                    let mut o = json!({"changed": key(id)});
                    way.put(&mut o, &REACH);
                    // Its tier is not part of the schema.
                    o.as_object_mut().map(|o| o.remove(REACH.tier));
                    o
                })
                .collect();
            m.insert("reaches".into(), Value::Array(objs));
            m.insert("selector".into(), json!(selector));
        }
    }
    if let Some(sel) = doc.pointer_mut("/result/selection") {
        if let Some(n) = extra.reach_limit {
            sel["reachLimit"] = json!(n);
        }
        if !extra.not_expanded.is_empty() {
            sel["notExpanded"] = json!(
                extra
                    .not_expanded
                    .iter()
                    .map(|id| key(id))
                    .collect::<Vec<_>>()
            );
        }
    }
    doc
}

/// The exact 3 → 2 rebuild (output validation r3 T1): each `reaches` key
/// back to its routine's stable id, `reachesHops` in the same order,
/// `reachesByNavigationOnly` as the ids whose relation is `UI navigation`
/// and `reachesOnlyPossible` as the possible ones (absent when none), every field schema 3 adds dropped (`key`,
/// `selector`, `candidate`, `reachLimit`, `notExpanded`), and the version 2
/// metadata. Orders and the absent-versus-empty distinction are the
/// document's own.
#[must_use]
pub fn v2_of_v3(mut doc: Value) -> Value {
    doc["version"] = json!(2);
    let mut id_of: BTreeMap<String, Value> = BTreeMap::new();
    if let Some(Value::Array(changed)) = doc.get_mut("changed") {
        for c in changed {
            let Value::Object(m) = c else { continue };
            if let Some(Value::String(k)) = m.remove("key") {
                id_of.insert(k, m.get("stableId").cloned().unwrap_or(Value::Null));
            }
            m.remove("selector");
            if let Some(Value::Object(n)) = m.get_mut("nearest") {
                n.remove("candidate");
            }
        }
    }
    if let Some(Value::Array(rows)) = doc.get_mut("runFirst") {
        for row in rows {
            let Value::Object(m) = row else { continue };
            m.remove("selector");
            let reaches = m
                .remove("reaches")
                .and_then(|r| r.as_array().cloned())
                .unwrap_or_default();
            let id = |r: &Value| {
                let k = s(r, "changed");
                id_of.get(k).cloned().unwrap_or_else(|| json!(k))
            };
            let nav: Vec<Value> = reaches
                .iter()
                .filter(|r| s(r, "relation") == crate::engine::vocab::RELATION_NAVIGATION)
                .map(id)
                .collect();
            let possible = reaches.iter().filter(|r| r[REACH.possible] == true);
            let possible: Vec<Value> = possible.map(id).collect();
            m.insert(
                "reaches".into(),
                Value::Array(reaches.iter().map(id).collect()),
            );
            m.insert(
                "reachesHops".into(),
                Value::Array(reaches.iter().map(|r| r["hops"].clone()).collect()),
            );
            if !nav.is_empty() {
                m.insert("reachesByNavigationOnly".into(), Value::Array(nav));
            }
            if !possible.is_empty() {
                m.insert("reachesOnlyPossible".into(), Value::Array(possible));
            }
        }
    }
    if let Some(Value::Object(sel)) = doc.pointer_mut("/result/selection") {
        sel.remove("reachLimit");
        sel.remove("notExpanded");
    }
    doc
}

/// Schema 3's pretty JSON: `serde_json`'s pretty form (two-space indent),
/// except that each `runFirst[].reaches` object is printed on one line
/// (output validation r3 T1: one key per line made c21 too large to answer
/// inline).
fn pretty_v3(doc: &Value) -> String {
    fn compact(v: &Value) -> String {
        match v {
            Value::Object(m) => format!(
                "{{{}}}",
                m.iter()
                    .map(|(k, x)| format!(
                        "{}: {}",
                        serde_json::to_string(k).expect("a key serializes"),
                        compact(x)
                    ))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Value::Array(a) => {
                format!("[{}]", a.iter().map(compact).collect::<Vec<_>>().join(", "))
            }
            x => serde_json::to_string(x).expect("a scalar serializes"),
        }
    }
    fn walk(v: &Value, indent: usize, one_line_items: bool, out: &mut String) {
        let pad = |n: usize| "  ".repeat(n);
        match v {
            Value::Object(m) if !m.is_empty() => {
                out.push_str("{\n");
                for (i, (k, x)) in m.iter().enumerate() {
                    out.push_str(&pad(indent + 1));
                    out.push_str(&serde_json::to_string(k).expect("a key serializes"));
                    out.push_str(": ");
                    // `runFirst[].reaches`: the array whose objects print on
                    // one line each.
                    walk(x, indent + 1, k == "reaches", out);
                    if i + 1 < m.len() {
                        out.push(',');
                    }
                    out.push('\n');
                }
                out.push_str(&pad(indent));
                out.push('}');
            }
            Value::Array(a) if !a.is_empty() => {
                out.push_str("[\n");
                for (i, x) in a.iter().enumerate() {
                    out.push_str(&pad(indent + 1));
                    if one_line_items && x.is_object() {
                        out.push_str(&compact(x));
                    } else {
                        walk(x, indent + 1, false, out);
                    }
                    if i + 1 < a.len() {
                        out.push(',');
                    }
                    out.push('\n');
                }
                out.push_str(&pad(indent));
                out.push(']');
            }
            x => out.push_str(&serde_json::to_string(x).expect("a value serializes")),
        }
    }
    let mut out = String::new();
    walk(doc, 0, false, &mut out);
    out
}

/// How to render.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderOpts {
    pub tier: TierPick,
    pub max_tests: Option<usize>,
    pub json: bool,
    /// `--surface` (output validation §6.1).
    pub surface: crate::engine::follow_up::Surface,
    /// `--single-app` (the header's universe).
    pub single_app: bool,
    /// The JSON document's version (`--schema`): 3 (output validation r3
    /// T1, the default), 2 (V5, §7.4; kept for one release, [`v2_of_v3`]
    /// rebuilds it) or 1, kept for impact, which embeds the tests block in
    /// `al-sem.impact/1` until impact's next major.
    pub schema: u32,
}

/// One test universe's part: the app it is for and its select part's JSON,
/// or why it was not computed.
pub struct Part {
    /// The app as the scope lists it.
    pub app: Value,
    pub result: Result<Value, String>,
}

/// The rendered answer: stdout and the exit code.
pub struct Rendered {
    pub text: String,
    pub exit: u8,
    /// The envelope summary of a file answer (output validation §5.2): the
    /// run target, the selected tests (at most `maxTests`), the totals, the
    /// truncation and `selectionComplete`, with every selected test and
    /// changed routine as an index row.
    pub summary: Value,
}

fn n_of(n: usize, one: &str, many: &str) -> String {
    let w = if n == 1 { one } else { many };
    format!("{} {w}", thousands(n))
}

fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn u(v: &Value, k: &str) -> usize {
    v.get(k).and_then(Value::as_u64).unwrap_or(0) as usize
}

/// The returned tests under a cap of `cap` (round 2 G11): `picked` is the
/// selection in its global rank (code relation before navigation, then
/// tier, hops, codeunit, display). In `changed` order, each changed
/// routine takes its nearest test: of the tests that reach it (`reachesAll`,
/// every root a test reaches, or the walk's label `reaches`; or the
/// routine's own nearest test), the first by ITS path to this routine (code
/// relation before navigation, then tier, hops, one that is only possible
/// last: [`Way::order`]; then the global rank);
/// a test already taken for an earlier routine is skipped, so it counts
/// once; the remaining slots fill by the global rank. The result keeps the
/// global rank's order.
fn spread_cap<'v>(picked: &[&'v Test], changed: &[Value], cap: usize) -> Vec<&'v Test> {
    let mut taken: Vec<usize> = Vec::new();
    // The test's way to routine `id`, or None when it does not reach it.
    let way_to = |t: &Test, id: &str, nearest: Option<&str>| -> Option<Way> {
        let own = || t.path.way.of_class(t.counts.class());
        (t.reaches.iter().find(|r| r.0 == id).map(|r| r.1))
            .or_else(|| nearest.is_some_and(|n| s(&t.row, "display") == n).then(own))
    };
    let same = |a: &Test, b: &Test| a.row["stableId"] == b.row["stableId"];
    for c in changed {
        if taken.len() >= cap {
            break;
        }
        let id = s(c, "stableId");
        let nearest = c["nearest"]["test"].as_str();
        if let Some((_, i)) = picked
            .iter()
            .enumerate()
            .filter(|(_, t)| !taken.iter().any(|&j| same(picked[j], t)))
            .filter_map(|(i, t)| way_to(t, id, nearest).map(|w| (w.order(), i)))
            .min()
        {
            taken.push(i);
        }
    }
    for (i, t) in picked.iter().enumerate() {
        if taken.len() >= cap {
            break;
        }
        if !taken.iter().any(|&j| same(picked[j], t)) {
            taken.push(i);
        }
    }
    taken.sort_unstable();
    taken.into_iter().map(|i| picked[i]).collect()
}

/// The nearest test of one changed routine over the select parts' roots of it
/// (round-3 c21), as an answer's `nearest`, with its way: [`Way::order`].
pub(crate) fn nearest_json(roots: &[&Value]) -> Option<(Value, Way)> {
    let (test, way) = (roots.iter())
        .filter_map(|r| Some((r.get("nearest")?, Way::take(&mut (*r).clone(), &NEAREST)?)))
        .min_by_key(|(_, way)| way.order())?;
    let mut nearest = json!({"test": test});
    way.put(&mut nearest, &REACH);
    // Schema 3 says the candidate step itself.
    nearest.as_object_mut()?.remove("candidate");
    Some((nearest, way))
}

/// The scope line (§4.6) and whether there is any test scope. Output
/// validation §9.5 (F64): one clause per part — the test apps by name with
/// the tests loaded, the skipped apps counted (the JSON's `scope.skipped`
/// says why); roots, discovery ways and reasons are in the JSON.
pub(crate) fn scope_line(
    roots: &Value,
    parts: &[Part],
    surface: crate::engine::follow_up::Surface,
) -> (String, bool) {
    let scope = &roots["scope"];
    let ws_tests = u(roots, "workspaceTests");
    let apps = scope["apps"].as_array().cloned().unwrap_or_default();
    let mut line = format!(
        "test scope: workspace {}",
        n_of(ws_tests, "[Test] procedure", "[Test] procedures")
    );
    if apps.is_empty() {
        line.push_str(&format!("; {}", s(scope, "summary")));
    } else {
        let mut tests = 0;
        let listed: Vec<String> = apps
            .iter()
            .map(|a| {
                let part = parts
                    .iter()
                    .find(|p| p.app["root"] == a["root"])
                    .and_then(|p| p.result.as_ref().ok());
                tests += part.map_or(0, |v| u(v, "testsLoaded"));
                // §8.1 projection: an approximate projection never reads
                // as plain `local`.
                let approximate =
                    part.is_some_and(|v| s(v, "productionTier") == "localApproximate");
                format!(
                    "{}{}",
                    s(a, "name"),
                    if approximate {
                        ": production source projection approximate"
                    } else {
                        ""
                    }
                )
            })
            .collect();
        line.push_str(&format!(
            "; {} ({}), {}",
            n_of(apps.len(), "test app", "test apps"),
            listed.join(", "),
            n_of(tests, "test", "tests")
        ));
        if scope["complete"] == json!(false) {
            line.push_str(&format!(
                "; discovery incomplete ({})",
                scope["incomplete"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("; ")
            ));
        }
    }
    let skipped = scope["skipped"].as_array().map_or(0, Vec::len);
    if skipped > 0 {
        line.push_str(&format!(
            "; {} skipped: {} lists why",
            n_of(skipped, "app", "apps"),
            crate::engine::follow_up::Input::FormatJson.on(surface)
        ));
    }
    (line, ws_tests > 0 || !apps.is_empty())
}

/// Why the selection falls back to the whole suite (`result.selection.fallback`).
#[derive(Clone, Copy)]
enum Fallback {
    RootNotInProjection,
    RootNotLoaded,
    RootAnalysisIncomplete,
    UniversalHub,
    ParseErrors,
    HiddenCallers,
    UnresolvedTestCalls,
    DiscoveryIncomplete,
    TestAppNotAnalyzed,
    WalkLimited,
    NoTestScope,
    /// ENG-1205: tests that the asked tier leaves out.
    TestsLeftOut,
}

/// [`Fallback::TestsLeftOut`]'s key. Alone it doesn't ask for the whole suite: the tests are known.
pub(crate) const TESTS_LEFT_OUT: &str = "tests-left-out";

impl Fallback {
    fn key(self) -> &'static str {
        match self {
            Fallback::RootNotInProjection => "root-not-in-projection",
            Fallback::RootNotLoaded => "root-not-loaded",
            Fallback::RootAnalysisIncomplete => "root-analysis-incomplete",
            Fallback::UniversalHub => "universal-hub",
            Fallback::ParseErrors => "parse-errors",
            Fallback::HiddenCallers => "hidden-callers",
            Fallback::UnresolvedTestCalls => "unresolved-test-calls",
            Fallback::DiscoveryIncomplete => "discovery-incomplete",
            Fallback::TestAppNotAnalyzed => "test-app-not-analyzed",
            Fallback::WalkLimited => "walk-limited",
            Fallback::NoTestScope => "no-test-scope",
            Fallback::TestsLeftOut => TESTS_LEFT_OUT,
        }
    }

    /// The header's words. ENG-331: every reason has some, so the header never says "analysis
    /// complete" over a selection that fell back.
    fn header(self, n: usize, detail: &str) -> String {
        match self {
            Fallback::RootNotInProjection => {
                format!("{} not in projection", n_of(n, "routine", "routines"))
            }
            Fallback::RootNotLoaded => format!("{} not loaded", n_of(n, "routine", "routines")),
            Fallback::RootAnalysisIncomplete => {
                format!("{} with an incomplete cone", n_of(n, "routine", "routines"))
            }
            Fallback::UniversalHub => "a cone reaches the universal hub".to_string(),
            Fallback::ParseErrors => detail.to_string(),
            Fallback::HiddenCallers => format!(
                "{} with a way to run no edge shows",
                n_of(n, "node", "nodes")
            ),
            Fallback::UnresolvedTestCalls => {
                format!("{} unresolved", n_of(n, "test call", "test calls"))
            }
            Fallback::DiscoveryIncomplete => "test app discovery incomplete".to_string(),
            Fallback::TestAppNotAnalyzed => "a test app not analyzed".to_string(),
            Fallback::WalkLimited => "a walk stopped at its state budget".to_string(),
            Fallback::NoTestScope => "no test code considered".to_string(),
            Fallback::TestsLeftOut => format!("{} left out", n_of(n, "test", "tests")),
        }
    }
}

/// Render the answer (see the module doc).
#[must_use]
pub fn render(roots: &Value, parts: &[Part], opts: RenderOpts) -> Rendered {
    let (scope_text, any_scope) = scope_line(roots, parts, opts.surface);
    let changed: Vec<Value> = roots["roots"].as_array().cloned().unwrap_or_default();
    let diagnostics: Vec<String> = roots["diagnostics"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|d| d.as_str().map(str::to_string))
        .collect();
    let stamp = roots["productionSourceStamp"].clone();

    // Per root: the best status over the parts, and its nearest test.
    let rank = |st: &str| match st {
        "reached" => 0,
        "no-known-path" => 1,
        "analysis-incomplete" => 2,
        "not-loaded" => 3,
        "not-in-projection" => 4,
        _ => 5,
    };
    let mut fallback: Vec<Value> = Vec::new();
    let mut header_reasons: Vec<String> = Vec::new();
    let mut add = |reason: Fallback, count: usize, detail: String| {
        header_reasons.push(reason.header(count, &detail));
        fallback.push(json!({"reason": reason.key(), "count": count, "detail": detail}));
    };
    let ok_parts: Vec<&Value> = parts
        .iter()
        .filter_map(|p| p.result.as_ref().ok())
        .collect();
    // Output validation r3 L4: the per-root walk's limit and the changed
    // routines past it, over the parts.
    let reach_limit = ok_parts.iter().find_map(|p| p["reachLimit"].as_u64());
    let not_expanded: Vec<String> = {
        let mut ids: Vec<String> = Vec::new();
        for p in &ok_parts {
            for id in p["notExpanded"].as_array().into_iter().flatten() {
                if let Some(id) = id.as_str()
                    && !ids.iter().any(|x| x == id)
                {
                    ids.push(id.to_string());
                }
            }
        }
        ids
    };
    let mut changed_out = Vec::new();
    // Schema 3 only (output validation r3 T1, L3, §5.2): per changed routine
    // its selector when its display is not one, and its nearest test's
    // candidate step.
    let mut changed_v3: Vec<(Option<String>, Option<String>)> = Vec::new();
    for c in &changed {
        let id = s(c, "stableId");
        let per: Vec<&Value> = ok_parts
            .iter()
            .filter_map(|p| {
                p["roots"]
                    .as_array()
                    .and_then(|rs| rs.iter().find(|r| s(r, "stableId") == id))
            })
            .collect();
        let best = per
            .iter()
            .min_by_key(|r| rank(s(r, "status")))
            .map(|r| s(r, "status").to_string())
            .unwrap_or_else(|| "not-analyzed".to_string());
        let mut out = json!({"stableId": id, "display": c["display"], "status": best,
                             // §8.1, §8.3 (additive): the test-status words.
                             "testStatus": crate::engine::vocab::test_status(&best),
                             "nearestTestedCaller": Value::Null});
        let selector = c["selector"]
            .as_str()
            .filter(|sel| Some(*sel) != c["display"].as_str())
            .map(str::to_string);
        let mut nearest_candidate = None;
        if let Some((nearest, way)) = nearest_json(&per) {
            out["nearest"] = nearest;
            nearest_candidate = way.class().candidate().map(str::to_string);
        }
        changed_out.push(out);
        changed_v3.push((selector, nearest_candidate));
    }
    for (st, reason) in [
        ("not-in-projection", Fallback::RootNotInProjection),
        ("not-loaded", Fallback::RootNotLoaded),
        ("analysis-incomplete", Fallback::RootAnalysisIncomplete),
    ] {
        let n = changed_out.iter().filter(|c| s(c, "status") == st).count();
        if n > 0 {
            add(
                reason,
                n,
                match st {
                    "not-in-projection" => "a changed routine is not in any test universe's graph, so no test path to it is known".to_string(),
                    "not-loaded" => "a changed routine has no body in the test universe (its app was not loaded from source)".to_string(),
                    _ => "a changed routine's cone is incomplete (a cap, or a way to run no edge shows) and no test reaches it".to_string(),
                },
            );
        }
    }
    // Every reached test over the parts, ranked; then the run-first subset.
    // r3 §7 B1: a test from a part whose reach inventory is incomplete (L4,
    // `reachesComplete: false`) may reach a routine past the limit by code
    // calls, so it is never called "navigation only" ([`Test::partial`]).
    let mut tests: Vec<Test> = ok_parts
        .iter()
        .flat_map(|p| {
            let partial = p["reachesComplete"] == json!(false);
            let rows = p["tests"].as_array().cloned().unwrap_or_default();
            rows.into_iter().map(move |t| {
                Test::of(t, partial, opts.tier).expect("a test of a select part has a way")
            })
        })
        .collect();
    // Output validation V2 (§3.3, F13): code paths before UI-navigation ones,
    // then tier, hops, codeunit, name. Round-4 c28: by the test's relation
    // and the tier and hops of the path the answer shows for it (a code
    // test's code path). A test that is only possible comes last (ENG-1222).
    // r3 §7 B1: among code tests, one whose code path is shown before one
    // whose code path was not kept (its shown path is a tagged UI one), so a
    // codeunit's first path is its shortest code path when one exists.
    let rank_key = |t: &Test| {
        let (path, label) = t.line();
        let (possible, page, tier, hops) = path.way.of_class(t.counts.class()).order();
        (
            (possible, page, label != "path: ", tier, hops),
            t.row["codeunitId"].as_i64().unwrap_or(i64::MAX),
            s(&t.row, "display").to_string(),
        )
    };
    tests.sort_by_cached_key(|t| rank_key(t));
    let on = |tier: Tier| tests.iter().filter(move |t| t.path.way.tier() == tier);
    let count = |tier: Tier| on(tier).count();
    let by_tier = json!({"local": count(Tier::Local),
                         "throughDependency": count(Tier::ThroughDependency),
                         "onlyOpen": count(Tier::OnlyOpen)});
    let picked: Vec<&Test> = (tests.iter())
        .filter(|t| t.path.way.within(opts.tier))
        .collect();
    let shown: Vec<&Test> = match opts.max_tests {
        Some(m) => spread_cap(&picked, &changed_out, m),
        None => picked.clone(),
    };
    // Fallback reasons from the parts.
    let universal = ok_parts.iter().any(|p| p["universalHub"] == json!(true));
    if universal {
        add(
            Fallback::UniversalHub,
            1,
            "a cone reaches the universal hub (a call no static target resolves): any test may reach the change".into(),
        );
    }
    // ENG-593: a test, or a call on the way to one, may be in code the parser lost.
    let lost: std::collections::BTreeSet<&str> = ok_parts
        .iter()
        .filter_map(|p| p["parseErrors"].as_str())
        .chain(roots["parseErrors"].as_str())
        .collect();
    for files in &lost {
        add(
            Fallback::ParseErrors,
            1,
            crate::snapshot::parse::lost_code_reason(files),
        );
    }
    let mut hidden: Vec<Value> = Vec::new();
    for p in &ok_parts {
        hidden.extend(p["hidden"].as_array().cloned().unwrap_or_default());
    }
    let relevant: Vec<&Value> = hidden
        .iter()
        .filter(|h| h["selectionRelevant"] == json!(true))
        .collect();
    if !relevant.is_empty() {
        let mut by: BTreeMap<String, usize> = BTreeMap::new();
        for h in &relevant {
            *by.entry(s(h, "class").to_string()).or_default() += 1;
        }
        add(
            Fallback::HiddenCallers,
            relevant.len(),
            format!(
                "the cones hold {} with a way to run no edge shows ({}); one that cannot be shown covered counts",
                n_of(relevant.len(), "node", "nodes"),
                by.iter()
                    .map(|(k, n)| format!("{k} {n}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
    }
    let unresolved: usize = ok_parts.iter().map(|p| u(p, "unresolvedTestCalls")).sum();
    let mut missing: Vec<Value> = Vec::new();
    for p in &ok_parts {
        for m in p["missingDependencies"].as_array().into_iter().flatten() {
            if !missing.contains(m) {
                missing.push(m.clone());
            }
        }
    }
    if unresolved > 0 {
        let names: Vec<&str> = missing.iter().map(|m| s(m, "name")).collect();
        add(
            Fallback::UnresolvedTestCalls,
            unresolved,
            if names.is_empty() {
                format!(
                    "test code makes {} that resolve nowhere; a callee may call back into this code",
                    n_of(unresolved, "call", "calls")
                )
            } else {
                format!(
                    "test code makes {} that resolve nowhere (the test app's dependencies {} are not loaded); a library may call back into this code",
                    n_of(unresolved, "call", "calls"),
                    names.join(", ")
                )
            },
        );
    }
    if roots["scope"]["complete"] == json!(false) {
        add(
            Fallback::DiscoveryIncomplete,
            1,
            "test app discovery did not finish: a test app may exist that was not found".into(),
        );
    }
    for p in parts {
        if let Err(e) = &p.result {
            add(
                Fallback::TestAppNotAnalyzed,
                1,
                format!("{}: {e}", s(&p.app, "name")),
            );
        }
    }
    let limited = ok_parts
        .iter()
        .any(|p| p["limits"].as_array().is_some_and(|l| !l.is_empty()));
    if limited {
        add(
            Fallback::WalkLimited,
            1,
            "a walk stopped at its state budget".into(),
        );
    }
    if !any_scope {
        add(
            Fallback::NoTestScope,
            0,
            "no test code was considered".into(),
        );
    }
    // ENG-1205: `tests` holds every test that any way reaches. One that the tier leaves out, whatever its
    // way is, makes the selection incomplete.
    let left_out: Vec<&Test> = (tests.iter())
        .filter(|t| !t.path.way.within(opts.tier))
        .collect();
    if let Some(first) = left_out.first() {
        let known = (left_out.iter()).filter(|t| t.path.way.is_known()).count();
        let how = match (left_out.len() - known, known) {
            (_, 0) => "over a call that is not decided".to_string(),
            (0, _) => "through dependency code".to_string(),
            (open, known) => format!(
                "over a call that is not decided ({}) or through dependency code ({})",
                thousands(open),
                thousands(known)
            ),
        };
        add(
            Fallback::TestsLeftOut,
            left_out.len(),
            format!(
                "{} may reach the change {how} (first: {}{}); {} adds them",
                n_of(left_out.len(), "test", "tests"),
                first.path.way.mark(),
                s(&first.row, "display"),
                crate::engine::follow_up::Input::TierAll.on(opts.surface),
            ),
        );
        // ENG-1222: a way over a hub is none of them, so all of these go through dependency code.
        let possible = (left_out.iter()).filter(|t| t.path.way.is_possible());
        if let (n @ 1.., Some(f)) = (possible.count(), fallback.last_mut()) {
            f["possible"] = json!(n);
        }
    }
    let complete = fallback.is_empty();
    // Only such tests are missing, and they are known: no need for the whole suite.
    let maybe = matches!(&fallback[..], [f] if s(f, "reason") == TESTS_LEFT_OUT);
    // ENG-1068: the apps the production program or a test universe lacks, each once. A test part is
    // cross-app under `--single-app` too, which says nothing of them.
    let mut not_loaded: Vec<Value> = Vec::new();
    let docs = std::iter::once(roots).chain(ok_parts.iter().copied());
    for doc in docs.filter(|_| !opts.single_app) {
        for a in doc["appsNotLoaded"].as_array().into_iter().flatten() {
            if !not_loaded.iter().any(|n| n["appId"] == a["appId"]) {
                not_loaded.push(a.clone());
            }
        }
    }
    let exit = if changed.is_empty() { 2 } else { 0 };

    // The next step when the test app's dependencies are missing: printed
    // once (output validation §9.5, F64; agent-tasks §13.3 Q3's action,
    // shortened). The selection-incomplete line points here.
    let missing_names: Vec<&str> = missing.iter().map(|m| s(m, "name")).collect();
    let lacking: Vec<&str> = parts
        .iter()
        .filter(|p| {
            p.result.as_ref().is_ok_and(|v| {
                v["missingDependencies"]
                    .as_array()
                    .is_some_and(|a| !a.is_empty())
            })
        })
        .map(|p| s(&p.app, "root"))
        .collect();
    let into = match lacking.as_slice() {
        [root] => format!(
            "{}/.alpackages",
            std::path::Path::new(root)
                .file_name()
                .map_or_else(|| (*root).to_string(), |n| n.to_string_lossy().into_owned())
        ),
        _ => "each test app's .alpackages".to_string(),
    };
    let next = (!missing_names.is_empty()).then(|| {
        format!(
            "missing test-library symbols: {} ({}) — add them to {into} (\"AL: Download symbols\" in the test app), then ask again{}",
            n_of(missing_names.len(), "app", "apps"),
            missing_names.join(", "),
            if unresolved > 0 {
                ": calls into them then resolve and the selection can tighten"
            } else {
                ""
            }
        )
    });

    // Run first, grouped per codeunit (first-seen order of the ranked list).
    let mut groups: Vec<(String, Vec<&Test>)> = Vec::new();
    for t in &picked {
        let key = format!(
            "Codeunit {} {}",
            t.row["codeunitId"]
                .as_i64()
                .map_or_else(String::new, |n| n.to_string()),
            t.row["codeunit"].as_str().unwrap_or("")
        );
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, v)) => v.push(t),
            None => groups.push((key, vec![t])),
        }
    }
    // A group's tests by tier (§3.3): `local 0, via-dependency 18`.
    let tiers_of = |v: &[&Test]| -> Vec<(&'static str, usize)> {
        ["local", "via-dependency", "via-hub"]
            .into_iter()
            .map(|w| (w, v.iter().filter(|t| t.path.way.tier_word() == w).count()))
            .collect()
    };
    let codeunit_ids: Vec<String> = groups
        .iter()
        .filter_map(|(_, v)| v[0].row["codeunitId"].as_i64().map(|n| n.to_string()))
        .collect();
    let test_apps: Vec<String> = parts
        .iter()
        .filter(|p| p.result.is_ok())
        .map(|p| s(&p.app, "name").to_string())
        .collect();
    // Round-2 r2 §2.2 (G2): the selected tests by relation. A test whose
    // every witness needs UI navigation is not run first as if code called
    // the change: the headline says so whenever any selected test is
    // navigation-only.
    let by_relation = |rel: &str| -> Vec<&Test> {
        picked
            .iter()
            .copied()
            .filter(|t| t.relation() == rel)
            .collect()
    };
    let code_tests = by_relation(crate::engine::vocab::RELATION_CODE);
    let nav_tests = by_relation(crate::engine::vocab::RELATION_NAVIGATION);
    // Round 2 G11: under a cap the run line describes the returned tests
    // (with the full selection's size beside them); the totals,
    // `selectionComplete` and the fallback stay about the full selection.
    let capped = shown.len() < picked.len();
    let shown_of = |rel: &str| -> Vec<&Test> {
        shown
            .iter()
            .copied()
            .filter(|t| t.relation() == rel)
            .collect()
    };
    let (line_code, line_nav) = if capped {
        (
            shown_of(crate::engine::vocab::RELATION_CODE),
            shown_of(crate::engine::vocab::RELATION_NAVIGATION),
        )
    } else {
        (code_tests.clone(), nav_tests.clone())
    };
    let in_all = if capped {
        format!(" ({} selected in all)", thousands(picked.len()))
    } else {
        String::new()
    };
    let codeunits_of = |v: &[&Test]| -> String {
        let mut ids: Vec<String> = Vec::new();
        for t in v {
            if let Some(n) = t.row["codeunitId"].as_i64().map(|n| n.to_string())
                && !ids.contains(&n)
            {
                ids.push(n);
            }
        }
        ids.join("|")
    };
    let app_words = if test_apps.is_empty() {
        "the workspace app".to_string()
    } else {
        format!("app \"{}\"", test_apps.join("\", \""))
    };
    // §9.5 (F63): what to run, first, in the test app's terms.
    let possible = (picked.iter()).filter(|t| t.path.way.is_possible()).count();
    let only_possible = match possible {
        0 => String::new(),
        n => format!("; {} only possible", thousands(n)),
    };
    let run_line = if picked.is_empty() {
        format!("run first: no test with a modeled {}", opts.tier.words())
    } else if !line_nav.is_empty() && line_code.is_empty() {
        format!(
            "no modeled code-call witness in the selected scope; {} {}{} \
             ({}){in_all} — candidates: codeunits {} (a superset: whole codeunits)",
            n_of(
                line_nav.len(),
                if capped {
                    "returned test reaches"
                } else {
                    "test reaches"
                },
                if capped {
                    "returned tests reach"
                } else {
                    "tests reach"
                }
            ),
            navigation_target(&changed_out),
            navigation_words(&line_nav, not_expanded.len()),
            navigation_caveat(&changed_out, &line_nav),
            if capped {
                codeunits_of(&shown)
            } else {
                codeunit_ids.join("|")
            },
        )
    } else if !line_nav.is_empty() {
        // Output validation r3 (F top-9, c28): the UI-navigation tests by
        // their codeunit count, not every codeunit number (the JSON lists
        // them: `groups`, `runFirst`).
        let nav_codeunits = line_nav
            .iter()
            .map(|t| (t.row["codeunitId"].as_i64(), s(&t.row, "codeunit")))
            .collect::<std::collections::BTreeSet<_>>()
            .len();
        format!(
            "run first ({app_words}): {} by code calls (codeunits {}; a superset: whole \
             codeunits); {} more{} in {} ({}){in_all}",
            n_of(
                line_code.len(),
                if capped { "returned test" } else { "test" },
                if capped { "returned tests" } else { "tests" }
            ),
            codeunits_of(&line_code),
            thousands(line_nav.len()),
            navigation_words(&line_nav, not_expanded.len()),
            n_of(nav_codeunits, "codeunit", "codeunits"),
            navigation_caveat(&changed_out, &line_nav),
        )
    } else if capped {
        format!(
            "run first ({app_words}): codeunits {} — a superset: whole codeunits, for the {}{in_all} on a {}",
            codeunits_of(&shown),
            n_of(shown.len(), "returned test", "returned tests"),
            opts.tier.words()
        )
    } else {
        format!(
            "run first ({app_words}): codeunits {} — a superset: whole codeunits, for the {} on a {}",
            codeunit_ids.join("|"),
            n_of(
                picked.len(),
                "selected test procedure",
                "selected test procedures"
            ),
            opts.tier.words()
        )
    } + &only_possible
        + &if complete {
            "; selection complete".to_string()
        } else if maybe {
            format!(
                "; selection may be incomplete: {}",
                s(&fallback[0], "detail")
            )
        } else {
            // Round 2 G18: the whole suite names its run target.
            let suite_tests: usize = u(roots, "workspaceTests")
                + ok_parts.iter().map(|p| u(p, "testsLoaded")).sum::<usize>();
            let target = if suite_tests == 0 {
                String::new()
            } else {
                format!(": {app_words}, {}", n_of(suite_tests, "test", "tests"))
            };
            format!(
                "; then the whole suite{target} (selection incomplete: {})",
                fallback
                    .iter()
                    .map(|f| s(f, "reason").to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };

    // Output validation §5.2: the header's facts (human: the four lines;
    // JSON: `result.scope` and `result.selection`, F76).
    let header = {
        use crate::engine::follow_up::Input;
        use crate::engine::result_header::{Analysis, Header};
        let names: Vec<&str> = changed_out.iter().map(|c| s(c, "display")).collect();
        let inputs = match names.len() {
            0 => "no routine resolved".to_string(),
            1 => names[0].to_string(),
            n => format!(
                "{n} changed routines: {}{}",
                names[..3.min(n)].join(", "),
                if n > 3 {
                    format!(", … +{}", n - 3)
                } else {
                    String::new()
                }
            ),
        };
        let mut h = Header::new("tests", inputs, opts.single_app, &not_loaded);
        h.answer = if changed.is_empty() {
            "no answer — no changed routine resolved".to_string()
        } else {
            run_line.clone()
        };
        h.analysis = if changed.is_empty() {
            Analysis::NotAnalyzed("no changed routine resolved".to_string())
        } else {
            Analysis::of(header_reasons.is_empty(), header_reasons)
        };
        h.assumptions = vec![
            "static reachability, not coverage: a reached test may not exercise the changed lines"
                .to_string(),
        ];
        if limited {
            h.limits
                .push("a walk stopped at its state budget".to_string());
        }
        // Output validation r3 L4: past the per-root walk's limit a changed
        // routine's reach is incomplete, never "no modeled path".
        if !not_expanded.is_empty() {
            h.limits.push(format!(
                "every test's reach per changed routine is computed for the first {} changed \
                 routines only ({} not expanded)",
                reach_limit.map_or_else(|| "?".to_string(), |n| thousands(n as usize)),
                thousands(not_expanded.len())
            ));
        }
        h.scope = format!("tests on a {}", opts.tier.words());
        let sf = opts.surface;
        if opts.tier == TierPick::Local && !changed.is_empty() {
            h.more.push(format!(
                "{} adds tests whose path passes dependency code",
                Input::TierDependency.on(sf)
            ));
        }
        h.more.push(format!(
            "{} for every selected test and its path",
            Input::FormatJson.on(sf)
        ));
        h
    };
    // `result.selection` (§5.2): complete, the cap asked, returned, total,
    // fallback.
    let mut selection = json!({
        "complete": complete,
        "capAsked": opts.max_tests,
        "returned": shown.len(),
        "total": picked.len(),
        "fallback": fallback.iter().map(|f| f["reason"].clone()).collect::<Vec<_>>(),
        // Round-2 r2 §2.2 (G2, additive): the selection by relation.
        "byRelation": serde_json::Map::from_iter([
            (crate::engine::vocab::RELATION_CODE.to_string(), json!(code_tests.len())),
            (crate::engine::vocab::RELATION_NAVIGATION.to_string(), json!(nav_tests.len())),
        ]),
        // Round-3 c21 (additive): whether each `runFirst[].reaches` lists
        // every changed routine its test reaches (a walk per changed
        // routine), or only the one of its shortest path (many routines).
        "reachesComplete": ok_parts.iter().all(|p| p["reachesComplete"] == json!(true)),
    });
    if possible > 0 {
        selection["possible"] = json!(possible);
    }
    // Schema 3 (output validation r3 §5.2): summary and index rows carry a
    // selector — a test's own display, a changed routine's selector (its
    // display unless that is not one).
    let v3 = opts.schema >= 3;
    let test_row = |t: &Test| {
        let r = &t.row;
        let mut row = json!({"row": "test", "test": r["display"], "stableId": r["stableId"],
               "codeunitId": r["codeunitId"], "codeunit": r["codeunit"],
               "procedure": r["procedure"]});
        t.path.way.put(&mut row, &REACH);
        row["tier"] = json!(t.path.way.tier_word());
        row["relation"] = json!(t.relation());
        row.as_object_mut().map(|row| row.remove("candidate"));
        if v3 {
            row["selector"] = r["display"].clone();
        }
        row
    };
    let mut index_rows: Vec<Value> = changed_out
        .iter()
        .zip(&changed_v3)
        .map(|(c, (selector, _))| {
            let mut row = json!({"row": "routine", "routine": c["display"], "stableId": c["stableId"],
                   "testStatus": c["testStatus"], "nearest": c.get("nearest").cloned()});
            if v3 {
                row["selector"] = selector
                    .as_deref()
                    .map_or_else(|| c["display"].clone(), |sel| json!(sel));
            }
            row
        })
        .collect();
    index_rows.extend(shown.iter().map(|t| test_row(t)));
    // Round-3 B1 (astra): the run target is the returned tests' codeunits (a
    // whole-codeunit superset of them); under a cap the full selection's
    // codeunits are a field of their own, never the run target.
    let returned_codeunits: Vec<String> = {
        let mut ids: Vec<String> = Vec::new();
        for t in &shown {
            if let Some(n) = t.row["codeunitId"].as_i64().map(|n| n.to_string())
                && !ids.contains(&n)
            {
                ids.push(n);
            }
        }
        ids
    };
    let mut summary_core = json!({
        "kind": "tests",
        "answer": header.answer,
        "analysis": header.analysis.human(),
        "runTarget": {"testApps": test_apps, "codeunits": returned_codeunits,
                      "supersetOf": "returnedTests"},
        "selectionComplete": complete,
        "fallback": selection["fallback"],
        "total": picked.len(),
        "returned": shown.len(),
        "capAsked": opts.max_tests,
        "truncated": shown.len() < picked.len(),
        "changed": changed_out.len(),
        "selectedTests": shown.iter().map(|t| test_row(t)).collect::<Vec<_>>(),
    });
    if possible > 0 {
        summary_core["possible"] = json!(possible);
    }
    if capped {
        summary_core["selectionRunTarget"] = json!({"testApps": test_apps,
            "codeunits": codeunit_ids, "supersetOf": "selectedTests", "tests": picked.len()});
    }
    let summary =
        crate::engine::result_index::with_index(summary_core, "selectedTests", "test", index_rows);

    if opts.json {
        let run_first: Vec<Value> = shown
            .iter()
            .map(|t| {
                // Round-3 c21: every changed routine the test reaches (the
                // select part's `reachesAll`), with its hops beside it; the
                // ones it reaches only by UI navigation are listed apart.
                let nav_only: Vec<&String> = (t.reaches.iter())
                    .filter(|(_, way)| way.class() != Class::Code)
                    .map(|(id, _)| id)
                    .collect();
                let r = &t.row;
                let mut row = json!({"stableId": r["stableId"], "codeunitId": r["codeunitId"], "codeunit": r["codeunit"],
                       "procedure": r["procedure"], "file": r["file"],
                       "class": t.path.class,
                       "reaches": t.reaches.iter().map(|(id, _)| id).collect::<Vec<_>>(),
                       "reachesHops": t.reaches.iter().map(|(_, way)| way.hops()).collect::<Vec<_>>(),
                       // §3.3, §8.3 (additive): the §8.1 words beside `tier`.
                       "pathTier": t.path.way.tier_word(),
                       "relation": t.relation()});
                if !nav_only.is_empty() {
                    row["reachesByNavigationOnly"] = json!(nav_only);
                }
                let possible = t.reaches.iter().filter(|(_, way)| way.is_possible());
                let possible: Vec<&String> = possible.map(|(id, _)| id).collect();
                if !possible.is_empty() {
                    row["reachesOnlyPossible"] = json!(possible);
                }
                t.path.put(&mut row, "path", &PATH);
                // Round-4 c28 (additive): when the shown path opens a page while
                // the test counts as code, its own relation is stated, and the
                // code path beside it.
                let path_relation = t.path.way.class().relation();
                if path_relation != t.relation() {
                    row["pathRelation"] = json!(path_relation);
                    if let Some(code) = &t.code {
                        code.put(&mut row, "codePath", &CODE_PATH);
                        row["codePathTier"] = json!(code.way.tier_word());
                    }
                }
                row
            })
            .collect();
        let doc = json!({
            "schema": "al-sem.tests", "version": 1, "lineBase": 1,
            "scope": {
                "workspaceTests": roots["workspaceTests"],
                "discovery": roots["scope"]["origin"],
                "discoveryComplete": roots["scope"]["complete"],
                "searched": roots["scope"]["searched"],
                "ignoredByGit": roots["scope"]["ignoredByGit"],
                "apps": roots["scope"]["apps"].as_array().cloned().unwrap_or_default().iter().map(|a| {
                    let part = parts.iter().find(|p| p.app["root"] == a["root"]).and_then(|p| p.result.as_ref().ok());
                    json!({"name": a["name"], "root": a["root"], "appId": a["appId"], "files": a["files"],
                           "testsLoaded": part.map(|p| p["testsLoaded"].clone()),
                           "found": a["found"], "productionTier": part.map(|p| p["productionTier"].clone()),
                           "universe": part.map(|p| p["universe"].clone())})
                }).collect::<Vec<_>>(),
                "skipped": roots["scope"]["skipped"],
            },
            "productionSourceStamp": stamp,
            "changed": changed_out,
            "diagnostics": diagnostics,
            "runFirst": run_first,
            "runFirstTotal": picked.len(),
            "tier": match opts.tier { TierPick::Local => "local", TierPick::Dependency => "dependency", TierPick::All => "all" },
            "byTier": by_tier,
            // §3.3 (additive): each codeunit group's tests by tier.
            "groups": groups.iter().map(|(_, v)| json!({
                "codeunitId": v[0].row["codeunitId"], "codeunit": v[0].row["codeunit"],
                "tests": v.len(),
                "tiers": tiers_of(v).into_iter()
                    .map(|(k, n)| (k.to_string(), json!(n)))
                    .collect::<serde_json::Map<String, Value>>(),
            })).collect::<Vec<_>>(),
            "runFirstLine": run_line,
            "requiredFallback": fallback,
            "selectionComplete": complete,
            "next": next,
            "hidden": hidden,
            "assumptions": ["static reachability, not coverage: a reached test may not exercise the changed lines"],
            "limits": [],
            // Output validation V4 (F76, additive): the header's facts.
            "result": {
                "scope": header.scope_json(serde_json::Map::new()),
                "selection": selection,
            },
        });
        let text = match opts.schema {
            1 => serde_json::to_string_pretty(&doc).expect("serializes") + "\n",
            2 => serde_json::to_string_pretty(&v2_of(doc)).expect("serializes") + "\n",
            _ => {
                let extra = V3Extra {
                    changed: changed_v3.clone(),
                    rows: shown
                        .iter()
                        .map(|t| (t.reaches.clone(), s(&t.row, "display").to_string()))
                        .collect(),
                    reach_limit,
                    not_expanded: not_expanded.clone(),
                };
                pretty_v3(&v3_of(v2_of(doc), &extra)) + "\n"
            }
        };
        return Rendered {
            text,
            exit,
            summary,
        };
    }

    // §5.2: the run line is the header's `answer:`.
    let mut out: Vec<String> = vec![header.human().trim_end().to_string()];
    // Round-2 G28: the test scope and why the selection is incomplete are
    // one clause (the missing test-library apps and the fix are in the
    // JSON); the answer line already says to run the whole suite.
    let mut scope_text = scope_text;
    if !complete && !maybe {
        let why: Vec<String> = fallback
            .iter()
            .map(|f| {
                if s(f, "reason") == "unresolved-test-calls" && next.is_some() {
                    format!(
                        "{} ({} missing; {} lists them and the fix)",
                        n_of(
                            u(f, "count"),
                            "unresolved test call",
                            "unresolved test calls"
                        ),
                        n_of(missing_names.len(), "test-library app", "test-library apps"),
                        crate::engine::follow_up::Input::FormatJson.on(opts.surface)
                    )
                } else {
                    s(f, "detail").to_string()
                }
            })
            .collect();
        scope_text.push_str(&format!("; selection incomplete: {}", why.join("; ")));
    }
    out.push(scope_text);
    if !any_scope {
        out.push(format!(
            "test scope: none — no [Test] procedure in the workspace app, and {}. No test was considered. This does not mean no tests are needed.",
            s(&roots["scope"], "summary")
        ));
    }
    for d in &diagnostics {
        out.push(d.clone());
    }
    if changed.is_empty() {
        out.push("changed: no routine resolved, so no test was selected".into());
        return Rendered {
            text: out.join("\n") + "\n",
            exit,
            summary,
        };
    }
    // Output validation §9.5 (F82): said only when it differs (the JSON's
    // `productionSourceStamp` per part says it either way).
    if ok_parts.iter().any(|p| p["productionSourceStamp"] != stamp) {
        out.push(
            "test universe: NOT the same production source as the main engine (a test universe was built from other bytes; ask again)"
                .to_string(),
        );
    }
    let shown_changed: Vec<String> = changed_out
        .iter()
        .take(8)
        .map(|c| {
            format!(
                "{} — {}",
                s(c, "display"),
                crate::engine::vocab::test_status(s(c, "status"))
            )
        })
        .collect();
    out.push(format!(
        "changed: {} ({}{})",
        n_of(changed_out.len(), "routine", "routines"),
        shown_changed.join("; "),
        if changed_out.len() > 8 {
            format!("; … +{}", changed_out.len() - 8)
        } else {
            String::new()
        }
    ));
    // Output validation r3 L4: the routines past the per-root walk's limit,
    // named; their tests are the ones nearest to them, so a reach set there
    // is incomplete (a status says whether a test reaches them at all).
    if !not_expanded.is_empty() {
        let display_of = |id: &str| {
            changed_out
                .iter()
                .find(|c| s(c, "stableId") == id)
                .map_or_else(|| id.to_string(), |c| s(c, "display").to_string())
        };
        let named: Vec<String> = not_expanded
            .iter()
            .take(3)
            .map(|id| display_of(id))
            .collect();
        out.push(format!(
            "reach per changed routine: limit {} routines; not expanded: {}{} — each test's \
             reach to them is counted only where it is the test's nearest changed routine \
             (incomplete, not \"no modeled path\")",
            reach_limit.map_or_else(|| "?".to_string(), |n| thousands(n as usize)),
            named.join("; "),
            if not_expanded.len() > 3 {
                format!("; … +{}", not_expanded.len() - 3)
            } else {
                String::new()
            }
        ));
    }
    if picked.is_empty() {
        // §3.3: the nearest test is labelled with its tier, its relation
        // (round-3 c21) and as not a focused test.
        let nearest = changed_out
            .iter()
            .zip(&changed_v3)
            .find_map(|(c, (_, cand))| c.get("nearest").cloned().map(|n| (n, cand.is_some())))
            .and_then(|(mut n, candidate)| {
                let way = Way::take(&mut n, &REACH)?;
                Some(format!(
                    "; nearest [{}, {}{}]: {}{} ({} hops) (not a focused test)",
                    way.tier_word(),
                    way.class().relation(),
                    // L3: a path whose only UI step is a candidate.
                    if candidate { " (candidate)" } else { "" },
                    way.mark(),
                    s(&n, "test"),
                    way.hops()
                ))
            })
            .unwrap_or_default();
        out.push(format!("tests on a {}: none{nearest}", opts.tier.words()));
    } else {
        out.push(format!(
            "tests on a {}: {} in {} — by relation: code {}, UI navigation {} (code paths first, \
             then by tier and hops):",
            opts.tier.words(),
            n_of(picked.len(), "test", "tests"),
            n_of(groups.len(), "codeunit", "codeunits"),
            thousands(code_tests.len()),
            thousands(nav_tests.len())
        ));
        // Round-2 G32: the tier totals first, then each group with its path
        // on its own line, so a run of hops the paths share prints once
        // (prove's shared segments).
        out.push(format!(
            "  by tier: {}{only_possible}",
            tiers_of(&picked)
                .iter()
                .map(|(w, n)| format!("{w} {}", thousands(*n)))
                .collect::<Vec<_>>()
                .join(", "),
        ));
        let groups_start = out.len();
        for (k, v) in groups.iter().take(5) {
            let first = v[0];
            // Round-4 c28: a code test's line shows a code path.
            let (line, path_label) = first.line();
            let path = line.hops();
            // §3.3 (F13): the group's tier distribution when its tests
            // differ in tier, its representative path's tier and relation.
            let tiers: Vec<(&str, usize)> = tiers_of(v);
            let mixed = tiers.iter().filter(|(_, n)| *n > 0).count() > 1;
            let dist = if mixed {
                format!(
                    ": {}",
                    tiers
                        .iter()
                        .map(|(w, n)| format!("{w} {n}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            } else {
                String::new()
            };
            // Round-2 r2 §2.2 (§5): tests mix relations, so each item
            // prints both axes; the navigation caveat is the headline's.
            out.push(format!(
                "  {k}: {}{dist}; first [{}, {}] {} (first: {}{})",
                n_of(v.len(), "test", "tests"),
                line.way.tier_word(),
                first.relation_words(),
                n_of(line.way.hops(), "hop", "hops"),
                line.way.mark(),
                first.row["procedure"]
                    .as_str()
                    .unwrap_or(s(&first.row, "display")),
            ));
            if !path.is_empty() {
                out.push(format!(
                    "    {path_label}{}",
                    path.join(crate::engine::path_segments::SEP)
                ));
            }
        }
        if groups.len() > 5 {
            let rest: usize = groups.iter().skip(5).map(|g| g.1.len()).sum();
            out.push(format!(
                "  … +{} ({})",
                n_of(groups.len() - 5, "codeunit", "codeunits"),
                n_of(rest, "test", "tests")
            ));
        }
        let listed = out.split_off(groups_start);
        out.extend(crate::engine::path_segments::segment(listed));
    }
    let thr = count(Tier::ThroughDependency);
    let tier_note = format!(
        " ({} lists them)",
        crate::engine::follow_up::Input::TierDependency.on(opts.surface)
    );
    if thr > 0 && opts.tier == TierPick::Local {
        let same = ok_parts.iter().any(|p| {
            p["roots"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|r| r["throughDependency"]["sameness"] == json!(true))
        });
        out.push(format!(
            "[via-dependency] {}{}{}",
            n_of(thr, "test", "tests"),
            match (on(Tier::ThroughDependency))
                .filter(|t| t.path.way.is_possible())
                .count()
            {
                0 => String::new(),
                n => format!(", {} only possible", thousands(n)),
            },
            if same {
                // Round-3 c07: what the sameness rule measured (each test's
                // path enters dependency code whose own cone covers over half
                // the graph), never a claim about what the tests are.
                let via: Vec<&Test> = on(Tier::ThroughDependency).collect();
                let codeunits = via
                    .iter()
                    .filter_map(|t| t.row["codeunitId"].as_i64())
                    .collect::<std::collections::BTreeSet<_>>()
                    .len();
                let suite: usize = u(roots, "workspaceTests")
                    + ok_parts.iter().map(|p| u(p, "testsLoaded")).sum::<usize>();
                let of_suite = if suite > 0 {
                    format!(" of the suite's {}", thousands(suite))
                } else {
                    String::new()
                };
                // The nearest of them (code first, as ranked), unless the
                // `tests on …: none; nearest` line already named it.
                let nearest = match via.first() {
                    Some(t) if !picked.is_empty() => format!(
                        "; nearest: {}{} [{}] ({})",
                        t.path.way.mark(),
                        s(&t.row, "display"),
                        t.relation_words(),
                        n_of(t.line().0.way.hops(), "hop", "hops")
                    ),
                    _ => String::new(),
                };
                format!(
                    " in {}{of_suite}, not listed at this tier — a broad set: each one's path \
                     enters dependency code that may run more than half of the program{nearest}; \
                     {} lists them",
                    n_of(codeunits, "codeunit", "codeunits"),
                    crate::engine::follow_up::Input::TierDependency.on(opts.surface),
                )
            } else {
                tier_note.clone()
            }
        ));
    }
    if complete {
        out.push("selection complete".into());
    }
    // "Static reachability, not coverage" is the header's assumption (§5.2).
    Rendered {
        text: out.join("\n") + "\n",
        exit,
        summary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Output validation V5 (§7.4, F44): `hidden` grouped by class states
    /// each class's reason once, and a node whose reason, channel or
    /// relevance differs keeps its own, so the grouping loses nothing: the
    /// version 1 list comes back (as a set: the groups are in class order).
    /// Hand-stated rows: one class whose nodes share a reason but not a
    /// channel, and a node of it with its own reason. Discrimination
    /// (2026-11-06): leaving every shared field off the node whatever its
    /// value (no `group.get(k) == Some(v)` check) fails at the node's own
    /// reason; restored, it passes.
    #[test]
    fn hidden_by_class_states_the_reason_once_and_loses_nothing() {
        let row = |node: &str, class: &str, ch: &str, reason: &str, rel: bool| {
            json!({"node": node, "nodeId": node, "channel": ch, "class": class,
                   "selectionRelevant": rel, "reason": reason})
        };
        let v1 = vec![
            row("A", "page-opened", "page", "a page a user opens", true),
            row("B", "page-opened", "page", "a page a user opens", true),
            row(
                "C",
                "page-opened",
                "run",
                "opened by a run of a variable",
                true,
            ),
            row("D", "event", "event", "an event no subscriber shows", false),
        ];
        let g = hidden_v2(&v1);
        assert_eq!(g["page-opened"]["reason"], "a page a user opens", "{g:#}");
        assert_eq!(
            g["page-opened"]["nodes"][0],
            json!({"node": "A", "nodeId": "A"})
        );
        assert_eq!(
            g["page-opened"]["nodes"][2]["reason"],
            "opened by a run of a variable"
        );
        assert_eq!(g["page-opened"]["nodes"][2]["channel"], "run");
        let key = |v: &Value| v.to_string();
        let mut back: Vec<String> = hidden_v1(&g).iter().map(key).collect();
        let mut want: Vec<String> = v1.iter().map(key).collect();
        back.sort();
        want.sort();
        assert_eq!(back, want);
    }

    /// Output validation V2 (§3.3, F13): a code path ranks ahead of a path
    /// that needs UI navigation, whatever their tiers: a `local` test whose
    /// path opens a page comes after a `via-dependency` code path. Hand-stated
    /// parts (two reached tests of one root, the navigation one with the
    /// better tier and fewer hops). Discrimination (2026-11-06): see the
    /// commit message.
    #[test]
    fn code_paths_rank_before_navigation_paths() {
        let roots = json!({
            "roots": [{"stableId": "r1", "display": "Codeunit X::R"}],
            "scope": {"apps": [], "summary": "none", "complete": true},
            "workspaceTests": 1,
        });
        let nav = json!({"stableId": "t1", "codeunitId": 50001, "codeunit": "Nav Tests",
            "procedure": "OpensPage", "tier": "local", "hops": 2, "reaches": "r1",
            "display": "Codeunit Nav Tests::OpensPage",
            "path": ["Codeunit Nav Tests::OpensPage", "Page Card", "Page Card.action(Go)::OnAction", "Codeunit X::R"]});
        let code = json!({"stableId": "t2", "codeunitId": 50002, "codeunit": "Code Tests",
            "procedure": "CallsIt", "tier": "throughDependency", "hops": 5, "reaches": "r1",
            "display": "Codeunit Code Tests::CallsIt",
            "path": ["Codeunit Code Tests::CallsIt", "Codeunit Dep (9)::Run", "Codeunit X::R"]});
        let part = Part {
            app: json!({"name": "T", "root": "t"}),
            result: Ok(json!({"roots": [{"stableId": "r1", "status": "reached"}],
                              "tests": [nav, code]})),
        };
        let r = render(
            &roots,
            &[part],
            RenderOpts {
                tier: TierPick::All,
                max_tests: None,
                json: true,
                surface: Default::default(),
                single_app: false,
                schema: 2,
            },
        );
        let v: Value = serde_json::from_str(&r.text).unwrap();
        let first = &v["runFirst"][0];
        assert_eq!(first["stableId"], "t2", "{v:#}");
        assert_eq!(first["relation"], "code", "{v:#}");
        assert_eq!(v["runFirst"][1]["relation"], "UI navigation", "{v:#}");
    }

    /// Round-2 r2 §2.2 (G2): a field trigger reached only through a page on
    /// its table does not get a `run first` headline as if code called it:
    /// the headline says there is no code-call witness in the selected
    /// scope, how many tests reach it by UI navigation only and the user
    /// step that still needs; each item prints both axes. With a code path
    /// too, the code tests come first and the navigation ones are counted
    /// apart. Hand-stated parts (one local navigation path through a bare
    /// page object; then a code path added).
    ///
    /// DISCRIMINATION (2026-11-07): building the headline as before
    /// (`run first (…): codeunits …` whatever the relations, the two
    /// relation arms removed) fails the first assert.
    #[test]
    fn a_navigation_only_selection_says_so_in_the_headline() {
        let roots = json!({
            "roots": [{"stableId": "r1", "display": "Table \"Ledger\".\"No.\"::OnValidate"}],
            "scope": {"apps": [], "summary": "none", "complete": true},
            "workspaceTests": 1,
        });
        let nav = json!({"stableId": "t1", "codeunitId": 50001, "codeunit": "Nav Tests",
            "procedure": "EditsNo", "tier": "local", "hops": 3, "reaches": "r1",
            "display": "Codeunit Nav Tests::EditsNo",
            "path": ["Codeunit Nav Tests::EditsNo", "Page \"Ledger Card\"", "Table \"Ledger\"", "Table \"Ledger\".\"No.\"::OnValidate"]});
        let code = json!({"stableId": "t2", "codeunitId": 50002, "codeunit": "Code Tests",
            "procedure": "ValidatesNo", "tier": "local", "hops": 1, "reaches": "r1",
            "display": "Codeunit Code Tests::ValidatesNo",
            "path": ["Codeunit Code Tests::ValidatesNo", "Table \"Ledger\".\"No.\"::OnValidate"]});
        let opts = |json: bool| RenderOpts {
            tier: TierPick::Local,
            max_tests: None,
            json,
            surface: Default::default(),
            single_app: false,
            schema: 2,
        };
        let part = |tests: Vec<Value>| Part {
            app: json!({"name": "T", "root": "t"}),
            result: Ok(json!({"roots": [{"stableId": "r1", "status": "reached"}],
                              "tests": tests})),
        };
        let human = render(&roots, &[part(vec![nav.clone()])], opts(false)).text;
        assert!(
            human.contains(
                "answer: no modeled code-call witness in the selected scope; 1 test reaches this \
                 trigger by UI navigation only (the first page each path opens: Page \"Ledger \
                 Card\"; whether a test edits the field is not established) — candidates: \
                 codeunits 50001 (a superset: whole codeunits)"
            ),
            "{human}"
        );
        assert!(
            human.contains("by relation: code 0, UI navigation 1"),
            "{human}"
        );
        assert!(
            human.contains("first [local, UI navigation] 3 hops"),
            "{human}"
        );
        let v: Value =
            serde_json::from_str(&render(&roots, &[part(vec![nav.clone()])], opts(true)).text)
                .unwrap();
        assert_eq!(
            v["result"]["selection"]["byRelation"],
            json!({"code": 0, "UI navigation": 1}),
            "{v:#}"
        );
        let mixed = render(&roots, &[part(vec![nav, code])], opts(false)).text;
        assert!(
            mixed.contains(
                "answer: run first (app \"T\"): 1 test by code calls (codeunits 50002; a \
                 superset: whole codeunits); 1 more by UI navigation only in 1 codeunit (the \
                 first page each path opens:"
            ),
            "{mixed}"
        );
    }

    /// Round 2 G11: under a cap the returned tests spread over the changed
    /// routines. Hand-stated: routine r1 has three near tests, r2 one far
    /// one; a cap of 2 returns one test per routine, not r1's two nearest.
    /// A test nearest to both routines (t0, reaching r1 and r2) is taken
    /// once, for r1, and r2 still gets its own. The run line describes the
    /// returned tests, the totals the full selection.
    #[test]
    fn a_capped_selection_spreads_over_the_changed_routines() {
        let roots = json!({
            "roots": [{"stableId": "r1", "display": "Codeunit X::A"},
                      {"stableId": "r2", "display": "Codeunit X::B"}],
            "scope": {"apps": [], "summary": "none", "complete": true},
            "workspaceTests": 4,
        });
        let test = |id: &str, cu: i64, hops: u64, reaches: Value| {
            json!({"stableId": id, "codeunitId": cu, "codeunit": format!("T{cu}"),
                "procedure": id, "tier": "local", "hops": hops, "reaches": reaches,
                "display": format!("Codeunit T{cu}::{id}"),
                "path": [format!("Codeunit T{cu}::{id}"), "Codeunit X::A"]})
        };
        let opts = RenderOpts {
            tier: TierPick::Local,
            max_tests: Some(2),
            json: true,
            surface: Default::default(),
            single_app: false,
            schema: 2,
        };
        let part = |tests: Vec<Value>| Part {
            app: json!({"name": "T", "root": "t"}),
            result: Ok(json!({"roots": [{"stableId": "r1", "status": "reached"},
                                        {"stableId": "r2", "status": "reached"}],
                              "tests": tests})),
        };
        let returned = |tests: Vec<Value>| -> (Vec<String>, Value) {
            let v: Value =
                serde_json::from_str(&render(&roots, &[part(tests)], opts).text).unwrap();
            let ids = v["runFirst"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["stableId"].as_str().unwrap().to_string())
                .collect();
            (ids, v)
        };
        let base = vec![
            test("t1", 50001, 1, json!("r1")),
            test("t2", 50002, 2, json!("r1")),
            test("t3", 50003, 3, json!("r1")),
            test("t4", 50004, 4, json!("r2")),
        ];
        let (ids, v) = returned(base.clone());
        assert_eq!(ids, ["t1", "t4"], "{v:#}");
        assert_eq!(v["runFirstTotal"], 4, "{v:#}");
        let line = v["runFirstLine"].as_str().unwrap();
        assert!(
            line.contains("codeunits 50001|50004")
                && line.contains("for the 2 returned tests (4 selected in all)"),
            "{line}"
        );
        let mut shared = base;
        shared.insert(0, test("t0", 50000, 0, json!(["r1", "r2"])));
        let (ids, v) = returned(shared);
        assert_eq!(ids, ["t0", "t4"], "t0 counts once: {v:#}");
        // The CDO shape (c21): the walk attributes every test to one root;
        // r2's own nearest test, from the per-root search, still counts as
        // reaching r2.
        let one_root = vec![
            test("t1", 50001, 1, json!("r1")),
            test("t2", 50002, 2, json!("r1")),
            test("t4", 50004, 4, json!("r1")),
        ];
        let part = Part {
            app: json!({"name": "T", "root": "t"}),
            result: Ok(json!({"roots": [{"stableId": "r1", "status": "reached"},
                                        {"stableId": "r2", "status": "reached",
                                         "nearest": "Codeunit T50004::t4",
                                         "nearestTier": "local", "nearestHops": 4}],
                              "tests": one_root})),
        };
        let v: Value = serde_json::from_str(&render(&roots, &[part], opts).text).unwrap();
        let ids: Vec<&str> = v["runFirst"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["stableId"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["t1", "t4"], "r2's nearest test: {v:#}");
    }

    /// Round-3 c21: under a cap each changed routine takes its nearest test by
    /// THAT test's path to the routine (code before navigation), not by the
    /// test's own best path. Hand-stated `reachesAll`: `x` is a code test
    /// (its path to r3 is code) that reaches r2 only by UI navigation; `y` is
    /// a navigation test (its only path to r1 opens a page) that reaches r2
    /// by code, in more hops; `t1` reaches r1 only. A cap of 2: r1 takes
    /// `t1`, r2 takes `y`, never `x`. Every returned row lists every routine
    /// its test reaches, with its hops, and the routines it reaches only by
    /// navigation. The summary's run target is the returned rows' codeunits.
    ///
    /// DISCRIMINATION (2026-11-07): ranking r2's candidates by the global
    /// rank (the `reach_key` relation, tier and hops replaced by the test's
    /// own) returns `x`: fails "r2 takes y".
    #[test]
    fn a_capped_selection_takes_each_routines_code_test_first() {
        let roots = json!({
            "roots": [{"stableId": "r1", "display": "Codeunit X::A"},
                      {"stableId": "r2", "display": "Codeunit X::B"},
                      {"stableId": "r3", "display": "Codeunit X::C"}],
            "scope": {"apps": [], "summary": "none", "complete": true},
            "workspaceTests": 3,
        });
        let reach = |id: &str, hops: u64, rel: &str| json!({"stableId": id, "tier": "local", "hops": hops, "relation": rel});
        let t1 = json!({"stableId": "t1", "codeunitId": 50001, "codeunit": "T1",
            "procedure": "t1", "tier": "local", "hops": 1, "reaches": "r1",
            "reachesAll": [reach("r1", 1, "code")],
            "display": "Codeunit T1::t1", "path": ["Codeunit T1::t1", "Codeunit X::A"]});
        let x = json!({"stableId": "x", "codeunitId": 50002, "codeunit": "T2",
            "procedure": "x", "tier": "local", "hops": 1, "reaches": "r3",
            "reachesAll": [reach("r2", 2, "UI navigation"), reach("r3", 1, "code")],
            "display": "Codeunit T2::x", "path": ["Codeunit T2::x", "Codeunit X::C"]});
        let y = json!({"stableId": "y", "codeunitId": 50003, "codeunit": "T3",
            "procedure": "y", "tier": "local", "hops": 2, "reaches": "r1",
            "reachesAll": [reach("r1", 2, "UI navigation"), reach("r2", 6, "code")],
            "display": "Codeunit T3::y",
            "path": ["Codeunit T3::y", "Page Card", "Codeunit X::A"]});
        let part = Part {
            app: json!({"name": "T", "root": "t"}),
            result: Ok(json!({"roots": [{"stableId": "r1", "status": "reached"},
                                        {"stableId": "r2", "status": "reached"},
                                        {"stableId": "r3", "status": "reached"}],
                              "tests": [t1, x, y], "reachesComplete": true})),
        };
        let r = render(
            &roots,
            &[part],
            RenderOpts {
                tier: TierPick::Local,
                max_tests: Some(2),
                json: true,
                surface: Default::default(),
                single_app: false,
                schema: 2,
            },
        );
        let v: Value = serde_json::from_str(&r.text).unwrap();
        let ids: Vec<&str> = v["runFirst"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["stableId"].as_str().unwrap())
            .collect();
        // Precondition: in the global rank `x` (code) is ahead of `y`.
        assert!(!is_navigation_hop("Codeunit X::C"));
        assert_eq!(ids, ["t1", "y"], "r2 takes y: {v:#}");
        let y_row = &v["runFirst"][1];
        assert_eq!(y_row["reaches"], json!(["r1", "r2"]), "{y_row:#}");
        assert_eq!(y_row["reachesHops"], json!([2, 6]), "{y_row:#}");
        assert_eq!(y_row["reachesByNavigationOnly"], json!(["r1"]), "{y_row:#}");
        assert_eq!(v["result"]["selection"]["reachesComplete"], true, "{v:#}");
        assert_eq!(
            r.summary["runTarget"]["codeunits"],
            json!(["50001", "50003"]),
            "{:#}",
            r.summary
        );
    }

    /// Round-3 B1 (astra): under a cap the summary's run target is the
    /// RETURNED tests' codeunits (a whole-codeunit superset of them), and the
    /// full selection's codeunits are a field of their own. Hand-stated: four
    /// tests in four codeunits over two routines; a cap of 2 returns t1 and
    /// t4, so the dropped tests' codeunits 50002 and 50003 are not in the run
    /// target.
    ///
    /// DISCRIMINATION (2026-11-07): `runTarget.codeunits` built from the full
    /// selection again (`codeunit_ids` for `returned_codeunits`) fails the
    /// first assert; restored, it passes.
    #[test]
    fn a_capped_run_target_is_the_returned_tests_codeunits() {
        let roots = json!({
            "roots": [{"stableId": "r1", "display": "Codeunit X::A"},
                      {"stableId": "r2", "display": "Codeunit X::B"}],
            "scope": {"apps": [], "summary": "none", "complete": true},
            "workspaceTests": 4,
        });
        let test = |id: &str, cu: i64, hops: u64, reaches: &str| {
            json!({"stableId": id, "codeunitId": cu, "codeunit": format!("T{cu}"),
                "procedure": id, "tier": "local", "hops": hops, "reaches": reaches,
                "display": format!("Codeunit T{cu}::{id}"),
                "path": [format!("Codeunit T{cu}::{id}"), "Codeunit X::A"]})
        };
        let part = Part {
            app: json!({"name": "T", "root": "t"}),
            result: Ok(json!({"roots": [{"stableId": "r1", "status": "reached"},
                                        {"stableId": "r2", "status": "reached"}],
                              "tests": [test("t1", 50001, 1, "r1"), test("t2", 50002, 2, "r1"),
                                        test("t3", 50003, 3, "r1"), test("t4", 50004, 4, "r2")]})),
        };
        let r = render(
            &roots,
            &[part],
            RenderOpts {
                tier: TierPick::Local,
                max_tests: Some(2),
                json: false,
                surface: Default::default(),
                single_app: false,
                schema: 2,
            },
        );
        let returned: Vec<&str> = r.summary["selectedTests"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["stableId"].as_str().unwrap())
            .collect();
        assert_eq!(returned, ["t1", "t4"], "precondition: {:#}", r.summary);
        assert_eq!(
            r.summary["runTarget"]["codeunits"],
            json!(["50001", "50004"]),
            "{:#}",
            r.summary
        );
        assert_eq!(r.summary["runTarget"]["supersetOf"], "returnedTests");
        assert_eq!(
            r.summary["selectionRunTarget"]["codeunits"],
            json!(["50001", "50002", "50003", "50004"]),
            "{:#}",
            r.summary
        );
        assert_eq!(r.summary["selectionRunTarget"]["tests"], 4);
    }

    /// The parts of the schema 3 tests: three changed routines (r2 with a
    /// selector that is not its display), a code test reaching r1 and r2
    /// (r2 by UI navigation), a navigation test reaching r1 as a candidate,
    /// a test with no `reachesAll` (its label only); `r3` past the reach
    /// limit (`notExpanded`, `reachesComplete: false`) when `partial`.
    fn v3_parts(partial: bool, with_tests: bool) -> (Value, Vec<Part>) {
        let roots = json!({
            "roots": [{"stableId": "r1", "display": "Codeunit X::A", "selector": "Codeunit X::A"},
                      {"stableId": "r2", "display": "Codeunit X::B(Integer)",
                       "selector": "11111111-0000-0000-0000-000000000000:Codeunit:1#b"},
                      {"stableId": "r3", "display": "Codeunit X::C", "selector": "Codeunit X::C"}],
            "scope": {"apps": [], "summary": "none", "complete": true},
            "workspaceTests": 3,
        });
        let reach = |id: &str, hops: u64, rel: &str| json!({"stableId": id, "tier": "local", "hops": hops, "relation": rel});
        let mut cand = reach("r1", 3, "UI navigation");
        cand["candidate"] = json!("runtime-editable");
        let code = json!({"stableId": "t1", "codeunitId": 50001, "codeunit": "T1",
            "procedure": "Code", "tier": "local", "hops": 1, "reaches": "r1",
            "reachesAll": [reach("r1", 1, "code"), reach("r2", 4, "UI navigation")],
            "display": "Codeunit T1::Code", "path": ["Codeunit T1::Code", "Codeunit X::A"]});
        let nav = json!({"stableId": "t2", "codeunitId": 50002, "codeunit": "T2",
            "procedure": "Nav", "tier": "local", "hops": 3, "reaches": "r1",
            "reachesAll": [cand], "pathCandidate": "runtime-editable",
            "display": "Codeunit T2::Nav",
            "path": ["Codeunit T2::Nav", "Page Card", "Table Rec", "Codeunit X::A"]});
        let label = json!({"stableId": "t3", "codeunitId": 50003, "codeunit": "T3",
            "procedure": "Label", "tier": "local", "hops": 2, "reaches": "r3",
            "display": "Codeunit T3::Label",
            "path": ["Codeunit T3::Label", "Codeunit X::H", "Codeunit X::C"]});
        let tests = if with_tests {
            vec![code, nav, label]
        } else {
            Vec::new()
        };
        let part = Part {
            app: json!({"name": "T", "root": "t"}),
            result: Ok(json!({
                "roots": [{"stableId": "r1", "status": if with_tests { "reached" } else { "no-known-path" },
                           "nearest": "Codeunit T2::Nav", "nearestTier": "local",
                           "nearestHops": 3, "nearestRelation": "UI navigation",
                           "nearestCandidate": "runtime-editable"},
                          {"stableId": "r2", "status": "reached"},
                          {"stableId": "r3", "status": "reached"}],
                "tests": tests,
                "reachesComplete": !partial,
                "reachLimit": 2,
                "notExpanded": if partial { json!(["r3"]) } else { json!([]) },
            })),
        };
        (roots, vec![part])
    }

    fn render_v(roots: &Value, parts: &[Part], schema: u32, json: bool) -> Rendered {
        render(
            roots,
            parts,
            RenderOpts {
                tier: TierPick::Local,
                max_tests: None,
                json,
                surface: Default::default(),
                single_app: false,
                schema,
            },
        )
    }

    /// ENG-331: a selection that falls back never has the header "analysis complete".
    ///
    /// Discrimination: one reason without its header words fails this.
    #[test]
    fn every_fallback_reason_makes_the_header_partial() {
        let roots = json!({
            "roots": [{"stableId": "r1", "display": "Codeunit X::A"}],
            "scope": {"apps": [{"name": "T"}], "summary": "one", "complete": true},
            "workspaceTests": 3,
        });
        let text = |extra: Value, scope: bool| {
            let mut result = json!({"roots": [{"stableId": "r1", "status": "no-known-path"}],
                                    "tests": [], "reachesComplete": true});
            result
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            let mut roots = roots.clone();
            if !scope {
                roots["workspaceTests"] = json!(0);
                roots["scope"]["apps"] = json!([]);
            }
            let part = Part {
                app: json!({"name": "T", "root": "t"}),
                result: Ok(result),
            };
            render_v(&roots, &[part], 3, false).text
        };
        let full = text(json!({}), true);
        assert!(full.contains("analysis complete"), "control: {full}");
        // Every row is judged, so one failing run names all the reasons that are lost.
        let mut wrong = Vec::new();
        for (extra, scope, words) in [
            (
                json!({"universalHub": true}),
                true,
                "a cone reaches the universal hub",
            ),
            (
                json!({"hidden": [{"selectionRelevant": true, "class": "webhook"}]}),
                true,
                "1 node with a way to run no edge shows",
            ),
            (
                json!({"unresolvedTestCalls": 2}),
                true,
                "2 test calls unresolved",
            ),
            (json!({}), false, "no test code considered"),
            (
                json!({"tests": [{"tier": "onlyOpen", "display": "Codeunit T::A", "hops": 2,
                                  "path": ["Codeunit T::A", "Codeunit X::A"]}]}),
                true,
                "1 test left out",
            ),
        ] {
            let t = text(extra, scope);
            if !t.contains(&format!("analysis partial ({words})")) {
                wrong.push(format!("{words}: {t}"));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
    }

    /// Output validation r3 T1: the schema 3 shape — keyed `changed[]`, one
    /// `reaches` object per reached changed routine (code when any path is
    /// code; the candidate step kept), a selector on every run-first row and
    /// on a changed routine whose display is not one, `nearest.candidate`,
    /// the reach limit and the routines past it; each `reaches` object on
    /// one line. Schema 2's fields `reachesHops` and
    /// `reachesByNavigationOnly` are gone.
    #[test]
    fn schema_3_keys_changed_routines_and_prints_one_reach_per_line() {
        let (roots, parts) = v3_parts(true, true);
        let r = render_v(&roots, &parts, 3, true);
        let v: Value = serde_json::from_str(&r.text).unwrap();
        assert_eq!(v["version"], 3);
        let keys: Vec<&str> = v["changed"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["key"].as_str().unwrap())
            .collect();
        assert_eq!(keys, ["c:1", "c:2", "c:3"]);
        assert!(v["changed"][0].get("selector").is_none(), "{v:#}");
        assert_eq!(
            v["changed"][1]["selector"],
            "11111111-0000-0000-0000-000000000000:Codeunit:1#b"
        );
        assert_eq!(v["changed"][0]["nearest"]["candidate"], "runtime-editable");
        let row = |p: &str| {
            v["runFirst"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["procedure"] == p)
                .cloned()
                .unwrap()
        };
        assert_eq!(
            row("Code")["reaches"],
            json!([{"changed": "c:1", "hops": 1, "relation": "code"},
                   {"changed": "c:2", "hops": 4, "relation": "UI navigation"}])
        );
        assert_eq!(
            row("Nav")["reaches"],
            json!([{"changed": "c:1", "hops": 3, "relation": "UI navigation",
                    "candidate": "runtime-editable"}])
        );
        assert_eq!(row("Code")["selector"], "Codeunit T1::Code");
        for t in v["runFirst"].as_array().unwrap() {
            assert!(t.get("reachesHops").is_none() && t.get("reachesByNavigationOnly").is_none());
        }
        assert_eq!(v["result"]["selection"]["reachesComplete"], false);
        assert_eq!(v["result"]["selection"]["notExpanded"], json!(["c:3"]));
        assert_eq!(v["result"]["selection"]["reachLimit"], 2);
        assert!(
            r.text
                .contains("        {\"changed\": \"c:1\", \"hops\": 1, \"relation\": \"code\"},\n"),
            "{}",
            r.text
        );
        // Every other part is serde_json's pretty form.
        let mut no_reach = v.clone();
        for t in no_reach["runFirst"].as_array_mut().unwrap() {
            t.as_object_mut().unwrap().remove("reaches");
        }
        assert_eq!(
            pretty_v3(&no_reach),
            serde_json::to_string_pretty(&no_reach).unwrap()
        );
        // The summary rows' selectors (schema 3 only).
        assert_eq!(
            r.summary["selectedTests"][0]["selector"],
            "Codeunit T1::Code"
        );
        let r2 = render_v(&roots, &parts, 2, true);
        assert!(r2.summary["selectedTests"][0].get("selector").is_none());
    }

    /// Output validation r3 T1, the exact 3 → 2 rebuild: [`v2_of_v3`] of the
    /// schema 3 document equals the version 2 document of the same input —
    /// mixed code / navigation / candidate reaches, a row with its label
    /// only, a partial inventory (`reachesComplete: false`, `notExpanded`),
    /// a non-trivial changed set (three routines, one with a selector), and
    /// an empty result.
    ///
    /// DISCRIMINATION (2026-11-08): the rebuild keeping each `reaches` key
    /// (`id` returning the key instead of the stable id) fails at the first
    /// case; writing `reachesByNavigationOnly` even when empty fails there
    /// too (the `Label` row has no navigation reach).
    #[test]
    fn schema_2_is_rebuilt_exactly_from_schema_3() {
        for (partial, with_tests) in [(true, true), (false, true), (false, false)] {
            let (roots, parts) = v3_parts(partial, with_tests);
            let v3: Value = serde_json::from_str(&render_v(&roots, &parts, 3, true).text).unwrap();
            let v2: Value = serde_json::from_str(&render_v(&roots, &parts, 2, true).text).unwrap();
            assert_eq!(v2_of_v3(v3), v2, "partial {partial}, tests {with_tests}");
        }
        // Precondition: a version 2 row without navigation reaches has no
        // `reachesByNavigationOnly` (absent, not empty).
        let (roots, parts) = v3_parts(false, true);
        let v2: Value = serde_json::from_str(&render_v(&roots, &parts, 2, true).text).unwrap();
        let label = v2["runFirst"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["procedure"] == "Label")
            .cloned()
            .unwrap();
        assert!(label.get("reachesByNavigationOnly").is_none(), "{label:#}");
    }

    /// Output validation r3 L3, L4 in the human text: a candidate path is
    /// `UI navigation (candidate)`; the routines past the reach limit are
    /// named with the limit, and the header's limits say the reach is
    /// incomplete.
    #[test]
    fn human_text_names_candidates_and_routines_not_expanded() {
        let (roots, parts) = v3_parts(true, true);
        let text = render_v(&roots, &parts, 3, false).text;
        assert!(
            text.contains("first [local, UI navigation (candidate)] 3 hops"),
            "{text}"
        );
        assert!(
            text.contains(
                "reach per changed routine: limit 2 routines; not expanded: Codeunit X::C"
            ),
            "{text}"
        );
        assert!(
            text.contains("computed for the first 2 changed routines only (1 not expanded)"),
            "{text}"
        );
        let (roots, parts) = v3_parts(false, false);
        let text = render_v(&roots, &parts, 3, false).text;
        assert!(
            text.contains("nearest [local, UI navigation (candidate)]: Codeunit T2::Nav"),
            "{text}"
        );
    }

    /// The parts of the r3 §7 B1 count tests: one changed routine `r1` and
    /// five tests in four codeunits, every precondition stated:
    /// - `Code` (50001): a code reach, a code path;
    /// - `Both` (50002): a code reach (5 hops) and a SHORTER printed path
    ///   (3 hops) that opens a page, with the code path kept (`codePath`);
    /// - `NoKept` (50002): a code reach whose code path was not kept (no
    ///   `codePath`), its printed path opening a page;
    /// - `Nav` (50003), `Nav2` (50004): UI-navigation reaches only.
    ///
    /// `partial`: the part's reach inventory is incomplete (`reachesComplete:
    /// false`, `r9` not expanded).
    fn b1_parts(partial: bool) -> (Value, Vec<Part>) {
        let roots = json!({
            "roots": [{"stableId": "r1", "display": "Codeunit X::A"}],
            "scope": {"apps": [], "summary": "none", "complete": true},
            "workspaceTests": 5,
        });
        let reach = |hops: u64, rel: &str| json!([{"stableId": "r1", "tier": "local", "hops": hops, "relation": rel}]);
        let test = |id: &str, cu: i64, hops: u64, reaches: Value, path: Vec<&str>| {
            json!({"stableId": id, "codeunitId": cu, "codeunit": format!("T{cu}"),
                "procedure": id, "tier": "local", "hops": hops, "reaches": "r1",
                "reachesAll": reaches, "display": format!("Codeunit T{cu}::{id}"),
                "path": path})
        };
        let code = test(
            "Code",
            50001,
            2,
            reach(2, "code"),
            vec!["Codeunit T50001::Code", "Codeunit X::H", "Codeunit X::A"],
        );
        let mut both = test(
            "Both",
            50002,
            3,
            reach(5, "code"),
            vec![
                "Codeunit T50002::Both",
                "Page Card",
                "Codeunit X::G",
                "Codeunit X::A",
            ],
        );
        both["codePath"] = json!([
            "Codeunit T50002::Both",
            "Codeunit X::H1",
            "Codeunit X::H2",
            "Codeunit X::H3",
            "Codeunit X::H4",
            "Codeunit X::A"
        ]);
        both["codePathTier"] = json!("local");
        both["codePathHops"] = json!(5);
        let no_kept = test(
            "NoKept",
            50002,
            3,
            reach(4, "code"),
            vec![
                "Codeunit T50002::NoKept",
                "Page Card",
                "Codeunit X::G",
                "Codeunit X::A",
            ],
        );
        let nav = test(
            "Nav",
            50003,
            3,
            reach(3, "UI navigation"),
            vec![
                "Codeunit T50003::Nav",
                "Page Card",
                "Codeunit X::G",
                "Codeunit X::A",
            ],
        );
        let nav2 = test(
            "Nav2",
            50004,
            3,
            reach(3, "UI navigation"),
            vec![
                "Codeunit T50004::Nav2",
                "Page List",
                "Codeunit X::G",
                "Codeunit X::A",
            ],
        );
        let part = Part {
            app: json!({"name": "T", "root": "t"}),
            result: Ok(json!({
                "roots": [{"stableId": "r1", "status": "reached"}],
                "tests": [nav, no_kept, code, nav2, both],
                "reachesComplete": !partial,
                "reachLimit": 1,
                "notExpanded": if partial { json!(["r9"]) } else { json!([]) },
            })),
        };
        (roots, vec![part])
    }

    /// ENG-1205: a test that the default leaves out for its way through dependency code is missing too,
    /// be that way known or only possible.
    #[test]
    fn a_test_left_out_through_a_dependency_makes_the_selection_maybe_incomplete() {
        for (possible, how, mark) in [
            (true, "over a call that is not decided", POSSIBLE),
            (false, "through dependency code", ""),
        ] {
            let (roots, mut parts) = b1_parts(false);
            let part = parts[0].result.as_mut().unwrap();
            let code = &mut part["tests"][2];
            assert_eq!(code["procedure"], "Code");
            code["tier"] = json!("throughDependency");
            let mut want = json!([{"reason": "tests-left-out", "count": 1, "detail": format!(
                "1 test may reach the change {how} (first: {mark}Codeunit T50001::Code); --tier all adds them"
            )}]);
            if possible {
                code["pathPossible"] = json!([1]);
                want[0]["possible"] = json!(1);
            }
            let v: Value = serde_json::from_str(&render_v(&roots, &parts, 3, true).text).unwrap();
            assert_eq!(v["requiredFallback"], want, "{v:#}");
            assert_eq!(v["runFirst"].as_array().unwrap().len(), 4, "{v:#}");
        }
    }

    /// Output validation r3 §7 B1 (Fable's review condition): every count
    /// built from a test's relation equals the sum over the rows' own
    /// `relation` — the headline numbers, `by relation:`, `byRelation`, the
    /// summary rows and the per-codeunit tags (a codeunit's tag is `code`
    /// exactly when one of its rows is) — never a second computation over
    /// shortest paths. Fixtures (`b1_parts`): a shorter navigation path with a
    /// longer code path (`Both`), and a code test whose code path was not kept
    /// (`NoKept`): its relation stays `code`, its printed path carries its own
    /// tag in the human text and in JSON (`pathRelation`).
    ///
    /// DISCRIMINATION (2026-11-08): (1) the headline's and `byRelation`'s
    /// split taken from the printed path (`by_relation` filtering on
    /// the path's relation) fails "byRelation is the rows' sum (schema 1)";
    /// (2) the not-kept path's tag removed ([`Test::line`]'s second arm
    /// labelled `path: `) fails "the path carries its own tag"; (3) the rank
    /// key's code-path-shown element made constant fails "a code path first"
    /// (NoKept's tagged UI path heads codeunit 50002). Each restored, it
    /// passes.
    #[test]
    fn every_relation_count_is_the_sum_over_the_rows() {
        let (roots, parts) = b1_parts(false);
        for schema in [1, 2, 3] {
            let r = render_v(&roots, &parts, schema, true);
            let v: Value = serde_json::from_str(&r.text).unwrap();
            let rows = v["runFirst"].as_array().unwrap();
            assert_eq!(rows.len(), 5, "{v:#}");
            let count = |rel: &str| rows.iter().filter(|t| t["relation"] == rel).count();
            // Preconditions, hand-stated: Both and NoKept print a path that
            // opens a page and count as code.
            let row = |p: &str| rows.iter().find(|t| t["procedure"] == p).unwrap();
            for p in ["Both", "NoKept"] {
                assert_eq!(row(p)["relation"], "code", "{p} (schema {schema}): {v:#}");
                assert_eq!(
                    row(p)["pathRelation"],
                    "UI navigation",
                    "the path carries its own tag in JSON ({p}, schema {schema}): {v:#}"
                );
            }
            assert!(row("NoKept").get("codePath").is_none(), "{v:#}");
            assert_eq!(row("Both")["codePathHops"], 5, "{v:#}");
            assert_eq!((count("code"), count("UI navigation")), (3, 2), "{v:#}");
            assert_eq!(
                v["result"]["selection"]["byRelation"],
                json!({"code": count("code"), "UI navigation": count("UI navigation")}),
                "byRelation is the rows' sum (schema {schema}): {v:#}"
            );
            let summary_rel: Vec<&Value> = r.summary["selectedTests"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| &t["relation"])
                .collect();
            let row_rel: Vec<&Value> = rows.iter().map(|t| &t["relation"]).collect();
            assert_eq!(summary_rel, row_rel, "the summary rows (schema {schema})");
        }
        let v: Value = serde_json::from_str(&render_v(&roots, &parts, 3, true).text).unwrap();
        let rows = v["runFirst"].as_array().unwrap();
        let human = render_v(&roots, &parts, 3, false).text;
        let codes = rows.iter().filter(|t| t["relation"] == "code").count();
        let navs = rows.len() - codes;
        let nav_codeunits: std::collections::BTreeSet<i64> = rows
            .iter()
            .filter(|t| t["relation"] != "code")
            .filter_map(|t| t["codeunitId"].as_i64())
            .collect();
        assert!(
            human.contains(&format!(
                "{codes} tests by code calls (codeunits 50001|50002;"
            )) && human.contains(&format!(
                "; {navs} more by UI navigation only in {} codeunits (",
                nav_codeunits.len()
            )),
            "the headline numbers are the rows' sum: {human}"
        );
        assert!(
            human.contains(&format!("by relation: code {codes}, UI navigation {navs}")),
            "{human}"
        );
        // Per codeunit: the tag is `code` exactly when one of its rows is.
        let mut groups = 0;
        for l in human.lines().filter(|l| l.contains("; first [")) {
            let id: i64 = l
                .trim_start()
                .strip_prefix("Codeunit ")
                .and_then(|r| r.split(' ').next())
                .and_then(|n| n.parse().ok())
                .unwrap_or_else(|| panic!("a group line: {l}"));
            let any_code = rows
                .iter()
                .any(|t| t["codeunitId"] == id && t["relation"] == "code");
            let tag = if any_code { "code" } else { "UI navigation" };
            assert!(
                l.contains(&format!("first [local, {tag}]")),
                "codeunit {id}'s tag: {l}\n{human}"
            );
            groups += 1;
        }
        assert_eq!(groups, 4, "{human}");
        // NoKept's path, shown alone, carries its own tag.
        let (roots1, parts1) = {
            let (r, mut p) = b1_parts(false);
            if let Ok(Value::Object(m)) = &mut p[0].result {
                let tests = m["tests"].as_array().unwrap().clone();
                m.insert(
                    "tests".into(),
                    json!(
                        tests
                            .into_iter()
                            .filter(|t| t["procedure"] == "NoKept")
                            .collect::<Vec<_>>()
                    ),
                );
            }
            (r, p)
        };
        let alone = render_v(&roots1, &parts1, 3, false).text;
        assert!(
            alone.contains("first [local, code] 3 hops (first: NoKept)")
                && alone.contains(
                    "path [UI navigation; the test's code path is not kept]: Page Card → \
                     Codeunit X::G → Codeunit X::A"
                ),
            "the path carries its own tag: {alone}"
        );
        // A codeunit's first path is its shortest code path when one exists:
        // Both's kept code path, before NoKept's tagged UI path.
        assert!(
            human.contains("first [local, code] 5 hops (first: Both)"),
            "a code path first: {human}"
        );
    }

    /// TLS-53: with no routine left unexpanded, a part whose reach inventory
    /// is incomplete because a routine's own walk stopped at its state budget
    /// (`reachesComplete: false`, `notExpanded` empty, `reachCut`) is still
    /// never "navigation only", and the words name the budget, not a count of
    /// unexpanded routines.
    ///
    /// DISCRIMINATION (2026-11-14): `navigation_words` without its
    /// `not_expanded == 0` arm fails "names the budget" (it says "0 changed
    /// routines not expanded").
    #[test]
    fn a_budget_cut_reach_inventory_is_never_navigation_only() {
        let (roots, mut parts) = b1_parts(true);
        if let Ok(Value::Object(m)) = &mut parts[0].result {
            m.insert("notExpanded".into(), json!([]));
            m.insert("reachCut".into(), json!(["r1"]));
        }
        let human = render_v(&roots, &parts, 3, false).text;
        assert!(
            !human.contains("navigation only"),
            "never navigation only: {human}"
        );
        assert!(
            human.contains(
                "by UI navigation on the reaches computed (reach incomplete: a changed \
                 routine's walk stopped at its state budget, so a code path may reach it)"
            ),
            "names the budget: {human}"
        );
    }

    /// Output validation r3 §7 B1, L4: an incomplete reach inventory
    /// (`reachesComplete: false`) is never reported as "navigation only" —
    /// a UI-navigation test may reach a changed routine past the limit by
    /// code calls. The counts stay the rows' own; the words name the reach
    /// as incomplete. With a complete inventory the same tests are
    /// "navigation only".
    ///
    /// DISCRIMINATION (2026-11-08): `navigation_words` ignoring the mark
    /// (always ` by UI navigation only`) fails "never navigation only";
    /// restored, passes.
    #[test]
    fn an_incomplete_reach_inventory_is_never_navigation_only() {
        let (roots, parts) = b1_parts(true);
        let human = render_v(&roots, &parts, 3, false).text;
        assert!(
            !human.contains("navigation only"),
            "never navigation only: {human}"
        );
        assert!(
            human.contains(
                "; 2 more by UI navigation on the reaches computed (reach incomplete: 1 \
                 changed routine not expanded, which a code path may reach) in 2 codeunits"
            ),
            "{human}"
        );
        let v: Value = serde_json::from_str(&render_v(&roots, &parts, 3, true).text).unwrap();
        assert_eq!(
            v["result"]["selection"]["byRelation"],
            json!({"code": 3, "UI navigation": 2}),
            "{v:#}"
        );
        assert_eq!(v["result"]["selection"]["reachesComplete"], false);
        // Only navigation tests, incomplete: the no-witness line says so too.
        let (roots, mut parts) = b1_parts(true);
        if let Ok(Value::Object(m)) = &mut parts[0].result {
            let tests = m["tests"].as_array().unwrap().clone();
            m.insert(
                "tests".into(),
                json!(
                    tests
                        .into_iter()
                        .filter(|t| t["procedure"].as_str().unwrap().starts_with("Nav"))
                        .collect::<Vec<_>>()
                ),
            );
        }
        let human = render_v(&roots, &parts, 3, false).text;
        assert!(
            !human.contains("navigation only")
                && human.contains("2 tests reach this routine by UI navigation on the reaches"),
            "{human}"
        );
        let (roots, parts) = b1_parts(false);
        let human = render_v(&roots, &parts, 3, false).text;
        assert!(
            human.contains("2 more by UI navigation only in 2 codeunits"),
            "{human}"
        );
    }
}
