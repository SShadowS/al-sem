//! Event attribute parsing primitives — Plan 1B.2 Phase 4b Task 1.
//!
//! Reads `[EventSubscriber(...)]` attribute arguments from the IR, detects
//! publisher routines by attribute name, and reads the
//! `EventSubscriberInstance = Manual` codeunit property.
//!
//! Clean-room: no L3 `event_graph` imports.

use al_syntax::IdentifierFoldExt;
use al_syntax::ir::{AttributeIr, ExprId, ExprKind, Ir, Literal, ObjectDecl, RoutineDecl};
use serde::{Deserialize, Serialize};

use crate::program::str_pool::SharedStr;

// ─────────────────────────────────────────────────────────────────────────────
// Subscriber argument parsing
// ─────────────────────────────────────────────────────────────────────────────

/// Typed result of parsing an `[EventSubscriber(…)]` attribute's positional args.
///
/// All string fields are lowercased and unquoted, but `element_text`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedSubscriberArgs {
    /// Publisher object type, lowercased (e.g. `"codeunit"`).
    pub publisher_object_type: SharedStr,
    /// Publisher object name, unquoted and lowercased. Empty when the attribute
    /// names the publisher by number (`publisher_id`).
    pub publisher_name: SharedStr,
    /// The publisher's object number when the attribute names it that way
    /// (`[EventSubscriber(ObjectType::Codeunit, 50, …)]`; engine-switch S4.3b).
    pub publisher_id: Option<i64>,
    /// Event procedure name, unquoted and lowercased.
    pub event_name: SharedStr,
    /// Optional element filter — `None` when absent or when the arg is an empty
    /// string literal.
    pub element: Option<SharedStr>,
    pub skip_on_missing_license: bool,
    pub skip_on_missing_permission: bool,
    /// The element as the attribute writes it (unquoted, not folded), for
    /// display (`alsem events table`). Never compared: two readings that
    /// spell one field differently are one subscription (`PartialEq` leaves
    /// it out). `None` with `element` (or not readable).
    pub element_text: Option<SharedStr>,
    /// The builds of its declaration that have the attribute (ENG-618, from
    /// [`AttributeIr::conditional`] and [`AttributeIr::guards`]). Decided only
    /// where the subscriber's app has compiled symbols
    /// (`ProgramGraph::compiled_symbols`), in `SubscriberIndex::build`.
    pub builds: SubscriberBuilds,
}

/// The builds in which a declaration has its `[EventSubscriber]` (ENG-618).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SubscriberBuilds {
    /// Every build of the declaration.
    #[default]
    Every,
    /// The builds in which one of these guards holds (`AttributeIr::guards`).
    Guarded(Vec<al_syntax::ir::PreprocSymbols>),
    /// Some builds, which ones not known: read as "may".
    Unknown,
}

impl SubscriberBuilds {
    /// The builds of `attr`.
    pub fn of(attr: &AttributeIr) -> Self {
        match (&attr.guards, attr.conditional) {
            (_, false) => Self::Every,
            (Some(g), true) => Self::Guarded(g.clone()),
            (None, true) => Self::Unknown,
        }
    }
}

impl PartialEq for ParsedSubscriberArgs {
    fn eq(&self, other: &Self) -> bool {
        // `element_text` is display only (its doc).
        let ParsedSubscriberArgs {
            publisher_object_type,
            publisher_name,
            publisher_id,
            event_name,
            element,
            skip_on_missing_license,
            skip_on_missing_permission,
            element_text: _,
            builds,
        } = self;
        *publisher_object_type == other.publisher_object_type
            && *publisher_name == other.publisher_name
            && *publisher_id == other.publisher_id
            && *event_name == other.event_name
            && *element == other.element
            && *skip_on_missing_license == other.skip_on_missing_license
            && *skip_on_missing_permission == other.skip_on_missing_permission
            && *builds == other.builds
    }
}

/// Parse `[EventSubscriber(ObjectType::Codeunit, Codeunit::"Pub", 'OnAfterX',
/// 'Element', SkipLicense, SkipPermission)]` from the IR expression arena.
///
/// Arg mapping:
/// - 0 `QualifiedEnum.value`                      → `publisher_object_type` (lc)
/// - 1 `DatabaseReference` / `Member.member` / …  → `publisher_name` (unquoted, lc)
/// - 2 `Literal::Text`                            → `event_name` (stripped, lc)
/// - 3 `Literal::Text`                            → `element` (`None` if absent/empty)
/// - 4 `Literal::Bool`                            → `skip_on_missing_license` (absent → false)
/// - 5 `Literal::Bool`                            → `skip_on_missing_permission` (absent → false)
///
/// Returns `None` when arg 0/1/2 is missing or of an unrecognised kind
/// ([`ParsedSubscriberArgs::is_unreadable`]).
pub fn parse_event_subscriber_ir(attr: &AttributeIr, ir: &Ir) -> Option<ParsedSubscriberArgs> {
    Some(read_event_subscriber_ir(attr, ir)).filter(|p| !p.is_unreadable())
}

