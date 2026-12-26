//! ENG-1100: the `Dictionary` calls an `if` with `ContainsKey` makes safe: `D.Add(K, V)` where the
//! key is known to be missing, `D.Get(K)` where it is known to be there. `call_raises` leaves
//! such a call unmarked.
//!
//! What the check found holds in the branch it leads into, and after an
//! `if … then exit;` (`break`, `continue`) in the rest of the block. It ends at the first thing
//! that is not known to leave the dictionary and the key alone. Allowed are reads of declared
//! variables, of an element or a field of one, and of a `Dictionary` or `List`, and writes to
//! other variables. In a loop that holds anything else it does not hold at all. AL runs both sides
//! of `and` and `or` (measured), so a check never covers another part of its own condition. In a
//! routine with an `#if` no check counts.
//!
//! `ContainsKey` raises for a key that does not fit the dictionary's key type, so the key must fit
//! it for certain. An `Add` whose value reads a `Variant` is never safe: it may hold another type.
//! Nothing else is asked of the value, as in no assignment: a `no` says that it does not count a
//! text that is too long (`l5::not_checked`).
//!
//! shortcut: a procedure called in between always ends it, also when the dictionary is a local
//! no other code can reach; follow who shares it when real code needs that.

use std::collections::HashSet;

use al_syntax::IdentifierFoldExt;
use al_syntax::ir::{
    AlFile, BinaryOp, BlockId, BlockItem, ExprId, ExprKind, Literal, RoutineDecl, StmtId, StmtKind,
    UnaryOp, VarDecl,
};
use al_syntax::lower::has_conditional_directive;

use super::ir_walk::lists_every_variable;
use crate::program::resolve::full::FileBindings;

/// Add to `out` the calls the statement at `items[at]` of `block` makes safe, when it is an `if`
/// that asks `ContainsKey`.
pub(super) fn note_checked(
    file: &AlFile,
    source: &str,
    routine: &RoutineDecl,
    globals: &[VarDecl],
    bindings: &FileBindings,
    (block, at): (BlockId, usize),
    out: &mut HashSet<ExprId>,
) {
    let ir = &file.ir;
    let BlockItem::Stmt(s) = ir.block(block).items[at] else {
        return;
    };
    let StmtKind::If {
        cond,
        then_block,
        else_block,
    } = &ir.stmt(s).kind
    else {
        return;
    };
    let mut found = Vec::new();
    for truth in [true, false] {
        asked(file, *cond, truth, &mut found);
    }
    // No resolution, or a variable no list names: nothing is known of the calls in between.
    if found.is_empty()
        || !bindings.resolved
        || !lists_every_variable(ir, routine)
        // The tree keeps one arm of an `#if` in an expression, or around the head of an `if`.
        || source
            .get(routine.origin.byte())
            .is_none_or(has_conditional_directive)
    {
        return;
    }
    let leaves = || {
        let last = ir.block(*then_block).items.last();
        matches!(last, Some(BlockItem::Stmt(s))
            if matches!(ir.stmt(*s).kind, StmtKind::Exit(_) | StmtKind::Break | StmtKind::Continue))
    };
    for asked in found {
        let mut w = Window {
            file,
            routine,
            globals,
            bindings,
            asked,
            key_names: Vec::new(),
            safe: Vec::new(),
        };
        if !w.starts() || !w.expr(*cond) {
            continue;
        }
        // A call in the condition itself runs whatever the check finds.
        w.safe.clear();
        if w.asked.truth {
            w.block(*then_block);
        } else if let Some(b) = else_block {
            w.block(*b);
        } else if leaves() {
            w.items(&ir.block(block).items[at + 1..]);
        }
        out.extend(w.safe);
    }
}

/// `D.ContainsKey(K)`, as a condition asks it.
struct Asked {
    dictionary: String,
    key: ExprId,
    /// The answer is known where the whole condition is this.
    truth: bool,
    /// And there the key is in the dictionary.
    present: bool,
}

