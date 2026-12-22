//! R1b EXIT GATE — native L2-DIRECT control-context invariant oracle.
//!
//! These are ground-truth-free, lattice-invariant oracles run NATIVELY against
//! the Rust L2 control-context walker (`src/engine/l2/control_context.rs` over the
//! validated R1a CFN skeleton). They assert the `ControlContext` lattice
//! invariants DIRECTLY on each `OperationSite`/`CallSite.control_context` value —
//! NOT a golden diff against expected strings (that is `l2cc_vectors.rs`), and NOT
//! the downstream L4 effect-reachability the TS `reachability-crosscheck` oracle
//! adds (see "Covered vs deferred" below).
//!
//! ## Why an L2-DIRECT oracle (not the TS reachability-crosscheck port)
//!
//! The TS `reachability-crosscheck*.test.ts` oracle reasons over DOWNSTREAM L4
//! effect summaries (a control-context that narrows to `unreachable` must drop the
//! effect from the routine summary; an `error-path` op must not seed a finding on
//! a path that always raises). The Rust L2 output has NO effects/summaries — it
//! stops at the index boundary — so porting that oracle here would assert nothing
//! about L2. Instead we assert, at the L2 boundary, the lattice invariants the TS
//! oracle ULTIMATELY RESTS ON: if the L2 control-context classification is correct,
//! the downstream reachability behavior the TS oracle guards follows by
//! construction. A control-context bug (wrong lattice `max`, missed termination,
//! mis-scoped IsHandled elevation, broken error-path propagation) breaks one of
//! the invariants below.
//!
//! Each invariant is a focused `#[test]` over a small inline AL fixture, driven
//! through the real walker via [`analyze_named_routine`] (the same entry point the
//! emitter + `l2cc_vectors.rs` use). The fixtures are independent of the finite
//! `ws-*` corpus, so they catch control-context bugs the corpus misses.
//!
//! ## Covered (the L2 control-context lattice core, R1b's guard)
//!   - condition leaves evaluate at AMBIENT context (an op inside an if/while/case
//!     condition is at the enclosing context, NOT `conditional`/`loop-body`);
//!   - branch bodies (then/else, case arms) are >= `conditional`;
//!   - loop bodies are `loop-body`;
//!   - an `if` inside a loop stays `loop-body` (lattice `max` accumulation, never
//!     drops back to `conditional`);
//!   - single-arm `if Bad then Error()` -> the error branch is `error-path`, the
//!     continuation is UNCHANGED (not narrowed, not unreachable);
//!   - bare `Error()` / `exit` -> following same-block sites are `unreachable`;
//!   - both-arms-terminating `if` -> the continuation is `unreachable`;
//!   - `case` with any terminating arm -> the continuation narrows to
//!     `conditional`; it is `unreachable` only when the `case` has an `else` and
//!     no run falls out of any branch (ENG-865);
//!   - `[TryFunction]` routine -> control-context ABSENT (None) on ALL sites;
//!   - IsHandled positive (`if X then exit`) + negative (`if not X then`) polarity
//!     upgrade ONLY the TS-recognized region for ELIGIBLE vars, and an INELIGIBLE
//!     var (a by-value bool param) does NOT upgrade.
//!
//! ## Deferred (NOT L2 control-context; later gates / not L2-observable)
//!   - The TS oracle's downstream effect-reachability claims (an `unreachable`
//!     op is dropped from the L4 summary; an `error-path` op does not seed a
//!     finding on an always-raising path; `may-commit` / `commits-on-success-path`
//!     PROVE answers). Those depend on L3 resolve + L4 summaries + digest/prove and
//!     are R1c+/R2 surfaces. At L2 we assert the upstream lattice invariant they
//!     all rest on (this file).
//!   - Operation-ORDER / scope-frame context (`order`/`onSuccessPath`/
//!     `dominatesSuccessReturn`) is R1c, structurally absent from the L2 projection.
//!
//! If any case below revealed a Rust/invariant divergence, the fix would live in
//! `src/engine/l2/{control_context,control_flow}.rs`. As of this gate every case
//! passes with no `src/engine/l2/**` change required.

use al_sem::program::body::control_context::{
    ControlContext, RoutineControlContexts, analyze_named_routine,
};
use al_sem::program::body::features::PCallee;

const APP_GUID: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
const SOURCE_UNIT_ID: &str = "ws:src/vec.al";

/// Run the full Rust L2 control-context analysis over an inline single-file
/// workspace and return the result for `routine` (panics if the routine isn't
/// found — a missing routine is itself an oracle failure).
fn analyze(source: &str, routine: &str) -> RoutineControlContexts {
    analyze_named_routine(source, routine, APP_GUID, SOURCE_UNIT_ID)
        .unwrap_or_else(|| panic!("routine `{routine}` not found by the Rust L2 walker"))
}