/// [`parse_event_subscriber_ir`] that never drops the attribute: a part it
/// cannot read is left empty ([`ParsedSubscriberArgs::is_unreadable`]), so the
/// parts it can read narrow which events the subscription may be for. An
/// unreadable subscription may be for any event its readable parts allow, so
/// it must never read as "no subscription" (engine limits B2).
pub fn read_event_subscriber_ir(attr: &AttributeIr, ir: &Ir) -> ParsedSubscriberArgs {
    let arg = |i: usize| attr.args.get(i).copied();

    // Arg 0: `ObjectType::Codeunit` → QualifiedEnum { value: "Codeunit" }. A
    // value AL events are not published on (`ObjectType::Foo`) names no kind.
    let publisher_object_type = arg(0)
        .and_then(|id| match &ir.expr(id).kind {
            ExprKind::QualifiedEnum { value, .. } => Some(value.to_ascii_lowercase()),
            _ => None,
        })
        .filter(|t| crate::program::resolve::index::kind_from_object_type_str(t).is_some())
        .unwrap_or_default();

    // Arg 1: `Codeunit::"Pub"` — several IR shapes depending on grammar parse
    // path — or the object number (`50`), which AL also accepts.
    let (publisher_name, publisher_id) = arg(1)
        .and_then(|id| match &ir.expr(id).kind {
            ExprKind::Literal(Literal::Int(n)) => {
                Some((String::new(), Some(n.trim().parse().ok()?)))
            }
            _ => Some((resolve_publisher_name(ir, id)?, None)),
        })
        .unwrap_or_default();

    // Arg 2: the event name, as a text literal (`'OnAfterX'`) or as an
    // identifier (`OnAfterX`, `"On After X"`); AL accepts both, and real code
    // uses both (35 of CDO's 96 subscriptions name the event as an identifier).
    // More than the attribute's six arguments is an expression the grammar did
    // not take as one (`'On' + 'X'` is three items), so the event is unknown.
    let event_name = arg(2)
        .filter(|_| attr.args.len() <= 6)
        .and_then(|id| name_arg_text(ir, id))
        .map(|s| s.fold_identifier())
        .unwrap_or_default();

    // Arg 3 (optional): element filter, in the same two forms — absent or empty
    // → None. On a table's validate event the element says which field's event
    // this is, so one present but not readable is unknown, not "no element":
    // no other event's dispatch reads the element.
    let element = arg(3).and_then(|id| match element_arg_text(ir, id) {
        Some(v) => Some(v.fold_identifier()).filter(|v| !v.is_empty()),
        None if matches!(publisher_object_type.as_str(), "table" | "tableextension")
            && matches!(
                event_name.as_str(),
                "onbeforevalidateevent" | "onaftervalidateevent"
            ) =>
        {
            Some(UNREADABLE_ELEMENT.to_string())
        }
        None => None,
    });
    // The element as written (display only): unquoted, not folded.
    let element_text = element
        .as_deref()
        .filter(|e| *e != UNREADABLE_ELEMENT)
        .and_then(|_| arg(3))
        .and_then(|id| element_arg_text(ir, id));

    // Arg 4 (optional): skip_on_missing_license; absent → false.
    let skip_on_missing_license = attr
        .args
        .get(4)
        .is_some_and(|&id| matches!(&ir.expr(id).kind, ExprKind::Literal(Literal::Bool(true))));

    // Arg 5 (optional): skip_on_missing_permission; absent → false.
    let skip_on_missing_permission = attr
        .args
        .get(5)
        .is_some_and(|&id| matches!(&ir.expr(id).kind, ExprKind::Literal(Literal::Bool(true))));

    ParsedSubscriberArgs {
        publisher_object_type: publisher_object_type.into(),
        publisher_name: publisher_name.into(),
        publisher_id,
        event_name: event_name.into(),
        element: element.map(SharedStr::from),
        skip_on_missing_license,
        skip_on_missing_permission,
        element_text: element_text.map(SharedStr::from),
        builds: SubscriberBuilds::of(attr),
    }
}

impl ParsedSubscriberArgs {
    /// Whether this attribute has a part the engine cannot read: its object
    /// type, publisher or event name is empty, or a table's validate event
    /// names a field in no readable form. Such an entry binds no publisher; it
    /// is a gap for the events its readable parts allow.
    #[must_use]
    pub fn is_unreadable(&self) -> bool {
        self.publisher_object_type.is_empty()
            || (self.publisher_name.is_empty() && self.publisher_id.is_none())
            || self.event_name.is_empty()
            || self.element.as_deref() == Some(UNREADABLE_ELEMENT)
    }

    /// Whether this unreadable subscription may be the readable `other`: every
    /// part it could read agrees with `other`.
    #[must_use]
    pub fn may_be(&self, other: &ParsedSubscriberArgs) -> bool {
        let publisher_known = !self.publisher_name.is_empty() || self.publisher_id.is_some();
        (self.publisher_object_type.is_empty()
            || self.publisher_object_type == other.publisher_object_type)
            && (!publisher_known
                || (self.publisher_id.is_some() && self.publisher_id == other.publisher_id)
                || (!self.publisher_name.is_empty()
                    && self.publisher_name == other.publisher_name)
                // One says a name, the other a number: they may be one object.
                || (self.publisher_id.is_some() != other.publisher_id.is_some()))
            && (self.event_name.is_empty() || self.event_name == other.event_name)
    }
}

/// `ParsedSubscriberArgs::element` of a table validate event whose field the
/// engine could not read. Not a field name: AL names have no control character.
pub const UNREADABLE_ELEMENT: &str = "\u{1}unreadable";

/// The field an element argument names: [`name_arg_text`] with a quoted identifier's `""`
/// read as one `"`, as the validate side reads its field.
fn element_arg_text(ir: &Ir, id: ExprId) -> Option<String> {
    let text = name_arg_text(ir, id)?;
    Some(match &ir.expr(id).kind {
        ExprKind::QuotedIdentifier(_) => crate::program::body::scope::unescape_al_identifier(&text),
        _ => text,
    })
}

/// The text of an event-name or element argument, unquoted: a text literal
/// (`'OnAfterX'`, `@'OnAfterX'`; its `''` is one `'`, ENG-592) or an identifier
/// (`OnAfterX` / `"On After X"`).
/// `""` of a quoted identifier stays, as it does in a publisher's routine name.
fn name_arg_text(ir: &Ir, id: ExprId) -> Option<String> {
    match &ir.expr(id).kind {
        ExprKind::Literal(Literal::Text(s)) => {
            let s = s.trim();
            Some(strip_al_string(s.strip_prefix('@').unwrap_or(s)).replace("''", "'"))
        }
        ExprKind::Identifier(s) | ExprKind::QuotedIdentifier(s) => {
            Some(strip_al_string(s).to_string())
        }
        _ => None,
    }
}

