//! Workspace-level L2 feature emitter (R1a Task 3).
//!
//! Drives the owned AL syntax IR (`al_syntax::parse` → [`ir_walk`]) over an entire
//! AL workspace and produces the ALLOWLISTED L2 projection
//! ([`features::L2Projection`]) — objects + routines with metadata + per-routine
//! `features`. This is the producer behind `aldump --l2`; it mirrors the golden
//! shape of `scripts/r1a-goldens/<fixture>.l2.golden.json` EXACTLY.
//!
//! The emitter no longer walks the tree-sitter CST: objects, routines, metadata,
//! parameters and per-routine `features` all come from the owned IR (the legacy
//! `project_routine_features` body-walker survives only as the dual_run validation
//! oracle, not on this production path). See `tests/ir_robustness.rs` for the
//! edge-case anti-regression suite that backs the cutover.
//!
//! Discovery + fail-closed layout detection + BOM strip + `.al` sort reproduce
//! R0's `snapshot_workspace` (`engine::snapshot`): a sound workspace is exactly
//! ONE AL app (a readable root `app.json` with a non-empty string `id`, deps
//! under skipped dirs). An unsound layout yields an EMPTY projection.
//!
//! Metadata derivation mirrors al-sem EXACTLY:
//!   - routine `attributes` / `attributesParsed` / `accessModifier` /
//!     `bodyAvailable` / `parseIncomplete`: `src/index/routine-indexer.ts`
//!     (`classifyAndCollectAttributes`, `classifyAccessModifier`) +
//!     `src/index/attribute-from-node.ts` (`attributeInfoFromNode`).
//!   - object `objectSubtype` / `pageType` / `sourceTableName` /
//!     `inherentCommitBehavior`: `src/index/object-indexer.ts` (`indexObjects`,
//!     `readObjectProperty`).
//!
//! R1b/R1c: `controlContext` + `order` + `scopeFrames` ARE now emitted (absent
//! when the CFN walker assigned none; scopeFrames present-with-root when a body
//! tree exists, omitted for TryFunction / no body). FORBIDDEN fields (capability /
//! resourceId / tableId / calleeParameterIsVar / bindingResolution /
//! sourceTableId) remain STRUCTURALLY ABSENT from the serde projection types
//! (`features.rs`), so they can never appear in this output.
//!
//! Output discipline: ONLY JSON goes to stdout (the binary prints it); all
//! logs/warnings go to stderr. The projection carries no absolute paths.

use super::features::{L2Projection, PFeatures, PObject, PRoutine};
use crate::engine::ids::{
    ParamSpec, encode_object_id, normalized_signature_hash, to_stable_object_id,
    to_stable_routine_id_from_parts,
};
use crate::program::body::scope;
use crate::program::resolve::full::FileBindings;
use al_syntax::IdentifierFoldExt;
use std::path::Path;

/// A discovered workspace `.al` file (the shared walk's type).
pub(crate) use crate::source_text::AlFile;

/// Every workspace `.al` file, nested apps included: the program engine's
/// file set (`crate::source_text::discover_al_files`).
pub(crate) fn discover_al_files(workspace: &Path) -> std::io::Result<Vec<AlFile>> {
    crate::source_text::discover_al_files(workspace)
}

/// The stable object id (`{appGuid}:{ObjectType}:{objectKey}`) of a source object:
/// `None` for a kind with no object type ([`ir_walk::ir_object_type`]). The one
/// composition shared by the L2 projection and `--analyze`'s `routine_id`. The key
/// segment is [`ir_walk::ir_object_key`] (#83): the number, or `@` + the name.
///
/// [`ir_walk::ir_object_type`]: crate::program::body::ir_walk::ir_object_type
/// [`ir_walk::ir_object_key`]: crate::program::body::ir_walk::ir_object_key
pub(crate) fn stable_object_id_ir(app_guid: &str, o: &al_syntax::ir::ObjectDecl) -> Option<String> {
    let object_type = crate::program::body::ir_walk::ir_object_type(&o.kind)?;
    Some(to_stable_object_id(&encode_object_id(
        app_guid,
        object_type,
        &crate::program::body::ir_walk::ir_object_key(o),
    )))
}

