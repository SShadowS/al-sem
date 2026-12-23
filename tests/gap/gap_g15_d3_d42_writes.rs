//! Gap G-15 (docs/engine-gaps.md): d3/d42 fire on field WRITES, post-Init
//! accesses, and PK fields.
//!
//! `d3-missing-setloadfields` must NOT fire when:
//!   (a) the only fields touched after the retrieval are assignment WRITE
//!       targets (`Rec.Field := ...` — construction/update writes need no
//!       SetLoadFields), including the `if not Rec.Get then begin Init; ...;
//!       Insert end` construct shape,
//!   (b) an intervening `Init()` / `Clear(Rec)` resets the buffer between the
//!       retrieval and the access — the access reads the constructed buffer,
//!       not the loaded row.
//!
//! `d42-cross-call-wrong-setloadfields` must NOT fire when the only fields the
//! callee requires loaded at entry are PRIMARY-KEY fields (the PK is always
//! loaded regardless of SetLoadFields — the same exclusion G-12 added to d3).
//!
//! Suppression signals (exact, structural):
//!   (a) a field access whose (position, member name) matches a recorded
//!       assignment LHS is the write target — excluded from the witness set;
//!   (b) `Init` record ops and `Clear(<var>)` bare calls close the post-
//!       retrieval access window (like Reset/Copy/TransferFields);
//!   (c) the callee's required-at-entry set minus the PK (first key) fields.
//! Everything else keeps firing (control cases below).
//!
//! Drives the REAL detectors over inline AL workspaces (mirrors
//! `tests/gap_g12_d3_refinements.rs`).

use al_sem::engine::l5::detectors::registered_detectors;
use al_sem::engine::l5::finding::Finding;
use al_sem::engine::l5::registry::run_detectors;
use al_sem::program::model::program_calls::assemble_and_resolve_inline_program_default;

const APP_GUID: &str = "11111111-0000-0000-0000-000000g15abc";

/// Run ONLY the named detector over an inline workspace.
fn run_detector(name: &str, files: &[(String, String)]) -> Vec<Finding> {
    let resolved = assemble_and_resolve_inline_program_default(files, APP_GUID);
    let detectors: Vec<_> = registered_detectors()
        .into_iter()
        .filter(|d| d.name == name)
        .collect();
    assert_eq!(detectors.len(), 1, "{name} must be registered exactly once");
    run_detectors(&resolved, &detectors).findings
}

fn run_d3(files: &[(String, String)]) -> Vec<Finding> {
    run_detector("d3-missing-setloadfields", files)
}

fn run_d42(files: &[(String, String)]) -> Vec<Finding> {
    run_detector("d42-cross-call-wrong-setloadfields", files)
}

fn al(name: &str, body: &str) -> (String, String) {
    (format!("src/{name}.al"), body.to_string())
}

/// Fixture table: PK `"No."` (key 0), normal `Description` / `"Unit Price"`.
const TABLE_SRC: &str = r#"
table 50160 "G15 Item"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Description; Text[100]) { }
        field(3; "Unit Price"; Decimal) { }
    }
    keys { key(PK; "No.") { } }
}
"#;

fn findings_on(findings: &[Finding], routine: &str) -> Vec<Finding> {
    findings
        .iter()
        .filter(|f| f.root_cause.contains(routine))
        .cloned()
        .collect()
}

// --- (a) field WRITES after the retrieval → no d3 -------------------------------

/// The G-15 evidence shape: `if not Get then begin Init; <writes>; Insert end`.
/// Description is WRITTEN (construction), never read — no SetLoadFields needed.
#[test]
fn write_after_failed_get_then_construct_is_suppressed() {
    let cu_src = r#"
codeunit 50160 "G15 Ensure"
{
    procedure EnsureExists(ItemNo: Code[20])
    var Item: Record "G15 Item";
    begin
        if not Item.Get(ItemNo) then begin
            Item.Init();
            Item.Description := 'New item';
            Item.Insert();
        end;
    end;
}
"#;
    let findings = run_d3(&[al("G15Item", TABLE_SRC), al("G15Ensure", cu_src)]);
    assert!(
        findings.is_empty(),
        "fields WRITTEN after a failed Get (construct-and-Insert) are not reads — \
         no SetLoadFields needed, no d3. findings: {findings:#?}"
    );
}

