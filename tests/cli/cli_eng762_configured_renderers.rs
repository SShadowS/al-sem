//! ENG-762 stage (f): the texts and documents of explain, digest, `query effects`, prove,
//! fingerprint and impact over the four kinds of root in `tests/fixtures/configured-detectors/ws`
//! (see `cli_eng762_configured_readers`):
//! - `ArmRoot` writes "WF Deep Log", reads "WF Side Log", commits and calls HTTP only through the
//!   dispatcher's arm (by code it only reads "Workflow Response");
//! - `BothRoot` writes "WF Deep Log" by code too;
//! - `Work` writes by code and calls no dispatcher;
//! - `PostCode` does nothing.
//!
//! The rule: no text says "no", "none" or "0" of a kind the routine may do through an arm, and
//! a routine without an arm reads as before. Every test runs the shipped binary.

use serde_json::Value;

use crate::cli_eng762_configured_readers::{TWO_CALLS, alsem, edited};

const ONLY: &str = "only through a configured workflow";
const NO: &str = "no (every candidate decided)";

fn human(ws: &str, cmd: &[&str], routine: &str) -> String {
    let mut args = cmd.to_vec();
    args.extend([ws, "--routine", routine, "--format", "human"]);
    alsem(&args)
}

fn json(ws: &str, cmd: &[&str], routine: &str, more: &[&str]) -> Value {
    let mut args = cmd.to_vec();
    args.extend([ws, "--routine", routine, "--format", "json"]);
    args.extend(more);
    serde_json::from_str(&alsem(&args)).unwrap()
}

/// The one line of `text` that starts with `start`, its white space folded.
fn line(text: &str, start: &str) -> String {
    let lines: Vec<String> = text
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| l.starts_with(start))
        .collect();
    assert_eq!(lines.len(), 1, "{start:?}: {text}");
    lines[0].clone()
}

/// The types of a `conditional` list, sorted, each once.
fn types(list: &Value) -> Vec<&str> {
    let rows = list.as_array().unwrap_or_else(|| panic!("a list: {list}"));
    let mut t: Vec<&str> = rows.iter().map(|r| r["type"].as_str().unwrap()).collect();
    t.sort_unstable();
    t.dedup();
    t
}

/// The rows of `routine`'s explain `conditional` list that name a crossing.
fn crossed_rows(ws: &str, routine: &str) -> usize {
    let doc = json(ws, &["explain"], routine, &[]);
    let rows = doc["cards"][0]["effects"]["conditional"]
        .as_array()
        .cloned();
    rows.unwrap_or_default()
        .iter()
        .filter(|r| r.get("crossing").is_some())
        .count()
}

// ---------------------------------------------------------------------------
// The presentation of a conditional row (ENG-762 design note, v3)
// ---------------------------------------------------------------------------

/// The fixture with the arm's target also calling the dependency "WF Lib" (an insert into
/// "WF Lib Log" and an HTTP call there), and a root `MixRoot` that modifies "WF Lib Log" by code
/// and calls the dispatcher: the arm's insert into it is another operation on a table the code
/// writes.
fn with_dependency_arm() -> (tempfile::TempDir, String) {
    edited(&[
        (
            "    local procedure PostIt(var Variant: Variant)\n    var\n",
            "    local procedure PostIt(var Variant: Variant)\n    var\n        Lib: Codeunit \"WF Lib\";\n",
        ),
        (
            "        Deep.Work();\n        Deep.CommitIt();\n",
            "        Deep.Work();\n        Deep.CommitIt();\n        Lib.Store();\n        Lib.Fetch();\n",
        ),
        (
            "    procedure LoopArm()\n",
            "    procedure MixRoot()\n    var\n        LibLog: Record \"WF Lib Log\";\n        Handling: Codeunit \"Workflow Response Handling\";\n        StepInstance: Record \"Workflow Step Instance\";\n        V: Variant;\n    begin\n        LibLog.Modify();\n        Handling.ExecuteResponse(V, StepInstance, V);\n    end;\n\n    procedure LoopArm()\n",
        ),
    ])
}

/// A second arm, `SendIt` (`SendCode()`), declared `[CommitBehavior(Error)]`, that calls the
/// dependency's `Notify` (it raises `OnNotify`); `PostIt` calls the workspace's
/// `Deep.SaveVia` (which calls the dependency's `Save`, which commits in `SaveNow`) and the
/// dependency's `Store` (it raises `OnBeforeStore` and `OnAfterStore`) in place of the
/// workspace's `CommitIt`. So `ArmRoot` has:
/// - dependency events through two configured calls (two witness cases);
/// - two `ERROR_IMPLICIT` rows (the commit a `[CommitBehavior(Error)]` on the walk may turn into
///   an error, and `Work`'s `Insert`): one `(type, resourceId)`, two occurrences;
/// - a `COMMIT` row and that `ERROR_IMPLICIT` row on one dependency commit fact, so their
///   witnesses share a tail of three hops (`SaveVia`, `Save`, `SaveNow`) no other path has:
///   `SaveVia` is a workspace routine only those witnesses name.
fn with_guard_and_events() -> (tempfile::TempDir, String) {
    let (t, ws) = edited(&[
        (
            "    local procedure PostIt(var Variant: Variant)\n    var\n",
            "    local procedure PostIt(var Variant: Variant)\n    var\n        Lib: Codeunit \"WF Lib\";\n",
        ),
        (
            "        Deep.Work();\n        Deep.CommitIt();\n",
            "        Deep.Work();\n        Deep.SaveVia();\n        Lib.Store();\n",
        ),
        (
            "    procedure CommitIt()\n",
            "    procedure SaveVia()\n    var\n        Lib: Codeunit \"WF Lib\";\n    begin\n        Lib.Save();\n    end;\n\n    procedure CommitIt()\n",
        ),
        (
            "                PostIt(Variant);\n",
            "                PostIt(Variant);\n            SendCode():\n                SendIt(Variant);\n",
        ),
        (
            "    procedure PostCode(): Code[128]\n",
            "    procedure SendCode(): Code[128]\n    begin\n        exit('SEND');\n    end;\n\n    [CommitBehavior(CommitBehavior::Error)]\n    local procedure SendIt(var Variant: Variant)\n    var\n        Lib: Codeunit \"WF Lib\";\n    begin\n        Lib.Notify();\n    end;\n\n    procedure PostCode(): Code[128]\n",
        ),
    ]);
    let lib = t.path().join("lib/src/Lib.al");
    let mut text = std::fs::read_to_string(&lib).unwrap();
    for (from, to) in [
        (
            "        LibLog.Insert();\n",
            "        OnBeforeStore();\n        LibLog.Insert();\n        OnAfterStore();\n",
        ),
        (
            "    procedure Fetch()\n",
            "    procedure Save()\n    begin\n        SaveNow();\n    end;\n\n    procedure SaveNow()\n    begin\n        Commit();\n    end;\n\n    procedure Notify()\n    begin\n        OnNotify();\n    end;\n\n    [IntegrationEvent(false, false)]\n    procedure OnBeforeStore()\n    begin\n    end;\n\n    [IntegrationEvent(false, false)]\n    procedure OnAfterStore()\n    begin\n    end;\n\n    [IntegrationEvent(false, false)]\n    procedure OnNotify()\n    begin\n    end;\n\n    procedure Fetch()\n",
        ),
    ] {
        assert_eq!(text.matches(from).count(), 1, "{from:?} applies once");
        text = text.replacen(from, to, 1);
    }
    std::fs::write(&lib, text).unwrap();
    (t, ws)
}

/// Every string value of `v` (object keys not included).
fn strings(v: &Value, out: &mut std::collections::BTreeSet<String>) {
    match v {
        Value::String(s) => {
            out.insert(s.clone());
        }
        Value::Array(a) => a.iter().for_each(|x| strings(x, out)),
        Value::Object(m) => m.values().for_each(|x| strings(x, out)),
        _ => {}
    }
}

/// Every hop of a digest payload: each `hops` list, each `hop`, each `pathTails` entry.
fn all_hops<'v>(v: &'v Value, out: &mut Vec<&'v Value>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                match (k.as_str(), x) {
                    ("hops", Value::Array(hs)) => out.extend(hs),
                    ("hop", h) => out.push(h),
                    ("pathTails", Value::Object(ts)) => {
                        out.extend(ts.values().filter_map(Value::as_array).flatten());
                    }
                    _ => all_hops(x, out),
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| all_hops(x, out)),
        _ => {}
    }
}

/// A digest payload's tables hold exactly what it names: every routine of `routines` is named
/// in the document (or is a root), every hop's routine is a key of `routines`, and every
/// `pathTails` entry is used.
fn tables_hold(p: &Value, what: &str) {
    let routines = p["routines"]
        .as_object()
        .unwrap_or_else(|| panic!("{what}: {p}"));
    let mut names = std::collections::BTreeSet::new();
    for (k, x) in p.as_object().unwrap() {
        if k != "routines" {
            strings(x, &mut names);
        }
    }
    let roots: Vec<&Value> = p["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| &e["routine"]["stableId"])
        .collect();
    for (k, r) in routines {
        assert!(
            names.contains(k) || roots.contains(&&r["stableId"]),
            "{what}: routine {k} ({}) is named nowhere",
            r["stableId"]
        );
    }
    for k in p["pathTails"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, _)| k)
    {
        assert!(names.contains(k), "{what}: tail {k} is used nowhere");
    }
    let mut hops = Vec::new();
    all_hops(p, &mut hops);
    assert!(!hops.is_empty(), "{what}: no hop");
    for h in hops {
        let to = match h {
            Value::Array(a) => a.get(2),
            Value::Object(m) => m.get("to"),
            _ => None,
        };
        if let Some(Value::String(to)) = to {
            assert!(
                routines.contains_key(to),
                "{what}: hop to {to} is no routine key"
            );
        }
    }
}

/// `(type, resourceId)` of every member of a compact `conditional` list: each table of a
/// group, each event of `eventsByPublisher`, each other row; sorted (a multiset).
fn members(rows: &Value) -> Vec<(String, Option<String>)> {
    let s = |v: &Value| v.as_str().map(str::to_string);
    let mut out = Vec::new();
    for r in rows.as_array().unwrap() {
        let ty = s(&r["type"]).unwrap();
        if let Some(list) = r["resources"].as_array() {
            out.extend(list.iter().map(|t| (ty.clone(), s(&t["id"]))));
        } else if let Some(list) = r["eventsByPublisher"].as_array() {
            for p in list {
                let publisher = p["publisher"].as_str().unwrap();
                for n in p["events"].as_array().unwrap() {
                    let id = format!("{publisher}/event/{}", n.as_str().unwrap());
                    out.push((ty.clone(), Some(id)));
                }
            }
        } else {
            out.push((ty, s(&r["resourceId"])));
        }
    }
    out.sort();
    out
}

