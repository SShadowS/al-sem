//! ENG-753 / ENG-728 — d14-dead-routine must not call a live routine dead:
//! - an `internal` procedure of an app whose `internalsVisibleTo` names a friend
//!   (loaded or not: the friend is usually the app's absent Test app) may be
//!   called by that friend;
//! - an `internal` procedure implementing a member of an interface its codeunit
//!   implements may be called through the interface by any app holding it;
//! - a dependency's routine is never judged: the walk starts only from the
//!   workspace's entry points, so it cannot prove one dead.
//!
//! The friend fact is per app (`Model::friended_apps`), and d40's
//! `owner_is_judged` reads it too.
//!
//! Each case builds a REAL workspace on disk (app.json included) and runs the
//! REGISTERED detector, after checking the routines it depends on were
//! assembled with a body. The dependency cases run `alsem analyze --scope all`:
//! the in-process runner keeps only primary-scope findings, which would hide a
//! dependency finding whether or not the detector made it.

use std::path::Path;

use al_sem::engine::l5::detectors::registered_detectors;
use al_sem::engine::l5::finding::Finding;
use al_sem::engine::l5::registry::run_detectors;
use al_sem::program::inputs::WorkspaceInputs;
use al_sem::program::model::program_calls::{
    assemble_and_resolve_cross_app_program, assemble_and_resolve_workspace_program,
};
use al_sem::program::model::workspace::{AssemblyNeeds, Model};

const APP_GUID: &str = "75375375-0000-4000-8000-0000000000a1";
const DEP_GUID: &str = "75375375-0000-4000-8000-0000000000d1";
const D14: &str = "d14-dead-routine";
const D40: &str = "d40-transitive-load-missing";

/// The `internalsVisibleTo` entry of an absent friend app.
const ABSENT_FRIEND: &str =
    r#"[{"id":"75375375-0000-4000-8000-0000000000f1","name":"Friend","publisher":"probe"}]"#;

/// A dependency written as a source `.app`: its symbols, its `(entry, text)`
/// sources and its manifest's `internalsVisibleTo` friend id.
type Dep<'a> = (&'a str, &'a [(&'a str, &'a str)], Option<&'a str>);

/// Write a workspace: `app.json` (with `internalsVisibleTo` = `ivt` when given,
/// and a dependency on `DEP_GUID` when `dep` is given) and `src/` files.
fn write_ws(files: &[(&str, &str)], ivt: Option<&str>, dep: Option<Dep<'_>>) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp ws");
    let ivt_json = ivt.map_or(String::new(), |v| format!(r#","internalsVisibleTo":{v}"#));
    let deps = if dep.is_some() {
        format!(
            r#"[{{"id":"{DEP_GUID}","name":"Dep753","publisher":"probe","version":"1.0.0.0"}}]"#
        )
    } else {
        "[]".to_string()
    };
    std::fs::write(
        dir.path().join("app.json"),
        format!(
            r#"{{"id":"{APP_GUID}","name":"Ws753","publisher":"probe","version":"1.0.0.0","runtime":"13.0","dependencies":{deps}{ivt_json}}}"#
        ),
    )
    .unwrap();
    for (rel, src) in files {
        let p = dir.path().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, src).unwrap();
    }
    if let Some((symbols, sources, dep_ivt)) = dep {
        // The manifest's friend list, as a symbol package carries it.
        let extra = dep_ivt.map_or(String::new(), |id| {
            format!(r#"<InternalsVisibleTo><Module Id="{id}" Name="Friend" Publisher="probe" /></InternalsVisibleTo>"#)
        });
        crate::symbol_app::write_source_app(
            &dir.path().join(".alpackages/probe_Dep753_1.0.0.0.app"),
            DEP_GUID,
            "Dep753",
            "1.0.0.0",
            symbols,
            sources,
            &extra,
        );
    }
    dir
}

fn inputs(dir: &Path) -> std::sync::Arc<WorkspaceInputs> {
    WorkspaceInputs::read(dir, &Default::default())
}

fn single_app(dir: &Path) -> Model {
    assemble_and_resolve_workspace_program(&inputs(dir), true, AssemblyNeeds::BASE)
        .expect("program build")
}

fn cross_app(dir: &Path) -> Model {
    assemble_and_resolve_cross_app_program(&inputs(dir), true, AssemblyNeeds::BASE)
        .expect("cross-app build")
        .resolved
}

/// Precondition: `name` was assembled with a body (in `app`, when given).
fn has_body(m: &Model, name: &str, app: &str) {
    assert!(
        m.workspace
            .routines
            .iter()
            .any(|r| r.name == name && r.body_available && r.app_guid.eq_ignore_ascii_case(app)),
        "precondition: a routine {name:?} with a body in app {app}"
    );
}

/// The routines `detector` names (each finding's root cause names it first),
/// sorted, and the detector's skip counts.
fn run(m: &Model, detector: &str) -> (Vec<String>, std::collections::BTreeMap<String, u64>) {
    let selected: Vec<_> = registered_detectors()
        .into_iter()
        .filter(|d| d.name == detector)
        .collect();
    assert_eq!(selected.len(), 1, "{detector} must be registered once");
    let out = run_detectors(m, &selected);
    let mut names: Vec<String> = out
        .findings
        .iter()
        .map(|f: &Finding| {
            f.root_cause
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_string()
        })
        .collect();
    names.sort();
    let skips = out
        .detector_stats
        .iter()
        .find(|s| s.detector == detector)
        .map(|s| s.skipped.clone().into_iter().collect())
        .unwrap_or_default();
    (names, skips)
}

/// The routines `detector` names under `alsem analyze --scope all` (cross-app,
/// dependency-anchored findings kept: `run_detectors` above drops them by the
/// primary-scope rule, so it cannot tell a dependency finding the detector
/// withheld from one the scope dropped), sorted.
fn analyze_all(ws: &Path, detector: &str) -> Vec<String> {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args([
            "analyze",
            "--format",
            "json",
            "--scope",
            "all",
            "--detector",
            detector,
        ])
        .arg(ws)
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "analyze json ({e}): {}",
            String::from_utf8_lossy(&out.stderr)
        )
    });
    let mut names: Vec<String> = report["payload"]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|f| f["detector"] == detector)
        .map(|f| {
            f["rootCause"]
                .as_str()
                .unwrap_or("")
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_string()
        })
        .collect();
    names.sort();
    names
}

