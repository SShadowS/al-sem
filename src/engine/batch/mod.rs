//! #277 (#160 step 12): the batch driver. Standalone is a batch of one (D1):
//! `alsem <cmd>` builds one [`Job`] and runs [`run_standalone`], so a batch
//! and a standalone run share one code path.
//!
//! Per view, in order of first demand (D6): the one builder
//! (`build_view_model`; graph demands are done off its program, D9) → each
//! demand's `resolve` (D4.2) → the union of the parts (D5) → ONE `prepare` →
//! each demand's `compute`, in job order → the view is dropped. A job is
//! finalized after its last view; a job with no view (a failed validation, a
//! file/file `diff`) before the first. A job whose side failed reads no later
//! view (D8).

pub mod admission;
pub mod cache_guard;
pub mod claim;
pub mod job;
pub mod manifest;
pub mod output;
pub mod plan_cx;
pub mod sited_cache;
pub mod worker;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::engine::gate::run::{ViewModel, build_view_model};
use crate::engine::perf_trace as pt;
use crate::engine::session::{Cell, JobId, Plan, View};

use job::{Doc, Job, JobFailure, LastReads, PlanPart, ResolveCx, SideDoc, ViewCx, ViewDemand};
use output::{JobOutput, Stream, Streams, WriteAction, capture, replay, replay_on, write_error};

/// Run one job as its own process does (D1): through the driver, then its
/// writes on the real streams in its standalone order (D2.3). Returns the exit.
pub fn run_standalone(job: &dyn Job) -> u8 {
    let _total = job.standalone_span().map(|name| pt::span(job.name(), name));
    let out = standalone_output(job);
    replay(&out, job.write_failure_exit())
}

/// One job through the driver as [`run_standalone`] runs it, its writes held
/// instead of replayed: the bytes a standalone run would write, in order
/// (a resident server's answer, context-server design r2 §4.3 step 7).
pub fn standalone_output(job: &dyn Job) -> JobOutput {
    let mut done = None;
    drive(&[job], &mut |_, doc, lines| {
        done = Some((doc, lines));
        0
    });
    let (doc, lines) = done.expect("one document per job");
    serialize(0, job, doc, lines)
}

/// One job's document, through the driver: a library entry point's run. Its
/// job lines are printed, as a solve printed them before #277 D7.
pub(crate) fn run_doc(job: &dyn Job) -> Doc {
    let mut doc = None;
    drive(&[job], &mut |_, d, lines| {
        for line in lines {
            let _ = output::write_stderr(format!("{line}\n").as_bytes());
        }
        doc = Some(d);
        0
    });
    doc.expect("one document per job")
}

/// A one-demand job's side on a target built already, through the driver's
/// steps ([`run_view`]): `resolve`, ONE `prepare`, `compute`. A test
/// hand-states the model's precondition between the build and the job
/// (CLAUDE.md), which the driver's own builder cannot.
#[cfg(test)]
pub(crate) fn run_on_target(
    job: &dyn Job,
    target: crate::engine::gate::run::AnalysisTarget,
) -> Result<SideDoc, JobFailure> {
    let d = job.demands().into_iter().next().expect("a job with a view");
    let mut view = View::new(target);
    let part = job.resolve(d.side, &ResolveCx::new(view.model(), &d.inputs))?;
    let (keys, has_tree) = (part.plan.keys(), part.plan.has_tree(JobId(0)));
    view.prepare(&Plan::merge([(JobId(0), part.plan)]));
    let mut handed = Vec::new();
    let (mut view, lent) = view.lend_target();
    let names = job::TargetNames::new(&lent);
    let mut cx = ViewCx {
        view: &mut view,
        inputs: &d.inputs,
        fresh: None,
        job: JobId(0),
        keys,
        has_tree,
        later: job::LaterReads::NONE,
        carry: part.carry,
        handed: &mut handed,
        sited: None,
        names: Some(&names),
    };
    job.compute(d.side, &mut cx)
}

/// Where a batch job's two streams go (D2.1), resolved by the manifest.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct JobStreams {
    pub stdout: PathBuf,
    pub stderr: PathBuf,
}

/// One job's line on the run's stdout (D2.2), in manifest order. `exit` is
/// the job's own exit; `files` every file and directory its actions wrote.
/// A worker that died without its lines (D2.5): `exit` null and `worker` its
/// signal or status.
#[derive(Debug, serde::Serialize)]
pub struct JobLine {
    pub batch: u32,
    pub job: u32,
    pub exit: Option<u8>,
    pub stdout: PathBuf,
    pub stderr: PathBuf,
    pub files: Vec<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
}