/// Context of the FIRST operation site whose `kind` matches `kind_filter`
/// (`None` => any kind) at the given source line. Lines are passed 1-based (as
/// they read in the fixture string); source anchors are 0-based, so we convert.
/// Matching by line is unambiguous for these single-statement-per-line fixtures
/// (columns vary with leading whitespace).
fn op_ctx_at_line(a: &RoutineControlContexts, line_1based: u32, kind_filter: Option<&str>) -> Ctx {
    let line = line_1based - 1;
    let mut hits = a.operation_sites.iter().filter(|op| {
        op.source_anchor.start_line == line && kind_filter.map(|k| op.kind == k).unwrap_or(true)
    });
    match hits.next() {
        Some(op) => Ctx(a.by_operation.get(&op.id).copied()),
        None => panic!(
            "no operation site (kind={:?}) at line {line}; sites present: {:?}",
            kind_filter,
            a.operation_sites
                .iter()
                .map(|o| (o.source_anchor.start_line, o.kind.as_str()))
                .collect::<Vec<_>>()
        ),
    }
}

/// Context of the FIRST call site at the given source line (1-based, as in the
/// fixture string; anchors are 0-based, so we convert).
fn callsite_ctx_at_line(a: &RoutineControlContexts, line_1based: u32) -> Ctx {
    let line = line_1based - 1;
    let mut hits = a
        .call_sites
        .iter()
        .filter(|cs| cs.source_anchor.start_line == line);
    match hits.next() {
        Some(cs) => Ctx(a.by_callsite.get(&cs.id).copied()),
        None => panic!(
            "no call site at line {line}; sites present: {:?}",
            a.call_sites
                .iter()
                .map(|c| (c.source_anchor.start_line, callee_text(&c.callee)))
                .collect::<Vec<_>>()
        ),
    }
}

fn callee_text(c: &PCallee) -> String {
    match c {
        PCallee::Bare { name } => name.clone(),
        PCallee::Member { method, .. } => method.clone(),
        _ => "<other>".to_string(),
    }
}

/// A control-context value, comparable by lattice rank and printable.
/// `None` == ABSENT == al-sem left `controlContext` undefined.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Ctx(Option<ControlContext>);

impl std::fmt::Debug for Ctx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some(c) => write!(f, "{}", c.as_str()),
            None => write!(f, "<absent>"),
        }
    }
}

impl Ctx {
    fn is(self, c: ControlContext) -> bool {
        self.0 == Some(c)
    }
    /// Lattice rank, treating absent as below `top-level` for >= comparisons.
    fn rank(self) -> i16 {
        self.0.map(|c| c.rank() as i16).unwrap_or(-1)
    }
}

// ===========================================================================
// condition leaves evaluate at AMBIENT context
// ===========================================================================

/// An op in an if-condition is at the ENCLOSING context (top-level here), not
/// `conditional`. The branch body it guards is `conditional`. This is the
/// "condition leaves at ambient" invariant.
#[test]
fn condition_leaf_in_if_is_ambient_not_conditional() {
    let src = "codeunit 50100 A\n{\n    procedure P(var Cust: Record Customer)\n    begin\n        if Cust.IsEmpty() then\n            Cust.Init();\n    end;\n}";
    let a = analyze(src, "P");
    // `Cust.IsEmpty()` (line 5) is a condition leaf → ambient top-level.
    assert!(
        op_ctx_at_line(&a, 5, None).is(ControlContext::TopLevel),
        "if-condition leaf must be at AMBIENT (top-level), got {:?}",
        op_ctx_at_line(&a, 5, None)
    );
    // `Cust.Init()` (line 6) is the then-body → conditional.
    assert!(
        op_ctx_at_line(&a, 6, None).is(ControlContext::Conditional),
        "then-body must be conditional, got {:?}",
        op_ctx_at_line(&a, 6, None)
    );
}

/// A condition leaf inside a WHILE header evaluates at ambient (top-level), not
/// `loop-body` — only the body is loop-body.
#[test]
fn condition_leaf_in_while_header_is_ambient_not_loop_body() {
    let src = "codeunit 50100 A\n{\n    procedure P(var Cust: Record Customer)\n    begin\n        while Cust.IsEmpty() do\n            Cust.Init();\n    end;\n}";
    let a = analyze(src, "P");
    assert!(
        op_ctx_at_line(&a, 5, None).is(ControlContext::TopLevel),
        "while-condition leaf must be at AMBIENT (top-level), got {:?}",
        op_ctx_at_line(&a, 5, None)
    );
    assert!(
        op_ctx_at_line(&a, 6, None).is(ControlContext::LoopBody),
        "while-body must be loop-body, got {:?}",
        op_ctx_at_line(&a, 6, None)
    );
}

// ===========================================================================
// branch bodies >= conditional; loop bodies = loop-body
// ===========================================================================

