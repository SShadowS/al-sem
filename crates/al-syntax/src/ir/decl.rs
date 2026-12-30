//! IR declarations: objects, routines, parameters, variables.
//!
//! Types are kept as raw strings here (e.g. `"Record Customer"`, `"Code[20]"`);
//! the engine parses/resolves them (that is resolver work, not syntax). `globals`
//! and `locals` include declarations from BOTH `#if`/`#else` branches.

use super::{BlockId, Origin};

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ObjectDecl {
    pub kind: ObjectKind,
    /// Object number where the grammar provides one (codeunit/table/page/...).
    pub id: Option<i64>,
    pub name: String,
    /// ENG-1201: the names that the other `#if` arms of its header give it.
    pub other_names: Vec<String>,
    pub routines: Vec<RoutineDecl>,
    pub globals: Vec<VarDecl>,
    /// The names (unquoted, as written) of the [`Self::globals`] declared in a
    /// `protected var` section, document order: an extension of this object can
    /// read them.
    pub protected_globals: Vec<String>,
    /// Object-level properties (`SourceTable`, `TableNo`, `PageType`, …) in source
    /// order. Needed by the engine to seed implicit-`Rec` table resolution and object
    /// classification; the value is the raw value text (trimmed).
    pub properties: Vec<ObjectProperty>,
    /// Report `dataitem(Name; "Source Table")` and XmlPort `tableelement(Name; Table)`
    /// declarations (name, source-table), both unquoted, document order —
    /// Report/ReportExtension/XmlPort only (empty otherwise). The name is in scope as a
    /// record var across ALL the object's routines, so
    /// the engine seeds each as a record variable in every routine. Distinct from a
    /// dataitem trigger's per-dataitem implicit `Rec` (see
    /// [`RoutineDecl::dataitem_source_table`]).
    pub dataitems: Vec<(String, String)>,
    /// ENG-163: parallel to [`Self::dataitems`], each source table as written
    /// where its name alone loses something: a qualified report dataitem table
    /// is its raw text (`Ns."T"`), every other one the same unquoted name
    /// (review sol r11, matrix check d1). Read by the declared-reference
    /// projection only.
    pub dataitem_tables_written: Vec<String>,
    /// The [`Self::dataitems`] names (as declared) whose own properties set
    /// `UseTemporary = true`: the record behind the name is temporary.
    pub temporary_dataitems: Vec<String>,
    /// Query `column(Name; "Source Field")` declarations, as (column name, enclosing
    /// dataitem's source table, source field, whether only some builds have it), names
    /// unquoted, document order — Query only (empty otherwise). A column has its source
    /// field's type (alc 18.0.41.45789: assigning an Enum-field column to a `Date` fails
    /// AL0122 naming the enum), but for one with a `Method` property: its type is not
    /// modelled, so its source field is empty.
    pub query_columns: Vec<(String, String, String, bool)>,
    /// The tables the platform reads or writes by itself when the object runs (B6):
    /// every report `dataitem` (Report / ReportExtension), XmlPort `tableelement` and
    /// query `dataitem`, nested ones included, `#if` arms included (every arm),
    /// document order. Empty for every other object kind.
    pub dataset_items: Vec<DatasetItemDecl>,
    /// The `extends <Target>` target name (unquoted) for an extension object
    /// (Table/Page/Report/Enum/PermissionSet extension), else `None`.
    pub extends_target: Option<String>,
    /// ENG-163: the namespace an `extends` target is qualified with
    /// (`extends Contoso.Sales."Customer X"` → `Contoso.Sales`); `None` when it
    /// is not qualified.
    pub extends_namespace: Option<String>,
    /// ENG-1201: another `#if` arm of the header names the base without a namespace, so only some
    /// builds have [`Self::extends_namespace`].
    pub extends_namespace_in_some_builds: bool,
    /// ENG-163: the namespace the file declares (`namespace A.B;`), `Some("")`
    /// when it declares none (the global namespace), `None` when its only
    /// `namespace` line sits in an `#if` arm, so a build may have another
    /// (Fable r11).
    pub namespace: Option<String>,
    /// ENG-1285: where [`Self::namespace`] isn't known because one `#if` holds the whole file, the
    /// namespace in the builds that have the file.
    pub namespace_with_the_file: Option<String>,
    /// ENG-163: the namespaces the file imports (`using A.B;`) in every build,
    /// in order. alc ignores them in a file that declares no namespace
    /// (AL0789).
    pub using_namespaces: Vec<String>,
    /// ENG-163: the namespaces the file imports in an `#if` arm only, so only
    /// some builds have them (review sol r12, finding 3).
    pub using_namespaces_in_arms: Vec<String>,
    /// ENG-163 (Fable r15): `#pragma implicitwith disable` in effect for the
    /// whole object (`Some(true)`: a bare name never binds the host's field,
    /// as under the app's `NoImplicitWith`), not in effect (`Some(false)`, the
    /// default), or not known (`None`: the last `implicitwith` pragma before the
    /// object sits in an `#if` arm, or names no known state). ENG-595: the state
    /// in force at the object's header, read from the last pragma BEFORE the
    /// object; a pragma inside the object does not change it (alc 18.0.41, probes
    /// `fr4/inside`, `partial`, `partial2`: a page, a `TableNo` `OnRun` and a
    /// report's own triggers keep the header's state). A request page has its
    /// own: [`Self::request_page_implicit_with_off`].
    pub implicit_with_off: Option<bool>,
    /// ENG-595: the `requestpage` sections (report, XMLport, report extension), every `#if`
    /// arm's, document order; empty for every other kind. A routine whose origin starts
    /// inside one is the request page's (its own triggers and its controls' triggers).
    pub request_pages: Vec<Origin>,
    /// ENG-595: the `implicitwith` state in force at the `requestpage` keyword (the last
    /// pragma before it, inside the object or before it), read as [`Self::implicit_with_off`]
    /// reads the header's: `None` when that pragma sits in an `#if` arm or names no known
    /// state, or when two request pages (`#if` arms) read differently. alc 18.0.41 (probe
    /// `partial2`): a request page's routines see its table when this state OR the object's
    /// is on; the object's other routines only when the object's is on. Equal to
    /// [`Self::implicit_with_off`] when there is no request page.
    pub request_page_implicit_with_off: Option<bool>,
    /// ENG-595: a report's or XMLport's request-page `SourceTable` value(s) as written (quotes
    /// and any namespace kept), one per `#if` arm; empty for every other kind and when the
    /// request page declares none. A bare call in the object looks in that table first (alc
    /// 18.0.41). For a report, the same values as [`ObjectDeclaredRefs::request_page_tables`]
    /// (which skips XMLports), read without that pass.
    pub request_page_tables: Vec<String>,
    /// ENG-595: some build may have no implicit record table: a page's `SourceTable`, a
    /// codeunit's `TableNo`, or a report's or XMLport's request page `SourceTable`, is set in
    /// some `#if` arms only (for a request page also: the request page sits in an arm). A bare
    /// call there is undecided.
    pub source_table_in_some_builds: bool,
    /// ENG-163: parallel to `keys`: the key's member list holds an `#if` group,
    /// or its header is split across arms, or it sits in an arm, so some
    /// builds may declare other members (review sol r11).
    pub keys_conditional: Vec<bool>,
    /// ENG-764: parallel to `keys`: the key's `Enabled` property. `Some(true)` when it has none
    /// (the default), `Some(false)` for a key disabled in every build, `None` when that is not
    /// known: set in an `#if` arm, more than once, or to no literal.
    pub keys_enabled: Vec<Option<bool>>,
    /// Interface names from an `implements` clause (unquoted, document order) — for
    /// Codeunit / Enum / Interface objects; empty otherwise.
    pub implements: Vec<String>,
    /// An interface's `extends` list (`interface IBaz extends IBar, NS.IQux`): the base
    /// interface names, unquoted, a qualified name read as its last segment, every `#if`
    /// arm's (a union, as for [`Self::implements`]), document order. Interface only,
    /// empty otherwise. GRM-05 (grammar 5.4.0); read by the engine's interface
    /// inheritance (ENG-142: `ObjectNode::interface_bases`) and by d19 (ENG-151).
    pub interface_extends: Vec<String>,
    /// Parallel to [`Self::implements`] (ENG-152): each reference's leading
    /// segments, `.`-joined (`NsA` of `NsA.IDup`; the `#<guid>#` app marker
    /// synthesized text writes as `"#<guid>#"."IDup"`), or `None` for a bare name.
    pub implements_qualifiers: Vec<Option<String>>,
    /// Parallel to [`Self::interface_extends`], as [`Self::implements_qualifiers`].
    pub interface_extends_qualifiers: Vec<Option<String>>,
    /// Page controls (`part` / `systempart` / `usercontrol` sections) in document
    /// order — Page / PageExtension only. Resolves `CurrPage.<control>…` member calls.
    pub page_controls: Vec<PageControl>,
    /// Table fields (Table / TableExtension only), document order. The engine assigns
    /// the internal/stable ids; the IR carries the raw extracted shape.
    pub fields: Vec<FieldDecl>,
    /// Table keys (Table / TableExtension only) — each the member field NAMES (unquoted,
    /// lowercased) in declaration order; the engine resolves them to field ids.
    pub keys: Vec<Vec<String>>,
    /// The raw value of every `RunObject` property anywhere in the object outside
    /// code (page and page-extension actions, report-extension and other members),
    /// one entry per `#if` arm, document order: `Page "Customer Card"`,
    /// `Codeunit 50100`, … A user or a `TestPage` action opens that object.
    pub run_objects: Vec<String>,
    /// ENG-312: every name an expression outside the object's routines may call,
    /// document order, every `#if` arm's. Page, report, XmlPort and table kinds
    /// and their extensions. Of every kind: those [`DeclaredCall::in_code`] (ENG-581).
    pub declared_calls: Vec<DeclaredCall>,
    /// ENG-1226: an expression outside the object's routines (those [`Self::declared_calls`] reads, any
    /// `#if` arm's) divides by something other than a written number that isn't 0.
    pub expression_divides: bool,
    /// The `value(<n>; <Name>)` declarations of an Enum or EnumExtension
    /// object, document order, values inside `#if` wrappers included (every
    /// arm). Empty for every other object kind.
    pub enum_values: Vec<EnumValueDecl>,
    /// Every page action declared anywhere in the object outside code, document
    /// order: `action`, `systemaction`, `fileuploadaction` and `customaction`
    /// declarations, nested in `area(…)` / `group(…)`, in page-extension `add*(…)`
    /// blocks, in `#if` arms (every arm) and in a report's request page. A
    /// page-extension `modify(X)` block is not a declaration and gives no entry.
    pub actions: Vec<ActionDecl>,
    /// ENG-256: the object is declared inside an `#if` arm, or its header is
    /// split across arms, so only some builds declare it. Two such
    /// declarations of one kind and id may be alternatives (`#if X … #else …`),
    /// which alc compiles; only declarations outside every arm are sure to
    /// meet in one build.
    pub conditional: bool,
    /// ENG-652: the conditions the `#if` arms around the whole object decide, in
    /// the same encoding as `RoutineDecl::preproc_context` (empty outside every
    /// arm). Every
    /// routine of the object, and every site in it, carries them in its own build
    /// context (`RoutineDecl::preproc_context`).
    pub preproc_context: super::PreprocSymbols,
    pub origin: Origin,
}

