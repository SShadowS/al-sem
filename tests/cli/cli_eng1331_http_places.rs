//! ENG-1331: `digest` and `explain` list every HTTP call that a routine reaches. A routine keeps one
//! call per method, which stands for all of them; the list went by where that call's URL comes from,
//! so a call with the same method and another URL was missing.
//!
//! DISCRIMINATION: (1) sites asked for with the kept call's URL again (`reconstruct_site_witnesses`):
//! the rows with two calls of one method lose one. (2) no method in `fact_equivalent`: `RuledOut`
//! lists an order, and `Mixed` has one path for two calls. (3) an HTTP row judged with all others of
//! its kind (`judge_row`): `NeverSecond` counts a call that never runs. (4) the URL left out of every
//! search: `Paths` shows the way to another call. (5) no question what runs beyond a crossing
//! (`literal_reach_entries`): `NeverAbroad` and `AbroadTwoWays` count one place too many. (6) no
//! lines for calls ruled out by an assumption (`literal_dead_lines`), (7) no limit to them:
//! `the_texts_name_the_event_a_ruled_out_call_rests_on` finds 0 and 7 of 6 lines.

use std::path::Path;

use serde_json::Value;

const DEP: &str = "13311331-0000-4000-8000-0000000000d1";

const SHOP: &str = r#"codeunit 50931 "Kite Shop"
{
    procedure NearMaybeFarSure(Kind: Integer; Link: Text) begin Ask(Link, Kind); Step(Link); end;
    procedure NearSureFarMaybe(Kind: Integer; Link: Text) begin Fetch(1, Link); StepAsk(Link, Kind); end;
    procedure TwoSure(Link: Text) begin First(Link); Step(Link); end;
    procedure TwoMaybe(Kind: Integer; Link: Text) begin Ask(Link, Kind); AskLater(Kind, Link); end;
    procedure TwoTexts(Kind: Integer) begin NearText(Kind); FarText(); end;
    procedure OwnAndFar(Link: Text) var Client: HttpClient; Answer: HttpResponseMessage; begin Client.Get(Link, Answer); Step(Link); end;
    procedure InOnePlace(Link: Text) begin Pair(Link, Link); end;
    procedure GetThenSend(Link: Text; Request: HttpRequestMessage) begin First(Link); StepSend(Request); end;
    procedure SendThenGet(Link: Text; Request: HttpRequestMessage) begin Give(Request); Step(Link); end;
    procedure TwoLevels(Link: Text) begin First(Link); FarText(); Step(Link); end;
    procedure Abroad(Kind: Integer; Link: Text) var Harbor: Codeunit "Kite Harbor"; begin Ask(Link, Kind); Harbor.Ship(1, Link); end;
    procedure TwoAbroad(Link: Text) var Harbor: Codeunit "Kite Harbor"; begin Harbor.Swap(1, Link); end;
    procedure MaybeAbroadSureHere(Link: Text; Really: Boolean) var Harbor: Codeunit "Kite Harbor"; begin Harbor.ShipIf(1, Link, Really); Later(Link); end;
    procedure NeverAbroad(Link: Text) var Harbor: Codeunit "Kite Harbor"; begin First(Link); Harbor.ShipIf(1, Link, false); end;
    procedure AbroadNotRead(Link: Text) var Harbor: Codeunit "Kite Harbor"; begin First(Link); Harbor.ShipIf(1, Link, Random(3) = 1); end;
    procedure AbroadTwoWays(Link: Text) var Harbor: Codeunit "Kite Harbor"; begin First(Link); Harbor.ShipIf(1, Link, false); Harbor.ShipIf(1, Link, true); end;
    procedure InTwoBuilds(Link: Text) begin Built(Link, Link); end;
    local procedure Built(Link: Text; Other: Text) var Client: HttpClient; Answer: HttpResponseMessage;
    begin
#if NEWKITES
        Client.Get(Link, Answer);
#else
        Client.Get(Other, Answer);
#endif
    end;

    procedure RuledOut(Link: Text) begin First(Link); Order(Link, false); end;
    procedure Open(Link: Text; Really: Boolean) begin First(Link); Order(Link, Really); end;
    procedure NeverSecond(Link: Text) begin First(Link); Maybe(1, Link, false); end;
    procedure OneOfTwoWays(Link: Text) begin First(Link); Maybe(1, Link, false); Maybe(1, Link, true); end;
    procedure OneCallTwoValues(Link: Text) begin First(Link); Relay(Link, false); Relay(Link, true); end;
    procedure NotRead(Link: Text) begin First(Link); Maybe(1, Link, Random(3) = 1); end;

    procedure NeverByNumber(Link: Text) begin First(Link); Numbered(Link, 1); end;
    procedure Unheard(Link: Text) var Client: HttpClient; Answer: HttpResponseMessage; Go: Boolean; begin First(Link); Go := false; OnUnheard(Go); if Go then Client.Get(Link, Answer); end;
    procedure Heard(Link: Text) var Client: HttpClient; Answer: HttpResponseMessage; Go: Boolean; begin First(Link); Go := false; OnHeard(Go); if Go then Client.Get(Link, Answer); end;
    procedure OftenUnheard(Link: Text) var Client: HttpClient; Answer: HttpResponseMessage; Go: Boolean; begin First(Link); Go := false; OnUnheard(Go); if Go then begin Client.Get(Link, Answer); Client.Get(Link, Answer); Client.Get(Link, Answer); Client.Get(Link, Answer); Client.Get(Link, Answer); Client.Get(Link, Answer); Client.Get(Link, Answer); end; end;
    procedure Watched(Link: Text) var Client: HttpClient; Answer: HttpResponseMessage; Go: Boolean; begin First(Link); Go := false; OnWatched(Go); if Go then Client.Get(Link, Answer); end;
    [IntegrationEvent(false, false)]
    local procedure OnWatched(var Go: Boolean) begin end;
    [IntegrationEvent(false, false)]
    local procedure OnUnheard(var Go: Boolean) begin end;
    [IntegrationEvent(false, false)]
    local procedure OnHeard(var Go: Boolean) begin end;

    procedure Paths(Kind: Integer) begin Hub(Kind); end;
    local procedure Hub(Kind: Integer) begin NearText(Kind); Middle(); end;
    local procedure Middle() begin FarText(); end;
    procedure Mixed(Link: Text) begin Fork(Link); end;
    local procedure Fork(Link: Text) begin Order(Link, true); Later(Link); end;
    local procedure Later(Link: Text) begin First(Link); end;

    local procedure Step(Link: Text) begin Fetch(1, Link); end;
    local procedure StepAsk(Link: Text; Kind: Integer) begin Ask(Link, Kind); end;
    local procedure StepSend(Request: HttpRequestMessage) begin Give(Request); end;
    local procedure Relay(Link: Text; Really: Boolean) begin Maybe(1, Link, Really); end;
    local procedure Ask(Link: Text; Kind: Integer) var Client: HttpClient; Answer: HttpResponseMessage; begin if Kind = 3 then Client.Get(Link, Answer); end;
    local procedure AskLater(Kind: Integer; Link: Text) var Client: HttpClient; Answer: HttpResponseMessage; begin if Kind = 4 then Client.Get(Link, Answer); end;
    local procedure Maybe(Kind: Integer; Link: Text; Really: Boolean) var Client: HttpClient; Answer: HttpResponseMessage; begin if Really then Client.Get(Link, Answer); end;
    local procedure First(Link: Text) var Client: HttpClient; Answer: HttpResponseMessage; begin Client.Get(Link, Answer); end;
    local procedure Fetch(Kind: Integer; Link: Text) var Client: HttpClient; Answer: HttpResponseMessage; begin Client.Get(Link, Answer); end;
    local procedure Pair(Link: Text; Other: Text) var Client: HttpClient; Answer: HttpResponseMessage; begin Client.Get(Link, Answer); Client.Get(Other, Answer); end;
    local procedure NearText(Kind: Integer) var Client: HttpClient; Answer: HttpResponseMessage; begin if Kind = 3 then Client.Get('https://example.com/near', Answer); end;
    local procedure FarText() var Client: HttpClient; Answer: HttpResponseMessage; begin Client.Get('https://example.com/far', Answer); end;
    local procedure Give(Request: HttpRequestMessage) var Client: HttpClient; Answer: HttpResponseMessage; begin Client.Send(Request, Answer); end;
    local procedure Order(Link: Text; Really: Boolean) var Client: HttpClient; Body: HttpContent; Answer: HttpResponseMessage; begin if Really then Client.Post(Link, Body, Answer); end;
    local procedure Numbered(Link: Text; Mode: Integer) var Client: HttpClient; Body: HttpContent; Answer: HttpResponseMessage; begin if Mode = 2 then Client.Post(Link, Body, Answer); end;
}

