//! CST → IR lowering — the ONLY grammar-aware logic above the raw layer.
//!
//! Phase 1a (this step): outer structure — objects → routines → params / return
//! type / locals / globals. Statement/expression bodies (`RoutineDecl.body`) and
//! `temporary` detection are filled by the next Phase-1 step and validated against
//! the legacy walk under dual-run (spec §5). Unmodelled-but-present nodes are never
//! silently dropped — they surface as `SyntaxIssue` / IR `Unknown`.

use crate::casing::IdentifierFoldExt;
use crate::ir::{
    AlFile, BinaryOp, Block, BlockId, BlockItem, CaseBranch, Expr, ExprId, ExprKind, Ir, Literal,
    ObjectDecl, ObjectKind, Origin, Param, ParseStatus, Point, PreprocGroup, REQUEST_PAGE_MEMBER,
    RoutineDecl, RoutineKind, SourceComment, Stmt, StmtId, StmtKind, SyntaxIssue, TypeOp, UnaryOp,
    VarDecl,
};
use crate::raw::{FieldName, FlatTree, RawKind, RawNode};
use crate::schema::{PreprocRole, preproc_role};

/// Maximum AL syntactic nesting depth (statement or expression) the statement/
/// expression lowerer will descend into via ordinary recursion.
///
/// `lower_stmt` / `lower_expr` (mutually recursive with several plumbing helpers:
/// `lower_branch`, `lower_code_block`, `lower_stmt_seq`, `lower_block_child`,
/// `lower_case_body`, `lower_opt_field`, `lower_branch_field`, …) are a classic
/// recursive-descent walk with no bound of its own — a generated or hostile file
/// (`x := 1 + 1 + … 50k terms`, or 50k-deep nested `if`) recurses the NATIVE call
/// stack proportionally to input size, and release builds are `panic=abort`, so a
/// stack overflow is an uncatchable process kill (T2.1). This budget makes the
/// caller's big stack (`al_sem::big_stack`) belt-and-suspenders rather
/// than load-bearing: past this depth, lowering fails closed — a `SyntaxIssue` +
/// `ExprKind::Unknown` / `StmtKind::Unknown` — instead of recursing further.
///
/// `depth` counts `lower_stmt` / `lower_expr` stack frames specifically (the two
/// truly self-recursive functions) — plumbing helpers forward it unchanged — so
/// it tracks AL syntactic nesting depth, not raw native-frame count.
///
/// This repo's other depth-budget precedent (`MAX_CBOR_DEPTH`,
/// `src/engine/gate/snapshot_deserialize.rs`) uses 256; **measured empirically**
/// against the actual small-stack red fixture this budget exists for (a 50k-term
/// binary-expression chain lowered on a 1 MiB thread — the LSP main thread's real
/// Windows stack size), 256 was NOT safe: an unoptimized debug build's `lower_expr`
/// / `lower_opt_field` frame pair is large enough that 256 levels came within the
/// failure margin (crashed at 256, passed at 224). 128 gives a comfortable ~2x
/// safety margin under that measured boundary, in the WORST case (debug,
/// unoptimized — a release build's smaller, optimized frames make this even safer
/// there). Still nowhere near what real AL source nests to, so a legitimate file
/// never trips it. Re-measure (`cargo test -p al-syntax deep_`) if this recursive
/// family's frame footprint changes materially.
const MAX_LOWER_DEPTH: u32 = 128;

/// Lower a parsed file root into the owned IR.
pub fn lower_file(root: RawNode, source: &str) -> AlFile {
    // ENG-1211: code in a shape this lowerer doesn't read whole is as lost as code in an error.
    let unread = unread_shapes::first(root, source);
    let parse_status = if root.has_error() || unread.is_some() {
        ParseStatus::Recovered
    } else {
        ParseStatus::Clean
    };
    let mut ir = Ir::new();
    let mut issues = Vec::new();
    let mut objects = Vec::new();
    begin_file(root, source);
    collect_objects(root, source, &mut ir, &mut issues, &mut objects, false);
    // ENG-163: the file's namespace (one per file, `namespace A.B;`), the
    // global namespace when it declares none.
    let ns = file_namespace(root, source);
    for o in &mut objects {
        o.namespace.clone_from(&ns);
    }
    let with_the_file = namespace_with_the_file(root, source);
    for o in &mut objects {
        o.namespace_with_the_file.clone_from(&with_the_file);
    }
    // ... and the namespaces it imports (`using A.B;`).
    let mut usings = (Vec::new(), Vec::new());
    file_usings(root, source, false, &mut usings);
    for o in &mut objects {
        o.using_namespaces.clone_from(&usings.0);
        o.using_namespaces_in_arms.clone_from(&usings.1);
    }
    // ... and the `#pragma implicitwith` state over each object (Fable r15).
    let (pragmas, groups) = if mentions_implicit_with(source) {
        implicit_with_pragmas(root, source)
    } else {
        Default::default()
    };
    for o in &mut objects {
        let header = object_header_at(&groups, o.origin.byte().start);
        o.implicit_with_off = implicit_with_at(&pragmas, header);
        // ENG-595: each request page reads the state at its own `requestpage` keyword.
        let mut states = o
            .request_pages
            .iter()
            .map(|rp| implicit_with_at(&pragmas, rp.byte().start));
        o.request_page_implicit_with_off = match states.next() {
            None => o.implicit_with_off,
            Some(first) => {
                if states.all(|s| s == first) {
                    first
                } else {
                    None
                }
            }
        };
    }
    ir.mark_conditional_vars(CONDITIONAL_VARS.with(|v| std::mem::take(&mut *v.borrow_mut())));
    let comments = collect_comments(root, source);
    attach_docs(&mut objects, &comments, source);
    // The arenas are push-built; a parse can live as long as a resident
    // session keeps its dependency tier (context-server stage 3), so it keeps
    // no spare capacity.
    ir.shrink_to_fit();
    crate::ir::exact_size(&mut objects);
    objects
        .iter_mut()
        .for_each(crate::ir::ObjectDecl::exact_size);
    let errors = root.has_error().then(|| recovery_of(root, source));
    let recovery = match unread {
        Some((line, anywhere)) => Some(crate::ir::Recovery {
            // The first line where code may be lost, of an error or of a shape.
            line: errors.map_or(line, |e| if e.lost { line.min(e.line) } else { line }),
            lost: true,
            anywhere: anywhere || errors.is_some_and(|e| e.anywhere) || runs_without_a_name(source),
            cut_header: unread_shapes::first_cut_header(root, source),
        }),
        None => errors,
    };
    AlFile {
        objects,
        ir,
        issues,
        parse_status,
        recovery,
        comments,
    }
}

/// [`crate::ir::Recovery`] of a file whose parse has errors (ENG-593). The whole
/// text is searched, not the error nodes' alone: recovery also reads good code
/// after an error as something else. A word in a comment counts too; that only
/// makes the answer more careful.
fn recovery_of(root: RawNode, source: &str) -> crate::ir::Recovery {
    let is_object = |n: RawNode| object_kind_of(n.kind()).is_some();
    let spots = root.recovery_spots(&is_object, &|_| false);
    let line = spots.first().map_or(1, |(row, _)| *row as u32 + 1);
    if !spots.is_empty()
        && root
            .recovery_spots(&is_object, &|n| is_whole_subscriber(n, source))
            .is_empty()
    {
        return crate::ir::Recovery {
            line,
            lost: false,
            anywhere: false,
            cut_header: None,
        };
    }
    let anywhere = spots.is_empty()
        || spots.iter().any(|(_, in_body)| !in_body)
        || runs_without_a_name(source);
    crate::ir::Recovery {
        line,
        lost: true,
        anywhere,
        cut_header: None,
    }
}

/// An extension or implementer that is still there may have lost a trigger or a
/// procedure, which code in other files runs without naming it.
fn runs_without_a_name(source: &str) -> bool {
    let text = source.to_ascii_lowercase();
    [
        "eventsubscriber",
        "tableextension",
        "pageextension",
        "reportextension",
        "enumextension",
        "implements",
    ]
    .iter()
    .any(|word| text.contains(word))
}

/// Whether `n` is an `[EventSubscriber(…)]` whose own errors lost no code: it is on
/// one line, its brackets are its own and the only ones (so no procedure or second
/// attribute was swallowed), and it is on a procedure. The subscriber is then in the
/// model, with the arguments that could not be read as a gap
/// (`ParsedSubscriberArgs::is_unreadable`). An error in that procedure, or in an
/// attribute between, is an error of its own to the caller.
fn is_whole_subscriber(n: RawNode, source: &str) -> bool {
    if !n.is_named() || n.kind() != RawKind::AttributeItem {
        return false;
    }
    let name = n
        .field(FieldName::Attribute)
        .and_then(|a| a.field(FieldName::Name))
        .is_some_and(|name| name.text(source).eq_ignore_ascii_case("eventsubscriber"));
    let closed = n
        .last_child()
        .is_some_and(|c| c.kind_str() == "]" && !c.is_missing());
    let text = n.text(source);
    if !name
        || !closed
        || n.start_position().row != n.end_position().row
        || text.matches('[').count() != 1
        || text.matches(']').count() != 1
    {
        return false;
    }
    let mut next = n.next_named_sibling();
    while let Some(s) = next {
        match s.kind() {
            RawKind::AttributeItem
            | RawKind::PreprocSplitAttribute
            | RawKind::Comment
            | RawKind::MultilineComment => {
                next = s.next_named_sibling();
            }
            RawKind::Procedure => return true,
            _ => return false,
        }
    }
    false
}

/// Every comment in the file, in source order (see [`AlFile::comments`]).
/// Comments are grammar `extras`: they can sit under any node, so no collector's
/// walk reaches them all; [`comment_nodes`] finds them from the text.
fn collect_comments(root: RawNode, source: &str) -> Vec<SourceComment> {
    source_comments(comment_nodes(root, source), source)
}

/// The [`SourceComment`] of each comment node, in order.
fn source_comments(nodes: Vec<RawNode>, source: &str) -> Vec<SourceComment> {
    nodes
        .into_iter()
        .map(|n| {
            let start = n.byte_range().start;
            let line_start = source[..start].rfind('\n').map_or(0, |i| i + 1);
            SourceComment {
                text: n.text(source).to_string(),
                block: n.kind() == RawKind::MultilineComment,
                own_line: source[line_start..start].trim().is_empty(),
                origin: origin_of(n),
            }
        })
        .collect()
}

/// The kinds [`comment_nodes`] returns.
const COMMENT_KINDS: [&str; 2] = ["comment", "multiline_comment"];

/// Every named `comment` / `multiline_comment` node of the tree `root`, in document
/// order: what a walk of the whole tree finds (`descendants_of_kinds`, kept as
/// [`scan_oracle_disagreements`]'s reference), without the walk (ENG-119: the walk was
/// ~2.8 % of a cache-off one-shot `analyze` on a large workspace).
///
/// Both kinds are tokens that start with `//` or `/*` (grammar `comment`,
/// `multiline_comment`, and the scanner's `_directive_cr_comment` aliased to
/// `comment`), so every comment starts at a `/` followed by `/` or `*`. At each such
/// byte the leaf covering it is the comment that starts there, if any: a comment is a
/// leaf (a token). A `//` inside a string or inside another comment finds that leaf
/// instead, which does not start there. Tokens do not overlap, so byte order is
/// document order. The bytes are asked in increasing order of one forward
/// `LeafLocator`, so a file of many comments costs about one walk
/// (review r1, sol: a lookup from the root per comment was quadratic in a wide file).
fn comment_nodes<'t>(root: RawNode<'t>, source: &str) -> Vec<RawNode<'t>> {
    let bytes = source.as_bytes();
    let mut out = Vec::new();
    let mut leaves = root.leaf_locator();
    let mut at = 0;
    // `match_indices` with a char pattern is a memchr search.
    for (p, _) in source.match_indices('/') {
        if p < at {
            continue;
        }
        at = p + 1;
        if !matches!(bytes.get(p + 1), Some(b'/' | b'*')) {
            continue;
        }
        let Some(n) = leaves.leaf_at(p) else {
            continue;
        };
        if n.is_named() && COMMENT_KINDS.contains(&n.kind_str()) {
            let r = n.byte_range();
            // The skip past `r.end` alone keeps a marker inside a comment from adding
            // it again; the start check is a second guard (proved together: dropping
            // both lists such comments twice).
            if r.start == p {
                out.push(n);
            }
            at = at.max(r.end);
        }
    }
    out
}

/// ENG-119's test oracle: where the lowerer's narrowed scans of `source` disagree with
/// the whole-tree walks they replaced. Each scan's result is all the IR reads from it,
/// so no disagreement means the same IR. Compared: the comments ([`comment_nodes`]
/// against `descendants_of_kinds`), the build-varying preproc ranges
/// ([`preproc_ranges`] against an unconditional walk), and every object node's
/// `RunObject` values ([`collect_run_objects`] against the walk that enters every
/// subtree). Empty when they all agree. Test-only: the r0 corpus and CDO's dependency
/// files run it (`al_syntax` tests, `lib_cdo`).
#[doc(hidden)]
pub fn scan_oracle_disagreements(source: &str) -> Vec<String> {
    let tree = FlatTree::parse(source);
    let root = tree.root();
    let mut bad = Vec::new();
    // The `SourceComment`s themselves (text, block, own line, origin with its kind id).
    let (new, old) = (
        source_comments(comment_nodes(root, source), source),
        source_comments(root.descendants_of_kinds(&COMMENT_KINDS), source),
    );
    let ids = |v: &[SourceComment]| v.iter().map(|c| c.origin.kind_id()).collect::<Vec<_>>();
    if new != old || ids(&new) != ids(&old) {
        bad.push(format!("comments: new {new:?}, old {old:?}"));
    }
    let (new, old) = (
        preproc_ranges(root, source),
        root.named_ranges_where(is_varying_preproc),
    );
    if new != old {
        bad.push(format!("preproc ranges: new {new:?}, old {old:?}"));
    }
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        if n.kind() == RawKind::PreprocSplitDeclaration || object_kind_of(n.kind()).is_some() {
            let (mut new, mut old) = (Vec::new(), Vec::new());
            collect_run_objects(n, source, &mut new);
            run_objects_under(n, source, &|_| true, &mut old);
            if new != old {
                bad.push(format!(
                    "run objects of {} {:?}: new {new:?}, old {old:?}",
                    n.kind_str(),
                    n.byte_range()
                ));
            }
        }
        stack.extend(n.named_children());
    }
    bad
}

/// Fill the `doc` of every routine, field and action from the file's comments
/// (the rule is on [`RoutineDecl::doc`]). Adjacency is decided by line numbers,
/// never by tree parent: the parse tree hangs a comment on whatever node is
/// open, e.g. a `///` above `field(1; …)` is a child of `fields_section`.
fn attach_docs(objects: &mut [ObjectDecl], comments: &[SourceComment], source: &str) {
    if comments.is_empty() {
        return;
    }
    // Rows that hold one `//` comment and nothing else.
    let line_comments: std::collections::HashMap<u32, &str> = comments
        .iter()
        .filter(|c| !c.block && c.own_line)
        .map(|c| (c.origin.start.row, c.text.as_str()))
        .collect();
    if line_comments.is_empty() {
        return;
    }
    let lines: Vec<&str> = source.lines().collect();
    let doc_above = |row: u32| doc_run_above(row, &line_comments, &lines);
    for obj in objects {
        for r in &mut obj.routines {
            let row = r
                .attributes_parsed
                .iter()
                .map(|a| a.origin.start.row)
                .chain([r.origin.start.row])
                .min()
                .unwrap_or(r.origin.start.row);
            r.set_doc(doc_above(row));
        }
        for f in &mut obj.fields {
            f.doc = doc_above(f.origin.start.row);
        }
        for a in &mut obj.actions {
            a.doc = doc_above(a.origin.start.row);
        }
    }
}

/// The doc run ending on the line just above `row` (see [`RoutineDecl::doc`]):
/// walk up while each line is a lone `//` comment or a `#region` / `#endregion`
/// line; anything else (blank, code, `/* */`, another directive) ends it.
fn doc_run_above(
    row: u32,
    line_comments: &std::collections::HashMap<u32, &str>,
    lines: &[&str],
) -> Option<String> {
    let mut run = Vec::new();
    let mut r = row;
    while r > 0 {
        r -= 1;
        if let Some(text) = line_comments.get(&r) {
            run.push(doc_line(text));
            continue;
        }
        let line = lines.get(r as usize).map_or("", |l| l.trim_start());
        let is_region = |p: &str| {
            line.get(..p.len())
                .is_some_and(|h| h.eq_ignore_ascii_case(p))
        };
        if is_region("#region") || is_region("#endregion") {
            continue;
        }
        break;
    }
    if run.is_empty() {
        return None;
    }
    run.reverse();
    Some(run.join("\n"))
}

/// One doc line: the comment without its marker (`///`, else `//`) and one space
/// after it, trailing white space removed.
fn doc_line(text: &str) -> &str {
    let t = text.trim_end();
    let body = t
        .strip_prefix("///")
        .or_else(|| t.strip_prefix("//"))
        .unwrap_or(t);
    body.strip_prefix(' ').unwrap_or(body)
}

/// The namespace a file declares at its top (`namespace A.B;` → `A.B`);
/// `Some("")` when it declares none (the global namespace); `None` when its
/// only `namespace` line sits in an `#if` arm, so a build may have another or
/// none (Fable r11): not known.
fn file_namespace(root: RawNode, source: &str) -> Option<String> {
    let mut in_arm = false;
    for child in root.named_children() {
        if child.kind() == RawKind::NamespaceDeclaration {
            return child
                .field(FieldName::Name)
                .map(|n| namespace_name(n, source));
        }
        if is_preproc_wrapper(child) && has_namespace_line(child) {
            in_arm = true;
        }
    }
    if in_arm { None } else { Some(String::new()) }
}

/// ENG-1285: the namespace of a file that one `#if` without another arm holds whole, its `namespace`
/// line included: every build that has the file's objects has them there. `None` for any other file.
/// Microsoft wraps a table that moved to another app like this.
fn namespace_with_the_file(root: RawNode, source: &str) -> Option<String> {
    let mut top = structural_children(root);
    top.retain(|n| n.kind() != RawKind::Pragma);
    let [whole] = top[..] else {
        return None;
    };
    // An `#if` without its `#endif` is another node.
    if whole.kind() != RawKind::PreprocConditionalObject {
        return None;
    }
    let members = structural_children(whole);
    let other_arm = |n: &RawNode| matches!(n.kind(), RawKind::PreprocElif | RawKind::PreprocElse);
    if members.iter().any(other_arm) {
        return None;
    }
    let line = members
        .iter()
        .find(|n| n.kind() == RawKind::NamespaceDeclaration)?;
    let name = line.field(FieldName::Name)?;
    Some(namespace_name(name, source))
}

/// The segments of a dotted name; a comment or a directive line between two of them is none.
fn name_segments(n: RawNode) -> Vec<RawNode> {
    let mut segments = structural_children(n);
    segments.retain(|s| {
        !matches!(
            s.kind(),
            RawKind::Pragma
                | RawKind::PreprocRegion
                | RawKind::PreprocEndregion
                | RawKind::PreprocDefine
                | RawKind::PreprocUndef
        )
    });
    segments
}

/// A `namespace` or `using` name by its segments, so a comment or a line break inside it is no part
/// of it (`A. /* old */ B` is `A.B`).
fn namespace_name(n: RawNode, source: &str) -> String {
    let segments = name_segments(n);
    if segments.is_empty() {
        return ident_text(n, source);
    }
    let texts: Vec<_> = segments.iter().map(|s| ident_text(*s, source)).collect();
    texts.join(".")
}

/// A `namespace` line somewhere in this `#if` wrapper.
fn has_namespace_line(n: RawNode) -> bool {
    n.named_children().any(|c| {
        c.kind() == RawKind::NamespaceDeclaration
            || (is_preproc_wrapper(c) && has_namespace_line(c))
    })
}

/// The namespaces a file imports (`using A.B;`), in order: those at the top
/// level, and those in a top-level `#if` arm (only some builds import them;
/// review sol r12, finding 3).
fn file_usings(root: RawNode, source: &str, in_arm: bool, out: &mut (Vec<String>, Vec<String>)) {
    for child in root.named_children() {
        if child.kind() == RawKind::UsingStatement {
            if let Some(n) = child.field(FieldName::Namespace) {
                let ns = namespace_name(n, source);
                if in_arm { &mut out.1 } else { &mut out.0 }.push(ns);
            }
        } else if is_preproc_wrapper(child) {
            file_usings(child, source, true, out);
        }
    }
}

/// One `#pragma implicitwith …` line: its byte offset, `Some(true)` for
/// `disable`, `Some(false)` for `restore`, `None` for anything else; and
/// whether it sits in an `#if` arm (only some builds run it).
struct ImplicitWithPragma {
    at: usize,
    off: Option<bool>,
    in_arm: bool,
}

/// Every `#pragma implicitwith` in the file, in document order. The grammar
/// places a `pragma` node at the top level or inside an object.
/// The walk is a loop over an explicit stack, not recursion: it visits every
/// node, so a recursive walk overflows the native stack on deep nesting the
/// lowerer's depth budget handles (a 50k-deep expression; T2.1's tests).
///
/// ENG-1177: a pragma is in an arm when an `#if` before it is still open. The kind of the node
/// around it does not decide: above the `namespace` line that is a `preproc_pragma_only`, and a
/// split object header is a `preproc_split_declaration`. The second list: each `#if` group's start
/// and its `#endif`, for [`object_header_at`].
fn implicit_with_pragmas(
    root: RawNode,
    source: &str,
) -> (Vec<ImplicitWithPragma>, Vec<(usize, usize)>) {
    let mut out = Vec::new();
    // Each `#if` (`true`) and `#endif`, by where it starts.
    let mut directives = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        for c in node.named_children() {
            if c.kind() != RawKind::Pragma {
                if matches!(c.kind(), RawKind::PreprocIf | RawKind::PreprocEndif) {
                    let opens = c.kind() == RawKind::PreprocIf;
                    directives.push((c.byte_range().start, opens));
                }
                stack.push(c);
                continue;
            }
            // `#pragma`, `# pragma` and `#PRAGMA` alike (alc 18.0.41,
            // `r22-pragma-probe.sh`): the words after the `#`.
            let words: Vec<String> = c
                .text(source)
                .trim_start()
                .trim_start_matches('#')
                .split_whitespace()
                .map(str::to_ascii_lowercase)
                .collect();
            if words.first().map(String::as_str) == Some("pragma")
                && words.get(1).map(String::as_str) == Some("implicitwith")
            {
                let off = match words.get(2).map(String::as_str) {
                    Some("disable") => Some(true),
                    Some("restore") => Some(false),
                    _ => None,
                };
                out.push(ImplicitWithPragma {
                    at: c.byte_range().start,
                    off,
                    in_arm: false,
                });
            }
        }
    }
    // The stack visits out of document order; `implicit_with_at` reads it in order.
    out.sort_by_key(|p| p.at);
    directives.sort_unstable();
    let (mut groups, mut open) = (Vec::new(), Vec::new());
    for (at, opens) in directives {
        if opens {
            open.push(at);
        } else if let Some(from) = open.pop() {
            groups.push((from, at));
        }
    }
    // Never closed (a parse error): it holds the rest of the file.
    groups.extend(open.into_iter().map(|from| (from, usize::MAX)));
    for p in &mut out {
        p.in_arm = groups.iter().any(|&(from, to)| from < p.at && p.at < to);
    }
    (out, groups)
}

/// Where the `implicitwith` state over the object at byte `at` is read: its header. A header split
/// across `#if` arms starts with its `#if` and is over at the `#endif`: a pragma in an arm counts.
fn object_header_at(groups: &[(usize, usize)], at: usize) -> usize {
    let split = groups.iter().find(|&&(from, _)| from == at);
    split.map_or(at, |&(_, to)| to)
}

/// The file may hold an `implicitwith` pragma: the word in any case (alc reads
/// a pragma's words ignoring case and spacing; `implicit with` as two words is
/// another, unknown pragma, AL0628; `r22-pragma-probe.sh`). A byte scan, so the
/// walk above, which visits every node, runs only in the few files that need
/// it (ENG-163 speed: the walk cost a noticeable share of the lowering).
fn mentions_implicit_with(source: &str) -> bool {
    source
        .as_bytes()
        .windows(b"implicitwith".len())
        .any(|w| w.eq_ignore_ascii_case(b"implicitwith"))
}

/// The `implicitwith` state in force at byte `at` (an object's header, a
/// `requestpage` keyword): the last pragma before it decides (`Some(false)`
/// with none). That pragma in an `#if` arm, or naming no known state, leaves it
/// not known (`None`). ENG-595: alc 18.0.41 reads an object's state at its
/// header and a request page's at `requestpage` (probe `partial2`), so a pragma
/// later in the object does not count for either.
fn implicit_with_at(pragmas: &[ImplicitWithPragma], at: usize) -> Option<bool> {
    let mut state = Some(false);
    for p in pragmas.iter().filter(|p| p.at < at) {
        state = if p.in_arm { None } else { p.off };
    }
    state
}

/// The per-file state every walk over one file's tree starts from: no range or
/// build context from another file (an unwinding lowering) may reach this one,
/// so the IR is a function of the text alone (ENG-110 caches it). The lowerer
/// and the declared-reference pass ([`declared_refs_of`]) both start here.
fn begin_file(root: RawNode, source: &str) {
    CONDITIONAL_VARS.with(|v| v.borrow_mut().clear());
    BUILD_CONTEXT.with(|s| s.borrow_mut().clear());
    PREPROC_WALK.with(|f| f.set(root.has_error()));
    PREPROC_RANGES.with(|s| *s.borrow_mut() = preproc_ranges(root, source));
    FILE_DEFINES.with(|f| {
        let t = source.to_ascii_lowercase();
        f.set(t.contains("#define") || t.contains("#undef"));
    });
}

/// One object of [`object_nodes`]: its node, its kind, whether it sits in an
/// `#if` arm (only some builds declare it), the symbols those arms decide, and the bytes
/// its header is read from: the node's, or those of a split header's arms ([`header_copies`]).
type ObjectNodeEntry<'t> = (RawNode<'t>, ObjectKind, bool, Syms, Header);
type Header = Vec<std::ops::Range<usize>>;

fn in_header(n: &RawNode, header: &Header) -> bool {
    let at = n.byte_range().start;
    header.iter().any(|h| h.contains(&at))
}

/// The first `name` child of `node` within `header` ([`ObjectNodeEntry`]).
fn header_field<'t>(node: RawNode<'t>, name: FieldName, header: &Header) -> Option<RawNode<'t>> {
    (node.children_by_field(name).into_iter()).find(|n| in_header(n, header))
}

/// ENG-1186: the arms of a split header (`preproc_split_declaration`) that do not all name the
/// same base object: the kind, symbols and bytes of each arm that some build of `ctx` has. Each
/// is an object of its own over the shared body, as whole `#if` copies are, so a base of one
/// build is never read as the base of every build. When every arm names one base (with or without
/// its namespace), or none does, the header stays one object with the bytes of all those arms,
/// read from the first; its symbols are `ctx`'s. `None` when no build of `ctx` has an arm.
fn header_copies(
    node: RawNode,
    source: &str,
    ctx: &[(String, bool)],
) -> Option<Vec<(ObjectKind, Syms, Header)>> {
    let arms: Vec<_> = preproc_branches(node, source, ctx)
        .into_iter()
        .filter_map(|(syms, live, items)| {
            let bytes = items.first()?.byte_range().start..items.last()?.byte_range().end;
            let header = vec![bytes];
            header_field(node, FieldName::ObjectName, &header)?;
            let syms = consistent(ctx, &syms).filter(|_| live)?;
            Some((header_kind(items), syms, header))
        })
        .collect();
    // Each arm's base: its qualifier's segments, empty for a bare name, and its name.
    let bases: Vec<Option<(Vec<String>, String)>> = (arms.iter())
        .map(|a| {
            let n = header_field(node, FieldName::BaseObject, &a.2)?;
            let segments = if n.kind() == RawKind::QualifiedName {
                structural_children(n)
            } else {
                vec![n]
            };
            let fold = |s: RawNode| ident_text(s, source).fold_identifier();
            let mut segments: Vec<String> = segments.into_iter().map(fold).collect();
            let name = segments.pop()?;
            Some((segments, name))
        })
        .collect();
    // One object, with its namespace in one arm and without in another (BC 24 gave Microsoft's
    // objects theirs). Two namespaces are two objects.
    let same = |a: &Option<(Vec<String>, String)>, b: &Option<(Vec<String>, String)>| match (a, b) {
        (Some((q, a)), Some((r, b))) => a == b && (q == r || q.is_empty() || r.is_empty()),
        (None, None) => true,
        _ => false,
    };
    if bases.iter().all(|a| bases.iter().all(|b| same(a, b))) {
        let kind = arms.first()?.0;
        let header = arms.into_iter().flat_map(|a| a.2).collect();
        return Some(vec![(kind, ctx.to_vec(), header)]);
    }
    Some(arms)
}

/// The top-level object declarations, document order: each node, its kind,
/// whether it sits in an `#if` arm (only some builds declare it) and the
/// symbols its enclosing arms decide (ENG-652: its routines exist only in those
/// builds). An arm the enclosing arms decide false holds no object of any build
/// and is skipped. Descends namespaces and preproc wrappers (which may enclose
/// objects in BC 24+ / `#if` builds). The one object walk: the lowerer and the
/// declared-reference pass both read it, so they agree on which objects exist.
fn object_nodes<'t>(
    children: impl IntoIterator<Item = RawNode<'t>>,
    source: &str,
    in_arm: bool,
    ctx: &[(String, bool)],
    out: &mut Vec<ObjectNodeEntry<'t>>,
) {
    for child in children {
        let kind = if child.kind() == RawKind::PreprocSplitDeclaration {
            Some(split_declaration_kind(child))
        } else {
            object_kind_of(child.kind())
        };
        if kind.is_some() && unread_shapes::cut_header(child) {
            continue;
        }
        if child.kind() == RawKind::PreprocSplitDeclaration
            && let Some(copies) = header_copies(child, source, ctx)
        {
            let in_arm = in_arm || copies.len() > 1;
            out.extend(
                (copies.into_iter())
                    .map(|(kind, syms, header)| (child, kind, in_arm, syms, header)),
            );
            continue;
        }
        match kind {
            Some(kind) => out.push((child, kind, in_arm, ctx.to_vec(), vec![child.byte_range()])),
            None => {
                // Descend containers that may hold objects (namespace, preproc).
                if child.kind() == RawKind::NamespaceDeclaration {
                    object_nodes(child.named_children(), source, in_arm, ctx, out);
                } else if is_preproc_wrapper(child) {
                    for (syms, live, items) in preproc_branches(child, source, ctx) {
                        if let (true, Some(inner)) = (live, consistent(ctx, &syms)) {
                            object_nodes(items, source, true, &inner, out);
                        }
                    }
                }
            }
        }
    }
}

/// Lower every object of [`object_nodes`].
fn collect_objects(
    node: RawNode,
    source: &str,
    ir: &mut Ir,
    issues: &mut Vec<crate::ir::SyntaxIssue>,
    out: &mut Vec<ObjectDecl>,
    in_arm: bool,
) {
    let mut nodes = Vec::new();
    object_nodes(node.named_children(), source, in_arm, &[], &mut nodes);
    for (child, kind, in_arm, ctx, header) in nodes {
        let mut found = Vec::new();
        let mut o = lower_object(child, kind, source, &ctx, &header, ir, &mut found);
        // The copies of a split header share one body: each issue in it counts once.
        if header != [child.byte_range()] {
            found.retain(|i| !issues.contains(i));
        }
        issues.append(&mut found);
        // ENG-1186: another build may have a copy of it that extends another object.
        if in_arm && o.extends_target.is_some() {
            let names = declared_calls::body_names(child, source, &ctx);
            o.declared_calls.extend(names);
        }
        // ENG-163 (Fable r12 adversarial pass, `e1.al`, `t1.al`): an
        // object only some builds declare (a table extension behind a
        // feature symbol, a table declared once per arm) has its fields
        // and keys in some builds only.
        if in_arm {
            o.fields.iter_mut().for_each(|f| f.conditional = true);
            o.keys_conditional.iter_mut().for_each(|k| *k = true);
            o.query_columns.iter_mut().for_each(|c| c.3 = true);
            // ENG-256: only some builds declare the object itself.
            o.conditional = true;
        }
        out.push(o);
    }
}

/// ENG-163: every object's declared references in one file's tree, document
/// order, by the lowerer's own object walk ([`object_nodes`]): a pass of its
/// own, run only for the consumers that declare them (the lowerer no longer
/// does; ENG-163 speed). `start` is the object's start byte, as its
/// `ObjectDecl::origin` has it.
pub fn declared_refs_of(root: RawNode, source: &str) -> Vec<crate::ir::ObjectDeclaredRefs> {
    begin_file(root, source);
    let mut nodes = Vec::new();
    object_nodes(root.named_children(), source, false, &[], &mut nodes);
    nodes
        .into_iter()
        .map(|(node, kind, ..)| {
            let (refs, request_page_tables, host_table_absent) =
                declared_refs::collect(node, source, kind);
            crate::ir::ObjectDeclaredRefs {
                kind,
                start: origin_of(node).byte().start,
                refs: refs.into(),
                request_page_tables,
                host_table_absent,
            }
        })
        .collect()
}

/// An `#if`/`#else` region whose arms hold whole members ([`PreprocRole::Arms`]). The lowerer
/// descends BOTH branches (legacy indexes both for BC version-compat).
///
/// **Union-read semantics, stated honestly (Task 3, preproc foundations
/// plan).** Every collector that calls this (objects via `collect_objects`,
/// routines via `collect_routines`, globals/locals via `collect_globals`,
/// statements via `lower_block_child`, object properties via
/// `collect_properties`, `implements` via `extract_implements`) treats `#if`
/// as TRANSPARENT: it unions the content of every branch — including a dead
/// `#if UNDEFINED_SYMBOL .. #endif` branch that would never compile in for
/// ANY real build — into one flat IR. This is a deliberate SUPERSET
/// over-approximation:
/// - **Sound for absence proofs** — if a member is absent from the union, it
///   is absent from every possible build, so "not found anywhere in the
///   union" is a valid non-existence witness.
/// - **NOT sound for resolution CONFIDENCE** — a resolved call route may
///   target dead-branch code that never actually compiles into the running
///   app. Nothing downstream should read "the engine resolved this call" as
///   proof the target is reachable in a specific build without also
///   accounting for `#if` conditionality.
/// - A singular per-branch VALUE (an object property like `SourceTable`) can
///   therefore disagree across branches after this union-read — the
///   consuming layer (`crate::program`) must degrade a genuine disagreement
///   rather than pick one (see `collect_properties`'s doc); a purely additive
///   list-valued union (`implements`) needs no such degrade (see
///   `extract_implements`'s doc).
fn is_preproc_wrapper(n: RawNode) -> bool {
    preproc_role(n.kind()) == Some(PreprocRole::Arms)
}

/// ENG-1177: [`is_preproc_wrapper`], or an `#if` whose arms also cut the braces round them: what
/// stands in an arm is in that arm's builds only, what follows the `#endif` in every build.
fn has_member_arms(n: RawNode) -> bool {
    matches!(
        preproc_role(n.kind()),
        Some(PreprocRole::Arms | PreprocRole::CutArms)
    )
}

/// Non-trivia named children, in document order — the ONE shared filter for every
/// positional argument/child-list read (H-8, Tier-1.4 preproc plan). A `comment` /
/// `multiline_comment` is a legal named child almost anywhere (grammar `extra`), so a
/// bare `named_children()` scan silently lets it occupy a real positional slot: as the
/// sole child of a `parenthesized_expression` (replacing the real inner expression), as
/// a phantom argument in a `call_expression`'s `argument_list` (breaking arity-exact
/// dispatch), or in an `[Attribute(...)]`'s `attribute_argument_list` (shifting every
/// later positional read — e.g. `parse_event_subscriber_ir`'s `attr.args[N]` — silently
/// unregistering the whole construct). Every one of those sites now goes through here.
fn structural_children(node: RawNode) -> Vec<RawNode> {
    node.named_children()
        .filter(|c| crate::schema::class_of(c.kind()) != crate::schema::Class::Trivia)
        .collect()
}

/// The kind of a header split across `#if` arms (`preproc_split_declaration`): its
/// FIRST header's object keyword, the first-branch-wins policy its name and id
/// already follow. It can split any object kind; it used to be lowered as a
/// Codeunit whatever it was (S9.0e: an `enum` in System Application).
fn split_declaration_kind(node: RawNode) -> ObjectKind {
    header_kind(node.named_children())
}

/// The kind of a header's nodes: its object keyword's.
fn header_kind<'t>(nodes: impl IntoIterator<Item = RawNode<'t>>) -> ObjectKind {
    use ObjectKind as O;
    nodes
        .into_iter()
        .find_map(|c| {
            Some(match c.kind() {
                RawKind::CodeunitKeyword => O::Codeunit,
                RawKind::EnumKeyword => O::Enum,
                RawKind::TableKeyword => O::Table,
                RawKind::PageKeyword => O::Page,
                RawKind::ReportKeyword => O::Report,
                RawKind::QueryKeyword => O::Query,
                RawKind::XmlportKeyword => O::XmlPort,
                RawKind::PermissionsetKeyword => O::PermissionSet,
                RawKind::TableextensionKeyword => O::TableExtension,
                RawKind::PageextensionKeyword => O::PageExtension,
                RawKind::ReportextensionKeyword => O::ReportExtension,
                RawKind::EnumextensionKeyword => O::EnumExtension,
                RawKind::PermissionsetextensionKeyword => O::PermissionSetExtension,
                RawKind::InterfaceKeyword => O::Interface,
                _ => return None,
            })
        })
        .unwrap_or(O::Other)
}

fn object_kind_of(k: RawKind) -> Option<ObjectKind> {
    use ObjectKind as O;
    Some(match k {
        RawKind::CodeunitDeclaration => O::Codeunit,
        // Its kind is its header's (`split_declaration_kind`); `Other` here only
        // keeps it an object for `enclosing_member` detection.
        RawKind::PreprocSplitDeclaration => O::Other,
        RawKind::TableDeclaration => O::Table,
        RawKind::TableextensionDeclaration => O::TableExtension,
        RawKind::PageDeclaration => O::Page,
        RawKind::PageextensionDeclaration => O::PageExtension,
        RawKind::ReportDeclaration => O::Report,
        RawKind::ReportextensionDeclaration => O::ReportExtension,
        RawKind::QueryDeclaration => O::Query,
        RawKind::XmlportDeclaration => O::XmlPort,
        RawKind::EnumDeclaration => O::Enum,
        RawKind::EnumextensionDeclaration => O::EnumExtension,
        RawKind::InterfaceDeclaration => O::Interface,
        RawKind::ControladdinDeclaration => O::ControlAddIn,
        RawKind::EntitlementDeclaration => O::Entitlement,
        RawKind::PermissionsetDeclaration => O::PermissionSet,
        RawKind::PermissionsetextensionDeclaration => O::PermissionSetExtension,
        RawKind::ProfileDeclaration => O::Profile,
        _ => return None,
    })
}

fn lower_object(
    node: RawNode,
    kind: ObjectKind,
    source: &str,
    object_ctx: &[(String, bool)],
    header: &Header,
    ir: &mut Ir,
    issues: &mut Vec<crate::ir::SyntaxIssue>,
) -> ObjectDecl {
    let id = header_field(node, FieldName::ObjectId, header)
        .and_then(|n| n.text(source).trim().parse::<i64>().ok());
    let name = header_field(node, FieldName::ObjectName, header)
        .map(|n| ident_text(n, source))
        .unwrap_or_default();
    // Every arm's, also where each arm is a copy of its own ([`header_copies`]).
    let mut other_names: Vec<String> = Vec::new();
    for n in node.children_by_field(FieldName::ObjectName) {
        let other = ident_text(n, source);
        if !(std::iter::once(&name).chain(&other_names)).any(|n| n.eq_fold_identifier(&other)) {
            other_names.push(other);
        }
    }

    // Routines: every procedure/trigger anywhere in the object subtree (incl. field
    // /action triggers nested in sections, and both #if/#else branches). A dataitem
    // trigger carries its enclosing dataitem's source table (implicit-`Rec` type).
    // `dataset_ctx` starts `false` (Task 1, dataitem-receivers plan) — it only ever
    // becomes `true` while descending a report/report-extension `dataset` section, and
    // is force-reset to `false` on entering `requestpage` (REQUESTPAGE ISOLATION).
    let cond_syms = CondIndex::new(node, source);
    let mut routine_nodes = Vec::new();
    // Entries still pending at the object's end dangle and attach to nothing.
    // ENG-652: every routine exists only in the builds of the object's own arms.
    collect_routines(
        node.named_children().collect(),
        None,
        None,
        false,
        object_ctx,
        Vec::new(),
        &cond_syms,
        source,
        issues,
        &mut routine_nodes,
    );
    // A `#if`-split header yields one routine per arm (see `header_arms`). Each arm
    // takes the pending entries whose guard a build of that arm can satisfy, read
    // under that joined guard (`lower_routine` deduplicates them).
    let mut routines = Vec::new();
    for (r, attr_items, di_table, member, in_dataset_modify_context, ctx) in routine_nodes {
        let (arms, shared_from) = header_arms(r);
        for arm in arms {
            let conds = arm_conditions(r, &arm);
            let a_syms = arm_symbols(r, &arm, source);
            routines.push(lower_routine(
                r,
                attr_items
                    .iter()
                    .filter_map(|e| {
                        consistent(&e.guard, &a_syms)
                            .filter(|_| arm_live(&conds, source, &e.guard))
                            .map(|guard| PendingAttr {
                                node: e.node,
                                guard,
                                conditional: e.conditional,
                                origins: join_origins(&e.origins, &a_syms),
                            })
                    })
                    .collect(),
                di_table.clone(),
                member,
                in_dataset_modify_context,
                (&arm, shared_from),
                &ctx,
                source,
                ir,
                issues,
            ));
        }
    }
    mark_attributes_some_arm_lacks(&mut routines);

    // Report dataitems and XmlPort table elements (name, source-table) — the name is
    // in scope as a record var across all the object's routines. Empty otherwise.
    let mut dataitems = Vec::new();
    let mut dataitem_tables_written = Vec::new();
    let mut temporary_dataitems = Vec::new();
    if matches!(
        kind,
        ObjectKind::Report | ObjectKind::ReportExtension | ObjectKind::XmlPort
    ) {
        collect_dataitems(node, source, &mut dataitems, &mut dataitem_tables_written);
        collect_temporary_dataitems(node, source, &mut temporary_dataitems);
    }
    let mut query_columns = Vec::new();
    if kind == ObjectKind::Query {
        collect_query_columns(node, "", source, false, &mut query_columns);
    }
    let mut dataset_items = Vec::new();
    if matches!(
        kind,
        ObjectKind::Report | ObjectKind::ReportExtension | ObjectKind::XmlPort | ObjectKind::Query
    ) {
        collect_dataset_items(node, source, &mut dataset_items);
    }

    // Extension `extends` target (the grammar's `base_object` field) — None for
    // non-extension objects (no such field).
    //
    // Grammar 5.0.0 also admits `extends Contoso.Sales."Base"` (`qualified_name`, read
    // as its last segment: objects carry no namespace) and `extends 50101` (`integer`).
    // The number is kept as the target's text, but every consumer looks the target up
    // by name, so it finds nothing; the `SyntaxIssue` says so.
    let extends_target = header_field(node, FieldName::BaseObject, header)
        .map(|n| {
            if n.kind() == RawKind::Integer {
                issues.push(SyntaxIssue {
                    message: "`extends` names its base object by number — the base is \
                              not resolved (targets are looked up by name)"
                        .to_string(),
                    origin: origin_of(n),
                });
            }
            reference_name(n, source)
        })
        .filter(|s| !s.is_empty());
    // ENG-163: the qualifier of a qualified target (every segment but the last).
    // Any arm's: the arms of one header name one object ([`header_copies`]).
    let (qualified, bare): (Vec<_>, Vec<_>) = (node.children_by_field(FieldName::BaseObject))
        .into_iter()
        .filter(|n| n.is_named() && in_header(n, header))
        .partition(|n| n.kind() == RawKind::QualifiedName);
    let extends_namespace_in_some_builds = !qualified.is_empty() && !bare.is_empty();
    let extends_namespace = qualified.first().and_then(|&n| {
        let segs = name_segments(n);
        let (_, ns) = segs.split_last()?;
        (!ns.is_empty()).then(|| {
            ns.iter()
                .map(|s| ident_text(*s, source))
                .collect::<Vec<_>>()
                .join(".")
        })
    });

    // `implements` interface names (Codeunit / Enum / Interface).
    let (implements_qualifiers, implements): (Vec<_>, Vec<_>) = if matches!(
        kind,
        ObjectKind::Codeunit | ObjectKind::Enum | ObjectKind::Interface
    ) {
        extract_implements(node, source)
    } else {
        Vec::new()
    }
    .into_iter()
    .unzip();
    let (interface_extends_qualifiers, interface_extends): (Vec<_>, Vec<_>) =
        if kind == ObjectKind::Interface {
            interface_extends_names(node, source)
        } else {
            Vec::new()
        }
        .into_iter()
        .unzip();

    // Page controls (Page / PageExtension).
    let mut page_controls = Vec::new();
    if matches!(kind, ObjectKind::Page | ObjectKind::PageExtension) {
        collect_page_controls(node, source, &mut page_controls, issues);
    }

    // Table fields + keys (Table / TableExtension).
    let mut fields = Vec::new();
    let mut keys = LoweredKeys::default();
    if matches!(kind, ObjectKind::Table | ObjectKind::TableExtension) {
        collect_table_fields_keys(node, source, &mut fields, &mut keys, issues, false);
    }

    // Object globals: var_sections under the declaration_body (not inside routines).
    // Object-level properties (SourceTable / TableNo / PageType / …) are siblings.
    // Both collectors descend preproc wrappers (both `#if`/`#else` branches) —
    // `collect_properties` mirrors `collect_globals`'s established pattern (Task
    // 3, preproc foundations plan: a `#if`-wrapped property was previously
    // silently dropped by a flat `body.named_children()` scan; see that
    // function's doc for the union-read + program-layer-degrade contract).
    let mut globals = Vec::new();
    let mut properties = Vec::new();
    let mut protected_globals = Vec::new();
    let mut enum_values = Vec::new();
    let mut request_page_tables = Vec::new();
    let mut source_table_in_some_builds = false;
    VARS_INCOMPLETE.with(|f| f.set(false));
    if let Some(body) = node.field(FieldName::Body) {
        for member in body.named_children() {
            collect_globals(member, source, &mut globals);
            collect_protected_names(member, source, &mut protected_globals);
            collect_properties(member, source, false, &mut properties);
            if matches!(kind, ObjectKind::Enum | ObjectKind::EnumExtension) {
                collect_enum_values(member, source, &mut enum_values);
            }
            if matches!(kind, ObjectKind::Report | ObjectKind::XmlPort) {
                collect_request_page_tables(
                    member,
                    source,
                    false,
                    &mut request_page_tables,
                    &mut source_table_in_some_builds,
                );
            }
        }
        // ENG-595: a page's `SourceTable` and a codeunit's `TableNo` alike.
        let implicit_rec_property = match kind {
            ObjectKind::Page => Some("sourcetable"),
            ObjectKind::Codeunit => Some("tableno"),
            _ => None,
        };
        if let Some(property) = implicit_rec_property {
            let members: Vec<RawNode> = body.named_children().collect();
            source_table_in_some_builds =
                declared_refs::some_builds_only(&members, source, property);
        }
    }
    let mut request_pages = Vec::new();
    if kind == ObjectKind::XmlPort {
        collect_xmlport_text_nodes(node, source, &mut globals);
    }
    // ENG-80 (spec §4.2 C): globals the list misses make every routine's Text proof
    // over a global fail closed.
    if VARS_INCOMPLETE.with(|f| f.replace(false)) {
        for b in routines.iter().filter_map(|r| r.body) {
            ir.mark_globals_incomplete(b);
        }
    }
    // ENG-80 (sol r2): a request page (report, XMLport) is a declaration scope of its own
    // between a routine's locals and the object's globals, and its `var` sections are not
    // read. Its routines' names then prove nothing past their locals.
    if let Some(body) = node.field(FieldName::Body) {
        // Every request page, a `#if` around it included.
        let mut pages = Vec::new();
        let mut stack: Vec<_> = body.named_children().collect();
        while let Some(c) = stack.pop() {
            if c.kind() == RawKind::RequestpageSection {
                pages.push(c);
            } else if is_preproc_wrapper(c) {
                stack.extend(c.named_children());
            }
        }
        // ENG-595: in document order (the stack visits out of it).
        pages.sort_by_key(|c| c.byte_range().start);
        request_pages = pages.iter().map(|c| origin_of(*c)).collect();
        for rp in pages
            .into_iter()
            .filter(|c| contains_kind(*c, RawKind::VarSection))
        {
            let range = rp.byte_range();
            for b in routines
                .iter()
                .filter(|r| range.contains(&r.origin.byte().start))
                .filter_map(|r| r.body)
            {
                ir.mark_globals_incomplete(b);
            }
        }
    }
    ir.mark_conditional_vars(CONDITIONAL_VARS.with(|v| std::mem::take(&mut *v.borrow_mut())));
    let mut run_objects = Vec::new();
    collect_run_objects(node, source, &mut run_objects);

    // Page actions (pages, page extensions, and a report's request page), and the names
    // expressions outside the routines may call.
    let mut actions = Vec::new();
    let expressions = matches!(
        kind,
        ObjectKind::Page
            | ObjectKind::PageExtension
            | ObjectKind::Report
            | ObjectKind::ReportExtension
            | ObjectKind::XmlPort
            | ObjectKind::Table
            | ObjectKind::TableExtension
    );
    let (declared_calls, expression_divides) =
        declared_calls::collect(node, source, object_ctx, expressions);
    if matches!(
        kind,
        ObjectKind::Page
            | ObjectKind::PageExtension
            | ObjectKind::Report
            | ObjectKind::ReportExtension
    ) {
        collect_actions(node, source, &mut actions);
        link_action_triggers(&mut actions, &routines);
    }

    ObjectDecl {
        kind,
        id,
        name,
        other_names,
        routines,
        globals,
        protected_globals,
        properties,
        dataitems,
        dataitem_tables_written,
        temporary_dataitems,
        query_columns,
        dataset_items,
        extends_target,
        extends_namespace,
        extends_namespace_in_some_builds,
        namespace: Some(String::new()),
        namespace_with_the_file: None,
        using_namespaces: Vec::new(),
        using_namespaces_in_arms: Vec::new(),
        implicit_with_off: Some(false),
        request_pages,
        request_page_implicit_with_off: Some(false),
        request_page_tables,
        source_table_in_some_builds,
        keys_conditional: keys.conditional,
        keys_enabled: keys.enabled,
        implements,
        interface_extends,
        implements_qualifiers,
        interface_extends_qualifiers,
        page_controls,
        fields,
        keys: keys.members,
        run_objects,
        declared_calls,
        expression_divides,
        enum_values,
        actions,
        // A header split across arms; `collect_objects` adds "in an arm".
        conditional: node.kind() == RawKind::PreprocSplitDeclaration,
        preproc_context: object_ctx.to_vec(),
        origin: origin_of(node),
    }
}

/// Whether `k` is an action declaration (see [`crate::ir::ObjectDecl::actions`]).
/// Shared with [`crate::symbol_props`], so the LSP's on-demand action lookup and
/// the IR agree on what an action is.
pub(crate) fn is_action_declaration(k: RawKind) -> bool {
    matches!(
        k,
        RawKind::ActionDeclaration
            | RawKind::SystemactionDeclaration
            | RawKind::FileuploadactionDeclaration
            | RawKind::CustomactionDeclaration
    )
}

/// Every action declaration under `node`, outside code, document order. An
/// action holds no action, so a match is not descended.
fn collect_actions(node: RawNode, source: &str, out: &mut Vec<crate::ir::ActionDecl>) {
    for child in node.named_children() {
        match child.kind() {
            RawKind::CodeBlock => {}
            k if is_action_declaration(k) => out.push(lower_action(child, source)),
            _ => collect_actions(child, source, out),
        }
    }
}

/// Lower one action declaration. Its properties go through
/// [`collect_properties`], so an `#if`-wrapped or whole-value `#if` property gives
/// one value per arm, as for fields. `triggers` and `doc` are filled later.
fn lower_action(node: RawNode, source: &str) -> crate::ir::ActionDecl {
    let name = node
        .field(FieldName::Name)
        .map(|n| ident_text(n, source))
        .unwrap_or_default();
    let mut props = Vec::new();
    for body in node.children_by_field(FieldName::Body) {
        for member in body.named_children() {
            collect_properties(member, source, false, &mut props);
        }
    }
    let kind_str = node.kind_str();
    crate::ir::ActionDecl {
        name,
        kind: kind_str.strip_suffix("_declaration").unwrap_or(kind_str),
        caption: literal_values(&props, "caption"),
        tooltip: literal_values(&props, "tooltip"),
        run_object: props
            .iter()
            .filter(|p| p.name == "runobject" && !p.value.is_empty())
            .map(|p| p.value.clone())
            .collect(),
        triggers: Vec::new(),
        doc: None,
        origin: origin_of(node),
    }
}

/// Point each action at its triggers: the routines whose enclosing member is the
/// action node itself (same byte range). `collect_routines` makes the innermost
/// named node around a trigger its member, and that is the action declaration.
fn link_action_triggers(actions: &mut [crate::ir::ActionDecl], routines: &[RoutineDecl]) {
    if actions.is_empty() {
        return;
    }
    let mut by_member: std::collections::HashMap<std::ops::Range<usize>, Vec<usize>> =
        std::collections::HashMap::new();
    for (i, r) in routines.iter().enumerate() {
        if r.kind == RoutineKind::Trigger
            && let Some((_, member)) = &r.enclosing_member
        {
            by_member.entry(member.byte()).or_default().push(i);
        }
    }
    for a in actions {
        a.triggers = by_member.get(&a.origin.byte()).cloned().unwrap_or_default();
    }
}

/// The text of each `name` property's value that starts with a plain string
/// literal, one per `#if` arm (see [`crate::ir::FieldDecl::caption`]).
fn literal_values(props: &[crate::ir::ObjectProperty], name: &str) -> Vec<String> {
    props
        .iter()
        .filter(|p| p.name == name)
        .filter_map(|p| leading_literal_text(&p.value))
        .collect()
}

/// ENG-741: every `name` property's leading literal text, one entry per
/// property (per `#if` arm), never dropping an arm: `None` for a value that is
/// no plain literal ([`leading_literal_text`]) and for a property only some
/// builds may have (`conditional`), so arms that differ never read as one.
fn arm_literals(props: &[crate::ir::ObjectProperty], name: &str) -> Vec<Option<String>> {
    props
        .iter()
        .filter(|p| p.name == name)
        .map(|p| {
            if p.conditional {
                None
            } else {
                leading_literal_text(&p.value)
            }
        })
        .collect()
}

/// ENG-741: every `OptionMembers` property under `node` (a field body member),
/// one entry per property, descending preproc wrappers as
/// [`collect_properties`] does: its members ([`option_member_list`]), or
/// `None` when they are not known, which a property inside an `#if` arm or
/// with a whole-value `#if` always is (some build may have other members).
fn collect_option_members(
    node: RawNode,
    source: &str,
    in_arm: bool,
    out: &mut Vec<Option<Vec<String>>>,
) {
    match node.kind() {
        RawKind::Property => {
            let is_members = node
                .field(FieldName::Name)
                .is_some_and(|n| n.text(source).trim().fold_identifier() == "optionmembers");
            if is_members {
                out.push(if in_arm {
                    None
                } else {
                    node.field(FieldName::Value)
                        .and_then(|v| option_member_list(v, source))
                });
            }
        }
        _ if is_preproc_wrapper(node) => {
            for c in node.named_children() {
                collect_option_members(c, source, true, out);
            }
        }
        _ => {}
    }
}

/// ENG-741: an `OptionMembers` value's members in ordinal order. A blank
/// member has no node (`,,`, a leading or trailing `,`), so the slots are
/// counted by the commas between the named children: a slot no
/// `option_member` fills is `""`. Comments are nodes of their own and drop
/// out. `None` for anything else in the list (an `#if` group, so the members
/// differ by build; a recovery node) and for a value that is neither a list
/// nor one name (a whole-value `#if`).
fn option_member_list(v: RawNode, source: &str) -> Option<Vec<String>> {
    let member = |n: RawNode| {
        ident_text(n, source)
            .replace("\"\"", "\"")
            .trim()
            .to_string()
    };
    match v.kind() {
        RawKind::OptionMemberList => {}
        RawKind::Identifier | RawKind::QuotedIdentifier => return Some(vec![member(v)]),
        _ => return None,
    }
    let mut out = Vec::new();
    let mut slot: Option<String> = None;
    let mut pos = v.byte_range().start;
    for c in v.named_children() {
        let range = c.byte_range();
        for _ in source[pos..range.start].matches(',') {
            out.push(slot.take().unwrap_or_default());
        }
        pos = range.end;
        match c.kind() {
            RawKind::OptionMember if slot.is_none() => slot = Some(member(c)),
            RawKind::Comment | RawKind::MultilineComment => {}
            _ => return None,
        }
    }
    for _ in source[pos..v.byte_range().end].matches(',') {
        out.push(slot.take().unwrap_or_default());
    }
    out.push(slot.unwrap_or_default());
    Some(out)
}

/// The text of the string literal a raw property value starts with, when the
/// literal is the whole value or is followed by `,` (`'It''s', Comment = 'c'`
/// gives `It's`; the grammar's `caption_value` is that literal followed by its
/// attributes). `None` for any other value. Public for the engine's reads of
/// raw object properties (`ObjectProperty::value`), such as an object's
/// `Caption`, so both sides read a caption by one rule.
pub fn leading_literal_text(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    if bytes.first() != Some(&b'\'') {
        return None;
    }
    // `'` is ASCII, so every index below is a char boundary.
    let mut i = 1;
    loop {
        match *bytes.get(i)? {
            b'\'' if bytes.get(i + 1) == Some(&b'\'') => i += 2,
            b'\'' => break,
            _ => i += 1,
        }
    }
    let rest = raw[i + 1..].trim_start();
    if !rest.is_empty() && !rest.starts_with(',') {
        return None;
    }
    crate::ir::al_string_literal_text(&raw[..=i])
}

/// Collect enum `value` declarations, descending preproc wrappers (every arm),
/// as [`collect_properties`] does. A value's `Implementation` properties go
/// through [`collect_properties`] too, so an `#if` in the value body or around
/// the property value gives one entry per arm.
fn collect_enum_values(node: RawNode, source: &str, out: &mut Vec<crate::ir::EnumValueDecl>) {
    match node.kind() {
        RawKind::EnumValueDeclaration => {
            // A nameless value exists only in a recovered parse, which the
            // engine's `parse_incomplete` gate (#264 Task 2) already leaves open.
            let Some(name) = node.field(FieldName::ValueName) else {
                return;
            };
            let mut properties = Vec::new();
            if let Some(body) = node.field(FieldName::Body) {
                for member in body.named_children() {
                    collect_properties(member, source, false, &mut properties);
                }
            }
            out.push(crate::ir::EnumValueDecl {
                name: ident_text(name, source),
                ordinal: node
                    .field(FieldName::ValueId)
                    .and_then(|n| n.text(source).trim().parse().ok()),
                caption: arm_literals(&properties, "caption"),
                implementations: properties
                    .into_iter()
                    .filter(|p| p.name == "implementation")
                    .map(|p| p.value)
                    .collect(),
                origin: origin_of(node),
            });
        }
        _ if is_preproc_wrapper(node) => {
            for c in node.named_children() {
                collect_enum_values(c, source, out);
            }
        }
        _ => {}
    }
}

/// Every `RunObject` property value anywhere under `node`, outside code blocks
/// (see [`crate::ir::ObjectDecl::run_objects`]). Properties go through
/// [`lower_property`], so a whole-value `#if` gives one value per arm.
///
/// ENG-119: the walk visits only the subtrees whose text holds `runobject` (any ASCII
/// case). A property is kept when its folded name is `runobject`; the fold maps no
/// non-ASCII char onto ASCII and every char to one char, so that name's own text is
/// `runobject` in some ASCII case, and it lies inside the property and every node above
/// it. Every other subtree holds no such property. Most objects hold none at all.
/// The full walk was ~1.7 % of a cache-off one-shot `analyze` on a large workspace.
fn collect_run_objects(node: RawNode, source: &str, out: &mut Vec<String>) {
    const NAME: &str = "runobject";
    let start = node.byte_range().start;
    // ASCII lowercasing keeps every byte offset; `match_indices` is a fast substring search.
    let hits: Vec<usize> = node
        .text(source)
        .to_ascii_lowercase()
        .match_indices(NAME)
        .map(|(i, _)| start + i)
        .collect();
    if hits.is_empty() {
        return;
    }
    // Hits are sorted; the first one at or after `r.start` is the one that can fit.
    let holds_name = |r: std::ops::Range<usize>| {
        let i = hits.partition_point(|&h| h < r.start);
        hits.get(i).is_some_and(|&h| h + NAME.len() <= r.end)
    };
    run_objects_under(node, source, &holds_name, out);
}

/// [`collect_run_objects`]'s walk, into the children `enter` accepts (their byte
/// ranges). The full walk (`enter` always true) is [`scan_oracle_disagreements`]'s
/// reference.
fn run_objects_under(
    node: RawNode,
    source: &str,
    enter: &dyn Fn(std::ops::Range<usize>) -> bool,
    out: &mut Vec<String>,
) {
    for child in node.named_children() {
        if !enter(child.byte_range()) {
            continue;
        }
        match child.kind() {
            RawKind::CodeBlock => {}
            RawKind::Property => {
                let mut props = Vec::new();
                lower_property(child, source, false, &mut props);
                out.extend(
                    props
                        .into_iter()
                        .filter(|p| p.name == "runobject" && !p.value.is_empty())
                        .map(|p| p.value),
                );
            }
            _ => run_objects_under(child, source, enter, out),
        }
    }
}

/// `implements` interface names (unquoted, document order). Mirrors the legacy
/// `extract_implements_interfaces`: names after the `implements` keyword, or the
/// members of an `implements_clause` wrapper.
///
/// Descends preproc wrappers (Task 3, preproc foundations plan) — defensive
/// rather than fixing a live gap: the only grammar-reachable `#if`-conditional
/// `implements` shape today is `preproc_split_declaration` (`#if COND
/// codeunit 1 X implements A #else codeunit 1 X implements B #endif { .. }`),
/// which the grammar itself flattens — both branches' `_object_header`s
/// (hence both `implements_clause` nodes) are already direct siblings of
/// `node` with no wrapper in between, so the ORIGINAL flat loop already found
/// both unaided (verified: `implements_clause` is only ever reachable from
/// `_object_header`, which is never a `_body_element` — a generic
/// `preproc_conditional` cannot wrap it). The descend below keeps this walk
/// consistent with every other collector (`collect_globals`/
/// `collect_properties`/`lower_block_child`) and future-proofs against a
/// grammar evolution that wraps a body-scoped conditional interface clause.
///
/// A conflicting union (a different interface name per `#if` branch) is
/// captured as-is — BOTH names land in the result — and is intentionally
/// NEVER degraded at the program layer, unlike a singular property
/// (`SourceTable`/`TableNo`): every consumer of `ObjectDecl.implements`
/// (`ResolveIndex`'s interface-implementer index, `interface_route_
/// applicable`) only ever asks "does this object POSSIBLY implement
/// `iface`?" for ADDITIVE may-fire fan-out — never "pick the one interface
/// this object implements". Including an object under both of its
/// conditional interfaces over-approximates the implementer set (one branch
/// is always dead at compile time) but never fabricates a false SINGLE-
/// target confidence, so the union is sound without a degrade.
fn extract_implements(node: RawNode, source: &str) -> Vec<QualifiedRef> {
    let mut out = Vec::new();
    let mut saw_implements = false;
    extract_implements_walk(node, source, &mut saw_implements, &mut out);
    out
}

/// A reference's leading segments (`NsA` of `NsA.IDup`, the `"#<guid>#"`
/// app marker of synthesized text; ENG-152), if any, and its name.
type QualifiedRef = (Option<String>, String);

/// [`reference_name`] with the qualifier it drops: a `qualified_name`'s
/// segments before the last, each [`ident_text`], joined with `.`.
fn qualified_reference(n: RawNode, source: &str) -> QualifiedRef {
    let qualifier = (n.kind() == RawKind::QualifiedName)
        .then(|| {
            let segs = name_segments(n);
            let head: Vec<String> = segs[..segs.len().saturating_sub(1)]
                .iter()
                .map(|s| ident_text(*s, source))
                .collect();
            (!head.is_empty()).then(|| head.join("."))
        })
        .flatten();
    (qualifier, reference_name(n, source))
}

/// Recursive walk backing [`extract_implements`]. Returns `true` once a
/// declaration/code body boundary was crossed (propagated up so every
/// enclosing call also stops — mirrors the original flat loop's `break`).
fn extract_implements_walk(
    node: RawNode,
    source: &str,
    saw_implements: &mut bool,
    out: &mut Vec<QualifiedRef>,
) -> bool {
    for child in node.named_children() {
        match child.kind() {
            RawKind::ImplementsKeyword => *saw_implements = true,
            RawKind::ImplementsClause => implements_clause_names(child, source, out),
            RawKind::Identifier | RawKind::QuotedIdentifier if *saw_implements => {
                out.push((None, ident_text(child, source)));
            }
            // Stop at the object body / a routine body.
            RawKind::DeclarationBody | RawKind::CodeBlock if *saw_implements => return true,
            _ if is_preproc_wrapper(child)
                && extract_implements_walk(child, source, saw_implements, out) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// The interface names of an `implements_clause`. An `#if` group in the list
/// (`preproc_conditional_implements`, grammar 8682cb5f: `implements IA, #if X IB,
/// #endif IC`) gives the names of every arm, nested groups included: the same
/// union [`extract_implements`] already reads across a whole-header `#if`.
fn implements_clause_names(clause: RawNode, source: &str, out: &mut Vec<QualifiedRef>) {
    for sub in clause.named_children() {
        match sub.kind() {
            RawKind::Identifier | RawKind::QuotedIdentifier | RawKind::QualifiedName => {
                out.push(qualified_reference(sub, source));
            }
            RawKind::PreprocConditionalImplements => implements_clause_names(sub, source, out),
            _ => {}
        }
    }
}

/// An interface's `extends` list (grammar 5.4.0, tree-sitter-al #43): every
/// `extends_interface` entry of the declaration and of each `#if` group in the list
/// (`preproc_conditional_extends`, nested groups included), document order. Every arm's
/// names are kept: the same union [`extract_implements`] reads.
///
/// An interface whose node holds a parse error gives NO bases (GRM-05 review,
/// Fable; ENG-142): recovery can misread the list (`extends A.` before `#if X`
/// becomes `qualified_name(A, ERROR, X)`, read as base `X`). The object's own
/// node, not the file: an error in another object leaves this list as read.
fn interface_extends_names(node: RawNode, source: &str) -> Vec<QualifiedRef> {
    if node.has_error() {
        return Vec::new();
    }
    fn walk<'t>(n: RawNode<'t>, out: &mut Vec<RawNode<'t>>) {
        out.extend(n.children_by_field(FieldName::ExtendsInterface));
        for g in n.named_children() {
            if g.kind() == RawKind::PreprocConditionalExtends {
                walk(g, out);
            }
        }
    }
    let mut nodes = Vec::new();
    walk(node, &mut nodes);
    nodes.sort_by_key(|n| n.byte_range().start);
    nodes
        .into_iter()
        .map(|n| qualified_reference(n, source))
        // An empty name (`extends ""`) names nothing.
        .filter(|(_, s)| !s.is_empty())
        .collect()
}

/// Collect page `part` / `systempart` / `usercontrol` sections (name, kind, target),
/// document order. Recurses the layout but NOT into routine bodies. Mirrors the legacy
/// `extract_page_controls`.
fn collect_page_controls(
    node: RawNode,
    source: &str,
    out: &mut Vec<crate::ir::PageControl>,
    issues: &mut Vec<SyntaxIssue>,
) {
    // GRM-04 (grammar v5.3.0): a part/usercontrol header chosen per `#if` arm, the body
    // shared after `#endif`. Each arm holds its keyword, `name:` and `source:` in
    // order; every arm's control is collected, in arm order. A consumer that looks a
    // control up by name (`CurrPage.<part>`, `find_page_control`) takes the FIRST, so
    // it reads the first arm's target only; the `SyntaxIssue` says so. A `chartpart`
    // arm is skipped, as a plain `chartpart_section` is here, but still counted so
    // the later arms keep their own name and target.
    if node.kind() == RawKind::PreprocSplitPart {
        issues.push(SyntaxIssue {
            message: "part or usercontrol header chosen per `#if` arm — every arm's control \
                      is listed, and a lookup by name reads the first arm's target"
                .to_string(),
            origin: origin_of(node),
        });
        let kinds = node.named_children().filter_map(|c| match c.kind() {
            RawKind::PartKeyword => Some(Some("part")),
            RawKind::SystempartKeyword => Some(Some("systempart")),
            RawKind::UsercontrolKeyword => Some(Some("usercontrol")),
            RawKind::ChartpartKeyword => Some(None),
            _ => None,
        });
        let names = node.children_by_field(FieldName::Name);
        let sources = node.children_by_field(FieldName::Source);
        let hidden = control_hidden(node, source);
        for ((kind, name), src) in kinds.zip(names).zip(sources) {
            if let Some(kind) = kind {
                let (target_namespace, target) = qualified_reference(src, source);
                out.push(crate::ir::PageControl {
                    name: ident_text(name, source),
                    kind: kind.to_string(),
                    target,
                    target_namespace,
                    hidden,
                });
            }
        }
    }
    let kind = match node.kind() {
        RawKind::PartSection => Some("part"),
        RawKind::SystempartSection => Some("systempart"),
        RawKind::UsercontrolSection => Some("usercontrol"),
        _ => None,
    };
    if let Some(kind) = kind
        && let (Some(name), Some(src)) =
            (node.field(FieldName::Name), node.field(FieldName::Source))
    {
        // A qualified source (`part(Sub; KA.P)`, grammar 3752d75d, #49) gives its namespace and
        // its last segment; a number (`part(Sub; 50162)`, #51) stays its text.
        let (target_namespace, target) = qualified_reference(src, source);
        out.push(crate::ir::PageControl {
            name: ident_text(name, source),
            kind: kind.to_string(),
            target,
            target_namespace,
            hidden: control_hidden(node, source),
        });
    }
    // A page extension's layout `modify(X)` that writes `Visible` (any value, any build): X may
    // be shown although its own section says `Visible = false` (ENG-828).
    if matches!(
        node.kind(),
        RawKind::ModifyModification | RawKind::PreprocSplitModify
    ) && own_item_properties(node, source)
        .iter()
        .any(|(n, _, _)| n == "visible")
    {
        for t in node.children_by_field(FieldName::Target) {
            out.push(crate::ir::PageControl {
                name: ident_text(t, source),
                kind: "visibleoverride".to_string(),
                target: String::new(),
                target_namespace: None,
                hidden: false,
            });
        }
    }
    if node.kind() == RawKind::CodeBlock {
        return;
    }
    for c in node.named_children() {
        collect_page_controls(c, source, out, issues);
    }
}

/// Whether a page control section says `Visible = false` in every build (its own
/// properties; a `Visible` written only in `#if` arms, or as an expression, is not).
fn control_hidden(section: RawNode, source: &str) -> bool {
    bool_property(&own_item_properties(section, source), "visible", true) == Some(false)
}

/// Collect table `field(...)` declarations + `key(...)` member-name lists (prune at
/// match, document order). Mirrors the legacy `index_table` / `classify_field`.
///
/// `in_arm`: the walk is inside an `#if` arm, so a field found there is
/// [`crate::ir::FieldDecl::conditional`] (ENG-163, review sol r10).
fn collect_table_fields_keys(
    node: RawNode,
    source: &str,
    fields: &mut Vec<crate::ir::FieldDecl>,
    keys: &mut LoweredKeys,
    issues: &mut Vec<SyntaxIssue>,
    in_arm: bool,
) {
    let field = |child: RawNode, conditional: bool| crate::ir::FieldDecl {
        conditional,
        ..lower_field(child, source)
    };
    for child in node.named_children() {
        match child.kind() {
            RawKind::FieldDeclaration => fields.push(field(child, in_arm)),
            RawKind::KeyDeclaration => {
                // A key in an arm, or with an `#if` group in its list: some
                // builds may declare other members (sol r11).
                let (members, grouped) = key_members(child, source);
                keys.push(members, in_arm || grouped, key_enabled(child, source));
            }
            // A field or key whose HEADER differs per `#if` arm, with one shared body.
            // The header fields (`id`/`name`/`type`, or `name`/`fields`) repeat once per
            // arm on the node itself; `.field()` takes the first arm's, the
            // first-branch-wins policy of every split header (`PreprocSplitDeclaration`).
            // An arm may lead with complete fields/keys, which are ordinary children, so
            // the node is also descended — first, to keep document order.
            // `preproc_split_table_field_open` (grammar 2026-10) is the field whose BODY
            // opens inside the `#if` and closes after `#endif`; `preproc_split_key`
            // (2026-10) is the key analogue of `preproc_split_table_field`, which predates
            // them and was not read here before either.
            RawKind::PreprocSplitTableField | RawKind::PreprocSplitTableFieldOpen => {
                // Its arms' own complete fields are in an arm.
                collect_table_fields_keys(child, source, fields, keys, issues, true);
                // GRM-04 (grammar v5.3.0): `preproc_split_table_field_open` may open the
                // field in several arms (`#elif`/`#else`, or a nested group): the first
                // arm's header is read ([`lower_field`]), so say so where several arms open
                // it (their headers may still be equal).
                if child.kind() == RawKind::PreprocSplitTableFieldOpen
                    && field_header_count(child) > 1
                {
                    issues.push(SyntaxIssue {
                        message: "table field opened in several `#if` arms — the first \
                                  arm's id, name and type are read (the other arms' \
                                  headers are not modelled)"
                            .to_string(),
                        origin: origin_of(child),
                    });
                }
                // The split field: its first arm's header (name, id, type),
                // conditional, since another arm's build may name it otherwise
                // (review sol r11, finding 5); then one more conditional field
                // per other arm's NAME, with the shared body, so a name only a
                // later arm declares is in the model too (sol r12, finding 4;
                // Fable r12's `s.al`, either header order).
                let first = field(child, true);
                let mut seen = vec![first.name.fold_identifier()];
                fields.push(first);
                for name in split_header_names(child, source) {
                    let key = name.fold_identifier();
                    if !seen.contains(&key) {
                        seen.push(key);
                        fields.push(crate::ir::FieldDecl {
                            name,
                            conditional: true,
                            ..lower_field(child, source)
                        });
                    }
                }
            }
            RawKind::PreprocSplitKey => {
                collect_table_fields_keys(child, source, fields, keys, issues, true);
                // Its first arm's members only: conditional (sol r11).
                let (members, _) = key_members(child, source);
                keys.push(members, true, key_enabled(child, source));
            }
            _ => collect_table_fields_keys(
                child,
                source,
                fields,
                keys,
                issues,
                in_arm || is_preproc_wrapper(child),
            ),
        }
    }
}

/// A table's keys as the IR keeps them: three parallel lists (`ObjectDecl::keys`,
/// `keys_conditional`, `keys_enabled`).
#[derive(Default)]
struct LoweredKeys {
    members: Vec<Vec<String>>,
    conditional: Vec<bool>,
    enabled: Vec<Option<bool>>,
}

impl LoweredKeys {
    fn push(&mut self, members: Vec<String>, conditional: bool, enabled: Option<bool>) {
        self.members.push(members);
        self.conditional.push(conditional);
        self.enabled.push(enabled);
    }
}

/// A key's `Enabled` (`ObjectDecl::keys_enabled`): `Some(true)` when not written (the default),
/// `None` when the builds may differ (an `#if` arm, or two entries), the value is no literal, or
/// the key did not parse (its property may be lost).
fn key_enabled(key: RawNode, source: &str) -> Option<bool> {
    if key.has_error() {
        return None;
    }
    let mut props = Vec::new();
    for c in key
        .children_by_field(FieldName::Body)
        .into_iter()
        .flat_map(|body| body.named_children())
    {
        collect_properties(c, source, false, &mut props);
    }
    props.retain(|p| p.name == "enabled");
    match props.as_slice() {
        [] => Some(true),
        [p] if !p.conditional => match p.value.fold_identifier().as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// A key's member field names (unquoted, lowercased), from its `fields` list.
///
/// An `#if` group in the list (`preproc_conditional_field_list_items`, grammar
/// 8682cb5f) gives its first arm's names ([`conditional_list_arm`]): a key's fields
/// are ordered, so a union of the arms is a key no build declares. That is the
/// first-branch-wins policy `preproc_split_key` already follows for a split header.
/// The flag says the list held such a group (ENG-163: some builds declare other
/// members, `ObjectDecl::keys_conditional`).
fn key_members(key: RawNode, source: &str) -> (Vec<String>, bool) {
    let mut members = Vec::new();
    let mut grouped = false;
    if let Some(list) = key.field(FieldName::Fields) {
        let mut items = Vec::new();
        let mut run = Run::default();
        for m in list.named_children() {
            if m.kind() == RawKind::PreprocConditionalFieldListItems {
                grouped = true;
                conditional_list_arm(m, source, &mut run, &mut items);
            } else {
                items.push(m);
            }
        }
        for m in items {
            if matches!(m.kind(), RawKind::Identifier | RawKind::QuotedIdentifier) {
                members.push(ident_text(m, source).fold_identifier());
            }
        }
    }
    (members, grouped)
}

/// Every `body` of a field, the arms' own and the shared one, nested arm groups'
/// included: grammar v5.3.0 keeps a nested `preproc_conditional_table_field_open`
/// group's bodies on that group, and `children_by_field` (a cursor walk) does not
/// reach them (GRM-04).
///
/// The HEADER needs no such walk: `.field()` (tree-sitter's `child_by_field_id`)
/// follows the grammar's inherited field entries into a nested group, so on a field
/// whose first arm is a nested group it gives that group's first arm's `id`, `name`
/// and `type`, the first-branch-wins header (measured on v5.3.0).
/// A procedure modifier node's access (`local`/`internal`/`protected`); `None` is
/// public.
fn access_of(m: RawNode, source: &str) -> Option<String> {
    match m.text(source).trim().to_ascii_lowercase().as_str() {
        "local" => Some("local".to_string()),
        "internal" => Some("internal".to_string()),
        "protected" => Some("protected".to_string()),
        _ => None,
    }
}

/// The access a `preproc_conditional_modifier` group gives: each arm's modifier (a
/// nested group's, read the same way), with a missing `#else` counted as an arm with
/// none (public). When all arms agree, that access; when they differ, `varies` and the
/// narrowest of them (ENG-1178). `internal` and `protected` do not order, so beside
/// each other they count as `local`.
fn access_of_arms(group: RawNode, source: &str) -> Option<String> {
    let mut arms: Vec<Option<String>> = Vec::new();
    let mut cur: Option<Option<String>> = None;
    let mut has_else = false;
    for c in group.named_children() {
        match c.kind() {
            RawKind::PreprocIf => cur = Some(None),
            RawKind::PreprocElif | RawKind::PreprocElse => {
                arms.extend(cur.take());
                has_else |= c.kind() == RawKind::PreprocElse;
                cur = Some(None);
            }
            RawKind::PreprocEndif => arms.extend(cur.take()),
            RawKind::ProcedureModifier => cur = Some(access_of(c, source)),
            RawKind::PreprocConditionalModifier => cur = Some(access_of_arms(c, source)),
            _ => {}
        }
    }
    if !has_else {
        arms.push(None);
    }
    if arms.iter().all(|a| *a == arms[0]) {
        return arms.swap_remove(0);
    }
    let has = |word: &str| arms.iter().flatten().any(|a| a.ends_with(word));
    let narrowest = match (has("internal"), has("protected")) {
        _ if has("local") => "local",
        (true, true) => "local",
        (true, false) => "internal",
        (false, _) => "protected",
    };
    Some(format!("{}{narrowest}", RoutineDecl::VARIES))
}

/// How many arms open a split table field: its own headers (`id`s) plus those of its
/// nested arm groups, recursively. A nested group with one arm under an outer group
/// with one arm is still one header (review GRM-04, sol).
fn field_header_count(node: RawNode) -> usize {
    node.children_by_field(FieldName::Id).len()
        + node
            .named_children()
            .filter(|c| c.kind() == RawKind::PreprocConditionalTableFieldOpen)
            .map(field_header_count)
            .sum::<usize>()
}

/// Every arm's header name of a split table field, in document order (the
/// arms of a `preproc_split_table_field_open` nest in
/// `preproc_conditional_table_field_open` nodes).
fn split_header_names(node: RawNode, source: &str) -> Vec<String> {
    let mut out: Vec<String> = node
        .children_by_field(FieldName::Name)
        .into_iter()
        .map(|n| ident_text(n, source))
        .filter(|s| !s.is_empty())
        .collect();
    for c in node.named_children() {
        if c.kind() == RawKind::PreprocConditionalTableFieldOpen {
            out.extend(split_header_names(c, source));
        }
    }
    out
}

/// Every body of a field, each with whether only some builds have it: an
/// arm's body of a split header (before the group's `#endif`), or any body
/// of a nested arm group. The shared body after `#endif` is in every build.
fn field_bodies<'t>(node: RawNode<'t>, in_arm: bool, out: &mut Vec<(RawNode<'t>, bool)>) {
    let endif = node
        .named_children()
        .filter(|c| c.kind() == RawKind::PreprocEndif)
        .map(|c| c.byte_range().start)
        .last();
    for b in node.children_by_field(FieldName::Body) {
        let arm = in_arm || endif.is_some_and(|e| b.byte_range().start < e);
        out.push((b, arm));
    }
    for c in node.named_children() {
        if c.kind() == RawKind::PreprocConditionalTableFieldOpen {
            field_bodies(c, true, out);
        }
    }
}

/// Lower a `field(<no>; <Name>; <Type>) { ... }` declaration.
fn lower_field(node: RawNode, source: &str) -> crate::ir::FieldDecl {
    let number = node
        .field(FieldName::Id)
        .and_then(|n| n.text(source).trim().parse::<i64>().ok())
        .unwrap_or(0);
    let name = node
        .field(FieldName::Name)
        .map(|n| ident_text(n, source))
        .unwrap_or_default();
    let data_type = node
        .field(FieldName::Type)
        .map(|n| n.text(source).trim().to_string())
        .unwrap_or_default();
    // Field properties, read through `collect_properties`, which descends preproc
    // wrappers and whole-value `#if` arms (one value per arm). Every `body` is
    // read: a `preproc_split_table_field_open` has one per arm and a shared one
    // after its `#endif`, and a nested arm group keeps its own (v5.3.0). Reading
    // direct children only missed any `#if`-wrapped property (#26 for
    // ObsoleteState, #62 for FieldClass).
    let mut props = Vec::new();
    // ENG-741: `OptionMembers` is read from its nodes (comments and an `#if`
    // inside the list are nodes there, not text to split).
    let mut option_members = Vec::new();
    let mut bodies = Vec::new();
    field_bodies(node, false, &mut bodies);
    for (body, in_arm) in bodies {
        for member in body.named_children() {
            collect_properties(member, source, in_arm, &mut props);
            collect_option_members(member, source, in_arm, &mut option_members);
        }
    }
    let values_of = |name: &str| -> Vec<String> {
        props
            .iter()
            .filter(|p| p.name == name && !p.value.is_empty())
            .map(|p| p.value.trim_matches('\'').to_string())
            .collect()
    };
    // FieldClass: FlowField / FlowFilter / Normal. Mirrors classify_field.
    // ponytail: arms that DISAGREE fall back to "Normal" (the old answer). Its
    // consumers pull opposite ways (d1 wants "may be FlowField", d3/d22/d42
    // "surely FlowField"), so the honest model carries every arm and each
    // consumer picks any/all -- add that when a real workspace has the shape
    // (no known real code had it when #62 was fixed).
    let classes: Vec<&str> = values_of("fieldclass")
        .iter()
        .map(|v| {
            let v = v.fold_identifier();
            if v.contains("flowfield") {
                "FlowField"
            } else if v.contains("flowfilter") {
                "FlowFilter"
            } else {
                "Normal"
            }
        })
        .collect();
    let field_class = match classes.split_first() {
        Some((first, rest)) if rest.iter().all(|c| c == first) => first.to_string(),
        _ => "Normal".to_string(),
    };
    let obsolete_state = values_of("obsoletestate");
    let obsolete_reason = values_of("obsoletereason");
    // `Access` in only some builds (an `#if` arm, an arm's body of a split
    // header): another build has the default, `Public` (ENG-163, Fable r17).
    let mut access = values_of("access");
    if props.iter().any(|p| p.name == "access" && p.conditional) {
        access.push("Public".to_string());
    }
    let dt_lc = data_type.to_ascii_lowercase();
    let is_blob_like = dt_lc == "blob" || dt_lc == "media" || dt_lc == "mediaset";
    crate::ir::FieldDecl {
        number,
        name,
        data_type,
        field_class,
        is_blob_like,
        obsolete_state,
        obsolete_reason,
        access,
        caption: literal_values(&props, "caption"),
        tooltip: literal_values(&props, "tooltip"),
        option_caption: arm_literals(&props, "optioncaption"),
        calc_formula: props
            .iter()
            .filter(|p| p.name == "calcformula" && !p.value.is_empty())
            .map(|p| p.value.clone())
            .collect(),
        // Every arm, an empty one too (it reads as unread, never as "no arm").
        table_relation: props
            .iter()
            .filter(|p| p.name == "tablerelation")
            .map(|p| p.value.clone())
            .collect(),
        table_relation_in_some_builds: props
            .iter()
            .any(|p| p.name == "tablerelation" && p.conditional),
        option_members,
        doc: None,
        conditional: false,
        origin: origin_of(node),
    }
}

/// Collect every report `dataitem(Name; "Source Table")` (incl. nested) as
/// `(name, source-table)`, both unquoted, document order. Mirrors the legacy
/// `report_dataitem_record_vars`.
/// An XmlPort's `textelement(Name)` / `textattribute(Name)` nodes, as object
/// globals: each is a variable in the whole xmlport's scope, `Text` by default and
/// `BigText` with `TextType = BigText` (alc 18.0.41.45789: assigning one to a
/// `Date` fails AL0122 naming `Text` / `BigText`; both are read from an xmlport
/// procedure as well as from the node's own triggers).
fn collect_xmlport_text_nodes(node: RawNode, source: &str, out: &mut Vec<VarDecl>) {
    for child in node.named_children() {
        let is_text_node = match child.kind() {
            RawKind::XmlportElement => child
                .field(FieldName::ElementType)
                .is_some_and(|t| t.kind() == RawKind::TextelementKeyword),
            RawKind::XmlportAttribute => child
                .field(FieldName::AttributeType)
                .is_some_and(|t| t.kind() == RawKind::TextattributeKeyword),
            _ => false,
        };
        if is_text_node && let Some(name) = child.field(FieldName::Name) {
            let mut props = Vec::new();
            if let Some(body) = child.field(FieldName::Body) {
                for p in body.named_children() {
                    collect_properties(p, source, false, &mut props);
                }
            }
            let big = props
                .iter()
                .any(|p| p.name == "texttype" && p.value.eq_ignore_ascii_case("bigtext"));
            out.push(VarDecl {
                name: ident_text(name, source),
                ty: Some(crate::ir::shared_type_text(if big {
                    "BigText"
                } else {
                    "Text"
                })),
                temporary: false,
                origin: origin_of(child),
                label: None,
            });
        }
        collect_xmlport_text_nodes(child, source, out);
    }
}

/// A query's columns (see [`crate::ir::ObjectDecl::query_columns`]): each `query_column`,
/// paired with the source table of its innermost enclosing `query_dataitem` (`table`) and
/// its `field_name`, which is empty when the column has a `Method` property. `in_arm`: `node`
/// sits in an `#if` arm.
fn collect_query_columns(
    node: RawNode,
    table: &str,
    source: &str,
    in_arm: bool,
    out: &mut Vec<(String, String, String, bool)>,
) {
    let in_arm = in_arm || is_preproc_wrapper(node);
    for child in node.named_children() {
        match child.kind() {
            RawKind::QueryDataitem => {
                let inner = child
                    .field(FieldName::TableName)
                    .map(|n| ident_text(n, source))
                    .unwrap_or_default();
                collect_query_columns(child, &inner, source, in_arm, out);
            }
            RawKind::QueryColumn => {
                let mut props = Vec::new();
                if let Some(body) = child.field(FieldName::Body) {
                    for p in body.named_children() {
                        collect_properties(p, source, false, &mut props);
                    }
                }
                let field = child
                    .field(FieldName::FieldName)
                    .filter(|_| !props.iter().any(|p| p.name == "method"))
                    .map(|n| ident_text(n, source))
                    .unwrap_or_default();
                if let Some(name) = child.field(FieldName::Name) {
                    out.push((ident_text(name, source), table.to_string(), field, in_arm));
                }
            }
            _ => collect_query_columns(child, table, source, in_arm, out),
        }
    }
}

/// `written`: parallel to `out`, each table as written (see
/// [`ObjectDecl::dataitem_tables_written`]).
fn collect_dataitems(
    node: RawNode,
    source: &str,
    out: &mut Vec<(String, String)>,
    written: &mut Vec<String>,
) {
    for child in node.named_children() {
        // `tableelement(Name; Table)` (S9.0e): an XmlPort's record variable.
        if child.kind() == RawKind::XmlportElement
            && child
                .field(FieldName::ElementType)
                .is_some_and(|t| t.kind() == RawKind::TableelementKeyword)
        {
            let name = child
                .field(FieldName::Name)
                .map(|n| ident_text(n, source))
                .unwrap_or_default();
            let table = child
                .field(FieldName::Source)
                .map(|n| ident_text(n, source))
                .unwrap_or_default();
            if !name.is_empty() && !table.is_empty() {
                written.push(table.clone());
                out.push((name, table));
            }
        }
        if child.kind() == RawKind::ReportDataitem {
            let name = child
                .field(FieldName::Name)
                .map(|n| ident_text(n, source))
                .unwrap_or_default();
            let table = dataitem_table_name(child, source).unwrap_or_default();
            if !name.is_empty() && !table.is_empty() {
                written.push(dataitem_table_spelled(child, source).unwrap_or_default());
                out.push((name, table));
            }
        }
        // Descend (nested dataitems live under a dataitem's body); routine bodies hold
        // no dataitems so the extra recursion is harmless.
        collect_dataitems(child, source, out, written);
    }
}

/// The names (as declared) of the report dataitems and XmlPort table elements
/// under `node` whose own properties set `UseTemporary = true`.
fn collect_temporary_dataitems(node: RawNode, source: &str, out: &mut Vec<String>) {
    for child in node.named_children() {
        let is_item = child.kind() == RawKind::ReportDataitem
            || (child.kind() == RawKind::XmlportElement
                && child
                    .field(FieldName::ElementType)
                    .is_some_and(|t| t.kind() == RawKind::TableelementKeyword));
        if is_item && own_use_temporary(child, source) {
            let name = child
                .field(FieldName::Name)
                .map(|n| ident_text(n, source))
                .unwrap_or_default();
            if !name.is_empty() {
                out.push(name);
            }
        }
        collect_temporary_dataitems(child, source, out);
    }
}

/// Whether `item`'s OWN properties (not a nested dataitem's or element's, not
/// a trigger's) set `UseTemporary = true` in every build. A `UseTemporary =
/// true` only some `#if` arm writes leaves the default (`false`) possible, so the
/// item is not known temporary (engine limits B2): reading it as temporary drops
/// its record's writes in a build that writes the database.
fn own_use_temporary(item: RawNode, source: &str) -> bool {
    bool_property(&own_item_properties(item, source), "usetemporary", false) == Some(true)
}

/// The dataset items under `node` (see [`crate::ir::ObjectDecl::dataset_items`]):
/// report and query dataitems and XmlPort table elements, nested ones and every `#if`
/// arm's included, document order. An item with no name or no table is skipped.
fn collect_dataset_items(node: RawNode, source: &str, out: &mut Vec<crate::ir::DatasetItemDecl>) {
    use crate::ir::DatasetItemKind as K;
    for child in node.named_children() {
        let kind = match child.kind() {
            RawKind::ReportDataitem => Some(K::ReportDataitem),
            RawKind::QueryDataitem => Some(K::QueryDataitem),
            RawKind::XmlportElement
                if child
                    .field(FieldName::ElementType)
                    .is_some_and(|t| t.kind() == RawKind::TableelementKeyword) =>
            {
                Some(K::XmlPortTableElement)
            }
            _ => None,
        };
        if let Some(kind) = kind {
            let name = child
                .field(FieldName::Name)
                .map(|n| ident_text(n, source))
                .unwrap_or_default();
            let table = match kind {
                K::XmlPortTableElement => child
                    .field(FieldName::Source)
                    .map(|n| ident_text(n, source)),
                _ => dataitem_table_name(child, source),
            }
            .unwrap_or_default();
            if !name.is_empty() && !table.is_empty() {
                let props = own_item_properties(child, source);
                let xml = kind == K::XmlPortTableElement;
                out.push(crate::ir::DatasetItemDecl {
                    kind,
                    name,
                    table,
                    // A query has no `UseTemporary`: it reads the database.
                    use_temporary: if kind == K::QueryDataitem {
                        Some(false)
                    } else {
                        bool_property(&props, "usetemporary", false)
                    },
                    auto_save: if xml {
                        bool_property(&props, "autosave", true)
                    } else {
                        Some(false)
                    },
                    auto_update: if xml {
                        bool_property(&props, "autoupdate", false)
                    } else {
                        Some(false)
                    },
                    auto_replace: if xml {
                        bool_property(&props, "autoreplace", false)
                    } else {
                        Some(false)
                    },
                    origin: origin_of(child),
                });
            }
        }
        // Nested items live under an item's body; routine bodies hold none.
        collect_dataset_items(child, source, out);
    }
}

/// `item`'s OWN properties (not a nested item's, not a trigger's) as
/// `(name lowercased, value, conditional)`: `conditional` when the property, or its
/// whole value, sits in an `#if` arm.
fn own_item_properties(item: RawNode, source: &str) -> Vec<(String, String, bool)> {
    fn walk(n: RawNode, source: &str, conditional: bool, out: &mut Vec<(String, String, bool)>) {
        for c in n.named_children() {
            match c.kind() {
                RawKind::ReportDataitem
                | RawKind::QueryDataitem
                | RawKind::XmlportElement
                | RawKind::Procedure
                | RawKind::TriggerDeclaration => {}
                // ENG-1211: a data item of its own in every build.
                RawKind::PreprocSplitReportDataitemOpenOverEndif if unread_shapes::is_unread(c) => {
                }
                RawKind::Property => {
                    let mut props = Vec::new();
                    lower_property(c, source, conditional, &mut props);
                    // A whole-value `#if` (even with one arm) is conditional.
                    out.extend(props.into_iter().map(|p| (p.name, p.value, p.conditional)));
                }
                _ if is_preproc_wrapper(c) => walk(c, source, true, out),
                _ => walk(c, source, conditional, out),
            }
        }
    }
    let mut out = Vec::new();
    walk(item, source, false, &mut out);
    out
}

/// A Boolean property's value in every build (see
/// [`crate::ir::DatasetItemDecl`]): `default` when it is not written, the written
/// value when it is written outside `#if`, and `None` when the builds disagree or a
/// value is not `true`/`false`. A property written only inside `#if` arms keeps the
/// default as a possible value: a build may take no arm. That is also assumed when
/// an `#else` arm covers every build (`#if X AutoSave = false; #else AutoSave =
/// false; #endif` reads as `None`), which is imprecise but never claims a value
/// some build does not have.
fn bool_property(props: &[(String, String, bool)], name: &str, default: bool) -> Option<bool> {
    let entries: Vec<(&str, bool)> = props
        .iter()
        .filter(|(n, _, _)| n == name)
        .map(|(_, v, c)| (v.trim(), *c))
        .collect();
    let mut values: Vec<Option<bool>> = entries
        .iter()
        .map(|(v, _)| {
            if v.eq_ignore_ascii_case("true") {
                Some(true)
            } else if v.eq_ignore_ascii_case("false") {
                Some(false)
            } else {
                None
            }
        })
        .collect();
    if entries.iter().all(|(_, c)| *c) {
        values.push(Some(default));
    }
    let first = values[0];
    if values.iter().all(|v| *v == first) {
        first
    } else {
        None
    }
}

/// Lower a `property` node (`name = value`) into `out`. Name lowercased; value is the
/// raw text of the value field (trimmed). Nothing when the name is missing.
///
/// A whole-value `#if` (`TableNo = #if X Customer; #else Vendor; #endif`) is a
/// `preproc_conditional_property_value` whose arms are its `value` fields (grammar
/// G6). It gives ONE entry per nonempty arm, nested conditionals included — the
/// one-per-branch contract of [`collect_properties`]. Its raw text, directives and
/// all, is not a value: as one entry it reached `singular_property_value` as a
/// confident single table name.
///
/// `in_arm`: the property sits in an `#if` arm. It, or a whole-value `#if`, makes
/// every entry [`crate::ir::ObjectProperty::conditional`] (engine limits B2).
fn lower_property(
    node: RawNode,
    source: &str,
    in_arm: bool,
    out: &mut Vec<crate::ir::ObjectProperty>,
) {
    let Some(name_node) = node.field(FieldName::Name) else {
        return;
    };
    let name = name_node.text(source).trim().fold_identifier();
    let mut values = Vec::new();
    let value = node.field(FieldName::Value);
    match value {
        Some(v) => property_arm_values(v, source, &mut values),
        None => values.push(String::new()),
    }
    let whole_value_if = value.is_some_and(|v| {
        matches!(
            v.kind(),
            RawKind::PreprocConditionalPropertyValue
                | RawKind::PreprocConditionalPropertyValueSequence
        )
    });
    for value in values {
        out.push(crate::ir::ObjectProperty {
            name: name.clone(),
            value,
            origin: origin_of(node),
            conditional: in_arm || whole_value_if,
        });
    }
}

/// The value text(s) of one property value node: itself, or every arm of a
/// whole-value `#if`, recursively. A run of whole-value `#if` groups
/// (`preproc_conditional_property_value_sequence`, grammar 8682cb5f, B11:
/// `Caption = #if X 'a'; #endif #if not X 'b'; #endif`) holds one such group per
/// `value` field, and gives every arm of each.
fn property_arm_values(v: RawNode, source: &str, out: &mut Vec<String>) {
    if matches!(
        v.kind(),
        RawKind::PreprocConditionalPropertyValue | RawKind::PreprocConditionalPropertyValueSequence
    ) {
        for arm in v.children_by_field(FieldName::Value) {
            property_arm_values(arm, source, out);
        }
    } else {
        out.push(v.text(source).trim().to_string());
    }
}

/// ENG-595: a report's or XMLport's member's request-page `SourceTable` values, every `#if`
/// arm's, as [`crate::ir::ObjectDecl::request_page_tables`] holds them (the same read as
/// `declared_refs`' request page, without its walk of every column). `in_some_builds` is set
/// when a build may have no such table: the property is in some arms only, or the request page
/// itself sits in an `#if` arm (also when an `#else` names the same table: undecided, never a
/// guess).
fn collect_request_page_tables(
    node: RawNode,
    source: &str,
    in_arm: bool,
    out: &mut Vec<String>,
    in_some_builds: &mut bool,
) {
    if node.kind() == RawKind::RequestpageSection {
        let members: Vec<RawNode> = node
            .field(FieldName::Body)
            .map(|b| b.named_children().collect())
            .unwrap_or_default();
        let before = out.len();
        declared_refs::values_of(&members, source, "sourcetable", None, out);
        *in_some_builds |= (in_arm && out.len() > before)
            || declared_refs::some_builds_only(&members, source, "sourcetable");
    } else if is_preproc_wrapper(node) {
        for c in node.named_children() {
            collect_request_page_tables(c, source, true, out, in_some_builds);
        }
    }
}

/// Collect object-level `property` declarations, descending preproc wrappers
/// (both `#if`/`#else` branches) — mirrors [`collect_globals`]'s established
/// pattern. Union-read: a `#if`-wrapped singular property (e.g. `SourceTable`,
/// `TableNo`) now surfaces EVERY syntactically-present value, one per branch —
/// this lowering layer never resolves the `#if` condition, it only reports
/// what is textually there (same superset semantics as objects/routines/
/// globals; see [`is_preproc_wrapper`]'s module-level doc). A singular
/// property with two DIFFERING branch values is therefore ambiguous at this
/// layer by construction; [`crate::program`] (the consumer) is responsible
/// for degrading such a conflict rather than silently picking one (first/
/// last-wins is the cardinal sin this fix exists to prevent) — see
/// `node_extract::singular_property_value`.
///
/// `in_arm`: `node` sits in an `#if` arm, so each entry it gives is
/// [`crate::ir::ObjectProperty::conditional`] (engine limits B2). Imprecise in one
/// direction only: an arm every build takes, or arms that together cover every
/// build, still mark their entries conditional.
fn collect_properties(
    node: RawNode,
    source: &str,
    in_arm: bool,
    out: &mut Vec<crate::ir::ObjectProperty>,
) {
    match node.kind() {
        RawKind::Property => lower_property(node, source, in_arm, out),
        // alc takes no property after a `var` section (AL0104).
        RawKind::PreprocSplitVarSectionTail => {}
        _ if is_preproc_wrapper(node) => {
            // Inside an `#if` arm: a build may take no arm (B2; B6 round 2
            // set the same flag here for an XmlPort's `Direction`).
            for c in node.named_children() {
                collect_properties(c, source, true, out);
            }
        }
        _ => {}
    }
}

/// DFS collecting `(routine, pending attributes, enclosing-dataitem-source-table,
/// enclosing-member, in-dataset-modify-context, build context)` tuples. AL has no nested
/// routines, so we do not descend into a routine once found. When the walk crosses into
/// a report `dataitem(Name; "Source Table")`, the (innermost) dataitem's source table is
/// threaded down so a dataitem trigger gets its implicit-`Rec` type.
///
/// **Attributes (issue #80).** `attribute_item` nodes are SIBLINGS preceding the
/// routine (grammar v2+). Each one waits in `pending` as a [`PendingAttr`]: the node and
/// its GUARD, the build context under which it still waits (its `ctx`, plus every `#if`
/// path it crossed; none when `ctx` contradicts itself, which no build reaches). The
/// next routine takes every pending entry, sorted by start byte. The run survives:
/// - the grammar's `extras` (`grammar.js:539-547`: comments, `#pragma`,
///   `#region`/`#endregion`, `#define`/`#undef`), which cannot hold a routine;
/// - a single-chain `#if` wrapper (one `#if` … `#endif`). Its arms are walked exactly
///   as before (a live arm under `ctx` ∪ its symbols). An entry enters arm `k` when
///   that arm is live under the entry's guard and its symbols are `consistent` with
///   it (the join becomes the guard), and leaves the wrapper unconsumed by the
///   no-arm-taken path (`PreprocChain::falls_through`) on the same terms. After the
///   wrapper, `pending` is every arm's leftovers then the fall-through entries, settled
///   by [`settle_pending`]: guards are projected onto the symbols a later condition or
///   the attribute's own argument groups mention, exact duplicates are removed, and an
///   attribute with more than [`PENDING_PATH_CAP`] paths in the list being settled
///   (one scope's `pending`, e.g. an inner arm's; not counted across the object)
///   loses those paths, with ONE `SyntaxIssue`.
///
/// Any other node (a section, a field, a `var` section, a multi-chain wrapper, …)
/// ends the run: `pending` is cleared, and the node is walked with an empty run whose
/// leftovers are discarded, so an attribute never leaves the body it is in. The
/// function returns the entries still pending after `children`.
/// `cond_syms` is [`preproc_condition_symbols`] of the whole object.
///
/// `dataset_ctx` (Task 1, dataitem-receivers plan) tracks whether the walk is currently
/// inside a report/report-extension `dataset` section: `true` on entering
/// `dataset_section`/`report_dataitem`, force-reset to `false` on entering
/// `requestpage_section` (REQUESTPAGE ISOLATION — binding, never leaks a dataset
/// `modify()`'s context into a requestpage trigger), inherited unchanged otherwise. Used
/// only to compute `in_dataset_modify_context` at push time — see that tuple field's doc
/// and [`crate::ir::RoutineDecl::in_dataset_modify_context`].
///
/// `ctx` is the symbols the object-level `#if` branches around `children` decide
/// (see [`preproc_branches`]); each routine is pushed with it, so a routine that
/// exists only under `#if X` carries `X` (`RoutineDecl::preproc_context`). A branch
/// the enclosing ones decide false is not walked.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn collect_routines<'t>(
    children: Vec<RawNode<'t>>,
    dataitem_table: Option<&str>,
    member: Option<RawNode<'t>>,
    dataset_ctx: bool,
    ctx: &[(String, bool)],
    mut pending: Vec<PendingAttr<'t>>,
    cond_syms: &CondIndex,
    source: &str,
    issues: &mut Vec<crate::ir::SyntaxIssue>,
    out: &mut Vec<(
        RawNode<'t>,
        Vec<PendingAttr<'t>>,
        Option<String>,
        Option<RawNode<'t>>,
        bool,
        Vec<(String, bool)>,
    )>,
) -> Vec<PendingAttr<'t>> {
    for child in children {
        match child.kind() {
            // A split attribute (grammar 3752d75d, #52) is one attribute of the
            // routine after it; `lower_routine` reads the arm each build takes.
            RawKind::AttributeItem | RawKind::PreprocSplitAttribute => {
                if let Some(guard) = consistent(&[], ctx) {
                    pending.push(PendingAttr {
                        node: child,
                        origins: Some(vec![guard.clone()]),
                        guard,
                        conditional: false,
                    });
                }
            }
            // The grammar's `extras` (`grammar.js:539-547`) may sit anywhere and can
            // hold no routine, so they do not end an attribute run (#80).
            RawKind::Comment
            | RawKind::MultilineComment
            | RawKind::Pragma
            | RawKind::PreprocRegion
            | RawKind::PreprocEndregion
            | RawKind::PreprocDefine
            | RawKind::PreprocUndef => {}
            RawKind::Procedure
            | RawKind::TriggerDeclaration
            | RawKind::InterfaceProcedure
            // `preproc_split_procedure` / `preproc_split_procedure_preamble` (H-6, Tier-1.4
            // preproc plan): a procedure whose HEADER (signature, and for the `_preamble`
            // variant also its `var` section) differs across `#if`/`#elif`/`#else` branches
            // but shares ONE body compiled into every build. Both `_procedure_header` and
            // `_routine_regular_body` are grammar-INLINED sub-rules, so their `field('name',
            // ..)` / `field('parameters', ..)` / `field('body', ..)` tags flatten straight
            // onto the wrapper node — repeated once per branch for name/parameters (VERIFIED
            // against the pinned grammar: `.field()` returns the FIRST match, mirroring the
            // already-established first-branch-wins policy `PreprocSplitDeclaration` uses for
            // object name/id) and ONCE (shared, after `#endif`) for `preproc_split_procedure`'s
            // body. Previously matched only the `_` catch-all below, which recurses without
            // ever emitting a `RoutineDecl` — the ENTIRE shared body (including calls that
            // compile into every build) had no routine, no edges, no diagnostics: the
            // fleet-confirmed H-6 defect. `preproc_split_trigger_preamble` (grammar 5.0.0)
            // is the trigger sibling of the `_preamble` variant: each arm a trigger header
            // and var region, one shared `body` after `#endif`.
            | RawKind::PreprocSplitProcedure
            | RawKind::PreprocSplitProcedurePreamble
            | RawKind::PreprocSplitTriggerPreamble => {
                // `interface_procedure` (receiver-closure plan, Task 1): a SIGNATURE-ONLY
                // procedure declaration — no body, no access modifier — used by BOTH
                // `interface_body` and `controladdin_body` (the same grammar rule; a
                // controladdin's AL-callable procedures are declared this way, e.g.
                // `procedure ShowDesk(x: Text)` with no trailing `begin/end` or even a
                // semicolon). Previously UNHANDLED here — silently invisible to
                // `RoutineDecl`/`RoutineNode` extraction (fell into the `_` catch-all
                // below, which never emits a routine) — meaning a controladdin's declared
                // procedure surface could never be checked at all. `lower_routine` already
                // degrades gracefully for the fields this node lacks: `FieldName::Modifier`
                // absent → `access_modifier: None`; `FieldName::Body` absent (or not a
                // `CodeBlock`) → `body: None`. An `event` declaration inside the SAME
                // body is a DISTINCT grammar node (`RawKind::EventDeclaration`) that this
                // match still does not handle — it falls to the `_` catch-all and stays
                // correctly unrepresented as a `RoutineDecl` (events are never
                // AL-callable, so the gate's "declared procedures" set must never
                // include them).
                //
                // `in_dataset_modify_context` is only ever meaningful when the enclosing
                // member is itself a `modify_modification` (an actual `dataitem(...)`
                // block already threads its own table via `dataitem_table` above — this
                // flag exists purely for the resolve-time fallback that case doesn't
                // need). See `RoutineDecl::in_dataset_modify_context`'s doc.
                //
                // DELIBERATELY `ModifyModification`-only, and it must NOT be folded into
                // a shared "is a modify wrapper" helper alongside the arm below: a
                // `modify_action_modification` is an ACTIONS-section modify and is never
                // report-dataset context, so widening this gate would hand the resolver's
                // dataitem-map fallback a context that does not exist.
                let in_dataset_modify_context =
                    dataset_ctx && member.is_some_and(|m| m.kind() == RawKind::ModifyModification);
                // Arms and fall-through return entries out of source order.
                pending.sort_by_key(|e| e.node.byte_range().start);
                out.push((
                    child,
                    std::mem::take(&mut pending),
                    dataitem_table.map(str::to_string),
                    member,
                    in_dataset_modify_context,
                    ctx.to_vec(),
                ));
            }
            RawKind::ReportDataitem => {
                pending.clear();
                // The innermost enclosing dataitem wins — including when its own source
                // table is absent/unparseable (→ None, NOT the outer table). Mirrors the
                // legacy `report_dataitem_source_table`, which takes the first (innermost)
                // enclosing dataitem's `table_name?` and stops (never inherits an outer).
                // A dataitem is also a named member → its triggers' enclosing member.
                // Being inside an actual dataitem is inherently dataset context (`true`
                // unconditionally — defensive, in practice already `true` by construction:
                // `report_dataitem` only appears under `dataset_section`/`report_body`).
                let inner = dataitem_table_name(child, source);
                collect_routines(
                    child.named_children().collect(),
                    inner.as_deref(),
                    Some(child),
                    true,
                    ctx,
                    Vec::new(),
                    cond_syms,
                    source,
                    issues,
                    out,
                );
            }
            RawKind::DatasetSection => {
                pending.clear();
                collect_routines(
                    child.named_children().collect(),
                    dataitem_table,
                    member,
                    true,
                    ctx,
                    Vec::new(),
                    cond_syms,
                    source,
                    issues,
                    out,
                );
            }
            RawKind::RequestpageSection => {
                // REQUESTPAGE ISOLATION (binding, dataitem-receivers plan round-1
                // addendum): force dataset context OFF regardless of the ambient value —
                // a requestpage trigger (or a requestpage/layout `modify()`) must NEVER
                // be treated as report-dataset context, even under a pathological/
                // decompiled nesting the real AL compiler would never accept ("parse
                // structure, don't validate").
                //
                // ENG-20: the section is the member of its own triggers (`RequestPage`,
                // see `lower_routine`), so a request page's `OnOpenPage` and a report
                // procedure `OnOpenPage()` (alc accepts the pair) have distinct ids. Its
                // controls' and actions' triggers keep their own member.
                pending.clear();
                collect_routines(
                    child.named_children().collect(),
                    dataitem_table,
                    Some(child),
                    false,
                    ctx,
                    Vec::new(),
                    cond_syms,
                    source,
                    issues,
                    out,
                );
            }
            // `preproc_split_modify` (grammar 2026-10): `#if modify(A) #else modify(B)
            // #endif { … }` — the target differs per arm, the body is shared. Its
            // `target` repeats per arm; the first arm's is the member (first-branch-wins).
            // It sits in a layout or an actions list, never a report dataset, so it is not
            // added to the `in_dataset_modify_context` gate above.
            RawKind::ModifyModification
            | RawKind::ModifyActionModification
            | RawKind::PreprocSplitModify => {
                pending.clear();
                // Both `modify_modification` (fields/dataset/layout) and
                // `modify_action_modification` (an `actions` section) carry the modified
                // member's name in their `target` field, not `name` — always treated as
                // a named member wrapper (unlike the generic gate below, no `Name`-field
                // probe needed). See `lower_routine`'s enclosing-member fallback for the
                // name extraction. THIS arm is the load-bearing gate: without it the
                // generic arm below inherits the outer member and the fallback never
                // sees the wrapper at all.
                collect_routines(
                    child.named_children().collect(),
                    dataitem_table,
                    Some(child),
                    dataset_ctx,
                    ctx,
                    Vec::new(),
                    cond_syms,
                    source,
                    issues,
                    out,
                );
            }
            // ENG-1211: a data item that each arm opens itself. Its triggers run on another record in
            // each build, so none is read: the file is marked (`unread_shapes`), and they count as
            // code lost to an error. Read halfway, they gave wrong firm answers (their table, a bare
            // call's receiver, `UseTemporary` by name).
            RawKind::PreprocSplitReportDataitemOpenOverEndif
                if unread_shapes::is_unread(child) =>
            {
                pending.clear();
            }
            // An object-level `#if` (`#if X procedure Foo(..) .. #else procedure
            // Foo(..) .. #endif`): each live branch's routines exist under that
            // branch's symbols. Pending attributes cross a single-chain wrapper by
            // guard (see the doc above); any other wrapper ends the run.
            _ if has_member_arms(child) => {
                // ENG-1177: a dataitem or group whose header an arm holds is the member round what
                // it holds, as in the last arm of this match.
                let member = if !is_preproc_wrapper(child) && child.field(FieldName::Name).is_some()
                {
                    Some(child)
                } else {
                    member
                };
                // One walk of the wrapper's children: its directives (read once per
                // pending entry below) and its branch contents.
                let (directives, contents) = chain_parts(child);
                let single = is_single_chain(&directives);
                let incoming = if single {
                    std::mem::take(&mut pending)
                } else {
                    pending.clear();
                    Vec::new()
                };
                // Each entry's own view of the chain: liveness under its guard.
                // Directives only: the branch contents are grouped once, above.
                let chains: Vec<_> = incoming
                    .iter()
                    .map(|e| chain_shape(&directives, source, &in_syms(&e.guard)))
                    .collect();
                let (shape, ctx_falls) = chain_shape(&directives, source, &in_syms(ctx));
                let last = shape.len() - 1;
                // Engine limits B2: how many build paths through this chain the
                // context leaves open (live arms, plus taking none). An attribute
                // written inside an arm is in every build only when its arm is the
                // one path.
                // (A wrapper with no directive has no arm: `shape` is one entry.)
                let arms = shape.get(1..last).unwrap_or_default();
                let ctx_paths = arms.iter().filter(|(_, live)| *live).count()
                    + usize::from(matches!(ctx_falls.last(), Some(Some(_))));
                // Per incoming attribute node: the arms some entry of it entered,
                // and the arms it came out of (not taken by a routine there).
                let mut entered: Vec<(usize, usize)> = Vec::new();
                let mut emerged: Vec<(usize, usize)> = Vec::new();
                for (k, ((syms, live), branch)) in shape.into_iter().zip(contents).enumerate() {
                    if !live {
                        continue;
                    }
                    // Entry 0 (before `#if`) and the last group (after `#endif`) are
                    // no arm; for a single chain both are empty (ledger P16), but for the
                    // members after an `#endif` that cut a brace: no attribute reaches those.
                    let arm = single && k != 0 && k != last;
                    let admitted: Vec<PendingAttr> = if arm {
                        incoming
                            .iter()
                            .zip(&chains)
                            .filter_map(|(e, c)| admit(e, &c.0[k]))
                            .collect()
                    } else {
                        Vec::new()
                    };
                    entered.extend(admitted.iter().map(|e| (e.node.id(), k)));
                    let inner: Vec<(String, bool)> = ctx.iter().cloned().chain(syms).collect();
                    let left = collect_routines(
                        branch,
                        dataitem_table,
                        member,
                        dataset_ctx,
                        &inner,
                        admitted,
                        cond_syms,
                        source,
                        issues,
                        out,
                    );
                    if arm {
                        for mut e in left {
                            if incoming.iter().any(|i| i.node.id() == e.node.id()) {
                                emerged.push((e.node.id(), k));
                            } else if ctx_paths != 1 {
                                // Written inside this arm: a build that takes
                                // another path (or none) does not have it.
                                e.conditional = true;
                            }
                            pending.push(e);
                        }
                    }
                }
                let mut falls: Vec<usize> = Vec::new();
                pending.extend(incoming.iter().zip(chains).filter_map(|(e, c)| {
                    let none_taken = c.1.last()?.as_ref()?;
                    let guard = consistent(&e.guard, none_taken)?;
                    falls.push(e.node.id());
                    Some(PendingAttr {
                        guard,
                        node: e.node,
                        conditional: e.conditional,
                        origins: join_origins(&e.origins, none_taken),
                    })
                }));
                // An attribute from before the chain is still in every build
                // after it only when it came out of every path it went into: an
                // arm whose routine took it, or the no-arm path it did not
                // have, leaves it out of the builds of that path.
                // One answer per node: its copies (one per path) are one
                // attribute, conditional when any copy is.
                let mut conditional_nodes: Vec<usize> = Vec::new();
                for e in &pending {
                    let id = e.node.id();
                    if !incoming.iter().any(|i| i.node.id() == id)
                        || conditional_nodes.contains(&id)
                    {
                        continue;
                    }
                    let arms_in = entered.iter().filter(|(n, _)| *n == id).map(|(_, k)| *k);
                    let every_arm = arms_in
                        .clone()
                        .all(|k| emerged.iter().any(|&(n, j)| n == id && j == k));
                    let paths = arms_in.count() + usize::from(falls.contains(&id));
                    let was = incoming.iter().any(|i| i.node.id() == id && i.conditional)
                        || pending.iter().any(|p| p.node.id() == id && p.conditional);
                    if was || !every_arm || paths == 0 {
                        conditional_nodes.push(id);
                    }
                }
                for e in pending.iter_mut() {
                    if conditional_nodes.contains(&e.node.id()) {
                        e.conditional = true;
                    }
                }
                settle_pending(&mut pending, child.byte_range().end, cond_syms, issues);
            }
            _ => {
                pending.clear();
                // A named, non-object, non-`_body` node becomes the enclosing MEMBER for
                // routines in its subtree (mirrors `enclosing_member_of`: a trigger's
                // parent — stepping up a `_body` wrapper — is the member, unless that is
                // the object). Sections (no `name`) and `_body` wrappers inherit.
                let child_member = if child.field(FieldName::Name).is_some()
                    && object_kind_of(child.kind()).is_none()
                    && !child.kind_str().ends_with("_body")
                {
                    Some(child)
                } else {
                    member
                };
                collect_routines(
                    child.named_children().collect(),
                    dataitem_table,
                    child_member,
                    dataset_ctx,
                    ctx,
                    Vec::new(),
                    cond_syms,
                    source,
                    issues,
                    out,
                );
            }
        }
    }
    pending
}

/// Engine limits B2: a routine declared in several `#if` arms (two object-level
/// arms, or one `#if`-split header) is one row per arm under ONE routine identity,
/// and a build runs exactly one of them. An attribute that one row carries and
/// another does not (`#if X [TryFunction] procedure P() #else procedure P()
/// #endif`) is therefore missing from some build of the routine, though its own
/// row has it on every build of that row: it is marked
/// [`crate::ir::AttributeIr::another_declaration_lacks`] on the row that has it
/// (not `conditional`, which is about the row's own builds).
///
/// This compares the routines of ONE object declaration only (the IR's unit).
/// The model compares every row of a routine id, across whole-object `#if` arms
/// and across files (`al-sem`'s `workspace::join_alternative_declarations`); the
/// model's readers rely on that join, and this pass keeps the IR's own reading
/// (the L2 projection's attribute JSON) right inside one declaration.
///
/// The rows are grouped by the routine identity's parts as the IR has them (kind,
/// name, enclosing member, parameter `var`-ness and types, return type), compared
/// with the identifier fold, whitespace removed: at least as coarse as
/// `compute_routine_id`'s folded, trimmed signature, so rows the engine counts
/// as one routine are always in one group. A coarser group only marks more
/// attributes conditional (the "may" direction). Attributes compare by their
/// whole text, whitespace removed and lowercased (not identifier-folded: the text holds
/// literals), so two arms that write the same attribute
/// with different arguments each make the other conditional.
fn mark_attributes_some_arm_lacks(routines: &mut [RoutineDecl]) {
    // The identifier fold (ENG-131): routine ids fold with it, so the groups stay at
    // least as coarse as the ids (`µx`/`μx` are one routine and one group).
    fn norm(s: &str) -> String {
        let squeezed: String = s.chars().filter(|c| !c.is_whitespace()).collect();
        crate::fold_identifier(&squeezed)
    }
    let key = |r: &RoutineDecl| {
        (
            r.kind == RoutineKind::Trigger,
            // ENG-20 (sol): a request page's own trigger is a different routine from a
            // `RequestPage` dataitem's trigger of one name; grouping them would mark an
            // attribute only one of them has as missing from an alternative.
            r.is_request_page_trigger(),
            norm(&r.name),
            r.enclosing_member.as_ref().map(|(m, _)| norm(m)),
            r.params
                .iter()
                .map(|p| (p.by_ref, norm(p.ty.as_deref().unwrap_or_default())))
                .collect::<Vec<_>>(),
            norm(r.return_type.as_deref().unwrap_or_default()),
        )
    };
    let mut groups: std::collections::HashMap<_, Vec<usize>> = std::collections::HashMap::new();
    for (i, r) in routines.iter().enumerate() {
        groups.entry(key(r)).or_default().push(i);
    }
    for rows in groups.values().filter(|rows| rows.len() >= 2) {
        let texts: Vec<Vec<String>> = rows
            .iter()
            .map(|&i| {
                routines[i]
                    .attributes_parsed
                    .iter()
                    // An attribute's text holds literals (`'Use µ'`), not only
                    // identifiers: it keeps the plain lowercase it always had, so two
                    // different literals stay different (ENG-131, sol).
                    .map(|a| {
                        a.raw
                            .chars()
                            .filter(|c| !c.is_whitespace())
                            .flat_map(char::to_lowercase)
                            .collect::<String>()
                    })
                    .collect()
            })
            .collect();
        for (&i, own) in rows.iter().zip(&texts) {
            for (a, text) in routines[i].attributes_parsed.iter_mut().zip(own) {
                if !texts.iter().all(|t| t.contains(text)) {
                    a.another_declaration_lacks = true;
                }
            }
        }
    }
}

/// One attribute waiting for its routine (`collect_routines`), and its guard: the
/// build context, projected by [`settle_pending`], under which it still waits.
#[derive(Clone)]
struct PendingAttr<'t> {
    node: RawNode<'t>,
    guard: Syms,
    /// Some build in which the attribute's routine exists may not have it
    /// (engine limits B2): it crossed a `#if` wrapper by a path that not
    /// every build takes and not every path carried it on. `false` promises
    /// that every build reaching this point still has it pending. See
    /// [`crate::ir::AttributeIr::conditional`].
    conditional: bool,
    /// The builds this entry stands for, never projected (ENG-618): one guard per
    /// path that brought it here, every literal of every arm it crossed, the
    /// entry's builds being those in which one of them holds. `None` once that is
    /// no longer known exactly (more than [`ORIGIN_CAP`] paths). Read only into
    /// [`crate::ir::AttributeIr::guards`].
    origins: Option<Vec<Syms>>,
}

/// More distinct guards than this for one attribute in one `pending` list being
/// settled: those paths are dropped, with a `SyntaxIssue` (see [`settle_pending`]).
const PENDING_PATH_CAP: usize = 64;

/// More origin guards than this for one attribute: its builds are no longer
/// recorded ([`PendingAttr::origins`] `None`, read as undecided).
const ORIGIN_CAP: usize = 16;

/// `origins` joined with the arm literals `syms`: the paths that go on into the arm.
/// A path that contradicts the arm does not go there and is left out; none left, or
/// too many, is `None` (not known).
fn join_origins(origins: &Option<Vec<Syms>>, syms: &[(String, bool)]) -> Option<Vec<Syms>> {
    let joined: Vec<Syms> = origins
        .as_ref()?
        .iter()
        .filter_map(|g| consistent(g, syms))
        .collect();
    (!joined.is_empty() && joined.len() <= ORIGIN_CAP).then_some(joined)
}

/// Two entries of one attribute merged: the builds of either. `None` (not known)
/// wins, and so does an overflow.
fn union_origins(a: &mut Option<Vec<Syms>>, b: &Option<Vec<Syms>>) {
    let (Some(x), Some(y)) = (a.as_mut(), b.as_ref()) else {
        *a = None;
        return;
    };
    for g in y {
        let mut g = g.clone();
        g.sort();
        if !x.iter().any(|h| {
            let mut h = h.clone();
            h.sort();
            h == g
        }) {
            x.push(g);
        }
    }
    if x.len() > ORIGIN_CAP {
        *a = None;
    }
}

/// A wrapper with exactly one `#if` … `#endif` chain, the only shape an attribute
/// crosses (ledger P16: every wrapper that can hold an attribute has it).
fn is_single_chain(directives: &[RawNode]) -> bool {
    let count = |k| directives.iter().filter(|c| c.kind() == k).count();
    count(RawKind::PreprocIf) == 1 && count(RawKind::PreprocEndif) == 1
}

/// Entry `e` admitted to an arm `(syms, live, _)` of its own chain view: the arm is
/// live under `e`'s guard and its symbols agree with it; the join is the new guard.
fn admit<'t>(e: &PendingAttr<'t>, (syms, live): &(Syms, bool)) -> Option<PendingAttr<'t>> {
    if !live {
        return None;
    }
    Some(PendingAttr {
        node: e.node,
        guard: consistent(&e.guard, syms)?,
        conditional: e.conditional,
        origins: join_origins(&e.origins, syms),
    })
}

/// Settle `pending` after a wrapper ending at byte `end`:
/// 1. **Project** each guard onto the symbols that can still matter: those a
///    `#if`/`#elif` condition starting at or after `end` mentions, or a condition
///    inside the attribute itself (its argument groups). Nothing else reads a guard,
///    so dropping the other literals changes no attachment and no reading, and keeps
///    `pending` small (40 unrelated pragma-only wrappers leave one entry).
/// 2. Remove exact duplicates (same node, same guard as a set), keeping the first.
/// 3. **Cap**: an attribute with more than [`PENDING_PATH_CAP`] guards left in THIS
///    `pending` list (the scope being settled, e.g. one arm's walk; not a count over
///    the whole object) loses those paths, with one `SyntaxIssue` at the attribute; it
///    is never attached under a wrong guard.
fn settle_pending(
    pending: &mut Vec<PendingAttr>,
    end: usize,
    cond: &CondIndex,
    issues: &mut Vec<crate::ir::SyntaxIssue>,
) {
    use std::collections::{HashMap, HashSet};
    if pending.is_empty() {
        return;
    }
    let cond_syms = cond.get();
    let at = |b: usize| cond_syms.syms.partition_point(|(s, _)| *s < b);
    for e in pending.iter_mut() {
        let own = e.node.byte_range();
        let inside = &cond_syms.syms[at(own.start)..at(own.end)];
        e.guard.retain(|(s, _)| {
            cond_syms.last.get(s.as_str()).is_some_and(|l| *l >= end)
                || inside.iter().any(|(_, t)| t == s)
        });
        e.guard.sort();
    }
    // A duplicate is dropped, its builds kept on the first (ENG-618: the projected
    // guards are equal, the paths need not be).
    let mut seen: HashMap<(usize, Syms), usize> = HashMap::new();
    let mut kept: Vec<PendingAttr> = Vec::with_capacity(pending.len());
    for e in pending.drain(..) {
        match seen.entry((e.node.id(), e.guard.clone())) {
            std::collections::hash_map::Entry::Occupied(at) => {
                union_origins(&mut kept[*at.get()].origins, &e.origins);
            }
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(kept.len());
                kept.push(e);
            }
        }
    }
    *pending = kept;
    let mut paths: HashMap<usize, usize> = HashMap::new();
    for e in pending.iter() {
        *paths.entry(e.node.id()).or_default() += 1;
    }
    let mut reported: HashSet<usize> = HashSet::new();
    for e in pending.iter() {
        let id = e.node.id();
        if paths[&id] > PENDING_PATH_CAP && reported.insert(id) {
            issues.push(crate::ir::SyntaxIssue {
                message: format!(
                    "attribute reaches its routine through more than {PENDING_PATH_CAP} distinct `#if` paths; those paths are not attached"
                ),
                origin: origin_of(e.node),
            });
        }
    }
    pending.retain(|e| paths[&e.node.id()] <= PENDING_PATH_CAP);
}

/// The condition symbols of an object ([`preproc_condition_symbols`]), plus each
/// symbol's last start byte. Built on first use: most objects have no pending
/// attribute at a wrapper and never need it.
struct CondIndex<'a, 't> {
    node: RawNode<'t>,
    source: &'a str,
    cell: std::cell::OnceCell<CondSyms>,
}

struct CondSyms {
    /// `(start byte, symbol)` in byte order.
    syms: Vec<(usize, String)>,
    /// symbol -> start byte of its last occurrence.
    last: std::collections::HashMap<String, usize>,
}

impl<'a, 't> CondIndex<'a, 't> {
    fn new(node: RawNode<'t>, source: &'a str) -> Self {
        Self {
            node,
            source,
            cell: std::cell::OnceCell::new(),
        }
    }

    fn get(&self) -> &CondSyms {
        self.cell.get_or_init(|| {
            let syms = preproc_condition_symbols(self.node, self.source);
            let last = syms.iter().map(|(b, s)| (s.clone(), *b)).collect();
            CondSyms { syms, last }
        })
    }
}

/// Every `(start byte, symbol)` that a `#if`/`#elif` condition anywhere under
/// `node` mentions (split headers and argument groups included), in byte order.
/// Iterative: it walks routine bodies, whose expression trees can be deep.
fn preproc_condition_symbols(node: RawNode, source: &str) -> Vec<(usize, String)> {
    // No text pre-check: the scanner also accepts `# if` and `#IF`, so only the
    // parsed tree can tell (issue #80 review).
    let mut out = Vec::new();
    let mut stack = vec![(node, false)];
    while let Some((n, in_cond)) = stack.pop() {
        if in_cond && n.kind() == RawKind::Identifier {
            out.push((n.byte_range().start, n.text(source).trim().to_string()));
            continue;
        }
        let cond = matches!(n.kind(), RawKind::PreprocIf | RawKind::PreprocElif)
            .then(|| n.field(FieldName::Condition))
            .flatten()
            .map(|c| c.id());
        for c in n.named_children() {
            stack.push((c, in_cond || Some(c.id()) == cond));
        }
    }
    out.sort();
    out
}

/// The unquoted source-table name of a `report_dataitem(Name; "Source Table")` node
/// (its `table_name` field). `None` if absent. A qualified table
/// (`dataitem(D; Ns."T")`) gives one `table_name` per segment: the name is the
/// LAST one (the first was taken, so every consumer read the namespace `Ns` as
/// the table; ENG-163 review sol r11, matrix check d1).
fn dataitem_table_name(node: RawNode, source: &str) -> Option<String> {
    node.children_by_field(FieldName::TableName)
        .last()
        .map(|n| ident_text(*n, source))
        .filter(|s| !s.is_empty())
}

/// The source table of a dataitem as written: the unquoted name, or for a
/// qualified table its raw text from the first segment to the name
/// (`Ns."T"`), which the declared-reference projection reads with its
/// qualifier.
fn dataitem_table_spelled(node: RawNode, source: &str) -> Option<String> {
    let segs = node.children_by_field(FieldName::TableName);
    match segs.as_slice() {
        [first, .., last] => {
            Some(source[first.byte_range().start..last.byte_range().end].to_string())
        }
        _ => dataitem_table_name(node, source),
    }
}

/// The names of the globals declared in a `protected var` section, descending
/// preproc wrappers like [`collect_globals`]. An extension of the object can read
/// them (AL "protected variables").
///
/// Not the ones in an `#if` arm that goes on with a `var` section and then starts procedures: an
/// extension would take such a name for a variable in every build, and drop a call another build makes.
fn collect_protected_names(node: RawNode, source: &str, out: &mut Vec<String>) {
    match node.kind() {
        RawKind::VarSection
            if node
                .named_children()
                .any(|c| c.kind() == RawKind::ProtectedKeyword) =>
        {
            let mut decls = Vec::new();
            extract_var_section(node, source, &mut decls);
            out.extend(decls.into_iter().map(|d| d.name));
        }
        RawKind::PreprocSplitVarSectionTail => {}
        _ if is_preproc_wrapper(node) => {
            for c in node.named_children() {
                collect_protected_names(c, source, out);
            }
        }
        _ => {}
    }
}

/// Collect object-level var declarations, descending preproc wrappers (both
/// branches) but NOT routines/sections-with-their-own-scope.
/// ENG-80 (sol and Fable reviews): record `node`, a `#if` group holding variable
/// declarations, with each arm's byte range (from its directive's end to the next
/// directive's start) and whether it has an `#else` ([`crate::ir::VarWrapper`]).
fn record_var_wrapper(node: RawNode) {
    let directives: Vec<RawNode> = node
        .named_children()
        .filter(|c| {
            matches!(
                c.kind(),
                RawKind::PreprocIf
                    | RawKind::PreprocElif
                    | RawKind::PreprocElse
                    | RawKind::PreprocEndif
            )
        })
        .collect();
    let arms = directives
        .windows(2)
        .map(|w| w[0].byte_range().end..w[1].byte_range().start)
        .collect();
    let has_else = directives.iter().any(|d| d.kind() == RawKind::PreprocElse);
    CONDITIONAL_VARS.with(|v| {
        v.borrow_mut().push(crate::ir::VarWrapper {
            byte: node.byte_range(),
            arms,
            has_else,
        })
    });
}

/// Whether `node` is a whole `var` section or an arm's go-on of one, or an `#if` around either. (An
/// `#if` that also cuts a brace stands in a layout, a dataset or a field list, where neither can.)
fn holds_globals(node: RawNode) -> bool {
    matches!(
        node.kind(),
        RawKind::VarSection | RawKind::PreprocSplitVarSectionTail
    ) || is_preproc_wrapper(node) && node.named_children().any(holds_globals)
}

fn collect_globals(node: RawNode, source: &str, out: &mut Vec<VarDecl>) {
    match node.kind() {
        RawKind::VarSection => extract_var_section(node, source, out),
        // A `#if` arm that CONTINUES the var section before it and then starts
        // procedures (grammar 2026-10; AOAIDeploymentsImpl.Codeunit.al). The var
        // section ends inside the arm, so the node is the section's SIBLING; each
        // arm's continued declarations are a `variables` field (a `var_body`). Its
        // procedures are ordinary children, found by `collect_routines`. Further
        // variables in the arm (a `var` section, or an `#if` that goes on with this
        // one) are not read: their names would hide a procedure of the other arm's
        // build. The list is then marked incomplete (ENG-1303).
        RawKind::PreprocSplitVarSectionTail => {
            record_var_wrapper(node);
            if node.named_children().any(holds_globals) {
                VARS_INCOMPLETE.with(|f| f.set(true));
            }
            for body in node.children_by_field(FieldName::Variables) {
                extract_var_body(body, source, out);
            }
        }
        _ if is_preproc_wrapper(node) => {
            // A `#if` around whole sections: each one's declarations exist only in
            // its arm's builds.
            record_var_wrapper(node);
            for c in node.named_children() {
                collect_globals(c, source, out);
            }
        }
        _ => {}
    }
}

/// The header arms of a routine node, as byte ranges, plus where its shared tail
/// starts. A `preproc_split_procedure` / `preproc_split_procedure_preamble` repeats
/// its header (`name`, `parameters`, `modifier`, return, attributes and, for the
/// preamble, a `var` section) once per `#if`/`#elif`/`#else` arm, and every build
/// compiles exactly one arm with the shared body after `#endif`. Each arm is a real
/// routine under some build, so each lowers to its own `RoutineDecl` (the union-read
/// this lowerer applies to every `#if`; a whole procedure duplicated across arms
/// already yields two, `preproc_both_arms_distinct_signature_yield_two_routine_decls`).
/// Reading only the first arm made a call written for the `#else` signature an
/// `arityMismatch` (Base App `MfgCalculateBOMTree.CalcRoutingLineCosts`).
/// Any other routine node is one arm covering the whole node.
///
/// An arm of a `preproc_split_procedure` may itself be a nested group of headers
/// (`preproc_conditional_procedure_header`, grammar 5.0.0): each of its arms is a
/// routine too, so the nested arms replace the arm that holds them.
fn header_arms(node: RawNode) -> (Vec<std::ops::Range<usize>>, usize) {
    if !is_split_routine(node.kind()) {
        let r = node.byte_range();
        return (vec![r.clone()], r.end);
    }
    let mut arms = Vec::new();
    let shared_from = header_group_arms(node, &mut arms);
    (arms, shared_from)
}

/// A routine node whose header is split across `#if` arms ([`header_arms`]).
fn is_split_routine(k: RawKind) -> bool {
    matches!(
        k,
        RawKind::PreprocSplitProcedure
            | RawKind::PreprocSplitProcedurePreamble
            | RawKind::PreprocSplitTriggerPreamble
    )
}

/// A nested group of headers in a split routine's arm: of headers
/// (`preproc_conditional_procedure_header`, grammar 5.0.0) or, in a split preamble,
/// of header + `var` section (`_procedure_preamble` / `_trigger_preamble`, 5.1.0).
fn is_nested_header_group(k: RawKind) -> bool {
    matches!(
        k,
        RawKind::PreprocConditionalProcedureHeader
            | RawKind::PreprocConditionalProcedurePreamble
            | RawKind::PreprocConditionalTriggerPreamble
    )
}

/// Whether attribute `attr` (a child of one of `levels`, [`header_levels`]) belongs
/// to the routine of header arm `arm`: it sits in the arm, or (grammar 5.1.0 item 82)
/// in an enclosing arm before the nested group that holds `arm`, with no directive of
/// its level between them.
fn attr_in_arm(levels: &[RawNode], attr: RawNode, arm: &std::ops::Range<usize>) -> bool {
    if arm.contains(&attr.byte_range().start) {
        return true;
    }
    let at = attr.byte_range().end;
    levels.iter().any(|l| {
        let kids: Vec<_> = l.named_children().collect();
        if !kids.iter().any(|c| c.id() == attr.id()) {
            return false;
        }
        let Some(group) = kids
            .iter()
            .find(|g| is_nested_header_group(g.kind()) && g.byte_range().contains(&arm.start))
        else {
            return false;
        };
        let gs = group.byte_range().start;
        at <= gs
            && !kids.iter().any(|d| {
                matches!(
                    d.kind(),
                    RawKind::PreprocIf
                        | RawKind::PreprocElif
                        | RawKind::PreprocElse
                        | RawKind::PreprocEndif
                ) && (at..gs).contains(&d.byte_range().start)
            })
    })
}

/// The arms of one level of a split header, added to `arms`, nested groups expanded
/// ([`header_arms`]). Returns where the tail after this level's `#endif` starts.
fn header_group_arms(node: RawNode, arms: &mut Vec<std::ops::Range<usize>>) -> usize {
    let kids: Vec<_> = node.named_children().collect();
    let close_arm = |r: std::ops::Range<usize>, arms: &mut Vec<std::ops::Range<usize>>| {
        let mut nested = kids
            .iter()
            .filter(|c| is_nested_header_group(c.kind()) && r.contains(&c.byte_range().start))
            .peekable();
        if nested.peek().is_none() {
            arms.push(r);
        } else {
            for group in nested {
                header_group_arms(*group, arms);
            }
        }
    };
    let mut open: Option<usize> = None;
    let mut shared_from = node.byte_range().end;
    for c in &kids {
        match c.kind() {
            RawKind::PreprocIf | RawKind::PreprocElif | RawKind::PreprocElse => {
                if let Some(s) = open.take() {
                    close_arm(s..c.byte_range().start, arms);
                }
                open = Some(c.byte_range().end);
            }
            RawKind::PreprocEndif => {
                if let Some(s) = open.take() {
                    close_arm(s..c.byte_range().start, arms);
                }
                shared_from = c.byte_range().end;
            }
            _ => {}
        }
    }
    shared_from
}

/// A split routine's node and the nested header groups in it, which together carry
/// its per-arm fields and attributes. Only the node itself for any other routine.
fn header_levels(node: RawNode<'_>) -> Vec<RawNode<'_>> {
    let mut out = vec![node];
    if is_split_routine(node.kind()) {
        let mut i = 0;
        while i < out.len() {
            let nested: Vec<_> = out[i]
                .named_children()
                .filter(|c| is_nested_header_group(c.kind()))
                .collect();
            out.extend(nested);
            i += 1;
        }
    }
    out
}

thread_local! {
    /// The build context of the routine body being lowered: the symbols its
    /// routine's conditions decide (`RoutineDecl::preproc_context`) plus those of
    /// every enclosing `#if` branch inside the body. A body `#if` branch the context
    /// decides false is left out (`lower_block_child`): `#else` under
    /// `#if not CLEAN27` compiles with `CLEAN27` defined, so Base App's `#else` arm of
    /// `CalcRoutingLineCosts`, which has no `sender` parameter, does not contain the
    /// body's `#if not CLEAN27` blocks that use `sender`. Every expression lowered
    /// under a non-empty context is recorded with it (`Ir::preproc_context`), so a
    /// call's overload selection sees its build. Empty outside routine bodies.
    /// ponytail: thread-local, not a lowering-context parameter; a lowering pass is
    /// one file on one thread. `lower_file` clears it at entry, and `with_build_context`
    /// restores it on exit through a drop guard, an unwind included (ENG-110: scratch
    /// state, so a file's IR depends on its text alone).
    static BUILD_CONTEXT: std::cell::RefCell<Vec<(String, bool)>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// ENG-80 (spec §4.2 C): set by `extract_var_body` when a `var` section holds a
    /// `#if` nested deeper than it reads. The routine and object lowering clear it
    /// before collecting their declarations and read it after
    /// ([`al_syntax::ir::Ir::locals_complete`], `globals_complete`).
    static VARS_INCOMPLETE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// ENG-80 (sol review): the byte ranges of the `#if` wrappers `extract_var_body`
    /// flattened, drained into the IR by the routine and object lowering
    /// ([`al_syntax::ir::Ir::var_wrapper`]).
    static CONDITIONAL_VARS: std::cell::RefCell<Vec<crate::ir::VarWrapper>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// ENG-81: the byte ranges of the file being lowered's build-varying preproc nodes,
    /// sorted by start ([`holds_preproc`]); set by `lower_file`.
    static PREPROC_RANGES: std::cell::RefCell<Vec<(usize, usize)>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// ENG-618: the file being lowered sets symbols itself (`#define`/`#undef`, any
    /// case); set once per file by `begin_file` (a per-attribute scan was quadratic).
    static FILE_DEFINES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// ENG-81 (sol r1): the file being lowered has parse errors, so [`holds_preproc`] walks
    /// (`holds_preproc_walk`) instead of reading `PREPROC_RANGES`; set by `lower_file`.
    static PREPROC_WALK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Lower `children` as one statement list (a `statement_block` or a `code_block`
/// body).
fn lower_statement_list<'t>(
    children: impl IntoIterator<Item = RawNode<'t>>,
    ir: &mut Ir,
    issues: &mut Vec<SyntaxIssue>,
    source: &str,
    depth: u32,
) -> Vec<BlockItem> {
    let mut items = Vec::new();
    for child in children {
        lower_block_child(child, ir, issues, source, &mut items, depth);
    }
    items
}

/// ENG-14 (spec §8.1): a shape whose `#if` arm boundaries the lowerer cannot keep
/// (a broken one-statement slot, a split closing, a cond-only head, a `preproc_*`
/// leftover) cannot be read as control flow at all: arranging its statements in any
/// order invents a dead mark or a guard some build does not have (`if Flag then #if
/// X exit; Commit(); #endif`: under X, `Commit` runs whatever `Flag` is). The items
/// keep their call sites; this `Unknown` statement next to them makes the routine
/// untrusted (no control tree, so no mark, guard or dominance from it).
fn push_untrusted_marker(origin: &Origin, ir: &mut Ir, items: &mut Vec<BlockItem>) {
    let s = ir.add_stmt(Stmt {
        kind: StmtKind::Unknown,
        origin: origin.clone(),
    });
    items.push(BlockItem::Stmt(s));
}

/// The current build context (`BUILD_CONTEXT`).
fn build_context() -> Vec<(String, bool)> {
    BUILD_CONTEXT.with(|s| s.borrow().clone())
}

/// Run `f` with `extra` added to the build context, recording the expressions
/// `f` lowers with the whole resulting context.
fn with_build_context<R>(extra: &[(String, bool)], ir: &mut Ir, f: impl FnOnce(&mut Ir) -> R) -> R {
    if extra.is_empty() {
        return f(ir);
    }
    let (outer, full) = BUILD_CONTEXT.with(|s| {
        let mut s = s.borrow_mut();
        let outer = s.len();
        s.extend_from_slice(extra);
        (outer, s.clone())
    });
    /// Truncates the build context back to the outer length on drop, so an unwind out
    /// of `f` restores it too (ENG-110).
    struct Truncate(usize);
    impl Drop for Truncate {
        fn drop(&mut self) {
            BUILD_CONTEXT.with(|s| s.borrow_mut().truncate(self.0));
        }
    }
    let _restore = Truncate(outer);
    let first = ir.expr_count();
    let r = f(ir);
    ir.record_preproc_context(first, &full);
    r
}

/// Symbol literals that a build path decides, in the form of a build context
/// (`RoutineDecl::preproc_context`).
type Syms = Vec<(String, bool)>;

/// The children of a `#if` wrapper, grouped by branch. Each group carries the
/// symbols its branch decides (its own condition true, every earlier condition of
/// the chain false; nothing for content outside any branch) and whether it is live
/// under `ctx`: a branch `ctx` decides false, or one after a branch `ctx` decides
/// true, is dead. Directive nodes belong to no group.
fn preproc_branches<'t>(
    node: RawNode<'t>,
    source: &str,
    ctx: &[(String, bool)],
) -> Vec<(Syms, bool, Vec<RawNode<'t>>)> {
    let (directives, contents) = chain_parts(node);
    branches_of(&directives, contents, source, &in_syms(ctx))
}

/// [`preproc_branches`] over a wrapper already split by [`chain_parts`], with
/// liveness read through `lookup`.
fn branches_of<'t>(
    directives: &[RawNode],
    contents: Vec<Vec<RawNode<'t>>>,
    source: &str,
    lookup: &dyn Fn(&str) -> Option<bool>,
) -> Vec<(Syms, bool, Vec<RawNode<'t>>)> {
    chain_shape(directives, source, lookup)
        .0
        .into_iter()
        .zip(contents)
        .map(|((syms, live), items)| (syms, live, items))
        .collect()
}

/// One walk over the children of `node`: its directive nodes (`#if`/`#elif`/
/// `#else`/`#endif`, the input of [`chain_shape`]) and the other children grouped by
/// branch, aligned with [`chain_shape`]'s arms (entry 0 before the first directive,
/// one per directive after it).
fn chain_parts<'t>(node: RawNode<'t>) -> (Vec<RawNode<'t>>, Vec<Vec<RawNode<'t>>>) {
    let mut directives = Vec::new();
    let mut out = vec![Vec::new()];
    for c in node.named_children() {
        match c.kind() {
            RawKind::PreprocIf
            | RawKind::PreprocElif
            | RawKind::PreprocElse
            | RawKind::PreprocEndif => {
                directives.push(c);
                out.push(Vec::new());
            }
            _ => out.last_mut().expect("never empty").push(c),
        }
    }
    (directives, out)
}

/// The directive walk of [`preproc_branches`], over a wrapper's `directives` only
/// ([`chain_parts`]), with no branch contents: per arm its `(symbols, live under
/// the context `lookup` reads)`, plus, per chain closed by an `#endif` (in order),
/// the symbols of the build that takes none of its arms (every `#if`/`#elif`
/// condition false): `Some` only when the chain has no `#else` and the context
/// decides no arm true. It costs the directives, not the wrapper's children, so it
/// runs once per pending attribute.
fn chain_shape(
    directives: &[RawNode],
    source: &str,
    lookup: &dyn Fn(&str) -> Option<bool>,
) -> (Vec<(Syms, bool)>, Vec<Option<Syms>>) {
    let mut out = vec![(Vec::new(), true)];
    let mut earlier: Vec<RawNode> = Vec::new();
    let mut taken = false;
    let mut has_else = false;
    let mut falls_through = Vec::new();
    for &c in directives {
        match c.kind() {
            RawKind::PreprocIf | RawKind::PreprocElif => {
                let cond = c.field(FieldName::Condition);
                let d = cond.and_then(|e| decide_preproc_by(e, source, lookup));
                let live = !taken && d != Some(false);
                taken |= d == Some(true);
                let mut syms = Vec::new();
                for e in &earlier {
                    assume_preproc(*e, false, source, &mut syms);
                }
                if let Some(e) = cond {
                    assume_preproc(e, true, source, &mut syms);
                    earlier.push(e);
                }
                out.push((syms, live));
            }
            RawKind::PreprocElse => {
                has_else = true;
                let mut syms = Vec::new();
                for e in &earlier {
                    assume_preproc(*e, false, source, &mut syms);
                }
                out.push((syms, !taken));
            }
            RawKind::PreprocEndif => {
                falls_through.push((!has_else && !taken).then(|| {
                    let mut syms = Vec::new();
                    for e in &earlier {
                        assume_preproc(*e, false, source, &mut syms);
                    }
                    syms
                }));
                earlier.clear();
                taken = false;
                has_else = false;
                out.push((Vec::new(), true));
            }
            _ => {}
        }
    }
    (out, falls_through)
}

/// The items of an `#if` group inside a POSITIONAL delimited list (grammar `main`
/// 8682cb5f, B7b-1: `key(PK; A #if X , B #endif , C)`, `[Attr(A, #if X B, #else C,
/// #endif D)]`), as one build reads them: the first arm that is live under `run`
/// and consistent with it, the first-branch-wins policy of every split header. A
/// union of the arms is no build at all and shifts every later position (an
/// `[EventSubscriber]`'s event name is `args[2]`). A group nested in the chosen arm
/// is read the same way; when every arm is decided false (an `#if` with no `#else`)
/// the group adds nothing. Appends to `out` in document order.
///
/// `run` is the RUNNING context of the whole list: the caller starts it once per
/// list and passes it to every group, and the chosen arm's symbols join it before
/// that arm's items are read. So a nested group reads under the arm that holds it,
/// and a later sibling group picks an arm the same build can take (issue #80). An
/// arm whose symbols contradict `run` (`#if Y and not Y`, or `#if not X` after an
/// earlier group chose `X`) is never picked.
///
/// LIMIT: `run` holds only symbol LITERALS. An arm chosen under a compound condition
/// such as `X or Y` records none (neither is forced), so it does not constrain a
/// later group under `not X and not Y`; the two arms can then pair although no build
/// takes both (pinned by `sibling_groups_under_a_disjunction_are_not_correlated`).
fn conditional_list_arm<'t>(
    group: RawNode<'t>,
    source: &str,
    run: &mut Run,
    out: &mut Vec<RawNode<'t>>,
) {
    // Entry 0 is the content before `#if` and the last the content after `#endif`
    // (live, and empty in a list group), so a group with no live arm reads nothing.
    // When no arm is consistent with `run`, `find_map` reaches that trailing entry
    // (empty syms, so consistent; empty items), and the group reads nothing.
    let (directives, contents) = chain_parts(group);
    let branches = branches_of(&directives, contents, source, &|s| run.get(s));
    // `Run::join` extends `run` in place, and only for the arm it returns.
    let Some((_, _, items)) = branches
        .into_iter()
        .skip(1)
        .filter(|(_, live, _)| *live)
        .find(|(syms, _, _)| run.join(syms))
    else {
        return;
    };
    for item in items {
        if item.kind() == group.kind() {
            conditional_list_arm(item, source, run, out);
        } else if crate::schema::class_of(item.kind()) != crate::schema::Class::Trivia {
            out.push(item);
        }
    }
}

/// `a ∪ b` in `a`'s order, then `b`'s new symbols; `None` when the two together give
/// one symbol both values (inside either operand too), which no build does.
/// Hashed: linear in the two lengths.
fn consistent(a: &[(String, bool)], b: &[(String, bool)]) -> Option<Syms> {
    use std::collections::hash_map::Entry;
    let mut seen: std::collections::HashMap<&str, bool> =
        std::collections::HashMap::with_capacity(a.len() + b.len());
    let mut out: Syms = Vec::new();
    for (s, v) in a.iter().chain(b) {
        match seen.entry(s.as_str()) {
            Entry::Occupied(w) if w.get() != v => return None,
            Entry::Occupied(_) => {}
            Entry::Vacant(slot) => {
                slot.insert(*v);
                out.push((s.clone(), *v));
            }
        }
    }
    Some(out)
}

/// The running context of one positional list ([`conditional_list_arm`]), as a
/// symbol index that every join and every condition lookup reads, so neither scans
/// a list. Nothing reads its literals in order, so it keeps none.
#[derive(Default)]
struct Run {
    index: std::collections::HashMap<String, bool>,
}

impl Run {
    /// A context started from `syms` (a build guard: one literal per symbol; the
    /// first wins, as a slice lookup reads it).
    fn new(syms: &[(String, bool)]) -> Self {
        let mut run = Self::default();
        for (s, v) in syms {
            run.index.entry(s.clone()).or_insert(*v);
        }
        run
    }

    fn get(&self, s: &str) -> Option<bool> {
        self.index.get(s).copied()
    }

    /// [`consistent`] `(self, b)` written into `self`: `false` (and `self`
    /// unchanged) when `b` contradicts itself or `self`. `self` is already
    /// consistent, so only `b`'s literals are checked and appended.
    fn join(&mut self, b: &[(String, bool)]) -> bool {
        let Some(b) = consistent(b, &[]) else {
            return false;
        };
        if b.iter().any(|(s, v)| self.get(s).is_some_and(|w| w != *v)) {
            return false;
        }
        for (s, v) in b {
            self.index.entry(s).or_insert(v);
        }
        true
    }
}

/// Record the symbol values that make preprocessor condition `cond` equal `value`,
/// where they follow (`A and B` true: both true; `A or B` false: both false).
/// Symbols match by exact text, as alc's do (see `al_syntax::ir::PreprocSymbols`).
///
/// A condition that decides no symbol (`A or B` true, `A and B` false, anything else) is
/// recorded whole, as an entry named by its parenthesized text (whitespace collapsed),
/// so a context is never empty while the code sits under a condition (ENG-80 review r2:
/// an empty context reads as "every build"). Such an entry contradicts only the same text
/// with the other value (its own `#else`), never a symbol, so it adds no false
/// contradiction; a text that differs only in spelling is simply not matched.
fn assume_preproc(cond: RawNode, value: bool, source: &str, out: &mut Vec<(String, bool)>) {
    let kids = structural_children(cond);
    match cond.kind() {
        RawKind::Identifier => out.push((cond.text(source).trim().to_string(), value)),
        RawKind::PreprocParenthesizedExpression => {
            kids.into_iter()
                .for_each(|k| assume_preproc(k, value, source, out));
        }
        RawKind::PreprocNotExpression => {
            kids.into_iter()
                .for_each(|k| assume_preproc(k, !value, source, out));
        }
        RawKind::PreprocAndExpression if value => {
            kids.into_iter()
                .for_each(|k| assume_preproc(k, true, source, out));
        }
        RawKind::PreprocOrExpression if !value => {
            kids.into_iter()
                .for_each(|k| assume_preproc(k, false, source, out));
        }
        _ => {
            let text = cond.text(source).split_whitespace().collect::<Vec<_>>();
            out.push((format!("({})", text.join(" ")), value));
        }
    }
}

/// Condition `cond` under decided symbols `syms`, three-valued: `None` when
/// undecided.
fn decide_preproc(cond: RawNode, source: &str, syms: &[(String, bool)]) -> Option<bool> {
    decide_preproc_by(cond, source, &in_syms(syms))
}

/// A symbol lookup over decided symbols `syms` (the first literal wins).
fn in_syms(syms: &[(String, bool)]) -> impl Fn(&str) -> Option<bool> + '_ {
    move |t| syms.iter().find(|(s, _)| s == t).map(|(_, v)| *v)
}

/// [`decide_preproc`] with each symbol's decided value read through `lookup`.
fn decide_preproc_by(
    cond: RawNode,
    source: &str,
    lookup: &dyn Fn(&str) -> Option<bool>,
) -> Option<bool> {
    let mut kids = structural_children(cond)
        .into_iter()
        .map(|k| decide_preproc_by(k, source, lookup));
    match cond.kind() {
        RawKind::Identifier => lookup(cond.text(source).trim()),
        RawKind::PreprocParenthesizedExpression => kids.next().flatten(),
        RawKind::PreprocNotExpression => kids.next().flatten().map(|v| !v),
        RawKind::PreprocAndExpression => {
            let (a, b) = (kids.next().flatten(), kids.next().flatten());
            match (a, b) {
                (Some(false), _) | (_, Some(false)) => Some(false),
                (Some(true), Some(true)) => Some(true),
                _ => None,
            }
        }
        RawKind::PreprocOrExpression => {
            let (a, b) = (kids.next().flatten(), kids.next().flatten());
            match (a, b) {
                (Some(true), _) | (_, Some(true)) => Some(true),
                (Some(false), Some(false)) => Some(false),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The symbols arm `arm` of split routine `node` decides: its own `#if`/`#elif`
/// condition true, every earlier arm's condition false.
fn arm_symbols(node: RawNode, arm: &std::ops::Range<usize>, source: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    for (cond, value) in arm_conditions(node, arm) {
        assume_preproc(cond, value, source, &mut out);
    }
    out
}

/// The `#if`/`#elif` conditions that decide header arm `arm` of a split routine, each
/// with the value it must have, in order: at every level of nested header group, the
/// directive that opens the arm (or the group holding it) true and the earlier ones
/// of its chain false. Empty for an unsplit routine (one arm, nothing to decide).
fn arm_conditions<'t>(node: RawNode<'t>, arm: &std::ops::Range<usize>) -> Vec<(RawNode<'t>, bool)> {
    let mut out = Vec::new();
    if !is_split_routine(node.kind()) {
        return out;
    }
    let mut level = Some(node);
    while let Some(n) = level.take() {
        let kids: Vec<_> = n.named_children().collect();
        level = kids
            .iter()
            .copied()
            .find(|c| is_nested_header_group(c.kind()) && c.byte_range().contains(&arm.start));
        let opens_by = level.map_or(arm.start, |g| g.byte_range().start);
        let Some(open_end) = kids
            .iter()
            .filter(|c| {
                matches!(
                    c.kind(),
                    RawKind::PreprocIf | RawKind::PreprocElif | RawKind::PreprocElse
                ) && c.byte_range().end <= opens_by
            })
            .map(|c| c.byte_range().end)
            .next_back()
        else {
            continue;
        };
        out.extend(
            kids.iter()
                .filter(|c| {
                    matches!(c.kind(), RawKind::PreprocIf | RawKind::PreprocElif)
                        && c.byte_range().end <= open_end
                })
                .filter_map(|c| {
                    Some((
                        c.field(FieldName::Condition)?,
                        c.byte_range().end == open_end,
                    ))
                }),
        );
    }
    out
}

/// A split-routine header arm with conditions `conds` ([`arm_conditions`]) is reachable
/// under `guard`: no condition is decided against the value it must have (the rule
/// [`chain_shape`] gives a wrapper arm's `live`).
fn arm_live(conds: &[(RawNode, bool)], source: &str, guard: &[(String, bool)]) -> bool {
    conds
        .iter()
        .all(|&(cond, value)| decide_preproc(cond, source, guard) != Some(!value))
}

/// One argument list of an attribute as one build reads it.
struct AttributeArgList<'t> {
    /// The `#if` groups in the list (each gets a `SyntaxIssue` when lowered).
    groups: Vec<RawNode<'t>>,
    /// The positional arguments that build reads, in order.
    items: Vec<RawNode<'t>>,
    /// ENG-618: the build's guard joined with the literals of every arm read, sorted:
    /// the builds that read these `items`.
    syms: Syms,
}

/// The verbatim string (`@'…'`) of one attribute argument (ENG-592). The grammar has no
/// verbatim string there, so one argument arrives as an `ERROR`, with its comma or (next
/// to an `#if` group) without. Two in a row arrive in ONE `ERROR`: that is `None`, and the
/// argument stays unreadable.
fn verbatim_arg<'t>(arg: RawNode<'t>, source: &str) -> Option<RawNode<'t>> {
    if !arg.is_error() {
        return None;
    }
    let mut parts = arg.named_children();
    let text = parts.next()?;
    let rest = arg.text(source).replacen(text.text(source), "", 1);
    (text.kind() == RawKind::VerbatimString
        && parts.next().is_none()
        && matches!(rest.trim(), "" | ","))
    .then_some(text)
}

/// The arm of a `preproc_split_attribute` (an attribute whose brackets `#if` cuts,
/// grammar 3752d75d, tree-sitter-al #52) that the build `guard` takes: the attribute
/// name it reads and its pieces in order (the shared part before `#if`, that arm, the
/// shared part after `#endif`). The first arm `guard` does not rule out, the policy of
/// an `#if` group among an attribute's arguments; `None` when no arm is consistent with
/// it (the grammar requires `#else`, so only a contradictory guard) or no name is read.
fn split_attribute_arm<'t>(
    item: RawNode<'t>,
    guard: &[(String, bool)],
    source: &str,
) -> Option<(RawNode<'t>, Vec<RawNode<'t>>)> {
    let (directives, contents) = chain_parts(item);
    let mut run = Run::new(guard);
    let mut branches = branches_of(&directives, contents, source, &|s| run.get(s));
    // Entry 0 is the shared part before `#if`, the last the shared part after `#endif`.
    let (_, _, post) = branches.pop()?;
    let mut branches = branches.into_iter();
    let (_, _, pre) = branches.next()?;
    let (_, _, arm) = branches
        .filter(|(_, live, _)| *live)
        .find(|(syms, _, _)| run.join(syms))?;
    let pieces: Vec<RawNode<'t>> = pre.into_iter().chain(arm).chain(post).collect();
    let name = pieces
        .iter()
        .copied()
        .find(|p| p.kind() == RawKind::Identifier)?;
    Some((name, pieces))
}

/// The argument lists of attribute `item` as the build `guard` reads them, before any
/// lowering. H-8: a comment interleaved between args never occupies a positional slot
/// (see `structural_children`'s doc: the `[EventSubscriber(...)]` silent-unregister
/// case). An `#if` group among the args (grammar 8682cb5f) gives the args of the arm
/// that build reads, for the same reason, with one running context per list started
/// from `guard`. A split attribute ([`split_attribute_arm`]) reads the lists of the
/// pieces its build takes, in order.
fn attribute_arg_selection<'t>(
    item: RawNode<'t>,
    guard: &[(String, bool)],
    source: &str,
) -> Vec<AttributeArgList<'t>> {
    // The argument nodes in order: the lists, and the `ERROR`s the grammar leaves beside them.
    let raw: Vec<RawNode<'t>> = if item.kind() == RawKind::PreprocSplitAttribute {
        let Some((_, pieces)) = split_attribute_arm(item, guard, source) else {
            return Vec::new();
        };
        pieces
            .into_iter()
            .flat_map(|p| match p.kind() {
                RawKind::AttributeArgumentList => vec![p],
                RawKind::AttributeArguments => p.named_children().collect(),
                // An argument the grammar cannot read (ENG-592's `@'…'`) is a piece of its own.
                _ if p.is_error() => vec![p],
                _ => Vec::new(),
            })
            .collect()
    } else {
        let Some(args_node) = item
            .field(FieldName::Attribute)
            .and_then(|c| c.field(FieldName::Arguments))
        else {
            return Vec::new();
        };
        args_node.named_children().collect()
    };
    let mut lists: Vec<AttributeArgList<'t>> = Vec::new();
    for n in raw {
        if n.kind() == RawKind::AttributeArgumentList {
            let mut out = AttributeArgList {
                groups: Vec::new(),
                items: Vec::new(),
                syms: Vec::new(),
            };
            let mut run = Run::new(guard);
            for arg in structural_children(n) {
                if arg.kind() == RawKind::PreprocConditionalAttributeArgs {
                    out.groups.push(arg);
                    conditional_list_arm(arg, source, &mut run, &mut out.items);
                } else {
                    out.items.push(arg);
                }
            }
            out.syms = run.index.into_iter().collect();
            out.syms.sort();
            lists.push(out);
        } else if n.is_error()
            && n.named_children().next().is_some()
            && let Some(last) = lists.last_mut()
        {
            // ENG-592: a last argument the grammar cannot read is an `ERROR` after its list.
            // It stays an argument of that list (the one before it: a split attribute has
            // one per piece): a field filter that is there must not read as "every field".
            // One with nothing named in it is a stray token (`'a',)`), not an argument; one
            // before any list is not this list's.
            last.items.push(n);
        }
    }
    for arg in lists.iter_mut().flat_map(|l| &mut l.items) {
        *arg = verbatim_arg(*arg, source).unwrap_or(*arg);
    }
    lists
}

#[allow(clippy::too_many_arguments)]
// 7 pre-existing params + `in_dataset_modify_context`
// (dataitem-receivers plan, Task 1) + the header arm; each is a distinct piece of
// context `collect_routines`'s DFS threads down — grouping would obscure the call
// site, mirrors `infer_receiver_type`'s identical precedent.
fn lower_routine<'t>(
    node: RawNode<'t>,
    mut attr_items: Vec<PendingAttr<'t>>,
    dataitem_source_table: Option<String>,
    member: Option<RawNode<'t>>,
    in_dataset_modify_context: bool,
    (arm, shared_from): (&std::ops::Range<usize>, usize),
    object_ctx: &[(String, bool)],
    source: &str,
    ir: &mut Ir,
    issues: &mut Vec<SyntaxIssue>,
) -> RoutineDecl {
    // Enclosing-member capture (E1): a member wrapper with a `name` → its (stripped)
    // name + the wrapper's origin (range). The engine unescapes the name + anchors.
    //
    // The two `modify_*` wrappers carry the modified member's name in their `target`
    // field, not `name` (neither `RawModifyModification` nor
    // `RawModifyActionModification` has a `name()` accessor at all), so they need a
    // fallback. Deliberately scoped to THOSE kinds only: the sibling `add*`/`move*`
    // modification nodes also carry a `target`, but a wrapper of that family's target is
    // never the declaring member of a routine in its body — either the body declares
    // that member itself (`addlast(area) { action(X) { trigger … } }`, where the ordinary
    // name gate finds `action(X)`) or the routine sits directly in the body and has no
    // declaring member at all (`None`, pinned by
    // `addlast_action_modification_target_is_not_an_enclosing_member` — which pins the
    // ARM list above, since this fallback is never reached for an `add*` node). `modify` is the
    // only form whose target IS the member the body belongs to. (`add`/`addfirst`/
    // `addlast` name a CONTAINER and `addfirst_views`/`addlast_views` have no target at
    // all, so "an anchor naming a different member" — what this comment used to say —
    // was not even true of the family.)
    //
    // The kind match here is belt-and-braces: the `collect_routines` arm above is what
    // decides these nodes are members, so the fallback only ever sees a node that arm
    // passed. The empty filter is NOT belt-and-braces: a malformed `modify()` parses with
    // a PRESENT, zero-width `target`, and a nameless `action()` does the same on the
    // `name` path. That IS tree-sitter error recovery (issue #56): it inserts a hidden
    // MISSING keyword token under the `keyword_as_identifier` -> `identifier` alias, so
    // the field is a present, zero-width `identifier`. `root.has_error()` is true and
    // `ParseStatus` is `Recovered`. Only the `tree-sitter parse` CLI hides this (it never
    // reaches the hidden leaf, prints no MISSING and exits 0). `parse_incomplete` of the
    // ROUTINE stays false, because the error sits in the member header, not in the
    // trigger's own subtree. The guard still matters for `action("")` (an empty QUOTED
    // name), which genuinely parses Clean, and for any file that is read past a Recovered
    // status. `Some("")` takes the discriminated arm of `to_stable_routine_id_from_parts`
    // and mints a different, meaningless stable id, so it must degrade to `None`.
    // Filtering the whole `enclosing_member` covers both paths with one expression
    // (mirroring `dataitem_table_name`, which filters for exactly this reason). Dropping
    // the member also drops its RANGE, so such a routine loses `enclosing_member_range`
    // and `originating_object` too: it keeps `trigger-page` (inserted unconditionally)
    // but loses `page-action` and its evidence containment range. That is the intended
    // trade — a meaningless id is worse than a missing anchor.
    // ENG-20: a request page's own trigger (the section itself is its member).
    // A request page's own TRIGGER (a procedure written there is not one; the flag is set
    // below, once the routine's kind is known).
    let kind = if matches!(
        node.kind(),
        RawKind::TriggerDeclaration | RawKind::PreprocSplitTriggerPreamble
    ) {
        RoutineKind::Trigger
    } else {
        RoutineKind::Procedure
    };
    let in_request_page = member.is_some_and(|m| m.kind() == RawKind::RequestpageSection);
    let request_page = in_request_page && kind == RoutineKind::Trigger;
    let enclosing_member = member
        .and_then(|m| {
            // ENG-20: a request page has no name; its own TRIGGERS' member is
            // `REQUEST_PAGE_MEMBER` (shown as is), and `request_page` keeps it apart in ids.
            // A procedure written there keeps no member, as before ENG-20 (sol): its ids
            // must not move.
            if m.kind() == RawKind::RequestpageSection {
                return request_page.then(|| (REQUEST_PAGE_MEMBER.to_string(), origin_of(m)));
            }
            let name_node = m.field(FieldName::Name).or_else(|| {
                if matches!(
                    m.kind(),
                    RawKind::ModifyModification
                        | RawKind::ModifyActionModification
                        | RawKind::PreprocSplitModify
                ) {
                    m.field(FieldName::Target)
                } else {
                    None
                }
            });
            name_node.map(|n| (ident_text(n, source), origin_of(m)))
        })
        .filter(|(t, _)| !t.is_empty());

    // A header field of THIS arm (`header_arms`); for an unsplit routine the arm is the
    // whole node, so this is the field's first child, as `field` returns. The fields of
    // a nested header group's arm are on the group, not on `node` (`header_levels`).
    let in_arm = |n: RawNode| arm.contains(&n.byte_range().start);
    let levels = header_levels(node);
    let arm_field = |f: FieldName| {
        levels
            .iter()
            .flat_map(|l| l.children_by_field(f))
            .find(|c| in_arm(*c))
    };
    let split = is_split_routine(node.kind());
    // The builds this routine exists in: the object-level `#if` branches around
    // it, plus its own arm when its header is split.
    let mut preproc_context = object_ctx.to_vec();
    if split {
        preproc_context.extend(arm_symbols(node, arm, source));
        // A split header's arm carries its own attributes inside the node; they are
        // read under the routine's own context. A context that contradicts itself
        // (an outer `#if X` around a `#if not X` arm) is no build: they attach nothing.
        if let Some(guard) = consistent(&preproc_context, &[]) {
            attr_items.extend(
                levels
                    .iter()
                    .flat_map(|l| l.named_children())
                    .filter(|c| c.kind() == RawKind::AttributeItem && attr_in_arm(&levels, *c, arm))
                    .map(|c| PendingAttr {
                        node: c,
                        guard: guard.clone(),
                        // In the routine's own header arm: every build of
                        // this routine has it.
                        conditional: false,
                        origins: Some(vec![guard.clone()]),
                    }),
            );
        }
    }

    // One attribute node can reach this routine by several build paths. Keep the
    // first entry (source order) per (node, argument selection): paths that read the
    // same arguments are one attribute, paths that read different ones are one per
    // build (union-read). Selecting before `lower_expr` leaves no dead `ExprId`. The
    // `#if`-in-arguments `SyntaxIssue` is deduplicated apart from this, by group node
    // (`reported`), so it is raised once per group however many selections keep it.
    //
    // Engine limits B2: the kept entry is conditional when any path that
    // brought it is (`collect_routines` gives every path of one node the same
    // answer, so this only joins equal flags), or when its arguments hold an
    // `#if` group (one build's arguments are read, another build's differ).
    //
    // A split attribute (`preproc_split_attribute`) is read per build like an `#if`
    // group among the arguments: its name and arguments are the arm the build takes,
    // so its key carries the name too (`#if X [A #else [B #endif (1)]`), and it is
    // always conditional.
    let mut seen: std::collections::HashMap<(usize, usize, Vec<Vec<usize>>), usize> =
        std::collections::HashMap::new();
    let mut reported: std::collections::HashSet<usize> = std::collections::HashSet::new();
    let mut selected = Vec::new();
    for e in &attr_items {
        let split = e.node.kind() == RawKind::PreprocSplitAttribute;
        let name_node = if split {
            split_attribute_arm(e.node, &e.guard, source).map(|(name, _)| name)
        } else {
            e.node
                .field(FieldName::Attribute)
                .and_then(|c| c.field(FieldName::Name))
        };
        let Some(name_node) = name_node else {
            continue;
        };
        let lists = attribute_arg_selection(e.node, &e.guard, source);
        // ENG-618: the builds of this reading: the paths that bring it, in the
        // arms of its argument groups it reads.
        let origins = lists
            .iter()
            .filter(|l| !l.groups.is_empty())
            .fold(e.origins.clone(), |o, l| join_origins(&o, &l.syms));
        let key = (
            e.node.id(),
            name_node.id(),
            lists
                .iter()
                .map(|l| l.items.iter().map(|n| n.id()).collect())
                .collect(),
        );
        match seen.entry(key) {
            std::collections::hash_map::Entry::Occupied(at) => {
                let kept: &mut (_, _, _, bool, Option<Vec<Syms>>) = &mut selected[*at.get()];
                kept.3 |= e.conditional;
                union_origins(&mut kept.4, &origins);
            }
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(selected.len());
                selected.push((e.node, name_node, lists, e.conditional || split, origins));
            }
        }
    }

    // Attributes: lowercased names (for classify_kind / control-context guards) +
    // the full parsed form (name + raw text + lowered argument exprs).
    let mut attributes: Vec<String> = Vec::new();
    let mut attributes_parsed: Vec<crate::ir::AttributeIr> = Vec::new();
    // A file that sets symbols itself (`#define`/`#undef`) decides no guard from
    // the app's symbols alone (as `alsem events table` reads it).
    let defines_own = || FILE_DEFINES.with(std::cell::Cell::get);
    for (item, name_node, lists, path_conditional, origins) in selected {
        if item.kind() == RawKind::PreprocSplitAttribute && reported.insert(item.id()) {
            issues.push(SyntaxIssue {
                message: "attribute cut by `#if` through its brackets — the first arm \
                          this routine's build does not rule out is read (the other arms \
                          are not modelled)"
                    .to_string(),
                origin: origin_of(item),
            });
        }
        let arg_groups = lists.iter().any(|l| !l.groups.is_empty());
        let conditional = path_conditional || arg_groups;
        // ENG-618: the builds of a conditional attribute (its reading's paths and
        // arms). A split attribute's are not recorded yet (ENG-621).
        let guards =
            (conditional && item.kind() != RawKind::PreprocSplitAttribute && !defines_own())
                .then_some(origins)
                .flatten();
        let raw_name = name_node.text(source).trim().to_string();
        attributes.push(raw_name.fold_identifier());
        let mut args = Vec::new();
        for list in lists {
            for group in list.groups {
                if reported.insert(group.id()) {
                    issues.push(SyntaxIssue {
                        message: "`#if` inside attribute arguments — the first \
                                  arm this routine's build does not rule out is \
                                  read (the other arms are not modelled)"
                            .to_string(),
                        origin: origin_of(group),
                    });
                }
            }
            for arg in list.items {
                args.push(lower_expr(arg, ir, issues, source, 0));
            }
        }
        attributes_parsed.push(crate::ir::AttributeIr {
            name: raw_name,
            raw: item.text(source).to_string(),
            args,
            origin: origin_of(item),
            conditional,
            guards,
            another_declaration_lacks: false,
        });
    }
    let name = arm_field(FieldName::Name)
        .map(|n| routine_name_text(n, source))
        .unwrap_or_default();
    // Origin of the name identifier itself (for the LSP selection_range); fall back to
    // the whole-routine origin when the name node is absent.
    let name_origin = arm_field(FieldName::Name)
        .map(origin_of)
        .unwrap_or_else(|| origin_of(node));

    // An `#if` group in the signature (`preproc_conditional_parameters`, or a return
    // clause per arm, grammar 5.0.0) gives the arm this routine's build reads; the other
    // arms are not modelled, so each group gets a `SyntaxIssue` (the policy of `#if`
    // inside attribute arguments). One running context per list, started from the
    // routine's own build, as `attribute_arg_selection` does. A context that
    // contradicts itself (`consistent` gives `None`) is no build: read as unconstrained.
    let header_guard = consistent(&preproc_context, &[]).unwrap_or_default();
    let params = arm_field(FieldName::Parameters)
        .map(|pl| {
            let mut run = Run::new(&header_guard);
            let mut items = Vec::new();
            for c in structural_children(pl) {
                if c.kind() == RawKind::PreprocConditionalParameters {
                    issues.push(SyntaxIssue {
                        message: "`#if` inside a parameter list — the first arm this \
                                  routine's build does not rule out is read (the other \
                                  arms are not modelled)"
                            .to_string(),
                        origin: origin_of(c),
                    });
                    conditional_list_arm(c, source, &mut run, &mut items);
                } else {
                    items.push(c);
                }
            }
            items
                .into_iter()
                .filter(|p| p.kind() == RawKind::Parameter)
                .map(|p| lower_param(p, source))
                .collect()
        })
        .unwrap_or_default();

    // The nodes of a return clause chosen per `#if` arm: the read arm's content.
    let conditional_return: Vec<RawNode> = node
        .named_children()
        .find(|c| {
            matches!(
                c.kind(),
                RawKind::PreprocConditionalReturn | RawKind::PreprocConditionalReturnType
            ) && in_arm(*c)
        })
        .map(|group| {
            issues.push(SyntaxIssue {
                message: "`#if` inside a return clause — the first arm this routine's \
                          build does not rule out is read (the other arms are not \
                          modelled)"
                    .to_string(),
                origin: origin_of(group),
            });
            let mut items = Vec::new();
            conditional_list_arm(group, source, &mut Run::new(&header_guard), &mut items);
            items
        })
        .unwrap_or_default();
    // ENG-80 (sol review): the signature read is one arm's; another build may give a
    // parameter or the named return another type, or none.
    let signature_varies = node.named_children().any(|c| {
        matches!(
            c.kind(),
            RawKind::PreprocConditionalReturn | RawKind::PreprocConditionalReturnType
        ) && in_arm(c)
    }) || arm_field(FieldName::Parameters).is_some_and(|pl| {
        structural_children(pl)
            .into_iter()
            .any(|c| c.kind() == RawKind::PreprocConditionalParameters)
    });

    // `interface_procedure` (receiver-closure plan, Task 1): its return-type spec
    // lives on a nested, NAMED `interface_procedure_suffix` child (grammar:
    // `optional($.interface_procedure_suffix)`, not inlined — `interface_procedure`
    // itself has no `return_type` field), unlike `_procedure_header`'s
    // `_procedure_return_specification`/`_procedure_named_return`, which ARE
    // hidden/inlined directly onto `node`. Fall back to that child when the direct
    // field is absent, so a controladdin/interface procedure's declared return
    // type is captured with the same fidelity as an ordinary procedure's.
    let return_node = arm_field(FieldName::ReturnType)
        .or_else(|| {
            node.named_children()
                .find(|c| c.kind() == RawKind::InterfaceProcedureSuffix)
                .and_then(|suffix| suffix.field(FieldName::ReturnType))
        })
        .or_else(|| {
            conditional_return
                .iter()
                .copied()
                .find(|c| c.kind() == RawKind::TypeSpecification)
        });
    let return_type = return_node.map(|n| crate::ir::shared_type_text(n.text(source).trim()));

    // Named-return-value binding (T3, receiver-closure-and-arg-increments plan):
    // `procedure X() Ret: Record Y` — grammar's `_procedure_named_return` sets BOTH
    // `return_value` (the binding name) and `return_type` (captured above) together;
    // an anonymous `: Type` return sets neither. Previously discarded entirely — the
    // binding name never made it past this function, so `Ret.Get(...)` mid-body had no
    // way to type `Ret`. `ident_text` strips the outer quotes for a QUOTED binding name
    // (`"My Result": Record Y`), matching `Param`/`VarDecl` name storage convention.
    // Direct `node.field` (not the `InterfaceProcedureSuffix` fallback above) —
    // `interface_procedure`/`controladdin` signature-only declarations have no body to
    // reference a named return in anyway, so the fallback's extra reach is unneeded
    // here (a `None` there is correct: no binding to synthesize a scoped symbol from).
    let return_name = arm_field(FieldName::ReturnValue)
        .or_else(|| {
            conditional_return
                .iter()
                .copied()
                .find(|c| matches!(c.kind(), RawKind::Identifier | RawKind::QuotedIdentifier))
        })
        .map(|n| ident_text(n, source))
        .filter(|s| !s.is_empty());

    // Access modifier (`local`/`internal`/`protected`); None = public / trigger.
    // GRM-04 (grammar v5.3.0): an `#if` group around the modifier
    // (`preproc_conditional_modifier`, an unfielded child like the return clause's
    // group) leaves `procedure.modifier` absent. Consumers that read `local` as "every
    // caller is in this object" (closed-world temp, d32) take the WIDEST access a build
    // can give ([`RoutineDecl::widest_access`]), never one arm's: one arm's
    // `local` under another build's `public` would prove a closed world that build
    // does not have (review GRM-04, Fable). Not part of `signature_varies` (ENG-80):
    // that marks a call SIGNATURE one build may not have; the `SyntaxIssue` records it.
    let access_modifier = match arm_field(FieldName::Modifier) {
        Some(m) => access_of(m, source),
        None => node
            .named_children()
            .find(|c| c.kind() == RawKind::PreprocConditionalModifier && in_arm(*c))
            .and_then(|group| {
                issues.push(SyntaxIssue {
                    message: "`#if` around a procedure's access modifier — where the arms \
                              differ (an empty one is public), the procedure's access \
                              depends on the build"
                        .to_string(),
                    origin: origin_of(group),
                });
                access_of_arms(group, source)
            }),
    };

    // Locals: var_section child(ren) of the routine (+ preproc-wrapped): this arm's
    // own (a split preamble's, at whichever level holds the arm) plus the shared
    // tail's. A nested group never lies inside an arm it holds, so it is not
    // descended whole (which would add every nested arm's `var` section).
    let mut locals = Vec::new();
    VARS_INCOMPLETE.with(|f| f.set(false));
    for level in &levels {
        for child in level.named_children() {
            if in_arm(child) || (level.id() == node.id() && child.byte_range().start >= shared_from)
            {
                collect_globals(child, source, &mut locals);
            }
        }
    }
    // ENG-80 (spec §4.2 C): a split body's arms declare `var` sections that never
    // reach `locals`; a nested `var` `#if` is not read either.
    let locals_incomplete = VARS_INCOMPLETE.with(|f| f.replace(false))
        || node.named_children().any(|c| {
            matches!(
                c.kind(),
                RawKind::PreprocSplitProcedureBody | RawKind::PreprocSplitCompleteBody
            )
        });

    let body = with_build_context(&preproc_context, ir, |ir| {
        if let Some(cb) = node
            .field(FieldName::Body)
            .filter(|b| b.kind() == RawKind::CodeBlock)
        {
            Some(lower_code_block(cb, ir, issues, source, 0))
        } else {
            // `preproc_split_procedure_body` / `preproc_split_complete_body` (T1.4 review,
            // sibling-gap fix): `node.kind()` is STILL plain `Procedure`/`TriggerDeclaration`
            // for these two shapes — only the BODY position is a `#if`-guarded choice
            // (grammar: `choice($._routine_regular_body, $.preproc_split_procedure_body,
            // $.preproc_split_complete_body)`). Both wrapper rules are NAMED (non-inlined),
            // so neither one's `field('body', ..)` flattens onto `node` itself —
            // `node.field(Body)` above is unconditionally `None` for both. Recover directly
            // from the wrapper child instead.
            node.named_children()
                .find(|c| {
                    matches!(
                        c.kind(),
                        RawKind::PreprocSplitProcedureBody | RawKind::PreprocSplitCompleteBody
                    )
                })
                .map(|wrapper| lower_preproc_split_routine_body(wrapper, ir, issues, source, 0))
        }
    });
    if locals_incomplete && let Some(b) = body {
        ir.mark_locals_incomplete(b);
    }
    ir.mark_conditional_vars(CONDITIONAL_VARS.with(|v| std::mem::take(&mut *v.borrow_mut())));
    if signature_varies && let Some(b) = body {
        ir.mark_signature_varies(b);
    }

    RoutineDecl {
        kind,
        name,
        name_origin,
        params,
        return_type,
        locals,
        attributes,
        attributes_parsed,
        access_modifier,
        parse_incomplete: node.has_error(),
        enclosing_member,
        in_dataset_modify_context,
        rare: crate::ir::RoutineRare {
            return_temporary: return_name.is_some()
                && return_node.is_some_and(|n| contains_kind(n, RawKind::TemporaryKeyword)),
            return_name,
            dataitem_source_table,
            preproc_context,
            doc: None,
            request_page,
        }
        .boxed(),
        body,
        origin: origin_of(node),
    }
}

/// Recover a `preproc_split_procedure_body` / `preproc_split_complete_body` routine
/// body (T1.4 review, sibling-gap fix). Both are NAMED (non-inlined) choice arms of
/// `procedure`/`trigger_declaration`'s body position, so — unlike `_routine_regular_body`,
/// whose `field('body', code_block)` flattens straight onto the routine node — the
/// routine node's OWN `field(Body)` is always `None` for these two shapes; the real
/// content is one level down, on `wrapper`.
///
/// Both shapes place MULTIPLE `field('body', ..)`-tagged `statement_block` children
/// directly on `wrapper` — grammar-VERIFIED with `tree-sitter parse` for both:
/// `preproc_split_complete_body`'s `#if`/`#elif`/`#else` arms (each a COMPLETE,
/// mutually-exclusive body — grammar comment: "the entire body differs across
/// branches") AND `preproc_split_procedure_body`'s `#if`-branch content plus its
/// trailing SHARED tail (compiled into every build, after `#endif`). `field(Body)` is
/// SINGULAR — it returns only the first — so a body position here is Vec-shaped, not a
/// forced-singular slot; `children_by_field(Body)` is the correct read regardless of
/// which of the two wrapper kinds this is. Union-reading ALL of them (rather than only
/// the first) is required for call-graph soundness: every arm's calls are real,
/// reachable calls under SOME build, and this codebase's dominant `#if`-handling policy
/// is exactly this superset union-read (see `is_preproc_wrapper`'s doc) — mirrored by
/// the pre-existing two-`RoutineDecl` precedent for a `#if`-split HEADER
/// (`preproc_both_arms_distinct_signature_yield_two_routine_decls`). Taking only the
/// first branch here would silently drop the `#else`/`#elif` arms' calls entirely.
///
/// Always records a `SyntaxIssue` (never the ordinary path — the exact conditional
/// control flow across the split is not preserved), even when the recovered content is
/// empty.
fn lower_preproc_split_routine_body(
    wrapper: RawNode,
    ir: &mut Ir,
    issues: &mut Vec<SyntaxIssue>,
    source: &str,
    depth: u32,
) -> BlockId {
    push_unlowered_issue(wrapper, "routine body", issues);
    let mut items = Vec::new();
    // ENG-14 (§4.2 A): the arms before `#endif` are ALTERNATIVES, one group per
    // chain (one arm every build takes is spliced, as for a statement `#if`); the
    // shared tail after `#endif` follows as a real sequence. A split procedure
    // body's `#if` arm may end with a flat `if <cond> then` guard (grammar
    // `_pspb_if_branch`): in that build the tail's first statement is the guard's
    // then-branch, so when such an arm is live the tail is an unordered run.
    let bodies: Vec<usize> = wrapper
        .children_by_field(FieldName::Body)
        .iter()
        .map(|b| b.id())
        .collect();
    let conditions: Vec<usize> = wrapper
        .children_by_field(FieldName::Condition)
        .iter()
        .map(|c| c.id())
        .collect();
    let (directives, contents) = chain_parts(wrapper);
    let (shape, falls) = chain_shape(&directives, source, &in_syms(&build_context()));
    let mut falls = falls.into_iter();
    let wrapper_end = (wrapper.byte_range().end, wrapper.end_position());
    let mut arms: Vec<(Vec<BlockItem>, Origin)> = Vec::new();
    let mut open: Option<RawNode> = None;
    let mut guard_live = false;
    for (k, ((syms, live), children)) in shape.into_iter().zip(contents).enumerate() {
        let opener = k.checked_sub(1).map(|i| directives[i]);
        let mut lowered = Vec::new();
        if live {
            with_build_context(&syms, ir, |ir| {
                for body in children.iter().filter(|b| bodies.contains(&b.id())) {
                    lowered.extend(lower_statement_list(
                        body.named_children(),
                        ir,
                        issues,
                        source,
                        depth,
                    ));
                }
                // The guard's condition (`if <cond> then`, flat in the arm) runs in
                // this build; its then-branch is the tail's first statement, read in
                // the unordered tail below. An empty-then `If` keeps the condition's
                // calls as sites (they were dropped before ENG-14).
                for c in children.iter().filter(|c| conditions.contains(&c.id())) {
                    let cond = lower_expr(*c, ir, issues, source, depth + 1);
                    let then_block = ir.add_block(Block {
                        items: Vec::new(),
                        origin: origin_of(*c),
                    });
                    let s = ir.add_stmt(Stmt {
                        kind: StmtKind::If {
                            cond,
                            then_block,
                            else_block: None,
                        },
                        origin: origin_of(*c),
                    });
                    lowered.push(BlockItem::Stmt(s));
                }
            });
        }
        match opener.map(RawNode::kind) {
            Some(RawKind::PreprocIf | RawKind::PreprocElif | RawKind::PreprocElse) => {
                let d = opener.expect("an opener");
                open.get_or_insert(d);
                if live {
                    guard_live |= children.iter().any(|c| c.kind() == RawKind::IfKeyword);
                    let arm_end = directives
                        .get(k)
                        .map_or(wrapper_end, |n| (n.byte_range().start, n.start_position()));
                    arms.push((lowered, span_origin(d, arm_end)));
                }
            }
            _ => {
                if let Some(d) = opener {
                    // `#endif`: one fall-through flag per `#endif`, in order.
                    let falls_through = falls.next().is_none_or(|f| f.is_some());
                    if let Some(o) = open.take() {
                        let end = (d.byte_range().end, d.end_position());
                        emit_arm_group(
                            std::mem::take(&mut arms),
                            falls_through,
                            span_origin(o, end),
                            ir,
                            &mut items,
                        );
                    }
                }
                if guard_live {
                    lowered = unordered_run(lowered, ir);
                }
                items.extend(lowered);
            }
        }
    }
    if let Some(o) = open.take() {
        emit_arm_group(arms, true, span_origin(o, wrapper_end), ir, &mut items);
    }
    ir.add_block(Block {
        items,
        origin: origin_of(wrapper),
    })
}

/// The live arms of one `#if` chain as ONE [`PreprocGroup`] (engine limits B2): a
/// build compiles at most one arm. One arm every build takes (`!falls_through`) is
/// spliced in place; no live arm adds nothing.
fn emit_arm_group(
    arms: Vec<(Vec<BlockItem>, Origin)>,
    falls_through: bool,
    origin: Origin,
    ir: &mut Ir,
    items: &mut Vec<BlockItem>,
) {
    if arms.len() == 1 && !falls_through {
        items.extend(arms.into_iter().next().expect("one arm").0);
        return;
    }
    if arms.is_empty() {
        return;
    }
    let branches = arms
        .into_iter()
        .map(|(arm_items, origin)| {
            ir.add_block(Block {
                items: arm_items,
                origin,
            })
        })
        .collect();
    items.push(BlockItem::Preproc(PreprocGroup {
        branches,
        falls_through,
        origin,
    }));
}

/// ENG-14 (§4.2 B): an UNORDERED run. Where the lowerer cannot keep a shape's arm
/// boundaries, each item becomes its own one-branch group that may fall through:
/// it may or may not run, and an `exit` or `Error` in it ends nothing outside
/// itself. Real dead code inside the run stays live (a false negative only).
fn unordered_run(items: Vec<BlockItem>, ir: &mut Ir) -> Vec<BlockItem> {
    items
        .into_iter()
        .map(|item| {
            let origin = match &item {
                BlockItem::Stmt(s) => ir.stmt(*s).origin.clone(),
                BlockItem::Preproc(g) => g.origin.clone(),
            };
            let branch = ir.add_block(Block {
                items: vec![item],
                origin: origin.clone(),
            });
            BlockItem::Preproc(PreprocGroup {
                branches: vec![branch],
                falls_through: true,
                origin,
            })
        })
        .collect()
}

fn lower_param(node: RawNode, source: &str) -> Param {
    let by_ref = node.field(FieldName::Modifier).is_some();
    let name = node
        .field(FieldName::Name)
        .map(|n| ident_text(n, source))
        .unwrap_or_default();
    let type_node = node.field(FieldName::Type);
    Param {
        name,
        by_ref,
        ty: type_node.map(|n| crate::ir::shared_type_text(n.text(source).trim())),
        temporary: type_node.is_some_and(|n| contains_kind(n, RawKind::TemporaryKeyword)),
        origin: origin_of(node),
    }
}

/// A `var_section` → its `var_body` → one `VarDecl` per declared name (`A, B: T`
/// yields two). `temporary` detection is refined in the parity step (false here).
fn extract_var_section(section: RawNode, source: &str, out: &mut Vec<VarDecl>) {
    if let Some(body) = section.field(FieldName::Body) {
        extract_var_body(body, source, out);
    }
}

/// The declarations of one `var_body`.
fn extract_var_body(body: RawNode, source: &str, out: &mut Vec<VarDecl>) {
    for decl in body.named_children() {
        match decl.kind() {
            RawKind::VariableDeclaration => extract_var_decl(decl, source, out),
            _ if is_preproc_wrapper(decl) => {
                record_var_wrapper(decl);
                for c in decl.named_children() {
                    if c.kind() == RawKind::VariableDeclaration {
                        // shallow: flatten preproc-wrapped declarations (both branches)
                        extract_var_decl(c, source, out);
                    } else if is_preproc_wrapper(c) {
                        // A nested `#if` is not read: the list misses its names.
                        VARS_INCOMPLETE.with(|f| f.set(true));
                    }
                }
            }
            _ => {}
        }
    }
}

/// One `VarDecl` per name of a `variable_declaration` (none when it has no name).
fn extract_var_decl(decl: RawNode, source: &str, out: &mut Vec<VarDecl>) {
    let type_node = decl.field(FieldName::Type);
    let ty = type_node.map(|n| crate::ir::shared_type_text(n.text(source).trim()));
    let temporary = type_node
        .map(|t| contains_kind(t, RawKind::TemporaryKeyword))
        .unwrap_or(false);
    let label = label_value(decl, ty.as_deref(), source).map(Box::new);
    let mut names = Vec::new();
    var_decl_names(decl, &mut names);
    // ENG-80 (Fable r5): a name inside a `#if` of the name list exists only in some
    // builds, and every name shares the declaration's origin, so the whole declaration
    // gets a wrapper that never covers (its names prove nothing).
    if decl
        .named_children()
        .any(|c| c.kind() == RawKind::PreprocConditionalVarNames)
    {
        CONDITIONAL_VARS.with(|v| {
            v.borrow_mut().push(crate::ir::VarWrapper {
                byte: decl.byte_range(),
                arms: Vec::new(),
                has_else: false,
            })
        });
    }
    for nm in names {
        out.push(VarDecl {
            name: ident_text(nm, source),
            ty: ty.clone(),
            temporary,
            origin: origin_of(decl),
            label: label.clone(),
        });
    }
}

/// The value of a label declaration (`Name: Label 'text', Locked = true;`): its
/// `value` field and `label_attribute`s, under a `Label` type; or a `TextConst`'s
/// `ml_value_list`. `None` for any other declaration. Locked only on an explicit
/// `Locked = true` with no `Locked = false` beside it; a `TextConst` never is.
fn label_value(decl: RawNode, ty: Option<&str>, source: &str) -> Option<crate::ir::LabelValue> {
    let ty = ty?;
    if ty.eq_ignore_ascii_case("textconst") {
        return text_const_value(decl, source);
    }
    if !ty.eq_ignore_ascii_case("label") {
        return None;
    }
    let value = decl.field(FieldName::Value)?;
    let text = match value.kind() {
        RawKind::StringLiteral => crate::ir::al_string_literal_text(value.text(source)),
        _ => None,
    };
    let mut out = crate::ir::LabelValue {
        text,
        ..Default::default()
    };
    let mut locked_true = false;
    // A `Locked` in an `#if` group (grammar 5.1.0) holds in some builds only: no
    // constant. The group's other attributes are not read.
    let mut locked_false = has_grouped_locked(decl, source);
    for attr in decl.named_children() {
        if attr.kind() != RawKind::LabelAttribute {
            continue;
        }
        let Some(name) = attr.field(FieldName::Name) else {
            continue;
        };
        let name = name.text(source).trim();
        let v = attr.field(FieldName::Value);
        let raw = v.map(|v| v.text(source).trim()).unwrap_or("");
        if name.eq_ignore_ascii_case("locked") {
            match v {
                Some(v) if v.kind() == RawKind::Boolean && raw.eq_ignore_ascii_case("true") => {
                    locked_true = true
                }
                _ => locked_false = true,
            }
            continue;
        }
        // The first well-formed `Comment` / `MaxLength` fills its field; any
        // other (a repeat, or a value of another kind) is kept as written.
        if name.eq_ignore_ascii_case("comment")
            && out.comment.is_none()
            && let Some(c) = v
                .filter(|v| v.kind() == RawKind::StringLiteral)
                .and_then(|_| crate::ir::al_string_literal_text(raw))
        {
            out.comment = Some(c);
            continue;
        }
        if name.eq_ignore_ascii_case("maxlength")
            && out.max_length.is_none()
            && let Some(n) = v
                .filter(|v| v.kind() == RawKind::Integer)
                .and_then(|_| raw.parse::<u32>().ok())
        {
            out.max_length = Some(n);
            continue;
        }
        out.other.push((name.to_string(), raw.to_string()));
    }
    out.locked = locked_true && !locked_false;
    Some(out)
}

/// Whether a `Locked` label attribute sits in an `#if` group of `decl`'s attributes,
/// at any depth ([`label_value`]).
fn has_grouped_locked(decl: RawNode, source: &str) -> bool {
    fn walk(n: RawNode, source: &str) -> bool {
        n.named_children().any(|c| match c.kind() {
            RawKind::LabelAttribute => c
                .field(FieldName::Name)
                .is_some_and(|m| m.text(source).trim().eq_ignore_ascii_case("locked")),
            RawKind::PreprocConditionalLabelAttributes => walk(c, source),
            _ => false,
        })
    }
    decl.named_children()
        .filter(|c| c.kind() == RawKind::PreprocConditionalLabelAttributes)
        .any(|g| walk(g, source))
}

/// A `TextConst`'s value (`Name: TextConst ENU = 'a', DEU = 'b';`): the `ENU`
/// text, else the first pair's, as [`crate::ir::LabelValue::text`], and every
/// other pair as a translation. `None` when the declaration has no pair.
fn text_const_value(decl: RawNode, source: &str) -> Option<crate::ir::LabelValue> {
    let list = decl
        .named_children()
        .find(|c| c.kind() == RawKind::MlValueList)?;
    let pairs: Vec<(String, String, Option<String>)> = list
        .named_children()
        .filter(|p| p.kind() == RawKind::MlValuePair)
        .map(|p| {
            let lang = p
                .field(FieldName::Language)
                .map(|l| l.text(source).trim().to_string())
                .unwrap_or_default();
            let raw = p
                .field(FieldName::Value)
                .map(|v| v.text(source).trim().to_string())
                .unwrap_or_default();
            let text = crate::ir::al_string_literal_text(&raw);
            (lang, raw, text)
        })
        .collect();
    let main = pairs
        .iter()
        .position(|(l, _, _)| l.eq_ignore_ascii_case("enu"))
        .or((!pairs.is_empty()).then_some(0))?;
    let translations = pairs
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != main)
        .map(|(_, (l, raw, text))| (l.clone(), text.clone().unwrap_or_else(|| raw.clone())))
        .collect();
    Some(crate::ir::LabelValue {
        text: pairs[main].2.clone(),
        translations,
        ..Default::default()
    })
}

/// The `name` fields of a `variable_declaration`, in document order. An `#if` group
/// in the name list (`preproc_conditional_var_names`, grammar 8682cb5f: `A, #if X B,
/// #endif C: Integer`) carries its names on its own `name` fields; every arm's are
/// read, nested groups included, the both-branches policy of the preproc-wrapped
/// declarations above. A name is a declaration, not a position, so the union is
/// sound.
fn var_decl_names<'t>(node: RawNode<'t>, out: &mut Vec<RawNode<'t>>) {
    let names = node.children_by_field(FieldName::Name);
    for c in node.named_children() {
        if c.kind() == RawKind::PreprocConditionalVarNames {
            var_decl_names(c, out);
        } else if names.iter().any(|n| n.byte_range() == c.byte_range()) {
            out.push(c);
        }
    }
}

// ---- body lowering (statements + expressions) ----
//
// First cut: preproc-wrapped statements are FLATTENED in document order (legacy
// recursively descends; the structured-vs-flat choice is settled by Phase 1
// dual-run). Unmodelled nodes become `Unknown` + a `SyntaxIssue` — never dropped.

/// `code_block` → its `statement_block` (v3) → a `Block`.
///
/// `preproc_split_code_block_end` (T1.4 review, sibling-gap fix) — grammar:
/// `code_block`'s closing arm is `choice(seq(end, ';'), $.preproc_split_code_block_end)`
/// — is a SIBLING of the (optional) `body` field, never nested inside it, present
/// whenever the closing `end` itself differs across `#if`/`#else` branches. The old
/// `cb.field(Body).unwrap_or(cb)` fallback only ever exposed it when `body` was ABSENT
/// (then `inner == cb`, so `lower_stmt_seq` walked `cb`'s own children and happened to
/// reach it); a `code_block` with real LEADING content before the split took the
/// `Some(body)` arm and never looked at the sibling again — its content (everything
/// after the split, including a `#else`-guarded tail AND — grammar-verified via
/// `tree-sitter parse` — a following unconditional `else` clause the grammar folds into
/// the SAME node) was silently dropped. Always checked now, regardless of whether
/// `body` was present, and recovered through the SAME generic dispatcher
/// [`lower_unmodelled_stmt`] uses for its other flat/fragmented shapes (filtering
/// `is_preproc_scaffold` first, since this sibling is walked directly rather than via
/// `lower_stmt`'s catch-all) — folded flat into the SAME block, not wrapped in an extra
/// synthetic statement.
///
/// The same holds for the other three split closings in `code_block`'s closing
/// `choice`, each a flat run of statements around directive and `end`/`else`/`begin`
/// keyword nodes (the keywords are skipped by `lower_block_child`):
/// `preproc_split_else_begin_over_endif` (`end else begin … #endif end;`; it was in
/// the closing choice before the 2026-10 grammar too, and its content was dropped
/// here until then), and the 2026-10 `preproc_split_block_end_in_else` /
/// `preproc_split_block_close_after_endif` pair, a procedure boundary inside an
/// `#else` (`… #else C(); end; local procedure Q() begin … #endif end;`).
///
/// That pair is the `#else` reading only. In the `#if` reading there is no Q and P
/// runs on to the final `end`, so a statement after the `#endif` belongs to P there.
/// Here it is attributed to Q alone: P has no edge to it (a missed edge, not a wrong
/// one).
fn lower_code_block(
    cb: RawNode,
    ir: &mut Ir,
    issues: &mut Vec<SyntaxIssue>,
    source: &str,
    depth: u32,
) -> BlockId {
    let mut items = match cb.field(FieldName::Body) {
        Some(body) => lower_statement_list(body.named_children(), ir, issues, source, depth),
        None => Vec::new(),
    };
    if let Some(split_end) = cb.named_children().find(|c| {
        matches!(
            c.kind(),
            RawKind::PreprocSplitCodeBlockEnd
                | RawKind::PreprocSplitElseBeginOverEndif
                | RawKind::PreprocSplitBlockEndInElse
                | RawKind::PreprocSplitBlockCloseAfterEndif
        )
    }) {
        push_unlowered_issue(split_end, "statement", issues);
        for c in structural_children(split_end) {
            if is_preproc_scaffold(c.kind()) {
                continue;
            }
            lower_block_child(c, ir, issues, source, &mut items, depth);
        }
        // ENG-14 (§8.1): the closing's arm can hold `end else begin …` flat, so an
        // else-arm statement lands in the then-block, after its `exit` and under its
        // condition. The arm boundaries are lost: fail closed.
        push_untrusted_marker(&origin_of(split_end), ir, &mut items);
    }
    ir.add_block(Block {
        items,
        origin: origin_of(cb),
    })
}

/// A branch position (then/else/loop body): a `code_block`, a bare `statement_block`,
/// or a single statement. Always normalized to a `Block`.
fn lower_branch(
    node: RawNode,
    ir: &mut Ir,
    issues: &mut Vec<SyntaxIssue>,
    source: &str,
    depth: u32,
) -> BlockId {
    match node.kind() {
        RawKind::CodeBlock => lower_code_block(node, ir, issues, source, depth),
        RawKind::StatementBlock => lower_stmt_seq(node, origin_of(node), ir, issues, source, depth),
        _ => {
            let mut items = Vec::new();
            lower_block_child(node, ir, issues, source, &mut items, depth);
            // ENG-14 (§8.1): a `#if` chain in a one-statement slot is well formed only
            // when every build puts exactly one statement there. Otherwise, in some
            // build the slot's body is another statement (an arm's second statement
            // runs after the `if`, whatever its condition; with no arm, the next
            // statement is the body): fail closed.
            if is_preproc_wrapper(node) && !slot_well_formed(&items, ir) {
                push_untrusted_marker(&origin_of(node), ir, &mut items);
            }
            ir.add_block(Block {
                items,
                origin: origin_of(node),
            })
        }
    }
}

/// Whether the items a slot's `#if` chain lowered to put exactly one statement in
/// the slot in every build: one spliced statement, or a group that cannot fall
/// through whose every arm is one statement.
fn slot_well_formed(items: &[BlockItem], ir: &Ir) -> bool {
    match items {
        [BlockItem::Stmt(_)] => true,
        [BlockItem::Preproc(g)] => {
            !g.falls_through
                && g.branches
                    .iter()
                    .all(|b| matches!(ir.block(*b).items.as_slice(), [BlockItem::Stmt(_)]))
        }
        _ => false,
    }
}

fn lower_stmt_seq(
    container: RawNode,
    origin: Origin,
    ir: &mut Ir,
    issues: &mut Vec<SyntaxIssue>,
    source: &str,
    depth: u32,
) -> BlockId {
    let items = lower_statement_list(container.named_children(), ir, issues, source, depth);
    ir.add_block(Block { items, origin })
}

/// An [`Origin`] from the start of `from` to `to` (a byte offset and its point).
fn span_origin(from: RawNode, to: (usize, tree_sitter::Point)) -> Origin {
    let s = from.start_position();
    Origin::from_kind_id(
        from.kind_id(),
        from.byte_range().start..to.0.max(from.byte_range().start),
        Point {
            row: s.row as u32,
            column: s.column as u32,
        },
        Point {
            row: to.1.row as u32,
            column: to.1.column as u32,
        },
    )
}

/// One `#if` … `#endif` chain of a statement-position wrapper while it is read:
/// its `#if` directive and its live arms (symbols, contents, origin).
struct StmtChain<'t> {
    open: RawNode<'t>,
    arms: Vec<(Syms, Vec<RawNode<'t>>, Origin)>,
}

/// A statement-position `#if` wrapper (engine limits B2, step 1 of L22). Each chain
/// (`#if` … `#endif`) becomes ONE [`PreprocGroup`]: its arms the build context
/// leaves live, each lowered into its own block under its own branch's symbols
/// (`BUILD_CONTEXT`). The arms are ALTERNATIVES, never a sequence: a build compiles
/// at most one of them, so an `exit` or `Error` in one arm does not cut off the code
/// after the group. `falls_through` is the build that takes no arm (no `#else`, and
/// no arm the context decides true), the implicit empty arm. No configuration is
/// chosen here (that is a later L22 step): every live arm is kept.
///
/// A chain whose only live arm is taken by every build (one live arm, no
/// fall-through) is spliced in place, as a plain statement sequence; a chain with no
/// live arm adds nothing. Content outside any chain (before the first `#if`, after an
/// `#endif`) is lowered in place, in document order. A chain the parser left without
/// its `#endif` is closed with a fall-through, the reading that never drops a build.
fn lower_preproc_statements(
    node: RawNode,
    ir: &mut Ir,
    issues: &mut Vec<SyntaxIssue>,
    source: &str,
    items: &mut Vec<BlockItem>,
    depth: u32,
) {
    let (directives, contents) = chain_parts(node);
    let (shape, falls) = chain_shape(&directives, source, &in_syms(&build_context()));
    let mut falls = falls.into_iter();
    let wrapper_end = (node.byte_range().end, node.end_position());
    let mut chain: Option<StmtChain> = None;
    let emit = |chain: StmtChain,
                end: (usize, tree_sitter::Point),
                falls_through: bool,
                ir: &mut Ir,
                issues: &mut Vec<SyntaxIssue>,
                items: &mut Vec<BlockItem>| {
        if chain.arms.is_empty() {
            return;
        }
        if chain.arms.len() == 1 && !falls_through {
            let (syms, children, _) = chain.arms.into_iter().next().expect("one arm");
            with_build_context(&syms, ir, |ir| {
                for c in children {
                    lower_block_child(c, ir, issues, source, items, depth);
                }
            });
            return;
        }
        let branches = chain
            .arms
            .into_iter()
            .map(|(syms, children, origin)| {
                let mut arm_items = Vec::new();
                with_build_context(&syms, ir, |ir| {
                    for c in children {
                        lower_block_child(c, ir, issues, source, &mut arm_items, depth);
                    }
                });
                ir.add_block(Block {
                    items: arm_items,
                    origin,
                })
            })
            .collect();
        items.push(BlockItem::Preproc(PreprocGroup {
            branches,
            falls_through,
            origin: span_origin(chain.open, end),
        }));
    };
    for (k, ((syms, live), children)) in shape.into_iter().zip(contents).enumerate() {
        let opener = k.checked_sub(1).map(|i| directives[i]);
        // An arm runs from its directive to the next directive (or the wrapper's end).
        let arm_end = directives
            .get(k)
            .map_or(wrapper_end, |d| (d.byte_range().start, d.start_position()));
        match opener.map(RawNode::kind) {
            Some(RawKind::PreprocIf | RawKind::PreprocElif | RawKind::PreprocElse) => {
                let d = opener.expect("an opener");
                // An `#if` before the last chain's `#endif` (a parser recovery):
                // that chain is closed with a fall-through.
                if d.kind() == RawKind::PreprocIf
                    && let Some(open) = chain.take()
                {
                    let end = (d.byte_range().start, d.start_position());
                    emit(open, end, true, ir, issues, items);
                }
                let c = chain.get_or_insert_with(|| StmtChain {
                    open: d,
                    arms: Vec::new(),
                });
                if live {
                    c.arms.push((syms, children, span_origin(d, arm_end)));
                }
            }
            _ => {
                if let Some(d) = opener {
                    // `#endif`: one fall-through flag per `#endif`, in order.
                    let falls_through = falls.next().is_none_or(|f| f.is_some());
                    if let Some(open) = chain.take() {
                        let end = (d.byte_range().end, d.end_position());
                        emit(open, end, falls_through, ir, issues, items);
                    }
                }
                with_build_context(&syms, ir, |ir| {
                    for c in children {
                        lower_block_child(c, ir, issues, source, items, depth);
                    }
                });
            }
        }
    }
    if let Some(open) = chain.take() {
        emit(open, wrapper_end, true, ir, issues, items);
    }
}

fn lower_block_child(
    node: RawNode,
    ir: &mut Ir,
    issues: &mut Vec<SyntaxIssue>,
    source: &str,
    items: &mut Vec<BlockItem>,
    depth: u32,
) {
    if is_preproc_wrapper(node) {
        lower_preproc_statements(node, ir, issues, source, items, depth);
        return;
    }
    // Statement-position keyword tokens are named children that leak from certain
    // wrappers: `begin`/`end` from an EMPTY `code_block` (v3 emits no `statement_block`
    // body, so `lower_code_block` falls back to the code_block itself), `else` from a
    // `case_else_branch` (lowered by iterating its direct children), etc. None are
    // statements — skip them, exactly as legacy `block_statements`/CFN `build_block` do.
    // Trivia (`comment` / `multiline_comment` / `pragma`) are named children of a
    // block but are NOT statements — skip them (legacy CFN `build_block` does too).
    // Lowering them as `Unknown` produced phantom "other" CFN nodes. `#region`/
    // `#endregion` (H-7, Tier-1.4 preproc plan) are the same kind of pure editor-fold
    // marker — previously MISSING here, so one reaching this point fell through to
    // `lower_stmt`'s catch-all and became a phantom `Unknown` statement with a
    // misleading "unlowered statement" issue for a marker that carries no content at
    // all.
    if matches!(
        node.kind(),
        RawKind::EmptyStatement
            | RawKind::BeginKeyword
            | RawKind::EndKeyword
            | RawKind::IfKeyword
            | RawKind::ThenKeyword
            | RawKind::ElseKeyword
            | RawKind::CaseKeyword
            | RawKind::OfKeyword
            | RawKind::RepeatKeyword
            | RawKind::UntilKeyword
            | RawKind::WhileKeyword
            | RawKind::ForKeyword
            | RawKind::DoKeyword
            | RawKind::ForeachKeyword
            | RawKind::InKeyword
            | RawKind::Comment
            | RawKind::MultilineComment
            | RawKind::Pragma
            | RawKind::PreprocRegion
            | RawKind::PreprocEndregion
    ) {
        return;
    }
    // A bare identifier in statement position is not a call. Since grammar B7b-3
    // (`main` 4d75846c) every bare name in statement position — `Bar;`, and `Bar`
    // before `end`/`else`/`until` — is a `call_statement` (lowered in `lower_stmt`), so
    // one reaching here is ERROR-recovery debris. Limit: in a file that already has
    // an ERROR, a name the parser recovers in statement position may now be a
    // `call_statement`, and is lowered as a call like any other. So is a half-typed
    // name before `end` (`begin Fo end`) and a misread or recovered `begin`/`end`
    // (grammar item 43): only `else` is skipped below, deliberately (pinned by
    // `bare_name_before_end_lowers_as_call`).
    if matches!(node.kind(), RawKind::Identifier | RawKind::QuotedIdentifier) {
        return;
    }
    // A `call_statement` whose subtree carries a parse error (e.g. tree-sitter
    // synthesized a MISSING name) is not a confident call either — skip it.
    if node.kind() == RawKind::CallStatement && node.has_error() {
        return;
    }
    // B7b-3: a split terminator (`if C then Bar #if X ; #endif else Baz;`, valid AL)
    // leaves the `else` as `(call_statement function: (identifier))` (grammar
    // deferred item 43). `else` is reserved, never a callee; `Baz` follows as its own
    // statement and keeps its call.
    if node.kind() == RawKind::CallStatement
        && let Some(f) = node.field(FieldName::Function)
        && f.kind() == RawKind::Identifier
        && f.text(source).eq_ignore_ascii_case("else")
    {
        return;
    }
    let sid = lower_stmt(node, ir, issues, source, depth + 1);
    items.push(BlockItem::Stmt(sid));
}

fn lower_stmt(
    node: RawNode,
    ir: &mut Ir,
    issues: &mut Vec<SyntaxIssue>,
    source: &str,
    depth: u32,
) -> StmtId {
    let origin = origin_of(node);
    // Depth-budget check (T2.1, stack-overflow hardening): a pathologically deep
    // statement nesting (generated or hostile input, never real AL source) must
    // fail closed here rather than keep recursing toward a native stack overflow
    // — see [`MAX_LOWER_DEPTH`]'s doc.
    if depth > MAX_LOWER_DEPTH {
        issues.push(SyntaxIssue {
            message: format!(
                "statement nesting exceeds the {MAX_LOWER_DEPTH}-level lowering depth \
                 budget at `{}` — degrading to Unknown rather than recursing further \
                 (pathological input, not real AL source)",
                node.kind_str()
            ),
            origin: origin.clone(),
        });
        return ir.add_stmt(Stmt {
            kind: StmtKind::Unknown,
            origin,
        });
    }
    // A parenless no-arg call statement (`Initialize;`, or `Initialize` before `end`) —
    // the grammar wraps a bare name in statement position in a `call_statement`; since
    // B7b-3 the `;` is the host's, not the call's (see `lower_block_child` for the
    // skipped forms). Lower its `function` to a Call with empty args, ANCHORED
    // on the callee identifier (NOT the wrapper) so the call's source anchor
    // (endColumn/syntaxKind) is byte-identical to a parenless call's bare identifier —
    // preserving golden parity with the pre-grammar form.
    if node.kind() == RawKind::CallStatement {
        let callee = node.field(FieldName::Function).unwrap_or(node);
        let function = lower_expr(callee, ir, issues, source, depth + 1);
        let call = ir.add_expr(Expr {
            kind: ExprKind::Call {
                function,
                args: Vec::new(),
            },
            origin: origin_of(callee),
        });
        return ir.add_stmt(Stmt {
            kind: StmtKind::Call(call),
            origin: origin_of(callee),
        });
    }
    let kind = match node.kind() {
        RawKind::AssignmentStatement => {
            let target = lower_opt_field(node, FieldName::Left, ir, issues, source, depth);
            let value = lower_opt_field(node, FieldName::Right, ir, issues, source, depth);
            // ENG-1279: the value of another build may be another one, or go on behind an `#if`.
            if node.named_children().any(holds_preproc) {
                ir.mark_tainted(target);
            }
            // The `operator` field is an `assignment_operator` node: `:=`, or a
            // compound `+=` / `-=` / `*=` / `/=` that also reads the target.
            let compound = node
                .field(FieldName::Operator)
                .is_some_and(|op| op.text(source).trim() != ":=");
            StmtKind::Assignment {
                target,
                value,
                compound,
            }
        }
        RawKind::CallExpression => StmtKind::Call(lower_expr(node, ir, issues, source, depth + 1)),
        // Parenless member / subscript call statements (`Rec.Find;`, `X[1];`) parse as a
        // bare member/subscript in statement position (the grammar leaves these UNCHANGED
        // — only a bare identifier became `call_statement`). AL has no field-access
        // statement, so these ARE calls — normalize to a Call with empty args.
        RawKind::MemberExpression | RawKind::SubscriptExpression => {
            let function = lower_expr(node, ir, issues, source, depth + 1);
            let call = ir.add_expr(Expr {
                kind: ExprKind::Call {
                    function,
                    args: Vec::new(),
                },
                origin: origin_of(node),
            });
            StmtKind::Call(call)
        }
        RawKind::IfStatement => StmtKind::If {
            cond: lower_opt_field(node, FieldName::Condition, ir, issues, source, depth),
            then_block: lower_branch_field(node, FieldName::ThenBranch, ir, issues, source, depth),
            else_block: node
                .field(FieldName::ElseBranch)
                .map(|b| lower_branch(b, ir, issues, source, depth)),
        },
        RawKind::WhileStatement => StmtKind::While {
            cond: lower_opt_field(node, FieldName::Condition, ir, issues, source, depth),
            body: lower_branch_field(node, FieldName::Body, ir, issues, source, depth),
        },
        RawKind::RepeatStatement => StmtKind::Repeat {
            body: lower_branch_field(node, FieldName::Body, ir, issues, source, depth),
            until: lower_opt_field(node, FieldName::Condition, ir, issues, source, depth),
        },
        RawKind::ForStatement => {
            let down = node
                .field(FieldName::Direction)
                .map(|d| d.text(source).eq_ignore_ascii_case("downto"))
                .unwrap_or(false);
            StmtKind::For {
                var: lower_opt_field(node, FieldName::Variable, ir, issues, source, depth),
                from: lower_opt_field(node, FieldName::Start, ir, issues, source, depth),
                to: lower_opt_field(node, FieldName::End, ir, issues, source, depth),
                down,
                body: lower_branch_field(node, FieldName::Body, ir, issues, source, depth),
            }
        }
        RawKind::ForeachStatement => StmtKind::Foreach {
            var: lower_opt_field(node, FieldName::Variable, ir, issues, source, depth),
            iterable: lower_opt_field(node, FieldName::Iterable, ir, issues, source, depth),
            body: lower_branch_field(node, FieldName::Body, ir, issues, source, depth),
        },
        RawKind::WithStatement => StmtKind::With {
            receiver: lower_opt_field(node, FieldName::Record, ir, issues, source, depth),
            body: lower_branch_field(node, FieldName::Body, ir, issues, source, depth),
        },
        RawKind::CaseStatement => {
            let scrutinee = lower_opt_field(node, FieldName::Expression, ir, issues, source, depth);
            let (branches, else_block) = lower_case_body(node, ir, issues, source, depth);
            StmtKind::Case {
                scrutinee,
                branches,
                else_block,
            }
        }
        RawKind::AsserterrorStatement => StmtKind::AssertError(lower_branch_field(
            node,
            FieldName::Body,
            ir,
            issues,
            source,
            depth,
        )),
        RawKind::ExitStatement => StmtKind::Exit(
            node.field(FieldName::ReturnValue)
                .map(|e| lower_expr(e, ir, issues, source, depth + 1)),
        ),
        RawKind::BreakStatement => StmtKind::Break,
        RawKind::ContinueStatement => StmtKind::Continue,
        RawKind::CodeBlock => StmtKind::Block(lower_code_block(node, ir, issues, source, depth)),
        _ => lower_unmodelled_stmt(node, &origin, ir, issues, source, depth),
    };
    ir.add_stmt(Stmt { kind, origin })
}

/// Preprocessor directive/marker nodes belonging to a preproc-split/guarded statement
/// wrapper (H-7, Tier-1.4 preproc plan) that never carry lowerable AL content
/// themselves: the `#if`/`#elif`/`#else`/`#endif` directive tokens (their OWN
/// `condition` field is a preprocessor-SYMBOL expression — `preproc_and_expression` /
/// `preproc_or_expression` / `preproc_not_expression` — never real AL code, since it
/// evaluates macro symbols like `CLEAN24`, not AL identifiers) and the `begin`/`end`
/// split markers used by the flat `if...then begin`-family constructs.
fn is_preproc_scaffold(k: RawKind) -> bool {
    matches!(
        k,
        RawKind::PreprocIf
            | RawKind::PreprocElif
            | RawKind::PreprocElse
            | RawKind::PreprocEndif
            | RawKind::PreprocSplitBegin
            | RawKind::PreprocSplitEnd
            | RawKind::PreprocSplitBraceClose
            | RawKind::PreprocSplitBraceCloseIfOnly
    )
}

/// Shared `SyntaxIssue` for every "grammar shape not natively modelled, recovering
/// shared/first-branch content generically" recovery path (H-7/T1.4-review doctrine:
/// never a silent drop). `noun` distinguishes what kind of construct is being
/// recovered (a statement vs. a routine body) in the message text; callers:
/// [`lower_unmodelled_stmt`], [`lower_code_block`]'s `preproc_split_code_block_end`
/// sibling recovery, and [`lower_preproc_split_routine_body`].
fn push_unlowered_issue(node: RawNode, noun: &str, issues: &mut Vec<SyntaxIssue>) {
    issues.push(SyntaxIssue {
        message: format!(
            "unlowered {noun} `{}` — recovering shared content for call-graph \
             completeness (exact preprocessor-conditional control flow not modelled)",
            node.kind_str()
        ),
        origin: origin_of(node),
    });
}

/// Recover a preproc-split/guarded STATEMENT-position construct (H-7, Tier-1.4 preproc
/// plan) — the eight grammar shapes `lower_stmt`'s main match does not natively model
/// (`preproc_split_if_statement`, `preproc_guarded_statement`,
/// `preproc_split_if_else_statement`, `preproc_split_if_then_begin`,
/// `preproc_split_if_begin_asymmetric`, `preproc_split_if_then_begin_else_shared`,
/// `preproc_split_if_begin_else`, `preproc_split_call_statement`). Never a silent drop:
/// a `SyntaxIssue` is always recorded (this is never the ordinary path), but the
/// returned `StmtKind` still carries every call the shared, always-compiled source
/// contains.
///
/// NOTE (T1.4 review fix): `preproc_split_code_block_end` — the closing `end` of a
/// `code_block` itself split across `#if`/`#else` — is NOT one of these shapes. It is
/// always a SIBLING of the `code_block`'s own (optional) `body` field, never a
/// statement-position node reachable through `lower_stmt` in its own right, and is
/// recovered directly by [`lower_code_block`] instead — see that function's doc. (An
/// earlier version of this comment incorrectly claimed it landed here "recovered
/// generically through `lower_block_child`"; that was only ever true when the
/// enclosing `code_block` had NO leading content, via a since-removed
/// `cb.field(Body).unwrap_or(cb)` fallback that happened to also expose this sibling as
/// one of `cb`'s own children.)
///
/// Three shapes get PRECISE modelling:
/// - `preproc_split_call_statement` is unambiguously a single call by construction (its
///   argument list, not its identity, is what's split) — the callee is the first
///   non-scaffold child, every remaining non-scaffold child is a unioned argument —
///   reconstructed as a real `StmtKind::Call`.
/// - `preproc_split_if_statement` / `preproc_guarded_statement` /
///   `preproc_split_if_else_statement` expose clean `condition` / `then_branch` /
///   `else_branch` fields (flattened up from their inlined `_preproc_if_header` /
///   `_then_branch` / `_else_branch` sub-rules — VERIFIED against the pinned grammar).
///   `condition`/`then_branch` may repeat once per `#if`/`#elif`/`#else` arm; `.field()`
///   takes the FIRST, mirroring the established first-branch-wins policy
///   (`PreprocSplitDeclaration`'s name/id resolution). Reconstructed as a real
///   `StmtKind::If`, indistinguishable from an ordinary `if`.
///
/// The begin/end-fragmented shapes (`preproc_split_if_then_begin` and its
/// asymmetric/shared/begin-else siblings) expose only `condition`: reconstructed as an
/// `If` on it whose then-block is the union of the remaining statements (S9.0e; the
/// condition was lowered as a statement before, a phantom statement-call site).
///
/// Everything else — any
/// arm's content NOT consumed by the `If` reconstruction above (extra `#elif`/`#else`
/// arms, `preproc_guarded_statement`'s leading guard statements, a
/// `preproc_fragmented_else_tail`), and any other genuinely-unmodelled preproc/unknown
/// statement kind — holds its content as a FLAT `repeat($._statement)` run with no
/// field boundary: every leftover non-scaffold, non-trivia child is recovered
/// generically through [`lower_block_child`] (the SAME dispatcher real block content
/// uses, and the SAME dispatcher `lower_code_block`'s sibling recovery uses), so a
/// nested call is never lost even though the exact conditional shape (which statement
/// belongs to which `#if` arm) is not preserved. Genuinely empty recoveries (no
/// leftover content, no `If`) stay `StmtKind::Unknown` — never a fabricated empty
/// block.
fn lower_unmodelled_stmt(
    node: RawNode,
    origin: &Origin,
    ir: &mut Ir,
    issues: &mut Vec<SyntaxIssue>,
    source: &str,
    depth: u32,
) -> StmtKind {
    push_unlowered_issue(node, "statement", issues);

    if node.kind() == RawKind::PreprocSplitCallStatement {
        let mut children = structural_children(node)
            .into_iter()
            .filter(|c| !is_preproc_scaffold(c.kind()));
        return match children.next() {
            Some(callee) => {
                let function = lower_expr(callee, ir, issues, source, depth + 1);
                let args = children
                    .map(|a| lower_expr(a, ir, issues, source, depth + 1))
                    .collect();
                let call = ir.add_expr(Expr {
                    kind: ExprKind::Call { function, args },
                    origin: origin.clone(),
                });
                // ENG-80: a split call statement keeps the first arm's callee; the
                // other arm's callee became an argument.
                ir.mark_tainted(call);
                StmtKind::Call(call)
            }
            None => StmtKind::Unknown,
        };
    }

    let if_shape = matches!(
        node.kind(),
        RawKind::PreprocSplitIfStatement
            | RawKind::PreprocGuardedStatement
            | RawKind::PreprocSplitIfElseStatement
    );
    // The begin/end-fragmented `if` shapes carry only a `condition` field; the rest
    // is a flat statement run. The condition is the `if`'s, never a statement.
    let cond_only_shape = matches!(
        node.kind(),
        RawKind::PreprocSplitIfThenBegin
            | RawKind::PreprocSplitIfBeginAsymmetric
            | RawKind::PreprocSplitIfThenBeginElseShared
            | RawKind::PreprocSplitIfBeginElse
    );
    if cond_only_shape && let Some(c) = node.field(FieldName::Condition) {
        let cond = lower_expr(c, ir, issues, source, depth + 1);
        let mut items = Vec::new();
        for ch in structural_children(node) {
            if is_preproc_scaffold(ch.kind()) || ch.id() == c.id() {
                continue;
            }
            lower_block_child(ch, ir, issues, source, &mut items, depth);
        }
        // Union read: every arm's statements sit in the then-block, so each call
        // keeps its site even though the arm structure is not preserved. ENG-14
        // (§8.1): they sit under the first build's condition, and one arm's `exit`
        // would kill another's code: fail closed.
        push_untrusted_marker(origin, ir, &mut items);
        let then_block = ir.add_block(Block {
            items,
            origin: origin.clone(),
        });
        return StmtKind::If {
            cond,
            then_block,
            else_block: None,
        };
    }
    let cond_node = if if_shape {
        node.field(FieldName::Condition)
    } else {
        None
    };
    let then_node = if if_shape {
        node.field(FieldName::ThenBranch)
    } else {
        None
    };
    let else_node = if if_shape {
        node.field(FieldName::ElseBranch)
    } else {
        None
    };
    let reconstructed_if = then_node.map(|_| StmtKind::If {
        cond: match cond_node {
            Some(c) => lower_expr(c, ir, issues, source, depth + 1),
            None => ir.add_expr(Expr {
                kind: ExprKind::Unknown,
                origin: origin.clone(),
            }),
        },
        then_block: lower_branch_field(node, FieldName::ThenBranch, ir, issues, source, depth),
        else_block: else_node.map(|b| lower_branch(b, ir, issues, source, depth)),
    });
    let consumed_ids: [Option<usize>; 3] = [
        cond_node.map(|n| n.id()),
        then_node.map(|n| n.id()),
        else_node.map(|n| n.id()),
    ];

    let mut items = Vec::new();
    for c in structural_children(node) {
        if is_preproc_scaffold(c.kind()) || consumed_ids.contains(&Some(c.id())) {
            continue;
        }
        lower_block_child(c, ir, issues, source, &mut items, depth);
    }

    // ENG-14 (§8.1): a `#if` shape here lost its arm boundaries. The reconstructed
    // `If` puts a statement under a condition some build does not have
    // (`#if X if C then #endif Stmt`: without X, `Stmt` runs whatever `C` is), and the
    // leftovers sit in one sequence across builds: fail closed. Any other node
    // reaching here (a `statement_block` after a comment in a case `else`) is a
    // real sequence.
    match (reconstructed_if, items.is_empty()) {
        (Some(if_kind), _) => {
            let if_id = ir.add_stmt(Stmt {
                kind: if_kind,
                origin: origin.clone(),
            });
            items.push(BlockItem::Stmt(if_id));
            push_untrusted_marker(origin, ir, &mut items);
            StmtKind::Block(ir.add_block(Block {
                items,
                origin: origin.clone(),
            }))
        }
        (None, true) => StmtKind::Unknown,
        (None, false) => {
            if node.kind_str().starts_with("preproc_") {
                push_untrusted_marker(origin, ir, &mut items);
            }
            StmtKind::Block(ir.add_block(Block {
                items,
                origin: origin.clone(),
            }))
        }
    }
}

/// Lower `case_body` → (branches, else block).
fn lower_case_body(
    case_node: RawNode,
    ir: &mut Ir,
    issues: &mut Vec<SyntaxIssue>,
    source: &str,
    depth: u32,
) -> (Vec<CaseBranch>, Option<BlockId>) {
    // Grammar 5.0.0: every `case_else_branch`, conditional or not, is inside `case_body`,
    // so one walk finds it (first-match-wins, mirroring `PreprocSplitDeclaration`'s
    // established name/id policy).
    let mut branches = Vec::new();
    let mut else_block = None;
    if let Some(body) = case_node.field(FieldName::Body) {
        collect_case_branches(
            body,
            ir,
            issues,
            source,
            &mut branches,
            &mut else_block,
            depth,
        );
        // ENG-14 (spec §8.1): a `#if` group among the branches makes the branch set,
        // and so the labels an `else` excludes, vary by build: fail closed.
        // A branch's labels may vary by build too (`#if X 1, #endif 2: …` is a `case_branch`
        // holding a `preproc_split_case_branch`): any `preproc_*` child of a branch other
        // than its body (a statement `#if` there is read as alternatives) counts.
        let varies = |c: &RawNode| {
            matches!(
                c.kind(),
                RawKind::PreprocConditionalCase
                    | RawKind::PreprocSplitCaseExtended
                    | RawKind::PreprocSplitOpenStatement
            ) || (c.kind() == RawKind::CaseBranch && {
                let body = c.field(FieldName::Body).map(|b| b.id());
                c.named_children()
                    .any(|k| Some(k.id()) != body && holds_preproc(k))
            })
        };
        if let Some(group) = body.named_children().find(varies) {
            push_untrusted_case_branch(&origin_of(group), ir, &mut branches);
        }
    }
    // The header too: `case #if X I #else J #endif of`, or one nested in it (`case (#if X
    // I #else J #endif) of`), is read from one arm, so the labels would be matched
    // against another build's scrutinee.
    let body_id = case_node.field(FieldName::Body).map(|b| b.id());
    if let Some(header) = case_node
        .named_children()
        .find(|c| Some(c.id()) != body_id && holds_preproc(*c))
    {
        push_untrusted_case_branch(&origin_of(header), ir, &mut branches);
    }
    (branches, else_block)
}

/// Whether `node` is, or holds anywhere below it, a preprocessor node that makes the
/// code vary by build (a `preproc_*` kind). Iterative, so a pathologically deep
/// expression cannot overflow the stack. The grammar's extras `#region`, `#endregion`,
/// `#define` and `#undef`, and a pragma-only wrapper, attach almost anywhere (inside a
/// `case_branch`, between its label and `:`) and vary nothing: they do not count.
fn holds_preproc(node: RawNode) -> bool {
    // ENG-81: one sorted list of the file's build-varying preproc nodes (their byte
    // ranges), filled once per file in `lower_file`, instead of a walk of the subtree per
    // call (a call's arguments were rescanned by every enclosing call). Tree ranges nest,
    // so the subtree holds such a node when one lies inside its range (a zero-width
    // MISSING node at its end included, as the walk saw it). In a file with parse errors a
    // zero-width recovery node at a range's end may belong to an ancestor or a sibling
    // (sol r1), so such a file keeps the exact walk.
    if PREPROC_WALK.with(std::cell::Cell::get) {
        return holds_preproc_walk(node);
    }
    let r = node.byte_range();
    PREPROC_RANGES.with(|s| {
        let s = s.borrow();
        let from = s.partition_point(|&(b, _)| b < r.start);
        s[from..]
            .iter()
            .take_while(|&&(b, _)| b <= r.end)
            .any(|&(_, e)| e <= r.end)
    })
}

/// Whether `node` or a named node below it is a build-varying preproc node, by walking
/// the subtree: [`holds_preproc`] in a file with parse errors, and its test oracle.
fn holds_preproc_walk(node: RawNode) -> bool {
    let mut stack = vec![node];
    while let Some(n) = stack.pop() {
        if is_varying_preproc(n) {
            return true;
        }
        stack.extend(n.named_children());
    }
    false
}

/// The ranges [`holds_preproc`] reads for the file `root` of `source`. A source with no
/// conditional directive has no build-varying node, so it skips the walk (see
/// [`has_conditional_directive`]).
fn preproc_ranges(root: RawNode, source: &str) -> Vec<(usize, usize)> {
    if has_conditional_directive(source) {
        root.named_ranges_where(is_varying_preproc)
    } else {
        Vec::new()
    }
}

/// Whether `source` holds a `#if`, `#elif`, `#else` or `#endif` (any case, spaces or
/// tabs after the `#`; anything that starts like one counts too). Every node
/// [`is_varying_preproc`] accepts belongs to an `#if` group: the group's directives
/// (the scanner's `#[ \t]*if` opener, grammar `(?i)#[ \t]*(elif|else|endif)`), the
/// condition expressions inside them, the wrappers and split constructs around them,
/// and the scanner's split `begin`/`end` tokens, which it emits only before such a
/// directive. So a source without one has no build-varying node (ENG-119:
/// most files in real code hold no such directive). A file
/// with parse errors never reads the ranges (`PREPROC_WALK`).
pub fn has_conditional_directive(source: &str) -> bool {
    let bytes = source.as_bytes();
    // `match_indices` with a char pattern is a memchr search.
    source.match_indices('#').any(|(p, _)| {
        let mut i = p + 1;
        while matches!(bytes.get(i), Some(b' ' | b'\t')) {
            i += 1;
        }
        let word = |w: &[u8]| {
            bytes
                .get(i..i + w.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(w))
        };
        word(b"if") || word(b"el") || word(b"endif")
    })
}

/// A preprocessor node that makes code vary by build: any `preproc_*` kind but the
/// grammar extras that vary nothing (`#region`, `#endregion`, `#define`, `#undef`, a
/// pragma-only wrapper).
fn is_varying_preproc(n: RawNode) -> bool {
    n.kind_str().starts_with("preproc_")
        && !matches!(
            n.kind(),
            RawKind::PreprocRegion
                | RawKind::PreprocEndregion
                | RawKind::PreprocDefine
                | RawKind::PreprocUndef
                | RawKind::PreprocPragmaOnly
        )
}

/// Recursive worker for [`lower_case_body`] (H-7, Tier-1.4 preproc plan): walks one
/// `case_body` — or, recursively, one `preproc_conditional_case`'s own flat child list
/// (the grammar does not re-nest per `#if`/`#elif`/`#else` arm) — collecting every
/// branch additively (mirrors the established `implements`-list union-read policy: a
/// branch reachable in AT LEAST one build is a sound over-approximation to include) and
/// the singular `else_block` first-match-wins.
fn collect_case_branches(
    node: RawNode,
    ir: &mut Ir,
    issues: &mut Vec<SyntaxIssue>,
    source: &str,
    branches: &mut Vec<CaseBranch>,
    else_block: &mut Option<BlockId>,
    depth: u32,
) {
    collect_case_branches_in(
        node.named_children().collect(),
        ir,
        issues,
        source,
        branches,
        else_block,
        depth,
    );
}

/// ENG-14 (spec §8.1): a pattern-less branch whose body is the untrusted marker. A case
/// whose branch set varies by build cannot be read as one case: its labels union across
/// builds and its `else` is a real else, so `0: …; #if X 1: …; #else else Commit();
/// #endif` would require `I ∉ {0, 1}` for a commit that runs, without X, for `I = 1`.
fn push_untrusted_case_branch(origin: &Origin, ir: &mut Ir, branches: &mut Vec<CaseBranch>) {
    let mut items = Vec::new();
    push_untrusted_marker(origin, ir, &mut items);
    let body = ir.add_block(Block {
        items,
        origin: origin.clone(),
    });
    branches.push(CaseBranch {
        patterns: Vec::new(),
        body,
        origin: origin.clone(),
    });
}

/// [`collect_case_branches`] over a list of children (one `#if` arm's, or a
/// whole `case_body`'s).
fn collect_case_branches_in(
    children: Vec<RawNode>,
    ir: &mut Ir,
    issues: &mut Vec<SyntaxIssue>,
    source: &str,
    branches: &mut Vec<CaseBranch>,
    else_block: &mut Option<BlockId>,
    depth: u32,
) {
    // Depth budget (as in `lower_stmt`): nested `#if` case groups recurse here once
    // per level, so pathological nesting must stop instead of overflowing the stack.
    if depth > MAX_LOWER_DEPTH {
        if let Some(first) = children.first() {
            issues.push(SyntaxIssue {
                message: format!(
                    "case-group nesting exceeds the {MAX_LOWER_DEPTH}-level lowering depth \
                     budget at `{}` — dropping the deeper branches rather than recursing \
                     further (pathological input, not real AL source)",
                    first.kind_str()
                ),
                origin: origin_of(*first),
            });
            // ENG-14: the dropped branches may hold an `exit`; fail closed.
            push_untrusted_case_branch(&origin_of(*first), ir, branches);
        }
        return;
    }
    for child in children {
        match child.kind() {
            RawKind::CaseBranch => push_case_branch(child, ir, issues, source, branches, depth),
            RawKind::CaseElseBranch => {
                let block = lower_case_else_branch(child, ir, issues, source, depth);
                if else_block.is_none() {
                    *else_block = Some(block);
                } else {
                    // ENG-14 (sol): a second `else` comes from another `#if` arm (only
                    // there can two exist); its calls keep their sites as a pattern-less
                    // branch. The case holds a `#if` group, so its routine is untrusted.
                    branches.push(CaseBranch {
                        patterns: Vec::new(),
                        body: block,
                        origin: origin_of(child),
                    });
                }
            }
            // `#if`-conditional case content: every arm's `case_branch`/`case_else_branch`
            // children are direct, FLAT children of this ONE wrapper (VERIFIED against the
            // pinned grammar — `preproc_conditional_case` is not re-nested per arm) —
            // union-read, each arm under its own branch symbols (`preproc_branches`; an
            // arm the build context decides false is left out, as for statements).
            // Previously unmatched here (silently skipped, no trace at all — worse than
            // an empty branch).
            RawKind::PreprocConditionalCase => {
                for (syms, live, arm) in preproc_branches(child, source, &build_context()) {
                    if live {
                        with_build_context(&syms, ir, |ir| {
                            collect_case_branches_in(
                                arm,
                                ir,
                                issues,
                                source,
                                branches,
                                else_block,
                                depth + 1,
                            );
                        });
                    }
                }
            }
            // "#if adds complete branches + provides a header for the next shared branch":
            // any direct `case_branch` children are complete extra branches (additive,
            // real pattern+body of their own, each under its arm's symbols); the
            // wrapper's OWN flattened `pattern` fields (unioned across every
            // `#if`/`#elif`/`#else` arm's header-only pattern, plus the shared trailing
            // pattern) plus its single shared `body` field make ONE more branch, compiled
            // in every build. Previously unmatched here (same silent-skip as above).
            RawKind::PreprocSplitCaseExtended => {
                // An arm's items are a case group's (B7b-3): branches, nested groups
                // (which may hold branches) and `;` separators, read like a group's arm.
                // So a `case_else_branch` reached here (in a nested group) becomes the
                // case's else, first-match-wins, as in a plain group; before B7b-3's
                // full read it was dropped with its calls.
                for (syms, live, arm) in preproc_branches(child, source, &build_context()) {
                    if live {
                        with_build_context(&syms, ir, |ir| {
                            collect_case_branches_in(
                                arm,
                                ir,
                                issues,
                                source,
                                branches,
                                else_block,
                                depth + 1,
                            );
                        });
                    }
                }
                let patterns = case_patterns(child, ir, issues, source, depth);
                if !patterns.is_empty() || child.field(FieldName::Body).is_some() {
                    let body =
                        lower_branch_field(child, FieldName::Body, ir, issues, source, depth);
                    branches.push(CaseBranch {
                        patterns,
                        body,
                        origin: origin_of(child),
                    });
                }
            }
            // `else` / `else begin` alternating per `#if` arm as the case's else part
            // (grammar 2026-10, `case_body` admits `preproc_split_open_statement`;
            // MfgCarryOutAction.Codeunit.al, BC 29). Its arms open with `else`, so it
            // is the case's else: lowered by the generic split-statement recovery. If
            // an else was already found, it is still lowered — as a pattern-less
            // branch — rather than dropped with its calls.
            RawKind::PreprocSplitOpenStatement => {
                let body = lower_branch(child, ir, issues, source, depth);
                if else_block.is_none() {
                    *else_block = Some(body);
                } else {
                    branches.push(CaseBranch {
                        patterns: Vec::new(),
                        body,
                        origin: origin_of(child),
                    });
                }
            }
            _ => {}
        }
    }
}

/// One `case_branch` → a `CaseBranch`. The grammar's `preproc_split_case_branch`
/// alternative still wraps its content in an OUTER `case_branch` node (VERIFIED against
/// the pinned grammar with `tree-sitter parse` — a `choice()` alternative that is
/// itself a single named symbol is NOT unwrapped here), so the outer node's OWN
/// `pattern`/`body` fields are unset in that case — reading them directly fabricates an
/// empty branch (the fleet-confirmed H-7 defect). Descend to the nested
/// `preproc_split_case_branch` (whose flattened `pattern` fields already union every
/// `#if`-arm's extra patterns with the shared trailing pattern, and whose `body` field
/// is the single shared body) before reading fields.
fn push_case_branch(
    case_branch_node: RawNode,
    ir: &mut Ir,
    issues: &mut Vec<SyntaxIssue>,
    source: &str,
    branches: &mut Vec<CaseBranch>,
    depth: u32,
) {
    let effective = case_branch_node
        .named_children()
        .find(|c| c.kind() == RawKind::PreprocSplitCaseBranch)
        .unwrap_or(case_branch_node);
    let patterns = case_patterns(effective, ir, issues, source, depth);
    let body = lower_branch_field(effective, FieldName::Body, ir, issues, source, depth);
    branches.push(CaseBranch {
        patterns,
        body,
        origin: origin_of(case_branch_node),
    });
}

/// A branch/extended-split node's `pattern` field values. The `pattern` field binds a
/// single value node per branch value (grammar rule `_case_pattern_item`), so the `,`
/// separators are NOT tagged `pattern`. The `is_named()` filter is kept as
/// defense-in-depth: an anonymous `,` token has no `RawKind` and would panic in
/// `lower_expr`.
fn case_patterns(
    node: RawNode,
    ir: &mut Ir,
    issues: &mut Vec<SyntaxIssue>,
    source: &str,
    depth: u32,
) -> Vec<ExprId> {
    node.children_by_field(FieldName::Pattern)
        .into_iter()
        .filter(|p| p.is_named())
        .map(|p| lower_expr(p, ir, issues, source, depth + 1))
        .collect()
}

/// A `case_else_branch`'s content (the `else` keyword + a `code_block` or bare
/// statements; no `body` field). Lower it like a branch body: a SOLE
/// `code_block`/`statement_block` is unwrapped (`lower_branch`) so we don't double-nest
/// a block inside the else block — matching then/loop branches and the legacy CFN,
/// which builds the code_block child directly.
fn lower_case_else_branch(
    else_node: RawNode,
    ir: &mut Ir,
    issues: &mut Vec<SyntaxIssue>,
    source: &str,
    depth: u32,
) -> BlockId {
    let content: Vec<RawNode> = else_node
        .named_children()
        .filter(|c| c.kind() != RawKind::ElseKeyword)
        .collect();
    match content.as_slice() {
        [only] => lower_branch(*only, ir, issues, source, depth),
        _ => lower_stmt_seq(else_node, origin_of(else_node), ir, issues, source, depth),
    }
}

/// Lower a required-expression field; missing → `Unknown` placeholder (recorded).
fn lower_opt_field(
    node: RawNode,
    f: FieldName,
    ir: &mut Ir,
    issues: &mut Vec<SyntaxIssue>,
    source: &str,
    depth: u32,
) -> ExprId {
    match node.field(f) {
        Some(e) => lower_expr(e, ir, issues, source, depth + 1),
        None => {
            let origin = origin_of(node);
            issues.push(SyntaxIssue {
                message: format!("missing `{:?}` on `{}`", f, node.kind_str()),
                origin: origin.clone(),
            });
            ir.add_expr(Expr {
                kind: ExprKind::Unknown,
                origin,
            })
        }
    }
}

fn lower_branch_field(
    node: RawNode,
    f: FieldName,
    ir: &mut Ir,
    issues: &mut Vec<SyntaxIssue>,
    source: &str,
    depth: u32,
) -> BlockId {
    match node.field(f) {
        Some(b) => lower_branch(b, ir, issues, source, depth),
        None => ir.add_block(Block {
            items: Vec::new(),
            origin: origin_of(node),
        }),
    }
}

fn lower_expr(
    node: RawNode,
    ir: &mut Ir,
    issues: &mut Vec<SyntaxIssue>,
    source: &str,
    depth: u32,
) -> ExprId {
    let origin = origin_of(node);
    // Depth-budget check (T2.1, stack-overflow hardening): mirrors `lower_stmt`'s
    // — see [`MAX_LOWER_DEPTH`]'s doc. This is the primary guard for the
    // `x := 1 + 1 + … 50k terms` pathological-expression shape (binary
    // expressions recurse through here directly).
    if depth > MAX_LOWER_DEPTH {
        issues.push(SyntaxIssue {
            message: format!(
                "expression nesting exceeds the {MAX_LOWER_DEPTH}-level lowering depth \
                 budget at `{}` — degrading to Unknown rather than recursing further \
                 (pathological input, not real AL source)",
                node.kind_str()
            ),
            origin: origin.clone(),
        });
        return ir.add_expr(Expr {
            kind: ExprKind::Unknown,
            origin,
        });
    }
    let kind = match node.kind() {
        RawKind::Identifier | RawKind::KeywordIdentifier => {
            ExprKind::Identifier(node.text(source).to_string())
        }
        RawKind::QuotedIdentifier => ExprKind::QuotedIdentifier(ident_text(node, source)),
        RawKind::MemberExpression => {
            let object = lower_opt_field(node, FieldName::Object, ir, issues, source, depth);
            // RAW member text (quotes preserved) — source-faithful; consumers strip
            // when needed. Legacy keeps quotes for var-assignment lhs names.
            let member_node = node.field(FieldName::Member);
            let member = member_node
                .map(|m| m.text(source).to_string())
                .unwrap_or_default();
            let member_origin = ir.add_member_origin(
                member_node
                    .map(origin_of)
                    .unwrap_or_else(|| origin_of(node)),
            );
            ExprKind::Member {
                object,
                member,
                member_origin,
            }
        }
        RawKind::CallExpression => {
            let function = lower_opt_field(node, FieldName::Function, ir, issues, source, depth);
            let args = node
                .field(FieldName::Arguments)
                .map(|al| lower_arguments(al, ir, issues, source, depth))
                .unwrap_or_default();
            ExprKind::Call { function, args }
        }
        RawKind::SubscriptExpression => ExprKind::Index {
            base: lower_opt_field(node, FieldName::Object, ir, issues, source, depth),
            index: lower_opt_field(node, FieldName::Index, ir, issues, source, depth),
        },
        // H-8: a leading comment (`(/* c */ Expr)`) must never be mistaken for the
        // real inner expression — see `structural_children`'s doc.
        RawKind::ParenthesizedExpression => match expr_children(node).into_iter().next() {
            Some(inner) => {
                ExprKind::Parenthesized(lower_expr(inner, ir, issues, source, depth + 1))
            }
            None => ExprKind::Unknown,
        },
        RawKind::UnaryExpression => ExprKind::Unary {
            op: unary_op(node, source),
            operand: lower_opt_field(node, FieldName::Operand, ir, issues, source, depth),
        },
        RawKind::AdditiveExpression
        | RawKind::MultiplicativeExpression
        | RawKind::ComparisonExpression
        | RawKind::LogicalExpression
        | RawKind::InExpression => ExprKind::Binary {
            op: binary_op(node, source),
            lhs: lower_opt_field(node, FieldName::Left, ir, issues, source, depth),
            rhs: lower_opt_field(node, FieldName::Right, ir, issues, source, depth),
        },
        RawKind::RangeExpression => ExprKind::RangeExpr {
            start: lower_opt_field(node, FieldName::Left, ir, issues, source, depth),
            end: lower_opt_field(node, FieldName::Right, ir, issues, source, depth),
        },
        RawKind::QualifiedEnumValue => ExprKind::QualifiedEnum {
            enum_type: lower_opt_field(node, FieldName::EnumType, ir, issues, source, depth),
            value: node
                .field(FieldName::Value)
                .map(|v| ident_text(v, source))
                .unwrap_or_default(),
        },
        RawKind::TernaryExpression => ExprKind::Ternary {
            cond: lower_opt_field(node, FieldName::Condition, ir, issues, source, depth),
            then_value: lower_opt_field(node, FieldName::ThenValue, ir, issues, source, depth),
            else_value: lower_opt_field(node, FieldName::ElseValue, ir, issues, source, depth),
        },
        RawKind::IsExpression | RawKind::AsExpression => ExprKind::TypeOp {
            op: if node.kind() == RawKind::IsExpression {
                TypeOp::Is
            } else {
                TypeOp::As
            },
            value: lower_opt_field(node, FieldName::Left, ir, issues, source, depth),
            ty: match node.field(FieldName::Right) {
                Some(t) => t.text(source).to_string(),
                None => {
                    issues.push(SyntaxIssue {
                        message: format!("missing `Right` on `{}`", node.kind_str()),
                        origin: origin_of(node),
                    });
                    String::new()
                }
            },
        },
        RawKind::ListLiteral => ExprKind::List(
            expr_children(node)
                .into_iter()
                .map(|c| lower_expr(c, ir, issues, source, depth + 1))
                .collect(),
        ),
        RawKind::DatabaseReference => {
            let (text, namespace) = database_reference_text(node, source);
            ExprKind::DatabaseReference(text, namespace.map(|n| Box::new(crate::ir::Namespace(n))))
        }
        RawKind::Boolean => ExprKind::Literal(Literal::Bool(
            node.text(source).eq_ignore_ascii_case("true"),
        )),
        RawKind::Integer => ExprKind::Literal(Literal::Int(node.text(source).to_string())),
        RawKind::Decimal => ExprKind::Literal(Literal::Decimal(node.text(source).to_string())),
        // `0D`, `20240101D`, `0T`, `0DT`: the IR had these variants, but the
        // lowerer gave `Unknown` (found by the ws-rules fixture, step 3).
        RawKind::DateLiteral => ExprKind::Literal(Literal::Date(node.text(source).to_string())),
        RawKind::DatetimeLiteral => {
            ExprKind::Literal(Literal::DateTime(node.text(source).to_string()))
        }
        RawKind::TimeLiteral => ExprKind::Literal(Literal::Time(node.text(source).to_string())),
        RawKind::StringLiteral | RawKind::VerbatimString => {
            ExprKind::Literal(Literal::Text(node.text(source).to_string()))
        }
        RawKind::PreprocConditionalOperand => {
            return lower_operand_group(node, ir, issues, source, depth);
        }
        _ => {
            // Unmodelled expression container: lower its non-trivia children so
            // nested calls/members are still captured in the arena (completeness).
            // The node itself is Unknown, and nothing links those children: a
            // container with calls inside needs a real variant (S9.0c gave one to
            // ternary, is/as and the list literal).
            for c in structural_children(node) {
                lower_expr(c, ir, issues, source, depth + 1);
            }
            ExprKind::Unknown
        }
    };
    // ENG-80 (spec §4.2 C): a call whose callee or arguments hold a build-varying
    // `#if` node is read from one arm (`Error(#if X ErrInfo #else 'txt' #endif)` lowers
    // to two arguments, `#if X Error #else Work #endif ('x')` keeps one callee).
    let tainted = matches!(kind, ExprKind::Call { .. }) && node.named_children().any(holds_preproc);
    let id = ir.add_expr(Expr { kind, origin });
    if tainted {
        ir.mark_tainted(id);
    }
    id
}

/// `preproc_conditional_operand` (grammar `main` 960ed312, B7b-2): an `#if` group in
/// place of a whole operand (`1 + #if X Foo() #else Bar() #endif`, or a receiver,
/// `#if X Foo #else Bar #endif (1)`), one `operand` per arm. An operand is one value,
/// so this reads ONE arm, the first a build can take ([`conditional_list_arm`]), as
/// the positional lists do: a union would be an expression no build has. The group
/// becomes that arm's expression. The other arms' calls are not lowered, and a
/// `SyntaxIssue` records that. Without this arm the group was an `Unknown`, which
/// links no child, so every call in every arm vanished.
fn lower_operand_group(
    node: RawNode,
    ir: &mut Ir,
    issues: &mut Vec<SyntaxIssue>,
    source: &str,
    depth: u32,
) -> ExprId {
    issues.push(SyntaxIssue {
        message: "`#if` group as an operand — only the first arm a build can take is \
                  lowered (the other arms' calls are not modelled)"
            .to_string(),
        origin: origin_of(node),
    });
    let mut arm = Vec::new();
    conditional_list_arm(node, source, &mut Run::default(), &mut arm);
    match arm.into_iter().find(|n| !is_expr_continuation(n.kind())) {
        Some(operand) => lower_expr(operand, ir, issues, source, depth + 1),
        None => ir.add_expr(Expr {
            kind: ExprKind::Unknown,
            origin: origin_of(node),
        }),
    }
}

/// An `#if` tail or prefix that continues an expression across a directive (grammar
/// B7b-2): a sibling of a value, never a value itself.
fn is_expr_continuation(k: RawKind) -> bool {
    matches!(
        k,
        RawKind::PreprocConditionalExpressionTail | RawKind::PreprocOperandPrefix
    )
}

/// [`structural_children`] without the `#if` tails and prefixes (grammar 960ed312
/// lets them stand beside the value of a parenthesis, a list element or an argument),
/// so they never take a value's slot. Their own operands are not lowered.
fn expr_children(node: RawNode) -> Vec<RawNode> {
    structural_children(node)
        .into_iter()
        .filter(|c| !is_expr_continuation(c.kind()))
        .collect()
}

/// An `argument_list`'s arguments, in document order.
///
/// - H-8: a mid-argument comment (`P(a, /* c */ b)`) must never become a phantom
///   `Unknown` argument — see `structural_children`'s doc.
/// - `preproc_conditional_arguments` (grammar `main`, 2026-10; an ERROR before): a
///   `#if` at an argument separator, `P(a, #if X b, #endif c)`. Its arms' arguments
///   are flat children between the directive nodes. They are UNION-read into the
///   list, the same policy `preproc_split_call_statement` uses for a split argument
///   list, so every call nested in any arm stays a reachable call site. The arity is
///   then the union's, which may match no single build; a `SyntaxIssue` records that.
/// - `preproc_conditional_expression_tail`: `_argument_expression` lets an argument
///   continue across a `#if` (`P(1 #if X + 2 #endif)`), and the tail is a SIBLING of
///   the argument it continues. It is not an argument, so it is not counted; lowering
///   it would only add an `Unknown` argument, which carries no reachable call either.
///   A `preproc_operand_prefix` before an argument (grammar 960ed312,
///   `P(#if X 1 + #endif 2)`) is skipped the same way: it counted as an extra
///   argument, so the call missed its target.
fn lower_arguments(
    al: RawNode,
    ir: &mut Ir,
    issues: &mut Vec<SyntaxIssue>,
    source: &str,
    depth: u32,
) -> Vec<ExprId> {
    let mut args = Vec::new();
    for c in expr_children(al) {
        match c.kind() {
            // A directive line inside the list (`#pragma warning disable` between
            // two arguments) is no argument (S9.0e: it inflated the arity, so
            // the call missed its 6-parameter target). The statement lowerer
            // skips the same kinds.
            RawKind::Pragma | RawKind::PreprocRegion | RawKind::PreprocEndregion => {}
            RawKind::PreprocConditionalArguments => {
                issues.push(SyntaxIssue {
                    message: "`#if` inside an argument list — every arm's arguments are \
                              union-read (the per-build arity is not modelled)"
                        .to_string(),
                    origin: origin_of(c),
                });
                for a in expr_children(c) {
                    if is_preproc_scaffold(a.kind()) {
                        continue;
                    }
                    args.push(lower_expr(a, ir, issues, source, depth + 1));
                }
            }
            // GRM-04 (grammar v5.3.0, tree-sitter-al #44): the list's `)` (and the
            // statement's `;`) sit in every `#if` arm, each arm holding the list's last
            // arguments. They are positional, so ONE arm is read, the first a build can
            // take ([`conditional_list_arm`]), as for an `#if` operand: a union would be an
            // arity no build has, and the call would miss its target. The other arms'
            // calls are not modelled (the IR has no place for them); the call is tainted
            // (ENG-80) since its arguments vary by build.
            RawKind::PreprocSplitParenClose => {
                issues.push(SyntaxIssue {
                    message: "`)` inside every `#if` arm of an argument list — the first \
                              arm a build can take gives the last arguments (the other \
                              arms' calls are not modelled)"
                        .to_string(),
                    origin: origin_of(c),
                });
                let mut arm = Vec::new();
                conditional_list_arm(c, source, &mut Run::default(), &mut arm);
                // As in the list itself: a directive line or region marker in the arm is
                // no argument (review GRM-04, lowerer-reviewer).
                for a in arm.into_iter().filter(|n| {
                    !is_expr_continuation(n.kind())
                        && !matches!(
                            n.kind(),
                            RawKind::Pragma | RawKind::PreprocRegion | RawKind::PreprocEndregion
                        )
                }) {
                    args.push(lower_expr(a, ir, issues, source, depth + 1));
                }
            }
            _ => args.push(lower_expr(c, ir, issues, source, depth + 1)),
        }
    }
    args
}

fn binary_op(node: RawNode, source: &str) -> BinaryOp {
    let t = node
        .field(FieldName::Operator)
        .map(|o| o.text(source).to_string())
        .unwrap_or_default();
    match t.to_ascii_lowercase().as_str() {
        "+" => BinaryOp::Add,
        "-" => BinaryOp::Sub,
        "*" => BinaryOp::Mul,
        "/" => BinaryOp::Div,
        "div" => BinaryOp::IntDiv,
        "mod" => BinaryOp::Mod,
        "=" => BinaryOp::Eq,
        "<>" => BinaryOp::Ne,
        "<" => BinaryOp::Lt,
        "<=" => BinaryOp::Le,
        ">" => BinaryOp::Gt,
        ">=" => BinaryOp::Ge,
        "and" => BinaryOp::And,
        "or" => BinaryOp::Or,
        "xor" => BinaryOp::Xor,
        "in" => BinaryOp::In,
        _ => BinaryOp::Other,
    }
}

fn unary_op(node: RawNode, source: &str) -> UnaryOp {
    let t = node
        .field(FieldName::Operator)
        .map(|o| o.text(source).to_string())
        .unwrap_or_default();
    match t.to_ascii_lowercase().as_str() {
        "not" => UnaryOp::Not,
        "-" => UnaryOp::Neg,
        _ => UnaryOp::Plus,
    }
}

/// True if `node`'s subtree contains a node of kind `k` (used for `temporary`
/// detection: `temporary_keyword` nested in the variable's `record_type`).
fn contains_kind(node: RawNode, k: RawKind) -> bool {
    node.kind() == k || node.named_children().any(|c| contains_kind(c, k))
}

/// Strip one layer of surrounding double quotes from a (quoted) identifier.
/// The name an object reference (`extends` / `implements` target) gives: the node's
/// [`ident_text`], or for a dotted `qualified_name` its last segment ([`qualified_reference`]
/// keeps the others).
fn reference_name(n: RawNode, source: &str) -> String {
    let segment = (n.kind() == RawKind::QualifiedName)
        .then(|| structural_children(n).into_iter().next_back())
        .flatten();
    ident_text(segment.unwrap_or(n), source)
}

fn ident_text(n: RawNode, source: &str) -> String {
    let t = n.text(source);
    let bytes = t.as_bytes();
    if bytes.len() >= 2 && bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"' {
        t[1..t.len() - 1].to_string()
    } else {
        t.to_string()
    }
}

/// The text of a `database_reference` (`Database::"T"`, `Codeunit::50100`) and its namespace. A
/// namespace-qualified name (`Database::KA.T`, `Database::"A"."B"."T"`; grammar 3752d75d,
/// tree-sitter-al #48/#50) keeps only its last segment in the text, as written, because every
/// reader splits the text at `::` and unquotes the rest as one name; the segments before it are
/// the namespace.
fn database_reference_text(node: RawNode, source: &str) -> (String, Option<String>) {
    let text = node.text(source);
    let Some(name) = node
        .field(FieldName::TableName)
        .filter(|n| n.kind() == RawKind::QualifiedName)
    else {
        return (text.to_string(), None);
    };
    let Some(last) = structural_children(name).into_iter().next_back() else {
        return (text.to_string(), None);
    };
    let start = node.byte_range().start;
    let text = format!(
        "{}{}",
        &source[start..name.byte_range().start],
        last.text(source)
    );
    (text, qualified_reference(name, source).0)
}

/// A routine name node — either a plain `(quoted_)identifier` or a scoped
/// `member_trigger_name` (`Object::Member`). For the scoped form, join the two
/// (each unescaped) as `Object::Member` so the full qualified trigger name is kept
/// (`field("name")` on the old `multiple` shape returned only the object half).
fn routine_name_text(n: RawNode, source: &str) -> String {
    if n.kind() == RawKind::MemberTriggerName {
        let object = n
            .field(FieldName::Object)
            .map(|o| ident_text(o, source))
            .unwrap_or_default();
        let member = n
            .field(FieldName::Member)
            .map(|m| ident_text(m, source))
            .unwrap_or_default();
        format!("{object}::{member}")
    } else {
        ident_text(n, source)
    }
}

/// Build an [`Origin`] from a raw node (used pervasively by lowering).
pub(crate) fn origin_of(n: RawNode) -> Origin {
    let s = n.start_position();
    let e = n.end_position();
    Origin::from_kind_id(
        n.kind_id(),
        n.byte_range(),
        Point {
            row: s.row as u32,
            column: s.column as u32,
        },
        Point {
            row: e.row as u32,
            column: e.column as u32,
        },
    )
}

mod declared_calls;
#[cfg(test)]
mod declared_calls_tests;
mod declared_refs;
#[cfg(test)]
mod declared_refs_tests;
#[cfg(test)]
mod grammar_3752d75d_tests;
#[cfg(test)]
mod grammar_8abd83e3_tests;
#[cfg(test)]
mod grammar_v4_tests;
#[cfg(test)]
mod grammar_v5_3_tests;
mod unread_shapes;
#[cfg(test)]
mod unread_shapes_tests;

#[cfg(test)]
mod tests {
    use crate::ir::{ExprKind, Literal, StmtKind};
    use crate::parse;

    use super::holds_preproc_walk;

    /// ENG-256: an object declared in an `#if` arm is `conditional` (only some
    /// builds declare it): in either arm, inside a namespace too, in an
    /// `#elif` arm, in a nested `#if`, and an object whose header is split
    /// across arms (`PreprocSplitDeclaration`). An object outside every arm
    /// is not, a `#region` included (no build leaves it out).
    ///
    /// DISCRIMINATION P9 (2026-12-01): break: `lower_object` sets
    /// `conditional: false` for a split header (the `PreprocSplitDeclaration`
    /// side): fails at "split header" (`(50100, false)`); reverted, passes.
    #[test]
    fn an_object_in_an_if_arm_is_conditional() {
        type Case<'a> = (&'a str, &'a str, &'a [(i64, bool)]);
        let cases: [Case; 5] = [
            (
                "if/else, namespace",
                "namespace N;\n#if X\ncodeunit 50100 \"A\" { }\n#else\ncodeunit 50100 \"A\" { }\n#endif\ncodeunit 50101 \"B\" { }\n",
                &[(50100, true), (50100, true), (50101, false)],
            ),
            (
                "split header",
                "#if A\ncodeunit 50100 \"A\"\n#else\ncodeunit 50100 \"B\"\n#endif\n{\n}\ncodeunit 50101 \"C\" { }\n",
                &[(50100, true), (50101, false)],
            ),
            (
                "elif",
                "#if A\ncodeunit 50100 \"A\" { }\n#elif B\ncodeunit 50100 \"B\" { }\n#endif\n",
                &[(50100, true), (50100, true)],
            ),
            (
                "nested if",
                "#if A\n#if B\ncodeunit 50100 \"A\" { }\n#endif\n#endif\ncodeunit 50101 \"C\" { }\n",
                &[(50100, true), (50101, false)],
            ),
            (
                "region",
                "#region R\ncodeunit 50100 \"A\" { }\n#endregion\n",
                &[(50100, false)],
            ),
        ];
        for (name, src, want) in cases {
            let af = parse(src);
            let got: Vec<(i64, bool)> = af
                .objects
                .iter()
                .map(|o| (o.id.unwrap_or(-1), o.conditional))
                .collect();
            assert_eq!(got, want, "{name}");
        }
    }

    /// Every named node of `src`: (`holds_preproc`, the subtree walk) disagreements, and how
    /// many nodes hold a build-varying preproc node. `walk_on_errors` sets the fallback as
    /// `lower_file` does (a file with parse errors walks); `false` forces the range lookup.
    fn oracle_check_with(src: &str, walk_on_errors: bool) -> (Vec<String>, usize) {
        let tree = super::FlatTree::parse(src);
        let root = tree.root();
        super::PREPROC_WALK.with(|f| f.set(walk_on_errors && root.has_error()));
        super::PREPROC_RANGES.with(|s| *s.borrow_mut() = super::preproc_ranges(root, src));
        let (mut bad, mut holding) = (Vec::new(), 0);
        let mut stack = vec![root];
        while let Some(n) = stack.pop() {
            let (new, old) = (super::holds_preproc(n), holds_preproc_walk(n));
            holding += usize::from(old);
            if new != old {
                bad.push(format!(
                    "{} {:?}: new {new}, old {old}",
                    n.kind_str(),
                    n.byte_range()
                ));
            }
            stack.extend(n.named_children());
        }
        (bad, holding)
    }

    fn oracle_check(src: &str) -> (Vec<String>, usize) {
        oracle_check_with(src, true)
    }

    /// ENG-81 (sol r1): in a file with parse errors a zero-width recovery node at a range's
    /// end could belong to an ancestor or a sibling, so such a file keeps the exact walk.
    /// No reproducer is known (the range lookup forced on every file, recovered ones
    /// included, agreed with the walk over the r0 corpus and 11,465 dependency files on
    /// 2026-11-15), so this pins the fallback's use: `lower_file` sets it for a file with
    /// parse errors and clears it for a clean one. Break: never set it -> fails.
    #[test]
    fn a_recovered_file_keeps_the_exact_walk() {
        let walking = || super::PREPROC_WALK.with(std::cell::Cell::get);
        let broken = parse(
            "codeunit 50001 \"Broken\"\n{\n    procedure P()\n    begin\n#if X\n        Foo(1)",
        );
        assert_eq!(
            broken.parse_status,
            crate::ir::ParseStatus::Recovered,
            "precondition"
        );
        assert!(walking(), "a recovered file walks");
        let clean =
            parse("codeunit 50002 \"Clean\"\n{\n    procedure P()\n    begin\n    end;\n}\n");
        assert_eq!(
            clean.parse_status,
            crate::ir::ParseStatus::Clean,
            "precondition"
        );
        assert!(!walking(), "a clean file reads the ranges");
    }

    /// ENG-81 (Fable r1): the sorted-range lookup answers exactly what the subtree walk did,
    /// on every named node of an inline source with many `#if` shapes and of every r0
    /// corpus file (plus every `.al` under `$PREPROC_ORACLE_DIR` when set: a one-off sweep
    /// over real BC source; 11,465 files, 859 with `#if`, agreed on 2026-11-15). Break:
    /// drop the start bound (`b <= r.end`) -> a node before a `#if` reads as holding it.
    /// The end check (`e <= r.end`) is exactness only: a preproc node starts at another
    /// node's start only as that group's own directive, which the walk also counts.
    #[test]
    fn preproc_lookup_matches_the_subtree_walk() {
        const SHAPES: &str = r#"codeunit 50000 "Shapes"
{
    var
#if X
        G: Text;
#else
        G: Integer;
#endif

#if not CLEAN25
    procedure Old() begin end;
#endif

    procedure P(I: Integer; E: ErrorInfo)
    var
#if Y
        L: Text;
#endif
    begin
        Error(
#if X
            E
#else
            'txt'
#endif
        );
        Message(Format(StrSubstNo('a',
#if X
            1
#else
            2
#endif
        )));
#if X
        Error('a',
#else
        Message('a',
#endif
            I);
        case I of
            1:
                Old();
#if X
            2:
                Old();
#endif
        end;
        if I = 1 then
#if X
            exit;
#else
            Old();
#endif
        #region R
        Old();
        #endregion
    end;
}
"#;
        let (bad, holding) = oracle_check(SHAPES);
        assert!(bad.is_empty(), "inline shapes:\n{}", bad.join("\n"));
        assert!(
            holding > 10,
            "precondition: the shapes hold preproc nodes ({holding})"
        );
        let corpus = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/r0-corpus");
        let mut dirs = vec![corpus];
        if let Ok(d) = std::env::var("PREPROC_ORACLE_DIR") {
            dirs.push(d.into());
        }
        let (mut files, mut failures) = (0, Vec::new());
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(&d).expect("a readable dir") {
                let p = e.expect("an entry").path();
                if p.is_dir() {
                    dirs.push(p);
                } else if p.extension().is_some_and(|x| x == "al") {
                    let Ok(src) = std::fs::read_to_string(&p) else {
                        continue;
                    };
                    files += 1;
                    let (bad, _) = oracle_check(&src);
                    failures.extend(bad.into_iter().map(|b| format!("{}: {b}", p.display())));
                }
            }
        }
        assert!(
            files > 500,
            "precondition: the corpus was found ({files} files)"
        );
        eprintln!("preproc oracle: {files} files agree");
        assert!(failures.is_empty(), "\n{}", failures.join("\n"));
    }

    /// ENG-119: the narrowed scans (comments from the text, the preproc ranges behind the
    /// directive check, `RunObject` only under its name) find exactly what the whole-tree
    /// walks found, on inline edge shapes and every `.al` of the r0 corpus and
    /// `tests/fixtures` (CDO's dependency files: `lowerer_scans_match_the_walks_on_cdo`).
    /// Breaks are in the CHANGELOG's ENG-119 entry.
    #[test]
    fn narrowed_scans_match_the_whole_tree_walks() {
        const SHAPES: &str = "/// <summary>Doc.</summary>
page 50100 \"Run Shapes\"
{
    // a line comment // with a second marker /* and a block opener
    /* a block // with a line marker */
    Caption = 'http://example.com/* not a comment */'; /*x*/// adjacent
    actions
    {
        area(Processing)
        {
            action(A)
            {
                RunObject = page \"Customer List\";
            }
            group(G)
            {
                action(B)
                {
                    \"RunObject\" = page \"Vendor List\";
                }
                action(C)
                {
                    RUNOBJECT = #if CLEAN26
                        page \"Item List\";
                    #else
                        page \"Item Card\";
                    #endif
                }
            }
        }
    }
    var
        RunObject: Integer; // a variable named like the property
    trigger OnOpenPage()
    begin
        RunObject := 1 / 2; // division, then a comment
        Message('#if not a directive // nor a comment');
    end;
}
";
        const NO_DIRECTIVE: &str = "codeunit 50101 \"Hash\"\n{\n    #region R\n    procedure P()\n    begin\n        Message('#1 #2');\n    end;\n    #endregion\n}\n";
        let bad = super::scan_oracle_disagreements(SHAPES);
        assert!(bad.is_empty(), "inline shapes:\n{}", bad.join("\n"));
        let af = parse(SHAPES);
        assert_eq!(af.comments.len(), 7, "precondition: the comments");
        assert_eq!(
            af.objects[0].run_objects,
            // A quoted name (`"RunObject"`) folds with its quotes: neither path takes it.
            [
                "page \"Customer List\"",
                "page \"Item List\"",
                "page \"Item Card\""
            ]
            .map(String::from)
            .to_vec(),
            "precondition: the RunObject spellings"
        );
        assert!(super::scan_oracle_disagreements(NO_DIRECTIVE).is_empty());
        // `#if` with no `#else` (only `#if` / `#endif` name the group).
        const IF_ONLY: &str = "codeunit 50102 \"If\"\n{\n    procedure P()\n    begin\n# IF CLEAN27\n        Foo();\n#endif\n    end;\n}\n";
        let bad = super::scan_oracle_disagreements(IF_ONLY);
        assert!(bad.is_empty(), "if only:\n{}", bad.join("\n"));
        assert!(
            !super::has_conditional_directive(NO_DIRECTIVE) && NO_DIRECTIVE.contains('#'),
            "precondition: a `#` that is no conditional directive"
        );
        // Each directive spelling alone opens the walk; the extras that vary nothing do not.
        for (s, want) in [
            ("#if X", true),
            ("#elif X", true),
            ("#else", true),
            ("#endif", true),
            ("# \tIF X", true),
            ("#ELSE", true),
            ("#region R", false),
            ("#endregion", false),
            ("#pragma warning disable AA0001", false),
            ("#define X", false),
            ("#undef X", false),
            ("Message('#1');", false),
        ] {
            assert_eq!(super::has_conditional_directive(s), want, "{s:?}");
        }
        // The scanner's lone-CR directive comment (`#if X // c\r`, aliased to `comment`).
        const CR_LINES: &str = "codeunit 50103 \"Cr\"\r{\r    procedure P()\r    begin\r#if X // c\r        Foo();\r#endif\r    end;\r}\r";
        let bad = super::scan_oracle_disagreements(CR_LINES);
        assert!(bad.is_empty(), "lone CR:\n{}", bad.join("\n"));
        assert!(
            parse(CR_LINES)
                .comments
                .iter()
                .any(|c| c.text.starts_with("// c")),
            "precondition: the directive comment"
        );
        // A recovered file with a MISSING node (the walks and the scans see one tree).
        const RECOVERED: &str = "codeunit 50104 \"Missing\"\n{\n    // before\n    procedure P()\n    begin\n#if X\n        Foo(1; // in the call\n#endif\n        RunObject := 2 /* end */\n    end;\n}\n";
        let bad = super::scan_oracle_disagreements(RECOVERED);
        assert!(bad.is_empty(), "recovered:\n{}", bad.join("\n"));
        let tree = {
            let mut p = tree_sitter::Parser::new();
            p.set_language(&crate::language::language()).unwrap();
            p.parse(RECOVERED, None).unwrap()
        };
        let mut c = tree.walk();
        let mut missing = false;
        'walk: loop {
            missing |= c.node().is_missing();
            if c.goto_first_child() {
                continue;
            }
            while !c.goto_next_sibling() {
                if !c.goto_parent() {
                    break 'walk;
                }
            }
        }
        assert!(missing, "precondition: a MISSING node");
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests");
        let mut dirs = vec![root.join("r0-corpus"), root.join("fixtures")];
        let (mut files, mut failures) = (0, Vec::new());
        let (mut with_comments, mut with_runs, mut with_ranges) = (0, 0, 0);
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(&d).expect("a readable dir") {
                let p = e.expect("an entry").path();
                if p.is_dir() {
                    dirs.push(p);
                } else if p.extension().is_some_and(|x| x == "al") {
                    let Ok(src) = std::fs::read_to_string(&p) else {
                        continue;
                    };
                    files += 1;
                    let bad = super::scan_oracle_disagreements(&src);
                    failures.extend(bad.into_iter().map(|b| format!("{}: {b}", p.display())));
                    let af = parse(&src);
                    with_comments += usize::from(!af.comments.is_empty());
                    with_runs += usize::from(af.objects.iter().any(|o| !o.run_objects.is_empty()));
                    with_ranges += usize::from(super::has_conditional_directive(&src));
                }
            }
        }
        eprintln!(
            "scan oracle: {files} files agree ({with_comments} with comments, {with_runs} with \
             RunObject, {with_ranges} with a conditional directive)"
        );
        assert!(failures.is_empty(), "\n{}", failures.join("\n"));
        assert!(
            files > 600 && with_comments > 100 && with_runs > 0 && with_ranges > 0,
            "precondition: the corpus exercises every scan"
        );
    }

    /// ENG-119 review r2 (sol): offsets after a node's last child (its trailing gap) do not
    /// walk its children again. The root of a file that ends in white space has such a gap:
    /// the parse covers the trailing white space, its last child does not. 1,000 offsets in
    /// it start one descent, not 1,000. Break: drop the `gap_end` check -> 1,000.
    #[test]
    fn leaf_locator_skips_a_trailing_gap_once() {
        let mut src = String::new();
        for i in 0..200 {
            src.push_str(&format!("codeunit {} \"C{i}\" {{ }}\n", 50000 + i));
        }
        let decls_end = src.len();
        src.push_str(&" ".repeat(2000));
        let tree = {
            let mut p = tree_sitter::Parser::new();
            p.set_language(&crate::language::language()).unwrap();
            p.parse(&src, None).unwrap()
        };
        let top = tree.root_node();
        let last_child_end = top.child(top.child_count() - 1).unwrap().end_byte();
        assert!(
            last_child_end <= decls_end && top.end_byte() > decls_end + 1000,
            "precondition: the root's trailing gap ({last_child_end}, {:?})",
            top.byte_range()
        );
        let flat = super::FlatTree::parse(&src);
        let mut leaves = flat.root().leaf_locator();
        for p in decls_end + 1..decls_end + 1001 {
            assert!(leaves.leaf_at(p).is_none(), "{p} lies in the gap");
        }
        assert_eq!(leaves.descents, 1, "descents for 1,000 offsets in one gap");
    }

    /// ENG-119 review r1 (sol): finding the comments of a wide file costs about one walk.
    /// 20,000 `//` lines sit before the first declaration, all children of the root; a
    /// lookup from the root per comment steps over the comments before it each time
    /// (quadratic: ~2e8 sibling steps here). Timed against the whole-tree walk on the
    /// same tree, best of 5, with a wide bound. Break: look each comment up from the
    /// root again -> fails.
    #[test]
    fn comment_lookup_is_linear_in_a_wide_file() {
        let mut src = String::new();
        for i in 0..20_000 {
            src.push_str(&format!("// line {i} // and /* more */\n"));
        }
        src.push_str(
            "codeunit 50105 \"Wide\"\n{\n    procedure P() // x\n    begin\n    end;\n}\n",
        );
        let tree = super::FlatTree::parse(&src);
        let root = tree.root();
        let best = |f: &dyn Fn() -> usize| {
            (0..5)
                .map(|_| {
                    let t = std::time::Instant::now();
                    assert_eq!(f(), 20_001, "precondition: every comment");
                    t.elapsed()
                })
                .min()
                .unwrap()
        };
        let walk = best(&|| root.descendants_of_kinds(&super::COMMENT_KINDS).len());
        let scan = best(&|| super::comment_nodes(root, &src).len());
        assert!(
            scan <= walk * 10 + std::time::Duration::from_millis(20),
            "comment scan {scan:?} against the walk {walk:?}"
        );
        eprintln!("comment scan {scan:?} against the walk {walk:?}");
    }

    /// Find the first `Case` statement in a parsed file.
    fn first_case(
        af: &crate::ir::AlFile,
    ) -> (&[crate::ir::CaseBranch], Option<crate::ir::BlockId>) {
        for s in af.ir.iter_stmts() {
            if let StmtKind::Case {
                branches,
                else_block,
                ..
            } = &s.kind
            {
                return (branches, *else_block);
            }
        }
        panic!("no Case statement lowered");
    }

    /// ENG-1186: a split header is one object per arm when the arms name different bases, and one
    /// object when they name the same one, with or without its namespace.
    #[test]
    fn a_split_header_is_an_object_per_base() {
        let bases = |arms: &[&str]| {
            let mut src = String::new();
            for (i, base) in arms.iter().enumerate() {
                let directive = ["#if A", "#elif B", "#elif C"][i];
                src += &format!("{directive}\ntableextension 50110 E extends {base}\n");
            }
            src += "#endif\n{\n    procedure P()\n    begin\n    end;\n}\n";
            let of = |o: &crate::ir::ObjectDecl| {
                assert_eq!(o.routines.len(), 1, "{src}");
                (
                    o.extends_target.clone().unwrap(),
                    o.extends_namespace.clone(),
                )
            };
            parse(&src).objects.iter().map(of).collect::<Vec<_>>()
        };
        let row = |t: &str, ns: Option<&str>| (t.to_string(), ns.map(str::to_string));
        let sales = Some("Microsoft.Sales");
        assert_eq!(bases(&["T1", "T2"]), [row("T1", None), row("T2", None)]);
        assert_eq!(bases(&["T1", "\"t1\""]), [row("T1", None)]);
        assert_eq!(bases(&["Microsoft.Sales.T1", "T1"]), [row("T1", sales)]);
        assert_eq!(bases(&["T1", "Microsoft.Sales.T1"]), [row("T1", sales)]);
        assert_eq!(
            bases(&["Microsoft.Sales.T1", "Other.T1"]),
            [row("T1", sales), row("T1", Some("Other"))]
        );
        // The bare name may be either of the two others.
        assert_eq!(bases(&["T1", "Microsoft.Sales.T1", "Other.T1"]).len(), 3);
        // ENG-1201: whether every build has the namespace.
        for (arms, some_builds) in [
            (["T1", "Microsoft.Sales.T1"], true),
            (["Microsoft.Sales.T1", "T1"], true),
            (["Microsoft.Sales.T1", "Microsoft.Sales.\"T1\""], false),
            (["T1", "\"T1\""], false),
        ] {
            let [a, b] = arms;
            let src = format!(
                "#if A\ntableextension 50110 E extends {a}\n#else\ntableextension 50110 E extends {b}\n#endif\n{{\n}}\n"
            );
            let [o] = parse(&src).objects.try_into().unwrap();
            assert_eq!(o.extends_namespace_in_some_builds, some_builds, "{src}");
        }
    }

    /// ENG-1201: a header split across `#if` arms says every name the object has in some build.
    #[test]
    fn a_split_header_keeps_its_other_names() {
        for (arms, others) in [(["T", "\"T New\""], &["T New"][..]), (["T", "\"t\""], &[])] {
            let [a, b] = arms;
            let src = format!("#if A\ntable 50110 {a}\n#else\ntable 50110 {b}\n#endif\n{{\n}}\n");
            let [o] = parse(&src).objects.try_into().unwrap();
            assert_eq!(o.name, "T", "{src}");
            assert_eq!(o.other_names, others, "{src}");
        }
    }

    /// S9.0e: a header split across `#if` arms takes its first header's kind
    /// (System Application's `enum 8889 "Email Connector"` was lowered as a
    /// Codeunit).
    #[test]
    fn split_declaration_takes_its_headers_kind() {
        let src = "#if not CLEAN26
enum 8889 \"Email Connector\" implements \"A\", \"B\"
#else
enum 8889 \"Email Connector\" implements \"A\"
#endif
{
    Extensible = true;
    value(0; X) { }
}
                   #if not CLEAN27
table 50000 \"T One\"
#else
table 50000 \"T Two\"
#endif
{
    fields { field(1; A; Integer) { } }
}
";
        let af = parse(src);
        let kinds: Vec<_> = af
            .objects
            .iter()
            .map(|o| (o.kind, o.id, o.name.clone()))
            .collect();
        assert_eq!(
            kinds,
            vec![
                (
                    crate::ir::ObjectKind::Enum,
                    Some(8889),
                    "Email Connector".to_string()
                ),
                (
                    crate::ir::ObjectKind::Table,
                    Some(50000),
                    "T One".to_string()
                ),
            ]
        );
    }

    /// S9.0e: an XmlPort `tableelement(Name; Table)` is collected like a report
    /// dataitem, at any nesting depth.
    #[test]
    fn xmlport_table_elements_are_collected() {
        let src = "xmlport 50002 X
{
    schema
    {
        textelement(Root)
        {
            tableelement(Elem; T)
            {
                tableelement(\"Inner Line\"; \"Sales Line\") { }
            }
            textelement(Other) { }
        }
    }
}
";
        let af = parse(src);
        assert_eq!(
            af.objects[0].dataitems,
            vec![
                ("Elem".to_string(), "T".to_string()),
                ("Inner Line".to_string(), "Sales Line".to_string())
            ]
        );
    }

    /// B6: the dataset items keep each XmlPort table element's `AutoSave`,
    /// `AutoUpdate`, `AutoReplace` and `UseTemporary` as the value every build
    /// gives it: the AL default when not written, `None` when `#if` arms make
    /// builds disagree (a property in one arm alone keeps the default in the
    /// build that takes no arm). A nested element's properties are its own.
    #[test]
    fn dataset_items_keep_their_properties_per_build() {
        let src = "xmlport 50003 X
{
    schema
    {
        textelement(Root)
        {
            tableelement(Plain; T)
            {
                tableelement(NoSave; U)
                {
                    AutoSave = false;
                    AutoReplace = true;
                }
            }
            tableelement(Armed; T)
            {
#if CLEAN
                AutoSave = false;
#endif
                UseTemporary = true;
            }
        }
    }
}
query 50004 Q
{
    elements
    {
        dataitem(QItem; T)
        {
            column(K; K) { }
        }
    }
}
";
        let af = parse(src);
        let items = |o: usize| -> Vec<_> {
            af.objects[o]
                .dataset_items
                .iter()
                .map(|d| {
                    (
                        d.kind,
                        d.name.clone(),
                        d.table.clone(),
                        d.use_temporary,
                        d.auto_save,
                        d.auto_update,
                        d.auto_replace,
                    )
                })
                .collect()
        };
        use crate::ir::DatasetItemKind::{QueryDataitem, XmlPortTableElement};
        let t = |s: &str| s.to_string();
        assert_eq!(
            items(0),
            vec![
                (
                    XmlPortTableElement,
                    t("Plain"),
                    t("T"),
                    Some(false),
                    Some(true),
                    Some(false),
                    Some(false)
                ),
                (
                    XmlPortTableElement,
                    t("NoSave"),
                    t("U"),
                    Some(false),
                    Some(false),
                    Some(false),
                    Some(true)
                ),
                (
                    XmlPortTableElement,
                    t("Armed"),
                    t("T"),
                    Some(true),
                    None,
                    Some(false),
                    Some(false)
                ),
            ]
        );
        assert_eq!(
            items(1),
            vec![(
                QueryDataitem,
                t("QItem"),
                t("T"),
                Some(false),
                Some(false),
                Some(false),
                Some(false)
            )]
        );
    }

    /// S9.0e: `if C then begin` split across `#if` (`preproc_split_if_then_begin`,
    /// real code in Base Application's SalesPost) keeps `C` as the `if` condition. It
    /// used to be lowered through the statement dispatcher, a phantom statement call.
    #[test]
    fn split_if_then_begin_keeps_its_condition() {
        let src = "codeunit 50000 T
{
    procedure P()
    begin
        if not IsHandled then
#if not CLEAN27
            if SalesLine.Quantity <> 0 then begin
                Foo();
#endif
                Bar();
#if not CLEAN27
            end;
#endif
    end;
}
";
        let af = parse(src);
        let member_is_quantity = |id: crate::ir::ExprId| matches!(&af.ir.expr(id).kind, ExprKind::Member { member, .. } if member == "Quantity");
        let mut split_if = 0;
        for st in af.ir.iter_stmts() {
            match &st.kind {
                StmtKind::Call(e) => {
                    if let ExprKind::Call { function, .. } = &af.ir.expr(*e).kind {
                        assert!(
                            !member_is_quantity(*function),
                            "phantom call on the condition"
                        );
                    }
                }
                StmtKind::If {
                    cond, then_block, ..
                } => {
                    if let ExprKind::Binary { lhs, .. } = &af.ir.expr(*cond).kind
                        && member_is_quantity(*lhs)
                    {
                        split_if += 1;
                        // Foo and Bar, plus ENG-14's untrusted marker (the arm
                        // boundaries of this cond-only head are lost).
                        let items = &af.ir.block(*then_block).items;
                        let calls = items
                            .iter()
                            .filter(|i| {
                                matches!(i, crate::ir::BlockItem::Stmt(s)
                                if matches!(af.ir.stmt(*s).kind, StmtKind::Call(_)))
                            })
                            .count();
                        let unknowns = items
                            .iter()
                            .filter(|i| {
                                matches!(i, crate::ir::BlockItem::Stmt(s)
                                if matches!(af.ir.stmt(*s).kind, StmtKind::Unknown))
                            })
                            .count();
                        assert_eq!((calls, unknowns), (2, 1), "Foo and Bar, and the marker");
                    }
                }
                _ => {}
            }
        }
        assert_eq!(split_if, 1);
    }

    /// S9.0c: the ternary, `is`/`as` and the list literal are real expressions whose
    /// sub-expressions are linked, not an opaque `Unknown` with unlinked children
    /// (which lost every call inside them).
    #[test]
    fn ternary_typeop_and_list_link_their_operands() {
        let src = "codeunit 50000 T
{
    procedure P()
    var
        A: Integer;
        O: Codeunit Y;
    begin
        A := IsOn() ? GetA() : GetB(1);
        if A in [GetA(), /* c */ 2] then;
        if GetI() is \"Y\" then;
        O := GetI() as Y;
    end;
}
";
        let af = parse(src);
        let callee = |id: crate::ir::ExprId| match &af.ir.expr(id).kind {
            ExprKind::Call { function, .. } => match &af.ir.expr(*function).kind {
                ExprKind::Identifier(n) => n.clone(),
                _ => panic!("callee is not an identifier"),
            },
            _ => panic!("not a call: {}", af.ir.expr(id).origin.kind_text()),
        };
        let mut seen = Vec::new();
        for e in af.ir.iter_exprs() {
            match &e.kind {
                ExprKind::Ternary {
                    cond,
                    then_value,
                    else_value,
                } => seen.push(format!(
                    "ternary {} {} {}",
                    callee(*cond),
                    callee(*then_value),
                    callee(*else_value)
                )),
                ExprKind::TypeOp { op, value, ty } => {
                    seen.push(format!("{op:?} {} {ty}", callee(*value)));
                }
                ExprKind::List(items) => {
                    let first = callee(items[0]);
                    let second = matches!(
                        &af.ir.expr(items[1]).kind,
                        ExprKind::Literal(Literal::Int(n)) if n == "2"
                    );
                    seen.push(format!("list {first} {second} {}", items.len()));
                }
                ExprKind::Unknown => panic!("Unknown at {:?}", e.origin.kind_text()),
                _ => {}
            }
        }
        seen.sort();
        assert_eq!(
            seen,
            vec![
                "As GetI Y".to_string(),
                "Is GetI \"Y\"".to_string(),
                "list GetA true 2".to_string(),
                "ternary IsOn GetA GetB".to_string(),
            ]
        );
    }

    /// Regression for the case-pattern field-pollution grammar fix: `case 1, 2:` must
    /// yield TWO value patterns (the `,` separator is NOT a pattern), and lowering must
    /// not panic / emit Unknown on the comma. Pre-fix, `field('pattern', …)` spread over
    /// the inlined `,` tokens and `children_by_field("pattern")` returned anonymous commas.
    #[test]
    fn comma_case_pattern_yields_two_named_patterns_no_comma() {
        let src = r#"
codeunit 50000 T
{
    procedure P(I: Integer)
    begin
        case I of
            1, 2:
                Foo();
            3:
                Bar();
            else
                Baz();
        end;
    end;
}
"#;
        let af = parse(src);
        let (branches, else_block) = first_case(&af);
        assert_eq!(branches.len(), 2, "two value branches (1,2 and 3)");
        assert_eq!(branches[0].patterns.len(), 2, "`1, 2:` → two patterns");
        assert_eq!(branches[1].patterns.len(), 1, "`3:` → one pattern");
        assert!(else_block.is_some(), "else branch present");
        // Both patterns of branch 0 are integer literals — never a comma token.
        for &p in &branches[0].patterns {
            assert!(
                matches!(af.ir.expr(p).kind, ExprKind::Literal(Literal::Int(_))),
                "expected Int literal pattern"
            );
        }
        // No Unknown exprs anywhere in this clean snippet.
        assert!(
            af.ir
                .iter_exprs()
                .all(|e| !matches!(e.kind, ExprKind::Unknown)),
            "no Unknown exprs"
        );
    }

    /// `X in [..]` as a case pattern now binds the `pattern` field to a SINGLE named
    /// `in_expression` node, instead of the old inline `seq` that spread `left` /
    /// `operator` / `right` fields onto the branch. So the branch has exactly ONE
    /// pattern (not three), and lowering does not panic. (Call-result/boolean arg
    /// typing plan, Task 3: `in_expression` is now MODELED as `ExprKind::Binary{op:
    /// BinaryOp::In, ..}` — same as the other four comparison/logical RawKinds — so
    /// this pattern lowers to a real `Binary` node, not `Unknown`; the previously-
    /// documented "separate, pre-existing modeling gap" is closed.)
    #[test]
    fn in_expression_case_pattern_is_a_single_pattern() {
        let src = r#"
codeunit 50001 T
{
    procedure P(I: Integer): Boolean
    begin
        case true of
            I in [1, 2, 3]:
                exit(true);
            else
                exit(false);
        end;
    end;
}
"#;
        let af = parse(src);
        let (branches, _else) = first_case(&af);
        assert_eq!(branches.len(), 1, "one value branch (the `in` pattern)");
        assert_eq!(
            branches[0].patterns.len(),
            1,
            "`I in [..]:` is a single pattern, not left/op/right"
        );
    }

    /// A scoped member-trigger name (`Object::Member`) lowers to the FULL qualified
    /// name. Pre-fix, `_trigger_name` was an inlined `seq(id, '::', id)` so the `name`
    /// field was `multiple:true` over the `::` token, and `field("name")` returned only
    /// the object half (`UserTours`), silently dropping the member.
    #[test]
    fn member_trigger_name_lowers_to_qualified_name() {
        let src = r#"
codeunit 50000 T
{
    trigger UserTours::ShowTourWizard()
    begin
    end;
}
"#;
        let af = parse(src);
        let routine = af
            .objects
            .iter()
            .flat_map(|o| &o.routines)
            .find(|r| matches!(r.kind, crate::ir::RoutineKind::Trigger))
            .expect("a trigger routine");
        assert_eq!(routine.name, "UserTours::ShowTourWizard");
    }

    /// Dataitem-receivers plan, Task 1: `modify_modification` carries the
    /// modified member's name in its `target` field, not `name`
    /// (`RawModifyModification` has no `name()` accessor). Pre-fix, a
    /// trigger nested in `dataset { modify(X) { trigger .. } }` lost BOTH
    /// `enclosing_member` and any path to `dataitem_source_table` — the
    /// lowerer's generic Name-based member-wrapper gate never recognized the
    /// node at all. A report `dataset` `modify()` must ALSO set
    /// `in_dataset_modify_context = true` (the confirmed-dataset-context
    /// signal the resolver's fallback requires).
    #[test]
    fn modify_modification_target_becomes_enclosing_member_and_sets_dataset_context() {
        let src = r#"
report 50100 T
{
    dataset
    {
        modify(BaseDataitem)
        {
            trigger OnAfterGetRecord()
            begin
            end;
        }
    }
}
"#;
        let af = parse(src);
        let routine = af
            .objects
            .iter()
            .flat_map(|o| &o.routines)
            .find(|r| r.name.eq_ignore_ascii_case("OnAfterGetRecord"))
            .expect("the trigger nested in modify() must still be lowered");
        let (member_name, _origin) = routine
            .enclosing_member
            .as_ref()
            .expect("modify()'s Target must populate enclosing_member");
        assert_eq!(member_name, "BaseDataitem");
        assert!(
            routine.in_dataset_modify_context,
            "a dataset modify() must set the confirmed dataset-context flag"
        );
    }

    /// REQUESTPAGE ISOLATION (binding, dataitem-receivers plan round-1
    /// addendum): a `modify()` nested inside `requestpage { layout { .. } }`
    /// still gets its `enclosing_member` populated (the Target-field fix is
    /// general, not dataset-specific), but `in_dataset_modify_context` MUST
    /// stay `false` — this is NOT a report dataset `modify()`, and the
    /// resolver's dataitem-map fallback must never fire for it.
    #[test]
    fn modify_modification_inside_requestpage_never_sets_dataset_context() {
        let src = r#"
report 50101 T
{
    requestpage
    {
        layout
        {
            modify(SomeField)
            {
                trigger OnValidate()
                begin
                end;
            }
        }
    }
}
"#;
        let af = parse(src);
        let routine = af
            .objects
            .iter()
            .flat_map(|o| &o.routines)
            .find(|r| r.name.eq_ignore_ascii_case("OnValidate"))
            .expect("the trigger nested in the requestpage modify() must still be lowered");
        let (member_name, _origin) = routine
            .enclosing_member
            .as_ref()
            .expect("modify()'s Target must populate enclosing_member even outside dataset");
        assert_eq!(member_name, "SomeField");
        assert!(
            !routine.in_dataset_modify_context,
            "a requestpage/layout modify() must NEVER set dataset context"
        );
    }

    /// Task 1 review-fix pin (undescribed/untested finding): the
    /// `RawKind::ModifyModification` arm added to `collect_routines` is
    /// GLOBAL — it fires for ANY `modify()` block regardless of enclosing
    /// object kind, not only a report `dataset`/`requestpage`. A
    /// TableExtension's `fields { modify(Field) { trigger .. } }` is the
    /// most common real-world shape this touches. `enclosing_member` must
    /// populate (the Target-field fix is general), but
    /// `in_dataset_modify_context` must stay `false` — `dataset_ctx` is only
    /// ever forced `true` descending into a report `DatasetSection`/
    /// `ReportDataitem`, neither of which a TableExtension's `fields`
    /// section is — so the resolver's dataitem-map fallback correctly never
    /// fires here (inert on CDO, verified by the Task 1 CDO re-measure; this
    /// test pins the lowering behavior the resolver's inertness depends on).
    #[test]
    fn modify_modification_in_tableextension_fields_populates_member_not_dataset_context() {
        let src = r#"
tableextension 50100 "T Ext" extends Customer
{
    fields
    {
        modify(Name)
        {
            trigger OnBeforeValidate()
            begin
            end;
        }
    }
}
"#;
        let af = parse(src);
        let routine = af
            .objects
            .iter()
            .flat_map(|o| &o.routines)
            .find(|r| r.name.eq_ignore_ascii_case("OnBeforeValidate"))
            .expect(
                "the trigger nested in the TableExtension field modify() must still be lowered",
            );
        let (member_name, _origin) = routine
            .enclosing_member
            .as_ref()
            .expect("modify()'s Target must populate enclosing_member outside Report objects too");
        assert_eq!(member_name, "Name");
        assert!(
            !routine.in_dataset_modify_context,
            "a TableExtension field modify() must never set report dataset context"
        );
    }

    /// A dataitem trigger's `dataitem_source_table` (the direct, non-fallback
    /// path) is unaffected by the `modify()` fix — sanity guard against
    /// regressing the existing mechanism while adding the new one.
    #[test]
    fn report_dataitem_trigger_still_carries_dataitem_source_table_directly() {
        let src = r#"
report 50102 T
{
    dataset
    {
        dataitem(Cust; Customer)
        {
            trigger OnAfterGetRecord()
            begin
            end;
        }
    }
}
"#;
        let af = parse(src);
        let routine = af
            .objects
            .iter()
            .flat_map(|o| &o.routines)
            .find(|r| r.name.eq_ignore_ascii_case("OnAfterGetRecord"))
            .expect("the dataitem trigger must be lowered");
        assert_eq!(routine.dataitem_source_table(), Some("Customer"));
        assert!(
            !routine.in_dataset_modify_context,
            "a real dataitem(...) trigger is not a modify() member — the flag stays false"
        );
    }

    /// Issue #41, T1: an ACTION modification (`actions { modify(X) { trigger
    /// … } }`) is the second member wrapper whose name lives in `target`
    /// rather than `name`. Pre-fix the trigger had no `enclosing_member` at
    /// all, so two sibling action `modify()` blocks each declaring
    /// `OnAfterAction()` minted the SAME stable routine id.
    ///
    /// The `origin.kind_text()` assert is the ONE executable join between this
    /// lowerer test and the hand-stated `is_page_action_wrapper` test in
    /// `src/engine/root_classification.rs`: the classifier reads exactly this
    /// string (via `enclosing_member_range.syntax_kind`) to derive
    /// `page-action`. Without it, pointing `origin_of` at the trigger's own
    /// node instead of the wrapper would silently revert the classify half
    /// while every other assert here still passed.
    #[test]
    fn modify_action_modification_target_becomes_enclosing_member() {
        let src = r#"
pageextension 50110 "P Ext" extends "Customer Card"
{
    actions
    {
        modify(MyAction)
        {
            trigger OnAfterAction()
            begin
            end;
        }
    }
}
"#;
        let af = parse(src);
        let routine = af
            .objects
            .iter()
            .flat_map(|o| &o.routines)
            .find(|r| r.name.eq_ignore_ascii_case("OnAfterAction"))
            .expect("the trigger nested in the action modify() must still be lowered");
        let (member_name, origin) = routine
            .enclosing_member
            .as_ref()
            .expect("an action modify()'s Target must populate enclosing_member");
        assert_eq!(member_name, "MyAction");
        assert_eq!(
            origin.kind_text(),
            "modify_action_modification",
            "the origin must be the WRAPPER's node — this string is what \
             root_classification::is_page_action_wrapper matches on"
        );
        // Cheap regression catch, NOT a pin of the ModifyModification-only kind
        // gate: `dataset_ctx` is false throughout a pageextension by
        // construction, so this would hold whatever that gate said.
        assert!(
            !routine.in_dataset_modify_context,
            "an actions-section modify() is never report-dataset context"
        );
    }

    /// Issue #41, T2: the IR layer strips only the OUTER quote pair
    /// (`ident_text`). Doubled-quote unescaping (`""` → `"`) happens later, in
    /// `ir_walk::ir_enclosing_member` (that is the L3/analyzer path; the program
    /// engine's `source_routine_node_id` folds the RAW, still-escaped text into
    /// `RoutineNodeId` — pre-existing for every quoted wrapper, not this issue's). This test pins that boundary rather
    /// than blurring it — asserting the fully unescaped name here would move
    /// the contract one layer down and make the engine's own unescape a no-op
    /// nobody notices losing.
    #[test]
    fn modify_action_modification_quoted_target_keeps_inner_escapes() {
        let src = r#"
pageextension 50111 "P Ext" extends "Customer Card"
{
    actions
    {
        modify("My ""Q"" Action")
        {
            trigger OnAfterAction()
            begin
            end;
        }
    }
}
"#;
        let af = parse(src);
        let routine = af
            .objects
            .iter()
            .flat_map(|o| &o.routines)
            .find(|r| r.name.eq_ignore_ascii_case("OnAfterAction"))
            .expect("the trigger nested in the quoted action modify() must be lowered");
        let (member_name, _origin) = routine
            .enclosing_member
            .as_ref()
            .expect("a quoted Target must populate enclosing_member");
        assert_eq!(
            member_name, r#"My ""Q"" Action"#,
            "outer quotes stripped, inner doubled quotes still escaped at the IR layer"
        );
    }

    /// Issue #41, T3 — the CONTROL that keeps the `target` fallback scoped to
    /// the two `modify_*` kinds. An `add*`/`move*` wrapper's `target` is an
    /// anchor or a container, never the declaring member of a routine in its
    /// body, so widening BOTH the wrapper arm and this fallback to that family
    /// would invent a member here. Widening the FALLBACK alone invents nothing
    /// and leaves this test green: `collect_routines` never passes an `add*`
    /// node as `member` (the generic arm needs a `name` field, which that
    /// family has not), so the fallback is unreachable for them. What this
    /// control pins is the PAIR — which is why the proof for it had to patch
    /// both sites.
    ///
    /// PARSE-SHAPE CONTRACT, deliberately not compilable AL: a real
    /// `addlast(X)` body declares `action(Y)` blocks and the trigger lives in
    /// one of those. Do NOT "correct" this fixture into
    /// `addlast(X) { action(Y) { trigger … } }` — the inner
    /// `action_declaration` has a `name` field, so the ordinary name gate
    /// makes IT the member and the test passes under the very widening it is
    /// supposed to catch. The grammar admits a `trigger_declaration` as a
    /// DIRECT child of `addlast_action_modification`'s body (verified with a
    /// real `tree-sitter parse`, v4.4.0), and only that un-shadowed shape can
    /// fail.
    #[test]
    fn addlast_action_modification_target_is_not_an_enclosing_member() {
        let src = r#"
pageextension 50112 "P Ext" extends "Customer Card"
{
    actions
    {
        addlast(Processing)
        {
            trigger OnDirect()
            begin
            end;
        }
    }
}
"#;
        let af = parse(src);
        let routine = af
            .objects
            .iter()
            .flat_map(|o| &o.routines)
            .find(|r| r.name.eq_ignore_ascii_case("OnDirect"))
            .expect("the trigger directly in the addlast() body must be lowered");
        assert_eq!(
            routine.enclosing_member, None,
            "an add*/move* target is an anchor or a container — never the \
             declaring member of a routine in its body"
        );
    }

    /// Issue #41, T4: a malformed `modify()` still parses, with a PRESENT,
    /// zero-width `target` node. Taking its text verbatim would mint
    /// `Some("")`, which takes the discriminated arm of
    /// `to_stable_routine_id_from_parts` and gives the routine a different,
    /// meaningless stable id from the same routine with no member at all. The
    /// `routines.len()` assert keeps the test non-vacuous: a future parse
    /// change that dropped the routine entirely would otherwise satisfy the
    /// `None` on its own.
    #[test]
    fn empty_action_modify_target_degrades_to_no_member() {
        let src = r#"
pageextension 50113 "P Ext" extends "Customer Card"
{
    actions
    {
        modify()
        {
            trigger OnAfterAction()
            begin
            end;
        }
    }
}
"#;
        let af = parse(src);
        let routines: Vec<_> = af.objects.iter().flat_map(|o| &o.routines).collect();
        assert_eq!(routines.len(), 1, "the trigger must still be lowered");
        assert_eq!(
            routines[0].enclosing_member, None,
            "a zero-width target must degrade to None, never Some(\"\")"
        );
    }

    /// Issue #56: pins the corrected claim. A zero-width member name (`modify()`,
    /// `action()`) is tree-sitter recovery, so the file is `Recovered`; an empty
    /// QUOTED name (`action("")`) is the shape that genuinely parses `Clean`.
    #[test]
    fn zero_width_member_names_are_recovered_but_empty_quoted_name_is_clean() {
        use crate::ir::ParseStatus;
        let modify = r#"
pageextension 50113 "P Ext" extends "Customer Card"
{
    actions
    {
        modify()
        {
            trigger OnAfterAction()
            begin
            end;
        }
    }
}
"#;
        let action = r#"
page 50116 P
{
    actions
    {
        area(Processing)
        {
            action()
            {
                trigger OnAction()
                begin
                end;
            }
        }
    }
}
"#;
        let quoted = action.replace("action()", "action(\"\")");
        assert_ne!(quoted, action, "the replace must apply");
        assert_eq!(parse(modify).parse_status, ParseStatus::Recovered);
        assert_eq!(parse(action).parse_status, ParseStatus::Recovered);
        assert_eq!(parse(&quoted).parse_status, ParseStatus::Clean);
    }

    /// Issue #41, T5: the twin of T4 for the OTHER wrapper kind. One shared
    /// guard covers both, so both are pinned — a per-kind copy of the filter
    /// would pass T4 alone.
    #[test]
    fn empty_dataset_modify_target_degrades_to_no_member() {
        let src = r#"
report 50114 T
{
    dataset
    {
        modify()
        {
            trigger OnAfterGetRecord()
            begin
            end;
        }
    }
}
"#;
        let af = parse(src);
        let routines: Vec<_> = af.objects.iter().flat_map(|o| &o.routines).collect();
        assert_eq!(routines.len(), 1, "the trigger must still be lowered");
        assert_eq!(
            routines[0].enclosing_member, None,
            "a zero-width target must degrade to None, never Some(\"\")"
        );
    }

    /// Issue #41 final panel (I1): the `in_dataset_modify_context` gate at the
    /// top of this file says, in a COMMENT, that it is deliberately
    /// `ModifyModification`-only and must not be folded into a shared
    /// modify-wrapper predicate. This test is what makes that executable.
    ///
    /// The shape is grammar-reachable and parses CLEAN (verified with
    /// `tree-sitter parse`: no `ERROR`, no `MISSING`): a `modify_modification`
    /// body is a `declaration_body`, which admits an `actions_section`. So
    /// `dataset_ctx` is `true` all the way down to the inner action modify.
    /// Fold the two kinds into one predicate and the flag flips to `true`,
    /// and the resolver's dataitem-map fallback starts looking an ACTION name
    /// up among dataitems -- binding the trigger's implicit `Rec` to whatever
    /// dataitem happens to share that name. Silent when it fires, so a test
    /// rather than a comment.
    ///
    /// The enclosing-member assert also pins the (correct) behaviour change
    /// this shape saw: before the action wrapper was captured, the trigger
    /// inherited `modify(Cust)`; now it is the action it is really in.
    ///
    /// PARSE-SHAPE CONTRACT: grammar-admitted, not compilable AL (a plain
    /// `report` has no dataset `modify()`, and a dataset modify has no actions
    /// section). Keep the nesting — it IS the test. Changing `report` to
    /// `reportextension` would preserve the discrimination; removing the
    /// `actions` nesting would contradict the test's own name and quietly
    /// delete the guard.
    #[test]
    fn action_modify_nested_in_a_dataset_modify_is_not_dataset_context() {
        let src = r#"
report 50115 T
{
    dataset
    {
        modify(Cust)
        {
            trigger OnPreDataItem()
            begin
            end;

            actions
            {
                modify(SomeAction)
                {
                    trigger OnAfterGetRecord()
                    begin
                    end;
                }
            }
        }
    }
}
"#;
        let af = parse(src);
        let all: Vec<_> = af.objects.iter().flat_map(|o| &o.routines).collect();
        assert_eq!(all.len(), 2, "both triggers must be lowered");

        // PRECONDITION, asserted rather than assumed: the sibling trigger sits
        // directly in the DATASET modify, so dataset context is genuinely true
        // at this depth. Without it, a future change that forced the flag off
        // at `actions_section` would make the assertion below vacuous and this
        // guard would stop guarding while staying green.
        let sibling = all
            .iter()
            .find(|r| r.name.eq_ignore_ascii_case("OnPreDataItem"))
            .expect("the dataset modify()'s own trigger must be lowered");
        assert!(
            sibling.in_dataset_modify_context,
            "precondition: a trigger directly in a dataset modify() IS dataset context"
        );

        let nested = all
            .iter()
            .find(|r| r.name.eq_ignore_ascii_case("OnAfterGetRecord"))
            .expect("the nested action trigger must be lowered");
        let (member_name, _origin) = nested
            .enclosing_member
            .as_ref()
            .expect("the INNER action modify is the enclosing member");
        assert_eq!(
            member_name, "SomeAction",
            "the innermost member wrapper wins, not the outer dataset modify()"
        );
        assert!(
            !nested.in_dataset_modify_context,
            "an ACTIONS-section modify is never report-dataset context, however it is \
             nested -- if this fails, the `in_dataset_modify_context` gate has been \
             widened to both modify kinds"
        );
    }

    /// Issue #41 final panel (N1): the empty-name guard is a `.filter` on the
    /// WHOLE `enclosing_member`, so it covers the `name` path as well as the
    /// `target` path. T4/T5 only reach it through `target`; this reaches it
    /// through `name`, so moving the filter back inside the `target`
    /// `or_else` fails here and nowhere else.
    ///
    /// `action()` with no name is tree-sitter error recovery (issue #56): a hidden
    /// MISSING keyword under the `identifier` alias gives `name: (identifier
    /// [r,c]-[r,c])`, zero width. `has_error()` is true and the file is `Recovered`
    /// (see `zero_width_member_names_are_recovered_but_empty_quoted_name_is_clean`).
    /// The degrade to `None` has to happen here regardless: `Some("")` would take
    /// the discriminated arm of `to_stable_routine_id_from_parts` and mint a
    /// meaningless id, and the routine itself is not marked `parse_incomplete`.
    #[test]
    fn empty_action_declaration_name_degrades_to_no_member() {
        let src = r#"
page 50116 P
{
    actions
    {
        area(Processing)
        {
            action()
            {
                trigger OnAction()
                begin
                end;
            }
        }
    }
}
"#;
        let af = parse(src);
        let routines: Vec<_> = af.objects.iter().flat_map(|o| &o.routines).collect();
        assert_eq!(routines.len(), 1, "the trigger must still be lowered");
        assert_eq!(
            routines[0].enclosing_member, None,
            "a zero-width `name` must degrade to None, never Some(\"\") -- the filter must \
             stay on the whole enclosing_member, not inside the target fallback"
        );
    }

    // -----------------------------------------------------------------------
    // Task 3 (preprocessor foundations plan): union-read pins + the two
    // flat-loop fixes (properties, implements) + the ParseStatus::Recovered
    // diagnostic fixture.
    // -----------------------------------------------------------------------

    /// The base union-read pin: a procedure declared inside a `#if
    /// UNDEFINED_SYMBOL .. #endif` branch (never true for any real build) is
    /// STILL lowered into `ObjectDecl.routines` — `is_preproc_wrapper`'s
    /// descent is unconditional, it never evaluates the condition. Documents
    /// the honest superset semantics: sound for an absence proof ("not found
    /// anywhere in the union" implies "absent from every build"), but this
    /// specific routine is NOT proof the call is reachable in any actual
    /// compiled build (see `is_preproc_wrapper`'s doc).
    #[test]
    fn preproc_undefined_branch_procedure_still_lowered_union_read() {
        let src = r#"
codeunit 50200 "Union Read"
{
    procedure Caller()
    begin
        Foo();
    end;

#if NEVER_DEFINED_SYMBOL
    procedure Foo()
    begin
    end;
#endif
}
"#;
        let af = parse(src);
        let names: Vec<&str> = af
            .objects
            .iter()
            .flat_map(|o| &o.routines)
            .map(|r| r.name.as_str())
            .collect();
        assert!(
            names.iter().any(|n| n.eq_ignore_ascii_case("Foo")),
            "a #if-UNDEFINED-branch procedure must still surface in the union-read \
             (sound-for-absence, not-sound-for-reachability); got routines: {names:?}"
        );
        assert!(names.iter().any(|n| n.eq_ignore_ascii_case("Caller")));
    }

    /// Both-arms `#if`/`#else` with DIFFERING signatures yields TWO distinct
    /// `RoutineDecl`s at the al-syntax layer (no dedup happens here at all —
    /// that is a `crate::program` (build.rs) concern, driven by `sig_fp`; see
    /// `preproc_both_arms_distinct_signature_yield_two_unmarked_source_
    /// overloads` / `preproc_same_signature_arms_collapse_to_one_unmarked_
    /// survivor` in `src/program/build.rs`'s test module for that half of the
    /// dedup interplay).
    #[test]
    fn preproc_both_arms_distinct_signature_yield_two_routine_decls() {
        let src = r#"
codeunit 50201 "Both Arms"
{
#if SOME_SYMBOL
    procedure Foo(X: Integer)
    begin
    end;
#else
    procedure Foo(Y: Text)
    begin
    end;
#endif
}
"#;
        let af = parse(src);
        let foos: Vec<_> = af
            .objects
            .iter()
            .flat_map(|o| &o.routines)
            .filter(|r| r.name.eq_ignore_ascii_case("Foo"))
            .collect();
        assert_eq!(
            foos.len(),
            2,
            "both #if/#else arms must lower to distinct RoutineDecls, not one \
             overwriting the other"
        );
        let param_types: Vec<Option<&str>> = foos
            .iter()
            .map(|r| r.params.first().and_then(|p| p.ty.as_deref()))
            .collect();
        assert!(
            param_types.contains(&Some("Integer")),
            "got param types: {param_types:?}"
        );
        assert!(
            param_types.contains(&Some("Text")),
            "got param types: {param_types:?}"
        );
    }

    /// `ObjectDecl::run_objects` (#63): every action's `RunObject`, nested in
    /// groups and `#if` arms, and none from a procedure body or another property.
    #[test]
    fn run_object_properties_collected_from_actions() {
        let src = r#"
page 50203 "Run Objects"
{
    PageType = List;
    CardPageId = "Some Card";
    actions
    {
        area(Navigation)
        {
            group(G)
            {
                action(OpenCard)
                {
                    RunObject = Page "Customer Card";
                }
            }
#if FOO
            action(RunCu)
            {
                RunObject = Codeunit 50100;
            }
#endif
        }
    }
    procedure P()
    begin
    end;
}
"#;
        let af = parse(src);
        assert_eq!(
            af.objects[0].run_objects,
            vec![
                "Page \"Customer Card\"".to_string(),
                "Codeunit 50100".to_string()
            ]
        );
    }

    /// The properties flat-loop fix: a `#if`-wrapped `SourceTable` property
    /// (previously silently dropped by `lower_object`'s flat
    /// `body.named_children()` scan — the ORIGINAL, now-fixed gap) is
    /// captured from BOTH branches. The program layer
    /// (`node_extract::singular_property_value`) is responsible for the
    /// fail-closed conflict degrade this union-read now enables; this test
    /// only pins the lowering-layer union-read itself.
    #[test]
    fn preproc_wrapped_source_table_property_captured_both_branches() {
        let src = r#"
page 50202 "Preproc Prop"
{
#if FOO
    SourceTable = Customer;
#else
    SourceTable = Vendor;
#endif

    layout
    {
    }
}
"#;
        let af = parse(src);
        let props: Vec<&crate::ir::ObjectProperty> = af.objects[0]
            .properties
            .iter()
            .filter(|p| p.name == "sourcetable")
            .collect();
        assert_eq!(
            props.len(),
            2,
            "both #if/#else SourceTable branches must be captured (union-read), \
             not just the first — got: {:?}",
            props.iter().map(|p| &p.value).collect::<Vec<_>>()
        );
        let values: Vec<&str> = props.iter().map(|p| p.value.as_str()).collect();
        assert!(values.contains(&"Customer"));
        assert!(values.contains(&"Vendor"));
    }

    /// Control: a NON-conditional property is unaffected by the fix (sanity
    /// guard against a regression in the common, unconditional case).
    #[test]
    fn plain_source_table_property_still_captured_control() {
        let src = r#"
page 50203 "Plain Prop"
{
    SourceTable = Customer;
    layout
    {
    }
}
"#;
        let af = parse(src);
        let props: Vec<&crate::ir::ObjectProperty> = af.objects[0]
            .properties
            .iter()
            .filter(|p| p.name == "sourcetable")
            .collect();
        assert_eq!(props.len(), 1);
        assert_eq!(props[0].value, "Customer");
    }

    /// The implements flat-loop's defensive descend fix, pinned against the
    /// only grammar-reachable `#if`-conditional `implements` shape
    /// (`preproc_split_declaration` — a whole-object header split): both
    /// branches' interface names are captured (a UNION, never degraded — see
    /// `extract_implements`'s doc for why this is sound without a
    /// program-layer conflict-degrade, unlike `SourceTable`/`TableNo`).
    #[test]
    fn preproc_split_declaration_implements_captured_both_branches() {
        let src = r#"
#if FOO
codeunit 50204 "Preproc Impl" implements IThing
#else
codeunit 50204 "Preproc Impl" implements IOther
#endif
{
}
"#;
        let af = parse(src);
        assert_eq!(af.objects.len(), 1, "one (preproc-split) object");
        let implements = &af.objects[0].implements;
        assert!(
            implements.iter().any(|i| i.eq_ignore_ascii_case("IThing")),
            "got implements: {implements:?}"
        );
        assert!(
            implements.iter().any(|i| i.eq_ignore_ascii_case("IOther")),
            "got implements: {implements:?}"
        );
    }

    /// GRM-05 (grammar 5.4.0, tree-sitter-al #43): an interface's `extends` list
    /// reaches the IR whole: several bases, a namespace-qualified base (its last
    /// segment, as for `implements`), and the names of every arm of an `#if` group in
    /// the list (nested too), in document order. Another object kind's `extends`
    /// (an extension's base object) never lands here. Shapes compiled with alc
    /// 18.0.41 (/work/.al-sem/probes/grm05-iface).
    ///
    /// Mutations (2026-11-19): the `#if`-group descent dropped -> `IGroupA`, `IGroupB`,
    /// `INested` missing (red); `reference_name` replaced by the raw text -> the
    /// qualified base reads `NS.Sub."IQux"` (red); the sort dropped -> the group's names
    /// come after `ILast` (red). Each restored, green. Review (sol): a single-field read
    /// (`field` for `children_by_field`) -> only `IBar` (red); restored, green. A
    /// group as the first entry, an `#elif` arm and a comment on an `#if` line (the
    /// second interface) parse clean and keep every name. No broken list gives an
    /// empty name: the empty-name filter dropped -> `extends ""` gives `""` (red;
    /// the MISSING-name shapes, `extends NS.` and a trailing comma, never reach the
    /// field, so they stayed green); restored, green.
    #[test]
    fn interface_extends_list_is_lowered_with_every_arm() {
        let src = r#"
interface IBaz extends IBar, NS.Sub."IQux",
#if A
    IGroupA,
#if B
    INested,
#endif
#else
    IGroupB,
#endif
    ILast
{
    procedure Baz();
}

interface IFirst extends
#if A // a comment on the directive line
    IOne,
#elif B
    ITwo,
#endif
    IThree
{
}

tableextension 50100 "T Ext" extends Customer
{
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(af.objects.len(), 3, "every object lowered");
        assert_eq!(
            af.objects[0].interface_extends,
            ["IBar", "IQux", "IGroupA", "INested", "IGroupB", "ILast"]
        );
        assert_eq!(af.objects[1].interface_extends, ["IOne", "ITwo", "IThree"]);
        assert!(af.objects[2].interface_extends.is_empty());
        assert_eq!(af.objects[2].extends_target.as_deref(), Some("Customer"));

        for src in [
            "interface IX extends NS.\n{\n}\n",
            "interface IX extends\n{\n}\n",
            "interface IX extends IA,\n{\n}\n",
            "interface IX extends IA, NS.\n{\n}\n",
            "interface IX extends \"\"\n{\n}\n",
        ] {
            for o in &parse(src).objects {
                assert!(
                    o.interface_extends.iter().all(|s| !s.is_empty()),
                    "{src:?}: {:?}",
                    o.interface_extends
                );
            }
        }
    }

    /// GRM-05 (grammar 5.4.0, tree-sitter-al #45): GRM-03's CR-only repros now parse
    /// CLEAN and keep their codeunit, its routine and the code after the CR-ended
    /// `#if`/`#endif` lines or `//` comment (on 5.3.0 each lost its object: the
    /// `#if` repro to one ERROR, the header comment to one clean comment). The CLI
    /// test (`failed_parse_without_object_is_a_parse_warning`) pins the diagnostics;
    /// this pins what reaches the IR.
    #[test]
    fn cr_only_line_ends_keep_the_object_and_its_code() {
        for (what, src, call) in [
            (
                "#if",
                "codeunit 50299 \"C288 CR\"\r{\r    procedure P()\r    begin\r#if X288\r        exit;\r#endif\r        Q();\r    end;\r}\r",
                "Q",
            ),
            (
                "header comment",
                "// header\rcodeunit 50301 \"C Hdr\"\r{\r    procedure P()\r    begin\r        Q();\r    end;\r}\r",
                "Q",
            ),
            (
                "body comment",
                "codeunit 50303 \"C Body\"\r{\r    procedure P()\r    begin\r        // a comment\r        Q();\r    end;\r}\r",
                "Q",
            ),
            (
                "mixed line ends",
                "codeunit 50302 \"C Mixed\"\r{\r    procedure P()\r    begin\r#if X288\r        exit;\r#endif\r        Q();\r    end;\r}\r\n",
                "Q",
            ),
        ] {
            let af = parse(src);
            assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean, "{what}");
            assert_eq!(af.objects.len(), 1, "{what}");
            assert_eq!(af.objects[0].routines.len(), 1, "{what}");
            let body = af.objects[0].routines[0].body.expect("body");
            assert!(call_reachable(&af, body, call), "{what}: {call}() is lost");
        }
    }

    /// The `ParseStatus::Recovered` diagnostic fixture: an unbalanced `#if`
    /// (no matching `#endif`) forces tree-sitter error recovery — the whole
    /// file's `parse_status` must report `Recovered`, the signal
    /// `crate::program`'s Recovered-file diagnostic (count + paths) consumes.
    #[test]
    fn unbalanced_if_directive_yields_recovered_parse_status() {
        let src = r#"
codeunit 50205 "Unbalanced"
{
    procedure Foo()
    begin
#if NEVER_CLOSED
        Bar();
    end;
}
"#;
        let af = parse(src);
        assert_eq!(
            af.parse_status,
            crate::ir::ParseStatus::Recovered,
            "an unbalanced #if must force error recovery, never report Clean"
        );
    }

    // -------------------------------------------------------------------
    // `interface_procedure` lowering (receiver-closure plan, Task 1) —
    // controladdin/interface signature-only procedures were previously
    // INVISIBLE to `RoutineDecl` extraction (a distinct grammar node,
    // `interface_procedure`, that `collect_routines` never matched).
    // -------------------------------------------------------------------

    /// A `controladdin` object's signature-only `procedure` declarations
    /// (no body, no trailing `;`) must be captured as `RoutineDecl`s with
    /// the right name + arity — the "declared procedures" surface Task 1's
    /// closed-if-known `CurrPage.<usercontrol>` gate depends on.
    #[test]
    fn controladdin_procedures_are_lowered_as_routines() {
        let src = r#"
controladdin "Floor.Plan"
{
    RequestedHeight = 320;

    event PlanReady();

    procedure CountDesks()
    procedure StartWidget(firstText: Text; secondText: Text)

    event PlanClosed();

    procedure ClosePlan()
}
"#;
        let af = parse(src);
        assert_eq!(af.objects.len(), 1);
        let obj = &af.objects[0];
        assert_eq!(obj.routines.len(), 3, "three procedures, zero events");
        // No parameters, no `;`, and only the object's `}` after it.
        assert!(
            obj.routines
                .iter()
                .any(|r| r.name.eq_ignore_ascii_case("ClosePlan") && r.params.is_empty()),
            "ClosePlan must be lowered"
        );
        let init = obj
            .routines
            .iter()
            .find(|r| r.name.eq_ignore_ascii_case("StartWidget"))
            .expect("StartWidget must be lowered");
        assert_eq!(init.params.len(), 2, "arity must be captured");
        assert!(init.body.is_none(), "a signature has no body");
        assert!(!init.parse_incomplete);
        let count_desks = obj
            .routines
            .iter()
            .find(|r| r.name.eq_ignore_ascii_case("CountDesks"))
            .expect("CountDesks must be lowered");
        assert_eq!(count_desks.params.len(), 0);
    }

    /// An `event` declaration inside a controladdin is NEVER lowered as a
    /// `RoutineDecl` — events are not AL-callable, and the gate's declared
    /// surface must never accidentally admit one.
    #[test]
    fn controladdin_events_are_never_lowered_as_routines() {
        let src = r#"
controladdin "Floor.Plan"
{
    event OnDeskMoved(deskNo: Text);
    procedure ShowDesk(desk: Text)
}
"#;
        let af = parse(src);
        let obj = &af.objects[0];
        assert!(
            obj.routines
                .iter()
                .all(|r| !r.name.eq_ignore_ascii_case("OnDeskMoved")),
            "an event must never surface as a RoutineDecl: {:?}",
            obj.routines.iter().map(|r| &r.name).collect::<Vec<_>>()
        );
        assert_eq!(obj.routines.len(), 1, "only the procedure lowers");
    }

    /// An `interface` object's signature-only procedures lower identically
    /// (same grammar node, `interface_procedure`) — a bonus fidelity fix,
    /// not itself consumed by any resolver yet (interface dispatch routes
    /// through the implementer's own routine, not the interface's).
    #[test]
    fn interface_procedures_are_lowered_as_routines() {
        let src = r#"
interface "IFoo"
{
    procedure DoThing(x: Integer): Boolean;
}
"#;
        let af = parse(src);
        let obj = &af.objects[0];
        assert_eq!(obj.routines.len(), 1);
        let do_thing = &obj.routines[0];
        assert_eq!(do_thing.name, "DoThing");
        assert_eq!(do_thing.params.len(), 1);
        assert_eq!(
            do_thing.return_type.as_deref(),
            Some("Boolean"),
            "return type must be recovered from the nested interface_procedure_suffix child"
        );
    }

    /// T3 (receiver-closure-and-arg-increments plan): a NAMED return value
    /// (`procedure X() Ret: Record Y`) must capture the binding NAME on
    /// `RoutineDecl.return_name` — previously silently discarded entirely.
    #[test]
    fn named_return_value_binding_is_captured() {
        let src = r#"
codeunit 50100 "My Codeunit"
{
    procedure GetItem() Ret: Record Item
    begin
    end;
}
"#;
        let af = parse(src);
        let obj = &af.objects[0];
        let r = &obj.routines[0];
        assert_eq!(r.return_name(), Some("Ret"));
        assert_eq!(r.return_type.as_deref(), Some("Record Item"));
    }

    /// An anonymous `: Type` return (no binding name) must capture `None` —
    /// never fabricate a name.
    #[test]
    fn anonymous_return_type_has_no_return_name() {
        let src = r#"
codeunit 50100 "My Codeunit"
{
    procedure GetCount(): Integer
    begin
    end;
}
"#;
        let af = parse(src);
        let obj = &af.objects[0];
        let r = &obj.routines[0];
        assert_eq!(r.return_name(), None);
        assert_eq!(r.return_type.as_deref(), Some("Integer"));
    }

    /// A QUOTED binding name must be captured UNQUOTED (mirrors `Param`/
    /// `VarDecl` name storage convention — `ident_text` strips the outer
    /// quotes at lowering time).
    #[test]
    fn quoted_named_return_value_binding_is_unquoted() {
        let src = r#"
codeunit 50100 "My Codeunit"
{
    procedure GetItem() "My Result": Record Item
    begin
    end;
}
"#;
        let af = parse(src);
        let obj = &af.objects[0];
        let r = &obj.routines[0];
        assert_eq!(r.return_name(), Some("My Result"));
        assert_eq!(r.return_type.as_deref(), Some("Record Item"));
    }

    /// A procedure with NO return spec at all (no `:`) must carry `None` for
    /// both — the common majority case, guards against a regression that
    /// fabricates a name/type out of thin air.
    #[test]
    fn no_return_spec_at_all_has_no_return_name_or_type() {
        let src = r#"
codeunit 50100 "My Codeunit"
{
    procedure DoSomething()
    begin
    end;
}
"#;
        let af = parse(src);
        let obj = &af.objects[0];
        let r = &obj.routines[0];
        assert_eq!(r.return_name(), None);
        assert_eq!(r.return_type, None);
    }

    // ── Task T1.4 (deep-review-t1-4): preproc-split/guarded lowering + trivia ──

    /// Whether a `Call` targeting the bare identifier `name` is reachable by walking
    /// `Block`/`Stmt` LINKAGE from `start` — mirrors the engine's `walk_block_v2`/
    /// `walk_stmt_v2` (`src/program/resolve/extract.rs`) closely enough to prove a fix
    /// produces a DISCOVERABLE edge, not just an arena-orphaned node (the real
    /// call-graph walker only ever follows `Block.items`/`StmtKind` linkage, never a
    /// bare arena scan).
    fn call_reachable(af: &crate::ir::AlFile, start: crate::ir::BlockId, name: &str) -> bool {
        fn expr_is_call_to(af: &crate::ir::AlFile, id: crate::ir::ExprId, name: &str) -> bool {
            match &af.ir.expr(id).kind {
                ExprKind::Call { function, .. } => matches!(
                    &af.ir.expr(*function).kind,
                    ExprKind::Identifier(n) if n.eq_ignore_ascii_case(name)
                ),
                _ => false,
            }
        }
        fn walk_block(af: &crate::ir::AlFile, b: crate::ir::BlockId, name: &str) -> bool {
            af.ir.block(b).items.iter().any(|item| match item {
                crate::ir::BlockItem::Stmt(sid) => walk_stmt(af, &af.ir.stmt(*sid).kind, name),
                crate::ir::BlockItem::Preproc(g) => {
                    g.branches.iter().any(|bb| walk_block(af, *bb, name))
                }
            })
        }
        fn walk_stmt(af: &crate::ir::AlFile, kind: &StmtKind, name: &str) -> bool {
            match kind {
                StmtKind::Call(eid) => expr_is_call_to(af, *eid, name),
                StmtKind::If {
                    then_block,
                    else_block,
                    ..
                } => {
                    walk_block(af, *then_block, name)
                        || else_block.is_some_and(|b| walk_block(af, b, name))
                }
                StmtKind::Block(b) => walk_block(af, *b, name),
                StmtKind::Case {
                    branches,
                    else_block,
                    ..
                } => {
                    branches.iter().any(|br| walk_block(af, br.body, name))
                        || else_block.is_some_and(|b| walk_block(af, b, name))
                }
                StmtKind::While { body, .. }
                | StmtKind::Repeat { body, .. }
                | StmtKind::For { body, .. }
                | StmtKind::Foreach { body, .. }
                | StmtKind::With { body, .. }
                | StmtKind::AssertError(body) => walk_block(af, *body, name),
                StmtKind::Try { body, catch_block } => {
                    walk_block(af, *body, name)
                        || catch_block.is_some_and(|b| walk_block(af, b, name))
                }
                _ => false,
            }
        }
        walk_block(af, start, name)
    }

    /// H-6: `preproc_split_procedure` — the procedure header differs across `#if`/
    /// `#else` branches but the body (after `#endif`) is SHARED, compiled into every
    /// build. Pre-fix, this fell into `collect_routines`'s `_` catch-all (recurses
    /// without ever creating a `RoutineDecl`) — the routine, and the call in its
    /// shared body, silently ceased to exist: no routine, no edge, no diagnostic.
    #[test]
    fn preproc_split_procedure_shared_body_call_is_reachable() {
        let src = r#"
codeunit 50100 T
{
#if DEBUGMODE
    procedure Foo(A: Integer)
#else
    procedure Foo(A: Integer; B: Integer)
#endif
    begin
        DoWork(A);
    end;
}
"#;
        let af = parse(src);
        let obj = &af.objects[0];
        let r = obj
            .routines
            .iter()
            .find(|r| r.name == "Foo")
            .expect("preproc_split_procedure must yield a RoutineDecl named Foo");
        let body = r.body.expect("shared body must be lowered");
        assert!(
            call_reachable(&af, body, "DoWork"),
            "the shared body's call must be a discoverable edge"
        );
    }

    /// A split header lowers to one routine per arm, each with its own parameters,
    /// modifier, attributes and (for a preamble) `var` section, and the shared body.
    /// Base App's `CalcRoutingLineCosts` has 6 parameters under `#if not CLEAN27` and
    /// 5 under `#else`; reading only the first arm made the `#else` call an
    /// `arityMismatch`.
    #[test]
    fn preproc_split_header_yields_one_routine_per_arm() {
        let src = r#"
codeunit 50102 T
{
#if not CLEAN27
    [Obsolete('x', '27.0')]
    local procedure Foo(A: Integer; B: Integer) R: Integer
    var
        X: Integer;
#elif SOMETHING
    internal procedure Foo(A: Integer; B: Integer; C: Integer)
#else
    procedure Foo(A: Integer)
    var
        Y: Integer;
#endif
    begin
        DoWork(A);
#if not CLEAN27
        OnlyFirst(B);
#else
        OnlyLater(A);
#endif
#if SOMETHING
        Undecided(A);
#endif
    end;
}
"#;
        let af = parse(src);
        let foos: Vec<_> = af.objects[0]
            .routines
            .iter()
            .filter(|r| r.name == "Foo")
            .collect();
        let shape: Vec<_> = foos
            .iter()
            .map(|r| {
                (
                    r.params.len(),
                    r.access_modifier.clone(),
                    r.return_name().map(str::to_string),
                    r.attributes.clone(),
                    r.locals.iter().map(|l| l.name.clone()).collect::<Vec<_>>(),
                )
            })
            .collect();
        assert_eq!(
            shape,
            vec![
                (
                    2,
                    Some("local".to_string()),
                    Some("R".to_string()),
                    vec!["obsolete".to_string()],
                    vec!["X".to_string()]
                ),
                (3, Some("internal".to_string()), None, vec![], vec![]),
                (1, None, None, vec![], vec!["Y".to_string()]),
            ]
        );
        // Each arm's body keeps only the body branches its own condition allows:
        // arm 1 has `CLEAN27` undefined; arms 2 and 3 have it defined; only arm 2
        // decides `SOMETHING` (true), arm 3 decides it false.
        let calls: Vec<Vec<bool>> = foos
            .iter()
            .map(|r| {
                let body = r.body.expect("every arm carries the shared body");
                ["DoWork", "OnlyFirst", "OnlyLater", "Undecided"]
                    .iter()
                    .map(|n| call_reachable(&af, body, n))
                    .collect()
            })
            .collect();
        assert_eq!(
            calls,
            vec![
                vec![true, true, false, true],
                vec![true, false, true, true],
                vec![true, false, true, false],
            ]
        );
    }

    /// A query's columns carry their innermost dataitem's table, their source field and
    /// whether they sit in an `#if` arm; a `Method` column has no source field, and a
    /// filter is no column.
    #[test]
    fn query_columns_are_lowered_with_their_dataitem_table() {
        let src = r#"
query 50000 Q
{
    elements
    {
        dataitem(D; "Detailed Cust. Ledg. Entry")
        {
            column(EntryType; "Entry Type") { }
            filter(PostingDate; "Posting Date") { }
            column(SumAmt; "Amount (LCY)") { Method = Sum; }
            column(Cnt) { Method = Count; }
            dataitem(Customer; Customer)
            {
                column(CustNo; "No.") { }
#if CLEAN
                column(CustName; Name) { }
#endif
            }
        }
    }
}
"#;
        let af = parse(src);
        let cols: Vec<(&str, &str, &str, bool)> = af.objects[0]
            .query_columns
            .iter()
            .map(|(a, b, c, d)| (a.as_str(), b.as_str(), c.as_str(), *d))
            .collect();
        let entry = "Detailed Cust. Ledg. Entry";
        assert_eq!(
            cols,
            vec![
                ("EntryType", entry, "Entry Type", false),
                ("SumAmt", entry, "", false),
                ("Cnt", entry, "", false),
                ("CustNo", "Customer", "No.", false),
                ("CustName", "Customer", "Name", true),
            ]
        );
    }

    /// An XmlPort's text nodes are xmlport globals: `Text`, or `BigText` with
    /// `TextType = BigText`. A `fieldelement` is no variable.
    #[test]
    fn xmlport_text_nodes_are_globals() {
        let src = r#"
xmlport 50000 X
{
    schema
    {
        textelement(Root)
        {
            textattribute(Big)
            {
                TextType = BigText;
            }
            tableelement(Item; Item)
            {
                fieldelement(No; Item."No.") { }
            }
        }
    }
}
"#;
        let af = parse(src);
        let globals: Vec<(&str, Option<&str>)> = af.objects[0]
            .globals
            .iter()
            .map(|g| (g.name.as_str(), g.ty.as_deref()))
            .collect();
        assert_eq!(
            globals,
            vec![("Root", Some("Text")), ("Big", Some("BigText"))]
        );
    }

    /// The build context is recorded where it applies: on each routine (its
    /// object-level `#if` branch and split-header arm) and on each expression
    /// (its routine's context plus the body branches around it), including the
    /// arms of a `#if`-split complete body. A `#else` decides the negation of
    /// every earlier condition; `A and B` true decides both.
    #[test]
    fn build_contexts_are_recorded_on_routines_and_expressions() {
        let src = r#"
codeunit 50104 T
{
#if A and B
    procedure Obj()
    begin
        InObj();
    end;
#else
    procedure Obj()
    begin
        InObjElse();
    end;
#endif

#if not CLEAN27
    procedure Split(X: Integer)
#else
    procedure Split()
#endif
    begin
#if FEATURE
        InFeature();
#endif
        Plain();
    end;

    procedure Whole()
#if Y
    begin
        InY();
    end;
#else
    begin
        InNotY();
    end;
#endif

    procedure Cased(X: Integer)
    begin
        case X of
#if WINTER
            40:
                Heat();
            20:
#else
            20, 40:
#endif
                Shared();
        end;
    end;

    procedure Arms(X: Integer)
    begin
        case X of
#if WINTER
            7:
                Heat();
#else
            7:
                Cool();
#endif
            9:
                Shared();
        end;
    end;
}
"#;
        fn call_in(af: &crate::ir::AlFile, b: crate::ir::BlockId, name: &str) -> crate::ir::ExprId {
            find_call(af, b, name).unwrap_or_else(|| panic!("no direct call to {name}"))
        }
        fn find_call(
            af: &crate::ir::AlFile,
            b: crate::ir::BlockId,
            name: &str,
        ) -> Option<crate::ir::ExprId> {
            af.ir.block(b).items.iter().find_map(|item| match item {
                crate::ir::BlockItem::Stmt(sid) => match &af.ir.stmt(*sid).kind {
                    StmtKind::Call(eid) => matches!(
                        &af.ir.expr(match &af.ir.expr(*eid).kind {
                            ExprKind::Call { function, .. } => *function,
                            _ => *eid,
                        })
                        .kind,
                        ExprKind::Identifier(n) if n == name
                    )
                    .then_some(*eid),
                    _ => None,
                },
                // A `#if` group's branches (B2: kept as a group, not spliced).
                crate::ir::BlockItem::Preproc(g) => {
                    g.branches.iter().find_map(|&br| find_call(af, br, name))
                }
            })
        }
        let s = |v: &[(&str, bool)]| -> Vec<(String, bool)> {
            v.iter().map(|(n, b)| (n.to_string(), *b)).collect()
        };
        let af = parse(src);
        let routines = &af.objects[0].routines;
        let ctx_of = |i: usize| routines[i].preproc_context().to_vec();
        assert_eq!(routines.len(), 7);
        assert_eq!(ctx_of(0), s(&[("A", true), ("B", true)]));
        // ENG-80 review r2: decides neither symbol, so the condition is kept whole (an empty
        // context would read as "every build").
        assert_eq!(
            ctx_of(1),
            s(&[("(A and B)", false)]),
            "`A and B` false decides neither symbol: kept whole"
        );
        assert_eq!(ctx_of(2), s(&[("CLEAN27", false)]));
        assert_eq!(ctx_of(3), s(&[("CLEAN27", true)]));
        assert_eq!(ctx_of(4), Vec::new());
        let at = |r: usize, name: &str| {
            af.ir
                .preproc_context(call_in(&af, routines[r].body.expect("body"), name))
                .to_vec()
        };
        assert_eq!(at(0, "InObj"), s(&[("A", true), ("B", true)]));
        assert_eq!(at(1, "InObjElse"), s(&[("(A and B)", false)]));
        assert_eq!(
            at(2, "InFeature"),
            s(&[("CLEAN27", false), ("FEATURE", true)])
        );
        assert_eq!(at(3, "Plain"), s(&[("CLEAN27", true)]));
        assert_eq!(at(4, "InY"), s(&[("Y", true)]));
        assert_eq!(at(4, "InNotY"), s(&[("Y", false)]));
        // A `case` split across `#if` arms: an arm's own branch carries the arm's
        // symbols, the shared branch none.
        let case_branches = |r: usize, name: &str| -> Vec<(String, bool)> {
            let StmtKind::Case { branches, .. } = &af
                .ir
                .stmt(
                    match af.ir.block(routines[r].body.expect("body")).items[0] {
                        crate::ir::BlockItem::Stmt(s) => s,
                        _ => panic!("statement"),
                    },
                )
                .kind
            else {
                panic!("case");
            };
            branches
                .iter()
                .find_map(|b| find_call(&af, b.body, name))
                .map(|e| af.ir.preproc_context(e).to_vec())
                .unwrap_or_else(|| panic!("no branch calls {name}"))
        };
        assert_eq!(case_branches(5, "Heat"), s(&[("WINTER", true)]));
        assert_eq!(case_branches(5, "Shared"), Vec::new());
        // Whole branches under `#if` arms (`preproc_conditional_case`): each arm's
        // branches carry that arm's symbols.
        assert_eq!(case_branches(6, "Heat"), s(&[("WINTER", true)]));
        assert_eq!(case_branches(6, "Cool"), s(&[("WINTER", false)]));
        assert_eq!(case_branches(6, "Shared"), Vec::new());
    }

    /// Outside a split header's arm nothing is decided: every branch union-reads.
    #[test]
    fn preproc_branches_outside_a_split_arm_union_read() {
        let src = r#"
codeunit 50103 T
{
    procedure Foo()
    begin
#if not CLEAN27
        OnlyFirst();
#else
        OnlyLater();
#endif
    end;
}
"#;
        let af = parse(src);
        let body = af.objects[0].routines[0].body.expect("body");
        assert!(call_reachable(&af, body, "OnlyFirst"));
        assert!(call_reachable(&af, body, "OnlyLater"));
    }

    /// H-6: `preproc_split_procedure_preamble` — header AND `var` section differ
    /// across branches; the shared `code_block` (after `#endif`) has NO `body` field
    /// at all (VERIFIED against the pinned grammar with `tree-sitter parse`) — a
    /// stricter variant of the same defect, needing `lower_routine`'s dedicated
    /// CodeBlock fallback.
    #[test]
    fn preproc_split_procedure_preamble_shared_body_call_is_reachable() {
        let src = r#"
codeunit 50101 T
{
#if DEBUGMODE
    procedure Foo(A: Integer)
    var
        X: Integer;
#else
    procedure Foo(A: Integer; B: Integer)
#endif
    begin
        DoWork(A);
    end;
}
"#;
        let af = parse(src);
        let obj = &af.objects[0];
        let r = obj
            .routines
            .iter()
            .find(|r| r.name == "Foo")
            .expect("preproc_split_procedure_preamble must yield a RoutineDecl named Foo");
        let body = r
            .body
            .expect("shared body must be lowered via the CodeBlock fallback");
        assert!(call_reachable(&af, body, "DoWork"));
    }

    /// H-7: `preproc_conditional_case` — a whole extra case branch gated behind
    /// `#if`, nested INSIDE `case_body` (not a direct child of `case_statement`).
    /// Pre-fix, `lower_case_body` matched only plain `CaseBranch` under `case_body`,
    /// silently skipping this wrapper (and every branch inside it) — worse than an
    /// empty branch, no trace at all.
    #[test]
    fn preproc_conditional_case_branches_are_unioned() {
        let src = r#"
codeunit 50102 T
{
    procedure P(I: Integer)
    begin
        case I of
#if EXTRA
            1:
                DoOne();
#endif
            2:
                DoTwo();
        end;
    end;
}
"#;
        let af = parse(src);
        let (branches, _else) = first_case(&af);
        // ENG-14: a `#if` group among the branches adds a pattern-less marker branch (the
        // routine fails closed); the real branches are the ones with patterns.
        assert_eq!(
            branches.iter().filter(|b| !b.patterns.is_empty()).count(),
            2,
            "both the conditional branch and the plain branch must be present"
        );
        assert_eq!(branches.len(), 3, "and the ENG-14 marker branch");
    }

    /// H-7: `preproc_split_case_branch` — the grammar's `case_branch` alternative
    /// still wraps this in an OUTER `case_branch` node whose OWN `pattern`/`body`
    /// fields are unset (VERIFIED against the pinned grammar); reading them directly
    /// fabricates an EMPTY branch (the fleet-confirmed defect) instead of descending
    /// to the nested `preproc_split_case_branch`.
    #[test]
    fn preproc_split_case_branch_is_not_an_empty_block() {
        let src = r#"
codeunit 50103 T
{
    procedure P(I: Integer)
    begin
        case I of
#if EXTRA
            1,
#endif
            2:
                DoWork();
            3:
                DoThree();
        end;
    end;
}
"#;
        let af = parse(src);
        let (branches, _else) = first_case(&af);
        // ENG-14: labels that vary by build add a pattern-less marker branch (last).
        assert_eq!(
            branches.iter().filter(|b| !b.patterns.is_empty()).count(),
            2
        );
        assert_eq!(branches.len(), 3, "and the ENG-14 marker branch");
        assert!(
            !branches[0].patterns.is_empty(),
            "the split branch's patterns must not be empty"
        );
        assert!(
            call_reachable(&af, branches[0].body, "DoWork"),
            "the split branch's shared body call must not be fabricated as an empty block"
        );
    }

    /// Grammar B7b-3 (`main` 4d75846c): a `preproc_split_case_extended` arm may hold a
    /// nested `preproc_conditional_case`, and that group may hold whole branches
    /// (VERIFIED with `tree-sitter parse`). The extended arm read only its direct
    /// `case_branch` children, so `5: DoFive()` was dropped with its call. The `#else`
    /// arm holds a branch and a nested group of `;` `empty_statement`s (skipped).
    #[test]
    fn split_case_extended_nested_group_branch_is_kept() {
        let src = r#"
codeunit 50105 T
{
    procedure P(I: Integer)
    begin
        case I of
#if X
            1: DoOne();
#if Y
            5: DoFive();
#endif
            2:
#else
            6: DoSix()
#if Y
            ;
#else
            ;
#endif
            2:
#endif
                DoTwo();
        end;
    end;
}
"#;
        let af = parse(src);
        let (branches, else_block) = first_case(&af);
        // ENG-14: plus a pattern-less marker branch (a `#if` group among the branches).
        assert_eq!(
            branches.iter().filter(|b| !b.patterns.is_empty()).count(),
            4,
            "1, 5, 6 and the shared 2"
        );
        assert_eq!(branches.len(), 5, "and the ENG-14 marker branch");
        assert!(else_block.is_none());
        for name in ["DoOne", "DoFive", "DoSix", "DoTwo"] {
            assert!(
                branches.iter().any(|b| call_reachable(&af, b.body, name)),
                "the branch calling {name} must be lowered"
            );
        }
    }

    /// Grammar B7b-3: a `case_else_branch` in a nested group inside a
    /// `preproc_split_case_extended` arm parses clean (VERIFIED with `tree-sitter
    /// parse`). The arm is read like a case group's, so it becomes the case's else
    /// (it was dropped with its call when the arm read only `case_branch`).
    #[test]
    fn split_case_extended_nested_group_else_is_the_case_else() {
        let src = r#"
codeunit 50107 T
{
    procedure P(I: Integer)
    begin
        case I of
#if X
            1: DoOne();
#if Y
            else
                DoElse();
#endif
            2:
#else
            2:
#endif
                DoTwo();
        end;
    end;
}
"#;
        let af = parse(src);
        let (_branches, else_block) = first_case(&af);
        let else_block = else_block.expect("the nested-group else is the case's else");
        assert!(call_reachable(&af, else_block, "DoElse"));
    }

    /// Grammar B7b-3 (`main` 4d75846c): every bare name in statement position is a
    /// `call_statement`, and a split terminator can leave the `else` of a valid
    /// `if C then Bar #if X ; #endif else Baz;` as `(call_statement function:
    /// (identifier))` (grammar deferred item 43; VERIFIED with `tree-sitter parse`).
    /// `else` is a reserved word, never a callee: no call to it may be lowered, while
    /// `Bar` (a parenless call) and `Baz` keep theirs.
    #[test]
    fn split_terminator_else_is_not_a_call() {
        let src = r#"
codeunit 50106 T
{
    procedure P(C: Boolean)
    begin
        if C then Bar
#if X
        ;
#endif
        else Baz;
    end;
}
"#;
        let callees = stmt_callees(&parse(src));
        assert!(callees.contains(&"bar".to_string()), "{callees:?}");
        assert!(callees.contains(&"baz".to_string()), "{callees:?}");
        assert!(!callees.contains(&"else".to_string()), "{callees:?}");
    }

    /// Grammar B7b-3: a bare name before `end` is a `call_statement`, so a half-typed
    /// name (or a misread `begin`/`end`, grammar item 43) lowers as a call. This is
    /// deliberate: only `else` is skipped (see `lower_block_child`).
    #[test]
    fn bare_name_before_end_lowers_as_call() {
        let src = "codeunit 50108 T\n{\n    procedure P()\n    begin\n        Fo\n    end;\n}\n";
        let callees = stmt_callees(&parse(src));
        assert_eq!(callees, vec!["fo".to_string()]);
    }

    /// `(callee, arity)` of every call with a plain-identifier callee that is LINKED
    /// under an assignment value, a call statement or an `if` condition (an arena
    /// expression no parent links is not a call site, so it is not listed).
    fn linked_calls(af: &crate::ir::AlFile) -> Vec<(String, usize)> {
        fn walk(af: &crate::ir::AlFile, id: crate::ir::ExprId, out: &mut Vec<(String, usize)>) {
            let k = &af.ir.expr(id).kind;
            if let ExprKind::Call { function, args } = k
                && let ExprKind::Identifier(n) = &af.ir.expr(*function).kind
            {
                out.push((n.to_ascii_lowercase(), args.len()));
            }
            for c in k.children() {
                walk(af, c, out);
            }
        }
        let mut out = Vec::new();
        for s in af.ir.iter_stmts() {
            match &s.kind {
                StmtKind::Assignment { value, .. } => walk(af, *value, &mut out),
                StmtKind::Call(e) => walk(af, *e, &mut out),
                StmtKind::If { cond, .. } => walk(af, *cond, &mut out),
                _ => {}
            }
        }
        out
    }

    /// Grammar B7b-2 (`main` 960ed312): an `#if` group in place of a whole operand is
    /// a `preproc_conditional_operand`, one `operand` field per arm, and as a callee
    /// it is the call's `function` (VERIFIED with a real parse's `to_sexp`). The
    /// first arm is the operand; the `#else` arm's call is not lowered (the stated
    /// one-arm limit). It was an `Unknown`, which links no child, so both calls were
    /// lost.
    #[test]
    fn operand_group_lowers_its_first_arm() {
        let src = r#"
codeunit 50109 T
{
    procedure P()
    begin
        I := 1 +
#if X
            Foo()
#else
            Bar()
#endif
            ;
        I :=
#if X
            Baz
#else
            Qux
#endif
            (1);
    end;
}
"#;
        let calls = linked_calls(&parse(src));
        assert_eq!(
            calls,
            vec![("foo".to_string(), 0), ("baz".to_string(), 1)],
            "{calls:?}"
        );
    }

    /// Grammar B7b-2 (`main` 960ed312): a `preproc_operand_prefix` may stand beside
    /// an argument, a list element or a parenthesised value (VERIFIED with a real
    /// parse's `to_sexp`). It is no value: it inflated the arity, so `Baz` had 3
    /// arguments, and as a parenthesis's first child it hid `Quux()`.
    #[test]
    fn operand_prefix_takes_no_value_slot() {
        let src = r#"
codeunit 50110 T
{
    procedure P()
    begin
        Baz(
#if X
            1 +
#endif
            Qux(), 2);
        I := (
#if X
            1 +
#endif
            Quux());
        if I in [
#if X
            1 +
#endif
            Corge(), 2] then;
    end;
}
"#;
        let af = parse(src);
        let calls = linked_calls(&af);
        assert_eq!(
            calls,
            vec![
                ("baz".to_string(), 2),
                ("qux".to_string(), 0),
                ("quux".to_string(), 0),
                ("corge".to_string(), 0),
            ],
            "{calls:?}"
        );
        assert!(
            af.ir
                .iter_exprs()
                .any(|e| matches!(&e.kind, ExprKind::List(items) if items.len() == 2)),
            "the list literal has two elements"
        );
    }

    /// Grammar `main` 940ba71b (f78aa68b, ac8a8665): an `#if` tail or operand prefix
    /// may have an EMPTY arm, and a prefix arm may be a lone `not`. Each shape below
    /// was an ERROR on c89c2ecb; now it is a `preproc_conditional_expression_tail` /
    /// `preproc_operand_prefix` sibling of the value it continues, which the lowerer
    /// already skips. The value keeps its slot and its call stays linked.
    #[test]
    fn empty_arm_tail_and_prefix_keep_the_value() {
        let src = r#"
codeunit 50111 T
{
    procedure P()
    begin
        I := Foo()
#if X
            + 1
#else
#endif
            ;
        I :=
#if X
            1 +
#else
#endif
            Bar();
        Baz(1
#if X
            + 2
#else
#endif
            , Qux());
        if
#if X
            not
#else
#endif
            Ok() then
            Quux();
    end;
}
"#;
        let calls = linked_calls(&parse(src));
        assert_eq!(
            calls,
            vec![
                ("foo".to_string(), 0),
                ("bar".to_string(), 0),
                ("baz".to_string(), 2),
                ("qux".to_string(), 0),
                // the then-branch statement is in the arena before its `if`
                ("quux".to_string(), 0),
                ("ok".to_string(), 0),
            ],
            "{calls:?}"
        );
    }

    /// Lowercased names of every `StmtKind::Call` whose callee is a plain identifier.
    fn stmt_callees(af: &crate::ir::AlFile) -> Vec<String> {
        af.ir
            .iter_stmts()
            .filter_map(|s| match &s.kind {
                StmtKind::Call(e) => match &af.ir.expr(*e).kind {
                    ExprKind::Call { function, .. } => match &af.ir.expr(*function).kind {
                        ExprKind::Identifier(n) => Some(n.to_ascii_lowercase()),
                        _ => None,
                    },
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    /// H-7: statement-position `#if` (`preproc_split_if_statement`) — the `if`'s
    /// CONDITION differs across `#if`/`#else` branches but the `then`-branch is
    /// SHARED. Pre-fix, `lower_stmt`'s `_` catch-all recorded an issue and returned
    /// bare `Unknown` without descending — the call in the shared then-branch had no
    /// edge. Post-fix this reconstructs a real `StmtKind::If`.
    #[test]
    fn preproc_split_if_statement_shared_then_branch_call_is_reachable() {
        let src = r#"
codeunit 50104 T
{
    procedure P(A: Boolean; B: Boolean)
    begin
#if DEBUGMODE
        if A then
#else
        if B then
#endif
            DoWork();
    end;
}
"#;
        let af = parse(src);
        let r = &af.objects[0].routines[0];
        let body = r.body.expect("body must be lowered");
        assert!(call_reachable(&af, body, "DoWork"));
    }

    /// H-7: `#region`/`#endregion` markers inside a body must never become a phantom
    /// `Unknown` statement — they are pure editor-fold markers with zero content.
    #[test]
    fn region_markers_produce_no_phantom_statement() {
        let src = r#"
codeunit 50105 T
{
    procedure P()
    begin
#region My Region
        DoWork();
#endregion
    end;
}
"#;
        let af = parse(src);
        let r = &af.objects[0].routines[0];
        let body = r.body.expect("body must be lowered");
        assert!(call_reachable(&af, body, "DoWork"));
        assert!(
            af.ir
                .iter_stmts()
                .all(|s| !matches!(s.kind, StmtKind::Unknown)),
            "#region/#endregion must never fabricate an Unknown statement"
        );
    }

    /// S9.0e: a `#pragma` line between two arguments is no argument. The grammar
    /// keeps it inside `argument_list`; counting it inflated the arity
    /// (a call with 6 arguments read as 8, an arity mismatch).
    #[test]
    fn pragma_inside_an_argument_list_is_no_argument() {
        let src = r#"
codeunit 50106 T
{
    procedure P()
    begin
        F(A,
#pragma warning disable AA0139
            B,
#pragma warning restore AA0139
            C);
    end;
}
"#;
        let af = parse(src);
        let arg_counts: Vec<usize> = af
            .ir
            .iter_exprs()
            .filter_map(|e| match &e.kind {
                ExprKind::Call { args, .. } => Some(args.len()),
                _ => None,
            })
            .collect();
        assert_eq!(arg_counts, vec![3]);
    }

    /// T1.4 review finding 1a: `preproc_split_procedure_body` — a plain (non-preamble,
    /// non-header-split) `procedure` whose VAR SECTION and `begin` differ across
    /// `#if`/`#else` but whose TAIL is shared, compiled into every build. Grammar-
    /// VERIFIED (`tree-sitter parse`): `preproc_split_procedure_body` is a NAMED
    /// (non-inlined) choice arm of `procedure`'s body position, so — unlike
    /// `_routine_regular_body`'s inlined `field('body', code_block)` — the routine
    /// node's OWN `field(Body)` is `None`; the pre-fix code's `PreprocSplitProcedurePreamble`-
    /// only fallback never caught this sibling shape at all, so the whole shared tail
    /// (and its call) was silently dropped: `RoutineDecl.body == None`, zero issues.
    #[test]
    fn preproc_split_procedure_body_shared_tail_call_is_reachable() {
        let src = r#"
codeunit 50200 T
{
    procedure P()
#if CLEAN24
    var
        X: Integer;
    begin
#else
    begin
#endif
        DoWork();
    end;
}
"#;
        let af = parse(src);
        let r = &af.objects[0].routines[0];
        let body = r
            .body
            .expect("preproc_split_procedure_body's shared tail must be lowered");
        assert!(
            call_reachable(&af, body, "DoWork"),
            "the shared tail's call must be a discoverable edge"
        );
    }

    /// T1.4 review finding 1a (union-read half): when the `#if`-branch of a
    /// `preproc_split_procedure_body` ALSO has its own content (not just the shared
    /// tail), that content and the shared tail are TWO SEPARATE `field('body', ..)`-
    /// tagged `statement_block`s on the SAME node (grammar-verified: the inlined
    /// `_pspb_if_branch`'s own `body` field flattens up alongside the wrapper's
    /// trailing one) — a single `.field(Body)` read only ever sees the FIRST. Both
    /// calls must survive: the `#if`-branch's is conditionally real, the tail's is
    /// unconditionally real, and dropping either would lose a genuine call-graph edge.
    #[test]
    fn preproc_split_procedure_body_unions_if_branch_and_shared_tail() {
        let src = r#"
codeunit 50201 T
{
    procedure P()
#if CLEAN24
    var
        X: Integer;
    begin
        DoIfBranch();
#else
    begin
#endif
        DoWork();
    end;
}
"#;
        let af = parse(src);
        let r = &af.objects[0].routines[0];
        let body = r
            .body
            .expect("preproc_split_procedure_body's content must be lowered");
        assert!(
            call_reachable(&af, body, "DoIfBranch"),
            "the #if-branch's own call must not be dropped by a first-field-only read"
        );
        assert!(
            call_reachable(&af, body, "DoWork"),
            "the shared tail's call must still be reachable"
        );
    }

    /// T1.4 review finding 1b (re-review): `preproc_split_complete_body` — EVERY
    /// `#if`/`#else` arm is a COMPLETE, mutually-exclusive body (grammar comment: "the
    /// entire body differs across branches"), no shared tail at all. Same missing-
    /// fallback defect as finding 1a: the routine node's `field(Body)` is `None` since
    /// `preproc_split_complete_body` is a named, non-inlined wrapper. Reviewer's live
    /// probe (verbatim): a first-branch-wins fix recovers `DoNew` but silently drops
    /// `DoOld` — this codebase's dominant policy is UNION-read across `#if` branches
    /// (see `is_preproc_wrapper`'s doc: sound for absence proofs, a deliberate superset
    /// over-approximation), matched by the pre-existing two-`RoutineDecl` precedent
    /// (`preproc_both_arms_distinct_signature_yield_two_routine_decls`) and this
    /// function's own `preproc_split_procedure_body` sibling one function up — both
    /// arms' calls must be reachable, not just the first.
    #[test]
    fn preproc_split_complete_body_unions_both_arms() {
        let src = r#"
codeunit 50202 T
{
    procedure P()
#if CLEAN24
    begin
        DoNew();
    end;
#else
    begin
        DoOld();
    end;
#endif
}
"#;
        let af = parse(src);
        let r = &af.objects[0].routines[0];
        let body = r
            .body
            .expect("preproc_split_complete_body's arms must be lowered");
        assert!(
            call_reachable(&af, body, "DoNew"),
            "the #if branch's call must be a discoverable edge"
        );
        assert!(
            call_reachable(&af, body, "DoOld"),
            "the #else branch's call must not be dropped by a first-field-only read"
        );
    }

    /// T1.4 review finding 2: `preproc_split_code_block_end` — a `code_block` whose
    /// closing `end` itself differs across `#if`/`#else` is a SIBLING child of
    /// `code_block`, never nested inside its `body` field. `lower_code_block`'s old
    /// `cb.field(Body).unwrap_or(cb)` trick only ever reached this sibling when `body`
    /// was ABSENT (empty leading run) — a `code_block` with real LEADING content before
    /// the split (here, `then_branch`'s `DoFirst()`) took the `Some(body)` arm and never
    /// looked at the sibling again, silently dropping both `DoSecond()` (the split's
    /// `#else` content) and `DoThird()` (the outer `if`'s unconditional `else` clause,
    /// folded into the SAME `preproc_split_code_block_end` node by the grammar).
    #[test]
    fn preproc_split_code_block_end_sibling_recovered_with_leading_content() {
        let src = r#"
codeunit 50203 T
{
    procedure P(X: Boolean)
    begin
        if X then
        begin
            DoFirst();
#if COND
        end;
#else
            DoSecond();
        end
        else begin
            DoThird();
        end;
#endif
    end;
}
"#;
        let af = parse(src);
        let r = &af.objects[0].routines[0];
        let body = r.body.expect("body must be lowered");
        assert!(
            call_reachable(&af, body, "DoFirst"),
            "the leading content before the split must still be reachable"
        );
        assert!(
            call_reachable(&af, body, "DoSecond"),
            "the split-end sibling's #else content must not be dropped"
        );
        assert!(
            call_reachable(&af, body, "DoThird"),
            "the split-end sibling's unconditional else-clause must not be dropped"
        );
    }

    /// H-8: a leading comment inside parens must not be mistaken for the real inner
    /// expression (pre-fix: `ParenthesizedExpression`'s first NAMED child was the
    /// comment, since a comment is a legal named child almost anywhere).
    #[test]
    fn parenthesized_leading_comment_does_not_replace_the_expression() {
        let src = r#"
codeunit 50106 T
{
    procedure P()
    var
        X: Integer;
    begin
        X := (/* c */ Foo());
    end;
}
"#;
        let af = parse(src);
        let found = af.ir.iter_exprs().any(|e| match &e.kind {
            ExprKind::Parenthesized(inner) => matches!(
                &af.ir.expr(*inner).kind,
                ExprKind::Call { function, .. }
                    if matches!(&af.ir.expr(*function).kind, ExprKind::Identifier(n) if n == "Foo")
            ),
            _ => false,
        });
        assert!(
            found,
            "the parenthesized expression must wrap the real call, not the comment"
        );
    }

    /// H-8: a mid-argument comment must not become a phantom `Unknown` argument,
    /// breaking arity-exact dispatch.
    #[test]
    fn mid_argument_comment_does_not_shift_arity() {
        let src = r#"
codeunit 50107 T
{
    procedure P()
    begin
        DoWork(1, /* mid */ 2);
    end;
}
"#;
        let af = parse(src);
        let call = af
            .ir
            .iter_exprs()
            .find_map(|e| match &e.kind {
                ExprKind::Call { function, args }
                    if matches!(&af.ir.expr(*function).kind, ExprKind::Identifier(n) if n == "DoWork") =>
                {
                    Some(args.clone())
                }
                _ => None,
            })
            .expect("DoWork call must exist");
        assert_eq!(
            call.len(),
            2,
            "the comment must not count as a third argument"
        );
        for &a in &call {
            assert!(matches!(
                af.ir.expr(a).kind,
                ExprKind::Literal(Literal::Int(_))
            ));
        }
    }

    // ---- grammar `main` 2026-10 shapes (each was an ERROR, or dropped, before) ----

    /// The arguments of the first call to `name`, in the arena.
    fn call_args(af: &crate::ir::AlFile, name: &str) -> Vec<crate::ir::ExprId> {
        af.ir
            .iter_exprs()
            .find_map(|e| match &e.kind {
                ExprKind::Call { function, args }
                    if matches!(&af.ir.expr(*function).kind, ExprKind::Identifier(n) if n == name) =>
                {
                    Some(args.clone())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("{name} call must exist"))
    }

    fn routine_body(af: &crate::ir::AlFile, name: &str) -> crate::ir::BlockId {
        af.objects[0]
            .routines
            .iter()
            .find(|r| r.name == name)
            .unwrap_or_else(|| panic!("routine {name} must exist"))
            .body
            .expect("routine must have a body")
    }

    /// `preproc_conditional_arguments`: every arm's arguments are real arguments in
    /// some build, so they are union-read into the list (never one `Unknown` argument
    /// standing for the whole `#if`, which hid the call nested in it).
    #[test]
    fn split_argument_list_union_reads_every_arm() {
        let src = r#"
codeunit 50110 T
{
    procedure P()
    begin
        DoWork(1,
#if not C28
            2
#else
            Inner()
#endif
            );
    end;
}
"#;
        let af = parse(src);
        let args = call_args(&af, "DoWork");
        assert_eq!(args.len(), 3, "1, then both arms' arguments");
        assert!(matches!(
            af.ir.expr(args[1]).kind,
            ExprKind::Literal(Literal::Int(_))
        ));
        assert!(
            matches!(af.ir.expr(args[2]).kind, ExprKind::Call { .. }),
            "the #else arm's call is an argument, so the engine reaches it"
        );
    }

    /// A `preproc_conditional_expression_tail` beside an argument continues that
    /// argument (`DoWork(1 #if X + 2 #endif, 3)`); it is not a second argument.
    #[test]
    fn argument_expression_tail_is_not_an_argument() {
        let src = r#"
codeunit 50111 T
{
    procedure P()
    begin
        DoWork(1
#if X
            + 2
#endif
            , 3);
    end;
}
"#;
        let af = parse(src);
        assert_eq!(call_args(&af, "DoWork").len(), 2);
    }

    /// A procedure boundary inside an `#else`: P's block closes in
    /// `preproc_split_block_end_in_else`, Q's in `preproc_split_block_close_after_endif`.
    /// Both are siblings of the block's `body`, like `preproc_split_code_block_end`.
    #[test]
    fn split_procedure_boundary_closings_are_recovered() {
        let src = r#"
codeunit 50112 T
{
    procedure P()
    begin
        First();
#if not C28
        IfArm();
#else
        ElseArm();
    end;

    local procedure Q()
    begin
        InQ();
#endif
        AfterEndif();
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let p = routine_body(&af, "P");
        for name in ["First", "IfArm", "ElseArm"] {
            assert!(
                call_reachable(&af, p, name),
                "{name} must be reachable in P"
            );
        }
        let q = routine_body(&af, "Q");
        for name in ["InQ", "AfterEndif"] {
            assert!(
                call_reachable(&af, q, name),
                "{name} must be reachable in Q"
            );
        }
    }

    /// `preproc_split_else_begin_over_endif` (in `code_block`'s closing choice since
    /// before the 2026-10 grammar): its statements were dropped.
    #[test]
    fn split_else_begin_over_endif_content_is_recovered() {
        let src = r#"
codeunit 50113 T
{
    procedure P(A: Boolean; B: Boolean)
    begin
        if A then begin
            First();
#if not C28
            InIf();
        end else begin
            InElse();
#endif
            Shared();
        end;
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let p = routine_body(&af, "P");
        for name in ["First", "InIf", "InElse", "Shared"] {
            assert!(call_reachable(&af, p, name), "{name} must be reachable");
        }
    }

    /// `preproc_split_open_statement` inside a `case_body`: `else` / `else begin`
    /// alternating per arm is the case's else part. It fell to the `_` arm of
    /// `collect_case_branches` and was dropped with every call in it.
    #[test]
    fn case_body_split_open_statement_is_the_case_else() {
        let src = r#"
codeunit 50114 T
{
    procedure P(K: Integer; H: Boolean)
    begin
        case K of
            1:
                One()
#if C28
            else
#else
            else begin
                InElseBegin();
#endif
                Shared();
#if not C28
            end;
#endif
        end;
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let (_, else_block) = first_case(&af);
        let else_block = else_block.expect("the split else is the case's else");
        for name in ["InElseBegin", "Shared"] {
            assert!(call_reachable(&af, else_block, name), "{name} in the else");
        }
    }

    /// `preproc_split_var_section_tail`: a `#if` arm continues the global var section
    /// and then starts procedures. Its declarations are globals.
    #[test]
    fn split_var_section_tail_declarations_are_globals() {
        let src = r#"
codeunit 50115 T
{
    var
        A: Integer;
#if not CLEAN25
        B: Integer;

    procedure P()
    begin
    end;
#endif

    procedure Q()
    begin
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let obj = &af.objects[0];
        let globals: Vec<&str> = obj.globals.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(globals, ["A", "B"]);
        let routines: Vec<&str> = obj.routines.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(routines, ["P", "Q"]);
    }

    /// Each routine of the first object with the builds it is in.
    fn routine_builds(src: &str) -> Vec<(String, Vec<(String, bool)>)> {
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean, "{src}");
        (af.objects.last().unwrap().routines.iter())
            .map(|r| (r.name.clone(), r.preproc_context().to_vec()))
            .collect()
    }

    /// ENG-1177: what an `#if` arm that goes on with the `var` section holds is in that arm's
    /// builds only. An extension is told of no protected variable there: not in which builds it is.
    #[test]
    fn split_var_section_tail_members_are_in_their_arms_builds() {
        let src = r#"
codeunit 50115 T
{
    protected var
        A: Integer;
#if X
        B: Integer;

    protected var
        D: Integer;

    procedure P()
    begin
    end;
#else
        C: Integer;

    procedure Q()
    begin
    end;
#endif

    procedure R()
    begin
    end;
}
"#;
        let x = |on| vec![("X".to_string(), on)];
        assert_eq!(
            routine_builds(src),
            [
                ("P".to_string(), x(true)),
                ("Q".to_string(), x(false)),
                ("R".to_string(), vec![]),
            ]
        );
        let af = parse(src);
        assert_eq!(af.objects[0].protected_globals, ["A"]);
    }

    /// ENG-1303: a second `var` section in such an arm isn't read, nor an `#if` in it that goes on with
    /// the first, at any depth, so no routine's list of globals is complete. Without them it is.
    /// Red: `collect_globals` without the `holds_globals` test.
    #[test]
    fn unread_variables_in_an_arm_leave_the_globals_incomplete() {
        // `P` in the arm, `R` behind it; `Q` stands in `more`.
        let complete = |first: &str, other: &str| {
            let src = format!(
                "codeunit 50115 T\n{{\n    var\n        A: Integer;\n#if X\n        B: Integer;\n{first}\n    \
                 procedure P()\n    begin\n    end;\n{other}\n#endif\n\n    procedure R()\n    begin\n    end;\n}}\n"
            );
            let af = parse(&src);
            assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean, "{src}");
            let bodies = af.objects[0].routines.iter().map(|r| r.body.unwrap());
            bodies
                .map(|b| af.ir.globals_complete(b))
                .collect::<Vec<_>>()
        };
        let more = "#if Y\n        D: Integer;\n\n    procedure Q()\n    begin\n    end;\n#endif";
        assert_eq!(complete("", ""), [true; 2]);
        assert_eq!(complete("    var\n        D: Integer;", ""), [false; 2]);
        assert_eq!(complete(more, ""), [false; 3]);
        assert_eq!(complete("", &format!("#else\n{more}")), [false; 3]);
        // In a further `#if` of whole members.
        let deeper = format!("#if Z\n    procedure S()\n    begin\n    end;\n{more}\n#endif");
        assert_eq!(complete(&deeper, ""), [false; 4]);
    }

    /// ENG-1177: an `#if` that cuts a brace. What stands in its arm is in that arm's builds, what
    /// follows its `#endif` in every build.
    #[test]
    fn members_beside_a_cut_brace_are_in_their_arms_builds() {
        let x = |name: &str, on: &[bool]| {
            let ctx = on.iter().map(|&b| ("X".to_string(), b)).collect::<Vec<_>>();
            (name.to_string(), ctx)
        };
        let page = |body: &str| {
            format!(
                "page 50100 P\n{{\n layout\n {{\n  area(Content)\n  {{\n{body}\n  }}\n }}\n}}\n"
            )
        };
        let field = |n: &str, t: &str| format!("field({n}; 1) {{ trigger {t}() begin end; }}\n");
        let (a, b, c) = (
            field("A", "OnValidate"),
            field("B", "OnLookup"),
            field("C", "OnDrillDown"),
        );
        let reopen = page(&format!(
            "group(G)\n{{\n{a}#if X\n}}\ngroup(R)\n{{\n{b}#endif\n{c}}}"
        ));
        assert_eq!(
            routine_builds(&reopen),
            [
                x("OnValidate", &[]),
                x("OnLookup", &[true]),
                x("OnDrillDown", &[])
            ]
        );
        let extension = format!(
            "pageextension 50101 E extends P\n{{\n layout\n {{\n  addlast(General)\n  {{\n#if X\n{a}  }}\n#else\n{b}  }}\n#endif\n }}\n}}\n"
        );
        assert_eq!(
            routine_builds(&extension),
            [x("OnValidate", &[true]), x("OnLookup", &[false])]
        );
        let extension = extension.replace(&format!("#else\n{b}  }}\n"), "");
        assert_eq!(routine_builds(&extension), [x("OnValidate", &[true])]);

        let report = |body: &str| format!("report 50102 R\n{{\n dataset\n {{\n{body}\n }}\n}}\n");
        let pre = "trigger OnPreDataItem() begin end;\n";
        let after = "trigger OnAfterGetRecord() begin end;\n";
        let header = report(&format!(
            "#if X\ndataitem(D; Customer)\n#else\ndataitem(D; Vendor)\n#endif\n{{\n{pre}}}"
        ));
        assert_eq!(routine_builds(&header), [x("OnPreDataItem", &[])]);
        let open = report(&format!(
            "#if X\ndataitem(D; Customer)\n{{\n{pre}#endif\n{after}}}"
        ));
        assert_eq!(
            routine_builds(&open),
            [x("OnPreDataItem", &[true]), x("OnAfterGetRecord", &[])]
        );
        let close = report(&format!(
            "dataitem(D; Customer)\n{{\n{pre}#if X\n{after}}}\n#endif"
        ));
        assert_eq!(
            routine_builds(&close),
            [x("OnPreDataItem", &[]), x("OnAfterGetRecord", &[true])]
        );

        // The item an arm opens is the member of its triggers.
        let nested = open
            .replace("#if X\n", "dataitem(O; Item)\n{\n#if X\n")
            .replace(&format!("{after}}}"), &format!("{after}}}\n}}"));
        let af = parse(&nested);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean, "{nested}");
        let r = &af.objects[0];
        let members: Vec<_> = (r.routines.iter())
            .map(|r| r.enclosing_member.as_ref().map(|(m, _)| m.as_str()))
            .collect();
        assert_eq!(members, [Some("D"), Some("D")]);

        let on_validate = "trigger OnValidate() begin end;\n";
        let on_lookup = "trigger OnLookup() begin end;\n";
        let table = format!(
            "table 50103 T\n{{\n fields\n {{\n#if X\n  field(2; B; Integer) {{ {on_lookup} }}\n  field(1; A; Option)\n  {{\n{on_validate}#else\n  field(1; A; Integer)\n  {{\n#endif\n{on_lookup}  }}\n }}\n}}\n"
        );
        assert_eq!(
            routine_builds(&table),
            [
                x("OnLookup", &[true]),
                x("OnValidate", &[true]),
                x("OnLookup", &[])
            ]
        );
    }

    /// Split table fields and keys: a header that differs per arm with one shared body
    /// (`preproc_split_table_field`, `preproc_split_key`) and a body opened inside the
    /// `#if` (`preproc_split_table_field_open`). None was read; the field or key was
    /// missing from the object. The FieldClass after the `#endif` is read too.
    #[test]
    fn split_table_fields_and_keys_are_collected() {
        let src = r#"
table 50116 T
{
    fields
    {
        field(1; A; Integer) { }
#if not CLOUD
        field(2; B; Text[2048])
#else
        field(2; B; Text[250])
#endif
        {
        }
#if not S31
        field(3; C; Integer) { }
        field(4; D; Decimal)
        {
            Caption = 'D';
#endif
            FieldClass = FlowField;
        }
    }
    keys
    {
        key(PK; A) { }
#if not C28
        key(K2; B) { }
        key(K3; C, B)
#else
        key(K2; C, B)
#endif
        {
        }
    }
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let obj = &af.objects[0];
        let fields: Vec<(i64, &str, &str)> = obj
            .fields
            .iter()
            .map(|f| (f.number, f.name.as_str(), f.field_class.as_str()))
            .collect();
        assert_eq!(
            fields,
            [
                (1, "A", "Normal"),
                (2, "B", "Normal"),
                (3, "C", "Normal"),
                (4, "D", "FlowField"),
            ]
        );
        assert_eq!(obj.fields[1].data_type, "Text[2048]", "first arm's header");
        assert_eq!(obj.keys, [vec!["a"], vec!["b"], vec!["c", "b"]]);
    }

    /// ENG-764: each key's `Enabled`: the default, both literals in any case, and not known when
    /// it is set in an `#if` arm (alone, or with another value in `#else`), as a whole-value
    /// `#if`, or in a split key's shared body under an arm. A disabled key keeps its members.
    #[test]
    fn a_key_says_whether_it_is_enabled() {
        let src = r#"table 50764 T
{
    fields
    {
        field(1; A; Integer) { }
        field(2; B; Integer) { }
    }
    keys
    {
        key(PK; A) { Clustered = true; }
        key(Plain; B) { }
        key(NoBody; B, A)
        key(Off; B) { Enabled = false; }
        key(OffUpper; B) { ENABLED = FALSE; }
        key(On; B) { Enabled = true; }
        key(Arm; B)
        {
#if X
            Enabled = false;
#endif
        }
        key(BothArms; B)
        {
#if X
            Enabled = false;
#else
            Enabled = true;
#endif
        }
        key(WholeValue; B)
        {
            Enabled =
#if X
            false;
#else
            true;
#endif
        }
#if X
        key(Split; A)
#else
        key(Split; B)
#endif
        {
            Enabled = false;
        }
    }
}
"#;
        let af = parse(src);
        let obj = &af.objects[0];
        assert_eq!(
            obj.keys_enabled,
            [
                Some(true),
                Some(true),
                Some(true),
                Some(false),
                Some(false),
                Some(true),
                None,
                None,
                None,
                Some(false),
            ]
        );
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        // A key that did not parse may have lost its property: not known.
        let broken = parse("table 50764 T\n{\n    keys { key(K; B) { Enabled false; } }\n}\n");
        assert_eq!(broken.objects[0].keys_enabled, [None]);
        assert_eq!(obj.keys.len(), obj.keys_enabled.len());
        assert_eq!(obj.keys.len(), obj.keys_conditional.len());
        assert_eq!(obj.keys[3], ["b"]);
    }

    /// #26: a field's ObsoleteState / ObsoleteReason reach the IR -- plain, and
    /// in the `#if` form BC actually uses (every arm reported, none picked).
    #[test]
    fn field_obsolete_state_and_reason_reach_the_ir() {
        let src = r#"
table 50120 T
{
    fields
    {
        field(1; Gone; Code[20])
        {
            ObsoleteState = Removed;
            ObsoleteReason = 'Use New instead.';
        }
        field(2; Moving; Code[20])
        {
#if not CLEAN24
            ObsoleteState = Pending;
#else
            ObsoleteState = Removed;
#endif
            ObsoleteReason = 'Replaced.';
        }
        field(3; Live; Code[20]) { }
        field(4; Amt; Decimal)
        {
#if not CLEAN24
            FieldClass = FlowField;
#endif
        }
        field(5; Split; Decimal)
        {
#if not CLEAN24
            FieldClass = FlowField;
#else
            FieldClass = Normal;
#endif
        }
    }
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let f = &af.objects[0].fields;
        // #62: an #if-wrapped FieldClass is read; disagreeing arms stay Normal.
        assert_eq!(f[3].field_class, "FlowField", "#if-wrapped FieldClass");
        assert_eq!(f[4].field_class, "Normal", "disagreeing arms");
        assert_eq!(f[0].field_class, "Normal");
        assert_eq!(f[0].obsolete_state, ["Removed"]);
        assert_eq!(f[0].obsolete_reason, ["Use New instead."]);
        assert_eq!(f[1].obsolete_state, ["Pending", "Removed"], "both #if arms");
        assert_eq!(f[1].obsolete_reason, ["Replaced."]);
        assert!(f[2].obsolete_state.is_empty() && f[2].obsolete_reason.is_empty());
    }

    /// Engine limits B5: a field's `CalcFormula` text is kept, one per `#if`
    /// arm, so the FlowField read rule can name its table.
    #[test]
    fn field_calc_formula_is_kept_per_arm() {
        let src = r#"
table 50121 T
{
    fields
    {
        field(1; Total; Decimal)
        {
            FieldClass = FlowField;
            CalcFormula = sum("Cust. Ledger Entry".Amount where("Customer No." = field("No.")));
        }
        field(2; Moving; Integer)
        {
            FieldClass = FlowField;
#if not CLEAN24
            CalcFormula = count("Old Entry");
#else
            CalcFormula = count("New Entry");
#endif
        }
        field(3; Plain; Integer) { }
    }
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let f = &af.objects[0].fields;
        assert_eq!(
            f[0].calc_formula,
            [r#"sum("Cust. Ledger Entry".Amount where("Customer No." = field("No.")))"#]
        );
        assert_eq!(
            f[1].calc_formula,
            [r#"count("Old Entry")"#, r#"count("New Entry")"#]
        );
        assert!(f[2].calc_formula.is_empty());
    }

    /// ENG-741: a field's `TableRelation` text is kept as written, one per
    /// `#if` arm (an `#if` inside the value stays in its text), marked when a
    /// build may lack it; its `OptionMembers` are read from the tree, blanks
    /// kept as `""` in place, comments dropped, and "not known" (`None`) for
    /// an `#if` inside the list and for a property in an `#if` arm; its
    /// `OptionCaption` is `None` for a property in an `#if` arm. The members
    /// shapes were confirmed with `tree-sitter parse` (2026-12-19): `,,` and a
    /// leading or trailing `,` give no node; a comment and an `#if` group are
    /// children of the `option_member_list`.
    #[test]
    fn field_table_relation_and_option_members_are_kept_per_arm() {
        let src = r#"
table 50122 T
{
    fields
    {
        field(1; "Customer No."; Code[20])
        {
            TableRelation = Customer."No." where(Blocked = const(" "));
        }
        field(2; Moving; Code[20])
        {
#if not CLEAN24
            TableRelation = "Old Entry";
#else
            TableRelation = "New Entry";
#endif
        }
        field(3; Status; Option)
        {
            OptionMembers = " ",Open,"In Progress",,Done;
            OptionCaption = ' ,Open,In Progress,,Done';
        }
        field(4; Kind; Option)
        {
#if not CLEAN24
            OptionMembers = A,B;
#else
            OptionMembers = A,B,C;
#endif
#if CLEAN24
            OptionCaption = 'A,B,C';
#endif
        }
        field(5; Plain; Integer) { }
        field(6; Commented; Option)
        {
            OptionMembers = One, // c
                Two;
        }
        field(7; Inline; Option)
        {
            OptionMembers = X,
#if CLEAN
                Y,
#endif
                Z;
        }
        field(8; Edges; Option)
        {
            OptionMembers = ,Table,"A""B",;
        }
        field(9; Solo; Option)
        {
            OptionMembers = Only;
        }
    }
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let f = &af.objects[0].fields;
        let some = |v: &[&str]| Some(v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(
            f[0].table_relation,
            [r#"Customer."No." where(Blocked = const(" "))"#]
        );
        assert!(!f[0].table_relation_in_some_builds);
        assert_eq!(f[1].table_relation, [r#""Old Entry""#, r#""New Entry""#]);
        assert!(f[1].table_relation_in_some_builds, "in `#if` arms");
        assert_eq!(
            f[2].option_members,
            [some(&["", "Open", "In Progress", "", "Done"])]
        );
        assert_eq!(
            f[2].option_caption,
            [Some(" ,Open,In Progress,,Done".to_string())]
        );
        assert_eq!(f[3].option_members, [None, None], "in `#if` arms");
        assert_eq!(f[3].option_caption, [None], "in some builds only");
        assert!(f[4].table_relation.is_empty() && f[4].option_members.is_empty());
        assert!(!f[4].table_relation_in_some_builds);
        assert_eq!(f[5].option_members, [some(&["One", "Two"])], "a comment");
        assert_eq!(f[6].option_members, [None], "an `#if` inside the list");
        assert_eq!(f[7].option_members, [some(&["", "Table", "A\"B", ""])]);
        assert_eq!(f[8].option_members, [some(&["Only"])]);
    }

    /// ENG-741: an `OptionCaption` (or enum value `Caption`) arm is never
    /// dropped: a value that is no plain literal is `None`, and so is a
    /// conditional property, beside a literal arm. Precondition stated by
    /// assignment (the properties are built by hand).
    #[test]
    fn arm_literals_keep_every_arm() {
        let origin = parse("table 1 T { Caption = 'x'; }").objects[0].properties[0]
            .origin
            .clone();
        let prop = |value: &str, conditional: bool| crate::ir::ObjectProperty {
            name: "optioncaption".into(),
            value: value.into(),
            origin: origin.clone(),
            conditional,
        };
        let props = [
            prop("'A,B'", false),
            prop("SomeLabel", false),
            prop("'A,B'", true),
        ];
        assert_eq!(
            crate::lower::arm_literals(&props, "optioncaption"),
            [Some("A,B".to_string()), None, None]
        );
    }

    /// A whole-value `#if` property gives one `ObjectProperty` per nonempty arm,
    /// nested conditionals included, never one entry holding the directive text.
    #[test]
    fn whole_value_preproc_property_gives_one_entry_per_arm() {
        let src = r#"
page 50118 P
{
    SourceTable =
#if A
        Customer
#elif B
#if C
        "Sales Header"
#else
        Item
#endif
#else
#endif
        ;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let values: Vec<&str> = af.objects[0]
            .properties
            .iter()
            .filter(|p| p.name == "sourcetable")
            .map(|p| p.value.as_str())
            .collect();
        assert_eq!(values, ["Customer", "\"Sales Header\"", "Item"]);
    }

    /// Grammar 8682cb5f (B11): a property value made of a RUN of whole-value `#if`
    /// groups (`preproc_conditional_property_value_sequence`) gives one entry per arm
    /// of every group, never one entry holding the directive text.
    #[test]
    fn property_value_run_gives_one_entry_per_arm_of_every_group() {
        let src = r#"
page 50119 P
{
    SourceTable =
#if X
        Customer;
#endif
#if not X
        Vendor;
#endif
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let values: Vec<&str> = af.objects[0]
            .properties
            .iter()
            .filter(|p| p.name == "sourcetable")
            .map(|p| p.value.as_str())
            .collect();
        assert_eq!(values, ["Customer", "Vendor"]);
    }

    /// Grammar 8682cb5f (B7b-1): an `#if` group in an `implements` list
    /// (`preproc_conditional_implements`) — every arm's interfaces are read, in order.
    #[test]
    fn implements_list_group_reads_every_arm() {
        let src = r#"
codeunit 50120 C implements IA,
#if X
    IB,
#else
    "I D",
#endif
    IC
{
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(af.objects[0].implements, ["IA", "IB", "I D", "IC"]);
    }

    /// Grammar 8682cb5f (B7b-1): an `#if` group in a key's field list
    /// (`preproc_conditional_field_list_items`) gives its FIRST arm's fields — key
    /// fields are ordered, and the union `a, b, d, c` is a key no build declares.
    #[test]
    fn key_field_list_group_reads_the_first_arm() {
        let src = r#"
table 50121 T
{
    fields
    {
        field(1; A; Integer) { }
    }
    keys
    {
        key(PK; A
#if X
            , B
#else
            , D
#endif
            , C)
        {
        }
    }
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(af.objects[0].keys, [["a", "b", "c"]]);
    }

    /// Grammar 8682cb5f (B7b-1): an `#if` group in a variable name list
    /// (`preproc_conditional_var_names`) declares every arm's names, in order.
    #[test]
    fn var_name_list_group_declares_every_arm() {
        let src = r#"
codeunit 50122 C
{
    var
        G1,
#if X
        G2,
#endif
        G3: Integer;

    procedure P()
    var
        A,
#if X
        B,
#else
        D,
#endif
        C: Text;
    begin
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let names = |v: &[crate::ir::VarDecl]| v.iter().map(|d| d.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&af.objects[0].globals), ["G1", "G2", "G3"]);
        let locals = &af.objects[0].routines[0].locals;
        assert_eq!(names(locals), ["A", "B", "D", "C"]);
        assert!(locals.iter().all(|d| d.ty.as_deref() == Some("Text")));
    }

    /// Grammar 8682cb5f (B7b-1): an `#if` group among attribute arguments
    /// (`preproc_conditional_attribute_args`) gives ONE arm's args, so every later
    /// position stays put (`[EventSubscriber]` reads its event name at `args[2]`). The
    /// arm is the first one the routine's build does not rule out: `First` takes the
    /// `#if X` arm, while `Second` exists only under `not X`, so it takes `#else`.
    #[test]
    fn attribute_args_group_reads_the_routines_arm() {
        let src = r#"
codeunit 50123 S
{
    [EventSubscriber(ObjectType::Table,
#if X
        Database::"New",
#else
        Database::"Old",
#endif
        'OnX', '', false, false)]
    local procedure First()
    begin
    end;

#if not X
    [EventSubscriber(ObjectType::Table,
#if X
        Database::"New",
#else
        Database::"Old",
#endif
        'OnX', '', false, false)]
    local procedure Second()
    begin
    end;
#endif
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let table_arg = |name: &str| {
            let r = af.objects[0]
                .routines
                .iter()
                .find(|r| r.name == name)
                .expect("routine");
            let args = &r.attributes_parsed[0].args;
            assert_eq!(args.len(), 6, "{name}: one arm's args, positions kept");
            match &af.ir.expr(args[1]).kind {
                ExprKind::DatabaseReference(s, None) => s.clone(),
                _ => panic!("{name}: args[1] is not a database reference"),
            }
        };
        assert_eq!(table_arg("First"), "Database::\"New\"");
        assert_eq!(table_arg("Second"), "Database::\"Old\"");
    }

    /// `preproc_split_modify`: `#if modify(A) #else modify(B) #endif { … }`. A trigger
    /// in its body belongs to the modified member (the first arm's target), as it does
    /// for a plain `modify`.
    #[test]
    fn split_modify_target_is_the_enclosing_member() {
        let src = r#"
pageextension 50117 PE extends P
{
    layout
    {
#if not C28
        modify(A)
#else
        modify(B)
#endif
        {
            trigger OnAfterValidate()
            begin
            end;
        }
    }
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let r = &af.objects[0].routines[0];
        assert_eq!(r.name, "OnAfterValidate");
        assert_eq!(
            r.enclosing_member.as_ref().map(|(n, _)| n.as_str()),
            Some("A")
        );
        assert!(!r.in_dataset_modify_context);
    }

    /// #71: an attribute keeps its own origin, so a routine's declaration span can
    /// start at its first attached attribute.
    #[test]
    fn attribute_origin_is_the_attribute_item() {
        let src = "codeunit 1 C\n{\n    [IntegrationEvent(false, false)]\n    [Obsolete('x', '1.0')]\n    procedure P()\n    begin\n    end;\n}\n";
        let af = parse(src);
        let r = &af.objects[0].routines[0];
        let rows: Vec<(u32, u32)> = r
            .attributes_parsed
            .iter()
            .map(|a| (a.origin.start.row, a.origin.start.column))
            .collect();
        assert_eq!(rows, vec![(2, 4), (3, 4)]);
        assert_eq!(
            r.origin.start.row, 4,
            "the routine node starts at the keyword"
        );
    }

    /// `(routine name, [(attribute name, conditional)])` of every routine.
    fn attr_conditionality(src: &str) -> Vec<(String, Vec<(String, bool)>)> {
        let af = parse(src);
        af.objects[0]
            .routines
            .iter()
            .map(|r| {
                (
                    r.name.clone(),
                    r.attributes_parsed
                        .iter()
                        .map(|a| (a.name.clone(), a.conditional))
                        .collect(),
                )
            })
            .collect()
    }

    /// Engine limits B2: an attribute is conditional when some build in which
    /// its routine exists does not have it. Each shape states its builds.
    #[test]
    fn an_attribute_only_some_builds_of_its_routine_have_is_conditional() {
        let t = |name: &str, c: bool| (name.to_string(), c);
        // In an arm the routine is not in: a build without X has no attribute.
        assert_eq!(
            attr_conditionality(
                "codeunit 1 C\n{\n#if X\n    [TryFunction]\n#endif\n    procedure P()\n    begin\n    end;\n}\n"
            ),
            vec![("P".to_string(), vec![t("TryFunction", true)])]
        );
        // In the routine's own arm: every build of P has it.
        assert_eq!(
            attr_conditionality(
                "codeunit 1 C\n{\n#if X\n    [TryFunction]\n    procedure P()\n    begin\n    end;\n#endif\n}\n"
            ),
            vec![("P".to_string(), vec![t("TryFunction", false)])]
        );
        // Before a wrapper whose arm holds R1: R1 (only in X builds) always
        // takes it; R2 takes it only in the builds without X.
        assert_eq!(
            attr_conditionality(
                "codeunit 1 C\n{\n    [TryFunction]\n#if X\n    procedure R1()\n    begin\n    end;\n#endif\n    procedure R2()\n    begin\n    end;\n}\n"
            ),
            vec![
                ("R1".to_string(), vec![t("TryFunction", false)]),
                ("R2".to_string(), vec![t("TryFunction", true)]),
            ]
        );
        // Past a wrapper whose arms hold no routine: every build carries it on.
        assert_eq!(
            attr_conditionality(
                "codeunit 1 C\n{\n    [TryFunction]\n#if X\n    // nothing\n#endif\n    procedure P()\n    begin\n    end;\n}\n"
            ),
            vec![("P".to_string(), vec![t("TryFunction", false)])]
        );
        // No `#if` at all.
        assert_eq!(
            attr_conditionality(
                "codeunit 1 C\n{\n    [TryFunction]\n    procedure P()\n    begin\n    end;\n}\n"
            ),
            vec![("P".to_string(), vec![t("TryFunction", false)])]
        );
        // An `#if` inside the arguments: one build's arguments are read.
        assert_eq!(
            attr_conditionality(
                "codeunit 1 C\n{\n    [Obsolete('r',\n#if X\n    '1.0'\n#else\n    '2.0'\n#endif\n    )]\n    procedure P()\n    begin\n    end;\n}\n"
            ),
            vec![("P".to_string(), vec![t("Obsolete", true)])]
        );
    }

    /// `(routine name, [(attribute name, another_declaration_lacks)])` of
    /// every routine; asserts no attribute here is `conditional` (each sits in
    /// its own declaration's arm).
    fn attr_lacks(src: &str) -> Vec<(String, Vec<(String, bool)>)> {
        let af = parse(src);
        af.objects[0]
            .routines
            .iter()
            .map(|r| {
                (
                    r.name.clone(),
                    r.attributes_parsed
                        .iter()
                        .map(|a| {
                            assert!(!a.conditional, "{}: own arm, every build", a.name);
                            (a.name.clone(), a.another_declaration_lacks)
                        })
                        .collect(),
                )
            })
            .collect()
    }

    /// Engine limits B2 (third review, final review): one routine declared in
    /// two `#if` arms is one row per arm; an attribute that one row carries
    /// and another does not is missing from the builds of the other arm, so
    /// it is marked `another_declaration_lacks` on the row that has it (a
    /// "may" for a reader judging the routine from outside), while its own
    /// row's builds all have it (not `conditional`). The same attribute on
    /// every row is not marked. An overload (other parameters) is another
    /// routine and is not compared.
    #[test]
    fn an_attribute_one_arm_of_a_routine_lacks_is_conditional() {
        let t = |name: &str, c: bool| (name.to_string(), c);
        let attr_conditionality = attr_lacks;
        // Two whole declarations.
        assert_eq!(
            attr_conditionality(
                "codeunit 1 C\n{\n#if X\n    [TryFunction]\n    procedure P()\n    begin\n    end;\n#else\n    procedure P()\n    begin\n    end;\n#endif\n}\n"
            ),
            vec![
                ("P".to_string(), vec![t("TryFunction", true)]),
                ("P".to_string(), vec![]),
            ]
        );
        // A split header, the attribute in the `#else` arm.
        assert_eq!(
            attr_conditionality(
                "codeunit 1 C\n{\n#if X\n    procedure P(a: Integer)\n#else\n    [TryFunction]\n    procedure P(a: Integer)\n#endif\n    begin\n    end;\n}\n"
            ),
            vec![
                ("P".to_string(), vec![]),
                ("P".to_string(), vec![t("TryFunction", true)]),
            ]
        );
        // The same attribute in both arms: every build has it.
        assert_eq!(
            attr_conditionality(
                "codeunit 1 C\n{\n#if X\n    [TryFunction]\n    procedure P()\n#else\n    [TryFunction]\n    procedure P()\n#endif\n    begin\n    end;\n}\n"
            ),
            vec![
                ("P".to_string(), vec![t("TryFunction", false)]),
                ("P".to_string(), vec![t("TryFunction", false)]),
            ]
        );
        // Overloads in no `#if` are two routines.
        assert_eq!(
            attr_conditionality(
                "codeunit 1 C\n{\n    [TryFunction]\n    procedure P(a: Integer)\n    begin\n    end;\n\n    procedure P(a: Text)\n    begin\n    end;\n}\n"
            ),
            vec![
                ("P".to_string(), vec![t("TryFunction", false)]),
                ("P".to_string(), vec![]),
            ]
        );
    }

    /// Engine limits B2: an object property in an `#if` arm, or with a
    /// whole-value `#if`, is conditional; one outside every `#if` is not.
    #[test]
    fn an_object_property_only_some_builds_have_is_conditional() {
        let af = parse(
            "codeunit 1 C\n{\n    Subtype = Normal;\n#if X\n    SingleInstance = true;\n#endif\n    TableNo =\n#if Y\n        Customer\n#else\n        Vendor\n#endif\n        ;\n}\n",
        );
        let got: Vec<(String, String, bool)> = af.objects[0]
            .properties
            .iter()
            .map(|p| (p.name.clone(), p.value.clone(), p.conditional))
            .collect();
        let t = |n: &str, v: &str, c: bool| (n.to_string(), v.to_string(), c);
        assert_eq!(
            got,
            vec![
                t("subtype", "Normal", false),
                t("singleinstance", "true", true),
                t("tableno", "Customer", true),
                t("tableno", "Vendor", true),
            ]
        );
    }

    /// #71: a header split across `#if` arms, with a shared attribute above the
    /// `#if` and one attribute inside each arm. Each arm's routine keeps the shared
    /// attribute's origin and its OWN arm attribute's origin, never the other arm's
    /// and never the split node's.
    #[test]
    fn split_header_attribute_origins_are_the_attribute_items() {
        let src = "codeunit 1 C\n{\n    [Obsolete('x', '1.0')]\n#if X\n    [IntegrationEvent(false, false)]\n    procedure Foo(A: Integer)\n#else\n    [BusinessEvent(false)]\n    procedure Foo(A: Integer; B: Integer)\n#endif\n    begin\n    end;\n}\n";
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let rows: Vec<Vec<(String, u32, u32)>> = af.objects[0]
            .routines
            .iter()
            .map(|r| {
                r.attributes_parsed
                    .iter()
                    .map(|a| (a.name.clone(), a.origin.start.row, a.origin.start.column))
                    .collect()
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                vec![
                    ("Obsolete".to_string(), 2, 4),
                    ("IntegrationEvent".to_string(), 4, 4)
                ],
                vec![
                    ("Obsolete".to_string(), 2, 4),
                    ("BusinessEvent".to_string(), 7, 4)
                ],
            ]
        );
    }

    /// #71 + #80: an attribute separated from its routine by a comment IS attached
    /// (a comment is trivia between the two, not the end of the attribute run), and
    /// it keeps its own origin, so the routine's declaration span reaches the
    /// attribute's line (row 2), above the comment.
    #[test]
    fn attribute_separated_by_comment_is_attached() {
        let src = "codeunit 1 C\n{\n    [IntegrationEvent(false, false)]\n    // note\n    procedure P()\n    begin\n    end;\n}\n";
        let af = parse(src);
        let r = &af.objects[0].routines[0];
        assert_eq!(r.name, "P");
        let names: Vec<&str> = r
            .attributes_parsed
            .iter()
            .map(|a| a.name.as_str())
            .collect();
        assert_eq!(
            names,
            vec!["IntegrationEvent"],
            "#80: the comment must not drop the attribute"
        );
        let rows: Vec<u32> = r
            .attributes_parsed
            .iter()
            .map(|a| a.origin.start.row)
            .collect();
        assert_eq!(rows, vec![2]);
    }

    /// #71: a multi-line attribute's origin starts at its FIRST line (`[`), so a
    /// routine's declaration span starts there, not at the attribute's last line.
    #[test]
    fn multi_line_attribute_origin_starts_at_its_first_line() {
        let src = "codeunit 1 C\n{\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"X\",\n        'OnFoo', '', false, false)]\n    local procedure H()\n    begin\n    end;\n}\n";
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let r = &af.objects[0].routines[0];
        let rows: Vec<(u32, u32)> = r
            .attributes_parsed
            .iter()
            .map(|a| (a.origin.start.row, a.origin.end.row))
            .collect();
        assert_eq!(rows, vec![(2, 3)]);
        assert_eq!(r.origin.start.row, 4);
    }

    // ---------------------------------------------------------------------
    // #80: an attribute separated from its routine by a comment, a pragma or an
    // `#if` line. Each test asserts the EXACT attribute-name list of every
    // routine it names, and the event-name argument (`args[2]`) of every
    // `[EventSubscriber]`.
    // ---------------------------------------------------------------------

    /// #80: the attribute names of every routine called `name` in object `obj`,
    /// one list per routine (overloads and per-arm copies), in source order.
    fn attrs_all(af: &crate::ir::AlFile, obj: usize, name: &str) -> Vec<Vec<String>> {
        af.objects[obj]
            .routines
            .iter()
            .filter(|r| r.name == name)
            .map(|r| r.attributes_parsed.iter().map(|a| a.name.clone()).collect())
            .collect()
    }

    /// #80: the attribute names of the ONE routine called `name` in object `obj`.
    fn attrs(af: &crate::ir::AlFile, obj: usize, name: &str) -> Vec<String> {
        let all = attrs_all(af, obj, name);
        assert_eq!(all.len(), 1, "{name}: expected exactly one routine");
        all.into_iter().next().unwrap()
    }

    /// #80: `(first parameter name, attribute names)` of every routine called `name`
    /// in object `obj`, so two overloads (or two split-header arms) are told apart.
    fn attrs_by_param(
        af: &crate::ir::AlFile,
        obj: usize,
        name: &str,
    ) -> Vec<(String, Vec<String>)> {
        af.objects[obj]
            .routines
            .iter()
            .filter(|r| r.name == name)
            .map(|r| {
                (
                    r.params.first().map(|p| p.name.clone()).unwrap_or_default(),
                    r.attributes_parsed.iter().map(|a| a.name.clone()).collect(),
                )
            })
            .collect()
    }

    /// #80: the source text of argument `i` of every `[EventSubscriber]` on the ONE
    /// routine called `name` in object `obj`, in attribute order.
    fn subscriber_arg(
        af: &crate::ir::AlFile,
        src: &str,
        obj: usize,
        name: &str,
        i: usize,
    ) -> Vec<String> {
        let rs: Vec<_> = af.objects[obj]
            .routines
            .iter()
            .filter(|r| r.name == name)
            .collect();
        assert_eq!(rs.len(), 1, "{name}: expected exactly one routine");
        rs[0]
            .attributes_parsed
            .iter()
            .filter(|a| a.name.eq_ignore_ascii_case("EventSubscriber"))
            .map(|a| {
                let id = *a
                    .args
                    .get(i)
                    .unwrap_or_else(|| panic!("{name}: EventSubscriber has no args[{i}]"));
                src[af.ir.expr(id).origin.byte()].to_string()
            })
            .collect()
    }

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// ENG-592: `@'…'` is one argument in its own place, and the ones after it keep
    /// theirs. Two in a row reach the lowerer as one `ERROR` and stay unreadable.
    /// Proofs (each red): no check that the string is alone in its `ERROR`; `ERROR`s
    /// after the list dropped; a stray comma kept; `ERROR`s before the list kept.
    #[test]
    fn a_verbatim_attribute_argument_is_read_alone_only() {
        let read = |args: &str| {
            let src = format!(
                "codeunit 50100 T\n{{\n    [EventSubscriber(ObjectType::Table, Database::T, {args})]\n    procedure H()\n    begin\n    end;\n}}\n"
            );
            let af = parse(&src);
            let a = &af.objects[0].routines[0].attributes_parsed[0];
            a.args[2..]
                .iter()
                .map(|id| match &af.ir.expr(*id).kind {
                    crate::ir::ExprKind::Literal(crate::ir::Literal::Text(t)) => t.clone(),
                    crate::ir::ExprKind::Literal(crate::ir::Literal::Bool(b)) => b.to_string(),
                    _ => "?".to_string(),
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            read("@'OnE', '', false, true"),
            names(&["@'OnE'", "''", "false", "true"])
        );
        assert_eq!(
            read("'OnE', @'My Field', false, true"),
            names(&["'OnE'", "@'My Field'", "false", "true"])
        );
        assert_eq!(
            read("@'OnE', @'My Field', false, true"),
            names(&["?", "false", "true"])
        );
        // The last argument: its `ERROR` is after the list, not in it.
        assert_eq!(read("'OnE', @'My Field'"), names(&["'OnE'", "@'My Field'"]));
        assert_eq!(read("@'OnE', @'My Field'"), names(&["?"]));
        // A stray comma is an `ERROR` there too, and no argument.
        assert_eq!(read("'OnE',"), names(&["'OnE'"]));
        // Beside an `#if` group the `ERROR` has no comma.
        assert_eq!(
            read("\n#if X\n 'OnE',\n#else\n 'OnF',\n#endif\n @'My Field', false, true"),
            names(&["'OnE'", "@'My Field'", "false", "true"])
        );
        // One BEFORE the list must not move to its end.
        let src = "codeunit 50100 T\n{\n    [Obsolete(@'Use New', '25.0')]\n    procedure H()\n    begin\n    end;\n}\n";
        let af = parse(src);
        assert_eq!(af.objects[0].routines[0].attributes_parsed[0].args.len(), 1);
    }

    /// GRM-06 × ENG-592: a split attribute (an `#if` cutting its brackets, grammar 3752d75d)
    /// reads `@'…'` in its own place too. On that grammar (checked with `tree-sitter
    /// parse`) an arm's LAST `@'…'` is an `ERROR` piece of the split node beside the arm's
    /// list, not in it; in the head form it sits between the arm's list and the shared list
    /// after `#endif`, and stays before that list's arguments. Proofs (each red, 2026-12-15):
    /// `ERROR` pieces dropped by the split path; an `ERROR` joining the LAST list instead of
    /// the one before it (the head-form row).
    #[test]
    fn a_split_attribute_reads_a_verbatim_argument_in_its_place() {
        let read = |src: &str| {
            let af = parse(src);
            let a = &af.objects[0].routines[0].attributes_parsed[0];
            a.args[2..]
                .iter()
                .map(|id| match &af.ir.expr(*id).kind {
                    crate::ir::ExprKind::Literal(crate::ir::Literal::Text(t)) => t.clone(),
                    crate::ir::ExprKind::Literal(crate::ir::Literal::Bool(b)) => b.to_string(),
                    _ => "?".to_string(),
                })
                .collect::<Vec<_>>()
        };
        // Tail form: the arm the build reads ends with `@'…'`.
        assert_eq!(
            read(
                "codeunit 50100 T\n{\n    [EventSubscriber(\n#if X\n    ObjectType::Table, Database::T, 'OnE', @'My Field')]\n#else\n    ObjectType::Table, Database::T, 'OnE', 'F')]\n#endif\n    procedure H()\n    begin\n    end;\n}\n"
            ),
            names(&["'OnE'", "@'My Field'"])
        );
        // Head form: `@'…'` ends the arm, the shared arguments follow `#endif`.
        assert_eq!(
            read(
                "codeunit 50100 T\n{\n#if X\n    [EventSubscriber(ObjectType::Table, Database::T, 'OnE', @'My Field',\n#else\n    [EventSubscriber(ObjectType::Table, Database::T, 'OnE', 'F',\n#endif\n    false, true)]\n    procedure H()\n    begin\n    end;\n}\n"
            ),
            names(&["'OnE'", "@'My Field'", "false", "true"])
        );
        // Head form, `@'…'` last in the shared part after `#endif` (sol's review).
        assert_eq!(
            read(
                "codeunit 50100 T\n{\n#if X\n    [EventSubscriber(ObjectType::Table, Database::T,\n#else\n    [EventSubscriber(ObjectType::Table, Database::U,\n#endif\n    'OnE', @'My Field')]\n    procedure H()\n    begin\n    end;\n}\n"
            ),
            names(&["'OnE'", "@'My Field'"])
        );
        // The arm the build does not read keeps its own `@'…'` (sol's review).
        assert_eq!(
            read(
                "codeunit 50100 T\n{\n    [EventSubscriber(\n#if X\n    ObjectType::Table, Database::T, 'OnE', 'F')]\n#else\n    ObjectType::Table, Database::T, 'OnE', @'My Field')]\n#endif\n    procedure H()\n    begin\n    end;\n}\n"
            ),
            names(&["'OnE'", "'F'"])
        );
    }

    /// A1 (#80): a line comment, `///` doc comments and a same-line trailing
    /// comment between an attribute and its routine do not drop the attribute.
    #[test]
    fn attribute_survives_a_line_comment() {
        let src = r#"codeunit 50100 T
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::T, 'OnFire', '', false, false)]
    // note
    local procedure Handler()
    begin
    end;

    /// <summary>doc</summary>
    [Scope('OnPrem')]
    /// <summary>doc2</summary>
    procedure DocComment()
    begin
    end;

    [Scope('OnPrem')] // trailing
    procedure TrailingComment()
    begin
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(attrs(&af, 0, "Handler"), names(&["EventSubscriber"]));
        assert_eq!(
            subscriber_arg(&af, src, 0, "Handler", 2),
            names(&["'OnFire'"])
        );
        assert_eq!(attrs(&af, 0, "DocComment"), names(&["Scope"]));
        assert_eq!(attrs(&af, 0, "TrailingComment"), names(&["Scope"]));
    }

    /// A2 (#80): a one-line and a multi-line block comment do not drop the attribute.
    #[test]
    fn attribute_survives_a_block_comment() {
        let src = r#"codeunit 50100 T
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::T, 'OnFire', '', false, false)]
    /* note */
    local procedure Handler()
    begin
        Commit();
    end;

    [IntegrationEvent(false, false)]
    /*
       multi
       line
    */
    procedure OnFire()
    begin
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(attrs(&af, 0, "Handler"), names(&["EventSubscriber"]));
        assert_eq!(
            subscriber_arg(&af, src, 0, "Handler", 2),
            names(&["'OnFire'"])
        );
        assert_eq!(attrs(&af, 0, "OnFire"), names(&["IntegrationEvent"]));
    }

    /// A3 (#80): `#pragma`, `#region`/`#endregion` and `#define`/`#undef` lines
    /// (the grammar's extras) do not drop the attribute.
    #[test]
    fn attribute_survives_pragma_and_region_lines() {
        let src = r#"codeunit 50100 T
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::T, 'OnFire', '', false, false)]
#pragma warning disable AA0150
    local procedure Handler()
    begin
    end;
#pragma warning restore AA0150

    [IntegrationEvent(false, false)]
#region R
    procedure OnFire()
    begin
    end;
#endregion

    [Scope('OnPrem')]
#define FOO
#undef FOO
    procedure DefineUndef()
    begin
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(attrs(&af, 0, "Handler"), names(&["EventSubscriber"]));
        assert_eq!(
            subscriber_arg(&af, src, 0, "Handler", 2),
            names(&["'OnFire'"])
        );
        assert_eq!(attrs(&af, 0, "OnFire"), names(&["IntegrationEvent"]));
        assert_eq!(attrs(&af, 0, "DefineUndef"), names(&["Scope"]));
    }

    /// A4 (#80): a 3-line attribute followed by a comment keeps all 6 arguments.
    #[test]
    fn multi_line_attribute_survives_a_comment() {
        let src = r#"codeunit 50100 T
{
    [EventSubscriber(ObjectType::Codeunit,
        Codeunit::T, 'OnFire', '',
        false, false)]
    // c
    local procedure Multi()
    begin
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(attrs(&af, 0, "Multi"), names(&["EventSubscriber"]));
        let all: Vec<String> = (0..6)
            .map(|i| subscriber_arg(&af, src, 0, "Multi", i).join("|"))
            .collect();
        assert_eq!(
            all,
            names(&[
                "ObjectType::Codeunit",
                "Codeunit::T",
                "'OnFire'",
                "''",
                "false",
                "false"
            ])
        );
    }

    /// A5 (#80): two attributes split by a comment are both kept, in source order.
    #[test]
    fn attributes_split_by_a_comment_are_both_kept_in_order() {
        let src = r#"codeunit 50100 T
{
    [Scope('OnPrem')]
    // c
    [NonDebuggable]
    procedure TwoAttrs()
    begin
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(
            attrs(&af, 0, "TwoAttrs"),
            names(&["Scope", "NonDebuggable"])
        );
    }

    /// A6 (#80): an `#if` that wraps only attributes gives the routine every live
    /// arm's attributes (union-read), plus any attribute written before the `#if`.
    #[test]
    fn if_wrapping_only_attributes_gives_every_live_arm() {
        let src = r#"codeunit 50100 T
{
#if not CLEAN25
    [Obsolete('x', '25.0')]
#endif
    procedure OnlyAttrs()
    begin
    end;

    [Scope('OnPrem')]
#if not CLEAN25
    [Obsolete('x', '25.0')]
#endif
    procedure MixedBefore()
    begin
    end;

    [Scope('OnPrem')]
#if X
    [NonDebuggable]
#else
    [Obsolete('x', '25.0')]
#endif
    procedure MixedBeforeElse()
    begin
    end;

#if CLEAN25
    [EventSubscriber(ObjectType::Codeunit, Codeunit::T, 'OnA', '', false, false)]
#else
    [EventSubscriber(ObjectType::Codeunit, Codeunit::T, 'OnB', '', false, false)]
#endif
    local procedure PerArm()
    begin
    end;

#if A
    [Scope('OnPrem')]
#elif B
    [NonDebuggable]
#else
    [Obsolete('x', '25.0')]
#endif
    procedure Elif()
    begin
    end;

#if A
#if B
    [Scope('OnPrem')]
#endif
#endif
    procedure Nested()
    begin
    end;

#if A
    // c
    [Scope('OnPrem')]
    /* d */
#endif
    procedure TriviaInArm()
    begin
    end;

    [Scope('OnPrem')]
#if not CLEAN25
#pragma warning disable AL0432
#endif
    procedure PragmaInIf()
    begin
    end;

    [Scope('OnPrem')]
#if A
#endif
    procedure EmptyIf()
    begin
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(attrs(&af, 0, "OnlyAttrs"), names(&["Obsolete"]));
        assert_eq!(attrs(&af, 0, "MixedBefore"), names(&["Scope", "Obsolete"]));
        assert_eq!(
            attrs(&af, 0, "MixedBeforeElse"),
            names(&["Scope", "NonDebuggable", "Obsolete"])
        );
        assert_eq!(
            attrs(&af, 0, "PerArm"),
            names(&["EventSubscriber", "EventSubscriber"])
        );
        assert_eq!(
            subscriber_arg(&af, src, 0, "PerArm", 2),
            names(&["'OnA'", "'OnB'"])
        );
        assert_eq!(
            attrs(&af, 0, "Elif"),
            names(&["Scope", "NonDebuggable", "Obsolete"])
        );
        assert_eq!(attrs(&af, 0, "Nested"), names(&["Scope"]));
        assert_eq!(attrs(&af, 0, "TriviaInArm"), names(&["Scope"]));
        assert_eq!(attrs(&af, 0, "PragmaInIf"), names(&["Scope"]));
        assert_eq!(attrs(&af, 0, "EmptyIf"), names(&["Scope"]));
    }

    /// A7 (#80, negative control): an attribute in a dead arm attaches to nothing,
    /// and a routine in a dead arm is not collected. Inside `#if X`, the inner
    /// `#if not X` arm is dead, so `DeadArm` has no attribute. Inside `#if not X`,
    /// `#if X procedure P` is dead (P is absent) and the attribute falls through to Q.
    #[test]
    fn if_attribute_in_a_dead_arm_is_not_attached() {
        let src = r#"codeunit 50100 T
{
#if X
#if not X
    [Scope('OnPrem')]
#endif
    procedure DeadArm()
    begin
    end;
#endif

#if not X
    [Scope('OnPrem')]
#if X
    procedure P()
    begin
    end;
#endif
    procedure Q()
    begin
    end;
#endif
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(attrs(&af, 0, "DeadArm"), Vec::<String>::new());
        assert!(attrs_all(&af, 0, "P").is_empty(), "P is in a dead arm");
        assert_eq!(attrs(&af, 0, "Q"), names(&["Scope"]));
    }

    /// A7b (#80): inside `#if X`, `[A] #if X procedure P #endif procedure Q` — the
    /// arm is decided TRUE, so no build falls through to Q: P has A, Q has nothing.
    #[test]
    fn fall_through_is_dead_when_an_arm_is_decided_true() {
        let src = r#"codeunit 50100 T
{
#if X
    [Scope('OnPrem')]
#if X
    procedure P()
    begin
    end;
#endif
    procedure Q()
    begin
    end;
#endif
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(attrs(&af, 0, "P"), names(&["Scope"]));
        assert_eq!(attrs(&af, 0, "Q"), Vec::<String>::new());
    }

    /// A8 (#80): an attribute before an `#if` that wraps the routine reaches the
    /// routine in each arm. With an `#else` it does not leak to the next routine;
    /// without one it also reaches the next routine (the no-arm-taken build).
    #[test]
    fn attribute_before_if_reaches_each_arm_and_does_not_leak() {
        let src = r#"codeunit 50100 T
{
    [Scope('OnPrem')]
#if X
    procedure P(I: Integer)
    begin
    end;
#else
    procedure P(T: Text)
    begin
    end;
#endif
    procedure Q()
    begin
    end;

    [Scope('OnPrem')]
#if X
    procedure P2()
    begin
    end;
#endif
    procedure Q2()
    begin
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(
            attrs_by_param(&af, 0, "P"),
            vec![
                ("I".to_string(), names(&["Scope"])),
                ("T".to_string(), names(&["Scope"]))
            ]
        );
        assert_eq!(attrs(&af, 0, "Q"), Vec::<String>::new());
        assert_eq!(attrs(&af, 0, "P2"), names(&["Scope"]));
        assert_eq!(attrs(&af, 0, "Q2"), names(&["Scope"]));
    }

    /// A9 (#80): one attribute that reaches a routine by two `#if` paths (a
    /// pragma-only `#if X/#else`) is attached ONCE. The later `#if X procedure Z`
    /// keeps `X` relevant, so the two paths stay distinct up to `P`.
    #[test]
    fn attribute_reaching_a_routine_by_two_paths_is_attached_once() {
        let src = r#"codeunit 50100 T
{
    [Scope('OnPrem')]
#if X
#pragma warning disable AA0001
#else
#pragma warning disable AA0002
#endif
    procedure P()
    begin
    end;

#if X
    procedure Z()
    begin
    end;
#endif
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(attrs(&af, 0, "P"), names(&["Scope"]));
        assert_eq!(attrs(&af, 0, "Z"), Vec::<String>::new());
    }

    /// A10 (#80): a comment between an attribute and a trigger, and between an
    /// attribute and an interface procedure, does not drop the attribute.
    #[test]
    fn attribute_survives_a_comment_before_a_trigger_and_an_interface_procedure() {
        let src = r#"codeunit 50100 T
{
    [NonDebuggable]
    // c
    trigger OnRun()
    begin
    end;
}

interface I
{
    [Obsolete('x', '25.0')]
    // c
    procedure IProc();
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(attrs(&af, 0, "OnRun"), names(&["NonDebuggable"]));
        assert_eq!(attrs(&af, 1, "IProc"), names(&["Obsolete"]));
    }

    /// A11 (#80, negative controls): a `var` section still ends the attribute run;
    /// an attribute dangling at the end of a table's `fields` body does not reach
    /// the table's procedure; an attribute dangling at the end of one object does
    /// not reach the next object.
    #[test]
    fn attribute_is_still_dropped_by_a_var_section_and_at_body_end() {
        let src = r#"codeunit 50100 T
{
    [Scope('OnPrem')]
    var
        G: Integer;

    procedure AfterVar()
    begin
    end;
}

table 50100 Tb
{
    fields
    {
        field(1; A; Integer) { }
        [Scope('OnPrem')]
    }

    procedure TP()
    begin
    end;
}

codeunit 50101 D1
{
    procedure P()
    begin
    end;

    [Scope('OnPrem')]
}

codeunit 50102 D2
{
    procedure First()
    begin
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(attrs(&af, 0, "AfterVar"), Vec::<String>::new());
        assert_eq!(attrs(&af, 1, "TP"), Vec::<String>::new());
        assert_eq!(attrs(&af, 2, "P"), Vec::<String>::new());
        assert_eq!(attrs(&af, 3, "First"), Vec::<String>::new());
    }

    /// A13 (#80): `[A] #if X P #endif #if X R #endif Q`. A survives the first
    /// wrapper only in the not-X build, so the second `#if X` arm (R) never sees
    /// it, while P (X build) and Q (not-X build) both have it.
    #[test]
    fn fall_through_guard_blocks_a_later_arm_of_the_same_condition() {
        let src = r#"codeunit 50100 T
{
    [Scope('OnPrem')]
#if X
    procedure P()
    begin
    end;
#endif
#if X
    procedure R()
    begin
    end;
#endif
    procedure Q()
    begin
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(attrs(&af, 0, "P"), names(&["Scope"]));
        assert_eq!(attrs(&af, 0, "R"), Vec::<String>::new());
        assert_eq!(attrs(&af, 0, "Q"), names(&["Scope"]));
    }

    /// #80 review: the A13 shape spelled `# if`/`# endif` and `#IF`/`#ENDIF`, which
    /// the grammar's scanner accepts. Projection must still see the second `X`
    /// condition, or the `{X:false}` fall-through guard loses `X` and `R` gets `Scope`.
    #[test]
    fn projection_sees_spaced_and_upper_case_directives() {
        let src = r#"codeunit 50100 T
{
    [Scope('OnPrem')]
# if X
    procedure P()
    begin
    end;
# endif
#IF X
    procedure R()
    begin
    end;
#ENDIF
    procedure Q()
    begin
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(attrs(&af, 0, "P"), names(&["Scope"]));
        assert_eq!(attrs(&af, 0, "R"), Vec::<String>::new());
        assert_eq!(attrs(&af, 0, "Q"), names(&["Scope"]));
    }

    /// A14 (#80): an attribute inside `#if not X`, carried to H across the
    /// `#endif`, reads its `#if X 'OnA' #else 'OnB'` argument group under its own
    /// arm (not-X), so H subscribes to 'OnB' only.
    #[test]
    fn carried_attribute_args_read_under_their_arm() {
        let src = r#"codeunit 50100 T
{
#if not X
    [EventSubscriber(ObjectType::Codeunit, Codeunit::T,
#if X
        'OnA',
#else
        'OnB',
#endif
        '', false, false)]
#endif
    local procedure H()
    begin
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(attrs(&af, 0, "H"), names(&["EventSubscriber"]));
        assert_eq!(subscriber_arg(&af, src, 0, "H", 2), names(&["'OnB'"]));
    }

    /// A15 (#80): an attribute inside `#if X` reaches only the `#if X` arm of the
    /// following split header, `P(I)`, never the `#else` arm `P(T)`.
    #[test]
    fn guarded_attribute_reaches_only_its_split_header_arm() {
        let src = r#"codeunit 50100 T
{
#if X
    [Scope('OnPrem')]
#endif
#if X
    procedure P(I: Integer)
#else
    procedure P(T: Text)
#endif
    begin
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(
            attrs_by_param(&af, 0, "P"),
            vec![
                ("I".to_string(), names(&["Scope"])),
                ("T".to_string(), Vec::<String>::new())
            ]
        );
    }

    /// Final review F1 (#80): the guard `not (X or Y)` records `{X:false, Y:false}`,
    /// but the split header's first arm (`#if X or Y`) records no literals, so a
    /// literal-only check keeps it. That arm is unreachable under the guard (its
    /// condition is decided false), so only the `#else` arm `P(b)` gets the attribute.
    #[test]
    fn guarded_attribute_skips_an_unreachable_split_header_arm() {
        let src = r#"codeunit 50100 T
{
#if not (X or Y)
    [EventSubscriber(ObjectType::Codeunit, Codeunit::T, 'OnFire', '', false, false)]
#endif
#if X or Y
    procedure P(a: Integer)
#else
    procedure P(b: Text)
#endif
    begin
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(
            attrs_by_param(&af, 0, "P"),
            vec![
                ("a".to_string(), Vec::<String>::new()),
                ("b".to_string(), names(&["EventSubscriber"]))
            ]
        );
    }

    /// Final review F3/G7 (#80): an attribute with an `#if` group in its arguments
    /// reaches H by two paths (`X` and `not X`) that read different arguments, so both
    /// selections survive, but the group is reported ONCE.
    #[test]
    fn attribute_arg_group_issue_is_reported_once() {
        let src = r#"codeunit 50100 T
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::T,
#if X
        'OnA',
#else
        'OnB',
#endif
        '', false, false)]
#if X
#else
#endif
    local procedure H()
    begin
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(
            subscriber_arg(&af, src, 0, "H", 2),
            names(&["'OnA'", "'OnB'"])
        );
        let n = af
            .issues
            .iter()
            .filter(|i| i.message.starts_with("`#if` inside attribute arguments"))
            .count();
        assert_eq!(n, 1, "issues: {:?}", af.issues);
    }

    /// Final review G5 (#80): `consistent` validates BOTH operands, so a contradiction
    /// inside the first one is not copied through.
    #[test]
    fn consistent_rejects_a_contradictory_first_operand() {
        use super::consistent;
        let x = |v| ("X".to_string(), v);
        assert_eq!(consistent(&[x(true), x(false)], &[]), None);
        assert_eq!(consistent(&[], &[x(true), x(false)]), None);
        assert_eq!(consistent(&[x(true)], &[x(true)]), Some(vec![x(true)]));
    }

    /// Final review G5 (#80): inside `#if X`, a split header's `#if not X` arm is no
    /// build, so the attribute inside that arm attaches nothing to it.
    #[test]
    fn contradictory_context_in_node_attribute_attaches_nothing() {
        let src = r#"codeunit 50100 T
{
#if X
#if not X
    [Scope('OnPrem')]
    procedure P(a: Integer)
#else
    procedure P(b: Text)
#endif
    begin
    end;
#endif
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(
            attrs_by_param(&af, 0, "P"),
            vec![
                ("a".to_string(), Vec::<String>::new()),
                ("b".to_string(), Vec::<String>::new())
            ]
        );
    }

    /// Final review G6 (#80), a STATED LIMIT, not a goal: the running context records
    /// only symbol LITERALS. The first group is chosen under `X or Y`, which records
    /// none, so it does not constrain the second group (`not X and not Y`), and `H`
    /// reads `'PubA'` with `'OnA'` although no build has both. If this test starts
    /// failing because the context got smarter, update it and the CHANGELOG bullet.
    #[test]
    fn sibling_groups_under_a_disjunction_are_not_correlated() {
        let src = r#"codeunit 50100 T
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::T,
#if X or Y
        'PubA',
#else
        'PubB',
#endif
#if not X and not Y
        'OnA',
#else
        'OnB',
#endif
        '', false, false)]
    local procedure H()
    begin
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(subscriber_arg(&af, src, 0, "H", 2), names(&["'PubA'"]));
        assert_eq!(subscriber_arg(&af, src, 0, "H", 3), names(&["'OnA'"]));
    }

    /// Review round 2 (#80): the attribute flow scales linearly in two pathological
    /// shapes. (1) Many attributes before one `#if X` wrapper holding many procedures:
    /// each pending entry evaluates the wrapper's directives, never all its children.
    /// (2) One attribute under a long single-path guard (`#if X0 and … and Xn`)
    /// crossing many known-true `#if Xi` wrappers, with every `Xi` mentioned again
    /// later (one `#if X0 or … or Xn` after the routine) so no literal is projected
    /// away: each guard join is a hashed, linear check, not a nested scan. The sizes
    /// make the quadratic forms take minutes in a debug build (measured: see the #80
    /// review-fix report) against seconds now. Run on a big stack: the `and` and `or`
    /// chains nest `n` deep.
    #[test]
    fn attribute_flow_scales_linearly() {
        const ATTRS: usize = 20000;
        const SYMS: usize = 16000;
        const WRAPPERS: usize = 300;
        std::thread::Builder::new()
            .stack_size(256 << 20)
            .spawn(|| {
                let mut a = String::from("codeunit 50100 T\n{\n");
                for _ in 0..ATTRS {
                    a.push_str("    [Scope('OnPrem')]\n");
                }
                a.push_str("#if X\n");
                for i in 0..ATTRS {
                    a.push_str(&format!(
                        "    procedure P{i}(a: Integer)\n    begin\n    end;\n"
                    ));
                }
                a.push_str("#endif\n    procedure Q(b: Integer)\n    begin\n    end;\n}\n");
                let af = parse(&a);
                assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
                let count = |af: &crate::ir::AlFile, name: &str| {
                    attrs_by_param(af, 0, name)
                        .into_iter()
                        .map(|(_, v)| v.len())
                        .collect::<Vec<_>>()
                };
                assert_eq!(count(&af, "P0"), vec![ATTRS]);
                assert_eq!(count(&af, "P1"), vec![0]);
                assert_eq!(count(&af, "Q"), vec![ATTRS]);

                let all: Vec<String> = (0..SYMS).map(|i| format!("X{i}")).collect();
                let mut b = format!("codeunit 50100 T\n{{\n#if {}\n", all.join(" and "));
                b.push_str("    [Scope('OnPrem')]\n");
                for s in &all[..WRAPPERS] {
                    b.push_str(&format!("#if {s}\n#endif\n"));
                }
                b.push_str("    procedure P(a: Integer)\n    begin\n    end;\n");
                b.push_str(&format!("#if {}\n#endif\n#endif\n}}\n", all.join(" or ")));
                let af = parse(&b);
                assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
                assert_eq!(
                    attrs_by_param(&af, 0, "P"),
                    vec![("a".to_string(), vec!["Scope".to_string()])]
                );
            })
            .expect("spawn")
            .join()
            .expect("test thread");
    }

    /// A16 (#80): a contradictory path (`#if X … #elif not X` falling through, or
    /// an `#elif X` after `#if X`) describes no build, so it attaches nothing.
    #[test]
    fn contradictory_guard_paths_attach_nothing() {
        let src = r#"codeunit 50100 T
{
    [Scope('OnPrem')]
#if X
    procedure P()
    begin
    end;
#elif not X
    procedure R()
    begin
    end;
#endif
    procedure Q()
    begin
    end;

#if X
    [Scope('OnPrem')]
#elif X
    [NonDebuggable]
#endif
    procedure H()
    begin
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(attrs(&af, 0, "P"), names(&["Scope"]));
        assert_eq!(attrs(&af, 0, "R"), names(&["Scope"]));
        assert_eq!(attrs(&af, 0, "Q"), Vec::<String>::new());
        assert_eq!(attrs(&af, 0, "H"), names(&["Scope"]));
    }

    /// A17 (#80): 40 pragma-only `#if Xi/#else` wrappers over distinct symbols,
    /// none read later, keep ONE pending entry, so the attribute still attaches
    /// (no 2^40 path blow-up, no cap).
    #[test]
    fn many_pragma_only_wrappers_stay_bounded() {
        let mut src = String::from("codeunit 50100 T\n{\n    [Scope('OnPrem')]\n");
        for i in 1..=40 {
            src.push_str(&format!(
                "#if X{i}\n#pragma warning disable AA0001\n#else\n#pragma warning disable AA0002\n#endif\n"
            ));
        }
        src.push_str("    procedure P()\n    begin\n    end;\n}\n");
        let af = parse(&src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(attrs(&af, 0, "P"), names(&["Scope"]));
        assert!(
            af.issues.iter().all(|i| !i.message.contains("64")),
            "no path-cap issue expected"
        );
    }

    /// GRM-02 (tree-sitter-al 5.2.0, item 102): an empty `#if` group right after
    /// a routine header is a `preproc_pragma_only` child of the preamble or the
    /// var block, and the lowerer descends through it: the var section after it
    /// still gives the routine its locals. On 5.1.0 the first shape ERRORed and
    /// lost `V`; the second kept only `V`. No known real
    /// code and none of this repo's fixtures has it (all trees identical across
    /// the bump); these are the grammar's own fixture cases.
    #[test]
    fn an_empty_group_after_a_routine_header_keeps_the_var_section() {
        let preamble = "codeunit 50100 D\n{\n#if A\n    procedure P()\n#if B\n#endif\n    var\n        V: Integer;\n#else\n    procedure P(I: Integer)\n#endif\n    begin\n    end;\n}\n";
        let af = parse(preamble);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let locals: Vec<Vec<String>> = af.objects[0]
            .routines
            .iter()
            .map(|r| r.locals.iter().map(|l| l.name.clone()).collect())
            .collect();
        assert_eq!(locals, vec![vec!["V".to_string()], vec![]]);

        let var_block = "codeunit 50100 C\n{\n    procedure P()\n#if A\n    var\n        V: Integer;\n#else\n#if B\n#endif\n    var\n        W: Integer;\n#endif\n    begin\n    end;\n}\n";
        let af = parse(var_block);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let r = &af.objects[0].routines[0];
        let names: Vec<&str> = r.locals.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["V", "W"]);
    }

    /// A18 (#80): a nested argument group is read under the arm chosen for its
    /// parent group: inside `#if Y`, the `#if not Y` arm is dead, so the reading
    /// is 'OnA' (never 'Never', which no build has).
    #[test]
    fn nested_attribute_arg_group_reads_under_the_chosen_arm() {
        let src = r#"codeunit 1 C
{
    [EventSubscriber(ObjectType::Codeunit, 1,
#if Y
#if not Y
        'Never',
#else
        'OnA',
#endif
#else
        'OnB',
#endif
        '', false, false)]
    local procedure H()
    begin
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(attrs(&af, 0, "H"), names(&["EventSubscriber"]));
        assert_eq!(subscriber_arg(&af, src, 0, "H", 2), names(&["'OnA'"]));
    }

    /// A19 (#80): each exact path keeps its own argument reading. P exists only
    /// under X and Y, so it reads 'OnA'; H is reached under {X, not Y} and {not X},
    /// both of which read 'OnB', so H has exactly one subscriber, to 'OnB'.
    #[test]
    fn exact_paths_keep_their_argument_reading() {
        let src = r#"codeunit 1 C
{
    [EventSubscriber(ObjectType::Codeunit, 1,
#if X and Y
        'OnA',
#else
        'OnB',
#endif
        '', false, false)]
#if X
#if Y
    local procedure P()
    begin
    end;
#endif
#endif
    local procedure H()
    begin
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(attrs(&af, 0, "P"), names(&["EventSubscriber"]));
        assert_eq!(subscriber_arg(&af, src, 0, "P", 2), names(&["'OnA'"]));
        assert_eq!(attrs(&af, 0, "H"), names(&["EventSubscriber"]));
        assert_eq!(subscriber_arg(&af, src, 0, "H", 2), names(&["'OnB'"]));
    }

    /// A20 (#80): sibling argument groups in one attribute share one running
    /// context: choosing `Codeunit::PubA` (X) makes the event-name group choose its
    /// X arm, 'OnA' — the pair one build really has.
    #[test]
    fn sibling_attribute_arg_groups_share_one_context() {
        let src = r#"codeunit 1 C
{
    [EventSubscriber(ObjectType::Codeunit,
#if X
        Codeunit::PubA,
#else
        Codeunit::PubB,
#endif
#if not X
        'OnB',
#else
        'OnA',
#endif
        '', false, false)]
    local procedure H2()
    begin
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(attrs(&af, 0, "H2"), names(&["EventSubscriber"]));
        assert_eq!(
            subscriber_arg(&af, src, 0, "H2", 1),
            names(&["Codeunit::PubA"])
        );
        assert_eq!(subscriber_arg(&af, src, 0, "H2", 2), names(&["'OnA'"]));
    }

    /// A21 (#80): attributes keep source order on a routine even when one arrives
    /// by fall-through and the other from inside a consumed arm.
    #[test]
    fn attributes_keep_source_order_across_a_consuming_arm() {
        let src = r#"codeunit 1 C
{
    [Scope('OnPrem')]
#if X
    procedure P3()
    begin
    end;

    [NonDebuggable]
#endif
    procedure Q3()
    begin
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(attrs(&af, 0, "P3"), names(&["Scope"]));
        assert_eq!(attrs(&af, 0, "Q3"), names(&["Scope", "NonDebuggable"]));
    }

    /// A22 (#80): seven pragma-only wrappers over X1..X7, then a routine guarded by
    /// all seven. Every symbol stays relevant, so the attribute reaches P/Q through
    /// more than 64 distinct paths. It is DROPPED, and loudly: exactly one
    /// `SyntaxIssue` names the 64-path limit, at the attribute.
    #[test]
    fn too_many_relevant_paths_drops_with_a_syntax_issue() {
        let src = r#"codeunit 1 C
{
    [Scope('OnPrem')]
#if X1
#pragma warning disable AA0001
#else
#pragma warning disable AA0002
#endif
#if X2
#pragma warning disable AA0001
#else
#pragma warning disable AA0002
#endif
#if X3
#pragma warning disable AA0001
#else
#pragma warning disable AA0002
#endif
#if X4
#pragma warning disable AA0001
#else
#pragma warning disable AA0002
#endif
#if X5
#pragma warning disable AA0001
#else
#pragma warning disable AA0002
#endif
#if X6
#pragma warning disable AA0001
#else
#pragma warning disable AA0002
#endif
#if X7
#pragma warning disable AA0001
#else
#pragma warning disable AA0002
#endif
#if X1 and X2 and X3 and X4 and X5 and X6 and X7
    procedure P()
    begin
    end;
#endif
    procedure Q()
    begin
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(attrs(&af, 0, "P"), Vec::<String>::new());
        assert_eq!(attrs(&af, 0, "Q"), Vec::<String>::new());
        let cap: Vec<_> = af
            .issues
            .iter()
            .filter(|i| i.message.contains("64"))
            .collect();
        assert_eq!(
            cap.len(),
            1,
            "exactly one path-cap issue expected, issues: {:?}",
            af.issues.iter().map(|i| &i.message).collect::<Vec<_>>()
        );
        assert_eq!(
            (cap[0].origin.start.row, cap[0].origin.start.column),
            (2, 4),
            "the issue is at the attribute"
        );
    }

    /// A23 (#80): deduplication runs per split-header arm AFTER the arm filter. The
    /// pragma-only `#if X/#else` gives `[Scope]` two paths, {X} and {not X}; each
    /// split-header arm keeps the matching one, so BOTH `P2(I)` and `P2(T)` have it.
    #[test]
    fn dedup_after_split_header_arm_filter() {
        let src = r#"codeunit 1 C
{
    [Scope('OnPrem')]
#if X
#pragma warning disable AA0001
#else
#pragma warning disable AA0002
#endif
#if X
    procedure P2(I: Integer)
#else
    procedure P2(T: Text)
#endif
    begin
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(
            attrs_by_param(&af, 0, "P2"),
            vec![
                ("I".to_string(), names(&["Scope"])),
                ("T".to_string(), names(&["Scope"]))
            ]
        );
    }

    /// The `Implementation` values of one lowered enum value, as `&str`s.
    fn enum_impls(v: &crate::ir::EnumValueDecl) -> Vec<&str> {
        v.implementations.iter().map(String::as_str).collect()
    }

    /// #264: an enum's values are lowered in document order, each with its raw
    /// `Implementation` property value; a value with no body property has none.
    #[test]
    fn enum_values_are_lowered_with_implementations() {
        let src = r#"
enum 50102 "K" implements "I", "J"
{
    value(0; A) { Implementation = "I" = "Impl A", "J" = "Impl J"; }
    value(1; "B C") { }
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let values = &af.objects[0].enum_values;
        assert_eq!(values.len(), 2);
        assert_eq!(values[0].name, "A");
        assert_eq!(
            enum_impls(&values[0]),
            [r#""I" = "Impl A", "J" = "Impl J""#]
        );
        assert_eq!(values[1].name, "B C");
        assert!(values[1].implementations.is_empty());
    }

    /// Round-4 literal routes: an enum extension's values are lowered too,
    /// with their `Implementation` (an extension value names its own).
    #[test]
    fn enum_extension_values_are_lowered_with_implementations() {
        let src = r#"
enumextension 50103 "K Ext" extends "K"
{
    value(10; Extra) { Implementation = "I" = "Impl X"; }
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let values = &af.objects[0].enum_values;
        assert_eq!(values.len(), 1);
        assert_eq!(values[0].name, "Extra");
        assert_eq!(enum_impls(&values[0]), [r#""I" = "Impl X""#]);
    }

    /// ENG-741: an enum value's ordinal and `Caption` (the leading literal,
    /// as a field's; `None` for a property only some builds have), shapes
    /// confirmed with `tree-sitter parse` (`value_id`, a `caption_value` with
    /// attributes, a value inside an `#if`).
    #[test]
    fn enum_value_ordinals_and_captions_are_lowered() {
        let src = r#"
enum 50104 "P Kind"
{
    value(0; " ") { Caption = ' '; }
    value(1; Open) { Caption = 'Open', Comment = 'c'; }
    value(7; "It's") { Caption = 'It''s'; }
    value(8; Armed)
    {
#if CLEAN
        Caption = 'New';
#endif
    }
#if CLEAN
    value(2; Late) { }
#endif
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let got: Vec<_> = af.objects[0]
            .enum_values
            .iter()
            .map(|v| (v.name.as_str(), v.ordinal, v.caption.clone()))
            .collect();
        let c = |s: &str| vec![Some(s.to_string())];
        assert_eq!(
            got,
            [
                (" ", Some(0), c(" ")),
                ("Open", Some(1), c("Open")),
                ("It's", Some(7), c("It's")),
                ("Armed", Some(8), vec![None]),
                ("Late", Some(2), vec![]),
            ]
        );
    }

    /// #264: an `#if` around a value's `Implementation` gives one entry per arm.
    #[test]
    fn enum_value_implementation_if_arms_give_one_entry_per_arm() {
        let src = r#"
enum 50102 K implements I
{
    value(0; A)
    {
#if X
        Implementation = "I" = "P";
#else
        Implementation = "I" = "Q";
#endif
    }
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let values = &af.objects[0].enum_values;
        assert_eq!(values.len(), 1);
        assert_eq!(enum_impls(&values[0]), [r#""I" = "P""#, r#""I" = "Q""#]);
    }

    /// #264 (Task 1 review, I1): an `#if` BETWEEN implementation list elements
    /// is not split. The value keeps ONE entry whose text still holds the
    /// directive, which the Task 2 consumer reads as "cannot close".
    #[test]
    fn enum_value_implementation_element_if_stays_one_raw_entry() {
        let src = r#"
enum 50102 K implements I, J
{
    value(0; A)
    {
        Implementation = "I" = "P"
#if X
        , "J" = "Q"
#endif
        ;
    }
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let values = &af.objects[0].enum_values;
        assert_eq!(values.len(), 1);
        let impls = enum_impls(&values[0]);
        assert_eq!(impls.len(), 1, "{impls:?}");
        assert!(impls[0].contains('#'), "{impls:?}");
    }

    /// #264 (Review Focus 5): a value declared only inside an `#if` wrapper is
    /// still lowered, with its implementation.
    #[test]
    fn enum_value_inside_if_wrapper_is_lowered() {
        let src = r#"
enum 50102 K implements I
{
    value(0; A) { Implementation = "I" = "O"; }
#if CLEAN27
    value(1; X) { Implementation = "I" = "P"; }
#endif
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let values = &af.objects[0].enum_values;
        let names: Vec<&str> = values.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, ["A", "X"]);
        assert_eq!(enum_impls(&values[1]), [r#""I" = "P""#]);
    }

    /// #264: only Enum and (round-4 literal routes) EnumExtension objects
    /// carry enum values.
    #[test]
    fn non_enum_objects_have_no_enum_values() {
        let src = r#"
codeunit 50100 C
{
}

table 50101 T
{
    fields
    {
        field(1; A; Integer) { }
    }
}

enumextension 50103 E extends K
{
    value(5; Z) { Implementation = "I" = "P"; }
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        assert_eq!(af.objects.len(), 3);
        // Round-4 literal routes: an enum extension's values are lowered
        // too (`enum_extension_values_are_lowered_with_implementations`);
        // a codeunit and a table carry none.
        assert!(af.objects[..2].iter().all(|o| o.enum_values.is_empty()));
        assert_eq!(af.objects[2].enum_values.len(), 1);
    }

    /// Date, time and datetime literals lower to their own `Literal` variants,
    /// not to `Unknown` (intent-evidence step 3: `if X = 0D then`).
    #[test]
    fn date_time_literals_are_lowered() {
        let src = r#"
codeunit 50100 C
{
    procedure P()
    var
        D: Date;
        T: Time;
        DT: DateTime;
    begin
        D := 20240101D;
        T := 0T;
        DT := 0DT;
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let lits: Vec<String> = af
            .ir
            .iter_exprs()
            .filter_map(|e| match &e.kind {
                ExprKind::Literal(Literal::Date(t)) => Some(format!("date {t}")),
                ExprKind::Literal(Literal::Time(t)) => Some(format!("time {t}")),
                ExprKind::Literal(Literal::DateTime(t)) => Some(format!("datetime {t}")),
                _ => None,
            })
            .collect();
        assert_eq!(lits, ["date 20240101D", "time 0T", "datetime 0DT"]);
        assert!(
            !af.ir
                .iter_exprs()
                .any(|e| matches!(e.kind, ExprKind::Unknown)),
            "no literal lowers to Unknown"
        );
    }

    /// G52: a label declaration carries its text and whether it is locked, and
    /// only a `Label` declaration carries one.
    #[test]
    fn label_declarations_carry_text_and_locked() {
        let src = r#"
codeunit 50100 C
{
    var
        G: Label 'it''s', Locked = true;

    procedure P()
    var
        A: Label '{3e91d07c-58ab-4c26-9f14-60b2c8d75ea3}', Locked = true;
        B: Label 'b', Comment = 'c';
        C: Label 'c', Locked = false;
        D: Label 'd', Locked = true, Locked = false;
        E: Label 'e', MaxLength = 5, Locked = true;
        N: Integer;
    begin
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        // G52 pins text and locked only; the other attributes are
        // `label_attributes_and_text_consts_are_kept`'s.
        let lv = |text: &str, locked: bool| Some((Some(text.to_string()), locked));
        let tl = |l: &Option<Box<crate::ir::LabelValue>>| {
            l.as_deref().map(|l| (l.text.clone(), l.locked))
        };
        assert_eq!(tl(&af.objects[0].globals[0].label), lv("it's", true));
        let labels: Vec<_> = af.objects[0].routines[0]
            .locals
            .iter()
            .map(|l| (l.name.as_str(), tl(&l.label)))
            .collect();
        assert_eq!(
            labels,
            vec![
                ("A", lv("{3e91d07c-58ab-4c26-9f14-60b2c8d75ea3}", true)),
                ("B", lv("b", false)),
                ("C", lv("c", false)),
                ("D", lv("d", false)),
                ("E", lv("e", true)),
                ("N", None),
            ]
        );
    }

    /// Grammar 5.1.0 (B7b-1d): a label's attributes may sit in `#if` groups. A
    /// `Locked` in a group holds in some builds only, so the label is no constant;
    /// another grouped attribute leaves a direct `Locked = true` as it is.
    #[test]
    fn grouped_label_locked_makes_no_constant() {
        let src = "codeunit 50100 C
{
    var
        F: Label 'f', Locked = true
#if X
, Locked = false
#endif
;
        G: Label 'g', Locked = true
#if X
, Comment = 'c'
#endif
;
        H: Label 'h'
#if X
, Locked = true
#endif
;
}
";
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let locked: Vec<_> = af.objects[0]
            .globals
            .iter()
            .map(|g| (g.name.as_str(), g.label.as_ref().map(|l| l.locked)))
            .collect();
        assert_eq!(
            locked,
            [("F", Some(false)), ("G", Some(true)), ("H", Some(false))]
        );
    }

    /// Intent evidence step 1: a label's `Comment`, `MaxLength` and any other
    /// attribute, and a `TextConst`'s text and translations. Shapes checked
    /// against `tree-sitter parse` (grammar `label_attribute`, `ml_value_list`).
    #[test]
    fn label_attributes_and_text_consts_are_kept() {
        let src = r#"
codeunit 50100 C
{
    var
        L: Label 'x %1', Comment = '%1 = it''s no', MaxLength = 30, Locked = false, Foo = 3;
        R: Label 'r', Comment = 'first', Comment = 'second', MaxLength = true;
        V: Label @'verb', Comment = 'c';
        T: TextConst DEU = 'Hallo %1', ENU = 'Hello %1', FRA = 'Ça va';
        U: TextConst DEU = 'Nur';
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let label = |name: &str| {
            af.objects[0]
                .globals
                .iter()
                .find(|g| g.name == name)
                .and_then(|g| g.label.as_deref().cloned())
                .unwrap_or_else(|| panic!("{name} has a label value"))
        };
        let s = |x: &str| x.to_string();
        let pair = |a: &str, b: &str| (s(a), s(b));
        assert_eq!(
            label("L"),
            crate::ir::LabelValue {
                text: Some(s("x %1")),
                locked: false,
                comment: Some(s("%1 = it's no")),
                max_length: Some(30),
                other: vec![pair("Foo", "3")],
                translations: vec![],
            }
        );
        assert_eq!(
            label("R"),
            crate::ir::LabelValue {
                text: Some(s("r")),
                comment: Some(s("first")),
                other: vec![pair("Comment", "'second'"), pair("MaxLength", "true")],
                ..Default::default()
            }
        );
        assert_eq!(
            label("V"),
            crate::ir::LabelValue {
                text: None,
                comment: Some(s("c")),
                ..Default::default()
            }
        );
        assert_eq!(
            label("T"),
            crate::ir::LabelValue {
                text: Some(s("Hello %1")),
                translations: vec![pair("DEU", "Hallo %1"), pair("FRA", "Ça va")],
                ..Default::default()
            }
        );
        assert_eq!(
            label("U"),
            crate::ir::LabelValue {
                text: Some(s("Nur")),
                ..Default::default()
            }
        );
    }

    #[test]
    fn al_string_literal_text_reads_doubled_quotes() {
        use crate::ir::al_string_literal_text as t;
        assert_eq!(t("'a''b'").as_deref(), Some("a'b"));
        assert_eq!(t("''").as_deref(), Some(""));
        assert_eq!(t("'a'b'"), None);
        assert_eq!(t("a"), None);
        assert_eq!(t("'"), None);
    }

    /// Intent evidence step 2: field `Caption` / `ToolTip` / `OptionCaption` text.
    /// Shapes checked with `tree-sitter parse`: `Caption = 'x', Comment = 'c';` is
    /// a `caption_value` (literal, then its attributes), a plain `ToolTip = 'x';`
    /// is a bare `string_literal`, and a `#if` around the property is a
    /// `preproc_conditional` in the field body.
    #[test]
    fn field_captions_tooltips_and_option_captions_reach_the_ir() {
        let src = r#"
table 50130 T
{
    fields
    {
        field(1; Status; Option)
        {
            Caption = 'It''s', Comment = 'c';
            ToolTip = 'Tip';
            OptionCaption = 'A,B', Locked = true;
        }
        field(2; Armed; Code[20])
        {
#if CLEAN
            Caption = 'New';
#else
            Caption = 'Old';
#endif
        }
        field(3; Bare; Integer) { }
    }
}
tableextension 50131 TE extends Customer
{
    fields
    {
        field(50100; "Ext Field"; Text[30])
        {
            Caption = 'Ext ''Field''';
            ToolTip = 'Says it''s here.', Comment = 'tt';
        }
        modify(Name)
        {
            Caption = 'Changed';
        }
    }
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let f = &af.objects[0].fields;
        assert_eq!(f[0].caption, ["It's"], "first literal, `''` unescaped");
        assert_eq!(f[0].tooltip, ["Tip"]);
        assert_eq!(f[0].option_caption, [Some("A,B".to_string())]);
        assert_eq!(f[1].caption, ["New", "Old"], "one per #if arm");
        assert!(f[2].caption.is_empty() && f[2].tooltip.is_empty());
        let te = &af.objects[1];
        assert_eq!(te.kind, crate::ir::ObjectKind::TableExtension);
        assert_eq!(te.fields.len(), 1, "a `modify(Name)` is no field");
        assert_eq!(te.fields[0].caption, ["Ext 'Field'"]);
        assert_eq!(te.fields[0].tooltip, ["Says it's here."]);
    }

    #[test]
    fn leading_literal_text_reads_only_a_leading_literal() {
        use super::leading_literal_text as t;
        assert_eq!(t("'a''b', Comment = 'c'").as_deref(), Some("a'b"));
        assert_eq!(t("'x'").as_deref(), Some("x"));
        assert_eq!(t("'x' , Locked = true").as_deref(), Some("x"));
        assert_eq!(t("Page \"C\""), None);
        assert_eq!(t("'x' + 'y'"), None);
        assert_eq!(t("'open"), None);
    }

    /// Page and page-extension actions: nested in `area` / `group` / `addlast`, in
    /// `#if` arms, with caption, tooltip, `RunObject`, and the `OnAction` trigger
    /// linked to its `RoutineDecl`. Shapes checked with `tree-sitter parse`
    /// (`actions_section > action_body > action_area_section > action_body >
    /// action_group_section > action_group_body > action_declaration`).
    #[test]
    fn page_actions_reach_the_ir_with_their_triggers() {
        let src = r#"
page 50132 P
{
    actions
    {
        area(Processing)
        {
            group(G)
            {
                action(Post)
                {
                    Caption = 'Post', Comment = 'x';
                    ToolTip = 'Posts it.';
                    RunObject = Page "Customer Card";
                    trigger OnAction()
                    begin
                    end;
                }
            }
#if CLEAN
            action(A1)
            {
                Caption = 'New';
                trigger OnAction()
                begin
                end;
            }
#else
            action(A1)
            {
                Caption = 'Old';
            }
#endif
            action(A2)
            {
                ToolTip =
#if X
                    'T1';
#else
                    'T2';
#endif
            }
        }
    }
    procedure Helper()
    begin
    end;
}
pageextension 50133 PE extends "Customer List"
{
    actions
    {
        addlast(Processing)
        {
            action(Ext)
            {
                Caption = 'Ext';
                trigger OnAction()
                begin
                end;
            }
        }
        modify(Post)
        {
            Caption = 'Changed';
        }
    }
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let page = &af.objects[0];
        let names: Vec<&str> = page.actions.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["Post", "A1", "A1", "A2"], "every #if arm");
        let post = &page.actions[0];
        assert_eq!(post.kind, "action");
        assert_eq!(post.caption, ["Post"]);
        assert_eq!(post.tooltip, ["Posts it."]);
        assert_eq!(post.run_object, ["Page \"Customer Card\""]);
        assert_eq!(post.triggers.len(), 1);
        let on_action = &page.routines[post.triggers[0]];
        assert_eq!(on_action.kind, crate::ir::RoutineKind::Trigger);
        assert_eq!(
            on_action.enclosing_member.as_ref().unwrap().1.byte(),
            post.origin.byte()
        );
        assert_eq!(page.actions[1].caption, ["New"]);
        assert_eq!(page.actions[1].triggers.len(), 1);
        assert_eq!(page.actions[2].caption, ["Old"]);
        assert!(
            page.actions[2].triggers.is_empty(),
            "the #else arm has none"
        );
        assert_ne!(
            page.actions[1].triggers, post.triggers,
            "each action its own trigger"
        );
        assert_eq!(page.actions[3].tooltip, ["T1", "T2"], "whole-value #if");
        assert!(page.actions[3].run_object.is_empty());
        let helper = page.routines.iter().position(|r| r.name == "Helper");
        assert!(
            page.actions
                .iter()
                .all(|a| !a.triggers.contains(&helper.unwrap())),
            "a procedure is no action trigger"
        );
        let pe = &af.objects[1];
        assert_eq!(pe.actions.len(), 1, "a `modify(Post)` is no declaration");
        assert_eq!(pe.actions[0].name, "Ext");
        assert_eq!(pe.actions[0].caption, ["Ext"]);
        assert_eq!(pe.actions[0].triggers.len(), 1);
        assert_eq!(
            pe.routines[pe.actions[0].triggers[0]].kind,
            crate::ir::RoutineKind::Trigger
        );
        // A codeunit has no actions.
        let cu = parse("codeunit 50134 C\n{\n}\n");
        assert!(cu.objects[0].actions.is_empty());
    }

    /// The LSP's on-demand action lookup and the IR read the same action: its
    /// raw `Caption` value's leading literal is the IR caption.
    #[test]
    fn symbol_props_and_ir_agree_on_an_action() {
        let src = "page 50135 P\n{\n    actions\n    {\n        area(Processing)\n        {\n            \
                   fileuploadaction(Up)\n            {\n                Caption = 'Upload ''it''', \
                   Comment = 'c';\n            }\n        }\n    }\n}\n";
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let a = &af.objects[0].actions[0];
        assert_eq!(a.kind, "fileuploadaction");
        let props = crate::lookup_symbol_properties(src, crate::SymbolDeclKind::Action, "Up")
            .expect("the LSP lookup finds the same action");
        let caption = props
            .properties
            .iter()
            .find(|p| p.name == "Caption")
            .expect("Caption");
        assert_eq!(
            super::leading_literal_text(&caption.value).as_deref(),
            Some("Upload 'it'")
        );
        assert_eq!(a.caption, ["Upload 'it'"]);
    }

    /// Doc comments: the run of lone `//` / `///` lines directly above a routine
    /// (from its first attribute), a field or an action. Comments are `extras`
    /// and hang on whatever node is open (`tree-sitter parse`: the `///` above a
    /// field is a child of `fields_section`, the one above an action a child of
    /// `action_group_section`), so the run is read by line number.
    #[test]
    fn doc_comment_runs_attach_by_line() {
        let src = r#"
table 50136 T
{
    fields
    {
        /// Field doc
        field(1; A; Integer) { }

        // Not adjacent: a blank line follows.

        field(2; B; Integer) { }
    }
}
page 50137 P
{
    actions
    {
        area(Processing)
        {
            group(G)
            {
                // Doc one
                /// Doc two
                action(Post)
                {
                }
            }
        }
    }

    #region R
    /// Proc doc
    [Scope('OnPrem')]
    procedure Attributed()
    begin
    end;
    #endregion

    /// Above a region
    #region R2
    procedure InRegion()
    begin
    end;
    #endregion

    // Broken run

    procedure Q()
    begin
    end;

    /* block */
    procedure Blocked()
    begin
    end;
    procedure Next()
    begin
    end; // trailing, not a doc
    procedure After()
    begin
    end;
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let f = &af.objects[0].fields;
        assert_eq!(f[0].doc.as_deref(), Some("Field doc"));
        assert_eq!(f[1].doc, None, "a blank line breaks the run");
        let p = &af.objects[1];
        assert_eq!(p.actions[0].doc.as_deref(), Some("Doc one\nDoc two"));
        let doc = |n: &str| {
            p.routines
                .iter()
                .find(|r| r.name == n)
                .unwrap()
                .doc()
                .map(str::to_string)
        };
        assert_eq!(
            doc("Attributed").as_deref(),
            Some("Proc doc"),
            "read above the attribute"
        );
        assert_eq!(
            doc("InRegion").as_deref(),
            Some("Above a region"),
            "a #region line does not break the run"
        );
        assert_eq!(doc("Q"), None, "a blank line breaks the run");
        assert_eq!(doc("Blocked"), None, "a block comment is no doc line");
        assert_eq!(doc("Next"), None);
        assert_eq!(doc("After"), None, "a trailing comment is no doc line");
    }

    /// `AlFile::comments`: every comment once, in source order, as written, with
    /// own-line versus trailing and line versus block told apart.
    #[test]
    fn file_comment_list_tells_trailing_from_own_line() {
        let src = "codeunit 50138 C\n{\n    // own\n    procedure P()\n    begin\n        \
                   Message('x'); // trailing\n        /* block */ Message('y');\n    end;\n}\n";
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let got: Vec<(&str, bool, bool, u32)> = af
            .comments
            .iter()
            .map(|c| (c.text.as_str(), c.block, c.own_line, c.origin.start.row))
            .collect();
        assert_eq!(
            got,
            [
                ("// own", false, true, 2),
                ("// trailing", false, false, 5),
                ("/* block */", true, true, 6),
            ]
        );
    }

    /// Engine limits B2: a statement-position `#if` chain is ONE group whose
    /// branches are alternatives, never spliced into one statement sequence. The
    /// group records whether some build takes no branch (no `#else`); a chain whose
    /// one live branch every build takes (the routine's own `#if` decides it) is
    /// spliced as plain statements; each branch's block starts at its directive.
    #[test]
    fn statement_if_chains_are_groups_of_alternatives() {
        use crate::ir::{BlockItem, PreprocGroup};
        let src = r#"
codeunit 50139 G
{
    procedure IfElse()
    begin
#if A
        exit;
#else
        Second();
#endif
        After();
    end;

    procedure NoElse()
    begin
#if not A
        exit;
#endif
        After();
    end;

    procedure Elif()
    begin
#if A
        First();
#elif B
        Second();
#endif
    end;

#if A
    procedure Decided()
    begin
#if A
        exit;
#endif
#if not A
        Dead();
#endif
        After();
    end;
#endif
}
"#;
        let af = parse(src);
        assert_eq!(af.parse_status, crate::ir::ParseStatus::Clean);
        let items = |name: &str| -> &[BlockItem] {
            let r = af.objects[0]
                .routines
                .iter()
                .find(|r| r.name == name)
                .unwrap_or_else(|| panic!("no routine {name}"));
            &af.ir.block(r.body.expect("body")).items
        };
        let group = |item: &BlockItem| -> (usize, bool, Vec<u32>) {
            let BlockItem::Preproc(PreprocGroup {
                branches,
                falls_through,
                ..
            }) = item
            else {
                panic!("expected a #if group");
            };
            let rows = branches
                .iter()
                .map(|&b| af.ir.block(b).origin.start.row)
                .collect();
            (branches.len(), *falls_through, rows)
        };
        let stmt_kinds = |items: &[BlockItem]| -> Vec<&'static str> {
            items
                .iter()
                .map(|i| match i {
                    BlockItem::Stmt(s) => match af.ir.stmt(*s).kind {
                        StmtKind::Exit(_) => "exit",
                        StmtKind::Call(_) => "call",
                        _ => "other",
                    },
                    BlockItem::Preproc(_) => "group",
                })
                .collect()
        };

        // `#if … #else … #endif`: two branches, no build skips both; the call after
        // the group is a sibling of the group, not of the `exit`.
        let it = items("IfElse");
        assert_eq!(stmt_kinds(it), ["group", "call"]);
        assert_eq!(group(&it[0]), (2, false, vec![5, 7]));

        // No `#else`: the implicit empty branch.
        let it = items("NoElse");
        assert_eq!(stmt_kinds(it), ["group", "call"]);
        assert_eq!(group(&it[0]), (1, true, vec![15]));

        // `#if … #elif … #endif`: two branches and the build that takes neither.
        let it = items("Elif");
        assert_eq!(stmt_kinds(it), ["group"]);
        assert_eq!(group(&it[0]).0, 2);
        assert!(group(&it[0]).1);

        // Under the routine's own `#if A`, the inner `#if A` is taken by every build
        // (spliced) and `#if not A` by none (dropped).
        assert_eq!(stmt_kinds(items("Decided")), ["exit", "call"]);
    }

    /// Grammar 5.0.0 #32: `preproc_split_trigger_preamble` — a trigger header and var
    /// region per arm, one shared body. Each arm is a trigger holding the shared call.
    #[test]
    fn split_trigger_preamble_yields_one_trigger_per_arm() {
        let src = "codeunit 50100 C
{
#if X
    trigger OnRun()
    var
        A: Integer;
#else
    trigger OnRun()
    var
        B: Integer;
#endif
    begin
        Foo();
    end;
}
";
        let af = parse(src);
        let rs = &af.objects[0].routines;
        assert_eq!(rs.len(), 2, "one trigger per arm");
        for (r, local, sym) in [(&rs[0], "A", true), (&rs[1], "B", false)] {
            assert_eq!(r.kind, crate::ir::RoutineKind::Trigger);
            assert_eq!(r.name, "OnRun");
            assert_eq!(r.locals.len(), 1);
            assert_eq!(r.locals[0].name, local);
            assert_eq!(r.preproc_context(), [("X".to_string(), sym)]);
            assert!(call_reachable(&af, r.body.expect("shared body"), "Foo"));
        }
    }

    /// ENG-652 (Opus r1 P3-5): a whole object in nested `#if` arms carries both levels,
    /// outer first, on the object and on each routine; an object in an arm that
    /// contradicts its enclosing arm (`#if A` inside `#if not A`) is in no build and is
    /// not lowered.
    ///
    /// DISCRIMINATION (2026-12-17): `object_nodes` passing `ctx` in place of `inner`
    /// fails it (two objects: the nested arm is judged against the wrong context).
    /// Dropping both the dead-arm skip (`live`) and the `consistent` check fails it
    /// (two objects); either one alone stays green (measured): each covers the other
    /// for this shape.
    #[test]
    fn a_nested_whole_object_arm_carries_both_levels() {
        let src = "#if A
#if not B
codeunit 50100 C
{
    procedure P()
    begin
    end;
}
#endif
#else
#if A
codeunit 50100 C
{
}
#endif
#endif
";
        let af = parse(src);
        assert_eq!(af.objects.len(), 1, "the contradictory copy is not lowered");
        let both = [("A".to_string(), true), ("B".to_string(), false)];
        assert_eq!(af.objects[0].preproc_context, both);
        assert_eq!(af.objects[0].routines[0].preproc_context(), both);
    }

    /// Grammar 5.0.0 item 77: an arm of a split procedure may be a nested group of
    /// headers. Each nested arm is a routine, and its context holds both levels (the
    /// outer `#if` true for the nested arms, its nesting condition per arm).
    #[test]
    fn nested_header_group_yields_one_routine_per_arm_with_both_levels_in_context() {
        let src = "codeunit 50100 C
{
#if X
#if Y
    [Inner]
    procedure Q()
#else
    procedure Q(I: Integer)
#endif
#else
    procedure Q(J: Code[10])
#endif
    begin
        Bar();
    end;
}
";
        let af = parse(src);
        let rs = &af.objects[0].routines;
        let t = |s: &str, v| (s.to_string(), v);
        let shape: Vec<_> = rs
            .iter()
            .map(|r| {
                (
                    r.name.as_str(),
                    r.params.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
                    r.preproc_context().to_vec(),
                    r.attributes.clone(),
                )
            })
            .collect();
        assert_eq!(
            shape,
            [
                (
                    "Q",
                    vec![],
                    vec![t("X", true), t("Y", true)],
                    vec!["inner".to_string()],
                ),
                ("Q", vec!["I"], vec![t("X", true), t("Y", false)], vec![]),
                ("Q", vec!["J"], vec![t("X", false)], vec![]),
            ]
        );
        for r in rs {
            assert!(call_reachable(&af, r.body.expect("shared body"), "Bar"));
        }
    }

    /// Grammar 5.1.0 items 82/83: an arm of a split preamble may be a nested group of
    /// header + `var` section (`preproc_conditional_procedure_preamble`), with an
    /// attribute before it. Each nested arm is a routine with its OWN locals, its
    /// context holding both levels, and the outer arm's attribute.
    #[test]
    fn nested_preamble_group_yields_one_routine_per_arm_with_its_own_locals() {
        let src = "codeunit 50100 C
{
#if X
    [Outer]
#if Y
    procedure Q()
    var
        A: Integer;
#else
    procedure Q(I: Integer)
    var
        B: Integer;
#endif
#else
    procedure Q(J: Code[10])
    var
        C: Integer;
#endif
    begin
        Bar();
    end;
}
";
        let af = parse(src);
        let rs = &af.objects[0].routines;
        let t = |s: &str, v| (s.to_string(), v);
        let shape: Vec<_> = rs
            .iter()
            .map(|r| {
                (
                    r.params.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
                    r.locals.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(),
                    r.preproc_context().to_vec(),
                    r.attributes.clone(),
                )
            })
            .collect();
        let outer = vec!["outer".to_string()];
        assert_eq!(
            shape,
            [
                (
                    vec![],
                    vec!["A"],
                    vec![t("X", true), t("Y", true)],
                    outer.clone()
                ),
                (
                    vec!["I"],
                    vec!["B"],
                    vec![t("X", true), t("Y", false)],
                    outer
                ),
                (vec!["J"], vec!["C"], vec![t("X", false)], vec![]),
            ]
        );
        for r in rs {
            assert_eq!(r.kind, crate::ir::RoutineKind::Procedure);
            assert!(call_reachable(&af, r.body.expect("shared body"), "Bar"));
        }
    }

    /// Grammar 5.1.0 item 82: an attribute reaches a nested group only from its own
    /// outer arm. Here `[A]` is the `#if X` arm's (a header of its own) and the nested
    /// group is the `#else` arm's.
    #[test]
    fn attribute_of_another_outer_arm_does_not_reach_a_nested_group() {
        let src = "codeunit 50100 C
{
#if X
    [A]
    procedure Q()
#else
#if Y
    procedure Q(I: Integer)
#else
    procedure Q(J: Integer)
#endif
#endif
    begin
    end;
}
";
        let af = parse(src);
        let attrs: Vec<_> = af.objects[0]
            .routines
            .iter()
            .map(|r| r.attributes.clone())
            .collect();
        assert_eq!(attrs, [vec!["a".to_string()], vec![], vec![]]);
    }

    /// Grammar 5.1.0 item 85: the trigger sibling (`preproc_conditional_trigger_preamble`),
    /// a `var` section in some arms only.
    #[test]
    fn nested_trigger_preamble_group_yields_one_trigger_per_arm() {
        let src = "codeunit 50100 C
{
#if X
#if Y
    trigger OnRun()
    var
        A: Integer;
#else
    trigger OnRun()
#endif
#else
    trigger OnRun()
    var
        C: Integer;
#endif
    begin
        Bar();
    end;
}
";
        let af = parse(src);
        let rs = &af.objects[0].routines;
        let t = |s: &str, v| (s.to_string(), v);
        let shape: Vec<_> = rs
            .iter()
            .map(|r| {
                (
                    r.kind,
                    r.locals.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(),
                    r.preproc_context().to_vec(),
                )
            })
            .collect();
        let trig = crate::ir::RoutineKind::Trigger;
        assert_eq!(
            shape,
            [
                (trig, vec!["A"], vec![t("X", true), t("Y", true)]),
                (trig, vec![], vec![t("X", true), t("Y", false)]),
                (trig, vec!["C"], vec![t("X", false)]),
            ]
        );
        for r in rs {
            assert!(call_reachable(&af, r.body.expect("shared body"), "Bar"));
        }
    }

    /// Grammar 5.0.0 item 46b: an `#if` group in a parameter list. The list reads the
    /// first arm the build does not rule out, nested groups included, and the group is
    /// reported, because the routine's other arms are not modelled.
    #[test]
    fn conditional_parameters_read_one_arm_and_report_the_group() {
        let src = "codeunit 50100 C
{
    procedure P(A: Integer
#if X
    ; B: Integer
#else
    ; C: Text
#endif
    )
    begin
    end;
#if not X
    procedure Q(A: Integer
#if X
    ; B: Integer
#else
    ; C: Text
#endif
    )
    begin
    end;
#endif
    procedure N(
#if Y
#if Z
    A: Integer
#endif
#endif
    )
    begin
    end;
}
";
        let af = parse(src);
        let names = |i: usize| -> Vec<String> {
            af.objects[0].routines[i]
                .params
                .iter()
                .map(|p| p.name.clone())
                .collect()
        };
        assert_eq!(names(0), ["A", "B"], "first arm of an undecided group");
        assert_eq!(names(1), ["A", "C"], "the `#else` arm under `#if not X`");
        assert_eq!(names(2), ["A"], "a nested group's first arm");
        assert_eq!(
            af.issues
                .iter()
                .filter(|i| i.message.contains("parameter list"))
                .count(),
            3,
            "issues: {:?}",
            af.issues
        );
    }

    /// ENG-970: a parameter and a named return value are temporary by the keyword, in every
    /// place the grammar puts their type; a table's name never makes them so.
    #[test]
    fn the_keyword_makes_a_parameter_or_return_value_temporary() {
        for (ty, want) in [
            ("Record T temporary", true),
            ("Record \"T\"TEMPORARY", true),
            ("Record A.B.T temporary", true),
            ("Record 18 temporary", true),
            ("Record Temporary temporary", true),
            ("Record Temporary", false),
            ("Record /* c */ Temporary", false),
            ("Record \"My temporary table\"", false),
            ("Record \"Temporary\"", false),
        ] {
            let src = format!(
                "codeunit 50100 C\n{{\n    procedure P(A: {ty}; var B: array[2] of {ty}) Ret: {ty}\n    begin\n    end;\n
    procedure Q(\n#if X\n        C: {ty}\n#endif\n    )\n#if X\n    Ret: {ty}\n#else\n    Ret: {ty}\n#endif\n    begin\n    end;\n
    procedure R() Ret:\n#if X\n    {ty}\n#else\n    {ty}\n#endif\n    begin\n    end;\n
    procedure S(): {ty}\n    begin\n    end;\n}}\n"
            );
            let af = parse(&src);
            let rs = &af.objects[0].routines;
            let params: Vec<bool> = rs
                .iter()
                .flat_map(|r| &r.params)
                .map(|p| p.temporary)
                .collect();
            assert_eq!(params, [want; 3], "{ty}");
            let returns: Vec<bool> = rs.iter().map(|r| r.return_temporary()).collect();
            // `S` names no return value.
            assert_eq!(returns, [want, want, want, false], "{ty}");
        }
    }

    /// Grammar 5.0.0 #35: a return clause chosen per `#if` arm. Both forms read one
    /// arm's type (and, for the whole-clause form, its name) and report the group.
    #[test]
    fn conditional_return_clauses_read_one_arm_and_report_the_group() {
        let src = "codeunit 50100 C
{
    procedure R1()
#if X
    Result: Integer
#else
    Result2: Boolean
#endif
    begin
    end;

    procedure R2() Result:
#if X
    Integer
#else
    Boolean
#endif
    begin
    end;
}
";
        let af = parse(src);
        let rs = &af.objects[0].routines;
        assert_eq!(rs[0].return_type.as_deref(), Some("Integer"));
        assert_eq!(rs[0].return_name(), Some("Result"));
        assert_eq!(rs[1].return_type.as_deref(), Some("Integer"));
        assert_eq!(rs[1].return_name(), Some("Result"));
        assert_eq!(
            af.issues
                .iter()
                .filter(|i| i.message.contains("return clause"))
                .count(),
            2,
            "issues: {:?}",
            af.issues
        );
    }

    /// Grammar 5.0.0 #34, #36: `extends` / `implements` naming a target by a dotted
    /// `qualified_name` (its last segment is the object's name), and `extends` by number
    /// (kept as text, reported because no consumer resolves it).
    #[test]
    fn extends_and_implements_read_qualified_and_numeric_targets() {
        let src = r#"tableextension 50103 "Y" extends Contoso.Sales."Customer X" { }
tableextension 50102 "X" extends 50101 { }
codeunit 50104 I implements A.B."IFoo", IBar { }
"#;
        let af = parse(src);
        assert_eq!(af.objects[0].extends_target.as_deref(), Some("Customer X"));
        assert_eq!(af.objects[1].extends_target.as_deref(), Some("50101"));
        assert_eq!(af.objects[2].implements, ["IFoo", "IBar"]);
        assert_eq!(
            af.issues
                .iter()
                .filter(|i| i.message.contains("by number"))
                .count(),
            1,
            "issues: {:?}",
            af.issues
        );
    }

    /// Grammar 5.0.0 #33: a split preamble's shared block is a `body` field.
    #[test]
    fn split_procedure_preamble_body_is_lowered_from_its_field() {
        let src = "codeunit 50100 C
{
#if X
    procedure P()
    var
        A: Integer;
#else
    procedure P(I: Integer)
    var
        B: Integer;
#endif
    begin
        Foo();
    end;
}
";
        let af = parse(src);
        let rs = &af.objects[0].routines;
        assert_eq!(rs.len(), 2);
        for r in rs {
            assert!(call_reachable(&af, r.body.expect("shared body"), "Foo"));
        }
    }

    /// ENG-110: an unwind out of `with_build_context` leaves the thread's build context as
    /// it found it (the drop guard), so the next file this thread lowers starts clean.
    #[test]
    fn build_context_restored_after_unwind() {
        std::thread::spawn(|| {
            let r = std::panic::catch_unwind(|| {
                super::with_build_context(
                    &[("X".to_string(), true)],
                    &mut crate::ir::Ir::new(),
                    |_| panic!("unwind out of a lowering"),
                )
            });
            assert!(r.is_err());
            assert!(super::BUILD_CONTEXT.with(|s| s.borrow().is_empty()));
        })
        .join()
        .expect("test thread");
    }

    /// ENG-110: a build context left on a thread (by hand here) does not reach the next file
    /// lowered there, clean or `Recovered`: the IR is a function of the text alone, which a
    /// cache of parsed IR needs.
    #[test]
    fn stale_build_context_does_not_reach_next_file() {
        const CLEAN: &str = "codeunit 50110 \"Ctx\"\n{\n    procedure P()\n    begin\n#if A\n        InA();\n#endif\n        Always();\n    end;\n}\n";
        const BROKEN: &str = "codeunit 50111 \"Ctx\"\n{\n    procedure P()\n    begin\n#if A\n        InA();\n#endif\n        Always(;\n    end;\n}\n";
        let fresh = |src: &'static str| {
            std::thread::spawn(move || parse(src))
                .join()
                .expect("fresh thread")
        };
        let stale = |src: &'static str| {
            std::thread::spawn(move || {
                super::BUILD_CONTEXT.with(|s| s.borrow_mut().push(("STALE".to_string(), true)));
                parse(src)
            })
            .join()
            .expect("stale thread")
        };
        for (src, status) in [
            (CLEAN, crate::ir::ParseStatus::Clean),
            (BROKEN, crate::ir::ParseStatus::Recovered),
        ] {
            let (want, got) = (fresh(src), stale(src));
            assert_eq!(want.parse_status, status);
            assert_eq!(got, want, "{status:?}");
        }
    }
}
