//! `global_triggers`: the setup reader over parsed AL, and each verdict over a
//! hand-stated inventory (the precondition written literally, never asked of
//! production code).
//!
//! DISCRIMINATION (2026-11-25), each break alone failing exactly the named
//! test, then reverted: the leading guard not narrowing the filter
//! (`a_leading_literal_guard…`); no early-exit check before a top-level
//! `Flag := true` (`a_runtime_test…`); a manual setup kept `On`
//! (`a_manual_or_runtime…`); `On` ranked below `Unknown`
//! (`an_unread_setup…`); channel 2 `On` without codeunit 49's own setup
//! (`channel_two…`); no `Off` when nothing runs (`a_setup_with_no_filter…`);
//! the unreadable-attribute setups ignored (`an_unreadable_attribute…`);
//! `not_searched` left empty (`a_symbol_only_app…`); a last literal `if`
//! naming no table (`a_last_literal_if_or_case…`).

use super::*;
use crate::program::model::table_events::{GlobalTriggerSub, UnreadableSub};

const SIG: &str = "TableId: Integer; var OnDatabaseInsert: Boolean; var OnDatabaseModify: Boolean; var OnDatabaseDelete: Boolean; var OnDatabaseRename: Boolean";

/// The setup read from a codeunit holding one setup procedure with `body`.
fn setup(body: &str) -> SetupScope {
    setup_sig(SIG, body)
}

/// [`setup`] with the subscriber's own parameter list.
fn setup_sig(sig: &str, body: &str) -> SetupScope {
    let text = format!(
        "codeunit 50100 X\n{{\n    local procedure Setup({sig})\n    var\n        S: Record \"S\";\n        M: Codeunit \"M\";\n    begin\n{body}\n    end;\n}}\n"
    );
    let file = al_syntax::parse(&text);
    read_setup(&file, &text, &file.objects[0].routines[0], false)
}

/// A subscriber binds the publisher's parameters BY NAME and may leave any
/// out (alc 18.0.41 accepts each signature below).
///
/// DISCRIMINATION (2026-11-25, review r1 item 1): mapping flags by position
/// again (flag i = parameter i + 1) fails each of the three asserts.
#[test]
fn flags_bind_by_name_and_may_be_left_out() {
    assert_eq!(
        setup_sig(
            "TableId: Integer; var OnDatabaseDelete: Boolean",
            "        OnDatabaseDelete := true;"
        ),
        read(None, [Never, Never, Always, Never])
    );
    assert_eq!(
        setup_sig(
            "var OnDatabaseRename: Boolean",
            "        OnDatabaseRename := true;"
        ),
        read(None, [Never, Never, Never, Always])
    );
    assert_eq!(
        setup_sig(
            "TableId: Integer; var OnDatabaseModify: Boolean; var OnDatabaseRename: Boolean",
            "        if TableId = 18 then\n            OnDatabaseRename := true;"
        ),
        read(
            None,
            [
                Never,
                Never,
                Never,
                ForTables(vec![TableLiteral::Number(18)])
            ]
        )
    );
}

/// A read setup with at most one guard set (`None`: no table filter).
fn read(filter: Option<Vec<TableLiteral>>, flags: [FlagSet; 4]) -> SetupScope {
    SetupScope::Read {
        filter: filter.into_iter().collect(),
        flags,
    }
}

fn name(n: &str) -> TableLiteral {
    TableLiteral::Name(n.fold_identifier())
}

fn runtime_at(s: &SetupScope, op: usize) -> bool {
    match s {
        SetupScope::Read { flags, .. } => matches!(flags[op], FlagSet::Runtime(_)),
        SetupScope::Unreadable(_) => false,
    }
}

use FlagSet::{Always, ForTables, Never};

#[test]
fn a_leading_literal_guard_filters_and_a_top_level_true_sets_always() {
    assert_eq!(
        setup(
            "        if TableId <> Database::\"T Lone\" then\n            exit;\n        OnDatabaseInsert := true;"
        ),
        read(Some(vec![name("T Lone")]), [Always, Never, Never, Never])
    );
    assert_eq!(
        setup(
            "        if not (TableId in [Database::A, 18]) then\n            exit;\n        OnDatabaseDelete := true;"
        ),
        read(
            Some(vec![name("A"), TableLiteral::Number(18)]),
            [Never, Never, Always, Never]
        )
    );
}

