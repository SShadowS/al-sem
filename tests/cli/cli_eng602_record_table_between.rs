//! ENG-602: a record write on a table not known (`RR.Modify(true)` on a RecordRef the
//! engine cannot place) may run any table's triggers and table events, so it may commit.
//! `commit-between` said a definite `no` across one. It now blocks where the write can run
//! between A and B (a site between them, what those call, and the triggers and subscribers
//! their operations fire), and nowhere else.

use std::process::Command;

use serde_json::Value;

const TABLES: &str = r#"table 50960 "U W" { fields { field(1; A; Integer) { } } keys { key(PK; A) { } } }
table 50961 "U T"
{
    // Validate code somewhere, so a FieldRef.Validate on a table not known may run some.
    fields { field(1; A; Integer) { trigger OnValidate() begin RR.Modify(true); end; } }
    keys { key(PK; A) { } }
    var
        RR: RecordRef;

    trigger OnModify()
    begin
        RR.Modify(true);
    end;
}
codeunit 50962 "U Help"
{
    procedure Write(var RR: RecordRef)
    begin
        RR.Modify(true);
    end;

    procedure Nothing()
    begin
    end;

    procedure GetSym(): Record "U Sym T"
    var
        R: Record "U Sym T";
    begin
        exit(R);
    end;
}
table 50964 "U S" { fields { field(1; A; Integer) { } } keys { key(PK; A) { } } }
codeunit 50965 "U Sub"
{
    var
        RR: RecordRef;

    [EventSubscriber(ObjectType::Table, Database::"U S", 'OnAfterInsertEvent', '', false, false)]
    local procedure OnInsertS(var Rec: Record "U S")
    begin
        RR.Modify(true);
    end;
}
"#;

const DEP_GUID: &str = "60260260-0000-4000-8000-0000000006d0";

/// A table from symbols only: its triggers are not known, so a write on it opens as on a
/// table not known (a call result's write appends an operation with no operation site).
const SYM_GUID: &str = "60260260-0000-4000-8000-0000000006e0";
const SYM_DEP: &str = r#"{"id":"60260260-0000-4000-8000-0000000006e0","name":"USym","publisher":"probe","version":"1.0.0.0"}"#;

/// Dependency code on the route: `Seg` raises `OnA` (A's subscriber), writes on a table
/// not known, then raises `OnB` (B's subscriber). The model keeps no calls of it.
const DEP_SOURCE: &str = r#"codeunit 50970 "U Dep"
{
    procedure Seg(var RR: RecordRef)
    begin
        OnA();
        RR.Modify(true);
        OnB();
    end;

    procedure SegCase(var RR: RecordRef)
    begin
        OnA();
        case true of
            RR.Modify(true):
                ;
        end;
        OnB();
    end;

    [IntegrationEvent(false, false)]
    procedure OnA()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnB()
    begin
    end;
}
"#;

fn workspace(root: &str, dep: bool) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    let deps = if dep {
        format!(
            r#"[{SYM_DEP},{{"id":"{DEP_GUID}","name":"UDep","publisher":"probe","version":"1.0.0.0"}}]"#
        )
    } else {
        format!("[{SYM_DEP}]")
    };
    crate::symbol_app::write_symbol_app(
        &t.path().join(".alpackages/probe_USym_1.0.0.0.app"),
        SYM_GUID,
        "USym",
        "1.0.0.0",
        &format!(
            r#"{{"RuntimeVersion":"13.0","AppId":"{SYM_GUID}","Name":"USym","Publisher":"probe","Version":"1.0.0.0","Tables":[{{"Id":70980,"Name":"U Sym T","Fields":[{{"Id":1,"Name":"A","TypeDefinition":{{"Name":"Integer"}}}}]}}]}}"#
        ),
    );
    std::fs::write(
        t.path().join("app.json"),
        format!(
            r#"{{"id":"60260260-0000-4000-8000-000000000602","name":"U602","publisher":"t","version":"1.0.0.0","dependencies":{deps}}}"#
        ),
    )
    .unwrap();
    std::fs::write(t.path().join("src/t.al"), TABLES).unwrap();
    std::fs::write(t.path().join("src/r.al"), root).unwrap();
    if dep {
        crate::symbol_app::write_source_app(
            &t.path().join(".alpackages/probe_UDep_1.0.0.0.app"),
            DEP_GUID,
            "UDep",
            "1.0.0.0",
            &format!(
                r#"{{"RuntimeVersion":"13.0","Codeunits":[{{"Id":50970,"Name":"U Dep","Methods":[]}}],"AppId":"{DEP_GUID}","Name":"UDep","Publisher":"probe","Version":"1.0.0.0"}}"#
            ),
            &[("src/UDep.Codeunit.al", DEP_SOURCE)],
            "",
        );
    }
    t
}

