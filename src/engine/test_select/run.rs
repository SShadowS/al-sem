//! **One tests answer, part by part** (agent-tasks design §4.3, §4.6): the
//! roots part in the production universe, then one select part per test
//! universe (the workspace's own tests, then each sibling test app, one at a
//! time), then the render. The CLI runs each part in this process; under
//! MCP, `alsem tests` runs in a compose child (TLS-253, `engine::compose`)
//! that asks the front end for each part, run on an engine child (a
//! composite request: a part never holds one child while waiting for
//! another). Both go through [`orchestrate`], so they decide, retry and
//! render alike.
//!
//! **Consistency** (§4.3). Each select part reports the production stamp of
//! the bytes its universe consumed; the roots part reports the production
//! universe's. When they differ, the roots part and that select part are
//! asked once more (fresh); if they still differ the disk is moving, and that
//! test app is reported not analyzed: `test universe built from different
//! production bytes; retry`. An answer never mixes stamps: when all universes
//! are done, every part is reconciled with the final roots part (its test apps,
//! stamp and ids; ENG-271, [`select_parts`]).

use serde_json::Value;

use super::render::{Part, RenderOpts, Rendered, render};
use super::universe::TestUniverse;

/// What `alsem tests` / `alsem_tests` asks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TestsRequest {
    pub workspace: String,
    pub routines: Vec<String>,
    pub files: Vec<String>,
    /// `--diff`: a path or `-`.
    pub diff: Option<String>,
    pub diff_root: Option<String>,
    pub test_apps: Vec<String>,
    pub single_app: bool,
    /// ENG-255 `--events`: per workspace event publisher, which tests reach a
    /// raise of it through product code ([`super::events`]).
    pub events: bool,
    /// `--event`: event names or ids (repeatable); empty: every publisher.
    pub event_filter: Vec<String>,
}

impl TestsRequest {
    /// The roots part's command line (without the program name).
    #[must_use]
    pub fn roots_argv(&self) -> Vec<String> {
        let mut a: Vec<String> = vec!["tests".into(), "--part".into(), "roots".into()];
        for r in &self.routines {
            a.push(format!("--routine={r}"));
        }
        for f in &self.files {
            a.push(format!("--file={f}"));
        }
        if let Some(d) = &self.diff {
            a.push(format!("--diff={d}"));
        }
        if let Some(d) = &self.diff_root {
            a.push(format!("--diff-root={d}"));
        }
        for t in &self.test_apps {
            a.push(format!("--test-app={t}"));
        }
        if self.single_app {
            a.push("--single-app".into());
        }
        a.push("--".into());
        a.push(self.workspace.clone());
        a
    }
}

/// A select part's command line over `u` for `roots`.
#[must_use]
pub fn select_argv(u: &TestUniverse, roots: &[String]) -> Vec<String> {
    select_argv_with(u, roots, &[])
}

/// [`select_argv`] with `probes`: production routines whose presence and
/// nearest test the part reports apart (impact's nearest tested caller),
/// never adding to the selection.
#[must_use]
pub fn select_argv_with(u: &TestUniverse, roots: &[String], probes: &[String]) -> Vec<String> {
    let mut a: Vec<String> = vec!["tests".into(), "--part".into(), "select".into()];
    if !u.is_workspace() {
        a.push(format!(
            "--production-root={}",
            u.production_root.to_string_lossy()
        ));
    }
    a.push(format!("--production-app-id={}", u.production_app_id));
    a.push(format!("--test-app-id={}", u.test_app_id));
    a.push(format!("--found={}", u.config));
    for r in roots {
        a.push(format!("--root-id={r}"));
    }
    for p in probes {
        a.push(format!("--probe-id={p}"));
    }
    a.push("--".into());
    a.push(u.test_root.to_string_lossy().to_string());
    a
}

/// Where a part runs.
pub enum Target<'a> {
    /// The production universe (the request's own).
    Production,
    /// A test universe (the workspace's own tests: [`TestUniverse::is_workspace`]).
    Tests(&'a TestUniverse),
}

/// Runs one part: its target and command line, to its JSON or why it was
/// not computed.
pub type RunPart<'r> = dyn FnMut(Target<'_>, Vec<String>) -> Result<Value, String> + 'r;

/// Answer `req`, each part through `run`.
pub fn orchestrate(
    req: &TestsRequest,
    opts: RenderOpts,
    run: &mut RunPart<'_>,
) -> Result<Rendered, String> {
    if req.events {
        return super::events_render::orchestrate_events(req, opts, run);
    }
    let mut roots = run(Target::Production, req.roots_argv())?;
    if root_ids(&roots).is_empty() {
        return Ok(render(&roots, &[], opts));
    }
    let parts = select_parts(&mut roots, &req.workspace, run, &req.roots_argv())?;
    Ok(render(&roots, &parts, opts))
}

/// The stable ids of a roots part's `roots`: what each select part is asked about.
#[must_use]
pub fn root_ids(roots: &Value) -> Vec<String> {
    roots["roots"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r["stableId"].as_str().map(str::to_string))
        .collect()
}

