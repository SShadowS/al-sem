//! `RawNode` — a typed lens over one file's tree-sitter tree, read once into a flat array.
//!
//! This is the single place tree-sitter's node API is touched. One cursor walk
//! ([`FlatTree::parse`]) copies what the lowerer reads of every node, and the tree-sitter
//! tree is dropped; every step after that is index arithmetic. (A tree-sitter cursor works
//! out a node's position and field again on every visit, and the lowerer visits a node
//! several times.) Payload accessors (kind/ranges/positions/id/text/error flags) are public;
//! structural navigation (`field`, `named_children`) is crate-internal so only the raw typed
//! wrappers and the lowerer descend the tree — consumers above `al-syntax` see only the IR.

use crate::raw::generated::{FieldName, RawKind};
use std::sync::LazyLock;
// `tree_sitter::FieldId` (a private alias of this type).
use std::num::NonZeroU16 as FieldId;

/// Per grammar symbol id, its name and its [`RawKind`] (ENG-83). Keyed by
/// `Node::kind_id`, the ALIAS-aware id: `Node::kind` returns that id's name,
/// so `kinds[id]` is exactly what `RawKind::try_from_raw(node.kind())` gave,
/// without the per-call C-string conversion and string match. Built once from
/// the loaded grammar (it is not pinned; no id is baked into generated code).
/// An id past the table (tree-sitter's built-in error symbols) takes the old
/// path.
struct KindTable {
    names: Vec<Option<&'static str>>,
    kinds: Vec<Option<RawKind>>,
}

static KIND_TABLE: LazyLock<KindTable> = LazyLock::new(|| {
    let lang = crate::language::static_language();
    let names: Vec<Option<&'static str>> = (0..lang.node_kind_count())
        .map(|id| {
            u16::try_from(id)
                .ok()
                .and_then(|id| lang.node_kind_for_id(id))
        })
        .collect();
    let kinds = names
        .iter()
        .map(|n| n.and_then(RawKind::try_from_raw))
        .collect();
    KindTable { names, kinds }
});

/// Per [`FieldName`] (indexed by `f as usize`), its field id in the loaded
/// grammar, or `None` when the grammar lacks it: `child_by_field_name` then
/// finds nothing, and so does this (ENG-83).
static FIELD_IDS: LazyLock<Vec<Option<FieldId>>> = LazyLock::new(|| {
    let lang = crate::language::static_language();
    FieldName::ALL
        .iter()
        .map(|f| lang.field_id_for_name(f.as_raw()))
        .collect()
});

fn field_id(f: FieldName) -> Option<FieldId> {
    FIELD_IDS[f as usize]
}

/// A byte offset, row, column or node number as a [`FlatNode`] holds it. A file too large
/// for that stops here, loudly: nothing is ever cut.
fn narrow(n: usize) -> u32 {
    u32::try_from(n).expect("a source file under 4 GiB")
}

const NAMED: u8 = 1;
const MISSING: u8 = 2;
const HAS_ERROR: u8 = 4;
/// The node's parent answers for a field with a node inside this one ([`pass_up`]).
const PASSES_UP: u8 = 8;
/// A child of the node [`PASSES_UP`].
const LOOKS_INSIDE: u8 = 16;

/// One visible node (40 bytes). Its subtree is the index range from its own index to `skip`.
struct FlatNode {
    kind: u16,
    /// The id of the field it has in its parent (0: none).
    field: u16,
    /// For how many ancestors above its parent it is that field's answer too ([`pass_up`]).
    up: u16,
    flags: u8,
    start: u32,
    end: u32,
    /// Row and column.
    start_point: (u32, u32),
    end_point: (u32, u32),
    /// The parent's index (the root's own is 0).
    parent: u32,
    /// The index after the node's last descendant: its next sibling's, if it has one.
    skip: u32,
}

/// Every visible node of one parsed file, in document order, a parent before its children.
pub(crate) struct FlatTree {
    nodes: Vec<FlatNode>,
}

impl FlatTree {
    /// Parse one AL source file. Only the copy outlives this call, not tree-sitter's tree.
    pub(crate) fn parse(source: &str) -> Self {
        // tree-sitter counts bytes in `u32` too, and does not say when they run over.
        narrow(source.len());
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&crate::language::language())
            .expect("load AL grammar");
        let tree = parser
            .parse(source, None)
            .expect("tree-sitter parse returned None");
        Self::build(tree.root_node())
    }

    fn build(root: tree_sitter::Node<'_>) -> Self {
        let point = |p: tree_sitter::Point| (narrow(p.row), narrow(p.column));
        let fields = crate::language::static_language().field_count();
        assert!(
            fields < 128,
            "`pass_up` holds a set of field ids in 128 bits"
        );
        let mut nodes: Vec<FlatNode> = Vec::with_capacity(root.descendant_count());
        let mut cursor = root.walk();
        let mut answers = Vec::new();
        let mut parent = 0;
        loop {
            let n = cursor.node();
            let ix = narrow(nodes.len());
            nodes.push(FlatNode {
                kind: n.kind_id(),
                field: cursor.field_id().map_or(0, FieldId::get),
                up: 0,
                flags: if n.is_named() { NAMED } else { 0 }
                    | if n.is_missing() { MISSING } else { 0 }
                    | if n.has_error() { HAS_ERROR } else { 0 },
                start: narrow(n.start_byte()),
                end: narrow(n.end_byte()),
                start_point: point(n.start_position()),
                end_point: point(n.end_position()),
                parent,
                skip: ix + 1,
            });
            if cursor.goto_first_child() {
                parent = ix;
                continue;
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    return Self { nodes };
                }
                nodes[parent as usize].skip = narrow(nodes.len());
                pass_up(cursor.node(), parent, &mut nodes, &mut answers);
                parent = nodes[parent as usize].parent;
            }
        }
    }

    pub(crate) fn root(&self) -> RawNode<'_> {
        RawNode {
            nodes: &self.nodes,
            ix: 0,
        }
    }
}