/// Run batch `b` in this process (D2.5): one driver over every job, each
/// job written as soon as it and every earlier job are finished (D6 (11)).
/// A job's own write failure is its line's exit, never the run's (D2.2).
pub fn run_batch(b: u32, jobs: &[(&dyn Job, JobStreams)]) -> Vec<JobLine> {
    let only: Vec<&dyn Job> = jobs.iter().map(|(job, _)| *job).collect();
    let mut outputs: Vec<Option<JobOutput>> = jobs.iter().map(|_| None).collect();
    let mut lines = Vec::new();
    drive(&only, &mut |j, doc, job_lines| {
        outputs[j] = Some(serialize(j, only[j], doc, job_lines));
        while let Some(out) = outputs.get_mut(lines.len()).and_then(Option::take) {
            let i = lines.len();
            lines.push(write_job(b, i, jobs[i].0, &jobs[i].1, &out));
        }
        outputs.iter().flatten().map(JobOutput::bytes).sum()
    });
    lines
}

/// Job `j`'s document as its writes, inside its job span: first the job
/// lines its view build and computes printed (D7), as standalone prints them
/// before any of its own writes.
pub(crate) fn serialize(j: usize, job: &dyn Job, doc: Doc, lines: Vec<String>) -> JobOutput {
    let _s = job_span(j, job, "serialize");
    let mut out = job.serialize(doc);
    out.actions
        .splice(0..0, lines.iter().map(|l| WriteAction::line(l)));
    out
}

/// Job `i`'s writes: its stdout and stderr actions into its two files, its
/// own files where they name. A failure ends them (D2.2): the write error
/// line on the process's stderr, the job's write-failure exit. Every file is
/// opened through [`claim::open_for_write`] (TLS-109): it is truncated only
/// once its identity is claimed for this one write.
fn write_job(b: u32, i: usize, job: &dyn Job, streams: &JobStreams, out: &JobOutput) -> JobLine {
    let name = format!("batch {b} job {i}");
    let create = |p: &Path| {
        claim::open_for_write(p, &name, None).map_err(|e| write_error(&p.display().to_string(), &e))
    };
    // A failed stdout file stops the job before its stderr file (D2.2).
    let streams_open = create(&streams.stdout).and_then(|o| Ok((o, create(&streams.stderr)?)));
    let (exit, files) = match streams_open {
        Ok((mut stdout, mut stderr)) => {
            let (o, e) = (
                streams.stdout.display().to_string(),
                streams.stderr.display().to_string(),
            );
            replay_on(
                out,
                job.write_failure_exit(),
                &mut Streams {
                    stdout: Stream(&mut stdout, &o),
                    stderr: Stream(&mut stderr, &e),
                    job: &name,
                },
            )
        }
        _ => (job.write_failure_exit(), vec![]),
    };
    JobLine {
        batch: b,
        job: u32::try_from(i).expect("a batch of at most u32::MAX jobs"),
        exit: Some(exit),
        stdout: streams.stdout.clone(),
        stderr: streams.stderr.clone(),
        files,
        worker: None,
    }
}

/// Job `j`'s span for one `step` (D10): named `job.<j>.<cmd>`, with a
/// `job.step` instant naming the step.
fn job_span(j: usize, job: &dyn Job, step: &'static str) -> pt::SpanGuard {
    let span = pt::span("batch", format!("job.{j}.{}", job.name()));
    pt::instant_lazy(
        "batch",
        "job.step",
        || serde_json::json!({ "job": j, "cmd": job.name(), "step": step }),
    );
    span
}

/// One side's result and the job lines printed while it was built and
/// computed (D7).
type Side = (Result<SideDoc, JobFailure>, Vec<String>);

