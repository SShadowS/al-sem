//! ENG-432: the GuiAllowed checks that a run without a user does not get past, though the call it would
//! come to stands in no branch that says so. After `if not GuiAllowed() then exit;` such a run is over, so
//! an entry above that no user answers is no witness that the call may run without one. It proves nothing
//! else either: the answer is `unknown` and names the check ([`Visitor::block_past_gui_check`]).
//!
//! Only what holds in every build counts. A check in an `#if` group that the call is not in, an arm that
//! leaves in one build only, and a condition with an `#if` in it say nothing. Nor does an `Error` that may
//! go on ([`raises`]), or a `GuiAllowed` that may be the program's own ([`Visitor::gui_check_before`]).
//!
//! Not read, so the entry above stays a witness: a Boolean that was set from `GuiAllowed`, a procedure
//! that returns it, `System.GuiAllowed()`, `"GuiAllowed"`, `GuiAllowed() ? a : b`, `case GuiAllowed() of`,
//! a check deeper inside an earlier statement or in every arm of an earlier `#if` group, and an arm that
//! ends with anything but `exit`, `break`, `continue` or `Error` (`CurrReport.Quit()`).

use super::{ModelRoutine, PAST_GUI_CHECK, SiteIx, Visitor, WalkState, anchor_place, raises_at};
use crate::engine::resident::guards::{Guard, contains, gui_allowed, read_at_anchor};
use crate::program::body::ir_walk::directives;
use crate::program::impact_graph::configured_dispatch::child_blocks;
use al_syntax::IdentifierFoldExt;
use al_syntax::ir::{
    AlFile, BinaryOp, BlockId, BlockItem, ExprId, ExprKind, Ir, Literal, Origin, StmtKind, UnaryOp,
};

/// What condition `e` gives where `GuiAllowed` is false, if that alone decides it.
fn without_user(ir: &Ir, e: ExprId) -> Option<bool> {
    match &ir.expr(e).kind {
        ExprKind::Literal(Literal::Bool(b)) => Some(*b),
        ExprKind::Parenthesized(e) => without_user(ir, *e),
        ExprKind::Unary {
            op: UnaryOp::Not,
            operand,
        } => without_user(ir, *operand).map(|v| !v),
        ExprKind::Binary { op, lhs, rhs } => {
            match (op, without_user(ir, *lhs), without_user(ir, *rhs)) {
                (BinaryOp::And, Some(false), _) | (BinaryOp::And, _, Some(false)) => Some(false),
                (BinaryOp::Or, Some(true), _) | (BinaryOp::Or, _, Some(true)) => Some(true),
                (BinaryOp::And, Some(true), Some(true)) => Some(true),
                (BinaryOp::Or, Some(false), Some(false)) => Some(false),
                (BinaryOp::Eq, Some(l), Some(r)) => Some(l == r),
                (BinaryOp::Ne, Some(l), Some(r)) => Some(l != r),
                _ => None,
            }
        }
        _ => gui_allowed(ir, e).map(|_| false),
    }
}

/// Whether the call at `at` in `r` is an `Error` that ends the run in every build, as the body walk reads
/// it. A procedure of the program named `Error` may return, and an `ErrorInfo` may be collected.
fn raises(r: &ModelRoutine, at: &Origin) -> bool {
    let start = (at.start.row, at.start.column);
    r.statement_tree.as_deref().is_some_and(|tree| {
        r.call_sites.iter().any(|c| {
            (c.source_anchor.start_line, c.source_anchor.start_column) == start
                && raises_at(tree, &c.id)
        })
    })
}

/// Whether `block` of `r` ends the routine, or the pass of the loop it stands in, in every build.
fn leaves(r: &ModelRoutine, ir: &Ir, block: BlockId) -> bool {
    ir.block(block).items.iter().any(|item| match item {
        BlockItem::Preproc(p) => !p.falls_through && p.branches.iter().all(|b| leaves(r, ir, *b)),
        BlockItem::Stmt(s) => match &ir.stmt(*s).kind {
            StmtKind::Exit(_) | StmtKind::Break | StmtKind::Continue => true,
            StmtKind::Block(b) | StmtKind::With { body: b, .. } => leaves(r, ir, *b),
            StmtKind::If {
                then_block,
                else_block: Some(e),
                ..
            } => leaves(r, ir, *then_block) && leaves(r, ir, *e),
            StmtKind::Call(c) => raises(r, &ir.expr(*c).origin),
            _ => false,
        },
    })
}

