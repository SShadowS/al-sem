//! ENG-427: `callers-have-pending-writes` where the write before the call, or the call before it,
//! stands in a procedure that commits.

use super::*;

/// A procedure with the variables the tests use; `attrs` is what stands before it.
fn proc(attrs: &str, head: &str, body: &str) -> String {
    format!(
        "{attrs}\n    {head}\n    var\n        Rec: Record \"Pw Rec\";\n        Two: Record \"Pw \
         Two\" temporary;\n        Rows: DataTransfer;\n        Target: Codeunit \"Pw Target\";\n    \
         begin\n{body}\n    end;\n\n"
    )
}

const TWO: &str = "table 50121 \"Pw Two\"\n{\n    fields\n    {\n        field(1; K; Code[20]) { }\n    \
                   }\n}\n";
const COMMITS: &str = "Rec.Modify(); Commit();";
const EXITS: &str = "if C then exit; Rec.Modify(); Commit();";
const P: &str = "local procedure P(C: Boolean)";
const S: &str = "local procedure S(C: Boolean)";

/// `Pw Target::R`, called by `P`, whose statements are `stmts`. `P` may call `S`, whose attributes
/// are `attrs` and whose statements are `body`, and the fixed procedures beside them.
fn ask(attrs: &str, body: &str, stmts: &str) -> serde_json::Value {
    let c = [
        proc("", P, stmts),
        proc(attrs, S, body),
        proc("", "local procedure Save()", COMMITS),
        proc("", "local procedure SaveIf(C: Boolean)", EXITS),
        proc(
            "",
            "local procedure Write(): Boolean",
            "Rec.Modify(); exit(true);",
        ),
        proc(
            "    [InternalEvent(false)]",
            "local procedure OnSaved()",
            "",
        ),
        proc(
            "    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"C1\", 'OnSaved', '', false, false)]",
            "local procedure Saved()",
            "Rec.Modify();",
        ),
        proc(
            "    [EventSubscriber(ObjectType::Table, Database::\"Pw Two\", 'OnAfterInsertEvent', \
             '', false, false)]",
            "local procedure Inserted()",
            "Rec.Modify();",
        ),
        proc(
            "",
            "local procedure Plan()",
            "TaskScheduler.CreateTask(Codeunit::\"Pw Run\", 0);",
        ),
        proc("", "local procedure PlanAndGo()", "Plan(); Target.R();"),
    ];
    let run = "    trigger OnRun()\n    var\n        Rec: Record \"Pw Rec\";\n    begin\n        \
               Rec.Modify();\n        Commit();\n    end;\n";
    pending(&[
        ("Two.al", TWO),
        ("Run.al", &cu(50122, "Pw Run", run)),
        ("C.al", &cu(50110, "C1", &c.concat())),
    ])
}

