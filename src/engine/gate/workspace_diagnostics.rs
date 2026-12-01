//! `workspace_diagnostics` — port of al-sem `indexWorkspace`'s `workspace.diagnostics`
//! (the FIRST of the six diagnostic sources `analyzeWorkspace` concatenates;
//! al-sem `src/index.ts:157-173`).
//!
//! al-sem assembles `workspace.diagnostics` as:
//!   1. PROVIDER diagnostics (`WorkspaceProvider.collect`, `providers/workspace.ts`)
//!      REMAPPED to `stage: "discover"` — fail-closed errors (multi-app /
//!      id-less / unreadable root `app.json`) and per-file read warnings.
//!   2. INDEX diagnostics (`buildSemanticIndex`, `index/indexer.ts`) — carry their
//!      OWN stage: `index` ("No object declaration found in <rel>"), `parse`
//!      ([PARSER001] native parser unavailable), or `index` (failed-to-index warn).
//!
//! It is computed DETERMINISTICALLY from the command's one read of the workspace
//! (`WorkspaceInputs`, #160) so BOTH the success path (the model's
//! `workspace_diagnostics`, built in `attach_program_calls`) and the fail-closed
//! path (`empty_output_result`) can thread it into the JSON envelope's
//! `diagnostics` array. The index rows come from the program build's own parse
//! (`FreshCoverage::files_without_object`): there is no second parse, and no
//! index row when the build parsed nothing.
//!
//! Determinism: the provider message for the multi-app case sorts the discovered
//! `app.json` absolute paths (al-sem `appJsonPaths.slice().sort()`); the index
//! "No object declaration found" diagnostics are emitted in rel-posix-sorted file
//! order (the same total order `assemble_workspace` ingests). No HashMap/HashSet
//! iteration leaks into the output order.

use std::path::{Path, PathBuf};

use crate::engine::l5::registry::Diagnostic;
use crate::program::inputs::WorkspaceInputs;