/// `commit-between` from the line marked `// A` to the line marked `// B` of `U Root::Go`.
fn between(body: &str) -> Value {
    between_in(body, "", false)
}

/// As [`between`], with `procs` more procedures in `U Root` (the markers may be there) and
/// the dependency `U Dep` when `dep`.
fn between_in(body: &str, procs: &str, dep: bool) -> Value {
    let root = format!(
        "codeunit 50963 \"U Root\"\n{{\n    procedure Go(var RR: RecordRef; F: Boolean)\n    var\n        W: Record \"U W\";\n        T: Record \"U T\";\n        S: Record \"U S\";\n        FR: FieldRef;\n        H: Codeunit \"U Help\";\n{dvar}    begin\n{body}    end;\n{procs}}}\n",
        dvar = if dep {
            "        D: Codeunit \"U Dep\";\n"
        } else {
            ""
        }
    );
    let line = |m: &str| {
        let n = root.lines().position(|l| l.ends_with(m)).expect(m) + 1;
        format!("src/r.al:{n}")
    };
    let (a, b) = (line("// A"), line("// B"));
    let t = workspace(&root, dep);
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .current_dir(t.path())
        .env("RUST_LOG", "off")
        .args([
            "prove",
            ".",
            "U Root::Go",
            "commit-between",
            "--after",
            &a,
            "--before",
            &b,
        ])
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stderr)));
    v["payload"]["result"].clone()
}

