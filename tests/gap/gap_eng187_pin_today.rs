//! ENG-187 step 1 (d11/d21 cluster design, `/work/.al-sem/engine-notes/d11-d21-cluster/design.md` §2.3):
//! today's d11 (`Modify` without a load) and d21 (read without a load) verdict for every shape of the design's
//! per-shape table, before steps 2-7 move any of them.
//!
//! A row that reads a global gets its own object (globals are object-wide, so two such rows would
//! share state); rows on locals and parameters share objects by theme. Each AL line carries
//! the verdict it gets TODAY as a trailing marker, `// @d11` and/or `// @d21`; an unmarked line gets none.
//! The test runs the real d11/d21 over the whole workspace and compares the (detector, file, line) set the
//! detectors report with the marked set. A later step moves a row by editing its marker, on purpose, with
//! the design's table cell named in the commit.
//!
//! Markers state today, not the goal: several rows are wrong today and a later step fixes them (each
//! object's doc line names the step and the design row).
//!
//! DISCRIMINATION (2026-12-07, master 32a8e8892; each break made with Edit, run with
//! `cargo test --test gap gap_eng187_pin_today::` (the last one with
//! `cargo test --test cli cli_eng187_edge_unknown::`), reverted, green again):
//! - `global_loads` counting a copy of a never-loaded local (`unloaded_local` made false): fails
//!   `Pin Copy Unloaded Local` only (ENG-264 (2) guard A).
//! - the load arm of `own_evidence_before` made false: stays GREEN. It decides no verdict today (see
//!   `Pin LoadArm`); ENG-264 (2) guard B has no row because none can exist.
//! - `param_loads`' `usable` made always true: fails `Pin Broken` only (so the fixture's parse error
//!   does set `parse_incomplete`).
//! - `loaded_elsewhere` reading every global, shadowed or not (`variables.globals()`): fails
//!   `Pin Shadow` only.
//! - `op_never_runs` made false: fails `AfterTextError` only.
//! - an `Error` with one argument not proven text read as terminating (`ir_walk`'s
//!   `MayRaise(Unproven::Text)` arm off): fails `AfterErrorInfo` only.
//! - `edge_unknown` made false: fails `cli_eng187_edge_unknown` (`NoEdge` reports).
//!
//! Step 3 (ENG-185, 2026-12-08): d11 no longer reports `Validate`; the three Validate rows' markers moved
//! (`ValidateModify`'s Validate, `FieldSetValidateInsert`, `TransferValidateInsert`). DISCRIMINATION:
//! `Validate` put back in d11's `MUTATING_OPS` fails (1) with exactly those three lines "reported, not
//! marked"; reverted, green.
//!
//! ENG-508 (2026-12-08): `param_loads` follows a table procedure's bare call to another procedure of its table,
//! so `ReceiverBareCall` (design row ENG-186 (2), step 4a's cell) is no longer reported; its marker moved.
//! DISCRIMINATION: `param_loads`' bare callers entry off reports exactly that line again (the same break
//! reports `ViaWrapper` in `cli_eng508_bare_calls`).
//!
//! ENG-243 (2026-12-08): a by-value RecordRef shares the caller's record (BC 28.4, bc-probes P15), so
//! `ByValueRecordRef` (design row ENG-243, step 4a's cell) is no longer reported; its marker moved.
//! DISCRIMINATION: `shares_argument` without its RecordRef arm reports exactly that line again.

use std::collections::BTreeSet;

use al_sem::engine::l5::detectors::registered_detectors;
use al_sem::engine::l5::registry::run_detectors;
use al_sem::program::model::program_calls::assemble_and_resolve_inline_program_default;

const APP_GUID: &str = "18718718-0000-4000-8000-000000000187";
const D11: &str = "d11-modify-without-get";
const D21: &str = "d21-read-without-load";

/// (detector, file, 1-based line) reported by d11/d21 over `files`.
fn reported(files: &[(String, String)]) -> BTreeSet<(String, String, u32)> {
    let resolved = assemble_and_resolve_inline_program_default(files, APP_GUID);
    let detectors: Vec<_> = registered_detectors()
        .into_iter()
        .filter(|d| d.name == D11 || d.name == D21)
        .collect();
    assert_eq!(detectors.len(), 2, "d11/d21 must each be registered once");
    run_detectors(&resolved, &detectors)
        .findings
        .iter()
        .map(|f| {
            let file = files
                .iter()
                .find(|(p, _)| f.primary_location.source_unit_id.ends_with(p.as_str()))
                .unwrap_or_else(|| {
                    panic!(
                        "finding in an unknown file: {}",
                        f.primary_location.source_unit_id
                    )
                });
            // The anchor's line is the parser's 0-based row.
            (
                f.detector.clone(),
                file.0.clone(),
                f.primary_location.start_line + 1,
            )
        })
        .collect()
}

/// (detector, file, line) the markers state.
fn marked(files: &[(String, String)]) -> BTreeSet<(String, String, u32)> {
    let mut out = BTreeSet::new();
    for (path, text) in files {
        for (i, line) in text.lines().enumerate() {
            for (marker, det) in [("@d11", D11), ("@d21", D21)] {
                if line.contains(marker) {
                    out.insert((det.to_string(), path.clone(), i as u32 + 1));
                }
            }
        }
    }
    out
}

