//! ENG-163: the declared references to one field (spec
//! `docs/superpowers/specs/2026-11-24-eng163-declared-field-references-design.md`,
//! §4–§5): page and request-page columns (their source expressions included),
//! `CalcFormula` (target and `where`), `TableRelation` (every branch, its condition
//! and `where`) and `SubPageLink` / `RunPageLink`.
//!
//! The lowerer records every reference as written
//! (`al_syntax::ir::DeclaredFieldRef`), the model keeps them per object
//! (`ModelObject::declared_refs`), and this module turns each into "names field F
//! of table T", "may name it" (a **candidate**, with its reason) or "does not".
//! One resolver serves `query touches --field` and `explain --field`, and one
//! builder ([`section_json`]) gives both commands the same JSON object.
//!
//! A declared reference is metadata: it is never counted, mixed or merged with
//! the code sites ([`super::field_touches`]).
//!
//! ## Rules (spec §4.2)
//!
//! - The host table: a table's own; a table extension's target; a page's
//!   `SourceTable` (each `#if` arm); a page extension's base page's; a request
//!   page's `SourceTable` (none: no column names a field, probe P1f).
//! - A bare column name binds the host table's field whenever the table has one,
//!   over a same-named global, procedure or built-in (probes P1a, P1c) — unless
//!   the declaring app lists `NoImplicitWith`, where it never binds (P1e).
//! - `sum`/`average`/`min`/`max`/`lookup` targets end in the field. A
//!   `count`/`exist` target and a `TableRelation` target are read both ways: all
//!   segments a table (namespace-blind: its last segment), or all but the last a
//!   table and the last its field. One reading resolves → that one; both →
//!   `target-reading-ambiguous`.
//! - A relation to a table alone names its primary key: one field → that field
//!   (`implied: primary-key`); more → every key field, a candidate.
//! - `where` left sides are fields of the target table; `field(…)` values (every
//!   form) and conditional-relation conditions fields of the host table.
//! - A link's left side is a field of the linked page's (part target or
//!   `RunObject` page) source table; its value a field of the host page's.
//! - "Names no field of the table" is concluded only when the table's field list
//!   is complete: not a table-extension stub alone, and no dependency package
//!   the build could not load (else `field-list-incomplete`).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use al_syntax::IdentifierFoldExt;
use al_syntax::ir::{DeclRefKind, RefTarget, Via};
use serde_json::{Value, json};

use super::field_touches::field_key;
use crate::program::model::role::Role;
use crate::program::model::workspace::{
    FieldOf, Model, ModelDeclaredRef, ModelField, ModelObject, ModelTable,
    table_by_id_preferring_real,
};

/// Why a declared reference may name the field but is not a match (spec §4.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DeclCandidate {
    TableNotResolved,
    SourceTableDiffersByArm,
    BasePageAmbiguous,
    TableAmbiguous,
    TargetReadingAmbiguous,
    VariableTypeNotResolved,
    LinkedPageNotResolved,
    LinkedPageAmbiguous,
    LinkedPageDiffersByArm,
    RelationKeyFieldNotDecided,
    FieldListIncomplete,
    /// A page extension whose base page is not loaded: its host table is not
    /// known (spec §4.4).
    BasePageNotResolved,
    /// The host's field named like a variable is declared in some builds
    /// only: there the host field binds, elsewhere the variable (review sol
    /// r10, finding 1).
    HostFieldDiffersByArm,
    /// The table or page a name resolves to cannot be shown to be the one
    /// referenced: a qualified name whose table's namespace is not known, or
    /// a name a missing package's table in the file's own namespace would
    /// take (review sol r10, finding 2).
    NamespaceNotDecided,
    /// A table extension written by number or qualified name may give the
    /// host a field named like a variable, or have given it to another table:
    /// the model merges extensions by the base's name only (review sol r11,
    /// finding 4; card `ENG-163-followup-extension-field-base`).
    ExtensionBaseNotDecided,
    /// Whether implicit `with` applies is not known: a `#pragma implicitwith`
    /// switches inside the object, or sits in an `#if` arm before it (Fable
    /// r15), and the reading differs with and without it.
    ImplicitWithNotDecided,
    /// The field's `Access` does not decide whether the referrer may name it
    /// (a `Protected` field read from another object, which may be an
    /// extension of its table; Fable r16).
    AccessNotDecided,
}

impl DeclCandidate {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            DeclCandidate::TableNotResolved => "table-not-resolved",
            DeclCandidate::SourceTableDiffersByArm => "source-table-differs-by-arm",
            DeclCandidate::BasePageAmbiguous => "base-page-ambiguous",
            DeclCandidate::TableAmbiguous => "table-ambiguous",
            DeclCandidate::TargetReadingAmbiguous => "target-reading-ambiguous",
            DeclCandidate::VariableTypeNotResolved => "variable-type-not-resolved",
            DeclCandidate::LinkedPageNotResolved => "linked-page-not-resolved",
            DeclCandidate::LinkedPageAmbiguous => "linked-page-ambiguous",
            DeclCandidate::LinkedPageDiffersByArm => "linked-page-differs-by-arm",
            DeclCandidate::RelationKeyFieldNotDecided => "relation-key-field-not-decided",
            DeclCandidate::FieldListIncomplete => "field-list-incomplete",
            DeclCandidate::BasePageNotResolved => "base-page-not-resolved",
            DeclCandidate::HostFieldDiffersByArm => "host-field-differs-by-arm",
            DeclCandidate::NamespaceNotDecided => "namespace-not-decided",
            DeclCandidate::ExtensionBaseNotDecided => "extension-base-not-decided",
            DeclCandidate::ImplicitWithNotDecided => "implicit-with-not-decided",
            DeclCandidate::AccessNotDecided => "access-not-decided",
        }
    }
}

/// One declared reference that names the field, or may.
#[derive(Debug, Clone)]
pub struct DeclRow<'m> {
    pub object: &'m ModelObject,
    pub r: ModelDeclaredRef<'m>,
    pub role: Role,
    /// `None`: a match. `Some`: a candidate, with the tables it may mean.
    pub candidate: Option<(DeclCandidate, Vec<String>)>,
    /// A relation to a table alone, read as its one-field primary key.
    pub implied_primary_key: bool,
}

/// What the declared-reference search read.
#[derive(Debug, Clone, Default)]
pub struct DeclSearch {
    /// Source objects of the kinds searched, by object type, per role.
    pub workspace_objects: BTreeMap<String, usize>,
    pub dependency_objects: BTreeMap<String, usize>,
    /// Dependency apps whose source the model holds.
    pub dependency_source_apps: usize,
    /// Dependency apps the model knows by symbols only (declarations not parsed).
    pub symbol_only_apps: usize,
    /// Values the lowerer could not read (`RefTarget::Unread`), over every object.
    pub not_read: usize,
    /// Why the model counts a dependency package as not loaded
    /// (`Model::dependency_package_not_loaded`): its `dependencies` warnings.
    /// While it is, field-list and namespace answers that a missing package
    /// could change are candidates; the output names the packages (Fable r12
    /// adversarial pass, finding 4). Empty when every package loaded.
    pub packages_not_loaded: Vec<String>,
}

/// The declared references to one field.
#[derive(Debug, Clone)]
pub struct DeclAnswer<'m> {
    /// Sorted by object display, file, line, column, kind (spec §5.1).
    pub rows: Vec<DeclRow<'m>>,
    pub search: DeclSearch,
}

/// How a table name resolves.
#[derive(Debug, Clone)]
enum Lookup<'m> {
    One(&'m ModelTable),
    Ambiguous(Vec<&'m ModelTable>),
    /// Only table extensions' stubs carry the name: no real table of the name
    /// is loaded, but which stubs they are is known. `open`: one of them
    /// extends a table that is not loaded, so what it names is not known
    /// (with every base loaded, the name is an extension's, not a table's).
    StubOnly(Vec<&'m ModelTable>, bool),
    /// Tables carry the name, but none can be shown to be the one referenced:
    /// a qualified name and a table whose namespace is not known, or a name a
    /// missing package's table in the file's own namespace would take (review
    /// sol r10, finding 2). A candidate, never a match, never a no.
    Unchecked(Vec<&'m ModelTable>),
    /// Nothing carries it; the reference as typed.
    None(ObjRef),
}

/// Where a reference is written: its object's own namespace (`None`: not
/// known), the namespaces its file imports, and whether a dependency package
/// was not loaded (review sol r10, r11).
#[derive(Debug, Clone, Copy)]
struct RefCtx<'a> {
    own: Option<&'a str>,
    usings: &'a [String],
    /// The `using`s only some builds have (in an `#if` arm, sol r12).
    usings_in_arms: &'a [String],
    incomplete: bool,
    /// The object's app and the program's app visibility: an object of an
    /// app outside the referring app's dependency closure is never the one
    /// named (sol r12, finding 2). `None` (a model built without a program):
    /// every app counts.
    app: &'a str,
    scope: Option<&'a crate::program::model::symbol_table::TableScope>,
    /// The referring object's model id (a `Local`/`Protected` field is
    /// accessed only from its own object, or its table's extensions).
    obj: &'a str,
    /// The row is a `TableRelation` or `CalcFormula`: there alc names an
    /// `Access = Internal` table of another app with warning AL0602 when no
    /// accessible table the file reaches has the name (r17 census; probe
    /// `r17-meta-probe.sh`), and the accessible one when there is one (Fable
    /// r18, r19; [`RefCtx::pick_accessible`]). An internal field
    /// there is still an error (AL0161 / AL0186).
    metadata: bool,
}

/// Whether code may access a field, by its `Access` (Fable r16).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    Yes,
    No,
    /// Not decided by what the model carries (a `Protected` field from
    /// another object, which may be an extension of its table).
    Maybe,
}

impl RefCtx<'_> {
    /// Code of this object's app sees what app `owner` declares.
    fn sees(&self, owner: &str) -> bool {
        self.scope.is_none_or(|s| s.sees(self.app, owner))
    }

    /// Code here may name the object of model id `id` that app `owner`
    /// declares: alc skips an `Access = Internal` object outside its app and
    /// its `internalsVisibleTo` friends and binds the next one (Fable r16).
    fn accessible(&self, owner: &str, id: &str) -> bool {
        self.scope
            .is_none_or(|s| s.object_accessible(self.app, owner, id))
    }

    /// `pick` (the gone rule and the namespace tiers) over the visible
    /// objects of `all` the referrer may access. In a `TableRelation` or
    /// `CalcFormula` ([`RefCtx::metadata`]), when that picks nothing, `pick`
    /// over the internal ones (alc's warning AL0602). An accessible object in
    /// any tier the file reaches beats an internal one in a nearer tier, and
    /// an accessible one the file cannot reach hides nothing (Fable r18, r19;
    /// probes `r17-meta-probe.sh`, `r18-calc-probe.sh`, `r19-tier-probe.sh`).
    ///
    /// On such a row a Moved/Removed accessible object gives way to a live
    /// internal one before the passes: alc binds the internal table there
    /// (AL0602), not the gone one (Fable r20; `r20-moved-probe.sh`). A result
    /// of the internal pass is never certain with a package missing: an
    /// accessible twin there, in any tier the file reaches, would win (Fable
    /// r20).
    fn pick_accessible<'x, X>(
        &self,
        all: &[&'x X],
        of: impl Fn(&X) -> (&str, &str),
        pick: impl Fn(Vec<&'x X>) -> (Vec<&'x X>, bool),
    ) -> (Vec<&'x X>, bool) {
        let mut visible: Vec<&'x X> = all.iter().copied().filter(|x| self.sees(of(x).0)).collect();
        if self.metadata {
            self.retain_live(&mut visible, |x| of(x).1);
        }
        let (open, internal): (Vec<&'x X>, Vec<&'x X>) = visible
            .into_iter()
            .partition(|x| self.accessible(of(x).0, of(x).1));
        let (kept, certain) = pick(open);
        if kept.is_empty() && self.metadata && !internal.is_empty() {
            let (kept, also) = pick(internal);
            return (kept, certain && also && !self.incomplete);
        }
        (kept, certain)
    }

    /// Code here may name field `f` (Fable r16): `Internal` within its app
    /// and friends, `Local` only from its own object, `Protected` from its
    /// own object (from another one it may be an extension of the table:
    /// not decided here). Builds that differ (`internal,public`, Fable r17)
    /// decide only when every build gives the same answer.
    fn field_access(&self, f: &ModelField) -> Access {
        let own_object = f.declaring_object_id == self.obj;
        let one = |v: &str| match v {
            "public" => Access::Yes,
            "internal" => {
                let ok = match self.scope {
                    Some(s) => s.internal_access(self.app, &f.declaring_app_id),
                    None => self.app == f.declaring_app_id,
                };
                if ok { Access::Yes } else { Access::No }
            }
            "local" if own_object => Access::Yes,
            "local" => Access::No,
            _ if own_object => Access::Yes,
            _ => Access::Maybe,
        };
        let Some(values) = f.access.as_deref() else {
            return Access::Yes;
        };
        let mut each = values.split(',').map(one);
        let first = each.next().unwrap_or(Access::Yes);
        if each.all(|a| a == first) {
            first
        } else {
            Access::Maybe
        }
    }

    /// `owner` is this object's app or a declared dependency of it. An app
    /// seen only further down the closure is visible to alc only when a
    /// dependency propagates it (AL0185 otherwise; probe `r13-trans`), which
    /// the engine does not read: such an object or field is never proof
    /// (Fable r13, finding 4; card `ENG-163-followup-visibility-declared-dependencies`).
    fn sees_directly(&self, owner: &str) -> bool {
        self.scope.is_none_or(|s| s.sees_directly(self.app, owner))
    }

    /// The resolver's "gone" rule (`TableScope::retain_live`, ENG-194): a
    /// Moved/Removed object gives way to a live one of the name, before the
    /// namespace tiers (Microsoft's moved Base Application tables beside
    /// their Business Foundation copies were `namespace-not-decided`).
    fn retain_live<T>(&self, found: &mut Vec<&T>, id: impl Fn(&T) -> &str) {
        if let Some(s) = self.scope {
            s.retain_live(found, id);
        }
    }
}

