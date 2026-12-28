//! A reference check for `alsem prove`: a small interpreter runs little AL programs by the rules measured on
//! Business Central (`rules.rs`), over every choice of user steps within a bound. What a run shows is a fact
//! about the program; a firm `no` that a run contradicts is wrong.

// The guard on alsem's memory reads /proc.
#![cfg(target_os = "linux")]

mod ask;
#[path = "../common/clean_env.rs"]
mod clean_env;
mod faults;
mod interpret;
mod program;
mod replays;
mod rules;
mod write;

use ask::Asked;
use interpret::{Effect, End, Step};
use program::{Kind, Place, Program};
use rules::{Missing, Rule, TABLE};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

/// The list of programs was fixed before the first question to alsem, and nothing is added to it because a
/// fault is known. If the generator itself is wrong, change these two together with the notes on the list.
const PROGRAMS: usize = 497;
const PROGRAMS_SHA256: &str = "608801564447799e7d568228e31aa1f33bcff9ed182f01f25b78f82576a1d7ea";

/// The second list, under the same rule: programs with code in places that were measured after the first
/// list was fixed.
const LATER: usize = 133;
const LATER_SHA256: &str = "28208ebf07d1da35c81d825af93db536983a8b3b69ca618163e3e3fdeb355a17";

/// The third list: the value field's validation, a paste, a page without OnAfterGetCurrRecord.
const LAST: usize = 284;
const LAST_SHA256: &str = "1cde3de078e836bc15e54328e3ccd740d2be4c02d50a5963263574336a94df9a";

/// The fourth list: a page read or filled by a web service.
const SERVICE: usize = 60;
const SERVICE_SHA256: &str = "8b5bedb55dd7dd550c3b77b2aca058694f0e3f7dc2ac15d58f0218b25852ceb5";

#[test]
fn the_program_list_is_the_fixed_one() {
    let small = program::small_programs();
    // 1 empty; 32 places x 4 statements; 12 changes; 11 saves; 1 close; 12 x (11 + 1) pairs.
    assert_eq!(small.len(), 1 + 32 * 4 + 12 + 11 + 1 + 12 * (11 + 1));
    pinned(&program::gate_programs(), PROGRAMS, PROGRAMS_SHA256);
}

#[test]
fn the_second_program_list_is_the_fixed_one() {
    let list = program::later_programs();
    let first = program::canonical_text(&program::gate_programs());
    let known: BTreeSet<&str> = first.lines().collect();
    let text = program::canonical_text(&list);
    assert!(text.lines().all(|line| !known.contains(line)));
    // 1 save; 8 places x 4 statements; 100 random ones.
    pinned(&list, LATER, LATER_SHA256);
}

#[test]
fn the_third_program_list_is_the_fixed_one() {
    // (3 + 25 + 18) places x 4 statements; 100 random ones.
    pinned(&program::last_programs(), LAST, LAST_SHA256);
}

#[test]
fn the_fourth_program_list_is_the_fixed_one() {
    // (1 + 1 + 6) places x 4 statements; 28 random ones.
    pinned(&program::service_programs(), SERVICE, SERVICE_SHA256);
}

/// The sixth list: a web service inserts a header with its lines. Made for a fault that was known already, so
/// it guards that fault and never counts as something this check has found.
const HEADER: usize = 53;
const HEADER_SHA256: &str = "4d037803ed3cbea275ae45861c1a8c35960e5509e7b3b97f40c9610b520528c4";

#[test]
fn the_sixth_program_list_is_the_fixed_one() {
    // 1 empty; 6 places x 4 statements; 28 random ones.
    pinned(&program::header_programs(), HEADER, HEADER_SHA256);
}

/// The fifth list: all programs with exactly two statements. Far too long for the gate, so it runs by hand.
/// 40,134 on the usual page, 8,125 pastes, 4,275 without OnAfterGetCurrRecord, 575 web services.
const PAIRS: usize = 53_109;
const PAIRS_SHA256: &str = "bc8979e0945ca6269cfc540d11934ed97d852e12307750a95b0c8af350acc6a7";

