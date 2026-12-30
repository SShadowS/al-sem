//! ENG-201: the global database triggers a cone's writes may run, which no answer follows, so that
//! `prove` gives no firm `no` past them.
//!
//! A write of a stored record runs the `OnDatabase<Op>` subscribers when a setup turns the table on,
//! `RunTrigger = false` included (measured on BC 28.4, see
//! [`crate::program::model::global_triggers`], which decides per table and operation). It runs none
//! for a temporary record, and none for `Truncate`, whose filtered form was not measured.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::dependencies::version_below;
use crate::engine::l4::effect_lattice::TempStateKind;
use crate::engine::l5::literal_reach::OpsRun;
use crate::engine::l5::prove::{BlockerAnchor, ProveBlocker};
use crate::engine::l5::snapshot::CapabilitySnapshot;
use crate::engine::l5::undecided_calls::UndecidedCalls;
use crate::engine::root_classification::is_setup_trigger;
use crate::program::body::features::{PAnchor, TempKind, temp_state_suppresses};
use crate::program::model::calls::CallTarget;
use crate::program::model::declaring::DeclaringObjects;
use crate::program::model::global_triggers::{DbOp, GlobalTriggers, OpVerdict, Verdict};
use crate::program::model::platform_natives::SYSTEM_APP;
use crate::program::model::record_types::op_variable_lc;
use crate::program::model::table_events::{TableEventInventory, TableRef};
use crate::program::model::workspace::{Model, ModelRecordOperation, ModelRoutine};
use crate::program::recordref_table::Binding;
use al_syntax::IdentifierFoldExt as _;

/// A write in a root's cone that code may run on a record not known to be temporary, by its place in
/// the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct StoredWrite {
    routine: u32,
    op: u32,
    /// The root's parameter whose record it writes, when that decides.
    pub param: Option<u32>,
}

impl StoredWrite {
    pub(crate) fn at(self, model: &Model) -> (&ModelRoutine, &ModelRecordOperation) {
        let r = &model.workspace.routines[self.routine as usize];
        (r, &r.record_operations[self.op as usize])
    }
}

/// The global trigger a record operation runs.
fn trigger_of(op: &ModelRecordOperation) -> Option<DbOp> {
    match op.op.fold_identifier().as_str() {
        "insert" => Some(DbOp::Insert),
        "modify" | "modifyall" => Some(DbOp::Modify),
        "delete" | "deleteall" => Some(DbOp::Delete),
        "rename" => Some(DbOp::Rename),
        _ => None,
    }
}

/// The model's routines with a write that runs a global trigger, by stable id.
pub(crate) fn writers(model: &Model) -> HashMap<&str, Vec<u32>> {
    let mut out: HashMap<&str, Vec<u32>> = HashMap::new();
    for (i, r) in model.workspace.routines.iter().enumerate() {
        if r.record_operations.iter().any(|o| trigger_of(o).is_some()) {
            let ix = u32::try_from(i).expect("a routine index fits u32");
            out.entry(r.stable_routine_id.as_str())
                .or_default()
                .push(ix);
        }
    }
    out
}