#[test]
fn no_filter_is_its_own_state() {
    assert_eq!(
        setup("        OnDatabaseModify := true;"),
        read(None, [Never, Always, Never, Never])
    );
}

#[test]
fn a_last_literal_if_or_case_names_the_tables() {
    assert_eq!(
        setup(
            "        if TableId = Database::\"T Lone\" then\n            OnDatabaseInsert := true;"
        ),
        read(None, [ForTables(vec![name("T Lone")]), Never, Never, Never])
    );
    assert_eq!(
        setup(
            "        case TableId of\n            Database::A, 18:\n                begin\n                    OnDatabaseRename := true;\n                end;\n            Database::B:\n                OnDatabaseInsert := true;\n        end;"
        ),
        read(
            None,
            [
                ForTables(vec![name("B")]),
                Never,
                Never,
                ForTables(vec![TableLiteral::Number(18), name("A")])
            ]
        )
    );
}

#[test]
fn a_runtime_test_an_early_data_exit_or_a_call_is_runtime() {
    assert!(runtime_at(
        &setup("        if S.Get() then\n            OnDatabaseInsert := true;"),
        0
    ));
    assert!(runtime_at(
        &setup("        if not S.Get() then\n            exit;\n        OnDatabaseInsert := true;"),
        0
    ));
    let passed = setup(
        "        M.GetDatabaseTableTriggerSetup(TableId, OnDatabaseInsert, OnDatabaseModify, OnDatabaseDelete, OnDatabaseRename);",
    );
    assert!((0..4).all(|op| runtime_at(&passed, op)), "{passed:?}");
    assert!(
        matches!(&passed, SetupScope::Read { flags, .. }
            if flags[0] == FlagSet::Runtime("passes the flag to another routine".into())),
        "{passed:?}"
    );
}

// ---- verdicts over a hand-stated inventory -------------------------------

fn loc(routine: &str) -> RoutineLoc {
    RoutineLoc {
        routine: routine.to_string(),
        routine_key: String::new(),
        model_id: None,
        app_guid: "a".into(),
        path: String::new(),
        line: 0,
        workspace: true,
    }
}

fn sub(
    channel: Channel,
    event: &str,
    routine: &str,
    setup: Option<SetupScope>,
) -> GlobalTriggerSub {
    GlobalTriggerSub {
        event: event.to_string(),
        event_lc: event.fold_identifier(),
        channel,
        subscriber: loc(routine),
        manual: false,
        setup,
        republishes: false,
        preproc: Vec::new(),
        presence: crate::program::model::table_events::Presence::Yes,
    }
}

fn table(name: &str, number: i64) -> TableRef {
    TableRef {
        app_guid: "a".into(),
        number: Some(number),
        name: name.into(),
    }
}

fn inv(global: Vec<GlobalTriggerSub>) -> TableEventInventory {
    TableEventInventory {
        global,
        ..Default::default()
    }
}

const GT: Channel = Channel::GlobalTriggers;
const GTM: Channel = Channel::GlobalTriggerManagement;

fn insert_runner() -> GlobalTriggerSub {
    sub(GT, "OnDatabaseInsert", "Run", None)
}

fn lit_setup(routine: &str, t: &str) -> GlobalTriggerSub {
    sub(
        GT,
        "GetDatabaseTableTriggerSetup",
        routine,
        Some(read(None, [ForTables(vec![name(t)]), Never, Never, Never])),
    )
}

#[test]
fn literal_setup_is_on_for_its_table_and_off_for_others() {
    let i = inv(vec![insert_runner(), lit_setup("Setup", "T Lone")]);
    let g = GlobalTriggers::new(&i);
    let on = g.verdict(&table("T Lone", 1), DbOp::Insert);
    assert_eq!(on.verdict, Verdict::On);
    assert_eq!(on.setups, vec![loc("Setup")]);
    assert_eq!(on.runners, vec![loc("Run")]);
    assert_eq!(
        g.verdict(&table("T Doc", 2), DbOp::Insert).verdict,
        Verdict::Off
    );
    assert_eq!(g.any_table(DbOp::Insert).verdict, Verdict::Off);
    // No runner for delete: off whatever the setups say.
    assert_eq!(
        g.verdict(&table("T Lone", 1), DbOp::Delete).verdict,
        Verdict::Off
    );
}

