//! ENG-255: `alsem tests --events`, part by part and rendered (design §3, §4, §7).
//!
//! [`orchestrate_events`] runs the event-roots part, then one event-select part per test universe
//! through the tests answer's own loop ([`super::run::select_parts_with`]: the production-stamp
//! retry and the reconcile with the final roots part, ENG-271), then [`render_events`].
//!
//! **Labels** (design §2). Every test a publisher's roots reach is filed under ONE label per
//! (test, publisher), the first row that holds over its reaches in every analyzed universe:
//! 1 `throughProduct`, 2 `throughProductConditional`, 3 `testCodeOnly`, 4
//! `testCodeOnlyConditional`, 5 `dependencyRaiseOnly`, 6 `universalHubOnly` ([`label`]).
//!
//! **Statuses** (§3), the first that holds: `reached`, `reached-conditional`,
//! `never-raised-in-product`, `analysis-incomplete`, `no-resolved-path`, `no-known-path`
//! ([`status`]). A reach found stays true whatever else is unknown; `never-raised-in-product`
//! rests on the production side alone; the two "no path" statuses need every unknown absent.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use super::events::{
    DEPENDENCY, PRODUCT_EXACT, PRODUCT_INEXACT, PRODUCT_OPEN, TEST_CODE, is_product,
};
use super::render::{Part, RenderOpts, Rendered, scope_line};
use super::run::{RunPart, Target, TestsRequest, select_parts_with};
use super::universe::TestUniverse;

/// The answer's schema.
pub const SCHEMA: &str = "al-sem.tests-events/1";

/// The assumptions every answer states (principle 6).
pub const ASSUMPTIONS: [&str; 5] = [
    "reach is may-execute: the conditions around a raise are not evaluated (see events contract)",
    "product code: the production app without its Subtype = Test codeunits; a Normal helper codeunit is product",
    "a test calling a product routine that only raises the event reads as through product code; see raiser and hops",
    "workspace publishers only; events of dependencies the product raises are not covered",
    "a publisher marked dependencyCallbacks may also be raised by symbol-only dependency code through an interface; that raise is not walked",
];

/// The event-roots part's command line.
#[must_use]
pub fn event_roots_argv(req: &TestsRequest) -> Vec<String> {
    let mut a: Vec<String> = vec!["tests".into(), "--part".into(), "event-roots".into()];
    for e in &req.event_filter {
        a.push(format!("--event={e}"));
    }
    for t in &req.test_apps {
        a.push(format!("--test-app={t}"));
    }
    if req.single_app {
        a.push("--single-app".into());
    }
    a.push("--".into());
    a.push(req.workspace.clone());
    a
}

/// The raisers an event-select part is asked about, as `--raiser` values
/// (`<class>:<k>:<stableId>`), from a roots part: every class the roots part sends.
#[must_use]
pub fn raiser_args(roots: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for (k, p) in arr(&roots["publishers"]).iter().enumerate() {
        for r in arr(&p["raisers"]) {
            let a = format!("{}:{k}:{}", s(&r, "class"), s(&r, "stableId"));
            if !out.contains(&a) {
                out.push(a);
            }
        }
    }
    out
}

/// An event-select part's command line over `u`, from the roots part `roots`.
#[must_use]
pub fn event_select_argv(u: &TestUniverse, roots: &Value) -> Vec<String> {
    let mut a: Vec<String> = vec!["tests".into(), "--part".into(), "event-select".into()];
    if !u.is_workspace() {
        a.push(format!(
            "--production-root={}",
            u.production_root.to_string_lossy()
        ));
    }
    a.push(format!("--production-app-id={}", u.production_app_id));
    a.push(format!("--test-app-id={}", u.test_app_id));
    a.push(format!("--found={}", u.config));
    for (k, p) in arr(&roots["publishers"]).iter().enumerate() {
        let arms = arr(&p["publisherStableIds"]);
        let mut arms = arms.iter().filter_map(Value::as_str);
        a.push(format!("--publisher={}", arms.next().unwrap_or("")));
        for arm in arms {
            a.push(format!("--publisher-arm={k}:{arm}"));
        }
    }
    for r in raiser_args(roots) {
        a.push(format!("--raiser={r}"));
    }
    a.push("--".into());
    a.push(u.test_root.to_string_lossy().to_string());
    a
}

/// Whether a roots part names any test scope (workspace `[Test]` procedures or a test app).
fn has_scope(roots: &Value) -> bool {
    roots["workspaceTests"].as_u64().unwrap_or(0) > 0 || !arr(&roots["scope"]["apps"]).is_empty()
}

/// Answer `req` (with `events` set), each part through `run`.
pub fn orchestrate_events(
    req: &TestsRequest,
    opts: RenderOpts,
    run: &mut RunPart<'_>,
) -> Result<Rendered, String> {
    let argv = event_roots_argv(req);
    let mut roots = run(Target::Production, argv.clone())?;
    if !has_scope(&roots) || arr(&roots["publishers"]).is_empty() {
        return Ok(render_events(&roots, &[], opts));
    }
    let parts = select_parts_with(&mut roots, &req.workspace, run, &argv, &event_select_argv)?;
    Ok(render_events(&roots, &parts, opts))
}

