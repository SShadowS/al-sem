//! The small language, the list of all small programs and the seeded random ones.
//! A program is a table `T` with triggers, an extension and subscribers, a list page on `T` and a little
//! code. It is described only by which statements stand in which place.

use std::collections::BTreeSet;
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place {
    // Code. The action always calls First, First always calls Second.
    First,
    Second,
    CheckedCodeunit,
    // The table, its extension and its subscribers, in the order BC runs them.
    InsertBefore,
    InsertExtBefore,
    InsertTable,
    InsertExtAfter,
    InsertAfter,
    ModifyBefore,
    ModifyExtBefore,
    ModifyTable,
    ModifyExtAfter,
    ModifyAfter,
    DeleteBefore,
    DeleteExtBefore,
    DeleteTable,
    DeleteExtAfter,
    DeleteAfter,
    RenameBefore,
    RenameExtBefore,
    RenameTable,
    RenameExtAfter,
    RenameAfter,
    // The key field's own validation.
    KeyBefore,
    KeyTable,
    KeyAfter,
    // The value field's own validation.
    ValueBefore,
    ValueTable,
    ValueAfter,
    // The page.
    OnInit,
    OpenPage,
    RowRead,
    CurrentRowRead,
    NewRecord,
    InsertRecord,
    ModifyRecord,
    DeleteRecord,
    ValueValidate,
    KeyValidate,
    Action,
    QueryClose,
    ClosePage,
    /// The function that a page field shows.
    RowExpression,
}

impl Place {
    /// Measured after the first list was fixed; only the second list has code there.
    pub const LATER: [Place; 8] = [
        Place::RenameBefore,
        Place::RenameExtBefore,
        Place::RenameExtAfter,
        Place::KeyBefore,
        Place::KeyTable,
        Place::KeyAfter,
        Place::OnInit,
        Place::RowExpression,
    ];

    /// Measured after the second list was fixed.
    pub const LAST: [Place; 3] = [Place::ValueBefore, Place::ValueTable, Place::ValueAfter];

    /// The places of the first list. The list's text and its random draws hang on this order.
    pub const ALL: [Place; 32] = [
        Place::First,
        Place::Second,
        Place::CheckedCodeunit,
        Place::InsertBefore,
        Place::InsertExtBefore,
        Place::InsertTable,
        Place::InsertExtAfter,
        Place::InsertAfter,
        Place::ModifyBefore,
        Place::ModifyExtBefore,
        Place::ModifyTable,
        Place::ModifyExtAfter,
        Place::ModifyAfter,
        Place::DeleteBefore,
        Place::DeleteExtBefore,
        Place::DeleteTable,
        Place::DeleteExtAfter,
        Place::DeleteAfter,
        Place::RenameTable,
        Place::RenameAfter,
        Place::OpenPage,
        Place::RowRead,
        Place::CurrentRowRead,
        Place::NewRecord,
        Place::InsertRecord,
        Place::ModifyRecord,
        Place::DeleteRecord,
        Place::ValueValidate,
        Place::KeyValidate,
        Place::Action,
        Place::QueryClose,
        Place::ClosePage,
    ];

    pub fn on_page(self) -> bool {
        self >= Place::OnInit
    }

    fn has_row(self) -> bool {
        self.on_page() && !Place::LATER.contains(&self)
    }

    fn is_code(self) -> bool {
        self <= Place::CheckedCodeunit
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// Insert a row into the table `W`.
    Write,
    /// The same on a temporary record.
    WriteTemp,
    Commit,
    /// `if Codeunit.Run(...) then;`
    CheckedRun,
    /// Call First.
    Call,
    Exit,
    /// Give Rec's value field a new value (page only).
    Change,
    /// `CurrPage.SaveRecord()` (page only).
    Save,
    /// `CurrPage.Close()` (action only: no log shows it anywhere else).
    Close,
}

/// `guarded` = the statement stands behind `if <stored Boolean> then`; both values are tried.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Statement {
    pub kind: Kind,
    pub guarded: bool,
}

/// Which page the program has and what its user does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Way {
    #[default]
    Usual,
    /// The user pastes two rows.
    Paste,
    /// The page has no OnAfterGetCurrRecord trigger; BC then reads the rows in another way.
    NoCurrent,
    /// The page is a web service and one request reads all rows. The page has only OnAfterGetRecord.
    ServiceRead,
    /// The same with a card, a page without a repeater.
    ServiceCard,
    /// The page is a web service and rows are inserted through it. The page has only OnInsertRecord.
    ServiceInsert,
    /// The page is the lines part of an API page on another table, and one request inserts a header with two
    /// lines. The header's page and table have no trigger; the lines page has only OnInsertRecord.
    ServiceHeader,
}

