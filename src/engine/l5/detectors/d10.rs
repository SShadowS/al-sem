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
//! G-13: ops whose record is `Known(true)` TEMPORARY are skipped, though BC skips or repeats rows
//! of a temporary record just as of a real one (measured on BC 28.4, all ten shapes tried): judging
//! them has so far given almost only false findings (ENG-929). Physical/Unknown keep firing.
//!
//! ENG-720 (CentralGauge Q-6): only the writes that move the record in the loop's order fire,
//! as measured on BC 28.4 Linux (/work/.al-sem/engine-notes/eng720/probe/RESULTS.md; to be
//! confirmed on a Windows Cronus): a field of the key the loop walks (the whole key its
//! `SetCurrentKey` selects, its arguments, the primary key), a primary-key field before `Modify`
//! (a runtime error), `Rename`, `DeleteAll`, `ModifyAll` of a filter or key field. A field that
//! only leaves the filter, `Delete`, and `ModifyAll` of a plain field are safe and do not fire.
//! Whatever the engine cannot see keeps the old firing: the key of a parameter, global or
//! implicit `Rec` the routine does not set itself (the caller's; ENG-804), a record passed by `var` to a call or copied, writes inside a
//! `with`, and every effect of a trigger or subscriber that calls out or changes the record beyond
//! assignments ([`Risk::KeyUnknown`], [`Risk::WritesUnknown`]). A dependency table's triggers and
//! subscribers are no edge of the model (ENG-871, below). `Modify` also sets the system fields
//! `SystemModifiedAt`/`SystemModifiedBy`, which a key may name. A loop body that re-reads,
//! re-filters or advances its own record keeps firing ([`Risk::Repositions`], ENG-726).
//!
//! ENG-736: a loop that only reads and deletes a routine's own local record is safe whatever key
//! it walks ([`only_deletes`]). A `Delete`'s own triggers and subscribers count as writes, and so
//! does a change between the retrieval and the loop ([`changed_before`]). A quiet `Delete` whose
//! own code the engine cannot read in full is counted as `deleteCodeUnread`.
//!
//! ENG-727: a `Modify` through ANOTHER variable that holds the loop's current row fires too when
//! it moves that row ahead in the key the loop walks ([`moved_by_other`]).
//!
//! ENG-804: the key of a parameter, global or implicit `Rec` is known when the routine itself sets
//! it before the loop on every path, and no code that runs after that may reach the record
//! ([`sets_own_order`]); its direction only when the routine sets that too. `SetCurrentKey` takes any
//! field, not only a key's (eng736/probe K1), so a written field outside every declared key proves
//! nothing on its own.
//!
//! ENG-833: a finding whose walked key or direction is unknown ([`Risk::detector`]) has its own
//! opt-in id, `d10-key-unknown`: it says what the engine cannot see, not that a row moves. The
//! default id counts them as `keyUnknownOptIn`. One where the routine itself assigns or
//! validates a primary-key field of the record in the loop stays in the default id: every key ends
//! with the primary key ([`writes_primary_key`]). Reading the unknown keys is ENG-834.
//!
//! ENG-871: a finding whose only ground is code the engine cannot see on the record's table
//! ([`effects_unseen`]: the table belongs to another app, mostly) has the opt-in id
//! `d10-writes-unseen`. A field the engine read a write to is judged first, so a loop that changes a
//! field of the key it walks stays in the default id, and its text says that more may change. On
//! another app's table a workspace subscriber that does more than write a field (it calls, or
//! re-keys the record) names no field, so it does not keep the default; on a workspace table it
//! gives `d10-writes-unknown`. One write gives one finding, by the first that holds: `Rename`, `DeleteAll` or a
//! loop that re-positions its record; `ModifyAll` of a filter field; a key or direction that is not
//! known (ENG-833); a loop body that resets or copies the record; a write read that moves the row;
//! code that is not seen. Reading that code is ENG-793.
//!
//! ENG-994: a finding that says only that the engine cannot see which fields change
//! ([`Risk::WritesUnknown`]) has the opt-in id `d10-writes-unknown`: few of them are useful on real
//! code. The default id counts them as `writesUnknownOptIn`.
//! Since ENG-994 no d10 id is in the default set: "the default id" in this file is
//! `d10-self-modifying-loop`, the one without a suffix of its own. It alone words the line on what
//! the other ids hold, so a run without it says nothing.
//!
//! ENG-939: the key the loop walks is the one the last `SetCurrentKey` or `Reset` that ran selects,
//! also one after the find: the table's first declared key that starts with its fields, an
//! extension's only when no own key does ([`walked_keys`]). Only the routine's own statements are
//! read: a trigger or subscriber that sets the record's key re-keys the caller's record too, and is
//! not seen (ENG-947).

use crate::engine::l5::confidence::to_confidence;
use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::detectors::{PathQuestion, PathStates, anchor_of, walk_paths};
use crate::engine::l5::field_writers::field_key;
use crate::engine::l5::finding::{
    Evidence, EvidenceStep, Finding, FindingConfidence, FixOption, id_list,
};
use crate::engine::l5::registry::{DetectorError, DetectorOutput, DetectorStats, NotReported};
use crate::program::body::features::{
    FieldAccessKind, PAnchor, PCFNNode, PCallSite, PCallee, PLoop, PVarAssignment, PathHint,
};
use crate::program::model::calls::{CallEdge, CallTarget};
use crate::program::model::taxonomy::DispatchKind;
use crate::program::model::workspace::{
    FieldOf, Model, ModelRecordOperation, ModelRoutine, ModelTable, table_by_id_preferring_real,
};
use al_syntax::IdentifierFoldExt;
use std::collections::{BTreeSet, HashMap, HashSet};

