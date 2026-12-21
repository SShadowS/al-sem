//! Loop row work (ENG-758): what each `repeat` loop of a routine does to every row, as d5
//! (loop-and-Modify could be ModifyAll) needs it to tell a same-value update from per-row work.
//!
//! d5's question is whether a loop over a record's set writes the SAME value to every row, so
//! one set-based `ModifyAll` per field could replace it. The statement tree cannot answer that:
//! its value flow drops member targets, member reads and text literals. So the loop body is
//! read here, from the IR, at model assembly, for every routine with a body.
//!
//! Each `repeat` loop gets a [`LoopRowWork`]: how it was entered (the `FindSet` that starts the
//! set), and its body as [`RowWork::Supported`] when the body has the one shape d5 can judge,
//! or [`RowWork::Unsupported`] with the reason. The supported shape is
//!
//! ```text
//! repeat
//!     [if <guard> then begin]          one `if`, no `else`, enclosing every other statement
//!         <assignment or call>...      straight-line statements, in order
//!     [end;]
//!     [Done := R.Next() = 0;]          the `until Done` advance, if any
//! until <advance>;
//! ```
//!
//! This module records what the statements are; it judges nothing. Whether a value is the same
//! for every row needs the routine's scope (which names are locals, parameters, fields), and that
//! is d5's to decide with the model's rows. Names are folded, quotes removed.

use al_syntax::IdentifierFoldExt;
use al_syntax::ir::{
    AlFile, BinaryOp, BlockId, BlockItem, ExprId, ExprKind, Literal, Origin, RoutineDecl, StmtId,
    StmtKind, UnaryOp,
};

use super::features::PAnchor;

/// A value as d5 reads it: what it is built from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// A literal (text, number, date, ...) or a qualified enum/option value `X::Y`, whatever
    /// `X` is (`R.Status::Open` is a constant, not a read of `R`). A literal keeps its source
    /// text (quotes included), for matching against a filter's value (ENG-821); an enum value
    /// or a constant built from others has none.
    Const(Option<String>),
    /// `true` / `false`.
    Bool(bool),
    /// A bare name: a variable, a parameter, a field of the implicit `Rec`, or a call written
    /// without parentheses (`Today`). The reader resolves it.
    Var(String),
    /// `Root.Member` with no parentheses, `Root` a bare name: a field (or a method called
    /// without parentheses).
    Field { root: String, field: String },
    /// `Name()`: a call of a bare name with no arguments. Not [`Value::Var`]: AL never reads a
    /// field this way (`UserId()` is the platform's even on a table with a field of that name).
    BareCall(String),
    /// `R.Next(..) = 0` (either order): the `until Done` advance's flag value.
    NextEqZero { receiver: Option<String> },
    /// Built from these operands (arithmetic, concatenation, a comparison, `not`, unary minus).
    Mixed(Vec<Value>),
    /// Anything else: a call with arguments or a receiver, an index, a chain, a ternary.
    Opaque,
}

/// What an assignment writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A bare name.
    Var(String),
    /// `Root.Field`, `Root` a bare name.
    Field { root: String, field: String },
    /// An index, a chain, anything else.
    Other,
}

/// A comparison operator of a guard leaf.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

/// One leaf of a guard (the guard is their AND).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuardLeaf {
    /// `lhs <op> rhs`.
    Cmp { lhs: Value, op: CmpOp, rhs: Value },
    /// A value tested on its own: `if R.Flag`, `if not R.Flag`.
    Truth { value: Value, negated: bool },
}

/// One straight-line statement of the body, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Assign {
        target: Target,
        value: Value,
        compound: bool,
    },
    /// A call statement `Receiver.Method(args)` or `Method(args)` (receiver `None`), the
    /// receiver a bare name. Its arguments as values.
    Call {
        receiver: Option<String>,
        method: String,
        args: Vec<Value>,
    },
}

/// A loop body d5 can judge (module doc).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoopBody {
    /// The leaves of the one enclosing `if` (no `else`), ANDed; `None` without one.
    pub guard: Option<Vec<GuardLeaf>>,
    /// Every other statement, in order (inside the guard when there is one); a trailing
    /// `until Done` advance assignment included.
    pub steps: Vec<Step>,
}

/// A loop's body, judged or not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowWork {
    Supported(LoopBody),
    /// The body has a shape d5 does not model; the reason, for d5's skip count.
    Unsupported(&'static str),
}

