//! **Semantic effect keys** (agent-tasks design §10.3, astra a11): what one
//! routine does, keyed by WHAT, never by where. A display anchor
//! (`file:line`) is not an identity: a comment inserted above an unchanged
//! `Commit()` moves every line below it, and a delta keyed by position would
//! print a removal and an addition. So each side of a before/after answer
//! keeps, per routine:
//!
//! - **own sites**, a MULTISET by key: every site in the routine's own body,
//!   from the engine's direct capability facts (`direct_facts_for_routine`:
//!   the sites the cone starts from, unreachable sites already dropped) and
//!   its resolved calls. Keys:
//!
//!   | key | from |
//!   |---|---|
//!   | `write|<table>|<Op>|<class>` | an `Insert`/`Modify`/`ModifyAll`/`Delete`/`DeleteAll`/`Rename`; class `physical`, `temporary`, `caller-dependent` or `unknown` |
//!   | `commit` | a `Commit()` |
//!   | `error|<op>|<message>` | an `Error(...)` (message: `label:<name>`, `text:<hash>`, `expr:<hash>`), an implicit error |
//!   | `ui|<op>` | `Message`, `Confirm`, a page or report run, a dialog, `Hyperlink` |
//!   | `http|<method>`, `file|<op>`, `background|<target>` | the I/O families |
//!   | `run|<kind>|<target>` | `Codeunit.Run`, `Page.RunModal`, … |
//!   | `other|<resource kind>|<op>` | telemetry, isolated storage |
//!   | `callee|<stable id>` | a resolved call to a routine |
//!   | `event|<stable id>` | a call that raises an event (its publisher) |
//!
//!   Each site keeps its anchor (display only) and its normalized operation
//!   identity (operation, receiver, argument shape), which pairs sites of one
//!   key across the two sides in source order (§10.3, last bullet).
//! - **the cone's keys**, a SET: every effect the routine's digest entry
//!   reaches, own or beyond calls and dependency entry points
//!   (`<TYPE>|<resource>`), literal-dead rows left out; what only a configured
//!   workflow runs is `<TYPE>|<resource>|configured` (ENG-762).
//! - **its coverage**: the digest entry's status and reasons, the gaps on its
//!   cone, the depth-bounded site searches, the literal-dead rows, and the own
//!   write keys whose class is uncertain. A key only the base side has is
//!   "no longer observed", not "removed", when the new side is incomplete
//!   (§10.4, [`super::delta`]).

use al_syntax::IdentifierFoldExt;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

use crate::engine::l4::capability_cone::{
    CapabilityExtra, direct_facts_for_routine, is_error_marker,
};
use crate::engine::l5::digest_cli::{DigestEntryFull, SITES_PARTIAL};
use crate::engine::l5::routine_rollup::{ONLY_CONFIGURED, RollupCx, RollupTotals};
use crate::program::body::features::PCallee;
use crate::program::model::calls::{CallEdge, CallTarget, OpenChoice};
use crate::program::model::taxonomy::DispatchKind;
use crate::program::model::workspace::{Model, ModelRoutine, table_by_id_preferring_real};

