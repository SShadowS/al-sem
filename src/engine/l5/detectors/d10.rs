//! D10 — self-modifying loop. Port of al-sem
//! `src/detectors/d10-self-modifying-loop.ts`.
//!
//! Detects a mutating op (`Modify`, `ModifyAll`, `Validate`, `Delete`,
//! `DeleteAll`, `Rename`) on the SAME record variable that is driving the loop cursor
//! (identified via `Next()` inside the loop body). The cursor's snapshot may
//! be corrupted when the iterating record is mutated inside its own loop.
//!
//! Within-detector sort by `compareStrings(a.id, b.id)` (byte order).
//!
//! G-13: ops whose record is `Known(true)` TEMPORARY are skipped — an
//! in-memory cursor self-modify is safe (cursor corruption only applies to
//! physical SQL cursors). Mirrors the d33 temp gate. Physical/Unknown keep
//! firing (suppression-direction safe).
//!
//! ENG-720 (CentralGauge Q-6): only the writes that move the record in the loop's order fire,
//! as measured on BC 28.4 Linux (/work/.al-sem/engine-notes/eng720/probe/RESULTS.md; to be
//! confirmed on a Windows Cronus): a field of the key the loop walks (the whole key its
//! `SetCurrentKey` selects, its arguments, the primary key), a primary-key field before `Modify`
//! (a runtime error), `Rename`, `DeleteAll`, `ModifyAll` of a filter or key field. A field that
//! only leaves the filter, `Delete`, and `ModifyAll` of a plain field are safe and do not fire.
//! Whatever the engine cannot see keeps the old firing: the key of a parameter, global or
//! implicit `Rec` (the caller's), a record passed by `var` to a call or copied, writes inside a
//! `with`, and every effect of a dependency table (its triggers and subscribers are no edge of the
//! model) or of a trigger or subscriber that calls out or changes the record beyond assignments
//! ([`Risk::KeyUnknown`], [`Risk::WritesUnknown`]). `Modify` also sets the system fields
//! `SystemModifiedAt`/`SystemModifiedBy`, which a key may name. A loop body that re-reads,
//! re-filters or advances its own record keeps firing ([`Risk::Repositions`], ENG-726).

use crate::engine::l5::confidence::to_confidence;
use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::detectors::anchor_of;
use crate::engine::l5::field_writers::field_key;
use crate::engine::l5::finding::{
    Evidence, EvidenceStep, Finding, FindingConfidence, FixOption, id_list,
};
use crate::engine::l5::registry::{DetectorError, DetectorOutput, DetectorStats};
use crate::program::body::features::{FieldAccessKind, PAnchor, PCallee, PLoop};
use crate::program::model::calls::CallEdge;
use crate::program::model::taxonomy::DispatchKind;
use crate::program::model::workspace::{
    Model, ModelRecordOperation, ModelRoutine, ModelTable, table_by_id_preferring_real,
};
use al_syntax::IdentifierFoldExt;
use std::collections::{BTreeSet, HashMap};

pub(crate) const DETECTOR: &str = "d10-self-modifying-loop";

// Rename moves the driving record to a new key, the strongest self-modify.
const MUTATING_OPS: &[&str] = &[
    "Modify",
    "ModifyAll",
    "Validate",
    "Delete",
    "DeleteAll",
    "Rename",
];