/// The writes of the routines `visited` from `root`, less those `ran` rules out (it rules out nothing
/// when its search stopped at its limit) and those on a record that is temporary at the root. A write
/// ruled out because the loaded subscribers keep a value stays out: the `no` then raises that event,
/// so it states `loaded-subscribers`.
pub(crate) fn stored_writes<'v>(
    model: &Model,
    tree: &CapabilitySnapshot,
    writers: &HashMap<&str, Vec<u32>>,
    root: &str,
    visited: impl Iterator<Item = &'v str>,
    ran: &OpsRun,
) -> Vec<StoredWrite> {
    let mut out = Vec::new();
    // Per operation on a record handed over: what the root makes of it.
    let mut handed: Option<HashMap<&str, Vec<&TempStateKind>>> = None;
    for &routine in visited.filter_map(|v| writers.get(v)).flatten() {
        let r = &model.workspace.routines[routine as usize];
        for (op, o) in r.record_operations.iter().enumerate() {
            let temp = o.temp_state.get(r);
            if trigger_of(o).is_none()
                || temp_state_suppresses(temp)
                || ran.rules_out(&r.stable_routine_id, &o.id)
            {
                continue;
            }
            let op = u32::try_from(op).expect("an operation index fits u32");
            let mut add = |param| out.push(StoredWrite { routine, op, param });
            let states = temp
                .filter(|t| t.kind == TempKind::ParameterDependent)
                .and_then(|_| {
                    let of = || states_at(tree, root);
                    handed.get_or_insert_with(of).get(o.id.as_str())
                });
            match states {
                // Stored, not known, or a record lost on the way.
                None => add(None),
                Some(states) => {
                    for s in states {
                        match s {
                            TempStateKind::Known(true) => {}
                            TempStateKind::ParameterDependent(i) => add(Some(*i)),
                            _ => add(None),
                        }
                    }
                }
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// Per operation id, the states its record has at `root`.
fn states_at<'t>(
    tree: &'t CapabilitySnapshot,
    root: &str,
) -> HashMap<&'t str, Vec<&'t TempStateKind>> {
    let pd = &tree.pd_solution;
    let mut out: HashMap<&str, Vec<&TempStateKind>> = HashMap::new();
    for &i in pd.by_routine.get(root).into_iter().flatten() {
        let s = &pd.states[i];
        if let Some(op) = tree.capability_facts[s.producer_fact].witness_operation_id() {
            out.entry(op).or_default().push(&s.temp_state);
        }
    }
    out
}

/// Microsoft's tables that Base Application's change log logs whatever its setup says (codeunit 423 "Change
/// Log Management", `IsAlwaysLoggedTable`), so their global triggers run on every write in a normal
/// session (measured on BC 28.4 for "Tenant Permission Set"). By app and number: another app's table of
/// the same name is not one, and Base Application needs no source for it. `since`: the first Base
/// Application they were read in; an older one keeps the exception. A list that misses a table keeps
/// the exception too, never a firm `no`. For a new BC version, compare it with Microsoft's source
/// (docs/new-bc-version.md).
struct AlwaysLogged {
    app: &'static str,
    since: &'static str,
    tables: &'static [(i64, &'static str)],
}

const BASE_APPLICATION: &str = "437dbf0e-84ff-417a-965d-ed2bb9650972";

const ALWAYS_LOGGED: [AlwaysLogged; 4] = [
    // Codeunit 423, Base Application 28.1 and 29.0: the platform's tables.
    AlwaysLogged {
        app: SYSTEM_APP,
        since: "28.1",
        tables: &[
            (2_000_000_120, "User"),
            (2_000_000_121, "User Property"),
            (2_000_000_053, "Access Control"),
            (2_000_000_004, "Permission Set"),
            (2_000_000_005, "Permission"),
            (2_000_000_253, "Tenant Permission Set Rel."),
            (2_000_000_165, "Tenant Permission Set"),
            (2_000_000_166, "Tenant Permission"),
        ],
    },
    // The same list: System Application's.
    AlwaysLogged {
        app: "63ca2fa4-4f03-4f2b-a480-172fef340d3f",
        since: "28.1",
        tables: &[(9004, "Plan"), (9005, "User Plan")],
    },
    // The same list: Base Application's own.
    AlwaysLogged {
        app: BASE_APPLICATION,
        since: "28.1",
        tables: &[
            (402, "Change Log Setup"),
            (403, "Change Log Setup (Table)"),
            (404, "Change Log Setup (Field)"),
            (1366, "Field Monitoring Setup"),
        ],
    },
    // Codeunit "Financial Report Auditing", Base Application 29.0 (not in 28.1).
    AlwaysLogged {
        app: BASE_APPLICATION,
        since: "29.0",
        tables: &[
            (84, "Acc. Schedule Name"),
            (88, "Financial Report"),
            (89, "Financial Report User Filters"),
            (333, "Column Layout Name"),
            (764, "Fin. Report Excel Template"),
            (8360, "Financial Report Schedule"),
            (8361, "Financial Report Export Log"),
            (8362, "Financial Report Recipient"),
            (8371, "Financial Report Package"),
            (8372, "Fin. Report Package Report"),
            (8373, "Fin. Report Package Schedule"),
            (8374, "Fin. Report Package Recipient"),
            (8375, "Fin. Rep. Package Export Log"),
            (8390, "Financial Report Audit Log"),
            (8391, "Financial Report Category"),
            (8395, "Financial Report Status"),
        ],
    },
];

/// Whether the loaded Base Application logs every write on `t`.
fn always_logged(t: &TableRef, inv: &TableEventInventory) -> bool {
    let mut base = (inv.apps.iter()).filter(|a| a.guid.eq_ignore_ascii_case(BASE_APPLICATION));
    base.any(|base| {
        ALWAYS_LOGGED.iter().any(|l| {
            l.app.eq_ignore_ascii_case(&t.app_guid)
                && l.tables.iter().any(|(n, _)| t.number == Some(*n))
                && !version_below(&base.version, l.since)
        })
    })
}

/// Whether the routine `root` runs only while its app is installed or upgraded, where the change log
/// logs nothing: a trigger the platform runs then, or a local procedure of such a codeunit that only
/// such code calls. Anything else of the codeunit may run in a normal session, and is logged there
/// (measured on BC 28.4).
fn runs_only_in_setup(model: &Model, root: &str) -> bool {
    let routines = &model.workspace.routines;
    let objects = DeclaringObjects::new(&model.workspace.objects);
    let mut todo: Vec<&ModelRoutine> = (routines.iter())
        .filter(|r| r.stable_routine_id == root)
        .collect();
    let mut seen: BTreeSet<&str> = todo.iter().map(|r| r.id.as_str()).collect();
    let mut in_setup = false;
    let undecided = UndecidedCalls::of(model);
    while let Some(r) = todo.pop() {
        if objects.of(r).is_some_and(|o| is_setup_trigger(r, o)) {
            in_setup = true;
            continue;
        }
        let local = r.widest_access() == Some("local");
        if r.kind != "procedure" || !local || model.may_have_unseen_caller(r) {
            return false;
        }
        let decided = (model.calls.kept_edges().iter())
            .filter(|e| match &e.target {
                CallTarget::One(to) => *to == r.id,
                // One of several overloads the call may mean is called too.
                CallTarget::OneOf { ids, .. } => ids.contains(&r.id),
                // Asked below, by name.
                CallTarget::NotKnown => false,
            })
            .map(|e| &routines[e.from_ix.get()]);
        for caller in decided.chain(undecided.to(r).map(|(caller, _)| caller)) {
            if seen.insert(&caller.id) {
                todo.push(caller);
            }
        }
    }
    in_setup
}

/// The last names, folded, of the tables that the RecordRef of `op` is opened with (ENG-1302: such a
/// name may be another table's, and the write then has none).
fn opened_names(r: &ModelRoutine, op: &ModelRecordOperation) -> Vec<String> {
    let vars = &r.variables;
    let var = op_variable_lc(vars.own(), vars.globals(), &op.record_variable_name);
    (r.recordref_bindings.iter())
        .filter(|(v, _)| *v == var)
        .flat_map(|(_, bindings)| bindings)
        .filter_map(|b| match b {
            Binding::Table { reference, .. } => Some(reference.fold_identifier()),
            Binding::GetTable(_) => None,
        })
        .collect()
}

/// The blocker kind of a write whose global trigger is not followed and certainly runs, at least where
/// the write is on the table it names.
pub(crate) const NOT_FOLLOWED: &str = "global-trigger-not-followed";

/// Why a `no` of `root` that rests on `writes` is none: a global trigger that is on whatever the data
/// says, by a setup that turns it on without a condition or as [`always_logged`]. One per table and
/// operation, at the first place. `g`: what was not followed.
pub(crate) fn blockers(
    model: &Model,
    root: &str,
    writes: &[StoredWrite],
    g: &NotFollowed,
) -> Vec<ProveBlocker> {
    let inv = model.events.tables();
    let triggers = GlobalTriggers::new(inv);
    let in_setup = std::cell::OnceCell::new();
    let place = |a: &PAnchor| (a.source_unit_id.to_string(), a.start_line, a.start_column);
    let tables = std::cell::OnceCell::new();
    // `None`: a table not known, whose trigger runs for certain only where it does for any table.
    // The last: a table that the write may be on.
    let mut out: BTreeMap<(Option<&TableRef>, DbOp, bool), &PAnchor> = BTreeMap::new();
    for w in writes {
        let (r, op) = w.at(model);
        let Some(kind) = trigger_of(op) else { continue };
        let on = |t: Option<&TableRef>| {
            let verdict = t.map_or_else(|| triggers.any_table(kind), |t| triggers.verdict(t, kind));
            verdict.verdict == Verdict::On
                || t.is_some_and(|t| always_logged(t, inv))
                    && !in_setup.get_or_init(|| runs_only_in_setup(model, root))
        };
        let t = op.table_id.as_deref().and_then(|t| triggers.table(t));
        let mut runs: Vec<_> = on(t).then_some((t, kind, false)).into_iter().collect();
        if t.is_none() && runs.is_empty() {
            let opened = opened_names(r, op);
            let tables: &Vec<TableRef> = tables.get_or_init(|| triggers.tables_named_or_declared());
            // A table of two names in two builds is one `TableRef`, under one of them.
            let by_name: Vec<&TableRef> = (model.workspace.tables.iter())
                .filter(|t| !opened.is_empty() && opened.contains(&t.name.fold_identifier()))
                .filter_map(|t| triggers.table(&t.id))
                .collect();
            runs = (tables.iter())
                .filter(|t| opened.contains(&t.name.fold_identifier()) || by_name.contains(t))
                .filter(|t| on(Some(t)))
                .map(|t| (Some(t), kind, true))
                .collect();
        }
        for key in runs {
            let at = out.entry(key).or_insert(&op.source_anchor);
            if place(&op.source_anchor) < place(at) {
                *at = &op.source_anchor;
            }
        }
    }
    out.into_iter()
        .map(|((table, op, maybe), at)| ProveBlocker {
            kind: NOT_FOLLOWED,
            detail: format!(
                "every {} on {} {} a global trigger in a normal session, unless the record is \
                 temporary; {}",
                op.word(),
                table.map_or("any table", |t| &t.name),
                if maybe { "may run" } else { "runs" },
                g.who()
            ),
            anchor: Some(BlockerAnchor {
                source_kind: "source".to_string(),
                file: Some(at.source_unit_id.to_string()),
                line: Some(at.start_line),
                column: Some(at.start_column),
                excerpt: None,
            }),
        })
        .collect()
}

/// What a `no` did not follow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NotFollowed {
    /// The subscribers read that may run.
    pub subscribers: usize,
    /// The apps loaded without their source, id and name: a symbol file holds no local subscriber, so
    /// any of them may turn a table on. The same code gets no firmer a `no` where less of it is read.
    pub not_searched: Vec<(String, String)>,
    /// One of them certainly runs ([`blockers`]), so the answer is `unknown`, not a `no` that says so.
    pub certain: bool,
    /// The answer is one of `commit-between`: the writes may stand anywhere in the routine.
    pub anywhere: bool,
}

