//! Small random programs: the answers of `alsem tests` against a plain walk over every way.
//! The rules come from the written contract, not from the program under test.

use super::bridge::{Answer, Kind, Pick, Program, Step, ask, name, page_of};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;

const KNOWN: u8 = 0;
const POSSIBLE: u8 = 1;
const UNDECIDED: u8 = 2;
const CODE: u8 = 0;
const UI: u8 = 1;
const KIND: [&str; 2] = ["code", "UI navigation"];
const ROW_TIER: [&str; 3] = ["local", "throughDependency", "onlyOpen"];
const TEXT_TIER: [&str; 3] = ["local", "via-dependency", "via-hub"];

/// One way from a test to node `to`. The field order is the order a test counts by:
/// certainty, kind, a page that may be read-only last, then the lower tier, then the shorter way.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct Way {
    cert: u8,
    kind: u8,
    read_only: bool,
    tier: u8,
    hops: usize,
    to: usize,
}
type Ways = BTreeMap<usize, BTreeSet<Way>>;
/// The order between tests: only possible, kind, (nearest only) a page that may be read-only, tier,
/// length.
type Key = (bool, u8, bool, u8, usize);
type Seen = BTreeMap<&'static str, usize>;

fn has(p: &Program, u: usize, v: usize, step: Step) -> bool {
    p.steps.contains(&(u, v, step))
}

/// The node an answer names; None for a hub.
fn node(p: &Program, said: &Value) -> Option<usize> {
    (0..p.kinds.len()).find(|&i| said.as_str() == Some(name(p, i).as_str()))
}

fn in_dependency(p: &Program, i: usize) -> bool {
    let far = Kind::Page { dependency: true };
    let runs = |s: &(usize, usize, Step)| s.1 == i && s.2 == Step::RunsAction;
    match p.kinds[i] {
        Kind::Action => p.steps.iter().any(|s| runs(s) && p.kinds[s.0] == far),
        kind => kind == Kind::Dependency || kind == far,
    }
}

fn after(p: &Program, mut w: Way, to: usize, step: Step) -> Way {
    w.to = to;
    w.hops += if step == Step::Undecided { 2 } else { 1 };
    match step {
        Step::Possible => w.cert = w.cert.max(POSSIBLE),
        Step::Undecided => (w.cert, w.tier) = (UNDECIDED, 2),
        Step::Opens => w.kind = UI,
        Step::RunsAction => w.read_only |= p.may_be_read_only.contains(&page_of(p, to)),
        Step::Known => {}
    }
    w.tier = w.tier.max(u8::from(in_dependency(p, to)));
    w
}

fn start(to: usize) -> Way {
    let (cert, kind, tier, hops) = (KNOWN, CODE, 0, 0);
    Way {
        cert,
        kind,
        read_only: false,
        tier,
        hops,
        to,
    }
}

/// Every way on from `w` to a changed routine that visits no node twice. A way with a circle is
/// never better: without the circle it is shorter, no less certain and in no higher tier.
fn plain_walk(p: &Program, w: Way, on_way: &mut Vec<usize>, out: &mut BTreeSet<Way>) {
    if p.changed.contains(&w.to) {
        out.insert(w);
    }
    for &(from, to, step) in &p.steps {
        let known_anyway = step == Step::Possible && has(p, from, to, Step::Known);
        if from == w.to && !on_way.contains(&to) && !known_anyway {
            on_way.push(to);
            plain_walk(p, after(p, w, to, step), on_way, out);
            on_way.pop();
        }
    }
}

/// Rule 3: certainty, tier, length.
fn shown_key(w: &Way) -> (u8, u8, usize) {
    (w.cert, w.tier, w.hops)
}

fn key(w: &Way, kind: u8) -> Key {
    (w.cert == POSSIBLE, kind, false, w.tier, w.hops)
}

/// What the contract says about one selected test.
struct Expected {
    shown: Way,
    /// Per changed routine it reaches, what is said of the way it counts by ([`told`]).
    counts: Vec<(usize, Way)>,
    whole: Way,
    /// Its best code way inside the asked tiers, when no less certain than the shown way.
    code: Option<Way>,
}

/// The ways to one routine that count: those inside the asked tiers, else all of them.
fn counting(ways: &BTreeSet<Way>, c: usize, max: u8) -> Vec<Way> {
    let to_c: Vec<Way> = ways.iter().copied().filter(|w| w.to == c).collect();
    let inside: Vec<Way> = to_c.iter().copied().filter(|w| w.tier <= max).collect();
    if inside.is_empty() { to_c } else { inside }
}

