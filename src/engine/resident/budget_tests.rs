//! T-budget's unit half (design §4.5, §11): reservations against a meter
//! the test sets, each precondition stated by assignment.

use super::*;

fn budget(bytes: u64, rss: u64) -> (Budget, Arc<FakeMeter>) {
    let meter = Arc::new(FakeMeter::default());
    meter.rss.store(rss, Ordering::SeqCst);
    let b = Budget::new(bytes, meter.clone(), Estimates::new(false));
    (b, meter)
}

/// `rss + reserved + estimate <= budget`: a held reservation counts against
/// the next one until it drops; a fill's counts as a fill worker while held.
#[test]
fn a_reservation_counts_until_it_drops() {
    let (b, _) = budget(1_000, 100);
    let first = b.reserve(Case::Fill("fold"), 500).expect("fits: 100 + 500");
    assert_eq!(b.status().fill_workers, 1);
    let refused = b
        .reserve(Case::Trees, 500)
        .err()
        .expect("100 + 500 + 500 > 1000");
    assert_eq!((refused.reserved, refused.impossible), (500, false));
    drop(first);
    assert_eq!(b.status().fill_workers, 0);
    b.reserve(Case::Trees, 500)
        .expect("fits once the first is released");
}

/// An estimate that cannot fit above the retained floor is impossible: no
/// eviction could make room. The verdict follows the floor and the budget.
#[test]
fn an_estimate_above_the_floor_is_impossible_until_the_budget_grows() {
    let (b, _) = budget(1_000, 900);
    b.set_retained_floor(800);
    let f = b.reserve(Case::Fill("fold"), 300).err().unwrap();
    assert!(f.impossible, "800 + 300 > 1000");
    assert!(!b.possible(300));
    b.set_retained_floor(600);
    let f = b.reserve(Case::Fill("fold"), 300).err().unwrap();
    assert!(
        !f.impossible,
        "600 + 300 fits once 900 resident is reclaimed"
    );
    b.set_budget(2_000);
    b.reserve(Case::Fill("fold"), 300)
        .expect("a larger budget lifts it");
    assert_eq!(b.status().impossible, 1);
}

/// The pre-model estimate grows with the inputs, never below its floor; a
/// size-reducing edit lowers it.
#[test]
fn the_pre_model_estimate_follows_the_input_sizes() {
    let e = Estimates::new(false);
    let small = InputSizes {
        al_bytes: 1_000,
        package_bytes: 0,
    };
    assert_eq!(e.pre_model(small), ESTIMATE_FLOOR_CROSS_APP);
    let large = InputSizes {
        al_bytes: 10_000_000,
        package_bytes: 40_000_000,
    };
    let big = e.pre_model(large);
    assert_eq!(
        big,
        10_000_000 * PER_AL_BYTE + 40_000_000 * PER_PACKAGE_BYTE
    );
    let edited = InputSizes {
        al_bytes: 9_000_000,
        ..large
    };
    assert!(e.pre_model(edited) < big);
    // Single-app reads no packages.
    assert_eq!(
        Estimates::new(true).pre_model(large),
        (10_000_000 * PER_AL_BYTE).max(ESTIMATE_FLOOR_SINGLE_APP)
    );
}

/// After the first build the table scales by routine count; an observed
/// peak replaces it, the largest of the last three.
#[test]
fn observed_peaks_replace_the_table() {
    let mut e = Estimates::new(false);
    e.routines = Some(TABLE_ROUTINES / 2);
    let none = InputSizes::default();
    assert_eq!(
        e.of(Case::Fill("fold"), none),
        900 * MIB * (TABLE_ROUTINES / 2) / TABLE_ROUTINES
    );
    for peak in [10, 40, 20, 30] {
        e.observe(Case::Fill("fold"), peak);
    }
    assert_eq!(
        e.of(Case::Fill("fold"), none),
        40,
        "40 is among the last three"
    );
    e.observe(Case::Fill("fold"), 5);
    assert_eq!(
        e.of(Case::Fill("fold"), none),
        30,
        "10 and 40 have aged out"
    );
}