#[test]
fn a_setup_with_no_filter_is_on_for_any_table() {
    let i = inv(vec![
        insert_runner(),
        sub(
            GT,
            "GetDatabaseTableTriggerSetup",
            "Setup",
            // Modify is set too, but nothing runs on it: off.
            Some(read(None, [Always, Always, Never, Never])),
        ),
    ]);
    let g = GlobalTriggers::new(&i);
    assert_eq!(g.any_table(DbOp::Insert).verdict, Verdict::On);
    assert_eq!(
        g.verdict(&table("Anything", 9), DbOp::Insert).verdict,
        Verdict::On
    );
    assert_eq!(
        g.verdict(&table("Anything", 9), DbOp::Modify).verdict,
        Verdict::Off
    );
}

#[test]
fn a_manual_or_runtime_setup_is_conditional() {
    let mut manual = sub(
        GT,
        "GetDatabaseTableTriggerSetup",
        "Manual",
        Some(read(None, [Always, Never, Never, Never])),
    );
    manual.manual = true;
    let i = inv(vec![insert_runner(), manual]);
    let v = GlobalTriggers::new(&i).any_table(DbOp::Insert).verdict;
    assert!(
        matches!(&v, Verdict::Conditional(r) if r.contains("BindSubscription")),
        "{v:?}"
    );
    let why = "sets the flag under a run-time test";
    let i = inv(vec![
        insert_runner(),
        sub(
            GT,
            "GetDatabaseTableTriggerSetup",
            "Data",
            Some(read(
                None,
                [FlagSet::Runtime(why.into()), Never, Never, Never],
            )),
        ),
    ]);
    assert_eq!(
        GlobalTriggers::new(&i).any_table(DbOp::Insert).verdict,
        Verdict::Conditional(why.into())
    );
}

#[test]
fn an_unread_setup_is_unknown_and_on_beats_it() {
    let unread = sub(
        GT,
        "GetDatabaseTableTriggerSetup",
        "Sym",
        Some(SetupScope::Unreadable(
            "App S is loaded from symbols only".into(),
        )),
    );
    let i = inv(vec![insert_runner(), unread.clone()]);
    let v = GlobalTriggers::new(&i).any_table(DbOp::Insert);
    assert!(matches!(v.verdict, Verdict::Unknown(_)), "{v:?}");
    assert_eq!(v.setups, vec![loc("Sym")]);
    let i = inv(vec![insert_runner(), unread, lit_setup("Lit", "T")]);
    let g = GlobalTriggers::new(&i);
    assert_eq!(g.verdict(&table("T", 1), DbOp::Insert).verdict, Verdict::On);
    assert!(matches!(
        g.verdict(&table("U", 2), DbOp::Insert).verdict,
        Verdict::Unknown(_)
    ));
}

#[test]
fn a_symbol_only_app_without_such_a_subscriber_adds_nothing() {
    let mut i = inv(vec![insert_runner(), lit_setup("Lit", "T")]);
    i.apps
        .push(crate::program::model::table_events::InventoryApp {
            guid: "s".into(),
            name: "S".into(),
            version: "1.0.0.0".into(),
            source: false,
            codeunits: 12,
            table_objects: 0,
            dependency_missing: false,
        });
    let v = GlobalTriggers::new(&i).verdict(&table("U", 2), DbOp::Insert);
    // The verdict is the visible code's, never a blanket unknown ...
    assert_eq!(v.verdict, Verdict::Off);
    // ... and the gap is stated: its local subscribers were not searched.
    assert_eq!(
        v.not_searched
            .iter()
            .map(|a| a.guid.as_str())
            .collect::<Vec<_>>(),
        ["s"]
    );
}

#[test]
fn an_unreadable_attribute_on_a_setup_event_is_unknown() {
    let mut i = inv(vec![insert_runner()]);
    i.unreadable.push(UnreadableSub {
        object_type_lc: Some("codeunit".into()),
        publisher_id: None,
        publisher_name_lc: None,
        event_lc: Some("getdatabasetabletriggersetup".into()),
        element_lc: None,
        subscriber: loc("Hidden"),
        why: "unreadable".into(),
    });
    let v = GlobalTriggers::new(&i).any_table(DbOp::Insert);
    assert!(matches!(v.verdict, Verdict::Unknown(_)), "{v:?}");
    // An unreadable attribute on another event says nothing here.
    i.unreadable[0].event_lc = Some("onsomethingelse".into());
    assert_eq!(
        GlobalTriggers::new(&i).any_table(DbOp::Insert).verdict,
        Verdict::Off
    );
}

