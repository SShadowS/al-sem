//! T-fresh, T-manifest, T-acquire-during/after, T-failed-build (design §5,
//! §11): a resident session over a temporary copy of a fixture with
//! packages, cross-app (the stage-4 workspace session refreshes it).

use std::sync::atomic::{AtomicBool, AtomicUsize};

use super::*;
use crate::engine::batch::output::{JobOutput, WriteAction};
use crate::engine::resident::manifest::tests::copy_fixture;
use crate::engine::resident::store::Control;

const ROUTINE: &str = "CallSymbolOnlyDep";

fn session(ws: &Path) -> Arc<ResidentSession> {
    Arc::new(ResidentSession::new(ws.to_path_buf(), false, "test".into()))
}

fn never() -> Option<Stop> {
    None
}

fn revision(p: &Pinned) -> &Arc<Revision> {
    match &p.built {
        Built::Revision(r) => r,
        Built::Graph(_) => panic!("a model session publishes a model revision"),
        Built::Failed(f) => panic!("the build failed: {:?}", f.failure),
    }
}

/// The query answered off the pinned revision.
fn warm(p: &Pinned) -> JobOutput {
    let rev = revision(p);
    let job = crate::engine::l4::effect_query_cli::QueryJob::effects(
        &rev.inputs,
        ROUTINE,
        "test",
        true,
        false,
    );
    rev.answer(&job, &Control::unreserved()).unwrap()
}

/// The query's cold standalone run over a fresh read of the disk.
fn cold(ws: &Path) -> JobOutput {
    let inputs = WorkspaceInputs::read(ws, &REVISION_READ);
    let job = crate::engine::l4::effect_query_cli::QueryJob::effects(
        &inputs, ROUTINE, "test", true, false,
    );
    crate::engine::batch::standalone_output(&job)
}

fn edit(ws: &Path, from: &str, to: &str) {
    let p = ws.join("Caller.al");
    let t = std::fs::read_to_string(&p).unwrap();
    assert!(t.contains(from), "precondition: {from} in Caller.al");
    std::fs::write(&p, t.replace(from, to)).unwrap();
}

/// T-fresh / T-manifest: no edit between asks → the same revision, no
/// rebuild; a body edit → a refreshed revision (generation 2, class B)
/// whose answer equals a cold run over the edited disk.
///
/// DISCRIMINATION (2026-11-02): skipping the freshness check (`if true ||
/// observed == p.manifest`) fails "the edit is seen" (generation stays 1);
/// the same break fails the latest-built test ("stale.stale") and the
/// verify test ("verify sees it").
#[test]
fn no_edit_reuses_the_revision_and_an_edit_refreshes_it() {
    let dir = copy_fixture("tests/fixtures/lsp-diff-deps");
    let ws = dir.path();
    let s = session(ws);
    let first = s.pin(Freshness::Fresh, &never).unwrap();
    let r1 = Arc::clone(revision(&first));
    assert_eq!(r1.id.generation, 1);
    assert!(r1.id.inputs_stamp.starts_with("al-sem-manifest-v1:"));
    let a1 = warm(&first);
    assert_eq!(a1, cold(ws));
    assert!(
        a1.exit == 0,
        "precondition: the query answers ({:?})",
        a1.message()
    );
    let again = s.pin(Freshness::Fresh, &never).unwrap();
    assert!(
        Arc::ptr_eq(revision(&again), &r1),
        "no edit: the same revision"
    );
    assert_eq!(s.stats().builds, 1);
    assert_eq!(s.stats().fresh_hits, 1);
    edit(ws, "Compute(5)", "Compute(7)");
    let after = s.pin(Freshness::Fresh, &never).unwrap();
    let r2 = revision(&after);
    assert_eq!(r2.id.generation, 2, "the edit is seen");
    assert_ne!(r2.id.inputs_stamp, r1.id.inputs_stamp);
    assert_eq!(s.stats().last_build_class.as_deref(), Some("B"));
    let a2 = warm(&after);
    assert_eq!(a2, cold(ws), "the refreshed answer equals cold");
    // The old revision is intact for a request that still holds it.
    assert_eq!(warm(&first), a1);
}

