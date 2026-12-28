//! `alsem events table <ws> --table T [--table T2 …]` (ENG-167, spec
//! `docs/superpowers/specs/2026-11-25-eng167-table-subscribers-design.md`):
//! per table and record operation, the code that runs: table-event
//! subscribers, table and table-extension triggers, and the global database
//! triggers ([`crate::program::model::global_triggers`]), across every app
//! whose source the program holds, with "none observed" as a checked negative
//! (what was searched, what was not).
//!
//! Each operation's answer: `runs` (some code runs: a static subscriber, a
//! trigger, a global trigger that is on), else `unknown` (an `[EventSubscriber]`
//! the engine could not read may be one, or the global trigger is unknown),
//! else `conditional` (only manual subscribers, or a global trigger set by
//! run-time setup), else `none-observed`.

use serde_json::{Value, json};

use crate::engine::batch::job::{
    Doc, Job, JobFailure, PlanPart, ResolveCx, SideDoc, SideIx, ViewCx, ViewDemand, ViewFailure,
    ViewNeeds, WorkspaceRead,
};
use crate::engine::batch::output::JobOutput;
use crate::engine::session::Plan;
use crate::program::model::global_triggers::{DbOp, GlobalTriggers, OpVerdict, Verdict};
use crate::program::model::table_events::{
    Presence, RoutineLoc, TableEventInventory, TableEventSub, TableRef, TableTrigger, UnreadableSub,
};
use al_syntax::IdentifierFoldExt;

/// The command's inputs.
pub struct EventsTableRequest<'a> {
    pub inputs: &'a dyn WorkspaceRead,
    pub tables: Vec<String>,
    pub format: &'a str,
    pub single_app: bool,
    /// Hidden `--census`: the global-trigger verdict census over every table.
    pub census: bool,
}

/// `alsem events table` as a batch job.
pub struct EventsTableJob<'a> {
    req: EventsTableRequest<'a>,
    out: Option<&'a str>,
}

impl<'a> EventsTableJob<'a> {
    #[must_use]
    pub fn new(req: EventsTableRequest<'a>, out: Option<&'a str>) -> EventsTableJob<'a> {
        EventsTableJob { req, out }
    }
}

const CMD: &str = "al-sem events table";

impl Job for EventsTableJob<'_> {
    fn name(&self) -> &'static str {
        "events table"
    }

    fn demands(&self) -> Vec<ViewDemand> {
        ViewDemand::one(
            self.req.inputs,
            self.req.single_app,
            false,
            ViewNeeds::TABLE_EVENTS,
        )
    }

    fn resolve(&self, _: SideIx, _: &ResolveCx<'_>) -> Result<PlanPart, JobFailure> {
        // No tree, no run: the report reads the model's inventory.
        Ok(PlanPart {
            plan: Plan::merge(std::iter::empty()),
            reads: vec![],
            carry: None,
        })
    }

    fn compute(&self, _: SideIx, cx: &mut ViewCx<'_>) -> Result<SideDoc, JobFailure> {
        let view = cx.view();
        let model = view.model();
        let inv = model.events.tables();
        let deps = view.target().dependencies();
        let names = Names::new(model.primary_app.as_ref(), &deps);
        let doc: Result<(String, u8), String> = if self.req.census {
            Ok((census(inv).to_string() + "\n", 0))
        } else {
            let lost = &model.events.graph.lost_code;
            Ok(report(inv, lost, &self.req, &deps, &names))
        };
        Ok(SideDoc::new(doc))
    }

    fn view_failed(&self, _: SideIx, failure: &ViewFailure) -> Result<SideDoc, JobFailure> {
        Ok(SideDoc::new(Err::<(String, u8), _>(
            failure.target.message(CMD),
        )))
    }

    fn serialize(&self, doc: Doc) -> JobOutput {
        match doc.one::<Result<(String, u8), String>>() {
            Err(f) => f,
            Ok(r) => JobOutput::text(self.out, r),
        }
    }
}

/// The table(s) a selector names: a number, a name, or an internal id.
fn select<'i>(inv: &'i TableEventInventory, selector: &str) -> Vec<&'i TableRef> {
    let s = selector.trim();
    if let Ok(n) = s.parse::<i64>() {
        return inv.tables.iter().filter(|t| t.number == Some(n)).collect();
    }
    let by_id: Vec<&TableRef> = inv
        .tables
        .iter()
        .filter(|t| t.id().eq_fold_identifier(s))
        .collect();
    if !by_id.is_empty() {
        return by_id;
    }
    let name = s.trim_matches('"').fold_identifier();
    inv.tables
        .iter()
        .filter(|t| t.name.fold_identifier() == name)
        .collect()
}

/// App names by GUID (lowercase), from the model's primary app and its
/// dependency statement (the inventory keeps GUIDs only), and the declared
/// packages that are missing.
struct Names {
    by_guid: std::collections::HashMap<String, String>,
    missing: Vec<(String, String)>,
}

