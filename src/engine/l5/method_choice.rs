//! ENG-1303: which HTTP method a caller sends with when the called procedure chooses it by a
//! parameter: `case Verb of Verb::Get: Client.Get(..); Verb::Put: Client.Put(..)`.
//!
//! Such a call is a PRODUCER of its own kind ([`MethodChoice`]), followed over the callers as a
//! table write to a `var` record is ([`crate::engine::l4::pd_solve`]). At a caller it is
//! - certain: the caller passes a fixed value with which the procedure surely sends so;
//! - gone: the caller passes a fixed value with which the procedure doesn't get to the call;
//! - followed on: the caller passes on a parameter of its own that it never changes;
//! - possible: everything else, so whatever isn't read.
//!
//! **Only "gone" takes a report away.** It needs a value that is read at the call, a condition that
//! is read whole, and two procedures that are the same in every build: one declaration each, and no
//! `#if` inside a statement or the declarations, where al-sem reads one build's text
//! ([`Program::once`]).
//!
//! A label that names a table's field, or a table, isn't read here: what it means stands in another
//! object.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::value_passes_by_value;
use super::values::{
    self, Domain, Fixed, TableNumbers, Val, domain_of, fold, holds_directive, in_domain,
    resolve_label, violates,
};
use crate::engine::l4::capability_cone::{
    CapabilityExtra, CapabilityFact, CodeDirect, TypedEdgeGraph, TypedOutEdge,
};
use crate::engine::l4::http_choice::possible_calls;
use crate::engine::l4::param_guard::PlatformSites;
use crate::engine::l4::summary::TempState;
use crate::engine::l4::summary_runner::event_publisher_param;
use crate::program::body::capability::io::http_method;
use crate::program::body::features::{ValueLabel, names_opaque};
use crate::program::model::workspace::{LabelOwner, ModelRoutine};

/// What the call sends, seen from a routine that reaches it, is kept as a [`TempState`], so that the
/// producer solve carries it: `Known(true)` certain, `Unknown` possible, `ParameterDependent` by the
/// routine's own parameter. `None`: the call isn't reached.
type Sends = Option<TempState>;

/// How the call sends when its procedure is entered over one edge.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Step {
    caller: String,
    /// [`TypedOutEdge::sort_key`].
    edge: String,
    /// The callee's parameter that decides.
    param: u32,
    sends: Sends,
}

/// An HTTP call that its procedure makes only with some values of a parameter.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct MethodChoice {
    param: u32,
    /// Sorted. It holds each edge that decides, so two equal ones have the same callers' answers.
    steps: Vec<Step>,
}

impl MethodChoice {
    /// The parameter of the call's own procedure that decides.
    pub(crate) fn param(&self) -> u32 {
        self.param
    }

    /// How the call sends at `caller`, which reaches it over `edge` where it sends as `sends`.
    pub(crate) fn cross(&self, sends: &TempState, caller: &str, edge: &TypedOutEdge) -> Sends {
        let TempState::ParameterDependent(param) = sends else {
            return Some(sends.clone());
        };
        let key = (caller, edge.sort_key.as_str(), *param);
        self.steps
            .binary_search_by(|s| (s.caller.as_str(), s.edge.as_str(), s.param).cmp(&key))
            .map_or(Some(TempState::Unknown), |i| self.steps[i].sends.clone())
    }
}

/// What a call passes for the parameter that decides.
enum Passed {
    /// The caller's own parameter, unchanged.
    Param(u32),
    Value(Val),
}

/// How the calls of a procedure send with each value of one parameter.
struct ByValue {
    /// With each value that a label names, and with any other (`None`).
    rows: Vec<(Option<Val>, HashMap<String, TempState>)>,
}

impl ByValue {
    fn sends(&self, call: &str, value: &Val) -> Sends {
        let named = self.rows.iter().find(|(v, _)| v.as_ref() == Some(value));
        let other = || self.rows.iter().find(|(v, _)| v.is_none());
        named.or_else(other)?.1.get(call).cloned()
    }
}