codeunit 50932 "Kite Listener"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Kite Shop", 'OnHeard', '', false, false)]
    local procedure LetItGo(var Go: Boolean) begin Go := true; end;
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Kite Shop", 'OnWatched', '', false, false)]
    local procedure Watch(Go: Boolean) begin end;
}
"#;

const HARBOR: &str = r#"codeunit 50400 "Kite Harbor"
{
    procedure Ship(Kind: Integer; Link: Text) var Client: HttpClient; Answer: HttpResponseMessage; begin Client.Get(Link, Answer); end;
    procedure ShipIf(Kind: Integer; Link: Text; Really: Boolean) var Client: HttpClient; Answer: HttpResponseMessage; begin if Really then Client.Get(Link, Answer); end;
    procedure Swap(Kind: Integer; Link: Text) var Client: HttpClient; Body: HttpContent; Answer: HttpResponseMessage; begin Client.Get(Link, Answer); Client.Post(Link, Body, Answer); end;
}
"#;

const HARBOR_SYMBOLS: &str = r#"{"RuntimeVersion":"13.0","Codeunits":[{"Id":50400,"Name":"Kite Harbor","Methods":[{"Name":"Ship","Parameters":[{"Name":"Kind","TypeDefinition":{"Name":"Integer"}},{"Name":"Link","TypeDefinition":{"Name":"Text"}}]},{"Name":"ShipIf","Parameters":[{"Name":"Kind","TypeDefinition":{"Name":"Integer"}},{"Name":"Link","TypeDefinition":{"Name":"Text"}},{"Name":"Really","TypeDefinition":{"Name":"Boolean"}}]},{"Name":"Swap","Parameters":[{"Name":"Kind","TypeDefinition":{"Name":"Integer"}},{"Name":"Link","TypeDefinition":{"Name":"Text"}}]}]}],"AppId":"13311331-0000-4000-8000-0000000000d1","Name":"KiteHarbor","Publisher":"probe","Version":"1.0.0.0"}"#;