/// `latest-built`: the published revision at once, `stale` with the changed
/// path; a background refresh then publishes the new revision.
#[test]
fn latest_built_answers_stale_and_refreshes_in_the_background() {
    let dir = copy_fixture("tests/fixtures/lsp-diff-deps");
    let ws = dir.path();
    let s = session(ws);
    let first = s.pin(Freshness::Fresh, &never).unwrap();
    let r1 = Arc::clone(revision(&first));
    edit(ws, "Compute(5)", "Compute(8)");
    let stale = s.pin(Freshness::LatestBuilt, &never).unwrap();
    assert!(stale.stale);
    assert!(Arc::ptr_eq(revision(&stale), &r1));
    let caller = ws.join("Caller.al").to_string_lossy().into_owned();
    assert_eq!(stale.changed_paths, vec![caller]);
    let start = Instant::now();
    while s
        .published()
        .and_then(|b| b.revision_id())
        .map(|r| r.generation)
        != Some(2)
    {
        assert!(
            start.elapsed().as_secs() < 120,
            "the background refresh published"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let now = s.pin(Freshness::LatestBuilt, &never).unwrap();
    assert!(!now.stale);
    assert_eq!(warm(&now), cold(ws));
}

/// TLS-56: a metadata-only change (a chmod) moves ctime, so the next fresh
/// check hashes the file again and finds the same content (the same
/// revision answers); it keeps the new stats, so the check after it hashes
/// nothing (not every later check, until a rebuild).
///
/// DISCRIMINATION (2026-11-14): skipping the adopt on a fresh hit (`pin`'s
/// `adopt_stats` block) fails "the next check hashes nothing".
#[cfg(unix)]
#[test]
fn a_metadata_only_change_is_hashed_once() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let dir = copy_fixture("tests/fixtures/lsp-diff-deps");
    let ws = dir.path();
    let p = ws.join("Caller.al");
    let s = session(ws);
    let first = s.pin(Freshness::Fresh, &never).unwrap();
    let r1 = Arc::clone(revision(&first));
    let _ = s.pin(Freshness::Fresh, &never).unwrap();
    assert_eq!(
        s.stats().last_check_hashed,
        Some(0),
        "precondition: an unchanged disk hashes nothing"
    );
    let before = std::fs::metadata(&p).unwrap();
    let ctime = |m: &std::fs::Metadata| (m.ctime(), m.ctime_nsec());
    let mode = before.permissions().mode();
    let mut flip = mode ^ 0o004;
    for _ in 0..200 {
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(flip)).unwrap();
        if ctime(&std::fs::metadata(&p).unwrap()) != ctime(&before) {
            break;
        }
        flip ^= 0o004;
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_ne!(
        ctime(&std::fs::metadata(&p).unwrap()),
        ctime(&before),
        "precondition: ctime moved"
    );
    let again = s.pin(Freshness::Fresh, &never).unwrap();
    assert!(Arc::ptr_eq(revision(&again), &r1), "the same revision");
    assert_eq!(s.stats().last_check_hashed, Some(1), "hashed again once");
    let _ = s.pin(Freshness::Fresh, &never).unwrap();
    assert_eq!(
        s.stats().last_check_hashed,
        Some(0),
        "the next check hashes nothing"
    );
}

/// TLS-56: a rewrite that keeps length and mtime moves ctime, so `fresh`
/// sees it: the next pin is a new revision, equal to a cold build, with no
/// `verify` and no change notification.
///
/// DISCRIMINATION (2026-11-14): `ctime_ns` returning `None` (the stat key
/// back to length and mtime) fails "fresh sees a rewrite that keeps size and
/// mtime".
#[cfg(unix)]
#[test]
fn fresh_sees_a_rewrite_that_keeps_size_and_mtime() {
    let dir = copy_fixture("tests/fixtures/lsp-diff-deps");
    let ws = dir.path();
    let p = ws.join("Caller.al");
    let s = session(ws);
    let first = s.pin(Freshness::Fresh, &never).unwrap();
    let r1 = Arc::clone(revision(&first));
    use std::os::unix::fs::MetadataExt;
    let before = std::fs::metadata(&p).unwrap();
    let (len, mtime) = (before.len(), before.modified().unwrap());
    let ctime = |m: &std::fs::Metadata| (m.ctime(), m.ctime_nsec());
    let text = std::fs::read_to_string(&p).unwrap();
    assert_eq!(text.matches("Compute(5)").count(), 1, "precondition: edit");
    let new = text.replace("Compute(5)", "Compute(9)");
    // ctime moves to the file system's current timestamp tick: rewrite
    // (with mtime restored) until it has moved (the stated residual is a
    // rewrite within the same tick).
    let mut after = std::fs::metadata(&p).unwrap();
    for _ in 0..200 {
        std::fs::write(&p, &new).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
        after = std::fs::metadata(&p).unwrap();
        if ctime(&after) != ctime(&before) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_ne!(ctime(&after), ctime(&before), "precondition: ctime moved");
    assert_eq!(
        (after.len(), after.modified().unwrap()),
        (len, mtime),
        "precondition: the rewrite keeps size and mtime"
    );
    let now = s.pin(Freshness::Fresh, &never).unwrap();
    assert!(
        !Arc::ptr_eq(revision(&now), &r1),
        "fresh sees a rewrite that keeps size and mtime"
    );
    assert_eq!(warm(&now), cold(ws));
}

/// A rewrite that keeps length and mtime where the check has no ctime (a
/// platform without one, Windows; here forced on every platform with
/// `without_stat_ctime`, TLS-56): `fresh` misses it (the stated residual,
/// §5.3); `verify` hashes every input and refreshes; a change notification
/// on the path makes `fresh` re-hash it too.
///
/// DISCRIMINATION (2026-11-14): `Freshness::Verify` mapped to
/// `Hashing::Cached` in `pin` fails "verify sees it"; the dirty set ignored
/// in `observe`'s cached reuse (`!dirty.contains(path)` dropped) fails "the
/// notification is seen".
#[test]
fn verify_and_notify_changed_see_a_rewrite_that_keeps_its_stat() {
    let dir = copy_fixture("tests/fixtures/lsp-diff-deps");
    let ws = dir.path();
    let p = ws.join("Caller.al");
    let s =
        Arc::new(ResidentSession::new(ws.to_path_buf(), false, "test".into()).without_stat_ctime());
    let first = s.pin(Freshness::Fresh, &never).unwrap();
    let r1 = Arc::clone(revision(&first));
    let mtime = std::fs::metadata(&p).unwrap().modified().unwrap();
    let same_stat = |from: &str, to: &str| {
        assert_eq!(from.len(), to.len(), "precondition: the length is kept");
        edit(ws, from, to);
        std::fs::File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
    };
    same_stat("Compute(5)", "Compute(9)");
    let missed = s.pin(Freshness::Fresh, &never).unwrap();
    assert!(
        Arc::ptr_eq(revision(&missed), &r1),
        "precondition: fresh misses it"
    );
    let verified = s.pin(Freshness::Verify, &never).unwrap();
    assert_eq!(revision(&verified).id.generation, 2, "verify sees it");
    assert_eq!(warm(&verified), cold(ws));
    same_stat("Compute(9)", "Compute(4)");
    let missed = s.pin(Freshness::Fresh, &never).unwrap();
    assert_eq!(
        revision(&missed).id.generation,
        2,
        "precondition: fresh misses it"
    );
    s.notify_changed([p.clone()]);
    let notified = s.pin(Freshness::Fresh, &never).unwrap();
    assert_eq!(
        revision(&notified).id.generation,
        3,
        "the notification is seen"
    );
    assert_eq!(warm(&notified), cold(ws));
}

/// ENG-379: a path notified again while a check runs keeps its notification.
/// Forced: the check has hashed the notified file (unchanged), then the file
/// is rewritten with its length and mtime kept (no ctime here) and notified
/// again, then the check clears what it saw.
///
/// DISCRIMINATION: the check settling the last number given by now instead of
/// the last one it saw loses the second notification: "the second
/// notification is seen" fails (generation 1).
#[test]
fn a_check_keeps_a_notification_that_arrived_while_it_ran() {
    let dir = copy_fixture("tests/fixtures/lsp-diff-deps");
    let ws = dir.path().to_path_buf();
    let p = ws.join("Caller.al");
    let mtime = std::fs::metadata(&p).unwrap().modified().unwrap();
    let armed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let session: Arc<std::sync::OnceLock<std::sync::Weak<ResidentSession>>> = Arc::default();
    let (me, on, at) = (Arc::clone(&session), Arc::clone(&armed), p.clone());
    let root = ws.clone();
    let s = Arc::new(
        ResidentSession::new(ws.clone(), false, "test".into())
            .without_stat_ctime()
            .with_hook(Box::new(move |point, _| {
                if point == BuildPoint::AfterCheck && on.swap(false, Ordering::SeqCst) {
                    edit(&root, "Compute(5)", "Compute(9)");
                    std::fs::File::options()
                        .write(true)
                        .open(&at)
                        .unwrap()
                        .set_modified(mtime)
                        .unwrap();
                    let s = me.get().and_then(std::sync::Weak::upgrade).unwrap();
                    s.notify_changed([at.clone()]);
                }
            })),
    );
    let _ = session.set(Arc::downgrade(&s));
    s.pin(Freshness::Fresh, &never).unwrap();
    s.notify_changed([p]);
    armed.store(true, Ordering::SeqCst);
    let during = s.pin(Freshness::Fresh, &never).unwrap();
    assert_eq!(
        revision(&during).id.generation,
        1,
        "precondition: the check read the file before the rewrite"
    );
    assert!(!armed.load(Ordering::SeqCst), "precondition: rewritten");
    let after = s.pin(Freshness::Fresh, &never).unwrap();
    assert_eq!(
        revision(&after).id.generation,
        2,
        "the second notification is seen"
    );
    assert_eq!(warm(&after), cold(&ws));
}

/// ENG-379: a check beside a running build does not take that build's
/// notifications away. Forced: the build has read the edited file, then the
/// file is put back (its length and mtime kept, no ctime here) and notified,
/// then a check finds the published state fresh; only then the build
/// publishes the edited text. The next check must see that the disk moved.
///
/// DISCRIMINATION: a fresh check that also drops the paths it saw from the
/// notified ones fails "the notification reaches the build's state"
/// (generation 2, answered from text the disk no longer holds).
#[test]
fn a_check_beside_a_build_keeps_the_builds_notification() {
    let dir = copy_fixture("tests/fixtures/lsp-diff-deps");
    let ws = dir.path().to_path_buf();
    let p = ws.join("Caller.al");
    let mtime = std::fs::metadata(&p).unwrap().modified().unwrap();
    let rewrite = move |ws: &Path, from: &str, to: &str| {
        edit(ws, from, to);
        std::fs::File::options()
            .write(true)
            .open(ws.join("Caller.al"))
            .unwrap()
            .set_modified(mtime)
            .unwrap();
    };
    let armed = Arc::new(AtomicBool::new(false));
    let session: Arc<std::sync::OnceLock<std::sync::Weak<ResidentSession>>> = Arc::default();
    let (me, on, root) = (Arc::clone(&session), Arc::clone(&armed), ws.clone());
    let s = Arc::new(
        ResidentSession::new(ws.clone(), false, "test".into())
            .without_stat_ctime()
            .with_hook(Box::new(move |point, _| {
                if point == BuildPoint::AfterRead && on.swap(false, Ordering::SeqCst) {
                    rewrite(&root, "Compute(9)", "Compute(5)");
                    let s = me.get().and_then(std::sync::Weak::upgrade).unwrap();
                    s.notify_changed([root.join("Caller.al")]);
                    // `LatestBuilt`: a check that finds a change would wait
                    // for this very build under `Fresh`.
                    let beside = s.pin(Freshness::LatestBuilt, &never).unwrap();
                    assert!(
                        !beside.stale && revision(&beside).id.generation == 1,
                        "precondition: the published state is fresh beside the build"
                    );
                }
            })),
    );
    let _ = session.set(Arc::downgrade(&s));
    s.pin(Freshness::Fresh, &never).unwrap();
    rewrite(&ws, "Compute(5)", "Compute(9)");
    s.notify_changed([p]);
    armed.store(true, Ordering::SeqCst);
    let built = s.pin(Freshness::Fresh, &never).unwrap();
    assert!(!armed.load(Ordering::SeqCst), "precondition: put back");
    assert_eq!(
        revision(&built).id.generation,
        2,
        "precondition: the build published what it had read"
    );
    assert_eq!(
        s.stats().discarded_builds,
        0,
        "precondition: the build did not see the file being put back"
    );
    let after = s.pin(Freshness::Fresh, &never).unwrap();
    assert_eq!(
        revision(&after).id.generation,
        3,
        "the notification reaches the build's state"
    );
    assert_eq!(warm(&after), cold(&ws));
}

/// T-acquire-during: the read consumes B while the disk holds A before and
/// after (an overwrite and restore during acquisition): the build is
/// discarded and retried, and the published revision is A's.
///
/// DISCRIMINATION (2026-11-02): comparing only before and after
/// (`check_consistent(&m_before, &m_before, &m_after)`) publishes B's build:
/// "the first attempt is discarded" fails (0 discards).
#[test]
fn a_read_during_a_rewrite_is_discarded_and_retried() {
    let dir = copy_fixture("tests/fixtures/lsp-diff-deps");
    let ws = dir.path().to_path_buf();
    let p = ws.join("Caller.al");
    let a = std::fs::read_to_string(&p).unwrap();
    let b = a.replace("Compute(5)", "Compute(6)");
    let cold_a = cold(&ws);
    let (pa, pb) = (p.clone(), b.clone());
    let hook: BuildHook = Box::new(move |point, attempt| match (point, attempt) {
        (BuildPoint::BeforeRead, 0) => std::fs::write(&pa, &pb).unwrap(),
        (BuildPoint::AfterRead, 0) => std::fs::write(&pa, &a).unwrap(),
        _ => {}
    });
    let s = Arc::new(ResidentSession::new(ws.clone(), false, "test".into()).with_hook(hook));
    let pinned = s.pin(Freshness::Fresh, &never).unwrap();
    assert_eq!(
        s.stats().discarded_builds,
        1,
        "the first attempt is discarded"
    );
    assert_eq!(warm(&pinned), cold_a, "the published answer is A's");
}

/// T-acquire-after: a package acquired as A and overwritten after the read
/// (restored before `M_after`): the build consumes the owned image A, so it
/// publishes A's answer and is not discarded.
#[test]
fn a_package_overwritten_after_its_acquisition_is_not_consumed() {
    let dir = copy_fixture("tests/fixtures/lsp-diff-deps");
    let ws = dir.path().to_path_buf();
    let pkg = ws.join(".alpackages/aaaaaaaa-0000-0000-0000-000000000001.app");
    let a = std::fs::read(&pkg).unwrap();
    let cold_a = cold(&ws);
    let (pk, bytes) = (pkg.clone(), a.clone());
    let hook: BuildHook = Box::new(move |point, attempt| match (point, attempt) {
        (BuildPoint::AfterRead, 0) => std::fs::write(&pk, b"not a package").unwrap(),
        (BuildPoint::AfterBuild, 0) => std::fs::write(&pk, &bytes).unwrap(),
        _ => {}
    });
    let s = Arc::new(ResidentSession::new(ws.clone(), false, "test".into()).with_hook(hook));
    let pinned = s.pin(Freshness::Fresh, &never).unwrap();
    assert_eq!(s.stats().discarded_builds, 0);
    assert_eq!(warm(&pinned), cold_a);
}

/// Inputs that move during every attempt: `inputsUnstable` after the bound.
#[test]
fn inputs_moving_on_every_attempt_are_unstable() {
    let dir = copy_fixture("tests/fixtures/lsp-diff-deps");
    let ws = dir.path().to_path_buf();
    let p = ws.join("Caller.al");
    let n = Arc::new(AtomicUsize::new(0));
    let (pp, nn) = (p.clone(), Arc::clone(&n));
    let hook: BuildHook = Box::new(move |point, _| {
        if point == BuildPoint::AfterRead {
            let i = nn.fetch_add(1, Ordering::SeqCst);
            let t = std::fs::read_to_string(&pp).unwrap();
            std::fs::write(&pp, format!("{t}// {i}\n")).unwrap();
        }
    });
    let s = Arc::new(ResidentSession::new(ws, false, "test".into()).with_hook(hook));
    let err = s.pin(Freshness::Fresh, &never).err().unwrap();
    assert!(
        matches!(&err, PinError::Unstable(m) if m.contains("al:Caller.al") && m.contains("3 attempts")),
        "{err:?}"
    );
    assert_eq!(n.load(Ordering::SeqCst), BUILD_ATTEMPTS);
    assert!(s.published().is_none(), "nothing published");
}

/// T-failed-build: a workspace whose model does not build (no `app.json`
/// id) publishes its failure, `revision: null`; the failure keeps its read.
#[test]
fn a_failed_build_is_published_with_no_revision() {
    let dir = copy_fixture("tests/fixtures/lsp-diff-deps");
    let ws = dir.path();
    let p = ws.join("app.json");
    let t = std::fs::read_to_string(&p).unwrap();
    std::fs::write(&p, t.replace("\"id\"", "\"notId\"")).unwrap();
    let s = session(ws);
    let pinned = s.pin(Freshness::Fresh, &never).unwrap();
    let Built::Failed(f) = &pinned.built else {
        panic!("precondition: the build fails");
    };
    assert!(
        matches!(&f.failure.target, TargetFailure::Layout(why) if why.contains("no string `id`")),
        "{:?}",
        f.failure.target
    );
    assert!(pinned.built.revision_id().is_none());
    assert_eq!(s.stats().builds, 1);
}

/// `--low-mem` (design §7) through the resident session: the query of a
/// routine calling into a source-bearing dependency, answered off each
/// revision, equals a cold run after the first build, a body edit (B) and a
/// declaration edit (S, every dependency file parsed again), in both modes.
#[test]
fn low_mem_answers_equal_cold_after_b_and_s() {
    fn query(inputs: &Arc<WorkspaceInputs>) -> crate::engine::l4::effect_query_cli::QueryJob<'_> {
        crate::engine::l4::effect_query_cli::QueryJob::effects(
            inputs,
            "CallEmbeddedSourceDep",
            "test",
            true,
            false,
        )
    }
    for low_mem in [false, true] {
        let dir = copy_fixture("tests/fixtures/lsp-diff-deps");
        let ws = dir.path();
        let s = Arc::new(
            ResidentSession::new(ws.to_path_buf(), false, "test".into()).with_low_mem(low_mem),
        );
        assert_eq!(s.low_mem(), low_mem);
        let check = |what: &str| {
            let p = s.pin(Freshness::Fresh, &never).unwrap();
            let rev = revision(&p);
            let warm = rev
                .answer(&query(&rev.inputs), &Control::unreserved())
                .unwrap();
            let inputs = WorkspaceInputs::read(ws, &REVISION_READ);
            let cold = crate::engine::batch::standalone_output(&query(&inputs));
            assert!(
                warm.exit == 0,
                "precondition: {what} answers ({:?})",
                warm.message()
            );
            assert_eq!(warm, cold, "low_mem={low_mem} {what}: warm equals cold");
            s.last_refresh()
        };
        check("first build");
        edit(ws, "DoWork(3)", "DoWork(4)");
        let r = check("body edit").expect("a refresh report");
        assert_eq!(r.class, ChangeClass::BodyOnly);
        assert_eq!(r.dependency_files_parsed, 0);
        edit(
            ws,
            "    procedure CallEmbeddedSourceDep()",
            "    procedure Added()\n    begin\n    end;\n\n    procedure CallEmbeddedSourceDep()",
        );
        let r = check("declaration edit").expect("a refresh report");
        assert_eq!(r.class, ChangeClass::Declaration);
        // No dependency file read the workspace codeunit (the finer S rule,
        // `program::session::dep_record`): none is resolved or parsed again.
        assert!(r.dependency_rule);
        assert_eq!(r.dependency_files_resolved, 0);
        assert_eq!(r.dependency_files_parsed, 0);
    }
}

/// ENG-762 stage 7: query, explain, prove and digest on routines that reach a write (and,
/// after the body edit, a commit) through a configured dispatch equal a cold run after each
/// edit, in both modes. `--low-mem` holds no dependency tree then, and the dispatcher is in
/// the dependency, shipped as a package (a source folder is parsed again every time, so its
/// trees are always held). The control: every answer on the arm-only root says so.
#[test]
fn configured_dispatch_answers_equal_cold_after_b_and_s() {
    use super::incr_tests::{Cmd, assert_answers_equal_cold, edit, job, pin};
    for low_mem in [false, true] {
        let dir = copy_fixture("tests/fixtures/dependency-callers");
        crate::program::model::program_calls::configured_sites_tests::package_dependency(
            dir.path(),
        );
        let ws = dir.path().join("ws");
        let s =
            Arc::new(ResidentSession::new(ws.clone(), false, "test".into()).with_low_mem(low_mem));
        edit(
            &ws,
            "src/Callers.al",
            "codeunit 52808 \"CF Outer\"",
            "codeunit 52893 \"CF Buttons\"\n{\n    procedure HoldNow()\n    begin\n        Route(true);\n    end;\n\n    local procedure Route(OnHold: Boolean)\n    var\n        Handling: Codeunit \"Workflow Response Handling\";\n        StepInstance: Record \"Workflow Step Instance\";\n        V: Variant;\n    begin\n        if OnHold then\n            Clear(V)\n        else\n            Handling.ExecuteResponse(V, StepInstance, V);\n    end;\n}\n\ncodeunit 52808 \"CF Outer\"",
        );
        let check = |step: &str, class: Option<ChangeClass>, commits: bool, holds: bool| {
            let rev = pin(&s);
            if let Some(class) = class {
                assert_eq!(s.last_refresh().expect("a report").class, class, "{step}");
            }
            assert_answers_equal_cold(step, &rev, &ws, &["Approve", "Mixed", "HoldNow"]);
            let mut says = vec![
                // The arm is deeper than the index reads, so the cone's totals alone say it.
                (
                    Cmd::Query,
                    "Approve",
                    "\"conditional\":{\"wholeCone\":{",
                    true,
                ),
                (Cmd::Explain, "Approve", "\"conditional\":[{", true),
                (Cmd::Digest, "Approve", "\"conditional\":[{", true),
                // Its literal decides whether it reaches the dispatch at all.
                (Cmd::Digest, "HoldNow", "\"conditional\":[{", !holds),
            ];
            if commits {
                says.push((Cmd::Prove, "Approve", "\"configured-dispatch\"", true));
            }
            for (cmd, root, words, has) in says {
                let out = rev
                    .answer(&*job(cmd, &rev.inputs, root), &Control::unreserved())
                    .unwrap();
                let [WriteAction::Stdout(bytes), ..] = &out.actions[..] else {
                    panic!("{step}: {cmd:?} writes stdout first: {out:?}");
                };
                let mut text = String::from_utf8_lossy(bytes).into_owned();
                text.retain(|c| !c.is_whitespace());
                assert_eq!(
                    text.contains(words),
                    has,
                    "low_mem={low_mem} {step}: {cmd:?} {root} has the configured facts: {text}"
                );
            }
        };
        check("cold", None, false, true);
        edit(
            &ws,
            "src/Callers.al",
            "        Log.Insert();\n",
            "        Log.Insert();\n        Commit();\n",
        );
        check("body edit", Some(ChangeClass::BodyOnly), true, true);
        edit(
            &ws,
            "src/Callers.al",
            "procedure CallTarget()",
            "procedure CallTarget(X: Integer)",
        );
        check("signature edit", Some(ChangeClass::Declaration), true, true);
        edit(&ws, "src/Callers.al", "Route(true);", "Route(false);");
        check("the flag's edit", Some(ChangeClass::BodyOnly), true, false);
    }
}

/// A request that stops before its build begins builds nothing.
#[test]
fn a_stopped_request_builds_nothing() {
    let dir = copy_fixture("tests/fixtures/lsp-diff-deps");
    let s = session(dir.path());
    let err = s
        .pin(Freshness::Fresh, &|| Some(Stop::Deadline))
        .err()
        .unwrap();
    assert_eq!(err, PinError::Stopped(Stop::Deadline));
    assert_eq!(s.stats().builds, 0);
}

mod budget {
    //! T-budget (design §4.5, §7, §11): reserve-or-fail, the impossible
    //! budget, the eviction order, a workload refused before anything is
    //! read, and recovery after a size-reducing edit.

    use super::*;
    use crate::engine::resident::budget::{
        Budget, Case, Estimates, FakeMeter, InputSizes, MIB, Meter,
    };
    use crate::engine::resident::store::Guard;
    use std::sync::atomic::Ordering;
    use std::sync::{OnceLock, Weak};

    /// One artifact's resident cost under [`FillMeter`].
    const UNIT: u64 = 1_000;

    /// A meter whose RSS is `base` plus [`UNIT`] per artifact the published
    /// revision filled and did not evict: a fill leaves `UNIT` resident and
    /// an eviction frees it, as the real allocator roughly does.
    struct FillMeter {
        base: u64,
        session: OnceLock<Weak<ResidentSession>>,
    }

    impl Meter for FillMeter {
        fn rss(&self) -> u64 {
            let Some(s) = self.session.get().and_then(Weak::upgrade) else {
                return self.base;
            };
            match s.published() {
                Some(Built::Revision(r)) => {
                    let fills: u64 = r.fill_counts().values().sum();
                    self.base + UNIT * fills.saturating_sub(r.stats().evictions)
                }
                _ => self.base,
            }
        }
        fn peak(&self) -> u64 {
            self.rss()
        }
        fn reset_peak(&self) {}
    }

    /// Every case observed at `est`, so the estimates are the test's.
    fn small_estimates(single_app: bool, est: u64) -> Estimates {
        let mut e = Estimates::new(single_app);
        for case in [
            Case::Cold,
            Case::Incremental,
            Case::Trees,
            Case::Fill("fold"),
            Case::Fill("l4"),
            Case::Fill("det"),
            Case::Fill("run"),
            Case::Fill("raw"),
            Case::Fill("rules"),
            Case::Fill("ordering"),
            Case::Fill("explain_indexes"),
        ] {
            e.observe(case, est);
        }
        e
    }

    /// `job` answered off `rev` the way the child answers it: every fill
    /// and the trees reserve through the session.
    fn answer_budgeted(
        s: &ResidentSession,
        rev: &Revision,
        job: &dyn crate::engine::batch::job::Job,
    ) -> Result<JobOutput, crate::engine::resident::store::PrepareError> {
        let budget = s.budget().unwrap();
        let reserve = |kind: &'static str, _: usize| -> Result<Guard<'_>, String> {
            let case = if kind == "trees" {
                Case::Trees
            } else {
                Case::Fill(kind)
            };
            let estimate = budget.estimate(case, InputSizes::default());
            s.reserve_or_reclaim(budget, case, estimate, 1, &|| false)
                .map(|r| Box::new(r) as Guard<'_>)
                .map_err(|f| f.message())
        };
        rev.answer(
            job,
            &Control {
                stop: &|| None,
                reserve: &reserve,
            },
        )
    }

    fn prove<'a>(rev: &'a Revision) -> crate::engine::l5::prove::ProveJob<'a> {
        crate::engine::l5::prove::ProveJob {
            detectors: crate::engine::l5::detectors::default_detectors(),
            inputs: &rev.inputs,
            routine_selector: "ForwardedAfterValidate",
            question_text: "may-commit",
            alsem_ver: "test",
            deterministic: true,
            single_app: true,
            closed_world: false,
            assume_no_dependents: false,
            human: false,
            detail: false,
            out: None,
            slice: None,
            surface: Default::default(),
        }
    }

    fn explain(rev: &Revision) -> crate::engine::l5::explain::ExplainJob<'_> {
        use crate::engine::l5::explain::{ExplainJob, ExplainMode, ExplainRequest};
        ExplainJob::new(
            ExplainRequest {
                inputs: &rev.inputs,
                mode: ExplainMode::Routines(vec!["ForwardedAfterValidate".into()]),
                single_app: true,
            },
            false,
            None,
        )
    }

    /// Reserve-or-fail with real artifacts: a fill that does not fit
    /// evicts in the design's order (raw, rows, run, ...) only until it
    /// fits, never the L4 seed, and its answer is the cold one; a fill that
    /// cannot fit even above the retained floor fails at once with
    /// `budget`, evicting nothing.
    ///
    /// DISCRIMINATION (2026-11-02): reclaiming L4 first (`"l4"` at the head
    /// of `EVICTION_ORDER`) fails "L4 is never evicted" (the snapshot after
    /// explain is `[fold, det, run]`); dropping the impossibility check in
    /// `reserve_or_reclaim` (`Err(f) if false`) fails the last assertion
    /// (`impossible` 2, not 1: the refusal went through a needless reclaim
    /// and was refused again instead of failing at once).
    #[test]
    fn a_fill_that_does_not_fit_evicts_in_order_and_an_impossible_one_fails_at_once() {
        let dir = copy_fixture("tests/r0-corpus/ws-d37");
        let meter = Arc::new(FillMeter {
            base: 100 * UNIT,
            session: OnceLock::new(),
        });
        let budget = Arc::new(Budget::new(
            u64::MAX / 4,
            meter.clone(),
            small_estimates(true, 10),
        ));
        let s = Arc::new(
            ResidentSession::new(dir.path().to_path_buf(), true, "test".into())
                .with_budget(Arc::clone(&budget)),
        );
        let _ = meter.session.set(Arc::downgrade(&s));
        let pinned = s.pin(Freshness::Fresh, &never).unwrap();
        let rev = revision(&pinned);
        let cold_prove = crate::engine::batch::standalone_output(&prove(rev));
        let cold_explain = crate::engine::batch::standalone_output(&explain(rev));
        assert_eq!(answer_budgeted(&s, rev, &prove(rev)).unwrap(), cold_prove);
        let kinds =
            |r: &Revision| -> Vec<&'static str> { r.snapshot().keys().map(|k| k.kind()).collect() };
        assert!(kinds(rev).contains(&"run") && kinds(rev).contains(&"l4"));
        // Explain's indexes (plan 2026-11-03 W2) prepared up front, so the
        // explain below reserves once (its trees), as the test states.
        rev.prepare_keys(
            &[crate::engine::resident::revision::ArtifactKey::ExplainIndexes],
            &Control::unreserved(),
        )
        .unwrap();
        // Precondition by assignment: nothing more fits now.
        let rss = meter.rss();
        budget.set_budget(rss);
        assert_eq!(
            answer_budgeted(&s, rev, &explain(rev)).unwrap(),
            cold_explain
        );
        let after = kinds(rev);
        assert!(after.contains(&"l4"), "L4 is never evicted: {after:?}");
        assert!(!after.contains(&"run"), "the run went first: {after:?}");
        assert!(
            after.contains(&"det"),
            "and nothing more than needed: {after:?}"
        );
        let st = budget.status();
        assert_eq!((st.reclaims, st.evicted), (1, 1), "{st:?}");
        assert!(!st.admission_closed, "admission reopened");
        // Impossible: the floor (the L4 seed and the base) plus the estimate
        // exceeds the budget whatever is evicted.
        s.update_floor();
        budget.set_budget(budget.retained_floor() + 5);
        let evictions = rev.stats().evictions;
        let err = answer_budgeted(&s, rev, &prove(rev)).unwrap_err();
        assert!(
            matches!(&err, crate::engine::resident::store::PrepareError::Budget(m)
                if m.contains("cannot fit above the retained floor")),
            "{err:?}"
        );
        assert_eq!(
            rev.stats().evictions,
            evictions,
            "an impossible fill evicts nothing"
        );
        assert_eq!(budget.status().impossible, 1);
    }

    /// What a request holds is no room: with every artifact pinned for a
    /// request's compute, the retained floor is the whole RSS (nothing a
    /// reclaim could evict), so a reservation that would fit above the floor
    /// of free artifacts is impossible at once and evicts nothing. (Counted
    /// as room, a large impact on a large workspace that held its own tree
    /// and raw facts read a floor that was too low: its reclaim evicted the
    /// session's dependency rows and was refused anyway.)
    ///
    /// DISCRIMINATION (2026-11-05): the floor from `evictable_bytes` (every
    /// evictable artifact, held or not) fails "a held artifact is no room"
    /// (the floor stays below the RSS); restored, passes.
    #[test]
    fn held_artifacts_are_no_room_for_a_reclaim() {
        let dir = copy_fixture("tests/r0-corpus/ws-d37");
        let meter = Arc::new(FillMeter {
            base: 100 * UNIT,
            session: OnceLock::new(),
        });
        let budget = Arc::new(Budget::new(
            u64::MAX / 4,
            meter.clone(),
            small_estimates(true, 10),
        ));
        let s = Arc::new(
            ResidentSession::new(dir.path().to_path_buf(), true, "test".into())
                .with_budget(Arc::clone(&budget)),
        );
        let _ = meter.session.set(Arc::downgrade(&s));
        let pinned = s.pin(Freshness::Fresh, &never).unwrap();
        let rev = revision(&pinned);
        answer_budgeted(&s, rev, &prove(rev)).unwrap();
        let evictable = rev.evictable_bytes();
        assert!(evictable > 0, "precondition: evictable artifacts");
        s.update_floor();
        let free_floor = budget.retained_floor();
        assert_eq!(free_floor, meter.rss() - evictable, "nothing held");
        // A request holding every artifact for its compute.
        let keys = rev.keys_where(|_| true);
        let held = rev.hold_keys(&keys);
        s.update_floor();
        assert_eq!(
            budget.retained_floor(),
            meter.rss(),
            "a held artifact is no room"
        );
        // Fits above the free floor, not above the RSS.
        budget.set_budget(meter.rss());
        let estimate = evictable / 2 + 1;
        assert!(free_floor + estimate <= budget.budget(), "precondition");
        let evictions = rev.stats().evictions;
        let refusal = s
            .reserve_or_reclaim(&budget, Case::Trees, estimate, 1, &|| false)
            .err()
            .expect("refused");
        assert!(refusal.impossible, "{refusal:?}");
        assert_eq!(rev.stats().evictions, evictions, "nothing is evicted");
        drop(held);
        s.update_floor();
        assert_eq!(budget.retained_floor(), free_floor);
    }

    /// ENG-384: a refresh is admitted ahead of the asks that wait: with
    /// another refresh waiting (stated, not raced) an ask is held back, and
    /// `pin_refresh` is not. It holds its place for the pin only.
    ///
    /// DISCRIMINATION: `pin_refresh` using `admit` is held back too: stopped.
    /// Giving its place back before the pin fails "a holder while it pins".
    #[test]
    fn a_refresh_is_admitted_ahead_of_the_asks() {
        let dir = copy_fixture("tests/r0-corpus/ws-d37");
        let budget = Arc::new(Budget::new(
            u64::MAX / 2,
            Arc::new(crate::engine::resident::budget::ProcMeter),
            small_estimates(true, 10),
        ));
        let (b, at_check) = (Arc::clone(&budget), Arc::new(AtomicUsize::new(0)));
        let seen = Arc::clone(&at_check);
        let s = Arc::new(
            ResidentSession::new(dir.path().to_path_buf(), true, "test".into())
                .with_budget(Arc::clone(&budget))
                .with_hook(Box::new(move |point, _| {
                    if point == BuildPoint::AfterCheck {
                        seen.store(b.status().holders as usize, Ordering::SeqCst);
                    }
                })),
        );
        let (_, built) = s.pin_refresh(&never).unwrap();
        assert!(built);
        let waiting = budget.first_wait();
        assert!(budget.admit(&|| true).is_none(), "precondition: asks wait");
        // `stop` is read only at a closed gate or before a build: neither here.
        let (pinned, built) = s
            .pin_refresh(&|| Some(Stop::Cancelled))
            .expect("the refresh goes first");
        assert!(!built, "already fresh");
        assert_eq!(revision(&pinned).id.generation, 1);
        assert_eq!(at_check.load(Ordering::SeqCst), 1, "a holder while it pins");
        assert_eq!(budget.status().holders, 0, "its place is given back");
        drop(waiting);
    }

    /// A workload whose pre-model estimate exceeds the budget is refused
    /// before anything is read (no acquisition, no model); a size-reducing
    /// edit lowers the estimate and the next request builds.
    ///
    /// DISCRIMINATION (2026-11-02): estimating the build from no sizes
    /// instead of the observed manifest's (`budget.estimate(case,
    /// Default::default())` in `build_locked`) fails "refused": the padded
    /// workspace is built (and read) in full.
    #[test]
    fn a_workload_over_the_budget_is_refused_before_reading_and_recovers_after_an_edit() {
        let dir = copy_fixture("tests/r0-corpus/ws-d37");
        let ws = dir.path();
        let pad = ws.join("src").join("Padding.al");
        // 200 KiB of comment: ~200 MiB at 1,000 bytes per `.al` byte.
        std::fs::write(&pad, "// padding\n".repeat(200 * 1024 / 11)).unwrap();
        let mut e = Estimates::new(true);
        e.per_al_byte = 1_000;
        e.floor = 0;
        let meter = Arc::new(FakeMeter::default());
        let budget = Arc::new(Budget::new(100 * MIB, meter, e));
        let reads = Arc::new(AtomicUsize::new(0));
        let r = Arc::clone(&reads);
        let s = Arc::new(
            ResidentSession::new(ws.to_path_buf(), true, "test".into())
                .with_budget(Arc::clone(&budget))
                .with_hook(Box::new(move |point, _| {
                    if point == BuildPoint::BeforeRead {
                        r.fetch_add(1, Ordering::SeqCst);
                    }
                })),
        );
        let err = s.pin(Freshness::Fresh, &never).err().expect("refused");
        let PinError::Budget(refusal) = err else {
            panic!("a budget refusal, got {err:?}")
        };
        assert!(
            refusal.impossible && refusal.case == Case::Cold,
            "{refusal:?}"
        );
        assert!(refusal.estimate > 100 * MIB);
        assert_eq!(reads.load(Ordering::SeqCst), 0, "refused before the read");
        assert!(s.published().is_none());
        std::fs::remove_file(&pad).unwrap();
        let pinned = s
            .pin(Freshness::Fresh, &never)
            .expect("recovery after the edit");
        assert!(pinned.built.revision_id().is_some());
        assert_eq!(reads.load(Ordering::SeqCst), 1);
    }

    /// ENG-375: two admitted pins of one workspace, the build refused under
    /// the builder lock but possible (a held reservation leaves no room; it
    /// could fit once that goes). The first pin to the builder closes
    /// admission and waits for the in-flight releasers; the second is parked
    /// on the builder lock and can release nothing before that build ends.
    /// The reclaim must not wait for it: both pins return (each refused), by
    /// the counts at once, not by the cap (set above the deadline).
    ///
    /// DISCRIMINATION: `wait_for_releasers` counting a holder parked on the
    /// builder as a releaser (no `builder_waiters` in `blocked`) waits for the
    /// cap: the 20 s deadline fails (red on the r1 code: 60 s timeout). Run
    /// once per pin path that takes the builder (`build`, `pin_sited`,
    /// `pin_needs`), each registering itself (Fable code r4 P2-2).
    #[test]
    fn a_reclaim_under_the_builder_does_not_wait_for_a_pin_parked_on_it() {
        parked_pins_return(PinPath::Build);
    }

    #[test]
    fn a_sited_reclaim_under_the_builder_does_not_wait_for_a_parked_pin() {
        parked_pins_return(PinPath::Sited);
    }

    #[test]
    fn a_needs_rebuild_under_the_builder_does_not_wait_for_a_parked_pin() {
        parked_pins_return(PinPath::Needs);
    }

    #[derive(Clone, Copy)]
    enum PinPath {
        /// `pin` with nothing published: `build`.
        Build,
        /// `pin_sited` over a published revision without the graph.
        Sited,
        /// `pin_needs` over a published revision without table events.
        Needs,
    }

    fn parked_pins_return(path: PinPath) {
        let dir = copy_fixture("tests/r0-corpus/ws-d37");
        let meter = Arc::new(FakeMeter::default());
        let budget = Arc::new(Budget::new(u64::MAX / 4, meter, small_estimates(true, 10)));
        budget.set_wait_cap(std::time::Duration::from_secs(30));
        let s = Arc::new(
            ResidentSession::new(dir.path().to_path_buf(), true, "test".into())
                .with_needs(crate::engine::batch::job::ViewNeeds::MODEL)
                .with_budget(Arc::clone(&budget)),
        );
        if !matches!(path, PinPath::Build) {
            // A published revision first, while there is room.
            s.pin(Freshness::Fresh, &never).expect("first revision");
        }
        // Precondition by assignment: refused (no room), not impossible (the
        // retained floor is 0).
        let held = budget.reserve(Case::Trees, u64::MAX / 4 - 1).unwrap();
        let both_admitted = Arc::new(std::sync::Barrier::new(2));
        let (tx, rx) = std::sync::mpsc::channel();
        for _ in 0..2 {
            let (s, budget, both, tx) = (
                Arc::clone(&s),
                Arc::clone(&budget),
                Arc::clone(&both_admitted),
                tx.clone(),
            );
            std::thread::spawn(move || {
                let admitted = budget.admit(&|| false).expect("admitted");
                both.wait();
                let r = match path {
                    PinPath::Build => s.pin(Freshness::Fresh, &never),
                    PinPath::Sited => s.pin_sited(Freshness::Fresh, &never),
                    PinPath::Needs => s.pin_needs(
                        Freshness::Fresh,
                        crate::engine::batch::job::ViewNeeds::TABLE_EVENTS.assembly(),
                        &never,
                    ),
                };
                drop(admitted);
                let _ = tx.send(r.err());
            });
        }
        for _ in 0..2 {
            let err = rx
                .recv_timeout(std::time::Duration::from_secs(20))
                .expect("both pins return: no deadlock between the reclaim and a parked pin");
            assert!(
                matches!(err, Some(PinError::Budget(ref r)) if !r.impossible),
                "a possible refusal, got {err:?}"
            );
        }
        drop(held);
        let st = budget.status();
        assert_eq!(st.holders, 0);
        assert_eq!(st.wait_cap_expiries, 0, "ended by the counts");
    }
}