/// Mark each node that `n` (number `ix`, its subtree complete) gives for a field although a
/// child of `n` holds it. tree-sitter lets a hidden rule's node pass its fields up, also
/// where an alias or a shortened rule makes that node visible, but not on every way up. The
/// tree does not say where, so tree-sitter itself is asked: once for each field that a node
/// further down holds and no child before it does.
fn pass_up<'a>(
    n: tree_sitter::Node<'a>,
    ix: u32,
    nodes: &mut [FlatNode],
    // Scratch: the answers, by field id, whose node is not found yet.
    answers: &mut Vec<(u16, tree_sitter::Node<'a>)>,
) {
    answers.clear();
    // By field id: a child has held it, or tree-sitter was asked. (0 is no field.)
    let mut done = 1u128;
    let (mut child, end) = (ix + 1, nodes[ix as usize].skip);
    while child < end {
        done |= 1 << nodes[child as usize].field;
        let mut inside = Inside::new(child, nodes);
        while let Some((at, up)) = inside.next(nodes) {
            let held = &nodes[at as usize];
            let field = held.field;
            if done >> field & 1 == 0 {
                done |= 1 << field;
                answers.extend(n.child_by_field_id(field).map(|answer| (field, answer)));
            }
            let Some((_, answer)) = answers.iter().find(|(f, _)| *f == field) else {
                continue;
            };
            if (answer.start_byte(), answer.kind_id()) != (held.start as usize, held.kind) {
                continue;
            }
            let mut cursor = n.walk();
            cursor.goto_descendant((at - ix) as usize);
            if *answer == cursor.node() {
                nodes[at as usize].up = u16::try_from(up).expect("under 65,536 levels");
                nodes[child as usize].flags |= PASSES_UP;
                nodes[ix as usize].flags |= LOOKS_INSIDE;
            }
        }
        child = nodes[child as usize].skip;
    }
}

/// The nodes inside a child that may answer for a field of the child's parent, in document
/// order: the child's own children, and those of each such node that [`PASSES_UP`]. With
/// each, how far its parent is below the child's.
struct Inside {
    at: u32,
    end: u32,
    parent: u32,
    up: u32,
}

impl Inside {
    fn new(child: u32, nodes: &[FlatNode]) -> Self {
        Self {
            at: child + 1,
            end: nodes[child as usize].skip,
            parent: child,
            up: 1,
        }
    }

    /// Not an `Iterator`: [`pass_up`] changes the nodes as it goes.
    fn next(&mut self, nodes: &[FlatNode]) -> Option<(u32, u32)> {
        if self.at >= self.end {
            return None;
        }
        let here = &nodes[self.at as usize];
        while here.parent != self.parent {
            self.parent = nodes[self.parent as usize].parent;
            self.up -= 1;
        }
        let found = (self.at, self.up);
        if here.flags & PASSES_UP != 0 {
            self.parent = self.at;
            self.up += 1;
            self.at += 1;
        } else {
            self.at = here.skip;
        }
        Some(found)
    }
}

/// The children of a node, anonymous tokens included, in document order.
pub(crate) struct Children<'t> {
    nodes: &'t [FlatNode],
    at: u32,
    end: u32,
}

impl<'t> Iterator for Children<'t> {
    type Item = RawNode<'t>;

    fn next(&mut self) -> Option<RawNode<'t>> {
        if self.at >= self.end {
            return None;
        }
        let child = RawNode {
            nodes: self.nodes,
            ix: self.at,
        };
        self.at = child.flat().skip;
        Some(child)
    }
}

/// The named children of a node, in document order ([`RawNode::named_children`]).
pub(crate) struct NamedChildren<'t>(Children<'t>);

impl<'t> Iterator for NamedChildren<'t> {
    type Item = RawNode<'t>;

    fn next(&mut self) -> Option<RawNode<'t>> {
        self.0.find(|c| c.is_named())
    }
}