/// Pure write signal, no Init: Get then assign-and-Modify. The only post-Get
/// field touch is the assignment TARGET — a write, not a read.
#[test]
fn field_write_without_init_is_suppressed() {
    let cu_src = r#"
codeunit 50161 "G15 Update"
{
    procedure RenameIt(ItemNo: Code[20])
    var Item: Record "G15 Item";
    begin
        Item.Get(ItemNo);
        Item.Description := 'Updated';
        Item.Modify();
    end;
}
"#;
    let findings = run_d3(&[al("G15Item", TABLE_SRC), al("G15Update", cu_src)]);
    assert!(
        findings.is_empty(),
        "an assignment WRITE target after a Get is not a read — no d3. \
         findings: {findings:#?}"
    );
}

// --- (b) Init / Clear resets the buffer → no d3 ----------------------------------

/// FindLast-then-construct: `Init()` resets the buffer, the writes build a new
/// row. Nothing reads the loaded row.
#[test]
fn init_then_writes_after_findlast_is_suppressed() {
    let cu_src = r#"
codeunit 50162 "G15 Append"
{
    procedure AppendItem()
    var Item: Record "G15 Item";
    begin
        Item.FindLast();
        Item.Init();
        Item.Description := 'Appended';
        Item.Insert();
    end;
}
"#;
    let findings = run_d3(&[al("G15Item", TABLE_SRC), al("G15Append", cu_src)]);
    assert!(
        findings.is_empty(),
        "Init resets the buffer and the later fields are writes — no d3. \
         findings: {findings:#?}"
    );
}

/// Isolates the Init signal: a READ after `Init()` reads the initialised
/// in-memory buffer, not the loaded row — the prior FindLast load is irrelevant.
#[test]
fn read_after_init_is_suppressed() {
    let cu_src = r#"
codeunit 50163 "G15 ReadInit"
{
    procedure ReadAfterInit(): Text
    var Item: Record "G15 Item";
    begin
        Item.FindLast();
        Item.Init();
        exit(Item.Description);
    end;
}
"#;
    let findings = run_d3(&[al("G15Item", TABLE_SRC), al("G15ReadInit", cu_src)]);
    assert!(
        findings.is_empty(),
        "a read after Init() reads the initialised buffer, not the loaded row — \
         no d3. findings: {findings:#?}"
    );
}

/// `Clear(Rec)` resets the variable entirely — same buffer-reset semantics.
#[test]
fn read_after_clear_is_suppressed() {
    let cu_src = r#"
codeunit 50164 "G15 ReadClear"
{
    procedure ReadAfterClear(ItemNo: Code[20]): Text
    var Item: Record "G15 Item";
    begin
        Item.Get(ItemNo);
        Clear(Item);
        exit(Item.Description);
    end;
}
"#;
    let findings = run_d3(&[al("G15Item", TABLE_SRC), al("G15ReadClear", cu_src)]);
    assert!(
        findings.is_empty(),
        "a read after Clear(Rec) reads a cleared buffer, not the loaded row — \
         no d3. findings: {findings:#?}"
    );
}

// --- (c) d42: callee requires only PK fields → no d42 ---------------------------

#[test]
fn d42_pk_only_cross_call_is_suppressed() {
    let cu_src = r#"
codeunit 50165 "G15 D42 Pk"
{
    procedure ForwardNarrowed(): Code[20]
    var Item: Record "G15 Item";
    begin
        Item.SetLoadFields(Description);
        if Item.FindFirst() then
            exit(ReadPk(Item));
    end;

    local procedure ReadPk(var Item: Record "G15 Item"): Code[20]
    begin
        exit(Item."No.");
    end;
}
"#;
    let findings = run_d42(&[al("G15Item", TABLE_SRC), al("G15D42Pk", cu_src)]);
    assert!(
        findings.is_empty(),
        "the PK is always loaded regardless of SetLoadFields — a callee requiring \
         only PK fields causes no extra round-trip, no d42. findings: {findings:#?}"
    );
}