/// The summaries' schema version (a cached base whose summaries carry
/// another is not read). 2: a routine's labels and callers carry its short
/// handle (`Name/n`), and the summary its `handle`. 3 (engine limits B2,
/// per-arm ids): a routine declared in two `#if` arms of one file gives each
/// arm its own site ids, so each arm's site carries its own line; a base
/// cached before could cite the other arm's line for it, and a delta against
/// it would report a moved site that did not move. 4 (engine limits B2, wave 2
/// final review): one id declared in two FILES numbers its rows apart too
/// (the second file's site ids move), and its rows are read as alternatives
/// (an attribute or a property one declaration lacks is a "may"). 5 (the
/// follow-up): each file's site numbers of such a routine sit in a block of
/// its own (every file's ids move once), a declaration's own attribute is
/// definite for its own body, and a dispatch reaches only the declarations
/// that subscribe. 6 (follow-up 2): a subscriber whose declarations subscribe
/// differently is one routine per declaration (new routine, stable and site
/// ids). 7 (follow-up 3): the program graph splits it too, and the model's
/// ids of a split declaration derive from the graph's (they all move once).
/// 8: an `[EventSubscriber]` the engine cannot read is a coverage gap.
/// 9: also one whose validate-event field cannot be read.
/// 10 (ENG-08): a statement that starts an XmlPort import is an implicit
/// error. The bump also covers ENG-06's open record operations and ENG-07's
/// request-page triggers, which moved summaries at 9 (a base cached by a
/// binary of the same version would show their facts as added).
/// 11 (ENG-09): a checked `Codeunit.Run` commits.
/// 12 (ENG-22): a checked `Codeunit.Run` raises its own error when a write is
/// pending at it.
/// 13 (ENG-10): a try call whose value is used raises an error when a
/// database write inside it is refused.
/// 14 (ENG-14 part 1): a `#if` slot or split shape no longer marks code dead
/// that another build runs, and an untrusted routine (a parse error, or a
/// statement the lowerer could not lower) has no unreachable sites at all, so
/// keys that drop unreachable sites may hold more facts.
/// 15 (ENG-80): only an `Error` proven to raise on every run ends a path; any
/// other bare `Error` is a call that may raise, so the code after it is live.
/// #288's per-routine trust gate is gone, so a routine with a well-formed `#if`
/// group drops its dead sites again.
/// 16 (ENG-20): a request page's own trigger has its own stable id (and a
/// report procedure of its name and parameters its own), so a base cached by a
/// binary of the same version would show those triggers as removed and added.
/// 17 (ENG-131): identifiers fold as the compiler compares them, in stable ids
/// too, so a routine whose name holds `İ`, `ẞ`, `µ`, `ς` or another of the 27
/// re-classed chars has a new stable id (and an event a new event id).
/// 18 (ENG-142): a call through a base interface reaches the implementers of
/// every interface derived from it, so a key's callee effects may grow.
/// 19 (ENG-152): implementers are found by the interface's identity, so a
/// call no longer reaches another app's same-named interface's implementers
/// and a key's callee effects may shrink.
/// 20 (ENG-246): in a routine whose declared `Rec` shadows the implicit record, a bare record operation is the
/// implicit record's, under a reserved name (`Rec (implicit)`), so its site ident moves (`insert/rec/0` to
/// `insert/rec (implicit)/0`) and its table and table events may change.
/// 21 (ENG-482): a `Truncate` raises an error on a temporary record or a table
/// with a loaded delete-event subscriber (own key `error|error-implicit|truncate-…`).
/// 22 (ENG-593): code a parse error lost makes the coverage partial (`source-lost`).
/// 23 (ENG-592): a subscriber whose event or field is written `@'…'` is bound, so its
/// publisher's effects may grow.
/// 24 (ENG-835): a cut cross-app model keeps no dependency code's calls, so a routine dependency
/// code may run says so in its callers (`dependencyNotRead`), which a base cached before lacks.
/// 25 (ENG-831, ENG-841): in an arm that may `break`, `continue` or `exit` before it
/// raises, code no run reaches is unreachable, not error-path, so its effects go.
/// 27 (ENG-865; 26 was never on master): code after a statement no run falls out of (a `case`
/// with an `else` whose every branch leaves) is unreachable, so its effects go.
/// 29 (ENG-970; 28 was never on master): a parameter or named return value is temporary by its
/// keyword only, not by a table name that holds the word, so a routine's physical effects may grow.
/// 30 (ENG-762): an effect only a configured workflow runs has a cone key of its own
/// (`<TYPE>|<resource>|configured`), no longer the code's.
/// 31 (ENG-666): a dataitem (or table element) declared in several `#if` arms is temporary only
/// when every declaration says so, so a write's class may move from temporary to unknown.
/// 32 (ENG-1026): a `var` parameter declared `temporary` is as temporary as the record its caller
/// hands over, so a routine's physical effects may grow.
/// 33 (ENG-345): a platform call the network decides raises an error
/// (`error|error-implicit`), one its value or its receiver decides may (own key
/// `error|error-implicit|call-may-raise`).
/// 34 (ENG-1091, ENG-1092, ENG-581): an event's subscriber is handed a temporary record only when
/// no raise is unread, so its physical effects may grow; and an operation whose callers all hand it
/// a temporary record no longer reaches a subscriber that exits on one, so its effects may shrink.
/// 35 (ENG-1100): a `Dictionary` call behind its own `ContainsKey` raises nothing, so such an
/// error key goes.
/// 36 (ENG-1126): a page that saves its changed row from code runs its modify triggers and writes
/// the row, so a routine's effects may grow, or its coverage gets `page-save-undecided`. It also covers
/// ENG-1134: some caught errors may be collected now, so an `ERROR_THROW||configured` key may appear or go.
/// 37 (ENG-325, ENG-313, ENG-1132, ENG-1113, ENG-977, ENG-1138): an HTTP call or file write counts
/// in any letter case, and a `DataTransfer` copy is a write to a table that is not known, so effects
/// may grow; a page's source table or a table's own fields may pick another overload, and a
/// subscriber may be bound or handed a stored record, so a routine's effects may grow or shrink.
/// 38 (ENG-1034, ENG-1176): a name that a field or query column of a file with a parse error would
/// take is undecided, so a routine's effects may grow and its coverage may become partial.
/// 39 (ENG-1177): a procedure, trigger or `#pragma implicitwith` in an `#if` that was read as in
/// every build is only in its own, so a bare call may be open and a routine's effects may grow or shrink.
/// 40 (ENG-1178): a call to a procedure that one build makes `local`, `internal` or `protected` keeps
/// its other target, so a routine's effects may grow and its coverage may become partial.
/// 41 (ENG-1186): an extension that extends another object in each build is there for each of them,
/// and its own code's coverage is partial, so a routine's effects may grow or shrink.
/// 42 (ENG-1243): an argument whose type depends on the build leaves each overload a possible
/// target, so a routine's effects may shrink and its coverage may become partial.
/// 43 (ENG-1155, ENG-1156, ENG-1227): what stands after `if R.IsTemporary or … then exit` goes for a
/// caller's own temporary record; a call that hands one to a parameter that some build takes by value
/// has no certain target, so a routine's effects may shrink and its coverage may become partial.
/// 44 (ENG-1226): a division that may be by 0 raises an error for some values, so a routine may gain
/// the key `error|error-implicit|call-may-raise`.
/// 45 (ENG-1201): an extension of a name that two objects have is surely neither's, so a routine's
/// effects may grow or shrink and its coverage may become partial.
/// 46 (ENG-848): the `Rec` of a page with `SourceTableTemporary` is temporary in a call of its table's
/// procedure too, and not known where the procedure may declare its own, so a routine's effects may
/// shrink or grow.
/// 47 (ENG-1302):`Codeunit::A.X` and the like name X only when it is surely in the
/// namespace A, so a routine's effects may grow or shrink and its coverage may become partial.
/// 48 (ENG-809): a routine has an inherited HTTP fact per method, so a call that a nearer one with
/// another method hid is read too, and a routine may gain the key `HTTP|`.
/// 49 (ENG-1315): a check on a `RecordRef`'s table compares numbers, so an effect behind one that was
/// taken for dead may stay.
/// 50 (ENG-1323): the error that a configured workflow's `Commit()` is under `CommitBehavior::Error`
/// stands beside a commit of the code, and `Ignore` alone is none, so a routine may gain or lose the
/// key `ERROR_IMPLICIT||configured`.
/// 51 (ENG-1306): as 46, for a call without `Rec.`, so a routine's effects may shrink.
/// 52 (ENG-1307): a routine whose `Rec` or `xRec` is another record in another build has partial coverage.
/// 53 (ENG-1303): an HTTP call whose method a parameter chooses goes by the value that a caller
/// passes, so a routine may lose the key `HTTP|` or an inherited HTTP fact.
/// 54 (ENG-759): a table's own `if not IsTemporary then Error(...)` makes what follows temporary; what a
/// guard's own `Error` does, with or without `Rec.`, counts as done to a stored record; and a guard in
/// one `#if` arm only is none. So a write may change its class and a routine's effects may shrink or grow.
pub const SUMMARY_SCHEMA: u32 = 54;

