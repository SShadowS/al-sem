//! Dependency model rows from a symbol-only dependency's ABI (engine-switch S7.2,
//! moved from `engine::deps::cross_app_l3`): the `ProjectedObject`/`ProjectedTable`/
//! `ProjectedRoutine` of `engine::deps::projection::project_abi_to_index` turned into
//! the detector model's `ModelObject`/`ModelTable`/`ModelRoutine`. A dependency routine known
//! only from symbols is bodyless and carries no features; its record-typed
//! parameters become record variables so the temp-state rules see them.

use crate::engine::deps::projection::{ProjectedObject, ProjectedRoutine, ProjectedTable};
use crate::program::body::scope::{ts_known, ts_param_dependent};
use crate::program::model::workspace::{
    DeclaredKey, ModelEntities, ModelField, ModelKey, ModelObject, ModelPageControl,
    ModelParameter, ModelRoutine, ModelTable, PageControlKind, RoutineAccess, RoutineVariables,
    model_keys,
};
use al_syntax::IdentifierFoldExt;

/// Convert one projected dep object into the L3 object shape (identical to the
/// native source path's `ModelObject`). The dep object carries the same identity
/// (StableObjectId-independent internal id) the native path mints.
pub(crate) fn dep_object_to_l3(o: &ProjectedObject) -> ModelObject {
    ModelObject {
        id: o.id.clone(),
        app_guid: o.app_guid.clone(),
        object_type: o.object_type.clone(),
        object_number: o.object_number,
        object_key: o.object_key.clone(),
        name: o.name.clone(),
        source_table_name: o.source_table_name.clone(),
        extends_target_name: o.extends_target_name.clone(),
        // ENG-163: the namespace the symbol file holds it under, so a
        // qualified reference is checked against a symbol-only object too.
        namespace: crate::program::model::workspace::ObjectNamespace {
            own: o.namespace.clone(),
            extends: None,
            usings: Vec::new(),
            usings_in_arms: Vec::new(),
        },
        implements_interfaces: o.implements_interfaces.clone(),
        interface_bases: o.interface_bases.clone(),
        // A symbol-only interface's members are its routines (d19 reads those).
        interface_members: Vec::new(),
        // The ABI projection DOES carry `object_subtype` (projection.rs:116) —
        // forward it so native + ABI agree on the ModelObject shape (d46 reads it).
        object_subtype: o.object_subtype.clone(),
        // The ABI projection DOES carry `page_type` (projection.rs) — forward it so
        // native + ABI agree on the ModelObject shape and a cross-app `PageType=API`
        // dependency page classifies as `api-page` (mirrors the `object_subtype`
        // forward above and al-sem dependency-projection.ts).
        page_type: o.page_type.clone(),
        // The ABI projection DOES carry `inherent_commit_behavior` (projection.rs:121,
        // symbol_reference.rs:99) in canonical lower-case form — forward it so native
        // + ABI agree on the ModelObject shape. Consumed by return_summary to merge
        // object-level commit behavior into each dep routine's commitBehavior.
        inherent_commit_behavior: o.inherent_commit_behavior.clone(),
        // A symbol carries the compiled value: one build, never conditional.
        inherent_commit_behavior_conditional: false,
        source_table_temporary: o.page_props.source_table_temporary,
        real_record_tables: Vec::new(),
        page_controls: o
            .page_controls
            .iter()
            .map(|(n, k, t)| ModelPageControl {
                name: n.clone(),
                kind: match k.as_str() {
                    "systempart" => PageControlKind::SystemPart,
                    "usercontrol" => PageControlKind::UserControl,
                    _ => PageControlKind::Part,
                },
                target: t.clone(),
            })
            .collect(),
        // The page write-surface booleans (#302) and `SingleInstance` (ENG-414) come from
        // the symbols. The ABI projection does not carry a decl anchor.
        single_instance: o.single_instance,
        editable: o.page_props.editable,
        insert_allowed: o.page_props.insert_allowed,
        modify_allowed: o.page_props.modify_allowed,
        delete_allowed: o.page_props.delete_allowed,
        source_anchor: None,
        declaration_only_routines: Vec::new(),
        // Set by the assembly when the view declares the card text.
        run_actions: None,
        // A symbol-only enum: its values' implementations are not read.
        enum_impls: None,
        enum_values: o.enum_values.clone(),
        // ENG-163: a symbol-only object's declarations are not parsed (spec §4.7).
        declared_refs: None,
    }
}

