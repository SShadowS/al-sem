//! Policy CLI pipeline — ports al-sem `src/cli/policy.ts` (`runPolicyCheck` /
//! `runPolicyExplain`) and the `runPolicy` wrapper in `policy-engine.ts`.
//!
//! Drives the workspace analysis (same path as `events`: assemble → resolve →
//! detector context), builds the policy model-input view, runs the engine, and
//! formats the result. Policy resolution mirrors the CLI:
//!   1. `--no-policy` → "disabled" (policyVersion 0).
//!   2. `--policy <path>` → "explicit:<workspace-relative path>".
//!   3. auto-detect `al-sem.policy.yaml` / `.yml` in the workspace →
//!      "auto:<workspace-relative path>".
//!   4. bundled default → "default".
//!
//! `policySource`'s path component is ALWAYS relative to the analyzed workspace
//! root (forward slashes on every platform, no drive letters, no `.`/`..`
//! segments) — never an absolute machine path, which would be a reproducibility
//! defect in product output. A policy file outside the workspace root falls back
//! to its bare filename. See `workspace_relative` below.

use std::path::{Path, PathBuf};

use crate::engine::batch::job::{
    Doc, Job, JobFailure, PlanPart, ResolveCx, SideDoc, SideIx, ViewCx, ViewDemand, ViewFailure,
    ViewNeeds, WorkspaceRead,
};
use crate::engine::batch::output::{JobOutput, WriteAction};
use crate::engine::gate::policy::format_policy::{
    format_policy_human, format_policy_json, format_policy_sarif,
};
use crate::engine::gate::policy::policy_engine::{
    PolicyDiagnostic, PolicyModel, PolicyRunResult, possible_overloads, routines_with_facts_read,
    run_policy_engine,
};
use crate::engine::gate::policy::policy_loader::{
    BUNDLED_DEFAULT_POLICY_YAML, LoadResult, load_policy_from_file, load_policy_from_input,
    load_policy_from_string,
};
use crate::engine::gate::policy::policy_types::{NotJudged, PolicyDoc, Rule, predicate_to_json};
use crate::engine::gate::policy::unknown_names::UnknownNames;
use crate::engine::gate::run::{analyzer_diagnostics_of_view, diagnostic_lines};
use crate::engine::l5::detectors::default_detectors;
use crate::engine::session::{Cell, policy_plan, raw_only_for, with_ways};
use crate::program::inputs::{PolicyOrigin, PolicyRequest, RequestInputs};
use crate::program::model::declaring::DeclaringObjects;
use crate::program::model::workspace::ModelRoutine;

/// How the effective policy was resolved.
enum ResolvedPolicy {
    /// A loaded policy with a `policySource` string.
    Loaded { policy: PolicyDoc, source: String },
    /// `--no-policy`: no policy, source "disabled", version 0.
    Disabled,
    /// A load error (stderr lines already prefixed).
    Error(Vec<String>),
}

/// The policy file `policy check` reads (#160): `--no-policy` reads none,
/// `--policy <path>` that path, else the auto-detected workspace file. The
/// command's `RequestInputs` is read with it, and [`resolve_policy_check`] then
/// reads only those.
#[must_use]
pub fn policy_request(policy_path: Option<&str>, no_policy: bool) -> PolicyRequest {
    if no_policy {
        PolicyRequest::Disabled
    } else if let Some(p) = policy_path {
        PolicyRequest::Path(p.into())
    } else {
        PolicyRequest::AutoDetect
    }
}