/// What the answer says of the way to `c` that counts (rule 10): when that one is known and opens a page
/// that may be read-only, the best way over an established page, in any tier, if there is one.
fn told(ways: &BTreeSet<Way>, c: usize, max: u8) -> Option<Way> {
    let best = counting(ways, c, max).into_iter().min()?;
    let mut established = ways.iter().copied().collect::<Vec<_>>();
    established.retain(|w| (w.to, w.kind, w.read_only) == (c, UI, false) && w.cert != POSSIBLE);
    let established = established.into_iter().min_by_key(|w| (w.tier, w.hops));
    let asks = best.cert != POSSIBLE && best.read_only;
    Some(established.filter(|_| asks).unwrap_or(best))
}

/// None when no way is in the asked tiers (rule 1).
fn expect(p: &Program, ways: &BTreeSet<Way>, max: u8) -> Option<Expected> {
    let inside: Vec<Way> = ways.iter().copied().filter(|w| w.tier <= max).collect();
    let shown = inside.iter().copied().min_by_key(shown_key)?;
    let said = |&c: &usize| Some((c, told(ways, c, max)?));
    let counts: Vec<_> = p.changed.iter().filter_map(said).collect();
    let takes_part = |w: &Way| w.tier <= max || (w.cert, w.kind) == (KNOWN, CODE);
    let best = |&c: &usize| counting(ways, c, max).into_iter().min();
    let whole = (p.changed.iter().filter_map(best))
        .filter(takes_part)
        .min()?;
    let code = inside.into_iter().filter(|w| w.kind == CODE);
    let code = code.min_by_key(shown_key).filter(|w| w.cert <= shown.cert);
    Some(Expected {
        shown,
        counts,
        whole,
        code,
    })
}

/// The words don't say whether a test that counts as `code` but shows a page way is ordered by the
/// tier and length of the shown way or of the way it counts by. So there is one key per reading,
/// and a test must stand before another only when every reading says so.
fn before(a: &[Key], b: &[Key]) -> bool {
    a.iter().zip(b).all(|(a, b)| a < b)
}

fn list_keys(e: &Expected) -> Vec<Key> {
    vec![key(&e.shown, e.whole.kind), key(&e.whole, e.whole.kind)]
}

/// The same two readings for one changed routine.
fn routine_keys(ways: &BTreeSet<Way>, c: usize, max: u8) -> Vec<Key> {
    let Some(counts) = told(ways, c, max) else {
        return Vec::new();
    };
    let shown = counting(ways, c, max).into_iter().min_by_key(shown_key);
    let both = [Some(counts), shown].into_iter().flatten();
    both.map(|w| key(&w, counts.kind)).collect()
}

struct Case<'a> {
    seed: u64,
    pick: Pick,
    cut: Option<usize>,
    p: &'a Program,
    ways: &'a Ways,
}

