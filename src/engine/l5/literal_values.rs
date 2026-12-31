//! r3 E1: Integer, Option, Enum, built-in option, Text and Code values in the
//! literal reach (n10; ENG-30).
//!
//! A `case` over a parameter runs only the arm of the value passed, so the
//! effects only the other arms reach are not that caller's. The value and the
//! labels may have different types: an `Option` member passed as an Integer.
//!
//! **Value domain.** A bound parameter holds a finite set of concrete values
//! ([`VSet`]); a parameter with no entry in the bindings is UNKNOWN. Each
//! search state is one route's bindings, so an unknown argument on one route
//! never inherits another route's literal, and an effect is ruled out only when
//! no reached state lets it run (the reach's own rule).
//!
//! **What binds a parameter.** A parameter is USABLE ([`value_frame`]) when it
//! is by value, of type Integer, BigInteger, Option, Enum, a built-in option
//! type (`Verbosity`, `TelemetryScope`, …), Text or Code ([`domain_of`]); never
//! assigned (compound assignment and an element write `T[1] := c` included);
//! never a `for`/`foreach` variable; and every call it is passed to is a known
//! routine taking it by value, or a platform method that does not write it
//! (for Text and Code one of `literal_reach`'s read-only functions, else one
//! other than `Evaluate` and `Clear`; a call the resolver did not resolve
//! makes it unusable). A call binds it when its argument is an integer or text
//! literal, a label ([`resolve_label`]), or the caller's own bound parameter.
//!
//! **Comparison.** Values are kept in the domain of the parameter
//! ([`Domain`]): an Integer or Option parameter holds ordinals (an Option
//! member's position, blank members counted); an Enum or built-in option
//! parameter holds (type name, member name); a Text parameter holds its text
//! as written, a Code parameter its text trimmed and upper case (an `if`
//! label on Code only when that leaves it unchanged: [`Domain::Code`]); only
//! ASCII text. An Enum label against an Integer or Option parameter, an
//! Integer against an Enum parameter, a label of another enum, or a text
//! against a number or enum (or the reverse), is a conversion this module does
//! not model: the label is unresolved.
//!
//! **Where it prunes.** `case P of`, `if P = L`, `if P <> L`, `if P in [..]`
//! (and an `if … then exit;` of those for what follows it): an arm is dead
//! only when every label in it resolved and none matches; one unresolved label
//! keeps its arm AND the `else` live; the `else` is dead only when every bound
//! value matches a resolved label of some arm. A `case` with no `else` guards
//! nothing after it.

use super::Bindings;
use crate::engine::l4::param_guard::{is_exit_only, loop_vars};
use crate::program::body::features::{PCFNNode, ValueFact, ValueLabel};
use crate::program::model::workspace::{FieldOf, LabelOwner, ModelRoutine, ModelTable};
use al_syntax::IdentifierFoldExt;
use std::collections::HashMap;
use std::sync::Arc;

/// One concrete value, in the domain of the parameter it binds or tests.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum Val {
    /// An Integer's value, or an Option's ordinal (blank members counted).
    Int(i64),
    /// An Enum value: (enum name, value name), both folded. A value name
    /// identifies the value within its enum and every extension of it, so a
    /// value is compared by name; the IR carries no value numbers.
    Enum(Arc<str>, Arc<str>),
    /// r3 E2: a Boolean (the within-routine flow's values only; no E1 frame
    /// binds one).
    Bool(bool),
    /// Round-4 literal routes: the static type a `Variant` holds, as the
    /// type keyword folded (`record`, `recordref`, `codeunit`, …; see
    /// [`variant_test`]). The within-routine flow's values only.
    Type(Arc<str>),
    /// ENG-30: a Text value, or a Code value (already trimmed and upper
    /// case: [`to_code`]). ASCII only ([`in_domain`]).
    Text(Arc<str>),
}

/// A text as a Code value holds it: leading and trailing spaces dropped,
/// letters upper case (measured on BC 28.4: a `Code[20]` parameter given
/// `' ab '` matches the arm `'AB'`). ASCII input only.
fn to_code(s: &str) -> String {
    s.trim_matches(' ').to_ascii_uppercase()
}