/// Every HTTP row of a procedure of [`SHOP`]: the procedure that makes the call and its method, `?`
/// when it's only possible, `never` when a fixed value rules it out. `beyond`: in the other app.
const PLACES: [(&str, &[&str]); 26] = [
    ("NearMaybeFarSure", &["Ask Get?", "Fetch Get"]),
    ("NearSureFarMaybe", &["Ask Get?", "Fetch Get"]),
    ("TwoSure", &["Fetch Get", "First Get"]),
    ("TwoMaybe", &["Ask Get?", "AskLater Get?"]),
    ("TwoTexts", &["FarText Get", "NearText Get?"]),
    ("OwnAndFar", &["Fetch Get", "OwnAndFar Get"]),
    ("InOnePlace", &["Pair Get", "Pair Get"]),
    // `Send` has no URL, and its method isn't read from the request: a method of its own.
    ("GetThenSend", &["First Get", "Give Send"]),
    ("SendThenGet", &["Fetch Get", "Give Send"]),
    // Two calls of one method are kept, since one URL is known and the other isn't: each place once.
    ("TwoLevels", &["FarText Get", "Fetch Get", "First Get"]),
    ("Abroad", &["Ask Get?", "beyond"]),
    // One way into the other app is one place, whatever it sends there.
    ("TwoAbroad", &["beyond"]),
    // The nearer call is only possible, so the farther one is kept.
    ("MaybeAbroadSureHere", &["First Get", "beyond"]),
    // Of the ways into the other app, only one that passes `false` leads to no call.
    ("NeverAbroad", &["First Get", "beyond never"]),
    ("AbroadNotRead", &["First Get", "beyond"]),
    ("AbroadTwoWays", &["First Get", "beyond", "beyond never"]),
    ("InTwoBuilds", &["Built Get", "Built Get"]),
    // `Order` is never asked to order: its method has no kept call, and `Get` doesn't bring it back.
    ("RuledOut", &["First Get"]),
    ("Open", &["First Get", "Order Post?"]),
    // Only a call that a fixed value stops on every way is ruled out.
    ("NeverSecond", &["First Get", "Maybe Get? never"]),
    ("OneOfTwoWays", &["First Get", "Maybe Get?"]),
    ("OneCallTwoValues", &["First Get", "Maybe Get?"]),
    ("NotRead", &["First Get", "Maybe Get?"]),
    ("NeverByNumber", &["First Get", "Numbered Post? never"]),
    // No loaded app changes `Go`, and the row says that it assumes so.
    ("Unheard", &["First Get", "Unheard Get? assumed never"]),
    ("Heard", &["First Get", "Heard Get?"]),
];