/// One own site of a key.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Site {
    /// `ws:<path>` of the site (display).
    pub file: String,
    /// 1-based (display).
    pub line: u32,
    /// 0-based (source order only).
    pub column: u32,
    /// The normalized operation identity: operation, receiver, argument
    /// shape. Never a position.
    pub ident: String,
}

/// What the routine's analysis could and could not see.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    /// The digest entry's coverage status (`complete`, `partial`, …).
    pub status: String,
    pub reasons: Vec<String>,
    /// Unresolved calls on the cone (every one; by where the site is).
    pub unresolved: usize,
    pub gaps_workspace: usize,
    pub gaps_dependency: usize,
    /// The effect types whose site search stopped at its depth bound.
    pub sites_partial: Vec<String>,
    /// The unresolved-call traversal stopped at its depth bound.
    pub traversal_truncated: bool,
    /// Literal analysis: rows unreachable once literal Boolean arguments are
    /// followed (left out of the keys), and the tables only they write.
    pub literal_dead_rows: usize,
    pub literal_dead_tables: usize,
    /// Own write keys whose class is not decided (`unknown`,
    /// `caller-dependent`).
    pub write_class_uncertain: Vec<String>,
    /// No body (an interface or control add-in declaration), or the digest
    /// did not compute this routine.
    pub no_body: bool,
}

impl Coverage {
    /// Whether a key this side lacks may still be there unseen.
    #[must_use]
    pub fn incomplete(&self) -> bool {
        self.status != "complete"
            || self.unresolved > 0
            || !self.sites_partial.is_empty()
            || self.traversal_truncated
            || self.no_body
    }

    /// Why [`Self::incomplete`], in words (empty when complete).
    #[must_use]
    pub fn why(&self) -> Vec<String> {
        let mut w = Vec::new();
        if self.no_body {
            w.push("no body was analyzed".to_string());
        }
        if self.unresolved > 0 {
            w.push(crate::engine::l5::routine_rollup::plural(
                self.unresolved,
                "unresolved call in its cone",
                "unresolved calls in its cone",
            ));
        }
        if !self.sites_partial.is_empty() {
            w.push(format!(
                "the site search stopped at its depth bound ({})",
                self.sites_partial.join(", ")
            ));
        }
        if self.traversal_truncated {
            w.push("the cone walk stopped at its depth bound".to_string());
        }
        if self.status != "complete" && !self.status.is_empty() && w.is_empty() {
            w.push(if self.reasons.is_empty() {
                format!("coverage {}", self.status)
            } else {
                format!("coverage {} ({})", self.status, self.reasons.join(", "))
            });
        }
        w
    }
}

/// One routine's summary on one side (see the module doc).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RootSummary {
    pub stable_id: String,
    /// `Codeunit X::Name`.
    pub display: String,
    /// Its short handle on this side ([`Names::handle`]; empty when the
    /// display is its own).
    #[serde(default)]
    pub handle: String,
    pub file: Option<String>,
    pub line: Option<u32>,
    /// Own sites by key.
    pub own: BTreeMap<String, Vec<Site>>,
    /// The cone's keys.
    pub cone: BTreeSet<String>,
    /// A display text per key (own and cone).
    pub labels: BTreeMap<String, String>,
    pub coverage: Coverage,
    /// Who calls it on this side (direct resolved calls), for a deleted
    /// routine's "still called in the base".
    pub callers: Callers,
    /// ENG-1243: the stable ids of the routines its calls run in some build only. In no `own` key.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub possible_callees: BTreeSet<String>,
}