/// Platform functions that give the same value on every row of a loop: the session's user and
/// company, and the two dates (`Today` moves only if the date changes while the loop runs;
/// `WorkDate` only by `WorkDate(D)`, a call with an argument). Not `CurrentDateTime` or `Time`.
/// A declaration of the name takes it in AL (alc 18.0.41): a variable, a field of the implicit
/// `Rec` (except for `Name()`), a procedure.
pub const SESSION_VALUES: &[&str] = &["today", "workdate", "userid", "companyname"];

/// How the loop's set was started: `if R.FindSet() then <.. repeat ..>` (the loop in the `then`
/// block), or `if not R.FindSet() then exit; .. repeat`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The record the find runs on (`None`: the implicit `Rec`).
    pub receiver: Option<String>,
    /// The find method, folded (`findset`, `findfirst`, `find`, `findlast`).
    pub method: String,
    /// Its first argument when it is a text literal, quotes removed (`-` for `Find('-')`).
    pub first_arg: Option<String>,
    /// The find's own start (line, column): the reader looks up what the call binds to there
    /// (a table may declare a procedure `FindSet`).
    pub at: (u32, u32),
    /// Where the statements between the find and the loop start (line, column, in the model's
    /// anchor coordinates): the `then` block's start, or the end of the `if not .. exit`.
    pub from: (u32, u32),
}

/// One `repeat` loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoopRowWork {
    /// The loop statement's start, as `PLoop::source_anchor` gives it.
    pub at: (u32, u32),
    /// `None` when the loop has no recognised find before it.
    pub entry: Option<Entry>,
    pub work: RowWork,
    /// The variable of a `Done := R.Next() = 0` in the body is named outside the loop too,
    /// other than as the target of a plain assignment: its value there may depend on the loop.
    pub flag_read_outside: bool,
}

/// A routine's `repeat` loops, in walk order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoopRowWorks {
    pub loops: Vec<LoopRowWork>,
    /// The routine's named return value, folded (`procedure X() Status: Integer`), when it has
    /// a `repeat`: it takes the bare name, and `ModelRoutine::variables` does not hold it.
    pub return_name: Option<String>,
}

impl LoopRowWorks {
    /// The loop starting at `anchor`'s start (a `PLoop::source_anchor`), if it is a `repeat`.
    #[must_use]
    pub fn at(&self, anchor: &PAnchor) -> Option<&LoopRowWork> {
        let key = (anchor.start_line, anchor.start_column);
        self.loops.iter().find(|l| l.at == key)
    }
}

/// Build the loop row work of `routine` (module doc).
pub fn build_loop_row_work(
    file: &AlFile,
    routine: &RoutineDecl,
    anchor: &dyn Fn(&Origin) -> PAnchor,
) -> LoopRowWorks {
    let Some(body) = routine.body else {
        return LoopRowWorks::default();
    };
    let mut w = Walker {
        file,
        body,
        anchor,
        loops: Vec::new(),
    };
    w.block(body, None);
    w.loops.shrink_to_fit();
    let return_name = match routine.return_name() {
        Some(n) if !w.loops.is_empty() => Some(unquote(n)),
        _ => None,
    };
    LoopRowWorks {
        loops: w.loops,
        return_name,
    }
}

struct Walker<'a> {
    file: &'a AlFile,
    /// The routine's body.
    body: BlockId,
    anchor: &'a dyn Fn(&Origin) -> PAnchor,
    loops: Vec<LoopRowWork>,
}

/// The statements of a block, `#if` arms marked (`None`).
fn items(file: &AlFile, b: BlockId) -> Vec<Option<StmtId>> {
    file.ir
        .block(b)
        .items
        .iter()
        .map(|it| match it {
            BlockItem::Stmt(s) => Some(*s),
            BlockItem::Preproc(_) => None,
        })
        .collect()
}