struct Program<'a> {
    g: &'a TypedEdgeGraph,
    by_id: &'a HashMap<&'a str, &'a ModelRoutine>,
    platform: &'a PlatformSites,
    /// The routines with more than one row.
    twice: HashSet<&'a str>,
    callers: HashMap<&'a str, Vec<(&'a str, &'a TypedOutEdge)>>,
}

impl<'a> Program<'a> {
    /// Routine `id`, if every build has the same declarations and statements of it.
    fn once(&self, id: &str) -> Option<&'a ModelRoutine> {
        (!self.twice.contains(id))
            .then(|| self.by_id.get(id).copied())
            .flatten()
            .filter(|r| r.varying_line.is_none() && !r.declarations_vary)
    }

    /// Whether `r` passes argument `arg` at `site` by value ([`value_passes_by_value`]) in every
    /// build: a procedure whose declaration an `#if` changes may take it by `var` in another one.
    fn passes_by_value(&self, r: &'a ModelRoutine) -> impl Fn(&str, u32) -> bool {
        let mut callees: HashMap<&str, Vec<&str>> = HashMap::new();
        for e in self.g.outgoing.get(&r.id).into_iter().flatten() {
            if let Some(site) = &e.callsite {
                callees.entry(site).or_default().push(&e.to);
            }
        }
        // Two rows of one id take it alike: the id says `var`.
        let by_build = |to: &&str| self.by_id.get(to).is_some_and(|r| r.declarations_vary);
        let by_build: HashSet<&str> = (callees.iter())
            .filter(|(_, to)| to.iter().any(by_build))
            .map(|(site, _)| *site)
            .collect();
        let (platform, by_id) = (self.platform, self.by_id);
        move |site, arg| {
            !by_build.contains(site)
                && value_passes_by_value(r, site, arg, &callees, platform, by_id)
        }
    }

    /// What `from` passes over `e` for parameter `param` of `callee`, a value of `domain`.
    fn passed(
        &self,
        from: &str,
        e: &TypedOutEdge,
        callee: &ModelRoutine,
        param: u32,
        domain: &Domain,
    ) -> Option<Passed> {
        let caller = self.once(from)?;
        let own = match e.kind.as_str() {
            "event-dispatch" => event_publisher_param(caller, callee, param)?.index,
            "direct-call" | "variable-typed-call" | "interface-dispatch" => {
                if names_opaque(caller.statement_tree.as_deref(), caller.body_available) {
                    return None;
                }
                let site = e.callsite.as_ref()?;
                let call = caller.call_sites.iter().find(|c| &c.id == site)?;
                let argument = call.argument_infos.get(param as usize);
                if let Some(label) = argument.and_then(ValueLabel::of_info) {
                    let value = in_domain(&label_value(caller, &label)?, domain)?;
                    return Some(Passed::Value(value));
                }
                (call.argument_bindings.iter())
                    .find(|b| b.parameter_index == param && b.source_kind == "parameter")?
                    .source_parameter_index?
            }
            _ => return None,
        };
        let declared = caller.parameters.iter().find(|p| p.index == own)?;
        let kept = domain_of(&declared.type_text).as_ref() == Some(domain)
            && values::kept_params(caller, self.passes_by_value(caller)).contains(&own);
        kept.then_some(Passed::Param(own))
    }

    /// What each caller passes, back from parameter `param` of `chooser` as far as it is passed on:
    /// the caller, the edge, the callee's parameter, and what is passed.
    fn steps(
        &self,
        chooser: &'a ModelRoutine,
        param: u32,
        domain: &Domain,
    ) -> Vec<(&'a str, &'a TypedOutEdge, u32, Passed)> {
        let mut out = Vec::new();
        let mut seen = HashSet::from([(chooser.id.as_str(), param)]);
        let mut queue = vec![(chooser, param)];
        while let Some((callee, param)) = queue.pop() {
            for &(from, e) in self.callers.get(callee.id.as_str()).into_iter().flatten() {
                let Some(passed) = self.passed(from, e, callee, param, domain) else {
                    continue;
                };
                if let (Passed::Param(own), Some(caller)) = (&passed, self.once(from))
                    && seen.insert((from, *own))
                {
                    queue.push((caller, *own));
                }
                out.push((from, e, param, passed));
            }
        }
        out
    }
}

