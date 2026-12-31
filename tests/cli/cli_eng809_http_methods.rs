//! ENG-809: a routine that reaches two HTTP methods has a row for each, so a policy that forbids one
//! finds it behind a nearer call with another.
//!
//! DISCRIMINATION: with the method out of `inherited_fact_key`, `no-post` misses `TwoCallees`,
//! `Shared`, `Middle`, `Ping` and `Booking`, and `no-get` misses `FarGet` and `Pong`.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

const DESK: &str = r#"codeunit 50871 "Parcel Desk"
{
    procedure TwoCallees() begin Fetch(); Hand(); end;
    procedure Shared() begin Middle(2); end;
    local procedure Middle(Kind: Integer) begin Convey(Kind); end;
    procedure Convey(Kind: Integer) var Client: HttpClient; Body: HttpContent; Answer: HttpResponseMessage; begin case Kind of 1: Client.Get('https://example.com/parcel', Answer); 2: Client.Post('https://example.com/parcel', Body, Answer); end; end;
    procedure FarGet() begin Hand(); Around(); end;
    local procedure Around() begin Fetch(); end;
    procedure Ping(N: Integer) begin if N > 0 then Pong(N - 1); Fetch(); end;
    procedure Pong(N: Integer) begin if N > 0 then Ping(N - 1); Hand(); end;
    procedure OnlyGet() begin Fetch(); Around(); end;
    procedure OnlyPost() begin Hand(); end;
    local procedure Fetch() var Client: HttpClient; Answer: HttpResponseMessage; begin Client.Get('https://example.com/parcel', Answer); end;
    local procedure Hand() var Client: HttpClient; Body: HttpContent; Answer: HttpResponseMessage; begin Client.Post('https://example.com/hand', Body, Answer); end;
    procedure Booking() begin Fetch(); Hand(); Commit(); end;
    procedure Reading() begin Fetch(); Commit(); end;
    procedure LateBooking(Kind: Integer) begin Convey(Kind); Commit(); end;
}
"#;

/// The JSON answer of `alsem <args>` in a workspace of [`DESK`] and `policy`.
fn alsem(policy: &str, args: &[&str]) -> Value {
    let json = [args, &["--format", "json", "--deterministic"]].concat();
    serde_json::from_str(&said(DESK, policy, &json)).unwrap()
}

/// What `alsem <args>` prints in a workspace of `source` and `policy`.
fn said(source: &str, policy: &str, args: &[&str]) -> String {
    let out = run(source, policy, args);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    String::from_utf8(out.stdout).unwrap()
}

fn run(source: &str, policy: &str, args: &[&str]) -> std::process::Output {
    let t = tempfile::tempdir().unwrap();
    let app = r#"{"id":"50870000-0000-0000-0000-000000000809","name":"Parcels","publisher":"T","version":"1.0.0.0"}"#;
    for (name, text) in [
        ("app.json", app),
        ("Desk.al", source),
        ("policy.yaml", policy),
    ] {
        std::fs::write(t.path().join(name), text).unwrap();
    }
    crate::clean_env::command(env!("CARGO_BIN_EXE_alsem"))
        .current_dir(t.path())
        .args(args)
        .output()
        .expect("spawn alsem")
}

/// A policy with a rule `no-<method>` for each of `methods`.
fn forbids(methods: &[&str]) -> String {
    let rule = |m: &&str| {
        format!(
            "  - {{ id: no-{}, title: t, severity: high, facts: any, when: {{ \
             capability.resourceKind: http, capability.resource.http.method: {m} }} }}\n",
            m.to_lowercase()
        )
    };
    let rules: String = methods.iter().map(rule).collect();
    format!("version: 1\nrules:\n{rules}")
}

const CHECK: [&str; 5] = ["policy", "check", ".", "--policy", "policy.yaml"];

/// The procedure of `source` that a finding stands on (each head is on one line).
fn routine<'s>(source: &'s str, f: &Value) -> &'s str {
    let line = f["primaryLocation"]["range"]["startLine"].as_u64().unwrap();
    let text = source.lines().nth(usize::try_from(line).unwrap() - 1);
    let name = text.and_then(|t| t.split("procedure ").nth(1));
    name.expect("a procedure's line").split('(').next().unwrap()
}

/// The digest lists both calls: a row's own site search finds only calls with the row's method.
/// (`--detail`, since the short answer folds a second HTTP row to its line.)
/// Discrimination: as the module's, the farther call is gone.
#[test]
fn a_digest_lists_both_methods() {
    // `Middle` (one URL for both methods) is the control: no call twice.
    for name in ["TwoCallees", "FarGet", "Middle", "Ping"] {
        let routine = format!("Parcel Desk::{name}");
        let doc = alsem("", &["digest", ".", "--detail", "--routine", &routine]);
        let effects = doc["payload"]["effects"].as_object().unwrap();
        let mut methods: Vec<&str> = (effects.values())
            .filter(|e| e["type"] == "HTTP")
            .map(|e| e["detail"]["method"].as_str().unwrap())
            .collect();
        methods.sort_unstable();
        assert_eq!(methods, ["Get", "Post"], "{name}");
        // `Convey` chooses by its parameter, and only `Middle` gets there.
        let possible = (effects.values())
            .filter(|e| e["detail"]["possible"] == "true")
            .count();
        assert_eq!(possible, if name == "Middle" { 2 } else { 0 }, "{name}");
    }
}

