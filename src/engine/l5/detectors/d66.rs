//! D66 — a hard-coded value for a related field (ENG-741 step B, CentralGauge Q-2 (b), opt-in,
//! low). A primary-app routine writes or filters a field with a string literal where the field's
//! values come from another table or from a fixed list:
//!
//! 1. **Related value.** The field has a `TableRelation` and a non-blank literal is assigned to
//!    it (`R.F := 'X'`, a bare `F := 'X'` through the implicit record), or is the value argument
//!    of `R.SetRange(F, 'X'[, 'Y'])`, `R.Validate(F, 'X')` or `R.TestField(F, 'X')`: a code of
//!    another table written into the program. Exempt: the literal is a `const` the relation
//!    itself names for the field it links to (`T.F where(F = const(X))`, or a bare `T` whose
//!    primary key's first field carries `const(X)`): the relation already fixes that value.
//!    Each predicate is compared on its own field, never all consts at once.
//! 2. **Option / Enum filter text.** `R.SetFilter(F, '<text>'[, args])` on an Option field (its
//!    members known: `ModelField::option_members`) or an Enum field (its enum's full value set,
//!    `workspace::enum_value_set`, extensions included): every bare token of the filter must be
//!    a member, a caption or an ordinal, compared case-insensitively as BC does; one that is
//!    none of them fires (possible: a translated caption is accepted too).
//!
//! **What is read.** The relation by `table_relation::read_relation`; a relation not read in
//! every branch (`relationUnread`), with an `if` and no final `else`, or one step A marks as
//! differing by build (`relationConditional`), is skipped. Members not known (step A's `None`, an
//! enum whose set is not known) skip (`membersUnknown`); a filter whose `%n` argument is no
//! literal, or whose text holds a wildcard, cannot be judged (`filterUnread`).
//!
//! **Setup and tests.** A routine reached only from `Install`/`Upgrade` codeunit triggers or
//! from `Subtype = Test` codeunits is skipped (`setupOnly`): setup and test data are written as
//! literals on purpose. Read from the reverse call graph: every root the routine is reached
//! from must be one of those; any other root (a routine nothing calls, outside those codeunits)
//! keeps the site. Never a name test.

use std::collections::{HashMap, HashSet};

use al_syntax::IdentifierFoldExt;

use crate::engine::l5::confidence::to_confidence;
use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::detectors::{anchor_of, anchor_within, is_known_temp, is_known_temp_var};
use crate::engine::l5::field_writers::field_key;
use crate::engine::l5::finding::{Evidence, EvidenceStep, Finding, FixOption, id_list};
use crate::engine::l5::registry::{DetectorError, DetectorOutput, DetectorStats};
use crate::program::body::features::{FieldAccessKind, PAnchor};
use crate::program::model::role::Role;
use crate::program::model::table_relation::{PredicateKind, Relation, read_relation};
use crate::program::model::workspace::{
    FieldOf, Model, ModelField, ModelRoutine, ModelTable, enum_value_set,
    table_by_id_preferring_real,
};

pub(crate) const DETECTOR: &str = "d66-hard-coded-related-value";

/// The most routines the setup walk visits for one routine before it gives up (not setup).
const SETUP_WALK_CAP: usize = 10_000;

/// One site: a field written or filtered with string literals.
struct Site<'r> {
    /// `assign` | `setrange` | `validate` | `testfield` | `setfilter-option`.
    shape: &'static str,
    /// The record operation's id, or `assign@<line>:<col>` for an assignment (rows have no id).
    site_id: String,
    operation_id: Option<&'r str>,
    anchor: &'r PAnchor,
    table_id: Option<&'r str>,
    field: &'r str,
    temp: bool,
    /// The literal values as written (relation shapes), or the filter text (`setfilter-option`).
    values: Vec<String>,
    /// `setfilter-option`: the `%n` arguments, each its literal text when it is one.
    filter_args: Vec<Option<String>>,
}

/// The text of `raw` when it is one string literal (`'It''s'` is `It's`).
fn literal(raw: &str) -> Option<String> {
    al_syntax::ir::al_string_literal_text(raw.trim())
}

