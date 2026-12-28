//! The probes' own cases, rebuilt in the small language. The interpreter must print the line BC's log has.
//! The log lines are copied as they stand; only the parts named in `ignore` have no place in the language.
//! `[W]` = a write is open at that point, `[-]` = none.

use crate::interpret::{End, Event, Outcome, Step, run};
use crate::program::{Kind, Place, Program, Way};
use crate::rules::Rule;
use std::collections::BTreeSet;

/// What a probe called things. What it did not log has no name here and is not printed.
#[derive(Clone, Copy)]
struct Names {
    /// `{k}` stands for the row's key.
    enter: &'static [(Place, &'static str)],
    leave: &'static [(Place, &'static str)],
    wrote: &'static [(Place, &'static str)],
    committed: &'static [(Place, &'static str)],
    /// The words before and after a checked run, and whether `[W]`/`[-]` stands before them.
    run: Option<(&'static str, &'static str, bool)>,
    saves: bool,
    way: Way,
    ignore: &'static [&'static str],
}

const SILENT: Names = Names {
    enter: &[],
    leave: &[],
    wrote: &[],
    committed: &[],
    run: None,
    saves: false,
    way: Way::Usual,
    ignore: &["start"],
};

const ROW_TRIGGER: Names = Names {
    enter: &[
        (Place::OpenPage, "Lo0"),
        (Place::RowRead, "Lr{k}"),
        (Place::CurrentRowRead, "Lc{k}"),
        (Place::Action, "action"),
        (Place::ClosePage, "close"),
    ],
    wrote: &[
        (Place::OpenPage, "wrote"),
        (Place::RowRead, "wrote"),
        (Place::CurrentRowRead, "wrote"),
    ],
    run: Some(("tries", "ALLOWED", true)),
    ..SILENT
};

const ACTION_WRITE: Names = Names {
    enter: &[
        (Place::RowRead, "Lr{k}"),
        (Place::CurrentRowRead, "Lc{k}"),
        (Place::Action, "action"),
        (Place::ClosePage, "close"),
    ],
    leave: &[(Place::Action, "action ends")],
    wrote: &[(Place::Action, "action wrote")],
    ..ROW_TRIGGER
};

/// K0 ends in the action, so its log has no "action ends".
const ACTION_WRITE_K0: Names = Names {
    leave: &[],
    ..ACTION_WRITE
};

const USER_CHANGE: Names = Names {
    enter: &[
        (Place::InsertRecord, "page"),
        (Place::InsertBefore, "before event"),
        (Place::InsertExtBefore, "ext OnBefore"),
        (Place::InsertTable, "table"),
        (Place::InsertExtAfter, "ext OnAfter"),
        (Place::InsertAfter, "after event"),
        (Place::ModifyRecord, "page"),
        (Place::ModifyBefore, "before event"),
        (Place::ModifyExtBefore, "ext OnBefore"),
        (Place::ModifyTable, "table"),
        (Place::ModifyExtAfter, "ext OnAfter"),
        (Place::ModifyAfter, "after event"),
        (Place::DeleteRecord, "page"),
        (Place::DeleteBefore, "before event"),
        (Place::DeleteExtBefore, "ext OnBefore"),
        (Place::DeleteTable, "table"),
        (Place::DeleteExtAfter, "ext OnAfter"),
        (Place::DeleteAfter, "after event"),
    ],
    wrote: &[
        (Place::ModifyRecord, "page trigger wrote"),
        (Place::DeleteRecord, "page trigger wrote"),
    ],
    run: Some(("TRIES", "RAN", false)),
    ..SILENT
};

const TWO_DELETES: Names = Names {
    enter: &[
        (Place::DeleteRecord, "page OnDeleteRecord #{k}"),
        (Place::DeleteBefore, "before event #{k}"),
        (Place::DeleteTable, "table #{k}"),
        (Place::DeleteExtAfter, "ext OnAfter #{k}"),
        (Place::DeleteAfter, "after event #{k}"),
    ],
    ..SILENT
};

const SAVE_BY_CODE: Names = Names {
    enter: &[
        (Place::ModifyRecord, "page OnModifyRecord"),
        (Place::ModifyTable, "table OnModify"),
        (Place::ModifyAfter, "event: modified"),
        (Place::RenameTable, "table OnRename {k} to 201"),
        (Place::RenameAfter, "event: renamed, RunTrigger Yes"),
    ],
    saves: true,
    ..SILENT
};

/// In C1 the key control's OnValidate starts by logging "before SaveRecord".
const KEY_CONTROL: Names = Names {
    enter: &[
        (Place::RenameTable, "table OnRename {k} to 201"),
        (Place::RenameAfter, "event: renamed, RunTrigger Yes"),
        (Place::KeyValidate, "before SaveRecord"),
    ],
    saves: false,
    ..SAVE_BY_CODE
};

const USER_LIST: Names = Names {
    enter: &[
        (Place::RowRead, "page OnAfterGetRecord {k}"),
        (Place::CurrentRowRead, "page OnAfterGetCurrRecord {k}"),
        (Place::ValueValidate, "control V OnValidate"),
        (Place::ModifyRecord, "page OnModifyRecord"),
        (Place::ModifyBefore, "event OnBeforeModify"),
        (Place::ModifyExtBefore, "ext OnBeforeModify"),
        (Place::ModifyTable, "table OnModify"),
        (Place::ModifyExtAfter, "ext OnAfterModify"),
        (Place::ModifyAfter, "event OnAfterModify"),
        (Place::NewRecord, "page OnNewRecord"),
        (Place::InsertRecord, "page OnInsertRecord"),
        (Place::InsertBefore, "event OnBeforeInsert"),
        (Place::InsertExtBefore, "ext OnBeforeInsert"),
        (Place::InsertTable, "table OnInsert"),
        (Place::InsertExtAfter, "ext OnAfterInsert"),
        (Place::InsertAfter, "event OnAfterInsert"),
    ],
    wrote: &[
        (
            Place::ValueValidate,
            "control V OnValidate after its own write",
        ),
        (Place::NewRecord, "page OnNewRecord after its own write"),
    ],
    // The extension's plain OnInsert/OnModify and the page extension are not in the language.
    ignore: &[
        "ext OnInsert",
        "ext OnModify",
        "page ext OnModifyRecord",
        "page event OnModifyRecordEvent",
    ],
    ..SILENT
};

/// The same words without row reads, for a page that did not log them.
const USER_CARD: Names = Names {
    enter: &[
        (Place::ModifyRecord, "page OnModifyRecord"),
        (Place::ModifyBefore, "event OnBeforeModify"),
        (Place::ModifyExtBefore, "ext OnBeforeModify"),
        (Place::ModifyTable, "table OnModify"),
        (Place::ModifyExtAfter, "ext OnAfterModify"),
        (Place::ModifyAfter, "event OnAfterModify"),
        (Place::NewRecord, "page OnNewRecord"),
        (Place::InsertRecord, "page OnInsertRecord"),
        (Place::InsertBefore, "event OnBeforeInsert"),
        (Place::InsertExtBefore, "ext OnBeforeInsert"),
        (Place::InsertTable, "table OnInsert"),
        (Place::InsertExtAfter, "ext OnAfterInsert"),
        (Place::InsertAfter, "event OnAfterInsert"),
    ],
    saves: true,
    ..USER_LIST
};

const CLOSING: Names = Names {
    enter: &[
        (Place::ModifyRecord, "OnModifyRecord"),
        (Place::QueryClose, "OnQueryClosePage"),
        (Place::ClosePage, "OnClosePage"),
    ],
    wrote: &[
        (Place::Action, "before Close"),
        (Place::QueryClose, "OnQueryClosePage wrote"),
    ],
    ignore: &["after Close", "part OnQueryClosePage", "part OnClosePage"],
    ..SILENT
};

const RUNNER_INSERT: Names = Names {
    enter: &[
        (Place::InsertRecord, "P.OnInsertRecord"),
        (Place::InsertBefore, "before event"),
        (Place::InsertTable, "T.OnInsert"),
        (Place::InsertAfter, "after event"),
    ],
    wrote: &[(Place::InsertRecord, "P.OnInsertRecord after its write")],
    committed: &[(Place::InsertTable, "T.OnInsert after Commit")],
    ..SILENT
};

