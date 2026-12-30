//! ENG-163: the declared field references of one object (see
//! [`crate::ir::ObjectDecl::declared_refs`]). Syntax only: every reference is kept as
//! written; which table and field it names is the engine's question
//! (`engine::l4::declared_refs`).
//!
//! Shapes read (grammar v5.4.0, `6b5504fc`): `page_field` (`name`, `source`),
//! `aggregate_formula` (`function`, `target`) / `lookup_formula` (`target`) with a
//! `calc_field_reference` and a `where_clause`; `table_relation_value` holding
//! `table_relation_expression`s, `else_table_relation_fragment`s and
//! `preproc_conditional_table_relation` groups, each expression a
//! `simple_table_relation` (`target`: `qualified_name`) or an `if_table_relation`
//! (`where_conditions` condition, `then_relation`, `else_relation`);
//! `where_condition` (`field`, `value`, and the `field`/`upperlimit`/`filter`/`const`
//! keywords as children); `link_value_list` of `link_value` (`field`, `value`) and
//! `preproc_conditional_link_values`; `preproc_conditional_where`. A whole-value `#if`
//! (`preproc_conditional_property_value[_sequence]`) gives every arm's rows.

use super::{collect_properties, ident_text, is_preproc_wrapper, origin_of, structural_children};
use crate::casing::IdentifierFoldExt;
use crate::ir::{
    CalcFunction, DeclRefDetail, DeclRefKind, DeclaredFieldRef, LinkKind, ObjectKind, RefTarget,
    ValueForm, Via,
};
use crate::raw::{FieldName, RawKind, RawNode};

/// The rows of one object, its request pages' `SourceTable` values, and
/// whether its host `SourceTable` (a page's, or a request page's) is set in
/// some builds only.
pub(super) fn collect(
    node: RawNode,
    source: &str,
    kind: ObjectKind,
) -> (Vec<DeclaredFieldRef>, Vec<String>, bool) {
    let mut w = Walk {
        source,
        kind,
        out: Vec::new(),
        request_page_tables: Vec::new(),
        host_absent: false,
    };
    if matches!(
        kind,
        ObjectKind::Page
            | ObjectKind::PageExtension
            | ObjectKind::Table
            | ObjectKind::TableExtension
            | ObjectKind::Report
            | ObjectKind::ReportExtension
    ) {
        w.walk(node, Ctx::default());
    }
    if kind == ObjectKind::Page
        && let Some(body) = node.field(FieldName::Body)
    {
        let members: Vec<RawNode> = body.named_children().collect();
        w.host_absent = some_builds_only(&members, source, "sourcetable");
    }
    (w.out, w.request_page_tables, w.host_absent)
}

/// Property `name` is set in some builds and not in others (review sol r9,
/// finding 1: a build without a `SourceTable` has no host, so a bare name or
/// a variable reads otherwise there).
pub(super) fn some_builds_only(members: &[RawNode], source: &str, name: &str) -> bool {
    let mut vals = Vec::new();
    values_of(members, source, name, None, &mut vals);
    !vals.is_empty() && !every_build_sets(members, source, name, None)
}

/// Where the walk is.
#[derive(Clone, Copy, Default)]
struct Ctx<'n> {
    in_request_page: bool,
    conditional: bool,
    /// The declaring table field, control, part or action.
    holder: Option<RawNode<'n>>,
    /// The enclosing part or action (its linked page).
    linker: Option<RawNode<'n>>,
}

struct Walk<'s> {
    source: &'s str,
    kind: ObjectKind,
    out: Vec<DeclaredFieldRef>,
    request_page_tables: Vec<String>,
    host_absent: bool,
}

/// Words a column names that are never a field of the source table.
fn is_scope_word(name: &str) -> bool {
    ["rec", "xrec", "currpage", "currreport", "currfieldno"]
        .iter()
        .any(|w| name.eq_fold_identifier(w))
}

impl<'s> Walk<'s> {
    fn text(&self, n: RawNode) -> Box<str> {
        ident_text(n, self.source).into()
    }

    /// `n`'s text as written, trimmed.
    fn raw(&self, n: RawNode) -> Box<str> {
        n.text(self.source).trim().into()
    }