fn line_of<'a>(files: &'a [(String, String)], path: &str, line: u32) -> &'a str {
    files
        .iter()
        .find(|(p, _)| p == path)
        .and_then(|(_, t)| t.lines().nth(line as usize - 1))
        .map(str::trim)
        .unwrap_or("?")
}

fn workspace() -> Vec<(String, String)> {
    [
        ("Tables", TABLES),
        ("Locals", LOCALS),
        ("Transfers", TRANSFERS),
        ("Copies", COPIES),
        ("Calls", CALLS),
        ("Globals", GLOBALS),
        ("GlobalCounting", GLOBAL_COUNTING),
        ("Pages", PAGES),
        ("Reports", REPORTS),
        ("Later", LATER),
        ("Extras", EXTRAS),
        ("Broken", BROKEN),
    ]
    .into_iter()
    .map(|(n, t)| (format!("src/{n}.al"), t.to_string()))
    .collect()
}

/// Every 2.3 row, plus step 1's extra guards, at today's verdict.
#[test]
fn every_design_row_holds_todays_verdict() {
    let files = workspace();
    let got = reported(&files);
    let want = marked(&files);
    let show = |s: &BTreeSet<(String, String, u32)>| -> String {
        s.iter()
            .map(|(d, p, l)| format!("  {d} {p}:{l}  {}", line_of(&files, p, *l)))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let unexpected: BTreeSet<_> = got.difference(&want).cloned().collect();
    let missing: BTreeSet<_> = want.difference(&got).cloned().collect();
    assert!(
        unexpected.is_empty() && missing.is_empty(),
        "d11/d21 moved from today's verdicts.\nreported, not marked:\n{}\nmarked, not reported:\n{}",
        show(&unexpected),
        show(&missing)
    );
}

/// The ops a row is about: the ones d11 (`Modify`; `Validate` until step 3, ENG-185) and d21 (`TestField`,
/// `CalcFields`) judge, and `Rename`, which neither judges but `RenameNeverSet`'s row is made of. `Validate`
/// stays: its rows still pin that it is silent. A hand copy of d11's and
/// d21's op lists: a step that makes either judge another op adds it here.
const ROW_OPS: [&str; 5] = ["Modify", "Validate", "TestField", "CalcFields", "Rename"];

/// A line's code: the text before a `//` that is not inside a `'...'` string.
fn code_of(line: &str) -> &str {
    let mut in_string = false;
    let bytes = line.as_bytes();
    for i in 0..bytes.len() {
        match bytes[i] {
            b'\'' => in_string = !in_string,
            b'/' if !in_string && bytes.get(i + 1) == Some(&b'/') => return &line[..i],
            _ => {}
        }
    }
    line
}

/// A lowercased code line's calls of `op` outside a `'...'` string: `X.op(` with a receiver, or a bare `op(`
/// (ENG-490: a dataitem trigger's own record) not preceded by a name character or a quote.
fn op_calls(code: &str, op: &str) -> usize {
    let call = format!("{op}(");
    code.match_indices(&call)
        .filter(|(i, _)| {
            let before = code[..*i].chars().next_back();
            code[..*i].matches('\'').count().is_multiple_of(2)
                && (before == Some('.')
                    || !before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '"'))
        })
        .count()
}

/// A page extension's layout `modify(V)` is a keyword, not a call: a line starting `modify(` with no `;`.
fn is_layout_modify(code: &str) -> bool {
    code.trim_start().starts_with("modify(") && !code.contains(';')
}