/// Convert one projected dep field into the L3 field shape.
fn dep_field_to_l3(f: &crate::engine::deps::projection::ProjectedField) -> ModelField {
    ModelField {
        id: f.id.clone(),
        physical_table_id: f.physical_table_id.clone(),
        declaring_object_id: f.declaring_object_id.clone(),
        declaring_app_id: f.declaring_app_id.clone(),
        field_number: f.field_number,
        name: f.name.clone(),
        field_class: f.field_class.clone(),
        data_type: f.data_type.clone(),
        is_blob_like: f.is_blob_like,
        // A symbol-only field: no caption is read (spec open question 2).
        captions: Vec::new(),
        calc_formula: f.calc_formula.iter().cloned().collect(),
        table_relation: f.table_relation.iter().cloned().collect(),
        table_relation_conditional: false,
        // An empty list in the symbols: none declared (no Option field).
        option_members: Some(f.option_members.clone()).filter(|m| !m.is_empty()),
        option_captions: Some(f.option_captions.clone()).filter(|c| !c.is_empty()),
        conditional: false,
        access: f.access.clone(),
    }
}

/// ENG-750: the table's keys from its symbols, by the one rule ([`model_keys`]).
fn dep_keys_to_l3(t: &ProjectedTable) -> Vec<ModelKey> {
    model_keys(
        &t.id,
        t.keys.iter().map(|k| DeclaredKey {
            members: k.field_names.iter().map(|n| n.fold_identifier()).collect(),
            enabled: Some(k.enabled),
            // A symbol carries the compiled key: one build.
            conditional: false,
        }),
        |name| {
            t.fields
                .iter()
                .find(|f| f.name.fold_identifier() == name)
                .map(|f| f.id.clone())
        },
    )
}

/// Convert one projected dep table into the L3 table shape.
pub(crate) fn dep_table_to_l3(t: &ProjectedTable) -> ModelTable {
    ModelTable {
        id: t.id.clone(),
        app_guid: t.app_guid.clone(),
        table_number: t.table_number,
        name: t.name.clone(),
        fields: t.fields.iter().map(dep_field_to_l3).collect(),
        keys: dep_keys_to_l3(t),
        // Task 6 (G7, RV-4): forward the ABI `TableType = Temporary` marker so the
        // merged-whole `resolve()` table-level override (Task 4) upgrades a record var
        // typed on this dep table to Known(true) — native+ABI shape parity.
        is_temporary: t.is_temporary,
        // Symbols hold no trigger body.
        expects_temporary: false,
        // G-5: the ABI projection carries no extension-stub marker; dep tables are
        // treated as real (preserves the pre-G-5 LAST-wins semantics for dep sets).
        is_extension_stub: false,
        extends_table_id: None,
        possible_fields: vec![],
        possible_keys: vec![],
    }
}