/// Direct callers on one side.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Callers {
    pub count: usize,
    /// Callers that are page action triggers.
    pub page_actions: usize,
    /// The first ten: `{display, file, line}`.
    pub first: Vec<CallerSite>,
    /// ENG-835: dependency code may run this routine, and its calls are not read in this model
    /// (a cut cross-app model), so `count` is the workspace's callers only. Absent when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dependency_not_read: bool,
    /// ENG-1243: the calls that may run this routine or another overload of it, as the build decides.
    /// Not in `count`. Absent when 0.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub possible: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallerSite {
    pub display: String,
    pub file: String,
    pub line: u32,
}

/// The names a summary prints.
pub struct Names<'m> {
    table_name: HashMap<&'m str, &'m str>,
    /// Internal routine id → its row.
    by_id: HashMap<&'m str, &'m ModelRoutine>,
    /// Stable id → its first row.
    by_stable: HashMap<&'m str, &'m ModelRoutine>,
    /// Stable id → every row of it, in row order (engine limits B2: a
    /// routine declared in two `#if` arms is two rows, each with its own
    /// sites).
    rows_by_stable: HashMap<&'m str, Vec<&'m ModelRoutine>>,
    /// Internal routine id → the edges it emits.
    edges_from: HashMap<&'m str, Vec<&'m CallEdge>>,
    /// Internal routine id → the edges that reach it (callers).
    edges_to: HashMap<&'m str, Vec<&'m CallEdge>>,
    /// ENG-1243: internal routine id → the call sites that run it in some build only.
    sites_by_build: HashMap<&'m str, BTreeSet<&'m str>>,
    /// ENG-835: in a cut model (dependency code's calls not kept), the stable ids dependency code
    /// may run ([`crate::engine::l5::detectors::dependency_may_run_test`], any row): their
    /// callers from `edges_to` are the workspace's only. Empty in a model that keeps every call.
    dependency_callers_not_read: std::collections::HashSet<&'m str>,
    /// The short handles the rest of the output names an overload by
    /// ([`RollupCx::handle`]: `Name/n`, `Name/n[position: type]`, ` [<app>]`).
    rollup: &'m RollupCx<'m>,
}

impl<'m> Names<'m> {
    #[must_use]
    pub fn new(model: &'m Model, rollup: &'m RollupCx<'m>) -> Names<'m> {
        let ws = &model.workspace;
        let mut by_stable = HashMap::new();
        let mut rows_by_stable: HashMap<&str, Vec<&ModelRoutine>> = HashMap::new();
        for r in &ws.routines {
            by_stable.entry(r.stable_routine_id.as_str()).or_insert(r);
            rows_by_stable
                .entry(r.stable_routine_id.as_str())
                .or_default()
                .push(r);
        }
        let mut edges_from: HashMap<&str, Vec<&CallEdge>> = HashMap::new();
        let mut edges_to: HashMap<&str, Vec<&CallEdge>> = HashMap::new();
        let mut sites_by_build: HashMap<&str, BTreeSet<&str>> = HashMap::new();
        for e in model.calls.kept_edges() {
            edges_from.entry(e.from.as_str()).or_default().push(e);
            match &e.target {
                CallTarget::One(t) => edges_to.entry(t.as_str()).or_default().push(e),
                // Counted apart from the callers.
                CallTarget::OneOf {
                    ids,
                    why: OpenChoice::OverloadByBuild,
                } => {
                    for id in ids {
                        let sites = sites_by_build.entry(id.as_str()).or_default();
                        sites.insert(e.callsite_id.as_str());
                    }
                }
                // The change log compares calls that name one routine; an open one is in no routine's
                // callers.
                CallTarget::OneOf {
                    why: OpenChoice::Other,
                    ..
                }
                | CallTarget::NotKnown => {}
            }
        }
        let mut dependency_callers_not_read = std::collections::HashSet::new();
        if model.calls.is_cut() {
            let declaring = crate::program::model::declaring::DeclaringObjects::new(&ws.objects);
            let may_run = crate::engine::l5::detectors::dependency_may_run_test(ws);
            for r in &ws.routines {
                if may_run(declaring.of(r), r) {
                    dependency_callers_not_read.insert(r.stable_routine_id.as_str());
                }
            }
        }
        Names {
            // ENG-1318: an extension's row may have the number, so the id, of a table.
            table_name: table_by_id_preferring_real(&ws.tables)
                .into_iter()
                .map(|(id, t)| (id, t.name.as_str()))
                .collect(),
            by_id: ws.routines.iter().map(|r| (r.id.as_str(), r)).collect(),
            by_stable,
            rows_by_stable,
            edges_from,
            edges_to,
            sites_by_build,
            dependency_callers_not_read,
            rollup,
        }
    }

    /// Every row of a stable id, in row order (empty when none).
    #[must_use]
    pub fn rows(&self, stable_id: &str) -> &[&'m ModelRoutine] {
        self.rows_by_stable
            .get(stable_id)
            .map_or(&[], Vec::as_slice)
    }

    /// The one routine display of a routine row (V3 §2.1, no member
    /// caption).
    #[must_use]
    pub fn display(&self, r: &ModelRoutine) -> String {
        crate::engine::l5::routine_rollup::format_routine(&self.rollup.names.parts_of(r), false)
    }

    /// A routine row's short handle: empty when its display is its own, else
    /// what tells it apart (`/1`, `/2[1: Integer]`, ` [<app>]`).
    #[must_use]
    pub fn handle(&self, r: &ModelRoutine) -> String {
        self.rollup.handle(&r.stable_routine_id)
    }

    /// How a label or a caller names a routine: [`Self::display`], which
    /// prints an overloaded name's parameter types (V3 §2.1).
    #[must_use]
    pub fn named(&self, r: &ModelRoutine) -> String {
        self.display(r)
    }

    /// The row of a stable id.
    #[must_use]
    pub fn routine(&self, stable_id: &str) -> Option<&'m ModelRoutine> {
        self.by_stable.get(stable_id).copied()
    }

