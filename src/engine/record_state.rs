//! What each `Record` / `RecordRef` operation does to a record variable: the ONE table every reader asks
//! (d11/d21 cluster design §2.4, `/work/.al-sem/engine-notes/d11-d21-cluster/design.md`; ENG-488 = step 2).
//!
//! One row per member of the catalog's `Record` and `RecordRef` sets (`member_catalog`'s
//! `every_record_builtin_has_a_state_row` holds the table total), by lowercase name. A name with no row is
//! no such builtin and gets [`NEUTRAL`].
//!
//! The columns hold two meanings side by side, on purpose:
//! - [`OpRow::l4_role`] is L4's: a parameter's caller contract (`Insert` persists the current record and is
//!   no load; `Init` initialises), read by the L4 summaries, d39 and d40. It is stored, not derived.
//! - the other columns are the d11/d21 detectors': whether an operation leaves its record loaded, by the
//!   text-order rules ([`OpRow::text_loads`]) and by the path walk ([`OpRow::walk_loads`], which also counts
//!   `TransferFields`), whether the walk ties the load to the branch where it found a row
//!   ([`OpRow::tested_load`]), and whether the method called on a record loads it
//!   ([`OpRow::call_loads_receiver`]).
//!
//! `text_loads` and `walk_loads` are today's two-valued answers; design step 4a replaces them with a
//! transfer on record states.
//!
//! For these five facts every reader reads this table and nothing else (d39's persist test and L4's
//! may-assign read `l4_role` too, after Fable r1). Other record facts still sit at their readers until
//! step 4a's atoms: filter resets and load fields (`summary_runner`), `SetTable` loading its argument and
//! `Clear` (d11/d21), d37's own persist list. DISCRIMINATION (2026-12-07, ENG-488; one cell flipped,
//! the narrowest tests run, reverted):
//! - `l4_role`: `insert` -> `loadsFromDb` fails `--test r3`'s r3a2 goldens (the L4 summary:
//!   `summary_runner`, `cfg_walker`); `validate` -> `neutral` fails the lib's `d39_reads_each_arms_call` and
//!   `--test r4`'s goldens (`d39_persist`); `get` -> `neutral` fails 17 gap tests of d39 and d40
//!   (`record_load_points`); `modify` -> `neutral` fails 7 of `gap_d39_var_param_passthrough`'s tests, all
//!   through d39's persisted-after read (with its old list put back they pass); `transferfields` ->
//!   `neutral` fails `r3a2_branch_aware::copies_into_a_parameter_may_assign_the_record` through L4's
//!   may-assign read (same check).
//! - `text_loads`: `copy` false fails `gap_eng187_pin_today` on `CopyNeverLoaded` only (the text rules).
//! - `walk_loads`: `copy` false fails the same row through the walk; `transferfields` false fails the walk's
//!   `GetCopyTransferModify` and `global_loads`' two `Pin GC Transfer*` rows.
//! - `tested_load`: `get` false fails `cli_d11_load_paths` on the six `Get`-tested rows, `TestedFindExit`
//!   kept (the walk's found branch).
//! - `call_loads_receiver`: `gettable` false fails `GetTableNeverLoaded` (`call_site_loads`) and
//!   `GetTableByHelper` (`param_loads`' seed).

/// One operation's row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OpRow {
    /// L4's role string (`loadsFromDb`, `initialises`, `persistsCurrent`, `setBasedWrite`, `validates`,
    /// `copiesInto`, `resetsFilter`, `neutral`).
    pub l4_role: &'static str,
    /// The text-order rules count it as a load of its record (d11/d21): `Get`/`Find*` load from the
    /// database, `Init` initialises, `Insert`/`Copy` leave a well-defined state, `Next` advances a loaded
    /// cursor. The callee summaries (`param_loads`, `record_loaded_by_call_before`) read the same column, so
    /// a callee's load is the same set as a load in the routine itself.
    pub text_loads: bool,
    /// The path walk counts it as a load of its record (d11/d21).
    pub walk_loads: bool,
    /// The walk ties its load to the branch where it found a row (`if R.Get(..) then`): its `false`
    /// result means it found, so loaded, nothing (ENG-177 sol r1, Fable r3). Not `Insert`: a false
    /// `Insert` means the row exists, the record as filled as after a true one (the upsert).
    pub tested_load: bool,
    /// Called on a record with no resolved routine behind it (a platform method), it loads that record
    /// (G-10 tier 1: a member CALL SITE, not a record operation). Deliberately few: only built-ins that
    /// fetch the full current row (`GetBySystemId` on a receiver that is no variable, such as a call's
    /// result) or point at one (ENG-179 r3: `RecRef.GetTable(X)`, a well-defined state as `Copy` gives).
    /// A user `FindXxx`/`GetXxx` wrapper is the callee summaries' to judge.
    pub call_loads_receiver: bool,
}

