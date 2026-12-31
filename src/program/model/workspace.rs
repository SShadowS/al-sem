//! L3 workspace assembly — the WORKSPACE-level model the L3 resolver needs.
//!
//! Where L2 (`l2_workspace::project_workspace`) processed per-file/per-object and
//! emitted a flat allowlisted projection, L3 needs ALL objects + tables +
//! routines across the whole workspace assembled together, in al-sem's EXACT
//! deterministic ingestion order: POSIX-path-sorted files → per-file document
//! order (the same order R0/R1 discovery produces). This order is LOAD-BEARING —
//! the symbol table's name/number collision resolution is LAST-wins, the
//! lexical-scope fallback is LAST-wins, and `merge_extension_fields` is FIRST-wins,
//! all keyed off this iteration order.
//!
//! This module also drives resolution: `build_symbol_table → resolve_record_types
//! → merge_extension_fields` (al-sem's first three resolve sub-steps; calls /
//! events / coverage are LATER gates and OUT of R2a). Record vars / ops get their
//! resolved internal `tableId`, projected to a StableTableId by the test/dump.
//!
//! Object / routine features reuse the L2 body walk verbatim
//! (`project_routine_features`) so record vars / ops / variables match L2
//! byte-for-byte; L3 only adds the table/field index + the cross-file resolution.

use super::extension_fields::merge_extension_fields;
use super::record_types::resolve_routine_record_types;
use super::symbol_table::SymbolTable;
use al_syntax::IdentifierFoldExt;

use crate::engine::ids::{encode_object_id, to_stable_object_id, to_stable_routine_id_from_parts};
use crate::engine::perf_trace as pt;
use crate::program::body::node_util::Utf16Cols;
use std::collections::HashMap;
use std::sync::Arc;

// ---------------------------------------------------------------------------
// L3 model types — workspace-level, in-memory (NOT the serde projection shape).
// ---------------------------------------------------------------------------

/// ENG-163: what the engine knows of an object's namespace, so a qualified
/// reference is matched against it (review sol r10).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ObjectNamespace {
    /// The namespace its file declares, or the symbol file holds it under
    /// (`""`: the global one); `None` when not known (its file's only
    /// `namespace` line is in an `#if` arm, or an object built without a file,
    /// as test helpers do).
    pub own: Option<String>,
    /// The qualifier of its `extends` target (`extends A.B."T"` → `A.B`), when
    /// written.
    pub extends: Option<String>,
    /// The namespaces its file imports (`using A.B;`) in every build, review
    /// sol r11.
    pub usings: Vec<String>,
    /// The namespaces its file imports in an `#if` arm only (sol r12).
    pub usings_in_arms: Vec<String>,
}

/// A workspace object (the L3-relevant subset of al-sem's `ObjectDecl`).
#[derive(Debug, Clone)]
pub struct ModelObject {
    /// Internal object id: `${appGuid}/${objectType}/${objectKey}`.
    pub id: String,
    pub app_guid: String,
    pub object_type: String,
    /// `0` when the object has no number; the id uses [`Self::object_key`].
    pub object_number: i64,
    /// The id's object segment ([`crate::engine::ids::object_key`]): the number, or
    /// `@` + the encoded name for an object without one. Set by the producer that
    /// minted the id, never re-parsed from it (#83).
    pub object_key: String,
    pub name: String,
    /// Page / PageExtension `SourceTable` (unquoted, LOGICAL: `""` is one `"`,
    /// #240), else None.
    pub source_table_name: Option<String>,
    /// TableExtension / PageExtension `extends` target (unquoted, LOGICAL), else None.
    pub extends_target_name: Option<String>,
    /// ENG-163: the object's namespace facts (see [`ObjectNamespace`]); the
    /// default (nothing known) for a symbol-only object.
    pub namespace: ObjectNamespace,
    /// Implemented interfaces (Codeunit / Enum / Interface): `Some([])` known-none,
    /// `Some([...])` listed, `None` unknown. Other object types: `None`.
    pub implements_interfaces: Option<Vec<String>>,
    /// An interface's `extends` list (ENG-142, ENG-151): its bases' names as
    /// written, like `implements_interfaces` (source: the reference text, which
    /// may be quoted and escaped; symbols: the logical name), so a reader
    /// unquotes and unescapes before comparing with an object name. Interface only; empty
    /// otherwise. Read by d19 to know a method that implements an inherited
    /// member.
    pub interface_bases: Vec<String>,
    /// An interface's member names, ALL of them (ENG-151), as declared:
    /// unlike `declaration_only_routines`, not cut to the population, so a
    /// dependency interface (whose bodyless members are never demanded) keeps
    /// them. Source interfaces only; a symbol-only one has its members as
    /// routines. Empty for every other kind. Read by d19.
    pub interface_members: Vec<String>,
    /// Object `Subtype` property (Codeunit only; e.g. "Install" / "Upgrade" /
    /// "Test"), else `None`. Additive L2→L3 forward — ModelObject is NOT
    /// Serialize-derived into any gate surface (R0–R3 goldens are field-allowlisted
    /// projections), so adding this never touches a golden. Populated at L3 assembly
    /// (native path) from the `Subtype` property; dep objects forward the ABI
    /// projection's `object_subtype` (it DOES expose it for Codeunits — native+ABI
    /// agree on shape). Consumed by d46 to classify lifecycle objects.
    pub object_subtype: Option<String>,
    /// Object `PageType` property (Page / PageExtension; e.g. "API" /
    /// "Card" / "List") or a Query's `QueryType` (ENG-348), else `None`. Additive L2→L3 forward — ModelObject is NOT
    /// Serialize-derived into any gate surface (R0–R3 goldens are
    /// field-allowlisted projections), so adding this never touches a golden.
    /// Populated at L3 assembly (native path) from the `PageType` property; dep
    /// objects forward the ABI projection's `page_type` (`abi_rows.rs`). Consumed
    /// by R4-F `root_classification::kinds_for` to classify `api-page` roots.
    pub page_type: Option<String>,
    /// Object `InherentCommitBehavior` property (Codeunit / Table /
    /// TableExtension only). Canonical lower-case member: "ignore" | "error" |
    /// "allow". `None` when absent or an unrecognised value. Additive L2→L3
    /// forward — ModelObject is NOT Serialize-derived into any gate surface, so
    /// adding this never touches a golden. Populated at L3 assembly (native
    /// path) from the `InherentCommitBehavior` property; dep objects forward the
    /// ABI projection's `inherent_commit_behavior` (it carries the same canonical
    /// lower-case form). Consumed by R4-F `return_summary` to merge the
    /// object-level commit behavior into each routine's `commitBehavior`.
    pub inherent_commit_behavior: Option<String>,
    /// Engine limits B2: `true` when some build may not have
    /// [`Self::inherent_commit_behavior`] (the property sits in a `#if` arm, or
    /// its value is an `#if`). A reader that decides a definite answer from it
    /// reads it as "may" (`return_summary::merge_inherent_commit_behavior`).
    /// Always `false` for a dependency object (its symbols carry one build).
    pub inherent_commit_behavior_conditional: bool,
    /// Page / PageExtension declared `SourceTableTemporary` property: `Some(true)`
    /// when written `true`, `Some(false)` for any other written value, `None` when
    /// absent (native path). A dependency page known only from its symbols carries
    /// it from there (#302; symbols spell `"1"` / `"0"`, see
    /// `symbol_reference::abi_bool`). Additive — ModelObject is NOT
    /// Serialize-derived into any gate surface, so this never touches a golden.
    pub source_table_temporary: Option<bool>,
    /// The tables, as written but unquoted (a name or a number), of which a page, report or
    /// XmlPort holds a real record in some build ([`real_record_tables`]). Empty for other
    /// objects and for a symbol-only one.
    pub real_record_tables: Vec<String>,
    /// Page / PageExtension layout controls (`part`/`systempart`/`usercontrol`) — used
    /// to resolve `CurrPage.<control>…` member calls. Empty for non-page objects.
    pub page_controls: Vec<ModelPageControl>,
    /// Object `SingleInstance` property (Codeunit only): `Some(true)`/`Some(false)`
    /// when the property is written, `None` when absent. Additive — ModelObject is NOT
    /// Serialize-derived into any gate surface. Consumed by d57.
    pub single_instance: Option<bool>,
    /// Page `Editable` / `InsertAllowed` / `ModifyAllowed` / `DeleteAllowed`
    /// property booleans (Page only, `None` when absent). A dependency page known
    /// only from its symbols carries them from there (#302). Additive. Consumed by
    /// d64 and d39 (`page_may_modify`: `Editable` / `ModifyAllowed`).
    pub editable: Option<bool>,
    pub insert_allowed: Option<bool>,
    pub modify_allowed: Option<bool>,
    pub delete_allowed: Option<bool>,
    /// The object DECLARATION's own source anchor (native assembly only; dep
    /// objects `None`). Lets object-level detectors (d64) anchor findings on the
    /// object header instead of borrowing a routine anchor. Additive.
    pub source_anchor: Option<crate::program::body::features::PAnchor>,
    /// Interface / ControlAddIn procedure declarations (#71); empty for every other
    /// object kind. They are not `ModelRoutine`s.
    pub declaration_only_routines: Vec<ModelDeclarationOnlyRoutine>,
    /// The object's page actions that run an object (`RunObject = Codeunit X`),
    /// for `alsem explain`'s `reachedFrom` (intent-evidence spec §5, step 5).
    /// Built at assembly behind `ViewNeeds::card_text`, like
    /// `ModelRoutine::card_text`: `None` when not built (read through
    /// [`ModelObject::run_actions`], which fails loudly), `Some(vec![])` for an
    /// object with none and for a symbol-only object (no source).
    pub run_actions: Option<Vec<CardAction>>,
    /// Round-4 literal routes: an Enum's or EnumExtension's interface
    /// implementations per value, read from source (`None` for every other
    /// object, and for an enum known only from its symbols). The literal
    /// reach narrows an interface call on a variable assigned from a known
    /// enum value to that value's implementation.
    pub enum_impls: Option<ModelEnumImpls>,
    /// ENG-741: an Enum's or EnumExtension's own values, document order, from
    /// source and from symbols alike (an extension holds only the values it
    /// adds: the enum's full set is the enum's plus every extension's that
    /// extends it). Empty for every other object. A value declared in an `#if`
    /// arm is listed as if every build had it. Kept apart from
    /// [`Self::enum_impls`], whose `None` means "values not read" to the
    /// literal reach.
    pub enum_values: Vec<ModelEnumValue>,
    /// ENG-163: the object's declared field references (page columns,
    /// `CalcFormula`, `TableRelation`, page links), raw and unresolved, as the
    /// assembly projects them (`al_syntax::declared_refs`) when the view
    /// declares `ViewNeeds::declared_refs`. A transport only: the session's
    /// row cache keeps them here, and the attach moves them into
    /// `Model::declared`, so a finished model's objects hold none; read them
    /// with `Model::declared_of`. `None` when the object declares none, and
    /// for a symbol-only object (its declarations are not parsed, spec §4.7).
    pub declared_refs: Option<Box<ModelDeclaredRefs>>,
}

/// ENG-163: one object's declared field references ([`ModelObject::declared_refs`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelDeclaredRefs {
    /// Shared: the session's row cache and every model of an unchanged file hold
    /// the same rows (the byte census found four copies before).
    pub rows: std::sync::Arc<ModelDeclRows>,
    /// The declaring app lists `NoImplicitWith` (spec §4.2.4, N1), or the
    /// object sits under `#pragma implicitwith disable` (Fable r15): a bare
    /// column name never binds to `Rec`. Set per assembly from the app and the
    /// pragma, outside the shared rows.
    pub no_implicit_with: bool,
    /// The object's `#pragma implicitwith` state, from its file
    /// (`ObjectDecl::implicit_with_off`, joined with its request page's for a report;
    /// `None`: not known).
    pub pragma_implicit_with_off: Option<bool>,
    /// Whether implicit `with` is in effect is not known (a pragma switching
    /// inside the object, or in an `#if` arm before it) and the app does not
    /// turn it off: a reading it decides is a candidate.
    pub implicit_with_not_known: bool,
}

/// The table of each global (or dataitem) a `Variable` row's variable may be:
/// `Some(table)` for a `Record`, `None` for another type.
pub type VarTables = Box<[Option<Box<str>>]>;

/// ENG-163: an object's declared rows with their sites, projected once per file.
#[derive(Debug, PartialEq, Eq)]
pub struct ModelDeclRows {
    /// The syntax tree's own rows (the same allocation as
    /// `ObjectDecl::declared_refs`).
    pub refs: std::sync::Arc<[al_syntax::ir::DeclaredFieldRef]>,
    /// Each row's site, in `refs` order.
    pub anchors: Box<[crate::program::body::features::PAnchor]>,
    /// `Variable` rows (by index into `refs`): the table of each object global
    /// named like the variable (`Some(name)` for a `Record`, `None` for any other
    /// type), every `#if` arm's; a report's dataitem of that name counts as a
    /// `Record` of its table. A `Variable` row absent here: no such name. Each
    /// table as spelled (quotes kept, namespace off; a dataitem's, which the
    /// lowerer unquotes, quoted again unless digits or dotted), so the resolver
    /// tells a name from a number.
    pub var_tables: Box<[(u32, VarTables)]>,
    /// The host table of a page's (`SourceTable`) or a report's request page
    /// (its `SourceTable`) columns, as spelled (quotes kept, namespace off), one
    /// per `#if` arm; empty when none is declared. A table, table extension or
    /// page extension finds its host from the object itself.
    pub host_tables: Box<[Box<str>]>,
    /// That host table is set in some builds only (`ObjectDecl::host_table_absent`).
    pub host_absent: bool,
}

/// ENG-163: one declared reference with its source site (a view of
/// [`ModelDeclRows`]).
#[derive(Debug, Clone, Copy)]
pub struct ModelDeclaredRef<'a> {
    pub row: &'a al_syntax::ir::DeclaredFieldRef,
    pub anchor: &'a crate::program::body::features::PAnchor,
    /// See [`ModelDeclRows::var_tables`]; empty when the object declares no such
    /// name (or the row is not a `Variable` row).
    pub var_tables: &'a [Option<Box<str>>],
}

impl ModelDeclRows {
    /// Every row with its site, in document order. `var_tables` is sorted by row
    /// index (projected in row order), so it is walked once beside the rows.
    pub fn iter(&self) -> impl Iterator<Item = ModelDeclaredRef<'_>> {
        let mut vars = self.var_tables.iter().peekable();
        self.refs
            .iter()
            .zip(self.anchors.iter())
            .enumerate()
            .map(move |(i, (row, anchor))| {
                let var_tables = if vars.peek().is_some_and(|(j, _)| *j as usize == i) {
                    &vars.next().expect("peeked").1[..]
                } else {
                    &[][..]
                };
                ModelDeclaredRef {
                    row,
                    anchor,
                    var_tables,
                }
            })
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.refs.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.refs.is_empty()
    }
}

/// One interface implementation as an enum names it: (interface, folded,
/// last namespace segment; the codeunit as written).
pub type EnumImplPair = (String, crate::program::node_extract::ObjectRef);

/// Round-4 literal routes: the interface implementations an Enum or an
/// EnumExtension declares, per value ([`ModelObject::enum_impls`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelEnumImpls {
    /// Each value: its name, folded, and its `Implementation` pairs; `None`
    /// when the property cannot be read (an `#if` inside it, a qualified
    /// codeunit), `Some([])` when the value declares none.
    pub values: Vec<(String, Option<Vec<EnumImplPair>>)>,
    /// The object's `DefaultImplementation` pairs, the same way.
    pub default: Option<Vec<EnumImplPair>>,
}

impl ModelObject {
    /// The object's `RunObject` page actions. Reading them from a model built
    /// without `ViewNeeds::card_text` is a bug and panics, in every build, like
    /// [`ModelRoutine::card_text`].
    #[must_use]
    pub fn run_actions(&self) -> &[CardAction] {
        self.run_actions
            .as_deref()
            .expect("run actions not built: declare ViewNeeds::card_text")
    }
}

/// An Interface / ControlAddIn procedure declaration (#71). Not a `ModelRoutine`
/// (the model keeps skipping those object kinds); digest reads these to make a
/// changed declaration a root.
#[derive(Debug, Clone)]
pub struct ModelDeclarationOnlyRoutine {
    pub name: String,
    /// `{stableObjectId}#{signature hash}` with no member: the object id is unique
    /// per object since #83 (`<guid>:<Kind>:@<name>`, `engine::ids::object_key`).
    pub stable_routine_id: String,
    pub source_anchor: crate::program::body::features::PAnchor,
    pub declaration_start_line: u32,
}

/// A page layout control relevant to member resolution: a `part`/`systempart`
/// (subpage) or a `usercontrol` (control add-in). `name` is the control name used in
/// `CurrPage.<name>`. `target` is the subpage Page reference (NAME from native source,
/// NUMBER string from dep symbols) for `Part`/`SystemPart`, or the control-add-in name
/// for `UserControl`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelPageControl {
    pub name: String,
    pub kind: PageControlKind,
    pub target: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageControlKind {
    Part,
    SystemPart,
    UserControl,
}

/// A workspace field (the L3-relevant subset of al-sem's `Field`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelField {
    pub id: String,
    pub physical_table_id: String,
    pub declaring_object_id: String,
    pub declaring_app_id: String,
    pub field_number: i64,
    pub name: String,
    pub field_class: String,
    pub data_type: String,
    pub is_blob_like: bool,
    /// The field's `Caption` text(s) from source (`FieldDecl::caption`: one per
    /// textually present `#if` arm). Empty when the field declares none, and
    /// for a symbol-only dependency's field, whose `SymbolReference.json` row
    /// the engine does not read a caption from (intent-evidence spec open
    /// question 2). A plain fact, like the IR's (spec §4.1b).
    pub captions: Vec<String>,
    /// The field's `CalcFormula` text(s): from source one per textually present
    /// `#if` arm (`FieldDecl::calc_formula`), from a symbol-only dependency the
    /// `SymbolReference.json` property (0 or 1). Empty for a FlowField means the
    /// formula is not known, never that the field reads nothing
    /// ([`super::flow_fields`], engine limits B5).
    pub calc_formula: Vec<String>,
    /// ENG-741: the field's `TableRelation` text(s), as [`Self::calc_formula`]:
    /// from source one per textually present `#if` arm
    /// (`FieldDecl::table_relation`), from a symbol-only dependency the
    /// `SymbolReference.json` property (0 or 1). Read by
    /// [`super::table_relation::read_relation`].
    pub table_relation: Vec<String>,
    /// ENG-741: some build may have another relation or none
    /// (`FieldDecl::table_relation_in_some_builds`); `false` for a symbol-only
    /// field (its symbols hold the one compiled value).
    pub table_relation_conditional: bool,
    /// ENG-741: an Option field's members in ordinal order, a blank as `""`.
    /// `Some` only when they are known: from source the one list every `#if`
    /// arm agrees on and reads ([`one_known`]), from a symbol-only dependency
    /// the symbols' (`AbiField::option_members`). `None` when not known (arms
    /// that differ, an `#if` inside the list, a property only some builds
    /// have) and for a field that declares none (no Option field).
    pub option_members: Option<Vec<String>>,
    /// ENG-741: an Option field's `OptionCaption` split at `,`
    /// ([`split_option_captions`]), by the same rule, from source and from
    /// symbols alike; `None` when none is declared or it is not known.
    pub option_captions: Option<Vec<String>>,
    /// ENG-163: declared in an `#if` arm (`FieldDecl::conditional`), so some
    /// builds may lack it; `false` for a symbol-only field.
    pub conditional: bool,
    /// ENG-163 (Fable r16): the field's `Access`, lowercased, when not
    /// `Public` (`internal`, `local`, `protected`; every build's value joined
    /// by `,` when builds differ, e.g. `internal,public`); `None` for a
    /// public field ([`access_of`]).
    pub access: Option<String>,
}

/// ENG-741: the one value every `#if` arm agrees on (one entry per arm, as the
/// IR keeps them: `None` for an arm that is not known), else `None`: no arm,
/// an arm not known, or arms that differ. The same rule as a card's text read
/// from the IR's per-arm list (`explain`'s `one_text`): arms that differ
/// answer nothing, never one arm's guess.
#[must_use]
pub fn one_known<T: Clone + PartialEq>(arms: &[Option<T>]) -> Option<T> {
    let (first, rest) = arms.split_first()?;
    let first = first.as_ref()?;
    rest.iter()
        .all(|a| a.as_ref() == Some(first))
        .then(|| first.clone())
}

/// ENG-741: one value of an Enum or EnumExtension ([`ModelObject::enum_values`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModelEnumValue {
    /// The name, unquoted, as written.
    pub name: String,
    /// The ordinal: from source `value(<n>; …)` (`None` when it does not
    /// read), from symbols `Ordinal` (absent: 0).
    pub ordinal: Option<i64>,
    /// The `Caption`: from source the text every `#if` arm agrees on
    /// ([`one_known`]), from symbols the `Caption` property; `None` when none
    /// is declared or it is not known.
    pub caption: Option<String>,
}

/// ENG-741: an enum's FULL value set in `objects` (the model's): the values of
/// the one `Enum` object named `enum_name` (folded) and of every
/// `EnumExtension` whose `extends_target_name` names it, enum first, then the
/// extensions in object order. `None` (not known) when no enum or more than
/// one has the name, or when any `EnumExtension` has no target read (it may
/// extend this enum), so a caller treats a value as possibly valid.
#[must_use]
pub fn enum_value_set<'m>(
    objects: &'m [ModelObject],
    enum_name: &str,
) -> Option<Vec<&'m ModelEnumValue>> {
    let name = al_syntax::fold_identifier(enum_name);
    let mut enums = objects
        .iter()
        .filter(|o| o.object_type == "Enum" && al_syntax::fold_identifier(&o.name) == name);
    let base = enums.next()?;
    if enums.next().is_some() {
        return None;
    }
    let mut out: Vec<&ModelEnumValue> = base.enum_values.iter().collect();
    for o in objects.iter().filter(|o| o.object_type == "EnumExtension") {
        let target = o.extends_target_name.as_deref()?;
        if al_syntax::fold_identifier(target) == name {
            out.extend(&o.enum_values);
        }
    }
    Some(out)
}

/// ENG-741: an `OptionCaption` text (the whole comma list, quotes already
/// removed: `FieldDecl::option_caption`, or the symbols' property) split at
/// every `,`, each part trimmed; an empty text is no list. A caption holds no
/// quoting of its own, so every comma separates.
#[must_use]
pub fn split_option_captions(text: &str) -> Vec<String> {
    if text.trim().is_empty() {
        return Vec::new();
    }
    text.split(',').map(|c| c.trim().to_string()).collect()
}

/// ENG-163: a field's or an object's `Access` texts (one per `#if` arm) as
/// [`ModelField::access`] keeps them: `None` when every arm is `Public` (or
/// none is written), else the distinct values lowercased, sorted and joined
/// by `,` (`internal`, or `internal,public` when builds differ). A build
/// without the line counts as `Public`: the lowerer adds it for an `Access`
/// only some builds have (Fable r17), so one arm `Internal` and one without
/// is `internal,public`, never `internal`.
#[must_use]
pub fn access_of(values: &[impl AsRef<str>]) -> Option<String> {
    let mut seen: Vec<String> = values
        .iter()
        .map(|v| v.as_ref().trim().to_ascii_lowercase())
        .collect();
    seen.sort();
    seen.dedup();
    match seen.as_slice() {
        [] => None,
        [one] if one == "public" => None,
        _ => Some(seen.join(",")),
    }
}

/// A workspace table key (the L3-relevant subset of al-sem's `Key`). Only the
/// fields the cli-b snapshot `deriveSchema` reads are kept (`id` + resolved
/// member field-ids). Additive — `ModelTable` is NOT serialized into any R0–R3
/// golden surface, so adding keys never moves an existing golden.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelKey {
    /// Internal key id: `${tableId}/key/${index}` (mirrors al-sem `encodeKeyId`).
    pub id: String,
    /// Each member's field internal id (`${tableId}/${fieldNumber}`), parallel
    /// to [`Self::members`] (same length, same order); a system field by its
    /// fixed number ([`SYSTEM_FIELDS`]). `None` for a member that names no field
    /// the table (or its own alternative) declares: the member is KEPT, never
    /// left out, so a key with one cannot be read as a shorter key (ENG-217).
    /// Read the whole key through [`Self::resolved`]. On a tableextension
    /// stub, a member naming a field of the extended table holds THAT table's
    /// field id (`merge_extension_fields` fills it), so the stub's
    /// `field_name` does not name it: read it from the base table.
    pub fields: Vec<Option<String>>,
    /// The key's member names as declared (unquoted, lowercased by the
    /// lowerer), so a table extension's key can be resolved again against
    /// the table it extends ([`super::extension_fields::merge_extension_fields`]).
    pub members: Vec<String>,
    /// The table extension that declares this key, by name, when it is
    /// attached to the table it extends (output validation r3 L1); `None`
    /// for the table's own keys. An extension adds secondary keys only: the
    /// table's primary key is always its own first key.
    pub declared_by: Option<String>,
    /// ENG-163: some builds may declare other members (`ObjectDecl::keys_conditional`:
    /// an `#if` group in its list, a split header, or the key in an arm), so a
    /// relation to the table alone never confirms through it (review sol r11).
    pub conditional: bool,
}

/// A workspace table (the L3-relevant subset of al-sem's `Table`). Both `Table`
/// and `TableExtension` declarations produce one of these (matching al-sem's
/// `index.tables`).
#[derive(Debug, Clone)]
pub struct ModelTable {
    /// Internal table id: `${appGuid}/table/${tableNumber}`.
    pub id: String,
    pub app_guid: String,
    pub table_number: i64,
    pub name: String,
    pub fields: Vec<ModelField>,
    /// Table keys (cli-b snapshot `deriveSchema` reads these). Additive.
    pub keys: Vec<ModelKey>,
    /// True when the table is declared with `TableType = Temporary`. Additive —
    /// ModelTable is NOT Serialize-derived into any gate surface, so this never
    /// touches a golden. Populated by later tasks (Task 4).
    /// The declaration alone, in every build: a proof that every record is temporary.
    pub is_temporary: bool,
    /// ENG-541: the table's `OnInsert` refuses a real record
    /// ([`crate::program::body::ir_walk::ir_table_expects_temporary`]). NOT a proof: an
    /// insert without the trigger skips it. It only lowers findings on a record nobody
    /// is known to pass a real one to. Never serialized.
    pub expects_temporary: bool,
    /// G-5 (docs/engine-gaps.md): true when this entry was indexed from a
    /// `tableextension` declaration (a pseudo-table stub kept so
    /// `merge_extension_fields` can find the extension's own fields). Its `id`
    /// is `${appGuid}/table/${EXTENSION object number}`, which COLLIDES with a
    /// real table sharing that number in the same app — every id/name lookup
    /// must prefer a REAL table over a stub (`table_by_id_preferring_real`,
    /// `SymbolTable`), otherwise ops on the real table render the EXTENSION's
    /// name in rootCause text. Additive — ModelTable is not golden-serialized.
    pub is_extension_stub: bool,
    /// ENG-218: on a tableextension stub, the id of the table it extends as
    /// its own app sees it (`merge_extension_fields` sets it; ENG-194's
    /// scoped lookup), one per `#if` alternative's stub; `None` on a real
    /// table, or when the base is not known. The readers that ask "the
    /// extensions of table T" match this, never the extended NAME.
    pub extends_table_id: Option<String>,
    /// ENG-1201: the fields of the extensions that may extend this table, or another of its name: they
    /// are in no table's `fields`. A reader asks [`Self::field_of`], which looks at both.
    pub possible_fields: Vec<PossibleField>,
    /// ENG-1201: the keys of the same extensions, in no table's `keys`. Their members are read by name
    /// ([`ModelKey::members`]): the field ids are the extension's.
    pub possible_keys: Vec<ModelKey>,
}

/// A field that a table may have ([`ModelTable::possible_fields`]).
#[derive(Debug, Clone)]
pub struct PossibleField {
    /// As the extension declares it; its id names the extension, not the table.
    pub field: ModelField,
    /// A table of the name, or an extension of one, has a procedure called so: no detector then takes
    /// `Rec.X` read without parentheses for a read of this field. Where the record's own table may have
    /// the procedure, the resolver has made the read a call before; so this mark matters only for one of
    /// another table of the name, and is cautious there: a finding can be missing, none is wrong.
    /// What is assigned, validated or filtered on is a field all the same.
    pub or_procedure: bool,
}

/// What a table says of a field ([`ModelTable::field_of`]).
pub enum FieldOf<'a> {
    /// The table's own field, or one that a loaded extension surely adds.
    Own(&'a ModelField),
    /// Extensions that may extend the table declare it (at least one).
    Possible(Vec<&'a PossibleField>),
    No,
}

/// The system fields the platform adds to every table, as (lowercased name,
/// display name, field number). A key may name one (Base Application's
/// Customer has `key(Key17; SystemModifiedAt)`), though no table declares it
/// as a `field`. Provenance: the BC "system fields" reference (SystemId
/// 2000000000, SystemCreatedAt 2000000001, SystemCreatedBy 2000000002,
/// SystemModifiedAt 2000000003, SystemModifiedBy 2000000004).
pub const SYSTEM_FIELDS: [(&str, &str, i64); 5] = [
    ("systemid", "SystemId", 2_000_000_000),
    ("systemcreatedat", "SystemCreatedAt", 2_000_000_001),
    ("systemcreatedby", "SystemCreatedBy", 2_000_000_002),
    ("systemmodifiedat", "SystemModifiedAt", 2_000_000_003),
    ("systemmodifiedby", "SystemModifiedBy", 2_000_000_004),
];

impl ModelKey {
    /// ENG-217: every member's field id, in declaration order, or `None` when
    /// a member did not resolve: the key is then not known, never a shorter
    /// key (a reader of "the primary key's only field" must not take a
    /// two-member key with one unresolved member for a one-field key).
    #[must_use]
    pub fn resolved(&self) -> Option<Vec<&str>> {
        self.fields.iter().map(Option::as_deref).collect()
    }
}

/// A key as a source or a symbol file declares it, for [`model_keys`].
pub(crate) struct DeclaredKey {
    /// The members' names, unquoted and folded, in declared order.
    pub members: Vec<String>,
    /// The `Enabled` property; `None`: not known (`ObjectDecl::keys_enabled`).
    pub enabled: Option<bool>,
    /// [`ModelKey::conditional`].
    pub conditional: bool,
}

/// The one rule for a table's keys, source or symbols (ENG-750, ENG-764): its ENABLED keys, in
/// declared order and numbered among themselves. A disabled key is no index, and no
/// `SetCurrentKey` walks it. The primary key is the first: alc refuses a disabled one (AL0263). A
/// key whose `Enabled` is not known stays, as `conditional`. A member resolves to a declared field
/// (`field_id`), else to a system field by its fixed number (round-3 n03: Customer's Key17 was
/// dropped); one that names neither stays, as `None` (ENG-217).
pub(crate) fn model_keys(
    table_id: &str,
    declared: impl Iterator<Item = DeclaredKey>,
    field_id: impl Fn(&str) -> Option<String>,
) -> Vec<ModelKey> {
    declared
        .filter(|k| k.enabled != Some(false))
        .enumerate()
        .map(|(index, k)| ModelKey {
            id: crate::engine::ids::encode_key_id(table_id, index),
            fields: k
                .members
                .iter()
                .map(|name| {
                    field_id(name).or_else(|| {
                        SYSTEM_FIELDS
                            .iter()
                            .find(|(lc, _, _)| lc == name)
                            .map(|(_, _, n)| crate::engine::ids::encode_field_id(table_id, *n))
                    })
                })
                .collect(),
            members: k.members,
            declared_by: None,
            conditional: k.conditional || k.enabled.is_none(),
        })
        .collect()
}

impl ModelTable {
    /// Whether the table has the field `name`, a name as the code or the user writes it: `field_key` of
    /// both sides. Not for a name whose quotes are gone already: one inside it would go too.
    #[must_use]
    pub fn field_of(&self, name: &str) -> FieldOf<'_> {
        use crate::engine::l4::field_touches::field_key;
        let key = field_key(name);
        self.find_field(|f| {
            // Only a name with a quote in it needs a `field_key` of its own.
            if f.name.contains('"') {
                field_key(&f.name) == key
            } else {
                f.name.trim().eq_fold_identifier(&key)
            }
        })
    }

    /// [`Self::field_of`] for a field told by something else than its name.
    pub fn find_field(&self, is_it: impl Fn(&ModelField) -> bool) -> FieldOf<'_> {
        if let Some(f) = self.fields.iter().find(|f| is_it(f)) {
            return FieldOf::Own(f);
        }
        let possible: Vec<_> = (self.possible_fields.iter())
            .filter(|p| is_it(&p.field))
            .collect();
        if possible.is_empty() {
            FieldOf::No
        } else {
            FieldOf::Possible(possible)
        }
    }

    /// The name of the table's field `id` (`${tableId}/${fieldNumber}`): a
    /// declared field (an extension's merged in), else a system field
    /// ([`SYSTEM_FIELDS`]) of this table.
    #[must_use]
    pub fn field_name(&self, id: &str) -> Option<&str> {
        match self.find_field(|f| f.id == id) {
            FieldOf::Own(f) => return Some(&f.name),
            FieldOf::Possible(p) => return Some(&p[0].field.name),
            FieldOf::No => {}
        }
        let number: i64 = id
            .strip_prefix(self.id.as_str())?
            .strip_prefix('/')?
            .parse()
            .ok()?;
        SYSTEM_FIELDS
            .iter()
            .find(|(_, _, n)| *n == number)
            .map(|(_, name, _)| *name)
    }
}

/// G-5: build an id → table map over `tables` where a REAL table always wins an
/// id collision with a `tableextension` stub (see `ModelTable::is_extension_stub`).
/// Within the same kind (real/real or stub/stub) LAST-wins is preserved —
/// matching the al-sem `tableById` semantics every consumer had before.
pub fn table_by_id_preferring_real(
    tables: &[ModelTable],
) -> std::collections::HashMap<&str, &ModelTable> {
    let mut map: std::collections::HashMap<&str, &ModelTable> = std::collections::HashMap::new();
    for t in tables {
        if let Some(prev) = map.get(t.id.as_str()) {
            // Never let a stub clobber a real table.
            if !prev.is_extension_stub && t.is_extension_stub {
                continue;
            }
        }
        map.insert(t.id.as_str(), t);
    }
    map
}

crate::open_vocab!(
    /// [`ModelRecordVariable::scope`]'s words (ENG-96); any other word is kept as `Other`.
    pub VarScope {
        Local => "local",
        Parameter => "parameter",
        Global => "global",
    }
);

/// A record variable with its (post-resolve) resolved internal table id.
#[derive(Debug, Clone)]
pub struct ModelRecordVariable {
    /// ENG-85: the variable's shared id (one allocation per variable, not per row).
    pub id: crate::program::str_pool::SharedStr,
    pub name: String,
    /// Declared table name (unquoted), or None for a non-record / unparsed type.
    /// ENG-96: shared (a table's name is held by every variable of that table).
    pub table_name: Option<crate::program::str_pool::SharedStr>,
    /// Resolved internal TableId, set by `resolve_record_types`. None = unresolved.
    /// ENG-96: shared, as `table_name`.
    pub table_id: Option<crate::program::str_pool::SharedStr>,
    /// True when this is a parameter record variable (from L2 body walk).
    /// Required by the R3a-2 summary engine to derive RecordRoleSummary per
    /// record parameter (mirrors al-sem `recVar.isParameter`).
    pub is_parameter: bool,
    /// The 0-based parameter index when `is_parameter` is true.
    /// Required by the R3a-2 summary engine (`recVar.parameterIndex`).
    pub parameter_index: Option<u32>,
    /// Temp-state of this record variable (from the L2 body walk). al-sem d3 reads
    /// `recVar.tempState` to skip temporary records (SetLoadFields has no SQL
    /// benefit for in-memory temp records). Additive L2→L3 forward — the L3
    /// record-type projection is field-allowlisted, so this never reaches an
    /// R0–R3 golden. Forwarded verbatim from `PRecordVariable.temp_state`.
    pub temp_state: crate::program::body::features::PTempState,
    /// Variable scope: `"local"` | `"parameter"` | `"global"`. `None` when not
    /// yet populated. Additive — forwarded from `PRecordVariable.scope`;
    /// the L3 record-type projection is field-allowlisted, so this never reaches
    /// a golden. Populated by later tasks. ENG-96: a 4-byte word ([`VarScope`]).
    pub scope: Option<VarScope>,
    /// #299: the implicit receiver `Rec` of a Table / TableExtension routine.
    /// Forwarded from `PRecordVariable.is_receiver`; unlike `temp_state` it is
    /// never rewritten by `record_types` (a temporary table or an entry guard
    /// turns the receiver's PD temp state into `Known(true)`).
    pub is_receiver: bool,
    /// #302 F5: the routine's IMPLICIT `Rec`, as opposed to a declared `Rec`: the row
    /// `ir_record_variables` seeds (`PRecordVariable::is_implicit`). ENG-246: it is
    /// seeded even when a param, local, return value or global named `Rec` shadows it,
    /// then under a reserved name (`ir_walk::implicit_rec_name`). Set at L3 assembly;
    /// `record_types`' page `SourceTableTemporary` override marks only this row temporary.
    pub is_implicit_rec: bool,
}

impl ModelRecordVariable {
    /// `recVar.tempState.kind === "known" ? recVar.tempState.value : None`.
    /// Returns `Some(value)` only when the temp state is concretely known.
    pub fn temp_state_known_value(&self) -> Option<bool> {
        if self.temp_state.kind == "known" {
            self.temp_state.value
        } else {
            None
        }
    }
}

/// A record or FieldRef operation's temp state (ENG-30, sol r9). Readable only through
/// [`OpTemp::get`], which takes the operation's routine and answers `unknown` when the routine
/// is opaque to names ([`ModelRoutine::names_opaque`]: a name in it may be a `with` record's).
/// So no pass sees a temp state derived by name in such a routine, whatever the order of passes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpTemp(Option<crate::program::body::features::PTempState>);

static UNKNOWN_TEMP: crate::program::body::features::PTempState =
    crate::program::body::features::PTempState {
        kind: crate::program::body::features::TempKind::Unknown,
        value: None,
        parameter_index: None,
    };

impl OpTemp {
    #[must_use]
    pub fn new(ts: Option<crate::program::body::features::PTempState>) -> Self {
        Self(ts)
    }

    pub fn set(&mut self, ts: Option<crate::program::body::features::PTempState>) {
        self.0 = ts;
    }

    /// The temp state as a reader of routine `r` (the operation's own) may see it.
    #[must_use]
    pub fn get(&self, r: &ModelRoutine) -> Option<&crate::program::body::features::PTempState> {
        self.get_with(r.names_opaque)
    }

    /// [`Self::get`] with the routine's [`ModelRoutine::names_opaque`] read beforehand, for a
    /// loop that holds the routine's operations mutably.
    #[must_use]
    pub fn get_with(
        &self,
        names_opaque: bool,
    ) -> Option<&crate::program::body::features::PTempState> {
        if names_opaque {
            Some(&UNKNOWN_TEMP)
        } else {
            self.0.as_ref()
        }
    }

