//! Owned-IR L2 walk — the Phase-2 cut foundation.
//!
//! Re-expresses the SPINE of `body_walk` over the owned al-syntax IR rather than
//! the tree-sitter CST: the op/cs DFS numbering (the parity-critical heart), loop
//! tracking, `has_branching`, and the normalized CFN (`statement_tree`) as a REAL
//! `PCFNNode`. The op/cs visit order and the CFN shape were proven at 100% vs the
//! real engine in `tests/ir_dual_run.rs`; this module promotes that proven logic
//! from trace-comparisons to real engine-type production, the first piece of
//! `project_routine_features_ir`. Rich fields (callee/bindings/temp_state) land in
//! subsequent increments, which thread the full `Ctx` scope inputs.

use super::features::{
    FLOW_TEXT_MAX, FlowExpr, FlowFact, LoopCondition, PAnchor, PCFNNode, PCallArgumentBinding,
    PCallSite, PCallee, PConditionGuard, PConditionReference, PExpressionInfo, PFieldAccess, PLoop,
    POperationSite, PRecordOperation, PTempState, PUnreachableStatement, PVarAssignment, PathHint,
    PlatformBinding, ValueFact, ValueLabel, anchor_unit, shared_vocab,
};
use super::node_util::Utf16Cols;
use super::record_op::{FIELD_ARGS_OPS, record_op_type};
use al_syntax::IdentifierFoldExt;
use al_syntax::ir::{
    AlFile, BinaryOp, BlockId, BlockItem, ExprId, ExprKind, ObjectKind, Origin, RoutineDecl,
    StmtKind, UnaryOp, VarDecl,
};
use std::collections::{HashMap, HashSet};

use crate::fxhash::{FxHashMap, FxHashSet};

/// The scope's folded-name sets: FxHash (TLS-66), built per routine.
type NameSet = FxHashSet<String>;

/// Strip surrounding double-quotes from a quoted identifier's raw text.
fn strip_quotes(s: &str) -> String {
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        s[1..s.len() - 1].to_string()
    } else {
        s.to_string()
    }
}

/// Pre-backfill record-op temp state (`{ kind: "unknown" }`).
pub(crate) fn ts_unknown() -> PTempState {
    PTempState {
        kind: "unknown".into(),
        value: None,
        parameter_index: None,
    }
}

/// Strip ONE surrounding quote char (`"` or `'`), as legacy `strip_quote_chars`.
fn strip_quote_chars(s: &str) -> String {
    let s = s.trim();
    if s.len() >= 2
        && (s.starts_with('"') && s.ends_with('"') || s.starts_with('\'') && s.ends_with('\''))
    {
        s[1..s.len() - 1].to_string()
    } else {
        s.to_string()
    }
}

/// Object-run object kind for a `keyword_identifier` receiver (`Codeunit`/`Page`/`Report`).
fn object_run_kind(text: &str) -> Option<&'static str> {
    match text.trim().to_ascii_lowercase().as_str() {
        "codeunit" => Some("Codeunit"),
        "page" => Some("Page"),
        "report" => Some("Report"),
        _ => None,
    }
}

/// LHS base name of an assignment target (legacy `lhs_identifier_of`, lowercased):
/// a bare identifier's name, a member_expression's member name, or the variable
/// an element write indexes (`S[1] := 'X'` writes `S`: ENG-30, a Text parameter
/// so written holds no literal any more); else None.
/// ENG-162: the whole variable an expression names, or `None`: a bare or quoted identifier, read
/// through parentheses (`(R)`), or the object's own member `this.X` (`this."My G"`). Every
/// spelling of one variable gives one name, so `A := (R)`, `this.G := R` and `A := this.G` are
/// copies like `A := R` (Fable r2 on ENG-160: they were no alias for any reader). A `this.X`
/// whose `X` a parameter, local or return value of the routine also declares (`own`) names the
/// global, which no folded name can say: it is `None` (sol on ENG-162; `extract::this_receivers`
/// reads it the same way). Readers that need it resolve the side's source text
/// (`PVarAssignment::lhs_text` / `rhs_text`) with `holder_key::HolderScope` (ENG-176).
fn plain_variable(file: &AlFile, mut e: ExprId, own: &NameSet) -> Option<String> {
    loop {
        match &file.ir.expr(e).kind {
            ExprKind::Parenthesized(x) => e = *x,
            ExprKind::Identifier(x) | ExprKind::QuotedIdentifier(x) => {
                return Some(x.fold_identifier());
            }
            ExprKind::Member { object, member, .. } if is_this(file, *object) => {
                let name = crate::program::body::node_util::strip_quotes(member)
                    .replace("\"\"", "\"")
                    .fold_identifier();
                return (!own.contains(&name)).then_some(name);
            }
            _ => return None,
        }
    }
}

/// ENG-176: whether `e` spells a whole variable: a bare or quoted identifier, or `this.X`, read
/// through parentheses (what [`plain_variable`] reads, before any scope says which variable).
fn is_variable_spelling(file: &AlFile, mut e: ExprId) -> bool {
    loop {
        match &file.ir.expr(e).kind {
            ExprKind::Parenthesized(x) => e = *x,
            ExprKind::Identifier(_) | ExprKind::QuotedIdentifier(_) => return true,
            ExprKind::Member { object, .. } => return is_this(file, *object),
            _ => return false,
        }
    }
}

/// ENG-175: the values a conditional expression may take, looking through parentheses and nested
/// ternaries (`c ? X : (d ? Y : Z)` gives X, Y, Z); any other expression is its own one leaf.
fn ternary_leaves(file: &AlFile, e: ExprId) -> Vec<ExprId> {
    let mut x = e;
    while let ExprKind::Parenthesized(inner) = &file.ir.expr(x).kind {
        x = *inner;
    }
    match &file.ir.expr(x).kind {
        ExprKind::Ternary {
            then_value,
            else_value,
            ..
        } => {
            let mut out = ternary_leaves(file, *then_value);
            out.extend(ternary_leaves(file, *else_value));
            out
        }
        _ => vec![e],
    }
}

/// ENG-1026: every name in `text`, folded and sorted: each word, and whatever stands between two
/// quotes on one line. Keywords, comments and strings count too: a name too many is only careful.
pub(crate) fn names_in(text: &str) -> Vec<String> {
    let mut names = std::collections::BTreeSet::new();
    for line in text.lines() {
        // `""` inside a quoted name is one quote. A routine keeps its name as written: both spellings count.
        let line = line.replace("\"\"", "\0");
        let mut before = "";
        for part in line.split('"') {
            // A name that begins with one: `"""A"` was split after the first two quotes.
            for name in [part.to_string(), format!("{before}{part}")] {
                names.insert(name.replace('\0', "\"").fold_identifier());
                names.insert(name.replace('\0', "\"\"").fold_identifier());
            }
            before = &part[part.trim_end_matches('\0').len()..];
        }
        for word in line.split(|c: char| c != '_' && !c.is_alphanumeric()) {
            names.insert(word.fold_identifier());
        }
    }
    names.remove("");
    names.into_iter().collect()
}

/// Whether `e` is a name, or names joined by dots (`Rec.Data`).
fn is_dotted_name(file: &AlFile, mut e: ExprId) -> bool {
    loop {
        match &file.ir.expr(e).kind {
            ExprKind::Member { object, .. } => e = *object,
            ExprKind::Identifier(_) | ExprKind::QuotedIdentifier(_) => return true,
            _ => return false,
        }
    }
}

/// Whether `e` is the `this` keyword (the object instance).
fn is_this(file: &AlFile, e: ExprId) -> bool {
    matches!(&file.ir.expr(e).kind, ExprKind::Identifier(t) if t.eq_fold_identifier("this"))
}

fn lhs_base_name(file: &AlFile, target: ExprId, own: &NameSet) -> Option<String> {
    match &file.ir.expr(target).kind {
        ExprKind::Identifier(x) | ExprKind::QuotedIdentifier(x) => Some(x.fold_identifier()),
        ExprKind::Member { member, .. } => Some(member.fold_identifier()),
        // An element of any spelling of an array variable (ENG-162, Fable: `this.Slot[1] := R`
        // recorded nothing, so no reader saw R shared with a slot).
        ExprKind::Index { base, .. } => plain_variable(file, *base, own),
        _ => None,
    }
}

/// The [`POperationSite::kind`] of a division that may be by 0 (ENG-1226).
pub(crate) const DIVISION: &str = "division";

/// The spine result of the IR walk: the op/cs id maps (keyed by the call ExprId,
/// formatted `{routine_id}/op{N}` / `/cs{N}` in DFS order — exactly legacy's
/// numbering), plus `has_branching`. Consumed by the CFN builder.
pub struct IrSpine {
    pub op_id_by_expr: HashMap<ExprId, String>,
    /// ENG-1226: the operation id of each division that may be by 0, by its expression; of a `/=`,
    /// by its target.
    pub division_by_expr: HashMap<ExprId, String>,
    pub cs_id_by_expr: HashMap<ExprId, String>,
    pub has_branching: bool,
    pub loop_count: u32,
    pub loops: Vec<PLoop>,
    pub field_accesses: Vec<PFieldAccess>,
    /// Agent-tasks D1: bare identifiers in a routine whose innermost implicit
    /// receiver is a record (a table or page trigger's `Rec`, a `with Cust do`
    /// body) that no parameter, local, global, dataitem or procedure of the
    /// scope takes: `Amount := 0` in a table trigger, `TestField` aside. Each
    /// names the frame's receiver (`Rec`, `Cust`) as its record variable. The
    /// names are not checked against the table's fields here (the walk does
    /// not know them); a reader matches them by name, so `CurrPage` or `Today`
    /// match no field. A field-naming argument of a record method
    /// ([`super::record_op::field_method`], `SetRange(F, …)`) is not one: the
    /// method's own fact carries it. Kept apart from `field_accesses` so no
    /// detector input and no serialized feature moves.
    pub implicit_field_accesses: Vec<PFieldAccess>,
    pub var_assignments: Vec<PVarAssignment>,
    pub condition_references: Vec<PConditionReference>,
    pub identifier_references: Vec<String>,
    pub unreachable_statements: Vec<PUnreachableStatement>,
    /// ENG-80: how each bare `Error(...)` statement ends the path.
    pub error_readings: HashMap<ExprId, ErrorReading>,
    /// record_operations BEFORE the temp_state/record_variable_id backfill (which
    /// `routine_features_partial` applies from `ir_record_variables`).
    pub record_operations: Vec<PRecordOperation>,
    /// The unified op0..opN list (record-op / lock / commit / error-call), in
    /// op-index order. `control_context`/`order` are None (post-pass fields).
    pub operation_sites: Vec<POperationSite>,
    /// call_sites with `argument_bindings` EMPTY (filled by the post-pass in
    /// `routine_features_partial` from `ir_record_variables` + the params).
    pub call_sites: Vec<PCallSite>,
    /// #160 §4.2: each site's expression index, parallel to `call_sites`,
    /// `record_operations` and `operation_sites` (filled at the same pushes).
    pub site_exprs: crate::program::site_key::SiteExprs,
    /// Per call-site, the argument ExprIds (parallel to `call_sites`) — the binding
    /// post-pass needs them to anchor + classify each argument.
    pub cs_arg_exprs: Vec<Vec<ExprId>>,
    /// Per call-site (parallel to `call_sites`): whether it sits in a `with` body, where an
    /// unqualified argument name may be the receiver's field, so it binds to no symbol.
    pub cs_under_with: Vec<bool>,
    /// r3 E1: the value label ([`ValueLabel::of_info`], the same reading as a
    /// call argument's) of every `case` pattern and every operand of an `if`
    /// comparison (`=`, `<>`, `in`) that is a literal or a label. The CFN
    /// builder reads it for [`super::features::ValueFact`].
    pub value_labels: HashMap<ExprId, ValueLabel>,
    /// Where the numbering of the next declaration of the same routine id
    /// starts ([`SiteIdBase`]).
    pub next_base: SiteIdBase,
}

/// Engine limits B2 (per-arm ids): the first number of each site-id tag
/// (`{routine}/op{N}`, `/cs{N}`, `/loop{N}`, `/u{N}`) a routine's walk mints.
///
/// A routine declared in two arms of an `#if` (`#if A procedure P() … #else
/// procedure P() … #endif`) is two declarations under ONE routine id (#160
/// step 11b). Each declaration used to number its sites from 0, so both arms
/// minted `P/op0`, and every reader that resolves a site id to one row cited
/// one arm's line for the other arm's fact. The model builder now walks the
/// declarations of one id in document order and starts each one where the
/// previous one stopped ([`IrSpine::next_base`]): the first declaration keeps
/// today's ids, and the ids of one id never repeat across its declarations.
/// A routine declared once is walked from [`SiteIdBase::default`], so its ids
/// do not move.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SiteIdBase {
    /// The first `op` number (record operations, commits, errors, then each
    /// call site's `operation_id`).
    pub op: u32,
    /// The first `cs` number.
    pub cs: u32,
    /// The first `loop` number.
    pub loops: u32,
    /// The first `u` (unreachable statement) number.
    pub unreachable: u32,
}

/// An implicit-receiver frame (table-method base `Rec` seed / `with` body). Carries
/// the receiver TEXT so an implicit bare record-op (`Modify()` inside `with Cust do`)
/// records the right `record_variable_name`. Mirrors `body_walk::ImplicitReceiverFrame`.
struct ImplicitFrame {
    is_record: bool,
    text: String,
}

/// Per-routine record-receiver scope, mirroring the harness `ir_op_trace` setup
/// (validated at 100%): `rvars` = record-OP receiver set (Rec/xRec convention +
/// record globals/params/locals); `frvars` = field-access record set (record_var_names
/// semantics — Rec only for table methods).
struct Scope {
    rvars: NameSet,
    frvars: NameSet,
    /// MCP output wave 3a (Q4): the lowercased names that resolve, lexically
    /// (parameters and locals before the object's globals), to a variable
    /// declared `RecordRef`. A subset of `rvars`.
    record_ref_vars: NameSet,
    /// Lowercased names of the object's procedures/triggers. A bare implicit-receiver
    /// call whose method name collides with one of these is a CALL to that procedure,
    /// not a record op (legacy `object_procedure_names` collision check).
    object_procedure_names: NameSet,
    /// Lowercased names a bare identifier resolves to before a field of the
    /// implicit record (see [`IrSpine::implicit_field_accesses`]).
    declared_names: NameSet,
    /// #155: a declaration in lexical scope is named `Database` (a parameter,
    /// local, named return value, global, dataitem or, in a table, a field), so
    /// `Database.Commit()` calls that declaration's member, not the platform's
    /// `Database.Commit`. `database` is not a reserved word: it compiles as a
    /// variable name and shadows the platform singleton (the compiler probe in
    /// `program::resolve::receiver`'s Step 3c).
    database_shadowed: bool,
    /// ENG-162: the routine's parameters, locals and named return value (folded). A
    /// `this.X` whose `X` is among them names the global, which the bare name does not.
    own_names: NameSet,
}

/// #155: `name` folds to `database` (quotes stripped, as a declared name is).
fn is_database_name(name: &str) -> bool {
    strip_quote_chars(name).eq_fold_identifier("database")
}

/// Whether a declaration `routine` sees lexically is named `Database` (see
/// [`Scope::database_shadowed`]). A field of ANOTHER object that an implicit
/// `Rec` brings into scope (a page's source table, a table extension's base
/// table, a `with` record) is not visible here; the resolver sees it, and the
/// two then disagree at the key join (`op_shape_mismatch`), never silently.
fn database_shadowed(o: &al_syntax::ir::ObjectDecl, routine: &RoutineDecl) -> bool {
    routine.params.iter().any(|p| is_database_name(&p.name))
        || routine.locals.iter().any(|v| is_database_name(&v.name))
        || routine.return_name().is_some_and(is_database_name)
        || o.globals.iter().any(|v| is_database_name(&v.name))
        || o.dataitems.iter().any(|(name, _)| is_database_name(name))
        || o.fields.iter().any(|f| is_database_name(&f.name))
}

/// #155: the callee of a call that commits the transaction — `Commit` bare, or
/// `Database.Commit` with an unshadowed `Database` receiver. The AL compiler
/// accepts both spellings (Commit is a `Database` method that may be called
/// without its receiver), with or without the parentheses, in any case. The
/// resolver's side of the same rule is `resolve::member_catalog::
/// is_commit_builtin` (both spellings resolve to a commit builtin).
fn is_commit_callee(file: &AlFile, function: ExprId, database_shadowed: bool) -> bool {
    match &file.ir.expr(function).kind {
        ExprKind::Identifier(m) | ExprKind::QuotedIdentifier(m) => m.eq_fold_identifier("commit"),
        ExprKind::Member { object, member, .. } => {
            !database_shadowed
                && strip_quote_chars(member).eq_fold_identifier("commit")
                && matches!(
                    &file.ir.expr(*object).kind,
                    ExprKind::Identifier(r) | ExprKind::QuotedIdentifier(r) if is_database_name(r)
                )
        }
        _ => false,
    }
}

/// Record-OP / field-access RECEIVER eligibility (the `rvars`/`frvars` sets): a `X.`
/// receiver whose ops are captured as `PRecordOperation` / field accesses. This is
/// INCLUSIVE of `RecordRef` (legacy captures `RecRef.DeleteAll` as a record op) —
/// unlike [`is_record_type_str`], which is the stricter record-VARIABLE test (temp
/// state / table resolution) that excludes `RecordRef`.
fn is_record_receiver_ty(ty: &str) -> bool {
    // ENG-12 (L36): an array of records receives through its elements.
    crate::record_ops::receiver_type_of(ty)
        .trim()
        .to_ascii_lowercase()
        .starts_with("record")
}

fn is_record_ty(v: &VarDecl) -> bool {
    v.ty.as_deref().map(is_record_receiver_ty).unwrap_or(false)
}

/// The routine's named return value as `(name, type text)` (`procedure P() Ret:
/// Record T` gives `("Ret", "Record T")`). AL scopes it like a local: a body that
/// writes `Ret.Get(…)` or `Ret."No."` uses a variable of this routine. `None` for an
/// anonymous `: Type` return, no return, or a name a parameter or local also
/// declares (a compile error in AL; declined, as `receiver::caller_scope_symbol`
/// declines it, rather than picking one).
///
/// The one definition the body walk's receiver sets ([`build_scope`]), its record
/// variables ([`ir_record_variables`]) and the resolver's site extraction
/// (`resolve::extract::routine_rvars`) share, so the two engines agree on which
/// calls are record operations (r2 fact check, c30: `EMailTemplateHeader.Get` on a
/// named return value was not a touch).
pub(crate) fn named_return_var(routine: &RoutineDecl) -> Option<(&str, &str)> {
    let name = routine.return_name()?;
    let ty = routine.return_type.as_deref()?;
    let clashes = routine
        .params
        .iter()
        .map(|p| &p.name)
        .chain(routine.locals.iter().map(|v| &v.name))
        .any(|n| n.eq_fold_identifier(name));
    (!clashes).then_some((name, ty))
}

/// The AL `RecordRef` type, exactly (Q4): not `Record …`, not `RecordId`.
fn is_record_ref_ty(ty: Option<&str>) -> bool {
    ty.is_some_and(|t| {
        crate::record_ops::receiver_type_of(t)
            .trim()
            .eq_fold_identifier("recordref")
    })
}

/// The lowercased names a routine's lexical scope resolves to a `RecordRef`
/// variable: the object's globals first, then the routine's locals and
/// parameters, each later declaration taking the name (a local shadows a
/// global of another type).
fn record_ref_names(o: &al_syntax::ir::ObjectDecl, routine: &RoutineDecl) -> NameSet {
    let mut by_name: FxHashMap<String, bool> = FxHashMap::default();
    for v in o.globals.iter().chain(routine.locals.iter()) {
        by_name.insert(v.name.fold_identifier(), is_record_ref_ty(v.ty.as_deref()));
    }
    if let Some((name, ty)) = named_return_var(routine) {
        by_name.insert(name.fold_identifier(), is_record_ref_ty(Some(ty)));
    }
    for p in &routine.params {
        by_name.insert(p.name.fold_identifier(), is_record_ref_ty(p.ty.as_deref()));
    }
    by_name
        .into_iter()
        .filter_map(|(n, is_ref)| is_ref.then_some(n))
        .collect()
}

/// Does `routine` see an implicit `Rec` of its object (legacy `implicit_base_receiver` +
/// codeunit `TableNo`)? table/tableext methods + pageext always; a page only with a
/// resolved SourceTable; a codeunit only with a `TableNo` property, and then in its
/// `OnRun` only (ENG-246, alc 18.0.41: in the codeunit's other routines `Rec` and bare
/// record methods do not exist, AL0118).
fn has_implicit_rec(
    o: &al_syntax::ir::ObjectDecl,
    routine: &RoutineDecl,
    source_table_name: Option<&str>,
) -> bool {
    has_own_record_rec(o, source_table_name) || tableno_rec(o, routine)
}

/// Whether `routine` is a `TableNo` codeunit's `OnRun`, the one routine whose implicit `Rec` is the record
/// handed to `Codeunit.Run` (alc 18.0.41; there a declared `Rec` is AL0121).
pub(crate) fn tableno_rec(o: &al_syntax::ir::ObjectDecl, routine: &RoutineDecl) -> bool {
    o.kind == ObjectKind::Codeunit
        && o.properties
            .iter()
            .any(|p| p.name == "tableno" && !p.value.trim().is_empty())
        && routine.kind == al_syntax::ir::RoutineKind::Trigger
        && routine.name.eq_fold_identifier("OnRun")
}

/// The object globals `routine` sees by name. ENG-246 (Fable r1 F6, r2 N1): in a `TableNo` codeunit's `OnRun` a
/// global named `Rec` is hidden by the run record (alc 18.0.41: `Rec.X`, `Take(Rec)` and bare record methods there
/// all bind to the `TableNo` record); everywhere else, and for every other name, the object's globals as declared.
/// Every scope lookup of a routine's names (receiver and argument typing, chain roots, the temp guard) takes its
/// globals from here.
pub(crate) fn routine_globals<'a>(
    o: &'a al_syntax::ir::ObjectDecl,
    routine: &RoutineDecl,
) -> std::borrow::Cow<'a, [al_syntax::ir::VarDecl]> {
    let is_rec = |g: &al_syntax::ir::VarDecl| g.name.eq_fold_identifier("rec");
    if tableno_rec(o, routine) && o.globals.iter().any(is_rec) {
        std::borrow::Cow::Owned(o.globals.iter().filter(|g| !is_rec(g)).cloned().collect())
    } else {
        std::borrow::Cow::Borrowed(&o.globals)
    }
}

/// The globals a `this.<name>` of `routine` reads: every global its object declares, the one [`routine_globals`]
/// hides included (ENG-246, Fable r3 R1: alc 18.0.41 binds `this.Rec` in a `TableNo` codeunit's `OnRun` to the global
/// `Rec`). Found from the routine's own file; `seen` (the routine's view) when `routine` is not one of the file's.
pub(crate) fn this_globals<'a>(
    file: &'a AlFile,
    routine: &RoutineDecl,
    seen: &'a [al_syntax::ir::VarDecl],
) -> &'a [al_syntax::ir::VarDecl] {
    file.objects
        .iter()
        .find(|o| o.routines.iter().any(|r| std::ptr::eq(r, routine)))
        .map_or(seen, |o| o.globals.as_slice())
}

/// The globals a record operation's receiver reads. A record operation keeps `this.` only in its receiver
/// expression (`this.Rec.Insert()` has the text `Rec`; `(this.Rec).Insert()` too, parentheses read through), and
/// `this.X` names a global: then [`this_globals`], else the routine's view `seen` (ENG-246, Fable r4 S1, r5 T1-T2).
/// Shared by the resolver's record-operation arm and the semantic audit's.
pub(crate) fn record_op_globals<'a>(
    file: &'a AlFile,
    routine: &RoutineDecl,
    receiver: Option<al_syntax::ir::ExprId>,
    seen: &'a [al_syntax::ir::VarDecl],
) -> &'a [al_syntax::ir::VarDecl] {
    use al_syntax::ir::ExprKind;
    let Some(mut id) = receiver else { return seen };
    while let ExprKind::Parenthesized(inner) = &file.ir.expr(id).kind {
        id = *inner;
    }
    let this_member = matches!(&file.ir.expr(id).kind, ExprKind::Member { object, .. }
        if matches!(&file.ir.expr(*object).kind, ExprKind::Identifier(t) if t.eq_fold_identifier("this")));
    if this_member {
        this_globals(file, routine, seen)
    } else {
        seen
    }
}

/// [`has_implicit_rec`] without the codeunit `TableNo` case: the object's `Rec` is
/// the object's own record (table/tableext/pageext, or a page with a resolved
/// SourceTable), typed later from that object (`record_types` pass 3). A codeunit
/// `TableNo` or report dataitem `Rec` is typed directly instead (a `local`).
fn has_own_record_rec(o: &al_syntax::ir::ObjectDecl, source_table_name: Option<&str>) -> bool {
    matches!(
        o.kind,
        ObjectKind::Table | ObjectKind::TableExtension | ObjectKind::PageExtension
    ) || (o.kind == ObjectKind::Page && source_table_name.is_some())
}

/// Does a declaration take the implicit name `name` (`Rec` / `xRec`) away from the
/// implicit record (#272)? A parameter, named return value or local of ANY type always does (a scalar
/// `Rec` must not bind to a phantom record). An object global does only where the
/// object's own record is `Rec` (`own_record_rec`, O15): a codeunit `TableNo` /
/// report dataitem `Rec` keeps its typed row. The one rule behind both the
/// argument label (`routine_features_partial`) and the synthetic `Rec` row
/// ([`ir_record_variables`]).
fn shadows_implicit_rec(
    o: &al_syntax::ir::ObjectDecl,
    routine: &RoutineDecl,
    own_record_rec: bool,
    name: &str,
) -> bool {
    // ENG-246 (Fable r1 F4): the named return value too (AL scope order: parameters, the return value, locals).
    // alc 18.0.41 binds `Rec.X` in `procedure P() Rec: Record "O"` to the return value and bare names to the
    // object's own record, as for a local.
    routine
        .params
        .iter()
        .map(|p| p.name.as_str())
        .chain(routine.return_name())
        .chain(routine.locals.iter().map(|v| v.name.as_str()))
        .any(|n| n.eq_fold_identifier(name))
        || (own_record_rec && o.globals.iter().any(|v| v.name.eq_fold_identifier(name)))
}

/// ENG-246: the name the object's implicit record goes by in `routine`: `Rec`, unless a parameter, the named return
/// value, a local or (in an
/// object with an own-record `Rec`) a global declares `Rec` ([`shadows_implicit_rec`]); then `Rec (implicit)`, or
/// that with a number when the routine or object declares it too, so the routine's record rows stay name-unique.
/// BC 28.4 (tests/bc-probes/eng246-bare-rec): there a bare field or record method still works on the implicit
/// record, and only `Rec.X` names the declared one. alc accepts any quoted name, so uniqueness comes from this
/// check, not from the spelling.
pub(crate) fn implicit_rec_name(
    o: &al_syntax::ir::ObjectDecl,
    routine: &RoutineDecl,
    own_record_rec: bool,
) -> String {
    implicit_rec_name_of(implicit_rec_suffix(o, routine, own_record_rec))
}

/// [`implicit_rec_name`] as a number, for a context that must stay `Copy` (the resolver's `WithCtx`): 0 for `Rec`,
/// 1 for `Rec (implicit)`, `n` for `Rec (implicit n)` ([`implicit_rec_name_of`]).
pub(crate) fn implicit_rec_suffix(
    o: &al_syntax::ir::ObjectDecl,
    routine: &RoutineDecl,
    own_record_rec: bool,
) -> u32 {
    if !shadows_implicit_rec(o, routine, own_record_rec, "Rec") {
        return 0;
    }
    let declared = |n: &str| {
        routine
            .params
            .iter()
            .map(|p| p.name.as_str())
            .chain(routine.return_name())
            .chain(routine.locals.iter().map(|v| v.name.as_str()))
            .chain(o.globals.iter().map(|v| v.name.as_str()))
            .any(|d| d.eq_fold_identifier(n))
    };
    let mut i = 1;
    while declared(&implicit_rec_name_of(i)) {
        i += 1;
    }
    i
}

/// The implicit record's name for an [`implicit_rec_suffix`].
pub(crate) fn implicit_rec_name_of(suffix: u32) -> String {
    match suffix {
        0 => "Rec".to_string(),
        1 => "Rec (implicit)".to_string(),
        n => format!("Rec (implicit {n})"),
    }
}

/// Whether `name` is one of the reserved names [`implicit_rec_name_of`] gives a shadowed implicit record (not
/// `Rec` itself). The resolver's receiver typer reads it as the implicit record; no declaration of the routine has
/// the name ([`implicit_rec_suffix`] skips declared ones), so it never hides a variable.
pub(crate) fn is_reserved_implicit_rec_name(name: &str) -> bool {
    let lc = name.fold_identifier();
    lc == "rec (implicit)"
        || lc
            .strip_prefix("rec (implicit ")
            .and_then(|r| r.strip_suffix(')'))
            .is_some_and(|n| n.parse::<u32>().is_ok_and(|n| n >= 2))
}

/// [`has_own_record_rec`] with the page's `SourceTable` read from `o` itself, as
/// [`object_has_implicit_rec`] reads it (the resolver's extractor).
pub(crate) fn object_has_own_record_rec(o: &al_syntax::ir::ObjectDecl) -> bool {
    let source_table = o
        .properties
        .iter()
        .find(|p| p.name == "sourcetable")
        .map(|p| p.value.as_str());
    has_own_record_rec(o, source_table)
}

/// [`has_implicit_rec`] with the page's `SourceTable` read from `o` itself, the
/// way [`ir_object_metadata`] reads it. The program extractor's base implicit
/// frame (`program::resolve::extract`), so the two engines agree on which bare
/// calls are record operations.
pub(crate) fn object_has_implicit_rec(
    o: &al_syntax::ir::ObjectDecl,
    routine: &RoutineDecl,
) -> bool {
    let source_table = o
        .properties
        .iter()
        .find(|p| p.name == "sourcetable")
        .map(|p| p.value.as_str());
    has_implicit_rec(o, routine, source_table)
}

/// Build the per-routine scope (record receiver sets) for `object`/`routine`. The
/// bool result is whether an implicit `Rec` is in scope (drives the base
/// implicit-receiver frame's is-record).
fn build_scope(
    file: &AlFile,
    object_idx: usize,
    routine: &RoutineDecl,
    source_table_name: Option<&str>,
) -> (Scope, bool) {
    let o = &file.objects[object_idx];
    let object_procedure_names: NameSet = o
        .routines
        .iter()
        .map(|r| r.name.fold_identifier())
        .collect();
    // A report/xmlport dataitem is a record variable in every routine of the
    // object (`ObjectDecl::dataitems`): `"Job Ledger Entry".Modify()` from a
    // nested dataitem's trigger is a record op (Base Application's Update Job
    // Item Cost). A name a procedure also has stays out (the resolver's
    // dataitem lookup declines it the same way).
    let dataitems = o
        .dataitems
        .iter()
        .map(|(name, _)| name.fold_identifier())
        .filter(|n| !object_procedure_names.contains(n));
    let mut globals: NameSet = o
        .globals
        .iter()
        .filter(|v| is_record_ty(v))
        .map(|v| v.name.fold_identifier())
        .chain(dataitems.clone())
        .collect();
    // Rec/xRec are record receivers by name convention regardless of object type.
    globals.insert("rec".to_string());
    globals.insert("xrec".to_string());
    let explicit_globals: NameSet = o
        .globals
        .iter()
        .filter(|v| is_record_ty(v))
        .map(|v| v.name.fold_identifier())
        .chain(dataitems)
        .collect();
    // G41: a report dataitem trigger's implicit `Rec` is the dataitem's record,
    // so a bare `Modify(true)` / `Validate(F, V)` there operates on it (DO's
    // `CDO Update Customer Setup`, `dataitem(Customer; Customer)` …
    // `OnAfterGetRecord` … `Modify(true)`); ENG-655: a report extension's `modify(<dataitem>)` trigger too.
    let implicit_rec =
        has_implicit_rec(o, routine, source_table_name) || routine.in_report_dataitem();

    let params_locals: Vec<String> = routine
        .params
        .iter()
        .filter(|p| p.ty.as_deref().map(is_record_receiver_ty).unwrap_or(false))
        .map(|p| p.name.fold_identifier())
        .chain(
            routine
                .locals
                .iter()
                .filter(|v| is_record_ty(v))
                .map(|v| v.name.fold_identifier()),
        )
        // A named return value of a record type is a record variable too.
        .chain(
            named_return_var(routine)
                .filter(|(_, ty)| is_record_receiver_ty(ty))
                .map(|(name, _)| name.fold_identifier()),
        )
        .collect();

    let mut rvars = globals;
    rvars.extend(params_locals.iter().cloned());
    let explicit_globals_all = explicit_globals.clone();
    let mut frvars = explicit_globals;
    if implicit_rec {
        frvars.insert("rec".to_string());
    }
    frvars.extend(params_locals);
    // A non-record parameter, local or return value shadows a record global of
    // its name (ENG-12 review), as the extractor's receivers do.
    for n in crate::program::resolve::extract::routine_non_record_names(routine) {
        let n = n.fold_identifier();
        rvars.remove(&n);
        frvars.remove(&n);
    }
    // `this.X`: an unshadowed record global, as the extractor's receivers.
    let this_keys =
        crate::program::resolve::extract::this_receivers(&explicit_globals_all, routine);
    rvars.extend(this_keys.iter().cloned());
    frvars.extend(this_keys);
    // Every name a bare identifier can resolve to before a field of the
    // implicit record: parameters, locals, the object's globals of any type,
    // its dataitems and procedures, and `Rec` / `xRec` themselves.
    let declared_names: NameSet = routine
        .params
        .iter()
        .map(|p| p.name.fold_identifier())
        .chain(routine.locals.iter().map(|v| v.name.fold_identifier()))
        .chain(routine.return_name().map(|n| n.fold_identifier()))
        .chain(o.globals.iter().map(|v| v.name.fold_identifier()))
        .chain(o.dataitems.iter().map(|(n, _)| n.fold_identifier()))
        .chain(object_procedure_names.iter().cloned())
        .chain(["rec".to_string(), "xrec".to_string()])
        .collect();
    // ENG-162 (sol): the routine's own declarations; `this.X` is the global `X` only when none
    // of them is named `X` (as `extract::this_receivers` reads it).
    let own_names: NameSet = routine
        .params
        .iter()
        .map(|p| p.name.fold_identifier())
        .chain(routine.locals.iter().map(|v| v.name.fold_identifier()))
        .chain(routine.return_name().map(|n| n.fold_identifier()))
        .collect();
    (
        Scope {
            record_ref_vars: record_ref_names(o, routine),
            database_shadowed: database_shadowed(o, routine),
            rvars,
            frvars,
            object_procedure_names,
            declared_names,
            own_names,
        },
        implicit_rec,
    )
}