#[test]
fn channel_two_needs_codeunit_49s_own_setup_in_source() {
    let republished = sub(
        GTM,
        "OnAfterGetDatabaseTableTriggerSetup",
        "Kpi",
        Some(read(
            None,
            [ForTables(vec![name("T")]), Never, Never, Never],
        )),
    );
    let runner = sub(GTM, "OnAfterOnDatabaseInsert", "Log", None);
    let i = inv(vec![runner.clone(), republished.clone()]);
    let v = GlobalTriggers::new(&i).verdict(&table("T", 1), DbOp::Insert);
    assert!(
        matches!(&v.verdict, Verdict::Conditional(r) if r.contains("codeunit 49")),
        "{v:?}"
    );
    assert_eq!(v.runners, vec![loc("Log")]);
    // Codeunit 49's own setup subscriber, in source, not read as raising the
    // re-published event before any exit: still conditional.
    let mut cu49_setup = sub(
        GT,
        "GetDatabaseTableTriggerSetup",
        "Codeunit \"GlobalTriggerManagement\"::GetDatabaseTableTriggerSetup",
        Some(read(None, [Never, Never, Never, Never])),
    );
    let i = inv(vec![
        runner.clone(),
        republished.clone(),
        cu49_setup.clone(),
    ]);
    assert!(matches!(
        GlobalTriggers::new(&i)
            .verdict(&table("T", 1), DbOp::Insert)
            .verdict,
        Verdict::Conditional(_)
    ));
    cu49_setup.republishes = true;
    let i = inv(vec![runner, republished, cu49_setup]);
    assert_eq!(
        GlobalTriggers::new(&i)
            .verdict(&table("T", 1), DbOp::Insert)
            .verdict,
        Verdict::On
    );
}

/// Codeunit 49's raise is read from its body: a plain call before any
/// statement that may exit.
///
/// DISCRIMINATION (2026-11-25, review r1 item 7): dropping the exit check in
/// `raises_before_any_exit` fails the second assert.
#[test]
fn the_republished_raise_is_read_before_any_exit() {
    let raises = |body: &str| {
        let text = format!(
            "codeunit 49 GlobalTriggerManagement\n{{\n    local procedure GetDatabaseTableTriggerSetup({SIG})\n    begin\n{body}\n    end;\n}}\n"
        );
        let file = al_syntax::parse(&text);
        raises_before_any_exit(
            &file,
            &file.objects[0].routines[0],
            "onaftergetdatabasetabletriggersetup",
        )
    };
    let call = "        OnAfterGetDatabaseTableTriggerSetup(TableId, OnDatabaseInsert, OnDatabaseModify, OnDatabaseDelete, OnDatabaseRename);";
    assert!(raises(&format!("        M.Run();\n{call}")));
    assert!(!raises(&format!(
        "        if TableId = 0 then\n            exit;\n{call}"
    )));
    assert!(!raises("        M.Run();"));
}

/// Two guards, one naming the table by number and one by name: both
/// resolve against the table, so the filter keeps it.
///
/// DISCRIMINATION (2026-11-25, review r1 minor): intersecting the literal
/// sets at read time again (Number(18) ≠ Name("customer")) fails it.
#[test]
fn guards_by_number_and_by_name_agree_on_the_table() {
    let s = setup(
        "        if TableId <> 18 then\n            exit;\n        if TableId <> Database::Customer then\n            exit;\n        OnDatabaseInsert := true;",
    );
    let i = inv(vec![
        insert_runner(),
        sub(GT, "GetDatabaseTableTriggerSetup", "Two", Some(s)),
    ]);
    let g = GlobalTriggers::new(&i);
    assert_eq!(
        g.verdict(&table("Customer", 18), DbOp::Insert).verdict,
        Verdict::On
    );
    assert_eq!(
        g.verdict(&table("Vendor", 23), DbOp::Insert).verdict,
        Verdict::Off
    );
}

