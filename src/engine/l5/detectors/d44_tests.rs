//! ENG-757: d44 reports one finding per event, kind and own subscriber, over two apps: the
//! library "Lib" (publisher "Pub", tables "T1".."T9", its own subscribers) and the workspace,
//! which raises the event through `Pub.Raise`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use super::DETECTOR;
use crate::engine::l4::capability_cone::build_cross_app_base_from;
use crate::engine::l5::finding::Finding;
use crate::engine::l5::registry::{assembly_needs, run_detectors_cross_app};
use crate::program::inputs::WorkspaceInputs;
use crate::program::resolved::{ProgramScope, ResolvedProgram};

/// A subscriber: its codeunit's name and what it does, one word per operation: `W1` inserts into
/// "T1", `M1` modifies it, `R1` reads it.
type Sub<'a> = (&'a str, &'a str);

/// A codeunit per subscriber of `OnPost`, numbered from `first` by its name (`A`, `L1`), so one
/// more moves no other's number; two with one name become two overloads in one codeunit (the
/// second takes the event's parameter).
fn codeunits(first: usize, subs: &[Sub]) -> String {
    let mut bodies: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (name, does) in subs {
        let mut vars: BTreeSet<&str> = BTreeSet::new();
        let mut body = String::new();
        for word in does.split_whitespace() {
            let (op, t) = word.split_at(1);
            vars.insert(t);
            body += &match op {
                "W" => format!("        T{t}.Insert();\n"),
                "M" => format!("        T{t}.Modify();\n"),
                "R" => format!("        if T{t}.FindFirst() then;\n"),
                _ => panic!("{word}"),
            };
        }
        let vars: String = vars
            .iter()
            .map(|t| format!("        T{t}: Record \"T{t}\";\n"))
            .collect();
        let of = bodies.entry(name).or_default();
        let param = if of.is_empty() { "" } else { "Doc: Integer" };
        of.push(format!(
            "    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Pub\", 'OnPost', '', false, false)]\n    local procedure Handle({param})\n    var\n{vars}    begin\n{body}    end;\n"
        ));
    }
    bodies
        .iter()
        .map(|(name, procs)| {
            let digit = name[1..].parse::<usize>().unwrap_or(0);
            let number = first + usize::from(name.as_bytes()[0] - b'A') * 10 + digit;
            format!("codeunit {number} \"{name}\"\n{{\n{}}}\n", procs.join("\n"))
        })
        .collect()
}

fn write(root: &Path, file: &str, text: &str) {
    let p = root.join(file);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// The two apps, with the library's and the workspace's subscribers of `OnPost`.
fn apps(lib: &[Sub], own: &[Sub]) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let lib_id = "dc0dc0dc-0000-4000-8000-000000000757";
    write(
        t.path(),
        "lib/app.json",
        &format!(
            r#"{{"id":"{lib_id}","name":"Lib","publisher":"p","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":60000,"to":60999}}]}}"#
        ),
    );
    let tables: String = (1..=9)
        .map(|n| {
            format!("table 6000{n} \"T{n}\"\n{{\n    fields\n    {{\n        field(1; \"No.\"; Integer) {{ }}\n    }}\n}}\n")
        })
        .collect();
    write(t.path(), "lib/src/Tables.al", &tables);
    write(
        t.path(),
        "lib/src/Pub.al",
        "codeunit 60100 \"Pub\"\n{\n    procedure Raise()\n    begin\n        OnPost(1);\n    end;\n\n    [IntegrationEvent(false, false)]\n    procedure OnPost(Doc: Integer)\n    begin\n    end;\n}\n",
    );
    write(t.path(), "lib/src/Subs.al", &codeunits(60200, lib));
    write(
        t.path(),
        "ws/app.json",
        &format!(
            r#"{{"id":"437dbf0e-84ff-417a-965d-ed2bb9650757","name":"Own","publisher":"p","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":50000,"to":50999}}],"dependencies":[{{"id":"{lib_id}","name":"Lib","publisher":"p","version":"1.0.0.0"}}]}}"#
        ),
    );
    write(
        t.path(),
        "ws/al-sem.dependencies.json",
        r#"{ "sources": ["../lib"] }"#,
    );
    write(
        t.path(),
        "ws/src/Root.al",
        "codeunit 50000 \"Root\"\n{\n    trigger OnRun()\n    var\n        Pub: Codeunit \"Pub\";\n    begin\n        Pub.Raise();\n    end;\n}\n",
    );
    write(t.path(), "ws/src/Subs.al", &codeunits(50100, own));
    t
}