/// Our three rows against the 49 on the probe's screen: the log's reads of the others are cut as `...`.
const LONG_LIST: Names = Names {
    enter: &[
        (Place::OnInit, "OnInit 0"),
        (Place::OpenPage, "OnOpenPage 0"),
        (Place::RowRead, "get {k}"),
        (Place::RowExpression, "expr {k}"),
        (Place::CurrentRowRead, "current {k}"),
        (Place::Action, "action"),
        (Place::ClosePage, "close"),
    ],
    wrote: &[
        (Place::OnInit, "WROTE"),
        (Place::OpenPage, "WROTE"),
        (Place::RowRead, "WROTE"),
        (Place::RowExpression, "WROTE"),
    ],
    ..SILENT
};

const TYPED_KEY: Names = Names {
    enter: &[
        (Place::RowRead, "get {k}"),
        (Place::CurrentRowRead, "current {k}"),
        (Place::KeyBefore, "event before key validate 201"),
        (Place::KeyTable, "table key OnValidate 201"),
        (Place::KeyAfter, "event after key validate 201"),
        (Place::RenameBefore, "event before rename 201"),
        (Place::RenameExtBefore, "ext OnBeforeRename 201"),
        (Place::RenameTable, "table OnRename 201"),
        (Place::RenameExtAfter, "ext OnAfterRename 201"),
        (Place::RenameAfter, "event after rename 201"),
        (Place::KeyValidate, "control key OnValidate 201"),
        (Place::ValueTable, "table value OnValidate 201"),
        (Place::ValueValidate, "control value OnValidate 201"),
        (Place::ModifyRecord, "page OnModifyRecord 201"),
        (Place::ModifyBefore, "event before modify 201"),
        (Place::ModifyTable, "table OnModify 201"),
        (Place::ModifyAfter, "event after modify 201"),
        (Place::ClosePage, "close"),
    ],
    wrote: &[(Place::KeyTable, "WROTE")],
    // The extension's plain OnRename is not in the language.
    ignore: &["ext OnRename 201"],
    ..SILENT
};

const NEW_ROW: Names = Names {
    enter: &[
        (Place::NewRecord, "page OnNewRecord 0"),
        (Place::CurrentRowRead, "current {k}"),
        (Place::KeyBefore, "event before key validate 301"),
        (Place::KeyTable, "table key OnValidate 301"),
        (Place::KeyAfter, "event after key validate 301"),
        (Place::KeyValidate, "control key OnValidate 301"),
        (Place::InsertRecord, "page OnInsertRecord 301"),
        (Place::InsertBefore, "event before insert 301"),
        (Place::InsertTable, "table OnInsert 301"),
        (Place::InsertAfter, "event after insert 301"),
    ],
    wrote: &[(Place::KeyTable, "WROTE")],
    ..SILENT
};

/// `{n}` is the new key that P2 pastes over row `{k}`.
const PASTE: Names = Names {
    enter: &[
        (Place::KeyTable, "table key OnValidate {k}"),
        (Place::RenameBefore, "event before rename {n}"),
        (Place::RenameTable, "table OnRename {n}"),
        (Place::RenameAfter, "event after rename {k}"),
        (Place::KeyValidate, "control key OnValidate {k}"),
        (Place::ValueBefore, "event before value validate {k}"),
        (Place::ValueTable, "table value OnValidate {k}"),
        (Place::ValueAfter, "event after value validate {k}"),
        (Place::ValueValidate, "control value OnValidate {k}"),
        (Place::ModifyRecord, "page OnModifyRecord {k}"),
        (Place::ModifyBefore, "event before modify {k}"),
        (Place::ModifyTable, "table OnModify {k}"),
        (Place::ModifyAfter, "event after modify {k}"),
        (Place::InsertRecord, "page OnInsertRecord {k}"),
        (Place::InsertBefore, "event before insert {k}"),
        (Place::InsertTable, "table OnInsert {k}"),
        (Place::InsertAfter, "event after insert {k}"),
        (Place::DeleteRecord, "page OnDeleteRecord {k}"),
        (Place::DeleteBefore, "event before delete {k}"),
        (Place::DeleteTable, "table OnDelete {k}"),
        (Place::DeleteAfter, "event after delete {k}"),
        (Place::ClosePage, "close"),
    ],
    wrote: &[
        (Place::ValueValidate, "WROTE"),
        (Place::ValueTable, "WROTE"),
    ],
    ..SILENT
};

const NO_CURRENT: Names = Names {
    enter: &[
        (Place::RowRead, "get {k}"),
        (Place::ValueBefore, "event before value validate {k}"),
        (Place::ValueTable, "table value OnValidate {k}"),
        (Place::ValueAfter, "event after value validate {k}"),
        (Place::ValueValidate, "control value OnValidate {k}"),
        (Place::ModifyRecord, "page OnModifyRecord {k}"),
        (Place::ModifyBefore, "event before modify {k}"),
        (Place::ModifyTable, "table OnModify {k}"),
        (Place::ModifyAfter, "event after modify {k}"),
        (Place::DeleteRecord, "page OnDeleteRecord {k}"),
        (Place::DeleteBefore, "event before delete {k}"),
        (Place::DeleteTable, "table OnDelete {k}"),
        (Place::DeleteAfter, "event after delete {k}"),
        (Place::ClosePage, "close"),
    ],
    wrote: &[
        (Place::RowRead, "WROTE"),
        (Place::ValueBefore, "WROTE"),
        (Place::ValueTable, "WROTE"),
        (Place::ValueAfter, "WROTE"),
    ],
    way: Way::NoCurrent,
    ..SILENT
};

/// The web service probes write no log: each row's own fields say whether a write was open. The replays'
/// lines are made from those fields, in the order the triggers run: `[W] pageEnd` = `pageEnd` is true.
const SERVICE_READ: Names = Names {
    enter: &[(Place::RowRead, "OpenBefore {k}")],
    leave: &[(Place::RowRead, "OpenAfter")],
    way: Way::ServiceRead,
    ..SILENT
};

const SERVICE_CARD: Names = Names {
    way: Way::ServiceCard,
    ..SERVICE_READ
};

const SERVICE_INSERT: Names = Names {
    enter: &[
        (Place::InsertRecord, "pageStart"),
        (Place::InsertTable, "tableStart"),
    ],
    leave: &[
        (Place::InsertRecord, "pageEnd"),
        (Place::InsertTable, "tableEnd"),
    ],
    way: Way::ServiceInsert,
    ..SILENT
};

const SERVICE_HEADER: Names = Names {
    way: Way::ServiceHeader,
    ..SERVICE_INSERT
};

pub struct Replay {
    /// How and when it was measured, then the case: its letter in that measurement, or in words.
    pub name: &'static str,
    program: &'static [(Place, Kind)],
    steps: &'static [Step],
    names: Names,
    /// Print only from the first user step on: the log starts there, or the opening is another page's.
    skip_opening: bool,
    log: &'static str,
}