/// Several conditional setups: every reason is given, not only the last.
///
/// DISCRIMINATION (2026-11-25, review r1 minor): keeping only one winner's
/// reason fails it.
#[test]
fn several_setups_give_every_reason() {
    let runtime = |r: &str| {
        Some(read(
            None,
            [FlagSet::Runtime(r.into()), Never, Never, Never],
        ))
    };
    let i = inv(vec![
        insert_runner(),
        sub(GT, "GetDatabaseTableTriggerSetup", "A", runtime("why a")),
        sub(GT, "GetDatabaseTableTriggerSetup", "B", runtime("why b")),
    ]);
    let v = GlobalTriggers::new(&i).any_table(DbOp::Insert);
    assert_eq!(v.verdict, Verdict::Conditional("why a; why b".into()));
    assert_eq!(v.setups, vec![loc("A"), loc("B")]);
}

/// An `#if` block holding an `exit` before the flag: the flag is not set
/// in every build, so not `Always`.
///
/// DISCRIMINATION (2026-11-25, review r1 minor): skipping a flag-free `#if`
/// block again fails it.
#[test]
fn an_exit_under_if_before_the_flag_is_runtime() {
    let s = setup("#if CLEAN99\n        exit;\n#endif\n        OnDatabaseInsert := true;");
    assert!(runtime_at(&s, 0), "{s:?}");
}

#[test]
fn channels_are_told_apart() {
    assert_eq!(
        channel_of("Codeunit", Some(2_000_000_002), "", None),
        Some(GT)
    );
    assert_eq!(
        channel_of("codeunit", None, "Global Triggers", None),
        Some(GT)
    );
    assert_eq!(
        channel_of("codeunit", None, "GlobalTriggerManagement", None),
        Some(GTM)
    );
    assert_eq!(
        channel_of("codeunit", Some(49), "", Some((Some(49), "Other"))),
        None
    );
    assert_eq!(channel_of("table", Some(2_000_000_002), "", None), None);
    assert_eq!(
        runner_of(GTM, "onafterondatabasedelete"),
        Some((Family::Database, DbOp::Delete))
    );
    assert_eq!(
        runner_of(GT, "onglobalrename"),
        Some((Family::Mask, DbOp::Rename))
    );
}

// ---- sol r1: enablement and dispatch, families, identity -----------------

fn under_if(mut g: GlobalTriggerSub, active: Option<bool>) -> GlobalTriggerSub {
    use crate::program::model::table_events::Presence;
    g.preproc = vec![("CLEAN99".into(), true)];
    g.presence = match active {
        Some(true) => Presence::Yes,
        Some(false) => Presence::No,
        None => Presence::May,
    };
    g
}

fn always_setup() -> GlobalTriggerSub {
    sub(
        GT,
        "GetDatabaseTableTriggerSetup",
        "Setup",
        Some(read(None, [Always, Never, Never, Never])),
    )
}

/// sol r1 item 3, enablement: a setup in an `#if` arm its app's symbols do
/// not compile enables nothing; one in an arm they cannot decide only may.
///
/// DISCRIMINATION (2026-11-25): `family` no longer skipping a
/// `compiled_out` setup fails it (`On`); dropping the undecided-`#if` arm of
/// the setup verdict fails it at the second assert (`On`).
#[test]
fn a_setup_in_an_if_arm_enables_only_when_compiled() {
    let i = inv(vec![insert_runner(), under_if(always_setup(), Some(false))]);
    assert_eq!(
        GlobalTriggers::new(&i).any_table(DbOp::Insert).verdict,
        Verdict::Off
    );
    let i = inv(vec![insert_runner(), under_if(always_setup(), None)]);
    let v = GlobalTriggers::new(&i).any_table(DbOp::Insert).verdict;
    assert!(
        matches!(&v, Verdict::Conditional(r) if r.contains("#if CLEAN99")),
        "{v:?}"
    );
    let i = inv(vec![insert_runner(), under_if(always_setup(), Some(true))]);
    assert_eq!(
        GlobalTriggers::new(&i).any_table(DbOp::Insert).verdict,
        Verdict::On
    );
}