/// The driver: hands each job's document and job lines to `done` as the job
/// finalizes; `done` returns the bytes of the finished outputs it now holds
/// (the `batch.held` census, D6.3).
pub(crate) fn drive(jobs: &[&dyn Job], done: &mut dyn FnMut(usize, Doc, Vec<String>) -> u64) {
    // A demand is dropped with its view, and with it its workspace read
    // (E12-C2).
    let mut demands: Vec<Vec<Option<ViewDemand>>> = jobs
        .iter()
        .map(|j| j.demands().into_iter().map(Some).collect())
        .collect();
    let mut keys = Vec::new();
    for d in demands.iter().flatten().flatten() {
        if !keys.contains(&d.key) {
            keys.push(d.key.clone());
        }
    }
    // Each job's last view in VISIT order (E12-C1): `[diff A B, diff B A]`
    // visits A then B, so job 2 (old side on B, new on A) ends at B.
    let last_view: Vec<Option<usize>> = demands
        .iter()
        .map(|ds| {
            ds.iter()
                .flatten()
                .map(|d| keys.iter().position(|k| *k == d.key).expect("a key"))
                .max()
        })
        .collect();
    pt::instant_lazy(
        "batch",
        "batch.driver",
        || serde_json::json!({ "jobs": jobs.len(), "views": keys.len(), "workers": 1 }),
    );
    let mut sides: Vec<Vec<Option<Side>>> = demands
        .iter()
        .map(|ds| ds.iter().map(|_| None).collect())
        .collect();
    let mut finalize = |j: usize, sides: &mut Vec<Option<Side>>| {
        // The lines of each side up to the first failed one: standalone never
        // reads a side after a failed one (D8), so prints none of its lines.
        let mut lines = Vec::new();
        let mut failed = false;
        let ran = sides
            .drain(..)
            .map(|s| {
                let (side, side_lines) = s.expect("every side ran");
                if !failed {
                    lines.extend(side_lines);
                }
                failed |= side.is_err();
                side
            })
            .collect();
        let doc = {
            let _s = job_span(j, jobs[j], "finalize");
            jobs[j].finalize(ran)
        };
        done(j, doc, lines)
    };
    // (0) The jobs with no view, before the first view builds (D2.2).
    let mut held_outputs = 0;
    for (j, last) in last_view.iter().enumerate() {
        if last.is_none() {
            held_outputs = finalize(j, &mut sides[j]);
        }
    }
    for (v, key) in keys.iter().enumerate() {
        // Each demand on the view, and its slot (job, demand index).
        let mut on_view: Vec<(usize, &ViewDemand)> = Vec::new();
        let mut slots = Vec::new();
        for (j, ds) in demands.iter().enumerate() {
            for (k, d) in ds.iter().enumerate() {
                let Some(d) = d.as_ref().filter(|d| d.key == *key) else {
                    continue;
                };
                // A side after a failed EARLIER side (by side order) is not
                // read (D8: a standalone `diff` never loads its new side after
                // its old one failed); that failure stands for it.
                let failed = sides[j][..k]
                    .iter()
                    .flatten()
                    .find_map(|(s, _)| s.as_ref().err());
                match failed.cloned() {
                    Some(f) => sides[j][k] = Some((Err(f), vec![])),
                    None => {
                        on_view.push((j, d));
                        slots.push((j, k));
                    }
                }
            }
        }
        // A view whose every demand was skipped builds nothing and opens no
        // span (R7-9). Every fill of a view lies inside its span (D10); the
        // next view builds only after this one's drop instant (D4.1).
        if !on_view.is_empty() {
            if crate::engine::census::enabled() {
                held_census(&sides, &demands, key, held_outputs);
            }
            let view_span = pt::span("batch", format!("view.{v}"));
            for ((j, k), side) in slots.into_iter().zip(run_view(jobs, &on_view)) {
                sides[j][k] = Some(side);
            }
            pt::instant_lazy("batch", "view.drop", || serde_json::json!({ "view": v }));
            drop(view_span);
        }
        for d in demands.iter_mut().flatten() {
            if d.as_ref().is_some_and(|d| d.key == *key) {
                *d = None;
            }
        }
        // (10) Every job whose last view this was.
        for (j, last) in last_view.iter().enumerate() {
            if *last == Some(v) {
                held_outputs = finalize(j, &mut sides[j]);
            }
        }
    }
}

/// `[retained-census] batch.held outputs=<bytes> sides=<bytes> inputs=<bytes>`
/// at a view's start (D6.3): the finished outputs waiting for an earlier job,
/// the side documents waiting for a later view, and the workspace reads of
/// views still to come (read before the first build, D3; R7-1), each read once.
fn held_census(
    sides: &[Vec<Option<Side>>],
    demands: &[Vec<Option<ViewDemand>>],
    key: &job::ViewKey,
    outputs: u64,
) {
    let sides: u64 = sides
        .iter()
        .flatten()
        .flatten()
        .filter_map(|(s, _)| s.as_ref().ok())
        .map(SideDoc::bytes)
        .sum();
    let mut reads: Vec<&Arc<crate::program::inputs::WorkspaceInputs>> = Vec::new();
    for d in demands.iter().flatten().flatten() {
        if d.key != *key && !reads.iter().any(|r| Arc::ptr_eq(r, &d.inputs)) {
            reads.push(&d.inputs);
        }
    }
    let inputs: usize = reads.iter().map(|r| r.census().bytes).sum();
    eprintln!("[retained-census] batch.held outputs={outputs} sides={sides} inputs={inputs}");
}

