//! Collects what the runs of each program show, asks alsem about exactly that, and compares.

use crate::clean_env;
use crate::faults::{Wrong, card};
use crate::interpret::{Cause, Effect, End, Event, Seen, Step, run, step_choices};
use crate::program::{Kind, Place, Program};
use crate::replays::seen_together;
use crate::rules::{Rule, TABLE, card_only};
use crate::write::{APP_JSON, al, routine, web_service};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

/// The best run that shows an effect: no rule seen on a card only, then the fewest steps, then rules.
pub struct Shown {
    pub steps: Vec<Step>,
    pub flag: bool,
    pub seen: Seen,
    trace: Vec<(Event, bool)>,
}

impl Shown {
    fn rank(&self) -> (bool, usize, usize) {
        let rules = &self.seen.rules;
        (card_only(rules), self.steps.len(), rules.len())
    }
}

#[derive(Default)]
pub struct Tally {
    pub runs: usize,
    pub ends: BTreeMap<String, usize>,
    pub used: BTreeSet<Rule>,
}

pub type Facts = BTreeMap<(Place, Effect), Shown>;

/// All runs of one program within the bound.
pub fn facts(program: &Program, places: &[Place], tally: &mut Tally) -> Facts {
    let flags: &[bool] = if program.has_guard() {
        &[false, true]
    } else {
        &[false]
    };
    let mut facts = Facts::new();
    for &flag in flags {
        for steps in step_choices(program.way) {
            let outcome = run(program, flag, &steps, None);
            tally.runs += 1;
            let end = match outcome.end {
                End::Missing(what) => format!("cut short, not measured: {}", what.says()),
                other => format!("{other:?}"),
            };
            *tally.ends.entry(end).or_default() += 1;
            tally.used.extend(outcome.used);
            for (key, seen) in outcome.effects {
                if !places.contains(&key.0) {
                    continue;
                }
                let new = Shown {
                    steps: steps.clone(),
                    flag,
                    trace: outcome.trace[..seen.at].to_vec(),
                    seen,
                };
                if facts.get(&key).is_none_or(|old| new.rank() < old.rank()) {
                    facts.insert(key, new);
                }
            }
        }
    }
    facts
}

pub fn question(n: usize, effect: Effect) -> String {
    match effect {
        Effect::OpenAtStart => "callers-have-pending-writes".to_string(),
        Effect::Commits => "may-commit".to_string(),
        Effect::WritesT => format!("writes-table:P{n} Row"),
        Effect::WritesW => format!("writes-table:P{n} Mark"),
    }
}

/// How a question is put. `--no-dependents` rules out callers in apps that are not loaded; without it their
/// calls turn many a wrong `no` into an `unknown`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Asked {
    Plain,
    NoDependents,
}

impl Asked {
    pub const ALL: [Asked; 2] = [Asked::Plain, Asked::NoDependents];

    /// alsem takes the option only for a question about callers.
    fn ways(effect: Effect) -> &'static [Asked] {
        match effect {
            Effect::OpenAtStart => &Asked::ALL,
            Effect::Commits | Effect::WritesT | Effect::WritesW => &[Asked::Plain],
        }
    }

    pub fn says(self) -> &'static str {
        match self {
            Asked::Plain => "without --no-dependents",
            Asked::NoDependents => "with --no-dependents",
        }
    }
}

/// A program and its number in its list.
pub type Numbered<'a> = (usize, &'a Program);
pub type Key = (usize, Place, Effect, Asked);

/// Everything to ask about one program.
pub fn keys(n: usize, facts: &Facts) -> Vec<Key> {
    let mut keys = vec![];
    for &(place, effect) in facts.keys() {
        let ways = Asked::ways(effect).iter();
        keys.extend(ways.map(|&asked| (n, place, effect, asked)));
    }
    keys
}

