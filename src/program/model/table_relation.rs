//! ENG-741: a field's `TableRelation` text ([`super::workspace::ModelField::table_relation`])
//! read into its branches, from source and symbols alike (one reader, because a
//! symbol-only field has only the text).
//!
//! The shapes read (the declared-refs pass, `al_syntax::lower::declared_refs`, reads
//! the same ones from the tree):
//! - a target: `T`, `"T"`, `T.F`, `"T"."F"`, a namespace-qualified
//!   `Ns.Sub."T"."F"`; quoted names may hold dots and a doubled `""`;
//! - `T where(F = const(X), G = filter(<> ''), H = field(K))`;
//! - `if (C = const(X)) T1 [where(...)] else if (...) T2 else T3`, every branch;
//! - `//` and `/* */` comments, and `#if` / `#else` / `#endif` lines inside the
//!   text (an `#if` within the value: the lowerer splits only a whole-value one).
//!   A directive line is dropped and every arm's text read as one, so a `where`
//!   that only some builds add is read as always there: its consts exempt more
//!   (the miss side), and arms that each name a target leave a text that does not
//!   read (an unread branch).
//!
//! A target's segments are kept as written (quotes removed): whether `A.B` is a
//! table and its field or a namespace and a table is the model's call (the l4
//! declared-refs resolver's `readings`), not the text's.
//!
//! Text that does not read ends the walk with one branch marked `read: false`, so
//! a relation is never read as having fewer branches than it has.

use al_syntax::IdentifierFoldExt;

/// One `TableRelation`'s branches, in order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Relation {
    pub branches: Vec<Branch>,
    /// The last branch is a plain `else` after at least one `if` branch, so
    /// some branch applies in every case. `false` for a relation with no
    /// `if` (one unconditional branch).
    pub final_else: bool,
}

/// One branch: `[if (condition)] target [where(filters)]`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Branch {
    /// The target's dotted segments, quotes removed (`["Customer", "No."]`).
    pub target: Vec<String>,
    /// The `if (...)` predicates: on fields of the HOST table.
    pub condition: Vec<Predicate>,
    /// The `where(...)` predicates: on fields of the TARGET table.
    pub filters: Vec<Predicate>,
    /// `false`: the text from here on did not read, so this branch's target and
    /// predicates (and any branch after it) are not known.
    pub read: bool,
}

/// One `Field = kind(value)` predicate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Predicate {
    /// The field, quotes removed.
    pub field: String,
    pub kind: PredicateKind,
    /// `Const`: the value, quotes removed (`"G/L Account"` and `'x'` alike);
    /// `Filter`: the filter text as written, trimmed; `Field`: the field name,
    /// quotes removed.
    pub value: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PredicateKind {
    Const,
    Filter,
    Field,
}

/// Read a `TableRelation` text into its branches (module doc).
#[must_use]
pub fn read_relation(text: &str) -> Relation {
    let clean: Vec<char> = strip_comments_and_directives(text).chars().collect();
    let mut p = Parser { s: &clean, i: 0 };
    let mut out = Relation::default();
    loop {
        match p.branch() {
            Some(b) => out.branches.push(b),
            None => {
                out.branches.push(Branch::default());
                return out;
            }
        }
        if p.at_end() {
            break;
        }
        if !p.keyword("else") {
            out.branches.push(Branch::default());
            return out;
        }
    }
    out.final_else =
        out.branches.len() > 1 && out.branches.last().is_some_and(|b| b.condition.is_empty());
    out
}

/// `text` with every comment and every preprocessor directive line removed,
/// quotes (`"…"`, `'…'`) respected.
pub(crate) fn strip_comments_and_directives(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut quote: Option<char> = None;
    let mut line_start = true;
    while let Some(c) = chars.next() {
        if let Some(q) = quote {
            out.push(c);
            if c == q {
                // A doubled quote is an escape: stay inside.
                if chars.peek() == Some(&q) {
                    out.push(chars.next().unwrap_or(q));
                } else {
                    quote = None;
                }
            }
            continue;
        }
        match c {
            '#' if line_start => {
                // A directive line: drop it to its end.
                for d in chars.by_ref() {
                    if d == '\n' {
                        break;
                    }
                }
                out.push('\n');
                continue;
            }
            '/' if chars.peek() == Some(&'/') => {
                for d in chars.by_ref() {
                    if d == '\n' {
                        break;
                    }
                }
                out.push('\n');
                line_start = true;
                continue;
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut prev = ' ';
                for d in chars.by_ref() {
                    if prev == '*' && d == '/' {
                        break;
                    }
                    prev = d;
                }
                out.push(' ');
                continue;
            }
            '"' | '\'' => quote = Some(c),
            _ => {}
        }
        out.push(c);
        if c == '\n' {
            line_start = true;
        } else if !c.is_whitespace() {
            line_start = false;
        }
    }
    out
}