/// Two namespaces are one (case does not matter, like every AL name).
fn same_ns(a: &str, b: &str) -> bool {
    a.fold_identifier() == b.fold_identifier()
}

/// How one object of a name stands to a reference (review sol r10, r11; alc
/// 18.0.41 across apps, probes `r10-nsprec`, `r11-using`, `r11-global`,
/// `r11-xapp`): a qualified name takes only an object of that namespace. An
/// unqualified one in a file WITH a namespace sees its own namespace, then
/// its `using` namespaces, then the global one, in that order (own beats
/// `using`, `using` beats global, two `using`s holding the name are AL0275),
/// and no other namespace (AL0132/AL0185). Only the own-namespace tier is
/// certain: a missing package may hold an object of a better tier, so any
/// other tier is uncertain while a package is missing. A file WITHOUT a
/// namespace sees every namespace at once (a global `X` and a `B.X` are
/// AL0275 there; `using` is ignored, AL0789), so a same-named object in a
/// missing package would not compile: its hits are certain. `ns`: each
/// hit's namespace (`None`: not known, which any tier may hold). The hits
/// kept, and whether they are certain.
fn by_namespace<T: Copy>(
    hits: &[T],
    ns: impl Fn(T) -> Option<String>,
    qualifier: Option<&str>,
    ctx: RefCtx<'_>,
) -> (Vec<T>, bool) {
    match qualifier {
        Some(q) => {
            let kept: Vec<T> = hits
                .iter()
                .copied()
                .filter(|h| ns(*h).is_none_or(|n| same_ns(&n, q)))
                .collect();
            let certain = kept.iter().all(|h| ns(*h).is_some());
            (kept, certain)
        }
        None => {
            // The file's own namespace not known: every hit, certain only
            // with every package loaded.
            let Some(own) = ctx.own else {
                return (hits.to_vec(), !ctx.incomplete);
            };
            if own.is_empty() {
                return (hits.to_vec(), true);
            }
            // The best tier's hits under one set of `using`s, and that tier.
            let pick = |with_arms: bool| {
                let tier = |n: &str| {
                    let used = |u: &String| same_ns(n, u);
                    if same_ns(n, own) {
                        Some(0)
                    } else if ctx.usings.iter().any(used)
                        || (with_arms && ctx.usings_in_arms.iter().any(used))
                    {
                        Some(1)
                    } else if n.is_empty() {
                        Some(2)
                    } else {
                        None
                    }
                };
                let best = (0..=2).find(|t| {
                    hits.iter()
                        .any(|h| ns(*h).is_some_and(|n| tier(&n) == Some(*t)))
                });
                let kept: Vec<usize> = match best {
                    Some(t) => (0..hits.len())
                        .filter(|i| ns(hits[*i]).is_some_and(|n| tier(&n) == Some(t)))
                        .collect(),
                    None => Vec::new(),
                };
                (kept, best)
            };
            let unknown: Vec<T> = hits.iter().copied().filter(|h| ns(*h).is_none()).collect();
            let (without, best) = pick(false);
            let mut certain = best.is_none_or(|t| t == 0 || !ctx.incomplete);
            // A `using` in an `#if` arm: the builds with it may take another
            // tier's object; both sets are kept, and neither is certain (sol
            // r12, finding 3).
            let mut idx = without;
            if !ctx.usings_in_arms.is_empty() {
                let (with, _) = pick(true);
                if with != idx {
                    certain = false;
                    for i in with {
                        if !idx.contains(&i) {
                            idx.push(i);
                        }
                    }
                }
            }
            let mut kept: Vec<T> = idx.into_iter().map(|i| hits[i]).collect();
            if !unknown.is_empty() {
                kept.extend(unknown);
                certain = false;
            }
            (kept, certain)
        }
    }
}

/// A table or page reference, typed from its spelling where the spelling is
/// known (review sol r9, finding 2; Fable r9): never re-quoted and parsed
/// again.
///
/// alc 18.0.41 decides the spelling rules: in an object reference
/// (`SourceTable`, a `Record` type, a dataitem's table, `RunObject`, a part)
/// unquoted digits are the object number, and quoted digits are an error
/// (AL0806, probes `r9-idname*`), so digits there are always a number; in a
/// dotted target (`TableRelation`, `CalcFormula`) a number is an error
/// (AL0107), so a segment is always a name. So no reference needs reading both
/// ways: a quoted-digits object reference does not compile, and is left
/// unread (a candidate, never a no and never a match).
#[derive(Debug, Clone, PartialEq, Eq)]
enum ObjRef {
    /// A name, logical (outer quotes off, `""` as `"`), and the namespace it
    /// is qualified with (`Ns."T"` → `Ns`), if any.
    Name(String, Option<String>),
    /// An object number.
    Id(i64),
    /// Not one name or number (a comment inside, a stray `.`, a space or a
    /// form not known): a miss on it proves nothing.
    Unread(String),
}

impl ObjRef {
    /// A reference as written in a property or a type (quotes kept, any
    /// namespace too: split here, quote-aware): one quoted name, one plain
    /// identifier, or digits, after the qualifier; anything else is unread (an
    /// allowlist, review sol r7).
    fn spelled(text: &str) -> Self {
        let t = text.trim();
        let name = crate::program::resolve::receiver::strip_namespace(t);
        let at = name.as_ptr() as usize - t.as_ptr() as usize;
        let qualifier = t[..at].trim().trim_end_matches('.');
        // Each qualifier segment one identifier (quoted or not); anything else
        // (a comment, a space, the projection's `?`) leaves the whole unread.
        let segments: Vec<&str> = qualifier.split('.').map(str::trim).collect();
        let ident = |s: &str| {
            let s = s
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or(s);
            !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || c == '_')
        };
        if !qualifier.is_empty() && !segments.iter().all(|s| ident(s)) {
            return ObjRef::Unread(t.to_string());
        }
        let ns = (!qualifier.is_empty()).then(|| {
            segments
                .iter()
                .map(|s| s.trim_matches('"'))
                .collect::<Vec<_>>()
                .join(".")
        });
        if let Some(inner) = name.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
            let single = !inner.is_empty() && !inner.replace("\"\"", "").contains('"');
            let digits = inner.bytes().all(|b| b.is_ascii_digit());
            return if single && !digits {
                ObjRef::Name(inner.replace("\"\"", "\""), ns)
            } else {
                ObjRef::Unread(t.to_string())
            };
        }
        let mut cs = name.chars();
        match cs.next() {
            Some(c) if c.is_ascii_digit() && ns.is_none() => match name.parse::<i64>() {
                Ok(n) if name.bytes().all(|b| b.is_ascii_digit()) => ObjRef::Id(n),
                _ => ObjRef::Unread(t.to_string()),
            },
            Some(c)
                if (c.is_alphabetic() || c == '_')
                    && cs.all(|c| c.is_alphanumeric() || c == '_') =>
            {
                ObjRef::Name(name.to_string(), ns)
            }
            _ => ObjRef::Unread(t.to_string()),
        }
    }

    /// A name the lowerer took from one token (`ident_text`: outer quotes
    /// off, inner `""` kept), or a logical name the model holds: one name,
    /// with the qualifier written before it.
    fn token(text: &str, ns: Option<String>) -> Self {
        ObjRef::Name(text.replace("\"\"", "\""), ns)
    }

    /// A name or number whose quotes are gone (an `extends`
    /// target, the model's `source_table_name`): digits are a number (a
    /// quoted number does not compile there, AL0806; `extends 50140` does:
    /// Fable r10), anything else one name.
    fn unquoted(text: &str, ns: Option<String>) -> Self {
        let t = text.trim();
        match t.parse::<i64>() {
            Ok(n) if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) => ObjRef::Id(n),
            _ => ObjRef::token(t, ns),
        }
    }

    /// One name or number: a miss proves it is not a loaded table.
    fn readable(&self) -> bool {
        !matches!(self, ObjRef::Unread(_))
    }

    /// What a candidate names: the name, the number, or the text as written.
    fn display(&self) -> String {
        match self {
            ObjRef::Name(n, _) | ObjRef::Unread(n) => n.clone(),
            ObjRef::Id(n) => n.to_string(),
        }
    }

    /// The key two spellings of one reference share (dedup of `#if` arms).
    fn key(&self) -> String {
        match self {
            ObjRef::Name(n, ns) => format!(
                "n:{}:{}",
                ns.as_deref().unwrap_or("").fold_identifier(),
                n.fold_identifier()
            ),
            ObjRef::Id(n) => format!("i:{n}"),
            ObjRef::Unread(t) => format!("u:{t}"),
        }
    }
}

/// A verdict for one row.
#[derive(Debug, Clone, PartialEq)]
enum Verdict {
    Match { implied: bool },
    No,
    Candidate(DeclCandidate, Vec<String>),
}

struct Tables<'m> {
    by_name: HashMap<String, Vec<&'m ModelTable>>,
    by_number: HashMap<i64, Vec<&'m ModelTable>>,
    stubs_by_name: HashMap<String, Vec<&'m ModelTable>>,
    /// Stub ids whose extension's base table is not loaded.
    open_stubs: BTreeSet<&'m str>,
    /// By id, a real table before an extension's stub of it.
    by_id: HashMap<&'m str, &'m ModelTable>,
    /// Each source table's namespace, by (app, number): its object's own
    /// (absent: not known, a symbol-only table).
    namespaces: HashMap<(String, i64), &'m str>,
}