/// The static types whose `Variant` type tests [`variant_test`] decides.
/// Others (Text and Code, whose tests overlap; numbers; an enum or option
/// value) stay unknown.
const DECIDED_TYPES: &[&str] = &[
    "record",
    "recordref",
    "recordid",
    "fieldref",
    "codeunit",
    "guid",
    "boolean",
    "date",
    "time",
    "datetime",
];

/// The static type a variable of declared type `type_text` gives a `Variant`
/// it is passed to ([`Val::Type`]): its type keyword, folded, when
/// [`variant_test`] decides tests of it; `None` otherwise.
pub(super) fn variant_type_of(type_text: &str) -> Option<Val> {
    variant_type_name(type_text).map(|k| Val::Type(Arc::from(k)))
}

/// [`variant_type_of`]'s keyword (also read by the rules across calls).
pub(crate) fn variant_type_name(type_text: &str) -> Option<&'static str> {
    let t = type_text.trim();
    let kw: String = t
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect::<String>()
        .fold_identifier();
    // A whole keyword: `Record "X"` and `Record X temporary`, not
    // `RecordRefWrapper`.
    let rest = &t[kw.len()..];
    if !(rest.is_empty() || rest.starts_with(|c: char| c.is_whitespace() || c == '"')) {
        return None;
    }
    DECIDED_TYPES.iter().copied().find(|d| *d == kw.as_str())
}

/// Whether the `Variant` type test `method` (folded, `isrecord`, …) holds
/// for a Variant holding static type `ty` ([`DECIDED_TYPES`]); `None` for a
/// method this module does not know, or a type it does not decide.
pub(crate) fn variant_test(method: &str, ty: &str) -> Option<bool> {
    if !DECIDED_TYPES.contains(&ty) {
        return None;
    }
    let tested = match method {
        "isrecord" => "record",
        "isrecordref" => "recordref",
        "isrecordid" => "recordid",
        "isfieldref" => "fieldref",
        "iscodeunit" => "codeunit",
        "isguid" => "guid",
        "isboolean" => "boolean",
        "isdate" => "date",
        "istime" => "time",
        "isdatetime" => "datetime",
        // A test of a type this module does not track (IsText, IsInteger,
        // IsJsonObject, …) is false for every type it does: each of those
        // holds a value of exactly its own type.
        m if VARIANT_TESTS.contains(&m) => return Some(false),
        _ => return None,
    };
    Some(ty == tested)
}

/// Every `Variant.Is…` method of AL (folded), the ones [`variant_test`]
/// matches by name included.
pub(crate) const VARIANT_TESTS: &[&str] = &[
    "isrecord",
    "isrecordref",
    "isrecordid",
    "isfieldref",
    "iscodeunit",
    "isguid",
    "isboolean",
    "isdate",
    "istime",
    "isdatetime",
    "isaction",
    "isautomation",
    "isbiginteger",
    "isbinary",
    "ischar",
    "isclienttype",
    "iscode",
    "isdateformula",
    "isdecimal",
    "isdefaultlayout",
    "isdictionary",
    "isdotnet",
    "isduration",
    "isexecutionmode",
    "isfile",
    "isfilterpagebuilder",
    "isinstream",
    "isinteger",
    "isjsonarray",
    "isjsonobject",
    "isjsontoken",
    "isjsonvalue",
    "islist",
    "isnotification",
    "isobjecttype",
    "isoption",
    "isoutstream",
    "isreportformat",
    "issecurityfiltering",
    "istableconnectiontype",
    "istestpermissions",
    "istext",
    "istextbuilder",
    "istextconstant",
    "istextencoding",
    "istransactiontype",
    "iswidechar",
    "isxmlattribute",
    "isxmlcdata",
    "isxmlcomment",
    "isxmldeclaration",
    "isxmldocument",
    "isxmldocumenttype",
    "isxmlelement",
    "isxmlnamespacemanager",
    "isxmlnametable",
    "isxmlnode",
    "isxmlnodelist",
    "isxmlprocessinginstruction",
    "isxmlreadoptions",
    "isxmltext",
    "isxmlwriteoptions",
];