fn workspace(ws: &Path) {
    let app = format!(
        r#"{{"id":"13311331-0000-4000-8000-000000000001","name":"Kites","publisher":"probe","version":"1.0.0.0","runtime":"13.0",
        "dependencies":[{{"id":"{DEP}","name":"KiteHarbor","publisher":"probe","version":"1.0.0.0"}}]}}"#
    );
    std::fs::write(ws.join("app.json"), app).unwrap();
    std::fs::write(ws.join("Shop.al"), SHOP).unwrap();
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_KiteHarbor_1.0.0.0.app"),
        DEP,
        "KiteHarbor",
        "1.0.0.0",
        HARBOR_SYMBOLS,
        &[("src/Harbor.al", HARBOR)],
        "",
    );
}

fn said(ws: &Path, args: &[&str]) -> String {
    let out = crate::clean_env::command(env!("CARGO_BIN_EXE_alsem"))
        .current_dir(ws)
        .args(args)
        .output()
        .expect("spawn alsem");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{args:?}: {err}");
    String::from_utf8(out.stdout).unwrap()
}

fn json(ws: &Path, args: &[&str]) -> Value {
    let args = [args, &["--format", "json", "--deterministic"]].concat();
    serde_json::from_str(&said(ws, &args)).unwrap()
}

/// One HTTP row, as [`PLACES`] writes it.
fn place(row: &Value, entry: &Value) -> String {
    let detail = &row["detail"];
    let assumed = if row.get("assumes").is_some() {
        " assumed"
    } else {
        ""
    };
    let never = match entry["status"].as_str().unwrap() {
        "live" => "",
        "literal-dead" => " never",
        other => panic!("{other}: {row}"),
    };
    if detail.get("boundary").is_some() {
        return format!("beyond{assumed}{never}");
    }
    let line = row["evidence"]["line"].as_u64().expect("a line");
    let up_to = SHOP.lines().take(usize::try_from(line).unwrap());
    let name = up_to.filter_map(|t| t.split("procedure ").nth(1)).last();
    let name = name.expect("a procedure's line").split('(').next().unwrap();
    let method = detail["method"].as_str().unwrap();
    let possible = detail["possible"] == "true";
    let mark = if possible { "?" } else { "" };
    format!("{name} {method}{mark}{assumed}{never}")
}