/// Auto-detect / explicit / default policy resolution for `check`. Mirrors
/// `runPolicyCheck`'s resolution block. The explicit-or-auto choice (and the
/// exists-first auto-detect rule) was applied when the `RequestInputs` was read
/// ([`policy_request`]); this loads the bytes it holds.
fn resolve_policy_check(workspace: &Path, request: &RequestInputs) -> ResolvedPolicy {
    if request.policy_request == PolicyRequest::Disabled {
        return ResolvedPolicy::Disabled;
    }
    if let Some(p) = &request.policy_file {
        let ws_abs = absolutize(workspace);
        let label = match p.origin {
            PolicyOrigin::Explicit => "explicit",
            PolicyOrigin::Auto => "auto",
        };
        return match load_policy_from_input(&p.file) {
            LoadResult::Ok { policy, .. } => ResolvedPolicy::Loaded {
                policy,
                source: format!("{label}:{}", workspace_relative(&ws_abs, &p.file.path)),
            },
            LoadResult::Err { errors, .. } => ResolvedPolicy::Error(
                errors
                    .into_iter()
                    .map(|e| format!("policy load error: {e}"))
                    .collect(),
            ),
        };
    }
    // Bundled default (embedded — byte-identical to the vendored yaml).
    match load_policy_from_string(BUNDLED_DEFAULT_POLICY_YAML) {
        LoadResult::Ok { policy, .. } => ResolvedPolicy::Loaded {
            policy,
            source: "default".to_string(),
        },
        LoadResult::Err { errors, .. } => ResolvedPolicy::Error(
            errors
                .into_iter()
                .map(|e| format!("bundled default policy load error: {e}"))
                .collect(),
        ),
    }
}

/// Resolve an absolute path (al-sem `resolve(path)` semantics — relative to cwd).
pub(crate) fn absolutize<P: AsRef<Path>>(p: P) -> PathBuf {
    let path = p.as_ref();
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

/// Lexically collapse `.` and `..` components without touching the filesystem
/// (`absolutize(".")` leaves a trailing `CurDir` component that would otherwise
/// defeat a component-wise `strip_prefix` comparison).
fn normalize_lexical(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in p.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// The policy file's path relative to the analyzed workspace root — the tail of
/// the `policySource` field (`auto:<rel>` / `explicit:<rel>`). Forward slashes on
/// all platforms, no drive letters, no `.`/`..` segments. A policy file outside
/// the workspace root falls back to its bare filename.
fn workspace_relative(workspace: &Path, abs: &Path) -> String {
    let ws = normalize_lexical(workspace);
    let target = normalize_lexical(abs);
    match target.strip_prefix(&ws) {
        Ok(rel) => rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/"),
        Err(_) => target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| target.to_string_lossy().replace('\\', "/")),
    }
}

/// The outcome of a `policy check` run (stdout text + exit + stderr lines).
pub struct PolicyCheckOutcome {
    pub text: Option<String>,
    pub exit_code: u8,
    pub stderr_lines: Vec<String>,
    /// When set, the text should be written to this `--out` path instead of stdout.
    pub out_path: Option<String>,
}

/// Options for `run_policy_check`.
#[derive(Clone, Copy)]
pub struct PolicyCheckOptions<'a> {
    /// The command's one read of the workspace (#160), handed to the driver
    /// (#277 R7-1).
    pub inputs: &'a dyn WorkspaceRead,
    /// The command's request files (#277 D3), read with [`policy_request`]: the
    /// `--policy` / auto-detected file and the request itself (`--no-policy`
    /// included).
    pub request: &'a RequestInputs,
    pub format: &'a str, // "human" | "json" | "sarif"
    pub out: Option<&'a str>,
    pub deterministic: bool,
    pub strict: bool,
    pub driver_version: &'a str,
    /// `--single-app`: the workspace alone; default (#70) the cross-app base.
    pub single_app: bool,
}

/// `runPolicyCheck`. Exit: 0 on success ALWAYS (no fail-on gate); non-zero only on
/// invalid format / strict analyzer error / policy-load error / a `roots.config.json` with
/// something wrong in it / write failure.
pub fn run_policy_check(opts: &PolicyCheckOptions) -> PolicyCheckOutcome {
    match PolicyJob::new(*opts) {
        Err(early) => early,
        Ok(job) => crate::engine::batch::run_doc(&job)
            .one()
            .unwrap_or_else(|f| unreachable!("policy check fails no side: {f:?}")),
    }
}

impl PolicyCheckOutcome {
    /// The writes `policy check` makes (#277 D2.3): an error's lines alone;
    /// else the output (to `--out` or stdout), THEN the analyzer diagnostics
    /// (al-sem's `for (const d of diagnostics) process.stderr.write(...)` at
    /// the tail). A failed `--out` ends the list.
    pub fn into_output(self) -> JobOutput {
        let Some(text) = self.text else {
            return JobOutput::lines(&self.stderr_lines, self.exit_code);
        };
        let mut actions = vec![WriteAction::out(self.out_path.as_deref(), text)];
        actions.extend(self.stderr_lines.iter().map(|l| WriteAction::line(l)));
        JobOutput {
            actions,
            exit: self.exit_code,
        }
    }
}