/// ENG-720: why a write to the iterating record inside its own loop disturbs the cursor, measured
/// on BC 28.4 Linux (/work/.al-sem/engine-notes/eng720/probe/RESULTS.md; to be confirmed on a
/// Windows Cronus). `Next()` continues from the cursor's position in the CURRENT key's order: a
/// field that only leaves the filter is safe (S2, T2, S9), a field of the current key moves the
/// row (S3, T3: 999 of 1000 rows skipped; T11: the key's second member too).
enum Risk {
    /// A field of the key the loop walks (or of the primary key) changes.
    KeyField(String),
    /// A primary-key field is assigned, then `Modify`: a runtime error (S8).
    PrimaryKey(String),
    /// `ModifyAll` of a field the loop filters on: the whole set leaves the filter (S7).
    ModifyAllFiltered(String),
    Rename,
    DeleteAll,
    /// The engine cannot see which key the loop walks.
    KeyUnknown(&'static str),
    /// The loop body re-reads, re-filters or advances its own record (`Get`, `Find`, `Reset`,
    /// `SetRange`, a second `Next`, ...): not measured (ENG-726), so it keeps the old firing.
    Repositions(String),
    /// The engine cannot see which fields change.
    WritesUnknown(&'static str),
}

impl Risk {
    fn root_cause(&self, routine: &str, op: &str, var: &str) -> String {
        let safe = "a field that only leaves the loop's filter is safe";
        match self {
            Risk::KeyField(f) => format!(
                "{routine} runs {op} on the iterating record {var} inside its own loop after \
                 changing {f}, a field of the key the loop walks: Next() continues from the \
                 record's new position, so rows are skipped or visited again ({safe})."
            ),
            Risk::PrimaryKey(f) => format!(
                "{routine} runs {op} on the iterating record {var} inside its own loop after \
                 changing {f}, a primary key field: Modify finds no record with the new key \
                 (a runtime error); use Rename, outside the loop."
            ),
            Risk::ModifyAllFiltered(f) => format!(
                "{routine} runs ModifyAll on {f}, a field the loop over {var} filters on, inside \
                 that loop: every record leaves the filter, so the loop ends after one record."
            ),
            Risk::Rename => format!(
                "{routine} renames the iterating record {var} inside its own loop: the record \
                 moves to its new key and Next() continues from there, so rows are skipped or \
                 visited again ({safe})."
            ),
            Risk::DeleteAll => format!(
                "{routine} runs DeleteAll on the iterating record {var} inside its own loop: \
                 the set the loop walks is deleted, so the loop ends after one record."
            ),
            Risk::Repositions(by) => format!(
                "{routine} runs {op} on the iterating record {var} inside its own loop, and the \
                 loop also runs {by} on {var}: Next() continues from wherever that leaves the \
                 cursor, so rows may be skipped or visited again."
            ),
            Risk::KeyUnknown(why) => format!(
                "{routine} runs {op} on the iterating record {var} inside its own loop, and the \
                 engine cannot see which key the loop walks ({why}): a change to a field of \
                 that key makes Next() skip rows or visit them again ({safe})."
            ),
            Risk::WritesUnknown(why) => format!(
                "{routine} runs {op} on the iterating record {var} inside its own loop, and the \
                 engine cannot see which fields change ({why}): a change to a field of the key \
                 the loop walks makes Next() skip rows or visit them again ({safe})."
            ),
        }
    }
}

/// Whether `a` lies within `outer` (same source unit, by line and column).
fn within(a: &PAnchor, outer: &PAnchor) -> bool {
    a.source_unit_id == outer.source_unit_id
        && (a.start_line, a.start_column) >= (outer.start_line, outer.start_column)
        && (a.end_line, a.end_column) <= (outer.end_line, outer.end_column)
}

/// The field id (`${tableId}/${fieldNumber}`) `text` names in `table`: a field name, quoted or
/// not, or one qualified by a record (`Line."Posting Date"`). `None` when it names none.
fn field_id(table: &ModelTable, text: &str) -> Option<String> {
    let find = |name: &str| {
        let k = field_key(name);
        table
            .fields
            .iter()
            .find(|f| field_key(&f.name) == k)
            .map(|f| f.id.clone())
    };
    let t = text.trim();
    find(t).or_else(|| {
        // A qualifier before the last `.` outside quotes.
        let mut quoted = false;
        let mut dot = None;
        for (i, c) in t.char_indices() {
            match c {
                '"' => quoted = !quoted,
                '.' if !quoted => dot = Some(i),
                _ => {}
            }
        }
        dot.and_then(|i| find(&t[i + 1..]))
    })
}

/// What d10 reads of the model besides the routine (ENG-720).
struct Cx<'m> {
    tables: HashMap<&'m str, &'m ModelTable>,
    routines: HashMap<&'m str, &'m ModelRoutine>,
    /// The trigger and table-event edges of each record operation, by (routine, operation).
    effects: HashMap<(&'m str, &'m str), Vec<&'m CallEdge>>,
    /// The call edges of each call site (the callee a by-`var` argument reaches).
    calls_by_site: HashMap<&'m str, Vec<&'m CallEdge>>,
    model: &'m Model,
    /// Review r2 (Opus P2-1): why a workspace table's subscribers are not all seen, or `None`. Every
    /// `.app` of the workspace's package folders is loaded, not only its dependencies, so an app
    /// that depends on the workspace (loaded from symbols, or not resolved) may subscribe to its
    /// tables; and with no primary app or no program scope the engine cannot tell.
    workspace_unseen: Option<&'static str>,
}

/// [`Cx::workspace_unseen`] of `model`.
fn workspace_unseen(model: &Model) -> Option<&'static str> {
    let Some(primary) = model.primary_app.as_ref().map(|p| p.app_guid.as_str()) else {
        return Some("the engine cannot tell which app is the workspace's");
    };
    let Some(scope) = model.table_scope.as_deref() else {
        return Some("the engine cannot tell which apps see this table");
    };
    let [visible, ..] = scope.sorted();
    visible
        .iter()
        .any(|(app, sees)| {
            !app.eq_fold_identifier(primary) && sees.iter().any(|s| s.eq_fold_identifier(primary))
        })
        .then_some(
            "an app that depends on the workspace is loaded, and the engine cannot read its subscribers",
        )
}