/// Both arms of an if (then + explicit else) are >= conditional.
#[test]
fn both_if_arms_are_conditional() {
    let src = "codeunit 50100 A\n{\n    procedure P(var Cust: Record Customer)\n    begin\n        if Cust.IsEmpty() then\n            Cust.Init()\n        else\n            Cust.Modify();\n    end;\n}";
    let a = analyze(src, "P");
    assert!(
        op_ctx_at_line(&a, 6, None).is(ControlContext::Conditional),
        "then-arm must be conditional, got {:?}",
        op_ctx_at_line(&a, 6, None)
    );
    assert!(
        op_ctx_at_line(&a, 8, None).is(ControlContext::Conditional),
        "else-arm must be conditional, got {:?}",
        op_ctx_at_line(&a, 8, None)
    );
}

/// A case arm body is >= conditional.
#[test]
fn case_arm_body_is_conditional() {
    let src = "codeunit 50100 A\n{\n    procedure P(var Cust: Record Customer; i: Integer)\n    begin\n        case i of\n            1:\n                Cust.Insert();\n            2:\n                Cust.Modify();\n        end;\n    end;\n}";
    let a = analyze(src, "P");
    assert!(
        op_ctx_at_line(&a, 7, None).is(ControlContext::Conditional),
        "case arm 1 body must be conditional, got {:?}",
        op_ctx_at_line(&a, 7, None)
    );
    assert!(
        op_ctx_at_line(&a, 9, None).is(ControlContext::Conditional),
        "case arm 2 body must be conditional, got {:?}",
        op_ctx_at_line(&a, 9, None)
    );
}

/// A loop body op is `loop-body`; a top-level op before the loop is `top-level`.
#[test]
fn loop_body_is_loop_body() {
    let src = "codeunit 50100 A\n{\n    procedure P(var Cust: Record Customer)\n    begin\n        Cust.FindSet();\n        while Cust.Next() <> 0 do\n            Cust.Modify();\n    end;\n}";
    let a = analyze(src, "P");
    assert!(
        op_ctx_at_line(&a, 5, None).is(ControlContext::TopLevel),
        "pre-loop op must be top-level, got {:?}",
        op_ctx_at_line(&a, 5, None)
    );
    assert!(
        op_ctx_at_line(&a, 7, None).is(ControlContext::LoopBody),
        "loop-body op must be loop-body, got {:?}",
        op_ctx_at_line(&a, 7, None)
    );
}

// ===========================================================================
// lattice max accumulation: if inside a loop stays loop-body
// ===========================================================================

/// An `if` nested INSIDE a loop must keep its body at `loop-body` (lattice
/// `max(loop-body, conditional) = loop-body`), NOT drop back to `conditional`.
/// This is the core "max accumulation" invariant — a regression that resets the
/// context per-construct instead of taking the lattice max would show
/// `conditional` here.
#[test]
fn if_inside_loop_stays_loop_body() {
    let src = "codeunit 50100 A\n{\n    procedure P(var Cust: Record Customer; flag: Boolean)\n    begin\n        if flag then begin\n            Cust.FindSet();\n            while Cust.Next() <> 0 do begin\n                if Cust.IsEmpty() then\n                    Cust.Modify();\n            end;\n        end;\n    end;\n}";
    let a = analyze(src, "P");
    // Inside the if(flag) but before the loop → conditional.
    assert!(
        op_ctx_at_line(&a, 6, None).is(ControlContext::Conditional),
        "op inside outer if (pre-loop) must be conditional, got {:?}",
        op_ctx_at_line(&a, 6, None)
    );
    // `Cust.IsEmpty()` (line 8) is the inner if's condition leaf, evaluated at
    // the ambient loop-body context → loop-body (NOT conditional, NOT top-level).
    assert!(
        op_ctx_at_line(&a, 8, None).is(ControlContext::LoopBody),
        "inner if-condition leaf inside loop must be loop-body, got {:?}",
        op_ctx_at_line(&a, 8, None)
    );
    // `Cust.Modify()` (line 9) is the inner if's then-body inside the loop. The
    // lattice max of loop-body and conditional is loop-body — must NOT be conditional.
    assert!(
        op_ctx_at_line(&a, 9, None).is(ControlContext::LoopBody),
        "if-body inside loop must stay loop-body (lattice max), got {:?}",
        op_ctx_at_line(&a, 9, None)
    );
}

// ===========================================================================
// error-path: single-arm `if Bad then Error()`
// ===========================================================================