#[test]
fn the_fifth_program_list_is_the_fixed_one() {
    let list = pinned_pairs();
    assert!(list.iter().all(|p| p.statements.len() == 2));
}

/// The seventh list: for each shape of a wrong firm `no` that the fifth list showed, its smallest program there
/// (142 programs for 278 shapes). Chosen after the answers, so it guards them and never counts as something this
/// check has found: an answer that has become `unknown` must not go back to `no`.
#[rustfmt::skip]
const SMALLEST: [usize; 142] = [
    0, 15, 20, 21, 27, 38, 45, 50, 51, 57, 68, 75, 80, 81, 86, 87, 92, 98, 105, 110, 130, 149, 157, 165, 170, 213,
    218, 219, 230, 231, 236, 237, 243, 266, 318, 348, 378, 510, 646, 652, 730, 1415, 1445, 1475, 1481, 1487, 1505,
    1525, 1565, 1613, 1631, 1661, 2031, 2037, 2115, 4136, 4142, 4148, 5726, 5732, 7138, 7280, 8656, 10138, 11726,
    11732, 11738, 11850, 12320, 12555, 13136, 13142, 13254, 13712, 13941, 14376, 14510, 14622, 15068, 15291, 15714,
    15954, 16388, 17016, 17250, 17672, 18416, 18422, 18428, 18500, 19646, 19652, 19724, 20630, 20636, 20714, 20840,
    20912, 21794, 21872, 22361, 22367, 22994, 24320, 24369, 24719, 25178, 25184, 25196, 25202, 25208, 25361, 32162,
    32408, 32531, 33698, 34050, 34797, 34880, 34886, 34892, 37695, 37701, 37750, 37884, 38097, 38146, 38268, 38403,
    38409, 38415, 38562, 38733, 38739, 38745, 48259, 52649, 52654, 52659, 52719, 53054, 53059,
];

/// The fifth list's hash holds them, so the numbers alone fix this one.
fn smallest_programs() -> Vec<Program> {
    let list = pinned_pairs();
    SMALLEST.iter().map(|&n| list[n].clone()).collect()
}

/// The list, checked against its hash, and without printing 53,109 lines.
fn pinned_pairs() -> Vec<Program> {
    let list = program::all_pairs();
    let hash = hash(&list);
    println!("{} programs, sha256 {hash}", list.len());
    assert_eq!((list.len(), hash.as_str()), (PAIRS, PAIRS_SHA256));
    list
}

fn pinned(list: &[Program], count: usize, sha256: &str) {
    let hash = hash(list);
    let text = program::canonical_text(list);
    println!("{} programs, sha256 {hash}\n{text}", list.len());
    assert_eq!((list.len(), hash.as_str()), (count, sha256));
}

/// The sha256 of the list's text, in which no program may stand twice.
fn hash(list: &[Program]) -> String {
    let text = program::canonical_text(list);
    let lines: BTreeSet<&str> = text.lines().collect();
    assert_eq!(
        lines.len(),
        list.len(),
        "a program stands in the list twice"
    );
    sha256(&text)
}