/// A finished reservation records its peak over the RSS it started at, and
/// an RSS left above the budget counts an overrun.
#[test]
fn finishing_observes_the_peak_and_counts_an_overrun() {
    let (b, meter) = budget(1_000, 400);
    let r = b.reserve(Case::Trees, 100).unwrap();
    meter.peak.store(1_200, Ordering::SeqCst);
    meter.rss.store(1_100, Ordering::SeqCst);
    assert_eq!(r.finish(), 700, "left resident: 1100 - 400");
    assert_eq!(b.estimate(Case::Trees, InputSizes::default()), 800);
    assert_eq!(b.status().overruns, 1);
}

/// Estimates by size class: a large request's observed peak (the trees of an
/// impact with hundreds of roots) is that class's estimate, never a small
/// request's (which then refused every later one-routine ask); a small class
/// keeps its own observations, or the table when it has none; an unobserved
/// larger class reads the larger of the table and the smaller classes' peaks.
/// A finished sized reservation observes in its class.
///
/// DISCRIMINATION (2026-11-05): `of_sized` reading every class's peaks (the
/// class dropped from the lookup, as before) fails "one root still reads the
/// table" (the large peak against 900 MiB); restored, passes.
#[test]
fn a_large_requests_peak_is_not_a_small_requests_estimate() {
    let (b, meter) = budget(8 * GIB, 5 * GIB);
    let none = InputSizes::default();
    assert_eq!(size_class(0), 0);
    assert_eq!(size_class(1), 0);
    assert_eq!(size_class(4), 1);
    assert_eq!(size_class(5), 2);
    assert_eq!(size_class(700), 5);
    let table = b.estimate(Case::Trees, none);
    assert_eq!(table, 900 * MIB, "precondition: the table, no routines yet");
    // A 700-root request's trees peak at 4000 MiB over their start.
    let r = b.reserve_sized(Case::Trees, 700, table).unwrap();
    meter.peak.store(5 * GIB + 4000 * MIB, Ordering::SeqCst);
    r.finish();
    assert_eq!(b.estimate_sized(Case::Trees, none, 700), 4000 * MIB);
    assert_eq!(b.estimate_sized(Case::Trees, none, 400), 4000 * MIB);
    assert_eq!(
        b.estimate_sized(Case::Trees, none, 1),
        900 * MIB,
        "one root still reads the table"
    );
    assert_eq!(b.estimate(Case::Trees, none), 900 * MIB);
    // A one-root request observes in its own class.
    meter.peak.store(0, Ordering::SeqCst);
    let r = b.reserve_sized(Case::Trees, 1, table).unwrap();
    meter.peak.store(5 * GIB + 300 * MIB, Ordering::SeqCst);
    r.finish();
    assert_eq!(b.estimate_sized(Case::Trees, none, 1), 300 * MIB);
    assert_eq!(b.estimate_sized(Case::Trees, none, 700), 4000 * MIB);
    // An unobserved middle class: the table or a smaller class's peak.
    assert_eq!(b.estimate_sized(Case::Trees, none, 10), 900 * MIB);
    let mut e = Estimates::new(false);
    e.observe_sized(Case::Trees, 3, 1_000 * MIB);
    assert_eq!(e.of_sized(Case::Trees, none, 10), 1_000 * MIB);
    assert_eq!(e.of_sized(Case::Trees, none, 1), 900 * MIB);
}

/// The Windows meter's peak window (only a lifetime peak, never reset): a
/// window whose lifetime peak rose reports it exactly; one where it did not
/// reports 0, and a finished reservation then records no observation, so the
/// case keeps its table estimate instead of a made-up peak.
///
/// DISCRIMINATION (2026-11-02): `lifetime >= at_reset` in `window_peak`
/// reports an unrisen window's old peak: "did not rise: unknown" fails
/// (1500, not 0).
#[test]
fn an_unknown_window_peak_records_no_observation() {
    assert_eq!(window_peak(2_000, 1_500), 2_000, "rose: exact");
    assert_eq!(window_peak(1_500, 1_500), 0, "did not rise: unknown");
    assert_eq!(window_peak(1_000, 1_500), 0);
    let (b, meter) = budget(1_000_000_000_000, 400);
    let table = b.estimate(Case::Trees, InputSizes::default());
    let r = b.reserve(Case::Trees, 100).unwrap();
    meter
        .peak
        .store(window_peak(1_500, 1_500), Ordering::SeqCst);
    meter.rss.store(600, Ordering::SeqCst);
    assert_eq!(r.finish(), 200, "left resident: 600 - 400");
    assert_eq!(
        b.estimate(Case::Trees, InputSizes::default()),
        table,
        "an unknown peak changes no estimate"
    );
}

