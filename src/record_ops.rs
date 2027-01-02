//! The AL record operations both engines recognise -- ONE table.
//!
//! The legacy L2 walk (`program::body::record_op`, which re-exports this) and the
//! program extractor (`program::resolve::extract`) used to keep their own
//! copies, and the extractor's was a hand copy that drifted: it lacked
//! `rename` (#9). The table lives at the crate root because it is a fact about
//! AL, not about either engine, and `program::resolve` must not import
//! `engine::l2`/`engine::l3` (`resolve_module_has_no_stray_engine_l3_l2_imports`).

/// The element type of an `array[N, ...] of T` type text: `T`. `None` for any
/// other type text. One definition for the body walk, the resolver's site
/// extraction and receiver typing (ENG-12: an array of records is a record
/// receiver through its element, `Recs[1].FindFirst()`).
pub fn array_element_type(ty: &str) -> Option<&str> {
    let t = ty.trim();
    if !t.get(..5)?.eq_ignore_ascii_case("array") {
        return None;
    }
    let close = t.find(']')?;
    let rest = t[close + 1..].trim_start();
    if !rest.get(..2)?.eq_ignore_ascii_case("of") {
        return None;
    }
    let element = rest[2..].trim();
    (!element.is_empty() && rest[2..].starts_with(char::is_whitespace)).then_some(element)
}

/// A declared type as a record receiver sees it: an array's element type, else
/// the type itself (ENG-12).
pub fn receiver_type_of(ty: &str) -> &str {
    array_element_type(ty).unwrap_or(ty)
}

/// The variable a record-op receiver expression names: `X` for `X` and for an
/// array element `X[i]` (ENG-12, L36); `this.x` (the `this.` key, the member
/// unquoted) for an object global through `this` (`this.X`, `this."X"`,
/// `this.X[i]`; ENG-12 gate: CDO's dependencies use it), which the receiver
/// sets hold only for a record global no parameter, local or return value of
/// the routine shadows ([`this_key`]). Parentheses around the receiver are read
/// through (`(X)` is `X`, ENG-178). `None` for any other shape (a call result,
/// another member). Shared by both engines so they classify the same calls.
pub fn receiver_variable(
    ir: &al_syntax::ir::Ir,
    e: al_syntax::ir::ExprId,
) -> Option<std::borrow::Cow<'_, str>> {
    use al_syntax::ir::ExprKind;
    use std::borrow::Cow;
    let named = |e: al_syntax::ir::ExprId| match &ir.expr(e).kind {
        ExprKind::Identifier(x) | ExprKind::QuotedIdentifier(x) => Some(Cow::Borrowed(x.as_str())),
        ExprKind::Member { object, member, .. } if is_this(ir, *object) => {
            let m = member.trim();
            let m = m
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or(m);
            Some(Cow::Owned(this_key(m)))
        }
        _ => None,
    };
    // ENG-178 (Fable r2 on ENG-173): `(X).Modify()` is `X.Modify()`: parentheses around the
    // receiver change nothing, so both engines read through them.
    let mut e = e;
    while let ExprKind::Parenthesized(inner) = &ir.expr(e).kind {
        e = *inner;
    }
    match &ir.expr(e).kind {
        ExprKind::Index { base, .. } => named(*base),
        _ => named(e),
    }
}

/// The receiver-set key of an object global `name` reached through `this`
/// (`this.<name>`, the name as written; callers fold it as they fold names).
pub fn this_key(name: &str) -> String {
    format!("this.{name}")
}

/// Whether `e` is the `this` keyword (the object instance).
pub fn is_this(ir: &al_syntax::ir::Ir, e: al_syntax::ir::ExprId) -> bool {
    matches!(&ir.expr(e).kind, al_syntax::ir::ExprKind::Identifier(t) if t.eq_ignore_ascii_case("this"))
}

/// Whether the record method (lowercase) is a record operation that reads, writes
/// or locks a table. ENG-479: derived from [`record_builtin_access`], so a new
/// writer cannot be left out (it was a hand list without the link family and
/// `Truncate`).
pub fn touches_table(method_lc: &str) -> bool {
    record_op_type(method_lc).is_some()
        && matches!(
            record_builtin_access(method_lc),
            Some(DbAccess::Read | DbAccess::Write(_) | DbAccess::Lock)
        )
}