fn arr(v: &Value) -> Vec<Value> {
    v.as_array().cloned().unwrap_or_default()
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn n_of(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// One reach of a test, as an event-select part reports it, with its universe.
#[derive(Clone, Debug)]
struct Reach {
    class: String,
    relation: String,
    kind: String,
    tier: String,
    hops: u64,
    raiser: String,
    raiser_routine: String,
    /// The raiser only MAY call the publisher (test code or dependency code, r1 P3-3).
    inexact: bool,
}

impl Reach {
    fn of(v: &Value) -> Reach {
        Reach {
            inexact: v["inexact"] == json!(true),
            class: s(v, "class").to_string(),
            relation: s(v, "relation").to_string(),
            kind: s(v, "kind").to_string(),
            tier: s(v, "tier").to_string(),
            hops: v["hops"].as_u64().unwrap_or(0),
            raiser: s(v, "raiser").to_string(),
            raiser_routine: s(v, "raiserRoutine").to_string(),
        }
    }

    fn rank(&self) -> (usize, u64) {
        let t = match self.tier.as_str() {
            "local" => 0,
            "throughDependency" => 1,
            _ => 2,
        };
        (t, self.hops)
    }

    fn established(&self) -> bool {
        self.relation == "code" || self.relation == "ui-navigation"
    }
}

/// A test's label (design §2): the label's number, its reason, the reach it rests on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Label {
    pub label: u8,
    pub reason: Option<&'static str>,
    pub reach: usize,
}

/// The label of a test from its reaches (design §2's table, first row that holds). `None` only
/// for no reach at all.
fn label(reaches: &[Reach]) -> Option<Label> {
    let kind_rank = |k: &str| match k {
        "resolved" => 0,
        "namedOpen" => 1,
        _ => 2,
    };
    // The test's reach kind from a class's root: its best state's.
    let kind_of = |class: &str| {
        reaches
            .iter()
            .filter(|r| r.class == class)
            .map(|r| kind_rank(&r.kind))
            .min()
    };
    let best = |pred: &dyn Fn(&Reach) -> bool| {
        reaches
            .iter()
            .enumerate()
            .filter(|(_, r)| pred(r))
            .min_by_key(|(_, r)| r.rank())
            .map(|(i, _)| i)
    };
    let pick = |label: u8, reason: Option<&'static str>, i: Option<usize>| {
        i.map(|reach| Label {
            label,
            reason,
            reach,
        })
    };
    let of_kind = |class: &'static str, k: usize| {
        move |r: &Reach| r.class == class && kind_rank(&r.kind) == k
    };
    // 1: a resolved product-exact reach by code or UI navigation.
    if kind_of(PRODUCT_EXACT) == Some(0) {
        if let Some(l) = pick(
            1,
            None,
            best(&|r| r.class == PRODUCT_EXACT && r.kind == "resolved" && r.established()),
        ) {
            return Some(l);
        }
        return pick(2, Some("candidate"), best(&of_kind(PRODUCT_EXACT, 0)));
    }
    // 2: product-exact over a named hub; product-inexact; product-open.
    if kind_of(PRODUCT_EXACT) == Some(1) {
        return pick(2, Some("openSite"), best(&of_kind(PRODUCT_EXACT, 1)));
    }
    for (class, reason) in [(PRODUCT_INEXACT, "inexact"), (PRODUCT_OPEN, "openRaise")] {
        if let Some(k @ (0 | 1)) = kind_of(class) {
            return pick(2, Some(reason), best(&of_kind(class, k)));
        }
    }
    // 3, 4: test code. Row 3 wants an EXACT raise (code review r1 P3-3: an interface dispatch
    // or an ambiguous overload only MAY raise P), resolved, by code or UI navigation; any other
    // resolved or named-hub reach is row 4, its reason named.
    let reason_of = |r: &Reach| {
        if r.inexact {
            "inexact"
        } else if r.kind == "namedOpen" {
            "openSite"
        } else {
            "candidate"
        }
    };
    if let Some(l) = pick(
        3,
        None,
        best(&|r| r.class == TEST_CODE && !r.inexact && r.kind == "resolved" && r.established()),
    ) {
        return Some(l);
    }
    if let Some(i) = best(&|r| r.class == TEST_CODE && kind_rank(&r.kind) <= 1) {
        return pick(4, Some(reason_of(&reaches[i])), Some(i));
    }
    // 5: dependency code, resolved or over a named hub; conditional unless an exact resolved
    // raise.
    if let Some(l) = pick(
        5,
        None,
        best(&|r| r.class == DEPENDENCY && !r.inexact && r.kind == "resolved"),
    ) {
        return Some(l);
    }
    if let Some(i) = best(&|r| r.class == DEPENDENCY && kind_rank(&r.kind) <= 1) {
        let r = &reaches[i];
        return pick(
            5,
            Some(if r.inexact { "inexact" } else { "openSite" }),
            Some(i),
        );
    }
    // 6: only through the universal hub.
    pick(6, None, best(&|_| true))
}

/// One test of one publisher, over every analyzed universe.
#[derive(Default)]
struct TestAgg {
    test: String,
    app: Value,
    universes: BTreeSet<String>,
    reaches: Vec<Reach>,
}

/// The parts' universes: (name, analyzed, why not, the part).
struct Universe<'p> {
    name: String,
    app: &'p Value,
    analyzed: Result<&'p Value, String>,
}

/// ENG-593: what the product and each test universe lost to parse errors, as text.
fn lost_code(roots: &Value, us: &[Universe<'_>]) -> BTreeSet<String> {
    us.iter()
        .filter_map(|u| u.analyzed.as_ref().ok().copied())
        .chain([roots])
        .filter_map(|v| v["parseErrors"].as_str())
        .map(crate::snapshot::parse::lost_code_reason)
        .collect()
}

fn universes<'p>(roots: &Value, parts: &'p [Part]) -> Vec<Universe<'p>> {
    let expected = raiser_args(roots);
    let expected_publishers: Vec<&str> = roots["publishers"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| p["publisherStableIds"][0].as_str().unwrap_or(""))
        .collect();
    parts
        .iter()
        .map(|p| {
            let name = if s(&p.app, "found") == "workspace" {
                "workspace".to_string()
            } else {
                s(&p.app, "name").to_string()
            };
            let analyzed = match &p.result {
                Err(e) => Err(e.clone()),
                Ok(v) => {
                    // Design §7 step 3: a part that was not asked about a raiser the final roots
                    // part names is not analyzed (it would read that raiser as unwalked).
                    let echo: BTreeSet<&str> = v["raisersAsked"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect();
                    // Code review r1 P3-7: the parts are read by position, so the publishers it
                    // was asked about must be the roots part's, in order.
                    let asked: Vec<&str> = v["publishersAsked"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|x| x.as_str().unwrap_or(""))
                        .collect();
                    if asked != expected_publishers {
                        Err("the part was asked about other publishers; ask again".to_string())
                    } else {
                        match expected.iter().find(|a| !echo.contains(a.as_str())) {
                            Some(missing) => Err(format!(
                                "the part was not asked about raiser {missing}; ask again"
                            )),
                            None => Ok(v),
                        }
                    }
                }
            };
            Universe {
                name,
                app: &p.app,
                analyzed,
            }
        })
        .collect()
}