impl<'m> Tables<'m> {
    fn new(model: &'m Model) -> Self {
        let mut by_name: HashMap<String, Vec<&ModelTable>> = HashMap::new();
        let mut by_number: HashMap<i64, Vec<&ModelTable>> = HashMap::new();
        // Every stub, before the id index drops one that shares its id with a
        // real table (review sol r5, finding 1): a name lookup must still see it.
        let mut stubs_by_name: HashMap<String, Vec<&ModelTable>> = HashMap::new();
        for t in model
            .workspace
            .tables
            .iter()
            .filter(|t| t.is_extension_stub)
        {
            stubs_by_name.entry(field_key(&t.name)).or_default().push(t);
        }
        for stubs in stubs_by_name.values_mut() {
            stubs.sort_by(|a, b| a.id.cmp(&b.id));
        }
        let by_id = table_by_id_preferring_real(&model.workspace.tables);
        let mut real: Vec<&ModelTable> = by_id
            .values()
            .copied()
            .filter(|t| !t.is_extension_stub)
            .collect();
        real.sort_by(|a, b| a.id.cmp(&b.id));
        for t in real {
            by_name.entry(field_key(&t.name)).or_default().push(t);
            by_number.entry(t.table_number).or_default().push(t);
        }
        // A table declared once per `#if` arm may be named otherwise in another
        // copy (`"New Name"` / `"Old Name"`, Fable r14 finding 1): each copy's
        // name finds the one indexed copy of its id too (its fields are read
        // across copies by `Unsure::copies`).
        let mut other_names: Vec<(String, &ModelTable)> = Vec::new();
        for t in model
            .workspace
            .tables
            .iter()
            .filter(|t| !t.is_extension_stub)
        {
            if let Some(&chosen) = by_id.get(t.id.as_str())
                && !chosen.is_extension_stub
                && field_key(&t.name) != field_key(&chosen.name)
            {
                other_names.push((field_key(&t.name), chosen));
            }
        }
        for (k, chosen) in other_names {
            let list = by_name.entry(k).or_default();
            if !list.iter().any(|x| x.id == chosen.id) {
                list.push(chosen);
            }
        }
        // Each extension's base, by (app, extension number): a stub whose base
        // is not loaded names something the engine cannot see. The base is
        // typed like any `extends` target (digits a number, Fable r10). The
        // copies of one extension may each name another base (ENG-1186).
        let mut bases: HashMap<(String, i64), Vec<ObjRef>> = HashMap::new();
        for o in &model.workspace.objects {
            if o.object_type == "TableExtension"
                && let Some(base) = o.extends_target_name.as_deref()
            {
                bases
                    .entry((o.app_guid.to_ascii_lowercase(), o.object_number))
                    .or_default()
                    .push(ObjRef::unquoted(base, None));
            }
        }
        let open_stubs = stubs_by_name
            .values()
            .flatten()
            .filter(|s| {
                bases
                    .get(&(s.app_guid.to_ascii_lowercase(), s.table_number))
                    .is_none_or(|bases| {
                        bases.iter().any(|b| match b {
                            ObjRef::Name(n, _) => !by_name.contains_key(&n.fold_identifier()),
                            ObjRef::Id(n) => !by_number.contains_key(n),
                            ObjRef::Unread(_) => true,
                        })
                    })
            })
            .map(|s| s.id.as_str())
            .collect();
        let namespaces = model
            .workspace
            .objects
            .iter()
            .filter(|o| o.object_type == "Table")
            .filter_map(|o| {
                Some((
                    (o.app_guid.to_ascii_lowercase(), o.object_number),
                    o.namespace.own.as_deref()?,
                ))
            })
            .collect();
        Tables {
            by_name,
            by_number,
            stubs_by_name,
            open_stubs,
            by_id,
            namespaces,
        }
    }

    /// A table's namespace, when known.
    fn namespace_of(&self, t: &ModelTable) -> Option<String> {
        self.namespaces
            .get(&(t.app_guid.to_ascii_lowercase(), t.table_number))
            .map(|n| (*n).to_string())
    }

    /// A segment of a dotted target: the lowerer split it from the syntax, so
    /// it is one name, and a name only (a number is an error there, AL0107):
    /// `"50100".Code` is the table NAMED 50100. Its key is read directly, never
    /// from re-quoted text (Fable r9: re-quoting doubled an inner `""` again).
    /// `qualifier`: the segments before it (`Vendor.Inventory` of
    /// `Vendor.Inventory.Item.Amount`), checked against the table's namespace
    /// (review sol r10, finding 2).
    fn lookup_name(&self, name: &str, qualifier: &[Box<str>], ctx: RefCtx<'_>) -> Lookup<'m> {
        let ns = (!qualifier.is_empty()).then(|| {
            qualifier
                .iter()
                .map(|s| s.replace("\"\"", "\""))
                .collect::<Vec<_>>()
                .join(".")
        });
        self.lookup(&ObjRef::token(name, ns), ctx)
    }

    /// A typed reference: a name by its key and namespace, a number by the
    /// object number.
    fn lookup(&self, r: &ObjRef, ctx: RefCtx<'_>) -> Lookup<'m> {
        let hits: Vec<&'m ModelTable> = match r {
            ObjRef::Name(n, q) => {
                let all = self
                    .by_name
                    .get(&n.fold_identifier())
                    .cloned()
                    .unwrap_or_default();
                let (kept, certain) = ctx.pick_accessible(
                    &all,
                    |t| (t.app_guid.as_str(), t.id.as_str()),
                    |mut v| {
                        ctx.retain_live(&mut v, |t| t.id.as_str());
                        by_namespace(&v, |t| self.namespace_of(t), q.as_deref(), ctx)
                    },
                );
                if !certain && !kept.is_empty() {
                    return Lookup::Unchecked(kept);
                }
                kept
            }
            ObjRef::Id(n) => {
                let all = self.by_number.get(n).cloned().unwrap_or_default();
                let (kept, certain) = ctx.pick_accessible(
                    &all,
                    |t| (t.app_guid.as_str(), t.id.as_str()),
                    |mut v| {
                        ctx.retain_live(&mut v, |t| t.id.as_str());
                        (v, true)
                    },
                );
                if !certain && !kept.is_empty() {
                    return Lookup::Unchecked(kept);
                }
                kept
            }
            ObjRef::Unread(_) => Vec::new(),
        };
        // A table of an app seen only through the transitive closure: not
        // shown to be the one meant (`RefCtx::sees_directly`).
        if hits.iter().any(|t| !ctx.sees_directly(&t.app_guid)) {
            return Lookup::Unchecked(hits);
        }
        match hits.as_slice() {
            [one] => Lookup::One(one),
            [] => match r {
                ObjRef::Name(n, _) => {
                    let stubs: Vec<&'m ModelTable> = self
                        .stubs_by_name
                        .get(&n.fold_identifier())
                        .into_iter()
                        .flatten()
                        .copied()
                        .collect();
                    let stubs = ctx
                        .pick_accessible(
                            &stubs,
                            |s| (s.app_guid.as_str(), s.id.as_str()),
                            |v| (v, true),
                        )
                        .0;
                    if stubs.is_empty() {
                        Lookup::None(r.clone())
                    } else if stubs.iter().any(|s| !ctx.sees_directly(&s.app_guid)) {
                        Lookup::Unchecked(stubs)
                    } else {
                        let open = stubs
                            .iter()
                            .any(|s| self.open_stubs.contains(s.id.as_str()));
                        Lookup::StubOnly(stubs, open)
                    }
                }
                _ => Lookup::None(r.clone()),
            },
            many => Lookup::Ambiguous(many.to_vec()),
        }
    }
}

/// The fields of `t` named `name` that code written in `ctx` sees: the merge
/// puts every loaded extension's fields on the base table, but an extension
/// of an app outside the referring app's closure adds nothing there (Fable
/// r12 adversarial pass, finding 3; sol r12, finding 2).
fn fields_named<'t>(
    t: &'t ModelTable,
    name: &str,
    ctx: RefCtx<'_>,
) -> impl Iterator<Item = &'t ModelField> {
    let k = field_key(name);
    t.fields.iter().filter(move |f| {
        field_key(&f.name) == k
                && ctx.sees(&f.declaring_app_id)
                // A field the referrer may not access is skipped, as alc
                // does (Fable r16).
                && ctx.field_access(f) != Access::No
    })
}

fn has_field(t: &ModelTable, name: &str, ctx: RefCtx<'_>) -> bool {
    is_system_field(name) || fields_named(t, name, ctx).next().is_some()
}

/// An AL system field every table has (`SystemId`, `SystemCreatedAt`, …;
/// the model's one list, [`crate::program::model::workspace::SYSTEM_FIELDS`]),
/// which the tables' field lists do not carry: a reference to one is never
/// "names no field" (CDO census r15: `TableRelation = "Reason Code".SystemId`).
fn is_system_field(name: &str) -> bool {
    let k = field_key(name);
    crate::program::model::workspace::SYSTEM_FIELDS
        .iter()
        .any(|(lc, _, _)| field_key(lc) == k)
}

/// The table declares a field `name`, but only in `#if` arms: some builds
/// lack it (review sol r10, finding 1).
fn field_in_some_builds(t: &ModelTable, name: &str, ctx: RefCtx<'_>) -> bool {
    let mut fs = fields_named(t, name, ctx).peekable();
    fs.peek().is_some() && fs.all(|f| f.conditional)
}

/// Whether the table(s) a lookup resolves to hold a field.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Holds {
    /// One of them lists it.
    Yes,
    /// None lists it, and the list is complete.
    No,
    /// None lists it, but the list is not known in full: only an extension's
    /// stub carries the name, or a package the build could not load may add
    /// the field (spec §4.4 `field-list-incomplete`; review sol r3).
    Maybe,
}

/// The one answer to "does this table have field `name`" that every reading
/// decides on: an incomplete field list is never proof of absence. A name not
/// loaded while a package is missing may be a table in that package, whatever
/// segment it is (review sol r4, finding 3; r6, finding 3); a stub whose base
/// is not loaded names something not known.
fn holds(
    look: &Lookup<'_>,
    name: &str,
    incomplete: bool,
    unsure: &Unsure,
    ctx: RefCtx<'_>,
) -> Holds {
    // A field list an extension by number or qualified name may have left
    // wrong (sol r11, finding 4): its maybe stands whatever the list says.
    let each = |ts: &[&ModelTable]| {
        let hs: Vec<Holds> = ts.iter().map(|t| unsure.holds(t, name, ctx)).collect();
        if hs.contains(&Holds::Yes) {
            Holds::Yes
        } else if hs.contains(&Holds::Maybe) {
            Holds::Maybe
        } else {
            Holds::No
        }
    };
    let listed = match look {
        Lookup::One(t) => match each(&[*t]) {
            Holds::Maybe => return Holds::Maybe,
            h => h == Holds::Yes,
        },
        Lookup::Ambiguous(ts) => match each(ts) {
            Holds::Maybe => return Holds::Maybe,
            h => h == Holds::Yes,
        },
        Lookup::StubOnly(_, open) if *open || incomplete => return Holds::Maybe,
        Lookup::StubOnly(..) => return Holds::No,
        // Not shown to be the table referenced (sol r10, finding 2).
        Lookup::Unchecked(_) => return Holds::Maybe,
        Lookup::None(_) if incomplete => return Holds::Maybe,
        // A reference that is not one name or number (a comment inside) may
        // be any table, the field's too: never proof of absence, so a host
        // like that still shadows (review sol r8, finding 1).
        Lookup::None(r) if !r.readable() => return Holds::Maybe,
        Lookup::None(_) => return Holds::No,
    };
    match (listed, incomplete) {
        (true, _) => Holds::Yes,
        (false, true) => Holds::Maybe,
        (false, false) => Holds::No,
    }
}

/// `holds` for the one table a host reads: of two apps' tables only some with
/// the field, which one the host reads is not known (review sol r2).
fn host_holds(
    look: &Lookup<'_>,
    name: &str,
    incomplete: bool,
    unsure: &Unsure,
    ctx: RefCtx<'_>,
) -> Holds {
    match look {
        Lookup::Ambiguous(ts) if holds(look, name, false, unsure, ctx) == Holds::Yes => {
            if ts.iter().all(|t| has_field(t, name, ctx)) {
                Holds::Yes
            } else {
                Holds::Maybe
            }
        }
        _ => holds(look, name, incomplete, unsure, ctx),
    }
}

/// The asked table and field; `None` (the census) asks "does this row name a
/// field of a table the engine can decide", whatever field it is.
struct Ask<'m> {
    target: Option<(&'m ModelTable, &'m ModelField)>,
    fkey: Option<String>,
    /// A dependency package was not loaded (`Model::dependency_package_not_loaded`):
    /// a table's field list may lack an extension's fields, so "names no field of
    /// the table" is not concluded (spec §4.4 `field-list-incomplete`).
    incomplete: bool,
    /// Field lists a table extension by number or by qualified name may have
    /// left wrong (see [`Unsure`]).
    unsure: Unsure,
}