/// An `Interface "I"` (or `Interface Ns."I"`) type's interface name, folded
/// (last segment).
pub(super) fn interface_name(type_text: &str) -> Option<Arc<str>> {
    let rest = after_keyword(type_text, "interface")?;
    let last = split_outside_quotes(rest, '.').pop()?;
    let name = fold(last);
    (!name.is_empty()).then(|| Arc::from(name))
}

/// A finite set of values, sorted and distinct.
pub(super) type VSet = Arc<[Val]>;

/// The domain a parameter's values are compared in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Domain {
    /// Integer, BigInteger or Option: ordinals.
    Int,
    /// Enum of this name (folded, last namespace segment), or a built-in
    /// option type of this name.
    Enum(Arc<str>),
    /// ENG-30: Text (`Text`, `Text[n]`): values compared exactly, case and
    /// spaces counting (BC 28.4 on Linux and 28.0 on Windows, ENG-133: `'ABC'`
    /// takes the `'ABC'` arm, not `'abc'`; `'ab '` is not `'ab'`).
    Text,
    /// ENG-30: Code (`Code[n]`): a value is held as [`to_code`] gives it. A
    /// `case` arm or `in` label is converted the same way; an `=` / `<>`
    /// label is compared as written (measured as for [`Domain::Text`]: `'ABC'`
    /// takes the arm `'abc'` and is `in ['abc']`, but `'ABC' = 'abc'` is
    /// false). An `if` label conversion would change is unresolved until the
    /// IR tells `in` from `=` (ENG-132).
    Code,
}

/// A value requirement in one routine's frame: (parameter index, whether the
/// value must be IN the set (else NOT in it), the set).
pub(super) type ValueReq = (u32, bool, VSet);

/// One routine's value frame: its usable value parameters and, per operation
/// or call-site id, the requirements for it to run.
#[derive(Debug, Default)]
pub(super) struct ValueFrame {
    pub usable: Vec<(u32, Domain)>,
    pub by_site: HashMap<String, Vec<ValueReq>>,
}

pub(super) fn fold(s: &str) -> String {
    let t = s.trim();
    let inner = t
        .strip_prefix('"')
        .and_then(|x| x.strip_suffix('"'))
        .map(|x| x.replace("\"\"", "\""))
        .unwrap_or_else(|| t.to_string());
    al_syntax::fold_identifier(inner.trim())
}

/// Split `s` at `sep` outside double quotes.
fn split_outside_quotes(s: &str, sep: char) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut in_quotes = false;
    for (i, c) in s.char_indices() {
        if c == '"' {
            in_quotes = !in_quotes;
        } else if c == sep && !in_quotes {
            out.push(&s[start..i]);
            start = i + c.len_utf8();
        }
    }
    out.push(&s[start..]);
    out
}

/// Whether a directive (`#if`, `#pragma`, ...) stands in a declaration's type: which members an option
/// has, and so their numbers, may differ by build. The `#` of a quoted name is none.
pub(super) fn holds_directive(type_text: &str) -> bool {
    split_outside_quotes(type_text, '#').len() > 1
}

/// The text after the type keyword `kw` (case-insensitive), when `t` starts
/// with it as a whole word. `None` when the type text holds a comment (it is the raw
/// declaration text): a comma in it would shift every ordinal after it (sol r1 on ENG-493).
fn after_keyword<'t>(t: &'t str, kw: &str) -> Option<&'t str> {
    if split_outside_quotes(t, '/').len() > 1 {
        return None;
    }
    let t = t.trim();
    let head = t.get(..kw.len())?;
    if !head.eq_fold_identifier(kw) {
        return None;
    }
    let rest = &t[kw.len()..];
    match rest.chars().next() {
        None => Some(""),
        Some(c) if c.is_whitespace() || c == '"' => Some(rest.trim()),
        _ => None,
    }
}

/// An `Option a,b,,c` type's members, folded, blank ones kept in place.
/// `None` for any other type.
pub(super) fn option_members(type_text: &str) -> Option<Vec<String>> {
    let rest = after_keyword(type_text, "option")?;
    if rest.is_empty() {
        return Some(Vec::new());
    }
    Some(
        split_outside_quotes(rest, ',')
            .into_iter()
            .map(fold)
            .collect(),
    )
}