/// ENG-163: one object's declared references, from [`crate::declared_refs`]: a
/// pass of its own over a file's syntax tree, run only for the consumers that
/// declare them (`query touches --field`, `explain --field`, the census), never
/// by the lowerer (ENG-163 speed: the walk cost ~1.6 s of CPU per lowering of
/// CDO, paid by every command).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObjectDeclaredRefs {
    /// The object's kind and its start byte, as the lowerer's `ObjectDecl`
    /// has them (one object walk finds both).
    pub kind: ObjectKind,
    pub start: usize,
    /// Every place outside code that names a table field, as written and
    /// unresolved, document order, every `#if` arm's (see [`DeclaredFieldRef`]):
    /// page, page-extension and request-page columns (their source expressions
    /// walked), `CalcFormula` (target and `where`), `TableRelation` (every branch,
    /// its condition and `where`; on table fields, table-extension `modify` blocks
    /// and page controls), `SubPageLink` and `RunPageLink`. Shared (`Arc`): the
    /// model's rows hold this same allocation.
    pub refs: std::sync::Arc<[DeclaredFieldRef]>,
    /// A report's or report extension's request-page `SourceTable` value(s) as
    /// written (quotes and any namespace kept), one per `#if` arm (the host
    /// table of its columns). Empty when no request page declares one.
    pub request_page_tables: Vec<String>,
    /// A page's `SourceTable`, or a report's request-page one, is set in some
    /// builds only (an `#if` without `#else`, or a whole-value `#if` without
    /// one): its columns have no host table in the others.
    pub host_table_absent: bool,
}

/// ENG-163: one declared reference to a table field (see
/// [`ObjectDeclaredRefs::refs`]). Syntax only: the pass records how the field is
/// named, relative to its declaration; the engine decides which table and field.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DeclaredFieldRef {
    pub kind: DeclRefKind,
    pub target: RefTarget,
    /// The table field, control, part or action that declares it, unquoted.
    pub holder: Box<str>,
    pub detail: DeclRefDetail,
    /// Columns only: how the column's source expression names the field.
    pub via: Option<Via>,
    /// In an `#if` arm (or a whole-value `#if`): only some builds have it.
    pub conditional: bool,
    /// The node that names the field (a `where_condition`'s field or value, a
    /// `link_value` side, the column's identifier or member expression, the
    /// `calc_field_reference`, the relation's `qualified_name`).
    pub origin: Origin,
}

/// What a [`DeclaredFieldRef`] is.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum DeclRefKind {
    /// A page or page-extension column.
    Column,
    /// A report or report-extension request-page column.
    RequestPageColumn,
    /// The target of a `CalcFormula` (the field a sum/lookup/… reads; for
    /// `count`/`exist` a table or, read the other way, a field).
    CalcFormulaSource,
    /// A `CalcFormula` `where` condition's left side (a field of the target table).
    CalcFormulaFilter,
    /// A `CalcFormula` `where` value `field(Y)` (a field of the host table).
    CalcFormulaFilterValue,
    /// A `TableRelation` branch's target.
    TableRelationTarget,
    TableRelationFilter,
    TableRelationFilterValue,
    /// The `if (C = …)` condition field of a conditional relation (host table).
    TableRelationCondition,
    /// A `SubPageLink` / `RunPageLink` left side (the linked page's source table).
    LinkFilter,
    /// A `SubPageLink` / `RunPageLink` value `field(Y)` (the host page's table).
    LinkValue,
}