/// Each format of the digest carries the mark: a row without it says that the method is certain.
/// Discrimination: with `possible` out of `effect_detail_of`, `Middle` fails in every format.
#[test]
fn every_digest_format_says_possible() {
    /// Each HTTP method in `doc`, and whether its row has the mark.
    fn methods(doc: &Value, out: &mut BTreeSet<(String, bool)>) {
        if let Some(m) = doc["method"].as_str() {
            out.insert((m.to_string(), doc["possible"] == "true"));
        }
        match doc {
            Value::Object(o) => o.values().for_each(|v| methods(v, out)),
            Value::Array(a) => a.iter().for_each(|v| methods(v, out)),
            _ => {}
        }
    }
    for schema in ["5", "4", "3", "2"] {
        // `Middle` hands its own parameter on to `Convey`, which chooses by it.
        for (name, marked) in [("Middle", true), ("TwoCallees", false)] {
            let routine = format!("Parcel Desk::{name}");
            let mut args = vec!["digest", ".", "--schema", schema, "--routine", &routine];
            // `--schema 2` folds nothing and refuses the flag.
            if schema != "2" {
                args.push("--detail");
            }
            let mut found = BTreeSet::new();
            methods(&alsem("", &args)["payload"], &mut found);
            let want = ["Get", "Post"].map(|m| (m.to_string(), marked));
            assert_eq!(found, BTreeSet::from(want), "--schema {schema}: {name}");
        }
    }
}

/// `Booking` posts before it commits, behind a `Get`, which alone is no finding (`Reading`).
/// `LateBooking` only may post.
/// Discrimination: as the module's, nothing is found.
#[test]
fn a_post_before_a_commit_is_found_behind_a_get() {
    let doc = alsem("", &["analyze", ".", "--detector", "d47-io-unsafe-txn"]);
    let found = doc["payload"]["findings"].as_array().unwrap();
    assert_eq!(found.len(), 2, "{found:#?}");
    for start in [
        "Booking performs HTTP Post",
        "LateBooking performs a possible HTTP Post",
    ] {
        let mut causes = found.iter().map(|f| f["rootCause"].as_str().unwrap());
        assert!(causes.any(|c| c.starts_with(start)), "{start}: {found:#?}");
    }
}

/// The fingerprint file has an inherited entry per method. `diff` against a file with only one of
/// the two (an older alsem kept one) reports nothing; against one with neither it does.
/// Discrimination: with the method in `cap_fact_key` too, the first `diff` reports the `Post`.
#[test]
fn an_older_fingerprint_file_still_compares() {
    let new = alsem("", &["fingerprint", "."]);
    let inherited = |f: &Value| f["resourceKind"] == "http" && f["provenance"] == "inherited";
    let mut methods: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for f in new["payload"]["capabilityFacts"].as_array().unwrap() {
        if inherited(f) {
            let text = |v: &Value| v.as_str().unwrap().to_string();
            let mine = methods.entry(text(&f["subject"])).or_default();
            assert!(mine.insert(text(&f["extra"]["method"])), "twice: {f:#}");
        }
    }
    // TwoCallees, Middle, FarGet, Ping, Pong, Booking and LateBooking.
    assert_eq!(methods.values().filter(|m| m.len() == 2).count(), 7);
    // Both rows of Convey, Middle and LateBooking; Shared passes a fixed value (ENG-1303).
    let marked = new.to_string().matches("\"possible\":true").count();
    assert_eq!(marked, 6);

    // What `diff` finds from a file in which those seven lack the methods `gone`, and no row says
    // that it is only possible.
    let findings = |gone: &[&str]| {
        let mut old = new.clone();
        let facts = old["payload"]["capabilityFacts"].as_array_mut().unwrap();
        for extra in facts.iter_mut().filter_map(|f| f["extra"].as_object_mut()) {
            extra.remove("possible");
        }
        facts.retain(|f| {
            let both = |s: &str| methods.get(s).is_some_and(|m| m.len() == 2);
            !(inherited(f)
                && f["subject"].as_str().is_some_and(both)
                && f["extra"]["method"]
                    .as_str()
                    .is_some_and(|m| gone.contains(&m)))
        });
        assert_ne!(old, new);
        let t = tempfile::tempdir().unwrap();
        let file = |name: &str, doc: &Value| {
            let path = t.path().join(name);
            std::fs::write(&path, doc.to_string()).unwrap();
            path.to_str().unwrap().to_string()
        };
        let (a, b) = (file("old.json", &old), file("new.json", &new));
        alsem("", &["diff", &a, &b])["payload"]["findings"].clone()
    };
    assert_eq!(findings(&["Post"]), Value::Array(vec![]));
    let all = findings(&["Get", "Post"]).to_string();
    assert!(all.contains("capability-gained-http"), "{all}");
}