/// The model merges a source table extension's fields onto the base its app
/// sees (`extension_fields::merge_extension_fields`): by number for `extends
/// 50140`, by NAME for any other target, namespace not read (card
/// `ENG-163-followup-extension-field-base`; review sol r11, finding 4; Fable
/// r11's `m.al`). Two cases leave a field list wrong:
/// - the merge placed no base (two tables of the name in the app's view, or
///   none loaded): the extension's fields are on no table, so every table its
///   target may name lacks them;
/// - a package is missing and the target is a name: the base the name means
///   (`Ns."T"`, or `T` of the file's own namespace) may be in that package and
///   the merge took the one table of the name it saw, so the extension's
///   fields there are not known to be that table's.
///
/// Both are maybes, never proof, until the merge types its base.
#[derive(Debug, Default)]
struct Unsure {
    /// Ids of the tables an extension the merge did not place may extend (by
    /// its number, or by its name in any namespace).
    tables: std::collections::HashSet<String>,
    /// Ids of the extensions the merge placed by name with a package missing
    /// (a merged field's `declaring_object_id`).
    extensions: std::collections::HashSet<String>,
    /// A table declared more than once under one id (one copy per `#if`
    /// arm): the lookups index one copy (`table_by_id_preferring_real`), so
    /// each field name any copy declares, and whether every copy does (sol
    /// r13, finding 1). A name not in every copy is in some builds only.
    copies: HashMap<String, HashMap<String, bool>>,
}

impl Unsure {
    fn of(model: &Model) -> Self {
        let tables = &model.workspace.tables;
        // Stubs the merge gave no base (`extends_table_id`); a symbol-only
        // extension has no stub, and its fields reach the model otherwise.
        let unplaced: std::collections::HashSet<&str> = tables
            .iter()
            .filter(|t| t.is_extension_stub && t.extends_table_id.is_none())
            .map(|t| t.id.as_str())
            .collect();
        let mut u = Unsure::default();
        for o in model
            .workspace
            .objects
            .iter()
            .filter(|o| o.object_type == "TableExtension")
        {
            let Some(target) = o.extends_target_name.as_deref() else {
                continue;
            };
            let number = Some(target.trim())
                .filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|t| t.parse::<i64>().ok());
            let stub = crate::engine::ids::encode_table_id(&o.app_guid, o.object_number);
            if unplaced.contains(stub.as_str()) {
                for t in tables.iter().filter(|t| !t.is_extension_stub) {
                    let hit = match number {
                        Some(n) => t.table_number == n,
                        None => field_key(&t.name) == field_key(target),
                    };
                    if hit {
                        u.tables.insert(t.id.clone());
                    }
                }
            } else if number.is_none() && model.dependency_package_not_loaded {
                u.extensions.insert(o.id.clone());
            }
        }
        let mut by_id: HashMap<&str, Vec<&ModelTable>> = HashMap::new();
        for t in tables.iter().filter(|t| !t.is_extension_stub) {
            by_id.entry(t.id.as_str()).or_default().push(t);
        }
        for (id, rows) in by_id.into_iter().filter(|(_, rows)| rows.len() > 1) {
            let mut count: HashMap<String, usize> = HashMap::new();
            for t in &rows {
                let names: BTreeSet<String> = t.fields.iter().map(|f| field_key(&f.name)).collect();
                for n in names {
                    *count.entry(n).or_default() += 1;
                }
            }
            u.copies.insert(
                id.to_string(),
                count
                    .into_iter()
                    .map(|(n, c)| (n, c == rows.len()))
                    .collect(),
            );
        }
        u
    }

    /// Field `name` is declared by some per-arm copy of `t` but not by every
    /// one ([`Self::copies`]).
    fn in_some_copies(&self, t: &ModelTable, name: &str) -> bool {
        self.copies
            .get(&t.id)
            .and_then(|m| m.get(&field_key(name)))
            .is_some_and(|every| !every)
    }

    /// Field `name` of `t`: listed by the table or a sure extension (`Yes`),
    /// only by an unsure extension, or absent from an unsure table (`Maybe`),
    /// else absent (`No`).
    /// Only the fields code written in `ctx` sees count ([`fields_named`]).
    fn holds(&self, t: &ModelTable, name: &str, ctx: RefCtx<'_>) -> Holds {
        // Every table has the system fields.
        if is_system_field(name) {
            return Holds::Yes;
        }
        // Declared by some per-arm copies only: present in some builds.
        if self.in_some_copies(t, name) {
            return Holds::Maybe;
        }
        let mut shaky = false;
        for f in fields_named(t, name, ctx) {
            // An extension field of an app seen only transitively: not proof
            // (`RefCtx::sees_directly`).
            if self.extensions.contains(&f.declaring_object_id)
                || !ctx.sees_directly(&f.declaring_app_id)
                || ctx.field_access(f) == Access::Maybe
            {
                shaky = true;
            } else {
                return Holds::Yes;
            }
        }
        if shaky || self.tables.contains(&t.id) {
            Holds::Maybe
        } else {
            Holds::No
        }
    }
}

impl Ask<'_> {
    fn names_f(&self, name: &str) -> bool {
        self.fkey.as_deref().is_none_or(|k| field_key(name) == k)
    }

    /// `t` is the asked table: the same id, and a stub only for an asked stub
    /// (a stub shares its id with a real table of its number; review sol r6,
    /// finding 2).
    fn is_table(&self, t: &ModelTable) -> bool {
        self.target
            .is_none_or(|(tt, _)| tt.id == t.id && tt.is_extension_stub == t.is_extension_stub)
    }

    /// Field `name` of the table `look` resolves to, read by code written in
    /// `ctx`.
    fn judge(&self, look: &Lookup<'_>, name: &str, ctx: RefCtx<'_>) -> Verdict {
        if !self.names_f(name) {
            return Verdict::No;
        }
        // ENG-1201: several extensions may give the table a field of the name: the one the code here sees.
        let target = self.target.map(|(t, f)| match t.field_of(&f.name) {
            FieldOf::Possible(all) => {
                let sees = |f: &ModelField| {
                    ctx.sees(&f.declaring_app_id) && ctx.field_access(f) != Access::No
                };
                (
                    t,
                    all.iter().map(|p| &p.field).find(|f| sees(f)).unwrap_or(f),
                )
            }
            FieldOf::Own(_) | FieldOf::No => (t, f),
        });
        // The asked field from an extension the referring app cannot see is
        // not the field it names (Fable r12 adversarial pass, finding 3).
        if target.is_some_and(|(_, f)| !ctx.sees(&f.declaring_app_id)) {
            return Verdict::No;
        }
        // Seen only transitively: visible to alc only if propagated.
        if let Some((t, f)) = target
            && !ctx.sees_directly(&f.declaring_app_id)
            && matches!(look, Lookup::One(x) if self.is_table(x))
        {
            return Verdict::Candidate(DeclCandidate::NamespaceNotDecided, vec![t.name.clone()]);
        }
        // The asked field's `Access` (Fable r16): one the referrer may not
        // access is not the field it names; one not decided is a candidate.
        if let Some((t, f)) = target {
            match ctx.field_access(f) {
                Access::No => return Verdict::No,
                Access::Maybe if matches!(look, Lookup::One(x) if self.is_table(x)) => {
                    return Verdict::Candidate(
                        DeclCandidate::AccessNotDecided,
                        vec![t.name.clone()],
                    );
                }
                _ => {}
            }
        }
        match look {
            // The census: a row naming no field of its table is no reference,
            // unless the table's field list may be incomplete.
            Lookup::One(t) if self.target.is_none() => {
                match holds(look, name, self.incomplete, &self.unsure, ctx) {
                    Holds::Yes => Verdict::Match { implied: false },
                    Holds::Maybe => {
                        Verdict::Candidate(DeclCandidate::FieldListIncomplete, vec![t.name.clone()])
                    }
                    Holds::No => Verdict::No,
                }
            }
            // The asked field came from an extension the merge placed by name
            // with a package missing: it may belong to another table of the
            // name, so a direct reference to it is not proof (sol r12,
            // finding 1).
            Lookup::One(t) if self.is_table(t) => match target {
                Some((_, f)) if self.unsure.extensions.contains(&f.declaring_object_id) => {
                    Verdict::Candidate(DeclCandidate::ExtensionBaseNotDecided, vec![t.name.clone()])
                }
                _ => Verdict::Match { implied: false },
            },
            Lookup::One(_) => Verdict::No,
            Lookup::Ambiguous(ts) if ts.iter().any(|t| self.is_table(t)) => Verdict::Candidate(
                DeclCandidate::TableAmbiguous,
                ts.iter().map(|t| t.name.clone()).collect(),
            ),
            Lookup::Ambiguous(_) => Verdict::No,
            // A stub's field list is not known, but which table it is is: a
            // candidate for that table's fields only (any of them).
            Lookup::StubOnly(ts, open)
                if (*open || self.incomplete) && ts.iter().any(|t| self.is_table(t)) =>
            {
                Verdict::Candidate(DeclCandidate::FieldListIncomplete, lookup_names(&[look]))
            }
            Lookup::StubOnly(..) => Verdict::No,
            // Tables of the name none of which is shown to be the one meant:
            // a candidate where the asked table is among them (sol r10).
            Lookup::Unchecked(ts) if ts.iter().any(|t| self.is_table(t)) => Verdict::Candidate(
                DeclCandidate::NamespaceNotDecided,
                ts.iter().map(|t| t.name.clone()).collect(),
            ),
            Lookup::Unchecked(_) => Verdict::No,
            // A name that resolves nowhere (by name or number) is not the
            // asked table: that one is loaded, and `lookup` would have found
            // it, by name or by number; the projection strips a namespace
            // (`Ns."T"`) before it gets here (spec §4.4, revised 2026-11-27,
            // review Fable r7 finding 1). A reference `lookup` cannot
            // read as one name or number stays a candidate, naming no table
            // (its text is not one), as does every such row in the census,
            // which asks about every table and keeps the text.
            Lookup::None(r) if self.target.is_some() && r.readable() => Verdict::No,
            Lookup::None(_) if self.target.is_some() => {
                Verdict::Candidate(DeclCandidate::TableNotResolved, vec![])
            }
            Lookup::None(r) => {
                Verdict::Candidate(DeclCandidate::TableNotResolved, vec![r.display()])
            }
        }
    }

    /// A relation to the table `t` alone: its primary key (spec §4.2.5).
    fn primary_key(&self, t: &ModelTable) -> Verdict {
        if !self.is_table(t) {
            return Verdict::No;
        }
        // No primary key the model holds fields for: which fields it has is
        // not known, so none is ruled out (review sol r5, the pre-filter audit).
        // A member naming no field (ENG-217) leaves the key not known either.
        // Some builds may declare other members (an `#if` group in its list,
        // a split header, the key in an arm): its member here is one arm's
        // only, so any of the table's fields may be in it (review sol r11,
        // finding 5).
        let Some(fields) = t
            .keys
            .first()
            .filter(|k| !k.conditional)
            .and_then(|k| k.resolved())
            .filter(|f| !f.is_empty())
        else {
            return Verdict::Candidate(
                DeclCandidate::RelationKeyFieldNotDecided,
                vec![t.name.clone()],
            );
        };
        let is_f = |id: &&str| self.target.is_none_or(|(_, f)| *id == f.id);
        match fields.as_slice() {
            [one] if is_f(one) => Verdict::Match { implied: true },
            [_] => Verdict::No,
            many if many.iter().any(is_f) => Verdict::Candidate(
                DeclCandidate::RelationKeyFieldNotDecided,
                vec![t.name.clone()],
            ),
            _ => Verdict::No,
        }
    }
}

/// The host table(s) a row's `Host` target is read against.
enum Host<'m> {
    /// One lookup per distinct `#if` arm value; `true`: some build sets no
    /// host table at all (review sol r9, finding 1), so a bare name or a
    /// variable reads otherwise there.
    Arms(Vec<Lookup<'m>>, bool),
    /// No host table: no `Host` target names a field.
    None,
    Unresolved(DeclCandidate),
}

/// Whether the function names the field as its target's last segment.
fn ends_in_field(function: Option<&str>) -> bool {
    matches!(function, Some("sum" | "average" | "min" | "max" | "lookup"))
}

/// Which reading of a dotted target (spec §4.2.2).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Read {
    /// Every segment names a table: its last.
    Table,
    /// All but the last name a table (its next-to-last); the last is that
    /// table's field.
    Field,
}

