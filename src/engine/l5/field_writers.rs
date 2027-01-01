//! Who writes a table field (intent-evidence spec §2, "writer"): the routines
//! that write `T.F` in their own body, by assignment (`R.F := …`, or a bare
//! `F := …` through the implicit record, including the compound `+=` forms),
//! by `R.Validate(F, …)` or by `R.ModifyAll(F, …)`.
//! "`Modify` after assignment" is the assignment itself: the field write is
//! the assignment's, and the `Modify` that stores it is a table write the
//! digest effects already carry.
//!
//! `alsem explain --table T --field F` lists these writers (spec §4.4), and
//! the `substrate::RULES` writer index d65 reads (`l5::rules_index`) is built
//! from the same function, so both answer "who writes this field" one way.
//!
//! Read from the model alone: each routine's field accesses, qualified and
//! bare ([`field_access_sites`](crate::program::model::workspace::ModelRoutine::field_access_sites),
//! the one list `alsem query
//! touches --field` reads too, so its `write` sites and this module's
//! assignments are the same sites; the access kind of #14 says which are
//! writes) and `record_operations`, with the record
//! variable's resolved table (`record_variables[].table_id`, the operation's
//! `table_id`). Stated limits:
//!
//! - Direct writers only. A routine that calls a writer is not one (its rules
//!   at the write are step 5's inherited rules).
//! - Workspace (primary-app) routines only, as d65 counts them (spec §4.5's
//!   blind spot): a dependency's own writers are not listed.
//! - A write is matched to a field of the record variable's table by name, or to
//!   a field that the platform adds to every table ([`SYSTEM_FIELDS`]).
//!   A write whose record variable has no resolved table, or whose field name
//!   is no field of that table (a `RecordRef` / `FieldRef` write, say), is not
//!   a write of any listed field.
//! - A bare field assignment (`Amount := 0;`, no `Rec.`) is a write of the
//!   implicit record the body walk names for it (`Rec` in a table, table
//!   extension or page with a source table, the `with` receiver in a `with`
//!   body), matched to that record's table by name like any other write. A
//!   bare name the scope declares (a variable, a parameter) is no field access
//!   (`ir_walk`'s `implicit_field_access`).
//! - **`ModifyAll`'s field** is `ModelRecordOperation::modify_all_field`,
//!   read at model assembly from the IR (intent-evidence step 6). The body
//!   walk keeps a record operation's argument texts only for the operations
//!   in `program::body::record_op::FIELD_ARGS_OPS`; adding `ModifyAll` there
//!   would change the serialized `fieldArguments` of every `ModifyAll` (the l2
//!   feature goldens) and the input of the detectors that read those
//!   arguments, so the field is kept beside them instead, never serialized.

use std::collections::HashMap;

use crate::program::body::features::{FieldAccessKind, PAnchor};
use crate::program::model::role::Role;
use crate::program::model::workspace::{
    Model, ModelTable, SYSTEM_FIELDS, table_by_id_preferring_real,
};

/// How a routine writes a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WriteKind {
    /// `R.F := …` (or `+=`, `-=`, `*=`, `/=`).
    Assign,
    /// `R.Validate(F, …)`: also runs the field's `OnValidate`.
    Validate,
    /// `R.ModifyAll(F, …)`: a set-based write.
    ModifyAll,
}

impl WriteKind {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            WriteKind::Assign => "assign",
            WriteKind::Validate => "validate",
            WriteKind::ModifyAll => "modify-all",
        }
    }
}

/// One field write site.
#[derive(Debug, Clone)]
pub struct FieldWrite<'m> {
    /// The writing row's position in `model.workspace.routines`.
    pub routine_ix: usize,
    /// The table's internal id.
    pub table_id: &'m str,
    /// The field's name as its table declares it, or the platform's own spelling.
    pub field: &'m str,
    pub kind: WriteKind,
    pub anchor: &'m PAnchor,
    /// The record variable that it writes.
    pub record: &'m str,
    /// The record operation's id for a `Validate` / `ModifyAll` write
    /// (`None` for an assignment): explain's per-operation field (W2-4).
    pub op_id: Option<&'m str>,
}

