//! ENG-1056: when the search over known tables runs, and that its judgment stays with the entry.
//! What it answers is in `tests/cli/cli_prove_lost_table.rs`.

use std::sync::Arc;

use super::super::{LiteralReach, guards_of_routines};
use super::{KNOWN_BUILDS, LostMark};
use crate::engine::l4::capability_cone::R3a5CrossAppBase;
use crate::engine::l5::digest::wave2_index_tests::tree_over;
use crate::engine::l5::digest::{DigestEffectResult, DigestEntryResult};
use crate::engine::l5::digest_cli::{
    BoundaryMode, ReachWorkers, note_lost_tables, passed_root_entries,
};
use crate::engine::l5::prove::ProveQuestion;
use crate::engine::l5::snapshot::CapabilitySnapshot;

/// `Lost` writes the log only if `R` holds a Doc, after `Relate` lost its table. `Kept` never
/// loses it. Nothing calls `NeverCalled`, which has a check of its own.
const SOURCE: &str = r#"table 50101 "LU Entry" { fields { field(1; K; Integer) { } } }
table 50102 "LU Doc" { fields { field(1; K; Integer) { } } }
table 50103 "LU Log" { fields { field(1; K; Integer) { } } }
codeunit 50110 "LU Lost"
{
    procedure Lost()
    var
        Entry: Record "LU Entry";
        R: RecordRef;
    begin
        R.GetTable(Entry);
        Relate(R);
        LogDoc(R);
    end;

    procedure Kept()
    var
        Doc: Record "LU Doc";
        R: RecordRef;
    begin
        R.GetTable(Doc);
        LogDoc(R);
    end;

    local procedure NeverCalled(var F: RecordRef)
    var
        Log: Record "LU Log";
    begin
        if F.Number <> Database::"LU Doc" then
            exit;
        Log.Delete();
    end;

    local procedure Relate(var F: RecordRef)
    var
        M: RecordRef;
        N: Integer;
    begin
        M.Open(N);
        SetLink(M, 1, F, 1);
    end;

    local procedure SetLink(var M: RecordRef; I: Integer; var F: RecordRef; J: Integer)
    var
        P: FieldRef;
        Q: FieldRef;
    begin
        P := M.Field(I);
        Q := F.Field(J);
        P.SetRange(Q.Value());
    end;

    local procedure LogDoc(var F: RecordRef)
    var
        Log: Record "LU Log";
    begin
        if F.Number <> Database::"LU Doc" then
            exit;
        Log.Insert();
    end;
}
"#;

struct Fixture {
    base: R3a5CrossAppBase,
    tree: CapabilitySnapshot,
    _dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("app.json"),
            r#"{"id":"10561056-0000-4000-8000-000000000001","name":"LU","publisher":"t","version":"1.0.0.0"}"#,
        )
        .unwrap();
        std::fs::write(dir.path().join("src/Lost.al"), SOURCE).unwrap();
        let (base, tree) = tree_over(
            dir.path(),
            crate::engine::l4::cone_derived::WitnessScope::All,
        );
        KNOWN_BUILDS.with(|n| n.set(0));
        Fixture {
            base,
            tree,
            _dir: dir,
        }
    }

    fn id(&self, routine: &str) -> String {
        let routines = &self.base.resolved.workspace.routines;
        let r = routines.iter().find(|r| r.name == routine);
        r.expect("a model routine").stable_routine_id.clone()
    }

    /// `routine`'s entry as a revision keeps it, after a pass for `asks`.
    fn entry(&self, routine: &str, asks: &[ProveQuestion]) -> DigestEntryResult {
        let roots = [self.id(routine)];
        let model = &self.base.resolved;
        let (on, serial) = (BoundaryMode::On, ReachWorkers::SERIAL);
        let mut out = passed_root_entries(&self.tree, model, &roots, false, on, serial, asks);
        out.pop().flatten().expect("an entry")
    }

    /// Whether the log's row says it rests on a lost table, for a reader of `entry` that asks
    /// `asks`.
    fn log_is_lost(&self, entry: &DigestEntryResult, asks: &[ProveQuestion]) -> bool {
        let mut own = [entry.clone()];
        note_lost_tables(&self.tree, &self.base.resolved, &mut own, asks);
        let row = own[0].effects.iter().find(|e| e.effect_type == "DB_INSERT");
        let notes = row.expect("the log's row").flow_notes.as_ref();
        notes.is_some_and(|n| n.lost.is_some())
    }
}

fn builds() -> usize {
    KNOWN_BUILDS.with(std::cell::Cell::get)
}