/// Why the engine cannot see every trigger and subscriber that runs when a record of `table` is
/// validated or modified, or `None`. Review r1 (sol P1-1): only a workspace table's are all edges
/// of the model. A dependency's trigger and subscriber routes are no edge (`program_calls`'s
/// external targets), and an app loaded from symbols only carries no trigger at all; no app below
/// the workspace can see, so subscribe to, a workspace table. A table whose code may have been
/// lost to a parse failure (`events.graph.lost_code`) is not seen either.
fn effects_unseen(cx: &Cx<'_>, table: &ModelTable) -> Option<&'static str> {
    if cx.model.role_of_app(&table.app_guid) != crate::program::model::role::Role::Primary {
        return Some(
            "the engine cannot see this table's triggers and subscribers: the table belongs to another app",
        );
    }
    if let Some(why) = cx.workspace_unseen {
        return Some(why);
    }
    let lost = &cx.model.events.graph.lost_code;
    // Review r2 (sol P1-2): a lost procedure anywhere may be one of the table's subscribers.
    if lost.anywhere() || lost.tables_lc.contains(&table.name.fold_identifier()) {
        return Some("some of the program's code did not parse, and may run here");
    }
    None
}

/// The record operations that move a record or change its key or filters: one on a loop's own
/// record inside the loop repositions it (d10's `Repositions`, d69's guard). `SetView`,
/// `CopyFilters` and `FilterGroup` are member calls, not record operations, in today's model;
/// they stay listed for when they become one, and the member-call rule
/// ([`READ_ONLY_RECORD_METHODS`]) covers them meanwhile.
pub(crate) const REPOSITIONING_OPS: &[&str] = &[
    "Get",
    "Find",
    "FindFirst",
    "FindLast",
    "FindSet",
    "Reset",
    "SetRange",
    "SetFilter",
    "SetCurrentKey",
    "SetView",
    "CopyFilters",
    "FilterGroup",
    "Copy",
];

/// Platform record methods that neither move the record nor change its key or filters: a call
/// of one on the record is no reason to read its key as not known (review r1, Opus P3).
pub(crate) const READ_ONLY_RECORD_METHODS: &[&str] = &[
    "fieldcaption",
    "tablecaption",
    "tablename",
    "fieldname",
    "fieldno",
    "getfilter",
    "getfilters",
    "hasfilter",
    "getrangemin",
    "getrangemax",
    "count",
    "countapprox",
    "isempty",
    "istemporary",
    "currentkey",
    "getposition",
    "recordid",
    "readpermission",
    "writepermission",
    "haslinks",
    "fielderror",
    "testfield",
    "calcfields",
    "setloadfields",
    "addloadfields",
    "arefieldsloaded",
    "systemid",
];

/// The fields the platform sets on every `Modify`/`ModifyAll` (review r1, sol P1-3): a key may
/// name them (`key(K; Status, SystemModifiedAt)`), and the write then moves the record.
fn system_modified_fields(table: &ModelTable) -> [String; 2] {
    [
        format!("{}/2000000003", table.id),
        format!("{}/2000000004", table.id),
    ]
}

/// The table's primary key: its own first key (review r1 Opus P2-1: a table loaded from symbols has
/// no key rows, but a table extension's key is merged into it, and that is no primary key).
fn own_primary_key(table: &ModelTable) -> Option<&crate::program::model::workspace::ModelKey> {
    table.keys.iter().find(|k| k.declared_by.is_none())
}

/// Whether call site argument `text` is the record variable `var` or one of its fields.
fn names_var(text: &str, var: &str) -> bool {
    let t = text.trim().fold_identifier();
    t == var
        || t.strip_prefix(var)
            .is_some_and(|rest| rest.starts_with('.'))
}

/// Whether a call site in `r` may change `var`'s key, filters or fields: it takes the record, or
/// one of its fields, by `var` (`Clear(R)`, `Evaluate(R.Amount, ..)`, a setup procedure with a
/// `var` parameter), or calls a procedure of its table on it (`R.UpdateAmounts()`). Review r1 (sol
/// P2, Opus P3): a by-value parameter of a workspace procedure, a platform call reading a field
/// (`Message('%1', R.Name)`), and a read-only platform method of the record (`R.FieldCaption(..)`)
/// do not; a whole record given to any other call, or to a callee the engine does not see, does.
fn a_call_takes(cx: &Cx<'_>, r: &ModelRoutine, var: &str) -> bool {
    // A record operation (`R.Modify()`, `R.SetRange(..)`) is no call site: a member call on the
    // record here is a procedure of its table or a platform method the body walk does not list.
    r.call_sites.iter().any(|c| {
        let receiver_call = matches!(&c.callee, PCallee::Member { receiver, method }
            if receiver.fold_identifier() == var
                && !READ_ONLY_RECORD_METHODS.contains(&method.fold_identifier().as_str()));
        receiver_call
            || c.argument_texts.iter().enumerate().any(|(i, a)| {
                names_var(a, var)
                    && argument_may_change(cx, c, i, a.trim().fold_identifier() == var)
            })
    })
}

/// Whether call site `c` may change its argument `i` (`whole`: the record itself, else a field).
fn argument_may_change(
    cx: &Cx<'_>,
    c: &crate::program::body::features::PCallSite,
    i: usize,
    whole: bool,
) -> bool {
    let edges = cx
        .calls_by_site
        .get(c.id.as_str())
        .map_or(&[][..], |v| v.as_slice());
    let targets: Vec<&ModelRoutine> = edges
        .iter()
        .filter_map(|e| e.to.as_deref().and_then(|to| cx.routines.get(to)).copied())
        .collect();
    if !targets.is_empty() && targets.len() == edges.len() {
        // Workspace procedures: their parameter decides (review r2 Opus P3: a non-`var` record
        // parameter copies the record, but a `Variant` one, or the record given to another kind,
        // may hold a reference to it).
        return targets.iter().any(|t| {
            t.parameters
                .iter()
                .find(|p| p.index as usize == i)
                .is_none_or(|p| {
                    p.is_var
                        || (whole && !p.is_record)
                        || p.type_text.trim().eq_fold_identifier("variant")
                })
        });
    }
    let builtin = !edges.is_empty()
        && edges.iter().all(|e| {
            matches!(
                e.resolution,
                crate::program::model::taxonomy::Resolution::Builtin
            )
        });
    if whole || !builtin {
        return true;
    }
    // Review r2 (sol P1-1, Opus P2-2): many platform methods write a `var` argument
    // (`UploadIntoStream`'s file name, `IsolatedStorage.Get`'s value): the AL compiler's own table
    // (`platform_writes`) says which; a method it does not list may write any.
    let method = match &c.callee {
        PCallee::Bare { name } => name.as_str(),
        PCallee::Member { method, .. } => method.as_str(),
        _ => return true,
    };
    crate::program::resolve::platform_writes::may_write_arg(method, i as u32)
}

/// The fields of the key `var`'s loop walks, plus the primary key, as field ids: every member of
/// each table key its `SetCurrentKey` arguments start (the union over the routine: sequential calls
/// and `Reset` need no path, the primary key being in it anyway), and the arguments themselves.
/// `Err` when the engine cannot know it.
fn watched_set(
    cx: &Cx<'_>,
    r: &ModelRoutine,
    var: &str,
    table: &ModelTable,
) -> Result<BTreeSet<String>, &'static str> {
    let rv = r
        .record_variables
        .iter()
        .find(|rv| rv.name.fold_identifier() == var)
        .ok_or("the record variable is not known")?;
    // The routine's own variable list holds the scope (`ModelRecordVariable::scope` is not
    // filled in): only a local's key is set in this routine.
    let local = r
        .variables
        .find(|v| v.name.fold_identifier() == var)
        .is_some_and(|v| v.scope.as_deref() == Some("local"));
    if rv.is_parameter || rv.is_implicit_rec || rv.is_receiver || !local {
        return Err("the caller sets it");
    }
    for o in r
        .record_operations
        .iter()
        .filter(|o| o.record_variable_name.fold_identifier() == var)
    {
        // `Copy` carries the source's key (T13); `R := Other` does not (T12). (`SetView` and the
        // other view calls are no record operation: `a_call_takes` reads them, review r1 Opus P3.)
        if o.op == "Copy" {
            return Err("the record copies another record's key");
        }
    }
    if a_call_takes(cx, r, var) {
        return Err("the record is passed to a call");
    }
    let key_ids =
        |k: &crate::program::model::workspace::ModelKey| -> Result<Vec<String>, &'static str> {
            if k.conditional {
                return Err("a key differs between builds");
            }
            k.resolved()
                .map(|v| v.into_iter().map(str::to_string).collect())
                .ok_or("a key member does not resolve")
        };
    // Review r1 (Opus P2-1): the primary key is the table's own first key. A table extension's
    // key merged into a table is no primary key (a symbol table's own keys come first, ENG-750).
    let pk = own_primary_key(table).ok_or("the table's keys are not known")?;
    let mut out: BTreeSet<String> = key_ids(pk)?.into_iter().collect();
    for o in r
        .record_operations
        .iter()
        .filter(|o| o.op == "SetCurrentKey" && o.record_variable_name.fold_identifier() == var)
    {
        let args = o
            .field_arguments
            .as_ref()
            .ok_or("a SetCurrentKey field is not a literal")?;
        let mut ids = Vec::with_capacity(args.len());
        for a in args {
            ids.push(field_id(table, a).ok_or("a SetCurrentKey field does not resolve")?);
        }
        for k in &table.keys {
            let members = key_ids(k);
            let starts = match &members {
                Ok(m) => m.len() >= ids.len() && m[..ids.len()] == ids[..],
                // A key that does not resolve may be the one selected.
                Err(_) => k.members.len() >= ids.len(),
            };
            if starts {
                out.extend(members?);
            }
        }
        out.extend(ids);
    }
    Ok(out)
}

