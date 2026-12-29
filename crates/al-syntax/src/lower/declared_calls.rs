//! ENG-312: the names an expression outside a routine may call (see
//! [`crate::ir::DeclaredCall`]). Syntax only: which routine a name means is the
//! engine's question.
//!
//! An expression is any node's `source` (a page field's, a report column's) and any
//! property's value, except the sources [`source_is_no_expression`] and the properties
//! [`NAMES_SOMETHING_ELSE`] name: a place nobody thought of is read, not missed.

use super::{
    binary_op, consistent, has_member_arms, holds_preproc, ident_text, origin_of, preproc_branches,
    structural_children,
};
use crate::casing::IdentifierFoldExt;
use crate::ir::{DeclaredCall, PreprocSymbols};
use crate::raw::{FieldName, RawKind, RawNode};

/// Properties whose value holds names that are never a call: enum members, fields,
/// objects, controls, permissions. Sorted. From the compiler's own property table
/// (`tree-sitter-al/tools/alc_facts/property-hosts.tsv`), which
/// `every_compiler_property_is_classified` reads again.
pub(super) const NAMES_SOMETHING_ELSE: &[&str] = &[
    "access",
    "accessbypermission",
    "allowincustomizations",
    "applicationarea",
    "blanknumbers",
    "calcfields",
    "calcformula",
    "cardpageid",
    "columnfilter",
    "columnstoreindex",
    "compressiontype",
    "cuegrouplayout",
    "culture",
    "customactiontype",
    "customizations",
    "dataaccessintent",
    "datacaptionfields",
    "dataclassification",
    "dataitemlink",
    "dataitemlinkreference",
    "dataitemtablefilter",
    "dataitemtableview",
    "defaultheaderfooterpart",
    "defaultimplementation",
    "defaultlayout",
    "defaultrenderinglayout",
    "defaultthemepart",
    "direction",
    "drilldownpageid",
    "encoding",
    "eventsubscriberinstance",
    "excludedpermissionsets",
    "extendeddatatype",
    "externalaccess",
    "fieldclass",
    "fieldvalidate",
    "fileuploadaction",
    "fileuploadrowaction",
    "filters",
    "format",
    "formatevaluate",
    "freezecolumn",
    "gesture",
    "gridlayout",
    "headerfooterpart",
    "image",
    "implementation",
    "importance",
    "includedfields",
    "includedpermissionsets",
    "indentationcontrols",
    "inherententitlements",
    "inherentpermissions",
    "initvalue",
    "linkfields",
    "linktable",
    "lookuppageid",
    "masktype",
    "maxoccurs",
    "maxvalue",
    "method",
    "minoccurs",
    "minvalue",
    "movedfrom",
    "movedto",
    "multiplicity",
    "namespaces",
    "navigationpageid",
    "objectentitlements",
    "obsoletestate",
    "occurrence",
    "odatakeyfields",
    "optionmembers",
    "optionordinalvalues",
    "orderby",
    "pagetype",
    "papersourcedefaultpage",
    "papersourcefirstpage",
    "papersourcelastpage",
    "pdffontembedding",
    "permissions",
    "previewmode",
    "promotedcategory",
    "promptmode",
    "provider",
    "publickeytoken",
    "querytype",
    "readstate",
    "requestfilterfields",
    "requiredtestisolation",
    "rolecenter",
    "roletype",
    "runobject",
    "runpagelink",
    "runpagemode",
    "runpageview",
    "scope",
    "shortcutkey",
    "showas",
    "sourcetable",
    "sourcetableview",
    "sqldatatype",
    "sqlindex",
    "sqljointype",
    "style",
    "subpagelink",
    "subpageview",
    "subtype",
    "sumindexfields",
    "tableno",
    "tablerelation",
    "tabletype",
    "testhandlers",
    "testhttprequestpolicy",
    "testisolation",
    "testpermissions",
    "testtype",
    "textencoding",
    "texttype",
    "themepart",
    "transactiontype",
    "treeinitialstate",
    "type",
    "unknownvalueimplementation",
    "updatepropagation",
    "usagecategory",
    "valuesallowed",
    "version",
    "wordmergedataitem",
    "xmlversionno",
];

/// The entries of one object, document order, every `#if` arm's. `expressions`: also those outside its
/// routines; without it only what [`Walk::code`] finds. And
/// [`crate::ir::ObjectDecl::expression_divides`].
pub(super) fn collect(
    node: RawNode,
    source: &str,
    ctx: &[(String, bool)],
    expressions: bool,
) -> (Vec<DeclaredCall>, bool) {
    let mut w = Walk {
        source,
        expressions,
        divides: false,
        out: Vec::new(),
    };
    if expressions || w.may_lose_a_name(node) {
        w.walk(node, None, ctx);
    }
    (w.out, w.divides)
}