    /// The stored value: only the opacity clearing and its invariant read it.
    pub(crate) fn raw(&self) -> Option<&crate::program::body::features::PTempState> {
        self.0.as_ref()
    }
}

/// A record operation with its (post-resolve) resolved internal table id.
#[derive(Debug, Clone)]
pub struct ModelRecordOperation {
    pub id: String,
    pub op: String,
    pub record_variable_name: String,
    pub record_variable_id: Option<String>,
    pub table_id: Option<String>,
    /// Temp-state of this operation (from L2 body walk). Required by the
    /// R3a-2 summary engine to derive DbEffect.tempState for base summaries.
    /// Read only through [`OpTemp::get`] with the operation's routine (ENG-30).
    pub temp_state: OpTemp,
    /// Field arguments for ops like Validate (from L2 body walk). Required
    /// by the R3a-2 summary engine for RecordRoleSummary.writesFields.
    pub field_arguments: Option<Vec<String>>,
    /// Source anchor (from L2 body walk). Required by the R3a-2 branch-aware
    /// CFG walker to interleave record ops with field accesses by source
    /// position inside a block (mirrors al-sem `op.sourceAnchor.range`). L2 data
    /// that the L3 record-type projection drops, forwarded here for L4 only.
    pub source_anchor: crate::program::body::features::PAnchor,
    /// The enclosing-loop id stack (from L2 body walk). L2 data that the L3
    /// record-type projection drops, forwarded here for L5 detectors (d4 reads
    /// `op.loopStack.includes(loop.id)`). Additive — the L3 projections are
    /// field-allowlisted, so this never reaches an R0–R3 golden.
    pub loop_stack: Vec<String>,
    /// Structured field-argument classification (from L2 body walk). L2 data that
    /// the L3 record-type projection drops, forwarded here for L5 detectors (d4
    /// reads `op.fieldArgumentInfos[0]` for the literal-key test). Additive.
    pub field_argument_infos: Option<Vec<crate::program::body::features::PExpressionInfo>>,
    /// G-1: `true` when this op sits inside the `until` condition of its nearest
    /// enclosing `repeat` loop — the loop's OWN terminator expression (from L2 body
    /// walk, an exact structural proof). Forwarded for d1 to suppress the terminator
    /// `Next()`. Never serialized (the L3 projection is field-allowlisted).
    pub in_until_condition: bool,
    /// G20: the op is a bare call statement, so its "ok" Boolean is discarded
    /// (`PRecordOperation.in_statement_position`, forwarded): an unguarded
    /// lookup (`Get`, `FindFirst`, …) or write (`Insert`, `Modify`, …) raises
    /// an error when it fails (`ui_events_error::implicit_error_record_op`).
    /// `false` for an op with no "ok" result of its own (ENG-464: a Media
    /// import's Tenant Media insert, `program_calls::media_import_operation`).
    /// Never serialized.
    pub in_statement_position: bool,
    /// Literal `RunTrigger` arg of a mutating op (`Modify`/`Delete`/`DeleteAll`/
    /// `ModifyAll`). `Some(false)` ⇒ the table's triggers do not run, its platform
    /// events still do. Never serialized (the L3 projection is field-allowlisted).
    pub run_trigger: Option<bool>,
    /// For a `ModifyAll(Field, Value, ...)`: its first argument as written,
    /// the field it writes (intent-evidence step 6, `l5::field_writers`).
    /// `None` for every other operation. Read at assembly from the IR, not
    /// from the body walk: the walk keeps argument texts only for
    /// `FIELD_ARGS_OPS`, and adding `ModifyAll` there would change the
    /// serialized `fieldArguments` and the input of every detector that
    /// reads them. Never serialized.
    pub modify_all_field: Option<String>,
    /// Agent-tasks D1: for a `TransferFields(From[, InitPrimaryKey])`, its
    /// first argument as written: the record copied from. Read at assembly
    /// from the IR, as `modify_all_field` is (`TransferFields` is not in
    /// `FIELD_ARGS_OPS`, and its argument is a record, not a field). `None`
    /// for every other operation. Never serialized. ENG-347: also a
    /// `Copy(From[, ShareTable])`'s first argument, the record whose filters
    /// it copies (d33/d52's narrowing rule); readers of `TransferFields` check
    /// the op first.
    pub transfer_fields_source: Option<String>,
    /// MCP output wave 3a (Q4): the receiver is a variable declared
    /// `RecordRef` (`PRecordOperation::receiver_is_record_ref`, forwarded), so
    /// the operation's table is decided at run time. Read by `alsem query`'s
    /// "table not resolved" wording. Never serialized.
    pub receiver_is_record_ref: bool,
    /// Engine limits B5: the FlowField source tables this operation reads
    /// through a `CalcFormula` (a `CalcFields`, a filter on a FlowField, or a
    /// read after `SetAutoCalcFields`), one entry per source table, or one
    /// "not decided" entry with its reason. Written at L3 resolve
    /// ([`super::flow_fields::attach_flow_field_reads`]); empty for every other
    /// operation. The record operation list itself is unchanged, so detectors
    /// do not see these reads. Never serialized.
    pub flow_field_reads: Vec<super::flow_fields::FlowFieldRead>,
    /// B6 (engine limits L20): `Some(reason)` for an operation the PLATFORM
    /// performs when the call at `source_anchor` runs a report, XmlPort or
    /// query: a dataitem's read, an XmlPort import's insert or modify
    /// (`program_calls::dataset_operations`). The reason names the object, the
    /// item and the property (`XMLport "Imp" imports into table "Line"
    /// (tableelement LineEl, AutoSave)`). No code writes it, so its record
    /// variable is none; it is added after resolution, at the end of the
    /// routine's list. `None` for every operation written in code.
    pub dataset_reason: Option<String>,
    /// ENG-482: a `Truncate` whose table has a loaded `OnBeforeDeleteEvent` /
    /// `OnAfterDeleteEvent` subscriber (a platform publisher in the program
    /// graph, `build::inject_platform_event_publishers`): BC refuses it with an
    /// error (measured on BC 28.4). Written at attach
    /// (`program_calls::mark_delete_events_subscribed`); `false` for every
    /// other operation. Never serialized.
    pub delete_events_subscribed: bool,
    /// ENG-482 (sol r1): a `Truncate` receiver's temporariness by declaration alone,
    /// the proof its `truncate-temporary` error rests on: `Some(true)` for a
    /// `temporary` modifier token on the variable, parameter or return value, a
    /// `TableType = Temporary` table ([`ModelTable::is_temporary`]) or a
    /// `SourceTableTemporary` page's implicit `Rec`/`xRec`; `Some(false)` for a local,
    /// global, by-value parameter or return value declared without the token;
    /// `None` otherwise (a `var` parameter, an implicit `Rec`, a call result, a
    /// `RecordRef`) and for every other operation. Unlike `temp_state` it never
    /// takes an entry guard or a substring of a table name.
    /// Written by `workspace::truncate_declared_temporary` and `record_types`.
    /// Never serialized.
    pub declared_temporary: Option<bool>,
}

impl ModelRecordOperation {
    /// The operation as evidence shows it: `Var.Op` (`?.Op` with no variable),
    /// or for a platform dataset operation its reason (B6), which names the
    /// object, the item and the property, since no code at the site says it.
    #[must_use]
    pub fn evidence_text(&self) -> String {
        if let Some(reason) = &self.dataset_reason {
            return reason.clone();
        }
        let var = if self.record_variable_name.is_empty() {
            "?"
        } else {
            self.record_variable_name.as_str()
        };
        format!("{var}.{}", self.op)
    }
}

/// A lexical variable (params → locals → globals) carrying its declared type, for
/// the record-op lexical-scope fallback.
#[derive(Debug, Clone)]
pub struct ModelVariable {
    pub name: String,
    pub declared_type: String,
    /// True when this variable is a routine parameter. Required by the R3a-3 L4
    /// value-source classifier (`classifyIdentifier`: a parameter resolves to a
    /// `parameter` ValueSource, a local to its initializer / `constant-var`).
    pub is_parameter: bool,
    /// 0-based parameter index when `is_parameter`.
    pub parameter_index: Option<u32>,
    /// The L2-captured one-hop initializer (`VariableSymbol.initializer`) as raw
    /// ValueSource JSON. Required by the R3a-3 value-source classifier so local
    /// dispatch / IO targets resolve to their literal/enum source (e.g.
    /// `CodeunitId := 50100; Codeunit.Run(CodeunitId)` → literal 50100).
    pub initializer: Option<serde_json::Value>,
    /// Variable scope forwarded from the L2 `PVariableSymbol.scope`:
    /// `"local" | "parameter" | "global"`. `None` only for construction paths
    /// that lack the L2 symbol (defensive). Additive — ModelVariable is not
    /// Serialize-derived. Consumed by d57 (global-collection growth).
    pub scope: Option<String>,
    /// Forwarded from [`crate::program::body::features::PVariableSymbol::fixed_local`]:
    /// set only for a local with one declaration the routine can see. Read by
    /// the implicit-error rule for a statement `Evaluate` (G52).
    pub fixed_local: Option<crate::program::body::features::FixedLocal>,
}

/// A routine's lexical variable list — **params → locals → non-shadowed object
/// globals** — stored WITHOUT replicating the object's globals into every routine.
///
/// An object's globals are byte-identical for each of its routines (lowercased name,
/// canonicalized declared type, `scope: Some("global")`, never a parameter, never an
/// initializer), so one `Arc<[ModelVariable]>` per object is shared by all of them. On
/// the 8020 corpus that removed 2,997,353 copies of 53,186 distinct globals — a 56.4×
/// replication costing ~443 MB of payload (see `.superpowers/sdd/scope-l3-substrate.md`
/// §3.3). This is L4 pattern (a) recurring in L3.
///
/// **This is a representation change only.** [`RoutineVariables::iter`] yields exactly
/// the flat list the L2 projection emits (`PFeatures::variables`) — same elements, same
/// order, same shadowing — and the assembly path asserts that round trip in debug
/// builds. Two invariants the consumers depend on, both preserved:
///
/// * **order is params → locals → globals.** `record_types.rs`'s pass-2b builds a
///   name→declared-type map with `entry().or_insert()` (FIRST-wins), so the innermost
///   declaration must come first; `capability_cone.rs`'s `VarInfo` map is LAST-wins
///   over the same sequence and needs the globals last.
/// * **the sequence is name-unique on the lowercased name.** A param/local shadows a
///   same-named global (recorded in `shadowed` below), and duplicate globals within an
///   object are deduped first-wins by [`crate::program::body::ir_walk::ir_object_globals`].
///
/// Nothing mutates a routine's variables after assembly (unlike `record_variables`,
/// which `record_types.rs` upgrades per routine — see the L-6 hazard note in the
/// scoping report), so sharing cannot leak a per-routine change to a sibling.
#[derive(Debug, Clone, Default)]
pub struct RoutineVariables {
    /// The routine's OWN variables: parameters in declaration order, then locals —
    /// exactly the `scope != "global"` prefix of the L2 list.
    own: Vec<ModelVariable>,
    /// The owning object's globals, shared with every sibling routine.
    globals: Arc<[ModelVariable]>,
    /// Ascending indices into `globals` this routine SHADOWS (it declares a param or
    /// local of the same lowercased name). Empty for almost every routine, and an
    /// empty `Box<[u32]>` does not allocate — precomputed so [`Self::iter`] never
    /// re-scans `own` by name for every global (an O(own × globals) name scan);
    /// the ascending order lets [`Self::iter`]'s own per-global membership test run
    /// as a `binary_search` (O(log shadowed)) rather than a linear scan.
    shadowed: Box<[u32]>,
    /// ENG-493: an extension's base object's `protected var`s (empty otherwise), shared with
    /// every sibling routine. Not part of [`Self::iter`] (the L2 list); [`Self::find`] reads
    /// them after the own variables and the globals, as the resolver's scope does.
    inherited: Arc<[ModelVariable]>,
    /// ENG-1303: [`crate::program::body::ir_walk::label_names`], read by [`Self::label_owner`].
    label_names: Box<[(String, Option<String>)]>,
    /// ENG-1303: the second part of `label_names`' answer: a name that is no variable may be a field.
    others_may_be_fields: bool,
}

/// ENG-1303: what the name before `::` stands for in a routine.
pub enum LabelOwner<'a> {
    /// A variable, or the named return value, of this type.
    Typed(&'a str),
    /// In some build a variable of this type, in another perhaps one of another type or none.
    InSomeBuild(&'a str),
    /// No variable, but perhaps a field or a column: the object's kind doesn't rule it out.
    MaybeField,
    /// No variable: an enum, or a field of the `Rec` row.
    NoVariable,
}

impl RoutineVariables {
    /// ENG-1303: with what [`Self::label_owner`] needs.
    #[must_use]
    pub(crate) fn with_label_names(
        mut self,
        (names, others_may_be_fields): (Vec<(String, Option<String>)>, bool),
    ) -> Self {
        self.label_names = names.into();
        self.others_may_be_fields = others_may_be_fields;
        self
    }

    /// ENG-1303: what the name `is_name` accepts stands for in a label (`Gear::Lift`).
    pub fn label_owner(&self, is_name: impl Fn(&str) -> bool) -> LabelOwner<'_> {
        let named = self.label_names.iter().find(|(n, _)| is_name(n));
        match (named, self.find(|v| is_name(&v.name))) {
            (Some((_, Some(ty))), _) => LabelOwner::Typed(ty),
            (Some((_, None)), Some(v)) => LabelOwner::InSomeBuild(&v.declared_type),
            (None, Some(v)) => LabelOwner::Typed(&v.declared_type),
            (_, None) if self.others_may_be_fields => LabelOwner::MaybeField,
            (_, None) => LabelOwner::NoVariable,
        }
    }

    /// ENG-493: these variables plus the base object's `protected var`s an extension sees.
    #[must_use]
    pub fn with_inherited(mut self, inherited: Arc<[ModelVariable]>) -> Self {
        self.inherited = inherited;
        self
    }

    /// ENG-493: the first variable `is_name` accepts in the routine's scope: a parameter or
    /// local, then an object global, then a base object's `protected var` (the resolver's
    /// receiver Step 2 before Step 2c). alc 18.0.41 accepts an extension global named like a
    /// base protected var and binds the label to the extension's own global (probe:
    /// engine-notes/eng493/alc-p34*), so the own global comes first.
    pub fn find(&self, is_name: impl Fn(&ModelVariable) -> bool) -> Option<&ModelVariable> {
        self.iter()
            .chain(self.inherited.iter())
            .find(|v| is_name(v))
    }

    /// A routine with no object globals in scope — dependency/ABI routines (whose
    /// globals are not modelled at all) and test fixtures.
    pub fn from_own(own: Vec<ModelVariable>) -> Self {
        Self {
            own,
            globals: Arc::default(),
            ..Self::default()
        }
    }

    /// Assemble from the routine's own params/locals plus the owning object's shared
    /// global table.
    ///
    /// Both name sets are already lowercased by the L2 projection
    /// (`ir_variables`/`ir_object_globals` both apply `fold_identifier`), so the
    /// shadow test is exact string equality — the same test the inlined
    /// `HashSet<String>` in `ir_variables` performs.
    pub fn new(own: Vec<ModelVariable>, globals: Arc<[ModelVariable]>) -> Self {
        let shadowed: Box<[u32]> = if own.is_empty() || globals.is_empty() {
            Box::default()
        } else {
            globals
                .iter()
                .enumerate()
                .filter(|(_, g)| own.iter().any(|o| o.name == g.name))
                .map(|(i, _)| i as u32)
                .collect()
        };
        Self {
            own,
            globals,
            shadowed,
            ..Self::default()
        }
    }

    /// ENG-176: the routine's own variables (parameters, then locals), in order.
    #[must_use]
    pub fn own(&self) -> &[ModelVariable] {
        &self.own
    }

    /// ENG-176: the owning object's globals, every one (shadowed or not), in order.
    #[must_use]
    pub fn globals(&self) -> &[ModelVariable] {
        &self.globals
    }

    /// The routine's full lexical scope, in the L2 order: params → locals → the
    /// object's globals it does not shadow.
    pub fn iter(&self) -> impl Iterator<Item = &ModelVariable> {
        let shadowed = &self.shadowed;
        self.own.iter().chain(
            self.globals
                .iter()
                .enumerate()
                .filter(move |(i, _)| shadowed.binary_search(&(*i as u32)).is_err())
                .map(|(_, g)| g),
        )
    }
}

/// A routine parameter (the L3-relevant subset of al-sem's `ParameterSymbol`) —
/// drives arity matching, `calleeParameterIsVar` upgrades, and overload arg-type
/// disambiguation (`typeText`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ModelParameter {
    /// Positional index (0-based) — the EventSymbol parameter shape.
    pub index: u32,
    pub name: String,
    pub type_text: String,
    pub is_var: bool,
    /// True when the declared type is a `Record` (drives the event param shape).
    pub is_record: bool,
    /// Record table name (unquoted), when `is_record`.
    pub table_name: Option<String>,
    /// Declared with the `temporary` keyword. On a `var` parameter that is the author's intent, no
    /// proof: the record is the caller's (ENG-1026). Also set where a `local` event hands a subscriber
    /// such a parameter's record (`event_param_temp`).
    pub declared_temporary: bool,
    pub copied: CopiedInSomeBuilds,
}

/// ENG-1227: whether another `#if` build may take a `var` record parameter as a copy, which is never
/// temporary (measured on BC 28.4). Not the other way round: where the version that is read takes the copy,
/// that build surely writes it, and a `yes` needs one build only. A handover of any but a stored record is
/// then not decided: `program_calls::open_handovers_to_copies` takes the certain target from it, before
/// anything reads the calls, and is the only reader.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct CopiedInSomeBuilds(bool);

impl CopiedInSomeBuilds {
    #[must_use]
    pub(super) fn is_set(self) -> bool {
        self.0
    }
}

/// A routine row's access, each `local`, `internal`, `protected` or `None` (public). ENG-1178: the
/// `#if` copies of a routine are a row each and their access can differ, so a reader says which
/// question it asks: [`ModelRoutine::written_access`] or [`ModelRoutine::widest_access`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RoutineAccess {
    written: Option<&'static str>,
    widest: Option<&'static str>,
}

impl RoutineAccess {
    /// `word` in every build; any other word is public.
    #[must_use]
    pub fn new(word: Option<&str>) -> Self {
        let known = ["local", "internal", "protected"];
        let written = known.into_iter().find(|k| Some(*k) == word);
        Self {
            written,
            widest: written,
        }
    }

    /// The wider of two copies' access. `internal` and `protected` do not order: public.
    fn wider(a: Option<&'static str>, b: Option<&'static str>) -> Option<&'static str> {
        match (a, b) {
            _ if a == b => a,
            (Some("local"), wide) | (wide, Some("local")) => wide,
            _ => None,
        }
    }
}

/// A workspace routine (the L3-relevant subset).
#[derive(Debug, Clone)]
pub struct ModelRoutine {
    /// Internal routine id: `${modelInstanceId}/${canonicalRoutineKeyHash}`.
    pub id: String,
    /// StableRoutineId: `${stableObjectId}#${64 lowercase hex}` — the
    /// modelInstanceId-independent key the L3 record-type projection emits, and
    /// the id `l5::fingerprint` substitutes into every `rootCauseKey`. The hex is
    /// the `normalizedSignatureHash` for a member-less routine and its
    /// enclosing-member fold for a member trigger (`enclosing_member` below); see
    /// [`crate::engine::ids::to_stable_routine_id_from_parts`].
    pub stable_routine_id: String,
    /// Owning object's internal id.
    pub object_id: String,
    /// Owning object's type (`Codeunit` / `Page` / `Table` / …) for the projection.
    pub object_type: String,
    pub name: String,
    /// Routine kind (`procedure` / `trigger` / `event-publisher` /
    /// `event-subscriber`) — drives the event-graph publisher/subscriber passes.
    pub kind: String,
    /// Structured attributes (the grammar-derived AttributeInfo shape) — the event
    /// graph reads `[IntegrationEvent]`/`[BusinessEvent]`/`[EventSubscriber]` args.
    pub attributes_parsed: Vec<crate::program::attributes::AttributeInfo>,
    /// Owning object's app guid — the EventEdge `subscriberAppId`.
    pub app_guid: String,
    /// Owning object's number — for the publisher's `publisherObjectId`.
    pub object_number: i64,
    /// The return-type-aware normalized signature hash — the EventSymbol
    /// `signatureHash` for REAL publisher routines.
    pub normalized_signature_hash: String,
    /// L2 `bodyAvailable` — the routine has a `code_block` body (routine-indexer.ts).
    /// The L3 coverage (R2d) counts these. Set from the SAME `find_code_block`
    /// the L2 projection uses so the flag cannot drift.
    pub body_available: bool,
    /// L2 `parseIncomplete` — the routine's subtree has a tree-sitter ERROR node.
    /// R2d projects parse-incomplete routines' StableRoutineIds.
    pub parse_incomplete: bool,
    /// The routine's own record variables, then its object declaration's global ones it does
    /// not shadow. ENG-99: each row is an `Arc`; the globals are ONE row per object declaration,
    /// shared by every routine of it, with the object-level id (`{object_id}/grv/{name}`). A
    /// per-routine change to one goes through `Arc::make_mut` at the pass that makes it, so it
    /// copies that row for that routine only (see `record_types`).
    pub record_variables: Vec<std::sync::Arc<ModelRecordVariable>>,
    pub record_operations: Vec<ModelRecordOperation>,
    /// Field accesses (from L2 body walk). Required by the R3a-2 summary
    /// engine to derive RecordRoleSummary.readsFields per record parameter.
    pub field_accesses: Vec<crate::program::body::features::PFieldAccess>,
    /// Agent-tasks D1: bare identifiers read or written through the routine's
    /// implicit record (`Amount := 0` in a table trigger), not matched against
    /// the table's fields yet (`ir_walk::IrSpine::implicit_field_accesses`).
    /// Its consumers read it through [`ModelRoutine::field_access_sites`]
    /// (`alsem query touches --field` and the field writers, so `explain
    /// --field` and d65's writer index; a size probe in `field_touches` counts
    /// it directly); kept apart from `field_accesses` so the detectors that
    /// read that list do not move. Empty for a symbol-only row.
    pub implicit_field_accesses: Vec<crate::program::body::features::PFieldAccess>,
    /// The routine's lexical scope (params → locals → non-shadowed object globals).
    /// Iterate with `.iter()`; see [`RoutineVariables`] for why the globals are shared
    /// rather than replicated per routine.
    pub variables: RoutineVariables,
    /// Declared parameters (in order) — drives arity + var-ness + arg-type
    /// disambiguation. Empty for trigger routines with no parameter list.
    pub parameters: Vec<ModelParameter>,
    /// Read it through [`ModelRoutine::written_access`] or [`ModelRoutine::widest_access`].
    pub access: RoutineAccess,
    /// Declared return type text (`type_specification` text), if any — used by
    /// `inferCallExprReturnType` for overload arg-type disambiguation.
    pub return_type: Option<String>,
    /// The routine's call sites (L2 body-walk output), the resolver input.
    pub call_sites: Vec<crate::program::body::features::PCallSite>,
    /// The routine's operation sites (L2 body-walk output). Required by the R3a-3
    /// L4 capability extraction (commit family reads `kind === "commit"`, error
    /// family reads `kind === "error-call"`), and the unreachable-exclusion pass
    /// (sites with `controlContext === "unreachable"` are dropped before family
    /// dispatch — mirrors al-sem `extractCapabilities`).
    pub operation_sites: Vec<crate::program::body::features::POperationSite>,
    /// The CFN statement-tree skeleton (L2 body-walk output). Required by the
    /// R3a-2 branch-aware CFG walker (`walkCFG` port) to join role state-sets at
    /// if/case/loop. `None` for opaque / TryFunction / bodyless routines (the
    /// walker then falls back to the straight-line pass, mirroring al-sem).
    /// Immutable once projected, so behind an `Arc`: a workspace session's
    /// kept rows and every revision's model share one tree (context-server
    /// stage 3).
    pub statement_tree: Option<std::sync::Arc<crate::program::body::features::PCFNNode>>,
    /// Computed once where the row is built (ENG-30): a `with`, or a body whose tree was dropped as
    /// untrusted and whose text may hold one (`features::may_hold_a_with`). [`OpTemp::get`]
    /// reads it on every temp-state read, so it is a field, not a tree walk.
    pub names_opaque: bool,
    /// The routine's loops (L2 body-walk output). L2 data that the L3
    /// record-type projection drops, forwarded here for L5 detectors (d4 reads
    /// `routine.features.loops`). Additive — never reaches an R0–R3 golden.
    pub loops: Vec<crate::program::body::features::PLoop>,
    /// #160 step 10 (§4.2): the parsed file this row was projected from; `None`
    /// for a symbol-only row (it has no sites).
    pub file: Option<crate::program::site_key::FileIx>,
    /// #160 step 10 (§4.2): the expression index of each site, parallel to
    /// `call_sites`, `record_operations` and `operation_sites`. With `file`, a
    /// site's key. The body walk fills it at the pushes that number the sites.
    pub site_exprs: crate::program::site_key::SiteExprs,
    /// The routine's OWN declaration anchor (the procedure / trigger_declaration
    /// node range, with `syntax_kind` = "procedure" / "trigger_declaration").
    /// al-sem `routine-indexer.ts:419` builds this as the routine's `sourceAnchor`.
    /// Captured during L2/L3 assembly where the routine NODE is available. Read by
    /// d19 (primaryLocation + evidence) and d29 (first evidence step). Additive —
    /// the L3 record-type projection is field-allowlisted so this never reaches an
    /// R0–R3 golden.
    pub source_anchor: crate::program::body::features::PAnchor,
    /// 0-based first line of the declaration: the minimum of the routine node's
    /// start row and every attached attribute's start row (#71). `source_anchor`
    /// is unchanged.
    pub declaration_start_line: u32,
    /// Lowercased / sorted / deduped identifier references in the routine body
    /// (L2 features `identifierReferences`). Read by d19 to test parameter use.
    /// Additive — forwarded verbatim from L2.
    pub identifier_references: Vec<String>,
    /// Unreachable-after-exit statements recorded during the L2 body DFS
    /// (`features.unreachableStatements`). Read by d20. Additive — forwarded verbatim.
    pub unreachable_statements: Vec<crate::program::body::features::PUnreachableStatement>,
    /// Whether the routine body contains any branching (`features.hasBranching`).
    /// Read by d43's `classify_subscriber` / `publisher_branch_facts`. Additive —
    /// forwarded verbatim from L2; dep (bodyless) routines default `false`.
    pub has_branching: bool,
    /// Variable assignments (`features.varAssignments`) — `lhsName` + optional
    /// `rhsLiteralValue`. Read by d43 to detect `IsHandled := true` setters.
    /// Additive — forwarded verbatim from L2.
    pub var_assignments: Vec<crate::program::body::features::PVarAssignment>,
    /// Condition references (`features.conditionReferences`) — identifiers used in
    /// guard positions, with their reference anchors. Read by `enumerate_dispatch_sites`
    /// (d43) to find post-call IsHandled guards. Additive — forwarded verbatim from L2.
    pub condition_references: Vec<crate::program::body::features::PConditionReference>,
    /// Field/control/action/dataitem member name for a member-trigger routine — the
    /// unescaped logical identifier (inner `""` collapsed to `"`) of the enclosing
    /// member wrapper (field_declaration / page_field / action_declaration /
    /// report_dataitem / query_dataitem). `None` for procedures and object-level
    /// triggers (OnRun / OnOpenPage). Additive — `ModelRoutine` is NOT `Serialize`-derived
    /// (it has only `#[derive(Debug, Clone)]`), so this never reaches an R0–R3 golden.
    /// (RE-3 / RE-4)
    pub enclosing_member: Option<String>,
    /// Output validation V3 (§2.1): what kind of member `enclosing_member` names
    /// and its caption, for the one routine display
    /// (`Page X.action(Name "Caption")::OnAction`, `Table X."Field"::OnValidate`).
    /// `None` exactly when `enclosing_member` is `None`, and for a symbol-only
    /// row (the display then infers the kind from the trigger name,
    /// [`crate::engine::l5::routine_rollup::infer_member_kind`]). A plain fact
    /// read from the IR at assembly, in every build profile (a few bytes per
    /// member trigger).
    pub member_detail: Option<MemberDetail>,
    /// StableObjectId of the object that DECLARES this trigger (the object decl in
    /// scope at assembly — the EXTENSION object for an extension-declared trigger).
    /// Honest metadata; the AL CPU-profile frame carries no extension identity, so this
    /// is profile-UNJOINABLE for the multi-extension collision (RE-5). `None` for
    /// non-member routines. Additive — never reaches an R0–R3 golden.
    pub originating_object: Option<String>,
    /// Source range of the member WRAPPER node (field_declaration / page_field /
    /// action_declaration / report_dataitem / query_dataitem) — the boundary the
    /// finding-side position discriminator (E3) matches a finding's primaryLocation
    /// against. `None` for non-member routines. Additive — never reaches an R0–R3
    /// golden. (RE-2)
    pub enclosing_member_range: Option<crate::program::body::features::PAnchor>,
    /// G-2 Part 2 (runtime-implied tempness): the lowercased receiver name of a
    /// routine ENTRY guard `if not <X>.IsTemporary[()] then Error(...)`, or
    /// `then exit` (ENG-1090) — the
    /// routine's FIRST executable statement, with `<X>` a record var/param
    /// (incl. promoted globals) or the implicit `Rec`/`xRec`. The guard PROVES
    /// `<X>` is temporary for the rest of the body, which does not run
    /// otherwise; `record_types.rs` upgrades `<X>`'s ops to `Known(true)`. It
    /// says nothing about the caller's record: after an `exit` the caller goes on.
    /// `None` for any other shape (conservative — detectors keep firing).
    /// Additive — `ModelRoutine` is NOT Serialize-derived, never reaches a golden.
    pub entry_temp_guard_receiver: Option<String>,
    /// What the routine exits on before anything else runs, when it is a
    /// table-event subscriber's guard: `if Rec.IsTemporary() then exit;`,
    /// `if not RunTrigger then exit;`
    /// ([`crate::program::table_event_guard::subscriber_entry_exits`]). A
    /// table-event edge from a site that proves the situation is dropped
    /// (`program_calls`). Empty for any other routine. A few bits per row,
    /// kept by every profile.
    pub table_event_exits: crate::program::table_event_guard::EntryExits,
    /// ENG-78: the line of the first statement with an `#if` inside it, 1-based
    /// ([`crate::program::body::ir_walk::varying_statement`]). `None` for nearly every routine.
    pub varying_line: Option<u32>,
    /// ENG-1303: whether the parameters, or the variables it sees, are listed as one build has them
    /// only (an `#if` in the signature, or a nested one in a `var` section).
    pub declarations_vary: bool,
    /// ENG-1186: which of its object's rows at one place in the source declares this routine: `0`,
    /// but for a later copy of an object whose header `#if` splits over several bases. The copies
    /// share one body, so no place in the source tells their routines apart
    /// ([`DeclaringObjects::of`](super::declaring::DeclaringObjects::of) reads it).
    pub object_copy: u32,
    /// ENG-1186: why what the names in this routine mean depends on the build, whatever its calls
    /// resolve to: no answer about it is a `no`. `program_calls::attach_program_calls` sets the reasons
    /// that are about the object's base; before, only [`NamesVary::OwnRecord`] is there.
    pub names_vary: Option<NamesVary>,
    /// The local RecordRefs whose every binding is provable
    /// ([`crate::program::recordref_table::local_recordref_bindings_all`]):
    /// `record_types` gives their operations the one table the bindings
    /// name. Empty for most routines.
    pub recordref_bindings: Vec<(String, Vec<crate::program::recordref_table::Binding>)>,
    /// Engine limits B5: the record reads a `FieldRef` call makes, each as an
    /// operation on the FieldRef's record (`FieldRef.CalcField()` as a
    /// `CalcFields`, `FieldRef.SetFilter` / `SetRange` as that filter), with
    /// its FlowField reads ([`ModelRecordOperation::flow_field_reads`]).
    /// Written at L3 resolve by
    /// [`super::flow_fields::attach_flow_field_reads`]; ids are
    /// `{call site id}/fieldref`. Kept apart from `record_operations`, so the
    /// detectors see exactly the operations they saw before; the effect
    /// builders read both ([`ModelRoutine::effect_operations`]). Empty for
    /// most routines.
    pub field_ref_operations: Vec<ModelRecordOperation>,
    /// The routine's rules (intent-evidence spec §4.2): `None` when the view
    /// did not declare `ViewNeeds::rules` (not built), `Some(vec![])` when they
    /// were built and the routine has none (a routine with no body, a
    /// symbol-only row included, has none of its own). Read through
    /// [`ModelRoutine::rules`], which fails loudly on `None`. Set by
    /// [`settle_rules`] after resolution, from `rule_drafts`.
    pub rules: Option<Vec<crate::program::body::rules::PRule>>,
    /// Build-local (assembly -> attach): the rules' assembly half, settled into
    /// `rules` by [`settle_rules`] and then dropped. `Some` exactly when the
    /// assembly built rules.
    pub rule_drafts: Option<Vec<crate::program::body::rules::RuleDraft>>,
    /// The evidence card's text for this routine (intent-evidence spec §4.4):
    /// its doc comment, its object's caption, the page actions it is a trigger
    /// of, and a test's own assert count. `None` when the view did not declare
    /// `ViewNeeds::card_text` (not built); a symbol-only row of a model that
    /// built them gets an empty one (the model has no source for it). Read
    /// through [`ModelRoutine::card_text`], which fails loudly on `None`.
    pub card_text: Option<Box<CardText>>,
    /// The enclosing conditions of the routine's sites
    /// ([`crate::program::body::site_guards`], agent-tasks design §9.4).
    /// `None` when the view did not declare `ViewNeeds::site_guards` (not
    /// built); a symbol-only row of a model that built them gets an empty one.
    /// Read through [`ModelRoutine::site_guards`], which fails loudly on
    /// `None`.
    pub site_guards: Option<Box<crate::program::body::site_guards::SiteGuards>>,
    /// ENG-758: what each `repeat` loop does to every row
    /// ([`crate::program::body::loop_row_work`]), read by d5. Built at assembly for every
    /// routine with a body, ungated (a default detector reads it; measured before any gate,
    /// the `declared-needs` skill). Empty for a routine with no body.
    pub loop_row_work: Box<crate::program::body::loop_row_work::LoopRowWorks>,
}

/// One routine's text for `alsem explain` (intent-evidence spec §4.4), read
/// from the IR at assembly. Every text is as the IR lowers it: one entry per
/// textually present `#if` arm, so more than one means the arms differ.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CardText {
    /// The routine's doc comment (`RoutineDecl::doc`).
    pub doc: Option<String>,
    /// The leading string literal of each object-level `Caption` property of
    /// the routine's object (`Caption = 'x', Comment = 'c'` gives `x`).
    pub object_caption: Vec<String>,
    /// The page actions whose `OnAction` trigger this routine is.
    pub actions: Vec<CardAction>,
    /// A `[Test]` procedure's own assert count (`test_quality::body_counts`:
    /// the asserts in its own body, not in the helpers it calls); `None` for
    /// any other routine.
    pub own_asserts: Option<usize>,
}

/// A member trigger's member (output validation V3, §2.1): its kind and its
/// caption as the source declares it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberDetail {
    /// `field`, `action`, `dataitem`, `control` or `element`.
    pub kind: &'static str,
    /// The member's first `Caption` literal (a table field's or an action's);
    /// `None` when it declares none or the member kind carries none here.
    pub caption: Option<String>,
}

/// The member of member trigger `rix` of object `o` (V3 §2.1): an action when
/// one of `o.actions` holds the trigger, a dataitem when the trigger has a
/// dataitem source table, else the kind the trigger name and object type say
/// ([`crate::engine::l5::routine_rollup::infer_member_kind`]); a table field's
/// caption from `o.fields`.
fn member_detail_of(
    o: &al_syntax::ir::ObjectDecl,
    rix: usize,
    ir_routine: &al_syntax::ir::RoutineDecl,
    object_type: &str,
    member: &str,
) -> MemberDetail {
    // ENG-20: a request page's own trigger, whatever its name.
    if ir_routine.is_request_page_trigger() {
        return MemberDetail {
            kind: crate::engine::l5::routine_rollup::REQUEST_PAGE_KIND,
            caption: None,
        };
    }
    if let Some(a) = o.actions.iter().find(|a| a.triggers.contains(&rix)) {
        return MemberDetail {
            kind: "action",
            caption: a.caption.first().cloned(),
        };
    }
    // ENG-655: a report extension's `modify(<dataitem>)` trigger (`OnAfterAfterGetRecord`, …) too.
    if ir_routine.in_report_dataitem() {
        return MemberDetail {
            kind: "dataitem",
            caption: None,
        };
    }
    let kind = crate::engine::l5::routine_rollup::infer_member_kind(object_type, &ir_routine.name);
    let caption = (kind == "field")
        .then(|| {
            o.fields
                .iter()
                .find(|f| f.name.eq_fold_identifier(member))
                .and_then(|f| f.caption.first().cloned())
        })
        .flatten();
    MemberDetail { kind, caption }
}

/// A page action as `alsem explain` shows it (from `al_syntax::ir::ActionDecl`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardAction {
    pub name: String,
    /// The grammar keyword: `action`, `systemaction`, `fileuploadaction`,
    /// `customaction`.
    pub kind: &'static str,
    pub caption: Vec<String>,
    pub tooltip: Vec<String>,
    /// The raw `RunObject` value(s), one per `#if` arm (`ActionDecl::run_object`):
    /// `Codeunit "Post"`, `Page 50100`. Empty for an action with none.
    pub run_object: Vec<String>,
    pub anchor: crate::program::body::features::PAnchor,
}

/// Why the names in a whole routine may mean something else than the engine read: in another build
/// (ENG-1186), or in every build (ENG-1201). Each reason is an
/// uncertainty kind of its own ([`Self::kind`]) with one text for the user; every reader goes through
/// [`Self::of_reason`] or [`ModelRoutine::names_vary`], so a new reason is a variant here and the place
/// that sets it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NamesVary {
    /// Its object extends another object in another build: a name may be the platform's method in one
    /// build and a procedure or variable of the base in another.
    Base,
    /// ENG-1201: the name of the object its object extends doesn't say which object that is: a name may
    /// be a procedure or variable of any of them
    /// ([`crate::program::node_extract::ObjectNode::base_name_is_shared`]).
    BaseName,
    /// ENG-1307: `Rec` or `xRec` is a variable of the routine's own in one build and its object's record
    /// in another ([`crate::program::body::ir_walk::own_record_varies`]).
    OwnRecord,
}

impl NamesVary {
    pub const ALL: [Self; 3] = [Self::Base, Self::BaseName, Self::OwnRecord];

