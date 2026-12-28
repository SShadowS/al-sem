//! Runs one program for one choice of user steps, by the rules in `rules.rs` and nothing else.

use crate::program::{Kind, Place, Program, Way};
use crate::rules::{Missing, Rule};
use std::collections::{BTreeMap, BTreeSet};

/// What the user does after the page has opened on its first row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Click the second row.
    Select,
    /// Press F5.
    Refresh,
    /// Click the page's action.
    Action,
    /// Type a value, then arrow down to the second row.
    TypeValue,
    /// Type a new key, then Tab.
    TypeKey,
    /// Start a new row and type its key.
    NewRow,
    DeleteOne,
    DeleteTwo,
    /// Paste key and value over the first two rows; the keys stay the same, ...
    PasteOver,
    /// ... or are new.
    PasteKeys,
    /// Paste two new rows.
    PasteNew,
    /// No user: a web service reads all rows in one request, ...
    ServiceRead,
    /// ... inserts two rows, each in a request of its own or both in one `$batch`, ...
    ServiceInsert,
    /// ... or both in one `$batch` with the header `Isolation: snapshot`.
    ServiceSnapshot,
    /// One request inserts a header with two lines; the program's rows are the lines.
    ServiceHeader,
    Close,
}

/// What the check lets follow. After NewRow and a delete nobody logged what the page reads, so nothing
/// follows them; after TypeKey only a value typed in the same row was logged. F5 was logged on the second
/// row only, edits on the first only.
fn next_steps(last: Option<Step>) -> &'static [Step] {
    use Step::*;
    match last {
        Some(TypeKey) => &[TypeValue],
        Some(Select | TypeValue | Refresh) => &[Refresh, Action, Close],
        None | Some(Action) => &[
            Select, Action, TypeValue, TypeKey, NewRow, DeleteOne, DeleteTwo, Close,
        ],
        Some(_) => &[],
    }
}

/// Every sequence of at most two user steps; for the special ways, what was logged.
pub fn step_choices(way: Way) -> Vec<Vec<Step>> {
    use Step::*;
    match way {
        Way::Usual => {}
        Way::Paste => return vec![vec![PasteOver], vec![PasteKeys], vec![PasteNew]],
        Way::ServiceRead | Way::ServiceCard => return vec![vec![ServiceRead]],
        Way::ServiceInsert => return vec![vec![ServiceInsert], vec![ServiceSnapshot]],
        Way::ServiceHeader => return vec![vec![ServiceHeader]],
        Way::NoCurrent => {
            return vec![
                vec![],
                vec![Select],
                vec![Select, Close],
                vec![Select, DeleteOne],
                vec![Select, DeleteOne, Close],
                vec![TypeValue],
                vec![TypeValue, Close],
            ];
        }
    }
    let mut all = vec![vec![]];
    for &one in next_steps(None) {
        all.push(vec![one]);
        for &two in next_steps(Some(one)) {
            all.push(vec![one, two]);
        }
    }
    all
}

/// The stored rows: `T` as (key, value), and how many rows `W` has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rows {
    pub t: Vec<(i32, i32)>,
    pub w: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Step(Step),
    /// A place starts, for the row with this key (0: no row).
    Enter(Place, i32),
    Leave(Place),
    Wrote(Place),
    Committed(Place),
    /// A checked run is about to start, ...
    Tries,
    /// ... it returned true, ...
    Ran,
    /// ... or false.
    Failed,
    BeforeSave,
    AfterSave,
}

/// What can be seen while a place runs, in it and in all it calls or sets off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Effect {
    /// A write is open when the place starts.
    OpenAtStart,
    /// A Commit statement, or a checked Codeunit.Run that succeeded.
    Commits,
    WritesT,
    WritesW,
}

/// What brought an effect about. For OpenAtStart: what opened the transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Cause {
    Code(Place, Kind),
    /// BC's own write to a row of T.
    Row(&'static str),
}