/// ENG-383: what `session/status` reads of the session never waits for a
/// build: asked while a build is held at its read, it answers with the
/// published build's report.
///
/// DISCRIMINATION: `last_refresh` reading the builder's own report under the
/// builder lock waits for the build: "status answers during a build" fails.
#[test]
fn status_does_not_wait_for_a_build() {
    let dir = copy_fixture("tests/fixtures/lsp-diff-deps");
    let ws = dir.path();
    let (held_tx, held_rx) = std::sync::mpsc::channel::<()>();
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let (held_tx, go_rx) = (std::sync::Mutex::new(held_tx), std::sync::Mutex::new(go_rx));
    let armed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let on = Arc::clone(&armed);
    let s = Arc::new(
        ResidentSession::new(ws.to_path_buf(), false, "test".into()).with_hook(Box::new(
            move |point, _| {
                if point == BuildPoint::BeforeRead && on.swap(false, Ordering::SeqCst) {
                    held_tx.lock().unwrap().send(()).unwrap();
                    // Ends with the test too: a failed assertion drops `go_tx`.
                    let _ = go_rx.lock().unwrap().recv();
                }
            },
        )),
    );
    s.pin(Freshness::Fresh, &never).unwrap();
    let first = s.last_refresh().expect("the first build's report");
    edit(ws, "Compute(5)", "Compute(9)");
    armed.store(true, Ordering::SeqCst);
    let building = Arc::clone(&s);
    let build =
        std::thread::spawn(move || building.pin(Freshness::Fresh, &never).map(|_| ()).is_ok());
    held_rx
        .recv_timeout(std::time::Duration::from_secs(60))
        .expect("the build is held");
    let (tx, rx) = std::sync::mpsc::channel();
    let asked = Arc::clone(&s);
    std::thread::spawn(move || {
        let _ = (asked.memory_status(), asked.descriptor(), asked.stats());
        let _ = tx.send(asked.last_refresh());
    });
    let during = rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("status answers during a build");
    assert_eq!(during, Some(first), "the published build's report");
    go_tx.send(()).unwrap();
    assert!(build.join().unwrap());
    let after = s.last_refresh().expect("the second build's report");
    assert_eq!(after.changed.len(), 1, "the report follows the build");
}