/// A record-op receiver's text as both engines key it: an object global
/// through `this` without the `this.` (`this.G` and `G` are one record: a
/// `this.X` receiver is classified only when no local shadows `X`, ENG-12
/// review); an indexed receiver without whitespace outside quotes
/// (`Recs[ 1 ]` and `Recs[1]` are one element); parentheses around the whole
/// text dropped (`(Rec)` is `Rec`, as [`receiver_variable`] reads it, ENG-178);
/// any other text unchanged.
pub fn receiver_key_text(t: &str) -> String {
    let mut t = t.trim_start();
    while let Some(inner) = t
        .trim_end()
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        && encloses_all(inner)
    {
        t = inner.trim();
    }
    let t = match t.get(..5) {
        Some(p) if p.eq_ignore_ascii_case("this.") => t[5..].trim_start(),
        _ => t,
    };
    if !t.contains('[') {
        return t.to_string();
    }
    let mut out = String::with_capacity(t.len());
    let mut quoted = false;
    for c in t.chars() {
        if c == '"' {
            quoted = !quoted;
        } else if c.is_whitespace() && !quoted {
            continue;
        }
        out.push(c);
    }
    out
}

/// Whether `s` (the text inside an outer `(`…`)`) never closes that outer
/// parenthesis early: `A) + (B` does, so `(A) + (B)` is not one parenthesised
/// whole. Parentheses inside quotes do not count.
fn encloses_all(s: &str) -> bool {
    let (mut depth, mut quoted) = (0i32, false);
    for c in s.chars() {
        match c {
            '"' => quoted = !quoted,
            '(' if !quoted => depth += 1,
            ')' if !quoted => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0
}

/// Canonical record-op name (lowercase) → properly-cased RecordOpType.
pub fn record_op_type(method_lc: &str) -> Option<&'static str> {
    Some(match method_lc {
        "findset" => "FindSet",
        "findfirst" => "FindFirst",
        "findlast" => "FindLast",
        "find" => "Find",
        "get" => "Get",
        // ENG-12 (L35): reads the record by its SystemId, as `Get` does.
        "getbysystemid" => "GetBySystemId",
        "calcfields" => "CalcFields",
        "calcsums" => "CalcSums",
        "testfield" => "TestField",
        "modify" => "Modify",
        "modifyall" => "ModifyAll",
        "insert" => "Insert",
        "delete" => "Delete",
        "deleteall" => "DeleteAll",
        // A write: changes the primary key and commits it. Measured on BC 28
        // (#9): fires OnRename only, never OnModify; takes no RunTrigger.
        "rename" => "Rename",
        "setloadfields" => "SetLoadFields",
        "addloadfields" => "AddLoadFields",
        "setrange" => "SetRange",
        "setfilter" => "SetFilter",
        "setcurrentkey" => "SetCurrentKey",
        "reset" => "Reset",
        "copy" => "Copy",
        "transferfields" => "TransferFields",
        "validate" => "Validate",
        "init" => "Init",
        "next" => "Next",
        "count" => "Count",
        "countapprox" => "CountApprox",
        "isempty" => "IsEmpty",
        "locktable" => "LockTable",
        // ENG-479: writes the receiver's own table, all rows in its filter
        // (measured on BC 28.4: rows 3 -> 0, a write pending at a checked run).
        "truncate" => "Truncate",
        // ENG-479: the link family writes the Record Link table, not the
        // receiver's ([`writes_record_link`]).
        "addlink" => "AddLink",
        "copylinks" => "CopyLinks",
        "deletelink" => "DeleteLink",
        "deletelinks" => "DeleteLinks",
        _ => return None,
    })
}

/// The Record Link system table (2000000068): where the link and note family
/// writes.
pub const RECORD_LINK_TABLE_NUMBER: i64 = 2_000_000_068;

/// The Tenant Media system table (2000000184): where a Media / MediaSet import
/// writes (ENG-464, `member_catalog::builtin_imports_media`).
pub const TENANT_MEDIA_TABLE_NUMBER: i64 = 2_000_000_184;

/// ENG-479: a record operation (as [`record_op_type`] spells it) that writes the
/// Record Link table instead of the receiver's own table.
pub fn writes_record_link(op: &str) -> bool {
    matches!(op, "AddLink" | "CopyLinks" | "DeleteLink" | "DeleteLinks")
}

/// ENG-479: a Record Link write that happens whatever the receiver's temporary
/// state. Measured on BC 28.4: a temporary record's links are the real table's
/// rows for its key, so `AddLink`, `DeleteLink` and `DeleteLinks` on a
/// temporary record write them; `CopyLinks` onto a temporary target writes
/// nothing, so it keeps the receiver's state.
pub fn link_write_ignores_temp(op: &str) -> bool {
    matches!(op, "AddLink" | "DeleteLink" | "DeleteLinks")
}

/// What a `Record` / `RecordRef` builtin does to the database (ENG-479).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DbAccess {
    /// Works on the variable in memory only.
    None,
    /// Reads, never writes.
    Read,
    /// Writes a table; [`record_op_type`] lists it, so the body walk emits it
    /// as a record operation.
    Write(Written),
    /// `LockTable`: a write transaction once a read follows (ENG-22).
    Lock,
}

