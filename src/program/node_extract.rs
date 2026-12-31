//! Extract object + routine nodes from one parsed `AlFile`.

use al_syntax::IdentifierFoldExt;
use al_syntax::ir::{AlFile, ObjectKind, Param, ParseStatus, RoutineKind};
use serde::{Deserialize, Serialize};

use crate::engine::deps::symbol_reference::SubtypeTag;
use crate::program::node::{AppRef, ObjKey, ObjectNodeId, RoutineNodeId, SharedStr};
use crate::program::resolve::edge::{AbiEventKind, AbiRoutineKind};
use crate::program::resolve::event::{
    ParsedSubscriberArgs, PublisherKind, is_event_publisher, publisher_include_sender,
    publisher_isolated, read_event_subscriber_instance, read_event_subscriber_ir,
};
use crate::program::resolve::receiver::unquote_identifier;
use crate::program::sig_fp::source_routine_node_id;
use crate::program::str_pool::{ShareStrings, StrPool};
use crate::snapshot::TrustTier;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Access {
    Public,
    Local,
    Internal,
    Protected,
    /// ENG-1178: the builds differ (`#if` arms); the narrowest any of them gives. Who may call
    /// the routine reads it as public; a build may hide it from where the narrowest is not
    /// visible.
    Varies(Narrowest),
}

/// The narrowest access a build gives a routine whose builds differ ([`Access::Varies`]).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Narrowest {
    Local,
    Internal,
    Protected,
}

impl From<Narrowest> for Access {
    fn from(n: Narrowest) -> Access {
        match n {
            Narrowest::Local => Access::Local,
            Narrowest::Internal => Access::Internal,
            Narrowest::Protected => Access::Protected,
        }
    }
}

impl Access {
    fn from_modifier(m: Option<&str>) -> Access {
        match m.map(str::to_ascii_lowercase).as_deref() {
            Some("local") => Access::Local,
            Some("internal") => Access::Internal,
            Some("protected") => Access::Protected,
            // `RoutineDecl::access_modifier` of an `#if` around the word.
            Some("varies local") => Access::Varies(Narrowest::Local),
            Some("varies internal") => Access::Varies(Narrowest::Internal),
            Some("varies protected") => Access::Varies(Narrowest::Protected),
            _ => Access::Public,
        }
    }

    /// ENG-1178: the access of one routine declared once per `#if` arm, each with its own.
    /// Neither `internal` nor `protected` is the narrower: beside each other they count as
    /// `local`.
    pub(crate) fn of_arms(arms: &[Access]) -> Access {
        if arms.iter().all(|a| *a == arms[0]) {
            return arms.first().copied().unwrap_or(Access::Public);
        }
        let has = |n: Narrowest| {
            arms.iter()
                .any(|a| *a == Access::from(n) || *a == Access::Varies(n))
        };
        let (internal, protected) = (has(Narrowest::Internal), has(Narrowest::Protected));
        Access::Varies(if has(Narrowest::Local) || (internal && protected) {
            Narrowest::Local
        } else if internal {
            Narrowest::Internal
        } else {
            Narrowest::Protected
        })
    }

    /// ENG-631: a field's access from `workspace::access_of`'s text; `None` when it names
    /// several (builds differ). ENG-977: `None` too when `moved` ([`Access::is_moved`]).
    pub(crate) fn of_field(text: Option<&str>, moved: bool) -> Option<Access> {
        match text {
            _ if moved => None,
            Some(several) if several.contains(',') => None,
            one => Some(Access::from_modifier(one)),
        }
    }

    /// ENG-977: whether a field's `ObsoleteState` text says that it moved to another app. alc
    /// (18.1.43, 30.0.47) goes past such a field for a bare name; it takes a `Removed`,
    /// `Pending` or `PendingMove` one.
    pub(crate) fn is_moved(obsolete_state: &str) -> bool {
        obsolete_state.trim().eq_fold_identifier("moved")
    }
}

/// A losslessly-typed reference to another AL object as written in an object
/// property (`SourceTable`, `TableNo`) or a page-control target: either a
/// numeric AL object id or a name. Kept distinct from a plain `String` so a
/// numeric reference (`SourceTable = 36`) is never confused with a
/// digit-only name, and so [`ResolveIndex::resolve_object_ref`] can dispatch
/// each shape to the correct index without re-parsing.
///
/// [`ResolveIndex::resolve_object_ref`]: crate::program::resolve::index::ResolveIndex::resolve_object_ref
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ObjectRef {
    /// A name reference. `raw` preserves the as-written (unquoted) text for
    /// display; `normalized_lc` is the lowercased form used for matching.
    /// Plain `String`s, not [`SharedStr`] (S10.2): the resolver builds a
    /// transient `ObjectRef` per lookup, and the stored ones total 0.24 MiB on
    /// CG, so sharing would cost an allocation per lookup to save almost nothing.
    Name {
        raw: String,
        normalized_lc: String,
        /// The namespace written before the name, its parts unquoted; `None`: none is written, or
        /// the place that made this reference doesn't keep it (a page control and
        /// `impact_graph::facts` do).
        namespace: Option<String>,
    },
    /// A numeric AL object id reference.
    Id(i64),
}

/// The kind of one Page/PageExtension layout control, from its raw grammar
/// section keyword (`part` / `systempart` / `usercontrol`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PageControlKind {
    Part,
    SystemPart,
    UserControl,
    /// Not a control: a page extension's layout `modify(<name_lc>)` that writes `Visible`,
    /// so a `Visible = false` part of that name may be shown (ENG-828). Its `target` is
    /// empty; a lookup of a control by name skips it.
    VisibleOverride,
}

/// One `part` / `systempart` / `usercontrol` layout control on a
/// Page/PageExtension, in document order. Consumed by Task 7's Step 0 in
/// `infer_receiver_type` to resolve `CurrPage.<part>.Page` subpage-instance
/// receivers (beyond-1B.3b).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageControlNode {
    pub name_lc: SharedStr,
    pub kind: PageControlKind,
    pub target: ObjectRef,
    /// `Visible = false` in every build: BC runs none of the part's triggers
    /// (ENG-828); a `CurrPage.<part>` call still reaches its page.
    pub hidden: bool,
}

/// One report `dataitem(Name; "Source Table")` declaration — Report /
/// ReportExtension only, document order (dataitem-receivers plan, Task 1).
/// Mirrors [`PageControlNode`]: `name_lc` is the lowercased UNQUOTED dataitem
/// name (`al_syntax::ir::ObjectDecl.dataitems` is already
/// outer-quote-stripped, `ident_text`); `source_table` is the RAW `ObjectRef`
/// parsed exactly like `SourceTable`/`TableNo` — resolved lazily via
/// [`crate::program::resolve::receiver::resolve_source_table_ref`] at the
/// same fail-closed call sites Page/PageExtension/Codeunit already use, never
/// pre-resolved here (keeps `ObjectNode` topology-independent, matching every
/// other `*Ref` field on this struct).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataitemNode {
    pub name_lc: SharedStr,
    pub name: SharedStr,
    pub source_table: ObjectRef,
}

/// What the platform itself reads and writes when a report, XmlPort or query runs
/// (B6, engine limits L20): its dataset items, and for an XmlPort the directions its
/// `Direction` property allows. Empty for every other kind and for a symbol-only
/// object (the symbol data has no dataset; see [`Self::known`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatasetNode {
    /// `true` when the items were read from source: a symbol-only object's
    /// dataset is not known, which is not the same as empty.
    pub known: bool,
    pub items: Vec<DatasetItemNode>,
    /// XmlPort only: a `Run` may import (`Direction` is `Import` or `Both`, the
    /// default, in some build).
    pub may_import: bool,
    /// XmlPort only: a `Run` may export (`Direction` is `Export` or `Both`).
    pub may_export: bool,
    /// ENG-19 (engine limits L20): Report only: `UseRequestPage = false` in
    /// every build, so a run shows no request page (and none can be
    /// cancelled). `false` (the default, also for a symbol-only report and an
    /// older pack) means the page may show.
    #[serde(default)]
    pub request_page_hidden: bool,
}

impl DatasetNode {
    /// Merge another declaration of the same object, which no build compiles
    /// together with this one (two `#if` arms, or two files; engine limits B2):
    /// a direction either allows is allowed, an item only one declares is kept,
    /// and an item both declare keeps a property only where they agree (`None`
    /// otherwise, as for `#if` arms inside one item).
    pub fn merge(&mut self, other: DatasetNode) {
        self.known &= other.known;
        self.may_import |= other.may_import;
        self.may_export |= other.may_export;
        // Hidden only when every declaration hides it.
        self.request_page_hidden &= other.request_page_hidden;
        for item in other.items {
            let same = self.items.iter_mut().find(|k| {
                k.kind == item.kind
                    && k.name.eq_fold_identifier(&item.name)
                    && k.source_table == item.source_table
            });
            match same {
                Some(k) => {
                    let agree = |a: &mut Option<bool>, b: Option<bool>| {
                        if *a != b {
                            *a = None;
                        }
                    };
                    agree(&mut k.use_temporary, item.use_temporary);
                    agree(&mut k.auto_save, item.auto_save);
                    agree(&mut k.auto_update, item.auto_update);
                    agree(&mut k.auto_replace, item.auto_replace);
                }
                None => self.items.push(item),
            }
        }
    }
}

/// One item of a [`DatasetNode`] (`al_syntax::ir::DatasetItemDecl`, its table
/// parsed like `SourceTable`). Each property is `None` when builds disagree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatasetItemNode {
    pub kind: DatasetItemKind,
    pub name: SharedStr,
    pub source_table: ObjectRef,
    pub use_temporary: Option<bool>,
    pub auto_save: Option<bool>,
    pub auto_update: Option<bool>,
    pub auto_replace: Option<bool>,
}

/// [`al_syntax::ir::DatasetItemKind`], serializable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DatasetItemKind {
    ReportDataitem,
    XmlPortTableElement,
    QueryDataitem,
}

/// Whether two declared type texts name the same type as AL reads them, token by token: a word
/// (letters, digits, `_`), a quoted name (its text, `""` read as `"`), or one other character;
/// whitespace only separates. Words and names compare case-folded, so `Record Customer` =
/// `record "Customer"`, but `Option "A,B",M` is not `Option A,B,M`, `Record "A temporary"` is
/// not `Record A temporary`, and `"A""B"` is not `AB` (Fable r3, sol r2 on ENG-493).
pub(crate) fn same_type_text(a: &str, b: &str) -> bool {
    fn tokens(s: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut it = s.chars().peekable();
        while let Some(c) = it.next() {
            if c.is_whitespace() {
                continue;
            }
            let mut t = String::new();
            if c == '"' {
                while let Some(q) = it.next() {
                    if q == '"' {
                        if it.peek() == Some(&'"') {
                            it.next();
                        } else {
                            break;
                        }
                    }
                    t.push(q);
                }
                // A quoted name that is not one plain word never equals a word or a sign.
                if t.is_empty() || !t.chars().all(|w| w.is_alphanumeric() || w == '_') {
                    t.insert(0, '"');
                }
            } else if c.is_alphanumeric() || c == '_' {
                t.push(c);
                while let Some(&w) = it.peek().filter(|w| w.is_alphanumeric() || **w == '_') {
                    t.push(w);
                    it.next();
                }
            } else {
                t.push(c);
            }
            out.push(t.fold_identifier());
        }
        out
    }
    tokens(a) == tokens(b)
}

/// The [`DatasetNode`] of a source object.
fn dataset_of(obj: &al_syntax::ir::ObjectDecl) -> DatasetNode {
    use al_syntax::ir::DatasetItemKind as K;
    let items = obj
        .dataset_items
        .iter()
        .map(|d| DatasetItemNode {
            kind: match d.kind {
                K::ReportDataitem => DatasetItemKind::ReportDataitem,
                K::XmlPortTableElement => DatasetItemKind::XmlPortTableElement,
                K::QueryDataitem => DatasetItemKind::QueryDataitem,
            },
            name: d.name.as_str().into(),
            source_table: parse_object_ref_value(&d.table).0,
            use_temporary: d.use_temporary,
            auto_save: d.auto_save,
            auto_update: d.auto_update,
            auto_replace: d.auto_replace,
        })
        .collect();
    // `Direction`, one entry per `#if` arm; not written is `Both` (Learn,
    // "Direction property"). A value we do not know allows both. An entry only
    // some builds have (`ObjectProperty::conditional`, engine limits B2, B6
    // round 2) leaves the default possible too: a build that skips its arm
    // runs `Both`.
    let (mut may_import, mut may_export) = (false, false);
    let mut every_build_writes = false;
    for p in obj.properties.iter().filter(|p| p.name == "direction") {
        every_build_writes |= !p.conditional;
        match p.value.trim().to_ascii_lowercase().as_str() {
            "import" => may_import = true,
            "export" => may_export = true,
            _ => (may_import, may_export) = (true, true),
        }
    }
    if !every_build_writes {
        (may_import, may_export) = (true, true);
    }
    // ENG-19: `UseRequestPage` (default `true`): hidden only when every build
    // writes `false` (an entry in one `#if` arm alone leaves the default
    // possible, as for `Direction`).
    let use_request_page: Vec<_> = obj
        .properties
        .iter()
        .filter(|p| p.name == "userequestpage")
        .collect();
    let request_page_hidden = obj.kind == al_syntax::ir::ObjectKind::Report
        && !use_request_page.is_empty()
        && use_request_page
            .iter()
            .all(|p| !p.conditional && p.value.trim().eq_ignore_ascii_case("false"));
    DatasetNode {
        known: true,
        items,
        may_import: may_import && obj.kind == al_syntax::ir::ObjectKind::XmlPort,
        may_export: may_export && obj.kind == al_syntax::ir::ObjectKind::XmlPort,
        request_page_hidden,
    }
}

/// One query column (Query only, S9.0e): `column(Name; "Field")`, which has its source
/// field's type. `source_table` is its enclosing dataitem's table; `field_lc` the
/// lowercased, unquoted source field name, empty for a column with a `Method`, whose type
/// is not modelled. `conditional` (ENG-682): only some builds have the column, or (ENG-1034) its
/// file has a parse error, so some build may lack it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueryColumnNode {
    pub name_lc: SharedStr,
    pub source_table: ObjectRef,
    pub field_lc: SharedStr,
    pub conditional: bool,
}

