//! ENG-1126: what the `OnValidate` of a table's field does to the row it gets, read from the table's
//! own source: [`FieldNode::plain_validate`]. It runs before the `OnValidate` of a page control and
//! inside a `Validate`, so a page save after either one follows it.
//!
//! Only what is listed here is plain: reading, assigning and validating stored fields that surely are
//! not in the primary key ([`FieldNode::key_or_flow`]), the record methods that leave the row alone,
//! and calls that get neither the row nor a key field. Everything else, a procedure of the table
//! included, is not.

use al_syntax::IdentifierFoldExt;
use al_syntax::ir::{
    AlFile, BlockId, BlockItem, ExprId, ExprKind, ObjectDecl, RoutineDecl, StmtKind,
};

use crate::program::body::node_util::strip_quotes;
use crate::program::node_extract::FieldNode;
use crate::program::resolve::builtins::is_global_builtin;
use crate::program::resolve::closed_enum::unparen;
use crate::program::resolve::member_catalog::{MemberCatalogKind, member_builtin};
use crate::program::resolve::page_save::{leaves_alone, touches_row};

/// Sets `plain_validate` of the table `obj`'s `fields`, whose `key_or_flow` is set already.
pub(crate) fn mark_plain_validates(file: &AlFile, obj: &ObjectDecl, fields: &mut [FieldNode]) {
    // Per trigger: its field, and the fields it validates, `None` if it isn't plain.
    let mut triggers = Vec::new();
    for routine in &obj.routines {
        let Some((member, _)) = &routine.enclosing_member else {
            continue;
        };
        if !routine.name.eq_fold_identifier("onvalidate") {
            continue;
        }
        let name = member.fold_identifier();
        if !fields.iter().any(|f| *f.name_lc == *name) {
            return; // Whose it is can't be told, so no field is plain.
        }
        let mut reader = Reader {
            file,
            obj,
            routine,
            fields,
            validated: Vec::new(),
        };
        let plain = !routine.parse_incomplete && routine.body.is_some_and(|b| reader.block(b));
        triggers.push((name, plain.then_some(reader.validated)));
    }
    let mut other: Vec<String> = (triggers.iter())
        .filter(|(_, validated)| validated.is_none())
        .map(|(name, _)| name.clone())
        .collect();
    // One that validates a field whose trigger isn't plain isn't either.
    loop {
        let more: Vec<String> = (triggers.iter())
            .filter(|(name, validated)| {
                !other.contains(name) && validated.iter().flatten().any(|v| other.contains(v))
            })
            .map(|(name, _)| name.clone())
            .collect();
        if more.is_empty() {
            break;
        }
        other.extend(more);
    }
    for f in fields {
        f.plain_validate = !other.iter().any(|name| *f.name_lc == **name);
    }
}

/// Reads one trigger. Every method says whether what it reads is plain.
struct Reader<'a> {
    file: &'a AlFile,
    obj: &'a ObjectDecl,
    routine: &'a RoutineDecl,
    fields: &'a [FieldNode],
    validated: Vec<String>,
}