/// Closed admission holds a new holder until the closer reopens it; a
/// stopped request leaves; with no releaser in flight nothing waits.
#[test]
fn closed_admission_holds_new_holders_and_never_waits_without_a_releaser() {
    let (b, _) = budget(1_000, 0);
    let closed = b.close();
    assert!(b.admit(&|| true).is_none(), "a stopped request leaves");
    let start = std::time::Instant::now();
    b.wait_for_releasers(0, &|| false);
    assert!(start.elapsed() < std::time::Duration::from_millis(500));
    std::thread::scope(|s| {
        let waiter = s.spawn(|| b.admit(&|| false).is_some());
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(b.status().holders, 0, "held at the gate");
        drop(closed);
        assert!(waiter.join().unwrap());
    });
    assert_eq!(b.status().holders, 0, "its guard dropped");
}

/// ENG-375: `n` admitted threads, met at a barrier after admission, each
/// running `body`; the results, or a panic when any is not back by
/// `deadline` (a hang fails the test instead of hanging it).
fn admitted_threads<T: Send + 'static>(
    b: &Arc<Budget>,
    n: usize,
    deadline: std::time::Duration,
    body: impl Fn(&Budget) -> T + Send + Sync + 'static,
) -> Vec<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    let all = Arc::new(std::sync::Barrier::new(n));
    let body = Arc::new(body);
    for _ in 0..n {
        let (b, all, body, tx) = (
            Arc::clone(b),
            Arc::clone(&all),
            Arc::clone(&body),
            tx.clone(),
        );
        std::thread::spawn(move || {
            let admitted = b.admit(&|| false).expect("admitted");
            all.wait();
            let r = body(&b);
            drop(admitted);
            let _ = tx.send(r);
        });
    }
    (0..n)
        .map(|_| {
            rx.recv_timeout(deadline)
                .expect("every thread returns by the deadline")
        })
        .collect()
}

/// ENG-375: two admitted reclaims at once (a fill's off the builder, a
/// build's under it) each wait for in-flight releasers; each is the other's
/// only one. A holder inside the wait releases nothing, so both go on at
/// once, by the counts, not the cap.
///
/// DISCRIMINATION: counting no reclaim waiter (`blocked` without
/// `reclaim_waiters`) waits for the cap (30 s): the 5 s deadline fails.
#[test]
fn two_reclaims_at_once_do_not_wait_for_each_other() {
    let b = Arc::new(budget(1_000, 0).0);
    b.set_wait_cap(std::time::Duration::from_secs(30));
    admitted_threads(&b, 2, std::time::Duration::from_secs(5), |b| {
        let closed = b.close();
        b.wait_for_releasers(1, &|| false);
        drop(closed);
    });
    let st = b.status();
    assert_eq!(st.wait_cap_expiries, 0, "ended by the counts");
    assert!(!st.admission_closed);
}

