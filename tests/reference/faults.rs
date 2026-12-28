//! The known open faults: the shapes of a wrong firm `no` that a card is open for, and how many there are.
//! Any other shape fails the test, and so does any other number: programs and questions are fixed, so it means
//! that alsem's answers have changed. A row may join a few places; `WRONG` in main.rs holds each single answer.
//!
//! The rule: whoever lands a change that moves these answers changes the numbers here in the same commit,
//! and a fault that is fixed loses its row. If it ever comes back, the test calls it NEW.

use crate::ask::Asked;
use crate::interpret::{Cause, Effect};
use crate::program::{Kind, Place, Program};
use Effect::{Commits, OpenAtStart, WritesT, WritesW};
use Place::*;
use std::collections::BTreeMap;

/// One wrong firm `no`, by its shape.
#[derive(Clone, Copy, Debug)]
pub struct Wrong {
    /// The program's number in its list.
    pub n: usize,
    pub asked: Asked,
    pub effect: Effect,
    pub place: Place,
    pub cause: Cause,
    /// For First and Second when a write is open as they start: the place whose code called them.
    pub caller: Option<Place>,
}

impl Wrong {
    pub fn shape(&self) -> String {
        let (effect, place, cause) = (self.effect, self.place, self.cause);
        let called = match self.caller {
            Some(caller) => format!(", called from {caller:?}"),
            None => String::new(),
        };
        let way = self.asked.says();
        format!("{effect:?} in {place:?}, by {cause:?}{called}, {way}")
    }
}

/// `(1, 6)` = 6 wrong answers in list 1.
type Counts = &'static [(usize, usize)];

/// One card's fault in one place.
struct Fault {
    card: &'static str,
    /// The lists it shows in and the number of wrong answers in each, First and Second called from the place
    /// included: asked plainly, ...
    plain: Counts,
    /// ... and with `--no-dependents`.
    no_dependents: Counts,
    effect: Effect,
    place: Place,
    /// The places whose write brings the effect about, ...
    code: &'static [Place],
    /// ... and BC's own write that does.
    row: Option<&'static str>,
}

impl Fault {
    fn counts(&self, asked: Asked) -> Counts {
        match asked {
            Asked::Plain => self.plain,
            Asked::NoDependents => self.no_dependents,
        }
    }

    /// How many wrong answers it has in a list. None when it doesn't show there.
    fn count(&self, list: usize, asked: Asked) -> Option<usize> {
        let here = self.counts(asked).iter().find(|(l, _)| *l == list);
        here.map(|(_, count)| *count)
    }
}

const fn f(
    card: &'static str,
    plain: Counts,
    no_dependents: Counts,
    effect: Effect,
    place: Place,
    code: &'static [Place],
    row: Option<&'static str>,
) -> Fault {
    Fault {
        card,
        plain,
        no_dependents,
        effect,
        place,
        code,
        row,
    }
}

const MODIFIES: Option<&str> = Some("BC modifies the row");
const RENAMES: Option<&str> = Some("BC renames the row");
const INSERTS: Option<&str> = Some("BC inserts the row");
const INSERTS_HEADER: Option<&str> = Some("BC inserts the header");

/// The kinds of statement that can bring an effect about.
const fn brings(effect: Effect) -> &'static [Kind] {
    match effect {
        Effect::Commits => &[Kind::Commit, Kind::CheckedRun],
        Effect::OpenAtStart | Effect::WritesT | Effect::WritesW => &[Kind::Write],
    }
}