impl DeclRefKind {
    /// The JSON `kind` word.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            DeclRefKind::Column => "column",
            DeclRefKind::RequestPageColumn => "request-page-column",
            DeclRefKind::CalcFormulaSource => "calc-formula-source",
            DeclRefKind::CalcFormulaFilter => "calc-formula-filter",
            DeclRefKind::CalcFormulaFilterValue => "calc-formula-filter-value",
            DeclRefKind::TableRelationTarget => "table-relation-target",
            DeclRefKind::TableRelationFilter => "table-relation-filter",
            DeclRefKind::TableRelationFilterValue => "table-relation-filter-value",
            DeclRefKind::TableRelationCondition => "table-relation-condition",
            DeclRefKind::LinkFilter => "link-filter",
            DeclRefKind::LinkValue => "link-value",
        }
    }
}

/// How a [`DeclaredFieldRef`] names its table and field, as written.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RefTarget {
    /// A field of the declaration's own (host) table: the table field's table, the
    /// page's source table. `bare`: a column names it without `Rec.` (AL binds a
    /// bare name to the field only when the host table has one).
    Host { field: Box<str>, bare: bool },
    /// A `CalcFormula` / `TableRelation` target: every segment, unquoted, nothing
    /// split (`T.F` and `Ns.T` look alike).
    Dotted { segments: Box<[Box<str>]> },
    /// A `where` condition's left side: field `field` of the table the target
    /// `segments` name (the same segments as the target's row).
    InTarget {
        segments: Box<[Box<str>]>,
        field: Box<str>,
    },
    /// `V.F` in a column.
    Variable { var: Box<str>, field: Box<str> },
    /// A link's left side: field `field` of the linked page's source table.
    /// `pages`: the part's target (`Harbour."X"`) or the action's `RunObject` value(s)
    /// (`Page "X"`), as written, one per `#if` arm.
    LinkedPage {
        pages: Box<[Box<str>]>,
        field: Box<str>,
    },
    /// A value the lowerer cannot read (a parse error inside it, an unknown
    /// shape): counted, never dropped.
    Unread { text: Box<str> },
}

/// Per-kind detail of a [`DeclaredFieldRef`]. Unused parts stay `None`.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DeclRefDetail {
    /// `CalcFormula` rows: the function (`None` for one the grammar names but
    /// this list does not).
    pub function: Option<CalcFunction>,
    /// `TableRelation` rows of a relation with more than one branch, or with a
    /// condition: (branch k, of n), 1-based.
    pub branch: Option<(u32, u32)>,
    /// The branch's `if (…)` condition text, as written.
    pub condition: Option<Box<str>>,
    /// `*-filter-value` / `link-value` rows: the value form.
    pub form: Option<ValueForm>,
    /// Link rows: `SubPageLink` or `RunPageLink`.
    pub link: Option<LinkKind>,
}

/// A `CalcFormula` function.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CalcFunction {
    Sum,
    Average,
    Min,
    Max,
    Lookup,
    Count,
    Exist,
}

impl CalcFunction {
    /// From the formula's keyword, any case.
    #[must_use]
    pub fn from_keyword(k: &str) -> Option<Self> {
        use crate::casing::IdentifierFoldExt;
        [
            CalcFunction::Sum,
            CalcFunction::Average,
            CalcFunction::Min,
            CalcFunction::Max,
            CalcFunction::Lookup,
            CalcFunction::Count,
            CalcFunction::Exist,
        ]
        .into_iter()
        .find(|f| k.trim().eq_fold_identifier(f.as_str()))
    }

    /// The keyword, lowercase (the JSON word).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            CalcFunction::Sum => "sum",
            CalcFunction::Average => "average",
            CalcFunction::Min => "min",
            CalcFunction::Max => "max",
            CalcFunction::Lookup => "lookup",
            CalcFunction::Count => "count",
            CalcFunction::Exist => "exist",
        }
    }
}

/// The `field(…)` form of a `where` or link value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ValueForm {
    /// `field(Y)`
    Field,
    /// `field(upperlimit(Y))`
    Upperlimit,
    /// `field(filter(Y))`
    Filter,
    /// `field(upperlimit(filter(Y)))`
    UpperlimitFilter,
}

impl ValueForm {
    /// The JSON word.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            ValueForm::Field => "field",
            ValueForm::Upperlimit => "upperlimit",
            ValueForm::Filter => "filter",
            ValueForm::UpperlimitFilter => "upperlimit-filter",
        }
    }
}

/// Which page link a link row is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LinkKind {
    SubPageLink,
    RunPageLink,
}

impl LinkKind {
    /// The property name (the JSON word).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            LinkKind::SubPageLink => "SubPageLink",
            LinkKind::RunPageLink => "RunPageLink",
        }
    }
}

/// How a column's source expression names a field.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Via {
    /// The whole expression is `Rec.F`.
    Rec,
    /// The whole expression is a bare `F`.
    Bare,
    /// The whole expression is `V.F`.
    Variable,
    /// A field inside a larger expression.
    InExpression,
    /// A field passed to a call, or a call's receiver.
    InCallArgument,
}

impl Via {
    /// The JSON word.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Via::Rec => "rec",
            Via::Bare => "bare",
            Via::Variable => "variable",
            Via::InExpression => "in-expression",
            Via::InCallArgument => "in-call-argument",
        }
    }
}

/// What declares a [`DatasetItemDecl`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DatasetItemKind {
    /// A report or report-extension `dataitem(Name; Table)`.
    ReportDataitem,
    /// An XmlPort `tableelement(Name; Table)`.
    XmlPortTableElement,
    /// A query `dataitem(Name; Table)`.
    QueryDataitem,
}

/// One table of an object's dataset (see [`ObjectDecl::dataset_items`]). Each
/// property is `Some(value)` when every build gives it that value (the AL default
/// when it is not written) and `None` when `#if` arms give it different values or
/// the value is not `true`/`false`.
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DatasetItemDecl {
    pub kind: DatasetItemKind,
    /// The item name, unquoted, as written.
    pub name: String,
    /// The source table, unquoted, as written (a name or a number).
    pub table: String,
    /// `UseTemporary` (report dataitem, XmlPort table element; default `false`).
    pub use_temporary: Option<bool>,
    /// XmlPort table element `AutoSave` (default `true`); `Some(false)` otherwise.
    pub auto_save: Option<bool>,
    /// XmlPort table element `AutoUpdate` (default `false`).
    pub auto_update: Option<bool>,
    /// XmlPort table element `AutoReplace` (default `false`).
    pub auto_replace: Option<bool>,
    pub origin: Origin,
}

/// ENG-312: one name in an expression outside a routine (a page field's or report
/// column's source, a property value) that may be a call: `GetTotal()`,
/// `Helper.Total(Rec)`, and `GetTotal` or `Rec.Total` without parentheses, which may as
/// well be a variable or a field. The engine decides (`program::expression_calls`).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DeclaredCall {
    /// Unquoted, as written.
    pub name: Box<str>,
    /// The text before the dot, as written; `None` for a bare name.
    pub receiver: Option<Box<str>>,
    /// How many arguments the parentheses hold; `None` without parentheses.
    pub args: Option<u16>,
    /// The field, control, column or element that holds the expression, unquoted;
    /// empty for a property of the object itself.
    pub holder: Box<str>,
    /// The property, folded; empty for a source expression; [`Self::IN_CODE`].
    pub property: Box<str>,
    /// The builds that have it, as [`RoutineDecl::preproc_context`].
    pub build: super::PreprocSymbols,
    /// The name itself.
    pub origin: Origin,
}