/// Compute al-sem's `workspace.diagnostics` for the workspace `inputs` read:
/// PROVIDER diagnostics (remapped to `stage: "discover"`) concatenated with INDEX
/// diagnostics (their own `index`/`parse` stage), in al-sem order.
///
/// `files_without_object` is the program build's list of workspace files that
/// parsed to no object (`FreshCoverage::files_without_object`); `None` when the
/// build failed, which then emits no index row (#160 §4.2.4: no fallback parse).
/// `duplicate_objects` (`FreshCoverage::duplicate_objects`, empty when the
/// build failed): each (kind, id) declared in several files is an error row
/// (ENG-256; alc refuses them, and the program would merge them quietly).
///
/// Engine-never-throws: any read/IO failure degrades to fewer diagnostics, never
/// a panic. Returns an empty vec for a clean sound workspace with objects in every
/// file (the source-only corpus's common case — which is why the 40 goldens have
/// `diagnostics: []`).
pub fn compute_workspace_diagnostics(
    inputs: &WorkspaceInputs,
    files_without_object: Option<&[crate::program::resolve::full::FileWithoutObject]>,
    duplicate_objects: &[crate::program::resolve::full::DuplicateObject],
) -> Vec<Diagnostic> {
    assert!(
        !inputs.build_only,
        "WorkspaceInputs read with build_only: the app.json list was not read"
    );
    let mut out: Vec<Diagnostic> = Vec::new();

    // --- 1. PROVIDER diagnostics (remapped to "discover") ----------------------
    // No root app to analyze (ENG-256): the one refusal every command prints;
    // no source unit, so no index diagnostics follow.
    if let Some(message) = workspace_layout_error(inputs) {
        out.push(Diagnostic {
            severity: "error".to_string(),
            stage: "discover".to_string(),
            message,
        });
        return out;
    }
    // A root app with nested app.json folders: their files are the root app's.
    if let Some(message) = nested_apps_note(inputs) {
        out.push(Diagnostic {
            severity: "info".to_string(),
            stage: "discover".to_string(),
            message,
        });
    }

    // --- 1b. PROVIDER per-file read warnings ------------------------------------
    // The set's `.al` walk (`discover_al_files`, rel-posix-sorted): a read error
    // surfaces as a provider `warning` (remapped to "discover"). A failed walk
    // left the list empty and stops here, as the disk walk did.
    if inputs.al_walk.is_err() {
        return out;
    }
    for f in &inputs.al_files {
        if let Err(e) = &f.text {
            out.push(Diagnostic {
                severity: "warning".to_string(),
                stage: "discover".to_string(),
                message: format!("Could not read {}: {e}", f.abs_path.to_string_lossy()),
            });
        }
    }

    // --- 2. INDEX diagnostics (buildSemanticIndex; their own stage) ------------
    // Per file the program build parsed to NO object declaration, in
    // rel-posix-sorted order: an `info`/`index` "No object declaration found in
    // <rel>" — al-sem `indexer.ts:56-63`. The build's own `al_syntax::parse`, so
    // the diagnostic reflects exactly what the engine sees (incl. objects nested
    // under a `namespace`).
    //
    // GRM-03: a file whose parse FAILED (a syntax error left no object readable)
    // is a `warning`/`parse` row instead, saying its code is missing from the
    // analysis: "No object declaration found" blamed the file for the parser's
    // loss. This row is the WHOLE-object loss only. A file that kept an object but
    // lost code inside it to a syntax error is not here (it has an object): that
    // partial loss is preflight's "N recovered file(s)" (`recovered_files`).
    // GRM-05: grammar 5.4.0 ends `//` comments and `#if` lines at a lone CR too
    // (tree-sitter-al #45), so a CR-only file no longer loses its objects, and a
    // CR-only file with no object and a clean parse is the info row like any
    // comment-only file.
    for f in files_without_object.unwrap_or_default() {
        let rel = &f.rel;
        out.push(if f.parse_failed {
            Diagnostic {
                severity: "warning".to_string(),
                stage: "parse".to_string(),
                message: format!(
                    "Could not parse {rel}: a syntax error left no object declaration \
                     readable, so its code is missing from the analysis"
                ),
            }
        } else {
            Diagnostic {
                severity: "info".to_string(),
                stage: "index".to_string(),
                message: format!("No object declaration found in {rel}"),
            }
        });
    }
    // ENG-256: a (kind, id) declared twice outside every `#if` arm
    // (`definite_duplicate_objects`) is never resolved by a quiet pick.
    for d in duplicate_objects {
        // By number (AL0264) or, for an object with none, by name (AL0197).
        let (what, code, fix) = match &d.key {
            crate::program::node::ObjKey::Id(n) => {
                (format!("{:?} {n}", d.kind), "AL0264", "renumbered")
            }
            crate::program::node::ObjKey::Name(_) => {
                (format!("{:?} \"{}\"", d.kind, d.name), "AL0197", "renamed")
            }
        };
        // A file the parser recovered from a syntax error may show a
        // declaration that is not there.
        let mut recovered: Vec<&str> = d
            .decls
            .iter()
            .filter(|x| x.parse_recovered)
            .map(|x| x.file.as_str())
            .collect();
        recovered.dedup();
        let caveat = if recovered.is_empty() {
            String::new()
        } else {
            format!(
                " ({} has a syntax error, which can produce a false second declaration)",
                recovered.join(", ")
            )
        };
        out.push(Diagnostic {
            severity: "error".to_string(),
            stage: "index".to_string(),
            message: format!(
                "{what} is declared in {} files ({}): alc refuses this ({code}), and al-sem's \
                 answers about it are unreliable until one declaration is removed or {fix}{caveat}",
                d.decls.len(),
                d.files().join(", ")
            ),
        });
    }

    out
}

/// The folders below `workspace` holding an `app.json` (not the root's own),
/// relative and `/`-separated, sorted.
fn app_folders_below(workspace: &Path, app_json_paths: &[PathBuf]) -> Vec<String> {
    let mut found: Vec<String> = app_json_paths
        .iter()
        .filter_map(|p| p.parent()?.strip_prefix(workspace).ok())
        .filter(|rel| !rel.as_os_str().is_empty())
        .map(|rel| {
            rel.components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/")
        })
        .collect();
    found.sort();
    found
}

/// Who reads the refusal, which decides the advice in it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LayoutAdvice {
    /// A command line: run it on another folder.
    Cli,
    /// An editor (the LSP): open another folder.
    Editor,
}