impl Way {
    /// Whether the page has no such trigger at all. An empty one can matter: BC reads a list in another way
    /// when OnAfterGetCurrRecord is there.
    pub fn omits(self, place: Place) -> bool {
        match self {
            Way::Usual | Way::Paste => false,
            Way::NoCurrent => place == Place::CurrentRowRead,
            Way::ServiceRead | Way::ServiceCard => place.on_page() && place != Place::RowRead,
            Way::ServiceInsert | Way::ServiceHeader => {
                place.on_page() && place != Place::InsertRecord
            }
        }
    }

    pub fn is_service(self) -> bool {
        matches!(
            self,
            Way::ServiceRead | Way::ServiceCard | Way::ServiceInsert | Way::ServiceHeader
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Program {
    pub way: Way,
    /// In the order they run within one place.
    pub statements: Vec<(Place, Statement)>,
}

impl Program {
    pub fn new(statements: &[(Place, Kind)]) -> Self {
        let plain = |&(place, kind)| {
            let guarded = false;
            (place, Statement { kind, guarded })
        };
        Program {
            way: Way::Usual,
            statements: statements.iter().map(plain).collect(),
        }
    }

    pub fn with(self, way: Way) -> Self {
        Program { way, ..self }
    }

    pub fn at(&self, place: Place) -> impl Iterator<Item = Statement> + '_ {
        let here = move |(p, s): &(Place, Statement)| (*p == place).then_some(*s);
        self.statements.iter().filter_map(here)
    }

    pub fn has_guard(&self) -> bool {
        self.statements.iter().any(|(_, s)| s.guarded)
    }
}

/// The canonical text: one line per program, places in a fixed order. The list's hash is taken from it.
impl fmt::Display for Program {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.way {
            Way::Usual => {}
            Way::Paste => f.write_str("(paste) ")?,
            Way::NoCurrent => f.write_str("(no OnAfterGetCurrRecord) ")?,
            Way::ServiceRead => f.write_str("(service reads list) ")?,
            Way::ServiceCard => f.write_str("(service reads card) ")?,
            Way::ServiceInsert => f.write_str("(service inserts) ")?,
            Way::ServiceHeader => f.write_str("(service inserts header with lines) ")?,
        }
        if self.statements.is_empty() {
            return f.write_str("(empty)");
        }
        let mut gap = "";
        let places = Place::ALL.into_iter().chain(Place::LATER);
        for place in places.chain(Place::LAST) {
            for s in self.at(place) {
                let guard = if s.guarded { "if " } else { "" };
                write!(f, "{gap}{place:?}: {guard}{:?}", s.kind)?;
                gap = "; ";
            }
        }
        Ok(())
    }
}

const PLAIN: [Kind; 4] = [Kind::Write, Kind::WriteTemp, Kind::Commit, Kind::CheckedRun];

/// A save in the key control's OnValidate was measured too late for the first list.
fn may_save(place: Place) -> bool {
    place.has_row() && place != Place::KeyValidate
}

/// The statements that can stand in a place of the usual page.
fn kinds(place: Place) -> Vec<Kind> {
    let mut kinds = PLAIN.to_vec();
    kinds.push(Kind::Exit);
    // First and Second would call themselves without end.
    if !place.is_code() {
        kinds.push(Kind::Call);
    }
    if place.has_row() {
        kinds.push(Kind::Change);
    }
    if may_save(place) {
        kinds.push(Kind::Save);
    }
    if place == Place::Action {
        kinds.push(Kind::Close);
    }
    kinds
}

/// The empty program, every program with one statement, and every pair "change here, save there" or
/// "change here, close in the action".
pub fn small_programs() -> Vec<Program> {
    let mut list = vec![Program::default()];
    for place in Place::ALL {
        list.extend(PLAIN.map(|kind| Program::new(&[(place, kind)])));
        if place.on_page() {
            list.push(Program::new(&[(place, Kind::Change)]));
        }
        if may_save(place) {
            list.push(Program::new(&[(place, Kind::Save)]));
        }
    }
    for change in Place::ALL.into_iter().filter(|p| p.on_page()) {
        for save in Place::ALL.into_iter().filter(|p| may_save(*p)) {
            list.push(Program::new(&[(change, Kind::Change), (save, Kind::Save)]));
        }
        list.push(Program::new(&[
            (change, Kind::Change),
            (Place::Action, Kind::Close),
        ]));
    }
    list.push(Program::new(&[(Place::Action, Kind::Close)]));
    list
}

/// SplitMix64: small, well known, and the same numbers on every machine.
pub struct Random(pub u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % limit as u64) as usize
    }

    fn statement(&mut self, places: &[Place]) -> (Place, Statement) {
        let place = places[self.below(places.len())];
        let kinds = kinds(place);
        let kind = kinds[self.below(kinds.len())];
        let guarded = self.below(4) == 0;
        (place, Statement { kind, guarded })
    }

    /// One to four statements, each in a place drawn by itself.
    pub fn program(&mut self) -> Program {
        let count = 1 + self.below(4);
        Program {
            way: Way::Usual,
            statements: (0..count).map(|_| self.statement(&Place::ALL)).collect(),
        }
    }

    /// The same for the second list: the first statement is one that only this list can have.
    fn later_program(&mut self) -> Program {
        let mut program = self.program();
        program.statements[0] = if self.below(Place::LATER.len() + 1) == 0 {
            KEY_SAVE
        } else {
            self.statement(&Place::LATER)
        };
        program
    }

    /// The third list. A paste and a page without OnAfterGetCurrRecord were logged without a change of Rec
    /// by code and without a save by code, so those programs have neither.
    fn last_program(&mut self) -> Program {
        match self.below(3) {
            0 => {
                let mut program = self.program();
                program.statements[0] = self.statement(&Place::LAST);
                program
            }
            1 => self.plain_program(Way::Paste, &PASTED),
            _ => self.plain_program(Way::NoCurrent, &NO_CURRENT),
        }
    }

    /// The fourth list. The web service logs have no change of Rec's value and no save by code either.
    fn service_program(&mut self) -> Program {
        let (way, places) = SERVICES[self.below(SERVICES.len())];
        self.plain_program(way, places)
    }

    /// The sixth list.
    fn header_program(&mut self) -> Program {
        self.plain_program(Way::ServiceHeader, &INSERTED)
    }

    fn plain_program(&mut self, way: Way, places: &[Place]) -> Program {
        let count = 1 + self.below(4);
        let mut statements = vec![];
        for _ in 0..count {
            let place = places[self.below(places.len())];
            let kind = OTHER_WAYS[self.below(OTHER_WAYS.len())];
            let guarded = self.below(4) == 0;
            statements.push((place, Statement { kind, guarded }));
        }
        Program { way, statements }
    }
}

