//! ENG-809: which HTTP calls of a routine are only POSSIBLE for one who calls it: al-sem can't prove
//! that the routine sends with that method.
//!
//! A method is CERTAIN when every run of the routine sends with it that isn't stopped by an error or by
//! a `Quit`, `Skip` or `Break` of a running report or XMLport, apart from the exceptions below. The
//! walk follows the ways through the statements it knows and keeps what each has sent. The rest makes
//! no method certain, neither inside nor behind it:
//! - a statement kind that isn't named here, an `asserterror` and a `try` count as a way out;
//! - so does a call under a condition that counts, unless it is one that surely comes back
//!   ([`Walk::comes_back`]). Only the code of a report or an XMLport can end its run, but it can hand
//!   itself to a codeunit by `this` (alc 18.0.41 compiles it);
//! - an `Error` counts as a way out as an `exit` does, though the meaning doesn't ask for it.
//!
//! The exceptions, no choice, so that what each way sends counts:
//! - in a routine that calls one method, an `if` or `while` whose condition is known to choose no
//!   method ([`Walk::harmless`]), when no condition that counts stands around it: a run that doesn't
//!   send because of it isn't counted;
//! - an `#if` group: what some build sends counts;
//! - the body of a `for` or `foreach`, which counts as run unless it always leaves the routine.
//!
//! It is about the routine's own statements. `if Kind = 1 then Hand();` with a fixed method in `Hand`
//! is certain for `Hand`, and so for all that reach it (ENG-1303).
//!
//! `tests/cli/cli_eng809_http_methods.rs` has the rows.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use al_syntax::IdentifierFoldExt;
use regex::Regex;

use crate::engine::l5::literal_reach::values::Fixed;
use crate::program::body::features::{FlowFact, PCFNNode, PathHint};
use crate::program::model::workspace::ModelRoutine;

/// Of `calls` (the HTTP calls of `r`: call site id → method) the ones that are only possible. With
/// `fixed`: in a run where that parameter holds that value, `calls` being those it can reach.
pub(crate) fn possible_calls<'a>(
    r: &ModelRoutine,
    calls: &HashMap<&'a str, &'static str>,
    fixed: Option<&Fixed<'_>>,
) -> HashSet<&'a str> {
    if calls.is_empty() {
        return HashSet::new();
    }
    let methods: HashSet<_> = calls.values().collect();
    let walk = Walk {
        calls,
        several: methods.len() > 1,
        report: is_report(&r.object_type)
            // `find`, not `iter`: it reads a base object's `protected var`s too.
            || (r.variables.find(|v| is_report(&v.declared_type))).is_some(),
        r,
        fixed,
    };
    let certain = (r.statement_tree.as_ref())
        .and_then(|t| walk.node(t, Sent::new(), false).at_any_end())
        .unwrap_or_default();
    (calls.iter())
        .filter(|(_, method)| !certain.contains(*method))
        .map(|(id, _)| *id)
        .collect()
}

/// The methods sent with so far.
type Sent = HashSet<&'static str>;

/// What every way to one place has sent; `None` when no way gets there.
type Ways = Option<Sent>;

fn both(a: Ways, b: Ways) -> Ways {
    match (a, b) {
        (Some(a), Some(b)) => Some(&a & &b),
        (a, b) => a.or(b),
    }
}

/// Where the ways through a statement lead.
#[derive(Default)]
struct Run {
    /// To the next statement.
    on: Ways,
    /// Out of the routine.
    out: Ways,
    /// Out of the loop around (`break`).
    left: Ways,
    /// To the next round of the loop around (`continue`).
    round: Ways,
}

impl Run {
    fn on(sent: Sent) -> Run {
        Run {
            on: Some(sent),
            ..Run::default()
        }
    }

    /// Goes on, or leaves the routine.
    fn on_or_out(sent: Sent) -> Run {
        Run {
            out: Some(sent.clone()),
            ..Run::on(sent)
        }
    }