/// One publisher's verdict.
struct Verdict {
    status: &'static str,
    reasons: Vec<String>,
    groups: BTreeMap<u8, Vec<Value>>,
    conditional_reasons: BTreeSet<&'static str>,
    through_dependency_only: bool,
    any_count: usize,
    raisers: Vec<Value>,
    open_sites: BTreeSet<String>,
    notes: Vec<String>,
}

#[allow(clippy::too_many_lines)]
fn verdict(roots: &Value, k: usize, p: &Value, us: &[Universe<'_>]) -> Verdict {
    let raisers = arr(&p["raisers"]);
    let product_raisers: Vec<&Value> = raisers
        .iter()
        .filter(|r| is_product(s(r, "class")))
        .collect();
    let mut tests: BTreeMap<String, TestAgg> = BTreeMap::new();
    let mut reasons: Vec<String> = Vec::new();
    let mut open_sites: BTreeSet<String> = BTreeSet::new();
    let mut agreement_failed = false;
    for a in arr(&p["agreement"]) {
        agreement_failed = true;
        reasons.push(if s(&a, "problem") == "publisher-not-in-graph" {
            "the publisher has no node in the production graph".to_string()
        } else {
            format!(
                "{} calls the publisher in the production graph but is not a raiser here",
                s(&a, "routine")
            )
        });
    }
    // Code review r1 P3-6: a budget stop on a test-code or dependency root, said on the row.
    let mut notes: Vec<String> = Vec::new();
    // A hidden channel once, with the universes it is in.
    let mut hidden_by: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut in_universes: Vec<Vec<Value>> = vec![Vec::new(); raisers.len()];
    for u in us {
        let v = match &u.analyzed {
            Ok(v) => *v,
            Err(e) => {
                reasons.push(format!("test universe \"{}\" not analyzed: {e}", u.name));
                continue;
            }
        };
        let q = &v["publishers"][k];
        for (i, r) in raisers.iter().enumerate() {
            let st = arr(&q["raisers"])
                .into_iter()
                .find(|x| x["class"] == r["class"] && x["stableId"] == r["stableId"])
                .map_or("not-in-projection".to_string(), |x| {
                    s(&x, "status").to_string()
                });
            if st != "in-graph" && is_product(s(r, "class")) {
                reasons.push(format!(
                    "{} is {st} in test universe \"{}\"",
                    s(r, "display"),
                    u.name
                ));
            }
            in_universes[i].push(json!({"universe": u.name, "status": st}));
        }
        for a in arr(&q["agreement"]) {
            agreement_failed = true;
            reasons.push(if s(&a, "problem") == "raiser-without-site" {
                format!(
                    "{} is a raiser but calls the publisher nowhere in test universe \"{}\"",
                    s(&a, "routine"),
                    u.name
                )
            } else if s(&a, "problem") == "publisher-not-in-graph" {
                format!("the publisher has no node in test universe \"{}\"", u.name)
            } else {
                format!(
                    "{} calls the publisher in test universe \"{}\" but is not a raiser here",
                    s(&a, "routine"),
                    u.name
                )
            });
        }
        if q["limited"] == json!(true) {
            reasons.push(format!(
                "a product raiser's walk stopped at its state budget in \"{}\"",
                u.name
            ));
        }
        for c in arr(&q["limitedOther"]) {
            notes.push(format!(
                "the {} raisers' walk stopped at its state budget in \"{}\": the lists below may be short",
                c.as_str().unwrap_or(""),
                u.name
            ));
        }
        for h in arr(&q["hidden"]) {
            hidden_by
                .entry(format!("{}: {}", s(&h, "node"), s(&h, "reason")))
                .or_default()
                .push(format!("\"{}\"", u.name));
        }
        for o in arr(&q["openSites"]) {
            if let Some(o) = o.as_str() {
                open_sites.insert(o.to_string());
            }
        }
        for t in arr(&q["tests"]) {
            let agg = tests.entry(s(&t, "stableId").to_string()).or_default();
            if agg.test.is_empty() {
                agg.test = s(&t, "test").to_string();
                agg.app = t["app"].clone();
            }
            agg.universes.insert(u.name.clone());
            agg.reaches.extend(arr(&t["reaches"]).iter().map(Reach::of));
        }
    }
    for (h, names) in hidden_by {
        reasons.push(format!("{h} (in {})", names.join(", ")));
    }
    if roots["productionGraph"] == json!(false) {
        reasons.push("production graph not built".into());
    }
    if roots["scope"]["complete"] == json!(false) {
        reasons.push(format!(
            "test scope incomplete ({})",
            arr(&roots["scope"]["incomplete"])
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("; ")
        ));
    }
    // Labels.
    let mut groups: BTreeMap<u8, Vec<Value>> = BTreeMap::new();
    let mut conditional_reasons: BTreeSet<&'static str> = BTreeSet::new();
    let mut any_count = 0usize;
    let mut product_any_only = false;
    for (id, t) in &tests {
        let Some(l) = label(&t.reaches) else {
            continue;
        };
        // Design row 5, "the only product-raiser reaches are anyOnly", read from every test
        // with a product reach, whatever its label (code review r1 P3-1: a hub test that also
        // raises P from test code is label 3 or 4).
        let product: Vec<&Reach> = t.reaches.iter().filter(|r| is_product(&r.class)).collect();
        product_any_only |= !product.is_empty() && product.iter().all(|r| r.kind == "anyOnly");
        if l.label == 6 {
            any_count += 1;
            continue;
        }
        let r = &t.reaches[l.reach];
        let mut row = json!({
            "test": t.test, "stableId": id, "app": t.app,
            "universes": t.universes.iter().collect::<Vec<_>>(),
            "tier": r.tier, "hops": r.hops, "relation": r.relation, "raiser": r.raiser,
            "raiserRoutine": r.raiser_routine,
        });
        match l.label {
            2 => {
                let reason = l.reason.unwrap_or("candidate");
                conditional_reasons.insert(reason);
                row["reason"] = json!(reason);
                if reason == "inexact"
                    && let Some(x) = raisers
                        .iter()
                        .find(|x| s(x, "class") == PRODUCT_INEXACT && s(x, "stableId") == r.raiser)
                {
                    row["resolution"] = x["resolution"].clone();
                }
            }
            3 => row["direct"] = json!(r.raiser == *id && !r.inexact),
            4 => {
                row["direct"] = json!(r.raiser == *id && !r.inexact);
                row["reason"] = json!(l.reason);
            }
            5 => {
                row["conditional"] = json!(l.reason.is_some());
                if let Some(reason) = l.reason {
                    row["reason"] = json!(reason);
                }
            }
            _ => {}
        }
        groups.entry(l.label).or_default().push(row);
    }
    let through_dependency_only = groups
        .get(&1)
        .is_some_and(|g| !g.is_empty() && g.iter().all(|t| s(t, "tier") == "throughDependency"));
    let product_any_callers = !arr(&roots["productAnyCallers"]).is_empty();
    let status = if groups.contains_key(&1) {
        "reached"
    } else if groups.contains_key(&2) {
        "reached-conditional"
    } else if product_raisers.is_empty()
        && !product_any_callers
        && roots["parseErrors"].is_null()
        && roots["productionGraph"] == json!(true)
        && !agreement_failed
    {
        "never-raised-in-product"
    } else {
        if product_raisers.is_empty() && product_any_callers {
            reasons.push(format!(
                "a product routine has a call with no static target (productAnyCallers, listed once); it may raise this event{}",
                // Design §5: with `--single-app`, calls into dependencies can be such calls.
                if roots["singleApp"] == json!(true) {
                    " (--single-app: the default cross-app mode answers it)"
                } else {
                    ""
                }
            ));
        }
        // ENG-593: a lost routine may raise it, or be a test that reaches it.
        // `no-resolved-path` says so already.
        if !product_any_only {
            reasons.extend(lost_code(roots, us));
        }
        if !reasons.is_empty() {
            "analysis-incomplete"
        } else if product_any_only {
            "no-resolved-path"
        } else {
            "no-known-path"
        }
    };
    let raisers = raisers
        .iter()
        .zip(in_universes)
        .map(|(r, u)| {
            json!({"routine": r["display"], "stableId": r["stableId"], "class": r["class"],
                   "resolution": r["resolution"], "file": r["file"], "line": r["line"],
                   "inUniverses": u})
        })
        .collect();
    Verdict {
        status,
        reasons: if status == "analysis-incomplete" {
            reasons
        } else {
            Vec::new()
        },
        groups,
        conditional_reasons,
        through_dependency_only,
        any_count,
        raisers,
        open_sites,
        notes,
    }
}

/// The publisher's status from its verdict (design §3), exposed for the tests.
#[must_use]
pub fn status(roots: &Value, k: usize, parts: &[Part]) -> &'static str {
    verdict(roots, k, &roots["publishers"][k], &universes(roots, parts)).status
}

