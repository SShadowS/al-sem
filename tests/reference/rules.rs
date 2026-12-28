//! The rule table: what Business Central (BC) does, one row per rule, each with the measurement behind it.
//! No measurement, no rule. The interpreter names a rule at every point where it decides something.
//! "Open" means: a write transaction is open.

use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rule {
    RowWriteOrder,
    TempOpensNothing,
    CheckedRefused,
    CheckedCommits,
    CheckedRollsBack,
    ErrorRollsBack,
    CommitCloses,
    PageTriggerShares,
    TwoDeletesShare,
    ValidateCloses,
    SaveCloses,
    NewRecordCloses,
    RowsShareGroup,
    RowGroupEnds,
    CurrentRowCloses,
    OpenPageCloses,
    ActionSharesBefore,
    ActionSharesAfter,
    ActionReadEnds,
    SaveUnchangedNothing,
    SaveChangedModifies,
    CloseEndsAction,
    CloseSavesChange,
    CloseSaveCloses,
    CloseShares,
    KeyRenames,
    KeyValidateShares,
    KeyCloses,
    InitCloses,
    ExpressionShares,
    ExpressionRerunCloses,
    KeyFieldShares,
    NewKeyCloses,
    KeySaveFails,
    ValueFieldShares,
    PasteRowCloses,
    PasteNewCloses,
    ClickCloses,
    EditCloses,
    DeleteReadsRow,
    DeleteCloses,
    ReadOpenAtClose,
    ServiceRowsShare,
    ServiceCardRowsShare,
    ServiceInsertCloses,
    SnapshotShares,
    HeaderOpenAtLine,
    LinesShare,
}

/// Where a rule was measured. The programs here have a list page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum On {
    /// A list page in the web client.
    List,
    /// A list page without an OnAfterGetCurrRecord trigger. Used only for programs with such a page.
    ListNoCurrent,
    /// A card page in the web client, never a list.
    Card,
    /// A list page read or filled by a web service (OData, or an API page), on Linux. Says nothing about the
    /// client.
    Service,
    /// The same for a card page, which has no repeater.
    ServiceCard,
    /// The test runner, in code without a page.
    Runner,
}

pub struct Row {
    pub rule: Rule,
    pub on: On,
    pub says: &'static str,
    /// On which BC, how and when. A probe named here is in `tests/bc-probes/`. 28.4 is the version of the apps;
    /// the Windows server's platform is 28.0.54946.
    pub measured: &'static str,
}

const fn row(rule: Rule, on: On, says: &'static str, measured: &'static str) -> Row {
    Row {
        rule,
        on,
        says,
        measured,
    }
}

const CLIENT: &str = "BC 28.4 on Windows, web client, 2026-12-26";
const CLIENT_CLOSING: &str = "BC 28.4 on Windows, web client, 2026-12-25";
const CLIENT_AND_RUNNER: &str = "BC 28.4 on Windows, web client and test runner, 2026-12-26";
const CLIENT_AND_OLDER_RUNNER: &str =
    "BC 28.4 on Windows, web client, 2026-12-26, and test runner, 2026-12-23";
const CHECKED_RUN: &str = "BC 28.4, test runner: on Linux, 2026-11-29 (eng232-p1), and on Linux and Windows, 2026-12-22 (eng949-write-operations)";
const SERVICE: &str = "BC 28.4 on Linux, web service requests, 2026-12-26";

