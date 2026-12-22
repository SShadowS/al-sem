//! ENG-762: how explain and digest show the conditional class (design note
//! `eng762/design-conditional-presentation.md`, v3). Presentation only: the engine's
//! [`ConditionalEffect`] rows stay as they are (prove, query, fingerprint and the literal pass
//! read the struct), and only the JSON writers read this module.
//!
//! Dependency rows are shown by the code side's rules:
//! - a configured call (a dispatcher's arm call) is a **configured crossing**
//!   ([`configured_crossings`]), listed beside the code crossings with `through:
//!   "configured-dispatch"`; its `prefix` is the root's code path to the call. It is kept in
//!   its own vector, never in `RoutineRollup::crossings`, so it counts in no code total,
//!   verdict or entry-point line. A row's `crossing` is the FIRST configured call on its
//!   selected (shortest) witness: a representative, not the only arm that may produce it;
//! - each row states one witness case: `crossing` (through a configured call), `dispatcher`
//!   (an arm body's own fact), or `witness: "unavailable"` (none found);
//! - table writes and reads in dependency code are grouped by (type, case), with every table
//!   listed (`resources`, `resourceCount`); an operation on a table not resolved is a row of
//!   its own (`unresolvedTable: true`);
//! - events in dependency code are grouped by case and counted per publisher (`publishers`,
//!   `{publisher: count}`), their names under `eventsByPublisher` when the document lists them;
//! - every other kind is one row per (type, resource), with its case;
//! - a row whose fact is in workspace code: explain gives its whole `path`; the digest only its
//!   place (`evidence`) and case, its witness being in `--detail`'s list ([`Shape::paths`]).
//!   The human text names such rows by table or event and place, their paths with `--detail`.
//!
//! `--detail` adds `conditionalWitnesses` ([`witnesses`]): one entry per row of the engine's
//! list, keyed by `(type, resourceId?, occurrence)`, from which the row's witness is rebuilt
//! exactly: crossed `{crossing, hop, tail}` (the crossing's prefix, the configured call, the
//! rest), dispatcher-local `{dispatcher, via}` (the whole path), or `{witness:
//! "unavailable"}`.

use std::collections::{BTreeMap, HashMap};

use serde_json::{Value, json};

use crate::engine::l5::digest::{ConditionalEffect, QueryWitnessHop};
use crate::engine::line_base::shown;

/// A configured crossing's `through` (and the totals' `conditional.through`).
pub const THROUGH: &str = "configured-dispatch";

/// One configured call some conditional row's witness crosses first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfiguredCrossing {
    /// `cf:<callsiteId>` of the configured call (else `cf:<from>-><to>`): an id space of its
    /// own, so a call site that is both a code crossing (`cs:`) and a configured one is two
    /// entries, never one merged entry.
    pub id: String,
    /// The arm targets the rows' witnesses enter at this call, sorted.
    pub targets: Vec<String>,
    /// `file:line` of the call (1-based).
    pub sites: Vec<String>,
    /// The conditional row whose witness gives the prefix, `via[..hop]`.
    pub row: usize,
    pub hop: usize,
}

impl ConfiguredCrossing {
    /// The root's code path to the configured call.
    #[must_use]
    pub fn prefix<'c>(&self, cond: &'c [ConditionalEffect]) -> &'c [QueryWitnessHop] {
        &cond[self.row].via[..self.hop]
    }
}

/// The id of the configured call a crossed row's witness goes through first.
#[must_use]
pub fn crossing_id(c: &ConditionalEffect) -> Option<String> {
    let h = c.via.get(c.configured_hop?)?;
    Some(match &h.callsite_id {
        Some(cs) => format!("cf:{cs}"),
        None => format!(
            "cf:{}->{}",
            h.from_routine_id,
            h.to_routine_id.as_deref().unwrap_or("")
        ),
    })
}