/// Working state for the spine walk.
struct SpineCtx<'a> {
    file: &'a AlFile,
    /// What the program resolver decided about the file's call sites
    /// (`program::resolve::full::FileBindings`): the parens-less value reads it kept
    /// as calls (walked as zero-argument calls), and (ENG-80) the bare-call verdicts.
    parenless_calls: &'a crate::program::resolve::full::FileBindings,
    object_idx: usize,
    routine: &'a RoutineDecl,
    /// ENG-1100: the calls [`super::checked_key`] found safe so far.
    key_checked: HashSet<ExprId>,
    scope: &'a Scope,
    routine_id: &'a str,
    source: &'a str,
    cols: &'a Utf16Cols<'a>,
    source_unit_id: &'a str,
    /// Where this declaration's site numbering starts ([`SiteIdBase`]).
    base: SiteIdBase,
    op_index: u32,
    cs_index: u32,
    loop_count: u32,
    has_branching: bool,
    implicit: Vec<ImplicitFrame>,
    /// Enclosing-loop sequence numbers (for record-op loop_stack snapshots).
    cur_loops: Vec<u32>,
    op_id_by_expr: HashMap<ExprId, String>,
    cs_id_by_expr: HashMap<ExprId, String>,
    loops: Vec<PLoop>,
    field_accesses: Vec<PFieldAccess>,
    implicit_field_accesses: Vec<PFieldAccess>,
    /// Arguments that name a field of a record method's receiver
    /// ([`super::record_op::field_method`]): never an implicit field access.
    field_arg_exprs: HashSet<ExprId>,
    var_assignments: Vec<PVarAssignment>,
    condition_references: Vec<PConditionReference>,
    identifier_ref_set: HashSet<String>,
    unreachable_statements: Vec<PUnreachableStatement>,
    unreachable_index: u32,
    /// ENG-80: how each bare `Error(...)` statement ends the path ([`error_readings`]).
    error_readings: HashMap<ExprId, ErrorReading>,
    /// ENG-246: `CurrReport` here is the report's own (a report or report extension, and no parameter, local or
    /// global declares the name), so `CurrReport.Quit()` ends the path. alc compiles a local or parameter
    /// `CurrReport` of a codeunit type with its own `Quit`, which BC then runs as an ordinary call (ENG-232's
    /// `tests/bc-probes/eng232-currreport`, R21). ENG-266: read only by a walk with no
    /// resolution; a resolved walk asks the `CurrReport.Quit` site's verdict.
    currreport_is_platform: bool,
    /// ENG-266: the routine is a report's or report extension's (only there is `CurrReport`
    /// the platform's, AL0155).
    in_report: bool,
    record_operations: Vec<PRecordOperation>,
    operation_sites: Vec<POperationSite>,
    /// asserterror nesting depth (only error-call operation_sites carry under_asserterror).
    assert_depth: u32,
    /// True while walking a bare statement-position call (`StmtKind::Call`'s expr) —
    /// drives object-run result_consumed/return_used (a bare statement does not
    /// consume the result; an expression-position call does).
    in_stmt_position: bool,
    /// The call expressions whose value is tested in a shape Learn names for
    /// a try method call (`PCallSite.result_tested`): the whole right-hand
    /// side of a plain assignment or the whole condition of an `if`, `while`
    /// or `until`, looking through parentheses and `not`.
    tested_calls: HashSet<ExprId>,
    /// One-shot: the NEXT call walked is a chained-call RECEIVER (the object of a
    /// member call), so its bare function name is harvested as an identifier-ref
    /// (legacy `collect_identifiers_from` counts it — a non-root identifier in the
    /// receiver subtree). Top-level calls do not count their function.
    count_next_call_fn: bool,
    /// Set while walking a `repeat`'s `until` or a `while`'s condition — a record op in an
    /// `until` is the loop terminator (`PRecordOperation.in_until_condition`, an L5/d1 input
    /// that is serde-skipped so the L2 byte gate cannot see it). A condition is an expression,
    /// so no nested loop resets the nearest-enclosing-loop context.
    loop_condition: Option<LoopCondition>,
    call_sites: Vec<PCallSite>,
    /// #160 §4.2: each site's expression index (see [`IrSpine::site_exprs`]).
    site_exprs: crate::program::site_key::SiteExprs,
    cs_arg_exprs: Vec<Vec<ExprId>>,
    cs_under_with: Vec<bool>,
    /// Every assignment whose target is a bare variable, `(name lowercased,
    /// value expr)`, in walk order. Read by `exhausting_advance` (#50) to see
    /// how often a `repeat` body assigns its `until` flag.
    bare_assigns: Vec<(String, ExprId)>,
    /// While walking an assignment's target: that target expression and how it
    /// is used (#14). Only a field access ON that exact expression is a write;
    /// one nested inside it (an index) is still a read.
    assign_target: Option<(ExprId, crate::program::body::features::FieldAccessKind)>,
    /// Beside `assign_target`: [`PFieldAccess::raises`] of that write.
    assign_raises: Option<bool>,
    /// [`IrSpine::value_labels`].
    value_labels: HashMap<ExprId, ValueLabel>,
    /// The divisions of [`IrSpine::division_by_expr`] in walk order, numbered when the walk ends.
    divisions: Vec<(ExprId, POperationSite)>,
}

impl<'a> SpineCtx<'a> {
    /// ENG-1226: the division `key` (at `origin`) by `divisor` raises an error when that is 0. Only
    /// a number written in code can't be: any other value may.
    fn note_division(&mut self, key: ExprId, origin: &Origin, mut divisor: ExprId) {
        use al_syntax::ir::Literal::{Decimal, Int};
        let nonzero = loop {
            match &self.file.ir.expr(divisor).kind {
                ExprKind::Parenthesized(x) => divisor = *x,
                ExprKind::Unary {
                    op: al_syntax::ir::UnaryOp::Neg | al_syntax::ir::UnaryOp::Plus,
                    operand,
                } => divisor = *operand,
                ExprKind::Literal(Int(n) | Decimal(n)) => {
                    break n.contains(|c: char| matches!(c, '1'..='9'));
                }
                // `100L`: the tree keeps no literal for it.
                _ => {
                    let origin = &self.file.ir.expr(divisor).origin;
                    break origin.kind_text() == "biginteger_literal"
                        && self.raw(origin).contains(|c| matches!(c, '1'..='9'));
                }
            }
        };
        if !nonzero {
            let site = POperationSite {
                id: String::new(),
                kind: DIVISION.to_string(),
                loop_stack: self.loop_stack_ids(),
                source_anchor: self.anchor(origin),
                under_asserterror: (self.assert_depth > 0).then_some(true),
                control_context: None,
                order: None,
            };
            self.divisions.push((key, site));
        }
    }

    /// PAnchor for an IR node origin (utf16 columns via `Utf16Cols`, exactly as the
    /// legacy `Ctx::anchor`; `syntax_kind` = the raw grammar kind).
    fn anchor(&self, origin: &Origin) -> PAnchor {
        PAnchor {
            source_unit_id: anchor_unit(self.source_unit_id),
            start_line: origin.start.row,
            start_column: self
                .cols
                .col(origin.start.row as usize, origin.start.column as usize),
            end_line: origin.end.row,
            end_column: self
                .cols
                .col(origin.end.row as usize, origin.end.column as usize),
            syntax_kind: shared_vocab(origin.kind_text()),
        }
    }