impl NotFollowed {
    /// The JSON label of a `no` that rests on it.
    pub(crate) const LABEL: &'static str = "global-triggers-not-followed";

    /// What the global triggers may run on `writes`; `None` when every app was read and no setup turns
    /// one on.
    pub(crate) fn of(model: &Model, writes: &[StoredWrite]) -> Option<NotFollowed> {
        if writes.is_empty() {
            return None;
        }
        let inv = model.events.tables();
        let not_searched: Vec<_> = (inv.unseen_code_apps())
            // The platform's own package declares its built-ins, no AL code.
            .filter(|a| !a.guid.eq_ignore_ascii_case(SYSTEM_APP))
            .map(|a| (a.guid.clone(), a.name.clone()))
            .collect();
        let mut on = !not_searched.is_empty();
        let triggers = GlobalTriggers::new(inv);
        let asked: BTreeSet<(DbOp, Option<&str>)> = writes
            .iter()
            .filter_map(|w| {
                let (_, op) = w.at(model);
                let kind = trigger_of(op)?;
                // Where no setup names a table, one answer stands for all.
                let table = (op.table_id.as_deref()).filter(|_| !triggers.table_independent(kind));
                Some((kind, table))
            })
            .collect();
        let mut subscribers = BTreeSet::new();
        let mut add = |v: OpVerdict| {
            if v.verdict != Verdict::Off {
                on = true;
                subscribers.extend(v.runners);
            }
        };
        for (op, table) in asked {
            match table.and_then(|t| triggers.table(t)) {
                Some(t) => add(triggers.verdict(t, op)),
                // A table not known may be any, and one that no loaded app declares.
                None => {
                    add(triggers.any_table(op));
                    if !triggers.table_independent(op) {
                        for t in &triggers.tables_named_or_declared() {
                            add(triggers.verdict(t, op));
                        }
                    }
                }
            }
        }
        on.then_some(NotFollowed {
            subscribers: subscribers.len(),
            not_searched,
            certain: false,
            anywhere: false,
        })
    }