/// sol r1 item 3, dispatch: an unconditional setup whose only runner is
/// manual is `Conditional`, the runner named with its condition; a runner in
/// an arm its app's symbols do not compile is not a runner at all.
///
/// DISCRIMINATION (2026-11-25): `family` leaving the verdict `On` when every
/// runner only may run fails it (`On`); `dispatch_condition` ignoring
/// `manual` fails it too (no conditional runner, `On`).
#[test]
fn a_manual_only_runner_is_conditional() {
    let mut manual = insert_runner();
    manual.manual = true;
    let i = inv(vec![manual, always_setup()]);
    let v = GlobalTriggers::new(&i).any_table(DbOp::Insert);
    assert!(
        matches!(&v.verdict, Verdict::Conditional(r) if r.contains("manual")),
        "{v:?}"
    );
    assert_eq!(v.runners, vec![loc("Run")]);
    assert_eq!(v.conditional_runners.len(), 1, "{v:?}");
    let i = inv(vec![under_if(insert_runner(), Some(false)), always_setup()]);
    let v = GlobalTriggers::new(&i).any_table(DbOp::Insert);
    assert_eq!(v.verdict, Verdict::Off, "{v:?}");
    assert!(v.runners.is_empty(), "{v:?}");
}

/// sol r1 item 4: each family's runners only under that family's own
/// verdict. An enabled database insert with an `OnGlobalInsert` subscriber
/// and no mask setup names only the database runner; a mask setup's literal
/// table test keeps the mask off for other tables; a lower family's runners
/// are named as conditional.
///
/// DISCRIMINATION (2026-11-25): `verdict` unioning both families' runners
/// again fails it at the first assert (two runners); `family` reading the
/// mask before its table test again fails it at "B" (`Conditional`).
#[test]
fn each_family_names_only_its_own_runners() {
    let mask_runner = sub(GT, "OnGlobalInsert", "MaskRun", None);
    let i = inv(vec![insert_runner(), mask_runner.clone(), always_setup()]);
    let v = GlobalTriggers::new(&i).any_table(DbOp::Insert);
    assert_eq!(v.verdict, Verdict::On);
    assert_eq!(v.runners, vec![loc("Run")], "{v:?}");

    let mask_lit = sub(
        GT,
        "GetGlobalTableTriggerMask",
        "MaskSetup",
        Some(read(
            None,
            [ForTables(vec![name("A")]), Never, Never, Never],
        )),
    );
    let i = inv(vec![mask_runner.clone(), mask_lit.clone()]);
    let g = GlobalTriggers::new(&i);
    assert!(matches!(
        g.verdict(&table("A", 1), DbOp::Insert).verdict,
        Verdict::Conditional(_)
    ));
    assert_eq!(
        g.verdict(&table("B", 2), DbOp::Insert).verdict,
        Verdict::Off,
        "B"
    );

    let i = inv(vec![insert_runner(), always_setup(), mask_runner, mask_lit]);
    let v = GlobalTriggers::new(&i).verdict(&table("A", 1), DbOp::Insert);
    assert_eq!(v.verdict, Verdict::On);
    assert_eq!(v.runners, vec![loc("MaskRun"), loc("Run")]);
    assert_eq!(
        v.conditional_runners
            .iter()
            .map(|(l, _)| l.clone())
            .collect::<Vec<_>>(),
        vec![loc("MaskRun")],
        "{v:?}"
    );
}

/// sol r1 item 5: a bound publisher decides by its identity: a codeunit that
/// only shares the written name is not codeunit 49.
///
/// DISCRIMINATION (2026-11-25): `channel_of` accepting the written name
/// before the bound identity again fails it (`Some(GTM)`).
#[test]
fn a_bound_lookalike_is_not_codeunit_49() {
    assert_eq!(
        channel_of(
            "codeunit",
            None,
            "GlobalTriggerManagement",
            Some((Some(50_000), "GlobalTriggerManagement"))
        ),
        None
    );
    assert_eq!(
        channel_of(
            "codeunit",
            None,
            "GlobalTriggerManagement",
            Some((Some(49), "GlobalTriggerManagement"))
        ),
        Some(GTM)
    );
}