fn sha256(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn every_rule_has_one_row_with_its_log() {
    let rules: BTreeSet<Rule> = TABLE.iter().map(|r| r.rule).collect();
    assert_eq!(rules.len(), TABLE.len(), "a rule has two rows");
    for r in TABLE {
        let texts = [r.says, r.probe, r.file, r.case];
        assert!(
            texts.iter().all(|t| !t.is_empty()),
            "{:?} lacks its source",
            r.rule
        );
        println!(
            "{:?} (measured on: {:?}): {} [{} {} {}]",
            r.rule, r.on, r.says, r.probe, r.file, r.case
        );
    }
}

#[test]
fn the_interpreter_prints_what_bc_logged() {
    let failures = replays::failures(None);
    for (name, what) in &failures {
        println!("{name}: {what}");
    }
    assert!(
        failures.is_empty(),
        "{} of {} replays differ from BC's log",
        failures.len(),
        replays::count()
    );
}

/// A rule that can be turned into its opposite without a replay noticing would be only a claim.
#[test]
fn every_rule_is_held_by_a_replay() {
    let mut free = vec![];
    for r in TABLE {
        let names: Vec<&str> = replays::failures(Some(r.rule))
            .into_iter()
            .map(|f| f.0)
            .collect();
        println!("{:?} is held by {names:?}", r.rule);
        if names.is_empty() {
            free.push(r.rule);
        }
    }
    assert!(free.is_empty(), "no replay holds {free:?}");
}

#[test]
fn a_run_cut_short_keeps_what_it_saw_and_nothing_later() {
    let program = Program::new(&[
        (Place::RowRead, Kind::Write),
        (Place::KeyValidate, Kind::Commit),
    ]);
    let outcome = interpret::run(&program, false, &[Step::TypeKey], None);
    assert_eq!(outcome.end, End::Missing(Missing::EditAfterRowRead));
    let seen = |place, effect| outcome.effects.contains_key(&(place, effect));
    assert!(seen(Place::RowRead, Effect::OpenAtStart));
    assert!(!seen(Place::KeyValidate, Effect::Commits));

    // The same when a procedure writes for the row read; and a save after a commit, measured only before one.
    let end = |statements: &[_]| {
        let program = Program::new(statements);
        interpret::run(&program, false, &[Step::TypeKey], None).end
    };
    let by_call = [(Place::First, Kind::Write), (Place::RowRead, Kind::Call)];
    assert_eq!(end(&by_call), End::Missing(Missing::EditAfterRowRead));
    let place = Place::KeyValidate;
    let closed = [(place, Kind::Commit), (place, Kind::Save)];
    assert_eq!(end(&closed), End::Missing(Missing::SaveInThisPlace));
    let after = Place::RenameAfter;
    let open_again = [(after, Kind::Commit), (after, Kind::Write), closed[1]];
    assert_eq!(end(&open_again), End::Missing(Missing::SaveInThisPlace));
    assert_eq!(end(&closed[1..]), End::Error);
}

/// A list that the gate asks about: its number, its programs, and the places its questions are about.
type GateList = (usize, Vec<Program>, Vec<Place>);

fn gate_lists() -> [GateList; 6] {
    [
        (1, program::gate_programs(), places(1)),
        (2, program::later_programs(), places(2)),
        (3, program::last_programs(), places(3)),
        (4, program::service_programs(), places(3)),
        (6, program::header_programs(), places(3)),
        (7, smallest_programs(), places(3)),
    ]
}

/// The number of questions about each list, and the sha256 of all of them: a run that is no longer made would
/// take its questions with it, and no wrong answer would be left to miss them.
#[rustfmt::skip]
const QUESTIONS: [(usize, usize, &str); 6] = [
    (1, 10_686, "3b145091c52875d4629e3e4c33cc6ca897f858797d82d1b524170bfaaeb15a00"),
    (2, 3_267, "1ccf48fd5e9415289001e17ed2d810066a949eb9639c034464d573e01d928415"),
    (3, 4_265, "2d392797ec42885bf19884762b7f6b0f3847282443736ddaf7670e141d5fcff7"),
    (4, 350, "2127b957258b90cce595f2eba009f25aa4dc5b9fa7370071d47f4a2354f39e77"),
    (6, 528, "e025de8f4fbd58a883d79837278b8ce91cda3f8ea427b5884d479e5106144879"),
    (7, 4_678, "d65e5cb313276c60001b4b4ff05eb3581864e2024c48874feea932e8664a8863"),
];

/// Runs all lists without asking alsem anything.
#[test]
fn all_lists_run() {
    let mut tally = ask::Tally::default();
    let mut asked = vec![];
    for (number, list, places) in gate_lists() {
        let mut lines = vec![];
        for (n, program) in numbered(&list) {
            let facts = ask::facts(program, &places, &mut tally);
            lines.extend(ask::keys(n, &facts).iter().map(|key| format!("{key:?}\n")));
        }
        asked.push((number, lines.len(), sha256(&lines.concat())));
    }
    println!("questions: {asked:#?}");
    let asked: Vec<_> = asked.iter().map(|(n, c, s)| (*n, *c, s.as_str())).collect();
    assert_eq!(asked, QUESTIONS);
    println!("{} runs: {:#?}", tally.runs, tally.ends);
    let unused = TABLE
        .iter()
        .map(|r| r.rule)
        .filter(|r| !tally.used.contains(r));
    println!("rules no run used: {:?}", unused.collect::<Vec<_>>());
    assert!(tally.ends.contains_key("Done") && tally.ends.contains_key("Error"));
}

/// The places that the programs of a list have a trigger for: each list adds some.
fn places(list: usize) -> Vec<Place> {
    let sets = [&Place::ALL[..], &Place::LATER[..], &Place::LAST[..]];
    sets[..list].concat()
}

fn numbered(list: &[Program]) -> Vec<ask::Numbered<'_>> {
    list.iter().enumerate().collect()
}