    /// The uncertainty kind, which is also the coverage reason.
    #[must_use]
    pub const fn kind(self) -> &'static str {
        match self {
            Self::Base => "base-varies-by-build",
            Self::BaseName => "base-name-ambiguous",
            Self::OwnRecord => "own-record-varies-by-build",
        }
    }

    /// What is not known, as a user reads it. No capital and no full stop: readers build
    /// their sentence around it.
    #[must_use]
    pub const fn text(self) -> &'static str {
        match self {
            Self::Base => "which object this extension extends depends on the build",
            Self::BaseName => {
                "the name of the object this extension extends doesn't say which one it is"
            }
            Self::OwnRecord => "which record `Rec` or `xRec` is depends on the build",
        }
    }

    /// [`Self::text`], with what the extension may extend: `only` the one with this model id, else each
    /// such extension of the program.
    #[must_use]
    pub fn text_in(self, calls: &super::calls::ResolvedCalls, only: Option<&str>) -> String {
        self.text_with(calls.shared_bases_text(only).as_deref())
    }

    /// [`Self::text_in`] with the names already asked for.
    #[must_use]
    pub fn text_with(self, shared_bases: Option<&str>) -> String {
        match shared_bases {
            Some(names) if self == Self::BaseName => format!("{} ({names})", self.text()),
            _ => self.text().to_string(),
        }
    }

    /// What follows from [`Self::text`], for a sentence that says "…, so …".
    #[must_use]
    pub const fn so(self) -> &'static str {
        match self {
            Self::Base => "another build may run other procedures",
            Self::BaseName => "other procedures may run",
            Self::OwnRecord => "another build may run other code",
        }
    }

    /// The one that `reason` names: an uncertainty kind, or a coverage reason with a text behind it.
    #[must_use]
    pub fn of_reason(reason: &str) -> Option<Self> {
        (Self::ALL.into_iter()).find(|v| reason.starts_with(v.kind()))
    }

    /// Why a list of what `routines` use is not whole, with at most three files; `None` when every
    /// name in them has one meaning.
    #[must_use]
    pub fn list_reason<'a>(
        calls: &super::calls::ResolvedCalls,
        routines: impl IntoIterator<Item = &'a ModelRoutine>,
    ) -> Option<String> {
        let mut files = std::collections::BTreeSet::new();
        let mut why = None;
        for r in routines {
            if let Some(v) = r.names_vary {
                why = why.or(Some(v));
                files.insert(r.source_anchor.source_unit_id.to_string());
            }
        }
        let more = if files.len() > 3 { " and more" } else { "" };
        let files: Vec<String> = files.into_iter().take(3).collect();
        Some(format!(
            "{}{more}: {}, so what the code there uses may not all be listed",
            files.join(", "),
            why?.text_in(calls, None)
        ))
    }
}

impl ModelRoutine {
    /// ENG-1307: whether the record this routine hands on as `name` may be another one in another build: its own `Rec`
    /// or `xRec`. Asked for each [`NamesVary`], because a routine keeps one and a base's comes before `OwnRecord`.
    #[must_use]
    pub fn record_varies(&self, name: Option<&str>) -> bool {
        let name = name.map(crate::program::body::node_util::strip_quotes);
        self.names_vary.is_some()
            && name.is_some_and(|n| n.eq_fold_identifier("rec") || n.eq_fold_identifier("xrec"))
    }

    /// The access this row's own text gives it: what a rule or a message about the declaration
    /// speaks of. Never proof of who calls the routine.
    #[must_use]
    pub fn written_access(&self) -> Option<&'static str> {
        self.access.written
    }

    /// The widest access any build gives the routine: who can call it. `local` only when every
    /// `#if` copy is.
    #[must_use]
    pub fn widest_access(&self) -> Option<&'static str> {
        self.access.widest
    }

    /// ENG-1026: whether the `#if` arms of its body split a block: it has no statement tree, and its
    /// record states are known only because its text holds no `with`.
    pub(crate) fn body_is_split(&self) -> bool {
        self.body_available && self.statement_tree.is_none() && !self.names_opaque
    }

    /// ENG-494: the routine declares an event: kind `event-publisher`, or an `event-subscriber` that also carries
    /// `[IntegrationEvent]`/`[BusinessEvent]`/`[InternalEvent]`. Such a routine keeps the subscriber kind (its id
    /// carries it) and is still an event: BC 28 raises its subscribers when it runs as one
    /// (`tests/bc-probes/eng494-subscriber-event`). Read this, not `kind == "event-publisher"`, to ask "is this an event".
    /// Some readers keep `kind` on purpose (d19, d59, `event_param_temp`: each says why) or until ENG-498 decides
    /// them (d3, d61, `literal_reach`, `raise_sites`, the impact keys).
    #[must_use]
    pub fn declares_event(&self) -> bool {
        self.kind == "event-publisher"
            || (self.kind == "event-subscriber"
                && self.attributes_parsed.iter().any(|a| {
                    matches!(
                        a.name.fold_identifier().as_str(),
                        "integrationevent" | "businessevent" | "internalevent"
                    )
                }))
    }

    /// Every field access of the routine's body: the qualified ones
    /// (`R.F`, `field_accesses`, tagged `"access"`) first, then the bare ones
    /// through the implicit record (`F := …` in a table, table-extension or
    /// page trigger, or in a `with` body; `implicit_field_accesses`, tagged
    /// `"implicit-access"`), each list in body order. The ONE definition of
    /// "the routine's field accesses" that `alsem query touches --field` and
    /// the field writers (`l5::field_writers`: `explain --field`, d65's writer
    /// index) both read, so the two never disagree on a site. A bare name is
    /// not checked against a table's fields here: a reader matches it by name.
    pub fn field_access_sites(
        &self,
    ) -> impl Iterator<Item = (&crate::program::body::features::PFieldAccess, &'static str)> {
        self.field_accesses.iter().map(|fa| (fa, "access")).chain(
            self.implicit_field_accesses
                .iter()
                .map(|fa| (fa, "implicit-access")),
        )
    }

    /// Every operation the effect builders read: the record operations, then
    /// the `FieldRef` operations (`field_ref_operations`, engine limits B5).
    /// The ONE list the base summary, the capability cone's table family, the
    /// operation index and `query touches`' table mode share, so an effect
    /// row always finds its operation. Detectors read `record_operations`.
    pub fn effect_operations(&self) -> impl Iterator<Item = &ModelRecordOperation> {
        self.record_operations
            .iter()
            .chain(&self.field_ref_operations)
    }

    /// The operation at index `i` of [`Self::effect_operations`].
    #[must_use]
    pub fn effect_operation(&self, i: usize) -> Option<&ModelRecordOperation> {
        self.record_operations.get(i).or_else(|| {
            self.field_ref_operations
                .get(i.checked_sub(self.record_operations.len())?)
        })
    }

    /// The control context, order and `asserterror` flag the evidence of the
    /// effect operation `ro` cites, from the sites in `call_sites` /
    /// `operation_sites` (the caller passes the ordered copies when it
    /// re-stamps order): a record operation takes its operation site's
    /// context and order and no `asserterror` flag (as before), a `FieldRef`
    /// operation takes its call site's.
    #[must_use]
    pub fn effect_operation_site<'s>(
        ro: &ModelRecordOperation,
        call_sites: &'s [crate::program::body::features::PCallSite],
        operation_sites: &'s [crate::program::body::features::POperationSite],
    ) -> EffectOperationSite<'s> {
        if let Some(site) = field_ref_op_call_site(&ro.id) {
            let cs = call_sites.iter().find(|cs| cs.id == site);
            return EffectOperationSite {
                control_context: cs.and_then(|c| c.control_context.as_deref()),
                order: cs.and_then(|c| c.order.as_deref()),
                under_asserterror: cs.is_some_and(|c| c.under_asserterror == Some(true)),
            };
        }
        let op = operation_sites.iter().find(|op| op.id == ro.id);
        EffectOperationSite {
            control_context: op.and_then(|o| o.control_context.as_deref()),
            order: op.and_then(|o| o.order.as_ref()),
            under_asserterror: false,
        }
    }

    /// The routine's rules. Reading them from a model built without
    /// `ViewNeeds::rules` is a bug and panics, in every build
    /// (`get_ordering_facts`'s pattern), so "not built" never reads as "none".
    #[must_use]
    pub fn rules(&self) -> &[crate::program::body::rules::PRule] {
        self.rules
            .as_deref()
            .expect("rules not built: declare ViewNeeds::rules")
    }

    /// The routine's evidence-card text. Reading it from a model built without
    /// `ViewNeeds::card_text` is a bug and panics, in every build, like
    /// [`ModelRoutine::rules`].
    #[must_use]
    pub fn card_text(&self) -> &CardText {
        self.card_text
            .as_deref()
            .expect("card text not built: declare ViewNeeds::card_text")
    }

    /// The routine's guard arms. Reading them from a model built without
    /// `ViewNeeds::site_guards` is a bug and panics, in every build, like
    /// [`ModelRoutine::rules`].
    #[must_use]
    pub fn site_guards(&self) -> &crate::program::body::site_guards::SiteGuards {
        self.site_guards
            .as_deref()
            .expect("site guards not built: declare ViewNeeds::site_guards")
    }

    /// ENG-758: the routine's loop row work (empty when it has no body).
    #[must_use]
    pub fn loop_row_work(&self) -> &crate::program::body::loop_row_work::LoopRowWorks {
        &self.loop_row_work
    }

    /// Whether this row marks a site of its own with `control_context` as never
    /// running. The one test `capability_cone::DeadSites` and d35 share. The mark
    /// is sound since ENG-14/ENG-80: lost `#if` boundaries fail closed (no marks on
    /// an untrusted row) and only an `Error` proven to raise on every run ends a
    /// path.
    pub(crate) fn site_is_dead_marked(&self, control_context: Option<&str>) -> bool {
        control_context == Some("unreachable")
    }
}

/// The suffix of a `FieldRef` operation's id
/// ([`ModelRoutine::field_ref_operations`]): `{call site id}/fieldref`.
pub const FIELD_REF_OP_SUFFIX: &str = "/fieldref";

/// The suffix of a call-result record operation's id (ENG-12:
/// `GetRef().Modify(true)`, a record operation on a function's returned record
/// of a known table): `{call site id}/callresult`.
pub const CALL_RESULT_OP_SUFFIX: &str = "/callresult";

/// The suffix of a Media import's record operation id (ENG-464: the Tenant Media
/// insert a `Media` / `MediaSet` import performs, `program_calls::media_import_operation`):
/// `{call site id}/media`.
pub const MEDIA_IMPORT_OP_SUFFIX: &str = "/media";

/// The suffix of the id of the `Modify` a page's saving call performs on the page's own row
/// (ENG-1126: `CurrPage.SaveRecord`, `program_calls::Converter::page_save_operation`):
/// `{call site id}/pagesave`.
pub const PAGE_SAVE_OP_SUFFIX: &str = "/pagesave";

/// ENG-464: whether record operation `op_id` is an insert whose key the platform generates
/// fresh (a Media import's Tenant Media row: a new media id each time), so two such inserts
/// never collide (a scan or a bulk write still meets the row). The one marker, its id (minted
/// only by
/// `program_calls::media_import_operation`); read by the capability fold
/// (`capability_cone::fact_inserts_fresh_platform_key`) for d44's overlap check.
#[must_use]
pub fn op_inserts_fresh_platform_key(op_id: &str) -> bool {
    op_id.ends_with(MEDIA_IMPORT_OP_SUFFIX)
}

/// The call site a `FieldRef`, call-result, Media-import or page-save operation id stands
/// for, `None` for any other operation id. Such an operation has no operation
/// site of its own, so its control context, order and `asserterror` state are
/// its call site's.
#[must_use]
pub fn field_ref_op_call_site(op_id: &str) -> Option<&str> {
    op_id
        .strip_suffix(FIELD_REF_OP_SUFFIX)
        .or_else(|| op_id.strip_suffix(CALL_RESULT_OP_SUFFIX))
        .or_else(|| op_id.strip_suffix(MEDIA_IMPORT_OP_SUFFIX))
        .or_else(|| op_id.strip_suffix(PAGE_SAVE_OP_SUFFIX))
}

/// What [`ModelRoutine::effect_operation_site`] returns.
pub struct EffectOperationSite<'s> {
    pub control_context: Option<&'s str>,
    pub order: Option<&'s crate::program::body::operation_order::OperationOrder>,
    pub under_asserterror: bool,
}

/// The assembled workspace L3 model (pre-resolve until `resolve` runs).
#[derive(Debug, Clone)]
pub struct ModelEntities {
    pub objects: Vec<ModelObject>,
    pub tables: Vec<ModelTable>,
    pub routines: Vec<ModelRoutine>,
}

// ---------------------------------------------------------------------------
// Table / field extraction (object-indexer.ts `indexTable` / `classifyField`).
// ---------------------------------------------------------------------------

/// `index_table` over the owned IR (fields/keys/TableType from `ObjectDecl`).
#[allow(clippy::too_many_arguments)]
fn index_table_ir(
    o: &al_syntax::ir::ObjectDecl,
    ir_file: &al_syntax::ir::AlFile,
    source: &str,
    object_id: &str,
    app_guid: &str,
    table_number: i64,
    table_name: &str,
    is_extension_stub: bool,
) -> ModelTable {
    let table_id = format!("{app_guid}/table/{table_number}");
    let fields: Vec<ModelField> = o
        .fields
        .iter()
        .map(|f| ModelField {
            id: format!("{table_id}/{}", f.number),
            physical_table_id: table_id.clone(),
            declaring_object_id: object_id.to_string(),
            declaring_app_id: app_guid.to_string(),
            field_number: f.number,
            name: f.name.clone(),
            field_class: f.field_class.clone(),
            data_type: f.data_type.clone(),
            is_blob_like: f.is_blob_like,
            captions: f.caption.clone(),
            calc_formula: f.calc_formula.clone(),
            table_relation: f.table_relation.clone(),
            table_relation_conditional: f.table_relation_in_some_builds,
            option_members: one_known(&f.option_members),
            option_captions: one_known(
                &f.option_caption
                    .iter()
                    .map(|c| c.as_deref().map(split_option_captions))
                    .collect::<Vec<_>>(),
            ),
            conditional: f.conditional,
            access: access_of(&f.access),
        })
        .collect();
    let fields_by_name: std::collections::HashMap<String, String> = fields
        .iter()
        .map(|f| (al_syntax::fold_identifier(&f.name), f.id.clone()))
        .collect();
    // `members` are already unquoted + lowercased by the lowerer.
    let keys = model_keys(
        &table_id,
        o.keys.iter().enumerate().map(|(i, members)| DeclaredKey {
            members: members.clone(),
            enabled: o.keys_enabled.get(i).copied().unwrap_or(Some(true)),
            conditional: o.keys_conditional.get(i).copied().unwrap_or(false),
        }),
        |name| fields_by_name.get(name).cloned(),
    );
    // Engine limits B2: only a `TableType = Temporary` every build has makes
    // the table temporary; an `#if`-only one leaves `Normal` possible.
    let is_temporary = o
        .properties
        .iter()
        .find(|p| p.name == "tabletype")
        .map(|p| !p.conditional && p.value.trim().fold_identifier() == "temporary")
        .unwrap_or(false);
    ModelTable {
        id: table_id,
        app_guid: app_guid.to_string(),
        table_number,
        name: table_name.to_string(),
        fields,
        keys,
        is_temporary,
        expects_temporary: crate::program::body::ir_walk::ir_table_expects_temporary(
            ir_file, source, o,
        ),
        is_extension_stub,
        extends_table_id: None,
        possible_fields: vec![],
        possible_keys: vec![],
    }
}

/// The 0-based first line of a routine's declaration: its own node, or its first
/// attached attribute when one sits above it (#71).
pub(crate) fn declaration_start_line(r: &al_syntax::ir::RoutineDecl) -> u32 {
    r.attributes_parsed
        .iter()
        .map(|a| a.origin.start.row)
        .fold(r.origin.start.row, u32::min)
}

/// ENG-482 (sol r1): [`ModelRecordOperation::declared_temporary`] of a `Truncate` on
/// the record variable `rv_id` (or, for a global or quoted receiver the body walk left
/// unbound, the receiver text `rv_name`) of `routine`, from its declaration alone (`rvars`:
/// the routine's rows, the object's promoted globals included, name-unique). `record_types`
/// adds the table's `TableType` and a `SourceTableTemporary` page's implicit `Rec`.
fn truncate_declared_temporary(
    ir: &al_syntax::ir::Ir,
    routine: &al_syntax::ir::RoutineDecl,
    globals: &[al_syntax::ir::VarDecl],
    rvars: &[std::sync::Arc<ModelRecordVariable>],
    rv_id: Option<&str>,
    rv_name: &str,
) -> Option<bool> {
    // The receiver text logical, as `HolderScope::text` reads it (rows keep logical names);
    // an indexed `X[1]` keeps its index and matches no row.
    let logical = crate::program::body::scope::unescape_al_identifier(
        crate::program::body::node_util::strip_quotes(rv_name),
    );
    let rv = rvars
        .iter()
        .find(|v| Some(v.id.as_str()) == rv_id)
        .or_else(|| rvars.iter().find(|v| v.name.eq_fold_identifier(&logical)))?;
    if rv.is_implicit_rec {
        return None;
    }
    if rv.scope == Some(VarScope::Global) {
        return global_declared_temporary(ir, routine, globals, &rv.name);
    }
    // ENG-800: of a header that varies by `#if`, one arm is read; another may leave the keyword out.
    let every_build = routine.body.is_none_or(|b| ir.signature_complete(b));
    if rv.is_parameter {
        let p = routine
            .params
            .get(usize::try_from(rv.parameter_index?).ok()?)?;
        // ENG-1026: a `var` parameter is its caller's record, the keyword or not.
        return (!p.by_ref).then_some(p.temporary && every_build);
    }
    if let Some((name, _)) = crate::program::body::ir_walk::named_return_var(routine)
        && rv.name.eq_fold_identifier(name)
    {
        return Some(routine.return_temporary() && every_build);
    }
    local_declared_temporary(ir, routine, globals, &rv.name)
}

/// ENG-800: [`declared_in_every_arm`] of a local `name` of `routine`; in a build without it the name
/// means the global.
pub(crate) fn local_declared_temporary(
    ir: &al_syntax::ir::Ir,
    routine: &al_syntax::ir::RoutineDecl,
    globals: &[al_syntax::ir::VarDecl],
    name: &str,
) -> Option<bool> {
    let own = declared_in_every_arm(&routine.locals, name)?;
    let behind = crate::program::body::ir_walk::globals_behind(ir, routine, globals, name);
    let listed = routine.body.is_none_or(|b| ir.locals_complete(b));
    Some(own && listed && declared_in_every_arm(behind, name).unwrap_or(true))
}

/// ENG-800: [`declared_in_every_arm`] of the global `name` as `routine` sees it.
pub(crate) fn global_declared_temporary(
    ir: &al_syntax::ir::Ir,
    routine: &al_syntax::ir::RoutineDecl,
    globals: &[al_syntax::ir::VarDecl],
    name: &str,
) -> Option<bool> {
    let listed = || crate::program::body::ir_walk::lists_every_variable(ir, routine);
    declared_in_every_arm(globals, name).map(|temporary| temporary && listed())
}

/// sol r2 W2: the `temporary` flag of `name`'s declarations (`#if` arms each keep
/// one); arms that disagree are physical in one build, so no proof of temporary:
/// `Some(false)`, which raises only a subscribed table's error.
fn declared_in_every_arm(decls: &[al_syntax::ir::VarDecl], name: &str) -> Option<bool> {
    let mut flags = decls
        .iter()
        .filter(|v| v.name.eq_fold_identifier(name))
        .map(|v| v.temporary);
    let first = flags.next()?;
    Some(first && flags.all(|t| t))
}

/// Whether a declared type's text has the `temporary` keyword, for a reader that has only the
/// text (an array variable's elements, an inherited `protected var`). The parser decides, since a table's
/// name may hold the word (`Record "Temporary Orders"`, `Record Temporary`); it runs only for
/// a text with the word in it.
pub(crate) fn declares_temporary(ty: &str) -> bool {
    ty.to_ascii_lowercase().contains("temporary")
        && al_syntax::parse(&format!("codeunit 1 X {{ var V: {ty}; }}"))
            .objects
            .first()
            .and_then(|o| o.globals.first())
            .is_some_and(|v| v.temporary)
}

/// The second half of the rules (intent-evidence spec §4.2): turn every row's
/// `rule_drafts` into `rules`. Runs after the calls are attached; a row with no
/// drafts (rules not declared) keeps `rules: None`.
pub(crate) fn settle_rules(m: &mut Model) {
    for r in &mut m.workspace.routines {
        if let Some(drafts) = r.rule_drafts.take() {
            r.rules = Some(crate::program::body::rules::settle_rules(&drafts));
        }
    }
}

/// `ModelParameter` rows from the routine-id path's `ParameterSymbol`s. `every_header`: they are read
/// from a header that is the same in every `#if` build.
fn model_parameters(
    syms: &[crate::program::body::scope::ParameterSymbol],
    every_header: bool,
) -> Vec<ModelParameter> {
    syms.iter()
        .map(|p| ModelParameter {
            index: p.index,
            name: p.name.clone(),
            type_text: p.type_text.clone(),
            is_var: p.is_var,
            is_record: p.is_record,
            table_name: p.table_name.clone(),
            declared_temporary: p.declared_temporary,
            copied: CopiedInSomeBuilds(p.is_var && p.is_record && !every_header),
        })
        .collect()
}

/// The stable routine id's `normalizedSignatureHash` over the same
/// `ParameterSymbol`s the internal routine id uses, so the two cannot drift.
fn signature_hash(
    name: &str,
    syms: &[crate::program::body::scope::ParameterSymbol],
    return_type: Option<&str>,
) -> String {
    let specs: Vec<crate::engine::ids::ParamSpec> = syms
        .iter()
        .map(|p| crate::engine::ids::ParamSpec {
            type_text: p.type_text.clone(),
            is_var: p.is_var,
        })
        .collect();
    crate::engine::ids::normalized_signature_hash(name, &specs, return_type)
}

/// ENG-163: each object's declared references in `ir_file`, by its position in
/// `ir_file.objects`: one pass over the file's text (`al_syntax::declared_refs`,
/// the lowerer's own object walk). The two walks read the same text with the
/// same code, so they find the same objects; an object one finds and the other
/// does not is a broken invariant, and a loud one ([`match_declared_refs`]).
fn declared_refs_by_object(
    ir_file: &al_syntax::ir::AlFile,
    source: &str,
    file_label: &str,
) -> Vec<al_syntax::ir::ObjectDeclaredRefs> {
    let found = al_syntax::declared_refs(source);
    match match_declared_refs(ir_file, found) {
        Ok(by_object) => by_object,
        Err(e) => panic!("ENG-163 declared references, {file_label}: {e}"),
    }
}

/// ENG-163: the pass's objects matched to `ir_file.objects`, position by
/// position, by kind and start byte; `Err` names the first object one walk has
/// and the other lacks.
pub(crate) fn match_declared_refs(
    ir_file: &al_syntax::ir::AlFile,
    found: Vec<al_syntax::ir::ObjectDeclaredRefs>,
) -> Result<Vec<al_syntax::ir::ObjectDeclaredRefs>, String> {
    if found.len() != ir_file.objects.len() {
        return Err(format!(
            "the lowerer has {} objects, the declared-reference pass {}",
            ir_file.objects.len(),
            found.len()
        ));
    }
    for (o, d) in ir_file.objects.iter().zip(&found) {
        if o.kind != d.kind || o.origin.byte().start != d.start {
            return Err(format!(
                "object {:?} {:?} at byte {} has no match in the declared-reference pass \
                 ({:?} at byte {})",
                o.kind,
                o.name,
                o.origin.byte().start,
                d.kind,
                d.start
            ));
        }
    }
    Ok(found)
}

/// ENG-163: one source file a [`declared_index_in_place`] fill reads: its
/// `source_unit_id` (`ws:<path>`, `dep:<guid>:<path>`, as the assembly names
/// it), its lowered tree and its text.
pub struct DeclaredFile<'a> {
    pub source_unit_id: String,
    pub tree: &'a al_syntax::ir::AlFile,
    pub text: &'a str,
}

/// ENG-163: `model`'s declared references, built from `files` by the
/// assembly's own steps (the pass, [`match_declared_refs`],
/// `project_declared_refs`, the `NoImplicitWith` settling), mapped onto the
/// model's objects by each object's source anchor. For a resident revision
/// built without them: the caller sets [`Model::declared`] with the result,
/// in place. Returns `Err` (and the caller sets nothing, so no half-filled
/// index is ever read) when a file's two walks disagree. An object the model
/// does not hold (a dependency object nothing demands) is skipped, as the
/// assembly never projects it.
pub fn declared_index_in_place<'a>(
    model: &Model,
    files: impl IntoIterator<Item = DeclaredFile<'a>>,
) -> Result<DeclaredIndex, String> {
    let mut by_anchor: HashMap<(String, u32, u32), Vec<usize>> = HashMap::new();
    for (i, o) in model.workspace.objects.iter().enumerate() {
        if let Some(a) = &o.source_anchor {
            by_anchor
                .entry((a.source_unit_id.to_string(), a.start_line, a.start_column))
                .or_default()
                .push(i);
        }
    }
    // Each file on its own (a parse and one walk per object), in parallel on
    // the big-stack pool the lowerer runs on.
    let files: Vec<DeclaredFile<'a>> = files.into_iter().collect();
    // Per file: every model object position it declares, and the rows.
    type FileOut = (Vec<usize>, Vec<(usize, Box<ModelDeclaredRefs>)>);
    let per_file: Vec<Result<FileOut, String>> = crate::big_stack::big_stack_pool().install(|| {
        use rayon::prelude::*;
        files
            .par_iter()
            .map(|f| {
                let found = al_syntax::declared_refs(f.text);
                let d = match_declared_refs(f.tree, found)
                    .map_err(|e| format!("{}: {e}", f.source_unit_id))?;
                let cols = Utf16Cols::new(f.text);
                let (mut seen, mut out) = (Vec::new(), Vec::new());
                for (oi, o) in f.tree.objects.iter().enumerate() {
                    let a = anchor_from_origin(&o.origin, &f.source_unit_id, &cols);
                    let key = (a.source_unit_id.to_string(), a.start_line, a.start_column);
                    // An object the model does not hold (a dependency object
                    // nothing demands) has no position: no row reads it.
                    let positions = by_anchor.get(&key).map_or(&[][..], |p| &p[..]);
                    seen.extend_from_slice(positions);
                    if positions.is_empty() {
                        continue;
                    }
                    if let Some(rows) = project_declared_refs(o, &d[oi], &f.source_unit_id, &cols) {
                        out.extend(positions.iter().map(|&i| (i, rows.clone())));
                    }
                }
                Ok((seen, out))
            })
            .collect()
    });
    let mut by_object: Vec<Option<Box<ModelDeclaredRefs>>> =
        vec![None; model.workspace.objects.len()];
    let mut seen = vec![false; model.workspace.objects.len()];
    let mut all_rows = Vec::new();
    for file in per_file {
        let (s, rows) = file?;
        for i in s {
            seen[i] = true;
        }
        all_rows.extend(rows);
    }
    // Every source object of the model was read: a model object whose file
    // the session does not hold (a refresh the published model is not from)
    // would otherwise read as "declares none".
    if let Some((_, o)) = model
        .workspace
        .objects
        .iter()
        .enumerate()
        .find(|(i, o)| o.source_anchor.is_some() && !seen[*i])
    {
        let unit = o
            .source_anchor
            .as_ref()
            .map(|a| a.source_unit_id.to_string())
            .unwrap_or_default();
        return Err(format!(
            "object {} ({unit}) has no source file among the session's: not the session's model",
            o.name
        ));
    }
    for (i, mut rows) in all_rows {
        let app_off = model
            .no_implicit_with_apps
            .contains(&model.workspace.objects[i].app_guid.to_ascii_lowercase());
        rows.no_implicit_with = app_off || rows.pragma_implicit_with_off == Some(true);
        rows.implicit_with_not_known = !app_off && rows.pragma_implicit_with_off.is_none();
        by_object[i] = Some(rows);
    }
    Ok(DeclaredIndex { by_object })
}

/// ENG-163: an object's declared references as model rows
/// ([`ModelObject::declared_refs`]); `None` when it declares none. Raw: the
/// resolver (`engine::l4::declared_refs`) reads them on the `--field` path only.
/// `no_implicit_with` is set later from the app (`mark_no_implicit_with`).
fn project_declared_refs(
    o: &al_syntax::ir::ObjectDecl,
    d: &al_syntax::ir::ObjectDeclaredRefs,
    source_unit_id: &str,
    cols: &Utf16Cols,
) -> Option<Box<ModelDeclaredRefs>> {
    use al_syntax::ir::{ObjectKind as K, RefTarget};
    // A page with no rows still carries its host as written: a link or a page
    // extension reads its host tables from here. The model's
    // `source_table_name` has lost the qualifier (`Vendor.Item` → `Item`) and
    // does not say a build has none (review sol r11, finding 1; Fable r11).
    let page_host = o.kind == K::Page
        && o.properties
            .iter()
            .any(|p| p.name == "sourcetable" && !p.value.is_empty());
    if d.refs.is_empty() && !d.host_table_absent && !page_host {
        return None;
    }
    // A table reference as written, quotes and any namespace kept: the
    // resolver splits the qualifier off (quote-aware) and checks it against
    // the table's namespace (review Fable r7, finding 1; sol r10, finding 2).
    let host_tables: Box<[Box<str>]> = match o.kind {
        K::Page | K::PageExtension => o
            .properties
            .iter()
            .filter(|p| p.name == "sourcetable" && !p.value.is_empty())
            .map(|p| p.value.trim().into())
            .collect(),
        K::Report | K::ReportExtension => d
            .request_page_tables
            .iter()
            .map(|t| t.trim().into())
            .collect(),
        _ => Box::default(),
    };
    // A variable's table: each global of that name (`Record X` → `Some(X)`, any other
    // type `None`), then each report dataitem of that name.
    let var_tables = |var: &str| -> Box<[Option<Box<str>>]> {
        let mut out: Vec<Option<Box<str>>> = o
            .globals
            .iter()
            .filter(|g| g.name.eq_fold_identifier(var))
            .map(|g| {
                let ty = g.ty.as_deref().unwrap_or("").trim();
                // `array[n] of Record "T"`: its element type (review r1, finding 3).
                let ty = match ty.split_once(']') {
                    Some((h, t))
                        if h.trim_start()
                            .get(..5)
                            .is_some_and(|a| a.eq_fold_identifier("array")) =>
                    {
                        match t.trim_start().split_once(char::is_whitespace) {
                            Some((of, elem)) if of.eq_fold_identifier("of") => elem.trim(),
                            _ => ty,
                        }
                    }
                    _ => ty,
                };
                let (head, rest) = ty.split_once(char::is_whitespace).unwrap_or((ty, ""));
                head.eq_fold_identifier("record").then(|| {
                    let rest = rest.trim();
                    // `Record "T" temporary`, any case.
                    match rest.rsplit_once(char::is_whitespace) {
                        Some((t, w)) if w.eq_fold_identifier("temporary") => t.trim(),
                        _ => rest,
                    }
                    .into()
                })
            })
            .collect();
        // A dataitem's table is unquoted by the lowerer when wholly quoted
        // (inner `""` kept), so it is spelled again here (review sol r9,
        // finding 2): digits are a number (alc 18.0.41 rejects a quoted number
        // as a dataitem's table, AL0806); a text with quotes and a qualifier
        // before them is raw (`Ns."T"`), kept whole; a text with quotes and no
        // qualifier was a wholly quoted name with a doubled quote (`T ""Q""`),
        // quoted again (sol r11's matrix check d4); a dotted text without quotes
        // may be a qualified name or a quoted name with a `.` whose quotes are
        // gone, so it is marked unread (`?`: no spelling reads it; ENG-222);
        // anything else was one name, quoted again.
        let spelled = |t: &str| -> Box<str> {
            let qualified =
                crate::program::resolve::receiver::strip_namespace(t).len() < t.trim().len();
            let digits = !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
            if digits || (t.contains('"') && qualified) {
                t.into()
            } else if t.contains('.') && !t.contains('"') {
                format!("?{t}").into()
            } else {
                format!("\"{t}\"").into()
            }
        };
        out.extend(
            o.dataitems
                .iter()
                .zip(&o.dataitem_tables_written)
                .filter(|((n, _), _)| n.eq_fold_identifier(var))
                .map(|(_, t)| Some(spelled(t))),
        );
        out.into()
    };
    let anchors = d
        .refs
        .iter()
        .map(|r| anchor_from_origin(&r.origin, source_unit_id, cols))
        .collect();
    let var_tables = d
        .refs
        .iter()
        .enumerate()
        .filter_map(|(i, r)| match &r.target {
            RefTarget::Variable { var, .. } => {
                let t = var_tables(var);
                (!t.is_empty()).then(|| (u32::try_from(i).unwrap_or(u32::MAX), t))
            }
            _ => None,
        })
        .collect();
    Some(Box::new(ModelDeclaredRefs {
        rows: std::sync::Arc::new(ModelDeclRows {
            refs: std::sync::Arc::clone(&d.refs),
            anchors,
            var_tables,
            host_tables,
            host_absent: d.host_table_absent,
        }),
        no_implicit_with: false,
        // ENG-595 (reviews r2, F1): a report's (XMLport's) bare rows sit in its request page
        // (the lowerer reads columns there only), where implicit `with` is on when the request
        // page's state OR the object's is on (alc 18.0.41, probe `partial2`). With no request
        // page the two states are one.
        pragma_implicit_with_off: match (o.implicit_with_off, o.request_page_implicit_with_off) {
            (Some(false), _) | (_, Some(false)) => Some(false),
            (Some(true), Some(true)) => Some(true),
            _ => None,
        },
        implicit_with_not_known: false,
    }))
}

/// The model-level passes every assembly entry (single-app, single-app edited,
/// cross-app and the session's cached cross-app) runs on its rows, in one place so
/// none can skip one: each object's `NoImplicitWith` (ENG-163), then the join of
/// an id's alternative declarations.
fn settle_object_rows(
    ws: &mut ModelEntities,
    node_of: &[Option<crate::program::node::RoutineNodeId>],
    ctx: &crate::program::resolve::full::ProgramContext,
) {
    mark_no_implicit_with(ws, ctx);
    join_alternative_declarations(ws, node_of, &ctx.graph().workspace_rows.declarations);
}

/// ENG-163: set each object's [`ModelDeclaredRefs::no_implicit_with`] from its
/// app's manifest (`app.json` `features`, a dependency's `<Features>`) joined
/// with its file's `#pragma implicitwith` state (Fable r15), and
/// [`ModelDeclaredRefs::implicit_with_not_known`] where the pragma state is
/// not known and the app does not turn implicit `with` off. Every assembly
/// sets them again on every object, so a row reused from the session's row
/// cache never keeps an older value.
fn mark_no_implicit_with(
    ws: &mut ModelEntities,
    ctx: &crate::program::resolve::full::ProgramContext,
) {
    let apps: std::collections::HashSet<String> = ctx
        .snapshot()
        .apps
        .iter()
        .filter(|u| u.compilation.no_implicit_with)
        .map(|u| u.id.guid.to_ascii_lowercase())
        .collect();
    for o in &mut ws.objects {
        if let Some(d) = o.declared_refs.as_deref_mut() {
            let app_off = apps.contains(&o.app_guid.to_ascii_lowercase());
            d.no_implicit_with = app_off || d.pragma_implicit_with_off == Some(true);
            d.implicit_with_not_known = !app_off && d.pragma_implicit_with_off.is_none();
        }
    }
}

/// PAnchor from an owned-IR `Origin` — byte-identical to the legacy node anchor on the
/// node the origin came from (same row + utf16 column basis + raw `kind_text`).
fn anchor_from_origin(
    origin: &al_syntax::ir::Origin,
    source_unit_id: &str,
    cols: &Utf16Cols,
) -> crate::program::body::features::PAnchor {
    crate::program::body::features::PAnchor {
        source_unit_id: crate::program::body::features::anchor_unit(source_unit_id),
        start_line: origin.start.row,
        start_column: cols.col(origin.start.row as usize, origin.start.column as usize),
        end_line: origin.end.row,
        end_column: cols.col(origin.end.row as usize, origin.end.column as usize),
        syntax_kind: crate::program::body::features::shared_vocab(origin.kind_text()),
    }
}

// `unescape_al_identifier` (a quoted AL identifier escapes an inner double-quote by
// doubling it, so the logical name collapses each `""` back to one `"` — the
// profiler's display form, RE-4) moved to `l2::scope`: the enclosing-member name it
// normalizes is now ALSO the routine id's member discriminator, so exactly one
// definition may exist. `l2::ir_walk::ir_enclosing_member` is the only caller.

// ---------------------------------------------------------------------------
// Per-file assembly.
// ---------------------------------------------------------------------------

/// What the model assembly builds beyond the rows every model has: the facts
/// that need a routine's full IR, which only exists at assembly (the
/// `declared-needs` skill, level 1). A view sets it from the union of its
/// demands' `ViewNeeds` (`ViewNeeds::assembly`); every other caller names it.
/// No `Default`: every assembly states its choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AssemblyNeeds {
    /// Build each routine's rules (`ModelRoutine::rules`, intent-evidence spec
    /// §4.2). `false` leaves every row's `rules` `None` (not built).
    pub rules: bool,
    /// Build each routine's evidence-card text (`ModelRoutine::card_text`,
    /// spec §4.4): `alsem explain` alone reads it. `false` leaves every row's
    /// `card_text` `None` (not built).
    pub card_text: bool,
    /// Build each routine's guard arms (`ModelRoutine::site_guards`, the
    /// enclosing conditions of its sites; agent-tasks design §9.4): `alsem
    /// prove` with a filter alone reads them. `false` leaves every row's
    /// `site_guards` `None` (not built).
    pub site_guards: bool,
    /// Build the per-table event inventory (`ProgramEvents::tables`, ENG-167:
    /// table-event subscribers, table triggers, global-trigger setups from the
    /// whole program graph): `alsem events table` and the global-trigger
    /// consumers read it. `false` leaves it `None` (not built; reading it
    /// panics).
    pub table_events: bool,
    /// ENG-163: build each object's declared field references
    /// (`ModelObject::declared_refs`) by a pass over its file's syntax tree
    /// (`al_syntax::declared_refs`): `query touches --field`, `explain --field`
    /// and the field census read them. `false` builds none, and reading them
    /// panics ([`Model::declared_refs_built`]); the lowerer never collects
    /// them (ENG-163 speed: ~1.6 s of CPU per lowering of CDO).
    pub declared_refs: bool,
}

impl AssemblyNeeds {
    /// Whether rows built with `self` hold every fact `other` asks for.
    #[must_use]
    pub fn covers(self, other: AssemblyNeeds) -> bool {
        (self.rules || !other.rules)
            && (self.card_text || !other.card_text)
            && (self.site_guards || !other.site_guards)
            && (self.table_events || !other.table_events)
            && (self.declared_refs || !other.declared_refs)
    }

    /// Both needs.
    #[must_use]
    pub fn union(self, other: AssemblyNeeds) -> AssemblyNeeds {
        AssemblyNeeds {
            rules: self.rules || other.rules,
            card_text: self.card_text || other.card_text,
            site_guards: self.site_guards || other.site_guards,
            table_events: self.table_events || other.table_events,
            declared_refs: self.declared_refs || other.declared_refs,
        }
    }