impl Case<'_> {
    #[track_caller]
    fn check(&self, what: &str, ok: bool, saw: &dyn Debug) {
        let (seed, pick, cut, p) = (self.seed, self.pick, self.cut, self.p);
        let head = format!("seed {seed}, pick {pick:?}, max_tests {cut:?}");
        assert!(ok, "{head}: {what}\nsaw: {saw:?}\n{p:?}");
    }

    #[track_caller]
    fn same<T: PartialEq + Debug>(&self, what: &str, got: T, want: T) {
        let saw = format!("{got:?}, the contract says {want:?}");
        self.check(what, got == want, &saw);
    }

    /// `want` None: the key must be absent.
    #[track_caller]
    fn maybe(&self, at: &Value, key: &str, want: Option<Value>) {
        let saw = (at, "the contract says", &want);
        self.check(key, at.get(key) == want.as_ref(), &saw);
    }

    #[track_caller]
    fn field(&self, at: &Value, key: &str, want: impl Into<Value>) {
        self.maybe(at, key, Some(want.into()));
    }

    #[track_caller]
    fn flag(&self, at: &Value, possible: bool) {
        self.maybe(at, "possible", possible.then_some(Value::Bool(true)));
    }

    fn selected(&self, max: u8) -> BTreeMap<usize, Expected> {
        let one = |(&t, w): (&usize, &BTreeSet<Way>)| Some((t, expect(self.p, w, max)?));
        self.ways.iter().filter_map(one).collect()
    }

    /// The best way of every test left out when `max` is the highest asked tier (rule 2).
    fn left_out(&self, max: u8) -> Vec<Way> {
        let out = |w: &&BTreeSet<Way>| w.iter().all(|w| w.tier > max);
        let best = |w: &BTreeSet<Way>| w.iter().copied().min_by_key(shown_key);
        self.ways.values().filter(out).filter_map(best).collect()
    }

    fn unresolved_test_calls(&self) -> bool {
        let test = |i: usize| self.p.kinds[i] == Kind::Test;
        let mut steps = self.p.steps.iter();
        steps.any(|s| s.2 == Step::Undecided && test(s.0))
    }

    /// Follows a printed path over the program's own steps, and compares its marks with its
    /// possible steps.
    fn trace(&self, test: usize, path: &Value, marks: Option<&Value>) -> Way {
        let p = self.p;
        let names = path.as_array().into_iter().flatten();
        let nodes: Vec<_> = names.map(|n| node(p, n)).collect();
        self.check("path start", nodes.first() == Some(&Some(test)), path);
        let (mut w, mut possible, mut i) = (start(test), Vec::new(), 1);
        while i < nodes.len() {
            // An entry that is no node of the program is the hub of an undecided step.
            let hub = nodes[i].is_none();
            i += usize::from(hub);
            let direct = [Step::Known, Step::Opens, Step::RunsAction, Step::Possible];
            let steps = if hub {
                vec![Step::Undecided]
            } else {
                direct.to_vec()
            };
            let to = nodes.get(i).copied().flatten();
            let step = to.and_then(|to| steps.into_iter().find(|&s| has(p, w.to, to, s)));
            self.check("path follows the steps", step.is_some(), path);
            if step == Some(Step::Possible) {
                possible.push(i);
            }
            w = after(p, w, to.unwrap(), step.unwrap());
            i += 1;
        }
        self.check("path end", p.changed.contains(&w.to), path);
        let want = (!possible.is_empty()).then(|| json!(possible));
        self.same("possible steps marked", marks, want.as_ref());
        w
    }

    /// Every choice of tests a cut may keep: more than one only when tests tie or readings differ.
    fn cuts(&self, m: usize, max: u8) -> BTreeSet<BTreeSet<usize>> {
        let selected = self.selected(max);
        let mut open = vec![(self.p.changed.as_slice(), BTreeSet::<usize>::new())];
        let mut done = BTreeSet::new();
        while let Some((routines, taken)) = open.pop() {
            if taken.len() == m.min(selected.len()) {
                done.insert(taken);
                continue;
            }
            let rest = routines.get(1..).unwrap_or_default();
            let mut keys: BTreeMap<usize, Vec<Key>> = BTreeMap::new();
            for (&t, e) in selected.iter().filter(|s| !taken.contains(s.0)) {
                let k = match routines.first() {
                    // Nor do the words say whether "its way to that routine" is in the asked tiers.
                    Some(&c) => [max, 2]
                        .map(|max| routine_keys(&self.ways[&t], c, max))
                        .concat(),
                    None => list_keys(e),
                };
                if !k.is_empty() {
                    keys.insert(t, k);
                }
            }
            if keys.is_empty() {
                open.push((rest, taken));
                continue;
            }
            for (&t, k) in &keys {
                if !keys.values().any(|other| before(other, k)) {
                    let mut taken = taken.clone();
                    taken.insert(t);
                    open.push((rest, taken));
                }
            }
        }
        done
    }

    /// Compares one answer; returns the tests in the order of its rows.
    fn answer(&self, a: &Answer, max: u8, seen: &mut Seen) -> Vec<usize> {
        let (p, j, brief) = (self.p, &a.json, &a.summary);
        let selected = self.selected(max);
        let total = selected.len();
        let returned = self.cut.map_or(total, |m| m.min(total));
        let list = |at: &Value| at.as_array().cloned().unwrap_or_default();
        let rows = list(&j["runFirst"]);
        self.same("rows in runFirst", rows.len(), returned);
        self.field(j, "runFirstTotal", total);
        self.field(brief, "total", total);
        self.field(brief, "returned", returned);
        let brief_rows = list(&brief["selectedTests"]);
        self.same("rows in the summary", brief_rows.len(), returned);

        let changed = list(&j["changed"]);
        self.same("changed", changed.len(), p.changed.len());
        let mut keys = BTreeMap::new();
        for (i, &c) in p.changed.iter().enumerate() {
            // By name when the key is the name, else by the order the routines were asked in.
            let named = changed.iter().find(|e| node(p, &e["key"]) == Some(c));
            let entry = named.unwrap_or(&changed[i]);
            self.check("stableId", entry["stableId"].is_string(), entry);
            self.nearest(c, entry.get("nearest"));
            keys.insert(c, &entry["key"]);
        }

        let mut order = Vec::new();
        for (row, s) in rows.iter().zip(&brief_rows) {
            let t = node(p, &row["selector"]).filter(|t| selected.contains_key(t));
            self.check("a row's test is selected", t.is_some(), row);
            let t = t.unwrap();
            self.check("one row per test", !order.contains(&t), row);
            order.push(t);
            let e = &selected[&t];
            self.row(t, e, row, seen);

            let reaches = list(&row["reaches"]);
            self.same("reaches", reaches.len(), e.counts.len());
            for (c, w) in &e.counts {
                let r = reaches.iter().find(|r| &r["changed"] == keys[c]);
                self.check("reaches has the routine", r.is_some(), row);
                self.field(r.unwrap(), "hops", w.hops);
                self.field(r.unwrap(), "relation", KIND[w.kind as usize]);
                self.flag(r.unwrap(), w.cert == POSSIBLE);
                let read_only = w.read_only.then(|| json!("runtime-editable"));
                self.maybe(r.unwrap(), "candidate", read_only);
            }
            for old in &a.older {
                self.older(t, e, old);
            }
            self.field(s, "test", name(p, t));
            self.field(s, "tier", TEXT_TIER[e.shown.tier as usize]);
            self.field(s, "hops", e.shown.hops);
            self.field(s, "relation", KIND[e.whole.kind as usize]);
            self.flag(s, e.shown.cert == POSSIBLE);
        }
        for (i, x) in order.iter().enumerate() {
            for y in &order[i + 1..] {
                let wrong = before(&list_keys(&selected[y]), &list_keys(&selected[x]));
                self.check("order", !wrong, &(name(p, *x), name(p, *y)));
            }
        }

        let left_out = self.left_out(max).len();
        let mut want = BTreeSet::new();
        if left_out > 0 {
            want.insert("tests-left-out");
        }
        if self.unresolved_test_calls() {
            want.insert("unresolved-test-calls");
        }
        let complete = want.is_empty();
        let fallback = list(&j["requiredFallback"]);
        let reasons = fallback.iter().filter_map(|f| f["reason"].as_str());
        self.same("reasons", reasons.collect(), want);
        // What the other reason counts isn't said.
        for f in fallback.iter().filter(|f| f["reason"] == "tests-left-out") {
            self.field(f, "count", left_out);
        }
        self.field(j, "selectionComplete", complete);
        self.field(brief, "selectionComplete", complete);

        let possible = selected.values().filter(|e| e.shown.cert == POSSIBLE);
        let possible = possible.count();
        let count = (possible > 0).then(|| json!(possible));
        let selection = &j["result"]["selection"];
        self.maybe(selection, "possible", count.clone());
        self.maybe(brief, "possible", count);
        for (k, kind) in KIND.iter().enumerate() {
            let n = selected.values().filter(|e| e.whole.kind as usize == k);
            // Whether a kind without tests is 0 or absent isn't said.
            let said = selection["byRelation"][kind].as_u64().unwrap_or(0);
            self.same("byRelation", said, n.count() as u64);
        }
        // The headline counts them too.
        let words = format!("; {possible} only possible");
        let headline = brief["answer"].as_str().unwrap_or("");
        let said = headline.contains("only possible");
        let right = said == (possible > 0) && (!said || headline.contains(&words));
        self.check("headline: only possible", right, &headline);
        for line in a.human.lines() {
            let Some((_, first)) = line
                .split_once("; first [")
                .and_then(|l| l.1.split_once("(first: "))
            else {
                continue;
            };
            let procedure = first.trim_start_matches("[possible] ");
            let of = |t: &&usize| procedure.trim_end_matches(')') == format!("N{t}");
            let t = selected.keys().find(of);
            self.check("group: its first test", t.is_some(), &line);
            // It is shown by its code way when it counts by one.
            let e = &selected[t.unwrap()];
            let w = e.code.filter(|_| e.whole.kind == CODE).unwrap_or(e.shown);
            let marked = first != procedure;
            self.same("group: its mark", marked, w.cert == POSSIBLE);
        }
        self.human(&a.human, possible, complete, seen);
        self.impact(&a.impact, seen);
        order
    }

    /// A test's row in schema 1 or 2, where `reaches` is a list of ids: what the newest schema says of
    /// each routine stands in lists beside it.
    fn older(&self, t: usize, e: &Expected, answer: &Value) {
        let rows = answer["runFirst"].as_array().into_iter().flatten();
        let mut rows = rows.filter(|r| r["stableId"] == json!(name(self.p, t)));
        let row = rows.next();
        self.check(
            "older: one row",
            row.is_some() && rows.next().is_none(),
            answer,
        );
        let row = row.unwrap();
        // In the order the routines were asked in, as `Expected::counts` has them.
        let ids = |of: &dyn Fn(&Way) -> bool| -> Vec<String> {
            let some = e.counts.iter().filter(|(_, w)| of(w));
            some.map(|(c, _)| format!("changed {c}")).collect()
        };
        let list = |of: &dyn Fn(&Way) -> bool| {
            let ids = ids(of);
            (!ids.is_empty()).then(|| json!(ids))
        };
        self.field(row, "reaches", ids(&|_| true));
        let hops: Vec<usize> = e.counts.iter().map(|c| c.1.hops).collect();
        self.field(row, "reachesHops", hops);
        self.maybe(row, "reachesByNavigationOnly", list(&|w| w.kind == UI));
        self.maybe(row, "reachesOnlyPossible", list(&|w| w.cert == POSSIBLE));
        self.field(row, "relation", KIND[e.whole.kind as usize]);
        self.trace(t, &row["path"], row.get("pathPossible"));
    }

    fn row(&self, t: usize, e: &Expected, row: &Value, seen: &mut Seen) {
        let marks = row.get("pathPossible");
        let w = self.trace(t, &row["path"], marks);
        self.same("shown way", shown_key(&w), shown_key(&e.shown));
        self.field(row, "pathTier", TEXT_TIER[w.tier as usize]);
        self.field(row, "hops", w.hops);
        let class = row["class"].as_str();
        let fine = class.is_some_and(|c| (c == "possible") == (w.cert == POSSIBLE));
        self.check("class", fine, row);
        self.field(row, "relation", KIND[e.whole.kind as usize]);
        let mixed = w.cert == UNDECIDED && marks.is_some();
        see(seen, "shown: a possible and an undecided step", mixed);

        let code = e.code.filter(|_| w.kind == UI && e.whole.kind == CODE);
        see(seen, "a code way beside a shown page way", code.is_some());
        if let Some(code) = code {
            let w = self.trace(t, &row["codePath"], row.get("codePathPossible"));
            self.same("codePath opens no page", w.kind, CODE);
            self.same("codePath", shown_key(&w), shown_key(&code));
            self.field(row, "codePathTier", TEXT_TIER[w.tier as usize]);
            self.field(row, "codePathHops", w.hops);
        } else {
            for k in ["", "Tier", "Hops", "Possible"] {
                self.maybe(row, &format!("codePath{k}"), None);
            }
        }
    }

    /// Rule 7: over all tiers, whatever was asked.
    fn nearest(&self, c: usize, got: Option<&Value>) {
        let mut fine = BTreeSet::new();
        for reading in 0..2 {
            let one = |(&t, w): (&usize, &BTreeSet<Way>)| {
                let mut k = *routine_keys(w, c, 2).get(reading)?;
                k.2 = told(w, c, 2)?.read_only;
                Some((k, t))
            };
            let all: Vec<(Key, usize)> = self.ways.iter().filter_map(one).collect();
            let best = all.iter().map(|k| k.0).min();
            fine.extend(all.into_iter().filter(|k| Some(k.0) == best));
        }
        self.check("a nearest test", got.is_some() != fine.is_empty(), &fine);
        let Some(got) = got else { return };
        let at = |words: &[&str], key: &str| words.iter().position(|w| got[key] == **w);
        // Which of the two spellings the tier has here isn't said.
        let tier = at(&ROW_TIER, "tier").or(at(&TEXT_TIER, "tier"));
        let possible = got["possible"] == json!(true);
        self.flag(got, possible);
        let (kind, test) = (at(&KIND, "relation"), node(self.p, &got["test"]));
        let says = |&((only, k, _, t, hops), who): &(Key, usize)| {
            (only, Some(k as usize), Some(t as usize)) == (possible, kind, tier)
                && (Some(who), json!(hops)) == (test, got["hops"].clone())
        };
        self.check("nearest", fine.iter().any(says), &(got, &fine));
    }

    fn human(&self, text: &str, possible: usize, complete: bool, seen: &mut Seen) {
        let p = self.p;
        let digit = |c: char| c.is_ascii_digit();
        let tail = |s: &str| s.trim_start_matches(digit).starts_with(" only possible");
        let said = text.split("; ").skip(1).any(tail);
        self.same("human: only possible", said, possible > 0);
        let right = text.contains(&format!("; {possible} only possible"));
        self.check("human: how many only possible", right || !said, &text);
        let says = text.lines().any(|l| l.trim() == "selection complete");
        self.check("human: complete", complete || !says, &text);
        see(seen, "human says selection complete", says);
        let marks = text.contains("[possible] ");
        see(seen, "human marks a possible step", marks);

        let only_possible = |w: &Way| w.cert == POSSIBLE;
        // The first of the left-out tests is named: marked when its best way is a possible one.
        let first = text.split_once(" may reach the change ");
        if let Some((_, first)) = first.and_then(|(_, t)| t.split_once("(first: ")) {
            let marked = first.starts_with("[possible] ");
            let first = first.trim_start_matches("[possible] ");
            let test = self.ways.keys().find(|&&t| {
                let rest = first.strip_prefix(name(p, t).as_str());
                rest.is_some_and(|r| r.starts_with(')'))
            });
            self.check("human: the first left-out test", test.is_some(), &text);
            let best = self.ways[test.unwrap()].iter().min_by_key(|w| shown_key(w));
            let possible = best.is_some_and(only_possible);
            self.same("human: its mark", marked, possible);
            see(seen, "a left-out test named as possible", possible);
        }
        // Which paths are printed, and how, isn't said. So: a marked name is one that a possible
        // step leads to, and no possible step stands unmarked behind a usual arrow.
        let mut steps = p.steps.clone();
        steps.retain(|s| s.2 == Step::Possible && !has(p, s.0, s.1, Step::Known));
        for marked in text.split("[possible] ").skip(1) {
            // Or a test that the text names with a possible way (rule 5).
            let named =
                |t: usize| marked.starts_with(&name(p, t)) || marked.starts_with(&format!("N{t})"));
            let test = (self.ways.iter()).any(|(&t, w)| named(t) && w.iter().any(only_possible));
            let fine = test || steps.iter().any(|s| marked.starts_with(&name(p, s.1)));
            self.check("human: a wrong mark", fine, &text);
        }
        for (from, to, _) in &steps {
            for arrow in ["->", ">", "→"] {
                let step = format!("{} {arrow} {}", name(p, *from), name(p, *to));
                let longer_name = |rest: &str| rest.starts_with(char::is_alphanumeric);
                let fine = text.split(&step).skip(1).all(longer_name);
                self.check("human: a missing mark", fine, &(step, text));
            }
        }
    }

    /// One line for the local tiers, whatever was picked.
    fn impact(&self, text: &str, seen: &mut Seen) {
        self.check("impact: one line", !text.trim().contains('\n'), &text);
        let left_out = self.left_out(0);
        let count = |tier: u8| left_out.iter().filter(|w| w.tier == tier).count();
        let (dependency, hub) = (count(1), count(2));
        let possible = left_out.iter().filter(|w| w.cert == POSSIBLE).count();
        let more = if possible > 0 {
            format!(", {possible} only possible")
        } else {
            String::new()
        };
        let open = "via dependency code (";
        let words = format!("{open}{dependency}{more})");
        let said = if dependency > 0 {
            text.contains(&words)
        } else {
            !text.contains(open)
        };
        self.check("impact: via dependency", said, &(text, &words));
        let open = "over a call that is not decided (";
        let over = format!("{open}{hub})");
        let said = if hub > 0 {
            text.contains(&over)
        } else {
            !text.contains(open)
        };
        self.check("impact: not decided", said, &(text, &over));

        let rest = text.replace(&words, "");
        let selected = self.selected(0);
        let n = selected
            .values()
            .filter(|e| e.shown.cert == POSSIBLE)
            .count();
        let right = rest.contains(&format!(", {n} only possible"));
        let said = if n > 0 {
            right
        } else {
            !rest.contains("only possible")
        };
        self.check("impact: only possible", said, &(text, n));
        let says = text.contains("selection complete");
        let complete = left_out.is_empty() && !self.unresolved_test_calls();
        self.check("impact: complete", complete || !says, &text);
        see(seen, "impact says selection complete", says);
    }
}

