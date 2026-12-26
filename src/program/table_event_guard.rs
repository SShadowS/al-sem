//! Table-event subscribers that cannot run in their raising context (round-2
//! fact check, calls c12, c20, n09, n10 of the 2026-11-06 output validation).
//!
//! A record operation raises its table's database trigger events
//! (`OnBefore/OnAfter{Insert,Modify,Delete,Rename}Event`; spec
//! `docs/superpowers/specs/2026-11-06-db-event-subscribers.md`). Many
//! subscribers begin by leaving at once in two situations the raising site
//! may already decide:
//!
//! - `if Rec.IsTemporary() then exit;` — the raising record is temporary;
//! - `if not RunTrigger then exit;` — the operation passed RunTrigger false.
//!
//! When the raising site proves the situation (its record is declared
//! temporary; its RunTrigger argument is `false` or left out), that subscriber
//! runs only its guard and exits: the dispatch is dead in that context. Paths
//! must not use it and effects must not count it. Where the site does not
//! decide (a record whose temp state the caller decides, a RunTrigger
//! expression), the dispatch stays.
//!
//! # The Business Central facts this relies on
//!
//! 1. **Table events are raised for temporary records.** Microsoft Learn is
//!    silent on it ("Event types", database trigger events; the
//!    `OnAfterInsertEvent` page; "Temporary tables"). The evidence is
//!    Microsoft's own code: 151 of the 515 database trigger event
//!    subscribers in the Base Application of the CDO baseline's `.alpackages`
//!    check `if Rec.IsTemporary[()] then` near their top (e.g.
//!    `WorkflowEventHandling.Codeunit.al:712-713`,
//!    `OfficeDocumentHandler.Codeunit.al:486-487`), which only makes sense if
//!    the event fires for a temporary record. The F1 spec (§2) records the
//!    same. So the edge to such a subscriber is real; it is its guard that
//!    stops it.
//! 2. **RunTrigger does not decide whether the events are raised.** Microsoft
//!    Learn ("Event types", order of event execution: trigger event before,
//!    table trigger, global table trigger, database operation, trigger event
//!    after) lists the events beside the table trigger, and hands the flag to
//!    the subscriber as its `RunTrigger` parameter. Subscribers branch on it
//!    (`if not RunTrigger then exit;`: several in the CDO baseline and its
//!    dependency source, e.g. in `Codeunit "CDO Data Delete Handler"`),
//!    which only makes sense if the event fires with `RunTrigger = false`.
//!    `Insert()`, `Modify()`, `Delete()`, `DeleteAll()`, `ModifyAll(F, V)`
//!    pass `false` (the argument's default; measured on BC 28 for the table
//!    trigger, `applicability::TriggerSiteRule`).
//! 3. **`DeleteAll` and `ModifyAll` raise them once per record.** Microsoft
//!    Learn ("Performance articles for developers", limit your event
//!    subscriptions): table events force `ModifyAll` and `DeleteAll`, which
//!    normally do one bulk SQL statement, into single-row operations; each row
//!    raises the events with the call's RunTrigger. `Record.DeleteAll`:
//!    "Setting `RunTrigger` to false only affects the `OnDelete` trigger."
//!
//! Nothing here was probed on a live BC: the kraken BC sidecar is reachable
//! only from server1, and this change was made on a developer laptop.
//!
//! # The guard shape
//!
//! [`subscriber_entry_exits`] reads the subscriber's LEADING statements while
//! each is `if <cond> then exit` (no `else`, the `then` branch only `exit`),
//! where `<cond>` is one atom or an `or` of atoms, each:
//!
//! - `Rec.IsTemporary` / `Rec.IsTemporary()` ([`EntryExits::TEMPORARY_REC`]);
//! - `not RunTrigger` / `RunTrigger = false` ([`EntryExits::NO_RUN_TRIGGER`]).
//!
//! `Rec` and `RunTrigger` must be the routine's own parameters (an event
//! subscriber's parameters bind to the event's by name). Any other atom ends
//! the reading: AL evaluates every operand of `or`, so a call beside the test
//! (`if Rec.IsTemporary or Mgt.AreSubscribersDisabled() then exit`) still
//! runs, and that subscriber is not dead. Every recognized statement has no
//! effect but its exit, so reading past one is sound.