/// Until `cond` holds of the status, or panics after 5 s.
fn until_status(b: &Budget, what: &str, cond: impl Fn(&BudgetStatus) -> bool) {
    let start = std::time::Instant::now();
    while !cond(&b.status()) {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "{what}"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// A thread that admits itself, closes admission and waits for releasers as
/// `mine`; it sends once the wait ended.
fn reclaimer(b: &Arc<Budget>, mine: u64) -> std::sync::mpsc::Receiver<()> {
    let (tx, rx) = std::sync::mpsc::channel();
    let a = Arc::clone(b);
    std::thread::spawn(move || {
        let admitted = (mine > 0).then(|| a.admit(&|| false).expect("admitted"));
        let closed = a.close();
        a.wait_for_releasers(mine, &|| false);
        drop(closed);
        drop(admitted);
        let _ = tx.send(());
    });
    rx
}

/// ENG-375: the wait still waits for a releaser that runs: A reclaims while
/// B is admitted and not blocked. Once A is seen inside its wait, it stays
/// there while B runs, and goes on as soon as B leaves, without the cap.
///
/// DISCRIMINATION: a wait that ends at once (`if true || …`) makes A finish
/// before B leaves: "A waits for the running B" fails (or A is never seen
/// waiting).
#[test]
fn a_reclaim_still_waits_for_a_releaser_that_runs() {
    let b = Arc::new(budget(1_000, 0).0);
    b.set_wait_cap(std::time::Duration::from_secs(30));
    let other = b.admit(&|| false).expect("B admitted");
    let done = reclaimer(&b, 1);
    until_status(&b, "A is seen inside its wait", |s| s.reclaim_waiters == 1);
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(done.try_recv().is_err(), "A waits for the running B");
    drop(other);
    done.recv_timeout(std::time::Duration::from_secs(5))
        .expect("A goes on once B leaves");
    let st = b.status();
    assert_eq!((st.wait_cap_expiries, st.reclaim_waiters), (0, 0));
}

/// ENG-375: a detached build's wait (`mine == 0`, not admitted) is no blocked
/// holder: an admitted reclaim beside it still waits for the running B.
///
/// DISCRIMINATION: counting every waiter (`counted = 1` for `mine == 0`)
/// subtracts B: the admitted reclaim goes on while B runs, and "still waits
/// for B" fails.
#[test]
fn a_detached_wait_is_no_blocked_holder() {
    let b = Arc::new(budget(1_000, 0).0);
    b.set_wait_cap(std::time::Duration::from_secs(30));
    let other = b.admit(&|| false).expect("B admitted");
    // The admitted reclaim first: once a closer holds the gate, it could not
    // be admitted. The detached wait joins it inside the wait.
    let admitted = reclaimer(&b, 1);
    until_status(&b, "the admitted reclaim is inside its wait", |s| {
        s.reclaim_waiters == 1
    });
    let detached = reclaimer(&b, 0);
    until_status(&b, "the detached wait has closed the gate too", |s| {
        s.reclaims == 2
    });
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(admitted.try_recv().is_err(), "still waits for B");
    drop(other);
    for (rx, who) in [(admitted, "admitted"), (detached, "detached")] {
        rx.recv_timeout(std::time::Duration::from_secs(5))
            .unwrap_or_else(|e| panic!("the {who} wait ends once B leaves: {e}"));
    }
    assert_eq!(b.status().reclaim_waiters, 0);
}

/// ENG-375 (sol code r4 P2): a wait that unwinds (its `stop` panics)
/// unregisters itself: no phantom waiter hides a releaser from a later wait.
///
/// DISCRIMINATION: decrementing at the end of the function instead of in
/// the guard's drop leaves `reclaim_waiters` at 1.
#[test]
fn an_unwinding_wait_leaves_no_waiter_behind() {
    let (b, _) = budget(1_000, 0);
    // The caller's own admission (`mine`) and one releaser in flight beyond it.
    let _mine = b.admit(&|| false).expect("the caller");
    let _other = b.admit(&|| false).expect("a releaser in flight");
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        b.wait_for_releasers(1, &|| panic!("stop panics"));
    }));
    assert!(unwound.is_err(), "precondition: the wait unwound");
    assert_eq!(b.status().reclaim_waiters, 0);
}