#[test]
fn only_a_question_about_callers_is_asked_in_both_ways() {
    let program = Program::new(&[(Place::Action, Kind::Write)]);
    let facts = facts(&program, &[Place::First], &mut Tally::default());
    let first = |effect, asked| (7, Place::First, effect, asked);
    assert_eq!(
        keys(7, &facts),
        [
            first(Effect::OpenAtStart, Asked::Plain),
            first(Effect::OpenAtStart, Asked::NoDependents),
        ]
    );
    let write = Program::new(&[(Place::First, Kind::Write)]);
    let facts = self::facts(&write, &[Place::First], &mut Tally::default());
    assert_eq!(keys(7, &facts), [first(Effect::WritesW, Asked::Plain)]);
    let argv = |asked| arguments("ws", &first(Effect::OpenAtStart, asked)).to_string();
    assert!(!argv(Asked::Plain).contains("dependents"));
    assert!(argv(Asked::NoDependents).ends_with(r#","--no-dependents"]"#));
}

/// `count` programs, spread evenly over the list.
pub fn spread<'a>(list: &[Numbered<'a>], count: usize) -> Vec<Numbered<'a>> {
    (0..count).map(|i| list[i * list.len() / count]).collect()
}

// --- Running alsem ---

/// One alsem must never take the machine down, so it is ended at the first of these. It has needed 2.6 GB at
/// most. Only its own use counts: other programs that fill the machine must not fail this test.
const MAX_KB: u64 = 4_000_000;
const MAX_TIME: Duration = Duration::from_secs(900);

/// The figure of a `Name:  123 kB` line in a file of /proc. None once the process is gone.
fn kb(file: &str, name: &str) -> Option<u64> {
    let text = fs::read_to_string(file).ok()?;
    let line = text.lines().find_map(|l| l.strip_prefix(name))?;
    let figure = line.trim_start_matches(':').split_whitespace().next()?;
    figure.parse().ok()
}