/// Whether `e` divides by something other than a written number that isn't 0, or by one that an `#if` may
/// change (`7 / #if X N + #endif 2`).
fn divides(e: RawNode, source: &str) -> bool {
    use crate::ir::BinaryOp::{Div, IntDiv, Mod};
    match e.kind() {
        RawKind::MultiplicativeExpression => {
            if !matches!(binary_op(e, source), Div | IntDiv | Mod) {
                return false;
            }
            if holds_preproc(e) {
                return true;
            }
        }
        // `7 #if X / N #endif`: the operators stand beside the operands.
        RawKind::PreprocConditionalExpressionTail
        | RawKind::PreprocConditionalOperand
        | RawKind::PreprocOperandPrefix => {
            let operators = e.children_by_field(FieldName::Operator);
            return operators.iter().any(|o| {
                let op = o.text(source).to_ascii_lowercase();
                ["/", "div", "mod"].contains(&op.as_str())
            });
        }
        _ => return false,
    }
    let mut divisor = e.field(FieldName::Right);
    while let Some(d) = divisor {
        divisor = match d.kind() {
            RawKind::ParenthesizedExpression => structural_children(d).into_iter().next(),
            RawKind::UnaryExpression => d.field(FieldName::Operand),
            RawKind::Integer | RawKind::Decimal | RawKind::BigintegerLiteral => {
                return !d.text(source).contains(|c| matches!(c, '1'..='9'));
            }
            _ => return true,
        };
    }
    true
}

/// Every name in the code of the object `node` ([`DeclaredCall::IN_BODY`]).
pub(super) fn body_names(node: RawNode, source: &str, ctx: &[(String, bool)]) -> Vec<DeclaredCall> {
    let mut w = Walk {
        source,
        expressions: false,
        divides: false,
        out: Vec::new(),
    };
    let at = Place {
        holder: "",
        property: DeclaredCall::IN_BODY,
        build: ctx,
    };
    let mut stack = vec![node];
    while let Some(n) = stack.pop() {
        match n.kind() {
            RawKind::CodeBlock
            | RawKind::PreprocSplitProcedure
            | RawKind::PreprocSplitProcedurePreamble
            | RawKind::PreprocSplitProcedureBody
            | RawKind::PreprocSplitCompleteBody
            | RawKind::PreprocSplitTriggerPreamble => w.expression(n, at),
            _ => stack.extend(n.named_children()),
        }
    }
    // Once per name: the place says nothing, and an edit that repeats a name changes nothing here.
    let folded = |s: &str| s.fold_identifier();
    w.out
        .sort_by_cached_key(|c| (folded(&c.name), c.receiver.as_deref().map(folded), c.args));
    w.out
        .dedup_by_key(|c| (folded(&c.name), c.receiver.as_deref().map(folded), c.args));
    w.out
}

/// Whether `text` may hold an array index after a comma (`M[1, F()]`). Never a wrong `false`: anything
/// that could hide the comma or the `]` counts too.
fn may_index_twice(text: &str) -> bool {
    text.match_indices('[').any(|(at, _)| {
        let rest = &text.as_bytes()[at + 1..];
        !matches!(rest.iter().find(|b| b",]['\"/#".contains(b)), Some(b']'))
    })
}

struct Walk<'s> {
    source: &'s str,
    expressions: bool,
    /// An expression outside the routines [`divides`].
    divides: bool,
    out: Vec<DeclaredCall>,
}

/// Where an expression stands: the member that holds it, the property (empty for a
/// `source`) and the build.
#[derive(Clone, Copy)]
struct Place<'p> {
    holder: &'p str,
    property: &'p str,
    build: &'p [(String, bool)],
}

