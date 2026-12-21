//! ENG-312: the names an expression outside a routine may call (see
//! [`crate::ir::DeclaredCall`]). Syntax only: which routine a name means is the
//! engine's question.
//!
//! An expression is any node's `source` (a page field's, a report column's) and any
//! property's value, except the sources [`source_is_no_expression`] and the properties
//! [`NAMES_SOMETHING_ELSE`] name: a place nobody thought of is read, not missed.

use super::{
    consistent, ident_text, is_preproc_wrapper, origin_of, preproc_branches, structural_children,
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

/// The entries of one object, document order, every `#if` arm's.
pub(super) fn collect(node: RawNode, source: &str, ctx: &[(String, bool)]) -> Vec<DeclaredCall> {
    let mut w = Walk {
        source,
        out: Vec::new(),
    };
    w.walk(node, None, ctx);
    w.out
}

struct Walk<'s> {
    source: &'s str,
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
    fn walk(&mut self, node: RawNode, holder: Option<RawNode>, ctx: &[(String, bool)]) {
        if is_preproc_wrapper(node) {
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
            | RawKind::PreprocSplitTriggerPreamble => return,
            RawKind::Property => {
                self.property(n, holder, ctx);
                return;
            }
            _ => {}
        }
        let holder = n
            .field(FieldName::Name)
            .or_else(|| n.field(FieldName::Target))
            .or(holder);
        if !source_is_no_expression(n) {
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
        match e.kind() {
            // Names of a type, an enum value or an object, and an `#if` line's symbols.
            RawKind::TypeSpecification
            | RawKind::QualifiedEnumValue
            | RawKind::DatabaseReference
            | RawKind::PreprocIf
            | RawKind::PreprocElif
            | RawKind::PreprocElse
            | RawKind::PreprocEndif => {}
            RawKind::Identifier | RawKind::QuotedIdentifier | RawKind::KeywordIdentifier => {
                self.push(e, None, None, at);
            }
            RawKind::MemberExpression => self.callee(e, None, at),
            RawKind::CallExpression => {
                let args = e.field(FieldName::Arguments);
                let count = args.map_or(0, |a| structural_children(a).len());
                if let Some(f) = e.field(FieldName::Function) {
                    self.callee(f, Some(count), at);
                }
                if let Some(a) = args {
                    self.expression(a, at);
                }
            }
            _ => {
                for c in e.named_children() {
                    self.expression(c, at);
                }
            }
        }
    }

    fn callee(&mut self, f: RawNode, args: Option<usize>, at: Place<'_>) {
        match f.kind() {
            RawKind::MemberExpression => {
                let receiver = f.field(FieldName::Object);
                if let Some(m) = f.field(FieldName::Member) {
                    self.push(m, receiver, args, at);
                }
                if let Some(r) = receiver {
                    self.expression(r, at);
                }
            }
            RawKind::Identifier | RawKind::QuotedIdentifier | RawKind::KeywordIdentifier => {
                self.push(f, None, args, at);
            }
            _ => self.expression(f, at),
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