/// Runs one batch under the limits and prints what it cost. Panics when alsem fails or has to be ended.
fn run_batch(dir: &Path, manifest: &Path, what: &str) {
    // Tests may run side by side, in processes of their own: one alsem at a time, over all of them.
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"));
    fs::create_dir_all(folder).expect("the folder of the lock file");
    let lock = File::create(folder.join("reference-alsem.lock")).expect("the lock file");
    lock.lock().expect("the lock");
    let start = Instant::now();
    let (out, err) = (dir.join("alsem.out"), dir.join("alsem.err"));
    // alsem reserves far more address space than it uses, so ulimit is only the second net. setpriv: when
    // this test is killed, nobody watches alsem any more, so it has to end too.
    let command = "ulimit -v 24000000 && exec setpriv --pdeathsig KILL \"$@\"";
    let mut child = clean_env::command("bash")
        .env("ALSEM_IR_CACHE", "off")
        .args(["-c", command, "bash"])
        .arg(env!("CARGO_BIN_EXE_alsem"))
        .arg("batch")
        .arg(manifest)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(File::create(&out).unwrap())
        .stderr(File::create(&err).unwrap())
        .spawn()
        .expect("alsem starts");
    let status_file = format!("/proc/{}/status", child.id());
    let mut peak = 0;
    let mut too_much = None;
    let status = loop {
        if let Some(status) = child.try_wait().expect("alsem's state") {
            break status;
        }
        peak = peak.max(kb(&status_file, "VmHWM").unwrap_or(0));
        let used = kb(&status_file, "VmRSS").unwrap_or(0);
        if used > MAX_KB {
            too_much = Some(format!("it used {used} kB, over the {MAX_KB} kB allowed"));
        } else if start.elapsed() > MAX_TIME {
            too_much = Some(format!("it ran longer than {MAX_TIME:?}, using {used} kB"));
        }
        if too_much.is_some() {
            let _ = child.kill();
            break child.wait().expect("alsem's end");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    println!(
        "  {what}: {:.1} s, peak {} MB, {status}",
        start.elapsed().as_secs_f64(),
        peak / 1000
    );
    if let Some(why) = too_much {
        panic!("alsem was ended: {why} ({what})");
    }
    if !status.success() {
        let said = fs::read_to_string(&err).unwrap_or_default();
        let said: String = said.chars().take(4000).collect();
        panic!("alsem failed: {status} ({what})\n{said}");
    }
}

// --- Questions and answers ---

fn arguments(ws: &str, &(n, place, effect, asked): &Key) -> Value {
    let (routine, question) = (routine(n, place), question(n, effect));
    match asked {
        Asked::Plain => json!(["prove", ws, routine, question, "--deterministic"]),
        Asked::NoDependents => {
            json!([
                "prove",
                ws,
                routine,
                question,
                "--deterministic",
                "--no-dependents"
            ])
        }
    }
}

/// What an answer may say it assumes, in its scope and in its own list. Anything else would be a condition we
/// don't know.
fn assumptions(effect: Effect, asked: Asked) -> (&'static str, &'static str) {
    let same = |text| (text, text);
    match (effect, asked) {
        (Effect::OpenAtStart, Asked::Plain) => {
            same("none (apps that depend on this app are not loaded; their calls block a no)")
        }
        // The programs are the whole workspace, so for them this holds.
        (Effect::OpenAtStart, Asked::NoDependents) => (
            "assumeNoDependents (no app outside the program calls it)",
            "assume-no-dependents",
        ),
        // The programs have no interface, so this one limits nothing here.
        (Effect::Commits | Effect::WritesT | Effect::WritesW, _) => same(
            "none (default world: an interface call may reach an implementation that is not loaded)",
        ),
    }
}
const DIAGNOSTIC: &str = "DIAG-dependencies";

/// One more condition an answer about a table write may name, as `judge` tells it: nobody but the loaded code
/// subscribes to the table events. The programs are the whole workspace, so for them this holds.
const LOADED_SUBSCRIBERS: [&str; 2] = [
    r#"result.assumptions says "loaded-subscribers""#,
    r#"result.scope.assumptions says "assumes no subscribers beyond those considered in Reference Check alone to the events its cone raises (the table events of its record operations); the analysis follows the loaded ones""#,
];

/// The surprises of one answer: does it assume loaded subscribers, which other conditions does it name, and
/// what else is odd.
fn sort_out(effect: Effect, odd: Vec<String>) -> (bool, Vec<String>, Vec<String>) {
    let writes = matches!(effect, Effect::WritesT | Effect::WritesW);
    let (known, odd): (Vec<_>, Vec<_>) =
        (odd.into_iter()).partition(|o| writes && LOADED_SUBSCRIBERS.contains(&o.as_str()));
    let names = ["result.assumptions says ", "result.scope.assumptions says "];
    let (conditions, odd) =
        (odd.into_iter()).partition(|o| names.iter().any(|name| o.starts_with(name)));
    (!known.is_empty(), conditions, odd)
}

#[test]
fn only_an_answer_about_a_table_write_may_assume_loaded_subscribers() {
    let new = r#"result.assumptions says "new""#;
    let broken = "result.scope.assumptions is no list: null";
    for (effect, accepted) in [
        (Effect::WritesT, true),
        (Effect::WritesW, true),
        (Effect::Commits, false),
        (Effect::OpenAtStart, false),
    ] {
        let mut odd = LOADED_SUBSCRIBERS.map(String::from).to_vec();
        odd.extend([new.to_string(), broken.to_string()]);
        let (loaded, conditions, rest) = sort_out(effect, odd);
        assert_eq!(loaded, accepted, "{effect:?}");
        assert_eq!(conditions.len(), if accepted { 1 } else { 3 }, "{effect:?}");
        assert_eq!(rest, [broken]);
    }
    let (loaded, conditions, rest) = sort_out(Effect::WritesT, vec![new.to_string()]);
    assert_eq!((loaded, conditions.len(), rest.len()), (false, 1, 0));
}

/// What a group of questions brought.
#[derive(Default)]
struct Answers {
    /// Without the ones that aren't judged.
    read: BTreeMap<Key, String>,
    /// Read, but they assume loaded subscribers.
    loaded: BTreeSet<Key>,
    /// How many name a condition nobody has looked at. Each is printed.
    not_judged: usize,
}

impl Answers {
    fn all_judged(self) -> BTreeMap<Key, String> {
        assert_eq!(self.not_judged, 0, "answers not judged, printed above");
        self.read
    }
}

/// Asks all questions about these programs in one workspace. Panics when one stays without an answer.
fn answers(programs: &[Numbered], places: &[Place], keys: &[Key]) -> Answers {
    let dir = tempfile::tempdir().expect("a temporary folder");
    let (ws, out) = (dir.path().join("ws"), dir.path().join("out"));
    fs::create_dir_all(ws.join("src")).unwrap();
    fs::create_dir_all(&out).unwrap();
    fs::write(ws.join("app.json"), APP_JSON).unwrap();
    for (n, program) in programs {
        fs::write(ws.join(format!("src/p{n}.al")), al(*n, program, places)).unwrap();
        if let Some(xml) = web_service(*n, program) {
            fs::write(ws.join(format!("src/p{n}.xml")), xml).unwrap();
        }
    }
    let file = |i: usize| out.join(format!("{i}.json"));
    let ws = ws.to_str().expect("a folder name in UTF-8");
    let job = |(i, key)| json!({ "argv": arguments(ws, key), "stdout": file(i) });
    let jobs: Vec<Value> = keys.iter().enumerate().map(job).collect();
    let manifest = dir.path().join("jobs.json");
    fs::write(&manifest, json!({ "jobs": jobs }).to_string()).unwrap();
    let what = format!(
        "{} programs from #{}, {} questions",
        programs.len(),
        programs[0].0,
        keys.len()
    );
    run_batch(dir.path(), &manifest, &what);
    let mut answers = Answers::default();
    // All surprises of the group before it fails: a run on another machine costs a wait in its queue.
    let mut surprises: BTreeMap<String, Vec<(Key, String)>> = BTreeMap::new();
    for (i, key) in keys.iter().enumerate() {
        let text = fs::read_to_string(file(i)).unwrap_or_else(|e| format!("not read: {e}"));
        let (answer, odd) = judge(&text, &routine(key.0, key.1), assumptions(key.2, key.3));
        let (loaded, conditions, odd) = sort_out(key.2, odd);
        for what in odd {
            surprises
                .entry(what)
                .or_default()
                .push((*key, text.clone()));
        }
        if !conditions.is_empty() {
            let program = programs.iter().find(|(n, _)| *n == key.0).unwrap().1;
            println!("NOT JUDGED {key:?} `{program}`: {answer}, {conditions:?}\n{text}");
            answers.not_judged += 1;
            continue;
        }
        if loaded {
            println!("ASSUMES loaded subscribers {key:?}: {answer}");
            answers.loaded.insert(*key);
        }
        answers.read.insert(*key, answer);
    }
    for (what, at) in &surprises {
        let others: Vec<&Key> = at[1..].iter().map(|(key, _)| key).collect();
        println!("SURPRISE, {} answers: {what}", at.len());
        println!("  first {:?}: {}\n  others: {others:?}", at[0].0, at[0].1);
    }
    let kinds = surprises.len();
    assert!(
        kinds == 0,
        "{kinds} kinds of surprise in {what}, printed above"
    );
    answers
}

/// The answer in alsem's text about this routine, and everything in it that nobody has looked at yet.
/// `assumed`: what it may assume, in its scope and in its own list.
fn judge(text: &str, routine: &str, assumed: (&str, &str)) -> (String, Vec<String>) {
    let json: Value = match serde_json::from_str(text) {
        Ok(json) => json,
        Err(e) => return (String::new(), vec![format!("no JSON: {e}")]),
    };
    let mut odd = vec![];
    let payload = &json["payload"];
    let result = &payload["result"];
    // Without the names, or each routine would be a surprise of its own kind.
    if payload["routine"]["display"] != routine {
        odd.push("payload.routine.display isn't the routine we asked about".to_string());
    }
    let mut only = |name: &str, list: &Value, field: Option<&str>, known: &str| {
        let Some(list) = list.as_array() else {
            odd.push(format!("{name} is no list: {list}"));
            return;
        };
        for item in list {
            let said = field.map_or(item, |field| &item[field]);
            if said != known {
                odd.push(format!("{name} says {said}"));
            }
        }
    };
    only(
        "diagnostics",
        &json["diagnostics"],
        Some("code"),
        DIAGNOSTIC,
    );
    let scope = &result["scope"]["assumptions"];
    only("result.scope.assumptions", scope, None, assumed.0);
    // Not every answer has this one.
    if let Some(list) = result.get("assumptions") {
        only("result.assumptions", list, None, assumed.1);
    }
    let answer = result["answer"].as_str().unwrap_or("nothing");
    if !["yes", "no", "unknown"].contains(&answer) {
        odd.push(format!("result.answer is {}", result["answer"]));
    }
    (answer.to_string(), odd)
}

#[test]
fn an_answer_is_read_and_every_surprise_in_it_is_told() {
    let commits = assumptions(Effect::Commits, Asked::Plain);
    let plain = assumptions(Effect::OpenAtStart, Asked::Plain);
    let option = assumptions(Effect::OpenAtStart, Asked::NoDependents);
    let good = json!({
        "diagnostics": [{ "code": DIAGNOSTIC }],
        "payload": {
            "routine": { "display": "R" },
            "result": { "answer": "no", "scope": { "assumptions": [commits.0] } },
        },
    });
    let read = |json: &Value| judge(&json.to_string(), "R", commits);
    let odd = |json: &Value| read(json).1.len();
    // No result.assumptions: that's how the questions that aren't about callers are answered.
    assert_eq!(read(&good), ("no".to_string(), vec![]));

    let mut listed = good.clone();
    listed["payload"]["result"]["assumptions"] = json!([]);
    assert_eq!(odd(&listed), 0);
    listed["payload"]["result"]["assumptions"] = json!(["new"]);
    assert_eq!(odd(&listed), 1);

    let mut other_scope = good.clone();
    other_scope["payload"]["result"]["scope"]["assumptions"] = json!([plain.0]);
    assert_eq!(odd(&other_scope), 1);

    // The option's texts belong to the option, in both lists, and to nothing else.
    let mut with_option = good.clone();
    with_option["payload"]["result"]["scope"]["assumptions"] = json!([option.0]);
    with_option["payload"]["result"]["assumptions"] = json!([option.1]);
    let surprises = |assumed| judge(&with_option.to_string(), "R", assumed).1.len();
    assert_eq!([option, plain, commits].map(surprises), [0, 2, 2]);

    let mut no_scope = good.clone();
    no_scope["payload"]["result"]["scope"] = json!({});
    assert_eq!(odd(&no_scope), 1);
    let mut no_remarks = good.clone();
    no_remarks["diagnostics"] = Value::Null;
    assert_eq!(odd(&no_remarks), 1);

    let mut remark = good.clone();
    remark["diagnostics"] = json!([{ "code": "new" }]);
    assert_eq!(odd(&remark), 1);

    assert_eq!(judge("", "R", commits).1.len(), 1);
    // The routine, the remarks, the scope and the answer: all four, not only the first.
    assert_eq!(odd(&json!({})), 4);
}

// --- The comparison ---

/// How many programs share a workspace, and so one alsem. With 40 a question took twice as long as with 13.
const GROUP: usize = 10;
/// How many programs are asked once more alone.
const ALONE: usize = 20;

struct Difference<'a> {
    n: usize,
    program: &'a Program,
    shown: &'a Shown,
}

/// The smallest is the best to look at.
type Rank = (bool, usize, usize, usize, usize);

impl Difference<'_> {
    fn rank(&self) -> Rank {
        let (card, steps, rules) = self.shown.rank();
        (card, self.program.statements.len(), steps, rules, self.n)
    }

    fn wrong(&self, asked: Asked, effect: Effect, place: Place) -> Wrong {
        Wrong {
            n: self.n,
            asked,
            effect,
            place,
            cause: self.shown.seen.cause,
            caller: caller(place, self.shown),
        }
    }

    fn told(&self) -> String {
        let (n, program, shown) = (self.n, self.program, self.shown);
        let rules = &shown.seen.rules;
        let named: Vec<String> = (TABLE.iter().filter(|r| rules.contains(&r.rule)))
            .map(|r| format!("{:?} ({:?})", r.rule, r.on))
            .collect();
        let together = match (rules.len(), seen_together(rules)) {
            (0 | 1, _) => "at most one rule".to_string(),
            (_, Some(log)) => format!("measured together in {log}"),
            _ => "a COMBINATION no single log holds".to_string(),
        };
        let told: Vec<String> = (shown.trace.iter())
            .filter(|(e, _)| !matches!(e, Event::Leave(_)))
            .map(|(e, open)| format!("[{}] {e:?}", if *open { 'W' } else { '-' }))
            .collect();
        format!(
            "   smallest: #{n} `{program}`; steps {:?}, flag {}\n   rules: {}; {together}\n   run: {}",
            shown.steps,
            shown.flag,
            named.join(", "),
            told.join(" > ")
        )
    }
}