fn writes(table: &str) -> Vec<ProveQuestion> {
    ProveQuestion::of_tables(&[table.to_string()])
}

/// Break: judging whatever `asks` says (the pass, or `note_lost_tables`).
#[test]
fn only_a_question_that_reads_a_row_runs_the_search_over_known_tables() {
    let f = Fixture::new();
    let entry = f.entry("Lost", &[]);
    assert!(entry.lost.open(), "the pass says that a row may rest on it");
    assert!(!f.log_is_lost(&entry, &[]));
    assert!(!f.log_is_lost(&entry, &writes("LU Entry")));
    f.entry("Lost", &writes("LU Entry"));
    assert_eq!(builds(), 0, "no question reads the row");

    // One that does: the pass itself judges, and the reader finds that.
    let entry = f.entry("Lost", &writes("LU Log"));
    assert_eq!(builds(), 1);
    assert!(f.log_is_lost(&entry, &writes("LU Log")));
    assert_eq!(builds(), 1, "the reader judges nothing again");
}

/// Break: a judgment made on a copy of its own (`LostMark`'s cell not shared).
#[test]
fn a_kept_entry_is_judged_once_for_every_later_question() {
    let f = Fixture::new();
    let kept = f.entry("Lost", &[]);
    assert!(f.log_is_lost(&kept, &writes("LU Log")));
    assert!(f.log_is_lost(&kept, &writes("LU Log")));
    assert_eq!(builds(), 1);
    let row = kept.effects.iter().find(|e| e.effect_type == "DB_INSERT");
    let notes = row.expect("the log's row").flow_notes.as_ref();
    assert!(
        notes.is_none_or(|n| n.lost.is_none()),
        "the kept entry itself says nothing: digest and explain read it too"
    );
}

/// Break: the default mark `clear`.
#[test]
fn an_entry_without_a_mark_counts_as_one_that_passed_an_unknown_table() {
    let f = Fixture::new();
    let mut entry = f.entry("Lost", &[]);
    entry.lost = LostMark::default();
    assert!(entry.lost.open() && entry.lost.unsaid());
    assert!(f.log_is_lost(&entry, &writes("LU Log")));

    // One whose table never was lost is marked so, and costs nothing.
    let before = builds();
    let kept = f.entry("Kept", &writes("LU Log"));
    assert!(!kept.lost.open() && !kept.lost.unsaid());
    assert!(!f.log_is_lost(&kept, &writes("LU Log")));
    assert_eq!(builds(), before);
}

/// Neither search rules on an operation that no routine holds, so its row stays as it is. (Set by
/// hand: no example here makes one.)
/// Break: a row that the known tables do not reach is lost, also where the first search has none.
#[test]
fn a_row_no_search_can_place_is_not_judged() {
    let f = Fixture::new();
    // The insert's, not that of `M.Open(N)`: a call, no record operation.
    let error = |e: &DigestEffectResult| {
        e.effect_type == "ERROR_IMPLICIT" && e.evidence_operation_id.is_some()
    };
    let error_is_lost = |op: Option<&str>| {
        let mut entry = [f.entry("Lost", &[])];
        let row = entry[0].effects.iter_mut().find(|e| error(e)).unwrap();
        if let Some(op) = op {
            row.evidence_operation_id = Some(op.to_string());
        }
        let model = &f.base.resolved;
        note_lost_tables(&f.tree, model, &mut entry, &[ProveQuestion::ThrowsError]);
        let notes = entry[0].effects.iter().find(|e| error(e)).unwrap();
        let notes = notes.flow_notes.as_ref();
        notes.is_some_and(|n| n.lost.is_some())
    };
    assert!(error_is_lost(None), "the insert's error, behind the check");
    assert!(!error_is_lost(Some("no routine's")));
}

/// The second search may walk into a routine the first never did: its checks must be there. They
/// are the same for both, of every routine.
/// Break: no guards in `known_tables`.
#[test]
fn the_search_over_known_tables_has_every_routines_checks() {
    let f = Fixture::new();
    let model = &f.base.resolved;
    let reach = LiteralReach::new(&f.tree, model);
    let known = reach.known_tables(&f.tree, model);
    assert!(known.flow.usable());
    assert!(known.guards.contains_key(f.id("NeverCalled").as_str()));
    assert!(known.guards.contains_key(f.id("LogDoc").as_str()));
    assert_eq!(*known.guards, guards_of_routines(&known.flow, model));
    assert!(Arc::ptr_eq(&reach.walk, &known.walk));
}