/// One table field surface entry (Table / TableExtension only) — Task 3
/// (record-field chains). `name_lc` is the lowercased, UNQUOTED field name
/// (mirrors [`RoutineNode`]'s `name_lc`/`RoutineNodeId::name_lc` convention —
/// both a quoted (`"Error Message"`) and unquoted (`BlobField`) AL member
/// reference normalize to the SAME lowercased text at the consumption site,
/// see `receiver::infer_compound_member_receiver`'s `member_lc`). `type_text`
/// is the RAW declared type text, verbatim (`"Blob"`, `"Enum \"Doc
/// Status\""`, `"Integer"`, …) — deliberately UNCLASSIFIED here: the consumer
/// (`ResolveIndex::field_in_table` → `receiver::classify_type_text`) is the
/// single place that turns text into a [`crate::program::resolve::receiver::ParsedType`],
/// so a field's type is classified via the SAME strict logic every other
/// declared type (param/local/return) goes through — never a separate,
/// possibly-diverging path (e.g. `FieldDecl::is_blob_like`, which also flags
/// Media/MediaSet and would falsely broaden a Media field into the Blob
/// catalog if used for classification instead of the declared text).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldNode {
    pub name_lc: SharedStr,
    pub type_text: SharedStr,
    /// The field's number (`field(<no>; …)` in source, the symbols'
    /// `Id`); `None` when it is not known. Read by `FieldRef` resolution
    /// (`RecRef.Field(<no>)`, ENG-06).
    pub number: Option<i64>,
    /// ENG-625: some build may lack the field ([`al_syntax::ir::FieldDecl::conditional`]: it is
    /// declared in an `#if` arm, or its object is, which covers whole-object copies), or its file
    /// has a parse error (ENG-1176: an arm may be lost in it). A bare name it would take may then
    /// be something else in that build. Always `false` from symbols (one build).
    pub conditional: bool,
    /// ENG-631: the field's `Access` (`Public` when it declares none), `None` when builds
    /// differ or the field moved ([`Access::is_moved`]). A bare name goes past a field its
    /// caller cannot see.
    pub access: Option<Access>,
    /// ENG-1126: the field may belong to its table's primary key ([`mark_primary_key`]), or is a
    /// FlowField or a FlowFilter, which the row doesn't store.
    pub key_or_flow: bool,
    /// ENG-1126: the field has no `OnValidate` in the table, or one that surely does nothing to the
    /// row but read it and set fields outside the key ([`crate::program::field_trigger`]). Never of a
    /// field from symbols, which name no triggers.
    pub plain_validate: bool,
}

/// Marks which of a table's `fields` may belong to its primary key: the `first` key it declares. If it
/// declares none, the compiler accepts that and its symbols name no key either, so the first field and
/// the one with the lowest number count. Every field does where the key is not `sure`, or names
/// something else than these fields.
pub(crate) fn mark_primary_key(fields: &mut [FieldNode], first: Option<&[String]>, sure: bool) {
    let is = |f: &FieldNode, k: &String| k.eq_fold_identifier(&f.name_lc);
    let known =
        |key: &[String]| !key.is_empty() && key.iter().all(|k| fields.iter().any(|f| is(f, k)));
    let sure = sure && first.is_none_or(known);
    let lowest = fields.iter().filter_map(|f| f.number).min();
    for (i, f) in fields.iter_mut().enumerate() {
        f.key_or_flow |= !sure
            || match first {
                Some(key) => key.iter().any(|k| is(f, k)),
                None => i == 0 || f.number == lowest,
            };
    }
}

/// An interface reference (`implements` entry, `extends` base; ENG-152): the
/// name, and the app that declares it when the reference says so. Symbols
/// write another app's interface as `#<guid>#Name` and their own bare (alc
/// 18.0.41, probed), so a reference read from symbols (or from AL synthesized
/// from them, which writes the app as a `"#<guid>#"` qualifier) always knows
/// its app; hand-written source does not (its namespace would decide, which the
/// graph does not model: ENG-158).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct InterfaceRef {
    /// Unquoted, as written (an embedded `""` kept, as for `implements`).
    pub name: SharedStr,
    /// The declaring app's guid, lowercase hex without dashes ([`norm_guid`]).
    pub app: Option<SharedStr>,
    /// `app` was inferred, not written: a bare symbol reference, which alc
    /// writes for the package's OWN interface (another app's carries
    /// `#<guid>#`). When that app declares no such interface the inference is
    /// wrong (a symbol file not shaped as alc's), and the reference binds as a
    /// bare one ([`ProgramGraph::bind_interface`]); a WRITTEN app never rebinds.
    ///
    /// [`ProgramGraph::bind_interface`]: crate::program::graph::ProgramGraph::bind_interface
    #[serde(default)]
    pub inferred: bool,
}

impl InterfaceRef {
    /// A reference with no app (hand-written source).
    pub fn bare(name: &str) -> Self {
        Self {
            name: name.into(),
            app: None,
            inferred: false,
        }
    }

    /// From a reference's qualifier and name as the lowerer gives them: a
    /// qualifier of the form `#<guid>#` names the app; any other (a namespace)
    /// is ignored until ENG-158.
    pub fn from_qualified(qualifier: Option<&str>, name: &str) -> Self {
        Self {
            name: name.into(),
            app: qualifier.and_then(app_marker).map(|g| norm_guid(g).into()),
            inferred: false,
        }
    }
}

impl From<&str> for InterfaceRef {
    fn from(name: &str) -> Self {
        Self::bare(name)
    }
}

/// The guid of a `#<guid>#` app marker (the whole text), else `None`.
pub fn app_marker(s: &str) -> Option<&str> {
    let g = s.strip_prefix('#')?.strip_suffix('#')?;
    (!g.is_empty() && g.chars().all(|c| c.is_ascii_hexdigit() || c == '-')).then_some(g)
}

/// A guid compared as alc writes it in either form: lowercase, no dashes.
pub fn norm_guid(g: &str) -> String {
    g.chars()
        .filter(|c| *c != '-')
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Whether a base's text is digits: an object's number, or a name where a namespace stands before it.
pub(crate) fn is_a_number(base: &str) -> bool {
    base.parse::<i64>().is_ok()
}

/// ENG-1201: what `build::mark_shared_bases` asks of an [`ObjectNode`] to tell whether a name means
/// one object.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ObjectNamespaces {
    /// The namespace the object is in (`""`: the global one); `None` when not known.
    pub own: Option<SharedStr>,
    /// ENG-1285: `own` isn't known because one `#if` holds the object's whole file; the namespace it has
    /// where it stands. Only `build::surely_live` asks, and only of an object that is gone.
    pub with_the_file: Option<SharedStr>,
    /// The namespace an extension's base is written with (`extends A.B."T"`: `A.B`).
    pub extends: Option<SharedStr>,
    /// The names it has in other builds: another `#if` arm of its header, or another copy, says so.
    pub other_names: Vec<SharedStr>,
    /// The object's `Access` or `ObsoleteState` isn't known for every build: an `#if` arm sets it, the
    /// copies differ, or its text was rebuilt from symbols without them.
    pub seen_in_some_builds: bool,
    /// The loaded objects that this extension may extend, where its base's name doesn't say which.
    /// Depends on what is loaded, so it is set per graph and never packed.
    #[serde(skip)]
    pub rivals: Vec<ObjectNodeId>,
}

impl ObjectNamespaces {
    /// `None` when there is nothing to say ([`ObjectNode::namespaces`]).
    fn of(o: &al_syntax::ir::ObjectDecl) -> Option<Self> {
        let n = Self {
            own: o.namespace.as_deref().map(SharedStr::from),
            with_the_file: o.namespace_with_the_file.as_deref().map(SharedStr::from),
            extends: o.extends_namespace.as_deref().map(SharedStr::from),
            other_names: (o.other_names.iter().map(|n| n.as_str().into())).collect(),
            seen_in_some_builds: o.properties.iter().any(|p| {
                p.conditional
                    && (p.name.eq_fold_identifier("access")
                        || p.name.eq_fold_identifier("obsoletestate"))
            }),
            rivals: Vec::new(),
        };
        (n != Self::global()).then_some(n)
    }