/// `alsem policy check` as a batch job (#277 D1). Its document is the
/// [`PolicyCheckOutcome`].
pub struct PolicyJob<'a> {
    opts: PolicyCheckOptions<'a>,
    policy: Option<PolicyDoc>,
    source: String,
}

impl<'a> PolicyJob<'a> {
    /// The job with its policy resolved, before any build (#277 D3, Decision
    /// 7): a bad policy is reported even when the build would fail, or
    /// `--strict` would stop on an analyzer diagnostic. `Err` is that report;
    /// the job's workspace read is then given up, so a job with no view holds
    /// no read for the rest of its batch (#277 final r1 FR-11).
    pub fn new(opts: PolicyCheckOptions<'a>) -> Result<PolicyJob<'a>, PolicyCheckOutcome> {
        match PolicyCheck::resolve(&opts.inputs.get().workspace, opts.request) {
            Ok(check) => Ok(PolicyJob::resolved(opts, check)),
            Err(early) => {
                drop(opts.inputs.hand_off());
                Err(early)
            }
        }
    }

    /// The job of a policy [`PolicyCheck::resolve`] resolved.
    pub fn resolved(opts: PolicyCheckOptions<'a>, check: PolicyCheck) -> PolicyJob<'a> {
        PolicyJob {
            opts,
            policy: check.policy,
            source: check.source,
        }
    }
}

/// A policy resolved for `policy check`, before the workspace is read: the
/// binary resolves it while it plans the job (#277 final r2 R2-4), so a bad
/// policy is a job with no view.
pub struct PolicyCheck {
    policy: Option<PolicyDoc>,
    source: String,
}

impl PolicyCheck {
    /// The policy `request` holds for `workspace` (its spelling, as given), or
    /// the bad policy's report.
    pub fn resolve(
        workspace: &Path,
        request: &RequestInputs,
    ) -> Result<PolicyCheck, PolicyCheckOutcome> {
        // A set read without a policy request holds no policy file even when the
        // workspace has one: the check would silently run the bundled default.
        assert!(
            request.policy_request != PolicyRequest::None,
            "policy check: RequestInputs read without a policy request (use policy_request)"
        );
        let (policy, source) = match resolve_policy_check(workspace, request) {
            ResolvedPolicy::Loaded { policy, source } => (Some(policy), source),
            ResolvedPolicy::Disabled => (None, "disabled".to_string()),
            ResolvedPolicy::Error(lines) => {
                return Err(PolicyCheckOutcome {
                    text: None,
                    exit_code: 1,
                    stderr_lines: lines,
                    out_path: None,
                });
            }
        };
        Ok(PolicyCheck { policy, source })
    }
}

impl Job for PolicyJob<'_> {
    fn name(&self) -> &'static str {
        "policy"
    }
    fn demands(&self) -> Vec<ViewDemand> {
        // #70: the cross-app base by default (rules see a dependency's table
        // names and the facts its code adds), the workspace alone under
        // `--single-app`.
        ViewDemand::one(self.opts.inputs, self.opts.single_app, false, self.needs())
    }

    fn resolve(&self, _: SideIx, cx: &ResolveCx<'_>) -> Result<PlanPart, JobFailure> {
        let mut plan = policy_plan(default_detectors(), self.policy.is_some(), self.pins());
        if (self.policy.iter().flat_map(|p| &p.rules)).any(Rule::asks_the_way) {
            plan = with_ways(plan);
        }
        Ok(PlanPart {
            plan: match &self.policy {
                Some(p) => raw_only_for(
                    plan,
                    routines_with_facts_read(cx.model(), p),
                    possible_overloads(cx.model()),
                ),
                None => plan,
            },
            reads: self.reads().to_vec(),
            carry: None,
        })
    }