/// The `--schema 2` rows (self-contained, as before the presentation): `(type, resourceId)`,
/// sorted.
fn legacy_members(rows: &Value) -> Vec<(String, Option<String>)> {
    let mut out: Vec<_> = rows
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["type"].as_str().unwrap().to_string(),
                r["resourceId"].as_str().map(str::to_string),
            )
        })
        .collect();
    out.sort();
    out
}

/// Tests (a), (b), (e): the compact rows of explain and digest name the same members as the
/// self-contained `--schema 2` rows; a dependency table is grouped with its crossing and no
/// path, a workspace-code row keeps its path; the totals equal the rows' unions.
#[test]
fn compact_rows_name_every_member_and_their_unions_are_the_totals() {
    let (_t, ws) = with_dependency_arm();
    for routine in ["ArmRoot", "MixRoot"] {
        let legacy = json(&ws, &["digest"], routine, &["--schema", "2"]);
        let legacy = legacy_members(&legacy["payload"]["entries"][0]["conditional"]);
        // `--detail`: explain names events only then (digest always).
        let explain = json(&ws, &["explain"], routine, &["--detail"]);
        let card = &explain["cards"][0];
        let digest = json(&ws, &["digest"], routine, &["--schema", "3"]);
        let entry = &digest["payload"]["entries"][0];
        for (doc, rows, totals) in [
            ("explain", &card["effects"]["conditional"], &card["summary"]),
            ("digest", &entry["conditional"], &entry["summary"]),
        ] {
            // (a) nothing lost, nothing added.
            assert_eq!(members(rows), legacy, "{doc} {routine}: {rows:#}");
            let list = rows.as_array().unwrap();
            // (e) the dependency write is a group with its crossing and no path; the
            // workspace one a row with its path.
            let lib = list
                .iter()
                .find(|r| {
                    r["resources"]
                        .as_array()
                        .is_some_and(|l| l.iter().any(|t| t["display"] == "WF Lib Log"))
                })
                .unwrap_or_else(|| panic!("{doc} {routine}: a group of WF Lib Log: {rows:#}"));
            assert_eq!(lib["type"], "DB_INSERT", "{lib}");
            assert!(lib.get("crossing").is_some(), "{lib}");
            assert!(lib.get("path").is_none(), "{lib}");
            assert_eq!(
                lib["resourceCount"].as_u64(),
                lib["resources"].as_array().map(|l| l.len() as u64),
                "{lib}"
            );
            if routine == "ArmRoot" {
                let deep = list
                    .iter()
                    .find(|r| r["resourceDisplay"] == "WF Deep Log")
                    .unwrap_or_else(|| panic!("{doc}: WF Deep Log: {rows:#}"));
                // explain: the whole path; digest: the place only (the witness is in
                // `--detail`'s list).
                if doc == "explain" {
                    assert!(
                        deep["path"]["hops"]
                            .as_array()
                            .is_some_and(|h| !h.is_empty()),
                        "{deep}"
                    );
                } else {
                    for k in ["path", "hop", "tail"] {
                        assert!(deep.get(k).is_none(), "{k}: {deep}");
                    }
                    assert!(deep["evidence"]["file"].is_string(), "{deep}");
                }
                assert!(deep.get("resources").is_none(), "{deep}");
            }
            // (b) totals by union.
            let ids = |pred: &dyn Fn(&str) -> bool| -> std::collections::BTreeSet<String> {
                members(rows)
                    .into_iter()
                    .filter(|(t, _)| pred(t))
                    .filter_map(|(_, id)| id)
                    .collect()
            };
            let writes = ids(&|t| t.starts_with("DB_") && t != "DB_READ");
            let c = &totals["conditional"];
            let n = |k: &str| c[k].as_u64().unwrap_or(0) as usize;
            assert_eq!(
                writes.len(),
                n("writeTables") + n("writeTablesAlsoByCode"),
                "{doc} {routine}: {c}"
            );
            assert_eq!(
                ids(&|t| t == "DB_READ").len(),
                n("readTables"),
                "{doc} {routine}: {c}"
            );
            if let Some(ev) = list
                .iter()
                .find(|r| r["type"] == "EVENT_PUBLISH" && r.get("publishers").is_some())
            {
                let sum: u64 = ev["publishers"]
                    .as_object()
                    .unwrap()
                    .values()
                    .map(|n| n.as_u64().unwrap())
                    .sum();
                assert_eq!(ev["resourceCount"].as_u64(), Some(sum), "{ev}");
            }
        }
        // The ids also in code are exactly the code's: MixRoot's "WF Lib Log".
        let code: std::collections::BTreeSet<String> = entry["effects"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| {
                matches!(
                    e["type"].as_str(),
                    Some("DB_INSERT" | "DB_MODIFY" | "DB_DELETE")
                )
            })
            .filter_map(|e| e["detail"]["resourceId"].as_str().map(str::to_string))
            .collect();
        let also: Vec<_> = members(&entry["conditional"])
            .into_iter()
            .filter(|(t, id)| {
                t.starts_with("DB_")
                    && t != "DB_READ"
                    && id.as_ref().is_some_and(|i| code.contains(i))
            })
            .collect();
        let n = entry["summary"]["conditional"]["writeTablesAlsoByCode"]
            .as_u64()
            .unwrap_or(0);
        assert_eq!(also.len() as u64, n, "{routine}: {also:?} {code:?}");
        assert_eq!(n, u64::from(routine == "MixRoot"), "{routine}");
    }
}

/// `hop` without its anchor's `role`.
fn without_anchor_role(mut hop: Value) -> Value {
    if let Some(a) = hop.get_mut("anchor").and_then(Value::as_object_mut) {
        a.remove("role");
    }
    hop
}

/// Test (c): every `--detail` witness rebuilds its row's whole witness exactly. explain: the
/// crossing's `prefixHops`, the `hop` and the `tail` (or a dispatcher's `via`) equal the
/// `--schema 2` row's inline path, hop for hop (one hop serializer). digest 5.1.0: the same
/// hops by routine and line, read through its crossings, `pathTails` and routine table.
#[test]
fn every_detail_witness_rebuilds_its_rows_path() {
    let (_t, ws) = with_dependency_arm();
    for routine in ["ArmRoot", "MixRoot", "BothRoot"] {
        let legacy = json(&ws, &["digest"], routine, &["--schema", "2"]);
        let legacy = legacy["payload"]["entries"][0]["conditional"]
            .as_array()
            .cloned()
            .unwrap();
        // The n-th legacy row of a (type, resource): the occurrence a witness names.
        let legacy_row = |w: &Value| -> Value {
            let key = (w["type"].clone(), w.get("resourceId").cloned());
            let n = w["occurrence"].as_u64().unwrap() as usize;
            legacy
                .iter()
                .filter(|r| (r["type"].clone(), r.get("resourceId").cloned()) == key)
                .nth(n)
                .cloned()
                .unwrap_or_else(|| panic!("{routine}: no legacy row for {w}"))
        };

        let explain = json(&ws, &["explain"], routine, &["--detail"]);
        let effects = &explain["cards"][0]["effects"];
        let witnesses = effects["conditionalWitnesses"].as_array().unwrap();
        assert_eq!(
            witnesses.len(),
            legacy.len(),
            "{routine}: one entry per row"
        );
        let crossing = |key: &Value| -> Value {
            effects["crossings"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["key"] == *key)
                .cloned()
                .unwrap_or_else(|| panic!("{routine}: crossing {key}"))
        };
        for w in witnesses {
            let row = legacy_row(w);
            let rebuilt: Vec<Value> = if let Some(key) = w.get("crossing") {
                let mut h = crossing(key)["prefixHops"].as_array().cloned().unwrap();
                h.push(w["hop"].clone());
                h.extend(w["tail"]["hops"].as_array().cloned().unwrap());
                h
            } else if w.get("dispatcher").is_some() {
                w["via"]["hops"].as_array().cloned().unwrap()
            } else {
                assert_eq!(w["witness"], "unavailable", "{w}");
                assert!(row.get("path").is_none(), "{row}");
                continue;
            };
            // explain marks every anchor's `role` (a document-wide pass); the hops are equal
            // without it.
            let rebuilt: Vec<Value> = rebuilt.into_iter().map(without_anchor_role).collect();
            assert_eq!(
                Some(&rebuilt),
                row["path"]["hops"].as_array(),
                "{routine}: {w}"
            );
            assert_eq!(
                w.get("crossing").is_some(),
                row.get("configuredHop").is_some(),
                "{w} {row}"
            );
        }

        let digest = json(&ws, &["digest"], routine, &["--detail"]);
        let p = &digest["payload"];
        let entry = &p["entries"][0];
        let tails = p["pathTails"].as_object().cloned().unwrap_or_default();
        // A 5.x hop list with every tail reference expanded, as (routine id, line).
        let expand = |hops: &Value| -> Vec<(Value, Value)> {
            let mut out = Vec::new();
            let mut todo: Vec<Value> = hops.as_array().cloned().unwrap_or_default();
            todo.reverse();
            while let Some(h) = todo.pop() {
                if let Some(t) = h.as_str() {
                    let mut more = tails[t].as_array().cloned().unwrap();
                    more.reverse();
                    todo.extend(more);
                    continue;
                }
                // `[edge, line, to, file?]`, or an object when it carries more (`edgeId`).
                let (line, to) = match &h {
                    Value::Array(a) => (a[1].clone(), a[2].clone()),
                    _ => (h["line"].clone(), h["to"].clone()),
                };
                let id = match to.as_str().and_then(|k| p["routines"].get(k)) {
                    Some(r) => r["stableId"].clone(),
                    None => Value::Null,
                };
                out.push((id, line));
            }
            out
        };
        let witnesses = entry["conditionalWitnesses"].as_array().unwrap();
        assert_eq!(
            witnesses.len(),
            legacy.len(),
            "{routine}: digest, one entry per row"
        );
        for w in witnesses {
            let row = legacy_row(w);
            let rebuilt = if let Some(key) = w["crossing"].as_str() {
                let mut h = expand(&entry["crossings"][key]["prefix"]["hops"]);
                h.extend(expand(&Value::Array(vec![w["hop"].clone()])));
                h.extend(expand(&w["tail"]["hops"]));
                h
            } else if w.get("dispatcher").is_some() {
                expand(&w["via"]["hops"])
            } else {
                continue;
            };
            let want = row["path"]["hops"].as_array().unwrap();
            assert_eq!(rebuilt.len(), want.len(), "{routine}: digest {w}");
            for ((id, line), h) in rebuilt.iter().zip(want) {
                assert_eq!(*id, h["toRoutineId"], "{routine}: digest {w}");
                // The legacy hop writes no anchor for an event dispatch.
                if !h["anchor"]["line"].is_null() {
                    assert_eq!(*line, h["anchor"]["line"], "{routine}: digest {w}");
                }
            }
        }
        // A digest row carries no path of its own: its witness is the one rebuilt above.
        for r in entry["conditional"].as_array().unwrap() {
            for k in ["path", "hop", "tail", "via"] {
                assert!(r.get(k).is_none(), "{routine}: digest row {k}: {r}");
            }
        }
    }
}