    fn table(&self, id: &str) -> String {
        self.table_name
            .get(id)
            .map_or_else(|| id.to_string(), |n| (*n).to_string())
    }

    /// `ws:<path>` of a source unit id.
    fn file(&self, unit: &str) -> String {
        unit.to_string()
    }
}

/// A write's class from its operation's temp state.
fn write_class(t: Option<&crate::program::body::features::PTempState>) -> &'static str {
    use crate::program::body::features::known_temp_suppresses;
    let known = t.filter(|t| t.kind == "known").and_then(|t| t.value);
    match t {
        Some(_) if known_temp_suppresses(known) => "temporary",
        Some(_) if known.is_some() => "physical",
        Some(t) if t.kind == "parameter-dependent" => "caller-dependent",
        _ => "unknown",
    }
}

/// A value source in a key (`Codeunit::"X"`, a literal, else its kind).
fn source_text(v: Option<&BodyValueSourceRef<'_>>) -> String {
    match v {
        None => "unknown".into(),
        Some(s) => s.text(),
    }
}

/// A fact's value source (the L4 type).
enum BodyValueSourceRef<'a> {
    L4(&'a crate::engine::l4::capability_cone::ValueSource),
}

impl BodyValueSourceRef<'_> {
    fn text(&self) -> String {
        use crate::engine::l4::capability_cone::ValueSource as V;
        let BodyValueSourceRef::L4(v) = self;
        match v {
            V::Literal { value } => value.to_lowercase(),
            V::Enum { enum_name, member } => format!(
                "{}::{}",
                enum_name.to_lowercase(),
                member.as_deref().unwrap_or("").to_lowercase()
            ),
            V::ConstantVar { initializer, .. } => BodyValueSourceRef::L4(initializer).text(),
            V::Parameter { index, .. } => format!("parameter {index}"),
            V::TableField { field_name, .. } => format!("field {}", field_name.to_lowercase()),
            V::Expression => "expression".into(),
            V::Unknown => "unknown".into(),
        }
    }
}

/// A short hash of `text` (message keys).
fn short_hash(text: &str) -> String {
    blake3::hash(text.as_bytes()).to_hex()[..16].to_string()
}

/// An `Error(...)`'s message key: the label's name, the static text's hash,
/// else the expression's normalized hash.
fn message_key(
    r: &ModelRoutine,
    args: &[crate::program::body::features::PExpressionInfo],
) -> String {
    let Some(first) = args.first() else {
        return "none".into();
    };
    let text = first.text.trim();
    if text.starts_with('\'') {
        return format!("text:{}", short_hash(text));
    }
    // The lookup and the key fold as the L2 names do (ENG-131, sol: `to_lowercase`
    // keyed `Error(Aẞ)` and `Error(Aß)` alike; summary schema 17 covers the move).
    let raw = text.trim_matches('"');
    let name = al_syntax::fold_identifier(raw);
    if r.variables.iter().any(|v| {
        al_syntax::eq_fold_identifier(&v.name, raw)
            && v.declared_type.to_lowercase().starts_with("label")
    }) {
        return format!("label:{name}");
    }
    let norm: String = text
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_lowercase();
    format!("expr:{}", short_hash(&norm))
}