    fn compute(&self, _: SideIx, cx: &mut ViewCx<'_>) -> Result<SideDoc, JobFailure> {
        Ok(SideDoc::new(self.check(cx)))
    }

    fn view_failed(&self, _: SideIx, failure: &ViewFailure) -> Result<SideDoc, JobFailure> {
        // No model-instance id is `al-sem policy check: could not compute
        // modelInstanceId`, exit 1.
        Ok(SideDoc::new(PolicyCheckOutcome {
            text: None,
            exit_code: 1,
            stderr_lines: vec![failure.target.message("al-sem policy check")],
            out_path: None,
        }))
    }

    fn serialize(&self, doc: Doc) -> JobOutput {
        doc.one::<PolicyCheckOutcome>()
            .unwrap_or_else(|f| unreachable!("policy check fails no side: {f:?}"))
            .into_output()
    }
}

impl PolicyJob<'_> {
    /// Whether the policy has a pin (rules-to-policy spec §2.6): only then
    /// does the check build the routines' rules and the writer index.
    fn pins(&self) -> bool {
        self.policy.as_ref().is_some_and(PolicyDoc::has_pins)
    }

    /// The view's needs: the model, with the routines' rules only for a
    /// policy with a pin (the writer index is built from them). A policy
    /// without one costs what it did before pins.
    #[must_use]
    pub fn needs(&self) -> ViewNeeds {
        ViewNeeds {
            rules: self.pins(),
            ..ViewNeeds::MODEL
        }
        .union(ViewNeeds::default_set())
    }

    /// The cells the check reads after the run: `det.summaries`, and the
    /// view's witness pass (`Cell::Raw`: the raw inherited facts of the
    /// routines the rules read them of) only when a policy's rules run (D6.1;
    /// #277 final r1 FR-9), and the writer index (`Cell::Rules`) only for a pin.
    fn reads(&self) -> &'static [Cell] {
        match (&self.policy, self.pins()) {
            (Some(_), true) => &[Cell::Det, Cell::Raw, Cell::Rules],
            (Some(_), false) => &[Cell::Det, Cell::Raw],
            (None, _) => &[Cell::Det],
        }
    }

    /// The check off its prepared view.
    fn check(&self, cx: &mut ViewCx<'_>) -> PolicyCheckOutcome {
        let opts = self.opts;
        // ENG-1094: without its roots the rules on exposed roots would silently match nothing.
        let wrong: Vec<String> = cx
            .view()
            .model()
            .roots_config_gaps
            .iter()
            .filter(|gap| gap.wrong)
            .map(|gap| format!("roots.config.json error: {}", gap.text))
            .collect();
        if self.policy.is_some() && !wrong.is_empty() {
            return PolicyCheckOutcome {
                text: None,
                exit_code: 1,
                stderr_lines: wrong,
                out_path: None,
            };
        }
        let source = self.source.clone();
        // #160 §4.4.4: analyzeWorkspace diagnostics come off the view's run of
        // the default detector set, so detector-stage diagnostics surface
        // exactly as al-sem does; the run is taken once read.
        let key = cx.keys()[0].clone();
        let mut diag_lines = diagnostic_lines(&analyzer_diagnostics_of_view(cx.view(), &key));
        drop(cx.take_run(&key));

        // --strict: any error-severity diagnostic → exit 1 (stderr the diagnostics).
        if opts.strict && crate::engine::gate::run::strict_stops(&diag_lines) {
            return PolicyCheckOutcome {
                text: None,
                exit_code: 1,
                stderr_lines: diag_lines,
                out_path: None,
            };
        }

        // #160 step 6 Task 3 (D7 (7)): nothing but `reads` is read after the run.
        cx.release_all_but(self.reads());
        let view = cx.view();
        let resolved = view.model();
        let target = view.target();
        let dependencies = target.dependencies();

        // Run the engine (runPolicy wrapper: disabled → empty result, version 0).
        let result: PolicyRunResult = match &self.policy {
            None => PolicyRunResult {
                policy_source: source,
                policy_version: 0,
                rule_summaries: Vec::new(),
                findings: Vec::new(),
                workflow: Default::default(),
                diagnostics: Vec::new(),
            },
            Some(policy) => {
                let det = view.det();
                let ws = &resolved.workspace;
                let declaring = DeclaringObjects::new(&ws.objects);
                // #70: rules evaluate WORKSPACE routines only; the dependency routines
                // stay in the model for lookup (tables, objects, inherited facts).
                let routines: std::borrow::Cow<[ModelRoutine]> =
                    if ws.routines.iter().all(|r| target.is_primary_routine(r)) {
                        std::borrow::Cow::Borrowed(&ws.routines)
                    } else {
                        ws.routines
                            .iter()
                            .filter(|r| target.is_primary_routine(r))
                            .cloned()
                            .collect()
                    };
                let model = PolicyModel::new(
                    &routines,
                    ws,
                    declaring,
                    &det.event_graph.events,
                    &resolved.root_classifications,
                    &det.summaries,
                    view.raw(),
                )
                .with_configured(&resolved.calls.configured)
                .with_calls(
                    &resolved.calls.platform_sites,
                    &det.cone,
                    &ws.routines,
                    &dependencies.apps,
                );
                let model = if policy.has_pins() {
                    model.with_pins(view.rules())
                } else {
                    model
                };
                let mut out = run_policy_engine(&model, policy);
                // ENG-266: a violation in a routine with an undecided call site says so
                // (confidence); the site is read from the uncertainty edges of both halves
                // (ENG-382), over every routine: a violation's path may cross dependency code.
                crate::engine::l5::registry::note_binding_undecided(
                    &ws.routines,
                    crate::engine::l5::registry::uncertainty_of(det),
                    &mut out.findings,
                );
                // ENG-1237: what an object that is not read does, and what runs through it, is known
                // to no rule: none counts a routine as passed. A violation stays one.
                let cut = resolved.events.graph.lost_code.cut_headers(None).join(", ");
                if !cut.is_empty() {
                    for s in &mut out.rule_summaries {
                        s.routines_skipped_unknown += std::mem::take(&mut s.routines_passed);
                        s.passed_not_fully_seen = Default::default();
                        s.not_judged.push(NotJudged {
                            at: None,
                            reason: format!("object header cut by `#if` in {cut}, not read"),
                            also_violated: false,
                        });
                    }
                }
                for s in &mut out.rule_summaries {
                    s.passed_not_fully_seen.single_app =
                        opts.single_app && resolved.calls.needed_app_loaded;
                    if let Some(rule) = policy.rules.iter().find(|r| r.id == s.rule_id) {
                        s.unknown = UnknownNames::of(rule, resolved);
                    }
                }
                // ENG-593: a routine the parser lost was never evaluated.
                if let Some(files) = resolved.events.graph.lost_code.named() {
                    out.diagnostics.push(PolicyDiagnostic {
                        severity: "warning".into(),
                        stage: "parse".into(),
                        message: format!(
                            "no rule checked the code lost to a parse error: {}",
                            crate::snapshot::parse::lost_code_reason(&files)
                        ),
                    });
                }
                PolicyRunResult {
                    policy_source: source,
                    policy_version: policy.version,
                    rule_summaries: out.rule_summaries,
                    findings: out.findings,
                    workflow: out.workflow,
                    diagnostics: out.diagnostics,
                }
            }
        };
        // The rule engine was the last reader of `det` and the raw facts.
        cx.release_all_but(&[]);

        let text = match opts.format {
            "json" => format_policy_json(
                &result,
                &dependencies,
                opts.driver_version,
                opts.deterministic,
            ),
            "sarif" => {
                // This SARIF has no place for a diagnostic.
                diag_lines.extend(
                    result
                        .diagnostics
                        .iter()
                        .map(|d| format!("{}: {}", d.severity, d.message)),
                );
                format_policy_sarif(&result, opts.driver_version)
            }
            _ => dependencies.prefix_human(format_policy_human(&result)),
        };

        // Exit 0 always; stderr = analyzer diagnostics (after writing output).
        PolicyCheckOutcome {
            text: Some(text),
            exit_code: 0,
            stderr_lines: diag_lines,
            out_path: opts.out.map(|s| s.to_string()),
        }
    }
}

