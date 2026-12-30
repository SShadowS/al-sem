//! Fail-closed argument-type overload dispatch — argtype-dispatch-and-page-catalog
//! plan (v2.1), Task 2.
//!
//! [`resolver::resolve_in_object`]'s `_` arm produces a same-name/same-arity
//! candidate set that has ALREADY survived every existing prevalidation
//! (dedup-shrink / ABI collapse-marker / source-alias / Unknown-evidence) —
//! a proven-exhaustive, CLOSED enumeration with no arg-type evidence to pick
//! between its members. This module adds exactly one thing on top: when the
//! call's arguments are FULLY typed and every candidate's parameter metadata
//! is FULLY known, and EXACTLY ONE candidate's parameter list is
//! DISPATCH-COMPATIBLE with those typed arguments, pick it. Every other
//! outcome is untouched — the set stays `AmbiguousResolved`, which is already
//! an honest answer (see `edge::ObligationOutcome`).
//!
//! # Cardinal rule
//!
//! A WRONG pick is the cardinal sin. Every rule below is written to fail
//! CLOSED: any doubt anywhere degrades the WHOLE call back to no pick, never
//! a partial/best-effort choice. In particular, an unknown-metadata candidate
//! is NEVER filtered out of the competition to let the "provable" remainder
//! resolve — its mere presence degrades the whole call.
//!
//! Skipping shared positions (below) assumes the call compiles: an argument
//! at a shared position that fits no overload would make AL reject the call,
//! but we would still resolve it. Fine for compiled code.
//!
//! # The hardened rule set (plan v2.1 Round-1 + Round-2 addenda — BINDING)
//!
//! - **Discriminating positions only** ([`pick_candidate`]): a position
//!   where every candidate declares the IDENTICAL parameter (canonical type,
//!   mode, full type text) cannot tell candidates apart, so it is skipped —
//!   its argument may be untyped or inexact (an option value, an Option var
//!   into an Integer param) without blocking a pick (b3 phase A, Task 5a).
//! - **Call-level degradation** ([`pick_candidate`]): a pick requires ALL
//!   args at DISCRIMINATING positions typed (`ArgDispatchInfo::canonical` is
//!   `Some`) AND every
//!   candidate's full parameter type+mode metadata known
//!   ([`candidate_param_infos`] returns `Some` for every candidate). An
//!   untyped arg at a DIFFERING position / missing candidate metadata / SymbolOnly candidate in the
//!   set / degraded candidate (caller-side prevalidation) → NO PICK.
//! - **Dispatch-canonical identity, not text identity** ([`CanonicalArgType`],
//!   [`dispatch_canonical_type_text`]): Text/Code length brackets are
//!   NON-DISCRIMINATING for by-value compatibility (stripped uniformly by
//!   [`base_keyword`]); object-bearing types (Record/Page/Report/Codeunit/
//!   Query/XmlPort/Enum/Interface) canonicalize via the EXISTING fail-closed
//!   [`ResolveIndex::resolve_object_ref`] semantic identity (`Record "Sales
//!   Header"` == `Record 36` iff they resolve to the SAME table;
//!   unresolvable/ambiguous → that position is untyped); scalar families
//!   compare by exact base keyword only — no implicit-conversion modeling
//!   (`integer` != `decimal` != `biginteger`; `text` != `code`).
//! - **`var` params are ByRef-EXACT identity** ([`positions_compatible`]):
//!   the length-stripping rule applies ONLY to by-value compatibility; a
//!   `var` parameter additionally requires the arg's FULL normalized type
//!   text (length included) to match, and the arg must be
//!   [`ArgDispatchInfo::var_passable`] (a literal/call-result is never
//!   var-passable — a sound elimination, not a degrade).
//! - **`Any` at a discriminating position degrades** ([`pick_candidate`]):
//!   computed from the FULL candidate set BEFORE any compatibility filtering
//!   (no compiler-proven `Any` precedence exists). **`Variant` has a proven
//!   precedence** (S9.0e, alc probe): an exactly matching non-`Variant`
//!   overload beats a `Variant` one, and a `Variant` argument binds the
//!   `Variant` overload — see [`pick_candidate`].
//! - **Candidate-set-aware literal typing**: THIS increment types only the
//!   fixture-proven literal families (Integer/Text/Bool/Decimal-with-point —
//!   see [`literal_canonical`]) via ordinary exact-canonical-match
//!   comparison; the additional STRING-vs-Code/Char and INTEGER-vs-
//!   Decimal/BigInteger candidate-set-aware degrade/eliminate rules (C6) are
//!   satisfied by the same exact-match mechanism for every pair EXCEPT the
//!   compiler-proven Integer-literal-vs-`Code[N]` exemplar, which the
//!   dedicated `ws-overload-collision` fixture exercises (an Integer literal
//!   structurally cannot bind `Code[N]`, so ordinary exact-canonical-mismatch
//!   elimination of the `Code[N]` candidate there IS the compiler-proven
//!   answer, not an extra rule).
//! - **Caller-scope-EXACT var lookup** ([`type_one_arg`]): params → locals →
//!   globals, the SAME shadowing order `receiver.rs`'s Step 2 uses for
//!   receiver typing — never a receiver/`with` scope. ENG-977: on a page the
//!   source table comes before the globals ([`source_table_takes_name`]).
//! - **`with`-scope gate for bare-identifier args** ([`type_one_arg`], Task 2
//!   review fix): AL's `with X do` rebinds a bare identifier to the
//!   `with`-receiver's member — this module's caller-scope-EXACT lookup
//!   (params → locals → globals) structurally CANNOT see that rebinding, so
//!   typing a bare-identifier arg from caller scope while inside an
//!   unrepresented `with` risks a WRONG PICK (e.g. `with Rec do
//!   Target.Foo(SomeField)`, where a table field shadows a same-named global
//!   of a DIFFERENT type across two overloads). Mirrors `resolve_bare`'s own
//!   Step 3 with-guard EXACTLY: a bare-identifier arg is typed from caller
//!   scope only when `with_state == WithState::NoWithProven`; any other
//!   state (`InsideWith` or the disagreeing-signals `Unknown`) degrades that
//!   ONE argument position to [`ArgDispatchInfo::untyped`], which in turn
//!   degrades the WHOLE call (module doc's cardinal rule) — never a partial
//!   pick. A LITERAL argument is unaffected (a literal cannot rebind).
//!
//! # SOURCE tier only
//!
//! Candidate parameter metadata comes exclusively from [`DeclSurface`]
//! (source-parsed `RoutineDecl`s) — a SymbolOnly (ABI) candidate has no entry
//! there at all, so [`candidate_param_infos`] can never supply metadata for
//! one; callers additionally gate EXPLICITLY on `obj_tier !=
//! TrustTier::SymbolOnly` before attempting a pick (clean skip, not partial —
//! defense-in-depth on top of the DeclSurface-miss behavior, not a substitute
//! for it).
//!
//! [`DeclSurface`]: crate::program::resolve::decl_surface::DeclSurface
//! [`resolver::resolve_in_object`]: crate::program::resolve::resolver

use al_syntax::IdentifierFoldExt;
use al_syntax::ir::{
    AlFile, BinaryOp, Expr, ExprId, ExprKind, Literal, ObjectKind, RoutineDecl, VarDecl,
};

use crate::program::node::{ObjectNodeId, RoutineNodeId};
use crate::program::node_extract::{
    AbiParamRetained, AbiParams, Access, ObjectNode, ObjectRef, RoutineNode,
};
use crate::program::resolve::edge::{BuiltinId, RouteTarget};
use crate::program::resolve::extract::WithState;
use crate::program::resolve::framework_returns::{
    framework_return_kind, record_builtin_return_keyword, record_builtin_return_kind,
};
use crate::program::resolve::index::ObjectRefResolution;
use crate::program::resolve::reads::{GraphReads, IndexReads, SurfaceReads};
use crate::program::resolve::receiver::{
    CallerScopeSymbol, FrameworkKind, ImplicitRec, ImplicitWith, ParsedType, RecPlace,
    ReceiverType, caller_scope_symbol, classify_type_text, decl_of, implicit_rec_of,
    infer_implicit_rec, object_by_id, parsed_type_to_receiver, unquote_identifier,
};
use crate::program::resolve::resolver::{
    Seen, extension_app_seen, may_be_absent, object_access_visible_from, resolve_bare_in_routine,
    resolve_member_with_args, result_varies_by_build, routine_node_for_type_query,
    same_result_in_every_build,
};
use crate::program::sig_fp::normalize_type_text;

// ---------------------------------------------------------------------------
// CanonicalArgType
// ---------------------------------------------------------------------------

/// Dispatch-canonical identity of a parameter/argument TYPE — the comparison
/// key the pick uses instead of raw `sig_fp` text (Round-1 addendum,
/// "Dispatch identity != text identity").
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CanonicalArgType {
    /// An object-bearing type resolved to its concrete [`ObjectNodeId`] via
    /// the existing fail-closed [`ResolveIndex::resolve_object_ref`] —
    /// semantic identity, so a name reference and a numeric-id reference to
    /// the SAME declared object compare equal.
    Object(ObjectNodeId),
    /// Any other declared type, canonicalized to its base keyword with a
    /// trailing `[N]` length suffix STRIPPED (`Text[30]`/`Code[20]`/`Text`
    /// canonicalize to `"text"`/`"code"`/`"text"` respectively) — exact
    /// keyword identity only, no implicit-conversion modeling.
    Base(String),
    /// A generic collection type (`Dictionary of [K, V]` / `List of [T]`) —
    /// base keyword plus its recursively-PARSED generic argument list (T1.6,
    /// deep-review-remediation plan: text-inequality is not incompatibility
    /// proof, and text-equality-via-erasure is not identity proof either).
    /// Two [`CanonicalArgType::Generic`]s compare equal iff the base AND
    /// every argument position agree — comparison is over the PARSED shape
    /// ([`GenericArgType`]), never the raw type text, so
    /// `Dictionary of [Integer,Text]` and `Dictionary of [Integer, Text]`
    /// (differing only in comma-adjacent whitespace) are the SAME type,
    /// while `Dictionary of [Integer,Text]` and `Dictionary of [Integer,
    /// Decimal]` (a genuinely different instantiation) are NOT — closing the
    /// two-part defect `base_keyword`'s length-suffix-only stripping left
    /// open: erasing everything from the first whitespace onward silently
    /// dropped the ENTIRE generic-argument clause, so two different
    /// instantiations collapsed onto the same `Base` identity and could
    /// exact-match each other.
    Generic {
        base: String,
        args: Vec<GenericArgType>,
    },
    /// An array (`array[8] of Text[100]`): its dimensions, whitespace-free
    /// (`"8"`, `"2,3"`), and its element type. An array never binds a
    /// non-array parameter nor a non-array an array one, so the pair is
    /// incompatible; two arrays that differ are undecided, never eliminated.
    /// Before this an array read as a malformed generic clause (`of` with no
    /// `[..]`), so one array parameter degraded every overload pick of its
    /// name: Base Application's `VendorRemitToAddress(Rec, array[8] of
    /// Text[100])` / `(Rec, Record "Remit Address Buffer")`.
    Array {
        dims: String,
        elem: Box<CanonicalArgType>,
    },
    /// ENG-1243: a call's result whose type depends on the build ([`result_varies_by_build`]). Only an
    /// argument has it, never a parameter.
    VariesByBuild,
}

/// The shape of a declared type text's `array[..] of <element>` prefix.
enum ArrayShape<'a> {
    NotArray,
    Array {
        dims: String,
        elem: &'a str,
    },
    /// `array` with no well-formed `[..] of <element>`: undecided.
    Malformed,
}

/// Split `array[<dims>] of <element>` (any case, any spacing) off `ty_text`.
fn split_array_type(ty_text: &str) -> ArrayShape<'_> {
    let trimmed = ty_text.trim();
    let Some(head) = trimmed.get(..5).filter(|h| h.eq_ignore_ascii_case("array")) else {
        return ArrayShape::NotArray;
    };
    let rest = trimmed[head.len()..].trim_start();
    if !rest.starts_with('[') {
        // `ArrayX` / `Array` as a name, not the keyword.
        return ArrayShape::NotArray;
    }
    let Some(close) = rest.find(']') else {
        return ArrayShape::Malformed;
    };
    let dims: String = rest[1..close]
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let after = rest[close + 1..].trim_start();
    let elem = match after.get(..2) {
        Some(of) if of.eq_ignore_ascii_case("of") => after[2..].trim(),
        _ => return ArrayShape::Malformed,
    };
    if dims.is_empty() || elem.is_empty() || !after[2..].starts_with(char::is_whitespace) {
        return ArrayShape::Malformed;
    }
    ArrayShape::Array { dims, elem }
}

/// Recursively-parsed identity of ONE generic type ARGUMENT (`Dictionary of
/// [K, V]`'s `K`/`V`; `List of [T]`'s `T`; recursively for a nested generic
/// argument, `List of [List of [Integer]]`). Structurally mirrors
/// [`CanonicalArgType`] with ONE deliberate difference: [`GenericArgType::
/// Scalar`]'s length suffix is NEVER stripped, unlike [`CanonicalArgType::
/// Base`]'s top-level by-value rule. That top-level rule ("Text/Code length
/// brackets are non-discriminating for by-value compatibility", module doc)
/// has real AL assignability behind it (`Text[10]` truncate-assigns into
/// `Text[30]`); no equivalent compiler-verified basis exists for treating a
/// DIFFERENTLY-LENGTHED generic instantiation (`List of [Code[10]]` vs
/// `List of [Code[20]]`) as interchangeable — generic collection types do
/// not implicitly convert between instantiations at all. Fail-closed
/// direction under that genuine doubt: keep the length as part of a generic
/// argument's identity at every nesting depth. Treating two truly-identical
/// instantiations as different only ever costs an extra "undecided" (never a
/// wrong pick); treating two truly-different ones as the same IS a wrong
/// pick — the cardinal sin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GenericArgType {
    /// An object-bearing generic argument, resolved to its concrete
    /// identity exactly like [`CanonicalArgType::Object`].
    Object(ObjectNodeId),
    /// A non-object generic argument's base keyword plus its own,
    /// length-PRESERVING bracket suffix — both normalized via the PARSE
    /// (lowercased, trimmed), never via raw text comparison.
    Scalar {
        base: String,
        length: Option<String>,
    },
    /// A NESTED generic argument (`List of [List of [Integer]]`).
    Generic {
        base: String,
        args: Vec<GenericArgType>,
    },
}

impl CanonicalArgType {
    /// Whether this canonical type is `Variant` — see [`pick_candidate`]'s
    /// Variant precedence rule.
    fn is_variant(&self) -> bool {
        matches!(self, CanonicalArgType::Base(s) if s == "variant")
    }

    /// Whether this canonical type is the `Any` wildcard, which still degrades
    /// the pick (no compiler-proven precedence).
    fn is_any(&self) -> bool {
        matches!(self, CanonicalArgType::Base(s) if s == "any")
    }
}

/// The literal family an argument expression was proven to be — used ONLY
/// for candidate-set-aware literal elimination (module doc, C6); fixture-
/// proven families only (Round-1 addendum: "Unproven literal shapes → None").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LiteralKind {
    Integer,
    Text,
    Bool,
    Decimal,
}

/// AL's built-in option types, folded: a `T::V` value of one types as `T`'s
/// base keyword ([`base_keyword`]), as a parameter declared `T` does. Also
/// the literal reach's value domains (`literal_values::domain_of`).
pub(crate) const BUILTIN_OPTION_TYPES: &[&str] = &[
    "action",
    "clienttype",
    "commitbehavior",
    "dataclassification",
    "datascope",
    "defaultlayout",
    "executioncontext",
    "executionmode",
    "fieldclass",
    "fieldtype",
    "inherentpermissionsscope",
    "isolationlevel",
    "objecttype",
    "pagebackgroundtaskerrorlevel",
    "permissionobjecttype",
    "reportformat",
    "reportlayouttype",
    "securityfilter",
    "securityoperationresult",
    "tableconnectiontype",
    "telemetryscope",
    "testpermissions",
    "textencoding",
    "transactionmodel",
    "transactiontype",
    "verbosity",
];

/// A framework kind a member returns (`framework_returns`) as an argument,
/// named by its AL keyword. Only a kind whose name IS one types; a generic or
/// grouped kind (List, Xml) or a modelling one (Scalar, PageInstance) stays
/// untyped. Never var-passable: it is a call result.
fn framework_kind_arg(
    kind: Option<FrameworkKind>,
    from: &ObjectNodeId,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
) -> ArgDispatchInfo {
    use FrameworkKind as F;
    match kind {
        Some(
            k @ (F::JsonObject
            | F::JsonToken
            | F::JsonArray
            | F::JsonValue
            | F::HttpClient
            | F::HttpRequestMessage
            | F::HttpResponseMessage
            | F::HttpContent
            | F::HttpHeaders
            | F::InStream
            | F::OutStream
            | F::TextBuilder
            | F::Text
            | F::BigText
            | F::SecretText
            | F::Date
            | F::DateTime
            | F::Time
            | F::Duration
            | F::Guid
            | F::Media
            | F::Notification
            | F::ErrorInfo
            | F::RecordId
            | F::ModuleInfo
            | F::DataTransfer
            | F::SessionSettings
            | F::FilterPageBuilder
            | F::File
            | F::FileUpload
            | F::Version),
        ) => {
            let ty = format!("{k:?}");
            ArgDispatchInfo {
                canonical: dispatch_canonical_type_text(&ty, from, graph, index),
                exact_text: Some(normalize_type_text(&ty)),
                literal_kind: None,
                var_passable: false,
            }
        }
        _ => ArgDispatchInfo::untyped(),
    }
}

/// A parens-less member of a `RecordRef`/`FieldRef` value (`base`, folded) as
/// an argument: the type its method returns (MS Learn, methods-auto/recordref
/// and /fieldref). `RecRef.Number` is an Integer, so
/// `StackOn(Ref.Number)` picks `(Integer)` over
/// `(Record "LE Doc")`. Any other member stays untyped.
fn ref_member_arg(
    base: &str,
    member: &str,
    from: &ObjectNodeId,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
) -> ArgDispatchInfo {
    let member_lc = unquote_identifier(member).fold_identifier();
    let ty = match (base, member_lc.as_str()) {
        (_, "number") => "Integer",
        ("recordref", "fieldcount" | "keycount" | "count") => "Integer",
        (_, "name" | "caption") => "Text",
        ("recordref", "getfilters" | "getview" | "getposition" | "currentkey") => "Text",
        ("recordref", "recordid") => "RecordId",
        _ => return ArgDispatchInfo::untyped(),
    };
    ArgDispatchInfo {
        canonical: dispatch_canonical_type_text(ty, from, graph, index),
        exact_text: Some(normalize_type_text(ty)),
        literal_kind: None,
        var_passable: false,
    }
}

/// Lowercase the leading whitespace-delimited token of a declared type string
/// and strip a trailing `[N]` length suffix — mirrors
/// `receiver::classify_type_text`'s own tokenization, but returns the raw
/// keyword text directly (never collapsed into a broader family) so
/// Text/Code/Label and Integer/Decimal/BigInteger stay individually
/// distinguishable, which `classify_type_text`'s `ParsedType::Framework`/
/// `Primitive` catch-alls deliberately do NOT preserve (they exist for
/// RECEIVER dispatch, a different, coarser lattice than exact-keyword
/// argument-type identity).
fn base_keyword(ty: &str) -> String {
    let trimmed = ty.trim();
    let first_tok = match trimmed.find(char::is_whitespace) {
        Some(i) => &trimmed[..i],
        None => trimmed,
    };
    let base = match first_tok.find('[') {
        Some(i) => &first_tok[..i],
        None => first_tok,
    };
    let base = base.to_ascii_lowercase();
    // ENG-674 (sol r1): a `TextConst` is a `Label` (alc 18.0.41, probe TC2: the built-in
    // `SaveAsPdf(Text)` takes one), so it joins the text family.
    if base == "textconst" {
        "label".to_string()
    } else {
        base
    }
}

/// Extract a leading token's trailing `[N]` length-bracket text, normalized
/// (trimmed, lowercased) — `"Text[30]"` -> `Some("30")`, `"Text"` -> `None`.
/// Shared by [`parse_generic_arg`]'s length-PRESERVING scalar identity (see
/// [`GenericArgType::Scalar`]'s doc for why generic arguments, unlike a
/// top-level [`CanonicalArgType::Base`], never strip this).
fn extract_length_suffix(first_tok: &str) -> Option<String> {
    let start = first_tok.find('[')?;
    if !first_tok.ends_with(']') || first_tok.len() < start + 2 {
        return None;
    }
    Some(
        first_tok[start + 1..first_tok.len() - 1]
            .trim()
            .to_ascii_lowercase(),
    )
}

/// Detect and extract an `of [...]` generic clause from `ty_text`'s tail —
/// shared by [`dispatch_canonical_type_text`]'s top-level parse,
/// [`abi_param_canonical`]'s ABI-tier parse, and [`parse_generic_arg`]'s
/// recursive parse, so "what counts as a generic clause" lives in exactly
/// ONE place (T1.6 brief: "one parser, not two").
///
/// Returns `(first_tok, None)` for a NON-generic type — `rest` is empty, or
/// its leading word is not (a whitespace/`[`-bounded) `of` — the ORDINARY
/// base-keyword route applies unchanged. Returns `(first_tok, Some(Ok(inner)))`
/// for a well-formed `of [...]` clause, `inner` being the trimmed text
/// strictly between the outermost `[` and the matching final `]`. Returns
/// `(first_tok, Some(Err(())))` when an `of` keyword is present but the
/// bracket clause is MALFORMED (missing/empty/unterminated `[`/`]`) — the
/// caller must treat this as UNDECIDED (`None`), never fall back to a bare
/// base-keyword guess that would silently erase the unparseable generic
/// identity.
fn split_generic_clause(ty_text: &str) -> (&str, Option<Result<&str, ()>>) {
    let trimmed = ty_text.trim();
    let (first_tok, rest) = match trimmed.find(char::is_whitespace) {
        Some(i) => (&trimmed[..i], trimmed[i + 1..].trim()),
        None => return (trimmed, None),
    };
    if !rest.get(..2).is_some_and(|s| s.eq_ignore_ascii_case("of")) {
        return (first_tok, None);
    }
    // Word-boundary check: the character right after "of" must be
    // whitespace, `[`, or NOTHING (rest is exactly "of") — never a
    // bare-prefix false match (e.g. "Offset"). "Nothing follows" still
    // counts as the `of` keyword (malformed — no bracket clause at all),
    // not "absent".
    match rest[2..].chars().next() {
        Some(c) if c.is_whitespace() || c == '[' => {}
        None => {}
        _ => return (first_tok, None),
    }
    let after_of = rest[2..].trim_start();
    if after_of.len() < 2 || !after_of.starts_with('[') || !after_of.ends_with(']') {
        return (first_tok, Some(Err(())));
    }
    (first_tok, Some(Ok(after_of[1..after_of.len() - 1].trim())))
}

/// The generic arguments of a `List of [T]` / `Dictionary of [K, V]` type
/// text, with its lowercased base keyword: `("dictionary", ["Text", "Text"])`.
/// `None` for a non-generic or malformed type (S9.0e: the receiver typer reads
/// a collection's element type through this, the same parser dispatch uses).
pub(crate) fn generic_type_args(ty_text: &str) -> Option<(String, Vec<&str>)> {
    let (first_tok, Some(Ok(inner))) = split_generic_clause(ty_text) else {
        return None;
    };
    Some((
        first_tok.to_ascii_lowercase(),
        split_top_level_commas(inner)?,
    ))
}