    /// `global trigger: 1 subscriber not followed, those of Base Application not readable`.
    pub(crate) fn words(&self) -> String {
        format!("global trigger: {}", self.who())
    }

    fn who(&self) -> String {
        use crate::engine::l5::routine_rollup::plural;
        const NAMED: usize = 3;
        let mut apps: Vec<String> = (self.not_searched.iter().take(NAMED))
            .map(|(_, name)| name.clone())
            .collect();
        if let Some(more) = self.not_searched.len().checked_sub(NAMED + 1) {
            apps.push(plural(more + 1, "more app", "more apps"));
        }
        let last = apps.pop();
        let of = match (apps.is_empty(), last) {
            (_, None) => String::new(),
            (true, Some(last)) => format!(" of {last}"),
            (false, Some(last)) => format!(" of {} and {last}", apps.join(", ")),
        };
        let read = plural(self.subscribers, "subscriber", "subscribers");
        match (self.subscribers, of.as_str()) {
            (0, _) => format!("subscribers{of} not readable"),
            (_, "") => format!("{read} not followed"),
            _ => format!("{read} not followed, those{of} not readable"),
        }
    }

    pub(crate) fn json(&self) -> serde_json::Value {
        let mut v = serde_json::json!({"followed": false, "subscribers": self.subscribers});
        if !self.not_searched.is_empty() {
            let ids = self.not_searched.iter().map(|(guid, _)| guid.as_str());
            v["notSearchedAppIds"] = ids.collect();
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::l4::cone_derived::WitnessScope;
    use crate::engine::l5::digest::wave2_index_tests::tree_over;

    /// A search that stopped at its limit rules nothing out, so every write in the cone counts, also
    /// one that no route runs. The stopped search is stated by hand (`OpsRun::default()`); that a
    /// finished one leaves the write out is `InsertBehindFalse` in `cli_eng201_global_triggers.rs`.
    #[test]
    fn a_search_that_stopped_leaves_every_write_in() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("app.json"),
            r#"{"id":"20120120-0000-4000-8000-000000000202","name":"GW","publisher":"t","version":"1.0.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("a.al"),
            r#"table 50100 "GW T" { fields { field(1; K; Integer) { } } }
codeunit 50101 "GW Work"
{
    procedure Root()
    var
        Kept: Record "GW T" temporary;
    begin
        Kept.Insert();
        InsertIf(false);
    end;

    local procedure InsertIf(Doing: Boolean)
    var
        R: Record "GW T";
    begin
        if Doing then
            R.Insert();
    end;
}
"#,
        )
        .unwrap();
        let (base, tree) = tree_over(dir.path(), WitnessScope::All);
        let model = &base.resolved;
        let id = |name: &str| {
            let mut of = model.workspace.routines.iter().filter(|r| r.name == name);
            of.next().unwrap().stable_routine_id.as_str()
        };
        let (root, callee) = (id("Root"), id("InsertIf"));
        let writes = stored_writes(
            model,
            &tree,
            &writers(model),
            root,
            [root, callee].into_iter(),
            &OpsRun::default(),
        );
        let at: Vec<&str> = writes.iter().map(|w| w.at(model).0.name.as_str()).collect();
        assert_eq!(at, ["InsertIf"]);
    }