/// The `ContainsKey` calls whose answer is known where `cond` is `truth`.
fn asked(file: &AlFile, cond: ExprId, truth: bool, out: &mut Vec<Asked>) {
    fn go(file: &AlFile, e: ExprId, value: bool, truth: bool, out: &mut Vec<Asked>) {
        match &file.ir.expr(e).kind {
            ExprKind::Parenthesized(x) => go(file, *x, value, truth, out),
            ExprKind::Unary {
                op: UnaryOp::Not,
                operand,
            } => go(file, *operand, !value, truth, out),
            // Both parts are true where `and` is, both false where `or` is false.
            ExprKind::Binary { op, lhs, rhs }
                if *op == if value { BinaryOp::And } else { BinaryOp::Or } =>
            {
                go(file, *lhs, value, truth, out);
                go(file, *rhs, value, truth, out);
            }
            ExprKind::Call { function, args } => {
                if let ExprKind::Member { object, member, .. } = &file.ir.expr(*function).kind
                    && member.eq_fold_identifier("containskey")
                    && let Some(dictionary) = name_of(file, *object)
                    && let [key] = args[..]
                {
                    out.push(Asked {
                        dictionary,
                        key,
                        truth,
                        present: value,
                    });
                }
            }
            _ => {}
        }
    }
    go(file, cond, truth, truth, out);
}

/// The folded name `e` is, through parentheses.
fn name_of(file: &AlFile, mut e: ExprId) -> Option<String> {
    loop {
        match &file.ir.expr(e).kind {
            ExprKind::Parenthesized(x) => e = *x,
            ExprKind::Identifier(x) | ExprKind::QuotedIdentifier(x) => {
                return Some(x.fold_identifier());
            }
            _ => return None,
        }
    }
}

/// The most letters the folded type `t` takes when it is `Text` or `Code`: `Some(None)` for one
/// without a length.
fn text(t: &str) -> Option<Option<usize>> {
    let of = t.strip_prefix("text").or_else(|| t.strip_prefix("code"))?;
    match of.trim() {
        "" => Some(None),
        n => {
            let n = n.strip_prefix('[')?.strip_suffix(']')?;
            Some(Some(n.trim().parse().ok()?))
        }
    }
}

/// What runs after the check, in order. Every step answers whether the check still holds after it.
struct Window<'a> {
    file: &'a AlFile,
    routine: &'a RoutineDecl,
    globals: &'a [VarDecl],
    bindings: &'a FileBindings,
    asked: Asked,
    /// The variables the key is read from.
    key_names: Vec<String>,
    safe: Vec<ExprId>,
}