/// A source routine's stable routine id (alsem's `stableRoutineId`): the
/// canonical, return-type-aware signature hash, plus the enclosing-member
/// discriminator for a member trigger (without it the N `trigger OnAction()`
/// bodies of one page share one id; see `ids::to_stable_routine_id_from_parts`).
/// The one composition shared by the L2 projection and `--analyze`.
pub(crate) fn stable_routine_id_ir(
    stable_object_id: &str,
    r: &al_syntax::ir::RoutineDecl,
) -> String {
    use crate::program::body::ir_walk;
    let param_specs: Vec<ParamSpec> = ir_walk::ir_parameter_symbols(r)
        .iter()
        .map(|p| ParamSpec {
            type_text: p.type_text.clone(),
            is_var: p.is_var,
        })
        .collect();
    let norm_hash = normalized_signature_hash(&r.name, &param_specs, r.return_type.as_deref());
    let enclosing_member = ir_walk::ir_enclosing_member(r);
    to_stable_routine_id_from_parts(
        stable_object_id,
        &norm_hash,
        enclosing_member.as_deref(),
        r.is_request_page_trigger(),
    )
}

/// The shared `.al` decoder: L2/L3 must see the same text as the program engine.
pub(crate) use crate::source_text::read_al_source;

/// The shared root-`app.json` reader (moved to `source_text` in engine-switch S1).
pub(crate) use crate::source_text::read_root_app_guid;

/// Build one fully-populated [`PRoutine`] from an IR routine (features →
/// control-context → operation-order → capabilities), the single shared per-routine
/// path for BOTH [`project_file`] and [`project_named_routine`] so they cannot drift.
/// Returns `None` for a nameless routine.
#[allow(clippy::too_many_arguments)]
fn build_proutine(
    ir_file: &al_syntax::ir::AlFile,
    oi: usize,
    ir_routine: &al_syntax::ir::RoutineDecl,
    object_type: &str,
    object_key: &str,
    stable_object_id: &str,
    source_table_name: Option<&str>,
    app_guid: &str,
    source: &str,
    source_unit_id: &str,
    bindings: &FileBindings,
    next_base_by_id: &mut std::collections::HashMap<
        String,
        crate::program::body::ir_walk::SiteIdBase,
    >,
) -> Option<PRoutine> {
    use crate::program::body::ir_walk;

    let rname = ir_routine.name.clone();
    if rname.is_empty() {
        return None;
    }

    let body_available = ir_routine.body.is_some();
    let parse_incomplete = ir_routine.parse_incomplete;
    let kind = ir_walk::ir_routine_kind(ir_routine);
    let (attributes, attributes_parsed) = ir_walk::ir_attributes(ir_routine, ir_file, source);
    let access_modifier = ir_routine.access_modifier.clone();

    let parameters = ir_walk::ir_parameter_symbols(ir_routine);
    let return_type_text = ir_routine.return_type.clone();
    // The member-trigger discriminator, fed to the internal id below; the
    // stable id takes it from the same `ir_enclosing_member` inside
    // `stable_routine_id_ir`.
    let enclosing_member = ir_walk::ir_enclosing_member(ir_routine);
    let stable_routine_id = stable_routine_id_ir(stable_object_id, ir_routine);
    let routine_id = scope::compute_routine_id(
        app_guid,
        object_type,
        object_key,
        kind,
        &rname,
        enclosing_member.as_deref(),
        ir_routine.is_request_page_trigger(),
        &parameters,
        return_type_text.as_deref(),
    );
    // Engine limits B2 (per-arm ids): a later `#if` arm of the same routine
    // id numbers its sites after the earlier arms, as the model builder does.
    let base = next_base_by_id
        .get(&routine_id)
        .copied()
        .unwrap_or_default();
    let (mut features, _, _, next): (PFeatures, _, _, _) =
        ir_walk::project_routine_features_ir_with(
            ir_file,
            oi,
            ir_routine,
            &routine_id,
            source,
            source_unit_id,
            source_table_name,
            bindings,
            base,
        );
    next_base_by_id.insert(routine_id.clone(), next);

    // R1b: control-context lattice over the CFN skeleton (+ metadata). Populates
    // `controlContext` on each op/callsite (absent when none), including the
    // error-call source-range post-pass. `attributesParsed` names drive the
    // TryFunction guard; `parameters` the by-var Boolean IsHandled eligibility.
    let attr_names_lc: Vec<String> = attributes_parsed
        .iter()
        .filter_map(|a| a.get("name").and_then(|n| n.as_str()))
        .map(|n| n.fold_identifier())
        .collect();
    crate::program::body::control_context::apply_control_contexts(
        &mut features,
        &attr_names_lc,
        &parameters,
    );

    // R1c: operation-order index over the CFN skeleton (+ TryFunction guard).
    // Populates `order` on each op/callsite (absent when the walk produced none) —
    // including the error-call source-range post-pass over the op/callsite records —
    // and the routine's `scopeFrames`.
    crate::program::body::operation_order::apply_operation_order(&mut features, &attr_names_lc);

    let mut routine = PRoutine {
        stable_routine_id,
        name: rname,
        kind: kind.to_string(),
        attributes,
        attributes_parsed,
        access_modifier,
        body_available,
        parse_incomplete,
        features,
        capability_facts_direct: Vec::new(),
        capability_status: crate::program::body::capability::CoverageStatus::Complete,
        capability_reasons: Vec::new(),
        capability_diagnostics: Vec::new(),
    };

    // R1d: direct capability facts. MUST run AFTER controlContext is set (the
    // unreachable filter in `extract_capabilities` reads it).
    apply_capabilities(&mut routine);

    Some(routine)
}