use al_syntax::IdentifierFoldExt;
use al_syntax::ir::{
    AlFile, BinaryOp, BlockItem, ExprId, ExprKind, Literal, RoutineDecl, StmtKind, UnaryOp,
};

/// What a subscriber exits on before doing anything: a bit set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EntryExits(u8);

impl EntryExits {
    /// Exits when `Rec` is temporary.
    pub const TEMPORARY_REC: EntryExits = EntryExits(1);
    /// Exits when the operation passed `RunTrigger = false`.
    pub const NO_RUN_TRIGGER: EntryExits = EntryExits(2);
    pub const NONE: EntryExits = EntryExits(0);

    #[must_use]
    pub fn bits(self) -> u8 {
        self.0
    }

    #[must_use]
    pub fn from_bits(b: u8) -> EntryExits {
        EntryExits(b & 3)
    }

    #[must_use]
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    #[must_use]
    pub fn contains(self, o: EntryExits) -> bool {
        self.0 & o.0 == o.0 && o.0 != 0
    }

    #[must_use]
    pub fn union(self, o: EntryExits) -> EntryExits {
        EntryExits(self.0 | o.0)
    }

    #[must_use]
    pub fn intersection(self, o: EntryExits) -> EntryExits {
        EntryExits(self.0 & o.0)
    }

    #[must_use]
    pub fn intersects(self, o: EntryExits) -> bool {
        self.0 & o.0 != 0
    }
}

/// What a raising site proves about the dispatch, in [`EntryExits`] terms:
/// the situations a subscriber exiting on them meets for sure. A subscriber
/// whose [`EntryExits`] intersects it runs only its guard from this site.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RaiseContext {
    /// The raising record is temporary on every path through the site.
    pub record_temporary: bool,
    /// The operation passes `RunTrigger = false` (a literal, or left out).
    pub run_trigger_false: bool,
    /// The operation passes a literal `RunTrigger = true`. Not a reason to
    /// drop anything: with it, a `not RunTrigger` guard provably passes.
    pub run_trigger_true: bool,
}

impl RaiseContext {
    /// The situations as bits ([`EntryExits`] layout).
    #[must_use]
    pub fn as_exits(self) -> EntryExits {
        let mut b = 0;
        if self.record_temporary {
            b |= EntryExits::TEMPORARY_REC.0;
        }
        if self.run_trigger_false {
            b |= EntryExits::NO_RUN_TRIGGER.0;
        }
        EntryExits(b)
    }

    /// Whether a subscriber exiting on `exits` runs only its guard here.
    #[must_use]
    pub fn kills(self, exits: EntryExits) -> bool {
        self.as_exits().intersects(exits)
    }

    /// Those of `exits` a subscriber not killed here ([`Self::kills`]) may
    /// still exit on: the site does not decide the situation.
    /// `record_not_temporary`: the caller knows the record is persistent.
    /// Such a dispatch is kept, marked with them (`TableEventMeta::may_exit`),
    /// so a path through it says what it assumes.
    #[must_use]
    pub fn undecided(self, exits: EntryExits, record_not_temporary: bool) -> EntryExits {
        let mut decided = EntryExits::NONE;
        if self.record_temporary || record_not_temporary {
            decided = decided.union(EntryExits::TEMPORARY_REC);
        }
        if self.run_trigger_false || self.run_trigger_true {
            decided = decided.union(EntryExits::NO_RUN_TRIGGER);
        }
        EntryExits(exits.0 & !decided.0)
    }

    #[must_use]
    pub fn is_empty(self) -> bool {
        !self.record_temporary && !self.run_trigger_false && !self.run_trigger_true
    }
}

fn unwrap_parens(file: &AlFile, mut e: ExprId) -> ExprId {
    while let ExprKind::Parenthesized(inner) = &file.ir.expr(e).kind {
        e = *inner;
    }
    e
}

fn is_ident(file: &AlFile, e: ExprId, name: &str) -> bool {
    match &file.ir.expr(unwrap_parens(file, e)).kind {
        ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n) => n.eq_fold_identifier(name),
        _ => false,
    }
}