const REPLAYS: &[Replay] = &[
    Replay {
        name: "web client 2026-12-26, row triggers: K3",
        program: &[
            (Place::OpenPage, Kind::Write),
            (Place::RowRead, Kind::CheckedRun),
        ],
        steps: &[Step::Select, Step::Refresh, Step::Action, Step::Close],
        names: ROW_TRIGGER,
        skip_opening: false,
        log: "[-] start > [-] Lo0 > [W] wrote > [-] Lr1 > [-] tries > [-] ALLOWED > [-] Lr2 > [-] tries > [-] ALLOWED > [-] Lr3 > [-] tries > [-] ALLOWED > [-] Lr1 > [-] tries > [-] ALLOWED > [-] Lr1 > [-] tries > [-] ALLOWED > [-] Lc1 > [-] Lr2 > [-] tries > [-] ALLOWED > [-] Lr2 > [-] tries > [-] ALLOWED > [-] Lc2 > [-] Lr2 > [-] tries > [-] ALLOWED > [-] Lr3 > [-] tries > [-] ALLOWED > [-] Lr2 > [-] tries > [-] ALLOWED > [-] Lr1 > [-] tries > [-] ALLOWED > [-] Lr2 > [-] tries > [-] ALLOWED > [-] Lr2 > [-] tries > [-] ALLOWED > [-] Lc2 > [-] Lr2 > [-] tries > [-] ALLOWED > [-] action > [-] Lr2 > [-] tries > [-] ALLOWED > [-] Lr2 > [-] tries > [-] ALLOWED > [-] Lr3 > [-] tries > [-] ALLOWED > [-] Lr2 > [-] tries > [-] ALLOWED > [-] Lr1 > [-] tries > [-] ALLOWED > [-] Lr2 > [-] tries > [-] ALLOWED > [-] Lr2 > [-] tries > [-] ALLOWED > [-] Lc2 > [-] close >",
    },
    Replay {
        name: "web client 2026-12-26, row triggers: L1",
        program: &[(Place::RowRead, Kind::Write)],
        steps: &[Step::Select, Step::Refresh, Step::Action, Step::Close],
        names: ROW_TRIGGER,
        skip_opening: false,
        log: "[-] start > [-] Lo0 > [-] Lr1 > [W] wrote > [W] Lr2 > [W] wrote > [W] Lr3 > [W] wrote > [W] Lr1 > [W] wrote > [-] Lr1 > [W] wrote > [-] Lc1 > [-] Lr2 > [W] wrote > [W] Lr2 > [W] wrote > [-] Lc2 > [-] Lr2 > [W] wrote > [W] Lr3 > [W] wrote > [W] Lr2 > [W] wrote > [W] Lr1 > [W] wrote > [-] Lr2 > [W] wrote > [W] Lr2 > [W] wrote > [-] Lc2 > [-] Lr2 > [W] wrote > [W] action > [W] Lr2 > [W] wrote > [-] Lr2 > [W] wrote > [W] Lr3 > [W] wrote > [W] Lr2 > [W] wrote > [W] Lr1 > [W] wrote > [-] Lr2 > [W] wrote > [W] Lr2 > [W] wrote > [-] Lc2 > [-] close >",
    },
    Replay {
        name: "web client 2026-12-26, row triggers: L3",
        program: &[
            (Place::CurrentRowRead, Kind::CheckedRun),
            (Place::CurrentRowRead, Kind::Write),
        ],
        steps: &[Step::Select, Step::Refresh, Step::Action, Step::Close],
        names: ROW_TRIGGER,
        skip_opening: false,
        log: "[-] start > [-] Lo0 > [-] Lr1 > [-] Lr2 > [-] Lr3 > [-] Lr1 > [-] Lr1 > [-] Lc1 > [-] tries > [-] ALLOWED > [W] wrote > [-] Lr2 > [-] Lr2 > [-] Lc2 > [-] tries > [-] ALLOWED > [W] wrote > [-] Lr2 > [-] Lr3 > [-] Lr2 > [-] Lr1 > [-] Lr2 > [-] Lr2 > [-] Lc2 > [-] tries > [-] ALLOWED > [W] wrote > [-] Lr2 > [-] action > [-] Lr2 > [-] Lr2 > [-] Lr3 > [-] Lr2 > [-] Lr1 > [-] Lr2 > [-] Lr2 > [-] Lc2 > [-] tries > [-] ALLOWED > [W] wrote > [-] close >",
    },
    Replay {
        name: "web client 2026-12-26, row triggers: L4",
        program: &[
            (Place::RowRead, Kind::CheckedRun),
            (Place::RowRead, Kind::Write),
        ],
        steps: &[],
        names: ROW_TRIGGER,
        skip_opening: false,
        log: "[-] start > [-] Lo0 > [-] Lr1 > [-] tries > [-] ALLOWED > [W] wrote > [W] Lr2 > [W] tries >",
    },
    // After the refusal the probe's page is read again; here an error ends the run.
    Replay {
        name: "web client 2026-12-26, an action's write: K0, up to the error",
        program: &[
            (Place::Action, Kind::Write),
            (Place::Action, Kind::CheckedRun),
        ],
        steps: &[Step::Action],
        names: ACTION_WRITE_K0,
        skip_opening: false,
        log: "[-] start > [-] Lr1 > [-] Lr2 > [-] Lr3 > [-] Lr1 > [-] Lr1 > [-] Lc1 > [-] Lr1 > [-] action > [W] action wrote > [W] tries >",
    },
    Replay {
        name: "web client 2026-12-26, an action's write: L1, up to the error",
        program: &[
            (Place::RowRead, Kind::CheckedRun),
            (Place::Action, Kind::Write),
        ],
        steps: &[Step::Action],
        names: ACTION_WRITE,
        skip_opening: false,
        log: "[-] start > [-] Lr1 > [-] tries > [-] ALLOWED > [-] Lr2 > [-] tries > [-] ALLOWED > [-] Lr3 > [-] tries > [-] ALLOWED > [-] Lr1 > [-] tries > [-] ALLOWED > [-] Lr1 > [-] tries > [-] ALLOWED > [-] Lc1 > [-] Lr1 > [-] tries > [-] ALLOWED > [-] action > [W] action wrote > [W] action ends > [W] Lr1 > [W] tries >",
    },
    Replay {
        name: "web client 2026-12-26, an action's write: L3",
        program: &[
            (Place::RowRead, Kind::CheckedRun),
            (Place::Action, Kind::Write),
            (Place::Action, Kind::Commit),
        ],
        steps: &[Step::Action, Step::Select, Step::Close],
        names: ACTION_WRITE,
        skip_opening: false,
        log: "[-] start > [-] Lr1 > [-] tries > [-] ALLOWED > [-] Lr2 > [-] tries > [-] ALLOWED > [-] Lr3 > [-] tries > [-] ALLOWED > [-] Lr1 > [-] tries > [-] ALLOWED > [-] Lr1 > [-] tries > [-] ALLOWED > [-] Lc1 > [-] Lr1 > [-] tries > [-] ALLOWED > [-] action > [W] action wrote > [-] action ends > [-] Lr1 > [-] tries > [-] ALLOWED > [-] Lr1 > [-] tries > [-] ALLOWED > [-] Lr2 > [-] tries > [-] ALLOWED > [-] Lr3 > [-] tries > [-] ALLOWED > [-] Lr1 > [-] tries > [-] ALLOWED > [-] Lr1 > [-] tries > [-] ALLOWED > [-] Lc1 > [-] Lr2 > [-] tries > [-] ALLOWED > [-] Lr2 > [-] tries > [-] ALLOWED > [-] Lc2 > [-] close >",
    },
    Replay {
        name: "web client 2026-12-26, an action's write: L4",
        program: &[
            (Place::CurrentRowRead, Kind::CheckedRun),
            (Place::Action, Kind::Write),
        ],
        steps: &[Step::Action, Step::Select, Step::Close],
        names: ACTION_WRITE,
        skip_opening: false,
        log: "[-] start > [-] Lr1 > [-] Lr2 > [-] Lr3 > [-] Lr1 > [-] Lr1 > [-] Lc1 > [-] tries > [-] ALLOWED > [-] Lr1 > [-] action > [W] action wrote > [W] action ends > [W] Lr1 > [-] Lr1 > [-] Lr2 > [-] Lr3 > [-] Lr1 > [-] Lr1 > [-] Lc1 > [-] tries > [-] ALLOWED > [-] Lr2 > [-] Lr2 > [-] Lc2 > [-] tries > [-] ALLOWED > [-] close >",
    },
    Replay {
        name: "web client 2026-12-26, a checked run in a trigger: U1",
        program: &[(Place::ModifyTable, Kind::CheckedRun)],
        steps: &[Step::TypeValue],
        names: USER_CHANGE,
        skip_opening: true,
        log: "[-] page > [-] before event > [-] ext OnBefore > [-] table > TRIES > RAN > [W] ext OnAfter > [W] after event >",
    },
    Replay {
        name: "web client 2026-12-26, a checked run in a trigger: U2",
        program: &[
            (Place::ModifyRecord, Kind::Write),
            (Place::ModifyTable, Kind::CheckedRun),
        ],
        steps: &[Step::TypeValue],
        names: USER_CHANGE,
        skip_opening: true,
        log: "[-] page > [W] page trigger wrote > [W] before event > [W] ext OnBefore > [W] table > TRIES >",
    },
    Replay {
        name: "web client 2026-12-26, a checked run in a trigger: U3",
        program: &[
            (Place::InsertRecord, Kind::Write),
            (Place::InsertTable, Kind::CheckedRun),
        ],
        steps: &[Step::NewRow],
        names: Names {
            wrote: &[(Place::InsertRecord, "page trigger wrote")],
            ..USER_CHANGE
        },
        skip_opening: true,
        log: "[-] page > [W] page trigger wrote > [W] before event > [W] ext OnBefore > [W] table > TRIES >",
    },
    Replay {
        name: "web client 2026-12-26, a checked run in a trigger: U4",
        program: &[(Place::InsertExtAfter, Kind::CheckedRun)],
        steps: &[Step::NewRow],
        names: USER_CHANGE,
        skip_opening: true,
        log: "[-] page > [-] before event > [-] ext OnBefore > [-] table > [W] ext OnAfter > TRIES >",
    },
    Replay {
        name: "web client 2026-12-26, a checked run in a trigger: U6",
        program: &[
            (Place::DeleteRecord, Kind::Write),
            (Place::DeleteTable, Kind::CheckedRun),
        ],
        steps: &[Step::DeleteOne],
        names: USER_CHANGE,
        skip_opening: true,
        log: "[-] page > [W] page trigger wrote > [W] before event > [W] ext OnBefore > [W] table > TRIES >",
    },
    Replay {
        name: "web client 2026-12-26, a checked run in a trigger: U7",
        program: &[(Place::DeleteExtAfter, Kind::CheckedRun)],
        steps: &[Step::DeleteOne],
        names: USER_CHANGE,
        skip_opening: true,
        log: "[-] page > [-] before event > [-] ext OnBefore > [-] table > [W] ext OnAfter > TRIES >",
    },
    Replay {
        name: "web client 2026-12-26, two rows deleted: D1",
        program: &[],
        steps: &[Step::DeleteTwo],
        names: TWO_DELETES,
        skip_opening: true,
        log: "[-] page OnDeleteRecord #1 > [-] before event #1 > [-] table #1 > [W] ext OnAfter #1 > [W] after event #1 > [W] page OnDeleteRecord #2 > [W] before event #2 > [W] table #2 > [W] ext OnAfter #2 > [W] after event #2 >",
    },
    Replay {
        name: "web client 2026-12-26, a save by code: D1",
        program: &[(Place::Action, Kind::Change), (Place::Action, Kind::Save)],
        steps: &[Step::Action],
        names: SAVE_BY_CODE,
        skip_opening: true,
        log: "[-] before SaveRecord (page 1=11/0; database 1=10/0 2=20/0 3=30/0 4=40/0) > [-] page OnModifyRecord > [-] table OnModify > [W] event: modified > [W] after SaveRecord (page 1=11/0; database 1=11/0 2=20/0 3=30/0 4=40/0) >",
    },
    Replay {
        name: "web client 2026-12-26, a save by code: B1",
        program: &[(Place::Action, Kind::Save)],
        steps: &[Step::Action],
        names: SAVE_BY_CODE,
        skip_opening: true,
        log: "[-] before SaveRecord (page 1=10/0; database 1=10/0 2=20/0 3=30/0 4=40/0) > [-] after SaveRecord (page 1=10/0; database 1=10/0 2=20/0 3=30/0 4=40/0) >",
    },
    Replay {
        name: "web client 2026-12-26, a save by code: F1",
        program: &[(Place::RowRead, Kind::Change), (Place::Action, Kind::Save)],
        steps: &[Step::Action],
        names: SAVE_BY_CODE,
        skip_opening: true,
        log: "[-] before SaveRecord (page 1=10/7; database 1=10/0 2=20/0 3=30/0 4=40/0) > [-] page OnModifyRecord > [-] table OnModify > [W] event: modified > [W] after SaveRecord (page 1=10/7; database 1=10/7 2=20/0 3=30/0 4=40/0) >",
    },
    Replay {
        name: "web client 2026-12-26, a save by code: F3",
        program: &[
            (Place::CurrentRowRead, Kind::Change),
            (Place::Action, Kind::Save),
        ],
        steps: &[Step::Action],
        names: SAVE_BY_CODE,
        skip_opening: true,
        log: "[-] before SaveRecord (page 1=10/8; database 1=10/0 2=20/0 3=30/0 4=40/0) > [-] page OnModifyRecord > [-] table OnModify > [W] event: modified > [W] after SaveRecord (page 1=10/8; database 1=10/8 2=20/0 3=30/0 4=40/0) >",
    },
    // The user typed the key, then a value whose OnValidate saves.
    Replay {
        name: "web client 2026-12-26, a save by code: C3",
        program: &[(Place::ValueValidate, Kind::Save)],
        steps: &[Step::TypeKey, Step::TypeValue],
        names: SAVE_BY_CODE,
        skip_opening: true,
        log: "[-] table OnRename 1 to 201 > [W] event: renamed, RunTrigger Yes > [-] before SaveRecord (page 201=9/0; database 2=20/0 3=30/0 4=40/0 201=10/0) > [-] page OnModifyRecord > [-] table OnModify > [W] event: modified > [W] after SaveRecord (page 201=9/0; database 2=20/0 3=30/0 4=40/0 201=9/0) >",
    },
    // The save inside this OnValidate, where the log ends, is left out.
    Replay {
        name: "web client 2026-12-26, a save by code: C1, up to the save",
        program: &[],
        steps: &[Step::TypeKey],
        names: KEY_CONTROL,
        skip_opening: true,
        log: "[-] table OnRename 1 to 201 > [W] event: renamed, RunTrigger Yes > [W] before SaveRecord (page 201=10/0; database 2=20/0 3=30/0 4=40/0 201=10/0) >",
    },
    Replay {
        name: "web client 2026-12-26, all triggers of a save: G1",
        program: &[(Place::Action, Kind::Change), (Place::Action, Kind::Save)],
        steps: &[Step::Action],
        names: USER_CARD,
        skip_opening: true,
        log: "[-] before SaveRecord (page 1=11/0; database 1=10/0 2=20/0 3=30/0 4=40/0) > [-] page OnModifyRecord > [-] page ext OnModifyRecord > [-] page event OnModifyRecordEvent > [-] event OnBeforeModify > [-] ext OnBeforeModify > [-] table OnModify > [-] ext OnModify > [W] ext OnAfterModify > [W] event OnAfterModify > [W] after SaveRecord (page 1=11/0; database 1=11/0 2=20/0 3=30/0 4=40/0) >",
    },
    Replay {
        name: "web client 2026-12-26, all triggers of a save: H3, from the typing on",
        program: &[(Place::ValueValidate, Kind::Write)],
        steps: &[Step::TypeValue],
        names: USER_LIST,
        skip_opening: true,
        log: "[-] control V OnValidate > [W] control V OnValidate after its own write > [-] page OnModifyRecord > [-] event OnBeforeModify > [-] ext OnBeforeModify > [-] table OnModify > [-] ext OnModify > [W] ext OnAfterModify > [W] event OnAfterModify > [-] page OnAfterGetRecord 2 > [-] page OnAfterGetRecord 2 > [-] page OnAfterGetCurrRecord 2 >",
    },
    Replay {
        name: "web client 2026-12-26, all triggers of a save: H4, the new row up to its insert",
        program: &[],
        steps: &[Step::NewRow],
        names: USER_LIST,
        skip_opening: true,
        log: "[-] page OnNewRecord > [-] page OnAfterGetCurrRecord 0 > [-] page OnInsertRecord > [-] event OnBeforeInsert > [-] ext OnBeforeInsert > [-] table OnInsert > [-] ext OnInsert > [W] ext OnAfterInsert > [W] event OnAfterInsert >",
    },
    Replay {
        name: "web client 2026-12-26, all triggers of a save: H5, up to the insert",
        program: &[(Place::NewRecord, Kind::Write)],
        steps: &[Step::NewRow],
        names: USER_CARD,
        skip_opening: true,
        log: "[-] page OnNewRecord > [W] page OnNewRecord after its own write > [-] page OnInsertRecord > [-] event OnBeforeInsert > [-] ext OnBeforeInsert > [-] table OnInsert > [-] ext OnInsert > [W] ext OnAfterInsert > [W] event OnAfterInsert >",
    },
    Replay {
        name: "web client 2026-12-25, closing: W9",
        program: &[(Place::QueryClose, Kind::Write)],
        steps: &[Step::Close],
        names: CLOSING,
        skip_opening: true,
        log: "[-] part OnQueryClosePage > [-] OnQueryClosePage > [W] OnQueryClosePage wrote > [W] part OnClosePage > [W] OnClosePage >",
    },
    Replay {
        name: "web client 2026-12-25, closing: W1",
        program: &[(Place::Action, Kind::Write), (Place::Action, Kind::Close)],
        steps: &[Step::Action],
        names: CLOSING,
        skip_opening: true,
        log: "[W] before Close > [W] after Close > [-] part OnQueryClosePage > [-] OnQueryClosePage > [-] part OnClosePage > [-] OnClosePage >",
    },
    Replay {
        name: "web client 2026-12-25, closing: W5, from the save on",
        program: &[(Place::Action, Kind::Change), (Place::Action, Kind::Close)],
        steps: &[Step::Action],
        names: CLOSING,
        skip_opening: true,
        log: "[-] OnModifyRecord > [-] part OnQueryClosePage > [-] OnQueryClosePage > [-] part OnClosePage > [-] OnClosePage >",
    },
    // Up to the jump to the last line, a step we don't have.
    Replay {
        name: "web client 2026-12-26, opening and source expressions: A2",
        program: &[(Place::RowRead, Kind::Write)],
        steps: &[Step::Select, Step::Refresh, Step::Action],
        names: LONG_LIST,
        skip_opening: false,
        log: "[-] start > [-] OnInit 0 > [-] OnOpenPage 0 > [-] get 1 > [W] WROTE > [W] expr 1 > [W] get 2 > [W] WROTE > [W] expr 2 > [W] get 3 > [W] WROTE > [W] expr 3 > ... > [W] get 1 > [W] WROTE > [-] get 1 > [W] WROTE > [W] expr 1 > [-] current 1 > [-] expr 1 > [-] get 2 > [W] WROTE > [W] get 2 > [W] WROTE > [W] expr 2 > [-] current 2 > [-] expr 2 > [-] get 2 > [W] WROTE > [W] expr 2 > [W] get 3 > [W] WROTE > [W] expr 3 > ... > [W] get 2 > [W] WROTE > [W] get 1 > [W] WROTE > [W] expr 1 > [-] get 2 > [W] WROTE > [W] get 2 > [W] WROTE > [W] expr 2 > [-] current 2 > [-] expr 2 > [-] get 2 > [W] WROTE > [W] action > [W] get 2 > [W] WROTE > [W] expr 2 > [-] get 2 > [W] WROTE > [W] expr 2 > [W] get 3 > [W] WROTE > [W] expr 3 > ... > [W] get 2 > [W] WROTE > [W] get 1 > [W] WROTE > [W] expr 1 > [-] get 2 > [W] WROTE > [W] get 2 > [W] WROTE > [W] expr 2 > [-] current 2 > [-] expr 2 >",
    },
    Replay {
        name: "web client 2026-12-26, opening and source expressions: A3",
        program: &[(Place::RowExpression, Kind::Write)],
        steps: &[Step::Select, Step::Refresh, Step::Action, Step::Close],
        names: LONG_LIST,
        skip_opening: false,
        log: "[-] start > [-] OnInit 0 > [-] OnOpenPage 0 > [-] get 1 > [-] expr 1 > [W] WROTE > [W] get 2 > [W] expr 2 > [W] WROTE > [W] get 3 > [W] expr 3 > [W] WROTE > ... > [W] get 1 > [-] get 1 > [-] expr 1 > [W] WROTE > [-] current 1 > [-] expr 1 > [W] WROTE > [-] get 2 > [-] get 2 > [-] expr 2 > [W] WROTE > [-] current 2 > [-] expr 2 > [W] WROTE > [-] get 2 > [-] expr 2 > [W] WROTE > [W] get 3 > [W] expr 3 > [W] WROTE > ... > [W] get 2 > [W] get 1 > [W] expr 1 > [W] WROTE > [-] get 2 > [-] get 2 > [-] expr 2 > [W] WROTE > [-] current 2 > [-] expr 2 > [W] WROTE > [-] get 2 > [-] action > [-] get 2 > [-] expr 2 > [W] WROTE > [-] get 2 > [-] expr 2 > [W] WROTE > [W] get 3 > [W] expr 3 > [W] WROTE > ... > [W] get 2 > [W] get 1 > [W] expr 1 > [W] WROTE > [-] get 2 > [-] get 2 > [-] expr 2 > [W] WROTE > [-] current 2 > [-] expr 2 > [W] WROTE > [-] close >",
    },
    Replay {
        name: "web client 2026-12-26, opening and source expressions: B1",
        program: &[(Place::OnInit, Kind::Write)],
        steps: &[],
        names: LONG_LIST,
        skip_opening: false,
        log: "[-] start > [-] OnInit 0 > [W] WROTE > [-] OnOpenPage 0 > [-] get 1 > [-] expr 1 > [-] get 2 > [-] expr 2 > [-] get 3 > [-] expr 3 > ... > [-] get 1 > [-] get 1 > [-] expr 1 > [-] current 1 > [-] expr 1 >",
    },
    Replay {
        name: "web client 2026-12-26, opening and source expressions: B2",
        program: &[(Place::OpenPage, Kind::Write)],
        steps: &[],
        names: LONG_LIST,
        skip_opening: false,
        log: "[-] start > [-] OnInit 0 > [-] OnOpenPage 0 > [W] WROTE > [-] get 1 > [-] expr 1 > [-] get 2 > [-] expr 2 > [-] get 3 > [-] expr 3 > ... > [-] get 1 > [-] get 1 > [-] expr 1 > [-] current 1 > [-] expr 1 >",
    },
    Replay {
        name: "web client 2026-12-26, a typed key: C1, from the typing on",
        program: &[],
        steps: &[Step::TypeKey, Step::TypeValue, Step::Close],
        names: TYPED_KEY,
        skip_opening: true,
        log: "[-] event before key validate 201 > [-] table key OnValidate 201 > [-] event after key validate 201 > [-] event before rename 201 > [-] ext OnBeforeRename 201 > [-] table OnRename 201 > [-] ext OnRename 201 > [W] ext OnAfterRename 201 > [W] event after rename 201 > [W] control key OnValidate 201 > [W] stored: 2=20 3=30 4=40 201=10 > [-] table value OnValidate 201 > [-] control value OnValidate 201 > [-] page OnModifyRecord 201 > [-] event before modify 201 > [-] table OnModify 201 > [W] event after modify 201 > [-] get 2 > [-] get 2 > [-] current 2 > [-] close, stored: 2=20 3=30 4=40 201=5 >",
    },
    Replay {
        name: "web client 2026-12-26, a typed key: C2, from the typing on",
        program: &[(Place::KeyTable, Kind::Write)],
        steps: &[Step::TypeKey, Step::TypeValue, Step::Close],
        names: TYPED_KEY,
        skip_opening: true,
        log: "[-] event before key validate 201 > [-] table key OnValidate 201 > [W] WROTE > [W] event after key validate 201 > [W] event before rename 201 > [W] ext OnBeforeRename 201 > [W] table OnRename 201 > [W] ext OnRename 201 > [W] ext OnAfterRename 201 > [W] event after rename 201 > [W] control key OnValidate 201 > [W] stored: 2=20 3=30 4=40 201=10 > [-] table value OnValidate 201 > [-] control value OnValidate 201 > [-] page OnModifyRecord 201 > [-] event before modify 201 > [-] table OnModify 201 > [W] event after modify 201 > [-] get 2 > [-] get 2 > [-] current 2 > [-] close, stored: 2=20 3=30 4=40 201=5 >",
    },
    Replay {
        name: "web client 2026-12-26, a typed key: C3, the new row up to its insert",
        program: &[],
        steps: &[Step::NewRow],
        names: NEW_ROW,
        skip_opening: true,
        log: "[-] page OnNewRecord 0 > [-] current 0 > [-] event before key validate 301 > [-] table key OnValidate 301 > [-] event after key validate 301 > [-] control key OnValidate 301 > [-] stored: 1=10 2=20 3=30 4=40 > [-] page OnInsertRecord 301 > [-] event before insert 301 > [-] table OnInsert 301 > [W] event after insert 301 >",
    },
    Replay {
        name: "web client 2026-12-26, a typed key: C4, the new row up to its insert",
        program: &[(Place::KeyTable, Kind::Write)],
        steps: &[Step::NewRow],
        names: NEW_ROW,
        skip_opening: true,
        log: "[-] page OnNewRecord 0 > [-] current 0 > [-] event before key validate 301 > [-] table key OnValidate 301 > [W] WROTE > [W] event after key validate 301 > [W] control key OnValidate 301 > [W] stored: 1=10 2=20 3=30 4=40 > [-] page OnInsertRecord 301 > [-] event before insert 301 > [-] table OnInsert 301 > [W] event after insert 301 >",
    },
    Replay {
        name: "web client 2026-12-26, a typed key: C5, from the typing up to the end of the step",
        program: &[(Place::KeyValidate, Kind::Save)],
        steps: &[Step::TypeKey],
        names: TYPED_KEY,
        skip_opening: true,
        log: "[-] event before key validate 201 > [-] table key OnValidate 201 > [-] event after key validate 201 > [-] event before rename 201 > [-] ext OnBeforeRename 201 > [-] table OnRename 201 > [-] ext OnRename 201 > [W] ext OnAfterRename 201 > [W] event after rename 201 > [W] control key OnValidate 201 > [W] stored: 2=20 3=30 4=40 201=10 > [W] event before rename 201 > [W] ext OnBeforeRename 201 > [W] table OnRename 201 > [W] ext OnRename 201 >",
    },
    Replay {
        name: "web client 2026-12-26, pasting: P1",
        program: &[],
        steps: &[Step::PasteOver, Step::Close],
        names: PASTE,
        skip_opening: true,
        log: "[-] start > [-] event before value validate 1 > [-] table value OnValidate 1 > [-] event after value validate 1 > [-] control value OnValidate 1 > [-] page OnModifyRecord 1 > [-] event before modify 1 > [-] table OnModify 1 > [W] event after modify 1 > [-] event before value validate 2 > [-] table value OnValidate 2 > [-] event after value validate 2 > [-] control value OnValidate 2 > [-] page OnModifyRecord 2 > [-] event before modify 2 > [-] table OnModify 2 > [W] event after modify 2 > [-] close, stored: 1=50 2=60 3=30 4=40 >",
    },
    Replay {
        name: "web client 2026-12-26, pasting: P2",
        program: &[],
        steps: &[Step::PasteKeys, Step::Close],
        names: PASTE,
        skip_opening: true,
        log: "[-] start > [-] table key OnValidate -2 > [-] event before rename -2 > [-] table OnRename -2 > [W] event after rename -2 > [W] control key OnValidate -2 > [-] event before value validate -2 > [-] table value OnValidate -2 > [-] event after value validate -2 > [-] control value OnValidate -2 > [-] page OnModifyRecord -2 > [-] event before modify -2 > [-] table OnModify -2 > [W] event after modify -2 > [-] table key OnValidate -1 > [-] event before rename -1 > [-] table OnRename -1 > [W] event after rename -1 > [W] control key OnValidate -1 > [-] event before value validate -1 > [-] table value OnValidate -1 > [-] event after value validate -1 > [-] control value OnValidate -1 > [-] page OnModifyRecord -1 > [-] event before modify -1 > [-] table OnModify -1 > [W] event after modify -1 > [-] close, stored: -2=50 -1=60 3=30 4=40 >",
    },
    Replay {
        name: "web client 2026-12-26, pasting: P3",
        program: &[(Place::ValueValidate, Kind::Write)],
        steps: &[Step::PasteOver, Step::Close],
        names: PASTE,
        skip_opening: true,
        log: "[-] start > [-] event before value validate 1 > [-] table value OnValidate 1 > [-] event after value validate 1 > [-] control value OnValidate 1 > [W] WROTE > [-] page OnModifyRecord 1 > [-] event before modify 1 > [-] table OnModify 1 > [W] event after modify 1 > [-] event before value validate 2 > [-] table value OnValidate 2 > [-] event after value validate 2 > [-] control value OnValidate 2 > [W] WROTE > [-] page OnModifyRecord 2 > [-] event before modify 2 > [-] table OnModify 2 > [W] event after modify 2 > [-] close, stored: 1=50 2=60 3=30 4=40 >",
    },
    Replay {
        name: "web client 2026-12-26, pasting: P4",
        program: &[(Place::ValueTable, Kind::Write)],
        steps: &[Step::PasteOver, Step::Close],
        names: PASTE,
        skip_opening: true,
        log: "[-] start > [-] event before value validate 1 > [-] table value OnValidate 1 > [W] WROTE > [W] event after value validate 1 > [W] control value OnValidate 1 > [-] page OnModifyRecord 1 > [-] event before modify 1 > [-] table OnModify 1 > [W] event after modify 1 > [-] event before value validate 2 > [-] table value OnValidate 2 > [W] WROTE > [W] event after value validate 2 > [W] control value OnValidate 2 > [-] page OnModifyRecord 2 > [-] event before modify 2 > [-] table OnModify 2 > [W] event after modify 2 > [-] close, stored: 1=50 2=60 3=30 4=40 >",
    },
    Replay {
        name: "web client 2026-12-26, pasting: P5",
        program: &[(Place::ValueValidate, Kind::Write)],
        steps: &[Step::PasteNew, Step::Close],
        names: PASTE,
        skip_opening: true,
        log: "[-] start > [-] table key OnValidate 11 > [-] control key OnValidate 11 > [-] event before value validate 11 > [-] table value OnValidate 11 > [-] event after value validate 11 > [-] control value OnValidate 11 > [W] WROTE > [-] page OnInsertRecord 11 > [-] event before insert 11 > [-] table OnInsert 11 > [W] event after insert 11 > [-] table key OnValidate 12 > [-] control key OnValidate 12 > [-] event before value validate 12 > [-] table value OnValidate 12 > [-] event after value validate 12 > [-] control value OnValidate 12 > [W] WROTE > [-] page OnInsertRecord 12 > [-] event before insert 12 > [-] table OnInsert 12 > [W] event after insert 12 > [-] close, stored: 1=10 2=20 3=30 4=40 11=1 12=2 >",
    },
    Replay {
        name: "web client 2026-12-26, pasting: P6",
        program: &[(Place::ValueTable, Kind::Write)],
        steps: &[Step::PasteNew, Step::Close],
        names: PASTE,
        skip_opening: true,
        log: "[-] start > [-] table key OnValidate 11 > [-] control key OnValidate 11 > [-] event before value validate 11 > [-] table value OnValidate 11 > [W] WROTE > [W] event after value validate 11 > [W] control value OnValidate 11 > [-] page OnInsertRecord 11 > [-] event before insert 11 > [-] table OnInsert 11 > [W] event after insert 11 > [-] table key OnValidate 12 > [-] control key OnValidate 12 > [-] event before value validate 12 > [-] table value OnValidate 12 > [W] WROTE > [W] event after value validate 12 > [W] control value OnValidate 12 > [-] page OnInsertRecord 12 > [-] event before insert 12 > [-] table OnInsert 12 > [W] event after insert 12 > [-] close, stored: 1=10 2=20 3=30 4=40 11=1 12=2 >",
    },
    Replay {
        name: "web client 2026-12-26, two rows deleted, second round: P7",
        program: &[],
        steps: &[Step::DeleteTwo, Step::Close],
        names: PASTE,
        skip_opening: true,
        log: "[-] start > [-] page OnDeleteRecord 1 > [-] event before delete 1 > [-] table OnDelete 1 > [W] event after delete 1 > [W] page OnDeleteRecord 2 > [W] event before delete 2 > [W] table OnDelete 2 > [W] event after delete 2 > [-] close, stored: 3=30 4=40 >",
    },
    // The probe's list has four rows, ours three: the opening's read of row 4 is cut as `...`.
    Replay {
        name: "web client 2026-12-26, a typed value: D1",
        program: &[],
        steps: &[Step::TypeValue, Step::Close],
        names: NO_CURRENT,
        skip_opening: false,
        log: "[-] start > [-] get 1 > [-] get 2 > [-] get 3 > ... > [-] get 1 > [-] event before value validate 1 > [-] table value OnValidate 1 > [-] event after value validate 1 > [-] control value OnValidate 1 > [-] page OnModifyRecord 1 > [-] event before modify 1 > [-] table OnModify 1 > [W] event after modify 1 > [-] get 3 > [-] close, stored: 1=51 2=20 3=30 4=40 >",
    },
    Replay {
        name: "web client 2026-12-26, a typed value: D2",
        program: &[(Place::RowRead, Kind::Write)],
        steps: &[Step::TypeValue, Step::Close],
        names: NO_CURRENT,
        skip_opening: false,
        log: "[-] start > [-] get 1 > [W] WROTE > [W] get 2 > [W] WROTE > [W] get 3 > [W] WROTE > ... > [W] get 1 > [W] WROTE > [-] event before value validate 1 > [-] table value OnValidate 1 > [-] event after value validate 1 > [-] control value OnValidate 1 > [-] page OnModifyRecord 1 > [-] event before modify 1 > [-] table OnModify 1 > [W] event after modify 1 > [-] get 3 > [W] WROTE > [W] close, stored: 1=51 2=20 3=30 4=40 >",
    },
    Replay {
        name: "web client 2026-12-26, a typed value: V2",
        program: &[(Place::ValueBefore, Kind::Write)],
        steps: &[Step::TypeValue, Step::Close],
        names: NO_CURRENT,
        skip_opening: false,
        log: "[-] start > [-] get 1 > [-] get 2 > [-] get 3 > ... > [-] get 1 > [-] event before value validate 1 > [W] WROTE > [W] table value OnValidate 1 > [W] event after value validate 1 > [W] control value OnValidate 1 > [-] page OnModifyRecord 1 > [-] event before modify 1 > [-] table OnModify 1 > [W] event after modify 1 > [-] get 3 > [-] close, stored: 1=51 2=20 3=30 4=40 >",
    },
    Replay {
        name: "web client 2026-12-26, a typed value: V3",
        program: &[(Place::ValueTable, Kind::Write)],
        steps: &[Step::TypeValue, Step::Close],
        names: NO_CURRENT,
        skip_opening: false,
        log: "[-] start > [-] get 1 > [-] get 2 > [-] get 3 > ... > [-] get 1 > [-] event before value validate 1 > [-] table value OnValidate 1 > [W] WROTE > [W] event after value validate 1 > [W] control value OnValidate 1 > [-] page OnModifyRecord 1 > [-] event before modify 1 > [-] table OnModify 1 > [W] event after modify 1 > [-] get 3 > [-] close, stored: 1=51 2=20 3=30 4=40 >",
    },
    Replay {
        name: "web client 2026-12-26, a typed value: V4",
        program: &[(Place::ValueAfter, Kind::Write)],
        steps: &[Step::TypeValue, Step::Close],
        names: NO_CURRENT,
        skip_opening: false,
        log: "[-] start > [-] get 1 > [-] get 2 > [-] get 3 > ... > [-] get 1 > [-] event before value validate 1 > [-] table value OnValidate 1 > [-] event after value validate 1 > [W] WROTE > [W] control value OnValidate 1 > [-] page OnModifyRecord 1 > [-] event before modify 1 > [-] table OnModify 1 > [W] event after modify 1 > [-] get 3 > [-] close, stored: 1=51 2=20 3=30 4=40 >",
    },
    // In D3 and D4 the user clicks the last row after the delete: the log's `get 4` there is our `get 3`.
    Replay {
        name: "web client 2026-12-26, one row deleted: D3",
        program: &[],
        steps: &[Step::Select, Step::DeleteOne, Step::Close],
        names: NO_CURRENT,
        skip_opening: false,
        log: "[-] start > [-] get 1 > [-] get 2 > [-] get 3 > ... > [-] get 1 > [-] get 2 > [-] get 2 > [-] page OnDeleteRecord 2 > [-] event before delete 2 > [-] table OnDelete 2 > [W] event after delete 2 > [-] get 3 > [-] close, stored: 1=10 3=30 4=40 >",
    },
    Replay {
        name: "web client 2026-12-26, one row deleted: D4",
        program: &[(Place::RowRead, Kind::Write)],
        steps: &[Step::Select, Step::DeleteOne, Step::Close],
        names: NO_CURRENT,
        skip_opening: false,
        log: "[-] start > [-] get 1 > [W] WROTE > [W] get 2 > [W] WROTE > [W] get 3 > [W] WROTE > ... > [W] get 1 > [W] WROTE > [-] get 2 > [W] WROTE > [W] get 2 > [W] WROTE > [W] page OnDeleteRecord 2 > [W] event before delete 2 > [W] table OnDelete 2 > [W] event after delete 2 > [-] get 3 > [W] WROTE > [W] close, stored: 1=10 3=30 4=40 >",
    },
    // Rows 1 to 3 of 60; the others are like the third.
    Replay {
        name: "web service 2026-12-26: a list page is read",
        program: &[(Place::RowRead, Kind::Write)],
        steps: &[Step::ServiceRead],
        names: SERVICE_READ,
        skip_opening: false,
        log: "[-] OpenBefore 1 > [W] OpenAfter > [W] OpenBefore 2 > [W] OpenAfter > [W] OpenBefore 3 > [W] OpenAfter >",
    },
    Replay {
        name: "web service 2026-12-26: a card page is read",
        program: &[(Place::RowRead, Kind::Write)],
        steps: &[Step::ServiceRead],
        names: SERVICE_CARD,
        skip_opening: false,
        log: "[-] OpenBefore 1 > [W] OpenAfter > [W] OpenBefore 2 > [W] OpenAfter > [W] OpenBefore 3 > [W] OpenAfter >",
    },
    Replay {
        name: "web service 2026-12-26: a card page that commits is read",
        program: &[
            (Place::RowRead, Kind::Write),
            (Place::RowRead, Kind::Commit),
        ],
        steps: &[Step::ServiceRead],
        names: SERVICE_CARD,
        skip_opening: false,
        log: "[-] OpenBefore 1 > [-] OpenAfter > [-] OpenBefore 2 > [-] OpenAfter > [-] OpenBefore 3 > [-] OpenAfter >",
    },
    Replay {
        name: "web service 2026-12-26: two inserts, as two requests or in one $batch",
        program: &[(Place::InsertRecord, Kind::Write)],
        steps: &[Step::ServiceInsert],
        names: SERVICE_INSERT,
        skip_opening: false,
        log: "[-] pageStart > [W] pageEnd > [W] tableStart > [W] tableEnd > [-] pageStart > [W] pageEnd > [W] tableStart > [W] tableEnd >",
    },
    Replay {
        name: "web service 2026-12-26: two inserts in one $batch with Isolation: snapshot",
        program: &[(Place::InsertRecord, Kind::Write)],
        steps: &[Step::ServiceSnapshot],
        names: SERVICE_INSERT,
        skip_opening: false,
        log: "[-] pageStart > [W] pageEnd > [W] tableStart > [W] tableEnd > [W] pageStart > [W] pageEnd > [W] tableStart > [W] tableEnd >",
    },
    // The same requests with one line gave the first halves of the next two.
    Replay {
        name: "web service 2026-12-26: a header with two lines, the lines' page writes",
        program: &[(Place::InsertRecord, Kind::Write)],
        steps: &[Step::ServiceHeader],
        names: SERVICE_HEADER,
        skip_opening: false,
        log: "[W] pageStart > [W] pageEnd > [W] tableStart > [W] tableEnd > [W] pageStart > [W] pageEnd > [W] tableStart > [W] tableEnd >",
    },
    Replay {
        name: "web service 2026-12-26: a header with two lines, the lines' table writes",
        program: &[(Place::InsertTable, Kind::Write)],
        steps: &[Step::ServiceHeader],
        names: SERVICE_HEADER,
        skip_opening: false,
        log: "[W] pageStart > [W] pageEnd > [W] tableStart > [W] tableEnd > [W] pageStart > [W] pageEnd > [W] tableStart > [W] tableEnd >",
    },
    // Test runner. Its log puts the sign after the name.
    Replay {
        name: "test runner 2026-12-23, a new row: K4",
        program: &[
            (Place::InsertRecord, Kind::Write),
            (Place::InsertTable, Kind::Commit),
        ],
        steps: &[Step::NewRow],
        names: RUNNER_INSERT,
        skip_opening: true,
        log: "P.OnInsertRecord[-]; P.OnInsertRecord after its write[W]; before event[W]; T.OnInsert[W]; T.OnInsert after Commit[-]; after event[W];",
    },
];