/// ENG-489 (gpt-6.2-sol and Fable after-reviews): no row passes by being skipped. A silent row is only
/// evidence when d11/d21 looked at it, so (1) every routine has a body and only `Pin Broken`'s `Broken` has
/// an incomplete parse (its parse error is that row; any other routine, a helper included, would be
/// skipped or "load nothing"), and (2) each line holds exactly as many record operations of each `ROW_OPS`
/// op as it has calls (`op_calls`: with a receiver or bare, outside strings, case-insensitive, comments
/// dropped), so no call is missing behind another on the same line; the one skipped line is the layout
/// `modify(V)` keyword, asserted to be the only one. An op the model emits under a spelling the scan cannot
/// read (spaced, split over lines) fails the equality; a call in such a spelling that the model ALSO drops
/// passes unseen (the fixtures write every call plainly). (3) `Pin Rep Loaded`'s `LoadParent`
/// loads `Parent`, so its reads report despite another routine's load.
/// DISCRIMINATION (2026-12-07): `Pin LoadArm`'s `Use` (a silent `TestField` row) made unparseable fails (1)
/// while the verdict test stays green; `Broken`'s parse error removed fails (1) (and the verdict test);
/// the collected ops made to drop `Rename` (an op missing from the model) fails (2) on `RenameNeverSet`'s
/// line only, the verdict test green; `R.Rename ('2')` (a spelling the scan cannot read) fails (2) as
/// "x0, ops x1"; `LoadParent`'s `FindFirst` removed, or moved to another record, fails (3), the verdict
/// test green.
/// ENG-490 (2026-12-08): a bare `TestField(V);` in `OnPreReport` and in a report procedure (alc refuses both,
/// AL0118; the engine makes no operation) failed (2) as "x1, ops x0" on exactly those two lines, so a counted
/// bare call the model drops fails; the layout `modify(V)` counted as a call failed (2) as "x1, ops x0"; the
/// four pinned bare reads unmarked failed the verdict test ("reported, not marked", each line); the bare
/// branch of `op_calls` disabled failed (2) as "x0, ops x1" on those four lines; its string check dropped
/// failed (2) on `LoadParent`'s `Message('Modify(V);')` only; `Pin NewRecord`'s `Rec.Modify();` made a bare
/// `Modify()` with no `;` failed the layout assert (two keyword lines); the layout line's count set to 1 for
/// `Modify` failed (2) on that line ("x1, ops x0"), so it is compared, not skipped. Each reverted, green.
#[test]
fn every_row_op_is_judged() {
    let files = workspace();
    let resolved = assemble_and_resolve_inline_program_default(&files, APP_GUID);
    let routines = &resolved.workspace.routines;
    let no_body: Vec<&str> = routines
        .iter()
        .filter(|r| !r.body_available)
        .map(|r| r.name.as_str())
        .collect();
    let incomplete: Vec<&str> = routines
        .iter()
        .filter(|r| r.parse_incomplete)
        .map(|r| r.name.as_str())
        .collect();
    assert!(
        no_body.is_empty() && incomplete == ["Broken"],
        "every routine needs a body and only `Broken` an incomplete parse: no body {no_body:?}, \
         incomplete {incomplete:?}"
    );
    let file_of = |unit: &str| {
        files
            .iter()
            .find(|(p, _)| unit.ends_with(p.as_str()))
            .map(|(p, _)| p.clone())
            .unwrap_or_else(|| panic!("an operation in an unknown file: {unit}"))
    };
    let mut ops: std::collections::BTreeMap<(String, u32, &str), usize> = Default::default();
    for o in routines.iter().flat_map(|r| r.record_operations.iter()) {
        if let Some(op) = ROW_OPS.iter().find(|op| **op == o.op) {
            let key = (
                file_of(&o.source_anchor.source_unit_id),
                o.source_anchor.start_line + 1,
                *op,
            );
            *ops.entry(key).or_default() += 1;
        }
    }
    let mut mismatched = Vec::new();
    let mut layout_modify = Vec::new();
    for (path, text) in &files {
        for (i, line) in text.lines().enumerate() {
            let n = i as u32 + 1;
            let code = code_of(line).to_lowercase();
            let layout = is_layout_modify(&code);
            if layout {
                layout_modify.push(format!("{path}:{}", line.trim()));
            }
            for op in ROW_OPS {
                // A layout keyword holds no call, so an op the model made there still fails.
                let calls = if layout {
                    0
                } else {
                    op_calls(&code, &op.to_lowercase())
                };
                let seen = ops.get(&(path.clone(), n, op)).copied().unwrap_or(0);
                if calls != seen {
                    mismatched.push(format!(
                        "{path}:{n} {op} x{calls}, ops x{seen}  {}",
                        line.trim()
                    ));
                }
            }
        }
    }
    assert!(
        mismatched.is_empty(),
        "call text and record operations disagree (a call d11/d21 never see, or an op the scan \
         cannot spell):\n{}",
        mismatched.join("\n")
    );
    // The one line read as a keyword is `Pin Plain Ext`'s layout `modify(V)`: a bare `Modify()` alone on its
    // line with no `;` (a last statement) would be read so too, so any second such line fails here.
    assert!(
        layout_modify == ["src/Pages.al:modify(V)"],
        "only `Pin Plain Ext`'s layout `modify(V)` may be skipped as a keyword: {layout_modify:?}"
    );
    // A "loaded elsewhere" row's setup: `Pin Rep Loaded`'s reads report although `LoadParent` loads.
    let rep_loaded = resolved
        .workspace
        .objects
        .iter()
        .find(|o| o.name == "Pin Rep Loaded")
        .expect("Pin Rep Loaded");
    assert!(
        routines.iter().any(|r| r.name == "LoadParent"
            && r.object_id == rep_loaded.id
            && r.record_operations
                .iter()
                .any(|o| o.op == "FindFirst" && o.record_variable_name == "Parent")),
        "`Pin Rep Loaded`'s `LoadParent` must load the dataitem `Parent`"
    );
}

const TABLES: &str = r#"
table 72000 "Pin T"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; V; Integer) { }
        field(3; Total; Decimal) { FieldClass = FlowField; CalcFormula = sum("Pin L".Amount); }
    }
    keys { key(PK; "No.") { } }

    // ENG-186 (2): A reaches the load only through a bare call.
    procedure A()
    begin
        B();
    end;

    procedure B()
    begin
        Get('1');
    end;

    procedure NoLoadProc()
    begin
        V := 1;
    end;

    // ENG-240 (2): loads only when the argument says so.
    procedure MaybeLoad(DoLoad: Boolean)
    begin
        if DoLoad then
            Get('1');
    end;
}

table 72001 "Pin L"
{
    fields
    {
        field(1; "Entry No."; Integer) { }
        field(2; Amount; Decimal) { }
    }
    keys { key(PK; "Entry No.") { } }
}

codeunit 72099 "Pin Other"
{
    procedure Work()
    begin
    end;
}
"#;