impl DeclaredCall {
    /// [`Self::property`] of a name in a routine's code that its body may not hold (ENG-581): in an `#if`
    /// inside an expression, of which the body holds one arm at most, in one that splits a statement and
    /// loses the name, or (without any `#if`) in an array's second or later index. No property has this name.
    pub const IN_CODE: &'static str = "#if";

    /// ENG-1186: [`Self::property`] of every name in the code of an extension that only some builds
    /// have. It counts only where another build's copy extends another object: which base a name
    /// means is then not known. No property has this name.
    pub const IN_BODY: &'static str = "#base";

    #[must_use]
    pub fn in_code(&self) -> bool {
        &*self.property == Self::IN_CODE || self.in_body()
    }

    #[must_use]
    pub fn in_body(&self) -> bool {
        &*self.property == Self::IN_BODY
    }
}

/// One page action declaration (`action(Name) { … }` and its kin, see
/// [`ObjectDecl::actions`]): the user gesture, what it says to the user, and the
/// code it runs.
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ActionDecl {
    /// The action name, unquoted, as written.
    pub name: String,
    /// The raw grammar keyword: `action`, `systemaction`, `fileuploadaction` or
    /// `customaction`. Encoded as the text; decoding maps it back into that static set
    /// and refuses any other value (ENG-110).
    #[serde(deserialize_with = "action_kind_de")]
    pub kind: ActionKeyword,
    /// `Caption` text(s), one per textually present `#if` arm (see
    /// [`FieldDecl::caption`] for the text rule).
    pub caption: Vec<String>,
    /// `ToolTip` text(s), same rule.
    pub tooltip: Vec<String>,
    /// The raw `RunObject` value(s), one per `#if` arm, as in
    /// [`ObjectDecl::run_objects`]: `Page "Customer Card"`, `Codeunit 50100`.
    pub run_object: Vec<String>,
    /// Indexes into [`ObjectDecl::routines`] of the triggers declared in this
    /// action (its `OnAction`, one per `#if` arm when the trigger is in one).
    /// Linked by the routine's [`RoutineDecl::enclosing_member`] range.
    pub triggers: Vec<usize>,
    /// The comment run directly above the action (see [`RoutineDecl::doc`]).
    pub doc: Option<String>,
    pub origin: Origin,
}

/// `&'static str` under a name: serde's derive reads a written `&'static str` field as
/// borrowed from the input and would demand `'de: 'static` of every container.
pub type ActionKeyword = &'static str;

/// [`ActionDecl::kind`]'s decoder: the keyword back into its static set.
fn action_kind_de<'de, D: serde::Deserializer<'de>>(d: D) -> Result<&'static str, D::Error> {
    let s = <std::borrow::Cow<'de, str> as serde::Deserialize>::deserialize(d)?;
    ["action", "systemaction", "fileuploadaction", "customaction"]
        .into_iter()
        .find(|k| *k == s)
        .ok_or_else(|| serde::de::Error::custom(format!("unknown action keyword `{s}`")))
}

/// One comment in the source file, as written (see [`super::AlFile::comments`]).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SourceComment {
    /// The comment text with its markers (`// x`, `/// x`, `/* x */`).
    pub text: String,
    /// `true` for a `/* … */` comment, `false` for a `//` line comment.
    pub block: bool,
    /// `true` when nothing but white space comes before the comment on its first
    /// line. A `//` comment after code on the same line (a trailing comment) is
    /// `false`.
    pub own_line: bool,
    pub origin: Origin,
}

/// One enum `value(<n>; <Name>) { … }` declaration.
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EnumValueDecl {
    /// The value name, unquoted, as written.
    pub name: String,
    /// The raw `Implementation` property value (`"I" = "Impl A", "J" = "Impl B"`),
    /// trimmed, one entry per textually present `#if` arm around the property or
    /// its whole value; empty = none declared. An `#if` BETWEEN list elements
    /// (`"I" = "P" #if X , "J" = "Q" #endif`) is not split: that entry keeps the
    /// directive lines in its text, so a consumer must treat text holding `#` as
    /// unreadable (fail open), not parse past it.
    pub implementations: Vec<String>,
    /// ENG-741: the value's ordinal (`value(<n>; …)`); `None` when the number
    /// does not read.
    pub ordinal: Option<i64>,
    /// ENG-741: the value's `Caption`, one entry per `Caption` property (one
    /// per textually present `#if` arm), by [`FieldDecl::option_caption`]'s
    /// rule: `None` for an arm whose value is no plain literal, and for a
    /// property only some builds have.
    pub caption: Vec<Option<String>>,
    pub origin: Origin,
}

/// A page control section (`part` / `systempart` / `usercontrol`).
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PageControl {
    pub name: String,
    /// Raw kind: `"part"` / `"systempart"` / `"usercontrol"`, or `"visibleoverride"`: a
    /// page extension's layout `modify(<name>)` that writes `Visible` (no `target`).
    pub kind: String,
    /// The object's name, without a written namespace.
    pub target: String,
    /// The namespace `target` is written with (`part(Sub; KA.P)`: `KA`).
    pub target_namespace: Option<String>,
    /// `Visible = false` in every build (ENG-828: BC runs no trigger of such a part;
    /// a `Visible` expression, even one that is false, runs them).
    pub hidden: bool,
}