/// What the procedure committed is no firm witness, nor what was written before a call that
/// commits on every path. It is `unknown`, never `no`.
#[test]
fn a_write_that_a_called_procedure_commits_is_only_a_candidate() {
    let mut wrong = Vec::new();
    for (body, stmts, want) in [
        (COMMITS, "S(C); Target.R();", "unknown"),
        (COMMITS, "Rec.Modify(); S(C); Target.R();", "unknown"),
        (
            COMMITS,
            "begin Rec.Modify(); S(C); Target.R(); end;",
            "unknown",
        ),
        (
            COMMITS,
            "if Rec.IsEmpty() then begin S(C); Target.R(); end;",
            "unknown",
        ),
        (COMMITS, "S(Write()); Target.R();", "unknown"),
        (
            "if Rec.FindSet() then repeat Rec.Modify(); until Rec.Next() = 0; Commit();",
            "S(C); Target.R();",
            "unknown",
        ),
        (
            "Rec.Modify(); OnSaved(); Commit();",
            "S(C); Target.R();",
            "unknown",
        ),
        // It writes nothing itself.
        ("Commit();", "Rec.Modify(); S(C); Target.R();", "unknown"),
        ("Commit();", "S(C); Target.R();", "no"),
        // The commit is one call deeper.
        ("Save();", "Rec.Modify(); S(C); Target.R();", "unknown"),
        ("Rec.Modify(); Save();", "S(C); Target.R();", "unknown"),
        ("SaveIf(C);", "S(C); Target.R();", "unknown"),
        // A checked run commits what it wrote, or rolls it back.
        (
            "if Codeunit.Run(Codeunit::\"Pw Run\") then;",
            "S(C); Target.R();",
            "unknown",
        ),
        (
            "if Codeunit.Run(Codeunit::\"Pw Run\") then; Rec.Modify();",
            "S(C); Target.R();",
            "yes",
        ),
        // It calls itself.
        (
            "if C then S(false); Rec.Modify(); Commit();",
            "Rec.Modify(); S(C); Target.R();",
            "unknown",
        ),
        // Where the call may not run, or may leave early, what it wrote is committed all the same;
        // what the caller wrote is not.
        (COMMITS, "if C then S(C); Target.R();", "unknown"),
        (COMMITS, "Rec.Modify(); if C then S(C); Target.R();", "yes"),
        (COMMITS, "repeat Target.R(); S(C); until C;", "unknown"),
        (EXITS, "S(C); Target.R();", "unknown"),
        (EXITS, "Rec.Modify(); S(C); Target.R();", "yes"),
        ("SaveIf(C);", "Rec.Modify(); S(C); Target.R();", "yes"),
        // A write after the commit, in the caller or in the procedure.
        (COMMITS, "S(C); Rec.Modify(); Target.R();", "yes"),
        (
            COMMITS,
            "repeat S(C); Rec.Modify(); until C; Target.R();",
            "yes",
        ),
        (
            "Rec.Modify(); Commit(); Rec.Modify();",
            "S(C); Target.R();",
            "yes",
        ),
        ("Save(); Rec.Modify();", "S(C); Target.R();", "yes"),
        (
            "Rec.Modify(); Commit(); if Write() then;",
            "S(C); Target.R();",
            "yes",
        ),
        (
            "Rec.Modify(); Commit(); OnSaved();",
            "S(C); Target.R();",
            "yes",
        ),
        (
            "Rec.Modify(); Commit(); Two.Insert();",
            "S(C); Target.R();",
            "yes",
        ),
        // So is a write that the model has no table for.
        (
            "Rec.Modify(); Commit(); TaskScheduler.CreateTask(Codeunit::\"Pw Run\", 0);",
            "S(C); Target.R();",
            "yes",
        ),
        (
            "Rec.Modify(); Commit(); Rows.CopyRows();",
            "S(C); Target.R();",
            "yes",
        ),
        // One in a call after the commit is not read, nor one in the caller or below it: no `no`.
        (
            "Rec.Modify(); Commit(); Plan();",
            "S(C); Target.R();",
            "unknown",
        ),
        (COMMITS, "S(C); Plan(); Target.R();", "unknown"),
        (COMMITS, "S(C); PlanAndGo();", "unknown"),
        // Nor is a caller that calls itself: the write after the call is pending in the next one.
        (
            COMMITS,
            "if C then S(C); Target.R(); Rec.Modify(); P(false);",
            "unknown",
        ),
        // The commit may not run.
        (
            "Rec.Modify(); if C then Commit();",
            "S(C); Target.R();",
            "yes",
        ),
        (
            "Rec.Modify(); if C then exit; Commit();",
            "S(C); Target.R();",
            "yes",
        ),
        (
            "Rec.Modify(); while C do Commit();",
            "S(C); Target.R();",
            "yes",
        ),
        (
            "Rec.Modify(); case C of true: Commit(); end;",
            "S(C); Target.R();",
            "yes",
        ),
        (
            "Rec.Modify(); if C then Save();",
            "S(C); Target.R();",
            "yes",
        ),
        (
            "Rec.Modify(); if C then exit; Commit(); S(true);",
            "S(C); Target.R();",
            "yes",
        ),
        // What follows runs because the call failed.
        (COMMITS, "asserterror S(C); Target.R();", "yes"),
        // In another build there is no commit, or a write after it.
        (
            "Rec.Modify();\n#if X\nCommit();\n#endif",
            "S(C); Target.R();",
            "yes",
        ),
        (
            "Rec.Modify(); Commit();\n#if X\nRec.Modify();\n#endif",
            "S(C); Target.R();",
            "yes",
        ),
        (
            COMMITS,
            "Rec.Modify();\n#if X\nS(C);\n#endif\nTarget.R();",
            "yes",
        ),
    ] {
        let v = ask("", body, stmts);
        if answer(&v) != want {
            wrong.push(format!("S: {body} P: {stmts} is {}", answer(&v)));
        }
    }
    assert!(wrong.is_empty(), "wrong:\n{}", wrong.join("\n"));
}