/// Resolve arg 1 of an `[EventSubscriber]` attribute to the publisher object
/// name (unquoted, lowercased).
///
/// Handles:
/// - `DatabaseReference("Codeunit::\"Pub\"")` — split on `::`, strip quotes on RHS
/// - `Member { member: "\"Pub\"", .. }`        — strip quotes from member text
/// - `QualifiedEnum { value, .. }`              — already unquoted by `ident_text`
fn resolve_publisher_name(ir: &Ir, id: ExprId) -> Option<String> {
    match &ir.expr(id).kind {
        ExprKind::DatabaseReference(t) => {
            let name_part = match t.split_once("::") {
                Some((_, n)) => n,
                None => t.as_str(),
            };
            Some(strip_al_string(name_part).fold_identifier())
        }
        ExprKind::Member { member, .. } => Some(strip_al_string(member).fold_identifier()),
        ExprKind::QualifiedEnum { value, .. } => Some(value.fold_identifier()),
        // A bare identifier (no `Codeunit::`) names no object the way AL
        // writes one, so it is read as unreadable, not as an object name.
        _ => None,
    }
}

/// Strip exactly ONE layer of surrounding single or double quotes from a raw AL
/// string / identifier token.  Returns the inner slice (already trimmed).
fn strip_al_string(s: &str) -> &str {
    let s = s.trim();
    if s.len() >= 2 {
        let b = s.as_bytes();
        let first = b[0];
        let last = b[s.len() - 1];
        if (first == b'\'' && last == b'\'') || (first == b'"' && last == b'"') {
            return &s[1..s.len() - 1];
        }
    }
    s
}

// ─────────────────────────────────────────────────────────────────────────────
// Publisher kind detection
// ─────────────────────────────────────────────────────────────────────────────

/// The event-publisher kind encoded by a routine's attribute.
#[derive(Debug, PartialEq, Eq, Clone, Copy, Serialize, Deserialize)]
pub enum PublisherKind {
    Integration,
    Business,
    Internal,
    /// A platform-generated table event (`OnAfter*Event` / `OnBefore*Event` +
    /// field validate) with NO publisher routine in source. Carried by a
    /// SYNTHETIC publisher routine injected on the table so that subscribers to
    /// the platform's implicit DB-trigger / validate events (a large class of
    /// real integration wiring) resolve instead of orphaning. See
    /// [`is_platform_table_event`] and `build::inject_platform_event_publishers`.
    Platform,
}

/// True when `name_lc` is a platform-generated TABLE event that AL raises
/// implicitly on a DB operation (insert/modify/delete/rename) or a field
/// validate. These have NO publisher routine in source — a `[EventSubscriber(
/// ObjectType::Table, Database::X, 'OnAfterDeleteEvent', …)]` targeting one binds
/// to a synthetic [`PublisherKind::Platform`] publisher on the table.
pub fn is_platform_table_event(name_lc: &str) -> bool {
    matches!(
        name_lc,
        "onbeforeinsertevent"
            | "onafterinsertevent"
            | "onbeforemodifyevent"
            | "onaftermodifyevent"
            | "onbeforedeleteevent"
            | "onafterdeleteevent"
            | "onbeforerenameevent"
            | "onafterrenameevent"
            | "onbeforevalidateevent"
            | "onaftervalidateevent"
    )
}

/// True when `name_lc` is a platform-generated PAGE event that AL raises
/// implicitly (page lifecycle, record navigation, page-level record CRUD, field
/// validate, or action). These have NO publisher routine in source — a
/// `[EventSubscriber(ObjectType::Page, Page::X, 'OnOpenPageEvent'/
/// 'OnModifyRecordEvent'/'OnAfterValidateEvent'/'OnAfterActionEvent'/…)]` binds
/// to a synthetic [`PublisherKind::Platform`] publisher on the page.
pub fn is_platform_page_event(name_lc: &str) -> bool {
    matches!(
        name_lc,
        "onopenpageevent"
            | "onclosepageevent"
            | "onqueryclosepageevent"
            | "onaftergetrecordevent"
            | "onaftergetcurrrecordevent"
            | "onnewrecordevent"
            | "oninsertrecordevent"
            | "onmodifyrecordevent"
            | "ondeleterecordevent"
            | "onbeforevalidateevent"
            | "onaftervalidateevent"
            | "onbeforeactionevent"
            | "onafteractionevent"
    )
}

/// Canonical PascalCase display name for a platform table/page event; `name_lc`
/// must satisfy [`is_platform_table_event`] or [`is_platform_page_event`]. Falls
/// back to a generic label otherwise.
pub fn platform_event_display_name(name_lc: &str) -> &'static str {
    match name_lc {
        // Table DB triggers.
        "onbeforeinsertevent" => "OnBeforeInsertEvent",
        "onafterinsertevent" => "OnAfterInsertEvent",
        "onbeforemodifyevent" => "OnBeforeModifyEvent",
        "onaftermodifyevent" => "OnAfterModifyEvent",
        "onbeforedeleteevent" => "OnBeforeDeleteEvent",
        "onafterdeleteevent" => "OnAfterDeleteEvent",
        "onbeforerenameevent" => "OnBeforeRenameEvent",
        "onafterrenameevent" => "OnAfterRenameEvent",
        // Shared table/page field validate.
        "onbeforevalidateevent" => "OnBeforeValidateEvent",
        "onaftervalidateevent" => "OnAfterValidateEvent",
        // Page lifecycle / record / action.
        "onopenpageevent" => "OnOpenPageEvent",
        "onclosepageevent" => "OnClosePageEvent",
        "onqueryclosepageevent" => "OnQueryClosePageEvent",
        "onaftergetrecordevent" => "OnAfterGetRecordEvent",
        "onaftergetcurrrecordevent" => "OnAfterGetCurrRecordEvent",
        "onnewrecordevent" => "OnNewRecordEvent",
        "oninsertrecordevent" => "OnInsertRecordEvent",
        "onmodifyrecordevent" => "OnModifyRecordEvent",
        "ondeleterecordevent" => "OnDeleteRecordEvent",
        "onbeforeactionevent" => "OnBeforeActionEvent",
        "onafteractionevent" => "OnAfterActionEvent",
        _ => "PlatformEvent",
    }
}

