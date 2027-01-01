//! L3 record-type resolution — Rust port of al-sem's
//! `src/resolve/record-types.ts` (`resolveRecordTypes` + `recordTableNameOf`).
//!
//! Three passes over each routine's record vars + ops, plus implicit `Rec`/`xRec`
//! resolution via the object's "effective own table":
//!   1. declared record vars → resolve `tableName` against the symbol table.
//!   2. record ops → derive `tableId` from the matching record var; then the
//!      lexical-scope fallback over `features.variables` (FIRST-wins / innermost
//!      declaration wins on a name collision; params → locals → globals order
//!      means locals always shadow globals) for still-unset ops.
//!   3. implicit `Rec`/`xRec` ops (still unset) → the effective-own-table for
//!      Table / Page / TableExtension / PageExtension, NEVER overriding an
//!      explicit local `Rec` that pass (1)/(2) already resolved.
//!
//! Quoted identifiers (#240): every object/table name and every reference the
//! lookups match is LOGICAL (a quoted name's `""` is one `"`), unescaped once where
//! it is produced, so the lookups (which lower-case) compare logical with logical.
//! Limit: `implements_interfaces` and `ModelPageControl.target` stay raw; no lookup
//! reads them.
//!   - `record_table_name_of` strips surrounding quotes from `declaredType`, then
//!     unescapes.
//!   - `extendsTargetName` / `sourceTableName` / record variable `tableName` are
//!     stored already-stripped and logical by their producers (`project_ir`,
//!     `ir_walk`, the ABI projection), then passed as is to `table_by_name` /
//!     `object_by_type_name`.

use super::symbol_table::SymbolTable;
use super::workspace::{ModelObject, ModelRecordOperation, ModelRecordVariable, ModelRoutine};
use al_syntax::IdentifierFoldExt;

use crate::program::body::features::PCallee;
use crate::program::body::node_util::strip_quotes;

/// A source range: (start line, start column), (end line, end column).
type SourceSpan = ((u32, u32), (u32, u32));

/// ENG-192: the source ranges of the `asserterror` statements in `tree`, or `None` when one has
/// no range. A statement inside one may never run (an error before it), though nothing branches.
fn assert_error_ranges(
    tree: Option<&crate::program::body::features::PCFNNode>,
) -> Option<Vec<SourceSpan>> {
    fn walk(n: &crate::program::body::features::PCFNNode, out: &mut Vec<SourceSpan>) -> Option<()> {
        if matches!(
            n.path_hint(),
            Some(crate::program::body::features::PathHint::AssertError)
        ) {
            let (sl, sc, el, ec) = n.source_range?;
            out.push(((sl, sc), (el, ec)));
        }
        for c in [&n.condition_leaves, &n.children, &n.else_children]
            .into_iter()
            .flatten()
            .flatten()
        {
            walk(c, out)?;
        }
        Some(())
    }
    let mut out = Vec::new();
    if let Some(t) = tree {
        walk(t, &mut out)?;
    }
    Some(out)
}

/// The RecordRefs (as [`op_variable_lc`] keys them) a `R.Get(Id)` binds in `routine`: a record
/// operation, not a call site, so the call-site scan of the first pass does not see it (ENG-160).
/// It may move the RecordRef to the RecordId's table, physical or not: no derived temp state
/// holds across it.
fn moved_by_get(
    routine: &ModelRoutine,
) -> std::collections::HashSet<crate::program::model::recref_alias::HolderKey> {
    use crate::program::model::recref_alias::{HolderScope, RecRefBind, bind_sites};
    let scope = HolderScope::of(routine);
    bind_sites(routine)
        .iter()
        .filter(|s| s.how == RecRefBind::Get)
        .filter_map(|s| scope.text(s.receiver).map(|h| h.key))
        .collect()
}

/// ENG-145: whether something other than the pass's own `Open`/`GetTable` calls on it may rebind
/// the RecordRef `v` (ENG-176: a [`HolderKey`]) in `routine`, so no temp state may be
/// derived for it: an alias of it (`A := v` or `v := A`, a Variant included; `A.GetTable(Phys)`
/// rebinds `v` too, measured on BC 28.4; a parameter, global or array holder may be aliased
/// already, `AliasClasses::for_routine`), any assignment to it (`v := GetRef()`), or a call
/// receiving it as an argument, `this.v` included (a callee may `GetTable` it: by `var`, or
/// through the record the passed handle shares). The ONE predicate both temp-derivation passes
/// read, so they cannot drift apart again.
///
/// [`HolderKey`]: crate::program::model::recref_alias::HolderKey
fn may_be_rebound_elsewhere(
    routine: &ModelRoutine,
    aliases: &crate::program::model::recref_alias::AliasClasses,
    v: crate::program::model::recref_alias::HolderKey,
    shadowed: &crate::program::model::recref_alias::ShadowedBuiltins,
) -> bool {
    // Every side and argument is source text, resolved by the routine's scope (ENG-176).
    let scope = crate::program::model::recref_alias::HolderScope::of(routine);
    let names = |t: &str| scope.text(t).is_some_and(|h| h.key == v);
    aliases.has_alias(v)
        || routine
            .var_assignments
            .iter()
            .any(|a| names(&a.lhs_text))
        || routine
            .call_sites
            .iter()
            .any(|cs| {
                crate::program::model::recref_alias::may_keep_argument(routine, cs, shadowed)
                    && cs.argument_texts.iter().any(|a| names(a))
            })
        // ENG-175: a leaf of a ternary receiver or argument may be the handle a call rebinds
        // (`(B ? R : S).Open(T)`) or hands on (BC 28.4: the chosen branch's handle).
        || routine
            .call_sites
            .iter()
            .any(|cs| cs.ternary_holders().iter().any(|a| names(a)))
        // sol round 2: a record retained elsewhere (a parameter, a global, a call's result, one
        // kept by an earlier call) may be rebound by any later place that may run user code: a
        // call, or a record operation that fires a trigger or a table event (ENG-159; Fable's
        // N2 on ENG-160: `R.Open(T, true); S.Move(); R.Delete()` on a parameter R kept by a
        // store, both temp passes read this predicate).
        || crate::program::model::recref_alias::user_code_points(routine, shadowed)
            .into_iter()
            .any(|p| aliases.rebinds_at(v, p.runs))
}

/// ENG-176: the RecordRef variable an operation's or call's receiver text names, by the
/// routine's scope (`own`, `globals`: `RoutineVariables`' two lists).
fn holder_of(
    own: &[crate::program::model::workspace::ModelVariable],
    globals: &[crate::program::model::workspace::ModelVariable],
    raw: &str,
) -> Option<crate::program::model::recref_alias::HolderKey> {
    crate::program::model::recref_alias::HolderScope::new(own, globals)
        .text(raw)
        .map(|h| h.key)
}

/// An operation's receiver as a variable-name key: the body pass keeps the
/// receiver's raw text, so a quoted name (`"Job Ledger Entry".Modify()`) is
/// matched LOGICAL (quotes stripped, `""` one `"`), lowercased, as variable
/// names are stored. A quoted receiver missed its variable, so its table and
/// temp state stayed unknown. An array element `Recs[1]` is an op on the array
/// variable (ENG-12, L36), and `this.X` on the global `X` (ENG-12). ENG-176: resolved by the
/// routine's scope (`own`, `globals`: `RoutineVariables`' lists): the variable's own folded name,
/// or `""` (no variable's name) for a global a local hides, whose name is the local's, or a text
/// that names no variable but a plain name.
pub(crate) fn op_variable_lc(
    own: &[crate::program::model::workspace::ModelVariable],
    globals: &[crate::program::model::workspace::ModelVariable],
    raw: &str,
) -> String {
    let scope = crate::program::model::recref_alias::HolderScope::new(own, globals);
    match scope.text(raw) {
        Some(h) => {
            let n = &scope.variable(h.key).name;
            if scope.logical(n) == Some(h.key) {
                n.clone()
            } else {
                String::new()
            }
        }
        // Not a declared variable (an implicit `Rec`, a record the variables list leaves out):
        // its plain name, as before.
        None => crate::program::model::recref_alias::strip_parens(raw)
            .trim_matches('"')
            .replace("\"\"", "\"")
            .fold_identifier(),
    }
}