    /// Nothing beyond the base rows: what every command but `explain` (and an
    /// `analyze` running a detector that requires `substrate::RULES`) builds.
    pub const BASE: AssemblyNeeds = AssemblyNeeds {
        rules: false,
        card_text: false,
        site_guards: false,
        table_events: false,
        declared_refs: false,
    };
    /// The base rows and the rules.
    pub const RULES: AssemblyNeeds = AssemblyNeeds {
        rules: true,
        ..AssemblyNeeds::BASE
    };
    /// What `alsem explain` reads: the rules and the card text.
    pub const EXPLAIN: AssemblyNeeds = AssemblyNeeds {
        rules: true,
        card_text: true,
        ..AssemblyNeeds::BASE
    };
}

/// The declarations of one file to project, by position: each object's index in
/// `AlFile::objects` with the indices of its routines, document order.
pub type FilePopulation = Vec<(usize, Vec<usize>)>;

/// Every declaration in `ir_file` — the population of the disk-backed paths.
pub fn whole_file_population(ir_file: &al_syntax::ir::AlFile) -> FilePopulation {
    ir_file
        .objects
        .iter()
        .enumerate()
        .map(|(oi, o)| (oi, (0..o.routines.len()).collect()))
        .collect()
}

/// The population of each file according to the program graph's physical rows
/// (engine-switch S2b.4): the model projects what the program engine extracted, so
/// one walk decides what exists. Keyed by virtual path.
pub fn rows_population(
    rows: &crate::program::physical::PhysicalIndex,
) -> HashMap<&str, FilePopulation> {
    let mut by_file: HashMap<&str, FilePopulation> = HashMap::new();
    for o in &rows.objects {
        by_file
            .entry(o.file.as_str())
            .or_default()
            .push((o.object_ix as usize, Vec::new()));
    }
    for r in &rows.routines {
        let pop = by_file
            .get_mut(r.file.as_str())
            .expect("a routine row's object has an object row");
        let entry = pop
            .iter_mut()
            .find(|(oi, _)| *oi == r.object_ix as usize)
            .expect("a routine row's object has an object row");
        entry.1.push(r.routine_ix as usize);
    }
    by_file
}

/// The first argument of the `ModifyAll(..)` call whose expression index is
/// `expr` (`SiteExprs::record_ops`), as written: the field it writes
/// (`ModelRecordOperation::modify_all_field`). Also a `TransferFields(..)`'s
/// (or a `Copy(..)`'s) first argument, the record it copies from
/// (`ModelRecordOperation::transfer_fields_source`).
fn modify_all_field(
    ir_file: &al_syntax::ir::AlFile,
    source: &str,
    expr: Option<u32>,
) -> Option<String> {
    let e = ir_file.ir.iter_exprs().nth(usize::try_from(expr?).ok()?)?;
    let al_syntax::ir::ExprKind::Call { args, .. } = &e.kind else {
        return None;
    };
    let first = ir_file.ir.expr(*args.first()?);
    source.get(first.origin.byte()).map(str::to_string)
}

/// Project one ALREADY-PARSED file into `workspace` — [`project_file`] without the
/// parse. Engine-switch S2a: the analyze path hands in the program engine's parse
/// of the same text (`al_syntax::parse` over the same `read_al_source` bytes), so
/// each workspace file is parsed once. S2b.4: `population` names the declarations
/// to project; the analyze path takes it from the program graph's physical rows.
/// #160 §4.2: each row stores `file` and its sites' expression indices. Returns
/// the `(object, routine)` position of each row pushed, in push order, so the
/// caller can name each row's program node (§4.6).
#[allow(clippy::too_many_arguments)]
fn project_ir(
    ir_file: &al_syntax::ir::AlFile,
    population: &FilePopulation,
    source: &str,
    app_guid: &str,
    source_unit_id: &str,
    cols: &Utf16Cols,
    parenless_calls: &crate::program::resolve::full::FileBindings,
    file: Option<crate::program::site_key::FileIx>,
    needs: AssemblyNeeds,
    workspace: &mut ModelEntities,
) -> Vec<(usize, usize)> {
    // The `(object, routine)` position in `ir_file` of each row pushed, in order.
    let mut positions = Vec::new();
    // Engine limits B2 (per-arm ids): where the next declaration of each id
    // starts numbering its sites and rules. The first declaration starts at 0
    // (the ids of a routine declared once); a later `#if` arm continues where
    // the earlier ones stopped, so no two arms share a site id and each fact
    // cites its own arm's line (`ir_walk::SiteIdBase`). Per file: the file is
    // the unit the session's row cache reuses (`row_cache`), so a row's ids
    // never depend on another file. Declarations of one id in two FILES are
    // numbered apart by the model-level join
    // ([`join_alternative_declarations`]), which also reads every row of an
    // id as one alternative of the others.
    let mut next_base_by_id: HashMap<String, (crate::program::body::ir_walk::SiteIdBase, u32)> =
        HashMap::new();
    // ENG-163: the declared references, by their own pass over this file's
    // text, only when a consumer declared them (the lowerer no longer
    // collects them: ENG-163 speed).
    let declared = needs
        .declared_refs
        .then(|| declared_refs_by_object(ir_file, source, source_unit_id));
    for (oi, routine_ixs) in population {
        let oi = *oi;
        let o = &ir_file.objects[oi];
        let Some(object_type) = crate::program::body::ir_walk::ir_object_type(&o.kind) else {
            continue;
        };
        // Object metadata driven entirely by the owned IR (the loop iterates IR objects
        // — no tree-sitter CST walk).
        // `object_number` is the number FIELD (`0` when absent); every id takes the
        // object KEY, which is unique for a numberless object too (#83).
        let object_number = o.id.unwrap_or(0);
        let object_key = crate::program::body::ir_walk::ir_object_key(o);
        // The logical name (#240); `ModelTable.name` takes it too (`index_table_ir`).
        let name = crate::program::body::ir_walk::ir_object_name(o);
        let object_id = encode_object_id(app_guid, object_type, &object_key);
        let object_copy = (ir_file.objects[..oi].iter())
            .filter(|p| {
                p.origin == o.origin
                    && p.kind == o.kind
                    && crate::program::body::ir_walk::ir_object_key(p) == object_key
            })
            .count() as u32;

        // Read an object-level property value from the IR (lowercased name match).
        let ir_prop = |name_lc: &str| -> Option<String> {
            o.properties
                .iter()
                .find(|p| p.name == name_lc)
                .map(|p| p.value.clone())
        };

        // Object metadata (object-indexer.ts parity).
        // Engine-switch S5.4: the same derivation as the resolver's `ObjectNode`
        // (`node_extract`): a `SourceTable` that differs between `#if`
        // branches is `None`, never the first branch's value, and every
        // extension kind keeps its `extends` target (Report/Enum extensions
        // lost theirs; the object-fact census found them on CDO, DO and
        // ws-report-dataitem).
        let source_table_name = if object_type == "Page" || object_type == "PageExtension" {
            crate::program::node_extract::singular_object_ref_text(o, "sourcetable")
                .map(|s| crate::program::body::scope::unescape_al_identifier(&s))
        } else {
            None
        };
        // Both references are stored by their LOGICAL name, like the object names
        // they are looked up against (#240): the IR text keeps a `""`.
        let extends_target_name = o
            .extends_target
            .as_deref()
            .map(crate::program::body::scope::unescape_al_identifier);
        let implements_interfaces =
            if object_type == "Codeunit" || object_type == "Enum" || object_type == "Interface" {
                Some(o.implements.clone())
            } else {
                None
            };
        // Object `Subtype` — Codeunit only (object-indexer.ts parity / L2
        // `extract_object_metadata`). d46 reads this to classify Install/Upgrade
        // lifecycle codeunits.
        let object_subtype = if object_type == "Codeunit" {
            ir_prop("subtype")
        } else {
            None
        };
        // Object `PageType` — Page / PageExtension only (object-indexer.ts
        // `pageType` parity). R4-F `root_classification` reads this to classify
        // `api-page` roots (PageType == "API", case-insensitive), and a query's
        // `QueryType` for `api-query` (ENG-348).
        let page_type =
            crate::program::body::ir_walk::ir_page_type(o, object_type).map(str::to_string);
        // Object `InherentCommitBehavior` — Codeunit / Table / TableExtension only
        // (object-indexer.ts parity): the L2 reading, one rule for both
        // (`ir_object_metadata`: the member after "::", lower-cased; with one
        // value per `#if` arm, the strictest, engine limits B2).
        let inherent_commit_behavior =
            crate::program::body::ir_walk::ir_object_metadata(o, object_type).3;
        // Engine limits B2: some build may lack the value read above.
        let inherent_commit_behavior_conditional = inherent_commit_behavior.is_some()
            && o.properties
                .iter()
                .any(|p| p.name == "inherentcommitbehavior" && p.conditional);
        // Object `SourceTableTemporary` — Page / PageExtension only (Task 5 / G4).
        // Structural boolean property: `SourceTableTemporary = true;` means the
        // page's implicit `Rec` and `xRec` are always temporary. EXACT case-insensitive
        // match against "true" — anything else present → Some(false); absent → None.
        // Engine limits B2: a value only some `#if` arms write is not known
        // (`None`): `Some(true)` makes the page's `Rec` temporary, which drops
        // its database writes in a build that has no such arm.
        let source_table_temporary = if (object_type == "Page" || object_type == "PageExtension")
            && !o
                .properties
                .iter()
                .any(|p| p.name == "sourcetabletemporary" && p.conditional)
        {
            ir_prop("sourcetabletemporary").map(|v| v.trim().fold_identifier() == "true")
        } else {
            None
        };
        // Object `SingleInstance` (Codeunit only) + Page write-surface booleans
        // (`Editable`/`InsertAllowed`/`ModifyAllowed`/`DeleteAllowed`, Page only) —
        // substrate for d57/d64. Same exact-"true" boolean convention as
        // `source_table_temporary` above.
        let bool_prop = |name: &str| ir_prop(name).map(|v| v.trim().fold_identifier() == "true");
        let single_instance = if object_type == "Codeunit" {
            bool_prop("singleinstance")
        } else {
            None
        };
        // Engine limits B2: a page property only some builds write is not known
        // (`None`, as `source_table_temporary` above): `Some(false)` tells d39
        // the page cannot modify, while a build without it has the default `true`.
        let definite_bool_prop = |name: &str| {
            if o.properties.iter().any(|p| p.name == name && p.conditional) {
                None
            } else {
                bool_prop(name)
            }
        };
        let (editable, insert_allowed, modify_allowed, delete_allowed) = if object_type == "Page" {
            (
                definite_bool_prop("editable"),
                definite_bool_prop("insertallowed"),
                definite_bool_prop("modifyallowed"),
                definite_bool_prop("deleteallowed"),
            )
        } else {
            (None, None, None, None)
        };
        // Page controls (`part`/`systempart`/`usercontrol`) — used to resolve
        // `CurrPage.<control>…` member calls (Task 6+).
        let page_controls = if object_type == "Page" || object_type == "PageExtension" {
            o.page_controls
                .iter()
                .filter(|pc| pc.kind != "visibleoverride")
                .map(|pc| ModelPageControl {
                    name: pc.name.clone(),
                    kind: match pc.kind.as_str() {
                        "systempart" => PageControlKind::SystemPart,
                        "usercontrol" => PageControlKind::UserControl,
                        _ => PageControlKind::Part,
                    },
                    target: pc.target.clone(),
                })
                .collect()
        } else {
            Vec::new()
        };
        // The object DECLARATION's own anchor (native assembly only) — mirrors the
        // routine `source_anchor` construction above, on the object decl's own
        // `Origin` rather than a routine's. Lets d64 anchor object-level findings on
        // the object header instead of borrowing a routine anchor.
        let source_anchor = Some(anchor_from_origin(&o.origin, source_unit_id, cols));

        // #71: Interface / ControlAddIn procedure declarations, carried on the object
        // row (the routine loop below still skips these kinds). Since #83 the object id
        // is unique per object (`<guid>/<Kind>/@<name>`), so the id is the plain
        // `{stableObjectId}#{signature hash}` with no member: the same shape a
        // dependency's ABI gives the same interface's method.
        let declaration_only_routines: Vec<ModelDeclarationOnlyRoutine> =
            if object_type == "Interface" || object_type == "ControlAddIn" {
                let stable_object_id = to_stable_object_id(&object_id);
                // Like the routine loop: only the routines `population` names.
                routine_ixs
                    .iter()
                    .map(|&ri| &o.routines[ri])
                    // `procedure ();` recovers with a zero-width MISSING name; skip it
                    // like the routine loop does.
                    .filter(|r| !r.name.is_empty())
                    .map(|r| {
                        let syms = crate::program::body::ir_walk::ir_parameter_symbols(r);
                        let hash = signature_hash(&r.name, &syms, r.return_type.as_deref());
                        ModelDeclarationOnlyRoutine {
                            name: r.name.clone(),
                            stable_routine_id: to_stable_routine_id_from_parts(
                                &stable_object_id,
                                &hash,
                                None,
                                false,
                            ),
                            source_anchor: anchor_from_origin(&r.origin, source_unit_id, cols),
                            declaration_start_line: declaration_start_line(r),
                        }
                    })
                    .collect()
            } else {
                Vec::new()
            };

        workspace.objects.push(ModelObject {
            id: object_id.clone(),
            app_guid: app_guid.to_string(),
            object_type: object_type.to_string(),
            object_number,
            object_key: object_key.clone(),
            name: name.clone(),
            source_table_name: source_table_name.clone(),
            extends_target_name,
            namespace: ObjectNamespace {
                // ENG-1201: a header that names its base's namespace in some builds only says neither
                // that one nor, without it, the file's own first.
                own: (o.namespace.clone()).filter(|_| !o.extends_namespace_in_some_builds),
                extends: (o.extends_namespace.clone())
                    .filter(|_| !o.extends_namespace_in_some_builds),
                usings: o.using_namespaces.clone(),
                usings_in_arms: o.using_namespaces_in_arms.clone(),
            },
            implements_interfaces,
            interface_bases: o.interface_extends.clone(),
            interface_members: if object_type == "Interface" {
                o.routines
                    .iter()
                    .filter(|r| !r.name.is_empty())
                    .map(|r| r.name.clone())
                    .collect()
            } else {
                Vec::new()
            },
            object_subtype,
            page_type,
            inherent_commit_behavior,
            inherent_commit_behavior_conditional,
            source_table_temporary,
            real_record_tables: real_record_tables(o, source_table_temporary == Some(true)),
            page_controls,
            single_instance,
            editable,
            insert_allowed,
            modify_allowed,
            delete_allowed,
            source_anchor,
            declaration_only_routines,
            // Intent-evidence step 5: the `RunObject` actions, behind the card
            // text need (only `explain` reads them).
            run_actions: needs.card_text.then(|| {
                o.actions
                    .iter()
                    .filter(|a| !a.run_object.is_empty())
                    .map(|a| card_action(a, source_unit_id, cols))
                    .collect()
            }),
            enum_impls: crate::program::node_extract::enum_value_impls(o),
            enum_values: o
                .enum_values
                .iter()
                .map(|v| ModelEnumValue {
                    name: v.name.clone(),
                    ordinal: v.ordinal,
                    caption: one_known(&v.caption),
                })
                .collect(),
            declared_refs: declared
                .as_ref()
                .and_then(|d| project_declared_refs(o, &d[oi], source_unit_id, cols)),
        });

        if object_type == "Table" || object_type == "TableExtension" {
            // G-5: a TableExtension's indexed table is a STUB whose id reuses the
            // EXTENSION's own object number — it must never win an id collision
            // against a real table sharing that number (see `is_extension_stub`).
            workspace.tables.push(index_table_ir(
                o,
                ir_file,
                source,
                &object_id,
                app_guid,
                object_number,
                &name,
                object_type == "TableExtension",
            ));
        }

        // Object-global RECORD vars (scope=global) — promoted (below) into each
        // routine's `record_variables`, honoring AL shadowing (a routine's own var wins).
        let object_global_record_vars =
            crate::program::body::ir_walk::ir_object_global_record_vars(o, &object_id);
        // ENG-99: the model rows of those globals, built once for this declaration and shared
        // (`Arc::clone`) by every routine that does not shadow them, each with its folded name.
        // The id is the object-level one `ir_object_global_record_vars` gives
        // (`{object_id}/grv/{name}`): a global is one variable, not one per routine.
        let object_global_rows: Vec<(String, std::sync::Arc<ModelRecordVariable>)> =
            object_global_record_vars
                .iter()
                .map(|g| {
                    let row = ModelRecordVariable {
                        id: g.id.clone(),
                        name: g.name.clone(),
                        table_name: g
                            .table_name
                            .as_deref()
                            .map(crate::program::body::features::shared_table_text),
                        table_id: None,
                        is_parameter: g.is_parameter,
                        parameter_index: g.parameter_index,
                        temp_state: g.temp_state.clone(),
                        scope: g.scope.as_deref().map(VarScope::from),
                        is_receiver: false,
                        is_implicit_rec: false,
                    };
                    (g.name.fold_identifier(), std::sync::Arc::new(row))
                })
                .collect();

        // Interface / ControlAddIn: keep these signature-only methods out of `ModelRoutine`
        // so body detectors never see them; digest reads them from
        // `ModelObject.declaration_only_routines` (#71; see the "stale
        // Interface/ControlAddIn skip" discovery).
        if object_type == "Interface" || object_type == "ControlAddIn" {
            continue;
        }

        // L-3: the object's GLOBAL scalar variables, built ONCE and shared (by `Arc`)
        // with every routine of the object instead of copied into each one's
        // `variables`. Identical to the tail `ir_variables` appends per routine —
        // same source, same first-wins dedup, same lowercasing — minus the anchor,
        // which `ModelVariable` does not carry. See [`RoutineVariables`].
        let object_globals: Arc<[ModelVariable]> = Arc::from(
            crate::program::body::ir_walk::ir_object_globals(ir_file, oi, cols, source_unit_id)
                .into_iter()
                .map(|g| ModelVariable {
                    name: g.name,
                    declared_type: g.declared_type,
                    is_parameter: g.is_parameter,
                    parameter_index: g.parameter_index,
                    initializer: g.initializer,
                    scope: Some(g.scope),
                    fixed_local: g.fixed_local,
                })
                .collect::<Vec<_>>(),
        );
        // ENG-493: an extension's base `protected var`s, from the resolver's own read of them
        // (`FileBindings::inherited_protected`), in the globals' shape.
        let inherited: Arc<[ModelVariable]> = parenless_calls
            .inherited_protected
            .get(&oi)
            .map(|vars| {
                vars.iter()
                    .map(|(name, ty)| ModelVariable {
                        name: name.to_string(),
                        declared_type: crate::program::body::ir_walk::type_in_every_build(
                            ty,
                            vars.iter().filter(|(n, _)| n == name).map(|(_, t)| &**t),
                        ),
                        is_parameter: false,
                        parameter_index: None,
                        initializer: None,
                        scope: Some("global".to_string()),
                        fixed_local: None,
                    })
                    .collect()
            })
            .unwrap_or_default();

        for (rix, ir_routine) in routine_ixs.iter().map(|&ri| (ri, &o.routines[ri])) {
            let rname = ir_routine.name.clone();
            if rname.is_empty() {
                continue;
            }

            // E1: the enclosing member of a member trigger — the unescaped logical
            // identifier of the field / control / action / dataitem wrapper, `None`
            // for procedures and object-level triggers. Computed ONCE here because
            // it is both the routine id's discriminator (below) and the
            // `ModelRoutine.enclosing_member` field (further down): the two MUST be the
            // same string, and `ir_enclosing_member` is the single place that
            // unescapes it.
            let enclosing_member = crate::program::body::ir_walk::ir_enclosing_member(ir_routine);

            let (routine_id, mut features, site_exprs, implicit_field_accesses) = {
                let kind_for_id = crate::program::body::ir_walk::ir_routine_kind(ir_routine);
                let params_for_id = crate::program::body::ir_walk::ir_parameter_symbols(ir_routine);
                let rid = crate::program::body::scope::compute_routine_id(
                    app_guid,
                    object_type,
                    &object_key,
                    kind_for_id,
                    &rname,
                    enclosing_member.as_deref(),
                    ir_routine.is_request_page_trigger(),
                    &params_for_id,
                    ir_routine.return_type.as_deref(),
                );
                let base = next_base_by_id
                    .get(&rid)
                    .map_or_else(Default::default, |&(b, _)| b);
                let (feats, site_exprs, implicit, next) =
                    crate::program::body::ir_walk::project_routine_features_ir_with(
                        ir_file,
                        oi,
                        ir_routine,
                        &rid,
                        source,
                        source_unit_id,
                        source_table_name.as_deref(),
                        parenless_calls,
                        base,
                    );
                next_base_by_id.entry(rid.clone()).or_default().0 = next;
                (rid, feats, site_exprs, implicit)
            };

            // R1b control-context lattice (the SAME pass `aldump --l2` applies):
            // populate `controlContext` on each callsite/operation site, including the
            // error-call source-range post-pass. Required by the R3a-3 L4 capability
            // extraction's UNREACHABLE EXCLUSION (sites with controlContext ===
            // "unreachable" emit no facts — mirrors al-sem `extractCapabilities`).
            // R3a-2's projection never reads control_context, so this is additive.
            {
                let cc_params = crate::program::body::ir_walk::ir_parameter_symbols(ir_routine);
                let attrs_json =
                    crate::program::body::ir_walk::ir_attributes(ir_routine, ir_file, source).1;
                let attr_names_lc: Vec<String> = attrs_json
                    .iter()
                    .filter_map(|a| a.get("name").and_then(|n| n.as_str()))
                    .map(|n| n.fold_identifier())
                    .collect();
                crate::program::body::control_context::apply_control_contexts(
                    &mut features,
                    &attr_names_lc,
                    &cc_params,
                );
            }

            // The routine's OWN record vars (params + locals), built first so they
            // take precedence over any same-named promoted global.
            // ENG-246: the implicit row is the one `ir_record_variables` seeded (`is_implicit`), named `Rec` or, where
            // a param, local or global `Rec` shadows it, a reserved name (`ir_walk::implicit_rec_name`).
            // ENG-848: a declaration the lowerer did not read may be another `Rec` in a page's routine (a codeunit's
            // `OnRun` can't declare one: AL0121). `resolve_routine_record_types` undoes it on a stored page.
            let rec_may_be_hidden = (object_type == "Page" || object_type == "PageExtension")
                && !crate::program::body::ir_walk::lists_own_declarations(&ir_file.ir, ir_routine);
            let mut record_variables: Vec<std::sync::Arc<ModelRecordVariable>> = features
                .record_variables
                .iter()
                .map(|rv| ModelRecordVariable {
                    id: rv.id.clone(),
                    name: rv.name.clone(),
                    table_name: rv
                        .table_name
                        .as_deref()
                        .map(crate::program::body::features::shared_table_text),
                    table_id: None,
                    is_parameter: rv.is_parameter,
                    parameter_index: rv.parameter_index,
                    temp_state: if rv.is_implicit && rec_may_be_hidden {
                        UNKNOWN_TEMP.clone()
                    } else {
                        rv.temp_state.clone()
                    },
                    scope: rv.scope.as_deref().map(VarScope::from),
                    is_receiver: rv.is_receiver,
                    is_implicit_rec: rv.is_implicit,
                })
                .map(std::sync::Arc::new)
                .collect();
            // Task 3 (temp-state) PROMOTION + SHADOWING: append object-global record
            // vars (ENG-99: the declaration's one shared row, object-level id
            // `{object_id}/grv/{name}`), but ONLY those whose (lowercased)
            // name is NOT already declared by the routine's own params/locals — the
            // routine's own var shadows the global (innermost wins). Skipping
            // shadowed globals keeps `record_variables` NAME-UNIQUE, which preserves
            // the documented pass-1 `var_index_by_name` last-wins invariant in
            // `record_types.rs` (a name-duplicated list would otherwise let the
            // global clobber the local in pass 1 — the WRONG result). Each promoted
            // global keeps `scope: Some("global")`, its `table_name`, and its
            // `temp_state` (the Known(true/false) the L2 walk could not derive).
            //
            // Perf: most objects have NO global record vars (the dominant case), so
            // skip the whole block — including the per-routine `own_names` build —
            // entirely when there is nothing to promote.
            if !object_global_rows.is_empty() {
                let own_names: std::collections::HashSet<String> = record_variables
                    .iter()
                    .map(|rv| rv.name.fold_identifier())
                    .collect();
                for (lc, row) in &object_global_rows {
                    if own_names.contains(lc) {
                        continue; // shadowed by the routine's own param/local
                    }
                    // ENG-99: the declaration's one row, shared (was a per-routine copy
                    // re-keyed `{routine_id}/rv/{name}`).
                    let mut row = std::sync::Arc::clone(row);
                    // ENG-800: a declaration the lowerer did not read may be a stored one.
                    if crate::program::body::features::known_temp_suppresses(
                        row.temp_state_known_value(),
                    ) && !crate::program::body::ir_walk::lists_every_variable(
                        &ir_file.ir,
                        ir_routine,
                    ) {
                        std::sync::Arc::make_mut(&mut row).temp_state = UNKNOWN_TEMP.clone();
                    }
                    record_variables.push(row);
                }
            }
            // G-2 Part 2: the routine's entry guard
            // `if not <X>.IsTemporary[()] then Error(...)` or `then exit` (first
            // executable statement, <X> a record var/param or implicit Rec/xRec) proves
            // <X> temporary for the rest of the body; `record_types.rs` consumes this.
            // Computed AFTER global promotion so a guarded object-global
            // receiver also qualifies.
            let entry_temp_guard_receiver =
                crate::program::body::ir_walk::ir_entry_temp_guard_receiver(
                    ir_file,
                    source,
                    oi,
                    ir_routine,
                    parenless_calls,
                )
                .filter(|receiver| {
                    receiver == "rec"
                        || receiver == "xrec"
                        || record_variables
                            .iter()
                            .any(|rv| rv.name.eq_fold_identifier(receiver))
                });
            let record_operations: Vec<ModelRecordOperation> = features
                .record_operations
                .iter()
                .enumerate()
                .map(|(i, op)| ModelRecordOperation {
                    modify_all_field: (op.op == "ModifyAll")
                        .then(|| {
                            modify_all_field(ir_file, source, site_exprs.record_ops.get(i).copied())
                        })
                        .flatten(),
                    transfer_fields_source: (op.op == "TransferFields" || op.op == "Copy")
                        .then(|| {
                            modify_all_field(ir_file, source, site_exprs.record_ops.get(i).copied())
                        })
                        .flatten(),
                    id: op.id.clone(),
                    op: op.op.clone(),
                    record_variable_name: op.record_variable_name.clone(),
                    record_variable_id: op.record_variable_id.clone(),
                    table_id: None,
                    temp_state: OpTemp::new(Some(op.temp_state.clone())),
                    field_arguments: op.field_arguments.clone(),
                    source_anchor: op.source_anchor.clone(),
                    loop_stack: op.loop_stack.clone(),
                    field_argument_infos: op.field_argument_infos.clone(),
                    in_until_condition: op.in_until_condition,
                    in_statement_position: op.in_statement_position,
                    run_trigger: op.run_trigger,
                    receiver_is_record_ref: op.receiver_is_record_ref,
                    flow_field_reads: Vec::new(),
                    dataset_reason: None,
                    delete_events_subscribed: false,
                    declared_temporary: (op.op == "Truncate" && !op.receiver_is_record_ref)
                        .then(|| {
                            truncate_declared_temporary(
                                &ir_file.ir,
                                ir_routine,
                                &o.globals,
                                &record_variables,
                                op.record_variable_id.as_deref(),
                                &op.record_variable_name,
                            )
                        })
                        .flatten(),
                })
                .collect();
            let field_accesses = std::mem::take(&mut features.field_accesses);
            // L-3: keep only the routine's OWN variables (the `scope != "global"`
            // prefix — params then locals); the globals tail is the object's shared
            // table, re-derived per routine by `RoutineVariables::iter`.
            let own_variables: Vec<ModelVariable> = features
                .variables
                .iter()
                .filter(|v| v.scope != "global")
                .map(|v| ModelVariable {
                    name: v.name.clone(),
                    declared_type: v.declared_type.clone(),
                    is_parameter: v.is_parameter,
                    parameter_index: v.parameter_index,
                    initializer: v.initializer.clone(),
                    scope: Some(v.scope.clone()),
                    fixed_local: v.fixed_local.clone(),
                })
                .collect();
            // ENG-246 (Fable r2 N1): a `TableNo` codeunit's `OnRun` does not see a global `Rec`
            // (`ir_walk::routine_globals`), as `ir_variables` builds its list.
            let routine_globals = if crate::program::body::ir_walk::tableno_rec(o, ir_routine)
                && object_globals.iter().any(|g| g.name == "rec")
            {
                Arc::from(
                    object_globals
                        .iter()
                        .filter(|g| g.name != "rec")
                        .cloned()
                        .collect::<Vec<_>>(),
                )
            } else {
                Arc::clone(&object_globals)
            };
            // ENG-493 (Fable r1 P3-1): a named return value shadows a base protected var of its
            // name. The model's scope has no named returns yet (ENG-529), so that var is left
            // out: its label stays unresolved, as before ENG-493, never the base var's value.
            // A signature that varies by `#if` (sol r2) may name another return or parameter
            // in the build that runs: no inherited var at all.
            let signature_complete = ir_routine
                .body
                .is_some_and(|b| ir_file.ir.signature_complete(b));
            let routine_inherited = match ir_routine.return_name().map(|n| n.fold_identifier()) {
                _ if !signature_complete => Arc::default(),
                Some(ret) if inherited.iter().any(|v| v.name == ret) => Arc::from(
                    inherited
                        .iter()
                        .filter(|v| v.name != ret)
                        .cloned()
                        .collect::<Vec<_>>(),
                ),
                _ => Arc::clone(&inherited),
            };
            let variables = RoutineVariables::new(own_variables, routine_globals)
                .with_inherited(routine_inherited)
                .with_label_names(crate::program::body::ir_walk::label_names(
                    &ir_file.ir,
                    o,
                    ir_routine,
                ));
            // The round trip that makes this a representation change and nothing more:
            // the shared form must re-yield the L2 list element-for-element, in order.
            // (`initializer` is excluded only because it is `None` for every global and
            // moved verbatim for every own var.)
            debug_assert!(
                variables
                    .iter()
                    .map(|v| (
                        v.name.as_str(),
                        v.declared_type.as_str(),
                        v.is_parameter,
                        v.parameter_index,
                        v.scope.as_deref()
                    ))
                    .eq(features.variables.iter().map(|v| (
                        v.name.as_str(),
                        v.declared_type.as_str(),
                        v.is_parameter,
                        v.parameter_index,
                        Some(v.scope.as_str())
                    ))),
                "RoutineVariables must reproduce the flat L2 variable list exactly \
                 (routine {routine_id})"
            );

            // The routine's own parameters + return type for the call resolver, from
            // the matched IR routine (legacy extractors as a fallback). Reuses the SAME
            // ParameterSymbol shape the routine-id/signature-hash path uses so
            // arity/var-ness/type-text cannot drift.
            let param_syms = crate::program::body::ir_walk::ir_parameter_symbols(ir_routine);
            let parameters = model_parameters(&param_syms, signature_complete);
            let return_type = ir_routine.return_type.as_deref().map(str::to_string);
            let mut call_sites = std::mem::take(&mut features.call_sites);
            // RV-8 (Task 8): scope-honest `sourceKind`. The L2 binding builder
            // labels ANY non-parameter record-var arg `"local"` because scope is
            // not yet known at L2 (object globals are only PROMOTED into
            // `record_variables` here at L3). Now that promotion has run and the
            // record vars carry their `scope`, relabel a binding whose source
            // matches a PROMOTED GLOBAL (`scope == Some("global")`) from
            // `"local"` to `"global"`. Diagnostic-only: it removes the mislabel
            // without changing which args are persistable (a global is a real
            // caller var, persistable exactly like a local). Only "local"
            // bindings are eligible — "parameter" / "implicit-rec" / "expression"
            // are left untouched.
            //
            // G-8 BACKFILL (residual temp gap): the L2 builder only matched the
            // routine's OWN params/locals, so an arg naming an OBJECT-GLOBAL
            // record var came out `sourceKind == "unknown"` with NO
            // `source_temp_state` — both the L4 PD substitution
            // (`substitute_pd_temp_state`) and the L5 per-path resolver
            // (`resolve_temp_along_path`) collapse a missing source to
            // `Unknown`, so a codeunit-global `temporary` record FORWARDED
            // by-var into a helper stayed "temp state uncertain" (the CDO
            // eDocuments-Dispatcher shape). Now that promotion has run, rebind
            // such an "unknown" binding to the promoted global: the arg text
            // must be a BARE identifier (the same identifier-only discipline
            // the L2 builder applies — anything quoted/dotted/called stays
            // untouched), must match a promoted-global record var, and the
            // name's INNERMOST declaration must BE the global (a same-named
            // scalar param/local shadows it → skip, conservative). The
            // backfilled `source_temp_state` is the global's own state — the
            // exact structural `temporary`-keyword signal Task 3 captured —
            // so Known(true) is only ever introduced from that signal.
            {
                // Promoted-global record vars, keyed by lowercased name.
                let global_rv_by_lc: std::collections::HashMap<String, &ModelRecordVariable> =
                    record_variables
                        .iter()
                        .filter(|rv| rv.scope.as_deref() == Some("global"))
                        .map(|rv| (al_syntax::fold_identifier(&rv.name), &**rv))
                        .collect();
                // Names whose INNERMOST declaration (params → locals → globals,
                // first-wins in `features.variables`) is NOT the global —
                // shadowed by a (possibly scalar) param/local → never backfill.
                let mut innermost_scope_by_lc: std::collections::HashMap<&str, &str> =
                    std::collections::HashMap::new();
                for v in &features.variables {
                    innermost_scope_by_lc
                        .entry(v.name.as_str())
                        .or_insert(v.scope.as_str());
                }
                if !global_rv_by_lc.is_empty() {
                    for cs in &mut call_sites {
                        for b in &mut cs.argument_bindings {
                            match b.source_kind.as_str() {
                                "local" => {
                                    if let Some(name_lc) = b.source_variable_name.as_deref() {
                                        // `source_variable_name` is already lowercased
                                        // at L2.
                                        if global_rv_by_lc.contains_key(name_lc) {
                                            b.source_kind =
                                                crate::program::body::features::shared_vocab(
                                                    "global",
                                                );
                                        }
                                    }
                                }
                                "unknown" => {
                                    // G-8 backfill (see block comment above).
                                    let Some(text) =
                                        cs.argument_texts.get(b.parameter_index as usize)
                                    else {
                                        continue;
                                    };
                                    let lc = al_syntax::fold_identifier(text.trim());
                                    // Bare identifiers only — mirrors the L2 builder's
                                    // `arg_node.kind() == "identifier"` gate.
                                    if lc.is_empty()
                                        || !lc.chars().all(|c| c.is_alphanumeric() || c == '_')
                                    {
                                        continue;
                                    }
                                    let Some(g) = global_rv_by_lc.get(&lc) else {
                                        continue;
                                    };
                                    if innermost_scope_by_lc.get(lc.as_str()).copied()
                                        != Some("global")
                                    {
                                        continue; // shadowed by a scalar param/local
                                    }
                                    b.source_kind =
                                        crate::program::body::features::shared_vocab("global");
                                    b.source_variable_name = Some(lc.clone());
                                    b.source_record_variable_id = Some(g.id.clone());
                                    b.source_temp_state = Some(g.temp_state.clone());
                                }
                                _ => {}
                            }
                        }
                        // The call's receiver may be an object-global record too
                        // (`TempBuf.ClearBuffer()`), with the same shadowing rule.
                        if cs.receiver_temp_state.is_none()
                            && let crate::program::body::features::PCallee::Member {
                                receiver, ..
                            } = &cs.callee
                        {
                            let lc = al_syntax::fold_identifier(receiver.trim().trim_matches('"'));
                            if let Some(g) = global_rv_by_lc.get(&lc)
                                && innermost_scope_by_lc.get(lc.as_str()).copied() == Some("global")
                            {
                                cs.receiver_temp_state = Some(g.temp_state.clone());
                            }
                        }
                    }
                }
            }
            // A routine opaque to names (`features::names_opaque`: a `with`, or an untrusted body
            // that may hide one) binds no argument and knows no receiver's temp state: a name in
            // it may be the `with` record's field. This is the LAST step that writes them, so no
            // backfill above refills what the walk left empty (sol r7 on ENG-30); the invariant
            // test `opaque_routines_bind_nothing` checks the final model.
            // ENG-1026: a body whose `#if` arms split a block has no tree, but it hides a `with` only
            // if its text has the word. After a parse error the text proves nothing.
            let names_opaque = crate::program::body::features::names_opaque(
                features.statement_tree.as_ref(),
                ir_routine.body.is_some(),
            ) && (features.statement_tree.is_some()
                || ir_routine.parse_incomplete
                || source
                    .get(ir_routine.origin.byte())
                    .is_none_or(crate::program::body::features::may_hold_a_with));
            if names_opaque {
                for cs in &mut call_sites {
                    cs.receiver_temp_state = None;
                    for b in &mut cs.argument_bindings {
                        b.source_kind = crate::program::body::features::shared_vocab("expression");
                        b.source_variable_name = None;
                        b.source_record_variable_id = None;
                        b.source_parameter_index = None;
                        b.caller_source_parameter_is_var = None;
                        b.source_temp_state = None;
                    }
                }
            }
            let operation_sites = std::mem::take(&mut features.operation_sites);
            // A clone is exactly sized (the walk's push-built vectors carry
            // spare capacity); the shared copy is the tight one.
            let statement_tree = features
                .statement_tree
                .take()
                .map(|t| std::sync::Arc::new(t.clone()));
            let loops = std::mem::take(&mut features.loops);
            // d19 reads the L2 identifier-reference set (lowercased / sorted /
            // deduped exactly as L2 produced it); d20 reads the unreachable list.
            let identifier_references = std::mem::take(&mut features.identifier_references);
            let unreachable_statements = std::mem::take(&mut features.unreachable_statements);
            // d43 branch-slice surface: hasBranching + varAssignments + conditionReferences.
            let has_branching = features.has_branching;
            let var_assignments = std::mem::take(&mut features.var_assignments);
            let condition_references = std::mem::take(&mut features.condition_references);
            // The routine's OWN declaration anchor (al-sem routine-indexer.ts:419):
            // `syntax_kind` = node.type = "procedure" / "trigger_declaration".
            let source_anchor = anchor_from_origin(&ir_routine.origin, source_unit_id, cols);

            // L2 bodyAvailable / parseIncomplete from the owned IR.
            let body_available = ir_routine.body.is_some();
            let parse_incomplete = ir_routine.parse_incomplete;

            // StableRoutineId = `${stableObjectId}#{64 hex}`. The hash reuses the same
            // param/kind/return extraction as the internal routine id
            // (`routine_normalized_signature_hash`), so they cannot drift, and it takes
            // the SAME `enclosing_member` value computed once at the top of this loop as
            // the internal id's discriminator — one string, one normalization, both ids.
            let stable_object_id = to_stable_object_id(&object_id);
            let norm_hash = signature_hash(&rname, &param_syms, return_type.as_deref());
            let stable_routine_id = to_stable_routine_id_from_parts(
                &stable_object_id,
                &norm_hash,
                enclosing_member.as_deref(),
                ir_routine.is_request_page_trigger(),
            );

            // Routine kind + structured attributes (the event-graph inputs). Reuse the
            // SAME L2 attribute indexing that produces the L2 projection's
            // `attributesParsed`, so the AttributeInfo arg shape (kind/value/qualifier/
            // member) cannot drift from R1.
            let kind = crate::program::body::ir_walk::ir_routine_kind(ir_routine).to_string();
            let attributes_parsed_json =
                crate::program::body::ir_walk::ir_attributes(ir_routine, ir_file, source).1;
            let attributes_parsed: Vec<crate::program::attributes::AttributeInfo> =
                attributes_parsed_json
                    .into_iter()
                    .filter_map(|v| serde_json::from_value(v).ok())
                    .collect();
            // An `#if` around the word alone reads as public in both ([`RoutineAccess`]).
            let access = RoutineAccess::new(ir_routine.widest_access().as_deref());

            // E1: enclosing-member capture (additive — never serialized into a golden).
            // A member-trigger (parent is a member-bearing wrapper) gets the WRAPPER
            // node's source range (RE-2/RE-3/RE-4) and `originatingObject` = the
            // StableObjectId of the object decl in scope (the EXTENSION object for an
            // extension-declared trigger — RE-5). Procedures and object-level triggers
            // (OnRun / OnOpenPage) carry a non-member parent → all `None`. The member
            // NAME itself was unescaped once at the top of this loop (`enclosing_member`),
            // because the routine id consumes it too.
            let (enclosing_member_range, originating_object) = match &ir_routine.enclosing_member {
                Some((_member_name, wrapper_origin)) => (
                    Some(anchor_from_origin(wrapper_origin, source_unit_id, cols)),
                    Some(stable_object_id.clone()),
                ),
                None => (None, None),
            };

            // The walk fills the key vectors at the pushes that number the sites.
            debug_assert_eq!(
                (
                    site_exprs.calls.len(),
                    site_exprs.record_ops.len(),
                    site_exprs.op_sites.len()
                ),
                (
                    call_sites.len(),
                    record_operations.len(),
                    operation_sites.len()
                ),
                "{routine_id}: one key per site"
            );
            positions.push((oi, rix));
            // Intent-evidence §4.2: the rules' assembly half, from the IR still
            // in hand. A bare `Error` stops by the body walk's own reading
            // (ENG-80), so the rules and the unreachable marks agree.
            let rule_drafts = needs.rules.then(|| {
                let error_readings = crate::program::body::ir_walk::error_readings(
                    ir_file,
                    oi,
                    ir_routine,
                    parenless_calls,
                );
                let record_vars: Vec<(String, Option<String>)> = record_variables
                    .iter()
                    .map(|rv| {
                        (
                            rv.name.clone(),
                            rv.table_name.as_deref().map(str::to_string),
                        )
                    })
                    .collect();
                let implicit_rec = record_variables
                    .iter()
                    .find(|rv| rv.is_implicit_rec)
                    .map(|rv| rv.name.clone());
                let rule_base = next_base_by_id.get(&routine_id).map_or(0, |&(_, r)| r);
                let drafts = crate::program::body::rules::build_rule_drafts(
                    &crate::program::body::rules::RuleInputs {
                        file: ir_file,
                        object: o,
                        routine: ir_routine,
                        routine_id: &routine_id,
                        source,
                        error_readings: &error_readings,
                        bindings: parenless_calls,
                        record_variables: &record_vars,
                        implicit_rec: implicit_rec.as_deref(),
                        anchor: &|origin| anchor_from_origin(origin, source_unit_id, cols),
                        rule_base,
                    },
                );
                if let Some(e) = next_base_by_id.get_mut(&routine_id) {
                    e.1 = rule_base + u32::try_from(drafts.len()).expect("a rule count fits u32");
                }
                drafts
            });
            // V3 §2.1: the member's kind and caption, for the routine display.
            let member_detail = enclosing_member
                .as_deref()
                .map(|m| member_detail_of(o, rix, ir_routine, object_type, m));
            // Intent-evidence §4.4: the card text, from the IR still in hand.
            let card_text = needs.card_text.then(|| {
                Box::new(card_text_of(
                    ir_file,
                    o,
                    rix,
                    ir_routine,
                    source_unit_id,
                    cols,
                ))
            });
            // Agent-tasks §9.4: the sites' enclosing conditions, from the IR
            // still in hand.
            let site_guards = needs.site_guards.then(|| {
                Box::new(crate::program::body::site_guards::build_site_guards(
                    ir_file,
                    ir_routine,
                    source,
                    &|origin| anchor_from_origin(origin, source_unit_id, cols),
                ))
            });
            // ENG-758: each loop's row work, from the IR still in hand.
            let loop_row_work = Box::new(crate::program::body::loop_row_work::build_loop_row_work(
                ir_file,
                ir_routine,
                &|origin| anchor_from_origin(origin, source_unit_id, cols),
            ));
            workspace.routines.push(ModelRoutine {
                id: routine_id,
                stable_routine_id,
                object_id: object_id.clone(),
                object_type: object_type.to_string(),
                name: rname,
                kind,
                attributes_parsed,
                app_guid: app_guid.to_string(),
                object_number,
                normalized_signature_hash: norm_hash,
                body_available,
                parse_incomplete,
                record_variables,
                record_operations,
                field_accesses,
                implicit_field_accesses,
                variables,
                parameters,
                access,
                return_type,
                call_sites,
                operation_sites,
                statement_tree,
                names_opaque,
                loops,
                file,
                site_exprs,
                source_anchor,
                declaration_start_line: declaration_start_line(ir_routine),
                identifier_references,
                unreachable_statements,
                has_branching,
                var_assignments,
                condition_references,
                enclosing_member,
                member_detail,
                originating_object,
                enclosing_member_range,
                entry_temp_guard_receiver,
                table_event_exits: crate::program::table_event_guard::subscriber_entry_exits(
                    ir_file, source, ir_routine,
                ),
                varying_line: crate::program::body::ir_walk::varying_statement(
                    ir_file, source, ir_routine,
                )
                .map(|at| source[..at].matches('\n').count() as u32 + 1),
                declarations_vary: ir_routine
                    .body
                    .is_some_and(|b| !ir_file.ir.signature_complete(b))
                    || !crate::program::body::ir_walk::lists_every_variable(
                        &ir_file.ir,
                        ir_routine,
                    ),
                object_copy,
                names_vary: crate::program::body::ir_walk::own_record_varies(
                    &ir_file.ir,
                    o,
                    ir_routine,
                )
                .then_some(NamesVary::OwnRecord),
                recordref_bindings: crate::program::recordref_table::local_recordref_bindings_all(
                    ir_file, ir_routine,
                ),
                field_ref_operations: Vec::new(),
                rules: None,
                rule_drafts,
                card_text,
                site_guards,
                loop_row_work,
            });
        }
    }
    positions
}