/// ENG-384: a refresh says `built` of its own answer. Forced: it finds the
/// published revision fresh, and another request publishes the next one before
/// it answers with the first.
///
/// DISCRIMINATION: `built` from the session's build count fails "not a build".
#[test]
fn a_refresh_does_not_claim_another_requests_build() {
    let dir = copy_fixture("tests/fixtures/lsp-diff-deps");
    let ws = dir.path().to_path_buf();
    let armed = Arc::new(AtomicBool::new(false));
    let session: Arc<std::sync::OnceLock<std::sync::Weak<ResidentSession>>> = Arc::default();
    let (me, on, root) = (Arc::clone(&session), Arc::clone(&armed), ws.clone());
    let s = Arc::new(
        ResidentSession::new(ws.clone(), false, "test".into()).with_hook(Box::new(
            move |point, _| {
                if point == BuildPoint::AfterCheck && on.swap(false, Ordering::SeqCst) {
                    let s = me.get().and_then(std::sync::Weak::upgrade).unwrap();
                    edit(&root, "Compute(5)", "Compute(9)");
                    let other = s.pin(Freshness::Fresh, &never).unwrap();
                    assert_eq!(revision(&other).id.generation, 2, "precondition: built");
                }
            },
        )),
    );
    let _ = session.set(Arc::downgrade(&s));
    s.pin(Freshness::Fresh, &never).unwrap();
    armed.store(true, Ordering::SeqCst);
    let (p, built) = s.pin_refresh(&never).unwrap();
    assert_eq!(
        revision(&p).id.generation,
        1,
        "precondition: its own answer"
    );
    assert!(!built, "not a build");
}