    /// This one runs or `other` does.
    fn or(self, other: Run) -> Run {
        Run {
            on: both(self.on, other.on),
            out: both(self.out, other.out),
            left: both(self.left, other.left),
            round: both(self.round, other.round),
        }
    }

    fn at_any_end(self) -> Ways {
        both(both(self.on, self.out), both(self.left, self.round))
    }

    /// The body of a loop that has run: what follows the loop comes next.
    fn looped(self) -> Run {
        Run {
            on: both(self.on, both(self.left, self.round)),
            out: self.out,
            ..Run::default()
        }
    }

    /// One of `arms` runs, but which one is no choice that counts: what any of them sends counts, and
    /// one that always leaves doesn't make what follows a choice, when its flag says so: it is
    /// `straight`, and none of the arms stands under a condition that counts.
    fn unasked(arms: Vec<(Run, bool)>) -> Run {
        if arms.iter().all(|(a, _)| a.on.is_none()) {
            return arms.into_iter().fold(Run::default(), |r, (a, _)| r.or(a));
        }
        let mut sent = Sent::new();
        let mut run = Run::default();
        for (mut arm, aside) in arms {
            match arm.on.take() {
                None if aside => sent.extend(arm.at_any_end().unwrap_or_default()),
                on => {
                    sent.extend(on.unwrap_or_default());
                    run = run.or(arm);
                }
            }
        }
        run.on = Some(sent);
        run
    }
}

/// Whether `nodes` hold only statements in a row: no condition (nor one in an argument, `K ? A : B`),
/// no loop, nothing unknown.
fn straight(nodes: Option<&[PCFNNode]>) -> bool {
    fn all_run(leaves: Option<&[PCFNNode]>) -> bool {
        (leaves.unwrap_or_default().iter()).all(|n| {
            n.path_hint() != Some(PathHint::MayRun)
                && all_run(n.condition_leaves.as_deref())
                && all_run(n.children.as_deref())
        })
    }
    (nodes.unwrap_or_default().iter()).all(|n| {
        all_run(n.condition_leaves.as_deref())
            && match n.kind.as_str() {
                "block" | "case-branch" => straight(n.children.as_deref()),
                "call" | "op" | "exit" | "error" | "break" | "continue" => true,
                _ => matches!(n.flow.as_deref(), Some(FlowFact::Assign { .. })),
            }
    })
}

struct Walk<'a, 'r> {
    calls: &'r HashMap<&'a str, &'static str>,
    /// Whether the routine calls more than one method: then every condition counts.
    several: bool,
    /// Whether the routine stands in a report or an XMLport or sees a variable of one.
    report: bool,
    r: &'r ModelRoutine,
    fixed: Option<&'r Fixed<'r>>,
}

/// Whether `of_type` names a report or an XMLport: `Report "Slip"`, `ReportExtension`,
/// `array[2] of XmlPort "Slip"`. Not `Codeunit "Report"`.
fn is_report(of_type: &str) -> bool {
    TOKEN.find_iter(of_type).any(|t| {
        ["report", "reportextension", "xmlport"]
            .iter()
            .any(|k| t.as_str().eq_ignore_ascii_case(k))
    })
}