/// Engine limits B2 (wave 2 final review): the model-level join of the
/// declarations of one id. One app can declare a routine, an object or a table
/// more than once only where no build compiles two of them: two `#if` arms of
/// one member list, two `#if` arms that each declare the whole object (in one
/// file, or in two separate `#if` blocks), or two FILES (`#if A` in one, `#if
/// not A` in the other; an object id twice in one compiled app does not
/// compile). No configuration is chosen (later L22 steps), so each declaration
/// is one possible build, and a fact one of them lacks is a "may":
///
/// - **Routines** (rows of one id, [`join_routine_declarations`]): an
///   attribute not every row carries (same text) is marked
///   `another_declaration_lacks` on every row that has it, so a reader that
///   takes ONE row and asks whether the ROUTINE has it
///   (`has_definite_attribute`: a caller's trap) gets the answer every row
///   gives, while a reader of that row's own body
///   (`find_own_definite_attribute`: its own commits) still reads it as
///   definite; a `top-level` site is only `conditional` (a build runs one
///   row's body); and the rows of two files are numbered apart (each file's
///   site numbers in a block picked from its own path,
///   [`file_site_blocks`]), as `#if` arms in one file already are, so a site
///   id names one site.
/// - **Tables** ([`join_table_declarations`]): `TableType = Temporary` holds
///   only when every declaration is temporary. A table is read by its id from
///   anywhere (a `Record "T"` variable), so one declaration's property
///   decided every build.
///
/// **Objects are not joined.** A `ModelObject` row is read by the routines it
/// declares (`declaring::DeclaringObjects`, #279: a routine reads its OWN
/// declaration's `SingleInstance`, page permissions, `SourceTableTemporary`,
/// `InherentCommitBehavior`), and that row's properties hold in exactly the
/// builds in which that routine exists: exact, not a "may". A reader that asks
/// about the object from outside merges the declarations itself:
/// `commit_scope` (every object row's `InherentCommitBehavior`), the program
/// graph's `dedup_objects` (page UI blocks, an XmlPort's dataset, the source
/// table), `compute_return_summaries` (per id, after each row's own object).
///
/// It runs on the assembled raw rows, before `RowNodes`, the record
/// resolution and the attach, in every assembly entry. It reads other files'
/// rows, so it never runs in `project_ir`: a file's cached raw rows
/// (`row_cache`) stay a function of that file alone.
///
/// `node_of` is each row's program node and `declarations` the graph's split
/// routines (`program::split_decls`): a row whose node is a split
/// declaration takes that declaration's own ids.
pub(crate) fn join_alternative_declarations(
    ws: &mut ModelEntities,
    node_of: &[Option<crate::program::node::RoutineNodeId>],
    declarations: &crate::program::split_decls::SplitDecls,
) {
    join_routine_declarations(&mut ws.routines, node_of, declarations);
    join_table_declarations(&mut ws.tables);
}

/// Attribute text as [`join_routine_declarations`] compares it: whitespace
/// removed, lowercased (the lowerer's `mark_attributes_some_arm_lacks` rule).
fn attribute_text_key(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The routine half of [`join_alternative_declarations`], over EVERY group of
/// rows that share an id. A group never mixes roles
/// (`projection::mixed_role_groups`). A symbol-only group is an ABI overload
/// collapse (two overloads whose signatures hash alike): they compile
/// together, but a caller bound to the id cannot tell which one it reaches,
/// so an attribute one of them lacks is a "may" for that caller too, the same
/// reading `return_summary::compute_return_summaries` gives every group
/// (`merge_alternative_summaries`). Steps 2 and 3 touch sites, which a
/// symbol-only row has none of.
fn join_routine_declarations(
    rows: &mut [ModelRoutine],
    node_of: &[Option<crate::program::node::RoutineNodeId>],
    declarations: &crate::program::split_decls::SplitDecls,
) {
    // The declaration suffix of row `i` when the graph split its routine.
    let suffix_of = |i: usize| -> Option<&str> {
        let node = node_of.get(i)?.as_ref()?;
        declarations.base_of(node).map(|(_, s)| s)
    };
    const TOP: &str = "top-level";
    const COND: &str = "conditional";
    let groups: Vec<Vec<usize>> = {
        let mut count: HashMap<&str, u32> = HashMap::new();
        for r in rows.iter() {
            *count.entry(r.id.as_str()).or_default() += 1;
        }
        let mut by_id: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, r) in rows.iter().enumerate() {
            if count.get(r.id.as_str()).is_some_and(|&n| n >= 2) {
                by_id.entry(r.id.as_str()).or_default().push(i);
            }
        }
        let mut groups: Vec<Vec<usize>> = by_id.into_values().collect();
        groups.sort_unstable();
        groups
    };
    for group in groups {
        // 1. An attribute some row lacks is marked on every row that has it
        // (`another_declaration_lacks`: a "may" for the id, definite for the
        // row's own builds).
        let texts: Vec<Vec<String>> = group
            .iter()
            .map(|&i| {
                rows[i]
                    .attributes_parsed
                    .iter()
                    .map(|a| attribute_text_key(&a.raw))
                    .collect()
            })
            .collect();
        for (&i, own) in group.iter().zip(&texts) {
            for (a, text) in rows[i].attributes_parsed.iter_mut().zip(own) {
                if !texts.iter().all(|t| t.contains(text)) {
                    a.another_declaration_lacks = true;
                }
            }
        }
        // 2. No row's site runs on every success path of the routine.
        for &i in &group {
            let r = &mut rows[i];
            for c in r.call_sites.iter_mut().map(|s| &mut s.control_context) {
                if c.as_deref() == Some(TOP) {
                    *c = Some(COND.into());
                }
            }
            for c in r.operation_sites.iter_mut().map(|s| &mut s.control_context) {
                if c.as_deref() == Some(TOP) {
                    *c = Some(COND.to_string());
                }
            }
        }
        // 3. The rows of a split routine take their own ids below, which
        // leaves no site id shared.
        if group.iter().any(|&i| suffix_of(i).is_some()) {
            continue;
        }
        // 4. Rows from several files: each file's numbering (from 0, its
        // own `#if` arms apart, `project_ir`) moves into a block of its own
        // (`file_site_blocks`).
        let units: Vec<String> = group
            .iter()
            .map(|&i| rows[i].source_anchor.source_unit_id.to_string())
            .collect();
        if units.iter().all(|u| *u == units[0]) {
            continue;
        }
        let id = rows[group[0]].id.clone();
        // The largest site number any row of the group holds: a file whose
        // numbers do not fit one block widens every file's block (and that
        // one case depends on another file's content; never seen: a routine
        // would need 100,000 sites in one file).
        let max = group
            .iter()
            .flat_map(|&i| site_id_extremes(&format!("{:?}", rows[i]), &id).into_values())
            .map(|(_, max)| max)
            .max()
            .unwrap_or(0);
        let unit_refs: Vec<&str> = units.iter().map(String::as_str).collect();
        let Some(blocks) = file_site_blocks(&unit_refs, max) else {
            log::error!(
                "{id}: {max} sites in one file leave no room for {} files' blocks; \
                 its declarations keep shared site ids (the #160 step 11b rules read them)",
                unit_refs.len()
            );
            continue;
        };
        for (&i, unit) in group.iter().zip(&units) {
            let offset = blocks[unit.as_str()];
            let map = |_: &'static str, n: u32| offset + n;
            let f = |s: &str| rebase_site_ids(s, &id, &map);
            #[cfg(debug_assertions)]
            let before = format!("{:?}", rows[i]);
            rewrite_routine_site_ids(&mut rows[i], &f);
            #[cfg(debug_assertions)]
            assert_eq!(
                format!("{:?}", rows[i]),
                f(&before),
                "join_alternative_declarations: a field of {id} holds a site id the \
                 rewrite missed"
            );
        }
    }
    // Every row of a split routine, also one with no other row here (a
    // dependency's declaration that alone was demanded).
    if !declarations.is_empty() {
        for (i, row) in rows.iter_mut().enumerate() {
            if let Some(suffix) = suffix_of(i) {
                adopt_declaration_ids(row, suffix);
            }
        }
    }
}

/// The width of one file's block of site numbers ([`file_site_blocks`]): a
/// file numbers a routine's sites from 0, far below this.
const SITE_BLOCK: u32 = 100_000;

/// How many blocks a file's own path picks from (so a number stays below
/// `u32::MAX`: `(SITE_BLOCKS + 1) * SITE_BLOCK`).
const SITE_BLOCKS: u32 = 9_999;

/// Engine limits B2 (wave 2 final review, item 2): where each file's site
/// numbers start for a routine id declared in several files (`units`: the
/// rows' source units). Each file numbers the id's sites from 0 by itself
/// (`project_ir`, the session's per-file row cache), so two files would share
/// `{id}/op0`. Each file's numbers move by `block * SITE_BLOCK`, its block
/// picked from a hash of its OWN source unit (`1..=SITE_BLOCKS`; 0 stays the
/// numbering of a routine declared in one file), so a declaration's site ids
/// do not depend on another file's content, its name or its sort order. Two
/// files whose hashes pick one block take the next free one, in source-unit
/// order: the only case in which another file (its path, never its content)
/// moves a file's ids. Deterministic, so a session refresh equals a cold
/// build.
///
/// `max` is the largest site number of any file's rows. When it does not fit
/// one block (a release check, not only a debug one), every block widens to
/// the next power of ten above it, with as many blocks as `u32` then holds;
/// `None` when that leaves fewer blocks than files (the caller keeps the
/// files' shared ids and logs an error).
fn file_site_blocks<'u>(units: &[&'u str], max: u32) -> Option<HashMap<&'u str, u32>> {
    let mut distinct: Vec<&str> = units.to_vec();
    distinct.sort_unstable();
    distinct.dedup();
    let (width, count) = if max < SITE_BLOCK {
        (SITE_BLOCK, SITE_BLOCKS)
    } else {
        let width = 10u32.checked_pow(max.checked_ilog10()? + 1)?;
        (width, (u32::MAX / width).saturating_sub(1))
    };
    if (count as usize) < distinct.len() {
        return None;
    }
    let mut taken: std::collections::HashSet<u32> = std::collections::HashSet::new();
    let mut out = HashMap::new();
    for u in distinct {
        let h = blake3::hash(u.as_bytes());
        let mut b = 1 + u32::from_le_bytes(h.as_bytes()[..4].try_into().expect("4 bytes")) % count;
        while !taken.insert(b) {
            b = b % count + 1;
        }
        out.insert(u, b * width);
    }
    Some(out)
}

/// The stable id of the routine a split declaration (`program::split_decls`)
/// belongs to: its own stable id without the `~` and 8 hex digits the split
/// adds; `None` for any other routine.
#[must_use]
pub fn split_origin(stable: &str) -> Option<&str> {
    let (origin, tag) = stable.rsplit_once('~')?;
    (tag.len() == 8 && tag.bytes().all(|b| b.is_ascii_hexdigit()) && origin.contains('#'))
        .then_some(origin)
}

/// Engine limits B2: row `r`'s ids once the graph has split its routine, one
/// node per declaration (`program::split_decls`, the one place that decides a
/// split). Its id derives from the routine's id and the declaration's suffix,
/// its stable id is the routine's with `~` and the suffix, and its site ids
/// move to the new id (`{new id}/op0`). The suffix depends only on the
/// declaration's own file, so these ids depend on no other file except when
/// another file starts or ends the split. The node's own subscriptions and
/// routes then give each declaration its own dispatches and its share of a
/// direct call; the join's steps before this one still read the declarations
/// as alternatives.
fn adopt_declaration_ids(r: &mut ModelRoutine, suffix: &str) {
    let old = r.id.clone();
    let scope = old.rsplit_once('/').map_or("", |(s, _)| s);
    let hex = crate::engine::ids::sha256_hex(&format!("{old}\u{1f}{suffix}"));
    let new = format!("{scope}/{hex}");
    let (from, to) = (format!("{old}/"), format!("{new}/"));
    let f = |s: &str| s.replace(&from, &to);
    #[cfg(debug_assertions)]
    let before = format!("{r:?}");
    rewrite_routine_site_ids(r, &f);
    #[cfg(debug_assertions)]
    assert_eq!(
        format!("{r:?}"),
        f(&before),
        "adopt_declaration_ids: a field of {old} holds a site id the rewrite missed"
    );
    r.id = new;
    r.stable_routine_id = format!("{}~{suffix}", r.stable_routine_id);
}

/// ENG-541: every table of which a page, report or XmlPort holds a real record in some `#if` arm:
/// its source table (a request page's too), its dataitems and its global record variables. The
/// platform, or an expression in a control or column, may hand such a record to AL code with no
/// call the model sees.
fn real_record_tables(o: &al_syntax::ir::ObjectDecl, source_is_temporary: bool) -> Vec<String> {
    use al_syntax::ir::ObjectKind::*;
    if !matches!(
        o.kind,
        Page | PageExtension | Report | ReportExtension | XmlPort
    ) {
        return Vec::new();
    }
    let sources = o
        .properties
        .iter()
        .filter(|p| p.name == "sourcetable" && !source_is_temporary)
        .map(|p| p.value.as_str());
    // A name the two arms of an `#if` declare differently is real in one of them.
    let count = |names: &mut dyn Iterator<Item = &String>, name: &str| {
        names.filter(|n| n.eq_fold_identifier(name)).count()
    };
    let dataitems = o.dataitems.iter().filter(|(name, _)| {
        count(&mut o.temporary_dataitems.iter(), name)
            < count(&mut o.dataitems.iter().map(|(n, _)| n), name)
    });
    let globals = o.globals.iter().filter(|v| !v.temporary).filter_map(|v| {
        let ty = v.ty.as_deref()?.trim();
        let element = match ty.get(..5) {
            Some(a) if a.eq_ignore_ascii_case("array") => ty.split_once(']')?.1.trim_start(),
            _ => ty,
        };
        let element = match element.get(..3) {
            Some(of) if of.eq_ignore_ascii_case("of ") => element[3..].trim_start(),
            _ => element,
        };
        crate::program::body::ir_walk::is_record_type_str(element).then(|| &element[6..])
    });
    sources
        .chain(o.request_page_tables.iter().map(String::as_str))
        .chain(globals)
        .map(|written| {
            let name = crate::program::resolve::receiver::strip_namespace(written);
            let unquoted = name.strip_prefix('"').and_then(|n| n.strip_suffix('"'));
            crate::program::body::scope::unescape_al_identifier(unquoted.unwrap_or(name))
        })
        .chain(dataitems.map(|(_, t)| crate::program::body::scope::unescape_al_identifier(t)))
        .collect()
}

/// The table half of [`join_alternative_declarations`]: a table declared more
/// than once (not a `tableextension` stub sharing its id) is temporary only when
/// every declaration is (`TableType = Temporary` in one file alone left the
/// table's database writes out in every build). The same for `expects_temporary`.
fn join_table_declarations(tables: &mut [ModelTable]) {
    // (declarations, every one temporary, every one expecting temporary records)
    let mut by_id: HashMap<&str, (usize, bool, bool)> = HashMap::new();
    for t in tables.iter().filter(|t| !t.is_extension_stub) {
        let e = by_id.entry(t.id.as_str()).or_insert((0, true, true));
        e.0 += 1;
        e.1 &= t.is_temporary;
        e.2 &= t.expects_temporary;
    }
    let joined: HashMap<String, (bool, bool)> = by_id
        .into_iter()
        .filter(|(_, (n, _, _))| *n >= 2)
        .map(|(id, (_, temp, expects))| (id.to_string(), (temp, expects)))
        .collect();
    for t in tables.iter_mut().filter(|t| !t.is_extension_stub) {
        if let Some(&(temp, expects)) = joined.get(&t.id) {
            t.is_temporary &= temp;
            t.expects_temporary &= expects;
        }
    }
}

/// The evidence-card text of routine `rix` of object `o` (intent-evidence
/// spec §4.4): its doc, its object's caption, the actions it is the `OnAction`
/// trigger of (`ActionDecl::triggers` holds indexes into `o.routines`), and a
/// test's own assert count.
fn card_text_of(
    ir_file: &al_syntax::ir::AlFile,
    o: &al_syntax::ir::ObjectDecl,
    rix: usize,
    ir_routine: &al_syntax::ir::RoutineDecl,
    source_unit_id: &str,
    cols: &Utf16Cols,
) -> CardText {
    CardText {
        doc: ir_routine.doc().map(str::to_string),
        object_caption: o
            .properties
            .iter()
            .filter(|p| p.name == "caption")
            .filter_map(|p| al_syntax::lower::leading_literal_text(&p.value))
            .collect(),
        actions: o
            .actions
            .iter()
            .filter(|a| a.triggers.contains(&rix))
            .map(|a| card_action(a, source_unit_id, cols))
            .collect(),
        own_asserts: crate::test_quality::is_test(ir_routine)
            .then(|| crate::test_quality::body_counts(&ir_file.ir, o, ir_routine))
            .flatten()
            .map(|c| c.own()),
    }
}

/// One IR page action as the card shows it.
fn card_action(
    a: &al_syntax::ir::ActionDecl,
    source_unit_id: &str,
    cols: &Utf16Cols,
) -> CardAction {
    CardAction {
        name: a.name.clone(),
        kind: a.kind,
        caption: a.caption.clone(),
        tooltip: a.tooltip.clone(),
        run_object: a.run_object.clone(),
        anchor: anchor_from_origin(&a.origin, source_unit_id, cols),
    }
}

// ---------------------------------------------------------------------------
// Public assembly + resolution entry points.
// ---------------------------------------------------------------------------

/// The workspace model over the program engine's parse (engine-switch S2a): each
/// file is projected from `ctx`'s already-parsed tree.
///
/// The file set is app-scoped discovery (nested apps skipped; `roots.config.json`
/// read unless `skip_roots_config`), while the program engine's workspace unit
/// includes nested apps (`provider.rs`), so the program files are FILTERED to the
/// app-scoped set. If any app-scoped file is missing from the program's parse (the
/// two walks disagreeing, e.g. a file created between them), the model fails closed
/// (`None`, engine-switch S9.1).
///
/// `parenless` is the resolution's [`crate::program::resolve::full::ParenlessCalls`]
/// (`ProgramReport::parenless_calls`): the body walk takes those reads as calls.
/// `needs` states what the assembly builds beyond the base rows.
pub fn assemble_and_resolve_workspace_from_program(
    inputs: &crate::program::inputs::WorkspaceInputs,
    skip_roots_config: bool,
    ctx: &crate::program::resolve::full::ProgramContext,
    parenless: &crate::program::resolve::full::ParenlessCalls,
    needs: AssemblyNeeds,
) -> Option<ModelRows> {
    let (mut ws, node_of) =
        assemble_l3_workspace_from_program(inputs, ctx, parenless, needs, None)?;
    settle_object_rows(&mut ws, &node_of, ctx);
    let row_nodes = RowNodes::build(ctx, &ws, node_of);
    finish_resolved(ws, inputs, skip_roots_config, row_nodes, ctx, needs)
}

/// #160 step 11b T2 (spec §5.2): [`assemble_and_resolve_workspace_from_program`]
/// with the rows of every collision group (rows sharing one string id) in
/// REVERSED order, before `RowNodes` and the attach, so every row index stays
/// consistent. The rows keep their positions as a set; only the group's
/// members swap places. Test entry.
#[doc(hidden)]
pub fn assemble_and_resolve_workspace_from_program_reversed_groups(
    inputs: &crate::program::inputs::WorkspaceInputs,
    skip_roots_config: bool,
    ctx: &crate::program::resolve::full::ProgramContext,
    parenless: &crate::program::resolve::full::ParenlessCalls,
    needs: AssemblyNeeds,
) -> Option<ModelRows> {
    assemble_and_resolve_workspace_from_program_edited(
        inputs,
        skip_roots_config,
        ctx,
        parenless,
        needs,
        |ws, node_of| {
            let mut by_id: HashMap<String, Vec<usize>> = HashMap::new();
            for (ri, r) in ws.routines.iter().enumerate() {
                by_id.entry(r.id.clone()).or_default().push(ri);
            }
            for rows in by_id.values().filter(|rows| rows.len() > 1) {
                let (mut i, mut j) = (0, rows.len() - 1);
                while i < j {
                    ws.routines.swap(rows[i], rows[j]);
                    node_of.swap(rows[i], rows[j]);
                    i += 1;
                    j -= 1;
                }
            }
        },
    )
}

/// [`assemble_and_resolve_workspace_from_program`] with `edit` applied to the
/// raw rows (and their nodes, by row position) before `RowNodes` and the
/// attach, so a test can state a precondition by assignment and every later
/// stage sees it. Test entry.
#[doc(hidden)]
pub fn assemble_and_resolve_workspace_from_program_edited(
    inputs: &crate::program::inputs::WorkspaceInputs,
    skip_roots_config: bool,
    ctx: &crate::program::resolve::full::ProgramContext,
    parenless: &crate::program::resolve::full::ParenlessCalls,
    needs: AssemblyNeeds,
    edit: impl FnOnce(&mut ModelEntities, &mut Vec<Option<crate::program::node::RoutineNodeId>>),
) -> Option<ModelRows> {
    let (mut ws, mut node_of) =
        assemble_l3_workspace_from_program(inputs, ctx, parenless, needs, None)?;
    settle_object_rows(&mut ws, &node_of, ctx);
    edit(&mut ws, &mut node_of);
    let row_nodes = RowNodes::build(ctx, &ws, node_of);
    finish_resolved(ws, inputs, skip_roots_config, row_nodes, ctx, needs)
}

/// The site-id tags a routine's walk mints (`ir_walk::SiteIdBase`), plus the
/// rules' `rule` tag.
const SITE_ID_TAGS: [&str; 5] = ["op", "cs", "loop", "u", "rule"];

/// `s` with every `{id}/{tag}{n}` site id renumbered to `{id}/{tag}{map(tag, n)}`.
fn rebase_site_ids(s: &str, id: &str, map: &dyn Fn(&'static str, u32) -> u32) -> String {
    let prefix = format!("{id}/");
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find(&prefix) {
        let after = &rest[at + prefix.len()..];
        out.push_str(&rest[..at + prefix.len()]);
        rest = after;
        let Some((tag, digits)) = SITE_ID_TAGS.iter().find_map(|t| {
            let d = after.strip_prefix(t)?;
            let n = d.bytes().take_while(u8::is_ascii_digit).count();
            (n > 0).then_some((*t, &d[..n]))
        }) else {
            continue;
        };
        let n: u32 = digits.parse().expect("a site number fits u32");
        out.push_str(tag);
        out.push_str(&map(tag, n).to_string());
        rest = &after[tag.len() + digits.len()..];
    }
    out.push_str(rest);
    out
}

/// The smallest and the largest number of each site-id tag of `id` in `text`.
fn site_id_extremes(text: &str, id: &str) -> HashMap<&'static str, (u32, u32)> {
    let prefix = format!("{id}/");
    let mut out: HashMap<&'static str, (u32, u32)> = HashMap::new();
    for (at, _) in text.match_indices(&prefix) {
        let after = &text[at + prefix.len()..];
        for t in SITE_ID_TAGS {
            let Some(d) = after.strip_prefix(t) else {
                continue;
            };
            let n = d.bytes().take_while(u8::is_ascii_digit).count();
            if n > 0 {
                let v: u32 = d[..n].parse().expect("a site number fits u32");
                let m = out.entry(t).or_insert((v, v));
                *m = (m.0.min(v), m.1.max(v));
            }
            break;
        }
    }
    out
}

/// Rewrite every site id row `r` holds with `f`. The caller checks that no
/// field was missed: `r`'s `Debug` text after the rewrite must equal `f`
/// applied to its `Debug` text before ([`share_collided_site_ids`] asserts it,
/// [`join_alternative_declarations`] in debug builds).
fn rewrite_routine_site_ids(r: &mut ModelRoutine, f: &dyn Fn(&str) -> String) {
    use crate::program::body::features::PCFNNode;
    fn tree(n: &mut PCFNNode, f: &dyn Fn(&str) -> String) {
        for s in [&mut n.operation_id, &mut n.callsite_id]
            .into_iter()
            .flatten()
        {
            *s = f(s);
        }
        for kids in [
            &mut n.condition_leaves,
            &mut n.children,
            &mut n.else_children,
        ]
        .into_iter()
        .flatten()
        {
            for k in kids {
                tree(k, f);
            }
        }
    }
    let all = |v: &mut Vec<String>| v.iter_mut().for_each(|s| *s = f(s));
    // ENG-103: every field of the routine, its call sites and their bindings, its operations,
    // loops and unreachable statements is named (no `..`), so a field added later does not
    // compile until someone decides whether it holds an id of this routine. (The statement
    // tree, rules, drafts and record variables are still reached by field; the callers'
    // `Debug`-text assert covers them.) A binding's `source_record_variable_id` was missed:
    // after a split declaration it kept the old routine's id while its variable moved.
    let ModelRoutine {
        id: _,
        stable_routine_id: _,
        object_id: _,
        object_type: _,
        name: _,
        kind: _,
        attributes_parsed: _,
        app_guid: _,
        object_number: _,
        normalized_signature_hash: _,
        body_available: _,
        parse_incomplete: _,
        record_variables,
        record_operations,
        field_accesses: _,
        implicit_field_accesses: _,
        variables: _,
        parameters: _,
        access: _,
        return_type: _,
        call_sites,
        operation_sites,
        statement_tree,
        loops,
        file: _,
        site_exprs: _,
        source_anchor: _,
        declaration_start_line: _,
        identifier_references: _,
        unreachable_statements,
        has_branching: _,
        var_assignments: _,
        condition_references: _,
        enclosing_member: _,
        member_detail: _,
        originating_object: _,
        enclosing_member_range: _,
        entry_temp_guard_receiver: _,
        table_event_exits: _,
        varying_line: _,
        declarations_vary: _,
        object_copy: _,
        names_vary: _,
        recordref_bindings: _,
        field_ref_operations,
        rules,
        rule_drafts,
        card_text: _,
        site_guards: _,
        loop_row_work: _,
        names_opaque: _,
    } = r;
    // Record variable ids (`{id}/rv/{name}`): no site tag, so a renumbering
    // leaves them as they are; a new routine id (a split declaration) moves
    // them with the sites. A shared global's object-level id (`{object_id}/grv/…`,
    // ENG-99) never holds the routine id, so `f` leaves it and the row stays shared.
    for v in record_variables.iter_mut() {
        let id = f(&v.id);
        if id != v.id.as_str() {
            std::sync::Arc::make_mut(v).id = id.into();
        }
    }
    // FieldRef operations (`{call site id}/fieldref`) are filled later, by `resolve()`, so the
    // list is empty here today; rewritten all the same, should that order change (Fable).
    for o in record_operations
        .iter_mut()
        .chain(field_ref_operations.iter_mut())
    {
        record_operation_ids(o, f);
    }
    for c in call_sites.iter_mut() {
        let crate::program::body::features::PCallSite {
            id,
            operation_id,
            callee_text: _,
            callee: _,
            argument_texts: _,
            argument_infos: _,
            argument_bindings,
            loop_stack,
            source_anchor: _,
            result_consumed: _,
            object_run_return_used: _,
            under_asserterror: _,
            control_context: _,
            order: _,
            in_statement_position: _,
            result_tested: _,
            receiver_temp_state: _,
            rare: _,
            start_may_fail: _,
            checked_run: _,
            write_txn_query: _,
            try_call: _,
            runs_own_procedure: _,
            unmodelled_write_txn: _,
            platform: _,
        } = c;
        *id = f(id);
        *operation_id = f(operation_id);
        all(loop_stack);
        for b in argument_bindings.iter_mut() {
            let crate::program::body::features::PCallArgumentBinding {
                parameter_index: _,
                source_kind: _,
                source_variable_name: _,
                source_record_variable_id,
                source_parameter_index: _,
                caller_source_parameter_is_var: _,
                source_temp_state: _,
                argument_anchor: _,
            } = b;
            if let Some(rv) = source_record_variable_id {
                *rv = f(rv).into();
            }
        }
    }
    for o in operation_sites.iter_mut() {
        let crate::program::body::features::POperationSite {
            id,
            kind: _,
            loop_stack,
            source_anchor: _,
            under_asserterror: _,
            control_context: _,
            order: _,
        } = o;
        *id = f(id);
        all(loop_stack);
    }
    for l in loops.iter_mut() {
        let crate::program::body::features::PLoop {
            id,
            loop_type: _,
            source_anchor: _,
            exhausting_advance,
            condition_ops,
        } = l;
        *id = f(id);
        if let Some((a, b)) = exhausting_advance {
            (*a, *b) = (f(a), f(b));
        }
        for o in condition_ops.iter_mut() {
            *o = f(o);
        }
    }
    for u in unreachable_statements.iter_mut() {
        let crate::program::body::features::PUnreachableStatement {
            id,
            exit_kind: _,
            exit_anchor: _,
            unreachable_anchor: _,
        } = u;
        *id = f(id);
    }
    if let Some(t) = statement_tree {
        tree(std::sync::Arc::make_mut(t), f);
    }
    for rule in rules.iter_mut().flatten() {
        rule.id = f(&rule.id);
    }
    for d in rule_drafts.iter_mut().flatten() {
        d.rekey_ids(f);
    }
}

/// [`rewrite_routine_site_ids`] for one record operation: its own id, its loop stack and its
/// variable's id.
fn record_operation_ids(o: &mut ModelRecordOperation, f: &dyn Fn(&str) -> String) {
    let ModelRecordOperation {
        id,
        op: _,
        record_variable_name: _,
        record_variable_id,
        table_id: _,
        temp_state: _,
        field_arguments: _,
        source_anchor: _,
        loop_stack,
        field_argument_infos: _,
        in_until_condition: _,
        in_statement_position: _,
        run_trigger: _,
        modify_all_field: _,
        transfer_fields_source: _,
        receiver_is_record_ref: _,
        flow_field_reads: _,
        dataset_reason: _,
        delete_events_subscribed: _,
        declared_temporary: _,
    } = o;
    if let Some(rv) = record_variable_id {
        *rv = f(rv);
    }
    *id = f(id);
    loop_stack.iter_mut().for_each(|s| *s = f(s));
}

/// #160 step 11b's collided-id contract, stated BY ASSIGNMENT (engine limits
/// B2, per-arm ids). Production now gives each `#if` arm of a routine its own
/// site ids (`ir_walk::SiteIdBase`), so two declarations of one id no longer
/// share `{id}/op0`; rows that DO share their site ids (for any other reason)
/// must still be handled by the 11b rules. This renumbers every row of each
/// collision group (rows sharing one `id`) so its site ids start at 0 again,
/// the shape the 11b tests state: after it, the rows of a group share their
/// site ids, as two declarations numbered on their own would. Returns how many
/// rows changed.
///
/// Every field of a row that holds a site id is rewritten, and the function
/// asserts it: the row's `Debug` text after the rewrite must equal the rewrite
/// applied to its `Debug` text before, so a field added later that holds a
/// site id fails here instead of leaving a half-renumbered row. Run it on
/// the raw rows ([`assemble_and_resolve_workspace_from_program_edited`]) so
/// the attach builds the calls from the renumbered sites. Test entry.
///
/// # Panics
/// When a row's rewrite misses a field that holds one of its site ids.
#[doc(hidden)]
pub fn share_collided_site_ids(routines: &mut [ModelRoutine]) -> usize {
    let mut groups: HashMap<String, usize> = HashMap::new();
    for r in routines.iter() {
        *groups.entry(r.id.clone()).or_default() += 1;
    }
    let mut changed = 0;
    for r in routines
        .iter_mut()
        .filter(|r| groups.get(&r.id).is_some_and(|&n| n > 1))
    {
        let id = r.id.clone();
        let before = format!("{r:?}");
        let mins = site_id_extremes(&before, &id);
        if mins.values().all(|&(m, _)| m == 0) {
            continue;
        }
        let map = |tag: &'static str, n: u32| n - mins.get(tag).map_or(0, |&(m, _)| m);
        let f = |s: &str| rebase_site_ids(s, &id, &map);
        rewrite_routine_site_ids(r, &f);
        assert_eq!(
            format!("{r:?}"),
            f(&before),
            "share_collided_site_ids: a field of {id} holds a site id the rewrite missed"
        );
        changed += 1;
    }
    changed
}