/// ENG-380: a sited ask under `latest-built` that is answered from a revision
/// published after its pin reports that revision as current. Forced: the ask
/// pins the stale revision, then another request publishes the next one with
/// its graph before the ask takes the builder.
///
/// DISCRIMINATION: `..pinned` in `pin_sited` (the old pin's fields) fails
/// "the answer's revision is current".
#[test]
fn a_sited_ask_answered_from_a_newer_revision_is_not_stale() {
    let dir = copy_fixture("tests/fixtures/lsp-diff-deps");
    let ws = dir.path();
    let armed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let session: Arc<std::sync::OnceLock<std::sync::Weak<ResidentSession>>> = Arc::default();
    let (me, on) = (Arc::clone(&session), Arc::clone(&armed));
    let s = Arc::new(
        ResidentSession::new(ws.to_path_buf(), false, "test".into()).with_hook(Box::new(
            move |point, _| {
                if point == BuildPoint::BeforeSitedLock && on.swap(false, Ordering::SeqCst) {
                    let s = me.get().and_then(std::sync::Weak::upgrade).unwrap();
                    let other = s.pin_sited(Freshness::Fresh, &never).unwrap();
                    assert!(revision(&other).sited().is_some());
                }
            },
        )),
    );
    let _ = session.set(Arc::downgrade(&s));
    s.pin(Freshness::Fresh, &never).unwrap();
    edit(ws, "Compute(5)", "Compute(9)");
    armed.store(true, Ordering::SeqCst);
    let p = s.pin_sited(Freshness::LatestBuilt, &never).unwrap();
    assert!(!armed.load(Ordering::SeqCst), "precondition: raced");
    assert!(
        revision(&p).id.generation > 1,
        "precondition: a newer revision answers"
    );
    assert_eq!(
        (p.stale, p.changed_paths),
        (false, Vec::new()),
        "the answer's revision is current"
    );
    // The pin's own wait is part of the answer's (stated, not waited for).
    let waited = Pinned {
        waited_for_build_ms: 1_000_000,
        ..s.pin(Freshness::Fresh, &never).unwrap()
    };
    let built = waited.built.clone();
    let answer = waited.answered_by(built, Instant::now());
    assert!(answer.waited_for_build_ms >= 1_000_000, "the whole wait");
}

/// The sited graph of a cold cross-app build over the disk now.
fn sited_cold(ws: &Path) -> String {
    let inputs = WorkspaceInputs::read(ws, &REVISION_READ);
    let p = crate::program::resolved::ResolvedProgram::build(
        &inputs,
        crate::program::resolved::ProgramScope::CrossApp,
    )
    .expect("the fixture builds");
    crate::program::impact_graph::sited_from_program(&p, &|| false)
        .expect("not cancelled")
        .text()
}

/// M0-T3 (agent-tasks design §1.3), in the given memory mode: a revision
/// builds no sited graph until a question reads it; that question adds it
/// to the published revision (the same revision, no second read); from then
/// on every revision builds it, and after a body edit that adds a call the
/// new revision's graph has the new site and equals a cold build's.
///
/// DISCRIMINATION (2026-11-05): seeding the new revision with the previous
/// revision's graph (`rev.with_sited(prev's Arc)` in `build_locked`) fails
/// "the new call's site" in both modes.
fn sited_graph_follows_a_body_edit(low_mem: bool) {
    let dir = copy_fixture("tests/fixtures/lsp-diff-deps");
    let ws = dir.path();
    let s = Arc::new(
        ResidentSession::new(ws.to_path_buf(), false, "test".into()).with_low_mem(low_mem),
    );
    let first = s.pin(Freshness::Fresh, &never).unwrap();
    assert!(revision(&first).sited().is_none(), "built only when asked");
    let p = s.pin_sited(Freshness::Fresh, &never).unwrap();
    assert_eq!(p.rebuilt_for, Some("sited"));
    assert_eq!(revision(&p).id.generation, 1, "added to the revision");
    assert_eq!(s.stats().builds, 1, "no second build");
    let g = revision(&p).sited().expect("the addition made it");
    assert_eq!(g.text(), sited_cold(ws));
    let ends = |g: &crate::program::impact_graph::SitedGraph| {
        (
            g.routines_named("callsymbolonlydep")[0],
            g.routines_named("callembeddedsourcedep")[0],
        )
    };
    let (c, e) = ends(&g);
    assert!(
        g.sites_between(c, e).is_empty(),
        "precondition: no call yet"
    );
    edit(
        ws,
        "        \"Widget Mgt\".Compute(5);",
        "        \"Widget Mgt\".Compute(5);\n        CallEmbeddedSourceDep();",
    );
    let p2 = s.pin_sited(Freshness::Fresh, &never).unwrap();
    assert_eq!(p2.rebuilt_for, None, "every revision builds it now");
    assert_eq!(s.stats().last_build_class.as_deref(), Some("B"));
    let g2 = revision(&p2).sited().expect("built with the refresh");
    let (c2, e2) = ends(&g2);
    assert_eq!(g2.sites_between(c2, e2).len(), 1, "the new call's site");
    assert_eq!(g2.text(), sited_cold(ws));
    assert_eq!(s.stats().sited_builds, 2);
    // A sited-graph job answered off the model revision's artifact.
    let r2 = revision(&p2);
    let warm = r2
        .answer(&SitedTextJob { inputs: &r2.inputs }, &Control::unreserved())
        .unwrap();
    let cold_inputs = WorkspaceInputs::read(ws, &REVISION_READ);
    let cold = crate::engine::batch::standalone_output(&SitedTextJob {
        inputs: &cold_inputs,
    });
    assert_eq!(warm, cold);
}

#[test]
fn sited_graph_follows_a_body_edit_default_mode() {
    sited_graph_follows_a_body_edit(false);
}