struct Parser<'a> {
    s: &'a [char],
    i: usize,
}

impl Parser<'_> {
    fn skip_ws(&mut self) {
        while self.s.get(self.i).is_some_and(|c| c.is_whitespace()) {
            self.i += 1;
        }
    }

    fn at_end(&mut self) -> bool {
        self.skip_ws();
        self.i >= self.s.len()
    }

    fn eat(&mut self, c: char) -> bool {
        self.skip_ws();
        if self.s.get(self.i) == Some(&c) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    /// An unquoted word (letters, digits, `_`), not consumed.
    fn peek_word(&mut self) -> String {
        self.skip_ws();
        self.s[self.i..]
            .iter()
            .take_while(|c| c.is_alphanumeric() || **c == '_')
            .collect()
    }

    /// The keyword `kw` (any case) as a whole word.
    fn keyword(&mut self, kw: &str) -> bool {
        let w = self.peek_word();
        if w.fold_identifier() == kw {
            self.i += w.chars().count();
            true
        } else {
            false
        }
    }

    /// One name: a quoted identifier (`""` read as `"`) or a word.
    fn name(&mut self) -> Option<String> {
        self.skip_ws();
        if self.s.get(self.i) == Some(&'"') {
            self.i += 1;
            let mut out = String::new();
            loop {
                let c = *self.s.get(self.i)?;
                self.i += 1;
                if c == '"' {
                    if self.s.get(self.i) == Some(&'"') {
                        self.i += 1;
                        out.push('"');
                    } else {
                        return Some(out);
                    }
                } else {
                    out.push(c);
                }
            }
        }
        let w = self.peek_word();
        if w.is_empty() {
            return None;
        }
        self.i += w.chars().count();
        Some(w)
    }

    /// `[if (preds)] name(.name)* [where(preds)]`.
    fn branch(&mut self) -> Option<Branch> {
        let mut b = Branch {
            read: true,
            ..Branch::default()
        };
        if self.keyword("if") {
            if !self.eat('(') {
                return None;
            }
            b.condition = self.predicates()?;
            if b.condition.is_empty() {
                return None;
            }
        }
        b.target.push(self.name()?);
        while self.eat('.') {
            b.target.push(self.name()?);
        }
        if self.keyword("where") {
            if !self.eat('(') {
                return None;
            }
            b.filters = self.predicates()?;
        }
        Some(b)
    }

    /// `pred (, pred)* )`, the opening `(` already read.
    fn predicates(&mut self) -> Option<Vec<Predicate>> {
        let mut out = Vec::new();
        loop {
            let field = self.name()?;
            if !self.eat('=') {
                return None;
            }
            let word = self.peek_word();
            let kind = match word.fold_identifier().as_str() {
                "const" => PredicateKind::Const,
                "filter" => PredicateKind::Filter,
                "field" => PredicateKind::Field,
                _ => return None,
            };
            self.i += word.chars().count();
            if !self.eat('(') {
                return None;
            }
            let raw = self.balanced()?;
            let value = match kind {
                PredicateKind::Filter => raw.trim().to_string(),
                PredicateKind::Const | PredicateKind::Field => one_value(&raw, kind)?,
            };
            out.push(Predicate { field, kind, value });
            if self.eat(')') {
                return Some(out);
            }
            if !self.eat(',') {
                return None;
            }
        }
    }

    /// The text up to the `)` that closes an already-read `(`, consumed with
    /// it; nested parentheses and quotes respected.
    fn balanced(&mut self) -> Option<String> {
        let mut depth = 0usize;
        let mut quote: Option<char> = None;
        let mut out = String::new();
        loop {
            let c = *self.s.get(self.i)?;
            self.i += 1;
            if let Some(q) = quote {
                if c == q {
                    if self.s.get(self.i) == Some(&q) {
                        out.push(c);
                        self.i += 1;
                    } else {
                        quote = None;
                    }
                }
                out.push(c);
                continue;
            }
            match c {
                '"' | '\'' => quote = Some(c),
                '(' => depth += 1,
                ')' if depth == 0 => return Some(out),
                ')' => depth -= 1,
                _ => {}
            }
            out.push(c);
        }
    }
}