    /// What `None` stands for: the global namespace, and nothing else to say.
    #[must_use]
    pub fn global() -> Self {
        Self {
            own: Some("".into()),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObjectNode {
    pub id: ObjectNodeId,
    pub name: SharedStr,
    pub declared_id: Option<i64>,
    /// The base every build extends. `None` also when the builds extend different ones, so a
    /// reader that takes "none" for "extends nothing" must ask `extends_some_builds` too.
    pub extends_target: Option<SharedStr>,
    /// ENG-1186: the bases of an object whose `#if` copies extend different ones, each in some
    /// builds only (`build::dedup_objects`); empty for every other object. No certain answer
    /// may rest on one of them. ENG-1201: also the base's name when it doesn't say one object
    /// ([`Self::base_name_is_shared`]). ENG-1343: also digits that one header's `#if` arms write as a
    /// number and as a name.
    pub extends_some_builds: Vec<SharedStr>,
    /// ENG-1201: `None` for an object in the global namespace of which there is nothing else to say.
    pub namespaces: Option<Box<ObjectNamespaces>>,
    /// The interfaces an object's `implements` names ([`InterfaceRef`]).
    pub implements: Vec<InterfaceRef>,
    /// An interface's `extends` list (ENG-142): the base interfaces,
    /// a qualified name read as its last segment (its app marker kept, ENG-152),
    /// every `#if` arm's, document order. From the source
    /// (`ObjectDecl::interface_extends`, none when the interface's node did not
    /// parse clean) or the symbols' `ExtendedInterfaces`. Interface only; empty
    /// for every other kind. An implementer of a derived interface implements
    /// each base (`ResolveIndex::implementers_of`).
    pub interface_bases: Vec<InterfaceRef>,
    pub tier: TrustTier,
    /// The `SourceTable` object property — Page/PageExtension/Report/
    /// ReportExtension only; `None` for every other kind (and when the
    /// property is absent). Seeds implicit-`Rec` table resolution (Tasks 5–7).
    pub source_table: Option<ObjectRef>,
    /// The `TableNo` object property — Codeunit only; `None` otherwise.
    pub table_no: Option<ObjectRef>,
    /// `true` when the `SourceTable` property carried a trailing `temporary`
    /// marker (`SourceTable = X, Temporary` / `SourceTable = X temporary`).
    /// Always `false` when `source_table` is `None`.
    pub source_table_temporary: bool,
    /// ENG-595: a page's `SourceTable` is not known for every build: some builds set none
    /// ([`al_syntax::ir::ObjectDecl::source_table_in_some_builds`]) or two `#if` arms name
    /// different tables (`source_table` is then `None`; also when two whole-object `#if`
    /// copies disagree, `build::dedup_objects`). From symbols: a `SourceTable` value that
    /// names no table reference. A bare call that reads it (the page's own, a page
    /// extension's fallback to it) cannot search the table.
    pub source_table_unknown: bool,
    /// ENG-652: the builds the object exists in, as a build context: the symbols the `#if`
    /// arms around its declaration decide (`ObjectDecl::preproc_context`), and for whole-object
    /// copies what `build::dedup_objects` keeps of them all (entries every copy shares, plus an
    /// opaque entry when the copies do not cover every build). Empty: every build. A call into
    /// the object compiled, so the object exists there: an entry of a routine's build context
    /// that this holds is met (`resolve::resolver::build_conditions`). Empty for a symbol-only
    /// object (its app was compiled once).
    pub presence: Box<[(String, bool)]>,
    /// Page/PageExtension layout controls (`part`/`systempart`/`usercontrol`),
    /// document order. Empty for every other object kind.
    pub page_controls: Vec<PageControlNode>,
    /// Table fields (Table / TableExtension only), document order — Task 3.
    /// Populated from `FieldDecl` (source, `extract_nodes`) or `AbiField`
    /// (ABI, `abi_ingest::ingest_abi` — Task 2's Subtype-qualified
    /// `parse_field`). Empty for every other object kind. Consumed by
    /// `ResolveIndex::field_in_table` for the `Rec."Field".X()` record-field
    /// chain arm in `receiver::infer_compound_member_receiver`.
    pub fields: Vec<FieldNode>,
    /// Report `dataitem(Name; "Source Table")` declarations (Report /
    /// ReportExtension only), document order — dataitem-receivers plan
    /// (Task 1). Empty for every other object kind. Consumed by
    /// `receiver::resolve_dataitem_source_table` (Step 2b's dataitem-NAME
    /// receiver lookup, and the report implicit-Rec fallback).
    pub dataitems: Vec<DataitemNode>,
    /// A Query's columns, document order; empty for every other kind. Consumed by
    /// `receiver::infer_compound_member_receiver` (`Q.Column.X()`) and, for a column named
    /// `Open`, by `full::query_column_takes_name` (ENG-682).
    pub query_columns: Vec<QueryColumnNode>,
    /// What the platform reads and writes by itself when the object runs (B6).
    pub dataset: DatasetNode,
    /// The object's `protected var` globals as `(name lowercased, declared type
    /// text)`, document order: what an extension of it can read (S9.0e).
    pub protected_vars: Vec<(SharedStr, SharedStr)>,
    /// `true` when the OWNING FILE's parse hit tree-sitter error recovery
    /// (`AlFile::parse_status == ParseStatus::Recovered` — receiver-closure
    /// plan, Task 1). File-level, not object- or routine-level: a `#if`
    /// syntax error anywhere in the file can corrupt CST structure broadly
    /// enough that even a routine list extracted from an apparently-healthy
    /// region of the SAME file cannot be fully trusted, so this degrades the
    /// whole object conservatively rather than trying to prove damage is
    /// contained to one routine. Consumed by
    /// `receiver::resolve_control_addin_receiver`'s Degraded tri-state arm
    /// (a `ControlAddIn` object's declared-procedure surface is untrustworthy
    /// when its file didn't parse cleanly — decline rather than risk a false
    /// `MemberNotFound` OR a false Catalog built on a corrupted routine list).
    /// Always `false` for every in-memory test fixture that doesn't
    /// explicitly set it (`..Default::default()`-style construction isn't
    /// available on this struct, but every non-extraction call site is a
    /// hand-built fixture with no real parse to have recovered from).
    pub parse_incomplete: bool,
    /// `true` ONLY for a SOURCE Enum that is provably not extensible, parsed
    /// cleanly, and whose value → implementation map was read completely
    /// ([`enum_closure`], #264). `false` for every other object, and for every
    /// symbol-only enum (ABI extensibility is not modelled).
    pub closed_enum: bool,
    /// A SOURCE object declared `Access = Internal`: only its app and that
    /// app's `internalsVisibleTo` friends can name it (G28 closes such an
    /// interface's dispatch once every friend is loaded,
    /// `build::closed_internal_interfaces`). `false` for a symbol-only object.
    pub internal: bool,
    /// ENG-163 (Fable r16): a SYMBOL-ONLY object the symbols declare
    /// `Access = Internal` (`AbiObject::access_internal`). Kept apart from
    /// [`Self::internal`], whose readers (G28, the sited graph) stay as they
    /// are; read by `TableScope` for the declared-reference lookups. `false`
    /// for a source object.
    pub symbol_internal: bool,
    /// `(interface, implementing codeunit)` for every value's `Implementation`
    /// pair, every `DefaultImplementation` and every
    /// `UnknownValueImplementation`, union over `#if` arms, document order, no
    /// duplicates; the interface's name folded, its app kept (ENG-152). Empty
    /// unless [`Self::closed_enum`].
    pub enum_impls: Vec<(InterfaceRef, ObjectRef)>,
    /// A Table's or TableExtension's `LookupPageId` values (raw property
    /// text, union over `#if` arms); empty for every other kind and for a
    /// symbol-only table. `Page.Run(0, Rec)` runs that page
    /// ([`crate::program::graph::ProgramGraph::lookup_pages`]).
    pub lookup_pages: Vec<SharedStr>,
    /// A SOURCE object declared `ObsoleteState = Moved` or `Removed`: no code
    /// binds to it while another object of its name or number is visible
    /// (`ResolveIndex::build`). Base Application keeps `table 308 "No.
    /// Series"` as a `Moved` stub (`MovedTo` Business Foundation) under `#if
    /// not CLEANSCHEMA27`, so the name was two-way ambiguous for every app
    /// seeing both, and Base Application's own references bound to the stub.
    /// `false` for a symbol-only object.
    pub obsolete_gone: bool,
    /// A Page's declared UI permissions (`Editable`, `InsertAllowed`,
    /// `ModifyAllowed`, `DeleteAllowed` written `false`) and, for any source
    /// object, the `Editable(…)` setter calls in its file's code
    /// ([`crate::program::page_ui`]). A symbol-only page carries its
    /// properties from the symbol reference and no setters.
    pub page_ui: crate::program::page_ui::PageUiDecl,
}

/// One retained ABI parameter's dispatch-relevant metadata (Task 2, roadmap-
/// closure plan) — copied verbatim from
/// [`crate::engine::deps::symbol_reference::AbiParameter`] at ingestion time,
/// MINUS `name`/`is_temporary` (arg-type dispatch never needs a parameter's
/// declared NAME, and `is_temporary` has no dispatch consumer yet — see that
/// struct's doc for both fields). Carries the FULL semantic subtype tuple,
/// not just `type_text`, so `arg_dispatch::candidate_param_infos_abi`'s
/// ABI-AWARE canonicalization route can resolve an object-typed parameter via
/// the SAME semantic object identity a source parameter's declared text
/// resolves through (`ResolveIndex::resolve_object_ref`) — `Record 36` and
/// `Record "Customer"` canonicalize IDENTICALLY iff they resolve to the SAME
/// table, even when `type_text` itself degraded to the bare outer keyword
/// (see [`crate::engine::deps::symbol_reference::AbiParameter::type_text`]'s
/// "BARE-OUTER-NAME FALLBACK" doc).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbiParamRetained {
    /// The parameter name as the symbol reference declares it (engine-switch
    /// S2b.5, G15a: argument bindings and event parameters need it). Not part
    /// of any fingerprint or dispatch decision.
    pub name: SharedStr,
    pub type_text: SharedStr,
    pub is_var: bool,
    /// Declared `temporary` (G15a). Not part of any fingerprint.
    pub is_temporary: bool,
    pub subtype_id: Option<i64>,
    pub subtype_raw_name: Option<SharedStr>,
    pub subtype_tag: SubtypeTag,
    /// An array parameter's dimensions (`"8"`, `"2,3"`); `type_text` is then
    /// its element type. See
    /// [`crate::engine::deps::symbol_reference::AbiParameter::array_dims`].
    pub array_dims: Option<SharedStr>,
}

/// The STRUCTURAL guard over a [`RoutineNode`]'s retained ABI parameter
/// metadata (Task 2, roadmap-closure plan, round-1 addendum, BINDING): an
/// ENUM, not a plain `Option<Vec<_>>` — so a collapsed-and-therefore-
/// untrustworthy overload survivor's parameters are IMPOSSIBLE to read BY
/// TYPE, never merely by convention/a boolean check a future call site could
/// forget to consult. `arg_dispatch::candidate_param_infos_abi` accepts ONLY
/// [`AbiParams::Complete`] — every other variant is a clean "no metadata",
/// degrading the WHOLE call per that module's cardinal rule (never a partial
/// read, never a guess).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AbiParams {
    /// A genuinely-parsed, trustworthy parameter list (possibly empty, for a
    /// true 0-arg ABI routine) — the ONLY variant
    /// `arg_dispatch::candidate_param_infos_abi` reads.
    Complete(Vec<AbiParamRetained>),
    /// No parameter metadata is available — either this is a SOURCE routine
    /// (parameter metadata lives in `DeclSurface` instead — see
    /// [`RoutineNode::abi_params`]'s doc; `Missing` here is not a fidelity
    /// gap, it is simply inapplicable), or it is an ABI routine whose
    /// `Parameters` JSON array was absent/unparseable (tri-state arity — see
    /// [`crate::engine::deps::symbol_reference::AbiRoutine::parameters_known`]).
    Missing,
    /// This node is the arbitrary survivor of ≥2 raw ABI overload entries
    /// that fingerprint-collided (see [`RoutineNode::abi_overload_collapsed`]'s
    /// doc) — its parameter list, like its return type, belongs to only ONE
    /// of the ≥2 real declarations, chosen arbitrarily by raw JSON order, and
    /// a downstream consumer has no way to tell which. Reading it for
    /// arg-type dispatch would risk a WRONG PICK — the cardinal sin this
    /// module's whole design exists to prevent — so the TYPE itself makes
    /// that read impossible rather than relying on every future call site to
    /// remember a convention. Set in lockstep with
    /// [`RoutineNode::abi_overload_collapsed`] by
    /// `build::dedup_routines_preserving_genuine_overloads`.
    CollapsedUntrusted,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoutineNode {
    pub id: RoutineNodeId,
    pub name: SharedStr,
    pub is_trigger: bool,
    pub access: Access,
    pub tier: TrustTier,
    /// All `[EventSubscriber]` attributes parsed from this routine, in source order.
    pub event_subscribers: Vec<ParsedSubscriberArgs>,
    /// True when the owning object has `EventSubscriberInstance = Manual`.
    pub subscriber_instance_manual: bool,
    /// The event-publisher kind when this routine carries an `[IntegrationEvent]`,
    /// `[BusinessEvent]`, or `[InternalEvent]` attribute; `None` otherwise.
    pub publisher_kind: Option<PublisherKind>,
    /// The publisher attribute's `IncludeSender` flag (Task 1) — tri-state:
    /// `Some(true)`/`Some(false)` when the attribute's first arg parsed to a
    /// literal boolean; `None` when this routine is not a publisher at all, or
    /// the arg could not be read (fail-closed unknown). Populated at
    /// ingestion: source routines via
    /// `crate::program::resolve::event::publisher_include_sender`; ABI
    /// routines via `abi_ingest::abi_publisher_include_sender`; a
    /// platform-synthetic publisher (`build::inject_platform_event_publishers`)
    /// always carries `None` (it has no real `[IntegrationEvent]` attribute to
    /// read, and platform DB-trigger/lifecycle events never legally prepend a
    /// Sender). SINGLE SOURCE OF TRUTH consumed via
    /// `crate::program::resolve::event::subscriber_arity_bound` by BOTH the
    /// `index.rs` subscriber-wiring candidate filter and
    /// `differential::verify_event_subscriber_route`'s independent re-check —
    /// see that function's doc for why the `+1` Sender tolerance must be
    /// CONDITIONAL on this field, never blanket.
    pub include_sender: Option<bool>,
    /// The publisher attribute's `Isolated` argument (`[IntegrationEvent(_,
    /// _, Isolated)]`, `[BusinessEvent(_, Isolated)]`,
    /// `[InternalEvent(_, Isolated)]`): `true` when any reading passes `true`
    /// or a value that is not a literal (the conservative reading of
    /// `model::events::parse_isolated`); `false` for a non-isolated publisher
    /// and every routine that is not a publisher. Source routines via
    /// `crate::program::resolve::event::publisher_isolated`; ABI routines via
    /// `model::events::parse_isolated` over the symbol's attributes. An
    /// isolated event runs each subscriber in its own transaction and catches
    /// its error (Microsoft Learn, "Isolated events in AL"), which the callers'
    /// questions read through [`crate::program::impact_graph::SitedGraph`].
    pub publisher_isolated: bool,
    /// ABI-only: the routine kind for ABI-boundary routing. `None` for source routines.
    pub abi_routine_kind: Option<AbiRoutineKind>,
    /// ABI-only: the event kind for ABI-boundary publisher annotation. `None` for source routines.
    pub abi_event_kind: Option<AbiEventKind>,
    /// Content key distinguishing SOURCE routines by parameter-type CONTENT,
    /// independent of `RoutineNodeId::sig_fp`: the lowercased, `|`-joined
    /// parameter-type-text sequence, computed by [`param_sig_key`]. Since
    /// sigfp-and-ambiguous-reclassification plan Task 2, SOURCE `sig_fp` is a
    /// real fingerprint (`sig_fp::source_param_sig_fp`) that normally already
    /// distinguishes genuine overloads at the id level — but this field
    /// remains the authority `build::dedup_routines_preserving_
    /// genuine_overloads` compares by STRING EQUALITY (not by re-deriving a
    /// hash), so it still catches a residual same-id/different-content
    /// survivor (a `sig_fp` normalization collision — see
    /// [`RoutineNode::source_overload_aliased`]) even if the fingerprint
    /// itself aliased. Two re-parses of the SAME declaration always share
    /// this key; two genuine same-name/same-arity overloads (differing only
    /// by parameter TYPE) always differ in it. Used by
    /// `build::dedup_routines_preserving_genuine_overloads` (beyond-1B.3b
    /// Task 2 review fix) to collapse a duplicate-id run to its true
    /// canonical count regardless of how many times the owning object itself
    /// was duplicated. Always `String::new()` for ABI/SymbolOnly routines —
    /// those already carry a non-zero `sig_fp` in their `RoutineNodeId` when
    /// signatures differ, so same-id runs there are already true duplicates.
    pub param_sig_key: SharedStr,
    /// Declared return-type text, verbatim (e.g. `"Codeunit X"`) for a SOURCE
    /// routine (copied from `RoutineDecl.return_type`), or the reconstructed
    /// SOURCE-SHAPED text for an ABI/SymbolOnly routine (Task 2 — see
    /// `abi_ingest::ingest_abi` and
    /// `crate::engine::deps::symbol_reference::reconstruct_return_type_text`).
    /// `None` for a procedure/trigger with no return type, or when an ABI
    /// return type could not be safely reconstructed (fail-closed — see that
    /// function's doc). Not yet consumed by any resolver; additive plumbing
    /// for a future compound-receiver Phase-A step (`Func().Method()`).
    pub return_type: Option<SharedStr>,
    /// The structured `(name, id)` cross-validation pair from an ABI return
    /// type's `Subtype` (Task 2), present only when the underlying
    /// `AbiRoutine::return_type_id` carried both fields. Always `None` for a
    /// SOURCE routine (no equivalent raw JSON identity to carry). Reachable
    /// via the SAME `RoutineNodeId` lookup (`graph.routines.binary_search_by`)
    /// regardless of which `RouteTarget` shape a consumer resolves through —
    /// see `AbiRoutine::return_type_id`'s doc for the full cross-validation
    /// rationale (Task 3 consumes this; Task 2 only carries it).
    pub return_type_id: Option<(SharedStr, i64)>,
    /// `true` when this node is the arbitrary SURVIVOR of a dedup collapse
    /// that folded ≥2 raw ABI overload entries onto the same `RoutineNodeId`
    /// (Task 3 review fix). An ABI routine's [`param_sig_key`] is always
    /// `String::new()` (see that field's doc) — `AbiParameter::type_text`
    /// carries only a parameter's OUTER type keyword, never its `Subtype`,
    /// so two genuinely distinct same-name/same-arity overloads differing
    /// only by an object-typed parameter's Subtype (`Get(X: Codeunit A)` vs
    /// `Get(X: Codeunit B)`) hash-collide onto the identical `RoutineNodeId`
    /// and `build::dedup_routines_preserving_genuine_overloads` silently
    /// keeps only the first raw entry. That survivor's `return_type` /
    /// `return_type_id` are therefore UNTRUSTWORTHY BY CONSTRUCTION — they
    /// belong to only ONE of the ≥2 real declarations, chosen arbitrarily by
    /// raw JSON order, and a downstream consumer has no way to tell which.
    /// Set `true` ONLY when ≥2 raw ABI (`TrustTier::SymbolOnly`) entries
    /// shared the node id; always `false` for a SOURCE routine (whose
    /// `param_sig_key` is real parsed param-type content, so a genuine
    /// same-id collapse there is always a true re-parse duplicate of the
    /// SAME declaration — content-identical, safe to trust). Consumed by
    /// `resolver::routine_node_for_type_query` /
    /// `resolver::resolve_abi_prefix_routine` and
    /// `receiver::receiver_from_routine_node` (Task 3's cross-object
    /// call-result chain typing, `Var.Method().X()`) — both DECLINE
    /// (`Unknown(CompoundReceiver)`) rather than read a collapsed survivor's
    /// return type, fail-closed.
    pub abi_overload_collapsed: bool,
    /// `true` when this SOURCE routine survived
    /// `build::dedup_routines_preserving_genuine_overloads` as one of ≥2
    /// entries sharing a `RoutineNodeId` whose [`param_sig_key`]s DIFFER
    /// (sigfp-and-ambiguous-reclassification plan, Task 1; reframed by Task
    /// 2). Introduced when source `sig_fp` was always `0` (Task 1), when it
    /// fired for EVERY genuine same-name/same-arity SOURCE overload pair
    /// (the id alone could never distinguish them). Since Task 2, SOURCE
    /// `sig_fp` is a real fingerprint
    /// (`sig_fp::source_param_sig_fp`) that normally already gives a genuine
    /// overload pair DISTINCT ids — those pairs no longer even reach the
    /// same dedup run, so they survive UNMARKED. This field's post-Task-2
    /// role is therefore a same-id/different-normalized-key COLLISION GUARD:
    /// it fires ONLY when two entries' `sig_fp`s alias despite their
    /// [`param_sig_key`] content genuinely differing (a normalization
    /// collision this engine cannot further distinguish), never for an
    /// ordinary distinct-type overload pair. Any downstream consumer that
    /// looks a routine up by ROLE rather than through arity-filtered
    /// dispatch (e.g. `resolver::emit_event_flow_edges`'s publisher
    /// fan-out, which cannot tell which sibling's span `DeclSurface`'s
    /// last-write-wins lookup answers for — `decl_surface.rs`'s `insert` doc)
    /// must fail closed (skip) rather than trust a single answer for a
    /// shared id. Always `false` for a TRUE re-parse duplicate (same
    /// `param_sig_key` collapses to one unmarked survivor) and always
    /// `false` for an ABI/`SymbolOnly` routine (that tier's alias signal is
    /// [`abi_overload_collapsed`] instead — the two fields are mutually
    /// exclusive by construction, see `build::dedup_routines_preserving_
    /// genuine_overloads`). Excluded from the LSP def-surface fingerprint
    /// (`src/lsp/def_surface.rs`'s "Explicitly EXCLUDED" list — derived,
    /// redundant with `params`; [`Self::abi_overload_collapsed`] carries the
    /// same exclusion), but — since Task 4 (serde surface) — IS part of
    /// `RoutineNode`'s serialized (pack) representation like every other
    /// field. The two exclusions are unrelated: one is about what the
    /// definition-surface CHANGE-DETECTION fingerprint reads, the other is
    /// about what goes over the wire.
    pub source_overload_aliased: bool,
    /// ENG-1243: the `#if` copies of this source routine return different types, so `return_type` is
    /// `None` (issue #264). Without it a missing return type says nothing about builds.
    pub returns_vary: bool,
    /// The build conditions this routine exists under
    /// (`al_syntax::ir::RoutineDecl::preproc_context`); empty for a routine
    /// every build compiles, and for every ABI routine. Overload selection
    /// (`resolver::resolve_in_object`) drops a candidate whose conditions
    /// contradict the call site's build. A boxed slice: almost always empty.
    pub preproc_context: Box<[(String, bool)]>,
    /// The source unit (one parsed file) this copy was extracted from: its
    /// 1-based index among the files of ONE build's dedup population (issue
    /// #103). `NonZeroU32` so the `Option` fits the struct's existing tail
    /// padding (measured 2026-10-17: `size_of::<RoutineNode>()` is 224 with
    /// and without this field; a plain `Option<u32>` made it 232).
    /// `build::assemble_program_graph` (workspace files) and
    /// `build::build_dep_nodes` (every dependency file) stamp it right after
    /// `extract_nodes`; `None` for an ABI routine, for a synthetic node, and
    /// for any node no build has stamped (`extract_nodes` itself leaves it
    /// `None`, so a per-file summary or pack stays build-independent).
    ///
    /// `build::dedup_routines_preserving_genuine_overloads` reads it: the
    /// event facts of a same-signature duplicate are unioned only over the
    /// copies of the survivor's own unit (one file can repeat a routine only
    /// under `#if`), never across files.
    ///
    /// Not persisted (`serde(skip)`: an index means nothing outside the build
    /// that assigned it, so `PACK_SCHEMA` does not move) and not part of any
    /// fingerprint (the LSP def-surface hash lists its fields explicitly).
    #[serde(skip)]
    pub source_unit: Option<std::num::NonZeroU32>,
    /// Retained ABI parameter metadata (Task 2, roadmap-closure plan) — see
    /// [`AbiParams`]'s doc for the full structural-guard rationale. Always
    /// [`AbiParams::Missing`] for a SOURCE (non-`TrustTier::SymbolOnly`)
    /// routine: source-tier arg-type dispatch reads parameter metadata from
    /// `DeclSurface`/`RoutineMeta` directly (`arg_dispatch::
    /// candidate_param_infos`), never this field. For an ABI
    /// (`TrustTier::SymbolOnly`) routine, populated at ingestion
    /// (`abi_ingest::ingest_abi`) from the parsed `AbiRoutine::parameters` —
    /// `Complete` when `AbiRoutine::parameters_known`, `Missing` otherwise —
    /// and demoted to `CollapsedUntrusted` by `build::
    /// dedup_routines_preserving_genuine_overloads` in lockstep with
    /// [`Self::abi_overload_collapsed`] (the SAME survivor, the SAME "≥2 raw
    /// entries fingerprint-collided" condition): a collapsed survivor's
    /// parameter list is exactly as untrustworthy as its return type (see
    /// that field's doc), so reading it for arg-type dispatch must be
    /// structurally impossible, not merely convention-guarded.
    pub abi_params: AbiParams,
    /// The method id the app's symbols declare for this routine
    /// (`AbiRoutine::method_id`): set at ingestion for a `SymbolOnly`
    /// routine, and for a dependency's source routine by its node id
    /// (`build::attach_symbol_method_ids`). `None` for the workspace, and when
    /// the symbols give none or the node id matches no symbol entry.
    pub abi_method_id: Option<i32>,
}

impl ObjectNode {
    /// Every base some build of this extension extends, as written: the one of every build, or
    /// each of those that only some builds have.
    pub fn bases(&self) -> impl Iterator<Item = &SharedStr> {
        self.extends_target.iter().chain(&self.extends_some_builds)
    }

    /// Whether it is not known which object this extension extends: another build's copy extends
    /// another one, or two objects have the base's name ([`Self::base_name_is_shared`]).
    #[must_use]
    pub fn base_varies(&self) -> bool {
        !self.extends_some_builds.is_empty()
    }

    /// ENG-1201: the name of this extension's base doesn't say which object that is
    /// (`build::mark_shared_bases`). Unlike with copies in `#if` arms, no build is sure to have it on
    /// any of [`Self::rivals`].
    #[must_use]
    pub fn base_name_is_shared(&self) -> bool {
        !self.rivals().is_empty()
    }

    /// The loaded objects this extension may extend, where its base's name doesn't say which.
    #[must_use]
    pub fn rivals(&self) -> &[ObjectNodeId] {
        self.namespaces.as_ref().map_or(&[], |n| &n.rivals)
    }

    /// The namespace the object is in, in every build (`""`: the global one); `None` when not known.
    #[must_use]
    pub fn own_namespace(&self) -> Option<&str> {
        // A file with errors may have lost its `namespace` line.
        if self.parse_incomplete {
            return None;
        }
        (self.namespaces.as_ref()).map_or(Some(""), |n| n.own.as_deref())
    }

    /// Every name some build gives the object.
    pub fn names(&self) -> impl Iterator<Item = &SharedStr> {
        let others = self.namespaces.iter().flat_map(|n| &n.other_names);
        std::iter::once(&self.name).chain(others)
    }
}

impl ShareStrings for ObjectNode {
    fn share_strings(&mut self, pool: &mut StrPool) {
        self.id.share_strings(pool);
        pool.share(&mut self.name);
        pool.share_opt(&mut self.extends_target);
        for base in &mut self.extends_some_builds {
            pool.share(base);
        }
        if let Some(n) = self.namespaces.as_deref_mut() {
            pool.share_opt(&mut n.own);
            pool.share_opt(&mut n.extends);
            for name in &mut n.other_names {
                pool.share(name);
            }
        }
        for r in self.implements.iter_mut().chain(&mut self.interface_bases) {
            pool.share(&mut r.name);
            pool.share_opt(&mut r.app);
        }
        for c in &mut self.page_controls {
            pool.share(&mut c.name_lc);
        }
        for f in &mut self.fields {
            pool.share(&mut f.name_lc);
            pool.share(&mut f.type_text);
        }
        for d in &mut self.dataitems {
            pool.share(&mut d.name_lc);
            pool.share(&mut d.name);
        }
        for q in &mut self.query_columns {
            pool.share(&mut q.name_lc);
            pool.share(&mut q.field_lc);
        }
        for d in &mut self.dataset.items {
            pool.share(&mut d.name);
        }
        for (name, ty) in &mut self.protected_vars {
            pool.share(name);
            pool.share(ty);
        }
        for (iface, _) in &mut self.enum_impls {
            pool.share(&mut iface.name);
            pool.share_opt(&mut iface.app);
        }
        for page in &mut self.lookup_pages {
            pool.share(page);
        }
    }
}

impl ShareStrings for RoutineNode {
    fn share_strings(&mut self, pool: &mut StrPool) {
        self.id.share_strings(pool);
        pool.share(&mut self.name);
        for s in &mut self.event_subscribers {
            pool.share(&mut s.publisher_object_type);
            pool.share(&mut s.publisher_name);
            pool.share(&mut s.event_name);
            pool.share_opt(&mut s.element);
        }
        pool.share(&mut self.param_sig_key);
        pool.share_opt(&mut self.return_type);
        if let Some((name, _)) = &mut self.return_type_id {
            pool.share(name);
        }
        if let AbiParams::Complete(params) = &mut self.abi_params {
            for p in params {
                pool.share(&mut p.name);
                pool.share(&mut p.type_text);
                pool.share_opt(&mut p.subtype_raw_name);
            }
        }
    }
}

/// Lowercased, `|`-joined parameter TYPE-TEXT sequence for a SOURCE routine's
/// params — the content key [`RoutineNode::param_sig_key`] stores. Mirrors
/// the normalization in `abi_ingest::param_type_fp` (lowercase + `|`-join),
/// computed here from source `Param.ty` rather than ABI `AbiParameter::type_text`.
/// An absent/unparsed type normalizes to `""`. Two params that BOTH fail to
/// parse a type are therefore indistinguishable by this key alone, which
/// could over-collapse a genuine overload pair in that narrow pathological
/// corner (same failure mode the pre-Task-2 blanket `dedup_by` had for every
/// routine); ordinary parsed source does not hit this, since `Param.ty` is
/// populated whenever the parameter list itself parsed.
fn param_sig_key(params: &[Param]) -> String {
    params
        .iter()
        .map(|p| p.ty.as_deref().unwrap_or("").trim().fold_identifier())
        .collect::<Vec<_>>()
        .join("|")
}

/// Round-4 literal routes: an Enum's or EnumExtension's interface
/// implementations per value (`ModelObject::enum_impls`); `None` for any
/// other object. A value (or the `DefaultImplementation`) whose property has
/// more than one `#if` arm, or that [`read_impl_pairs`] cannot read, is
/// `None`: unknown, never a guess.
pub(crate) fn enum_value_impls(
    obj: &al_syntax::ir::ObjectDecl,
) -> Option<crate::program::model::workspace::ModelEnumImpls> {
    if !matches!(obj.kind, ObjectKind::Enum | ObjectKind::EnumExtension) {
        return None;
    }
    let one = |raws: &[&str]| -> Option<Vec<(String, ObjectRef)>> {
        match raws {
            [] => Some(Vec::new()),
            [raw] => read_impl_pairs(raw).map(|pairs| {
                pairs
                    .into_iter()
                    .map(|(i, c)| (i.name.to_string(), c))
                    .collect()
            }),
            _ => None,
        }
    };
    let defaults: Vec<&str> = obj
        .properties
        .iter()
        .filter(|p| p.name == "defaultimplementation")
        .map(|p| p.value.as_str())
        .collect();
    let values = obj
        .enum_values
        .iter()
        .map(|v| {
            let raws: Vec<&str> = v.implementations.iter().map(String::as_str).collect();
            (v.name.as_str().fold_identifier(), one(&raws))
        })
        .collect();
    Some(crate::program::model::workspace::ModelEnumImpls {
        values,
        default: one(&defaults),
    })
}

/// The closed-enum fact of one SOURCE object (#264, spec §1), as
/// `(closed_enum, enum_impls)` (see those [`ObjectNode`] fields). Closed only
/// when the object is an Enum implementing at least one interface, its file
/// parsed cleanly, every `Extensible`
/// entry (one per `#if` arm) is `false` or there is none (absent = not
/// extensible, AL0504), and every value maps every implemented interface by
/// an `Implementation` pair or the enum's `DefaultImplementation` for it.
/// Fails open: any doubt (an unmapped value, a pair [`parse_impl_pairs`]
/// cannot read) gives `(false, [])`.
pub(crate) fn enum_closure(
    obj: &al_syntax::ir::ObjectDecl,
    parse_incomplete: bool,
) -> (bool, Vec<(InterfaceRef, ObjectRef)>) {
    enum_closure_impls(obj, parse_incomplete).map_or((false, Vec::new()), |impls| (true, impls))
}

fn enum_closure_impls(
    obj: &al_syntax::ir::ObjectDecl,
    parse_incomplete: bool,
) -> Option<Vec<(InterfaceRef, ObjectRef)>> {
    if obj.kind != ObjectKind::Enum || obj.implements.is_empty() || parse_incomplete {
        return None;
    }
    let extensible = |p: &&al_syntax::ir::ObjectProperty| p.name == "extensible";
    if obj
        .properties
        .iter()
        .filter(extensible)
        .any(|p| p.value.fold_identifier() != "false")
    {
        return None;
    }
    let mut impls: Vec<(InterfaceRef, ObjectRef)> = Vec::new();
    fn add(pairs: Vec<(InterfaceRef, ObjectRef)>, impls: &mut Vec<(InterfaceRef, ObjectRef)>) {
        for entry in pairs {
            if !impls.contains(&entry) {
                impls.push(entry);
            }
        }
    }
    // Coverage (every implemented interface mapped for every value) compares
    // folded names: both sides are this enum's own text.
    let mut defaults: Vec<SharedStr> = Vec::new();
    for p in &obj.properties {
        let is_default = p.name == "defaultimplementation";
        if is_default || p.name == "unknownvalueimplementation" {
            let pairs = read_impl_pairs(&p.value)?;
            if is_default {
                defaults.extend(pairs.iter().map(|(iface, _)| iface.name.clone()));
            }
            add(pairs, &mut impls);
        }
    }
    let implemented: Vec<String> = obj.implements.iter().map(|i| fold_ref_name(i)).collect();
    for value in &obj.enum_values {
        let mut mapped: Vec<SharedStr> = Vec::new();
        for raw in &value.implementations {
            let pairs = read_impl_pairs(raw)?;
            mapped.extend(pairs.iter().map(|(iface, _)| iface.name.clone()));
            add(pairs, &mut impls);
        }
        let covered = |iface: &String| {
            mapped.iter().any(|m| m.as_ref() == iface.as_str())
                || defaults.iter().any(|d| d.as_ref() == iface.as_str())
        };
        if !implemented.iter().all(covered) {
            return None;
        }
    }
    Some(impls)
}

/// [`parse_impl_pairs`] of `raw` with the interface folded and the codeunit
/// as an [`ObjectRef`]. The interface may be namespace-qualified (it is matched
/// by folded name); a qualified codeunit makes the whole value unreadable.
fn read_impl_pairs(raw: &str) -> Option<Vec<(InterfaceRef, ObjectRef)>> {
    let pairs = parse_impl_pairs(raw)?;
    let read = |(iface, codeunit): (String, String)| {
        // The graph holds no namespaces (`ResolveIndex::resolve_object_ref`), so
        // `Ns2."Impl"` would resolve to an `Impl` in any namespace: unreadable.
        let unqualified = crate::program::resolve::receiver::strip_namespace(&codeunit);
        (unqualified == codeunit).then(|| {
            (
                interface_ref_text(&iface),
                parse_object_ref_value(unqualified).0,
            )
        })
    };
    pairs.into_iter().map(read).collect()
}

/// An interface reference's text (`IDup`, `NsA.IDup`, `"#<guid>#"."Dep Iface"`)
/// as an [`InterfaceRef`] (ENG-152): the folded last segment, and the app of a
/// `#<guid>#` qualifier (a namespace qualifier is ignored until ENG-158).
pub(crate) fn interface_ref_text(s: &str) -> InterfaceRef {
    let s = s.trim();
    let last = crate::program::resolve::receiver::strip_namespace(s);
    let head = s[..s.len() - last.len()]
        .trim_end()
        .trim_end_matches('.')
        .trim();
    let head =
        (!head.is_empty()).then(|| crate::program::resolve::receiver::unquote_identifier(head));
    InterfaceRef::from_qualified(head.as_deref(), &fold_ref_name(s))
}

/// An object reference's folded name: last namespace segment, unquoted.
pub(crate) fn fold_ref_name(s: &str) -> String {
    unquote_identifier(crate::program::resolve::receiver::strip_namespace(s)).fold_identifier()
}

/// The `"<interface>" = "<codeunit>"` pairs of one raw `Implementation`-style
/// property value, split on `,` and `=` outside double quotes, each side
/// trimmed. `None` unless EVERY pair reads fully: each side an object reference
/// (outside quotes only letters, digits, `_` and `.`; no comment, no `#if`).
fn parse_impl_pairs(raw: &str) -> Option<Vec<(String, String)>> {
    split_outside_quotes(raw, ',')?
        .into_iter()
        .map(|pair| match split_outside_quotes(pair, '=')?.as_slice() {
            [iface, codeunit] => Some((ref_text(iface)?, ref_text(codeunit)?)),
            _ => None,
        })
        .collect()
}

/// `s` split on `sep` outside double quotes; `None` when a quote is left open.
fn split_outside_quotes(s: &str, sep: char) -> Option<Vec<&str>> {
    let mut parts = Vec::new();
    let (mut start, mut in_quotes) = (0, false);
    for (i, c) in s.char_indices() {
        if c == '"' {
            in_quotes = !in_quotes;
        } else if c == sep && !in_quotes {
            parts.push(&s[start..i]);
            start = i + c.len_utf8();
        }
    }
    parts.push(&s[start..]);
    (!in_quotes).then_some(parts)
}

/// `s` trimmed, when it reads as one object reference (see [`parse_impl_pairs`]).
fn ref_text(s: &str) -> Option<String> {
    let s = s.trim();
    let mut in_quotes = false;
    let ok = !s.is_empty()
        && s.chars().all(|c| {
            if c == '"' {
                in_quotes = !in_quotes;
            }
            c == '"' || in_quotes || c.is_alphanumeric() || c == '_' || c == '.'
        });
    ok.then(|| s.to_string())
}

/// Parse an object-property value (`SourceTable`/`TableNo`) or a page-control
/// target into an [`ObjectRef`], plus whether a trailing `temporary` marker
/// was present and stripped. A numeric value → [`ObjectRef::Id`]; anything
/// else → [`ObjectRef::Name`] with quotes stripped (mirrors the unquoting
/// [`crate::program::resolve::receiver::classify_type_text`] applies to a
/// `Record <name>` type).
pub(crate) fn parse_object_ref_value(value: &str) -> (ObjectRef, bool) {
    let (base, is_temporary) = strip_temporary_marker(value.trim());
    let base = base.trim();
    if let Ok(n) = base.parse::<i64>() {
        (ObjectRef::Id(n), is_temporary)
    } else {
        let raw = unquote_identifier(base);
        let normalized_lc = raw.fold_identifier();
        let name = ObjectRef::Name {
            raw,
            normalized_lc,
            namespace: None,
        };
        (name, is_temporary)
    }
}

impl ObjectRef {
    /// The namespace this reference is written with.
    #[must_use]
    pub fn namespace(&self) -> Option<&str> {
        match self {
            ObjectRef::Name { namespace, .. } => namespace.as_deref(),
            ObjectRef::Id(_) => None,
        }
    }
}

/// Whether an object whose namespace is `own` (`None`: not known) is in the namespace `written`; `None`
/// when not known. AL always writes a namespace in full, whatever namespace the code itself is in (alc
/// 18.0.41 refuses a part of it, AL0791).
#[must_use]
pub fn is_in_namespace(own: Option<&str>, written: &str) -> Option<bool> {
    own.map(|own| own.eq_fold_identifier(written))
}

/// Strip a trailing `temporary` marker (case-insensitive) from an
/// object-property value's name/id portion, separated from it by whitespace
/// (`SourceTable = Customer temporary`, mirroring
/// [`crate::program::resolve::receiver::classify_type_text`]'s `Record <name>
/// temporary` handling) or by a comma (`SourceTable = Customer, Temporary`).
/// Returns the remaining text and whether a marker was found.
///
/// Stripping requires an explicit separator immediately before the keyword,
/// so a bare identifier that merely ENDS in "temporary" (e.g. a table
/// literally named `MyTemporary`) is left untouched.
fn strip_temporary_marker(s: &str) -> (&str, bool) {
    let trimmed_end = s.trim_end();
    let lower = trimmed_end.to_ascii_lowercase();
    let Some(prefix_len) = lower.strip_suffix("temporary").map(str::len) else {
        return (trimmed_end, false);
    };
    let prefix = &trimmed_end[..prefix_len];
    let has_separator =
        matches!(prefix.chars().next_back(), Some(c) if c.is_whitespace() || c == ',');
    if !has_separator {
        return (trimmed_end, false);
    }
    let remaining = prefix.trim_end();
    let remaining = remaining
        .strip_suffix(',')
        .map(str::trim_end)
        .unwrap_or(remaining);
    (remaining, true)
}

/// Read a SINGULAR object-level property (`SourceTable` / `TableNo`) with a
/// fail-closed conflict degrade (Task 3, preproc foundations plan).
///
/// `al_syntax::lower`'s preproc union-read now surfaces a `#if`-wrapped
/// property from EVERY branch (see `al_syntax::lower::collect_properties`'s
/// doc) — so `obj.properties` may legitimately contain more than one entry
/// named `name` when the source conditionally declares different values
/// (`#if A SourceTable = X #else SourceTable = Y #endif`). Picking the FIRST
/// (or last) occurrence would silently treat one compile-time-conditional
/// branch's value as unconditional truth — exactly the kind of guess that can
/// produce a false `Source` edge (the cardinal sin this engine exists to
/// avoid). So:
/// - Zero occurrences → `None` (property genuinely absent).
/// - All occurrences parse to the SAME value → that value (not a conflict —
///   e.g. identical duplication across `#if`/`#else`, or a redundant repeat).
/// - Two-or-more DIFFERING values → `None`, degraded (ambiguous — "no
///   confident value" is the honest answer under a genuine conditional
///   disagreement).
///
/// Contrast with `ObjectDecl.implements` (a LIST-valued property): that one
/// stays a plain ADDITIVE union with no degrade, because every consumer only
/// ever asks "might this object implement `iface`?" (may-fire fan-out, never
/// a singular pick) — see `al_syntax::lower::extract_implements`'s doc. A
/// singular property like `SourceTable` is different: it feeds a SINGLE
/// implicit-Rec table decision (`receiver::infer_implicit_rec`), so silently
/// picking either conflicting branch would fabricate a false single-target
/// confidence — the thing the degrade exists to prevent.
/// [`singular_property_value`] as the model's text (engine-switch S5.4): a name
/// reference as written (unquoted), a number as its digits. The detector model's
/// `SourceTable` comes from here, so it and the resolver's `ObjectNode` are one
/// derivation (both degrade a conflicting `#if` pair to `None`).
pub(crate) fn singular_object_ref_text(
    obj: &al_syntax::ir::ObjectDecl,
    name: &str,
) -> Option<String> {
    singular_property_value(obj, name).map(|(r, _)| match r {
        ObjectRef::Name { raw, .. } => raw,
        ObjectRef::Id(n) => n.to_string(),
    })
}

fn singular_property_value(
    obj: &al_syntax::ir::ObjectDecl,
    name: &str,
) -> Option<(ObjectRef, bool)> {
    one_object_ref(
        obj.properties
            .iter()
            .filter(|p| p.name == name)
            .map(|p| p.value.as_str()),
    )
    .ok()
    .flatten()
}

/// The one object a singular property's values (every `#if` arm's) name: `Ok(None)` when
/// there is none, `Err(())` when two arms name different objects (ENG-595: such a place
/// cannot be searched, which is not the same as no place).
pub(crate) fn one_object_ref<'a>(
    values: impl Iterator<Item = &'a str>,
) -> Result<Option<(ObjectRef, bool)>, ()> {
    // A table reference may be namespace-qualified; it names its last segment (S9.0e).
    let mut values = values
        .map(|v| parse_object_ref_value(crate::program::resolve::receiver::strip_namespace(v)));
    let Some(first) = values.next() else {
        return Ok(None);
    };
    for v in values {
        if object_ref_pair_conflicts(&v, &first) {
            return Err(()); // conflicting #if-branch values — degrade, never guess
        }
    }
    Ok(Some(first))
}

/// Semantic-identity conflict check for two parsed `(ObjectRef, is_temporary)`
/// values of the SAME singular property (used only to decide whether two
/// `#if`-branch values genuinely disagree). Deliberately NOT the derived
/// `PartialEq` on `(ObjectRef, bool)` — that compares `ObjectRef::Name`'s
/// `raw` field too, so `SourceTable = Customer` vs `SourceTable = CUSTOMER`
/// in two conditional branches (the same AL table — object-name references
/// are case-insensitive; `normalized_lc` is the identity component, `raw` is
/// display-only, see [`ObjectRef`]'s doc) would be misclassified as a
/// conflict and spuriously degrade to `None`. Identity here is:
/// `normalized_lc` for a name reference, the numeric id for an id reference,
/// an `Id`/`Name` pair is always a conflict (no id<->name resolution happens
/// at this syntactic layer), and a differing `temporary` marker is always a
/// real conflict regardless of the reference shape.
pub(crate) fn object_ref_pair_conflicts(a: &(ObjectRef, bool), b: &(ObjectRef, bool)) -> bool {
    if a.1 != b.1 {
        return true;
    }
    match (&a.0, &b.0) {
        (ObjectRef::Id(x), ObjectRef::Id(y)) => x != y,
        (
            ObjectRef::Name {
                normalized_lc: x, ..
            },
            ObjectRef::Name {
                normalized_lc: y, ..
            },
        ) => x != y,
        _ => true,
    }
}

/// Map a raw page-control kind string (`"part"` / `"systempart"` /
/// `"usercontrol"` — the only values the lowerer emits) to [`PageControlKind`].
/// Returns `None` for anything else (defensive — never expected in practice).
fn page_control_kind(raw: &str) -> Option<PageControlKind> {
    match raw {
        "part" => Some(PageControlKind::Part),
        "systempart" => Some(PageControlKind::SystemPart),
        "usercontrol" => Some(PageControlKind::UserControl),
        "visibleoverride" => Some(PageControlKind::VisibleOverride),
        _ => None,
    }
}

/// The lowerer's parallel name and qualifier lists as [`InterfaceRef`]s.
fn qualified_refs(names: &[String], qualifiers: &[Option<String>]) -> Vec<InterfaceRef> {
    names
        .iter()
        .enumerate()
        .map(|(i, n)| InterfaceRef::from_qualified(qualifiers.get(i).and_then(|q| q.as_deref()), n))
        .collect()
}

pub fn extract_nodes(
    app: AppRef,
    file: &AlFile,
    tier: TrustTier,
    objects: &mut Vec<ObjectNode>,
    routines: &mut Vec<RoutineNode>,
) {
    // Once per file, one list per object.
    let editable_setters = crate::program::page_ui::editable_setters(file);
    for (obj_ix, obj) in file.objects.iter().enumerate() {
        let key = ObjKey::from_source(obj);
        let obj_id = ObjectNodeId {
            app,
            kind: obj.kind,
            key,
        };

        // SourceTable — Page/PageExtension/Report/ReportExtension only.
        // `singular_property_value` fail-closed degrades a `#if`-conditional
        // conflict (differing SourceTable per branch) to `None` rather than
        // guessing (Task 3, preproc foundations plan) — see its doc.
        let (source_table, source_table_temporary) = if matches!(
            obj.kind,
            ObjectKind::Page
                | ObjectKind::PageExtension
                | ObjectKind::Report
                | ObjectKind::ReportExtension
        ) {
            match singular_property_value(obj, "sourcetable") {
                Some((r, is_temp)) => (Some(r), is_temp),
                None => (None, false),
            }
        } else {
            (None, false)
        };

        // ENG-595: a page's table some build lacks, or that two arms disagree on.
        let source_table_unknown = obj.kind == ObjectKind::Page
            && (obj.source_table_in_some_builds
                || (source_table.is_none()
                    && obj.properties.iter().any(|p| p.name == "sourcetable")));

        // TableNo — Codeunit only. Same fail-closed conflict degrade as
        // SourceTable above.
        let table_no = if obj.kind == ObjectKind::Codeunit {
            singular_property_value(obj, "tableno").map(|(r, _)| r)
        } else {
            None
        };

        // Page controls — Page/PageExtension only, document order.
        let page_controls = if matches!(obj.kind, ObjectKind::Page | ObjectKind::PageExtension) {
            obj.page_controls
                .iter()
                .filter_map(|pc| {
                    let mut target = parse_object_ref_value(&pc.target).0;
                    if let ObjectRef::Name { namespace, .. } = &mut target {
                        namespace.clone_from(&pc.target_namespace);
                    }
                    Some(PageControlNode {
                        name_lc: pc.name.fold_identifier().into(),
                        kind: page_control_kind(&pc.kind)?,
                        target,
                        hidden: pc.hidden,
                    })
                })
                .collect()
        } else {
            Vec::new()
        };

        // ENG-1034, ENG-1176: an `#if` in a place the grammar has no form for is a parse error, and
        // the fields and columns of its arms look like plain ones. So in a file with an error, none
        // is known to be in every build.
        let parse_incomplete = file.parse_status != ParseStatus::Clean;

        // Table fields — Table/TableExtension only, document order (Task 3).
        // `f.name` is already unquoted (`lower_field`'s `ident_text`, mirrors
        // `RoutineDecl.name`), so only lowercasing is needed here — the same
        // convention `RoutineNode::id.name_lc` uses for routine names.
        let mut fields = if matches!(obj.kind, ObjectKind::Table | ObjectKind::TableExtension) {
            obj.fields
                .iter()
                .map(|f| FieldNode {
                    name_lc: f.name.fold_identifier().into(),
                    type_text: f.data_type.as_str().into(),
                    number: Some(f.number),
                    conditional: f.conditional || parse_incomplete,
                    access: Access::of_field(
                        crate::program::model::workspace::access_of(&f.access).as_deref(),
                        f.obsolete_state.iter().any(|s| Access::is_moved(s)),
                    ),
                    key_or_flow: f.field_class != "Normal",
                    plain_validate: false,
                })
                .collect()
        } else {
            Vec::new()
        };
        // An extension can't change the key of its table.
        if obj.kind == ObjectKind::Table {
            let sure = !parse_incomplete
                && match obj.keys_conditional.first() {
                    Some(conditional) => !conditional,
                    None => obj.fields.iter().all(|f| !f.conditional),
                };
            mark_primary_key(&mut fields, obj.keys.first().map(Vec::as_slice), sure);
            crate::program::field_trigger::mark_plain_validates(file, obj, &mut fields);
        }

        // Report dataitems — Report/ReportExtension only, document order (Task 1,
        // dataitem-receivers plan). `d.0`/`d.1` are already outer-quote-stripped
        // (`ident_text`, `al_syntax::lower::collect_dataitems`); the shared
        // `parse_object_ref_value` still normalizes the table half losslessly
        // (numeric vs quoted-name), mirroring `SourceTable`/`TableNo` above.
        // XmlPort table elements are the same kind of named record (S9.0e).
        let dataitems = if matches!(
            obj.kind,
            ObjectKind::Report | ObjectKind::ReportExtension | ObjectKind::XmlPort
        ) {
            obj.dataitems
                .iter()
                .map(|(name, table)| DataitemNode {
                    name_lc: name.fold_identifier().into(),
                    name: name.as_str().into(),
                    source_table: parse_object_ref_value(table).0,
                })
                .collect()
        } else {
            Vec::new()
        };

        let (closed_enum, enum_impls) = enum_closure(obj, parse_incomplete);
        let mut seen_protected = std::collections::HashSet::new();
        // ENG-1343: digits are a number in the `#if` arm without a namespace and a name in the other.
        let base = obj.extends_target.as_deref().map(SharedStr::from);
        let two_bases =
            obj.extends_namespace_in_some_builds && base.as_deref().is_some_and(is_a_number);
        objects.push(ObjectNode {
            id: obj_id.clone(),
            name: obj.name.as_str().into(),
            declared_id: obj.id,
            extends_target: base.clone().filter(|_| !two_bases),
            extends_some_builds: base.filter(|_| two_bases).into_iter().collect(),
            namespaces: ObjectNamespaces::of(obj).map(Box::new),
            implements: qualified_refs(&obj.implements, &obj.implements_qualifiers),
            // An interface whose own node holds a parse error lowers with no
            // bases (`al_syntax`'s `interface_extends_names`), so its list is never
            // a misread one; an error elsewhere in the file leaves it as read.
            interface_bases: qualified_refs(
                &obj.interface_extends,
                &obj.interface_extends_qualifiers,
            ),
            tier,
            source_table,
            table_no,
            source_table_temporary,
            source_table_unknown,
            presence: obj.preproc_context.clone().into_boxed_slice(),
            page_controls,
            fields,
            dataitems,
            query_columns: obj
                .query_columns
                .iter()
                .map(|(name, table, field, conditional)| QueryColumnNode {
                    name_lc: name.fold_identifier().into(),
                    source_table: parse_object_ref_value(table).0,
                    field_lc: field.fold_identifier().into(),
                    conditional: *conditional || parse_incomplete,
                })
                .collect(),
            dataset: dataset_of(obj),
            protected_vars: obj
                .protected_globals
                .iter()
                .filter_map(|name| {
                    // One entry per name as AL reads it: `Status` in one `#if` arm and `STATUS`
                    // in the other are one variable (Fable r3 on ENG-493).
                    let key = name.fold_identifier();
                    if !seen_protected.insert(key.clone()) {
                        return None;
                    }
                    let mut same = obj
                        .globals
                        .iter()
                        .filter(|g| g.name.fold_identifier() == key);
                    let ty = same.next()?.ty.as_deref()?;
                    // Declared again in another `#if` arm with another type: which one a build
                    // sees is unknown, so no type (every reader then refuses; sol r1 on ENG-493).
                    let ty = if same.all(|g| g.ty.as_deref().is_some_and(|t| same_type_text(t, ty)))
                    {
                        ty
                    } else {
                        ""
                    };
                    Some((key.into(), ty.into()))
                })
                .collect(),
            parse_incomplete,
            closed_enum,
            enum_impls,
            lookup_pages: if matches!(obj.kind, ObjectKind::Table | ObjectKind::TableExtension) {
                obj.properties
                    .iter()
                    .filter(|p| p.name.eq_ignore_ascii_case("lookuppageid"))
                    .map(|p| p.value.trim().into())
                    .collect()
            } else {
                Vec::new()
            },
            obsolete_gone: obj.properties.iter().any(|p| {
                p.name.eq_ignore_ascii_case("obsoletestate")
                    && matches!(
                        p.value.trim().to_ascii_lowercase().as_str(),
                        "moved" | "removed"
                    )
            }),
            internal: obj.properties.iter().any(|p| {
                p.name.eq_ignore_ascii_case("access")
                    && p.value.trim().eq_ignore_ascii_case("internal")
            }),
            symbol_internal: false,
            page_ui: crate::program::page_ui::PageUiDecl {
                editable_setters: editable_setters[obj_ix].clone(),
                ..crate::program::page_ui::PageUiDecl::from_properties(obj)
            },
        });
        // Computed once per object — same value for every routine in the object.
        let subscriber_instance_manual = read_event_subscriber_instance(obj);
        for r in &obj.routines {
            let has_sub_attr = r.attributes.iter().any(|a| a == "eventsubscriber");
            let event_subscribers: Vec<ParsedSubscriberArgs> = if has_sub_attr {
                r.attributes_parsed
                    .iter()
                    .filter(|a| a.name.eq_ignore_ascii_case("eventsubscriber"))
                    // An unreadable one stays, as a gap (engine limits B2).
                    .map(|a| read_event_subscriber_ir(a, &file.ir))
                    .collect()
            } else {
                vec![]
            };
            let publisher_kind = is_event_publisher(r);
            // Only meaningful when `publisher_kind.is_some()`; the parser itself
            // already filters to a publisher attribute (integrationevent /
            // businessevent / internalevent), so this is always `None` on a
            // non-publisher routine.
            let include_sender = publisher_include_sender(r, &file.ir);
            let publisher_isolated = publisher_isolated(r, &file.ir);
            routines.push(RoutineNode {
                id: source_routine_node_id(obj_id.clone(), r),
                name: r.name.as_str().into(),
                is_trigger: matches!(r.kind, RoutineKind::Trigger),
                access: Access::from_modifier(r.access_modifier.as_deref()),
                tier,
                event_subscribers,
                subscriber_instance_manual,
                publisher_kind,
                include_sender,
                publisher_isolated,
                abi_routine_kind: None,
                abi_event_kind: None,
                param_sig_key: param_sig_key(&r.params).into(),
                return_type: r.return_type.as_deref().map(SharedStr::from),
                return_type_id: None,
                abi_overload_collapsed: false,
                source_overload_aliased: false,
                returns_vary: false,
                preproc_context: r.preproc_context().into(),
                // Stamped by the build that owns the dedup population.
                source_unit: None,
                // SOURCE routine: parameter metadata for arg-type dispatch
                // lives in `DeclSurface`/`RoutineMeta`, never here — see
                // `RoutineNode::abi_params`'s doc.
                abi_params: AbiParams::Missing,
                // Attached from the app's symbols, when it has them
                // (`build::attach_symbol_method_ids`).
                abi_method_id: None,
            });
        }
    }
}

/// Maximal hand-built nodes, shared by this module's round-trip tests and by
/// `crate::program::pack`'s fixture.
///
/// They live outside `mod tests` so the pack codec's `sample_pack()` can reach
/// them: a pack whose `objects`/`routines` are `vec![]` would leave the bulk of
/// the payload the spec §13 gate prices proven only through `serde_json` — and
/// postcard is not self-describing, so a JSON round trip is not evidence about
/// the binary one (fix round 1, #M-2).
///
/// Every optional field carries a real value, including combinations no real
/// object produces (`source_table` is Page/Report-only and `table_no` is
/// Codeunit-only, yet both are set; the routine mixes SOURCE-only and ABI-only
/// values). These are serde probes, not `extract_nodes` output samples — the
/// point is that no field is a `None`/`vec![]` standing in for a type the pack
/// actually persists.
#[cfg(test)]
pub(crate) mod test_fixtures {
    use super::*;
    use crate::snapshot::TrustTier;