/// The CROSS-APP detector model (engine-switch S7.2): the workspace's rows exactly as
/// [`assemble_and_resolve_workspace_from_program`] builds them, then every dependency
/// the workspace requires (its declared closure, S7.4: not an app that depends on
/// the workspace) appended: first each symbol-only dependency's ABI rows (bodyless,
/// [`crate::program::model::abi_rows`]), then each source-bearing dependency's files
/// projected whole from the program's own parse, as source unit
/// `dep:<appGuid>:<path>`. Dependencies are taken in `.app` path order, files in path
/// order. The order is the legacy merged model's, and it is load-bearing: the symbol
/// table is last-wins and the extension-field merge first-wins.
///
/// Needs a context that keeps dependency bodies (`FULL`). Also returns
/// [`AbiRowIds`], the join from a symbol-only routine's program id to its row.
///
/// `demand` (engine-switch S8.2, `program::resolve::demand`): when given, a
/// source-bearing dependency file keeps every object but only the routines in it.
pub fn assemble_and_resolve_cross_app_from_program(
    inputs: &crate::program::inputs::WorkspaceInputs,
    skip_roots_config: bool,
    ctx: &crate::program::resolve::full::ProgramContext,
    demand: Option<&std::collections::HashSet<crate::program::node::RoutineNodeId>>,
    parenless: &crate::program::resolve::full::ParenlessCalls,
    needs: AssemblyNeeds,
) -> Option<(ModelRows, AbiRowIds)> {
    assemble_and_resolve_cross_app_from_program_cached(
        inputs,
        skip_roots_config,
        ctx,
        demand,
        parenless,
        needs,
        None,
        None,
    )
}

/// [`assemble_and_resolve_cross_app_from_program`] for a workspace session
/// (context-server design §6.8 L3/L4): with a [`RowCache`], every file whose
/// projection inputs are all unchanged takes its raw rows from the cache
/// instead of being projected again, and so does the ABI block; what was
/// projected is kept for the next revision. The rows, their order and every
/// step after them are the cold assembly's. `None` is the cold assembly.
/// `trees`: `ctx`'s dependency trees, taken out of it
/// ([`crate::program::resolve::full::ProgramContext::take_dep_bodies`]); each is freed once
/// its file's rows are made.
///
/// [`RowCache`]: super::row_cache::RowCache
#[allow(clippy::too_many_arguments)]
pub(crate) fn assemble_and_resolve_cross_app_from_program_cached(
    inputs: &crate::program::inputs::WorkspaceInputs,
    skip_roots_config: bool,
    ctx: &crate::program::resolve::full::ProgramContext,
    demand: Option<&std::collections::HashSet<crate::program::node::RoutineNodeId>>,
    parenless: &crate::program::resolve::full::ParenlessCalls,
    needs: AssemblyNeeds,
    mut cache: Option<&mut super::row_cache::RowCache>,
    trees: Option<Vec<crate::snapshot::ParsedUnit>>,
) -> Option<(ModelRows, AbiRowIds)> {
    if let Some(c) = cache.as_deref_mut() {
        c.last = super::row_cache::RowCacheStats::default();
    }
    let (mut ws, mut node_of) =
        assemble_l3_workspace_from_program(inputs, ctx, parenless, needs, cache.as_deref_mut())?;
    let abi_rows = {
        let _s = pt::span("l3", "l3.dependency_rows");
        append_dependency_rows(
            &mut ws,
            &mut node_of,
            ctx,
            demand,
            parenless,
            needs,
            cache,
            trees,
        )
    };
    settle_object_rows(&mut ws, &node_of, ctx);
    let row_nodes = RowNodes::build(ctx, &ws, node_of);
    Some((
        finish_resolved(ws, inputs, skip_roots_config, row_nodes, ctx, needs)?,
        abi_rows,
    ))
}

/// One dependency app in a cross-app model's snapshot (engine-switch S7.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyApp {
    /// The app guid as its manifest spells it (the model rows' `app_guid`).
    pub guid: String,
    pub publisher: String,
    pub name: String,
    pub version: String,
    /// Whether the snapshot holds its source (embedded or local).
    pub has_source: bool,
}

/// One dependency the workspace declares `{appGuid, name, minVersion}`, explicit or
/// the implicit Microsoft Application/Platform tier: the d17-relevant subset of a
/// manifest dependency. A missing `version` reads as `"0.0.0.0"`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredDependencyDecl {
    pub app_guid: String,
    pub name: String,
    pub min_version: String,
}

/// Program routine id -> model routine id, for the symbol-only dependency rows of a
/// cross-app model (engine-switch S7.3). Built from the same parsed ABI as the
/// rows; an id two ABI entries share (a collapsed overload) is left out, so a call
/// to it stays a dependency target.
pub type AbiRowIds = HashMap<crate::program::node::RoutineNodeId, String>;

/// Appends the dependency rows to `ws` and each row's program node to `node_of`
/// (#160 §4.6: a symbol-only row's J3 node, a source row's
/// `source_routine_node_id`).
#[allow(clippy::too_many_arguments)]
fn append_dependency_rows(
    ws: &mut ModelEntities,
    node_of: &mut Vec<Option<crate::program::node::RoutineNodeId>>,
    ctx: &crate::program::resolve::full::ProgramContext,
    demand: Option<&std::collections::HashSet<crate::program::node::RoutineNodeId>>,
    parenless: &crate::program::resolve::full::ParenlessCalls,
    needs: AssemblyNeeds,
    mut cache: Option<&mut super::row_cache::RowCache>,
    trees: Option<Vec<crate::snapshot::ParsedUnit>>,
) -> AbiRowIds {
    // The build's dependency trees, when it holds them. An `OnDemand` build
    // that holds none (a session's body-only revision under `--low-mem`)
    // parses only the files whose kept rows or ids miss (below) when it has
    // a row cache, and every file when it has none (nothing is kept to
    // reuse).
    if trees.is_none() && ctx.dep_bodies().is_none() {
        assert!(
            ctx.profile().dependency_bodies == crate::program::profile::DependencyBodies::OnDemand,
            "the cross-app model needs DependencyBodies::Keep"
        );
        if cache.is_none() {
            ctx.ensure_dep_bodies();
        }
    }
    // Each app's trees by path, in the snapshot's file order: the ones handed over, else a
    // handle to each the build holds.
    type Tree = (String, Arc<al_syntax::ir::AlFile>);
    let mut held: Option<Vec<(crate::snapshot::AppId, Vec<Tree>)>> = match trees {
        Some(own) => Some(
            own.into_iter()
                .map(|u| {
                    let files = u.files.into_iter().map(|f| (f.virtual_path, f.file));
                    (u.app, files.collect())
                })
                .collect(),
        ),
        None => ctx.dep_bodies().map(|units| {
            units
                .iter()
                .map(|u| {
                    let files = u.files.iter();
                    let files = files.map(|f| (f.virtual_path.clone(), Arc::clone(&f.file)));
                    (u.app.clone(), files.collect())
                })
                .collect()
        }),
    };
    let snap = &ctx.snap;
    let mut deps: Vec<&crate::snapshot::AppUnit> = snap
        .apps
        .iter()
        .filter(|u| ctx.is_required_dependency(&u.id))
        .collect();
    deps.sort_by(|a, b| a.app_path.cmp(&b.app_path));

    // The ABI block, from the cache when its inputs are unchanged (see
    // `row_cache`'s module doc: its packages cannot change while the cache
    // lives).
    let abi_apps: Vec<(
        String,
        Option<std::path::PathBuf>,
        Option<crate::program::node::AppRef>,
    )> = deps
        .iter()
        .filter(|u| u.source.is_none())
        .map(|u| {
            (
                u.id.guid.clone(),
                u.app_path.clone(),
                ctx.graph().apps.find(&u.id),
            )
        })
        .collect();
    let abi_ids = match cache.as_deref_mut().and_then(|c| {
        c.abi
            .as_ref()
            .filter(|a| a.apps == abi_apps && a.needs == needs)
            .map(|a| (a, &mut c.last))
    }) {
        Some((a, last)) => {
            last.abi_reused = true;
            ws.objects.extend(a.rows.objects.iter().cloned());
            ws.tables.extend(a.rows.tables.iter().cloned());
            ws.routines.extend(a.rows.routines.iter().cloned());
            node_of.extend(a.node_of.iter().cloned());
            a.ids.clone()
        }
        None => {
            let first_object = ws.objects.len();
            let first_table = ws.tables.len();
            let first_routine = ws.routines.len();
            let ids = append_abi_rows(ws, node_of, ctx, &deps, needs);
            if let Some(c) = cache.as_deref_mut() {
                c.abi = Some(super::row_cache::CachedAbi {
                    apps: abi_apps,
                    needs,
                    rows: ModelEntities {
                        objects: ws.objects[first_object..].to_vec(),
                        tables: ws.tables[first_table..].to_vec(),
                        routines: ws.routines[first_routine..].to_vec(),
                    },
                    node_of: node_of[first_routine..].to_vec(),
                    ids: ids.clone(),
                });
            }
            ids
        }
    };

    // Each source-bearing dependency's files, in assembly order (units by
    // package path, files by virtual path), with the tree when the build
    // holds it.
    struct DepFile<'a> {
        virtual_path: &'a String,
        text: &'a crate::source_text::SourceText,
        tree: Option<Arc<al_syntax::ir::AlFile>>,
    }
    let mut units: Vec<(&crate::snapshot::AppUnit, Vec<DepFile<'_>>)> = Vec::new();
    for unit in deps.iter().filter(|u| u.source.is_some()) {
        // The units and files `parse_dep_bodies` would parse.
        let mut files: Vec<DepFile<'_>> = unit
            .source
            .iter()
            .flat_map(|s| s.files.iter())
            .map(|f| DepFile {
                virtual_path: &f.virtual_path,
                text: &f.text,
                tree: None,
            })
            .collect();
        if let Some(held) = &mut held {
            let Some((_, trees)) = held.iter_mut().find(|(app, _)| *app == unit.id) else {
                continue;
            };
            assert_eq!(trees.len(), files.len(), "one tree per file");
            for (f, (path, tree)) in files.iter_mut().zip(std::mem::take(trees)) {
                assert_eq!(*f.virtual_path, path, "the snapshot's file order");
                f.tree = Some(tree);
            }
        }
        files.sort_by(|a, b| a.virtual_path.cmp(b.virtual_path));
        units.push((unit, files));
    }
    // No tree held (`OnDemand`, a body-only revision): parse exactly the
    // files whose kept routine ids or rows miss (the loop below reads a tree
    // only for those), in parallel, from the snapshot's text. The text is the
    // one the snapshot read from the acquired package image, at the stamp the
    // tier and the cache are keyed by; a tree is `al_syntax::parse` of it.
    if held.is_none() {
        let c = cache.as_deref().expect("asserted above");
        let mut need: Vec<(usize, usize)> = Vec::new();
        // Two files under one key (never seen in a package) would update one
        // cache entry in turn: both are parsed, so the loop never depends on
        // the order of those updates.
        let mut keys: HashMap<(crate::program::node::AppRef, &str), usize> = HashMap::new();
        for (unit, files) in &units {
            if let Some(app) = ctx.graph().apps.find(&unit.id) {
                for pf in files {
                    *keys.entry((app, pf.virtual_path.as_str())).or_default() += 1;
                }
            }
        }
        for (ui, (unit, files)) in units.iter().enumerate() {
            let app = ctx.graph().apps.find(&unit.id);
            for (fi, pf) in files.iter().enumerate() {
                let unique = app.is_some_and(|a| keys[&(a, pf.virtual_path.as_str())] == 1);
                let hit = unique
                    && match (app, demand) {
                        (Some(app), Some(d)) => c
                            .kept_dependency_ids(app, pf.virtual_path, pf.text)
                            .is_some_and(|ids| {
                                let population = demanded_population_from_ids(&ids, d);
                                let no_calls =
                                    crate::program::resolve::full::FileBindings::default();
                                let source_unit_id =
                                    format!("dep:{}:{}", unit.id.guid, pf.virtual_path);
                                let inputs = super::row_cache::ProjectionInputs {
                                    text: pf.text,
                                    population: &population,
                                    parenless: parenless
                                        .get(&(app, pf.virtual_path.clone()))
                                        .unwrap_or(&no_calls),
                                    file: ctx.file_ix(app, pf.virtual_path),
                                    needs,
                                    app_guid: &unit.id.guid,
                                    source_unit_id: &source_unit_id,
                                };
                                c.kept_dependency_rows(&(app, pf.virtual_path.clone()), &inputs)
                                    .is_some()
                            }),
                        // No cache key or no demand: projected from the tree.
                        _ => false,
                    };
                if !hit {
                    need.push((ui, fi));
                }
            }
        }
        let parsed: Vec<Arc<al_syntax::ir::AlFile>> = {
            use rayon::prelude::*;
            let _s = pt::span("l3", "l3.dependency_reparse");
            crate::big_stack::big_stack_pool().install(|| {
                need.par_iter()
                    .map(|&(ui, fi)| Arc::new(al_syntax::parse(units[ui].1[fi].text)))
                    .collect()
            })
        };
        let c = cache.as_deref_mut().expect("asserted above");
        c.last.dependency_parsed = need.len();
        for (&(ui, fi), tree) in need.iter().zip(parsed) {
            #[cfg(test)]
            if let Some(p) = c.probe.as_mut() {
                p.push(Arc::downgrade(&tree));
            }
            units[ui].1[fi].tree = Some(tree);
        }
    }
    // The apps no row comes from.
    drop(held);

    let mut seen: std::collections::HashSet<(crate::program::node::AppRef, String)> =
        std::collections::HashSet::new();
    for (unit, files) in units {
        let guid = &unit.id.guid;
        let app = ctx.graph().apps.find(&unit.id);
        // By value: a file's tree goes with its handle, once its rows are made.
        for pf in files {
            // Read only on a miss; an `OnDemand` build parsed exactly those.
            let tree = || {
                pf.tree
                    .as_ref()
                    .expect("the dependency file's tree was parsed for its miss")
            };
            // A session keeps each dependency file's routine ids (a pure
            // function of the app and the parse), so the demanded slice and
            // the rows' nodes are looked up, not hashed again.
            let ids: Option<std::sync::Arc<Vec<Vec<crate::program::node::RoutineNodeId>>>> =
                match (cache.as_deref_mut(), app) {
                    (Some(c), Some(app)) => {
                        Some(c.dependency_ids(app, pf.virtual_path, pf.text, || {
                            dependency_routine_ids(tree(), app)
                        }))
                    }
                    (None, Some(app)) => {
                        Some(std::sync::Arc::new(dependency_routine_ids(tree(), app)))
                    }
                    _ => None,
                };
            // A split subscriber's declarations (`split_decls`) are nodes of
            // their own; the kept ids stay a function of this file alone.
            let ids = ids.map(|ids| {
                let unit = crate::program::split_decls::unit_id(guid, pf.virtual_path);
                match ctx
                    .graph()
                    .workspace_rows
                    .declarations
                    .file_declaration_ids(&ids, &unit)
                {
                    Some(mapped) => std::sync::Arc::new(mapped),
                    None => ids,
                }
            });
            let population = match (demand, &ids) {
                (Some(d), Some(ids)) => demanded_population_from_ids(ids, d),
                _ => whole_file_population(tree()),
            };
            let no_calls = crate::program::resolve::full::FileBindings::default();
            let calls = app
                .and_then(|a| parenless.get(&(a, pf.virtual_path.clone())))
                .unwrap_or(&no_calls);
            let source_unit_id = format!("dep:{guid}:{}", pf.virtual_path);
            let inputs = super::row_cache::ProjectionInputs {
                text: pf.text,
                population: &population,
                parenless: calls,
                file: app.and_then(|a| ctx.file_ix(a, pf.virtual_path)),
                needs,
                app_guid: guid,
                source_unit_id: &source_unit_id,
            };
            // A file the graph has no app for is projected every time (it
            // has no cache key); the cold assembly projects it the same way.
            let key = app.map(|a| (a, pf.virtual_path.clone()));
            let hit = match (cache.as_deref_mut(), &key) {
                (Some(c), Some(k)) => {
                    seen.insert(k.clone());
                    match c.dependency.get(k).filter(|f| f.matches(&inputs)) {
                        Some(f) => {
                            c.last.dependency_reused += 1;
                            let mut rows = f.rows_for(inputs.file);
                            ws.objects.append(&mut rows.objects);
                            ws.tables.append(&mut rows.tables);
                            ws.routines.append(&mut rows.routines);
                            Some(f.positions.clone())
                        }
                        None => None,
                    }
                }
                _ => None,
            };
            let positions = match hit {
                Some(p) => p,
                None => {
                    let cols = Utf16Cols::new(pf.text);
                    let project = |into: &mut ModelEntities| {
                        project_ir(
                            tree(),
                            &population,
                            pf.text,
                            guid,
                            &source_unit_id,
                            &cols,
                            calls,
                            inputs.file,
                            needs,
                            into,
                        )
                    };
                    match (cache.as_deref_mut(), key) {
                        (Some(c), Some(k)) => {
                            let mut rows = ModelEntities {
                                objects: Vec::new(),
                                tables: Vec::new(),
                                routines: Vec::new(),
                            };
                            let positions = project(&mut rows);
                            ws.objects.extend(rows.objects.iter().cloned());
                            ws.tables.extend(rows.tables.iter().cloned());
                            ws.routines.extend(rows.routines.iter().cloned());
                            c.last.dependency_projected += 1;
                            // The kept copy is a clone: exactly sized, where
                            // the projection's push-built rows carry spare
                            // capacity for as long as the session keeps them.
                            c.dependency.insert(
                                k,
                                super::row_cache::CachedFile::new(
                                    &inputs,
                                    rows.clone(),
                                    positions.clone(),
                                ),
                            );
                            drop(rows);
                            positions
                        }
                        // The cold assembly projects straight into the model.
                        _ => project(ws),
                    }
                }
            };
            node_of.extend(
                positions
                    .into_iter()
                    .map(|(oi, ri)| ids.as_ref().map(|ids| ids[oi][ri].clone())),
            );
        }
    }
    if let Some(c) = cache {
        c.dependency.retain(|k, _| seen.contains(k));
        c.dependency_ids.retain(|k, _| seen.contains(k));
    }
    abi_ids
}

/// The symbol-only dependencies' rows, appended to `ws` as one block (objects,
/// tables, routines), each row's ABI node to `node_of`; returns the join from a
/// node to its row.
fn append_abi_rows(
    ws: &mut ModelEntities,
    node_of: &mut Vec<Option<crate::program::node::RoutineNodeId>>,
    ctx: &crate::program::resolve::full::ProgramContext,
    deps: &[&crate::snapshot::AppUnit],
    needs: AssemblyNeeds,
) -> AbiRowIds {
    let mut objects = Vec::new();
    let mut tables = Vec::new();
    let mut routines = Vec::new();
    let mut ids: HashMap<crate::program::node::RoutineNodeId, Option<String>> = HashMap::new();
    for unit in deps.iter().filter(|u| u.source.is_none()) {
        let Some(app) = ctx.graph().apps.find(&unit.id) else {
            continue;
        };
        if let Some(abi) = crate::program::abi_ingest::load_symbol_reference(unit) {
            let p = crate::engine::deps::projection::project_abi_to_index(&abi, &unit.id.guid);
            // `project_abi_to_index` projects one routine per ABI routine, objects
            // and routines in order.
            let node_ids = abi.objects.iter().flat_map(|o| {
                let obj = crate::program::abi_ingest::abi_object_node_id(app, o);
                o.routines
                    .iter()
                    .map(move |r| crate::program::abi_ingest::abi_routine_node_id(&obj, r))
            });
            let mut nodes = node_ids.map(Some).chain(std::iter::repeat(None));
            for row in &p.routines {
                let node_id = nodes.next().flatten();
                if let Some(node_id) = &node_id {
                    ids.entry(node_id.clone())
                        .and_modify(|v| *v = None)
                        .or_insert_with(|| Some(row.id.clone()));
                }
                node_of.push(node_id);
            }
            objects.extend(p.objects);
            tables.extend(p.tables);
            routines.extend(p.routines);
        }
    }
    let first_abi_row = ws.routines.len();
    let first_abi_object = ws.objects.len();
    crate::program::model::abi_rows::append_dep_entities(ws, &objects, &tables, &routines);
    if needs.rules {
        // A symbol-only row has no body in the model, so no rule of its own the
        // engine can see: built, and empty. The missing body is stated from
        // `body_available` (the card's `symbol-only-dependency` gap), not by
        // leaving the rules unbuilt.
        for r in &mut ws.routines[first_abi_row..] {
            r.rule_drafts = Some(Vec::new());
        }
    }
    if needs.card_text {
        // The same for the card text: no source, so none of it is known.
        for r in &mut ws.routines[first_abi_row..] {
            r.card_text = Some(Box::default());
        }
        for o in &mut ws.objects[first_abi_object..] {
            o.run_actions = Some(Vec::new());
        }
    }
    if needs.site_guards {
        // No source, so no site of its own and no guard.
        for r in &mut ws.routines[first_abi_row..] {
            r.site_guards = Some(Box::default());
        }
    }
    ids.into_iter().filter_map(|(k, v)| Some((k, v?))).collect()
}

/// Each routine's id in dependency file `ir_file` of `app`, per object, as the
/// source spells it and the resolver builds a caller's (the owning app, the
/// object's number or folded name): a function of this file alone, before any
/// split (`split_decls::SplitDecls::file_declaration_ids`).
pub(crate) fn dependency_routine_ids(
    ir_file: &al_syntax::ir::AlFile,
    app: crate::program::node::AppRef,
) -> Vec<Vec<crate::program::node::RoutineNodeId>> {
    ir_file
        .objects
        .iter()
        .map(|o| {
            let object = dep_object_node_id(app, o);
            o.routines
                .iter()
                .map(|r| crate::program::sig_fp::source_routine_node_id(object.clone(), r))
                .collect()
        })
        .collect()
}

/// Every object of a dependency file, with only its demanded routines (S8.2),
/// from the file's routine ids ([`dependency_routine_ids`], each split
/// declaration's own, so a demanded declaration brings only itself).
fn demanded_population_from_ids(
    ids: &[Vec<crate::program::node::RoutineNodeId>],
    demand: &std::collections::HashSet<crate::program::node::RoutineNodeId>,
) -> FilePopulation {
    ids.iter()
        .enumerate()
        .map(|(oi, routines)| {
            let kept = routines
                .iter()
                .enumerate()
                .filter(|(_, id)| demand.contains(*id))
                .map(|(ri, _)| ri)
                .collect();
            (oi, kept)
        })
        .collect()
}

/// The program object id of dependency object `o` of `app`, as the resolver
/// builds a caller's (`resolve_file_obligations`): the owning app, the object's
/// number or folded name.
fn dep_object_node_id(
    app: crate::program::node::AppRef,
    o: &al_syntax::ir::ObjectDecl,
) -> crate::program::node::ObjectNodeId {
    use crate::program::node::{ObjKey, ObjectNodeId};
    ObjectNodeId {
        app,
        kind: o.kind,
        key: ObjKey::from_source(o),
    }
}

/// Which files the program-backed assembly projects.
pub enum ProgramFiles<'c> {
    /// Every workspace file, each from the program's parse, in discovery order.
    Selected {
        app_guid: String,
        files: Vec<(&'c str, &'c crate::snapshot::parse::ParsedFile)>,
    },
    /// A workspace file the program did not parse (named): no model.
    Missing(String),
}

/// Select the workspace's file set from `ctx`'s parse. `None` on the
/// fail-closed conditions (no root `app.json` id, a failed `.al` walk).
///
/// Every `.al` file below the root, a nested `app.json` folder's included:
/// alc compiles them into the root app, so they are the root app's objects
/// (ENG-256; the program's parse already held them).
///
/// The list is the command's `WorkspaceInputs` (#160 §4.2.3): the build parsed exactly
/// that set's files, so `Missing` can no longer come from a disk change between
/// two walks; it stays as the guard against a parse that dropped a file.
pub fn select_program_files<'c>(
    inputs: &crate::program::inputs::WorkspaceInputs,
    ctx: &'c crate::program::resolve::full::ProgramContext,
) -> Option<ProgramFiles<'c>> {
    use crate::snapshot::parse::ParsedFile;

    let app_guid = inputs.app_id()?.to_string();
    inputs.al_walk.as_ref().ok()?;
    let by_path: std::collections::HashMap<&str, &ParsedFile> = ctx
        .parsed()
        .iter()
        .flat_map(|u| u.files.iter())
        .map(|f| (f.virtual_path.as_str(), f))
        .collect();
    let mut files = Vec::new();
    for f in &inputs.al_files {
        match by_path.get(f.rel_posix.as_str()) {
            // `virtual_path == rel_posix` (the lookup key): both come from
            // `source_text::discover_al_files`.
            Some(pf) => files.push((pf.virtual_path.as_str(), *pf)),
            None => return Some(ProgramFiles::Missing(f.rel_posix.clone())),
        }
    }
    Some(ProgramFiles::Selected { app_guid, files })
}

fn assemble_l3_workspace_from_program(
    inputs: &crate::program::inputs::WorkspaceInputs,
    ctx: &crate::program::resolve::full::ProgramContext,
    parenless: &crate::program::resolve::full::ParenlessCalls,
    needs: AssemblyNeeds,
    cache: Option<&mut super::row_cache::RowCache>,
) -> Option<(
    ModelEntities,
    Vec<Option<crate::program::node::RoutineNodeId>>,
)> {
    let selected = {
        let _s = pt::span("l3", "l3.select_program_parse");
        select_program_files(inputs, ctx)?
    };
    let (app_guid, files) = match selected {
        ProgramFiles::Selected { app_guid, files } => (app_guid, files),
        // The program parse is the only parse (engine-switch S9.1): a file the
        // disk discovery lists but the program did not parse is an inconsistency
        // between the two discoveries, so the model fails closed rather than
        // falling back to L3's own disk assembly.
        ProgramFiles::Missing(path) => {
            log::warn!("program parse lacks {path}; no model");
            return None;
        }
    };
    if files.is_empty() {
        return None;
    }

    let _s = pt::span("l3", "l3.project_parallel");
    // S2b.4: what exists is what the program engine extracted.
    let population = rows_population(&ctx.graph().workspace_rows);
    // #160 §4.6: a workspace row's node is its physical row's.
    let node_at: HashMap<(&str, u32, u32), &crate::program::node::RoutineNodeId> = ctx
        .graph()
        .workspace_rows
        .routines
        .iter()
        .map(|r| ((r.file.as_str(), r.object_ix, r.routine_ix), &r.node))
        .collect();
    let no_decls = FilePopulation::new();
    let no_calls = crate::program::resolve::full::FileBindings::default();
    // Deterministic order: files sorted by name (the `ws:<name>` unit id order),
    // projected in parallel into private fragments, folded back in that order.
    let mut sorted = files;
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    use rayon::prelude::*;
    type Fragment = (
        ModelEntities,
        Vec<Option<crate::program::node::RoutineNodeId>>,
        // The rows projected now, for the cache (a session's miss only).
        Option<super::row_cache::CachedFile>,
        bool,
    );
    // A session's cache is read in parallel and updated after the fold.
    let kept = cache.as_deref().map(|c| &c.workspace);
    let fragments: Vec<Fragment> = crate::big_stack::big_stack_pool().install(|| {
        sorted
            .par_iter()
            .map(|(fname, pf)| {
                let source_unit_id = format!("ws:{fname}");
                // Every parsed workspace file has its rows recorded; only a file
                // with no declarations has none.
                let pop = population.get(fname).unwrap_or_else(|| {
                    assert!(
                        pf.file.objects.is_empty(),
                        "{fname} declares objects but has no physical rows"
                    );
                    &no_decls
                });
                let calls = parenless
                    .get(&(ctx.primary_app_ref, pf.virtual_path.clone()))
                    .unwrap_or(&no_calls);
                let inputs = super::row_cache::ProjectionInputs {
                    text: &pf.text,
                    population: pop,
                    parenless: calls,
                    file: ctx.file_ix(ctx.primary_app_ref, &pf.virtual_path),
                    needs,
                    app_guid: &app_guid,
                    source_unit_id: &source_unit_id,
                };
                let hit = kept
                    .and_then(|k| k.get(*fname))
                    .filter(|f| f.matches(&inputs));
                let (ws, positions, fresh, reused) = match hit {
                    Some(f) => (f.rows_for(inputs.file), f.positions.clone(), None, true),
                    None => {
                        let cols = Utf16Cols::new(&pf.text);
                        let mut ws = ModelEntities {
                            objects: Vec::new(),
                            tables: Vec::new(),
                            routines: Vec::new(),
                        };
                        let positions = project_ir(
                            &pf.file,
                            pop,
                            &pf.text,
                            &app_guid,
                            &source_unit_id,
                            &cols,
                            calls,
                            inputs.file,
                            needs,
                            &mut ws,
                        );
                        let fresh = kept.map(|_| {
                            super::row_cache::CachedFile::new(
                                &inputs,
                                ws.clone(),
                                positions.clone(),
                            )
                        });
                        (ws, positions, fresh, false)
                    }
                };
                let nodes = positions
                    .into_iter()
                    .map(|(oi, ri)| {
                        let at = (
                            *fname,
                            u32::try_from(oi).expect("object index fits u32"),
                            u32::try_from(ri).expect("routine index fits u32"),
                        );
                        node_at.get(&at).map(|n| (*n).clone())
                    })
                    .collect();
                (ws, nodes, fresh, reused)
            })
            .collect()
    });
    let mut workspace = ModelEntities {
        objects: Vec::new(),
        tables: Vec::new(),
        routines: Vec::new(),
    };
    let mut node_of = Vec::new();
    let mut projected = Vec::new();
    let mut reused_files = 0usize;
    for ((fname, _), (mut frag, nodes, fresh, reused)) in sorted.iter().zip(fragments) {
        workspace.objects.append(&mut frag.objects);
        workspace.tables.append(&mut frag.tables);
        workspace.routines.append(&mut frag.routines);
        node_of.extend(nodes);
        reused_files += usize::from(reused);
        if let Some(f) = fresh {
            projected.push(((*fname).to_string(), f));
        }
    }
    if let Some(c) = cache {
        // Files gone from this revision leave the cache; projected ones
        // replace their entry.
        let present: std::collections::HashSet<&str> = sorted.iter().map(|(n, _)| *n).collect();
        c.workspace.retain(|k, _| present.contains(k.as_str()));
        c.last.workspace_reused = reused_files;
        c.last.workspace_projected = projected.len();
        c.workspace.extend(projected);
    }
    Some((workspace, node_of))
}

/// ENG-1090: a guard that asks a table's own `IsTemporary` ([`OwnIsTemporary`]) proves nothing, and an
/// own `Error` need not stop (alc 18.0.41). An answer speaks of the loaded apps only and names one that
/// is missing in its `limits`.
///
/// [`OwnIsTemporary`]: crate::program::table_event_guard::OwnIsTemporary
fn drop_guards_by_own_names(
    ws: &mut ModelEntities,
    row_nodes: &RowNodes,
    graph: &crate::program::graph::ProgramGraph,
) {
    use crate::program::table_event_guard::OwnIsTemporary;
    use al_syntax::ir::ObjectKind;
    let own_is_temporary = OwnIsTemporary::of(graph);
    // By name and by number, as a record may be declared with either.
    let temporary_tables: std::collections::HashSet<String> = (ws.tables.iter())
        .filter(|t| t.is_temporary)
        .flat_map(|t| [t.name.fold_identifier(), t.table_number.to_string()])
        .collect();
    // A codeunit's `Error` is seen in that codeunit only; a table's also in its extensions and pages.
    // It ends the `exit` guards there too: a row does not say which form its guard has.
    let own_errors: Vec<_> = (graph.routines.iter())
        .filter(|r| r.id.name_lc.eq_fold_identifier("Error"))
        .map(|r| &r.id.object)
        .collect();
    assert_eq!(ws.routines.len(), row_nodes.node_of.len(), "a node per row");
    for (row, node) in ws.routines.iter_mut().zip(&row_nodes.node_of) {
        let object = node.as_ref().map(|n| &n.object);
        let own_error =
            (own_errors.iter()).any(|o| o.kind != ObjectKind::Codeunit || Some(*o) == object);
        // Whether the record `name` of this routine may have a table with an own `IsTemporary`.
        let vars = &row.record_variables;
        let is_own = |name: &str| {
            let mut named = (vars.iter())
                .filter(|v| v.name.eq_fold_identifier(name))
                .peekable();
            named.peek().is_none() && own_is_temporary.may_be_of(None)
                || named.any(|v| own_is_temporary.may_be_of(v.table_name.as_deref()))
        };
        let only_temporary = (vars.iter())
            .filter(|v| v.name.eq_fold_identifier("rec"))
            .filter_map(|v| v.table_name.as_deref())
            .any(|t| temporary_tables.contains(&t.fold_identifier()));
        row.table_event_exits = (row.table_event_exits).settled(is_own("rec"), only_temporary);
        if !own_is_temporary.is_empty()
            && let Some(tree) = &mut row.statement_tree
        {
            std::sync::Arc::make_mut(tree).drop_temporary_exit_guards(&is_own);
        }
        if own_error || row.entry_temp_guard_receiver.as_deref().is_some_and(is_own) {
            row.entry_temp_guard_receiver = None;
        }
    }
}

/// ENG-1178: each `#if` copy of a routine has its own row. Where the copies' access differs, the
/// graph's node says so, and every row gets the widest of them ([`ModelRoutine::widest_access`]):
/// a `local` row alone would promise that all callers are known.
fn widen_access_that_varies(
    ws: &mut ModelEntities,
    row_nodes: &RowNodes,
    graph: &crate::program::graph::ProgramGraph,
) {
    use crate::program::node_extract::Access;
    let mut widest: std::collections::HashMap<_, Option<Option<&'static str>>> =
        (graph.routines.iter())
            .filter(|r| matches!(r.access, Access::Varies(_)))
            .map(|r| (&r.id, None))
            .collect();
    if widest.is_empty() {
        return;
    }
    for (row, node) in ws.routines.iter().zip(&row_nodes.node_of) {
        if let Some(w) = node.as_ref().and_then(|n| widest.get_mut(n)) {
            let own = row.access.written;
            *w = Some(w.map_or(own, |w| RoutineAccess::wider(w, own)));
        }
    }
    for (row, node) in ws.routines.iter_mut().zip(&row_nodes.node_of) {
        if let Some(Some(w)) = node.as_ref().and_then(|n| widest.get(n)) {
            row.access.widest = *w;
        }
    }
}

/// The finishing half shared by the single-app and cross-app entries: resolve,
/// classify roots, read the primary app, and refuse an empty model.
fn finish_resolved(
    mut ws: ModelEntities,
    inputs: &crate::program::inputs::WorkspaceInputs,
    skip_roots_config: bool,
    row_nodes: RowNodes,
    ctx: &crate::program::resolve::full::ProgramContext,
    needs: AssemblyNeeds,
) -> Option<ModelRows> {
    // Measured as a whole (context-server design r4 §12 stage 1): the record
    // and field resolution (`l3.resolve`), the root classification and the
    // primary app.
    let _s = pt::span("l3", "l3.finish_resolved");
    let resolved = {
        drop_guards_by_own_names(&mut ws, &row_nodes, ctx.graph());
        widen_access_that_varies(&mut ws, &row_nodes, ctx.graph());
        resolve(&mut ws, &super::symbol_table::TableScope::of(ctx.graph()));
        // R4-F: classify AST roots, then overlay `<workspace>/roots.config.json`,
        // from the bytes the command's `WorkspaceInputs` read (mirrors al-sem's
        // index.ts: `loadRootsConfig(workspaceRoot)`).
        let roots_config = if skip_roots_config {
            None
        } else {
            inputs.roots_config.as_ref()
        };
        let (root_classifications, overlay_diagnostics) =
            crate::engine::root_classification::compute_root_classifications(&ws, roots_config);
        let roots_config_gaps = roots_config.map_or_else(Vec::new, |file| {
            crate::engine::root_classification::roots_config_gaps(file, &ws, ctx)
        });
        let infra_diagnostics = roots_config_gaps
            .iter()
            .map(|gap| gap.diagnostic())
            .chain(overlay_diagnostics)
            .collect();
        // The primary app's identity from `app.json`. Mirrors al-sem
        // `model.identity.primaryApp`. Never throws — returns None on unreadable /
        // malformed app.json (fail-closed / engine-never-throws).
        let primary_app = read_primary_app(inputs);
        ModelRows {
            workspace: ws,
            root_classifications,
            primary_app,
            infra_diagnostics,
            roots_config_gaps,
            row_nodes,
            table_events: needs.table_events,
            declared_refs: needs.declared_refs,
        }
    };
    // Empty fail-closed model (no objects/routines) → treat as not-analyzable.
    if resolved.workspace.objects.is_empty() && resolved.workspace.routines.is_empty() {
        return None;
    }
    Some(resolved)
}

/// The primary app's identity from the workspace root `app.json`, as the
/// command's `WorkspaceInputs` read it (#160); `run::read_workspace_apps` reads it too.
/// Engine-never-throws: returns `None` on any read/parse failure.
pub(crate) fn read_primary_app(
    inputs: &crate::program::inputs::WorkspaceInputs,
) -> Option<crate::engine::gate::app_attribution::App> {
    let Some(Ok(v)) = &inputs.app_json_value else {
        return None;
    };
    let app_guid = v
        .get("id")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())?;
    let publisher = v
        .get("publisher")
        .and_then(|x| x.as_str())
        .unwrap_or("unknown")
        .to_string();
    let name = v
        .get("name")
        .and_then(|x| x.as_str())
        .unwrap_or("unknown")
        .to_string();
    let version = v
        .get("version")
        .and_then(|x| x.as_str())
        .unwrap_or("0.0.0.0")
        .to_string();
    Some(crate::engine::gate::app_attribution::App {
        app_guid: app_guid.to_string(),
        publisher,
        name,
        version,
    })
}

/// Run the three L3 resolve sub-steps over an assembled workspace IN ORDER:
/// `build_symbol_table → resolve_record_types → merge_extension_fields`.
/// `tableId` is set by record-types and never re-touched by the merge.
///
/// L3-ONLY BOUNDARY (R2.5b Rev 2 #5): the input `ModelEntities`
/// (objects/tables/routines) is an L3-only merged index. Its entity structs carry
/// NO L4/cone/summary field — there is no `summary`, `intraAppCallEdges`,
/// `citedOperationEvidence`, `depOrderIndex`, capability-cone, or typed-edge field
/// anywhere on `ModelObject`/`ModelTable`/`ModelRoutine`. So L4 state CANNOT influence L3:
/// the boundary is enforced by the TYPE, not a runtime strip. In a cross-app model
/// the symbol-only dependency rows likewise come from `project_abi_to_index`, which
/// emits only these structs. DO NOT add an L4 field to these entity structs.
/// NOTHING in `resolve` reads beyond them.
pub fn resolve(workspace: &mut ModelEntities, scope: &super::symbol_table::TableScope) {
    let _s = pt::span("l3", "l3.resolve");
    // The loop below takes `&mut workspace.routines`; the table borrows only
    // `objects`/`tables`, disjoint fields, so that is fine. ENG-194: a table
    // name binds as the program's resolver binds it, seen from the routine's app.
    let symbols = SymbolTable::build_scoped(&workspace.objects, &workspace.tables, scope);

    // Each routine's DECLARING object (#279): an `#if`-split object has two rows
    // under one id, each with its own SourceTable / extends target.
    let declaring = super::declaring::DeclaringObjects::new(&workspace.objects);

    // ENG-99: each object declaration's shared global rows resolved once (pass 1's table id),
    // so the per-routine passes below find them resolved and copy only a row they change.
    super::record_types::share_resolved_globals(&mut workspace.routines, &symbols);
    // ENG-159 (sol): the record built-ins a table of the program declares as a procedure.
    let shadowed = super::recref_alias::ShadowedBuiltins::of(&workspace.routines);
    for routine in &mut workspace.routines {
        let object = declaring.of(routine);
        resolve_routine_record_types(routine, object, &symbols, &shadowed);
    }

    merge_extension_fields(workspace, scope);

    // Engine limits B5: after the merge, so a table extension's FlowField on a
    // dependency table is found.
    super::flow_fields::attach_flow_field_reads(workspace, scope);
}

