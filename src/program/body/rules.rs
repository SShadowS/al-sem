//! Rules: the checks a routine applies, with the condition under which each
//! fires and its message (intent-evidence spec
//! `docs/superpowers/specs/2026-10-29-intent-evidence-design.md` §4.2).
//!
//! A **check** is a statement that stops the success path when a condition
//! holds: `Error(...)`, `Rec.TestField(...)`, `Rec.FieldError(...)`, an `Error`
//! reached when a `Confirm` returned `false` (`ConfirmError`), and an `exit`
//! reached that way (`ConfirmExit`, a silent return). A **rule** is a check
//! together with its condition and message.
//!
//! Rules are built at model assembly, from the routine's IR (the full `if`
//! conditions exist only there), and only when the view declares
//! `ViewNeeds::rules` (`crate::program::model::workspace::AssemblyNeeds`). The
//! build has two halves:
//!
//! 1. [`build_rule_drafts`] (assembly) walks the IR and gives one
//!    [`RuleDraft`] per check. What is known from the syntax alone is decided
//!    here: the condition parts, the message, and `stops`. An `Error` stops
//!    exactly when the body walk's reading says it raises on every run
//!    (`ir_walk::ErrorReading`, ENG-80: the builtin by the resolver's verdict,
//!    no `#if`-varying callee or argument, a Text argument), and never under
//!    `asserterror`.
//! 2. [`settle_rules`] drops the `not C` parts an earlier check contributed
//!    when that earlier check may not stop, and gives the final [`PRule`]s.
//!
//! **On the path** (intent-evidence step 6). A rule counts as applied before
//! a site of the same routine (a write, a call) only when every path to the
//! site passes the check, so that when its condition held the site was not
//! reached ([`PRule::guards`]). The walk records where that is, as source
//! stretches ([`PRule::on_path`]):
//!
//! - after the check, to the end of its own block;
//! - for a check directly in an `if`'s `then` branch, the `else` block (the
//!   condition was evaluated there and was false) — only for a check with no
//!   condition of its own (`Error`, `FieldError`, a `Confirm` exit), whose
//!   condition is the branch's; a `TestField` is not evaluated in the `else`;
//! - after each enclosing statement the check lifts out of, to the end of
//!   that statement's block. A check lifts out of an `if` / `case` branch, a
//!   `begin .. end`, and a `repeat` or `with` body (each runs once it is
//!   entered). Its condition then holds the enclosing branch's condition too,
//!   which is already in its `when`.
//!
//! It does not lift out of a `while` / `for` / `foreach` body (it may run no
//! time), a `try` block, an `asserterror` block or an `#if` arm. So a check
//! in a branch does not count for a site in a sibling branch (`if A then
//! <check> else <call>`), nor a check in a loop body for a site after the
//! loop. [`PRule::at_exit`] says the lifting reached the routine's own body:
//! the check is passed on every path to the routine's end.

use al_syntax::IdentifierFoldExt;
use al_syntax::ir::{
    AlFile, BinaryOp, BlockId, BlockItem, ExprId, ExprKind, Literal, ObjectDecl, ObjectKind,
    Origin, RoutineDecl, StmtId, StmtKind, UnaryOp, VarDecl,
};
use al_syntax::lower::has_conditional_directive;

use super::features::PAnchor;
use super::ir_walk::{ErrorReading, Unproven};
use super::scope::{ScopeTier, scope_tier};
use crate::program::model::workspace::SYSTEM_FIELDS;

/// What kind of check a rule is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleKind {
    Error,
    TestField,
    FieldError,
    /// An `Error` reached when a `Confirm` returned `false`.
    ConfirmError,
    /// An `exit` reached when a `Confirm` returned `false`: the routine ends
    /// silently, without an error.
    ConfirmExit,
}

/// Whether the check stops the routine when it fires.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stops {
    Always,
    MayNotStop { reason: String },
}

/// The message is an `ErrorInfo`: with a collectible error, execution goes on.
pub const REASON_ERROR_INFO: &str =
    "the message is an ErrorInfo: when the error is collectible, execution goes on";
/// One argument that #288 cannot prove is Text: it may be an `ErrorInfo`.
pub const REASON_UNPROVEN_TEXT: &str =
    "the argument is not proven Text, so it may be an ErrorInfo that does not stop";
/// The bare `Error` does not bind only to the builtin (#288): a procedure named
/// `Error` returns.
pub const REASON_OWN_ERROR: &str =
    "the bare Error may bind to a procedure named Error, which returns";
/// The call or an argument varies by `#if` build (ENG-80): another build may
/// pass an `ErrorInfo`.
pub const REASON_BUILD_VARYING: &str =
    "the call varies by #if build, so another build may pass an ErrorInfo that does not stop";
/// Under `asserterror` the error is caught.
pub const REASON_ASSERTERROR: &str = "inside asserterror, which catches the error";

/// A comparison operator in a [`ConditionAtom::FieldCompare`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl CmpOp {
    fn of(op: BinaryOp) -> Option<CmpOp> {
        Some(match op {
            BinaryOp::Eq => CmpOp::Eq,
            BinaryOp::Ne => CmpOp::Ne,
            BinaryOp::Lt => CmpOp::Lt,
            BinaryOp::Le => CmpOp::Le,
            BinaryOp::Gt => CmpOp::Gt,
            BinaryOp::Ge => CmpOp::Ge,
            _ => return None,
        })
    }

    /// The operator that holds exactly when `self` does not.
    fn inverse(self) -> CmpOp {
        match self {
            CmpOp::Eq => CmpOp::Ne,
            CmpOp::Ne => CmpOp::Eq,
            CmpOp::Lt => CmpOp::Ge,
            CmpOp::Ge => CmpOp::Lt,
            CmpOp::Gt => CmpOp::Le,
            CmpOp::Le => CmpOp::Gt,
        }
    }
}

/// One part of a rule's condition (the condition is the AND of its atoms).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConditionAtom {
    /// `R.F <op> value`. `table` is the record variable's table, when known.
    FieldCompare {
        record_var: String,
        table: Option<String>,
        field: String,
        op: CmpOp,
        value: String,
    },
    /// `R.F` is empty (`negated`: is not empty). `R.F = ''` and `R.F = 0` give
    /// this atom, as does `TestField(F)`.
    FieldEmpty {
        record_var: String,
        table: Option<String>,
        field: String,
        negated: bool,
    },
    /// A by-value `Boolean` parameter holds `value`.
    ParamBool { index: u32, value: bool },
    /// Round-4 literal routes: a type test of a by-value `Variant` parameter
    /// (`V.IsRecord`, `V.IsCodeunit()`, …; `method` folded) is `true`
    /// (`negated`: `false`). Across a call, the argument's static type may
    /// decide it.
    ParamVariantTest {
        index: u32,
        method: String,
        negated: bool,
    },
    /// A call's result is `true` (`negated`: `false`), e.g. `if not CheckX() then`.
    CallResult { callee_text: String, negated: bool },
    /// A record lookup (`Get`, `Find*`, `IsEmpty`) returned `true`
    /// (`negated`: `false`). `op` is the method as written.
    RecordFound {
        record_var: String,
        op: String,
        negated: bool,
    },
    /// The `else` arm of a `case`: the scrutinee is none of the listed values.
    NoneOf {
        scrutinee: String,
        values: Vec<String>,
    },
    /// A condition the builder does not understand, kept as written so the
    /// condition stays complete.
    Other { text: String, anchor: PAnchor },
}

/// Where a rule's message comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageSource {
    /// A string literal at the check.
    Literal,
    /// A `Label` variable, as declared.
    Label { var: String },
    /// A `TextConst` variable, as declared.
    TextConst { var: String },
    /// An `ErrorInfo` value.
    ErrorInfo,
    /// The platform's own message (`TestField`, `FieldError` without text).
    Platform,
    /// Anything whose text the engine cannot prove.
    Dynamic,
}

/// A rule's message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleMessage {
    pub source: MessageSource,
    /// The resolved text, `%1` placeholders kept. `None` when unknown.
    pub text: Option<String>,
    /// The argument expressions as written, in order (`Error(Lbl, a, b)` and
    /// `Error(StrSubstNo(Lbl, a, b))` both give `[a, b]`).
    pub args: Vec<String>,
    /// The label's `Comment = '...'` (it often says what `%1` is).
    pub label_comment: Option<String>,
    /// For a `Dynamic` message whose name has more than one declaration the
    /// routine can see (a global, or both arms of an `#if`): every candidate
    /// text, in scope order. Empty otherwise.
    pub candidates: Vec<String>,
}