/// ENG-375: a releaser that never leaves and is seen as no blocked holder
/// (a joiner waiting on the waiter's fill claim, which no count names) ends
/// the wait at the cap, which wake-ups do not extend: a stream of
/// reservations notifying the wait all along.
///
/// DISCRIMINATION: no cap (`checked_sub` never `None`) leaves A waiting: the
/// 5 s deadline fails.
#[test]
fn a_reclaim_waits_no_longer_than_the_cap() {
    let b = Arc::new(budget(1_000, 0).0);
    b.set_wait_cap(std::time::Duration::from_millis(200));
    let _stuck = b.admit(&|| false).expect("a holder that never leaves");
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (stream_b, stream_done) = (Arc::clone(&b), Arc::clone(&done));
    std::thread::spawn(move || {
        while !stream_done.load(Ordering::SeqCst) {
            drop(stream_b.reserve(Case::Trees, 1));
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    });
    let (tx, rx) = std::sync::mpsc::channel();
    let a = Arc::clone(&b);
    std::thread::spawn(move || {
        let _admitted = a.admit(&|| false).expect("A admitted");
        let closed = a.close();
        a.wait_for_releasers(1, &|| false);
        drop(closed);
        let _ = tx.send(());
    });
    let r = rx.recv_timeout(std::time::Duration::from_secs(5));
    done.store(true, Ordering::SeqCst);
    r.expect("A goes on at the cap");
    assert_eq!(b.status().wait_cap_expiries, 1);
}

/// ENG-375: admission stays closed while any close guard is held: a short
/// reclaim's guard dropping does not reopen it under another's.
///
/// DISCRIMINATION: one flag for all closers (the first drop reopens) admits
/// the probe: "still closed" fails.
#[test]
fn admission_stays_closed_while_any_closer_holds_it() {
    let (b, _) = budget(1_000, 0);
    let first = b.close();
    let second = b.close();
    drop(first);
    assert!(b.admit(&|| true).is_none(), "still closed");
    assert!(b.status().admission_closed);
    drop(second);
    assert!(b.admit(&|| true).is_some(), "reopened by the last closer");
}

/// ENG-384: a request does not pass a refresh that waits for the gate, also
/// when the gate opens; it goes on once the refresh is in. A refresh that
/// leaves, by its `stop` or by unwinding, holds nobody back.
///
/// DISCRIMINATION: `admit` ignoring `first_waiters` admits the probe at the
/// open gate: "the refresh goes first" fails.
#[test]
fn a_request_does_not_pass_a_waiting_refresh() {
    let (b, _) = budget(1_000, 0);
    {
        // A refresh inside its wait, the gate open: stated, not raced.
        let waiting = b.first_wait();
        assert!(b.admit(&|| true).is_none(), "the refresh goes first");
        assert!(b.admit_first(&|| true).is_some(), "a refresh passes");
        drop(waiting);
    }
    assert!(b.admit(&|| true).is_some(), "the refresh is in");

    let closed = b.close();
    assert!(
        b.admit_first(&|| true).is_none(),
        "a stopped refresh leaves"
    );
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        b.admit_first(&|| panic!("stop panics")).is_some()
    }));
    assert!(unwound.is_err(), "precondition: the wait unwound");
    // The real refresh: seen waiting, then admitted once the gate opens.
    std::thread::scope(|s| {
        let refresh = s.spawn(|| b.admit_first(&|| false).is_some());
        let start = std::time::Instant::now();
        while b.state().first_waiters == 0 {
            assert!(start.elapsed() < std::time::Duration::from_secs(5));
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        drop(closed);
        assert!(refresh.join().unwrap());
    });
    assert!(b.admit(&|| true).is_some(), "nobody is held back");
}

#[test]
fn sizes_parse_with_binary_units() {
    assert_eq!(parse_bytes("4G").unwrap(), 4 * GIB);
    assert_eq!(parse_bytes("1.5GiB").unwrap(), 3 * GIB / 2);
    assert_eq!(parse_bytes("512m").unwrap(), 512 * MIB);
    assert_eq!(parse_bytes("1024").unwrap(), 1024);
    assert!(parse_bytes("lots").is_err());
    assert!(parse_bytes("0").is_err());
}

/// Engine limits B8: the `--memory-budget` help states the defaults
/// `default_budget` applies, each in a size `--memory-budget` itself takes.
#[test]
fn the_help_text_states_the_real_defaults() {
    let text = default_budget_text();
    let sizes: Vec<u64> = text
        .split(", ")
        .map(|part| parse_bytes(part.split(' ').next().unwrap()).unwrap())
        .collect();
    assert_eq!(
        sizes,
        [
            default_budget(false, false),
            default_budget(false, true),
            default_budget(true, false),
        ]
    );
    assert_eq!(
        text,
        "8G cross-app, 6G cross-app with --low-mem, 2G single-app"
    );
    assert_eq!(size_text(3 * GIB / 2), "1536M");
}
