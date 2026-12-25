//! Routine identity + scope value types shared by the IR L2/L3 projection.
//!
//! The tree-sitter scope EXTRACTION (parameters / record vars / variables /
//! globals) is retired — those now come from the owned IR ([`super::ir_walk`]).
//! What remains here is tree-sitter-free and production-shared: the
//! [`ParameterSymbol`] / [`RecordVariable`] value types, the `PTempState`
//! constructors, type-text canonicalization, and routine-id computation.

use super::features::PTempState;
use crate::engine::ids::{CanonicalRoutineKey, ParamSpec, encode_routine_id};

#[derive(Clone)]
pub struct ParameterSymbol {
    pub index: u32,
    pub name: String,
    pub type_text: String,
    pub is_var: bool,
    pub is_record: bool,
    pub table_name: Option<String>,
    pub declared_temporary: bool,
}

#[derive(Clone)]
pub struct RecordVariable {
    /// ENG-85: shared by every row that names this variable (bindings, record rows).
    pub id: crate::program::str_pool::SharedStr,
    pub name: String,
    pub table_name: Option<String>,
    pub temp_state: PTempState,
    pub is_parameter: bool,
    pub parameter_index: Option<u32>,
}

/// `{ kind: "known", value }` — the single shared PTempState "known" constructor.
/// `pub(crate)` so the record-type override (`record_types.rs`) and the ABI row
/// projection (`program/model/abi_rows.rs`) reuse ONE definition (compiler-enforced on
/// any future `PTempState` shape change), instead of duplicating the literal.
pub(crate) fn ts_known(value: bool) -> PTempState {
    PTempState {
        kind: "known".into(),
        value: Some(value),
        parameter_index: None,
    }
}

/// `{ kind: "parameter-dependent", parameterIndex }` — the single shared PD
/// constructor. `pub(crate)` for the same reuse reason as [`ts_known`].
pub(crate) fn ts_param_dependent(index: u32) -> PTempState {
    PTempState {
        kind: "parameter-dependent".into(),
        value: None,
        parameter_index: Some(index),
    }
}

/// Collapse internal whitespace runs while preserving quoted AL identifiers.
pub fn canonicalize_type_text(raw: &str) -> String {
    let mut out = String::new();
    let mut in_quotes = false;
    let mut last_was_space = false;
    for ch in raw.trim().chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
            out.push(ch);
            last_was_space = false;
            continue;
        }
        if in_quotes {
            out.push(ch);
            continue;
        }
        if ch == ' ' || ch == '\t' || ch == '\n' || ch == '\r' {
            if !last_was_space {
                out.push(' ');
                last_was_space = true;
            }
            continue;
        }
        out.push(ch);
        last_was_space = false;
    }
    out
}

/// Unescape an AL quoted identifier's inner text: a doubled `""` inside the
/// quotes is one literal `"`.
///
/// THE single definition — the L3 workspace stores `ModelRoutine.enclosing_member`
/// through it and [`super::ir_walk::ir_enclosing_member`] feeds the routine-id
/// discriminator through it, and those two strings MUST be the same string.
/// (The raw IR value is only outer-quote-stripped.)
///
/// `pub(crate)` deliberately: the callers are [`super::ir_walk::ir_enclosing_member`]
/// (the member discriminator), [`super::ir_walk::ir_object_name`] (a source
/// object's logical name, which [`super::ir_walk::ir_object_key`] keys a numberless
/// object on, #83/#240), [`crate::program::node::ObjKey::from_source`] (a source
/// object's graph name key, the same folded logical name, #250), and the producers of every
/// reference the model's lookups match (#240: the model's `SourceTable` /
/// `extends`, `ir_walk`'s record-variable table (declared, dataitem-named),
/// `TableNo`, implicit-`Rec` dataitem table and `Codeunit.Run` target,
/// `record_types::record_table_name_of`, and the ABI projection's quoted
/// `SourceTable` / `TargetObject`), plus the object-fact census's graph side (the
/// graph's SOURCE object names stay raw; only its keys are logical, #250 discovery
/// D-A),
/// each unescaping its RAW value exactly once. Every
/// consumer reads the stored logical name and must NOT unescape again. Limit:
/// `implements_interfaces` and `ModelPageControl.target` stay raw; no lookup reads
/// them. Keeping the visibility crate-internal stops an
/// out-of-crate consumer from unescaping a second time (not idempotent for a
/// member like `a""""b`) and minting a divergent id. ⟨task-3 fix wave, review M-5⟩
pub(crate) fn unescape_al_identifier(inner: &str) -> String {
    inner.replace("\"\"", "\"")
}

/// Which declaration a bare name in a routine body means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScopeTier {
    Parameter,
    /// The named return value (`procedure P() Ret: T`).
    ReturnValue,
    Local,
    Global,
}

/// AL's scope order for a bare name: parameters, the named return value,
/// locals, then the object's globals. The rules pass (which label a message
/// names, `rules::Walker::lookup`) reads it. Each
/// flag says whether that tier declares the name.
pub(crate) fn scope_tier(
    is_parameter: bool,
    is_return: bool,
    is_local: bool,
    is_global: bool,
) -> Option<ScopeTier> {
    if is_parameter {
        Some(ScopeTier::Parameter)
    } else if is_return {
        Some(ScopeTier::ReturnValue)
    } else if is_local {
        Some(ScopeTier::Local)
    } else if is_global {
        Some(ScopeTier::Global)
    } else {
        None
    }
}

/// Compute the internal RoutineId (`{appScope}/{canonicalKeyHash}`, see
/// [`crate::engine::ids::encode_routine_id`]).
///
/// `enclosing_member` is the member-trigger discriminator: the UNESCAPED logical
/// name of the field / control / action / dataitem that encloses this routine,
/// `None` for procedures and object-level triggers. Always source it from
/// [`super::ir_walk::ir_enclosing_member`] — passing a raw, still-escaped IR
/// value would mint a different id for the same routine. See
/// [`crate::engine::ids::encode_canonical_routine_key`] for why the append is
/// conditional and why the id's shape must not change.
///
/// `object_key` is the owning object's segment from
/// [`crate::engine::ids::object_key`].
#[allow(clippy::too_many_arguments)]
pub fn compute_routine_id(
    app_guid: &str,
    object_type: &str,
    object_key: &str,
    routine_kind: &str,
    routine_name: &str,
    enclosing_member: Option<&str>,
    request_page: bool,
    parameters: &[ParameterSymbol],
    return_type_text: Option<&str>,
) -> String {
    let param_specs: Vec<ParamSpec> = parameters
        .iter()
        .map(|p| ParamSpec {
            type_text: p.type_text.clone(),
            is_var: p.is_var,
        })
        .collect();
    let normalized_signature_hash =
        crate::engine::ids::normalized_signature_hash(routine_name, &param_specs, return_type_text);
    let key = CanonicalRoutineKey {
        app_guid: app_guid.to_string(),
        object_type: object_type.to_string(),
        object_key: object_key.to_string(),
        routine_kind: routine_kind.to_string(),
        routine_name: routine_name.to_string(),
        normalized_signature_hash,
        enclosing_member: enclosing_member.map(|m| m.to_string()),
        request_page,
    };
    encode_routine_id(&key)
}