/// 20 programs of the first list in one workspace: what a run costs, and whether alsem reads our AL.
/// It fails for a missing answer or a limit, not for a wrong one.
#[test]
fn trial_of_20_programs() {
    let list = program::gate_programs();
    ask::compare("trial", &ask::spread(&numbered(&list), 20), &places(1));
}

/// Fails for a wrong firm no that no card is open for, and for a known one that is gone.
fn only_known_faults(number: usize, list: &[Program], places: &[Place]) {
    let wrong = ask::compare(&format!("list {number}"), &numbered(list), places);
    let mut lines: Vec<String> = wrong.iter().map(|w| format!("{w:?}\n")).collect();
    lines.sort();
    let sha256 = sha256(&lines.concat());
    println!("list {number}: the wrong answers' sha256 is {sha256}");
    let said = faults::check(number, &wrong);
    assert!(said.is_empty(), "{}", said.join("\n"));
    let before = WRONG.iter().find(|w| w.0 == number).map(|w| w.1);
    assert_eq!(
        before,
        Some(sha256.as_str()),
        "list {number}: as many wrong answers as before in each row of the table, but not the same ones"
    );
}

/// The sha256 of each list's wrong answers. One going and another coming leaves every number as it was.
const WRONG: [(usize, &str); 6] = [
    (
        1,
        "266693ed2cf701c2e1f3285c6dbea920c07ba9e9d019540c02da286d7bb98ea4",
    ),
    (
        2,
        "95a7bc60059a2c2e45cf2eeb32260484c44eca208b57b4de845582343d000af9",
    ),
    (
        3,
        "11da769ca6a80bd03c97c3e6554ac4acd25a96be463dac8786e48ee4b86e0da7",
    ),
    (
        4,
        "9ad71a9378ea1883fbe7134b794f5954f10bdf80c0972946b1bb0b8c0c5e67ab",
    ),
    (
        6,
        "6d6451a6ab767efbef2986f9aef70385010075a91d6ede21df9973398f49f18c",
    ),
    (
        7,
        "2dbf14a2de8af5d232e3278941bf35df96be5f35e64c4ad5e81eaa555e3b52cb",
    ),
];

#[test]
fn prove_contradicts_no_run_of_the_first_list() {
    let list = program::gate_programs();
    only_known_faults(1, &list, &places(1));
}

#[test]
fn prove_contradicts_no_run_of_the_second_list() {
    let list = program::later_programs();
    only_known_faults(2, &list, &places(2));
}

#[test]
fn prove_contradicts_no_run_of_the_third_list() {
    let list = program::last_programs();
    // No question before the list is fixed.
    pinned(&list, LAST, LAST_SHA256);
    only_known_faults(3, &list, &places(3));
}

#[test]
fn prove_contradicts_no_run_of_the_fourth_list() {
    let list = program::service_programs();
    pinned(&list, SERVICE, SERVICE_SHA256);
    only_known_faults(4, &list, &places(3));
}