    fn holder(&self, ctx: Ctx) -> Box<str> {
        ctx.holder.map(|h| self.text(h)).unwrap_or_default()
    }

    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        kind: DeclRefKind,
        target: RefTarget,
        detail: DeclRefDetail,
        via: Option<Via>,
        ctx: Ctx,
        at: RawNode,
    ) {
        let holder = self.holder(ctx);
        self.out.push(DeclaredFieldRef {
            kind,
            target,
            holder,
            detail,
            via,
            conditional: ctx.conditional,
            origin: origin_of(at),
        });
    }

    fn walk<'n>(&mut self, node: RawNode<'n>, ctx: Ctx<'n>) {
        for child in node.named_children() {
            self.visit(child, ctx);
        }
    }

    /// A `preproc_split_*` node not read by its own arm below (a brace close, a
    /// container reopen): its children between `#if`/`#else`/`#elif` and
    /// `#endif` are in an arm; a body after `#endif` holds in every build.
    fn walk_split<'n>(&mut self, node: RawNode<'n>, ctx: Ctx<'n>) {
        let mut in_arm = false;
        for child in node.named_children() {
            match child.kind() {
                RawKind::PreprocIf | RawKind::PreprocElse | RawKind::PreprocElif => in_arm = true,
                RawKind::PreprocEndif => in_arm = false,
                _ => self.visit(
                    child,
                    Ctx {
                        conditional: ctx.conditional || in_arm,
                        ..ctx
                    },
                ),
            }
        }
    }

    fn visit<'n>(&mut self, child: RawNode<'n>, ctx: Ctx<'n>) {
        {
            match child.kind() {
                RawKind::CodeBlock => {}
                RawKind::RequestpageSection => {
                    if let Some(body) = child.field(FieldName::Body) {
                        let members: Vec<RawNode> = body.named_children().collect();
                        // Raw, quotes kept, like a page's `SourceTable`: the
                        // model strips a namespace (`Ns."T"`), which needs the
                        // quotes.
                        values_of(
                            &members,
                            self.source,
                            "sourcetable",
                            None,
                            &mut self.request_page_tables,
                        );
                        self.host_absent |= some_builds_only(&members, self.source, "sourcetable");
                    }
                    self.walk(
                        child,
                        Ctx {
                            in_request_page: true,
                            ..ctx
                        },
                    );
                }
                RawKind::PageField => {
                    let is_page = matches!(self.kind, ObjectKind::Page | ObjectKind::PageExtension);
                    if !(is_page || ctx.in_request_page) {
                        return;
                    }
                    let ctx = Ctx {
                        holder: child.field(FieldName::Name),
                        ..ctx
                    };
                    if let Some(src) = child.field(FieldName::Source) {
                        let kind = if ctx.in_request_page {
                            DeclRefKind::RequestPageColumn
                        } else {
                            DeclRefKind::Column
                        };
                        self.column(src, kind, true, false, ctx);
                    }
                    self.walk(child, ctx);
                }
                // A column whose header differs per `#if` arm, one shared body:
                // every arm's `name:`/`source:` pair is a column in some builds;
                // the body's properties take the first arm's name.
                RawKind::PreprocSplitField => {
                    let is_page = matches!(self.kind, ObjectKind::Page | ObjectKind::PageExtension);
                    if !(is_page || ctx.in_request_page) {
                        return;
                    }
                    let ctx = Ctx {
                        conditional: true,
                        ..ctx
                    };
                    let kind = if ctx.in_request_page {
                        DeclRefKind::RequestPageColumn
                    } else {
                        DeclRefKind::Column
                    };
                    let names = child.children_by_field(FieldName::Name);
                    let sources = child.children_by_field(FieldName::Source);
                    for (name, src) in names.into_iter().zip(sources) {
                        self.column(
                            src,
                            kind,
                            true,
                            false,
                            Ctx {
                                holder: Some(name),
                                ..ctx
                            },
                        );
                    }
                    self.walk(
                        child,
                        Ctx {
                            holder: child.field(FieldName::Name),
                            ..ctx
                        },
                    );
                }
                RawKind::FieldDeclaration => {
                    let ctx = Ctx {
                        holder: child.field(FieldName::Name),
                        ..ctx
                    };
                    self.walk(child, ctx);
                }
                // A table field whose header differs per `#if` arm: its shared body's
                // properties hold in builds of differing headers (first arm's name).
                RawKind::PreprocSplitTableField | RawKind::PreprocSplitTableFieldOpen => {
                    self.walk(
                        child,
                        Ctx {
                            holder: child.field(FieldName::Name),
                            conditional: true,
                            ..ctx
                        },
                    );
                }
                RawKind::PreprocSplitModify => {
                    if self.kind == ObjectKind::TableExtension {
                        self.walk(
                            child,
                            Ctx {
                                holder: child.field(FieldName::Target),
                                conditional: true,
                                ..ctx
                            },
                        );
                    }
                }
                RawKind::PreprocSplitPart => {
                    self.walk(
                        child,
                        Ctx {
                            holder: child.field(FieldName::Name),
                            linker: Some(child),
                            conditional: true,
                            ..ctx
                        },
                    );
                }
                // A table extension's `modify(F)` declares on F; a page extension's
                // `modify(Control)` names a control, not a field (spec §3.2).
                RawKind::ModifyModification => {
                    if self.kind == ObjectKind::TableExtension {
                        let ctx = Ctx {
                            holder: child.field(FieldName::Target),
                            ..ctx
                        };
                        self.walk(child, ctx);
                    }
                }
                RawKind::PartSection => {
                    let ctx = Ctx {
                        holder: child.field(FieldName::Name),
                        linker: Some(child),
                        ..ctx
                    };
                    self.walk(child, ctx);
                }
                k if super::is_action_declaration(k) => {
                    let ctx = Ctx {
                        holder: child.field(FieldName::Name),
                        linker: Some(child),
                        ..ctx
                    };
                    self.walk(child, ctx);
                }
                // A page extension's `modify(Action)` names an action, not a
                // field, and its linked page is the base page's `RunObject`: out
                // with `modify(Control)` (spec §3.2).
                RawKind::ModifyActionModification => {}
                RawKind::Property => self.property(child, ctx),
                _ if is_preproc_wrapper(child) => self.walk(
                    child,
                    Ctx {
                        conditional: true,
                        ..ctx
                    },
                ),
                _ if child.kind_str().starts_with("preproc_split") => self.walk_split(child, ctx),
                _ => self.walk(child, ctx),
            }
        }
    }

    /// The pages a link names: a part's target, or the action's `RunObject`
    /// value(s), one per `#if` arm. When a build may take no `RunObject` (each
    /// sits in an `#if` chain without an `#else` arm, or in an arm another arm
    /// of its chain lacks), an empty entry stands for that build (review sol
    /// r6, finding 4), so the resolver never sees the page arms alone.
    /// The link's pages; `at` is the link's own text, so only the builds that
    /// hold it are asked whether they run a page.
    fn linked_pages(&self, ctx: Ctx, at: std::ops::Range<usize>) -> Box<[Box<str>]> {
        let Some(l) = ctx.linker else {
            return Box::default();
        };
        if matches!(l.kind(), RawKind::PartSection | RawKind::PreprocSplitPart) {
            // A split part: one target per arm, as written, its namespace included (ENG-1302).
            return l
                .children_by_field(FieldName::Source)
                .into_iter()
                .map(|s| match super::name_segments(s).as_slice() {
                    [] => self.raw(s),
                    parts => {
                        let parts: Vec<_> = parts.iter().map(|p| self.raw(*p)).collect();
                        parts.join(".").into()
                    }
                })
                .collect();
        }
        let members: Vec<RawNode> = l
            .children_by_field(FieldName::Body)
            .into_iter()
            .flat_map(|body| body.named_children())
            .collect();
        let mut runs: Vec<String> = Vec::new();
        values_of(&members, self.source, "runobject", Some(&at), &mut runs);
        let absent_arm =
            !runs.is_empty() && !every_build_sets(&members, self.source, "runobject", Some(&at));
        runs.into_iter()
            .map(String::into_boxed_str)
            .chain(absent_arm.then(|| Box::<str>::from("")))
            .collect()
    }

    fn property<'n>(&mut self, prop: RawNode<'n>, ctx: Ctx<'n>) {
        let Some(name) = prop.field(FieldName::Name) else {
            return;
        };
        let name = name.text(self.source).trim().fold_identifier();
        let which = match name.as_str() {
            "calcformula" | "tablerelation" | "subpagelink" | "runpagelink" => name,
            _ => return,
        };
        let Some(value) = prop.field(FieldName::Value) else {
            // Recovery left no value: counted, never dropped.
            let kind = match which.as_str() {
                "calcformula" => DeclRefKind::CalcFormulaSource,
                "tablerelation" => DeclRefKind::TableRelationTarget,
                _ => DeclRefKind::LinkFilter,
            };
            self.unread(kind, prop, ctx);
            return;
        };
        // Recovery can leave the value well-formed and put the rest of it in an
        // ERROR beside it (`… where(X = ;`): the whole value is then unread.
        let broken = prop.named_children().any(|c| c.is_error());
        self.property_value(&which, value, broken, ctx);
    }

    fn property_value<'n>(&mut self, which: &str, v: RawNode<'n>, broken: bool, ctx: Ctx<'n>) {
        if matches!(
            v.kind(),
            RawKind::PreprocConditionalPropertyValue
                | RawKind::PreprocConditionalPropertyValueSequence
        ) {
            let ctx = Ctx {
                conditional: true,
                ..ctx
            };
            for arm in v.children_by_field(FieldName::Value) {
                self.property_value(which, arm, broken, ctx);
            }
            return;
        }
        let unread_kind = match which {
            "calcformula" => DeclRefKind::CalcFormulaSource,
            "tablerelation" => DeclRefKind::TableRelationTarget,
            _ => DeclRefKind::LinkFilter,
        };
        let expected = match which {
            "calcformula" => matches!(v.kind(), RawKind::AggregateFormula | RawKind::LookupFormula),
            "tablerelation" => v.kind() == RawKind::TableRelationValue,
            _ => v.kind() == RawKind::LinkValueList,
        };
        if !expected || broken || v.has_error() {
            let link = match which {
                "subpagelink" => Some(LinkKind::SubPageLink),
                "runpagelink" => Some(LinkKind::RunPageLink),
                _ => None,
            };
            let text = self.raw(v);
            self.push(
                unread_kind,
                RefTarget::Unread { text },
                DeclRefDetail {
                    link,
                    ..DeclRefDetail::default()
                },
                None,
                ctx,
                v,
            );
            return;
        }
        match which {
            "calcformula" => self.calc_formula(v, ctx),
            "tablerelation" => self.table_relation(v, ctx),
            "subpagelink" => self.links(v, LinkKind::SubPageLink, ctx),
            _ => self.links(v, LinkKind::RunPageLink, ctx),
        }
    }

    fn unread(&mut self, kind: DeclRefKind, v: RawNode, ctx: Ctx) {
        let text = self.raw(v);
        self.push(
            kind,
            RefTarget::Unread { text },
            DeclRefDetail::default(),
            None,
            ctx,
            v,
        );
    }

    fn segments(&self, n: RawNode) -> Box<[Box<str>]> {
        match n.kind() {
            RawKind::QualifiedName | RawKind::CalcFieldReference => structural_children(n)
                .into_iter()
                .map(|s| self.text(s))
                .collect(),
            _ => Box::new([self.text(n)]),
        }
    }

    fn calc_formula<'n>(&mut self, v: RawNode<'n>, ctx: Ctx<'n>) {
        let function = match v.kind() {
            RawKind::LookupFormula => Some(CalcFunction::Lookup),
            _ => v
                .field(FieldName::Function)
                .and_then(|f| CalcFunction::from_keyword(f.text(self.source))),
        };
        let Some(target) = v.field(FieldName::Target) else {
            self.unread(DeclRefKind::CalcFormulaSource, v, ctx);
            return;
        };
        let segments = self.segments(target);
        let detail = DeclRefDetail {
            function,
            ..DeclRefDetail::default()
        };
        self.push(
            DeclRefKind::CalcFormulaSource,
            RefTarget::Dotted {
                segments: segments.clone(),
            },
            detail.clone(),
            None,
            ctx,
            target,
        );
        for c in v.named_children() {
            if c.kind() == RawKind::WhereClause {
                self.where_rows(
                    c,
                    &segments,
                    (
                        DeclRefKind::CalcFormulaFilter,
                        DeclRefKind::CalcFormulaFilterValue,
                    ),
                    &detail,
                    ctx,
                );
            }
        }
    }

    /// Every `where` condition under `n`: the left side a field of the target, a
    /// `field(…)` value a field of the host table.
    fn where_rows<'n>(
        &mut self,
        n: RawNode<'n>,
        segments: &[Box<str>],
        kinds: (DeclRefKind, DeclRefKind),
        detail: &DeclRefDetail,
        ctx: Ctx<'n>,
    ) {
        for c in n.named_children() {
            match c.kind() {
                RawKind::WhereClause | RawKind::WhereConditions => {
                    self.where_rows(c, segments, kinds, detail, ctx);
                }
                RawKind::PreprocConditionalWhere => self.where_rows(
                    c,
                    segments,
                    kinds,
                    detail,
                    Ctx {
                        conditional: true,
                        ..ctx
                    },
                ),
                RawKind::WhereCondition => {
                    if let Some(x) = c.field(FieldName::Field) {
                        let field = self.text(x);
                        self.push(
                            kinds.0,
                            RefTarget::InTarget {
                                segments: segments.into(),
                                field,
                            },
                            detail.clone(),
                            None,
                            ctx,
                            x,
                        );
                    }
                    self.value_row(c, kinds.1, detail, ctx);
                }
                _ => {}
            }
        }
    }

    /// The `field(…)` value of a `where_condition` or `link_value` (`field(Y)`,
    /// `field(upperlimit(Y))`, `field(filter(Y))`, `field(upperlimit(filter(Y)))`):
    /// a row for `Y`, a field of the host table. `const(…)` and a literal
    /// `filter(…)` name no field.
    fn value_row<'n>(
        &mut self,
        cond: RawNode<'n>,
        kind: DeclRefKind,
        detail: &DeclRefDetail,
        ctx: Ctx<'n>,
    ) {
        let has = |k: RawKind| cond.named_children().any(|c| c.kind() == k);
        if !has(RawKind::FieldKeyword) {
            return;
        }
        let Some(y) = cond.field(FieldName::Value) else {
            return;
        };
        let form = match (has(RawKind::UpperlimitKeyword), has(RawKind::FilterKeyword)) {
            (false, false) => ValueForm::Field,
            (true, false) => ValueForm::Upperlimit,
            (false, true) => ValueForm::Filter,
            (true, true) => ValueForm::UpperlimitFilter,
        };
        let detail = DeclRefDetail {
            form: Some(form),
            ..detail.clone()
        };
        let target = if matches!(
            y.kind(),
            RawKind::Identifier | RawKind::QuotedIdentifier | RawKind::KeywordIdentifier
        ) {
            RefTarget::Host {
                field: self.text(y),
                bare: false,
            }
        } else {
            RefTarget::Unread { text: self.raw(y) }
        };
        self.push(kind, target, detail, None, ctx, y);
    }

    fn table_relation<'n>(&mut self, v: RawNode<'n>, ctx: Ctx<'n>) {
        // Per branch, in order: (condition, simple relation, conditional, the
        // `where` clauses an `#if` group adds after it, each with its flag).
        type Branch<'n> = (
            Option<RawNode<'n>>,
            RawNode<'n>,
            bool,
            Vec<(RawNode<'n>, bool)>,
        );
        let mut branches: Vec<Branch<'n>> = Vec::new();
        // `condition`: the `if (…)` whose `then` holds `n` (an `#if` group as
        // the `then` relation keeps it for each of its arms).
        fn walk<'n>(
            n: RawNode<'n>,
            cond: bool,
            condition: Option<RawNode<'n>>,
            out: &mut Vec<Branch<'n>>,
        ) {
            match n.kind() {
                RawKind::SimpleTableRelation => out.push((condition, n, cond, Vec::new())),
                // `T #if X where (…) #endif`: a `where` the group adds to the
                // branch before it (grammar `_table_relation_branch_content`).
                RawKind::WhereClause => {
                    if let Some(last) = out.last_mut() {
                        last.3.push((n, cond));
                    }
                }
                RawKind::IfTableRelation => {
                    let condition = n
                        .named_children()
                        .find(|c| c.kind() == RawKind::WhereConditions);
                    if let Some(then) = n.field(FieldName::ThenRelation) {
                        walk(then, cond, condition, out);
                    }
                    for c in n.named_children() {
                        let is_then = n
                            .field(FieldName::ThenRelation)
                            .is_some_and(|t| t.byte_range() == c.byte_range());
                        if c.kind() != RawKind::WhereConditions && !is_then {
                            walk(c, cond, None, out);
                        }
                    }
                }
                RawKind::PreprocConditionalTableRelation => {
                    for c in n.named_children() {
                        walk(c, true, condition, out);
                    }
                }
                RawKind::TableRelationValue
                | RawKind::TableRelationExpression
                | RawKind::ElseTableRelationFragment => {
                    for c in n.named_children() {
                        walk(c, cond, condition, out);
                    }
                }
                _ => {}
            }
        }
        walk(v, false, None, &mut branches);
        if branches.is_empty() {
            self.unread(DeclRefKind::TableRelationTarget, v, ctx);
            return;
        }
        let n = u32::try_from(branches.len()).unwrap_or(u32::MAX);
        for (k, (condition, simple, cond, trailing)) in branches.into_iter().enumerate() {
            let ctx = Ctx {
                conditional: ctx.conditional || cond,
                ..ctx
            };
            let k = u32::try_from(k).unwrap_or(u32::MAX) + 1;
            let detail = DeclRefDetail {
                branch: (n > 1 || condition.is_some()).then_some((k, n)),
                condition: condition.map(|c| self.raw(c)),
                ..DeclRefDetail::default()
            };
            let Some(target) = simple.field(FieldName::Target) else {
                self.unread(DeclRefKind::TableRelationTarget, simple, ctx);
                continue;
            };
            let segments = self.segments(target);
            self.push(
                DeclRefKind::TableRelationTarget,
                RefTarget::Dotted {
                    segments: segments.clone(),
                },
                detail.clone(),
                None,
                ctx,
                target,
            );
            if let Some(c) = condition {
                self.condition_rows(c, &detail, ctx);
            }
            let kinds = (
                DeclRefKind::TableRelationFilter,
                DeclRefKind::TableRelationFilterValue,
            );
            self.where_rows(simple, &segments, kinds, &detail, ctx);
            for (w, wcond) in trailing {
                let ctx = Ctx {
                    conditional: ctx.conditional || wcond,
                    ..ctx
                };
                // A clause's children are its `where_conditions`.
                self.where_rows(w, &segments, kinds, &detail, ctx);
            }
        }
    }

    /// The `C` of each `if (C = …)` condition: a field of the host table.
    fn condition_rows<'n>(&mut self, n: RawNode<'n>, detail: &DeclRefDetail, ctx: Ctx<'n>) {
        for c in n.named_children() {
            match c.kind() {
                RawKind::WhereCondition => {
                    if let Some(x) = c.field(FieldName::Field) {
                        let field = self.text(x);
                        self.push(
                            DeclRefKind::TableRelationCondition,
                            RefTarget::Host { field, bare: false },
                            detail.clone(),
                            None,
                            ctx,
                            x,
                        );
                    }
                }
                RawKind::PreprocConditionalWhere => self.condition_rows(
                    c,
                    detail,
                    Ctx {
                        conditional: true,
                        ..ctx
                    },
                ),
                _ => {}
            }
        }
    }

    fn links<'n>(&mut self, n: RawNode<'n>, link: LinkKind, ctx: Ctx<'n>) {
        let detail = DeclRefDetail {
            link: Some(link),
            ..DeclRefDetail::default()
        };
        for c in n.named_children() {
            match c.kind() {
                RawKind::LinkValue => {
                    if let Some(x) = c.field(FieldName::Field) {
                        let field = self.text(x);
                        let pages = self.linked_pages(ctx, x.byte_range());
                        self.push(
                            DeclRefKind::LinkFilter,
                            RefTarget::LinkedPage { pages, field },
                            detail.clone(),
                            None,
                            ctx,
                            x,
                        );
                    }
                    self.value_row(c, DeclRefKind::LinkValue, &detail, ctx);
                }
                RawKind::PreprocConditionalLinkValues => self.links(
                    c,
                    link,
                    Ctx {
                        conditional: true,
                        ..ctx
                    },
                ),
                _ => {}
            }
        }
    }

    /// The field accesses of a column's source expression. `top`: `e` is the whole
    /// expression; `in_call`: `e` is (inside) a call's argument or receiver.
    fn column<'n>(
        &mut self,
        e: RawNode<'n>,
        kind: DeclRefKind,
        top: bool,
        in_call: bool,
        ctx: Ctx<'n>,
    ) {
        let nested = if in_call {
            Via::InCallArgument
        } else {
            Via::InExpression
        };
        match e.kind() {
            // `#if` inside the expression: each arm's operands, in an arm.
            RawKind::PreprocConditionalArguments
            | RawKind::PreprocConditionalOperand
            | RawKind::PreprocConditionalExpressionTail
            | RawKind::PreprocConditionalListElements => {
                let ctx = Ctx {
                    conditional: true,
                    ..ctx
                };
                for c in structural_children(e) {
                    self.column(c, kind, top, in_call, ctx);
                }
            }
            RawKind::PreprocIf
            | RawKind::PreprocElse
            | RawKind::PreprocElif
            | RawKind::PreprocEndif => {}
            // A field named like a keyword (`field(B; Action)`) parses as a
            // `keyword_identifier`.
            RawKind::Identifier | RawKind::QuotedIdentifier | RawKind::KeywordIdentifier => {
                let field = self.text(e);
                if is_scope_word(&field) {
                    return;
                }
                let via = if top { Via::Bare } else { nested };
                self.push(
                    kind,
                    RefTarget::Host { field, bare: true },
                    DeclRefDetail::default(),
                    Some(via),
                    ctx,
                    e,
                );
            }
            RawKind::MemberExpression => {
                let (Some(obj), Some(mem)) =
                    (e.field(FieldName::Object), e.field(FieldName::Member))
                else {
                    return;
                };
                let is_name = |n: RawNode| {
                    matches!(n.kind(), RawKind::Identifier | RawKind::QuotedIdentifier)
                };
                // `(Rec).F`, `((V)).F`: the parentheses change nothing (review sol
                // r1, finding 3).
                let mut obj = obj;
                while obj.kind() == RawKind::ParenthesizedExpression {
                    match structural_children(obj).into_iter().next() {
                        Some(inner) => obj = inner,
                        None => break,
                    }
                }
                // `Recs[i, j].F`: field `F` of the array variable `Recs`; each
                // index is an expression of its own (review r1, finding 3).
                let array = (obj.kind() == RawKind::SubscriptExpression)
                    .then(|| obj.field(FieldName::Object))
                    .flatten()
                    .filter(|b| is_name(*b));
                let obj = match array {
                    Some(base) => {
                        for i in structural_children(obj) {
                            if i.byte_range() != base.byte_range() {
                                self.column(i, kind, false, in_call, ctx);
                            }
                        }
                        base
                    }
                    _ if is_name(obj) => obj,
                    _ => {
                        // `Rec.F.Member`, `X().F`: the receiver holds the field.
                        self.column(obj, kind, false, in_call, ctx);
                        return;
                    }
                };
                let on = self.text(obj);
                let field = self.text(mem);
                let (target, via) = if on.eq_fold_identifier("rec") || on.eq_fold_identifier("xrec")
                {
                    (
                        RefTarget::Host { field, bare: false },
                        if top { Via::Rec } else { nested },
                    )
                } else if is_scope_word(&on) {
                    return;
                } else {
                    (
                        RefTarget::Variable { var: on, field },
                        if top { Via::Variable } else { nested },
                    )
                };
                self.push(kind, target, DeclRefDetail::default(), Some(via), ctx, e);
            }
            RawKind::CallExpression => {
                // The callee itself is code; its receiver and arguments are not.
                if let Some(f) = e.field(FieldName::Function)
                    && f.kind() == RawKind::MemberExpression
                    && let Some(recv) = f.field(FieldName::Object)
                {
                    self.column(recv, kind, false, true, ctx);
                }
                if let Some(args) = e.field(FieldName::Arguments) {
                    for a in structural_children(args) {
                        self.column(a, kind, false, true, ctx);
                    }
                }
            }
            RawKind::ParenthesizedExpression
            | RawKind::AdditiveExpression
            | RawKind::MultiplicativeExpression
            | RawKind::ComparisonExpression
            | RawKind::LogicalExpression
            | RawKind::UnaryExpression
            | RawKind::TernaryExpression
            | RawKind::InExpression
            | RawKind::RangeExpression
            | RawKind::IsExpression
            | RawKind::AsExpression
            | RawKind::SubscriptExpression
            | RawKind::ListLiteral
            | RawKind::ArgumentList => {
                for c in structural_children(e) {
                    self.column(c, kind, false, in_call, ctx);
                }
            }
            // An enum literal, a `Database::"T"` reference, an `as` target type:
            // names, never a field.
            RawKind::QualifiedEnumValue
            | RawKind::DatabaseReference
            | RawKind::TypeSpecification => {}
            _ if !has_identifier(e) => {}
            _ => self.unread(kind, e, ctx),
        }
    }
}