impl Walk<'_> {
    /// Whether [`Self::code`] may find something in `node`.
    fn may_lose_a_name(&self, node: RawNode) -> bool {
        holds_preproc(node) || may_index_twice(node.text(self.source))
    }

    fn walk(&mut self, node: RawNode, holder: Option<RawNode>, ctx: &[(String, bool)]) {
        if has_member_arms(node) {
            for (syms, live, items) in preproc_branches(node, self.source, ctx) {
                // An arm the object's own `#if` rules out is in no build.
                if let Some(ctx) = consistent(ctx, &syms).filter(|_| live) {
                    for c in items {
                        self.member(c, holder, &ctx);
                    }
                }
            }
            return;
        }
        for c in node.named_children() {
            self.member(c, holder, ctx);
        }
    }

    fn member(&mut self, n: RawNode, holder: Option<RawNode>, ctx: &[(String, bool)]) {
        match n.kind() {
            // Code: its calls are call sites of a routine.
            RawKind::CodeBlock
            | RawKind::VarSection
            | RawKind::Procedure
            | RawKind::TriggerDeclaration
            | RawKind::InterfaceProcedure
            | RawKind::PreprocSplitProcedure
            | RawKind::PreprocSplitProcedurePreamble
            | RawKind::PreprocSplitTriggerPreamble => {
                self.code(n, ctx);
                return;
            }
            RawKind::Property => {
                if self.expressions {
                    self.property(n, holder, ctx);
                }
                return;
            }
            _ => {}
        }
        let holder = n
            .field(FieldName::Name)
            .or_else(|| n.field(FieldName::Target))
            .or(holder);
        if self.expressions && !source_is_no_expression(n) {
            let name = holder
                .map(|h| ident_text(h, self.source))
                .unwrap_or_default();
            for s in n.children_by_field(FieldName::Source) {
                self.expression(
                    s,
                    Place {
                        holder: &name,
                        property: "",
                        build: ctx,
                    },
                );
            }
        }
        self.walk(n, holder, ctx);
    }

    /// ENG-581: the names in every `#if` inside an expression of a routine's code of which the lowerer
    /// reads one arm or none: a call in another arm is no call site. And the two names it loses where an
    /// `#if` splits a statement: a call's in another arm (`#if A F(1, #else G(1, #endif 2)`), and a
    /// condition's without parentheses (`#if A if F then #else if G and H then #endif`). And the names in
    /// an array's second and later index, which the body does not hold.
    fn code(&mut self, routine: RawNode, ctx: &[(String, bool)]) {
        if !self.may_lose_a_name(routine) {
            return;
        }
        let at = Place {
            holder: "",
            property: DeclaredCall::IN_CODE,
            build: ctx,
        };
        let mut stack = vec![routine];
        while let Some(n) = stack.pop() {
            let children: Vec<_> = n.named_children().collect();
            match n.kind() {
                RawKind::PreprocConditionalOperand
                | RawKind::PreprocConditionalExpressionTail
                | RawKind::PreprocOperandPrefix
                | RawKind::PreprocConditionalCasePatterns
                | RawKind::PreprocConditionalListElements
                | RawKind::PreprocSplitParenClose => {
                    self.expression(n, at);
                    continue;
                }
                RawKind::SubscriptExpression => {
                    let read = [FieldName::Object, FieldName::Index]
                        .map(|f| n.field(f).map(|c| c.byte_range()));
                    for c in &children {
                        if !read.contains(&Some(c.byte_range())) {
                            self.expression(*c, at);
                        }
                    }
                }
                RawKind::PreprocSplitCallStatement => {
                    for (i, c) in children.iter().enumerate() {
                        if matches!(
                            c.kind(),
                            RawKind::PreprocIf | RawKind::PreprocElif | RawKind::PreprocElse
                        ) && let Some(callee) = children[i + 1..].iter().find(|c| {
                            !matches!(
                                c.kind(),
                                RawKind::Comment
                                    | RawKind::MultilineComment
                                    | RawKind::Pragma
                                    | RawKind::PreprocRegion
                                    | RawKind::PreprocEndregion
                            )
                        }) {
                            // How many arguments does not matter here, only that it has some.
                            self.callee(*callee, Some(1), at, &mut Vec::new());
                        }
                    }
                }
                RawKind::PreprocSplitIfStatement
                | RawKind::PreprocGuardedStatement
                | RawKind::PreprocSplitIfElseStatement
                | RawKind::PreprocSplitIfThenBegin
                | RawKind::PreprocSplitIfBeginAsymmetric
                | RawKind::PreprocSplitIfThenBeginElseShared
                | RawKind::PreprocSplitIfBeginElse
                | RawKind::PreprocSplitOpenStatement
                | RawKind::PreprocSplitCaseStatementEnd => {
                    for c in &children {
                        if matches!(
                            c.kind(),
                            RawKind::Identifier
                                | RawKind::QuotedIdentifier
                                | RawKind::KeywordIdentifier
                                | RawKind::UnaryExpression
                                | RawKind::ParenthesizedExpression
                                | RawKind::LogicalExpression
                                | RawKind::ComparisonExpression
                                | RawKind::InExpression
                                | RawKind::AdditiveExpression
                                | RawKind::MultiplicativeExpression
                                | RawKind::TernaryExpression
                                | RawKind::IsExpression
                                | RawKind::AsExpression
                        ) {
                            self.expression(*c, at);
                        }
                    }
                }
                _ => {}
            }
            stack.extend(children.into_iter().rev());
        }
    }

    fn property(&mut self, p: RawNode, holder: Option<RawNode>, ctx: &[(String, bool)]) {
        let Some(name) = p.field(FieldName::Name) else {
            return;
        };
        let name = name.text(self.source).trim().fold_identifier();
        if NAMES_SOMETHING_ELSE.binary_search(&name.as_str()).is_ok() {
            return;
        }
        let holder = holder
            .map(|h| ident_text(h, self.source))
            .unwrap_or_default();
        for v in p.children_by_field(FieldName::Value) {
            self.expression(
                v,
                Place {
                    holder: &holder,
                    property: &name,
                    build: ctx,
                },
            );
        }
    }

    /// Every name in `e` that may be a call, its receivers and arguments too.
    fn expression(&mut self, e: RawNode, at: Place<'_>) {
        // No recursion: `1 + 1 + …` is as deep as it is long.
        let outside = ![DeclaredCall::IN_CODE, DeclaredCall::IN_BODY].contains(&at.property);
        let mut todo = vec![e];
        while let Some(e) = todo.pop() {
            self.divides |= outside && divides(e, self.source);
            match e.kind() {
                // Names of a type or an object, and an `#if` line's symbols.
                RawKind::TypeSpecification
                | RawKind::DatabaseReference
                | RawKind::PreprocIf
                | RawKind::PreprocElif
                | RawKind::PreprocElse
                | RawKind::PreprocEndif => {}
                // An enum's or a field's name, but `F()::Value` calls. ENG-1186: and in a body of which the
                // base is not known any name there may (`GetLine().Type::Item`).
                RawKind::QualifiedEnumValue => {
                    let mut of = e.field(FieldName::EnumType);
                    // ENG-1226: elsewhere only what the names stand on (`GetLine()`).
                    while let Some(m) = of.filter(|t| {
                        at.property != DeclaredCall::IN_BODY
                            && t.kind() == RawKind::MemberExpression
                    }) {
                        of = m.field(FieldName::Object);
                    }
                    todo.extend(of.filter(|t| {
                        at.property == DeclaredCall::IN_BODY
                            || matches!(
                                t.kind(),
                                RawKind::CallExpression
                                    | RawKind::SubscriptExpression
                                    | RawKind::QualifiedEnumValue
                            )
                    }));
                }
                RawKind::Identifier | RawKind::QuotedIdentifier | RawKind::KeywordIdentifier => {
                    self.push(e, None, None, at);
                }
                RawKind::MemberExpression => self.callee(e, None, at, &mut todo),
                RawKind::CallExpression => {
                    let args = e.field(FieldName::Arguments);
                    let count = args.map_or(0, |a| structural_children(a).len());
                    todo.extend(args);
                    if let Some(f) = e.field(FieldName::Function) {
                        self.callee(f, Some(count), at, &mut todo);
                    }
                }
                _ => {
                    let children: Vec<_> = e.named_children().collect();
                    todo.extend(children.into_iter().rev());
                }
            }
        }
    }

    /// Its receiver, or a callee that is no name, goes to `todo`.
    fn callee<'t>(
        &mut self,
        f: RawNode<'t>,
        args: Option<usize>,
        at: Place<'_>,
        todo: &mut Vec<RawNode<'t>>,
    ) {
        match f.kind() {
            RawKind::MemberExpression => {
                let receiver = f.field(FieldName::Object);
                if let Some(m) = f.field(FieldName::Member) {
                    self.push(m, receiver, args, at);
                }
                todo.extend(receiver);
            }
            RawKind::Identifier | RawKind::QuotedIdentifier | RawKind::KeywordIdentifier => {
                self.push(f, None, args, at);
            }
            _ => todo.push(f),
        }
    }

    fn push(
        &mut self,
        name: RawNode,
        receiver: Option<RawNode>,
        args: Option<usize>,
        at: Place<'_>,
    ) {
        self.out.push(DeclaredCall {
            name: ident_text(name, self.source).into(),
            receiver: receiver.map(|r| {
                // `(Rec).F`: the parentheses change nothing.
                let mut r = r;
                while r.kind() == RawKind::ParenthesizedExpression {
                    match structural_children(r).into_iter().next() {
                        Some(inner) => r = inner,
                        None => break,
                    }
                }
                r.text(self.source).trim().into()
            }),
            args: args.map(|n| n.min(u16::MAX as usize) as u16),
            holder: at.holder.into(),
            property: at.property.into(),
            build: PreprocSymbols::from(at.build),
            origin: origin_of(name),
        });
    }
}

/// `n`'s `source` names a page or a control add-in, or (an XmlPort's) a table or a
/// field: alc 18.0.41 refuses a procedure there (AL0295).
fn source_is_no_expression(n: RawNode) -> bool {
    matches!(
        n.kind(),
        RawKind::PartSection
            | RawKind::SystempartSection
            | RawKind::ChartpartSection
            | RawKind::UsercontrolSection
            | RawKind::PreprocSplitPart
            | RawKind::XmlportElement
            | RawKind::XmlportAttribute
    )
}