/// The result of `prove <routine> callers-have-pending-writes` on the server `s`.
fn callers_have_pending_writes(s: &Arc<ResidentSession>, routine: &str) -> serde_json::Value {
    let p = s.pin_sited(Freshness::Fresh, &never).unwrap();
    let rev = revision(&p);
    let job = crate::engine::l5::prove::ProveJob {
        detectors: crate::engine::l5::detectors::default_detectors(),
        inputs: &rev.inputs,
        routine_selector: routine,
        question_text: "callers-have-pending-writes",
        alsem_ver: "test",
        deterministic: true,
        single_app: false,
        closed_world: false,
        assume_no_dependents: true,
        human: false,
        detail: false,
        out: None,
        slice: None,
        surface: Default::default(),
    };
    let out = rev.answer(&job, &Control::unreserved()).unwrap();
    let [WriteAction::Stdout(bytes), ..] = &out.actions[..] else {
        panic!("prove writes stdout first: {out:?}");
    };
    let mut doc: serde_json::Value = serde_json::from_slice(bytes).unwrap();
    doc["payload"]["result"].take()
}

/// ENG-1235: which code surely writes is kept for every later question (`SureWrites`), while whether a
/// subscriber leaves for a temporary record is judged per caller (ENG-1155). Callers with a temporary and
/// with a stored record, asked in several orders on one server: each result is the one a new server gives.
/// `AfterHanded` reads what `AfterStored` kept for `Drop`; today both callers find the same there.
/// Break: `false` kept for every search -> `AfterHanded` after `AfterStored` differs.
#[test]
fn what_one_caller_settled_does_not_answer_for_another() {
    const SOURCE: &str = r#"table 50970 "KC Row"
{
    fields { field(1; Id; Integer) { } }
    keys { key(PK; Id) { } }
}
table 50972 "KC Log"
{
    fields { field(1; Id; Integer) { } }
    keys { key(PK; Id) { } }
}
codeunit 50971 "KC Ops"
{
    procedure ForTemporary()
    var
        TempRow: Record "KC Row" temporary;
    begin
        TempRow.Delete();
        AfterTemporary();
    end;

    procedure ForStored()
    var
        Row: Record "KC Row";
    begin
        Drop(Row);
        AfterStored();
    end;

    procedure HandsTemporary()
    var
        TempRow: Record "KC Row" temporary;
    begin
        Drop(TempRow);
        AfterHanded();
    end;

    local procedure Drop(var Row: Record "KC Row")
    begin
        Row.Delete();
    end;

    local procedure AfterTemporary()
    begin
    end;

    local procedure AfterStored()
    begin
    end;

    local procedure AfterHanded()
    begin
    end;

    [EventSubscriber(ObjectType::Table, Database::"KC Row", 'OnAfterDeleteEvent', '', false, false)]
    local procedure RowGone(var Rec: Record "KC Row")
    var
        Log: Record "KC Log";
    begin
        if Rec.IsTemporary() then
            exit;
        Log.Insert();
    end;
}
"#;
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"97979797-0000-4000-8000-000000000098","name":"KC","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("Callers.al"), SOURCE).unwrap();
    let server = || Arc::new(ResidentSession::new(ws.to_path_buf(), false, "test".into()));
    let asked = [
        "KC Ops.AfterTemporary",
        "KC Ops.AfterStored",
        "KC Ops.AfterHanded",
    ];
    let fresh = asked.map(|routine| callers_have_pending_writes(&server(), routine));
    // The third one's `yes` is wrong, with or without the store: all callers of `Drop` are taken together
    // (ENG-1244). So only its sameness is asked.
    let answers = (fresh.each_ref()).map(|r| r["answer"].as_str().expect("an answer"));
    assert_eq!(answers[..2], ["no", "yes"]);
    for order in [[0, 1, 2], [2, 1, 0], [1, 0, 2], [1, 2, 0]] {
        let s = server();
        for i in order {
            let result = callers_have_pending_writes(&s, asked[i]);
            assert_eq!(result, fresh[i], "{} in the order {order:?}", asked[i]);
        }
    }
}

/// ENG-1026: what callers hand a routine is kept per revision (`HandedRecords::kept`). An edit of
/// only a caller's body, a temporary argument to a stored one, changes the called routine's answer.
#[test]
fn what_a_caller_hands_over_follows_an_edit_of_the_caller() {
    const SOURCE: &str = r#"table 50970 "HO Row"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 50971 "HO Ops"
{
    procedure Start()
    var
        TempRow: Record "HO Row" temporary;
        Row: Record "HO Row";
    begin
        Put(TempRow);
    end;

    local procedure Put(var R: Record "HO Row" temporary)
    begin
        R.Insert();
        AfterPut();
    end;

    local procedure AfterPut()
    begin
    end;

    procedure StartFill()
    begin
        Fill();
        AfterFill();
    end;

    local procedure Fill()
    var
        TempFilled: Record "HO Row" temporary;
    begin
        TempFilled.Insert(true);
    end;

    local procedure AfterFill()
    begin
    end;

    [EventSubscriber(ObjectType::Table, Database::"HO Row", 'OnAfterInsertEvent', '', false, false)]
    local procedure RowCame(var Rec: Record "HO Row"; RunTrigger: Boolean)
    var
        Log: Record "HO Log";
    begin
        if not RunTrigger then
            exit;
        Log.Insert();
    end;
}
table 50972 "HO Log"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
"#;
    for low_mem in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        std::fs::write(
            ws.join("app.json"),
            r#"{"id":"97979797-0000-4000-8000-000000000097","name":"HO","publisher":"t","version":"1.0.0.0"}"#,
        )
        .unwrap();
        std::fs::write(ws.join("Caller.al"), SOURCE).unwrap();
        let s = Arc::new(
            ResidentSession::new(ws.to_path_buf(), false, "test".into()).with_low_mem(low_mem),
        );
        let answer = |routine: &str| {
            let result = callers_have_pending_writes(&s, routine);
            result["answer"].as_str().expect("an answer").to_string()
        };
        let put = "HO Ops.AfterPut";
        assert_eq!(answer(put), "no", "low_mem={low_mem}: temporary");
        edit(ws, "Put(TempRow)", "Put(Row)");
        assert_eq!(answer(put), "yes", "low_mem={low_mem}: stored");
        assert_eq!(s.stats().last_build_class.as_deref(), Some("B"));
        // ENG-1235: so is which code surely writes (`SureWrites`), and an edit of that code changes it.
        // Break: one map for all revisions -> `yes` after the edit below.
        let fill = "HO Ops.AfterFill";
        assert_eq!(answer(fill), "yes", "low_mem={low_mem}: the log is written");
        let unknown_flag = "TempFilled.Insert(Today() > 0D)";
        edit(ws, "TempFilled.Insert(true)", unknown_flag);
        // The second question reads what the first kept. Break: `true`, or `false`, kept for every search.
        for question in ["first", "second"] {
            assert_eq!(answer(fill), "unknown", "low_mem={low_mem}: {question}");
        }
        edit(ws, unknown_flag, "TempFilled.Insert(true)");
        for question in ["first", "second"] {
            assert_eq!(answer(fill), "yes", "low_mem={low_mem}: again, {question}");
        }
    }
}

#[test]
fn sited_graph_follows_a_body_edit_low_mem() {
    sited_graph_follows_a_body_edit(true);
}

/// M0-T8 (agent-tasks design §1.3): a request cancelled while the graph it
/// asked for is built ends that graph's build and is answered `stopped`; the
/// revision stays without it, and the next question builds it.
///
/// DISCRIMINATION (2026-11-05): ignoring the cancel (`build_sited(&p, &||
/// false)` in `add_sited_locked`) fails "the request stopped".
#[test]
fn a_cancelled_sited_build_publishes_no_graph() {
    let dir = copy_fixture("tests/fixtures/lsp-diff-deps");
    let ws = dir.path();
    let stop_now = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let f = Arc::clone(&stop_now);
    let s = Arc::new(
        ResidentSession::new(ws.to_path_buf(), false, "test".into()).with_hook(Box::new(
            move |point, _| {
                // Cancelled once the graph's program is next.
                if point == BuildPoint::BeforeSited {
                    f.store(true, Ordering::SeqCst);
                }
            },
        )),
    );
    let first = s.pin(Freshness::Fresh, &never).unwrap();
    let stop = || stop_now.load(Ordering::SeqCst).then_some(Stop::Cancelled);
    assert!(
        matches!(
            s.pin_sited(Freshness::Fresh, &stop),
            Err(PinError::Stopped(Stop::Cancelled))
        ),
        "the request stopped"
    );
    match s.published() {
        Some(Built::Revision(now)) => assert!(Arc::ptr_eq(revision(&first), &now), "no rebuild"),
        _ => panic!("a revision stays published"),
    }
    assert!(revision(&first).sited().is_none(), "no graph published");
    assert_eq!(s.stats().sited_builds, 0);
    stop_now.store(false, Ordering::SeqCst);
    let p = s.pin_sited(Freshness::Fresh, &never).unwrap();
    assert_eq!(p.rebuilt_for, Some("sited"));
    assert!(revision(&p).sited().is_some());
}

/// The revision a request asking for the sited graph is answered from keeps
/// every artifact already filled (CDO: the first impact or tests call made
/// the next digest fill 9-13 s again): the graph is added to the published
/// revision, built from a program over that revision's read, never by a
/// rebuild that publishes a new revision with an empty store. The store's
/// fold stays published and is not filled again, no workspace read is
/// made, and the graph equals a cold build's.
///
/// DISCRIMINATION (2026-11-05): `pin_sited` rebuilding as first built (the
/// `add_sited_locked` branch removed) fails "the same revision answers".
#[test]
fn the_sited_graph_is_added_to_the_published_revision_keeping_its_artifacts() {
    let dir = copy_fixture("tests/fixtures/lsp-diff-deps");
    let ws = dir.path();
    let s = Arc::new(ResidentSession::new(ws.to_path_buf(), false, "test".into()));
    let first = s.pin(Freshness::Fresh, &never).unwrap();
    let rev = Arc::clone(revision(&first));
    use crate::engine::resident::revision::ArtifactKey;
    rev.prepare_keys(&[ArtifactKey::Fold], &Control::unreserved())
        .expect("the fold fills");
    let fills = rev.stats().fills;
    assert!(fills > 0, "precondition: the fold was filled");
    let p = s.pin_sited(Freshness::Fresh, &never).unwrap();
    assert!(Arc::ptr_eq(revision(&p), &rev), "the same revision answers");
    assert_eq!(p.rebuilt_for, Some("sited"));
    assert_eq!(s.stats().builds, 1, "no workspace read, no build");
    assert_eq!(s.stats().sited_builds, 1);
    assert!(
        rev.snapshot().get(&ArtifactKey::Fold).is_some(),
        "the fold is kept"
    );
    rev.prepare_keys(&[ArtifactKey::Fold], &Control::unreserved())
        .unwrap();
    assert_eq!(rev.stats().fills, fills, "nothing is filled again");
    assert_eq!(rev.sited().expect("added").text(), sited_cold(ws));
    // The next ask finds it.
    let again = s.pin_sited(Freshness::Fresh, &never).unwrap();
    assert_eq!(again.rebuilt_for, None);
    assert!(Arc::ptr_eq(revision(&again), &rev));
}

/// A job reading the sited graph alone: it prints the graph's text.
struct SitedTextJob<'a> {
    inputs: &'a Arc<WorkspaceInputs>,
}