/// Every build sets a non-empty property `name` among `nodes`: one outside
/// any `#if`, or an `#if` chain with an `#else` arm whose every arm (`#if`,
/// `#elif`, `#else`) sets one (nested chains read the same way), its value in
/// every build too. A chain without `#else` leaves the build that takes no arm
/// without it. With `at` (a link's text), only builds that hold the link
/// count: a chain with an arm holding it is read by that arm alone (review
/// Fable r7, finding 3). One rule for every property whose absence changes a
/// reading: a link's `RunObject`, a page's or request page's `SourceTable`
/// (review sol r9, finding 1).
fn every_build_sets(
    nodes: &[RawNode],
    source: &str,
    name: &str,
    at: Option<&std::ops::Range<usize>>,
) -> bool {
    nodes.iter().any(|&n| {
        if n.kind() == RawKind::Property {
            // A whole-value `#if` (`RunObject = #if X page P; #endif`) holds a
            // value in some builds only (review sol r8, finding 3).
            return !property_values(n, source, name).is_empty()
                && n.field(FieldName::Value).is_none_or(value_in_every_build);
        }
        if !is_preproc_wrapper(n) {
            return false;
        }
        let (arms, has_else) = preproc_arms(n);
        match arms.iter().find(|a| at.is_some_and(|at| arm_holds(a, at))) {
            Some(a) => every_build_sets(a, source, name, at),
            None => has_else && arms.iter().all(|a| every_build_sets(a, source, name, at)),
        }
    })
}