/// Classify a routine as an event publisher from its lowercased `attributes`
/// list.  Returns the first matching kind; `None` when the routine carries no
/// publisher attribute.
pub fn is_event_publisher(decl: &RoutineDecl) -> Option<PublisherKind> {
    for attr in &decl.attributes {
        match attr.as_str() {
            "integrationevent" => return Some(PublisherKind::Integration),
            "businessevent" => return Some(PublisherKind::Business),
            "internalevent" => return Some(PublisherKind::Internal),
            _ => {}
        }
    }
    None
}

// ─────────────────────────────────────────────────────────────────────────────
// IncludeSender — Task 1 (applicability-checker fix, round-2 grounding)
// ─────────────────────────────────────────────────────────────────────────────

/// Read `IncludeSender` — the FIRST positional arg of a publisher routine's
/// `[IntegrationEvent]` / `[BusinessEvent]` / `[InternalEvent]` attribute —
/// from its raw IR. Verified against Microsoft Learn (2026-07-02): all three
/// attributes carry `IncludeSender` at argument index 0:
/// `[IntegrationEvent(IncludeSender: Boolean, GlobalVarAccess: Boolean [,
/// Isolated: Boolean])]`, `[BusinessEvent(IncludeSender: Boolean [, Isolated:
/// Boolean])]`, `[InternalEvent(IncludeSender: Boolean [, Isolated:
/// Boolean])]`. When `true`, the compiler prepends an implicit `Sender`
/// parameter that subscriber signatures may (but need not) capture — see
/// [`subscriber_arity_bound`] for the tolerance rule this feeds.
///
/// A routine can carry several READINGS of its publisher attribute (one per
/// `#if` build arm, #104). Each reading contributes its own arg-0 value and
/// the result is their [`union_include_sender`].
///
/// Returns `None` (tri-state UNKNOWN) when the routine has no publisher
/// attribute, or when no reading is `true` and at least one reading's first
/// arg is absent or not a boolean literal — defensive fail-closed, since
/// [`subscriber_arity_bound`] treats `None` identically to `Some(false)` (no
/// `+1` tolerance without positive
/// evidence). In practice a real publisher attribute always carries a
/// literal boolean here: source-tier because the attribute is parsed
/// directly from the call site's own text (this function); ABI-tier per
/// `abi_ingest::abi_publisher_include_sender`'s doc (a 13,581-entry probe of
/// a real Microsoft Base Application `SymbolReference.json` found 100%
/// coverage — every publisher attribute's `arg[0]` was present and
/// parseable, zero `None`s).
pub fn publisher_include_sender(decl: &RoutineDecl, ir: &Ir) -> Option<bool> {
    union_include_sender(
        decl.attributes_parsed
            .iter()
            .filter(|a| {
                matches!(
                    a.name.to_ascii_lowercase().as_str(),
                    "integrationevent" | "businessevent" | "internalevent"
                )
            })
            .map(|a| match a.args.first().map(|&id| &ir.expr(id).kind) {
                Some(ExprKind::Literal(Literal::Bool(b))) => Some(*b),
                _ => None,
            }),
    )
}

/// Read `Isolated` from a publisher routine's raw IR: argument 2 of
/// `[IntegrationEvent(IncludeSender, GlobalVarAccess, Isolated)]`, argument 1
/// of `[BusinessEvent(IncludeSender, Isolated)]` and
/// `[InternalEvent(IncludeSender, Isolated)]` (Microsoft Learn, "Isolated
/// events in AL"). The same rule as `model::events::parse_isolated`, which
/// reads the model's attribute form: isolated when ANY reading (#104) passes
/// `true`, or passes something that is not a boolean literal (conservative:
/// a non-literal could be `true`); not isolated when every reading is absent
/// or a literal `false`, and for a routine with no publisher attribute.
#[must_use]
pub fn publisher_isolated(decl: &RoutineDecl, ir: &Ir) -> bool {
    decl.attributes_parsed.iter().any(|a| {
        let index = match a.name.to_ascii_lowercase().as_str() {
            "integrationevent" => 2,
            "businessevent" | "internalevent" => 1,
            _ => return false,
        };
        match a.args.get(index).map(|&id| &ir.expr(id).kind) {
            Some(ExprKind::Literal(Literal::Bool(b))) => *b,
            Some(_) => true,
            None => false,
        }
    })
}

/// The ONE rule for combining several `IncludeSender` readings of one
/// publisher (per-build attribute readings, #104; `#if`-duplicate publisher
/// arms, #103): `Some(true)` when ANY reading is `true` (some build passes
/// the Sender, so a Sender-capturing subscriber is valid); `Some(false)` when
/// there is at least one reading and every one is `false`; otherwise (no
/// reading, or an unreadable one and none `true`) `None`.
pub fn union_include_sender(readings: impl IntoIterator<Item = Option<bool>>) -> Option<bool> {
    let (mut any, mut all_false) = (false, true);
    for r in readings {
        match r {
            Some(true) => return Some(true),
            Some(false) => {}
            None => all_false = false,
        }
        any = true;
    }
    (any && all_false).then_some(false)
}

