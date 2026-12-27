//! An undeclared `Rec`/`xRec` as a call argument is typed as the object's
//! implicit record, so an overload set picked on that argument resolves. A
//! call with one, overloaded on two record types, stayed an ambiguous pair and
//! blocked `prove`.

use std::process::Command;

const SOURCE: &str = r#"codeunit 50352 "RC Printer"
{
    procedure Show(C: Record "RC Coin") begin end;
    procedure Show(S: Record "RC Stamp") begin end;
}
table 50351 "RC Stamp" { fields { field(1; Year; Integer) { } } keys { key(PK; Year) { } } }
table 50350 "RC Coin"
{
    fields { field(1; Mint; Text[30]) { } }
    keys { key(PK; Mint) { } }
    var
        Printer: Codeunit "RC Printer";

    trigger OnRename()
    begin
        Printer.Show(xRec);
    end;

    trigger OnDelete()
    begin
        Printer.Show(Rec);
    end;
}
"#;

#[test]
fn an_implicit_rec_argument_picks_its_overload() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"35353535-0000-4000-8000-000000000035","name":"RC","publisher":"t","version":"1.0.0.0","runtime":"14.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/a.al"), SOURCE).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["graph", "ws"])
        .current_dir(t.path())
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let rows: Vec<serde_json::Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    // The `Record "RC Coin"` overload (declared at line 3).
    let coin_overload = rows
        .iter()
        .find(|r| r["t"] == "node" && r["v"]["memberName"] == "Show" && r["v"]["line"] == 3)
        .expect("precondition: the RC Coin overload is a node")["v"]["id"]
        .clone();
    for (arg, line) in [("xRec", 16), ("Rec", 21)] {
        let edges: Vec<&serde_json::Value> = rows
            .iter()
            .filter(|r| r["t"] == "edge" && r["v"]["line"] == line)
            .map(|r| &r["v"])
            .collect();
        assert_eq!(edges.len(), 1, "{arg}: one target, not the pair: {edges:?}");
        assert_eq!(edges[0]["callee"], coin_overload, "{arg}: {edges:?}");
        assert_eq!(edges[0]["confidence"], "Resolved", "{arg}: {edges:?}");
    }
}