/// The non-empty values of property `name` among `nodes` that a build holding
/// the link (`at`) can take: in a chain with an arm holding the link, that
/// arm's only, as a sibling arm cannot coexist with it (review sol r7,
/// finding 2). Without `at`, every arm's.
pub(super) fn values_of(
    nodes: &[RawNode],
    source: &str,
    name: &str,
    at: Option<&std::ops::Range<usize>>,
    out: &mut Vec<String>,
) {
    for &n in nodes {
        if !is_preproc_wrapper(n) {
            // A property, or any other member (read as members always were).
            out.extend(property_values(n, source, name));
        } else {
            let (arms, _) = preproc_arms(n);
            match arms.iter().find(|a| at.is_some_and(|at| arm_holds(a, at))) {
                Some(a) => values_of(a, source, name, at, out),
                None => {
                    for a in &arms {
                        values_of(a, source, name, at, out);
                    }
                }
            }
        }
    }
}

/// A property value every build holds: a plain value; a whole-value `#if`
/// with an `#else` whose every arm holds one; a run of such groups with one
/// that does (their conditions are not read, so another group is not counted).
fn value_in_every_build(v: RawNode) -> bool {
    match v.kind() {
        RawKind::PreprocConditionalPropertyValue => {
            let (arms, has_else) = preproc_arms(v);
            has_else
                && arms.iter().all(|a| {
                    let vals = structural_children_of(a);
                    !vals.is_empty() && vals.into_iter().all(value_in_every_build)
                })
        }
        RawKind::PreprocConditionalPropertyValueSequence => v
            .children_by_field(FieldName::Value)
            .into_iter()
            .any(value_in_every_build),
        _ => true,
    }
}