/// A case that reported a result instead of a sequence: which rows are left, was the run allowed.
pub struct Fact {
    pub name: &'static str,
    program: &'static [(Place, Kind)],
    steps: &'static [Step],
    holds: fn(&Outcome) -> bool,
}

const FACTS: &[Fact] = &[
    Fact {
        name: "eng949: temporary Insert: W no, run allowed",
        program: &[
            (Place::Action, Kind::WriteTemp),
            (Place::Action, Kind::CheckedRun),
        ],
        steps: &[Step::Action],
        holds: |o| o.trace.contains(&(Event::Tries, false)) && has_run(o) && o.rows.w == 0,
    },
    Fact {
        name: "eng949: checked run that writes and succeeds: W no, its row kept",
        program: &[
            (Place::Action, Kind::CheckedRun),
            (Place::CheckedCodeunit, Kind::Write),
        ],
        steps: &[Step::Action],
        holds: |o| o.trace.contains(&(Event::Ran, false)) && o.rows.w == 1,
    },
    // The second checked run stands in for the rollback the probe makes.
    Fact {
        name: "eng232 Run11: ok, and its row is there after a rollback",
        program: &[
            (Place::Action, Kind::CheckedRun),
            (Place::Action, Kind::Write),
            (Place::Action, Kind::CheckedRun),
            (Place::CheckedCodeunit, Kind::Write),
        ],
        steps: &[Step::Action],
        holds: |o| has_run(o) && o.end == End::Error && o.rows.w == 1,
    },
    Fact {
        name: "eng232 Run10: a checked run around a refused one: not ok, its row gone",
        program: &[
            (Place::Action, Kind::CheckedRun),
            (Place::CheckedCodeunit, Kind::Write),
            (Place::CheckedCodeunit, Kind::CheckedRun),
        ],
        steps: &[Step::Action],
        holds: |o| o.trace.contains(&(Event::Failed, false)) && !has_run(o) && o.rows.w == 0,
    },
    Fact {
        name: "web client 2026-12-26, a typed key: C5: the save rolls the user's step back, the old rows are stored",
        program: &[(Place::KeyValidate, Kind::Save)],
        steps: &[Step::TypeKey],
        holds: |o| o.end == End::Error && o.rows.t[0] == (1, 10),
    },
    // The probe tries at row 2 only; here row 1 tries too, with nothing open.
    Fact {
        name: "web client 2026-12-26, two rows deleted: D2: refused at the second row, both rows are back",
        program: &[(Place::DeleteRecord, Kind::CheckedRun)],
        steps: &[Step::DeleteTwo],
        holds: |o| has_run(o) && o.end == End::Error && o.rows.t.len() == 3,
    },
    // The probe's own error stands in the after event; here a refused run raises it.
    Fact {
        name: "test runner 2026-12-23, a new row: K3: error without Commit: the page's row is gone",
        program: &[
            (Place::InsertRecord, Kind::Write),
            (Place::InsertAfter, Kind::CheckedRun),
        ],
        steps: &[Step::NewRow],
        holds: |o| o.end == End::Error && o.rows.w == 0 && o.rows.t.len() == 3,
    },
    Fact {
        name: "test runner 2026-12-23, a new row: K4: error after Commit: the page's row stays, the new row does not",
        program: &[
            (Place::InsertRecord, Kind::Write),
            (Place::InsertTable, Kind::Commit),
            (Place::InsertAfter, Kind::CheckedRun),
        ],
        steps: &[Step::NewRow],
        holds: |o| o.end == End::Error && o.rows.w == 1 && o.rows.t.len() == 3,
    },
];