/// Split `inner` (the trimmed text between a generic clause's outer `[`/`]`)
/// on TOP-LEVEL commas only — a comma nested inside a further `[...]` (a
/// nested generic argument, `List of [List of [Integer]]`) does not split.
/// `None` on bracket mismatch (unequal depth at any point, or a nonzero
/// depth at the end) or an empty argument slot — a malformed clause,
/// UNDECIDED per this module's cardinal rule, never guessed at.
fn split_top_level_commas(inner: &str) -> Option<Vec<&str>> {
    let mut parts = Vec::new();
    let mut depth: i32 = 0;
    let mut start = 0usize;
    for (i, ch) in inner.char_indices() {
        match ch {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth < 0 {
                    return None;
                }
            }
            ',' if depth == 0 => {
                parts.push(inner[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    if depth != 0 {
        return None;
    }
    parts.push(inner[start..].trim());
    if parts.iter().any(|p| p.is_empty()) {
        return None;
    }
    Some(parts)
}

/// Recursively parse one generic-argument TEXT (a single top-level-comma-
/// separated slice from a `Dictionary of [...]`/`List of [...]` clause) into
/// its [`GenericArgType`] — mirrors [`dispatch_canonical_type_text`]'s own
/// object-vs-scalar-vs-nested-generic dispatch exactly, the ONE difference
/// being [`GenericArgType::Scalar`]'s length-PRESERVING identity (see that
/// variant's doc). `None` when unparseable/unresolvable — UNDECIDED, module
/// doc's cardinal rule: an unparseable generic argument degrades the WHOLE
/// enclosing type, never a partial read.
///
/// ENG-152: an interface type's identity, when it binds to exactly one
/// interface from `scope` ([`ProgramGraph::bind_interface`]); several it may
/// name, or none, is no identity (the argument stays untyped: never a pick).
fn exact_interface(
    graph: &dyn GraphReads,
    scope: crate::program::node::AppRef,
    name: String,
    app: Option<crate::program::node::SharedStr>,
) -> Option<ObjectNodeId> {
    let r = crate::program::node_extract::InterfaceRef {
        name: name.into(),
        app,
        inferred: false,
    };
    graph.bind_interface(scope, &r).exact().cloned()
}

fn parse_generic_arg(
    arg_text: &str,
    from: &ObjectNodeId,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
) -> Option<GenericArgType> {
    if arg_text.trim().is_empty() {
        return None;
    }
    let resolve = |kind: ObjectKind, oref: &ObjectRef| match index.resolve_object_ref(
        graph,
        from.clone(),
        kind,
        oref,
    ) {
        ObjectRefResolution::Unique(id) => Some(GenericArgType::Object(id)),
        ObjectRefResolution::Ambiguous
        | ObjectRefResolution::OutOfClosure
        | ObjectRefResolution::Unresolved => None,
    };
    match classify_type_text(arg_text) {
        ParsedType::Record { table_ref } => resolve(ObjectKind::Table, &table_ref),
        ParsedType::Object { kind, object_ref } => resolve(kind, &object_ref),
        ParsedType::Interface { name, app } => {
            exact_interface(graph, from.app, name, app).map(GenericArgType::Object)
        }
        ParsedType::EnumType { name } => {
            let oref = ObjectRef::Name {
                raw: name.clone(),
                normalized_lc: name,
                namespace: None,
            };
            resolve(ObjectKind::Enum, &oref)
        }
        _ => match split_generic_clause(arg_text) {
            (first_tok, None) => Some(GenericArgType::Scalar {
                base: base_keyword(arg_text),
                length: extract_length_suffix(first_tok),
            }),
            (first_tok, Some(Ok(inner))) => {
                let parts = split_top_level_commas(inner)?;
                let mut args = Vec::with_capacity(parts.len());
                for part in parts {
                    args.push(parse_generic_arg(part, from, graph, index)?);
                }
                Some(GenericArgType::Generic {
                    base: base_keyword(first_tok),
                    args,
                })
            }
            (_, Some(Err(()))) => None,
        },
    }
}

/// Canonicalize a declared type TEXT (a param's or a variable's `ty`) into
/// its [`CanonicalArgType`], as seen from `from`'s app dependency closure —
/// `None` when the text is empty, or names an object-bearing type that does
/// not resolve to EXACTLY one object in that closure (ambiguous/out-of-
/// closure/unresolved — "unresolvable -> position untyped -> degrade",
/// Round-1 addendum).
pub(crate) fn dispatch_canonical_type_text(
    ty_text: &str,
    from: &ObjectNodeId,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
) -> Option<CanonicalArgType> {
    if ty_text.trim().is_empty() {
        return None;
    }
    match split_array_type(ty_text) {
        ArrayShape::NotArray => {}
        ArrayShape::Array { dims, elem } => {
            return Some(CanonicalArgType::Array {
                dims,
                elem: Box::new(dispatch_canonical_type_text(elem, from, graph, index)?),
            });
        }
        ArrayShape::Malformed => return None,
    }
    let resolve = |kind: ObjectKind, oref: &ObjectRef| match index.resolve_object_ref(
        graph,
        from.clone(),
        kind,
        oref,
    ) {
        ObjectRefResolution::Unique(id) => Some(CanonicalArgType::Object(id)),
        ObjectRefResolution::Ambiguous
        | ObjectRefResolution::OutOfClosure
        | ObjectRefResolution::Unresolved => None,
    };
    match classify_type_text(ty_text) {
        ParsedType::Record { table_ref } => resolve(ObjectKind::Table, &table_ref),
        ParsedType::Object { kind, object_ref } => resolve(kind, &object_ref),
        ParsedType::Interface { name, app } => {
            exact_interface(graph, from.app, name, app).map(CanonicalArgType::Object)
        }
        ParsedType::EnumType { name } => {
            let oref = ObjectRef::Name {
                raw: name.clone(),
                normalized_lc: name,
                namespace: None,
            };
            resolve(ObjectKind::Enum, &oref)
        }
        // RecordRef / FieldRef / KeyRef / Framework(_) / Primitive / Dynamic:
        // no object identity to resolve — canonicalize by exact base keyword
        // directly from the raw text (see `base_keyword`'s doc for why this
        // does NOT reuse `classify_type_text`'s own Framework/Primitive
        // grouping), UNLESS an `of [...]` generic clause is present
        // (`Dictionary of [K, V]` / `List of [T]`, both classify as
        // `Framework` above) — see [`split_generic_clause`]'s doc.
        _ => match split_generic_clause(ty_text) {
            (_, None) => Some(CanonicalArgType::Base(base_keyword(ty_text))),
            (first_tok, Some(Ok(inner))) => {
                let parts = split_top_level_commas(inner)?;
                let mut args = Vec::with_capacity(parts.len());
                for part in parts {
                    args.push(parse_generic_arg(part, from, graph, index)?);
                }
                Some(CanonicalArgType::Generic {
                    base: base_keyword(first_tok),
                    args,
                })
            }
            (_, Some(Err(()))) => None,
        },
    }
}

/// A literal's proven [`CanonicalArgType`] + [`LiteralKind`], for the
/// fixture-proven families only (Round-1 addendum). `None` for every other
/// literal shape (Date/DateTime/Time/Other) — an unproven literal stays
/// untyped, never eliminates a candidate.
fn literal_canonical(lit: &Literal) -> Option<(CanonicalArgType, LiteralKind)> {
    match lit {
        Literal::Int(_) => Some((
            CanonicalArgType::Base("integer".to_string()),
            LiteralKind::Integer,
        )),
        Literal::Text(_) => Some((
            CanonicalArgType::Base("text".to_string()),
            LiteralKind::Text,
        )),
        Literal::Bool(_) => Some((
            CanonicalArgType::Base("boolean".to_string()),
            LiteralKind::Bool,
        )),
        Literal::Decimal(_) => Some((
            CanonicalArgType::Base("decimal".to_string()),
            LiteralKind::Decimal,
        )),
        Literal::Date(_) | Literal::DateTime(_) | Literal::Time(_) | Literal::Other(_) => None,
    }
}

// ---------------------------------------------------------------------------
// ArgDispatchInfo / ParamDispatchInfo
// ---------------------------------------------------------------------------

/// Per-call-site-argument-position dispatch info (I7: NOT a bare
/// `Option<String>` — canonical semantic type, literal origin, var-passable
/// flag, all threaded so the pick can apply the full hardened rule set).
#[derive(Debug, Clone)]
pub(crate) struct ArgDispatchInfo {
    /// The argument's canonical semantic type, when this increment can
    /// positively type it — `None` (untyped) for any expression shape the
    /// typer does not cover (an option value `R.Opt::A`, arithmetic, …) OR a
    /// declared var whose type failed canonicalization. An untyped position
    /// degrades the WHOLE call (module doc) — it never eliminates a
    /// candidate.
    pub canonical: Option<CanonicalArgType>,
    /// The argument's FULL normalized type text (length included), when
    /// known — consulted ONLY by the `var`-mode ByRef-EXACT identity check
    /// ([`positions_compatible`]).
    pub exact_text: Option<String>,
    /// Set for a literal argument of a fixture-proven family; `None` for a
    /// declared-var argument (driven by `canonical` alone) or an unproven
    /// literal shape.
    pub literal_kind: Option<LiteralKind>,
    /// `true` when the argument expression is VAR-PASSABLE — a bare
    /// identifier naming a declared param/local/global in the CALLER's own
    /// scope (never a receiver/`with` scope). A literal or any other
    /// expression shape is never var-passable (sound elimination against a
    /// `var` parameter).
    pub var_passable: bool,
}

impl ArgDispatchInfo {
    fn untyped() -> Self {
        ArgDispatchInfo {
            canonical: None,
            exact_text: None,
            literal_kind: None,
            var_passable: false,
        }
    }

    /// A call's result of the base type `keyword`.
    fn of_result(keyword: &'static str) -> Self {
        ArgDispatchInfo {
            canonical: Some(CanonicalArgType::Base(keyword.to_string())),
            exact_text: Some(keyword.to_string()),
            ..Self::untyped()
        }
    }

    fn of_some_builds() -> Self {
        ArgDispatchInfo {
            canonical: Some(CanonicalArgType::VariesByBuild),
            ..Self::untyped()
        }
    }

    pub(crate) fn varies_by_build(&self) -> bool {
        self.canonical == Some(CanonicalArgType::VariesByBuild)
    }

    /// The one type the argument has in every build: what the pick compares.
    fn sure_type(&self) -> Option<&CanonicalArgType> {
        self.canonical.as_ref().filter(|_| !self.varies_by_build())
    }
}

/// Per-candidate-parameter dispatch info — the param side of I7 ("the param
/// side carries canonical type + mode"). Always fully populated (SOURCE tier
/// `Param::by_ref` is a plain `bool`, never optional) — [`candidate_param_infos`]
/// returns `None` for the WHOLE candidate rather than a partially-populated
/// list when any position cannot be canonicalized. `PartialEq` decides
/// whether a position is discriminating ([`pick_candidate`]).
#[derive(PartialEq)]
pub(crate) struct ParamDispatchInfo {
    pub canonical: CanonicalArgType,
    /// FULL normalized type text (length included) — see
    /// [`ArgDispatchInfo::exact_text`]'s doc.
    pub exact_text: String,
    /// `var` (by-reference) parameter modifier.
    pub by_ref: bool,
}

/// Type every argument expression at `args` (in call-site order) — the
/// per-call-site entry point [`resolve::full::resolve_call_site_obligation`]
/// calls ONCE per obligation.
///
/// `routine`/`object_globals` supply the caller-scope-EXACT lookup chain
/// (params -> locals -> globals); `from` is the CALLING object's identity
/// (its app dependency closure is what an object-bearing arg type resolves
/// against). `with_state` is the call site's [`WithState`] (Task 2 review
/// fix) — a bare-identifier arg is typed from caller scope ONLY when this is
/// `NoWithProven`; see the module doc's "`with`-scope gate for
/// bare-identifier args" entry. `surface` (T3, pageext-merge-and-final-
/// residual plan) is threaded ONLY so the new `Call` arm can re-run
/// `resolve_bare`/`resolve_member` on an INNER call-result expression — the
/// SAME `DeclSurface` `resolve_call_site_obligation` already has in scope for
/// the OUTER obligation.
#[allow(clippy::too_many_arguments)] // 7 pre-existing params + `surface` (T3, pageext-merge-and-final-residual plan).
pub(crate) fn type_call_args(
    args: &[ExprId],
    file: &AlFile,
    routine: &RoutineDecl,
    object_globals: &[VarDecl],
    from: &ObjectNodeId,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
    surface: &dyn SurfaceReads,
    with_state: WithState,
) -> Vec<ArgDispatchInfo> {
    args.iter()
        .map(|&id| {
            type_one_arg(
                file,
                file.ir.expr(id),
                routine,
                object_globals,
                from,
                graph,
                index,
                surface,
                with_state,
            )
        })
        .collect()
}

/// ENG-977: whether the source table of the page `from` takes a bare name that a global of the
/// page has too. AL looks in the table first (alc 18.0.41: overload choice reads the field), as
/// it does for a bare call (ENG-595), unless the implicit `with` is off. `Some(true)`: its field
/// takes the name. `Some(false)`: maybe, or a procedure does. `None`: the name is the global; so
/// is one on a page whose table is not known.
fn source_table_takes_name(
    name: &str,
    file: &AlFile,
    routine: &RoutineDecl,
    from: &ObjectNodeId,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
) -> Option<bool> {
    let page = object_by_id(graph, from)?;
    let places = decl_of(page, file, routine).map_or_else(
        || RecPlace::of_page_node(page, graph, index, ImplicitWith::NotKnown),
        |obj| implicit_rec_of(routine, obj, page, graph, index),
    );
    let place = places.first().filter(|p| p.with != ImplicitWith::Off)?;
    let ImplicitRec::Table { table, .. } = &place.rec else {
        return None;
    };
    let name_lc = name.fold_identifier();
    if index.table_scope_has_routine(graph, page, table, &name_lc) {
        return Some(false);
    }
    if !index.table_scope_may_have_field(graph, page, table, &name_lc) {
        return None;
    }
    let Some((field, owner)) = index.field_with_owner_in_table(graph, page, table, &name_lc) else {
        return Some(false);
    };
    // ENG-631: AL goes past a field the page cannot see. alc is not asked about another app's
    // `Internal` field that this app may see (`internalsVisibleTo`).
    if field.access.is_some() {
        match object_access_visible_from(&owner, field.access, from, graph, index) {
            Seen::No => return None,
            Seen::NotKnown => return Some(false),
            Seen::Yes => {}
        }
    }
    let access_known = match field.access {
        Some(Access::Internal) => owner.app == from.app,
        access => access.is_some(),
    };
    Some(
        place.with == ImplicitWith::On
            && access_known
            && extension_app_seen(&owner, table, from.app, graph)
            // The field arm would read these two as the page's record.
            && !matches!(name_lc.as_str(), "rec" | "xrec")
            && index.table_scope_field_in_every_build(graph, page, table, &name_lc),
    )
}

#[allow(clippy::too_many_arguments)] // 7 pre-existing params + `surface` (T3, pageext-merge-and-final-residual plan — the new `Call` arm's inner resolve_bare/resolve_member query).
fn type_one_arg(
    file: &AlFile,
    expr: &Expr,
    routine: &RoutineDecl,
    object_globals: &[VarDecl],
    from: &ObjectNodeId,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
    surface: &dyn SurfaceReads,
    with_state: WithState,
) -> ArgDispatchInfo {
    match &expr.kind {
        // `QuotedIdentifier` already stores the UNQUOTED name (the lowerer
        // strips quotes at lowering time — same convention `Param::name`/
        // `VarDecl::name` use), so both arms compare directly against the
        // caller's declared names with no extra unquoting.
        ExprKind::Identifier(name) | ExprKind::QuotedIdentifier(name) => {
            // `with`-scope gate (Task 2 review fix, module doc): a BARE
            // IDENTIFIER can be REBOUND by an enclosing `with X do` to the
            // with-receiver's member, which this caller-scope-EXACT lookup
            // structurally cannot see. Mirrors `resolve_bare`'s Step 3
            // with-guard exactly — `InsideWith`/`Unknown` degrade this
            // position to untyped rather than risk typing it against the
            // WRONG (caller-scope) declaration. A literal (the other arm
            // below) is unaffected — it cannot be rebound by `with`.
            if with_state != WithState::NoWithProven {
                return ArgDispatchInfo::untyped();
            }
            // Caller-scope-EXACT lookup: params -> locals -> the routine's
            // own named-return binding -> globals — the SHARED
            // `caller_scope_symbol` helper `receiver.rs`'s Step 2 also uses
            // (T3, receiver-closure-and-arg-increments plan; "one shared
            // helper... must not drift"), never a receiver/`with` scope. A
            // shadowing local/param with no declared type text still shadows
            // a same-named global (module doc) rather than falling through
            // to it; a SAME-SCOPE named-return/param/local collision
            // (malformed AL) degrades this position to untyped exactly like
            // a not-found symbol — never a guess at which one wins.
            let mut symbol = caller_scope_symbol(name, routine, object_globals);
            // ENG-977: a page's source table comes before the page's globals.
            if from.kind == ObjectKind::Page
                && matches!(symbol, CallerScopeSymbol::Found(_))
                && matches!(
                    caller_scope_symbol(name, routine, &[]),
                    CallerScopeSymbol::NotFound
                )
            {
                match source_table_takes_name(name, file, routine, from, graph, index) {
                    // The field arm below types it.
                    Some(true) => symbol = CallerScopeSymbol::NotFound,
                    Some(false) => return ArgDispatchInfo::untyped(),
                    None => {}
                }
            }
            match symbol {
                CallerScopeSymbol::Found(Some(ty)) => ArgDispatchInfo {
                    canonical: dispatch_canonical_type_text(ty, from, graph, index),
                    exact_text: Some(normalize_type_text(ty)),
                    literal_kind: None,
                    var_passable: true,
                },
                // An undeclared `Rec`/`xRec` is the object's implicit record,
                // typed as the `Rec.Field` arm below types its base (the
                // receiver typer's Step 3b). Without it an overload picked on
                // the record (`Printer.Show(Rec)`, over two record types)
                // stayed ambiguous.
                CallerScopeSymbol::NotFound
                    if matches!(name.fold_identifier().as_str(), "rec" | "xrec") =>
                {
                    match object_by_id(graph, from)
                        .map(|o| infer_implicit_rec(routine, o, graph, index))
                    {
                        Some(ReceiverType::Record { table: Some(id) }) => ArgDispatchInfo {
                            canonical: Some(CanonicalArgType::Object(id)),
                            exact_text: None,
                            literal_kind: None,
                            var_passable: true,
                        },
                        // ENG-613: a table extension's record whose table does not resolve
                        // is still a `Record` of its target as written (only
                        // `resolver::written_record` reads it; untyped for every pick). Not
                        // when the target was written qualified (reviews r2, Fable N2): the
                        // node keeps only its last segment, and a namespace is never dropped.
                        _ => match object_by_id(graph, from)
                            .filter(|o| o.id.kind == ObjectKind::TableExtension)
                            .filter(|o| {
                                crate::program::resolve::receiver::decl_of(o, file, routine)
                                    .is_some_and(|d| d.extends_namespace.is_none())
                            })
                            .and_then(|o| o.extends_target.as_deref())
                        {
                            Some(target) => ArgDispatchInfo {
                                exact_text: Some(normalize_type_text(&format!(
                                    "Record \"{target}\""
                                ))),
                                var_passable: true,
                                ..ArgDispatchInfo::untyped()
                            },
                            None => ArgDispatchInfo::untyped(),
                        },
                    }
                }
                // Not in caller scope, inside an object with an implicit
                // record: a field of it, as the `Rec.Field` arm below types
                // one (a table's own `"Document Type"`; Base Application's
                // `Cust.CheckBlockedCustOnJnls(Cust, "Document Type", false)`
                // in Gen. Journal Line stayed ambiguous between its `Enum` and
                // `var Record` overloads). A name the table also declares as
                // a routine stays untyped.
                CallerScopeSymbol::NotFound => {
                    let field_lc = unquote_identifier(name).fold_identifier();
                    let Some(o) = object_by_id(graph, from) else {
                        return ArgDispatchInfo::untyped();
                    };
                    // A report's / XmlPort's dataitem by name: a record of its
                    // source table (Base Application's `ReservMgt.
                    // SetReservSource("Prod. Order Component")` in Replan
                    // Production Order over `(Variant)` / `(RecordRef)`).
                    if let Some(d) = o.dataitems.iter().find(|d| d.name_lc == field_lc.as_str()) {
                        return match index.resolve_object_ref(
                            graph,
                            from.clone(),
                            ObjectKind::Table,
                            &d.source_table,
                        ) {
                            ObjectRefResolution::Unique(id) => ArgDispatchInfo {
                                canonical: Some(CanonicalArgType::Object(id)),
                                exact_text: None,
                                literal_kind: None,
                                var_passable: true,
                            },
                            _ => ArgDispatchInfo::untyped(),
                        };
                    }
                    let ReceiverType::Record { table: Some(id) } =
                        infer_implicit_rec(routine, o, graph, index)
                    else {
                        return ArgDispatchInfo::untyped();
                    };
                    if index.table_scope_has_routine(graph, o, &id, &field_lc) {
                        return ArgDispatchInfo::untyped();
                    }
                    match index.field_in_table(graph, o, &id, &field_lc) {
                        // ENG-625: a field some build lacks types the name in no build.
                        Some(field) if field.conditional => ArgDispatchInfo::untyped(),
                        Some(field) => ArgDispatchInfo {
                            canonical: dispatch_canonical_type_text(
                                &field.type_text,
                                from,
                                graph,
                                index,
                            ),
                            exact_text: Some(normalize_type_text(&field.type_text)),
                            literal_kind: None,
                            var_passable: true,
                        },
                        None => ArgDispatchInfo::untyped(),
                    }
                }
                // Found but no declared type text, or a malformed same-scope
                // duplicate — untyped either way, never a guess.
                CallerScopeSymbol::Found(None) | CallerScopeSymbol::MalformedDuplicate => {
                    ArgDispatchInfo::untyped()
                }
            }
        }
        // An element of a declared array (`RequestHeaders[i, 1]`): the
        // array's element type, and a variable (it binds a `var` parameter).
        // Continia's `Http.AddRequestHeader(RequestHeaders[i, 1],
        // RequestHeaders[i, 2])` over `(Text, Text)` / `(Text, SecretText)`
        // stayed ambiguous. Indexing anything else (a Text's Char) stays
        // untyped.
        ExprKind::Index { base, .. } => {
            let declared = match &file.ir.expr(*base).kind {
                ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n)
                    if with_state == WithState::NoWithProven =>
                {
                    match caller_scope_symbol(n, routine, object_globals) {
                        CallerScopeSymbol::Found(Some(t)) => Some(t),
                        _ => None,
                    }
                }
                _ => None,
            };
            match declared.map(split_array_type) {
                Some(ArrayShape::Array { elem, .. }) => ArgDispatchInfo {
                    canonical: dispatch_canonical_type_text(elem, from, graph, index),
                    exact_text: Some(normalize_type_text(elem)),
                    literal_kind: None,
                    var_passable: true,
                },
                _ => ArgDispatchInfo::untyped(),
            }
        }
        // A concatenation with a Text literal (`'Bearer ' + AccessToken`): a
        // Text, unbounded. Base Application's `HttpWebRequestMgt.AddHeader(
        // 'Authorization', 'Bearer ' + AccessToken)` over `(Text, Text)` /
        // `(Text, SecretText)` stayed ambiguous.
        ExprKind::Binary {
            op: BinaryOp::Add,
            lhs,
            rhs,
        } if [*lhs, *rhs].iter().any(|&e| {
            matches!(
                file.ir.expr(e).kind,
                ExprKind::Literal(al_syntax::ir::Literal::Text(_))
            )
        }) =>
        {
            ArgDispatchInfo {
                canonical: Some(CanonicalArgType::Base("text".to_string())),
                exact_text: Some("text".to_string()),
                literal_kind: None,
                var_passable: false,
            }
        }
        // An object-id reference (`Database::Contact`, `Page::"…"`) is the
        // object's number, an Integer: Base Application's
        // `GetIntegrationTableMapping(Mapping, DATABASE::Contact)` over
        // `(…, RecordId)` / `(…, Integer)` stayed ambiguous.
        ExprKind::DatabaseReference(text, _) => {
            let keyword = text.split("::").next().unwrap_or("").trim();
            if [
                "database", "table", "page", "codeunit", "report", "query", "xmlport",
            ]
            .iter()
            .any(|k| keyword.eq_ignore_ascii_case(k))
            {
                ArgDispatchInfo {
                    canonical: Some(CanonicalArgType::Base("integer".to_string())),
                    exact_text: Some("integer".to_string()),
                    literal_kind: None,
                    var_passable: false,
                }
            } else {
                ArgDispatchInfo::untyped()
            }
        }
        ExprKind::Literal(lit) => match literal_canonical(lit) {
            Some((canonical, kind)) => {
                let text = match &canonical {
                    CanonicalArgType::Base(s) => s.clone(),
                    // `literal_canonical` never produces another.
                    CanonicalArgType::Object(_)
                    | CanonicalArgType::Generic { .. }
                    | CanonicalArgType::Array { .. }
                    | CanonicalArgType::VariesByBuild => {
                        unreachable!("literal_canonical only ever returns CanonicalArgType::Base")
                    }
                };
                ArgDispatchInfo {
                    canonical: Some(canonical),
                    exact_text: Some(text),
                    literal_kind: Some(kind),
                    var_passable: false,
                }
            }
            None => ArgDispatchInfo::untyped(),
        },
        // `Foo(this.Global)`: `this.` names an object GLOBAL only, never a
        // local or parameter (the keyword's whole point), and a `with` cannot
        // rebind it. Typed as the bare identifier arm types the global.
        // Without it an overload set picked on such an argument stayed
        // ambiguous (`this.Attic.Hoist(this.Lantern)`,
        // overloaded on `Codeunit` against `Text`).
        ExprKind::Member { object, member, .. }
            if matches!(
                &file.ir.expr(*object).kind,
                ExprKind::Identifier(t) if t.eq_ignore_ascii_case("this")
            ) =>
        {
            let global_lc = unquote_identifier(member).fold_identifier();
            // ENG-246 (Fable r3 R1): every global, the one a `TableNo` `OnRun` hides by name included.
            let mut decls =
                crate::program::body::ir_walk::this_globals(file, routine, object_globals)
                    .iter()
                    .filter(|v| v.name.fold_identifier() == global_lc);
            match (decls.next().and_then(|v| v.ty.as_deref()), decls.next()) {
                (Some(ty), None) => ArgDispatchInfo {
                    canonical: dispatch_canonical_type_text(ty, from, graph, index),
                    exact_text: Some(normalize_type_text(ty)),
                    literal_kind: None,
                    var_passable: true,
                },
                // No such global, no type text, or several declarations (`#if`
                // arms that may differ): untyped, never a guess.
                _ => ArgDispatchInfo::untyped(),
            }
        }
        // Member-field arg (Task 4, receiver-closure-and-arg-increments plan
        // — `Foo(Rec.Field)` / `Foo(Rec."Quoted Field")`): types the field's
        // DECLARED type via the SAME `field_in_table` machinery
        // `receiver.rs`'s record-field arm uses, gated identically:
        // - `with`-scope gate (module doc): the base identifier could be
        //   `with`-rebound, exactly like the bare-identifier arm above.
        // - Multi-hop guard: `object` must be a BARE Identifier/
        //   QuotedIdentifier — `Foo(A.B.Field)` (base itself a Member)
        //   declines, never partially typed.
        // - The base is resolved via caller-scope-EXACT `caller_scope_symbol`
        //   ONLY — deliberately NOT the implicit-Rec fallback
        //   (`receiver.rs`'s Step 3b): an implicit `Rec` with no DECLARED var
        //   in scope declines here (task brief: "implicit-Rec-without-
        //   declared-var base" is an explicit decline).
        // - The base's declared type must classify to `ParsedType::Record`
        //   and resolve to a real table in `from`'s dependency closure — a
        //   non-Record base or an unresolvable table declines.
        // - Routine-shadow guard (mirrors `receiver.rs`'s record-field arm
        //   EXACTLY): a same-named routine anywhere in the table's
        //   visibility-scoped surface declines — AL's parens-optional
        //   zero-arg call makes a bare `Member` structurally ambiguous
        //   between a field access and a parens-less routine call.
        // - `var_passable: true` (T1.6, deep-review-remediation plan —
        //   REVERSES the prior hardcoded `false`). The plan-doc trail across
        //   TWO earlier rounds disagreed on this without ever running a
        //   compiler: one round asserted "record fields ARE generally
        //   var-passable"; the next ("correcting" it) asserted the opposite
        //   ("AL requires a VARIABLE for a `var` argument... a field
        //   expression is never itself a variable") and shipped `false` with
        //   an explicit "No investigation" note. Live-probed this task
        //   (`al.exe` v18.0.37.11445, CDO's `.alpackages` cache, platform/
        //   application `28.0.0.0`): a `var Code[20]` parameter called with
        //   a plain table field (`Cust."No."`), a FlowField (`Cust."Balance
        //   (LCY)"`), and a field of a `temporary` record (`TempCust."No."`)
        //   ALL compile with ZERO diagnostics — refuting the "false" round's
        //   premise directly. A negative control in the SAME probe project
        //   confirms the harness genuinely type-checks: a literal argument
        //   in the same `var` position reports `AL0133: cannot convert from
        //   'Text' to 'var Code[20]'`, and an undefined field name reports
        //   `AL0132`. `var_passable` therefore now mirrors the declared-var
        //   bare-identifier arm above exactly (both ARE variables, just
        //   reached via different AST shapes) — the ONLY remaining
        //   elimination for a `var` position is a literal/call-result
        //   argument (never itself a variable, module doc), unchanged.
        ExprKind::Member { object, member, .. } => {
            if with_state != WithState::NoWithProven {
                return ArgDispatchInfo::untyped();
            }
            let base_name = match &file.ir.expr(*object).kind {
                ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n) => n,
                // Multi-hop base (itself a Member/Call/…): only a RecordRef or
                // FieldRef one types its member
                // (`Kettle.Lid().Number`), off the base's own type.
                _ => {
                    let base = type_one_arg(
                        file,
                        file.ir.expr(*object),
                        routine,
                        object_globals,
                        from,
                        graph,
                        index,
                        surface,
                        with_state,
                    );
                    return match base.exact_text.as_deref() {
                        Some(kw @ ("recordref" | "fieldref")) => {
                            ref_member_arg(kw, member, from, graph, index)
                        }
                        _ => ArgDispatchInfo::untyped(),
                    };
                }
            };
            let Some(from_object) = object_by_id(graph, from) else {
                return ArgDispatchInfo::untyped();
            };
            let table_id = match caller_scope_symbol(base_name, routine, object_globals) {
                CallerScopeSymbol::Found(Some(base_ty_text)) => {
                    let parsed = classify_type_text(base_ty_text);
                    match parsed {
                        ParsedType::RecordRef => {
                            return ref_member_arg("recordref", member, from, graph, index);
                        }
                        ParsedType::FieldRef => {
                            return ref_member_arg("fieldref", member, from, graph, index);
                        }
                        _ => {}
                    }
                    // A framework variable's parens-less member
                    // (`Response.Content`): the kind it returns
                    // (`framework_returns`), named by its AL keyword. Only a
                    // kind whose name IS one types; a generic or grouped kind
                    // (List, Xml) or a modelling one (Scalar, PageInstance)
                    // stays untyped.
                    if let ParsedType::Framework(kind) = &parsed {
                        let member_lc = unquote_identifier(member).fold_identifier();
                        return framework_kind_arg(
                            framework_return_kind(kind, &member_lc, true, 0),
                            from,
                            graph,
                            index,
                        );
                    }
                    let ParsedType::Record { table_ref } = parsed else {
                        return ArgDispatchInfo::untyped();
                    };
                    match index.resolve_object_ref(
                        graph,
                        from.clone(),
                        ObjectKind::Table,
                        &table_ref,
                    ) {
                        ObjectRefResolution::Unique(id) => id,
                        ObjectRefResolution::Ambiguous
                        | ObjectRefResolution::OutOfClosure
                        | ObjectRefResolution::Unresolved => return ArgDispatchInfo::untyped(),
                    }
                }
                // S9.0e: an undeclared `Rec`/`xRec` is the object's implicit
                // record, typed the way the receiver typer's Step 3b types it
                // (Table, TableExtension, Page SourceTable, report dataitem).
                CallerScopeSymbol::NotFound
                    if matches!(base_name.fold_identifier().as_str(), "rec" | "xrec") =>
                {
                    match infer_implicit_rec(routine, from_object, graph, index) {
                        ReceiverType::Record { table: Some(id) } => id,
                        _ => return ArgDispatchInfo::untyped(),
                    }
                }
                // Found(None) / NotFound / MalformedDuplicate.
                _ => return ArgDispatchInfo::untyped(),
            };
            let field_lc = unquote_identifier(member).fold_identifier();
            if index.table_scope_has_routine(graph, from_object, &table_id, &field_lc) {
                return ArgDispatchInfo::untyped();
            }
            if let Some(field) = index.field_in_table(graph, from_object, &table_id, &field_lc) {
                return ArgDispatchInfo {
                    canonical: dispatch_canonical_type_text(&field.type_text, from, graph, index),
                    exact_text: Some(normalize_type_text(&field.type_text)),
                    literal_kind: None,
                    var_passable: true,
                };
            }
            // S9.0e: not a field — a record built-in read without parens
            // (`Rec.RecordId`, `Rec.SystemId`), typed by its return. Never
            // var-passable: it is a call result, not a variable.
            let keyword = match record_builtin_return_kind(&field_lc, true, 0)
                .or_else(|| record_builtin_return_kind(&field_lc, false, 0))
            {
                Some(FrameworkKind::RecordId) => "recordid",
                Some(FrameworkKind::Guid) => "guid",
                Some(FrameworkKind::DateTime) => "datetime",
                Some(FrameworkKind::Text) => "text",
                _ => return ArgDispatchInfo::untyped(),
            };
            ArgDispatchInfo {
                canonical: Some(CanonicalArgType::Base(keyword.to_string())),
                exact_text: Some(keyword.to_string()),
                literal_kind: None,
                var_passable: false,
            }
        }
        // Call-result arg (T3, pageext-merge-and-final-residual plan): `Foo
        // (GetCount())` / `Foo(X.Method())` — types the INNER call's return
        // value, dispatching on the inner call's OWN `function` shape:
        // - Bare `Identifier`/`QuotedIdentifier` — mirrors Step 5's guards
        //   (`receiver::infer_call_result_receiver`): the local/param/global
        //   SHADOW guard, then a SINGLE-route `resolve_bare` query. See
        //   `type_call_result_arg_bare`'s doc.
        // - `Member{object, member}` — mirrors Step 6's cross-object-chain
        //   base typing (`receiver::infer_cross_object_chain_receiver`): the
        //   base is typed via the SAME caller-scope-EXACT path the plain
        //   `Member` arm above uses (WithState-gated), then a SINGLE-route
        //   `resolve_member` query. See `type_call_result_arg_member`'s doc.
        // - Anything else (a further-nested `Call`/`Index`/… as the
        //   function) — out of this increment's scope, declines.
        ExprKind::Call {
            function,
            args: inner_args,
        } => match &file.ir.expr(*function).kind {
            ExprKind::Identifier(fname) | ExprKind::QuotedIdentifier(fname) => {
                type_call_result_arg_bare(
                    file,
                    *function,
                    fname,
                    inner_args.len(),
                    routine,
                    object_globals,
                    from,
                    graph,
                    index,
                    surface,
                    with_state,
                )
            }
            ExprKind::Member {
                object: base_expr,
                member,
                ..
            } => type_call_result_arg_member(
                file,
                *base_expr,
                member,
                inner_args.len(),
                routine,
                object_globals,
                from,
                graph,
                index,
                surface,
                with_state,
            ),
            _ => ArgDispatchInfo::untyped(),
        },
        // Boolean comparison/logical operators (T3, part b): AL defines
        // Eq/Ne/Lt/Le/Gt/Ge/And/Or/Xor/In UNCONDITIONALLY as Boolean-yielding
        // — no operand inspection needed or wanted (typing them from the
        // OPERATOR alone is exactly as sound as typing a literal, and avoids
        // recursing into arbitrarily complex operand sub-expressions). Every
        // other operator (arithmetic `Add`/`Sub`/`Mul`/`Div`/`IntDiv`/`Mod`,
        // and the catch-all `Other`) stays untyped — including a Text `+`
        // concatenation, which is NOT boolean-typed just because it shares
        // the `Add` variant with numeric addition (module doc's cardinal
        // rule: no guessing). Not itself a literal (`literal_kind: None` —
        // the C6 literal-forbidden-family gate never applies to a computed
        // Boolean) and never var-passable (an operator result is never a
        // variable).
        ExprKind::Binary { op, .. } => match op {
            BinaryOp::Eq
            | BinaryOp::Ne
            | BinaryOp::Lt
            | BinaryOp::Le
            | BinaryOp::Gt
            | BinaryOp::Ge
            | BinaryOp::And
            | BinaryOp::Or
            | BinaryOp::Xor
            | BinaryOp::In => ArgDispatchInfo {
                canonical: Some(CanonicalArgType::Base("boolean".to_string())),
                exact_text: Some("boolean".to_string()),
                literal_kind: None,
                var_passable: false,
            },
            BinaryOp::Add
            | BinaryOp::Sub
            | BinaryOp::Mul
            | BinaryOp::Div
            | BinaryOp::IntDiv
            | BinaryOp::Mod
            | BinaryOp::Other => ArgDispatchInfo::untyped(),
        },
        // Parenthesized unwrap (T3, part b): `Foo((A = B))` types identically
        // to its unwrapped inner expression — parens carry no type
        // information of their own.
        ExprKind::Parenthesized(inner) => type_one_arg(
            file,
            file.ir.expr(*inner),
            routine,
            object_globals,
            from,
            graph,
            index,
            surface,
            with_state,
        ),
        // S9.5c: an enum value `"Probe Kind"::Open` types as its enum, so it
        // binds an `Enum "Probe Kind"` parameter over `Integer`/`InStream`
        // overloads (alc 18.0.41.45789 + altool graph: `EN(Enum)`/`EN(InStream)`
        // and `EI(Enum)`/`EI(Integer)` both bind the Enum overload). Only a
        // bare qualifier that names an enum: `R.Kind::A` (an option field's
        // value) and `K::A` with `K` an Option variable are option values,
        // which bind `Integer` (`EI(R.Kind::A)` binds `EI(Integer)`), so they
        // stay untyped. G27: `K::A` with `K` a variable DECLARED `Enum X` is a
        // value of X (BaseApp's `PriceSourceList.Add(SourceType::"All
        // Customers")`, `SourceType: Enum "Price Source Type"`), typed as the
        // bare `K` is; and the keyword form `Enum::"X"::A` is X's. Gated on
        // `with` like the bare-identifier arm: a field of the `with` record
        // could take the name.
        ExprKind::QualifiedEnum { enum_type, .. } => {
            if with_state != WithState::NoWithProven {
                return ArgDispatchInfo::untyped();
            }
            let enum_named = |name: &String| {
                let oref = ObjectRef::Name {
                    raw: name.clone(),
                    normalized_lc: name.fold_identifier(),
                    namespace: None,
                };
                match index.resolve_object_ref(graph, from.clone(), ObjectKind::Enum, &oref) {
                    ObjectRefResolution::Unique(id) => ArgDispatchInfo {
                        canonical: Some(CanonicalArgType::Object(id)),
                        exact_text: Some(normalize_type_text(&format!("Enum \"{name}\""))),
                        literal_kind: None,
                        var_passable: false,
                    },
                    ObjectRefResolution::Ambiguous
                    | ObjectRefResolution::OutOfClosure
                    | ObjectRefResolution::Unresolved => ArgDispatchInfo::untyped(),
                }
            };
            match &file.ir.expr(*enum_type).kind {
                ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n) => {
                    match caller_scope_symbol(n, routine, object_globals) {
                        CallerScopeSymbol::NotFound => {
                            let named = enum_named(n);
                            // A value of a built-in option type
                            // (`TextEncoding::UTF8`, `Verbosity::Normal`): its
                            // type is that keyword, as a parameter declared with
                            // it canonicalizes (System Application's
                            // `TempBlob.CreateInStream(TextEncoding::UTF8)` stayed
                            // ambiguous with `CreateInStream(var InStream)`).
                            match BUILTIN_OPTION_TYPES
                                .iter()
                                .find(|t| t.eq_fold_identifier(n))
                            {
                                Some(t) if named.canonical.is_none() => ArgDispatchInfo {
                                    canonical: Some(CanonicalArgType::Base(t.to_string())),
                                    exact_text: Some(t.to_string()),
                                    literal_kind: None,
                                    var_passable: false,
                                },
                                _ => named,
                            }
                        }
                        CallerScopeSymbol::Found(Some(ty))
                            if ty.trim_start().to_ascii_lowercase().starts_with("enum ") =>
                        {
                            ArgDispatchInfo {
                                canonical: dispatch_canonical_type_text(ty, from, graph, index),
                                exact_text: Some(normalize_type_text(ty)),
                                literal_kind: None,
                                var_passable: false,
                            }
                        }
                        // An Option variable (an option value), no type text,
                        // or a malformed duplicate: never a guess.
                        CallerScopeSymbol::Found(_) | CallerScopeSymbol::MalformedDuplicate => {
                            ArgDispatchInfo::untyped()
                        }
                    }
                }
                // `Enum::"X"::A`: the inner `Enum::"X"` names X.
                ExprKind::QualifiedEnum {
                    enum_type: keyword,
                    value: x,
                } if matches!(&file.ir.expr(*keyword).kind,
                    ExprKind::Identifier(k) if k.eq_ignore_ascii_case("enum")) =>
                {
                    enum_named(x)
                }
                // `Rec."Field"::Value`: the field's declared enum (Base
                // Application's `CheckBlockedCustOnJnls(Customer,
                // GenJournalLine."Document Type"::Payment, true)` over `(…; DocType:
                // Enum …; …)` / `(…; var GenJnlLine: Record …; …)` stayed
                // ambiguous). Only an enum-typed field: a value, not a variable.
                ExprKind::Member { .. } => {
                    let field = type_one_arg(
                        file,
                        file.ir.expr(*enum_type),
                        routine,
                        object_globals,
                        from,
                        graph,
                        index,
                        surface,
                        with_state,
                    );
                    match field.canonical {
                        Some(CanonicalArgType::Object(ref id)) if id.kind == ObjectKind::Enum => {
                            ArgDispatchInfo {
                                var_passable: false,
                                literal_kind: None,
                                ..field
                            }
                        }
                        _ => ArgDispatchInfo::untyped(),
                    }
                }
                _ => ArgDispatchInfo::untyped(),
            }
        }
        // Any other expression shape stays untyped.
        _ => ArgDispatchInfo::untyped(),
    }
}

/// (a) bare-Identifier call-result arg (T3, pageext-merge-and-final-residual
/// plan, part a): mirrors `receiver::infer_call_result_receiver`'s (Step 5)
/// guards EXACTLY —
/// 1. **Local-shadowing guard FIRST**: a same-named param/local/global
///    SHADOWS a same-named procedure in AL (a local variable named
///    `GetCount` makes `GetCount()` an indexed/call-adjacent read on the
///    VARIABLE, never a routine call) — checked BEFORE ever consulting
///    `resolve_bare`, which cannot see this shadowing itself.
/// 2. **`resolve_bare` SINGLE-route query** (empty `args` — module doc:
///    "no recursion into `pick_candidate`"; `resolve_bare` is the thin
///    `args = &[]` wrapper, so this is automatic): a genuine same-object
///    overload ambiguity in the INNER call yields >1 routes, which the
///    `[route]` slice pattern declines on (the "2 same-arity inner
///    overloads -> untyped" negative fixture).
/// 3. **`RouteTarget::Routine`/`RouteTarget::AbiSymbol`** — read the
///    resolved routine's return type via [`call_result_arg_from_routine_node`]
///    (the Primitive-decline BYPASS — see that function's doc).
/// 4. **`RouteTarget::Builtin`** (part c) — consult the passive builtin-
///    return catalog ([`builtin_return_base_keyword`]), gated on
///    `resolve_bare` having POSITIVELY reported `Builtin` for this exact
///    name (never a bare name-string match — a source procedure that
///    SHADOWS one of the catalog's names resolves to `RouteTarget::Routine`
///    via Step 1 above, long before `resolve_bare` would ever report
///    `Builtin` for it, so the catalog is structurally unreachable for a
///    shadowed name).
/// 5. **`RouteTarget::Unresolved`** — untyped (name absent / arity mismatch
///    / an unproven builtin-precedence collision).
#[allow(clippy::too_many_arguments)]
fn type_call_result_arg_bare(
    file: &AlFile,
    function: ExprId,
    fname: &str,
    inner_arity: usize,
    routine: &RoutineDecl,
    object_globals: &[VarDecl],
    from: &ObjectNodeId,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
    surface: &dyn SurfaceReads,
    with_state: WithState,
) -> ArgDispatchInfo {
    let fname_lc = fname.fold_identifier();
    let shadowed = routine
        .params
        .iter()
        .any(|p| p.name.fold_identifier() == fname_lc)
        || routine
            .locals
            .iter()
            .any(|v| v.name.fold_identifier() == fname_lc)
        || object_globals
            .iter()
            .any(|v| v.name.fold_identifier() == fname_lc);
    if shadowed {
        return ArgDispatchInfo::untyped();
    }
    let Some(from_object) = object_by_id(graph, from) else {
        return ArgDispatchInfo::untyped();
    };
    let (_shape, routes) = resolve_bare_in_routine(
        file,
        function,
        routine,
        from_object,
        &fname_lc,
        inner_arity,
        graph,
        index,
        surface,
        with_state,
    );
    let build = file.ir.preproc_context(function);
    if result_varies_by_build(&routes, &fname_lc, build, from, graph, index) {
        return same_result_in_every_build(&routes, &fname_lc, inner_arity, graph)
            .map_or_else(ArgDispatchInfo::of_some_builds, ArgDispatchInfo::of_result);
    }
    let [route] = routes.as_slice() else {
        return ArgDispatchInfo::untyped();
    };
    if let RouteTarget::Builtin(BuiltinId(name)) = &route.target {
        return match builtin_return_base_keyword(name) {
            Some(kw) => ArgDispatchInfo {
                canonical: Some(CanonicalArgType::Base(kw.to_string())),
                exact_text: Some(kw.to_string()),
                literal_kind: None,
                var_passable: false,
            },
            None => ArgDispatchInfo::untyped(),
        };
    }
    let Some(node) = routine_node_for_type_query(route, inner_arity, from_object, graph, index)
    else {
        return ArgDispatchInfo::untyped();
    };
    call_result_arg_from_routine_node(node, from, graph, index)
}

/// (b) `Member`-function call-result arg (T3, part b): `Foo(X.Method())` —
/// mirrors `receiver::infer_cross_object_chain_receiver`'s (Step 6) base
/// typing + single-route contract:
/// 1. **`with`-scope gate FIRST** (mirrors the plain `Member`-field arm
///    above EXACTLY): the base identifier could be `with`-rebound, which the
///    caller-scope-EXACT lookup below structurally cannot see.
/// 2. **Bare-identifier base guard**: `object` must be a bare
///    `Identifier`/`QuotedIdentifier` — a multi-hop base (`A.B.Method()`)
///    declines rather than guess.
/// 3. **Caller-scope-EXACT base typing**: the base's declared type, via the
///    SAME `caller_scope_symbol` lookup the plain `Member` arm uses —
///    deliberately NOT the implicit-Rec fallback (same rationale as that
///    arm: an implicit `Rec` with no declared var in scope declines here).
/// 4. **SINGLE-route query (`resolve_member_with_args`)**: `base_receiver.Method()`'s
///    resolved route set must be EXACTLY one route (an interface fan-out or
///    a genuine same-object overload ambiguity — >1 routes — declines,
///    never a guessed pick); a `RouteTarget::Unresolved`/`Builtin` target
///    also declines (no member-builtin return catalog exists in this
///    increment — the passive catalog is bare-global-function-only, part
///    c).
/// 5. **Return-type read** via [`call_result_arg_from_routine_node`] (the
///    Primitive-decline bypass).
#[allow(clippy::too_many_arguments)]
fn type_call_result_arg_member(
    file: &AlFile,
    base_expr: ExprId,
    member: &str,
    inner_arity: usize,
    routine: &RoutineDecl,
    object_globals: &[VarDecl],
    from: &ObjectNodeId,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
    surface: &dyn SurfaceReads,
    with_state: WithState,
) -> ArgDispatchInfo {
    if with_state != WithState::NoWithProven {
        return ArgDispatchInfo::untyped();
    }
    let base_ty_text = match &file.ir.expr(base_expr).kind {
        ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n) => {
            match caller_scope_symbol(n, routine, object_globals) {
                // An enum value's `AsInteger()`: its ordinal (System
                // Application's `IsValidConnector(Connector.AsInteger())`).
                CallerScopeSymbol::Found(Some(t))
                    if inner_arity == 0
                        && unquote_identifier(member).fold_identifier() == "asinteger"
                        && t.trim_start().to_ascii_lowercase().starts_with("enum ") =>
                {
                    return ArgDispatchInfo {
                        canonical: Some(CanonicalArgType::Base("integer".to_string())),
                        exact_text: Some("integer".to_string()),
                        literal_kind: None,
                        var_passable: false,
                    };
                }
                // A collection's `Get(key)` / `Get(index)`: its declared value
                // type (`Dictionary of [Text, Text]` → Text). System
                // Application's `HttpContent.SetHeader(HeaderKey,
                // AdditionalHeaders.Get(HeaderKey))` over `(Text, Text)` /
                // `(Text, SecretText)` stayed ambiguous.
                CallerScopeSymbol::Found(Some(t))
                    if inner_arity == 1
                        && unquote_identifier(member).fold_identifier() == "get"
                        && let Some((base, targs)) = generic_type_args(t)
                        && let Some(value) = match (base.as_str(), targs.as_slice()) {
                            ("dictionary", [_, v]) => Some(*v),
                            ("list", [v]) => Some(*v),
                            _ => None,
                        } =>
                {
                    return ArgDispatchInfo {
                        canonical: dispatch_canonical_type_text(value, from, graph, index),
                        exact_text: Some(normalize_type_text(value)),
                        literal_kind: None,
                        var_passable: false,
                    };
                }
                CallerScopeSymbol::Found(Some(t)) => t,
                // `"Enum Name".FromInteger(i)` on an enum type (no variable
                // of that name): a value of that enum. Base Application's
                // `ShowComments("Service Comment Line Type".FromInteger(Type))`
                // over `(Option …)` / `(Enum …)` stayed ambiguous.
                CallerScopeSymbol::NotFound
                    if inner_arity == 1
                        && unquote_identifier(member).fold_identifier() == "frominteger" =>
                {
                    let oref = ObjectRef::Name {
                        raw: n.clone(),
                        normalized_lc: n.fold_identifier(),
                        namespace: None,
                    };
                    return match index.resolve_object_ref(
                        graph,
                        from.clone(),
                        ObjectKind::Enum,
                        &oref,
                    ) {
                        ObjectRefResolution::Unique(id) => ArgDispatchInfo {
                            canonical: Some(CanonicalArgType::Object(id)),
                            exact_text: Some(normalize_type_text(&format!("Enum \"{n}\""))),
                            literal_kind: None,
                            var_passable: false,
                        },
                        _ => ArgDispatchInfo::untyped(),
                    };
                }
                _ => return ArgDispatchInfo::untyped(),
            }
        }
        // `this.Global.Method()` (S9.0e): `this.` names an object global,
        // never a local or parameter.
        ExprKind::Member { object, member, .. }
            if matches!(
                &file.ir.expr(*object).kind,
                ExprKind::Identifier(t) if t.eq_ignore_ascii_case("this")
            ) =>
        {
            let global_lc = unquote_identifier(member).fold_identifier();
            // ENG-246 (Fable r3 R1): every global, the one a `TableNo` `OnRun` hides by name included.
            match crate::program::body::ir_walk::this_globals(file, routine, object_globals)
                .iter()
                .find(|v| v.name.fold_identifier() == global_lc)
                .and_then(|v| v.ty.as_deref())
            {
                Some(t) => t,
                None => return ArgDispatchInfo::untyped(),
            }
        }
        // An enum value's name or ordinal list read by `Get`
        // (`Method.Names.Get(i)`, a `List of [Text]`; `Ordinals`, of
        // [Integer]): System Application's `SetHttpMethod(Method.Names.Get(
        // …))` over `Text` / `Enum "Http Method"` stayed ambiguous.
        ExprKind::Member {
            object,
            member: list,
            ..
        } if unquote_identifier(member).fold_identifier() == "get" && inner_arity == 1 => {
            let is_enum = match &file.ir.expr(*object).kind {
                ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n) => matches!(
                    caller_scope_symbol(n, routine, object_globals),
                    CallerScopeSymbol::Found(Some(t))
                        if t.trim_start().to_ascii_lowercase().starts_with("enum ")
                ),
                _ => false,
            };
            let keyword = match unquote_identifier(list).fold_identifier().as_str() {
                "names" if is_enum => "text",
                "ordinals" if is_enum => "integer",
                _ => return ArgDispatchInfo::untyped(),
            };
            return ArgDispatchInfo {
                canonical: Some(CanonicalArgType::Base(keyword.to_string())),
                exact_text: Some(keyword.to_string()),
                literal_kind: None,
                var_passable: false,
            };
        }
        // Any other multi-hop base (a Call, a deeper Member, …): only a
        // framework-typed one types the call, by the kind its member returns
        // (`Token.AsValue().AsText()`, for a dependency procedure over
        // `Text` / `Enum`). Anything else declines rather than guesses.
        _ => {
            let base = type_one_arg(
                file,
                file.ir.expr(base_expr),
                routine,
                object_globals,
                from,
                graph,
                index,
                surface,
                with_state,
            );
            let member_lc = unquote_identifier(member).fold_identifier();
            return match base.exact_text.as_deref().map(classify_type_text) {
                Some(ParsedType::Framework(kind)) => framework_kind_arg(
                    framework_return_kind(&kind, &member_lc, true, inner_arity),
                    from,
                    graph,
                    index,
                ),
                _ => ArgDispatchInfo::untyped(),
            };
        }
    };
    let Some(from_object) = object_by_id(graph, from) else {
        return ArgDispatchInfo::untyped();
    };
    let base_receiver =
        parsed_type_to_receiver(classify_type_text(base_ty_text), from_object, graph, index);
    let member_lc = unquote_identifier(member).fold_identifier();
    // An interface method (`Function.GetName()`): the interface's own
    // declared return type, which every implementer shares. System
    // Application's `SetFunctionAsToolChoice(Function.GetName())` over
    // `(Interface "AOAI Function")` / `(Text)` stayed ambiguous.
    if let Some(node) = crate::program::resolve::receiver::interface_own_routine_node(
        &base_receiver,
        &member_lc,
        inner_arity,
        graph,
        index,
    ) {
        return call_result_arg_from_routine_node(node, from, graph, index);
    }
    let build = file.ir.preproc_context(base_expr);
    let (_shape, routes) = resolve_member_with_args(
        &base_receiver,
        &member_lc,
        inner_arity,
        from_object,
        graph,
        index,
        surface,
        &[],
        build,
    );
    if result_varies_by_build(&routes, &member_lc, build, from, graph, index) {
        return same_result_in_every_build(&routes, &member_lc, inner_arity, graph)
            .map_or_else(ArgDispatchInfo::of_some_builds, ArgDispatchInfo::of_result);
    }
    let route = match routes.as_slice() {
        [route] => route,
        // Same-arity overloads that all return the same type: the call is
        // that type whichever one binds. System Application's
        // `CreateFile(FilePath, AFSHttpContentHelper.GetContentLength(InStream),
        // …)`, `GetContentLength` being `(var InStream)` / `(Text)`, both
        // Integer, over `(…; InStream; …)` / `(…; Integer; …)` stayed ambiguous.
        [_, _, ..] => {
            let typed = routes.iter().map(|r| {
                if !matches!(
                    r.target,
                    RouteTarget::Routine(_) | RouteTarget::AbiSymbol { .. }
                ) {
                    return None;
                }
                routine_node_for_type_query(r, inner_arity, from_object, graph, index)
                    .map(|n| call_result_arg_from_routine_node(n, from, graph, index))
                    .filter(|a| a.canonical.is_some())
            });
            let typed: Option<Vec<ArgDispatchInfo>> = typed.collect();
            let Some([first, rest @ ..]) = typed.as_deref() else {
                return ArgDispatchInfo::untyped();
            };
            let agree = |a: &ArgDispatchInfo| {
                a.canonical == first.canonical && a.exact_text == first.exact_text
            };
            // ENG-1243: they disagree, and a build that lacks one leaves the call to another.
            let varies = || {
                typed.iter().flatten().any(ArgDispatchInfo::varies_by_build)
                    || routes.iter().any(|r| {
                        matches!(&r.target, RouteTarget::Routine(rid)
                            if may_be_absent(&[rid], build, from, graph, index))
                    })
            };
            return if rest.iter().all(agree) {
                first.clone()
            } else if varies() {
                ArgDispatchInfo::of_some_builds()
            } else {
                ArgDispatchInfo::untyped()
            };
        }
        [] => return ArgDispatchInfo::untyped(),
    };
    // A record's platform method (`Line.RecordId()`): its documented return
    // (`record_builtin_return_kind`), as the parens-less `Rec.RecordId` arm
    // types it. Business Foundation's `AddAction(ErrorInfo, Line.RecordId(),
    // …)` over `RecordId` / `Code[20]` stayed ambiguous.
    // A RecordRef's/FieldRef's (`RecRef.Number()`, Continia CDN's
    // `IsSalesDocument(RecordRef.Number())`), as the parens-less form.
    if matches!(route.target, RouteTarget::Builtin(_)) {
        match &base_receiver {
            // A framework method (`Token.AsValue()`): the kind it returns.
            ReceiverType::Framework(kind) => {
                // An Integer result, which the return table's generic
                // `Scalar` does not say (MS Learn methods-auto/recordid, /list,
                // /dictionary, /jsonarray, /text): Base Application's
                // `GetIntegrationTableMapping(Mapping, RecordID.TableNo())` over
                // `(…, RecordId)` / `(…, Integer)` stayed ambiguous.
                use crate::program::resolve::receiver::FrameworkKind as F;
                if matches!(
                    (kind, member_lc.as_str(), inner_arity),
                    (F::RecordId, "tableno", 0)
                        | (F::List | F::Dictionary | F::JsonArray, "count", 0)
                        | (F::Text, "indexof" | "lastindexof", 1 | 2)
                ) {
                    return ArgDispatchInfo {
                        canonical: Some(CanonicalArgType::Base("integer".to_string())),
                        exact_text: Some("integer".to_string()),
                        literal_kind: None,
                        var_passable: false,
                    };
                }
                return framework_kind_arg(
                    framework_return_kind(kind, &member_lc, true, inner_arity),
                    from,
                    graph,
                    index,
                );
            }
            ReceiverType::RecordRef => {
                return ref_member_arg("recordref", member, from, graph, index);
            }
            ReceiverType::FieldRef => {
                return ref_member_arg("fieldref", member, from, graph, index);
            }
            _ => {}
        }
    }
    if matches!(route.target, RouteTarget::Builtin(_))
        && matches!(base_receiver, ReceiverType::Record { .. })
    {
        return record_builtin_return_keyword(&member_lc, inner_arity)
            .map_or_else(ArgDispatchInfo::untyped, ArgDispatchInfo::of_result);
    }
    if matches!(
        route.target,
        RouteTarget::Unresolved | RouteTarget::Builtin(_)
    ) {
        return ArgDispatchInfo::untyped();
    }
    let Some(node) = routine_node_for_type_query(route, inner_arity, from_object, graph, index)
    else {
        return ArgDispatchInfo::untyped();
    };
    call_result_arg_from_routine_node(node, from, graph, index)
}