/// Exactly the shapes that a run over lists 1 to 4, 6 and 7 printed; nothing that is only likely.
/// Each row: the card, the counts asked plainly, the counts with `--no-dependents`, the shape.
#[rustfmt::skip]
const FAULTS: &[Fault] = &[
    // A row read shares a transaction with the reads, the action or the closing beside it.
    f("ENG-1111", &[(1, 17), (2, 5), (3, 1), (4, 8), (7, 49)], &[(1, 17), (2, 5), (3, 1), (4, 8), (7, 49)],
        OpenAtStart, RowRead, &[First, Second, RowRead, Action, RowExpression], MODIFIES),
    // First and Second in a list of places: a procedure writes that the trigger calls.
    f("ENG-1111", &[(1, 6), (7, 2)], &[(1, 6), (7, 2)], OpenAtStart, Action, &[RowRead, First, Second], None),
    f("ENG-1111", &[(3, 1), (7, 1)], &[(3, 1), (7, 1)], OpenAtStart, ClosePage, &[RowRead], None),
    // A typed key: the field's validation, the rename and the control's OnValidate share a transaction.
    f("ENG-1163", &[(2, 1), (3, 1), (7, 6)], &[(2, 1), (3, 1), (7, 6)], OpenAtStart, KeyTable,
        &[KeyBefore, First, Second], None),
    // RenameExtAfter and RenameAfter show once a commit has closed the rename itself.
    f("ENG-1163", &[(1, 441), (2, 113), (3, 177), (7, 133)], &[(1, 441), (2, 113), (3, 177), (7, 133)], OpenAtStart,
        KeyValidate, &[KeyBefore, KeyTable, KeyAfter, RenameBefore, RenameExtBefore, RenameTable, RenameExtAfter,
        RenameAfter, First, Second], RENAMES),
    // A save in that OnValidate starts the rename a second time, with the first still open.
    f("ENG-1163", &[], &[(2, 14), (7, 2)], OpenAtStart, RenameExtBefore, &[], RENAMES),
    f("ENG-1163", &[], &[(2, 14), (7, 1)], OpenAtStart, RenameTable, &[], RENAMES),
    // Another field's validation, without a rename.
    f("ENG-1163", &[(3, 3), (7, 3)], &[(3, 3), (7, 3)], OpenAtStart, ValueTable, &[ValueBefore, First, Second], None),
    f("ENG-1163", &[(3, 16), (7, 5)], &[(3, 16), (7, 5)], OpenAtStart, ValueValidate,
        &[ValueBefore, ValueTable, ValueAfter, First, Second], None),
    // `CurrPage.SaveRecord()` writes the row. The option's count is First and Second alone: they are asked
    // whether a write is open, and the other question here doesn't take the option.
    f("ENG-1133", &[(1, 6)], &[(1, 4)], WritesT, Action, &[], MODIFIES),
    f("ENG-1133", &[(1, 10), (3, 1), (7, 23)], &[(7, 2)], WritesT, ValueValidate, &[], MODIFIES),
    // ... and what that save runs: the modify triggers, or for a key the rename once more.
    f("ENG-1133", &[(7, 10)], &[], Commits, ValueValidate,
        &[ModifyRecord, ModifyBefore, ModifyExtBefore, ModifyTable, ModifyExtAfter, ModifyAfter], None),
    f("ENG-1133", &[(7, 6)], &[], WritesW, ValueValidate,
        &[ModifyRecord, ModifyBefore, ModifyExtBefore, ModifyTable, ModifyExtAfter, ModifyAfter], None),
    f("ENG-1133", &[(7, 3)], &[], Commits, KeyValidate, &[RenameBefore, RenameExtBefore, RenameTable], None),
    f("ENG-1133", &[(7, 3)], &[], WritesW, KeyValidate, &[RenameBefore, RenameExtBefore, RenameTable], None),
    // The value field's validation has a write open, and that save starts the modify triggers with it.
    f("ENG-1133", &[], &[(7, 4)], OpenAtStart, ModifyRecord,
        &[ValueBefore, ValueTable, ValueAfter, ValueValidate], None),
    f("ENG-1133", &[], &[(7, 4)], OpenAtStart, ModifyExtBefore,
        &[ValueBefore, ValueTable, ValueAfter, ValueValidate], None),
    f("ENG-1133", &[], &[(7, 4)], OpenAtStart, ModifyTable,
        &[ValueBefore, ValueTable, ValueAfter, ValueValidate], None),
    // One web request inserts two rows with snapshot isolation: the first one's write is open in the second.
    f("ENG-1173", &[], &[(4, 19)], OpenAtStart, InsertRecord, &[InsertRecord], INSERTS),
    f("ENG-1173", &[], &[(4, 13)], OpenAtStart, InsertExtBefore, &[InsertExtBefore], INSERTS),
    f("ENG-1173", &[], &[(4, 11), (7, 1)], OpenAtStart, InsertTable, &[InsertTable], INSERTS),
    // One web request inserts a header with its lines.
    f("ENG-1173", &[], &[(6, 32)], OpenAtStart, InsertRecord, &[], INSERTS_HEADER),
    f("ENG-1173", &[], &[(6, 23)], OpenAtStart, InsertExtBefore, &[], INSERTS_HEADER),
    f("ENG-1173", &[], &[(6, 21)], OpenAtStart, InsertTable, &[], INSERTS_HEADER),
];

/// The card that is open for this wrong answer, whichever list the shape was seen in, asked in the same way.
pub fn card(wrong: &Wrong) -> Option<&'static str> {
    known(None, wrong).map(|i| FAULTS[i].card)
}

/// How many wrong answers belong to each card; "NEW" for those without one. Each counts exactly once.
pub fn per_card(list: usize, all: &[Wrong]) -> BTreeMap<(Asked, &'static str), usize> {
    let mut counts = BTreeMap::new();
    for w in all {
        let card = known(Some(list), w).map_or("NEW", |i| FAULTS[i].card);
        *counts.entry((w.asked, card)).or_default() += 1;
    }
    counts
}