impl Walker<'_> {
    fn start(&self, o: &Origin) -> (u32, u32) {
        let a = (self.anchor)(o);
        (a.start_line, a.start_column)
    }

    fn end(&self, o: &Origin) -> (u32, u32) {
        let a = (self.anchor)(o);
        (a.end_line, a.end_column)
    }

    /// Walk block `b`; `entry` is the find of an `if R.FindSet() then` whose `then` block `b` is.
    fn block(&mut self, b: BlockId, entry: Option<Entry>) {
        // `if not R.FindSet() then exit;` before a statement starts that statement's set.
        // A find stays pending across the statements between it and the loop (d5 judges them
        // from the model's rows, `Entry::from` onwards) until a loop or a plain block takes it.
        let mut pending: Option<Entry> = entry;
        let file = self.file;
        for it in &file.ir.block(b).items {
            let s = match it {
                BlockItem::Stmt(s) => *s,
                BlockItem::Preproc(g) => {
                    // An `#if` arm: its blocks are walked for their own loops, with no entry.
                    pending = None;
                    for br in &g.branches {
                        self.block(*br, None);
                    }
                    continue;
                }
            };
            let next = self.not_find_exit(s);
            let takes = matches!(
                file.ir.stmt(s).kind,
                StmtKind::Repeat { .. } | StmtKind::Block(_)
            );
            self.stmt(s, if takes { pending.take() } else { None });
            if next.is_some() {
                pending = next;
            }
        }
    }

    /// `if not R.FindSet() then exit;` (the `then` only an `exit`): its find, starting at the
    /// statement's end.
    fn not_find_exit(&self, s: StmtId) -> Option<Entry> {
        let st = self.file.ir.stmt(s);
        let StmtKind::If {
            cond,
            then_block,
            else_block: None,
        } = &st.kind
        else {
            return None;
        };
        if !self.is_exit_block(*then_block) {
            return None;
        }
        let ExprKind::Unary {
            op: UnaryOp::Not,
            operand,
        } = &self.file.ir.expr(self.unparen(*cond)).kind
        else {
            return None;
        };
        let mut e = self.find_call(*operand)?;
        e.from = self.end(&st.origin);
        Some(e)
    }

    /// Whether block `b` is a lone `exit` or `exit(value)` (the `then exit;` of a guard is
    /// lowered as a block holding the statement): it runs only when the find found no row.
    fn is_exit_block(&self, b: BlockId) -> bool {
        matches!(items(self.file, b).as_slice(),
            [Some(t)] if matches!(self.file.ir.stmt(*t).kind, StmtKind::Exit(_)))
    }

    /// Whether the routine names `name` outside the loop at `lp`, other than as the target of a
    /// plain assignment (`Done := false;`). Asked only for a `Done` flag, so the file's
    /// expressions are scanned only then.
    fn read_outside(&self, name: &str, lp: &Origin) -> bool {
        let ir = &self.file.ir;
        let routine = ir.block(self.body).origin.byte();
        let lp = lp.byte();
        let outside = |at: usize| routine.contains(&at) && !lp.contains(&at);
        let targets: Vec<usize> = ir
            .iter_stmts()
            .filter_map(|s| match &s.kind {
                StmtKind::Assignment {
                    target,
                    compound: false,
                    ..
                } => Some(ir.expr(*target).origin.byte().start),
                _ => None,
            })
            .filter(|at| outside(*at))
            .collect();
        ir.iter_exprs().any(|e| {
            let at = e.origin.byte().start;
            outside(at)
                && matches!(&e.kind, ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n)
                    if unquote(n) == name)
                && !targets.contains(&at)
        })
    }

    fn stmt(&mut self, s: StmtId, entry: Option<Entry>) {
        let st = self.file.ir.stmt(s);
        match &st.kind {
            StmtKind::If {
                cond,
                then_block,
                else_block,
            } => {
                let (cond, then_block, else_block) = (*cond, *then_block, *else_block);
                let then_entry = self.find_call(cond).map(|mut e| {
                    e.from = self.start(&self.file.ir.block(then_block).origin);
                    e
                });
                self.block(then_block, then_entry);
                if let Some(e) = else_block {
                    self.block(e, None);
                }
            }
            StmtKind::Case {
                branches,
                else_block,
                ..
            } => {
                let bodies: Vec<BlockId> = branches.iter().map(|b| b.body).collect();
                let else_block = *else_block;
                for b in bodies {
                    self.block(b, None);
                }
                if let Some(e) = else_block {
                    self.block(e, None);
                }
            }
            StmtKind::Repeat { body, .. } => {
                let body = *body;
                let at = self.start(&st.origin);
                let work = self.row_work(body);
                let flag_read_outside = match &work {
                    RowWork::Supported(b) => b.steps.iter().any(|step| {
                        matches!(step, Step::Assign {
                                target: Target::Var(flag),
                                value: Value::NextEqZero { .. },
                                ..
                            } if self.read_outside(flag, &st.origin))
                    }),
                    RowWork::Unsupported(_) => false,
                };
                self.loops.push(LoopRowWork {
                    at,
                    entry,
                    work,
                    flag_read_outside,
                });
                self.block(body, None);
            }
            StmtKind::While { body, .. }
            | StmtKind::For { body, .. }
            | StmtKind::Foreach { body, .. }
            | StmtKind::With { body, .. } => {
                let body = *body;
                self.block(body, None);
            }
            StmtKind::Try {
                body, catch_block, ..
            } => {
                let (body, catch_block) = (*body, *catch_block);
                self.block(body, None);
                if let Some(c) = catch_block {
                    self.block(c, None);
                }
            }
            StmtKind::AssertError(b) => {
                let b = *b;
                self.block(b, None);
            }
            // A plain `begin..end` keeps the pending find: its loop is still the find's.
            StmtKind::Block(b) => {
                let b = *b;
                self.block(b, entry);
            }
            StmtKind::Assignment { .. }
            | StmtKind::Call(_)
            | StmtKind::Exit(_)
            | StmtKind::Break
            | StmtKind::Continue
            | StmtKind::Unknown => {}
        }
    }

    /// `R.FindSet(..)` / `R.FindFirst()` / `R.Find(..)` / `R.FindLast()`, or the same on the
    /// implicit `Rec` with no receiver, parentheses optional; `from` is filled by the caller.
    fn find_call(&self, e: ExprId) -> Option<Entry> {
        let e = self.unparen(e);
        let x = self.file.ir.expr(e);
        let (function, args): (ExprId, &[ExprId]) = match &x.kind {
            ExprKind::Call { function, args } => (*function, args),
            _ => (e, &[]),
        };
        let at = self.start(&x.origin);
        let (receiver, method) = self.callee(function)?;
        if !matches!(
            method.as_str(),
            "findset" | "findfirst" | "find" | "findlast"
        ) {
            return None;
        }
        let first_arg =
            args.first()
                .and_then(|a| match &self.file.ir.expr(self.unparen(*a)).kind {
                    ExprKind::Literal(Literal::Text(t)) => {
                        Some(t.trim().trim_matches('\'').to_string())
                    }
                    _ => None,
                });
        Some(Entry {
            receiver,
            method,
            first_arg,
            at,
            from: (0, 0),
        })
    }

    /// A call's callee as (receiver bare name, method folded): `R.M` or `M`.
    fn callee(&self, f: ExprId) -> Option<(Option<String>, String)> {
        match &self.file.ir.expr(self.unparen(f)).kind {
            ExprKind::Member { object, member, .. } => {
                Some((Some(self.bare_name(*object)?), unquote(member)))
            }
            ExprKind::Identifier(_) | ExprKind::QuotedIdentifier(_) => {
                Some((None, self.bare_name(f)?))
            }
            _ => None,
        }
    }

    fn unparen(&self, mut e: ExprId) -> ExprId {
        while let ExprKind::Parenthesized(x) = &self.file.ir.expr(e).kind {
            e = *x;
        }
        e
    }

    /// A bare name, folded and unquoted (as `ir_walk`'s `bare_name`).
    fn bare_name(&self, e: ExprId) -> Option<String> {
        let x = self.file.ir.expr(self.unparen(e));
        match &x.kind {
            ExprKind::Identifier(n) if x.origin.kind_text() == "identifier" => {
                Some(n.fold_identifier())
            }
            ExprKind::QuotedIdentifier(n) => Some(unquote(n)),
            _ => None,
        }
    }

    /// The body of a `repeat` loop as [`RowWork`] (module doc).
    fn row_work(&self, body: BlockId) -> RowWork {
        let mut top = Vec::new();
        if let Err(why) = self.flatten(body, &mut top) {
            return RowWork::Unsupported(why);
        }
        // One `if` (no `else`) may enclose the work; only the advance assignment may follow it.
        let ifs: Vec<usize> = top
            .iter()
            .enumerate()
            .filter(|(_, s)| matches!(self.file.ir.stmt(**s).kind, StmtKind::If { .. }))
            .map(|(i, _)| i)
            .collect();
        let (guard, inner): (Option<Vec<GuardLeaf>>, Vec<StmtId>) = match ifs.as_slice() {
            [] => (None, top.clone()),
            [i] => {
                let StmtKind::If {
                    cond,
                    then_block,
                    else_block,
                } = &self.file.ir.stmt(top[*i]).kind
                else {
                    unreachable!("filtered to `if`")
                };
                if else_block.is_some() {
                    return RowWork::Unsupported("else");
                }
                // Everything but a trailing advance assignment must be inside the `if`.
                let outside: Vec<StmtId> = top
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| j != i)
                    .map(|(_, s)| *s)
                    .collect();
                let advance_only = outside.iter().all(|s| self.is_advance_assign(*s))
                    && top[..*i].iter().all(|s| !self.is_advance_assign(*s));
                if !advance_only {
                    return RowWork::Unsupported("guard does not enclose the work");
                }
                let mut leaves = Vec::new();
                if !self.guard_leaves(*cond, &mut leaves) {
                    return RowWork::Unsupported("guard");
                }
                let mut inner = Vec::new();
                if let Err(why) = self.flatten(*then_block, &mut inner) {
                    return RowWork::Unsupported(why);
                }
                inner.extend(outside);
                (Some(leaves), inner)
            }
            _ => return RowWork::Unsupported("more than one if"),
        };
        let mut steps = Vec::with_capacity(inner.len());
        for s in inner {
            match &self.file.ir.stmt(s).kind {
                StmtKind::Assignment {
                    target,
                    value,
                    compound,
                } => steps.push(Step::Assign {
                    target: self.target(*target),
                    value: self.value(*value),
                    compound: *compound,
                }),
                StmtKind::Call(e) => {
                    let ExprKind::Call { function, args } =
                        &self.file.ir.expr(self.unparen(*e)).kind
                    else {
                        return RowWork::Unsupported("call");
                    };
                    let Some((receiver, method)) = self.callee(*function) else {
                        return RowWork::Unsupported("call");
                    };
                    steps.push(Step::Call {
                        receiver,
                        method,
                        args: args.iter().map(|a| self.value(*a)).collect(),
                    });
                }
                // A nested `if` (the flatten keeps them for the guard check above).
                StmtKind::If { .. } => return RowWork::Unsupported("nested if"),
                _ => return RowWork::Unsupported("statement"),
            }
        }
        RowWork::Supported(LoopBody { guard, steps })
    }

    /// The statements of `b` with plain `begin..end` blocks opened; `Err` on any statement the
    /// shape does not allow.
    fn flatten(&self, b: BlockId, out: &mut Vec<StmtId>) -> Result<(), &'static str> {
        for it in items(self.file, b) {
            let Some(s) = it else {
                return Err("#if");
            };
            match &self.file.ir.stmt(s).kind {
                StmtKind::Block(inner) => self.flatten(*inner, out)?,
                StmtKind::Assignment { .. } | StmtKind::Call(_) | StmtKind::If { .. } => {
                    out.push(s);
                }
                StmtKind::Case { .. } => return Err("case"),
                StmtKind::While { .. }
                | StmtKind::Repeat { .. }
                | StmtKind::For { .. }
                | StmtKind::Foreach { .. } => return Err("nested loop"),
                StmtKind::Exit(_) | StmtKind::Break | StmtKind::Continue => {
                    return Err("exit");
                }
                StmtKind::With { .. } => return Err("with"),
                StmtKind::Try { .. } | StmtKind::AssertError(_) => return Err("try"),
                StmtKind::Unknown => return Err("statement"),
            }
        }
        Ok(())
    }

    /// `Done := R.Next(..) = 0`.
    fn is_advance_assign(&self, s: StmtId) -> bool {
        matches!(&self.file.ir.stmt(s).kind,
            StmtKind::Assignment { value, compound: false, .. }
                if matches!(self.value(*value), Value::NextEqZero { .. }))
    }

    /// The ANDed leaves of a guard condition into `out`; `false` for any other shape.
    fn guard_leaves(&self, cond: ExprId, out: &mut Vec<GuardLeaf>) -> bool {
        let e = self.unparen(cond);
        match &self.file.ir.expr(e).kind {
            ExprKind::Binary {
                op: BinaryOp::And,
                lhs,
                rhs,
            } => self.guard_leaves(*lhs, out) && self.guard_leaves(*rhs, out),
            ExprKind::Binary { op, lhs, rhs } => {
                let op = match op {
                    BinaryOp::Eq => CmpOp::Eq,
                    BinaryOp::Ne => CmpOp::Ne,
                    BinaryOp::Lt => CmpOp::Lt,
                    BinaryOp::Le => CmpOp::Le,
                    BinaryOp::Gt => CmpOp::Gt,
                    BinaryOp::Ge => CmpOp::Ge,
                    _ => return false,
                };
                out.push(GuardLeaf::Cmp {
                    lhs: self.value(*lhs),
                    op,
                    rhs: self.value(*rhs),
                });
                true
            }
            ExprKind::Unary {
                op: UnaryOp::Not,
                operand,
            } => {
                let v = self.value(*operand);
                if !matches!(v, Value::Var(_) | Value::Field { .. }) {
                    return false;
                }
                out.push(GuardLeaf::Truth {
                    value: v,
                    negated: true,
                });
                true
            }
            _ => {
                let v = self.value(e);
                if !matches!(v, Value::Var(_) | Value::Field { .. }) {
                    return false;
                }
                out.push(GuardLeaf::Truth {
                    value: v,
                    negated: false,
                });
                true
            }
        }
    }

    fn target(&self, t: ExprId) -> Target {
        let e = self.unparen(t);
        match &self.file.ir.expr(e).kind {
            ExprKind::Identifier(_) | ExprKind::QuotedIdentifier(_) => {
                self.bare_name(e).map_or(Target::Other, Target::Var)
            }
            ExprKind::Member { object, member, .. } => match self.bare_name(*object) {
                Some(root) => Target::Field {
                    root,
                    field: unquote(member),
                },
                None => Target::Other,
            },
            _ => Target::Other,
        }
    }

    /// A number written out (`4`, `-0.5`) that is not 0.
    fn nonzero_number(&self, v: ExprId) -> bool {
        match &self.file.ir.expr(self.unparen(v)).kind {
            ExprKind::Literal(Literal::Int(n) | Literal::Decimal(n)) => {
                n.contains(|c: char| ('1'..='9').contains(&c))
            }
            ExprKind::Unary { operand, .. } => self.nonzero_number(*operand),
            _ => false,
        }
    }

    fn value(&self, v: ExprId) -> Value {
        let e = self.unparen(v);
        match &self.file.ir.expr(e).kind {
            ExprKind::Literal(Literal::Bool(b)) => Value::Bool(*b),
            ExprKind::Literal(
                Literal::Int(t)
                | Literal::Decimal(t)
                | Literal::Text(t)
                | Literal::Date(t)
                | Literal::DateTime(t)
                | Literal::Time(t)
                | Literal::Other(t),
            ) => Value::Const(Some(t.clone())),
            ExprKind::QualifiedEnum { .. } => Value::Const(None),
            ExprKind::Identifier(_) | ExprKind::QuotedIdentifier(_) => {
                self.bare_name(e).map_or(Value::Opaque, Value::Var)
            }
            ExprKind::Member { object, member, .. } => match self.bare_name(*object) {
                Some(root) => Value::Field {
                    root,
                    field: unquote(member),
                },
                None => Value::Opaque,
            },
            ExprKind::Call { function, args } if args.is_empty() => match self.callee(*function) {
                Some((None, name)) => Value::BareCall(name),
                _ => Value::Opaque,
            },
            ExprKind::Unary { operand, .. } => match self.value(*operand) {
                Value::Const(_) | Value::Bool(_) => Value::Const(None),
                inner => Value::Mixed(vec![inner]),
            },
            ExprKind::Binary { op, lhs, rhs } => {
                if matches!(op, BinaryOp::Eq)
                    && let Some(receiver) = self
                        .next_receiver(*lhs, *rhs)
                        .or_else(|| self.next_receiver(*rhs, *lhs))
                {
                    return Value::NextEqZero { receiver };
                }
                match op {
                    BinaryOp::In | BinaryOp::Other => Value::Opaque,
                    // A division fails on 0: in the loop only when a row reaches it, as an
                    // argument before any row is read. Only a number that is not 0 is the same.
                    BinaryOp::Div | BinaryOp::IntDiv | BinaryOp::Mod
                        if !self.nonzero_number(*rhs) =>
                    {
                        Value::Opaque
                    }
                    _ => Value::Mixed(vec![self.value(*lhs), self.value(*rhs)]),
                }
            }
            _ => Value::Opaque,
        }
    }

    /// `call` is `R.Next(..)` (or `Next(..)`) and `zero` the literal `0`: the receiver.
    fn next_receiver(&self, call: ExprId, zero: ExprId) -> Option<Option<String>> {
        let ExprKind::Literal(Literal::Int(z)) = &self.file.ir.expr(self.unparen(zero)).kind else {
            return None;
        };
        if z.trim() != "0" {
            return None;
        }
        let ExprKind::Call { function, .. } = &self.file.ir.expr(self.unparen(call)).kind else {
            return None;
        };
        let (receiver, method) = self.callee(*function)?;
        (method == "next").then_some(receiver)
    }
}

/// `"My Name"` → `my name`, `Name` → `name` (inner `""` collapsed).
fn unquote(n: &str) -> String {
    let t = n.trim();
    let inner = t
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(t);
    inner.replace("\"\"", "\"").fold_identifier()
}