fn see(seen: &mut Seen, what: &'static str, yes: bool) {
    *seen.entry(what).or_default() += usize::from(yes);
}

/// Counts, once per program, the shapes that matter.
fn shapes(p: &Program, ways: &Ways, seen: &mut Seen) {
    let mut found: BTreeMap<&'static str, bool> = BTreeMap::new();
    let mut mark = |what, yes| *found.entry(what).or_default() |= yes;
    for ways in ways.values() {
        for &c in &p.changed {
            let to_c: Vec<&Way> = ways.iter().filter(|w| w.to == c).collect();
            let any = |f: fn(&Way) -> bool| to_c.iter().any(|w| f(w));
            let hops = |cert: u8| to_c.iter().filter(|w| w.cert == cert).map(|w| w.hops).min();
            let longer = hops(POSSIBLE).zip(hops(KNOWN)).is_some_and(|(q, k)| q < k);
            mark("a longer known way beside a possible one", longer);
            let page = any(|w| (w.cert, w.kind) == (KNOWN, UI))
                && any(|w| (w.cert, w.kind) == (POSSIBLE, CODE))
                && !any(|w| (w.cert, w.kind) == (KNOWN, CODE));
            mark("a known page way beside a possible code way", page);
            let hidden = any(|w| (w.cert, w.read_only, w.tier) == (KNOWN, true, 0))
                && any(|w| (w.cert, w.kind, w.read_only, w.tier) == (KNOWN, UI, false, 1))
                && page
                && !any(|w| (w.cert, w.read_only, w.tier) == (KNOWN, false, 0));
            mark(
                "a local page that may be read-only beside a dependency's",
                hidden,
            );
            let dependency = any(|w| (w.cert, w.tier) == (KNOWN, 1))
                && any(|w| (w.cert, w.tier) == (POSSIBLE, 0))
                && !any(|w| (w.cert, w.tier) == (KNOWN, 0));
            mark(
                "a known dependency way beside a possible local one",
                dependency,
            );
        }
        let kinds = |c: &usize| counting(ways, *c, 2).iter().min().map(|w| w.kind);
        let kinds: BTreeSet<u8> = p.changed.iter().filter_map(kinds).collect();
        mark("different kinds for the two routines", kinds.len() == 2);
        let local = expect(p, ways, 0);
        let best = ways.iter().copied().min_by_key(shown_key);
        let out = best.filter(|_| local.is_none()).map(|w| w.cert);
        mark("left out: a known dependency way", out == Some(KNOWN));
        mark("left out: a possible dependency way", out == Some(POSSIBLE));
        mark("left out: hub ways only", out == Some(UNDECIDED));
        let outside = local.as_ref().is_some_and(|e| e.whole.tier > 0);
        mark("a known code way outside takes part", outside);
        let possible = local.is_some_and(|e| e.shown.cert == POSSIBLE);
        mark("a selected test that is only possible", possible);
    }
    for (what, yes) in found {
        see(seen, what, yes);
    }
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        let next = self.0.wrapping_mul(6_364_136_223_846_793_005);
        self.0 = next.wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % n as u64) as usize
    }
}