    /// Exact raw source text of an IR node (via its byte span).
    fn raw(&self, origin: &Origin) -> &'a str {
        &self.source[origin.byte()]
    }

    /// D1: a call's field-naming argument positions, when its function is a
    /// [`super::record_op::field_method`] called on a record: a member call on
    /// a record receiver of the scope, or a bare call inside an implicit
    /// record frame that names no procedure of the object.
    fn field_naming_args(&self, function: ExprId) -> Option<super::record_op::FieldArgs> {
        use ExprKind::*;
        let (method, on_record) = match &self.file.ir.expr(function).kind {
            Member { object, member, .. } => {
                // `X` or an array element `X[i]`, as the record-op arm.
                let on_record = crate::record_ops::receiver_variable(&self.file.ir, *object)
                    .is_some_and(|x| self.scope.rvars.contains(&x.fold_identifier()));
                (member.fold_identifier(), on_record)
            }
            Identifier(m) | QuotedIdentifier(m) => {
                let m = m.fold_identifier();
                let on_record = self.implicit.last().is_some_and(|f| f.is_record)
                    && !self.scope.object_procedure_names.contains(&m);
                (m, on_record)
            }
            _ => return None,
        };
        if !on_record {
            return None;
        }
        super::record_op::field_method(&method).map(|(_, at)| at)
    }

    /// D1: record a bare identifier as a field access of the innermost
    /// implicit record ([`IrSpine::implicit_field_accesses`]).
    fn implicit_field_access(&mut self, eid: ExprId, name: &str) {
        let Some(frame) = self.implicit.last().filter(|f| f.is_record) else {
            return;
        };
        if self.field_arg_exprs.contains(&eid)
            || self.scope.declared_names.contains(&name.fold_identifier())
        {
            return;
        }
        let (access, raises) = self.access_of(eid);
        let record_variable_name = frame.text.clone();
        let source_anchor = self.anchor(&self.file.ir.expr(eid).origin);
        self.implicit_field_accesses.push(PFieldAccess {
            record_variable_name,
            field_name: name.to_string(),
            source_anchor,
            access,
            raises,
        });
    }

    /// How the field access `eid` uses the field, and [`PFieldAccess::raises`].
    fn access_of(
        &self,
        eid: ExprId,
    ) -> (
        crate::program::body::features::FieldAccessKind,
        Option<bool>,
    ) {
        match self.assign_target {
            Some((t, kind)) if t == eid => (kind, self.assign_raises),
            _ => (crate::program::body::features::FieldAccessKind::Read, None),
        }
    }

    /// [`PFieldAccess::raises`] of the compound assignment `target <op> value`. The IR keeps no
    /// operator, so it is read from the source between the two sides.
    fn raises(&self, target: ExprId, value: ExprId) -> Option<bool> {
        use al_syntax::ir::Literal::{Decimal, Int};
        let v = self.file.ir.expr(value);
        let (ExprKind::Literal(Int(n)) | ExprKind::Literal(Decimal(n))) = &v.kind else {
            return None;
        };
        if !n.parse::<f64>().is_ok_and(|n| n > 0.0) {
            return None;
        }
        let from = self.file.ir.expr(target).origin.byte().end;
        match self.source.get(from..v.origin.byte().start)?.trim() {
            "+=" => Some(true),
            "-=" => Some(false),
            _ => None,
        }
    }

    /// Literal text of an rhs value (legacy `literal_text_of`): boolean → lc,
    /// integer → raw, string → quote-stripped lc; otherwise None.
    fn lit_text(&self, eid: ExprId) -> Option<String> {
        use al_syntax::ir::Literal::*;
        match &self.file.ir.expr(eid).kind {
            ExprKind::Literal(Bool(b)) => Some(b.to_string()),
            ExprKind::Literal(Int(s)) => Some(s.clone()),
            ExprKind::Literal(Text(s)) => {
                let t = s
                    .strip_prefix('\'')
                    .and_then(|x| x.strip_suffix('\''))
                    .unwrap_or(s);
                Some(t.to_ascii_lowercase())
            }
            _ => None,
        }
    }

    /// Classify a call's callee (legacy `callee_from_node`) + its `callee_text`
    /// (the raw function-expr source). Handles bare, member, and the object-run
    /// upgrade (`Codeunit.Run(Database::"X")`). The implicit-frame member upgrade is
    /// not modelled here (rare; bare calls inside a non-record `with`).
    /// ENG-266: a keyword run whose receiver name a declaration takes (`platform` is
    /// `Declared`) is the member call it is, never an `ObjectRun`. ENG-382: nor is an
    /// undecided one (the run's object is only a candidate).
    fn classify_callee(
        &self,
        function: ExprId,
        args: &[ExprId],
        platform: PlatformBinding,
    ) -> (PCallee, String) {
        use ExprKind::*;
        let fe = self.file.ir.expr(function);
        let callee_text = self.raw(&fe.origin).to_string();
        let callee = match &fe.kind {
            Identifier(_) | QuotedIdentifier(_) => PCallee::Bare {
                name: strip_quote_chars(self.raw(&fe.origin)),
            },
            Member { object, member, .. } => {
                let obj = self.file.ir.expr(*object);
                if obj.origin.kind_text() == "keyword_identifier"
                    && platform.firm()
                    && let Some(okind) = object_run_kind(self.raw(&obj.origin))
                    && member.eq_fold_identifier("run")
                {
                    return (self.object_run_callee(okind, args), callee_text);
                }
                PCallee::Member {
                    receiver: self.raw(&obj.origin).to_string(),
                    method: strip_quote_chars(member),
                }
            }
            _ => PCallee::Unknown,
        };
        (callee, callee_text)
    }

    /// ENG-266: the resolver's binding of the call `call` (function `function`) when its
    /// spelling is one a reader asks about: a bare name of `full::BARE_VERDICT_NAMES` (a bare
    /// `Commit` included), or a member pair of `full::member_verdict_asked` on a bare receiver
    /// name. `NotAsked` otherwise, and for every call of a walk with no resolution
    /// (`FileBindings::resolved == false`), which then reads as before ENG-266.
    fn platform_binding(&self, call: ExprId, function: ExprId) -> PlatformBinding {
        use ExprKind::*;
        if !self.parenless_calls.resolved {
            return PlatformBinding::NotAsked;
        }
        let verdict = match &self.file.ir.expr(function).kind {
            Identifier(m) | QuotedIdentifier(m) => {
                let m = m.fold_identifier();
                if !crate::program::resolve::full::BARE_VERDICT_NAMES.contains(&m.as_str()) {
                    return PlatformBinding::NotAsked;
                }
                self.parenless_calls.bare_verdict(call)
            }
            Member { object, member, .. } => {
                let receiver = match &self.file.ir.expr(*object).kind {
                    Identifier(r) | QuotedIdentifier(r) => r.fold_identifier(),
                    _ => return PlatformBinding::NotAsked,
                };
                let method = strip_quote_chars(member).fold_identifier();
                if !crate::program::resolve::full::member_verdict_asked(&receiver, &method) {
                    return PlatformBinding::NotAsked;
                }
                self.parenless_calls.member_verdict(call)
            }
            _ => return PlatformBinding::NotAsked,
        };
        PlatformBinding::of(verdict)
    }

    /// ObjectRun callee from the first argument: a `database_reference`
    /// (legacy `classify_object_run_first_arg`) or a positive integer literal,
    /// the object's id (`Codeunit.Run(50000)`), as the program engine reads it
    /// (`resolve::extract::static_database_reference_target`).
    fn object_run_callee(&self, object_kind: &str, args: &[ExprId]) -> PCallee {
        let mut target_ref = None;
        let mut target_is_name = false;
        if let Some(&first) = args.first()
            && let ExprKind::Literal(al_syntax::ir::Literal::Int(n)) =
                &self.file.ir.expr(first).kind
        {
            target_ref =
                crate::program::resolve::extract::positive_object_id(n).map(|id| id.to_string());
        } else if let Some(&first) = args.first()
            && let ExprKind::DatabaseReference(text, namespace) = &self.file.ir.expr(first).kind
            && let Some((_, tn)) = text.split_once("::")
        {
            let tn = tn.trim();
            if let Some(namespace) = namespace {
                // ENG-1302: whole, so it is not taken for the model's object of the last name.
                target_ref = Some(format!("{}.{tn}", namespace.0));
                target_is_name = true;
            } else if tn.starts_with('"') {
                // The LOGICAL name, as the model's object names (#240).
                target_ref = Some(super::scope::unescape_al_identifier(&strip_quote_chars(tn)));
                target_is_name = true;
            } else if tn.parse::<i64>().is_ok() {
                target_ref = Some(tn.to_string());
                target_is_name = false;
            } else {
                target_ref = Some(tn.to_string());
                target_is_name = true;
            }
        }
        PCallee::ObjectRun {
            object_kind: object_kind.to_string(),
            target_type: object_kind.to_string(),
            target_ref,
            target_is_name,
        }
    }

    /// Field-argument capture for a record op (legacy: only for `FIELD_ARGS_OPS`,
    /// every arg's raw text + structured `PExpressionInfo`). `Some(vec![])` when the
    /// op is a FIELD_ARGS op with an (possibly empty) argument list.
    fn record_op_field_args(
        &self,
        op_type: &str,
        args: &[ExprId],
    ) -> (Option<Vec<String>>, Option<Vec<PExpressionInfo>>) {
        if !FIELD_ARGS_OPS.contains(&op_type) {
            return (None, None);
        }
        let mut texts = Vec::with_capacity(args.len());
        let mut infos = Vec::with_capacity(args.len());
        for &a in args {
            texts.push(self.raw(&self.file.ir.expr(a).origin).to_string());
            infos.push(self.ir_expression_info(a));
        }
        (Some(texts), Some(infos))
    }

    /// Structured expression classification (legacy `expression_info_from_node`).
    fn ir_expression_info(&self, eid: ExprId) -> PExpressionInfo {
        expression_info(self.file, self.source, eid)
    }

    /// r3 E1: record `e`'s value label ([`IrSpine::value_labels`]) when it is
    /// a literal or a label, read exactly as a call argument is.
    fn note_value_label(&mut self, e: ExprId) {
        if let Some(l) = ValueLabel::of_info(&self.ir_expression_info(e)) {
            self.value_labels.insert(e, l);
        }
    }

    /// r3 E1: the labels of an `if` condition that is wholly (through
    /// parentheses) `A = B`, `A <> B` or `A in [..]`.
    fn note_comparison_labels(&mut self, cond: ExprId) {
        let mut e = cond;
        while let ExprKind::Parenthesized(x) = &self.file.ir.expr(e).kind {
            e = *x;
        }
        let ExprKind::Binary { op, lhs, rhs } = &self.file.ir.expr(e).kind else {
            return;
        };
        let (lhs, rhs) = (*lhs, *rhs);
        match op {
            BinaryOp::Eq | BinaryOp::Ne => {
                self.note_value_label(lhs);
                self.note_value_label(rhs);
            }
            BinaryOp::In => {
                if let ExprKind::List(items) = &self.file.ir.expr(rhs).kind {
                    for &i in &items.clone() {
                        self.note_value_label(i);
                    }
                }
            }
            _ => {}
        }
    }

    /// One bare `identifier` condition reference. `read`: a value read, not a called
    /// function's name. ENG-266: a parens-less `GuiAllowed` read carries the resolver's
    /// binding (`PConditionReference::platform`), which the GuiAllowed guard reads; an
    /// undecided one marks the routine.
    fn cond_identifier(&mut self, eid: ExprId, kind: &str, stmt: &PAnchor, read: bool) {
        let e = self.file.ir.expr(eid);
        let ExprKind::Identifier(name) = &e.kind else {
            return;
        };
        if e.origin.kind_text() != "identifier" {
            return;
        }
        let identifier = name.fold_identifier();
        let platform = if read && identifier == "guiallowed" {
            self.platform_binding(eid, eid)
        } else {
            PlatformBinding::NotAsked
        };
        self.condition_references.push(PConditionReference {
            identifier,
            condition_kind: kind.to_string(),
            statement_anchor: stmt.clone(),
            reference_anchor: self.anchor(&e.origin),
            platform,
        });
    }

    /// Collect condition references (the `collect_idents` closure in legacy): a bare
    /// `identifier`, or a `member_expression`'s member identifier, anchored at the
    /// reference; recursing other expression shapes but NOT a member's object.
    fn collect_cond_idents(&mut self, eid: ExprId, kind: &str, stmt: &PAnchor) {
        use ExprKind::*;
        let e = self.file.ir.expr(eid);
        match &e.kind {
            Identifier(_) => self.cond_identifier(eid, kind, stmt, true),
            Member {
                member,
                member_origin,
                ..
            } => {
                let member_origin = self.file.ir.member_origin(*member_origin);
                if member_origin.kind_text() == "identifier" {
                    self.condition_references.push(PConditionReference {
                        identifier: member.fold_identifier(),
                        condition_kind: kind.to_string(),
                        statement_anchor: stmt.clone(),
                        reference_anchor: self.anchor(member_origin),
                        platform: PlatformBinding::NotAsked,
                    });
                }
                // does NOT recurse into the object.
            }
            Call { function, args } => {
                let (function, args) = (*function, args.clone());
                // ENG-266: a called `GuiAllowed()` is a call site with its own verdict; its
                // name here is no read and asks nothing.
                if matches!(self.file.ir.expr(function).kind, Identifier(_)) {
                    self.cond_identifier(function, kind, stmt, false);
                } else {
                    self.collect_cond_idents(function, kind, stmt);
                }
                for a in args {
                    self.collect_cond_idents(a, kind, stmt);
                }
            }
            Binary { lhs, rhs, .. } => {
                let (lhs, rhs) = (*lhs, *rhs);
                self.collect_cond_idents(lhs, kind, stmt);
                self.collect_cond_idents(rhs, kind, stmt);
            }
            Unary { operand, .. } => {
                let operand = *operand;
                self.collect_cond_idents(operand, kind, stmt);
            }
            Parenthesized(x) => {
                let x = *x;
                self.collect_cond_idents(x, kind, stmt);
            }
            Index { base, index } => {
                let (base, index) = (*base, *index);
                self.collect_cond_idents(base, kind, stmt);
                self.collect_cond_idents(index, kind, stmt);
            }
            QualifiedEnum { enum_type, .. } => {
                let enum_type = *enum_type;
                self.collect_cond_idents(enum_type, kind, stmt);
            }
            RangeExpr { start, end } => {
                let (start, end) = (*start, *end);
                self.collect_cond_idents(start, kind, stmt);
                self.collect_cond_idents(end, kind, stmt);
            }
            Ternary { .. } | TypeOp { .. } | List(_) => {
                for c in e.kind.children() {
                    self.collect_cond_idents(c, kind, stmt);
                }
            }
            _ => {}
        }
    }

    /// Record a loop at its node (legacy creates the PLoop at the loop node, id
    /// `{routine}/loop{N}` with N = discovery order = `loops.len()`).
    fn enter_loop(&mut self, loop_type: &str, origin: &Origin) {
        let n = self.loops.len() as u32;
        // Site-id tag: keep in sync with `l5::fingerprint::ROUTINE_SITE_TAGS`.
        let id = format!("{}/loop{}", self.routine_id, self.base.loops + n);
        let source_anchor = self.anchor(origin);
        self.loops.push(PLoop {
            id,
            loop_type: loop_type.to_string(),
            source_anchor,
            exhausting_advance: None,
            condition_ops: Vec::new(),
        });
        self.loop_count += 1;
        self.cur_loops.push(n);
    }

    /// `e` with any parentheses removed.
    fn unparen(&self, mut e: ExprId) -> ExprId {
        while let ExprKind::Parenthesized(x) = &self.file.ir.expr(e).kind {
            e = *x;
        }
        e
    }

    /// `R.Next(args) = 0` or `0 = R.Next(args)` (parentheses anywhere) ->
    /// `(R folded, the Next call's expr)`. ENG-858: R is the record of the `Next` operation the
    /// walk recorded for that expression, so every spelling the walk binds (`R.Next()`, a bare
    /// `Next()` on a table's own `Rec` or a `with` frame, `Next` without parentheses, a quoted
    /// name) gives the name the readers compare with the op's own `record_variable_name`. A
    /// record that is not a plain variable (`Recs[i]`) is no advance. Any other shape -> `None`.
    fn next_eq_zero(&self, e: ExprId) -> Option<(String, ExprId)> {
        let ExprKind::Binary {
            op: al_syntax::ir::BinaryOp::Eq,
            lhs,
            rhs,
        } = &self.file.ir.expr(self.unparen(e)).kind
        else {
            return None;
        };
        let is_zero = |x: ExprId| {
            matches!(&self.file.ir.expr(self.unparen(x)).kind,
                ExprKind::Literal(al_syntax::ir::Literal::Int(v)) if v == "0")
        };
        let call = if is_zero(*rhs) {
            self.unparen(*lhs)
        } else if is_zero(*lhs) {
            self.unparen(*rhs)
        } else {
            return None;
        };
        let id = self.op_id_by_expr.get(&call)?;
        // Op ids are unique per routine; the op was recorded when `call` was walked, just now.
        let op = self.record_operations.iter().rev().find(|o| &o.id == id)?;
        let record = &op.record_variable_name;
        (op.op == "Next" && !record.contains(['[', '.'])).then(|| (record.fold_identifier(), call))
    }

    /// The `PLoop::exhausting_advance` of a `repeat` loop (#49 / #50), computed
    /// after its body and `until` are walked (so the `Next` already has an op id).
    /// `assigns_before` is `bare_assigns.len()` when the body began.
    fn exhausting_advance(
        &self,
        body: BlockId,
        until: ExprId,
        assigns_before: usize,
    ) -> Option<(String, String)> {
        let (var, call) = match self.next_eq_zero(until) {
            Some(found) => found,
            None => {
                // #50: `until Done`, with `Done := R.Next(args) = 0` the ONLY
                // assignment to `Done` anywhere in the loop, and a top-level body
                // statement (not under an `if`, which would make it conditional).
                let ExprKind::Identifier(flag) = &self.file.ir.expr(self.unparen(until)).kind
                else {
                    return None;
                };
                let flag = flag.fold_identifier();
                let mut assigns = self.bare_assigns[assigns_before..]
                    .iter()
                    .filter(|(n, _)| *n == flag);
                let (Some((_, value)), None) = (assigns.next(), assigns.next()) else {
                    return None;
                };
                let top_level = self.file.ir.block(body).items.iter().any(|item| {
                    matches!(item, al_syntax::ir::BlockItem::Stmt(s)
                        if matches!(&self.file.ir.stmt(*s).kind,
                            StmtKind::Assignment { value: v, .. } if v == value))
                });
                if !top_level {
                    return None;
                }
                self.next_eq_zero(*value)?
            }
        };
        let op_id = self.op_id_by_expr.get(&call)?.clone();
        Some((var, op_id))
    }

    /// The enclosing-loop id stack (`{routine}/loop{N}`) for a record-op snapshot.
    fn loop_stack_ids(&self) -> Vec<String> {
        self.cur_loops
            .iter()
            // Site-id tag: keep in sync with `l5::fingerprint::ROUTINE_SITE_TAGS`.
            .map(|n| format!("{}/loop{}", self.routine_id, self.base.loops + n))
            .collect()
    }

    fn walk_block(&mut self, bid: BlockId) {
        // Block-scoped unreachable scan (legacy runs per code_block, pre-order):
        // the FIRST statement that is an unconditional exit makes its immediate
        // next sibling unreachable. Comments/keywords are not IR statements, so the
        // block's Stmt items already match legacy's filtered `block_statements`.
        // A `#if` group is a sibling too (B2): an exit before it makes the group
        // unreachable, and an exit INSIDE one of its branches ends that branch only
        // (its own block's scan), never the code after the group.
        let items = &self.file.ir.block(bid).items;
        for i in 0..items.len().saturating_sub(1) {
            let BlockItem::Stmt(s) = items[i] else {
                continue;
            };
            if let Some(exit_kind) = self.unconditional_exit_kind(s) {
                let exit_anchor = self.anchor(&self.file.ir.stmt(s).origin);
                let unreachable_anchor = self.anchor(match &items[i + 1] {
                    BlockItem::Stmt(next) => &self.file.ir.stmt(*next).origin,
                    BlockItem::Preproc(g) => &g.origin,
                });
                self.unreachable_statements.push(PUnreachableStatement {
                    // Site-id tag: keep in sync with `l5::fingerprint::ROUTINE_SITE_TAGS`.
                    id: format!("{}/u{}", self.routine_id, self.unreachable_index),
                    exit_kind: exit_kind.to_string(),
                    exit_anchor,
                    unreachable_anchor,
                });
                self.unreachable_index += 1;
                break;
            }
        }

        for (at, item) in items.iter().enumerate() {
            match item {
                BlockItem::Stmt(s) => {
                    // In a `with`, a bare name may be one of its record's.
                    if self.implicit.len() == 1 {
                        // Elsewhere a field of the object's record hides a global (alc).
                        let o = &self.file.objects[self.object_idx];
                        let globals = match o.kind {
                            ObjectKind::Table => &o.globals[..],
                            ObjectKind::Codeunit if !self.implicit[0].is_record => &o.globals[..],
                            _ => &[],
                        };
                        super::checked_key::note_checked(
                            self.file,
                            self.source,
                            self.routine,
                            globals,
                            self.parenless_calls,
                            (bid, at),
                            &mut self.key_checked,
                        );
                    }
                    self.walk_stmt(*s);
                }
                BlockItem::Preproc(g) => {
                    for b in &g.branches {
                        self.walk_block(*b);
                    }
                }
            }
        }
    }

    /// Legacy `unconditional_exit_kind` over an IR statement: an `exit`/`break`, an
    /// `Error(...)` call, or `CurrReport.Quit(...)`. Conditional exits are
    /// `if`-statements, never classified here (structural, as in legacy).
    fn unconditional_exit_kind(&self, sid: al_syntax::ir::StmtId) -> Option<&'static str> {
        use ExprKind::*;
        match &self.file.ir.stmt(sid).kind {
            StmtKind::Exit(_) => Some("exit"),
            StmtKind::Break => Some("break"),
            StmtKind::Call(e) => {
                let Call { function, .. } = &self.file.ir.expr(*e).kind else {
                    return None;
                };
                // ENG-80 (spec §4.1): an `Error(...)` ends the block only when it binds
                // to the builtin with a proven Text argument (quoted `"Error"` too).
                if self.error_readings.get(e) == Some(&ErrorReading::Terminates) {
                    return Some("error");
                }
                match &self.file.ir.expr(*function).kind {
                    Member { object, member, .. } => {
                        // ENG-266: the resolver's verdict on the `CurrReport.Quit` site; a walk
                        // with no resolution keeps the same-object declaration check.
                        // ENG-382: only the platform's `Quit` ends it; an undecided one may return.
                        let platform = if self.parenless_calls.resolved {
                            self.in_report
                                && self.parenless_calls.member_verdict(*e)
                                    == crate::program::resolve::full::PlatformVerdict::Platform
                        } else {
                            self.currreport_is_platform
                        };
                        let obj_is = platform
                            && matches!(&self.file.ir.expr(*object).kind,
                            Identifier(o) | QuotedIdentifier(o) if o.eq_fold_identifier("currreport"));
                        if obj_is && member.eq_fold_identifier("quit") {
                            Some("currreport-quit")
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// G34: `(X, M)` folded when `e` is `X.M` or `X.M()` on a bare identifier `X`.
    fn member_of_identifier(&self, e: ExprId) -> Option<(String, String)> {
        let ir = &self.file.ir;
        let member = match &ir.expr(e).kind {
            ExprKind::Call { function, args } if args.is_empty() => *function,
            _ => e,
        };
        let ExprKind::Member { object, member, .. } = &ir.expr(member).kind else {
            return None;
        };
        match &ir.expr(*object).kind {
            ExprKind::Identifier(x) | ExprKind::QuotedIdentifier(x) => {
                Some((x.fold_identifier(), member.fold_identifier()))
            }
            _ => None,
        }
    }

    /// Marks the call `eid` is, looking through parentheses and `not`, as
    /// [`PCallSite::result_tested`] (`eid`: an assignment's right-hand side
    /// or a loop's or `if`'s whole condition).
    fn note_tested(&mut self, mut eid: ExprId) {
        while let ExprKind::Parenthesized(x)
        | ExprKind::Unary {
            op: al_syntax::ir::UnaryOp::Not,
            operand: x,
        } = &self.file.ir.expr(eid).kind
        {
            eid = *x;
        }
        self.tested_calls.insert(eid);
    }

    fn walk_stmt(&mut self, sid: al_syntax::ir::StmtId) {
        use StmtKind::*;
        let st = self.file.ir.stmt(sid);
        match &st.kind {
            Assignment {
                target,
                value,
                compound,
            } => {
                if let ExprKind::Identifier(name) = &self.file.ir.expr(*target).kind {
                    self.bare_assigns.push((name.fold_identifier(), *value));
                }
                // PVarAssignment: lhs base name (identifier or member name), optional
                // literal rhs, anchored on the assignment statement.
                let own = &self.scope.own_names;
                if let Some(lhs_name) = lhs_base_name(self.file, *target, own) {
                    // A whole-variable copy, quoted names included (`"My Ref" := Ref`: ENG-145, an
                    // alias by a quoted name was no alias; the lowerer strips the quotes), and
                    // every spelling of a whole variable (ENG-162: `A := (R)`, `this.G := R`).
                    let lhs_plain = plain_variable(self.file, *target, own);
                    // ENG-175: `A := c ? X : Y` is `if c then A := X else A := Y` (BC 28.4: A is
                    // the chosen branch's handle), so one row per leaf branch, each as that branch
                    // alone would give; every reader reads rows as writes that may happen.
                    let leaves = ternary_leaves(self.file, *value);
                    let ternary_leaf = leaves != [*value];
                    for leaf in leaves {
                        let rhs_identifier = lhs_plain
                            .as_ref()
                            .and_then(|_| plain_variable(self.file, leaf, own));
                        let rhs_member = match &self.file.ir.expr(*target).kind {
                            ExprKind::Identifier(_) => self.member_of_identifier(leaf),
                            _ => None,
                        };
                        // ENG-176: the sides as written, for the scoping resolver.
                        let lhs_text = self.raw(&self.file.ir.expr(*target).origin).to_string();
                        // Whenever the value spells a whole variable, whatever the target
                        // (`this.G := R` with a local `G` hiding the global: R is copied into the
                        // global).
                        let rhs_text = is_variable_spelling(self.file, leaf)
                            .then(|| self.raw(&self.file.ir.expr(leaf).origin).to_string());
                        self.var_assignments.push(PVarAssignment {
                            // `this."My G"` names `My G` as `"My G"` does.
                            lhs_name: lhs_plain.clone().unwrap_or_else(|| lhs_name.clone()),
                            rhs_literal_value: self.lit_text(leaf),
                            source_anchor: self.anchor(&st.origin),
                            rhs_identifier,
                            rhs_member,
                            // `this.G := …` assigns the variable `G` (ENG-162).
                            lhs_is_member: lhs_plain.is_none()
                                && matches!(
                                    self.file.ir.expr(*target).kind,
                                    ExprKind::Member { .. }
                                ),
                            lhs_text,
                            rhs_text,
                            ternary_leaf,
                            rhs_string_literal: match &self.file.ir.expr(leaf).kind {
                                ExprKind::Literal(al_syntax::ir::Literal::Text(s)) => {
                                    al_syntax::ir::al_string_literal_text(s)
                                }
                                _ => None,
                            },
                        });
                    }
                }
                use crate::program::body::features::FieldAccessKind;
                let kind = if *compound {
                    FieldAccessKind::ReadWrite
                } else {
                    FieldAccessKind::Write
                };
                self.assign_raises = compound.then(|| self.raises(*target, *value)).flatten();
                self.assign_target = Some((*target, kind));
                self.walk_expr(*target);
                self.assign_target = None;
                if !*compound {
                    self.note_tested(*value);
                }
                self.walk_expr(*value);
                let bytes = |e: ExprId| self.file.ir.expr(e).origin.byte();
                let operator = self
                    .source
                    .get(bytes(*target).end..bytes(*value).start)
                    .unwrap_or("/=");
                if *compound && operator.contains("/=") {
                    self.note_division(*target, &st.origin, *value);
                }
            }
            Call(x) => {
                self.in_stmt_position = true;
                self.walk_expr(*x);
                self.in_stmt_position = false;
            }
            If {
                cond,
                then_block,
                else_block,
            } => {
                self.has_branching = true;
                let sa = self.anchor(&st.origin);
                self.collect_cond_idents(*cond, "if", &sa);
                self.note_comparison_labels(*cond);
                self.note_tested(*cond);
                self.walk_expr(*cond);
                self.walk_block(*then_block);
                if let Some(b) = else_block {
                    self.walk_block(*b);
                }
            }
            Case {
                scrutinee,
                branches,
                else_block,
            } => {
                self.has_branching = true;
                let sa = self.anchor(&st.origin);
                self.collect_cond_idents(*scrutinee, "case", &sa);
                self.walk_expr(*scrutinee);
                for br in branches {
                    for p in &br.patterns {
                        self.note_value_label(*p);
                        self.walk_expr(*p);
                    }
                    self.walk_block(br.body);
                }
                if let Some(b) = else_block {
                    self.walk_block(*b);
                }
            }
            While { cond, body } => {
                let sa = self.anchor(&st.origin);
                self.collect_cond_idents(*cond, "while", &sa);
                let loop_ix = self.loops.len();
                self.enter_loop("while", &st.origin);
                self.note_tested(*cond);
                let ops_before = self.record_operations.len();
                self.loop_condition = Some(LoopCondition::While);
                self.walk_expr(*cond);
                self.loop_condition = None;
                self.loops[loop_ix].condition_ops = self.record_operations[ops_before..]
                    .iter()
                    .map(|o| o.id.clone())
                    .collect();
                self.walk_block(*body);
                self.cur_loops.pop();
            }
            Repeat { body, until } => {
                let sa = self.anchor(&st.origin);
                self.collect_cond_idents(*until, "repeat-until", &sa);
                let loop_ix = self.loops.len();
                let assigns_before = self.bare_assigns.len();
                self.enter_loop("repeat", &st.origin);
                self.walk_block(*body);
                self.loop_condition = Some(LoopCondition::Until);
                self.note_tested(*until);
                self.walk_expr(*until);
                self.loop_condition = None;
                self.loops[loop_ix].exhausting_advance =
                    self.exhausting_advance(*body, *until, assigns_before);
                self.cur_loops.pop();
            }
            For {
                var,
                from,
                to,
                body,
                ..
            } => {
                // ENG-1078: BC evaluates both bounds once, before the first pass, but an index in
                // the variable (`for Slot[Pick()] := ..`) on every pass (measured on BC 28.4; the
                // grammar does not parse that form yet, so no test reaches it).
                // The variable goes first: ids and field accesses follow the source order.
                self.enter_loop("for", &st.origin);
                self.walk_expr(*var);
                let own = self.cur_loops.pop();
                self.walk_expr(*from);
                self.walk_expr(*to);
                self.cur_loops.extend(own);
                self.walk_block(*body);
                self.cur_loops.pop();
            }
            Foreach {
                var,
                iterable,
                body,
            } => {
                // The list too (ENG-1078).
                self.walk_expr(*var);
                self.walk_expr(*iterable);
                self.enter_loop("foreach", &st.origin);
                self.walk_block(*body);
                self.cur_loops.pop();
            }
            With { receiver, body } => {
                self.walk_expr(*receiver);
                // `with X do` or `with Recs[i] do` (ENG-12, L36).
                let is_record = crate::record_ops::receiver_variable(&self.file.ir, *receiver)
                    .is_some_and(|x| self.scope.rvars.contains(&x.fold_identifier()));
                let text = crate::record_ops::receiver_key_text(
                    self.raw(&self.file.ir.expr(*receiver).origin).trim(),
                );
                self.implicit.push(ImplicitFrame { is_record, text });
                self.walk_block(*body);
                self.implicit.pop();
            }
            Try { body, catch_block } => {
                self.has_branching = true;
                self.walk_block(*body);
                if let Some(c) = catch_block {
                    self.walk_block(*c);
                }
            }
            AssertError(body) => {
                self.assert_depth += 1;
                self.walk_block(*body);
                self.assert_depth -= 1;
            }
            Exit(x) => {
                if let Some(x) = x {
                    self.walk_expr(*x);
                }
            }
            Block(b) => self.walk_block(*b),
            Break | Continue | Unknown => {}
        }
    }

    fn walk_expr(&mut self, eid: ExprId) {
        use ExprKind::*;
        let e = self.file.ir.expr(eid);
        // A parens-less value read the resolver proved a call is walked exactly as
        // the lowered statement form `X.M;`: a call whose function is the read.
        let call = match &e.kind {
            Call { function, args } => Some((*function, args.clone())),
            Identifier(_) | QuotedIdentifier(_) | Member { .. }
                if self.parenless_calls.parenless.contains(&eid) =>
            {
                Some((eid, Vec::new()))
            }
            _ => None,
        };
        if let Some((function, args)) = call {
            // A parenless call (`Rec.Find;`) was normalized from a member/identifier/
            // subscript, so its origin kind is NOT `call_expression`. Legacy harvests
            // identifier-refs from a call's function subtree ONLY for real (parens)
            // call_expressions; a parenless call's receiver is not counted.
            let is_parens_call = e.origin.kind_text() == "call_expression";
            // Consume the one-shot chained-receiver flag: if set, this call is a
            // receiver and its bare function name is counted as an identifier-ref.
            let count_this_fn = self.count_next_call_fn;
            self.count_next_call_fn = false;
            let fe = self.file.ir.expr(function);
            if count_this_fn
                && let Identifier(n) = &fe.kind
                && fe.origin.kind_text() == "identifier"
            {
                self.identifier_ref_set.insert(n.fold_identifier());
            }
            // Record-op classification + (op_type, receiver text) for the emit;
            // `receiver_is_record_ref` (Q4) is set by the explicit-receiver arm.
            let mut receiver_is_record_ref = false;
            let record_op: Option<(&'static str, String)> = match &fe.kind {
                Member { object, member, .. } => {
                    // `X` or an array element `X[i]` (ENG-12, L36).
                    let recv_name = crate::record_ops::receiver_variable(&self.file.ir, *object)
                        .map(|x| x.fold_identifier());
                    let is_rec = recv_name
                        .as_ref()
                        .map(|r| self.scope.rvars.contains(r))
                        .unwrap_or(false);
                    match (is_rec, record_op_type(&member.fold_identifier())) {
                        (true, Some(op)) => {
                            // `this.x` names the global `x`, unshadowed by
                            // construction (`extract::this_receivers`).
                            receiver_is_record_ref = recv_name.as_ref().is_some_and(|r| {
                                self.scope
                                    .record_ref_vars
                                    .contains(r.strip_prefix("this.").unwrap_or(r))
                            });
                            Some((
                                op,
                                crate::record_ops::receiver_key_text(
                                    self.raw(&self.file.ir.expr(*object).origin),
                                ),
                            ))
                        }
                        _ => None,
                    }
                }
                Identifier(m) | QuotedIdentifier(m) => {
                    let m_lc = m.fold_identifier();
                    // A bare implicit-receiver call is a record op only if the method
                    // name does NOT collide with an object procedure (else it is a
                    // call to that procedure) — legacy object_procedure_names check.
                    let frame_is_rec = self.implicit.last().map(|f| f.is_record).unwrap_or(false)
                        && !self.scope.object_procedure_names.contains(&m_lc);
                    match (frame_is_rec, record_op_type(&m_lc)) {
                        (true, Some(op)) => {
                            let recv = self
                                .implicit
                                .last()
                                .map(|f| f.text.clone())
                                .unwrap_or_default();
                            Some((op, recv))
                        }
                        _ => None,
                    }
                }
                _ => None,
            };
            // ENG-173: a table procedure of the operation's name may take this call (the
            // resolver's decision, `FileBindings::table_procedure`): it is an ordinary call site,
            // and no record operation when only the procedure runs (BC 28.4: the platform cannot
            // take the call, or the procedure has exactly its types and hides it).
            let table_procedure = record_op
                .as_ref()
                .and(self.parenless_calls.table_procedure.get(&eid).copied());
            let record_op = if table_procedure == Some(true) {
                None
            } else {
                record_op
            };
            let is_record_op = record_op.is_some();
            let fname = match &fe.kind {
                Identifier(m) | QuotedIdentifier(m) => Some(m.fold_identifier()),
                _ => None,
            };
            // ENG-266: the resolver's binding of a listed platform spelling. A declared one is an
            // ordinary call (no commit, no error operation, no run). ENG-382: so is an undecided
            // one (no op, no op index; a call to unknown code).
            let platform = if is_record_op {
                PlatformBinding::NotAsked
            } else {
                self.platform_binding(eid, function)
            };
            let is_commit = !is_record_op
                && platform.firm()
                && is_commit_callee(self.file, function, self.scope.database_shadowed);
            let is_error = fname.as_deref() == Some("error") && platform.firm();
            // #160 §4.2: the site's key in this file, the resolver's `site.expr`.
            let expr_ix = u32::try_from(eid.index()).expect("an expression index fits u32");
            if is_record_op || is_commit || is_error {
                // Site-id tag: keep in sync with `l5::fingerprint::ROUTINE_SITE_TAGS`.
                let op_id = format!("{}/op{}", self.routine_id, self.op_index);
                // Error advances the op counter but is NOT mapped (legacy
                // op_id_by_node_id omits error — it renders as its cs "error" leaf).
                if !is_error {
                    self.op_id_by_expr.insert(eid, op_id.clone());
                }
                let anchor = self.anchor(&e.origin);
                let loop_stack = self.loop_stack_ids();
                // operation_sites: one entry per op (record-op/lock/commit/error-call),
                // in op-index order. Only error-call carries under_asserterror.
                let (kind, under) = if let Some((op_type, receiver)) = &record_op {
                    // PRecordOperation (pre-backfill) for record DB ops.
                    let (field_arguments, field_argument_infos) =
                        self.record_op_field_args(op_type, &args);
                    self.site_exprs.record_ops.push(expr_ix);
                    self.record_operations.push(PRecordOperation {
                        id: op_id.clone(),
                        op: op_type.to_string(),
                        record_variable_name: receiver.clone(),
                        record_variable_id: None,
                        temp_state: ts_unknown(),
                        field_arguments,
                        field_argument_infos,
                        loop_stack: loop_stack.clone(),
                        source_anchor: anchor.clone(),
                        in_until_condition: self.loop_condition == Some(LoopCondition::Until),
                        in_statement_position: self.in_stmt_position,
                        // RunTrigger literal arg of a trigger-firing op (Insert/
                        // Modify/Delete/DeleteAll → arg 0; ModifyAll → arg 2) —
                        // Some(bool) iff that arg is a boolean literal. L5/d29 input
                        // and the typed `implicit-trigger` edge's `fires`
                        // (serde-skipped).
                        run_trigger: {
                            let idx = match *op_type {
                                "Insert" | "Modify" | "Delete" | "DeleteAll" => Some(0),
                                "ModifyAll" => Some(2),
                                _ => None,
                            };
                            idx.and_then(|i| args.get(i)).and_then(|&a| {
                                match &self.file.ir.expr(a).kind {
                                    ExprKind::Literal(al_syntax::ir::Literal::Bool(b)) => Some(*b),
                                    _ => None,
                                }
                            })
                        },
                        receiver_is_record_ref,
                    });
                    let k = if *op_type == "LockTable" {
                        "lock"
                    } else {
                        "record-op"
                    };
                    (k, None)
                } else if is_commit {
                    ("commit", None)
                } else {
                    (
                        "error-call",
                        if self.assert_depth > 0 {
                            Some(true)
                        } else {
                            None
                        },
                    )
                };
                self.site_exprs.op_sites.push(expr_ix);
                self.operation_sites.push(POperationSite {
                    id: op_id,
                    kind: kind.to_string(),
                    loop_stack,
                    source_anchor: anchor,
                    under_asserterror: under,
                    control_context: None,
                    order: None,
                });
                self.op_index += 1;
            }
            if (!is_record_op || table_procedure.is_some()) && !is_commit {
                // Site-id tag: keep in sync with `l5::fingerprint::ROUTINE_SITE_TAGS`.
                let cs_id = format!("{}/cs{}", self.routine_id, self.cs_index);
                self.cs_index += 1;
                self.cs_id_by_expr.insert(eid, cs_id.clone());
                // Full PCallSite (argument_bindings filled by the post-pass).
                let (callee, callee_text) = self.classify_callee(function, &args, platform);
                let is_object_run = matches!(callee, PCallee::ObjectRun { .. });
                let argument_texts: Vec<String> = args
                    .iter()
                    .map(|&a| self.raw(&self.file.ir.expr(a).origin).to_string())
                    .collect();
                // Under `with R do`, an argument that NAMES something (a variable, a quoted
                // name, a bare `Type::Item` that may be R's option field) may be R's field: its
                // info keeps the text but no value, so no reader re-reads the name (sol round 3
                // on ENG-30: the Variant routes looked it up by name). Literals keep their value.
                let under_with = self.implicit.len() > 1;
                let argument_infos: Vec<PExpressionInfo> = args
                    .iter()
                    .map(|&a| {
                        let mut info = self.ir_expression_info(a);
                        // An explicit `Enum::"E"::Member` names its enum outright: no `with`
                        // lookup can change it, so it keeps its value (sol round 4, P3).
                        let explicit_enum = info.kind.as_str() == "qualified_enum_value"
                            && info.qualifier.as_deref().is_some_and(|q| {
                                q.trim()
                                    .get(..6)
                                    .is_some_and(|p| p.eq_ignore_ascii_case("enum::"))
                            });
                        if under_with
                            && !explicit_enum
                            && matches!(
                                info.kind.as_str(),
                                "identifier" | "quoted_identifier" | "qualified_enum_value"
                            )
                        {
                            info.kind = shared_vocab("other");
                            info.value = None;
                            info.qualifier = None;
                            info.member = None;
                        }
                        info
                    })
                    .collect();
                let under = if self.assert_depth > 0 {
                    Some(true)
                } else {
                    None
                };
                // object-run result_consumed/return_used from the call's position: a
                // bare statement does not consume (result_consumed true only under
                // asserterror; return_used false); an expression-position call does.
                let (result_consumed, object_run_return_used) = if is_object_run {
                    if self.in_stmt_position {
                        (Some(self.assert_depth > 0), Some(false))
                    } else {
                        (Some(true), Some(true))
                    }
                } else {
                    (None, None)
                };
                // The record a bare `SetAutoCalcFields` is called on
                // (`PCallSite::implicit_receiver`): the innermost record frame,
                // unless the name is one of the object's own routines. Only
                // that name is recorded (its one reader), so other bare calls
                // allocate nothing.
                let implicit_receiver = match &callee {
                    PCallee::Bare { name }
                        if name.eq_fold_identifier("setautocalcfields")
                            && !self
                                .scope
                                .object_procedure_names
                                .contains(&name.fold_identifier()) =>
                    {
                        self.implicit
                            .iter()
                            .rev()
                            .find(|f| f.is_record)
                            .map(|f| f.text.clone())
                    }
                    _ => None,
                };
                // ENG-175: the whole variables a ternary receiver or argument may be.
                // A receiver only through a method that binds it, as a plain receiver (Fable: a
                // ternary receiver of `Count()` or `Field(1)` moves nothing).
                let receiver_expr = match &self.file.ir.expr(function).kind {
                    Member { object, member, .. }
                        if crate::program::body::features::recref_bind(member).is_some() =>
                    {
                        Some(*object)
                    }
                    _ => None,
                };
                let ternary_holders: Vec<String> = receiver_expr
                    .into_iter()
                    .chain(args.iter().copied())
                    .filter(|&x| ternary_leaves(self.file, x) != [x])
                    .flat_map(|x| ternary_leaves(self.file, x))
                    .filter(|&leaf| is_variable_spelling(self.file, leaf))
                    .map(|leaf| self.raw(&self.file.ir.expr(leaf).origin).to_string())
                    .collect();
                let loop_condition = self.loop_condition;
                let varying_names = match self.file.ir.call_is_tainted(eid) {
                    true => names_in(self.raw(&e.origin)),
                    false => Vec::new(),
                };
                let key_checked = self.key_checked.contains(&eid);
                let rare = (implicit_receiver.is_some()
                    || key_checked
                    || !ternary_holders.is_empty()
                    || !varying_names.is_empty()
                    || under_with
                    || loop_condition.is_some())
                .then(|| {
                    Box::new(crate::program::body::features::PCallSiteRare {
                        implicit_receiver,
                        ternary_holders,
                        consistent: None,
                        under_with,
                        unmodelled_table_write: false,
                        own_run: None,
                        raises: None,
                        key_checked,
                        loop_condition,
                        varying_names,
                    })
                });
                self.site_exprs.calls.push(expr_ix);
                self.call_sites.push(PCallSite {
                    id: cs_id,
                    operation_id: String::new(),
                    callee_text,
                    callee,
                    argument_texts,
                    argument_infos,
                    argument_bindings: Vec::new(),
                    loop_stack: self.loop_stack_ids(),
                    source_anchor: self.anchor(&e.origin),
                    result_consumed,
                    object_run_return_used,
                    under_asserterror: under,
                    control_context: None,
                    order: None,
                    in_statement_position: self.in_stmt_position,
                    result_tested: self.tested_calls.contains(&eid),
                    receiver_temp_state: None,
                    rare,
                    // Set after resolution (`program_calls`), never here.
                    start_may_fail: false,
                    checked_run: false,
                    write_txn_query: false,
                    try_call: false,
                    runs_own_procedure: false,
                    unmodelled_write_txn: false,
                    platform,
                });
                self.cs_arg_exprs.push(args.clone());
                // `implicit` holds the base `Rec` seed frame (always one, pushed where the
                // context is built) plus one frame per enclosing `with`.
                self.cs_under_with.push(self.implicit.len() > 1);
            }
            // Recurse: a member-call RECEIVER is a value ref; a bare callee name is not.
            // Sub-expressions (receiver, args) are EXPRESSION position (consumed).
            self.in_stmt_position = false;
            match &self.file.ir.expr(function).kind {
                Member { object, .. } => {
                    let object = *object;
                    // Walk the receiver for a parens call (legacy harvests its
                    // identifier-refs), or when it is itself a chained call (legacy
                    // `chained_receiver_descent` visits the inner call regardless).
                    let object_is_call = matches!(self.file.ir.expr(object).kind, Call { .. });
                    // ENG-1226: or when it holds more than names (`R[F()].Reset;`): code runs there.
                    if is_parens_call || object_is_call || !is_dotted_name(self.file, object) {
                        // Chained-call receiver → harvest its function name (legacy
                        // collect_identifiers_from counts the receiver subtree).
                        if object_is_call {
                            self.count_next_call_fn = true;
                        }
                        self.walk_expr(object);
                    }
                }
                // A PARENLESS bare-identifier call (`Modify;`) is a standalone
                // `identifier` node in legacy — its main visit counts it as a value
                // ref BEFORE the record-op routing. A parens `Foo()` callee is NOT
                // counted (the call_expression is not an identifier node).
                Identifier(n) if !is_parens_call && fe.origin.kind_text() == "identifier" => {
                    self.identifier_ref_set.insert(n.fold_identifier());
                }
                Identifier(_) | QuotedIdentifier(_) => {}
                _ => self.walk_expr(function),
            }
            // D1: the arguments that name a field of the receiver are the
            // method's fact, not implicit field reads of `Rec`.
            if let Some(args_at) = self.field_naming_args(function) {
                let marked = match args_at {
                    super::record_op::FieldArgs::First => &args[..args.len().min(1)],
                    super::record_op::FieldArgs::All => &args[..],
                };
                self.field_arg_exprs.extend(marked.iter().copied());
            }
            for a in args {
                self.walk_expr(a);
            }
            return;
        }
        match &e.kind {
            Member {
                object,
                member,
                member_origin,
            } => {
                // Value-position `X.Field` where X is a record var → field access,
                // anchored on the member_expression. Enum-scope refs go through the
                // QualifiedEnum arm (object recursed directly), never here.
                // ENG-779: `this.G.Field` is a field of the global `G`, named as `G`'s record
                // operations name it (`record_ops::receiver_key_text`).
                let on_record = match &self.file.ir.expr(*object).kind {
                    Identifier(x) | QuotedIdentifier(x) => {
                        self.scope.frvars.contains(&x.fold_identifier())
                    }
                    Member {
                        object: this,
                        member: x,
                        ..
                    } => {
                        is_this(self.file, *this)
                            && self.scope.frvars.contains(
                                &crate::record_ops::this_key(&strip_quotes(x)).fold_identifier(),
                            )
                    }
                    _ => false,
                };
                if on_record {
                    let record_variable_name = crate::record_ops::receiver_key_text(
                        self.raw(&self.file.ir.expr(*object).origin),
                    );
                    let quoted = self.file.ir.member_origin(*member_origin).kind_text()
                        == "quoted_identifier";
                    let field_name = if quoted {
                        strip_quotes(member)
                    } else {
                        member.clone()
                    };
                    let source_anchor = self.anchor(&e.origin);
                    let (access, raises) = self.access_of(eid);
                    self.field_accesses.push(PFieldAccess {
                        record_variable_name,
                        field_name,
                        source_anchor,
                        access,
                        raises,
                    });
                }
                let object = *object;
                self.walk_expr(object);
            }
            QualifiedEnum { enum_type, .. } => {
                let enum_type = *enum_type;
                match &self.file.ir.expr(enum_type).kind {
                    Member { object, .. } => {
                        let object = *object;
                        self.walk_expr(object);
                    }
                    // A bare-identifier enum TYPE name (`DataScope::Company`) is NOT a
                    // value ref — legacy excludes the enum_type field identifier.
                    Identifier(_) | QuotedIdentifier(_) => {}
                    _ => self.walk_expr(enum_type),
                }
            }
            Binary { op, lhs, rhs } => {
                let (op, lhs, rhs) = (*op, *lhs, *rhs);
                self.walk_expr(lhs);
                self.walk_expr(rhs);
                if matches!(op, BinaryOp::Div | BinaryOp::IntDiv | BinaryOp::Mod) {
                    self.note_division(eid, &e.origin, rhs);
                }
            }
            Unary { operand, .. } => {
                let operand = *operand;
                self.walk_expr(operand);
            }
            Parenthesized(x) => {
                let x = *x;
                self.walk_expr(x);
            }
            Index { base, index } => {
                let (base, index) = (*base, *index);
                self.walk_expr(base);
                self.walk_expr(index);
            }
            RangeExpr { start, end } => {
                let (start, end) = (*start, *end);
                self.walk_expr(start);
                self.walk_expr(end);
            }
            Ternary { .. } | TypeOp { .. } | List(_) => {
                for c in e.kind.children() {
                    self.walk_expr(c);
                }
            }
            // Value-reference identifier (lc, deduped) — legacy counts only plain
            // `identifier` nodes, NOT keyword_identifier/quoted_identifier.
            Identifier(name) => {
                if e.origin.kind_text() == "identifier" {
                    self.identifier_ref_set.insert(name.fold_identifier());
                }
                self.implicit_field_access(eid, name);
            }
            QuotedIdentifier(name) => {
                self.implicit_field_access(eid, name);
            }
            // `Keyword::Name` (database_reference): the object-type keyword is excluded,
            // but an UNQUOTED table_name identifier is a value ref.
            DatabaseReference(text, _) => {
                if let Some(last) = text.rsplit("::").next() {
                    let t = last.trim();
                    if !t.starts_with('"') {
                        self.identifier_ref_set.insert(t.fold_identifier());
                    }
                }
            }
            _ => {}
        }
    }
}

/// Walk the routine body, producing the op/cs id maps + has_branching + the
/// anchored `loops` and `field_accesses`. Site ids are numbered from `base`
/// ([`SiteIdBase`]).
#[allow(clippy::too_many_arguments)]
pub fn walk_spine(
    file: &AlFile,
    object_idx: usize,
    routine: &RoutineDecl,
    routine_id: &str,
    source: &str,
    cols: &Utf16Cols,
    source_unit_id: &str,
    source_table_name: Option<&str>,
    parenless_calls: &crate::program::resolve::full::FileBindings,
    base: SiteIdBase,
) -> IrSpine {
    let (scope, implicit_rec) = build_scope(file, object_idx, routine, source_table_name);
    let mut ctx = SpineCtx {
        file,
        parenless_calls,
        object_idx,
        routine,
        key_checked: HashSet::new(),
        scope: &scope,
        routine_id,
        source,
        cols,
        source_unit_id,
        base,
        op_index: base.op,
        cs_index: base.cs,
        loop_count: 0,
        has_branching: false,
        // Base implicit frame: an object with an implicit `Rec` (table/tableext/
        // pageext, page-with-SourceTable, codeunit-TableNo) seeds a record frame so a
        // bare record-op call resolves to `Rec`.
        // ENG-246: the implicit record's own name (`Rec`, or a reserved one when the routine shadows `Rec`), so a
        // bare record operation binds to it and never to a declared `Rec`.
        implicit: vec![ImplicitFrame {
            is_record: implicit_rec,
            text: implicit_rec_name(
                &file.objects[object_idx],
                routine,
                has_own_record_rec(&file.objects[object_idx], source_table_name),
            ),
        }],
        cur_loops: Vec::new(),
        op_id_by_expr: HashMap::new(),
        cs_id_by_expr: HashMap::new(),
        loops: Vec::new(),
        field_accesses: Vec::new(),
        implicit_field_accesses: Vec::new(),
        field_arg_exprs: HashSet::new(),
        var_assignments: Vec::new(),
        condition_references: Vec::new(),
        identifier_ref_set: HashSet::new(),
        unreachable_statements: Vec::new(),
        unreachable_index: base.unreachable,
        error_readings: error_readings(file, object_idx, routine, parenless_calls),
        currreport_is_platform: matches!(
            file.objects[object_idx].kind,
            ObjectKind::Report | ObjectKind::ReportExtension
        ) && !shadows_implicit_rec(
            &file.objects[object_idx],
            routine,
            true,
            "currreport",
        ),
        in_report: matches!(
            file.objects[object_idx].kind,
            ObjectKind::Report | ObjectKind::ReportExtension
        ),
        record_operations: Vec::new(),
        operation_sites: Vec::new(),
        assert_depth: 0,
        in_stmt_position: false,
        tested_calls: HashSet::new(),
        count_next_call_fn: false,
        loop_condition: None,
        call_sites: Vec::new(),
        site_exprs: Default::default(),
        cs_arg_exprs: Vec::new(),
        cs_under_with: Vec::new(),
        bare_assigns: Vec::new(),
        assign_target: None,
        assign_raises: None,
        value_labels: HashMap::new(),
        divisions: Vec::new(),
    };
    if let Some(b) = routine.body {
        ctx.walk_block(b);
    }
    // Two-phase numbering: each call site's operation_id = op{op_count + i}, where
    // op_count is the final op total and i the call-site index (legacy body_walk tail).
    let op_count = ctx.op_index;
    for (i, cs) in ctx.call_sites.iter_mut().enumerate() {
        // Site-id tag: keep in sync with `l5::fingerprint::ROUTINE_SITE_TAGS`.
        cs.operation_id = format!("{}/op{}", routine_id, op_count + i as u32);
    }
    // The next declaration of this id starts after every number minted here:
    // the call sites' `operation_id`s follow the ops.
    let call_count = u32::try_from(ctx.call_sites.len()).expect("a call-site count fits u32");
    // ENG-1226: the divisions come last, so no other site's number depends on one.
    let mut next_op = op_count + call_count;
    let mut division_by_expr = HashMap::new();
    for (key, mut site) in ctx.divisions {
        // Site-id tag: keep in sync with `l5::fingerprint::ROUTINE_SITE_TAGS`.
        site.id = format!("{routine_id}/op{next_op}");
        next_op += 1;
        division_by_expr.insert(key, site.id.clone());
        let expr_ix = u32::try_from(key.index()).expect("an expression index fits u32");
        ctx.site_exprs.op_sites.push(expr_ix);
        ctx.operation_sites.push(site);
    }
    let next_base = SiteIdBase {
        op: next_op,
        cs: ctx.cs_index,
        loops: base.loops + u32::try_from(ctx.loops.len()).expect("a loop count fits u32"),
        unreachable: ctx.unreachable_index,
    };
    // Post-pass ordering to match legacy: var_assignments by source anchor,
    // condition_references by reference anchor, identifier_references sorted+deduped.
    let mut var_assignments = ctx.var_assignments;
    var_assignments.sort_by(|a, b| {
        (a.source_anchor.start_line, a.source_anchor.start_column)
            .cmp(&(b.source_anchor.start_line, b.source_anchor.start_column))
    });
    let mut condition_references = ctx.condition_references;
    condition_references.sort_by(|a, b| {
        (
            a.reference_anchor.start_line,
            a.reference_anchor.start_column,
        )
            .cmp(&(
                b.reference_anchor.start_line,
                b.reference_anchor.start_column,
            ))
    });
    let mut identifier_references: Vec<String> = ctx.identifier_ref_set.into_iter().collect();
    identifier_references.sort();
    IrSpine {
        op_id_by_expr: ctx.op_id_by_expr,
        division_by_expr,
        cs_id_by_expr: ctx.cs_id_by_expr,
        has_branching: ctx.has_branching,
        loop_count: ctx.loop_count,
        loops: ctx.loops,
        field_accesses: ctx.field_accesses,
        implicit_field_accesses: ctx.implicit_field_accesses,
        var_assignments,
        condition_references,
        identifier_references,
        unreachable_statements: ctx.unreachable_statements,
        error_readings: ctx.error_readings,
        record_operations: ctx.record_operations,
        operation_sites: ctx.operation_sites,
        call_sites: ctx.call_sites,
        site_exprs: ctx.site_exprs,
        cs_arg_exprs: ctx.cs_arg_exprs,
        cs_under_with: ctx.cs_under_with,
        value_labels: ctx.value_labels,
        next_base,
    }
}

/// [`IrWalk::ir_expression_info`] over a file and its source (r3 E2: the
/// statement tree reads labels the same way).
fn expression_info(file: &AlFile, source: &str, eid: ExprId) -> PExpressionInfo {
    use ExprKind::*;
    let raw = |o: &Origin| &source[o.byte()];
    use crate::program::str_pool::SharedStr;
    let e = file.ir.expr(eid);
    // ENG-85: one allocation for the text; `value`/`member` share it (or each other) when equal.
    let text: SharedStr = raw(&e.origin).into();
    let strip_q = |s: &str| -> SharedStr {
        let t = s.trim_matches(|c| c == '"' || c == '\'');
        if t == text.as_str() {
            text.clone()
        } else {
            t.into()
        }
    };
    let mut value = None;
    let mut qualifier = None;
    let mut member = None;
    let kind = match &e.kind {
        Literal(al_syntax::ir::Literal::Text(_)) => {
            value = Some(strip_q(&text));
            "string_literal"
        }
        QuotedIdentifier(_) => {
            value = Some(strip_q(&text));
            "quoted_identifier"
        }
        Literal(al_syntax::ir::Literal::Int(_)) => {
            value = Some(text.clone());
            "integer"
        }
        Literal(al_syntax::ir::Literal::Decimal(_)) => {
            value = Some(text.clone());
            "decimal"
        }
        Literal(al_syntax::ir::Literal::Bool(_)) => {
            value = Some(text.clone());
            "boolean"
        }
        Identifier(_) if e.origin.kind_text() == "identifier" => {
            value = Some(text.clone());
            "identifier"
        }
        QualifiedEnum {
            enum_type,
            value: v,
        } => {
            qualifier = Some(raw(&file.ir.expr(*enum_type).origin).into());
            let m = strip_q(v);
            member = Some(m.clone());
            value = Some(m);
            "qualified_enum_value"
        }
        DatabaseReference(t, _) => {
            if let Some((kw, tn)) = t.split_once("::") {
                qualifier = Some(kw.trim().into());
                let m = strip_q(tn.trim());
                member = Some(m.clone());
                value = Some(m);
            }
            "database_reference"
        }
        Unary { operand, .. } => {
            // signed numeric literal → the signed text, else None.
            if matches!(
                &file.ir.expr(*operand).kind,
                Literal(al_syntax::ir::Literal::Int(_))
                    | Literal(al_syntax::ir::Literal::Decimal(_))
            ) {
                value = Some(text.clone());
            }
            "unary_expression"
        }
        Member { .. } => "member_expression",
        Call { .. } => "call_expression",
        Parenthesized(_) => "parenthesized_expression",
        _ => "other",
    };
    PExpressionInfo {
        kind: shared_vocab(kind),
        text,
        value,
        qualifier,
        member,
    }
}

// ---- CFN (statement_tree) as a real PCFNNode ----

/// r3 E2: a flow fact's condition text: `raw` with whitespace folded, cut at
/// [`FLOW_TEXT_MAX`] characters (a longer one ends in `…`).
fn flow_text(raw: &str) -> Box<str> {
    let mut text: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() > FLOW_TEXT_MAX {
        text = text.chars().take(FLOW_TEXT_MAX - 1).collect::<String>() + "…";
    }
    text.into()
}

pub(crate) fn cfn_node(kind: &str) -> PCFNNode {
    PCFNNode {
        kind: kind.to_string(),
        operation_id: None,
        callsite_id: None,
        condition_guard: None,
        condition_leaves: None,
        children: None,
        else_children: None,
        rare: None,
        source_range: None,
        flow: None,
    }
}

/// Builds the real `PCFNNode` statement_tree from the IR + the op/cs id maps.
pub struct IrCfn<'a> {
    pub file: &'a AlFile,
    pub spine: &'a IrSpine,
    pub cols: &'a Utf16Cols<'a>,
    /// The file's source: r3 E2's condition texts and labels.
    pub source: &'a str,
    /// How many `with` bodies enclose the statement being built. Inside `with R do`, an
    /// unqualified name may be one of R's fields rather than the local or parameter of that
    /// name, so no fact that READS a name as a condition (a guard, a junction, a value test, a
    /// `case` scrutinee) is emitted there: every frame reader then refuses it at once (sol on
    /// ENG-30). E2 already builds no program for a routine with a `with`. Facts that record a WRITE (loop variables, assignment
    /// targets) stay, which only makes the readers more conservative.
    /// shortcut: refuses every name under `with`; resolving R's fields (bind where R's table
    /// has no field of that name) is ENG-141's.
    pub with_depth: std::cell::Cell<usize>,
}

impl<'a> IrCfn<'a> {
    /// Whether a name read here may be a `with` receiver's field ([`Self::with_depth`]).
    fn under_with(&self) -> bool {
        self.with_depth.get() > 0
    }

    fn ir(&self) -> &al_syntax::ir::Ir {
        &self.file.ir
    }

    /// r3 E2: `e` as the within-routine value flow reads it
    /// ([`FlowExpr`]). A call written without parentheses is never a
    /// variable (the walk gave it a call-site id).
    fn flow_expr(&self, mut e: ExprId) -> FlowExpr {
        use ExprKind::*;
        while let Parenthesized(x) = &self.ir().expr(e).kind {
            e = *x;
        }
        if let Some(t) = self.type_test(e) {
            return t;
        }
        if self.spine.cs_id_by_expr.contains_key(&e) {
            return FlowExpr::Unknown;
        }
        let bx = |x: FlowExpr| Box::new(x);
        match &self.ir().expr(e).kind {
            Literal(al_syntax::ir::Literal::Bool(b)) => FlowExpr::Bool(*b),
            Literal(al_syntax::ir::Literal::Int(_)) | QualifiedEnum { .. } | Unary { .. }
                if !matches!(
                    &self.ir().expr(e).kind,
                    Unary {
                        op: UnaryOp::Not,
                        ..
                    }
                ) =>
            {
                ValueLabel::of_info(&expression_info(self.file, self.source, e))
                    .map_or(FlowExpr::Unknown, FlowExpr::Label)
            }
            Identifier(_) | QuotedIdentifier(_) => {
                self.bare_name(e).map_or(FlowExpr::Unknown, FlowExpr::Var)
            }
            Unary {
                op: UnaryOp::Not,
                operand,
            } => FlowExpr::Not(bx(self.flow_expr(*operand))),
            Binary { op, lhs, rhs } => match op {
                BinaryOp::And => FlowExpr::And(bx(self.flow_expr(*lhs)), bx(self.flow_expr(*rhs))),
                BinaryOp::Or => FlowExpr::Or(bx(self.flow_expr(*lhs)), bx(self.flow_expr(*rhs))),
                BinaryOp::Eq | BinaryOp::Ne => FlowExpr::Cmp {
                    equal: *op == BinaryOp::Eq,
                    lhs: bx(self.flow_expr(*lhs)),
                    rhs: bx(self.flow_expr(*rhs)),
                },
                BinaryOp::In => match &self.ir().expr(*rhs).kind {
                    List(items) => FlowExpr::In(
                        bx(self.flow_expr(*lhs)),
                        items.iter().map(|&i| self.flow_expr(i)).collect(),
                    ),
                    _ => FlowExpr::Unknown,
                },
                _ => FlowExpr::Unknown,
            },
            _ => FlowExpr::Unknown,
        }
    }

    /// Round-4 literal routes: `V.IsX` or `V.IsX()` (no argument), `V` a bare
    /// identifier and the member one of AL's `Variant` type tests, as
    /// [`FlowExpr::TypeTest`]. The reader decides whether `V` is a tracked
    /// `Variant` (a record's `IsTemporary` is no type test, and stays
    /// unknown).
    fn type_test(&self, e: ExprId) -> Option<FlowExpr> {
        use ExprKind::*;
        let member_expr = match &self.ir().expr(e).kind {
            Call { function, args } if args.is_empty() => *function,
            Member { .. } => e,
            _ => return None,
        };
        let Member { object, member, .. } = &self.ir().expr(member_expr).kind else {
            return None;
        };
        let method = member.trim().trim_matches('"').fold_identifier();
        if !crate::engine::l5::literal_reach::values::VARIANT_TESTS.contains(&method.as_str()) {
            return None;
        }
        let var = self.bare_name(*object)?;
        Some(FlowExpr::TypeTest { var, method })
    }

    /// r3 E2: a condition's [`FlowFact::Cond`]: its value and its source text,
    /// whitespace folded and cut at [`FLOW_TEXT_MAX`] characters.
    fn flow_cond(&self, e: ExprId) -> Option<Box<FlowFact>> {
        // Not gated by `with`: E2 builds no program for a routine with a `with`
        // (`literal_flow::FlowProgram::build`), and the text is a witness's guard display.
        Some(Box::new(FlowFact::Cond {
            expr: self.flow_expr(e),
            text: flow_text(self.expr_text(e)),
        }))
    }

    /// An expression's source text as written.
    fn expr_text(&self, e: ExprId) -> &str {
        &self.source[self.ir().expr(e).origin.byte()]
    }

    /// A loop's [`FlowFact::Loop`]: its condition as written (`raw`), folded
    /// as a [`FlowFact::Cond`]'s text is, and (ENG-254) a `repeat`'s `until`
    /// condition as an expression.
    fn flow_loop(raw: &str, until: Option<FlowExpr>) -> Option<Box<FlowFact>> {
        Some(Box::new(FlowFact::Loop {
            text: flow_text(raw),
            until,
        }))
    }

    /// The node's TRUE source range `(startLine, startColumn, endLine, endColumn)` in
    /// the PAnchor basis (0-based row, utf16 column) — the SAME basis the legacy
    /// `cfn.rs` `range_of` produces. The L4 branch-aware walker reads this (serde-skip
    /// `PCFNNode.source_range`) to attribute field accesses to the right block level;
    /// WITHOUT it, `node_range` reconstructs a too-narrow range from op/cs leaves only
    /// and drops statement-level field reads (the L3-swap r3a2 divergence).
    fn range_of(&self, origin: &Origin) -> Option<(u32, u32, u32, u32)> {
        Some((
            origin.start.row,
            self.cols
                .col(origin.start.row as usize, origin.start.column as usize),
            origin.end.row,
            self.cols
                .col(origin.end.row as usize, origin.end.column as usize),
        ))
    }

    fn block_items(&self, bid: BlockId) -> Vec<PCFNNode> {
        let mut out = Vec::new();
        for item in &self.file.ir.block(bid).items {
            match item {
                BlockItem::Stmt(s) => {
                    if let Some(c) = self.build_statement(*s) {
                        out.push(c);
                    }
                }
                BlockItem::Preproc(g) => out.push(self.build_preproc(g)),
            }
        }
        out
    }

    /// A statement-position `#if` chain (engine limits B2): its branches are
    /// alternatives, a build compiles at most one. It is a `case` with no
    /// scrutinee (no condition leaves, flow fact or value fact), one `case-branch`
    /// per branch. With no implicit empty branch (`#else` present, or a branch the
    /// build context decides true) the last branch is the case's else, so the
    /// case is exhaustive; otherwise the no-match path falls through, as a `case`
    /// without `else` does. Every walker of the tree already reads a `case` this
    /// way, so none treats the branches as one sequence.
    fn build_preproc(&self, g: &al_syntax::ir::PreprocGroup) -> PCFNNode {
        let last = g.branches.len().saturating_sub(1);
        let branches = g
            .branches
            .iter()
            .enumerate()
            .map(|(i, &bid)| {
                let mut b = cfn_node("case-branch");
                if i == last && !g.falls_through {
                    b.rare_mut().is_case_else = true;
                }
                b.source_range = self.range_of(&self.ir().block(bid).origin);
                b.children = Some(vec![self.build_block(bid)]);
                b
            })
            .collect();
        let mut n = cfn_node("case");
        n.rare_mut().is_preproc = true;
        n.source_range = self.range_of(&g.origin);
        n.children = Some(branches);
        n
    }

    pub fn build_block(&self, bid: BlockId) -> PCFNNode {
        let mut n = cfn_node("block");
        n.source_range = self.range_of(&self.ir().block(bid).origin);
        n.children = Some(self.block_items(bid));
        n
    }

    /// ENG-80 (spec §4.1): whether call `call` is an `Error(...)` that raises on every
    /// run ([`ErrorReading::Terminates`]); every other call, `Error` included, is a call.
    fn terminates(&self, call: ExprId) -> bool {
        self.spine.error_readings.get(&call) == Some(&ErrorReading::Terminates)
    }

    fn harvest_receiver(&self, function: ExprId, out: &mut Vec<PCFNNode>) {
        use ExprKind::*;
        if let Member { object, .. } = &self.ir().expr(function).kind
            && matches!(&self.ir().expr(*object).kind, Call { .. } | Member { .. })
        {
            self.harvest(*object, out);
        }
    }

    /// The leaf of the division `key` ([`IrSpine::division_by_expr`]).
    fn division_leaf(&self, key: ExprId) -> Option<PCFNNode> {
        let mut leaf = cfn_node("op");
        leaf.operation_id = Some(self.spine.division_by_expr.get(&key)?.clone());
        leaf.flow = Some(Box::new(FlowFact::Division));
        Some(leaf)
    }

    fn harvest(&self, eid: ExprId, out: &mut Vec<PCFNNode>) {
        use ExprKind::*;
        let e = self.ir().expr(eid);
        // A parens-less call: the walk gave the read itself a call-site id, an operation id (a
        // record operation: `if L.FINDSET then`, `until L.NEXT = 0`; ENG-177: it was no leaf at
        // all, so every reader of the tree missed it), or both (a table procedure may run).
        if !matches!(e.kind, Call { .. }) {
            let op = self.spine.op_id_by_expr.get(&eid);
            let cs = self.spine.cs_id_by_expr.get(&eid);
            let leaf = match (op, cs) {
                (Some(op), Some(cs)) => Some(self.either_op_or_call(op, cs, &[], &e.origin)),
                (Some(op), None) => {
                    let mut leaf = cfn_node("op");
                    leaf.operation_id = Some(op.clone());
                    Some(leaf)
                }
                (None, Some(cs)) => {
                    let mut leaf = cfn_node("call");
                    leaf.callsite_id = Some(cs.clone());
                    Some(leaf)
                }
                (None, None) => None,
            };
            if let Some(leaf) = leaf {
                self.harvest_receiver(eid, out);
                out.push(leaf);
                return;
            }
        }
        match &e.kind {
            Call { function, args } => {
                if let (Some(op), Some(cs)) = (
                    self.spine.op_id_by_expr.get(&eid),
                    self.spine.cs_id_by_expr.get(&eid),
                ) {
                    let mut inner = Vec::new();
                    for a in args {
                        self.harvest(*a, &mut inner);
                    }
                    self.harvest_receiver(*function, out);
                    let mut either = self.either_op_or_call(op, cs, args, &e.origin);
                    if !inner.is_empty() {
                        either.condition_leaves = Some(inner);
                    }
                    out.push(either);
                    return;
                }
                if let Some(op) = self.spine.op_id_by_expr.get(&eid) {
                    let mut inner = Vec::new();
                    for a in args {
                        self.harvest(*a, &mut inner);
                    }
                    self.harvest_receiver(*function, out);
                    let mut leaf = cfn_node("op");
                    leaf.operation_id = Some(op.clone());
                    if !inner.is_empty() {
                        leaf.condition_leaves = Some(inner);
                    }
                    out.push(leaf);
                    return;
                }
                if let Some(cs) = self.spine.cs_id_by_expr.get(&eid) {
                    let mut inner = Vec::new();
                    for a in args {
                        self.harvest(*a, &mut inner);
                    }
                    self.harvest_receiver(*function, out);
                    let mut leaf = cfn_node(if self.terminates(eid) {
                        "error"
                    } else {
                        "call"
                    });
                    leaf.callsite_id = Some(cs.clone());
                    leaf.flow = self.flow_args(args);
                    if !inner.is_empty() {
                        leaf.condition_leaves = Some(inner);
                    }
                    out.push(leaf);
                    return;
                }
                self.harvest(*function, out);
                for a in args {
                    self.harvest(*a, out);
                }
            }
            Member { object, .. } => self.harvest(*object, out),
            Binary { lhs, rhs, .. } => {
                self.harvest(*lhs, out);
                self.harvest(*rhs, out);
                out.extend(self.division_leaf(eid));
            }
            Unary { operand, .. } => self.harvest(*operand, out),
            Parenthesized(x) => self.harvest(*x, out),
            Index { base, index } => {
                self.harvest(*base, out);
                self.harvest(*index, out);
            }
            QualifiedEnum { enum_type, .. } => self.harvest(*enum_type, out),
            RangeExpr { start, end } => {
                self.harvest(*start, out);
                self.harvest(*end, out);
            }
            Ternary {
                cond,
                then_value,
                else_value,
            } => {
                self.harvest(*cond, out);
                // #343: only one alternative runs.
                let start = out.len();
                self.harvest(*then_value, out);
                let mid = out.len();
                self.harvest(*else_value, out);
                for (k, l) in out[start..].iter_mut().enumerate() {
                    let rare = l.rare_mut();
                    rare.path_hint = Some(PathHint::MayRun);
                    // ENG-177 (sol r1): which alternative (a nested ternary keeps its own).
                    rare.ternary_arm
                        .get_or_insert((eid.index(), start + k < mid));
                }
            }
            TypeOp { .. } | List(_) => {
                for c in e.kind.children() {
                    self.harvest(c, out);
                }
            }
            _ => {}
        }
    }

    fn build_stmt_call(&self, eid: ExprId) -> PCFNNode {
        use ExprKind::*;
        let e = self.ir().expr(eid);
        let Call { function, args } = &e.kind else {
            return cfn_node("other");
        };
        let mut pre = Vec::new();
        self.harvest_receiver(*function, &mut pre);
        for a in args {
            self.harvest(*a, &mut pre);
        }
        let mut leaf = if let (Some(op), Some(cs)) = (
            self.spine.op_id_by_expr.get(&eid),
            self.spine.cs_id_by_expr.get(&eid),
        ) {
            self.either_op_or_call(op, cs, args, &e.origin)
        } else if let Some(op) = self.spine.op_id_by_expr.get(&eid) {
            let mut l = cfn_node("op");
            l.operation_id = Some(op.clone());
            l
        } else if let Some(cs) = self.spine.cs_id_by_expr.get(&eid) {
            let mut l = cfn_node(if self.terminates(eid) {
                "error"
            } else {
                "call"
            });
            l.callsite_id = Some(cs.clone());
            l.flow = self.flow_args(args);
            l
        } else {
            let mut l = cfn_node("other");
            l.flow = Some(Box::new(FlowFact::Opaque));
            l
        };
        if !pre.is_empty() {
            leaf.condition_leaves = Some(pre);
        }
        if matches!(
            self.spine.error_readings.get(&eid),
            Some(ErrorReading::MayRaise(_))
        ) {
            return self.call_then_may_raise(leaf, &e.origin);
        }
        leaf
    }

    /// ENG-80 (spec §4.1): an `Error(...)` not proven to raise on every run. The call
    /// runs (its arguments are evaluated on every path), then the routine may raise or
    /// go on: a one-branch `case` with no scrutinee and no `else` (the group encoding)
    /// holding a bare `error` leaf with no site. Every walker then keeps the raising
    /// exit state, reads `all_paths_error` false, and keeps the call on the success
    /// path. The synthetic nodes take a zero-width range at the call's end, so a
    /// source-order sort puts them after the call and before the next statement, and
    /// they hold no field access.
    /// ENG-173: a call that may run the platform record operation `op` or the table procedure of
    /// its name at call site `cs` (both can take it; alc ranks the conversions, which is not
    /// modelled): either runs, never both. An `if` with no condition of its own (its arguments,
    /// read first, are the caller's to attach as the node's condition leaves), the operation in
    /// one branch and the call in the other, so every walker joins the two (sol r2 on ENG-173:
    /// the operation alone hid the call from the L4 walker and the operation order).
    fn either_op_or_call(&self, op: &str, cs: &str, args: &[ExprId], origin: &Origin) -> PCFNNode {
        let range = self.range_of(origin);
        let branch = |leaf: PCFNNode| {
            let mut b = cfn_node("block");
            b.source_range = range;
            b.children = Some(vec![leaf]);
            b
        };
        let mut op_leaf = cfn_node("op");
        op_leaf.operation_id = Some(op.to_string());
        let mut call_leaf = cfn_node("call");
        call_leaf.callsite_id = Some(cs.to_string());
        call_leaf.flow = self.flow_args(args);
        let mut either = cfn_node("if");
        either.source_range = range;
        either.children = Some(vec![branch(op_leaf)]);
        either.else_children = Some(vec![branch(call_leaf)]);
        either
    }

    fn call_then_may_raise(&self, mut call: PCFNNode, origin: &Origin) -> PCFNNode {
        call.source_range = self.range_of(origin);
        let end = call.source_range.map(|(_, _, el, ec)| (el, ec, el, ec));
        let node = |kind: &str, children: Option<Vec<PCFNNode>>| {
            let mut n = cfn_node(kind);
            n.source_range = end;
            n.children = children;
            n
        };
        let raise = node(
            "case",
            Some(vec![node(
                "case-branch",
                Some(vec![node("block", Some(vec![node("error", None)]))]),
            )]),
        );
        let mut both = cfn_node("block");
        both.children = Some(vec![call, raise]);
        both
    }

    /// r3 E2: a call's [`FlowFact::Args`]; `None` when no argument is one the
    /// value flow reads (the common case keeps no allocation).
    fn flow_args(&self, args: &[ExprId]) -> Option<Box<FlowFact>> {
        let flow: Vec<FlowExpr> = args.iter().map(|&a| self.flow_expr(a)).collect();
        flow.iter()
            .any(|f| *f != FlowExpr::Unknown)
            .then(|| Box::new(FlowFact::Args(flow)))
    }

    /// G36: `(R folded, N)` when `cond` is `not R.FieldExist(N)` (through
    /// parentheses, `N` an integer literal) and `then_block` is a lone `exit`.
    fn field_exit_guard(&self, cond: ExprId, then_block: BlockId) -> Option<(String, i64)> {
        use ExprKind::*;
        let [BlockItem::Stmt(s)] = self.ir().block(then_block).items.as_slice() else {
            return None;
        };
        if !matches!(self.ir().stmt(*s).kind, al_syntax::ir::StmtKind::Exit(_)) {
            return None;
        }
        let strip = |mut e: ExprId| {
            while let Parenthesized(x) = &self.ir().expr(e).kind {
                e = *x;
            }
            e
        };
        let Unary {
            op: UnaryOp::Not,
            operand,
        } = &self.ir().expr(strip(cond)).kind
        else {
            return None;
        };
        let Call { function, args } = &self.ir().expr(strip(*operand)).kind else {
            return None;
        };
        let [arg] = args.as_slice() else {
            return None;
        };
        let Member { object, member, .. } = &self.ir().expr(*function).kind else {
            return None;
        };
        if !member.eq_fold_identifier("fieldexist") {
            return None;
        }
        let receiver = match &self.ir().expr(*object).kind {
            Identifier(n) | QuotedIdentifier(n) => n.fold_identifier(),
            _ => return None,
        };
        let Literal(al_syntax::ir::Literal::Int(n)) = &self.ir().expr(strip(*arg)).kind else {
            return None;
        };
        Some((receiver, n.trim().parse().ok()?))
    }

    /// G34: `(R folded, [T folded])` when `cond` is `R.Number <> Database::"T"`
    /// (either side, through parentheses) and `then_block` is a lone `exit`.
    /// G43: also `not (R.Number in [Database::"A", Database::"B", …])`, whose
    /// tables are the list's (every element a `Database::` table, else none).
    fn table_exit_guard(&self, cond: ExprId, then_block: BlockId) -> Option<(String, Vec<String>)> {
        let [BlockItem::Stmt(s)] = self.ir().block(then_block).items.as_slice() else {
            return None;
        };
        if !matches!(self.ir().stmt(*s).kind, al_syntax::ir::StmtKind::Exit(_)) {
            return None;
        }
        let strip = |mut e: ExprId| {
            while let ExprKind::Parenthesized(x) = &self.ir().expr(e).kind {
                e = *x;
            }
            e
        };
        let cond = strip(cond);
        if let ExprKind::Unary {
            op: UnaryOp::Not,
            operand,
        } = &self.ir().expr(cond).kind
            && let ExprKind::Binary {
                op: BinaryOp::In,
                lhs,
                rhs,
            } = &self.ir().expr(strip(*operand)).kind
        {
            let r = self.number_receiver(strip(*lhs))?;
            let ExprKind::List(items) = &self.ir().expr(strip(*rhs)).kind else {
                return None;
            };
            let tables = items
                .iter()
                .map(|&e| self.database_table(strip(e)))
                .collect::<Option<Vec<String>>>()?;
            return (!tables.is_empty()).then_some((r, tables));
        }
        let ExprKind::Binary {
            op: BinaryOp::Ne,
            lhs,
            rhs,
        } = &self.ir().expr(cond).kind
        else {
            return None;
        };
        let (lhs, rhs) = (strip(*lhs), strip(*rhs));
        let (r, t) = match (self.number_receiver(lhs), self.number_receiver(rhs)) {
            (Some(r), None) => (r, self.database_table(rhs)?),
            (None, Some(r)) => (r, self.database_table(lhs)?),
            _ => return None,
        };
        Some((r, vec![t]))
    }

    /// ENG-1156: `R` (folded) when `cond` is `R.IsTemporary` or an `or` chain with it (through
    /// parentheses) and `then_block` is a lone `exit`.
    fn temporary_exit_guard(&self, cond: ExprId, then_block: BlockId) -> Option<String> {
        let [BlockItem::Stmt(s)] = self.ir().block(then_block).items.as_slice() else {
            return None;
        };
        if !matches!(self.ir().stmt(*s).kind, al_syntax::ir::StmtKind::Exit(_)) {
            return None;
        }
        let mut operands = vec![cond];
        while let Some(e) = operands.pop() {
            let e = ir_unwrap_parens(self.file, e);
            if let ExprKind::Binary {
                op: BinaryOp::Or,
                lhs,
                rhs,
            } = &self.ir().expr(e).kind
            {
                operands.extend([*rhs, *lhs]);
            } else if let Some(r) = ir_istemporary_receiver(self.file, e, false) {
                return Some(r);
            }
        }
        None
    }

    /// G33: `R` (folded) when `e` is `R.Number` (`R.Number()` too), parentheses
    /// removed.
    fn number_receiver(&self, mut e: ExprId) -> Option<String> {
        use ExprKind::*;
        while let Parenthesized(x) = &self.ir().expr(e).kind {
            e = *x;
        }
        let member = match &self.ir().expr(e).kind {
            Call { function, args } if args.is_empty() => *function,
            _ => e,
        };
        match &self.ir().expr(member).kind {
            Member { object, member, .. } if member.eq_fold_identifier("number") => {
                match &self.ir().expr(*object).kind {
                    Identifier(n) | QuotedIdentifier(n) => Some(n.fold_identifier()),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// G33: the logical table name (folded) of a `Database::"T"` / `Database::T`
    /// pattern, or `None` for any other pattern (a number included). A name written with its
    /// namespace carries it in front ([`super::features::NAMESPACE_END`], ENG-1302).
    fn database_table(&self, e: ExprId) -> Option<String> {
        let ExprKind::DatabaseReference(text, namespace) = &self.ir().expr(e).kind else {
            return None;
        };
        let (kw, name) = text.split_once("::")?;
        if !kw.trim().eq_fold_identifier("database") {
            return None;
        }
        let name = name.trim();
        if name.parse::<i64>().is_ok() {
            return None;
        }
        let logical = super::scope::unescape_al_identifier(&strip_quote_chars(name));
        let name = logical.fold_identifier();
        Some(match namespace {
            Some(n) => {
                let end = super::features::NAMESPACE_END;
                format!("{}{end}{name}", n.0.fold_identifier())
            }
            None => name,
        })
    }

    /// r3 E1: the name of a bare identifier (quoted or not, through
    /// parentheses), unquoted and folded.
    fn bare_name(&self, mut e: ExprId) -> Option<String> {
        use ExprKind::*;
        while let Parenthesized(x) = &self.ir().expr(e).kind {
            e = *x;
        }
        let x = self.ir().expr(e);
        match &x.kind {
            Identifier(n) if x.origin.kind_text() == "identifier" => Some(n.fold_identifier()),
            QuotedIdentifier(n) => {
                let t = n.trim();
                let inner = t
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .unwrap_or(t);
                Some(inner.replace("\"\"", "\"").fold_identifier())
            }
            _ => None,
        }
    }

    /// r3 E1: [`ValueFact::Test`] for a condition that is wholly (through
    /// parentheses) `N = L` / `L = N`, `N <> L` / `L <> N` or `N in [L, …]`,
    /// `N` a bare identifier and the other side not one.
    fn value_test(&self, cond: ExprId) -> Option<ValueFact> {
        if self.under_with() {
            return None;
        }
        use ExprKind::*;
        let mut e = cond;
        while let Parenthesized(x) = &self.ir().expr(e).kind {
            e = *x;
        }
        let Binary { op, lhs, rhs } = &self.ir().expr(e).kind else {
            return None;
        };
        let label = |x: ExprId| self.spine.value_labels.get(&x).cloned();
        match op {
            BinaryOp::Eq | BinaryOp::Ne => {
                let (name, other) = match (self.bare_name(*lhs), self.bare_name(*rhs)) {
                    (Some(n), None) => (n, *rhs),
                    (None, Some(n)) => (n, *lhs),
                    _ => return None,
                };
                Some(ValueFact::Test {
                    name,
                    equal: *op == BinaryOp::Eq,
                    labels: vec![label(other)],
                })
            }
            BinaryOp::In => {
                let name = self.bare_name(*lhs)?;
                let List(items) = &self.ir().expr(*rhs).kind else {
                    return None;
                };
                Some(ValueFact::Test {
                    name,
                    equal: true,
                    labels: items.iter().map(|&i| label(i)).collect(),
                })
            }
            _ => None,
        }
    }

    fn simple_guard(&self, cond: ExprId) -> Option<PConditionGuard> {
        if self.under_with() {
            return None;
        }
        use ExprKind::*;
        let e = self.ir().expr(cond);
        match &e.kind {
            Identifier(n) if e.origin.kind_text() == "identifier" => Some(PConditionGuard {
                identifier: n.fold_identifier(),
                polarity: "positive".to_string(),
            }),
            Unary {
                op: UnaryOp::Not,
                operand,
            } => match &self.ir().expr(*operand).kind {
                Identifier(n) if self.ir().expr(*operand).origin.kind_text() == "identifier" => {
                    Some(PConditionGuard {
                        identifier: n.fold_identifier(),
                        polarity: "negative".to_string(),
                    })
                }
                _ => None,
            },
            Binary {
                op: BinaryOp::Eq,
                lhs,
                rhs,
            } => {
                let id_side =
                    [*lhs, *rhs]
                        .into_iter()
                        .find_map(|s| match &self.ir().expr(s).kind {
                            Identifier(n)
                                if self.ir().expr(s).origin.kind_text() == "identifier" =>
                            {
                                Some(n.fold_identifier())
                            }
                            _ => None,
                        });
                let false_side = [*lhs, *rhs].into_iter().any(|s| {
                    matches!(
                        &self.ir().expr(s).kind,
                        Literal(al_syntax::ir::Literal::Bool(false))
                    )
                });
                match (id_side, false_side) {
                    (Some(id), true) => Some(PConditionGuard {
                        identifier: id,
                        polarity: "negative".to_string(),
                    }),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Round-3 m04: a condition that is an `and` or an `or` chain (through
    /// parentheses), with the simple guards ([`Self::simple_guard`]) among its
    /// operands: `if Shout and (Plums > 4) then Error(..)` runs its Error
    /// only when `Shout` holds. A nested operand of the same operator is
    /// flattened (`(A and B) and C`); one of the other operator, or any other
    /// expression, is an unknown operand and adds nothing. `None` when no
    /// operand is a simple guard.
    fn junction_guards(&self, cond: ExprId) -> Option<super::features::JunctionGuards> {
        if self.under_with() {
            return None;
        }
        use ExprKind::*;
        let strip = |mut e: ExprId| {
            while let Parenthesized(x) = &self.ir().expr(e).kind {
                e = *x;
            }
            e
        };
        let root = strip(cond);
        let op = match &self.ir().expr(root).kind {
            Binary {
                op: op @ (BinaryOp::And | BinaryOp::Or),
                ..
            } => *op,
            _ => return None,
        };
        let mut guards: Vec<PConditionGuard> = Vec::new();
        let mut stack = vec![root];
        while let Some(e) = stack.pop() {
            let e = strip(e);
            match &self.ir().expr(e).kind {
                Binary { op: o, lhs, rhs } if *o == op => {
                    stack.push(*rhs);
                    stack.push(*lhs);
                }
                _ => {
                    if let Some(g) = self.simple_guard(e)
                        && !guards.contains(&g)
                    {
                        guards.push(g);
                    }
                }
            }
        }
        if guards.is_empty() {
            return None;
        }
        Some(match op {
            BinaryOp::And => super::features::JunctionGuards::All(guards),
            _ => super::features::JunctionGuards::Any(guards),
        })
    }

    /// #343: a condition that is wholly `C(..)` / `not C(..)` (through
    /// parentheses), as [`PathHint::CondCall`]. Only when `C` is the last
    /// top-level leaf of `leaves` (the condition's harvested leaves), where the
    /// path walk looks for it; otherwise no hint.
    fn cond_call(&self, cond: ExprId, leaves: &[PCFNNode]) -> Option<PathHint> {
        let (e, negated) = self.cond_whole(cond);
        let cs = self.spine.cs_id_by_expr.get(&e)?;
        (leaves.last()?.callsite_id.as_ref() == Some(cs)).then_some(PathHint::CondCall { negated })
    }

    /// ENG-177 (sol r1, r2): marks each top-level record-operation leaf of an `if`
    /// condition whose Boolean value the branch decides ([`PCFNRare::missed_on`]);
    /// whether any was marked. A leaf from a ternary alternative keeps its own walk.
    fn mark_tested_ops(&self, cond: ExprId, leaves: &mut [PCFNNode]) -> bool {
        let mut known = Vec::new();
        self.tested_ops(cond, Some(true), Some(false), &mut known);
        let mut any = false;
        for (op, on_then, on_else) in known {
            let missed = (on_then == Some(false), on_else == Some(false));
            if missed == (false, false) {
                continue;
            }
            for l in leaves.iter_mut().filter(|l| {
                l.kind == "op" && l.operation_id.as_ref() == Some(op) && l.ternary_arm().is_none()
            }) {
                l.rare_mut().missed_on = Some(missed);
                any = true;
            }
        }
        any
    }

    /// The record operations (with no call site) used as a Boolean in `e`, with the
    /// value each is known to have on the `then` and the `else` branch, given `e`'s
    /// (`None`: not known). `not` flips it; `X and Y` true means both true, `X or Y`
    /// false means both false; any other operator says nothing about its operands.
    fn tested_ops<'s>(
        &'s self,
        e: ExprId,
        on_then: Option<bool>,
        on_else: Option<bool>,
        out: &mut Vec<(&'s String, Option<bool>, Option<bool>)>,
    ) {
        use ExprKind::*;
        match &self.ir().expr(e).kind {
            Parenthesized(x) => self.tested_ops(*x, on_then, on_else, out),
            Unary {
                op: UnaryOp::Not,
                operand,
            } => self.tested_ops(*operand, on_then.map(|b| !b), on_else.map(|b| !b), out),
            Binary { op, lhs, rhs } => {
                // sol r3: a Boolean literal operand. `X and true`, `X or false`, `X = true`,
                // `X <> false`, `X xor false` are X; `X = false`, `X <> true`, `X xor true` are
                // `not X`; `X and false` and `X or true` decide the value alone (one branch never
                // runs), so nothing is known of X.
                let (lit, other) = match (self.bool_literal(*lhs), self.bool_literal(*rhs)) {
                    (Some(b), None) => (Some(b), *rhs),
                    (None, Some(b)) => (Some(b), *lhs),
                    _ => (None, *lhs),
                };
                let flip = |v: Option<bool>| v.map(|b| !b);
                match (op, lit) {
                    (BinaryOp::And | BinaryOp::Or, None) => {
                        let kept = *op == BinaryOp::And;
                        let k = |v: Option<bool>| v.filter(|b| *b == kept);
                        for s in [lhs, rhs] {
                            self.tested_ops(*s, k(on_then), k(on_else), out);
                        }
                    }
                    (BinaryOp::And, Some(true)) | (BinaryOp::Or, Some(false)) => {
                        self.tested_ops(other, on_then, on_else, out)
                    }
                    (BinaryOp::Eq, Some(b)) | (BinaryOp::Ne | BinaryOp::Xor, Some(b @ false)) => {
                        let same = (*op == BinaryOp::Eq) == b;
                        if same {
                            self.tested_ops(other, on_then, on_else, out)
                        } else {
                            self.tested_ops(other, flip(on_then), flip(on_else), out)
                        }
                    }
                    (BinaryOp::Ne | BinaryOp::Xor, Some(true)) => {
                        self.tested_ops(other, flip(on_then), flip(on_else), out)
                    }
                    _ => {}
                }
            }
            _ => {
                if !self.spine.cs_id_by_expr.contains_key(&e)
                    && let Some(op) = self.spine.op_id_by_expr.get(&e)
                {
                    out.push((op, on_then, on_else));
                }
            }
        }
    }

    /// ENG-177 (sol r4): the one value a condition has whatever runs, folded through
    /// parentheses, `not`, `and`, `or`, `xor`, `=`, `<>` over Boolean literals (`X or true`
    /// is true whatever X is; AL still evaluates X, so its leaves stay).
    fn const_bool(&self, e: ExprId) -> Option<bool> {
        use ExprKind::*;
        match &self.ir().expr(e).kind {
            Parenthesized(x) => self.const_bool(*x),
            Literal(al_syntax::ir::Literal::Bool(b)) => Some(*b),
            Unary {
                op: UnaryOp::Not,
                operand,
            } => self.const_bool(*operand).map(|b| !b),
            Binary { op, lhs, rhs } => {
                let (l, r) = (self.const_bool(*lhs), self.const_bool(*rhs));
                match op {
                    BinaryOp::And if l == Some(false) || r == Some(false) => Some(false),
                    BinaryOp::Or if l == Some(true) || r == Some(true) => Some(true),
                    BinaryOp::And => Some(l? && r?),
                    BinaryOp::Or => Some(l? || r?),
                    BinaryOp::Eq => Some(l? == r?),
                    BinaryOp::Ne | BinaryOp::Xor => Some(l? != r?),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The condition marks an `if`, `while` or `repeat` node needs: the tested record
    /// operations ([`PathHint::CondOp`]) and a constant value.
    fn mark_condition(&self, n: &mut PCFNNode, cond: ExprId, leaves: &mut [PCFNNode]) {
        if n.path_hint().is_none() && self.mark_tested_ops(cond, leaves) {
            n.rare_mut().path_hint = Some(PathHint::CondOp);
        }
        if let Some(b) = self.const_bool(cond) {
            n.rare_mut().const_cond = Some(b);
        }
    }

    /// `true` / `false` (through parentheses).
    fn bool_literal(&self, mut e: ExprId) -> Option<bool> {
        loop {
            match &self.ir().expr(e).kind {
                ExprKind::Parenthesized(x) => e = *x,
                ExprKind::Literal(al_syntax::ir::Literal::Bool(b)) => return Some(*b),
                _ => return None,
            }
        }
    }

    /// The condition's whole expression through parentheses and one `not`, and
    /// whether that `not` is there.
    fn cond_whole(&self, cond: ExprId) -> (ExprId, bool) {
        use ExprKind::*;
        let strip = |mut e: ExprId| {
            while let Parenthesized(x) = &self.ir().expr(e).kind {
                e = *x;
            }
            e
        };
        let mut e = strip(cond);
        let mut negated = false;
        if let Unary {
            op: UnaryOp::Not,
            operand,
        } = &self.ir().expr(e).kind
        {
            e = strip(*operand);
            negated = true;
        }
        (e, negated)
    }

    fn harvest_vec(&self, eid: ExprId) -> Vec<PCFNNode> {
        let mut v = Vec::new();
        self.harvest(eid, &mut v);
        v
    }

    fn build_statement(&self, sid: al_syntax::ir::StmtId) -> Option<PCFNNode> {
        use StmtKind::*;
        let st = self.ir().stmt(sid);
        let some_if = |v: Vec<PCFNNode>| if v.is_empty() { None } else { Some(v) };
        let mut node = match &st.kind {
            Call(e) => self.build_stmt_call(*e),
            If {
                cond,
                then_block,
                else_block,
            } => {
                let mut n = cfn_node("if");
                n.children = Some(vec![self.build_block(*then_block)]);
                n.else_children = else_block.map(|b| vec![self.build_block(b)]);
                let mut leaves = self.harvest_vec(*cond);
                if let Some(h) = self.cond_call(*cond, &leaves) {
                    n.rare_mut().path_hint = Some(h);
                }
                self.mark_condition(&mut n, *cond, &mut leaves);
                n.condition_leaves = some_if(leaves);
                n.condition_guard = self.simple_guard(*cond).map(Box::new);
                if n.condition_guard.is_none()
                    && let Some(j) = self.junction_guards(*cond)
                {
                    n.rare_mut().junction_guards = Some(j);
                }
                if else_block.is_none() {
                    if let Some(g) = self.field_exit_guard(*cond, *then_block) {
                        n.rare_mut().field_exit_guard = Some(g);
                    }
                    if let Some(g) = self.table_exit_guard(*cond, *then_block) {
                        n.rare_mut().table_exit_guard = Some(g);
                    }
                    // The lowered condition holds one `#if` arm only, so another build may ask less.
                    let to_then = self.ir().block(*then_block).origin.byte().start;
                    let text = self.source.get(st.origin.byte().start..to_then);
                    if text.is_some_and(|t| !al_syntax::lower::has_conditional_directive(t))
                        && let Some(g) = self.temporary_exit_guard(*cond, *then_block)
                    {
                        n.rare_mut().temporary_exit_guard = Some(g);
                    }
                }
                if let Some(v) = self.value_test(*cond) {
                    n.rare_mut().value_fact = Some(v);
                }
                n.flow = self.flow_cond(*cond);
                n
            }
            Case {
                scrutinee,
                branches,
                else_block,
            } => {
                let mut branch_cfns = Vec::new();
                let on_number = self.number_receiver(*scrutinee);
                for br in branches {
                    let mut b = cfn_node("case-branch");
                    b.source_range = self.range_of(&br.origin);
                    b.children = Some(vec![self.build_block(br.body)]);
                    if on_number.is_some()
                        && let Some(tc) = br
                            .patterns
                            .iter()
                            .map(|&p| self.database_table(p))
                            .collect::<Option<Vec<_>>>()
                            .map(super::features::TableCase::Tables)
                    {
                        b.rare_mut().table_case = Some(tc);
                    }
                    b.rare_mut().value_fact = Some(ValueFact::Arm(
                        br.patterns
                            .iter()
                            .map(|p| self.spine.value_labels.get(p).cloned())
                            .collect(),
                    ));
                    branch_cfns.push(b);
                }
                if let Some(eb) = else_block {
                    let mut b = cfn_node("case-branch");
                    b.rare_mut().is_case_else = true;
                    b.source_range = self.range_of(&self.ir().block(*eb).origin);
                    b.children = Some(vec![self.build_block(*eb)]);
                    branch_cfns.push(b);
                }
                let mut n = cfn_node("case");
                n.children = Some(branch_cfns);
                n.condition_leaves = some_if(self.harvest_vec(*scrutinee));
                if let Some(tc) = on_number.map(super::features::TableCase::On) {
                    n.rare_mut().table_case = Some(tc);
                }
                if let Some(v) = self
                    .bare_name(*scrutinee)
                    .filter(|_| !self.under_with())
                    .map(ValueFact::CaseOn)
                {
                    n.rare_mut().value_fact = Some(v);
                }
                n.flow = self.flow_cond(*scrutinee);
                n
            }
            While { cond, body } => {
                let mut n = cfn_node("while");
                n.children = Some(vec![self.build_block(*body)]);
                // sol r3: the body runs where the condition is true, the loop ends where false.
                let mut leaves = self.harvest_vec(*cond);
                self.mark_condition(&mut n, *cond, &mut leaves);
                n.condition_leaves = some_if(leaves);
                n.flow = self.flow_cond(*cond);
                n
            }
            For {
                var,
                from,
                to,
                down,
                body,
            } => {
                let mut n = cfn_node("for");
                n.children = Some(vec![self.build_block(*body)]);
                let mut leaves = self.harvest_vec(*from);
                leaves.extend(self.harvest_vec(*to));
                n.condition_leaves = some_if(leaves);
                if let Some(v) = self.bare_name(*var).map(ValueFact::LoopVar) {
                    n.rare_mut().value_fact = Some(v);
                }
                // The text `site_guards` gives a `for` (`V := A to B`).
                n.flow = Self::flow_loop(
                    &format!(
                        "{} := {} {} {}",
                        self.expr_text(*var).trim(),
                        self.expr_text(*from).trim(),
                        if *down { "downto" } else { "to" },
                        self.expr_text(*to).trim()
                    ),
                    None,
                );
                n
            }
            Foreach {
                var,
                iterable,
                body,
            } => {
                let mut n = cfn_node("foreach");
                n.children = Some(vec![self.build_block(*body)]);
                n.condition_leaves = some_if(self.harvest_vec(*iterable));
                if let Some(v) = self.bare_name(*var).map(ValueFact::LoopVar) {
                    n.rare_mut().value_fact = Some(v);
                }
                n.flow = Self::flow_loop(
                    &format!(
                        "{} in {}",
                        self.expr_text(*var).trim(),
                        self.expr_text(*iterable).trim()
                    ),
                    None,
                );
                n
            }
            Repeat { body, until } => {
                let mut n = cfn_node("repeat");
                n.children = Some(self.block_items(*body));
                // sol r3: the loop ends where the condition is true, goes round where false.
                let mut leaves = self.harvest_vec(*until);
                self.mark_condition(&mut n, *until, &mut leaves);
                n.condition_leaves = some_if(leaves);
                // ENG-254: the `until` expression too, for readers of what it reads.
                n.flow = Self::flow_loop(self.expr_text(*until), Some(self.flow_expr(*until)));
                n
            }
            Try { .. } => {
                let mut n = cfn_node("try");
                n.children = Some(vec![]);
                n
            }
            Exit(x) => {
                let mut n = cfn_node("exit");
                n.condition_leaves = x.map(|e| self.harvest_vec(e)).and_then(some_if);
                if let Some(h) = x.and_then(|e| match &self.ir().expr(e).kind {
                    ExprKind::Literal(al_syntax::ir::Literal::Bool(b)) => Some(PathHint::Exit(*b)),
                    _ => None,
                }) {
                    n.rare_mut().path_hint = Some(h);
                }
                // ENG-254: the returned value, for readers of what an exit returns.
                if let Some(e) = *x {
                    n.flow = Some(Box::new(FlowFact::ExitValue {
                        expr: self.flow_expr(e),
                        text: flow_text(self.expr_text(e)),
                    }));
                }
                n
            }
            With { body, .. } => {
                let mut n = cfn_node("other");
                self.with_depth.set(self.with_depth.get() + 1);
                let inner = self.build_block(*body);
                self.with_depth.set(self.with_depth.get() - 1);
                n.children = Some(vec![inner]);
                n.flow = Some(Box::new(FlowFact::With));
                n
            }
            AssertError(body) => {
                let mut n = cfn_node("other");
                n.children = Some(vec![self.build_block(*body)]);
                n.rare_mut().path_hint = Some(PathHint::AssertError);
                n
            }
            Assignment {
                target,
                value,
                compound,
            } => {
                let mut leaves = self.harvest_vec(*target);
                leaves.extend(self.harvest_vec(*value));
                // A `/=`: its target is no division itself.
                leaves.extend(self.division_leaf(*target));
                let mut n = cfn_node("other");
                n.condition_leaves = some_if(leaves);
                n.flow = Some(Box::new(FlowFact::Assign {
                    target: match &self.ir().expr(*target).kind {
                        ExprKind::Identifier(_) | ExprKind::QuotedIdentifier(_) => {
                            self.bare_name(*target)
                        }
                        _ => None,
                    },
                    value: self.flow_expr(*value),
                    compound: *compound,
                }));
                n
            }
            Block(b) => self.build_block(*b),
            // `break`/`continue` get their OWN CFN kinds (not the inert `other`)
            // so the L4 dataflow walker (cfg_walker.rs) can join their at-break /
            // at-continue state into the enclosing loop's exit/head instead of
            // silently threading state through statements they actually skip.
            // `control_flow::outcomes` reads them too: what follows one is not reached.
            Break => cfn_node("break"),
            Continue => cfn_node("continue"),
            Unknown => {
                let mut n = cfn_node("other");
                n.flow = Some(Box::new(FlowFact::Opaque));
                n
            }
        };
        // The L4 walker reads `source_range` (serde-skip) to attribute field accesses
        // to the right block level. Set it to the statement's range for any node that
        // did not already carry its own (build_block sets the block's origin).
        if node.source_range.is_none() {
            node.source_range = self.range_of(&st.origin);
        }
        Some(node)
    }
}

/// ENG-80 (spec §4.1): how a bare `Error(...)` statement ends the path. A statement
/// with no reading is an ordinary call (the call binds to a user `procedure Error`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorReading {
    /// The builtin, with an argument that selects the Text overload in every build:
    /// it raises on every run.
    Terminates,
    /// Not proven, for the stated reason. The call runs; the routine may raise or
    /// go on.
    MayRaise(Unproven),
}

/// Why an [`ErrorReading::MayRaise`] is not proven to raise (the rules' reason).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unproven {
    /// The resolver could not settle that the bare name binds the builtin alone.
    Binding,
    /// The callee or an argument varies by `#if` build (rule 1).
    BuildVarying,
    /// The argument is not proven Text: it may be an `ErrorInfo`, which under
    /// `ErrorBehavior::Collect` continues when collectible (rule 2).
    Text,
}

/// [`ErrorReading`] of every bare `Error(...)` statement of `routine` (spec §4.1:
/// rule 1 untainted, rule 2 Text overload proven, rule 3 the resolver's verdict).
pub(crate) fn error_readings(
    file: &AlFile,
    object_idx: usize,
    routine: &RoutineDecl,
    bindings: &crate::program::resolve::full::FileBindings,
) -> HashMap<ExprId, ErrorReading> {
    use crate::program::resolve::full::PlatformVerdict;
    let mut out = HashMap::new();
    let Some(body) = routine.body else {
        return out;
    };
    let ir = &file.ir;
    let proof = TextProof::new(file, object_idx, routine, body, bindings);
    let mut stack = vec![body];
    while let Some(bid) = stack.pop() {
        for item in &ir.block(bid).items {
            let s = match item {
                BlockItem::Preproc(g) => {
                    stack.extend(g.branches.iter().copied());
                    continue;
                }
                BlockItem::Stmt(s) => *s,
            };
            stmt_child_blocks(ir, s, &mut stack);
            let StmtKind::Call(e) = &ir.stmt(s).kind else {
                continue;
            };
            let ExprKind::Call { function, args } = &ir.expr(*e).kind else {
                continue;
            };
            if !is_bare_name(ir, *function, "error") {
                continue;
            }
            // No verdict reads "may raise" whether or not the file was resolved (ENG-80, as
            // before ENG-266: a walk with no resolution proves no binding).
            let reading = match bindings
                .bare
                .get(e)
                .copied()
                .unwrap_or(PlatformVerdict::Undecided)
            {
                PlatformVerdict::Declared => continue,
                PlatformVerdict::Undecided => ErrorReading::MayRaise(Unproven::Binding),
                PlatformVerdict::Platform => proof.platform_error(*e, args),
            };
            out.insert(*e, reading);
        }
    }
    out
}

/// Whether `e` is a bare identifier (quoted or not) named `name` (folded).
fn is_bare_name(ir: &al_syntax::ir::Ir, e: ExprId, name: &str) -> bool {
    matches!(&ir.expr(e).kind, ExprKind::Identifier(m) | ExprKind::QuotedIdentifier(m) if m.eq_fold_identifier(name))
}

/// The blocks a statement holds (an exhaustive match: a new statement kind must say).
fn stmt_child_blocks(ir: &al_syntax::ir::Ir, s: al_syntax::ir::StmtId, out: &mut Vec<BlockId>) {
    use StmtKind::*;
    match &ir.stmt(s).kind {
        If {
            then_block,
            else_block,
            ..
        } => out.extend(std::iter::once(*then_block).chain(*else_block)),
        Case {
            branches,
            else_block,
            ..
        } => out.extend(branches.iter().map(|b| b.body).chain(*else_block)),
        Try { body, catch_block } => out.extend(std::iter::once(*body).chain(*catch_block)),
        While { body, .. }
        | Repeat { body, .. }
        | For { body, .. }
        | Foreach { body, .. }
        | With { body, .. }
        | AssertError(body)
        | Block(body) => out.push(*body),
        Assignment { .. } | Call(_) | Exit(_) | Break | Continue | Unknown => {}
    }
}

/// Spec §4.1 rule 2: does an `Error` argument select the Text overload in every build?
struct TextProof<'a> {
    file: &'a AlFile,
    object_idx: usize,
    routine: &'a RoutineDecl,
    bindings: &'a crate::program::resolve::full::FileBindings,
    locals_complete: bool,
    globals_complete: bool,
}

impl<'a> TextProof<'a> {
    fn new(
        file: &'a AlFile,
        object_idx: usize,
        routine: &'a RoutineDecl,
        body: BlockId,
        bindings: &'a crate::program::resolve::full::FileBindings,
    ) -> Self {
        TextProof {
            file,
            object_idx,
            routine,
            bindings,
            locals_complete: file.ir.locals_complete(body),
            globals_complete: file.ir.globals_complete(body),
        }
    }

    /// What `call`, the platform's `Error` with `args`, does.
    fn platform_error(&self, call: ExprId, args: &[ExprId]) -> ErrorReading {
        match args {
            _ if self.file.ir.call_is_tainted(call) => {
                ErrorReading::MayRaise(Unproven::BuildVarying)
            }
            [] => ErrorReading::MayRaise(Unproven::Text),
            [a] if !self.proves_text(*a) => ErrorReading::MayRaise(Unproven::Text),
            _ => ErrorReading::Terminates,
        }
    }

    fn proves_text(&self, a: ExprId) -> bool {
        use crate::program::resolve::full::PlatformVerdict;
        // The catalog functions rule 2 accepts as a Text argument (a subset of
        // `full::BARE_VERDICT_NAMES`, which ENG-266 widened to every name a reader asks).
        const TEXT_FUNCTIONS: [&str; 11] = [
            "strsubstno",
            "format",
            "getlasterrortext",
            "copystr",
            "uppercase",
            "lowercase",
            "delchr",
            "convertstr",
            "selectstr",
            "padstr",
            "incstr",
        ];
        let ir = &self.file.ir;
        match &ir.expr(a).kind {
            ExprKind::Parenthesized(x) => self.proves_text(*x),
            ExprKind::Literal(al_syntax::ir::Literal::Text(_)) => true,
            ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n) => {
                // A name the resolver read as a parens-less call is a call, not a variable.
                !self.bindings.parenless.contains(&a) && self.name_is_text(n)
            }
            ExprKind::Call { function, .. } => {
                TEXT_FUNCTIONS
                    .iter()
                    .any(|n| is_bare_name(ir, *function, n))
                    && !ir.call_is_tainted(a)
                    && self.bindings.bare.get(&a) == Some(&PlatformVerdict::Platform)
            }
            ExprKind::Binary {
                op: BinaryOp::Add,
                lhs,
                rhs,
            } => self.proves_text(*lhs) && self.proves_text(*rhs),
            _ => false,
        }
    }

    /// Whether `name` means a Text-family declaration in every build. AL scope order
    /// (parameters, the named return value, locals, globals): the innermost level that
    /// declares the name decides, and every declaration of it there (all `#if` arms)
    /// must be Text-family. A level the lowerer may not have read in full could hold
    /// a hidden, shadowing declaration, so reaching it proves nothing. A name holding
    /// a quote character proves nothing (#288).
    fn name_is_text(&self, name: &str) -> bool {
        if name.contains(['"', '\'']) {
            return false;
        }
        let r = self.routine;
        let ir = &self.file.ir;
        let globals = self
            .file
            .objects
            .get(self.object_idx)
            .map_or(&[][..], |o| &o.globals[..]);
        // The signature the lowerer read is one arm's when it varies by `#if` (sol review).
        let signature_complete = r.body.is_some_and(|b| ir.signature_complete(b));
        // Each level: the matching declarations (type, exists only in some builds), and
        // whether the lowerer read the level in full.
        // (type, start byte, every `#if` wrapper holding it).
        type Decl<'a> = (Option<&'a str>, usize, Vec<&'a al_syntax::ir::VarWrapper>);
        fn var<'a>(
            ir: &'a al_syntax::ir::Ir,
            routine: &'a al_syntax::ir::RoutineDecl,
            v: &'a al_syntax::ir::VarDecl,
        ) -> Decl<'a> {
            (
                v.ty.as_deref(),
                v.origin.byte().start,
                ir.var_wrappers_from(&v.origin, &routine.origin).collect(),
            )
        }
        let levels: [(Vec<Decl<'_>>, bool); 4] = [
            (
                r.params
                    .iter()
                    .filter(|p| p.name.eq_fold_identifier(name))
                    .map(|p| (p.ty.as_deref(), p.origin.byte().start, Vec::new()))
                    .collect(),
                signature_complete,
            ),
            (
                r.return_name()
                    .filter(|n| n.eq_fold_identifier(name))
                    .map(|_| (r.return_type.as_deref(), 0, Vec::new()))
                    .into_iter()
                    .collect(),
                signature_complete,
            ),
            (
                r.locals
                    .iter()
                    .filter(|v| v.name.eq_fold_identifier(name))
                    .map(|v| var(ir, r, v))
                    .collect(),
                self.locals_complete,
            ),
            (
                globals
                    .iter()
                    .filter(|v| v.name.eq_fold_identifier(name))
                    .map(|v| var(ir, r, v))
                    .collect(),
                self.locals_complete && self.globals_complete,
            ),
        ];
        for (decls, complete) in levels {
            if !complete {
                return false;
            }
            if !decls.is_empty() {
                // A declaration under a `#if` is absent in the builds of the other arms,
                // where the name means an outer one (or a parens-less call). It counts only
                // when its wrapper has an `#else` and every arm declares the name (sol
                // review): `#if CLEAN25 E: Label 'new'; #else E: Label 'old'; #endif`.
                // Every wrapper holding a declaration must have an arm-by-arm cover: an
                // `#else`, and a declaration of the name in each arm (Fable r5: an arm
                // count alone can be met by two declarations in one arm).
                let starts: Vec<usize> = decls.iter().map(|d| d.1).collect();
                return decls.iter().all(|(t, _, wrappers)| {
                    t.is_some_and(is_text_type) && wrappers.iter().all(|w| w.covered_by(&starts))
                });
            }
        }
        false
    }
}

/// A Text-family type: its head word is `Text`, `Label`, `Code` or `TextConst`
/// (`Codeunit` is not `Code`).
fn is_text_type(ty: &str) -> bool {
    let head = ty
        .trim()
        .split(|c: char| c == '[' || c.is_whitespace())
        .next()
        .unwrap_or_default();
    ["text", "label", "code", "textconst"]
        .iter()
        .any(|t| head.eq_ignore_ascii_case(t))
}

/// ENG-14 (§4.2 D): whether a block holds, at any depth, a statement the lowerer
/// could not lower (`StmtKind::Unknown`). The match is exhaustive on purpose: a new
/// statement kind must say whether it holds blocks.
fn block_has_unknown(ir: &al_syntax::ir::Ir, b: BlockId) -> bool {
    ir.block(b).items.iter().any(|item| match item {
        BlockItem::Stmt(s) => stmt_has_unknown(ir, *s),
        BlockItem::Preproc(g) => g.branches.iter().any(|b| block_has_unknown(ir, *b)),
    })
}

fn stmt_has_unknown(ir: &al_syntax::ir::Ir, s: al_syntax::ir::StmtId) -> bool {
    use StmtKind::*;
    let has = |b: &Option<BlockId>| b.is_some_and(|b| block_has_unknown(ir, b));
    match &ir.stmt(s).kind {
        Unknown => true,
        If {
            then_block,
            else_block,
            ..
        } => block_has_unknown(ir, *then_block) || has(else_block),
        Case {
            branches,
            else_block,
            ..
        } => branches.iter().any(|br| block_has_unknown(ir, br.body)) || has(else_block),
        Try { body, catch_block } => block_has_unknown(ir, *body) || has(catch_block),
        While { body, .. }
        | Repeat { body, .. }
        | For { body, .. }
        | Foreach { body, .. }
        | With { body, .. }
        | AssertError(body)
        | Block(body) => block_has_unknown(ir, *body),
        Assignment { .. } | Call(_) | Exit(_) | Break | Continue => false,
    }
}

/// The slice of `PFeatures` the IR walk currently produces as REAL engine types.
/// Grows toward full `PFeatures` as the rich call_site/record_operation payloads
/// are threaded in subsequent increments.
pub struct IrPartialFeatures {
    pub statement_tree: Option<PCFNNode>,
    pub has_branching: bool,
    pub nesting_depth: u32,
    pub loops: Vec<PLoop>,
    pub field_accesses: Vec<PFieldAccess>,
    /// [`IrSpine::implicit_field_accesses`].
    pub implicit_field_accesses: Vec<PFieldAccess>,
    pub var_assignments: Vec<PVarAssignment>,
    pub condition_references: Vec<PConditionReference>,
    pub identifier_references: Vec<String>,
    pub unreachable_statements: Vec<PUnreachableStatement>,
    pub record_operations: Vec<PRecordOperation>,
    pub operation_sites: Vec<POperationSite>,
    pub call_sites: Vec<PCallSite>,
    /// #160 §4.2: each site's expression index (see [`IrSpine::site_exprs`]).
    pub site_exprs: crate::program::site_key::SiteExprs,
    /// [`IrSpine::next_base`].
    pub next_base: SiteIdBase,
}

/// Build the validated slice of `PFeatures` from the owned IR for one routine.
/// `source_table_name` gates the page implicit `Rec` for `ir_record_variables`
/// (which supplies the record-op temp_state/record_variable_id backfill).
/// Site ids are numbered from `base` ([`SiteIdBase`]).
#[allow(clippy::too_many_arguments)]
pub fn routine_features_partial(
    file: &AlFile,
    object_idx: usize,
    routine: &RoutineDecl,
    routine_id: &str,
    source: &str,
    source_unit_id: &str,
    source_table_name: Option<&str>,
    parenless_calls: &crate::program::resolve::full::FileBindings,
    base: SiteIdBase,
) -> IrPartialFeatures {
    let cols = Utf16Cols::new(source);
    let spine = walk_spine(
        file,
        object_idx,
        routine,
        routine_id,
        source,
        &cols,
        source_unit_id,
        source_table_name,
        parenless_calls,
        base,
    );
    // ENG-14 (§4.2 D): a routine whose control tree cannot be trusted (a parse error,
    // or a statement the lowerer could not lower: an unmodelled shape, or the depth
    // budget) has NO tree. Every reader then claims nothing from it: no dead mark, no
    // `all_paths_error`, no dominance, no guard (docs/superpowers/notes/
    // 2026-11-14-eng14-tree-readers.md). A dropped statement may have been an `exit`.
    let untrusted =
        routine.parse_incomplete || routine.body.is_some_and(|b| block_has_unknown(&file.ir, b));
    let statement_tree = routine.body.filter(|_| !untrusted).map(|b| {
        let cfn = IrCfn {
            file,
            spine: &spine,
            cols: &cols,
            source,
            with_depth: std::cell::Cell::new(0),
        };
        cfn.build_block(b)
    });
    let nesting_depth = super::compute_nesting_depth(&spine.loops);

    // recordOperation backfill: copy temp_state + record_variable_id from the
    // declaring RecordVariable (matched by lc name) — mirrors extract_body_features.
    let rec_vars = ir_record_variables(
        file,
        object_idx,
        routine,
        routine_id,
        source_table_name,
        parenless_calls,
    );
    let rv_by_lc: HashMap<String, &super::features::PRecordVariable> = rec_vars
        .iter()
        .map(|rv| (rv.name.fold_identifier(), rv))
        .collect();
    let mut record_operations = spine.record_operations;
    for op in &mut record_operations {
        if let Some(rv) = rv_by_lc.get(&op.record_variable_name.fold_identifier()) {
            if op.record_variable_id.is_none() {
                op.record_variable_id = Some(rv.id.to_string());
            }
            op.temp_state = rv.temp_state.clone();
        }
    }

    // argument_bindings post-pass: each call-site arg → its source (parameter /
    // implicit-rec / local record / unknown / expression). Mirrors
    // extract_argument_bindings, using ir_record_variables + the IR params.
    let anchor = |o: &Origin| PAnchor {
        source_unit_id: anchor_unit(source_unit_id),
        start_line: o.start.row,
        start_column: cols.col(o.start.row as usize, o.start.column as usize),
        end_line: o.end.row,
        end_column: cols.col(o.end.row as usize, o.end.column as usize),
        syntax_kind: shared_vocab(o.kind_text()),
    };
    // param lc-name → (index, is_var).
    let param_by_lc: HashMap<String, (u32, bool)> = routine
        .params
        .iter()
        .enumerate()
        .map(|(i, p)| (p.name.fold_identifier(), (i as u32, p.by_ref)))
        .collect();
    // #272: a bare `Rec`/`xRec` is the implicit record only when the object has its
    // own record AND no parameter, named return value, local or object global of any type takes the name.
    let obj = &file.objects[object_idx];
    let own_record_rec = has_own_record_rec(obj, source_table_name);
    let every_header = routine.body.is_none_or(|b| file.ir.signature_complete(b));
    let mut call_sites = spine.call_sites;
    for ((cs, arg_exprs), &under_with) in call_sites
        .iter_mut()
        .zip(spine.cs_arg_exprs.iter())
        .zip(spine.cs_under_with.iter())
    {
        // ENG-800: a parameter of a header that varies by `#if` may be another object in another
        // build, whose method of this name the call runs there.
        if let super::features::PCallee::Member { receiver, method } = &cs.callee
            && !every_header
            && cs.varying_names().is_empty()
            && param_by_lc.contains_key(&receiver.trim().trim_matches('"').fold_identifier())
        {
            let names = names_in(method);
            cs.rare.get_or_insert_default().varying_names = names;
        }
        // The record the call is made on (a table method's `Rec`): the member
        // receiver, or the implicit `Rec` for a bare call. Object globals are
        // filled at L3 (`workspace.rs`), as for argument bindings.
        let receiver_lc = match &cs.callee {
            super::features::PCallee::Member { receiver, .. } => {
                Some(receiver.trim().trim_matches('"').fold_identifier())
            }
            // ENG-246: the implicit record under its own name (a reserved one when a declared `Rec` shadows it).
            // Only where the object has one: elsewhere a bare call runs on no record (Fable r1 F12, r2 N5).
            super::features::PCallee::Bare { .. }
                if has_implicit_rec(obj, routine, source_table_name)
                    || routine.in_report_dataitem() =>
            {
                Some(implicit_rec_name(obj, routine, own_record_rec).fold_identifier())
            }
            _ => None,
        };
        // Under `with R do`, a bare table-method call may run on R rather than `Rec`, and a
        // receiver's name may be one of R's fields: its temp state is unknown (sol r6 on ENG-30;
        // a temporary `Rec` must not suppress a physical write made on the `with` record).
        cs.receiver_temp_state = receiver_lc
            .filter(|_| !under_with)
            .and_then(|lc| rv_by_lc.get(&lc))
            .map(|rv| rv.temp_state.clone());
        cs.argument_bindings = arg_exprs
            .iter()
            .enumerate()
            .map(|(parameter_index, &a)| {
                let e = file.ir.expr(a);
                let argument_anchor = anchor(&e.origin);
                let parameter_index = parameter_index as u32;
                // Only a bare name binds to a record/parameter symbol, quoted or not: `"I"` is the
                // parameter `I` (ENG-138, sol on ENG-30: a quoted `var` argument escaped every
                // reader's write check). The name is folded as the symbol maps' keys are
                // (`p.name.fold_identifier()`: the inner name, a doubled `""` kept as written), so
                // `"A""B"` finds the parameter `"A""B"` (sol round 3).
                // Under `with R do`, the name may be R's field: it binds to no symbol, so no
                // reader forwards a value through it (sol round 2 on ENG-30). A write through it
                // is still seen by the text match of `param_guard::passes_param_unsafely`.
                let lc = match &e.kind {
                    _ if under_with => {
                        return PCallArgumentBinding {
                            parameter_index,
                            source_kind: shared_vocab("expression"),
                            source_variable_name: None,
                            source_record_variable_id: None,
                            source_parameter_index: None,
                            caller_source_parameter_is_var: None,
                            source_temp_state: None,
                            argument_anchor,
                        };
                    }
                    ExprKind::Identifier(n) if e.origin.kind_text() == "identifier" => {
                        n.fold_identifier()
                    }
                    ExprKind::QuotedIdentifier(n) => {
                        let t = n.trim();
                        let inner = t
                            .strip_prefix('"')
                            .and_then(|s| s.strip_suffix('"'))
                            .unwrap_or(t);
                        inner.fold_identifier()
                    }
                    _ => {
                        return PCallArgumentBinding {
                            parameter_index,
                            source_kind: shared_vocab("expression"),
                            source_variable_name: None,
                            source_record_variable_id: None,
                            source_parameter_index: None,
                            caller_source_parameter_is_var: None,
                            source_temp_state: None,
                            argument_anchor,
                        };
                    }
                };
                let param = param_by_lc.get(&lc);
                let rec_var = rv_by_lc.get(&lc);
                let is_implicit_rec = (lc == "rec" || lc == "xrec")
                    && own_record_rec
                    && !shadows_implicit_rec(obj, routine, own_record_rec, &lc);
                let source_kind = if param.is_some() {
                    "parameter"
                } else if is_implicit_rec {
                    "implicit-rec"
                } else if rec_var.is_some() {
                    "local"
                } else {
                    "unknown"
                };
                let bound_rec_var = if is_implicit_rec { None } else { rec_var };
                let source_temp_state = match bound_rec_var {
                    Some(rv) => Some(rv.temp_state.clone()),
                    None if is_implicit_rec => rec_var.map(|rv| rv.temp_state.clone()),
                    None => None,
                };
                PCallArgumentBinding {
                    parameter_index,
                    source_kind: shared_vocab(source_kind),
                    source_variable_name: if source_kind == "unknown" {
                        None
                    } else {
                        Some(lc.clone())
                    },
                    source_record_variable_id: bound_rec_var.map(|rv| rv.id.clone()),
                    source_parameter_index: param.map(|(i, _)| *i),
                    caller_source_parameter_is_var: param.map(|(_, v)| *v),
                    source_temp_state,
                    argument_anchor,
                }
            })
            .collect();
    }

    IrPartialFeatures {
        statement_tree,
        // An untrusted body may have lost a branch; readers take `false` as a
        // straight-line proof (record_types' RecordRef temp state, event_flow, d61).
        has_branching: spine.has_branching || untrusted,
        nesting_depth,
        loops: spine.loops,
        field_accesses: spine.field_accesses,
        implicit_field_accesses: spine.implicit_field_accesses,
        var_assignments: spine.var_assignments,
        condition_references: spine.condition_references,
        identifier_references: spine.identifier_references,
        unreachable_statements: if untrusted {
            Vec::new()
        } else {
            spine.unreachable_statements
        },
        record_operations,
        operation_sites: spine.operation_sites,
        call_sites,
        site_exprs: spine.site_exprs,
        next_base: spine.next_base,
    }
}

/// Assemble the FULL `PFeatures` for one routine from the owned IR — the complete
/// `project_routine_features_ir`. `order` / `control_context` / `scope_frames` are
/// left empty (post-pass fields that `extract_body_features` also leaves empty;
/// the L2 emitter applies operation_order/control_context on the `statement_tree`).
/// Site ids start at 0 ([`SiteIdBase::default`]): the routine's only declaration.
#[allow(clippy::too_many_arguments)]
pub fn project_routine_features_ir(
    file: &AlFile,
    object_idx: usize,
    routine: &RoutineDecl,
    routine_id: &str,
    source: &str,
    source_unit_id: &str,
    source_table_name: Option<&str>,
) -> super::features::PFeatures {
    project_routine_features_ir_at(
        file,
        object_idx,
        routine,
        routine_id,
        source,
        source_unit_id,
        source_table_name,
        SiteIdBase::default(),
    )
    .0
}

/// [`project_routine_features_ir`] with site ids numbered from `base`, plus
/// where the next declaration of the same id starts ([`SiteIdBase`]).
#[allow(clippy::too_many_arguments)]
pub fn project_routine_features_ir_at(
    file: &AlFile,
    object_idx: usize,
    routine: &RoutineDecl,
    routine_id: &str,
    source: &str,
    source_unit_id: &str,
    source_table_name: Option<&str>,
    base: SiteIdBase,
) -> (super::features::PFeatures, SiteIdBase) {
    let (features, _, _, next) = project_routine_features_ir_with(
        file,
        object_idx,
        routine,
        routine_id,
        source,
        source_unit_id,
        source_table_name,
        &crate::program::resolve::full::FileBindings::default(),
        base,
    );
    (features, next)
}

/// [`project_routine_features_ir`] with the parens-less value reads the program
/// resolver kept as calls (`program::resolve::full::ParenlessCalls`), plus each
/// site's expression index (#160 §4.2) and the implicit-record field accesses
/// ([`IrSpine::implicit_field_accesses`]), both kept apart from `PFeatures` so
/// the L2 snapshot (a `Debug` hash of `PFeatures`) does not see them. Site ids
/// are numbered from `base`; the last item is where the next declaration of
/// the same id starts ([`SiteIdBase`]).
#[allow(clippy::too_many_arguments)]
pub fn project_routine_features_ir_with(
    file: &AlFile,
    object_idx: usize,
    routine: &RoutineDecl,
    routine_id: &str,
    source: &str,
    source_unit_id: &str,
    source_table_name: Option<&str>,
    parenless_calls: &crate::program::resolve::full::FileBindings,
    base: SiteIdBase,
) -> (
    super::features::PFeatures,
    crate::program::site_key::SiteExprs,
    Vec<PFieldAccess>,
    SiteIdBase,
) {
    let p = routine_features_partial(
        file,
        object_idx,
        routine,
        routine_id,
        source,
        source_unit_id,
        source_table_name,
        parenless_calls,
        base,
    );
    let record_variables = ir_record_variables(
        file,
        object_idx,
        routine,
        routine_id,
        source_table_name,
        parenless_calls,
    );
    let variables = ir_variables(file, object_idx, routine, source, source_unit_id);
    let features = super::features::PFeatures {
        loops: p.loops,
        operation_sites: p.operation_sites,
        record_operations: p.record_operations,
        call_sites: p.call_sites,
        field_accesses: p.field_accesses,
        record_variables,
        nesting_depth: p.nesting_depth,
        has_branching: p.has_branching,
        unreachable_statements: p.unreachable_statements,
        identifier_references: p.identifier_references,
        variables,
        var_assignments: p.var_assignments,
        condition_references: p.condition_references,
        statement_tree: p.statement_tree,
        scope_frames: Vec::new(),
    };
    (
        features,
        p.site_exprs,
        p.implicit_field_accesses,
        p.next_base,
    )
}

// ---- record_variables (params + locals + implicit Rec) ----

/// Table name from a `Record …` type string (`Record Customer` /
/// `Record "Sales Header"` / `Record Customer temporary`). None if not a record /
/// no subtype. A quoted name is returned by its LOGICAL name (#240): an escaped
/// `""` does not end the name and is one `"` (`Record "A ""B"" C"` -> `A "B" C`).
/// A name with its namespace is returned whole, as it is written (`Harbour."Sales Line"`,
/// `"Harbour".Crate`, ENG-1302), without the white space, comments and directive lines that AL
/// allows around its dots.
pub(crate) fn parse_record_table_name(ty: &str) -> Option<String> {
    let t = ty.trim();
    if !is_record_type_str(t) {
        return None;
    }
    let mut rest = t[6..].trim_start();
    // A comment may hold a dot or a quote.
    let clean;
    if (rest.lines()).any(|l| l.trim_start().fold_identifier().starts_with("#if")) {
        // The builds name different tables.
        return None;
    }
    if rest.contains("/*") || rest.contains("//") || rest.contains('\n') {
        clean = crate::program::model::table_relation::strip_comments_and_directives(rest);
        rest = clean.trim();
    }
    if rest.is_empty() {
        return None;
    }
    let mut whole = crate::program::resolve::receiver::strip_trailing_temporary(rest);
    if super::features::namespaced_key(&whole).is_some() {
        let mut quoted = false;
        whole.retain(|c| {
            quoted ^= c == '"';
            quoted || !c.is_whitespace()
        });
        return Some(whole);
    }
    if let Some(after) = rest.strip_prefix('"') {
        let bytes = after.as_bytes();
        let mut i = 0;
        loop {
            i += after[i..].find('"')?;
            if bytes.get(i + 1) == Some(&b'"') {
                i += 2;
                continue;
            }
            return Some(super::scope::unescape_al_identifier(&after[..i]));
        }
    } else {
        rest.split_whitespace().next().map(|w| w.to_string())
    }
}

/// True when `ty` is an AL `Record` variable type (`Record`, `Record Customer`,
/// `Record "Sales Header" temporary`). MUST NOT match the distinct built-in types
/// `RecordRef` / `RecordId` — legacy keys off the grammar's `record_type` node, which
/// those don't produce; a naive `starts_with("record")` wrongly classifies them as
/// record variables (then their record ops get a spurious Known(false) temp_state via
/// the backfill — the L3 RecordRef-flow divergence). The discriminator: after the
/// `record` prefix the next char must be whitespace or `"` (a table follows), or the
/// type is exactly `record`.
pub(crate) fn is_record_type_str(ty: &str) -> bool {
    let lc = ty.trim().to_ascii_lowercase();
    match lc.strip_prefix("record") {
        Some(rest) => rest.is_empty() || rest.starts_with(' ') || rest.starts_with('"'),
        None => false,
    }
}

/// Whether the record of `o`'s own dataitem or table element `name` is temporary: known only
/// when every declaration of the name says the same, in every build. Else unknown (ENG-666): the
/// record is a real one in some `#if` arm. The rule of `receiver::report_dataitem_temporary`,
/// over this one object.
fn dataset_item_temp_state(o: &al_syntax::ir::ObjectDecl, name: &str) -> PTempState {
    let mut states = o
        .dataset_items
        .iter()
        .filter(|d| d.name.eq_fold_identifier(name))
        .map(|d| d.use_temporary);
    match states.next() {
        Some(Some(first)) if states.all(|s| s == Some(first)) => super::scope::ts_known(first),
        _ => ts_unknown(),
    }
}

/// Per-routine `record_variables` (`PRecordVariable`) from the owned IR: record
/// parameters, local record vars, and the implicit `Rec` of a table/page/pageext/
/// codeunit-TableNo method. Mirrors `scope::extract_record_variables` + the
/// implicit-Rec seeding in `project_routine_features`, plus a named return value of
/// a record type ([`named_return_var`]) and the report's dataitem names.
pub fn ir_record_variables(
    file: &AlFile,
    object_idx: usize,
    routine: &RoutineDecl,
    routine_id: &str,
    source_table_name: Option<&str>,
    bindings: &crate::program::resolve::full::FileBindings,
) -> Vec<super::features::PRecordVariable> {
    use super::features::PRecordVariable;
    use super::scope::{ts_known, ts_param_dependent};
    let o = &file.objects[object_idx];
    let mut out: Vec<PRecordVariable> = Vec::new();
    // ENG-800: of a header that varies by `#if`, one arm is read; another may leave the keyword out.
    let every_header = routine.body.is_none_or(|b| file.ir.signature_complete(b));
    let own_record = |temporary: bool, every_build: bool| match temporary && !every_build {
        true => ts_unknown(),
        false => ts_known(temporary),
    };

    // Record parameters (index = position among ALL params).
    for (i, p) in routine.params.iter().enumerate() {
        let Some(ty) = p.ty.as_deref() else { continue };
        if !is_record_type_str(ty) {
            continue;
        }
        // ENG-1026: a `var` parameter is its caller's record, the `temporary` keyword or not
        // (measured on BC 28.4: a physical record passed to one is written). By value it is a copy.
        // Another arm of a varying header may take one: `ModelParameter::copied` (ENG-1227).
        let temp_state = if p.by_ref {
            ts_param_dependent(i as u32)
        } else {
            own_record(p.temporary, every_header)
        };
        out.push(PRecordVariable {
            id: format!("{}/rv/{}", routine_id, p.name.fold_identifier()).into(),
            name: p.name.clone(),
            table_name: parse_record_table_name(ty),
            temp_state,
            is_parameter: true,
            parameter_index: Some(i as u32),
            scope: None,
            is_receiver: false,
            is_implicit: false,
        });
    }

    // The named return value of a record type (AL scope order: parameters, the
    // return value, locals). It is the routine's own copy, as temporary as its
    // declared type says. ENG-246 (Fable r1 F4): a return value named `Rec` is the
    // name's referent (alc 18.0.41: `Rec.X` binds to it, bare names to the object's
    // own record), so it keeps its row and the implicit one takes a reserved name.
    if let Some((name, ty)) = named_return_var(routine)
        && is_record_type_str(ty)
    {
        out.push(PRecordVariable {
            id: format!("{}/rv/{}", routine_id, name.fold_identifier()).into(),
            name: name.to_string(),
            table_name: parse_record_table_name(ty),
            temp_state: own_record(routine.return_temporary(), every_header),
            is_parameter: false,
            parameter_index: None,
            scope: None,
            is_receiver: false,
            is_implicit: false,
        });
    }

    // Local record declarations.
    let every_local = routine.body.is_none_or(|b| file.ir.locals_complete(b));
    let local = |v: &al_syntax::ir::VarDecl| {
        let ty = v.ty.as_deref().filter(|ty| is_record_type_str(ty))?;
        Some(PRecordVariable {
            id: format!("{}/rv/{}", routine_id, v.name.fold_identifier()).into(),
            name: v.name.clone(),
            table_name: parse_record_table_name(ty),
            temp_state: own_record(v.temporary, every_local),
            is_parameter: false,
            parameter_index: None,
            scope: None,
            is_receiver: false,
            is_implicit: false,
        })
    };
    out.extend(routine.locals.iter().filter_map(local));
    let own = out.len();
    for v in &routine.locals {
        let globals = globals_behind(&file.ir, routine, &o.globals, &v.name).iter();
        let globals = globals.filter(|g| g.name.eq_fold_identifier(&v.name));
        out.extend(globals.filter_map(local));
    }
    join_declarations(&mut out);
    out.truncate(own);

    // ENG-848: a record the routine doesn't declare may be temporary, one of its name that it hides stored.
    let unless_hidden = |state| {
        if state == ts_known(false) || lists_own_declarations(&file.ir, routine) {
            state
        } else {
            ts_unknown()
        }
    };

    // Implicit `Rec` (skip when a declared `Rec` already exists). table/tableext
    // methods + pageext always; page only with a SourceTable; codeunit only with a
    // TableNo (whose value is the Rec's table_name). table/page/pageext leave
    // table_name None (L3 fills from the effective own table).
    let prop = |name: &str| {
        o.properties
            .iter()
            .find(|p| p.name == name)
            .map(|p| p.value.as_str())
    };
    // Exactly one outer quote pair, then the LOGICAL name (#240): `trim_matches`
    // would also eat a trailing escaped quote (`"Q ""X"""`).
    let logical =
        |s: &str| super::scope::unescape_al_identifier(super::node_util::strip_quotes(s.trim()));
    // ENG-246: a `TableNo` codeunit's implicit `Rec` exists in its `OnRun` only ([`tableno_rec`]).
    let codeunit_tableno = if tableno_rec(o, routine) {
        prop("tableno").map(logical).filter(|s| !s.is_empty())
    } else {
        None
    };
    // A report DATAITEM trigger's implicit `Rec` is typed to its enclosing dataitem's
    // source table (set directly, like codeunit TableNo). The two are mutually
    // exclusive (a routine is in a codeunit OR a report); mirror legacy precedence
    // (dataitem first) for `direct_rec_table`. The IR's dataitem table keeps a `""`.
    // ENG-655: the resolver's binding of a dataitem trigger's record (its table, also for a report
    // extension's `modify(<dataitem>)` trigger, and its `UseTemporary`).
    // Looked up only for a dataitem trigger: the position scan is linear in the object's routines.
    let dataitem_rec = routine
        .in_report_dataitem()
        .then(|| o.routines.iter().position(|r| std::ptr::eq(r, routine)))
        .flatten()
        .and_then(|ri| bindings.dataitem_rec.get(&(object_idx, ri)));
    let direct_rec_table = routine
        .dataitem_source_table()
        .map(super::scope::unescape_al_identifier)
        .or_else(|| dataitem_rec.and_then(|d| d.table.as_deref().map(str::to_string)))
        .or(codeunit_tableno);
    // Page implicit Rec is gated on the RESOLVED source_table_name (as in
    // `implicit_base_receiver`), not merely the SourceTable property's presence —
    // mirroring `project_routine_features`'s `source_table_name` arg.
    let own_record_rec = has_own_record_rec(o, source_table_name);
    let has_implicit_rec =
        own_record_rec || direct_rec_table.is_some() || routine.in_report_dataitem();
    // A declared `Rec` shadows the implicit one ([`shadows_implicit_rec`]); a global
    // record `Rec` is then promoted at L3 (`workspace.rs`), which skips names
    // already present.
    // ENG-246: seeded even when shadowed, under a reserved name then ([`implicit_rec_name`]): bare fields and bare
    // record methods still work on it (BC 28.4, tests/bc-probes/eng246-bare-rec).
    if has_implicit_rec {
        let name = implicit_rec_name(o, routine, own_record_rec);
        // A table (extension) PROCEDURE runs on the record it is called on, so its
        // `Rec` is as temporary as the caller's receiver: parameter-dependent on
        // the reserved receiver index, substituted at each call site from
        // `PCallSite::receiver_temp_state`. A table (extension) TRIGGER is the
        // same (#96): it runs on the record of the operation that fires it
        // (`T.Validate(F, …)`, `T.Insert(true)`), so its `Rec` is
        // parameter-dependent too, and each `implicit-trigger` edge binds the
        // receiver index to that operation's own temp state. A trigger the
        // platform fires (no caller edge) stays a root with a PD `Rec`, exactly
        // like an uncalled table procedure. ENG-655: a report dataitem's record is as temporary
        // as its dataitem's `UseTemporary` (the resolver's binding; unknown when it could not
        // tell; with no resolution, the own dataitem's IR, and unknown in a `modify` trigger).
        // Every other object kind keeps
        // `Known(false)`.
        let rec_temp_state = if matches!(o.kind, ObjectKind::Table | ObjectKind::TableExtension) {
            ts_param_dependent(super::features::RECEIVER_PARAM_INDEX)
        } else if let Some(d) = dataitem_rec {
            d.temporary.map_or_else(ts_unknown, ts_known)
        } else if routine.dataitem_source_table().is_some() && !bindings.resolved {
            routine
                .enclosing_member
                .as_ref()
                .map_or_else(ts_unknown, |(m, _)| dataset_item_temp_state(o, m))
        } else if routine.in_report_dataitem() {
            // The resolver could not tell, or (unresolved) a `modify` trigger, whose dataitem is
            // the base report's.
            ts_unknown()
        } else {
            ts_known(false)
        };
        // A page's row is marked in `workspace.rs`: whether the page is temporary is known later.
        let rec_temp_state = unless_hidden(rec_temp_state);
        // #299: the Table / TableExtension receiver.
        // ENG-246: a return value named `Rec` now shadows it ([`shadows_implicit_rec`]), so this row, under its
        // reserved name then, is the receiver either way.
        let is_receiver = matches!(o.kind, ObjectKind::Table | ObjectKind::TableExtension);
        out.push(PRecordVariable {
            id: format!("{}/rv/{}", routine_id, name.fold_identifier()).into(),
            name,
            table_name: direct_rec_table,
            temp_state: rec_temp_state,
            is_parameter: false,
            parameter_index: None,
            scope: None,
            is_receiver,
            is_implicit: true,
        });
    }

    // Report dataitem NAMES are in scope as record vars across ALL the report's
    // routines (a dataitem may be referenced by name as a record typed to its source
    // table). Seed each, skipping any name already declared (never shadow). Mirrors
    // `project_routine_features`'s report_dataitem_record_vars block.
    if matches!(
        o.kind,
        ObjectKind::Report | ObjectKind::ReportExtension | ObjectKind::XmlPort
    ) {
        for (di_name, di_table) in &o.dataitems {
            if out.iter().any(|v| v.name.eq_fold_identifier(di_name)) {
                continue;
            }
            out.push(PRecordVariable {
                id: format!("{}/rv/dataitem/{}", routine_id, di_name).into(),
                name: di_name.clone(),
                // The IR keeps a `""`; the model stores the LOGICAL name (#240).
                table_name: Some(super::scope::unescape_al_identifier(di_table)),
                // The row stands for every declaration of the name (`#if` arms).
                temp_state: unless_hidden(dataset_item_temp_state(o, di_name)),
                is_parameter: false,
                parameter_index: None,
                scope: None,
                is_receiver: false,
                is_implicit: false,
            });
        }
    }

    out
}

/// Object-global RECORD variables (`PRecordVariable`, scope=global) from the IR's
/// object globals — mirrors `scope::extract_object_global_record_vars`. The L3 emitter
/// promotes these into each routine's record_variables (honoring shadowing). One row per
/// lowercased name, for all its `#if`/`#else` declarations (the IR carries both; ENG-800:
/// [`join_declarations`]).
pub fn ir_object_global_record_vars(
    o: &al_syntax::ir::ObjectDecl,
    object_id: &str,
) -> Vec<super::features::PRecordVariable> {
    use super::features::PRecordVariable;
    use super::scope::ts_known;
    let mut out = Vec::new();
    for v in &o.globals {
        let Some(ty) = v.ty.as_deref() else { continue };
        if !is_record_type_str(ty) {
            continue;
        }
        out.push(PRecordVariable {
            id: format!("{}/grv/{}", object_id, v.name.fold_identifier()).into(),
            name: v.name.clone(),
            table_name: parse_record_table_name(ty),
            temp_state: ts_known(v.temporary),
            is_parameter: false,
            parameter_index: None,
            scope: Some("global".to_string()),
            is_receiver: false,
            is_implicit: false,
        });
    }
    join_declarations(&mut out);
    let mut seen: HashSet<String> = HashSet::new();
    out.retain(|v| seen.insert(v.name.fold_identifier()));
    out
}

// ---- entry temp-contract guard (G-2): `if not X.IsTemporary then Error(...)` ----

fn ir_unwrap_parens(file: &AlFile, eid: ExprId) -> ExprId {
    let mut e = eid;
    while let ExprKind::Parenthesized(inner) = &file.ir.expr(e).kind {
        e = *inner;
    }
    e
}

/// `<X>.IsTemporary` / `<X>.IsTemporary()` with `<X>` a BARE identifier / quoted id →
/// the receiver name (unquoted, lowercased). Mirrors `istemporary_receiver`.
/// `bare_is_rec` (ENG-541): a bare `IsTemporary[()]` is `Rec`'s, as in a table's own trigger;
/// the caller has checked that no declaration takes the name.
fn ir_istemporary_receiver(file: &AlFile, eid: ExprId, bare_is_rec: bool) -> Option<String> {
    let eid = ir_unwrap_parens(file, eid);
    let member_eid = match &file.ir.expr(eid).kind {
        // `IsTemporary()` takes no arguments.
        ExprKind::Call { function, args } if args.is_empty() => *function,
        ExprKind::Member { .. } | ExprKind::Identifier(_) => eid,
        _ => return None,
    };
    if let ExprKind::Identifier(n) = &file.ir.expr(member_eid).kind {
        return (bare_is_rec && n.eq_fold_identifier("istemporary")).then(|| "rec".to_string());
    }
    let ExprKind::Member { object, member, .. } = &file.ir.expr(member_eid).kind else {
        return None;
    };
    if !member
        .trim()
        .trim_matches('"')
        .eq_fold_identifier("istemporary")
    {
        return None;
    }
    match &file.ir.expr(*object).kind {
        ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n) => Some(n.trim().fold_identifier()),
        _ => None,
    }
}

/// ENG-1160: whether statement `sid` holds an `#if` (`source`: `file`'s text). The lowered condition has
/// one arm only, so another build may ask less of the record than the guard seems to.
pub(crate) fn varies_by_build(file: &AlFile, source: &str, sid: al_syntax::ir::StmtId) -> bool {
    directives(source, file.ir.stmt(sid).origin.byte())
        .next()
        .is_some()
}

/// Where the `#if`, `#elif`, `#else` and `#endif` in `range` of `source` start, and whether each is an
/// `#if`. A directive is the first thing on its line (alc: AL0620), so a `#` in a string or after `//` is
/// none.
pub(crate) fn directives(
    source: &str,
    range: std::ops::Range<usize>,
) -> impl Iterator<Item = (usize, bool)> + '_ {
    let text = source.get(range.clone()).unwrap_or_default();
    text.match_indices('#').filter_map(move |(i, _)| {
        let line = source[..range.start + i].rsplit('\n').next()?;
        if !line.chars().all(char::is_whitespace) {
            return None;
        }
        let word = text[i + 1..].trim_start_matches([' ', '\t']);
        let word = word.split(|c: char| !c.is_alphanumeric()).next()?;
        ["if", "elif", "else", "endif"]
            .iter()
            .position(|w| word.eq_ignore_ascii_case(w))
            .map(|w| (range.start + i, w == 0))
    })
}

/// ENG-78: the byte offset of a statement of `routine` with an `#if` inside it, or `None`. The lowered
/// expression has one arm only, so another build may take another branch, set another value or call
/// something else. Not counted, since every arm of them is read: an `#if` around whole statements, one in
/// a block inside the statement, one around the branches of a `case` or its first labels, and one that
/// splits an `if` from its branch (`#if X if A then #endif Stmt;`, which makes the routine untrusted:
/// ENG-14).
pub(crate) fn varying_statement(
    file: &AlFile,
    source: &str,
    routine: &RoutineDecl,
) -> Option<usize> {
    use al_syntax::ir::BlockItem;
    let varies = |r: std::ops::Range<usize>| directives(source, r).next().is_some();
    let body = routine.body?;
    if !varies(routine.origin.byte()) {
        return None;
    }
    let ir = &file.ir;
    let mut first: Option<usize> = None;
    let mut blocks = vec![body];
    while let Some(b) = blocks.pop() {
        for item in &ir.block(b).items {
            let sid = match item {
                BlockItem::Stmt(s) => *s,
                BlockItem::Preproc(g) => {
                    blocks.extend(&g.branches);
                    continue;
                }
            };
            let st = ir.stmt(sid);
            let at = st.origin.byte();
            let mut inner = Vec::new();
            let mut end = at.end;
            let mut own = false;
            match &st.kind {
                StmtKind::Block(b) => {
                    blocks.push(*b);
                    continue;
                }
                // Also the lowerer's marker for code it doesn't trust, which spans all of that code.
                StmtKind::Unknown => continue,
                StmtKind::If {
                    cond,
                    then_block,
                    else_block,
                } => {
                    inner.push(*then_block);
                    inner.extend(else_block);
                    // A split `if`: only its condition may hide an arm.
                    if source[at.start..].starts_with('#')
                        || ir.block(*then_block).origin.byte().start == at.start
                    {
                        let cond = ir.expr(*cond).origin.byte();
                        // What the lowered condition leaves out stands right before or after it.
                        let (before, after) = (&source[..cond.start], &source[cond.end..]);
                        let whole = (before.trim_end().as_bytes().last_chunk::<2>())
                            .is_some_and(|w| w.eq_ignore_ascii_case(b"if"))
                            && (after.trim_start().as_bytes().first_chunk::<4>())
                                .is_some_and(|w| w.eq_ignore_ascii_case(b"then"));
                        if !whole || varies(cond) {
                            first = Some(first.map_or(at.start, |f| f.min(at.start)));
                        }
                        blocks.extend(inner);
                        continue;
                    }
                }
                StmtKind::Case {
                    branches,
                    else_block,
                    ..
                } => {
                    blocks.extend(branches.iter().map(|b| b.body));
                    blocks.extend(else_block);
                    end = case_head_end(source, at.clone());
                    // Of an `#if` after a branch's first label not every arm is read.
                    own = branches.iter().any(|b| {
                        let Some(label) = b.patterns.first() else {
                            return false;
                        };
                        let from = ir.expr(*label).origin.byte().start;
                        let body = ir.block(b.body).origin.byte().start;
                        let to = if body > from {
                            body
                        } else {
                            b.origin.byte().end
                        };
                        // An arm before it is read when it holds whole labels, not `B() or`.
                        let part = |(at, is_if): (usize, bool)| {
                            !is_if && !source[..at].trim_end().ends_with([',', ':', ';'])
                        };
                        directives(source, b.origin.byte().start..from).any(part)
                            || directives(source, from..to).any(|(_, is_if)| is_if)
                    });
                }
                StmtKind::While { body, .. }
                | StmtKind::Repeat { body, .. }
                | StmtKind::For { body, .. }
                | StmtKind::Foreach { body, .. }
                | StmtKind::With { body, .. }
                | StmtKind::AssertError(body) => inner.push(*body),
                StmtKind::Try { body, catch_block } => {
                    inner.push(*body);
                    inner.extend(catch_block);
                }
                StmtKind::Assignment { .. }
                | StmtKind::Call(_)
                | StmtKind::Exit(_)
                | StmtKind::Break
                | StmtKind::Continue => {}
            }
            // The statement's own text: what is outside its inner blocks. An empty body may have the whole
            // statement's range; then all of it counts.
            let mut from = at.start;
            for b in &inner {
                let r = ir.block(*b).origin.byte();
                if r.start > from {
                    own |= varies(from..r.start);
                    from = r.end;
                }
            }
            own |= from < end && varies(from..end);
            if own {
                first = Some(first.map_or(at.start, |f| f.min(at.start)));
            }
            blocks.extend(inner);
        }
    }
    first
}

/// Where the head of the `case` at `at` ends: after its `of`, or the end of the statement.
fn case_head_end(source: &str, at: std::ops::Range<usize>) -> usize {
    let text = source.get(at.clone()).unwrap_or_default().as_bytes();
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80;
    let mut quote = None;
    let mut i = 0;
    while i < text.len() {
        let c = text[i];
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
            }
            None if c == b'\'' || c == b'"' => quote = Some(c),
            None if text[i..].starts_with(b"//") => {
                i += text[i..].iter().take_while(|b| **b != b'\n').count();
                continue;
            }
            None if text[i..].starts_with(b"/*") => {
                let n = text[i..].windows(2).skip(2).position(|w| w == b"*/");
                i = n.map_or(text.len(), |n| i + n + 4);
                continue;
            }
            None if word(c) => {
                let n = text[i..].iter().take_while(|b| word(**b)).count();
                if text[i..i + n].eq_ignore_ascii_case(b"of") {
                    return at.start + i + n;
                }
                i += n;
                continue;
            }
            None => {}
        }
        i += 1;
    }
    at.end
}

/// The receiver of an `if not <X>.IsTemporary[()] then Error(...)` (or
/// `<X>.IsTemporary = false`) guard STATEMENT — `<X>` a bare identifier, the
/// then-branch a single PARENFUL `Error(...)` call. Mirrors `is_temporary_error_guard`.
/// `bare_is_rec`: see [`ir_istemporary_receiver`]. `or_exit` (ENG-1090): `exit;` and `exit(<literal>)`
/// count too. Any other value may work on the stored record: `exit(X.Delete())`.
fn ir_is_temporary_guard(
    file: &AlFile,
    source: &str,
    sid: al_syntax::ir::StmtId,
    bare_is_rec: bool,
    or_exit: bool,
) -> Option<String> {
    use al_syntax::ir::{BinaryOp, BlockItem, Literal, UnaryOp};
    if varies_by_build(file, source, sid) {
        return None;
    }
    let StmtKind::If {
        cond,
        then_block,
        else_block,
    } = &file.ir.stmt(sid).kind
    else {
        return None;
    };
    if else_block.is_some() {
        return None;
    }
    let cond_eid = ir_unwrap_parens(file, *cond);
    let receiver = match &file.ir.expr(cond_eid).kind {
        ExprKind::Unary {
            op: UnaryOp::Not,
            operand,
        } => ir_istemporary_receiver(file, *operand, bare_is_rec)?,
        ExprKind::Binary {
            op: BinaryOp::Eq,
            lhs,
            rhs,
        } => {
            let is_false = |e: ExprId| {
                matches!(
                    &file.ir.expr(ir_unwrap_parens(file, e)).kind,
                    ExprKind::Literal(Literal::Bool(false))
                )
            };
            if is_false(*rhs) {
                ir_istemporary_receiver(file, *lhs, bare_is_rec)?
            } else if is_false(*lhs) {
                ir_istemporary_receiver(file, *rhs, bare_is_rec)?
            } else {
                return None;
            }
        }
        _ => return None,
    };
    // then-branch: a single PARENFUL `Error(...)` call (call_expression, not a parenless
    // call statement — matching legacy `is_error_call`'s `kind == "call_expression"`), or the `exit`.
    // An `#if` group in the branch is no guard: some build may go on.
    let [BlockItem::Stmt(only)] = file.ir.block(*then_block).items.as_slice() else {
        return None;
    };
    let call_eid = match &file.ir.stmt(*only).kind {
        StmtKind::Call(call_eid) => call_eid,
        StmtKind::Exit(value) => {
            let harmless =
                value.is_none_or(|v| matches!(file.ir.expr(v).kind, ExprKind::Literal(_)));
            return (or_exit && harmless).then_some(receiver);
        }
        _ => return None,
    };
    let call = file.ir.expr(*call_eid);
    if call.origin.kind_text() != "call_expression" {
        return None;
    }
    let ExprKind::Call { function, .. } = &call.kind else {
        return None;
    };
    match &file.ir.expr(*function).kind {
        ExprKind::Identifier(n) if n.eq_fold_identifier("error") => Some(receiver),
        _ => None,
    }
}

/// What [`ir_entry_temp_guard`] finds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryTempGuard {
    /// The record it speaks of, folded.
    pub receiver: String,
    /// The line and column where the guard ends. What stands in it runs for a stored record (ENG-759).
    /// Kept here, since a body that can't be trusted has a guard and no statement tree.
    pub end: (u32, u32),
}

impl EntryTempGuard {
    /// Whether `at` runs for a temporary record only.
    #[must_use]
    pub fn is_before(&self, at: &super::features::PAnchor) -> bool {
        (at.start_line, at.start_column) >= self.end
    }
}

/// IR port of `entry_temp_guard_receiver_of` (the caller verifies that the receiver
/// is a record var). The guard must be the FIRST body statement. It speaks of the body after it only:
/// where it exits, the caller goes on, with a record that may be stored (ENG-1090). A `RecordRef` has no
/// guard: the body may open a stored table with it. Nor has an `Error` that may take an `ErrorInfo`: under
/// a collecting procedure a collectible one lets the body go on with the stored record (measured).
pub fn ir_entry_temp_guard(
    file: &AlFile,
    source: &str,
    object_idx: usize,
    routine: &RoutineDecl,
    bindings: &crate::program::resolve::full::FileBindings,
) -> Option<EntryTempGuard> {
    let body = routine.body?;
    // A leading `#if` group is not the guard: some build may skip it (B2).
    let first = match file.ir.block(body).items.first()? {
        BlockItem::Stmt(s) => *s,
        BlockItem::Preproc(_) => return None,
    };
    // Nor is one after a directive in a block whose arms the lowerer couldn't keep apart, such as arms that
    // close the body themselves: it may stand in one arm only. An `Unknown` beside it marks such a block.
    let flat = (file.ir.block(body).items.iter()).any(
        |i| matches!(i, BlockItem::Stmt(s) if matches!(file.ir.stmt(*s).kind, StmtKind::Unknown)),
    );
    let before = file.ir.block(body).origin.byte().start..file.ir.stmt(first).origin.byte().start;
    if flat && directives(source, before).next().is_some() {
        return None;
    }
    let receiver = ir_is_temporary_guard(file, source, first, false, true).or_else(|| {
        // ENG-759: a bare `IsTemporary` in a table asks about the table's own record, unless a variable takes
        // that name or `Rec`. (Where a table declares such a procedure or field, the model drops every guard.)
        let o = (file.objects.get(object_idx)).filter(|o| o.kind == ObjectKind::Table)?;
        ir_is_temporary_guard(file, source, first, true, true).filter(|_| {
            !["IsTemporary", "Rec"]
                .iter()
                .any(|n| shadows_implicit_rec(o, routine, true, n))
        })
    })?;
    // Asked whatever the name `Error` binds to: a caller's unsettled name blocks no answer about a callee.
    if let StmtKind::If { then_block, .. } = &file.ir.stmt(first).kind
        && let [BlockItem::Stmt(only)] = file.ir.block(*then_block).items.as_slice()
        && let StmtKind::Call(error) = &file.ir.stmt(*only).kind
        && let ExprKind::Call { args, .. } = &file.ir.expr(*error).kind
        && TextProof::new(file, object_idx, routine, body, bindings).platform_error(*error, args)
            != ErrorReading::Terminates
    {
        return None;
    }
    // A declaration not listed, or a header that varies by `#if`, may make the name a `RecordRef`.
    if !lists_every_variable(&file.ir, routine) || !file.ir.signature_complete(body) {
        return None;
    }
    // Any `#if` arm's declaration counts; the routine's own ones hide the globals where every build has one.
    let is_ref = |(name, ty): (&str, Option<&str>)| {
        (name.fold_identifier() == receiver).then(|| is_record_ref_ty(ty))
    };
    let own = (routine.params.iter().map(|p| (&*p.name, p.ty.as_deref())))
        .chain(routine.locals.iter().map(|v| (&*v.name, v.ty.as_deref())))
        .chain(named_return_var(routine).map(|(name, ty)| (name, Some(ty))));
    let mut refs: Vec<bool> = own.filter_map(is_ref).collect();
    let globals = &file.objects.get(object_idx)?.globals;
    let seen = if refs.is_empty() {
        globals
    } else {
        globals_behind(&file.ir, routine, globals, &receiver)
    };
    refs.extend((seen.iter()).filter_map(|v| is_ref((&v.name, v.ty.as_deref()))));
    let end = file.ir.stmt(first).origin.end;
    (!refs.contains(&true)).then_some(EntryTempGuard {
        receiver,
        end: (end.row, end.column),
    })
}

/// ENG-541: does the table's `OnInsert` refuse a real record, in every build? Its FIRST statement is
/// `if not [Rec.]IsTemporary[()] then Error(...)`. That says what the table EXPECTS, never that a record is
/// temporary: an insert without the trigger skips it. Strict: a later guard may be skipped by an `exit`, and a
/// declaration named `IsTemporary`, `Error` or `Rec` may take the platform's name. An `exit` instead of the
/// `Error` refuses nothing: BC inserts the record all the same.
pub fn ir_table_expects_temporary(
    file: &AlFile,
    source: &str,
    o: &al_syntax::ir::ObjectDecl,
) -> bool {
    use al_syntax::ir::{BlockItem, RoutineKind};
    const NAMES: [&str; 3] = ["IsTemporary", "Error", "Rec"];
    if o.kind != ObjectKind::Table {
        return false;
    }
    let takes_a_name = |n: &str| {
        NAMES
            .iter()
            .any(|p| n.trim().trim_matches('"').eq_fold_identifier(p))
    };
    if o.fields.iter().any(|f| takes_a_name(&f.name))
        || o.routines.iter().any(|r| takes_a_name(&r.name))
    {
        return false;
    }
    let mut on_insert = o.routines.iter().filter(|r| {
        r.kind == RoutineKind::Trigger
            && r.enclosing_member.is_none()
            && r.name.eq_fold_identifier("OnInsert")
    });
    let (Some(r), None) = (on_insert.next(), on_insert.next()) else {
        return false;
    };
    // A trigger carries its object's `#if` conditions too; only one of its own may leave it out.
    if r.preproc_context() != o.preproc_context.as_slice()
        || r.parse_incomplete
        || NAMES.iter().any(|n| shadows_implicit_rec(o, r, true, n))
    {
        return false;
    }
    let first = r.body.and_then(|b| file.ir.block(b).items.first());
    matches!(first, Some(BlockItem::Stmt(s))
        if ir_is_temporary_guard(file, source, *s, true, false).as_deref() == Some("rec"))
}

// ---- variables (PVariableSymbol: params + locals + object globals) ----

/// Classify a variable initializer's RHS expression into the legacy ValueSource
/// JSON (`classify_rhs`).
fn ir_classify_rhs(file: &AlFile, eid: ExprId, source: &str) -> serde_json::Value {
    use al_syntax::ir::Literal::*;
    use serde_json::json;
    let e = file.ir.expr(eid);
    let text = &source[e.origin.byte()];
    match &e.kind {
        ExprKind::Literal(Text(_)) => {
            let v = text.trim();
            let v = v
                .strip_prefix('\'')
                .and_then(|x| x.strip_suffix('\''))
                .unwrap_or(v);
            json!({ "kind": "literal", "value": v })
        }
        ExprKind::Literal(Int(_)) | ExprKind::Literal(Decimal(_)) | ExprKind::Literal(Bool(_)) => {
            json!({ "kind": "literal", "value": text.trim() })
        }
        ExprKind::QualifiedEnum { enum_type, value } => {
            let en = &source[file.ir.expr(*enum_type).origin.byte()];
            let en = en.trim().trim_matches('"');
            json!({ "kind": "enum", "enumName": en, "member": value })
        }
        ExprKind::Identifier(n) if e.origin.kind_text() == "identifier" => {
            json!({ "kind": "constant-var", "varName": n.fold_identifier(), "initializer": { "kind": "unknown" } })
        }
        _ => json!({ "kind": "expression" }),
    }
}

/// First assignment `var := <rhs>` to `var_lc` (bare-identifier target) in DFS order;
/// returns the rhs ExprId.
fn ir_first_assignment_value(file: &AlFile, bid: BlockId, var_lc: &str) -> Option<ExprId> {
    for item in &file.ir.block(bid).items {
        match item {
            BlockItem::Stmt(s) => {
                if let Some(v) = ir_first_assignment_in_stmt(file, *s, var_lc) {
                    return Some(v);
                }
            }
            BlockItem::Preproc(g) => {
                for b in &g.branches {
                    if let Some(v) = ir_first_assignment_value(file, *b, var_lc) {
                        return Some(v);
                    }
                }
            }
        }
    }
    None
}

fn ir_first_assignment_in_stmt(
    file: &AlFile,
    sid: al_syntax::ir::StmtId,
    var_lc: &str,
) -> Option<ExprId> {
    use StmtKind::*;
    match &file.ir.stmt(sid).kind {
        Assignment {
            target,
            value,
            compound,
        } => {
            // A compound `X += v` does not DEFINE X's value -- `v` is a delta. It
            // was indistinguishable from `X := v` until the IR kept the operator
            // (#14).
            if !compound
                && matches!(&file.ir.expr(*target).kind,
                ExprKind::Identifier(x) if x.eq_fold_identifier(var_lc))
            {
                return Some(*value);
            }
            None
        }
        If {
            then_block,
            else_block,
            ..
        } => ir_first_assignment_value(file, *then_block, var_lc)
            .or_else(|| else_block.and_then(|b| ir_first_assignment_value(file, b, var_lc))),
        While { body, .. }
        | Repeat { body, .. }
        | For { body, .. }
        | Foreach { body, .. }
        | With { body, .. }
        | AssertError(body)
        | Block(body) => ir_first_assignment_value(file, *body, var_lc),
        Case {
            branches,
            else_block,
            ..
        } => {
            for br in branches {
                if let Some(v) = ir_first_assignment_value(file, br.body, var_lc) {
                    return Some(v);
                }
            }
            else_block.and_then(|b| ir_first_assignment_value(file, b, var_lc))
        }
        Try { body, catch_block } => ir_first_assignment_value(file, *body, var_lc)
            .or_else(|| catch_block.and_then(|c| ir_first_assignment_value(file, c, var_lc))),
        _ => None,
    }
}

/// Per-routine `variables` (`PVariableSymbol`): parameters, local var declarations
/// (with first-assignment initializer), and object globals — first-name-wins
/// shadowing (params/locals shadow globals). Mirrors `scope::extract_variables`.
/// NOT yet IR-modelled (absent from this corpus): named return-value variable.
pub fn ir_variables(
    file: &AlFile,
    object_idx: usize,
    routine: &RoutineDecl,
    source: &str,
    source_unit_id: &str,
) -> Vec<super::features::PVariableSymbol> {
    use super::features::PVariableSymbol;
    use super::scope::canonicalize_type_text;
    let cols = Utf16Cols::new(source);
    let anchor = |origin: &Origin, kind: &str| PAnchor {
        source_unit_id: anchor_unit(source_unit_id),
        start_line: origin.start.row,
        start_column: cols.col(origin.start.row as usize, origin.start.column as usize),
        end_line: origin.end.row,
        end_column: cols.col(origin.end.row as usize, origin.end.column as usize),
        syntax_kind: shared_vocab(kind),
    };
    let mut out: Vec<PVariableSymbol> = Vec::new();

    // 1. Parameters (synthetic all-zero anchor).
    for (i, p) in routine.params.iter().enumerate() {
        out.push(PVariableSymbol {
            name: p.name.fold_identifier(),
            declared_type: canonicalize_type_text(p.ty.as_deref().unwrap_or("")),
            scope: "parameter".to_string(),
            is_parameter: true,
            parameter_index: Some(i as u32),
            initializer: None,
            source_anchor: PAnchor {
                source_unit_id: anchor_unit(source_unit_id),
                start_line: 0,
                start_column: 0,
                end_line: 0,
                end_column: 0,
                syntax_kind: shared_vocab("parameter"),
            },
            fixed_local: None,
        });
    }

    // 2. Locals (declared_type "unknown" when absent; initializer = first assignment).
    for v in &routine.locals {
        let lc = v.name.fold_identifier();
        if out.iter().any(|x| x.is_parameter && x.name == lc) {
            continue;
        }
        let declared_type = match v.ty.as_deref() {
            Some(t) if !t.is_empty() => {
                let object = &file.objects[object_idx];
                let behind = globals_behind(&file.ir, routine, &object.globals, &lc);
                let own = types_named(&routine.locals, &lc);
                type_in_every_build(t, own.chain(types_named(behind, &lc)))
            }
            _ => "unknown".to_string(),
        };
        let initializer = routine
            .body
            .and_then(|b| ir_first_assignment_value(file, b, &lc))
            .map(|val| ir_classify_rhs(file, val, source));
        // G52: a fact only for a name with ONE declaration the routine can see.
        let declared_once = routine
            .locals
            .iter()
            .filter(|o| o.name.eq_fold_identifier(&lc))
            .count()
            == 1
            && !file.objects[object_idx]
                .globals
                .iter()
                .any(|g| g.name.eq_fold_identifier(&lc));
        let fixed_local = declared_once.then(|| super::features::FixedLocal {
            constant: super::features::label_constant_of(v.label.as_deref()),
        });
        out.push(PVariableSymbol {
            name: lc,
            declared_type,
            scope: "local".to_string(),
            is_parameter: false,
            parameter_index: None,
            initializer,
            source_anchor: anchor(&v.origin, "variable_declaration"),
            fixed_local,
        });
    }

    // 3. Object globals (first-name-wins shadowing). `ir_object_globals` has already
    //    deduped the object's own globals first-wins by lowercased name, so the only
    //    filter left here is the routine's own params/locals — which is exactly what
    //    seeding `emitted` from `out` did when this loop was inlined.
    //    ENG-246 (Fable r2 N1): a `TableNo` codeunit's `OnRun` does not see a global `Rec` ([`routine_globals`]).
    let emitted: HashSet<String> = out.iter().map(|v| v.name.clone()).collect();
    let hide_rec = tableno_rec(&file.objects[object_idx], routine);
    out.extend(
        ir_object_globals(file, object_idx, &cols, source_unit_id)
            .into_iter()
            .filter(|g| !(emitted.contains(&g.name) || (hide_rec && g.name == "rec"))),
    );

    out
}

/// ENG-800: `globals` when some build has no local `name` of `routine` though another has one (the name
/// means a global of that name there); else none.
pub(crate) fn globals_behind<'a>(
    ir: &al_syntax::ir::Ir,
    routine: &RoutineDecl,
    globals: &'a [al_syntax::ir::VarDecl],
    name: &str,
) -> &'a [al_syntax::ir::VarDecl] {
    match in_every_build(ir, routine, &routine.locals, name) {
        true => &[],
        false => globals,
    }
}

/// Whether every build that has `routine` has each of `decls`' variables called `name`.
fn in_every_build(
    ir: &al_syntax::ir::Ir,
    routine: &RoutineDecl,
    decls: &[al_syntax::ir::VarDecl],
    name: &str,
) -> bool {
    let named = || decls.iter().filter(|v| v.name.eq_fold_identifier(name));
    let starts: Vec<usize> = named().map(|v| v.origin.byte().start).collect();
    named().all(|v| {
        ir.var_wrappers_from(&v.origin, &routine.origin)
            .all(|w| w.covered_by(&starts))
    })
}

/// ENG-1307: whether `Rec` or `xRec` is a variable of `routine`'s own in one build and the record of its object `o`
/// in another. Of a header that varies one arm is read, so a parameter or return value of the name counts.
pub(crate) fn own_record_varies(
    ir: &al_syntax::ir::Ir,
    o: &al_syntax::ir::ObjectDecl,
    routine: &RoutineDecl,
) -> bool {
    let one_header = routine.body.is_none_or(|b| ir.signature_complete(b));
    let varies = |name: &str| {
        let params = routine.params.iter().map(|p| p.name.as_str());
        !one_header && (params.chain(routine.return_name())).any(|n| n.eq_fold_identifier(name))
            || !in_every_build(ir, routine, &routine.locals, name)
    };
    let at = routine.origin.byte().start;
    let has_record = matches!(
        o.kind,
        ObjectKind::Table
            | ObjectKind::TableExtension
            | ObjectKind::Page
            | ObjectKind::PageExtension
    ) || o.request_pages.iter().any(|p| p.byte().contains(&at));
    has_record && (varies("rec") || varies("xrec"))
}

/// ENG-1303: the names (folded) that the list of `routine`'s variables doesn't settle in a label
/// (`Gear::Lift`): its named return value, with its type, which hides a global of that name; and,
/// without a type, a variable that some build lacks, where the name means something else, or declares
/// with another type, where the member may be another value. What a routine declares and doesn't list
/// isn't among them (`ModelRoutine::declarations_vary`).
///
/// And whether a name that is no variable may be a field of the object's record, or a query's column,
/// not an enum. Only a kind of object that alc has shown to have neither is let through.
pub(crate) fn label_names(
    ir: &al_syntax::ir::Ir,
    object: &al_syntax::ir::ObjectDecl,
    routine: &RoutineDecl,
) -> (Vec<(String, Option<String>)>, bool) {
    let mut out: Vec<(String, Option<String>)> = Vec::new();
    // An `#if` in the signature may give it another type, or no name, in another build.
    if let Some((name, ty)) = named_return_var(routine)
        && routine.body.is_none_or(|b| ir.signature_complete(b))
    {
        let ty = super::scope::canonicalize_type_text(ty);
        out.push((name.fold_identifier(), Some(ty)));
    }
    for v in routine.locals.iter().chain(&object.globals) {
        if (ir.var_wrappers_from(&v.origin, &routine.origin))
            .next()
            .is_none()
        {
            continue;
        }
        let name = v.name.fold_identifier();
        let known = out.iter().any(|(n, _)| *n == name)
            || (routine.params.iter()).any(|p| p.name.eq_fold_identifier(&name));
        let settles = |decls: &[al_syntax::ir::VarDecl]| {
            decls.iter().any(|d| d.name.eq_fold_identifier(&name))
                && in_every_build(ir, routine, decls, &name)
        };
        let local = settles(&routine.locals);
        let behind: &[_] = if local { &[] } else { &object.globals };
        let one_type = {
            let mut types = types_named(&routine.locals, &name)
                .chain(types_named(behind, &name))
                .map(super::scope::canonicalize_type_text);
            let first = types.next();
            first.is_none_or(|first| types.all(|other| other.eq_fold_identifier(&first)))
        };
        if !known && !(one_type && (local || settles(&object.globals))) {
            out.push((name, None));
        }
    }
    let may_be_a_field = match object.kind {
        // alc 18.0.41: no field by its bare name, but in the `OnRun` of a `TableNo` codeunit, which has
        // a `Rec` row ([`tableno_rec`]).
        ObjectKind::Codeunit => false,
        // alc 18.0.41: none in the XMLport's own triggers and its elements'. A request page may have a table.
        ObjectKind::XmlPort => !object.request_page_tables.is_empty(),
        _ => true,
    };
    (out, may_be_a_field)
}

/// ENG-800: whether every variable `routine` sees is listed. A nested `#if` hides a declaration, which
/// may shadow a global or be another one of a listed name.
pub(crate) fn lists_every_variable(ir: &al_syntax::ir::Ir, routine: &RoutineDecl) -> bool {
    let complete = |b| ir.locals_complete(b) && ir.globals_complete(b);
    routine.body.is_none_or(complete)
}

/// ENG-848: whether everything `routine` declares itself (parameters, return value, locals) is listed. If not, its
/// `Rec` or `xRec` may be a record of its own, not the object's. The one question for each place that takes `Rec` for
/// a temporary record. No global is asked for: alc 18.0.41 refuses one of these names where the object has a record
/// (AL0155).
pub(crate) fn lists_own_declarations(ir: &al_syntax::ir::Ir, routine: &RoutineDecl) -> bool {
    let complete = |b| ir.signature_complete(b) && ir.locals_complete(b);
    routine.body.is_none_or(complete)
}

/// The type texts of `decls`' declarations of `name`.
fn types_named<'a>(
    decls: &'a [al_syntax::ir::VarDecl],
    name: &'a str,
) -> impl Iterator<Item = &'a str> + Clone {
    decls
        .iter()
        .filter(move |d| d.name.eq_fold_identifier(name))
        .filter_map(|d| d.ty.as_deref())
}

/// ENG-800: the type of a variable declared as `ty`, given the types of all declarations of its name
/// (`#if` arms each keep one). A record (or an array of them) is temporary only where every one says so,
/// and where they name different tables it names none.
pub(crate) fn type_in_every_build<'a>(
    ty: &'a str,
    all: impl Iterator<Item = &'a str> + Clone,
) -> String {
    use super::scope::canonicalize_type_text;
    let element = |t: &'a str| crate::record_ops::receiver_type_of(t.trim());
    let table = |t: &'a str| parse_record_table_name(element(t));
    // Nearly always the one declaration.
    if all.clone().nth(1).is_none() {
        return canonicalize_type_text(ty);
    }
    let Some(own) = table(ty) else {
        return canonicalize_type_text(ty);
    };
    let mut records = all.filter_map(|t| Some((t, table(t)?)));
    if records.clone().any(|(_, t)| !t.eq_fold_identifier(&own)) {
        // The text up to the table: `Record`, `array[2] of Record`.
        let ty = ty.trim();
        let before = ty.len() - element(ty).len();
        return canonicalize_type_text(&ty[..before + "Record".len()]);
    }
    let stored =
        records.find(|(t, _)| !crate::program::model::workspace::declares_temporary(element(t)));
    canonicalize_type_text(stored.map_or(ty, |(t, _)| t))
}

/// ENG-800: one variable, declared more than once in `rows` (`#if` arms each keep a declaration), is
/// temporary only where every one says so, and where they name different tables it names none.
fn join_declarations(rows: &mut [super::features::PRecordVariable]) {
    for i in 1..rows.len() {
        let (before, this) = rows.split_at_mut(i);
        let this = &this[0];
        if let Some(first) = before
            .iter_mut()
            .find(|r| r.name.eq_fold_identifier(&this.name))
        {
            if first.temp_state != this.temp_state {
                first.temp_state = ts_unknown();
            }
            let same = match (&first.table_name, &this.table_name) {
                (Some(a), Some(b)) => a.eq_fold_identifier(b),
                (a, b) => a.is_none() && b.is_none(),
            };
            if !same {
                first.table_name = None;
            }
        }
    }
    for i in 1..rows.len() {
        let (before, this) = rows.split_at_mut(i);
        let this = &mut this[0];
        if let Some(first) = before
            .iter()
            .find(|r| r.name.eq_fold_identifier(&this.name))
        {
            this.temp_state = first.temp_state.clone();
            this.table_name.clone_from(&first.table_name);
        }
    }
}

/// The owning object's GLOBAL variables (`PVariableSymbol`, scope=global), deduped
/// **first-wins by lowercased name** (the IR carries both `#if`/`#else` branches, so
/// one name can appear twice; a record's type is then [`type_in_every_build`]).
///
/// Every routine of the object sees the SAME list: [`ir_variables`] appends the subset
/// not shadowed by the routine's own params/locals. Split out of `ir_variables` so
/// there is ONE definition of "the object's globals" — the L3 emitter builds this list
/// once per object and shares it across the object's routines
/// ([`crate::program::model::workspace::RoutineVariables`]) instead of replicating a
/// copy into each. Sibling of [`ir_object_global_record_vars`].
pub fn ir_object_globals(
    file: &AlFile,
    object_idx: usize,
    cols: &Utf16Cols,
    source_unit_id: &str,
) -> Vec<super::features::PVariableSymbol> {
    use super::features::PVariableSymbol;
    use super::scope::canonicalize_type_text;
    let mut out: Vec<PVariableSymbol> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for g in &file.objects[object_idx].globals {
        let lc = g.name.fold_identifier();
        if !seen.insert(lc.clone()) {
            if let Some(first) = out.iter_mut().find(|v| v.name == lc) {
                let globals = &file.objects[object_idx].globals;
                let ty = std::mem::take(&mut first.declared_type);
                first.declared_type = type_in_every_build(&ty, types_named(globals, &lc));
            }
            continue;
        }
        out.push(PVariableSymbol {
            fixed_local: None,
            name: lc,
            declared_type: canonicalize_type_text(g.ty.as_deref().unwrap_or("")),
            scope: "global".to_string(),
            is_parameter: false,
            parameter_index: None,
            initializer: None,
            source_anchor: PAnchor {
                source_unit_id: anchor_unit(source_unit_id),
                start_line: g.origin.start.row,
                start_column: cols.col(g.origin.start.row as usize, g.origin.start.column as usize),
                end_line: g.origin.end.row,
                end_column: cols.col(g.origin.end.row as usize, g.origin.end.column as usize),
                syntax_kind: shared_vocab("variable_declaration"),
            },
        });
    }
    out
}

// ---- routine envelope metadata (attributes / attributes_parsed) ----

/// Faithful port of `attr_arg_from_node` over an IR expr — the attribute-argument
/// JSON ({kind,text,[value],[qualifier],[member]}). attr_arg_kind maps unhandled
/// kinds (decimal/unary/call/…) to "unknown" with no value parts.
fn ir_attr_arg(file: &AlFile, eid: ExprId, source: &str) -> serde_json::Value {
    use al_syntax::ir::Literal as L;
    use serde_json::json;
    let e = file.ir.expr(eid);
    let text = source[e.origin.byte()].to_string();
    let mut obj = serde_json::Map::new();
    let kind = match &e.kind {
        ExprKind::Literal(L::Bool(_)) => "boolean",
        ExprKind::Literal(L::Int(_)) => "integer",
        ExprKind::Literal(L::Text(_)) => "string_literal",
        ExprKind::Identifier(_) if e.origin.kind_text() == "identifier" => "identifier",
        ExprKind::QuotedIdentifier(_) => "quoted_identifier",
        ExprKind::QualifiedEnum { .. } => "qualified_enum_value",
        ExprKind::DatabaseReference(..) => "database_reference",
        ExprKind::Member { .. } => "member_expression",
        _ => "unknown",
    };
    obj.insert("kind".into(), json!(kind));
    obj.insert("text".into(), json!(text));
    let strip = |s: &str| s.trim().trim_matches(|c| c == '"' || c == '\'').to_string();
    match kind {
        "boolean" | "integer" | "identifier" => {
            obj.insert("value".into(), json!(text));
        }
        "string_literal" | "quoted_identifier" => {
            // A verbatim string's `@` is not part of its value (ENG-592).
            obj.insert("value".into(), json!(strip(text.trim_start_matches('@'))));
        }
        "qualified_enum_value" => {
            if let ExprKind::QualifiedEnum { enum_type, value } = &e.kind {
                let q = source[file.ir.expr(*enum_type).origin.byte()].to_string();
                let m = strip(value);
                obj.insert("value".into(), json!(m));
                obj.insert("qualifier".into(), json!(q));
                obj.insert("member".into(), json!(m));
            }
        }
        "database_reference" => {
            if let ExprKind::DatabaseReference(t, _) = &e.kind
                && let Some((kw, tn)) = t.split_once("::")
            {
                let m = strip(tn);
                obj.insert("value".into(), json!(m));
                obj.insert("qualifier".into(), json!(kw.trim()));
                obj.insert("member".into(), json!(m));
            }
        }
        _ => {}
    }
    serde_json::Value::Object(obj)
}

/// Routine `attributes` (raw text, document order) + `attributesParsed` JSON
/// ({name, args, raw}) from the IR — mirrors `collect_attributes`.
pub fn ir_attributes(
    routine: &RoutineDecl,
    file: &AlFile,
    source: &str,
) -> (Vec<String>, Vec<serde_json::Value>) {
    use serde_json::json;
    let mut raw = Vec::new();
    let mut parsed = Vec::new();
    for a in &routine.attributes_parsed {
        raw.push(a.raw.clone());
        let args: Vec<serde_json::Value> = a
            .args
            .iter()
            .map(|&arg| ir_attr_arg(file, arg, source))
            .collect();
        let mut one = json!({ "name": a.name, "args": args, "raw": a.raw });
        // Engine limits B2: only some builds have it (`AttributeInfo::conditional`).
        // Absent when false, so every unconditional attribute keeps its shape.
        if a.conditional {
            one["conditional"] = serde_json::Value::Bool(true);
        }
        // Another declaration of the routine lacks it (`AttributeInfo::
        // another_declaration_lacks`). Absent when false.
        if a.another_declaration_lacks {
            one["anotherDeclarationLacks"] = serde_json::Value::Bool(true);
        }
        parsed.push(one);
    }
    (raw, parsed)
}

/// IR `ObjectKind` → the L2 object-type string, mirroring `scope::object_type_for`
/// EXACTLY (including its skips: PermissionSetExtension / Profile / Entitlement and
/// any `Other` construct return `None`, so the emitter omits them — same object set
/// the legacy tree-sitter walk produced). Validated 404/404 over the r0-corpus.
pub fn ir_object_type(kind: &al_syntax::ir::ObjectKind) -> Option<&'static str> {
    use al_syntax::ir::ObjectKind::*;
    Some(match kind {
        Codeunit => "Codeunit",
        Table => "Table",
        TableExtension => "TableExtension",
        Page => "Page",
        PageExtension => "PageExtension",
        Report => "Report",
        ReportExtension => "ReportExtension",
        Query => "Query",
        XmlPort => "XMLport",
        Enum => "Enum",
        EnumExtension => "EnumExtension",
        Interface => "Interface",
        ControlAddIn => "ControlAddIn",
        PermissionSet => "PermissionSet",
        PermissionSetExtension | Profile | Entitlement | Other => return None,
    })
}