/// The row of a name the table does not hold.
pub(crate) const NEUTRAL: OpRow = row("neutral", false, false, false, false);

const fn row(
    l4_role: &'static str,
    text_loads: bool,
    walk_loads: bool,
    tested_load: bool,
    call_loads_receiver: bool,
) -> OpRow {
    OpRow {
        l4_role,
        text_loads,
        walk_loads,
        tested_load,
        call_loads_receiver,
    }
}

/// A tested database load (`Get`, the `Find` family).
const FETCH: OpRow = row("loadsFromDb", true, true, true, false);
const N: OpRow = NEUTRAL;

static TABLE: phf::Map<&'static str, OpRow> = phf::phf_map! {
    "get" => FETCH,
    "getbysystemid" => row("loadsFromDb", true, true, true, true),
    "find" => FETCH,
    "findfirst" => FETCH,
    "findlast" => FETCH,
    "findset" => FETCH,
    "next" => row("loadsFromDb", true, true, false, false),
    "init" => row("initialises", true, true, false, false),
    "insert" => row("persistsCurrent", true, true, false, false),
    "modify" => row("persistsCurrent", false, false, false, false),
    // Rename writes the current record back under its new key (d39 counts it as a persist op).
    "rename" => row("persistsCurrent", false, false, false, false),
    "modifyall" => row("setBasedWrite", false, false, false, false),
    "deleteall" => row("setBasedWrite", false, false, false, false),
    "validate" => row("validates", false, false, false, false),
    "copy" => row("copiesInto", true, true, false, false),
    "transferfields" => row("copiesInto", false, true, false, false),
    "reset" => row("resetsFilter", false, false, false, false),
    "gettable" => row("neutral", false, false, false, true),
    "addlink" => N, "addloadfields" => N, "arefieldsloaded" => N, "ascending" => N, "calcfields" => N,
    "calcsums" => N, "caption" => N, "changecompany" => N, "clearmarks" => N, "close" => N,
    "consistent" => N, "copyfilter" => N, "copyfilters" => N, "copylinks" => N, "count" => N,
    "countapprox" => N, "currentcompany" => N, "currentkey" => N, "currentkeyindex" => N, "delete" => N,
    "deletelink" => N, "deletelinks" => N, "duplicate" => N, "field" => N, "fieldactive" => N,
    "fieldcaption" => N, "fieldcount" => N, "fielderror" => N, "fieldexist" => N, "fieldindex" => N,
    "fieldname" => N, "fieldno" => N, "filtergroup" => N, "fullyqualifiedname" => N, "getascending" => N,
    "getfilter" => N, "getfilters" => N, "getposition" => N, "getrangemax" => N, "getrangemin" => N,
    "getview" => N, "hasfilter" => N, "haslinks" => N, "isdirty" => N, "isempty" => N,
    "istemporary" => N, "keycount" => N, "keyindex" => N, "loadfields" => N, "locktable" => N,
    "mark" => N, "markedonly" => N, "name" => N, "number" => N, "open" => N,
    "readconsistency" => N, "readisolation" => N, "readpermission" => N, "recordid" => N,
    "recordlevellocking" => N, "relation" => N, "securityfiltering" => N, "setascending" => N,
    "setautocalcfields" => N, "setbaseloadfields" => N, "setcurrentkey" => N, "setfilter" => N,
    "setloadfields" => N, "setpermissionfilter" => N, "setposition" => N, "setrange" => N,
    "setrecfilter" => N, "settable" => N, "setview" => N, "systemcreatedatno" => N,
    "systemcreatedbyno" => N, "systemidno" => N, "systemmodifiedatno" => N, "systemmodifiedbyno" => N,
    "tablecaption" => N, "tablename" => N, "testfield" => N, "truncate" => N, "writepermission" => N,
};

/// The fold buffer's size: longer than every key (`keys_fit_the_fold_buffer`).
const KEY_MAX: usize = 32;

/// The row of `name` (any case), or `None` when the table holds no such operation.
pub(crate) fn lookup(name: &str) -> Option<&'static OpRow> {
    // The one identifier fold (TLS-43), as the readers compared before, into a stack buffer: no
    // allocation on the walk's hot path (Fable r1 S2). A name folding longer than the buffer is no key.
    let mut buf = [0u8; KEY_MAX];
    let mut len = 0;
    for c in al_syntax::fold_identifier_chars(name) {
        let n = c.len_utf8();
        if len + n > KEY_MAX {
            return None;
        }
        c.encode_utf8(&mut buf[len..]);
        len += n;
    }
    TABLE.get(std::str::from_utf8(&buf[..len]).ok()?)
}

/// The row of `name`, or [`NEUTRAL`].
pub(crate) fn of(name: &str) -> &'static OpRow {
    lookup(name).unwrap_or(&NEUTRAL)
}

/// L4's role of operation `op` ([`OpRow::l4_role`]).
pub(crate) fn l4_role(op: &str) -> &'static str {
    of(op).l4_role
}