/// The row of the table that this wrong answer belongs to; without a list, in any. Should two rows ever fit,
/// the first one in the table's order counts.
fn known(list: Option<usize>, wrong: &Wrong) -> Option<usize> {
    let row = |effect: Effect, place: Place| {
        FAULTS.iter().position(|f| {
            let by = match wrong.cause {
                Cause::Code(from, kind) => {
                    f.code.contains(&from) && brings(f.effect).contains(&kind)
                }
                Cause::Row(how) => f.row == Some(how),
            };
            let listed = match list {
                Some(list) => f.count(list, wrong.asked).is_some(),
                None => !f.counts(wrong.asked).is_empty(),
            };
            by && listed && (f.effect, f.place) == (effect, place)
        })
    };
    match wrong.caller {
        None => row(wrong.effect, wrong.place),
        // The write was open before the caller started, or the caller did it by a save alsem doesn't see.
        Some(caller) => row(wrong.effect, caller).or_else(|| row(WritesT, caller)),
    }
}

/// Prints how many wrong answers each card has in this list. Returns what the table doesn't say: a shape
/// that isn't in it, or another number.
pub fn check(list: usize, all: &[Wrong]) -> Vec<String> {
    let mut counts: BTreeMap<(Asked, usize), usize> = BTreeMap::new();
    let mut new: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for w in all {
        match known(Some(list), w) {
            Some(i) => *counts.entry((w.asked, i)).or_default() += 1,
            None => new.entry(w.shape()).or_default().push(w.n),
        }
    }
    let mut said = vec![];
    for asked in Asked::ALL {
        let way = asked.says();
        println!("known faults in list {list}, {way}:");
        for (i, fault) in FAULTS.iter().enumerate() {
            let Some(before) = fault.count(list, asked) else {
                continue;
            };
            let now = counts.get(&(asked, i)).copied().unwrap_or(0);
            let (card, effect, place) = (fault.card, fault.effect, fault.place);
            println!("  {card}, {effect:?} in {place:?}: {now}");
            if now != before {
                said.push(format!(
                    "{card}, {effect:?} in {place:?}, list {list}, {way}: the table says {before} wrong, now {now}"
                ));
            }
        }
        let here = all.iter().filter(|w| w.asked == asked).count();
        println!("  all {here}");
    }
    println!("per card: {:?}", per_card(list, all));
    for (shape, at) in new {
        said.push(format!("NEW: {shape}; programs {at:?} of list {list}"));
    }
    said
}

/// As many wrong answers as the table says for this list, in the shapes it allows there.
fn listed(list: usize) -> Vec<Wrong> {
    let mut all = vec![];
    for (_, f, asked) in rows() {
        let code = f.code.iter().map(|&p| Cause::Code(p, brings(f.effect)[0]));
        let causes: Vec<Cause> = code.chain(f.row.map(Cause::Row)).collect();
        let count = f.count(list, asked).unwrap_or(0);
        all.extend(causes.iter().cycle().take(count).map(|&cause| Wrong {
            n: 0,
            asked,
            effect: f.effect,
            place: f.place,
            cause,
            caller: None,
        }));
    }
    all
}

/// Each row of the table, with its number, for each way of asking.
fn rows() -> impl Iterator<Item = (usize, &'static Fault, Asked)> {
    let both = |(i, f)| Asked::ALL.map(|asked| (i, f, asked));
    FAULTS.iter().enumerate().flat_map(both)
}

#[test]
fn a_row_counts_each_way_of_asking_by_itself() {
    let fault = f(
        "X-1",
        &[(1, 2), (3, 4)],
        &[(1, 5)],
        OpenAtStart,
        Action,
        &[],
        None,
    );
    let count = |list| Asked::ALL.map(|asked| fault.count(list, asked));
    assert_eq!(count(1), [Some(2), Some(5)]);
    assert_eq!(count(3), [Some(4), None]);
}

#[test]
fn another_number_of_known_faults_is_told() {
    for list in 1..=7 {
        let all = listed(list);
        assert_eq!(check(list, &all), Vec::<String>::new());
        for (i, f, asked) in rows() {
            let Some(count) = f.count(list, asked) else {
                continue;
            };
            let its = |w: &Wrong| w.asked == asked && known(Some(list), w) == Some(i);
            let one = all.iter().position(its);
            let one = one.expect("each row counts at least one");
            let mut fewer = all.clone();
            fewer.remove(one);
            let mut more = all.clone();
            more.push(all[one]);
            for (now, changed) in [(count - 1, fewer), (count + 1, more)] {
                let said = check(list, &changed);
                assert_eq!(said.len(), 1, "{said:?}");
                let (card, effect, place, way) = (f.card, f.effect, f.place, asked.says());
                let what = format!("{card}, {effect:?} in {place:?}, list {list}, {way}:");
                let numbers = format!("says {count} wrong, now {now}");
                assert!(said[0].starts_with(&what), "{said:?}");
                assert!(said[0].ends_with(&numbers), "{said:?}");
            }
        }
    }
}