// --- CONTROLS: genuine reads must STILL fire -------------------------------------

/// A genuine READ of a non-PK normal field with no SetLoadFields → d3 fires.
#[test]
fn control_normal_field_read_still_fires_d3() {
    let cu_src = r#"
codeunit 50166 "G15 Control"
{
    procedure ReadDesc(ItemNo: Code[20]): Text
    var Item: Record "G15 Item";
    begin
        Item.Get(ItemNo);
        exit(Item.Description);
    end;
}
"#;
    let findings = run_d3(&[al("G15Item", TABLE_SRC), al("G15Control", cu_src)]);
    let hits = findings_on(&findings, "ReadDesc");
    assert!(
        !hits.is_empty(),
        "a genuine read of a normal non-PK field with no SetLoadFields must still \
         fire d3 (suppression-direction guard). findings: {findings:#?}"
    );
}

/// A READ on the assignment's RHS keeps firing even though the LHS is a write:
/// `Item.Description := Format(Item."Unit Price")` READS "Unit Price".
#[test]
fn control_read_on_assignment_rhs_still_fires_d3() {
    let cu_src = r#"
codeunit 50167 "G15 RhsRead"
{
    procedure CopyPrice(ItemNo: Code[20])
    var Item: Record "G15 Item";
    begin
        Item.Get(ItemNo);
        Item.Description := Format(Item."Unit Price");
        Item.Modify();
    end;
}
"#;
    let findings = run_d3(&[al("G15Item", TABLE_SRC), al("G15RhsRead", cu_src)]);
    let hits = findings_on(&findings, "CopyPrice");
    assert!(
        !hits.is_empty(),
        "the RHS read of \"Unit Price\" is a genuine read — the LHS write \
         exclusion must not mask it. findings: {findings:#?}"
    );
    assert!(
        hits.iter()
            .any(|f| f.root_cause.contains("unit price") && !f.root_cause.contains("description")),
        "the missing-field list must name the READ field only (the written field \
         is excluded). findings: {hits:#?}"
    );
}

/// A read BETWEEN the retrieval and the Init is still a read of the loaded row.
#[test]
fn control_read_before_init_still_fires_d3() {
    let cu_src = r#"
codeunit 50168 "G15 PreInit"
{
    procedure ReadThenInit(): Text
    var
        Item: Record "G15 Item";
        Desc: Text;
    begin
        Item.FindLast();
        Desc := Item.Description;
        Item.Init();
        exit(Desc);
    end;
}
"#;
    let findings = run_d3(&[al("G15Item", TABLE_SRC), al("G15PreInit", cu_src)]);
    let hits = findings_on(&findings, "ReadThenInit");
    assert!(
        !hits.is_empty(),
        "a read BEFORE the Init still reads the loaded row — the Init window \
         close must not suppress it. findings: {findings:#?}"
    );
}

// --- d42 / d36: platform members and an empty SetLoadFields() --------------------