/// Extract the TABLE NAME from a record variable's `declaredType` string.
///
///   `Record "Sales Line"`   → `Sales Line`
///   `Record Customer`       → `Customer`
///   `Record "X" temporary`  → `X`
///   `Record Ns.Sub."X"`     → `X`
///
/// Returns `None` for non-record types (e.g. `Integer`, `Codeunit "Foo"`).
/// Strips a trailing ` temporary` modifier, then unquotes the remaining name.
pub fn record_table_name_of(declared_type: &str) -> Option<String> {
    let trimmed = declared_type.trim();
    // Match a leading `Record` keyword (case-insensitive), word-bounded.
    let lower = trimmed.fold_identifier();
    if !lower.starts_with("record") {
        return None;
    }
    let rest_bytes = &trimmed[6..]; // "record".len() == 6 (ASCII)
    // Word-boundary check: the char after `record` must NOT be alphanumeric/_.
    if let Some(c) = rest_bytes.chars().next()
        && (c.is_alphanumeric() || c == '_')
    {
        return None;
    }
    let mut rest = rest_bytes.trim().to_string();
    // Strip a trailing ` temporary` modifier (case-insensitive, with leading ws).
    rest = strip_trailing_temporary(&rest);
    // The table of a namespace-qualified type (`Record Microsoft.Manufacturing.
    // Capacity."Capacity Ledger Entry"`, as Base Application declares them) is
    // its last segment, as receiver typing reads it. The whole dotted path was
    // taken as the name: no table resolved, and the record's writes named no
    // table at all.
    let rest = crate::program::resolve::receiver::strip_namespace(rest.trim());
    if rest.is_empty() {
        return None;
    }
    // The LOGICAL name (#240): a quoted name's `""` is one `"`. Source text and a
    // dependency's already-quoted parameter type (`Record "A""B"`) keep the escape;
    // a dependency's Full-shape type text (`Record "<Subtype>"`) never holds a `"`
    // inside the quotes, so the unescape is a no-op there.
    let name = crate::program::body::scope::unescape_al_identifier(strip_quotes(rest).trim());
    if name.is_empty() { None } else { Some(name) }
}

/// Strip a trailing `\s+temporary\s*$` (case-insensitive) — mirrors TS
/// `rest.replace(/\s+temporary\s*$/i, "")`. `program::resolve::receiver` has
/// a VERBATIM DUPLICATE of this function for its identical Record-type-name
/// parsing — NOT consolidated here via an import because
/// `src/program/resolve` is enforced L3-independent (see
/// `tests/program_resolve_harness.rs`'s
/// `resolve_module_has_no_stray_engine_l3_l2_imports` guard). Both copies
/// shared the same char-boundary panic/mis-parse bug (T2.4); if this logic
/// changes again, update `receiver.rs`'s copy too.
///
/// Char-boundary safe by construction: never computes a byte offset from a
/// RE-CASED copy of the string and slices the ORIGINAL with it. That old
/// approach panics whenever a character's `to_lowercase()` byte length
/// differs from its own (e.g. `ẞ`, U+1E9E, 3 bytes → `ß`, 2 bytes) and, even
/// where it doesn't panic, silently misjudges the whitespace boundary for
/// characters that GROW under lowering (e.g. Turkish `İ`, U+0130, 2 bytes →
/// `i̇`, 3 bytes), leaving a real `İ Temporary` table name un-stripped.
/// Instead this walks `char_indices()` on the original string directly and
/// ASCII-folds each char against the literal ASCII word "temporary" (a
/// faithful port of the TS `/i` flag, itself a simple ASCII fold for a
/// pure-ASCII pattern) — every byte offset used to slice comes straight from
/// `trimmed_end`, so it is always a valid char boundary.
fn strip_trailing_temporary(s: &str) -> String {
    const WORD: &str = "temporary";
    let trimmed_end = s.trim_end();
    let indices: Vec<(usize, char)> = trimmed_end.char_indices().collect();
    let word_len = WORD.chars().count();
    if indices.len() <= word_len {
        // No room for a preceding whitespace char — `\s+temporary` needs one.
        return trimmed_end.to_string();
    }
    let tail_start = indices.len() - word_len;
    let tail_matches = indices[tail_start..]
        .iter()
        .zip(WORD.chars())
        .all(|(&(_, c), w)| c.eq_ignore_ascii_case(&w));
    if !tail_matches || !indices[tail_start - 1].1.is_whitespace() {
        return trimmed_end.to_string();
    }
    let word_byte_start = indices[tail_start].0;
    trimmed_end[..word_byte_start].to_string()
}

/// Resolve a source-table / extends-target reference — which may be a table NAME
/// (native AL source: `SourceTable = "Service Invoice Header"`) OR a table NUMBER
/// (dependency `.app` symbols emit `SourceTable` / extends targets as the table's
/// object number, e.g. `"5992"`) — to its internal `ModelTable.id`. A numeric ref is
/// routed through the `Table` object-number index to recover the table name, then
/// to the `ModelTable`. Returns `None` when nothing resolves (out-of-source table).
fn resolve_table_ref_to_id(symbols: &SymbolTable, from: &str, table_ref: &str) -> Option<String> {
    // ENG-194: a name or number binds as seen from `from` (the referencing app
    // guid): `SymbolTable::table_by_name_from` / `table_by_number_from`.
    if let Ok(number) = table_ref.trim().parse::<i64>() {
        // Numeric (dep-symbol) form, by number as the resolver binds a number
        // (sol r1: no LAST-wins object-number index first).
        return symbols
            .table_by_number_from(from, number)
            .map(|t| t.id.clone());
    }
    symbols
        .table_by_name_from(from, table_ref)
        .map(|t| t.id.clone())
}

/// ENG-99: replace every routine's shared global record-variable rows by one resolved row per
/// raw row: pass 1's `table_id` (from the row's `table_name`, which depends on nothing but the
/// symbols) set once, on a NEW row, so the raw row (the session row cache holds it) is never
/// written. Routines that shared a raw row share its resolved row; `#if`-split declarations
/// own different raw rows, so they never share. Every later write is per routine
/// ([`resolve_routine_record_types`], copy-on-write), in its existing pass.
pub(crate) fn share_resolved_globals(routines: &mut [ModelRoutine], symbols: &SymbolTable) {
    use std::sync::Arc;
    // Raw row's address -> (the raw row, held alive so its address is never reused while
    // the map lives; its resolved row).
    let mut resolved: std::collections::HashMap<
        *const ModelRecordVariable,
        (Arc<ModelRecordVariable>, Arc<ModelRecordVariable>),
    > = std::collections::HashMap::new();
    for r in routines.iter_mut() {
        // A shared global row belongs to one object declaration, so to one app.
        let app = r.app_guid.clone();
        for v in r.record_variables.iter_mut() {
            if v.scope.as_deref() != Some("global") {
                continue;
            }
            let (_, row) = resolved.entry(Arc::as_ptr(v)).or_insert_with(|| {
                let mut row = (**v).clone();
                if let Some(tid) = row
                    .table_name
                    .as_deref()
                    .and_then(|t| resolve_table_ref_to_id(symbols, &app, t))
                {
                    row.table_id = Some(crate::program::body::features::shared_table_text(&tid));
                }
                (Arc::clone(v), Arc::new(row))
            });
            *v = Arc::clone(row);
        }
    }
}