/// Read a resolved call-result routine's return type as an
/// [`ArgDispatchInfo`], applying the SAME structural safety guards
/// [`receiver::receiver_from_routine_node`] (private to that module) applies
/// to a call-result RECEIVER base — the `abi_overload_collapsed` short-
/// circuit AND the `return_type_id` ABI structured cross-validation (Task 2,
/// cross-object-chains plan: the ABI's own declared Subtype `(name, id)`
/// pair must agree with the object the NAME resolves to, or the signal is
/// untrustworthy and declines) — WITHOUT that function's Primitive-decline
/// (T3 plan addendum, BINDING: "the Primitive-decline bypass keeps every
/// other guard verbatim" — an ARGUMENT position WANTS exactly the
/// scalar/primitive shapes a receiver dispatch base would reject, since a
/// primitive has no further members to dispatch on but is exactly what an
/// argument position needs).
///
/// `routine_node_for_type_query` (the caller's own choke point) ALREADY
/// applies the `abi_overload_collapsed` check and the ABI-PREFIX UNIQUENESS
/// GUARD before this function ever sees `node` — the check here is defense-
/// in-depth (mirrors `receiver_from_routine_node`'s own re-check for the
/// `interface_own_routine_node` path it must cover).
fn call_result_arg_from_routine_node(
    node: &RoutineNode,
    from: &ObjectNodeId,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
) -> ArgDispatchInfo {
    if node.abi_overload_collapsed {
        return ArgDispatchInfo::untyped();
    }
    let Some(ty_text) = node.return_type.as_deref() else {
        // ENG-1243: its `#if` copies return different types.
        return if node.returns_vary {
            ArgDispatchInfo::of_some_builds()
        } else {
            ArgDispatchInfo::untyped()
        };
    };
    // ENG-152: an interface return type binds in the callee's app, as the
    // receiver path's `declared_in` does.
    let scope = match classify_type_text(ty_text) {
        ParsedType::Interface { .. } => &node.id.object,
        _ => from,
    };
    let canonical = dispatch_canonical_type_text(ty_text, scope, graph, index);
    if let Some((_name, id)) = &node.return_type_id {
        match &canonical {
            Some(CanonicalArgType::Object(oid)) => match object_by_id(graph, oid) {
                Some(obj) if obj.declared_id == Some(*id) => {}
                _ => return ArgDispatchInfo::untyped(),
            },
            _ => return ArgDispatchInfo::untyped(),
        }
    }
    match canonical {
        Some(c) => ArgDispatchInfo {
            canonical: Some(c),
            exact_text: Some(normalize_type_text(ty_text)),
            literal_kind: None,
            var_passable: false,
        },
        None => ArgDispatchInfo::untyped(),
    }
}