/// An `Enum "X"` (or `Enum Ns."X"`) type's enum name, folded (last segment).
pub(super) fn enum_name(type_text: &str) -> Option<Arc<str>> {
    let rest = after_keyword(type_text, "enum")?;
    let last = split_outside_quotes(rest, '.').pop()?;
    let name = fold(last);
    (!name.is_empty()).then(|| Arc::from(name))
}

/// The domain of a parameter of type `type_text`; `None` when the type is
/// none of Integer, BigInteger, Option, Enum, a built-in option type, Text or
/// Code.
pub(super) fn domain_of(type_text: &str) -> Option<Domain> {
    let t = type_text.trim();
    if t.eq_fold_identifier("integer") || t.eq_fold_identifier("biginteger") {
        return Some(Domain::Int);
    }
    if option_members(t).is_some() {
        return Some(Domain::Int);
    }
    if let Some(name) = builtin_option(t) {
        return Some(Domain::Enum(name));
    }
    if let Some(d) = text_domain(t) {
        return Some(d);
    }
    enum_name(t).map(Domain::Enum)
}

/// `Text`, `Text[n]` or `Code[n]` (`Code` too): [`Domain::Text`] or
/// [`Domain::Code`]. Not `TextBuilder`, `TextConst` or `Code Coverage`.
fn text_domain(t: &str) -> Option<Domain> {
    let folded = t.fold_identifier();
    let len_or_end = |rest: &str| {
        let rest = rest.trim_start();
        rest.is_empty() || rest.starts_with('[')
    };
    if let Some(rest) = folded.strip_prefix("text") {
        return len_or_end(rest).then_some(Domain::Text);
    }
    folded
        .strip_prefix("code")
        .filter(|r| len_or_end(r))
        .map(|_| Domain::Code)
}

/// A built-in option type (`Verbosity`, `TelemetryScope`, `ObjectType`, …;
/// `arg_dispatch::BUILTIN_OPTION_TYPES`), folded. Its values are compared
/// by member name, as an enum's are: a `case` on one takes only `T::M`
/// labels (alc 18.0.41: an integer label is AL0122), and the compiler gives
/// every member its own ordinal (ENG-30, read from its type symbols for all
/// 26 types), so two names never denote one value. `T::M` resolves to
/// [`Val::Enum`]`(t, m)` ([`resolve_label`]'s no-variable path).
fn builtin_option(type_text: &str) -> Option<Arc<str>> {
    let t = type_text.trim().fold_identifier();
    crate::program::resolve::arg_dispatch::BUILTIN_OPTION_TYPES
        .contains(&t.as_str())
        .then(|| Arc::from(t))
}

/// `v` in domain `d` after AL's conversion, when this module models it.
pub(super) fn in_domain(v: &Val, d: &Domain) -> Option<Val> {
    match (v, d) {
        (Val::Int(n), Domain::Int) => Some(Val::Int(*n)),
        (Val::Enum(e, m), Domain::Enum(want)) if e == want => {
            Some(Val::Enum(Arc::clone(e), Arc::clone(m)))
        }
        // ASCII only: `case` and `in` take `æ` for `ae` and `ß` for `ss` on
        // Windows, and BC on Linux does not (ENG-133).
        (Val::Text(s), Domain::Text) if s.is_ascii() => Some(Val::Text(Arc::clone(s))),
        (Val::Text(s), Domain::Code) if s.is_ascii() => Some(Val::Text(Arc::from(to_code(s)))),
        _ => None,
    }
}

/// An `=` / `<>` label (or one the IR cannot tell from an `in` label) in
/// domain `d`: on Code, only a label [`to_code`] leaves as it is, where the
/// written and the converted comparison agree (module doc of [`Domain::Code`]);
/// otherwise [`in_domain`].
fn in_domain_test(v: &Val, d: &Domain) -> Option<Val> {
    match (v, d) {
        (Val::Text(s), Domain::Code) if to_code(s) != **s => None,
        _ => in_domain(v, d),
    }
}