/// Test (g): digest `--schema 2` keeps its self-contained rows (`dispatcher`, the whole
/// `path`, `configuredHop`), no compact keys, no witness list.
#[test]
fn digest_schema_2_keeps_its_self_contained_rows() {
    let (_t, ws) = with_dependency_arm();
    let doc = json(&ws, &["digest"], "ArmRoot", &["--schema", "2"]);
    let entry = &doc["payload"]["entries"][0];
    assert!(entry.get("conditionalWitnesses").is_none());
    let rows = entry["conditional"].as_array().unwrap();
    assert!(
        rows.iter().any(|r| r["resourceDisplay"] == "WF Lib Log"),
        "{rows:?}"
    );
    for r in rows {
        for k in [
            "crossing",
            "resources",
            "publishers",
            "witness",
            "unresolvedTable",
        ] {
            assert!(r.get(k).is_none(), "{k}: {r}");
        }
        if r.get("dispatcher").is_some() {
            assert!(r["path"]["hops"].is_array(), "{r}");
        }
    }
    assert!(
        rows.iter().any(|r| r.get("configuredHop").is_some()),
        "{rows:?}"
    );
    // V3-1a: `--schema 3` and `4` keep the compact rows and no witness list; 5.1.0 has it.
    for (schema, listed) in [(Some("3"), false), (Some("4"), false), (None, true)] {
        let mut more = vec!["--detail"];
        more.extend(schema.map(|s| ["--schema", s]).into_iter().flatten());
        let doc = json(&ws, &["digest"], "ArmRoot", &more);
        let entry = &doc["payload"]["entries"][0];
        assert!(entry["conditional"].is_array(), "{schema:?}");
        assert_eq!(
            entry.get("conditionalWitnesses").is_some(),
            listed,
            "{schema:?}"
        );
    }
}

/// Review r1 F3: dependency events are one row per witness case (here two configured calls),
/// each with its case, its per-publisher counts (summing to `resourceCount`, each the number
/// of events it lists) and `eventsByPublisher` in digest always, in explain with `--detail`
/// only; the rows name the `--schema 2` rows' events, no more, no fewer.
#[test]
fn dependency_events_are_one_row_per_witness_case() {
    let (_t, ws) = with_guard_and_events();
    let event = |(t, _): &(String, Option<String>)| t == "EVENT_PUBLISH";
    let legacy = json(&ws, &["digest"], "ArmRoot", &["--schema", "2"]);
    let legacy: Vec<_> = legacy_members(&legacy["payload"]["entries"][0]["conditional"])
        .into_iter()
        .filter(event)
        .collect();
    assert_eq!(
        legacy.len(),
        3,
        "OnBeforeStore, OnAfterStore, OnNotify: {legacy:?}"
    );
    let digest = json(&ws, &["digest"], "ArmRoot", &["--schema", "3"]);
    let plain = json(&ws, &["explain"], "ArmRoot", &[]);
    let detail = json(&ws, &["explain"], "ArmRoot", &["--detail"]);
    for (doc, rows, names) in [
        (
            "digest",
            &digest["payload"]["entries"][0]["conditional"],
            true,
        ),
        (
            "explain",
            &plain["cards"][0]["effects"]["conditional"],
            false,
        ),
        (
            "explain --detail",
            &detail["cards"][0]["effects"]["conditional"],
            true,
        ),
    ] {
        let events: Vec<&Value> = rows
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["type"] == "EVENT_PUBLISH")
            .collect();
        assert_eq!(events.len(), 2, "{doc}: one row per crossing: {rows:#}");
        let crossings: std::collections::BTreeSet<String> =
            events.iter().map(|r| r["crossing"].to_string()).collect();
        assert_eq!(crossings.len(), 2, "{doc}: {crossings:?}");
        let mut counts = Vec::new();
        for r in &events {
            let cases = ["crossing", "dispatcher", "witness"]
                .iter()
                .filter(|k| r.get(**k).is_some())
                .count();
            assert_eq!(cases, 1, "{doc}: {r}");
            // `{publisher: count}`.
            let publishers = r["publishers"].as_object().unwrap();
            let sum: u64 = publishers.values().map(|n| n.as_u64().unwrap()).sum();
            assert_eq!(r["resourceCount"].as_u64(), Some(sum), "{doc}: {r}");
            assert_eq!(r.get("eventsByPublisher").is_some(), names, "{doc}: {r}");
            if names {
                let by = r["eventsByPublisher"].as_array().unwrap();
                assert_eq!(by.len(), publishers.len(), "{doc}: {r}");
                for b in by {
                    let p = b["publisher"].as_str().unwrap();
                    assert_eq!(
                        publishers.get(p).and_then(Value::as_u64),
                        b["events"].as_array().map(|e| e.len() as u64),
                        "{doc}: {r}"
                    );
                }
            }
            counts.push(sum);
        }
        counts.sort_unstable();
        assert_eq!(counts, [1, 2], "{doc}");
        if names {
            let listed: Vec<_> = members(rows).into_iter().filter(event).collect();
            assert_eq!(listed, legacy, "{doc}");
        }
    }
}

/// Review r1 F4: two rows of one `(type, resourceId)` (`ERROR_IMPLICIT`, no resource) get the
/// witness occurrences 0 and 1, in explain and in digest.
#[test]
fn witnesses_of_one_type_and_resource_count_their_occurrence() {
    let (_t, ws) = with_guard_and_events();
    let legacy = json(&ws, &["digest"], "ArmRoot", &["--schema", "2"]);
    let implicit = |w: &&Value| w["type"] == "ERROR_IMPLICIT" && w["resourceId"].is_null();
    let n = legacy["payload"]["entries"][0]["conditional"]
        .as_array()
        .unwrap()
        .iter()
        .filter(implicit)
        .count();
    assert_eq!(n, 2, "the precondition: two rows of one key: {legacy:#}");
    let explain = json(&ws, &["explain"], "ArmRoot", &["--detail"]);
    let digest = json(&ws, &["digest"], "ArmRoot", &["--detail"]);
    for (doc, list) in [
        (
            "explain",
            &explain["cards"][0]["effects"]["conditionalWitnesses"],
        ),
        (
            "digest",
            &digest["payload"]["entries"][0]["conditionalWitnesses"],
        ),
    ] {
        let mut occ: Vec<u64> = list
            .as_array()
            .unwrap()
            .iter()
            .filter(implicit)
            .map(|w| w["occurrence"].as_u64().unwrap())
            .collect();
        occ.sort_unstable();
        assert_eq!(occ, [0, 1], "{doc}: {list:#}");
    }
}

/// Review r1 F1 and F4: each digest's routine table and `pathTails` hold exactly what the
/// document names: the current schema with and without `--detail`, `--schema 4 --detail` and
/// `to_v4` of a `--detail` 5.1.0 document (which leave the witness list out, with the tails and
/// routines only it used). The fixture's `COMMIT` and `ERROR_IMPLICIT` witnesses share a tail of
/// two dependency hops that no other path has. `to_v4`'s table and tails equal `--schema 4
/// --detail`'s.
#[test]
fn digest_tables_hold_exactly_what_the_document_names() {
    let (_t, ws) = with_guard_and_events();
    let detail = json(&ws, &["digest"], "ArmRoot", &["--detail"]);
    // The precondition: the two witnesses' tails are one shared `pathTails` entry of 2+ hops.
    let p = &detail["payload"];
    let list = &p["entries"][0]["conditionalWitnesses"];
    let witnesses = list.as_array().unwrap();
    let tail_of = |ty: &str| -> Value {
        let w = witnesses
            .iter()
            .find(|w| w["type"] == ty && w["resourceId"].is_null() && w["occurrence"] == 0);
        w.unwrap_or_else(|| panic!("{ty}: {list:#}"))["tail"]["hops"].clone()
    };
    let tail = tail_of("COMMIT");
    assert_eq!(tail, tail_of("ERROR_IMPLICIT"), "{list:#}");
    let shared = tail
        .as_array()
        .unwrap()
        .iter()
        .find_map(Value::as_str)
        .unwrap_or_else(|| panic!("a shared tail: {tail}"));
    assert!(
        p["pathTails"][shared]
            .as_array()
            .is_some_and(|h| h.len() >= 2),
        "{shared}: {}",
        p["pathTails"]
    );

    let v4 = json(&ws, &["digest"], "ArmRoot", &["--schema", "4", "--detail"]);
    let rebuilt = al_sem::engine::l5::digest_v5::document_to_v4(detail.clone());
    for (what, doc) in [
        ("5.1.0", &json(&ws, &["digest"], "ArmRoot", &[])),
        ("5.1.0 --detail", &detail),
        ("--schema 4 --detail", &v4),
        ("to_v4 of 5.1.0 --detail", &rebuilt),
    ] {
        tables_hold(&doc["payload"], what);
    }
    for at in ["/payload/routines", "/payload/pathTails"] {
        assert_eq!(rebuilt.pointer(at), v4.pointer(at), "{at}");
    }
}