    /// [`ALWAYS_LOGGED`] against a checkout of Microsoft's source (`BCAPPS`): the same tables, those of
    /// Base Application under the same numbers, and no further codeunit that adds some. Last compared
    /// on 2026-12-27, by a script outside this test: Base Application 29.0, and the platform's numbers
    /// with the symbols of `System` 28.0.
    #[test]
    #[ignore = "needs Microsoft's source: run it for a new BC version"]
    fn always_logged_is_microsofts_list() {
        fn walk(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let path = e.unwrap().path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().is_some_and(|x| x == "al") {
                    let text = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned();
                    let name = path.file_name().unwrap().to_string_lossy();
                    out.push((name.into_owned(), text));
                }
            }
        }
        let root = std::env::var("BCAPPS").expect("BCAPPS: a checkout of microsoft/BCApps");
        let mut files = Vec::new();
        walk(
            &std::path::Path::new(&root).join("src/Layers/W1/BaseApp"),
            &mut files,
        );

        // The tables between the first `[` after `from` and its `]`: names, or a number.
        let listed = |file: &str, from: &str| -> BTreeSet<String> {
            let text = &files.iter().find(|(n, _)| n == file).unwrap().1;
            let after = &text[text.find(from).unwrap()..];
            let list = after[after.find("TableID in").unwrap()..]
                .split_once('[')
                .unwrap()
                .1;
            (list.split_once(']').unwrap().0.lines())
                .map(|l| l.split("//").next().unwrap().trim().trim_end_matches(','))
                .map(|l| {
                    l.trim_start_matches("Database::")
                        .trim_matches('"')
                        .to_string()
                })
                .collect()
        };
        let ours = |lists: &[AlwaysLogged]| -> BTreeSet<String> {
            let tables = lists.iter().flat_map(|l| l.tables);
            tables
                .map(|(n, name)| match n {
                    9004 | 9005 => n.to_string(),
                    _ => name.to_string(),
                })
                .collect()
        };
        let codeunit = listed(
            "ChangeLogManagement.Codeunit.al",
            "procedure IsAlwaysLoggedTable(",
        );
        assert_eq!(ours(&ALWAYS_LOGGED[..3]), codeunit);
        let reports = listed(
            "FinancialReportAuditing.Codeunit.al",
            "procedure OnAfterIsAlwaysLoggedTable(",
        );
        assert_eq!(ours(&ALWAYS_LOGGED[3..]), reports);

        for (number, name) in ALWAYS_LOGGED[2..].iter().flat_map(|l| l.tables) {
            let header = format!("\ntable {number} \"{name}\"");
            assert!(files.iter().any(|(_, t)| t.contains(&header)), "{header}");
        }
        let adds = files
            .iter()
            .filter(|(_, t)| t.contains("'OnAfterIsAlwaysLoggedTable'"));
        let adds: BTreeSet<&str> = adds.map(|(n, _)| n.as_str()).collect();
        // All but the reports' are bound only while one posting routine runs.
        let known = [
            "FinancialReportAuditing.Codeunit.al",
            "GLEntryEdit.Codeunit.al",
            "LedgEntryTrackChanges.Codeunit.al",
            "UpdateDimSetGlblDimNo.Codeunit.al",
        ];
        assert_eq!(adds, BTreeSet::from(known));
    }
}