/// The literal filter fields `var` is filtered on anywhere in `r` (`SetRange`/`SetFilter`), as field
/// ids. `Err` when the engine cannot know them.
fn filter_fields(
    r: &ModelRoutine,
    var: &str,
    table: &ModelTable,
) -> Result<BTreeSet<String>, &'static str> {
    // Review r1 (sol P2-2): `R := Other` may carry `Other`'s filters (not measured: T12 measured
    // only the key), so they are not known.
    if r.var_assignments
        .iter()
        .any(|a| a.lhs_name.fold_identifier() == var)
    {
        return Err("the record is assigned from another record");
    }
    let mut out = BTreeSet::new();
    for o in r.record_operations.iter().filter(|o| {
        matches!(o.op.as_str(), "SetRange" | "SetFilter")
            && o.record_variable_name.fold_identifier() == var
    }) {
        let f = o
            .field_arguments
            .as_ref()
            .and_then(|a| a.first())
            .ok_or("a filter field is not a literal")?;
        out.insert(field_id(table, f).ok_or("a filter field does not resolve")?);
    }
    Ok(out)
}

/// The fields the triggers and subscribers that `op` runs write on its record (ENG-720: an
/// `OnValidate` in the table or an extension, `OnBefore/AfterValidateEvent`, `OnModify`,
/// `OnBeforeModifyEvent`), as field ids. `Err` when one may change anything: code the engine
/// cannot see ([`effects_unseen`]), a call inside it, a record operation on the record other than a
/// read-only one (`Validate(Other, ..)`, `Init`, `TransferFields`, `Get`: review r1 Opus P1-1),
/// a whole-record assignment, a `with`, a target with no body. Writes count on any record
/// variable of the table (the record parameter may have any name, the implicit `Rec` a reserved
/// one: review r1 sol P1-2).
fn effect_writes(
    cx: &Cx<'_>,
    r: &ModelRoutine,
    op: &ModelRecordOperation,
    table: &ModelTable,
) -> Result<BTreeSet<String>, &'static str> {
    if let Some(why) = effects_unseen(cx, table) {
        return Err(why);
    }
    let mut out = BTreeSet::new();
    let Some(edges) = cx.effects.get(&(r.id.as_str(), op.id.as_str())) else {
        return Ok(out);
    };
    for e in edges {
        let t =
            e.to.as_deref()
                .and_then(|to| cx.routines.get(to))
                .ok_or("a trigger or subscriber it runs is not known")?;
        if !t.body_available || t.parse_incomplete || t.names_opaque {
            return Err("a trigger or subscriber it runs cannot be read");
        }
        if !t.call_sites.is_empty() {
            return Err("a trigger or subscriber it runs makes calls");
        }
        // The record variables of the table in the trigger (its `Rec`, a subscriber's parameter).
        let of_table: BTreeSet<String> = t
            .record_variables
            .iter()
            .filter(|rv| {
                // Review r2 (sol P2): the record the operation runs on, not every record of the
                // table: a trigger's implicit `Rec`, or a subscriber's first parameter (the event's
                // `Rec`: `OnBefore/AfterModifyEvent`, `OnBefore/AfterValidateEvent`), never its
                // `xRec` or a local.
                rv.is_implicit_rec
                    || rv.is_receiver
                    || (rv.is_parameter
                        && rv.parameter_index == Some(0)
                        && rv
                            .table_id
                            .as_deref()
                            .is_some_and(|id| id.eq_fold_identifier(&table.id)))
            })
            .map(|rv| rv.name.fold_identifier())
            .collect();
        if t.record_operations.iter().any(|o| {
            of_table.contains(&o.record_variable_name.fold_identifier())
                && !READ_ONLY_RECORD_METHODS.contains(&o.op.fold_identifier().as_str())
        }) {
            return Err("a trigger or subscriber it runs changes the record beyond assignments");
        }
        if t.var_assignments
            .iter()
            .any(|a| of_table.contains(&a.lhs_name.fold_identifier()))
        {
            return Err("a trigger or subscriber it runs assigns the record as a whole");
        }
        for (fa, _) in t.field_access_sites() {
            if matches!(
                fa.access,
                FieldAccessKind::Write | FieldAccessKind::ReadWrite
            ) && of_table.contains(&fa.record_variable_name.fold_identifier())
            {
                out.insert(
                    field_id(table, &fa.field_name)
                        .ok_or("a field a trigger writes does not resolve")?,
                );
            }
        }
    }
    Ok(out)
}