/// A source object's id segment ([`crate::engine::ids::object_key`]): its number,
/// or its LOGICAL name (the IR keeps a quoted name's inner `""`, unescaped here) when
/// it has none. The one derivation every source-side id producer uses (#83).
pub fn ir_object_key(o: &al_syntax::ir::ObjectDecl) -> String {
    crate::engine::ids::object_key(o.id, &ir_object_name(o))
}

/// A source object's LOGICAL name: the IR keeps a quoted name's inner `""`, which
/// is one `"` (#240). Every producer of a source object's or table's name (the
/// model, R0, L2) takes it here, so the name is unescaped exactly once.
pub(crate) fn ir_object_name(o: &al_syntax::ir::ObjectDecl) -> String {
    super::scope::unescape_al_identifier(&o.name)
}

// ---- object metadata (subtype / pageType / sourceTable / inherentCommit) ----

/// A page's `PageType` or a query's `QueryType` (ENG-348). One entry per `#if` arm: `API` when any
/// arm says it, so that no build's API entry is lost; else the first.
pub(crate) fn ir_page_type<'a>(
    o: &'a al_syntax::ir::ObjectDecl,
    object_type: &str,
) -> Option<&'a str> {
    let name = match object_type {
        "Page" | "PageExtension" => "pagetype",
        "Query" => "querytype",
        _ => return None,
    };
    let mut arms = o
        .properties
        .iter()
        .filter(|p| p.name == name)
        .map(|p| p.value.as_str());
    let first = arms.next()?;
    Some(
        std::iter::once(first)
            .chain(arms)
            .find(|v| v.eq_fold_identifier("api"))
            .unwrap_or(first),
    )
}