impl crate::engine::batch::job::Job for SitedTextJob<'_> {
    fn name(&self) -> &'static str {
        "sited-text"
    }
    fn demands(&self) -> Vec<crate::engine::batch::job::ViewDemand> {
        crate::engine::batch::job::ViewDemand::one(self.inputs, false, false, ViewNeeds::SITED)
    }
    fn resolve(
        &self,
        _: crate::engine::batch::job::SideIx,
        _: &crate::engine::batch::job::ResolveCx<'_>,
    ) -> Result<crate::engine::batch::job::PlanPart, crate::engine::batch::job::JobFailure> {
        unreachable!("reads only the sited graph")
    }
    fn compute(
        &self,
        _: crate::engine::batch::job::SideIx,
        _: &mut crate::engine::batch::job::ViewCx<'_>,
    ) -> Result<crate::engine::batch::job::SideDoc, crate::engine::batch::job::JobFailure> {
        unreachable!("reads only the sited graph")
    }
    fn view_failed(
        &self,
        _: crate::engine::batch::job::SideIx,
        _: &ViewFailure,
    ) -> Result<crate::engine::batch::job::SideDoc, crate::engine::batch::job::JobFailure> {
        unreachable!("done off the program")
    }
    fn sited(
        &self,
        _: crate::engine::batch::job::SideIx,
        g: Result<&crate::program::impact_graph::SitedGraph, &str>,
        _: &crate::engine::l5::digest_cli::ReachWorkers,
    ) -> Result<crate::engine::batch::job::SideDoc, crate::engine::batch::job::JobFailure> {
        Ok(crate::engine::batch::job::SideDoc::new(
            g.map(|g| g.text()).map_err(str::to_string),
        ))
    }
    fn serialize(&self, doc: crate::engine::batch::job::Doc) -> JobOutput {
        match doc.one::<Result<String, String>>().expect("one side") {
            Ok(t) => JobOutput::lines(&[t], 0),
            Err(e) => JobOutput::lines(&[e], 1),
        }
    }
}

/// M0-T4 (agent-tasks design §1.3): a graph-only session publishes a graph
/// revision; it answers a sited-graph job exactly as the one-shot driver
/// does (the same text, built from a cold program), refuses a model job with
/// the reason, and follows a body edit.
///
/// DISCRIMINATION (2026-11-05): letting the model job fall through to the
/// one-shot path (`return Ok(crate::engine::batch::standalone_output(job))`
/// in `GraphRevision::answer`) fails "a model job is refused".
#[test]
fn a_graph_only_session_answers_sited_jobs_and_refuses_model_jobs() {
    let dir = copy_fixture("tests/fixtures/lsp-diff-deps");
    let ws = dir.path();
    let s = Arc::new(ResidentSession::graph_only(ws.to_path_buf(), "test".into()));
    let graph = |p: &Pinned| match &p.built {
        Built::Graph(g) => Arc::clone(g),
        _ => panic!("a graph-only session publishes a graph revision"),
    };
    let p = s.pin(Freshness::Fresh, &never).unwrap();
    let g = graph(&p);
    let warm = g.answer(&SitedTextJob { inputs: &g.inputs }).unwrap();
    let cold_inputs = WorkspaceInputs::read(ws, &REVISION_READ);
    let cold = crate::engine::batch::standalone_output(&SitedTextJob {
        inputs: &cold_inputs,
    });
    assert_eq!(warm, cold, "the one-shot driver's answer");
    assert_eq!(warm.exit, 0);
    let model_job = crate::engine::l4::effect_query_cli::QueryJob::effects(
        &g.inputs, ROUTINE, "test", true, false,
    );
    match g.answer(&model_job) {
        Err(crate::engine::resident::store::PrepareError::Engine(m)) => {
            assert!(
                m.contains("graph-only") && m.contains("needs a model"),
                "{m}"
            );
        }
        Err(e) => panic!("a model job is refused, with the reason: {e:?}"),
        Ok(_) => panic!("a model job is refused"),
    }
    edit(
        ws,
        "        \"Widget Mgt\".Compute(5);",
        "        \"Widget Mgt\".Compute(5);\n        CallEmbeddedSourceDep();",
    );
    let p2 = s.pin(Freshness::Fresh, &never).unwrap();
    let g2 = graph(&p2);
    assert_eq!(s.descriptor().map(|d| d.universe), Some("graphOnly".into()));
    assert_eq!(g2.id.generation, 2);
    assert_eq!(s.stats().last_build_class.as_deref(), Some("B"));
    assert_eq!(g2.sited.text(), sited_cold(ws));
}

/// M0-T5 (agent-tasks design §1.3): a site's guards are read from the bytes
/// the revision was built from. A call under `case` and `if` is built; the
/// condition is then edited on disk; the guards still name the revision's
/// condition, outermost first, and the condition of the `if` (not its then
/// branch) holds no guard of its own.
///
/// DISCRIMINATION (2026-11-05): reading the workspace file from disk
/// (`std::fs::read_to_string(&f.abs_path)` in `guards::pinned_texts`) fails
/// "the revision's bytes".
#[test]
fn site_guards_read_the_pinned_bytes() {
    let dir = copy_fixture("tests/fixtures/lsp-diff-deps");
    let ws = dir.path();
    edit(
        ws,
        "        \"Widget Mgt\".Compute(5);",
        "        \"Widget Mgt\".Compute(5);\n        case 1 + 1 of\n            2:\n                if 3 = 3 then\n                    CallEmbeddedSourceDep();\n        end;",
    );
    let s = Arc::new(ResidentSession::graph_only(ws.to_path_buf(), "test".into()));
    let g = match s.pin(Freshness::Fresh, &never).unwrap().built {
        Built::Graph(g) => g,
        _ => panic!("a graph revision"),
    };
    let from = g.sited.routines_named("callsymbolonlydep")[0];
    let to = g.sited.routines_named("callembeddedsourcedep")[0];
    let sites = g.sited.sites_between(from, to);
    assert_eq!(sites.len(), 1, "precondition: the guarded call's site");
    edit(ws, "if 3 = 3 then", "if 4 = 4 then");
    let guards = g.site_guards(sites[0]).expect("guards");
    let shown: Vec<(&str, &str)> = guards.iter().map(|x| (x.kind, x.text.as_str())).collect();
    assert_eq!(
        shown,
        vec![("case", "1 + 1 = 2"), ("if", "3 = 3")],
        "the revision's bytes"
    );
    // A site with no anchor (a rule's edge) says so.
    let unanchored =
        (0..g.sited.site_count() as u32).find(|i| g.sited.sites()[*i as usize].anchor.is_none());
    if let Some(i) = unanchored {
        assert!(g.site_guards(i).is_err());
    }
}

/// M0-T6 (agent-tasks design §1.3): a session whose rows were built with
/// fewer needs (no rules) rebuilds them for a request that needs rules: one
/// rebuild of class `needs`, every workspace row projected again (none
/// reused), and the new model holds the rules; a second such request
/// reuses the revision.
///
/// DISCRIMINATION (2026-11-05): ignoring the recorded needs in the row
/// cache (dropping `&& self.needs == i.needs` from `CachedFile::matches`)
/// fails `rules_built(&p)` (the reused rows have none); ignoring them in the
/// session (`covered` always true) fails "rebuilt once".
#[test]
fn rows_built_with_fewer_needs_are_rebuilt_for_a_request_that_needs_more() {
    let dir = copy_fixture("tests/fixtures/lsp-diff-deps");
    let ws = dir.path();
    let s = Arc::new(
        ResidentSession::new(ws.to_path_buf(), false, "test".into())
            .with_needs(crate::engine::batch::job::ViewNeeds::MODEL),
    );
    let rules_built = |p: &Pinned| {
        revision(p)
            .target()
            .resolved()
            .workspace
            .routines
            .iter()
            .all(|r| r.rules.is_some())
    };
    let first = s.pin(Freshness::Fresh, &never).unwrap();
    assert!(!rules_built(&first), "precondition: built without rules");
    let explain = crate::program::model::workspace::AssemblyNeeds::EXPLAIN;
    let p = s.pin_needs(Freshness::Fresh, explain, &never).unwrap();
    assert_eq!(p.rebuilt_for, Some("needs"), "rebuilt once");
    assert_eq!(s.stats().needs_rebuilds, 1);
    assert_eq!(s.stats().last_build_class.as_deref(), Some("needs"));
    assert!(rules_built(&p));
    let rows = s.last_refresh().and_then(|r| r.rows).expect("row stats");
    assert!(
        rows.workspace_projected > 0 && rows.workspace_reused == 0,
        "projected again: {rows:?}"
    );
    let again = s.pin_needs(Freshness::Fresh, explain, &never).unwrap();
    assert_eq!(again.rebuilt_for, None);
    assert_eq!(revision(&again).id, revision(&p).id);
    assert_eq!(s.stats().needs_rebuilds, 1);
}

/// ENG-167: a revision built without the table-event inventory, asked for a
/// demand that declares it (`events table`, the global-trigger consumers),
/// is rebuilt once with it, whatever the default revision needs hold.
///
/// DISCRIMINATION (2026-11-25): dropping the `table_events` widening from
/// `pin_needs` fails "rebuilt with the inventory" (the rebuild keeps
/// `table_events: None`).
#[test]
fn a_revision_without_table_events_is_rebuilt_for_a_request_that_needs_them() {
    let dir = copy_fixture("tests/fixtures/lsp-diff-deps");
    let ws = dir.path();
    let s = Arc::new(
        ResidentSession::new(ws.to_path_buf(), false, "test".into())
            .with_needs(crate::engine::batch::job::ViewNeeds::MODEL),
    );
    let built = |p: &Pinned| {
        revision(p)
            .target()
            .resolved()
            .events
            .table_events
            .is_some()
    };
    let first = s.pin(Freshness::Fresh, &never).unwrap();
    assert!(!built(&first), "precondition: built without the inventory");
    let needs = crate::engine::batch::job::ViewNeeds::TABLE_EVENTS.assembly();
    let p = s.pin_needs(Freshness::Fresh, needs, &never).unwrap();
    assert_eq!(p.rebuilt_for, Some("needs"), "rebuilt once");
    assert!(built(&p), "rebuilt with the inventory");
    let again = s.pin_needs(Freshness::Fresh, needs, &never).unwrap();
    assert_eq!(again.rebuilt_for, None);
}

/// ENG-163: each object's declared references, one line per object that
/// declares some (its name, anchor and rows), for comparing two models.
fn declared_text(m: &crate::program::model::workspace::Model) -> Vec<String> {
    m.workspace
        .objects
        .iter()
        .filter_map(|o| {
            m.declared_of(o)
                .map(|d| format!("{} {:?} {d:?}", o.name, o.source_anchor))
        })
        .collect()
}