/// The own sites of routine `rows` (its rows: one, or each `#if` arm of a
/// routine declared in two, engine limits B2) by key, with their labels. Each
/// row gives its own direct facts, and each site is read in the row that
/// holds it (the LAST holding row, class P).
fn own_keys(
    names: &Names<'_>,
    rows: &[&ModelRoutine],
    labels: &mut BTreeMap<String, String>,
) -> BTreeMap<String, Vec<Site>> {
    let mut own: BTreeMap<String, Vec<Site>> = BTreeMap::new();
    let Some(&r) = rows.last() else {
        return own;
    };
    let call_site = |id: &str| {
        rows.iter()
            .rev()
            .find_map(|r| r.call_sites.iter().find(|c| c.id == id))
    };
    let op_row = |id: &str| -> Option<&ModelRoutine> {
        rows.iter().rev().copied().find(|r| {
            r.record_operations.iter().any(|o| o.id == id)
                || r.operation_sites.iter().any(|o| o.id == id)
        })
    };
    let op_site = |id: &str| {
        let r = op_row(id)?;
        r.record_operations
            .iter()
            .find(|o| o.id == id)
            .map(|o| {
                (
                    &o.source_anchor,
                    format!(
                        "{}/{}/{}",
                        o.op.to_lowercase(),
                        o.record_variable_name.to_lowercase(),
                        o.field_arguments.as_ref().map_or(0, Vec::len)
                    ),
                )
            })
            .or_else(|| {
                r.operation_sites
                    .iter()
                    .find(|o| o.id == id)
                    .map(|o| (&o.source_anchor, o.kind.clone()))
            })
    };
    let site_of = |anchor: &crate::program::body::features::PAnchor, ident: String| Site {
        file: names.file(&anchor.source_unit_id),
        line: anchor.start_line + 1,
        column: anchor.start_column,
        ident,
    };
    let call_ident = |c: &crate::program::body::features::PCallSite| {
        format!(
            "{}/{}",
            c.callee_text.to_lowercase().replace(' ', ""),
            c.argument_texts.len()
        )
    };
    // Every row's own facts; a fact two rows share (one site in both) once.
    let mut facts = Vec::new();
    for row in rows {
        for f in direct_facts_for_routine(row, &[]).0 {
            if !facts.contains(&f) {
                facts.push(f);
            }
        }
    }
    for f in &facts {
        let anchor = if let Some(op) = f.witness_operation_id.as_deref() {
            op_site(op)
        } else if let Some(cs) = f.witness_callsite_id.as_deref() {
            call_site(cs).map(|c| (&c.source_anchor, call_ident(c)))
        } else {
            None
        };
        let source = f.resource_arg_source.as_ref().map(BodyValueSourceRef::L4);
        let (key, label) = match (f.resource_kind, f.op) {
            ("table", "insert" | "modify" | "delete" | "rename") => {
                let (sub, temp) = match &f.extra {
                    Some(CapabilityExtra::Table {
                        op_subtype,
                        temp_state,
                        ..
                    }) => (op_subtype.clone(), temp_state.as_ref()),
                    _ => (None, None),
                };
                let op = sub.unwrap_or_else(|| f.op.to_string());
                let class = write_class(temp);
                let table = f.resource_id.clone().unwrap_or_else(|| "?".into());
                let shown = match &f.resource_id {
                    Some(t) => names.table(t),
                    None => "a table not resolved".into(),
                };
                (
                    format!("write|{table}|{op}|{class}"),
                    format!("write {shown} {op} ({class})"),
                )
            }
            ("table", _) | ("event", "subscribe") => continue,
            // ENG-09: a checked run's commit keys as its cone row does
            // (`COMMIT|checked-run`, `delta::cone_twin`).
            ("transaction", "commit") => match f.resource_id.as_deref() {
                Some(r) => (format!("commit|{r}"), "commit (checked run)".into()),
                None => ("commit".into(), "commit".into()),
            },
            ("error", op) => {
                let msg = if op == "error-throw" {
                    let r = f
                        .witness_operation_id
                        .as_deref()
                        .and_then(op_row)
                        .unwrap_or(r);
                    f.witness_operation_id
                        .as_deref()
                        .and_then(|id| r.operation_sites.iter().find(|o| o.id == id))
                        .and_then(|o| {
                            r.call_sites.iter().find(|c| {
                                matches!(&c.callee, PCallee::Bare { name } if name.eq_fold_identifier("error"))
                                    && c.source_anchor.start_line == o.source_anchor.start_line
                                    && c.source_anchor.start_column == o.source_anchor.start_column
                            })
                        })
                        .map_or_else(|| "none".into(), |c| message_key(r, &c.argument_infos))
                } else if f.resource_id.as_deref()
                    == Some(crate::engine::l4::capability_cone::RUN_COMMIT)
                {
                    // ENG-22: a checked run's own error keys as its cone row
                    // does (`ERROR_IMPLICIT|checked-run`, `delta::cone_twin`).
                    crate::engine::l4::capability_cone::RUN_COMMIT.to_string()
                } else if f.resource_id.as_deref()
                    == Some(crate::engine::l4::capability_cone::WRITE_IN_TRY)
                {
                    // ENG-10: a try call's refusal keys as its cone row does
                    // (`ERROR_IMPLICIT|write-in-try`).
                    crate::engine::l4::capability_cone::WRITE_IN_TRY.to_string()
                } else if let Some(r) = f.resource_id.as_deref().filter(|r| is_error_marker(r)) {
                    // ENG-482: a `Truncate`'s error keys as its cone row does
                    // (`ERROR_IMPLICIT|truncate-…`).
                    r.to_string()
                } else {
                    String::new()
                };
                let shown = match msg.split_once(':') {
                    None if msg == crate::engine::l4::capability_cone::RUN_COMMIT => {
                        " (checked run; raised if a write is pending at it)".to_string()
                    }
                    None if msg == crate::engine::l4::capability_cone::WRITE_IN_TRY => {
                        " (try call; raised if a database write inside it is refused)".to_string()
                    }
                    None if is_error_marker(&msg) => format!(" ({msg})"),
                    Some(("label", n)) => format!(" (label {n})"),
                    Some(("text", h)) => format!(" (text #{})", &h[..8.min(h.len())]),
                    Some(("expr", h)) => format!(" (expression #{})", &h[..8.min(h.len())]),
                    _ => String::new(),
                };
                (
                    format!("error|{op}|{msg}"),
                    format!("error {}{shown}", op.trim_start_matches("error-")),
                )
            }
            ("ui", "ui-error") => continue,
            ("ui", op) => (
                format!("ui|{op}"),
                format!("UI {}", op.trim_start_matches("ui-")),
            ),
            ("http", _) => {
                let method = match &f.extra {
                    Some(CapabilityExtra::Http { method, .. }) => method.clone(),
                    _ => f.op.to_string(),
                };
                (format!("http|{method}"), format!("HTTP {method}"))
            }
            ("file", op) => (format!("file|{op}"), format!("file {op}")),
            ("background", _) => {
                let t = source_text(source.as_ref());
                (format!("background|{t}"), format!("background task {t}"))
            }
            (kind, "execute") => {
                let t = source_text(source.as_ref());
                (format!("run|{kind}|{t}"), format!("runs {kind} {t}"))
            }
            (kind, op) => (format!("other|{kind}|{op}"), format!("{kind} {op}")),
        };
        labels.entry(key.clone()).or_insert(label);
        let site = anchor.map_or_else(
            || Site {
                ident: f.op.to_string(),
                ..Site::default()
            },
            |(a, ident)| site_of(a, ident),
        );
        own.entry(key).or_default().push(site);
    }
    // Resolved calls to routines (one per call site and target).
    let mut seen: BTreeSet<(&str, &str)> = BTreeSet::new();
    for e in names.edges_from.get(r.id.as_str()).into_iter().flatten() {
        let to = match &e.target {
            CallTarget::One(to) => to.as_str(),
            // As above: only calls that name one routine.
            CallTarget::OneOf { .. } | CallTarget::NotKnown => continue,
        };
        // ENG-691: a builtin's platform-event subscriber and a test's handler are no own call
        // site of the routine (the platform and the test runner run them); the cone keys see
        // what they reach.
        if matches!(
            e.dispatch_kind,
            DispatchKind::Builtin
                | DispatchKind::ImplicitTrigger
                | DispatchKind::TableEvent
                | DispatchKind::PlatformEvent
                | DispatchKind::TestHandler
        ) || !seen.insert((e.callsite_id.as_str(), to))
        {
            continue;
        }
        let Some(callee) = names.by_id.get(to) else {
            continue;
        };
        let (key, label) = if callee.kind == "event-publisher" {
            (
                format!("event|{}", callee.stable_routine_id),
                format!("raises {}", names.named(callee)),
            )
        } else {
            (
                format!("callee|{}", callee.stable_routine_id),
                format!("calls {}", names.named(callee)),
            )
        };
        labels.entry(key.clone()).or_insert(label);
        let site = call_site(&e.callsite_id).map_or_else(
            || Site {
                ident: "call".into(),
                ..Site::default()
            },
            |c| site_of(&c.source_anchor, call_ident(c)),
        );
        own.entry(key).or_default().push(site);
    }
    for sites in own.values_mut() {
        sites.sort_by_key(|a| (a.line, a.column));
    }
    own
}

