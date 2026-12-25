//! ENG-1104: a routine that writes its own `var ... temporary` parameter writes no table when every
//! caller there can be hands it a temporary record. `prove`, `explain` and `digest` say so together,
//! and none says `no` where another app, the platform or a caller nobody sees may hand over a stored one.

use crate::cli_record_writer_matrix::answers;

const SOURCE: &str = r#"table 50820 "ST Row"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 50821 "ST Events"
{
    [IntegrationEvent(false, false)]
    procedure OnDo(var R: Record "ST Row" temporary)
    begin
    end;
}
interface "ST Sink"
{
    procedure Take(var R: Record "ST Row" temporary);
}
// Another app may call `Take` through the interface; alc lets it be `internal` before runtime 19.
codeunit 50823 "ST Impl" implements "ST Sink"
{
    internal procedure Take(var R: Record "ST Row" temporary)
    begin
        R.Insert();
    end;

    internal procedure Other(var R: Record "ST Row" temporary)
    begin
        R.Insert();
    end;
}
codeunit 50822 "ST Use"
{
    Subtype = Test;

    procedure Start()
    var
        T: Record "ST Row" temporary;
        U: Record "ST Row" temporary;
        Stored: Record "ST Row";
        Events: Codeunit "ST Events";
        Impl: Codeunit "ST Impl";
        Missing: Codeunit "ST Missing";
    begin
        Own(T);
        Shared(T);
        First(T);
        Public(T);
        Hands(T);
        Mixed(T);
        Mixed(Stored);
        Two(T, U);
        Plain(T);
        Unseen(T);
        Missing.Unseen(Stored);
        Subscriber(T);
        Events.OnDo(T);
        Handler(T);
        Impl.Take(T);
        Impl.Other(T);
    end;

    local procedure Own(var R: Record "ST Row" temporary)
    begin
        R.Insert();
    end;

    internal procedure Shared(var R: Record "ST Row" temporary)
    begin
        R.Insert();
    end;

    local procedure First(var R: Record "ST Row" temporary)
    begin
        Second(R);
    end;

    local procedure Second(var R: Record "ST Row" temporary)
    begin
        R.Insert();
    end;

    procedure Public(var R: Record "ST Row" temporary)
    begin
        R.Insert();
    end;

    procedure Hands(var R: Record "ST Row" temporary)
    begin
        BelowHands(R);
    end;

    local procedure BelowHands(var R: Record "ST Row" temporary)
    begin
        R.Insert();
    end;

    // By value: a temporary copy, whoever calls it and with what (measured on BC 28.4).
    procedure Copies(R: Record "ST Row" temporary)
    begin
        BelowCopies(R);
    end;

    local procedure BelowCopies(var R: Record "ST Row" temporary)
    begin
        R.Insert();
    end;

    procedure Uncalled(var R: Record "ST Row" temporary)
    begin
        BelowUncalled(R);
    end;

    local procedure BelowUncalled(var R: Record "ST Row" temporary)
    begin
        R.Insert();
    end;

    local procedure Mixed(var R: Record "ST Row" temporary)
    begin
        R.Insert();
    end;

    local procedure Two(var A: Record "ST Row" temporary; var B: Record "ST Row")
    begin
        Leaf(A);
        Leaf(B);
    end;

    // One write, with either record of `Two`.
    local procedure Leaf(var R: Record "ST Row")
    begin
        R.Insert();
    end;

    local procedure Plain(var R: Record "ST Row")
    begin
        R.Insert();
    end;

    internal procedure Unseen(var R: Record "ST Row" temporary)
    begin
        R.Insert();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"ST Events", 'OnDo', '', false, false)]
    local procedure Subscriber(var R: Record "ST Row" temporary)
    begin
        R.Insert();
    end;

    // No handler takes a record today; the platform would be its caller.
    [SendNotificationHandler]
    local procedure Handler(var R: Record "ST Row" temporary)
    begin
        R.Insert();
    end;
}
"#;

#[test]
fn a_parameter_every_caller_hands_a_temporary_record_writes_no_table() {
    let dir = tempfile::tempdir().unwrap();
    let friend = r#","internalsVisibleTo":[{"id":"11040000-0000-0000-0000-000000000002","name":"F","publisher":"Test"}]"#;
    for (name, friends) in [("alone", ""), ("friend", friend)] {
        let ws = dir.path().join(name);
        std::fs::create_dir_all(ws.join("src")).unwrap();
        let app = format!(
            r#"{{"id":"11040000-0000-0000-0000-000000000001","name":"ST","publisher":"Test","version":"1.0.0.0"{friends}}}"#
        );
        std::fs::write(ws.join("app.json"), app).unwrap();
        std::fs::write(ws.join("src/a.al"), SOURCE).unwrap();
    }
    let rows = [
        ("alone", "Own", "no"),
        ("alone", "Shared", "no"),
        ("alone", "First", "no"),
        ("alone", "Second", "no"),
        ("alone", "Public", "unknown"),
        ("alone", "Hands", "unknown"),
        ("alone", "BelowHands", "unknown"),
        ("alone", "BelowUncalled", "unknown"),
        ("alone", "BelowCopies", "no"),
        ("alone", "Mixed", "yes"),
        ("alone", "Two", "unknown"),
        ("alone", "Plain", "unknown"),
        ("alone", "Unseen", "unknown"),
        ("alone", "Subscriber", "unknown"),
        ("alone", "Handler", "unknown"),
        ("alone", "Take", "unknown"),
        ("alone", "Other", "no"),
        ("friend", "Own", "no"),
        ("friend", "Shared", "unknown"),
    ];
    let mut jobs = Vec::new();
    for (ws, routine, _) in rows {
        let ws = dir.path().join(ws).to_str().unwrap().to_string();
        let object = match routine {
            "Take" | "Other" => "ST Impl",
            _ => "ST Use",
        };
        let routine = format!("{object}::{routine}");
        let mut ask = |args: &[&str]| {
            let args = args.iter().chain(&["--format", "json"]);
            jobs.push(args.map(|a| (*a).to_string()).collect::<Vec<_>>());
        };
        ask(&["prove", &ws, &routine, "writes-table:ST Row"]);
        ask(&[
            "prove",
            &ws,
            &routine,
            "writes-table:ST Row",
            "--op",
            "Insert",
        ]);
        ask(&[
            "prove",
            &ws,
            &routine,
            "writes-table:ST Row",
            "--single-app",
        ]);
        for command in ["explain", "digest"] {
            ask(&[
                command,
                &ws,
                "--routine",
                &routine,
                "--writes-table",
                "ST Row",
            ]);
        }
    }
    let docs = answers(&jobs, &dir.path().join("answers"));
    let mut wrong = Vec::new();
    for ((ws, routine, want), docs) in rows.iter().zip(docs.chunks(5)) {
        let got = [
            ("prove", &docs[0]["payload"]["result"]),
            ("prove --op", &docs[1]["payload"]["result"]),
            ("prove --single-app", &docs[2]["payload"]["result"]),
            ("explain", &docs[3]["cards"][0]["tableAnswers"][0]),
            (
                "digest",
                &docs[4]["payload"]["entries"][0]["tableAnswers"][0],
            ),
        ];
        for (command, v) in got {
            // A question about one kind of write asks no caller which record it hands over.
            let want = match (command, *want) {
                ("prove --op", "yes") => "unknown",
                _ => want,
            };
            if v["answer"] != want {
                wrong.push(format!(
                    "{ws} {routine} {command}: {}, not {want}",
                    v["answer"]
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