/// A single-arm `if Bad then Error()`: the error branch is `error-path`, and the
/// continuation after the if is UNCHANGED (top-level here, NOT narrowed to
/// conditional and NOT unreachable — the implicit else falls through).
#[test]
fn single_arm_error_branch_is_error_path_continuation_unchanged() {
    let src = "codeunit 50100 A\n{\n    procedure P(var Cust: Record Customer; bad: Boolean)\n    begin\n        if bad then\n            Error('boom');\n        Cust.Modify();\n    end;\n}";
    let a = analyze(src, "P");
    // The Error() call site (line 6) is on the error path.
    assert!(
        callsite_ctx_at_line(&a, 6).is(ControlContext::ErrorPath),
        "Error() call in single-arm guard must be error-path, got {:?}",
        callsite_ctx_at_line(&a, 6)
    );
    // The paired error-call op (line 6) inherits error-path via the post-pass.
    assert!(
        op_ctx_at_line(&a, 6, Some("error-call")).is(ControlContext::ErrorPath),
        "error-call op must inherit error-path, got {:?}",
        op_ctx_at_line(&a, 6, Some("error-call"))
    );
    // The continuation (line 7) is UNCHANGED — top-level, NOT conditional/unreachable.
    assert!(
        op_ctx_at_line(&a, 7, None).is(ControlContext::TopLevel),
        "continuation after single-arm error guard must be UNCHANGED (top-level), got {:?}",
        op_ctx_at_line(&a, 7, None)
    );
}

/// ENG-831: a loop arm `if b then begin Find; Modify; if c then break; Delete;
/// Error; end` does not always raise (the `break` leaves the loop first), so its
/// Modify (line 8) runs on successful runs: loop-body, as the `if c then Insert`
/// at line 15, never error-path. Its Delete (line 11) runs only on the way to
/// the raise: error-path. The same with `continue`. Breaks: the arm's context
/// from `branch_termination` -> line 8 error-path; no `raise_split` -> line 11
/// loop-body.
#[test]
fn a_break_or_continue_before_an_error_in_a_loop_arm_is_not_error_path() {
    for leave in ["break", "continue"] {
        let src = format!(
            "codeunit 50100 A\n{{\n    procedure P(var Cust: Record Customer; b: Boolean; c: Boolean; i: Integer)\n    begin\n        for i := 1 to 3 do begin\n            if b then begin\n                Cust.Find();\n                Cust.Modify();\n                if c then\n                    {leave};\n                Cust.Delete();\n                Error('stop');\n            end;\n            if c then\n                Cust.Insert();\n        end;\n    end;\n}}"
        );
        let a = analyze(&src, "P");
        let arm = op_ctx_at_line(&a, 8, None);
        assert!(arm.is(ControlContext::LoopBody), "{leave}: {arm:?}");
        assert_eq!(arm, op_ctx_at_line(&a, 15, None), "{leave}");
        let rest = op_ctx_at_line(&a, 11, None);
        assert!(rest.is(ControlContext::ErrorPath), "{leave}: {rest:?}");
    }
}

/// ENG-831: `if b then begin if c then break; Error('x'); end else Error('y');
/// Modify` in a loop: no run reaches the Modify (line 12): the arm leaves the
/// loop or raises. Break: the continuation counted from `leaves_routine` -> it
/// reads reachable.
#[test]
fn a_two_arm_if_that_breaks_or_raises_leaves_the_rest_of_the_loop_unreachable() {
    for leave in ["break", "continue"] {
        let src = format!(
            "codeunit 50100 A\n{{\n    procedure P(var Cust: Record Customer; b: Boolean; c: Boolean; i: Integer)\n    begin\n        for i := 1 to 3 do begin\n            if b then begin\n                if c then\n                    {leave};\n                Error('x');\n            end else\n                Error('y');\n            Cust.Modify();\n        end;\n    end;\n}}"
        );
        let a = analyze(&src, "P");
        let after = op_ctx_at_line(&a, 12, None);
        assert!(after.is(ControlContext::Unreachable), "{leave}: {after:?}");
    }
}

/// ENG-831 (sol r2 P2): `if B then begin if C then begin if D then break;
/// Error('x'); end else Error('y'); Modify; end`: the arm's first statement
/// leaves the loop or raises, so no run reaches the Modify (line 12):
/// unreachable, as master read it, not error-path. Break: the rest always
/// error-path -> it is.
#[test]
fn what_follows_a_statement_that_breaks_or_raises_in_an_arm_is_unreachable() {
    let src = "codeunit 50100 A\n{\n    procedure P(var Cust: Record Customer; b: Boolean; c: Boolean; d: Boolean; i: Integer)\n    begin\n        for i := 1 to 3 do\n            if b then begin\n                if c then begin\n                    if d then\n                        break;\n                    Error('x');\n                end else Error('y');\n                Cust.Modify();\n            end;\n    end;\n}";
    let a = analyze(src, "P");
    let after = op_ctx_at_line(&a, 12, None);
    assert!(after.is(ControlContext::Unreachable), "{after:?}");
}

/// ENG-831 (Opus r2 P3-2): `if IsHandled then begin if c then continue;
/// Error('x'); end; Modify` in a loop: the Modify (line 11) runs only when
/// IsHandled is false (else the arm continues or raises), so it is
/// IsHandled-guarded, as after `if IsHandled then exit`. Before ENG-831 the arm
/// read as a single-arm error guard and left the Modify at loop-body. Break:
/// the single-arm guard read from `branch_termination` -> loop-body.
#[test]
fn a_positive_is_handled_arm_that_continues_or_raises_guards_what_follows() {
    let src = "codeunit 50100 A\n{\n    procedure P(var IsHandled: Boolean; var Cust: Record Customer; c: Boolean; i: Integer)\n    begin\n        for i := 1 to 3 do begin\n            if IsHandled then begin\n                if c then\n                    continue;\n                Error('x');\n            end;\n            Cust.Modify();\n        end;\n    end;\n}";
    let a = analyze(src, "P");
    let after = op_ctx_at_line(&a, 11, None);
    assert!(after.is(ControlContext::IsHandledGuarded), "{after:?}");
}