/// d42's findings for a routine `Run` with body `body` over the table `fields` plus "No." (key).
/// `body` may hand `Item` to the readers below.
fn d42_run(extra_field: &str, body: &str) -> Vec<Finding> {
    let table = format!(
        "table 50169 \"G15 Row\"\n{{\n    fields\n    {{\n        field(1; \"No.\"; Code[20]) {{ }}\n        field(2; Name; Text[50]) {{ }}\n        field(3; Amount; Decimal) {{ }}\n        {extra_field}\n    }}\n    keys {{ key(PK; \"No.\") {{ }} }}\n}}\n"
    );
    let cu = format!(
        r#"
codeunit 50169 "G15 Rows"
{{
    procedure Run()
    var
        Item: Record "G15 Row";
    begin
        {body}
    end;

    local procedure ReadsId(var P: Record "G15 Row")
    begin
        Message(Format(P.RecordId));
    end;

    local procedure ReadsIsolation(var P: Record "G15 Row")
    begin
        Message(Format(P.ReadIsolation));
    end;

    local procedure ReadsIdAndAmount(var P: Record "G15 Row")
    begin
        Message(Format(P.RecordId) + Format(P.Amount));
    end;

    local procedure ReadsUnknown(var P: Record "G15 Row")
    begin
        Message(Format(P."Not Loaded Ext Field"));
    end;

    local procedure ReadsCaption(var P: Record "G15 Row")
    begin
        Message(Format(P.Caption));
    end;

    local procedure ReadsAmount(var P: Record "G15 Row")
    begin
        Message(Format(P.Amount));
    end;
}}
"#
    );
    findings_on(
        &run_d42(&[al("G15Row", &table), al("G15Rows", &cu)]),
        "Run narrowed",
    )
}

/// A platform member read without parentheses is no field to load. Break: drop
/// `!platform_member(&name)` -> both rows fire.
#[test]
fn d42_a_platform_member_needs_no_load() {
    for reader in ["ReadsId", "ReadsIsolation"] {
        let body = format!(
            "Item.SetLoadFields(Name);\n        Item.FindFirst();\n        {reader}(Item);"
        );
        let hits = d42_run("", &body);
        assert!(hits.is_empty(), "{reader}: {hits:#?}");
    }
}

/// What stays: a field beside the member, a field with the member's name, and a name the table
/// does not know (an extension that is not loaded). Breaks: `platform_member` answers true for
/// every name -> all rows go silent; the table is not asked -> the second row does;
/// the member catalog is not asked -> the third does; a RecordRef's names count too
/// (`record_builtin_access`) -> the last does, a field `Caption` of an extension not loaded.
#[test]
fn d42_a_field_beside_or_named_as_a_platform_member_still_fires() {
    for (extra, reader, names, not) in [
        ("", "ReadsIdAndAmount", "reads Amount", "RecordId"),
        (
            "field(4; ReadIsolation; Integer) { }",
            "ReadsIsolation",
            "reads ReadIsolation",
            "Amount",
        ),
        ("", "ReadsUnknown", "reads Not Loaded Ext Field", "Amount"),
        ("", "ReadsCaption", "reads Caption", "Amount"),
    ] {
        let body = format!(
            "Item.SetLoadFields(Name);\n        Item.FindFirst();\n        {reader}(Item);"
        );
        let hits = d42_run(extra, &body);
        assert_eq!(hits.len(), 1, "{reader}: {hits:#?}");
        assert!(hits[0].root_cause.contains(names), "{}", hits[0].root_cause);
        assert!(!hits[0].root_cause.contains(not), "{}", hits[0].root_cause);
    }
}

/// `SetLoadFields()` loads every field. Break: drop d42's empty arm -> every row fires.
#[test]
fn d42_an_empty_setloadfields_clears_the_list() {
    for body in [
        "Item.SetLoadFields(); Item.FindFirst(); ReadsAmount(Item);",
        "Item.SetLoadFields(Name); Item.SetLoadFields(); Item.FindFirst(); ReadsAmount(Item);",
        "Item.SetLoadFields(Name); Item.FindFirst(); Item.SetLoadFields(); Item.FindFirst(); ReadsAmount(Item);",
    ] {
        let hits = d42_run("", body);
        assert!(hits.is_empty(), "{body}: {hits:#?}");
    }
}