    #[must_use]
    pub(crate) fn fully_populated_routine_node() -> RoutineNode {
        RoutineNode {
            id: RoutineNodeId {
                object: ObjectNodeId {
                    app: crate::program::node::AppRef(7),
                    kind: al_syntax::ir::ObjectKind::Codeunit,
                    key: crate::program::node::ObjKey::Id(50100),
                },
                name_lc: "dothing".into(),
                enclosing_member_lc: Some("no.".into()),
                params_count: 2,
                sig_fp: 0xDEAD_BEEF_CAFE_F00D,
                request_page: false,
            },
            name: "DoThing".into(),
            is_trigger: false,
            access: Access::Internal,
            tier: TrustTier::EmbeddedSource,
            // Fix round 1 (#I-1): a hand-built fixture with an empty Vec / None
            // here never exercises ParsedSubscriberArgs's, PublisherKind's,
            // AbiRoutineKind's or edge::AbiEventKind's own (de)serialize impls —
            // 4 of the 16 types this task exists to make serializable would have
            // had ZERO round-trip coverage anywhere in the repo despite being
            // exactly what Task 5 persists. Populated with real values below.
            event_subscribers: vec![ParsedSubscriberArgs {
                publisher_object_type: "codeunit".into(),
                publisher_name: "sales-post".into(),
                // Maximal: set although a real attribute carries a name OR a number.
                publisher_id: Some(80),
                event_name: "onbeforepostsalesdoc".into(),
                element: Some("no.".into()),
                skip_on_missing_license: true,
                skip_on_missing_permission: false,
                element_text: Some("No.".into()),
                builds: Default::default(),
            }],
            subscriber_instance_manual: true,
            publisher_kind: Some(PublisherKind::Business),
            include_sender: Some(false),
            publisher_isolated: true,
            abi_routine_kind: Some(AbiRoutineKind::EventPublisher),
            abi_event_kind: Some(AbiEventKind::Business),
            param_sig_key: "integer|code[20]".into(),
            return_type: Some("Codeunit \"Sales-Post\"".into()),
            return_type_id: Some(("Sales-Post".into(), 80)),
            abi_overload_collapsed: false,
            source_overload_aliased: true,
            returns_vary: true,
            preproc_context: vec![("CLEAN27".to_string(), false)].into_boxed_slice(),
            // `serde(skip)`: a round trip always gives `None`, so the probe
            // carries `None` here.
            source_unit: None,
            abi_params: AbiParams::Complete(vec![AbiParamRetained {
                name: "Customer".into(),
                type_text: "Record".into(),
                is_var: true,
                is_temporary: true,
                subtype_id: Some(18),
                subtype_raw_name: Some("Customer".into()),
                subtype_tag: SubtypeTag::Full,
                array_dims: None,
            }]),
            abi_method_id: Some(-42),
        }
    }