pub const TABLE: &[Row] = &[
    row(
        Rule::RowWriteOrder,
        On::List,
        "A row is written after the table trigger: before event, extension before and table trigger run first, then the write opens, then extension after and after event.",
        CLIENT_AND_RUNNER,
    ),
    row(
        Rule::TempOpensNothing,
        On::Runner,
        "Insert on a temporary record opens nothing. (Rename too; Modify and Delete were not logged, and the programs have neither.)",
        "BC 28.4 on Linux and Windows, test runner, 2026-12-22 (eng949-write-operations)",
    ),
    row(
        Rule::CheckedRefused,
        On::List,
        "A checked Codeunit.Run while a write is open raises an error; it does not return false.",
        "BC 28.4 on Windows, web client and test runner, 2026-12-26, and on Linux, test runner, 2026-11-29 (eng232-p1)",
    ),
    row(
        Rule::CheckedCommits,
        On::Runner,
        "A checked Codeunit.Run that succeeds commits what it wrote. So it counts for may-commit.",
        CHECKED_RUN,
    ),
    row(
        Rule::CheckedRollsBack,
        On::Runner,
        "A checked Codeunit.Run that fails returns false, its rows are gone and nothing is open. So it does not count for may-commit.",
        CHECKED_RUN,
    ),
    row(
        Rule::ErrorRollsBack,
        On::List,
        "An error nobody catches puts the rows back to the last commit and ends the user's step. (In the client the rows were looked at for two deleted rows only. In the test runner, for a new row, the test itself caught the error, which rolls back to the last commit too.)",
        CLIENT_AND_OLDER_RUNNER,
    ),
    row(
        Rule::CommitCloses,
        On::List,
        "Commit closes; a row written after it opens again.",
        CLIENT_AND_OLDER_RUNNER,
    ),
    row(
        Rule::PageTriggerShares,
        On::List,
        "What the page's insert, modify or delete trigger wrote is still open in the table's triggers. (In a web service's insert too.)",
        "BC 28.4 on Windows, web client, and on Linux, web service requests, 2026-12-26",
    ),
    row(
        Rule::TwoDeletesShare,
        On::List,
        "A user's delete of two rows is one transaction; row 1 is finished before row 2 starts.",
        CLIENT,
    ),
    row(
        Rule::ValidateCloses,
        On::List,
        "What a control's OnValidate wrote is closed before the user's save modifies the row. (Typed, or pasted over a row. On a new row with a typed key, BC inserts when the user leaves the key and validates the value typed next afterwards; for a pasted new row see PasteNewCloses. A save by code closes nothing, measured on a card.)",
        CLIENT,
    ),
    row(
        Rule::SaveCloses,
        On::List,
        "The next row read after a user's save starts with nothing open. (Without OnAfterGetCurrRecord too.)",
        CLIENT,
    ),
    row(
        Rule::NewRecordCloses,
        On::List,
        "What OnNewRecord wrote is closed before OnInsertRecord. (A list without DelayedInsert, one run.)",
        CLIENT,
    ),
    row(
        Rule::RowsShareGroup,
        On::List,
        "A list reads rows in groups; what OnAfterGetRecord or a source expression wrote is open for the next row of the same group. (With 49 rows on the screen too. On a page without OnAfterGetCurrRecord it was measured for OnAfterGetRecord's write only.)",
        CLIENT,
    ),
    row(
        Rule::RowGroupEnds,
        On::List,
        "The end of a group closes; OnAfterGetCurrRecord starts with nothing open.",
        CLIENT,
    ),
    row(
        Rule::CurrentRowCloses,
        On::List,
        "What OnAfterGetCurrRecord wrote is closed before whatever comes next.",
        CLIENT,
    ),
    row(
        Rule::OpenPageCloses,
        On::List,
        "What OnOpenPage wrote is closed before the first row is read. (Only there: after an action's write the first row starts open.)",
        CLIENT,
    ),
    row(
        Rule::ActionSharesBefore,
        On::List,
        "The current row is read before an action of the same page; what that read wrote is open in the action.",
        CLIENT,
    ),
    row(
        Rule::ActionSharesAfter,
        On::List,
        "What an action wrote is open in the first row read after it, unless the action committed it.",
        CLIENT,
    ),
    row(
        Rule::ActionReadEnds,
        On::List,
        "Only in the first one: that read ends the action's transaction.",
        CLIENT,
    ),
    row(
        Rule::SaveUnchangedNothing,
        On::Card,
        "CurrPage.SaveRecord does nothing when Rec equals the page's copy of the row.",
        CLIENT,
    ),
    row(
        Rule::SaveChangedModifies,
        On::List,
        "CurrPage.SaveRecord with a changed value in Rec runs the page's and the table's modify triggers inside the call, also when a row read made the change. (On a card too, for a change by an action or by typing. A key changed by code, on a card, runs only the rename; the programs never do that.)",
        "BC 28.4 on Windows, web client, 2026-12-26; for a value typed in a control 2026-12-25 too",
    ),
    row(
        Rule::CloseEndsAction,
        On::Card,
        "What an action wrote is closed before the closing that its CurrPage.Close asked for; the page closes after the action's end.",
        CLIENT_CLOSING,
    ),
    row(
        Rule::CloseSavesChange,
        On::Card,
        "When an action changed Rec and called CurrPage.Close, BC saves the row before OnQueryClosePage. The save starts with nothing open.",
        CLIENT_CLOSING,
    ),
    row(
        Rule::CloseSaveCloses,
        On::Card,
        "That save is closed when OnQueryClosePage starts.",
        CLIENT_CLOSING,
    ),
    row(
        Rule::CloseShares,
        On::Card,
        "What OnQueryClosePage wrote is open in OnClosePage.",
        CLIENT_CLOSING,
    ),
    row(
        Rule::KeyRenames,
        On::List,
        "A new key typed on a stored row renames it at once: the field's own validation, before event, extension before, table OnRename, the write, extension after, after event; no modify trigger. The key control's OnValidate runs only then. (Pasted, and on a card, the steps that were logged come in the same order. Not logged there: the extension's triggers; on the card also the field's validation and the before event.)",
        CLIENT,
    ),
    row(
        Rule::KeyValidateShares,
        On::List,
        "The rename is still open in the key control's own OnValidate. (Pasted, and on a card, too.)",
        CLIENT,
    ),
    row(
        Rule::KeyCloses,
        On::List,
        "The rename is closed when the next control's OnValidate starts. (Pasted too.)",
        CLIENT,
    ),
    row(
        Rule::InitCloses,
        On::List,
        "What OnInit wrote is closed before OnOpenPage.",
        CLIENT,
    ),
    row(
        Rule::ExpressionShares,
        On::List,
        "A field's source expression is worked out after the row's OnAfterGetRecord; what that trigger wrote is open in it. (Not at the first of two reads in a row, nor at the read before an action.)",
        CLIENT,
    ),
    row(
        Rule::ExpressionRerunCloses,
        On::List,
        "The current row's source expressions are worked out again after OnAfterGetCurrRecord, starting with nothing open; what they write there is closed before whatever comes next.",
        CLIENT,
    ),
    row(
        Rule::KeyFieldShares,
        On::List,
        "What the key field's own OnValidate wrote is still open in the validated event, in all rename triggers and in the key control's OnValidate; on a new row in the event and the control's OnValidate.",
        "BC 28.4 on Windows, web client, 2026-12-26; that a before event's write is still open in the field's OnValidate: test runner, an ordinary field, on Linux and Windows, 2026-12-22 (eng949-write-operations)",
    ),
    row(
        Rule::NewKeyCloses,
        On::List,
        "On a new row, what the validation of the typed key wrote is closed before OnInsertRecord.",
        CLIENT,
    ),
    row(
        Rule::KeySaveFails,
        On::List,
        "CurrPage.SaveRecord in the key control's OnValidate, after the rename, starts the rename a second time with the first still open and doesn't come back; the user's whole step is rolled back. (On a card the second rename was seen too; the rows were not looked at afterwards.)",
        CLIENT,
    ),
    row(
        Rule::ValueFieldShares,
        On::List,
        "What the value field's before event, own OnValidate or after event wrote is still open up to the control's OnValidate. (Pasted: measured for the field's own OnValidate.)",
        CLIENT,
    ),
    row(
        Rule::PasteRowCloses,
        On::List,
        "A paste over rows treats them one by one; the next row starts with nothing open. (New rows too.)",
        CLIENT,
    ),
    row(
        Rule::PasteNewCloses,
        On::List,
        "A pasted new row is validated whole, key then value, before BC inserts it; what the value's validation wrote is closed before OnInsertRecord.",
        CLIENT,
    ),
    row(
        Rule::ClickCloses,
        On::ListNoCurrent,
        "What the reading of the rows wrote is closed when the user clicks another row, which is read once.",
        CLIENT,
    ),
    row(
        Rule::EditCloses,
        On::ListNoCurrent,
        "What the reading of the rows wrote is closed when the user's edit starts; the edit reads no row first.",
        CLIENT,
    ),
    row(
        Rule::DeleteReadsRow,
        On::ListNoCurrent,
        "The user's delete of the clicked row reads it once more; what the click's read and this one wrote is open in the delete triggers.",
        CLIENT,
    ),
    row(
        Rule::DeleteCloses,
        On::ListNoCurrent,
        "The first row read after a user's delete starts with nothing open.",
        CLIENT,
    ),
    row(
        Rule::ReadOpenAtClose,
        On::ListNoCurrent,
        "What the last row read wrote is open when the page closes.",
        CLIENT,
    ),
    row(
        Rule::ServiceRowsShare,
        On::Service,
        "One request that reads many rows is one transaction: what OnAfterGetRecord wrote is open in the next row's. The first row starts with nothing open.",
        SERVICE,
    ),
    row(
        Rule::ServiceCardRowsShare,
        On::ServiceCard,
        "The same on a page without a repeater.",
        SERVICE,
    ),
    row(
        Rule::ServiceInsertCloses,
        On::Service,
        "Each insert by a request of its own starts with nothing open; so does each insert in one $batch without the header Isolation.",
        SERVICE,
    ),
    row(
        Rule::SnapshotShares,
        On::Service,
        "In one $batch with the header `Isolation: snapshot` the second insert starts with the first one's transaction still open.",
        SERVICE,
    ),
    row(
        Rule::HeaderOpenAtLine,
        On::Service,
        "One request inserts a header and its lines through an API page with the lines as a part: BC's insert of the header is still open when the first line's OnInsertRecord starts. (The header's page and table had no trigger.)",
        SERVICE,
    ),
    row(
        Rule::LinesShare,
        On::Service,
        "In such a request the second line starts with the first line's transaction still open.",
        SERVICE,
    ),
];