/// ENG-80 (spec §4.1 rule 3, as built): the bare-call verdicts (`FileBindings::bare`) of each
/// app file of `workspace`, by its workspace-relative path, from the program resolution of the
/// same workspace, so the L2 projection reads a bare `Error` as the Model does. Only the
/// verdicts: the parens-less set stays empty, as the L2 projection never read it. Empty when
/// the program build fails (every bare `Error` then reads "may raise"). A refused build
/// (ENG-268, a definite duplicate object) is the `Err`: the projection is refused with it.
fn workspace_bare_verdicts(
    workspace: &Path,
) -> Result<std::collections::HashMap<String, FileBindings>, crate::program::resolve::full::Refusal>
{
    use crate::program::resolve::full::ProgramBuildError;
    use crate::program::resolved::{ProgramScope, ResolvedProgram};
    let inputs = crate::program::inputs::WorkspaceInputs::read(workspace, &Default::default());
    let p = match ResolvedProgram::build(&inputs, ProgramScope::Workspace) {
        Ok(p) => p,
        Err(ProgramBuildError::Refused(r)) => return Err(r),
        Err(ProgramBuildError::Failed(e)) => {
            // Stderr only: the projection is the stdout output (module doc).
            eprintln!(
                "warning: the program build failed ({e}); every bare Error in this L2 \
                 projection reads \"may raise\" (no resolver verdict)"
            );
            return Ok(Default::default());
        }
    };
    let app = p.body().ctx.primary_app_ref;
    Ok(p.body()
        .parenless_calls
        .iter()
        .filter(|((a, _), _)| *a == app)
        .map(|((_, path), b)| {
            (
                path.clone(),
                FileBindings {
                    parenless: Default::default(),
                    bare: b.bare.clone(),
                    // ENG-266: the member verdicts and the resolved mark, as in the Model. This
                    // workspace-scope build cannot see a base in a dependency, so such an
                    // extension's listed site reads `Undecided` here and keeps its platform shape.
                    member: b.member.clone(),
                    // ENG-173: a table procedure's call is a call site, as in the Model.
                    table_procedure: b.table_procedure.clone(),
                    unsure_reads: b.unsure_reads.clone(),
                    // ENG-493: an extension's inherited protected vars, as in the Model.
                    inherited_protected: b.inherited_protected.clone(),
                    // ENG-655: a dataitem trigger's implicit record, as in the Model.
                    dataitem_rec: b.dataitem_rec.clone(),
                    resolved: b.resolved,
                },
            )
        })
        .collect())
}