/// The fields the loop body (`scope`) changes on `var`, as (field id, name as written): its
/// assignments (direct or through the implicit record), each `Validate`'s field, and the writes
/// of the triggers and subscribers its `Validate`/`Modify`/`ModifyAll` run. `Err` when the engine
/// cannot see them all.
fn changed_fields(
    cx: &Cx<'_>,
    r: &ModelRoutine,
    var: &str,
    table: &ModelTable,
    scope: &PAnchor,
) -> Result<Vec<(String, String)>, &'static str> {
    if r.names_opaque {
        return Err("the routine uses `with`");
    }
    // A call taking the record or a field of it (`Evaluate(R.F, ..)`, `Clear(R)`) is ruled out
    // already: `watched_set` reads the key as not known for any such call in the routine.
    if r.var_assignments
        .iter()
        .any(|a| a.lhs_name.fold_identifier() == var && within(&a.source_anchor, scope))
    {
        return Err("the record is assigned as a whole");
    }
    let mut out: Vec<(String, String)> = Vec::new();
    let mut push = |id: String, name: &str| {
        if !out.iter().any(|(i, _)| *i == id) {
            out.push((id, name.to_string()));
        }
    };
    for (fa, _) in r.field_access_sites() {
        if matches!(
            fa.access,
            FieldAccessKind::Write | FieldAccessKind::ReadWrite
        ) && fa.record_variable_name.fold_identifier() == var
            && within(&fa.source_anchor, scope)
        {
            let id = field_id(table, &fa.field_name).ok_or("a field it writes does not resolve")?;
            push(id, &fa.field_name);
        }
    }
    for o in r.record_operations.iter().filter(|o| {
        o.record_variable_name.fold_identifier() == var && within(&o.source_anchor, scope)
    }) {
        match o.op.as_str() {
            "Init" | "TransferFields" | "Copy" | "Clear" => {
                return Err("the record is reset or copied in the loop");
            }
            // Review r2 (sol P1-3): `CalcSums` replaces its fields with their totals.
            "CalcSums" => {
                let fields = o
                    .field_arguments
                    .as_ref()
                    .ok_or("a CalcSums field is not a literal")?;
                for f in fields {
                    push(
                        field_id(table, f).ok_or("a CalcSums field does not resolve")?,
                        f,
                    );
                }
            }
            "Validate" => {
                let f = o
                    .field_arguments
                    .as_ref()
                    .and_then(|a| a.first())
                    .ok_or("a Validate field is not a literal")?;
                push(
                    field_id(table, f).ok_or("a Validate field does not resolve")?,
                    f,
                );
            }
            _ => {}
        }
        if matches!(o.op.as_str(), "Validate" | "Modify" | "ModifyAll") {
            for id in effect_writes(cx, r, o, table)? {
                let name = table.field_name(&id).unwrap_or(&id).to_string();
                push(id, &name);
            }
        }
        if matches!(o.op.as_str(), "Modify" | "ModifyAll") {
            for id in system_modified_fields(table) {
                let name = table.field_name(&id).unwrap_or(&id).to_string();
                push(id, &name);
            }
        }
    }
    Ok(out)
}