/// Render the answer (module doc).
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn render_events(roots: &Value, parts: &[Part], opts: RenderOpts) -> Rendered {
    let us = universes(roots, parts);
    let unknown: Vec<String> = arr(&roots["unknownEvents"])
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    let scoped = has_scope(roots);
    let exit = if !unknown.is_empty() || !scoped { 2 } else { 0 };
    let publishers = if scoped {
        arr(&roots["publishers"])
    } else {
        Vec::new()
    };
    let mut rows: Vec<Value> = Vec::new();
    let mut human: Vec<String> = Vec::new();
    let mut count = BTreeMap::<&str, usize>::new();
    let mut cond = BTreeMap::<&str, usize>::new();
    let mut through_dep_only = 0usize;
    let (mut with_test_code, mut with_dependency) = (0usize, 0usize);
    // Code review r1 P2-1: what the universal hub stands for, per universe that has it: the
    // sites into `h:any` (calls with no static target, recovered parses, coverage misses).
    let hub_sites: Vec<String> = us
        .iter()
        .filter_map(|u| {
            let v = u.analyzed.as_ref().ok()?;
            (v["universalHub"] == json!(true)).then(|| {
                let by: Vec<String> = v["universalHubSites"]["byVia"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(via, n)| format!("{via} {n}"))
                    .collect();
                if by.is_empty() {
                    return format!("code lost to parse errors in \"{}\"", u.name);
                }
                format!(
                    "{} into it in \"{}\" ({})",
                    n_of(
                        v["universalHubSites"]["total"].as_u64().unwrap_or(0) as usize,
                        "site",
                        "sites"
                    ),
                    u.name,
                    by.join(", ")
                )
            })
        })
        .collect();
    let hub_universes: Vec<String> = us
        .iter()
        .filter(|u| {
            u.analyzed
                .as_ref()
                .is_ok_and(|x| x["universalHub"] == json!(true))
        })
        .map(|u| u.name.clone())
        .collect();
    for (k, p) in publishers.iter().enumerate() {
        let v = verdict(roots, k, p, &us);
        *count.entry(v.status).or_default() += 1;
        if v.status == "reached-conditional" {
            for r in &v.conditional_reasons {
                *cond.entry(*r).or_default() += 1;
            }
        }
        if v.status == "reached" && v.through_dependency_only {
            through_dep_only += 1;
        }
        let group = |n: u8| v.groups.get(&n).cloned().unwrap_or_default();
        if v.groups.contains_key(&3) || v.groups.contains_key(&4) {
            with_test_code += 1;
        }
        if v.groups.contains_key(&5) {
            with_dependency += 1;
        }
        // Human.
        let head = format!("{} ({})", s(p, "event"), s(p, "kind"));
        let line = match v.status {
            "reached" => format!(
                "{head}: reached through product code by {}",
                n_of(group(1).len(), "test", "tests")
            ),
            "reached-conditional" => format!(
                "{head}: reached only conditionally ({}) by {}",
                v.conditional_reasons
                    .iter()
                    .copied()
                    .collect::<Vec<_>>()
                    .join(", "),
                n_of(group(2).len(), "test", "tests")
            ),
            "never-raised-in-product" => format!("{head}: FLAGGED, never raised in product code"),
            "analysis-incomplete" => format!(
                "{head}: analysis incomplete, not flagged: {}",
                v.reasons.join("; ")
            ),
            "no-resolved-path" => format!(
                // Code review r2: neutral wording; the per-`via` counts say what the sites are
                // (an unresolved call, a recovered parse, a coverage miss).
                "{head}: FLAGGED, no resolved test path (only through the universal hub: {})",
                hub_sites.join("; ")
            ),
            _ => format!("{head}: FLAGGED, no test reaches a product raise"),
        };
        human.push(line);
        for r in arr(&Value::Array(v.raisers.clone()))
            .iter()
            .filter(|r| s(r, "class") == PRODUCT_EXACT)
        {
            human.push(format!(
                "  raised in product at: {} ({}:{})",
                s(r, "routine"),
                s(r, "file"),
                r["line"]
            ));
        }
        let test_line = |t: &Value| {
            format!(
                "  {} ({}, {}, via {}{})",
                s(t, "test"),
                s(t, "tier"),
                n_of(t["hops"].as_u64().unwrap_or(0) as usize, "hop", "hops"),
                s(t, "raiserRoutine"),
                t.get("reason")
                    .and_then(Value::as_str)
                    .map(|r| format!("; {r}"))
                    .unwrap_or_default()
            )
        };
        for t in group(1).iter().chain(&group(2)) {
            human.push(test_line(t));
        }
        // Labels 4 and 5 carry their conditional mark (code review r1 P3-2).
        let mark = |t: &Value| match t.get("reason").and_then(Value::as_str) {
            Some("openSite") => "; over an open site",
            Some("inexact") => "; may raise it (interface or ambiguous call)",
            Some("candidate") => "; candidate UI step",
            _ => "",
        };
        for t in group(3).iter().chain(&group(4)) {
            human.push(format!(
                "  raised by test code only: {} ({}{})",
                s(t, "test"),
                if t["direct"] == json!(true) {
                    "calls the publisher directly".to_string()
                } else if t["raiser"] == t["stableId"] {
                    "its own call".to_string()
                } else {
                    format!("through {}", s(t, "raiserRoutine"))
                },
                mark(t)
            ));
        }
        for t in group(5) {
            human.push(format!(
                "  raised by dependency code only: {} ({}{})",
                s(&t, "test"),
                s(&t, "raiserRoutine"),
                mark(&t)
            ));
        }
        for n in &v.notes {
            human.push(format!("  note: {n}"));
        }
        if v.any_count > 0 {
            human.push(format!(
                "  reached only through the universal hub: {}",
                n_of(v.any_count, "test", "tests")
            ));
        }
        let row = json!({
            "event": p["event"], "eventId": p["eventId"], "kind": p["kind"],
            "publisher": p["publisher"],
            "publisherStableId": arr(&p["publisherStableIds"]).first().cloned(),
            "status": v.status, "reasons": v.reasons, "notes": v.notes,
            "openSites": v.open_sites.iter().collect::<Vec<_>>(),
            "dependencyCallbacks": p["dependencyCallbacks"],
            "raisers": v.raisers,
            "throughProduct": group(1),
            "throughProductConditional": group(2),
            "testCodeOnly": group(3),
            "testCodeOnlyConditional": group(4),
            "dependencyRaiseOnly": group(5),
            "universalHubOnly": {"tests": v.any_count, "universes": hub_universes},
        });
        rows.push(row);
    }
    let c = |k: &str| count.get(k).copied().unwrap_or(0);
    let summary = json!({
        "publishers": publishers.len(),
        "testCodePublishers": roots["testCodePublishers"],
        "reached": c("reached"),
        "reachedThroughDependencyOnly": through_dep_only,
        "reachedConditional": {
            "publishers": c("reached-conditional"),
            "candidate": cond.get("candidate").copied().unwrap_or(0),
            "inexact": cond.get("inexact").copied().unwrap_or(0),
            "openRaise": cond.get("openRaise").copied().unwrap_or(0),
            "openSite": cond.get("openSite").copied().unwrap_or(0),
        },
        "analysisIncomplete": c("analysis-incomplete"),
        "flagged": {
            "noKnownPath": c("no-known-path"),
            "noResolvedPath": c("no-resolved-path"),
            "neverRaisedInProduct": c("never-raised-in-product"),
        },
        "withTestCodeOnly": with_test_code,
        "withDependencyRaiseOnly": with_dependency,
        "inexactUnplaced": roots["inexactUnplaced"],
        "productAnyCallers": arr(&roots["productAnyCallers"]).len(),
    });
    let universes_json: Vec<Value> = us
        .iter()
        .map(|u| {
            let mut x = json!({"name": u.name, "root": u.app["root"], "found": u.app["found"],
                               "analyzed": u.analyzed.is_ok()});
            match &u.analyzed {
                Ok(v) => {
                    x["key"] = v["universe"].clone();
                    x["universalHub"] = v["universalHub"].clone();
                    x["universalHubSites"] = v["universalHubSites"].clone();
                    x["unresolvedTestCalls"] = v["unresolvedTestCalls"].clone();
                }
                Err(e) => x["reason"] = json!(e),
            }
            x
        })
        .collect();
    let mut diagnostics: Vec<String> = unknown
        .iter()
        .map(|f| format!("no workspace event '{f}'"))
        .collect();
    // Code review r1 P3-9: an `--event` naming a publisher of a test codeunit is said.
    for e in arr(&roots["testCodeEventsNamed"]) {
        diagnostics.push(format!(
            "event '{}' is declared in a test codeunit: test code, counted in testCodePublishers, not listed",
            e.as_str().unwrap_or("")
        ));
    }
    let lost = lost_code(roots, &us);
    let text = if opts.json {
        let mut doc = json!({
            "schema": SCHEMA,
            "dependencies": roots["dependencies"],
            "productionSourceStamp": roots["productionSourceStamp"],
            "scope": roots["scope"],
            "universes": universes_json,
            "assumptions": ASSUMPTIONS,
            "summary": summary,
            "productAnyCallers": roots["productAnyCallers"],
            "publishers": rows,
            "diagnostics": diagnostics,
        });
        if !lost.is_empty() {
            doc["parseErrors"] = json!(lost);
        }
        serde_json::to_string_pretty(&doc).expect("serializes") + "\n"
    } else {
        let mut out: Vec<String> = Vec::new();
        if let Some(d) = roots["dependenciesLine"].as_str() {
            out.push(d.to_string());
        }
        let (scope_text, _) = scope_line(roots, parts, opts.surface);
        out.push(scope_text);
        out.extend(lost.iter().map(|why| format!("analysis partial ({why})")));
        if !scoped {
            out.push(format!(
                "alsem tests --events: no test code found: no [Test] procedure in the workspace app and no test app ({}). Pass --test-app <folder>.",
                s(&roots["scope"], "summary")
            ));
        }
        for u in &us {
            if let Err(e) = &u.analyzed {
                out.push(format!("test universe \"{}\" not analyzed: {e}", u.name));
            }
        }
        out.extend(human);
        let any_callers = arr(&roots["productAnyCallers"]);
        if !any_callers.is_empty() {
            out.push(format!(
                "product code calls the universal hub, so no publisher reads never raised: {}",
                any_callers
                    .iter()
                    .map(|a| format!("{} ({})", s(a, "routine"), s(a, "via")))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if scoped {
            out.push(format!(
                "{}: {} reached ({} only through dependency code), {} conditional (inexact {}, candidate {}, open raise {}, open site {}), {} incomplete;",
                n_of(publishers.len(), "publisher", "publishers"),
                c("reached"),
                through_dep_only,
                c("reached-conditional"),
                cond.get("inexact").copied().unwrap_or(0),
                cond.get("candidate").copied().unwrap_or(0),
                cond.get("openRaise").copied().unwrap_or(0),
                cond.get("openSite").copied().unwrap_or(0),
                c("analysis-incomplete"),
            ));
            out.push(format!(
                "FLAGGED {} (no path {}, no resolved path {}, never raised {})",
                c("no-known-path") + c("no-resolved-path") + c("never-raised-in-product"),
                c("no-known-path"),
                c("no-resolved-path"),
                c("never-raised-in-product"),
            ));
        }
        for d in &diagnostics {
            out.push(format!("al-sem tests --events: {d}"));
        }
        out.join("\n") + "\n"
    };
    Rendered {
        text,
        exit,
        summary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reach(class: &str, relation: &str, kind: &str, tier: &str, hops: u64) -> Reach {
        Reach {
            class: class.into(),
            relation: relation.into(),
            kind: kind.into(),
            tier: tier.into(),
            hops,
            raiser: "R".into(),
            raiser_routine: "R".into(),
            inexact: false,
        }
    }

    /// Code review r1 P3-3: a test-code or dependency raise that only MAY call the publisher (an
    /// interface dispatch, an ambiguous overload) is conditional (`inexact`), never row 3 and
    /// never an unconditional row 5; an exact raise of the same class still wins.
    #[test]
    fn an_inexact_test_code_or_dependency_raise_is_conditional() {
        let l = |r: &[Reach]| label(r).map(|l| (l.label, l.reason));
        let inexact = |class: &str| Reach {
            inexact: true,
            ..reach(class, "code", "resolved", "local", 0)
        };
        assert_eq!(l(&[inexact(TEST_CODE)]), Some((4, Some("inexact"))));
        assert_eq!(l(&[inexact(DEPENDENCY)]), Some((5, Some("inexact"))));
        assert_eq!(
            l(&[
                inexact(TEST_CODE),
                reach(TEST_CODE, "code", "resolved", "local", 2)
            ]),
            Some((3, None))
        );
    }

    /// Design §2's table, row by row, on hand-stated reaches (the order is the guard: a
    /// resolved product-exact reach wins over a test raising P itself; a code reach over a named
    /// hub with a local candidate reach is conditional, r3 review P3-1; `h:any` enters only
    /// through label 6).
    #[test]
    fn label_table_rows() {
        let l = |r: &[Reach]| label(r).map(|l| (l.label, l.reason));
        assert_eq!(
            l(&[
                reach(TEST_CODE, "code", "resolved", "local", 0),
                reach(PRODUCT_EXACT, "code", "resolved", "local", 3),
            ]),
            Some((1, None))
        );
        assert_eq!(
            l(&[
                reach(PRODUCT_EXACT, "code", "namedOpen", "onlyOpen", 2),
                reach(PRODUCT_EXACT, "candidate", "resolved", "local", 2),
            ]),
            Some((2, Some("candidate")))
        );
        assert_eq!(
            l(&[reach(PRODUCT_EXACT, "code", "namedOpen", "onlyOpen", 2)]),
            Some((2, Some("openSite")))
        );
        assert_eq!(
            l(&[reach(PRODUCT_INEXACT, "code", "resolved", "local", 1)]),
            Some((2, Some("inexact")))
        );
        assert_eq!(
            l(&[reach(PRODUCT_OPEN, "code", "namedOpen", "onlyOpen", 1)]),
            Some((2, Some("openRaise")))
        );
        assert_eq!(
            l(&[reach(TEST_CODE, "code", "resolved", "local", 0)]),
            Some((3, None))
        );
        assert_eq!(
            l(&[reach(TEST_CODE, "code", "namedOpen", "onlyOpen", 2)]),
            Some((4, Some("openSite")))
        );
        assert_eq!(
            l(&[reach(
                DEPENDENCY,
                "code",
                "resolved",
                "throughDependency",
                2
            )]),
            Some((5, None))
        );
        assert_eq!(
            l(&[
                reach(DEPENDENCY, "code", "anyOnly", "onlyOpen", 2),
                reach(PRODUCT_EXACT, "code", "anyOnly", "onlyOpen", 2),
            ]),
            Some((6, None))
        );
        assert_eq!(l(&[]), None);
    }

    /// A roots part with one test app and one publisher `OnK` raised in product by `raisers`
    /// (`t:<id>`: a workspace test-code raiser).
    fn roots(stamp: &str, raisers: &[&str]) -> Value {
        let raisers: Vec<Value> = raisers
            .iter()
            .map(|r| {
                let (class, id) = r
                    .strip_prefix("t:")
                    .map_or((PRODUCT_EXACT, *r), |x| (TEST_CODE, x));
                json!({"class": class, "stableId": id, "display": id.to_uppercase()})
            })
            .collect();
        json!({
            "appId": "prod",
            "workspaceTests": 0,
            "scope": {"apps": [{"name": "T", "root": "/t", "appId": "tid", "found": "auto"}],
                      "complete": true},
            "productionSourceStamp": stamp,
            "productionGraph": true,
            "productAnyCallers": [],
            "testCodePublishers": 0,
            "publishers": [{
                "eventId": "e", "event": "OnK", "kind": "integration", "publisher": "P",
                "publisherStableIds": ["p"], "agreement": [], "dependencyCallbacks": false,
                "raisers": raisers,
            }],
        })
    }

    /// An event-select answer: `raisers` asked (echo), each in the graph, no test reached.
    fn part(stamp: &str, raisers: &[&str], status: &str) -> Value {
        json!({
            "productionSourceStamp": stamp,
            "universalHub": false,
            "unresolvedTestCalls": 0,
            "raisersAsked": raisers.iter().map(|r| format!("{PRODUCT_EXACT}:0:{r}")).collect::<Vec<_>>(),
            "publishersAsked": ["p"],
            "publishers": [{
                "raisers": raisers.iter().map(|r| json!({"class": PRODUCT_EXACT, "stableId": r,
                                                         "status": status})).collect::<Vec<_>>(),
                "agreement": [], "limited": false, "hidden": [], "openSites": [], "tests": [],
            }],
        })
    }

    fn opts() -> RenderOpts {
        RenderOpts {
            tier: super::super::render::TierPick::parse("local").unwrap(),
            max_tests: None,
            json: true,
            surface: crate::engine::follow_up::Surface::Cli,
            single_app: false,
            schema: 3,
        }
    }

    fn publisher_status(r: &Rendered) -> String {
        let v: Value = serde_json::from_str(&r.text).unwrap();
        v["publishers"][0]["status"].as_str().unwrap().to_string()
    }

    fn request() -> TestsRequest {
        TestsRequest {
            workspace: "/ws".into(),
            events: true,
            ..TestsRequest::default()
        }
    }

    /// Guard 12 (§7): a test universe whose stamp differs from the production part's on the
    /// ask and on its retry is "not analyzed", and a publisher it would decide is
    /// `analysis-incomplete`, never flagged from an empty answer.
    ///
    /// Red proof (red-proofs.md, guard 12): the failed part dropped as if the universe had
    /// answered nothing -> `no-known-path` (flagged).
    #[test]
    fn a_stamp_that_differs_twice_is_not_analyzed() {
        let mut run = |t: Target<'_>, _: Vec<String>| -> Result<Value, String> {
            Ok(match t {
                Target::Production => roots("s1", &["r"]),
                Target::Tests(_) => part("s2", &["r"], "in-graph"),
            })
        };
        let r = orchestrate_events(&request(), opts(), &mut run).unwrap();
        assert_eq!(publisher_status(&r), "analysis-incomplete", "{}", r.text);
        assert!(r.text.contains("different production bytes"), "{}", r.text);
    }

    /// Guard 21 (§7 step 3, ENG-271 step 1): the stamp differs once, the fresh roots part names
    /// a new raiser `r2` (a workspace test-code raiser: a missing product raiser already reads
    /// `not-in-projection`, so only the echo check catches this one); the part is asked again
    /// with the fresh raisers (its argv carries `r2`). A part that answers without `r2` (here, a
    /// stale answer about `r` only) is "not analyzed", so the publisher is
    /// `analysis-incomplete`, never flagged from a raiser set that was not walked.
    ///
    /// Red proof (red-proofs.md, guard 21): the `--raiser` echo check dropped -> the publisher
    /// reads `no-known-path` (flagged).
    #[test]
    fn a_retry_with_other_raisers_is_not_kept_on_the_old_ones() {
        let mut production = 0;
        let mut asked: Vec<Vec<String>> = Vec::new();
        let mut run = |t: Target<'_>, argv: Vec<String>| -> Result<Value, String> {
            Ok(match t {
                Target::Production => {
                    production += 1;
                    if production == 1 {
                        roots("s1", &["r"])
                    } else {
                        roots("s2", &["r", "t:r2"])
                    }
                }
                Target::Tests(_) => {
                    let first = asked.is_empty();
                    asked.push(argv);
                    if first {
                        part("s0", &["r"], "in-graph")
                    } else {
                        part("s2", &["r"], "in-graph")
                    }
                }
            })
        };
        let r = orchestrate_events(&request(), opts(), &mut run).unwrap();
        assert!(
            asked
                .last()
                .unwrap()
                .contains(&format!("--raiser={TEST_CODE}:0:r2")),
            "the retry asks with the fresh raisers: {asked:?}"
        );
        assert_eq!(publisher_status(&r), "analysis-incomplete", "{}", r.text);
        assert!(r.text.contains("not asked about raiser"), "{}", r.text);
    }

    /// Guard 20: a product raiser the test universe does not have (`not-in-projection`) makes a
    /// would-be "no path" publisher `analysis-incomplete`, with the raiser named.
    ///
    /// Red proof (red-proofs.md, guard 20): `inUniverses` ignored -> `no-known-path`.
    #[test]
    fn a_raiser_not_in_projection_is_incomplete() {
        let mut run = |t: Target<'_>, _: Vec<String>| -> Result<Value, String> {
            Ok(match t {
                Target::Production => roots("s", &["r"]),
                Target::Tests(_) => part("s", &["r"], "not-in-projection"),
            })
        };
        let r = orchestrate_events(&request(), opts(), &mut run).unwrap();
        assert_eq!(publisher_status(&r), "analysis-incomplete", "{}", r.text);
        assert!(r.text.contains("not-in-projection"), "{}", r.text);
    }

    /// One answer from a roots part and one event-select answer `part` (stamp `s`).
    fn answer(roots: Value, part: Value) -> Rendered {
        let mut run = |t: Target<'_>, _: Vec<String>| -> Result<Value, String> {
            Ok(match t {
                Target::Production => roots.clone(),
                Target::Tests(_) => part.clone(),
            })
        };
        orchestrate_events(&request(), opts(), &mut run).unwrap()
    }

    fn row0(r: &Rendered) -> Value {
        let v: Value = serde_json::from_str(&r.text).unwrap();
        v["publishers"][0].clone()
    }

    /// Code review r1 P3-1: `no-resolved-path` (design row 5: the only product-raiser reaches are
    /// `anyOnly`) holds when the one hub test also raises P from test code (label 3), not only
    /// when the hub test is label 6.
    ///
    /// Red proof (red-proofs.md, r1-P3-1): the bit read from label-6 tests only -> `no-known-path`.
    #[test]
    fn no_resolved_path_reads_every_test_with_a_product_reach() {
        let mut p = part("s", &["r"], "in-graph");
        p["publishers"][0]["tests"] = json!([{"stableId": "t", "test": "T", "app": "A", "reaches": [
            {"class": PRODUCT_EXACT, "relation": "code", "kind": "anyOnly", "tier": "onlyOpen",
             "hops": 2, "raiser": "r"},
            {"class": TEST_CODE, "relation": "code", "kind": "resolved", "tier": "local",
             "hops": 0, "raiser": "t"}]}]);
        let r = answer(roots("s", &["r"]), p);
        assert_eq!(publisher_status(&r), "no-resolved-path", "{}", r.text);
    }

    /// Code review r1 P3-7: the parts are read by position, so a part asked about other
    /// publishers (another list in a fresher roots part) is "not analyzed".
    ///
    /// Red proof (red-proofs.md, r1-P3-7): the publisher echo check dropped -> `no-known-path`.
    #[test]
    fn a_part_asked_about_other_publishers_is_not_analyzed() {
        let mut p = part("s", &["r"], "in-graph");
        p["publishersAsked"] = json!(["q"]);
        let r = answer(roots("s", &["r"]), p);
        assert_eq!(publisher_status(&r), "analysis-incomplete", "{}", r.text);
        assert!(r.text.contains("other publishers"), "{}", r.text);
    }

    /// Code review r1 P3-6: a budget stop on a test-code or dependency root is said on the row.
    ///
    /// Red proof (red-proofs.md, r1-P3-6): the note dropped -> no note.
    #[test]
    fn a_budget_stop_on_a_test_code_root_is_said() {
        let mut p = part("s", &["r"], "in-graph");
        p["publishers"][0]["limitedOther"] = json!([TEST_CODE]);
        let r = answer(roots("s", &["r"]), p);
        let row = row0(&r);
        assert!(
            row["notes"][0]
                .as_str()
                .is_some_and(|n| n.contains("test-code raisers' walk stopped")),
            "{row:#}"
        );
    }

    /// Design §5 / code review r1 P3-8: with `--single-app`, a publisher blocked by product
    /// callers of `h:any` says the default cross-app mode answers it.
    #[test]
    fn single_app_blocked_row_3_has_the_hint() {
        let mut ro = roots("s", &[]);
        ro["singleApp"] = json!(true);
        ro["productAnyCallers"] = json!([{"routine": "X", "stableId": "x", "via": "unresolved"}]);
        let r = answer(ro, part("s", &[], "in-graph"));
        assert_eq!(publisher_status(&r), "analysis-incomplete", "{}", r.text);
        assert!(r.text.contains("cross-app mode answers it"), "{}", r.text);
    }
}