/// First and Second only pass on what their caller does wrong, so a fault there is the caller's. None for
/// any other place. `shown` is an OpenAtStart, so its trace ends as the place starts.
pub fn caller(place: Place, shown: &Shown) -> Option<Place> {
    let passes_on = |p: &Place| matches!(p, Place::First | Place::Second);
    if !passes_on(&place) {
        return None;
    }
    let mut active = vec![];
    for (event, _) in &shown.trace {
        match event {
            Event::Enter(p, _) => active.push(*p),
            Event::Leave(_) => {
                active.pop();
            }
            _ => {}
        }
    }
    active.into_iter().rev().find(|p| !passes_on(p))
}

/// Asks about everything the runs show, prints where alsem says a firm no and returns those.
pub fn compare(name: &str, programs: &[Numbered], places: &[Place]) -> Vec<Wrong> {
    let start = Instant::now();
    let mut tally = Tally::default();
    let all: BTreeMap<usize, Facts> = (programs.iter())
        .map(|(n, p)| (*n, facts(p, places, &mut tally)))
        .collect();
    println!(
        "== {name}: {} programs, {} runs in {:.1?}",
        programs.len(),
        tally.runs,
        start.elapsed()
    );
    for (end, count) in &tally.ends {
        println!("  {count:6} {end}");
    }
    let keys_of = |group: &[Numbered]| -> Vec<Key> {
        let each = group.iter().flat_map(|(n, _)| keys(*n, &all[n]));
        each.collect()
    };

    let start = Instant::now();
    let mut answered: BTreeMap<Key, String> = BTreeMap::new();
    for group in programs.chunks(GROUP) {
        let keys = keys_of(group);
        if !keys.is_empty() {
            answered.extend(answers(group, places, &keys).all_judged());
        }
    }
    println!("{} questions in {:.1?}", answered.len(), start.elapsed());

    let mut counts = Counts::new();
    let mut unknown: BTreeMap<(Asked, Effect, Place), usize> = BTreeMap::new();
    let mut groups = Groups::new();
    for &(n, program) in programs {
        for key in keys(n, &all[&n]) {
            let (_, place, effect, asked) = key;
            let (shown, answer) = (&all[&n][&(place, effect)], &answered[&key]);
            count(&mut counts, asked, effect, answer);
            if answer == "unknown" {
                *unknown.entry((asked, effect, place)).or_default() += 1;
            } else if answer == "no" {
                let group = groups.entry((asked, effect, place, shown.seen.cause));
                group.or_default().push(Difference { n, program, shown });
            }
        }
    }
    print_counts(&counts);
    println!("unknown, by question and place: {unknown:?}");
    print_groups(&mut groups);

    // Once more in a workspace of their own: sharing one must not matter.
    if programs.len() > ALONE {
        for one in spread(programs, ALONE) {
            let keys = keys_of(&[one]);
            if keys.is_empty() {
                continue;
            }
            for (key, answer) in answers(&[one], places, &keys).all_judged() {
                assert_eq!(answer, answered[&key], "alone and shared: {key:?}");
            }
        }
        println!("{ALONE} programs alone: the same answers");
    }
    let mut wrong = vec![];
    for ((asked, effect, place, _), group) in &groups {
        wrong.extend(group.iter().map(|d| d.wrong(*asked, *effect, *place)));
    }
    wrong
}