/// A label `V::M` on a variable or field of type `type_text`: the Option
/// member's ordinal, or the Enum value.
fn typed_label(type_text: &str, member: &str) -> Option<Val> {
    if let Some(ms) = option_members(type_text) {
        return ms
            .iter()
            .position(|m| m == member)
            .map(|i| Val::Int(i64::try_from(i).expect("an option ordinal fits i64")));
    }
    if let Some(t) = builtin_option(type_text) {
        return Some(Val::Enum(t, Arc::from(member)));
    }
    enum_name(type_text).map(|e| Val::Enum(e, Arc::from(member)))
}

/// ENG-345: a loaded table's folded name -> its number; `None` for a name two loaded tables
/// with different numbers have (two namespaces).
pub(super) type TableNumbers = HashMap<String, Option<i64>>;

/// [`TableNumbers`] of the model's tables. A `tableextension` stub is no table of its own.
pub(super) fn table_numbers(tables: &[ModelTable]) -> TableNumbers {
    let mut out = TableNumbers::new();
    for t in tables.iter().filter(|t| !t.is_extension_stub) {
        out.entry(fold(&t.name))
            .and_modify(|n| {
                if *n != Some(t.table_number) {
                    *n = None;
                }
            })
            .or_insert(Some(t.table_number));
    }
    out
}

/// What a label means in routine `r`'s scope (`tables`: the model's tables
/// by id, a real table preferred over an extension stub):
/// - an integer literal is itself, a text literal its text ([`Val::Text`],
///   converted per domain by [`in_domain`]);
/// - `Enum::"X"::M` is enum `X`'s value `M`;
/// - `V::M`, `V` an Option- or Enum-typed parameter, local, named return value
///   or global of `r` (or, in an extension, a `protected var` of its base), is
///   `M`'s ordinal (blank members counted) or the enum value; with no variable
///   `V`, a field `V` of the implicit `Rec`, as below. A variable that some build
///   lacks is read as if every build had it, and a declaration of the routine's own
///   that isn't listed is not seen (ENG-1313);
/// - `R.F::M`, `R` a record variable of known table whose field `F` is an
///   Enum (or an Option whose members the model knows), likewise;
/// - ENG-345: `Database::T` is `T`'s number (`numbers`: [`table_numbers`]).
///
/// `None` when the label is not one of these or does not resolve (an Option
/// member the type does not list, a field the table does not have).
pub(super) fn resolve_label(
    r: &ModelRoutine,
    tables: &HashMap<&str, &ModelTable>,
    numbers: &TableNumbers,
    l: &ValueLabel,
) -> Option<Val> {
    let (path, member) = match l {
        ValueLabel::Int(n) => return Some(Val::Int(*n)),
        ValueLabel::Text(s) => return Some(Val::Text(Arc::from(s.as_str()))),
        ValueLabel::Table(t) => return numbers.get(t).copied().flatten().map(Val::Int),
        ValueLabel::Qualified { path, member } => (path, member.as_str()),
    };
    if path.len() >= 2 && path[0] == "enum" {
        let e = path.last()?;
        return Some(Val::Enum(Arc::from(e.as_str()), Arc::from(member)));
    }
    let field_of = |table_id: Option<&str>, field: &str| -> Option<Val> {
        let t = tables.get(table_id?)?;
        match t.find_field(|f| fold(&f.name) == field) {
            FieldOf::Own(f) => typed_label(&f.data_type, member),
            // ENG-1201: which extension's field it is, so which value, is not known.
            FieldOf::Possible(_) | FieldOf::No => None,
        }
    };
    match path.as_slice() {
        [v] => {
            // ENG-493: an extension's base `protected var`s are in scope too, after the
            // routine's own variables and its object's globals.
            match r.variables.label_owner(|name| fold(name) == *v) {
                LabelOwner::Typed(ty) | LabelOwner::InSomeBuild(ty) => {
                    return typed_label(ty, member);
                }
                LabelOwner::NoVariable | LabelOwner::MaybeField => {}
            }
            // Round-4 literal routes: `"Enum Name"::Value` (no `Enum::`) names
            // the enum's value when no variable and no field of the implicit
            // `Rec` has that name (a Rec whose table is not loaded could have
            // such a field: then nothing is concluded).
            let enum_value = || Some(Val::Enum(Arc::from(v.as_str()), Arc::from(member)));
            let Some(rec) = r.record_variables.iter().find(|x| x.is_implicit_rec) else {
                return enum_value();
            };
            let table = tables.get(rec.table_id.as_deref()?)?;
            // The field wins over the enum (alc 18.0.41).
            match table.find_field(|f| fold(&f.name) == *v) {
                FieldOf::Own(f) => typed_label(&f.data_type, member),
                FieldOf::Possible(_) => None,
                FieldOf::No => enum_value(),
            }
        }
        [rv, f] => {
            let rec = r.record_variables.iter().find(|x| fold(&x.name) == *rv)?;
            field_of(rec.table_id.as_deref(), f)
        }
        _ => None,
    }
}