/// One shape each. 0-2 tests, a and b the changed routines, l m n local, d dependency, p a page and
/// q its action, r and s a dependency's, p then one that may be read-only; `-` known, `?` possible,
/// `~` undecided, `=` opens.
const THEMES: [&str; 13] = [
    "0=p q-a 0=r s-a 0?a",
    "0-l l-m m-a 0?a",
    "0=p q-a 0?a",
    "0-d d-a 0?a",
    "0-a 0=p q-b",
    "0-d d-a",
    "0?l l-d d-a",
    "0-l l~a",
    "0=p q-b 0-d d-a",
    "0=p q-a 0-l l-m m-n n-a",
    "0-l l-a 1-b 2-b",
    "0?l l~a",
    "0?a",
];

/// Every seed plants one shape at the first test. Every second round adds nothing that could spoil
/// it, so each shape is sure to occur; the other rounds add steps anywhere.
fn program(seed: usize) -> Program {
    use Step::{Known, Opens, Possible, RunsAction, Undecided};
    let mut rng = Rng(seed as u64 * 0x9E37_79B9 + 0x5DEE_CE66);
    let tests = 4 + rng.below(2);
    let d = tests + 5 + rng.below(3);
    let (page, action) = (d + 2, d + 4);
    let mut kinds = vec![Kind::Test; tests];
    kinds.resize(d, Kind::Local);
    kinds.resize(page, Kind::Dependency);
    let theme = THEMES[seed % THEMES.len()];
    let two_pages = theme.contains('r');
    for dependency in [false, rng.below(2) == 0 || two_pages] {
        kinds.push(Kind::Page { dependency });
    }
    let mut may_be_read_only = vec![page, page + 1];
    may_be_read_only.retain(|&i| match two_pages {
        true => i == page,
        false => rng.below(3) == 0,
    });
    kinds.resize(action + 2, Kind::Action);
    let mut l: Vec<usize> = (tests..d).collect();
    for i in (1..l.len()).rev() {
        l.swap(i, rng.below(i + 1));
    }

    let mut steps = vec![
        (page, action, RunsAction),
        (page + 1, action + 1, RunsAction),
    ];
    let mut add = |from: usize, to: usize, step: Step| {
        // Beside every possible step stands an undecided one.
        let beside = (step == Possible).then_some(Undecided);
        for s in [Some(step), beside].into_iter().flatten() {
            if from != to && !steps.contains(&(from, to, s)) {
                steps.push((from, to, s));
            }
        }
    };
    let nodes = [
        0,
        1,
        2,
        l[0],
        l[1],
        l[2],
        l[3],
        l[4],
        d,
        page,
        action,
        page + 1,
        action + 1,
    ];
    let at = |c: u8| nodes["012ablmndpqrs".bytes().position(|n| n == c).unwrap()];
    for s in theme.split(' ').map(str::as_bytes) {
        let step = match s[1] {
            b'-' => Known,
            b'?' => Possible,
            b'~' => Undecided,
            _ => Opens,
        };
        add(at(s[0]), at(s[2]), step);
    }

    let anywhere = seed / THEMES.len() % 2 == 1;
    let extra = match anywhere {
        true => 6 + rng.below(9),
        // In this shape the other tests matter too.
        false if theme.contains("1-b") => 0,
        false => 3 + rng.below(4),
    };
    for _ in 0..extra {
        let mut caller = 1 + rng.below(tests - 1);
        if anywhere {
            caller = rng.below(kinds.len());
        }
        let local = tests + rng.below(d - tests);
        // Never an action: AL code can't call a trigger.
        let callee = [local, local, local, d + rng.below(2)][rng.below(4)];
        match (kinds[caller], rng.below(8)) {
            (Kind::Page { .. }, _) => add(rng.below(tests), caller, Opens),
            (Kind::Test, 0 | 1) => add(caller, page + rng.below(2), Opens),
            (Kind::Test | Kind::Local | Kind::Action, 2 | 3) => add(caller, local, Possible),
            (Kind::Test | Kind::Local | Kind::Action, 4) => add(caller, local, Undecided),
            _ => add(caller, callee, Known),
        }
    }
    Program {
        kinds,
        changed: vec![l[0], l[1]],
        steps,
        may_be_read_only,
    }
}