impl Walk<'_, '_> {
    /// `n` runs when `sent` has been sent, `chosen` under a condition that counts.
    fn node(&self, n: &PCFNNode, sent: Sent, chosen: bool) -> Run {
        if n.path_hint() == Some(PathHint::MayRun) {
            return Run::on(sent);
        }
        let children = n.children.as_deref();
        // The conditions and arguments, which run first, but an `until` after the body.
        let leaves = |sent| self.list(n.condition_leaves.as_deref(), sent, chosen);
        if n.kind == "repeat" {
            let mut run = self.list(children, sent, chosen);
            let left = run.left.take();
            // A `break` doesn't get to the `until`, a `continue` does.
            if let Some(sent) = both(run.on.take(), run.round.take()) {
                run = run.or(leaves(sent));
            }
            run.on = both(run.on, left);
            return run;
        }
        let mut run = leaves(sent);
        let Some(mut sent) = run.on.take() else {
            return run;
        };
        let http = n.callsite_id.as_deref().and_then(|id| self.calls.get(id));
        sent.extend(http);
        let flow = n.flow.as_deref();
        run.or(match (n.kind.as_str(), flow) {
            ("exit" | "error", _) => Run {
                out: Some(sent),
                ..Run::default()
            },
            ("break", _) => Run {
                left: Some(sent),
                ..Run::default()
            },
            ("continue", _) => Run {
                round: Some(sent),
                ..Run::default()
            },
            ("call", _) if chosen && http.is_none() && !self.comes_back(n) => Run::on_or_out(sent),
            ("call" | "op", _) | ("other", Some(FlowFact::Assign { .. })) => Run::on(sent),
            ("block" | "case-branch", _) | ("other", Some(FlowFact::With)) => {
                self.list(children, sent, chosen)
            }
            ("if", _) if let Some(holds) = self.fixed.and_then(|f| f.holds(n)) => {
                let runs = if holds {
                    children
                } else {
                    n.else_children.as_deref()
                };
                self.list(runs, sent, chosen)
            }
            ("case", _) if let Some(arm) = self.fixed.and_then(|f| f.arm(n)) => match arm {
                Some(arm) => self.node(arm, sent, chosen),
                None => Run::on(sent),
            },
            ("if", _) => {
                let counts = chosen || self.counts(flow);
                let arm = |of| self.list(of, sent.clone(), counts);
                let (then, otherwise) = (arm(children), arm(n.else_children.as_deref()));
                if counts {
                    then.or(otherwise)
                } else {
                    Run::unasked(vec![
                        (then, straight(children)),
                        (otherwise, straight(n.else_children.as_deref())),
                    ])
                }
            }
            ("case", _) => {
                let arms = children.unwrap_or_default();
                let counts = !n.is_preproc();
                let mut runs: Vec<(Run, bool)> = (arms.iter())
                    .map(|arm| {
                        let run = self.node(arm, sent.clone(), chosen || counts);
                        (run, !chosen && straight(arm.children.as_deref()))
                    })
                    .collect();
                if !arms.iter().any(PCFNNode::is_case_else) {
                    runs.push((Run::on(sent), true));
                }
                if counts {
                    runs.into_iter().fold(Run::default(), |r, (a, _)| r.or(a))
                } else {
                    Run::unasked(runs)
                }
            }
            ("while", _) => {
                let counts = chosen || self.counts(flow);
                let body = self.list(children, sent.clone(), counts);
                let (body, none) = (body.looped(), Run::on(sent));
                if counts {
                    body.or(none)
                } else {
                    Run::unasked(vec![(body, straight(children)), (none, true)])
                }
            }
            ("for" | "foreach", _) => {
                let mut body = self.list(children, sent.clone(), chosen).looped();
                body.on.get_or_insert(sent);
                body
            }
            _ => Run::on_or_out(sent),
        })
    }

    fn list(&self, nodes: Option<&[PCFNNode]>, sent: Sent, chosen: bool) -> Run {
        let mut run = Run::on(sent);
        for n in nodes.unwrap_or_default() {
            let Some(sent) = run.on.take() else { break };
            run = run.or(self.node(n, sent, chosen));
        }
        run
    }

    /// Whether the call `n` counts as coming back: it hands on nothing but a text or a whole number (so
    /// it's no record's `FieldError`), and the routine sees no report or XMLport. One that another
    /// object keeps isn't seen, but a run that its `Quit` stops isn't counted anyway.
    fn comes_back(&self, n: &PCFNNode) -> bool {
        let site = (self.r.call_sites.iter()).find(|c| Some(&c.id) == n.callsite_id.as_ref());
        !self.report
            && site.is_some_and(|c| {
                (c.argument_texts.iter()).all(|a| {
                    let mut tokens = TOKEN.find_iter(a);
                    tokens.next().is_some_and(|t| is_literal(t.as_str())) && tokens.next().is_none()
                })
            })
    }