/// Convert one projected dep routine into the L3 routine shape. Dep routines carry
/// EMPTY features (no record vars / ops / variables / call sites) — matching
/// al-sem's dep routines under `noDepSummaries:true`. The `parameters` (for arity +
/// the event-graph publisher param shape), `attributes_parsed` (the event-graph
/// inputs), `kind`, and identity fields ARE carried.
pub(crate) fn dep_routine_to_l3(r: &ProjectedRoutine, object_type: &str) -> ModelRoutine {
    // objectId = `${appGuid}/${objectType}/${objectKey}` — recover the parts. A
    // numberless key (`@name`, `ids::object_key`) never parses, so its number is 0.
    let parts: Vec<&str> = r.object_id.split('/').collect();
    let app_guid = parts.first().copied().unwrap_or("").to_string();
    let object_number = parts
        .get(2)
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);

    // Task 6 (G7, RV-4): NET-NEW per-param record-var temp-state modeling for ABI
    // routines. The native source path (`l2::scope::extract_record_variables`)
    // synthesizes a `record_variables` entry for every RECORD-typed parameter, with a
    // base `temp_state` per the native rule:
    //   - by-var record param, `temporary` marker or not (ENG-1026) → ParameterDependent(param_index)
    //   - by-value record param → Known(the marker, `AbiParameter.is_temporary`)
    // The table-level override (a param typed on a `TableType = Temporary` table →
    // Known(true), Task 4 precedence) is NOT applied here: we set `table_name` so the
    // merged-whole `resolve()` (resolve_record_types) backfills `table_id` and runs the
    // SAME final override pass that native uses — keeping ONE precedence rule everywhere.
    // `table_name` is derived from the param's `type_text` (`record_table_name_of`);
    // the ABI symbol format carries the subtype in the type text, so this is sufficient.
    // If the type text yields no table name, `table_name` stays None (resolve leaves
    // `table_id` None; the base temp_state still holds — engine never throws).
    let record_variables: Vec<crate::program::model::workspace::ModelRecordVariable> = r
        .parameters
        .iter()
        .filter(|p| p.is_record)
        .map(|p| {
            let pidx = p.index as u32;
            let temp_state = if p.is_var {
                ts_param_dependent(pidx)
            } else {
                ts_known(p.is_temporary)
            };
            crate::program::model::workspace::ModelRecordVariable {
                id: format!("{}/rv/{}", r.id, al_syntax::fold_identifier(&p.name)).into(),
                name: p.name.clone(),
                table_name: crate::program::model::record_types::record_table_name_of(&p.type_text)
                    .as_deref()
                    .map(crate::program::body::features::shared_table_text),
                table_id: None,
                is_parameter: true,
                parameter_index: Some(pidx),
                temp_state,
                // Shape parity with native: the native body-walk param record var
                // hardcodes `scope: None` (l2/mod.rs:312 — only object-GLOBAL vars get
                // Some("global")). Match it so detectors treat dep and workspace params
                // identically. scope is unserialized / unread today (latent-parity).
                scope: None,
                is_receiver: false,
                is_implicit_rec: false,
            }
        })
        .collect();

    let parameters = r
        .parameters
        .iter()
        .map(|p| ModelParameter {
            copied: Default::default(),
            index: p.index as u32,
            name: p.name.clone(),
            type_text: p.type_text.clone(),
            is_var: p.is_var,
            is_record: p.is_record,
            // PARITY (R2.5b-c): al-sem's dep-routine parameters come from the ABI
            // symbol-reference projection (`dependency-projection.ts`), which does NOT
            // populate `tableName` on a record parameter (only the NATIVE grammar path
            // sets it). The event-graph publisher param shape (R2.5b-c) is the first
            // golden consumer of a dep routine's param `tableName`, and al-sem omits it
            // there — so a dep record param's `table_name` MUST be `None` to byte-match.
            // (Deriving it from `type_text` here over-populated vs al-sem; corrected.)
            table_name: None,
            declared_temporary: p.is_temporary,
        })
        .collect();

    ModelRoutine {
        id: r.id.clone(),
        stable_routine_id: r.stable_routine_id.clone(),
        object_id: r.object_id.clone(),
        object_type: object_type.to_string(),
        name: r.name.clone(),
        kind: r.kind.clone(),
        attributes_parsed: r.attributes_parsed.clone(),
        app_guid,
        object_number,
        normalized_signature_hash: r.signature_fingerprint.clone(),
        body_available: r.body_available, // false for dep routines.
        parse_incomplete: false,
        record_variables: record_variables
            .into_iter()
            .map(std::sync::Arc::new)
            .collect(),
        record_operations: Vec::new(),
        field_accesses: Vec::new(),
        implicit_field_accesses: Vec::new(),
        // A dep routine's object globals are not modelled by the ABI at all.
        variables: RoutineVariables::default(),
        parameters,
        // The ABI symbol reference DOES expose access modifiers (`IsInternal`/`IsLocal`),
        // and `project_abi_to_index` already computes `ProjectedRoutine.access_modifier`
        // from them — faithful to al-sem `dependency-projection.ts`, which populates a dep
        // routine's `accessModifier`. Forward it: d13 (a call into another app's `internal`) reads it.
        access: RoutineAccess::new(r.access_modifier.as_deref()),
        return_type: r.return_type.clone(),
        call_sites: Vec::new(),
        operation_sites: Vec::new(),
        statement_tree: None,
        loops: Vec::new(),
        // A symbol-only row has no sites (#160 §4.2).
        file: None,
        site_exprs: Default::default(),
        // Dep routines are bodyless (ABI symbol-only) — no body anchor / refs /
        // unreachable statements. `body_available` is hardcoded false for projected
        // dep routines (deps/projection.rs), and the L5 detectors that read these
        // (d19/d20/d29) gate on `body_available` or `kind`, so the defaults are never
        // observed. If dep bodies ever become available, revisit these defaults
        // (empty identifier_references would otherwise read as d19 false-positives).
        source_anchor: crate::program::body::features::PAnchor {
            // ENG-85: one shared empty text, not an allocation per symbol-only routine.
            source_unit_id: crate::program::body::features::shared_vocab(""),
            start_line: 0,
            start_column: 0,
            end_line: 0,
            end_column: 0,
            syntax_kind: crate::program::body::features::shared_vocab(""),
        },
        declaration_start_line: 0,
        identifier_references: Vec::new(),
        unreachable_statements: Vec::new(),
        // Dep routines are bodyless (ABI symbol-only) — no branching / assignments /
        // condition refs. d43 gates on the publisher carrying an IsHandled `var` param +
        // a primary role, so these defaults are never observed for a dep routine.
        has_branching: false,
        var_assignments: Vec::new(),
        condition_references: Vec::new(),
        // Dep routines are ABI symbol-only (no AST parent wrapper) — the enclosing-member
        // capture (E1) is a native-parser-only signal, so these are always `None` for a
        // projected dep routine. Additive: `ModelRoutine` is not `Serialize`-derived.
        enclosing_member: None,
        member_detail: None,
        originating_object: None,
        enclosing_member_range: None,
        // Not built here: `append_dependency_rows` gives a symbol-only row its
        // (empty) rules when the assembly declares them.
        rules: None,
        rule_drafts: None,
        // Likewise the card text (`append_dependency_rows`).
        card_text: None,
        // Likewise the site guards.
        site_guards: None,
        loop_row_work: Box::default(),
        entry_temp_guard_receiver: None,
        table_event_exits: Default::default(),
        varying_line: None,
        declarations_vary: false,
        object_copy: 0,
        names_vary: None,
        recordref_bindings: Vec::new(),
        field_ref_operations: Vec::new(),
        // No tree: opaque only if a body were claimed (the stored flag must match it, ENG-30).
        names_opaque: crate::program::body::features::names_opaque(None, r.body_available),
    }
}