/// ENG-831: the same arm as a `case` branch: its Modify (line 9) is not
/// error-path, its Delete (line 12) is. Breaks: the branch context from
/// `branch_termination` -> line 9 error-path; no `raise_split` -> line 12 not.
#[test]
fn a_case_arm_that_breaks_or_continues_before_it_raises_is_not_error_path() {
    for leave in ["break", "continue"] {
        let src = format!(
            "codeunit 50100 A\n{{\n    procedure P(var Cust: Record Customer; c: Boolean; i: Integer)\n    begin\n        for i := 1 to 3 do\n            case i of\n                1:\n                    begin\n                        Cust.Modify();\n                        if c then\n                            {leave};\n                        Cust.Delete();\n                        Error('x');\n                    end;\n            end;\n    end;\n}}"
        );
        let a = analyze(&src, "P");
        let arm = op_ctx_at_line(&a, 9, None);
        assert!(!arm.is(ControlContext::ErrorPath), "{leave}: {arm:?}");
        let rest = op_ctx_at_line(&a, 12, None);
        assert!(rest.is(ControlContext::ErrorPath), "{leave}: {rest:?}");
    }
}

/// ENG-841: an arm `begin Modify; if d then begin Insert; exit; end; Delete;
/// Error; end`, as an `if` arm and as a `case` branch, outside any loop.
pub const EXIT_BEFORE_RAISE: &str = "codeunit 50100 A\n{\n    procedure P(var Cust: Record Customer; b: Boolean; d: Boolean)\n    begin\n        if b then begin\n            Cust.Modify();\n            if d then begin\n                Cust.Insert();\n                exit;\n            end;\n            Cust.Delete();\n            Error('x');\n        end;\n        Cust.Find();\n        case true of\n            b:\n                begin\n                    Cust.Modify();\n                    if d then\n                        exit;\n                    Cust.Delete();\n                    Error('x');\n                end;\n        end;\n    end;\n}";

/// ENG-841: the writes up to the `exit` (lines 6, 8, 18) run on a normal return:
/// conditional. Only the Deletes (lines 11, 21) are on the way to the raise. The
/// code after the arm (line 14) is conditional. Breaks: `leaves_routine` ignores
/// the `exit` -> lines 6, 8 and 18 error-path; `raise_split` ignores it -> lines
/// 11 and 21 conditional.
#[test]
fn an_exit_before_an_error_in_an_arm_is_not_error_path() {
    let a = analyze(EXIT_BEFORE_RAISE, "P");
    for (line, want) in [
        (6, ControlContext::Conditional),
        (8, ControlContext::Conditional),
        (11, ControlContext::ErrorPath),
        (14, ControlContext::Conditional),
        (18, ControlContext::Conditional),
        (21, ControlContext::ErrorPath),
    ] {
        let got = op_ctx_at_line(&a, line, None);
        assert!(got.is(want), "line {line}: {got:?}");
    }
}

/// ENG-841 (sol r1, Opus r1): an arm `if d then exit else Modify; Error`, and in a
/// loop an arm `if d then break; Insert; if .. then exit; Delete; Error`, then a
/// Find after the loop.
pub const EXIT_SPLITS: &str = "codeunit 50100 A\n{\n    procedure P(var Cust: Record Customer; c: Boolean; d: Boolean; i: Integer)\n    begin\n        if c then begin\n            if d then\n                exit\n            else\n                Cust.Modify();\n            Error('x');\n        end;\n        for i := 1 to 3 do\n            if c then begin\n                if d then\n                    break;\n                Cust.Insert();\n                if i = 2 then\n                    exit;\n                Cust.Delete();\n                Error('x');\n            end;\n        Cust.Find();\n    end;\n}";

/// ENG-841: the Modify (line 9) runs only when `d` is false, on the way to the
/// raise: error-path. After the `break`, the Insert (line 16) may still end in the
/// `exit`: loop-body; the Delete (line 19) may not: error-path. Breaks: no
/// `raise_ahead` -> line 9 conditional; the rest after the `break` always
/// error-path -> line 16.
#[test]
fn an_arm_is_error_path_exactly_where_every_run_goes_on_to_the_raise() {
    let a = analyze(EXIT_SPLITS, "P");
    for (line, want) in [
        (9, ControlContext::ErrorPath),
        (16, ControlContext::LoopBody),
        (19, ControlContext::ErrorPath),
    ] {
        let got = op_ctx_at_line(&a, line, None);
        assert!(got.is(want), "line {line}: {got:?}");
    }
}