/// The sites of `r` (module doc).
fn sites_of(r: &ModelRoutine) -> Vec<Site<'_>> {
    let mut out = Vec::new();
    for a in &r.var_assignments {
        let Some(lit) = &a.rhs_string_literal else {
            continue;
        };
        // The written field: the one plain write inside the assignment statement.
        let Some((fa, _)) = r.field_access_sites().find(|(fa, _)| {
            matches!(fa.access, FieldAccessKind::Write)
                && anchor_within(&fa.source_anchor, &a.source_anchor)
        }) else {
            continue;
        };
        let rv = r
            .record_variables
            .iter()
            .find(|rv| field_key(&rv.name) == field_key(&fa.record_variable_name));
        out.push(Site {
            shape: "assign",
            site_id: format!(
                "assign@{}:{}",
                a.source_anchor.start_line, a.source_anchor.start_column
            ),
            operation_id: None,
            anchor: &a.source_anchor,
            table_id: rv.and_then(|rv| rv.table_id.as_deref()),
            field: &fa.field_name,
            temp: rv.is_some_and(|rv| is_known_temp_var(rv, r)),
            values: vec![lit.clone()],
            filter_args: Vec::new(),
        });
    }
    for op in &r.record_operations {
        let Some(args) = op.field_arguments.as_deref() else {
            continue;
        };
        let Some(field) = args.first() else {
            continue;
        };
        // The value arguments: `SetRange`'s one or two, the others' one.
        let (shape, value_args) = match op.op.fold_identifier().as_str() {
            "setrange" => ("setrange", 2),
            "validate" => ("validate", 1),
            "testfield" => ("testfield", 1),
            "setfilter" => ("setfilter-option", 1),
            _ => continue,
        };
        let values: Vec<String> = args
            .iter()
            .skip(1)
            .take(value_args)
            .filter_map(|a| literal(a))
            .collect();
        if values.is_empty() {
            continue;
        }
        out.push(Site {
            shape,
            site_id: op.id.clone(),
            operation_id: Some(op.id.as_str()),
            anchor: &op.source_anchor,
            table_id: op.table_id.as_deref(),
            field,
            temp: is_known_temp(op, r),
            values,
            filter_args: args.iter().skip(2).map(|a| literal(a)).collect(),
        });
    }
    out
}

/// Why a relation is not judged, or `None` when every relation text reads fully and covers
/// every case (module doc).
fn relation_skip(field: &ModelField, relations: &[Relation]) -> Option<&'static str> {
    if field.table_relation_conditional {
        return Some("relationConditional");
    }
    if relations.iter().any(|r| r.branches.iter().any(|b| !b.read)) {
        return Some("relationUnread");
    }
    if relations
        .iter()
        .any(|r| r.branches.iter().any(|b| !b.condition.is_empty()) && !r.final_else)
    {
        return Some("relationConditional");
    }
    None
}

/// The table a relation branch names (its target read the l4 way: `T.F` when a table `T`
/// exists, else the last segment), from `by_name` (folded table name -> table).
fn branch_table<'m>(
    target: &[String],
    by_name: &HashMap<String, &'m ModelTable>,
) -> (Option<&'m ModelTable>, Option<String>) {
    let n = target.len();
    if n >= 2
        && let Some(t) = by_name.get(&target[n - 2].fold_identifier())
    {
        return (Some(*t), Some(target[n - 1].clone()));
    }
    let last = target
        .last()
        .map(|s| s.fold_identifier())
        .unwrap_or_default();
    (by_name.get(&last).copied(), None)
}

/// The first field of `t`'s primary key, by name.
fn primary_key_field(t: &ModelTable) -> Option<&str> {
    let id = t.keys.first()?.fields.first()?.as_deref()?;
    t.fields
        .iter()
        .find(|f| f.id == id)
        .map(|f| f.name.as_str())
}

/// Whether `value` is a `const` the relation names for the field it links to (module doc).
fn relation_const(
    relations: &[Relation],
    value: &str,
    by_name: &HashMap<String, &ModelTable>,
) -> bool {
    relations.iter().flat_map(|r| &r.branches).any(|b| {
        let (table, field) = branch_table(&b.target, by_name);
        let linked = field.or_else(|| table.and_then(primary_key_field).map(str::to_string));
        let Some(linked) = linked else {
            return false;
        };
        b.filters.iter().any(|p| {
            p.kind == PredicateKind::Const
                && field_key(&p.field) == field_key(&linked)
                && p.value.trim().eq_fold_identifier(value.trim())
        })
    })
}