    /// Whether the condition `flow` of an `if` or a `while` may choose what is sent.
    fn counts(&self, flow: Option<&FlowFact>) -> bool {
        self.several || !matches!(flow, Some(FlowFact::Cond { text, .. }) if self.harmless(text))
    }

    /// Whether the condition `text` is made only of what is known to choose no method: a test for an
    /// empty text (`Url <> ''`) and a stored record's `Get` by fixed values (`Setup.Get()`). Not what
    /// an HTTP answer says: a call that surely filled it has been counted already. A text that was
    /// kept cut ends in `…`, which is none of these.
    fn harmless(&self, text: &str) -> bool {
        let tokens: Vec<&str> = TOKEN.find_iter(text).map(|m| m.as_str()).collect();
        self.all_harmless(&tokens)
    }

    fn all_harmless(&self, t: &[&str]) -> bool {
        if let Some(at) = outer(t, &["and", "or"]) {
            return self.all_harmless(&t[..at]) && self.all_harmless(&t[at + 1..]);
        }
        match t {
            [not, rest @ ..] if not.eq_ignore_ascii_case("not") => return self.all_harmless(rest),
            ["(", inside @ .., ")"] if closes_at_end(t) => return self.all_harmless(inside),
            _ => {}
        }
        let Some(at) = outer(t, &["=", "<>"]) else {
            return self.fixed_get(t);
        };
        match (&t[..at], &t[at + 1..]) {
            (["''"], x) | (x, ["''"]) => is_name(x),
            _ => false,
        }
    }

    /// `Setup.Get()`, `Setup.Get('')`, of a record that is surely not temporary: a caller can fill a
    /// temporary one.
    fn fixed_get(&self, t: &[&str]) -> bool {
        let [variable, ".", member, rest @ ..] = t else {
            return false;
        };
        let arguments = match rest {
            [] => rest,
            ["(", inside @ .., ")"] if closes_at_end(rest) => inside,
            _ => return false,
        };
        let name = name_of(variable);
        // The first of a name hides the others.
        let declared = self.r.variables.iter().find(|v| name_of(&v.name) == name);
        let mut temporary = (self.r.record_variables.iter())
            .filter(|v| name_of(&v.name) == name)
            .map(|v| v.temp_state.known_value())
            .peekable();
        declared.is_some_and(|v| v.declared_type.fold_identifier().starts_with("record "))
            && member.eq_fold_identifier("Get")
            && arguments.iter().all(|a| *a == "," || is_literal(a))
            && temporary.peek().is_some()
            && temporary.all(|t| t == Some(false))
    }
}

fn name_of(text: &str) -> String {
    text.trim().trim_matches('"').fold_identifier()
}

/// A text, a quoted name, a word or number, a comparison, or any other single character.
static TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"'(?:[^']|'')*'|"[^"]*"|\w+|<>|<=|>=|\S"#).expect("a regex"));

/// The first of `words` in `t` outside parentheses.
fn outer(t: &[&str], words: &[&str]) -> Option<usize> {
    let mut depth = 0;
    t.iter().position(|x| {
        match *x {
            "(" => depth += 1,
            ")" => depth -= 1,
            _ => {}
        }
        depth == 0 && words.iter().any(|w| x.eq_ignore_ascii_case(w))
    })
}

/// Whether the `(` that `t` starts with is closed by its last `)`.
fn closes_at_end(t: &[&str]) -> bool {
    let mut depth = 0;
    let end = t.iter().position(|x| {
        match *x {
            "(" => depth += 1,
            ")" => depth -= 1,
            _ => {}
        }
        depth == 0
    });
    end == Some(t.len() - 1)
}

/// `Url`, `Setup."Service Url"`.
fn is_name(t: &[&str]) -> bool {
    let part = |x: &str| x.starts_with(|c: char| c == '"' || c == '_' || c.is_alphabetic());
    t.len() % 2 == 1
        && (t.iter().enumerate()).all(|(i, x)| if i % 2 == 0 { part(x) } else { *x == "." })
}

fn is_literal(token: &str) -> bool {
    token.starts_with(|c: char| c == '\'' || c.is_ascii_digit())
}