/// The configured crossings of `cond`, in the order rows first cross them.
#[must_use]
pub fn configured_crossings(cond: &[ConditionalEffect]) -> Vec<ConfiguredCrossing> {
    let mut out: Vec<ConfiguredCrossing> = Vec::new();
    for (row, c) in cond.iter().enumerate() {
        let (Some(id), Some(hop)) = (crossing_id(c), c.configured_hop) else {
            continue;
        };
        let h = &c.via[hop];
        let at = match out.iter().position(|x| x.id == id) {
            Some(at) => at,
            None => {
                out.push(ConfiguredCrossing {
                    id,
                    targets: Vec::new(),
                    sites: Vec::new(),
                    row,
                    hop,
                });
                out.len() - 1
            }
        };
        let x = &mut out[at];
        if hop < x.hop {
            (x.row, x.hop) = (row, hop);
        }
        if let Some(t) = &h.to_routine_id
            && let Err(i) = x.targets.binary_search(t)
        {
            x.targets.insert(i, t.clone());
        }
        if let Some(a) = &h.anchor {
            let site = match a.line {
                Some(l) => format!("{}:{}", a.file, shown(l)),
                None => a.file.clone(),
            };
            if !x.sites.contains(&site) {
                x.sites.push(site);
            }
        }
    }
    out
}

/// How one document writes hops, crossings and routines.
pub struct Shape<'a> {
    /// A whole witness in the document's hop shape, one value per hop (a prefix of the
    /// result is the result of the prefix).
    pub hops: &'a dyn Fn(&[QueryWitnessHop]) -> Vec<Value>,
    /// A configured crossing's id as the document keys it.
    pub crossing: &'a dyn Fn(&str) -> Value,
    /// A routine's stable id as the document names it.
    pub routine: &'a dyn Fn(&str) -> Value,
    /// Whether a routine is workspace code.
    pub in_workspace: &'a dyn Fn(&str) -> bool,
    /// Event names listed (`eventsByPublisher`).
    pub event_names: bool,
    /// A workspace-code row carries its whole `path` (explain); else (the digest) only its
    /// place and case, its witness being in `--detail`'s `conditionalWitnesses`.
    pub paths: bool,
}

/// A row's witness case.
enum Case {
    Crossed(String),
    Local(String),
    Unavailable,
}

fn case(c: &ConditionalEffect) -> Case {
    match (crossing_id(c), &c.dispatcher) {
        (Some(id), _) => Case::Crossed(id),
        (None, Some(d)) => Case::Local(d.clone()),
        (None, None) => Case::Unavailable,
    }
}

impl Case {
    /// The case's group key.
    fn key(&self) -> String {
        match self {
            Case::Crossed(id) => format!("c {id}"),
            Case::Local(d) => format!("d {d}"),
            Case::Unavailable => "u".to_string(),
        }
    }

    fn put(&self, v: &mut Value, s: &Shape<'_>) {
        match self {
            Case::Crossed(id) => v["crossing"] = (s.crossing)(id),
            Case::Local(d) => v["dispatcher"] = (s.routine)(d),
            Case::Unavailable => v["witness"] = json!("unavailable"),
        }
    }
}

/// The routine that holds a row's fact: the witness's last routine (a dispatcher's own fact:
/// the dispatcher).
fn fact_routine(c: &ConditionalEffect) -> Option<&str> {
    c.via
        .last()
        .and_then(|h| h.to_routine_id.as_deref())
        .or(c.dispatcher.as_deref())
}

/// A row whose fact is in workspace code (named with its path).
#[must_use]
pub fn in_workspace_code(c: &ConditionalEffect, in_workspace: &dyn Fn(&str) -> bool) -> bool {
    c.dispatcher.is_some() && fact_routine(c).is_some_and(in_workspace)
}

fn evidence(c: &ConditionalEffect, v: &mut Value) {
    if let Some(a) = &c.evidence {
        v["evidence"] = json!({"file": a.file});
        if let Some(l) = a.line {
            v["evidence"]["line"] = shown(l).into();
        }
    }
}