/// Each rule reports exactly these routines, each once, and all of them as broken (not "could not
/// be judged"). `OnlyGet` and `OnlyPost` are the controls.
#[test]
fn a_rule_on_one_method_finds_it_behind_another() {
    let doc = alsem(&forbids(&["Post", "Get"]), &CHECK);
    let found = doc["findings"].as_array().unwrap();
    for (rule, want) in [
        (
            "policy-no-post",
            "TwoCallees Shared Middle Convey FarGet Ping Pong OnlyPost Hand Booking LateBooking",
        ),
        (
            "policy-no-get",
            // Not `Shared`, which asks for the other (ENG-1303).
            "TwoCallees Middle Convey FarGet Around Ping Pong OnlyGet Fetch Booking Reading LateBooking",
        ),
    ] {
        let mine: Vec<&Value> = found.iter().filter(|f| f["detector"] == rule).collect();
        for f in &mine {
            let key = f["rootCauseKey"].as_str().unwrap();
            assert!(key.contains("/match/"), "{rule}: judged: {f:#}");
        }
        let got: BTreeSet<&str> = mine.iter().map(|f| routine(DESK, f)).collect();
        assert_eq!(got.len(), mine.len(), "{rule}: each routine once");
        let want: BTreeSet<&str> = want.split_whitespace().collect();
        assert_eq!(got, want, "{rule}");
    }
}

/// Name, parameters, own variables, body (`GET` and `PUT` stand for the calls), and the methods the
/// policy reports: `Put?` where the call is only possible.
type Row = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