/// ENG-841: what follows a `case` whose every branch exits or raises (line 12) is
/// unreachable in the arm. An arm on `not IsHandled` that may `exit` before it
/// raises is guarded (line 16), and one on `IsHandled` guards what follows it
/// (line 11 of the second source).
#[test]
fn an_exit_before_an_error_keeps_dead_code_and_is_handled_guards() {
    let src = "codeunit 50100 A\n{\n    procedure P(var IsHandled: Boolean; var Cust: Record Customer; c: Boolean; d: Boolean; i: Integer)\n    begin\n        if c then begin\n            case i of\n                1:\n                    exit;\n                else\n                    Error('y');\n            end;\n            Cust.Modify();\n            Error('x');\n        end;\n        if not IsHandled then begin\n            Cust.Insert();\n            if d then\n                exit;\n            Error('x');\n        end;\n    end;\n}";
    let a = analyze(src, "P");
    let dead = op_ctx_at_line(&a, 12, None);
    assert!(dead.is(ControlContext::Unreachable), "{dead:?}");
    let body = op_ctx_at_line(&a, 16, None);
    assert!(body.is(ControlContext::IsHandledGuarded), "{body:?}");

    let src = "codeunit 50100 A\n{\n    procedure P(var IsHandled: Boolean; var Cust: Record Customer; c: Boolean)\n    begin\n        if IsHandled then begin\n            if c then\n                exit;\n            Error('x');\n        end;\n\n        Cust.Modify();\n    end;\n}";
    let after = op_ctx_at_line(&analyze(src, "P"), 11, None);
    assert!(after.is(ControlContext::IsHandledGuarded), "{after:?}");
}

// ===========================================================================
// unreachable: bare Error() / exit
// ===========================================================================

/// A bare unconditional `Error()` makes all following same-block sites
/// `unreachable`. The Error() itself is at ambient (top-level).
#[test]
fn bare_error_makes_following_unreachable() {
    let src = "codeunit 50100 A\n{\n    procedure P(var Cust: Record Customer)\n    begin\n        Error('always');\n        Cust.Modify();\n        Commit();\n    end;\n}";
    let a = analyze(src, "P");
    assert!(
        callsite_ctx_at_line(&a, 5).is(ControlContext::TopLevel),
        "bare Error() call must be at ambient top-level, got {:?}",
        callsite_ctx_at_line(&a, 5)
    );
    assert!(
        op_ctx_at_line(&a, 6, None).is(ControlContext::Unreachable),
        "op after bare Error() must be unreachable, got {:?}",
        op_ctx_at_line(&a, 6, None)
    );
    assert!(
        op_ctx_at_line(&a, 7, Some("commit")).is(ControlContext::Unreachable),
        "Commit after bare Error() must be unreachable, got {:?}",
        op_ctx_at_line(&a, 7, Some("commit"))
    );
}

/// A bare unconditional `exit` makes following same-block sites `unreachable`.
#[test]
fn bare_exit_makes_following_unreachable() {
    let src = "codeunit 50100 A\n{\n    procedure P(var Cust: Record Customer)\n    begin\n        exit;\n        Cust.Modify();\n    end;\n}";
    let a = analyze(src, "P");
    assert!(
        op_ctx_at_line(&a, 6, None).is(ControlContext::Unreachable),
        "op after bare exit must be unreachable, got {:?}",
        op_ctx_at_line(&a, 6, None)
    );
}

// ===========================================================================
// unreachable: both-arms-terminating if
// ===========================================================================

/// An `if` whose then AND explicit else both terminate (both `exit`) → the
/// continuation after it is `unreachable`.
#[test]
fn both_arms_terminate_continuation_unreachable() {
    let src = "codeunit 50100 A\n{\n    procedure P(var Cust: Record Customer; flag: Boolean)\n    begin\n        if flag then\n            exit\n        else\n            exit;\n        Cust.Modify();\n    end;\n}";
    let a = analyze(src, "P");
    assert!(
        op_ctx_at_line(&a, 9, None).is(ControlContext::Unreachable),
        "continuation after both-arms-exit if must be unreachable, got {:?}",
        op_ctx_at_line(&a, 9, None)
    );
}

// ===========================================================================
// case with a terminating arm narrows to conditional, never unreachable
// ===========================================================================