/// One reading of a dotted `CalcFormula` / `TableRelation` target, with how
/// sure the engine is that it applies.
struct Reading<'m> {
    read: Read,
    holds: Holds,
    look: Lookup<'m>,
}

/// The readings of a dotted target, for its own row and its `where` rows alike
/// (one decision; review sol r1, finding 1). A function that names a field
/// (`sum(T.F)`) has the field reading only. The table reading is `Yes` for one
/// table or a set two apps declare, `Maybe` for a stub-only name (review sol
/// r4, finding 1); the field reading is `holds` on its table.
///
/// The field reading scans its table's field list once per target (no index),
/// so a wide table named by many relations is rescanned per relation.
fn readings<'m>(
    tables: &Tables<'m>,
    segments: &[Box<str>],
    function: Option<&str>,
    ctx: RefCtx<'_>,
    unsure: &Unsure,
) -> Vec<Reading<'m>> {
    let incomplete = ctx.incomplete;
    let n = segments.len();
    if n == 0 {
        return Vec::new();
    }
    let last = &segments[n - 1];
    // Each reading's table, with the segments before it as its namespace.
    let field = (n >= 2).then(|| {
        let look = tables.lookup_name(&segments[n - 2], &segments[..n - 2], ctx);
        Reading {
            read: Read::Field,
            holds: holds(&look, last, incomplete, unsure, ctx),
            look,
        }
    });
    if ends_in_field(function) {
        return field.into_iter().collect();
    }
    let look = tables.lookup_name(last, &segments[..n - 1], ctx);
    let table = Reading {
        read: Read::Table,
        holds: match look {
            Lookup::One(_) | Lookup::Ambiguous(_) => Holds::Yes,
            Lookup::Unchecked(_) => Holds::Maybe,
            // A name not loaded while a package is missing may be a table in
            // it (review sol r5, finding 3); a stub whose base is not loaded
            // names something not known.
            Lookup::StubOnly(_, open) if open || incomplete => Holds::Maybe,
            Lookup::None(_) if incomplete => Holds::Maybe,
            Lookup::StubOnly(..) | Lookup::None(_) => Holds::No,
        },
        look,
    };
    std::iter::once(table).chain(field).collect()
}

/// The one rule every row's readings meet (review sol r4): a `Yes` reading
/// decides alone only when no other reading is `Yes` or `Maybe`; a `Maybe`
/// reading never confirms and never rules out, so it leaves a candidate
/// wherever some reading could be the asked field. `None` when no reading is
/// in play (the caller says why).
fn combine(
    verdicts: Vec<(Holds, Verdict)>,
    names: impl FnOnce() -> Vec<String>,
) -> Option<Verdict> {
    let live: Vec<(Holds, Verdict)> = verdicts
        .into_iter()
        .filter(|(h, _)| *h != Holds::No)
        .collect();
    let maybe = live.iter().any(|(h, _)| *h == Holds::Maybe);
    Some(match live.as_slice() {
        [] => return None,
        [(Holds::Yes, v)] => v.clone(),
        _ if live.iter().all(|(_, v)| *v == Verdict::No) => Verdict::No,
        // One reading that may not apply: its own candidate stands, a match
        // does not.
        [(_, Verdict::Match { .. })] => {
            Verdict::Candidate(DeclCandidate::FieldListIncomplete, names())
        }
        [(_, v)] => v.clone(),
        _ if maybe => Verdict::Candidate(DeclCandidate::FieldListIncomplete, names()),
        _ => Verdict::Candidate(DeclCandidate::TargetReadingAmbiguous, names()),
    })
}

/// Every table name the lookups hold.
fn lookup_names(looks: &[&Lookup<'_>]) -> Vec<String> {
    looks
        .iter()
        .flat_map(|l| match l {
            Lookup::One(t) => vec![t.name.clone()],
            // A stub-only name or a name not loaded is what made the row
            // uncertain: the candidate names it (review sol r5, finding 4).
            Lookup::Ambiguous(ts) | Lookup::StubOnly(ts, _) | Lookup::Unchecked(ts) => {
                ts.iter().map(|t| t.name.clone()).collect()
            }
            // A name, never the reference's raw text (the generated test
            // found quotes carried through); a text that is not one name
            // names nothing.
            Lookup::None(r) if r.readable() => vec![r.display()],
            Lookup::None(_) => Vec::new(),
        })
        .collect()
}

/// Every declared reference to `field` of `table` in `model`.
#[must_use]
pub fn declared_refs<'m>(
    model: &'m Model,
    table: &'m ModelTable,
    field: &'m ModelField,
) -> DeclAnswer<'m> {
    resolve(
        model,
        &Ask {
            target: Some((table, field)),
            fkey: Some(field_key(&field.name)),
            incomplete: model.dependency_package_not_loaded,
            unsure: Unsure::of(model),
        },
    )
}

/// Spec §9.1: the declared-reference census for `aldump --field-census`, per
/// role: rows per kind, rows that name a field of a table the engine decides
/// (`resolved`), candidates by reason, rows naming no field (`noField`: a
/// bare name that is a variable, a `count` target, a field the table lacks),
/// and values not read. Counts only; a probe, not an answer.
#[must_use]
pub fn census(model: &Model) -> Value {
    assert_built(model);
    #[derive(Default, serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Side {
        rows: usize,
        rows_by_kind: BTreeMap<&'static str, usize>,
        conditional: usize,
        resolved: usize,
        resolved_by_kind: BTreeMap<&'static str, usize>,
        candidates_by_reason: BTreeMap<&'static str, usize>,
        no_field: usize,
        not_read: usize,
    }
    let all = resolve(
        model,
        &Ask {
            target: None,
            fkey: None,
            incomplete: model.dependency_package_not_loaded,
            unsure: Unsure::of(model),
        },
    );
    let mut sides: BTreeMap<&'static str, Side> = BTreeMap::new();
    let mut decided: std::collections::HashSet<*const al_syntax::ir::DeclaredFieldRef> =
        std::collections::HashSet::new();
    for d in &all.rows {
        decided.insert(std::ptr::from_ref(d.r.row));
        let s = sides.entry(d.role.as_str()).or_default();
        match &d.candidate {
            None => {
                s.resolved += 1;
                *s.resolved_by_kind.entry(d.r.row.kind.as_str()).or_insert(0) += 1;
            }
            Some((c, _)) => *s.candidates_by_reason.entry(c.as_str()).or_insert(0) += 1,
        }
    }
    for o in &model.workspace.objects {
        let Some(d) = model.declared_of(o) else {
            continue;
        };
        let s = sides.entry(model.object_role(o).as_str()).or_default();
        for r in d.rows.refs.iter() {
            s.rows += 1;
            *s.rows_by_kind.entry(r.kind.as_str()).or_insert(0) += 1;
            s.conditional += usize::from(r.conditional);
            if matches!(r.target, RefTarget::Unread { .. }) {
                s.not_read += 1;
            } else if !decided.contains(&std::ptr::from_ref(r)) {
                s.no_field += 1;
            }
        }
    }
    serde_json::to_value(sides).expect("census serializes")
}

/// The model holds the declared references: a view that reads them declared
/// `ViewNeeds::declared_refs` (built on demand, ENG-163 speed). Without it every
/// object's are `None` for "not built", which must never read as "none".
pub(crate) fn assert_built(model: &Model) {
    assert!(
        model.declared_filled(),
        "declared references not built: declare ViewNeeds::declared_refs \
         (AssemblyNeeds::declared_refs)"
    );
}