impl Names {
    fn new(
        primary: Option<&crate::engine::gate::app_attribution::App>,
        deps: &crate::program::resolve::full::LoadedDependencies,
    ) -> Names {
        let mut by_guid = std::collections::HashMap::new();
        let mut missing = Vec::new();
        for a in &deps.apps {
            if let (Some(g), Some(n)) = (a["appId"].as_str(), a["name"].as_str()) {
                by_guid.insert(g.fold_identifier(), n.to_string());
                if a["source"] == "missing" {
                    missing.push((n.to_string(), g.to_string()));
                }
            }
        }
        if let Some(p) = primary {
            by_guid.insert(p.app_guid.fold_identifier(), p.name.clone());
        }
        Names { by_guid, missing }
    }

    /// The app's name, or its GUID when no name is known.
    fn of(&self, guid: &str) -> String {
        self.by_guid
            .get(&guid.fold_identifier())
            .cloned()
            .unwrap_or_else(|| guid.to_string())
    }

    fn loc_text(&self, l: &RoutineLoc) -> String {
        if l.path.is_empty() {
            format!("{} ({}, symbols only)", l.routine, self.of(&l.app_guid))
        } else if l.workspace {
            format!("{} at ws:{}:{}", l.routine, l.path, l.line)
        } else {
            format!(
                "{} at dep:{}:{}:{}",
                l.routine,
                self.of(&l.app_guid),
                l.path,
                l.line
            )
        }
    }

    fn loc_json(&self, l: &RoutineLoc) -> Value {
        json!({
            "routine": l.routine,
            "modelId": l.model_id,
            "app": self.of(&l.app_guid),
            "appId": l.app_guid,
            "path": l.path,
            "line": l.line,
            "workspace": l.workspace,
        })
    }
}

fn sub_labels(s: &TableEventSub) -> Vec<String> {
    let mut v = Vec::new();
    if s.manual {
        v.push("manual: runs only while bound (EventSubscriberInstance = Manual)".to_string());
    }
    if s.skip_on_missing_license {
        v.push("skipped without a license".to_string());
    }
    if s.skip_on_missing_permission {
        v.push("skipped without permission".to_string());
    }
    if s.mixed_readings {
        v.push("conditional: its #if readings differ".to_string());
    }
    // The labels follow the one verdict (`presence`); the context is only
    // the text.
    let conds = crate::program::model::table_events::preproc_text(&s.preproc);
    match (s.presence, s.preproc.is_empty()) {
        (Presence::Yes, true) => {}
        (Presence::Yes, false) => {
            // Each arm by what decided it (ENG-652): a package's listing, or the app's symbols.
            if !s.listed_arm.is_empty() {
                let listed = crate::program::model::table_events::preproc_text(&s.listed_arm);
                v.push(format!(
                    "under #if {listed}: compiled (listed in its package's symbols)"
                ));
            }
            let own: Vec<(String, bool)> = s
                .preproc
                .iter()
                .filter(|c| !s.listed_arm.contains(c))
                .cloned()
                .collect();
            if !own.is_empty() {
                let own = crate::program::model::table_events::preproc_text(&own);
                v.push(format!(
                    "under #if {own}: compiled under the app's preprocessorSymbols"
                ));
            }
        }
        (_, false) => v.push(format!("conditional (#if): compiled only when {conds}")),
        (_, true) => v.push(
            "conditional: only possibly in the build (an #if arm or copy of its object, or an [EventSubscriber] the engine could not read)"
                .to_string(),
        ),
    }
    v
}

/// A subscriber that runs whenever its event is raised: not manual, no
/// differing readings, and surely in the build ([`Presence::Yes`]).
fn always_runs(s: &TableEventSub) -> bool {
    !s.manual && s.presence == Presence::Yes && !s.mixed_readings
}

/// One operation's parts.
struct OpReport<'i> {
    subs: Vec<&'i TableEventSub>,
    triggers: Vec<&'i TableTrigger>,
    may_match: Vec<&'i UnreadableSub>,
    global: Option<OpVerdict>,
    /// The table's triggers are not all seen (declared or extended by a
    /// symbol-only app).
    triggers_unseen: bool,
    /// Table triggers of a record operation run only with RunTrigger true;
    /// field triggers run on `Validate`.
    run_trigger_only: bool,
    /// The id of the answer's conditional section entry this op's
    /// `Conditional` global trigger is listed under (design-mantra 17: a
    /// conditional fact is shown once per answer, not per op).
    conditional_ref: Option<String>,
}