/// The checks in `r` that a run without a user does not get past on its way to the call at `start..end`,
/// outermost first ([`read_at_anchor`]).
fn checks_before(
    r: &ModelRoutine,
    file: &AlFile,
    text: &str,
    block: BlockId,
    start: usize,
    end: usize,
    out: &mut Vec<Guard>,
) {
    let ir = &file.ir;
    let holds = |b: &BlockId| contains(&ir.block(*b).origin.byte(), start, end);
    for item in &ir.block(block).items {
        let s = match item {
            BlockItem::Stmt(s) => *s,
            BlockItem::Preproc(p) => match p.branches.iter().find(|b| holds(b)) {
                Some(b) => return checks_before(r, file, text, *b, start, end, out),
                None => continue,
            },
        };
        let st = ir.stmt(s);
        let at = st.origin.byte();
        if at.start > start {
            return;
        }
        let around = contains(&at, start, end);
        // The condition, the arm that a run without a user takes, and the one it does not.
        let arms = match &st.kind {
            StmtKind::If {
                cond,
                then_block,
                else_block,
            } => match without_user(ir, *cond) {
                Some(true) => Some((*cond, Some(*then_block), *else_block)),
                Some(false) => Some((*cond, *else_block, Some(*then_block))),
                None => None,
            },
            StmtKind::While { cond, body } => {
                (without_user(ir, *cond) == Some(false)).then_some((*cond, None, Some(*body)))
            }
            _ => None,
        };
        let inner = child_blocks(file, s);
        if let Some((cond, taken, not_taken)) = arms
            && match around {
                true => not_taken.is_some_and(|b| holds(&b)),
                false => taken.is_some_and(|b| leaves(r, ir, b)),
            }
            // As in the guards' own walk: of a condition in parts one arm only is read.
            && directives(text, at.start..ir.block(inner[0]).origin.byte().start).next().is_none()
        {
            let cond = &ir.expr(cond).origin;
            let words = &text[cond.byte()];
            if words.fold_identifier().contains("guiallowed") {
                out.push(Guard {
                    kind: "if",
                    text: words.to_string(),
                    line: st.origin.start.row,
                    end_line: cond.end.row,
                    gui: None,
                });
            }
        }
        if around {
            if let Some(b) = inner.iter().find(|b| holds(b)) {
                checks_before(r, file, text, *b, start, end, out);
            }
            return;
        }
    }
}

impl Visitor<'_, '_> {
    /// The 0-based line of the first such check before call `site` of `r`.
    pub(super) fn gui_check_before(&mut self, site: SiteIx, r: &ModelRoutine) -> Option<u32> {
        // Without a tree an `#if` may split a check from its branch (ENG-78).
        r.statement_tree.as_ref()?;
        let s = &self.cx.g.sites()[site as usize];
        let (g, cache) = (self.cx.g, &mut self.guards);
        let read = |file: &AlFile, text: &str, body, start, end, out: &mut Vec<Guard>| {
            checks_before(r, file, text, body, start, end, out);
        };
        let checks = read_at_anchor(self.cx.inputs?, g, s.from, &s.anchor?, cache, read).ok()?;
        // Whether a procedure or field of the program has the name. Any object's counts: the resolver
        // does not say which one an undecided name may be.
        let program = &self.cx.model.workspace;
        let named = |n: &str| n.eq_fold_identifier("guiallowed");
        let own = || {
            program.routines.iter().any(|r| named(&r.name))
                || (program.tables.iter()).any(|t| t.fields.iter().any(|f| named(&f.name)))
        };
        checks.into_iter().find_map(|check| {
            let line = check.line;
            // One whose `GuiAllowed` a declaration takes is dropped, and is no check of the session. Nor
            // is one that is not decided where a declaration may take it: a run may get past that.
            let (kept, undecided) = super::platform_gui_guards(r, vec![check]);
            (!kept.is_empty() || undecided.is_some() && !own()).then_some(line)
        })
    }

    /// The entry of `s` runs without a user and comes to the question past such a check
    /// ([`PAST_GUI_CHECK`]): whether it gets there is not known, and the answer names the check.
    pub(super) fn block_past_gui_check(&mut self, s: WalkState) {
        let g = self.cx.g;
        let entry = self.ix.display(g, s.node);
        let mut path = std::iter::successors(Some(s), |s| self.parent.get(s).map(|p| p.0));
        let site = path.find_map(|s| {
            let (below, site) = self.parent.get(&s)?;
            (below.ext & PAST_GUI_CHECK == 0).then_some(*site)
        });
        let (mut d, mut at) = (entry.clone(), None);
        if let Some(site) = site {
            let st = &g.sites()[site as usize];
            d = self.ix.display(g, st.from);
            at = st.anchor.map(|a| anchor_place(g, st.from, &a));
            let row = self.bodies.get(&site).map(|b| b.0);
            if let (Some(at), Some(l)) = (&mut at, row.and_then(|r| self.gui_check_before(site, r)))
            {
                at.1 = l + 1;
            }
        }
        let place = (at.as_ref()).map_or(String::new(), |(f, l)| format!(" at {f}:{l}"));
        self.unrecognized.insert(format!("{d}{place}"));
        self.block(
            "unrecognized-guard",
            format!("{d}#{}", site.unwrap_or(u32::MAX)),
            format!("{d}: {entry} runs without a user, and may not get past this GuiAllowed check"),
            at,
        );
    }
}