/// ENG-163 (c): a revision built without declared references fills them in
/// place on its first `--field` need: no rebuild, the same revision (no new
/// generation), and the same rows as a session that declared them from the
/// start (a cold declaring build), in both memory modes. A second ask finds
/// them filled.
///
/// DISCRIMINATION P74 (2026-12-01): break: `pin_needs` skips the in-place
/// branch (always rebuilds): fails at "filled in place, no rebuild"
/// (`Some("needs")`); reverted, passes.
#[test]
fn declared_refs_are_filled_in_place_without_a_rebuild() {
    for low_mem in [false, true] {
        for fixture in [
            "tests/fixtures/declared-refs/ws",
            "tests/fixtures/lsp-diff-deps",
        ] {
            let dir = copy_fixture(fixture);
            let ws = dir.path();
            let s = Arc::new(
                ResidentSession::new(ws.to_path_buf(), false, "test".into()).with_low_mem(low_mem),
            );
            let first = s.pin(Freshness::Fresh, &never).unwrap();
            let rev = Arc::clone(revision(&first));
            assert!(
                !rev.target().resolved().declared_filled(),
                "precondition ({fixture}, low_mem {low_mem}): built without them"
            );
            let needs = crate::engine::batch::job::ViewNeeds {
                declared_refs: true,
                ..REVISION_NEEDS
            }
            .assembly();
            let p = s.pin_needs(Freshness::Fresh, needs, &never).unwrap();
            assert_eq!(
                p.rebuilt_for, None,
                "filled in place, no rebuild ({fixture})"
            );
            assert!(
                Arc::ptr_eq(revision(&p), &rev),
                "the same revision ({fixture})"
            );
            assert!(rev.target().resolved().declared_filled());
            assert_eq!(s.stats().declared_fills, 1);
            assert_eq!(s.stats().needs_rebuilds, 0);
            assert_eq!(s.stats().last_declared_fill_error, None);
            // The same rows as a build that declared them from the start.
            let cold = Arc::new(
                ResidentSession::new(ws.to_path_buf(), false, "cold".into())
                    .with_low_mem(low_mem)
                    .with_needs(crate::engine::batch::job::ViewNeeds {
                        declared_refs: true,
                        ..REVISION_NEEDS
                    }),
            );
            let c = cold.pin(Freshness::Fresh, &never).unwrap();
            assert_eq!(
                declared_text(rev.target().resolved()),
                declared_text(revision(&c).target().resolved()),
                "{fixture}, low_mem {low_mem}: in place equals cold"
            );
            let again = s.pin_needs(Freshness::Fresh, needs, &never).unwrap();
            assert_eq!(again.rebuilt_for, None);
            assert_eq!(s.stats().declared_fills, 1, "filled once");
        }
    }
}

/// ENG-163 review r23: a refresh discarded as unstable leaves the workspace
/// session holding newer trees and texts than the published revision's; a
/// `--field` ask must not fill that revision from them. Forced: after R1, an
/// edit that moves no object (a page column's expression, `Rec.Code` →
/// `Rec.Name`, same line) and inputs that move on every attempt (the
/// unstable test's hook), so the refresh ends `Unstable` with R1 still
/// published; the disk is put back at R1's content, then a `latest-built`
/// `--field` ask. Its answer must equal a cold declaring build of R1's
/// content: the fill refuses (other inputs) and the revision is rebuilt.
///
/// DISCRIMINATION P75 (2026-12-01): break: `declared_index` skips its inputs
/// check: fails at "the answer is R1's content" (C1's row names `Name`, the
/// discarded refresh's, against R1's `Code`); reverted, passes.
#[test]
fn a_declared_fill_never_reads_a_discarded_refresh() {
    let dir = copy_fixture("tests/fixtures/declared-refs/ws");
    let ws = dir.path().to_path_buf();
    let page = ws.join("src/DRPages.al");
    let original = std::fs::read_to_string(&page).unwrap();
    let old = "field(C1; Rec.Code) { }";
    assert_eq!(original.matches(old).count(), 1, "precondition: the column");
    let edited = original.replace(old, "field(C1; Rec.Name) { }");
    let moving = Arc::new(AtomicBool::new(false));
    let (mv, pp) = (Arc::clone(&moving), page.clone());
    let hook: BuildHook = Box::new(move |point, i| {
        if point == BuildPoint::AfterRead && mv.load(Ordering::SeqCst) {
            let t = std::fs::read_to_string(&pp).unwrap();
            std::fs::write(&pp, format!("{t}// {i}\n")).unwrap();
        }
    });
    let s = Arc::new(ResidentSession::new(ws.clone(), false, "test".into()).with_hook(hook));
    let first = s.pin(Freshness::Fresh, &never).unwrap();
    std::fs::write(&page, &edited).unwrap();
    moving.store(true, Ordering::SeqCst);
    let err = s.pin(Freshness::Fresh, &never).err().unwrap();
    assert!(
        matches!(err, PinError::Unstable(_)),
        "precondition: {err:?}"
    );
    moving.store(false, Ordering::SeqCst);
    // Back at R1's content first: a `latest-built` pin is then a fresh hit
    // and starts no background build.
    std::fs::write(&page, &original).unwrap();
    let again = s.pin(Freshness::LatestBuilt, &never).unwrap();
    assert!(
        Arc::ptr_eq(revision(&again), revision(&first)) && !again.stale,
        "precondition: R1 still published, and fresh"
    );
    let needs = crate::engine::batch::job::ViewNeeds {
        declared_refs: true,
        ..REVISION_NEEDS
    };
    let p = s
        .pin_needs(Freshness::LatestBuilt, needs.assembly(), &never)
        .unwrap();
    let cold = Arc::new(ResidentSession::new(ws.clone(), false, "cold".into()).with_needs(needs));
    let c = cold.pin(Freshness::Fresh, &never).unwrap();
    assert_eq!(
        declared_text(revision(&p).target().resolved()),
        declared_text(revision(&c).target().resolved()),
        "the answer is R1's content, not the discarded refresh's"
    );
    assert_eq!(s.stats().declared_fills, 0, "the fill refused");
    assert!(
        s.stats()
            .last_declared_fill_error
            .is_some_and(|e| e.contains("other inputs")),
        "{:?}",
        s.stats().last_declared_fill_error
    );
    assert_eq!(p.rebuilt_for, Some("needs"));
}

/// ENG-163 (c), concurrency: the fill holds the session's builder lock, so a
/// refresh that starts during it waits, and two asks fill once. Forced: the
/// hook, inside the lock before the fill, starts a refresh (an edit, then a
/// fresh pin) and a second `--field` ask on other threads and checks neither
/// has finished; once the fill returns both complete, the second ask finds
/// the model filled (one fill), and the refresh's revision (built with the
/// widened needs) holds the declared references from its assembly.
#[test]
fn a_declared_fill_waits_for_nothing_and_nothing_runs_beside_it() {
    let dir = copy_fixture("tests/fixtures/declared-refs/ws");
    let ws = dir.path().to_path_buf();
    let s_cell: Arc<std::sync::OnceLock<Arc<ResidentSession>>> = Arc::default();
    let threads: Arc<Mutex<Vec<std::thread::JoinHandle<Pinned>>>> = Arc::default();
    let done = Arc::new(AtomicUsize::new(0));
    let (sc, th, dn, wsp) = (
        Arc::clone(&s_cell),
        Arc::clone(&threads),
        Arc::clone(&done),
        ws.clone(),
    );
    let needs = crate::engine::batch::job::ViewNeeds {
        declared_refs: true,
        ..REVISION_NEEDS
    }
    .assembly();
    let hook: BuildHook = Box::new(move |point, _| {
        if point != BuildPoint::BeforeDeclaredFill || !th.lock().unwrap().is_empty() {
            return;
        }
        let s = Arc::clone(sc.get().expect("the session"));
        // A refresh: an edit, then a fresh pin.
        let src = std::fs::read_dir(wsp.join("src"))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|x| x == "al"))
            .expect("a source file");
        let text = std::fs::read_to_string(&src).unwrap();
        std::fs::write(&src, format!("{text}\n")).unwrap();
        let (s1, s2, d1, d2) = (Arc::clone(&s), s, Arc::clone(&dn), Arc::clone(&dn));
        let mut t = th.lock().unwrap();
        t.push(std::thread::spawn(move || {
            let p = s1.pin(Freshness::Fresh, &never).unwrap();
            d1.fetch_add(1, Ordering::SeqCst);
            p
        }));
        t.push(std::thread::spawn(move || {
            let p = s2.pin_needs(Freshness::LatestBuilt, needs, &never).unwrap();
            d2.fetch_add(1, Ordering::SeqCst);
            p
        }));
        drop(t);
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert_eq!(
            dn.load(Ordering::SeqCst),
            0,
            "nothing completes while the fill holds the builder lock"
        );
    });
    let s = Arc::new(ResidentSession::new(ws.clone(), false, "test".into()).with_hook(hook));
    s_cell.set(Arc::clone(&s)).ok().unwrap();
    let first = s.pin(Freshness::Fresh, &never).unwrap();
    let p = s.pin_needs(Freshness::LatestBuilt, needs, &never).unwrap();
    assert!(
        Arc::ptr_eq(revision(&p), revision(&first)),
        "filled in place"
    );
    assert!(revision(&first).target().resolved().declared_filled());
    let joined: Vec<Pinned> = threads
        .lock()
        .unwrap()
        .drain(..)
        .map(|t| t.join().unwrap())
        .collect();
    assert_eq!(done.load(Ordering::SeqCst), 2);
    assert_eq!(s.stats().declared_fills, 1, "two asks, one fill");
    for p in &joined {
        assert!(
            revision(p).target().resolved().declared_filled(),
            "every revision either side of the fill holds them"
        );
    }
}

/// M0-6's descriptor (agent-tasks design §1.2): the published state's
/// manifest, with every file entry's stat, round-trips through the
/// descriptor; a cached observation against the rebuilt manifest finds the
/// state current, and one after an edit does not; the descriptor follows
/// the generation.
///
/// DISCRIMINATION (2026-11-05): dropping the stats from
/// `Manifest::descriptor_entries` fails "stats kept".
#[test]
fn the_input_descriptor_round_trips_the_published_manifest() {
    let dir = copy_fixture("tests/fixtures/lsp-diff-deps");
    let ws = dir.path();
    let s = session(ws);
    assert!(s.descriptor().is_none(), "nothing published yet");
    s.pin(Freshness::Fresh, &never).unwrap();
    let d = s.descriptor().expect("published");
    assert_eq!(d.generation, Some(1));
    assert_eq!(Some(d.inputs_stamp.clone()), s.published_stamp());
    assert_eq!(d.universe, "crossApp");
    let m = Manifest::from_descriptor_entries(&d.manifest).expect("round-trips");
    assert_eq!(m.descriptor_entries(), d.manifest, "stats kept");
    assert!(
        d.manifest.iter().any(|e| e.stat_len.is_some()),
        "stats kept"
    );
    let none = BTreeSet::new();
    let cached =
        |prev: &Manifest| Manifest::observe(ws, false, Hashing::Cached { prev, dirty: &none });
    assert_eq!(cached(&m), m, "current");
    edit(ws, "Compute(5)", "Compute(6)");
    assert_ne!(cached(&m), m, "an edit is seen");
    s.pin(Freshness::Fresh, &never).unwrap();
    assert_eq!(s.descriptor().and_then(|d| d.generation), Some(2));
}

/// ENG-758: a session's first revision serves every default-set ask (prove, digest,
/// impact, ...) without a second build: its needs cover what the default detectors read.
#[test]
fn revision_needs_cover_the_default_set() {
    let have = REVISION_NEEDS.assembly();
    let want = ViewNeeds::default_set().assembly();
    assert!(have.covers(want), "{have:?} does not cover {want:?}");
}