/// The first time an effect was seen in a run.
#[derive(Clone, Debug)]
pub struct Seen {
    pub cause: Cause,
    /// The rules the run had used by then.
    pub rules: BTreeSet<Rule>,
    /// How many events of the trace had passed.
    pub at: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Done,
    /// BC raised an error. It ends the user's step, and here the run as well.
    Error,
    /// The run is cut short: how it goes on is not measured.
    Missing(Missing),
}

pub struct Outcome {
    /// Each event, and whether a write was open right after it.
    pub trace: Vec<(Event, bool)>,
    /// A run that is cut short keeps what it saw. That is sound: time runs one way, so what happened before
    /// the unmeasured point rests on measured rules only, and nothing after it is recorded.
    pub effects: BTreeMap<(Place, Effect), Seen>,
    pub used: BTreeSet<Rule>,
    pub rows: Rows,
    pub end: End,
}

enum Stop {
    Error,
    Missing(Missing),
}

type Go = Result<(), Stop>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
    Insert,
    Modify,
    Delete,
}

const CHANGED_BY_CODE: i32 = 7;
const TYPED: i32 = 50;
const NEW_KEY: i32 = 201;
const MAX_DEPTH: usize = 3;

struct Machine<'a> {
    program: &'a Program,
    flag: bool,
    broken: Option<Rule>,
    rows: Rows,
    committed: Rows,
    open: bool,
    /// What opened the transaction last.
    opener: Cause,
    /// The page's Rec: its key, its value, and the value in the page's own copy of the row.
    key: i32,
    value: i32,
    copy: i32,
    /// OnAfterGetRecord wrote something.
    row_read_wrote: bool,
    /// A row read changed Rec, or OnAfterGetCurrRecord wrote something.
    row_read_acted: bool,
    /// The action has called CurrPage.Close; the page closes once the action has ended.
    closing: bool,
    closed: bool,
    /// The places that are running now, outermost first.
    active: Vec<Place>,
    depth: usize,
    trace: Vec<(Event, bool)>,
    effects: BTreeMap<(Place, Effect), Seen>,
    used: BTreeSet<Rule>,
}

/// `flag` is the stored Boolean of the guarded statements. `broken` turns one rule into its opposite; only
/// the tests of the replays use it.
pub fn run(program: &Program, flag: bool, steps: &[Step], broken: Option<Rule>) -> Outcome {
    let rows = Rows {
        t: vec![(1, 10), (2, 20), (3, 30)],
        w: 0,
    };
    let mut m = Machine {
        program,
        flag,
        broken,
        committed: rows.clone(),
        rows,
        open: false,
        opener: Cause::Row("nothing yet"),
        key: 0,
        value: 0,
        copy: 0,
        row_read_wrote: false,
        row_read_acted: false,
        closing: false,
        closed: false,
        active: vec![],
        depth: 0,
        trace: vec![],
        effects: BTreeMap::new(),
        used: BTreeSet::new(),
    };
    let end = match m.whole_run(steps) {
        Ok(()) => End::Done,
        Err(Stop::Missing(what)) => End::Missing(what),
        Err(Stop::Error) => {
            if m.rule(Rule::ErrorRollsBack) {
                m.roll_back();
            }
            End::Error
        }
    };
    Outcome {
        trace: m.trace,
        effects: m.effects,
        used: m.used,
        rows: m.rows,
        end,
    }
}