/// d44 alone, as `alsem analyze` runs it at `--scope primary` or `--scope all`.
fn d44(lib: &[Sub], own: &[Sub], primary: bool) -> Vec<Finding> {
    d44_on(&apps(lib, own), primary)
}

fn d44_on(t: &tempfile::TempDir, primary: bool) -> Vec<Finding> {
    d44_changed(t, primary, |_| ())
}

/// [`d44_on`], with the model changed by `change` before d44 runs.
fn d44_changed(
    t: &tempfile::TempDir,
    primary: bool,
    change: impl FnOnce(&mut crate::program::model::workspace::Model),
) -> Vec<Finding> {
    let inputs = Arc::new(WorkspaceInputs::read(
        &t.path().join("ws"),
        &Default::default(),
    ));
    let detectors: Vec<_> = crate::engine::l5::detectors::registered_detectors()
        .into_iter()
        .filter(|d| d.name == DETECTOR)
        .collect();
    assert_eq!(detectors.len(), 1);
    let mut base = build_cross_app_base_from(
        ResolvedProgram::build(&inputs, ProgramScope::CrossApp),
        &inputs,
        false,
        assembly_needs(&detectors),
    )
    .unwrap_or_else(|_| panic!("cross-app base"));
    change(&mut base.resolved);
    let out = run_detectors_cross_app(&base, &detectors, primary);
    let stats = &out.detector_stats[0].skipped;
    assert!(stats.is_empty(), "nothing is capped or held: {stats:?}");
    out.findings
}

/// A finding as (kind, the codeunit it sits at, its tables' numbers); a dependency-only one sits
/// at "Pub".
fn shape(f: &Finding) -> (&str, String, Vec<String>) {
    let kind = f.id.split('/').next().unwrap();
    let tables = f
        .affected_tables
        .iter()
        .map(|t| t.rsplit('/').next().unwrap()[4..].to_string())
        .collect();
    let at = match f.evidence_path.first() {
        Some(s) if s.routine_id == f.primary_location.enclosing_routine_id => {
            s.note.split('"').nth(1).unwrap().to_string()
        }
        _ => {
            assert!(
                f.primary_location.enclosing_routine_id.ends_with("/60100"),
                "{:?}",
                f.primary_location
            );
            "Pub".to_string()
        }
    };
    (kind, at, tables)
}

fn shapes(found: &[Finding]) -> Vec<(&str, String, Vec<String>)> {
    let mut s: Vec<_> = found.iter().map(shape).collect();
    s.sort();
    s
}

fn want<'a>(rows: &[(&'a str, &str, &str)]) -> Vec<(&'a str, String, Vec<String>)> {
    let mut w: Vec<_> = rows
        .iter()
        .map(|(k, at, ts)| {
            let ts = ts.split_whitespace().map(str::to_string).collect();
            (*k, at.to_string(), ts)
        })
        .collect();
    w.sort();
    w
}

fn prints(found: &[Finding]) -> BTreeSet<String> {
    found
        .iter()
        .map(|f| f.fingerprint.clone().expect("a fingerprint"))
        .collect()
}

/// One finding per own subscriber with all its shared tables, each naming the other and what it
/// does; a subscriber that shares no table is not named, and pairs that share nothing with each
/// other stay apart.
#[test]
fn one_finding_per_own_subscriber_with_all_its_tables() {
    let own = [
        ("A", "W1 W2 M2 W3"),
        ("B", "W1 W2 W3"),
        ("C", "W4"),
        ("D", "W5"),
        ("E", "W5"),
    ];
    let found = d44(&[], &own, true);
    assert_eq!(
        shapes(&found),
        want(&[
            ("d44", "A", "1 2 3"),
            ("d44", "B", "1 2 3"),
            ("d44", "D", "5"),
            ("d44", "E", "5"),
        ])
    );
    let a = found.iter().find(|f| shape(f).1 == "A").unwrap();
    assert_eq!(
        a.root_cause,
        "On event OnPost of Codeunit \"Pub\", 2 subscribers write the same 3 tables, and AL does \
         not define which of them runs first: Handle in Codeunit \"A\", Handle in Codeunit \"B\". \
         T1: Handle in Codeunit \"A\" (insert), Handle in Codeunit \"B\" (insert). \
         T2: Handle in Codeunit \"A\" (insert, modify), Handle in Codeunit \"B\" (insert). \
         T3: Handle in Codeunit \"A\" (insert), Handle in Codeunit \"B\" (insert)."
    );
    let b = found.iter().find(|f| shape(f).1 == "B").unwrap();
    assert!(b.root_cause.contains("Codeunit \"A\""), "{}", b.root_cause);
    assert_eq!(prints(&found).len(), 4);
}