/// Object metadata from the IR's properties — mirrors `extract_object_metadata`.
/// Returns (object_subtype, page_type, source_table_name, inherent_commit_behavior).
pub fn ir_object_metadata(
    o: &al_syntax::ir::ObjectDecl,
    object_type: &str,
) -> (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
) {
    let prop = |name: &str| {
        o.properties
            .iter()
            .find(|p| p.name == name)
            .map(|p| p.value.clone())
    };
    let mut object_subtype = None;
    let mut page_type = None;
    let mut source_table_name = None;
    let mut inherent_commit_behavior = None;
    if object_type == "Codeunit" {
        object_subtype = prop("subtype");
    }
    if object_type == "Page" || object_type == "PageExtension" {
        page_type = ir_page_type(o, object_type).map(str::to_string);
        source_table_name = prop("sourcetable").map(|s| s.trim().trim_matches('"').to_string());
    }
    if object_type == "Codeunit" || object_type == "Table" || object_type == "TableExtension" {
        // One entry per `#if` arm (engine limits B2): the strictest value any
        // build declares (`error` > `ignore` > `allow`). Its reader
        // (`commit_scope::declared`) reads the property as MAY apply and keeps
        // a normal commit possible, so no build's value is lost by this.
        let rank = |v: &str| match v {
            "error" => 3,
            "ignore" => 2,
            "allow" => 1,
            _ => 0,
        };
        for p in o
            .properties
            .iter()
            .filter(|p| p.name == "inherentcommitbehavior")
        {
            let icb_raw = &p.value;
            let member = match icb_raw.rfind("::") {
                Some(sep) => icb_raw[sep + 2..].to_lowercase(),
                None => icb_raw.to_lowercase(),
            };
            let current = inherent_commit_behavior.as_deref().map_or(0, rank);
            if rank(&member) > current {
                inherent_commit_behavior = Some(member);
            }
        }
    }
    (
        object_subtype,
        page_type,
        source_table_name,
        inherent_commit_behavior,
    )
}