fn resolve<'m>(model: &'m Model, ask: &Ask<'m>) -> DeclAnswer<'m> {
    assert_built(model);
    let tables = Tables::new(model);
    // Pages by name and by number apart: a reference is one or the other
    // (review sol r9, finding 2: `page "50370"` never binds page 50370).
    let mut pages_by_name: HashMap<String, Vec<&ModelObject>> = HashMap::new();
    let mut pages_by_number: HashMap<i64, Vec<&ModelObject>> = HashMap::new();
    for o in model
        .workspace
        .objects
        .iter()
        .filter(|o| o.object_type == "Page")
    {
        pages_by_name.entry(field_key(&o.name)).or_default().push(o);
        pages_by_number.entry(o.object_number).or_default().push(o);
    }
    // A page's source table(s), each `#if` arm's, and whether a build sets
    // none: from its declared rows (as spelled), else the model's name (its
    // quotes gone).
    let page_tables = |p: &ModelObject| -> (Vec<ObjRef>, bool) {
        match model.declared_of(p) {
            Some(d) if !d.rows.host_tables.is_empty() => (
                d.rows
                    .host_tables
                    .iter()
                    .map(|t| ObjRef::spelled(t))
                    .collect(),
                d.rows.host_absent,
            ),
            _ => (
                p.source_table_name
                    .iter()
                    .map(|t| ObjRef::unquoted(t, None))
                    .collect(),
                false,
            ),
        }
    };
    // Where an object's own references are written.
    let ctx_of = |o: &'m ModelObject| RefCtx {
        // A symbol-only object (a dependency page a link or a page extension
        // reads) has its namespace but not its file's `using`s: where its
        // names are visible from is not known, so its own namespace counts as
        // not known (every visible hit, certain only with every package
        // loaded; Fable r12 adversarial pass, finding 5).
        own: o
            .source_anchor
            .is_some()
            .then_some(o.namespace.own.as_deref())
            .flatten(),
        usings: &o.namespace.usings,
        usings_in_arms: &o.namespace.usings_in_arms,
        incomplete: ask.incomplete,
        app: &o.app_guid,
        scope: model.table_scope.as_deref(),
        obj: &o.id,
        metadata: false,
    };
    // A page by a typed reference, from an object written in `ctx`: the page,
    // and whether it is certain (its namespace checked, sol r10).
    let find_page = |r: &ObjRef, ctx: RefCtx<'_>| -> Result<(&ModelObject, bool), DeclCandidate> {
        let (found, certain): (Vec<&ModelObject>, bool) = match r {
            ObjRef::Name(n, q) => {
                let all = pages_by_name
                    .get(&n.fold_identifier())
                    .cloned()
                    .unwrap_or_default();
                ctx.pick_accessible(
                    &all,
                    |p| (p.app_guid.as_str(), p.id.as_str()),
                    |mut v| {
                        ctx.retain_live(&mut v, |p| p.id.as_str());
                        by_namespace(&v, |p| p.namespace.own.clone(), q.as_deref(), ctx)
                    },
                )
            }
            ObjRef::Id(n) => {
                let all = pages_by_number.get(n).cloned().unwrap_or_default();
                ctx.pick_accessible(
                    &all,
                    |p| (p.app_guid.as_str(), p.id.as_str()),
                    |mut v| {
                        ctx.retain_live(&mut v, |p| p.id.as_str());
                        (v, true)
                    },
                )
            }
            ObjRef::Unread(_) => (Vec::new(), true),
        };
        match found.as_slice() {
            // A page of an app seen only transitively is not certain either.
            [one] => Ok((one, certain && ctx.sees_directly(&one.app_guid))),
            many if many.len() > 1 => Err(DeclCandidate::LinkedPageAmbiguous),
            _ => Err(DeclCandidate::LinkedPageNotResolved),
        }
    };
    let arms = |refs: Vec<ObjRef>, absent: bool, ctx: RefCtx<'_>| -> Host<'m> {
        let mut seen = BTreeSet::new();
        let looks: Vec<Lookup<'m>> = refs
            .iter()
            .filter(|r| seen.insert(r.key()))
            .map(|r| tables.lookup(r, ctx))
            .collect();
        if looks.is_empty() {
            Host::None
        } else {
            Host::Arms(looks, absent)
        }
    };

    let mut search = DeclSearch::default();
    if model.dependency_package_not_loaded {
        search.packages_not_loaded = model
            .dependency_diagnostics
            .iter()
            .filter(|d| d.stage == "dependencies")
            .map(|d| d.message.clone())
            .collect();
        if search.packages_not_loaded.is_empty() {
            search
                .packages_not_loaded
                .push("a dependency package was not loaded".to_string());
        }
    }
    let mut source_apps: BTreeSet<String> = BTreeSet::new();
    let mut symbol_apps: BTreeSet<String> = BTreeSet::new();
    let mut rows: Vec<DeclRow<'m>> = Vec::new();
    for o in &model.workspace.objects {
        let role = model.object_role(o);
        if role == Role::Dependency {
            let guid = o.app_guid.to_ascii_lowercase();
            if o.source_anchor.is_some() {
                source_apps.insert(guid);
            } else {
                symbol_apps.insert(guid);
            }
        }
        let searched_kind = matches!(
            o.object_type.as_str(),
            "Page" | "PageExtension" | "Table" | "TableExtension" | "Report" | "ReportExtension"
        );
        if searched_kind && o.source_anchor.is_some() {
            let m = match role {
                Role::Primary => &mut search.workspace_objects,
                Role::Dependency => &mut search.dependency_objects,
            };
            *m.entry(o.object_type.clone()).or_insert(0) += 1;
        }
        let Some(d) = model.declared_of(o) else {
            continue;
        };
        let ctx = ctx_of(o);
        // An `extends` target, its quotes gone: digits are a number (alc takes
        // `extends 50140`, Fable r10), with the qualifier written before it.
        let extends = |t: &str| ObjRef::unquoted(t, o.namespace.extends.clone());
        let host: Host<'m> = match o.object_type.as_str() {
            // The real table, never an extension's stub of it (one index lookup).
            "Table" => match tables.by_id.get(o.id.as_str()) {
                Some(t) => Host::Arms(vec![Lookup::One(t)], false),
                None => arms(vec![ObjRef::token(&o.name, None)], false, ctx),
            },
            "TableExtension" => arms(
                o.extends_target_name.iter().map(|t| extends(t)).collect(),
                false,
                ctx,
            ),
            "Page" | "Report" | "ReportExtension" => arms(
                d.rows
                    .host_tables
                    .iter()
                    .map(|t| ObjRef::spelled(t))
                    .collect(),
                d.rows.host_absent,
                ctx,
            ),
            "PageExtension" => match o.extends_target_name.as_deref() {
                None => Host::Unresolved(DeclCandidate::TableNotResolved),
                Some(base) => match find_page(&extends(base), ctx) {
                    // The base page's own source table, read where the base
                    // page is written.
                    Ok((p, true)) => {
                        let (refs, absent) = page_tables(p);
                        arms(refs, absent, ctx_of(p))
                    }
                    Ok((_, false)) => Host::Unresolved(DeclCandidate::NamespaceNotDecided),
                    Err(DeclCandidate::LinkedPageAmbiguous) => {
                        Host::Unresolved(DeclCandidate::BasePageAmbiguous)
                    }
                    Err(_) => Host::Unresolved(DeclCandidate::BasePageNotResolved),
                },
            },
            _ => Host::None,
        };
        // Field `name` of the host table (spec §4.2.1, §4.2.4).
        let on_host = |name: &str, bare: bool| -> Verdict {
            if !ask.names_f(name) || (bare && d.no_implicit_with) {
                return Verdict::No;
            }
            match &host {
                Host::None => Verdict::No,
                Host::Unresolved(c) => Verdict::Candidate(*c, vec![]),
                Host::Arms(looks, false) if looks.len() == 1 => ask.judge(&looks[0], name, ctx),
                Host::Arms(looks, absent) => {
                    // A build without a host names no host field (`No`).
                    let vs: Vec<Verdict> = looks
                        .iter()
                        .map(|l| ask.judge(l, name, ctx))
                        .chain(absent.then_some(Verdict::No))
                        .collect();
                    if vs.iter().all(|v| matches!(v, Verdict::Match { .. })) {
                        Verdict::Match { implied: false }
                    } else if vs.iter().all(|v| matches!(v, Verdict::No)) {
                        Verdict::No
                    } else {
                        Verdict::Candidate(
                            DeclCandidate::SourceTableDiffersByArm,
                            looks
                                .iter()
                                .filter_map(|l| match l {
                                    Lookup::One(t) => Some(t.name.clone()),
                                    Lookup::None(r) if r.readable() => Some(r.display()),
                                    _ => None,
                                })
                                .collect(),
                        )
                    }
                }
            }
        };
        for r in d.rows.iter() {
            let ctx = RefCtx {
                metadata: matches!(
                    r.row.kind,
                    DeclRefKind::CalcFormulaSource
                        | DeclRefKind::CalcFormulaFilter
                        | DeclRefKind::CalcFormulaFilterValue
                        | DeclRefKind::TableRelationTarget
                        | DeclRefKind::TableRelationFilter
                        | DeclRefKind::TableRelationFilterValue
                        | DeclRefKind::TableRelationCondition
                ),
                ..ctx
            };
            let function = r
                .row
                .detail
                .function
                .map(al_syntax::ir::CalcFunction::as_str);
            let verdict = match &r.row.target {
                RefTarget::Unread { .. } => {
                    search.not_read += 1;
                    continue;
                }
                RefTarget::Host { field: name, bare } => {
                    // A bare name whose host field only some builds declare:
                    // in the others the name binds something else, a global,
                    // a built-in (`Today`), a method (Fable r12 adversarial
                    // pass, `e1.al`'s `Flag`; sol r13, finding 3), so it is
                    // never confirmed, whatever that fallback is.
                    let in_some: Vec<String> = match &host {
                        Host::Arms(looks, _) if *bare => looks
                            .iter()
                            .filter_map(|l| match l {
                                Lookup::One(t)
                                    if field_in_some_builds(t, name, ctx)
                                        || ask.unsure.in_some_copies(t, name) =>
                                {
                                    Some(t.name.clone())
                                }
                                _ => None,
                            })
                            .collect(),
                        _ => Vec::new(),
                    };
                    match on_host(name, *bare) {
                        Verdict::Match { .. } if !in_some.is_empty() => {
                            Verdict::Candidate(DeclCandidate::HostFieldDiffersByArm, in_some)
                        }
                        // A bare name binds the host's field only under
                        // implicit `with`, which is not known here (Fable r15).
                        Verdict::Match { .. } if *bare && d.implicit_with_not_known => {
                            Verdict::Candidate(DeclCandidate::ImplicitWithNotDecided, vec![])
                        }
                        v => v,
                    }
                }
                // `V` binds a host field before a global of that name (probe P1a,
                // the bare-name rule; `Pic.HasValue` with a Blob field `Pic` and a
                // global `Pic`), or there is no global or dataitem `V` at all: `V`
                // itself names the host field and a method follows it (review r1,
                // finding 2 and confirmation 5b).
                // The precedence is decided per source-table arm, then the arms
                // combine as a host field's do (review sol r1, finding 2).
                RefTarget::Variable { var, field: name } => {
                    // Field `name` of the global's (or dataitem's) table.
                    let var_reading = || -> Verdict {
                        if !ask.names_f(name) {
                            return Verdict::No;
                        }
                        // Each table as spelled (the model's projection).
                        let distinct: BTreeSet<Option<String>> = r
                            .var_tables
                            .iter()
                            .map(|t| t.as_deref().map(|t| ObjRef::spelled(t).key()))
                            .collect();
                        match distinct.len() {
                            0 => Verdict::Candidate(DeclCandidate::VariableTypeNotResolved, vec![]),
                            1 => match r.var_tables[0].as_deref() {
                                Some(t) => {
                                    ask.judge(&tables.lookup(&ObjRef::spelled(t), ctx), name, ctx)
                                }
                                None => Verdict::No,
                            },
                            _ => Verdict::Candidate(DeclCandidate::VariableTypeNotResolved, vec![]),
                        }
                    };
                    // A candidate between the host and the global names both
                    // readings' tables (review sol r6: a candidate names the
                    // table it may mean).
                    let with_globals = |mut names: Vec<String>| -> Vec<String> {
                        // The global's table as the lookup names it (the
                        // declaration's text keeps its quotes).
                        for t in r.var_tables.iter().flatten() {
                            for n in lookup_names(&[&tables.lookup(&ObjRef::spelled(t), ctx)]) {
                                if !names.iter().any(|m| field_key(m) == field_key(&n)) {
                                    names.push(n);
                                }
                            }
                        }
                        names
                    };
                    // `V` read on a host whose field list holds it `hh`: a host
                    // field `V` binds before a global of that name; with no
                    // global `V` the bare name `V` is read on the host; else
                    // the global's table. A host that may have `V` never lets
                    // the global confirm (review sol r2, r3, r4): `shadow` is
                    // the global's candidate reason.
                    let precedence = |hh: Holds,
                                      host_v: Verdict,
                                      shadow: DeclCandidate,
                                      names: Vec<String>|
                     -> Verdict {
                        match hh {
                            Holds::Yes => host_v,
                            Holds::No if r.var_tables.is_empty() && host_v != Verdict::No => host_v,
                            Holds::No => var_reading(),
                            _ if host_v != Verdict::No => host_v,
                            _ => match var_reading() {
                                Verdict::Match { .. } => Verdict::Candidate(shadow, names),
                                v => v,
                            },
                        }
                    };
                    // One arm (one source table), implicit `with` in effect.
                    let arm_implicit = |look: &Lookup<'m>| -> Verdict {
                        let hh = host_holds(look, var, ask.incomplete, &ask.unsure, ctx);
                        let host_v = if ask.names_f(var) {
                            ask.judge(look, var, ctx)
                        } else {
                            Verdict::No
                        };
                        // The global's reason, a label only: two apps' tables
                        // that differ on `V`, a host reference that is not one
                        // name, a namespace not decided, else a list not known
                        // in full.
                        let shadow = match look {
                            Lookup::Ambiguous(_)
                                if holds(look, var, false, &ask.unsure, ctx) == Holds::Yes =>
                            {
                                DeclCandidate::TableAmbiguous
                            }
                            Lookup::None(r) if !r.readable() => DeclCandidate::TableNotResolved,
                            Lookup::Unchecked(_) => DeclCandidate::NamespaceNotDecided,
                            _ => DeclCandidate::FieldListIncomplete,
                        };
                        let names = || with_globals(lookup_names(&[look]));
                        // The host's `V` declared in `#if` arms only (sol r10,
                        // finding 1), or a field list an extension by number or
                        // qualified name may have left wrong (sol r11, finding
                        // 4): with the host field `V`, the host field binds;
                        // without it, the global. Both are read; they must
                        // agree to confirm.
                        // One rule for the first (sol r13 finding 3, Fable r13
                        // findings 2 and 3): a host field `V` only some builds
                        // declare leaves `V` something else in the others (a
                        // global, a base page's `protected var`, a procedure, a
                        // built-in), so a reading that names the field either
                        // way is never confirmed, whatever that other binding is.
                        if let Lookup::One(t) = look
                            && (field_in_some_builds(t, var, ctx)
                                || ask.unsure.in_some_copies(t, var))
                        {
                            let with = precedence(Holds::Yes, host_v.clone(), shadow, names());
                            let without = var_reading();
                            return match (with, without) {
                                (Verdict::No, Verdict::No) => Verdict::No,
                                // The host field is not the one asked, and
                                // the other binding is itself not decided
                                // (an inherited variable of a type the
                                // engine cannot see): its own candidate,
                                // naming no wrong table.
                                (Verdict::No, w @ Verdict::Candidate(..)) => w,
                                _ => Verdict::Candidate(
                                    DeclCandidate::HostFieldDiffersByArm,
                                    names(),
                                ),
                            };
                        }
                        let two_way = match look {
                            Lookup::One(t)
                                if !r.var_tables.is_empty()
                                    && ask.unsure.holds(t, var, ctx) == Holds::Maybe =>
                            {
                                Some(DeclCandidate::ExtensionBaseNotDecided)
                            }
                            _ => None,
                        };
                        if let Some(reason) = two_way {
                            let with = precedence(Holds::Yes, host_v.clone(), shadow, names());
                            let without = precedence(Holds::No, Verdict::No, shadow, names());
                            return if with == without {
                                with
                            } else {
                                Verdict::Candidate(reason, names())
                            };
                        }
                        precedence(hh, host_v, shadow, names())
                    };
                    // Implicit `with` off (the app's `NoImplicitWith`, or
                    // `#pragma implicitwith disable`): `V` is never the host's
                    // field. Not known whether it is (a pragma switching inside
                    // the object, Fable r15): both readings, which must agree.
                    let arm = |look: &Lookup<'m>| -> Verdict {
                        if d.no_implicit_with {
                            return var_reading();
                        }
                        let v = arm_implicit(look);
                        if d.implicit_with_not_known && v != var_reading() {
                            return Verdict::Candidate(
                                DeclCandidate::ImplicitWithNotDecided,
                                with_globals(lookup_names(&[look])),
                            );
                        }
                        v
                    };
                    match &host {
                        Host::Arms(looks, false) if looks.len() == 1 => arm(&looks[0]),
                        Host::Arms(looks, absent) => {
                            // A build without a host reads the global
                            // (review sol r9, finding 1).
                            let vs: Vec<Verdict> = looks
                                .iter()
                                .map(arm)
                                .chain(absent.then(&var_reading))
                                .collect();
                            if vs.iter().all(|v| matches!(v, Verdict::Match { .. })) {
                                Verdict::Match { implied: false }
                            } else if vs.iter().all(|v| *v == Verdict::No) {
                                Verdict::No
                            } else {
                                Verdict::Candidate(
                                    DeclCandidate::SourceTableDiffersByArm,
                                    with_globals(lookup_names(&looks.iter().collect::<Vec<_>>())),
                                )
                            }
                        }
                        // A host the engine cannot name (review sol r4,
                        // finding 3): it may have the field `V`.
                        Host::Unresolved(c) if !d.no_implicit_with => {
                            let host_v = if ask.names_f(var) {
                                Verdict::Candidate(*c, vec![])
                            } else {
                                Verdict::No
                            };
                            precedence(Holds::Maybe, host_v, *c, with_globals(vec![]))
                        }
                        // No host, or one that cannot bind a bare name: the
                        // global's table.
                        _ => var_reading(),
                    }
                }
                RefTarget::Dotted { segments } => {
                    let n = segments.len();
                    let is_relation = r.row.kind == DeclRefKind::TableRelationTarget;
                    // The table reading: the target is a table (a relation: its key).
                    let read_a = |a: &Lookup<'m>| match a {
                        Lookup::One(t) if is_relation => ask.primary_key(t),
                        // A table name two apps declare: a candidate when one of
                        // them is the asked table and its key holds the field.
                        Lookup::Ambiguous(ts)
                            if is_relation
                                && ts.iter().any(|t| ask.primary_key(t) != Verdict::No) =>
                        {
                            Verdict::Candidate(
                                DeclCandidate::TableAmbiguous,
                                ts.iter().map(|t| t.name.clone()).collect(),
                            )
                        }
                        // Only table extensions' stubs carry the name: their key
                        // is not known, so any field of them may be in it.
                        Lookup::StubOnly(ts, open)
                            if is_relation
                                && (*open || ask.incomplete)
                                && ts.iter().any(|t| ask.is_table(t)) =>
                        {
                            Verdict::Candidate(
                                DeclCandidate::FieldListIncomplete,
                                lookup_names(&[a]),
                            )
                        }
                        // Tables of the name not shown to be the one meant
                        // (sol r10): a candidate where the asked one's key may
                        // hold the field.
                        Lookup::Unchecked(ts)
                            if is_relation
                                && ts.iter().any(|t| ask.primary_key(t) != Verdict::No) =>
                        {
                            Verdict::Candidate(
                                DeclCandidate::NamespaceNotDecided,
                                ts.iter().map(|t| t.name.clone()).collect(),
                            )
                        }
                        _ => Verdict::No,
                    };
                    // The same readings as the `where` rows', met by `combine`.
                    let rs = readings(&tables, segments, function, ctx, &ask.unsure);
                    let verdicts = rs
                        .iter()
                        .map(|x| {
                            // A table not loaded is never the asked one
                            // (`judge`): its reading stays in play, with No.
                            let v = match x.read {
                                Read::Table => read_a(&x.look),
                                Read::Field => ask.judge(&x.look, &segments[n - 1], ctx),
                            };
                            (x.holds, v)
                        })
                        .collect();
                    let names = || lookup_names(&rs.iter().map(|x| &x.look).collect::<Vec<_>>());
                    combine(verdicts, names).unwrap_or_else(|| {
                        match rs.iter().find(|x| x.read == Read::Field) {
                            // No reading in play: it may be field F of a table
                            // not loaded.
                            Some(x) => match ask.judge(&x.look, &segments[n - 1], ctx) {
                                Verdict::Match { .. } => Verdict::No,
                                v => v,
                            },
                            None => Verdict::No,
                        }
                    })
                }
                RefTarget::InTarget {
                    segments,
                    field: name,
                } => {
                    if !ask.names_f(name) {
                        Verdict::No
                    } else {
                        // Field `name` of each reading's table, met by `combine`
                        // (review sol r4, finding 2: a reading that may not
                        // apply leaves its filter a candidate).
                        let rs = readings(&tables, segments, function, ctx, &ask.unsure);
                        let verdicts = rs
                            .iter()
                            .map(|x| (x.holds, ask.judge(&x.look, name, ctx)))
                            .collect();
                        let names =
                            || lookup_names(&rs.iter().map(|x| &x.look).collect::<Vec<_>>());
                        // No reading in play: the field reading's table (else the
                        // table reading's) says why.
                        combine(verdicts, names).unwrap_or_else(|| match rs.last() {
                            Some(x) => ask.judge(&x.look, name, ctx),
                            None => Verdict::Candidate(DeclCandidate::TableNotResolved, vec![]),
                        })
                    }
                }
                RefTarget::LinkedPage {
                    pages: texts,
                    field: name,
                } => {
                    if !ask.names_f(name) {
                        Verdict::No
                    } else {
                        let run_object =
                            r.row.detail.link == Some(al_syntax::ir::LinkKind::RunPageLink);
                        linked_page(
                            ask,
                            &tables,
                            texts,
                            run_object,
                            name,
                            ctx,
                            &find_page,
                            &page_tables,
                            &ctx_of,
                        )
                    }
                }
            };
            let (candidate, implied) = match verdict {
                Verdict::No => continue,
                Verdict::Match { implied } => (None, implied),
                Verdict::Candidate(c, t) => (Some((c, t)), false),
            };
            rows.push(DeclRow {
                object: o,
                r,
                role,
                candidate,
                implied_primary_key: implied,
            });
        }
    }
    search.dependency_source_apps = source_apps.len();
    search.symbol_only_apps = symbol_apps.difference(&source_apps).count();
    rows.sort_by(|a, b| {
        let key = |x: &DeclRow<'_>| {
            (
                super::effect_query_cli::object_display(&x.object.object_type, &x.object.name),
                x.r.anchor.source_unit_id.to_string(),
                x.r.anchor.start_line,
                x.r.anchor.start_column,
                x.r.row.kind,
            )
        };
        key(a).cmp(&key(b))
    });
    DeclAnswer { rows, search }
}