/// A field name as the body walk records it, compared the AL way: surrounding
/// quotes dropped, `""` read as `"`, case folded. Shared with d10 (ENG-720); the
/// one reading lives in `field_touches` (ENG-750).
pub(crate) use crate::engine::l4::field_touches::field_key;

/// Every field write of every primary-app routine, in model order and, per
/// routine, assignments first, then record operations, each in body order.
#[must_use]
pub fn field_writes(model: &Model) -> Vec<FieldWrite<'_>> {
    let tables = table_by_id_preferring_real(&model.workspace.tables);
    // table id -> folded field name -> the declared name, or the platform's.
    let mut fields: HashMap<&str, HashMap<String, &str>> = HashMap::new();
    let mut field_of = |table_id: &str, name: &str| -> Option<&str> {
        let t: &ModelTable = tables.get(table_id)?;
        let by_name = fields.entry(t.id.as_str()).or_insert_with(|| {
            // ENG-1201: a write, never dropped. The code compiles and the table is known, so the name is
            // a field of an extension of this table; only which extension is open, not that it writes.
            // The first possible one counts, and any of the table's own before it.
            let declared = (t.possible_fields.iter().rev().map(|p| &p.field)).chain(&t.fields);
            // ENG-1379: no table declares the platform's fields, and code writes them like any other.
            (SYSTEM_FIELDS
                .into_iter()
                .map(|(lc, name, _)| (lc.to_string(), name)))
            .chain(declared.map(|f| (field_key(&f.name), f.name.as_str())))
            .collect()
        });
        by_name.get(&field_key(name)).copied()
    };
    let mut out = Vec::new();
    for (ix, r) in model.workspace.routines.iter().enumerate() {
        if model.routine_role(r) != Role::Primary {
            continue;
        }
        let table_of_var = |var: &str| {
            let key = field_key(var);
            r.record_variables
                .iter()
                .find(|rv| field_key(&rv.name) == key)
                .and_then(|rv| rv.table_id.as_deref())
        };
        for (fa, _) in r.field_access_sites() {
            if !matches!(
                fa.access,
                FieldAccessKind::Write | FieldAccessKind::ReadWrite
            ) {
                continue;
            }
            let Some(table_id) = table_of_var(&fa.record_variable_name) else {
                continue;
            };
            let Some(table) = tables.get(table_id) else {
                continue;
            };
            if let Some(field) = field_of(table_id, &fa.field_name) {
                out.push(FieldWrite {
                    routine_ix: ix,
                    table_id: table.id.as_str(),
                    field,
                    kind: WriteKind::Assign,
                    anchor: &fa.source_anchor,
                    record: &fa.record_variable_name,
                    op_id: None,
                });
            }
        }
        for op in &r.record_operations {
            let kind = if op.op.eq_ignore_ascii_case("Validate") {
                WriteKind::Validate
            } else if op.op.eq_ignore_ascii_case("ModifyAll") {
                WriteKind::ModifyAll
            } else {
                continue;
            };
            // `Validate`'s field is its first kept argument (`FIELD_ARGS_OPS`);
            // `ModifyAll`'s is read at assembly (module doc).
            let first = match kind {
                WriteKind::ModifyAll => op.modify_all_field.as_ref(),
                _ => op.field_arguments.as_ref().and_then(|a| a.first()),
            };
            let (Some(table_id), Some(first)) = (op.table_id.as_deref(), first) else {
                continue;
            };
            let Some(table) = tables.get(table_id) else {
                continue;
            };
            if let Some(field) = field_of(table_id, first) {
                out.push(FieldWrite {
                    routine_ix: ix,
                    table_id: table.id.as_str(),
                    field,
                    kind,
                    anchor: &op.source_anchor,
                    record: &op.record_variable_name,
                    op_id: Some(op.id.as_str()),
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::field_key;

    #[test]
    fn field_keys_compare_the_al_way() {
        assert_eq!(field_key("\"Customer No.\""), field_key("customer no."));
        assert_eq!(field_key(" Amount "), field_key("AMOUNT"));
        assert_eq!(field_key("\"A \"\"B\"\"\""), field_key("a \"b\""));
        assert_ne!(field_key("Amount"), field_key("Amount2"));
    }
}