/// The table a [`DbAccess::Write`] writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    /// The receiver's own table.
    OwnTable,
    /// The Record Link table ([`RECORD_LINK_TABLE_NUMBER`]).
    RecordLink,
}

/// ENG-479: the database access of every `Record` and `RecordRef` builtin of the
/// member catalog (`member_catalog`'s contract test holds it total), by its
/// lowercase name. `None` for a name that is no such builtin.
///
/// Measured on BC 28.4 (a checked `Codeunit.Run` after the call fails iff a
/// write is pending; the probe is named in the CHANGELOG's ENG-479 entry), on
/// `Record` and `RecordRef`: the writes `AddLink`, `CopyLinks`, `DeleteLink`,
/// `DeleteLinks`, `Truncate`, `Modify` (control); no write for `ChangeCompany`,
/// `LoadFields`, `SetPermissionFilter`, `ReadPermission`, `WritePermission`,
/// `Open`, `HasLinks`, `Mark`, `ClearMarks`, `CountApprox`, `Consistent`, `Get`
/// (control). `Consistent(false)` writes nothing, though a checked run after it
/// fails (ENG-480). Every other name is classed by its documented meaning:
/// the record operations the engine already modelled (`Find*`, `Insert`, …),
/// and the filter, key, field, metadata and in-memory members. `Validate`
/// assigns and checks the table relation (a read); its `OnValidate` code is a
/// call edge of its own. `ChangeCompany` checks the company exists.
pub fn record_builtin_access(method_lc: &str) -> Option<DbAccess> {
    use DbAccess::{Lock, None as NoAccess, Read, Write};
    Some(match method_lc {
        "insert" | "modify" | "modifyall" | "delete" | "deleteall" | "rename" | "truncate" => {
            Write(Written::OwnTable)
        }
        "addlink" | "copylinks" | "deletelink" | "deletelinks" => Write(Written::RecordLink),
        "locktable" => Lock,
        "calcfields"
        | "calcsums"
        | "changecompany"
        | "count"
        | "countapprox"
        | "find"
        | "findfirst"
        | "findlast"
        | "findset"
        | "get"
        | "getbysystemid"
        | "haslinks"
        | "isempty"
        | "loadfields"
        | "next"
        | "readpermission"
        | "setpermissionfilter"
        | "validate"
        | "writepermission" => Read,
        "addloadfields" | "arefieldsloaded" | "ascending" | "caption" | "clearmarks" | "close"
        | "consistent" | "copy" | "copyfilter" | "copyfilters" | "currentcompany"
        | "currentkey" | "currentkeyindex" | "duplicate" | "field" | "fieldactive"
        | "fieldcaption" | "fieldcount" | "fielderror" | "fieldexist" | "fieldindex"
        | "fieldname" | "fieldno" | "filtergroup" | "fullyqualifiedname" | "getascending"
        | "getfilter" | "getfilters" | "getposition" | "getrangemax" | "getrangemin"
        | "gettable" | "getview" | "hasfilter" | "init" | "isdirty" | "istemporary"
        | "keycount" | "keyindex" | "mark" | "markedonly" | "name" | "number" | "open"
        | "readconsistency" | "readisolation" | "recordid" | "recordlevellocking" | "relation"
        | "reset" | "securityfiltering" | "setascending" | "setautocalcfields"
        | "setbaseloadfields" | "setcurrentkey" | "setfilter" | "setloadfields" | "setposition"
        | "setrange" | "setrecfilter" | "settable" | "setview" | "systemcreatedatno"
        | "systemcreatedbyno" | "systemidno" | "systemmodifiedatno" | "systemmodifiedbyno"
        | "tablecaption" | "tablename" | "testfield" | "transferfields" => NoAccess,
        _ => return Option::None,
    })
}