/// The reason names the procedure, and the plain text says what the write came before.
#[test]
fn the_answer_says_that_a_called_procedure_commits() {
    let v = ask("", COMMITS, "S(C); Target.R();");
    assert_eq!(blocked(&v), ["effects-incomplete"], "{v:#}");
    let why = v["payload"]["result"]["blockedBy"].to_string();
    assert!(
        why.contains("a procedure it calls before the site commits, S"),
        "{why}"
    );
}

/// A commit that does nothing, or that a caught error skips, ends nothing.
#[test]
fn a_called_procedure_whose_commit_may_do_nothing_ends_nothing() {
    let tries = "Rec.Modify(); Rec.TestField(\"No.\"); Commit();";
    let mut wrong = Vec::new();
    for (attrs, body, stmts) in [
        (
            "    [CommitBehavior(CommitBehavior::Ignore)]",
            COMMITS,
            "S(C); Target.R();",
        ),
        (
            "#if X\n    [CommitBehavior(CommitBehavior::Ignore)]\n#endif",
            COMMITS,
            "S(C); Target.R();",
        ),
        ("    [TryFunction]", tries, "if S(C) then; Target.R();"),
        (
            "#if X\n    [TryFunction]\n#endif",
            tries,
            "\n#if X\nif S(C) then;\n#else\nS(C);\n#endif\nTarget.R();",
        ),
    ] {
        let v = ask(attrs, body, stmts);
        if answer(&v) != "yes" {
            wrong.push(format!("{attrs} is {}", answer(&v)));
        }
    }
    assert!(wrong.is_empty(), "wrong:\n{}", wrong.join("\n"));
}

/// Another build calls another procedure, which does not commit: a write may be pending there.
#[test]
fn a_call_that_goes_elsewhere_in_another_build_is_never_a_no() {
    let writes = "Rec.Modify();";
    let one = |id, name: &str, body: &str| {
        let go = proc("", "procedure Go()", body);
        (format!("{name}.al"), cu(id, name, &go))
    };
    let (keeps, saves) = (one(50123, "Keeps", writes), one(50124, "Saves", COMMITS));
    let mut wrong = Vec::new();
    for c in [
        // Two bodies of one procedure.
        format!(
            "{}#if X\n{}#else\n{}#endif\n",
            proc("", P, "S(C); Target.R();"),
            proc("", S, COMMITS),
            proc("", S, writes)
        ),
        format!(
            "{}#if X\n{}#else\n{}#endif\n",
            proc("", P, "S(C); Target.R();"),
            proc("", S, writes),
            proc("", S, COMMITS)
        ),
        // An overload that fits better.
        format!(
            "{}{}#if X\n{}#endif\n",
            proc("", P, "S(1); Target.R();"),
            proc("", "local procedure S(N: Decimal)", COMMITS),
            proc("", "local procedure S(N: Integer)", writes)
        ),
        // A variable of another codeunit.
        "    local procedure P()\n    var\n        Target: Codeunit \"Pw Target\";\n#if X\n        \
         W: Codeunit Keeps;\n#else\n        W: Codeunit Saves;\n#endif\n    begin\n        \
         W.Go();\n        Target.R();\n    end;\n"
            .to_string(),
        // The same, of a global that a local hides.
        "    var\n        W: Codeunit Saves;\n\n    local procedure P()\n    var\n        Target: \
         Codeunit \"Pw Target\";\n#if X\n        W: Codeunit Keeps;\n#endif\n    begin\n        \
         W.Go();\n        Target.R();\n    end;\n"
            .to_string(),
        // The other way round: the build with the local one commits (the first version said `no`).
        "    var\n        W: Codeunit Keeps;\n\n    local procedure P()\n    var\n        Target: \
         Codeunit \"Pw Target\";\n#if X\n        W: Codeunit Saves;\n#endif\n    begin\n        \
         W.Go();\n        Target.R();\n    end;\n"
            .to_string(),
    ] {
        let v = pending(&[
            ("Two.al", TWO),
            (&keeps.0, &keeps.1),
            (&saves.0, &saves.1),
            ("C.al", &cu(50110, "C1", &c)),
        ]);
        if answer(&v) == "no" {
            wrong.push(format!("{c} is no"));
        }
    }
    assert!(wrong.is_empty(), "wrong:\n{}", wrong.join("\n"));
}