/// The leaf that covers each byte offset of a subtree, for offsets asked in
/// nondecreasing order, with one position that only moves forward
/// ([`RawNode::leaf_locator`]). Every node is passed at most once, so a whole file's
/// lookups cost about one walk; a fresh lookup from the root per offset walks the
/// root's children from the start each time (quadratic in a wide file, ENG-119 review).
pub(crate) struct LeafLocator<'t> {
    root: u32,
    at: RawNode<'t>,
    /// The end of the node `at` is on when the last offset fell after its last
    /// child; offsets below it fall there too.
    gap_end: usize,
    /// Descents started (a test's work count).
    #[cfg(test)]
    pub(crate) descents: usize,
}

impl<'t> LeafLocator<'t> {
    /// The childless node with `start <= p < end`, or `None` when no leaf covers `p`
    /// (white space between a node's children, or past the subtree's end). `p` must not
    /// be below an offset asked before.
    pub(crate) fn leaf_at(&mut self, p: usize) -> Option<RawNode<'t>> {
        // Forward to the first node, here or after, that ends past `p`.
        while self.at.byte_range().end <= p {
            if self.at.ix == self.root {
                return None;
            }
            self.at = match self.at.next_sibling() {
                Some(next) => next,
                None => self.at.node(self.at.flat().parent),
            };
        }
        if self.at.byte_range().start > p {
            return None; // `p` lies before this node: in a gap
        }
        if p < self.gap_end {
            return None; // still after the last child of the node `at` is on
        }
        // Down to the leaf. `at` stays on a child that starts after `p`, so a
        // later offset never walks this node's children from the start again.
        #[cfg(test)]
        {
            self.descents += 1;
        }
        loop {
            let here = self.at;
            let Some(child) = here.children().find(|c| c.byte_range().end > p) else {
                if here.children().next().is_none() {
                    return Some(here);
                }
                // `p` is after `here`'s last child, and so is every later offset below
                // its end (review r2, sol: each one walked those children again).
                self.gap_end = here.byte_range().end;
                return None;
            };
            self.at = child;
            if child.byte_range().start > p {
                return None;
            }
        }
    }
}

#[derive(Copy, Clone)]
pub struct RawNode<'t> {
    nodes: &'t [FlatNode],
    ix: u32,
}