/// Per-routine ParameterSymbols from the IR (index/name/type_text/is_var/is_record/
/// table_name) — mirrors scope::extract_parameters. Validated byte-exact (the
/// stable-routine-id signature hash depends on type_text + is_var).
pub fn ir_parameter_symbols(routine: &RoutineDecl) -> Vec<super::scope::ParameterSymbol> {
    routine
        .params
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let ty = p.ty.as_deref().unwrap_or_default().to_string();
            let is_record = is_record_type_str(&ty);
            let table_name = if is_record {
                parse_record_table_name(&ty)
            } else {
                None
            };
            super::scope::ParameterSymbol {
                index: i as u32,
                name: p.name.clone(),
                type_text: ty,
                is_var: p.by_ref,
                is_record,
                table_name,
                declared_temporary: p.temporary,
            }
        })
        .collect()
}

/// The routine's enclosing-member discriminator: the UNESCAPED logical name of
/// the member wrapper (table field / page field / action / dataitem / …) that
/// declares this member trigger, `None` for procedures and object-level triggers
/// (`OnRun`/`OnOpenPage`).
///
/// THE single source for that string. It feeds BOTH `ModelRoutine.enclosing_member`
/// and the internal routine id's conditional 7th key part
/// ([`crate::engine::ids::CanonicalRoutineKey::enclosing_member`]) — those must be
/// the same string, and the raw IR value is only outer-quote-stripped, so the
/// unescape has to happen in exactly one place. Two call paths mint ids for the
/// same routine (`l2_workspace::build_proutine` and `l3_workspace::project_file`);
/// both go through here.
pub fn ir_enclosing_member(routine: &RoutineDecl) -> Option<String> {
    routine
        .enclosing_member
        .as_ref()
        .map(|(name, _origin)| super::scope::unescape_al_identifier(name))
}