/// An arm's nodes without comments and other trivia.
fn structural_children_of<'t>(arm: &[RawNode<'t>]) -> Vec<RawNode<'t>> {
    arm.iter()
        .copied()
        .filter(|c| crate::schema::class_of(c.kind()) != crate::schema::Class::Trivia)
        .collect()
}

/// The non-empty values of property `name` (folded) a member holds, every
/// arm's, raw (quotes and any namespace kept).
fn property_values(prop: RawNode, source: &str, name: &str) -> Vec<String> {
    let mut v = Vec::new();
    collect_properties(prop, source, false, &mut v);
    v.into_iter()
        .filter(|p| p.name == name && !p.value.is_empty())
        .map(|p| p.value.trim().to_string())
        .collect()
}

/// An `#if` chain's arms (`#if`, `#elif`, `#else`, in order) and whether it
/// has an `#else`.
fn preproc_arms(n: RawNode) -> (Vec<Vec<RawNode>>, bool) {
    let mut arms: Vec<Vec<RawNode>> = Vec::new();
    let mut has_else = false;
    for c in n.named_children() {
        match c.kind() {
            RawKind::PreprocIf | RawKind::PreprocElif => arms.push(Vec::new()),
            RawKind::PreprocElse => {
                has_else = true;
                arms.push(Vec::new());
            }
            RawKind::PreprocEndif => {}
            _ => {
                if let Some(a) = arms.last_mut() {
                    a.push(c);
                }
            }
        }
    }
    (arms, has_else)
}

/// Some node of the arm holds the link's text.
fn arm_holds(arm: &[RawNode], at: &std::ops::Range<usize>) -> bool {
    arm.iter().any(|c| {
        let r = c.byte_range();
        r.start <= at.start && at.end <= r.end
    })
}

fn has_identifier(n: RawNode) -> bool {
    matches!(
        n.kind(),
        RawKind::Identifier | RawKind::QuotedIdentifier | RawKind::KeywordIdentifier
    ) || n.named_children().any(has_identifier)
}