/// Whether one of these was seen on a card only. What rests on it is not measured for the programs' own
/// page, however sure the rule is on a card.
pub fn card_only(used: &BTreeSet<Rule>) -> bool {
    let card = |r: &Row| r.on == On::Card && used.contains(&r.rule);
    TABLE.iter().any(card)
}

/// What a run would need to know and nobody has measured. Such a run is cut short there and counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Missing {
    ChangeOrSaveWithoutRow,
    SaveInThisPlace,
    UnsavedChange,
    EditAfterRowRead,
    FirstRowReread,
    NewRecordThenRowRead,
    ExpressionAfterCurrentRow,
    PasteNewKeyWrite,
    CloseInAction,
    CallDepth,
}

impl Missing {
    pub fn says(self) -> &'static str {
        match self {
            Missing::ChangeOrSaveWithoutRow => {
                "changing Rec in OnOpenPage, or saving it in OnOpenPage, OnNewRecord or OnInsertRecord"
            }
            Missing::SaveInThisPlace => {
                "saving a changed Rec outside an action and a value's OnValidate; a save in the key control's OnValidate after a commit since the rename"
            }
            Missing::UnsavedChange => "what BC does with a change of Rec that code leaves unsaved",
            Missing::EditAfterRowRead => {
                "a new key, new row or delete after OnAfterGetRecord wrote; any user's edit after a row read changed Rec, after OnAfterGetCurrRecord wrote, or with code in a source expression"
            }
            Missing::PasteNewKeyWrite => {
                "whether a pasted new row's key validation leaves its write open for the value's"
            }
            Missing::FirstRowReread => {
                "which reads share a transaction after an action on the first row"
            }
            Missing::NewRecordThenRowRead => {
                "where between OnNewRecord and OnInsertRecord the former's write is closed (code stands between them)"
            }
            Missing::ExpressionAfterCurrentRow => {
                "whether OnAfterGetCurrRecord's write is open in the source expressions after it"
            }
            Missing::CloseInAction => {
                "CurrPage.Close in an action, with code in the row triggers, with a write beside a change of Rec, or with more statements after it"
            }
            Missing::CallDepth => {
                "calls deeper than the bound (not a BC rule: a limit of this check)"
            }
        }
    }
}