impl Window<'_> {
    /// Whether the check is one of a `Dictionary` variable by a key that stays the same while its
    /// variables do.
    fn starts(&mut self) -> bool {
        let mut names = Vec::new();
        let known = self
            .declared(&self.asked.dictionary)
            .and_then(|t| {
                let of = t.strip_prefix("dictionary")?.split_once('[')?.1;
                // A name with a comma in it is cut short, and is then no variable's type.
                Some(of.split_once(',')?.0.trim().to_owned())
            })
            .is_some_and(|t| self.fits(self.asked.key, &t))
            && self.key(self.asked.key, &mut names);
        self.key_names = names;
        known
    }

    /// Whether a key `e` always fits a dictionary with keys of type `t`: `ContainsKey` raises for a
    /// text that is too long, as `Add` and `Get` do (measured on Windows), and may for a value of
    /// another type.
    ///
    /// shortcut: a field's type is not known here, so a field fits only a text without a length;
    /// read the table's field when real code needs more.
    fn fits(&self, e: ExprId, t: &str) -> bool {
        // How many letters a `Code` without a length takes is not measured.
        let most = text(t).filter(|_| t != "code");
        let len_fits = |len: Option<usize>| match most {
            Some(None) => true,
            Some(Some(most)) => len.is_some_and(|len| len <= most),
            None => false,
        };
        match &self.file.ir.expr(e).kind {
            ExprKind::Parenthesized(x) => self.fits(*x, t),
            // With its quotes.
            ExprKind::Literal(Literal::Text(x)) => {
                len_fits(Some(x.encode_utf16().count().saturating_sub(2)))
            }
            ExprKind::Literal(Literal::Int(_)) => t == "integer",
            ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n) => {
                self.declared(n).is_some_and(|of| match text(&of) {
                    // A `var` text may stand for a longer one.
                    Some(len) => {
                        let by_ref = self.near(n).is_some_and(|(_, by_ref)| by_ref);
                        len_fits(len.filter(|_| !by_ref))
                    }
                    None => of == t,
                })
            }
            ExprKind::Member { .. } => most == Some(None),
            ExprKind::Binary { lhs, rhs, .. } => {
                !matches!(most, Some(Some(_))) && self.fits(*lhs, t) && self.fits(*rhs, t)
            }
            _ => false,
        }
    }

    /// The folded type of variable `name`.
    fn declared(&self, name: &str) -> Option<String> {
        // The return value hides a global.
        let returned = self.routine.return_name();
        if returned.is_some_and(|n| n.eq_fold_identifier(name)) {
            return None;
        }
        let folded = |t: &str| t.trim().fold_identifier();
        if let Some((ty, _)) = self.near(name) {
            return ty.map(folded);
        }
        let globals = self.globals.iter();
        let named: Vec<_> = globals
            .filter(|v| v.name.eq_fold_identifier(name))
            .collect();
        let mut types = named.iter().map(|v| v.ty.as_deref().map(folded));
        let first = types.next()??;
        // Each arm of an `#if` may declare it. Where one does not, the name may be a procedure's.
        let starts: Vec<usize> = named.iter().map(|v| v.origin.byte().start).collect();
        let in_every_build = named.iter().all(|v| {
            (self.file.ir)
                .var_wrappers_from(&v.origin, &self.routine.origin)
                .all(|w| w.covered_by(&starts))
        });
        (in_every_build && types.all(|t| t.as_ref() == Some(&first))).then_some(first)
    }

    /// The type of the parameter or local `name`, and whether it is a `var` parameter.
    fn near(&self, name: &str) -> Option<(Option<&str>, bool)> {
        let r = self.routine;
        let params = r.params.iter().map(|p| (&p.name, &p.ty, p.by_ref));
        let locals = r.locals.iter().map(|v| (&v.name, &v.ty, false));
        let (_, ty, by_ref) = params
            .chain(locals)
            .find(|(n, ..)| n.eq_fold_identifier(name))?;
        Some((ty.as_deref(), by_ref))
    }

    /// Whether `name` is a local or a by-value parameter: no other name stands for it.
    fn own(&self, name: &str) -> bool {
        self.near(name).is_some_and(|(_, by_ref)| !by_ref)
    }

    /// Whether `e` gives the same value as long as the variables in it do, which go to `names`.
    fn key(&self, e: ExprId, names: &mut Vec<String>) -> bool {
        match &self.file.ir.expr(e).kind {
            ExprKind::Literal(_) => true,
            ExprKind::Parenthesized(x) => self.key(*x, names),
            ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n) => {
                names.push(n.fold_identifier());
                self.declared(n).is_some()
            }
            // A record's field: `expr` ends the check at a procedure.
            ExprKind::Member { object, .. } => {
                let record = name_of(self.file, *object).and_then(|n| self.declared(&n));
                record.is_some_and(|t| t.starts_with("record ")) && self.key(*object, names)
            }
            ExprKind::Binary { op, lhs, rhs } => {
                matches!(op, BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul)
                    && self.key(*lhs, names)
                    && self.key(*rhs, names)
            }
            _ => false,
        }
    }

    /// Whether two keys are written the same. A text by its exact letters.
    fn same(&self, a: ExprId, b: ExprId) -> bool {
        let ir = &self.file.ir;
        match (&ir.expr(a).kind, &ir.expr(b).kind) {
            (ExprKind::Parenthesized(x), _) => self.same(*x, b),
            (_, ExprKind::Parenthesized(y)) => self.same(a, *y),
            (ExprKind::Literal(x), ExprKind::Literal(y)) => x == y,
            (
                ExprKind::Identifier(x) | ExprKind::QuotedIdentifier(x),
                ExprKind::Identifier(y) | ExprKind::QuotedIdentifier(y),
            ) => x.eq_fold_identifier(y),
            (
                ExprKind::Member {
                    object: x,
                    member: m,
                    ..
                },
                ExprKind::Member {
                    object: y,
                    member: n,
                    ..
                },
            ) => m.eq_fold_identifier(n) && self.same(*x, *y),
            (
                ExprKind::Binary { op, lhs, rhs },
                ExprKind::Binary {
                    op: o,
                    lhs: l,
                    rhs: r,
                },
            ) => op == o && self.same(*lhs, *l) && self.same(*rhs, *r),
            _ => false,
        }
    }

    fn block(&mut self, b: BlockId) -> bool {
        let file = self.file;
        self.items(&file.ir.block(b).items)
    }

    fn items(&mut self, items: &[BlockItem]) -> bool {
        items.iter().all(|i| match i {
            BlockItem::Stmt(s) => self.stmt(*s),
            BlockItem::Preproc(_) => false,
        })
    }

    fn stmt(&mut self, s: StmtId) -> bool {
        let file = self.file;
        match &file.ir.stmt(s).kind {
            StmtKind::Assignment { target, value, .. } => {
                self.unordered(&[*target, *value]) && self.write(*target)
            }
            StmtKind::Call(x) | StmtKind::Exit(Some(x)) => self.expr(*x),
            StmtKind::Exit(None) | StmtKind::Break | StmtKind::Continue => true,
            StmtKind::If {
                cond,
                then_block,
                else_block,
            } => {
                self.expr(*cond)
                    && self.block(*then_block)
                    && else_block.is_none_or(|b| self.block(b))
            }
            StmtKind::Case {
                scrutinee,
                branches,
                else_block,
            } => {
                self.expr(*scrutinee)
                    && branches
                        .iter()
                        .all(|b| b.patterns.iter().all(|p| self.expr(*p)) && self.block(b.body))
                    && else_block.is_none_or(|b| self.block(b))
            }
            StmtKind::Block(b) => self.block(*b),
            StmtKind::While { cond, body } => self.repeated(|w| w.expr(*cond) && w.block(*body)),
            StmtKind::Repeat { body, until } => self.repeated(|w| w.block(*body) && w.expr(*until)),
            StmtKind::For {
                var,
                from,
                to,
                body,
                ..
            } => {
                // The variable may have its first value before `to` is read (not measured).
                self.write(*var)
                    && self.unordered(&[*var, *from, *to])
                    && self.repeated(|w| w.block(*body))
            }
            StmtKind::Foreach {
                var,
                iterable,
                body,
            } => {
                self.expr(*iterable)
                    && self.repeated(|w| w.expr(*var) && w.write(*var) && w.block(*body))
            }
            StmtKind::With { .. }
            | StmtKind::Try { .. }
            | StmtKind::AssertError(_)
            | StmtKind::Unknown => false,
        }
    }

    /// `pass` runs again after itself: what ends the check late in it ends it early too.
    fn repeated(&mut self, pass: impl FnOnce(&mut Self) -> bool) -> bool {
        let before = self.safe.len();
        let holds = pass(self);
        if !holds {
            self.safe.truncate(before);
        }
        holds
    }

    /// Parts of which it is not measured which runs first: one that ends the check may run before
    /// the others.
    fn unordered(&mut self, parts: &[ExprId]) -> bool {
        let before = self.safe.len();
        parts.iter().all(|p| {
            let of_part = self.safe.len();
            let holds = self.expr(*p);
            if !holds {
                self.safe.drain(before..of_part);
            }
            holds
        })
    }

    fn expr(&mut self, e: ExprId) -> bool {
        let file = self.file;
        let b = self.bindings;
        if b.parenless.contains(&e) || b.table_procedure.contains_key(&e) {
            return self.call(e, e, &[]);
        }
        if b.unsure_reads.contains(&e) {
            return false;
        }
        // `bindings` lists no procedure read without parentheses before a dot or an index
        // (`FirstRow.Name`, ENG-676), so a declared variable must stand there, and what is read
        // of it runs no code.
        match &file.ir.expr(e).kind {
            ExprKind::Call { function, args } => self.call(e, *function, args),
            ExprKind::Unknown => false,
            ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n) => {
                self.declared(&n.fold_identifier()).is_some()
            }
            // The name of a type or of a variable; one not declared may be a procedure's.
            ExprKind::QualifiedEnum { enum_type, .. } => {
                name_of(file, *enum_type).is_some_and(|n| {
                    ["codeunit", "database", "enum", "page", "report"].contains(&n.as_str())
                        || self.declared(&n).is_some()
                })
            }
            ExprKind::Member { object, .. } => name_of(file, *object)
                .and_then(|n| self.declared(&n))
                .is_some_and(|t| {
                    let plain = ["record ", "dictionary", "list", "text", "code[", "json"];
                    t == "code" || plain.iter().any(|p| t.starts_with(p))
                }),
            ExprKind::Index { base, index } => {
                let known = name_of(file, *base).and_then(|n| self.declared(&n));
                known.is_some() && self.expr(*index)
            }
            kind => self.unordered(&kind.children()),
        }
    }

    /// Call `e`: what it is called on and given run before it.
    fn call(&mut self, e: ExprId, function: ExprId, args: &[ExprId]) -> bool {
        let file = self.file;
        let ExprKind::Member { object, member, .. } = &file.ir.expr(function).kind else {
            let _ = args.iter().all(|a| self.expr(*a));
            return false;
        };
        let before = self.safe.len();
        if !self.expr(*object) {
            return false;
        }
        let of_args = self.safe.len();
        // Arguments run left to right (measured); whether after the object is not.
        if !args.iter().all(|a| self.expr(*a)) {
            self.safe.drain(before..of_args);
            return false;
        }
        let Some(receiver) = name_of(file, *object) else {
            return false;
        };
        let method = member.fold_identifier();
        let asked_key = receiver == self.asked.dictionary
            && args.first().is_some_and(|k| self.same(*k, self.asked.key));
        match (method.as_str(), args) {
            ("add", [_, value])
                if asked_key && !self.asked.present && !self.reads_variant(*value) =>
            {
                self.safe.push(e);
                // Now it is there.
                false
            }
            ("get", [_]) => {
                if asked_key && self.asked.present {
                    self.safe.push(e);
                }
                self.collection(&receiver)
            }
            ("get", [_, value]) => {
                if asked_key && self.asked.present {
                    self.safe.push(e);
                }
                self.collection(&receiver) && self.write(*value)
            }
            ("containskey" | "contains" | "indexof", [_]) | ("count" | "keys" | "values", []) => {
                self.collection(&receiver)
            }
            _ => false,
        }
    }

    /// Whether `e` reads a `Variant`, which may hold a type the dictionary does not take.
    fn reads_variant(&self, e: ExprId) -> bool {
        match &self.file.ir.expr(e).kind {
            ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n) => {
                // Also an array or a list of them. `expr` ends the check at a name not declared.
                self.declared(n).is_some_and(|t| {
                    let mut words = t.split(|c: char| c.is_whitespace() || "[],".contains(c));
                    words.rfind(|w| !w.is_empty()) == Some("variant")
                })
            }
            kind => kind.children().into_iter().any(|c| self.reads_variant(c)),
        }
    }

    /// Whether `name` is a `Dictionary` or `List`: reading one runs no code of anyone.
    fn collection(&self, name: &str) -> bool {
        self.declared(name)
            .is_some_and(|t| t.starts_with("dictionary") || t.starts_with("list"))
    }

    /// `target` gets a value.
    fn write(&self, target: ExprId) -> bool {
        let ir = &self.file.ir;
        let mut root = target;
        while let ExprKind::Member { object: x, .. }
        | ExprKind::Index { base: x, .. }
        | ExprKind::Parenthesized(x) = &ir.expr(root).kind
        {
            root = *x;
        }
        // A bare field is one of a record the text does not name.
        let Some(name) = name_of(self.file, root).filter(|n| self.declared(n).is_some()) else {
            return false;
        };
        let read = || self.key_names.iter().chain([&self.asked.dictionary]);
        !read().any(|n| *n == name)
            // Two names may stand for one variable when neither is the routine's own.
            && (self.own(&name) || read().all(|n| self.own(n)))
    }
}