/// Whether the text-order rules count `op` as a load ([`OpRow::text_loads`]).
pub(crate) fn text_loads(op: &str) -> bool {
    of(op).text_loads
}

/// Whether the path walk counts `op` as a load ([`OpRow::walk_loads`]).
pub(crate) fn walk_loads(op: &str) -> bool {
    of(op).walk_loads
}

/// Whether the walk ties `op`'s load to its found branch ([`OpRow::tested_load`]).
pub(crate) fn tested_load(op: &str) -> bool {
    of(op).tested_load
}

/// Whether platform method `method`, called on a record, loads it ([`OpRow::call_loads_receiver`]).
pub(crate) fn call_loads_receiver(method: &str) -> bool {
    of(method).call_loads_receiver
}

/// Every name the table holds, lowercase (`member_catalog`'s totality test reads it).
#[cfg(test)]
pub(crate) fn names() -> impl Iterator<Item = &'static str> {
    TABLE.keys().copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names the accessor `col` answers yes for, sorted (through the accessors the readers call).
    fn set(col: fn(&str) -> bool) -> Vec<&'static str> {
        let mut v: Vec<_> = names().filter(|n| col(n)).collect();
        v.sort_unstable();
        v
    }

    /// ENG-488 is a pure refactor: each column holds exactly the list it replaced (`RECORD_LOAD_OPS`,
    /// it plus `TransferFields`, `TESTED_LOADS`, `PLATFORM_LOADER_METHODS`, `record_flow_role`). Step 4a
    /// changes these on purpose. A name with no row reads as before: no load, role `neutral`.
    #[test]
    fn the_columns_hold_the_lists_they_replaced() {
        let text = [
            "copy",
            "find",
            "findfirst",
            "findlast",
            "findset",
            "get",
            "getbysystemid",
            "init",
            "insert",
            "next",
        ];
        assert_eq!(set(text_loads), text);
        let mut walk = text.to_vec();
        walk.push("transferfields");
        walk.sort_unstable();
        assert_eq!(set(walk_loads), walk);
        assert_eq!(
            set(tested_load),
            [
                "find",
                "findfirst",
                "findlast",
                "findset",
                "get",
                "getbysystemid"
            ]
        );
        assert_eq!(set(call_loads_receiver), ["getbysystemid", "gettable"]);
        let roles: Vec<(&str, &str)> = [
            ("Get", "loadsFromDb"),
            ("GetBySystemId", "loadsFromDb"),
            ("FindFirst", "loadsFromDb"),
            ("FindLast", "loadsFromDb"),
            ("FindSet", "loadsFromDb"),
            ("Find", "loadsFromDb"),
            ("Next", "loadsFromDb"),
            ("Init", "initialises"),
            ("Modify", "persistsCurrent"),
            ("Insert", "persistsCurrent"),
            ("Rename", "persistsCurrent"),
            ("ModifyAll", "setBasedWrite"),
            ("DeleteAll", "setBasedWrite"),
            ("Validate", "validates"),
            ("Copy", "copiesInto"),
            ("TransferFields", "copiesInto"),
            ("Reset", "resetsFilter"),
        ]
        .to_vec();
        for (op, role) in &roles {
            assert_eq!(l4_role(op), *role, "{op}");
        }
        // Every other row, through the accessor the readers call, is `neutral` (gpt-6.2-sol r1).
        for n in names() {
            if !roles
                .iter()
                .any(|(op, _)| al_syntax::eq_fold_identifier(op, n))
            {
                assert_eq!(l4_role(n), "neutral", "{n}");
            }
        }
        // A name with no row answers as no list held it, on all five columns.
        let miss = "NoSuchMethod";
        assert_eq!(l4_role(miss), "neutral");
        assert!(
            !text_loads(miss)
                && !walk_loads(miss)
                && !tested_load(miss)
                && !call_loads_receiver(miss)
        );
        // The readers compared case-insensitively (method names) or by the canonical spelling (ops).
        assert!(call_loads_receiver("GETBYSYSTEMID") && text_loads("FindFirst"));
    }

    /// `lookup` folds into a `KEY_MAX` buffer: every key fits, and it finds the same row as the
    /// allocating fold for any spelling, a non-ASCII one and one longer than the buffer included.
    #[test]
    fn keys_fit_the_fold_buffer() {
        assert!(names().all(|n| n.len() <= KEY_MAX));
        for name in [
            "FindFirst",
            "GETBYSYSTEMID",
            "SetRange",
            "Şet",
            "NoSuchMethod",
            &"x".repeat(40),
        ] {
            assert_eq!(
                lookup(name).map(|r| r as *const OpRow),
                TABLE
                    .get(al_syntax::fold_identifier(name).as_str())
                    .map(|r| r as *const OpRow),
                "{name}"
            );
        }
    }
}