/// Locals: set, cleared, initialised, validated (2.3 rows 1-9 and the RecordRef rows).
const LOCALS: &str = r#"
codeunit 72100 "Pin Locals"
{
    procedure FieldSetModify(X: Code[20])
    var R: Record "Pin T";
    begin
        R."No." := X;
        R.Modify(); // @d11
    end;

    procedure ClearModify()
    var R: Record "Pin T";
    begin
        Clear(R);
        R.Modify(); // @d11
    end;

    procedure ClearRead()
    var R: Record "Pin T";
    begin
        Clear(R);
        R.TestField(V); // @d21
    end;

    procedure InitRead()
    var R: Record "Pin T";
    begin
        R.Init();
        R.TestField(V);
    end;

    procedure InitCalc()
    var R: Record "Pin T";
    begin
        R.Init();
        R.CalcFields(Total);
    end;

    // Step 3 (ENG-185) removed the Validate finding; the Modify stays.
    procedure ValidateModify()
    var R: Record "Pin T";
    begin
        R.Validate(V, 1);
        R.Modify(); // @d11
    end;

    // ENG-185; step 3 removed it.
    procedure FieldSetValidateInsert(X: Code[20])
    var R: Record "Pin T";
    begin
        R."No." := X;
        R.Validate(V, 1);
        R.Insert();
    end;

    procedure InitValidateInsert()
    var R: Record "Pin T";
    begin
        R.Init();
        R.Validate(V, 1);
        R.Insert();
    end;

    procedure RenameNeverSet()
    var R: Record "Pin T";
    begin
        R.Rename('2');
    end;

    // Step 6: d66.
    procedure InitModify()
    var R: Record "Pin T";
    begin
        R.Init();
        R.Modify();
    end;

    procedure ChangeCompanyModify()
    var R: Record "Pin T";
    begin
        R.ChangeCompany('Other');
        R.Modify(); // @d11
    end;

    procedure OpenModify()
    var RR: RecordRef;
    begin
        RR.Open(18);
        RR.Modify(); // @d11
    end;

    // Step 6: Close -> Empty.
    procedure GetCloseModify(Id: RecordId)
    var RR: RecordRef;
    begin
        RR.Get(Id);
        RR.Close();
        RR.Modify();
    end;
}
"#;

/// Copy, GetTable and TransferFields (2.3's transfer rows).
const TRANSFERS: &str = r#"
codeunit 72110 "Pin Transfers"
{
    // Step 6: d66.
    procedure CopyNeverLoaded()
    var R: Record "Pin T"; N: Record "Pin T";
    begin
        R.Copy(N);
        R.Modify();
    end;

    // Step 6: d66.
    procedure GetTableNeverLoaded()
    var RR: RecordRef; E: Record "Pin T";
    begin
        RR.GetTable(E);
        RR.Modify();
    end;

    // Step 4a: TransferFields carries the source's row.
    procedure TransferLoaded()
    var R: Record "Pin T"; S: Record "Pin T";
    begin
        S.Get('1');
        R.TransferFields(S);
        R.Modify(); // @d11
    end;

    procedure TransferNeverLoaded()
    var R: Record "Pin T"; N: Record "Pin T";
    begin
        R.TransferFields(N);
        R.Modify(); // @d11
    end;

    // ENG-180's Base App shape: the key stays.
    procedure GetTransferKeepKey()
    var A: Record "Pin T"; N: Record "Pin T";
    begin
        A.Get('1');
        A.TransferFields(N, false);
        A.Modify();
    end;

    procedure TransferKeepKeyIntoNew()
    var New: Record "Pin T"; Old: Record "Pin T";
    begin
        Old.Get('1');
        New.TransferFields(Old, false);
        New.Modify(); // @d11
    end;

    // Step 4a: the target takes N's Empty.
    procedure GetTransferReplaceKey()
    var A: Record "Pin T"; N: Record "Pin T";
    begin
        A.Get('1');
        A.TransferFields(N);
        A.Modify();
    end;

    // ENG-180's CreateReservEntry shape; step 3 removed it.
    procedure TransferValidateInsert()
    var NewRec: Record "Pin T"; Old: Record "Pin T";
    begin
        Old.Get('1');
        NewRec.TransferFields(Old, false);
        NewRec.Validate(V, 1);
        NewRec.Insert();
    end;
}
"#;