const FRIENDLY: &str = r#"codeunit 50753 "Eng753 Friendly"
{
    trigger OnRun()
    begin
    end;

    internal procedure DeadInternal()
    begin
    end;

    local procedure DeadLocal()
    begin
    end;
}
"#;

fn friendly_d14(ivt: Option<&str>) -> Vec<String> {
    let dir = write_ws(&[("src/Friendly.Codeunit.al", FRIENDLY)], ivt, None);
    let m = single_app(dir.path());
    has_body(&m, "DeadInternal", APP_GUID);
    run(&m, D14).0
}

/// The app's Test app (absent here, as in a real build) may call an internal
/// procedure: it is not dead. A `local` one still is.
#[test]
fn internal_routine_of_an_app_with_an_absent_friend_is_live() {
    assert_eq!(friendly_d14(Some(ABSENT_FRIEND)), vec!["DeadLocal"]);
}

/// An entry naming the app itself lets no other app in.
#[test]
fn an_app_naming_itself_as_friend_grants_nothing() {
    let ivt = format!(r#"[{{"id":"{APP_GUID}","name":"Ws753","publisher":"probe"}}]"#);
    assert_eq!(friendly_d14(Some(&ivt)), vec!["DeadInternal", "DeadLocal"]);
}

/// No friend: nothing outside the app may call it, so it is dead.
#[test]
fn internal_routine_of_an_app_without_friends_is_dead() {
    assert_eq!(friendly_d14(None), vec!["DeadInternal", "DeadLocal"]);
}

/// An entry with no id names no app (alc refuses it): no friend.
#[test]
fn a_friend_entry_without_an_id_grants_nothing() {
    let ivt = r#"[{"id":"","name":"Friend","publisher":"probe"}]"#;
    assert_eq!(friendly_d14(Some(ivt)), vec!["DeadInternal", "DeadLocal"]);
}

/// An entry naming a LOADED app grants only with that app's publisher (alc:
/// AL0161 otherwise). Here it names the loaded dependency.
#[test]
fn a_friend_entry_naming_a_loaded_app_with_another_publisher_grants_nothing() {
    let dep_sources = [
        ("src/Cust.Table.al", DEP_TABLE),
        ("src/Dep.Codeunit.al", DEP_CODEUNIT),
    ];
    let dead = |publisher: &str| {
        let ivt = format!(r#"[{{"id":"{DEP_GUID}","name":"Dep753","publisher":"{publisher}"}}]"#);
        let dir = write_ws(
            &[("src/Friendly.Codeunit.al", FRIENDLY)],
            Some(&ivt),
            Some((DEP_SYMBOLS, &dep_sources, None)),
        );
        let m = cross_app(dir.path());
        has_body(&m, "DeadInternal", APP_GUID);
        run(&m, D14).0
    };
    assert_eq!(dead("someone else"), vec!["DeadInternal", "DeadLocal"]);
    assert_eq!(dead("probe"), vec!["DeadLocal"]);
}

const IFACE: &str = r#"interface "Eng753 I"
{
    procedure Describe(): Text;
}

codeunit 50754 "Eng753 Impl" implements "Eng753 I"
{
    internal procedure Describe(): Text
    begin
        Helper();
    end;

    internal procedure NotAMember()
    begin
    end;

    local procedure Helper()
    begin
    end;
}
"#;

/// A member of an interface the codeunit implements: an app holding the
/// interface may call it, with no edge in this program. What it calls
/// (`Helper`) is live too. A non-member internal procedure of the same codeunit
/// stays dead.
#[test]
fn internal_interface_member_is_live_and_a_non_member_is_dead() {
    let dir = write_ws(&[("src/Impl.Codeunit.al", IFACE)], None, None);
    let m = single_app(dir.path());
    has_body(&m, "Describe", APP_GUID);
    has_body(&m, "NotAMember", APP_GUID);
    let (names, skips) = run(&m, D14);
    assert_eq!(names, vec!["NotAMember"]);
    assert_eq!(skips.get("interfaceMember"), Some(&1));
}

/// (alc 18.0.41 compiles a non-public implementer, a publisher included, with
/// warning AL0920, an error from runtime 19.0.)
/// An event publisher can implement a member too, so the member test does not
/// ask for a plain procedure: `OnDescribe` is not reported, and the publisher no
/// interface declares and nothing raises (`OnOther`) is.
#[test]
fn internal_event_publisher_implementing_a_member_is_live() {
    let src = r#"interface "Eng753 IEvent"
{
    procedure OnDescribe();
}

codeunit 50762 "Eng753 Publisher" implements "Eng753 IEvent"
{
    [IntegrationEvent(false, false)]
    internal procedure OnDescribe()
    begin
    end;

    [IntegrationEvent(false, false)]
    internal procedure OnOther()
    begin
    end;
}
"#;
    let dir = write_ws(&[("src/Publisher.Codeunit.al", src)], None, None);
    let m = single_app(dir.path());
    has_body(&m, "OnDescribe", APP_GUID);
    assert!(
        m.workspace
            .routines
            .iter()
            .any(|r| r.name == "OnDescribe" && r.kind != "procedure"),
        "precondition: a publisher is not a plain procedure"
    );
    let (names, skips) = run(&m, D14);
    assert_eq!(names, vec!["OnOther"]);
    assert_eq!(skips.get("interfaceMember"), Some(&1));
}

/// An implemented interface not in the model: any procedure may be one of its
/// members, so none is called dead, nor what one calls (`Helper`); a `local`
/// one cannot be a member.
#[test]
fn internal_procedure_of_an_implementer_of_an_unknown_interface_is_live() {
    let src = r#"codeunit 50755 "Eng753 Impl2" implements "Eng753 Missing"
{
    internal procedure MaybeMember()
    begin
        Helper();
    end;

    local procedure Helper()
    begin
    end;

    local procedure DeadLocal()
    begin
    end;
}
"#;
    let dir = write_ws(&[("src/Impl2.Codeunit.al", src)], None, None);
    let m = single_app(dir.path());
    has_body(&m, "MaybeMember", APP_GUID);
    let (names, skips) = run(&m, D14);
    assert_eq!(names, vec!["DeadLocal"]);
    assert_eq!(skips.get("interfaceMemberUnknown"), Some(&1));
}

/// A page procedure may be used by a property expression the graph does not
/// show (`Caption = PageCaption()`), so d14 skips it; what it calls is live too,
/// and so is what a skipped Test object's procedure calls. An internal procedure
/// nothing calls stays dead.
#[test]
fn what_a_skipped_routine_calls_is_live() {
    let src = r#"codeunit 50759 "Eng753 Captions"
{
    internal procedure Build(): Text
    begin
    end;

    internal procedure ForTest()
    begin
    end;

    internal procedure Dead()
    begin
    end;
}

page 50760 "Eng753 Page"
{
    local procedure PageCaption(): Text
    var
        C: Codeunit "Eng753 Captions";
    begin
        exit(C.Build());
    end;
}

codeunit 50761 "Eng753 Test"
{
    local procedure Unused()
    var
        C: Codeunit "Eng753 Captions";
    begin
        C.ForTest();
    end;
}
"#;
    let dir = write_ws(&[("src/Page.al", src)], None, None);
    let m = single_app(dir.path());
    has_body(&m, "PageCaption", APP_GUID);
    let (names, skips) = run(&m, D14);
    assert_eq!(names, vec!["Dead"]);
    assert_eq!(skips.get("propertyExpressionHost"), Some(&1));
}

/// A report extension's column expression calls `GetName`, which no edge shows:
/// neither it nor what it calls (`Format1`) is dead.
#[test]
fn a_report_extension_column_procedure_is_live() {
    let src = r#"table 50763 "Eng753 Item"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { } }
}

report 50764 "Eng753 Report"
{
    dataset
    {
        dataitem(Item; "Eng753 Item")
        {
            column(No; "No.") { }
        }
    }
}

reportextension 50765 "Eng753 Report Ext" extends "Eng753 Report"
{
    dataset
    {
        add(Item)
        {
            column(Name; GetName()) { }
        }
    }

    local procedure GetName(): Text
    begin
        exit(Format1());
    end;

    local procedure Format1(): Text
    begin
    end;
}

codeunit 50766 "Eng753 Other"
{
    local procedure Dead()
    begin
    end;
}
"#;
    let dir = write_ws(&[("src/Report.al", src)], None, None);
    let m = single_app(dir.path());
    has_body(&m, "GetName", APP_GUID);
    let (names, skips) = run(&m, D14);
    assert_eq!(names, vec!["Dead"]);
    assert_eq!(skips.get("propertyExpressionHost"), Some(&2));
}

const DEP_TABLE: &str = r#"table 60750 "Eng753 Cust"
{
    fields { field(1; "No."; Code[20]) { } field(2; Name; Text[100]) { } }
    keys { key(PK; "No.") { } }
}
"#;

/// The dependency codeunit. The workspace subscribes to `OnRaise`, so the
/// cross-app demand loads the event's raisers (`program::resolve::demand`'s
/// reverse rule) with their bodies, though nothing loaded calls them:
/// `DeadDep` (internal, no caller anywhere) and `Forward` (an internal
/// forwarder of a record parameter to a reader that needs it loaded, no caller:
/// d40's shape).
const DEP_CODEUNIT: &str = r#"codeunit 60751 "Eng753 Dep"
{
    [IntegrationEvent(false, false)]
    procedure OnRaise()
    begin
    end;

    internal procedure DeadDep()
    begin
        OnRaise();
    end;

    procedure Reader(var Cust: Record "Eng753 Cust"): Text
    begin
        exit(Cust.Name);
    end;

    internal procedure Forward(var Cust: Record "Eng753 Cust"): Text
    begin
        OnRaise();
        exit(Reader(Cust));
    end;
}
"#;

const DEP_SYMBOLS: &str = r#"{"RuntimeVersion":"13.0","Tables":[{"Id":60750,"Name":"Eng753 Cust","Fields":[{"Id":1,"Name":"No.","TypeDefinition":{"Name":"Code"}},{"Id":2,"Name":"Name","TypeDefinition":{"Name":"Text"}}]}],"Codeunits":[{"Id":60751,"Name":"Eng753 Dep","Methods":[{"Name":"OnRaise","Parameters":[],"Attributes":[{"Name":"IntegrationEvent","Arguments":[{"Value":"False"},{"Value":"False"}]}]},{"Name":"Reader","Parameters":[{"Name":"Cust","IsVar":true,"TypeDefinition":{"Name":"Record","Subtype":{"Name":"Eng753 Cust","Id":60750}}}]}]}],"AppId":"75375375-0000-4000-8000-0000000000d1","Name":"Dep753","Publisher":"probe","Version":"1.0.0.0"}"#;

const WS_CALLER: &str = r#"codeunit 50756 "Eng753 Subscriber"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Eng753 Dep", 'OnRaise', '', false, false)]
    local procedure OnRaise()
    begin
    end;
}
"#;