/// Routine kind for id/classification (mirrors classify_kind): event-subscriber /
/// event-publisher from attributes, else trigger / procedure. `[InternalEvent]`
/// publishes like `[IntegrationEvent]`/`[BusinessEvent]` (G10: it was a
/// "procedure", so the model's event graph, `events fanout` and the detectors
/// left it out, and its routine id carried the procedure kind).
pub fn ir_routine_kind(routine: &RoutineDecl) -> &'static str {
    let has = |n: &str| routine.attributes.iter().any(|a| a == n);
    if has("eventsubscriber") {
        "event-subscriber"
    } else if has("integrationevent") || has("businessevent") || has("internalevent") {
        "event-publisher"
    } else if routine.kind == al_syntax::ir::RoutineKind::Trigger {
        "trigger"
    } else {
        "procedure"
    }
}

#[cfg(test)]
mod record_table_name_tests {
    /// Break: clean a text with `#if` too, and the first arm's table is it in every build.
    #[test]
    fn a_table_is_named_only_where_every_build_names_it() {
        for (ty, want) in [
            (
                "Record Mill . /* a.b */ \"No. Crate\"",
                Some("Mill.\"No. Crate\""),
            ),
            ("Record Mill.\n// c\nCrate temporary", Some("Mill.Crate")),
            ("Record Crate /* v1.2 */ temporary", Some("Crate")),
            ("Record \n#if X\n    Crate\n#else\n    Sack", None),
            ("Record Mill.\n#if X\n    Crate\n#else\n    Sack", None),
        ] {
            let name = super::parse_record_table_name(ty);
            assert_eq!(name.as_deref(), want, "{ty}");
        }
    }
}

#[cfg(test)]
mod names_in_tests {
    /// Break: without `before`, the name that begins with a quote is missed.
    #[test]
    fn a_name_with_quotes_in_it_is_found_as_written() {
        let text = "Quiet(Row);\n\"On \"\"the\"\" Row\"(1); \"\"\"On\"\" Row\"(Row)";
        let names = super::names_in(text);
        let has = |n: &str| names.iter().any(|x| x == n);
        assert!(has("quiet") && has("on \"\"the\"\" row") && has("\"\"on\"\" row"));
        assert!(has("\"on\" row"), "with one quote for two: {names:?}");
        assert!(!has("nowhere"));
    }
}

#[cfg(test)]
mod stmt_position_tests {
    use crate::program::body::l2_workspace::ir_features_for_named_routine;

    const SRC: &str = r#"
codeunit 50001 T
{
    procedure Caller()
    var
        Ok: Boolean;
    begin
        DoThing();
        if DoThing() then
            Ok := true;
        Ok := DoThing();
    end;

    procedure DoThing(): Boolean
    begin
        exit(true);
    end;
}
"#;

    /// ENG-1226: a division moves the id of no other site.
    #[test]
    fn a_division_is_numbered_after_every_other_site() {
        let sites = |divisor: &str| {
            let first = format!("Ok := 7 / {divisor} > 1;\n        DoThing();\n        Commit();");
            let source = SRC.replacen("DoThing();", &first, 1);
            let (f, _, _) =
                ir_features_for_named_routine(&source, "Caller", "g", "u").expect("routine");
            let ops = f.operation_sites.iter();
            let (divisions, others): (Vec<_>, Vec<_>) = ops
                .map(|o| (o.kind.to_string(), o.id.to_string()))
                .partition(|(kind, _)| kind == super::DIVISION);
            let calls: Vec<_> = f
                .call_sites
                .iter()
                .map(|c| (c.id.to_string(), c.operation_id.to_string()))
                .collect();
            (divisions.len(), others, calls)
        };
        let (none, others, calls) = sites("2");
        assert_eq!((none, others.len(), calls.len()), (0, 1, 3));
        assert_eq!(sites("StrLen('')").0, 1);
        assert_eq!(sites("Ok"), (1, others, calls));
    }

    #[test]
    fn statement_position_set_only_for_bare_call_statements() {
        let (features, _, _) =
            ir_features_for_named_routine(SRC, "Caller", "g", "u").expect("routine");
        let sites: Vec<(&str, bool)> = features
            .call_sites
            .iter()
            .map(|cs| (cs.callee_text.as_str(), cs.in_statement_position))
            .collect();
        // Exactly one DoThing call is a bare statement; the if-condition and the
        // assignment RHS are expression-position (result consumed).
        let stmt_count = sites
            .iter()
            .filter(|(t, p)| t.contains("DoThing") && *p)
            .count();
        let expr_count = sites
            .iter()
            .filter(|(t, p)| t.contains("DoThing") && !*p)
            .count();
        assert_eq!(stmt_count, 1, "sites: {sites:?}");
        assert_eq!(expr_count, 2, "sites: {sites:?}");
    }

    /// An object run's target, as the program engine reads it
    /// (`resolve::extract::static_database_reference_target`): a positive
    /// integer literal is the object's id, `0` and a variable name none.
    ///
    /// DISCRIMINATION (2026-11-05): removing the integer-literal arm of
    /// `object_run_callee` fails `Codeunit.Run(50001)` (target `None`).
    #[test]
    fn object_run_target_reads_an_integer_id() {
        use crate::program::body::features::PCallee;
        const SRC: &str = r#"
codeunit 50001 T
{
    procedure Caller()
    var
        Id: Integer;
    begin
        Codeunit.Run(50001);
        Page.Run(21);
        Codeunit.Run(Codeunit::"My Cu");
        Codeunit.Run(Codeunit::50002);
        Codeunit.Run(0);
        Codeunit.Run(Id);
    end;
}
"#;
        let (features, _, _) =
            ir_features_for_named_routine(SRC, "Caller", "g", "u").expect("routine");
        let got: Vec<(String, Option<String>, bool)> = features
            .call_sites
            .iter()
            .filter_map(|cs| match &cs.callee {
                PCallee::ObjectRun {
                    object_kind,
                    target_ref,
                    target_is_name,
                    ..
                } => Some((object_kind.clone(), target_ref.clone(), *target_is_name)),
                _ => None,
            })
            .collect();
        let s = |k: &str, t: Option<&str>, n: bool| (k.to_string(), t.map(str::to_string), n);
        assert_eq!(
            got,
            vec![
                s("Codeunit", Some("50001"), false),
                s("Page", Some("21"), false),
                s("Codeunit", Some("My Cu"), true),
                s("Codeunit", Some("50002"), false),
                s("Codeunit", None, false),
                s("Codeunit", None, false),
            ]
        );
    }

    /// #14: a field access says whether it reads, writes, or both. A pure write
    /// is no longer indistinguishable from a read.
    #[test]
    fn field_access_kind_read_write_readwrite() {
        use crate::program::body::features::FieldAccessKind::{Read, ReadWrite, Write};
        const SRC: &str = r#"
codeunit 50003 F
{
    procedure Caller()
    var
        R: Record Customer;
        D: Decimal;
        A: array[3] of Decimal;
    begin
        D := R.OldAmt;
        R.NewAmt := D;
        R.Cnt += 1;
        R.Total := R.Total + 1;
        A[R.Idx] := 0;
    end;
}
"#;
        let (features, _, _) =
            ir_features_for_named_routine(SRC, "Caller", "g", "u").expect("routine");
        let got: Vec<(&str, _)> = features
            .field_accesses
            .iter()
            .map(|fa| (fa.field_name.as_str(), fa.access))
            .collect();
        assert_eq!(
            got,
            [
                ("OldAmt", Read),
                ("NewAmt", Write),
                ("Cnt", ReadWrite),
                ("Total", Write),
                ("Total", Read),
                ("Idx", Read), // an index INSIDE a target is still a read
            ]
        );
    }