/// [`workspace_bare_verdicts`] of a one-file `source` (the single-routine entries below),
/// resolved as the only file of a temporary workspace of app `app_guid`. Test-scale: it writes a
/// temporary workspace and builds a program per call (the single-routine entries serve the
/// vector tests; no production path calls them).
fn one_file_bare_verdicts(source: &str, app_guid: &str) -> FileBindings {
    const PATH: &str = "src/L2.al";
    let Ok(dir) = tempfile::tempdir() else {
        return FileBindings::default();
    };
    let app = serde_json::json!({
        "id": app_guid, "name": "L2", "publisher": "L2", "version": "1.0.0.0",
    });
    let written = std::fs::write(dir.path().join("app.json"), app.to_string())
        .and_then(|()| std::fs::create_dir_all(dir.path().join("src")))
        .and_then(|()| std::fs::write(dir.path().join(PATH), source));
    if written.is_err() {
        return FileBindings::default();
    }
    // One file of test-scale source: a refusal (two copies of one object in
    // it) leaves the bindings empty, as a failed build does.
    workspace_bare_verdicts(dir.path())
        .ok()
        .and_then(|mut v| v.remove(PATH))
        .unwrap_or_default()
}

/// Project the L2 `PFeatures` (+ parameters + lowercased attribute names) for a
/// single NAMED routine in a one-file source, driven by the owned IR. Shared by the
/// control-context / operation-order single-routine analyzers (and their vector
/// tests). Mirrors [`build_proutine`]'s per-routine feature setup; returns `None`
/// when the routine isn't found.
pub fn ir_features_for_named_routine(
    source: &str,
    routine_name: &str,
    app_guid: &str,
    source_unit_id: &str,
) -> Option<(PFeatures, Vec<scope::ParameterSymbol>, Vec<String>)> {
    use crate::program::body::ir_walk;
    let ir_file = al_syntax::parse(source);
    let bindings = one_file_bare_verdicts(source, app_guid);
    for (oi, o) in ir_file.objects.iter().enumerate() {
        let Some(object_type) = ir_walk::ir_object_type(&o.kind) else {
            continue;
        };
        let object_key = ir_walk::ir_object_key(o);
        let (_subtype, _page_type, source_table_name, _icb) =
            ir_walk::ir_object_metadata(o, object_type);
        for r in &o.routines {
            if r.name != routine_name {
                continue;
            }
            let kind = ir_walk::ir_routine_kind(r);
            let parameters = ir_walk::ir_parameter_symbols(r);
            let enclosing_member = ir_walk::ir_enclosing_member(r);
            let routine_id = scope::compute_routine_id(
                app_guid,
                object_type,
                &object_key,
                kind,
                &r.name,
                enclosing_member.as_deref(),
                r.is_request_page_trigger(),
                &parameters,
                r.return_type.as_deref(),
            );
            let features = ir_walk::project_routine_features_ir_with(
                &ir_file,
                oi,
                r,
                &routine_id,
                source,
                source_unit_id,
                source_table_name.as_deref(),
                &bindings,
                Default::default(),
            )
            .0;
            // `RoutineDecl.attributes` is ALREADY lowercased by the lowerer, built from
            // the same `attributes_parsed` items — so this equals `build_proutine`'s
            // `attributes_parsed → name → to_lowercase()` set (drives the TryFunction guard).
            let attr_names_lc = r.attributes.clone();
            return Some((features, parameters, attr_names_lc));
        }
    }
    None
}