fn has_run(o: &Outcome) -> bool {
    o.trace.iter().any(|(e, _)| *e == Event::Ran)
}

fn sign(open: bool) -> &'static str {
    if open { "[W]" } else { "[-]" }
}

/// The run in the probe's own words.
fn printed(replay: &Replay, outcome: &Outcome) -> Vec<String> {
    let names = &replay.names;
    let named = |list: &[(Place, &str)], place: Place| {
        let found = list.iter().find(|(p, _)| *p == place);
        found.map(|(_, name)| name.to_string())
    };
    let signed = |text: String, open| format!("{} {text}", sign(open));
    let mut lines = vec![];
    let mut on = !replay.skip_opening;
    for (event, open) in &outcome.trace {
        let run = |first: bool| {
            let (tries, ran, with_sign) = names.run?;
            let text = if first { tries } else { ran }.to_string();
            Some(if with_sign { signed(text, *open) } else { text })
        };
        let saves = |text: &str| names.saves.then(|| signed(text.to_string(), *open));
        let line = match event {
            Event::Step(_) => {
                on = true;
                None
            }
            Event::Enter(place, row) => named(names.enter, *place)
                .map(|name| name.replace("{k}", &row.to_string()))
                .map(|name| name.replace("{n}", &(row - 3).to_string()))
                .map(|name| signed(name, *open)),
            Event::Leave(place) => named(names.leave, *place).map(|name| signed(name, *open)),
            Event::Wrote(place) => named(names.wrote, *place).map(|name| signed(name, *open)),
            Event::Committed(place) => {
                named(names.committed, *place).map(|name| signed(name, *open))
            }
            Event::Tries => run(true),
            Event::Ran => run(false),
            Event::Failed => Some("failed".to_string()),
            Event::BeforeSave => saves("before SaveRecord"),
            Event::AfterSave => saves("after SaveRecord"),
        };
        lines.extend(line.filter(|_| on));
    }
    lines
}