/// The statements for a paste, a page without OnAfterGetCurrRecord and a web service.
const OTHER_WAYS: [Kind; 5] = [
    Kind::Write,
    Kind::WriteTemp,
    Kind::Commit,
    Kind::CheckedRun,
    Kind::Exit,
];

/// Where a paste of two rows runs code.
const PASTED: [Place; 25] = [
    Place::InsertBefore,
    Place::InsertExtBefore,
    Place::InsertTable,
    Place::InsertExtAfter,
    Place::InsertAfter,
    Place::InsertRecord,
    Place::ModifyBefore,
    Place::ModifyExtBefore,
    Place::ModifyTable,
    Place::ModifyExtAfter,
    Place::ModifyAfter,
    Place::ModifyRecord,
    Place::RenameBefore,
    Place::RenameExtBefore,
    Place::RenameTable,
    Place::RenameExtAfter,
    Place::RenameAfter,
    Place::KeyBefore,
    Place::KeyTable,
    Place::KeyAfter,
    Place::KeyValidate,
    Place::ValueBefore,
    Place::ValueTable,
    Place::ValueAfter,
    Place::ValueValidate,
];

/// What the logs of the page without OnAfterGetCurrRecord reach: row reads, a typed value, one delete, the
/// closing.
const NO_CURRENT: [Place; 18] = [
    Place::RowRead,
    Place::ValueBefore,
    Place::ValueTable,
    Place::ValueAfter,
    Place::ValueValidate,
    Place::ModifyBefore,
    Place::ModifyExtBefore,
    Place::ModifyTable,
    Place::ModifyExtAfter,
    Place::ModifyAfter,
    Place::ModifyRecord,
    Place::DeleteBefore,
    Place::DeleteExtBefore,
    Place::DeleteTable,
    Place::DeleteExtAfter,
    Place::DeleteAfter,
    Place::DeleteRecord,
    Place::ClosePage,
];

/// What a web service was logged doing, and where that runs code.
const SERVICES: [(Way, &[Place]); 3] = [
    (Way::ServiceRead, &[Place::RowRead]),
    (Way::ServiceCard, &[Place::RowRead]),
    (Way::ServiceInsert, &INSERTED),
];

/// Where an insert by a web service runs code.
const INSERTED: [Place; 6] = [
    Place::InsertRecord,
    Place::InsertBefore,
    Place::InsertExtBefore,
    Place::InsertTable,
    Place::InsertExtAfter,
    Place::InsertAfter,
];