    #[must_use]
    pub(crate) fn fully_populated_object_node() -> ObjectNode {
        ObjectNode {
            id: ObjectNodeId {
                app: crate::program::node::AppRef(3),
                kind: al_syntax::ir::ObjectKind::Page,
                key: crate::program::node::ObjKey::Id(50100),
            },
            name: "Sales Card".into(),
            declared_id: Some(50100),
            extends_target: Some("Base Card".into()),
            extends_some_builds: vec!["Old Card".into()],
            namespaces: Some(Box::new(ObjectNamespaces {
                own: Some("Fabrikam".into()),
                with_the_file: Some("Fabrikam".into()),
                extends: Some("Contoso.Sales".into()),
                other_names: vec!["Sales Page".into()],
                seen_in_some_builds: true,
                rivals: vec![],
            })),
            implements: vec!["ICustomInterface".into()],
            interface_bases: vec![],
            tier: TrustTier::EmbeddedSource,
            source_table: Some(ObjectRef::Name {
                raw: "Customer".to_string(),
                normalized_lc: "customer".to_string(),
                namespace: None,
            }),
            table_no: Some(ObjectRef::Id(18)),
            source_table_temporary: true,
            source_table_unknown: true,
            presence: Box::default(),
            page_controls: vec![PageControlNode {
                name_lc: "lines".into(),
                kind: PageControlKind::Part,
                target: ObjectRef::Name {
                    raw: "Sales Line Subform".to_string(),
                    normalized_lc: "sales line subform".to_string(),
                    namespace: None,
                },
                hidden: false,
            }],
            fields: vec![FieldNode {
                name_lc: "no.".into(),
                type_text: "Code[20]".into(),
                number: Some(1),
                conditional: false,
                access: Some(Access::Public),
                key_or_flow: true,
                plain_validate: true,
            }],
            dataitems: vec![DataitemNode {
                name_lc: "customer".into(),
                name: "Customer".into(),
                source_table: ObjectRef::Id(18),
            }],
            query_columns: Vec::new(),
            dataset: Default::default(),
            protected_vars: vec![("item".into(), "Record Item".into())],
            parse_incomplete: true,
            // Maximal, not realistic: a Page carries no closure fact.
            closed_enum: true,
            enum_impls: vec![("icustominterface".into(), ObjectRef::Id(50101))],
            lookup_pages: vec!["\"Demo Lookup\"".into()],
            obsolete_gone: true,
            page_ui: Default::default(),
            internal: true,
            symbol_internal: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_fixtures::{fully_populated_object_node, fully_populated_routine_node};
    use super::*;
    use crate::program::node::{AppRef, ObjKey};
    use crate::snapshot::TrustTier;

    /// ENG-1178: copies of one routine whose access differs, whatever their order, and with an
    /// `#if` around the word in one of them.
    #[test]
    fn copies_with_another_access_keep_the_narrowest() {
        use Access::{Internal, Local, Protected, Public, Varies};
        let rows = [
            (vec![Local, Local], Local),
            (vec![Public, Local], Varies(Narrowest::Local)),
            (vec![Public, Internal], Varies(Narrowest::Internal)),
            (vec![Public, Protected], Varies(Narrowest::Protected)),
            (vec![Internal, Protected], Varies(Narrowest::Local)),
            (
                vec![Protected, Varies(Narrowest::Internal)],
                Varies(Narrowest::Local),
            ),
        ];
        for (mut arms, want) in rows {
            assert_eq!(Access::of_arms(&arms), want, "{arms:?}");
            arms.reverse();
            assert_eq!(Access::of_arms(&arms), want, "{arms:?}");
        }
    }

    /// A file with errors may have lost its `namespace` line, so its object's namespace isn't known.
    #[test]
    fn a_file_with_errors_has_no_known_namespace() {
        let mut o = fully_populated_object_node();
        assert!(o.parse_incomplete);
        assert_eq!(o.own_namespace(), None);
        o.parse_incomplete = false;
        assert_eq!(o.own_namespace(), Some("Fabrikam"));
    }

    /// ENG-493: one type as AL reads it, spelled two ways, is one type; two types are never one.
    /// Proofs (2026-12-10, `cargo test -p al-sem --lib same_type_text`), each red, then reverted
    /// and green: a quoted comma read as a separator (the `"A,B"` row); whitespace dropped
    /// between two words (the `Atemporary` row).
    #[test]
    fn same_type_text_reads_types_as_al_does() {
        for (a, b) in [
            ("Record Customer", "record \"Customer\""),
            ("Option A,B,Open", "option a, b, OPEN"),
            (
                "Record \"Sales Header\" temporary",
                "Record \"sales header\"  Temporary",
            ),
        ] {
            assert!(same_type_text(a, b), "{a} = {b}");
        }
        for (a, b) in [
            ("Option \"A,B\",Open", "Option A,B,Open"),
            ("Record Atemporary", "Record A temporary"),
            ("Option A,B", "Option AB"),
            ("Record \"A B\"", "Record AB"),
            ("Option \"A\"\"B\",Mid,AB", "Option AB,Mid,\"A\"\"B\""),
            ("Record \"A temporary\"", "Record A temporary"),
            ("Option \",\",A", "Option ,,A"),
        ] {
            assert!(!same_type_text(a, b), "{a} != {b}");
        }
    }

    #[test]
    fn routine_node_survives_a_json_round_trip_with_every_field_populated() {
        let node = fully_populated_routine_node();

        let json = serde_json::to_string(&node).expect("serialize");
        let back: RoutineNode = serde_json::from_str(&json).expect("deserialize");

        // sig_fp specifically: it spans the full u64 range and JSON numbers are
        // IEEE-754 doubles, exact only to 2^53. RoutineNodeId already routes it
        // through a decimal string for this reason; assert the value survives.
        //
        // A pure-Rust round trip through `serde_json` cannot by itself prove this:
        // `serde_json` parses an unquoted JSON integer literal exactly into a typed
        // `u64` field regardless of magnitude, so a round-trip-only assertion is
        // blind to whether `sig_fp` went over the wire as a JSON number or a JSON
        // string (discrimination proof, Task 4 Step 6 — the value-only assertion
        // below came back GREEN even after deleting `#[serde(with =
        // "sig_fp_as_string")]` and even at `u64::MAX`). The actual hazard this
        // field's `serde(with = ...)` guards against is a NON-Rust consumer (a
        // JS-based LSP client's `JSON.parse`) decoding a bare JSON number as an
        // IEEE-754 double — so the only assertion that can discriminate on THAT
        // hazard is one that inspects the WIRE SHAPE directly: sig_fp must appear
        // as a quoted JSON string, never a bare number. `assert_eq!(back, node)`
        // below does NOT subsume this — value equality alone cannot see how a
        // number reached that value on the wire.
        assert!(
            json.contains("\"sig_fp\":\"16045690984503111693\""),
            "sig_fp must serialize as a quoted JSON string (decimal, lossless for \
             non-Rust consumers), not a bare JSON number; got: {json}"
        );
        // Fix round 1 (#M-3): one whole-struct comparison instead of a hand-listed
        // subset — every field participates (RoutineNode now derives PartialEq),
        // so a future field addition is covered automatically rather than needing
        // a matching assert_eq! line added by hand and possibly forgotten.
        assert_eq!(back, node);
    }

    /// Fix round 1 (#M-2): `ObjectNode` is half of Task 4's stated Produces
    /// (`ObjectNode` and `RoutineNode` both implement `Serialize`/
    /// `Deserialize<'de>`) but had no round-trip test at all. Mirrors the
    /// `RoutineNode` test above: a hand-built node with every field
    /// populated (never an empty `Vec`/`None` standing in for a type this
    /// task exists to make serializable), one whole-struct `assert_eq!`
    /// rather than a hand-listed subset. Closes round-trip coverage for
    /// `ObjectRef`, `PageControlKind`, `PageControlNode`, `DataitemNode`,
    /// `FieldNode` and `ObjectNode` itself.
    ///
    /// `source_table` (Page/PageExtension/Report/ReportExtension-only) and
    /// `table_no` (Codeunit-only) are both populated on this ONE fixture
    /// even though no real object ever carries both at once — same
    /// precondition-over-realism choice the `RoutineNode` fixture already
    /// makes (it mixes SOURCE-only and ABI-only field values on one node):
    /// this is a serde round-trip probe, not a `extract_nodes` output
    /// sample, so every optional field gets a real value regardless of
    /// which real object shape would produce that exact combination.
    #[test]
    fn object_node_survives_a_json_round_trip_with_every_field_populated() {
        let node = fully_populated_object_node();

        let json = serde_json::to_string(&node).expect("serialize");
        let back: ObjectNode = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, node);
    }

    #[test]
    fn extracts_object_and_routines_with_access() {
        let src = r#"
codeunit 50100 "Sales Helper"
{
    procedure Post() begin end;
    local procedure Helper() begin end;
}
"#;
        let file = al_syntax::parse(src);
        let mut objs = Vec::new();
        let mut routs = Vec::new();
        extract_nodes(
            AppRef(0),
            &file,
            TrustTier::Workspace,
            &mut objs,
            &mut routs,
        );
        assert_eq!(objs.len(), 1);
        assert_eq!(objs[0].id.key, ObjKey::Id(50100));
        assert_eq!(objs[0].name, "Sales Helper");
        assert_eq!(routs.len(), 2);
        let post = routs.iter().find(|r| r.id.name_lc == "post").unwrap();
        assert_eq!(post.access, Access::Public);
        let helper = routs.iter().find(|r| r.id.name_lc == "helper").unwrap();
        assert_eq!(helper.access, Access::Local);
        assert!(!post.is_trigger);
    }

    /// Task 2 invariant (b): a source routine `procedure P(): Codeunit X` has
    /// `return_type == Some("Codeunit X")` on its extracted `RoutineNode`
    /// (copied verbatim from `RoutineDecl.return_type`); a routine with no
    /// return type declared stays `None`.
    #[test]
    fn extracts_source_routine_return_type() {
        let src = r#"
codeunit 50100 "Sales Helper"
{
    procedure GetHelper(): Codeunit X begin end;
    procedure Post() begin end;
}
"#;
        let file = al_syntax::parse(src);
        let mut objs = Vec::new();
        let mut routs = Vec::new();
        extract_nodes(
            AppRef(0),
            &file,
            TrustTier::Workspace,
            &mut objs,
            &mut routs,
        );
        let get_helper = routs.iter().find(|r| r.id.name_lc == "gethelper").unwrap();
        assert_eq!(get_helper.return_type.as_deref(), Some("Codeunit X"));
        let post = routs.iter().find(|r| r.id.name_lc == "post").unwrap();
        assert_eq!(post.return_type, None);
    }

    /// Parse `src` and return every extracted `ObjectNode`, document order.
    fn extract_objs(src: &str) -> Vec<ObjectNode> {
        let file = al_syntax::parse(src);
        let mut objs = Vec::new();
        let mut routs = Vec::new();
        extract_nodes(
            AppRef(0),
            &file,
            TrustTier::Workspace,
            &mut objs,
            &mut routs,
        );
        objs
    }

    /// ENG-1201: `Access` or `ObsoleteState` in an `#if` arm, but no other property there, says that
    /// only some builds show the object. Break: either name, or `conditional`, out of the check.
    #[test]
    fn an_access_in_an_arm_is_one_of_some_builds() {
        for (property, in_arm, want) in [
            ("Access = Internal;", true, true),
            ("ObsoleteState = Removed;", true, true),
            ("Caption = 'x';", true, false),
            ("Access = Internal;", false, false),
        ] {
            let (open, close) = if in_arm {
                ("#if A\n", "\n#endif")
            } else {
                ("", "")
            };
            let src = format!(
                "namespace N;\ntable 50100 T\n{{\n{open}    {property}{close}\n    fields {{ field(1; A; Integer) {{ }} }}\n}}\n"
            );
            let o = &extract_objs(&src)[0];
            let said = o.namespaces.as_ref().unwrap().seen_in_some_builds;
            assert_eq!(said, want, "{src}");
        }
    }

    // -- source_table / page_controls (Page) ----------------------------------

    #[test]
    fn page_source_table_name_and_part_control() {
        let src = r#"
page 50100 "Card"
{
    SourceTable = Customer;
    layout { area(Content) { part(Lines; "Sales Line Subform") { } } }
}
"#;
        let objs = extract_objs(src);
        assert_eq!(objs.len(), 1);
        let page = &objs[0];
        assert_eq!(
            page.source_table,
            Some(ObjectRef::Name {
                raw: "Customer".to_string(),
                normalized_lc: "customer".to_string(),
                namespace: None,
            })
        );
        assert!(!page.source_table_temporary);
        assert_eq!(page.table_no, None, "TableNo is Codeunit-only");
        assert_eq!(page.page_controls.len(), 1);
        assert_eq!(
            page.page_controls[0],
            PageControlNode {
                name_lc: "lines".into(),
                kind: PageControlKind::Part,
                target: ObjectRef::Name {
                    raw: "Sales Line Subform".to_string(),
                    normalized_lc: "sales line subform".to_string(),
                    namespace: None,
                },
                hidden: false,
            }
        );
    }

    #[test]
    fn page_source_table_numeric_id() {
        let src = r#"
page 50101 "NumCard"
{
    SourceTable = 36;
    layout { area(Content) { } }
}
"#;
        let objs = extract_objs(src);
        assert_eq!(objs[0].source_table, Some(ObjectRef::Id(36)));
        assert!(!objs[0].source_table_temporary);
    }

    #[test]
    fn source_table_trailing_temporary_marker_stripped() {
        let src = r#"
page 50102 "TempCard"
{
    SourceTable = Customer, Temporary;
    layout { area(Content) { } }
}
"#;
        let objs = extract_objs(src);
        assert_eq!(
            objs[0].source_table,
            Some(ObjectRef::Name {
                raw: "Customer".to_string(),
                normalized_lc: "customer".to_string(),
                namespace: None,
            }),
            "the temporary marker must not leak into the resolved name"
        );
        assert!(objs[0].source_table_temporary);
    }

    /// S9.0e: a namespace-qualified `SourceTable` names its last segment; a dot
    /// inside a quoted name is part of it.
    #[test]
    fn source_table_namespace_qualified_names_its_last_segment() {
        let src = r#"
page 50104 "NsCard"
{
    SourceTable = Microsoft.Finance."Acc. Schedule Line";
    layout { area(Content) { } }
}
"#;
        let objs = extract_objs(src);
        assert_eq!(
            objs[0].source_table,
            Some(ObjectRef::Name {
                raw: "Acc. Schedule Line".to_string(),
                normalized_lc: "acc. schedule line".to_string(),
                namespace: None,
            })
        );
    }

    #[test]
    fn page_controls_preserve_document_order() {
        let src = r#"
page 50103 "MultiControl"
{
    SourceTable = Customer;
    layout
    {
        area(Content)
        {
            part(First; "Part A") { }
            systempart(Second; Notes) { }
            usercontrol(Third; "MyAddIn") { }
        }
    }
}
"#;
        let objs = extract_objs(src);
        let controls = &objs[0].page_controls;
        assert_eq!(controls.len(), 3);
        assert_eq!(controls[0].name_lc, "first");
        assert_eq!(controls[0].kind, PageControlKind::Part);
        assert_eq!(controls[1].name_lc, "second");
        assert_eq!(controls[1].kind, PageControlKind::SystemPart);
        assert_eq!(controls[2].name_lc, "third");
        assert_eq!(controls[2].kind, PageControlKind::UserControl);
    }

    // -- table_no (Codeunit) ---------------------------------------------------

    #[test]
    fn codeunit_table_no_name() {
        let src = r#"
codeunit 50104 "Item Helper"
{
    TableNo = Item;
}
"#;
        let objs = extract_objs(src);
        assert_eq!(
            objs[0].table_no,
            Some(ObjectRef::Name {
                raw: "Item".to_string(),
                normalized_lc: "item".to_string(),
                namespace: None,
            })
        );
        assert_eq!(objs[0].source_table, None, "SourceTable is not Codeunit");
        assert!(objs[0].page_controls.is_empty());
    }

    // -- Table: no node-fidelity fields -----------------------------------------

    #[test]
    fn table_object_has_no_node_fidelity_fields() {
        let src = r#"
table 50105 "Plain Table"
{
    fields { field(1; "No."; Code[20]) { } }
}
"#;
        let objs = extract_objs(src);
        assert_eq!(objs[0].source_table, None);
        assert_eq!(objs[0].table_no, None);
        assert!(!objs[0].source_table_temporary);
        assert!(objs[0].page_controls.is_empty());
    }

    // -----------------------------------------------------------------------
    // Task 3 (preprocessor foundations plan): singular-property conflict
    // degrade — `al_syntax::lower`'s union-read now surfaces a `#if`-wrapped
    // SourceTable/TableNo from EVERY branch; this layer must fail-closed
    // degrade a genuine cross-branch DISAGREEMENT rather than pick one
    // (first/last-wins is the cardinal sin this fix exists to prevent).
    // -----------------------------------------------------------------------

    #[test]
    fn conflicting_preproc_source_table_branches_degrade_to_none() {
        let src = r#"
page 50106 "Conflicting Prop"
{
#if FOO
    SourceTable = Customer;
#else
    SourceTable = Vendor;
#endif

    layout
    {
    }
}
"#;
        let objs = extract_objs(src);
        assert_eq!(
            objs[0].source_table, None,
            "conflicting #if/#else SourceTable values must degrade to None, \
             never silently pick the first (or last) branch"
        );
        assert!(
            !objs[0].source_table_temporary,
            "a degraded SourceTable must never carry a stale temporary flag"
        );
    }

    #[test]
    fn conflicting_preproc_table_no_branches_degrade_to_none() {
        let src = r#"
codeunit 50107 "Conflicting TableNo"
{
#if FOO
    TableNo = Customer;
#else
    TableNo = Vendor;
#endif
}
"#;
        let objs = extract_objs(src);
        assert_eq!(
            objs[0].table_no, None,
            "conflicting #if/#else TableNo values must degrade to None"
        );
    }

    /// A whole-value `#if` (`TableNo = #if X A; #else B; #endif`, grammar G6) is ONE
    /// `property` node. Its arms must reach the degrade as separate values: as one
    /// entry holding the directive text it parsed as a confident single name.
    #[test]
    fn conflicting_whole_value_preproc_properties_degrade_to_none() {
        let src = r#"
codeunit 50110 "Whole Value TableNo"
{
    TableNo =
#if CLEAN25
        Customer;
#else
        Vendor;
#endif
}

page 50111 "Whole Value SourceTable"
{
    SourceTable =
#if CLEAN25
        Customer
#elif CLEAN26
#if CLEAN27
        "Sales Header"
#else
        Item
#endif
#endif
        ;

    layout
    {
    }
}
"#;
        let objs = extract_objs(src);
        assert_eq!(objs[0].table_no, None, "TableNo arms conflict");
        assert_eq!(objs[1].source_table, None, "SourceTable arms conflict");
    }

    /// Control: a whole-value `#if` whose arms agree keeps the value.
    #[test]
    fn agreeing_whole_value_preproc_property_keeps_the_value() {
        let src = r#"
codeunit 50112 "Agreeing TableNo"
{
    TableNo =
#if CLEAN25
        Customer;
#else
        CUSTOMER;
#endif
}
"#;
        let objs = extract_objs(src);
        assert!(
            matches!(&objs[0].table_no, Some(ObjectRef::Name { normalized_lc, .. }) if normalized_lc == "customer"),
            "agreeing arms keep the value"
        );
    }

    #[test]
    fn identical_preproc_source_table_branches_are_not_a_conflict() {
        // Both #if/#else branches declare the SAME value — a textual
        // duplication, not a genuine disagreement — so this must resolve
        // normally (never degrade a non-conflict).
        let src = r#"
page 50108 "Same Value Both Branches"
{
#if FOO
    SourceTable = Customer;
#else
    SourceTable = Customer;
#endif

    layout
    {
    }
}
"#;
        let objs = extract_objs(src);
        assert_eq!(
            objs[0].source_table,
            Some(ObjectRef::Name {
                raw: "Customer".to_string(),
                normalized_lc: "customer".to_string(),
                namespace: None,
            }),
            "identical values across branches must resolve, not degrade"
        );
    }

    #[test]
    fn preproc_same_table_different_case_branches_are_not_a_conflict() {
        // AL object-name references are case-insensitive: two `#if` branches
        // naming the SAME table with different casing (`Customer` vs
        // `CUSTOMER`) must resolve, not degrade — a derived `PartialEq` on
        // `(ObjectRef, bool)` would compare the `raw` display text too and
        // wrongly treat this as a genuine conflict (review nit fix,
        // `object_ref_pair_conflicts` compares `normalized_lc` identity, not
        // raw text).
        let src = r#"
page 50109 "Same Table Different Case"
{
#if FOO
    SourceTable = Customer;
#else
    SourceTable = CUSTOMER;
#endif

    layout
    {
    }
}
"#;
        let objs = extract_objs(src);
        assert_eq!(
            objs[0].source_table,
            Some(ObjectRef::Name {
                raw: "Customer".to_string(),
                normalized_lc: "customer".to_string(),
                namespace: None,
            }),
            "same-table-different-case across branches must resolve (semantic \
             identity via normalized_lc), never degrade on raw-text case \
             difference"
        );
    }

    #[test]
    fn preproc_differing_temporary_marker_is_still_a_conflict() {
        // Same table name, but one branch marks `temporary` and the other
        // doesn't — a real semantic difference the `is_temporary` bool
        // component must still catch after switching the name comparison
        // to normalized_lc-only.
        let src = r#"
page 50110 "Temporary Marker Conflict"
{
#if FOO
    SourceTable = Customer;
#else
    SourceTable = Customer temporary;
#endif

    layout
    {
    }
}
"#;
        let objs = extract_objs(src);
        assert_eq!(
            objs[0].source_table, None,
            "a differing temporary marker across branches must still degrade \
             to None even though the table name identity matches"
        );
    }

    // -- #264: the closed-enum fact -------------------------------------------

    /// `enum_closure` of the first object in `src`, entries as
    /// `(interface, codeunit name lowercased)` for readable asserts.
    fn closure(src: &str, parse_incomplete: bool) -> (bool, Vec<(String, String)>) {
        let file = al_syntax::parse(src);
        let (closed, impls) = enum_closure(&file.objects[0], parse_incomplete);
        let impls = impls
            .into_iter()
            .map(|(iface, r)| match r {
                ObjectRef::Name { normalized_lc, .. } => (iface.name.to_string(), normalized_lc),
                ObjectRef::Id(n) => (iface.name.to_string(), n.to_string()),
            })
            .collect();
        (closed, impls)
    }

    /// One interface, one value mapped, with `props` as extra object properties.
    fn demo_enum(props: &str) -> String {
        format!(
            r#"
enum 50102 "Demo Kind" implements "Demo Strategy"
{{
{props}
    value(0; Fast) {{ Implementation = "Demo Strategy" = "Demo Impl"; }}
}}
"#
        )
    }

    fn demo_impl() -> Vec<(String, String)> {
        vec![("demo strategy".to_string(), "demo impl".to_string())]
    }

    #[test]
    fn enum_closure_absent_extensible_is_closed() {
        assert_eq!(closure(&demo_enum(""), false), (true, demo_impl()));
    }

    #[test]
    fn enum_closure_false_is_closed() {
        let src = demo_enum("    Extensible = false;");
        assert_eq!(closure(&src, false), (true, demo_impl()));
    }

    #[test]
    fn enum_closure_true_is_open() {
        let src = demo_enum("    Extensible = true;");
        assert_eq!(closure(&src, false), (false, vec![]));
    }

    #[test]
    fn enum_closure_unknown_value_is_open() {
        let src = demo_enum("    Extensible = maybe;");
        assert_eq!(closure(&src, false), (false, vec![]));
    }

    /// T15: `#if` arms that disagree on `Extensible` — some build is extensible.
    #[test]
    fn enum_closure_if_arms_disagree_is_open() {
        let src =
            demo_enum("#if X\n    Extensible = false;\n#else\n    Extensible = true;\n#endif");
        assert_eq!(closure(&src, false), (false, vec![]));
    }

    /// T17: a file that hit error recovery cannot back a closed claim.
    #[test]
    fn enum_closure_recovered_file_is_open() {
        assert_eq!(closure(&demo_enum(""), true), (false, vec![]));
    }

    /// An enum that implements no interface carries no closure fact: the fact
    /// is only ever read for a dispatch over an interface it implements.
    #[test]
    fn enum_closure_without_interfaces_is_open() {
        let src = r#"
enum 50102 "Plain Kind"
{
    Extensible = false;
    value(0; A) { }
}
"#;
        assert_eq!(closure(src, false), (false, vec![]));
    }

    /// Task 2 review (namespace): the graph holds no namespaces, so a qualified
    /// implementation (`Ns2."Demo Impl"`) could resolve to a same-named codeunit
    /// in ANOTHER namespace. It cannot be checked, so the enum stays open.
    #[test]
    fn enum_closure_namespace_qualified_implementation_is_open() {
        let src = demo_enum("").replace(r#"= "Demo Impl""#, r#"= Ns2."Demo Impl""#);
        assert!(
            src.contains("Ns2."),
            "precondition: the reference is qualified"
        );
        assert_eq!(closure(&src, false), (false, vec![]));
    }

    /// A non-Enum object (no `Extensible` property either) is never closed.
    #[test]
    fn enum_closure_non_enum_is_open() {
        let src = r#"
codeunit 50101 "Demo Impl" implements "Demo Strategy"
{
}
"#;
        assert_eq!(closure(src, false), (false, vec![]));
    }

    #[test]
    fn enum_closure_value_without_mapping_or_default_is_open() {
        let src = r#"
enum 50102 "Demo Kind" implements "Demo Strategy"
{
    value(0; Fast) { Implementation = "Demo Strategy" = "Demo Impl"; }
    value(1; Slow) { }
}
"#;
        assert_eq!(closure(src, false), (false, vec![]));
    }

    /// T32 (fact half): `DefaultImplementation` covers an unmapped value, and both
    /// it and `UnknownValueImplementation` are implementations a call can reach.
    #[test]
    fn enum_closure_default_and_unknown_are_mapped() {
        let src = r#"
enum 50102 "Demo Kind" implements "Demo Strategy"
{
    DefaultImplementation = "Demo Strategy" = "Demo Default";
    UnknownValueImplementation = "Demo Strategy" = "Demo Unknown";
    value(0; Fast) { Implementation = "Demo Strategy" = "Demo Impl"; }
    value(1; Slow) { }
}
"#;
        let (closed, impls) = closure(src, false);
        assert!(closed);
        for c in ["demo impl", "demo default", "demo unknown"] {
            assert!(
                impls.contains(&("demo strategy".to_string(), c.to_string())),
                "{c} missing from {impls:?}"
            );
        }
    }

    /// Review Focus 4: an enum implementing two interfaces is closed only when
    /// every value maps BOTH (or the enum has a default for the missing one).
    #[test]
    fn enum_closure_maps_each_implemented_interface() {
        let both = r#"
enum 50102 K implements I, J
{
    value(0; A) { Implementation = I = "A I", J = "A J"; }
    value(1; B) { Implementation = I = "B I", J = "B J"; }
}
"#;
        let (closed, impls) = closure(both, false);
        assert!(closed);
        assert_eq!(impls.iter().filter(|(i, _)| i == "i").count(), 2);
        assert_eq!(impls.iter().filter(|(i, _)| i == "j").count(), 2);

        let missing_j = r#"
enum 50102 K implements I, J
{
    value(0; A) { Implementation = I = "A I", J = "A J"; }
    value(1; B) { Implementation = I = "B I"; }
}
"#;
        assert_eq!(closure(missing_j, false), (false, vec![]));
    }

    /// Review Focus 5: a value inside `#if` still contributes its implementation.
    #[test]
    fn enum_closure_includes_conditional_values() {
        let src = r#"
enum 50102 K implements I
{
    value(0; A) { Implementation = I = "Impl A"; }
#if CLEAN27
    value(1; X) { Implementation = I = "Impl X"; }
#endif
}
"#;
        let (closed, impls) = closure(src, false);
        assert!(closed);
        assert!(
            impls.contains(&("i".to_string(), "impl x".to_string())),
            "{impls:?}"
        );
    }

    /// Task 1 review I1: an `#if` between implementation list elements stays raw
    /// text holding the directive. It cannot be read, so the enum stays open,
    /// even though the defaults would cover every interface without that value's
    /// pairs: a reader that skips unreadable pairs would close it.
    #[test]
    fn enum_closure_element_if_in_implementation_list_is_open() {
        let src = r#"
enum 50102 K implements I, J
{
    DefaultImplementation = I = "Def I", J = "Def J";
    value(0; A)
    {
        Implementation = I = "P"
#if X
        , J = "Q"
#endif
        ;
    }
}
"#;
        assert_eq!(al_syntax::parse(src).parse_status, ParseStatus::Clean);
        assert_eq!(closure(src, false), (false, vec![]));
    }

    #[test]
    fn parse_impl_pairs_reads_pairs_and_rejects_anything_else() {
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(
            parse_impl_pairs(r#""I" = "Impl, A", J = Ns."Impl=J""#),
            Some(vec![
                pair(r#""I""#, r#""Impl, A""#),
                pair("J", r#"Ns."Impl=J""#)
            ])
        );
        for bad in [
            "",
            r#""I""#,
            r#""I" = "#,
            r#"= "P""#,
            r#""I" = "P" = "Q""#,
            r#""I" = "P",, J = "Q""#,
            "\"I\" = \"P\"\n#if X\n, J = \"Q\"\n#endif",
            r#""I" = /* c */ "P""#,
            r#""I" = "P"#,
        ] {
            assert_eq!(parse_impl_pairs(bad), None, "{bad:?}");
        }
    }
}