/// sol r2 item 3a: codeunit 49's relay must itself be dispatched in every
/// build and session before a channel-2 setup counts as unconditional: a
/// relay compiled out, under an undecided `#if`, or manual leaves the
/// downstream setup `Conditional`.
///
/// DISCRIMINATION (2026-11-25): `gtm_setup_loaded` accepting any
/// `republishes` row again fails it (`On` for the manual relay).
#[test]
fn channel_two_needs_a_dispatchable_relay() {
    let republished = sub(
        GTM,
        "OnAfterGetDatabaseTableTriggerSetup",
        "Kpi",
        Some(read(None, [Always, Never, Never, Never])),
    );
    let runner = sub(GTM, "OnAfterOnDatabaseInsert", "Log", None);
    let relay = || {
        let mut r = sub(
            GT,
            "GetDatabaseTableTriggerSetup",
            "Relay",
            Some(read(None, [Never, Never, Never, Never])),
        );
        r.republishes = true;
        r
    };
    let verdict = |relay: GlobalTriggerSub| {
        let i = inv(vec![runner.clone(), republished.clone(), relay]);
        GlobalTriggers::new(&i).any_table(DbOp::Insert).verdict
    };
    assert_eq!(verdict(relay()), Verdict::On, "precondition");
    let mut manual = relay();
    manual.manual = true;
    for (what, r) in [
        ("manual", manual),
        ("compiled out", under_if(relay(), Some(false))),
        ("undecided", under_if(relay(), None)),
    ] {
        let v = verdict(r);
        assert!(
            matches!(&v, Verdict::Conditional(why) if why.contains("codeunit 49")),
            "{what}: {v:?}"
        );
    }
}

/// sol r2 item 3b: an unreadable runner candidate is no definite runner: an
/// unconditional setup with one manual runner and one unreadable candidate
/// stays `Conditional`, and the candidate carries its condition.
///
/// DISCRIMINATION (2026-11-25): the downgrade requiring no unreadable runner
/// again fails it (`On`).
#[test]
fn an_unreadable_runner_is_no_definite_runner() {
    let mut manual = insert_runner();
    manual.manual = true;
    let mut i = inv(vec![manual, always_setup()]);
    i.unreadable.push(UnreadableSub {
        object_type_lc: Some("codeunit".into()),
        publisher_id: None,
        publisher_name_lc: None,
        event_lc: Some("ondatabaseinsert".into()),
        element_lc: None,
        subscriber: loc("Hidden"),
        why: "unreadable".into(),
    });
    let v = GlobalTriggers::new(&i).any_table(DbOp::Insert);
    assert!(matches!(v.verdict, Verdict::Conditional(_)), "{v:?}");
    assert_eq!(v.runners, vec![loc("Hidden"), loc("Run")]);
    assert!(
        v.conditional_runners
            .iter()
            .any(|(l, why)| *l == loc("Hidden") && why.contains("could not read")),
        "{v:?}"
    );
}

// ---- the declared need ---------------------------------------------------

fn fixture_inputs() -> std::sync::Arc<crate::program::inputs::WorkspaceInputs> {
    let ws =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/table-events/ws");
    crate::program::inputs::WorkspaceInputs::read(&ws, &Default::default())
}

/// A model built without `table_events` holds no inventory, and reading it
/// fails loudly: "not built" never reads as "no subscriber, all off".
///
/// DISCRIMINATION (2026-11-25, review r1 cost item): building an empty
/// inventory instead of `None` when undeclared fails it (no panic).
#[test]
#[should_panic(expected = "table-event inventory not built: declare ViewNeeds::table_events")]
fn reading_the_inventory_not_built_panics() {
    use crate::program::model::workspace::AssemblyNeeds;
    let m = crate::program::model::program_calls::assemble_and_resolve_workspace_program(
        &fixture_inputs(),
        true,
        AssemblyNeeds::BASE,
    )
    .expect("model");
    let _ = global_triggers(&m);
}

/// The one view builder hands a view's `table_events` need to the attach,
/// in both universes (the USE in `build_view_model`).
///
/// DISCRIMINATION (2026-11-25): dropping `table_events` from
/// `ViewNeeds::assembly` fails it (the inventory is not built).
#[test]
fn a_view_that_declares_table_events_builds_them() {
    use crate::engine::batch::job::{ViewKey, ViewNeeds};
    for single_app in [true, false] {
        let i = fixture_inputs();
        let key = ViewKey::new(&i.workspace, single_app, false);
        let view =
            crate::engine::gate::run::build_view_model(&i, &key, ViewNeeds::TABLE_EVENTS, |_| {})
                .unwrap_or_else(|_| panic!("view (single_app {single_app})"))
                .expect("a model view");
        let m = view.target.resolved();
        let t = m.events.tables();
        assert!(
            t.tables.iter().any(|t| t.name == "T Lone"),
            "single_app {single_app}"
        );
        let lone = t.tables.iter().find(|t| t.name == "T Lone").unwrap();
        assert_eq!(
            global_triggers(m).verdict(lone, DbOp::Insert).verdict,
            Verdict::On,
            "single_app {single_app}"
        );
    }
}