const CHOICES: &[Row] = &[
    // An arm of a `case`, whatever it asks, and an alternative of a `? :`.
    (
        "ByCase",
        "Kind: Integer",
        "",
        "case Kind of 1: GET; 2: PUT; end;",
        "Get? Put?",
    ),
    (
        "ByOwnCase",
        "",
        "N: Integer;",
        "N := 1; case N of 1: GET; end;",
        "Get?",
    ),
    (
        "ByCaseElse",
        "Kind: Integer",
        "",
        "case Kind of 1: ; else PUT; end;",
        "Put?",
    ),
    (
        "ByTernary",
        "Wide: Boolean",
        "Ok: Boolean;",
        "Ok := Wide ? GET : PUT;",
        "Get? Put?",
    ),
    // Two methods: any condition counts, also a test for an empty text.
    (
        "SplitByEmpty",
        "Slip: Text",
        "",
        "if Slip = '' then begin GET; exit; end; PUT;",
        "Get? Put?",
    ),
    (
        "SplitByGlobal",
        "",
        "",
        "if Heavy then PUT; if not Heavy then GET;",
        "Get? Put?",
    ),
    (
        "OneOfTwo",
        "",
        "Found: Boolean;",
        "Found := Crate.FindFirst(); if Found then GET; PUT;",
        "Get? Put",
    ),
    (
        "TwoInWhile",
        "",
        "",
        "while Crate.Next() <> 0 do GET; PUT;",
        "Get? Put",
    ),
    ("BothAlways", "", "", "GET; PUT;", "Get Put"),
    // One method under a condition, or after one that leaves.
    (
        "IfKind",
        "Kind: Integer",
        "",
        "if Kind = 2 then PUT;",
        "Put?",
    ),
    (
        "IfNotKind",
        "Kind: Integer",
        "",
        "if Kind = 1 then begin end else PUT;",
        "Put?",
    ),
    (
        "LeaveOnKind",
        "Kind: Integer",
        "",
        "if Kind = 1 then exit; PUT;",
        "Put?",
    ),
    (
        "ErrorOnKind",
        "Kind: Integer",
        "",
        "if Kind = 1 then Error('no'); PUT;",
        "Put?",
    ),
    (
        "BreakOnKind",
        "Kind: Integer",
        "",
        "repeat if Kind = 1 then break; PUT; until true;",
        "Put?",
    ),
    (
        "AfterTheLoop",
        "Kind: Integer",
        "",
        "repeat if Kind = 1 then break; until true; PUT;",
        "Put",
    ),
    // `Size` is set by `SetSize`.
    ("IfGlobal", "", "", "if Size = 2 then PUT;", "Put?"),
    (
        "IfCopied",
        "Kind: Integer",
        "N: Integer;",
        "N := Kind; if N = 2 then PUT;",
        "Put?",
    ),
    (
        "IfSetUnder",
        "Kind: Integer",
        "Go: Boolean;",
        "if Kind = 2 then Go := true; if Go then PUT;",
        "Put?",
    ),
    (
        "IfReadFrom",
        "Slip: Text",
        "N: Integer;",
        "if Evaluate(N, Slip) then; if N = 2 then PUT;",
        "Put?",
    ),
    // One method: a test for an empty text chooses none, and nothing beside it goes unseen.
    (
        "IfFilled",
        "Slip: Text",
        "",
        "if Slip <> '' then PUT;",
        "Put",
    ),
    (
        "IfFilledAndKind",
        "Slip: Text; Kind: Integer",
        "",
        "if (Slip <> '') and (Kind = 1) then PUT;",
        "Put?",
    ),
    (
        "IfFieldFilled",
        "Slip: Record \"Crate Row\"",
        "",
        "if Slip.\"Row Note\" <> '' then PUT;",
        "Put",
    ),
    // The condition is kept cut, before `Kind`: harmless parts alone must not make the rest harmless.
    (
        "IfLong",
        "Kind: Integer",
        "",
        "if (Crate.\"Row Note\" <> '') and (Crate.\"Row Note\" <> '') and (Crate.\"Row Note\" <> '') and (Kind = 1) then PUT;",
        "Put?",
    ),
    (
        "IfText",
        "Slip: Text",
        "",
        "if Slip = 'blue' then PUT;",
        "Put?",
    ),
    (
        "LeaveOnEmpty",
        "Slip: Text",
        "",
        "if Slip = '' then exit; PUT;",
        "Put",
    ),
    (
        "IfOwn",
        "",
        "N: Integer;",
        "N := 2; if N = 2 then PUT;",
        "Put?",
    ),
    (
        "IfFound",
        "",
        "Found: Boolean;",
        "Found := Crate.FindFirst(); if Found then PUT;",
        "Put?",
    ),
    ("Asked", "", "", "if PUT then exit;", "Put"),
    // What an HTTP answer or a request says: a call that surely filled the answer counts by itself.
    (
        "LeaveOnAnswer",
        "",
        "",
        "if not (Answer.IsSuccessStatusCode() and (Answer.HttpStatusCode() <> 204)) then exit; PUT;",
        "Put?",
    ),
    (
        "OnAnswerOfKind",
        "Kind: Integer",
        "",
        "if Kind = 1 then PUT; if Answer.HttpStatusCode() = 200 then PUT;",
        "Put?",
    ),
    (
        "AgainOnAnswer",
        "",
        "",
        "PUT; if Answer.HttpStatusCode() = 401 then PUT;",
        "Put",
    ),
    (
        "IfRequest",
        "Request: HttpRequestMessage",
        "",
        "if Request.Method() = 'Put' then PUT;",
        "Put?",
    ),
    (
        "IfAnswerOfKind",
        "Kind: Integer",
        "",
        "if Answer.HttpStatusCode() = Kind then PUT;",
        "Put?",
    ),
    // A record's `Get` by fixed values, and nothing else of a record.
    ("IfGot", "", "", "if Crate.Get(1) then PUT;", "Put"),
    (
        "IfGotByKind",
        "Kind: Integer",
        "",
        "if Crate.Get(Kind) then PUT;",
        "Put?",
    ),
    (
        "IfInTheTable",
        "Kind: Integer",
        "",
        "Crate.SetRange(\"Row No.\", Kind); if Crate.FindFirst() then PUT;",
        "Put?",
    ),
    (
        "IfField",
        "",
        "",
        "if Crate.\"Row Note\" = 'blue' then PUT;",
        "Put?",
    ),
    // Other conditions that aren't known to choose nothing.
    (
        "IfRead",
        "Slips: Dictionary of [Text, Text]",
        "Verb: Text;",
        "Slips.Get('verb', Verb); if Verb = 'Put' then PUT;",
        "Put?",
    ),
    ("IfAsked", "", "", "if Wanted() = 2 then PUT;", "Put?"),
    (
        "LeaveOnHandled",
        "",
        "Handled: Boolean;",
        "OnCrateLeaves(Handled); if Handled then exit; PUT;",
        "Put?",
    ),
    (
        "IfListed",
        "Verbs: List of [Text]",
        "Verb: Text;",
        "foreach Verb in Verbs do if Verb = 'Put' then PUT;",
        "Put?",
    ),
    // A `while` may run its body no time; a `for` counts as run.
    (
        "WhileKind",
        "Kind: Integer",
        "",
        "while Kind > 0 do begin PUT; Kind -= 1; end;",
        "Put?",
    ),
    (
        "LeaveInWhile",
        "Kind: Integer",
        "",
        "while Kind > 0 do exit; PUT;",
        "Put?",
    ),
    (
        "ThreeTimes",
        "",
        "I: Integer;",
        "for I := 1 to 3 do PUT;",
        "Put",
    ),
    // Calls that no statement of the tree shows, or only one alternative makes.
    (
        "InPattern",
        "Kind: Integer",
        "",
        "case true of Kind = 1: ; PUT: ; end;",
        "Put?",
    ),
    (
        "InAlternative",
        "Wide: Boolean",
        "Ok: Boolean;",
        "Ok := Wide ? Same(PUT) : false;",
        "Put?",
    ),
    // The same method on every way.
    (
        "SameInBoth",
        "Kind: Integer",
        "",
        "if Kind = 1 then PUT else PUT;",
        "Put",
    ),
    (
        "SameInEveryArm",
        "Kind: Integer",
        "",
        "case Kind of 1: PUT; 2: begin if Heavy then PUT else PUT; end; else PUT; end;",
        "Put",
    ),
    (
        "SameWithoutElse",
        "Kind: Integer",
        "",
        "case Kind of 1: PUT; 2: PUT; end;",
        "Put?",
    ),
    (
        "SameAfterLeaving",
        "Kind: Integer",
        "",
        "if Kind = 1 then begin if Heavy then exit; PUT; end else PUT;",
        "Put?",
    ),
    (
        "SameButOneFails",
        "Kind: Integer",
        "",
        "if Kind = 1 then PUT else Error('no');",
        "Put?",
    ),
    // An `asserterror` isn't followed, so it counts as a way out.
    (
        "ErrorCaught",
        "",
        "",
        "asserterror Error('no'); PUT;",
        "Put?",
    ),
    (
        "LeaveCaught",
        "Kind: Integer",
        "",
        "asserterror begin if Kind = 1 then exit; Error('no'); end; PUT;",
        "Put?",
    ),
    // A `break` doesn't get to the `until`, a `continue` does.
    (
        "UntilAfterBreak",
        "Kind: Integer",
        "",
        "repeat if Kind = 1 then break; until PUT;",
        "Put?",
    ),
    (
        "UntilAfterContinue",
        "Kind: Integer",
        "",
        "repeat if Kind = 1 then continue; until PUT;",
        "Put",
    ),
    (
        "ContinueOnKind",
        "Kind: Integer",
        "",
        "repeat if Kind = 1 then continue; PUT; until true;",
        "Put?",
    ),
    // One of the two is sent: the `Get` when the list is empty.
    (
        "LoopThatLeaves",
        "Urls: List of [Text]",
        "Url: Text;",
        "foreach Url in Urls do begin PUT; exit; end; GET;",
        "Get? Put?",
    ),
    // The body counts as run, but not beyond a `break`.
    (
        "BreakInForeach",
        "Urls: List of [Text]; Kind: Integer",
        "Url: Text;",
        "foreach Url in Urls do begin if Kind = 1 then break; PUT; end;",
        "Put?",
    ),
    // A call under a condition comes back, unless an error stops it, when it hands on only fixed values.
    (
        "CallOnKind",
        "Kind: Integer",
        "",
        "if Kind = 1 then SetSize(1); PUT;",
        "Put",
    ),
    (
        "ValueOnKind",
        "Kind: Integer",
        "N: Integer;",
        "if Kind = 1 then N := Wanted(); PUT;",
        "Put",
    ),
    (
        "FillOnKind",
        "Kind: Integer; Request: HttpRequestMessage",
        "",
        "if Kind = 1 then Fill(Request); PUT;",
        "Put?",
    ),
    (
        "FillMoreOnKind",
        "Kind: Integer; Verb: Text",
        "",
        "if Kind = 1 then FillMore(1, Verb); PUT;",
        "Put?",
    ),
    (
        "ValueHandedOnKind",
        "Kind: Integer",
        "Ok: Boolean;",
        "if Kind = 1 then Ok := Same(Heavy); PUT;",
        "Put?",
    ),
    // As `ErrorOnKind`.
    (
        "FieldErrorOnKind",
        "Kind: Integer",
        "",
        "if Kind = 1 then Crate.FieldError(\"Row No.\"); PUT;",
        "Put?",
    ),
    // Without a condition that counts, a call comes back whatever it hands on.
    (
        "AfterACall",
        "Slip: Text",
        "",
        "FillMore(1, Slip); PUT;",
        "Put",
    ),
    (
        "CallOnEmpty",
        "Slip: Text",
        "",
        "if Slip = '' then FillMore(1, Slip); PUT;",
        "Put",
    ),
    // Under a condition that chooses nothing: what one way sends counts, but a choice in it stays one.
    (
        "WhileFilled",
        "Slip: Text",
        "",
        "while Slip <> '' do begin PUT; Slip := ''; end;",
        "Put",
    ),
    (
        "SentBeforeLeaving",
        "Slip: Text",
        "",
        "if Slip = '' then begin PUT; exit; end;",
        "Put",
    ),
    (
        "KindUnderFilled",
        "Slip: Text; Kind: Integer",
        "",
        "if Slip <> '' then begin if Kind = 1 then exit; end; PUT;",
        "Put?",
    ),
    (
        "KindInLeaving",
        "Slip: Text; Kind: Integer",
        "",
        "if Slip <> '' then begin if Kind = 1 then exit; PUT; exit; end; PUT;",
        "Put?",
    ),
    (
        "WideInLeaving",
        "Slip: Text; Wide: Boolean",
        "Ok: Boolean;",
        "if Slip <> '' then begin Ok := Wide ? PUT : false; exit; end; PUT;",
        "Put?",
    ),
    (
        "FilledUnderKind",
        "Slip: Text; Kind: Integer",
        "",
        "if Kind = 1 then if Slip <> '' then exit; PUT;",
        "Put?",
    ),
    (
        "BuildLeavesUnderKind",
        "Kind: Integer",
        "",
        "if Kind = 1 then begin\n#if OLDCRATES\nexit;\n#endif\nend; PUT;",
        "Put?",
    ),
    (
        "FilledInKind",
        "Slip: Text; Kind: Integer",
        "",
        "if Kind = 1 then begin if Slip <> '' then PUT; end else PUT;",
        "Put?",
    ),
    // A temporary record that a caller filled.
    (
        "GotTemporary",
        "var Chosen: Record \"Crate Row\" temporary",
        "",
        "if Chosen.Get(1) then PUT;",
        "Put?",
    ),
    // A test for an empty text when that text is the method.
    (
        "SplitByEmptyVerb",
        "Verb: Text",
        "",
        "if Verb = '' then GET else PUT;",
        "Get? Put?",
    ),
    (
        "InOneBuild",
        "",
        "",
        "\n#if not OLDCRATES\nPUT;\n#endif\n",
        "Put",
    ),
    // A certain call stands for the method before a possible one, in the routine and behind calls.
    (
        "Twice",
        "Kind: Integer",
        "",
        "if Kind = 1 then PUT; PUT;",
        "Put",
    ),
    ("NearMaybe", "", "", "IfKind(Size); Step();", "Get Put"),
    // One call further back, the choice is made while `NearMaybe`'s rows are merged.
    ("BehindNearMaybe", "", "", "NearMaybe();", "Get Put"),
    ("Step", "", "", "BothAlways();", "Get Put"),
    ("OnlyMaybe", "", "", "IfKind(Size);", "Put?"),
    // What some build sends counts.
    (
        "ByBuild",
        "",
        "",
        "\n#if OLDCRATES\nGET;\n#else\nPUT;\n#endif\n",
        "Get Put",
    ),
    (
        "LeaveInOneBuild",
        "",
        "",
        "\n#if OLDCRATES\nexit;\n#endif\nPUT;\n",
        "Put",
    ),
    // The mark is about the procedure with the call: a caller's own condition isn't followed (ENG-1303).
    (
        "CallerChooses",
        "Kind: Integer",
        "",
        "if Kind = 1 then Step();",
        "Get Put",
    ),
];