/// The labels in domain `d`, sorted and distinct; `None` when one does not
/// resolve or converts to no value of `d`.
fn label_set(
    labels: &[Option<ValueLabel>],
    d: &Domain,
    resolve: &dyn Fn(&ValueLabel) -> Option<Val>,
    convert: fn(&Val, &Domain) -> Option<Val>,
) -> Option<Vec<Val>> {
    let mut out = labels
        .iter()
        .map(|l| l.as_ref().and_then(resolve).and_then(|v| convert(&v, d)))
        .collect::<Option<Vec<Val>>>()?;
    out.sort();
    out.dedup();
    Some(out)
}

/// ENG-1303: what a routine's conditions say in a run where its parameter `name` (folded), which it
/// never changes, holds one value of `domain`.
pub(crate) struct Fixed<'a> {
    pub(super) name: &'a str,
    pub(super) domain: &'a Domain,
    pub(super) resolve: &'a dyn Fn(&ValueLabel) -> Option<Val>,
    /// `None`: a value that no label of the routine names.
    pub(super) value: Option<&'a Val>,
}

impl Fixed<'_> {
    fn is_in(&self, labels: &[Val]) -> bool {
        self.value.is_some_and(|v| labels.contains(v))
    }

    fn arm_labels(&self, labels: &[Option<ValueLabel>]) -> Option<Vec<Val>> {
        label_set(labels, self.domain, self.resolve, in_domain)
    }

    fn test_labels(&self, labels: &[Option<ValueLabel>]) -> Option<Vec<Val>> {
        label_set(labels, self.domain, self.resolve, in_domain_test)
    }

    /// Whether the condition of the `if` `node` holds; `None` when the value doesn't tell.
    pub(crate) fn holds(&self, node: &PCFNNode) -> Option<bool> {
        match node.value_fact()? {
            ValueFact::Test {
                name,
                equal,
                labels,
            } if name == self.name => Some(self.is_in(&self.test_labels(labels)?) == *equal),
            _ => None,
        }
    }

    /// The arm of the `case` `node` that runs (`Some(None)`: none does); `None` when the value
    /// doesn't tell, because an arm before it has a label that isn't read.
    pub(crate) fn arm<'n>(&self, node: &'n PCFNNode) -> Option<Option<&'n PCFNNode>> {
        match node.value_fact()? {
            ValueFact::CaseOn(name) if name == self.name => {}
            _ => return None,
        }
        let mut otherwise = None;
        for arm in node.children.iter().flatten() {
            if arm.is_case_else() {
                otherwise = Some(arm);
                continue;
            }
            let Some(ValueFact::Arm(labels)) = arm.value_fact() else {
                return None;
            };
            if self.is_in(&self.arm_labels(labels)?) {
                return Some(Some(arm));
            }
        }
        Some(otherwise)
    }

    /// Every value that a label under `node` names for the parameter.
    pub(super) fn named(&self, node: &PCFNNode, out: &mut Vec<Val>) {
        match node.value_fact() {
            Some(ValueFact::CaseOn(name)) if name == self.name => {
                for arm in node.children.iter().flatten() {
                    if let Some(ValueFact::Arm(labels)) = arm.value_fact() {
                        out.extend(self.arm_labels(labels).unwrap_or_default());
                    }
                }
            }
            Some(ValueFact::Test { name, labels, .. }) if name == self.name => {
                out.extend(self.test_labels(labels).unwrap_or_default());
            }
            _ => {}
        }
        for n in (node.condition_leaves.iter())
            .chain(&node.children)
            .chain(&node.else_children)
            .flatten()
        {
            self.named(n, out);
        }
    }
}