/// A known way over a page that may be read-only, a known one over a page of a dependency, and a
/// possible way of calls: without the dependency's tier the test counts by the first.
#[test]
fn a_page_of_a_dependency_hides_no_page_that_may_be_read_only() {
    use Kind::{Action, Local, Page, Test};
    let [near, far] = [false, true].map(|dependency| Page { dependency });
    let (opens, runs) = (Step::Opens, Step::RunsAction);
    let p = Program {
        kinds: vec![Test, near, Action, far, Action, Local],
        changed: vec![5],
        steps: vec![
            (0, 1, opens),
            (1, 2, runs),
            (2, 5, Step::Known),
            (0, 3, opens),
            (3, 4, runs),
            (4, 5, Step::Known),
            (0, 5, Step::Possible),
            (0, 5, Step::Undecided),
        ],
        may_be_read_only: vec![1],
    };
    // The answer names the page that is sure to be editable, whatever was asked.
    for pick in [Pick::Local, Pick::Dependency] {
        let v = ask(&p, pick, None).json;
        let row = &v["runFirst"][0];
        assert_eq!(row["relation"], "UI navigation", "{v:#}");
        assert_eq!(row["reaches"][0]["possible"], Value::Null, "{v:#}");
        assert_eq!(row["reaches"][0]["candidate"], Value::Null, "{v:#}");
    }
    // Known calls, but through the dependency: the asked tier decides, as for any other local page.
    let mut p = p;
    p.kinds.push(Kind::Dependency);
    p.steps.truncate(6);
    p.steps.extend([(0, 6, Step::Known), (6, 5, Step::Known)]);
    for (pick, relation, hops) in [
        (Pick::Local, "UI navigation", 3),
        (Pick::Dependency, "code", 2),
    ] {
        let v = ask(&p, pick, None).json;
        let row = &v["runFirst"][0];
        assert_eq!(row["relation"], relation, "{v:#}");
        assert_eq!(row["reaches"][0]["hops"], hops, "{v:#}");
        assert_eq!(row["reaches"][0]["candidate"], Value::Null, "{v:#}");
    }
}

