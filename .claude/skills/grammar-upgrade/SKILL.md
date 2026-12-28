---
name: grammar-upgrade
description: Use when tree-sitter-al.commit should move to a newer grammar or a lowerer change is needed: the xtask grammar move / kind_policy / NAMED_KIND_COUNT checklist and the lowerer shape notes.
---

# Upgrading the grammar

al-sem builds with the ONE commit in `tree-sitter-al.commit`; when tree-sitter-al's `main` moves,
nothing here changes until someone moves that file. The move is a commit of its own on a branch
that lands alone, and `scripts/land` takes only a commit on the grammar's public `main`.

**Upgrading the grammar (the checklist every bump since v4.3.0 followed):**

1. `env -u TREE_SITTER_AL_PATH cargo run -p xtask -- grammar move <commit, 40 hex digits>` —
   writes the file, puts the grammar in place, and regenerates the raw vocabulary AND the
   `node-types.sha256` sidecar. In a worktree the grammar is a folder of its own, so nobody
   else's build is disturbed. `env -u`: where the variable is set, it alone decides which folder
   is used, and the command leaves that folder as it is and refuses. Every later cargo call for
   the new commit needs it too, `cargo run -p xtask -- grammar` included.
2. `cargo run -p xtask -- gen-syntax` regenerates alone (after a generator change).
   `crates/al-syntax/build.rs` refuses a grammar at another commit than the file's, and one
   whose `node-types.json` is not the sidecar's.
3. **Triage any new `RawKind` in `crates/al-syntax/src/schema/kind_policy.rs`** (the
   exhaustive match fails the build on purpose — classify it, never wildcard it; new
   `Preproc*` nodes are triaged `Structural`, the lowerer owns descent) and update
   `crates/al-syntax/src/raw/mod.rs`'s `NAMED_KIND_COUNT` anchor in the same commit. That
   anchor is a `--lib` test, so `scripts/check-goldens` will NOT catch it.
4. `CACHE_VERSION_GRAMMAR`, which keys dependency-cache invalidation, is made from the commit
   built in (al-syntax's `GRAMMAR_TAG`): nothing to bump by hand.
   **A new `RawKind` shifts the pack's positional kind index:** bump `PACK_SCHEMA` and
   re-pin the sample pack (`the_sample_pack_encodes_to_pinned_bytes` catches a missed bump;
   found in GRM-04, tree-sitter-al 5.3.0, 2026-11-16). Verify new shapes with the real
   `tree-sitter parse`, never a hand-written stand-in printer.
5. **Measure both sides.** Run the full suite on the OLD grammar and the NEW one and diff
   the per-test outcomes; that is the only way to attribute a moved golden to the grammar
   rather than to whatever else is in your diff. The revert is cheap: `grammar move` back to the
   old commit returns the vocabulary to the committed bytes.

# Notes if you touch the lowerer itself

**Notes still relevant if you touch the lowerer itself** (`crates/al-syntax/src/lower/mod.rs`,
the one place that still reads raw grammar shapes):
- A scoped member trigger (`Object::Member` triggers) is a single named
  `member_trigger_name` CST node (`object`/`member` fields, no literal `::` token in its
  field set) rather than a plain `(identifier)`/`(quoted_identifier)` — `routine_name_text`
  joins the two fields back into `Object::Member` text. Editor consumers
  (`tree-sitter-al/queries/highlights.scm` + `tree-sitter-al/queries/tags.scm`) capture `member_trigger_name` directly;
  the engine does not use `.scm` queries at all (IR-only).
- A `case` branch's `pattern` field binds one `_single_pattern` value per branch value —
  the `,` separators are never tagged `pattern` — and an `in`-as-case-pattern lowers to
  the named `in_expression` node, never an inline `seq` leaking `left`/`operator`/`right`.
  The lowerer keeps a defensive `is_named()` filter on `children_by_field(Pattern)` as
  belt-and-suspenders (an anonymous `,` token has no `RawKind` and would panic if it ever
  reached `lower_expr`).
- Object/field/action bodies wrap their content in a `declaration_body` node (repeat1 of
  `_body_element`); a code block's statements wrap in `statement_block`; report dataitem
  bodies in `report_body`; `var_section`'s body in `var_body`. `grammar.js`'s own rule
  definitions are the source of truth — grep it rather than trusting this list to stay
  current.
- **Validate a lowerer change with the differential goldens** (`cargo test`): zero
  divergences = behaviour-preserving. Goldens are **Rust-owned baselines** regenerated
  from this engine — see Testing Philosophy & Goldens in CLAUDE.md.
- Dump a real tree with `tree-sitter parse <file.al>` from `tree-sitter-al/` — always
  verify a grammar-shape claim against real `tree-sitter parse` output, not just a read
  of `grammar.js` (two owned-grammar field-pollution bugs upstream of the lowerer were
  found exactly this way; see CHANGELOG history).
- **v4.0.0 shapes (2026-08-12 upgrade — what moved and what to rely on):**
  - The statement terminator `;` lives OUTSIDE `code_block`, `if_statement` and the
    branch rules — statement/block spans end at their last real token (1 byte earlier
    than v3 when a `;` followed). Body/branch fields (`body`, `then_branch`,
    `else_branch`, …) hold exactly ONE named node, never `[stmt, ';']`.
  - A dangling `else` binds to the INNER `if` (was: outer construct) — the one v4
    change that alters what a program means. `case … else` bodies are one
    `statement_block`.
  - Operator precedence is Pascal-correct: `and`/`or`/`xor` bind TIGHTER than
    comparison, unary minus tighter than `*` (`-a * b` = `(-a) * b`), and `..` is no
    longer an expression operator. Binary IR shapes reflect this.
  - ~70 more keywords became NAMED nodes (`record_keyword`, `field_keyword`, …), plus
    `assignment_operator` and `filter_operator`. They appear as named children
    everywhere — `schema/kind_policy.rs` classifies them `Trivia` and the shared
    `structural_children` filter drops them, so positional reads stay clean. A new
    RawKind variant fails `kind_policy.rs`'s exhaustive match (the loudness gate):
    triage it there, never wildcard it.
  - Keyword nodes have a UNIFORM shape (one anonymous child, canonical lowercase
    spelling) — read a keyword's text from the node itself, never a child. Queries
    naming non-lowercase anonymous spellings (`"IF"`, `"Then"`) no longer compile.
  - Dotted-reference fields no longer include the `.` separator tokens.