/// The root cause says "the same" tables only when every subscriber it counts touches them all.
#[test]
fn the_root_cause_is_true_when_the_others_share_one_table_each() {
    let says = |lib: &[Sub], own: &[Sub], id: &str, at: &str| -> String {
        let found = d44(lib, own, false);
        let f = found
            .iter()
            .find(|f| (shape(f).0, shape(f).1.as_str()) == (id, at))
            .unwrap_or_else(|| panic!("{id} at {at}: {:?}", shapes(&found)));
        let text = f.root_cause.split_once("\"Pub\", ").unwrap().1;
        text.split_once(", and AL").unwrap().0.to_string()
    };
    let own = [("A", "W1 W2"), ("B", "W1"), ("C", "W2")];
    let some = "each write a table that another of them writes";
    assert_eq!(says(&[], &own, "d44", "A"), format!("3 subscribers {some}"));
    assert_eq!(
        says(&[], &own, "d44", "B"),
        "2 subscribers write the same table"
    );
    // All three share T2, but not T1.
    let own = [("A", "W1 W2"), ("B", "W1 W2"), ("C", "W2")];
    assert_eq!(says(&[], &own, "d44", "A"), format!("3 subscribers {some}"));
    let lib = [("L1", "W1"), ("L2", "W1"), ("L3", "W2"), ("L4", "W2")];
    assert_eq!(
        says(&lib, &[], "d44", "Pub"),
        format!("4 subscribers {some}")
    );
    let own = [("A", "W1 R2"), ("B", "R1"), ("C", "W2")];
    assert_eq!(
        says(&[], &own, "d44-rw", "A"),
        "3 subscribers each write a table that another of them reads, or read one that another writes"
    );
    assert_eq!(
        says(&[], &own, "d44-rw", "B"),
        "2 subscribers write and read the same table"
    );
}

/// Read/write is reported at both sides of an own pair; the same table in both kinds gives two
/// findings, and the root cause spells out five tables of many while the finding holds them all.
#[test]
fn an_own_reader_and_writer_each_get_a_finding() {
    let found = d44(&[], &[("A", "W1"), ("B", "R1")], true);
    assert_eq!(
        shapes(&found),
        want(&[("d44-rw", "A", "1"), ("d44-rw", "B", "1")])
    );
    for f in &found {
        for name in ["\"A\" (insert)", "read by Handle in Codeunit \"B\""] {
            assert!(f.root_cause.contains(name), "{}", f.root_cause);
        }
    }
    let both = d44(&[], &[("A", "W1"), ("B", "W1"), ("C", "R1")], true);
    assert_eq!(
        shapes(&both),
        want(&[
            ("d44", "A", "1"),
            ("d44", "B", "1"),
            ("d44-rw", "A", "1"),
            ("d44-rw", "B", "1"),
            ("d44-rw", "C", "1"),
        ])
    );
    assert_eq!(prints(&both).len(), 5);
    let all = "W1 W2 W3 W4 W5 W6 W7";
    let many = d44(&[], &[("A", all), ("B", all)], true);
    assert_eq!(many[0].affected_tables.len(), 7);
    assert!(
        many[0].root_cause.ends_with(". And 2 more."),
        "{}",
        many[0].root_cause
    );
}

/// The tables no own subscriber writes: one finding per kind at the publisher, only at `--scope
/// all`. An own subscriber that reads such a table is named there and has no finding (ENG-872).
#[test]
fn what_only_dependencies_write_stays_out_of_the_primary_scope() {
    let lib = [("L1", "W1 W2 W3"), ("L2", "W2 W3")];
    let own = [("A", "W1 R2")];
    assert_eq!(shapes(&d44(&lib, &own, true)), want(&[("d44", "A", "1")]));
    let all = d44(&lib, &own, false);
    assert_eq!(
        shapes(&all),
        want(&[
            ("d44", "A", "1"),
            ("d44", "Pub", "2 3"),
            ("d44-rw", "Pub", "2"),
        ])
    );
    assert_eq!(prints(&all).len(), 3);
    let at_a = all.iter().find(|f| shape(f).1 == "A").unwrap();
    assert!(
        at_a.root_cause
            .contains("Handle in dependency Codeunit \"L1\" (insert)"),
        "{}",
        at_a.root_cause
    );
    let read = all.iter().find(|f| f.id.starts_with("d44-rw/")).unwrap();
    assert!(
        read.root_cause.contains("read by Handle in Codeunit \"A\""),
        "{}",
        read.root_cause
    );
}