/// Passive builtin-return catalog (T3, part c): the return TYPE (base
/// keyword, length-independent) of a small, high-value set of ubiquitous AL
/// GLOBAL builtin functions. Consulted ONLY after `resolve_bare` has
/// POSITIVELY reported `RouteTarget::Builtin` for the SAME name (never a
/// bare name-string match — see [`type_call_result_arg_bare`]'s doc for why
/// a shadowed name never reaches this catalog at all). Per-entry cited
/// against the `methods-auto` Microsoft Learn reference (mirrors
/// `framework_returns.rs`'s per-entry citation discipline); an uncataloged
/// builtin name (`RouteTarget::Builtin` for a name not listed here) stays
/// untyped, never guessed.
///
/// - `StrSubstNo`: <https://learn.microsoft.com/en-us/dynamics365/business-central/dev-itpro/developer/methods-auto/text/text-strsubstno-method>
/// - `Format`: <https://learn.microsoft.com/en-us/dynamics365/business-central/dev-itpro/developer/methods-auto/system/system-format-joker-integer-integer-method>
/// - `CopyStr`: <https://learn.microsoft.com/en-us/dynamics365/business-central/dev-itpro/developer/methods-auto/text/text-copystr-method>
/// - `LowerCase`: <https://learn.microsoft.com/en-us/dynamics365/business-central/dev-itpro/developer/methods-auto/text/text-lowercase-method>
/// - `UpperCase`: <https://learn.microsoft.com/en-us/dynamics365/business-central/dev-itpro/developer/methods-auto/text/text-uppercase-method>
/// - `Round`: <https://learn.microsoft.com/en-us/dynamics365/business-central/dev-itpro/developer/methods-auto/system/system-round-method>
/// - `StrLen`: <https://learn.microsoft.com/en-us/dynamics365/business-central/dev-itpro/developer/methods-auto/text/text-strlen-method>
///
/// S9.0e added the rest (same `methods-auto` reference, `text/` and `system/`):
/// `DelChr`, `ConvertStr`, `PadStr`, `SelectStr`, `IncStr` and `GetUrl` return
/// Text; `SecretStrSubstNo` returns SecretText; `CurrentDateTime` and
/// `CreateDateTime` a DateTime; `Today`, `WorkDate` and `DT2Date` a Date;
/// `Time` and `DT2Time` a Time; `CreateGuid` a Guid (Base Application's
/// `Convert.ToBase64(CreateGuid())` over `(Text)` / `(SecretText)` /
/// `(InStream)` stayed ambiguous). The receiver typer (`receiver.rs`, Step 5)
/// reads this catalog too, for `Format(X).Trim()`-style chains.
const BUILTIN_RETURN_TEXT_CATALOG: &[(&str, &str)] = &[
    ("strsubstno", "text"),
    ("format", "text"),
    ("copystr", "text"),
    ("lowercase", "text"),
    ("uppercase", "text"),
    ("round", "decimal"),
    ("strlen", "integer"),
    ("delchr", "text"),
    ("convertstr", "text"),
    ("padstr", "text"),
    ("selectstr", "text"),
    ("incstr", "text"),
    ("geturl", "text"),
    ("secretstrsubstno", "secrettext"),
    ("currentdatetime", "datetime"),
    ("createdatetime", "datetime"),
    ("today", "date"),
    ("workdate", "date"),
    ("dt2date", "date"),
    ("time", "time"),
    ("dt2time", "time"),
    ("createguid", "guid"),
];

/// Look up `name_lc` in [`BUILTIN_RETURN_TEXT_CATALOG`] — `None` for any
/// name not listed (fail-closed: absence is untyped, never a guess).
pub(crate) fn builtin_return_base_keyword(name_lc: &str) -> Option<&'static str> {
    BUILTIN_RETURN_TEXT_CATALOG
        .iter()
        .find(|(n, _)| *n == name_lc)
        .map(|(_, t)| *t)
}

/// Build the full [`ParamDispatchInfo`] list for one candidate's parameters,
/// as seen from `from` (the CANDIDATE's OWN declaring object identity — an
/// object-bearing param type resolves against the object that DECLARED the
/// routine, not the caller). Returns `None` — "missing candidate metadata",
/// degrading the WHOLE call per the module doc — when ANY parameter has no
/// declared type text, or its declared type fails canonicalization
/// (unresolvable object reference).
///
/// # `parse_incomplete` gate (Task 2 review, Finding 3)
///
/// `decl.params` is trusted verbatim below — but a `parse_incomplete` decl
/// means the parser already recovered from a syntax error somewhere INSIDE
/// this routine's own declaration, and a param TYPE is the very first place
/// this module lets candidate metadata adjudicate between overloads. A
/// recovery artifact masquerading as a legitimate declared type there could
/// feed a confident (and possibly WRONG) pick. Fail closed uniformly with
/// every other codebase consumer of this flag (`engine::l5`'s detectors,
/// `l3_workspace`'s coverage report, etc. all skip a `parse_incomplete`
/// routine rather than trust its recovered shape): treat it exactly like
/// missing candidate metadata, degrading the WHOLE call, never a partial or
/// best-effort read of the recovered params.
pub(crate) fn candidate_param_infos(
    meta: &crate::program::resolve::decl_surface::RoutineMeta,
    from: &ObjectNodeId,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
) -> Option<Vec<ParamDispatchInfo>> {
    if meta.parse_incomplete {
        return None;
    }
    let mut out = Vec::with_capacity(meta.params.len());
    for p in &meta.params {
        let ty = p.ty.as_deref()?;
        let canonical = dispatch_canonical_type_text(ty, from, graph, index)?;
        out.push(ParamDispatchInfo {
            canonical,
            exact_text: normalize_type_text(ty),
            by_ref: p.by_ref,
        });
    }
    Some(out)
}

/// ABI-AWARE canonicalization of one retained ABI parameter (Task 2,
/// roadmap-closure plan, round-1 addendum, BINDING; Task 2 review fix —
/// completeness gap closed): resolves an object-bearing Subtype via the SAME
/// semantic object identity [`dispatch_canonical_type_text`] uses for a
/// SOURCE parameter's declared text ([`ResolveIndex::resolve_object_ref`]) —
/// `Record 36` and `Record "Customer"` canonicalize IDENTICALLY iff they
/// resolve to the SAME table.
///
/// Two INDEPENDENT identity sources feed this, exactly mirroring
/// [`dispatch_canonical_type_text`]'s own object-resolution route:
/// - **TEXT identity**: `classify_type_text(&p.type_text)`'s own extracted
///   `table_ref`/`object_ref`/name — the SAME extraction
///   [`dispatch_canonical_type_text`] uses, genuinely present ONLY for the
///   `already_quoted`/`full` [`AbiParamRetained::subtype_tag`] shapes (see
///   `crate::engine::deps::symbol_reference::reconstruct_param_field_type`'s
///   doc) where `type_text` carries a REAL name/id, never for a bare outer
///   keyword with an empty name component (`no_subtype`/`id_only`/
///   `name_quoted`/`empty_subtype` — `type_text` there is JUST the keyword,
///   e.g. `"Record"`, and `classify_type_text` on that yields an empty-name
///   `ObjectRef::Name` — filtered out below as "no identity in text").
/// - **TUPLE identity**: the RAW `subtype_raw_name`/`subtype_id` pair — a raw
///   Subtype Name wins over a raw Subtype Id when both happen to be present
///   (mirrors `classify_type_text`'s own name-over-id preference).
///
/// Resolution order: when ONLY one source carries an identity, use it
/// (this is the completeness fix — an `already_quoted` shape with NO
/// accompanying `Subtype` at all previously fell straight to the "neither a
/// raw name nor a raw id" `None` below, even though `type_text` itself
/// already carried the full identity). When BOTH sources carry an identity,
/// cross-validate: resolve each independently and require them to name the
/// SAME object — any disagreement (including either side failing to resolve
/// uniquely) degrades to `None` rather than silently preferring one source
/// over the other (fail-closed; the two sources are expected to be
/// redundant, never contradictory, so a mismatch is a signal to decline, not
/// arbitrate).
///
/// `None` — untyped, degrading the WHOLE call (module doc's cardinal rule) —
/// whenever no identity is resolvable:
/// - an empty `type_text` (no outer keyword at all — the ABI's own
///   `no_type_definition`/`no_name` degradation shapes);
/// - an object-bearing outer keyword with NEITHER a text-carried identity NOR
///   a raw name/id tuple to resolve (`no_subtype`/`empty_subtype`);
/// - a name/id that does not resolve to EXACTLY one object in `from`'s
///   dependency closure (ambiguous/out-of-closure/unresolved);
/// - the text and tuple identities are BOTH present but disagree (resolve to
///   different objects, or either fails to resolve uniquely).
///
/// A NON-object-bearing keyword (scalar/Framework/RecordRef/Dynamic/…) is
/// canonicalized via the ordinary base-keyword route unchanged — `type_text`
/// is always the FULL, correctly-shaped text for these (no `Subtype` ever
/// attaches to a non-object type), so there is nothing to reach past.
fn abi_param_canonical(
    p: &AbiParamRetained,
    from: &ObjectNodeId,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
) -> Option<CanonicalArgType> {
    if p.type_text.trim().is_empty() {
        return None;
    }
    let (object_kind, text_ref) = match classify_type_text(&p.type_text) {
        ParsedType::Record { table_ref } => (ObjectKind::Table, Some(table_ref)),
        ParsedType::Object { kind, object_ref } => (kind, Some(object_ref)),
        // A symbol parameter's bare type name is its own package's scope, as
        // `resolve_object_ref` reads it from `from` (ENG-152: the qualifier,
        // if any, does not reach symbol type text).
        ParsedType::Interface { name, .. } => (
            ObjectKind::Interface,
            Some(ObjectRef::Name {
                raw: name.clone(),
                normalized_lc: name,
                namespace: None,
            }),
        ),
        ParsedType::EnumType { name } => (
            ObjectKind::Enum,
            Some(ObjectRef::Name {
                raw: name.clone(),
                normalized_lc: name,
                namespace: None,
            }),
        ),
        // Scalar / Framework / RecordRef / FieldRef / KeyRef / ControlAddIn /
        // Dynamic / Primitive: no Subtype ever attaches, `type_text` is
        // already the full text — the ordinary route applies unchanged,
        // UNLESS an `of [...]` generic clause is present (mirrors
        // `dispatch_canonical_type_text`'s identical handling EXACTLY — the
        // SAME [`split_generic_clause`]/[`parse_generic_arg`] parser, so a
        // SOURCE candidate and an ABI candidate mixed in the SAME
        // `pick_candidate` call (`resolver::candidate_param_infos_either`)
        // can never disagree about a Dictionary/List generic's identity).
        _ => {
            return match split_generic_clause(&p.type_text) {
                (_, None) => Some(CanonicalArgType::Base(base_keyword(&p.type_text))),
                (first_tok, Some(Ok(inner))) => {
                    let parts = split_top_level_commas(inner)?;
                    let mut args = Vec::with_capacity(parts.len());
                    for part in parts {
                        args.push(parse_generic_arg(part, from, graph, index)?);
                    }
                    Some(CanonicalArgType::Generic {
                        base: base_keyword(first_tok),
                        args,
                    })
                }
                (_, Some(Err(()))) => None,
            };
        }
    };
    // An empty-name `ObjectRef` means `type_text` was JUST the bare outer
    // keyword with no name/id component at all (the `no_subtype`/`id_only`/
    // `name_quoted`/`empty_subtype` degradation shapes) — there is no
    // identity in the text to fall back to for those; only the raw Subtype
    // tuple below can supply one.
    let text_ref = text_ref.filter(
        |r| !matches!(r, ObjectRef::Name { normalized_lc, .. } if normalized_lc.is_empty()),
    );

    let tuple_ref = if let Some(name) = &p.subtype_raw_name {
        Some(ObjectRef::Name {
            raw: name.to_string(),
            normalized_lc: name.fold_identifier(),
            namespace: None,
        })
    } else {
        p.subtype_id.map(ObjectRef::Id)
    };

    let resolve_unique =
        |oref: &ObjectRef| match index.resolve_object_ref(graph, from.clone(), object_kind, oref) {
            ObjectRefResolution::Unique(id) => Some(id),
            ObjectRefResolution::Ambiguous
            | ObjectRefResolution::OutOfClosure
            | ObjectRefResolution::Unresolved => None,
        };

    match (text_ref, tuple_ref) {
        (Some(t), Some(u)) => {
            // Both sources carry an identity — cross-validate rather than
            // silently preferring one: only a PROVEN-same object is safe to
            // use (round-2-style landmine guard; see the doc's "Resolution
            // order").
            let t_id = resolve_unique(&t)?;
            let u_id = resolve_unique(&u)?;
            if t_id == u_id {
                Some(CanonicalArgType::Object(t_id))
            } else {
                None
            }
        }
        (Some(t), None) => resolve_unique(&t).map(CanonicalArgType::Object),
        (None, Some(u)) => resolve_unique(&u).map(CanonicalArgType::Object),
        (None, None) => None,
    }
}

/// Build the full [`ParamDispatchInfo`] list for one ABI (`TrustTier::
/// SymbolOnly`) candidate's parameters, as seen from `from` (the
/// CANDIDATE's OWN declaring object identity — mirrors
/// [`candidate_param_infos`]'s contract exactly, just sourced from
/// [`RoutineNode::abi_params`] instead of a `DeclSurface` `RoutineDecl`).
///
/// # The structural guard (Task 2 round-1 addendum, BINDING)
///
/// Accepts ONLY [`AbiParams::Complete`] — `Missing`/`CollapsedUntrusted` are
/// impossible to read into a pick BY TYPE, not merely by a forgettable
/// convention check (see [`AbiParams`]'s doc). `None` — "missing candidate
/// metadata", degrading the WHOLE call per this module's cardinal rule — for
/// any other outcome: `rid` not found in `graph.routines`, `abi_params` not
/// `Complete`, or any ONE parameter's [`abi_param_canonical`] canonicalization
/// failing (an unresolvable/degraded Subtype).
pub(crate) fn candidate_param_infos_abi(
    rid: &RoutineNodeId,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
) -> Option<Vec<ParamDispatchInfo>> {
    let node = graph.routine(rid)?;
    let AbiParams::Complete(params) = &node.abi_params else {
        return None;
    };
    let mut out = Vec::with_capacity(params.len());
    for p in params {
        let elem = abi_param_canonical(p, &rid.object, graph, index)?;
        // An array parameter's symbols give its element type and, apart, its
        // dimensions (`AbiParamRetained::array_dims`).
        let (canonical, exact_text) = match &p.array_dims {
            Some(dims) => (
                CanonicalArgType::Array {
                    dims: dims.chars().filter(|c| !c.is_whitespace()).collect(),
                    elem: Box::new(elem),
                },
                normalize_type_text(&format!("array[{dims}] of {}", p.type_text)),
            ),
            None => (elem, normalize_type_text(&p.type_text)),
        };
        out.push(ParamDispatchInfo {
            canonical,
            exact_text,
            by_ref: p.is_var,
        });
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// Compatibility + pick
// ---------------------------------------------------------------------------

/// Base keywords AL genuinely lets flow into one another via implicit
/// conversion at the language level (Text<->Code<->Char<->Label narrowing/
/// widening; Integer<->Decimal<->BigInteger numeric widening) — two DIFFERENT
/// keywords in the SAME family can never be PICKED-between (still exact-
/// keyword-only for equality, per the module doc), but a mismatch there is
/// NOT a proven-incompatible elimination either: it is UNDECIDED, and an
/// undecided candidate blocks a confident pick of anything else exactly like
/// an unmatched twin would (see [`position_provably_incompatible`]). A
/// mismatch OUTSIDE these families (e.g. `InStream` vs `Text`, or `Integer`
/// vs a Framework/object type) IS a proven, structural incompatibility — two
/// fundamentally disjoint runtime representations that no AL conversion
/// bridges — and eliminates the candidate.
///
/// This grouping applies UNIFORMLY to literal AND declared-var arguments — a
/// conservative superset of the plan's C6 addendum, which frames the
/// STRING-vs-Code/Char and INTEGER-vs-Decimal/BigInteger degrade rules as
/// literal-specific. The same real-world AL assignability reasoning applies
/// identically to a declared var of that family (a `Text`-typed variable is
/// exactly as "text-ish-adjacent" to `Code[20]` as a text literal is), and
/// erring toward the STRICTER (never-picks-when-undecided) reading is the
/// sound direction per the module doc's cardinal rule — it can only ever
/// produce FEWER picks than a literal-only scoping would, never a wrong one.
/// [`literal_forbidden_families`] additionally encodes the plan's literal
/// wording VERBATIM (redundant with this grouping for the two named pairs,
/// kept for direct traceability to the addendum text).
const TEXT_ISH_FAMILY: &[&str] = &["text", "code", "char", "label"];
const NUMERIC_FAMILY: &[&str] = &["integer", "decimal", "biginteger"];

/// Whether two DIFFERENT Base keywords belong to the same soft (non-
/// eliminating) family — see [`TEXT_ISH_FAMILY`]/[`NUMERIC_FAMILY`]'s doc.
/// Callers only invoke this after already establishing `a != b`.
fn same_soft_family(a: &str, b: &str) -> bool {
    (TEXT_ISH_FAMILY.contains(&a) && TEXT_ISH_FAMILY.contains(&b))
        || (NUMERIC_FAMILY.contains(&a) && NUMERIC_FAMILY.contains(&b))
}

/// The plan's C6 literal-typing wording, verbatim: the Base families a
/// literal of this [`LiteralKind`] is "contextually usable as but unproven"
/// — their mere PRESENCE in the candidate set at that position degrades the
/// call (see [`pick_candidate`]'s literal gate). Empty for a family with no
/// documented pair (Bool/Decimal — no fixture-proven cross-family literal
/// rule exists for them in this increment).
fn literal_forbidden_families(kind: LiteralKind) -> &'static [&'static str] {
    match kind {
        LiteralKind::Text => &["code", "char"],
        LiteralKind::Integer => &["decimal", "biginteger"],
        LiteralKind::Bool | LiteralKind::Decimal => &[],
    }
}

/// Whether `arg` EXACTLY matches `param` at one position — canonical-
/// identity EQUALITY (the ONLY basis for a pick — see the module doc's
/// cardinal rule), plus the `var`-mode ByRef-EXACT tightening (Round-2
/// closer C5), plus (S9.5c) the length fit of a by-value `Text`/`Code`
/// parameter ([`length_fits`]).
fn position_exact_match(arg: &ArgDispatchInfo, param: &ParamDispatchInfo) -> bool {
    let Some(arg_canonical) = arg.sure_type() else {
        return false;
    };
    if arg_canonical != &param.canonical {
        return false;
    }
    if !param.by_ref
        && matches!(&param.canonical, CanonicalArgType::Base(b) if b == "text" || b == "code")
        && !length_fits(arg.exact_text.as_deref(), &param.exact_text)
    {
        return false;
    }
    if param.by_ref {
        // A literal/call-result argument can never bind a `var` parameter —
        // sound elimination (module doc).
        if !arg.var_passable {
            return false;
        }
        // Length-EXACT identity for `var`, Base (scalar/Text/Code) types
        // and arrays (whose element carries the length) only — object-
        // bearing types have no "length" concept; the canonical Object(..)
        // equality above already IS their exact identity.
        if matches!(
            param.canonical,
            CanonicalArgType::Base(_) | CanonicalArgType::Array { .. }
        ) {
            match &arg.exact_text {
                Some(a_text) if *a_text == param.exact_text => {}
                _ => return false,
            }
        }
    }
    true
}

/// Whether a `Text`/`Code` argument of normalized type text `arg` reaches a
/// same-base parameter `param` without truncation, so the match is exact: an
/// unbounded parameter takes any argument; a bounded one only a bounded
/// argument no longer than it. Compiler-proven (S9.5c, alc 18.0.41.45789 +
/// altool graph): `Text[30]` binds `TL(Text[50])` over `TL(Code[20])`, while an
/// unbounded `Text` or a `Text[60]` there is AL0196 (ambiguous); `Code[10]`
/// binds `TC(Code[20])` but `Code[30]` binds `TC(Text)`. An argument whose
/// length is not known (`None`) is not exact against a bounded parameter.
fn length_fits(arg: Option<&str>, param: &str) -> bool {
    let len = |t: &str| {
        let first = t.split_whitespace().next().unwrap_or(t);
        extract_length_suffix(first).and_then(|n| n.parse::<u64>().ok())
    };
    let Some(param_len) = len(param) else {
        return true;
    };
    arg.and_then(len)
        .is_some_and(|arg_len| arg_len <= param_len)
}

/// Whether `param` is PROVEN incompatible with `arg` at one position — the
/// ELIMINATION test a non-picked candidate must satisfy at some position for
/// its presence to NOT block the pick (see [`pick_candidate`]). Distinct from
/// [`position_exact_match`]: a candidate can be neither an exact match NOR
/// provably incompatible (e.g. `Text` vs `Code[20]` — see [`same_soft_
/// family`]'s doc) — that UNDECIDED middle ground blocks a confident pick of
/// anything else, exactly like a genuine second exact match would.
fn position_provably_incompatible(
    arg: &ArgDispatchInfo,
    param: &ParamDispatchInfo,
    is_a: IsA<'_>,
) -> bool {
    let Some(arg_canonical) = arg.sure_type() else {
        return false;
    };
    // A by-value `Variant` parameter takes any argument (S9.5c probe: InStream,
    // Text, Date, Integer, Duration, Boolean, RecordId all bind one).
    if param.canonical.is_variant() && !param.by_ref {
        return false;
    }
    // A `Variant` argument converts into any parameter (alc 18.0.43: by value
    // into Integer, Record, Codeunit, InStream and Dictionary, `var` into
    // Integer, Record and Dictionary all compile), its content checked at run
    // time.
    if arg_canonical.is_variant() {
        return false;
    }
    // ENG-142 (review, sol): an interface parameter takes a value of any
    // interface derived from it and of any codeunit implementing either (alc
    // 18.0.41: `B := Z` for `Z: Interface IBaz` and `B := <codeunit implementing
    // IBaz>` for `B: Interface IBar`), through the program's relation (`is_a`).
    // A codeunit that implements neither stays apart (alc refuses it). By value
    // only, and only between DIFFERENT objects (review, sol r2): a `var`
    // parameter and the same type keep the checks below (passability).
    if let (CanonicalArgType::Object(a), CanonicalArgType::Object(p)) =
        (arg_canonical, &param.canonical)
        && !param.by_ref
        && a != p
        && p.kind == ObjectKind::Interface
        && matches!(a.kind, ObjectKind::Interface | ObjectKind::Codeunit)
        && is_a(a, p)
    {
        return false;
    }
    // Every DotNet type canonicalizes to `dotnet`, and whether one converts
    // with a simple AL value depends on the .NET type (alc 18.0.43: a `DotNet
    // MemoryStream` into InStream and OutStream, a `DotNet String` into Text
    // and `var Text` and a Text or Code into it, while a MemoryStream into Text
    // or Integer, a `DotNet XmlNode` into Boolean, Guid or Date, or a Text into
    // either is AL0133). So a DotNet value is proven apart, both ways, only
    // from the types no .NET type converts with: an AL object (a MemoryStream
    // into a Record, Codeunit or Interface is AL0133) and AL's own wrapper
    // types (a `DotNet XmlNode` into XmlNode, `var XmlNode`, XmlDocument,
    // JsonObject, HttpClient, `List of [Text]`, TextBuilder or RecordRef, and
    // an XmlNode, XmlElement, JsonObject or RecordRef into a `DotNet XmlNode`,
    // are AL0133). An enum and an array stay undecided. Base Application's
    // `DataCompression.SaveZipArchive(MemoryStream)` over `(OutStream)` /
    // `(var Codeunit "Temp Blob")` stayed ambiguous; its `XMLDOMMgt.FindNode(…)`
    // over `(DotNet XmlNode; …)` / `(XmlNode; …)` binds by the wrapper rule.
    const DOTNET_CONVERTIBLE: &[&str] = &[
        "text",
        "code",
        "label",
        "secrettext",
        "char",
        "byte",
        "integer",
        "biginteger",
        "decimal",
        "option",
        "duration",
        "boolean",
        "guid",
        "date",
        "time",
        "datetime",
        "instream",
        "outstream",
        "variant",
        "any",
    ];
    let is_dotnet = |t: &CanonicalArgType| matches!(t, CanonicalArgType::Base(b) if b == "dotnet");
    if is_dotnet(arg_canonical) != is_dotnet(&param.canonical) {
        let other = if is_dotnet(arg_canonical) {
            &param.canonical
        } else {
            arg_canonical
        };
        return match other {
            CanonicalArgType::Base(b) => !DOTNET_CONVERTIBLE.contains(&b.as_str()),
            CanonicalArgType::Object(id) => id.kind != ObjectKind::Enum,
            CanonicalArgType::Generic { .. } => true,
            CanonicalArgType::Array { .. } | CanonicalArgType::VariesByBuild => false,
        };
    }
    if arg_canonical != &param.canonical {
        // An array and a non-array never bind; two different arrays are not
        // proven apart (element conversions are not modelled).
        match (arg_canonical, &param.canonical) {
            (CanonicalArgType::Array { .. }, CanonicalArgType::Array { .. }) => return false,
            (CanonicalArgType::Array { .. }, _) | (_, CanonicalArgType::Array { .. }) => {
                return true;
            }
            _ => {}
        }
        return !matches!(
            (arg_canonical, &param.canonical),
            (CanonicalArgType::Base(a), CanonicalArgType::Base(b)) if same_soft_family(a, b)
        ) && !implicitly_converts(arg_canonical, &param.canonical);
    }
    // Canonical types match — still provably incompatible when `var` mode
    // requires exact length (or var-passability) and it doesn't hold (C5):
    // a `var Text[30]` argument LITERALLY cannot bind a `var Text[50]`
    // parameter, and a literal/call-result argument literally cannot bind
    // any `var` parameter.
    if param.by_ref {
        if !arg.var_passable {
            return true;
        }
        // Not for a DotNet type: every one canonicalizes to `dotnet`, and a
        // `var` DotNet parameter takes a derived class (Base Application's
        // `XMLDOMMgt.AddAttribute(DocumentElement, …)` passes a `DotNet
        // XmlElement` to `var XMLNode: DotNet XmlNode`), so two aliases are
        // not proven apart.
        if matches!(&param.canonical, CanonicalArgType::Base(b) if b != "dotnet")
            && arg.exact_text.as_deref() != Some(param.exact_text.as_str())
        {
            return true;
        }
    }
    false
}

/// Implicit conversions AL performs from `arg` to `param` outside the soft
/// families ([`same_soft_family`]): such a pair is never PROVEN incompatible.
///
/// Proven per pair by a single-overload call (S9.5c, alc 18.0.41.45789): a
/// convertible argument compiles (sometimes with warning AL0603, "implicit
/// conversion ... data loss"), an inconvertible one fails with AL0133. (A
/// `(Variant | T)` pair is NO evidence: `Variant` can outrank a lossy
/// conversion — `Decimal` binds `(Variant | Integer)`'s `Variant` overload yet
/// converts to `Integer`.)
/// - Numeric-like types convert into each other, every pair probed so far:
///   `Integer`, `Decimal`, `BigInteger`, `Duration`, `Char`, `Byte`, `Option`.
/// - An enum converts with `Integer`, `BigInteger` and `Option` both ways
///   (AL0603), but NOT into `Decimal` (AL0133).
/// - `Guid` converts with `Text` and `Code` both ways; `Label` into `Guid`.
/// - `Text`/`Code`/`Label` convert into `SecretText` (documented, MS Learn
///   methods-auto/secrettext; not alc-probed here). Listing a pair as
///   convertible can only leave a call undecided, never pick wrongly.
///
/// Proven NOT convertible (AL0133), so still incompatible: `Text`/`Code`/
/// `Boolean`/`Date`/`Time`/`InStream`/`Guid` into `Integer`; `Integer`/
/// `Decimal`/`Boolean`/`Date`/`Time`/`RecordId`/`Option`/enum into `Text`;
/// `Integer` into `Code` or `Guid`; `Text`/`Boolean`/enum into `Decimal`;
/// `Text`/`Code` into `Char` (a soft-family pair, never eliminated anyway);
/// `Date` and `DateTime` into each other, `Text` into either; `Text`/`Integer`
/// into `Boolean`; `Text` into `RecordId` or `InStream`; `Integer` into `Time`.
///
/// An unprobed pair inside these groups (`Byte` into an enum, …) is listed as
/// convertible: calling a pair convertible can only leave a call undecided,
/// never pick wrongly.
fn implicitly_converts(arg: &CanonicalArgType, param: &CanonicalArgType) -> bool {
    const NUMERIC_LIKE: &[&str] = &[
        "integer",
        "decimal",
        "biginteger",
        "duration",
        "char",
        "byte",
        "option",
    ];
    fn kind(t: &CanonicalArgType) -> Option<&str> {
        match t {
            CanonicalArgType::Base(b) => Some(b.as_str()),
            CanonicalArgType::Object(id) if id.kind == ObjectKind::Enum => Some("enum"),
            _ => None,
        }
    }
    let (Some(arg), Some(param)) = (kind(arg), kind(param)) else {
        return false;
    };
    let numeric = |t: &str| NUMERIC_LIKE.contains(&t);
    (numeric(arg) && numeric(param))
        || (arg == "enum" && numeric(param) && param != "decimal")
        || (numeric(arg) && param == "enum")
        || (arg == "guid" && matches!(param, "text" | "code"))
        || (matches!(arg, "text" | "code" | "label") && param == "guid")
        // A Text converts into SecretText (never the other way: MS Learn
        // methods-auto/secrettext): System Application's
        // `SignedXmlImpl.SetSigningKey(XmlString)` with a Text over `(SecretText)`
        // / `(Codeunit "Signature Key")` lost both candidates.
        || (matches!(arg, "text" | "code" | "label") && param == "secrettext")
}

/// Attempt the Task 2 fail-closed pick over a prevalidated, same-name/
/// same-arity, all-CONCRETE candidate set (every entry of `candidates` is
/// parallel — by index — to the caller's own candidate `RoutineNodeId` list).
///
/// Only positions where the candidates DIFFER decide; shared positions are
/// skipped (see the module doc), so an untyped argument matters only at a
/// differing position.
///
/// Returns `Some(index)` when (A) EXACTLY ONE non-`Variant` candidate exactly
/// matches `args` at every discriminating position, or else (B) every
/// candidate but one is PROVABLY INCOMPATIBLE with `args` — both compiler-
/// proven (S9.5c; see the rules in the body). Until S9.5c rule (A) also
/// required every other candidate to be proven incompatible, which left an
/// exact match ambiguous next to any convertible rival. `None` for every other
/// outcome (an untyped arg at a differing position, an `Any` param at a
/// discriminating position, a literal-forbidden-family candidate present, a
/// mix of `Variant` and other arguments, 0 or >1 exact matches with no sole
/// applicable candidate) — the caller's existing `AmbiguousOverload`
/// construction is UNCHANGED whenever this returns `None`.
// Tests only; a `cfg(test)` gate here would end the production text the
// harness's `resolve_object` allowlist scans.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn pick_candidate(
    args: &[ArgDispatchInfo],
    candidates: &[Vec<ParamDispatchInfo>],
) -> Option<usize> {
    pick_candidate_with(args, candidates, &|_, _| false)
}