/// `Rec.IsTemporary` / `Rec.IsTemporary()`.
fn is_rec_istemporary(file: &AlFile, e: ExprId) -> bool {
    let e = unwrap_parens(file, e);
    let member = match &file.ir.expr(e).kind {
        ExprKind::Call { function, args } if args.is_empty() => *function,
        ExprKind::Member { .. } => e,
        _ => return false,
    };
    let ExprKind::Member { object, member, .. } = &file.ir.expr(member).kind else {
        return false;
    };
    member
        .trim()
        .trim_matches('"')
        .eq_ignore_ascii_case("istemporary")
        && is_ident(file, *object, "rec")
}

/// One atom of a guard condition, or `None` for anything else.
fn atom(file: &AlFile, e: ExprId) -> Option<EntryExits> {
    let e = unwrap_parens(file, e);
    if is_rec_istemporary(file, e) {
        return Some(EntryExits::TEMPORARY_REC);
    }
    match &file.ir.expr(e).kind {
        ExprKind::Unary {
            op: UnaryOp::Not,
            operand,
        } if is_ident(file, *operand, "runtrigger") => Some(EntryExits::NO_RUN_TRIGGER),
        ExprKind::Binary {
            op: BinaryOp::Eq,
            lhs,
            rhs,
        } => {
            let is_false = |x: ExprId| {
                matches!(
                    &file.ir.expr(unwrap_parens(file, x)).kind,
                    ExprKind::Literal(Literal::Bool(false))
                )
            };
            ((is_ident(file, *lhs, "runtrigger") && is_false(*rhs))
                || (is_ident(file, *rhs, "runtrigger") && is_false(*lhs)))
            .then_some(EntryExits::NO_RUN_TRIGGER)
        }
        _ => None,
    }
}

/// The exits of an `or` of atoms; `None` when any operand is not an atom.
fn condition(file: &AlFile, e: ExprId) -> Option<EntryExits> {
    let e = unwrap_parens(file, e);
    if let ExprKind::Binary {
        op: BinaryOp::Or,
        lhs,
        rhs,
    } = &file.ir.expr(e).kind
    {
        return Some(condition(file, *lhs)?.union(condition(file, *rhs)?));
    }
    atom(file, e)
}

/// The exits of one `if <cond> then exit` statement without an `#if` inside (ENG-1160), or `None`.
fn guard_statement(file: &AlFile, source: &str, s: al_syntax::ir::StmtId) -> Option<EntryExits> {
    if crate::program::body::ir_walk::varies_by_build(file, source, s) {
        return None;
    }
    let StmtKind::If {
        cond,
        then_block,
        else_block: None,
    } = &file.ir.stmt(s).kind
    else {
        return None;
    };
    let items = &file.ir.block(*then_block).items;
    let [BlockItem::Stmt(only)] = items.as_slice() else {
        return None;
    };
    if !matches!(file.ir.stmt(*only).kind, StmtKind::Exit(None)) {
        return None;
    }
    condition(file, *cond)
}

/// What routine `r` exits on before anything else runs (see the module doc):
/// [`EntryExits::NONE`] for any other shape, and for a routine without the
/// `Rec` / `RunTrigger` parameter a recognized atom names. `source`: `file`'s text.
#[must_use]
pub fn subscriber_entry_exits(file: &AlFile, source: &str, r: &RoutineDecl) -> EntryExits {
    let Some(body) = r.body else {
        return EntryExits::NONE;
    };
    let has_param = |n: &str| r.params.iter().any(|p| p.name.eq_fold_identifier(n));
    let mut out = EntryExits::NONE;
    for item in &file.ir.block(body).items {
        let BlockItem::Stmt(s) = item else {
            break;
        };
        let Some(exits) = guard_statement(file, source, *s) else {
            break;
        };
        if exits.intersects(EntryExits::TEMPORARY_REC) && !has_param("rec") {
            break;
        }
        if exits.intersects(EntryExits::NO_RUN_TRIGGER) && !has_param("runtrigger") {
            break;
        }
        out = out.union(exits);
    }
    out
}