/// The Sender-tolerant subscriber arity bound for a publisher: the
/// publisher's own explicit arity, plus exactly ONE additional parameter —
/// but ONLY when the publisher's `include_sender == Some(true)`. A blanket
/// `+1` regardless of `IncludeSender` is SYNCHRONIZED WRONGNESS: the extra
/// parameter is illegal AL unless the publisher attribute actually declares
/// it. `include_sender == None` (unknown) and `Some(false)` both yield NO
/// tolerance — fail-closed, no `+1` without positive evidence.
///
/// SINGLE SOURCE OF TRUTH for this bound — consumed by BOTH
/// `ResolveIndex::build`'s subscriber-candidate wiring
/// (`crate::program::resolve::index`) and `verify_event_subscriber_route`'s
/// independent re-check (`crate::program::resolve::differential`). Any
/// future change to the tolerance rule belongs HERE, not duplicated at
/// either call site — the two must never drift (Task 1).
///
/// Residual (round-2 addendum): this is an ARITY bound only — the Sender
/// parameter's declared TYPE is not cross-checked against the publisher's
/// own object type.
pub fn subscriber_arity_bound(
    publisher_params_count: usize,
    include_sender: Option<bool>,
) -> usize {
    // `publisher_params_count` can be `UNKNOWN_ARITY` (`usize::MAX`, the ABI
    // sentinel for a dep routine whose `Parameters` array was absent — see
    // `abi_ingest::UNKNOWN_ARITY`'s doc): saturate instead of overflowing
    // (debug: panic; release: wrap to 0, admitting every subscriber). The
    // bound stays "never arity-matches a real call" either way, which is
    // that sentinel's whole contract.
    publisher_params_count.saturating_add(usize::from(include_sender == Some(true)))
}

// ─────────────────────────────────────────────────────────────────────────────
// EventSubscriberInstance property
// ─────────────────────────────────────────────────────────────────────────────

/// Returns `true` when the object's `EventSubscriberInstance` property is set
/// to `Manual` (case-insensitive).  Accepts both the bare form (`Manual`) and
/// the qualified enum form (`EventSubscriberInstance::Manual`).
pub fn read_event_subscriber_instance(obj: &ObjectDecl) -> bool {
    obj.properties.iter().any(|p| {
        if p.name != "eventsubscriberinstance" {
            return false;
        }
        // Strip an optional `Enum::` qualifier from the raw value text.
        let v = match p.value.rfind("::") {
            Some(i) => &p.value[i + 2..],
            None => p.value.as_str(),
        };
        v.trim().eq_ignore_ascii_case("manual")
    })
}