// ---------------------------------------------------------------------------
// Resolved-projection accessors (StableTableId form) — the test/dump surface.
// ---------------------------------------------------------------------------

/// Project an internal TableId (`${appGuid}/table/${n}`) to its StableTableId
/// (`${appGuid}:Table:${n}`). Mirrors al-sem `toStableTableId`.
pub fn to_stable_table_id(internal: &str) -> String {
    let parts: Vec<&str> = internal.split('/').collect();
    if parts.len() == 3 && parts[1] == "table" {
        format!("{}:Table:{}", parts[0], parts[2])
    } else {
        // Defensive: never panic in the engine. Return as-is (will fail compare).
        internal.to_string()
    }
}

/// The model's rows before its calls exist: what the assembly entries build, and
/// what `program_calls::attach_program_calls` turns into an [`Model`]. A
/// separate type so a model without calls cannot reach a consumer (engine-switch
/// S9.6: until then the calls were optional and a missing one fell back to L3's
/// own resolver).
pub struct ModelRows {
    pub workspace: ModelEntities,
    pub root_classifications: Vec<crate::engine::root_classification::RootClassification>,
    pub primary_app: Option<crate::engine::gate::app_attribution::App>,
    pub infra_diagnostics: Vec<crate::engine::root_classification::InfraDiagnostic>,
    /// What `roots.config.json` says that is not used, each also in `infra_diagnostics`.
    pub roots_config_gaps: Vec<crate::engine::root_classification::RootsConfigGap>,
    /// #160 step 11a (§4.6): the row/node table recorded at assembly. Build-local:
    /// read by the adapter and the event graph, never retained by the model.
    pub row_nodes: RowNodes,
    /// `AssemblyNeeds::table_events`: the attach builds the per-table event
    /// inventory (`ProgramEvents::tables`) only when set.
    pub table_events: bool,
    /// `AssemblyNeeds::declared_refs`: the rows hold each object's declared
    /// references ([`Model::declared_refs_built`]).
    pub declared_refs: bool,
}

/// #160 step 11a (§4.6): each row's node and J2's answer, recorded once at
/// assembly. Indexed by `RoutineIx` = the row's position in
/// `ModelEntities::routines`. Step 11b (C): the caller check and the event
/// graph read `node_of` directly.
#[derive(Debug, Clone, Default)]
pub struct RowNodes {
    /// The true node of each row (per `RoutineIx`).
    pub node_of: Vec<Option<crate::program::node::RoutineNodeId>>,
    /// J2's answer (§4.7, node-filtered by 11b §4.2): node -> the FIRST
    /// non-symbol-only row at the node's surface declaration anchor whose
    /// `node_of` is that node (a `RoutineIx`), for every model-app node with a
    /// surface declaration (J2's full domain; a node with no such row is
    /// absent). The conversion looks up only route targets, a subset.
    pub j2_row: HashMap<crate::program::node::RoutineNodeId, u32>,
}

/// #160 step 11a (§4.10): rows that share a string id, per model, printed with
/// the `rel.*` census lines.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CollisionCensus {
    pub routine_rows: usize,
    pub distinct_ids: usize,
    /// Ids held by more than one row.
    pub collision_groups: usize,
    /// Rows in those groups.
    pub collision_rows: usize,
    /// Groups whose rows all stand for one node (`node_of`) / for several.
    pub groups_one_node: usize,
    pub groups_several_nodes: usize,
    /// Rows in a group, by role.
    pub rows_primary: usize,
    pub rows_dependency_source: usize,
    pub rows_symbol_only: usize,
    /// Groups whose rows do not share one role (#160 step 11b §4.3): the count
    /// the projection's role check makes. Must read 0.
    pub groups_mixed_role: usize,
    /// Groups whose rows all come from one source file (engine limits B2,
    /// per-arm ids): `#if` arms numbered apart by `project_ir`. The other
    /// groups (rows from several files) are numbered apart by the model join
    /// (`join_alternative_declarations`); neither shares a site id.
    pub groups_one_file: usize,
}

impl CollisionCensus {
    /// Print the census as one `[retained-census]` line on stderr, `key=value`
    /// as the bucket lines are (it has no `bucket=`, so no bucket reader sees it).
    pub fn emit(&self) {
        let c = self;
        eprintln!(
            "[retained-census] collision routine_rows={} distinct_ids={} collision_groups={} \
             collision_rows={} groups_one_node={} groups_several_nodes={} rows_primary={} \
             rows_dependency_source={} rows_symbol_only={} groups_mixed_role={} \
             groups_one_file={}",
            c.routine_rows,
            c.distinct_ids,
            c.collision_groups,
            c.collision_rows,
            c.groups_one_node,
            c.groups_several_nodes,
            c.rows_primary,
            c.rows_dependency_source,
            c.rows_symbol_only,
            c.groups_mixed_role,
            c.groups_one_file
        );
    }
}

/// #160 step 11a (§4.10): the collision census of one model.
#[must_use]
pub fn collision_census(ws: &ModelEntities, row_nodes: &RowNodes) -> CollisionCensus {
    let mut by_id: HashMap<&str, Vec<usize>> = HashMap::new();
    for (ri, r) in ws.routines.iter().enumerate() {
        by_id.entry(r.id.as_str()).or_default().push(ri);
    }
    let node = |ri: usize| row_nodes.node_of.get(ri).and_then(Option::as_ref);
    let mut c = CollisionCensus {
        routine_rows: ws.routines.len(),
        distinct_ids: by_id.len(),
        ..CollisionCensus::default()
    };
    for rows in by_id.values().filter(|rows| rows.len() > 1) {
        c.collision_groups += 1;
        c.collision_rows += rows.len();
        if rows
            .iter()
            .all(|&ri| node(ri).is_some() && node(ri) == node(rows[0]))
        {
            c.groups_one_node += 1;
        } else {
            c.groups_several_nodes += 1;
        }
        let unit = |ri: usize| &ws.routines[ri].source_anchor.source_unit_id;
        if rows.iter().all(|&ri| unit(ri) == unit(rows[0])) {
            c.groups_one_file += 1;
        }
        for &ri in rows {
            let unit = &ws.routines[ri].source_anchor.source_unit_id;
            if unit.starts_with("ws:") {
                c.rows_primary += 1;
            } else if unit.starts_with("dep:") {
                c.rows_dependency_source += 1;
            } else {
                c.rows_symbol_only += 1;
            }
        }
    }
    c.groups_mixed_role = super::projection::mixed_role_groups(&ws.routines);
    c
}

impl RowNodes {
    /// The `program.row_nodes` census bucket (#160 §4.13), shallow.
    pub(crate) fn census(&self) -> crate::engine::census::Tally {
        use crate::program::node::RoutineNodeId;
        let mut t = crate::engine::census::Tally::default();
        t.buf::<Option<RoutineNodeId>>(self.node_of.len())
            .buf::<(RoutineNodeId, u32)>(self.j2_row.len());
        t
    }

    /// Record the table at the end of assembly (§4.6-§4.7), from the rows, the
    /// program graph and its `DeclSurface`. `node_of` is each row's node, as the
    /// assembly projected it.
    pub(crate) fn build(
        ctx: &crate::program::resolve::full::ProgramContext,
        ws: &ModelEntities,
        node_of: Vec<Option<crate::program::node::RoutineNodeId>>,
    ) -> Self {
        use crate::program::model::program_calls::model_apps;
        let _s = pt::span("l3", "l3.row_nodes");
        debug_assert_eq!(node_of.len(), ws.routines.len(), "one node slot per row");
        let graph = ctx.graph();
        let primary = ctx.primary_app_ref;
        let surface = ctx.decl_surface();
        let apps = model_apps(graph, primary, ws);
        // J2's anchor map: EVERY non-symbol-only row at each declaration anchor,
        // in row order, keyed by `(app, virtual path, line, col)` (the row's model
        // unit read back: `ws:<path>` or a bare path is the primary app,
        // `dep:<guid>:<path>` that dependency), so a node is looked up without
        // spelling its unit.
        let app_of_guid: HashMap<&str, crate::program::node::AppRef> = apps
            .iter()
            .map(|&a| (graph.apps.resolve(a).guid.as_str(), a))
            .collect();
        let mut rows_at: HashMap<(crate::program::node::AppRef, &str, u32, u32), Vec<u32>> =
            HashMap::new();
        for (ri, r) in ws.routines.iter().enumerate() {
            let a = &r.source_anchor;
            if a.source_unit_id.is_empty() {
                continue;
            }
            let (app, path) = match a.source_unit_id.strip_prefix("dep:") {
                Some(rest) => {
                    let Some((guid, path)) = rest.split_once(':') else {
                        continue;
                    };
                    let Some(&app) = app_of_guid.get(guid) else {
                        continue;
                    };
                    (app, path)
                }
                None => (
                    primary,
                    a.source_unit_id
                        .strip_prefix("ws:")
                        .unwrap_or(&a.source_unit_id),
                ),
            };
            rows_at
                .entry((app, path, a.start_line, a.start_column))
                .or_default()
                .push(u32::try_from(ri).expect("row index fits u32"));
        }
        // J2's domain is every model-app node with a declaration (§4.7); its row
        // is the first at the anchor that IS the node (11b §4.2), so two nodes
        // sharing one anchor never alias.
        let mut j2_row = HashMap::new();
        for n in &graph.routines {
            let id = &n.id;
            if !apps.contains(&id.object.app) {
                continue;
            }
            let Some((meta, path)) = surface.get_with_path(id) else {
                continue;
            };
            let (line, col) = (meta.origin.start.row, meta.origin.start.column);
            if let Some(ri) = rows_at
                .get(&(id.object.app, path, line, col))
                .and_then(|rows| {
                    rows.iter()
                        .copied()
                        .find(|&ri| node_of[ri as usize].as_ref() == Some(id))
                })
            {
                j2_row.insert(id.clone(), ri);
            }
        }
        RowNodes { node_of, j2_row }
    }
}

/// Whether the stored [`ModelRoutine::names_opaque`] can be true to the row: the tree's own answer, or,
/// for a body without a tree, either (ENG-1026: its text decides, which the row does not keep).
fn opaque_flag_fits(r: &ModelRoutine) -> bool {
    let from_row =
        crate::program::body::features::names_opaque(r.statement_tree.as_deref(), r.body_available);
    r.names_opaque == from_row || (from_row && r.statement_tree.is_none())
}

/// ENG-30 (sol r8, r9): every record and FieldRef operation's temp state in an opaque routine is
/// unknown, since a name in it may be the `with` record's (a bare `Insert()` runs on the `with`
/// record, not `Rec`; `A.GetTable(Phys)` may rebind an alias). Every reader goes through
/// [`OpTemp::get`], which already answers `unknown` there, whatever the order of passes; this
/// clearing (run last in `attach_program_calls`) keeps the stored value equal to what readers see,
/// and the invariant checks it (belt and braces). Sound but blunt: an unambiguous
/// temporary receiver outside the `with`, and a platform operation whose temp state comes from
/// table metadata, lose it too; exact with-scope resolution (ENG-143) gives them back.
pub fn clear_opaque_operation_temps(w: &mut ModelEntities) {
    for r in w.routines.iter_mut().filter(|r| r.names_opaque) {
        for op in r
            .record_operations
            .iter_mut()
            .chain(r.field_ref_operations.iter_mut())
        {
            op.temp_state.set(Some(UNKNOWN_TEMP.clone()));
        }
    }
}

/// The invariant over a final model (ENG-30, sol r7 to r9): a routine opaque to names
/// (`features::names_opaque`) has no argument binding with a source, no receiver temp state and
/// no record or FieldRef operation with a known or parameter-dependent temp state, whatever step
/// wrote them.
/// Returns how many opaque routines there are and one line per offending call site or operation.
pub fn opaque_binding_violations(m: &Model) -> (usize, Vec<String>) {
    let mut opaque = 0;
    let mut bad = Vec::new();
    for r in &m.workspace.routines {
        // The stored flag `OpTemp::get` reads must be the tree's own.
        if !opaque_flag_fits(r) {
            bad.push(format!("{}::{} names_opaque is stale", r.object_id, r.name));
        }
    }
    for r in m.workspace.routines.iter().filter(|r| r.names_opaque) {
        opaque += 1;
        for cs in &r.call_sites {
            let bound = cs.argument_bindings.iter().any(|b| {
                b.source_kind.as_str() != "expression"
                    || b.source_variable_name.is_some()
                    || b.source_record_variable_id.is_some()
                    || b.source_parameter_index.is_some()
                    || b.caller_source_parameter_is_var.is_some()
                    || b.source_temp_state.is_some()
            });
            if bound || cs.receiver_temp_state.is_some() {
                bad.push(format!("{}::{} call {}", r.object_id, r.name, cs.id));
            }
        }
        for op in r.record_operations.iter().chain(&r.field_ref_operations) {
            if op
                .temp_state
                .raw()
                .is_some_and(|t| t.kind.as_str() != "unknown")
            {
                bad.push(format!(
                    "{}::{} {} on {}",
                    r.object_id, r.name, op.op, op.record_variable_name
                ));
            }
        }
    }
    (opaque, bad)
}

/// The detector model: the rows, with the program engine's calls and event graph.
pub struct Model {
    pub workspace: ModelEntities,
    /// R4-F root classifications (`model.rootClassifications`): the AST root
    /// classifier overlaid with any `<workspace>/roots.config.json` (unless the
    /// caller skips it). Consumed by the L5 `DetectorContext` (d50/d51) and the
    /// R4-F stable projection.
    pub root_classifications: Vec<crate::engine::root_classification::RootClassification>,
    /// The primary app's identity (`model.identity.primaryApp`): name / publisher /
    /// version read from the workspace `app.json`; `None` if it is unreadable.
    /// Consumed by the html formatter's masthead/title (Stage A3), coverage and
    /// the cross-app base. `Model` is NOT serialized into any golden surface.
    pub primary_app: Option<crate::engine::gate::app_attribution::App>,
    /// Infrastructure diagnostics from the root-classification overlay (e.g.
    /// `kinds-mismatch` warnings from `roots.config.json`). Propagated to the JSON
    /// envelope.
    pub infra_diagnostics: Vec<crate::engine::root_classification::InfraDiagnostic>,
    /// What `roots.config.json` says that is not used, each also in `infra_diagnostics`.
    pub roots_config_gaps: Vec<crate::engine::root_classification::RootsConfigGap>,
    /// al-sem's `workspace.diagnostics` (provider + index rows,
    /// `gate::workspace_diagnostics::compute_workspace_diagnostics`), from the
    /// command's `WorkspaceInputs` and the program build's objectless-file list (#160
    /// §4.2.4). Source (1) of every command's analyzer diagnostics.
    pub workspace_diagnostics: Vec<crate::engine::l5::registry::Diagnostic>,
    /// The program build's dependency-ledger warnings
    /// (`FreshCoverage::dependency_diagnostics`), in ledger order: missing,
    /// older-than-declared, unreadable and unidentified dependency packages. Kept
    /// on the model so every command's analyzer diagnostics carry them, as
    /// `alsem analyze`'s do (#91). Empty for a model built without a program build.
    pub dependency_diagnostics: Vec<crate::engine::l5::registry::Diagnostic>,
    /// ENG-163: the program build could not load a dependency package the
    /// primary app's closure asks for (`FreshCoverage::a_package_not_loaded`), so a
    /// table's field list may lack an extension's fields (`field-list-incomplete`).
    /// `false` for a model built without a program build.
    pub dependency_package_not_loaded: bool,
    /// ENG-753: the apps (lower-case guids) whose `internal` members another
    /// app may call: their manifest names an `internalsVisibleTo` friend, loaded
    /// or not ([`crate::program::build::apps_granting_internals`]). Empty for a
    /// model built without a program build.
    pub friended_apps: std::collections::BTreeSet<String>,
    /// ENG-163: each object's declared references, by its position in
    /// `workspace.objects` ([`Model::declared_of`]). Set once: at attach, when
    /// the view declared `ViewNeeds::declared_refs` (the rows' own
    /// `ModelObject::declared_refs` move here), or later in place, when a
    /// resident revision built without them takes its first `--field` ask
    /// (`WorkspaceSession::declared_index`, under the session's builder lock).
    /// Empty means "not built", never "none": reading it panics.
    pub declared: std::sync::OnceLock<DeclaredIndex>,
    /// ENG-163: the apps whose manifest turns implicit `with` off
    /// (`NoImplicitWith`), lowercase guids: an in-place fill of
    /// [`Model::declared`] settles each object's flags from them, as the
    /// assembly's `mark_no_implicit_with` does.
    pub no_implicit_with_apps: std::sync::Arc<std::collections::HashSet<String>>,
    /// ENG-163 (review sol r12): each app's dependency closure, so a name a
    /// declaration writes binds only an object its app can see. `None` for a
    /// model built without a program build (every app counts).
    pub table_scope: Option<std::sync::Arc<super::symbol_table::TableScope>>,
    /// The program engine's calls, adapted to the model's call shape
    /// (`program_calls::attach_program_calls`).
    pub calls: std::sync::Arc<super::calls::ResolvedCalls>,
    /// The detector event graph built from the program engine's subscription
    /// inventory (engine-switch S4.2), by the same function.
    pub events: std::sync::Arc<super::events::ProgramEvents>,
    /// Per page (model object id) that blocks a user's record operation:
    /// the operations it blocks for certain and those it blocks only while
    /// no runtime `Editable(…)` setter makes it editable (candidates), as
    /// [`crate::program::page_ui::op`] bits. From the program graph by the
    /// function the sited graph reads
    /// ([`crate::program::page_ui::page_ui_blocks`]), so `explain`'s potential
    /// UI surfaces and the sited graph's page lifecycle agree. Empty for a
    /// model built without a program build.
    pub page_ui_blocked: std::collections::BTreeMap<String, crate::program::page_ui::PageUiBlocks>,
}

/// ENG-163: every object's declared references, parallel to
/// `Model::workspace.objects` (`None`: the object declares none).
#[derive(Debug, Clone, Default)]
pub struct DeclaredIndex {
    pub by_object: Vec<Option<Box<ModelDeclaredRefs>>>,
}

impl Model {
    /// Whether [`Model::declared`] holds the declared references.
    #[must_use]
    pub fn declared_filled(&self) -> bool {
        self.declared.get().is_some()
    }

    /// The declared references of `o`, an object of this model's
    /// `workspace.objects`. Panics when the model holds none (a view that
    /// reads them declares `ViewNeeds::declared_refs`; a resident revision
    /// fills them in place first).
    #[must_use]
    pub fn declared_of(&self, o: &ModelObject) -> Option<&ModelDeclaredRefs> {
        let index = self.declared.get().expect(
            "declared references not built: declare ViewNeeds::declared_refs \
             (AssemblyNeeds::declared_refs)",
        );
        let objects = &self.workspace.objects;
        let i = (o as *const ModelObject as usize).wrapping_sub(objects.as_ptr() as usize)
            / std::mem::size_of::<ModelObject>().max(1);
        assert!(
            i < objects.len() && std::ptr::eq(&objects[i], o),
            "declared_of: the object is not this model's"
        );
        index.by_object.get(i).and_then(|d| d.as_deref())
    }

    /// Move each object's declared rows (`ModelObject::declared_refs`, the
    /// assembly's transport) into [`Model::declared`]. The model's rows keep
    /// none, so no reader can see a copy that [`Model::declared`] does not
    /// hold.
    pub fn take_declared_rows(&mut self) {
        let by_object = self
            .workspace
            .objects
            .iter_mut()
            .map(|o| o.declared_refs.take())
            .collect();
        let _ = self.declared.set(DeclaredIndex { by_object });
    }
}

impl Model {
    /// Whether the page with model object id `page` blocks a user's record
    /// operation `op` (a [`crate::program::page_ui::op`] bit) for certain.
    #[must_use]
    pub fn page_blocks(&self, page: &str, op: u8) -> bool {
        self.page_ui_blocked.get(page).is_some_and(|b| b.blocks(op))
    }

    /// Whether the page with model object id `page` blocks operation `op`
    /// only as a candidate: it declares `Editable = false` and code may make
    /// it editable at runtime (output validation r3 L3: `explain` marks it
    /// `(may be read-only at runtime)`).
    #[must_use]
    pub fn page_may_be_read_only(&self, page: &str, op: u8) -> bool {
        self.page_ui_blocked
            .get(page)
            .is_some_and(|b| b.candidate & op != 0)
    }
}

// ---------------------------------------------------------------------------
// Serde projection — the golden-shaped L3 record-type projection (matches
// `scripts/r2a-l3-projection.ts` / `*.l3rt.golden.json` EXACTLY).
//
// ALLOWLIST: only the record-type surface. Every field is built key-by-key, so
// later-gate fields (callGraph/eventGraph/coverage/typedEdges/resourceId/
// argumentBindings upgrades) cannot leak through. `tableId` is OMITTED when
// unresolved (serde `skip_serializing_if`), matching al-sem (never guessed).
// ---------------------------------------------------------------------------

/// A resolved record VARIABLE: lowercased name + resolved StableTableId (omitted
/// when unresolved).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct PRecordVariable {
    pub name: String,
    #[serde(rename = "tableId", skip_serializing_if = "Option::is_none")]
    pub table_id: Option<String>,
}

/// A resolved record OPERATION keyed by operationId.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct PRecordOperation {
    #[serde(rename = "operationId")]
    pub operation_id: String,
    pub op: String,
    #[serde(rename = "recordVariableName")]
    pub record_variable_name: String,
    #[serde(rename = "tableId", skip_serializing_if = "Option::is_none")]
    pub table_id: Option<String>,
}

/// Per-routine record-type resolution surface, keyed by StableRoutineId.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct PRoutineRecordTypes {
    #[serde(rename = "stableRoutineId")]
    pub stable_routine_id: String,
    pub name: String,
    #[serde(rename = "objectType")]
    pub object_type: String,
    #[serde(rename = "recordVariables")]
    pub record_variables: Vec<PRecordVariable>,
    #[serde(rename = "recordOperations")]
    pub record_operations: Vec<PRecordOperation>,
}

/// One MERGED field (post `merge_extension_fields`) in stable id form.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct PMergedField {
    #[serde(rename = "fieldNumber")]
    pub field_number: i64,
    pub name: String,
    #[serde(rename = "dataType")]
    pub data_type: String,
    #[serde(rename = "fieldClass")]
    pub field_class: String,
    #[serde(rename = "declaringObjectId")]
    pub declaring_object_id: String,
}

/// A Table with its MERGED field set (base + TableExtension fields).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct PTableRecordTypes {
    #[serde(rename = "stableTableId")]
    pub stable_table_id: String,
    pub name: String,
    pub fields: Vec<PMergedField>,
}

/// The full L3 record-type projection — the golden document shape.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct RecordTypeProjection {
    pub tables: Vec<PTableRecordTypes>,
    pub routines: Vec<PRoutineRecordTypes>,
}

impl Model {
    /// Project the resolved workspace to the golden-shaped L3 record-type
    /// projection. Tables sorted by StableTableId; routines by StableRoutineId;
    /// record vars by (name, tableId); record ops by operationId; fields by
    /// (fieldNumber, name) — matching `scripts/r2a-l3-projection.ts`.
    pub fn project(&self) -> RecordTypeProjection {
        let mut tables: Vec<PTableRecordTypes> = self
            .workspace
            .tables
            .iter()
            .map(|t| {
                let mut fields: Vec<PMergedField> = t
                    .fields
                    .iter()
                    .map(|f| PMergedField {
                        field_number: f.field_number,
                        name: f.name.clone(),
                        data_type: f.data_type.clone(),
                        field_class: f.field_class.clone(),
                        declaring_object_id: to_stable_object_id(&f.declaring_object_id),
                    })
                    .collect();
                fields.sort_by(|a, b| {
                    a.field_number
                        .cmp(&b.field_number)
                        .then_with(|| a.name.cmp(&b.name))
                });
                PTableRecordTypes {
                    stable_table_id: to_stable_table_id(&t.id),
                    name: t.name.clone(),
                    fields,
                }
            })
            .collect();
        tables.sort_by(|a, b| a.stable_table_id.cmp(&b.stable_table_id));

        let mut routines: Vec<PRoutineRecordTypes> = self
            .workspace
            .routines
            .iter()
            .map(|r| {
                let mut record_variables: Vec<PRecordVariable> = r
                    .record_variables
                    .iter()
                    .map(|v| PRecordVariable {
                        name: v.name.fold_identifier(),
                        table_id: v.table_id.as_deref().map(to_stable_table_id),
                    })
                    .collect();
                record_variables.sort_by(|a, b| {
                    a.name.cmp(&b.name).then_with(|| {
                        a.table_id
                            .clone()
                            .unwrap_or_default()
                            .cmp(&b.table_id.clone().unwrap_or_default())
                    })
                });

                let mut record_operations: Vec<PRecordOperation> = r
                    .record_operations
                    .iter()
                    .map(|op| PRecordOperation {
                        operation_id: op.id.clone(),
                        op: op.op.clone(),
                        record_variable_name: op.record_variable_name.fold_identifier(),
                        table_id: op.table_id.as_deref().map(to_stable_table_id),
                    })
                    .collect();
                record_operations.sort_by(|a, b| a.operation_id.cmp(&b.operation_id));

                PRoutineRecordTypes {
                    stable_routine_id: r.stable_routine_id.clone(),
                    name: r.name.clone(),
                    object_type: r.object_type.clone(),
                    record_variables,
                    record_operations,
                }
            })
            .collect();
        routines.sort_by(|a, b| a.stable_routine_id.cmp(&b.stable_routine_id));

        RecordTypeProjection { tables, routines }
    }
}

/// A merged field projected for comparison (StableObjectId declaring provenance).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectedField {
    pub field_number: i64,
    pub name: String,
    pub data_type: String,
    pub field_class: String,
    pub declaring_object_id: String,
}

/// A routine view exposing resolved record var / op StableTableIds by name.
pub struct RoutineView<'a> {
    routine: &'a ModelRoutine,
}

impl Model {
    /// Find a routine by name (first match in assembled order).
    pub fn routine_by_name(&self, name: &str) -> Option<RoutineView<'_>> {
        self.workspace
            .routines
            .iter()
            .find(|r| r.name == name)
            .map(|routine| RoutineView { routine })
    }

    /// Find a table by name (case-insensitive, LAST-wins). A test lookup: the
    /// model's own resolution binds a name as seen from the referencing app
    /// (ENG-194, `SymbolTable::table_by_name_from`), which this does not.
    pub fn table_by_name(&self, name: &str) -> Option<TableView<'_>> {
        let want = name.fold_identifier();
        let mut found = None;
        for t in &self.workspace.tables {
            if t.name.fold_identifier() == want {
                found = Some(t); // LAST-wins
            }
        }
        found.map(|table| TableView { table })
    }
}

impl RoutineView<'_> {
    /// Resolved StableTableId for the named record variable, or None if unresolved
    /// / absent.
    pub fn record_var_table_id(&self, name: &str) -> Option<String> {
        let want = name.fold_identifier();
        self.routine
            .record_variables
            .iter()
            .find(|v| v.name.fold_identifier() == want)
            .and_then(|v| v.table_id.as_deref().map(to_stable_table_id))
    }

    pub fn record_var_count(&self) -> usize {
        self.routine.record_variables.len()
    }

    /// The `scope` (`"local"` | `"parameter"` | `"global"`) of the named record
    /// variable, or None if absent / unset. Test-facing accessor for the Task 3
    /// global-promotion path.
    pub fn record_var_scope(&self, name: &str) -> Option<String> {
        let want = name.fold_identifier();
        self.routine
            .record_variables
            .iter()
            .find(|v| v.name.fold_identifier() == want)
            .and_then(|v| v.scope.map(|s| s.to_string()))
    }

    /// The resolved `temp_state` Known value of the named record variable, or None
    /// if the var is absent or its temp_state is not `known`.
    pub fn record_var_temp_known(&self, name: &str) -> Option<bool> {
        let want = name.fold_identifier();
        self.routine
            .record_variables
            .iter()
            .find(|v| v.name.fold_identifier() == want)
            .and_then(|v| v.temp_state_known_value())
    }

    /// The resolved `temp_state` Known value of the FIRST record OP on the named
    /// record variable, or None if absent / not `known`. Test-facing accessor for
    /// the Task 3 member-var op temp_state backfill. Returns the FIRST matching op's
    /// state (walk order) — sufficient for the single-op-per-var test fixtures.
    pub fn first_record_op_temp_known(&self, var_name: &str) -> Option<bool> {
        let want = var_name.fold_identifier();
        self.routine
            .record_operations
            .iter()
            .find(|op| op.record_variable_name.fold_identifier() == want)
            .and_then(|op| op.temp_state.get(self.routine))
            .and_then(|ts| if ts.kind == "known" { ts.value } else { None })
    }

    /// All record ops in walk order as `(op, recordVariableName, Option<StableTableId>)`.
    pub fn record_ops(&self) -> Vec<(String, String, Option<String>)> {
        self.routine
            .record_operations
            .iter()
            .map(|op| {
                (
                    op.op.clone(),
                    op.record_variable_name.clone(),
                    op.table_id.as_deref().map(to_stable_table_id),
                )
            })
            .collect()
    }
}

/// A table view exposing the merged fields (StableObjectId provenance).
pub struct TableView<'a> {
    table: &'a ModelTable,
}