impl Reader<'_> {
    fn kind(&self, e: ExprId) -> &ExprKind {
        &self.file.ir.expr(unparen(&self.file.ir, e)).kind
    }

    /// A variable has the name.
    fn variable(&self, name: &str) -> bool {
        let (r, vars) = (self.routine, &self.obj.globals);
        (r.params.iter().map(|p| p.name.as_str()))
            .chain(r.locals.iter().chain(vars).map(|v| v.name.as_str()))
            .chain(r.return_name())
            .any(|n| n.eq_fold_identifier(name))
    }

    fn procedure(&self, name: &str) -> bool {
        (self.obj.routines.iter()).any(|r| r.name.eq_fold_identifier(name))
    }

    fn is_rec(&self, e: ExprId) -> bool {
        matches!(self.kind(e), ExprKind::Identifier(n)
            if n.eq_fold_identifier("rec") && !self.variable(n))
    }

    /// The field of the row `e` is, and whether it may be in the key.
    fn field(&self, e: ExprId) -> Option<(String, bool)> {
        let name = match self.kind(e) {
            ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n)
                if !self.variable(strip_quotes(n)) =>
            {
                n
            }
            ExprKind::Member { object, member, .. } if self.is_rec(*object) => member,
            _ => return None,
        };
        let name = strip_quotes(name).fold_identifier();
        let mut own = (self.fields.iter())
            .filter(|f| *f.name_lc == *name)
            .peekable();
        own.peek()?;
        let key = own.any(|f| f.key_or_flow);
        Some((name, key))
    }

    fn block(&mut self, b: BlockId) -> bool {
        let file = self.file;
        file.ir.block(b).items.iter().all(|item| match item {
            BlockItem::Stmt(s) => self.stmt(&file.ir.stmt(*s).kind),
            BlockItem::Preproc(g) => g.branches.iter().all(|b| self.block(*b)),
        })
    }

    fn stmt(&mut self, kind: &StmtKind) -> bool {
        match kind {
            StmtKind::Assignment { target, value, .. } => self.target(*target) && self.expr(*value),
            StmtKind::Call(e) => self.expr(*e),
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
                    && (branches.iter())
                        .all(|b| b.patterns.iter().all(|p| self.expr(*p)) && self.block(b.body))
                    && else_block.is_none_or(|b| self.block(b))
            }
            StmtKind::While { cond, body } => self.expr(*cond) && self.block(*body),
            StmtKind::Repeat { body, until } => self.block(*body) && self.expr(*until),
            StmtKind::For {
                var,
                from,
                to,
                body,
                ..
            } => self.target(*var) && self.expr(*from) && self.expr(*to) && self.block(*body),
            StmtKind::Foreach {
                var,
                iterable,
                body,
            } => self.target(*var) && self.expr(*iterable) && self.block(*body),
            StmtKind::Block(b) => self.block(*b),
            StmtKind::Exit(e) => e.is_none_or(|e| self.expr(e)),
            StmtKind::Break | StmtKind::Continue => true,
            StmtKind::With { .. }
            | StmtKind::Try { .. }
            | StmtKind::AssertError(_)
            | StmtKind::Unknown => false,
        }
    }

    /// `e` gets a value: a field of the row outside the key, or something that isn't the row's.
    fn target(&mut self, e: ExprId) -> bool {
        if let Some((_, key)) = self.field(e) {
            return !key;
        }
        let file = self.file;
        match &file.ir.expr(unparen(&file.ir, e)).kind {
            ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n) => {
                self.variable(strip_quotes(n))
            }
            ExprKind::Member { object, .. } => !self.is_rec(*object) && self.expr(*object),
            ExprKind::Index { base, index } => self.target(*base) && self.expr(*index),
            _ => false,
        }
    }

    fn expr(&mut self, e: ExprId) -> bool {
        let file = self.file;
        match &file.ir.expr(e).kind {
            ExprKind::Unknown => false,
            // `Modify` alone is a call as well.
            ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n) => {
                let name = strip_quotes(n);
                self.field(e).is_some()
                    || self.variable(name)
                    || !name.eq_fold_identifier("this")
                        && !self.procedure(name)
                        && (!is_record_method(name) || is_plain_method(name))
            }
            ExprKind::Member { object, member, .. } if self.is_rec(*object) => {
                let name = strip_quotes(member);
                self.field(e).is_some() || !self.procedure(name) && is_plain_method(name)
            }
            ExprKind::Call { function, args } => self.call(*function, args),
            ExprKind::Member { object, .. } => self.expr(*object),
            // The row in a place that isn't read, such as `(Flag ? Rec : Other)`.
            kind => (kind.children().into_iter()).all(|c| !self.is_rec(c) && self.expr(c)),
        }
    }

    fn call(&mut self, function: ExprId, args: &[ExprId]) -> bool {
        let file = self.file;
        let on_row = match &file.ir.expr(function).kind {
            ExprKind::Identifier(n) => {
                (!is_global_builtin(&n.fold_identifier()) || is_record_method(n)).then_some(n)
            }
            ExprKind::Member { object, member, .. } if self.is_rec(*object) => Some(member),
            ExprKind::Member { object, .. } => {
                if !self.expr(*object) || self.field(*object).is_some_and(|(_, key)| key) {
                    return false;
                }
                None
            }
            _ => return false,
        };
        match on_row.map(|n| strip_quotes(n)) {
            Some(name) if self.procedure(name) => false,
            Some(name) if name.eq_fold_identifier("validate") => {
                let Some((name, false)) = args.first().and_then(|a| self.field(*a)) else {
                    return false;
                };
                self.validated.push(name);
                args.iter().all(|a| self.expr(*a))
            }
            Some(name) => is_plain_method(name) && args.iter().all(|a| self.expr(*a)),
            // What isn't the platform's method of the row may change what it is given.
            None => args.iter().all(|a| {
                !self.is_rec(*a) && !self.field(*a).is_some_and(|(_, key)| key) && self.expr(*a)
            }),
        }
    }
}

fn is_record_method(name: &str) -> bool {
    member_builtin(MemberCatalogKind::Record, &name.fold_identifier())
}

fn is_plain_method(name: &str) -> bool {
    let name = name.fold_identifier();
    leaves_alone("Record", &name) && !touches_row(&name)
}