/// A table `field(<no>; <Name>; <Type>) { ... }` declaration. `data_type` is the raw
/// type text; `field_class` is `Normal` / `FlowField` / `FlowFilter` (from the
/// `FieldClass` property); `is_blob_like` flags Blob/Media/MediaSet.
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FieldDecl {
    pub number: i64,
    pub name: String,
    pub data_type: String,
    pub field_class: String,
    pub is_blob_like: bool,
    /// The field's `ObsoleteState` value(s) as written (`Pending`, `Removed`, …),
    /// one per textually present `#if` arm; empty = the field declares none.
    /// More than one = the state differs by preprocessor branch: a consumer must
    /// not pick one (the lowerer's superset rule, see `collect_properties`).
    pub obsolete_state: Vec<String>,
    /// The field's `ObsoleteReason` text(s), quotes stripped, same arm rule.
    pub obsolete_reason: Vec<String>,
    /// ENG-163 (Fable r16): the field's `Access` value(s) (`Internal`, `Local`,
    /// `Protected`, `Public`), same arm rule; empty: `Public`.
    pub access: Vec<String>,
    /// The field's `Caption` text(s), one per textually present `#if` arm. Each is
    /// the property's first string literal, quotes removed and every doubled `''`
    /// read as one `'` (`Caption = 'It''s', Comment = 'c';` gives `It's`). An arm
    /// whose value does not start with a plain literal gives no entry.
    pub caption: Vec<String>,
    /// The field's `ToolTip` text(s), same rule.
    pub tooltip: Vec<String>,
    /// ENG-741: the field's `OptionCaption` text(s) (the whole comma list as
    /// one string: `A,B`), one entry per `OptionCaption` property (one per
    /// textually present `#if` arm). Unlike [`Self::caption`] an arm is never
    /// dropped: an arm whose value is no plain literal is `None`, and so is a
    /// property only some builds may have (`ObjectProperty::conditional`: in
    /// an `#if` arm or a whole-value `#if`), so arms that differ never read as
    /// one agreed text.
    pub option_caption: Vec<Option<String>>,
    /// The field's `CalcFormula` value text(s) as written (`sum("Cust. Ledger
    /// Entry".Amount where(...))`), one per textually present `#if` arm; empty
    /// = none declared. Read by the FlowField read rule (engine limits B5).
    pub calc_formula: Vec<String>,
    /// ENG-741: the field's `TableRelation` value text(s) as written, one per
    /// textually present `#if` arm; empty = none declared. An arm is never
    /// dropped (an empty value stays `""`, which reads as unread). An `#if`
    /// INSIDE the value (`T #if X where(…) #endif`) is not split: its directive
    /// lines stay in the text.
    pub table_relation: Vec<String>,
    /// ENG-741: some `TableRelation` property here is conditional
    /// (`ObjectProperty::conditional`: in an `#if` arm or a whole-value `#if`),
    /// so some build may have another relation or none. Imprecise one way
    /// only: arms that cover every build still set it.
    pub table_relation_in_some_builds: bool,
    /// ENG-741: the field's `OptionMembers`, one entry per property (one per
    /// textually present `#if` arm): the members in ordinal order, read from
    /// the tree's `option_member` nodes (quotes removed, `""` read as `"`,
    /// each trimmed, a blank slot between commas kept as `""`). `None` when
    /// the members are not known: an `#if` inside the list, a value that is no
    /// member list, a property only some builds may have.
    pub option_members: Vec<Option<Vec<String>>>,
    /// The comment run directly above the field (see [`RoutineDecl::doc`]).
    pub doc: Option<String>,
    /// ENG-163: the field sits in an `#if` arm, so some builds may not have it
    /// (imprecise one way only: arms that together cover every build still
    /// mark it, which keeps a reader cautious, never wrong).
    pub conditional: bool,
    /// The field declaration node's origin (for a field whose header is split
    /// across `#if` arms, the split node's, which starts at the `#if`).
    pub origin: Origin,
}

/// A single object-level `property` node (`name = value`). `name` is lowercased;
/// `value` is the raw value text (quotes preserved — the engine strips as needed).
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ObjectProperty {
    pub name: String,
    pub value: String,
    pub origin: Origin,
    /// `true` when only some builds have this entry (engine limits B2; B6
    /// round 2 added the same flag for an XmlPort's `Direction`): the
    /// property sits in an `#if` arm, or its whole value is an `#if`
    /// (`TableNo = #if X Customer; #endif`). A build that takes another arm, or
    /// none, has another value or the property's default. No configuration is
    /// chosen, so a reader that decides a definite answer from the value must
    /// treat a conditional entry as "may": the default stays possible.
    pub conditional: bool,
}

/// A parsed routine attribute (`[EventSubscriber(ObjectType::Codeunit, …)]`).
/// `name` is the raw attribute name; `raw` the full `attribute_item` text; `args`
/// the lowered argument exprs (the engine projects each to kind/text/value/…).
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AttributeIr {
    pub name: String,
    pub raw: String,
    pub args: Vec<super::ExprId>,
    /// The `attribute_item` node's origin (#71: the routine's declaration span starts
    /// at its first attribute).
    pub origin: super::Origin,
    /// `true` when some build in which THIS declaration of the routine exists
    /// does not have this attribute with these arguments (engine limits B2):
    /// it sits in an `#if` arm the declaration is not in (`#if CLEAN99
    /// [CommitBehavior(…)] #endif procedure P()`), it reached the routine past a
    /// `#if` wrapper by a path not every build takes, or its arguments hold an
    /// `#if` group. No configuration is chosen, so every such build stays
    /// possible: a reader that decides a definite answer from the attribute's
    /// presence must read a conditional one as "may"
    /// (`program::attributes::find_definite_attribute`). Imprecise in one
    /// direction only: an attribute whose arms together cover every build
    /// (`#if X [A] #else [A] #endif`) is still conditional.
    pub conditional: bool,
    /// For a [`Self::conditional`] attribute only: the builds that have it, when
    /// the paths that brought it to this declaration are what makes it
    /// conditional (ENG-618). It holds in a build of this declaration exactly when
    /// one of these guards holds (each a conjunction of symbol values, every
    /// `#if` arm crossed, the declaration's own context included; a condition
    /// that decides no symbol is an entry named by its text, as in
    /// [`super::PreprocSymbols`]). `None`: not known (not conditional, a split
    /// attribute or `#if` among its arguments, a file with its own
    /// `#define`/`#undef`, too many paths); a reader then keeps "may".
    pub guards: Option<Vec<super::PreprocSymbols>>,
    /// `true` when the routine is declared more than once (two `#if` arms of a
    /// member list, of a whole object, or two files) and ANOTHER declaration
    /// does not carry the same attribute (engine limits B2, wave 2 final
    /// review). It says nothing about this declaration's own builds: in every
    /// build in which this declaration exists the attribute holds (unless
    /// [`Self::conditional`]). So a reader judging this declaration's own body
    /// reads it as definite, and a reader judging the routine from outside (a
    /// caller asking "is this a TryFunction") reads it as "may". Set here for
    /// the declarations of one object declaration; the model sets it across
    /// object declarations and files.
    pub another_declaration_lacks: bool,
}

#[derive(
    Copy, Clone, PartialEq, Eq, Debug, Hash, Ord, PartialOrd, serde::Serialize, serde::Deserialize,
)]
pub enum ObjectKind {
    Codeunit,
    Table,
    TableExtension,
    Page,
    PageExtension,
    Report,
    ReportExtension,
    Query,
    XmlPort,
    Enum,
    EnumExtension,
    Interface,
    ControlAddIn,
    Entitlement,
    PermissionSet,
    PermissionSetExtension,
    Profile,
    /// Any other object construct, kind preserved via `Origin::kind_text`.
    Other,
}

impl ObjectKind {
    /// True for the four AL extension kinds that carry procedures and can
    /// therefore reach a base object's `protected` members: `TableExtension`,
    /// `PageExtension`, `ReportExtension`, `EnumExtension`. `PermissionSetExtension`
    /// is deliberately excluded — permission sets carry no procedures/`Access`
    /// modifiers, so kind-compatible `Protected` visibility never applies to it.
    /// Consumed by the resolve engine's `ResolveIndex::object_extends` identity
    /// check (`src/program/resolve/index.rs`).
    #[must_use]
    pub fn is_extension_kind(self) -> bool {
        self.extension_base_kind().is_some()
    }