impl OpReport<'_> {
    /// Decided by the table's own subscribers and triggers, an `On` global
    /// trigger and what the engine could not read; a `Conditional` global
    /// trigger is the answer's conditional section, never this answer.
    fn answer(&self) -> &'static str {
        let g = self.global.as_ref().map(|g| &g.verdict);
        if self.subs.iter().any(|s| always_runs(s))
            || !self.triggers.is_empty()
            || g == Some(&Verdict::On)
        {
            "runs"
        } else if !self.may_match.is_empty()
            || self.triggers_unseen
            || matches!(g, Some(Verdict::Unknown(_)))
        {
            "unknown"
        } else if !self.subs.is_empty() {
            // Only manual or `#if` subscribers of this table's own event.
            "conditional"
        } else {
            "none-observed"
        }
    }

    fn json(&self, n: &Names) -> Value {
        json!({
            "answer": self.answer(),
            "tableEvents": self.subs.iter().map(|s| json!({
                "event": s.event,
                "element": s.element,
                "subscriber": n.loc_json(&s.subscriber),
                "manual": s.manual,
                "labels": sub_labels(s),
            })).collect::<Vec<_>>(),
            "triggers": self.triggers.iter().map(|t| json!({
                "trigger": t.name,
                "extension": t.extension,
                "runTriggerOnly": self.run_trigger_only,
                "at": n.loc_json(&t.trigger),
            })).collect::<Vec<_>>(),
            "triggersUnseen": self.triggers_unseen,
            "mayMatch": self.may_match.iter().map(|u| {
                let mut v = n.loc_json(&u.subscriber);
                v["why"] = json!(u.why);
                v
            }).collect::<Vec<_>>(),
            "globalTriggers": self.global.as_ref().map(|g| match &g.verdict {
                // Listed once, in the answer's `conditional` section.
                Verdict::Conditional(_) => json!({
                    "verdict": "conditional",
                    "ref": self.conditional_ref,
                }),
                _ => global_json(n, g),
            }),
        })
    }

    fn human(&self, n: &Names, head: &str, lines: &mut Vec<String>) {
        lines.push(format!("  {head}: {}", self.answer()));
        for s in &self.subs {
            let labels = sub_labels(s);
            let labels = if labels.is_empty() {
                String::new()
            } else {
                format!(" [{}]", labels.join("; "))
            };
            lines.push(format!(
                "    {} subscriber: {}{labels}",
                s.event,
                n.loc_text(&s.subscriber)
            ));
        }
        for t in &self.triggers {
            lines.push(format!(
                "    trigger {}{}{}: {}",
                t.name,
                if t.extension {
                    " (table extension)"
                } else {
                    ""
                },
                if self.run_trigger_only {
                    " (runs only with RunTrigger true)"
                } else {
                    ""
                },
                n.loc_text(&t.trigger)
            ));
        }
        if self.triggers_unseen {
            lines.push(
                "    triggers: not all seen (the table is declared or extended by an app loaded from symbols only)"
                    .to_string(),
            );
        }
        for u in &self.may_match {
            lines.push(format!(
                "    may subscribe ({}): {}",
                u.why,
                n.loc_text(&u.subscriber)
            ));
        }
        if let Some(g) = &self.global {
            match (&g.verdict, &self.conditional_ref) {
                (Verdict::Conditional(_), Some(id)) => lines.push(format!(
                    "    + conditional global triggers (see below: {id})"
                )),
                _ => global_human(n, g, lines),
            }
        }
    }
}

/// Why runner `r` only may run, when it does (`OpVerdict::conditional_runners`).
fn runner_condition<'g>(conds: &'g [(RoutineLoc, String)], r: &RoutineLoc) -> Option<&'g str> {
    conds.iter().find(|(l, _)| l == r).map(|(_, c)| c.as_str())
}

fn runner_json(n: &Names, conds: &[(RoutineLoc, String)], r: &RoutineLoc) -> Value {
    let mut v = n.loc_json(r);
    v["condition"] = json!(runner_condition(conds, r));
    v
}

fn runner_text(n: &Names, conds: &[(RoutineLoc, String)], r: &RoutineLoc) -> String {
    match runner_condition(conds, r) {
        Some(c) => format!("{} [only may run: {c}]", n.loc_text(r)),
        None => n.loc_text(r),
    }
}

fn global_json(n: &Names, g: &OpVerdict) -> Value {
    json!({
        "verdict": g.verdict.word(),
        "reason": g.verdict.reason(),
        "setups": g.setups.iter().map(|l| n.loc_json(l)).collect::<Vec<_>>(),
        "runners": g.runners.iter().map(|l| runner_json(n, &g.conditional_runners, l)).collect::<Vec<_>>(),
        "notSearchedAppIds": g.not_searched.iter().map(|a| &a.guid).collect::<Vec<_>>(),
    })
}

/// The BC 28.4 behaviour an enabled global trigger has (eng201 probe).
const GLOBAL_RUNS: &str = "runs on every non-temporary write, RunTrigger = false included, once per row of a ModifyAll/DeleteAll";

fn global_human(n: &Names, g: &OpVerdict, lines: &mut Vec<String>) {
    let line = match &g.verdict {
        Verdict::Off => return,
        Verdict::On => format!("    global triggers: on ({GLOBAL_RUNS})"),
        Verdict::Conditional(why) => format!(
            "    global triggers: conditional, depending on run-time setup ({why}); when on it {GLOBAL_RUNS}"
        ),
        Verdict::Unknown(why) => format!("    global triggers: unknown ({why})"),
    };
    lines.push(line);
    for s in &g.setups {
        lines.push(format!("      setup: {}", n.loc_text(s)));
    }
    for r in &g.runners {
        lines.push(format!(
            "      runs: {}",
            runner_text(n, &g.conditional_runners, r)
        ));
    }
}