/// Whether the record a record operation's receiver names is declared
/// `temporary` in the routine's scope: a by-value parameter with the
/// `temporary` keyword (a temporary copy; a `var` one is its caller's record, physical or
/// not, whatever the keyword says: ENG-1026), else a local, else an
/// object global declared temporary. Lookup order params, locals, globals:
/// the first of them that declares the name decides, and there every declaration has to say so
/// (ENG-800: two `#if` arms may differ). The implicit `Rec` of a page
/// declared `SourceTableTemporary = true` is temporary too
/// (`page_source_table_temporary`). Anything else is not known temporary.
#[must_use]
pub fn receiver_declared_temporary(
    ir: &al_syntax::ir::Ir,
    receiver: &str,
    routine: &RoutineDecl,
    globals: &[al_syntax::ir::VarDecl],
    page_source_table_temporary: bool,
) -> bool {
    use crate::program::model::workspace::{global_declared_temporary, local_declared_temporary};
    let name = crate::program::body::node_util::strip_quotes(receiver.trim()).replace("\"\"", "\"");
    if name.contains('.') {
        return false;
    }
    // A declaration decides first (ENG-246, Fable r1 F10: a variable may be named `"Rec (implicit)"`, or any quoted
    // name with brackets, and alc compiles it).
    if let Some(p) = routine
        .params
        .iter()
        .find(|p| p.name.eq_fold_identifier(&name))
    {
        // ENG-800: of a header that varies by `#if`, one arm is read; another may leave the keyword out.
        let every_build = routine.body.is_none_or(|b| ir.signature_complete(b));
        return p.temporary && !p.by_ref && every_build;
    }
    if let Some(temporary) = local_declared_temporary(ir, routine, globals, &name) {
        return temporary;
    }
    if routine
        .return_name()
        .is_some_and(|n| n.eq_fold_identifier(&name))
    {
        return false;
    }
    if let Some(temporary) = global_declared_temporary(ir, routine, globals, &name) {
        return temporary;
    }
    // ENG-246: a bare record operation's receiver where a declared `Rec` shadows the implicit record: the implicit
    // record's reserved name, which no declaration of the routine has (`ir_walk::implicit_rec_suffix`).
    if crate::program::body::ir_walk::is_reserved_implicit_rec_name(&name) {
        return page_source_table_temporary;
    }
    if name.contains('(') {
        return false;
    }
    // An undeclared `Rec` or `xRec` of a temporary page (Fable r1 F12: `xRec` too, as `record_types` marks it).
    page_source_table_temporary
        && (name.eq_fold_identifier("rec") || name.eq_fold_identifier("xrec"))
}