/// ENG-728: a dependency's routine with a body and no loaded caller is not
/// reported: the walk starts only from the workspace's entry points.
#[test]
fn a_dependency_routine_is_never_reported_dead() {
    let dep_sources = [
        ("src/Cust.Table.al", DEP_TABLE),
        ("src/Dep.Codeunit.al", DEP_CODEUNIT),
    ];
    let dir = write_ws(
        &[("src/Caller.Codeunit.al", WS_CALLER)],
        None,
        Some((DEP_SYMBOLS, &dep_sources, None)),
    );
    let m = cross_app(dir.path());
    has_body(&m, "DeadDep", DEP_GUID);
    assert_eq!(analyze_all(dir.path(), D14), Vec::<String>::new());
}

/// The workspace's own d40 shape: `Forward` is an internal forwarder of a
/// record parameter to a reader that needs it loaded, with no caller.
const FORWARDER: &str = r#"table 50757 "Eng753 Cust"
{
    fields { field(1; "No."; Code[20]) { } field(2; Name; Text[100]) { } }
    keys { key(PK; "No.") { } }
}

codeunit 50758 "Eng753 Chain"
{
    procedure Reader(var Cust: Record "Eng753 Cust"): Text
    begin
        exit(Cust.Name);
    end;

    internal procedure Forward(var Cust: Record "Eng753 Cust"): Text
    begin
        exit(Reader(Cust));
    end;
}
"#;