/// The `conditional` list of a document (module doc), in one fixed order: each group where
/// its first member is.
#[must_use]
pub fn rows(cond: &[ConditionalEffect], s: &Shape<'_>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let mut groups: HashMap<(&str, String), usize> = HashMap::new();
    // Dependency events, one row per witness case: (row, names per publisher).
    let mut events: HashMap<String, (usize, BTreeMap<&str, Vec<&str>>)> = HashMap::new();
    for c in cond {
        let ty = c.effect_type;
        let case = case(c);
        let workspace = in_workspace_code(c, s.in_workspace);
        match (&c.resource_id, workspace) {
            (Some(id), false) if ty == "EVENT_PUBLISH" => {
                let (_, by_publisher) = events.entry(case.key()).or_insert_with(|| {
                    let mut v = json!({"type": ty});
                    case.put(&mut v, s);
                    out.push(v);
                    (out.len() - 1, BTreeMap::new())
                });
                let (p, n) = id.split_once("/event/").unwrap_or((id.as_str(), ""));
                by_publisher.entry(p).or_default().push(n);
            }
            (Some(id), false) if ty.starts_with("DB_") => {
                let at = *groups.entry((ty, case.key())).or_insert_with(|| {
                    let mut v = json!({"type": ty, "resources": []});
                    case.put(&mut v, s);
                    out.push(v);
                    out.len() - 1
                });
                let display = c.resource_display.as_deref().unwrap_or(id);
                if let Some(list) = out[at]["resources"].as_array_mut() {
                    list.push(json!({"id": id, "display": display}));
                }
            }
            _ => {
                let mut v = json!({"type": ty});
                if let Some(id) = &c.resource_id {
                    v["resourceId"] = id.as_str().into();
                }
                if let Some(d) = &c.resource_display {
                    v["resourceDisplay"] = d.as_str().into();
                }
                if ty.starts_with("DB_") && c.resource_id.is_none() {
                    v["unresolvedTable"] = json!(true);
                }
                case.put(&mut v, s);
                evidence(c, &mut v);
                if workspace && s.paths {
                    v["path"] = json!({"hops": (s.hops)(&c.via)});
                }
                out.push(v);
            }
        }
    }
    for &at in groups.values() {
        let n = out[at]["resources"].as_array().map_or(0, Vec::len);
        out[at]["resourceCount"] = n.into();
    }
    for (at, by_publisher) in events.into_values() {
        let total: usize = by_publisher.values().map(Vec::len).sum();
        out[at]["resourceCount"] = total.into();
        // `{publisher: count}`: a pretty-printed map spends one line per publisher.
        out[at]["publishers"] = Value::Object(
            by_publisher
                .iter()
                .map(|(p, ns)| ((*p).to_string(), ns.len().into()))
                .collect(),
        );
        if s.event_names {
            out[at]["eventsByPublisher"] = by_publisher
                .iter()
                .map(|(p, ns)| json!({"publisher": p, "events": ns}))
                .collect();
        }
    }
    out
}

/// `--detail`'s `conditionalWitnesses` (module doc): one entry per row of `cond`, in its
/// order.
#[must_use]
pub fn witnesses(cond: &[ConditionalEffect], s: &Shape<'_>) -> Vec<Value> {
    let mut seen: HashMap<(&str, Option<&str>), usize> = HashMap::new();
    cond.iter()
        .map(|c| {
            let n = seen
                .entry((c.effect_type, c.resource_id.as_deref()))
                .or_default();
            let mut v = json!({"type": c.effect_type, "occurrence": *n});
            *n += 1;
            if let Some(id) = &c.resource_id {
                v["resourceId"] = id.as_str().into();
            }
            match case(c) {
                Case::Crossed(id) => {
                    let i = c.configured_hop.unwrap_or_default();
                    let all = (s.hops)(&c.via);
                    v["crossing"] = (s.crossing)(&id);
                    v["hop"] = all.get(i).cloned().unwrap_or(Value::Null);
                    v["tail"] = json!({"hops": all.get(i + 1..).unwrap_or_default()});
                }
                Case::Local(d) => {
                    v["dispatcher"] = (s.routine)(&d);
                    v["via"] = json!({"hops": (s.hops)(&c.via)});
                }
                Case::Unavailable => v["witness"] = json!("unavailable"),
            }
            evidence(c, &mut v);
            v
        })
        .collect()
}

/// The routines a document's conditional part names (the digest's routine table): each
/// configured crossing's targets and prefix, each dispatcher, and (with `detail`) each path a
/// witness shows. A digest row carries no path.
pub fn routines<'c>(
    cond: &'c [ConditionalEffect],
    crossings: &'c [ConfiguredCrossing],
    detail: bool,
) -> impl Iterator<Item = &'c str> {
    let hops = |p: &'c [QueryWitnessHop]| p.iter().filter_map(|h| h.to_routine_id.as_deref());
    let mut out: Vec<&'c str> = Vec::new();
    for x in crossings {
        out.extend(x.targets.iter().map(String::as_str));
        out.extend(hops(x.prefix(cond)));
    }
    for c in cond {
        if let (Case::Local(_), Some(d)) = (case(c), c.dispatcher.as_deref()) {
            out.push(d);
        }
        if detail {
            out.extend(hops(&c.via));
            out.extend(c.dispatcher.as_deref());
        }
    }
    out.into_iter()
}