#[test]
fn only_the_listed_shapes_are_known() {
    let write = |place| Cause::Code(place, Kind::Write);
    let wrong = |place, cause| Wrong {
        n: 7,
        asked: Asked::Plain,
        effect: OpenAtStart,
        place,
        cause,
        caller: None,
    };
    let renames = Cause::Row("BC renames the row");
    let modifies = Cause::Row("BC modifies the row");
    let inserts = Cause::Row("BC inserts the row");
    let called = |caller, cause| Wrong {
        caller: Some(caller),
        ..wrong(First, cause)
    };
    let fits = |list: usize, w: Wrong| known(Some(list), &w).is_some();
    // Listed ones, the last two by the place that called First.
    assert!(fits(1, wrong(KeyValidate, renames)));
    assert!(fits(1, called(KeyValidate, renames)));
    assert!(fits(1, called(Action, modifies)));
    // Without a list, a shape of any list is a known one.
    assert_eq!(card(&wrong(KeyTable, write(KeyBefore))), Some("ENG-1163"));
    assert_eq!(card(&wrong(InsertTable, inserts)), None);
    // Another cause, place, effect or list.
    assert!(!fits(1, wrong(KeyValidate, inserts)));
    assert!(!fits(1, wrong(KeyValidate, write(OpenPage))));
    assert!(!fits(1, wrong(NewRecord, renames)));
    assert!(!fits(1, wrong(Action, modifies)));
    assert!(!fits(1, wrong(KeyTable, write(KeyBefore))));
    // Only a commit or a checked run commits, and only a write writes.
    let does = |effect, kind| Wrong {
        effect,
        ..wrong(ValueValidate, Cause::Code(ModifyTable, kind))
    };
    assert!(fits(7, does(Commits, Kind::CheckedRun)));
    assert!(!fits(7, does(Commits, Kind::Write)));
    assert!(fits(7, does(WritesW, Kind::Write)));
    assert!(!fits(7, does(WritesW, Kind::Commit)));
    // Called from a place that has no such fault, or from nowhere.
    assert!(!fits(1, called(NewRecord, renames)));
    assert!(!fits(1, wrong(First, renames)));

    // A shape that isn't known is told, with its program, and counted apart.
    let mut all = listed(1);
    all.push(wrong(InsertTable, inserts));
    let said = check(1, &all);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].starts_with("NEW: ") && said[0].contains("programs [7]"));
    let two = [wrong(KeyValidate, renames), wrong(InsertTable, inserts)];
    let plain = |card| (Asked::Plain, card);
    let counted = BTreeMap::from([(plain("ENG-1163"), 1), (plain("NEW"), 1)]);
    assert_eq!(per_card(1, &two), counted);
    // The same shape asked in the other way is told and counted by itself.
    let other = Wrong {
        asked: Asked::NoDependents,
        ..wrong(NewRecord, inserts)
    };
    let said = check(4, &[wrong(NewRecord, inserts), other]);
    let new: Vec<&String> = said.iter().filter(|s| s.starts_with("NEW: ")).collect();
    assert_eq!(new.len(), 2, "{said:?}");
    let counted = BTreeMap::from([(plain("NEW"), 1), ((Asked::NoDependents, "NEW"), 1)]);
    assert_eq!(per_card(4, &[wrong(NewRecord, inserts), other]), counted);
}

/// The caller comes from the run itself.
#[test]
fn first_and_second_are_put_down_to_their_caller() {
    use crate::ask::{Tally, caller, facts};
    let cases = [
        (vec![(DeleteRecord, Kind::Call)], DeleteRecord),
        (vec![(Action, Kind::Change), (Action, Kind::Save)], Action),
    ];
    for (statements, from) in cases {
        let program = Program::new(&statements);
        let places = [First, Second, DeleteTable];
        let facts = facts(&program, &places, &mut Tally::default());
        for place in [First, Second] {
            assert_eq!(caller(place, &facts[&(place, OpenAtStart)]), Some(from));
        }
        if let Some(own) = facts.get(&(DeleteTable, OpenAtStart)) {
            assert_eq!(caller(DeleteTable, own), None);
        }
    }
}