/// d40's `owner_is_judged` reads the same friend fact: with no friend, nothing
/// outside the app may call the internal `Forward`, so its (absent) callers own
/// the load and it is not blamed; once the app names a friend, an outside
/// caller may exist, so the finding stays on `Forward`.
///
/// (The fact is per app, so a dependency's internal routine would be judged by
/// its own manifest; d40 does not reach a dependency's call sites in the
/// cross-app run today: its context maps none of them to an edge, every one is
/// `unresolved`, so that half has no product path to pin.)
#[test]
fn d40_blames_an_internal_forwarder_only_when_a_friend_may_call_it() {
    let blamed = |ivt: Option<&str>| {
        let dir = write_ws(&[("src/Chain.al", FORWARDER)], ivt, None);
        let m = single_app(dir.path());
        has_body(&m, "Forward", APP_GUID);
        run(&m, D40)
    };
    let (none, skips) = blamed(None);
    assert_eq!(none, Vec::<String>::new());
    assert_eq!(
        skips.get("callerOwnsLoad"),
        Some(&1),
        "precondition: the shape reaches d40's owner rule"
    );
    assert_eq!(blamed(Some(ABSENT_FRIEND)).0, vec!["Forward"]);
}

/// ENG-312: the same when code the parser lost may call it (ENG-593's attribute, whose
/// recovery drops the routine after it; the subscriber comment lets the lost code run
/// from other files): that caller is no workspace caller d40 judges.
#[test]
fn d40_blames_an_internal_forwarder_lost_code_may_call() {
    let broken = "codeunit 50759 \"Eng753 Broken\"\n{\n    // [EventSubscriber(\n    [IntegrationEvent(\n#if OLD\n    false, false\n#else\n    true, false\n#endif\n    procedure Gone()\n    begin\n    end;\n}\n";
    assert!(
        al_syntax::parse(broken)
            .recovery
            .is_some_and(|r| r.lost && r.anywhere),
        "precondition: lost code that may run from anywhere"
    );
    let dir = write_ws(
        &[("src/Chain.al", FORWARDER), ("src/Broken.al", broken)],
        None,
        None,
    );
    let m = single_app(dir.path());
    has_body(&m, "Forward", APP_GUID);
    assert_eq!(run(&m, D40).0, vec!["Forward"]);
}

/// The same when `Forward` implements an interface member: an app holding the
/// interface may be the caller, so the finding stays on `Forward`, with no
/// friend named.
#[test]
fn d40_blames_an_internal_forwarder_an_interface_may_dispatch_to() {
    let src = FORWARDER.replace(
        "codeunit 50758 \"Eng753 Chain\"",
        "interface \"Eng753 IForward\"\n{\n    procedure Forward(var Cust: Record \"Eng753 Cust\"): Text;\n}\n\ncodeunit 50758 \"Eng753 Chain\" implements \"Eng753 IForward\"",
    );
    assert_ne!(src, FORWARDER, "precondition: the interface was added");
    let dir = write_ws(&[("src/Chain.al", &src)], None, None);
    let m = single_app(dir.path());
    has_body(&m, "Forward", APP_GUID);
    assert_eq!(run(&m, D40).0, vec!["Forward"]);
}