/// The value of `label` in `r`. No table is asked, so a label that may name a field isn't read. Nor
/// is a name in an extension that isn't declared there: the base object may have it as a `protected
/// var`, and which builds do isn't kept. Nor is a name that may be something else in another build
/// or have other members there, or one that may be a field or a query's column by the kind of its
/// object. (Variables that aren't listed: [`Program::once`].)
fn label_value(r: &ModelRoutine, label: &ValueLabel) -> Option<Val> {
    if let ValueLabel::Qualified { path, .. } = label
        && let [name] = path.as_slice()
    {
        let unread = match r.variables.label_owner(|n| fold(n) == *name) {
            LabelOwner::Typed(of_type) => holds_directive(of_type),
            LabelOwner::InSomeBuild(_) | LabelOwner::MaybeField => true,
            LabelOwner::NoVariable => false,
        };
        if unread
            || r.object_type.ends_with("Extension")
                && !r.variables.iter().any(|v| fold(&v.name) == *name)
        {
            return None;
        }
    }
    resolve_label(r, &HashMap::new(), &TableNumbers::new(), label)
}

/// The routines of `direct` with a call that a parameter chooses: their facts, with
/// [`CapabilityExtra::Http`]'s `chosen` set on those calls. A dispatcher of a configured workflow
/// whose own arm sends keeps its calls elsewhere (`direct.code`) and isn't among them: the one in
/// the catalogue has no parameter that could choose (a test below watches that).
pub(crate) fn mark<'a>(
    direct: &CodeDirect<'a>,
    g: &'a TypedEdgeGraph,
    routines: &'a [ModelRoutine],
    by_id: &'a HashMap<&'a str, &'a ModelRoutine>,
    platform: &'a PlatformSites,
) -> Vec<(String, Vec<CapabilityFact>)> {
    let open: Vec<(&String, &Vec<CapabilityFact>)> = (direct.all.iter())
        .filter(|(id, facts)| {
            facts.iter().any(|f| http_call(f).is_some_and(|c| c.2))
                && !direct.code.contains_key(*id)
        })
        .collect();
    if open.is_empty() {
        return Vec::new();
    }
    let (mut once, mut twice) = (HashSet::new(), HashSet::new());
    for r in routines {
        if !once.insert(r.id.as_str()) {
            twice.insert(r.id.as_str());
        }
    }
    let mut callers: HashMap<&str, Vec<(&str, &TypedOutEdge)>> = HashMap::new();
    for (from, edges) in &g.outgoing {
        for e in edges {
            callers.entry(&e.to).or_default().push((from, e));
        }
    }
    let program = Program {
        g,
        by_id,
        platform,
        twice,
        callers,
    };
    (open.into_iter())
        .filter_map(|(id, facts)| Some((id.clone(), mark_one(&program, id, facts)?)))
        .collect()
}

/// Call site, method and whether it is only possible, of an HTTP fact.
fn http_call(f: &CapabilityFact) -> Option<(&str, &'static str, bool)> {
    match &f.extra {
        Some(CapabilityExtra::Http {
            method, possible, ..
        }) => Some((
            f.witness_callsite_id.as_deref()?,
            http_method(method)?,
            *possible,
        )),
        _ => None,
    }
}