/// Build the full L2 projection for one source file, driven entirely by the owned
/// AL syntax IR (`al_syntax::parse`). The engine no longer walks the tree-sitter CST
/// here: objects, routines, metadata, parameters and per-routine `features` all come
/// from the IR. Preconditions proven over the r0-corpus before cutover — object set
/// 404/404, routine set 591/591, (type,number,name) 404/404, parse_incomplete 591/591
/// — and feature output is byte-identical to the legacy body_walk on every well-formed
/// routine. Malformed routines (`parse_incomplete`) take the IR's recovery too (it
/// cleanly drops stray ERROR tokens rather than emitting phantom `other` nodes).
fn project_file(
    source: &str,
    app_guid: &str,
    source_unit_id: &str,
    bindings: &FileBindings,
    objects: &mut Vec<PObject>,
    routines: &mut Vec<PRoutine>,
) {
    let ir_file = al_syntax::parse(source);
    // Engine limits B2 (per-arm ids): per file, as the model builder numbers
    // the declarations of one routine id (`workspace::project_ir`).
    let mut next_base_by_id = std::collections::HashMap::new();

    for (oi, o) in ir_file.objects.iter().enumerate() {
        let Some(object_type) = crate::program::body::ir_walk::ir_object_type(&o.kind) else {
            continue;
        };
        let object_key = crate::program::body::ir_walk::ir_object_key(o);
        let name = crate::program::body::ir_walk::ir_object_name(o);

        // Some whenever `ir_object_type` is (checked just above).
        let Some(stable_object_id) = stable_object_id_ir(app_guid, o) else {
            continue;
        };

        let (object_subtype, page_type, source_table_name, inherent_commit_behavior) =
            crate::program::body::ir_walk::ir_object_metadata(o, object_type);

        objects.push(PObject {
            stable_object_id: stable_object_id.clone(),
            name,
            object_type: object_type.to_string(),
            object_subtype,
            page_type,
            source_table_name: source_table_name.clone(),
            inherent_commit_behavior,
        });

        // Interface / ControlAddIn: al-sem's L2 feature projection never modeled
        // these objects' signature-only members as routines (frozen, differential-
        // gated — `tests/differential.rs`'s R1a harness). See the matching, more
        // detailed comment in `program::model::workspace.rs` and `engine::snapshot.rs`
        // (the same shared `al_syntax::lower::collect_routines` fix, receiver-closure
        // plan Task 1, surfaces in every independent IR-consumer that iterates
        // `obj.routines` unconditionally).
        if object_type == "Interface" || object_type == "ControlAddIn" {
            continue;
        }

        for ir_routine in &o.routines {
            if let Some(routine) = build_proutine(
                &ir_file,
                oi,
                ir_routine,
                object_type,
                &object_key,
                &stable_object_id,
                source_table_name.as_deref(),
                app_guid,
                source,
                source_unit_id,
                bindings,
                &mut next_base_by_id,
            ) {
                routines.push(routine);
            }
        }
    }
}

/// R1d emitter wiring: run `extract_capabilities` on the (control-context-set)
/// routine and populate the four sibling-of-`features` capability fields, ordered
/// to match the al-sem golden projection (`r1a-l2-projection.ts`):
///   - `capabilityFactsDirect`: extraction order (positional) — NO sort.
///   - `capabilityReasons`: dedupe + LEXICOGRAPHIC sort on the kebab string
///     (al-sem `Array.from(new Set(reasons)).sort()` — JS string sort, NOT the
///     `CoverageReason` declaration order).
///   - `capabilityDiagnostics`: sort by `(sourceRef, message)`.
fn apply_capabilities(routine: &mut PRoutine) {
    let result = crate::program::body::capability::extract_capabilities(routine);

    let mut reasons = result.reasons;
    // Match al-sem's `.sort()` (lexicographic on the serialized kebab string),
    // not the enum's declaration-order `Ord`.
    reasons.sort_by(|a, b| a.as_str().cmp(b.as_str()));

    let mut diagnostics = result.diagnostics;
    diagnostics.sort_by(|a, b| {
        a.source_ref
            .cmp(&b.source_ref)
            .then_with(|| a.message.cmp(&b.message))
    });

    routine.capability_facts_direct = result.facts;
    routine.capability_status = result.status;
    routine.capability_reasons = reasons;
    routine.capability_diagnostics = diagnostics;
}