impl<'t> RawNode<'t> {
    fn flat(self) -> &'t FlatNode {
        &self.nodes[self.ix as usize]
    }

    /// The node numbered `ix` of the same tree.
    fn node(self, ix: u32) -> Self {
        Self { ix, ..self }
    }

    /// Every child, anonymous tokens included.
    pub(crate) fn children(self) -> Children<'t> {
        Children {
            nodes: self.nodes,
            at: self.ix + 1,
            end: self.flat().skip,
        }
    }

    /// The next sibling, an anonymous token included.
    fn next_sibling(self) -> Option<Self> {
        let next = self.flat().skip;
        let parent = self.node(self.flat().parent);
        (self.ix != 0 && next < parent.flat().skip).then(|| self.node(next))
    }

    // ---- payload (public) ----

    /// Semantic kind. Panics on a kind absent from the pinned grammar (loud — a
    /// grammar/binary mismatch), since only named children are ever classified.
    pub fn kind(self) -> RawKind {
        match KIND_TABLE.kinds.get(usize::from(self.flat().kind)) {
            Some(Some(k)) => *k,
            // Not a named kind of the table (the ERROR symbol past it, or an
            // anonymous token): the string path, as before (`RawKind::Error`
            // for ERROR; a panic for a kind that is not named).
            _ => RawKind::from_raw(self.kind_str()),
        }
    }

    /// The raw grammar kind string, for anchor `syntax_kind` byte-parity.
    pub fn kind_str(self) -> &'static str {
        let id = self.flat().kind;
        match KIND_TABLE.names.get(usize::from(id)) {
            Some(Some(name)) => name,
            _ => crate::language::static_language()
                .node_kind_for_id(id)
                .expect("a parsed node's kind id is a symbol of its own grammar"),
        }
    }

    /// The grammar symbol id behind [`RawNode::kind_str`] (what an `Origin` stores).
    pub fn kind_id(self) -> u16 {
        self.flat().kind
    }

    /// The node's number in its file's tree. EPHEMERAL: only valid within one parse, since
    /// every file's numbers start at 0. Used to key the L2 op/callsite maps during a
    /// single lowering pass — never persist or compare across parses.
    pub fn id(self) -> usize {
        self.ix as usize
    }

    pub fn byte_range(self) -> std::ops::Range<usize> {
        self.flat().start as usize..self.flat().end as usize
    }
    pub fn start_position(self) -> tree_sitter::Point {
        let (row, column) = self.flat().start_point;
        tree_sitter::Point::new(row as usize, column as usize)
    }
    pub fn end_position(self) -> tree_sitter::Point {
        let (row, column) = self.flat().end_point;
        tree_sitter::Point::new(row as usize, column as usize)
    }
    pub fn is_error(self) -> bool {
        // tree-sitter's built-in ERROR symbol.
        self.flat().kind == u16::MAX
    }
    pub fn is_missing(self) -> bool {
        self.flat().flags & MISSING != 0
    }
    pub fn has_error(self) -> bool {
        self.flat().flags & HAS_ERROR != 0
    }

    /// The outermost `ERROR` and `MISSING` nodes of this subtree, document order:
    /// each one's row (0-based), and whether it lies in the body of an object
    /// `is_object` accepts, i.e. after the object's own `{`. Not descended into:
    /// a node `skip` accepts.
    pub(crate) fn recovery_spots(
        self,
        is_object: &dyn Fn(RawNode<'t>) -> bool,
        skip: &dyn Fn(RawNode<'t>) -> bool,
    ) -> Vec<(usize, bool)> {
        let mut out = Vec::new();
        let mut stack = vec![(self, false)];
        while let Some((n, in_body)) = stack.pop() {
            if n.is_error() || n.is_missing() {
                out.push((n.start_position().row, in_body));
                continue;
            }
            if skip(n) {
                continue;
            }
            let object = n.is_named() && is_object(n);
            let mut opened = in_body;
            let first = stack.len();
            for c in n.children() {
                // A missing `{` has no text: the object was never opened. No test: today's
                // grammar gives a top-level `ERROR` instead, so no input reaches it.
                opened |= object && c.kind_str() == "{" && !c.is_missing();
                if c.has_error() || c.is_error() || c.is_missing() {
                    stack.push((c, opened));
                }
            }
            stack[first..].reverse();
        }
        out
    }

    /// The next sibling that is a named node and ends after this one: as tree-sitter's own
    /// `next_named_sibling`, it passes over an empty node (a `MISSING` one) right behind. In a
    /// broken file tree-sitter may answer `None` where an empty node stands alone in a hidden rule.
    pub(crate) fn next_named_sibling(self) -> Option<RawNode<'t>> {
        std::iter::successors(self.next_sibling(), |n| n.next_sibling())
            .find(|n| n.is_named() && n.flat().end > self.flat().end)
    }

    /// The last child, anonymous tokens included.
    pub(crate) fn last_child(self) -> Option<RawNode<'t>> {
        self.children().last()
    }

    /// Source text of this node.
    pub fn text(self, src: &str) -> &str {
        &src[self.byte_range()]
    }

    // ---- structural navigation (crate-internal) ----

    /// The single child held in `field`, if present: what tree-sitter's
    /// `child_by_field_id` gives. That can be a node inside a child ([`pass_up`]); the lowerer
    /// reads the first of nested `#if` arms that way. An `ERROR` node has no fields, although
    /// [`RawNode::children_by_field`] finds some.
    pub(crate) fn field(self, f: FieldName) -> Option<RawNode<'t>> {
        let id = field_id(f)?.get();
        if self.is_error() {
            return None;
        }
        if self.flat().flags & LOOKS_INSIDE == 0 {
            return self.children().find(|c| c.flat().field == id);
        }
        self.children().find_map(|c| {
            if c.flat().field == id {
                return Some(c);
            }
            if c.flat().flags & PASSES_UP == 0 {
                return None;
            }
            let mut inside = Inside::new(c.ix, self.nodes);
            while let Some((at, up)) = inside.next(self.nodes) {
                let held = self.node(at);
                if held.flat().field == id && u32::from(held.flat().up) >= up {
                    return Some(held);
                }
            }
            None
        })
    }

    /// Whether this is a *named* node (vs an anonymous token like `,`/`;`/a keyword).
    /// Only named nodes have a [`RawKind`] in the generated vocabulary, so callers
    /// that iterate field children which may include anonymous separators must filter
    /// on this before reading [`RawNode::kind`] (which panics on an unknown kind).
    pub(crate) fn is_named(self) -> bool {
        self.flat().flags & NAMED != 0
    }

    /// A [`LeafLocator`] over this node's subtree.
    pub(crate) fn leaf_locator(self) -> LeafLocator<'t> {
        LeafLocator {
            root: self.ix,
            at: self,
            gap_end: 0,
            #[cfg(test)]
            descents: 0,
        }
    }

    /// All children held in `field` (for `multiple: true` fields), document order.
    pub(crate) fn children_by_field(self, f: FieldName) -> Vec<RawNode<'t>> {
        let Some(id) = field_id(f) else {
            return Vec::new();
        };
        self.children()
            .filter(|c| c.flat().field == id.get())
            .collect()
    }

    /// Every named descendant (this node included) whose raw grammar kind is in
    /// `kinds`, in document order. A match is not descended into.
    pub(crate) fn descendants_of_kinds(self, kinds: &[&str]) -> Vec<RawNode<'t>> {
        let mut out = Vec::new();
        let (mut ix, end) = (self.ix, self.flat().skip);
        while ix < end {
            let n = self.node(ix);
            ix += 1;
            if n.is_named() && kinds.contains(&n.kind_str()) {
                out.push(n);
                ix = n.flat().skip;
            }
        }
        out
    }

    /// The byte ranges `(start, end)` of every named node of the subtree (this one
    /// included) that `pred` accepts, in document order (starts nondecreasing).
    /// A match IS descended into.
    pub(crate) fn named_ranges_where(
        self,
        mut pred: impl FnMut(RawNode<'t>) -> bool,
    ) -> Vec<(usize, usize)> {
        (self.ix..self.flat().skip)
            .map(|ix| self.node(ix))
            .filter(|n| n.is_named() && pred(*n))
            .map(|n| (n.byte_range().start, n.byte_range().end))
            .collect()
    }

    /// Named children in tree-sitter **document order**. NEVER byte-sorted: nested
    /// `call_expression`s share a start position, so only traversal order is
    /// well-defined, and L2 op/callsite numbering depends on it (spec INV-1).
    pub(crate) fn named_children(self) -> NamedChildren<'t> {
        NamedChildren(self.children())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use tree_sitter::Node;

    /// Every `.al` file under `dir`, sorted.
    fn al_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .expect("corpus dir")
            .map(|e| e.expect("dir entry").path())
            .collect();
        entries.sort();
        for p in entries {
            if p.is_dir() {
                al_files(&p, out);
            } else if p.extension().is_some_and(|e| e == "al") {
                out.push(p);
            }
        }
    }

    /// The sources of the r0 corpus, and of every `.al` under `$PREPROC_ORACLE_DIR` when set
    /// (a one-off sweep over real source, as `preproc_lookup_matches_the_subtree_walk` has).
    fn corpus() -> Vec<String> {
        let corpus = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/r0-corpus");
        let mut files = Vec::new();
        al_files(&corpus, &mut files);
        assert!(
            files.len() > 500,
            "precondition: the corpus ({})",
            files.len()
        );
        let mut sources: Vec<String> = files
            .iter()
            .map(|p| std::fs::read_to_string(p).expect("read corpus file"))
            .collect();
        if let Some(dir) = std::env::var_os("PREPROC_ORACLE_DIR") {
            files.clear();
            al_files(dir.as_ref(), &mut files);
            sources.extend(files.iter().filter_map(|p| std::fs::read_to_string(p).ok()));
        }
        sources
    }

    /// What the compared trees held, so a test can say its sources reach every case.
    #[derive(Debug, Default)]
    struct Seen {
        nodes: usize,
        aliased: usize,
        errors: usize,
        missing: usize,
        comments: usize,
        preproc: usize,
        fields: usize,
        /// Fields answered by a node inside a child, which passed it up.
        passed_up: usize,
        /// The most levels one of them was passed up.
        levels: u16,
        /// Named siblings that `next_named_sibling` passes over because they are empty.
        passed_over: usize,
        spots: usize,
        leaves: usize,
    }

    /// The tree of `src` as tree-sitter's own node API gives it, checked against
    /// [`FlatTree`] node by node: every method of [`RawNode`] on every node. The walks of a
    /// whole subtree run on the root, and with `deep` on every named node. The fields asked
    /// for are those a child holds, and every [`FieldName`] (absent ones included) with
    /// `deep`, on an ERROR node, and on a node with an aliased or `#if` child.
    fn compare(name: &str, src: &str, deep: bool, seen: &mut Seen) {
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&crate::language::language())
            .expect("load AL grammar");
        let tree = parser.parse(src, None).expect("parse");
        let flat = FlatTree::parse(src);

        // Number the nodes in document order by `Node::child`, not by the cursor that
        // `FlatTree::build` walks with. `end[i]` is the number after `i`'s subtree.
        let (mut order, mut end) = (Vec::<Node>::new(), Vec::<usize>::new());
        let mut stack = vec![(tree.root_node(), false)];
        let mut open = Vec::new();
        while let Some((n, left)) = stack.pop() {
            if left {
                end[open.pop().expect("an open node")] = order.len();
                continue;
            }
            open.push(order.len());
            order.push(n);
            end.push(0);
            stack.push((n, true));
            stack.extend(
                (0..n.child_count())
                    .rev()
                    .map(|k| (n.child(k).expect("a child"), false)),
            );
        }
        assert_eq!(flat.nodes.len(), order.len(), "node count, {name}");
        let number: HashMap<usize, usize> =
            order.iter().enumerate().map(|(i, n)| (n.id(), i)).collect();
        assert_eq!(number.len(), order.len(), "precondition: ids differ");
        let of = |n: Node| number[&n.id()];
        let ids = |v: Vec<RawNode>| v.iter().map(|n| n.id()).collect::<Vec<_>>();

        let mut cursor = tree.walk();
        let root = flat.root();
        assert_eq!(root.id(), 0, "{name}");
        for (i, &n) in order.iter().enumerate() {
            let r = root.node(i as u32);
            let at = || format!("{:?} at {:?}, {name}", n.kind(), n.start_position());
            seen.nodes += 1;
            seen.levels = seen.levels.max(r.flat().up);
            seen.aliased += usize::from(n.grammar_id() != n.kind_id());
            // A true ERROR node: its id (65535) is past the table, so
            // `kind_str` takes the fallback.
            seen.errors += usize::from(n.is_error());
            seen.missing += usize::from(n.is_missing());
            seen.comments += usize::from(n.kind().ends_with("comment"));
            seen.preproc += usize::from(n.kind().starts_with("preproc_"));

            // The payload.
            assert_eq!(r.id(), i, "id of {}", at());
            assert_eq!(r.kind_str(), n.kind(), "kind_str of {}", at());
            assert_eq!(r.kind_id(), n.kind_id(), "kind_id of {}", at());
            if let Some(want) = RawKind::try_from_raw(n.kind()) {
                assert_eq!(r.kind(), want, "kind of {}", at());
            }
            assert_eq!(r.is_named(), n.is_named(), "is_named of {}", at());
            assert_eq!(r.is_error(), n.is_error(), "is_error of {}", at());
            assert_eq!(r.is_missing(), n.is_missing(), "is_missing of {}", at());
            assert_eq!(r.has_error(), n.has_error(), "has_error of {}", at());
            assert_eq!(r.byte_range(), n.byte_range(), "byte_range of {}", at());
            assert_eq!(r.start_position(), n.start_position(), "start of {}", at());
            assert_eq!(r.end_position(), n.end_position(), "end of {}", at());
            assert_eq!(r.text(src), &src[n.byte_range()], "text of {}", at());

            // The children and siblings.
            let children: Vec<Node> = n.children(&mut cursor).collect();
            assert_eq!(
                ids(r.children().collect()),
                children.iter().map(|c| of(*c)).collect::<Vec<_>>(),
                "children of {}",
                at()
            );
            assert_eq!(
                ids(r.named_children().collect()),
                n.named_children(&mut cursor).map(of).collect::<Vec<_>>(),
                "named_children of {}",
                at()
            );
            assert_eq!(
                r.last_child().map(RawNode::id),
                n.child_count()
                    .checked_sub(1)
                    .and_then(|last| n.child(last))
                    .map(of),
                "last_child of {}",
                at()
            );
            let next = n.next_named_sibling().map(of);
            assert_eq!(
                r.next_named_sibling().map(RawNode::id),
                next,
                "next_named_sibling of {}",
                at()
            );
            seen.passed_over += usize::from(
                std::iter::successors(r.next_sibling(), |s| s.next_sibling())
                    .find(|s| s.is_named())
                    .map(RawNode::id)
                    != next,
            );

            // The fields.
            let mut check = |f: FieldName| {
                let want = n.child_by_field_name(f.as_raw()).map(of);
                assert_eq!(r.field(f).map(RawNode::id), want, "field {f:?} of {}", at());
                seen.passed_up += usize::from(
                    want.is_some_and(|w| root.node(w as u32).flat().parent as usize != i),
                );
                assert_eq!(
                    ids(r.children_by_field(f)),
                    n.children_by_field_name(f.as_raw(), &mut cursor)
                        .map(of)
                        .collect::<Vec<_>>(),
                    "children_by_field {f:?} of {}",
                    at()
                );
            };
            let odd = n.is_error()
                || children
                    .iter()
                    .any(|c| c.grammar_id() != c.kind_id() || c.kind().starts_with("preproc_"));
            if deep || odd {
                FieldName::ALL.iter().for_each(|&f| check(f));
            }
            for k in 0..n.child_count() {
                let Some(name) = n.field_name_for_child(k) else {
                    continue;
                };
                let f = FieldName::ALL
                    .iter()
                    .copied()
                    .find(|f| f.as_raw() == name)
                    .expect("every grammar field has a FieldName");
                seen.fields += 1;
                check(f);
            }

            // The walks of a whole subtree, each against a plain scan of `order`.
            if i > 0 && !(deep && n.is_named()) {
                continue;
            }
            let below = i..end[i];
            const KINDS: [&str; 4] = [
                "comment",
                "multiline_comment",
                "call_expression",
                "if_statement",
            ];
            let (mut want, mut from) = (Vec::new(), i);
            for j in below.clone() {
                if j >= from && order[j].is_named() && KINDS.contains(&order[j].kind()) {
                    want.push(j);
                    from = end[j];
                }
            }
            assert_eq!(
                ids(r.descendants_of_kinds(&KINDS)),
                want,
                "descendants_of_kinds of {}",
                at()
            );
            let odd = |id: u16| id % 2 == 1;
            assert_eq!(
                r.named_ranges_where(|c| odd(c.kind_id())),
                order[below.clone()]
                    .iter()
                    .filter(|c| c.is_named() && odd(c.kind_id()))
                    .map(|c| (c.start_byte(), c.end_byte()))
                    .collect::<Vec<_>>(),
                "named_ranges_where of {}",
                at()
            );
            for skipped in ["", "attribute_item"] {
                let mut want = Vec::new();
                recovery_spots(n, false, skipped, &mut want);
                seen.spots += want.len();
                assert_eq!(
                    r.recovery_spots(&|c| is_object(c.kind_str()), &|c| c.kind_str() == skipped),
                    want,
                    "recovery_spots of {}",
                    at()
                );
            }
            let mut leaves = order[below]
                .iter()
                .filter(|c| c.child_count() == 0)
                .peekable();
            let mut locator = r.leaf_locator();
            for p in n.start_byte()..n.end_byte() + 2 {
                while leaves.next_if(|l| l.end_byte() <= p).is_some() {}
                let want = leaves.peek().filter(|l| l.start_byte() <= p);
                seen.leaves += usize::from(want.is_some());
                assert_eq!(
                    locator.leaf_at(p).map(RawNode::id),
                    want.map(|l| of(**l)),
                    "leaf_at({p}) of {}",
                    at()
                );
            }
        }
    }

    fn is_object(kind: &str) -> bool {
        matches!(
            kind,
            "codeunit_declaration" | "table_declaration" | "page_declaration"
        )
    }

    /// [`RawNode::recovery_spots`] over tree-sitter's nodes.
    fn recovery_spots(n: Node, in_body: bool, skipped: &str, out: &mut Vec<(usize, bool)>) {
        if n.is_error() || n.is_missing() {
            out.push((n.start_position().row, in_body));
            return;
        }
        if n.kind() == skipped {
            return;
        }
        let mut opened = in_body;
        for c in (0..n.child_count()).filter_map(|k| n.child(k)) {
            opened |= is_object(n.kind()) && c.kind() == "{" && !c.is_missing();
            if c.has_error() {
                recovery_spots(c, opened, skipped, out);
            }
        }
    }

    /// ENG-83: the flat tree and its id tables answer exactly what tree-sitter's
    /// own node API answers, on every node of the r0 corpus (584 files) and a broken
    /// source (ERROR and MISSING nodes): `kind` and `kind_str` against
    /// `RawKind::try_from_raw(node.kind())` and `node.kind()`, aliased nodes
    /// included (keyed by the alias-aware `kind_id`); `named_children` against
    /// tree-sitter's; `field` and `children_by_field` against the lookups by
    /// name, for every field a child holds, and on every 8th file for every
    /// `FieldName` (absent ones included); and every other method ([`compare`]).
    ///
    /// DISCRIMINATIONS (2026-11-16), each red then green restored: `kind`
    /// keyed by `grammar_id` (aliases ignored) -> an aliased node reads
    /// `ReportKeyword` where `ObjectTypeKeyword` is due; `named_children`
    /// yielding anonymous children too -> fails on file 0's
    /// `page_declaration`; `field` reading the next field's id -> `BaseObject`
    /// of the same node differs.
    #[test]
    fn id_tables_answer_what_the_string_api_did() {
        let mut sources = corpus();
        sources.push(
            "codeunit 1 X\n{\n    procedure P(\n    begin\n        if then x := ;\n    end\n"
                .into(),
        );
        let mut seen = Seen::default();
        for (i, src) in sources.iter().enumerate() {
            let all_fields = i % 8 == 0 || i + 1 == sources.len();
            compare(&format!("file {i}"), src, all_fields, &mut seen);
        }
        eprintln!("{seen:?}");
        assert!(seen.nodes > 50_000, "precondition: nodes walked ({seen:?})");
        assert!(seen.aliased > 0, "precondition: aliased nodes ({seen:?})");
        assert!(seen.errors > 0, "precondition: ERROR nodes ({seen:?})");
        assert!(seen.fields > 10_000, "precondition: fields held ({seen:?})");
    }

    /// The flat tree is tree-sitter's tree on broken files too: every corpus file cut off
    /// in its middle, and with one token taken out of its second half. Such trees hold
    /// ERROR nodes, MISSING ones (empty, some of them named) and comments in odd places.
    #[test]
    fn a_broken_file_reads_as_tree_sitter_gives_it() {
        const TOKENS: [&str; 8] = [";", ")", "(", "end", "begin", "}", "then", "'"];
        let mut seen = Seen::default();
        for (i, src) in corpus().iter().enumerate() {
            let middle = src.floor_char_boundary(src.len() / 2);
            let deep = i % 8 == 0;
            compare(&format!("file {i}, cut"), &src[..middle], deep, &mut seen);
            let token = TOKENS[i % TOKENS.len()];
            if let Some(p) = src[middle..].find(token) {
                let (before, after) = src.split_at(middle + p);
                let holed = format!("{before}{}", &after[token.len()..]);
                compare(&format!("file {i}, no {token}"), &holed, deep, &mut seen);
            }
        }
        eprintln!("{seen:?}");
        assert!(seen.errors > 500, "precondition: ERROR nodes ({seen:?})");
        assert!(seen.missing > 100, "precondition: MISSING nodes ({seen:?})");
        assert!(seen.comments > 100, "precondition: comments ({seen:?})");
        assert!(
            seen.passed_over > 0,
            "precondition: an empty named sibling ({seen:?})"
        );
        assert!(seen.spots > 500, "precondition: recovery spots ({seen:?})");
    }

    /// Every `every`th line of `src`, and the `of - 1` lines after it, in both arms of an `#if`.
    fn in_arms(src: &str, every: usize, of: usize, symbol: &str) -> String {
        let lines: Vec<&str> = src.lines().collect();
        let mut out = String::new();
        let mut at = 0;
        while at < lines.len() {
            let end = lines.len().min(at + of);
            let block = lines[at..end].join("\n");
            if at % every < of && at >= every {
                out.push_str(&format!("#if {symbol}\n{block}\n#else\n{block}\n#endif\n"));
            } else {
                out.push_str(&format!("{block}\n"));
            }
            at = end;
        }
        out
    }

    /// The flat tree is tree-sitter's tree where `#if` cuts through a construct: every corpus
    /// file with single lines, or pairs of them, in both arms of an `#if`, and with a second
    /// round of `#if` over the first. The grammar reads such files with hidden rules under
    /// aliases, whose fields tree-sitter finds from the node above on some ways up and not on
    /// others ([`pass_up`]).
    #[test]
    fn a_file_cut_by_conditionals_reads_as_tree_sitter_gives_it() {
        let mut seen = Seen::default();
        for (i, src) in corpus().iter().enumerate() {
            let once = in_arms(src, 5 + i % 7, 1 + i % 2, "A");
            compare(&format!("file {i}, arms"), &once, i % 8 == 0, &mut seen);
            let twice = in_arms(&once, 4 + i % 5, 1 + i % 3, "B");
            compare(&format!("file {i}, nested"), &twice, i % 8 == 0, &mut seen);
        }
        eprintln!("{seen:?}");
        assert!(
            seen.preproc > 10_000,
            "precondition: `#if` nodes ({seen:?})"
        );
        assert!(
            seen.passed_up > 50,
            "precondition: fields passed up ({seen:?})"
        );
    }

    /// The shapes the corpus may lack: no node but the root, no token at all, bytes of
    /// more than one per character, lone CR line ends, a field held by a hidden rule
    /// whose own children hold fields (the receiver chosen by `#if`), and an empty named
    /// node right behind another node.
    #[test]
    fn odd_files_read_as_tree_sitter_gives_them() {
        let mut seen = Seen::default();
        for src in [
            "",
            " \r\n\t ",
            "// only a comment",
            "/* never closed",
            "#if X\n#endif\n",
            "@@@",
            "\u{feff}codeunit 1 \"Ærø €\"\n{\n    // blåbær\n    procedure Å()\n    begin\n    end;\n}\n",
            "codeunit 1 \"Cr\"\r{\r    procedure P()\r    begin\r#if X // c\r        Foo();\r#endif\r    end;\r}\r",
            "codeunit 1 X\n{\n    procedure P()\n    begin\n#if A\n        First\n#else\n        Second\n#endif\n        .Run(1);\n        case true of\n            A: if B then C();\n            else D();\n        end;\n    end;\n}\n",
            // Headers in nested arms, two and three deep.
            "table 1 G\n{\n    fields\n    {\n#if A\n#if B\n#if C\n        field(13; \"Deep\"; Integer)\n        {\n#else\n        field(13; \"Deep NotC\"; Integer)\n        {\n#endif\n#else\n        field(14; \"NotB\"; Integer)\n        {\n#endif\n#else\n        field(15; \"NotA\"; Code[10])\n        {\n#endif\n            Caption = 'D';\n        }\n    }\n}\n",
            "table 1 G\n{\n    fields\n    {\n#if A\n#if B\n        field(11; \"Nested B\"; Integer)\n        {\n            Caption = 'NB';\n#else\n        field(11; \"Nested NotB\"; Integer)\n        {\n            Caption = 'NN';\n#endif\n#else\n        field(12; \"Other\"; Code[10])\n        {\n            Caption = 'O';\n#endif\n            ToolTip = 'N';\n        }\n    }\n}\n",
        ] {
            compare(&format!("{src:?}"), src, true, &mut seen);
        }
        eprintln!("{seen:?}");
        assert!(seen.preproc > 0 && seen.comments > 0 && seen.errors > 0);
        assert_eq!(seen.levels, 2, "precondition: a field passed up two levels");
    }

    /// Offsets, positions and node numbers are held in 32 bits: more is refused, not cut.
    #[test]
    #[should_panic(expected = "a source file under 4 GiB")]
    fn a_file_too_large_for_the_flat_tree_is_refused() {
        assert_eq!(narrow(u32::MAX as usize), u32::MAX, "precondition: it fits");
        narrow(u32::MAX as usize + 1);
    }

    /// `FieldName::ALL[f as usize] == f`: the field-id table is indexed by it.
    #[test]
    fn field_name_all_is_in_declaration_order() {
        for (i, f) in FieldName::ALL.iter().enumerate() {
            assert_eq!(*f as usize, i, "{f:?}");
        }
    }
}