/// ENG-865: statements no run falls out of, one shape per procedure.
pub const NO_FALL: &str = r#"codeunit 50100 A
{
    procedure Dead(var Cust: Record Customer; n: Integer; b: Boolean)
    begin
        case n of
            0: exit;
            else exit;
        end;
        Cust.Delete();
        if b then begin
            Cust.Modify();
            Error('x');
        end;
        case n of
            1: begin Cust.Insert(); Error('y'); end;
        end;
    end;

    procedure NoElse(var Cust: Record Customer; n: Integer)
    begin
        case n of
            0: exit;
            1: exit;
        end;
        Cust.Delete();
    end;

    procedure OneFalls(var Cust: Record Customer; n: Integer)
    begin
        case n of
            0: exit;
            else Cust.Insert();
        end;
        Cust.Delete();
    end;

    procedure Arm(var Cust: Record Customer; n: Integer; b: Boolean)
    begin
        if b then begin
            Cust.Modify();
            case n of
                0: exit;
                else exit;
            end;
        end;
        Cust.Delete();
    end;

    procedure WithExit(var Cust: Record Customer; b: Boolean; d: Boolean)
    begin
        if b then begin
            with Cust do begin
                if d then exit;
                Modify();
            end;
            Error('x');
        end;
    end;

    procedure Loop(var Cust: Record Customer; n: Integer; b: Boolean; d: Boolean)
    begin
        while n > 0 do begin
            if b then begin
                if d then break else continue;
                Cust.Insert();
                if n = 2 then begin Cust.Modify(); break; end;
                Error('x');
            end;
            Cust.Delete();
        end;
        Cust.FindFirst();
    end;

    procedure Trap(var Cust: Record Customer)
    begin
        asserterror begin
            Cust.Get('X');
            exit;
        end;
        Cust.Delete();
    end;

    procedure DeadSplit(var Cust: Record Customer; n: Integer; b: Boolean)
    begin
        exit;
        if b then begin
            if n = 2 then exit;
            Cust.Modify();
            Error('x');
        end;
    end;

    procedure WithLeaves(var Cust: Record Customer; b: Boolean)
    begin
        if b then begin
            Cust.Modify();
            with Cust do exit;
        end;
        Cust.Delete();
    end;
}"#;

/// ENG-865: after a `case` with an `else` whose every branch leaves, the code is
/// unreachable (line 9), and the error guards in it too (lines 11, 15), not
/// error-path. With no `else` (line 25), or with a branch that falls through (line
/// 34), it is conditional. In an arm that raises, a write in a `with` body after
/// its `exit` is error-path (line 54). What follows `if d then break else continue`
/// is unreachable (lines 65, 66). What follows an `asserterror` is reached whatever
/// its body does: the `Get` may raise before the `exit` (line 80; sol and Opus r1).
/// Breaks: `outcomes` takes any `case` as exhaustive -> line 25; a plain
/// `ErrorPath` in `walk_if_node` -> line 11, in `walk_case_node` -> line 15, in
/// `collect_arm` -> line 88; `flat` leaves a `with` closed -> line 54; the
/// `asserterror` falls through only after a proven raise -> line 80.
#[test]
fn what_follows_a_statement_no_run_falls_out_of_is_unreachable() {
    for (routine, line, want) in [
        ("Dead", 9, ControlContext::Unreachable),
        ("Dead", 11, ControlContext::Unreachable),
        ("Dead", 15, ControlContext::Unreachable),
        ("NoElse", 25, ControlContext::Conditional),
        ("OneFalls", 34, ControlContext::Conditional),
        ("Arm", 40, ControlContext::Conditional),
        ("Arm", 46, ControlContext::Conditional),
        ("WithExit", 54, ControlContext::ErrorPath),
        ("Loop", 65, ControlContext::Unreachable),
        ("Loop", 66, ControlContext::Unreachable),
        ("Loop", 69, ControlContext::LoopBody),
        ("Trap", 80, ControlContext::Conditional),
        ("DeadSplit", 88, ControlContext::Unreachable),
    ] {
        let got = op_ctx_at_line(&analyze(NO_FALL, routine), line, None);
        assert!(got.is(want), "{routine} line {line}: {got:?}");
    }
}

/// A `case` with one terminating arm (`exit`), one fall-through arm and no `else`
/// narrows the continuation to `conditional`, never `unreachable`.
#[test]
fn case_with_terminating_arm_continuation_conditional_not_unreachable() {
    let src = "codeunit 50100 A\n{\n    procedure P(var Cust: Record Customer; i: Integer)\n    begin\n        case i of\n            1:\n                exit;\n            2:\n                Cust.Insert();\n        end;\n        Cust.Modify();\n    end;\n}";
    let a = analyze(src, "P");
    // Continuation after the case (line 11).
    let cont = op_ctx_at_line(&a, 11, None);
    assert!(
        cont.is(ControlContext::Conditional),
        "continuation after case-with-terminating-arm must narrow to conditional, got {:?}",
        cont
    );
    assert!(
        !cont.is(ControlContext::Unreachable),
        "continuation after case-with-terminating-arm must NEVER be unreachable, got {:?}",
        cont
    );
}

// ===========================================================================
// TryFunction → control-context ABSENT on all sites
// ===========================================================================