#[test]
fn prove_contradicts_no_run_of_the_sixth_list() {
    let list = program::header_programs();
    pinned(&list, HEADER, HEADER_SHA256);
    only_known_faults(6, &list, &places(3));
}

#[test]
fn prove_contradicts_no_run_of_the_seventh_list() {
    only_known_faults(7, &smallest_programs(), &places(3));
}

/// The table of the design note: how many wrong answers each card has, per list, for each way of asking.
#[test]
#[ignore = "asks everything the six tests above ask, once more"]
fn wrong_answers_per_card() {
    let lists = gate_lists();
    let mut rows: BTreeMap<(Asked, &str), [usize; 6]> = BTreeMap::new();
    let mut total = 0;
    for (i, (number, list, places)) in lists.iter().enumerate() {
        let wrong = ask::compare(&format!("list {number}"), &numbered(list), places);
        for (key, count) in faults::per_card(*number, &wrong) {
            rows.entry(key).or_default()[i] = count;
        }
        total += wrong.len();
    }
    println!("\nwrong firm no per card in lists 1, 2, 3, 4, 6 and 7, and their sum");
    for ((asked, card), counts) in &rows {
        let sum: usize = counts.iter().sum();
        println!("{card}, {}: {counts:?} {sum}", asked.says());
    }
    println!("all: {total}");
    assert_eq!(rows.values().flatten().sum::<usize>(), total);
}

// --- The fifth list, by hand and in parts ---

/// How many programs one part has: about 14 minutes on the machine that runs them.
const PART: usize = 4_000;

/// The program numbers of a part; the parts count from 1.
fn part(number: usize) -> Range<usize> {
    let start = (number - 1) * PART;
    start..(start + PART).min(PAIRS)
}

fn survey_part(number: usize) {
    let list = pinned_pairs();
    let name = format!("pairs, part {number} of {}", PARTS.len());
    let one_way = [ask::Asked::NoDependents];
    ask::survey(&name, &numbered(&list)[part(number)], &places(3), &one_way);
}

/// One test per part, and the list of all parts from the same place, so that none can be forgotten.
macro_rules! parts {
    ($($name:ident $number:literal)*) => {
        $(
            #[test]
            #[ignore = "takes many minutes; run it alone, by its name"]
            fn $name() {
                survey_part($number);
            }
        )*
        const PARTS: &[usize] = &[$($number),*];
    };
}

parts! {
    pairs_part_1 1
    pairs_part_2 2
    pairs_part_3 3
    pairs_part_4 4
    pairs_part_5 5
    pairs_part_6 6
    pairs_part_7 7
    pairs_part_8 8
    pairs_part_9 9
    pairs_part_10 10
    pairs_part_11 11
    pairs_part_12 12
    pairs_part_13 13
    pairs_part_14 14
}

#[test]
fn the_parts_cover_every_program_once() {
    let covered: Vec<usize> = PARTS.iter().flat_map(|&number| part(number)).collect();
    assert_eq!(covered, (0..PAIRS).collect::<Vec<_>>());
}

/// 200 programs of the whole, asked both ways. The parts ask one way only, so these must answer alike.
fn survey_drawn(name: &str, numbers: Vec<usize>) {
    let list = pinned_pairs();
    let drawn: Vec<ask::Numbered> = numbers.into_iter().map(|n| (n, &list[n])).collect();
    assert_eq!(drawn.len(), 200);
    ask::survey(name, &drawn, &places(3), &ask::Asked::ALL);
}

#[test]
#[ignore = "run it alone, before the parts"]
fn pairs_trial_of_200() {
    survey_drawn("pairs, trial", program::drawn(200, PAIRS));
}

/// The next 200 that the same seed draws.
#[test]
#[ignore = "run it alone, before the parts"]
fn pairs_second_200() {
    let first = program::drawn(200, PAIRS);
    let mut next = program::drawn(400, PAIRS);
    next.retain(|n| !first.contains(n));
    survey_drawn("pairs, second 200", next);
}