fn replayed(replay: &Replay, broken: Option<Rule>) -> Outcome {
    let program = Program::new(replay.program).with(replay.names.way);
    run(&program, false, replay.steps, broken)
}

/// A log whose replay uses all these rules in one run, if there is one.
pub fn seen_together(rules: &BTreeSet<Rule>) -> Option<&'static str> {
    let uses = |r: &&Replay| rules.is_subset(&replayed(r, None).used);
    REPLAYS.iter().find(uses).map(|r| r.name)
}

/// The log's entries, without the rows' values and without what the language has no place for.
fn logged(replay: &Replay) -> Vec<String> {
    let sign_after = replay.log.contains("];");
    let entries = replay.log.split(if sign_after { ";" } else { " >" });
    let tidy = |entry: &str| {
        let entry = entry.trim();
        let entry = entry.split(" (page ").next().unwrap_or(entry);
        let entry = entry.split(", stored:").next().unwrap_or(entry);
        match entry.strip_suffix("[W]").or(entry.strip_suffix("[-]")) {
            Some(name) => format!("{} {name}", sign(entry.ends_with("[W]"))),
            None => entry.to_string(),
        }
    };
    let ignored = |entry: &String| {
        if entry == "..." || entry.contains("] stored: ") {
            return true;
        }
        let mut names = replay.names.ignore.iter();
        names.any(|name| entry.strip_prefix("[-] ").or(entry.strip_prefix("[W] ")) == Some(*name))
    };
    entries
        .map(tidy)
        .filter(|entry| !entry.is_empty() && !ignored(entry))
        .collect()
}

/// Every case that BC's log contradicts, with what differs. `broken`: see `interpret::run`.
pub fn failures(broken: Option<Rule>) -> Vec<(&'static str, String)> {
    let mut failed = vec![];
    for replay in REPLAYS {
        let outcome = replayed(replay, broken);
        let (ours, theirs) = (printed(replay, &outcome), logged(replay));
        if ours != theirs || matches!(outcome.end, End::Missing(_)) {
            let what = format!(
                "end {:?}\n  interpreter: {}\n  BC's log:    {}",
                outcome.end,
                ours.join(" > "),
                theirs.join(" > ")
            );
            failed.push((replay.name, what));
        }
    }
    for fact in FACTS {
        let outcome = run(&Program::new(fact.program), false, fact.steps, broken);
        if !(fact.holds)(&outcome) {
            let what = format!(
                "end {:?}, rows {:?}\n  {:?}",
                outcome.end, outcome.rows, outcome.trace
            );
            failed.push((fact.name, what));
        }
    }
    failed
}

/// How many cases there are.
pub fn count() -> usize {
    REPLAYS.len() + FACTS.len()
}