    /// ENG-779: a field reached through `this.` is an access of the global, under the name its
    /// record operations carry. Not recorded: a global that is no record, and `this.G` where a local
    /// `G` hides the global (one name would stand for two records; its operations are left out too).
    #[test]
    fn a_field_through_this_is_the_globals_field() {
        use crate::program::body::features::FieldAccessKind::{Read, Write};
        const SRC: &str = r#"
codeunit 50003 F
{
    var
        G: Record Customer;
        "Q R": Record Customer;
        Tool: Codeunit "Some Tool";

    procedure Caller()
    var
        G: Record Vendor;
        D: Decimal;
    begin
        this.G.Amt := 1;
        D := this."Q R"."Net Amt";
        this."Q R".Cnt := 3;
        D := this.Tool.Amt;
        G.Amt := 2;
    end;
}
"#;
        let (features, _, _) =
            ir_features_for_named_routine(SRC, "Caller", "g", "u").expect("routine");
        let got: Vec<(&str, &str, _)> = features
            .field_accesses
            .iter()
            .map(|fa| {
                (
                    fa.record_variable_name.as_str(),
                    fa.field_name.as_str(),
                    fa.access,
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("\"Q R\"", "Net Amt", Read),
                ("\"Q R\"", "Cnt", Write),
                ("G", "Amt", Write), // the local's own field
            ]
        );
    }

    /// Agent-tasks D1: a bare field in a table trigger is a field access of
    /// the implicit `Rec` (`implicit_field_accesses`), with its access kind;
    /// a local, a global, and a record method's field-naming argument
    /// (`TestField(F)`, `SetRange(F, …)`'s first, `Other.SetRange(F)`,
    /// `FieldError(F)`) are not. A codeunit routine has no implicit record.
    #[test]
    fn implicit_record_field_accesses() {
        use crate::program::body::features::FieldAccessKind::{Read, ReadWrite, Write};
        const SRC: &str = r#"
table 50100 T
{
    fields
    {
        field(1; Amount; Decimal)
        {
            trigger OnValidate()
            var
                L: Decimal;
            begin
                Amount := Amount + 1;
                "Unit Price" += 1;
                L := 0;
                TestField(Amount);
                SetRange("Unit Price", Amount);
                Other.SetRange(Amount);
                FieldError(Amount);
                G := 1;
            end;
        }
        field(2; "Unit Price"; Decimal) { }
    }
    var
        Other: Record T;
        G: Integer;
}

codeunit 50101 C
{
    procedure P()
    begin
        Amount := 1;
    end;
}
"#;
        let implicit = |name: &str| {
            let f = al_syntax::parse(SRC);
            for (oi, o) in f.objects.iter().enumerate() {
                if let Some(r) = o.routines.iter().find(|r| r.name == name) {
                    return super::project_routine_features_ir_with(
                        &f,
                        oi,
                        r,
                        "id",
                        SRC,
                        "u",
                        None,
                        &crate::program::resolve::full::FileBindings::default(),
                        super::SiteIdBase::default(),
                    )
                    .2
                    .into_iter()
                    .map(|fa| (fa.record_variable_name, fa.field_name, fa.access))
                    .collect::<Vec<_>>();
                }
            }
            panic!("no routine {name}")
        };
        let rec = |f: &str, a| ("Rec".to_string(), f.to_string(), a);
        assert_eq!(
            implicit("OnValidate"),
            [
                rec("Amount", Write),
                rec("Amount", Read),
                rec("Unit Price", ReadWrite),
                rec("Amount", Read), // SetRange's VALUE argument is a read
            ]
        );
        assert_eq!(implicit("P"), []);
    }

    /// ENG-173 (sol r2): a record operation's call the resolver says a table procedure may take
    /// (`FileBindings::table_procedure`) is an ordinary call site too. When only the procedure
    /// runs, there is no operation and the statement tree holds the call; when both may run, the
    /// tree holds the two as alternatives: an `if` with the operation in one branch and the call
    /// in the other, so a walker never runs both nor misses the call.
    ///
    /// Discrimination (2026-11-23): the walk ignoring the decision (no call site) fails both
    /// rows; the both-may node built as the operation alone fails the second; restored, passes.
    #[test]
    fn a_table_procedure_call_is_a_call_site_in_the_statement_tree() {
        const SRC: &str = r#"
table 50100 T
{
    fields { field(1; K; Integer) { } }
    procedure Next(var R: RecordRef; B: Boolean) begin end;
}
codeunit 50101 C
{
    procedure P()
    var
        E: Record T;
        RR: RecordRef;
    begin
        E.Next(RR, true);
    end;
}
"#;
        let tree = |user_only: bool| {
            let f = al_syntax::parse(SRC);
            let call =
                f.ir.iter_stmts()
                    .find_map(|s| match s.kind {
                        al_syntax::ir::StmtKind::Call(x) => Some(x),
                        _ => None,
                    })
                    .expect("precondition: the call statement");
            let mut bindings = crate::program::resolve::full::FileBindings::default();
            bindings.table_procedure.insert(call, user_only);
            let (oi, r) = f
                .objects
                .iter()
                .enumerate()
                .find_map(|(oi, o)| o.routines.iter().find(|r| r.name == "P").map(|r| (oi, r)))
                .expect("precondition: P");
            let feats = super::project_routine_features_ir_with(
                &f,
                oi,
                r,
                "id",
                SRC,
                "u",
                None,
                &bindings,
                super::SiteIdBase::default(),
            )
            .0;
            let mut kinds = Vec::new();
            fn walk(n: &crate::program::body::features::PCFNNode, out: &mut Vec<String>) {
                let tag = match (&n.operation_id, &n.callsite_id) {
                    (Some(_), _) => format!("{}(op)", n.kind),
                    (_, Some(_)) => format!("{}(cs)", n.kind),
                    _ => n.kind.clone(),
                };
                out.push(tag);
                for c in [&n.children, &n.else_children, &n.condition_leaves]
                    .into_iter()
                    .flatten()
                    .flatten()
                {
                    walk(c, out);
                }
            }
            walk(feats.statement_tree.as_ref().expect("a tree"), &mut kinds);
            (feats.record_operations.len(), feats.call_sites.len(), kinds)
        };
        let (ops, calls, kinds) = tree(true);
        assert_eq!(
            (ops, calls),
            (0, 1),
            "only the procedure: a call site, no operation"
        );
        assert!(kinds.contains(&"call(cs)".to_string()), "{kinds:?}");
        let (ops, calls, kinds) = tree(false);
        assert_eq!(
            (ops, calls),
            (1, 1),
            "both: the operation and the call site"
        );
        let at = kinds
            .iter()
            .position(|k| k == "if")
            .expect("an alternative node");
        assert_eq!(
            kinds[at + 1..at + 5],
            ["block", "op(op)", "block", "call(cs)"],
            "{kinds:?}"
        );
    }

    /// ENG-266: `routine`'s call sites' bindings, walked over `bindings`.
    fn platform_walk(
        src: &str,
        routine: &str,
        bindings: &crate::program::resolve::full::FileBindings,
    ) -> Vec<crate::program::body::features::PlatformBinding> {
        let f = al_syntax::parse(src);
        let (oi, r) = f
            .objects
            .iter()
            .enumerate()
            .find_map(|(oi, o)| {
                o.routines
                    .iter()
                    .find(|r| r.name == routine)
                    .map(|r| (oi, r))
            })
            .unwrap_or_else(|| panic!("precondition: {routine}"));
        let feats = super::project_routine_features_ir_with(
            &f,
            oi,
            r,
            "id",
            src,
            "u",
            None,
            bindings,
            super::SiteIdBase::default(),
        )
        .0;
        feats.call_sites.iter().map(|c| c.platform()).collect()
    }

    /// ENG-266 W0 (r3 P3-3, the `resolved == false` path): a walk with no resolution
    /// (`FileBindings::default()`, as the L2 walk and the tests use) reads every call as before
    /// ENG-266: r2b's `UseAll` calls thirteen listed names, every one taken by the base table,
    /// and no site is asked (`NotAsked`), nothing is undecided.
    ///
    /// Weaker than the design row: the body facts are not compared with a literal list of
    /// HEAD's facts, only the platform half of each site.
    ///
    /// Red: "treat default bindings as resolved" (`platform_binding` without the `resolved`
    /// check): every listed site reads `Undecided`.
    #[test]
    fn an_unresolved_walk_asks_no_binding() {
        const R2B: &str = r#"table 50000 "B T"
{
    fields { field(1; K; Integer) { } }
    procedure Message(a: Boolean; b: Boolean; c: Boolean) begin end;
    procedure Confirm(a: Boolean; b: Boolean; c: Boolean): Boolean begin end;
    procedure Error(a: Boolean; b: Boolean; c: Boolean) begin end;
    procedure StrMenu(a: Boolean; b: Boolean; c: Boolean): Integer begin end;
    procedure Hyperlink(a: Boolean; b: Boolean; c: Boolean) begin end;
    procedure GuiAllowed(a: Boolean; b: Boolean; c: Boolean): Boolean begin end;
    procedure LogMessage(a: Boolean; b: Boolean; c: Boolean) begin end;
    procedure StartSession(a: Boolean; b: Boolean; c: Boolean) begin end;
    procedure Clear(a: Boolean; b: Boolean; c: Boolean) begin end;
    procedure Evaluate(a: Boolean; b: Boolean; c: Boolean): Boolean begin end;
    procedure CopyArray(a: Boolean; b: Boolean; c: Boolean) begin end;
    procedure UploadIntoStream(a: Boolean; b: Boolean; c: Boolean): Boolean begin end;
    procedure FieldError(a: Boolean; b: Boolean; c: Boolean) begin end;
}
table 50001 "B Log" { fields { field(1; K; Integer) { } } }
tableextension 50002 "B TExt" extends "B T"
{
    procedure UseAll()
    var L: Record "B Log";
    begin
        L.Insert();
        Message(true, true, true);
        if Confirm(true, true, true) then;
        Error(true, true, true);
        if StrMenu(true, true, true) = 0 then;
        Hyperlink(true, true, true);
        if GuiAllowed(true, true, true) then Target();
        LogMessage(true, true, true);
        StartSession(true, true, true);
        Clear(true, true, true);
        if Evaluate(true, true, true) then;
        CopyArray(true, true, true);
        if UploadIntoStream(true, true, true) then;
        FieldError(true, true, true);
    end;
    procedure Target() begin end;
}
"#;
        use crate::program::body::features::PlatformBinding;
        let unresolved = crate::program::resolve::full::FileBindings::default();
        assert!(!unresolved.resolved, "precondition: no resolution");
        let sites = platform_walk(R2B, "UseAll", &unresolved);
        assert!(
            sites.len() >= 10,
            "precondition: the listed calls are call sites: {sites:?}"
        );
        assert!(
            sites.iter().all(|p| *p == PlatformBinding::NotAsked),
            "{sites:?}"
        );
    }

    /// ENG-266 T16 (r3 P2-1): a resolved file keeps its `FileBindings` entry even with no
    /// listed call (`is_empty` is false for a resolved entry), and a listed site of a resolved
    /// file with no verdict reads `Undecided`; with the entry dropped
    /// (default bindings, as HEAD's `is_empty` rule did) the same site would read as no
    /// resolution. Hand-stated: the verdict is removed from the built program's entry.
    ///
    /// Red: "drop empty resolved entries again" (`is_empty` ignoring `resolved`): `d.al`'s
    /// entry is gone.
    #[test]
    fn a_resolved_file_without_a_verdict_reads_undecided() {
        const SRC: &str = "codeunit 50100 C\n{\n    procedure P()\n    begin\n        Message('x');\n    end;\n}\n";
        const PLAIN: &str = "codeunit 50101 D\n{\n    procedure R()\n    begin\n    end;\n\n    procedure S()\n    begin\n        R();\n    end;\n}\n";
        use crate::program::body::features::PlatformBinding;
        use crate::program::resolve::full::{FileBindings, PlatformVerdict};
        let dir = tempfile::tempdir().unwrap();
        crate::engine::l5::test_support::write_single_app(
            dir.path(),
            &[("src/c.al", SRC), ("src/d.al", PLAIN)],
        );
        let inputs = crate::program::inputs::WorkspaceInputs::read(dir.path(), &Default::default());
        let p = crate::program::resolved::ResolvedProgram::build(
            &inputs,
            crate::program::resolved::ProgramScope::CrossApp,
        )
        .expect("program");
        let entry = |path: &str| -> Option<FileBindings> {
            p.body()
                .parenless_calls
                .iter()
                .find(|((_, f), _)| f == path)
                .map(|(_, b)| b.clone())
        };
        let plain = entry("src/d.al").expect("a resolved file keeps its entry");
        assert!(
            plain.resolved && plain.bare.is_empty() && plain.member.is_empty(),
            "{plain:?}"
        );
        assert!(!plain.is_empty(), "a resolved entry is never empty");

        let mut b = entry("src/c.al").expect("precondition: c.al's entry");
        let f = al_syntax::parse(SRC);
        let call =
            f.ir.iter_stmts()
                .find_map(|s| match s.kind {
                    al_syntax::ir::StmtKind::Call(x) => Some(x),
                    _ => None,
                })
                .expect("precondition: the Message call");
        assert_eq!(
            b.bare.get(&call),
            Some(&PlatformVerdict::Platform),
            "precondition: the resolver's verdict, keyed by the walk's call: {b:?}"
        );
        assert_eq!(
            platform_walk(SRC, "P", &b),
            vec![PlatformBinding::Platform],
            "precondition: with the verdict"
        );
        b.bare.remove(&call);
        assert!(b.resolved, "the entry stays resolved");
        assert_eq!(
            platform_walk(SRC, "P", &b),
            vec![PlatformBinding::Undecided]
        );
        assert_eq!(
            platform_walk(SRC, "P", &FileBindings::default()),
            vec![PlatformBinding::NotAsked],
            "an entry dropped reads as no resolution"
        );
    }

    /// ENG-382 (design §3.2): `routine`'s features walked with every call statement of the
    /// file hand-stated at `verdict` (bare and member alike), in a resolved entry.
    fn walk_at_verdict(
        src: &str,
        routine: &str,
        verdict: crate::program::resolve::full::PlatformVerdict,
    ) -> crate::program::body::features::PFeatures {
        let f = al_syntax::parse(src);
        let mut b = crate::program::resolve::full::FileBindings {
            resolved: true,
            ..Default::default()
        };
        for s in f.ir.iter_stmts() {
            if let al_syntax::ir::StmtKind::Call(x) = s.kind {
                b.bare.insert(x, verdict);
                b.member.insert(x, verdict);
            }
        }
        let (oi, r) = f
            .objects
            .iter()
            .enumerate()
            .find_map(|(oi, o)| {
                o.routines
                    .iter()
                    .find(|r| r.name == routine)
                    .map(|r| (oi, r))
            })
            .unwrap_or_else(|| panic!("precondition: {routine}"));
        super::project_routine_features_ir_with(
            &f,
            oi,
            r,
            "id",
            src,
            "u",
            None,
            &b,
            super::SiteIdBase::default(),
        )
        .0
    }

    /// ENG-382 (design §3.2): an undecided `Commit`, `Error` and keyword `Codeunit.Run` are
    /// ordinary call sites: no commit or error operation (no op index), no `ObjectRun`
    /// shape, no unreachable code after them (the `Error` keeps ENG-80's may-raise reading,
    /// `Unproven::Binding`); an undecided `CurrReport.Quit` ends nothing. The same source at `Platform` gives the platform's
    /// facts, so each row is stated against its decided form.
    #[test]
    fn undecided_sites_are_ordinary_calls_in_the_walk() {
        const SRC: &str = r#"codeunit 50100 X
{
    trigger OnRun()
    begin
    end;
}
codeunit 50101 C
{
    procedure P()
    begin
        Commit();
        Codeunit.Run(Codeunit::X);
        Error('x');
        Message('after');
    end;
}
report 50102 R
{
    trigger OnPreReport()
    begin
        CurrReport.Quit();
        Message('after');
    end;
}
"#;
        use crate::program::body::features::PCallee;
        use crate::program::resolve::full::PlatformVerdict;
        let ops = |f: &crate::program::body::features::PFeatures| -> Vec<String> {
            f.operation_sites.iter().map(|o| o.kind.clone()).collect()
        };
        let object_runs = |f: &crate::program::body::features::PFeatures| {
            f.call_sites
                .iter()
                .filter(|c| matches!(c.callee, PCallee::ObjectRun { .. }))
                .count()
        };

        let p = walk_at_verdict(SRC, "P", PlatformVerdict::Platform);
        assert_eq!(ops(&p), ["commit", "error-call"], "precondition: platform");
        assert_eq!(object_runs(&p), 1, "precondition: platform run");
        assert_eq!(
            p.unreachable_statements.len(),
            1,
            "precondition: the platform's Error ends the block: {:?}",
            p.unreachable_statements
        );

        let u = walk_at_verdict(SRC, "P", PlatformVerdict::Undecided);
        assert_eq!(
            ops(&u),
            Vec::<String>::new(),
            "undecided: no commit, no error op"
        );
        assert_eq!(object_runs(&u), 0, "undecided: no ObjectRun shape");
        let callees: Vec<String> = u
            .call_sites
            .iter()
            .map(|c| match &c.callee {
                PCallee::Bare { name } => name.to_lowercase(),
                PCallee::Member { receiver, method } => {
                    format!("{receiver}.{method}").to_lowercase()
                }
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(
            callees,
            ["commit", "codeunit.run", "error", "message"],
            "undecided: every one an ordinary call site"
        );
        assert!(
            u.unreachable_statements.is_empty(),
            "{:?}",
            u.unreachable_statements
        );

        let rp = walk_at_verdict(SRC, "OnPreReport", PlatformVerdict::Platform);
        assert_eq!(
            rp.unreachable_statements.len(),
            1,
            "precondition: the platform's Quit ends the block"
        );
        let ru = walk_at_verdict(SRC, "OnPreReport", PlatformVerdict::Undecided);
        assert!(
            ru.unreachable_statements.is_empty(),
            "undecided Quit may return: {:?}",
            ru.unreachable_statements
        );
    }

    /// ENG-1078: how many loops each call runs in. BC evaluates the bounds of a `for` and the list
    /// of a `foreach` once, before the first pass (measured on BC 28.4: 1 time for 5 passes; a
    /// `while` condition 6, an `until` 5), so they are in no loop of their own, but an inner
    /// header still runs on each pass of the loop around it.
    #[test]
    fn a_for_or_foreach_header_is_outside_its_own_loop() {
        const SRC: &str = r#"
codeunit 50005 C
{
    procedure Caller()
    var
        I: Integer;
        J: Integer;
        T: Text;
    begin
        for I := N('from') to N('to') do begin
            N('body');
            for J := N('inner from') to N('inner to') do
                N('inner body');
            foreach T in L('inner list') do
                N('inner foreach body');
        end;
        for I := N('down from') downto N('down to') do
            N('down body');
        foreach T in L('list') do
            N('foreach body');
        while N('while') < 3 do
            N('while body');
        repeat
            N('repeat body');
        until N('until') = 3;
    end;

    local procedure N(What: Text): Integer
    begin
    end;

    local procedure L(What: Text): List of [Text]
    begin
    end;
}
"#;
        let (features, _, _) =
            ir_features_for_named_routine(SRC, "Caller", "g", "u").expect("routine");
        let got: std::collections::BTreeMap<&str, usize> = features
            .call_sites
            .iter()
            .map(|c| (c.argument_texts[0].as_str(), c.loop_stack.len()))
            .collect();
        let want = [
            ("'from'", 0),
            ("'to'", 0),
            ("'body'", 1),
            ("'inner from'", 1),
            ("'inner to'", 1),
            ("'inner body'", 2),
            ("'inner list'", 1),
            ("'inner foreach body'", 2),
            ("'down from'", 0),
            ("'down to'", 0),
            ("'down body'", 1),
            ("'list'", 0),
            ("'foreach body'", 1),
            ("'while'", 1),
            ("'while body'", 1),
            ("'repeat body'", 1),
            ("'until'", 1),
        ];
        assert_eq!(got, want.into_iter().collect());
    }

    /// Which condition shapes `condition_references` records (#24, and the
    /// detector-substrate note in CLAUDE.md that cites this test). Parentheses are
    /// looked through; a QUOTED name -- bare or as a member -- is never recorded.
    #[test]
    fn condition_references_shapes() {
        const SRC: &str = r#"
codeunit 50002 C
{
    procedure Caller()
    var
        Rec: Record Customer;
        Plain: Boolean;
        Paren: Boolean;
        "Quoted Var": Boolean;
    begin
        if Plain then;
        if (Paren) then;
        if Rec.Name <> '' then;
        if "Quoted Var" then;
        case Rec."E-Mail" of
            '':
                ;
        end;
    end;
}
"#;
        let (features, _, _) =
            ir_features_for_named_routine(SRC, "Caller", "g", "u").expect("routine");
        let got: Vec<(&str, &str)> = features
            .condition_references
            .iter()
            .map(|r| (r.identifier.as_str(), r.condition_kind.as_str()))
            .collect();
        assert_eq!(got, [("plain", "if"), ("paren", "if"), ("name", "if")]);
    }

    /// ENG-162: every spelling of a whole variable is a copy: parentheses on the right
    /// (`A := (R)`, `A := ((R))`), `this.` on either side (`this.G := R`, `A := this.G`,
    /// `this."My G" := R`). A member of anything else, a call or an indexed target is no copy,
    /// and `this.G := …` is no member assignment.
    ///
    /// Discrimination (2026-11-21): `plain_variable` not looking through parentheses fails the
    /// `(r)` rows; not reading `this.X` as `X` fails the `this.` rows; restored, passes.
    #[test]
    fn alias_spellings_are_copies() {
        const SRC: &str = r#"
codeunit 50003 C
{
    var
        G: RecordRef;
        "My G": RecordRef;
        GSlot: array[2] of RecordRef;

    procedure Caller()
    var
        R: RecordRef;
        A: RecordRef;
        Rec: Record Customer;
        Slot: array[2] of RecordRef;
    begin
        A := (R);
        A := ((R));
        this.G := R;
        A := this.G;
        this."My G" := R;
        A := Rec.Name;
        A := R.Duplicate();
        Slot[1] := R;
        this.GSlot[1] := R;
        Rec.Name := 'x';
    end;
}
"#;
        let (features, _, _) =
            ir_features_for_named_routine(SRC, "Caller", "g", "u").expect("routine");
        let got: Vec<(&str, Option<&str>, bool)> = features
            .var_assignments
            .iter()
            .map(|a| {
                (
                    a.lhs_name.as_str(),
                    a.rhs_identifier.as_deref(),
                    a.lhs_is_member,
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("a", Some("r"), false),
                ("a", Some("r"), false),
                ("g", Some("r"), false),
                ("a", Some("g"), false),
                ("my g", Some("r"), false),
                ("a", None, false),
                ("a", None, false),
                ("slot", None, false),
                // Fable on ENG-162: an element of `this.GSlot` is recorded (it was not).
                ("gslot", None, false),
                // A member target stays a member assignment.
                ("name", None, true),
            ]
        );
        // sol on ENG-162: a local `G` shadows the global, so `this.G` names the global, which
        // the bare `g` does not, and the bare `G` stays the local. A local literally named
        // `"this.G"` is an ordinary name (sol, round 2 on ENG-162).
        const SHADOWED: &str = r#"
codeunit 50004 C
{
    var
        G: RecordRef;

    procedure Shadowed()
    var
        G: RecordRef;
        R: RecordRef;
        A: RecordRef;
        "this.G": RecordRef;
    begin
        this.G := R;
        A := this.G;
        G := R;
        "this.G" := R;
    end;
}
"#;
        let (features, _, _) =
            ir_features_for_named_routine(SHADOWED, "Shadowed", "g", "u").expect("routine");
        // ENG-176: no folded name can say the hidden global, so its sides carry none (a member
        // assignment, no copy); readers resolve `lhs_text` / `rhs_text` by scope.
        let got: Vec<(&str, Option<&str>, bool)> = features
            .var_assignments
            .iter()
            .map(|a| {
                (
                    a.lhs_name.as_str(),
                    a.rhs_identifier.as_deref(),
                    a.lhs_is_member,
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("g", None, true),
                ("a", None, false),
                ("g", Some("r"), false),
                ("this.g", Some("r"), false),
            ]
        );
        // ENG-176: each side as written, for the scoping resolver.
        let texts: Vec<(&str, Option<&str>)> = features
            .var_assignments
            .iter()
            .map(|a| (a.lhs_text.as_str(), a.rhs_text.as_deref()))
            .collect();
        assert_eq!(
            texts,
            [
                ("this.G", Some("R")),
                ("A", Some("this.G")),
                ("G", Some("R")),
                ("\"this.G\"", Some("R")),
            ]
        );
    }

    /// MCP output wave 3a (Q4): an operation's receiver is a RecordRef exactly
    /// when the name resolves, lexically, to a variable declared `RecordRef`: a
    /// `RecordRef` parameter or local, a `RecordRef` global no local shadows;
    /// never a `Record`, never a local `Record` shadowing a `RecordRef` global,
    /// never the implicit `Rec`.
    #[test]
    fn a_record_ref_receiver_is_marked_per_operation() {
        const SRC: &str = r#"
table 50005 T
{
    fields { field(1; F; Integer) { } }
    var
        GlobalRef: RecordRef;
        Shadowed: RecordRef;

    procedure Caller(ParamRef: RecordRef)
    var
        LocalRef: RecordRef;
        Shadowed: Record Customer;
        Cust: Record Customer;
    begin
        ParamRef.FindSet();
        LocalRef.Next();
        GlobalRef.Modify();
        Shadowed.FindFirst();
        Cust.Get();
        Modify();
    end;
}
"#;
        let (features, _, _) =
            ir_features_for_named_routine(SRC, "Caller", "g", "u").expect("routine");
        let got: Vec<(&str, bool)> = features
            .record_operations
            .iter()
            .map(|o| (o.record_variable_name.as_str(), o.receiver_is_record_ref))
            .collect();
        assert_eq!(
            got,
            [
                ("ParamRef", true),
                ("LocalRef", true),
                ("GlobalRef", true),
                ("Shadowed", false),
                ("Cust", false),
                ("Rec", false),
            ]
        );
    }

    /// #96: `Insert`'s RunTrigger literal is captured, like Modify/Delete's (the
    /// typed `implicit-trigger` edge's `fires` reads it).
    #[test]
    fn insert_run_trigger_literal_is_captured() {
        const SRC: &str = r#"
codeunit 50004 I
{
    procedure Caller(B: Boolean)
    var
        R: Record Customer;
    begin
        R.Insert(true);
        R.Insert(false);
        R.Insert(B);
        R.Insert();
    end;
}
"#;
        let (features, _, _) =
            ir_features_for_named_routine(SRC, "Caller", "g", "u").expect("routine");
        let got: Vec<(&str, Option<bool>)> = features
            .record_operations
            .iter()
            .map(|op| (op.op.as_str(), op.run_trigger))
            .collect();
        assert_eq!(
            got,
            [
                ("Insert", Some(true)),
                ("Insert", Some(false)),
                ("Insert", None),
                ("Insert", None),
            ]
        );
    }

    /// #96 D3.1: the implicit `Rec` of a table and a table-extension TRIGGER is
    /// parameter-dependent on the receiver index (the firing op binds it), as a
    /// table procedure's is. A page trigger's `Rec` stays `Known(false)`.
    #[test]
    fn table_trigger_rec_is_receiver_dependent() {
        use crate::program::body::features::RECEIVER_PARAM_INDEX;
        const SRC: &str = r#"
table 50005 T
{
    fields
    {
        field(1; Amount; Decimal)
        {
            trigger OnValidate()
            begin
            end;
        }
    }
    trigger OnInsert()
    begin
    end;
    procedure P()
    begin
    end;
}
tableextension 50006 TX extends T
{
    trigger OnModify()
    begin
    end;
}
page 50007 Pg
{
    SourceTable = T;
    trigger OnOpenPage()
    begin
    end;
}
"#;
        let file = al_syntax::parse(SRC);
        let mut got: Vec<(String, String, Option<u32>)> = Vec::new();
        for (oi, o) in file.objects.iter().enumerate() {
            for r in &o.routines {
                let rec = super::ir_record_variables(
                    &file,
                    oi,
                    r,
                    "rid",
                    Some("T"),
                    &crate::program::resolve::full::FileBindings::default(),
                )
                .into_iter()
                .find(|v| v.name == "Rec")
                .expect("implicit Rec");
                got.push((
                    r.name.clone(),
                    rec.temp_state.kind.to_string(),
                    rec.temp_state.parameter_index,
                ));
            }
        }
        let pd = || {
            (
                "parameter-dependent".to_string(),
                Some(RECEIVER_PARAM_INDEX),
            )
        };
        let want: Vec<(String, String, Option<u32>)> = [
            ("OnValidate", pd()),
            ("OnInsert", pd()),
            ("P", pd()),
            ("OnModify", pd()),
            ("OnOpenPage", ("known".to_string(), None)),
        ]
        .into_iter()
        .map(|(n, (k, i))| (n.to_string(), k, i))
        .collect();
        assert_eq!(got, want);
    }

    /// ENG-666, with no resolution: a dataitem declared in two `#if` arms, `UseTemporary` in one
    /// of them only, is not known temporary, by its name in any routine and as its own trigger's
    /// `Rec`. Either arm first. Declared temporary in both, it is.
    ///
    /// Break: any declaration's `UseTemporary` deciding (`dataset_item_temp_state` reading
    /// `any`) reads `First` and `Second` as known temporary.
    #[test]
    fn a_dataitem_temporary_in_one_arm_only_is_not_known_temporary() {
        let report = |id: u32, name: &str, first: bool, second: bool| {
            let item = |temporary: bool| {
                let property = if temporary {
                    "            UseTemporary = true;\n"
                } else {
                    ""
                };
                format!(
                    "        dataitem(D; T)\n        {{\n{property}            trigger OnAfterGetRecord()\n            begin\n            end;\n        }}\n"
                )
            };
            format!(
                "report {id} {name}\n{{\n    dataset\n    {{\n#if X\n{}#else\n{}#endif\n    }}\n}}\n",
                item(first),
                item(second)
            )
        };
        // One declaration, the property itself in an arm.
        let inner = "report 50033 Inner\n{\n    dataset\n    {\n        dataitem(D; T)\n        {\n#if X\n            UseTemporary = true;\n#endif\n            trigger OnAfterGetRecord()\n            begin\n            end;\n        }\n    }\n}\n";
        let src = report(50030, "First", true, false)
            + &report(50031, "Second", false, true)
            + &report(50032, "Both", true, true)
            + inner;
        let file = al_syntax::parse(&src);
        let mut got: Vec<(String, String, Option<bool>)> = Vec::new();
        for (oi, o) in file.objects.iter().enumerate() {
            // One arm's trigger is enough: both read every declaration.
            for v in super::ir_record_variables(
                &file,
                oi,
                &o.routines[0],
                "rid",
                None,
                &crate::program::resolve::full::FileBindings::default(),
            ) {
                got.push((
                    format!("{}.{}", o.name, v.name),
                    v.temp_state.kind.to_string(),
                    v.temp_state.value,
                ));
            }
        }
        let row =
            |n: &str, kind: &str, value: Option<bool>| (n.to_string(), kind.to_string(), value);
        assert_eq!(
            got,
            vec![
                row("First.Rec", "unknown", None),
                row("First.D", "unknown", None),
                row("Second.Rec", "unknown", None),
                row("Second.D", "unknown", None),
                row("Both.Rec", "known", Some(true)),
                row("Both.D", "known", Some(true)),
                row("Inner.Rec", "unknown", None),
                row("Inner.D", "unknown", None),
            ]
        );
    }

    /// A named return value is a record variable only when no other declaration
    /// takes its name: a parameter or local of the same name (a compile error in
    /// AL) keeps the routine's rows name-unique, and a `Rec` return in an object
    /// with an implicit `Rec` leaves the implicit row alone (#299). An ordinary
    /// one is a row typed to its table, temporary when declared so.
    #[test]
    fn named_return_record_variable_rows() {
        const SRC: &str = r#"
codeunit 50010 C
{
    procedure Plain() Ret: Record B
    begin
    end;
    procedure Temp() Ret: Record B temporary
    begin
    end;
    procedure ClashParam(Ret: Record A) Ret: Record B
    begin
    end;
    procedure ClashLocal() Ret: Record B
    var
        Ret: Record A;
    begin
    end;
}
table 50011 T
{
    fields { field(1; K; Integer) { } }
    procedure RecReturn() Rec: Record B
    begin
    end;
}
"#;
        let file = al_syntax::parse(SRC);
        let mut got: Vec<(String, String, Option<String>, bool)> = Vec::new();
        for (oi, o) in file.objects.iter().enumerate() {
            for r in &o.routines {
                for v in super::ir_record_variables(
                    &file,
                    oi,
                    r,
                    "rid",
                    None,
                    &crate::program::resolve::full::FileBindings::default(),
                ) {
                    got.push((
                        r.name.clone(),
                        v.name,
                        v.table_name,
                        v.temp_state.value == Some(true),
                    ));
                }
            }
        }
        let row = |r: &str, n: &str, t: Option<&str>, temp: bool| {
            (r.to_string(), n.to_string(), t.map(str::to_string), temp)
        };
        assert_eq!(
            got,
            vec![
                row("Plain", "Ret", Some("B"), false),
                row("Temp", "Ret", Some("B"), true),
                row("ClashParam", "Ret", Some("A"), false),
                row("ClashLocal", "Ret", Some("A"), false),
                // ENG-246 (Fable r1 F4): a return value named `Rec` is the name's referent (alc 18.0.41: `Rec.X`
                // binds to it, bare names to the table's own record), so it keeps its row and the implicit record
                // takes the reserved name.
                row("RecReturn", "Rec", Some("B"), false),
                row("RecReturn", "Rec (implicit)", None, false),
            ]
        );
    }

    /// ENG-246: a shadowed implicit record keeps a row of its own under a reserved name (a table procedure with a
    /// local `Rec`), but a `TableNo` codeunit has its implicit `Rec` in `OnRun` only (alc 18.0.41): its other
    /// routines get no implicit row, shadowed or not.
    #[test]
    fn a_shadowed_implicit_rec_keeps_a_row_only_where_it_exists() {
        const SRC: &str = r#"
table 50020 T
{
    fields { field(1; K; Integer) { } }
    procedure Shadowed()
    var
        Rec: Record O;
    begin
    end;
}
codeunit 50021 C
{
    TableNo = T;
    trigger OnRun()
    begin
    end;
    procedure Shadowed()
    var
        Rec: Record O;
    begin
    end;
    procedure Plain()
    begin
    end;
}
"#;
        let file = al_syntax::parse(SRC);
        let mut got: Vec<(String, String, bool)> = Vec::new();
        for (oi, o) in file.objects.iter().enumerate() {
            for r in &o.routines {
                for v in super::ir_record_variables(
                    &file,
                    oi,
                    r,
                    "rid",
                    Some("T"),
                    &crate::program::resolve::full::FileBindings::default(),
                ) {
                    got.push((format!("{}.{}", o.name, r.name), v.name, v.is_implicit));
                }
            }
        }
        let row = |r: &str, n: &str, implicit: bool| (r.to_string(), n.to_string(), implicit);
        assert_eq!(
            got,
            vec![
                row("T.Shadowed", "Rec", false),
                row("T.Shadowed", "Rec (implicit)", true),
                row("C.OnRun", "Rec", true),
                row("C.Shadowed", "Rec", false),
            ]
        );
    }
}

/// Engine limits B2: a statement-position `#if` group is a `case` of its
/// branches in the statement tree, never one sequence, and the control-context
/// walk reads it so.
#[cfg(test)]
mod preproc_group_tests {
    use crate::program::body::features::PCFNNode;
    use crate::program::body::l2_workspace::ir_features_for_named_routine;

    const SRC: &str = r#"
codeunit 50002 T
{
    procedure NoElse()
    var
        L: Record Customer;
    begin
#if not CLEAN99
        exit;
#endif
        L.Insert();
    end;

    procedure IfElse()
    var
        L: Record Customer;
    begin
#if CLEAN99
        L.Insert();
#else
        L.Modify();
#endif
        L.Delete();
    end;
}
"#;

    fn tree(name: &str) -> (PCFNNode, crate::program::body::features::PFeatures) {
        let (mut f, params, _) = ir_features_for_named_routine(SRC, name, "g", "u").expect(name);
        crate::program::body::control_context::apply_control_contexts(&mut f, &[], &params);
        (f.statement_tree.clone().expect("a body"), f)
    }

    /// `(kind, is_case_else)` of the top-level statements and of the group's arms.
    fn shape(t: &PCFNNode) -> (Vec<&str>, Vec<bool>) {
        let top: Vec<&PCFNNode> = t.children.iter().flatten().collect();
        let group = top.iter().find(|n| n.kind == "case").expect("a group");
        (
            top.iter().map(|n| n.kind.as_str()).collect(),
            group
                .children
                .iter()
                .flatten()
                .map(|b| {
                    assert_eq!(b.kind, "case-branch");
                    b.is_case_else()
                })
                .collect(),
        )
    }

    fn context(f: &crate::program::body::features::PFeatures, op: &str) -> Option<String> {
        let id = &f
            .record_operations
            .iter()
            .find(|o| o.op == op)
            .unwrap_or_else(|| panic!("no {op}"))
            .id;
        f.operation_sites
            .iter()
            .find(|s| &s.id == id)
            .unwrap_or_else(|| panic!("no site {id}"))
            .control_context
            .clone()
    }

    #[test]
    fn a_group_without_else_falls_through() {
        let (t, f) = tree("NoElse");
        // One arm and the implicit empty one: no arm is the case's else.
        assert_eq!(shape(&t), (vec!["case", "op"], vec![false]));
        // The write after the group is reachable (an arm may exit first).
        assert_eq!(context(&f, "Insert").as_deref(), Some("conditional"));
    }

    /// The temporary-record entry guard must be the routine's first statement in
    /// every build: one inside a leading `#if` arm is skipped by the build that
    /// skips the arm. The same guard outside the group is still read.
    #[test]
    fn a_guard_in_a_leading_arm_is_no_entry_guard() {
        let src = |guard: &str| {
            format!(
                "table 50003 T\n{{\n    fields {{ field(1; A; Integer) {{ }} }}\n    \
                 procedure P(var Rec: Record T)\n    begin\n{guard}        Rec.Insert();\n    \
                 end;\n}}\n"
            )
        };
        let guard = |src: &str| {
            let f = al_syntax::parse(src);
            let routine = &f.objects[0].routines[0];
            super::ir_entry_temp_guard(&f, src, 0, routine, &Default::default()).map(|g| g.receiver)
        };
        let plain = "        if not Rec.IsTemporary then\n            Error('temp only');\n";
        assert_eq!(guard(&src(plain)).as_deref(), Some("rec"), "precondition");
        let armed = format!("#if not CLEAN99\n{plain}#endif\n");
        assert_eq!(guard(&src(&armed)), None);
        // A leading group runs first in some build, so the guard after it is
        // not the first statement either.
        let after = format!("#if not CLEAN99\n        Message('x');\n#endif\n{plain}");
        assert_eq!(guard(&src(&after)), None);
    }

    /// ENG-1090: `exit` guards the rest of the body as `Error` does, when it does nothing else with the
    /// stored record. A table whose `OnInsert` exits still takes stored records.
    #[test]
    fn an_exit_guards_the_body_and_refuses_no_insert() {
        let read = |first: &str| {
            let src = format!(
                "table 50003 T\n{{\n    fields {{ field(1; A; Integer) {{ }} }}\n    trigger \
                 OnInsert()\n    begin\n        {first}\n        Rec.Modify();\n    end;\n}}\n"
            );
            let f = al_syntax::parse(&src);
            let routine = &f.objects[0].routines[0];
            (
                super::ir_entry_temp_guard(&f, &src, 0, routine, &Default::default()).is_some(),
                super::ir_table_expects_temporary(&f, &src, &f.objects[0]),
            )
        };
        let not_temporary = "if not Rec.IsTemporary() then";
        for branch in ["exit;", "exit(false);", "exit(0);", "begin exit; end;"] {
            let first = format!("{not_temporary} {branch}");
            assert_eq!(read(&first), (true, false), "{first}");
        }
        assert_eq!(
            read("if Rec.IsTemporary() = false then exit;"),
            (true, false)
        );
        let error = format!("{not_temporary} Error('refused');");
        assert_eq!(read(&error), (true, true), "the control");
        for branch in [
            "exit(Rec.Delete());",
            "exit(Foo);",
            "exit(Foo());",
            "exit else Message('x');",
            "begin Message('x'); exit; end;",
        ] {
            let first = format!("{not_temporary} {branch}");
            assert_eq!(read(&first), (false, false), "{first}");
        }
        for first in [
            "if Rec.IsTemporary() then exit;".to_string(),
            format!("Message('x'); {not_temporary} exit;"),
            // ENG-1160: an `#if` inside the condition; some build goes on with a stored record.
            "if (not Rec.IsTemporary()\n#if X\nand Foo\n#endif\n) then exit;".to_string(),
            "if\n#if X\nnot Rec.IsTemporary()\n#else\nFoo\n#endif\nthen Error('x');".to_string(),
        ] {
            assert_eq!(read(&first), (false, false), "{first}");
        }
    }

    /// ENG-78: which statement is marked, by the text its line starts with (`cli_temporary_guards` has
    /// what follows from it).
    #[test]
    fn an_if_inside_a_statement_is_marked_and_one_around_it_is_not() {
        const OR: &str = "\n#if X\nor B()\n#endif\n";
        let whole = |body: &str| format!("procedure P()\nbegin\n{body}\nend;\n");
        for (routine, want) in [
            (whole(&format!("A();\nif A(){OR}then A();")), Some("if A()")),
            (whole(&format!("A();\nif A(){OR}then;")), Some("if A()")),
            (whole(&format!("while A(){OR}do;")), Some("while A()")),
            (
                whole(&format!("A();\nV := A(){OR};\nif A(){OR}then;")),
                Some("V :="),
            ),
            (
                whole(&format!("case /* kind of */ A(){OR}of true: A(); end;")),
                Some("case"),
            ),
            (
                whole("case A() // don't\nof true: begin\n#if X\nB();\n#endif\nend; end;"),
                None,
            ),
            (
                whole(&format!("case true of (A(){OR}): A(); end;")),
                Some("case"),
            ),
            (
                whole("case N of 1,\n#if X\n2,\n#endif\n3: A(); end;"),
                Some("case"),
            ),
            (whole("case N of\n#if X\n2,\n#endif\n3: A(); end;"), None),
            (
                whole("case N of\n#if X\n2: A();\n#endif\n3: A(); end;"),
                None,
            ),
            (
                whole("case N of\n#if X\n2:\n#else\n3:\n#endif\nA(); end;"),
                None,
            ),
            (
                whole("case true of\n#if X\nB() or\n#endif\nA(): A(); end;"),
                Some("case"),
            ),
            (
                format!(
                    "procedure P()\n#if A\nbegin\nif (A(){OR}) then\n#else\nbegin\n#endif\nA();\nend;\n"
                ),
                Some("if (A()"),
            ),
            // Split from its branch, and with an arm of its own inside.
            (whole("#if X\nif A() then\n#endif\nB();"), None),
            (
                whole("#if X\nif A() then begin\n#else\nif B() then begin\n#endif\nA();\nend;"),
                None,
            ),
            // Only a line that starts with one is a directive.
            (
                whole(
                    "A('#element');\nA(1, // #if X\n2);\nif A() // #endif\nthen;\n#if X\nB();\n#endif",
                ),
                None,
            ),
            (
                whole(
                    "A(\n#pragma warning disable AA0001\nB()\n#region R\n);\n#if X\nB();\n#endif",
                ),
                None,
            ),
            // The bodies are split, and so is the condition before the `then`.
            (
                format!(
                    "procedure P()\n#if A\nbegin\nif A(){OR}then\n#else\nbegin\n#endif\nA();\nend;\n"
                ),
                Some("if A()"),
            ),
        ] {
            let src = format!("codeunit 50003 T\n{{\n{routine}}}\n");
            let f = al_syntax::parse(&src);
            let at = super::varying_statement(&f, &src, &f.objects[0].routines[0]);
            let line = at.map(|at| {
                let start = src[..at].rfind('\n').map_or(0, |i| i + 1);
                src[start..].lines().next().unwrap()
            });
            assert!(
                match (line, want) {
                    (Some(line), Some(want)) => line.starts_with(want),
                    (line, want) => line == want,
                },
                "{line:?}, want {want:?}:\n{src}"
            );
        }
    }

    #[test]
    fn a_group_with_else_is_exhaustive() {
        let (t, f) = tree("IfElse");
        // `#else` is the case's else: a build takes exactly one arm.
        assert_eq!(shape(&t), (vec!["case", "op"], vec![false, true]));
        assert_eq!(context(&f, "Insert").as_deref(), Some("conditional"));
        assert_eq!(context(&f, "Modify").as_deref(), Some("conditional"));
        assert_eq!(context(&f, "Delete").as_deref(), Some("top-level"));
    }
}