// ---------------------------------------------------------------------------
// policy explain
// ---------------------------------------------------------------------------

/// The outcome of `policy explain`.
pub struct PolicyExplainOutcome {
    pub stdout: Option<String>,
    pub exit_code: u8,
    pub stderr_lines: Vec<String>,
}

/// Options for `run_policy_explain`.
pub struct PolicyExplainOptions<'a> {
    pub workspace: &'a Path,
    pub rule_id: &'a str,
    pub policy_path: Option<&'a str>,
}

/// `runPolicyExplain`. `--format json` is IGNORED (always human). Resolution mirrors
/// `runPolicyCheck` MINUS `--no-policy` (explain has no disabled mode).
pub fn run_policy_explain(opts: &PolicyExplainOptions) -> PolicyExplainOutcome {
    let ws_abs = absolutize(opts.workspace);
    // Resolve policy (explicit → auto → default).
    let (policy, source): (PolicyDoc, String) = if let Some(p) = opts.policy_path {
        let abs = absolutize(p);
        match load_policy_from_file(&abs) {
            LoadResult::Ok { policy, .. } => (
                policy,
                format!("explicit:{}", workspace_relative(&ws_abs, &abs)),
            ),
            LoadResult::Err { errors, .. } => {
                return PolicyExplainOutcome {
                    stdout: None,
                    exit_code: 1,
                    stderr_lines: errors
                        .into_iter()
                        .map(|e| format!("policy load error: {e}"))
                        .collect(),
                };
            }
        }
    } else {
        // Auto-detect.
        let mut found: Option<(PolicyDoc, String)> = None;
        for name in ["al-sem.policy.yaml", "al-sem.policy.yml"] {
            let candidate = opts.workspace.join(name);
            if candidate.exists() {
                let abs = absolutize(candidate.to_string_lossy().as_ref());
                match load_policy_from_file(&abs) {
                    LoadResult::Ok { policy, .. } => {
                        found = Some((
                            policy,
                            format!("auto:{}", workspace_relative(&ws_abs, &abs)),
                        ));
                        break;
                    }
                    LoadResult::Err { errors, .. } => {
                        return PolicyExplainOutcome {
                            stdout: None,
                            exit_code: 1,
                            stderr_lines: errors
                                .into_iter()
                                .map(|e| format!("policy load error: {e}"))
                                .collect(),
                        };
                    }
                }
            }
        }
        match found {
            Some(x) => x,
            None => match load_policy_from_string(BUNDLED_DEFAULT_POLICY_YAML) {
                LoadResult::Ok { policy, .. } => (policy, "default".to_string()),
                LoadResult::Err { errors, .. } => {
                    return PolicyExplainOutcome {
                        stdout: None,
                        exit_code: 1,
                        stderr_lines: errors
                            .into_iter()
                            .map(|e| format!("bundled default policy load error: {e}"))
                            .collect(),
                    };
                }
            },
        }
    };

    // Find the rule.
    let Some(rule) = policy.rules.iter().find(|r| r.id == opts.rule_id) else {
        return PolicyExplainOutcome {
            stdout: None,
            exit_code: 1,
            stderr_lines: vec![format!(
                "al-sem policy explain: rule '{}' not found in effective policy ({})",
                opts.rule_id, source
            )],
        };
    };

    // Render the rule-level summary + Normalized AST block.
    let coverage = rule
        .require_coverage
        .as_deref()
        .or_else(|| {
            policy
                .defaults
                .as_ref()
                .and_then(|d| d.require_coverage.as_deref())
        })
        .unwrap_or("any");
    let on_unknown = rule
        .on_unknown
        .as_deref()
        .or_else(|| {
            policy
                .defaults
                .as_ref()
                .and_then(|d| d.on_unknown.as_deref())
        })
        .unwrap_or("fail-closed");

    let mut lines: Vec<String> = Vec::new();
    lines.push(format!("Rule: {}", rule.id));
    if let Some(t) = &rule.title {
        lines.push(format!("Title: {t}"));
    }
    lines.push(format!("Severity: {}", rule.severity));
    if rule.requires.is_some() {
        // A pin reads writes and rules, not capability facts (spec §2.4).
        lines.push("Coverage gate: none (a pin)".to_string());
    } else {
        lines.push(format!("Coverage gate: {coverage}"));
    }
    lines.push(format!("On unknown: {on_unknown}"));
    lines.push(format!("Effective policy: {source}"));
    lines.push(String::new());
    lines.push("Normalized AST:".to_string());
    lines.push(predicate_to_json(&rule.when));
    if let Some(except) = &rule.except {
        lines.push("Except:".to_string());
        lines.push(predicate_to_json(except));
    }
    if let Some(requires) = &rule.requires {
        lines.push("Requires:".to_string());
        lines.push(predicate_to_json(requires));
    }

    PolicyExplainOutcome {
        stdout: Some(format!("{}\n", lines.join("\n"))),
        exit_code: 0,
        stderr_lines: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::workspace_relative;
    use std::path::PathBuf;

    // Paths below are built with `PathBuf::join` rather than embedded-separator
    // string literals (e.g. `r"U:\ws"`), so separators are native to whatever OS
    // runs the test (backslash on Windows, forward slash on Unix) and
    // `strip_prefix`'s component-wise comparison is exercised identically on
    // both — a raw `r"U:\ws"` literal parses as a single opaque filename
    // component on Unix (no drive-letter/backslash-separator concept there),
    // which previously made 5 of these 6 tests Windows-only despite having no
    // `#[cfg(windows)]` marking them as such.

    #[test]
    fn inside_workspace_is_forward_slash_relative() {
        let ws = PathBuf::from("root").join("ws");
        let abs = ws.join("al-sem.policy.yaml");
        assert_eq!(workspace_relative(&ws, &abs), "al-sem.policy.yaml");
    }

    #[test]
    fn nested_subdir_joins_with_forward_slashes() {
        let ws = PathBuf::from("root").join("ws");
        let abs = ws.join("sub").join("dir").join("al-sem.policy.yaml");
        assert_eq!(workspace_relative(&ws, &abs), "sub/dir/al-sem.policy.yaml");
    }

    #[test]
    fn outside_workspace_falls_back_to_bare_filename() {
        let ws = PathBuf::from("root").join("ws");
        let abs = PathBuf::from("root").join("other").join("p.yaml");
        assert_eq!(workspace_relative(&ws, &abs), "p.yaml");
    }

    #[test]
    fn sibling_workspace_name_is_not_treated_as_a_prefix_match() {
        // `ws-foo` contains "ws" as a string prefix but is a component-wise
        // SIBLING of `ws`, not a descendant — `strip_prefix` compares path
        // components, not strings, so this must still fall back to the bare
        // filename rather than being (wrongly) treated as inside the workspace.
        let ws = PathBuf::from("root").join("ws");
        let abs = PathBuf::from("root").join("ws-foo").join("p.yaml");
        assert_eq!(workspace_relative(&ws, &abs), "p.yaml");
    }

    #[cfg(windows)]
    #[test]
    fn windows_backslash_input_normalizes_to_forward_slashes() {
        // Backslash-embedded literals and a drive-letter prefix have no
        // equivalent on Unix (`\` is an ordinary filename character there, and
        // there is no drive-letter/Prefix component), so this case is
        // inherently Windows-only and cannot be ported to native construction.
        use std::path::Path;
        let ws = Path::new(r"U:\ws\root");
        let abs = Path::new(r"U:\ws\root\a\b\al-sem.policy.yaml");
        assert_eq!(workspace_relative(ws, abs), "a/b/al-sem.policy.yaml");
    }

    #[test]
    fn leading_dot_workspace_is_normalized_away() {
        // `normalize_lexical`'s `CurDir` arm is reachable only when a path's
        // OWN first component is a literal `.` (e.g. a workspace root of ".").
        // A `.` in the middle or at the end of a path is already elided by
        // `Path::components()` itself before `normalize_lexical` ever sees it
        // (verified: `PathBuf::from("root").join("ws").join(".")` yields the
        // components `[Normal("root"), Normal("ws")]` with no `CurDir` at
        // all) — so a leading dot is the one shape that actually exercises
        // that arm, on every platform.
        let ws = PathBuf::from(".");
        let abs = PathBuf::from(".").join("al-sem.policy.yaml");
        assert_eq!(workspace_relative(&ws, &abs), "al-sem.policy.yaml");
    }
}