/// Whether the `Next` `op` is `lp`'s own step: it stands in `lp`'s condition, not in the condition
/// of a loop inside it (ENG-784).
fn is_own_advance(lp: &PLoop, op: &ModelRecordOperation) -> bool {
    if op.in_until_condition {
        op.loop_stack.last() == Some(&lp.id)
    } else {
        lp.condition_ops.contains(&op.id)
    }
}

/// ENG-720: the risk of mutating op `op` on the driving record `var` inside the loop at `scope`,
/// or `None` when the measured rule says it is safe.
fn risk_of(
    cx: &Cx<'_>,
    r: &ModelRoutine,
    op: &ModelRecordOperation,
    var: &str,
    scope: &PAnchor,
    lp: &PLoop,
) -> Option<Risk> {
    match op.op.as_str() {
        // S4, T10: deleting the current record leaves the cursor in place, so `Delete` reads as
        // `Modify` below: it fires only when the loop moved the record's key fields first.
        "DeleteAll" => return Some(Risk::DeleteAll),
        "Rename" => return Some(Risk::Rename),
        _ => {}
    }
    // The loop body moves or re-filters its own record: not measured (ENG-726), keep firing. The
    // loop's own advance is the `Next` in its `until` condition, or in this loop's own `while`
    // condition (triage: `while R.Next() = 1 do ... R.Delete()`); a loop nested in this one
    // advancing the same record is an extra advance.
    if let Some(o) = r.record_operations.iter().find(|o| {
        o.record_variable_name.fold_identifier() == var
            && within(&o.source_anchor, scope)
            && (REPOSITIONING_OPS.contains(&o.op.as_str())
                || (o.op == "Next" && !is_own_advance(lp, o)))
    }) {
        return Some(Risk::Repositions(o.op.clone()));
    }
    let Some(table) = op.table_id.as_deref().and_then(|t| cx.tables.get(t)) else {
        return Some(Risk::KeyUnknown("the record's table is not known"));
    };
    let pk: BTreeSet<String> = own_primary_key(table)
        .and_then(|k| k.resolved())
        .map(|v| v.into_iter().map(str::to_string).collect())
        .unwrap_or_default();
    if op.op == "ModifyAll" {
        let Some(f) = op.modify_all_field.as_deref() else {
            return Some(Risk::WritesUnknown(
                "the field ModifyAll sets is not a literal",
            ));
        };
        let Some(id) = field_id(table, f) else {
            return Some(Risk::WritesUnknown(
                "the field ModifyAll sets does not resolve",
            ));
        };
        // T8 vs S7: a plain field is safe; a filter field takes the whole set out of the filter.
        let filters = match filter_fields(r, var, table) {
            Ok(filters) if filters.contains(&id) => return Some(Risk::ModifyAllFiltered(f.into())),
            Ok(filters) => filters,
            Err(why) => return Some(Risk::KeyUnknown(why)),
        };
        let watched = match watched_set(cx, r, var, table) {
            Ok(w) => w,
            Err(why) => return Some(Risk::KeyUnknown(why)),
        };
        if watched.contains(&id) {
            return Some(Risk::KeyField(f.into()));
        }
        // What the triggers and subscribers it runs write on every row, and the system fields:
        // a filter field (review r1, Opus P2-2) or a key field.
        let mut writes = match effect_writes(cx, r, op, table) {
            Ok(w) => w,
            Err(why) => return Some(Risk::WritesUnknown(why)),
        };
        writes.extend(system_modified_fields(table));
        let name = |id: &String| table.field_name(id).unwrap_or(id).to_string();
        if let Some(id) = writes.iter().find(|id| filters.contains(*id)) {
            return Some(Risk::ModifyAllFiltered(name(id)));
        }
        return writes
            .iter()
            .find(|id| watched.contains(*id))
            .map(|id| Risk::KeyField(name(id)));
    }
    // `Modify` / `Validate`.
    let watched = match watched_set(cx, r, var, table) {
        Ok(w) => w,
        Err(why) => return Some(Risk::KeyUnknown(why)),
    };
    let changed = match changed_fields(cx, r, var, table, scope) {
        Ok(c) => c,
        Err(why) => return Some(Risk::WritesUnknown(why)),
    };
    if op.op == "Modify"
        && let Some((_, name)) = changed.iter().find(|(id, _)| pk.contains(id))
    {
        return Some(Risk::PrimaryKey(name.clone()));
    }
    changed
        .iter()
        .find(|(id, _)| watched.contains(id))
        .map(|(_, name)| Risk::KeyField(name.clone()))
}