impl Machine<'_> {
    // --- Rules and transactions ---

    /// Names the rule that decides here. False only when a test has broken it.
    fn rule(&mut self, rule: Rule) -> bool {
        self.used.insert(rule);
        self.broken != Some(rule)
    }

    /// The rule says: the transaction ends here. With nothing open it decides nothing and isn't named.
    fn ends(&mut self, rule: Rule) {
        if self.open && self.rule(rule) {
            self.commit();
        }
    }

    /// The rule says: the transaction goes on here.
    fn goes_on(&mut self, rule: Rule) {
        if self.open && !self.rule(rule) {
            self.commit();
        }
    }

    fn commit(&mut self) {
        self.committed = self.rows.clone();
        self.open = false;
    }

    fn roll_back(&mut self) {
        self.rows = self.committed.clone();
        self.open = false;
    }

    fn opens(&mut self, cause: Cause) {
        if !self.open {
            self.opener = cause;
        }
        self.open = true;
    }

    fn note(&mut self, event: Event) {
        self.trace.push((event, self.open));
    }

    fn see(&mut self, place: Place, effect: Effect, cause: Cause) {
        let (used, at) = (&self.used, self.trace.len());
        self.effects.entry((place, effect)).or_insert_with(|| Seen {
            cause,
            rules: used.clone(),
            at,
        });
    }

    /// What happens now happens in every place that is running.
    fn seen(&mut self, effect: Effect, cause: Cause) {
        for i in 0..self.active.len() {
            self.see(self.active[i], effect, cause);
        }
    }

    // --- Code ---

    fn place(&mut self, place: Place, row: i32) -> Go {
        self.note(Event::Enter(place, row));
        if self.open {
            self.see(place, Effect::OpenAtStart, self.opener);
        }
        self.active.push(place);
        let result = self.body(place);
        self.active.pop();
        self.note(Event::Leave(place));
        result
    }

    fn body(&mut self, place: Place) -> Go {
        let program = self.program;
        for s in program.at(place) {
            if s.guarded && !self.flag {
                continue;
            }
            if s.kind == Kind::Exit {
                return Ok(());
            }
            self.statement(place, s.kind)?;
        }
        match place {
            Place::Action => self.place(Place::First, 0),
            Place::First => self.place(Place::Second, 0),
            _ => Ok(()),
        }
    }

    fn statement(&mut self, place: Place, kind: Kind) -> Go {
        if self.closing {
            return Err(Stop::Missing(Missing::CloseInAction));
        }
        // Also when a procedure or a codeunit does it that the row read calls.
        let reads_row = self.active.contains(&Place::RowRead);
        let reads_current = self.active.contains(&Place::CurrentRowRead);
        if reads_row && kind == Kind::Write {
            self.row_read_wrote = true;
        } else if reads_row && kind == Kind::Change
            || reads_current && matches!(kind, Kind::Write | Kind::Change)
        {
            self.row_read_acted = true;
        }
        let cause = Cause::Code(place, kind);
        match kind {
            Kind::Write => {
                self.rows.w += 1;
                self.opens(cause);
                self.seen(Effect::WritesW, cause);
                self.note(Event::Wrote(place));
            }
            Kind::WriteTemp => {
                if !self.open && !self.rule(Rule::TempOpensNothing) {
                    self.opens(cause);
                }
            }
            Kind::Commit => {
                self.ends(Rule::CommitCloses);
                self.seen(Effect::Commits, cause);
                self.note(Event::Committed(place));
            }
            Kind::CheckedRun => self.checked_run(cause)?,
            Kind::Call => self.place(Place::First, 0)?,
            Kind::Exit => unreachable!("body() returns at an exit"),
            Kind::Change if matches!(place, Place::OpenPage | Place::OnInit) => {
                return Err(Stop::Missing(Missing::ChangeOrSaveWithoutRow));
            }
            Kind::Change => self.value = CHANGED_BY_CODE,
            Kind::Save => self.save_by_code(place)?,
            Kind::Close => self.closing = true,
        }
        Ok(())
    }

    fn checked_run(&mut self, cause: Cause) -> Go {
        self.note(Event::Tries);
        if self.open && self.rule(Rule::CheckedRefused) {
            return Err(Stop::Error);
        }
        if self.depth == MAX_DEPTH {
            return Err(Stop::Missing(Missing::CallDepth));
        }
        self.depth += 1;
        let result = self.place(Place::CheckedCodeunit, 0);
        self.depth -= 1;
        match result {
            Ok(()) => {
                // Named also with nothing open: that this counts as a commit rests on it.
                if self.rule(Rule::CheckedCommits) {
                    self.commit();
                }
                self.seen(Effect::Commits, cause);
                self.note(Event::Ran);
            }
            Err(Stop::Error) => {
                if self.rule(Rule::CheckedRollsBack) {
                    self.roll_back();
                }
                self.note(Event::Failed);
            }
            missing => return missing,
        }
        Ok(())
    }

    // --- Writing a row of T ---

    fn save_by_code(&mut self, place: Place) -> Go {
        use Place::*;
        if matches!(place, OnInit | OpenPage | NewRecord | InsertRecord) {
            return Err(Stop::Missing(Missing::ChangeOrSaveWithoutRow));
        }
        self.note(Event::BeforeSave);
        let same = self.value == self.copy;
        if place == KeyValidate {
            let has_key = |rows: &Rows| rows.t.iter().any(|r| r.0 == self.key);
            // Measured with the first rename still open; not after a commit since then.
            if !has_key(&self.rows) || !same || has_key(&self.committed) {
                return Err(Stop::Missing(Missing::SaveInThisPlace));
            }
            if self.rule(Rule::KeySaveFails) {
                self.before_rename(self.key)?;
                return Err(Stop::Error);
            }
        }
        if !(same && self.rule(Rule::SaveUnchangedNothing)) {
            if !matches!(place, Action | ValueValidate) {
                return Err(Stop::Missing(Missing::SaveInThisPlace));
            }
            if self.rule(Rule::SaveChangedModifies) {
                self.store(Change::Modify)?;
            }
        }
        self.note(Event::AfterSave);
        Ok(())
    }

    /// The page's trigger, then the table's, with the write itself between the table trigger and the
    /// extension's after trigger.
    fn store(&mut self, change: Change) -> Go {
        use Place::*;
        let [page, before, ext_before, table, ext_after, after] = match change {
            Change::Insert => [
                InsertRecord,
                InsertBefore,
                InsertExtBefore,
                InsertTable,
                InsertExtAfter,
                InsertAfter,
            ],
            Change::Modify => [
                ModifyRecord,
                ModifyBefore,
                ModifyExtBefore,
                ModifyTable,
                ModifyExtAfter,
                ModifyAfter,
            ],
            Change::Delete => [
                DeleteRecord,
                DeleteBefore,
                DeleteExtBefore,
                DeleteTable,
                DeleteExtAfter,
                DeleteAfter,
            ],
        };
        let row = self.key;
        self.place(page, row)?;
        if change == Change::Delete {
            self.nothing_unsaved()?;
        }
        self.goes_on(Rule::PageTriggerShares);
        self.place(before, row)?;
        self.place(ext_before, row)?;
        let in_order = self.rule(Rule::RowWriteOrder);
        if !in_order {
            self.write_row(change);
        }
        self.place(table, row)?;
        if in_order {
            self.write_row(change);
        }
        self.place(ext_after, row)?;
        self.place(after, row)
    }

    fn write_row(&mut self, change: Change) {
        let (key, value) = (self.key, self.value);
        match change {
            Change::Insert => self.rows.t.push((key, value)),
            Change::Delete => self.rows.t.retain(|r| r.0 != key),
            Change::Modify => {
                for r in self.rows.t.iter_mut().filter(|r| r.0 == key) {
                    r.1 = value;
                }
            }
        }
        self.copy = value;
        self.wrote_t(match change {
            Change::Insert => "BC inserts the row",
            Change::Modify => "BC modifies the row",
            Change::Delete => "BC deletes the row",
        });
    }

    fn wrote_t(&mut self, how: &'static str) {
        self.opens(Cause::Row(how));
        self.seen(Effect::WritesT, Cause::Row(how));
    }

    // --- The page and its user ---

    fn whole_run(&mut self, steps: &[Step]) -> Go {
        if self.program.way.is_service() {
            // Whether a request opens the page first was not logged; those pages have no trigger for it.
            for &step in steps {
                self.note(Event::Step(step));
                self.service(step)?;
            }
            return Ok(());
        }
        self.place(Place::OnInit, 0)?;
        self.ends(Rule::InitCloses);
        self.place(Place::OpenPage, 0)?;
        self.ends(Rule::OpenPageCloses);
        if self.no_current() {
            for row in [-1, -2, -3, -1] {
                self.goes_on(Rule::RowsShareGroup);
                self.read_row(row)?;
            }
        } else {
            self.read(&[&[1, 2, 3, -1], &[1]], true)?;
        }
        for &step in steps {
            self.note(Event::Step(step));
            // Only the action was measured with a change of Rec still unsaved.
            if step != Step::Action {
                self.nothing_unsaved()?;
            }
            self.step(step)?;
            if self.closed {
                break;
            }
        }
        Ok(())
    }

    fn no_current(&self) -> bool {
        self.program.way == Way::NoCurrent
    }

    fn step(&mut self, step: Step) -> Go {
        match step {
            Step::Select if self.no_current() => {
                self.ends(Rule::ClickCloses);
                self.read_row(-2)
            }
            Step::DeleteOne if self.no_current() => self.delete_clicked(),
            Step::PasteOver | Step::PasteKeys | Step::PasteNew => self.paste(step),
            Step::ServiceRead
            | Step::ServiceInsert
            | Step::ServiceSnapshot
            | Step::ServiceHeader => self.service(step),
            Step::Select => self.read(&[&[-2, 2]], true),
            Step::Refresh => self.read_again(),
            Step::Action => self.action(),
            Step::TypeValue => self.type_value(),
            Step::TypeKey => self.type_key(),
            Step::NewRow => self.new_row(),
            Step::DeleteOne => self.delete(&[1]),
            Step::DeleteTwo => self.delete(&[1, 2]),
            Step::Close => self.close(),
        }
    }

    fn close(&mut self) -> Go {
        if self.no_current() {
            // The log of that page names only the closing, so nothing is said about OnQueryClosePage.
            self.goes_on(Rule::ReadOpenAtClose);
        } else {
            self.place(Place::QueryClose, 0)?;
            self.nothing_unsaved()?;
            self.goes_on(Rule::CloseShares);
        }
        self.place(Place::ClosePage, 0)?;
        self.nothing_unsaved()?;
        self.commit();
        self.closed = true;
        Ok(())
    }

    /// The action called CurrPage.Close and has ended.
    fn close_by_code(&mut self) -> Go {
        self.closing = false;
        let changed = self.value != self.copy;
        let row_code = self.has_code(Place::RowRead)
            || self.has_code(Place::CurrentRowRead)
            || self.has_code(Place::RowExpression);
        if row_code || (changed && self.open) {
            return Err(Stop::Missing(Missing::CloseInAction));
        }
        self.ends(Rule::CloseEndsAction);
        if changed && self.rule(Rule::CloseSavesChange) {
            self.store(Change::Modify)?;
            self.ends(Rule::CloseSaveCloses);
        }
        self.close()
    }

    fn action(&mut self) -> Go {
        let row = self.key;
        // Rec isn't loaded anew here: what an earlier read changed in it is still there (save-probe4 F3).
        self.place(Place::RowRead, row)?;
        self.goes_on(Rule::ActionSharesBefore);
        self.place(Place::Action, row)?;
        if self.closing {
            return self.close_by_code();
        }
        self.nothing_unsaved()?;
        self.goes_on(Rule::ActionSharesAfter);
        self.read_row(row)?;
        self.ends(Rule::ActionReadEnds);
        self.read_again()
    }

    /// The page reads its rows afresh and stays on the current one.
    fn read_again(&mut self) -> Go {
        if self.key == 2 {
            self.read(&[&[2, 3, -2, 1], &[-2, 2]], true)
        } else {
            self.read(&[&[1, 2, 3, -1], &[1]], false)
        }
    }

    /// Each inner list is one group; the last row read is the current one. A minus sign: this read of the
    /// row doesn't work out the source expressions. `measured` = a log shows, with writes, where the groups
    /// end. Without it only the order is known, and a write that stays open can't be judged.
    fn read(&mut self, groups: &[&[i32]], measured: bool) -> Go {
        for group in groups {
            for (i, &row) in group.iter().enumerate() {
                if i > 0 {
                    self.goes_on(Rule::RowsShareGroup);
                }
                self.read_row(row)?;
                if self.open && !measured {
                    return Err(Stop::Missing(Missing::FirstRowReread));
                }
            }
            self.ends(Rule::RowGroupEnds);
        }
        self.current_row_read(self.key)
    }

    fn read_row(&mut self, row: i32) -> Go {
        let expressions = row > 0;
        let row = row.abs();
        let stored = self.rows.t.iter().find(|r| r.0 == row);
        self.value = stored.map_or(0, |r| r.1);
        self.copy = self.value;
        self.key = row;
        self.place(Place::RowRead, row)?;
        if expressions {
            self.goes_on(Rule::ExpressionShares);
            self.place(Place::RowExpression, row)?;
        }
        Ok(())
    }

    fn current_row_read(&mut self, row: i32) -> Go {
        self.place(Place::CurrentRowRead, row)?;
        // The source expressions are worked out once more. Whether the trigger's own write is still open in
        // them was not logged, so with one open they are left out here.
        if self.open {
            if self.has_code(Place::RowExpression) {
                return Err(Stop::Missing(Missing::ExpressionAfterCurrentRow));
            }
            self.ends(Rule::CurrentRowCloses);
            return Ok(());
        }
        self.place(Place::RowExpression, row)?;
        self.ends(Rule::ExpressionRerunCloses);
        Ok(())
    }

    fn type_value(&mut self) -> Go {
        self.no_other_row_read_code()?;
        if self.no_current() {
            self.ends(Rule::EditCloses);
        }
        self.value_field()?;
        self.ends(Rule::ValidateCloses);
        // Code in OnValidate may have saved the typed value already.
        if self.value != self.copy {
            self.store(Change::Modify)?;
            self.ends(Rule::SaveCloses);
        }
        if self.no_current() {
            return self.read_row(-3);
        }
        self.read(&[&[-2, 2]], true)
    }

    /// The new value goes through the table field's validation, then the control's.
    fn value_field(&mut self) -> Go {
        self.value = TYPED;
        for place in [Place::ValueBefore, Place::ValueTable, Place::ValueAfter] {
            self.place(place, self.key)?;
            self.goes_on(Rule::ValueFieldShares);
        }
        self.place(Place::ValueValidate, self.key)
    }

    /// The table field's own validation, before anything is stored.
    fn key_field(&mut self, key: i32) -> Go {
        for place in [Place::KeyBefore, Place::KeyTable, Place::KeyAfter] {
            self.place(place, key)?;
            self.goes_on(Rule::KeyFieldShares);
        }
        Ok(())
    }

    fn before_rename(&mut self, row: i32) -> Go {
        self.place(Place::RenameBefore, row)?;
        self.place(Place::RenameExtBefore, row)?;
        self.place(Place::RenameTable, row)
    }

    fn type_key(&mut self) -> Go {
        self.no_row_read_acted()?;
        self.new_key(NEW_KEY)
    }

    /// The current row gets another key.
    fn new_key(&mut self, key: i32) -> Go {
        self.key_field(key)?;
        if self.rule(Rule::KeyRenames) {
            let old = self.key;
            self.before_rename(old)?;
            for r in self.rows.t.iter_mut().filter(|r| r.0 == old) {
                r.0 = key;
            }
            self.wrote_t("BC renames the row");
            self.key = key;
            self.place(Place::RenameExtAfter, key)?;
            self.place(Place::RenameAfter, key)?;
        }
        self.goes_on(Rule::KeyValidateShares);
        self.place(Place::KeyValidate, self.key)?;
        self.nothing_unsaved()?;
        self.ends(Rule::KeyCloses);
        Ok(())
    }

    fn new_row(&mut self) -> Go {
        self.no_row_read_acted()?;
        (self.key, self.value, self.copy) = (0, 0, 0);
        self.place(Place::NewRecord, 0)?;
        // H5 shows the write closed at the insert, not where between the two it closes.
        if self.open {
            let between = [
                Place::CurrentRowRead,
                Place::KeyBefore,
                Place::KeyTable,
                Place::KeyAfter,
                Place::KeyValidate,
            ];
            if between.into_iter().any(|p| self.has_code(p)) {
                return Err(Stop::Missing(Missing::NewRecordThenRowRead));
            }
            self.ends(Rule::NewRecordCloses);
        } else {
            self.place(Place::CurrentRowRead, 0)?;
            self.ends(Rule::CurrentRowCloses);
            self.key_field(NEW_KEY)?;
            let value = self.value;
            self.place(Place::KeyValidate, NEW_KEY)?;
            if self.value != value {
                return Err(Stop::Missing(Missing::UnsavedChange));
            }
            self.ends(Rule::NewKeyCloses);
        }
        self.key = NEW_KEY;
        self.store(Change::Insert)?;
        self.commit();
        Ok(())
    }

    fn delete(&mut self, rows: &[i32]) -> Go {
        self.no_row_read_acted()?;
        for (i, &row) in rows.iter().enumerate() {
            if i > 0 {
                self.goes_on(Rule::TwoDeletesShare);
            }
            self.key = row;
            self.store(Change::Delete)?;
        }
        self.commit();
        Ok(())
    }

    /// Without OnAfterGetCurrRecord: the clicked row is read once more and then deleted.
    fn delete_clicked(&mut self) -> Go {
        self.goes_on(Rule::DeleteReadsRow);
        self.read_row(-self.key)?;
        self.goes_on(Rule::DeleteReadsRow);
        self.store(Change::Delete)?;
        self.ends(Rule::DeleteCloses);
        self.read_row(-3)
    }

    /// Two lines with a key and a value each. The programs that paste have no code in the row reads: the
    /// probe's page logged none.
    fn paste(&mut self, what: Step) -> Go {
        for row in [1, 2] {
            // Before the first row nothing is open, and this decides nothing.
            self.ends(Rule::PasteRowCloses);
            if what == Step::PasteNew {
                (self.key, self.value, self.copy) = (10 + row, 0, 0);
                self.key_field(self.key)?;
                self.place(Place::KeyValidate, self.key)?;
                if self.open {
                    return Err(Stop::Missing(Missing::PasteNewKeyWrite));
                }
                self.value_field()?;
                self.ends(Rule::PasteNewCloses);
                self.store(Change::Insert)?;
                continue;
            }
            self.read_row(-row)?;
            if what == Step::PasteKeys {
                self.new_key(row - 3)?;
            }
            self.value_field()?;
            self.ends(Rule::ValidateCloses);
            self.store(Change::Modify)?;
        }
        self.commit();
        Ok(())
    }

    /// What a web service does. The programs change no value by code, so nothing stays unsaved.
    fn service(&mut self, what: Step) -> Go {
        if what == Step::ServiceRead {
            let shares = if self.program.way == Way::ServiceCard {
                Rule::ServiceCardRowsShare
            } else {
                Rule::ServiceRowsShare
            };
            for row in [-1, -2, -3] {
                self.goes_on(shares);
                self.read_row(row)?;
            }
        } else {
            if what == Step::ServiceHeader {
                // The header stands in a table of its own, which no question is about.
                self.opens(Cause::Row("BC inserts the header"));
            }
            for key in [11, 12] {
                match what {
                    Step::ServiceHeader if key == 11 => self.goes_on(Rule::HeaderOpenAtLine),
                    Step::ServiceHeader => self.goes_on(Rule::LinesShare),
                    Step::ServiceSnapshot => self.goes_on(Rule::SnapshotShares),
                    _ => self.ends(Rule::ServiceInsertCloses),
                }
                (self.key, self.value, self.copy) = (key, 0, 0);
                self.store(Change::Insert)?;
            }
        }
        self.commit();
        Ok(())
    }

    fn nothing_unsaved(&self) -> Go {
        if self.value == self.copy {
            return Ok(());
        }
        Err(Stop::Missing(Missing::UnsavedChange))
    }

    fn has_code(&self, place: Place) -> bool {
        self.program.at(place).next().is_some()
    }

    fn no_row_read_acted(&self) -> Go {
        if self.row_read_wrote {
            return Err(Stop::Missing(Missing::EditAfterRowRead));
        }
        self.no_other_row_read_code()
    }

    /// Before a typed value, a write in OnAfterGetRecord doesn't matter (client-round-2 part 2, D2): the edit
    /// reads no row first and starts with nothing open.
    fn no_other_row_read_code(&self) -> Go {
        if !self.row_read_acted && !self.has_code(Place::RowExpression) {
            return Ok(());
        }
        Err(Stop::Missing(Missing::EditAfterRowRead))
    }
}