/// A codeunit with a procedure for each of `rows`.
fn crates(rows: &[&Row]) -> String {
    let procedures: String = (rows.iter())
        .map(|(name, parameters, own, body, _)| {
            let body = body
                .replace("GET", "Client.Get('https://example.com/crate', Answer)")
                .replace(
                    "PUT",
                    "Client.Put('https://example.com/crate', Body, Answer)",
                );
            format!(
                "    procedure {name}({parameters}) var Client: HttpClient; Body: HttpContent; \
                 Answer: HttpResponseMessage; {own} begin {body} end;\n"
            )
        })
        .collect();
    format!(
        "table 50872 \"Crate Row\" {{ fields {{ field(1; \"Row No.\"; Integer) {{ }} field(2; \"Row Note\"; Text[50]) {{ }} }} }}\n\
         codeunit 50873 \"Crate Desk\"\n{{\n    var Size: Integer; Heavy: Boolean; Crate: Record \"Crate Row\";\n\
         \n    procedure SetSize(Asked: Integer) begin Size := Asked; end;\n\
         \n    local procedure Wanted(): Integer begin exit(Size); end;\n\
         \n    local procedure Same(Sent: Boolean): Boolean begin exit(Sent); end;\n\
         \n    local procedure Fill(var Asked: HttpRequestMessage) begin Asked.Method('PUT'); end;\n\
         \n    local procedure FillMore(Asked: Integer; var Verb: Text) begin Verb := Format(Asked); end;\n\
         \n    [IntegrationEvent(false, false)] local procedure OnCrateLeaves(var Handled: Boolean) begin end;\n\
         {procedures}}}\n"
    )
}