/// What stays: the row in hand is still the narrow one. Breaks: the empty arm sets
/// `Pending::None` -> the first two rows go silent; it keeps `pending` instead of `row` -> the
/// second does; `clears` is not dropped by a later `SetLoadFields(Name)` -> the third does;
/// `clears` is not read for `AddLoadFields` -> the fourth names `Name` as loaded.
#[test]
fn d42_an_empty_setloadfields_does_not_reload_the_row() {
    for (body, narrowed) in [
        (
            "Item.SetLoadFields(Name); Item.FindFirst(); Item.SetLoadFields(); ReadsAmount(Item);",
            "load to Name but",
        ),
        (
            "Item.SetLoadFields(Name); Item.FindFirst(); Item.SetLoadFields(Amount); Item.SetLoadFields(); ReadsAmount(Item);",
            "load to Name but",
        ),
        (
            "Item.FindFirst(); Item.SetLoadFields(); Item.SetLoadFields(Name); Item.FindFirst(); ReadsAmount(Item);",
            "load to Name but",
        ),
        (
            "Item.SetLoadFields(Name); Item.FindFirst(); Item.SetLoadFields(); Item.AddLoadFields(\"No.\"); Item.FindFirst(); ReadsAmount(Item);",
            "load to \"No.\" but",
        ),
    ] {
        let hits = d42_run("", body);
        assert_eq!(hits.len(), 1, "{body}: {hits:#?}");
        assert!(
            hits[0].root_cause.contains(narrowed),
            "{}",
            hits[0].root_cause
        );
    }
}

/// The same reading in the parameter roles: `Outer` clears the list and loads, and its `Reset`
/// sends d42 to the role's fields at exit. Break: `cfg_walker`'s empty arm keeps
/// `PendingNarrow::List(vec![])` -> `Outer` fires.
#[test]
fn d42_the_role_reads_an_empty_setloadfields_as_all_fields() {
    let cu = r#"
codeunit 50170 "G15 Role"
{
    procedure Outer(var P: Record "G15 Item")
    begin
        P.SetLoadFields();
        P.FindFirst();
        P.Reset();
        Reads(P);
    end;

    local procedure Reads(var P: Record "G15 Item")
    begin
        Message(P.Description);
    end;
}
"#;
    let hits = run_d42(&[al("G15Item", TABLE_SRC), al("G15Role", cu)]);
    assert!(hits.is_empty(), "{hits:#?}");
}

/// d36: an empty `SetLoadFields()` after the load clears the list on purpose; one that lists a
/// field came too late, and so did an `AddLoadFields`. Breaks: drop d36's empty test -> the first
/// row fires; make it true for every operation -> the other two go silent.
#[test]
fn d36_an_empty_setloadfields_is_not_late() {
    for (call, fires) in [
        ("Item.SetLoadFields();", false),
        ("Item.SetLoadFields(Description);", true),
        ("Item.AddLoadFields(Description);", true),
    ] {
        let cu = format!(
            "codeunit 50171 \"G15 Late\"\n{{\n    procedure Run()\n    var\n        Item: Record \"G15 Item\";\n    begin\n        Item.Get('A');\n        {call}\n        Message(Item.Description);\n    end;\n}}\n"
        );
        let hits = run_detector(
            "d36-late-setloadfields",
            &[al("G15Item", TABLE_SRC), al("G15Late", &cu)],
        );
        assert_eq!(hits.len(), usize::from(fires), "{call}: {hits:#?}");
    }
}

/// d42 control: a callee requiring a NORMAL non-PK field outside the caller's
/// narrow must still fire.
#[test]
fn control_d42_normal_field_still_fires() {
    let cu_src = r#"
codeunit 50169 "G15 D42 Ctrl"
{
    procedure ForwardNarrowed(): Decimal
    var Item: Record "G15 Item";
    begin
        Item.SetLoadFields(Description);
        if Item.FindFirst() then
            exit(ReadPrice(Item));
    end;

    local procedure ReadPrice(var Item: Record "G15 Item"): Decimal
    begin
        exit(Item."Unit Price");
    end;
}
"#;
    let findings = run_d42(&[al("G15Item", TABLE_SRC), al("G15D42Ctrl", cu_src)]);
    let hits = findings_on(&findings, "ReadPrice");
    assert!(
        !hits.is_empty(),
        "a callee requiring a normal non-PK field outside the caller's narrow \
         must still fire d42 (suppression-direction guard). findings: {findings:#?}"
    );
}