/// The refusal for a folder with no usable root `app.json`, from its parts:
/// `app_json` as [`WorkspaceInputs::app_json_value`] holds it, the
/// `app.json` paths below, and the `.al` walk's error. `None` when the folder
/// is an app (a root `app.json` with a string `id`, the walk done).
fn layout_error_of(
    workspace: &Path,
    app_json: Option<&Result<serde_json::Value, String>>,
    app_json_paths: &[PathBuf],
    walk_error: Option<String>,
    advice: LayoutAdvice,
) -> Option<String> {
    let id = match app_json {
        Some(Ok(v)) => v
            .get("id")
            .and_then(|i| i.as_str())
            .filter(|s| !s.is_empty()),
        _ => None,
    };
    if id.is_some() {
        return walk_error.map(|e| format!("could not list the folder's .al files: {e}"));
    }
    if !workspace.is_dir() {
        return Some("the folder does not exist (or is no folder)".to_string());
    }
    let what = match app_json {
        Some(Ok(_)) => {
            "the folder's app.json has no string `id`, which al-sem needs to identify the app"
                .to_string()
        }
        Some(Err(e)) => format!("the folder's app.json could not be parsed ({e})"),
        None => "the folder holds no readable app.json of its own".to_string(),
    };
    let below = app_folders_below(workspace, app_json_paths);
    Some(match (below.len(), advice) {
        (0, LayoutAdvice::Cli) => {
            format!("{what}; run al-sem on an AL app's folder (the one holding its app.json)")
        }
        (0, LayoutAdvice::Editor) => {
            format!("{what}; open an AL app's folder (the one holding its app.json)")
        }
        (1, LayoutAdvice::Cli) => format!(
            "{what}; it holds one app folder below it: {}. Run al-sem on that folder",
            below[0]
        ),
        (1, LayoutAdvice::Editor) => format!(
            "{what}; it holds one app folder below it: {}. Open that folder",
            below[0]
        ),
        (n, LayoutAdvice::Cli) => format!(
            "{what}; it holds {n} app folders below it: {}. al-sem analyzes one app per run: \
             run it on one of them (for one app's tests against another: \
             `alsem tests <app folder> --test-app <test app folder>`)",
            below.join(", ")
        ),
        (n, LayoutAdvice::Editor) => format!(
            "{what}; it holds {n} app folders below it: {}. Open one of them as the workspace \
             folder",
            below.join(", ")
        ),
    })
}

/// ENG-256: why `inputs`' workspace has no root app to analyze, or `None`.
/// The one refusal every command and analyze print: no readable root
/// `app.json`, a root `app.json` with no string `id`, a folder that does not
/// exist, or an `.al` walk that failed. It names the app folders found below
/// and how to pick one. It names no path for the folder itself (the caller
/// typed it): two spellings of one folder, which a batch reads once, give the
/// same text.
pub fn workspace_layout_error(inputs: &WorkspaceInputs) -> Option<String> {
    layout_error_of(
        &inputs.workspace,
        inputs.app_json_value.as_ref(),
        &inputs.app_json_paths,
        inputs.al_walk.as_ref().err().map(|e| e.to_string()),
        LayoutAdvice::Cli,
    )
}

/// [`workspace_layout_error`] for the LSP, read from disk without the `.al`
/// texts (the root `app.json` and the `app.json` paths only), with an
/// editor's advice. For a root whose snapshot failed to build.
pub fn layout_error_on_disk(workspace: &Path) -> Option<String> {
    let app_json = std::fs::read_to_string(workspace.join("app.json"))
        .ok()
        .map(|t| crate::source_text::parse_app_json(&t).map_err(|e| e.to_string()));
    let mut paths = crate::source_text::count_app_json_paths(workspace);
    paths.sort();
    layout_error_of(
        workspace,
        app_json.as_ref(),
        &paths,
        None,
        LayoutAdvice::Editor,
    )
}

/// ENG-256: a root app holding nested `app.json` folders. alc compiles their
/// `.al` files into the root app, so the model holds them as the root app's;
/// the nested apps' own `app.json` (its id and dependencies) is not read.
pub fn nested_apps_note(inputs: &WorkspaceInputs) -> Option<String> {
    inputs.app_id()?;
    let below = app_folders_below(&inputs.workspace, &inputs.app_json_paths);
    (!below.is_empty()).then(|| {
        format!(
            "nested app folder(s) {}: their .al files are compiled into this app, as alc \
             compiles them, and analyzed as its own; their app.json (id, dependencies) is not read",
            below.join(", ")
        )
    })
}