/// Whole-record copies, loops, asserterror (2.3's copy rows; ENG-183).
const COPIES: &str = r#"
codeunit 72120 "Pin Copies"
{
    // Step 4a.
    procedure GetClearModify()
    var A: Record "Pin T";
    begin
        A.Get('1');
        Clear(A);
        A.Modify();
    end;

    // R04; step 4a.
    procedure GetCopyTransferModify()
    var A: Record "Pin T"; N: Record "Pin T";
    begin
        A.Get('1');
        A := N;
        A.TransferFields(N);
        A.Modify();
    end;

    procedure GetCopyModify()
    var A: Record "Pin T"; N: Record "Pin T";
    begin
        A.Get('1');
        A := N;
        A.Modify(); // @d11
    end;

    // ENG-182 (3); step 4a with P16.
    procedure GetCopyMessageModify()
    var A: Record "Pin T"; N: Record "Pin T";
    begin
        A.Get('1');
        A := N;
        Message('%1', A);
        A.Modify();
    end;

    procedure LoopCopyFirstPass(X: Boolean)
    var A: Record "Pin T"; B2: Record "Pin T"; L: Record "Pin T";
    begin
        L.Get('1');
        repeat
            A := B2;
            A.Modify(); // @d11
            B2 := L;
        until X;
    end;

    // ENG-183's card class; step 4a.
    procedure GuardedPrev()
    var Prev: Record "Pin T"; Cur: Record "Pin T"; First: Boolean;
    begin
        First := true;
        if Cur.FindSet() then
            repeat
                if not First then
                    Prev.Modify(); // @d11
                Prev := Cur;
                First := false;
            until Cur.Next() = 0;
    end;

    // Step 4b, if the later-pass rule is confirmed.
    procedure LaterPassLocal(X: Boolean)
    var A: Record "Pin T"; N: Record "Pin T";
    begin
        A.Get('1');
        repeat
            A.Modify();
            A := N;
        until X;
    end;

    procedure LoopCopyWithCall(C: Boolean; X: Boolean)
    var A: Record "Pin T"; B2: Record "Pin T"; L: Record "Pin T";
    begin
        L.Get('1');
        repeat
            if C then
                Log();
            A := B2;
            A.Modify(); // @d11
            B2 := L;
        until X;
    end;

    // Step 4a.
    procedure AssertErrorThenCopy()
    var A: Record "Pin T"; N: Record "Pin T";
    begin
        A.Get('1');
        asserterror Foo();
        A := N;
        A.Modify();
    end;

    procedure AssertErrorLoader()
    var A: Record "Pin T";
    begin
        asserterror LoadThenRaise(A);
        A.Modify();
    end;

    local procedure Log()
    begin
    end;

    local procedure Foo()
    begin
        Error('Stop');
    end;

    local procedure LoadThenRaise(var A: Record "Pin T")
    begin
        A.Get('1');
        Error('Stop');
    end;
}
"#;

/// Calls the record is handed to or called on (2.3's call rows).
const CALLS: &str = r#"
codeunit 72130 "Pin Calls"
{
    var
        M: Codeunit "Pin Missing";

    // Step 4a: a by-reference platform argument is unknown.
    procedure RunModify()
    var R: Record "Pin T";
    begin
        Codeunit.Run(Codeunit::"Pin Other", R);
        R.Modify(); // @d11
    end;

    // Step 4a: a copy from another parameter is unknown.
    procedure CopyBetweenParams()
    var X: Record "Pin T"; Y: Record "Pin T";
    begin
        Y.Get('1');
        P(X, Y);
        X.Modify(); // @d11
    end;

    // Step 4a: unknown.
    procedure UnresolvedLoad()
    var R: Record "Pin T";
    begin
        M.Load(R);
        R.Modify(); // @d11
    end;

    // Step 4a: an opaque value.
    procedure OpaqueValue()
    var A: Record "Pin T";
    begin
        A := F();
        A.Modify(); // @d11
    end;

    // ENG-243; fixed by ENG-243 (design step 4a's cell).
    procedure ByValueRecordRef()
    var RR: RecordRef;
    begin
        Load(RR);
        RR.Modify();
    end;

    // ENG-186 (2); fixed by ENG-508 (design step 4a's cell).
    procedure ReceiverBareCall()
    var X: Record "Pin T";
    begin
        X.A();
        X.Modify();
    end;

    // A callee pointing its by-var RecordRef at a record (`param_loads`' platform-loader seed, ENG-488).
    procedure GetTableByHelper()
    var RR: RecordRef;
    begin
        PointAt(RR);
        RR.Modify();
    end;

    local procedure PointAt(var RR: RecordRef)
    var E: Record "Pin T";
    begin
        RR.GetTable(E);
    end;

    local procedure P(var A: Record "Pin T"; var B: Record "Pin T")
    begin
        A := B;
    end;

    local procedure F(): Record "Pin T"
    var Z: Record "Pin T";
    begin
        Z.Get('1');
        exit(Z);
    end;

    local procedure Load(R: RecordRef)
    begin
        R.Open(18);
        R.FindFirst();
    end;
}
"#;

/// Globals: ENG-188 (1)-(4), P1-2, `LoadG`, after-review P3-1, re-entry.
const GLOBALS: &str = r#"
// ENG-188 (1); step 4b.
codeunit 72140 "Pin G1"
{
    var G: Record "Pin T";

    procedure Seed()
    begin
        G.Get('1');
    end;

    procedure Use(B: Boolean)
    begin
        if B then
            Clear(G);
        G.TestField(V); // @d21
    end;
}

// ENG-188 (2); step 4b.
codeunit 72141 "Pin G2"
{
    var G: Record "Pin T";

    procedure Seed()
    begin
        G.Get('1');
    end;

    procedure Use()
    var E: Record "Pin T";
    begin
        Clear(G);
        E := G;
        E.TestField(V);
    end;
}

// ENG-188 (3); step 4b.
codeunit 72142 "Pin G3"
{
    var J: Record "Pin T"; Never: Record "Pin T";

    procedure CopyIt()
    begin
        J := Never;
    end;

    procedure Use()
    begin
        J.TestField(V);
    end;
}

// ENG-188 (4), `LoopTail`; step 4b.
codeunit 72143 "Pin G4"
{
    var G: Record "Pin T";

    procedure Seed()
    begin
        G.Get('1');
    end;

    procedure LoopTail()
    var L: Record "Pin T"; I: Integer;
    begin
        for I := 1 to 2 do begin
            G.TestField(V);
            G := L;
        end;
    end;
}