/// Append the dep entities (objects/tables/routines) onto an already-assembled
/// native workspace, in al-sem's `withDependencyArtifacts` order: workspace FIRST
/// (already present), deps LAST. The routine→object_type lookup is built from the
/// dep objects so each dep routine carries its owning object's type.
pub(crate) fn append_dep_entities(
    workspace: &mut ModelEntities,
    objects: &[ProjectedObject],
    tables: &[ProjectedTable],
    routines: &[ProjectedRoutine],
) {
    use std::collections::HashMap;
    let object_type_by_id: HashMap<&str, &str> = objects
        .iter()
        .map(|o| (o.id.as_str(), o.object_type.as_str()))
        .collect();

    for o in objects {
        workspace.objects.push(dep_object_to_l3(o));
    }
    for t in tables {
        workspace.tables.push(dep_table_to_l3(t));
    }
    for r in routines {
        let object_type = object_type_by_id
            .get(r.object_id.as_str())
            .copied()
            .unwrap_or("");
        workspace.routines.push(dep_routine_to_l3(r, object_type));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::deps::projection::project_abi_to_index;
    use crate::engine::deps::symbol_reference::parse_symbol_reference;

    /// ENG-414: a symbol-only codeunit carries its `SingleInstance`; absent stays unknown, and
    /// a page with a property of that name has none.
    /// DISCRIMINATION: `single_instance: None` in `dep_object_to_l3` fails "yes" and "no".
    #[test]
    fn a_symbol_only_codeunit_carries_single_instance() {
        let json = r#"{"AppId":"g","Name":"D","Publisher":"p","Version":"1.0.0.0",
            "Codeunits":[{"Id":1,"Name":"yes","Properties":[{"Name":"SingleInstance","Value":"1"}]},
                         {"Id":2,"Name":"no","Properties":[{"Name":"SingleInstance","Value":"0"}]},
                         {"Id":3,"Name":"absent"}],
            "Pages":[{"Id":4,"Name":"page","Properties":[{"Name":"SingleInstance","Value":"1"}]}]}"#;
        let abi = parse_symbol_reference(json);
        assert_eq!(abi.error, None);
        let projected = project_abi_to_index(&abi, "app");
        let mut got: Vec<(String, Option<bool>)> = projected
            .objects
            .iter()
            .map(dep_object_to_l3)
            .map(|o| (o.name, o.single_instance))
            .collect();
        got.sort();
        let want = [
            ("absent", None),
            ("no", Some(false)),
            ("page", None),
            ("yes", Some(true)),
        ];
        assert_eq!(got, want.map(|(n, s)| (n.to_string(), s)));
    }

    /// ENG-750: a symbol-only table's model keys are its ENABLED keys, numbered
    /// among themselves (the PK is the first enabled key), with members
    /// resolved to field ids: a declared field by folded name, a system field
    /// by its fixed number, an unknown name kept as `None` (ENG-217).
    #[test]
    fn dep_table_keys_are_its_enabled_keys_resolved() {
        let json = r#"{"AppId":"g","Name":"D","Publisher":"p","Version":"1.0.0.0",
            "Tables":[{"Id":18,"Name":"Customer",
              "Fields":[{"Id":1,"Name":"No.","TypeDefinition":{"Name":"Code"}},
                        {"Id":2,"Name":"Name","TypeDefinition":{"Name":"Text"}}],
              "Keys":[{"Name":"Key0","FieldNames":["Name"],"Properties":[{"Name":"Enabled","Value":"0"}]},
                      {"Name":"Key1","FieldNames":["no."]},
                      {"Name":"Key2","FieldNames":["Name"],"Properties":[{"Name":"Enabled","Value":"false"}]},
                      {"Name":"Key3","FieldNames":["Name","SystemModifiedAt","Gone"]}]}]}"#;
        let abi = parse_symbol_reference(json);
        assert_eq!(abi.error, None);
        let projected = project_abi_to_index(&abi, "app");
        let table = dep_table_to_l3(&projected.tables[0]);
        type KeyRow<'a> = (&'a str, Vec<Option<&'a str>>, Vec<&'a str>, bool);
        let keys: Vec<KeyRow> = table
            .keys
            .iter()
            .map(|k| {
                (
                    k.id.as_str(),
                    k.fields.iter().map(Option::as_deref).collect(),
                    k.members.iter().map(String::as_str).collect(),
                    k.declared_by.is_none(),
                )
            })
            .collect();
        assert_eq!(
            keys,
            [
                (
                    "app/table/18/key/0",
                    vec![Some("app/table/18/1")],
                    vec!["no."],
                    true
                ),
                (
                    "app/table/18/key/1",
                    vec![
                        Some("app/table/18/2"),
                        Some("app/table/18/2000000003"),
                        None
                    ],
                    vec!["name", "systemmodifiedat", "gone"],
                    true
                ),
            ]
        );
        assert_eq!(
            table.keys[1].resolved(),
            None,
            "an unknown member is no shorter key"
        );
    }

    /// ENG-764: a source table follows the same rule: a disabled key is left out and the rest are
    /// numbered among themselves; one some builds may disable stays, `conditional`. The table
    /// extension's keys too.
    #[test]
    fn source_table_keys_are_its_enabled_keys() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("app.json"),
            r#"{"id":"e7640764-0000-4000-8000-0000000000cc","name":"K","publisher":"t","version":"1.0.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("k.al"),
            r#"table 50764 "K Row"
{
    fields
    {
        field(1; Code; Code[20]) { }
        field(2; Amount; Decimal) { }
        field(3; Note; Text[50]) { }
    }
    keys
    {
        key(PK; Code) { Clustered = true; }
        key(Off; Amount) { Enabled = false; }
        key(ByNote; Note) { }
        key(Maybe; Note, Amount)
        {
#if X
            Enabled = false;
#endif
        }
    }
}
tableextension 50765 "K Row Ext" extends "K Row"
{
    keys
    {
        key(ExtOff; Amount, Code) { Enabled = false; }
        key(ExtOn; Amount, Note) { }
    }
}
"#,
        )
        .unwrap();
        let m = crate::program::model::program_calls::assemble_and_resolve_workspace_program(
            &crate::program::inputs::WorkspaceInputs::read(dir.path(), &Default::default()),
            false,
            crate::program::model::workspace::AssemblyNeeds::BASE,
        )
        .expect("a model");
        let table = m
            .workspace
            .tables
            .iter()
            .find(|t| t.name == "K Row" && !t.is_extension_stub)
            .expect("the table");
        let keys: Vec<(Vec<&str>, bool, bool)> = table
            .keys
            .iter()
            .map(|k| {
                (
                    k.members.iter().map(String::as_str).collect(),
                    k.conditional,
                    k.declared_by.is_some(),
                )
            })
            .collect();
        assert_eq!(
            keys,
            [
                (vec!["code"], false, false),
                (vec!["note"], false, false),
                (vec!["note", "amount"], true, false),
                (vec!["amount", "note"], false, true),
            ]
        );
        assert!(table.keys[1].id.ends_with("/key/1"), "{}", table.keys[1].id);
    }
}