/// ENG-464 (sol review15): whether a call of `Record` / `RecordRef` builtin `method_lc` with
/// `args` (as written) may open a write transaction that neither [`record_builtin_access`]'s
/// class nor a record operation or lock fact stands for: by its arguments, the class says a
/// read or no access. Measured on BC 28.4 (`tests/bc-probes/eng232-p1`, RESULTS.tsv):
/// `FindSet(true)` opens one even on an empty table (Wtx02; a checked run after it fails,
/// Run03); `ReadIsolation` `UpdLock` / `RepeatableRead` open one with no read (Wtx12, Wtx19;
/// Run14, Run15), while `ReadCommitted` / `ReadUncommitted` reads open none (Wtx13, Wtx14).
/// `Consistent` with a literal argument is modelled on its own ([`record_consistent_site`],
/// ENG-480); with any other argument it reads as master did, a possible write transaction (ENG-480's
/// d50 triage: `Consistent(<expr>)` clears whenever `<expr>` is true). A Boolean is safe
/// only as the literal keyword (`false` / `true`, the IR's `Literal::Bool`; `args`: the call
/// site's `argument_infos`), which no declaration can shadow; an identifier, a call or a member
/// may hold any value (sol review16). Any level set by `ReadIsolation` counts: a level label
/// `IsolationLevel::ReadCommitted` can name a declaration of the program (a local, a named
/// return, a base's protected var: sol reviews 17-19), and the model has no one scope source
/// to tell (ENG-493 brings the safe levels back). `LockTable` is [`DbAccess::Lock`], a fact
/// of its own; a plain read opens none (Wtx01). `method_lc` is the resolved builtin's (the
/// route's `Record::` / `RecordRef::` id), never the call's text.
pub fn record_call_may_open_unmodelled_write_txn(
    method_lc: &str,
    args: &[crate::program::body::features::PExpressionInfo],
) -> bool {
    match method_lc {
        // `FindSet([ForUpdate [, UpdateKey]])`: no argument is `false`.
        "findset" => !args.is_empty() && !first_arg_is_literal(args, "false"),
        // `ReadIsolation([Level])`: no argument only reads the level.
        "readisolation" => !args.is_empty(),
        // `Consistent(<expr>)`: master's reading; a literal is a mark or a clear (below).
        "consistent" => record_consistent_site(method_lc, args).is_none(),
        _ => false,
    }
}

/// Whether the first argument is the Boolean literal keyword `want` (`true` / `false`).
fn first_arg_is_literal(
    args: &[crate::program::body::features::PExpressionInfo],
    want: &str,
) -> bool {
    args.first()
        .is_some_and(|a| a.kind.as_str() == "boolean" && a.text.trim().eq_ignore_ascii_case(want))
}

/// ENG-480: what a `Record` call does to its table's consistency mark in the transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConsistentSite {
    /// `Consistent(false)`, the literal: marks the table inconsistent.
    Mark,
    /// `Consistent(true)`: clears a mark set through the SAME record variable.
    Clear,
}

/// ENG-480: the mark/clear rule of `Record.Consistent`, measured on BC 28.4
/// (`/work/.al-sem/engine-notes/eng480/probe/RESULTS.md`). `Consistent(false)` marks the
/// record's table inconsistent in the transaction (a temporary record
/// too, row G); it writes nothing and `IsInWriteTransaction()` stays false (row A). While
/// marked, a checked `Codeunit.Run` raises "The transaction cannot be completed because it will
/// cause inconsistencies in the <T> table." (A, C, G, H, N), and so does a checked run whose
/// target ends with the mark set (I). Only `Consistent(true)` on the SAME variable clears it
/// (B; C: another variable does not; H: nothing can once the variable is gone). `None` for a
/// non-literal argument, which may hold either value (it reads as master did, a possible write
/// transaction: [`record_call_may_open_unmodelled_write_txn`]; a labelled "may end marked" class
/// is ENG-561), and for any other method. `method_lc` and `args` as for
/// [`record_call_may_open_unmodelled_write_txn`].
pub fn record_consistent_site(
    method_lc: &str,
    args: &[crate::program::body::features::PExpressionInfo],
) -> Option<ConsistentSite> {
    if method_lc != "consistent" {
        None
    } else if first_arg_is_literal(args, "true") {
        Some(ConsistentSite::Clear)
    } else if first_arg_is_literal(args, "false") {
        Some(ConsistentSite::Mark)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::receiver_key_text;

    /// ENG-178: parentheses around the whole receiver go; any other parentheses stay.
    #[test]
    fn receiver_key_text_drops_only_enclosing_parentheses() {
        assert_eq!(receiver_key_text("(Rec)"), "Rec");
        assert_eq!(receiver_key_text("( (this.G) )"), "G");
        assert_eq!(receiver_key_text("(Recs[ 1 ])"), "Recs[1]");
        assert_eq!(receiver_key_text("(\"A)B\")"), "\"A)B\"");
        assert_eq!(receiver_key_text("(A) + (B)"), "(A) + (B)");
        assert_eq!(receiver_key_text("Rec"), "Rec");
    }
}