/// Whether object `o` is a page declared `SourceTableTemporary = true`: its
/// implicit `Rec` (and every record a user works on in it) is a temporary
/// record of its source table. A page extension inherits its base page's
/// property, which this does not read (not known temporary).
#[must_use]
pub fn page_source_table_temporary(o: &al_syntax::ir::ObjectDecl) -> bool {
    // Every build must set it (engine limits B2): an `#if`-only
    // `SourceTableTemporary = true` leaves the default (`false`) possible, and
    // reading the page's `Rec` as temporary there drops its database writes.
    let entries = || {
        o.properties
            .iter()
            .filter(|p| p.name.eq_ignore_ascii_case("sourcetabletemporary"))
    };
    o.kind == al_syntax::ir::ObjectKind::Page
        && entries().any(|p| !p.conditional)
        && entries().all(|p| p.value.trim().eq_ignore_ascii_case("true"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exits_of(src: &str) -> EntryExits {
        let f = al_syntax::parse(src);
        let o = &f.objects[0];
        let r = o.routines.iter().find(|r| r.name == "Sub").expect("Sub");
        subscriber_entry_exits(&f, src, r)
    }

    fn sub(params: &str, body: &str) -> String {
        format!(
            "codeunit 50100 X\n{{\n    local procedure Sub({params})\n    begin\n{body}\n    end;\n}}\n"
        )
    }

    const P: &str = "var Rec: Record Customer; RunTrigger: Boolean";

    #[test]
    fn recognizes_the_guard_shapes() {
        for (body, want) in [
            ("if Rec.IsTemporary() then exit;", EntryExits::TEMPORARY_REC),
            ("if Rec.IsTemporary then exit;", EntryExits::TEMPORARY_REC),
            (
                "if (Rec.IsTemporary) then\n exit;",
                EntryExits::TEMPORARY_REC,
            ),
            ("if not RunTrigger then exit;", EntryExits::NO_RUN_TRIGGER),
            (
                "if RunTrigger = false then exit;",
                EntryExits::NO_RUN_TRIGGER,
            ),
            (
                "if not RunTrigger then exit;\nif Rec.IsTemporary() then exit;",
                EntryExits::TEMPORARY_REC.union(EntryExits::NO_RUN_TRIGGER),
            ),
            (
                "if Rec.IsTemporary or not RunTrigger then exit;",
                EntryExits::TEMPORARY_REC.union(EntryExits::NO_RUN_TRIGGER),
            ),
            (
                "if Rec.IsTemporary() then begin exit; end;",
                EntryExits::TEMPORARY_REC,
            ),
        ] {
            assert_eq!(exits_of(&sub(P, body)), want, "{body}");
        }
    }

    #[test]
    fn rejects_shapes_that_still_run_code() {
        for body in [
            // A call beside the test runs whatever the test says (no
            // short-circuit in AL).
            "if Rec.IsTemporary or Mgt.Disabled() then exit;",
            // Not the first statement.
            "Mgt.Log();\nif Rec.IsTemporary() then exit;",
            // An else branch, or more than an exit.
            "if Rec.IsTemporary() then exit else Mgt.Log();",
            "if Rec.IsTemporary() then begin Mgt.Log(); exit; end;",
            // The opposite test.
            "if not Rec.IsTemporary() then exit;",
            "if RunTrigger then exit;",
            // `and` is not a guard of either situation alone.
            "if Rec.IsTemporary and not RunTrigger then exit;",
            // Another record.
            "if Other.IsTemporary() then exit;",
            // ENG-1160: an `#if` inside the condition; some build lets the record past.
            "if\n#if X\nnot\n#endif\nRec.IsTemporary() then exit;",
            "if (Rec.IsTemporary()\n#if X\nand Flag\n#endif\n) then exit;",
            "if\n#if X\nRec.IsTemporary()\n#else\nFlag\n#endif\nthen exit;",
            "if (not RunTrigger\n#if X\nand Flag\n#endif\n) then exit;",
        ] {
            assert_eq!(exits_of(&sub(P, body)), EntryExits::NONE, "{body}");
        }
    }

    #[test]
    fn needs_the_event_parameters() {
        // `Rec` / `RunTrigger` here are not the subscriber's parameters.
        assert_eq!(
            exits_of(&sub(
                "var Other: Record Customer",
                "if not RunTrigger then exit;"
            )),
            EntryExits::NONE
        );
        assert_eq!(
            exits_of(&sub(
                "RunTrigger: Boolean",
                "if Rec.IsTemporary() then exit;"
            )),
            EntryExits::NONE
        );
    }

    #[test]
    fn raise_context_kills_only_the_matching_guard() {
        let temp = RaiseContext {
            record_temporary: true,
            ..RaiseContext::default()
        };
        assert!(temp.kills(EntryExits::TEMPORARY_REC));
        assert!(!temp.kills(EntryExits::NO_RUN_TRIGGER));
        assert!(!temp.kills(EntryExits::NONE));
        assert!(!RaiseContext::default().kills(EntryExits::TEMPORARY_REC));
        // Undecided sites keep the dispatch, and say on what.
        let (rec, run) = (EntryExits::TEMPORARY_REC, EntryExits::NO_RUN_TRIGGER);
        let open = RaiseContext::default();
        assert_eq!(open.undecided(rec, false), rec);
        assert_eq!(open.undecided(rec, true), EntryExits::NONE);
        assert_eq!(open.undecided(run, true), run);
        assert_eq!(open.undecided(rec.union(run), true), run);
        let rt = RaiseContext {
            run_trigger_true: true,
            ..RaiseContext::default()
        };
        assert_eq!(rt.undecided(run, false), EntryExits::NONE);
        assert!(!rt.kills(EntryExits::NO_RUN_TRIGGER));
    }

    #[test]
    fn declared_temporary_lookup() {
        let src = "codeunit 50100 X\n{\n    var\n        G: Record Customer temporary;\n        H: Record Customer;\n    procedure R(var P: Record Customer temporary; Q: Record Customer)\n    var\n        L: Record Customer temporary;\n        G: Record Customer;\n    begin\n    end;\n}\n";
        let f = al_syntax::parse(src);
        let o = &f.objects[0];
        let r = &o.routines[0];
        let t = |n: &str| receiver_declared_temporary(&f.ir, n, r, &o.globals, false);
        // ENG-1026: a `var` parameter is its caller's record; only a by-value one is a temporary copy.
        assert!(!t("P"));
        let by_value = al_syntax::parse(&src.replace("var P:", "P:"));
        let o4 = &by_value.objects[0];
        assert!(receiver_declared_temporary(
            &by_value.ir,
            "P",
            &o4.routines[0],
            &o4.globals,
            false
        ));
        assert!(!t("Q"));
        assert!(t("L"));
        // The local `G` shadows the temporary global.
        assert!(!t("G"));
        assert!(!t("H"));
        assert!(!t("Rec"));
        assert!(receiver_declared_temporary(
            &f.ir, "Rec", r, &o.globals, true
        ));
        assert!(!t("P.Field"));
        // ENG-970: a table named `Temporary` is not the keyword.
        let named = src.replace("Record Customer", "Record Temporary");
        let f3 = al_syntax::parse(&named);
        let (o3, r3) = (&f3.objects[0], &f3.objects[0].routines[0]);
        for (n, want) in [
            ("P", false),
            ("Q", false),
            ("L", true),
            ("G", false),
            ("H", false),
        ] {
            assert_eq!(
                receiver_declared_temporary(&f3.ir, n, r3, &o3.globals, false),
                want,
                "{n}"
            );
        }
        // ENG-246 (Fable r1 F10, F12): a declaration decides before the reserved implicit name and the bracket
        // check (alc compiles a variable named `"Rec (implicit)"`); an undeclared `xRec` of a temporary page is as
        // temporary as its `Rec`.
        let src2 = "codeunit 50101 Y\n{\n    procedure S()\n    var\n        \"Rec (implicit)\": Record Customer;\n        \"Item (Temp)\": Record Item temporary;\n    begin\n    end;\n}\n";
        let f2 = al_syntax::parse(src2);
        let (o2, r2) = (&f2.objects[0], &f2.objects[0].routines[0]);
        assert!(!receiver_declared_temporary(
            &f2.ir,
            "\"Rec (implicit)\"",
            r2,
            &o2.globals,
            true
        ));
        assert!(receiver_declared_temporary(
            &f2.ir,
            "\"Item (Temp)\"",
            r2,
            &o2.globals,
            false
        ));
        assert!(receiver_declared_temporary(
            &f2.ir,
            "xRec",
            r2,
            &o2.globals,
            true
        ));
        assert!(!receiver_declared_temporary(
            &f2.ir,
            "xRec",
            r2,
            &o2.globals,
            false
        ));
    }

    /// ENG-800: one name with several `#if` declarations is temporary only where every build says so.
    #[test]
    fn declared_temporary_in_every_build() {
        const T: &str = "C: Record Customer temporary;";
        const S: &str = "C: Record Customer;";
        let arms = |a: &str, b: &str| format!("\n#if CLEAN\n{a}\n#else\n{b}\n#endif\n");
        let nested = |a: &str| arms(&arms(a, ""), "");
        for (what, local, global, want) in [
            ("local, temporary first", arms(T, S), "".into(), false),
            ("local, stored first", arms(S, T), "".into(), false),
            ("local, both temporary", arms(T, T), S.to_string(), true),
            ("global, temporary first", "".into(), arms(T, S), false),
            ("global, stored first", "".into(), arms(S, T), false),
            ("global, both temporary", "".into(), arms(T, T), true),
            (
                "local of one build, stored global",
                arms(T, ""),
                S.to_string(),
                false,
            ),
            (
                "local of one build, temporary global",
                arms(T, ""),
                T.to_string(),
                true,
            ),
            (
                "hidden local, temporary global",
                nested(S),
                T.to_string(),
                false,
            ),
        ] {
            let var = |v: &str| {
                if v.is_empty() {
                    String::new()
                } else {
                    format!("var {v}")
                }
            };
            let src = format!(
                "codeunit 50102 Z\n{{\nprocedure Go()\n{}\nbegin\nend;\n{}\n}}\n",
                var(&local),
                var(&global)
            );
            let f = al_syntax::parse(&src);
            let o = &f.objects[0];
            let got = receiver_declared_temporary(&f.ir, "C", &o.routines[0], &o.globals, false);
            assert_eq!(got, want, "{what}\n{src}");
        }
        for (first, second) in [("temporary", ""), ("", "temporary")] {
            let header = arms(
                &format!("C: Record Customer {first}"),
                &format!("C: Record Customer {second}"),
            );
            let f = al_syntax::parse(&format!(
                "codeunit 50103 Z\n{{\nprocedure Go({header})\nbegin\nend;\n}}\n"
            ));
            let o = &f.objects[0];
            let got = receiver_declared_temporary(&f.ir, "C", &o.routines[0], &o.globals, false);
            assert!(!got, "a parameter, `{first}` first");
        }
    }

    /// The model's table-event edges (`program_calls::table_events`): none
    /// where the site proves the guard, a conditional one where it does not
    /// decide, a plain one where the guard provably passes.
    #[test]
    fn model_edges_follow_the_raising_context() {
        let src = r#"
table 50700 "TG Rec"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
table 50701 "TG Buffer"
{
    TableType = Temporary;
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
codeunit 50720 "TG Subscribers"
{
    [EventSubscriber(ObjectType::Table, Database::"TG Rec", 'OnAfterInsertEvent', '', false, false)]
    local procedure AfterInsertTemp(var Rec: Record "TG Rec"; RunTrigger: Boolean)
    begin
        if Rec.IsTemporary() then
            exit;
        Rec.Init();
    end;

    [EventSubscriber(ObjectType::Table, Database::"TG Rec", 'OnAfterDeleteEvent', '', false, false)]
    local procedure AfterDeleteRT(var Rec: Record "TG Rec"; RunTrigger: Boolean)
    begin
        if not RunTrigger then
            exit;
        Rec.Init();
    end;

    [EventSubscriber(ObjectType::Table, Database::"TG Buffer", 'OnAfterInsertEvent', '', false, false)]
    local procedure AfterInsertBuffer(var Rec: Record "TG Buffer"; RunTrigger: Boolean)
    begin
        if Rec.IsTemporary() then
            exit;
        Rec.Init();
    end;
}
codeunit 50730 "TG Callers"
{
    procedure InsertTemp()
    var
        R: Record "TG Rec" temporary;
    begin
        R.Insert();
    end;

    procedure InsertPersistent()
    var
        R: Record "TG Rec";
    begin
        R.Insert();
    end;

    procedure InsertCallersRecord(var R: Record "TG Rec")
    begin
        R.Insert();
    end;

    procedure InsertBuffer()
    var
        B: Record "TG Buffer";
    begin
        B.Insert();
    end;

    procedure DeleteDefault()
    var
        R: Record "TG Rec";
    begin
        R.Delete();
    end;

    procedure DeleteTrue()
    var
        R: Record "TG Rec";
    begin
        R.Delete(true);
    end;

    procedure DeleteComputed(Run: Boolean)
    var
        R: Record "TG Rec";
    begin
        R.Delete(Run);
    end;
}
page 50740 "TG Temp Page"
{
    SourceTable = "TG Rec";
    SourceTableTemporary = true;

    procedure InsertPageRec()
    begin
        Rec.Insert();
    end;

    // ENG-246: a local named Rec (alc compiles it) is its own, physical record.
    procedure InsertLocalRec()
    var
        Rec: Record "TG Rec";
    begin
        Rec.Insert();
    end;

    // ENG-246: a bare Insert is the page's own, temporary record even with a local named Rec declared (BC 28.4,
    // tests/bc-probes/eng246-bare-rec).
    procedure InsertBareWithLocalRec()
    var
        Rec: Record "TG Rec";
    begin
        Insert();
    end;
}
page 50741 "TG Page"
{
    SourceTable = "TG Rec";

    // ENG-246: a bare Insert is the page's own "TG Rec" record, never the declared Rec of "TG Buffer": "TG Rec"'s
    // table events run, "TG Buffer"'s do not.
    procedure InsertBareWithOtherLocalRec()
    var
        Rec: Record "TG Buffer";
    begin
        Insert();
    end;
}
"#;
        let m = crate::program::model::program_calls::assemble_and_resolve_inline_program_default(
            &[("src/a.al".to_string(), src.to_string())],
            "38383838-0000-4000-8000-000000000038",
        );
        let id = |name: &str| {
            let hits: Vec<_> = m
                .workspace
                .routines
                .iter()
                .filter(|r| r.name == name)
                .collect();
            assert_eq!(hits.len(), 1, "precondition: one routine {name}");
            hits[0].id.clone()
        };
        // Per (caller, subscriber): `None` no edge, `Some(what the site leaves undecided)`.
        let edge = |from: &str, to: &str| -> Option<EntryExits> {
            let (f, t) = (id(from), id(to));
            let es: Vec<EntryExits> = m
                .calls
                .kept_edges()
                .iter()
                .filter(|e| {
                    e.dispatch_kind == crate::program::model::taxonomy::DispatchKind::TableEvent
                        && e.from == f
                        && e.to.as_deref() == Some(t.as_str())
                })
                .map(|e| {
                    let meta = e.table_event.as_ref().expect("table-event meta");
                    assert!(!meta.conditional, "no subscriber here is Manual");
                    meta.may_exit
                })
                .collect();
            assert!(es.len() <= 1, "{from} -> {to}: {es:?}");
            es.first().copied()
        };
        let mut wrong = Vec::new();
        let runs = Some(EntryExits::NONE);
        for (from, to, want) in [
            ("InsertTemp", "AfterInsertTemp", None),
            ("InsertPersistent", "AfterInsertTemp", runs),
            (
                "InsertCallersRecord",
                "AfterInsertTemp",
                Some(EntryExits::TEMPORARY_REC),
            ),
            // Temporary by its table (the model's temp state, not a keyword).
            ("InsertBuffer", "AfterInsertBuffer", None),
            ("DeleteDefault", "AfterDeleteRT", None),
            ("DeleteTrue", "AfterDeleteRT", runs),
            (
                "DeleteComputed",
                "AfterDeleteRT",
                Some(EntryExits::NO_RUN_TRIGGER),
            ),
            ("InsertPageRec", "AfterInsertTemp", None),
            ("InsertLocalRec", "AfterInsertTemp", runs),
            ("InsertBareWithLocalRec", "AfterInsertTemp", None),
            ("InsertBareWithOtherLocalRec", "AfterInsertTemp", runs),
            ("InsertBareWithOtherLocalRec", "AfterInsertBuffer", None),
        ] {
            let got = edge(from, to);
            if got != want {
                wrong.push(format!("{from} -> {to}: {got:?} (want {want:?})"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// ENG-1126: a page's save writes only if its row changed, so its trigger and its event only
    /// may run; the same operation as a plain `Modify(true)` always runs both.
    #[test]
    fn a_page_save_only_may_run_its_trigger_and_event() {
        use crate::engine::l4::combined_graph::TriggerFires;
        use crate::program::model::taxonomy::{DispatchKind, Resolution};
        let src = r#"
table 50760 "TG Saved"
{
    fields { field(1; K; Integer) { } field(2; V; Integer) { } }
    trigger OnModify() begin end;
}
codeunit 50761 "TG Saved Sub"
{
    [EventSubscriber(ObjectType::Table, Database::"TG Saved", 'OnAfterModifyEvent', '', false, false)]
    local procedure AfterModify(var Rec: Record "TG Saved") begin end;
}
page 50762 "TG Saving"
{
    SourceTable = "TG Saved";
    actions { area(Processing) { action(Save) { trigger OnAction() begin Rec.V := 1; CurrPage.SaveRecord(); end; } } }
    procedure Write() begin Rec.Modify(true); end;
}
"#;
        let m = crate::program::model::program_calls::assemble_and_resolve_inline_program_default(
            &[("src/a.al".to_string(), src.to_string())],
            "38383838-0000-4000-8000-000000000038",
        );
        for (name, fires, event) in [
            ("OnAction", TriggerFires::Maybe, Resolution::Maybe),
            ("Write", TriggerFires::Always, Resolution::Resolved),
        ] {
            let from = &(m.workspace.routines.iter())
                .find(|r| r.name == name)
                .expect("the routine")
                .id;
            let edge = |kind| {
                (m.calls.kept_edges().iter())
                    .find(|e| e.dispatch_kind == kind && e.from == *from && e.to.is_some())
                    .expect("one edge of the kind")
            };
            assert_eq!(edge(DispatchKind::ImplicitTrigger).fires, Some(fires));
            let e = edge(DispatchKind::TableEvent);
            assert_eq!((e.fires, &e.resolution), (Some(fires), &event), "{name}");
        }
    }
}