// P1-2 (a): stays silent.
codeunit 72144 "Pin P12a"
{
    var G: Record "Pin T";

    trigger OnRun()
    begin
        Init();
        Use();
    end;

    local procedure Init()
    begin
        G.Get('1');
    end;

    local procedure Use()
    begin
        G.TestField(V);
    end;
}

// P1-2 (b): stays silent.
codeunit 72145 "Pin P12b"
{
    var G: Record "Pin T";

    procedure A()
    begin
        G.Get('1');
        Helper();
        Clear(G);
    end;

    local procedure Helper()
    begin
        G.TestField(V);
    end;
}

// `LoadG`: wrong today; step 4b.
codeunit 72146 "Pin LoadG"
{
    var G: Record "Pin T";

    procedure Use()
    begin
        Clear(G);
        LoadG();
        G.TestField(V); // @d21
    end;

    local procedure LoadG()
    begin
        G.Get('1');
    end;
}

// `NoLoad`: stays d21.
codeunit 72147 "Pin NoLoad"
{
    var G: Record "Pin T";

    procedure Seed()
    begin
        G.Get('1');
    end;

    procedure Use()
    begin
        Clear(G);
        NoLoad();
        G.TestField(V); // @d21
    end;

    local procedure NoLoad()
    begin
    end;
}

// After-review P3-1. Design 2.3 first said d21 today, through the load arm of `own_evidence_before`
// (corrected to silent at step 1); it is SILENT today, and not through that arm: the `Get` stands before in text (`loaded_textually`) and the
// walk enters a global as "may be loaded", so `no_load_needed` answers `Loaded` before the arm is asked.
codeunit 72148 "Pin P31"
{
    var G: Record "Pin T";

    procedure Seed()
    begin
        G.Get('1');
    end;

    procedure Use(B: Boolean)
    begin
        if B then begin
            G.Get('1');
            exit;
        end;
        G.TestField(V);
    end;
}

// ENG-264 (2) guard B, the load arm of `own_evidence_before`: it decides NO verdict today, so no row
// can pin it. That arm counts only when the walk says "not loaded" (else `no_load_needed` answers
// `Loaded` first), and for a global (entered as "may be loaded") the walk says so only after a copy of
// a never-loaded record (`may_load.rs`'s module doc: the one thing that unloads), which the copy arm
// already reads. Proof (2026-12-07): the arm made `false`, this row and every other stay as marked.
// This row is the one candidate outside the copy arm (an opaque value, `G := F()`): silent either way.
// Step 4b deletes the arm.
codeunit 72151 "Pin LoadArm"
{
    var G: Record "Pin T";

    procedure Seed()
    begin
        G.Get('1');
    end;

    procedure Use()
    begin
        G.Get('1');
        G := F();
        G.TestField(V);
    end;

    local procedure F(): Record "Pin T"
    var Z: Record "Pin T";
    begin
        exit(Z);
    end;
}

// Not re-enterable: a static subscriber is no re-entry point.
codeunit 72149 "Pin Static"
{
    var G: Record "Pin T"; Other: Codeunit "Pin Other";

    procedure Seed()
    begin
        G.Get('1');
    end;

    procedure Use()
    begin
        Clear(G);
        Other.Work();
        G.TestField(V); // @d21
    end;

    [EventSubscriber(ObjectType::Table, Database::"Pin T", 'OnAfterInsertEvent', '', false, false)]
    local procedure OnInsert(var Rec: Record "Pin T")
    begin
    end;
}

// SingleInstance: step 4b joins the re-entry.
codeunit 72150 "Pin Single"
{
    SingleInstance = true;

    var G: Record "Pin T"; Other: Codeunit "Pin Other";

    procedure Seed()
    begin
        G.Get('1');
    end;

    procedure Use()
    begin
        Clear(G);
        Other.Work();
        G.TestField(V); // @d21
    end;
}

// `ClearAll(); G.TestField(X);` (G loaded elsewhere): silent today (`loaded_elsewhere`); step 6 makes
// `ClearAll` empty the object's records, so it moves to d21 (ENG-489, sol after-review).
codeunit 72152 "Pin ClearAll"
{
    var G: Record "Pin T";

    procedure Seed()
    begin
        G.Get('1');
    end;

    procedure Use()
    begin
        ClearAll();
        G.TestField(V);
    end;
}
"#;

/// `global_loads`' counting rows: G's only other touch, then a read in another routine.
const GLOBAL_COUNTING: &str = r#"
codeunit 72160 "Pin GC TransferLoaded"
{
    var G: Record "Pin T";

    procedure Other()
    var S: Record "Pin T";
    begin
        S.Get('1');
        G.TransferFields(S);
    end;

    procedure Use()
    begin
        G.TestField(V);
    end;
}

// Step 4b.
codeunit 72161 "Pin GC TransferNever"
{
    var G: Record "Pin T";

    procedure Other()
    var S: Record "Pin T";
    begin
        G.TransferFields(S);
    end;

    procedure Use()
    begin
        G.TestField(V);
    end;
}

// Step 4b: identity summary.
codeunit 72162 "Pin GC ByVar"
{
    var G: Record "Pin T";

    procedure Other()
    begin
        Helper(G);
    end;

    procedure Use()
    begin
        G.TestField(V);
    end;

    local procedure Helper(var R: Record "Pin T")
    begin
        R.V := 1;
    end;
}