/// Review r2: a root that only another root's witness names by key stays in `to_v4`'s routine
/// table (entries name roots by `stableId`), as native `--schema 4` keeps every root. Two roots:
/// `ArmRoot`, and `SaveVia`, which only `ArmRoot`'s COMMIT and ERROR_IMPLICIT witnesses reach.
#[test]
fn to_v4_keeps_a_root_only_a_witness_named() {
    let (_t, ws) = with_guard_and_events();
    let digest = |more: &[&str]| -> Value {
        let mut args = vec!["digest", ws.as_str(), "--routine", "ArmRoot", "--routine"];
        args.extend(["SaveVia", "--format", "json", "--detail"]);
        args.extend(more);
        serde_json::from_str(&alsem(&args)).unwrap()
    };
    let detail = digest(&[]);
    let p = &detail["payload"];
    let roots: Vec<Value> = p["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["routine"]["stableId"].clone())
        .collect();
    assert_eq!(roots.len(), 2, "{p:#}");
    let key_of = |id: &Value| -> String {
        let table = p["routines"].as_object().unwrap();
        let hit = table.iter().find(|(_, r)| r["stableId"] == *id);
        hit.unwrap_or_else(|| panic!("{id} in {table:?}")).0.clone()
    };
    // The precondition: `SaveVia`'s key is named, and only by the witness list.
    let save_via = p["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["routine"].to_string().contains("SaveVia"))
        .unwrap_or_else(|| panic!("a SaveVia entry: {p:#}"));
    let key = key_of(&save_via["routine"]["stableId"]);
    let mut in_witnesses = std::collections::BTreeSet::new();
    let mut elsewhere = std::collections::BTreeSet::new();
    for e in p["entries"].as_array().unwrap() {
        for (k, x) in e.as_object().unwrap() {
            let out = if k == "conditionalWitnesses" {
                &mut in_witnesses
            } else {
                &mut elsewhere
            };
            strings(x, out);
        }
    }
    for (k, x) in p.as_object().unwrap() {
        if !matches!(k.as_str(), "routines" | "entries" | "pathTails") {
            strings(x, &mut elsewhere);
        }
    }
    let mut tails = std::collections::BTreeSet::new();
    strings(&p["pathTails"], &mut tails);
    assert!(
        in_witnesses.contains(&key) || tails.contains(&key),
        "{key}: {p:#}"
    );
    assert!(
        !elsewhere.contains(&key),
        "{key} is named outside the witnesses"
    );

    let rebuilt = al_sem::engine::l5::digest_v5::document_to_v4(detail.clone());
    let v4 = digest(&["--schema", "4"]);
    for r in &roots {
        let kept = rebuilt["payload"]["routines"]
            .as_object()
            .unwrap()
            .values()
            .any(|x| x["stableId"] == *r);
        assert!(kept, "to_v4 dropped the root {r}");
    }
    tables_hold(&rebuilt["payload"], "to_v4, two roots");
    for at in ["/payload/routines", "/payload/pathTails"] {
        assert_eq!(rebuilt.pointer(at), v4.pointer(at), "{at}");
    }
}
// ---------------------------------------------------------------------------
// explain and digest: one card
// ---------------------------------------------------------------------------

/// explain is a one-shot run with no detector, so this also pins that its plan composes the
/// rows it reads (`Plan::composes_derived`): without them the command panics.
#[test]
fn explain_and_digest_never_deny_what_an_arm_may_do() {
    let (_t, ws) = edited(&[]);
    for cmd in ["explain", "digest"] {
        let t = human(&ws, &[cmd], "ArmRoot");
        let answer = line(&t, "answer:");
        assert!(
            answer.starts_with(&format!("answer: writes: {ONLY} (")),
            "{answer}"
        );
        assert!(answer.ends_with("), up to 1 table"), "{answer}");
        let effects = line(&t, "transaction, UI and errors:");
        assert!(effects.contains(&format!("commits: {ONLY}")), "{effects}");
        assert!(effects.contains(&format!("errors {ONLY}")), "{effects}");
        let other = line(&t, "other effects:");
        assert!(other.contains(&format!("HTTP {ONLY}")), "{other}");
        for absent in [NO, "none observed", "effects: none"] {
            assert!(!t.contains(absent), "{cmd}: {absent:?}: {t}");
        }
        // The class and one witness, once.
        let class = line(&t, &format!("{ONLY} ("));
        assert!(
            class.ends_with("): writes up to 1 table, reads up to 1 table, commits, HTTP, errors"),
            "{class}"
        );
        assert!(class.contains("Workflow Response Handling"), "{class}");
        // Every arm fact here is workspace code: by default the rows are named by table and
        // place on one line, only the witness with its path; `--detail` names each row with
        // its path (presentation 3.2), one `[configured]` per crossed row.
        assert_eq!(t.matches("→ [configured] ").count(), 1, "{t}");
        let folded = line(&t, "in workspace code: ");
        assert!(
            folded.ends_with("(--detail prints their paths)"),
            "{folded}"
        );
        assert!(folded.contains("DB_READ WF Side Log ("), "{folded}");
        let detail = alsem(&[
            cmd,
            &ws,
            "--routine",
            "ArmRoot",
            "--format",
            "human",
            "--detail",
        ]);
        assert_eq!(
            detail.matches("→ [configured] ").count(),
            crossed_rows(&ws, "ArmRoot"),
            "{detail}"
        );
        assert!(!detail.contains("in workspace code: "), "{detail}");

        // The write is there by code: the answer names it and adds nothing.
        let t = human(&ws, &[cmd], "BothRoot");
        let answer = line(&t, "answer:");
        assert!(answer.contains("may write 1 table"), "{answer}");
        assert!(!answer.contains(ONLY), "{answer}");
        let effects = line(&t, "transaction, UI and errors:");
        assert!(effects.contains(&format!("commits: {ONLY}")), "{effects}");
        assert!(effects.contains("errors at 1 place"), "{effects}");

        // No arm: no word of one.
        let t = human(&ws, &[cmd], "Work");
        assert!(!t.contains("configured"), "{t}");
        assert!(line(&t, "answer:").contains("may write 1 table"), "{t}");
        assert!(t.contains(&format!("commits: {NO}")), "{t}");
        let t = human(&ws, &[cmd], "PostCode");
        assert!(!t.contains("configured"), "{t}");
        assert_eq!(line(&t, "answer:"), format!("answer: writes: {NO}"));
        assert!(
            t.contains(&format!("commits: {NO}; UI and errors: none observed")),
            "{t}"
        );
    }
}

#[test]
fn the_documents_list_an_arms_effects_apart() {
    let (_t, ws) = edited(&[]);
    // (the effects row's list, the totals).
    let card = |cmd: &str, routine: &str| -> (Value, Value) {
        let doc = json(&ws, &[cmd], routine, &[]);
        let (list, totals) = if cmd == "explain" {
            let c = &doc["cards"][0];
            (&c["effects"]["conditional"], &c["summary"])
        } else {
            let e = &doc["payload"]["entries"][0];
            (&e["conditional"], &e["summary"])
        };
        assert!(totals["commits"].is_object(), "{cmd}: {doc}");
        (list.clone(), totals.clone())
    };
    for cmd in ["explain", "digest"] {
        let (list, totals) = card(cmd, "ArmRoot");
        let t = types(&list);
        for ty in ["COMMIT", "DB_INSERT", "DB_READ", "HTTP"] {
            assert!(t.contains(&ty), "{cmd} {ty}: {t:?}");
        }
        // Presentation (V3-2, V3-5): one witness case per row, a crossing named in the
        // document's crossings with `through`; the arms' facts are workspace code, so every
        // row carries its path, and no row its `configuredHop`. Digest: the 3.x document, whose
        // entry holds its crossings whole.
        let (list, crossings) = if cmd == "explain" {
            let doc = json(&ws, &[cmd], "ArmRoot", &[]);
            assert_eq!(doc["schema"], "al-sem.explain/5");
            let c = &doc["cards"][0]["effects"];
            let crossings = c["crossings"].as_array().unwrap().iter();
            // Review r1 F2: a configured call's id space is its own (`cf:`), never a code
            // crossing's `cs:`.
            for x in crossings.clone() {
                let configured = x["through"] == "configured-dispatch";
                let key = x["key"].as_str().unwrap_or("");
                assert_eq!(key.starts_with("cf:"), configured, "{x}");
            }
            (
                c["conditional"].clone(),
                crossings
                    .map(|c| (c["key"].clone(), c["through"].clone()))
                    .collect::<Vec<_>>(),
            )
        } else {
            let doc = json(&ws, &[cmd], "ArmRoot", &["--schema", "3"]);
            let e = &doc["payload"]["entries"][0];
            let crossings = e["crossings"].as_object().unwrap().iter();
            for (_, x) in crossings.clone() {
                let configured = x["through"] == "configured-dispatch";
                let id = x["id"].as_str().unwrap_or("");
                assert_eq!(id.starts_with("cf:"), configured, "{x}");
            }
            (
                e["conditional"].clone(),
                crossings
                    .map(|(k, c)| (Value::from(k.as_str()), c["through"].clone()))
                    .collect(),
            )
        };
        for row in list.as_array().unwrap() {
            let cases = ["crossing", "dispatcher", "witness"]
                .iter()
                .filter(|k| row.get(**k).is_some())
                .count();
            assert_eq!(cases, 1, "{cmd}: {row}");
            // explain names each row with its path; the digest by its place only.
            if cmd == "digest" {
                assert!(row.get("path").is_none(), "{cmd}: {row}");
                assert!(row["evidence"]["file"].is_string(), "{cmd}: {row}");
            } else {
                assert!(row["path"]["hops"].is_array(), "{cmd}: {row}");
            }
            assert!(row.get("configuredHop").is_none(), "{cmd}: {row}");
            if let Some(key) = row.get("crossing") {
                assert!(
                    crossings
                        .iter()
                        .any(|(k, t)| k == key && t == "configured-dispatch"),
                    "{cmd}: {key} in {crossings:?}"
                );
            }
        }
        // The code counts stay code counts; the totals say the rest, and no "none".
        assert_eq!(totals["mayWriteTables"]["count"], 0, "{cmd}: {totals}");
        assert_eq!(totals["commits"]["answer"], "no observed", "{cmd}");
        let c = &totals["conditional"];
        assert_eq!(c["through"], "configured-dispatch", "{cmd}: {c}");
        assert_eq!(c["writeTables"], 1, "{cmd}: {c}");
        assert_eq!(c["readTables"], 1, "{cmd}: {c}");
        assert_eq!(c["commits"], true, "{cmd}: {c}");

        let (list, totals) = card(cmd, "BothRoot");
        assert!(!types(&list).contains(&"DB_INSERT"), "{cmd}: {list}");
        assert!(types(&list).contains(&"COMMIT"), "{cmd}: {list}");
        assert_eq!(totals["mayWriteTables"]["count"], 1, "{cmd}: {totals}");
        assert_eq!(totals["conditional"]["writeTables"], Value::Null, "{cmd}");

        for routine in ["Work", "PostCode"] {
            let (list, totals) = card(cmd, routine);
            assert_eq!(list, Value::Null, "{cmd} {routine}");
            assert_eq!(totals["conditional"], Value::Null, "{cmd} {routine}");
            assert_eq!(totals["commits"]["answer"], "none", "{cmd} {routine}");
        }
    }
}

/// A 5.x document read back through `to_v4` says 4.x and carries `conditional`, equal to the
/// `--schema 4` document's.
#[test]
fn a_rebuilt_v4_document_carries_the_conditional_rows() {
    let (_t, ws) = edited(&[]);
    let digest = json(&ws, &["digest"], "ArmRoot", &[]);
    assert_eq!(digest["schemaVersion"], "5.5.0");
    let rebuilt = al_sem::engine::l5::digest_v5::document_to_v4(digest);
    let v4 = json(&ws, &["digest"], "ArmRoot", &["--schema", "4"]);
    let query = json(&ws, &["query", "effects"], "ArmRoot", &[]);
    assert_eq!(query["schemaVersion"], "5.3.0");
    let query_rebuilt = al_sem::engine::l4::query_v5::document_to_v4(query);
    let query_v4 = json(&ws, &["query", "effects"], "ArmRoot", &["--schema", "4"]);
    for (a, b, at, version) in [
        (&rebuilt, &v4, "/payload/entries/0/conditional", "4.6.0"),
        (&query_rebuilt, &query_v4, "/payload/conditional", "4.4.0"),
    ] {
        assert_eq!(a["schemaVersion"], version);
        assert_eq!(b["schemaVersion"], version);
        let rows = a.pointer(at).unwrap_or_else(|| panic!("{at}: {a}"));
        assert!(!rows.as_array().unwrap().is_empty(), "{at}");
        assert_eq!(Some(rows), b.pointer(at), "{at}");
    }
    // Presentation (V3-2): the configured crossing round-trips through 5.x, 4.x and 3.x.
    for at in ["/payload/entries/0/crossings", "/payload/crossings"] {
        assert!(v4.pointer(at).is_some(), "{at}: {v4}");
        assert_eq!(rebuilt.pointer(at), v4.pointer(at), "{at}");
    }
    let v3 = json(&ws, &["digest"], "ArmRoot", &["--schema", "3"]);
    let back = al_sem::engine::l5::digest_v4::document_to_v3(v4);
    for at in [
        "/payload/entries/0/crossings",
        "/payload/entries/0/conditional",
    ] {
        assert!(v3.pointer(at).is_some(), "{at}: {v3}");
        assert_eq!(back.pointer(at), v3.pointer(at), "{at}");
    }
}

/// `--include-reads` lists the code's read as an effect and the arm's only as conditional.
#[test]
fn digest_include_reads_keeps_an_arms_read_apart() {
    let (_t, ws) = edited(&[]);
    let doc = json(
        &ws,
        &["digest"],
        "ArmRoot",
        &["--include-reads", "--schema", "3"],
    );
    let e = &doc["payload"]["entries"][0];
    let reads = |rows: &Value, id: fn(&Value) -> &Value| -> Vec<String> {
        rows.as_array()
            .unwrap()
            .iter()
            .filter(|r| r["type"] == "DB_READ")
            .map(|r| id(r).as_str().unwrap().to_string())
            .collect()
    };
    let code = reads(&e["effects"], |r| &r["detail"]["resourceDisplay"]);
    assert_eq!(code, ["Workflow Response"], "{e:#}");
    let arm = reads(&e["conditional"], |r| &r["resourceDisplay"]);
    assert_eq!(arm, ["WF Side Log"], "{e:#}");
}

/// The short answer of the summary an MCP client reads beside the file.
#[test]
fn the_digest_summary_says_what_an_arm_may_do() {
    let (_t, ws) = edited(&[]);
    let mut s = crate::mcp_server::Server::ready(std::path::Path::new(&ws), None);
    let result = s.call(
        1,
        "alsem_digest",
        serde_json::json!({"routines": ["ArmRoot", "Work"], "deterministic": true}),
    );
    let env = crate::mcp_server::envelope(&result);
    let listed = env["summary"]["routines"].as_array().unwrap();
    let of = |name: &str| -> &str {
        let row = listed
            .iter()
            .find(|r| r["selector"].as_str().unwrap().ends_with(name));
        row.unwrap_or_else(|| panic!("{name}: {env}"))["answer"]
            .as_str()
            .unwrap()
    };
    let arm = of("::ArmRoot");
    assert!(arm.starts_with(&format!("up to 1 table {ONLY}; commits: {ONLY}; ")));
    assert!(arm.contains(&format!("HTTP, errors {ONLY}")), "{arm}");
    assert!(!arm.contains(NO) && !arm.contains("none"), "{arm}");
    let code = of("::Work");
    assert!(!code.contains("configured"), "{code}");
    assert!(code.contains(&format!("commits: {NO}")), "{code}");
    assert!(s.finish().success());
}

// ---------------------------------------------------------------------------
// query effects
// ---------------------------------------------------------------------------

#[test]
fn query_effects_never_denies_what_an_arm_may_do() {
    let (_t, ws) = edited(&[]);
    let effects = ["query", "effects"];
    let t = human(&ws, &effects, "ArmRoot");
    // By code one `Get`; in the arm one `Insert` and one `FindFirst`.
    let answer = line(&t, "answer:");
    assert!(
        answer.starts_with(&format!("answer: 1 operation; up to 2 more {ONLY}")),
        "{answer}"
    );
    let writes = line(&t, "writes:");
    assert!(writes.contains(ONLY), "{writes}");
    assert!(writes.contains("up to 1 table"), "{writes}");
    assert!(!writes.contains("none observed"), "{writes}");
    assert!(t.contains(&format!("reads: up to 1 operation more {ONLY}")));
    // No lock anywhere: that absence stands.
    assert!(line(&t, "locks:").contains("none observed"), "{t}");
    // Explain's section, verbatim: the workspace-code rows folded, each with its path under
    // `--all`.
    assert_eq!(t.matches("→ [configured] ").count(), 1, "{t}");
    assert!(t.contains("in workspace code: "), "{t}");
    let all = alsem(&[
        "query",
        "effects",
        &ws,
        "--routine",
        "ArmRoot",
        "--format",
        "human",
        "--all",
    ]);
    assert_eq!(
        all.matches("→ [configured] ").count(),
        crossed_rows(&ws, "ArmRoot"),
        "{all}"
    );

    // The dispatcher of a workspace: its arm's insert is the one `BothRoot` runs by code.
    let t = human(&ws, &effects, "BothRoot");
    assert!(line(&t, "answer:").starts_with(&format!("answer: 2 operations; up to 1 more {ONLY}")));
    let t = human(&ws, &effects, "Work");
    assert!(!t.contains("configured"), "{t}");
    assert!(line(&t, "answer:").starts_with("answer: 1 operation (writes"));
    let t = human(&ws, &effects, "PostCode");
    assert!(!t.contains("configured"), "{t}");
    assert!(line(&t, "answer:").starts_with("answer: 0 operations (writes"));
    assert!(line(&t, "writes:").contains("may persist: none observed"));

    let count = |routine: &str| -> Value {
        json(&ws, &effects, routine, &[])["payload"]["summary"]["conditional"]["operations"].clone()
    };
    assert_eq!(count("ArmRoot"), 2);
    assert_eq!(count("BothRoot"), 1);
    assert_eq!(count("Work"), Value::Null);
}

// ---------------------------------------------------------------------------
// prove
// ---------------------------------------------------------------------------

#[test]
fn prove_names_the_configured_dispatch_as_the_reason() {
    let (_t, ws) = edited(&[]);
    let prove = |routine: &str, question: &str| -> String {
        alsem(&["prove", &ws, routine, question, "--format", "human"])
    };
    for (routine, question) in [
        ("ArmRoot", "may-commit"),
        ("ArmRoot", "writes-table:WF Deep Log"),
        ("BothRoot", "may-commit"),
    ] {
        let t = prove(routine, question);
        assert!(
            line(&t, "answer:").starts_with("answer: unknown — blocked by: configured dispatch 1"),
            "{t}"
        );
        assert!(
            t.contains(
                "only through a configured dispatch (Workflow Response Handling::ExecuteResponse)"
            ),
            "{t}"
        );
    }
    for (routine, question, answer) in [
        ("BothRoot", "writes-table:WF Deep Log", "answer: yes"),
        ("Work", "writes-table:WF Deep Log", "answer: yes"),
        ("Work", "may-commit", "answer: no"),
        ("PostCode", "may-commit", "answer: no"),
    ] {
        let t = prove(routine, question);
        assert!(line(&t, "answer:").starts_with(answer), "{t}");
        assert!(!t.contains("configured"), "{t}");
    }
}

/// An error a trap holds on every code route, that the dispatcher's arm lets out, is named as
/// such, never as "caught on every route", also when code raises another error of its type (the
/// type is then no conditional row). `TrapRoot` raises `own error` itself, `held error` only
/// inside a try call, and `arm error` inside a try call by code but openly through the arm.
///
/// Discrimination (2026-12-22): `escapes_by_arm` never set in `literal_reach_entries` fails the
/// explain, digest and unfiltered prove asserts; never set in `compute_slice`, the filtered one.
#[test]
fn an_error_only_an_arm_lets_out_is_not_caught_on_every_route() {
    let (_t, ws) = edited(&[
        (
            "        Deep.Work();\n        Deep.CommitIt();\n",
            "        Deep.Work();\n        Deep.CommitIt();\n        Deep.ArmError();\n",
        ),
        (
            "    procedure CommitIt()\n",
            "    procedure ArmError()\n    begin\n        Error('arm error');\n    end;\n\n    procedure HeldError()\n    begin\n        Error('held error');\n    end;\n\n    [TryFunction]\n    procedure TryBoth()\n    begin\n        ArmError();\n        HeldError();\n    end;\n\n    procedure CommitIt()\n",
        ),
        (
            "    procedure LoopArm()\n",
            "    procedure TrapRoot()\n    var\n        Deep: Codeunit \"WF Deep\";\n        Handling: Codeunit \"Workflow Response Handling\";\n        StepInstance: Record \"Workflow Step Instance\";\n        V: Variant;\n    begin\n        if Deep.TryBoth() then\n            Handling.ExecuteResponse(V, StepInstance, V);\n        Error('own error');\n    end;\n\n    procedure LoopArm()\n",
        ),
    ]);
    let text = std::fs::read_to_string(std::path::Path::new(&ws).join("src/Workflow.al")).unwrap();
    let at = |error: &str| {
        let i = text.lines().position(|l| l.contains(error)).unwrap();
        format!("Workflow.al:{}", i + 1)
    };
    let (arm, held) = (at("Error('arm error')"), at("Error('held error')"));

    for cmd in ["explain", "digest"] {
        let t = human(&ws, &[cmd], "TrapRoot");
        let l = line(
            &t,
            "errors that may leave only through a configured workflow",
        );
        assert!(l.contains("(code holds them): 1 place: "), "{l}");
        assert!(l.contains(&arm) && !l.contains(&held), "{l}");
        let l = line(&t, "errors caught on every route by a trap");
        assert!(l.contains(&held) && !l.contains(&arm), "{l}");
    }
    // Asked for one message, and for all of them.
    let prove = |more: &[&str]| {
        let mut args = vec![
            "prove",
            &ws,
            "TrapRoot",
            "throws-error",
            "--format",
            "human",
        ];
        args.extend(more);
        alsem(&args)
    };
    for t in [prove(&[]), prove(&["--match", "error"])] {
        let l = line(
            &t,
            "may escape only through a configured workflow: 1 error site",
        );
        assert!(l.contains(&arm), "{l}");
        let l = line(&t, "caught on every route by a trap: 1 error site");
        assert!(l.contains(&held), "{l}");
    }
}

/// ENG-1134: a procedure that collects errors and leads to the trap over the dispatcher's arm alone is
/// named, also where the routine asked about runs the dispatcher itself.
#[test]
fn a_collector_only_the_arm_leads_down_from_is_named() {
    let (_t, ws) = edited(&[
        (
            "        Deep.Work();\n        Deep.CommitIt();\n",
            "        Deep.Work();\n        Deep.CommitIt();\n        Deep.Held(ErrorInfo.Create('x', true));\n",
        ),
        (
            "    procedure CommitIt()\n",
            "    procedure Held(Info: ErrorInfo)\n    var\n        Handling: Codeunit \"Workflow Response Handling\";\n        StepInstance: Record \"Workflow Step Instance\";\n        V: Variant;\n    begin\n        if TryRaise(Info) then\n            Handling.ExecuteResponse(V, StepInstance, V);\n    end;\n\n    [TryFunction]\n    local procedure TryRaise(Info: ErrorInfo)\n    begin\n        Error(Info);\n    end;\n\n    procedure CommitIt()\n",
        ),
        (
            "    procedure LoopArm()\n",
            "    [ErrorBehavior(ErrorBehavior::Collect)]\n    procedure Collects()\n    var\n        Handling: Codeunit \"Workflow Response Handling\";\n        StepInstance: Record \"Workflow Step Instance\";\n        V: Variant;\n    begin\n        Handling.ExecuteResponse(V, StepInstance, V);\n    end;\n\n    procedure LoopArm()\n",
        ),
    ]);
    let prove = |more: &[&str]| {
        let mut args = vec!["prove", &ws, "Held", "throws-error", "--format", "human"];
        args.extend(more);
        alsem(&args)
    };
    for t in [
        human(&ws, &["explain"], "Held"),
        human(&ws, &["digest"], "Held"),
        prove(&[]),
        prove(&["--op", "Error"]),
    ] {
        assert!(t.contains("Collects ("), "{t}");
        assert!(t.contains("above it collects errors"), "{t}");
        assert!(t.contains("held on every route by a trap"), "{t}");
        assert!(!t.contains("does not follow"), "{t}");
    }
}

// ---------------------------------------------------------------------------
// The places of an effect the code has elsewhere
// ---------------------------------------------------------------------------

/// `TwoPlaces` inserts into "WF Deep Log" and "WF Lib Log" itself, reads "WF Side Log" through
/// `Look` (as the arm does) and calls `Guarded(false)`, whose insert needs `true`; `arm` is what
/// the arm calls besides `Work`, `CommitIt`, `Send` and `Look`.
fn two_places(arm: &str) -> (tempfile::TempDir, String) {
    let arm = format!("        Deep.Work();\n        Deep.CommitIt();\n{arm}");
    let (t, ws) = edited(&[
        (
            "    local procedure PostIt(var Variant: Variant)\n    var\n",
            "    local procedure PostIt(var Variant: Variant)\n    var\n        Lib: Codeunit \"WF Lib\";\n",
        ),
        ("        Deep.Work();\n        Deep.CommitIt();\n", &arm),
        (
            "    procedure CommitIt()\n",
            "    procedure Guarded(Do: Boolean)\n    var\n        DeepLog: Record \"WF Deep Log\";\n    begin\n        if Do then\n            DeepLog.Insert(true);\n    end;\n\n    procedure CommitIt()\n",
        ),
        (
            "    procedure LoopArm()\n",
            "    procedure TwoPlaces()\n    var\n        DeepLog: Record \"WF Deep Log\";\n        LibLog: Record \"WF Lib Log\";\n        Deep: Codeunit \"WF Deep\";\n        Handling: Codeunit \"Workflow Response Handling\";\n        StepInstance: Record \"Workflow Step Instance\";\n        V: Variant;\n    begin\n        DeepLog.Insert();\n        LibLog.Insert();\n        Deep.Look();\n        Deep.Guarded(false);\n        Handling.ExecuteResponse(V, StepInstance, V);\n    end;\n\n    procedure LoopArm()\n",
        ),
    ]);
    let lib = t.path().join("lib/src/Lib.al");
    let text = std::fs::read_to_string(&lib).unwrap();
    let insert = "        LibLog.Insert();\n";
    assert_eq!(text.matches(insert).count(), 1);
    let with_error = format!("{insert}        Error('lib error');\n");
    std::fs::write(&lib, text.replacen(insert, &with_error, 1)).unwrap();
    (t, ws)
}

/// The lines (1-based) of `text` that hold `what`.
fn lines_of(ws: &str, what: &str) -> Vec<usize> {
    let text = std::fs::read_to_string(std::path::Path::new(ws).join("src/Workflow.al")).unwrap();
    text.lines()
        .enumerate()
        .filter(|(_, l)| l.contains(what))
        .map(|(i, _)| i + 1)
        .collect()
}

/// A place only the arm runs, of a write the code does elsewhere, is named in workspace code
/// and counted in a dependency; one the code runs too stays the code's.
#[test]
fn places_only_an_arm_runs_are_named_or_counted_beside_the_codes_own() {
    let (_t, ws) = two_places("        Deep.Guarded(true);\n        Lib.Store();\n");
    // `Work`'s insert is the first in the file, the root's own the second.
    let work = lines_of(&ws, "DeepLog.Insert();")[0];
    let guarded = lines_of(&ws, "DeepLog.Insert(true);")[0];

    let doc = json(&ws, &["explain"], "TwoPlaces", &["--detail"]);
    let places = &doc["cards"][0]["effects"]["conditionalPlaces"];
    let rows = places["effects"]
        .as_array()
        .unwrap_or_else(|| panic!("{doc}"));
    let of = |table: &str| -> Vec<&Value> {
        rows.iter()
            .filter(|r| r["type"] == "DB_INSERT" && r["resourceDisplay"] == table)
            .collect()
    };
    let deep = of("WF Deep Log");
    assert_eq!(deep.len(), 1, "{places}");
    let at: Vec<u64> = deep[0]["places"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["line"].as_u64().unwrap())
        .collect();
    assert_eq!(at, [work as u64, guarded as u64], "{places}");
    let lib = of("WF Lib Log");
    assert_eq!(lib.len(), 1, "{places}");
    assert_eq!(lib[0]["placesInOtherAppsNotListed"], 1, "{places}");
    assert_eq!(lib[0].get("places"), None, "{places}");
    // Both routes read it at the one place: the code's.
    assert!(!places.to_string().contains("WF Side Log"), "{places}");

    for cmd in ["explain", "digest"] {
        let t = human(&ws, &[cmd], "TwoPlaces");
        let l = line(&t, "places only a configured workflow runs:");
        assert!(l.contains("in workspace code"), "{l}");
        assert!(l.contains("in other apps (not listed)"), "{l}");
    }

    let prove = |more: &[&str]| {
        let mut args = vec!["prove", &ws, "TwoPlaces"];
        args.extend(more);
        args.extend(["--format", "human"]);
        alsem(&args)
    };
    // `yes` by the root's own insert: the arm's places are said beside it.
    let t = prove(&["writes-table:WF Lib Log"]);
    assert!(line(&t, "answer:").starts_with("answer: yes"), "{t}");
    let l = line(&t, "places only a configured workflow runs:");
    assert!(
        l.ends_with(" WF Lib Log: 1 in other apps (not listed)"),
        "{l}"
    );
    let t = prove(&["writes-table:WF Deep Log"]);
    assert!(line(&t, "answer:").starts_with("answer: yes"), "{t}");
    // One effect: on the heading's own line, its file named once.
    let l = line(
        &t,
        "places only a configured workflow runs: DB_INSERT WF Deep Log:",
    );
    assert!(
        l.ends_with(&format!("Workflow.al:{work}, :{guarded}")),
        "{l}"
    );
    // A filter only the dependency's place matches is not answered as if there were none.
    let t = prove(&["throws-error", "--match", "lib error"]);
    assert!(
        line(&t, "answer:").starts_with("answer: unknown — blocked by: configured dispatch"),
        "{t}"
    );
    let l = line(&t, &format!("also {ONLY}:"));
    assert!(l.contains("1 place in other apps, not listed"), "{l}");

    // A routine that calls no dispatcher says nothing of one.
    let doc = json(&ws, &["explain"], "Work", &["--detail"]);
    assert!(!doc.to_string().contains("conditionalPlaces"), "{doc}");
    assert!(!human(&ws, &["explain"], "Work").contains("configured workflow"));
}

/// ENG-1331: an HTTP call only the arm makes (`Send`) is named without `--detail` too, also when code
/// makes another one (`Lib.Fetch`). When code makes none (`ArmRoot`), the arm's two are both named.
/// A call that code doesn't run as long as no other app changes a value (`SendIf`), but the arm does:
/// the text denies it for code only. DISCRIMINATION: with `list` alone in `place_lines`'s `named`, no
/// line starts with "HTTP:".
#[test]
fn an_http_call_only_an_arm_makes_is_named_beside_the_codes_own() {
    let (_t, ws) = two_places("        Deep.SendIf(true);\n");
    let al = std::path::Path::new(&ws).join("src/Workflow.al");
    let mut text = std::fs::read_to_string(&al).unwrap();
    for (from, more) in [
        (
            "        LibLog: Record \"WF Lib Log\";\n",
            "        Lib: Codeunit \"WF Lib\";\n",
        ),
        (
            "        Deep.Guarded(false);\n",
            "        Lib.Fetch();\n        Deep.MaybeSend();\n",
        ),
        (
            "codeunit 52909 \"WF Deep\"\n{\n",
            "    procedure MaybeSend()\n    var\n        Go: Boolean;\n    begin\n        Go := false;\n        OnMaybeSend(Go);\n        SendIf(Go);\n    end;\n\n    procedure SendIf(Go: Boolean)\n    var\n        Client: HttpClient;\n        Response: HttpResponseMessage;\n    begin\n        if Go then\n            Client.Put('https://example.org', Response.Content, Response);\n    end;\n\n    [IntegrationEvent(false, false)]\n    local procedure OnMaybeSend(var Go: Boolean)\n    begin\n    end;\n\n",
        ),
    ] {
        assert_eq!(text.matches(from).count(), 1, "{from}");
        text = text.replacen(from, &format!("{from}{more}"), 1);
    }
    std::fs::write(&al, text).unwrap();
    let (get, put) = (lines_of(&ws, "Client.Get("), lines_of(&ws, "Client.Put("));
    assert_eq!((get.len(), put.len()), (1, 1));
    let names = |l: &str, n: usize| {
        l.split(|c: char| !c.is_ascii_digit())
            .any(|d| d == n.to_string())
    };
    for cmd in ["explain", "digest"] {
        let t = human(&ws, &[cmd], "TwoPlaces");
        assert!(t.contains("HTTP at 1 place"), "code's own: {t}");
        let l = line(&t, "HTTP:");
        assert!(names(&l, get[0]) && !names(&l, put[0]), "{cmd}: {l}");
        assert!(l.ends_with("1 more possible (not decided)"), "{cmd}: {l}");
        let l = line(&t, "code doesn't run an HTTP call at");
        assert!(names(&l, put[0]), "{cmd}: {l}");
        let t = human(&ws, &[cmd], "ArmRoot");
        let l = line(&t, "HTTP:");
        assert!(names(&l, get[0]) && names(&l, put[0]), "{cmd}: {l}");
    }
}

/// "No route runs it" is said of an operation the literal arguments rule out only when no arm
/// runs it either.
#[test]
fn query_effects_rules_out_no_operation_an_arm_runs() {
    let judged = |arm: &str| {
        let (_t, ws) = two_places(arm);
        // A delete, which nothing else here does: a write the code also does elsewhere is
        // not judged.
        let file = std::path::Path::new(&ws).join("src/Workflow.al");
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(text.matches("DeepLog.Insert(true);").count(), 1);
        let text = text.replace("DeepLog.Insert(true);", "DeepLog.Delete();");
        std::fs::write(&file, text).unwrap();
        let doc = json(&ws, &["query", "effects"], "TwoPlaces", &[]);
        let routes = doc["payload"]["summary"]["literalRoutes"].clone();
        let all = alsem(&[
            "query",
            "effects",
            &ws,
            "--routine",
            "TwoPlaces",
            "--format",
            "human",
            "--all",
        ]);
        (routes, all)
    };
    let (routes, t) = judged("        Deep.Guarded(true);\n");
    assert_eq!(routes["onlyConfiguredDispatch"], 1, "{routes}");
    assert!(
        t.contains("[no code route runs it; a configured workflow may]"),
        "{t}"
    );
    assert!(
        !t.contains("[ruled out by literal arguments: no known route runs it]"),
        "{t}"
    );
    let (routes, t) = judged("");
    assert_eq!(routes.get("onlyConfiguredDispatch"), None, "{routes}");
    assert!(
        t.contains("[ruled out by literal arguments: no known route runs it]"),
        "{t}"
    );
}

/// A filtered `prove` counts a site as one "the literal arguments never run" only when no arm
/// runs it either.
///
/// Break: count the code walk's alone -> 1 with the arm.
#[test]
fn a_filtered_prove_rules_out_no_site_an_arm_runs() {
    for (arm, ruled_out) in [("        Deep.Guarded(true);\n", 0), ("", 1)] {
        let (_t, ws) = two_places(arm);
        let args = |format| {
            let q = "writes-table:WF Deep Log";
            [
                "prove",
                &ws,
                "TwoPlaces",
                q,
                "--op",
                "Insert",
                "--format",
                format,
            ]
        };
        let doc: Value = serde_json::from_str(&alsem(&args("json"))).unwrap();
        assert_eq!(doc["payload"]["slice"]["literalDead"], ruled_out, "{doc}");
        let t = alsem(&args("human"));
        assert_eq!(
            t.contains("the literal arguments never run"),
            ruled_out == 1,
            "{t}"
        );
    }
}

/// `MaybePlace` runs `Deep.Remove` by code only if a subscriber that is not loaded sets the flag;
/// an arm runs it too. Whether code reaches the delete is not decided, so nothing says that only
/// the workflow does.
///
/// Breaks: `arm_places` keeps such a place as the arm's own -> `query` says "no code route";
/// `prove_slice::arm_sites` without the open-world search -> "only through".
#[test]
fn a_place_code_may_reach_is_not_said_to_be_the_workflows_alone() {
    let (_t, ws) = edited(&[
        (
            "        Deep.Work();\n        Deep.CommitIt();\n",
            "        Deep.Work();\n        Deep.Remove();\n        Deep.CommitIt();\n",
        ),
        (
            "    procedure CommitIt()\n",
            "    procedure Remove()\n    var\n        DeepLog: Record \"WF Deep Log\";\n    begin\n        DeepLog.Delete();\n    end;\n\n    procedure CommitIt()\n",
        ),
        (
            "    procedure LoopArm()\n",
            "    procedure MaybePlace()\n    var\n        RunIt: Boolean;\n        Deep: Codeunit \"WF Deep\";\n        Handling: Codeunit \"Workflow Response Handling\";\n        StepInstance: Record \"Workflow Step Instance\";\n        V: Variant;\n    begin\n        RunIt := false;\n        OnChoose(RunIt);\n        if RunIt then\n            Deep.Remove();\n        Handling.ExecuteResponse(V, StepInstance, V);\n    end;\n\n    [IntegrationEvent(false, false)]\n    local procedure OnChoose(var RunIt: Boolean)\n    begin\n    end;\n\n    procedure LoopArm()\n",
        ),
    ]);
    // The precondition: the places walk itself does not decide it.
    let doc = json(&ws, &["explain"], "MaybePlace", &["--detail"]);
    let places = &doc["cards"][0]["effects"]["conditionalPlaces"];
    assert_eq!(places["placesNotDecided"], 1, "{doc}");

    let at = lines_of(&ws, "DeepLog.Delete();")[0];
    let q = "writes-table:WF Deep Log";
    let args = |format| {
        [
            "prove",
            &ws,
            "MaybePlace",
            q,
            "--op",
            "Delete",
            "--format",
            format,
        ]
    };
    let t = alsem(&args("human"));
    assert!(!t.contains(&format!("also {ONLY}")), "{t}");
    let l = line(&t, "also through a configured workflow");
    assert!(l.contains("(not decided)"), "{l}");
    assert!(l.ends_with(&format!("Workflow.al:{at}")), "{l}");
    let doc: Value = serde_json::from_str(&alsem(&args("json"))).unwrap();
    let sites = &doc["payload"]["slice"]["armSites"];
    assert_eq!(sites["places"], serde_json::json!([]), "{sites}");
    let maybe = &sites["codeNotDecided"]["places"];
    assert_eq!(maybe[0]["line"], at, "{sites}");
    assert_eq!(maybe[0]["file"], "ws:src/Workflow.al", "{sites}");

    let doc = json(&ws, &["query", "effects"], "MaybePlace", &[]);
    let routes = &doc["payload"]["summary"]["literalRoutes"];
    assert_eq!(routes.get("onlyConfiguredDispatch"), None, "{routes}");
    let t = alsem(&[
        "query",
        "effects",
        &ws,
        "--routine",
        "MaybePlace",
        "--format",
        "human",
        "--all",
    ]);
    assert!(!t.contains("no code route runs it"), "{t}");
    assert!(
        !t.contains("[ruled out by literal arguments: no known route runs it]"),
        "{t}"
    );
}

/// `ArmMaybe` never runs `Drop`'s delete by code; an arm does only if a subscriber that is not
/// loaded sets its flag. `prove` says so beside "never run", and `query effects` does not call
/// the delete ruled out, nor (ENG-1026) the read before it.
///
/// Breaks: `add_arms` without the open-world search over every edge -> no such words;
/// `arm_places` without it -> "ruled out"; so for `OpsRun` -> the read alone.
#[test]
fn a_place_an_arm_may_run_through_a_subscriber_is_not_ruled_out() {
    let (_t, ws) = edited(&[
        (
            "    local procedure PostIt(var Variant: Variant)\n    var\n",
            "    [IntegrationEvent(false, false)]\n    local procedure OnChoose(var RunIt: Boolean)\n    begin\n    end;\n\n    local procedure PostIt(var Variant: Variant)\n    var\n        RunIt: Boolean;\n",
        ),
        (
            "        Deep.Work();\n        Deep.CommitIt();\n",
            "        Deep.Work();\n        RunIt := false;\n        OnChoose(RunIt);\n        if RunIt then\n            Deep.Drop(true);\n        Deep.CommitIt();\n",
        ),
        (
            "    procedure CommitIt()\n",
            "    procedure Drop(Do: Boolean)\n    var\n        DeepLog: Record \"WF Deep Log\";\n    begin\n        if Do then begin\n            if DeepLog.FindFirst() then;\n            DeepLog.Delete();\n        end;\n    end;\n\n    procedure CommitIt()\n",
        ),
        (
            "    procedure LoopArm()\n",
            "    procedure ArmMaybe()\n    var\n        Deep: Codeunit \"WF Deep\";\n        Handling: Codeunit \"Workflow Response Handling\";\n        StepInstance: Record \"Workflow Step Instance\";\n        V: Variant;\n    begin\n        Deep.Drop(false);\n        Handling.ExecuteResponse(V, StepInstance, V);\n    end;\n\n    procedure LoopArm()\n",
        ),
    ]);
    let args = |format| {
        let q = "writes-table:WF Deep Log";
        [
            "prove", &ws, "ArmMaybe", q, "--op", "Delete", "--format", format,
        ]
    };
    let doc: Value = serde_json::from_str(&alsem(&args("json"))).unwrap();
    let slice = &doc["payload"]["slice"];
    assert_eq!(slice["literalDead"], 1, "{slice}");
    assert_eq!(slice["literalDeadUnlessSubscribed"], 1, "{slice}");
    let t = alsem(&args("human"));
    let l = line(&t, "ruled out:");
    assert!(l.contains("if a subscriber that is not loaded"), "{l}");

    let t = alsem(&[
        "query",
        "effects",
        &ws,
        "--routine",
        "ArmMaybe",
        "--format",
        "human",
        "--all",
    ]);
    assert!(t.contains("FindFirst"), "precondition: {t}");
    assert!(
        !t.contains("[ruled out by literal arguments: no known route runs it]"),
        "{t}"
    );
    assert!(!t.contains("no code route runs it"), "{t}");
}

/// Code runs `Put`'s insert on a temporary record only; the arm runs it on a real one. The place
/// is counted as not decided. When no arm calls `Put`, or the arm hands it a temporary record too
/// (ENG-1026), it is no place of the workflow's, and when code hands `Put` a real record too, it is
/// the code's.
///
/// Breaks: `arm_places` skipping every place code runs -> no count; without `only_temporary` -> a
/// count for the arm's temporary record; without `code_on_temporary` -> a count for the code's; a
/// `var` parameter that says `temporary` taken as temporary -> no count in the last row.
#[test]
fn a_place_code_runs_only_on_temporary_records_is_counted() {
    let put = "        Deep.Put(DeepLog);\n";
    let put_temporary = "        Deep.Put(TempLog);\n";
    for (arm, code, keyword, undecided) in [
        (put, "TempLog", "", 1),
        ("", "TempLog", "", 0),
        (put_temporary, "TempLog", "", 0),
        (put, "DeepLog", "", 0),
        (put, "TempLog", " temporary", 1),
    ] {
        let arm = format!("        Deep.Work();\n{arm}        Deep.CommitIt();\n");
        let root = "    procedure TempPlace()\n    var\n        DeepLog: Record \"WF Deep Log\";\n        TempLog: Record \"WF Deep Log\" temporary;\n        Deep: Codeunit \"WF Deep\";\n        Handling: Codeunit \"Workflow Response Handling\";\n        StepInstance: Record \"Workflow Step Instance\";\n        V: Variant;\n    begin\n        DeepLog.Insert();\n        Deep.Put(TempLog);\n        Handling.ExecuteResponse(V, StepInstance, V);\n    end;\n\n    procedure LoopArm()\n";
        let root = root.replace("Put(TempLog)", &format!("Put({code})"));
        let procedure = format!(
            "    procedure Put(var L: Record \"WF Deep Log\"{keyword})\n    begin\n        L.Insert();\n    end;\n\n    procedure CommitIt()\n"
        );
        let (_t, ws) = edited(&[
            (
                "    local procedure PostIt(var Variant: Variant)\n    var\n",
                "    local procedure PostIt(var Variant: Variant)\n    var\n        DeepLog: Record \"WF Deep Log\";\n        TempLog: Record \"WF Deep Log\" temporary;\n",
            ),
            ("        Deep.Work();\n        Deep.CommitIt();\n", &arm),
            ("    procedure CommitIt()\n", &procedure),
            ("    procedure LoopArm()\n", &root),
        ]);
        let doc = json(&ws, &["explain"], "TempPlace", &["--detail"]);
        let places = &doc["cards"][0]["effects"]["conditionalPlaces"];
        assert_eq!(
            places["placesNotDecided"], undecided,
            "{code}{keyword}, {arm}: {places}"
        );
        // The arm's own insert, in `Work`, is named either way.
        assert_eq!(places["effects"][0]["type"], "COMMIT", "{places}");
        let rows = places["effects"].as_array().unwrap();
        let insert = rows.iter().find(|r| r["type"] == "DB_INSERT").unwrap();
        assert_eq!(insert["places"].as_array().unwrap().len(), 1, "{places}");
        // The temporary line says that it counts code only: the arm's are not in it.
        for cmd in ["explain", "digest"] {
            let t = human(&ws, &[cmd], "TempPlace");
            assert_eq!(
                t.contains("temporary records by code ("),
                code == "TempLog",
                "{cmd}: {t}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// fingerprint
// ---------------------------------------------------------------------------

/// `routine`'s block in a human fingerprint text.
fn block(text: &str, routine: &str) -> String {
    let lines: Vec<&str> = text
        .lines()
        .skip_while(|l| !(l.starts_with("Codeunit ") && l.contains(&format!("::{routine}  ["))))
        .collect();
    let head = lines.first().unwrap_or_else(|| panic!("{routine}: {text}"));
    let rest = lines[1..]
        .iter()
        .take_while(|l| !l.starts_with("Codeunit "));
    let all: Vec<&str> = std::iter::once(head).chain(rest).copied().collect();
    all.join("\n").trim_end().to_string()
}

/// With and without `--routine`: two builders, one block.
#[test]
fn fingerprint_says_what_an_arm_may_do_in_both_forms() {
    let (_t, ws) = edited(&[]);
    let every = alsem(&["fingerprint", &ws, "--format", "human"]);
    for routine in ["ArmRoot", "BothRoot", "Work", "PostCode"] {
        let one = human(&ws, &["fingerprint"], routine);
        assert_eq!(block(&every, routine), block(&one, routine), "{routine}");
    }
    let via = format!("{ONLY} (Workflow Response Handling)");
    let t = block(&every, "ArmRoot");
    assert_eq!(line(&t, "writes:"), format!("writes: up to 1 table {via}"));
    let reads = line(&t, "reads:");
    assert!(reads.contains("/table/52903"), "{reads}");
    assert!(reads.ends_with(&format!(", up to 1 more table {via}")));
    assert_eq!(line(&t, "commit:"), format!("commit: {via}"));
    assert_eq!(line(&t, "http:"), format!("http: {via}"));
    assert!(t.contains(&format!("up to 2 more rights {via}")), "{t}");

    let t = block(&every, "BothRoot");
    assert!(!line(&t, "writes:").contains(ONLY), "{t}");
    assert_eq!(line(&t, "commit:"), format!("commit: {via}"));
    assert!(t.contains(&format!("up to 1 more right {via}")), "{t}");
    for routine in ["Work", "PostCode"] {
        let t = block(&every, routine);
        assert!(!t.contains("configured"), "{t}");
    }

    // A right code needs too is no "more" right: `RenameRoot` modifies "WF Side Log" by code,
    // and only the arm renames it (a modify, right M, kept apart from code writes by the fold).
    // So of the arm's rights (I on "WF Deep Log", R and M on "WF Side Log"), M is not counted.
    let (_t2, ws2) = edited(&[
        (
            "        Deep.Look();\n",
            "        Deep.Look();\n        Deep.Shift();\n",
        ),
        (
            "    procedure Look()\n",
            "    procedure Shift()\n    var\n        SideLog: Record \"WF Side Log\";\n    begin\n        SideLog.Rename(1);\n    end;\n\n    procedure Look()\n",
        ),
        (
            "    procedure LoopArm()\n",
            "    procedure RenameRoot()\n    var\n        SideLog: Record \"WF Side Log\";\n        Handling: Codeunit \"Workflow Response Handling\";\n        StepInstance: Record \"Workflow Step Instance\";\n        V: Variant;\n    begin\n        SideLog.Modify();\n        Handling.ExecuteResponse(V, StepInstance, V);\n    end;\n\n    procedure LoopArm()\n",
        ),
    ]);
    let t = block(&human(&ws2, &["fingerprint"], "RenameRoot"), "RenameRoot");
    assert_eq!(
        line(&t, "up to"),
        format!("up to 2 more rights {via}"),
        "{t}"
    );

    // Nor is "WF Side Log" one more table: a reader adds the two counts to the code's.
    let what = "and other operations on up to 1 of them";
    let more = format!("up to 1 table more {what}");
    let effects = line(&human(&ws2, &["impact"], "RenameRoot"), "effects:");
    assert!(
        effects.contains(&format!("{more} written {ONLY}")),
        "{effects}"
    );
    let mut s = crate::mcp_server::Server::ready(std::path::Path::new(&ws2), None);
    let args = serde_json::json!({"routines": ["RenameRoot"], "deterministic": true});
    let env = crate::mcp_server::envelope(&s.call(1, "alsem_digest", args));
    let answer = env["summary"]["routines"][0]["answer"].as_str().unwrap();
    assert!(answer.contains(&format!("), {more} {ONLY}")), "{answer}");
    let t = human(&ws2, &["explain"], "RenameRoot");
    assert!(t.contains(&format!("; {more} {ONLY}")), "{t}");
    assert!(s.finish().success());
    // ENG-941: a modify is a write on the fingerprint's `writes:` line, as an insert is.
    let t = human(&ws2, &["fingerprint"], "RenameRoot");
    let writes = line(&block(&t, "RenameRoot"), "writes:");
    assert!(
        writes.ends_with(&format!(", up to 1 more table {what} {via}")),
        "{writes}"
    );
}

#[test]
fn a_fingerprint_document_never_says_no_commit_for_an_arm() {
    let (_t, ws) = edited(&[]);
    let block = |routine: &str| -> Value {
        json(&ws, &["fingerprint"], routine, &[])["payload"]["blocks"][0].clone()
    };
    for (routine, commit, insert) in [("ArmRoot", "unknown", true), ("BothRoot", "unknown", false)]
    {
        let b = block(routine);
        assert_eq!(b["mayCommit"]["presence"], commit, "{routine}: {b:#}");
        let t = types(&b["conditional"]);
        assert!(t.contains(&"COMMIT"), "{routine}: {t:?}");
        assert_eq!(t.contains(&"DB_INSERT"), insert, "{routine}: {t:?}");
    }
    for routine in ["Work", "PostCode"] {
        let b = block(routine);
        assert_eq!(b["mayCommit"]["presence"], "no", "{routine}: {b:#}");
        assert_eq!(b["conditional"], Value::Null, "{routine}");
    }
}

// ---------------------------------------------------------------------------
// impact
// ---------------------------------------------------------------------------

#[test]
fn impact_never_denies_what_an_arm_may_do() {
    let (_t, ws) = edited(&[]);
    let effects = |routine: &str| line(&human(&ws, &["impact"], routine), "effects:");
    let t = effects("ArmRoot");
    for part in [
        format!("up to 1 table written {ONLY}"),
        format!("commits: {ONLY} (0 own commit sites)"),
        format!("HTTP, errors {ONLY}"),
    ] {
        assert!(t.contains(&part), "{part:?}: {t}");
    }
    assert!(!t.contains(NO) && !t.contains("none observed"), "{t}");
    let t = effects("BothRoot");
    assert!(t.starts_with("effects: may write \"WF Deep Log\""), "{t}");
    assert!(!t.contains("written only"), "{t}");
    assert!(t.contains(&format!("commits: {ONLY}")), "{t}");
    let t = effects("Work");
    assert!(!t.contains("configured"), "{t}");
    assert!(t.contains(&format!("commits: {NO}")), "{t}");
    let t = effects("PostCode");
    assert!(!t.contains("configured"), "{t}");
    assert!(t.contains("writes that may persist: none observed"), "{t}");
    assert!(t.contains(&format!("commits: {NO}")), "{t}");
}

// ---------------------------------------------------------------------------
// A dispatcher whose shape is not the catalog's
// ---------------------------------------------------------------------------

/// Its arms can't be told apart, so they count as code, and the answer says so; a program
/// whose dispatcher matches does not.
#[test]
fn a_mismatched_dispatcher_counts_as_code_and_the_answer_says_so() {
    let words = "could not be told apart";
    let (_m, matched) = edited(&[]);
    let (_t, other_signature) = edited(&[("xVariant: Variant)", "xVariant: Integer)")]);
    // The codeunit is there and its routine has another name.
    let (_r, renamed) = edited(&[
        (
            "    procedure ExecuteResponse(",
            "    procedure RunResponse(",
        ),
        (
            TWO_CALLS,
            &TWO_CALLS.replace("ExecuteResponse", "RunResponse"),
        ),
        (
            "    begin\n        Handling.ExecuteResponse(V, StepInstance, V);\n    end;\n",
            "    begin\n        Handling.RunResponse(V, StepInstance, V);\n    end;\n",
        ),
    ]);
    for (cmd, ws) in [
        ("explain", &other_signature),
        ("digest", &other_signature),
        ("explain", &renamed),
        ("digest", &renamed),
    ] {
        let t = human(ws, &[cmd], "ArmRoot");
        assert!(line(&t, "answer:").contains("may write 1 table"), "{t}");
        assert!(!t.contains(ONLY), "{t}");
        assert_eq!(t.matches(words).count(), 1, "{t}");
        assert!(line(&t, "analysis ").contains(words), "{t}");
        assert!(!human(&matched, &[cmd], "ArmRoot").contains(words));
    }
    // The app without the codeunit has no arms to count: nothing to say.
    let (_a, absent) = edited(&[(
        "codeunit 52904 \"Workflow Response Handling\"",
        "codeunit 52904 \"Workflow Response Handler\"",
    )]);
    for cmd in ["explain", "digest"] {
        assert!(!human(&absent, &[cmd], "ArmRoot").contains(words));
    }
}