/// One view: its build, its demands' parts, one `prepare`, their computes.
/// Returns each demand's result and job lines, in the order given: a
/// demand's own lines (its compute's, its program's) after the solve's lines
/// of `prepare` when its own plan solves `l4` (D7).
fn run_view(jobs: &[&dyn Job], on_view: &[(usize, &ViewDemand)]) -> Vec<Side> {
    let (_, first) = on_view[0];
    // The view is built from the first demand's read: every demand on it must
    // hold that same read, never a second one of the workspace.
    assert!(
        on_view
            .iter()
            .all(|(_, d)| Arc::ptr_eq(&d.inputs, &first.inputs)),
        "a view's demands share one WorkspaceInputs"
    );
    // TLS-28: inside a one-shot impact's scope, a sited-only view runs on the
    // graph an earlier part kept for the same key and input bytes.
    let cache_stamp = sited_cache::stamp_for(on_view);
    if let Some(stamp) = cache_stamp
        .as_deref()
        .filter(|_| sited_cache::sited_only(on_view))
    {
        let hit = sited_cache::with_hit(&first.key, stamp, |g| {
            on_view
                .iter()
                .map(|(j, d)| {
                    let _s = job_span(*j, jobs[*j], "compute");
                    capture(|| {
                        jobs[*j].sited(
                            d.side,
                            Ok(g),
                            &crate::engine::l5::digest_cli::default_reach_workers(),
                        )
                    })
                })
                .collect()
        });
        if let Some(sides) = hit {
            return sides;
        }
    }
    // Every build in a scope drops the kept graph, also one that keeps none
    // itself (a single-app base model after a cross-app up part): a kept
    // graph never lives through another build (sol review r1).
    sited_cache::clear();
    #[cfg(test)]
    sited_cache::BUILDS.with(|b| b.set(b.get() + 1));
    let mut needs = on_view
        .iter()
        .fold(first.needs, |n, (_, d)| n.union(d.needs));
    // A view that keeps its graph has its program lent (`build_view_model`
    // lends it only for a graph need); no demand's own needs change.
    needs.graph |= cache_stamp.is_some();
    let finish = |results: Vec<Option<Side>>| {
        results
            .into_iter()
            .map(|r| r.expect("every demand computed"))
            .collect()
    };
    let mut results: Vec<Option<Side>> = on_view.iter().map(|_| None).collect();
    // The sited graph a model demand walks (`ViewNeeds::MODEL_SITED`), kept
    // past the lent program for its compute (`ViewCx::sited`; `None` there
    // when its build did not finish).
    let mut kept_sited: Option<crate::program::impact_graph::SitedGraph> = None;
    // TLS-28: the graph this view keeps for the scope's next part.
    let mut to_store: Option<crate::program::impact_graph::SitedGraph> = None;
    // (1) The one builder; graph demands are done off its program.
    let built = build_view_model(&first.inputs, &first.key, needs, |program| {
        // The sited graph, built once off the lent program for every sited
        // demand on the view, and for the scope when it keeps one (TLS-28).
        let wanted = cache_stamp.is_some() || on_view.iter().any(|(_, d)| d.needs.sited);
        let sited = wanted.then(|| {
            program.and_then(|p| {
                crate::program::impact_graph::sited_from_program(p, &|| false)
                    .map_err(|_| "the sited graph's build was cancelled")
            })
        });
        for (i, (j, d)) in on_view.iter().enumerate() {
            if d.needs.model {
                // A model demand computes after the build.
            } else if d.needs.sited {
                let _s = job_span(*j, jobs[*j], "compute");
                let g = sited.as_ref().expect("built for a sited demand");
                // The one-shot route: the CLI's worker count (TLS-21).
                results[i] = Some(capture(|| {
                    jobs[*j].sited(
                        d.side,
                        g.as_ref().map_err(|e| *e),
                        &crate::engine::l5::digest_cli::default_reach_workers(),
                    )
                }));
            } else if d.needs.graph {
                let _s = job_span(*j, jobs[*j], "compute");
                results[i] = Some(capture(|| jobs[*j].program(d.side, program)));
            }
        }
        if on_view.iter().any(|(_, d)| d.needs.model && d.needs.sited) {
            kept_sited = sited.and_then(Result::ok);
        } else if cache_stamp.is_some() {
            to_store = sited.and_then(Result::ok);
        }
    });
    let store = |g: Option<crate::program::impact_graph::SitedGraph>| {
        if let (Some(stamp), Some(g)) = (cache_stamp.clone(), g) {
            sited_cache::store(&first.key, stamp, g);
        }
    };
    let (target, fresh) = match built {
        Ok(Some(ViewModel { target, fresh, .. })) => (target, fresh),
        Ok(None) => {
            store(to_store);
            return finish(results);
        }
        Err(failure) => {
            for (i, (j, d)) in on_view.iter().enumerate() {
                results[i].get_or_insert_with(|| {
                    let _s = job_span(*j, jobs[*j], "compute");
                    capture(|| jobs[*j].view_failed(d.side, &failure))
                });
            }
            return finish(results);
        }
    };
    // The model demands; a graph demand is done.
    let on_view: Vec<(usize, (usize, &ViewDemand))> = on_view
        .iter()
        .copied()
        .enumerate()
        .filter(|(i, _)| results[*i].is_none())
        .collect();
    let mut view = View::new(target);
    // (2b) Each demand's part, the identity table shared and dropped here.
    let parts: Vec<Result<PlanPart, JobFailure>> = {
        let cx = ResolveCx::new(view.model(), &first.inputs);
        on_view
            .iter()
            .map(|(_, (j, d))| {
                let _s = job_span(*j, jobs[*j], "resolve");
                jobs[*j].resolve(d.side, &cx)
            })
            .collect()
    };
    // What each demand reads, kept before the parts' plans merge (D6.1, D6.2).
    let reads: Vec<Option<(Vec<_>, Vec<_>, bool, bool)>> = parts
        .iter()
        .map(|p| {
            p.as_ref().ok().map(|p| {
                let has_tree = p.plan.has_tree(JobId(0));
                (p.reads.clone(), p.plan.keys(), has_tree, p.plan.builds_l4())
            })
        })
        .collect();
    let fills: Vec<Vec<Cell>> = parts.iter().flatten().map(|p| p.plan.fills()).collect();
    let mut carries = Vec::new();
    let mut plans = Vec::new();
    for ((i, (j, _)), part) in on_view.iter().zip(parts) {
        match part {
            Ok(p) => {
                plans.push((job_id(*j), p.plan));
                carries.push(p.carry);
            }
            Err(f) => {
                carries.push(None);
                results[*i] = Some((Err(f), vec![]));
            }
        }
    }
    // (4)-(8) ONE plan, ONE prepare; its job lines are the `l4` solve's.
    let ((), l4_lines) = capture(|| view.prepare(&Plan::merge(plans)));
    let census = crate::engine::census::enabled();
    if census {
        shared_census(&fills);
    }
    let mut handed = Vec::new();
    // What a demand after each one reads, in one pass (G14).
    let mut last_reads = LastReads::default();
    for (k, r) in reads.iter().enumerate() {
        if let Some((cells, runs, _, _)) = r {
            last_reads.record(k, cells, runs);
        }
    }
    // Lent only to a job that reads the names: a lent target keeps its
    // `Cell::Base` parts, which `alsem query` releases.
    let mut lent = None;
    if on_view.iter().any(|(_, (j, _))| jobs[*j].reads_names()) {
        let (v, target) = view.lend_target();
        (view, lent) = (v, Some(target));
    }
    let names = lent.as_deref().map(job::TargetNames::new);
    let mut seen_jobs = HashSet::new();
    // (9) Each demand's compute, in job order.
    for (k, (i, (j, d))) in on_view.iter().enumerate() {
        // Once per job and view: `diff A A`'s two sides share one solve.
        let first_of_job = seen_jobs.insert(*j);
        let Some((_, keys, has_tree, builds_l4)) = reads[k].clone() else {
            continue;
        };
        let mut cx = ViewCx {
            view: &mut view,
            inputs: &d.inputs,
            fresh: fresh.as_ref(),
            job: job_id(*j),
            keys,
            has_tree,
            later: last_reads.after(k),
            carry: carries[k].take(),
            handed: &mut handed,
            sited: d.needs.sited.then_some(kept_sited.as_ref()),
            names: names.as_ref().map(|n| n as &dyn job::ViewNames),
        };
        let _s = job_span(*j, jobs[*j], "compute");
        let (side, own) = capture(|| jobs[*j].compute(d.side, &mut cx));
        let mut lines = if builds_l4 && first_of_job {
            l4_lines.clone()
        } else {
            vec![]
        };
        lines.extend(own);
        results[*i] = Some((side, lines));
    }
    if census {
        runs_census(&handed);
    }
    // Freeing the view is a large deallocation: named, so it is not left in an
    // enclosing span's self time (E12-C3, as analyze's `gate.teardown`).
    {
        let _s = pt::span("batch", "view.teardown");
        drop(names);
        drop(lent);
        drop(view);
        drop(fresh);
    }
    store(kept_sited.or(to_store));
    // The view's model is gone: its post-attach phase ends (#160 §4.1.4), so
    // the next view's build is in no phase.
    pt::end_phase("post_attach");
    finish(results)
}