/// A digest row's resource id (`detail.resourceId`).
fn resource(e: &crate::engine::l5::digest_cli::DigestEffectFull) -> Option<&str> {
    e.detail
        .iter()
        .find(|(k, _)| k == "resourceId")
        .map(|(_, v)| v.as_str())
}

fn resource_display(e: &crate::engine::l5::digest_cli::DigestEffectFull) -> Option<&str> {
    e.detail
        .iter()
        .find(|(k, _)| k == "resourceDisplay")
        .map(|(_, v)| v.as_str())
}

/// The cone's keys of a digest entry, with their labels; and how many rows
/// literal analysis left out.
fn cone_keys(
    entry: &DigestEntryFull,
    labels: &mut BTreeMap<String, String>,
) -> (BTreeSet<String>, usize) {
    let mut cone = BTreeSet::new();
    let mut dead = 0;
    let mut add = |ty: &str, rid: Option<&str>, shown: Option<&str>| {
        let key = format!("{ty}|{}", rid.unwrap_or(""));
        labels.entry(key.clone()).or_insert_with(|| match shown {
            Some(s) if !s.is_empty() => format!("{ty} {s}"),
            _ => ty.to_string(),
        });
        cone.insert(key);
    };
    for e in &entry.effects {
        if e.literal_unreachable {
            dead += 1;
            continue;
        }
        if e.group_resources.is_empty() {
            // ENG-345: a row with this marker has no display of its own.
            let some = crate::engine::l5::prove::is_call_may_raise(e).then_some("for some values");
            add(&e.effect_type, resource(e), some.or(resource_display(e)));
        } else {
            for (rid, shown) in &e.group_resources {
                add(&e.effect_type, Some(rid), Some(shown));
            }
        }
    }
    for c in &entry.conditional {
        let key = format!(
            "{}|{}|configured",
            c.effect_type,
            c.resource_id.as_deref().unwrap_or("")
        );
        let shown = c.resource_display.as_deref().filter(|s| !s.is_empty());
        let what = shown.map_or_else(
            || c.effect_type.to_string(),
            |s| format!("{} {s}", c.effect_type),
        );
        labels
            .entry(key.clone())
            .or_insert_with(|| format!("{what} {ONLY_CONFIGURED}"));
        cone.insert(key);
    }
    (cone, dead)
}