/// Build the full L2 projection for a workspace directory.
///
/// Errors: a missing / unreadable workspace surfaces as `Err` for a clean
/// non-zero exit (thin CLI helper — the engine pipeline itself never throws).
/// No root app.json `id` is NOT an error — it yields an EMPTY projection
/// (fail-closed), matching R0. A nested app.json folder's files are the root
/// app's (alc compiles them into it, ENG-256).
pub fn project_workspace(workspace: &Path) -> anyhow::Result<L2Projection> {
    if !workspace.is_dir() {
        anyhow::bail!("workspace is not a directory: {}", workspace.display());
    }

    let empty = || L2Projection {
        objects: Vec::new(),
        routines: Vec::new(),
    };

    // --- fail-closed layout detection (mirrors R0 snapshot_workspace) ----------
    let app_guid = match read_root_app_guid(workspace) {
        Some(g) => g,
        None => {
            eprintln!(
                "fail-closed: no readable root app.json with a string `id` at {} — emitting empty projection",
                workspace.display()
            );
            return Ok(empty());
        }
    };
    // A nested app.json folder's files are the root app's (alc compiles them
    // into it, ENG-256): the walk lists them.

    let files = discover_al_files(workspace)
        .map_err(|e| anyhow::anyhow!("failed to discover .al files: {e}"))?;

    let mut projection = empty();
    // ENG-268: a refused build refuses the projection (no projection, exit
    // failure), never "every bare Error may raise" over a merged program.
    let verdicts = workspace_bare_verdicts(workspace).map_err(|r| anyhow::anyhow!("{r}"))?;
    let no_bindings = FileBindings::default();

    // Sequential parse loop, run on a big-stack thread (T2.1): this CLI path
    // (`aldump`/`alsem`) runs on the process main thread, which has no
    // guaranteed-generous stack — see `big_stack`'s doc. One big-stack thread
    // for the WHOLE loop, not per-file.
    crate::big_stack::run_with_big_stack(|| {
        for file in &files {
            let source = match read_al_source(&file.abs_path) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("warning: skipping {} (read error: {e})", file.rel_posix);
                    continue;
                }
            };
            let source_unit_id = format!("ws:{}", file.rel_posix);
            project_file(
                &source,
                &app_guid,
                &source_unit_id,
                verdicts.get(&file.rel_posix).unwrap_or(&no_bindings),
                &mut projection.objects,
                &mut projection.routines,
            );
        }
    });

    // Top-level: objects sorted by StableObjectId, routines by StableRoutineId.
    projection
        .objects
        .sort_by(|a, b| a.stable_object_id.cmp(&b.stable_object_id));
    projection
        .routines
        .sort_by(|a, b| a.stable_routine_id.cmp(&b.stable_routine_id));

    Ok(projection)
}