/// The test universes a roots part names: the workspace's own tests (when
/// it has any), then each sibling test app of its scope.
#[must_use]
pub fn universes(roots: &Value, workspace: &str) -> Vec<(Value, TestUniverse)> {
    let app_id = roots["appId"].as_str().unwrap_or("").to_string();
    let mut universes: Vec<(Value, TestUniverse)> = Vec::new();
    if roots["workspaceTests"].as_u64().unwrap_or(0) > 0 {
        universes.push((
            serde_json::json!({"name": "workspace", "root": workspace, "found": "workspace"}),
            TestUniverse::workspace(std::path::Path::new(workspace), &app_id),
        ));
    }
    for a in roots["scope"]["apps"]
        .as_array()
        .cloned()
        .unwrap_or_default()
    {
        let u = TestUniverse::new(
            std::path::Path::new(a["root"].as_str().unwrap_or("")),
            a["appId"].as_str().unwrap_or(""),
            std::path::Path::new(workspace),
            &app_id,
            a["found"].as_str().unwrap_or("auto"),
        );
        universes.push((a, u));
    }
    universes
}

/// One select part per universe over the ids of `roots`, with the
/// consistency rule (§4.3): a part built from other production bytes than
/// `roots` is asked once more together with the production part
/// (`roots_argv`, whose answer replaces `roots`); if the stamps still
/// differ, that app is not analyzed.
///
/// ENG-271: every ask uses the ids of the CURRENT `roots` (a retry can bring
/// new roots and a new scope). When all universes are done, the parts are
/// reconciled with the FINAL `roots`: the universes are those it names (a
/// universe it no longer names is dropped; one it newly names is asked); a
/// part asked on another production stamp or about other ids is asked once
/// more with the final ids, never with a production retry (that could not
/// end); if its stamp still differs, that app is not analyzed. No `Ok` part
/// is ever kept on a stamp, an id set or a scope the final `roots` does not
/// have.
pub fn select_parts(
    roots: &mut Value,
    workspace: &str,
    run: &mut RunPart<'_>,
    roots_argv: &[String],
) -> Result<Vec<Part>, String> {
    select_parts_with(roots, workspace, run, roots_argv, &|u, r| {
        select_argv(u, &root_ids(r))
    })
}

/// [`select_parts`] with each universe's question built by `argv_of` from
/// the current roots part (ENG-255: `tests --events` asks its event-select
/// part about publishers and raisers, not ids). The same consistency rule.
pub fn select_parts_with(
    roots: &mut Value,
    workspace: &str,
    run: &mut RunPart<'_>,
    roots_argv: &[String],
    argv_of: &dyn Fn(&TestUniverse, &Value) -> Vec<String>,
) -> Result<Vec<Part>, String> {
    let mismatch = |roots: &Value, v: &Value| {
        Err(format!(
            "test universe built from different production bytes (production {}, test universe {}); retry",
            roots["productionSourceStamp"], v["productionSourceStamp"]
        ))
    };
    // (the select argv a part was asked with, its answer). The argv names the
    // test app, how it was found and the ids: equal argv = the same question.
    let mut asked: Vec<(Vec<String>, Result<Value, String>)> = Vec::new();
    for (_, u) in universes(roots, workspace) {
        let mut argv = argv_of(&u, roots);
        let mut result = run(Target::Tests(&u), argv.clone());
        let mut retried = false;
        loop {
            match &result {
                Ok(v) if v["productionSourceStamp"] != roots["productionSourceStamp"] => {
                    if retried {
                        result = mismatch(roots, v);
                        break;
                    }
                    retried = true;
                    *roots = run(Target::Production, roots_argv.to_vec())?;
                    argv = argv_of(&u, roots);
                    result = run(Target::Tests(&u), argv.clone());
                }
                _ => break,
            }
        }
        asked.push((argv, result));
    }
    // Reconcile with the final roots: the question each of its universes is
    // asked now, answered on its stamp.
    let mut parts: Vec<Part> = Vec::new();
    for (app, u) in universes(roots, workspace) {
        let argv = argv_of(&u, roots);
        let earlier = asked
            .iter()
            .position(|(a, _)| *a == argv)
            .map(|i| asked.swap_remove(i).1);
        let current = match earlier {
            Some(Ok(v)) if v["productionSourceStamp"] == roots["productionSourceStamp"] => Ok(v),
            Some(Err(e)) => Err(e),
            // Asked on other bytes, about another question, or newly named: ask it now.
            _ => match run(Target::Tests(&u), argv) {
                Ok(v) if v["productionSourceStamp"] != roots["productionSourceStamp"] => {
                    mismatch(roots, &v)
                }
                other => other,
            },
        };
        parts.push(Part {
            app,
            result: current,
        });
    }
    Ok(parts)
}

#[cfg(test)]
#[path = "run_tests.rs"]
mod tests;