    /// The base object kind this extension kind extends: `TableExtension` →
    /// `Table`, `PageExtension` → `Page`, `ReportExtension` → `Report`,
    /// `EnumExtension` → `Enum`. `None` for a non-extension kind (see
    /// [`Self::is_extension_kind`]).
    #[must_use]
    pub fn extension_base_kind(self) -> Option<ObjectKind> {
        match self {
            ObjectKind::TableExtension => Some(ObjectKind::Table),
            ObjectKind::PageExtension => Some(ObjectKind::Page),
            ObjectKind::ReportExtension => Some(ObjectKind::Report),
            ObjectKind::EnumExtension => Some(ObjectKind::Enum),
            _ => None,
        }
    }
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RoutineDecl {
    pub kind: RoutineKind,
    pub name: String,
    /// Origin of the routine's NAME identifier node (not the whole routine). The LSP
    /// front-end uses this for a call-hierarchy item's `selection_range` (the range
    /// the editor highlights when you click the symbol) — e.g. an event publisher's
    /// procedure-name range. Falls back to the routine `origin` if the name is absent
    /// (a malformed/anonymous routine).
    pub name_origin: Origin,
    pub params: Vec<Param>,
    /// Return type text, if declared.
    pub return_type: Option<TypeText>,
    pub locals: Vec<VarDecl>,
    /// Attribute names (lowercased) from the `attribute_item` siblings preceding the
    /// routine — e.g. "eventsubscriber", "tryfunction", "integrationevent". Drives
    /// routine-kind classification + control-context guards.
    pub attributes: Vec<String>,
    /// Full parsed attributes (name + raw text + lowered argument exprs), in source
    /// order — for the L2 `attributes` / `attributesParsed` envelope. The engine
    /// renders each arg via its expression-info projection.
    pub attributes_parsed: Vec<AttributeIr>,
    /// Access modifier keyword (lowercased: "local"/"internal"/"protected"), or None
    /// for a public procedure / a trigger. Mirrors the `modifier` field. ENG-1178: where an
    /// `#if` around the word gives the builds different ones, [`Self::VARIES`] and the
    /// narrowest; [`Self::widest_access`] reads that as public.
    pub access_modifier: Option<String>,
    /// `true` when this routine's subtree contains a parse error (tree-sitter
    /// `has_error`). Mirrors the legacy `parseIncomplete` / drives the IR-vs-legacy
    /// feature-extraction choice (malformed routines use legacy ERROR-recovery).
    pub parse_incomplete: bool,
    /// For a MEMBER-trigger (a trigger nested in a named member: table/page field,
    /// page part, action, report dataitem, query element, …), the enclosing member's
    /// name (outer-quote-stripped — the engine applies `unescape_al_identifier`) and the
    /// member wrapper's `Origin` (for `enclosingMemberRange` + `originatingObject`).
    /// `None` for a procedure or an object-level trigger (OnRun / OnOpenPage). Mirrors
    /// the legacy `enclosing_member_of` (E1 — additive, never serialized into a golden).
    pub enclosing_member: Option<(String, Origin)>,
    /// `true` when this routine's `enclosing_member` is a report/report-extension
    /// DATASET `modify(<Dataitem>)` node (dataitem-receivers plan, Task 1) — i.e. the
    /// routine is nested inside `dataset { modify(X) { trigger .. } }` (directly, or
    /// under an `add*dataset_modification` wrapper), as opposed to a `modify()` inside
    /// `fields`/`layout`/`requestpage`/`views`. A `modify_modification` node carries its
    /// target in the grammar's `target` field, not `name` (see `RawModifyModification`),
    /// so the lowerer cannot itself resolve WHICH dataitem the target names (that needs
    /// the full own+base dataitem map — a resolve-time, cross-object concern). This flag
    /// is the ADDITIVE signal that lets the engine's resolve-time fallback (looking the
    /// name up via `enclosing_member`) apply ONLY to confirmed dataset `modify()`
    /// context — REQUESTPAGE ISOLATION: always `false` inside `requestpage` (the lowerer
    /// forces dataset-context off descending into it), and always `false` for every
    /// non-Report/ReportExtension object (they never contain a `dataset` section).
    /// Always `false` when `enclosing_member` is not itself a `modify_modification`.
    pub in_dataset_modify_context: bool,
    /// The fields few routines set, in one box (ENG-102: on the pinned baseline 3.1 % of the
    /// routines have a return name, 2.5 % a dataitem table, 1.1 % build conditions and
    /// 12.1 % a doc; inline they cost 96 B on every routine). `None` when none is
    /// set. Read through [`Self::return_name`], [`Self::dataitem_source_table`],
    /// [`Self::preproc_context`] and [`Self::doc`].
    pub rare: Option<Box<RoutineRare>>,
    /// `None` for a forward/external declaration with no body.
    pub body: Option<BlockId>,
    pub origin: Origin,
}

/// The enclosing member of a request page's own triggers (ENG-20): a request page has no
/// name, and without a member its `OnOpenPage` had a report procedure `OnOpenPage()`'s id
/// (alc accepts the pair). Its controls' and actions' triggers keep their own member.
pub const REQUEST_PAGE_MEMBER: &str = "RequestPage";

/// [`RoutineDecl`]'s rarely set fields (see [`RoutineDecl::rare`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RoutineRare {
    /// The NAMED-return-value binding name (`procedure X() Ret: Record Y` — grammar
    /// `_procedure_named_return`'s `return_value` field), unquoted (outer-quote-
    /// stripped, mirrors `ident_text`); `None` for an anonymous `: Type` return (or no
    /// return at all). The grammar only ever sets this alongside `return_type` (the
    /// same production requires both), so `Some(_)` here implies `return_type` is also
    /// `Some`. Scoped to THIS routine only — the engine synthesizes a scoped value
    /// symbol from this name + `return_type` (own-routine scope, never leaking across
    /// routines) that participates in `receiver.rs`'s Step 2 bare-identifier lookup and
    /// `arg_dispatch.rs`'s caller-scope-exact arg typing via the shared
    /// `caller_scope_symbol` helper (T3, receiver-closure-and-arg-increments plan).
    pub return_name: Option<String>,
    /// The named return value's type has the `temporary` keyword ([`Param::temporary`]).
    pub return_temporary: bool,
    /// For a trigger nested inside a report `dataitem(Name; "Source Table")`, the
    /// enclosing (innermost) dataitem's SOURCE TABLE name (unquoted) — the type of the
    /// dataitem trigger's implicit `Rec`. `None` for any non-dataitem routine. Mirrors
    /// the legacy `report_dataitem_source_table`.
    pub dataitem_source_table: Option<String>,
    /// The build conditions this routine exists under (see
    /// [`super::PreprocSymbols`]): the object-level `#if` branches around it and,
    /// for a header split across `#if` arms, its own arm. Empty for a routine
    /// every build compiles. Overload selection drops a candidate whose
    /// conditions contradict the call site's build context.
    pub preproc_context: super::PreprocSymbols,
    /// The run of `//` / `///` line comments directly above the declaration (its
    /// first attribute, when it has one), top to bottom, joined with `\n`. Each
    /// line loses its marker (`///`, else `//`) and one space after it; nothing
    /// else is changed. The run is the comment lines that each stand alone on
    /// their line, with no gap: a blank line or a code line ends it, a
    /// `#region` / `#endregion` line is skipped over. `/* … */` comments are not
    /// part of a run (they end it). `None` when there is no such run. The raw
    /// comments, markers included, stay in [`super::AlFile::comments`].
    pub doc: Option<String>,
    /// ENG-20: the routine is a request page's own trigger (its `enclosing_member` is
    /// [`REQUEST_PAGE_MEMBER`], which a dataitem or control could also be named). Set only
    /// by the lowerer, from the `requestpage` section itself, so no name can set it; the ids
    /// carry it as their own part (`engine::ids`, `RoutineNodeId::request_page`).
    pub request_page: bool,
}

impl RoutineRare {
    /// `None` when every field is unset (a routine then carries no box).
    #[must_use]
    pub fn boxed(self) -> Option<Box<Self>> {
        (self != Self::default()).then(|| Box::new(self))
    }
}