// ─────────────────────────────────────────────────────────────────────────────
// Tests
// ─────────────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    // All tests parse real AL source via `al_syntax::parse` to build a genuine IR
    // rather than constructing arena nodes by hand.  This validates the full
    // lowerer → IR → event-parser pipeline.

    // ── parse_event_subscriber_ir ─────────────────────────────────────────────

    #[test]
    fn full_six_args_empty_element_license_true() {
        let src = r#"codeunit 50100 Sub
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Pub", 'OnAfterX', '', true, false)]
    local procedure OnAfterX()
    begin
    end;
}"#;
        let af = al_syntax::parse(src);
        let attr = &af.objects[0].routines[0].attributes_parsed[0];
        assert_eq!(
            parse_event_subscriber_ir(attr, &af.ir),
            Some(ParsedSubscriberArgs {
                publisher_object_type: "codeunit".into(),
                publisher_name: "pub".into(),
                publisher_id: None,
                event_name: "onafterx".into(),
                element: None,
                skip_on_missing_license: true,
                skip_on_missing_permission: false,
                element_text: None,
                builds: SubscriberBuilds::Every,
            })
        );
    }

    #[test]
    fn element_present_is_returned() {
        let src = r#"codeunit 50101 Sub
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Pub", 'OnAfterX', 'MyElement', false, false)]
    local procedure OnAfterX()
    begin
    end;
}"#;
        let af = al_syntax::parse(src);
        let attr = &af.objects[0].routines[0].attributes_parsed[0];
        let result = parse_event_subscriber_ir(attr, &af.ir).expect("should parse");
        assert_eq!(result.element, Some("myelement".into()));
        // ENG-167: the display copy keeps the attribute's spelling.
        assert_eq!(result.element_text, Some("MyElement".into()));
    }

    /// ENG-167: `element_text` is display only. Two readings that spell one
    /// field differently are one subscription (the `#if` readings merge on
    /// equality).
    ///
    /// DISCRIMINATION (2026-11-25): comparing `element_text` in `PartialEq`
    /// fails it.
    #[test]
    fn element_text_is_not_compared() {
        let a = ParsedSubscriberArgs {
            publisher_object_type: "table".into(),
            publisher_name: "t".into(),
            publisher_id: None,
            event_name: "onaftervalidateevent".into(),
            element: Some("no.".into()),
            skip_on_missing_license: false,
            skip_on_missing_permission: false,
            element_text: Some("No.".into()),
            builds: SubscriberBuilds::Every,
        };
        let b = ParsedSubscriberArgs {
            element_text: Some("NO.".into()),
            ..a.clone()
        };
        assert_eq!(a, b);
        let c = ParsedSubscriberArgs {
            element: Some("name".into()),
            ..a.clone()
        };
        assert_ne!(a, c, "the folded element is still compared");
    }

    #[test]
    fn missing_optional_args_default_to_false() {
        // Only 4 args: element present, args 4+5 absent → both false.
        let src = r#"codeunit 50102 Sub
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Pub", 'OnAfterX', '')]
    local procedure OnAfterX()
    begin
    end;
}"#;
        let af = al_syntax::parse(src);
        let attr = &af.objects[0].routines[0].attributes_parsed[0];
        let result = parse_event_subscriber_ir(attr, &af.ir).expect("should parse");
        assert!(!result.skip_on_missing_license, "absent arg 4 → false");
        assert!(!result.skip_on_missing_permission, "absent arg 5 → false");
    }

    // Engine-switch S4.3a: AL also accepts the event name and the element as
    // identifiers (real CDO shapes: `OnOpenPageEvent`, and
    // `OnAfterValidateEvent, EnabledFeature`). Neither engine read them before.
    #[test]
    fn identifier_event_name_and_element_parse() {
        let src = r#"codeunit 50106 Sub
{
    [EventSubscriber(ObjectType::Page, Page::"Pub Page", OnAfterValidateEvent, EnabledFeature, true, true)]
    local procedure A()
    begin
    end;

    [EventSubscriber(ObjectType::Page, Page::"Pub Page", OnOpenPageEvent, '', true, true)]
    local procedure B()
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Pub", "On After X", "My Field", false, false)]
    local procedure C()
    begin
    end;
}"#;
        let af = al_syntax::parse(src);
        let got: Vec<(String, Option<String>)> = af.objects[0]
            .routines
            .iter()
            .map(|r| {
                let a = parse_event_subscriber_ir(&r.attributes_parsed[0], &af.ir)
                    .expect("identifier forms parse");
                (a.event_name.to_string(), a.element.map(String::from))
            })
            .collect();
        assert_eq!(
            got,
            vec![
                (
                    "onaftervalidateevent".to_string(),
                    Some("enabledfeature".to_string())
                ),
                ("onopenpageevent".to_string(), None),
                ("on after x".to_string(), Some("my field".to_string())),
            ]
        );
    }

    // Engine-switch S4.3b: AL also accepts the publisher's object number (4 % of
    // the pinned baseline's subscriptions, e.g. `ObjectType::Codeunit, 80`).
    #[test]
    fn numeric_publisher_parses_to_an_id() {
        let src = r#"codeunit 50107 Sub
{
    [EventSubscriber(ObjectType::Codeunit, 80, 'OnAfterX', '', false, false)]
    local procedure A()
    begin
    end;
}"#;
        let af = al_syntax::parse(src);
        let a = parse_event_subscriber_ir(&af.objects[0].routines[0].attributes_parsed[0], &af.ir)
            .expect("numeric publisher parses");
        assert_eq!((a.publisher_name.as_str(), a.publisher_id), ("", Some(80)));
    }

    #[test]
    fn malformed_too_few_args_returns_none() {
        let src = r#"codeunit 50103 Sub
{
    [EventSubscriber(ObjectType::Codeunit)]
    local procedure OnAfterX()
    begin
    end;
}"#;
        let af = al_syntax::parse(src);
        let attr = &af.objects[0].routines[0].attributes_parsed[0];
        assert_eq!(parse_event_subscriber_ir(attr, &af.ir), None);
    }

    /// An `[EventSubscriber]` cut by `#if` through its brackets (grammar 3752d75d,
    /// `preproc_split_attribute`) reaches the IR as the first arm's attribute, marked
    /// `conditional` (only some builds have it). Its arm is read under the routine's
    /// own guard, not the app's build, so its builds are not known: the subscription
    /// carries `SubscriberBuilds::Unknown` (ENG-618; GRM-06 pinned it as every
    /// build's). The other arm's publisher is not read (ENG-621).
    ///
    /// DISCRIMINATION: `|| split` dropped from `lower_routine`'s selection -> the
    /// attribute is not conditional (GRM-06); `SubscriberBuilds::of` reading every
    /// attribute as `Every` -> the last assertion fails (ENG-618).
    #[test]
    fn a_split_subscriber_attribute_reads_as_some_builds() {
        let src = "codeunit 50106 Sub\n{\n#if OLD\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"PubA\",\n#else\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"PubB\",\n#endif\n        'OnAfterX', '', false, false)]\n    local procedure OnAfterX()\n    begin\n    end;\n}\n";
        let af = al_syntax::parse(src);
        let attrs = &af.objects[0].routines[0].attributes_parsed;
        assert_eq!(attrs.len(), 1, "one attribute: the arm the build takes");
        assert!(attrs[0].conditional, "the IR says only some builds have it");
        let parsed = parse_event_subscriber_ir(&attrs[0], &af.ir).expect("the arm parses");
        assert_eq!(parsed.publisher_name, "puba");
        assert_eq!(parsed.event_name, "onafterx");
        assert_eq!(parsed.builds, SubscriberBuilds::Unknown);
    }

    /// ENG-618: an `[EventSubscriber]` in a `#if` arm its procedure is not in (the
    /// shape of the four CDO/DO dependency hits) carries the arm's guard, so the
    /// app's compiled symbols can decide it.
    ///
    /// DISCRIMINATION (2026-12-14, each red, then green on revert): a new
    /// attribute's origin not taken from its arm (`collect_routines`,
    /// `Some(vec![Vec::new()])`) -> `Guarded([[]])` at the first row. The other
    /// rows name their own.
    #[test]
    fn a_subscriber_attribute_in_an_arm_carries_the_arms_guard() {
        let src = "codeunit 50107 Sub\n{\n#if SYM\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Pub\", 'OnAfterX', '', false, false)]\n#endif\n    local procedure OnAfterX()\n    begin\n    end;\n}\n";
        let af = al_syntax::parse(src);
        let attrs = &af.objects[0].routines[0].attributes_parsed;
        assert_eq!(attrs.len(), 1);
        assert!(attrs[0].conditional);
        let parsed = parse_event_subscriber_ir(&attrs[0], &af.ir).expect("parses");
        assert_eq!(
            parsed.builds,
            SubscriberBuilds::Guarded(vec![vec![("SYM".to_string(), true)]])
        );
        // An unguarded one is in every build.
        let src = src.replace("#if SYM\n", "").replace("#endif\n", "");
        let af = al_syntax::parse(&src);
        let attr = &af.objects[0].routines[0].attributes_parsed[0];
        assert!(!attr.conditional);
        let parsed = parse_event_subscriber_ir(attr, &af.ir).expect("parses");
        assert_eq!(parsed.builds, SubscriberBuilds::Every);
        // An `#if` among the arguments: the reading taken (the `Y` arm) is in the
        // `Y` builds only. DISCRIMINATION: not joining a reading's origins with its
        // argument arms (`lower_routine`'s fold) -> `Guarded([[]])`, every build.
        let src = "codeunit 50107 Sub\n{\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Pub\",\n#if Y\n    'OnAfterX',\n#else\n    'OnAfterZ',\n#endif\n    '', false, false)]\n    local procedure OnAfterX()\n    begin\n    end;\n}\n";
        let af = al_syntax::parse(src);
        let attr = &af.objects[0].routines[0].attributes_parsed[0];
        let parsed = parse_event_subscriber_ir(attr, &af.ir).expect("parses");
        assert_eq!(parsed.event_name, "onafterx");
        assert_eq!(
            parsed.builds,
            SubscriberBuilds::Guarded(vec![vec![("Y".to_string(), true)]])
        );
        // An attribute of an `#if A` arm that goes on into the `#if B` arm of
        // its procedure: the builds of both. DISCRIMINATION: `admit` keeping
        // `e.origins` -> `[[A]]`, which a build without `B` would read as holding.
        let src = "codeunit 50107 Sub\n{\n#if A\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Pub\", 'OnAfterX', '', false, false)]\n#endif\n#if B\n    local procedure OnAfterX()\n    begin\n    end;\n#endif\n}\n";
        let af = al_syntax::parse(src);
        let attr = &af.objects[0].routines[0].attributes_parsed[0];
        assert!(attr.conditional);
        let parsed = parse_event_subscriber_ir(attr, &af.ir).expect("parses");
        assert_eq!(
            parsed.builds,
            SubscriberBuilds::Guarded(vec![vec![("A".to_string(), true), ("B".to_string(), true)]])
        );
    }

    #[test]
    fn two_event_subscriber_attributes_both_parsed() {
        let src = r#"codeunit 50104 Sub
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Pub1", 'OnAfterX', '', false, false)]
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Pub2", 'OnAfterY', '', false, false)]
    local procedure MultiSub()
    begin
    end;
}"#;
        let af = al_syntax::parse(src);
        let attrs = &af.objects[0].routines[0].attributes_parsed;
        assert_eq!(
            attrs.len(),
            2,
            "both EventSubscriber attrs attached to the routine"
        );
        let r1 = parse_event_subscriber_ir(&attrs[0], &af.ir).expect("first attr parses");
        let r2 = parse_event_subscriber_ir(&attrs[1], &af.ir).expect("second attr parses");
        assert_eq!(r1.publisher_name, "pub1");
        assert_eq!(r1.event_name, "onafterx");
        assert_eq!(r2.publisher_name, "pub2");
        assert_eq!(r2.event_name, "onaftery");
    }

    // Task T1.4 (deep-review-t1-4), H-8: a comment interleaved between
    // `[EventSubscriber(...)]` args is a legal named child (a `comment`/
    // `multiline_comment` can appear almost anywhere) — pre-fix, `lower_routine`
    // pushed it into `AttributeIr.args` as a positional slot, shifting every
    // later arg (event name / element / skip flags) by one and silently
    // unregistering the WHOLE subscriber (`parse_event_subscriber_ir` rejects
    // an arg-0/1/2 kind mismatch). The fix lives entirely in `al-syntax`
    // (`structural_children`, applied to the attribute-arg lowering loop) — this
    // engine-side test proves the whole `al_syntax::parse` → `attributes_parsed`
    // → `parse_event_subscriber_ir` pipeline still resolves the subscriber
    // correctly with the comment present.
    #[test]
    fn comment_between_attribute_args_does_not_shift_positional_parsing() {
        let src = r#"codeunit 50105 Sub
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Pub", 'OnAfterX', /* comment */ '', false, false)]
    local procedure OnAfterX()
    begin
    end;
}"#;
        let af = al_syntax::parse(src);
        let attr = &af.objects[0].routines[0].attributes_parsed[0];
        assert_eq!(
            parse_event_subscriber_ir(attr, &af.ir),
            Some(ParsedSubscriberArgs {
                publisher_object_type: "codeunit".into(),
                publisher_name: "pub".into(),
                publisher_id: None,
                event_name: "onafterx".into(),
                element: None,
                skip_on_missing_license: false,
                skip_on_missing_permission: false,
                element_text: None,
                builds: SubscriberBuilds::Every,
            }),
            "the subscriber must still be registered despite the inline comment"
        );
    }

    // ── is_event_publisher ────────────────────────────────────────────────────

    #[test]
    fn integration_event_attribute_detected() {
        let src = r#"codeunit 50200 Pub
{
    [IntegrationEvent(false, false)]
    procedure OnAfterX()
    begin
    end;
}"#;
        let af = al_syntax::parse(src);
        let r = &af.objects[0].routines[0];
        assert_eq!(is_event_publisher(r), Some(PublisherKind::Integration));
    }

    #[test]
    fn business_event_attribute_detected() {
        let src = r#"codeunit 50201 Pub
{
    [BusinessEvent(false)]
    procedure OnAfterX()
    begin
    end;
}"#;
        let af = al_syntax::parse(src);
        let r = &af.objects[0].routines[0];
        assert_eq!(is_event_publisher(r), Some(PublisherKind::Business));
    }

    #[test]
    fn no_publisher_attribute_returns_none() {
        let src = r#"codeunit 50202 Plain
{
    procedure Plain()
    begin
    end;
}"#;
        let af = al_syntax::parse(src);
        let r = &af.objects[0].routines[0];
        assert_eq!(is_event_publisher(r), None);
    }

    // ── publisher_include_sender ─────────────────────────────────────────────

    #[test]
    fn include_sender_true_on_integration_event() {
        let src = r#"codeunit 50210 Pub
{
    [IntegrationEvent(true, false)]
    procedure OnAfterX()
    begin
    end;
}"#;
        let af = al_syntax::parse(src);
        let r = &af.objects[0].routines[0];
        assert_eq!(publisher_include_sender(r, &af.ir), Some(true));
    }

    #[test]
    fn include_sender_false_on_integration_event() {
        let src = r#"codeunit 50211 Pub
{
    [IntegrationEvent(false, false)]
    procedure OnAfterX()
    begin
    end;
}"#;
        let af = al_syntax::parse(src);
        let r = &af.objects[0].routines[0];
        assert_eq!(publisher_include_sender(r, &af.ir), Some(false));
    }

    #[test]
    fn include_sender_true_on_business_event() {
        let src = r#"codeunit 50212 Pub
{
    [BusinessEvent(true)]
    procedure OnAfterX()
    begin
    end;
}"#;
        let af = al_syntax::parse(src);
        let r = &af.objects[0].routines[0];
        assert_eq!(publisher_include_sender(r, &af.ir), Some(true));
    }

    #[test]
    fn include_sender_true_on_internal_event() {
        let src = r#"codeunit 50213 Pub
{
    [InternalEvent(true)]
    procedure OnAfterX()
    begin
    end;
}"#;
        let af = al_syntax::parse(src);
        let r = &af.objects[0].routines[0];
        assert_eq!(publisher_include_sender(r, &af.ir), Some(true));
    }

    #[test]
    fn include_sender_none_when_no_publisher_attribute() {
        let src = r#"codeunit 50214 Plain
{
    procedure Plain()
    begin
    end;
}"#;
        let af = al_syntax::parse(src);
        let r = &af.objects[0].routines[0];
        assert_eq!(publisher_include_sender(r, &af.ir), None);
    }

    /// `publisher_include_sender` of one routine carrying the attributes
    /// `attrs` (each one READING of the publisher attribute, #104).
    fn include_sender_of_readings(attrs: &str) -> Option<bool> {
        let src = format!(
            "codeunit 50215 Pub\n{{\n    {attrs}\n    procedure OnAfterX()\n    begin\n    end;\n}}"
        );
        let af = al_syntax::parse(&src);
        let r = &af.objects[0].routines[0];
        publisher_include_sender(r, &af.ir)
    }

    /// A4 (#104): `IncludeSender` over several readings, hand-stated as
    /// separate attributes. `Some(true)` if ANY reading is `true` (some build
    /// passes the Sender); `Some(false)` only when every reading is `false`;
    /// otherwise (an unreadable reading and no `true`) `None`.
    #[test]
    fn include_sender_is_the_union_of_every_reading() {
        let rows = [
            // (readings, want)
            (
                "[IntegrationEvent(false, false)] [IntegrationEvent(true, false)]",
                Some(true),
            ),
            (
                "[IntegrationEvent(true, false)] [IntegrationEvent(false, false)]",
                Some(true),
            ),
            (
                "[IntegrationEvent(false, false)] [IntegrationEvent(false, false)]",
                Some(false),
            ),
            (
                "[IntegrationEvent(false, false)] [IntegrationEvent(Foo, false)]",
                None,
            ),
            (
                "[IntegrationEvent(Foo, false)] [IntegrationEvent(true, false)]",
                Some(true),
            ),
            ("[BusinessEvent(false)] [BusinessEvent(true)]", Some(true)),
            ("[InternalEvent(false)] [InternalEvent(true)]", Some(true)),
            ("[BusinessEvent(false)] [BusinessEvent(false)]", Some(false)),
        ];
        let got: Vec<(&str, Option<bool>)> = rows
            .iter()
            .map(|(attrs, _)| (*attrs, include_sender_of_readings(attrs)))
            .collect();
        let want: Vec<(&str, Option<bool>)> = rows.iter().map(|(a, w)| (*a, *w)).collect();
        assert_eq!(got, want);
    }

    /// A4 (#104): the truth table of `union_include_sender` itself, over
    /// hand-stated reading lists (order-sensitive rows included).
    #[test]
    fn union_include_sender_truth_table() {
        let (t, f, u) = (Some(true), Some(false), None);
        let rows: [(&[Option<bool>], Option<bool>); 10] = [
            (&[u, t], t),
            (&[t, u], t),
            (&[], None),
            (&[t], t),
            (&[f], f),
            (&[u], None),
            (&[f, f], f),
            (&[f, t], t),
            (&[f, u], None),
            (&[u, f], None),
        ];
        let got: Vec<_> = rows
            .iter()
            .map(|(r, _)| (*r, union_include_sender(r.iter().copied())))
            .collect();
        let want: Vec<_> = rows.iter().map(|(r, w)| (*r, *w)).collect();
        assert_eq!(got, want);
    }

    // ── subscriber_arity_bound ───────────────────────────────────────────────

    #[test]
    fn arity_bound_adds_one_when_include_sender_true() {
        assert_eq!(subscriber_arity_bound(0, Some(true)), 1);
        assert_eq!(subscriber_arity_bound(3, Some(true)), 4);
    }

    #[test]
    fn arity_bound_no_tolerance_when_include_sender_false() {
        assert_eq!(subscriber_arity_bound(0, Some(false)), 0);
        assert_eq!(subscriber_arity_bound(3, Some(false)), 3);
    }

    #[test]
    fn arity_bound_no_tolerance_when_include_sender_unknown() {
        assert_eq!(subscriber_arity_bound(0, None), 0);
        assert_eq!(subscriber_arity_bound(3, None), 3);
    }

    /// `UNKNOWN_ARITY` (`usize::MAX`, the ABI sentinel for a dep routine whose
    /// `Parameters` array was absent) saturates, never wraps: wrapped to 0 the
    /// bound would admit EVERY subscriber. The bound stays "never
    /// arity-matches a real call" either way, which is the sentinel's
    /// contract (`abi_ingest::UNKNOWN_ARITY`).
    #[test]
    fn arity_bound_saturates_on_unknown_arity_sentinel() {
        assert_eq!(subscriber_arity_bound(usize::MAX, Some(true)), usize::MAX);
        assert_eq!(subscriber_arity_bound(usize::MAX, None), usize::MAX);
    }

    // ── read_event_subscriber_instance ───────────────────────────────────────

    #[test]
    fn event_subscriber_instance_manual_true() {
        let src = r#"codeunit 50300 Sub
{
    EventSubscriberInstance = Manual;

    procedure OnAfterX()
    begin
    end;
}"#;
        let af = al_syntax::parse(src);
        assert!(
            read_event_subscriber_instance(&af.objects[0]),
            "Manual → true"
        );
    }

    #[test]
    fn event_subscriber_instance_absent_false() {
        let src = r#"codeunit 50301 Plain
{
    procedure Plain()
    begin
    end;
}"#;
        let af = al_syntax::parse(src);
        assert!(
            !read_event_subscriber_instance(&af.objects[0]),
            "absent → false"
        );
    }
}