/// DISCRIMINATION, each by itself, in `http_choice.rs`: `several` never true (`SplitByEmpty`); every
/// condition harmless (`IfKind`); a way out dropped (`LeaveOnKind`); a call under a condition that
/// always comes back (`FillOnKind`, `FieldErrorOnKind`) or never (`CallOnKind`, `ValueOnKind`), or
/// with only its first argument asked (`FillMoreOnKind`), or counted without its condition when it
/// has a value (`ValueHandedOnKind`); a `break` that gets to the
/// `until` (`UntilAfterBreak`); a loop that always leaves with nothing behind it (`LoopThatLeaves`);
/// an unknown statement that only goes on (`LeaveCaught`); a branch that leaves counted as straight
/// (`KindInLeaving`) or never (`LeaveOnEmpty`); the empty text not excepted (`IfFilled`); a record's
/// `Get` harmless with any argument (`IfGotByKind`) or on a temporary record (`GotTemporary`); a
/// `case` without `else` that always takes an arm (`SameWithoutElse`); `MayRun` not asked
/// (`InAlternative`). In `capability_cone.rs`: a possible call not giving way in
/// `candidate_wins` (`NearMaybe`) or `reduce_candidates` (`BehindNearMaybe`).
#[test]
fn a_call_that_some_run_skips_is_only_possible() {
    let rows: Vec<&Row> = CHOICES.iter().collect();
    let source = crates(&rows);
    let args = [&CHECK[..], &["--format", "json"]].concat();
    let doc: Value =
        serde_json::from_str(&said(&source, &forbids(&["Get", "Put"]), &args)).unwrap();
    let mut got: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for f in doc["findings"].as_array().unwrap() {
        let possible = f["confidence"]["level"] == "possible";
        let method = match (f["detector"].as_str().unwrap(), possible) {
            ("policy-no-get", false) => "Get",
            ("policy-no-get", true) => "Get?",
            ("policy-no-put", false) => "Put",
            ("policy-no-put", true) => "Put?",
            other => panic!("{other:?}"),
        };
        // The text says it too, not only the level.
        let cause = f["rootCause"].as_str().unwrap();
        assert_eq!(cause.contains("[may send "), possible, "{cause}");
        got.entry(routine(&source, f)).or_default().push(method);
    }
    for methods in got.values_mut() {
        methods.sort_unstable();
    }
    let want: BTreeMap<&str, Vec<&str>> = (rows.iter())
        .map(|r| (r.0, r.4.split(' ').collect()))
        .collect();
    assert_eq!(got, want);
    // The rule's summary counts them.
    for s in doc["ruleSummaries"].as_array().unwrap() {
        let mark = if s["ruleId"] == "no-get" {
            "Get?"
        } else {
            "Put?"
        };
        let marked = want.values().filter(|m| m.contains(&mark)).count();
        assert_eq!(s["routinesMatchedPossible"], marked, "{s}");
    }
}