/// Run the 3-pass record-type resolution over one routine, mutating each record
/// var / op's resolved `table_id` (internal TableId; the L3 dump projects it as a
/// StableTableId). Mirrors `resolveRecordTypes`'s per-routine body EXACTLY.
/// `shadowed`: the record built-ins some table of the program declares as a procedure
/// ([`ShadowedBuiltins`](crate::program::model::recref_alias::ShadowedBuiltins)).
pub fn resolve_routine_record_types(
    routine: &mut ModelRoutine,
    object: Option<&ModelObject>,
    symbols: &SymbolTable,
    shadowed: &crate::program::model::recref_alias::ShadowedBuiltins,
) {
    // A PageExtension's `Rec` is its BASE page's (#302 CR1): read the base page's
    // flag, within the extension's app's closure (ENG-194, sol r2): known only
    // when every `#if` alternative of the one page agrees
    // (`SymbolTable::base_page_temporary`, Fable r4).
    let page_temp = |o: &ModelObject| match o.object_type.as_str() {
        "PageExtension" => symbols.base_page_temporary(o),
        _ => o.source_table_temporary,
    };
    let temporary = object.and_then(page_temp);
    // ENG-848: the workspace builder marks a page's row where the routine may declare its own `Rec`. That says
    // something on a surely temporary page only; elsewhere the row is a stored record's again, before the
    // operations below copy its state.
    let on_page =
        object.is_some_and(|o| matches!(o.object_type.as_str(), "Page" | "PageExtension"));
    if on_page && temporary != Some(true) {
        for variable in routine.record_variables.iter_mut() {
            if variable.is_implicit_rec && variable.temp_state.kind == "unknown" {
                std::sync::Arc::make_mut(variable).temp_state =
                    crate::program::body::scope::ts_known(false);
            }
        }
    }

    // --- pass 1: resolve declared record variables ---------------------------
    // name (lowercased) -> index into record_variables, for matching ops below.
    use std::collections::HashMap;
    // ENG-194: every table name below binds as seen from the routine's app.
    let app = routine.app_guid.clone();
    let mut var_index_by_name: HashMap<String, usize> = HashMap::new();
    for (i, variable) in routine.record_variables.iter_mut().enumerate() {
        // intentionally last-wins — record_variables has no name duplicates at this layer (Task 3 global-promotion must preserve this invariant)
        var_index_by_name.insert(variable.name.fold_identifier(), i);
        if let Some(table_name) = &variable.table_name {
            // `resolve_table_ref_to_id` accepts a NAME or a NUMBER — a synthetic
            // implicit `Rec` seeded from a codeunit `TableNo = <number>` carries the
            // number string, which `table_by_name` alone could not resolve.
            if let Some(tid) = resolve_table_ref_to_id(symbols, &app, table_name)
                && variable.table_id.as_deref() != Some(tid.as_str())
            {
                // ENG-99: only a change writes, so a shared global row the declaration's
                // pre-pass resolved (`share_resolved_globals`) stays shared.
                std::sync::Arc::make_mut(variable).table_id =
                    Some(crate::program::body::features::shared_table_text(&tid));
            }
        }
    }

    // --- pass 2a: resolve record ops against their declaring record var ------
    // Task 3 (temp-state): besides tableId, (re)derive `op.temp_state` from the
    // matched record var. After global promotion, `record_variables` carries the
    // object-global record vars (their Known(true/false) temp signal the L2 body
    // walk never saw — it only knew params/locals), so a member-var op like
    // `Files.DeleteAll()` now resolves to the global's Known(true) instead of the
    // L2-forwarded Unknown (the CDO false-critical root cause). `record_variables`
    // is NAME-UNIQUE here (promotion skips shadowed globals), so the last-wins
    // `var_index_by_name` map above resolves each name to its single (innermost,
    // because shadowed globals were never added) record var — honoring AL
    // shadowing without needing first-wins.
    let (own, globals) = (routine.variables.own(), routine.variables.globals());
    for op in routine.record_operations.iter_mut() {
        if let Some(&vi) =
            var_index_by_name.get(&op_variable_lc(own, globals, &op.record_variable_name))
        {
            let variable = &routine.record_variables[vi];
            op.record_variable_id = Some(variable.id.to_string());
            if let Some(tid) = &variable.table_id {
                op.table_id = Some(tid.to_string());
            }
            op.temp_state.set(Some(variable.temp_state.clone()));
        }
    }

    // --- pass 2b: lexical-scope fallback over features.variables --------------
    // FIRST-wins on a name collision (innermost declaration wins). `routine.variables`
    // is ordered params → locals → globals, so the first entry for a name is the
    // innermost (param/local) scope. Using `.entry().or_insert()` means a later
    // global with the same name is silently ignored rather than clobbering the
    // local — the correct AL lexical-scope rule, and a prerequisite for the
    // tempState backfill (Task 3) that promotes globals into the list.
    // The unset guard below is essential — never override a tableId pass (1)/(2a)
    // already set.
    let mut variable_decl_by_name: HashMap<String, String> = HashMap::new();
    for v in routine.variables.iter() {
        variable_decl_by_name
            .entry(v.name.fold_identifier())
            .or_insert(v.declared_type.clone());
    }
    for op in routine.record_operations.iter_mut() {
        if op.table_id.is_some() {
            continue;
        }
        let name = op_variable_lc(
            routine.variables.own(),
            routine.variables.globals(),
            &op.record_variable_name,
        );
        let Some(decl) = variable_decl_by_name.get(&name) else {
            continue;
        };
        // An array of records: its element type (ENG-12, L36). An element of a
        // `temporary` array is temporary, one of a local array without the keyword is
        // stored (ENG-1026); any other state stays unknown.
        let element = crate::record_ops::array_element_type(decl);
        let temporary = element.is_some_and(crate::program::model::workspace::declares_temporary);
        let mut variables = routine.variables.own().iter();
        if temporary {
            // ENG-1026: a `var` parameter is its caller's array, whatever the keyword says. No call
            // tells what it hands over, so that stays undecided.
            let mut params = routine.parameters.iter();
            let of_caller = params.find(|p| p.is_var && p.name.eq_fold_identifier(&name));
            op.temp_state.set(Some(match of_caller {
                Some(p) => crate::program::body::scope::ts_param_dependent(p.index),
                None => crate::program::body::scope::ts_known(true),
            }));
        } else if element.is_some_and(|e| record_table_name_of(e).is_some())
            // Declared once: no other build may say `temporary`.
            && variables.any(|v| v.name == name && v.fixed_local.is_some())
        {
            op.temp_state
                .set(Some(crate::program::body::scope::ts_known(false)));
        }
        let Some(table_name) = record_table_name_of(crate::record_ops::receiver_type_of(decl))
        else {
            continue;
        };
        if let Some(table) = symbols.table_by_name_from(&app, &table_name) {
            op.table_id = Some(table.id.clone());
        }
    }

    // --- pass 3: implicit Rec/xRec via the object's effective own table -------
    // NEVER overrides an explicit local `Rec` (the unset guard). The effective
    // own table:
    //   Table          → the table itself (object.name).
    //   Page           → the declared SourceTable (object.source_table_name).
    //   TableExtension → the EXTENDED table (object.extends_target_name).
    //   PageExtension  → the base page's SourceTable (resolve the base page via the
    //                    extends target, then read ITS source_table_name).
    let own_table_id: Option<String> = match object {
        Some(obj) => match obj.object_type.as_str() {
            // ENG-194: a table's own `Rec` is that table, never another of its
            // name; by name only when no row carries its own id.
            "Table" => {
                let own = format!("{}/table/{}", obj.app_guid, obj.object_number);
                match symbols.table_by_id(&own) {
                    Some(t) => Some(t.id.clone()),
                    None => resolve_table_ref_to_id(symbols, &app, &obj.name),
                }
            }
            "Page" => obj
                .source_table_name
                .as_deref()
                .and_then(|st| resolve_table_ref_to_id(symbols, &app, st)),
            "TableExtension" => symbols.base_table_of(obj).map(|t| t.id.clone()),
            // ENG-194 (sol r1): the base page as the extension's app sees it.
            "PageExtension" => symbols.base_page_of(obj).and_then(|base_page| {
                let st = base_page.source_table_name.as_deref()?;
                // Fable r1 S4: the base page's `SourceTable` is written in the
                // base page's app, so it binds as that app sees it.
                resolve_table_ref_to_id(symbols, &base_page.app_guid, st)
            }),
            _ => None,
        },
        None => None,
    };

    if let Some(own_id) = &own_table_id {
        // ENG-246: the implicit record's own name too (a reserved one when a declared `Rec` shadows it).
        let implicit_names: Vec<String> = routine
            .record_variables
            .iter()
            .filter(|v| v.is_implicit_rec)
            .map(|v| v.name.fold_identifier())
            .collect();
        // ENG-246 (Fable r1 F7): only the implicit record (by its row) and an undeclared `xRec`; a declared `Rec` or
        // `xRec` whose table did not resolve is not the object's own record.
        let xrec_declared = declares_xrec(routine);
        for op in routine.record_operations.iter_mut() {
            if op.table_id.is_some() {
                continue;
            }
            let name = op.record_variable_name.fold_identifier();
            if !implicit_names.contains(&name) && (name != "xrec" || xrec_declared) {
                continue;
            }
            op.table_id = Some(own_id.clone());
        }
        // d22 FN fix: the IMPLICIT `Rec` record VARIABLE (registered at L2 with no
        // table_name so it never hijacks the extends resolution above) gets its
        // table_id from the SAME effective-own-table, so field accesses on the
        // implicit Rec resolve their table (d22 FlowField check, etc.). Only fills
        // an unresolved `rec`/`xrec` var — never overrides a declared one.
        for rv in routine.record_variables.iter_mut() {
            if rv.table_id.is_some() {
                continue;
            }
            // ENG-246 (F7): the implicit row only, never a declared `Rec`/`xRec` row.
            if !rv.is_implicit_rec {
                continue;
            }
            // ENG-99: copy-on-write (a shared global named `Rec` is filled for this routine).
            std::sync::Arc::make_mut(rv).table_id =
                Some(crate::program::body::features::shared_table_text(own_id));
        }
    }

    // --- pass: a LOCAL RecordRef bound to one table only (round-2 c02) --------
    //
    // Every binding of the RecordRef in the routine (`Open(<table literal>)`,
    // `GetTable(<record var>)`) is provable (`recordref_table`, read from the
    // IR at assembly) and names the same table: its operations are that
    // table's, as the program resolver's `recordref_constant_table` decides for
    // the edges. A binding that resolves to no table, or two tables, leaves the
    // ops unresolved (a write on a table not resolved, as before).
    if !routine.recordref_bindings.is_empty() {
        let mut resolved: HashMap<String, String> = HashMap::new();
        for (var, bindings) in &routine.recordref_bindings {
            let mut table: Option<String> = None;
            let mut ok = true;
            for b in bindings {
                let t = match b {
                    crate::program::recordref_table::Binding::Table {
                        reference,
                        namespace,
                        ..
                    } => {
                        let id = resolve_table_ref_to_id(symbols, &app, reference);
                        let found = id.and_then(|id| symbols.table_by_id(&id));
                        (symbols.in_written_namespace(&app, found, namespace.as_deref()))
                            .map(|t| t.id.clone())
                    }
                    crate::program::recordref_table::Binding::GetTable(v) => routine
                        .record_variables
                        .iter()
                        .find(|rv| rv.name.eq_fold_identifier(v))
                        .and_then(|rv| rv.table_id.as_deref().map(str::to_string)),
                };
                match (t, &table) {
                    (Some(t), None) => table = Some(t),
                    (Some(t), Some(x)) if t == *x => {}
                    _ => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok && let Some(t) = table {
                resolved.insert(var.clone(), t);
            }
        }
        for op in routine.record_operations.iter_mut() {
            if op.table_id.is_none()
                && let Some(t) = resolved.get(&op_variable_lc(
                    routine.variables.own(),
                    routine.variables.globals(),
                    &op.record_variable_name,
                ))
            {
                op.table_id = Some(t.clone());
            }
        }
    }

    // --- pass: RecordRef GetTable / OpenTemporary local-only tempState (Task 12 / G6) ----
    //
    // A RecordRef variable (declaredType == "RecordRef") has NO associated table, so passes
    // 1–3 above never touch its record ops (they leave temp_state = Unknown). Two forms CAN
    // set it deterministically, but ONLY when the call is unconditional (no branching in the
    // routine at all AND the call site is not inside a loop):
    //
    //   RecRef.Open(no, true)  → Known(true)   (OpenTemporary form)
    //   RecRef.Open(no)        → Known(false)  (no second arg ⇒ non-temporary)
    //   RecRef.Open(no, false) → Known(false)  (explicit false)
    //   RecRef.GetTable(SomeRec) → SomeRec's tempState (from record_variables by name)
    //
    // SOUNDNESS: only set Known(true) from exactly `Open(_, true)` or GetTable of a
    // Known(true) source.  Anything uncertain (conditional, in-loop, unknown second arg,
    // unknown source var) → leave Unknown (conservative; never wrongly Known(true)).
    //
    // The derivation only fires when has_branching == false so we don't need to inspect
    // individual call-site control contexts (which are not yet populated at this stage).
    if !routine.has_branching {
        // Build set of RecordRef var names (lc) from the routine's variable list. Not a global
        // (ENG-160, Fable): any routine of the object a call reaches may rebind it between
        // the routine's own `Open` and an operation (`Helper()` doing `G.Get(Id)`).
        let recordref_var_names: std::collections::HashSet<String> = routine
            .variables
            .iter()
            .filter(|v| {
                v.declared_type.fold_identifier() == "recordref"
                    && (v.is_parameter || v.scope.as_deref() == Some("local"))
            })
            .map(|v| v.name.fold_identifier())
            .collect();

        if !recordref_var_names.is_empty() {
            // Build the record-var temp map (lc name → temp state) for GetTable: a known one, or
            // the caller's for a `var` parameter declared `temporary` (ENG-1026).
            let declared = |i: Option<u32>| {
                let mut params = routine.parameters.iter();
                params.any(|p| Some(p.index) == i && p.declared_temporary)
            };
            let record_var_temp: HashMap<String, crate::program::body::features::PTempState> =
                routine
                    .record_variables
                    .iter()
                    .filter(|rv| {
                        rv.temp_state_known_value().is_some() || declared(rv.parameter_index)
                    })
                    .map(|rv| (rv.name.fold_identifier(), rv.temp_state.clone()))
                    .collect();

            // ENG-192: every `Open`/`GetTable` of a RecordRef var, each with the temp state it
            // leaves (`None`: unknown). An operation reads the LAST of them before it: one temp
            // state per variable gave a later `Open`'s state to the operations before it
            // (`Open(T); Insert(); Close(); Open(T, true)` answered `no` for the physical write;
            // Fable on ENG-191) and kept an earlier state past an `Open` it could not read. One
            // inside a loop reaches the operations before it on the next iteration: such a
            // variable derives nothing. `Close`/`Clear` need no entry: an operation after one and
            // before the next bind runs on an unbound RecordRef, a runtime error, never a write.
            type Bind = (
                (u32, u32),
                Option<crate::program::body::features::PTempState>,
            );
            let mut binds: HashMap<crate::program::model::recref_alias::HolderKey, Vec<Bind>> =
                HashMap::new();
            let mut in_loop: std::collections::HashSet<
                crate::program::model::recref_alias::HolderKey,
            > = std::collections::HashSet::new();
            let scope = crate::program::model::recref_alias::HolderScope::of(routine);
            // The `asserterror` blocks' source ranges (`None`: one without a range, so any bind
            // may be in one).
            let assert_errors = assert_error_ranges(routine.statement_tree.as_deref());
            // ENG-176: the variable itself, by the routine's scope (sol: a quoted or spaced
            // receiver was missed by text): a whole RecordRef parameter or local, never a global
            // or an element.
            let own_recordref = |text: &str| {
                scope
                    .text(text)
                    .filter(|h| !h.indexed)
                    .map(|h| h.key)
                    .filter(|&k| {
                        matches!(k, crate::program::model::recref_alias::HolderKey::Own(_))
                            && recordref_var_names.contains(&scope.variable(k).name)
                    })
            };
            for cs in &routine.call_sites {
                // A bind takes effect when the call ENDS: its own arguments run before it
                // (`R.Open(T, true, F(R.Insert()))`'s Insert reads the bind before; Fable r1).
                let at = (cs.source_anchor.end_line, cs.source_anchor.end_column);
                let crate::program::body::features::PCallee::Member { receiver, method } =
                    &cs.callee
                else {
                    continue;
                };
                let Some(receiver_key) = own_recordref(receiver) else {
                    continue;
                };
                let method_lc = method.fold_identifier();
                // In a loop it reaches the operations before it on the next iteration; under
                // `asserterror` it may never run (an error before it in the block; `asserterror`
                // is no branching to this pass; Fable r1): either way, positions say nothing.
                if matches!(method_lc.as_str(), "open" | "gettable")
                    && (!cs.loop_stack.is_empty()
                        || assert_errors
                            .as_ref()
                            .is_none_or(|rs| rs.iter().any(|&(s, e)| s <= at && at <= e)))
                {
                    in_loop.insert(receiver_key);
                }
                match method_lc.as_str() {
                    "open" => {
                        // RecRef.Open(no)        → Known(false)
                        // RecRef.Open(no, false) → Known(false)
                        // RecRef.Open(no, true)  → Known(true)
                        // RecRef.Open(no, <other>) → Unknown from here on (conservative)
                        let second_arg =
                            cs.argument_texts.get(1).map(|t| t.trim().fold_identifier());
                        let ts = match second_arg.as_deref() {
                            None => Some(crate::program::body::scope::ts_known(false)),
                            Some("false") => Some(crate::program::body::scope::ts_known(false)),
                            Some("true") => Some(crate::program::body::scope::ts_known(true)),
                            Some(_) => None, // non-literal second arg → conservative Unknown
                        };
                        binds.entry(receiver_key).or_default().push((at, ts));
                    }
                    "gettable" => {
                        // RecRef.GetTable(SomeRec) → inherit SomeRec's tempState.
                        // First arg must be a bare identifier naming a known record var; any
                        // other GetTable leaves the state Unknown from here on.
                        // ENG-176: a whole variable by the scope, named as its record variable is
                        // (a global a local hides is the local's name: no match).
                        let state = cs
                            .argument_texts
                            .first()
                            .and_then(|source_name| {
                                scope
                                    .text(source_name)
                                    .filter(|h| !h.indexed)
                                    .map(|h| h.key)
                                    .filter(|&k| scope.logical(&scope.variable(k).name) == Some(k))
                                    .map(|k| scope.variable(k).name.clone())
                            })
                            .and_then(|source_lc| record_var_temp.get(&source_lc).cloned());
                        binds.entry(receiver_key).or_default().push((at, state));
                    }
                    _ => {}
                }
            }

            // ENG-145: a RecordRef something else may rebind (an alias, an assignment, a call it
            // is passed to) keeps no derived temp state.
            let aliases =
                crate::program::model::recref_alias::AliasClasses::for_routine(routine, shadowed);
            let moved = moved_by_get(routine);
            binds.retain(|&v, _| {
                !in_loop.contains(&v)
                    && !may_be_rebound_elsewhere(routine, &aliases, v, shadowed)
                    && !moved.contains(&v)
            });
            // The state an operation at `at` reads: the last bind before it; nothing before the
            // first.
            let state_at = |k: crate::program::model::recref_alias::HolderKey, at: (u32, u32)| {
                binds
                    .get(&k)?
                    .iter()
                    .filter(|(p, _)| *p < at)
                    .max_by_key(|(p, _)| *p)?
                    .1
                    .clone()
            };

            // Apply derived temp states to matching record ops.
            let targets: Vec<Option<crate::program::model::recref_alias::HolderKey>> = routine
                .record_operations
                .iter()
                .map(|op| {
                    holder_of(
                        routine.variables.own(),
                        routine.variables.globals(),
                        &op.record_variable_name,
                    )
                })
                .collect();
            let states: Vec<Option<crate::program::body::features::PTempState>> = routine
                .record_operations
                .iter()
                .zip(&targets)
                .map(|(op, key)| {
                    let at = (op.source_anchor.start_line, op.source_anchor.start_column);
                    key.and_then(|k| state_at(k, at))
                })
                .collect();
            for (op, ts) in routine.record_operations.iter_mut().zip(states) {
                if let Some(ts) = ts {
                    op.temp_state.set(Some(ts));
                }
            }
        }
    }

    // --- pass: a LOCAL RecordRef only ever opened temporary, with branching ----
    //
    // The pass above needs a routine with no branching, since it reads one Open
    // per variable. A local RecordRef whose EVERY `Open` is `Open(_, true)` holds
    // a temporary table on every path, branches or not: an op before any Open is a
    // runtime error, not a write. Only when nothing else can bind it: no
    // `GetTable`/`Copy`, no assignment to it, and never passed as an argument
    // (a callee could open it otherwise). Without this, a buffer opened temporary
    // beside a `case` made its `RecRef.Insert` a write to an unknown, possibly
    // persistent, table. Not in a body with no control tree: a statement it lost may bind it (ENG-1026).
    if routine.has_branching && routine.statement_tree.is_some() {
        let locals: Vec<crate::program::model::recref_alias::HolderKey> = routine
            .variables
            .own()
            .iter()
            .enumerate()
            .filter(|(_, v)| {
                v.declared_type.trim().eq_fold_identifier("recordref")
                    && !v.is_parameter
                    && v.scope.as_deref() == Some("local")
            })
            .map(|(i, _)| crate::program::model::recref_alias::HolderKey::Own(i as u32))
            .collect();
        // ENG-145: an alias (`A := RR`, either side; a Variant holds the reference too) can
        // rebind it (`A.GetTable(Phys)`).
        let aliases =
            crate::program::model::recref_alias::AliasClasses::for_routine(routine, shadowed);
        // Its binds (`recref_alias::RecRefBind`, the one list; ENG-160: `Get(Id)` may move it to
        // a physical table, and `Copy` keeps its temporary state), receivers keyed as the
        // operations are (`op_variable_lc`: `"My R".Get(…)` is `MyR`'s, Fable on ENG-160).
        use crate::program::model::recref_alias::{RecRefBind, bind_sites};
        let sites = bind_sites(routine);
        let own = routine.variables.own();
        let globals = routine.variables.globals();
        let always_temp: std::collections::HashSet<crate::program::model::recref_alias::HolderKey> =
            locals
                .into_iter()
                .filter(|&v| {
                    if may_be_rebound_elsewhere(routine, &aliases, v, shadowed) {
                        return false;
                    }
                    let mut opened = false;
                    for site in &sites {
                        if holder_of(own, globals, site.receiver) != Some(v) {
                            continue;
                        }
                        match site.how {
                            RecRefBind::Open => {
                                let temp = site
                                    .args
                                    .get(1)
                                    .is_some_and(|t| t.trim().eq_fold_identifier("true"));
                                if !temp {
                                    return false;
                                }
                                opened = true;
                            }
                            RecRefBind::GetTable | RecRefBind::Get => return false,
                            RecRefBind::Close => {}
                        }
                    }
                    opened
                })
                .collect();
        if !always_temp.is_empty() {
            for op in routine.record_operations.iter_mut() {
                if holder_of(own, globals, &op.record_variable_name)
                    .is_some_and(|k| always_temp.contains(&k))
                {
                    op.temp_state
                        .set(Some(crate::program::body::scope::ts_known(true)));
                }
            }
        }
    }

    // --- FINAL override pass (Task 4 / G3, RV-8): table-level temp precedence --
    //
    // "One precedence rule everywhere: table-level temp (`TableType = Temporary`)
    // ⇒ Known(true) REGARDLESS of var modifier or a stamped PD(i)."
    //
    // Runs AFTER ALL table_id resolution above (declared vars, ops, lexical
    // fallback, AND implicit Rec/xRec pass-3), so `table_id` is FINAL — including
    // implicit-Rec ops in a Table object's own triggers. For each record op whose
    // resolved table is `is_temporary`, force `temp_state = Known(true)`; apply the
    // same to the matching record VARIABLE (so a by-var PARAM of a temp table
    // reports Known(true), not the PD(i) stamped at L2 — RV-8).
    //
    // PRECEDENCE: the table-level override WINS over everything (keyword,
    // no-keyword, by-value, by-var, PD). It is purely ADDITIVE toward Known(true)
    // — it only UPGRADES; it NEVER downgrades a Known(true) to false and NEVER
    // forces Known(false). The only signal is the exact structural `TableType`
    // property, so the upgrade is sound.
    for op in routine.record_operations.iter_mut() {
        let Some(tid) = &op.table_id else { continue };
        if symbols.table_by_id(tid).is_some_and(|t| t.is_temporary) {
            op.temp_state
                .set(Some(crate::program::body::scope::ts_known(true)));
            if op.op == "Truncate" {
                op.declared_temporary = Some(true);
            }
        }
    }
    for variable in routine.record_variables.iter_mut() {
        let Some(tid) = &variable.table_id else {
            continue;
        };
        let is_temp = symbols.table_by_id(tid).map(|t| t.is_temporary) == Some(true);
        if is_temp {
            mark_known_temp(variable);
        }
    }
    // ...and an argument passing the implicit `Rec`/`xRec` (#272): it has no table
    // id of its own, its table is pass 3's own table.
    if own_table_id
        .as_deref()
        .and_then(|t| symbols.table_by_id(t))
        .is_some_and(|t| t.is_temporary)
    {
        mark_implicit_rec_bindings(routine, &crate::program::body::scope::ts_known(true));
    }

    // --- routine ENTRY-guard override (G-2 Part 2) -----------------------------
    //
    // `if not <X>.IsTemporary[()] then Error(...)` or `then exit` as the
    // routine's FIRST executable statement (`ir_entry_temp_guard` in
    // ir_walk.rs) PROVES `<X>` is temporary for the rest of the body, which
    // does not run otherwise,
    // so every op it performs on `<X>` only ever runs on a temp record. Force
    // `Known(true)` on `<X>`'s ops + matching record var (the runtime-guard
    // analog of the structural `TableType = Temporary` override above).
    // What stands inside the guard, in `Error`'s arguments, runs for a stored
    // record: such a call (ENG-1090) or op (ENG-759) keeps the state it has.
    //
    // Purely ADDITIVE toward Known(true) — never downgrades, never forces
    // Known(false). Only the EXACT entry-guard shape sets the receiver; any
    // deviation left it `None` (conservative — detectors keep firing).
    if let Some(guard) = routine.entry_temp_guard.clone() {
        let guard_receiver = guard.receiver.as_str();
        let after_guard = |at: &crate::program::body::features::PAnchor| guard.is_before(at);
        for op in routine.record_operations.iter_mut() {
            if op.record_variable_name.eq_fold_identifier(guard_receiver)
                && after_guard(&op.source_anchor)
            {
                op.temp_state
                    .set(Some(crate::program::body::scope::ts_known(true)));
            }
        }
        let mut on_bare_calls = false;
        for variable in routine.record_variables.iter_mut() {
            if variable.name.eq_fold_identifier(guard_receiver) {
                on_bare_calls |= variable.is_implicit_rec;
                // A guarded global is copied for this routine only (ENG-99).
                mark_known_temp(variable);
            }
        }
        // Under a `with` no argument has a name and no receiver a state (`names_opaque`).
        let known = crate::program::body::scope::ts_known(true);
        for cs in routine.call_sites.iter_mut() {
            // A body without a statement tree keeps its arguments as they are: no reader trusts its order.
            if routine.statement_tree.is_none() || !after_guard(&cs.source_anchor) {
                continue;
            }
            for b in &mut cs.argument_bindings {
                if b.source_variable_name.as_deref() == Some(guard_receiver) {
                    b.source_temp_state = Some(known.clone());
                }
            }
            let on_it = match &cs.callee {
                PCallee::Member { receiver, .. } => {
                    strip_quotes(receiver.trim()).eq_fold_identifier(guard_receiver)
                }
                PCallee::Bare { .. } => on_bare_calls,
                _ => false,
            };
            if on_it && cs.receiver_temp_state.is_some() {
                cs.receiver_temp_state = Some(known.clone());
            }
        }
    }

    // --- page SourceTableTemporary override (Task 5 / G4, RV-8) ---------------
    //
    // A page declared `SourceTableTemporary = true` always loads its SourceTable
    // as a temporary copy — the implicit `Rec` and `xRec` are ALWAYS temporary.
    // When `object.source_table_temporary == Some(true)`, force `Known(true)` on
    // every record op on the implicit `rec` / `xrec` and on the implicit `Rec` row.
    //
    // Purely ADDITIVE toward Known(true) — never downgrades. Runs after the
    // table-level override so both can apply independently; they compose without
    // interference (both only upgrade → Known(true), never downgrade).
    //
    // ENG-1201: the base's name doesn't say which page this `Rec` is on, so it may be temporary. A state
    // proven temporary above stays.
    // ENG-848: nor is it known whether `Rec` is the page's where the routine may declare its own (the workspace
    // builder marks the row). A global can't have the name, also not a protected one of the base page.
    let hidden = (routine.record_variables.iter())
        .any(|v| v.is_implicit_rec && v.temp_state.kind == "unknown");
    let unsure = object
        .is_some_and(|o| o.object_type == "PageExtension" && symbols.base_name(o).is_none())
        || hidden && temporary == Some(true);
    if unsure || temporary == Some(true) {
        let known = crate::program::body::scope::ts_known(true);
        let state = if unsure {
            crate::program::body::ir_walk::ts_unknown()
        } else {
            known.clone()
        };
        let names_opaque = routine.names_opaque;
        // Only the IMPLICIT `Rec` / `xRec` (#302 F5): a declared param, local or
        // global of that name is its own record, temporary only if declared so.
        // ENG-246: the implicit `Rec` by its row, under its own name (`Rec`, or a reserved one when a declared `Rec`
        // shadows it: the bare operations carry that name).
        let implicit_names: Vec<String> = routine
            .record_variables
            .iter()
            .filter(|v| v.is_implicit_rec)
            .map(|v| v.name.fold_identifier())
            .collect();
        let xrec_declared = declares_xrec(routine);
        for op in routine.record_operations.iter_mut() {
            let name = &op.record_variable_name;
            if implicit_names.contains(&name.fold_identifier())
                || (name.eq_fold_identifier("xrec") && !xrec_declared)
            {
                if unsure && op.temp_state.get_with(names_opaque) == Some(&known) {
                    continue;
                }
                op.temp_state.set(Some(state.clone()));
                if op.op == "Truncate" && !unsure {
                    op.declared_temporary = Some(true);
                }
            }
        }
        // The implicit Rec record VARIABLE (d22 FN registration) must agree —
        // on a SourceTableTemporary page it is genuinely temporary. Without this the
        // L2-default Known(false) would wrongly mark a temp-page Rec as physical.
        for variable in routine.record_variables.iter_mut() {
            if variable.is_implicit_rec && variable.temp_state != known {
                std::sync::Arc::make_mut(variable).temp_state = state.clone();
            }
        }
        // ...and so must a call argument that passes the implicit Rec/xRec.
        mark_implicit_rec_bindings(routine, &state);
        // ENG-848: ...and the record that `Rec.Fill()` runs on, but not in a routine with a `with`, where `Rec` may be
        // a field. The call where `Rec` may be another record keeps its state: `Rec.Fill()` has a stored record's,
        // `xRec.Fill()` none. ENG-1306: a bare `Fill()` runs on the same record when it is the table's procedure.
        // Any other bare call has no use for the state, and one whose procedure the build chooses is open anyway.
        let sure = !unsure && !names_opaque;
        for cs in routine.call_sites.iter_mut().filter(|_| sure) {
            let on_it = match &cs.callee {
                PCallee::Member { receiver, .. } => {
                    let name = receiver.trim();
                    implicit_names.contains(&name.fold_identifier())
                        || (name.eq_fold_identifier("xrec") && !xrec_declared)
                }
                PCallee::Bare { .. } => true,
                _ => false,
            };
            if on_it {
                cs.receiver_temp_state = Some(known.clone());
            }
        }
    }

    // Last, so no temp pass above overrides it.
    for op in routine.record_operations.iter_mut() {
        record_link_operation(op);
    }
}

/// ENG-479: a link-family operation (`AddLink`, `CopyLinks`, `DeleteLink`,
/// `DeleteLinks`) writes the Record Link table, not its receiver's: its table
/// is Record Link, and `AddLink`/`DeleteLink`/`DeleteLinks` write it even on a
/// temporary record (measured on BC 28.4; `CopyLinks` onto a temporary target
/// writes nothing, so it keeps its receiver's state).
pub(crate) fn record_link_operation(op: &mut ModelRecordOperation) {
    if !crate::record_ops::writes_record_link(&op.op) {
        return;
    }
    op.table_id = Some(crate::engine::ids::encode_table_id(
        crate::program::model::platform_natives::SYSTEM_APP,
        crate::record_ops::RECORD_LINK_TABLE_NUMBER,
    ));
    if crate::record_ops::link_write_ignores_temp(&op.op) {
        op.temp_state
            .set(Some(crate::program::body::scope::ts_known(false)));
    }
}

/// Whether `xRec` is a variable here, a record or (ENG-1307) one of another type such as a `RecordRef`, so not the
/// object's own record.
fn declares_xrec(routine: &ModelRoutine) -> bool {
    let records = routine.record_variables.iter();
    (records.filter(|v| !v.is_implicit_rec).map(|v| &*v.name))
        .chain(routine.variables.iter().map(|v| &*v.name))
        .any(|name| name.eq_fold_identifier("xrec"))
}

/// Set a record variable's temp state to `Known(true)`. ENG-99: a row may be the object
/// declaration's shared global, so it is written only when it changes, through
/// `Arc::make_mut`: a change copies that row for this routine, and no other routine sees it.
fn mark_known_temp(variable: &mut std::sync::Arc<ModelRecordVariable>) {
    let known = crate::program::body::scope::ts_known(true);
    if variable.temp_state != known {
        std::sync::Arc::make_mut(variable).temp_state = known;
    }
}

/// Force `Known(true)` on every argument binding that passes the implicit
/// `Rec`/`xRec`: a callee's `var` record param bound to it writes the temporary
/// copy. Such a binding has no record-variable or table id, so the overrides that
/// key on those cannot reach it; without this, L2's state (none, or the L2-default
/// `Known(false)`) reads as physical to d39's G-13 skip, the L4 PD substitution
/// and the capability cone. ENG-1201: or force `state`, not known, on each that isn't `Known(true)`.
fn mark_implicit_rec_bindings(
    routine: &mut ModelRoutine,
    state: &crate::program::body::features::PTempState,
) {
    let known = Some(crate::program::body::scope::ts_known(true));
    for cs in routine.call_sites.iter_mut() {
        for b in cs.argument_bindings.iter_mut() {
            if b.source_kind == "implicit-rec" && b.source_temp_state != known {
                b.source_temp_state = Some(state.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #302 F5: on a `SourceTableTemporary` page, the override marks the IMPLICIT
    /// `Rec` (row and ops) temporary, never a declared `Rec` of the same name. The
    /// precondition is stated by hand: the same row, once with `is_implicit_rec`
    /// set and once without; `xRec` is never declared here, so its op is
    /// temporary in both cases.
    #[test]
    fn page_temp_override_spares_a_declared_rec() {
        use crate::program::body::features::PAnchor;
        use crate::program::body::scope::ts_known;
        use crate::program::model::workspace::{ModelRecordOperation, ModelRecordVariable};
        let page = ModelObject {
            id: "app/Page/1".to_string(),
            app_guid: "app".to_string(),
            object_type: "Page".to_string(),
            object_number: 1,
            object_key: "1".to_string(),
            name: "Temp Page".to_string(),
            source_table_name: None,
            extends_target_name: None,
            namespace: Default::default(),
            implements_interfaces: None,
            interface_bases: Vec::new(),
            interface_members: Vec::new(),
            object_subtype: None,
            page_type: None,
            inherent_commit_behavior: None,
            inherent_commit_behavior_conditional: false,
            source_table_temporary: Some(true),
            real_record_tables: Vec::new(),
            page_controls: Vec::new(),
            single_instance: None,
            editable: None,
            insert_allowed: None,
            modify_allowed: None,
            delete_allowed: None,
            source_anchor: None,
            declaration_only_routines: Vec::new(),
            run_actions: None,
            enum_impls: None,
            enum_values: Vec::new(),
            declared_refs: None,
        };
        let symbols = SymbolTable::build(std::slice::from_ref(&page), &[]);
        let op = |name: &str| ModelRecordOperation {
            id: format!("op/{name}"),
            op: "FindSet".to_string(),
            record_variable_name: name.to_string(),
            record_variable_id: None,
            table_id: None,
            temp_state: crate::program::model::workspace::OpTemp::new(Some(ts_known(false))),
            field_arguments: None,
            source_anchor: PAnchor {
                source_unit_id: "ws:p.al".into(),
                start_line: 0,
                start_column: 0,
                end_line: 0,
                end_column: 0,
                syntax_kind: "x".into(),
            },
            loop_stack: Vec::new(),
            field_argument_infos: None,
            in_until_condition: false,
            in_statement_position: false,
            run_trigger: None,
            modify_all_field: None,
            transfer_fields_source: None,
            receiver_is_record_ref: false,
            flow_field_reads: Vec::new(),
            dataset_reason: None,
            delete_events_subscribed: false,
            declared_temporary: None,
        };
        let temp = Some(ts_known(true));
        // (is_implicit_rec, expected: Rec row temp, Rec op temp, xRec op temp)
        for (implicit, want) in [(true, (true, true, true)), (false, (false, false, true))] {
            let mut r = crate::engine::l4::db_effect_solver::tests::pd_routine("r");
            r.object_type = "Page".to_string();
            r.record_variables = vec![std::sync::Arc::new(ModelRecordVariable {
                id: "r/rv/rec".into(),
                name: "Rec".to_string(),
                table_name: None,
                table_id: None,
                is_parameter: false,
                parameter_index: None,
                temp_state: ts_known(false),
                scope: None,
                is_receiver: false,
                is_implicit_rec: implicit,
            })];
            r.record_operations = vec![op("Rec"), op("xRec")];
            resolve_routine_record_types(
                &mut r,
                Some(&page),
                &symbols,
                &crate::program::model::recref_alias::ShadowedBuiltins::none(),
            );
            let got = (
                r.record_variables[0].temp_state == ts_known(true),
                r.record_operations[0].temp_state.get(&r) == temp.as_ref(),
                r.record_operations[1].temp_state.get(&r) == temp.as_ref(),
            );
            assert_eq!(got, want, "is_implicit_rec = {implicit}");
        }
        // ENG-1201: a page extension with no known base: not known, but what the entry guard proves.
        // An argument keeps what is proven too, and a `Truncate` isn't one on a declared temporary table.
        // DISCRIMINATION: red without `unsure`, without each of the three checks for a state proven
        // temporary (operation, variable, argument), and without the one at `Truncate`.
        let extension = ModelObject {
            object_type: "PageExtension".to_string(),
            source_table_temporary: None,
            ..page.clone()
        };
        for (guard, want) in [(None, None), (Some("Rec".to_string()), Some(true))] {
            let mut r = crate::engine::l4::db_effect_solver::tests::pd_routine("r");
            r.object_type = "PageExtension".to_string();
            r.entry_temp_guard = guard.map(|receiver| {
                Box::new(crate::program::body::ir_walk::EntryTempGuard {
                    receiver,
                    end: (0, 0),
                })
            });
            r.record_operations = vec![op("Rec")];
            r.record_operations[0].op = "Truncate".to_string();
            let argument = |state| crate::program::body::features::PCallArgumentBinding {
                parameter_index: 0,
                source_kind: "implicit-rec".into(),
                source_variable_name: Some("Rec".to_string()),
                source_record_variable_id: None,
                source_parameter_index: None,
                caller_source_parameter_is_var: None,
                source_temp_state: Some(ts_known(state)),
                argument_anchor: r.record_operations[0].source_anchor.clone(),
            };
            let mut call = crate::engine::l5::test_support::call_site("c", "Save", Vec::new());
            call.argument_bindings = vec![argument(false), argument(true)];
            r.call_sites = vec![call];
            r.record_variables = vec![std::sync::Arc::new(ModelRecordVariable {
                id: "r/rv/rec".into(),
                name: "Rec".to_string(),
                table_name: None,
                table_id: None,
                is_parameter: false,
                parameter_index: None,
                temp_state: ts_known(false),
                scope: None,
                is_receiver: false,
                is_implicit_rec: true,
            })];
            resolve_routine_record_types(
                &mut r,
                Some(&extension),
                &symbols,
                &crate::program::model::recref_alias::ShadowedBuiltins::none(),
            );
            let on_op = r.record_operations[0].temp_state.get(&r).unwrap().value;
            let got = (on_op, r.record_variables[0].temp_state.value);
            assert_eq!(got, (want, want));
            assert_eq!(r.record_operations[0].declared_temporary, None);
            let arguments = r.call_sites[0].argument_bindings.iter();
            let arguments: Vec<_> = arguments
                .map(|b| b.source_temp_state.as_ref().unwrap().value)
                .collect();
            assert_eq!(arguments, [None, Some(true)]);
        }
    }

    #[test]
    fn record_table_name_of_basics() {
        assert_eq!(
            record_table_name_of("Record Customer").as_deref(),
            Some("Customer")
        );
        assert_eq!(
            record_table_name_of("Record \"Sales Line\"").as_deref(),
            Some("Sales Line")
        );
        assert_eq!(
            record_table_name_of("Record \"X\" temporary").as_deref(),
            Some("X")
        );
        assert_eq!(
            record_table_name_of("Record Customer temporary").as_deref(),
            Some("Customer")
        );
        // #240: the logical name, a `""` unescaped once (a trailing one too).
        assert_eq!(
            record_table_name_of("Record \"A\"\"B\" temporary").as_deref(),
            Some("A\"B")
        );
        assert_eq!(
            record_table_name_of("Record \"Q \"\"X\"\"\"").as_deref(),
            Some("Q \"X\"")
        );
        assert_eq!(record_table_name_of("Integer"), None);
        assert_eq!(record_table_name_of("Codeunit \"Foo\""), None);
        assert_eq!(record_table_name_of("RecordRef"), None);
        assert_eq!(record_table_name_of("Record"), None);
        // Parity landmine: `Record temporary` has NO whitespace BEFORE
        // "temporary" once `Record` is consumed, so TS's `/\s+temporary\s*$/i`
        // does NOT match — rest stays "temporary" and is returned verbatim (the
        // table name "temporary"). Reproduce, don't "fix".
        assert_eq!(
            record_table_name_of("Record temporary").as_deref(),
            Some("temporary")
        );
        // With a real name + trailing modifier the strip DOES fire.
        assert_eq!(
            record_table_name_of("Record  Item   temporary  ").as_deref(),
            Some("Item")
        );
    }

    // -- T2.4 (3): strip_trailing_temporary char-boundary safety --

    #[test]
    fn strip_trailing_temporary_unicode_prefix_no_space_does_not_panic() {
        // "ẞ" (U+1E9E, 3 UTF-8 bytes) lowercases to "ß" (2 bytes). The old
        // implementation sliced the ORIGINAL string with a byte offset computed
        // from the LOWERCASED copy — panics mid-char when "ẞ" sits directly
        // against "temporary" (no separating whitespace, so `\s+temporary`
        // shouldn't strip anyway; the point is reaching that decision must not
        // panic).
        assert_eq!(strip_trailing_temporary("ẞtemporary"), "ẞtemporary");
    }

    #[test]
    fn strip_trailing_temporary_turkish_i_strips_correctly() {
        // "İ" (Turkish dotted capital I, U+0130, 2 bytes) lowercases to "i̇"
        // (i + combining dot above, 3 bytes) — GROWS. The old byte-math bug
        // computed a boundary that landed on the wrong byte, so the
        // "preceded by whitespace" check failed and " temporary" was silently
        // left unstripped. Must correctly strip "temporary" (trailing
        // whitespace before the word is kept, same as the other cases below —
        // callers `.trim()` the result).
        assert_eq!(strip_trailing_temporary("İ temporary"), "İ ");
    }

    #[test]
    fn strip_trailing_temporary_normal_cases_regression() {
        assert_eq!(
            strip_trailing_temporary("Sales Header Temporary"),
            "Sales Header "
        );
        assert_eq!(strip_trailing_temporary("Sales Header"), "Sales Header");
        assert_eq!(strip_trailing_temporary("temporary"), "temporary");
        assert_eq!(strip_trailing_temporary("X  TEMPORARY"), "X  ");
    }
}