fn mark_one(
    program: &Program<'_>,
    id: &str,
    facts: &[CapabilityFact],
) -> Option<Vec<CapabilityFact>> {
    let r = program.once(id)?;
    let resolve = |label: &ValueLabel| label_value(r, label);
    let frame = values::value_frame(r, program.passes_by_value(r), &resolve)?;
    let calls: Vec<(&str, &'static str, bool)> = facts.iter().filter_map(http_call).collect();
    let mut chosen: HashMap<&str, Arc<MethodChoice>> = HashMap::new();
    for (param, domain) in &frame.usable {
        // Enums are told apart by name alone, also where one is written with its namespace.
        if matches!(domain, Domain::Enum(name) if program.platform.enum_is_shared(name)) {
            continue;
        }
        // A call under two parameters goes by the first; the other's condition leaves it possible.
        let decided: Vec<&str> = (calls.iter())
            .filter(|(site, _, possible)| *possible && !chosen.contains_key(site))
            .map(|(site, ..)| *site)
            .filter(|site| (frame.by_site.get(*site)).is_some_and(|q| q[0].0 == *param))
            .collect();
        if decided.is_empty() {
            continue;
        }
        let by_value = by_value(r, *param, domain, &frame, &calls, &resolve)?;
        let steps = program.steps(r, *param, domain);
        for site in decided {
            let mut own: Vec<Step> = (steps.iter())
                .map(|(caller, e, param, passed)| Step {
                    caller: (*caller).to_string(),
                    edge: e.sort_key.clone(),
                    param: *param,
                    sends: match passed {
                        Passed::Param(own) => Some(TempState::ParameterDependent(*own)),
                        Passed::Value(v) => by_value.sends(site, v),
                    },
                })
                .collect();
            own.sort();
            own.dedup();
            let choice = MethodChoice {
                param: *param,
                steps: own,
            };
            chosen.insert(site, Arc::new(choice));
        }
    }
    if chosen.is_empty() {
        return None;
    }
    let mut facts = facts.to_vec();
    for f in &mut facts {
        let site = f.witness_callsite_id.as_deref();
        if let Some(choice) = site.and_then(|s| chosen.get(s))
            && let Some(CapabilityExtra::Http { chosen, .. }) = &mut f.extra
        {
            *chosen = Some(Arc::clone(choice));
        }
    }
    Some(facts)
}

/// How each of `calls` sends with each value of `param`; a call that isn't reached has no entry.
fn by_value(
    r: &ModelRoutine,
    param: u32,
    domain: &Domain,
    frame: &values::ValueFrame,
    calls: &[(&str, &'static str, bool)],
    resolve: &dyn Fn(&ValueLabel) -> Option<Val>,
) -> Option<ByValue> {
    let name = fold(&r.parameters.iter().find(|p| p.index == param)?.name);
    let with = |value| Fixed {
        name: &name,
        domain,
        resolve,
        value,
    };
    let mut named = Vec::new();
    with(None).named(r.statement_tree.as_deref()?, &mut named);
    named.sort();
    named.dedup();
    let rows = (named.iter().map(Some).chain([None]))
        .map(|value| {
            let reached: HashMap<&str, &'static str> = (calls.iter())
                .filter(|(site, ..)| {
                    let needs = frame.by_site.get(*site).map_or(&[][..], Vec::as_slice);
                    let held = value.map_or(&[][..], std::slice::from_ref);
                    !needs.iter().any(|(p, must_be_in, set)| {
                        // Another value than those named is in no set.
                        *p == param
                            && violates(held, *must_be_in, set)
                            && (*must_be_in || !held.is_empty())
                    })
                })
                .map(|(site, method, _)| (*site, *method))
                .collect();
            let possible = possible_calls(r, &reached, Some(&with(value)));
            let sends = (reached.keys())
                .map(|site| {
                    let sends = if possible.contains(site) {
                        TempState::Unknown
                    } else {
                        TempState::Known(true)
                    };
                    ((*site).to_string(), sends)
                })
                .collect();
            (value.cloned(), sends)
        })
        .collect();
    Some(ByValue { rows })
}

/// [`mark`] leaves a dispatcher whose own arm sends out, and no test shows it while none has a
/// parameter that could choose. If this fails, such a one was added: give it a row of its own.
#[test]
fn no_dispatcher_of_the_catalogue_has_a_parameter_that_could_choose() {
    for entry in crate::program::impact_graph::configured_dispatch::CATALOG {
        for (_, type_text) in entry.params {
            assert_eq!(domain_of(type_text), None, "{}: {type_text}", entry.name);
        }
    }
}