/// One rule of a routine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PRule {
    /// `{routine id}/rule{n}`, `n` in walk (source) order.
    pub id: String,
    pub kind: RuleKind,
    pub stops: Stops,
    /// The check statement (for `ConfirmExit`, the `exit`).
    pub anchor: PAnchor,
    /// AND of atoms; empty means "always, on this path".
    pub when: Vec<ConditionAtom>,
    /// The atoms' texts joined with `" and "`: each as written, a negated one as
    /// `not X` / `not (X)`. A built-in check's own condition reads
    /// `R.F is empty` / `R.F <> V`.
    pub when_text: String,
    /// Each atom's text, parallel to `when` (`when_text` is them joined with
    /// `" and "`). Rules across calls (`alsem explain`, spec §4.3) rewrite one
    /// atom at a time, so they need the texts one by one.
    pub when_texts: Vec<String>,
    /// Parallel to `when`: the atom is an earlier check's `not C` (that check
    /// always stops when `C` holds), not the check's own condition, an
    /// enclosing branch's or an early `exit`'s. d65's rule key leaves these
    /// out: the earlier check is a rule of its own, counted on its own, and
    /// its `not C` adds nothing a writer that passes it does not already
    /// guarantee. An early `exit`'s `not C` stays: the exit returns to the
    /// caller, which goes on.
    pub when_earlier: Vec<bool>,
    pub message: Option<RuleMessage>,
    /// The trailing `//` comment on the check's line, else the run of own-line
    /// `//` comments directly above it (or above its `if`).
    pub comment: Option<String>,
    /// Where in the routine the check is on the path: a site that lies in
    /// one of these stretches runs only after the check ran (and did not
    /// fire). See [`PRule::guards`] and the module doc ("On the path").
    pub on_path: Vec<PathSpan>,
    /// The check's guard statement lifts to the routine's own body, so it
    /// runs on every path that reaches the routine's end: a caller that calls
    /// the routine has passed it.
    pub at_exit: bool,
    /// ENG-1296: set for `C.TestField(C.F)`, whose atom keeps `C.F` as the field's name.
    pub link: Option<Box<RuleLink>>,
}

/// A check that names its record, `C.TestField(C.F)`, right before an assignment. It counts as a check on `F` only
/// for that one write, and only on `C`: nothing can stand between that moves or changes the row. Everywhere else
/// the rule stays as its atom has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleLink {
    /// The checked field, unquoted.
    pub field: String,
    /// The next statement, a plain assignment to the checked record whose value has no call.
    pub write: PathSpan,
    /// Record and member that its value reads. The reader has to know them as fields.
    pub reads: Vec<(String, String)>,
}

/// A stretch of a routine's source, from `from` to `to` (line, column, in
/// the model's anchor coordinates).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathSpan {
    pub from: (u32, u32),
    pub to: (u32, u32),
}

impl PathSpan {
    /// Whether `site` lies in it.
    #[must_use]
    pub fn holds(&self, site: &PAnchor) -> bool {
        self.from <= (site.start_line, site.start_column)
            && (site.end_line, site.end_column) <= self.to
    }
}

impl PRule {
    /// Whether this check is on the path to `site` (an anchor in the same
    /// routine): every path that reaches `site` passed the check, so when the
    /// rule's condition held, `site` was not reached.
    #[must_use]
    pub fn guards(&self, site: &PAnchor) -> bool {
        self.on_path.iter().any(|p| p.holds(site))
    }
}

/// One condition atom with its text, and, when an earlier check contributed it
/// (`not C`), that check's index in the routine's drafts.
#[derive(Debug, Clone)]
pub struct WhenPart {
    text: String,
    atom: ConditionAtom,
    from_rule: Option<usize>,
    /// From an enclosing `if` / `case` (not from an earlier statement).
    enclosing: bool,
    /// An earlier check's `not C` (that check stops when `C` holds), not the
    /// check's own condition, an enclosing branch's or an early `exit`'s.
    earlier: bool,
    /// The `Confirm(...)` call this atom tests, if any.
    confirm: Option<ExprId>,
}

/// The assembly half of a rule (see the module doc). Build-local: only
/// [`settle_rules`] reads it.
#[derive(Debug, Clone)]
pub struct RuleDraft {
    id: String,
    kind: RuleKind,
    anchor: PAnchor,
    comment: Option<String>,
    message: Option<RuleMessage>,
    /// Decided at assembly; `None` = `Always`.
    stops: Option<Stops>,
    parts: Vec<WhenPart>,
    on_path: Vec<PathSpan>,
    at_exit: bool,
    link: Option<Box<RuleLink>>,
}

impl RuleDraft {
    /// Rewrite the draft's own id with `f` (a test stating shared site ids by
    /// assignment, `workspace::share_collided_site_ids`).
    pub(crate) fn rekey_ids(&mut self, f: &dyn Fn(&str) -> String) {
        self.id = f(&self.id);
    }
}

/// Turn one routine's drafts into rules. Drafts are settled in order, so an
/// earlier check's `stops` is final before a later check reads it.
pub fn settle_rules(drafts: &[RuleDraft]) -> Vec<PRule> {
    let mut out: Vec<PRule> = Vec::with_capacity(drafts.len());
    for d in drafts {
        let stops = d.stops.clone().unwrap_or(Stops::Always);
        // A `not C` from an earlier check holds only when that check stops.
        let kept: Vec<&WhenPart> = d
            .parts
            .iter()
            .filter(|p| p.from_rule.is_none_or(|i| out[i].stops == Stops::Always))
            .collect();
        out.push(PRule {
            id: d.id.clone(),
            kind: d.kind,
            stops,
            anchor: d.anchor.clone(),
            when: kept.iter().map(|p| p.atom.clone()).collect(),
            when_text: kept
                .iter()
                .map(|p| p.text.as_str())
                .collect::<Vec<_>>()
                .join(" and "),
            when_texts: kept.iter().map(|p| p.text.clone()).collect(),
            when_earlier: kept.iter().map(|p| p.earlier).collect(),
            message: d.message.clone(),
            comment: d.comment.clone(),
            on_path: d.on_path.clone(),
            at_exit: d.at_exit,
            link: d.link.clone(),
        });
    }
    out
}

/// What [`build_rule_drafts`] reads besides the routine's IR.
pub struct RuleInputs<'a> {
    pub file: &'a AlFile,
    pub object: &'a ObjectDecl,
    pub routine: &'a RoutineDecl,
    pub routine_id: &'a str,
    pub source: &'a str,
    /// The body walk's reading of each bare `Error(...)` statement
    /// (`ir_walk::error_readings`); a bare `Error` with none binds to a
    /// procedure named `Error`.
    pub error_readings: &'a std::collections::HashMap<ExprId, ErrorReading>,
    /// ENG-266: the file's resolver bindings; a `Confirm` a declaration takes
    /// (`PlatformVerdict::Declared`) is no confirm.
    pub bindings: &'a crate::program::resolve::full::FileBindings,
    /// The routine's record variables (after global promotion): name as
    /// written, table name.
    pub record_variables: &'a [(String, Option<String>)],
    /// ENG-246: the name of the row that is the object's implicit record (`Rec`, or a reserved name when a declared
    /// `Rec` shadows it), `None` when the routine has none. A bare `TestField(F)` or bare field works on that
    /// record, never on a declared `Rec` (BC 28.4, tests/bc-probes/eng246-bare-rec).
    pub implicit_rec: Option<&'a str>,
    /// The anchor of an IR origin, as the model spells anchors.
    pub anchor: &'a dyn Fn(&Origin) -> PAnchor,
    /// The first `rule` number: 0 for a routine's first declaration, the
    /// earlier declarations' rule count for a later `#if` arm of the same
    /// routine id (engine limits B2, per-arm ids; see
    /// `ir_walk::SiteIdBase`).
    pub rule_base: u32,
}

/// The rule drafts of one routine, in source order (see the module doc).
pub fn build_rule_drafts(inputs: &RuleInputs<'_>) -> Vec<RuleDraft> {
    let Some(body) = inputs.routine.body else {
        return Vec::new();
    };
    let mut w = Walker {
        cx: inputs,
        drafts: Vec::new(),
    };
    // The routine's own body: a statement in it lifts no further, and is
    // passed on every path to the routine's end.
    let root = Ctx {
        up_exit: true,
        ..Ctx::default()
    };
    w.block(body, &root, None);
    w.drafts
}