/// A `[TryFunction]` routine yields NO control-context on any site (the walker
/// returns empty maps → the field is absent). Every op/callsite must map to None.
#[test]
fn tryfunction_all_contexts_absent() {
    let src = "codeunit 50100 A\n{\n    [TryFunction]\n    procedure TryIt(var Cust: Record Customer)\n    begin\n        Cust.FindSet();\n        if Cust.IsEmpty() then\n            Cust.Modify();\n        Commit();\n    end;\n}";
    let a = analyze(src, "TryIt");
    assert!(
        !a.operation_sites.is_empty(),
        "fixture sanity: TryFunction routine should still have operation sites"
    );
    for op in &a.operation_sites {
        let ctx = a.by_operation.get(&op.id).copied();
        assert!(
            ctx.is_none(),
            "TryFunction op `{}` @line {} must have ABSENT context, got {:?}",
            op.kind,
            op.source_anchor.start_line,
            Ctx(ctx)
        );
    }
    for cs in &a.call_sites {
        let ctx = a.by_callsite.get(&cs.id).copied();
        assert!(
            ctx.is_none(),
            "TryFunction call site @line {} must have ABSENT context, got {:?}",
            cs.source_anchor.start_line,
            Ctx(ctx)
        );
    }
}

// ===========================================================================
// IsHandled polarity: upgrades only the TS-recognized region for eligible vars
// ===========================================================================

/// Positive polarity (`if IsHandled then exit;`) on an ELIGIBLE by-var Boolean
/// param upgrades the CONTINUATION (after the guard) to `is-handled-guarded`, and
/// nothing before it.
#[test]
fn ishandled_positive_upgrades_continuation_only() {
    let src = "codeunit 50100 A\n{\n    procedure P(var IsHandled: Boolean; var Cust: Record Customer)\n    begin\n        Cust.FindSet();\n        if IsHandled then\n            exit;\n        Cust.Modify();\n    end;\n}";
    let a = analyze(src, "P");
    // eligibility sanity.
    assert!(
        a.eligibility
            .by_var_bool_params
            .iter()
            .any(|n| n == "ishandled"),
        "IsHandled must be an eligible by-var bool param, got {:?}",
        a.eligibility.by_var_bool_params
    );
    // Before the guard (line 5) → unchanged top-level.
    assert!(
        op_ctx_at_line(&a, 5, None).is(ControlContext::TopLevel),
        "op BEFORE positive guard must stay top-level, got {:?}",
        op_ctx_at_line(&a, 5, None)
    );
    // After the guard (line 8) → upgraded to is-handled-guarded.
    assert!(
        op_ctx_at_line(&a, 8, None).is(ControlContext::IsHandledGuarded),
        "continuation after positive IsHandled guard must be is-handled-guarded, got {:?}",
        op_ctx_at_line(&a, 8, None)
    );
}

/// Negative polarity (`if not IsHandled then <body>`) on an ELIGIBLE var upgrades
/// the BODY of the then-arm to `is-handled-guarded` (not the continuation).
#[test]
fn ishandled_negative_upgrades_body_only() {
    let src = "codeunit 50100 A\n{\n    procedure P(var IsHandled: Boolean; var Cust: Record Customer)\n    begin\n        if not IsHandled then\n            Cust.Modify();\n    end;\n}";
    let a = analyze(src, "P");
    assert!(
        op_ctx_at_line(&a, 6, None).is(ControlContext::IsHandledGuarded),
        "negative IsHandled guard then-body must be is-handled-guarded, got {:?}",
        op_ctx_at_line(&a, 6, None)
    );
}

/// An INELIGIBLE var (a by-VALUE bool param, not by-var) does NOT upgrade: the
/// negative-polarity body stays `conditional`, never `is-handled-guarded`. This is
/// the eligibility-discrimination invariant — only `var` bool params (and
/// published bool vars) qualify.
#[test]
fn ishandled_ineligible_by_value_param_does_not_upgrade() {
    let src = "codeunit 50100 A\n{\n    procedure P(flag: Boolean; var Cust: Record Customer)\n    begin\n        if not flag then\n            Cust.Modify();\n    end;\n}";
    let a = analyze(src, "P");
    assert!(
        a.eligibility.by_var_bool_params.is_empty() && a.eligibility.published_bool_vars.is_empty(),
        "by-value bool param must NOT be eligible, got byVar={:?} pub={:?}",
        a.eligibility.by_var_bool_params,
        a.eligibility.published_bool_vars
    );
    let body = op_ctx_at_line(&a, 6, None);
    assert!(
        body.is(ControlContext::Conditional),
        "ineligible (by-value) negative guard body must stay conditional, got {:?}",
        body
    );
    assert!(
        !body.is(ControlContext::IsHandledGuarded),
        "ineligible var must NEVER upgrade to is-handled-guarded, got {:?}",
        body
    );
    // Lattice sanity: the ineligible body (conditional) strictly outranks both an
    // absent context and top-level — i.e. it landed at conditional, not below.
    assert!(
        body.rank() > Ctx(None).rank(),
        "conditional must outrank absent"
    );
    assert!(
        body.rank() > Ctx(Some(ControlContext::TopLevel)).rank(),
        "conditional must outrank top-level"
    );
}