/// ENG-674: whether the typed arguments prove that `candidate` cannot take the call (another
/// argument count, or a position provably incompatible). `false` when it may.
pub(crate) fn candidate_provably_cannot_take(
    args: &[ArgDispatchInfo],
    candidate: &[ParamDispatchInfo],
    is_a: IsA<'_>,
) -> bool {
    candidate.len() != args.len()
        || args
            .iter()
            .zip(candidate)
            .any(|(a, p)| position_provably_incompatible(a, p, is_a))
}

/// ENG-1187: the types of which alc 18.0.41 gives an exact pair to the own procedure, whatever the
/// platform's method takes, each asked beside every such method. Not on it: `Variant` and `Option`,
/// which go to the platform's, and what nobody asked.
const EXACT_TYPES: [&str; 17] = [
    "integer",
    "biginteger",
    "decimal",
    "boolean",
    "guid",
    "date",
    "time",
    "datetime",
    "duration",
    "char",
    "byte",
    "text",
    "code",
    "recordref",
    "recordid",
    "dateformula",
    "jsonobject",
];

/// ENG-1187: whether `arg` has exactly `param`'s type, one of [`EXACT_TYPES`], a record, codeunit,
/// enum, interface, `List` or `Dictionary`: no conversion, a `Text`'s or `Code`'s length included.
/// A value given to a `var` parameter isn't told apart: that doesn't compile (AL0130).
pub(crate) fn exactly_the_type(arg: &ArgDispatchInfo, param: &ParamDispatchInfo) -> bool {
    let listed = match &param.canonical {
        CanonicalArgType::Base(base) => EXACT_TYPES.contains(&base.as_str()),
        CanonicalArgType::Object(id) => matches!(
            id.kind,
            ObjectKind::Table | ObjectKind::Codeunit | ObjectKind::Enum | ObjectKind::Interface
        ),
        CanonicalArgType::Generic { base, .. } => matches!(base.as_str(), "list" | "dictionary"),
        CanonicalArgType::Array { .. } | CanonicalArgType::VariesByBuild => false,
    };
    listed
        && arg.canonical.as_ref() == Some(&param.canonical)
        // An object is itself however it is written (`Record 18`, `Record Customer`).
        && (matches!(param.canonical, CanonicalArgType::Object(_))
            || arg.exact_text.as_ref() == Some(&param.exact_text))
}

/// Whether an object of the first id (an interface or a codeunit) binds an
/// interface parameter of the second: the interface itself or one derived from
/// it, or a codeunit implementing one (ENG-142, [`interface_binds`]).
pub(crate) type IsA<'a> = &'a dyn Fn(&ObjectNodeId, &ObjectNodeId) -> bool;

/// ENG-142: whether a value of `arg` (an interface or a codeunit) binds an
/// interface parameter `param`, as alc 18.0.41 lets it: the same interface, an
/// interface derived from it, or a codeunit among its implementers
/// (`implementers_of`, which holds a derived interface's implementers too).
/// ENG-152: by identity; each base binds from its declaring interface's app.
pub(crate) fn interface_binds(
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
    arg: &ObjectNodeId,
    param: &ObjectNodeId,
) -> bool {
    if arg == param {
        return true;
    }
    match arg.kind {
        ObjectKind::Codeunit => index.implementers_of(param).contains(arg),
        ObjectKind::Interface => {
            let mut seen: Vec<ObjectNodeId> = vec![arg.clone()];
            let mut stack: Vec<&ObjectNode> = graph.object(arg).into_iter().collect();
            while let Some(o) = stack.pop() {
                for b in &o.interface_bases {
                    let binding = graph.bind_interface(o.id.app, b);
                    let Some(base) = binding.exact() else {
                        // A base that binds no single interface may be (or lead
                        // to) the parameter's interface (review, Fable): "may
                        // bind" leaves the call undecided, never a wrong pick.
                        return true;
                    };
                    if base == param {
                        return true;
                    }
                    if !seen.contains(base) {
                        seen.push(base.clone());
                        stack.extend(graph.object(base));
                    }
                }
            }
            false
        }
        _ => false,
    }
}

/// [`pick_candidate`] with the program's interface relation (`is_a`), so an
/// interface or codeunit argument binds an interface parameter exactly when
/// alc lets it.
pub(crate) fn pick_candidate_with(
    args: &[ArgDispatchInfo],
    candidates: &[Vec<ParamDispatchInfo>],
    is_a: IsA<'_>,
) -> Option<usize> {
    if args.is_empty() || candidates.len() < 2 {
        return None;
    }
    if candidates.iter().any(|c| c.len() != args.len()) {
        // Arity mismatch inside the candidate set — should not happen
        // (every candidate here was already arity-filtered by the caller),
        // but fail closed rather than index out of bounds.
        return None;
    }
    // Only DISCRIMINATING positions take part in the pick. A position where
    // every candidate declares the IDENTICAL parameter (canonical type, mode
    // and full type text) affects every candidate the same way, so its
    // argument can neither pick nor eliminate one: it is skipped, typed or
    // not. Judging it anyway made one untyped or inexactly-typed argument
    // there (an option value `Rec.Type::X`, an Option var into an Integer
    // param) block a pick the real discriminating position proves (b3 phase
    // A, Task 5a: CDO's `EMailLog.InitNewEntry`). The comparison is computed
    // from the FULL candidate set BEFORE any compatibility filtering (I9).
    let discriminating: Vec<usize> = (0..args.len())
        .filter(|&pos| candidates.windows(2).any(|w| w[0][pos] != w[1][pos]))
        .collect();
    // Call-level degradation: an exact match needs EVERY argument at a
    // discriminating position typed. An untyped one is never proven
    // incompatible, so rule (B) below still holds without it: when every
    // other candidate is proven unable at a TYPED position, that one binds.
    // Base Application's `XMLDOMMgt.FindNode(DotNetDoc.DocumentElement, Path,
    // XmlRootNode)` (an untyped DotNet member first) over `(DotNet XmlNode; …;
    // var DotNet XmlNode)` / `(XmlNode; …; var XmlNode)`: the third argument
    // rules out the second.
    let untyped = discriminating
        .iter()
        .any(|&p| args[p].sure_type().is_none());
    for &pos in &discriminating {
        // `Any` wildcard gate: no compiler-proven precedence for `Any`.
        // `Variant` is handled after this loop (S9.0e, proven below).
        let types_at_pos: Vec<&CanonicalArgType> =
            candidates.iter().map(|c| &c[pos].canonical).collect();
        if types_at_pos.iter().any(|t| t.is_any()) {
            return None;
        }
        // C6 literal-forbidden-family gate (module doc): a "contextually
        // usable but unproven" target family at this position degrades the
        // whole call while another candidate could still take the literal
        // there. When every other candidate is proven unable to (a text
        // literal against `Integer`), the gate has no choice to guard and rule
        // (B) decides: Continia DO's `EMailLog.InitNewEntry(…, '', …)` over
        // `TemplateLineNo: Integer` / `TemplateVariantValueCode: Code[20]`
        // binds the `Code[20]` overload. A candidate another position already
        // rules out is no choice either: System Application's
        // `AddBlobPutContentHeaders(…, BlobType::AppendBlob, 0, …)` over
        // `(…; var InStream; Enum; …)` / `(…; Text; Enum; …)` / `(…; Enum;
        // BigInteger; …)`, where the enum value rules out the first two, stayed
        // ambiguous on the `0`.
        if let Some(lk) = args[pos].literal_kind {
            let forbidden = literal_forbidden_families(lk);
            let viable: Vec<&CanonicalArgType> = candidates
                .iter()
                .filter(|c| {
                    !discriminating
                        .iter()
                        .any(|&p| position_provably_incompatible(&args[p], &c[p], is_a))
                })
                .map(|c| &c[pos].canonical)
                .collect();
            if !forbidden.is_empty()
                && viable.len() > 1
                && viable.iter().any(
                    |t| matches!(t, CanonicalArgType::Base(b) if forbidden.contains(&b.as_str())),
                )
            {
                return None;
            }
        }
    }
    if untyped {
        return pick_sole_applicable(args, candidates, &discriminating, is_a);
    }

    // `Variant` precedence (S9.0e), proven with alc 18.0.41.45789 on
    // `Foo(var R: RecordRef)`/`Foo(V: Variant)`, `Bar(Integer)`/`Bar(Variant)`
    // and `Qux(Text)`/`Qux(Variant)`, each control failing with AL0122:
    // - an argument that exactly matches a non-`Variant` overload binds it,
    //   never the `Variant` sibling (RecordRef, Integer and Text vars, Integer
    //   and Text literals);
    // - a `Variant` argument binds the `Variant` overload.
    // So a candidate with `Variant` at a discriminating position competes
    // for `Variant` arguments here, and otherwise only through rule (B) below.
    let has_variant =
        |c: &Vec<ParamDispatchInfo>| discriminating.iter().any(|&p| c[p].canonical.is_variant());
    if candidates.iter().any(&has_variant) {
        let variant_args = discriminating
            .iter()
            .filter(|&&p| args[p].canonical.as_ref().is_some_and(|t| t.is_variant()))
            .count();
        if variant_args == discriminating.len() {
            // Every discriminating argument is a Variant: the one candidate
            // that takes a Variant at every such position binds.
            let mut pool = (0..candidates.len()).filter(|&i| {
                discriminating
                    .iter()
                    .all(|&p| candidates[i][p].canonical.is_variant())
            });
            let picked = pool.next()?;
            return pool.next().is_none().then_some(picked);
        }
        // Some but not all: a `Variant` argument is never proven
        // incompatible, so only rule (B) can decide. System Application's
        // `WordTemplates.Merge(DataVariant, SplitDocuments, …)` (a Variant, a
        // Boolean) over `(Variant; Boolean; …)` / `(Dictionary …; Enum …; …)`
        // stayed ambiguous.
        if variant_args > 0 {
            return pick_sole_applicable(args, candidates, &discriminating, is_a);
        }
    }
    // (A) An exact match at every discriminating position wins, against any
    // candidate that needs a conversion somewhere (S9.5c, alc 18.0.41.45789 +
    // altool graph: `TC(Text|Code[20])` with a Text, `CL(Text|Code[50])` with a
    // Code[20], `EI(Enum|Integer)` with an enum, `I(Integer;Text|Integer;Code[20])`
    // with (Integer, Text), `G1(Text;Integer|Code[20];Decimal)` with
    // (Text[10], Integer) each bind the exact one). Exact includes the length
    // fit of a by-value Text/Code parameter ([`length_fits`]). A `Variant`
    // candidate never takes part: an exact non-`Variant` match beats it (S9.0e).
    let rest: Vec<usize> = (0..candidates.len())
        .filter(|&i| !has_variant(&candidates[i]))
        .collect();
    if let Some(picked) = pick_exact(args, candidates, &discriminating, &rest) {
        return Some(picked);
    }
    // (B) Otherwise, when every candidate but one is PROVEN unable to take the
    // arguments, that one binds — the compiler has nothing else to bind. With
    // a `Variant` parameter never incompatible, this is also the `Variant`
    // fallback (S9.5c: `VI(Variant|Integer)` with an InStream, Text or Date
    // argument, `VT(Variant|Text)` with an Integer or InStream one, bind the
    // `Variant` overload). No ranking among conversions is attempted: where the
    // compiler picks between two needed conversions (`Code[30]` into
    // `TC(Text|Code[20])` binds Text; `Integer` into `IB(Decimal|BigInteger)`
    // binds BigInteger) the call stays ambiguous here, never a guess — except
    // the one ranking rule (C) proves.
    pick_sole_applicable(args, candidates, &discriminating, is_a)
        .or_else(|| pick_over_secrettext(args, candidates, &discriminating, is_a))
}

/// Rule (C) of [`pick_candidate`]: a Text-family argument binds a by-value
/// unbounded `Text` parameter over a by-value `SecretText` one. Among the
/// candidates rule (B) leaves applicable, the one every other loses to binds,
/// where `x` loses to `y` when at every discriminating position they differ
/// `x` takes `SecretText` and `y` takes `Text`.
///
/// Proven with alc 18.0.43, the overloads returning different types and a
/// control assignment failing with AL0122: `F(Text)` / `F(SecretText)` binds
/// `F(Text)` for a Label (Locked or not), a `Code[20]`, a text literal and a
/// `Format(…)` result; `G(Text; Text)` / `G(Text; SecretText)` binds the first
/// for two Labels; `V(Text; SecretText)` / `V(SecretText; SecretText)` binds
/// the first for two Texts. Base Application's `HttpWebRequestMgt.AddHeader(
/// AcceptEncodingHeaderNameTxt, EncodingUtf8Txt)` and System Application's
/// `CryptographyManagementImpl.VerifyData(InputString, XmlString, …)` stayed
/// ambiguous.
fn pick_over_secrettext(
    args: &[ArgDispatchInfo],
    candidates: &[Vec<ParamDispatchInfo>],
    discriminating: &[usize],
    is_a: IsA<'_>,
) -> Option<usize> {
    let applicable: Vec<usize> = (0..candidates.len())
        .filter(|&i| {
            !discriminating
                .iter()
                .any(|&p| position_provably_incompatible(&args[p], &candidates[i][p], is_a))
        })
        .collect();
    let text_family = |a: &ArgDispatchInfo| {
        matches!(&a.canonical, Some(CanonicalArgType::Base(b))
            if matches!(b.as_str(), "text" | "code" | "label"))
    };
    let loses_to = |x: usize, y: usize| {
        let mut differs = false;
        for &p in discriminating {
            let (px, py) = (&candidates[x][p], &candidates[y][p]);
            if px == py {
                continue;
            }
            let secret = !px.by_ref && px.exact_text == "secrettext";
            let text = !py.by_ref && py.exact_text == "text";
            if !(secret && text && text_family(&args[p])) {
                return false;
            }
            differs = true;
        }
        differs
    };
    let mut winners = applicable
        .iter()
        .copied()
        .filter(|&y| applicable.iter().all(|&x| x == y || loses_to(x, y)));
    let picked = winners.next()?;
    winners.next().is_none().then_some(picked)
}

/// Rule (A) of [`pick_candidate`]: the one candidate in `pool` that exactly
/// matches at every discriminating position; `None` for zero or several.
fn pick_exact(
    args: &[ArgDispatchInfo],
    candidates: &[Vec<ParamDispatchInfo>],
    discriminating: &[usize],
    pool: &[usize],
) -> Option<usize> {
    let mut exact = pool.iter().copied().filter(|&i| {
        discriminating
            .iter()
            .all(|&p| position_exact_match(&args[p], &candidates[i][p]))
    });
    let picked = exact.next()?;
    exact.next().is_none().then_some(picked)
}