pub fn detect_d10(
    resolved: &Model,
    ctx: &DetectorContext,
) -> Result<DetectorOutput, DetectorError> {
    let ws = &resolved.workspace;
    let fp_index = &ctx.fingerprint_index;
    let mut findings: Vec<Finding> = Vec::new();
    let mut candidates_considered = 0usize;
    let mut skipped_parse_incomplete = 0u64;
    let mut skipped_temp_record = 0u64;
    let mut skipped_measured_safe = 0u64;
    let cx = Cx {
        tables: table_by_id_preferring_real(&ws.tables),
        routines: ws.routines.iter().map(|r| (r.id.as_str(), r)).collect(),
        effects: {
            let mut m: HashMap<(&str, &str), Vec<&CallEdge>> = HashMap::new();
            for e in &resolved.calls.edges {
                if matches!(
                    e.dispatch_kind,
                    DispatchKind::ImplicitTrigger | DispatchKind::TableEvent
                ) {
                    m.entry((e.from.as_str(), e.operation_id.as_str()))
                        .or_default()
                        .push(e);
                }
            }
            m
        },
        calls_by_site: {
            let mut m: HashMap<&str, Vec<&CallEdge>> = HashMap::new();
            for e in &resolved.calls.edges {
                m.entry(e.callsite_id.as_str()).or_default().push(e);
            }
            m
        },
        model: resolved,
        workspace_unseen: workspace_unseen(resolved),
    };

    for routine in &ws.routines {
        // roleOf(routine) !== "primary" → skip. Source-only: every routine is
        // primary, so this never skips (mirrors al-sem semantics).
        if !routine.body_available {
            continue;
        }
        if routine.parse_incomplete {
            skipped_parse_incomplete += 1;
            continue;
        }
        candidates_considered += 1;

        // Map loopId → record variable that drives the loop.
        // We use Next() as the signal: it is always emitted inside the repeat/until body
        // (loopStack is non-empty), whereas FindSet/FindFirst appear in the `if` guard
        // before the `repeat` keyword and therefore have loopStack === [].
        let mut loop_driver: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();
        for op in &routine.record_operations {
            if op.op != "Next" {
                continue;
            }
            let loop_id = op.loop_stack.last().cloned();
            let Some(loop_id) = loop_id else { continue };
            loop_driver
                .entry(loop_id)
                .or_insert_with(|| op.record_variable_name.fold_identifier());
        }

        for op in &routine.record_operations {
            if !MUTATING_OPS.contains(&op.op.as_str()) {
                continue;
            }
            let loop_id = op.loop_stack.last().cloned();
            let Some(loop_id) = loop_id else { continue };
            let driver = match loop_driver.get(&loop_id) {
                Some(d) => d.clone(),
                None => continue,
            };
            if op.record_variable_name.fold_identifier() != driver {
                continue;
            }

            // G-13: skip Known(true) TEMPORARY records — no SQL cursor to
            // corrupt when the iterating record is in-memory (same gate as d33).
            if super::is_known_temp(op, routine) {
                skipped_temp_record += 1;
                continue;
            }
            // G-19: a ParameterDependent record (keyword-less by-var param)
            // whose `(routine, param)` is CLOSED-WORLD PROVEN temp — a `local`
            // routine all of whose resolved callers pass a Known(true) temp —
            // is treated exactly like Known(true). Any unproven PD keeps firing.
            if crate::engine::l5::closed_world_temp::pd_state_proven_temp(
                op.temp_state.get(routine),
                &routine.id,
                &ctx.closed_world_temp_params,
            ) {
                skipped_temp_record += 1;
                continue;
            }

            let loop_node = routine.loops.iter().find(|l| l.id == loop_id);
            // ENG-720: only a write that moves the record in the loop's order (measured).
            let risk = match loop_node {
                Some(l) => risk_of(&cx, routine, op, &driver, &l.source_anchor, l),
                None => Some(Risk::WritesUnknown("the loop is not known")),
            };
            let Some(risk) = risk else {
                skipped_measured_safe += 1;
                continue;
            };

            let mut path: Vec<EvidenceStep> = Vec::new();
            if let Some(l) = loop_node {
                path.push(EvidenceStep {
                    routine_id: routine.id.clone(),
                    operation_id: None,
                    callsite_id: None,
                    loop_id: Some(l.id.clone()),
                    source_anchor: anchor_of(&l.source_anchor, routine),
                    note: format!("{} loop iterating {}", l.loop_type, op.record_variable_name),
                });
            }
            path.push(EvidenceStep {
                routine_id: routine.id.clone(),
                operation_id: Some(op.id.clone()),
                callsite_id: None,
                loop_id: None,
                source_anchor: anchor_of(&op.source_anchor, routine),
                note: format!("{} on iterating record {}", op.op, op.record_variable_name),
            });

            let id = format!("d10/{}/{}", routine.id, op.id);
            let root_cause_key = id.clone();

            let affected_objects = vec![routine.object_id.clone()];
            let affected_tables: Vec<String> = match &op.table_id {
                Some(t) => vec![t.clone()],
                None => Vec::new(),
            };

            let confidence: FindingConfidence = to_confidence(&[], "likely");

            let root_cause = risk.root_cause(&routine.name, &op.op, &op.record_variable_name);

            let mut finding = Finding {
                id,
                root_cause_key,
                detector: DETECTOR.to_string(),
                title: "Self-modifying loop".into(),
                root_cause,
                severity: "high".to_string(),
                confidence,
                primary_location: anchor_of(&op.source_anchor, routine),
                evidence_path: path,
                additional_paths: None,
                affected_objects: id_list(affected_objects),
                affected_tables: id_list(affected_tables),
                fix_options: vec![FixOption {
                    description: "Collect the keys first, then iterate a fresh recordset to \
                                  perform the modifications; or use ModifyAll with a filter."
                        .into(),
                    safety: "medium".into(),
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
            finding.fingerprint = Some(fp_index.fingerprint_of(&finding));
            findings.push(finding);
        }
    }

    findings.sort_by(|a, b| a.id.cmp(&b.id));

    let emitted = findings.len();
    let mut stats = DetectorStats::new(DETECTOR, candidates_considered, emitted);
    stats.add_skip("parseIncomplete", skipped_parse_incomplete);
    stats.add_skip("tempRecord", skipped_temp_record);
    stats.add_skip("measuredSafe", skipped_measured_safe);
    Ok(DetectorOutput {
        findings,
        stats,
        diagnostics: vec![],
        d1_cohort_index: None,
    })
}