pub(crate) const DETECTOR: &str = "d10-self-modifying-loop";
/// ENG-833: the opt-in id for the loops whose key the engine cannot see.
pub(crate) const KEY_UNKNOWN: &str = "d10-key-unknown";
/// ENG-871: the opt-in id for the writes that may run code the engine cannot see.
pub(crate) const WRITES_UNSEEN: &str = "d10-writes-unseen";
/// ENG-994: the opt-in id for the loops where the engine cannot see which fields change.
pub(crate) const WRITES_UNKNOWN: &str = "d10-writes-unknown";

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
    /// The same, and the routine itself writes a primary-key field of the record: every key ends with
    /// the primary key, so the write is in the walked key whichever that is (default id, ENG-833).
    PrimaryKeyOrderUnknown(&'static str),
    /// The loop body re-reads, re-filters or advances its own record (`Get`, `Find`, `Reset`,
    /// `SetRange`, a second `Next`, ...): not measured (ENG-726), so it keeps the old firing.
    Repositions(String),
    /// The engine cannot see which fields change.
    WritesUnknown(&'static str),
    /// The same, only because code on the record's table is not seen ([`effects_unseen`]): no write
    /// that was read moves the row.
    CodeUnseen(&'static str),
    /// ENG-727: another variable on the loop's current row changes a field of the key the loop
    /// walks, or renames the row (`field` empty) ([`moved_by_other`]).
    MovedByOther {
        driver: String,
        field: String,
    },
    /// The same, but the change is safe one way, and the engine cannot see which way the loop walks.
    DirectionUnknown {
        driver: String,
        field: String,
    },
}

impl Risk {
    /// The detector id that reports it. A finding that says what the engine cannot see, not that a
    /// row moves, has an opt-in one: of the loop's order (ENG-833), of the code that runs
    /// (ENG-871), or of the fields that change (ENG-994).
    fn detector(&self) -> &'static str {
        match self {
            Risk::KeyUnknown(_) | Risk::DirectionUnknown { .. } => KEY_UNKNOWN,
            Risk::CodeUnseen(_) => WRITES_UNSEEN,
            Risk::WritesUnknown(_) => WRITES_UNKNOWN,
            _ => DETECTOR,
        }
    }

    /// Whether it names a field the write was read to change.
    fn names_a_write(&self) -> bool {
        matches!(
            self,
            Risk::KeyField(_) | Risk::PrimaryKey(_) | Risk::ModifyAllFiltered(_)
        )
    }

    /// `one_key`: [`walked_keys`] holds one key; without it the text says no more than that the loop may walk
    /// a key with the changed field.
    fn root_cause(&self, routine: &str, op: &str, var: &str, one_key: bool) -> String {
        let safe = "a field that only leaves the loop's filter is safe";
        match self {
            Risk::KeyField(f) if !one_key => format!(
                "{routine} runs {op} on the iterating record {var} inside its own loop after \
                 changing {f}, a field of a key the loop may walk: if it walks that key, Next() \
                 continues from the record's new position, so rows are skipped or visited again \
                 ({safe})."
            ),
            Risk::MovedByOther { driver, field } if !field.is_empty() && !one_key => format!(
                "{routine} runs {op} on {var} after changing {field}, a field of a key the loop \
                 over {driver} may walk, and {var} holds the record {driver} stands on: if it \
                 walks that key, Next() continues from {driver}'s old values, so the loop can \
                 meet the same record again, and may not end ({safe})."
            ),
            Risk::DirectionUnknown { driver, field } if !one_key => format!(
                "{routine} runs {op} on {var} after changing {field}, a field of a key the loop \
                 over {driver} may walk, and {var} holds the record {driver} stands on, but the \
                 engine cannot see the loop's direction: if the change moves the record ahead, \
                 the loop can meet it again, and may not end."
            ),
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
            Risk::KeyUnknown(why) | Risk::PrimaryKeyOrderUnknown(why) => format!(
                "{routine} runs {op} on the iterating record {var} inside its own loop, and the \
                 engine cannot see which key the loop walks ({why}): a change to a field of \
                 that key makes Next() skip rows or visit them again ({safe})."
            ),
            // ENG-939: every change that was read is outside the key.
            Risk::CodeUnseen(why) => format!(
                "{routine} runs {op} on the iterating record {var} inside its own loop. No field \
                 change the engine could read moves the record in the loop's order, but other code \
                 may ({why}): a change to a field of the key the loop walks makes Next() skip rows \
                 or visit them again ({safe})."
            ),
            Risk::WritesUnknown(why) => format!(
                "{routine} runs {op} on the iterating record {var} inside its own loop, and the \
                 engine cannot see which fields change ({why}): a change to a field of the key \
                 the loop walks makes Next() skip rows or visit them again ({safe})."
            ),
            Risk::MovedByOther { driver, field } if field.is_empty() => format!(
                "{routine} renames {var}, and {var} holds the record the loop over {driver} \
                 stands on: the record moves in the loop's order and Next() continues from \
                 {driver}'s old values, so the loop can meet the same record again, and may not \
                 end."
            ),
            Risk::MovedByOther { driver, field } => format!(
                "{routine} runs {op} on {var} after changing {field}, a field of the key the loop \
                 over {driver} walks, and {var} holds the record {driver} stands on: Next() \
                 continues from {driver}'s old values, so the loop can meet the same record \
                 again, and may not end ({safe})."
            ),
            Risk::DirectionUnknown { driver, field } => format!(
                "{routine} runs {op} on {var} after changing {field}, a field of the key the loop \
                 over {driver} walks, and {var} holds the record {driver} stands on, but the \
                 engine cannot see the loop's direction: if the change moves the record ahead, \
                 the loop can meet it again, and may not end."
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
///
/// d10 asks it of names that are written, validated, sorted or filtered on, so always a field's. Two
/// possible ones of the name (ENG-1201) are one here: only whether two places name the same counts.
fn field_id(table: &ModelTable, text: &str) -> Option<String> {
    let find = |name: &str| match table.field_of(name) {
        FieldOf::Own(f) => Some(f.id.clone()),
        FieldOf::Possible(p) => Some(p[0].field.id.clone()),
        FieldOf::No => None,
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

/// Changed fields: (field id, the name as written).
type FieldNames = Vec<(String, String)>;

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
    /// ENG-804: the codeunits written `SingleInstance = true`. A call into one reaches the instance
    /// whose global a record parameter may be ([`sets_own_order`]).
    single_instance: HashSet<&'m str>,
    /// ENG-804: the subscribers of each event, by the routine that declares it: no call edge of the
    /// model joins the two.
    subscribers: HashMap<&'m str, Vec<&'m str>>,
    /// Whether some subscriber names its event in a way the engine cannot read: it may be any's.
    unreadable_subscriber: bool,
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
    const LOST: &str = "some of the program's code did not parse, and may run here";
    let lost = &cx.model.events.graph.lost_code;
    subscribers_unseen(cx, &table.app_guid).or_else(|| {
        lost.tables_lc
            .contains(&table.name.fold_identifier())
            .then_some(LOST)
    })
}

/// Why the engine cannot see every subscriber of an event that app `app_guid` declares (a table's or
/// a codeunit's), or `None`.
fn subscribers_unseen(cx: &Cx<'_>, app_guid: &str) -> Option<&'static str> {
    if cx.model.role_of_app(app_guid) != crate::program::model::role::Role::Primary {
        return Some(
            "the engine cannot see this table's triggers and subscribers: the table belongs to another app",
        );
    }
    if let Some(why) = cx.workspace_unseen {
        return Some(why);
    }
    // Review r2 (sol P1-2): a lost procedure anywhere may be a subscriber.
    cx.model
        .events
        .graph
        .lost_code
        .anywhere()
        .then_some("some of the program's code did not parse, and may run here")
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

/// `text` without the parentheses around it and `this.` (`(R)`, `this.G`).
fn without_this(text: &str) -> &str {
    let t = text.trim().trim_start_matches('(');
    let t = if t.len() < text.trim().len() {
        t.trim_end_matches(')')
    } else {
        t
    };
    match t.get(..5) {
        Some(p) if p.eq_fold_identifier("this.") => &t[5..],
        _ => t,
    }
}

/// The variable `text` names, as a [`field_key`].
fn bare_name(text: &str) -> String {
    field_key(without_this(text))
}

/// Whether call site argument `text` is the record variable `var` or one of its fields. `var` is a
/// [`field_key`] here and below (ENG-736): an operation and an argument keep the quotes they were
/// written with (`"Cust Rec".Copy(..)`), a declared name has none.
fn names_var(text: &str, var: &str) -> bool {
    let text = without_this(text);
    let mut quoted = false;
    let dot = text.char_indices().find(|(_, c)| {
        quoted ^= *c == '"';
        *c == '.' && !quoted
    });
    field_key(dot.map_or(text, |(i, _)| &text[..i])) == var
}

/// Whether `a` assigns the record `var` itself (`R := Other`), not a field that has its name
/// (`Line.Customer := ..`).
fn assigns_whole(a: &PVarAssignment, var: &str) -> bool {
    !a.lhs_is_member && field_key(&a.lhs_name) == var
}

/// Whether `var` is a local record variable of `r`: no parameter, global, implicit `Rec` or
/// receiver. Only code it is given to can change it, and only `r` gives it.
fn is_own_local(r: &ModelRoutine, var: &str) -> bool {
    r.record_variables
        .iter()
        .find(|rv| field_key(&rv.name) == var)
        .is_some_and(|rv| !rv.is_parameter && !rv.is_implicit_rec && !rv.is_receiver)
        && r.variables
            .find(|v| field_key(&v.name) == var)
            .is_some_and(|v| v.scope.as_deref() == Some("local"))
}

/// Whether call site `c` may change `var`'s key, filters or fields: it takes the record, or
/// one of its fields, by `var` (`Clear(R)`, `Evaluate(R.Amount, ..)`, a setup procedure with a
/// `var` parameter), or calls a procedure of its table on it (`R.UpdateAmounts()`). Review r1 (sol
/// P2, Opus P3): a by-value parameter of a workspace procedure, a platform call reading a field
/// (`Message('%1', R.Name)`), and a read-only platform method of the record (`R.FieldCaption(..)`)
/// do not; a whole record given to any other call, or to a callee the engine does not see, does.
fn call_takes(cx: &Cx<'_>, r: &ModelRoutine, c: &PCallSite, var: &str) -> bool {
    // A record operation (`R.Modify()`, `R.SetRange(..)`) is no call site: a member call on the
    // record here is a procedure of its table or a platform method the body walk does not list.
    let receiver_call = matches!(&c.callee, PCallee::Member { receiver, method }
        if field_key(receiver) == var
            && !READ_ONLY_RECORD_METHODS.contains(&method.fold_identifier().as_str()));
    receiver_call
        || c.argument_texts.iter().enumerate().any(|(i, a)| {
            names_var(a, var) && argument_may_change(cx, r, c, i, bare_name(a) == var)
        })
}

/// Whether call site `c` may change its argument `i` (`whole`: the record itself, else a field).
fn argument_may_change(
    cx: &Cx<'_>,
    r: &ModelRoutine,
    c: &PCallSite,
    i: usize,
    whole: bool,
) -> bool {
    let edges = cx
        .calls_by_site
        .get(c.id.as_str())
        .map_or(&[][..], |v| v.as_slice());
    let targets: Vec<&ModelRoutine> = edges
        .iter()
        .filter_map(|e| match &e.target {
            CallTarget::One(to) => cx.routines.get(to.as_str()).copied(),
            // Then a target is missing below, and the argument may change.
            CallTarget::OneOf { .. } | CallTarget::NotKnown => None,
        })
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
    if !builtin {
        return true;
    }
    if whole {
        // ENG-735: the AL compiler's reference table says whether a platform method writes a
        // whole record it is given (`RecordRef.SetTable(R)` does; `GetTable(R)` takes a copy,
        // measured: eng735/eng736 probes, BC 28.4 Linux and Windows). A copy still moves the
        // loop's row when the receiver writes it (`RR.GetTable(R); ..; RR.Modify()`: probe R1),
        // so the copy is harmless only in a local receiver that `r` never writes or hands on.
        let PCallee::Member { receiver, method } = &c.callee else {
            return true;
        };
        return crate::program::resolve::platform_writes::may_write_ref_arg(method, i as u32)
            || receiver_may_write(r, receiver);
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

/// ENG-735: whether `receiver`, which a platform call gave a copy of a record, may write that row
/// back: it is no local variable of `r` (a global, parameter or object is written elsewhere), or
/// `r` runs `Modify`, `Rename` or `Insert` on it, passes it to any call, or copies it into another
/// variable (`RR2 := RR` shares a RecordRef's row).
fn receiver_may_write(r: &ModelRoutine, receiver: &str) -> bool {
    let rk = field_key(receiver);
    let local = r
        .variables
        .find(|v| field_key(&v.name) == rk)
        .is_some_and(|v| v.scope.as_deref() == Some("local"))
        && !r
            .record_variables
            .iter()
            .any(|rv| field_key(&rv.name) == rk && (rv.is_parameter || rv.is_implicit_rec));
    if !local {
        return true;
    }
    let writes = |m: &str| matches!(m.fold_identifier().as_str(), "modify" | "rename" | "insert");
    r.record_operations
        .iter()
        .any(|o| field_key(&o.record_variable_name) == rk && writes(&o.op))
        || r.call_sites.iter().any(|c| {
            matches!(&c.callee, PCallee::Member { receiver, method }
                if field_key(receiver) == rk && writes(method))
                || c.argument_texts.iter().any(|a| names_var(a, &rk))
        })
        || r.var_assignments.iter().any(|a| {
            a.rhs_identifier
                .as_deref()
                .is_some_and(|s| field_key(s) == rk)
        })
}

/// The fields of the keys `var`'s loop at `at` may walk ([`walked_keys`]), plus the primary key, as
/// field ids. `Err` when the engine cannot know it.
fn watched_set(
    cx: &Cx<'_>,
    r: &ModelRoutine,
    var: &str,
    table: &ModelTable,
    at: &PAnchor,
) -> Result<BTreeSet<String>, &'static str> {
    if !r
        .record_variables
        .iter()
        .any(|rv| field_key(&rv.name) == var)
    {
        return Err("the record variable is not known");
    }
    // A local's key is set in this routine; another record's only when the routine sets it first.
    if !is_own_local(r, var) {
        sets_own_order(cx, r, var, at)?;
    }
    for o in r
        .record_operations
        .iter()
        .filter(|o| field_key(&o.record_variable_name) == var)
    {
        // `Copy` carries the source's key (T13); `R := Other` does not (T12). (`SetView` and the
        // other view calls are no record operation: `call_takes` reads them, review r1 Opus P3.)
        if o.op == "Copy" {
            return Err("the record copies another record's key");
        }
    }
    // `Ascending(false)` before a loop turns the walk round and keeps the key (T4, ENG-727).
    if r.call_sites.iter().any(|c| {
        call_takes(cx, r, c, var) && (!is_ascending(c, var) || within(&c.source_anchor, at))
    }) {
        return Err("the record is passed to a call");
    }
    // Every sort order ends with the primary key.
    let mut out: BTreeSet<String> = own_primary_key_ids(table)?.into_iter().collect();
    out.extend(walked_keys(r, var, table, at)?.into_iter().flatten());
    Ok(out)
}

/// The members of `k` as field ids.
fn key_ids(k: &crate::program::model::workspace::ModelKey) -> Result<Vec<String>, &'static str> {
    if k.conditional {
        return Err("a key differs between builds");
    }
    k.resolved()
        .map(|v| v.into_iter().map(str::to_string).collect())
        .ok_or("a key member does not resolve")
}

/// Review r1 (Opus P2-1): the primary key is the table's own first key. A table extension's key
/// merged into a table is no primary key (a symbol table's own keys come first, ENG-750).
fn own_primary_key_ids(table: &ModelTable) -> Result<Vec<String>, &'static str> {
    key_ids(own_primary_key(table).ok_or("the table's keys are not known")?)
}

/// ENG-939: the keys the loop at `at` over `var` may walk, by the routine's own statements. The last
/// `SetCurrentKey` or `Reset` that ran decides, also one after the find (eng939/probe W1 to W4): the
/// last one that runs before the loop on every path, and each one after it that can run before the
/// loop's last pass, an outer loop's next pass included (W5). None on every path: the primary key too.
fn walked_keys(
    r: &ModelRoutine,
    var: &str,
    table: &ModelTable,
    at: &PAnchor,
) -> Result<BTreeSet<Vec<String>>, &'static str> {
    let start = |a: &PAnchor| (a.start_line, a.start_column);
    let set = r
        .statement_tree
        .as_deref()
        .and_then(|tree| last_order_set(tree, r, var, at));
    let to = passes_end(r, at, set);
    let mut out = BTreeSet::new();
    if set.is_none() {
        out.insert(own_primary_key_ids(table)?);
    }
    for o in r.record_operations.iter().filter(|o| {
        let s = start(&o.source_anchor);
        field_key(&o.record_variable_name) == var && set.is_none_or(|p| s >= p) && s <= to
    }) {
        match o.op.as_str() {
            "Reset" => {
                out.insert(own_primary_key_ids(table)?);
            }
            "SetCurrentKey" => {
                let ids = o
                    .field_arguments
                    .as_ref()
                    .ok_or("a SetCurrentKey field is not a literal")?
                    .iter()
                    .map(|a| field_id(table, a).ok_or("a SetCurrentKey field does not resolve"))
                    .collect::<Result<Vec<_>, _>>()?;
                out.extend(selected_keys(table, ids)?);
            }
            _ => {}
        }
    }
    Ok(out)
}

/// ENG-939: the key `SetCurrentKey(ids)` selects: the table's first own key that starts with them
/// (eng736/probe P1, P2, E1). With none, an extension's key (E2): which of several comes first is not
/// known, nor whether an app that is not loaded adds one, so each of them and the fields alone.
fn selected_keys(table: &ModelTable, ids: Vec<String>) -> Result<Vec<Vec<String>>, &'static str> {
    let mut out = Vec::new();
    for own in [true, false] {
        for k in table.keys.iter().filter(|k| k.declared_by.is_none() == own) {
            match key_ids(k) {
                Ok(m) if m.starts_with(&ids) => {
                    if own {
                        return Ok(vec![m]);
                    }
                    out.push(m);
                }
                // A key that is not known may be the one selected.
                Err(why) if k.members.len() >= ids.len() => return Err(why),
                _ => {}
            }
        }
    }
    out.push(ids);
    Ok(out)
}

/// Where the last `Reset` or `SetCurrentKey` on `var` that runs before the loop at `at` on every path
/// stands.
fn last_order_set(
    tree: &PCFNNode,
    r: &ModelRoutine,
    var: &str,
    at: &PAnchor,
) -> Option<(u32, u32)> {
    let start = |a: &PAnchor| (a.start_line, a.start_column);
    r.record_operations
        .iter()
        .filter(|o| {
            field_key(&o.record_variable_name) == var
                && matches!(o.op.as_str(), "Reset" | "SetCurrentKey")
                && start(&o.source_anchor) < start(at)
                && !in_an_arm(tree, &o.id)
                && !in_loop_header(tree, start(&o.source_anchor))
                && !may_be_skipped(tree, start(&o.source_anchor), start(at))
        })
        .map(|o| start(&o.source_anchor))
        .max()
}

/// Whether `p` stands in an `until` or in the bounds of a `for`. Review (sol): a `break` skips an
/// `until`, and the bounds run once, not on each pass. A `while` condition does run before each pass.
fn in_loop_header(n: &PCFNNode, p: (u32, u32)) -> bool {
    match [&n.children, &n.else_children]
        .into_iter()
        .flatten()
        .flatten()
        .find(|k| holds(k, p))
    {
        Some(k) => in_loop_header(k, p),
        None => holds(n, p) && matches!(n.kind.as_str(), "for" | "foreach" | "repeat"),
    }
}

/// Where the code ends that can run after the statement at `p` and before the last pass of the loop
/// at `at`: an outer loop that holds the loop but not `p` runs the code after the loop before its
/// next pass. `p` `None`: any outer loop.
fn passes_end(r: &ModelRoutine, at: &PAnchor, p: Option<(u32, u32)>) -> (u32, u32) {
    let end = |a: &PAnchor| (a.end_line, a.end_column);
    r.loops
        .iter()
        .map(|l| &l.source_anchor)
        .filter(|l| within(at, l) && p.is_none_or(|p| (l.start_line, l.start_column) > p))
        .map(end)
        .fold(end(at), std::cmp::max)
}

/// ENG-804: `Ok` when the routine itself sets the order of `var`, a record that is not its own local
/// (a parameter, a global, the implicit `Rec`), before the loop at `at`: one `Reset` or
/// `SetCurrentKey` on it comes before the loop on every path (no branch, case arm, loop body or
/// `asserterror` part the loop is outside of holds it alone). [`walked_keys`] then reads the key as
/// for a local. Not on every path (an order set in two
/// branches, or only in the loop): the caller's order may stand, so `Err`.
/// Voids, from that statement to the loop's end: a call that may reach the instance holding the
/// record: a procedure of the same object (it re-keys a global or the implicit `Rec` with no
/// argument; a `var` parameter may be the caller's global), a single-instance codeunit, or a callee
/// the engine does not resolve or knows from symbols only; and for a global or implicit record of a
/// codeunit, the codeunit itself: an event subscriber of it may re-key the record while any write
/// raises its event (a manually bound or single-instance codeunit; AL allows subscribers only in
/// codeunits, and the model may not hold every routine of a dependency's codeunit).
fn sets_own_order(
    cx: &Cx<'_>,
    r: &ModelRoutine,
    var: &str,
    at: &PAnchor,
) -> Result<(), &'static str> {
    const CALLER: &str = "the caller sets it";
    let parameter = r
        .record_variables
        .iter()
        .find(|rv| field_key(&rv.name) == var)
        .is_some_and(|rv| rv.is_parameter);
    if !parameter && r.object_type.eq_fold_identifier("Codeunit") {
        return Err(CALLER);
    }
    let tree = r.statement_tree.as_deref().ok_or(CALLER)?;
    let p = last_order_set(tree, r, var, at).ok_or(CALLER)?;
    if reached_since(cx, r, var, p, at, true) {
        return Err("code the routine runs may set the key or move a row");
    }
    Ok(())
}

/// ENG-804: whether code that runs after the statement at `p` and before the loop at `at` ends its
/// last pass may reach the instance `r`'s record `var` is, or move a row of its table
/// ([`may_reach_instance`]): `r`'s calls, and the triggers and subscribers `r`'s own writes run. An
/// outer loop that holds the loop but not `p` runs the code after the loop before its next pass, so
/// it counts. (A row `r` itself moves through another variable is [`moved_by_other`]'s.) `fields`: or
/// write a field of that instance (review r2, Opus P2-1).
fn reached_since(
    cx: &Cx<'_>,
    r: &ModelRoutine,
    var: &str,
    p: (u32, u32),
    at: &PAnchor,
    fields: bool,
) -> bool {
    let table = r
        .record_variables
        .iter()
        .find(|rv| field_key(&rv.name) == var)
        .and_then(|rv| rv.table_id.as_deref());
    let to = passes_end(r, at, Some(p));
    let runs = |a: &PAnchor| {
        let s = (a.start_line, a.start_column);
        s > p && s <= to
    };
    // Review r1 (sol P1-1, Opus P2-3): the routine's own statements on a second name of the record.
    let same: Vec<String> = r
        .record_variables
        .iter()
        .filter(|rv| table.is_some() && rv.table_id.as_deref() == table)
        .map(|rv| field_key(&rv.name))
        .filter(|v| may_be_same(r, var, v))
        .collect();
    if r.record_operations.iter().any(|o| {
        runs(&o.source_anchor)
            && (re_orders(&o.op) || (fields && (refills(&o.op) || o.op == "Validate")))
            && same.contains(&field_key(&o.record_variable_name))
    }) || r
        .call_sites
        .iter()
        .any(|c| runs(&c.source_anchor) && same.iter().any(|v| call_takes(cx, r, c, v)))
        || (fields && fills_one_of(r, &same, runs))
    {
        return true;
    }
    // What `var`'s own writes run is given the record: `effect_writes` reads the fields it writes.
    let mut own: Vec<&CallEdge> = Vec::new();
    let mut from: Vec<&CallEdge> = Vec::new();
    for c in r.call_sites.iter().filter(|c| runs(&c.source_anchor)) {
        match cx.calls_by_site.get(c.id.as_str()) {
            Some(edges) if !edges.is_empty() => from.extend(edges.iter().copied()),
            _ => return true,
        }
    }
    for o in r
        .record_operations
        .iter()
        .filter(|o| runs(&o.source_anchor))
    {
        match write_effects(cx, r, o) {
            Some(edges) if field_key(&o.record_variable_name) == var => own.extend(edges),
            Some(edges) => from.extend(edges),
            None => return true,
        }
    }
    may_reach_instance(cx, r, table, own, false) || may_reach_instance(cx, r, table, from, fields)
}

/// Whether `r`, where `runs` says so, assigns one of the records `names` or a field of it.
fn fills_one_of(r: &ModelRoutine, names: &[String], runs: impl Fn(&PAnchor) -> bool) -> bool {
    r.field_access_sites().any(|(fa, _)| {
        fa.access != FieldAccessKind::Read
            && names.contains(&field_key(&fa.record_variable_name))
            && runs(&fa.source_anchor)
    }) || r
        .var_assignments
        .iter()
        .any(|a| names.iter().any(|v| assigns_whole(a, v)) && runs(&a.source_anchor))
}

/// The triggers and subscribers record operation `o` of `r` runs; none for an operation that writes
/// nothing, `None` when the engine cannot see them all.
fn write_effects<'a>(
    cx: &Cx<'a>,
    r: &'a ModelRoutine,
    o: &'a ModelRecordOperation,
) -> Option<Vec<&'a CallEdge>> {
    if !WRITES.contains(&o.op.as_str()) {
        return Some(Vec::new());
    }
    let table = o.table_id.as_deref().and_then(|id| cx.tables.get(id))?;
    if effects_unseen(cx, table).is_some() {
        return None;
    }
    let edges = cx.effects.get(&(r.id.as_str(), o.id.as_str()));
    Some(edges.cloned().unwrap_or_default())
}

/// The record operations that run a table's triggers or raise its events.
const WRITES: &[&str] = &[
    "Insert",
    "Modify",
    "ModifyAll",
    "Delete",
    "DeleteAll",
    "Rename",
    "Validate",
];

/// The most routines [`may_reach_instance`] reads in one call's cone; past it the cone is not known.
const CONE_LIMIT: usize = 4000;

/// ENG-804: whether the code behind the edges `todo` of `r` may reach the instance that holds `r`'s
/// record, or move a row of its table `loop_table`, at any depth: its cone (the routines it calls, and
/// the triggers and subscribers their record writes run) reaches a routine of `r`'s own object (a
/// record of the same table through another variable is another instance, but counts here), a
/// single-instance codeunit (a `var` parameter may be its global), a routine with no body (known from
/// symbols, where `SingleInstance` is not), an unresolved call, a write to `loop_table` (it may move
/// the row the loop stands on: ENG-808's helper, bc-batch-next G9), a routine that sets the order or
/// place of a record of that table it does not own ([`re_orders_shared`]), or a write or a raised
/// event whose triggers and subscribers the engine cannot all see. A cone past [`CONE_LIMIT`] is not
/// known and counts as reaching. Platform methods reach nothing. `fields`: a write to a field of a
/// record it does not own counts too.
fn may_reach_instance<'a>(
    cx: &Cx<'a>,
    r: &ModelRoutine,
    loop_table: Option<&str>,
    mut todo: Vec<&'a CallEdge>,
    fields: bool,
) -> bool {
    use crate::program::model::taxonomy::Resolution;
    let mut seen: HashSet<&str> = HashSet::new();
    let mut subscribers: Vec<&str> = Vec::new();
    loop {
        let id = if let Some(id) = subscribers.pop() {
            id
        } else if let Some(e) = todo.pop() {
            if matches!(e.resolution, Resolution::Builtin) {
                continue;
            }
            match &e.target {
                CallTarget::One(to) => to.as_str(),
                CallTarget::OneOf { .. } | CallTarget::NotKnown => return true,
            }
        } else {
            return false;
        };
        let Some(t) = cx.routines.get(id).copied() else {
            return true;
        };
        if !seen.insert(t.id.as_str()) {
            continue;
        }
        // An event's own body is empty: what it runs is its subscribers (review r1, Opus P1-1).
        if t.declares_event() {
            if subscribers_unseen(cx, &t.app_guid).is_some() || cx.unreadable_subscriber {
                return true;
            }
            if let Some(s) = cx.subscribers.get(t.id.as_str()) {
                subscribers.extend(s);
            }
        }
        if loop_table.is_some_and(|table| re_orders_shared(cx, t, table, fields)) {
            return true;
        }
        if seen.len() > CONE_LIMIT
            || t.object_id == r.object_id
            || cx.single_instance.contains(t.object_id.as_str())
            || !t.body_available
            || t.parse_incomplete
            || t.names_opaque
        {
            return true;
        }
        for s in &t.call_sites {
            match cx.calls_by_site.get(s.id.as_str()) {
                Some(edges) if !edges.is_empty() => todo.extend(edges.iter().copied()),
                _ => return true,
            }
        }
        for o in &t.record_operations {
            if WRITES.contains(&o.op.as_str()) && o.table_id.as_deref() == loop_table {
                return true;
            }
            match write_effects(cx, t, o) {
                Some(edges) => todo.extend(edges),
                None => return true,
            }
        }
    }
}

/// How another routine can hold the instance of `r`'s record variable `var`: `None` for `r`'s own (a
/// local, or a parameter that copies the record).
#[derive(PartialEq)]
enum Shared {
    Global,
    /// A `var` parameter or the implicit `Rec`: the instance the caller names.
    Callers,
}

fn shared(r: &ModelRoutine, var: &str) -> Option<Shared> {
    let rv = r
        .record_variables
        .iter()
        .find(|rv| field_key(&rv.name) == var)?;
    if rv.is_implicit_rec || rv.is_receiver {
        return Some(Shared::Callers);
    }
    if rv.is_parameter {
        let by_value = r
            .parameters
            .iter()
            .any(|p| Some(p.index) == rv.parameter_index && !p.is_var);
        return (!by_value).then_some(Shared::Callers);
    }
    (!is_own_local(r, var)).then_some(Shared::Global)
}

/// Whether the record variables `a` and `b` of `r` may be one instance under two names (a caller may
/// give its record twice, or its global to a procedure that also names the global). Two globals are
/// two instances.
fn may_be_same(r: &ModelRoutine, a: &str, b: &str) -> bool {
    a != b
        && match (shared(r, a), shared(r, b)) {
            (Some(x), Some(y)) => x == Shared::Callers || y == Shared::Callers,
            _ => false,
        }
}

/// Whether record operation `op` sets a record's order or place.
fn re_orders(op: &str) -> bool {
    matches!(op, "Next" | "GetBySystemId") || REPOSITIONING_OPS.contains(&op)
}

/// Whether record operation `op` fills a record's fields without a load.
fn refills(op: &str) -> bool {
    matches!(op, "Init" | "TransferFields" | "Copy" | "Clear")
}

/// Whether every target of call site `c` is a platform method.
fn is_platform(cx: &Cx<'_>, c: &PCallSite) -> bool {
    use crate::program::model::taxonomy::Resolution;
    cx.calls_by_site.get(c.id.as_str()).is_some_and(|edges| {
        !edges.is_empty()
            && edges
                .iter()
                .all(|e| matches!(e.resolution, Resolution::Builtin))
    })
}

/// Whether `t` sets the order or place of a record of `table` another routine may hold, itself or
/// through a platform method; the AL code it calls is read on its own (review r1, sol P1-4, Opus
/// P2-2: a bound subscriber, or a codeunit given as an argument, that re-keys its own global, the
/// caller's `var` record). `fields`: or writes a field of it.
fn re_orders_shared(cx: &Cx<'_>, t: &ModelRoutine, table: &str, fields: bool) -> bool {
    let held: Vec<String> = t
        .record_variables
        .iter()
        .filter(|rv| rv.table_id.as_deref() == Some(table))
        .map(|rv| field_key(&rv.name))
        .filter(|v| shared(t, v).is_some())
        .collect();
    !held.is_empty()
        && (t.record_operations.iter().any(|o| {
            (re_orders(&o.op) || (fields && (refills(&o.op) || o.op == "Validate")))
                && held.contains(&field_key(&o.record_variable_name))
        }) || (fields && fills_one_of(t, &held, |_| true))
            || t.call_sites
                .iter()
                .any(|c| is_platform(cx, c) && held.iter().any(|v| call_takes(cx, t, c, v))))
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
    if r.var_assignments.iter().any(|a| assigns_whole(a, var)) {
        return Err("the record is assigned from another record");
    }
    let mut out = BTreeSet::new();
    for o in r.record_operations.iter().filter(|o| {
        matches!(o.op.as_str(), "SetRange" | "SetFilter")
            && field_key(&o.record_variable_name) == var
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
/// `OnBeforeModifyEvent`), as field ids, and why code the engine cannot see may write more
/// ([`effects_unseen`]). `Err` when one of a workspace table may change anything (another app's
/// table is not seen anyway, ENG-871): a call inside it, a record operation on the record other than a
/// read-only one (`Validate(Other, ..)`, `Init`, `TransferFields`, `Get`: review r1 Opus P1-1),
/// a whole-record assignment, a `with`, a target with no body. Writes count on any record
/// variable of the table (the record parameter may have any name, the implicit `Rec` a reserved
/// one: review r1 sol P1-2).
fn effect_writes(
    cx: &Cx<'_>,
    r: &ModelRoutine,
    op: &ModelRecordOperation,
    table: &ModelTable,
) -> Result<(BTreeSet<String>, Option<&'static str>), &'static str> {
    let (writes, unseen, unread) = effect_writes_seen(cx, r, op, table);
    let own = cx.model.role_of_app(&table.app_guid) == crate::program::model::role::Role::Primary;
    match unread {
        Some(why) if own => Err(why),
        // The code it does see says more than that another app's is not seen.
        _ => Ok((writes, unread.or(unseen))),
    }
}

/// [`effect_writes`]'s reading, kept apart: the writes it sees, why code on the table may not be
/// seen ([`effects_unseen`]), and the first reason the code it does see may write more. A `Delete`
/// counts the writes it sees even then (ENG-736: an `OnDelete` that writes a key field and then
/// calls `DeleteLines()`).
fn effect_writes_seen(
    cx: &Cx<'_>,
    r: &ModelRoutine,
    op: &ModelRecordOperation,
    table: &ModelTable,
) -> (BTreeSet<String>, Option<&'static str>, Option<&'static str>) {
    let unseen = effects_unseen(cx, table);
    let mut unread = None;
    // ENG-835: a routine whose calls the model does not keep is dependency code, which can name
    // only its own app's tables and those of its dependencies, never the primary app's, so
    // `effects_unseen` already says the effects are not read.
    debug_assert!(
        cx.model.calls.keeps(r) || unseen.is_some(),
        "a not-kept routine writes a table whose effects read as seen"
    );
    let mut out = BTreeSet::new();
    let edges = cx.effects.get(&(r.id.as_str(), op.id.as_str()));
    for e in edges.into_iter().flatten() {
        let t = match &e.target {
            CallTarget::One(to) => cx.routines.get(to.as_str()),
            // What it runs is then not known (below).
            CallTarget::OneOf { .. } | CallTarget::NotKnown => None,
        };
        let Some(t) = t else {
            unread = unread.or(Some("a trigger or subscriber it runs is not known"));
            continue;
        };
        if !t.body_available || t.parse_incomplete || t.names_opaque {
            unread = unread.or(Some("a trigger or subscriber it runs cannot be read"));
            continue;
        }
        if !t.call_sites.is_empty() {
            unread = unread.or(Some("a trigger or subscriber it runs makes calls"));
        }
        // The record variables of the table in the trigger (its `Rec`, a subscriber's parameter).
        let of_table: BTreeSet<String> = t
            .record_variables
            .iter()
            .filter(|rv| {
                // Review r2 (sol P2): the record the operation runs on, not every record of the
                // table: a trigger's implicit `Rec`, or a subscriber's first parameter (the event's
                // `Rec`: `OnBefore/AfterModifyEvent`, `OnBefore/AfterValidateEvent`), never its
                // `xRec` or a local. One taken by value is the subscriber's own copy (ENG-736).
                rv.is_implicit_rec
                    || rv.is_receiver
                    || (rv.is_parameter
                        && rv.parameter_index == Some(0)
                        && t.parameters.iter().any(|p| p.index == 0 && p.is_var)
                        && rv
                            .table_id
                            .as_deref()
                            .is_some_and(|id| id.eq_fold_identifier(&table.id)))
            })
            .map(|rv| field_key(&rv.name))
            .collect();
        for o in t.record_operations.iter().filter(|o| {
            of_table.contains(&field_key(&o.record_variable_name))
                && !READ_ONLY_RECORD_METHODS.contains(&o.op.fold_identifier().as_str())
        }) {
            unread = unread.or(Some(
                "a trigger or subscriber it runs changes the record beyond assignments",
            ));
            // ENG-871 (review): what `Validate` runs may write more, but its own field is read.
            if o.op == "Validate"
                && let Some(f) = o.field_arguments.as_ref().and_then(|a| a.first())
            {
                out.extend(field_id(table, f));
            }
        }
        if t.var_assignments
            .iter()
            .any(|a| of_table.iter().any(|v| assigns_whole(a, v)))
        {
            unread = unread.or(Some(
                "a trigger or subscriber it runs assigns the record as a whole",
            ));
        }
        for (fa, _) in t.field_access_sites() {
            if matches!(
                fa.access,
                FieldAccessKind::Write | FieldAccessKind::ReadWrite
            ) && of_table.contains(&field_key(&fa.record_variable_name))
            {
                match field_id(table, &fa.field_name) {
                    Some(id) => {
                        out.insert(id);
                    }
                    None => {
                        unread = unread.or(Some("a field a trigger writes does not resolve"));
                    }
                }
            }
        }
    }
    (out, unseen, unread)
}

/// Whether the statement `n` holds the source position `at`.
fn holds(n: &PCFNNode, at: (u32, u32)) -> bool {
    n.source_range
        .is_some_and(|(sl, sc, el, ec)| (sl, sc) <= at && at < (el, ec))
        || [&n.children, &n.else_children]
            .into_iter()
            .flatten()
            .flatten()
            .any(|k| holds(k, at))
}

/// Whether the operation or call `id` sits in an arm of a ternary, so it may not run (review r1, sol
/// P1-2).
fn in_an_arm(tree: &PCFNNode, id: &str) -> bool {
    let mut out = Vec::new();
    arm_leaves(tree, &HashSet::from([id]), false, &mut out);
    !out.is_empty()
}

/// The ids in `ops` of the leaves of `n` that sit in an arm of a ternary (a loop's `until` holds
/// its leaves in `condition_leaves`), or in an argument of a call there (`in_arm`: `n` does; only the
/// arm's own leaf is marked).
fn arm_leaves<'a>(n: &'a PCFNNode, ops: &HashSet<&str>, in_arm: bool, out: &mut Vec<&'a str>) {
    let in_arm = in_arm || n.ternary_arm().is_some();
    if in_arm {
        out.extend(
            [n.operation_id.as_deref(), n.callsite_id.as_deref()]
                .into_iter()
                .flatten()
                .filter(|id| ops.contains(id)),
        );
    }
    for k in [&n.condition_leaves, &n.children, &n.else_children]
        .into_iter()
        .flatten()
        .flatten()
    {
        arm_leaves(k, ops, in_arm, out);
    }
}

/// Whether the statement at `p` may be left out on a path to the one at `at`: a branch or loop
/// body holds `p` and not `at`.
fn may_be_skipped(n: &PCFNNode, p: (u32, u32), at: (u32, u32)) -> bool {
    [&n.children, &n.else_children]
        .into_iter()
        .flatten()
        .any(|group| {
            let Some(k) = group.iter().find(|k| holds(k, p)) else {
                return false;
            };
            let with_at = match n.kind.as_str() {
                // Review r2 (sol): the error stops the body of an `asserterror` part way.
                _ if n.path_hint() == Some(PathHint::AssertError) => false,
                "case" => holds(k, at),
                "if" | "while" | "for" | "foreach" | "repeat" | "try" => {
                    group.iter().any(|k| holds(k, at))
                }
                _ => true,
            };
            !with_at || may_be_skipped(k, p, at)
        })
}

/// The fields `r` assigns on `var` between the last operation that loads it before the loop at
/// `scope` and that loop, on every path to it: they move the record as a change in the loop does
/// (eng736/probe D8).
fn changed_before(r: &ModelRoutine, var: &str, table: &ModelTable, scope: &PAnchor) -> FieldNames {
    let start = |a: &PAnchor| (a.start_line, a.start_column);
    let at = start(scope);
    let loaded = r
        .record_operations
        .iter()
        .filter(|o| {
            field_key(&o.record_variable_name) == var
                && matches!(
                    o.op.as_str(),
                    "Get"
                        | "GetBySystemId"
                        | "Find"
                        | "FindFirst"
                        | "FindLast"
                        | "FindSet"
                        | "Next"
                )
        })
        .map(|o| start(&o.source_anchor))
        .filter(|p| *p < at)
        .max();
    let (Some(loaded), Some(tree)) = (loaded, r.statement_tree.as_deref()) else {
        return Vec::new();
    };
    // Review r2 (sol): the key the loop walks must be chosen on every path to it, or a key chosen
    // on a path that leaves (`SetCurrentKey(..); FindFirst(); exit;`) is charged to the loop.
    if r.record_operations.iter().any(|o| {
        o.op == "SetCurrentKey"
            && field_key(&o.record_variable_name) == var
            && (start(&o.source_anchor) > at || may_be_skipped(tree, start(&o.source_anchor), at))
    }) {
        return Vec::new();
    }
    // Review r2 (sol): a loop around this one that leaves out the load reloads the record or
    // leaves this loop before a `Delete` on a later pass: a change before it is not judged.
    let holds_load = |l: &PLoop| {
        let a = &l.source_anchor;
        (a.start_line, a.start_column) <= loaded && loaded < (a.end_line, a.end_column)
    };
    if r.loops.iter().any(|l| {
        within(scope, &l.source_anchor) && !within(&l.source_anchor, scope) && !holds_load(l)
    }) {
        return Vec::new();
    }
    // `R := Saved` may put the record back: only a change after the last one counts (Opus r2).
    let cut = r
        .var_assignments
        .iter()
        .filter(|a| assigns_whole(a, var))
        .map(|a| start(&a.source_anchor))
        .filter(|p| loaded < *p && *p < at)
        .max()
        .unwrap_or(loaded);
    let between = |a: &PAnchor| cut < start(a) && start(a) < at;
    r.field_access_sites()
        .filter(|(fa, _)| {
            matches!(
                fa.access,
                FieldAccessKind::Write | FieldAccessKind::ReadWrite
            ) && field_key(&fa.record_variable_name) == var
                && between(&fa.source_anchor)
                && !may_be_skipped(tree, start(&fa.source_anchor), at)
        })
        .filter_map(|(fa, _)| Some((field_id(table, &fa.field_name)?, fa.field_name.to_string())))
        .collect()
}

/// Record operations that leave the row a loop stands on as it is ([`only_deletes`]).
/// `GetBySystemId` is not one: whether it moves the loop is not measured.
const KEEPS_THE_ROW: &[&str] = &[
    "Delete",
    "Next",
    "SetLoadFields",
    "AddLoadFields",
    "CalcFields",
    "TestField",
    "Count",
    "CountApprox",
    "IsEmpty",
    "LockTable",
];

/// [`only_deletes`]'s question of every path: whether the record is as a `Find` left it when the
/// `Delete` runs.
struct UntouchedSinceFind<'a> {
    delete: &'a str,
    finds: HashSet<&'a str>,
    /// The operations and calls that may change it.
    changes: HashSet<&'a str>,
    /// The ones the walk met: a call the tree leaves out (one in a `case` label) is not.
    met: HashSet<&'a str>,
    seen: PathStates,
    opaque: bool,
}

const TOUCHED: PathStates = 1;
const AS_FOUND: PathStates = 2;

impl PathQuestion for UntouchedSinceFind<'_> {
    fn leaf(&mut self, leaf: &PCFNNode, s: PathStates) -> PathStates {
        let ids = [leaf.operation_id.as_deref(), leaf.callsite_id.as_deref()];
        if ids.contains(&Some(self.delete)) {
            self.seen |= s;
        }
        for id in ids.into_iter().flatten() {
            if let Some(c) = self.changes.get(id) {
                self.met.insert(c);
            }
        }
        let is_in = |set: &HashSet<&str>| ids.iter().flatten().any(|id| set.contains(id));
        if is_in(&self.changes) {
            TOUCHED
        } else if is_in(&self.finds) {
            AS_FOUND
        } else {
            s
        }
    }
    fn exit(&mut self, _value: Option<bool>, _s: PathStates) {}
    fn opaque(&mut self) {
        self.opaque = true;
    }
}

/// ENG-736: whether `r`'s own local record `var` is only read and deleted from its `Find` to
/// `delete`, on every path. Deleting the current record leaves the cursor in place (S4, T10)
/// whatever key the loop walks, so the key need not be known. Only an own local: a global, `Rec`
/// or parameter may be changed by code that is not given it. An assignment to the record or a
/// field of it anywhere in `r` keeps the finding: assignments are no leaf of the walk.
fn only_deletes(
    cx: &Cx<'_>,
    r: &ModelRoutine,
    var: &str,
    table: &ModelTable,
    delete: &ModelRecordOperation,
) -> bool {
    let assigned = r.var_assignments.iter().any(|a| assigns_whole(a, var))
        || r.field_access_sites().any(|(fa, _)| {
            fa.access != FieldAccessKind::Read && field_key(&fa.record_variable_name) == var
        });
    let Some(tree) = r.statement_tree.as_deref() else {
        return false;
    };
    if !is_own_local(r, var) || r.names_opaque || assigned {
        return false;
    }
    let mut q = UntouchedSinceFind {
        delete: &delete.id,
        finds: HashSet::new(),
        changes: HashSet::new(),
        met: HashSet::new(),
        seen: 0,
        opaque: false,
    };
    for o in &r.record_operations {
        if field_key(&o.record_variable_name) != var {
            continue;
        }
        if matches!(o.op.as_str(), "Find" | "FindFirst" | "FindLast" | "FindSet") {
            q.finds.insert(&o.id);
        } else if !KEEPS_THE_ROW.contains(&o.op.as_str())
            || (o.op == "Delete" && !effect_writes_seen(cx, r, o, table).0.is_empty())
        {
            q.changes.insert(&o.id);
        }
    }
    q.changes.extend(
        r.call_sites
            .iter()
            .filter(|c| call_takes(cx, r, c, var))
            .map(|c| c.id.as_str()),
    );
    walk_paths(tree, TOUCHED, &mut q);
    // `!q.opaque` is a second lock: an opaque part (`asserterror`) changes the record only through
    // an assignment (`assigned` refuses it) or an operation or call the walk then never meets
    // (`met` refuses it), and a `Find` it hides leaves the walk "touched". So no AL pins it alone
    // (review r2, Opus).
    !q.opaque && q.seen == AS_FOUND && q.met.len() == q.changes.len()
}

/// The fields the loop body (`scope`) changes on `var`, as (field id, name as written): its
/// assignments (direct or through the implicit record), each `Validate`'s field, and the writes
/// of the triggers and subscribers its `Validate`/`Modify`/`ModifyAll` run. `Err` when the engine
/// cannot see them all. When that is only because code on the table is not seen, the fields it did
/// read, and why there may be more (ENG-871).
fn changed_fields(
    cx: &Cx<'_>,
    r: &ModelRoutine,
    var: &str,
    table: &ModelTable,
    scope: &PAnchor,
) -> Result<(FieldNames, Option<&'static str>), &'static str> {
    if r.names_opaque {
        return Err("the routine uses `with`");
    }
    // A call taking the record or a field of it (`Evaluate(R.F, ..)`, `Clear(R)`) is ruled out
    // already: `watched_set` reads the key as not known for any such call in the routine.
    if r.var_assignments
        .iter()
        .any(|a| assigns_whole(a, var) && within(&a.source_anchor, scope))
    {
        return Err("the record is assigned as a whole");
    }
    let mut unseen = None;
    let mut out = FieldNames::new();
    let mut push = |id: String, name: &str| {
        if !out.iter().any(|(i, _)| *i == id) {
            out.push((id, name.to_string()));
        }
    };
    for (fa, _) in r.field_access_sites() {
        if matches!(
            fa.access,
            FieldAccessKind::Write | FieldAccessKind::ReadWrite
        ) && field_key(&fa.record_variable_name) == var
            && within(&fa.source_anchor, scope)
        {
            let id = field_id(table, &fa.field_name).ok_or("a field it writes does not resolve")?;
            push(id, &fa.field_name);
        }
    }
    for o in r
        .record_operations
        .iter()
        .filter(|o| field_key(&o.record_variable_name) == var && within(&o.source_anchor, scope))
    {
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
            let (writes, why) = effect_writes(cx, r, o, table)?;
            unseen = unseen.or(why);
            for id in writes {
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
    Ok((out, unseen))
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
    // advancing the same record is an extra advance. A `for` header is not in its loop (ENG-1078).
    if let Some(o) = r.record_operations.iter().find(|o| {
        field_key(&o.record_variable_name) == var
            && o.loop_stack.contains(&lp.id)
            && (REPOSITIONING_OPS.contains(&o.op.as_str())
                || (o.op == "Next" && !is_own_advance(lp, o)))
    }) {
        return Some(Risk::Repositions(o.op.clone()));
    }
    // `until (R.Next() = 0) or (R.Next() = 0)`: the second one is an extra advance too.
    let steps: HashSet<&str> = r
        .record_operations
        .iter()
        .filter(|o| {
            o.op == "Next"
                && field_key(&o.record_variable_name) == var
                && within(&o.source_anchor, scope)
        })
        .map(|o| o.id.as_str())
        .collect();
    // Review r2 (sol): a `Next` in an arm of a ternary may not run (`F ? R.Next() : R.Next()` is
    // one step), so all of them count as one: two in separate ternaries are missed, never false.
    let mut in_arm = Vec::new();
    if let Some(tree) = r.statement_tree.as_deref() {
        arm_leaves(tree, &steps, false, &mut in_arm);
    }
    let in_arm: HashSet<&str> = in_arm.into_iter().collect();
    let counted = steps.len() - in_arm.len() + usize::from(!in_arm.is_empty());
    if counted > 1 {
        return Some(Risk::Repositions("Next".into()));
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
        let watched = match watched_set(cx, r, var, table, scope) {
            Ok(w) => w,
            Err(why) => return Some(Risk::KeyUnknown(why)),
        };
        if watched.contains(&id) {
            return Some(Risk::KeyField(f.into()));
        }
        // What the triggers and subscribers it runs write on every row, and the system fields:
        // a filter field (review r1, Opus P2-2) or a key field.
        let (mut writes, unseen) = match effect_writes(cx, r, op, table) {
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
            .map(|id| Risk::KeyField(name(id)))
            .or(unseen.map(Risk::CodeUnseen));
    }
    // `Modify` / `Validate` / `Delete`.
    if op.op == "Delete" && only_deletes(cx, r, var, table, op) {
        return None;
    }
    let watched = match watched_set(cx, r, var, table, scope) {
        Ok(w) => w,
        Err(why) if writes_primary_key(r, var, table, &pk, scope, op) => {
            return Some(Risk::PrimaryKeyOrderUnknown(why));
        }
        Err(why) => return Some(Risk::KeyUnknown(why)),
    };
    let (mut changed, unseen) = match changed_fields(cx, r, var, table, scope) {
        Ok(c) => c,
        Err(why) => return Some(Risk::WritesUnknown(why)),
    };
    changed.extend(changed_before(r, var, table, scope));
    // ENG-736: `OnDelete` and the delete subscribers run on the record too (eng736/probe D1, D4,
    // D5). What they do beyond the writes seen is counted (`deleteCodeUnread`), not fired.
    if op.op == "Delete" {
        for id in effect_writes_seen(cx, r, op, table).0 {
            let name = table.field_name(&id).unwrap_or(&id).to_string();
            changed.push((id, name));
        }
    }
    if op.op == "Modify"
        && let Some((_, name)) = changed.iter().find(|(id, _)| pk.contains(id))
    {
        return Some(Risk::PrimaryKey(name.clone()));
    }
    changed
        .iter()
        .find(|(id, _)| watched.contains(id))
        .map(|(_, name)| Risk::KeyField(name.clone()))
        .or(unseen.map(Risk::CodeUnseen))
}

/// Whether `r` itself writes a primary-key field of `var` inside `scope`, by assignment or
/// `Validate`; for a judged `Validate`, whether that one does. A write of the whole record
/// (`R := Saved`, `TransferFields`) does not count: in the code read, it put the row's own copy back.
fn writes_primary_key(
    r: &ModelRoutine,
    var: &str,
    table: &ModelTable,
    pk: &BTreeSet<String>,
    scope: &PAnchor,
    op: &ModelRecordOperation,
) -> bool {
    let in_pk = |name: &str| field_id(table, name).is_some_and(|id| pk.contains(&id));
    let validates = |o: &ModelRecordOperation| {
        o.op == "Validate"
            && field_key(&o.record_variable_name) == var
            && within(&o.source_anchor, scope)
            && o.field_arguments
                .as_ref()
                .and_then(|a| a.first())
                .is_some_and(|f| in_pk(f))
    };
    if op.op == "Validate" {
        return validates(op);
    }
    r.record_operations.iter().any(validates)
        || r.field_access_sites().any(|(fa, _)| {
            fa.access != FieldAccessKind::Read
                && field_key(&fa.record_variable_name) == var
                && within(&fa.source_anchor, scope)
                && in_pk(&fa.field_name)
        })
}

/// Whether `c` is `var.Ascending(..)`.
fn is_ascending(c: &PCallSite, var: &str) -> bool {
    matches!(&c.callee, PCallee::Member { receiver, method }
        if field_key(receiver) == var && method.eq_fold_identifier("Ascending"))
}

/// Whether the loop `lp` walks `var`'s key upwards; `None` when the engine cannot tell.
fn walks_up(cx: &Cx<'_>, r: &ModelRoutine, var: &str, lp: &PLoop) -> Option<bool> {
    let steps: Vec<Option<i32>> = r
        .record_operations
        .iter()
        .filter(|o| {
            o.op == "Next"
                && field_key(&o.record_variable_name) == var
                && within(&o.source_anchor, &lp.source_anchor)
        })
        .map(
            |o| match o.field_arguments.as_ref().and_then(|a| a.first()) {
                None => Some(1),
                Some(n) => n.trim().parse().ok(),
            },
        )
        .collect();
    // Code the record's own writes run is given it, and may turn it round (review r2, sol P1-3).
    let turned = || {
        r.record_operations.iter().any(|o| {
            field_key(&o.record_variable_name) == var
                && write_effects(cx, r, o).is_none_or(|edges| !edges.is_empty())
        })
    };
    // `Next(2)` walks the record's order as `Next()` does, `Next(-1)` the other way.
    match steps[..] {
        [Some(n)] if n < 0 && !turned() => Some(!order_is_up(cx, r, var, lp)?),
        _ if steps.iter().all(|n| n.is_some_and(|n| n > 0)) => order_is_up(cx, r, var, lp),
        _ => None,
    }
}

/// Whether `var`'s order in the loop `lp` is ascending; `None` when the engine cannot tell.
fn order_is_up(cx: &Cx<'_>, r: &ModelRoutine, var: &str, lp: &PLoop) -> Option<bool> {
    let start = |a: &PAnchor| (a.start_line, a.start_column);
    let on_var = |o: &&ModelRecordOperation| field_key(&o.record_variable_name) == var;
    let at = start(&lp.source_anchor);
    let set: Vec<&PCallSite> = r
        .call_sites
        .iter()
        .filter(|c| is_ascending(c, var) && !c.argument_texts.is_empty())
        .collect();
    // ENG-804: a fresh local walks up; another record keeps the caller's direction until the routine
    // sets one, and only while no call can reach it. `SetCurrentKey` keeps the direction (eng804/probe
    // P2, BC 28.4); `Reset` restores ascending (P1).
    let own = is_own_local(r, var);
    let kept = |p| own || !reached_since(cx, r, var, p, &lp.source_anchor, false);
    let reset = r
        .record_operations
        .iter()
        .filter(on_var)
        .filter(|o| o.op == "Reset")
        .map(|o| start(&o.source_anchor))
        .filter(|&p| {
            p < at
                && r.statement_tree
                    .as_deref()
                    .is_some_and(|t| !may_be_skipped(t, p, at))
        })
        .max();
    if let Some(p) = reset
        && set.iter().all(|c| start(&c.source_anchor) < p)
    {
        return kept(p).then_some(true);
    }
    let [c] = set[..] else {
        return (set.is_empty() && own).then_some(true);
    };
    let p = start(&c.source_anchor);
    let lost = r
        .record_operations
        .iter()
        .filter(on_var)
        .any(|o| matches!(o.op.as_str(), "Reset" | "Copy") && start(&o.source_anchor) > p);
    let tree = r.statement_tree.as_deref()?;
    if p >= at || lost || in_an_arm(tree, &c.id) || may_be_skipped(tree, p, at) || !kept(p) {
        return None;
    }
    match c.argument_texts[0].trim() {
        t if t.eq_fold_identifier("true") => Some(true),
        t if t.eq_fold_identifier("false") => Some(false),
        _ => None,
    }
}

/// What an operation, a call or an assignment makes of the path states before it.
type Event = fn(PathStates) -> PathStates;

/// The question which states reach the operation `at`.
#[derive(Default)]
struct Timeline<'a> {
    at: &'a str,
    /// By operation or call site id.
    sites: HashMap<&'a str, Event>,
    /// By the start of the assignment statement.
    assigns: HashMap<(u32, u32), Event>,
    seen: PathStates,
}

impl PathQuestion for Timeline<'_> {
    fn leaf(&mut self, leaf: &PCFNNode, mut s: PathStates) -> PathStates {
        let ids = [leaf.operation_id.as_deref(), leaf.callsite_id.as_deref()];
        if ids.contains(&Some(self.at)) {
            self.seen |= s;
        }
        for event in ids.iter().flatten().filter_map(|id| self.sites.get(id)) {
            s = event(s);
        }
        s
    }
    fn assign(&mut self, statement: &PCFNNode, s: PathStates) -> PathStates {
        statement
            .source_range
            .and_then(|(line, column, ..)| self.assigns.get(&(line, column)))
            .map_or(s, |event| event(s))
    }
    fn exit(&mut self, _value: Option<bool>, _s: PathStates) {}
    fn opaque(&mut self) {}
}

/// Whether `var` is filtered to one value of field `id` (`SetRange(F, Value)`) on every path to
/// the operation `at`.
fn filtered_to_one(r: &ModelRoutine, var: &str, table: &ModelTable, id: &str, at: &str) -> bool {
    const OPEN: PathStates = 1;
    const ONE: PathStates = 2;
    let Some(tree) = r.statement_tree.as_deref() else {
        return false;
    };
    let mut q = Timeline {
        at,
        ..Default::default()
    };
    for o in &r.record_operations {
        if field_key(&o.record_variable_name) != var {
            continue;
        }
        let event: Event = match o.op.as_str() {
            "Reset" | "Copy" => |_| OPEN,
            "SetRange" | "SetFilter" => {
                let args = o.field_arguments.as_deref().unwrap_or_default();
                match args.first().and_then(|a| field_id(table, a)) {
                    Some(f) if f != id => continue,
                    Some(_) if o.op == "SetRange" && args.len() == 2 => |_| ONE,
                    _ => |_| OPEN,
                }
            }
            _ => continue,
        };
        q.sites.insert(&o.id, event);
    }
    for a in r.var_assignments.iter().filter(|a| assigns_whole(a, var)) {
        let a = &a.source_anchor;
        q.assigns.insert((a.start_line, a.start_column), |_| OPEN);
    }
    walk_paths(tree, OPEN, &mut q);
    q.seen == ONE
}

/// ENG-727: whether `op`, a `Modify` or `Rename` on another variable of the table the loop `lp`
/// walks with `step`, moves the row the loop stands on in that walk. `Next()` continues from the
/// loop record's own values (measured on BC 28.4, bc-batch-next G1, G5, G6, G13: 1501 iterations
/// over 300 rows, stopped only by the probe's limit), so a row moved ahead is met again. Reported
/// when the variable was given the loop's record in the loop (`R2.Get(R."No.")`, `R2 := R`) and
/// then a field of the walked key changed, or it is renamed. Quiet when the row moves behind
/// (`R2.F -= 1` in an ascending walk, `+=` in a descending one: G3, G12), or when the loop filters
/// that field to one value (G11): the row leaves the filter, or keeps its place. Temporary records
/// are left to ENG-804: two temporary variables share rows only after `Copy(.., true)`.
fn moved_by_other(
    cx: &Cx<'_>,
    r: &ModelRoutine,
    op: &ModelRecordOperation,
    step: &ModelRecordOperation,
    lp: &PLoop,
) -> Option<Risk> {
    const ELSEWHERE: PathStates = 1;
    const ON_ROW: PathStates = 2;
    const MOVED: PathStates = 4;
    let renames = op.op == "Rename";
    if !(renames || op.op == "Modify") || op.table_id.is_none() || op.table_id != step.table_id {
        return None;
    }
    let table = *cx.tables.get(op.table_id.as_deref()?)?;
    let tree = r.statement_tree.as_deref()?;
    let other = field_key(&op.record_variable_name);
    let driver = field_key(&step.record_variable_name);
    // Review r1 (sol): after `ChangeCompany` the same key may name another company's row. A
    // receiver may be in parentheses (`(R2).ChangeCompany(..)`, review r2, sol).
    let bare = |s: &str| field_key(s.trim().trim_start_matches('(').trim_end_matches(')'));
    let switches = |v: &str| {
        r.record_operations
            .iter()
            .any(|o| o.op.eq_fold_identifier("ChangeCompany") && bare(&o.record_variable_name) == v)
            || r.call_sites.iter().any(|c| {
                matches!(&c.callee, PCallee::Member { receiver, method }
                    if bare(receiver) == v && method.eq_fold_identifier("ChangeCompany"))
            })
    };
    if switches(&other) || switches(&driver) {
        return None;
    }
    let pk: Vec<String> = own_primary_key(table)?
        .resolved()?
        .into_iter()
        .map(str::to_string)
        .collect();
    let start = |a: &PAnchor| (a.start_line, a.start_column);

    let mut q = Timeline {
        at: &op.id,
        ..Default::default()
    };
    // Fields changed on the other variable: (id, name, whether it goes up, where).
    enum At<'a> {
        Site(&'a str),
        Assign((u32, u32)),
    }
    let mut changes: Vec<(String, &str, Option<bool>, At<'_>)> = Vec::new();
    for o in &r.record_operations {
        let var = field_key(&o.record_variable_name);
        let args = o.field_arguments.as_deref().unwrap_or_default();
        let event: Event = if var == driver {
            // The loop moves on: the other variable stays behind.
            match o.op.as_str() {
                "Next" | "Get" | "GetBySystemId" | "Find" | "FindFirst" | "FindLast"
                | "FindSet" | "Copy" | "Init" | "TransferFields" | "Rename" => |_| ELSEWHERE,
                _ => continue,
            }
        } else if var == other {
            match o.op.as_str() {
                // Before the loop too: it then holds the loop's first row, and the walk drops it
                // where the loop's own record moves on.
                "Get"
                    if args.len() == pk.len()
                        && args.iter().zip(&pk).all(|(a, id)| {
                            names_var(a, &driver) && field_id(table, a).as_ref() == Some(id)
                        }) =>
                {
                    |_| ON_ROW
                }
                "Modify" => |s| {
                    if s & MOVED == 0 {
                        s
                    } else {
                        (s & !MOVED) | ON_ROW
                    }
                },
                "Validate" => {
                    if let Some(id) = args.first().and_then(|a| field_id(table, a)) {
                        changes.push((id, args[0].as_str(), None, At::Site(&o.id)));
                    }
                    continue;
                }
                "Get" | "GetBySystemId" | "Find" | "FindFirst" | "FindLast" | "FindSet"
                // `Init` keeps the primary key, so the variable stays on the row (review r1, sol).
                | "Next" | "Copy" | "TransferFields" | "Rename" | "Delete" | "DeleteAll" => {
                    |_| ELSEWHERE
                }
                // It resets the other fields, so a change before it is gone (review r2, sol).
                "Init" => |s| {
                    let on_row = if s & MOVED == 0 { s & ON_ROW } else { ON_ROW };
                    (s & ELSEWHERE) | on_row
                },
                _ => continue,
            }
        } else {
            continue;
        };
        q.sites.insert(&o.id, event);
    }
    for c in &r.call_sites {
        if matches!(&c.callee, PCallee::Bare { name } if name.eq_fold_identifier("Clear"))
            && c.argument_texts.iter().any(|a| field_key(a) == other)
        {
            q.sites.insert(&c.id, |_| ELSEWHERE);
        }
    }
    for a in &r.var_assignments {
        let copies = assigns_whole(a, &other)
            && a.rhs_identifier
                .as_deref()
                .is_some_and(|x| field_key(x) == driver);
        if copies {
            q.assigns.insert(start(&a.source_anchor), |_| ON_ROW);
        } else if assigns_whole(a, &other) || assigns_whole(a, &driver) {
            q.assigns.insert(start(&a.source_anchor), |_| ELSEWHERE);
        }
    }
    for (fa, _) in r.field_access_sites() {
        if fa.access != FieldAccessKind::Read
            && field_key(&fa.record_variable_name) == other
            && let Some(id) = field_id(table, &fa.field_name)
        {
            let at = At::Assign(start(&fa.source_anchor));
            changes.push((id, fa.field_name.as_str(), fa.raises, at));
        }
    }
    // A `Rename` moves the row in the primary key, which every key ends with (G6: as bad as a
    // `Modify`; behind, T8, is safe, but its new key is an expression the engine does not order).
    // Also the guard that the loop's filters are all in view (a local, not passed to a call: a
    // table procedure may filter it). A loop that filters a primary-key field to one value is
    // quiet: the renamed record may leave the filter (G11). A rename that keeps the filtered
    // fields and moves the others ahead is missed (ENG-822).
    let watched = watched_set(cx, r, &driver, table, &lp.source_anchor).ok()?;
    if renames {
        if pk
            .iter()
            .any(|id| filtered_to_one(r, &driver, table, id, &op.id))
        {
            return None;
        }
        walk_paths(tree, ELSEWHERE, &mut q);
        return (q.seen & !ELSEWHERE != 0).then(|| Risk::MovedByOther {
            driver: step.record_variable_name.clone(),
            field: String::new(),
        });
    }
    let up = walks_up(cx, r, &driver, lp);
    // A change of a walked key field that goes behind leaves the `Modify` unjudged (G3, G12): the
    // row moves behind, that change undoes another (`+= 1000; -= 2000`, review r1, sol), or an
    // earlier key field decides the order (`key(A, B)`: `A -= 1; B := ..`, review r2). Missed
    // rather than false.
    if changes.iter().any(|(id, _, raises, _)| {
        watched.contains(id) && raises.is_some_and(|raises| up == Some(!raises))
    }) {
        return None;
    }
    changes.retain(|(id, _, _, at)| {
        if pk.contains(id) {
            // Another row, or one that does not exist.
            match at {
                At::Site(s) => q.sites.insert(*s, |_| ELSEWHERE),
                At::Assign(p) => q.assigns.insert(*p, |_| ELSEWHERE),
            };
            return false;
        }
        watched.contains(id) && !filtered_to_one(r, &driver, table, id, &op.id)
    });
    let moves: Event = |s| {
        let on_row = if s & !ELSEWHERE == 0 { 0 } else { MOVED };
        (s & ELSEWHERE) | on_row
    };
    // One walk per change, so the finding names a field that reaches the `Modify`. A change whose
    // side the direction decides comes last: it says less (review r1, Opus P2-1).
    changes.sort_by_key(|(_, _, raises, _)| up.is_none() && raises.is_some());
    changes.iter().find_map(|(_, name, raises, at)| {
        let mut q = Timeline {
            at: q.at,
            sites: q.sites.clone(),
            assigns: q.assigns.clone(),
            ..Default::default()
        };
        match at {
            At::Site(s) => q.sites.insert(*s, moves),
            At::Assign(p) => q.assigns.insert(*p, moves),
        };
        walk_paths(tree, ELSEWHERE, &mut q);
        (q.seen & MOVED != 0).then(|| {
            let driver = step.record_variable_name.clone();
            let field = name.to_string();
            if up.is_none() && raises.is_some() {
                Risk::DirectionUnknown { driver, field }
            } else {
                Risk::MovedByOther { driver, field }
            }
        })
    })
}

/// Every risk that has no opt-in id ([`Risk::detector`]).
pub fn detect_d10(
    resolved: &Model,
    ctx: &DetectorContext,
) -> Result<DetectorOutput, DetectorError> {
    detect(resolved, ctx, DETECTOR)
}

/// ENG-833: only the risks of the loop's unknown order.
pub fn detect_d10_key_unknown(
    resolved: &Model,
    ctx: &DetectorContext,
) -> Result<DetectorOutput, DetectorError> {
    detect(resolved, ctx, KEY_UNKNOWN)
}

/// ENG-871: only [`Risk::CodeUnseen`]'s.
pub fn detect_d10_writes_unseen(
    resolved: &Model,
    ctx: &DetectorContext,
) -> Result<DetectorOutput, DetectorError> {
    detect(resolved, ctx, WRITES_UNSEEN)
}

/// ENG-994: only [`Risk::WritesUnknown`]'s.
pub fn detect_d10_writes_unknown(
    resolved: &Model,
    ctx: &DetectorContext,
) -> Result<DetectorOutput, DetectorError> {
    detect(resolved, ctx, WRITES_UNKNOWN)
}

/// ENG-871: the run's line on what the default id left to the opt-in ones.
pub(crate) fn not_reported_line(left_out: &[NotReported]) -> String {
    let n = left_out.len();
    let s = if n == 1 { "" } else { "s" };
    let why: Vec<String> = [
        (
            KEY_UNKNOWN,
            "which key the loop walks, or in which direction",
        ),
        (
            WRITES_UNSEEN,
            "all code that runs on the record's table, mostly another app's",
        ),
        (WRITES_UNKNOWN, "which fields change"),
    ]
    .into_iter()
    .filter_map(|(id, unseen)| {
        let n = left_out.iter().filter(|r| r.opt_in == Some(id)).count();
        (n > 0).then(|| {
            format!("{n} where the engine cannot see {unseen} (--detector {id} lists them)")
        })
    })
    .collect();
    format!(
        "{DETECTOR}: {n} write{s} to the row a loop stands on not reported, where rows may be \
         skipped or visited again: {}.",
        why.join("; ")
    )
}

/// All four ids judge the same writes; each reports its own and counts the others' as skips.
fn detect(
    resolved: &Model,
    ctx: &DetectorContext,
    detector: &'static str,
) -> Result<DetectorOutput, DetectorError> {
    let mut skipped_other_id = 0u64;
    let mut skipped_writes_unseen = 0u64;
    let mut skipped_writes_unknown = 0u64;
    let mut not_reported: Vec<NotReported> = Vec::new();
    let ws = &resolved.workspace;
    let fp_index = &ctx.fingerprint_index;
    let mut findings: Vec<Finding> = Vec::new();
    let mut candidates_considered = 0usize;
    let mut skipped_parse_incomplete = 0u64;
    let mut skipped_temp_record = 0u64;
    let mut skipped_measured_safe = 0u64;
    // ENG-736: quiet deletes whose own code (triggers, subscribers) the engine cannot read in full.
    let mut skipped_delete_code_unread = 0u64;
    let cx = Cx {
        tables: table_by_id_preferring_real(&ws.tables),
        routines: ws.routines.iter().map(|r| (r.id.as_str(), r)).collect(),
        effects: {
            // ENG-835: kept callers only; `effect_writes_seen` says when a routine is not kept.
            let mut m: HashMap<(&str, &str), Vec<&CallEdge>> = HashMap::new();
            for e in resolved.calls.kept_edges() {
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
            // A site with no kept edge (a dependency routine's in a cut model too) may change its
            // arguments (`argument_may_change`).
            let mut m: HashMap<&str, Vec<&CallEdge>> = HashMap::new();
            for e in resolved.calls.kept_edges() {
                m.entry(e.callsite_id.as_str()).or_default().push(e);
            }
            m
        },
        model: resolved,
        workspace_unseen: workspace_unseen(resolved),
        single_instance: ws
            .objects
            .iter()
            .filter(|o| o.single_instance == Some(true))
            .map(|o| o.id.as_str())
            .collect(),
        subscribers: {
            let graph = &resolved.events.graph;
            let publisher: HashMap<&str, &str> = graph
                .events
                .iter()
                .filter_map(|e| Some((e.id.as_str(), e.publisher_routine_id.as_deref()?)))
                .collect();
            let mut m: HashMap<&str, Vec<&str>> = HashMap::new();
            for e in &graph.edges {
                if let Some(p) = publisher.get(e.event_id.as_str()) {
                    m.entry(p).or_default().push(&e.subscriber_routine_id);
                }
            }
            m
        },
        unreadable_subscriber: resolved
            .events
            .graph
            .edges
            .iter()
            .any(|e| crate::program::model::events::unreadable_gap(e).is_some()),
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
        let mut loop_driver: HashMap<&str, &ModelRecordOperation> = HashMap::new();
        let mut owned: HashSet<&str> = HashSet::new();
        for op in &routine.record_operations {
            if op.op != "Next" {
                continue;
            }
            let Some(loop_id) = op.loop_stack.last() else {
                continue;
            };
            // Review r1 (sol): the loop's own advance wins over another `Next` in its body
            // (`S.Next(); .. until R.Next() = 0` is driven by R); of two own advances the first
            // (`until (R.Next() = 0) or (S.Next() = 0)`, review r2), as before ENG-727.
            let own = routine
                .loops
                .iter()
                .find(|l| &l.id == loop_id)
                .is_some_and(|l| is_own_advance(l, op));
            if own {
                if owned.insert(loop_id) {
                    loop_driver.insert(loop_id, op);
                }
            } else {
                loop_driver.entry(loop_id).or_insert(op);
            }
        }
        // G-13: skip Known(true) TEMPORARY records — no SQL cursor to corrupt when the iterating
        // record is in-memory (same gate as d33). BC misses rows on it the same way: see the header.
        // G-19: a ParameterDependent record (keyword-less by-var param) whose `(routine, param)`
        // is CLOSED-WORLD PROVEN temp — a `local` routine all of whose resolved callers pass a
        // Known(true) temp — is treated exactly like Known(true). Any unproven PD keeps firing.
        let is_temp = |o: &ModelRecordOperation| {
            super::is_known_temp(o, routine)
                || crate::engine::l5::closed_world_temp::pd_state_proven_temp(
                    o.temp_state.get(routine),
                    &routine.id,
                    &ctx.closed_world_temp_params,
                )
        };

        for op in &routine.record_operations {
            if !MUTATING_OPS.contains(&op.op.as_str()) {
                continue;
            }
            let var = field_key(&op.record_variable_name);
            let loop_of = |id: &str| routine.loops.iter().find(|l| l.id == id);
            let on_own = op
                .loop_stack
                .last()
                .filter(|id| {
                    loop_driver
                        .get(id.as_str())
                        .is_some_and(|step| field_key(&step.record_variable_name) == var)
                })
                .map(|id| loop_of(id));
            let (risk, loop_node, driver) = if let Some(loop_node) = on_own {
                if is_temp(op) {
                    skipped_temp_record += 1;
                    continue;
                }
                // ENG-720: only a write that moves the record in the loop's order (measured).
                let risk = match loop_node {
                    Some(l) => risk_of(&cx, routine, op, &var, &l.source_anchor, l),
                    None => Some(Risk::WritesUnknown("the loop is not known")),
                };
                (risk, loop_node, &op.record_variable_name)
            } else {
                // ENG-727: or a write through another variable on the row a loop stands on.
                let moved = op.loop_stack.iter().rev().find_map(|id| {
                    let step = *loop_driver.get(id.as_str())?;
                    let l = loop_of(id)?;
                    if field_key(&step.record_variable_name) == var || is_temp(op) || is_temp(step)
                    {
                        return None;
                    }
                    let risk = moved_by_other(&cx, routine, op, step, l)?;
                    Some((Some(risk), Some(l), &step.record_variable_name))
                });
                let Some(moved) = moved else { continue };
                moved
            };
            let Some(risk) = risk else {
                let unread = op.op == "Delete"
                    && op
                        .table_id
                        .as_deref()
                        .and_then(|t| cx.tables.get(t))
                        .is_some_and(|t| {
                            let (_, unseen, unread) = effect_writes_seen(&cx, routine, op, t);
                            unseen.or(unread).is_some()
                        });
                if unread {
                    skipped_delete_code_unread += 1;
                } else {
                    skipped_measured_safe += 1;
                }
                continue;
            };
            let id = risk.detector();
            if id != detector {
                match id {
                    WRITES_UNSEEN => skipped_writes_unseen += 1,
                    WRITES_UNKNOWN => skipped_writes_unknown += 1,
                    _ => skipped_other_id += 1,
                }
                if detector == DETECTOR {
                    not_reported.push(NotReported {
                        routine_id: routine.id.clone(),
                        opt_in: Some(id),
                        by_callers: None,
                    });
                }
                continue;
            }

            let mut path: Vec<EvidenceStep> = Vec::new();
            if let Some(l) = loop_node {
                path.push(EvidenceStep {
                    routine_id: routine.id.clone(),
                    operation_id: None,
                    callsite_id: None,
                    loop_id: Some(l.id.clone()),
                    source_anchor: anchor_of(&l.source_anchor, routine),
                    note: format!("{} loop iterating {driver}", l.loop_type),
                });
            }
            let on = if matches!(
                risk,
                Risk::MovedByOther { .. } | Risk::DirectionUnknown { .. }
            ) {
                format!("{}, on the row {driver} stands on", op.record_variable_name)
            } else {
                format!("iterating record {}", op.record_variable_name)
            };
            path.push(EvidenceStep {
                routine_id: routine.id.clone(),
                operation_id: Some(op.id.clone()),
                callsite_id: None,
                loop_id: None,
                source_anchor: anchor_of(&op.source_anchor, routine),
                note: format!("{} on {on}", op.op),
            });

            let id = format!("d10/{}/{}", routine.id, op.id);
            let root_cause_key = id.clone();

            let affected_objects = vec![routine.object_id.clone()];
            let affected_tables: Vec<String> = match &op.table_id {
                Some(t) => vec![t.clone()],
                None => Vec::new(),
            };

            let confidence: FindingConfidence = to_confidence(&[], "likely");

            let table = op.table_id.as_deref().and_then(|t| cx.tables.get(t));
            let one_key = table.zip(loop_node).is_some_and(|(t, l)| {
                walked_keys(routine, &field_key(driver), t, &l.source_anchor)
                    .is_ok_and(|keys| keys.len() == 1)
            });
            let mut root_cause =
                risk.root_cause(&routine.name, &op.op, &op.record_variable_name, one_key);
            // ENG-871: what the finding names is not all that may change.
            if risk.names_a_write()
                && let Some(t) = table
                && let Some(why) = effects_unseen(&cx, t)
            {
                root_cause.push_str(&format!(" More fields may change: {why}."));
            }

            let mut finding = Finding {
                id,
                root_cause_key,
                detector: detector.to_string(),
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
    let mut stats = DetectorStats::new(detector, candidates_considered, emitted);
    let other_id = match detector {
        KEY_UNKNOWN => "keyKnown",
        WRITES_UNSEEN | WRITES_UNKNOWN => "otherD10Id",
        _ => "keyUnknownOptIn",
    };
    stats.add_skip(other_id, skipped_other_id);
    stats.add_skip("writesUnseenOptIn", skipped_writes_unseen);
    stats.add_skip("writesUnknownOptIn", skipped_writes_unknown);
    stats.add_skip("parseIncomplete", skipped_parse_incomplete);
    stats.add_skip("tempRecord", skipped_temp_record);
    stats.add_skip("measuredSafe", skipped_measured_safe);
    stats.add_skip("deleteCodeUnread", skipped_delete_code_unread);
    stats.not_reported = not_reported;
    Ok(DetectorOutput {
        findings,
        stats,
        diagnostics: vec![],
        d1_cohort_index: None,
    })
}