/// Rule (B) of [`pick_candidate`]: the one candidate not proven incompatible
/// at some discriminating position; `None` for zero or several.
fn pick_sole_applicable(
    args: &[ArgDispatchInfo],
    candidates: &[Vec<ParamDispatchInfo>],
    discriminating: &[usize],
    is_a: IsA<'_>,
) -> Option<usize> {
    let mut applicable = (0..candidates.len()).filter(|&i| {
        !discriminating
            .iter()
            .any(|&p| position_provably_incompatible(&args[p], &candidates[i][p], is_a))
    });
    let picked = applicable.next()?;
    applicable.next().is_none().then_some(picked)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::deps::symbol_reference::SubtypeTag;
    use crate::program::graph::ProgramGraph;
    use crate::program::node::{AppRef, ObjKey};
    use crate::program::resolve::decl_surface::DeclSurface;
    use crate::program::resolve::index::ResolveIndex;

    /// A minimal, arbitrary `ObjectNodeId` for tests that only need `from`'s
    /// identity as an opaque scope parameter (no object actually resolved
    /// against it — every test graph below is empty).
    fn test_object_id() -> ObjectNodeId {
        ObjectNodeId {
            app: AppRef(0),
            kind: al_syntax::ir::ObjectKind::Codeunit,
            key: ObjKey::Id(1),
        }
    }

    fn base_arg(kw: &str) -> ArgDispatchInfo {
        ArgDispatchInfo {
            canonical: Some(CanonicalArgType::Base(kw.to_string())),
            exact_text: Some(kw.to_string()),
            literal_kind: None,
            var_passable: true,
        }
    }

    fn base_param(kw: &str, by_ref: bool) -> ParamDispatchInfo {
        ParamDispatchInfo {
            canonical: CanonicalArgType::Base(kw.to_string()),
            exact_text: kw.to_string(),
            by_ref,
        }
    }

    // -- base_keyword -------------------------------------------------------

    #[test]
    fn base_keyword_strips_length_and_lowercases() {
        assert_eq!(base_keyword("Text[30]"), "text");
        assert_eq!(base_keyword("Code[20]"), "code");
        assert_eq!(base_keyword("Integer"), "integer");
        assert_eq!(base_keyword("  Decimal  "), "decimal");
    }

    // -- dispatch_canonical_type_text: generic types (T1.6, deep-review-
    // remediation plan — H-5) -------------------------------------------------

    /// Defect (1) from the refuter's finding, closed: `normalize_type_text`
    /// only collapses whitespace RUNS and never touches a comma, so
    /// `Dictionary of [Integer,Text]` and `Dictionary of [Integer, Text]`
    /// produced DIFFERENT normalized strings even though they are the SAME
    /// type. The structured parse must treat them identically.
    #[test]
    fn dispatch_canonical_type_text_generic_dictionary_normalizes_comma_whitespace() {
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let from = test_object_id();

        let a = dispatch_canonical_type_text("Dictionary of [Integer,Text]", &from, &graph, &index);
        let b =
            dispatch_canonical_type_text("Dictionary of [Integer, Text]", &from, &graph, &index);
        assert_eq!(
            a, b,
            "comma-adjacent whitespace variance must not change a Dictionary \
             generic's canonical identity"
        );
        assert_eq!(
            a,
            Some(CanonicalArgType::Generic {
                base: "dictionary".to_string(),
                args: vec![
                    GenericArgType::Scalar {
                        base: "integer".to_string(),
                        length: None
                    },
                    GenericArgType::Scalar {
                        base: "text".to_string(),
                        length: None
                    },
                ],
            })
        );
    }

    /// Defect (2) from the refuter's finding, closed: `base_keyword` erased
    /// EVERYTHING from the first whitespace onward, so two DIFFERENT
    /// Dictionary instantiations both canonicalized to the bare `"dictionary"`
    /// keyword and could exact-match each other. Must now differ.
    #[test]
    fn dispatch_canonical_type_text_generic_dictionary_distinguishes_type_args() {
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let from = test_object_id();

        let text_dict =
            dispatch_canonical_type_text("Dictionary of [Integer, Text]", &from, &graph, &index);
        let decimal_dict =
            dispatch_canonical_type_text("Dictionary of [Integer, Decimal]", &from, &graph, &index);
        assert_ne!(
            text_dict, decimal_dict,
            "Dictionary of [Integer,Text] and Dictionary of [Integer,Decimal] \
             are DIFFERENT instantiations — must never canonicalize identically"
        );
    }

    /// A malformed generic clause (unterminated bracket) must be UNDECIDED
    /// (`None`), never silently fall back to a bare base-keyword guess that
    /// would erase the unparseable identity.
    #[test]
    fn dispatch_canonical_type_text_generic_malformed_clause_is_undecided() {
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let from = test_object_id();

        assert_eq!(
            dispatch_canonical_type_text("Dictionary of [Integer, Text", &from, &graph, &index),
            None,
            "an unterminated generic clause must be UNDECIDED, not a guess"
        );
        assert_eq!(
            dispatch_canonical_type_text("Dictionary of", &from, &graph, &index),
            None,
            "an `of` keyword with no bracket clause at all must be UNDECIDED"
        );
        assert_eq!(
            dispatch_canonical_type_text("Dictionary of [Integer,]", &from, &graph, &index),
            None,
            "a trailing empty argument slot must be UNDECIDED, not silently dropped"
        );
    }

    /// CJK characters can have byte offsets that are not on char boundaries.
    /// The generic-clause probe must use `get(..2)` (fail-closed) rather than
    /// indexing `[..2]` (panic) when a CJK character lands at position 2,
    /// causing char-boundary validation to reject the slice.
    #[test]
    fn split_generic_clause_multibyte_char_boundary_is_fail_closed() {
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let from = test_object_id();

        // "Text 中文" has a multibyte CJK character (3 bytes), ensuring that
        // byte position 2 is not a char boundary. The function must NOT panic;
        // it must fail-closed to the non-generic interpretation.
        let result = dispatch_canonical_type_text("Text 中文", &from, &graph, &index);
        // The result should be a non-generic Base type (fail-closed), not a
        // panic.
        assert_eq!(
            result,
            Some(CanonicalArgType::Base("text".to_string())),
            "a type with CJK characters must not panic; it must fail-closed to the non-generic path"
        );
    }

    /// A NESTED generic argument (`List of [List of [Integer]]`) parses
    /// recursively — proving the parser is not a single-level special case.
    #[test]
    fn dispatch_canonical_type_text_generic_nested_list_parses_recursively() {
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let from = test_object_id();

        let a = dispatch_canonical_type_text("List of [List of [Integer]]", &from, &graph, &index);
        assert_eq!(
            a,
            Some(CanonicalArgType::Generic {
                base: "list".to_string(),
                args: vec![GenericArgType::Generic {
                    base: "list".to_string(),
                    args: vec![GenericArgType::Scalar {
                        base: "integer".to_string(),
                        length: None
                    }],
                }],
            })
        );
    }

    /// [`GenericArgType::Scalar`]'s length-PRESERVING rule: unlike a
    /// top-level [`CanonicalArgType::Base`], a generic argument's OWN length
    /// suffix is part of its identity — `List of [Code[10]]` and
    /// `List of [Code[20]]` are DIFFERENT canonical types (fail-closed: no
    /// compiler-verified basis exists for treating them as interchangeable).
    #[test]
    fn dispatch_canonical_type_text_generic_argument_length_is_discriminating() {
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let from = test_object_id();

        let code10 = dispatch_canonical_type_text("List of [Code[10]]", &from, &graph, &index);
        let code20 = dispatch_canonical_type_text("List of [Code[20]]", &from, &graph, &index);
        assert_ne!(
            code10, code20,
            "a generic argument's length suffix must be part of its identity"
        );
        assert_eq!(
            code10,
            Some(CanonicalArgType::Generic {
                base: "list".to_string(),
                args: vec![GenericArgType::Scalar {
                    base: "code".to_string(),
                    length: Some("10".to_string())
                }],
            })
        );
    }

    // -- pick_candidate: positive shapes -------------------------------------

    /// Two candidates, one discriminating position, arg matches candidate 1
    /// exactly — a clean pick.
    #[test]
    fn pick_candidate_selects_the_sole_exact_match() {
        let args = vec![base_arg("instream")];
        let candidates = vec![
            vec![base_param("text", false)],
            vec![base_param("instream", false)],
        ];
        assert_eq!(pick_candidate(&args, &candidates), Some(1));
    }

    /// A non-discriminating position (both candidates share it) must not
    /// block a pick driven by a genuinely discriminating position.
    #[test]
    fn pick_candidate_ignores_non_discriminating_position() {
        let args = vec![base_arg("instream"), base_arg("integer")];
        let candidates = vec![
            vec![base_param("text", false), base_param("integer", false)],
            vec![base_param("instream", false), base_param("integer", false)],
        ];
        assert_eq!(pick_candidate(&args, &candidates), Some(1));
    }

    // -- pick_candidate: negative shapes (mandatory per plan addenda) -------

    /// Same-family scalars that BOTH exactly equal neither... here both
    /// candidates are canonically IDENTICAL post length-stripping
    /// (`Text[30]` and `Text[50]` -> `"text"`) — "can never be picked
    /// between" (Round-1 addendum (a)): any arg compatible with one is
    /// compatible with both, so >1 survive.
    #[test]
    fn pick_candidate_degrades_when_length_stripping_collapses_candidates_to_identical() {
        let args = vec![base_arg("text")];
        let candidates = vec![
            vec![ParamDispatchInfo {
                canonical: CanonicalArgType::Base("text".into()),
                exact_text: "text[30]".into(),
                by_ref: false,
            }],
            vec![ParamDispatchInfo {
                canonical: CanonicalArgType::Base("text".into()),
                exact_text: "text[50]".into(),
                by_ref: false,
            }],
        ];
        assert_eq!(pick_candidate(&args, &candidates), None);
    }

    /// `Code[20]` vs `Code[30]` — same shape as the Text case above, the
    /// Code-family sibling.
    #[test]
    fn pick_candidate_degrades_for_code_length_collapse() {
        let args = vec![base_arg("code")];
        let candidates = vec![
            vec![ParamDispatchInfo {
                canonical: CanonicalArgType::Base("code".into()),
                exact_text: "code[20]".into(),
                by_ref: false,
            }],
            vec![ParamDispatchInfo {
                canonical: CanonicalArgType::Base("code".into()),
                exact_text: "code[30]".into(),
                by_ref: false,
            }],
        ];
        assert_eq!(pick_candidate(&args, &candidates), None);
    }

    /// `var Text[30]` arg vs `var Text[50]` param at a DISCRIMINATING
    /// position (a sibling candidate has a different, non-var param there) —
    /// Round-2 closer C5: length is INCLUDED for `var` exact identity, so
    /// the length-mismatched candidate is eliminated (not degraded) while
    /// the other survives alone.
    #[test]
    fn pick_candidate_var_param_requires_exact_length() {
        let arg = ArgDispatchInfo {
            canonical: Some(CanonicalArgType::Base("text".into())),
            exact_text: Some("text[30]".into()),
            literal_kind: None,
            var_passable: true,
        };
        let candidates = vec![
            // by_ref length-mismatched sibling — eliminated by the ByRef-
            // EXACT check.
            vec![ParamDispatchInfo {
                canonical: CanonicalArgType::Base("text".into()),
                exact_text: "text[50]".into(),
                by_ref: true,
            }],
            // by-value candidate: length is NOT discriminating for by-value,
            // canonical "text" == "text" -> compatible.
            vec![ParamDispatchInfo {
                canonical: CanonicalArgType::Base("text".into()),
                exact_text: "text[99]".into(),
                by_ref: false,
            }],
        ];
        assert_eq!(pick_candidate(&[arg], &candidates), Some(1));
    }

    /// A literal argument is never var-passable — a `var` parameter is
    /// UNCONDITIONALLY incompatible with it, regardless of type match
    /// (mandatory negative: "var-param-with-literal").
    #[test]
    fn pick_candidate_var_param_rejects_literal_argument() {
        let args = vec![ArgDispatchInfo {
            canonical: Some(CanonicalArgType::Base("integer".into())),
            exact_text: Some("integer".into()),
            literal_kind: Some(LiteralKind::Integer),
            var_passable: false,
        }];
        let candidates = vec![
            vec![base_param("integer", true)],
            vec![base_param("text", false)],
        ];
        assert_eq!(pick_candidate(&args, &candidates), None);
    }

    /// The implicit-conversion relation, pair by pair as the compiler proved
    /// it (S9.5c, single-overload calls with alc 18.0.41.45789: a convertible
    /// argument compiles, an inconvertible one is AL0133).
    #[test]
    fn implicit_conversions_follow_the_compiler() {
        let enum_ty = CanonicalArgType::Object(ObjectNodeId {
            app: AppRef(0),
            kind: ObjectKind::Enum,
            key: ObjKey::Id(50951),
        });
        let b = |s: &str| CanonicalArgType::Base(s.to_string());
        let converts = [
            (b("decimal"), b("integer")),
            (b("biginteger"), b("integer")),
            (b("duration"), b("integer")),
            (b("option"), b("integer")),
            (b("char"), b("biginteger")),
            (b("byte"), b("decimal")),
            (b("integer"), b("char")),
            (b("integer"), b("option")),
            (enum_ty.clone(), b("integer")),
            (enum_ty.clone(), b("option")),
            (b("integer"), enum_ty.clone()),
            (b("guid"), b("text")),
            (b("guid"), b("code")),
            (b("code"), b("guid")),
            (b("label"), b("guid")),
        ];
        for (a, p) in &converts {
            assert!(implicitly_converts(a, p), "{a:?} -> {p:?} converts");
        }
        let inconvertible = [
            (b("text"), b("integer")),
            (b("boolean"), b("integer")),
            (b("instream"), b("integer")),
            (b("guid"), b("integer")),
            (b("integer"), b("text")),
            (b("option"), b("text")),
            (enum_ty.clone(), b("text")),
            (enum_ty.clone(), b("decimal")),
            (b("decimal"), b("code")),
            (b("integer"), b("guid")),
            (b("date"), b("datetime")),
            (b("text"), b("date")),
        ];
        for (a, p) in &inconvertible {
            assert!(
                !implicitly_converts(a, p),
                "{a:?} -> {p:?} does not convert"
            );
        }
    }

    /// Renamed from `..._degrades_on_variant_at_discriminating_position`
    /// (S9.5c; it pinned Round-1 addendum I5, "never pick the Variant
    /// survivor"): when every other candidate is proven unable to take the
    /// argument, the `Variant` one binds, as the compiler does (an InStream
    /// cannot become an Integer, AL0133; altool graph binds `V(Variant)`). An
    /// argument that CONVERTS into the other candidate (an Option into
    /// Integer) leaves two applicable candidates: no pick.
    #[test]
    fn pick_candidate_variant_binds_when_every_other_is_inconvertible() {
        let candidates = vec![
            vec![base_param("variant", false)],
            vec![base_param("integer", false)],
        ];
        assert_eq!(
            pick_candidate(&[base_arg("instream")], &candidates),
            Some(0)
        );
        assert_eq!(pick_candidate(&[base_arg("option")], &candidates), None);
    }

    /// S9.0e, alc-proven: an argument that exactly matches a non-Variant
    /// overload binds it over the Variant sibling (CDO's
    /// `DataArchiveProvider.SaveRecord(RecordRef)`), for a var and a literal.
    #[test]
    fn pick_candidate_exact_non_variant_beats_variant() {
        let candidates = vec![
            vec![base_param("variant", false)],
            vec![base_param("recordref", true)],
        ];
        assert_eq!(
            pick_candidate(&[base_arg("recordref")], &candidates),
            Some(1)
        );
        let candidates = vec![
            vec![base_param("integer", false)],
            vec![base_param("variant", false)],
        ];
        let literal = ArgDispatchInfo {
            canonical: Some(CanonicalArgType::Base("integer".into())),
            exact_text: Some("integer".into()),
            literal_kind: Some(LiteralKind::Integer),
            var_passable: false,
        };
        assert_eq!(pick_candidate(&[literal], &candidates), Some(0));
    }

    /// S9.0e, alc-proven: a Variant argument binds the Variant overload
    /// (CDO's `DataArchiveProvider.SaveRecord(RecordVariant)`).
    #[test]
    fn pick_candidate_variant_argument_binds_variant_overload() {
        let candidates = vec![
            vec![base_param("recordref", true)],
            vec![base_param("variant", false)],
        ];
        assert_eq!(pick_candidate(&[base_arg("variant")], &candidates), Some(1));
    }

    /// An untyped argument position degrades the whole call, never merely
    /// "skips" that position.
    #[test]
    fn pick_candidate_degrades_on_untyped_argument() {
        let args = vec![ArgDispatchInfo::untyped()];
        let candidates = vec![
            vec![base_param("text", false)],
            vec![base_param("instream", false)],
        ];
        assert_eq!(pick_candidate(&args, &candidates), None);
    }

    /// An untyped argument at a NON-discriminating position (every candidate
    /// declares the identical parameter there) does not block the pick the
    /// discriminating position makes — the CDO `InitNewEntry` shape.
    #[test]
    fn pick_candidate_skips_untyped_argument_at_non_discriminating_position() {
        let args = vec![ArgDispatchInfo::untyped(), base_arg("integer")];
        let candidates = vec![
            vec![base_param("integer", false), base_param("integer", false)],
            vec![base_param("integer", false), base_param("code", false)],
        ];
        assert_eq!(pick_candidate(&args, &candidates), Some(0));
    }

    /// Zero compatible candidates (arg canonically matches neither) is a
    /// stay-ambiguous outcome, never an error.
    #[test]
    fn pick_candidate_none_compatible_stays_ambiguous() {
        let args = vec![base_arg("variant")];
        let candidates = vec![
            vec![base_param("text", false)],
            vec![base_param("integer", false)],
        ];
        assert_eq!(pick_candidate(&args, &candidates), None);
    }

    /// Renamed from `..._text_vs_code_stays_undecided` (S9.5c): a declared-var
    /// `Text` argument exactly matches `(Integer, Text)`, and the `(Integer,
    /// Code[20])` sibling, which needs a conversion, no longer blocks it — the
    /// compiler binds the exact overload (`ws-overload-negatives`'
    /// `CallIndistinct`, altool graph; probe `TC(Text|Code[20])`).
    #[test]
    fn pick_candidate_exact_text_beats_a_code_conversion() {
        let args = vec![base_arg("integer"), base_arg("text")];
        let candidates = vec![
            vec![base_param("integer", false), base_param("text", false)],
            vec![base_param("integer", false), base_param("code", false)],
        ];
        assert_eq!(pick_candidate(&args, &candidates), Some(0));
    }

    /// S9.5c: a Text/Code match is exact only when the length fits. An
    /// unbounded `Text` (or a `Text[60]`) into `TL(Text[50] | Code[20])` is
    /// ambiguous in the compiler (AL0196), a `Text[30]` binds `Text[50]`.
    #[test]
    fn pick_candidate_text_exactness_needs_the_length_to_fit() {
        let arg = |t: &str| ArgDispatchInfo {
            exact_text: Some(t.to_string()),
            ..base_arg("text")
        };
        let candidates = vec![
            vec![ParamDispatchInfo {
                exact_text: "text[50]".into(),
                ..base_param("text", false)
            }],
            vec![ParamDispatchInfo {
                exact_text: "code[20]".into(),
                ..base_param("code", false)
            }],
        ];
        assert_eq!(pick_candidate(&[arg("text")], &candidates), None);
        assert_eq!(pick_candidate(&[arg("text[60]")], &candidates), None);
        assert_eq!(pick_candidate(&[arg("text[30]")], &candidates), Some(0));
    }

    /// C6, stated verbatim: a STRING literal degrades the call whenever the
    /// candidate set contains a Code/Char candidate at that position — even
    /// though the OTHER candidate (Text) would otherwise be a clean sole
    /// exact match.
    #[test]
    fn pick_candidate_text_literal_degrades_on_code_candidate_present() {
        let args = vec![ArgDispatchInfo {
            canonical: Some(CanonicalArgType::Base("text".into())),
            exact_text: Some("text".into()),
            literal_kind: Some(LiteralKind::Text),
            var_passable: false,
        }];
        let candidates = vec![
            vec![base_param("text", false)],
            vec![base_param("code", false)],
        ];
        assert_eq!(pick_candidate(&args, &candidates), None);
    }

    /// C6's compiler-proven exemplar: an INTEGER literal is NOT in the
    /// literal-forbidden-family list for `Code` (only Decimal/BigInteger
    /// are), so ordinary exact-canonical-mismatch elimination applies — the
    /// `ws-overload-collision` flip's underlying mechanism, pinned directly
    /// here at the unit level.
    #[test]
    fn pick_candidate_integer_literal_eliminates_code_candidate() {
        let args = vec![ArgDispatchInfo {
            canonical: Some(CanonicalArgType::Base("integer".into())),
            exact_text: Some("integer".into()),
            literal_kind: Some(LiteralKind::Integer),
            var_passable: false,
        }];
        let candidates = vec![
            vec![base_param("integer", false)],
            vec![base_param("code", false)],
        ];
        assert_eq!(pick_candidate(&args, &candidates), Some(0));
    }

    /// C6's OTHER named pair: an INTEGER literal degrades when a Decimal/
    /// BigInteger candidate is present.
    #[test]
    fn pick_candidate_integer_literal_degrades_on_decimal_candidate_present() {
        let args = vec![ArgDispatchInfo {
            canonical: Some(CanonicalArgType::Base("integer".into())),
            exact_text: Some("integer".into()),
            literal_kind: Some(LiteralKind::Integer),
            var_passable: false,
        }];
        let candidates = vec![
            vec![base_param("integer", false)],
            vec![base_param("decimal", false)],
        ];
        assert_eq!(pick_candidate(&args, &candidates), None);
    }

    // -- pick_candidate: generic types (T1.6, deep-review-remediation plan —
    // H-5, the refuter's wrong-pick reproduction) ------------------------------

    /// THE HEADLINE TEST — the refuter's end-to-end wrong-pick case,
    /// reproduced then fixed. Two overloads: `P(var d: Dictionary of
    /// [Integer, Text])` and `P(d: Dictionary of [Integer, Decimal])`; the
    /// call site's declared-var argument is `Dictionary of [Integer,Text]`
    /// (spacing differs from the var-param's OWN declaration text — no space
    /// after the comma). OLD code: the raw-text ByRef-EXACT check
    /// (`normalize_type_text` never touches commas) treated the CORRECT var
    /// candidate as "provably incompatible" on that spacing difference alone,
    /// while `base_keyword`'s length-suffix-only stripping erased the ENTIRE
    /// generic-argument clause, exact-matching the WRONG by-value Decimal
    /// candidate — a confident wrong pick on compiling AL (the module doc's
    /// cardinal sin). NEW: both the arg's and the var param's type text
    /// resolve through the SAME structured, whitespace-insensitive parse
    /// ([`dispatch_canonical_type_text`]), so they canonicalize IDENTICALLY
    /// despite the raw-text difference, and the by-value Decimal candidate's
    /// canonical type is now genuinely DIFFERENT (not erased) — the pick
    /// resolves to the CORRECT var overload, never the wrong one.
    #[test]
    fn pick_candidate_dictionary_generic_spacing_variance_resolves_var_overload_never_wrong_pick() {
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let from = test_object_id();

        // The call-site argument's declared var type (no space after comma —
        // deliberately spelled DIFFERENTLY from the var param's declaration
        // below, per the refuter's exact repro).
        let arg_canonical =
            dispatch_canonical_type_text("Dictionary of [Integer,Text]", &from, &graph, &index)
                .expect("a well-formed Dictionary generic must parse");
        let arg = ArgDispatchInfo {
            canonical: Some(arg_canonical.clone()),
            exact_text: Some(normalize_type_text("Dictionary of [Integer,Text]")),
            literal_kind: None,
            var_passable: true,
        };

        // The var param's OWN declaration text (WITH a space after the
        // comma) — same type, different raw spelling.
        let var_param_canonical =
            dispatch_canonical_type_text("Dictionary of [Integer, Text]", &from, &graph, &index)
                .expect("a well-formed Dictionary generic must parse");
        assert_eq!(
            arg_canonical, var_param_canonical,
            "differently-spaced but semantically identical Dictionary \
             generics must canonicalize IDENTICALLY"
        );

        let by_value_wrong_canonical =
            dispatch_canonical_type_text("Dictionary of [Integer, Decimal]", &from, &graph, &index)
                .expect("a well-formed Dictionary generic must parse");
        assert_ne!(
            var_param_canonical, by_value_wrong_canonical,
            "a DIFFERENT generic instantiation must NEVER canonicalize \
             identically to the correct one"
        );

        let candidates = vec![
            // [0] by-value Dictionary<Integer, Decimal> — the WRONG overload
            // the old text-erasure bug picked.
            vec![ParamDispatchInfo {
                canonical: by_value_wrong_canonical,
                exact_text: normalize_type_text("Dictionary of [Integer, Decimal]"),
                by_ref: false,
            }],
            // [1] var Dictionary<Integer, Text> — the CORRECT overload.
            vec![ParamDispatchInfo {
                canonical: var_param_canonical,
                exact_text: normalize_type_text("Dictionary of [Integer, Text]"),
                by_ref: true,
            }],
        ];

        assert_eq!(
            pick_candidate(&[arg], &candidates),
            Some(1),
            "must resolve to the var Dictionary<Integer,Text> overload — \
             NEVER the wrong by-value Decimal overload (the cardinal sin)"
        );
    }

    /// Companion to the headline test: when the argument is NOT var-passable
    /// (a literal/call-result), the var candidate is correctly eliminated
    /// (ByRef needs a variable) AND the by-value Decimal candidate is
    /// correctly eliminated too (genuinely different generic instantiation)
    /// — zero exact matches, a clean fail-closed "no pick", never a wrong
    /// one.
    #[test]
    fn pick_candidate_dictionary_generic_non_var_passable_arg_never_wrong_pick() {
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let from = test_object_id();

        let arg_canonical =
            dispatch_canonical_type_text("Dictionary of [Integer, Text]", &from, &graph, &index)
                .unwrap();
        let arg = ArgDispatchInfo {
            canonical: Some(arg_canonical),
            exact_text: Some(normalize_type_text("Dictionary of [Integer, Text]")),
            literal_kind: None,
            var_passable: false, // e.g. a call-result, never itself a variable
        };
        let candidates = vec![
            vec![ParamDispatchInfo {
                canonical: dispatch_canonical_type_text(
                    "Dictionary of [Integer, Decimal]",
                    &from,
                    &graph,
                    &index,
                )
                .unwrap(),
                exact_text: normalize_type_text("Dictionary of [Integer, Decimal]"),
                by_ref: false,
            }],
            vec![ParamDispatchInfo {
                canonical: dispatch_canonical_type_text(
                    "Dictionary of [Integer, Text]",
                    &from,
                    &graph,
                    &index,
                )
                .unwrap(),
                exact_text: normalize_type_text("Dictionary of [Integer, Text]"),
                by_ref: true,
            }],
        ];
        assert_eq!(
            pick_candidate(&[arg], &candidates),
            None,
            "a non-var-passable arg against a var-only-compatible Dictionary \
             overload must never produce a pick"
        );
    }

    /// Item (2)'s stated consequence, verified directly at `pick_candidate`:
    /// an argument whose generic instantiation matches NEITHER candidate
    /// must land in a clean no-pick — never an arbitrary guess between two
    /// candidates the OLD erasure logic would have both called "exact".
    #[test]
    fn pick_candidate_dictionary_generic_mismatch_never_arbitrarily_picks() {
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let from = test_object_id();

        let arg_canonical =
            dispatch_canonical_type_text("Dictionary of [Integer, Boolean]", &from, &graph, &index)
                .unwrap();
        let arg = ArgDispatchInfo {
            canonical: Some(arg_canonical),
            exact_text: Some(normalize_type_text("Dictionary of [Integer, Boolean]")),
            literal_kind: None,
            var_passable: false,
        };
        let candidates = vec![
            vec![ParamDispatchInfo {
                canonical: dispatch_canonical_type_text(
                    "Dictionary of [Integer, Text]",
                    &from,
                    &graph,
                    &index,
                )
                .unwrap(),
                exact_text: normalize_type_text("Dictionary of [Integer, Text]"),
                by_ref: false,
            }],
            vec![ParamDispatchInfo {
                canonical: dispatch_canonical_type_text(
                    "Dictionary of [Integer, Decimal]",
                    &from,
                    &graph,
                    &index,
                )
                .unwrap(),
                exact_text: normalize_type_text("Dictionary of [Integer, Decimal]"),
                by_ref: false,
            }],
        ];
        assert_eq!(
            pick_candidate(&[arg], &candidates),
            None,
            "an arg matching NEITHER generic instantiation must never \
             produce an arbitrary pick"
        );
    }

    // -- type_one_arg: caller-scope-EXACT shadowing --------------------------

    fn test_origin() -> al_syntax::ir::Origin {
        al_syntax::ir::Origin::new(
            "identifier",
            0..0,
            al_syntax::ir::Point { row: 0, column: 0 },
            al_syntax::ir::Point { row: 0, column: 0 },
        )
    }

    fn param(name: &str, ty: &str) -> al_syntax::ir::Param {
        al_syntax::ir::Param {
            name: name.to_string(),
            by_ref: false,
            temporary: false,
            ty: Some(ty.into()),
            origin: test_origin(),
        }
    }

    fn var(name: &str, ty: &str) -> VarDecl {
        VarDecl {
            name: name.to_string(),
            ty: Some(ty.into()),
            temporary: false,
            origin: test_origin(),
            label: None,
        }
    }

    fn empty_routine() -> RoutineDecl {
        RoutineDecl {
            kind: al_syntax::ir::RoutineKind::Procedure,
            name: "Test".to_string(),
            name_origin: test_origin(),
            params: vec![],
            return_type: None,
            locals: vec![],
            attributes: vec![],
            attributes_parsed: vec![],
            access_modifier: None,
            parse_incomplete: false,
            enclosing_member: None,
            in_dataset_modify_context: false,
            rare: None,
            body: None,
            origin: test_origin(),
        }
    }

    fn ident_expr(name: &str) -> Expr {
        Expr {
            kind: ExprKind::Identifier(name.to_string()),
            origin: test_origin(),
        }
    }

    /// A minimal empty `AlFile` for `type_one_arg` tests that don't exercise
    /// the Member arm (Task 4 — `type_one_arg` now takes `file: &AlFile` so
    /// that arm can dereference the base `ExprId`; every OTHER arm never
    /// touches `file` at all, so an empty one is behavior-neutral here).
    fn empty_file() -> AlFile {
        AlFile {
            objects: vec![],
            ir: al_syntax::ir::Ir::new(),
            issues: vec![],
            parse_status: al_syntax::ir::ParseStatus::Clean,
            recovery: None,
            comments: vec![],
        }
    }

    /// A local var of the same name shadows a same-named global — the
    /// caller-scope lookup must resolve to the LOCAL's declared type, never
    /// fall through to the global.
    #[test]
    fn type_one_arg_local_shadows_global() {
        let mut routine = empty_routine();
        routine.locals.push(var("X", "Integer"));
        let globals = vec![var("X", "Text")];
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let surface = DeclSurface::build(&graph, &[]);
        let from = test_object_id();

        let e = ident_expr("X");
        let info = type_one_arg(
            &empty_file(),
            &e,
            &routine,
            &globals,
            &from,
            &graph,
            &index,
            &surface,
            WithState::NoWithProven,
        );
        assert_eq!(
            info.canonical,
            Some(CanonicalArgType::Base("integer".into())),
            "a local must shadow a same-named global"
        );
        assert!(info.var_passable);
    }

    /// A param of the same name shadows both a local and a global.
    #[test]
    fn type_one_arg_param_shadows_local_and_global() {
        let mut routine = empty_routine();
        routine.params.push(param("X", "Boolean"));
        routine.locals.push(var("X", "Integer"));
        let globals = vec![var("X", "Text")];
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let surface = DeclSurface::build(&graph, &[]);
        let from = test_object_id();

        let e = ident_expr("X");
        let info = type_one_arg(
            &empty_file(),
            &e,
            &routine,
            &globals,
            &from,
            &graph,
            &index,
            &surface,
            WithState::NoWithProven,
        );
        assert_eq!(
            info.canonical,
            Some(CanonicalArgType::Base("boolean".into())),
            "a param must shadow both a same-named local and a same-named global"
        );
    }

    /// A literal is never var-passable.
    #[test]
    fn type_one_arg_literal_is_not_var_passable() {
        let routine = empty_routine();
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let surface = DeclSurface::build(&graph, &[]);
        let from = test_object_id();

        let e = Expr {
            kind: ExprKind::Literal(Literal::Int("5".to_string())),
            origin: test_origin(),
        };
        let info = type_one_arg(
            &empty_file(),
            &e,
            &routine,
            &[],
            &from,
            &graph,
            &index,
            &surface,
            WithState::NoWithProven,
        );
        assert_eq!(
            info.canonical,
            Some(CanonicalArgType::Base("integer".into()))
        );
        assert_eq!(info.literal_kind, Some(LiteralKind::Integer));
        assert!(!info.var_passable);
    }

    // -- type_one_arg: `with`-scope gate (Task 2 review fix, Finding 1) -----

    /// The dormant wrong-pick vector, directly at the `type_one_arg` unit
    /// level: a bare identifier that resolves cleanly in caller scope
    /// (`WithState::NoWithProven`) must degrade to UNTYPED the moment the
    /// call site is known to sit inside a `with` block — the caller-scope
    /// lookup cannot see the with-receiver's own rebinding, so trusting the
    /// caller-scope type here would risk typing the arg against the WRONG
    /// declaration.
    #[test]
    fn type_one_arg_bare_identifier_degrades_inside_with() {
        let mut routine = empty_routine();
        routine.locals.push(var("SomeField", "Integer"));
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let surface = DeclSurface::build(&graph, &[]);
        let from = test_object_id();

        let e = ident_expr("SomeField");
        let info = type_one_arg(
            &empty_file(),
            &e,
            &routine,
            &[],
            &from,
            &graph,
            &index,
            &surface,
            WithState::InsideWith,
        );
        assert_eq!(
            info.canonical, None,
            "a bare identifier inside a proven `with` must degrade to \
             untyped, even though caller scope resolves it cleanly; got {info:?}",
        );
        assert!(!info.var_passable);
    }

    /// The disagreeing-signals `WithState::Unknown` case must ALSO degrade
    /// (fail closed) — not just the proven `InsideWith` case.
    #[test]
    fn type_one_arg_bare_identifier_degrades_on_with_signal_disagreement() {
        let mut routine = empty_routine();
        routine.locals.push(var("SomeField", "Integer"));
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let surface = DeclSurface::build(&graph, &[]);
        let from = test_object_id();

        let e = ident_expr("SomeField");
        let info = type_one_arg(
            &empty_file(),
            &e,
            &routine,
            &[],
            &from,
            &graph,
            &index,
            &surface,
            WithState::Unknown,
        );
        assert_eq!(
            info.canonical, None,
            "the with-detection-signal-disagreement case must also fail \
             closed to untyped; got {info:?}",
        );
    }

    /// Control: a LITERAL argument is unaffected by `with_state` — a literal
    /// cannot be rebound by a `with` block, so it stays typed even
    /// `InsideWith`.
    #[test]
    fn type_one_arg_literal_typed_regardless_of_with_state() {
        let routine = empty_routine();
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let surface = DeclSurface::build(&graph, &[]);
        let from = test_object_id();

        let e = Expr {
            kind: ExprKind::Literal(Literal::Int("5".to_string())),
            origin: test_origin(),
        };
        let info = type_one_arg(
            &empty_file(),
            &e,
            &routine,
            &[],
            &from,
            &graph,
            &index,
            &surface,
            WithState::InsideWith,
        );
        assert_eq!(
            info.canonical,
            Some(CanonicalArgType::Base("integer".into())),
            "a literal must type regardless of with_state; got {info:?}",
        );
    }

    // -- candidate_param_infos: `parse_incomplete` gate (Finding 3) ---------

    /// A `parse_incomplete` candidate declaration must degrade to `None`
    /// (missing candidate metadata) even when every param otherwise carries
    /// a syntactically well-formed declared type — the recovered shape is
    /// never trusted as pick-adjudicating evidence.
    #[test]
    fn candidate_param_infos_degrades_on_parse_incomplete() {
        let mut decl = empty_routine();
        decl.params.push(param("X", "Integer"));
        decl.parse_incomplete = true;
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let from = test_object_id();

        assert!(
            candidate_param_infos(
                &crate::program::resolve::decl_surface::RoutineMeta::from_decl(&decl, "test.al"),
                &from,
                &graph,
                &index
            )
            .is_none(),
            "a parse_incomplete candidate must yield no param metadata at all"
        );
    }

    /// Control: the same declaration with `parse_incomplete = false` yields
    /// full metadata — proves the gate is specific to the flag, not a
    /// blanket regression.
    #[test]
    fn candidate_param_infos_populates_when_parse_complete() {
        let mut decl = empty_routine();
        decl.params.push(param("X", "Integer"));
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let from = test_object_id();

        let infos = candidate_param_infos(
            &crate::program::resolve::decl_surface::RoutineMeta::from_decl(&decl, "test.al"),
            &from,
            &graph,
            &index,
        )
        .expect("a parse-complete candidate must yield param metadata");
        assert_eq!(infos.len(), 1);
        assert_eq!(infos[0].canonical, CanonicalArgType::Base("integer".into()));
    }

    // -- type_one_arg: named-return-value binding (T3) -----------------------

    /// The routine's own named-return binding types a bare-identifier ARG
    /// exactly like a local — this is the mechanism behind the #9/#10
    /// ambiguous-flip fixture below: BEFORE this task, `ReturnValue` had no
    /// way to be found in caller scope at all (no `return_name` field
    /// existed), so this position was always untyped.
    #[test]
    fn type_one_arg_named_return_binding_types_like_a_local() {
        let mut routine = empty_routine();
        routine.rare.get_or_insert_with(Box::default).return_name = Some("ReturnValue".to_string());
        routine.return_type = Some("JsonValue".into());
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let surface = DeclSurface::build(&graph, &[]);
        let from = test_object_id();

        let e = ident_expr("ReturnValue");
        let info = type_one_arg(
            &empty_file(),
            &e,
            &routine,
            &[],
            &from,
            &graph,
            &index,
            &surface,
            WithState::NoWithProven,
        );
        assert_eq!(
            info.canonical,
            Some(CanonicalArgType::Base("jsonvalue".into())),
            "the named-return binding must type the arg exactly like a local"
        );
        assert!(
            info.var_passable,
            "the binding behaves like an ordinary local — var-passable"
        );
    }

    /// A QUOTED binding name types an arg referenced via `QuotedIdentifier`
    /// identically to the unquoted form (both already store the UNQUOTED
    /// name at the IR level).
    #[test]
    fn type_one_arg_quoted_named_return_binding_types_like_a_local() {
        let mut routine = empty_routine();
        routine.rare.get_or_insert_with(Box::default).return_name = Some("My Result".to_string());
        routine.return_type = Some("Text".into());
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let surface = DeclSurface::build(&graph, &[]);
        let from = test_object_id();

        let e = Expr {
            kind: ExprKind::QuotedIdentifier("My Result".to_string()),
            origin: test_origin(),
        };
        let info = type_one_arg(
            &empty_file(),
            &e,
            &routine,
            &[],
            &from,
            &graph,
            &index,
            &surface,
            WithState::NoWithProven,
        );
        assert_eq!(
            info.canonical,
            Some(CanonicalArgType::Base("text".into())),
            "a quoted reference to the binding must still type via caller_scope_symbol"
        );
    }

    /// SHADOW: the named-return binding shadows a same-named global exactly
    /// like `receiver.rs`'s Step 2 (the shared helper) — mirrors that
    /// module's `step2_named_return_binding_shadows_global` fixture.
    #[test]
    fn type_one_arg_named_return_binding_shadows_global() {
        let mut routine = empty_routine();
        routine.rare.get_or_insert_with(Box::default).return_name = Some("Ret".to_string());
        routine.return_type = Some("Integer".into());
        let globals = vec![var("Ret", "Text")];
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let surface = DeclSurface::build(&graph, &[]);
        let from = test_object_id();

        let e = ident_expr("Ret");
        let info = type_one_arg(
            &empty_file(),
            &e,
            &routine,
            &globals,
            &from,
            &graph,
            &index,
            &surface,
            WithState::NoWithProven,
        );
        assert_eq!(
            info.canonical,
            Some(CanonicalArgType::Base("integer".into())),
            "the binding must shadow a same-named global"
        );
    }

    /// SAME-SCOPE malformed duplicate (round-2 closer): a named-return
    /// binding colliding with a same-named LOCAL degrades to untyped —
    /// never a guess at which one wins.
    #[test]
    fn type_one_arg_named_return_duplicate_with_local_degrades_to_untyped() {
        let mut routine = empty_routine();
        routine.rare.get_or_insert_with(Box::default).return_name = Some("Ret".to_string());
        routine.return_type = Some("Integer".into());
        routine.locals.push(var("Ret", "Text"));
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let surface = DeclSurface::build(&graph, &[]);
        let from = test_object_id();

        let e = ident_expr("Ret");
        let info = type_one_arg(
            &empty_file(),
            &e,
            &routine,
            &[],
            &from,
            &graph,
            &index,
            &surface,
            WithState::NoWithProven,
        );
        assert_eq!(
            info.canonical, None,
            "a malformed same-scope duplicate must degrade to untyped, never guess"
        );
        assert!(!info.var_passable);
    }

    /// THE #9/#10 AMBIGUOUS-FLIP SHAPE (T3): a `GetJsonAttribute(.., \
    /// ReturnValue)`-style 2-overload call where the SECOND arg is the
    /// caller routine's OWN named-return binding. Before this task the
    /// binding could never be found in caller scope (no `return_name` field
    /// existed at all), so this position was always untyped and
    /// `pick_candidate` could never pick — this fixture proves the fix
    /// supplies exactly the missing evidence.
    #[test]
    fn named_return_binding_types_arg_and_flips_overload_pick() {
        let mut routine = empty_routine();
        routine.rare.get_or_insert_with(Box::default).return_name = Some("ReturnValue".to_string());
        routine.return_type = Some("JsonValue".into());
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let surface = DeclSurface::build(&graph, &[]);
        let from = test_object_id();

        // Position 0 ("AttrName"): identical across both candidates — never
        // discriminating. Position 1 (`ReturnValue`): typed via the binding.
        let attr_arg = base_arg("text");
        let return_value_arg = type_one_arg(
            &empty_file(),
            &ident_expr("ReturnValue"),
            &routine,
            &[],
            &from,
            &graph,
            &index,
            &surface,
            WithState::NoWithProven,
        );
        let args = vec![attr_arg, return_value_arg];

        let candidates = vec![
            vec![base_param("text", false), base_param("jsonvalue", false)],
            vec![base_param("text", false), base_param("integer", false)],
        ];

        assert_eq!(
            pick_candidate(&args, &candidates),
            Some(0),
            "the binding's type (JsonValue) must exact-match candidate 0 and \
             provably eliminate candidate 1 (Integer), flipping AmbiguousResolved to a pick"
        );
    }

    /// CONTRAST control: with NO named-return binding declared (an anonymous
    /// return, or none at all), the SAME `ReturnValue` identifier is just an
    /// ordinary unbound name — untyped, so the SAME 2-candidate set stays
    /// unpicked (`AmbiguousResolved`, unchanged) — proves the fix in the
    /// test above is genuinely load-bearing, not incidental.
    #[test]
    fn without_named_return_binding_the_same_overload_set_stays_unpicked() {
        let routine = empty_routine(); // no return_name at all
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let surface = DeclSurface::build(&graph, &[]);
        let from = test_object_id();

        let attr_arg = base_arg("text");
        let return_value_arg = type_one_arg(
            &empty_file(),
            &ident_expr("ReturnValue"),
            &routine,
            &[],
            &from,
            &graph,
            &index,
            &surface,
            WithState::NoWithProven,
        );
        assert_eq!(
            return_value_arg.canonical, None,
            "with no binding declared, `ReturnValue` must be an untyped bare identifier"
        );
        let args = vec![attr_arg, return_value_arg];

        let candidates = vec![
            vec![base_param("text", false), base_param("jsonvalue", false)],
            vec![base_param("text", false), base_param("integer", false)],
        ];
        assert_eq!(
            pick_candidate(&args, &candidates),
            None,
            "an untyped arg position must degrade the WHOLE call — no pick"
        );
    }

    // -- type_one_arg: member-field args (Task 4, receiver-closure-and-arg-
    // increments plan) -------------------------------------------------------

    /// Builds a graph with one Table (`Customer`, id 18, carrying the given
    /// field) and one Codeunit (`CallerCu`, id 999) in the SAME app — the
    /// minimal shape the new Member arm needs (`object_by_id`/
    /// `field_in_table`/`resolve_object_ref` all require a real graph, unlike
    /// every OTHER `type_one_arg` arm tested above, which never touched one).
    fn build_member_arg_graph(
        field_name_lc: &str,
        field_type_text: &str,
    ) -> (ProgramGraph, ObjectNodeId) {
        use crate::program::graph::ObjectIndex;
        use crate::program::node_extract::{FieldNode, ObjectNode};
        use crate::program::topology::DependencyGraph;
        use crate::snapshot::{AppId, TrustTier};

        let mut apps = crate::program::node::AppRegistry::default();
        let app = apps.intern(&AppId {
            guid: String::new(),
            name: "TestApp".into(),
            publisher: "Test".into(),
            version: "1.0.0.0".into(),
        });
        let table = ObjectNode {
            id: ObjectNodeId {
                app,
                kind: al_syntax::ir::ObjectKind::Table,
                key: ObjKey::Id(18),
            },
            name: "Customer".into(),
            declared_id: Some(18),
            extends_target: None,
            extends_some_builds: vec![],
            namespaces: None,
            implements: vec![],
            interface_bases: vec![],
            tier: TrustTier::Workspace,
            source_table: None,
            table_no: None,
            source_table_temporary: false,
            source_table_unknown: false,
            presence: Box::default(),
            page_controls: vec![],
            fields: vec![FieldNode {
                name_lc: field_name_lc.into(),
                type_text: field_type_text.into(),
                number: None,
                conditional: false,
                access: Some(crate::program::node_extract::Access::Public),
                key_or_flow: false,
                plain_validate: false,
            }],
            dataitems: vec![],
            query_columns: Vec::new(),
            dataset: Default::default(),
            protected_vars: Vec::new(),
            parse_incomplete: false,
            closed_enum: false,
            internal: false,
            symbol_internal: false,
            enum_impls: Vec::new(),
            lookup_pages: Vec::new(),
            obsolete_gone: false,
            page_ui: Default::default(),
        };
        let caller = ObjectNode {
            id: ObjectNodeId {
                app,
                kind: al_syntax::ir::ObjectKind::Codeunit,
                key: ObjKey::Id(999),
            },
            name: "CallerCu".into(),
            declared_id: Some(999),
            extends_target: None,
            extends_some_builds: vec![],
            namespaces: None,
            implements: vec![],
            interface_bases: vec![],
            tier: TrustTier::Workspace,
            source_table: None,
            table_no: None,
            source_table_temporary: false,
            source_table_unknown: false,
            presence: Box::default(),
            page_controls: vec![],
            fields: vec![],
            dataitems: vec![],
            query_columns: Vec::new(),
            dataset: Default::default(),
            protected_vars: Vec::new(),
            parse_incomplete: false,
            closed_enum: false,
            internal: false,
            symbol_internal: false,
            enum_impls: Vec::new(),
            lookup_pages: Vec::new(),
            obsolete_gone: false,
            page_ui: Default::default(),
        };
        let from_id = caller.id.clone();
        let mut objects = vec![table, caller];
        objects.sort_by(|a, b| a.id.cmp(&b.id));
        let obj_index = ObjectIndex::build(&objects);
        let graph = ProgramGraph {
            apps,
            topology: DependencyGraph::default(),
            objects: objects.into(),
            routines: vec![].into(),
            obj_index,
            ..Default::default()
        };
        (graph, from_id)
    }

    /// Parses `src`, finds the call site whose raw callee text matches
    /// `callee_lc` (case-insensitive), and returns the parsed file plus its
    /// argument `ExprId`s and `WithState` — the real-AST fixture builder
    /// `type_one_arg`'s Member arm needs (it dereferences `object: ExprId`
    /// via `file.ir`, unlike every other arm's hand-built `Expr`).
    fn parse_call_args(
        src: &str,
        callee_lc: &str,
    ) -> (al_syntax::ir::AlFile, Vec<ExprId>, WithState) {
        use crate::program::resolve::extract::extract_sites;
        let file = al_syntax::parse(src);
        let sites = extract_sites(
            &file,
            src,
            &"T.al".into(),
            &crate::fxhash::FxHashSet::default(),
        );
        let site = sites
            .iter()
            .find(|s| s.callee_text.eq_ignore_ascii_case(callee_lc))
            .unwrap_or_else(|| panic!("no call site with callee {callee_lc:?} found"));
        (file, site.args.clone(), site.with_state)
    }

    /// POSITIVE: `Foo(Rec.Blob)` — a bare-var-based member-field arg types via
    /// the field's declared type, exactly like `receiver.rs`'s record-field
    /// receiver arm.
    #[test]
    fn type_one_arg_member_field_bare_var_resolves_declared_field_type() {
        let src = r#"
codeunit 50100 "C"
{
    procedure Run()
    var
        Rec: Record Customer;
    begin
        Foo(Rec.Blob);
    end;
}
"#;
        let (file, args, with_state) = parse_call_args(src, "Foo");
        assert_eq!(args.len(), 1);
        assert_eq!(with_state, WithState::NoWithProven);

        let (graph, from_id) = build_member_arg_graph("blob", "Blob");
        let index = ResolveIndex::build(&graph);
        let surface = DeclSurface::build(&graph, &[]);
        let mut routine = empty_routine();
        routine.locals.push(var("Rec", "Record Customer"));

        let info = type_one_arg(
            &file,
            file.ir.expr(args[0]),
            &routine,
            &[],
            &from_id,
            &graph,
            &index,
            &surface,
            with_state,
        );
        assert_eq!(
            info.canonical,
            Some(CanonicalArgType::Base("blob".to_string()))
        );
        assert!(
            info.var_passable,
            "member-field args ARE var-passable — al.exe v18.0.37.11445 \
             compiles `TakesVar(var X: ...); Foo(Cust.\"No.\")` with zero \
             diagnostics (T1.6 compiler probe; see the Member arm's doc)"
        );
    }

    /// S9.0e: `Foo(Rec.RecordId)` — `RecordId` is no field of the table, so
    /// the arg types as the record built-in's return (`RecordId`), never
    /// var-passable (a call result). A dependency's
    /// overloads differ exactly there.
    #[test]
    fn type_one_arg_member_record_builtin_types_its_return() {
        let src = r#"
codeunit 50100 "C"
{
    procedure Run()
    var
        Rec: Record Customer;
    begin
        Foo(Rec.RecordId);
    end;
}
"#;
        let (file, args, with_state) = parse_call_args(src, "Foo");
        let (graph, from_id) = build_member_arg_graph("blob", "Blob");
        let index = ResolveIndex::build(&graph);
        let surface = DeclSurface::build(&graph, &[]);
        let mut routine = empty_routine();
        routine.locals.push(var("Rec", "Record Customer"));

        let info = type_one_arg(
            &file,
            file.ir.expr(args[0]),
            &routine,
            &[],
            &from_id,
            &graph,
            &index,
            &surface,
            with_state,
        );
        assert_eq!(
            info.canonical,
            Some(CanonicalArgType::Base("recordid".to_string()))
        );
        assert!(!info.var_passable, "a built-in's result is no variable");
    }

    /// POSITIVE: `Foo(X."Quoted Field")` — the quoted-field spelling resolves
    /// identically to the unquoted one.
    #[test]
    fn type_one_arg_member_quoted_field_resolves_declared_field_type() {
        let src = r#"
codeunit 50100 "C"
{
    procedure Run()
    var
        X: Record Customer;
    begin
        Foo(X."Quoted Field");
    end;
}
"#;
        let (file, args, with_state) = parse_call_args(src, "Foo");
        let (graph, from_id) = build_member_arg_graph("quoted field", "Text[50]");
        let index = ResolveIndex::build(&graph);
        let surface = DeclSurface::build(&graph, &[]);
        let mut routine = empty_routine();
        routine.locals.push(var("X", "Record Customer"));

        let info = type_one_arg(
            &file,
            file.ir.expr(args[0]),
            &routine,
            &[],
            &from_id,
            &graph,
            &index,
            &surface,
            with_state,
        );
        assert_eq!(
            info.canonical,
            Some(CanonicalArgType::Base("text".to_string()))
        );
        assert!(
            info.var_passable,
            "T1.6 compiler probe — see the sibling test"
        );
    }

    /// NEGATIVE: an undeclared `Rec` in a codeunit with no `TableNo` declines
    /// — the object has no implicit record (`receiver.rs`'s Step 3b yields no
    /// table), so there is nothing to type it against.
    #[test]
    fn type_one_arg_member_field_implicit_rec_without_declared_var_declines() {
        let src = r#"
codeunit 50100 "C"
{
    procedure Run()
    begin
        Foo(Rec.Blob);
    end;
}
"#;
        let (file, args, with_state) = parse_call_args(src, "Foo");
        let (graph, from_id) = build_member_arg_graph("blob", "Blob");
        let index = ResolveIndex::build(&graph);
        let surface = DeclSurface::build(&graph, &[]);
        let routine = empty_routine(); // no `Rec` declared at all

        let info = type_one_arg(
            &file,
            file.ir.expr(args[0]),
            &routine,
            &[],
            &from_id,
            &graph,
            &index,
            &surface,
            with_state,
        );
        assert_eq!(
            info.canonical, None,
            "an implicit Rec with no DECLARED var in scope must decline"
        );
    }

    /// S9.0e POSITIVE: inside a table's own procedure an undeclared `Rec` is
    /// the table itself (Step 3b), so `Foo(Rec.Blob)` types via the field.
    #[test]
    fn type_one_arg_member_field_implicit_rec_of_a_table_resolves() {
        let src = r#"
codeunit 50100 "C"
{
    procedure Run()
    begin
        Foo(Rec.Blob);
    end;
}
"#;
        let (file, args, with_state) = parse_call_args(src, "Foo");
        let (graph, _caller) = build_member_arg_graph("blob", "Blob");
        let table_id = graph
            .objects
            .iter()
            .find(|o| o.id.kind == al_syntax::ir::ObjectKind::Table)
            .expect("fixture table")
            .id
            .clone();
        let index = ResolveIndex::build(&graph);
        let surface = DeclSurface::build(&graph, &[]);
        let routine = empty_routine(); // no `Rec` declared: the implicit one

        let info = type_one_arg(
            &file,
            file.ir.expr(args[0]),
            &routine,
            &[],
            &table_id,
            &graph,
            &index,
            &surface,
            with_state,
        );
        assert_eq!(
            info.canonical,
            Some(CanonicalArgType::Base("blob".to_string()))
        );
    }

    /// NEGATIVE: a multi-hop base (`A.B.Field`, the base itself a Member) —
    /// out of this increment's scope, declines rather than partially type.
    #[test]
    fn type_one_arg_member_field_multi_hop_base_declines() {
        let src = r#"
codeunit 50100 "C"
{
    procedure Run()
    var
        Rec: Record Customer;
    begin
        Foo(Rec.Something.Blob);
    end;
}
"#;
        let (file, args, with_state) = parse_call_args(src, "Foo");
        let (graph, from_id) = build_member_arg_graph("blob", "Blob");
        let index = ResolveIndex::build(&graph);
        let surface = DeclSurface::build(&graph, &[]);
        let mut routine = empty_routine();
        routine.locals.push(var("Rec", "Record Customer"));

        let info = type_one_arg(
            &file,
            file.ir.expr(args[0]),
            &routine,
            &[],
            &from_id,
            &graph,
            &index,
            &surface,
            with_state,
        );
        assert_eq!(
            info.canonical, None,
            "a multi-hop base (itself a Member) must decline, never partially type"
        );
    }

    /// NEGATIVE: a non-Record base (`SomeText.Blob` where `SomeText: Text`) —
    /// declines rather than guess at a field on a non-Record type.
    #[test]
    fn type_one_arg_member_field_non_record_base_declines() {
        let src = r#"
codeunit 50100 "C"
{
    procedure Run()
    var
        SomeText: Text;
    begin
        Foo(SomeText.Blob);
    end;
}
"#;
        let (file, args, with_state) = parse_call_args(src, "Foo");
        let (graph, from_id) = build_member_arg_graph("blob", "Blob");
        let index = ResolveIndex::build(&graph);
        let surface = DeclSurface::build(&graph, &[]);
        let mut routine = empty_routine();
        routine.locals.push(var("SomeText", "Text"));

        let info = type_one_arg(
            &file,
            file.ir.expr(args[0]),
            &routine,
            &[],
            &from_id,
            &graph,
            &index,
            &surface,
            with_state,
        );
        assert_eq!(
            info.canonical, None,
            "a non-Record base must decline, never guess at a field"
        );
    }

    /// NEGATIVE: an unresolvable field name (`Rec.NoSuchField`) — the base IS
    /// a Record, but `field_in_table` misses, so this declines exactly like
    /// `receiver.rs`'s record-field arm does for the same miss.
    #[test]
    fn type_one_arg_member_field_unresolvable_field_declines() {
        let src = r#"
codeunit 50100 "C"
{
    procedure Run()
    var
        Rec: Record Customer;
    begin
        Foo(Rec.NoSuchField);
    end;
}
"#;
        let (file, args, with_state) = parse_call_args(src, "Foo");
        let (graph, from_id) = build_member_arg_graph("blob", "Blob");
        let index = ResolveIndex::build(&graph);
        let surface = DeclSurface::build(&graph, &[]);
        let mut routine = empty_routine();
        routine.locals.push(var("Rec", "Record Customer"));

        let info = type_one_arg(
            &file,
            file.ir.expr(args[0]),
            &routine,
            &[],
            &from_id,
            &graph,
            &index,
            &surface,
            with_state,
        );
        assert_eq!(
            info.canonical, None,
            "an unresolvable field name must decline, never guess"
        );
    }

    /// THE OVERLOAD FIXTURE, REVISED (T1.6, deep-review-remediation plan):
    /// the PRIOR hardcoded `var_passable: false` for a member-field arg was
    /// itself the defect (see the Member arm's doc — al.exe v18.0.37.11445
    /// compiler-probe evidence: a record field, a FlowField, and a
    /// temporary-record field all bind a `var` parameter with zero
    /// diagnostics). With the corrected `true`, a member-field arg's
    /// canonical type EXACT-MATCHES BOTH a by-value AND a var-mode overload
    /// of the identical type — genuinely ambiguous from this dispatcher's
    /// perspective (no compiler-verified precedence between the two exists),
    /// so the pick correctly DEGRADES rather than guessing — proving the
    /// corrected `true` is load-bearing in the OTHER direction: the stale
    /// `false` would have produced an unjustified confident pick of the
    /// by-value overload instead of this honest ambiguity.
    #[test]
    fn pick_candidate_member_field_arg_with_both_overloads_present_stays_ambiguous() {
        let args = vec![ArgDispatchInfo {
            canonical: Some(CanonicalArgType::Base("text".into())),
            exact_text: Some("text".into()),
            literal_kind: None,
            var_passable: true,
        }];
        let candidates = vec![
            vec![base_param("text", false)], // by-value Text overload
            vec![base_param("text", true)],  // var Text overload
        ];
        assert_eq!(
            pick_candidate(&args, &candidates),
            None,
            "a var-passable member-field arg structurally matches BOTH the \
             by-value and var-mode Text overloads — 2 exact matches, \
             correctly no pick, never an arbitrary guess"
        );
    }

    /// POSITIVE companion: with NO competing by-value sibling, a
    /// member-field arg's `var_passable: true` correctly BINDS the sole
    /// var-mode overload — proving the corrected flag is load-bearing in the
    /// "enables a pick" direction too, not merely inert.
    #[test]
    fn pick_candidate_member_field_arg_binds_sole_var_overload() {
        let args = vec![ArgDispatchInfo {
            canonical: Some(CanonicalArgType::Base("text".into())),
            exact_text: Some("text".into()),
            literal_kind: None,
            var_passable: true,
        }];
        let candidates = vec![
            vec![base_param("text", true)],     // var Text overload — the pick
            vec![base_param("integer", false)], // unrelated family, eliminated
        ];
        assert_eq!(
            pick_candidate(&args, &candidates),
            Some(0),
            "a member-field arg must be able to bind a var parameter when no \
             competing by-value sibling of the identical type exists"
        );
    }

    // -- type_one_arg: call-result args (T3, pageext-merge-and-final-residual
    // plan) — Call/Binary/Parenthesized arms ---------------------------------

    /// Every lowered `BinaryOp` token class AL defines as UNCONDITIONALLY
    /// Boolean-typed (Eq/Ne/Lt/Le/Gt/Ge/And/Or/Xor/In) types cleanly
    /// regardless of operand shape; the arithmetic family (`Add`) declines,
    /// except a `+` with a Text literal operand, a Text concatenation (`'a' +
    /// 'b'`, `'Bearer ' + Token`), which types Text.
    #[test]
    fn type_one_arg_binary_operators_type_boolean_or_decline_per_token_class() {
        let cases: &[(&str, Option<&str>)] = &[
            ("1 = 1", Some("boolean")),          // Eq
            ("1 <> 1", Some("boolean")),         // Ne
            ("1 < 2", Some("boolean")),          // Lt
            ("1 <= 2", Some("boolean")),         // Le
            ("2 > 1", Some("boolean")),          // Gt
            ("2 >= 1", Some("boolean")),         // Ge
            ("TRUE AND FALSE", Some("boolean")), // And
            ("TRUE OR FALSE", Some("boolean")),  // Or
            ("TRUE XOR FALSE", Some("boolean")), // Xor
            ("1 IN [1, 2, 3]", Some("boolean")), // In
            ("1 + 1", None),                     // Add (arithmetic decline)
            ("'a' + 'b'", Some("text")),         // Add with a Text literal
        ];
        for (expr_src, expect) in cases {
            let src = format!(
                r#"
codeunit 50100 "C"
{{
    procedure Run()
    begin
        Foo({expr_src});
    end;
}}
"#
            );
            let (file, args, with_state) = parse_call_args(&src, "Foo");
            assert_eq!(args.len(), 1, "case {expr_src:?}");
            let routine = empty_routine();
            let graph = ProgramGraph::default();
            let index = ResolveIndex::build(&graph);
            let surface = DeclSurface::build(&graph, &[]);
            let from = test_object_id();
            let info = type_one_arg(
                &file,
                file.ir.expr(args[0]),
                &routine,
                &[],
                &from,
                &graph,
                &index,
                &surface,
                with_state,
            );
            if let Some(ty) = expect {
                assert_eq!(
                    info.canonical,
                    Some(CanonicalArgType::Base(ty.to_string())),
                    "case {expr_src:?} must type {ty}; got {info:?}"
                );
                assert!(
                    !info.var_passable,
                    "case {expr_src:?}: a computed value is never var-passable"
                );
                assert_eq!(
                    info.literal_kind, None,
                    "case {expr_src:?}: a computed value is not itself a literal"
                );
            } else {
                assert_eq!(
                    info.canonical, None,
                    "case {expr_src:?} must stay untyped; got {info:?}"
                );
            }
        }
    }

    /// Parenthesized unwrap: `Foo((1 = 1))` types identically to its
    /// unwrapped inner expression — parens carry no type information of
    /// their own.
    #[test]
    fn type_one_arg_parenthesized_unwraps_to_inner_typing() {
        let src = r#"
codeunit 50100 "C"
{
    procedure Run()
    begin
        Foo((1 = 1));
    end;
}
"#;
        let (file, args, with_state) = parse_call_args(src, "Foo");
        let routine = empty_routine();
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let surface = DeclSurface::build(&graph, &[]);
        let from = test_object_id();
        let info = type_one_arg(
            &file,
            file.ir.expr(args[0]),
            &routine,
            &[],
            &from,
            &graph,
            &index,
            &surface,
            with_state,
        );
        assert_eq!(
            info.canonical,
            Some(CanonicalArgType::Base("boolean".into())),
            "a parenthesized comparison must unwrap to its inner Boolean typing; got {info:?}"
        );
    }

    /// Shadow guard (bare-Call arm, mirrors Step 5's guard EXACTLY): a LOCAL
    /// var named `GetCount` shadows a same-named procedure — `GetCount()` is
    /// then a variable reference, never a routine call, so this position
    /// must decline rather than guess. No real graph dispatch is ever
    /// attempted (the guard fires first).
    #[test]
    fn type_one_arg_call_result_bare_shadowed_by_local_declines() {
        let src = r#"
codeunit 50100 "C"
{
    procedure Run()
    var
        GetCount: Integer;
    begin
        Foo(GetCount());
    end;
}
"#;
        let (file, args, with_state) = parse_call_args(src, "Foo");
        let mut routine = empty_routine();
        routine.locals.push(var("GetCount", "Integer"));
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let surface = DeclSurface::build(&graph, &[]);
        let from = test_object_id();
        let info = type_one_arg(
            &file,
            file.ir.expr(args[0]),
            &routine,
            &[],
            &from,
            &graph,
            &index,
            &surface,
            with_state,
        );
        assert_eq!(
            info.canonical, None,
            "a local shadowing the called name must decline, never guess; got {info:?}"
        );
    }

    /// `with`-scope gate (Member-Call arm, mirrors the plain `Member`-field
    /// arm's gate EXACTLY): the base identifier could be `with`-rebound,
    /// which the caller-scope-EXACT lookup structurally cannot see — the
    /// SAME technique `type_one_arg_bare_identifier_degrades_inside_with`
    /// uses (manually overriding `with_state` on an otherwise-clean parse,
    /// since the gate must fire on the PROVEN with-state signal alone,
    /// independent of whether this particular snippet has a real `with`
    /// block).
    #[test]
    fn type_call_result_arg_member_degrades_inside_with() {
        let src = r#"
codeunit 50100 "C"
{
    procedure Run()
    var
        Rec: Record Customer;
    begin
        Foo(Rec.ToBase64String());
    end;
}
"#;
        let (file, args, _with_state) = parse_call_args(src, "Foo");
        let (graph, from_id) = build_member_arg_graph("blob", "Blob");
        let index = ResolveIndex::build(&graph);
        let surface = DeclSurface::build(&graph, &[]);
        let mut routine = empty_routine();
        routine.locals.push(var("Rec", "Record Customer"));

        let info = type_one_arg(
            &file,
            file.ir.expr(args[0]),
            &routine,
            &[],
            &from_id,
            &graph,
            &index,
            &surface,
            WithState::InsideWith,
        );
        assert_eq!(
            info.canonical, None,
            "a Member-function call-result base must degrade to untyped inside \
             a proven `with` block; got {info:?}"
        );
    }

    /// Multi-hop base decline (Member-Call arm): `Foo(Rec.Sub.Method())` —
    /// the outer Call's function is `Member{object: Member{..}, ..}`, not a
    /// bare identifier — out of this increment's scope, declines rather
    /// than guess.
    #[test]
    fn type_call_result_arg_member_multi_hop_base_declines() {
        let src = r#"
codeunit 50100 "C"
{
    procedure Run()
    var
        Rec: Record Customer;
    begin
        Foo(Rec.Sub.Method());
    end;
}
"#;
        let (file, args, with_state) = parse_call_args(src, "Foo");
        let (graph, from_id) = build_member_arg_graph("blob", "Blob");
        let index = ResolveIndex::build(&graph);
        let surface = DeclSurface::build(&graph, &[]);
        let mut routine = empty_routine();
        routine.locals.push(var("Rec", "Record Customer"));

        let info = type_one_arg(
            &file,
            file.ir.expr(args[0]),
            &routine,
            &[],
            &from_id,
            &graph,
            &index,
            &surface,
            with_state,
        );
        assert_eq!(
            info.canonical, None,
            "a multi-hop base (itself a Member) must decline, never partially type; got {info:?}"
        );
    }

    /// Builds a cross-app graph: a Workspace-tier `Caller` Codeunit + a
    /// SymbolOnly-tier dependency `Dep Worker` Codeunit declaring one
    /// arity-0 routine `GetValue` whose `return_type` is `None` — the common
    /// real-world ABI-ingestion gap (a SymbolReference entry that did not
    /// capture a return type). Mirrors `resolver.rs`'s
    /// `entry_trigger_marker_guard_fixture` pattern.
    fn build_symbol_only_member_call_graph() -> (ProgramGraph, ObjectNodeId) {
        use crate::program::graph::ObjectIndex;
        use crate::program::node::{AppRegistry, RoutineNodeId};
        use crate::program::node_extract::{Access, ObjectNode};
        use crate::program::resolve::edge::{AbiEventKind, AbiRoutineKind};
        use crate::program::topology::DependencyGraph;
        use crate::snapshot::{AppId, TrustTier};

        let mut apps = AppRegistry::default();
        let ws_ref = apps.intern(&AppId {
            guid: String::new(),
            name: "WS".into(),
            publisher: "Test".into(),
            version: "1.0.0.0".into(),
        });
        let dep_ref = apps.intern(&AppId {
            guid: String::new(),
            name: "DepApp".into(),
            publisher: "Test".into(),
            version: "1.0.0.0".into(),
        });

        let caller_id = ObjectNodeId {
            app: ws_ref,
            kind: al_syntax::ir::ObjectKind::Codeunit,
            key: ObjKey::Id(50700),
        };
        let dep_id = ObjectNodeId {
            app: dep_ref,
            kind: al_syntax::ir::ObjectKind::Codeunit,
            key: ObjKey::Id(60700),
        };

        let mut objects = vec![
            ObjectNode {
                id: caller_id.clone(),
                name: "Caller".into(),
                declared_id: Some(50700),
                extends_target: None,
                extends_some_builds: vec![],
                namespaces: None,
                implements: vec![],
                interface_bases: vec![],
                tier: TrustTier::Workspace,
                source_table: None,
                table_no: None,
                source_table_temporary: false,
                source_table_unknown: false,
                presence: Box::default(),
                page_controls: vec![],
                fields: vec![],
                dataitems: vec![],
                query_columns: Vec::new(),
                dataset: Default::default(),
                protected_vars: Vec::new(),
                parse_incomplete: false,
                closed_enum: false,
                internal: false,
                symbol_internal: false,
                enum_impls: Vec::new(),
                lookup_pages: Vec::new(),
                obsolete_gone: false,
                page_ui: Default::default(),
            },
            ObjectNode {
                id: dep_id.clone(),
                name: "Dep Worker".into(),
                declared_id: Some(60700),
                extends_target: None,
                extends_some_builds: vec![],
                namespaces: None,
                implements: vec![],
                interface_bases: vec![],
                tier: TrustTier::SymbolOnly,
                source_table: None,
                table_no: None,
                source_table_temporary: false,
                source_table_unknown: false,
                presence: Box::default(),
                page_controls: vec![],
                fields: vec![],
                dataitems: vec![],
                query_columns: Vec::new(),
                dataset: Default::default(),
                protected_vars: Vec::new(),
                parse_incomplete: false,
                closed_enum: false,
                internal: false,
                symbol_internal: false,
                enum_impls: Vec::new(),
                lookup_pages: Vec::new(),
                obsolete_gone: false,
                page_ui: Default::default(),
            },
        ];
        objects.sort_by(|a, b| a.id.cmp(&b.id));

        let routines = vec![RoutineNode {
            id: RoutineNodeId {
                object: dep_id.clone(),
                name_lc: "getvalue".into(),
                enclosing_member_lc: None,
                params_count: 0,
                sig_fp: 0,
                request_page: false,
            },
            name: "GetValue".into(),
            is_trigger: false,
            access: Access::Public,
            tier: TrustTier::SymbolOnly,
            event_subscribers: vec![],
            subscriber_instance_manual: false,
            publisher_kind: None,
            include_sender: None,
            publisher_isolated: false,
            abi_routine_kind: Some(AbiRoutineKind::Procedure),
            abi_event_kind: Some(AbiEventKind::None),
            param_sig_key: Default::default(),
            return_type: None,
            return_type_id: None,
            abi_overload_collapsed: false,
            source_overload_aliased: false,
            returns_vary: false,
            preproc_context: Box::default(),
            source_unit: None,
            abi_params: AbiParams::Missing,
            abi_method_id: None,
        }];

        let mut topology = DependencyGraph::default();
        topology.add_dependency(ws_ref, dep_ref);

        let obj_index = ObjectIndex::build(&objects);
        let graph = ProgramGraph {
            apps,
            topology,
            objects: objects.into(),
            routines: routines.into(),
            obj_index,
            ..Default::default()
        };
        (graph, caller_id)
    }

    /// SymbolOnly inner (T3 negative): the call-result base resolves to a
    /// cross-app SymbolOnly (ABI) object whose target routine carries NO
    /// captured return type (`return_type: None`) — a real-world ABI-
    /// ingestion gap. Must decline to untyped, never guess/panic.
    #[test]
    fn type_call_result_arg_member_symbol_only_inner_with_no_return_type_declines() {
        let src = r#"
codeunit 50700 "Caller"
{
    procedure Run()
    var
        DepVar: Codeunit "Dep Worker";
    begin
        Foo(DepVar.GetValue());
    end;
}
"#;
        let (file, args, with_state) = parse_call_args(src, "Foo");
        assert_eq!(with_state, WithState::NoWithProven);
        let (graph, from_id) = build_symbol_only_member_call_graph();
        let index = ResolveIndex::build(&graph);
        let surface = DeclSurface::build(&graph, &[]);
        let mut routine = empty_routine();
        routine
            .locals
            .push(var("DepVar", "Codeunit \"Dep Worker\""));

        let info = type_one_arg(
            &file,
            file.ir.expr(args[0]),
            &routine,
            &[],
            &from_id,
            &graph,
            &index,
            &surface,
            with_state,
        );
        assert_eq!(
            info.canonical, None,
            "a SymbolOnly inner call with no captured return type must decline; got {info:?}"
        );
    }

    // -- builtin_return_base_keyword (T3, part c) ----------------------------

    /// Every catalog entry resolves to its documented base keyword; an
    /// uncataloged builtin name (e.g. `Message`, which returns nothing) is
    /// `None` — fail-closed, never a guess.
    #[test]
    fn builtin_return_base_keyword_catalog_lookup() {
        assert_eq!(builtin_return_base_keyword("strsubstno"), Some("text"));
        assert_eq!(builtin_return_base_keyword("format"), Some("text"));
        assert_eq!(builtin_return_base_keyword("copystr"), Some("text"));
        assert_eq!(builtin_return_base_keyword("lowercase"), Some("text"));
        assert_eq!(builtin_return_base_keyword("uppercase"), Some("text"));
        assert_eq!(builtin_return_base_keyword("round"), Some("decimal"));
        assert_eq!(builtin_return_base_keyword("strlen"), Some("integer"));
        assert_eq!(
            builtin_return_base_keyword("message"),
            None,
            "an uncataloged builtin must be None, never a guess"
        );
    }

    // -- abi_param_canonical / candidate_param_infos_abi (Task 2,
    // roadmap-closure plan: ABI param-type retention + the SymbolOnly
    // dispatch lift) -----------------------------------------------------

    fn abi_param(
        type_text: &str,
        is_var: bool,
        subtype_id: Option<i64>,
        subtype_raw_name: Option<&str>,
        subtype_tag: SubtypeTag,
    ) -> AbiParamRetained {
        AbiParamRetained {
            name: Default::default(),
            type_text: type_text.into(),
            is_var,
            is_temporary: false,
            subtype_id,
            subtype_raw_name: subtype_raw_name.map(Into::into),
            subtype_tag,
            array_dims: None,
        }
    }

    /// A one-object graph carrying a single declared Table (id + name) —
    /// enough closure for `resolve_object_ref` to resolve either a
    /// numeric-id or a name reference to it from an object in the SAME app.
    fn graph_with_table(app: AppRef, table_id: i64, table_name: &str) -> ProgramGraph {
        use crate::program::graph::ObjectIndex;
        use crate::program::node_extract::ObjectNode;
        use crate::snapshot::TrustTier;
        let table = ObjectNode {
            id: ObjectNodeId {
                app,
                kind: ObjectKind::Table,
                key: ObjKey::Id(table_id),
            },
            name: table_name.into(),
            declared_id: Some(table_id),
            extends_target: None,
            extends_some_builds: vec![],
            namespaces: None,
            implements: vec![],
            interface_bases: vec![],
            tier: TrustTier::SymbolOnly,
            source_table: None,
            table_no: None,
            source_table_temporary: false,
            source_table_unknown: false,
            presence: Box::default(),
            page_controls: vec![],
            fields: vec![],
            dataitems: vec![],
            query_columns: Vec::new(),
            dataset: Default::default(),
            protected_vars: Vec::new(),
            parse_incomplete: false,
            closed_enum: false,
            internal: false,
            symbol_internal: false,
            enum_impls: Vec::new(),
            lookup_pages: Vec::new(),
            obsolete_gone: false,
            page_ui: Default::default(),
        };
        let objects = vec![table];
        let obj_index = ObjectIndex::build(&objects);
        ProgramGraph {
            objects: objects.into(),
            obj_index,
            ..Default::default()
        }
    }

    /// The multi-table sibling of `graph_with_table` (Task 2 review fix) —
    /// needed for the tuple-vs-text-disagree fixture, where TWO distinct
    /// real tables must coexist in the same closure so BOTH identity
    /// sources resolve to a real (but DIFFERENT) object rather than one side
    /// merely failing to resolve at all.
    fn graph_with_tables(app: AppRef, tables: &[(i64, &str)]) -> ProgramGraph {
        use crate::program::graph::ObjectIndex;
        use crate::program::node_extract::ObjectNode;
        use crate::snapshot::TrustTier;
        let objects: Vec<ObjectNode> = tables
            .iter()
            .map(|(table_id, table_name)| ObjectNode {
                id: ObjectNodeId {
                    app,
                    kind: ObjectKind::Table,
                    key: ObjKey::Id(*table_id),
                },
                name: (*table_name).into(),
                declared_id: Some(*table_id),
                extends_target: None,
                extends_some_builds: vec![],
                namespaces: None,
                implements: vec![],
                interface_bases: vec![],
                tier: TrustTier::SymbolOnly,
                source_table: None,
                table_no: None,
                source_table_temporary: false,
                source_table_unknown: false,
                presence: Box::default(),
                page_controls: vec![],
                fields: vec![],
                dataitems: vec![],
                query_columns: Vec::new(),
                dataset: Default::default(),
                protected_vars: Vec::new(),
                parse_incomplete: false,
                closed_enum: false,
                internal: false,
                symbol_internal: false,
                enum_impls: Vec::new(),
                lookup_pages: Vec::new(),
                obsolete_gone: false,
                page_ui: Default::default(),
            })
            .collect();
        let obj_index = ObjectIndex::build(&objects);
        ProgramGraph {
            objects: objects.into(),
            obj_index,
            ..Default::default()
        }
    }

    /// A minimal ABI (`TrustTier::SymbolOnly`) `RoutineNode` carrying the
    /// given `abi_params` — mirrors `build_symbol_only_member_call_graph`'s
    /// fixture style above.
    fn abi_routine_node(
        obj_id: &ObjectNodeId,
        name_lc: &str,
        params_count: usize,
        sig_fp: u64,
        abi_params: AbiParams,
    ) -> RoutineNode {
        use crate::program::node_extract::Access;
        use crate::program::resolve::edge::{AbiEventKind, AbiRoutineKind};
        use crate::snapshot::TrustTier;
        RoutineNode {
            id: RoutineNodeId {
                object: obj_id.clone(),
                name_lc: name_lc.into(),
                enclosing_member_lc: None,
                params_count,
                sig_fp,
                request_page: false,
            },
            name: name_lc.into(),
            is_trigger: false,
            access: Access::Public,
            tier: TrustTier::SymbolOnly,
            event_subscribers: vec![],
            subscriber_instance_manual: false,
            publisher_kind: None,
            include_sender: None,
            publisher_isolated: false,
            abi_routine_kind: Some(AbiRoutineKind::Procedure),
            abi_event_kind: Some(AbiEventKind::None),
            param_sig_key: Default::default(),
            return_type: None,
            return_type_id: None,
            abi_overload_collapsed: false,
            source_overload_aliased: false,
            returns_vary: false,
            preproc_context: Box::default(),
            source_unit: None,
            abi_params,
            abi_method_id: None,
        }
    }

    /// A one-object (`SymbolOnly`) graph carrying `routines` — enough for
    /// `candidate_param_infos_abi`'s `graph.routines.binary_search_by` lookup.
    fn abi_object_graph(obj_id: &ObjectNodeId, mut routines: Vec<RoutineNode>) -> ProgramGraph {
        use crate::program::graph::ObjectIndex;
        use crate::program::node_extract::ObjectNode;
        use crate::snapshot::TrustTier;
        let object = ObjectNode {
            id: obj_id.clone(),
            name: "DepWorker".into(),
            declared_id: None,
            extends_target: None,
            extends_some_builds: vec![],
            namespaces: None,
            implements: vec![],
            interface_bases: vec![],
            tier: TrustTier::SymbolOnly,
            source_table: None,
            table_no: None,
            source_table_temporary: false,
            source_table_unknown: false,
            presence: Box::default(),
            page_controls: vec![],
            fields: vec![],
            dataitems: vec![],
            query_columns: Vec::new(),
            dataset: Default::default(),
            protected_vars: Vec::new(),
            parse_incomplete: false,
            closed_enum: false,
            internal: false,
            symbol_internal: false,
            enum_impls: Vec::new(),
            lookup_pages: Vec::new(),
            obsolete_gone: false,
            page_ui: Default::default(),
        };
        let objects = vec![object];
        let obj_index = ObjectIndex::build(&objects);
        routines.sort_by(|a, b| a.id.cmp(&b.id));
        ProgramGraph {
            objects: objects.into(),
            obj_index,
            routines: routines.into(),
            ..Default::default()
        }
    }

    /// Scalar keyword (no `Subtype` ever attaches) canonicalizes via the
    /// ordinary base-keyword route, unchanged.
    #[test]
    fn abi_param_canonical_scalar_uses_base_keyword_route() {
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let from = test_object_id();
        let p = abi_param("Text[30]", false, None, None, SubtypeTag::NoSubtype);
        assert_eq!(
            abi_param_canonical(&p, &from, &graph, &index),
            Some(CanonicalArgType::Base("text".to_string()))
        );
    }

    /// T1.6 ABI-tier symmetry: a Dictionary/List generic ABI param parses
    /// via the SAME [`split_generic_clause`]/[`parse_generic_arg`] route as
    /// a SOURCE param — required because `resolver::candidate_param_infos_
    /// either` mixes SOURCE and ABI candidates in the SAME `pick_candidate`
    /// call, so the two tiers must never disagree about a generic's
    /// identity.
    #[test]
    fn abi_param_canonical_generic_dictionary_matches_source_route() {
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let from = test_object_id();
        let p = abi_param(
            "Dictionary of [Integer,Text]",
            false,
            None,
            None,
            SubtypeTag::NoSubtype,
        );
        let abi_canonical = abi_param_canonical(&p, &from, &graph, &index);
        let source_canonical =
            dispatch_canonical_type_text("Dictionary of [Integer, Text]", &from, &graph, &index);
        assert_eq!(
            abi_canonical, source_canonical,
            "an ABI-tier and a SOURCE-tier Dictionary generic must \
             canonicalize IDENTICALLY (whitespace variance included)"
        );
        assert!(matches!(
            abi_canonical,
            Some(CanonicalArgType::Generic { .. })
        ));
    }

    /// Fixture (g): an `id_only`-degraded ABI param (`type_text` lost the
    /// identity, only `subtype_id` survives) and a `full`-shaped ABI param
    /// (`type_text` carries the complete quoted name) both resolve to the
    /// SAME declared table — `Record 36` == `Record "Customer"` via
    /// resolution, never via text comparison.
    #[test]
    fn abi_param_canonical_record_id_and_name_resolve_to_same_object() {
        let app = AppRef(0);
        let graph = graph_with_table(app, 36, "Customer");
        let index = ResolveIndex::build(&graph);
        let from = test_object_id();

        let id_only = abi_param("Record", false, Some(36), None, SubtypeTag::IdOnly);
        let full = abi_param(
            "Record \"Customer\"",
            false,
            None,
            Some("Customer"),
            SubtypeTag::Full,
        );

        let by_id = abi_param_canonical(&id_only, &from, &graph, &index);
        let by_name = abi_param_canonical(&full, &from, &graph, &index);

        assert!(
            matches!(by_id, Some(CanonicalArgType::Object(_))),
            "an id_only Subtype with a real declared id must resolve to an object identity; got {by_id:?}"
        );
        assert_eq!(
            by_id, by_name,
            "Record 36 and Record \"Customer\" must canonicalize IDENTICALLY when they resolve to the SAME table"
        );
    }

    /// Fixture (h): an unresolvable Subtype (a raw name absent from the
    /// closure; an object-bearing keyword with neither a raw name NOR a raw
    /// id; no outer keyword at all) degrades to untyped — never a guess.
    #[test]
    fn abi_param_canonical_unresolvable_subtype_degrades() {
        let app = AppRef(0);
        let graph = graph_with_table(app, 36, "Customer");
        let index = ResolveIndex::build(&graph);
        let from = test_object_id();

        let ghost = abi_param(
            "Record",
            false,
            None,
            Some("Ghost Table"),
            SubtypeTag::NameQuoted,
        );
        assert_eq!(
            abi_param_canonical(&ghost, &from, &graph, &index),
            None,
            "a raw Subtype name absent from the closure must decline, never guess"
        );

        let empty = abi_param("Record", false, None, None, SubtypeTag::EmptySubtype);
        assert_eq!(
            abi_param_canonical(&empty, &from, &graph, &index),
            None,
            "an object-bearing keyword with neither a raw name nor a raw id has no identity to resolve"
        );

        let blank = abi_param("", false, None, None, SubtypeTag::NoTypeDefinition);
        assert_eq!(
            abi_param_canonical(&blank, &from, &graph, &index),
            None,
            "an empty type_text (no outer keyword at all) must decline"
        );
    }

    /// Fixture (i) — Task 2 review fix, BLOCKING finding: the `already_quoted`
    /// shape (`type_text = 'Record "Customer"'`) with NO accompanying
    /// `Subtype` tuple AT ALL (`subtype_raw_name`/`subtype_id` both `None`) —
    /// per `reconstruct_param_field_type`'s own doc, "the more common real
    /// shape" — must canonicalize via the identity `classify_type_text`
    /// already extracted from `type_text`, never degrade. Before this fix,
    /// `abi_param_canonical` DISCARDED that extracted `table_ref` and
    /// unconditionally required the raw tuple, so this exact (common) shape
    /// ALWAYS degraded to `None` — defeating the feature for the common
    /// Record-typed ABI param.
    #[test]
    fn abi_param_canonical_already_quoted_no_subtype_falls_back_to_text_identity() {
        let app = AppRef(0);
        let graph = graph_with_table(app, 36, "Customer");
        let index = ResolveIndex::build(&graph);
        let from = test_object_id();

        let already_quoted = abi_param(
            "Record \"Customer\"",
            false,
            None,
            None,
            SubtypeTag::AlreadyQuoted,
        );
        assert_eq!(
            abi_param_canonical(&already_quoted, &from, &graph, &index),
            Some(CanonicalArgType::Object(ObjectNodeId {
                app,
                kind: ObjectKind::Table,
                key: ObjKey::Id(36),
            })),
            "an already_quoted Record param with NO Subtype tuple must fall \
             back to the text-extracted identity, not degrade"
        );
    }

    /// Fixture (j) — Task 2 review fix: when BOTH identity sources are
    /// present but resolve to DIFFERENT real objects, the param must degrade
    /// rather than silently prefer one source over the other. No real
    /// `SymbolReference.json` should ever produce this (the two sources are
    /// meant to be redundant), but the cross-validation this fix adds must
    /// fail closed on it regardless.
    #[test]
    fn abi_param_canonical_tuple_vs_text_disagree_degrades() {
        let app = AppRef(0);
        let graph = graph_with_tables(app, &[(36, "Customer"), (37, "Vendor")]);
        let index = ResolveIndex::build(&graph);
        let from = test_object_id();

        let contradictory = abi_param(
            "Record \"Customer\"",
            false,
            None,
            Some("Vendor"),
            SubtypeTag::AlreadyQuoted,
        );
        assert_eq!(
            abi_param_canonical(&contradictory, &from, &graph, &index),
            None,
            "text identity (Customer) and tuple identity (Vendor) resolving \
             to DIFFERENT real objects must degrade the whole param, never \
             arbitrate between the two sources"
        );
    }

    /// Fixture (k) — Task 2 review fix: the already_quoted-no-Subtype Record
    /// param from fixture (i), exercised end-to-end through
    /// `candidate_param_infos_abi` + `pick_candidate` over a real 2-overload
    /// set — proving the completeness fix doesn't just canonicalize in
    /// isolation but actually PARTICIPATES in a confident pick, the concrete
    /// "defeats the feature" scenario the BLOCKING finding named.
    #[test]
    fn candidate_param_infos_abi_already_quoted_record_participates_in_pick() {
        let app = AppRef(0);
        let table_id = ObjectNodeId {
            app,
            kind: ObjectKind::Table,
            key: ObjKey::Id(36),
        };
        let obj_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(60700),
        };
        let mut graph = graph_with_table(app, 36, "Customer");
        let text_overload = abi_routine_node(
            &obj_id,
            "process",
            1,
            111,
            AbiParams::Complete(vec![abi_param(
                "Text",
                false,
                None,
                None,
                SubtypeTag::NoSubtype,
            )]),
        );
        let record_overload = abi_routine_node(
            &obj_id,
            "process",
            1,
            222,
            AbiParams::Complete(vec![abi_param(
                "Record \"Customer\"",
                false,
                None,
                None,
                SubtypeTag::AlreadyQuoted,
            )]),
        );
        graph.routines = vec![text_overload.clone(), record_overload.clone()].into();
        graph.routines.sort_by(|a, b| a.id.cmp(&b.id));
        let index = ResolveIndex::build(&graph);

        let text_params = candidate_param_infos_abi(&text_overload.id, &graph, &index)
            .expect("Text param must canonicalize");
        let record_params = candidate_param_infos_abi(&record_overload.id, &graph, &index).expect(
            "an already_quoted Record param with NO Subtype tuple must still \
             canonicalize via the text-fallback fix -- this is the BLOCKING \
             finding's exact completeness gap",
        );

        let args = vec![ArgDispatchInfo {
            canonical: Some(CanonicalArgType::Object(table_id)),
            exact_text: Some("record customer".into()),
            literal_kind: None,
            var_passable: false,
        }];
        let candidates = vec![text_params, record_params];
        assert_eq!(
            pick_candidate(&args, &candidates),
            Some(1),
            "a Record \"Customer\"-typed arg must pick the Record overload via \
             the already_quoted text-identity fallback, never stay ambiguous"
        );
    }

    /// Fixture (a): two ABI overloads differing only by scalar param TYPE —
    /// `candidate_param_infos_abi` reads each candidate's retained params
    /// correctly, and `pick_candidate` (unchanged, tier-agnostic) picks the
    /// one matching a typed Integer argument.
    #[test]
    fn candidate_param_infos_abi_distinct_scalar_types_pick_correctly() {
        let obj_id = ObjectNodeId {
            app: AppRef(1),
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(60700),
        };
        let text_overload = abi_routine_node(
            &obj_id,
            "getvalue",
            1,
            111,
            AbiParams::Complete(vec![abi_param(
                "Text",
                false,
                None,
                None,
                SubtypeTag::NoSubtype,
            )]),
        );
        let int_overload = abi_routine_node(
            &obj_id,
            "getvalue",
            1,
            222,
            AbiParams::Complete(vec![abi_param(
                "Integer",
                false,
                None,
                None,
                SubtypeTag::NoSubtype,
            )]),
        );
        let graph = abi_object_graph(&obj_id, vec![text_overload.clone(), int_overload.clone()]);
        let index = ResolveIndex::build(&graph);

        let text_params = candidate_param_infos_abi(&text_overload.id, &graph, &index)
            .expect("Complete params must be readable");
        let int_params = candidate_param_infos_abi(&int_overload.id, &graph, &index)
            .expect("Complete params must be readable");

        let args = vec![ArgDispatchInfo {
            canonical: Some(CanonicalArgType::Base("integer".into())),
            exact_text: Some("integer".into()),
            literal_kind: Some(LiteralKind::Integer),
            var_passable: false,
        }];
        let candidates = vec![text_params, int_params];
        assert_eq!(
            pick_candidate(&args, &candidates),
            Some(1),
            "an Integer-typed arg must pick the Integer ABI overload, never the Text one"
        );
    }

    /// Fixture (b): an ABI `var` param eliminates a literal argument — real
    /// `is_var` fidelity, the ByRef-EXACT rule applies to ABI candidates
    /// exactly like source ones.
    #[test]
    fn candidate_param_infos_abi_var_param_eliminates_literal_argument() {
        let obj_id = ObjectNodeId {
            app: AppRef(1),
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(60701),
        };
        let var_overload = abi_routine_node(
            &obj_id,
            "setvalue",
            1,
            333,
            AbiParams::Complete(vec![abi_param(
                "Integer",
                true,
                None,
                None,
                SubtypeTag::NoSubtype,
            )]),
        );
        let graph = abi_object_graph(&obj_id, vec![var_overload.clone()]);
        let index = ResolveIndex::build(&graph);

        let params = candidate_param_infos_abi(&var_overload.id, &graph, &index)
            .expect("Complete params must be readable");
        assert!(
            params[0].by_ref,
            "is_var: true must carry through as by_ref"
        );

        // A literal argument is never var-passable — the sole candidate is
        // eliminated (module doc, C5) even though its canonical TYPE matches.
        let literal_arg = ArgDispatchInfo {
            canonical: Some(CanonicalArgType::Base("integer".into())),
            exact_text: Some("integer".into()),
            literal_kind: Some(LiteralKind::Integer),
            var_passable: false,
        };
        assert_eq!(
            pick_candidate(&[literal_arg], &[params]),
            None,
            "a literal argument can never bind a var ABI parameter — sound elimination, never a pick"
        );
    }

    /// Fixture (c): a collapsed survivor's `abi_params` is
    /// `AbiParams::CollapsedUntrusted` — reading it is impossible BY TYPE
    /// (there is no `Vec<AbiParamRetained>` to read at all), regardless of
    /// how discriminating the ORIGINAL raw params might have looked before
    /// the collapse. `candidate_param_infos_abi` must decline.
    #[test]
    fn candidate_param_infos_abi_declines_collapsed_survivor() {
        let obj_id = ObjectNodeId {
            app: AppRef(1),
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(60702),
        };
        let collapsed = abi_routine_node(&obj_id, "get", 1, 444, AbiParams::CollapsedUntrusted);
        let graph = abi_object_graph(&obj_id, vec![collapsed.clone()]);
        let index = ResolveIndex::build(&graph);

        assert!(
            candidate_param_infos_abi(&collapsed.id, &graph, &index).is_none(),
            "CollapsedUntrusted must decline unconditionally — the enum makes the read impossible"
        );
    }

    /// Fixture (d), unit-level: a `Missing`-metadata ABI candidate declines —
    /// same outcome as `Missing` pairing with `UNKNOWN_ARITY` at real
    /// ingestion, but proven here independent of that pairing (the structural
    /// guard must hold even if a future ingestion path ever let `Missing`
    /// coexist with a real matching arity).
    #[test]
    fn candidate_param_infos_abi_declines_missing_metadata() {
        let obj_id = ObjectNodeId {
            app: AppRef(1),
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(60703),
        };
        let missing = abi_routine_node(&obj_id, "get", 1, 555, AbiParams::Missing);
        let graph = abi_object_graph(&obj_id, vec![missing.clone()]);
        let index = ResolveIndex::build(&graph);

        assert!(
            candidate_param_infos_abi(&missing.id, &graph, &index).is_none(),
            "Missing must decline — no metadata to read"
        );
    }

    /// `rid` not present in `graph.routines` at all (a defensive lookup-miss
    /// path) must also decline, never panic.
    #[test]
    fn candidate_param_infos_abi_declines_on_lookup_miss() {
        let graph = ProgramGraph::default();
        let index = ResolveIndex::build(&graph);
        let rid = RoutineNodeId {
            object: test_object_id(),
            name_lc: "ghost".into(),
            enclosing_member_lc: None,
            params_count: 1,
            sig_fp: 0,
            request_page: false,
        };
        assert!(candidate_param_infos_abi(&rid, &graph, &index).is_none());
    }
}