type Groups<'a> = BTreeMap<(Asked, Effect, Place, Cause), Vec<Difference<'a>>>;

/// How often alsem gave which answer, for each way of asking.
type Counts = BTreeMap<Asked, BTreeMap<(Effect, String), usize>>;

fn count(counts: &mut Counts, asked: Asked, effect: Effect, answer: &str) {
    let counts = counts.entry(asked).or_default();
    *counts.entry((effect, answer.to_string())).or_default() += 1;
}

fn print_counts(counts: &Counts) {
    for (asked, counts) in counts {
        let says = asked.says();
        println!("a run shows the effect, alsem answers {says}: {counts:?}");
    }
}

/// A part of the long list has 20 minutes on a machine that others wait for; the last group needs some too.
const PART_TIME: Duration = Duration::from_secs(19 * 60);

/// Each shape with its card, if one is open for it: how many, and the smallest program.
type Shapes = BTreeMap<(Asked, Option<&'static str>, String), (usize, Rank, String)>;

/// Like `compare`, but for many programs: it keeps only a count and the smallest program of each shape. It
/// reports and doesn't judge: a wrong firm no doesn't fail it, only a part that didn't get to its end does.
/// A question about callers is asked in `ways`; asked in both, the two answers must be the same.
pub fn survey(name: &str, programs: &[Numbered], places: &[Place], ways: &[Asked]) {
    let keys = |n, facts: &Facts| {
        let mut keys = keys(n, facts);
        keys.retain(|&(_, _, effect, asked)| {
            effect != Effect::OpenAtStart || ways.contains(&asked)
        });
        keys
    };
    let start = Instant::now();
    let report = |covered: usize,
                  tally: &Tally,
                  counts: &Counts,
                  both: usize,
                  differ: &[String],
                  shapes: &Shapes| {
        match programs[..covered].last() {
            Some(last) => println!(
                "== {name}: covered {covered} programs, #{} to #{}",
                programs[0].0, last.0
            ),
            None => println!("== {name}: covered nothing"),
        }
        println!("{} runs, {:.1?} in all", tally.runs, start.elapsed());
        for (end, count) in &tally.ends {
            println!("  {count:6} {end}");
        }
        print_counts(counts);
        println!(
            "{both} questions asked both ways, {} answered differently",
            differ.len()
        );
        for &way in ways {
            let cards = (shapes.keys()).filter(|(asked, ..)| *asked == way);
            let cards: Vec<_> = cards.map(|(_, card, _)| card).collect();
            let new = cards.iter().filter(|card| card.is_none()).count();
            let (all, says) = (cards.len(), way.says());
            println!("{all} shapes of wrong firm no {says}, {new} of them NEW");
        }
        for ((_, card, shape), (count, _, told)) in shapes {
            let card = card.unwrap_or("NEW, in no row of the known faults");
            println!("\n-- {card}: {shape}: {count} wrong\n{told}");
        }
    };
    let (mut both, mut differ) = (0, vec![]);
    let (mut loaded, mut not_judged) = (0, 0);
    let mut tally = Tally::default();
    let mut counts = Counts::new();
    let mut shapes = Shapes::new();
    let mut covered = 0;
    let mut failed = None;
    for group in programs.chunks(GROUP) {
        if start.elapsed() > PART_TIME {
            break;
        }
        let all: Vec<Facts> = (group.iter())
            .map(|(_, p)| facts(p, places, &mut tally))
            .collect();
        let each = group.iter().zip(&all);
        let asks: Vec<Key> = each.flat_map(|((n, _), facts)| keys(*n, facts)).collect();
        let mut got = Answers::default();
        if !asks.is_empty() {
            // What the groups before it showed must not get lost with this one.
            match catch_unwind(AssertUnwindSafe(|| answers(group, places, &asks))) {
                Ok(all) => got = all,
                Err(why) => {
                    failed = Some(why);
                    break;
                }
            }
        }
        // Up to its first condition a run can be compared with one whose reader stopped there.
        if loaded + not_judged == 0 && got.loaded.len() + got.not_judged > 0 {
            println!("\nBEFORE the first condition:");
            report(covered, &tally, &counts, both, &differ, &shapes);
            println!("\nEND of what was before the first condition");
        }
        loaded += got.loaded.len();
        not_judged += got.not_judged;
        for (&(n, place, effect, asked), plain) in &got.read {
            let other = got.read.get(&(n, place, effect, Asked::NoDependents));
            if let (Asked::Plain, Some(other)) = (asked, other) {
                both += 1;
                if plain != other {
                    differ.push(format!("#{n} {place:?}: {plain}, with the option {other}"));
                }
            }
        }
        for (&(n, program), facts) in group.iter().zip(&all) {
            for key in keys(n, facts) {
                let (_, place, effect, asked) = key;
                let Some(answer) = got.read.get(&key) else {
                    continue; // not judged
                };
                let shown = &facts[&(place, effect)];
                count(&mut counts, asked, effect, answer);
                if answer != "no" {
                    continue;
                }
                let d = Difference { n, program, shown };
                let (wrong, rank) = (d.wrong(asked, effect, place), d.rank());
                if got.loaded.contains(&key) {
                    let card = card(&wrong).unwrap_or("NEW");
                    println!("COUNTED with its condition: #{n} {card}: {}", wrong.shape());
                }
                let shape = shapes.entry((asked, card(&wrong), wrong.shape()));
                let shape = shape.or_insert_with(|| (0, rank, d.told()));
                shape.0 += 1;
                if rank < shape.1 {
                    (shape.1, shape.2) = (rank, d.told());
                }
            }
        }
        covered += group.len();
    }
    report(covered, &tally, &counts, both, &differ, &shapes);
    println!("\n{loaded} answers assume loaded subscribers, {not_judged} are not judged");
    if let Some(why) = failed {
        resume_unwind(why);
    }
    assert_eq!(covered, programs.len(), "{name} ran out of time");
    assert!(differ.is_empty(), "the two ways differ: {differ:#?}");
}

fn print_groups(groups: &mut Groups) {
    for way in Asked::ALL {
        let here = groups.iter().filter(|((asked, ..), _)| *asked == way);
        let sizes: Vec<usize> = here.map(|(_, group)| group.len()).collect();
        let (total, count) = (sizes.iter().sum::<usize>(), sizes.len());
        println!("{total} wrong firm no in {count} groups, {}", way.says());
    }
    for ((asked, effect, place, cause), group) in groups {
        group.sort_by_key(Difference::rank);
        let on_card = |d: &&Difference| card_only(&d.shown.seen.rules);
        println!(
            "\n-- {effect:?} in {place:?}, by {cause:?}, {}: {} wrong, {} of them on a card-only rule",
            asked.says(),
            group.len(),
            group.iter().filter(on_card).count()
        );
        println!("{}", group[0].told());
        let others: Vec<String> = group.iter().map(|d| format!("#{}", d.n)).collect();
        println!("   programs: {}", others.join(" "));
    }
}