/// Project a single NAMED routine from a single-file `source` into a full
/// [`PRoutine`] (features + control-context + operation-order applied, plus the
/// routine-level metadata: `attributes`/`attributesParsed`/`accessModifier`/
/// `bodyAvailable`/`parseIncomplete`). Mirrors the per-routine body of
/// [`project_file`] EXACTLY — it is the single-routine entry point used by the
/// R1d capability vector tests (which need a fully-populated `PRoutine`, with
/// `controlContext` set so the unreachable filter fires, plus the internal-id
/// `op*`/`cs*` witness references that the capability facts carry).
///
/// Returns `None` when the named routine isn't found in any object.
///
/// Like [`project_file`] this is now driven entirely by the owned AL syntax IR —
/// no tree-sitter CST walk.
pub fn project_named_routine(
    source: &str,
    routine_name: &str,
    app_guid: &str,
    source_unit_id: &str,
) -> Option<PRoutine> {
    let ir_file = al_syntax::parse(source);
    let bindings = one_file_bare_verdicts(source, app_guid);

    for (oi, o) in ir_file.objects.iter().enumerate() {
        let Some(object_type) = crate::program::body::ir_walk::ir_object_type(&o.kind) else {
            continue;
        };
        let object_key = crate::program::body::ir_walk::ir_object_key(o);
        // Some whenever `ir_object_type` is (checked just above).
        let Some(stable_object_id) = stable_object_id_ir(app_guid, o) else {
            continue;
        };

        let (_, _, source_table_name, _) =
            crate::program::body::ir_walk::ir_object_metadata(o, object_type);

        // The first declaration of the name: its ids start at 0.
        let mut next_base_by_id = std::collections::HashMap::new();
        for ir_routine in &o.routines {
            if ir_routine.name != routine_name {
                continue;
            }
            if let Some(routine) = build_proutine(
                &ir_file,
                oi,
                ir_routine,
                object_type,
                &object_key,
                &stable_object_id,
                source_table_name.as_deref(),
                app_guid,
                source,
                source_unit_id,
                &bindings,
                &mut next_base_by_id,
            ) {
                return Some(routine);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    /// Engine limits B2 (per-arm ids): the L2 projection numbers a routine's
    /// two `#if` arms apart, as the model builder does. Arm A's insert is
    /// `op0`, arm B's modify `op1` (after arm A's one op), each anchored on its
    /// own arm's line. Break: `build_proutine` walks every declaration from
    /// `SiteIdBase::default()` -> both are `op0`.
    #[test]
    fn l2_numbers_two_arms_apart() {
        const SRC: &str = r#"table 50330 "L2A T"
{
    fields { field(1; "No."; Integer) { } }
}

codeunit 50330 "L2A Work"
{
#if A
    procedure Work()
    var
        T: Record "L2A T";
    begin
        T.Insert();
    end;
#else
    procedure Work()
    var
        T: Record "L2A T";
    begin
        T.Modify();
    end;
#endif
}
"#;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("app.json"),
            r#"{"id":"b2b2b2b2-0000-4000-8000-0000000000c2","name":"L2A","publisher":"t","version":"1.0.0.0"}"#,
        )
        .unwrap();
        std::fs::write(dir.path().join("Work.al"), SRC).unwrap();
        let l2 = super::project_workspace(dir.path()).unwrap();
        let ops: Vec<(String, u32)> = l2
            .routines
            .iter()
            .filter(|r| r.name == "Work")
            .map(|r| {
                let o = &r.features.record_operations[0];
                let (_, n) = o.id.rsplit_once('/').unwrap();
                (n.to_string(), o.source_anchor.start_line)
            })
            .collect();
        let line_of = |t: &str| SRC.lines().position(|l| l.contains(t)).unwrap() as u32;
        assert_eq!(
            ops,
            vec![
                ("op0".to_string(), line_of("T.Insert();")),
                ("op1".to_string(), line_of("T.Modify();")),
            ],
            "each arm numbers its own op, the second after the first"
        );
    }

    /// ENG-80 review F4: `project_workspace` looks a file's verdicts up by the discovered
    /// `rel_posix`; the program keys them by its own `virtual_path`. The two must agree, or every
    /// bare `Error` in that file silently reads "may raise". Fixture: a nested folder, a space and
    /// a capital in the path. Break: key the map by the file name only -> the lookup misses.
    #[test]
    fn eng80_bare_verdict_keys_match_the_discovered_paths() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("app.json"),
            r#"{"id":"e8000000-0000-4000-8000-0000000000a4","name":"K","publisher":"K","version":"1.0.0.0"}"#,
        )
        .unwrap();
        let rel = "src/Sub Dir/My Codeunit.al";
        std::fs::create_dir_all(dir.path().join("src/Sub Dir")).unwrap();
        std::fs::write(
            dir.path().join(rel),
            "codeunit 50398 \"K\"\n{\n    procedure P() begin Error('x'); end;\n}\n",
        )
        .unwrap();
        let files = super::discover_al_files(dir.path()).unwrap();
        assert_eq!(
            files
                .iter()
                .map(|f| f.rel_posix.as_str())
                .collect::<Vec<_>>(),
            [rel],
            "precondition: one discovered file"
        );
        let verdicts = super::workspace_bare_verdicts(dir.path()).expect("not refused");
        let b = verdicts
            .get(&files[0].rel_posix)
            .unwrap_or_else(|| panic!("no verdicts under {rel}: keys {:?}", verdicts.keys()));
        assert_eq!(
            b.bare.values().copied().collect::<Vec<_>>(),
            [crate::program::resolve::full::PlatformVerdict::Platform]
        );
    }
}