impl RoutineDecl {
    /// What [`Self::access_modifier`] starts with where the builds differ.
    pub const VARIES: &'static str = "varies ";

    /// [`Self::access_modifier`], and `None` (public, the widest) where the builds differ.
    #[must_use]
    pub fn widest_access(&self) -> Option<String> {
        self.access_modifier
            .clone()
            .filter(|a| !a.starts_with(Self::VARIES))
    }

    #[must_use]
    pub fn return_name(&self) -> Option<&str> {
        self.rare.as_deref()?.return_name.as_deref()
    }
    /// Whether the named return value is a `temporary` record.
    #[must_use]
    pub fn return_temporary(&self) -> bool {
        self.rare.as_deref().is_some_and(|r| r.return_temporary)
    }
    #[must_use]
    pub fn dataitem_source_table(&self) -> Option<&str> {
        self.rare.as_deref()?.dataitem_source_table.as_deref()
    }
    /// ENG-655: the routine is a report dataitem's trigger, so its implicit record is that
    /// dataitem's: a trigger inside `dataitem(..)` ([`Self::dataitem_source_table`]) or inside
    /// a report extension's dataset `modify(<dataitem>)` (alc 18.0.41: bare `Delete`, `FindFirst`
    /// there run on the dataitem's record). Never a request page trigger
    /// (`in_dataset_modify_context`'s isolation).
    #[must_use]
    pub fn in_report_dataitem(&self) -> bool {
        self.dataitem_source_table().is_some()
            || (self.in_dataset_modify_context && self.enclosing_member.is_some())
    }
    #[must_use]
    pub fn preproc_context(&self) -> &[(String, bool)] {
        self.rare
            .as_deref()
            .map_or(&[], |r| r.preproc_context.as_slice())
    }
    #[must_use]
    pub fn doc(&self) -> Option<&str> {
        self.rare.as_deref()?.doc.as_deref()
    }
    /// Whether this is a request page's own trigger ([`RoutineRare::request_page`]).
    #[must_use]
    pub fn is_request_page_trigger(&self) -> bool {
        self.rare.as_deref().is_some_and(|r| r.request_page)
    }
    /// Set the doc run (`lower_file`, after the routine is built); boxes only when set.
    pub fn set_doc(&mut self, doc: Option<String>) {
        let Some(doc) = doc else { return };
        self.rare.get_or_insert_with(Box::default).doc = Some(doc);
    }
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum RoutineKind {
    Procedure,
    Trigger,
}

/// A declared type's text (`Record Customer`, `Integer`), shared (ENG-102): on CDO 288,663
/// parameter, variable and return types hold 7,041 distinct texts, so the lowerer keeps one
/// copy per text per thread ([`shared_type_text`]).
pub type TypeText = std::sync::Arc<str>;

/// Texts [`shared_type_text`] keeps per thread; past it a text is still right, only no
/// longer shared, so a long-running thread's set stays bounded.
pub const SHARED_TYPE_TEXT_CAP: usize = 16_384;

/// `text`'s shared copy on this thread.
#[must_use]
pub fn shared_type_text(text: &str) -> TypeText {
    thread_local! {
        static TEXTS: std::cell::RefCell<std::collections::HashSet<TypeText>> =
            std::cell::RefCell::default();
    }
    TEXTS.with(|texts| {
        let mut texts = texts.borrow_mut();
        if let Some(t) = texts.get(text) {
            return t.clone();
        }
        let t = TypeText::from(text);
        if texts.len() < SHARED_TYPE_TEXT_CAP {
            texts.insert(t.clone());
        }
        t
    })
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Param {
    pub name: String,
    /// `var` (by-reference) parameter.
    pub by_ref: bool,
    pub ty: Option<TypeText>,
    /// The type has the `temporary` keyword. Read this, not the text: a table's name may
    /// hold the word (`Record "Temporary Import Line"`).
    pub temporary: bool,
    pub origin: Origin,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct VarDecl {
    pub name: String,
    pub ty: Option<TypeText>,
    pub temporary: bool,
    pub origin: Origin,
    /// The text of a label declaration (`Name: Label 'text', Locked = true;`) or
    /// of a `TextConst` (`Name: TextConst ENU = 'text';`), `None` for every other
    /// declaration. See [`LabelValue`]. Boxed (ENG-102): 112 B inline on every
    /// declaration, set on 761 of 94,471 locals and 23,979 of 63,592 globals on CDO.
    pub label: Option<Box<LabelValue>>,
}

/// What a label declaration's value is: the literal text with its quotes removed
/// and every doubled `''` read as one `'`, whether it is locked, and its other
/// attributes. A label that is not locked can be translated, so its text at run
/// time may differ from this one; only a `locked` label's text is a constant
/// (G52). A `TextConst` is never locked.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LabelValue {
    /// The literal's text. `None` when the value is not a plain `'…'` string
    /// literal (a verbatim `@'…'` string), so nothing can claim to know it. For a
    /// `TextConst`: the `ENU` value, else the first value.
    pub text: Option<String>,
    /// True only when the declaration says `Locked = true` and nothing says
    /// `Locked = false`.
    pub locked: bool,
    /// `Comment = '…'`, the text a developer wrote for translators (it often
    /// says what each `%1` is). `None` when absent or not a plain literal.
    pub comment: Option<String>,
    /// `MaxLength = n`.
    pub max_length: Option<u32>,
    /// Every other `name = value` attribute, as written, in source order: a
    /// `Comment` or `MaxLength` whose value is not of the expected kind, and
    /// any name the grammar accepts but the fields above do not cover.
    pub other: Vec<(String, String)>,
    /// `TextConst` only: every `(language, text)` pair other than the one in
    /// [`Self::text`], in source order. A pair whose value is no plain literal
    /// keeps its raw text.
    pub translations: Vec<(String, String)>,
}

// ENG-94: the declarations keep no spare capacity. The lowerer push-builds them, and a
// first push reserves four elements (a routine with one local held 4 x 192 B), so a
// dependency tier kept by a resident session carried 49.6 MiB of unused capacity on CDO in
// these lists alone. `lower_file` calls `exact_size` on each object once it is built. Each
// method names every field (no `..`), so a field added later does not compile here until
// someone decides whether it owns a list to trim (lowerer review, ENG-94).
use super::exact_size;

impl ObjectDecl {
    /// Drop every list's spare capacity, this object's and its members' ([`exact_size`]).
    pub fn exact_size(&mut self) {
        let ObjectDecl {
            kind: _,
            id: _,
            name: _,
            other_names,
            routines,
            globals,
            protected_globals,
            properties,
            dataitems,
            temporary_dataitems,
            query_columns,
            dataset_items,
            extends_target: _,
            implements,
            interface_extends,
            implements_qualifiers,
            interface_extends_qualifiers,
            page_controls,
            fields,
            keys,
            run_objects,
            declared_calls,
            expression_divides: _,
            enum_values,
            actions,
            extends_namespace: _,
            extends_namespace_in_some_builds: _,
            namespace: _,
            namespace_with_the_file: _,
            using_namespaces,
            using_namespaces_in_arms,
            implicit_with_off: _,
            request_pages,
            request_page_implicit_with_off: _,
            request_page_tables,
            source_table_in_some_builds: _,
            keys_conditional,
            keys_enabled,
            dataitem_tables_written,
            conditional: _,
            preproc_context,
            origin: _,
        } = self;
        exact_size(other_names);
        exact_size(preproc_context);
        exact_size(using_namespaces_in_arms);
        exact_size(request_page_tables);
        exact_size(request_pages);
        exact_size(dataitem_tables_written);
        exact_size(using_namespaces);
        exact_size(keys_conditional);
        exact_size(keys_enabled);
        routines.iter_mut().for_each(RoutineDecl::exact_size);
        globals.iter_mut().for_each(VarDecl::exact_size);
        actions.iter_mut().for_each(ActionDecl::exact_size);
        fields.iter_mut().for_each(FieldDecl::exact_size);
        enum_values.iter_mut().for_each(EnumValueDecl::exact_size);
        keys.iter_mut().for_each(exact_size);
        exact_size(routines);
        exact_size(globals);
        exact_size(protected_globals);
        exact_size(properties);
        exact_size(dataitems);
        exact_size(temporary_dataitems);
        exact_size(query_columns);
        exact_size(dataset_items);
        exact_size(implements);
        exact_size(interface_extends);
        exact_size(implements_qualifiers);
        exact_size(interface_extends_qualifiers);
        exact_size(page_controls);
        exact_size(fields);
        exact_size(keys);
        exact_size(run_objects);
        exact_size(declared_calls);
        exact_size(enum_values);
        exact_size(actions);
    }
}

impl RoutineDecl {
    /// Drop every list's spare capacity ([`exact_size`]).
    pub fn exact_size(&mut self) {
        let RoutineDecl {
            kind: _,
            name: _,
            name_origin: _,
            params,
            return_type: _,
            locals,
            attributes,
            attributes_parsed,
            access_modifier: _,
            parse_incomplete: _,
            enclosing_member: _,
            in_dataset_modify_context: _,
            rare,
            body: _,
            origin: _,
        } = self;
        locals.iter_mut().for_each(VarDecl::exact_size);
        attributes_parsed
            .iter_mut()
            .for_each(AttributeIr::exact_size);
        exact_size(params);
        exact_size(locals);
        exact_size(attributes);
        exact_size(attributes_parsed);
        if let Some(RoutineRare {
            return_name: _,
            return_temporary: _,
            dataitem_source_table: _,
            preproc_context,
            doc: _,
            request_page: _,
        }) = rare.as_deref_mut()
        {
            exact_size(preproc_context);
        }
    }
}

impl VarDecl {
    /// Drop its label's lists' spare capacity ([`exact_size`]).
    pub fn exact_size(&mut self) {
        let VarDecl {
            name: _,
            ty: _,
            temporary: _,
            origin: _,
            label,
        } = self;
        if let Some(LabelValue {
            text: _,
            locked: _,
            comment: _,
            max_length: _,
            other,
            translations,
        }) = label.as_deref_mut()
        {
            // Exact already today: the lowerer clones one label per declared name, and a
            // clone has no spare capacity (sol's test gap, ENG-94: a break here stays green).
            exact_size(other);
            exact_size(translations);
        }
    }
}

impl AttributeIr {
    /// Drop its argument list's spare capacity ([`exact_size`]).
    pub fn exact_size(&mut self) {
        let AttributeIr {
            name: _,
            raw: _,
            args,
            origin: _,
            conditional: _,
            guards,
            another_declaration_lacks: _,
        } = self;
        exact_size(args);
        if let Some(g) = guards {
            g.iter_mut().for_each(exact_size);
            exact_size(g);
        }
    }
}

impl EnumValueDecl {
    /// Drop its implementations' spare capacity ([`exact_size`]).
    pub fn exact_size(&mut self) {
        let EnumValueDecl {
            name: _,
            implementations,
            ordinal: _,
            caption,
            origin: _,
        } = self;
        exact_size(implementations);
        exact_size(caption);
    }
}

impl ActionDecl {
    /// Drop every list's spare capacity ([`exact_size`]).
    pub fn exact_size(&mut self) {
        let ActionDecl {
            name: _,
            kind: _,
            caption,
            tooltip,
            run_object,
            triggers,
            doc: _,
            origin: _,
        } = self;
        exact_size(caption);
        exact_size(tooltip);
        exact_size(run_object);
        exact_size(triggers);
    }
}

impl FieldDecl {
    /// Drop every list's spare capacity ([`exact_size`]).
    pub fn exact_size(&mut self) {
        let FieldDecl {
            number: _,
            name: _,
            data_type: _,
            field_class: _,
            is_blob_like: _,
            obsolete_state,
            obsolete_reason,
            access,
            caption,
            tooltip,
            option_caption,
            calc_formula,
            table_relation,
            table_relation_in_some_builds: _,
            option_members,
            doc: _,
            conditional: _,
            origin: _,
        } = self;
        exact_size(obsolete_state);
        exact_size(obsolete_reason);
        exact_size(access);
        exact_size(caption);
        exact_size(tooltip);
        exact_size(option_caption);
        exact_size(calc_formula);
        exact_size(table_relation);
        for arm in option_members.iter_mut().flatten() {
            exact_size(arm);
        }
        exact_size(option_members);
    }
}

/// ENG-741: an `OptionMembers` list split into its members, quote-aware: a
/// `,` inside `"…"` does not split, the quotes are removed and a doubled `""`
/// inside them reads as one `"`. Each member is trimmed, so a blank member
/// (`" "` or nothing between two commas) is `""` and keeps its place (a
/// member's index is its ordinal). For a symbol file's unquoted `OptionMembers`
/// property (`,Table,,Report`) when its `TypeDefinition` array is absent; the
/// lowerer reads source members from the tree instead, where comments and
/// `#if` lines are nodes of their own. An empty or all-blank text is no list
/// (`[]`).
#[must_use]
pub fn split_option_members(raw: &str) -> Vec<String> {
    if raw.trim().is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                cur.push('"');
            }
            '"' => quoted = !quoted,
            ',' if !quoted => out.push(std::mem::take(&mut cur).trim().to_string()),
            _ => cur.push(c),
        }
    }
    out.push(cur.trim().to_string());
    out
}