/// A link's left side: field `name` of the linked page's source table.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn linked_page<'m>(
    ask: &Ask<'_>,
    tables: &Tables<'m>,
    texts: &[Box<str>],
    run_object: bool,
    name: &str,
    ctx: RefCtx<'_>,
    find_page: &dyn Fn(&ObjRef, RefCtx<'_>) -> Result<(&'m ModelObject, bool), DeclCandidate>,
    page_tables: &dyn Fn(&ModelObject) -> (Vec<ObjRef>, bool),
    ctx_of: &dyn Fn(&'m ModelObject) -> RefCtx<'m>,
) -> Verdict {
    // A `RunObject` (`run_object`) names its kind (`Page "X"`); a part target is a
    // page name only: never split at a kind word.
    const OTHER_KINDS: &[&str] = &["codeunit", "report", "xmlport", "query", "table"];
    let mut names: Vec<ObjRef> = Vec::new();
    // An arm whose `RunObject` is another object kind: no page to link there
    // (spec §4.4), but the arm is still one of the link's readings (review
    // sol r5, finding 2), so the page arm alone never confirms.
    let mut other_kind_arm = false;
    for t in texts {
        let t = t.trim();
        let (head, rest) = t.split_once(char::is_whitespace).unwrap_or((t, ""));
        let r = if run_object && t.is_empty() {
            // The lowerer's mark for a build with no `RunObject` at all
            // (review sol r6, finding 4): it links no page either.
            other_kind_arm = true;
            continue;
        } else if !run_object {
            // A part target as written, its namespace checked as a `RunObject`'s (ENG-1302).
            ObjRef::spelled(t)
        } else if head.eq_fold_identifier("page") && !rest.is_empty() {
            // `Page Ns."P"`, `Page Ns.P`: the raw property text, quotes kept,
            // typed from its spelling with its qualifier (review Fable r7,
            // sol r7, sol r9: `page "50370"` is no page number; sol r10: the
            // qualifier is checked against the page's namespace).
            ObjRef::spelled(rest.trim())
        } else if !OTHER_KINDS.iter().any(|k| head.eq_fold_identifier(k)) || rest.is_empty() {
            ObjRef::spelled(t)
        } else {
            other_kind_arm = true;
            continue;
        };
        if !names.iter().any(|n| n.key() == r.key()) {
            names.push(r);
        }
    }
    match names.as_slice() {
        [] => Verdict::No,
        [one] => {
            let (page, certain) = match find_page(one, ctx) {
                Ok(p) => p,
                Err(c) => return Verdict::Candidate(c, vec![]),
            };
            // The page found is not shown to be the one linked: the real one
            // (a missing package's) may have any source table, the asked one
            // too, so its own table neither confirms nor rules out (review sol
            // r10; r11, finding 2: a No from it was a wrong drop).
            // ENG-1302: nor is a part's page, where the app that isn't loaded may have the one meant.
            let whole = !run_object && matches!(one, ObjRef::Name(_, Some(_)));
            let sure = (ctx.scope).is_none_or(|s| !whole || s.surely_names(ctx.app, &page.id));
            if !certain || !sure {
                return Verdict::Candidate(DeclCandidate::NamespaceNotDecided, vec![]);
            }
            let (srcs, absent) = page_tables(page);
            let keys: BTreeSet<String> = srcs.iter().map(ObjRef::key).collect();
            // A build where the linked page sets no source table links no
            // field there (review sol r9, finding 1).
            let other_kind_arm = other_kind_arm || absent;
            match keys.len() {
                0 => Verdict::Candidate(DeclCandidate::LinkedPageNotResolved, vec![]),
                1 => {
                    // The linked page's source table, read where that page is
                    // written.
                    let look = tables.lookup(&srcs[0], ctx_of(page));
                    match ask.judge(&look, name, ctx) {
                        Verdict::Match { .. } if other_kind_arm => Verdict::Candidate(
                            DeclCandidate::LinkedPageDiffersByArm,
                            lookup_names(&[&look]),
                        ),
                        v => v,
                    }
                }
                _ => Verdict::Candidate(DeclCandidate::LinkedPageDiffersByArm, vec![]),
            }
        }
        _ => Verdict::Candidate(DeclCandidate::LinkedPageDiffersByArm, vec![]),
    }
}

/// The JSON `searched.kinds` of the declared section.
pub const DECLARED_KINDS: &[&str] = &[
    "column",
    "request-page-column",
    "calc-formula-source",
    "calc-formula-filter",
    "calc-formula-filter-value",
    "table-relation-target",
    "table-relation-filter",
    "table-relation-filter-value",
    "table-relation-condition",
    "link-filter",
    "link-value",
];

/// The declared kinds the first landing does not search (spec §3.2, card F1): the
/// JSON `kinds` arrays; [`kinds_not_searched`] is the same list as text.
pub const KINDS_NOT_SEARCHED_LIST: &[&str] = &[
    "report, query and XMLport columns and links",
    "table views",
    "field groups",
    "DataCaptionFields",
    "SumIndexFields",
    "CaptionClass",
];

/// [`KINDS_NOT_SEARCHED_LIST`] as one phrase (the human texts, the `what` words).
#[must_use]
pub fn kinds_not_searched() -> String {
    KINDS_NOT_SEARCHED_LIST.join(", ")
}

/// The `notSearched` entries of the declared section, also appended to
/// `payload.search.notSearched` (spec §5.1). `cross_app`: dependency source is
/// in the model.
#[must_use]
pub fn not_searched_entries(search: &DeclSearch, cross_app: bool) -> Vec<Value> {
    let mut v = vec![json!({
        "kind": "declared-kinds-not-searched",
        "what": kinds_not_searched(),
    })];
    if !cross_app {
        v.push(json!({
            "kind": "dependency-declarations",
            "what": "dependency objects (none in the model: single-app, or no dependency)",
        }));
    } else if search.symbol_only_apps > 0 {
        v.push(json!({
            "kind": "symbol-only-dependency-declarations",
            "apps": search.symbol_only_apps,
            "what": "their symbols carry these properties as text; not parsed yet",
        }));
    }
    if search.not_read > 0 {
        v.push(json!({"kind": "declarations-not-read", "values": search.not_read}));
    }
    v
}