fn one_program(seed: usize, seen: &mut Seen) {
    let p = program(seed);
    let mut ways = Ways::new();
    for t in (0..p.kinds.len()).filter(|&i| p.kinds[i] == Kind::Test) {
        plain_walk(&p, start(t), &mut vec![t], ways.entry(t).or_default());
    }
    shapes(&p, &ways, seen);
    for (max, pick) in [(0, Pick::Local), (1, Pick::Dependency), (2, Pick::All)] {
        let (p, ways, cut) = (&p, &ways, None);
        let mut case = Case {
            seed: seed as u64,
            pick,
            cut,
            p,
            ways,
        };
        let uncut = case.answer(&ask(p, pick, None), max, seen);
        // The cuts take turns over the picks, one pick per seed.
        if seed / (2 * THEMES.len()) % 3 != usize::from(max) {
            continue;
        }
        for m in [1, 2] {
            case.cut = Some(m);
            let rows = case.answer(&ask(p, pick, Some(m)), max, seen);
            let kept: BTreeSet<usize> = rows.iter().copied().collect();
            let fine = case.cuts(m, max);
            case.check("cut: kept tests", fine.contains(&kept), &(&kept, &fine));
            let mut order = uncut.clone();
            order.retain(|t| kept.contains(t));
            case.same("cut: order of the rows", rows, order);
            let first = uncut.first();
            let moved = first.is_some_and(|t| fine.iter().all(|s| !s.contains(t)));
            see(seen, "a cut that drops the first row", moved);
        }
    }
}

#[test]
fn answers_follow_the_contract() {
    let mut seen = Seen::new();
    for seed in 0..600 {
        one_program(seed, &mut seen);
    }
    for (shape, times) in &seen {
        assert!(*times >= 20, "only {times} times: {shape}\n{seen:?}");
    }
}