/// Direct callers of `r` on this side.
fn callers(names: &Names<'_>, r: &ModelRoutine) -> Callers {
    let mut seen: BTreeSet<(&str, &str)> = BTreeSet::new();
    let mut c = Callers {
        dependency_not_read: names
            .dependency_callers_not_read
            .contains(r.stable_routine_id.as_str()),
        possible: names
            .sites_by_build
            .get(r.id.as_str())
            .map_or(0, BTreeSet::len),
        ..Callers::default()
    };
    for e in names.edges_to.get(r.id.as_str()).into_iter().flatten() {
        if !seen.insert((e.from.as_str(), e.callsite_id.as_str())) {
            continue;
        }
        let Some(from) = names.by_id.get(e.from.as_str()) else {
            continue;
        };
        c.count += 1;
        if from.object_type == "Page" && from.name.eq_fold_identifier("OnAction") {
            c.page_actions += 1;
        }
        if c.first.len() < 10 {
            // Engine limits B2: in the caller's row (`#if` arm) that holds it.
            let site = names
                .rows(&from.stable_routine_id)
                .iter()
                .rev()
                .find_map(|r| r.call_sites.iter().find(|s| s.id == e.callsite_id));
            c.first.push(CallerSite {
                display: names.named(from),
                file: site.map_or_else(
                    || from.source_anchor.source_unit_id.to_string(),
                    |s| s.source_anchor.source_unit_id.to_string(),
                ),
                line: site.map_or(from.source_anchor.start_line, |s| {
                    s.source_anchor.start_line
                }) + 1,
            });
        }
    }
    c
}

/// The summary of `stable_id`: its own sites and callers from the model, its
/// cone and coverage from its digest entry and rollup totals (`None` when
/// the digest did not compute it). `None` when the model has no such
/// routine.
#[must_use]
pub fn summarize(
    names: &Names<'_>,
    stable_id: &str,
    entry: Option<&DigestEntryFull>,
    totals: Option<&RollupTotals>,
) -> Option<RootSummary> {
    let r = names.routine(stable_id)?;
    let mut labels = BTreeMap::new();
    let own = own_keys(names, names.rows(stable_id), &mut labels);
    let (cone, literal_dead_rows) =
        entry.map_or_else(|| (BTreeSet::new(), 0), |e| cone_keys(e, &mut labels));
    let mut sites_partial: Vec<String> = entry
        .map(|e| {
            e.entry_diagnostics
                .iter()
                .filter(|d| d.kind == SITES_PARTIAL)
                .filter_map(|d| d.effect_type.clone())
                .collect()
        })
        .unwrap_or_default();
    sites_partial.sort();
    sites_partial.dedup();
    let write_class_uncertain = own
        .keys()
        .filter(|k| {
            k.starts_with("write|") && (k.ends_with("|unknown") || k.ends_with("|caller-dependent"))
        })
        .cloned()
        .collect();
    let coverage = Coverage {
        status: entry.map_or_else(|| "not-computed".into(), |e| e.coverage_status.clone()),
        reasons: entry
            .map(|e| e.coverage_reasons.clone())
            .unwrap_or_default(),
        unresolved: entry.map_or(0, |e| e.unresolved.len()),
        gaps_workspace: totals.map_or(0, |t| t.gaps_workspace),
        gaps_dependency: totals.map_or(0, |t| t.gaps_dependency),
        sites_partial,
        traversal_truncated: entry.is_some_and(|e| e.unresolved_traversal.truncated),
        literal_dead_rows,
        literal_dead_tables: totals.map_or(0, |t| t.literal_dead_tables),
        write_class_uncertain,
        no_body: entry.is_none_or(|e| e.declaration_only) || !r.body_available,
    };
    Some(RootSummary {
        stable_id: stable_id.to_string(),
        display: names.display(r),
        handle: names.handle(r),
        file: Some(r.source_anchor.source_unit_id.to_string()),
        line: Some(r.source_anchor.start_line + 1),
        own,
        cone,
        labels,
        coverage,
        callers: callers(names, r),
        possible_callees: possible_callees(names, r),
    })
}

/// [`RootSummary::possible_callees`] of `r`.
fn possible_callees(names: &Names<'_>, r: &ModelRoutine) -> BTreeSet<String> {
    let ids = |e: &&'_ CallEdge| match &e.target {
        CallTarget::OneOf {
            ids,
            why: OpenChoice::OverloadByBuild,
        } => ids.clone(),
        // An own key names the first; the last two name no routine of this side.
        CallTarget::One(_)
        | CallTarget::OneOf {
            why: OpenChoice::Other,
            ..
        }
        | CallTarget::NotKnown => Vec::new(),
    };
    (names.edges_from.get(r.id.as_str()).into_iter().flatten())
        .flat_map(ids)
        .filter_map(|id| names.by_id.get(id.as_str()))
        .map(|callee| callee.stable_routine_id.to_string())
        .collect()
}

#[cfg(test)]
#[path = "keys_tests.rs"]
mod tests;