/// A `const(…)` or `field(…)` argument: one quoted name, one string literal
/// (`const` only) or one bare word run, quotes removed; `None` for anything
/// else (`field(upperlimit(X))`).
fn one_value(raw: &str, kind: PredicateKind) -> Option<String> {
    let t = raw.trim();
    if kind == PredicateKind::Const
        && let Some(s) = al_syntax::ir::al_string_literal_text(t)
    {
        return Some(s);
    }
    let chars: Vec<char> = t.chars().collect();
    let mut p = Parser { s: &chars, i: 0 };
    if t.starts_with('"') {
        let n = p.name()?;
        return p.at_end().then_some(n);
    }
    // A bare const may be a number, a sign, a date or a word (`-1`, `0D`).
    let bare = kind == PredicateKind::Const || t.chars().all(|c| c.is_alphanumeric() || c == '_');
    (bare && !t.is_empty() && !t.contains(['(', ')', '"', '\''])).then(|| t.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(field: &str, kind: PredicateKind, value: &str) -> Predicate {
        Predicate {
            field: field.into(),
            kind,
            value: value.into(),
        }
    }

    fn branch(target: &[&str], condition: Vec<Predicate>, filters: Vec<Predicate>) -> Branch {
        Branch {
            target: target.iter().map(|s| s.to_string()).collect(),
            condition,
            filters,
            read: true,
        }
    }

    const UNREAD: Branch = Branch {
        target: Vec::new(),
        condition: Vec::new(),
        filters: Vec::new(),
        read: false,
    };

    /// Every documented shape (module doc), each with its full answer.
    #[test]
    fn read_relation_reads_every_documented_shape() {
        use PredicateKind::{Const, Field, Filter};
        let one = |b: Branch| Relation {
            branches: vec![b],
            final_else: false,
        };
        let cases: Vec<(&str, Relation)> = vec![
            ("Customer", one(branch(&["Customer"], vec![], vec![]))),
            (
                r#""G/L Account"."No.""#,
                one(branch(&["G/L Account", "No."], vec![], vec![])),
            ),
            ("Item.Code", one(branch(&["Item", "Code"], vec![], vec![]))),
            (
                r#"Microsoft.Manufacturing.Forecast."Production Forecast Name""#,
                one(branch(
                    &[
                        "Microsoft",
                        "Manufacturing",
                        "Forecast",
                        "Production Forecast Name",
                    ],
                    vec![],
                    vec![],
                )),
            ),
            // A quoted name holding a dot and a doubled quote.
            (
                r#""Cust. ""A"" Entry".Amount"#,
                one(branch(&["Cust. \"A\" Entry", "Amount"], vec![], vec![])),
            ),
            (
                "\"Analysis Line\".\"Line No.\" where(\"Analysis Area\" = field(\"Analysis Area\"),\n      Name = const('It''s'), Blocked = const(false), \"Type\" = filter(<> '' & ')'))",
                one(branch(
                    &["Analysis Line", "Line No."],
                    vec![],
                    vec![
                        p("Analysis Area", Field, "Analysis Area"),
                        p("Name", Const, "It's"),
                        p("Blocked", Const, "false"),
                        p("Type", Filter, "<> '' & ')'"),
                    ],
                )),
            ),
            (
                r#"Item WHERE(Type = CONST(Inventory), "No." = FILTER(.. 1260 | 1262 .. 99999999))"#,
                one(branch(
                    &["Item"],
                    vec![],
                    vec![
                        p("Type", Const, "Inventory"),
                        p("No.", Filter, ".. 1260 | 1262 .. 99999999"),
                    ],
                )),
            ),
            (
                "if (\"Account Type\" = const(\"G/L Account\")) \"G/L Account\" where(\"Account Type\" = const(Posting))\n            else\n            if (\"Account Type\" = const(Customer)) Customer",
                Relation {
                    branches: vec![
                        branch(
                            &["G/L Account"],
                            vec![p("Account Type", Const, "G/L Account")],
                            vec![p("Account Type", Const, "Posting")],
                        ),
                        branch(
                            &["Customer"],
                            vec![p("Account Type", Const, "Customer")],
                            vec![],
                        ),
                    ],
                    final_else: false,
                },
            ),
            (
                "if (Type = const(Item), Kind = const(\" \")) Item else \"Resource\"",
                Relation {
                    branches: vec![
                        branch(
                            &["Item"],
                            vec![p("Type", Const, "Item"), p("Kind", Const, " ")],
                            vec![],
                        ),
                        branch(&["Resource"], vec![], vec![]),
                    ],
                    final_else: true,
                },
            ),
            // Comments and an `#if` inside the value.
            (
                "if (Kind = const(A)) \"P Entry\" // the entry\n#if X\nelse if (Kind = const(B)) \"P Item\".Code /* a\n code */\n#endif\nelse \"P Item\"",
                Relation {
                    branches: vec![
                        branch(&["P Entry"], vec![p("Kind", Const, "A")], vec![]),
                        branch(&["P Item", "Code"], vec![p("Kind", Const, "B")], vec![]),
                        branch(&["P Item"], vec![], vec![]),
                    ],
                    final_else: true,
                },
            ),
            // A `//` inside quotes is no comment, nor a `#` after text.
            (r#""A//B #1""#, one(branch(&["A//B #1"], vec![], vec![]))),
            // An `#if` whose arms each name a target: unread.
            (
                "\n#if X\n\"P Entry\"\n#else\n\"P Other\"\n#endif\n",
                Relation {
                    branches: vec![branch(&["P Entry"], vec![], vec![]), UNREAD],
                    final_else: false,
                },
            ),
            // A shape the reader does not know: unread from there on.
            (
                "Item where(\"No.\" = upperlimit(field(X))) else Customer",
                one(UNREAD),
            ),
            (
                "if (A = const(B)) Item else (Customer)",
                Relation {
                    branches: vec![branch(&["Item"], vec![p("A", Const, "B")], vec![]), UNREAD],
                    final_else: false,
                },
            ),
            ("", one(UNREAD)),
            (r#""Unclosed"#, one(UNREAD)),
        ];
        for (text, want) in cases {
            assert_eq!(read_relation(text), want, "{text}");
        }
    }

    /// On source, the reader's branch targets equal the declared-refs pass's
    /// `TableRelationTarget` rows (read from the tree), field by field, for
    /// every shape both read. Stated precondition: the fixture holds every
    /// shape (if/else-if/else, namespaces, quoted dots, an `#if` inside the
    /// value, a whole-value `#if`, comments).
    #[test]
    fn read_relation_agrees_with_the_declared_refs_pass_on_source() {
        let src = r#"table 50100 "P Item"
{
    fields
    {
        field(1; A; Code[20])
        {
            TableRelation =
#if X
                "P Entry"
#else
                "P Other"
#endif
                ;
        }
        field(2; B; Code[20])
        {
            TableRelation = if (Kind = const(A)) "P Entry" // first
#if X
            else if (Kind = const(B)) "P Item".Code
#endif
            /* last */ else "P Item";
        }
        field(3; C; Code[20])
        {
            TableRelation = Microsoft.Sales."Cust. Ledger Entry"."No." where("Entry No." = field(A), Open = const(true));
        }
        field(4; D; Code[20])
        {
            TableRelation = Customer
#if Q
                where (X = field(Y))
#endif
                ;
        }
        field(5; Kind; Option) { OptionMembers = A,B; }
        field(6; Open; Boolean) { }
    }
}
"#;
        let af = al_syntax::parse(src);
        let mut ours: Vec<(String, Vec<String>)> = Vec::new();
        for f in &af.objects[0].fields {
            for text in &f.table_relation {
                let r = read_relation(text);
                assert!(r.branches.iter().all(|b| b.read), "{text}: {r:?}");
                for b in r.branches {
                    ours.push((f.name.clone(), b.target));
                }
            }
        }
        let theirs: Vec<(String, Vec<String>)> = al_syntax::declared_refs(src)
            .iter()
            .flat_map(|o| o.refs.iter())
            .filter(|r| r.kind == al_syntax::ir::DeclRefKind::TableRelationTarget)
            .map(|r| match &r.target {
                al_syntax::ir::RefTarget::Dotted { segments } => (
                    r.holder.to_string(),
                    segments.iter().map(|s| s.to_string()).collect(),
                ),
                other => panic!("an unread declared ref: {other:?}"),
            })
            .collect();
        assert_eq!(ours.len(), 7, "precondition: every branch of every field");
        assert_eq!(ours, theirs);
    }
}
