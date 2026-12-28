//! The rule table: what Business Central (BC) does, one row per rule, each with the log that measured it.
//! No probe, no rule. The interpreter names a rule at every point where it decides something.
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
    /// The probe's folder name.
    pub probe: &'static str,
    /// `:n` is a line of the raw log.
    pub file: &'static str,
    pub case: &'static str,
}

const fn row(
    rule: Rule,
    on: On,
    says: &'static str,
    probe: &'static str,
    file: &'static str,
    case: &'static str,
) -> Row {
    Row {
        rule,
        on,
        says,
        probe,
        file,
        case,
    }
}

const ROW_TRIGGER: &str = "row-trigger-probe-1226";
const ACTION_WRITE: &str = "action-write-probe-1226";
const TRIGGER_RUN: &str = "trigger-run-probe-1226";
const SAVE4: &str = "save-probe4-1226";
const SAVE5: &str = "save-probe5-1226";
const CLOSE_WRITE: &str = "closewrite-probe-1225";
const ROUND_2: &str = "client-round-2";

pub const TABLE: &[Row] = &[
    row(
        Rule::RowWriteOrder,
        On::List,
        "A row is written after the table trigger: before event, extension before and table trigger run first, then the write opens, then extension after and after event.",
        TRIGGER_RUN,
        "results-part-b.md:105",
        "U1; runner: results-part-a.md:22-24 A1-A3, bulk-run-probe-1226 results.md:31-33 B6-B8",
    ),
    row(
        Rule::TempOpensNothing,
        On::Runner,
        "Insert on a temporary record opens nothing. (Rename too; Modify and Delete were not logged, and the programs have neither.)",
        "eng949-write-operations",
        "RESULTS.md, first table",
        "temporary Insert",
    ),
    row(
        Rule::CheckedRefused,
        On::List,
        "A checked Codeunit.Run while a write is open raises an error; it does not return false.",
        TRIGGER_RUN,
        "results-part-b.md:105",
        "U2; runner: results-part-a.md:21-25 A0-A4, eng232-p1 RESULTS.tsv:23 Run02",
    ),
    row(
        Rule::CheckedCommits,
        On::Runner,
        "A checked Codeunit.Run that succeeds commits what it wrote. So it counts for may-commit.",
        "eng232-p1",
        "RESULTS.tsv:32",
        "Run11; eng949-write-operations RESULTS.md:36",
    ),
    row(
        Rule::CheckedRollsBack,
        On::Runner,
        "A checked Codeunit.Run that fails returns false, its rows are gone and nothing is open. So it does not count for may-commit.",
        "eng232-p1",
        "RESULTS.tsv:31",
        "Run10; eng949-write-operations RESULTS.md:37",
    ),
    row(
        Rule::ErrorRollsBack,
        On::List,
        "An error nobody catches puts the rows back to the last commit and ends the user's step. (In the client the rows were looked at for two deleted rows only.)",
        "delete-run-probe-1226",
        "results-client.md:26, 32, 38",
        "D2-D4; runner, a new row: windows-probe-1223 results/part-a.md:33-34 K3, K4",
    ),
    row(
        Rule::CommitCloses,
        On::List,
        "Commit closes; a row written after it opens again.",
        ACTION_WRITE,
        "results.md:72",
        "L3; runner: windows-probe-1223 results/part-a.md:34 K4",
    ),
    row(
        Rule::PageTriggerShares,
        On::List,
        "What the page's insert, modify or delete trigger wrote is still open in the table's triggers.",
        TRIGGER_RUN,
        "results-part-b.md:105, 128",
        "U2 (modify), U6 (delete); U3 (insert) :136, 139; a web service's insert: client-round-2 api results.md, all rows with a page trigger that writes",
    ),
    row(
        Rule::TwoDeletesShare,
        On::List,
        "A user's delete of two rows is one transaction; row 1 is finished before row 2 starts.",
        "delete-run-probe-1226",
        "results-client.md:42",
        "D1; client-round-2 part2 results-client.md:62 P7",
    ),
    row(
        Rule::ValidateCloses,
        On::List,
        "What a control's OnValidate wrote is closed before the user's save modifies the row. (On a new row BC inserts first and validates afterwards: H4 :154. A save by code closes nothing: trigger-run W1 :136.)",
        SAVE5,
        "results-client.md:129, 131",
        "H1, H3; client-round-2 part2 results-client.md: typed :139, 168, 172 V2-V4, pasted over a row :80, 84 P3, P4",
    ),
    row(
        Rule::SaveCloses,
        On::List,
        "The next row read after a user's save starts with nothing open.",
        SAVE5,
        "results-client.md:129-131",
        "H1, H2, H3; without OnAfterGetCurrRecord: client-round-2 part2 results-client.md:131 D1",
    ),
    row(
        Rule::NewRecordCloses,
        On::List,
        "What OnNewRecord wrote is closed before OnInsertRecord. (A list without DelayedInsert, one run.)",
        SAVE5,
        "results-client.md:155",
        "H5",
    ),
    row(
        Rule::RowsShareGroup,
        On::List,
        "A list reads rows in groups; what OnAfterGetRecord or a source expression wrote is open for the next row of the same group.",
        ROW_TRIGGER,
        "results.md:48, 75",
        "L1, L4; 49 rows on the screen: client-round-2 part1 results-client.md:50, 89 A2, A3; without OnAfterGetCurrRecord: part2 :135 D2",
    ),
    row(
        Rule::RowGroupEnds,
        On::List,
        "The end of a group closes; OnAfterGetCurrRecord starts with nothing open.",
        ROW_TRIGGER,
        "results.md:48, 73",
        "L1, L2; client-round-2 part1 results-client.md:50, 89 A2, A3",
    ),
    row(
        Rule::CurrentRowCloses,
        On::List,
        "What OnAfterGetCurrRecord wrote is closed before whatever comes next.",
        ROW_TRIGGER,
        "results.md:74",
        "L3",
    ),
    row(
        Rule::OpenPageCloses,
        On::List,
        "What OnOpenPage wrote is closed before the first row is read. (Only there: after an action's write the first row starts open.)",
        ROW_TRIGGER,
        "results.md:47",
        "K3; client-round-2 part1 results-client.md:75 B2",
    ),
    row(
        Rule::ActionSharesBefore,
        On::List,
        "The current row is read before an action of the same page; what that read wrote is open in the action.",
        ROW_TRIGGER,
        "results.md:48",
        "L1",
    ),
    row(
        Rule::ActionSharesAfter,
        On::List,
        "What an action wrote is open in the first row read after it, unless the action committed it (L3 :72).",
        ACTION_WRITE,
        "results.md:38, 39",
        "L1, L4",
    ),
    row(
        Rule::ActionReadEnds,
        On::List,
        "Only in the first one: that read ends the action's transaction.",
        ACTION_WRITE,
        "results.md:39",
        "L4; row-trigger-probe-1226 results.md:48 L1",
    ),
    row(
        Rule::SaveUnchangedNothing,
        On::Card,
        "CurrPage.SaveRecord does nothing when Rec equals the page's copy of the row.",
        SAVE4,
        "results.md:100",
        "B1",
    ),
    row(
        Rule::SaveChangedModifies,
        On::List,
        "CurrPage.SaveRecord with a changed value in Rec runs the page's and the table's modify triggers inside the call, also when a row read made the change. (A key changed by code runs only the rename, A1 and A2 :96-97; the programs never do that.)",
        SAVE4,
        "results.md:265, 290",
        "F1, F3; typed in a control: save-probe2-1225 results-client.md:55, card :24; card: :80 D1, save-probe5-1226 results-client.md:50 G1",
    ),
    row(
        Rule::CloseEndsAction,
        On::Card,
        "What an action wrote is closed before the closing that its CurrPage.Close asked for; the page closes after the action's end.",
        CLOSE_WRITE,
        "results-client.md:19",
        "W1",
    ),
    row(
        Rule::CloseSavesChange,
        On::Card,
        "When an action changed Rec and called CurrPage.Close, BC saves the row before OnQueryClosePage. The save starts with nothing open.",
        CLOSE_WRITE,
        "results-client.md:27",
        "W5",
    ),
    row(
        Rule::CloseSaveCloses,
        On::Card,
        "That save is closed when OnQueryClosePage starts.",
        CLOSE_WRITE,
        "results-client.md:27",
        "W5",
    ),
    row(
        Rule::CloseShares,
        On::Card,
        "What OnQueryClosePage wrote is open in OnClosePage.",
        CLOSE_WRITE,
        "results-client.md:35, 40",
        "W8, W9",
    ),
    row(
        Rule::KeyRenames,
        On::List,
        "A new key typed on a stored row renames it at once: the field's own validation, before event, extension before, table OnRename, the write, extension after, after event; no modify trigger. The key control's OnValidate runs only then.",
        ROUND_2,
        "part1 results-client.md:116",
        "C1; pasted: part2 results-client.md:47 P2; save-probe4-1226 results.md:209 (end) C3, logged under the heading E2; card: :242 (end) C1",
    ),
    row(
        Rule::KeyValidateShares,
        On::List,
        "The rename is still open in the key control's own OnValidate.",
        ROUND_2,
        "part1 results-client.md:116",
        "C1; pasted: part2 results-client.md:47 P2; card: save-probe4-1226 results.md:243 C1",
    ),
    row(
        Rule::KeyCloses,
        On::List,
        "The rename is closed when the next control's OnValidate starts.",
        ROUND_2,
        "part1 results-client.md:116",
        "C1; pasted: part2 results-client.md:47 P2; save-probe4-1226 results.md:210 C3, logged under the heading E2",
    ),
    row(
        Rule::InitCloses,
        On::List,
        "What OnInit wrote is closed before OnOpenPage.",
        ROUND_2,
        "part1 results-client.md:74",
        "B1",
    ),
    row(
        Rule::ExpressionShares,
        On::List,
        "A field's source expression is worked out after the row's OnAfterGetRecord; what that trigger wrote is open in it. (Not at the first of two reads in a row, nor at the read before an action.)",
        ROUND_2,
        "part1 results-client.md:50",
        "A2",
    ),
    row(
        Rule::ExpressionRerunCloses,
        On::List,
        "The current row's source expressions are worked out again after OnAfterGetCurrRecord, starting with nothing open; what they write there is closed before whatever comes next.",
        ROUND_2,
        "part1 results-client.md:89",
        "A3",
    ),
    row(
        Rule::KeyFieldShares,
        On::List,
        "What the key field's own OnValidate wrote is still open in the validated event, in all rename triggers and in the key control's OnValidate; on a new row in the event and the control's OnValidate.",
        ROUND_2,
        "part1 results-client.md:120, 149",
        "C2, C4; a before event's write is open in OnValidate: runner, eng949-write-operations RESULTS.md, ENG-953 table",
    ),
    row(
        Rule::NewKeyCloses,
        On::List,
        "On a new row, what the validation of the typed key wrote is closed before OnInsertRecord.",
        ROUND_2,
        "part1 results-client.md:149",
        "C4",
    ),
    row(
        Rule::KeySaveFails,
        On::List,
        "CurrPage.SaveRecord in the key control's OnValidate, after the rename, starts the rename a second time with the first still open and doesn't come back; the user's whole step is rolled back.",
        ROUND_2,
        "part1 results-client.md:167",
        "C5; card: save-probe4-1226 results.md:243 C1",
    ),
    row(
        Rule::ValueFieldShares,
        On::List,
        "What the value field's before event, own OnValidate or after event wrote is still open up to the control's OnValidate.",
        ROUND_2,
        "part2 results-client.md:139, 168, 172",
        "V2-V4 typed; P4, P6 :84, 107 pasted",
    ),
    row(
        Rule::PasteRowCloses,
        On::List,
        "A paste over rows treats them one by one; the next row starts with nothing open.",
        ROUND_2,
        "part2 results-client.md:34, 47",
        "P1, P2; new rows: P5, P6 :103, 107",
    ),
    row(
        Rule::PasteNewCloses,
        On::List,
        "A pasted new row is validated whole, key then value, before BC inserts it; what the value's validation wrote is closed before OnInsertRecord.",
        ROUND_2,
        "part2 results-client.md:103, 107",
        "P5, P6",
    ),
    row(
        Rule::ClickCloses,
        On::ListNoCurrent,
        "What the reading of the rows wrote is closed when the user clicks another row, which is read once.",
        ROUND_2,
        "part2 results-client.md:180",
        "D4",
    ),
    row(
        Rule::EditCloses,
        On::ListNoCurrent,
        "What the reading of the rows wrote is closed when the user's edit starts; the edit reads no row first.",
        ROUND_2,
        "part2 results-client.md:135",
        "D2",
    ),
    row(
        Rule::DeleteReadsRow,
        On::ListNoCurrent,
        "The user's delete of the clicked row reads it once more; what the click's read and this one wrote is open in the delete triggers.",
        ROUND_2,
        "part2 results-client.md:180",
        "D4",
    ),
    row(
        Rule::DeleteCloses,
        On::ListNoCurrent,
        "The first row read after a user's delete starts with nothing open.",
        ROUND_2,
        "part2 results-client.md:176, 180",
        "D3, D4",
    ),
    row(
        Rule::ReadOpenAtClose,
        On::ListNoCurrent,
        "What the last row read wrote is open when the page closes.",
        ROUND_2,
        "part2 results-client.md:135, 180",
        "D2, D4",
    ),
    row(
        Rule::ServiceRowsShare,
        On::Service,
        "One request that reads many rows is one transaction: what OnAfterGetRecord wrote is open in the next row's. The first row starts with nothing open.",
        ROUND_2,
        "odata results.md:14, 32",
        "E6O_List",
    ),
    row(
        Rule::ServiceCardRowsShare,
        On::ServiceCard,
        "The same on a page without a repeater.",
        ROUND_2,
        "odata results.md:15, 38",
        "E6O_Card; closed controls :12, 13",
    ),
    row(
        Rule::ServiceInsertCloses,
        On::Service,
        "Each insert by a request of its own starts with nothing open; so does each insert in one $batch without the header Isolation.",
        ROUND_2,
        "api results.md, first table",
        "two-a, two-b, batch-api, batch-plain",
    ),
    row(
        Rule::SnapshotShares,
        On::Service,
        "In one $batch with the header `Isolation: snapshot` the second insert starts with the first one's transaction still open.",
        ROUND_2,
        "api results.md, first table",
        "batch-api-snapshot, batch-plain-snapshot",
    ),
    row(
        Rule::HeaderOpenAtLine,
        On::Service,
        "One request inserts a header and its lines through an API page with the lines as a part: BC's insert of the header is still open when the first line's OnInsertRecord starts. (The header's page and table had no trigger.)",
        ROUND_2,
        "api results.md, first table",
        "one-page, one-table; deep-page, deep-table row 1",
    ),
    row(
        Rule::LinesShare,
        On::Service,
        "In such a request the second line starts with the first line's transaction still open.",
        ROUND_2,
        "api results.md, first table",
        "deep-page, deep-table row 2",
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