/// D11's shared cells, after the view's one `prepare`: each is one allocation
/// however many jobs read it, so one line per cell names how many do
/// (`job_refs`: the demands whose own plan fills it; every model demand reads
/// the model). Its bytes are the cell's own buckets, printed once when it
/// was filled.
fn shared_census(fills: &[Vec<Cell>]) {
    let refs = |cell: Cell| fills.iter().filter(|f| f.contains(&cell)).count();
    for (name, n) in [
        ("model", fills.len()),
        ("rel", refs(Cell::Rel)),
        ("raw", refs(Cell::Raw)),
        ("l4", refs(Cell::L4)),
        ("det", refs(Cell::Det)),
    ] {
        eprintln!("[retained-census] batch.shared cell={name} job_refs={n}");
    }
}

/// D11's `runs`, after the view's computes: the bytes of each DISTINCT run
/// allocation handed to a job (`allocs` of them; a copy per job would count
/// twice) and how many jobs took one.
fn runs_census(handed: &[job::HandedRun]) {
    let mut distinct: Vec<&job::HandedRun> = Vec::new();
    for h in handed {
        if !distinct.iter().any(|d| d.1.ptr_eq(&h.1)) {
            distinct.push(h);
        }
    }
    let bytes: usize = distinct.iter().map(|d| d.2).sum();
    let mut jobs: Vec<JobId> = handed.iter().map(|h| h.0).collect();
    jobs.dedup();
    eprintln!(
        "[retained-census] batch.shared cell=runs bytes={bytes} allocs={} job_refs={}",
        distinct.len(),
        jobs.len()
    );
}