/// Under the caller's own `CommitBehavior` the callee's commit surely does nothing: its write stays
/// a firm witness. Under one that only may reach the caller it is a candidate.
#[test]
fn a_called_procedures_commit_under_an_ignoring_caller() {
    let ignore = "    [CommitBehavior(CommitBehavior::Ignore)]";
    let mut wrong = Vec::new();
    for (stmts, own) in [
        ("S(C); Target.R();", "yes"),
        ("Rec.Modify(); S(C); Target.R();", "yes"),
        ("if C then S(C); Target.R();", "yes"),
        ("Save(C); Target.R();", "yes"),
    ] {
        let rest = proc("", S, COMMITS) + &proc("", "local procedure Save(C: Boolean)", EXITS);
        let here = proc(ignore, P, stmts);
        let above = proc(ignore, "local procedure Above()", "P(true);") + &proc("", P, stmts);
        for (c, want) in [(here, own), (above, "unknown")] {
            let v = pending(&[
                ("Two.al", TWO),
                ("C.al", &cu(50110, "C1", &format!("{c}{rest}"))),
            ]);
            if answer(&v) != want {
                wrong.push(format!("{c} is {}", answer(&v)));
            }
        }
    }
    assert!(wrong.is_empty(), "wrong:\n{}", wrong.join("\n"));
}

/// The code of a report or an XMLport may leave a procedure by `CurrReport.Skip()`, before its
/// commit.
#[test]
fn a_reports_own_procedure_may_skip_its_commit() {
    let r = format!(
        "report 50125 \"Pw Skips\"\n{{\n    dataset\n    {{\n        dataitem(One; \"Pw Rec\")\n        \
         {{\n            trigger OnAfterGetRecord()\n            var\n                Target: \
         Codeunit \"Pw Target\";\n            begin\n                S(true);\n                \
         Target.R();\n            end;\n        }}\n    }}\n\n{}}}\n",
        proc(
            "",
            S,
            "Rec.Modify(); if C then CurrReport.Skip(); Commit();"
        )
    );
    let v = pending(&[("Two.al", TWO), ("Skips.al", &r)]);
    assert_eq!(answer(&v), "yes", "{v:#}");
}

/// A page saves its record after the commit: the engine has no table for that write either.
#[test]
fn a_page_save_after_the_commit_is_pending() {
    let mut wrong = Vec::new();
    for save in [
        "CurrPage.SaveRecord();",
        "CurrPage.Update();",
        "CurrPage.Update(true);",
    ] {
        let page = format!(
            "page 50126 \"Pw Card\"\n{{\n    SourceTable = \"Pw Rec\";\n    layout\n    {{\n        \
             area(Content)\n        {{\n            field(No; Rec.\"No.\")\n            {{\n                \
             trigger OnValidate()\n                var\n                    Target: Codeunit \"Pw \
             Target\";\n                begin\n                    S(true);\n                    \
             Target.R();\n                end;\n            }}\n        }}\n    }}\n\n    local \
             procedure S(C: Boolean)\n    var\n        Two: Record \"Pw Two\";\n    begin\n        \
             Two.Insert(); Commit(); {save}\n    end;\n}}\n"
        );
        let v = pending(&[("Two.al", TWO), ("Card.al", &page)]);
        if answer(&v) != "yes" {
            wrong.push(format!("{save} is {}", answer(&v)));
        }
    }
    assert!(wrong.is_empty(), "wrong:\n{}", wrong.join("\n"));
}