/// A procedure that stands twice, once for each build, has the calls of both: what one build surely
/// sends stands for the method, for a caller too, whichever comes first.
/// Discrimination: with `gives_way` out of `dedup_direct`, `ByFirst` is only possible.
#[test]
fn a_certain_call_in_one_of_two_declarations_counts_for_a_caller() {
    let put = |name: &str, when: &str| {
        format!(
            "    procedure {name}(Kind: Integer) var Client: HttpClient; Body: HttpContent; \
             Answer: HttpResponseMessage; begin {when}Client.Put('https://example.com/crate', Body, Answer); end;\n"
        )
    };
    let twice = |name: &str, first: &str, second: &str| {
        format!(
            "#if OLDCRATES\n{}#else\n{}#endif\n",
            put(name, first),
            put(name, second)
        )
    };
    const MAY: &str = "if Kind = 1 then ";
    let source = [
        "codeunit 50884 \"Crate Twice\"\n{\n",
        &twice("First", MAY, ""),
        &twice("Second", "", MAY),
        &twice("Never", MAY, MAY),
        "    procedure ByFirst() begin First(2); end;\n",
        "    procedure BySecond() begin Second(2); end;\n",
        "    procedure ByNever() begin Never(2); end;\n}\n",
    ]
    .concat();
    let args = [&CHECK[..], &["--format", "json"]].concat();
    let doc: Value = serde_json::from_str(&said(&source, &forbids(&["Put"]), &args)).unwrap();
    let got: BTreeMap<&str, bool> = (doc["findings"].as_array().unwrap().iter())
        .map(|f| {
            let possible = f["confidence"]["level"] == "possible";
            (routine(&source, f), possible)
        })
        .collect();
    let want = BTreeMap::from([
        ("First", false),
        ("Second", false),
        ("Never", true),
        ("ByFirst", false),
        ("BySecond", false),
        ("ByNever", true),
    ]);
    assert_eq!(got, want);
}

/// `if Kind = 1 then Stop(); PUT;` in each kind of object: a report or an XMLport can end its own run
/// in `Stop`, and a codeunit that it was handed to can call that. `Codeunit "Report"` is none.
/// Discrimination, in `http_choice.rs`: `report` always false (all are certain), the variables not
/// asked (`InHanded`, `InPort`) or without a base object's (`InPageExtension`), or a quoted name taken
/// for a kind (`InNamedSo`).
#[test]
fn a_call_that_may_end_a_report_is_a_way_out() {
    let put = |name: &str, more: &str| {
        format!(
            "    procedure {name}(Kind: Integer{more}) var Client: HttpClient; Body: HttpContent; \
             Answer: HttpResponseMessage; begin if Kind = 1 then Stop(); \
             Client.Put('https://example.com/crate', Body, Answer); end;\n"
        )
    };
    let quiet = "    local procedure Stop() begin end;\n";
    let source = [
        "report 50874 \"Crate Slip\"\n{\n",
        &put("InReport", ""),
        "    local procedure Stop() begin CurrReport.Quit(); end;\n}\n",
        "reportextension 50875 \"Crate Slip More\" extends \"Crate Slip\"\n{\n",
        &put("InExtension", ""),
        "    local procedure Stop() begin CurrReport.Quit(); end;\n}\n",
        "xmlport 50876 \"Crate Port\"\n{\n",
        &put("InXmlport", ""),
        "    procedure Stop() begin currXMLport.Quit(); end;\n}\n",
        "codeunit 50877 \"Report\"\n{\n    var Kept: XmlPort \"Crate Port\";\n",
        &put("InPort", ""),
        "    procedure Stop() begin Kept.Stop(); end;\n",
        "}\npage 50882 \"Crate Page\"\n{\n    protected var Slip: Report \"Crate Slip\";\n}\n",
        "pageextension 50883 \"Crate Page More\" extends \"Crate Page\"\n{\n",
        &put("InPageExtension", ""),
        quiet,
        "}\ncodeunit 50879 \"Crate Asker\"\n{\n    var Keeper: Codeunit \"Report\";\n",
        &put("InAsker", ""),
        "    local procedure Stop() begin Keeper.Stop(); end;\n",
        "}\ncodeunit 50878 \"Crate Hand\"\n{\n",
        &put("InHanded", "; Slip: Report \"Crate Slip\""),
        &put("InNamedSo", "; Slip: Codeunit \"Report\""),
        &put("InPlain", ""),
        quiet,
        "}\n",
    ]
    .concat();
    let args = [&CHECK[..], &["--format", "json"]].concat();
    let doc: Value = serde_json::from_str(&said(&source, &forbids(&["Put"]), &args)).unwrap();
    let got: BTreeMap<&str, bool> = (doc["findings"].as_array().unwrap().iter())
        .map(|f| {
            let possible = f["confidence"]["level"] == "possible";
            (routine(&source, f), possible)
        })
        .collect();
    let want = BTreeMap::from([
        ("InReport", true),
        ("InExtension", true),
        ("InXmlport", true),
        ("InPort", true),
        ("InPageExtension", true),
        ("InHanded", true),
        // Only `Keeper` has the XMLport, whose `Quit` can end this run too. A run that a `Quit` stops
        // isn't counted, so certain is right by what the mark means.
        ("InAsker", false),
        ("InNamedSo", false),
        ("InPlain", false),
    ]);
    assert_eq!(got, want);
}