#[test]
fn every_http_call_has_its_place() {
    let t = tempfile::tempdir().unwrap();
    workspace(t.path());
    let mut wrong = Vec::new();
    for (name, places) in PLACES {
        let routine = format!("Kite Shop::{name}");
        let doc = json(
            t.path(),
            &["digest", ".", "--detail", "--routine", &routine],
        );
        let rows = &doc["payload"]["effects"];
        let mut listed: Vec<String> = (doc["payload"]["entries"][0]["effects"].as_array())
            .unwrap()
            .iter()
            .map(|e| (&rows[e["effect"].as_str().unwrap()], e))
            .filter(|(row, _)| row["type"] == "HTTP")
            .map(|(row, entry)| place(row, entry))
            .collect();
        listed.sort_unstable();
        if listed != places {
            wrong.push(format!("{name}: {listed:?}, not {places:?}"));
        }
        // The card counts the calls that may run, each once.
        let n = places.iter().filter(|p| !p.ends_with("never")).count();
        let count = format!("HTTP at {n} place{}: ", if n == 1 { "" } else { "s" });
        let card = said(t.path(), &["explain", ".", "--routine", &routine]);
        if !card.contains(&count) {
            let line = card.lines().find(|l| l.contains("HTTP at"));
            wrong.push(format!("{name}: {line:?}, not {count}"));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// The one path that `fingerprint` shows for a kept call leads to that call, not to a nearer one with
/// another URL (`Paths`) or another method (`Mixed`).
#[test]
fn a_kept_calls_path_leads_to_it() {
    let t = tempfile::tempdir().unwrap();
    workspace(t.path());
    let ends = |name: &str| -> Vec<String> {
        let doc = json(t.path(), &["fingerprint", ".", "--routine", name]);
        let list = |v: &Value, key: &str| v[key].as_array().cloned().unwrap_or_default();
        let mut ends: Vec<String> = list(&doc["payload"], "blocks")
            .iter()
            .flat_map(|b| list(b, "families"))
            .flat_map(|f| list(&f, "resources"))
            .flat_map(|r| list(&r, "facts"))
            .flat_map(|f| list(&f["witness"], "paths"))
            .map(|p| list(&p, "hops").last().expect("a hop")["toDisplay"].to_string())
            .collect();
        ends.sort_unstable();
        ends
    };
    let (paths, mixed) = (ends("Paths"), ends("Mixed"));
    assert_eq!(paths, [r#""FarText""#], "Mixed: {mixed:?}");
    assert_eq!(mixed, [r#""First""#, r#""Order""#]);
}

/// The default texts of `explain` and `digest` name the event and the call when a call is ruled out
/// only because no loaded app changes the value. A fixed value alone (`NeverSecond`) needs no line.
#[test]
fn the_texts_name_the_event_a_ruled_out_call_rests_on() {
    let t = tempfile::tempdir().unwrap();
    workspace(t.path());
    let line = 1 + SHOP
        .lines()
        .position(|l| l.contains("procedure Unheard("))
        .unwrap();
    for command in ["explain", "digest"] {
        let named = |name: &str| -> Vec<String> {
            let args = [command, ".", "--routine", name, "--format", "human"];
            let text = said(t.path(), &args);
            let it = text
                .lines()
                .map(str::trim)
                .filter(|l| l.starts_with("code doesn't run an HTTP call at "));
            it.map(str::to_string).collect()
        };
        let often = named("OftenUnheard");
        assert_eq!(often.len(), 6, "{command}: {often:?}");
        let more = "code doesn't run an HTTP call at … and 2 more (--detail lists them)";
        assert_eq!(often[5], more, "{command}");
        let unheard = named("Unheard");
        assert_eq!(unheard.len(), 1, "{command}: {unheard:?}");
        let ends = format!(
            ":{line} (assumes no further subscriber: Codeunit \"Kite Shop\"::OnUnheard has no loaded subscriber, so Go keeps its value)"
        );
        assert!(unheard[0].ends_with(&ends), "{command}: {unheard:?}");
        let watched = named("Watched");
        assert_eq!(watched.len(), 1, "{command}: {watched:?}");
        let ends = "(assumes no further subscriber: the loaded subscribers of Codeunit \"Kite Shop\"::OnWatched (Codeunit \"Kite Listener\"::Watch) do not change Go)";
        assert!(watched[0].ends_with(ends), "{command}: {watched:?}");
        assert_eq!(
            [named("Heard"), named("NeverSecond")],
            [[""; 0]; 2],
            "{command}"
        );
    }
}