#[derive(Clone, Default)]
struct Ctx {
    parts: Vec<WhenPart>,
    asserterror: bool,
    /// The end of the block being walked (set by [`Walker::block`]).
    block_end: (u32, u32),
    /// Where a statement of this block is also on the path when it lifts out
    /// of the block: the stretches after each enclosing statement up to its
    /// own block's end, out to the first block that is not lifted out of
    /// (module doc, "On the path").
    up: Vec<PathSpan>,
    /// Those stretches reach the routine's own body.
    up_exit: bool,
    /// For an `if`'s `then` branch that has an `else`: the `else` block, where
    /// a check directly in the `then` branch has been evaluated (and was not
    /// taken).
    else_span: Option<PathSpan>,
    /// The statement being walked: its block and its place in it.
    at: Option<(BlockId, usize)>,
    /// Under a `with`: a bare name may be the `with` record's.
    in_with: bool,
}

impl Ctx {
    fn with(&self, extra: Vec<WhenPart>) -> Ctx {
        let mut c = self.clone();
        c.parts.extend(extra);
        c
    }

    /// This context for a block nested in statement `s` (ending at `s_end`):
    /// lifted out of (an `if` / `case` branch, a `begin .. end`, a
    /// `repeat` or `with` body: a statement there is on the path after `s`
    /// too) or not (a `while` / `for` / `foreach` body, which may run no
    /// time, a `try` or `asserterror` block, an `#if` arm).
    fn nested(&self, s_end: (u32, u32), lifted: bool, else_span: Option<PathSpan>) -> Ctx {
        let mut c = self.clone();
        c.else_span = else_span;
        if lifted {
            let mut up = Vec::with_capacity(self.up.len() + 1);
            up.push(PathSpan {
                from: s_end,
                to: self.block_end,
            });
            up.extend_from_slice(&self.up);
            c.up = up;
        } else {
            c.up = Vec::new();
            c.up_exit = false;
        }
        c
    }

    /// The `Confirm(...)` call whose `false` result leads here, if any.
    fn confirm_false(&self) -> Option<ExprId> {
        self.parts.iter().find_map(|p| match &p.atom {
            ConditionAtom::CallResult { negated: true, .. } if p.enclosing => p.confirm,
            _ => None,
        })
    }
}