/// The human words of [`DeclRow::r`]'s kind.
fn kind_words(k: DeclRefKind) -> &'static str {
    match k {
        DeclRefKind::Column => "column",
        DeclRefKind::RequestPageColumn => "request-page column",
        DeclRefKind::CalcFormulaSource => "CalcFormula source",
        DeclRefKind::CalcFormulaFilter => "CalcFormula filter",
        DeclRefKind::CalcFormulaFilterValue => "CalcFormula filter value",
        DeclRefKind::TableRelationTarget => "TableRelation target",
        DeclRefKind::TableRelationFilter => "TableRelation filter",
        DeclRefKind::TableRelationFilterValue => "TableRelation filter value",
        DeclRefKind::TableRelationCondition => "TableRelation condition",
        DeclRefKind::LinkFilter => "link filter",
        DeclRefKind::LinkValue => "link value",
    }
}

fn via_words(v: Via, var: Option<&str>) -> String {
    match v {
        Via::Rec => "[Rec]".to_string(),
        Via::Bare => "[bare name]".to_string(),
        Via::Variable => format!("[variable {}]", var.unwrap_or("")),
        Via::InExpression => "[in an expression]".to_string(),
        Via::InCallArgument => "[in a call argument]".to_string(),
    }
}

/// Counts of the declared section.
struct Counts {
    references: usize,
    candidates: usize,
    by_kind: BTreeMap<DeclRefKind, usize>,
    by_reason: BTreeMap<DeclCandidate, usize>,
    objects: usize,
}

fn counts(a: &DeclAnswer<'_>) -> Counts {
    let mut by_kind = BTreeMap::new();
    let mut by_reason = BTreeMap::new();
    let mut objects = BTreeSet::new();
    let mut candidates = 0;
    for r in &a.rows {
        match &r.candidate {
            None => {
                objects.insert(&r.object.id);
                *by_kind.entry(r.r.row.kind).or_insert(0) += 1;
            }
            Some((c, _)) => {
                candidates += 1;
                *by_reason.entry(*c).or_insert(0) += 1;
            }
        }
    }
    Counts {
        references: a.rows.len() - candidates,
        candidates,
        by_kind,
        by_reason,
        objects: objects.len(),
    }
}

/// `payload.declaredReferences` (query) and `field.declaredReferences`
/// (explain): one builder (spec §5.1, §5.3). `from_label`: `--from` was given.
#[must_use]
pub fn section_json(a: &DeclAnswer<'_>, cross_app: bool, from_scoped: bool) -> Value {
    let c = counts(a);
    let rows: Vec<Value> = a
        .rows
        .iter()
        .map(|d| {
            let r = &d.r.row;
            json!({
                "kind": r.kind.as_str(),
                "object": super::effect_query_cli::object_display(&d.object.object_type, &d.object.name),
                "objectId": d.object.id,
                "role": d.role.as_str(),
                "holder": r.holder,
                "via": r.via.map(Via::as_str),
                "site": {
                    "file": d.r.anchor.source_unit_id.to_string(),
                    "line": d.r.anchor.start_line + 1,
                    "column": d.r.anchor.start_column,
                    "role": "declaration",
                },
                "conditional": r.conditional,
                "candidate": d.candidate.as_ref().map(|(c, t)| json!({"reason": c.as_str(), "tables": t})),
                "detail": {
                    "function": r.detail.function.map(al_syntax::ir::CalcFunction::as_str),
                    "branch": r.detail.branch.map(|b| b.0),
                    "branches": r.detail.branch.map(|b| b.1),
                    "condition": r.detail.condition,
                    "implied": d.implied_primary_key.then_some("primary-key"),
                    "form": r.detail.form.map(al_syntax::ir::ValueForm::as_str),
                    "link": r.detail.link.map(al_syntax::ir::LinkKind::as_str),
                },
            })
        })
        .collect();
    let mut v = json!({
        "statement": "declared references are metadata (page columns, CalcFormula, TableRelation, page links): not runtime reads or writes",
        "searched": {
            "workspaceObjects": a.search.workspace_objects,
            "dependencyObjects": a.search.dependency_objects,
            "dependencySourceApps": a.search.dependency_source_apps,
            "kinds": DECLARED_KINDS,
        },
        "notSearched": not_searched_entries(&a.search, cross_app),
        "counts": {
            "references": c.references,
            "candidates": c.candidates,
            "byKind": c.by_kind.iter().map(|(k, n)| (k.as_str().to_string(), json!(n))).collect::<serde_json::Map<_, _>>(),
            "candidatesByReason": c.by_reason.iter().map(|(k, n)| (k.as_str().to_string(), json!(n))).collect::<serde_json::Map<_, _>>(),
            "objects": c.objects,
            "notRead": a.search.not_read,
        },
        "rows": rows,
    });
    if from_scoped {
        v["scope"] = json!("not scoped by --from: declarations are not code");
    }
    if !a.search.packages_not_loaded.is_empty() {
        v["packagesNotLoaded"] = json!({
            "statement": "a dependency package is not loaded: answers it could change (a field an extension there may add, a better namespace tier there) are candidates",
            "warnings": a.search.packages_not_loaded,
        });
    }
    v
}

/// The words of the section's searched / not-searched sentence.
#[must_use]
pub fn search_words(a: &DeclAnswer<'_>, cross_app: bool) -> (String, String) {
    let sum = |m: &BTreeMap<String, usize>, kinds: &[&str]| -> usize {
        kinds.iter().map(|k| m.get(*k).copied().unwrap_or(0)).sum()
    };
    let n =
        |k: usize, one: &str, many: &str| crate::engine::l5::routine_rollup::plural(k, one, many);
    let s = &a.search;
    let mut searched = vec![
        n(
            sum(&s.workspace_objects, &["Page", "PageExtension"]),
            "workspace page or page extension",
            "workspace pages and page extensions",
        ),
        n(
            sum(&s.workspace_objects, &["Table", "TableExtension"]),
            "table or table extension",
            "tables and table extensions",
        ),
        n(
            sum(&s.workspace_objects, &["Report", "ReportExtension"]),
            "report request page",
            "report request pages",
        ),
    ];
    if cross_app && s.dependency_source_apps > 0 {
        searched.push(format!(
            "dependency source of {}",
            n(s.dependency_source_apps, "app", "apps")
        ));
    }
    let mut not = Vec::new();
    if !cross_app {
        not.push(
            "dependency objects (none in the model: single-app, or no dependency)".to_string(),
        );
    } else if s.symbol_only_apps > 0 {
        not.push(format!(
            "{} (its symbols carry these properties as text; not parsed yet)",
            n(
                s.symbol_only_apps,
                "symbol-only dependency",
                "symbol-only dependencies"
            )
        ));
    }
    not.push(kinds_not_searched());
    if s.not_read > 0 {
        not.push(format!("{} not read", n(s.not_read, "value", "values")));
    }
    if !s.packages_not_loaded.is_empty() {
        not.push(format!(
            "what a package not loaded may hold, so answers it could change are candidates ({})",
            s.packages_not_loaded.join("; ")
        ));
    }
    (searched.join(", "), not.join("; "))
}

/// The one summary line (`query touches` and `explain`, spec §5.2, §5.3):
/// `<n> in <k> objects — column 3, …; candidates: 1 (…)`, or the empty
/// inventory's `no declared reference observed (searched: …; not searched: …)`.
#[must_use]
pub fn summary_words(a: &DeclAnswer<'_>, cross_app: bool) -> String {
    let c = counts(a);
    if a.rows.is_empty() {
        let (s, n) = search_words(a, cross_app);
        return format!("no declared reference observed (searched: {s}; not searched: {n})");
    }
    let kinds: Vec<String> = c
        .by_kind
        .iter()
        .map(|(k, n)| format!("{} {n}", kind_words(*k)))
        .collect();
    let mut s = format!(
        "{} in {}",
        c.references,
        crate::engine::l5::routine_rollup::plural(c.objects, "object", "objects")
    );
    if !kinds.is_empty() {
        s += &format!(" — {}", kinds.join(", "));
    }
    if c.candidates > 0 {
        let by: Vec<String> = c
            .by_reason
            .iter()
            .map(|(r, n)| format!("{} {n}", r.as_str()))
            .collect();
        s += &format!("; candidates: {} ({})", c.candidates, by.join(", "));
    }
    s
}

/// One human row: `Page "Y Card": column "Customer No." ws:src/YCard.al:23 [Rec]`.
#[must_use]
pub fn row_words(d: &DeclRow<'_>) -> String {
    let r = &d.r.row;
    let obj = super::effect_query_cli::object_display(&d.object.object_type, &d.object.name);
    let holder_word = match r.kind {
        DeclRefKind::Column | DeclRefKind::RequestPageColumn => "",
        DeclRefKind::LinkFilter | DeclRefKind::LinkValue => "",
        _ => "field ",
    };
    let mut s = match r.kind {
        DeclRefKind::Column | DeclRefKind::RequestPageColumn => {
            format!("{obj}: {} \"{}\"", kind_words(r.kind), r.holder)
        }
        DeclRefKind::LinkFilter | DeclRefKind::LinkValue => format!(
            "{obj}: {} \"{}\" {}",
            r.detail
                .link
                .map_or("link", al_syntax::ir::LinkKind::as_str),
            r.holder,
            kind_words(r.kind).trim_start_matches("link ")
        ),
        DeclRefKind::CalcFormulaSource
        | DeclRefKind::CalcFormulaFilter
        | DeclRefKind::CalcFormulaFilterValue => format!(
            "{obj}: {holder_word}\"{}\" CalcFormula {}{}",
            r.holder,
            r.detail
                .function
                .map(|f| format!("{} ", f.as_str()))
                .unwrap_or_default(),
            kind_words(r.kind).trim_start_matches("CalcFormula ")
        ),
        _ => format!(
            "{obj}: {holder_word}\"{}\" {}",
            r.holder,
            kind_words(r.kind)
        ),
    };
    if let Some((k, n)) = r.detail.branch {
        s += &format!(", branch {k} of {n}");
        if let Some(c) = &r.detail.condition {
            s += &format!(" (if {c})");
        }
    }
    if d.implied_primary_key {
        s += " (the table's primary key)";
    }
    if let Some(f) = r
        .detail
        .form
        .filter(|f| *f != al_syntax::ir::ValueForm::Field)
    {
        s += &format!(" [field({})]", f.as_str());
    }
    s += &format!(
        " {}:{}",
        d.r.anchor.source_unit_id,
        d.r.anchor.start_line + 1
    );
    if let Some(v) = r.via {
        let var = match &r.target {
            RefTarget::Variable { var, .. } => Some(&**var),
            _ => None,
        };
        s += &format!(" {}", via_words(v, var));
    }
    if r.conditional {
        s += " (in an #if arm)";
    }
    if let Some((c, _)) = &d.candidate {
        s += &format!(" [candidate: {}]", c.as_str());
    }
    s
}

/// The folded human rows: at most 10 per object and 30 in all (text only; the
/// JSON lists every row), each fold said.
#[must_use]
pub fn folded_rows(a: &DeclAnswer<'_>) -> Vec<String> {
    let mut out = Vec::new();
    let mut per: BTreeMap<&str, usize> = BTreeMap::new();
    let mut hidden = 0usize;
    for d in &a.rows {
        let n = per.entry(d.object.id.as_str()).or_insert(0);
        *n += 1;
        if *n > 10 || out.len() >= 30 {
            hidden += 1;
            continue;
        }
        out.push(row_words(d));
    }
    if hidden > 0 {
        out.push(format!(
            "… and {} (every row: --format json)",
            crate::engine::l5::routine_rollup::plural(hidden, "more row", "more rows")
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readings_of_a_function_target() {
        assert!(ends_in_field(Some("sum")));
        assert!(ends_in_field(Some("lookup")));
        assert!(!ends_in_field(Some("count")));
        assert!(!ends_in_field(None));
    }
}