/// The bare tokens of a filter text, `%n` replaced by `args[n-1]`; `None` when the filter
/// cannot be judged (an argument that is no literal, a wildcard, an unclosed quote).
fn filter_tokens(text: &str, args: &[Option<String>]) -> Option<Vec<String>> {
    // Substitute the placeholders first.
    let mut s = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '%' && chars.peek().is_some_and(char::is_ascii_digit) {
            let mut n = 0usize;
            while let Some(d) = chars.peek().and_then(|d| d.to_digit(10)) {
                n = n * 10 + d as usize;
                chars.next();
            }
            s.push_str(args.get(n.checked_sub(1)?)?.as_deref()?);
        } else {
            s.push(c);
        }
    }
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = s.chars().peekable();
    let flush = |cur: &mut String, out: &mut Vec<String>| {
        let t = cur.trim();
        if !t.is_empty() {
            out.push(t.to_string());
        }
        cur.clear();
    };
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                // A quoted token: up to the closing quote, `''` read as `'`.
                loop {
                    match chars.next()? {
                        '\'' if chars.peek() == Some(&'\'') => {
                            chars.next();
                            cur.push('\'');
                        }
                        '\'' => break,
                        d => cur.push(d),
                    }
                }
            }
            '*' | '?' => return None,
            '<' | '>' | '=' | '|' | '&' | '(' | ')' | '@' => flush(&mut cur, &mut out),
            '.' if chars.peek() == Some(&'.') => {
                chars.next();
                flush(&mut cur, &mut out);
            }
            _ => cur.push(c),
        }
    }
    flush(&mut cur, &mut out);
    Some(out)
}

/// The values of a filter on a related (Code) field, judged strictly (orchestrator, ENG-741): only a
/// plain `|` list counts, each piece a plain or quoted literal or exactly one `%n` whose argument
/// is a literal (substituted as a value, never parsed). Any filter syntax (`<>`, `=`, `..`, `*`, `?`,
/// `@`, `&`, parentheses, a `%n` mixed into a piece) makes the whole filter `Err("filterSyntax")`;
/// a `%n` with no literal argument `Err("filterUnread")`. A miss rather than a false finding.
fn plain_filter_values(text: &str, args: &[Option<String>]) -> Result<Vec<String>, &'static str> {
    // Split on `|` outside quotes.
    let mut pieces = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in text.chars() {
        match c {
            '\'' => {
                quoted = !quoted;
                cur.push(c);
            }
            '|' if !quoted => pieces.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    if quoted {
        return Err("filterSyntax");
    }
    pieces.push(cur);
    let mut out = Vec::new();
    for p in pieces {
        let p = p.trim();
        if p.is_empty() {
            continue;
        }
        if let Some(n) = p.strip_prefix('%').and_then(|n| n.parse::<usize>().ok()) {
            let arg = n.checked_sub(1).and_then(|i| args.get(i));
            match arg {
                Some(Some(v)) => out.push(v.clone()),
                _ => return Err("filterUnread"),
            }
            continue;
        }
        if let Some(inner) = p.strip_prefix('\'').and_then(|q| q.strip_suffix('\'')) {
            if inner.contains('\'') && !inner.contains("''") {
                return Err("filterSyntax");
            }
            out.push(inner.replace("''", "'"));
            continue;
        }
        if p.contains(['<', '>', '=', '*', '?', '@', '&', '(', ')', '%', '\'']) || p.contains("..")
        {
            return Err("filterSyntax");
        }
        out.push(p.to_string());
    }
    Ok(out)
}

/// An Option or Enum field's valid filter values: (members, captions, ordinals).
type ValidValues = (Vec<String>, Vec<String>, Vec<i64>);

/// The valid values of an Option or Enum field, `Ok(None)` for any other field, or `Err(skip)`.
fn valid_values(
    field: &ModelField,
    ws: &crate::program::model::workspace::ModelEntities,
) -> Result<Option<ValidValues>, &'static str> {
    let ty = field.data_type.trim();
    if ty.eq_fold_identifier("option") {
        let members = field.option_members.clone().ok_or("membersUnknown")?;
        let ordinals = (0..members.len()).map(|i| i as i64).collect();
        let captions = field.option_captions.clone().unwrap_or_default();
        return Ok(Some((members, captions, ordinals)));
    }
    // `Enum "X"` / `Enum X`: the keyword is ASCII, so byte 4 is a char boundary.
    let is_enum = ty.get(..4).is_some_and(|k| k.eq_fold_identifier("enum"))
        && ty[4..].starts_with(char::is_whitespace);
    if !is_enum {
        return Ok(None);
    }
    let name = ty[4..].trim().trim_matches('"');
    let values = enum_value_set(&ws.objects, name).ok_or("membersUnknown")?;
    let mut members = Vec::new();
    let mut captions = Vec::new();
    let mut ordinals = Vec::new();
    for v in values {
        members.push(v.name.clone());
        captions.extend(v.caption.clone());
        ordinals.extend(v.ordinal);
    }
    Ok(Some((members, captions, ordinals)))
}