impl TableView<'_> {
    pub fn stable_table_id(&self) -> String {
        to_stable_table_id(&self.table.id)
    }

    /// True when the table is declared `TableType = Temporary` (Task 4 Part A).
    pub fn is_temporary(&self) -> bool {
        self.table.is_temporary
    }

    /// Merged fields in stored order, declaringObjectId projected to StableObjectId.
    pub fn merged_fields(&self) -> Vec<ProjectedField> {
        self.table
            .fields
            .iter()
            .map(|f| ProjectedField {
                field_number: f.field_number,
                name: f.name.clone(),
                data_type: f.data_type.clone(),
                field_class: f.field_class.clone(),
                declaring_object_id: to_stable_object_id(&f.declaring_object_id),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ENG-741: members and captions take the list every `#if` arm agrees on;
    /// arms that differ, an arm not known (`None`), or no arm give `None` (not
    /// known), never one arm's; a known empty list stays `Some([])`.
    /// Captions split at every `,`, each trimmed.
    #[test]
    fn option_lists_take_the_arm_every_build_agrees_on() {
        let s = |v: &[&str]| -> Vec<String> { v.iter().map(|x| x.to_string()).collect() };
        let ab = Some(s(&["A", "B"]));
        assert_eq!(one_known(std::slice::from_ref(&ab)), ab);
        assert_eq!(one_known(&[ab.clone(), ab.clone()]), ab);
        assert_eq!(one_known(&[ab.clone(), Some(s(&["A", "B", "C"]))]), None);
        assert_eq!(one_known(&[ab.clone(), None]), None, "an arm not known");
        assert_eq!(one_known(&[None, ab.clone()]), None, "the first not known");
        assert_eq!(one_known::<Vec<String>>(&[]), None);
        assert_eq!(one_known(&[Some(s(&[]))]), Some(s(&[])));
        assert_eq!(
            split_option_captions(" ,Alpha, Beta"),
            s(&["", "Alpha", "Beta"])
        );
        assert!(split_option_captions("").is_empty());
    }

    /// ENG-741: a symbol enum and a symbol enum extension targeting it
    /// (`TargetObject`, read by the BARE loop) give the union, base first; an
    /// extension of another enum adds nothing; an extension whose target was
    /// not read makes every enum's set not known. Built through the real
    /// symbol path (parse, projection, `dep_object_to_l3`).
    ///
    /// Proposed DISCRIMINATIONS: the BARE loop not setting
    /// `extends_target_name` -> the union is `None` (the first assert); the
    /// `?` on an unread target replaced by `continue` -> the last assert fails.
    #[test]
    fn enum_value_set_is_the_enum_and_its_extensions() {
        let objects = |json: &str| -> Vec<ModelObject> {
            let abi = crate::engine::deps::symbol_reference::parse_symbol_reference(json);
            crate::engine::deps::projection::project_abi_to_index(
                &abi,
                "11111111-2222-3333-4444-555555555555",
            )
            .objects
            .iter()
            .map(crate::program::model::abi_rows::dep_object_to_l3)
            .collect()
        };
        let base = r#""EnumTypes":[{"Id":1,"Name":"Kind","Values":[{"Name":"A"},{"Name":"B","Ordinal":1}]},{"Id":2,"Name":"Other","Values":[{"Name":"Z"}]}]"#;
        let names = |set: Option<Vec<&ModelEnumValue>>| -> Option<Vec<String>> {
            set.map(|vs| vs.iter().map(|v| v.name.clone()).collect())
        };
        let with_ext = objects(&format!(
            r#"{{{base},"EnumExtensionTypes":[{{"Id":3,"Name":"Kind Ext","TargetObject":"Kind","Values":[{{"Name":"C","Ordinal":50000}}]}},{{"Id":4,"Name":"Other Ext","TargetObject":"Other","Values":[{{"Name":"Y","Ordinal":9}}]}}]}}"#
        ));
        let s = |v: &[&str]| Some(v.iter().map(|x| x.to_string()).collect::<Vec<_>>());
        assert_eq!(
            names(enum_value_set(&with_ext, "kind")),
            s(&["A", "B", "C"])
        );
        assert_eq!(names(enum_value_set(&with_ext, "Other")), s(&["Z", "Y"]));
        assert_eq!(names(enum_value_set(&with_ext, "Missing")), None);
        let unread = objects(&format!(
            r#"{{{base},"EnumExtensionTypes":[{{"Id":3,"Name":"Kind Ext","Values":[{{"Name":"C","Ordinal":50000}}]}}]}}"#
        ));
        assert_eq!(names(enum_value_set(&unread, "Kind")), None);
    }

    /// ENG-163 speed fix: the declared-reference pass and the lowerer read the
    /// same text with one object walk, so they match object by object; a pass
    /// that found an object the lowerer lacks, or one at another byte, is a
    /// loud error, never a silent drop of that object's references. Stated
    /// precondition: the mismatches are made by hand.
    #[test]
    fn declared_refs_match_the_lowered_objects_or_fail_loudly() {
        let src = "table 50100 T { }\npage 50101 P { SourceTable = T; }\n";
        let ir_file = al_syntax::parse(src);
        let found = al_syntax::declared_refs(src);
        assert_eq!(
            match_declared_refs(&ir_file, found.clone()).map(|v| v.len()),
            Ok(2),
            "the same text: every object matches"
        );
        let mut fewer = found.clone();
        fewer.pop();
        let e = match_declared_refs(&ir_file, fewer).unwrap_err();
        assert!(e.contains("2 objects") && e.contains("pass 1"), "{e}");
        let mut moved = found;
        moved[1].start += 1;
        let e = match_declared_refs(&ir_file, moved).unwrap_err();
        assert!(e.contains("\"P\"") && e.contains("no match"), "{e}");
    }

    fn var(name: &str, ty: &str, scope: &str) -> ModelVariable {
        ModelVariable {
            name: name.to_string(),
            declared_type: ty.to_string(),
            is_parameter: scope == "parameter",
            parameter_index: None,
            initializer: None,
            scope: Some(scope.to_string()),
            fixed_local: None,
        }
    }

    fn names(v: &RoutineVariables) -> Vec<&str> {
        v.iter().map(|x| x.name.as_str()).collect()
    }

    /// L-3: the shared form must yield params → locals → globals, with any global
    /// the routine's own params/locals shadow dropped — the flat list `ir_variables`
    /// used to materialize per routine.
    #[test]
    fn routine_variables_yields_own_then_unshadowed_globals() {
        let globals: Arc<[ModelVariable]> = Arc::from(vec![
            var("ga", "Integer", "global"),
            var("shadowed", "Integer", "global"),
            var("gb", "Text", "global"),
        ]);

        // No shadowing: every global is visible, after the routine's own vars.
        let plain = RoutineVariables::new(
            vec![var("p", "Integer", "parameter"), var("l", "Text", "local")],
            Arc::clone(&globals),
        );
        assert_eq!(names(&plain), ["p", "l", "ga", "shadowed", "gb"]);

        // A local of the same lowercased name hides exactly that one global, and the
        // survivors keep their relative order.
        let shadowing = RoutineVariables::new(
            vec![
                var("p", "Integer", "parameter"),
                var("shadowed", "Code[20]", "local"),
            ],
            Arc::clone(&globals),
        );
        assert_eq!(names(&shadowing), ["p", "shadowed", "ga", "gb"]);
        assert_eq!(
            shadowing
                .iter()
                .find(|v| v.name == "shadowed")
                .unwrap()
                .declared_type,
            "Code[20]",
            "the routine's OWN declaration must win, not the object global's",
        );

        // Degenerate shapes: no globals, and no own vars.
        assert_eq!(
            names(&RoutineVariables::from_own(vec![var(
                "only", "Integer", "local"
            )])),
            ["only"]
        );
        assert_eq!(
            names(&RoutineVariables::new(Vec::new(), Arc::clone(&globals))),
            ["ga", "shadowed", "gb"]
        );
        assert!(names(&RoutineVariables::default()).is_empty());
    }

    /// The globals are SHARED, not copied: two routines of the same object hold the
    /// same allocation. This is the whole point of the representation.
    #[test]
    fn routine_variables_share_one_global_allocation() {
        let globals: Arc<[ModelVariable]> = Arc::from(vec![var("g", "Integer", "global")]);
        let a = RoutineVariables::new(vec![var("x", "Integer", "local")], Arc::clone(&globals));
        let b = RoutineVariables::new(vec![var("y", "Integer", "local")], Arc::clone(&globals));
        assert!(
            std::ptr::eq(
                a.iter().find(|v| v.name == "g").unwrap(),
                b.iter().find(|v| v.name == "g").unwrap(),
            ),
            "sibling routines must see the SAME global element, not per-routine copies",
        );
    }

    /// Duplicate object globals (the `#if`/`#else` shape — the IR carries both
    /// branches) are deduped first-wins ONCE, at the object level.
    ///
    /// ⟨task-5-review.md finding F3⟩ The prior version of this test asserted
    /// name-uniqueness over `tests/fixtures/props`, whose only routine-bearing
    /// object declares exactly one global and one routine — three distinct names,
    /// so the `seen.insert` assertion was unfalsifiable there: it passed whether or
    /// not `ir_object_globals`'s dedup existed at all. It also attributed its
    /// coverage to the `#if`/`#else` shape while no `#if` fixture existed anywhere
    /// in the repo (`grep -rl "#if" tests/ --include=*.al` returned zero files).
    /// This version hand-states the precondition: a REAL `#if`/`#else` global
    /// declaration (the lowerer never evaluates the condition — see
    /// `is_preproc_wrapper`'s module doc in `crates/al-syntax/src/lower/mod.rs` —
    /// so both branches are always collected into `ObjectDecl::globals`), run
    /// through the real dedup via full assembly, asserting both that the
    /// duplicate collapses to ONE entry and that the FIRST branch's declared type
    /// is the one that survives.
    #[test]
    fn object_globals_are_deduped_first_wins() {
        let src = r#"
codeunit 50816 "T5 F3 Dedup"
{
    var
#if T5F3COND
        MyGlobal: Integer;
#else
        MyGlobal: Text;
#endif

    procedure DoIt()
    begin
    end;
}
"#;
        let files = vec![("src/T5F3Dedup.al".to_string(), src.to_string())];
        let resolved =
            crate::program::model::program_calls::assemble_and_resolve_inline_program_default(
                &files,
                "66666666-0000-0000-0000-0000000cp5f3",
            );
        let routine = resolved
            .workspace
            .routines
            .iter()
            .find(|r| r.name.eq_fold_identifier("DoIt"))
            .expect("fixture precondition: the DoIt procedure");

        let globals: Vec<&ModelVariable> = routine
            .variables
            .iter()
            .filter(|v| v.name == "myglobal")
            .collect();
        assert_eq!(
            globals.len(),
            1,
            "the #if/#else branches must collapse to ONE `myglobal` entry, not two \
             (got {globals:?})"
        );
        assert_eq!(
            globals[0].declared_type, "Integer",
            "first-wins: the #if branch's `Integer` must survive over the #else \
             branch's `Text`"
        );
    }

    // Task 2 (BCQuality wave): `SingleInstance` (Codeunit) + the Page write-surface
    // booleans (`Editable`/`InsertAllowed`/`ModifyAllowed`/`DeleteAllowed`) forward
    // onto `ModelObject`, plus the object decl's own `source_anchor` — substrate for
    // d57/d64. Fixture: `tests/fixtures/props/`.
    #[test]
    fn object_property_forwards_single_instance_and_page_write_surface() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/props");
        let resolved = crate::program::model::program_calls::assemble_and_resolve_workspace_with_program_calls(&dir).expect("assemble");
        let cu = resolved
            .workspace
            .objects
            .iter()
            .find(|o| o.name == "Si")
            .unwrap();
        assert_eq!(cu.single_instance, Some(true));
        let pg = resolved
            .workspace
            .objects
            .iter()
            .find(|o| o.name == "Api")
            .unwrap();
        assert_eq!(pg.editable, Some(false));
        assert_eq!(pg.insert_allowed, Some(false));
        assert_eq!(pg.modify_allowed, None);
        assert_eq!(pg.delete_allowed, None);
        assert!(
            pg.source_anchor.is_some(),
            "native objects carry their decl anchor"
        );
    }

    /// Engine limits B2 (third review): an object property only some builds
    /// write is not read as definite. A page permission in one `#if` arm is
    /// not known (`None`: d39/d64 read `Some(false)` as "cannot modify"), and
    /// an `InherentCommitBehavior` in one arm is marked conditional, so a
    /// routine's return summary reads it as `conditional`, never a definite
    /// `ignore`. Each control is written in every build.
    #[test]
    fn a_property_only_some_builds_write_is_not_definite() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("src")).unwrap();
        std::fs::write(
            t.path().join("app.json"),
            r#"{"id":"b2b2b2b2-0000-4000-8000-0000000000c3","name":"B2P","publisher":"t","version":"1.0.0.0","dependencies":[],"preprocessorSymbols":["CLEAN99"]}"#,
        )
        .unwrap();
        std::fs::write(
            t.path().join("src/p.al"),
            "table 50100 T { fields { field(1; \"No.\"; Integer) { } } }\n\
             page 50101 Armed\n{\n    SourceTable = T;\n#if CLEAN99\n    ModifyAllowed = false;\n#endif\n    Editable = false;\n}\n\
             codeunit 50102 IcbArm\n{\n#if CLEAN99\n    InherentCommitBehavior = Ignore;\n#endif\n    procedure P()\n    begin\n        Commit();\n    end;\n}\n\
             codeunit 50103 IcbAll\n{\n    InherentCommitBehavior = Ignore;\n    procedure P()\n    begin\n        Commit();\n    end;\n}\n",
        )
        .unwrap();
        let resolved =
            crate::program::model::program_calls::assemble_and_resolve_workspace_with_program_calls(
                t.path(),
            )
            .expect("assemble");
        let obj = |name: &str| {
            resolved
                .workspace
                .objects
                .iter()
                .find(|o| o.name == name)
                .unwrap()
        };
        let pg = obj("Armed");
        assert_eq!(pg.modify_allowed, None);
        assert_eq!(pg.editable, Some(false));
        assert!(obj("IcbArm").inherent_commit_behavior_conditional);
        assert!(!obj("IcbAll").inherent_commit_behavior_conditional);
        let summaries = crate::engine::return_summary::compute_return_summaries(
            &resolved.workspace.routines,
            Some(resolved.workspace.objects.as_slice()),
        );
        let cb = |object: &str| {
            let o = obj(object);
            let r = resolved
                .workspace
                .routines
                .iter()
                .find(|r| r.object_id == o.id)
                .unwrap();
            summaries[&r.id].commit_behavior
        };
        assert_eq!(cb("IcbArm"), "conditional");
        assert_eq!(cb("IcbAll"), "ignore");
    }

    /// Engine limits B2 (wave 2 final review, follow-up 2): the site-block
    /// overflow check holds in release. Stated by assignment: a largest site
    /// number of 99,999 fits the 100,000-wide blocks; 100,000 widens every
    /// block to 1,000,000 (each file's numbers stay inside its block: no two
    /// files' blocks overlap); a width that leaves fewer blocks than files is
    /// `None` (the caller keeps the shared ids and logs an error).
    #[test]
    fn site_blocks_widen_past_a_full_block() {
        let units = ["ws:src/a.al", "ws:src/b.al"];
        let fits = file_site_blocks(&units, SITE_BLOCK - 1).expect("fits");
        assert!(
            fits.values()
                .all(|&b| b % SITE_BLOCK == 0 && b >= SITE_BLOCK)
        );
        let wide = file_site_blocks(&units, SITE_BLOCK).expect("widened");
        let mut starts: Vec<u32> = wide.values().copied().collect();
        starts.sort_unstable();
        assert!(starts.iter().all(|&b| b % (10 * SITE_BLOCK) == 0 && b > 0));
        assert!(
            starts[1] - starts[0] >= 10 * SITE_BLOCK,
            "the blocks do not overlap: {starts:?}"
        );
        let many: Vec<String> = (0..5).map(|i| format!("ws:src/{i}.al")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert!(
            file_site_blocks(&many, 1_000_000_000).is_none(),
            "one block of 10^10 > u32: no room"
        );
    }

    /// Engine limits B2, wave 2 final review: declarations of one id in two
    /// FILES (`#if A` in `a.al`, `#if not A` in `b.al`) are alternative
    /// builds, joined at the model level (`join_alternative_declarations`).
    /// Stated: `a.al`'s `Cu` carries `InherentCommitBehavior = Ignore` and
    /// `P`'s `[TryFunction]`, and its `Q` always raises; `b.al`'s carries
    /// neither and its `Q` returns. `BothCu` carries them in both files (the
    /// control), `Once` is declared once. An attribute `b.al` lacks is marked
    /// `another_declaration_lacks` on the row that has it (never
    /// `conditional`: its own builds all have it); a summary value the rows disagree on is
    /// `unknown`/`conditional` (`compute_return_summaries`: the last row's
    /// alone before). Each object row keeps its own properties (#279).
    #[test]
    fn declarations_in_two_files_are_alternatives() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("src")).unwrap();
        std::fs::write(
            t.path().join("app.json"),
            r#"{"id":"b2b2b2b2-0000-4000-8000-0000000000f8","name":"B2J","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
        )
        .unwrap();
        let cu = |props: &str, attr: &str, q: &str| {
            format!(
                "codeunit 50112 Cu\n{{\n{props}{attr}    procedure P()\n    begin\n        Error('x');\n    end;\n\n    procedure Q()\n    begin\n{q}    end;\n}}\n"
            )
        };
        let both = "codeunit 50113 BothCu\n{\n    InherentCommitBehavior = Ignore;\n    [TryFunction]\n    procedure P()\n    begin\n        Error('x');\n    end;\n}\n";
        let a = format!(
            "#if A\n{}{}#endif\n",
            cu(
                "    InherentCommitBehavior = Ignore;\n",
                "    [TryFunction]\n",
                "        Error('x');\n"
            ),
            both
        );
        let b = format!(
            "#if not A\n{}{}#endif\n",
            cu("", "", "        Commit();\n"),
            both
        );
        std::fs::write(t.path().join("src/a.al"), a).unwrap();
        std::fs::write(t.path().join("src/b.al"), b).unwrap();
        std::fs::write(
            t.path().join("src/t.al"),
            "codeunit 50114 Once\n{\n    [TryFunction]\n    procedure P()\n    begin\n        Error('x');\n    end;\n}\n",
        )
        .unwrap();
        let resolved =
            crate::program::model::program_calls::assemble_and_resolve_workspace_with_program_calls(
                t.path(),
            )
            .expect("assemble");
        let objs = |name: &str| -> Vec<&ModelObject> {
            let v: Vec<_> = resolved
                .workspace
                .objects
                .iter()
                .filter(|o| o.name == name)
                .collect();
            assert!(!v.is_empty(), "{name}");
            v
        };
        let icb: Vec<Option<&str>> = objs("Cu")
            .iter()
            .map(|o| o.inherent_commit_behavior.as_deref())
            .collect();
        assert_eq!(icb, [Some("ignore"), None], "each row its own (#279)");
        let rows = |object: &str| -> Vec<&ModelRoutine> {
            let ids: Vec<&str> = objs(object).iter().map(|o| o.id.as_str()).collect();
            resolved
                .workspace
                .routines
                .iter()
                .filter(|r| ids.contains(&r.object_id.as_str()))
                .collect()
        };
        let try_fn = |r: &ModelRoutine| {
            r.attributes_parsed
                .iter()
                .find(|a| a.name.eq_fold_identifier("TryFunction"))
                .map(|a| {
                    assert!(!a.conditional, "each row's own builds all have it");
                    a.another_declaration_lacks
                })
        };
        let named = |object: &str, name: &str| -> Vec<&ModelRoutine> {
            rows(object)
                .into_iter()
                .filter(|r| r.name == name)
                .collect()
        };
        let p_rows = named("Cu", "P");
        assert_eq!(p_rows.len(), 2, "precondition: one row per file");
        assert_eq!(try_fn(p_rows[0]), Some(true), "a.al's row");
        assert_eq!(try_fn(p_rows[1]), None, "b.al's row has none");
        for r in rows("BothCu") {
            assert_eq!(try_fn(r), Some(false), "control: both rows carry it");
        }
        let summaries = crate::engine::return_summary::compute_return_summaries(
            &resolved.workspace.routines,
            Some(resolved.workspace.objects.as_slice()),
        );
        let s = &summaries[&p_rows[0].id];
        assert!(s.has_try_function_boundary && s.try_function_conditional);
        assert_eq!(s.commit_behavior, "conditional");
        let q = &summaries[&named("Cu", "Q")[0].id];
        assert_eq!(q.all_paths_error, serde_json::json!("unknown"));
        assert_eq!(q.has_normal_return_path, serde_json::json!("unknown"));
        assert_eq!(q.commit_behavior, "conditional");
        let both_p = &summaries[&rows("BothCu")[0].id];
        assert_eq!(both_p.commit_behavior, "ignore", "control");
        let once = &summaries[&rows("Once")[0].id];
        assert!(once.has_try_function_boundary && !once.try_function_conditional);
    }

    // Task 3 (BCQuality wave): `PVariableSymbol.scope` forwards onto `ModelVariable` —
    // substrate for d57. Fixture: `tests/fixtures/props/` (adds `src/b.al`).
    #[test]
    fn variable_scope_forwarded_to_l3() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/props");
        let resolved = crate::program::model::program_calls::assemble_and_resolve_workspace_with_program_calls(&dir).expect("assemble");
        let r = resolved
            .workspace
            .routines
            .iter()
            .find(|r| r.name == "P")
            .unwrap();
        let scope_of = |n: &str| {
            r.variables
                .iter()
                .find(|v| v.name.eq_fold_identifier(n))
                .and_then(|v| v.scope.clone())
        };
        assert_eq!(scope_of("GlobalNames").as_deref(), Some("global"));
        assert_eq!(scope_of("LocalN").as_deref(), Some("local"));
        assert_eq!(scope_of("ParamN").as_deref(), Some("parameter"));
    }

    /// Task 3: the member discriminator, end-to-end on real assembled source.
    ///
    /// Two page actions and two page fields each declare `trigger OnAction()` /
    /// `trigger OnValidate()`. Every one of the four is identical in all six legacy
    /// key parts (app / object type / object number / kind / name / signature), so
    /// before this change each PAIR shared one internal routine id — the defect that
    /// collapsed 23.9 % of DO routines. They must now be pairwise distinct, and the
    /// object-level `OnOpenPage` trigger and the plain procedure (no enclosing
    /// member) must still be distinct from everything.
    #[test]
    fn same_name_member_triggers_get_distinct_routine_ids() {
        let src = r#"
page 50813 "CP3 Wizard"
{
    PageType = Card;
    SourceTable = "CP3 Setup";

    layout
    {
        area(Content)
        {
            field(Alpha; Rec."No.") { trigger OnValidate() begin end; }
            field("Be""ta"; Rec."No.") { trigger OnValidate() begin end; }
        }
    }

    actions
    {
        area(Processing)
        {
            action(First) { trigger OnAction() begin end; }
            action(Second) { trigger OnAction() begin end; }
        }
    }

    trigger OnOpenPage() begin end;

    local procedure Touch() begin end;
}
"#;
        let files = vec![("src/CP3Wizard.al".to_string(), src.to_string())];
        let resolved =
            crate::program::model::program_calls::assemble_and_resolve_inline_program_default(
                &files,
                "33333333-0000-0000-0000-0000000cp003",
            );
        let routines = &resolved.workspace.routines;

        let ids_named = |n: &str| -> Vec<String> {
            let mut v: Vec<String> = routines
                .iter()
                .filter(|r| r.name.eq_fold_identifier(n))
                .map(|r| r.id.clone())
                .collect();
            v.sort();
            v
        };

        for name in ["OnValidate", "OnAction"] {
            let ids = ids_named(name);
            assert_eq!(ids.len(), 2, "fixture precondition: two `{name}` bodies");
            assert_ne!(
                ids[0], ids[1],
                "two `{name}` triggers under different members must not share an id"
            );
        }

        // …and the discriminator is the ONLY reason they differ. Re-mint each pair's
        // key with `enclosing_member: None` — the pre-Task-3 six-part schema — and
        // assert the pair collides there. This states "these two DID share an id
        // before the member discriminator" as an executable fact rather than a claim
        // in a comment, so the test cannot pass for an unrelated reason.
        for name in ["OnValidate", "OnAction"] {
            let legacy: Vec<String> = routines
                .iter()
                .filter(|r| r.name.eq_fold_identifier(name))
                .map(|r| {
                    crate::engine::ids::encode_canonical_routine_key(
                        &crate::engine::ids::CanonicalRoutineKey {
                            app_guid: r.app_guid.clone(),
                            object_type: r.object_type.clone(),
                            object_key: resolved
                                .workspace
                                .objects
                                .iter()
                                .find(|o| o.id == r.object_id)
                                .expect("a routine's object is in the model")
                                .object_key
                                .clone(),
                            routine_kind: r.kind.clone(),
                            routine_name: r.name.clone(),
                            normalized_signature_hash: r.normalized_signature_hash.clone(),
                            enclosing_member: None,
                            request_page: false,
                        },
                    )
                })
                .collect();
            assert_eq!(
                legacy[0], legacy[1],
                "precondition: without the member discriminator both `{name}` bodies \
                 hash to one key — that is the defect being closed"
            );
        }

        // The member NAME is what separates them — carried, unescaped, on the model.
        let mut members: Vec<String> = routines
            .iter()
            .filter(|r| r.name.eq_fold_identifier("OnValidate"))
            .filter_map(|r| r.enclosing_member.clone())
            .collect();
        members.sort();
        assert_eq!(members, vec!["Alpha".to_string(), r#"Be"ta"#.to_string()]);

        // Whole-object closure: every routine in the fixture has its own id, and the
        // two member-less routines are in that set too.
        let all: std::collections::HashSet<&str> = routines.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(
            all.len(),
            routines.len(),
            "no two routines in this object may share an internal id"
        );
        assert!(
            routines
                .iter()
                .any(|r| r.name.eq_fold_identifier("OnOpenPage") && r.enclosing_member.is_none()),
            "an object-level trigger carries no enclosing member (its id is unchanged)"
        );
    }

    /// Task 4: the same discriminator on the **STABLE** id — the one that reaches
    /// user baselines.
    ///
    /// Task 3 separated the four sibling bodies of the fixture above in the model,
    /// but their FINDINGS still hashed to one fingerprint, because
    /// `l5::fingerprint::fingerprint_of` substitutes internal ids to their STABLE
    /// image before hashing and the stable id was still member-blind. Same fixture,
    /// same closure, one level up — plus the executable precondition that the
    /// pre-Task-4 form (member-less) DID collide, so this cannot pass for an
    /// unrelated reason.
    #[test]
    fn same_name_member_triggers_get_distinct_stable_routine_ids() {
        let src = r#"
page 50815 "CP5 Wizard"
{
    PageType = Card;
    SourceTable = "CP5 Setup";

    layout
    {
        area(Content)
        {
            field(Alpha; Rec."No.") { trigger OnValidate() begin end; }
            field("Be""ta"; Rec."No.") { trigger OnValidate() begin end; }
        }
    }

    actions
    {
        area(Processing)
        {
            action(First) { trigger OnAction() begin end; }
            action(Second) { trigger OnAction() begin end; }
        }
    }

    trigger OnOpenPage() begin end;

    local procedure Touch() begin end;
}
"#;
        let files = vec![("src/CP5Wizard.al".to_string(), src.to_string())];
        let resolved =
            crate::program::model::program_calls::assemble_and_resolve_inline_program_default(
                &files,
                "55555555-0000-0000-0000-0000000cp005",
            );
        let routines = &resolved.workspace.routines;

        let named = |n: &str| -> Vec<&ModelRoutine> {
            routines
                .iter()
                .filter(|r| r.name.eq_fold_identifier(n))
                .collect()
        };

        for name in ["OnValidate", "OnAction"] {
            let pair = named(name);
            assert_eq!(pair.len(), 2, "fixture precondition: two `{name}` bodies");
            assert_ne!(
                pair[0].stable_routine_id, pair[1].stable_routine_id,
                "two `{name}` triggers under different members must not share a STABLE id"
            );
            // The precondition, executable: the pre-Task-4 form — the same object and
            // the same signature hash, with no member — collides for the pair.
            let legacy: Vec<String> = pair
                .iter()
                .map(|r| {
                    crate::engine::ids::to_stable_routine_id_from_parts(
                        &to_stable_object_id(&r.object_id),
                        &r.normalized_signature_hash,
                        None,
                        false,
                    )
                })
                .collect();
            assert_eq!(
                legacy[0], legacy[1],
                "precondition: without the member discriminator both `{name}` bodies \
                 share ONE stable id — that is what made their findings share a \
                 fingerprint and be cross-suppressed by a single baseline entry"
            );
        }

        // The member-LESS routines keep the legacy stable id byte-for-byte, which is
        // why only member-anchored fingerprints move in a user's baseline.
        for name in ["OnOpenPage", "Touch"] {
            let r = named(name);
            assert_eq!(r.len(), 1, "fixture precondition: one `{name}`");
            let r = r[0];
            assert!(r.enclosing_member.is_none());
            assert_eq!(
                r.stable_routine_id,
                format!(
                    "{}#{}",
                    to_stable_object_id(&r.object_id),
                    r.normalized_signature_hash
                ),
                "a routine with no enclosing member keeps `{{stableObjectId}}#{{normalizedSignatureHash}}`"
            );
        }

        // Whole-object closure on the stable id too.
        let all: std::collections::HashSet<&str> = routines
            .iter()
            .map(|r| r.stable_routine_id.as_str())
            .collect();
        assert_eq!(
            all.len(),
            routines.len(),
            "no two routines in this object may share a stable routine id"
        );
    }

    /// ⟨task-3 fix wave, review M-8⟩ The L2 and L3 id paths must agree on an
    /// **ESCAPED** member name.
    ///
    /// Two independent paths mint the internal routine id for the same source
    /// routine: `l2_workspace::build_proutine` and `l3_workspace::project_file`.
    /// Both take the discriminator from `ir_walk::ir_enclosing_member`, which is the
    /// single place `scope::unescape_al_identifier` is applied — the raw IR value is
    /// only outer-quote-stripped, so a path that fed the raw value would mint a
    /// DIFFERENT id for the same routine and silently split the cross-path join.
    /// That normalization split was called out as *the* trap of this design, and
    /// until now the guarantee was structural only: no golden fixture has an escaped
    /// member, and `same_name_member_triggers_get_distinct_routine_ids` exercises
    /// `field("Be""ta"; …)` through the L3 path alone. This pins it executably.
    ///
    /// The internal id is not a field on `PRoutine` (which carries only
    /// `stableRoutineId`), but it IS observable: `build_proutine` feeds it to
    /// `project_routine_features_ir`, which mints every op/callsite id as
    /// `{routine_id}/op{n}` / `{routine_id}/cs{n}`. Stripping the last `/`-segment
    /// recovers exactly the id the L2 path computed — the same recovery coverage's
    /// `stable_site` performs in production.
    #[test]
    fn l2_and_l3_agree_on_the_id_of_an_escaped_enclosing_member() {
        // ONE `OnValidate`, under a member whose logical name contains a literal `"`
        // (`Be"ta`, written `"Be""ta"`), so `project_named_routine`'s first-match
        // lookup is unambiguous. Its body has a db op purely so the L2 features carry
        // an id to recover the routine id from.
        let src = r#"
table 50814 "CP4 Setup"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { } }
}

page 50814 "CP4 Wizard"
{
    PageType = Card;
    SourceTable = "CP4 Setup";

    layout
    {
        area(Content)
        {
            field("Be""ta"; Rec."No.")
            {
                trigger OnValidate()
                var
                    Setup: Record "CP4 Setup";
                begin
                    Setup.Insert();
                end;
            }
        }
    }
}
"#;
        const APP_GUID: &str = "44444444-0000-0000-0000-0000000cp004";
        const UNIT: &str = "ws:src/CP4Wizard.al";

        // --- L3 path -------------------------------------------------------
        let files = vec![(UNIT.trim_start_matches("ws:").to_string(), src.to_string())];
        let resolved =
            crate::program::model::program_calls::assemble_and_resolve_inline_program_default(
                &files, APP_GUID,
            );
        let l3: Vec<&ModelRoutine> = resolved
            .workspace
            .routines
            .iter()
            .filter(|r| r.name.eq_fold_identifier("OnValidate"))
            .collect();
        assert_eq!(l3.len(), 1, "fixture precondition: exactly one OnValidate");
        let l3_routine = l3[0];
        assert_eq!(
            l3_routine.enclosing_member.as_deref(),
            Some(r#"Be"ta"#),
            "the stored member must be the UNESCAPED logical identifier"
        );

        // --- L2 path -------------------------------------------------------
        let l2 = crate::program::body::l2_workspace::project_named_routine(
            src,
            "OnValidate",
            APP_GUID,
            UNIT,
        )
        .expect("L2 must project the OnValidate trigger");
        let witness = l2
            .features
            .record_operations
            .first()
            .expect("fixture precondition: the trigger body has a record operation");
        let (l2_routine_id, _) = witness
            .id
            .rsplit_once('/')
            .expect("an op id is `{routine_id}/op{n}`");

        assert_eq!(
            l2_routine_id, l3_routine.id,
            "the L2 and L3 id paths must mint the SAME internal routine id for a \
             routine under an ESCAPED enclosing member — a divergence here means one \
             path stopped going through `ir_enclosing_member`'s single unescape"
        );

        // ⟨task 4⟩ The same agreement on the STABLE id, which `PRoutine` carries
        // directly. This is the half that reaches user baselines: a normalization
        // split here would give the same routine two fingerprints depending on which
        // path produced it.
        assert_eq!(
            l2.stable_routine_id, l3_routine.stable_routine_id,
            "the L2 and L3 paths must mint the SAME STABLE routine id for a routine \
             under an ESCAPED enclosing member"
        );
        // …and it is genuinely discriminated, not accidentally equal to the legacy
        // member-less form.
        assert_ne!(
            l3_routine.stable_routine_id,
            crate::engine::ids::to_stable_routine_id_from_parts(
                &to_stable_object_id(&l3_routine.object_id),
                &l3_routine.normalized_signature_hash,
                None,
                false,
            ),
            "a member trigger's stable id must differ from its pre-discriminator form"
        );
        assert_ne!(
            l3_routine.stable_routine_id,
            crate::engine::ids::to_stable_routine_id_from_parts(
                &to_stable_object_id(&l3_routine.object_id),
                &l3_routine.normalized_signature_hash,
                Some(r#"Be""ta"#),
                false,
            ),
            "the escaped and unescaped member texts must fold differently into the \
             STABLE id too — otherwise this test could not tell a missing unescape \
             from a present one"
        );

        // …and the agreement is on the UNESCAPED form specifically. Re-mint the id
        // from the RAW (still-escaped) member text and assert it differs: without
        // this, both paths agreeing on a wrongly-escaped string would pass the
        // assertion above and the test would prove nothing about the normalization.
        let params = crate::program::body::ir_walk::ir_parameter_symbols(
            al_syntax::parse(src).objects[1]
                .routines
                .iter()
                .find(|r| r.name.eq_fold_identifier("OnValidate"))
                .expect("IR must carry the OnValidate trigger"),
        );
        let raw_escaped_id = crate::program::body::scope::compute_routine_id(
            APP_GUID,
            "Page",
            "50814",
            "trigger",
            "OnValidate",
            Some(r#"Be""ta"#),
            false,
            &params,
            None,
        );
        assert_ne!(
            raw_escaped_id, l3_routine.id,
            "the escaped and unescaped member texts must hash differently — otherwise \
             this test could not tell a missing unescape from a present one"
        );
    }

    /// ENG-20: a request page's own trigger has its own model ids. Hand-stated pairs
    /// that share everything a member-text id reads (name, parameters, the member text
    /// `RequestPage`): a dataitem NAMED `RequestPage` with an `OnAfterGetRecord` beside the
    /// request page's `OnAfterGetRecord`. The two must differ in the internal id and the
    /// stable id, and the request page's member displays as `requestpage`, the
    /// dataitem's as a dataitem.
    #[test]
    fn a_request_pages_trigger_and_a_dataitem_named_request_page_have_distinct_ids() {
        let src = r#"report 50963 "RP Collide"
{
    dataset
    {
        dataitem(RequestPage; Integer)
        {
            trigger OnAfterGetRecord() begin end;
        }
    }
    requestpage
    {
        trigger OnAfterGetRecord() begin end;
    }
}
"#;
        let files = vec![("src/rp.al".to_string(), src.to_string())];
        let resolved =
            crate::program::model::program_calls::assemble_and_resolve_inline_program_default(
                &files,
                "44444444-0000-0000-0000-00000000e020",
            );
        let pair: Vec<&ModelRoutine> = resolved
            .workspace
            .routines
            .iter()
            .filter(|r| r.name.eq_fold_identifier("OnAfterGetRecord"))
            .collect();
        assert_eq!(
            pair.len(),
            2,
            "precondition: both triggers are model routines"
        );
        assert!(
            pair.iter().all(|r| r
                .enclosing_member
                .as_deref()
                .is_some_and(|m| m.eq_fold_identifier("RequestPage"))),
            "precondition: both members read `RequestPage`"
        );
        assert_ne!(pair[0].id, pair[1].id, "internal ids");
        assert_ne!(
            pair[0].stable_routine_id, pair[1].stable_routine_id,
            "stable ids"
        );
        let mut kinds: Vec<&str> = pair
            .iter()
            .map(|r| r.member_detail.as_ref().map_or("?", |d| d.kind))
            .collect();
        kinds.sort_unstable();
        assert_eq!(kinds, ["dataitem", "requestpage"]);
    }

    /// ENG-266 design §4, the CDO census (a `lib_cdo` test): over the real cross-app model,
    /// per app (the workspace, or a dependency by name) and per listed spelling, the counts of
    /// `Platform` / `Declared` / `Undecided` sites, and every `Declared` and `Undecided` site
    /// by place. Asserted, as the design's table writes them first: the workspace has no
    /// `Declared` site; no app has an `Undecided` site (no `with`, every base app loaded); the
    /// dependencies' `Declared` sites are only the grep's names (`LogMessage`, `FieldError`,
    /// `Upload`, `Download`), at most its 23 sites.
    ///
    /// Not counted here: the lookups' `Found` / `NotDeclared` / `Unsearchable` (a member site's
    /// `Declared` / `Platform` / `Undecided` is its lookup's result) and ENG-80's
    /// `Unproven::Binding` count before and after (that needs HEAD's binary: the CDO run's
    /// `cdo-before-after`).
    #[test]
    fn eng266_platform_verdicts_on_cdo() {
        use crate::program::body::features::{PCallee, PlatformBinding};
        use std::collections::BTreeMap;
        let Some(ws) = crate::cdo::cdo_ws_or_enforce() else {
            return;
        };
        let inputs = crate::program::inputs::WorkspaceInputs::read(&ws, &Default::default());
        let x = crate::program::model::program_calls::assemble_and_resolve_cross_app_program(
            &inputs,
            false,
            AssemblyNeeds::BASE,
        )
        .unwrap_or_else(|_| panic!("the cross-app model"));
        let dep_name = |guid: &str| {
            x.dependency_apps
                .iter()
                .find(|a| a.guid.eq_ignore_ascii_case(guid))
                .map(|a| a.name.clone())
        };
        // (app, spelling) -> [Platform, Declared, Undecided]
        let mut counts: BTreeMap<(String, String), [usize; 3]> = BTreeMap::new();
        let mut places: Vec<String> = Vec::new();
        let (mut ws_declared, mut undecided, mut dep_declared) = (0usize, 0usize, 0usize);
        let mut dep_declared_names: std::collections::BTreeSet<String> = Default::default();
        for r in &x.resolved.workspace.routines {
            let app = dep_name(&r.app_guid);
            for cs in &r.call_sites {
                let slot = match cs.platform() {
                    PlatformBinding::NotAsked => continue,
                    PlatformBinding::Platform => 0,
                    PlatformBinding::Declared => 1,
                    PlatformBinding::Undecided => 2,
                };
                let spelling = match &cs.callee {
                    PCallee::Bare { name } => name.fold_identifier(),
                    PCallee::Member { receiver, method } => {
                        format!(
                            "{}.{}",
                            receiver.fold_identifier(),
                            method.fold_identifier()
                        )
                    }
                    _ => cs.callee_text.fold_identifier(),
                };
                let app_label = app.clone().unwrap_or_else(|| "(workspace)".to_string());
                counts
                    .entry((app_label.clone(), spelling.clone()))
                    .or_default()[slot] += 1;
                if slot > 0 {
                    places.push(format!(
                        "{} {} {} {}:{} {}",
                        ["", "Declared", "Undecided"][slot],
                        app_label,
                        r.name,
                        cs.source_anchor.source_unit_id,
                        cs.source_anchor.start_line,
                        cs.callee_text
                    ));
                }
                match (slot, app.is_some()) {
                    (1, false) => ws_declared += 1,
                    (1, true) => {
                        dep_declared += 1;
                        dep_declared_names.insert(match &cs.callee {
                            PCallee::Bare { name } => name.fold_identifier(),
                            PCallee::Member { method, .. } => method.fold_identifier(),
                            _ => cs.callee_text.fold_identifier(),
                        });
                    }
                    (2, _) => undecided += 1,
                    _ => {}
                }
            }
        }
        for ((app, spelling), [p, d, u]) in &counts {
            println!("eng266 {app} {spelling}: Platform {p} Declared {d} Undecided {u}");
        }
        places.sort();
        for p in &places {
            println!("eng266 site {p}");
        }
        assert!(!counts.is_empty(), "precondition: listed sites were asked");
        assert_eq!(ws_declared, 0, "workspace Declared");
        assert_eq!(undecided, 0, "Undecided anywhere");
        let allowed: std::collections::BTreeSet<String> =
            ["logmessage", "fielderror", "upload", "download"]
                .map(str::to_string)
                .into();
        assert!(
            dep_declared_names.is_subset(&allowed),
            "dependency Declared names beyond the grep: {dep_declared_names:?}"
        );
        assert!(
            dep_declared <= 23,
            "dependency Declared: {dep_declared} (the grep's 23 at most)"
        );
    }
}

#[cfg(test)]
mod population_tests {
    use super::*;

    /// S2b.4: the analyze model projects what the program graph's physical rows
    /// name. Hand-stated precondition: one routine's row is removed from a real
    /// program context. The model must lose exactly that routine — a model that
    /// walked the syntax tree on its own would still have it.
    #[test]
    fn model_population_follows_the_physical_rows() {
        let ws = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/r0-corpus/ws-cross-object-chain");
        let inputs = crate::program::inputs::WorkspaceInputs::read(&ws, &Default::default());
        let (mut ctx, _report, _) =
            crate::program::resolve::full::build_program_with_coverage(&inputs).unwrap();
        let full = assemble_and_resolve_workspace_from_program(
            &inputs,
            true,
            &ctx,
            &Default::default(),
            AssemblyNeeds::BASE,
        )
        .unwrap();

        // Drop the first codeunit routine row (interfaces are skipped anyway).
        let k = ctx
            .graph
            .workspace_rows
            .routines
            .iter()
            .position(|r| r.node.object.kind == al_syntax::ir::ObjectKind::Codeunit)
            .unwrap();
        let dropped = ctx.graph.workspace_rows.routines.remove(k);
        let fewer = assemble_and_resolve_workspace_from_program(
            &inputs,
            true,
            &ctx,
            &Default::default(),
            AssemblyNeeds::BASE,
        )
        .unwrap();

        assert_eq!(
            fewer.workspace.routines.len() + 1,
            full.workspace.routines.len()
        );
        let at = |r: &ModelRoutine| {
            (
                r.source_anchor.source_unit_id.to_string(),
                r.source_anchor.start_line,
                r.source_anchor.start_column,
            )
        };
        let gone = (
            format!("ws:{}", dropped.file),
            dropped.start.row,
            dropped.start.col,
        );
        assert!(full.workspace.routines.iter().any(|r| at(r) == gone));
        assert!(!fewer.workspace.routines.iter().any(|r| at(r) == gone));
    }

    /// ENG-1178: every row keeps the access its own copy is written with, and beside it the widest
    /// of all copies: public with a public one (`P`) or one whose word stands in an `#if` of its
    /// own (`W`); `internal` for `local` and `internal` (`I`, three copies); public again for
    /// `internal` and `protected`, which don't order (`M`). `L` is `local` in every copy.
    #[test]
    fn each_copy_keeps_its_own_access_beside_the_widest() {
        let t = tempfile::tempdir().unwrap();
        std::fs::write(
            t.path().join("app.json"),
            r#"{"id":"e1178000-0000-4000-8000-000000001179","name":"A","publisher":"t","version":"1.0.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            t.path().join("a.al"),
            r#"codeunit 50100 C
{
#if A
    procedure P() begin end;
    local procedure L() begin end;
    local procedure I() begin end;
    internal procedure M() begin end;
#elif B
    local procedure P() begin end;
    local procedure L() begin end;
    internal procedure I() begin end;
    protected procedure M() begin end;
#else
    local procedure P() begin end;
    local procedure L() begin Commit(); end;
    local procedure I() begin end;
    local procedure M() begin end;
#endif
#if A
    local procedure W() begin end;
#else
#if B
    local
#endif
    procedure W() begin end;
#endif
}
"#,
        )
        .unwrap();
        let inputs = crate::program::inputs::WorkspaceInputs::read(t.path(), &Default::default());
        let (ctx, _report, _) =
            crate::program::resolve::full::build_program_with_coverage(&inputs).unwrap();
        let model = assemble_and_resolve_workspace_from_program(
            &inputs,
            true,
            &ctx,
            &Default::default(),
            AssemblyNeeds::BASE,
        )
        .unwrap();
        let access = |name: &str| -> (Vec<Option<&str>>, Vec<Option<&str>>) {
            (model.workspace.routines.iter())
                .filter(|r| r.name == name)
                .map(|r| (r.written_access(), r.widest_access()))
                .unzip()
        };
        let (local, internal, protected) = (Some("local"), Some("internal"), Some("protected"));
        assert_eq!(access("P"), (vec![None, local, local], vec![None; 3]));
        assert_eq!(access("L"), (vec![local; 3], vec![local; 3]));
        assert_eq!(
            access("I"),
            (vec![local, internal, local], vec![internal; 3])
        );
        assert_eq!(
            access("M"),
            (vec![internal, protected, local], vec![None; 3])
        );
        assert_eq!(access("W"), (vec![local, None], vec![None; 2]));
    }

    /// #71 final panel (code-review): declaration-only routines follow the
    /// population too (the cross-app path projects dependency files with a
    /// demanded population). Hand-stated precondition: one Interface routine's
    /// row is removed; the object row must lose exactly that declaration.
    #[test]
    fn declaration_only_routines_follow_the_population() {
        let ws = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/r0-corpus/ws-cross-object-chain");
        let inputs = crate::program::inputs::WorkspaceInputs::read(&ws, &Default::default());
        let (mut ctx, _report, _) =
            crate::program::resolve::full::build_program_with_coverage(&inputs).unwrap();
        let decls = |m: &ModelRows| -> Vec<(String, u32)> {
            m.workspace
                .objects
                .iter()
                .flat_map(|o| &o.declaration_only_routines)
                .map(|d| {
                    (
                        d.source_anchor.source_unit_id.to_string(),
                        d.source_anchor.start_line,
                    )
                })
                .collect()
        };
        let full = decls(
            &assemble_and_resolve_workspace_from_program(
                &inputs,
                true,
                &ctx,
                &Default::default(),
                AssemblyNeeds::BASE,
            )
            .unwrap(),
        );
        assert_eq!(full.len(), 2, "ICCFoo and ICCBar each declare GetHelper");

        let k = ctx
            .graph
            .workspace_rows
            .routines
            .iter()
            .position(|r| r.node.object.kind == al_syntax::ir::ObjectKind::Interface)
            .unwrap();
        let dropped = ctx.graph.workspace_rows.routines.remove(k);
        let fewer = decls(
            &assemble_and_resolve_workspace_from_program(
                &inputs,
                true,
                &ctx,
                &Default::default(),
                AssemblyNeeds::BASE,
            )
            .unwrap(),
        );
        let gone = (format!("ws:{}", dropped.file), dropped.start.row);
        assert!(full.contains(&gone));
        assert_eq!(fewer.len(), 1);
        assert!(!fewer.contains(&gone));
    }
}

// Intent-evidence step 3: the rules a model assembles.
#[cfg(test)]
#[path = "rules_tests.rs"]
mod rules_tests;