fn kinds(r: &Value) -> Vec<String> {
    r["blockedBy"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|b| b["kind"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// Proofs (each red, in `unknown_triggers_in_region`): the check not called, the
/// first row says `no`; the region-site match off, the site row says `no`; the cone match
/// off, the callee and trigger rows say `no`; the root's whole cone read as the region,
/// the `elsewhere` rows name the region. `check_complete`'s `operation_sites` loop off, the case-label
/// row says `no`; the `record_operations` loop's `unplaced` push off, the call-result
/// case-label row says `no` (an appended operation has no operation site); the same-place
/// filter on unplaced operations off, the call-result row before A names the region.
#[test]
fn a_write_on_an_unknown_table_blocks_wherever_it_stands() {
    let rows = [
        (
            "in a callee of a site between A and B",
            "        W.Insert(); // A\n        H.Write(RR);\n        W.Modify(); // B\n",
            "unknown",
        ),
        (
            "at a site between A and B",
            "        W.Insert(); // A\n        RR.Modify(true);\n        W.Modify(); // B\n",
            "unknown",
        ),
        (
            "in the trigger a known-table write between A and B fires",
            "        W.Insert(); // A\n        T.Modify(true);\n        W.Modify(); // B\n",
            "unknown",
        ),
        (
            "in the subscriber a known-table write between A and B fires",
            "        W.Insert(); // A\n        S.Insert(true);\n        W.Modify(); // B\n",
            "unknown",
        ),
        (
            "a FieldRef.Validate at a site between A and B",
            "        W.Insert(); // A\n        FR := RR.Field(1);\n        FR.Validate(1);\n        W.Modify(); // B\n",
            "unknown",
        ),
        (
            "in a case label between A and B",
            "        W.Insert(); // A\n        case true of\n            RR.Modify(true):\n                H.Nothing();\n        end;\n        W.Modify(); // B\n",
            "unknown",
        ),
        (
            "a call result's write in a case label between A and B",
            "        W.Insert(); // A\n        case true of\n            H.GetSym().Modify(true):\n                H.Nothing();\n        end;\n        W.Modify(); // B\n",
            "unknown",
        ),
        (
            "a call result's write before A only",
            "        H.GetSym().Modify(true);\n        W.Insert(); // A\n        H.Nothing();\n        W.Modify(); // B\n",
            "elsewhere",
        ),
        (
            "before A and after B only",
            "        H.Write(RR);\n        W.Insert(); // A\n        H.Nothing();\n        W.Modify(); // B\n        RR.Modify(true);\n",
            "elsewhere",
        ),
        (
            "in the other branch than B's",
            "        W.Insert(); // A\n        if F then\n            H.Write(RR)\n        else\n            W.Modify(); // B\n",
            "elsewhere",
        ),
    ];
    // Every row is checked before the test fails, so a proof shows each row that moved.
    let mut wrong = Vec::new();
    for (what, body, want) in rows {
        let r = between(body);
        // ENG-1198: elsewhere it blocks too, and says so.
        let elsewhere = r["blockedBy"]
            .to_string()
            .contains("not known in the root's cone");
        if r["answer"] != "unknown" || !blocked(&r) || elsewhere != (want == "elsewhere") {
            wrong.push(format!("{what}: want {want}, got {r:#}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

fn blocked(r: &Value) -> bool {
    kinds(r).iter().any(|k| k == "record-table-unresolved")
}

/// sol r1, finding 2: B is dead under literals (`MaybeB(false)`), so there is no region,
/// yet the write may fire code that runs B. With no region, the write anywhere in the root's
/// cone blocks, as an unresolved call does. Without the write the `no` stands. Proof: the
/// `no_region` check in `prove.rs` removed, the first case says `no`.
#[test]
fn with_no_region_a_write_in_the_cone_blocks() {
    let maybe_b = "\n    procedure MaybeB(F: Boolean)\n    var\n        W: Record \"U W\";\n    begin\n        if F then\n            W.Modify(); // B\n    end;\n";
    for (write, want) in [("        RR.Modify(true);\n", "unknown"), ("", "no")] {
        let body = format!("        W.Insert(); // A\n{write}        MaybeB(false);\n");
        let r = between_in(&body, maybe_b, false);
        assert_eq!(r["answer"], want, "{write:?}: {r:#}");
        assert_eq!(blocked(&r), want == "unknown", "{write:?}: {r:#}");
    }
}

/// sol r1, finding 1: the route runs through dependency code (`U Dep.Seg` raises A's event,
/// writes on a table not known, raises B's event). The model keeps no calls of it, so its
/// coverage decides. Proof: the route-routine clause in `unknown_triggers_in_region`
/// removed, this says `no`. Fable r2, N2: `SegCase` has the write in a `case` label; the
/// route's region between the two raises still names `SegCase` (a separate set of route
/// routines with an unplaced site, not read, left this green, so it was not added).
#[test]
fn a_write_in_dependency_code_on_the_route_blocks() {
    let subs = "\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"U Dep\", 'OnA', '', false, false)]\n    local procedure SubA()\n    var\n        W: Record \"U W\";\n    begin\n        W.Insert(); // A\n    end;\n\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"U Dep\", 'OnB', '', false, false)]\n    local procedure SubB()\n    var\n        W: Record \"U W\";\n    begin\n        W.Modify(); // B\n    end;\n";
    for seg in ["Seg", "SegCase"] {
        let r = between_in(&format!("        D.{seg}(RR);\n"), subs, true);
        assert_eq!(r["answer"], "unknown", "{seg}: {r:#}");
        assert!(blocked(&r), "{seg}: {r:#}");
    }
}