/// Whether a routine is reached only from setup or test code: `Unknown` when the caller walk
/// stops at its cap before it has seen every root (orchestrator, ENG-741: a site whose status is
/// unknown is skipped, counted, never reported: a miss rather than a false finding).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SetupOnly {
    Yes,
    No,
    Unknown,
}

/// The caller walk from `start` over `callers_of`, judging each root (a routine nobody calls) by
/// `setup_root` (`Some(true)`: setup or test code, `Some(false)`: other code, `None`: not known,
/// which keeps the site). `unseen` is asked at EVERY routine on the way up (ENG-312): `No` when
/// an expression al-sem does not follow may call it (a page, report or table is never setup or
/// test code; ENG-581's names in a setup codeunit's own code count too), `Unknown` when lost code may. Pure, so a test can drive it with a small `cap`.
fn setup_walk<'a>(
    start: &'a str,
    callers_of: impl Fn(&'a str) -> Vec<&'a str>,
    setup_root: impl Fn(&'a str) -> Option<bool>,
    unseen: impl Fn(&'a str) -> SetupOnly,
    cap: usize,
) -> SetupOnly {
    let mut answer = SetupOnly::Yes;
    let mut stack = vec![start];
    let mut seen: HashSet<&str> = HashSet::new();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        if seen.len() > cap {
            return SetupOnly::Unknown;
        }
        match unseen(id) {
            SetupOnly::No => return SetupOnly::No,
            SetupOnly::Unknown => answer = SetupOnly::Unknown,
            SetupOnly::Yes => {}
        }
        let callers = callers_of(id);
        if callers.is_empty() {
            if setup_root(id) != Some(true) {
                return SetupOnly::No;
            }
            continue;
        }
        stack.extend(callers);
    }
    answer
}

/// [`setup_walk`] over the model (module doc).
fn setup_only(
    r: &ModelRoutine,
    resolved: &Model,
    ctx: &DetectorContext,
    by_id: &HashMap<&str, &ModelRoutine>,
) -> SetupOnly {
    setup_walk(
        r.id.as_str(),
        |id| {
            ctx.reverse_call_graph
                .get(id)
                .map_or_else(Vec::new, |es| es.iter().map(|e| e.from.as_str()).collect())
        },
        |id| {
            let root = by_id.get(id)?;
            let obj = ctx.declaring.of(root)?;
            let subtype = obj
                .object_subtype
                .as_deref()
                .map(str::fold_identifier)
                .unwrap_or_default();
            Some(
                obj.object_type == "Codeunit"
                    && (subtype == "test"
                        || (matches!(subtype.as_str(), "install" | "upgrade")
                            && root.kind == "trigger")),
            )
        },
        |id| {
            if resolved.calls.expression_called.contains(id) {
                return SetupOnly::No;
            }
            let lost = &resolved.events.graph.lost_code;
            match by_id.get(id) {
                Some(r) if lost.may_call(r) => SetupOnly::Unknown,
                _ => SetupOnly::Yes,
            }
        },
        SETUP_WALK_CAP,
    )
}

pub fn detect_d66(
    resolved: &Model,
    ctx: &DetectorContext,
) -> Result<DetectorOutput, DetectorError> {
    let ws = &resolved.workspace;
    let fp_index = &ctx.fingerprint_index;
    let tables = table_by_id_preferring_real(&ws.tables);
    // Folded name -> table, the first in model order (deterministic when two apps share one).
    let mut by_name: HashMap<String, &ModelTable> = HashMap::new();
    for t in ws
        .tables
        .iter()
        .filter_map(|t| tables.get(t.id.as_str()).copied())
    {
        by_name.entry(t.name.fold_identifier()).or_insert(t);
    }
    let by_id: HashMap<&str, &ModelRoutine> =
        ws.routines.iter().map(|r| (r.id.as_str(), r)).collect();

    let mut findings: Vec<Finding> = Vec::new();
    let mut candidates = 0usize;
    let mut skips: HashMap<&'static str, u64> = HashMap::new();
    let mut parse_incomplete = 0u64;

    for routine in &ws.routines {
        if resolved.routine_role(routine) != Role::Primary || !routine.body_available {
            continue;
        }
        if routine.parse_incomplete {
            parse_incomplete += 1;
            continue;
        }
        let mut setup: Option<SetupOnly> = None;
        for site in sites_of(routine) {
            let relation_shape = site.shape != "setfilter-option";
            // The field, and whether the site is one D66 judges at all.
            let resolved_field = site.table_id.and_then(|t| tables.get(t)).map(|t| {
                let field = match t.field_of(site.field) {
                    FieldOf::Own(f) => Some(f),
                    // Assigned or filtered on, so it is a field; two may have two relations.
                    FieldOf::Possible(p) => match p.as_slice() {
                        [one] => Some(&one.field),
                        _ => None,
                    },
                    FieldOf::No => None,
                };
                (t, field)
            });
            let (table, field) = match resolved_field {
                None => {
                    candidates += 1;
                    *skips.entry("tableUnresolved").or_default() += 1;
                    continue;
                }
                Some((_, None)) => {
                    candidates += 1;
                    *skips.entry("fieldUnresolved").or_default() += 1;
                    continue;
                }
                Some((t, Some(f))) => (*t, f),
            };
            // A SetFilter on an Option/Enum field is judged by its members; on any other field
            // with a relation, by the relation (its tokens are the values: orchestrator, ENG-741).
            let option = if relation_shape {
                Ok(None)
            } else {
                valid_values(field, ws)
            };
            let valid = match option {
                Ok(Some(v)) => Some(Ok(v)),
                Err(skip) => Some(Err(skip)),
                Ok(None) => {
                    if field.table_relation.is_empty() {
                        continue;
                    }
                    None
                }
            };
            candidates += 1;
            let mut skip = |name: &'static str| *skips.entry(name).or_default() += 1;
            if site.temp {
                skip("tempRecord");
                continue;
            }
            if site.values.iter().all(|v| v.trim().is_empty()) {
                skip("blankLiteral");
                continue;
            }
            // What fires: (the value or token, the related table's name for the text).
            let (bad, related) = if let Some(valid) = valid {
                let (members, captions, ordinals) = match valid {
                    Ok(v) => v,
                    Err(s) => {
                        skip(s);
                        continue;
                    }
                };
                let Some(tokens) = filter_tokens(&site.values[0], &site.filter_args) else {
                    skip("filterUnread");
                    continue;
                };
                let ok = |t: &str| {
                    members
                        .iter()
                        .chain(&captions)
                        .any(|m| m.eq_fold_identifier(t))
                        || t.parse::<i64>().is_ok_and(|n| ordinals.contains(&n))
                };
                let Some(bad) = tokens.into_iter().find(|t| !ok(t.as_str())) else {
                    continue;
                };
                (bad, None)
            } else {
                let relations: Vec<Relation> = field
                    .table_relation
                    .iter()
                    .map(|t| read_relation(t))
                    .collect();
                if let Some(s) = relation_skip(field, &relations) {
                    skip(s);
                    continue;
                }
                // A filter's values are its tokens (`'HQ|MAIN'`, `'<>%1'` with a literal `%1`).
                let vals: Vec<String> = if relation_shape {
                    site.values.clone()
                } else {
                    match plain_filter_values(&site.values[0], &site.filter_args) {
                        Ok(v) => v,
                        Err(s) => {
                            skip(s);
                            continue;
                        }
                    }
                };
                let mut values = vals.iter().filter(|v| !v.trim().is_empty());
                let Some(bad) = values.find(|v| !relation_const(&relations, v.as_str(), &by_name))
                else {
                    skip("relationConst");
                    continue;
                };
                // The first branch's table names the related table in the text (every
                // branch was read, so there is one).
                let related = relations
                    .first()
                    .and_then(|r| r.branches.first())
                    .map_or_else(String::new, |b| match branch_table(&b.target, &by_name) {
                        (Some(t), _) => t.name.clone(),
                        (None, _) => b.target.last().cloned().unwrap_or_default(),
                    });
                (bad.clone(), Some(related))
            };
            match *setup.get_or_insert_with(|| setup_only(routine, resolved, ctx, &by_id)) {
                SetupOnly::Yes => {
                    skip("setupOnly");
                    continue;
                }
                SetupOnly::Unknown => {
                    skip("setupWalkCut");
                    continue;
                }
                SetupOnly::No => {}
            }
            let anchor = anchor_of(site.anchor, routine);
            let target = format!("{}.{}", table.name, field.name);
            let (root_cause, confidence, verb) = match related {
                Some(rt) => (
                    format!(
                        "{} {} {target} to the literal '{bad}', a value of {rt}: a code written \
                         into the program.",
                        routine.name,
                        match site.shape {
                            "setrange" | "setfilter-option" => "filters",
                            "testfield" => "tests",
                            _ => "sets",
                        },
                    ),
                    "likely",
                    "value",
                ),
                None => (
                    format!(
                        "{} filters {target} with '{bad}', which is not a member or caption of \
                         {target}; a translated caption would also be accepted.",
                        routine.name
                    ),
                    "possible",
                    "filter",
                ),
            };
            // A SetFilter judged by its relation keys as `setfilter`, by its members as
            // `setfilter-option`.
            let key_shape = if site.shape == "setfilter-option" && verb == "value" {
                "setfilter"
            } else {
                site.shape
            };
            let mut finding = Finding {
                id: format!("d66/{}/{}", routine.id, site.site_id),
                root_cause_key: format!("d66/{key_shape}/{}/{}", routine.id, site.site_id),
                detector: DETECTOR.to_string(),
                title: "Hard-coded value for a related field".into(),
                root_cause,
                severity: "low".to_string(),
                confidence: to_confidence(&[], confidence),
                primary_location: anchor.clone(),
                evidence_path: vec![EvidenceStep {
                    routine_id: routine.id.clone(),
                    operation_id: site.operation_id.map(str::to_string),
                    callsite_id: None,
                    loop_id: None,
                    source_anchor: anchor,
                    note: format!("{target} given the literal {verb} '{bad}'"),
                }],
                additional_paths: None,
                affected_objects: id_list(vec![routine.object_id.clone()]),
                affected_tables: id_list(vec![table.id.clone()]),
                fix_options: vec![FixOption {
                    description: "Read the value from setup or a parameter, or name it in one \
                                  place."
                        .into(),
                    safety: "high".into(),
                }],
                provenance: vec![Evidence {
                    source: "tree-sitter",
                    note: None,
                }],
                actionable_anchor: None,
                fingerprint: None,
                event_kind: None,
                cross_extension_subscribers: None,
                cohort_contexts: None,
                loose_subject: None,
            };
            finding.fingerprint = Some(fp_index.fingerprint_of(&finding));
            findings.push(finding);
        }
    }

    findings.sort_by(|a, b| a.id.cmp(&b.id));
    let emitted = findings.len();
    let mut stats = DetectorStats::new(DETECTOR, candidates, emitted);
    stats.add_skip("parseIncomplete", parse_incomplete);
    // Every counted skip, straight from the map (a fixed name list here dropped `filterSyntax`
    // and `setupWalkCut`); `skipped` is a BTreeMap, so the order stays sorted.
    for (name, n) in skips {
        stats.add_skip(name, n);
    }
    Ok(DetectorOutput::no_diag(findings, stats))
}

#[cfg(test)]
mod tests {
    use super::filter_tokens;
    use super::{SetupOnly, plain_filter_values, setup_walk};

    /// ENG-741 (orchestrator): a filter on a related field counts only as a plain `|` list of
    /// literals; any filter syntax skips the whole filter, never reads part of it as a value.
    #[test]
    fn plain_filter_values_refuse_filter_syntax() {
        let none: &[Option<String>] = &[];
        let ok = |t: &str, a: &[Option<String>]| plain_filter_values(t, a).unwrap();
        assert_eq!(ok("HQ", none), ["HQ"]);
        assert_eq!(ok("HQ|NORTH", none), ["HQ", "NORTH"]);
        assert_eq!(ok("'A|B'|C", none), ["A|B", "C"]);
        assert_eq!(ok("'It''s'", none), ["It's"]);
        assert_eq!(ok("%1|NORTH", &[Some("EAST".into())]), ["EAST", "NORTH"]);
        // A substituted argument is a value, never parsed: 'A*' as an argument is the text A*.
        assert_eq!(ok("%1", &[Some("A*".into())]), ["A*"]);
        for syntax in [
            "A*", "N*|EAST", "10..20", "<>X", "@abc", "A&B", "(A|B)", "=X", "A?", "X%1", "'open",
        ] {
            assert_eq!(
                plain_filter_values(syntax, &[Some("Z".into())]),
                Err("filterSyntax"),
                "{syntax}"
            );
        }
        assert_eq!(plain_filter_values("%1", &[None]), Err("filterUnread"));
        assert_eq!(
            plain_filter_values("%2", &[Some("A".into())]),
            Err("filterUnread")
        );
    }

    /// ENG-741 (orchestrator): the setup-only walk answers `Unknown` when it hits its cap before
    /// every root is judged, and the detector skips such a site (`setupWalkCut`), never reports it.
    /// Graph: a <- b <- c (c a root); d is a root of its own. Roots: c setup, d not.
    #[test]
    fn setup_walk_is_unknown_when_cut() {
        let callers = |id: &'static str| -> Vec<&'static str> {
            match id {
                "a" => vec!["b"],
                "b" => vec!["c"],
                "x" => vec!["c", "d"],
                _ => vec![],
            }
        };
        let setup = |id: &'static str| -> Option<bool> {
            match id {
                "c" => Some(true),
                "d" => Some(false),
                _ => None,
            }
        };
        // Every root judged: only setup roots -> Yes; one other root -> No.
        let seen = |_: &'static str| SetupOnly::Yes;
        assert_eq!(setup_walk("a", callers, setup, seen, 10), SetupOnly::Yes);
        assert_eq!(setup_walk("x", callers, setup, seen, 10), SetupOnly::No);
        // The cap reached before the root: Unknown, whatever the root would have said.
        assert_eq!(setup_walk("a", callers, setup, seen, 2), SetupOnly::Unknown);
        // ENG-312: asked on the way up (`b` has a caller), not only at the root. A page
        // expression decides `No`; lost code only where no other root does.
        let at_b =
            |is: SetupOnly| move |id: &'static str| if id == "b" { is } else { SetupOnly::Yes };
        let walk = |start, is| setup_walk(start, callers, setup, at_b(is), 10);
        assert_eq!(walk("a", SetupOnly::No), SetupOnly::No);
        assert_eq!(walk("a", SetupOnly::Unknown), SetupOnly::Unknown);
        assert_eq!(
            setup_walk("x", callers, setup, |_| SetupOnly::Unknown, 10),
            SetupOnly::No
        );
    }

    /// The filter tokenizer: operators split, quotes keep a token whole, `%n` takes its
    /// literal argument, and a wildcard or a non-literal argument cannot be judged.
    #[test]
    fn filter_tokens_read_every_shape() {
        let s = |v: &[&str]| Some(v.iter().map(|x| x.to_string()).collect::<Vec<_>>());
        assert_eq!(filter_tokens("Open", &[]), s(&["Open"]));
        assert_eq!(filter_tokens("<>Open|Closed", &[]), s(&["Open", "Closed"]));
        assert_eq!(filter_tokens("1..3", &[]), s(&["1", "3"]));
        assert_eq!(
            filter_tokens("'In Progress'|@open", &[]),
            s(&["In Progress", "open"])
        );
        assert_eq!(
            filter_tokens("%1|%2", &[Some("A".into()), Some("B".into())]),
            s(&["A", "B"])
        );
        assert_eq!(filter_tokens("%1", &[None]), None, "a non-literal argument");
        assert_eq!(
            filter_tokens("%2", &[Some("A".into())]),
            None,
            "a missing argument"
        );
        assert_eq!(filter_tokens("Op*", &[]), None, "a wildcard");
        assert_eq!(filter_tokens("?pen", &[]), None, "a one-character wildcard");
        assert_eq!(filter_tokens("'Open", &[]), None, "an unclosed quote");
        assert_eq!(filter_tokens("", &[]), s(&[]));
    }
}