/// The reported method is the name of the call: `Send` stays `Send`, whatever `Prepare` or a
/// single-instance codeunit writes into the request, so such a call under a condition makes nothing
/// possible. That the request says `POST` isn't seen: `no-post` reports nothing here (ENG-1292).
/// Discrimination: with `comes_back` always false in `http_choice.rs`, both are only possible.
#[test]
fn a_send_is_certain_whatever_its_request_says() {
    let source = r#"codeunit 50880 "Crate Letter"
{
    SingleInstance = true;
    var Letter: HttpRequestMessage;
    procedure Prepare() begin Letter.Method('POST'); end;
    procedure Current(): HttpRequestMessage begin exit(Letter); end;
}
codeunit 50881 "Crate Post"
{
    var Client: HttpClient; Letter: HttpRequestMessage; Keeper: Codeunit "Crate Letter";
    procedure OwnRequest(Kind: Integer) var Answer: HttpResponseMessage; begin if Kind = 1 then Prepare(); Client.Send(Letter, Answer); end;
    procedure KeptRequest(Kind: Integer) var Answer: HttpResponseMessage; begin if Kind = 1 then Keeper.Prepare(); Client.Send(Keeper.Current(), Answer); end;
    local procedure Prepare() begin Letter.Method('POST'); Client.Clear(); end;
}
"#;
    let args = [&CHECK[..], &["--format", "json"]].concat();
    let policy = forbids(&["Post", "Send"]);
    let doc: Value = serde_json::from_str(&said(source, &policy, &args)).unwrap();
    let got: BTreeSet<_> = (doc["findings"].as_array().unwrap().iter())
        .map(|f| {
            let level = f["confidence"]["level"].as_str().unwrap();
            (routine(source, f), f["detector"].as_str().unwrap(), level)
        })
        .collect();
    let want = ["KeptRequest", "OwnRequest"].map(|r| (r, "policy-no-send", "likely"));
    assert_eq!(got, BTreeSet::from(want));
}

/// A call that is only possible breaks a rule as a certain one does: the summaries differ in nothing
/// but `routinesMatchedPossible`, whatever the rule asks of the coverage, and nothing passes. A rule
/// that names no method says nothing of possible ones: `Either` surely sends.
/// Discrimination: with possible facts left out of `matched_facts`, `IfKind` passes; without
/// `asks_the_method`, `any` marks `Either`.
#[test]
fn a_possible_call_still_breaks_the_rule() {
    let either: &Row = &(
        "Either",
        "Kind: Integer",
        "",
        "if Kind = 1 then GET else PUT;",
        "Get? Put?",
    );
    let row = |name: &str| CHOICES.iter().find(|r| r.0 == name).unwrap();
    let args = [&CHECK[..], &["--format", "json"]].concat();
    // The findings' levels, and the summary without the count of possible ones, which stands apart.
    let judged = |row: &Row, policy: &str| {
        let doc: Value = serde_json::from_str(&said(&crates(&[row]), policy, &args)).unwrap();
        let levels: Vec<String> = (doc["findings"].as_array().unwrap().iter())
            .map(|f| f["confidence"]["level"].as_str().unwrap().to_string())
            .collect();
        let mut summary = doc["ruleSummaries"][0].clone();
        let possible = (summary.as_object_mut().unwrap()).remove("routinesMatchedPossible");
        (levels, summary, possible)
    };
    for more in ["", "requireCoverage: complete, onUnknown: fail-closed, "] {
        let policy = forbids(&["Put"]).replace("facts: any, ", &format!("facts: any, {more}"));
        let (levels, summary, possible) = judged(row("IfKind"), &policy);
        assert_eq!(
            (levels, possible),
            (vec!["possible".to_string()], Some(1.into()))
        );
        assert_eq!(summary["routinesMatched"], 1, "{more}");
        let (levels, sure, possible) = judged(row("SameInBoth"), &policy);
        assert_eq!((levels, possible), (vec!["likely".to_string()], None));
        assert_eq!(summary, sure, "{more}");
    }
    let any = "version: 1\nrules:\n  - { id: any, title: t, severity: high, facts: any, when: { capability.resourceKind: http } }\n";
    let (levels, summary, possible) = judged(either, any);
    assert_eq!((levels, possible), (vec!["likely".to_string()], None));
    assert_eq!(summary["routinesMatched"], 1);
}

/// `--fail-on` goes by the severity: a finding on a call that is only possible fails the build too.
#[test]
fn a_possible_call_still_fails_the_build() {
    let late: &Row = &(
        "Late",
        "Kind: Integer",
        "",
        "if Kind = 1 then PUT; Commit();",
        "Put?",
    );
    let args = ["analyze", ".", "--detector", "d47-io-unsafe-txn"];
    let code = |more: &[&str]| {
        let out = run(&crates(&[late]), "", &[&args[..], more].concat());
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(text.contains("performs a possible HTTP Put"), "{text}");
        out.status.code()
    };
    assert_eq!(code(&[]), Some(0));
    assert_eq!(code(&["--fail-on", "info"]), Some(1));
}

/// Discrimination: without `possible` in the summary's line, the first assertion fails.
#[test]
fn a_rule_that_is_only_possibly_broken_does_not_read_as_broken() {
    let check = |name: &str| {
        let row = CHOICES.iter().find(|r| r.0 == name).unwrap();
        said(&crates(&[row]), &forbids(&["Put"]), &CHECK)
    };
    let maybe = check("IfKind");
    assert!(maybe.contains("matched=1 (all only possible)"), "{maybe}");
    assert!(maybe.contains("[may send Put: "), "{maybe}");
    // One certain call, and nothing is said of possible ones.
    let sure = check("BothAlways");
    assert!(sure.contains("matched=1 passed="), "{sure}");
    assert!(
        !sure.contains("possible") && !sure.contains("may send"),
        "{sure}"
    );
}