// Step 4b.
codeunit 72163 "Pin GC Receiver"
{
    var G: Record "Pin T";

    procedure Other()
    begin
        G.NoLoadProc();
    end;

    procedure Use()
    begin
        G.TestField(V);
    end;
}

codeunit 72164 "Pin GC Platform"
{
    var G: Record "Pin T";

    procedure Other(): Text
    begin
        exit(Format(G));
    end;

    procedure Use()
    begin
        G.TestField(V);
    end;
}

codeunit 72165 "Pin GC TwoGlobals"
{
    var G: Record "Pin T"; L: Record "Pin T";

    procedure SeedL()
    begin
        L.Get('1');
    end;

    procedure CopyIt()
    begin
        G := L;
    end;

    procedure Use()
    begin
        G.TestField(V);
    end;
}
"#;

/// Page rows: `Rec` in triggers and procedures, `GetRecord`, `OnNewRecord`, the page extension.
const PAGES: &str = r#"
// Step 4b: LoadRec's object-variable summary gives a row.
page 72200 "Pin LoadRec"
{
    SourceTable = "Pin T";

    trigger OnOpenPage()
    begin
        LoadRec();
        Rec.TestField(V); // @d21
    end;

    local procedure LoadRec()
    begin
        Rec.FindFirst();
    end;
}

// A source-table page with no trigger: its procedures read the page's row.
page 72201 "Pin Plain"
{
    SourceTable = "Pin T";

    layout
    {
        area(Content)
        {
            field(V; Rec.V) { }
        }
    }

    procedure ReadRec()
    begin
        Rec.TestField(V);
    end;
}

// Step 7 per P24.
page 72202 "Pin Close"
{
    SourceTable = "Pin T";

    trigger OnQueryClosePage(CloseAction: Action): Boolean
    begin
        Rec.TestField(V); // @d21
    end;

    trigger OnClosePage()
    begin
        Rec.TestField(V); // @d21
    end;

    trigger OnFindRecord(Which: Text): Boolean
    begin
        Rec.TestField(V); // @d21
    end;

    trigger OnNextRecord(Steps: Integer): Integer
    begin
        Rec.TestField(V); // @d21
    end;
}

// Step 7 per 2.7 (4).
page 72203 "Pin Open"
{
    SourceTable = "Pin T";

    trigger OnOpenPage()
    begin
        Rec.TestField(V); // @d21
    end;
}

page 72204 "Pin Init"
{
    SourceTable = "Pin T";

    trigger OnInit()
    begin
        Rec.TestField(V); // @d21
    end;
}

// Step 4a: R takes the page Rec's set.
page 72205 "Pin GetRecord"
{
    SourceTable = "Pin T";

    procedure ReadSelected()
    var R: Record "Pin T";
    begin
        CurrPage.GetRecord(R);
        R.TestField(V); // @d21
    end;
}

// Step 6: d66.
page 72206 "Pin NewRecord"
{
    SourceTable = "Pin T";

    trigger OnNewRecord(BelowxRec: Boolean)
    begin
        Rec.Modify();
    end;
}

pageextension 72250 "Pin Plain Ext" extends "Pin Plain"
{
    layout
    {
        modify(V)
        {
            // ENG-264 (1); step 4b with P11.
            trigger OnAfterValidate()
            begin
                Rec.TestField(V); // @d21
            end;
        }
    }

    // Step 7: the base page's OnOpenPage ran first.
    trigger OnOpenPage()
    begin
        Rec.TestField(V); // @d21
    end;
}
"#;

/// Report rows: dataitem records in report triggers and procedures.
const REPORTS: &str = r#"
report 72300 "Pin Rep"
{
    ProcessingOnly = true;

    dataset
    {
        dataitem(Parent; "Pin T")
        {
            dataitem(Child; "Pin L")
            {
                // Step 4b: dataitem_path.
                trigger OnAfterGetRecord()
                begin
                    Parent.TestField(V); // @d21
                end;
            }

            // ENG-490: the bare reads (the dataitem's own record) report as the named ones do.
            trigger OnPreDataItem()
            begin
                Parent.TestField(V); // @d21
                TestField(V); // @d21
            end;

            trigger OnPostDataItem()
            begin
                Parent.TestField(V); // @d21
                TestField(V); // @d21
            end;
        }
    }

    trigger OnPreReport()
    begin
        Parent.TestField(V); // @d21
    end;

    // 2.3's report-procedure cell, decided by this pin at step 1: d21.
    procedure ReadParent()
    begin
        Parent.TestField(V); // @d21
    end;
}

// 2.3's cell, decided by this pin at step 1: a dataitem record another routine of the report loads. A
// dataitem name is no global for `loaded_elsewhere`, so every read still reports: the three triggers
// (`OnPreDataItem`, `OnPostDataItem`, `OnPreReport`) and the procedure. ENG-490: the bare reads too (the
// dataitem triggers' own record; alc 18.0.41 refuses a bare read in `OnPreReport` or a report procedure,
// AL0118, and the engine makes no operation for one, so they have no row).
report 72302 "Pin Rep Loaded"
{
    ProcessingOnly = true;

    dataset
    {
        dataitem(Parent; "Pin T")
        {
            trigger OnPreDataItem()
            begin
                Parent.TestField(V); // @d21
                TestField(V); // @d21
            end;

            trigger OnPostDataItem()
            begin
                Parent.TestField(V); // @d21
                TestField(V); // @d21
            end;
        }
    }

    trigger OnPreReport()
    begin
        Parent.TestField(V); // @d21
    end;

    procedure LoadParent()
    begin
        Parent.FindFirst();
        Message('Modify(V);'); // an op word in a string is no call (`op_calls`)
    end;

    procedure ReadParent()
    begin
        Parent.TestField(V); // @d21
    end;
}