/// Whether no value of `held` meets a requirement that it be (or not be) in
/// `set` (both sorted).
pub(super) fn violates(held: &[Val], must_be_in: bool, set: &[Val]) -> bool {
    let in_set = |v: &Val| set.binary_search(v).is_ok();
    if must_be_in {
        !held.iter().any(in_set)
    } else {
        held.iter().all(in_set)
    }
}

pub(super) fn contradicts(reqs: &[ValueReq], b: &Bindings) -> bool {
    reqs.iter().any(|(i, must_be_in, set)| {
        b.values
            .iter()
            .any(|(j, held)| j == i && violates(held, *must_be_in, set))
    })
}

/// `r`'s value frame (module doc). `passes_by_value(callsite_id, argument
/// index)` says whether the call passes that argument by value to a known
/// callee or to a platform method that does not write it (the compiler's
/// var-ness, for every type: ENG-135); `resolve` reads a label in `r`'s scope.
/// `None` when `r` has no usable value parameter.
/// The parameters row `r` provably never changes, of any type: by-value, never assigned, not a
/// loop variable, and passed to no call that may write it (the rules of [`value_frame`] without
/// its domain). A caller forwards a parameter's ENTRY value to a callee only when it is one of
/// these (sol, ENG-135: a value the flow or G34 bound on entry and the routine then changed).
/// A row with no statement tree keeps none.
pub(super) fn kept_params(
    r: &ModelRoutine,
    passes_by_value: impl Fn(&str, u32) -> bool,
) -> Vec<u32> {
    let Some(tree) = r.statement_tree.as_ref() else {
        return Vec::new();
    };
    let mut loops = Vec::new();
    loop_vars(tree, &mut loops);
    r.parameters
        .iter()
        .filter(|p| {
            let name = fold(&p.name);
            !p.is_var
                && !r.var_assignments.iter().any(|a| fold(&a.lhs_name) == name)
                && !loops.contains(&name)
                && !crate::engine::l4::param_guard::passes_param_unsafely(r, p, &passes_by_value)
        })
        .map(|p| p.index)
        .collect()
}

pub(super) fn value_frame(
    r: &ModelRoutine,
    passes_by_value: impl Fn(&str, u32) -> bool,
    resolve: &dyn Fn(&ValueLabel) -> Option<Val>,
) -> Option<ValueFrame> {
    let tree = r.statement_tree.as_ref()?;
    // As the guard frame: a routine opaque to names (a `with`) has no value frame (sol r5).
    if crate::program::body::features::names_opaque(Some(tree), r.body_available) {
        return None;
    }
    let mut loops = Vec::new();
    loop_vars(tree, &mut loops);
    let mut usable: HashMap<String, (u32, Domain)> = HashMap::new();
    for p in &r.parameters {
        if p.is_var {
            continue;
        }
        let Some(d) = domain_of(&p.type_text) else {
            continue;
        };
        let name = fold(&p.name);
        if r.var_assignments.iter().any(|a| fold(&a.lhs_name) == name) || loops.contains(&name) {
            continue;
        }
        if crate::engine::l4::param_guard::passes_param_unsafely(r, p, &passes_by_value) {
            continue;
        }
        usable.insert(name, (p.index, d));
    }
    if usable.is_empty() {
        return None;
    }
    let mut by_site: HashMap<String, Vec<ValueReq>> = HashMap::new();
    let cx = ValueWalk {
        usable: &usable,
        resolve,
    };
    walk(tree, &[], &cx, &mut by_site);
    crate::engine::l4::param_guard::alias_error_ops(r, &mut by_site);
    let mut usable: Vec<(u32, Domain)> = usable.into_values().collect();
    usable.sort_by_key(|(i, _)| *i);
    Some(ValueFrame { usable, by_site })
}

struct ValueWalk<'a> {
    usable: &'a HashMap<String, (u32, Domain)>,
    resolve: &'a dyn Fn(&ValueLabel) -> Option<Val>,
}