/// The text of an AL string literal (`'it''s'` is `it's`), or `None` when `raw`
/// is not one plain, well-formed `'…'` literal.
pub fn al_string_literal_text(raw: &str) -> Option<String> {
    let inner = raw.strip_prefix('\'')?.strip_suffix('\'')?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\'' {
            // Inside the literal a quote only appears doubled.
            if chars.next() != Some('\'') {
                return None;
            }
        }
        out.push(c);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::split_option_members;

    /// ENG-741: the member split is quote-aware (a `,` inside `"…"` does not
    /// split, `""` inside quotes is one `"`), keeps blanks as `""` in place,
    /// and reads a symbol file's unquoted property the same way.
    #[test]
    fn split_option_members_reads_every_shape() {
        let cases: [(&str, &[&str]); 6] = [
            (r#"" ",Open,"In Progress""#, &["", "Open", "In Progress"]),
            (r#""A, B",C"#, &["A, B", "C"]),
            (r#""Say ""Hi""",X"#, &["Say \"Hi\"", "X"]),
            (",Table,,Report", &["", "Table", "", "Report"]),
            ("A , B ,", &["A", "B", ""]),
            ("  ", &[]),
        ];
        for (raw, want) in cases {
            assert_eq!(split_option_members(raw), want, "{raw}");
        }
    }
}