/// What a name in the routine body refers to, in AL scope order.
enum NameRef<'a> {
    Parameter(Option<&'a str>),
    ReturnValue(Option<&'a str>),
    /// One declaration, which proves its text.
    Proven(&'a VarDecl),
    /// More than one declaration the routine can see, in scope order.
    Candidates(Vec<&'a VarDecl>),
    NotFound,
}

struct Walker<'a, 'c> {
    cx: &'c RuleInputs<'a>,
    drafts: Vec<RuleDraft>,
}

fn unquote(t: &str) -> &str {
    let t = t.trim();
    t.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(t)
}

/// The leading word of a type text (`Text[100]` → `Text`).
fn type_head(ty: &str) -> &str {
    ty.trim().split(['[', ' ']).next().unwrap_or("")
}

fn is_type(ty: Option<&str>, name: &str) -> bool {
    ty.is_some_and(|t| type_head(t).eq_fold_identifier(name))
}

/// A record variable as written, and its table when known.
type RecordRef = (String, Option<String>);

const FOUND_OPS: [&str; 6] = ["Get", "Find", "FindFirst", "FindLast", "FindSet", "IsEmpty"];

impl Walker<'_, '_> {
    fn ir(&self) -> &al_syntax::ir::Ir {
        &self.cx.file.ir
    }

    fn src(&self, e: ExprId) -> String {
        let o = &self.ir().expr(e).origin;
        self.cx
            .source
            .get(o.byte())
            .unwrap_or("")
            .trim()
            .to_string()
    }

    fn unparen(&self, mut e: ExprId) -> ExprId {
        while let ExprKind::Parenthesized(inner) = &self.ir().expr(e).kind {
            e = *inner;
        }
        e
    }

    /// The bare name of an identifier expression, unquoted.
    fn name_of(&self, e: ExprId) -> Option<String> {
        match &self.ir().expr(self.unparen(e)).kind {
            ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n) => {
                Some(super::scope::unescape_al_identifier(unquote(n)))
            }
            _ => None,
        }
    }

    /// `Some(table)` when `name` is a record variable. The implicit `Rec` of a
    /// table (or table extension) trigger has no declared table; it is the
    /// object's own table (or the one it extends).
    fn record_table(&self, name: &str) -> Option<Option<String>> {
        let table = self
            .cx
            .record_variables
            .iter()
            .find(|(n, _)| unquote(n).eq_fold_identifier(name))
            .map(|(_, t)| t.clone())?;
        // ENG-246: the implicit record by its row's name, never a declared `Rec` whose table did not resolve.
        if table.is_none()
            && self
                .cx
                .implicit_rec
                .is_some_and(|n| n.eq_fold_identifier(name))
        {
            let o = self.cx.object;
            let own = match o.kind {
                ObjectKind::Table => Some(o.name.clone()),
                ObjectKind::TableExtension => o.extends_target.clone(),
                _ => None,
            };
            return Some(own.map(|t| super::scope::unescape_al_identifier(unquote(&t))));
        }
        Some(table)
    }

    fn is_variable_or_param(&self, name: &str) -> bool {
        !matches!(self.lookup(name), NameRef::NotFound)
    }

    /// `R.F` with `R` a record variable, or a bare `F` that names a field of
    /// the table this trigger runs on (its implicit `Rec`):
    /// `(record variable, table, field)`.
    fn field_ref(&self, e: ExprId) -> Option<(String, Option<String>, String)> {
        let e = self.unparen(e);
        match &self.ir().expr(e).kind {
            ExprKind::Member { object, member, .. } => {
                let rv = self.name_of(*object)?;
                let table = self.record_table(&rv)?;
                Some((
                    rv,
                    table,
                    super::scope::unescape_al_identifier(unquote(member)),
                ))
            }
            ExprKind::Identifier(_) | ExprKind::QuotedIdentifier(_) => {
                let f = self.name_of(e)?;
                if !matches!(self.cx.object.kind, ObjectKind::Table)
                    || self.is_variable_or_param(&f)
                    || !self
                        .cx
                        .object
                        .fields
                        .iter()
                        .any(|d| d.name.eq_fold_identifier(&f))
                {
                    return None;
                }
                let rec = self.cx.implicit_rec?;
                let table = self.record_table(rec)?;
                Some((rec.to_string(), table, f))
            }
            _ => None,
        }
    }

    /// The index of a by-value `Boolean` parameter named by `e`.
    fn bool_param(&self, e: ExprId) -> Option<u32> {
        let n = self.name_of(e)?;
        let (i, p) = self
            .cx
            .routine
            .params
            .iter()
            .enumerate()
            .find(|(_, p)| unquote(&p.name).eq_fold_identifier(&n))?;
        (!p.by_ref && is_type(p.ty.as_deref(), "Boolean")).then_some(i as u32)
    }

    /// Round-4 literal routes: `V.IsX` / `V.IsX()` (no argument), `V` a
    /// by-value `Variant` parameter: (its index, the method folded).
    fn variant_test(&self, e: ExprId) -> Option<(u32, String)> {
        let e = self.unparen(e);
        let member_expr = match &self.ir().expr(e).kind {
            ExprKind::Call { function, args } if args.is_empty() => *function,
            ExprKind::Member { .. } => e,
            _ => return None,
        };
        let ExprKind::Member { object, member, .. } = &self.ir().expr(member_expr).kind else {
            return None;
        };
        let method = unquote(member).fold_identifier();
        if !method.starts_with("is") {
            return None;
        }
        let n = self.name_of(*object)?;
        let (i, p) = self
            .cx
            .routine
            .params
            .iter()
            .enumerate()
            .find(|(_, p)| unquote(&p.name).eq_fold_identifier(&n))?;
        (!p.by_ref && is_type(p.ty.as_deref(), "Variant")).then_some((i as u32, method))
    }

    fn is_empty_literal(&self, e: ExprId) -> bool {
        match &self.ir().expr(self.unparen(e)).kind {
            ExprKind::Literal(Literal::Text(raw)) => raw == "''",
            ExprKind::Literal(Literal::Int(v)) => v == "0",
            _ => false,
        }
    }

    fn bool_literal(&self, e: ExprId) -> Option<bool> {
        match &self.ir().expr(self.unparen(e)).kind {
            ExprKind::Literal(Literal::Bool(b)) => Some(*b),
            _ => None,
        }
    }

    /// `Confirm(...)` / `Dialog.Confirm(...)`, unless a declaration takes it
    /// (ENG-266: the resolver's verdict, never the spelling alone). ENG-382: nor
    /// when it is undecided (a user procedure may take it): only the platform's.
    fn is_confirm_call(&self, e: ExprId) -> bool {
        use crate::program::resolve::full::PlatformVerdict;
        let ExprKind::Call { function, .. } = &self.ir().expr(e).kind else {
            return false;
        };
        let b = self.cx.bindings;
        match &self.ir().expr(*function).kind {
            ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n) => {
                unquote(n).eq_fold_identifier("Confirm")
                    && b.bare_verdict(e) == PlatformVerdict::Platform
            }
            ExprKind::Member { object, member, .. } => {
                unquote(member).eq_fold_identifier("Confirm")
                    && self
                        .name_of(*object)
                        .is_some_and(|o| o.eq_fold_identifier("Dialog"))
                    && b.member_verdict(e) == PlatformVerdict::Platform
            }
            _ => false,
        }
    }

    /// `R.Get(...)`, `R.FindFirst`, ... with `R` a record variable.
    fn record_found(&self, e: ExprId) -> Option<(String, String)> {
        let member_e = match &self.ir().expr(e).kind {
            ExprKind::Call { function, .. } => *function,
            ExprKind::Member { .. } => e,
            _ => return None,
        };
        let ExprKind::Member { object, member, .. } = &self.ir().expr(member_e).kind else {
            return None;
        };
        let op = unquote(member);
        if !FOUND_OPS.iter().any(|f| op.eq_fold_identifier(f)) {
            return None;
        }
        let rv = self.name_of(*object)?;
        self.record_table(&rv)?;
        Some((rv, op.to_string()))
    }

    fn not_text(&self, e: ExprId, text: &str) -> String {
        match &self.ir().expr(e).kind {
            ExprKind::Identifier(_)
            | ExprKind::QuotedIdentifier(_)
            | ExprKind::Member { .. }
            | ExprKind::Call { .. }
            | ExprKind::Parenthesized(_) => format!("not {text}"),
            _ => format!("not ({text})"),
        }
    }

    fn part(&self, text: String, atom: ConditionAtom) -> WhenPart {
        WhenPart {
            text,
            atom,
            from_rule: None,
            enclosing: false,
            earlier: false,
            confirm: None,
        }
    }

    /// The parts of condition `e` (`negate`: of `not e`), split on top-level
    /// `and` (and, negated, on `or`).
    fn cond_parts(&self, e: ExprId, negate: bool) -> Vec<WhenPart> {
        let e = self.unparen(e);
        match (&self.ir().expr(e).kind, negate) {
            (
                ExprKind::Binary {
                    op: BinaryOp::And,
                    lhs,
                    rhs,
                },
                false,
            )
            | (
                ExprKind::Binary {
                    op: BinaryOp::Or,
                    lhs,
                    rhs,
                },
                true,
            ) => {
                let mut v = self.cond_parts(*lhs, negate);
                v.extend(self.cond_parts(*rhs, negate));
                v
            }
            (
                ExprKind::Unary {
                    op: UnaryOp::Not,
                    operand,
                },
                n,
            ) => self.cond_parts(*operand, !n),
            _ => vec![self.atom(e, negate)],
        }
    }

    /// One atom: `e` (`neg`: `not e`).
    fn atom(&self, e: ExprId, neg: bool) -> WhenPart {
        let written = self.src(e);
        let is_or = matches!(
            self.ir().expr(e).kind,
            ExprKind::Binary {
                op: BinaryOp::Or | BinaryOp::Xor,
                ..
            }
        );
        let text = if neg {
            self.not_text(e, &written)
        } else if is_or {
            // Joined with " and ", an `or` keeps its own grouping.
            format!("({written})")
        } else {
            written.clone()
        };
        let mut confirm = None;
        let atom = match &self.ir().expr(e).kind {
            ExprKind::Binary { op, lhs, rhs } if CmpOp::of(*op).is_some() => {
                let op = CmpOp::of(*op).expect("a comparison");
                if let Some((record_var, table, field)) = self.field_ref(*lhs) {
                    if self.is_empty_literal(*rhs) && matches!(op, CmpOp::Eq | CmpOp::Ne) {
                        Some(ConditionAtom::FieldEmpty {
                            record_var,
                            table,
                            field,
                            negated: (op == CmpOp::Ne) != neg,
                        })
                    } else {
                        Some(ConditionAtom::FieldCompare {
                            record_var,
                            table,
                            field,
                            op: if neg { op.inverse() } else { op },
                            value: self.src(*rhs),
                        })
                    }
                } else if let (Some(index), Some(b), CmpOp::Eq | CmpOp::Ne) =
                    (self.bool_param(*lhs), self.bool_literal(*rhs), op)
                {
                    Some(ConditionAtom::ParamBool {
                        index,
                        value: (b != (op == CmpOp::Ne)) != neg,
                    })
                } else {
                    None
                }
            }
            ExprKind::Identifier(_) | ExprKind::QuotedIdentifier(_) => self
                .bool_param(e)
                .map(|index| ConditionAtom::ParamBool { index, value: !neg }),
            ExprKind::Call { .. } | ExprKind::Member { .. } => {
                if let Some((index, method)) = self.variant_test(e) {
                    Some(ConditionAtom::ParamVariantTest {
                        index,
                        method,
                        negated: neg,
                    })
                } else if let Some((record_var, op)) = self.record_found(e) {
                    Some(ConditionAtom::RecordFound {
                        record_var,
                        op,
                        negated: neg,
                    })
                } else if matches!(self.ir().expr(e).kind, ExprKind::Call { .. }) {
                    if self.is_confirm_call(e) {
                        confirm = Some(e);
                    }
                    Some(ConditionAtom::CallResult {
                        callee_text: written,
                        negated: neg,
                    })
                } else {
                    None
                }
            }
            _ => None,
        };
        let atom = atom.unwrap_or_else(|| ConditionAtom::Other {
            text: text.clone(),
            anchor: (self.cx.anchor)(&self.ir().expr(e).origin),
        });
        WhenPart {
            confirm,
            ..self.part(text, atom)
        }
    }

    /// The parts of one `case` arm.
    fn arm_parts(&self, scrutinee: ExprId, patterns: &[ExprId]) -> Vec<WhenPart> {
        let s = self.unparen(scrutinee);
        if let (Some(b), [p]) = (self.bool_literal(s), patterns) {
            // `case true of Cond: ...`: the pattern is the condition.
            return self.cond_parts(*p, !b);
        }
        let s_text = self.src(s);
        let values: Vec<String> = patterns.iter().map(|p| self.src(*p)).collect();
        if let [p] = patterns
            && !matches!(self.ir().expr(*p).kind, ExprKind::RangeExpr { .. })
            && let Some((record_var, table, field)) = self.field_ref(s)
        {
            let text = format!("{s_text} = {}", values[0]);
            let atom = if self.is_empty_literal(*p) {
                ConditionAtom::FieldEmpty {
                    record_var,
                    table,
                    field,
                    negated: false,
                }
            } else {
                ConditionAtom::FieldCompare {
                    record_var,
                    table,
                    field,
                    op: CmpOp::Eq,
                    value: values[0].clone(),
                }
            };
            return vec![self.part(text, atom)];
        }
        let text = match values.as_slice() {
            [v] if !matches!(self.ir().expr(patterns[0]).kind, ExprKind::RangeExpr { .. }) => {
                format!("{s_text} = {v}")
            }
            _ => format!("{s_text} in [{}]", values.join(", ")),
        };
        let anchor = (self.cx.anchor)(&self.ir().expr(s).origin);
        vec![self.part(text.clone(), ConditionAtom::Other { text, anchor })]
    }

    /// The parts of a `case`'s `else` arm.
    fn case_else_parts(&self, scrutinee: ExprId, arms: &[Vec<ExprId>]) -> Vec<WhenPart> {
        let s = self.unparen(scrutinee);
        if let Some(b) = self.bool_literal(s) {
            // `case true of A: ..; B: ..; else`: none of the conditions holds.
            return arms
                .iter()
                .flatten()
                .flat_map(|p| self.cond_parts(*p, b))
                .collect();
        }
        let scrutinee = self.src(s);
        let values: Vec<String> = arms.iter().flatten().map(|p| self.src(*p)).collect();
        let text = format!("{scrutinee} not in [{}]", values.join(", "));
        vec![self.part(text, ConditionAtom::NoneOf { scrutinee, values })]
    }

    /// An IR origin as a stretch of the model's anchor coordinates.
    fn span(&self, o: &Origin) -> PathSpan {
        let a = (self.cx.anchor)(o);
        PathSpan {
            from: (a.start_line, a.start_column),
            to: (a.end_line, a.end_column),
        }
    }

    /// The one statement of `b`, through `begin .. end` wrappers.
    fn single_stmt(&self, b: BlockId) -> Option<StmtId> {
        match self.ir().block(b).items.as_slice() {
            [BlockItem::Stmt(s)] => match &self.ir().stmt(*s).kind {
                StmtKind::Block(inner) => self.single_stmt(*inner),
                _ => Some(*s),
            },
            _ => None,
        }
    }

    fn block(&mut self, b: BlockId, ctx: &Ctx, owner_row: Option<u32>) {
        let items: Vec<(Option<StmtId>, Vec<BlockId>)> = self
            .ir()
            .block(b)
            .items
            .iter()
            .map(|it| match it {
                BlockItem::Stmt(s) => (Some(*s), Vec::new()),
                BlockItem::Preproc(g) => (None, g.branches.clone()),
            })
            .collect();
        let single = items.len() == 1;
        // The parts earlier statements of this block add (`not C`).
        let mut cur = ctx.clone();
        cur.block_end = self.span(&self.ir().block(b).origin).to;
        for (i, (stmt, branches)) in items.into_iter().enumerate() {
            cur.at = Some((b, i));
            let Some(s) = stmt else {
                // Each `#if` arm is walked on its own; nothing flows out of it.
                let arm = cur.nested(cur.block_end, false, None);
                for br in branches {
                    self.block(br, &arm, None);
                }
                continue;
            };
            let first = self.drafts.len();
            self.stmt(s, &cur, if single { owner_row } else { None });
            let added = self.drafts.len() - first;
            cur.parts.extend(self.after(s, first, added));
        }
    }

    /// What statement `s` adds for the statements after it in its block:
    /// `if C then exit;` adds `not C` (the early-exit rule `param_guard`
    /// applies to effects); `if C then <check>;` adds `not C`, kept only when
    /// that check stops (settled in [`settle_rules`]).
    fn after(&self, s: StmtId, first: usize, added: usize) -> Vec<WhenPart> {
        let StmtKind::If {
            cond,
            then_block,
            else_block: None,
        } = &self.ir().stmt(s).kind
        else {
            return Vec::new();
        };
        let Some(only) = self.single_stmt(*then_block) else {
            return Vec::new();
        };
        let from_rule = match &self.ir().stmt(only).kind {
            StmtKind::Exit(_) => None,
            StmtKind::Call(e) if added == 1 && self.check_kind(*e).is_some() => Some(first),
            _ => return Vec::new(),
        };
        self.cond_parts(*cond, true)
            .into_iter()
            .map(|p| WhenPart {
                from_rule,
                // An earlier check's `not C`, not an early exit's: an exit
                // returns to the caller, so its `not C` is a real
                // precondition of the rule.
                earlier: from_rule.is_some(),
                ..p
            })
            .collect()
    }

    fn stmt(&mut self, s: StmtId, ctx: &Ctx, owner_row: Option<u32>) {
        let stmt = self.ir().stmt(s);
        let row = stmt.origin.start.row;
        let s_end = self.span(&stmt.origin).to;
        // A nested block lifted out of (`lifted`) or not; see `Ctx::nested`.
        let lifted = || ctx.nested(s_end, true, None);
        let kept = || ctx.nested(s_end, false, None);
        match &stmt.kind {
            StmtKind::Call(e) => self.check(s, *e, ctx, owner_row),
            StmtKind::If {
                cond,
                then_block,
                else_block,
            } => {
                let (cond, then_block, else_block) = (*cond, *then_block, *else_block);
                let enclosing = |v: Vec<WhenPart>| -> Vec<WhenPart> {
                    v.into_iter()
                        .map(|p| WhenPart {
                            enclosing: true,
                            ..p
                        })
                        .collect()
                };
                let else_span = else_block.map(|e| self.span(&self.ir().block(e).origin));
                let then_ctx = ctx
                    .nested(s_end, true, else_span)
                    .with(enclosing(self.cond_parts(cond, false)));
                self.block(then_block, &then_ctx, Some(row));
                if let Some(e) = else_block {
                    let else_ctx = lifted().with(enclosing(self.cond_parts(cond, true)));
                    self.block(e, &else_ctx, Some(row));
                }
            }
            StmtKind::Case {
                scrutinee,
                branches,
                else_block,
            } => {
                let scrutinee = *scrutinee;
                let arms: Vec<(Vec<ExprId>, BlockId)> = branches
                    .iter()
                    .map(|b| (b.patterns.clone(), b.body))
                    .collect();
                let else_block = *else_block;
                for (patterns, body) in &arms {
                    let parts = self.arm_parts(scrutinee, patterns);
                    self.block(*body, &lifted().with(parts), None);
                }
                if let Some(e) = else_block {
                    let pats: Vec<Vec<ExprId>> = arms.iter().map(|(p, _)| p.clone()).collect();
                    let parts = self.case_else_parts(scrutinee, &pats);
                    self.block(e, &lifted().with(parts), None);
                }
            }
            StmtKind::While { cond, body } => {
                let (cond, body) = (*cond, *body);
                let parts = self.cond_parts(cond, false);
                self.block(body, &kept().with(parts), None);
            }
            // A `repeat` body runs at least once; a `with` body once.
            StmtKind::Repeat { body, .. } => {
                let body = *body;
                self.block(body, &lifted(), None);
            }
            StmtKind::With { body, .. } => {
                let mut inner = lifted();
                inner.in_with = true;
                self.block(*body, &inner, None);
            }
            StmtKind::For { body, .. } | StmtKind::Foreach { body, .. } => {
                let body = *body;
                self.block(body, &kept(), None);
            }
            StmtKind::Try { body, catch_block } => {
                let (body, catch_block) = (*body, *catch_block);
                self.block(body, &kept(), None);
                if let Some(c) = catch_block {
                    self.block(c, &kept(), None);
                }
            }
            StmtKind::AssertError(b) => {
                let b = *b;
                let mut c = kept();
                c.asserterror = true;
                self.block(b, &c, None);
            }
            StmtKind::Block(b) => {
                let b = *b;
                // `begin .. end`: transparent, a check directly in it keeps
                // the `else` of the branch it is.
                let inner = ctx.nested(s_end, true, ctx.else_span);
                self.block(b, &inner, owner_row);
            }
            StmtKind::Exit(_) => {
                if let Some(confirm) = ctx.confirm_false() {
                    let message = self.confirm_message(confirm);
                    self.push(
                        RuleKind::ConfirmExit,
                        s,
                        ctx,
                        owner_row,
                        Vec::new(),
                        message,
                        None,
                    );
                }
            }
            StmtKind::Assignment { .. }
            | StmtKind::Break
            | StmtKind::Continue
            | StmtKind::Unknown => {}
        }
    }

    fn confirm_message(&self, confirm: ExprId) -> Option<RuleMessage> {
        let ExprKind::Call { args, .. } = &self.ir().expr(confirm).kind else {
            return None;
        };
        let (first, rest) = args.split_first()?;
        // `Confirm(Question, Default, Value1, ...)`: the default is not a
        // placeholder value.
        Some(self.text_message(*first, rest.get(1..).unwrap_or(&[])))
    }

    /// The kind of check a call expression is, with its record variable (for
    /// `TestField` / `FieldError`).
    fn check_kind(&self, e: ExprId) -> Option<(RuleKind, Option<RecordRef>)> {
        let ExprKind::Call { function, .. } = &self.ir().expr(e).kind else {
            return None;
        };
        let builtin = |m: &str| {
            if m.eq_fold_identifier("TestField") {
                Some(RuleKind::TestField)
            } else if m.eq_fold_identifier("FieldError") {
                Some(RuleKind::FieldError)
            } else {
                None
            }
        };
        match &self.ir().expr(*function).kind {
            ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n) => {
                let n = unquote(n);
                if n.eq_fold_identifier("Error") {
                    return Some((RuleKind::Error, None));
                }
                // A bare `TestField(F)` in a table runs on its implicit `Rec`.
                let kind = builtin(n)?;
                if !matches!(
                    self.cx.object.kind,
                    ObjectKind::Table | ObjectKind::TableExtension
                ) {
                    return None;
                }
                let rec = self.cx.implicit_rec?;
                let table = self.record_table(rec)?;
                Some((kind, Some((rec.to_string(), table))))
            }
            ExprKind::Member { object, member, .. } => {
                let kind = builtin(unquote(member))?;
                let rv = self.name_of(*object)?;
                let table = self.record_table(&rv)?;
                Some((kind, Some((rv, table))))
            }
            _ => None,
        }
    }

    fn is_error_info(&self, e: ExprId) -> bool {
        let Some(n) = self.name_of(e) else {
            return false;
        };
        match self.lookup(&n) {
            NameRef::Parameter(ty) | NameRef::ReturnValue(ty) => is_type(ty, "ErrorInfo"),
            NameRef::Proven(v) => is_type(v.ty.as_deref(), "ErrorInfo"),
            NameRef::Candidates(vs) => vs.iter().all(|v| is_type(v.ty.as_deref(), "ErrorInfo")),
            NameRef::NotFound => false,
        }
    }

    /// Statement `s` is the call `e`: a draft when it is a check.
    fn check(&mut self, s: StmtId, e: ExprId, ctx: &Ctx, owner_row: Option<u32>) {
        let Some((kind, record)) = self.check_kind(e) else {
            return;
        };
        let ExprKind::Call { args, .. } = &self.ir().expr(e).kind else {
            return;
        };
        let args = args.clone();
        let mut stops = ctx.asserterror.then(|| Stops::MayNotStop {
            reason: REASON_ASSERTERROR.to_string(),
        });
        let mut own = Vec::new();
        let mut link = None;
        let (kind, message) = match kind {
            RuleKind::Error => {
                let message = args
                    .split_first()
                    .map(|(m, rest)| self.text_message(*m, rest));
                // ENG-80 (spec §4.1): the one reading the CFN and the unreachable
                // marks use. No reading: the call binds to a procedure named `Error`.
                let reason = match self.cx.error_readings.get(&e) {
                    Some(ErrorReading::Terminates) => None,
                    Some(ErrorReading::MayRaise(Unproven::Text))
                        if message
                            .as_ref()
                            .is_some_and(|m| m.source == MessageSource::ErrorInfo) =>
                    {
                        Some(REASON_ERROR_INFO)
                    }
                    Some(ErrorReading::MayRaise(Unproven::Text)) => Some(REASON_UNPROVEN_TEXT),
                    Some(ErrorReading::MayRaise(Unproven::BuildVarying)) => {
                        Some(REASON_BUILD_VARYING)
                    }
                    Some(ErrorReading::MayRaise(Unproven::Binding)) | None => {
                        Some(REASON_OWN_ERROR)
                    }
                };
                if let (None, Some(reason)) = (&stops, reason) {
                    stops = Some(Stops::MayNotStop {
                        reason: reason.to_string(),
                    });
                }
                let kind = if ctx.confirm_false().is_some() {
                    RuleKind::ConfirmError
                } else {
                    RuleKind::Error
                };
                (kind, message)
            }
            RuleKind::TestField | RuleKind::FieldError => {
                let (record_var, table) = record.expect("a record check");
                let Some((field_e, rest)) = args.split_first() else {
                    return;
                };
                let field = self.name_of(*field_e).unwrap_or_else(|| self.src(*field_e));
                // As written: `R.F` for `R.TestField(F)`, `F` for a bare
                // `TestField(F)` on the implicit `Rec`.
                let bare = matches!(
                    &self.ir().expr(e).kind,
                    ExprKind::Call { function, .. } if !matches!(
                        self.ir().expr(*function).kind,
                        ExprKind::Member { .. }
                    )
                );
                let named = self.named_field(*field_e, &record_var);
                let r_text = match &named {
                    _ if bare => self.src(*field_e),
                    // `C.TestField(C.F)`: the record once.
                    Some(f) => format!("{record_var}.{f}"),
                    None => format!("{record_var}.{}", self.src(*field_e)),
                };
                if kind == RuleKind::TestField {
                    link = named.and_then(|f| self.link(ctx, e, &record_var, &f));
                }
                // A trailing ErrorInfo (`TestField(F, ErrInfo)`, `TestField(F, V,
                // ErrInfo)`, `FieldError(F, ErrInfo)`) may not stop.
                let error_info = rest.last().is_some_and(|x| self.is_error_info(*x));
                let rest: &[ExprId] = if error_info {
                    &rest[..rest.len() - 1]
                } else {
                    rest
                };
                let message = if error_info {
                    if stops.is_none() {
                        stops = Some(Stops::MayNotStop {
                            reason: REASON_ERROR_INFO.to_string(),
                        });
                    }
                    RuleMessage {
                        source: MessageSource::ErrorInfo,
                        text: None,
                        args: Vec::new(),
                        label_comment: None,
                        candidates: Vec::new(),
                    }
                } else if kind == RuleKind::FieldError
                    && let Some((m, more)) = rest.split_first()
                {
                    self.text_message(*m, more)
                } else {
                    RuleMessage {
                        source: MessageSource::Platform,
                        text: None,
                        args: Vec::new(),
                        label_comment: None,
                        candidates: Vec::new(),
                    }
                };
                if kind == RuleKind::TestField {
                    own.push(match rest.first() {
                        None => self.part(
                            format!("{r_text} is empty"),
                            ConditionAtom::FieldEmpty {
                                record_var,
                                table,
                                field,
                                negated: false,
                            },
                        ),
                        Some(v) => self.part(
                            format!("{r_text} <> {}", self.src(*v)),
                            ConditionAtom::FieldCompare {
                                record_var,
                                table,
                                field,
                                op: CmpOp::Ne,
                                value: self.src(*v),
                            },
                        ),
                    });
                }
                (kind, Some(message))
            }
            RuleKind::ConfirmError | RuleKind::ConfirmExit => unreachable!("not a call kind"),
        };
        self.push(kind, s, ctx, owner_row, own, message, stops);
        if let Some(d) = self.drafts.last_mut() {
            d.link = link;
        }
    }

    /// The field `F`, as written, of the argument `C.F` or `this.C.F` in `C.TestField(..)`. `None` for any other
    /// argument: a bare `F`, or `D.F` under `with D`.
    fn named_field(&self, arg: ExprId, record: &str) -> Option<String> {
        let ExprKind::Member { object, member, .. } = &self.ir().expr(self.unparen(arg)).kind
        else {
            return None;
        };
        let name = match &self.ir().expr(self.unparen(*object)).kind {
            ExprKind::Member { object, member, .. }
                if self.name_of(*object)?.eq_fold_identifier("this") =>
            {
                super::scope::unescape_al_identifier(unquote(member))
            }
            _ => self.name_of(*object)?,
        };
        name.eq_fold_identifier(record).then(|| member.clone())
    }

    /// The [`RuleLink`] of the check `check` at `ctx.at` on `record.field`. `None` where anything is open: under a
    /// condition or a `with`, and in a routine with an `#if`.
    fn link(&self, ctx: &Ctx, check: ExprId, record: &str, field: &str) -> Option<Box<RuleLink>> {
        let bindings = self.cx.bindings;
        let text = self.cx.source.get(self.cx.routine.origin.byte());
        if ctx.in_with
            || ctx.parts.iter().any(|p| !p.earlier)
            // The tree keeps one arm of an `#if` inside a statement.
            || text.is_none_or(has_conditional_directive)
            || !bindings.resolved
            // The table's own procedure `TestField`.
            || bindings.table_procedure.contains_key(&check)
            || !self.is_own_record(record)
        {
            return None;
        }
        let (block, at) = ctx.at?;
        let BlockItem::Stmt(next) = self.ir().block(block).items.get(at + 1)? else {
            return None;
        };
        let next = self.ir().stmt(*next);
        let StmtKind::Assignment { target, value, .. } = &next.kind else {
            return None;
        };
        // `this.C.F` is a global's; a bare `F` is the table's own row, never a parameter `Rec`'s.
        let same_record = match &self.ir().expr(*target).kind {
            ExprKind::Member { object, .. } => {
                (self.name_of(*object)).is_some_and(|n| n.eq_fold_identifier(record))
            }
            _ => !self.is_variable_or_param(record),
        };
        let mut reads = Vec::new();
        if !same_record || !self.no_call(*value, &mut reads) {
            return None;
        }
        Some(Box::new(RuleLink {
            field: super::scope::unescape_al_identifier(unquote(field)),
            write: self.span(&next.origin),
            reads,
        }))
    }

    /// Whether `name` is a parameter, the return value or a local. A field or a procedure of the object's record may
    /// come before any other variable, never before one of these (alc 18.0.41).
    fn in_routine(&self, name: &str) -> bool {
        match self.lookup(name) {
            NameRef::Parameter(_) | NameRef::ReturnValue(_) => true,
            NameRef::Proven(v) => self.cx.routine.locals.iter().any(|l| std::ptr::eq(l, v)),
            NameRef::Candidates(_) | NameRef::NotFound => false,
        }
    }

    /// Whether `name` is a record variable of the routine ([`Self::in_routine`]), or a table's own `Rec`.
    fn is_own_record(&self, name: &str) -> bool {
        let table_rec = || {
            matches!(
                self.cx.object.kind,
                ObjectKind::Table | ObjectKind::TableExtension
            ) && (self.cx.implicit_rec).is_some_and(|n| n.eq_fold_identifier(name))
                && !self.is_variable_or_param(name)
        };
        self.record_table(name).is_some() && (self.in_routine(name) || table_rec())
    }

    /// Whether evaluating `e` runs no code: a list of the shapes that surely run none. `reads` gets each member,
    /// which has to be a field for that.
    fn no_call(&self, e: ExprId, reads: &mut Vec<(String, String)>) -> bool {
        let b = self.cx.bindings;
        let kind = &self.ir().expr(e).kind;
        // ENG-1379: no table declares the platform's fields, so they stand among the unsure reads.
        let platform = matches!(kind, ExprKind::Member { member, .. }
            if (SYSTEM_FIELDS.iter()).any(|f| unquote(member).eq_fold_identifier(f.0)));
        if b.parenless.contains(&e)
            || b.table_procedure.contains_key(&e)
            || b.unsure_reads.contains(&e) && !platform
        {
            return false;
        }
        match kind {
            ExprKind::Literal(_) | ExprKind::DatabaseReference(..) => true,
            ExprKind::Parenthesized(x) | ExprKind::Unary { operand: x, .. } => {
                self.no_call(*x, reads)
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                self.no_call(*lhs, reads) && self.no_call(*rhs, reads)
            }
            ExprKind::Identifier(_) | ExprKind::QuotedIdentifier(_) => {
                self.name_of(e).is_some_and(|n| self.in_routine(&n))
            }
            ExprKind::Member { object, member, .. } => {
                let Some(n) = self.name_of(*object).filter(|n| self.is_own_record(n)) else {
                    return false;
                };
                reads.push((n, super::scope::unescape_al_identifier(unquote(member))));
                true
            }
            _ => false,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        kind: RuleKind,
        s: StmtId,
        ctx: &Ctx,
        owner_row: Option<u32>,
        own: Vec<WhenPart>,
        message: Option<RuleMessage>,
        stops: Option<Stops>,
    ) {
        let origin = &self.ir().stmt(s).origin;
        let mut parts = ctx.parts.clone();
        // On the path after the check in its own block, in the `else` of the
        // branch it is directly in, and wherever its statement lifts to. The
        // `else` counts only for a check with no condition of its own (an
        // `Error`, a `FieldError`, a `Confirm` exit): its condition is the
        // branch's, evaluated there. A `TestField`'s own condition is not.
        let mut on_path = vec![PathSpan {
            from: self.span(origin).to,
            to: ctx.block_end,
        }];
        if own.is_empty() {
            on_path.extend(ctx.else_span);
        }
        on_path.extend_from_slice(&ctx.up);
        parts.extend(own);
        let draft = RuleDraft {
            on_path,
            at_exit: ctx.up_exit,
            id: format!(
                "{}/rule{}",
                self.cx.routine_id,
                self.cx.rule_base as usize + self.drafts.len()
            ),
            kind,
            anchor: (self.cx.anchor)(origin),
            comment: self.comment(origin.start.row, origin.end.row, owner_row),
            message,
            stops,
            parts,
            link: None,
        };
        self.drafts.push(draft);
    }

    /// The check's comment: a trailing `//` on its first or last line (or on
    /// its `if`'s line), else the own-line `//` run directly above it (or above
    /// its `if`).
    fn comment(&self, start: u32, end: u32, owner_row: Option<u32>) -> Option<String> {
        let comments = &self.cx.file.comments;
        let strip = |t: &str| -> String {
            let t = t
                .strip_prefix("///")
                .or_else(|| t.strip_prefix("//"))
                .unwrap_or(t);
            t.strip_prefix(' ').unwrap_or(t).trim_end().to_string()
        };
        let rows = [Some(end), Some(start), owner_row];
        if let Some(c) = comments
            .iter()
            .find(|c| !c.block && !c.own_line && rows.contains(&Some(c.origin.start.row)))
        {
            return Some(strip(&c.text));
        }
        let above = |row: u32| -> Option<String> {
            let mut lines = Vec::new();
            let mut r = row;
            while r > 0 {
                r -= 1;
                let Some(c) = comments
                    .iter()
                    .find(|c| !c.block && c.own_line && c.origin.start.row == r)
                else {
                    break;
                };
                lines.push(strip(&c.text));
            }
            lines.reverse();
            (!lines.is_empty()).then(|| lines.join("\n"))
        };
        above(start).or_else(|| owner_row.filter(|r| *r != start).and_then(above))
    }

    /// The declaration a bare name means, in AL scope order (params, the named
    /// return value, locals, globals: [`scope_tier`], shared with #288). The
    /// G52 rule decides whether it proves its text: a local only when it is
    /// declared once and no global has the name; a global only when it is
    /// declared once. Either only when the lowerer read every level that could
    /// declare it in full (`Ir::locals_complete` / `globals_complete`, ENG-80).
    fn lookup(&self, name: &str) -> NameRef<'_> {
        let r = self.cx.routine;
        let (locals_complete, globals_complete) = r.body.map_or((false, false), |b| {
            (
                self.cx.file.ir.locals_complete(b),
                self.cx.file.ir.globals_complete(b),
            )
        });
        let param = r
            .params
            .iter()
            .find(|p| unquote(&p.name).eq_fold_identifier(name));
        let is_return = r
            .return_name()
            .is_some_and(|n| unquote(n).eq_fold_identifier(name));
        let locals: Vec<&VarDecl> = r
            .locals
            .iter()
            .filter(|v| unquote(&v.name).eq_fold_identifier(name))
            .collect();
        let globals: Vec<&VarDecl> = self
            .cx
            .object
            .globals
            .iter()
            .filter(|v| unquote(&v.name).eq_fold_identifier(name))
            .collect();
        match scope_tier(
            param.is_some(),
            is_return,
            !locals.is_empty(),
            !globals.is_empty(),
        ) {
            Some(ScopeTier::Parameter) => NameRef::Parameter(param.and_then(|p| p.ty.as_deref())),
            Some(ScopeTier::ReturnValue) => NameRef::ReturnValue(r.return_type.as_deref()),
            // A declaration under a `#if` exists only in some builds (ENG-80, sol review).
            Some(ScopeTier::Local) => {
                if locals.len() == 1
                    && globals.is_empty()
                    && locals_complete
                    && self
                        .cx
                        .file
                        .ir
                        .var_wrappers_from(&locals[0].origin, &self.cx.routine.origin)
                        .next()
                        .is_none()
                {
                    NameRef::Proven(locals[0])
                } else {
                    NameRef::Candidates(locals.into_iter().chain(globals).collect())
                }
            }
            // ENG-80: a global proves its text only when no level that could
            // declare the name in another build was read in part.
            Some(ScopeTier::Global) => {
                if globals.len() == 1
                    && locals_complete
                    && globals_complete
                    && self
                        .cx
                        .file
                        .ir
                        .var_wrappers_from(&globals[0].origin, &self.cx.routine.origin)
                        .next()
                        .is_none()
                {
                    NameRef::Proven(globals[0])
                } else {
                    NameRef::Candidates(globals)
                }
            }
            None => NameRef::NotFound,
        }
    }

    /// The message whose text expression is `first`, with further arguments
    /// `rest`.
    fn text_message(&self, first: ExprId, rest: &[ExprId]) -> RuleMessage {
        let args: Vec<String> = rest.iter().map(|a| self.src(*a)).collect();
        let mut m = RuleMessage {
            source: MessageSource::Dynamic,
            text: None,
            args,
            label_comment: None,
            candidates: Vec::new(),
        };
        let first = self.unparen(first);
        match &self.ir().expr(first).kind {
            ExprKind::Literal(Literal::Text(raw)) => {
                m.source = MessageSource::Literal;
                m.text = al_syntax::ir::al_string_literal_text(raw);
            }
            ExprKind::Identifier(_) | ExprKind::QuotedIdentifier(_) => {
                let name = self.name_of(first).expect("an identifier");
                match self.lookup(&name) {
                    NameRef::Parameter(ty) | NameRef::ReturnValue(ty) => {
                        if is_type(ty, "ErrorInfo") {
                            m.source = MessageSource::ErrorInfo;
                        }
                    }
                    NameRef::Proven(v) => self.declared_message(v, &mut m),
                    NameRef::Candidates(vs) => {
                        m.candidates = vs
                            .iter()
                            .filter_map(|v| v.label.as_ref().and_then(|l| l.text.clone()))
                            .collect();
                    }
                    NameRef::NotFound => {}
                }
            }
            ExprKind::Call { function, args } => {
                let is_strsubstno = self
                    .name_of(*function)
                    .is_some_and(|f| f.eq_fold_identifier("StrSubstNo"));
                if is_strsubstno && let Some((inner, inner_rest)) = args.split_first() {
                    let mut inner = self.text_message(*inner, inner_rest);
                    inner.args.extend(m.args);
                    return inner;
                }
            }
            _ => {}
        }
        m
    }

    /// The message of a variable with one declaration: a label's or a
    /// `TextConst`'s text, or an `ErrorInfo` (with its text when the routine
    /// sets it exactly once).
    fn declared_message(&self, v: &VarDecl, m: &mut RuleMessage) {
        let name = unquote(&v.name).to_string();
        if let Some(l) = &v.label {
            m.source = if is_type(v.ty.as_deref(), "TextConst") {
                MessageSource::TextConst { var: name }
            } else {
                MessageSource::Label { var: name }
            };
            m.text = l.text.clone();
            m.label_comment = l.comment.clone();
        } else if is_type(v.ty.as_deref(), "ErrorInfo") {
            m.source = MessageSource::ErrorInfo;
            if let Some(set) = self.error_info_message(&name) {
                m.text = set.text;
                m.args = set.args;
                m.label_comment = set.label_comment;
            }
        }
    }

    /// The message an `ErrorInfo` variable is given in this routine, when it
    /// is given exactly one: `EI.Message(X)` or `EI := ErrorInfo.Create(X, ..)`.
    fn error_info_message(&self, var: &str) -> Option<RuleMessage> {
        let body = self.cx.routine.body?;
        let mut found: Vec<ExprId> = Vec::new();
        self.each_stmt(body, &mut |w, s| match &w.ir().stmt(s).kind {
            StmtKind::Call(e) => {
                if let ExprKind::Call { function, args } = &w.ir().expr(*e).kind
                    && let ExprKind::Member { object, member, .. } = &w.ir().expr(*function).kind
                    && unquote(member).eq_fold_identifier("Message")
                    && w.name_of(*object)
                        .is_some_and(|o| o.eq_fold_identifier(var))
                    && let [a] = args.as_slice()
                {
                    found.push(*a);
                }
            }
            StmtKind::Assignment { target, value, .. } => {
                if w.name_of(*target)
                    .is_some_and(|t| t.eq_fold_identifier(var))
                    && let ExprKind::Call { function, args } = &w.ir().expr(*value).kind
                    && let ExprKind::Member { object, member, .. } = &w.ir().expr(*function).kind
                    && unquote(member).eq_fold_identifier("Create")
                    && w.name_of(*object)
                        .is_some_and(|o| o.eq_fold_identifier("ErrorInfo"))
                    && let Some(a) = args.first()
                {
                    found.push(*a);
                }
            }
            _ => {}
        });
        match found.as_slice() {
            [a] => Some(self.text_message(*a, &[])),
            _ => None,
        }
    }

    /// Every statement under block `b`, in source order.
    fn each_stmt(&self, b: BlockId, f: &mut dyn FnMut(&Self, StmtId)) {
        for it in &self.ir().block(b).items {
            match it {
                BlockItem::Stmt(s) => {
                    f(self, *s);
                    for inner in self.child_blocks(*s) {
                        self.each_stmt(inner, f);
                    }
                }
                BlockItem::Preproc(g) => {
                    for br in &g.branches {
                        self.each_stmt(*br, f);
                    }
                }
            }
        }
    }

    fn child_blocks(&self, s: StmtId) -> Vec<BlockId> {
        match &self.ir().stmt(s).kind {
            StmtKind::If {
                then_block,
                else_block,
                ..
            } => std::iter::once(*then_block).chain(*else_block).collect(),
            StmtKind::Case {
                branches,
                else_block,
                ..
            } => branches.iter().map(|b| b.body).chain(*else_block).collect(),
            StmtKind::While { body, .. }
            | StmtKind::Repeat { body, .. }
            | StmtKind::For { body, .. }
            | StmtKind::Foreach { body, .. }
            | StmtKind::With { body, .. }
            | StmtKind::AssertError(body)
            | StmtKind::Block(body) => vec![*body],
            StmtKind::Try { body, catch_block } => {
                std::iter::once(*body).chain(*catch_block).collect()
            }
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod eng382_tests {
    use super::*;
    use crate::program::resolve::full::{FileBindings, PlatformVerdict};

    /// ENG-382 (design §3.2): `if not Confirm('q') then exit;` is a `ConfirmExit` rule only
    /// when the resolver binds `Confirm` to the platform. Undecided (it may be a user
    /// procedure): no confirm rule; the `exit` stays a plain exit.
    #[test]
    fn an_undecided_confirm_makes_no_confirm_rule() {
        const SRC: &str = "codeunit 50100 C\n{\n    procedure P()\n    begin\n        if not Confirm('q') then\n            exit;\n    end;\n}\n";
        let f = al_syntax::parse(SRC);
        let confirm =
            f.ir.iter_stmts()
                .find_map(|s| match s.kind {
                    StmtKind::If { cond, .. } => match f.ir.expr(cond).kind {
                        ExprKind::Unary { operand, .. } => Some(operand),
                        _ => None,
                    },
                    _ => None,
                })
                .expect("precondition: the Confirm call");
        let o = &f.objects[0];
        let r = &o.routines[0];
        let anchor = |_: &Origin| PAnchor {
            source_unit_id: "u".into(),
            start_line: 0,
            start_column: 0,
            end_line: 0,
            end_column: 0,
            syntax_kind: "t".into(),
        };
        let kinds = |v: PlatformVerdict| -> Vec<RuleKind> {
            let mut b = FileBindings {
                resolved: true,
                ..Default::default()
            };
            b.bare.insert(confirm, v);
            let readings = std::collections::HashMap::new();
            build_rule_drafts(&RuleInputs {
                file: &f,
                object: o,
                routine: r,
                routine_id: "id",
                source: SRC,
                error_readings: &readings,
                bindings: &b,
                record_variables: &[],
                implicit_rec: None,
                anchor: &anchor,
                rule_base: 0,
            })
            .into_iter()
            .map(|d| d.kind)
            .collect()
        };
        assert_eq!(
            kinds(PlatformVerdict::Platform),
            [RuleKind::ConfirmExit],
            "precondition: the platform's Confirm"
        );
        assert_eq!(kinds(PlatformVerdict::Undecided), Vec::<RuleKind>::new());
        assert_eq!(kinds(PlatformVerdict::Declared), Vec::<RuleKind>::new());
    }
}