/// A publisher whose app has no source (its object row has no place): the finding shows a
/// dependency writer's file and line, and is still the publisher's, with the same fingerprint.
/// Break: use the object's place without asking whether it has one -> the file is empty.
#[test]
fn a_publisher_without_source_gives_a_finding_with_a_file() {
    let t = apps(&[("L1", "W1"), ("L2", "W1")], &[]);
    let with = d44_on(&t, false);
    let without = d44_changed(&t, false, |m| {
        let mut pubs = m.workspace.objects.iter_mut().filter(|o| o.name == "Pub");
        assert!(pubs.next().unwrap().source_anchor.take().is_some());
        assert!(pubs.next().is_none());
    });
    let place = |f: &[Finding]| f[0].primary_location.source_unit_id.clone();
    assert!(place(&with).ends_with("Pub.al"), "{}", place(&with));
    assert!(place(&without).ends_with("Subs.al"), "{}", place(&without));
    assert_eq!(shapes(&without), want(&[("d44", "Pub", "1")]));
    assert_eq!(prints(&with), prints(&without));
}

/// The card's condition: accept every finding, then add an own subscriber, a writer or a reader:
/// its finding is new, and it is the only new one.
#[test]
fn a_new_own_subscriber_is_new_against_a_baseline() {
    let baseline = prints(&d44(&[], &[("A", "W1"), ("B", "W1"), ("R", "R1")], true));
    for (does, kinds) in [("W1", vec!["d44", "d44-rw"]), ("R1", vec!["d44-rw"])] {
        let own = [("A", "W1"), ("B", "W1"), ("R", "R1"), ("New", does)];
        let mut new: Vec<Finding> = d44(&[], &own, true);
        new.retain(|f| !baseline.contains(f.fingerprint.as_ref().unwrap()));
        let rows: Vec<_> = kinds.iter().map(|k| (*k, "New", "1")).collect();
        assert_eq!(shapes(&new), want(&rows), "{does}");
    }
}

/// Neither fingerprint of a finding moves when a table joins it, or another dependency
/// subscriber, whether that one sorts first or last.
#[test]
fn a_new_table_or_dependency_subscriber_moves_no_fingerprint() {
    let keys = |found: &[Finding], ix: &dyn Fn(&Finding) -> String| -> BTreeSet<_> {
        found
            .iter()
            .map(|f| (f.fingerprint.clone().unwrap(), ix(f)))
            .collect()
    };
    let loose = |f: &Finding| {
        f.loose_subject
            .as_ref()
            .expect("a loose subject")
            .key
            .clone()
    };
    let place = |f: &Finding| f.primary_location.enclosing_routine_id.clone();
    let of = |lib: &[Sub], own: &[Sub]| {
        let found = d44(lib, own, false);
        assert_eq!(found.len(), 2, "{:?}", shapes(&found));
        assert!(
            found
                .iter()
                .all(|f| f.loose_subject.as_ref().is_some_and(|s| !s.own_table))
        );
        let first = found
            .iter()
            .find(|f| shape(f).1 == "Pub")
            .map(|f| f.evidence_path[0].note.clone())
            .unwrap();
        (keys(&found, &loose), keys(&found, &place), first)
    };
    let lib = [("L1", "W1 W2"), ("L2", "W2")];
    let before = of(&lib, &[("A", "W1")]);
    let table = of(&[("L1", "W1 W2 W3 W4"), ("L2", "W2 W3")], &[("A", "W1 W4")]);
    assert_eq!((&before.0, &before.1), (&table.0, &table.1));
    // Subscribers sort by routine id, which holds a hash: names are tried until one sorted
    // first and one did not.
    let mut seen = BTreeSet::new();
    for name in (b'M'..=b'Z').flat_map(|l| (1..=9).map(move |d| format!("{}{d}", l as char))) {
        let after = of(&[lib[0], lib[1], (&name, "W1 W2")], &[("A", "W1")]);
        assert_eq!((&before.0, &before.1), (&after.0, &after.1), "{name}");
        seen.insert(after.2.contains(&name));
        if seen.len() == 2 {
            return;
        }
    }
    panic!("precondition: a name that sorts first and one that does not: {seen:?}");
}

/// Two own subscribers with one name in one object: two findings with two fingerprints, so
/// accepting one leaves the other.
#[test]
fn overloads_do_not_share_a_fingerprint() {
    let found = d44(&[], &[("A", "W1"), ("A", "W1")], true);
    assert_eq!(found.len(), 2, "{:?}", shapes(&found));
    assert_ne!(found[0].id, found[1].id);
    assert_eq!(prints(&found).len(), 2);
}