// ENG-186 (1); step 4b.
report 72301 "Pin Entry"
{
    ProcessingOnly = true;

    dataset
    {
        dataitem(Entry; "Pin T")
        {
            trigger OnAfterGetRecord()
            begin
                Entry.CalcFields(Total); // @d21
            end;
        }
    }
}
"#;

/// Shapes later steps report (5: ENG-237, ENG-181; 7: ENG-240): silent today.
const LATER: &str = r#"
codeunit 72400 "Pin Later"
{
    // ENG-237; step 5.
    procedure NestedTernary(B: Boolean; C: Boolean)
    var A: Record "Pin T"; Ok: Boolean;
    begin
        Ok := B ? (C ? A.Get('1') : false) : A.Modify();
    end;

    procedure TernaryCondition(B: Boolean)
    var A: Record "Pin T";
    begin
        if B ? A.Get('1') : false then
            exit;
        A.Modify();
    end;

    procedure CaseOverTestedOp()
    var A: Record "Pin T";
    begin
        case A.Get('1') of
            true:
                exit;
        end;
        A.Modify();
    end;

    // ENG-181; step 5 keeps it silent.
    procedure CasePatternLoad()
    var A: Record "Pin T";
    begin
        case true of
            A.Get('1'):
                A.V := 1;
        end;
        A.Modify();
    end;

    // ENG-240 (2); step 7.
    procedure ArgumentOff()
    var E: Record "Pin T";
    begin
        E.MaybeLoad(false);
        E.TestField(V);
    end;
}

// ENG-240 (1); step 7.
codeunit 72401 "Pin Order"
{
    var G: Record "Pin T";

    trigger OnRun()
    begin
        Use();
    end;

    procedure Seed()
    begin
        G.Get('10000');
    end;

    procedure Use()
    begin
        G.TestField(V);
    end;
}

// ENG-240 (3); step 7.
page 72402 "Pin Before Row"
{
    SourceTable = "Pin T";

    trigger OnOpenPage()
    begin
        Q();
    end;

    local procedure Q()
    begin
        Rec.TestField(V);
    end;
}

// ENG-240 (4); step 7: d67.
page 72403 "Pin Result Ignored"
{
    SourceTable = "Pin T";

    procedure Act()
    begin
        Load(Rec);
        Rec.Modify();
    end;

    local procedure Load(var R: Record "Pin T"): Boolean
    begin
        if R.V = 0 then
            exit(false);
        exit(R.Get('1'));
    end;
}
"#;

/// `usable` (ENG-264 (3), `mod.rs` `param_loads`): a resolved callee whose parse is incomplete loads
/// nothing, so the `Get` in its body does not count. Step 4a makes it unknown. Its own file, so the
/// parse error touches no other row.
const BROKEN: &str = r#"
codeunit 72600 "Pin Broken"
{
    procedure UseBroken()
    var R: Record "Pin T";
    begin
        Broken(R);
        R.Modify(); // @d11
    end;

    local procedure Broken(var R: Record "Pin T")
    begin
        R.Get('1');
        R.V := ;
    end;
}
"#;

/// Step 1's extra guards (ENG-264 (2) (3)).
const EXTRAS: &str = r#"
// ENG-264 (2) guard A: `global_loads` does not count a copy of a never-loaded local.
codeunit 72500 "Pin Copy Unloaded Local"
{
    var G: Record "Pin T";

    procedure Other()
    var L: Record "Pin T";
    begin
        G := L;
    end;

    procedure Use()
    begin
        G.TestField(V); // @d21
    end;
}

// ENG-264 (3): a local shadowing a global another routine loads.
codeunit 72501 "Pin Shadow"
{
    var G: Record "Pin T";

    procedure Seed()
    begin
        G.Get('1');
    end;

    procedure Use()
    var G: Record "Pin T";
    begin
        G.TestField(V); // @d21
    end;
}

// ENG-264 (3): the operation after `Error`.
codeunit 72502 "Pin After Error"
{
    procedure AfterTextError()
    var R: Record "Pin T";
    begin
        Error('Stop');
        R.Modify();
    end;

    procedure AfterErrorInfo(EI: ErrorInfo)
    var R: Record "Pin T";
    begin
        Error(EI);
        R.Modify(); // @d11
    end;
}

// ENG-264 (3): `Rec` in a `TableNo` codeunit's other procedure. ENG-246 measured that BC binds no
// implicit `Rec` outside `OnRun`, so `Other` does not compile. The engine still makes a `Rec` operation
// there and, `is_run_rec` taking `OnRun` only, reports it: a verdict no compiling code reaches.
codeunit 72503 "Pin TableNo"
{
    TableNo = "Pin T";

    trigger OnRun()
    begin
        Rec.TestField(V);
    end;

    procedure Other()
    begin
        Rec.TestField(V); // @d21
    end;
}
"#;