const KEY_SAVE: (Place, Statement) = (
    Place::KeyValidate,
    Statement {
        kind: Kind::Save,
        guarded: false,
    },
);

pub const SEED: u64 = 1167;

/// The gate's first list: the small programs, then 200 random ones that are not in it yet.
pub fn gate_programs() -> Vec<Program> {
    with_random(small_programs(), 200, Random::program)
}

/// The second list: what became possible with the later logs.
pub fn later_programs() -> Vec<Program> {
    let mut list = vec![Program {
        way: Way::Usual,
        statements: vec![KEY_SAVE],
    }];
    for place in Place::LATER {
        list.extend(PLAIN.map(|kind| Program::new(&[(place, kind)])));
    }
    with_random(list, 100, Random::later_program)
}

/// The third list: the value field's validation, a paste, and a page without OnAfterGetCurrRecord.
pub fn last_programs() -> Vec<Program> {
    let ways = [
        (Way::Usual, &Place::LAST[..]),
        (Way::Paste, &PASTED[..]),
        (Way::NoCurrent, &NO_CURRENT[..]),
    ];
    with_random(one_statement(&ways), 100, Random::last_program)
}

/// The fourth list: a page read or filled by a web service.
pub fn service_programs() -> Vec<Program> {
    with_random(one_statement(&SERVICES), 28, Random::service_program)
}

/// The sixth list, made for a fault that was known already: a web service inserts a header with its lines.
/// In the first program nothing has code, so only BC itself writes.
pub fn header_programs() -> Vec<Program> {
    let mut list = vec![Program::default().with(Way::ServiceHeader)];
    list.extend(one_statement(&[(Way::ServiceHeader, &INSERTED[..])]));
    with_random(list, 28, Random::header_program)
}

/// The fifth list: every program with exactly two statements, none of them guarded, in the places and with the statements
/// that the first four lists can have. In two different places the order says nothing, so such a pair stands
/// once; in the same place both orders do.
pub fn all_pairs() -> Vec<Program> {
    let mut usual = vec![];
    for place in Place::ALL
        .into_iter()
        .chain(Place::LATER)
        .chain(Place::LAST)
    {
        usual.extend(kinds(place).into_iter().map(|kind| (place, kind)));
    }
    usual.push((KEY_SAVE.0, KEY_SAVE.1.kind));
    let mut list = vec![];
    pairs(Way::Usual, &usual, &mut list);
    let ways = [(Way::Paste, &PASTED[..]), (Way::NoCurrent, &NO_CURRENT[..])];
    for (way, places) in ways.into_iter().chain(SERVICES) {
        let each = |&place| OTHER_WAYS.map(|kind| (place, kind));
        let statements: Vec<(Place, Kind)> = places.iter().flat_map(each).collect();
        pairs(way, &statements, &mut list);
    }
    list
}

fn pairs(way: Way, statements: &[(Place, Kind)], list: &mut Vec<Program>) {
    for (i, &one) in statements.iter().enumerate() {
        for (j, &two) in statements.iter().enumerate() {
            if one.0 == two.0 || i < j {
                list.push(Program::new(&[one, two]).with(way));
            }
        }
    }
}

/// `count` different numbers below `limit`, drawn with the seed and then put in order.
pub fn drawn(count: usize, limit: usize) -> Vec<usize> {
    let mut random = Random(SEED);
    let mut numbers = BTreeSet::new();
    // The bound only stops a broken generator; a few repeats are normal.
    for _ in 0..count * 10 {
        if numbers.len() < count {
            numbers.insert(random.below(limit));
        }
    }
    numbers.into_iter().collect()
}

fn one_statement(ways: &[(Way, &[Place])]) -> Vec<Program> {
    let mut list = vec![];
    for &(way, places) in ways {
        for &place in places {
            list.extend(PLAIN.map(|kind| Program::new(&[(place, kind)]).with(way)));
        }
    }
    list
}

fn with_random(
    mut list: Vec<Program>,
    count: usize,
    draw: fn(&mut Random) -> Program,
) -> Vec<Program> {
    let mut known: BTreeSet<String> = list.iter().map(Program::to_string).collect();
    let wanted = list.len() + count;
    let mut random = Random(SEED);
    // The bound only stops a broken generator; a few repeats are normal.
    for _ in 0..count * 10 {
        if list.len() == wanted {
            break;
        }
        let program = draw(&mut random);
        if known.insert(program.to_string()) {
            list.push(program);
        }
    }
    list
}

pub fn canonical_text(list: &[Program]) -> String {
    list.iter().map(|p| format!("{p}\n")).collect()
}