/// The path the finding at `A` shows for `A`, a subscriber with `body`, beside a plain writer
/// `B` of "T1": each step without the names around it (`Go > Put`, `Put inserts into T1`).
/// `Far.Go` reaches `Store.Put(true)` and `Store.Keep` with a physical record, two calls away.
fn path_of(body: &str) -> Vec<String> {
    let t = apps(&[], &[("B", "W1")]);
    let a = format!(
        r#"codeunit 50200 "A"
{{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Pub", 'OnPost', '', false, false)]
    local procedure Handle()
    var
        Temp: Record "T1" temporary;
        Store: Codeunit "Store";
        Far: Codeunit "Far";
    begin
{body}    end;
}}

codeunit 50201 "Far"
{{
    procedure Go()
    var
        Store: Codeunit "Store";
    begin
        Store.Put(true);
    end;

    procedure GoKeep()
    var
        Real: Record "T1";
        Store: Codeunit "Store";
    begin
        Store.Keep(Real);
    end;
}}

codeunit 50202 "Store"
{{
    procedure Put(Really: Boolean)
    var
        T1: Record "T1";
    begin
        if Really then
            T1.Insert();
    end;

    procedure Keep(var Rec: Record "T1")
    begin
        Rec.Insert();
    end;

    procedure Move()
    var
        T1: Record "T1";
    begin
        T1.Rename(2);
    end;

    procedure Look()
    var
        T1: Record "T1";
    begin
        if T1.FindFirst() then;
    end;
}}
"#
    );
    write(t.path(), "ws/src/A.al", &a);
    let found = d44_on(&t, true);
    let at_a: Vec<&Finding> = found.iter().filter(|f| shape(f).1 == "A").collect();
    assert_eq!(at_a.len(), 1, "{:?}", shapes(&found));
    let name = "Handle in Codeunit \"A\"";
    let b = "Handle in Codeunit \"B\"";
    // Each chain, A's and then B's, ends at one operation.
    let ends = at_a[0].evidence_path.iter();
    let ends: Vec<bool> = ends
        .filter(|s| s.operation_id.is_some())
        .map(|s| s.note.starts_with(name))
        .collect();
    assert_eq!(ends, [true, false]);
    let mut steps: Vec<String> = Vec::new();
    for s in &at_a[0].evidence_path {
        let n = &s.note;
        assert!(n.starts_with(name) || n.starts_with(b), "{n}");
        assert!(!n.contains("not found"), "{n}");
        if let Some(step) = n.strip_prefix(&format!("{name}: ")) {
            let bare: Vec<&str> = step.split(" in Codeunit \"").collect();
            let mut text = bare[0].to_string();
            for part in &bare[1..] {
                text += part.split_once('"').unwrap().1;
            }
            steps.push(text.replace(" runs ", " > "));
        }
    }
    steps
}

/// The calls to the write are shown, to the last step's operation.
#[test]
fn the_evidence_shows_the_calls_to_the_table() {
    assert_eq!(
        path_of("        Far.Go();\n"),
        ["Handle > Go", "Go > Put", "Put inserts into T1"]
    );
    assert_eq!(
        path_of("        Store.Move();\n"),
        ["Handle > Move", "Move renames a record in T1"]
    );
    assert_eq!(
        path_of("        Store.Look();\n"),
        ["Handle > Look", "Look reads T1"]
    );
    assert!(path_of("        Store.Put(true);\n        Store.Look();\n")[1].contains("inserts"));
}

/// A shorter way that does not touch the physical table for this subscriber is not the path, also
/// when both end in one routine: a temporary record, an argument the guard refuses, a dead call.
#[test]
fn a_way_with_a_temporary_record_is_no_path() {
    assert_eq!(
        path_of("        Store.Keep(Temp);\n        Far.GoKeep();\n"),
        ["Handle > GoKeep", "GoKeep > Keep", "Keep inserts into T1"]
    );
    // Nor is the subscriber's own insert into its temporary record the end of the path.
    assert_eq!(
        path_of("        Temp.Insert();\n        Far.Go();\n"),
        ["Handle > Go", "Go > Put", "Put inserts into T1"]
    );
}

#[test]
fn a_way_a_guard_refuses_is_no_path() {
    assert_eq!(
        path_of("        Store.Put(false);\n        Far.Go();\n"),
        ["Handle > Go", "Go > Put", "Put inserts into T1"]
    );
}

#[test]
fn a_dead_call_is_no_path() {
    assert_eq!(
        path_of("        Far.Go();\n        exit;\n        Store.Put(true);\n"),
        ["Handle > Go", "Go > Put", "Put inserts into T1"]
    );
}