/// An `if` node's requirements for its THEN branch and for its ELSE branch
/// (also what follows an `if … then exit;`): both empty unless its condition
/// is a [`ValueFact::Test`] of a usable parameter whose every label resolves.
fn if_reqs(node: &PCFNNode, cx: &ValueWalk) -> (Vec<ValueReq>, Vec<ValueReq>) {
    if node.kind != "if" {
        return (Vec::new(), Vec::new());
    }
    let Some(ValueFact::Test {
        name,
        equal,
        labels,
    }) = node.value_fact()
    else {
        return (Vec::new(), Vec::new());
    };
    let Some((p, d)) = cx.usable.get(name) else {
        return (Vec::new(), Vec::new());
    };
    match label_set(labels, d, cx.resolve, in_domain_test) {
        Some(set) => {
            let set: VSet = set.into();
            (
                vec![(*p, *equal, Arc::clone(&set))],
                vec![(*p, !*equal, set)],
            )
        }
        None => (Vec::new(), Vec::new()),
    }
}

fn with(reqs: &[ValueReq], extra: &[ValueReq]) -> Vec<ValueReq> {
    let mut r = reqs.to_vec();
    r.extend(extra.iter().cloned());
    r
}

fn walk_list(
    nodes: &[PCFNNode],
    reqs: &[ValueReq],
    cx: &ValueWalk,
    by_site: &mut HashMap<String, Vec<ValueReq>>,
) {
    let mut reqs = reqs.to_vec();
    for n in nodes {
        walk(n, &reqs, cx, by_site);
        // `if <test> then exit;` (no else): what follows runs only when the
        // test fails.
        if n.kind == "if" && n.else_children.is_none() && is_exit_only(n.children.as_ref()) {
            reqs.extend(if_reqs(n, cx).1);
        }
    }
}

fn walk(
    node: &PCFNNode,
    reqs: &[ValueReq],
    cx: &ValueWalk,
    by_site: &mut HashMap<String, Vec<ValueReq>>,
) {
    if !reqs.is_empty() {
        for id in [&node.operation_id, &node.callsite_id]
            .into_iter()
            .flatten()
        {
            by_site.insert(id.clone(), reqs.to_vec());
        }
    }
    // Calls and operations in a condition run before a branch is chosen.
    for l in node.condition_leaves.iter().flatten() {
        walk(l, reqs, cx, by_site);
    }
    let on = match node.value_fact() {
        Some(ValueFact::CaseOn(name)) if node.kind == "case" => cx.usable.get(name),
        _ => None,
    };
    if let Some((p, d)) = on {
        let branches: Vec<&PCFNNode> = node.children.iter().flatten().collect();
        // Each non-else arm's label set; `None` when one label is unresolved.
        let arms: Vec<Option<Vec<Val>>> = branches
            .iter()
            .filter(|b| !b.is_case_else())
            .map(|b| match b.value_fact() {
                Some(ValueFact::Arm(labels)) => label_set(labels, d, cx.resolve, in_domain),
                _ => None,
            })
            .collect();
        // The `else` is dead only when every bound value matches a resolved
        // label of some arm: with an unresolved label anywhere, never.
        let listed: Option<VSet> =
            arms.iter()
                .cloned()
                .collect::<Option<Vec<Vec<Val>>>>()
                .map(|sets| {
                    let mut all: Vec<Val> = sets.into_iter().flatten().collect();
                    all.sort();
                    all.dedup();
                    all.into()
                });
        let mut arm_sets = arms.into_iter();
        for b in branches {
            let extra: Option<ValueReq> = if b.is_case_else() {
                listed.as_ref().map(|l| (*p, false, Arc::clone(l)))
            } else {
                arm_sets.next().flatten().map(|s| (*p, true, s.into()))
            };
            walk(b, &with(reqs, extra.as_slice()), cx, by_site);
        }
    } else {
        let (then, otherwise) = if_reqs(node, cx);
        if let Some(children) = &node.children {
            walk_list(children, &with(reqs, &then), cx, by_site);
        }
        if let Some(children) = &node.else_children {
            walk_list(children, &with(reqs, &otherwise), cx, by_site);
        }
        return;
    }
    for c in node.else_children.iter().flatten() {
        walk(c, reqs, cx, by_site);
    }
}