fn op_report<'i>(
    inv: &'i TableEventInventory,
    gt: &GlobalTriggers<'_>,
    t: &TableRef,
    op: DbOp,
) -> OpReport<'i> {
    let w = op.word();
    let events = [format!("onbefore{w}event"), format!("onafter{w}event")];
    let names = [
        format!("on{w}"),
        format!("onbefore{w}"),
        format!("onafter{w}"),
    ];
    OpReport {
        subs: inv
            .subscribers_of(t)
            .filter(|s| events.contains(&s.event.fold_identifier()))
            .collect(),
        triggers: inv
            .triggers_of(t)
            .filter(|x| x.field.is_none() && names.contains(&x.name.fold_identifier()))
            .collect(),
        may_match: inv
            .unreadable
            .iter()
            .filter(|u| events.iter().any(|e| u.may_match(t, e)))
            .collect(),
        global: Some(gt.verdict(t, op)),
        triggers_unseen: inv.triggers_unseen(t),
        run_trigger_only: true,
        conditional_ref: None,
    }
}

/// The validate events and triggers, per field that has any.
fn validate_reports<'i>(
    inv: &'i TableEventInventory,
    t: &TableRef,
) -> (Vec<(String, OpReport<'i>)>, Vec<&'i UnreadableSub>) {
    let events = ["onbeforevalidateevent", "onaftervalidateevent"];
    // The table's validate subscribers and field triggers, keyed by folded
    // field, read off the inventories once (not once per field).
    let subs: Vec<(String, &TableEventSub)> = inv
        .subscribers_of(t)
        .filter(|s| events.contains(&s.event.fold_identifier().as_str()))
        .filter_map(|s| s.element.as_deref().map(|e| (e.fold_identifier(), s)))
        .collect();
    let triggers: Vec<(String, &TableTrigger)> = inv
        .triggers_of(t)
        .filter_map(|x| x.field.as_deref().map(|f| (f.fold_identifier(), x)))
        .collect();
    // Trigger fields first: they keep the field's declared spelling, which
    // the stable sort and dedup below then keep.
    let mut fields: Vec<String> = triggers
        .iter()
        .filter_map(|(_, x)| x.field.clone())
        .chain(subs.iter().filter_map(|(_, s)| s.element.clone()))
        .collect();
    fields.sort_by_key(|f| f.fold_identifier());
    fields.dedup_by_key(|f| f.fold_identifier());
    let reports = fields
        .into_iter()
        .map(|f| {
            let key = f.fold_identifier();
            let r = OpReport {
                subs: subs
                    .iter()
                    .filter(|(k, _)| *k == key)
                    .map(|(_, s)| *s)
                    .collect(),
                triggers: triggers
                    .iter()
                    .filter(|(k, _)| *k == key)
                    .map(|(_, x)| *x)
                    .collect(),
                may_match: Vec::new(),
                global: None,
                // Reported once for the table's validate answer instead.
                triggers_unseen: false,
                run_trigger_only: false,
                conditional_ref: None,
            };
            (f, r)
        })
        .collect();
    let may = inv
        .unreadable
        .iter()
        .filter(|u| events.iter().any(|e| u.may_match(t, e)))
        .collect();
    (reports, may)
}

/// What was searched and what was not, the same for every table.
/// One thing not searched: its text, and the package when it is one.
struct NotSearched {
    text: String,
    app: Option<(String, String)>,
}

impl NotSearched {
    fn json(&self) -> Value {
        json!({
            "what": self.text,
            "app": self.app.as_ref().map(|a| &a.0),
            "appId": self.app.as_ref().map(|a| &a.1),
        })
    }
}

/// The per-package gap of a symbol-only app that declares a table or table
/// extension.
fn trigger_gap(name: &str) -> String {
    format!(
        "triggers of the tables and table extensions of {name} (symbols only: a symbol file holds no table trigger)"
    )
}

/// `t`'s trigger gaps: the symbol-only apps that declare or extend THIS
/// table (the answer's overall list names every such app).
fn table_trigger_gaps(inv: &TableEventInventory, t: &TableRef, n: &Names) -> Vec<NotSearched> {
    inv.unseen_trigger_apps_of(t)
        .map(|guid| NotSearched {
            text: trigger_gap(&n.of(guid)),
            app: Some((n.of(guid), guid.to_string())),
        })
        .collect()
}

/// The per-package gap of a symbol-only app that declares a codeunit.
fn local_gap(name: &str) -> String {
    format!("local event subscribers of {name} (symbols only: a symbol file holds no local method)")
}

fn searched(
    inv: &TableEventInventory,
    single_app: bool,
    n: &Names,
) -> (Vec<String>, Vec<NotSearched>) {
    let searched = inv
        .apps
        .iter()
        .filter(|a| a.source)
        .map(|a| n.of(&a.guid))
        .collect();
    let mut not: Vec<NotSearched> = inv
        .unseen_code_apps()
        .map(|a| NotSearched {
            text: local_gap(&n.of(&a.guid)),
            app: Some((n.of(&a.guid), a.guid.clone())),
        })
        .collect();
    for a in inv.unseen_trigger_apps() {
        not.push(NotSearched {
            text: trigger_gap(&n.of(&a.guid)),
            app: Some((n.of(&a.guid), a.guid.clone())),
        });
    }
    for (name, guid) in &n.missing {
        not.push(NotSearched {
            text: format!("{name} ({guid}) (declared, package not found)"),
            app: Some((name.clone(), guid.clone())),
        });
    }
    if single_app {
        not.push(NotSearched {
            text: "the dependencies (--single-app)".to_string(),
            app: None,
        });
    }
    not.push(NotSearched {
        text: "apps not loaded here (extensions that depend on this workspace, other extensions installed in a tenant)"
            .to_string(),
        app: None,
    });
    (searched, not)
}

/// One conditional global-trigger fact (design-mantra 17: a conditional fact
/// is followed, kept as its own labelled class and shown once per answer):
/// its verdict and the requested tables and operations it applies to.
struct ConditionalGroup {
    id: String,
    /// The fact: its verdict (reason) and setups. Its runners differ per
    /// operation (`OnDatabaseInsert` runs on insert) and are kept per op.
    verdict: OpVerdict,
    /// The subscribers that may run, per operation, with the conditions of
    /// those that only may.
    runners: Vec<OpRunners>,
    /// Each requested table it applies to, with its operations, in order.
    applies: Vec<(TableRef, Vec<DbOp>)>,
}

/// One operation's runners, and the conditions of those that only may run.
type OpRunners = (DbOp, Vec<RoutineLoc>, Vec<(RoutineLoc, String)>);

/// The same conditional fact: the same reason and setups.
fn same_fact(a: &OpVerdict, b: &OpVerdict) -> bool {
    a.verdict == b.verdict && a.setups == b.setups
}

impl ConditionalGroup {
    /// File `g` (for `t`'s `op`) under its group, a new one when no group
    /// holds the same fact (and, for an op it already holds, the same
    /// runners); its id.
    fn file(groups: &mut Vec<ConditionalGroup>, g: &OpVerdict, t: &TableRef, op: DbOp) -> String {
        let i = match groups.iter().position(|c| {
            same_fact(&c.verdict, g)
                && c.runners
                    .iter()
                    .all(|(o, r, k)| *o != op || (*r == g.runners && *k == g.conditional_runners))
        }) {
            Some(i) => i,
            None => {
                groups.push(ConditionalGroup {
                    id: format!("c{}", groups.len() + 1),
                    verdict: g.clone(),
                    runners: Vec::new(),
                    applies: Vec::new(),
                });
                groups.len() - 1
            }
        };
        let c = &mut groups[i];
        if !c.runners.iter().any(|(o, _, _)| *o == op) {
            c.runners
                .push((op, g.runners.clone(), g.conditional_runners.clone()));
            c.runners.sort_by_key(|(o, _, _)| *o);
        }
        match c.applies.iter_mut().find(|(x, _)| x.is(t)) {
            // The same table asked twice (by name and by number): once.
            Some((_, ops)) => {
                if !ops.contains(&op) {
                    ops.push(op);
                }
            }
            None => c.applies.push((t.clone(), vec![op])),
        }
        c.id.clone()
    }

    /// Each runner once, with the operations it runs on and, when it only
    /// may run, why.
    fn runner_ops(&self) -> Vec<(&RoutineLoc, Vec<DbOp>, Option<&str>)> {
        let mut out: Vec<(&RoutineLoc, Vec<DbOp>, Option<&str>)> = Vec::new();
        for (op, rs, conds) in &self.runners {
            for r in rs {
                match out.iter_mut().find(|(x, _, _)| *x == r) {
                    Some((_, ops, _)) => ops.push(*op),
                    None => out.push((r, vec![*op], runner_condition(conds, r))),
                }
            }
        }
        out.sort_by(|a, b| a.0.cmp(b.0));
        out
    }

    /// The operations it applies to, in order.
    fn ops(&self) -> Vec<DbOp> {
        DbOp::ALL
            .into_iter()
            .filter(|op| self.applies.iter().any(|(_, ops)| ops.contains(op)))
            .collect()
    }

    /// Whether every table (not only the requested ones) gets this fact for
    /// each of its operations: no setup names a table for it (a literal
    /// setup making one table `On` makes the claim false), and a table no
    /// literal names gets this fact.
    fn every_table(&self, gt: &GlobalTriggers<'_>) -> bool {
        self.runners.iter().all(|(op, rs, conds)| {
            let any = gt.any_table(*op);
            gt.table_independent(*op)
                && same_fact(&any, &self.verdict)
                && any.runners == *rs
                && any.conditional_runners == *conds
        })
    }

    fn json(&self, n: &Names, gt: &GlobalTriggers<'_>) -> Value {
        let mut v = global_json(n, &self.verdict);
        v["runners"] = json!(
            self.runner_ops()
                .into_iter()
                .map(|(r, ops, cond)| {
                    let mut x = n.loc_json(r);
                    x["ops"] = json!(ops.iter().map(|o| o.word()).collect::<Vec<_>>());
                    x["condition"] = json!(cond);
                    x
                })
                .collect::<Vec<_>>()
        );
        v["id"] = json!(self.id);
        v["kind"] = json!("global-triggers");
        v["everyTable"] = json!(self.every_table(gt));
        v["ops"] = json!(self.ops().iter().map(|o| o.word()).collect::<Vec<_>>());
        v["tables"] = json!(
            self.applies
                .iter()
                .map(|(t, ops)| json!({
                    "id": t.id(),
                    "name": t.name,
                    "ops": ops.iter().map(|o| o.word()).collect::<Vec<_>>(),
                }))
                .collect::<Vec<_>>()
        );
        v
    }

    fn human(&self, n: &Names, gt: &GlobalTriggers<'_>, lines: &mut Vec<String>) {
        lines.push(format!(
            "  {}: global triggers ({}); when on it {GLOBAL_RUNS}",
            self.id,
            self.verdict.verdict.reason().unwrap_or_default()
        ));
        let ops: Vec<&str> = self.ops().iter().map(|o| o.word()).collect();
        if self.every_table(gt) {
            lines.push(format!("    applies to: every table — {}", ops.join(", ")));
        } else {
            for (t, ops) in &self.applies {
                let number = t.number.map_or_else(String::new, |n| format!("{n} "));
                lines.push(format!(
                    "    applies to: Table {number}\"{}\" — {}",
                    t.name,
                    ops.iter().map(|o| o.word()).collect::<Vec<_>>().join(", ")
                ));
            }
        }
        for s in &self.verdict.setups {
            lines.push(format!("    setup: {}", n.loc_text(s)));
        }
        for (r, ops, cond) in self.runner_ops() {
            lines.push(format!(
                "    runs ({}): {}{}",
                ops.iter().map(|o| o.word()).collect::<Vec<_>>().join(", "),
                n.loc_text(r),
                cond.map_or_else(String::new, |c| format!(" [only may run: {c}]"))
            ));
        }
    }
}

fn report(
    inv: &TableEventInventory,
    lost: &crate::program::model::events::LostCode,
    req: &EventsTableRequest<'_>,
    deps: &crate::program::resolve::full::LoadedDependencies,
    n: &Names,
) -> (String, u8) {
    let gt = GlobalTriggers::new(inv);
    let (searched, not_searched) = searched(inv, req.single_app, n);
    let mut conditional: Vec<ConditionalGroup> = Vec::new();
    let mut diagnostics: Vec<String> = Vec::new();
    let mut tables_json = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    for sel in &req.tables {
        let found = select(inv, sel);
        let t = match found.as_slice() {
            [] => {
                let mut said = format!("no table '{sel}' in the loaded apps");
                if let Some(why) = lost.may_hold_the_name() {
                    said = format!("{said}; {why}");
                }
                diagnostics.push(said);
                continue;
            }
            [t] => *t,
            many => {
                diagnostics.push(format!(
                    "'{sel}' names {} tables: {}; give its internal id",
                    many.len(),
                    many.iter().map(|t| t.id()).collect::<Vec<_>>().join(", ")
                ));
                continue;
            }
        };
        let mut ops: Vec<(DbOp, OpReport<'_>)> = DbOp::ALL
            .into_iter()
            .map(|op| (op, op_report(inv, &gt, t, op)))
            .collect();
        // A conditional global trigger goes to the answer's conditional
        // section once; the op keeps a reference.
        for (op, r) in &mut ops {
            if let Some(g) = r
                .global
                .as_ref()
                .filter(|g| matches!(g.verdict, Verdict::Conditional(_)))
            {
                r.conditional_ref = Some(ConditionalGroup::file(&mut conditional, g, t, *op));
            }
        }
        let (fields, validate_may) = validate_reports(inv, t);
        let validate_answer = if fields.iter().any(|(_, r)| r.answer() == "runs") {
            "runs"
        } else if !validate_may.is_empty() || inv.triggers_unseen(t) {
            "unknown"
        } else if fields.iter().any(|(_, r)| r.answer() == "conditional") {
            "conditional"
        } else {
            "none-observed"
        };
        let number = t.number.map_or_else(String::new, |n| format!("{n} "));
        lines.push(format!(
            "Table {number}\"{}\" ({}) [{}]",
            t.name,
            n.of(&t.app_guid),
            t.id()
        ));
        lines.push(format!(
            "answer: {} · validate: {validate_answer} ({} field(s) with code)",
            ops.iter()
                .map(|(op, r)| match &r.conditional_ref {
                    // A conditional global trigger also applies: say so here.
                    Some(c) => format!("{}: {} (+{c})", op.word(), r.answer()),
                    None => format!("{}: {}", op.word(), r.answer()),
                })
                .collect::<Vec<_>>()
                .join(" · "),
            fields.len()
        ));
        // The decider's stated gap (the same for every operation), and the
        // symbol-only apps whose triggers on this table are not seen.
        let mut gaps: Vec<NotSearched> = ops
            .first()
            .and_then(|(_, r)| r.global.as_ref())
            .map(|g| {
                g.not_searched
                    .iter()
                    .map(|a| NotSearched {
                        text: local_gap(&n.of(&a.guid)),
                        app: Some((n.of(&a.guid), a.guid.clone())),
                    })
                    .collect()
            })
            .unwrap_or_default();
        gaps.extend(table_trigger_gaps(inv, t, n));
        for g in &gaps {
            lines.push(format!("  not searched: {}", g.text));
        }
        for (op, r) in &ops {
            r.human(n, op.word(), &mut lines);
        }
        for (f, r) in &fields {
            r.human(n, &format!("validate \"{f}\""), &mut lines);
        }
        for u in &validate_may {
            lines.push(format!(
                "  validate: may subscribe ({}): {}",
                u.why,
                n.loc_text(&u.subscriber)
            ));
        }
        let mut operations = serde_json::Map::new();
        for (op, r) in &ops {
            operations.insert(op.word().to_string(), r.json(n));
        }
        tables_json.push(json!({
            "selector": sel,
            "table": {"id": t.id(), "name": t.name, "number": t.number, "app": n.of(&t.app_guid), "appId": t.app_guid},
            "operations": operations,
            "notSearched": gaps.iter().map(NotSearched::json).collect::<Vec<_>>(),
            "validate": {
                "answer": validate_answer,
                "fields": fields.iter().map(|(f, r)| {
                    let mut v = r.json(n);
                    v["field"] = json!(f);
                    v
                }).collect::<Vec<_>>(),
                "mayMatch": validate_may.iter().map(|u| n.loc_json(&u.subscriber)).collect::<Vec<_>>(),
            },
        }));
        lines.push(String::new());
    }
    let exit = if tables_json.is_empty() { 2 } else { 0 };
    let text = if req.format == "json" {
        let doc = json!({
            "schema": "al-sem.table-events/2",
            "dependencies": deps.to_json(),
            "tables": tables_json,
            "conditional": conditional.iter().map(|c| c.json(n, &gt)).collect::<Vec<_>>(),
            "searched": searched,
            "notSearched": not_searched.iter().map(NotSearched::json).collect::<Vec<_>>(),
            "diagnostics": diagnostics,
        });
        serde_json::to_string_pretty(&doc).expect("json") + "\n"
    } else {
        if !conditional.is_empty() {
            lines.push("Conditional — may run depending on runtime setup:".to_string());
            for c in &conditional {
                c.human(n, &gt, &mut lines);
            }
            lines.push(String::new());
        }
        lines.push(format!(
            "searched (source read): {}",
            if searched.is_empty() {
                "none".to_string()
            } else {
                searched.join(", ")
            }
        ));
        lines.push(format!(
            "not searched: {}",
            not_searched
                .iter()
                .map(|n| n.text.as_str())
                .collect::<Vec<_>>()
                .join("; ")
        ));
        lines.push(
            "none-observed: no subscriber or trigger of the table and no global trigger that is on, in the apps searched (a conditional global trigger is marked (+cN) and listed above); not a proof for the apps not searched"
                .to_string(),
        );
        for d in &diagnostics {
            lines.push(format!("{CMD}: {d}"));
        }
        let mut text = lines.join("\n");
        text.push('\n');
        deps.prefix_human(text)
    };
    (text, exit)
}

/// The global-trigger verdict census over every table of the catalog
/// (`--census`): per operation, how many tables get each verdict, the
/// any-table verdict and the runner count.
fn census(inv: &TableEventInventory) -> Value {
    let gt = GlobalTriggers::new(inv);
    let mut ops = serde_json::Map::new();
    for op in DbOp::ALL {
        let mut counts = std::collections::BTreeMap::<&str, usize>::new();
        for t in &inv.tables {
            *counts.entry(gt.verdict(t, op).verdict.word()).or_default() += 1;
        }
        let any = gt.any_table(op);
        ops.insert(
            op.word().to_string(),
            json!({
                "tables": counts,
                "anyTable": any.verdict.word(),
                "anyTableReason": any.verdict.reason(),
                "runners": any.runners.len(),
                "setups": any.setups.len(),
            }),
        );
    }
    json!({
        "tables": inv.tables.len(),
        "globalSubscribers": inv.global.len(),
        "symbolOnlyAppsWithCodeunits": inv.unseen_code_apps().count(),
        "ops": ops,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::program::model::table_events::InventoryApp;

    /// Review r1 item 3, the answer: an inventory holding only a may-match
    /// entry (an object-unresolved subscription naming `T Doc`'s insert
    /// event), stated by assignment, makes T Doc's insert `unknown` with the
    /// reason, and leaves its delete `none-observed`.
    ///
    /// DISCRIMINATION (2026-11-25): leaving `may_match` out of
    /// `OpReport::answer` fails it (`none-observed`).
    #[test]
    fn a_may_match_entry_makes_its_operation_unknown() {
        let t_doc = TableRef {
            app_guid: "a".into(),
            number: Some(50100),
            name: "T Doc".into(),
        };
        let inv = TableEventInventory {
            tables: vec![t_doc.clone()],
            unreadable: vec![UnreadableSub {
                object_type_lc: Some("table".into()),
                publisher_id: None,
                publisher_name_lc: Some("t doc".into()),
                event_lc: Some("onafterinsertevent".into()),
                element_lc: None,
                subscriber: RoutineLoc {
                    routine: "Codeunit \"T Subs\"::DocAfterInsert".into(),
                    routine_key: String::new(),
                    model_id: None,
                    app_guid: "a".into(),
                    path: "src/Probe.al".into(),
                    line: 1,
                    workspace: true,
                },
                why: "object unresolved".into(),
            }],
            ..Default::default()
        };
        let gt = GlobalTriggers::new(&inv);
        let insert = op_report(&inv, &gt, &t_doc, DbOp::Insert);
        assert_eq!(insert.answer(), "unknown");
        let names = Names {
            by_guid: Default::default(),
            missing: Vec::new(),
        };
        assert_eq!(
            insert.json(&names)["mayMatch"][0]["why"],
            "object unresolved"
        );
        assert_eq!(
            op_report(&inv, &gt, &t_doc, DbOp::Delete).answer(),
            "none-observed"
        );
    }

    /// Review r2 item 5: two symbol-only apps, each declaring one table
    /// (stated by assignment). A table's trigger gap names only the app that
    /// declares or extends it.
    ///
    /// DISCRIMINATION (2026-11-25): `table_trigger_gaps` naming every
    /// `unseen_trigger_apps()` (the old per-table gap) fails it
    /// (`["s1", "s2"]` for S One).
    #[test]
    fn a_table_trigger_gap_names_only_the_apps_of_that_table() {
        let table = |app: &str, number: i64, name: &str| TableRef {
            app_guid: app.into(),
            number: Some(number),
            name: name.into(),
        };
        let (s1, s2) = (table("s1", 50300, "S One"), table("s2", 50301, "S Two"));
        let app = |guid: &str| InventoryApp {
            guid: guid.into(),
            name: guid.into(),
            version: "1.0.0.0".into(),
            source: false,
            codeunits: 0,
            table_objects: 1,
            dependency_missing: false,
        };
        let inv = TableEventInventory {
            tables: vec![s1.clone(), s2.clone()],
            apps: vec![app("s1"), app("s2")],
            unseen_triggers: vec![(s1.clone(), "s1".into()), (s2.clone(), "s2".into())],
            ..Default::default()
        };
        let names = Names {
            by_guid: Default::default(),
            missing: Vec::new(),
        };
        let apps = |t: &TableRef| -> Vec<String> {
            table_trigger_gaps(&inv, t, &names)
                .into_iter()
                .map(|g| g.app.unwrap().1)
                .collect()
        };
        assert_eq!(apps(&s1), ["s1"]);
        assert_eq!(apps(&s2), ["s2"]);
    }

    /// sol r1 item 7: a run-time setup for every table beside a literal
    /// setup making A `On` (stated by assignment). B's conditional entry is
    /// not "every table" (A does not get it), and B asked twice (by name and
    /// by number) lists insert once.
    ///
    /// DISCRIMINATION (2026-11-25): `every_table` without
    /// `table_independent` fails it (`true`); `ConditionalGroup::file`
    /// pushing the op again for a table it holds fails it (`[insert, insert]`).
    #[test]
    fn a_conditional_entry_states_only_what_it_covers() {
        use crate::program::model::global_triggers::{FlagSet, SetupScope, TableLiteral};
        use crate::program::model::table_events::GlobalTriggerSub;
        let table = |name: &str, n: i64| TableRef {
            app_guid: "a".into(),
            number: Some(n),
            name: name.into(),
        };
        let (a, b) = (table("A", 1), table("B", 2));
        let at = |routine: &str| RoutineLoc {
            routine: routine.into(),
            routine_key: String::new(),
            model_id: None,
            app_guid: "a".into(),
            path: String::new(),
            line: 0,
            workspace: true,
        };
        let sub = |event: &str, routine: &str, flag: Option<FlagSet>| GlobalTriggerSub {
            event: event.into(),
            event_lc: event.fold_identifier(),
            channel: crate::program::model::global_triggers::Channel::GlobalTriggers,
            subscriber: at(routine),
            manual: false,
            setup: flag.map(|f| SetupScope::Read {
                filter: Vec::new(),
                flags: [f, FlagSet::Never, FlagSet::Never, FlagSet::Never],
            }),
            republishes: false,
            preproc: Vec::new(),
            presence: Presence::Yes,
        };
        let inv = TableEventInventory {
            tables: vec![a.clone(), b.clone()],
            global: vec![
                sub("OnDatabaseInsert", "Run", None),
                sub(
                    "GetDatabaseTableTriggerSetup",
                    "Data",
                    Some(FlagSet::Runtime("a run-time test".into())),
                ),
                sub(
                    "GetDatabaseTableTriggerSetup",
                    "Lit",
                    Some(FlagSet::ForTables(vec![TableLiteral::Name("a".into())])),
                ),
            ],
            ..Default::default()
        };
        let gt = GlobalTriggers::new(&inv);
        assert_eq!(gt.verdict(&a, DbOp::Insert).verdict, Verdict::On);
        let vb = gt.verdict(&b, DbOp::Insert);
        assert!(matches!(vb.verdict, Verdict::Conditional(_)), "{vb:?}");
        let mut groups = Vec::new();
        ConditionalGroup::file(&mut groups, &vb, &b, DbOp::Insert);
        ConditionalGroup::file(&mut groups, &vb, &b, DbOp::Insert);
        assert_eq!(groups.len(), 1);
        assert!(!groups[0].every_table(&gt), "A is On, not conditional");
        assert_eq!(groups[0].applies, vec![(b.clone(), vec![DbOp::Insert])]);
    }
}