fn job_id(j: usize) -> JobId {
    JobId(u32::try_from(j).expect("a batch of at most u32::MAX jobs"))
}

#[cfg(test)]
mod tests {
    use super::job::*;
    use super::output::JobOutput;
    use super::*;
    use crate::program::inputs::{WorkspaceInputs, WorkspaceNeeds};

    /// A job with one demand on `key` over `inputs`; it never gets past the
    /// driver's checks in these tests.
    struct OnView(ViewKey, Arc<WorkspaceInputs>);

    impl Job for OnView {
        fn name(&self) -> &'static str {
            "test"
        }
        fn demands(&self) -> Vec<ViewDemand> {
            vec![ViewDemand {
                key: self.0.clone(),
                side: SideIx(0),
                needs: ViewNeeds::MODEL,
                inputs: Arc::clone(&self.1),
            }]
        }
        fn resolve(&self, _: SideIx, _: &ResolveCx<'_>) -> Result<PlanPart, JobFailure> {
            panic!("resolved past the driver's checks")
        }
        fn compute(&self, _: SideIx, _: &mut ViewCx<'_>) -> Result<SideDoc, JobFailure> {
            panic!("computed past the driver's checks")
        }
        fn view_failed(&self, _: SideIx, _: &ViewFailure) -> Result<SideDoc, JobFailure> {
            panic!("built past the driver's checks")
        }
        fn serialize(&self, _: Doc) -> JobOutput {
            unreachable!()
        }
    }

    /// #277 R5-3: two demands on one view key with two reads of the workspace
    /// are refused before the build. Precondition: the two reads are distinct
    /// `Arc`s of one workspace, so the key alone cannot tell them apart.
    #[test]
    fn a_view_refuses_two_reads_of_its_workspace() {
        let d = tempfile::tempdir().unwrap();
        let read = || WorkspaceInputs::read(d.path(), &WorkspaceNeeds::default());
        let (a, b) = (read(), read());
        assert!(!Arc::ptr_eq(&a, &b), "precondition: two reads");
        let key = ViewKey::new(d.path(), true, false);
        let (ja, jb) = (OnView(key.clone(), a), OnView(key, b));
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            drive(&[&ja, &jb], &mut |_, _, _| 0)
        }));
        let msg = r.expect_err("the driver refuses the view");
        let msg = msg
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| msg.downcast_ref::<String>().cloned())
            .unwrap_or_default();
        assert_eq!(msg, "a view's demands share one WorkspaceInputs");
    }

    /// A hand-stated job (#277 Task 7): its demands, stated by assignment and
    /// handed to the driver once; `fail` fails that side at `resolve`; each
    /// computed side's document is what `compute` returns. Its document is
    /// every side's result.
    struct Probe {
        demands: std::cell::RefCell<Vec<ViewDemand>>,
        reads_names: bool,
        fail: Option<u8>,
        plan: fn() -> Plan,
        reads: Vec<crate::engine::session::Cell>,
        compute: Box<Compute>,
    }

    type Sides = Vec<Result<u8, JobOutput>>;
    type Compute = dyn Fn(SideIx, &mut ViewCx<'_>) -> u8;

    impl Probe {
        fn new(demands: Vec<(ViewKey, &Arc<WorkspaceInputs>)>) -> Probe {
            let demands = demands
                .into_iter()
                .enumerate()
                .map(|(i, (key, inputs))| {
                    let side = SideIx(u8::try_from(i).unwrap());
                    ViewDemand::new(key, side, ViewNeeds::MODEL, Arc::clone(inputs))
                })
                .collect();
            Probe {
                demands: std::cell::RefCell::new(demands),
                reads_names: false,
                fail: None,
                plan: || Plan::merge(std::iter::empty()),
                reads: vec![],
                compute: Box::new(|side, _| side.0),
            }
        }
    }

    impl Job for Probe {
        fn name(&self) -> &'static str {
            "probe"
        }
        fn reads_names(&self) -> bool {
            self.reads_names
        }
        fn demands(&self) -> Vec<ViewDemand> {
            std::mem::take(&mut self.demands.borrow_mut())
        }
        fn resolve(&self, side: SideIx, _: &ResolveCx<'_>) -> Result<PlanPart, JobFailure> {
            if self.fail == Some(side.0) {
                return Err(JobOutput::line("side failed", 1));
            }
            Ok(PlanPart {
                plan: (self.plan)(),
                reads: self.reads.clone(),
                carry: None,
            })
        }
        fn compute(&self, side: SideIx, cx: &mut ViewCx<'_>) -> Result<SideDoc, JobFailure> {
            Ok(SideDoc::new((self.compute)(side, cx)))
        }
        fn view_failed(&self, _: SideIx, f: &ViewFailure) -> Result<SideDoc, JobFailure> {
            panic!("the fixture builds: {f:?}")
        }
        fn finalize(&self, sides: Vec<Result<SideDoc, JobFailure>>) -> Doc {
            let sides: Sides = sides.into_iter().map(|s| s.map(SideDoc::take)).collect();
            Doc::new(sides)
        }
        fn serialize(&self, _: Doc) -> JobOutput {
            unreachable!("driven, not serialized")
        }
    }

    /// Every job's sides, in job order.
    fn drive_probes(jobs: &[&dyn Job]) -> Vec<Sides> {
        let mut docs: Vec<Option<Sides>> = jobs.iter().map(|_| None).collect();
        drive(jobs, &mut |j, doc, _| {
            docs[j] = Some(doc.take());
            0
        });
        docs.into_iter().map(|d| d.expect("finalized")).collect()
    }

    fn r0(ws: &str) -> Arc<WorkspaceInputs> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/r0-corpus")
            .join(ws);
        WorkspaceInputs::read(&path, &WorkspaceNeeds::default())
    }

    /// Two single-app views of one workspace: `--no-roots-config` off and on.
    fn two_keys(inputs: &WorkspaceInputs) -> (ViewKey, ViewKey) {
        (
            ViewKey::new(&inputs.workspace, true, false),
            ViewKey::new(&inputs.workspace, true, true),
        )
    }

    /// #277 T21 (the driver half, D8): a job of two sides on two views whose
    /// first side fails, beside a plain job on the second view. The plain job
    /// still computes; the failed job reads no second view, and its second
    /// side holds the first side's failure.
    #[test]
    fn a_failed_side_stands_for_the_later_side() {
        let ws = r0("ws-d1-multi-caller");
        let (k0, k1) = two_keys(&ws);
        let mut two = Probe::new(vec![(k0, &ws), (k1.clone(), &ws)]);
        two.fail = Some(0);
        two.compute =
            Box::new(|side, _| panic!("side {side:?} computed after its old side failed"));
        let plain = Probe::new(vec![(k1, &ws)]);
        let docs = drive_probes(&[&two, &plain]);
        let failed = Err(JobOutput::line("side failed", 1));
        assert_eq!(docs[1], vec![Ok(0)], "the plain job computes");
        assert_eq!(docs[0], vec![failed.clone(), failed]);
    }

    /// #277 E12-C1 (D8's `[diff A B, diff B A]`): views are visited in order of
    /// first demand, so job 1's old side (on B) runs AFTER its new side (on A),
    /// and the job finalizes after B, its last view in visit order, with both
    /// sides.
    #[test]
    fn a_job_finalizes_after_its_last_view_in_visit_order() {
        let (a, b) = (r0("ws-d1-multi-caller"), r0("ws-d14-dead-routine"));
        let key = |ws: &WorkspaceInputs| ViewKey::new(&ws.workspace, true, false);
        let ab = Probe::new(vec![(key(&a), &a), (key(&b), &b)]);
        let ba = Probe::new(vec![(key(&b), &b), (key(&a), &a)]);
        let docs = drive_probes(&[&ab, &ba]);
        assert_eq!(docs, vec![vec![Ok(0), Ok(1)], vec![Ok(0), Ok(1)]]);
    }

    /// #277 E12-C2: the driver drops a demand's workspace read with its view,
    /// so the next view builds without it (standalone `diff A B` holds only
    /// B's read during B's build). The job holds no read of its own.
    #[test]
    fn a_view_drops_its_read_before_the_next_view() {
        let (a, b) = (r0("ws-d1-multi-caller"), r0("ws-d14-dead-routine"));
        let key = |ws: &WorkspaceInputs| ViewKey::new(&ws.workspace, true, false);
        let mut job = Probe::new(vec![(key(&a), &a), (key(&b), &b)]);
        let a_read = Arc::downgrade(&a);
        drop(a);
        job.compute = Box::new(move |side, _| {
            if side.0 == 1 {
                assert!(a_read.upgrade().is_none(), "A's read outlived its view");
            }
            side.0
        });
        assert_eq!(drive_probes(&[&job]), vec![vec![Ok(0), Ok(1)]]);
    }

    /// #277 R7-1 (D6.3): a real job made the way the binary makes it (its read
    /// in a [`HandOff`]) keeps no workspace read past its view. Two
    /// workspaces, no diff: `events fanout` on A, then a job on B that looks
    /// for A's read while B computes. Precondition: the job holds A's read
    /// before the batch runs (the test holds only a `Weak`). And (#277 final
    /// r1 FR-11) a job that fails its own validation after its read (a
    /// policy file that does not load) has no view and gives the read up
    /// when it fails, so it lives past no use.
    #[test]
    fn a_job_holds_no_read_past_its_view() {
        use crate::engine::gate::events::{EventsFanoutOptions, EventsJob};
        let (a, b) = (r0("ws-d1-multi-caller"), r0("ws-d14-dead-routine"));
        let a_read = Arc::downgrade(&a);
        let held = HandOff::new(a);
        let opts = EventsFanoutOptions {
            inputs: &held,
            format: "json",
            scope: crate::engine::l5::event_flow::Scope::Primary,
            coverage_policy: "warn",
            driver_version: "test",
            deterministic: true,
            strict: false,
            single_app: true,
        };
        let events = EventsJob::fanout(opts, None);
        assert!(a_read.upgrade().is_some(), "precondition: the job holds A");
        let key = ViewKey::new(&b.workspace, true, false);
        let mut later = Probe::new(vec![(key, &b)]);
        later.compute = Box::new(move |_, _| {
            assert!(a_read.upgrade().is_none(), "A's read outlived its view");
            1
        });
        let mut docs = 0;
        drive(&[&events, &later], &mut |_, _, _| {
            docs += 1;
            0
        });
        assert_eq!(docs, 2, "both jobs finalized");

        // FR-11: the policy job fails before any view.
        use crate::engine::gate::policy::pipeline::{
            PolicyCheckOptions, PolicyJob, policy_request,
        };
        let a = r0("ws-d1-multi-caller");
        let a_read = Arc::downgrade(&a);
        let held = HandOff::new(a);
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("bad.yaml");
        std::fs::write(&bad, "rules: [").unwrap();
        let request = crate::program::inputs::RequestInputs::read(
            &held.get().workspace,
            policy_request(bad.to_str(), false),
            None,
        );
        let opts = PolicyCheckOptions {
            inputs: &held,
            request: &request,
            format: "json",
            out: None,
            deterministic: true,
            strict: false,
            driver_version: "test",
            single_app: true,
        };
        assert!(a_read.upgrade().is_some(), "precondition: the job holds A");
        assert!(
            PolicyJob::new(opts).is_err(),
            "precondition: the policy fails"
        );
        assert!(a_read.upgrade().is_none(), "the failed job kept A's read");
    }

    /// Two jobs on two views: each view's names are built once, for its own
    /// model, and lending the target does not make the view a served one
    /// (explain refuses a served view without its revision's indexes).
    #[test]
    fn the_jobs_of_a_view_share_its_names() {
        let (a, b) = (r0("ws-d1-multi-caller"), r0("ws-d14-dead-routine"));
        let key = |ws: &WorkspaceInputs| ViewKey::new(&ws.workspace, true, false);
        // The side of each compute, in order.
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let job = || {
            let mut p = Probe::new(vec![(key(&a), &a), (key(&b), &b)]);
            p.reads_names = true;
            let seen = std::rc::Rc::clone(&seen);
            p.compute = Box::new(move |side, cx| {
                let (rollup, bare) = (cx.names().rollup(), cx.names().bare());
                assert!(std::ptr::eq(rollup.model, cx.view().model()));
                assert!(std::ptr::eq(bare.model, cx.view().model()));
                assert!(!cx.view().is_served());
                seen.borrow_mut().push(side.0);
                side.0
            });
            p
        };
        let (first, second) = (job(), job());
        job::NAME_BUILDS.set((0, 0));
        drive_probes(&[&first, &second]);
        assert_eq!(*seen.borrow(), [0, 0, 1, 1]);
        assert_eq!(job::NAME_BUILDS.get(), (2, 2), "one of each per view");
    }

    /// #277 D6.1, D6.2: on one view, a cell or run an earlier job releases or
    /// takes stays for a later job that declared it. Job 0 takes the run and
    /// releases `l4`; job 1 reads both after it.
    #[test]
    fn a_later_reader_keeps_its_cells_and_runs() {
        use crate::engine::session::Cell;
        let ws = r0("ws-d1-multi-caller");
        let (k, _) = two_keys(&ws);
        let plan = || Plan::for_test(vec![vec![]], true, true, 0);
        let mut first = Probe::new(vec![(k.clone(), &ws)]);
        first.plan = plan;
        first.compute = Box::new(|_, cx| {
            let key = cx.keys()[0].clone();
            drop(cx.take_run(&key));
            cx.release(Cell::L4);
            cx.release_all_but(&[]);
            0
        });
        let mut later = Probe::new(vec![(k, &ws)]);
        later.plan = plan;
        later.reads = vec![Cell::L4];
        later.compute = Box::new(|_, cx| {
            let key = cx.keys()[0].clone();
            drop(cx.take_run(&key));
            let _ = cx.view().l4();
            1
        });
        assert_eq!(
            drive_probes(&[&first, &later]),
            vec![vec![Ok(0)], vec![Ok(1)]]
        );
    }
}
