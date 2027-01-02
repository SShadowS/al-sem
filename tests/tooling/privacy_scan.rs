//! ⟨TLS-412⟩ `scripts/privacy-scan <base> <sha>`: every commit from base to sha may be
//! published (0), carries something that may not (1), or cannot be judged (2). Each
//! rule has a hit and a near miss, on a scratch repo and scratch private folders (two
//! private roots, a released snapshot, partner and owner lists, a path list); a hit
//! names where, never the text. The owner names here are made up (`OWN`, all capitals:
//! that case only; `Northwind Traders`: any case).
//!
//! Proofs (with Edit, each reverted): /work/.al-sem/tools-notes/tls412/proofs.md.

use std::path::{Path, PathBuf};

const SCAN: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/privacy-scan");
/// 40+ characters once whitespace is folded: a copied line.
const PRIVATE: &str = "SalesHeader.CalcFields(\"Amount Including VAT\", \"Amount\");";

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    repo: PathBuf,
    base: String,
}

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let repo = root.join("repo");
        write(
            &root.join("privacy/partners.txt"),
            "# partners\nAcme Partner\n",
        );
        write(
            &root.join("privacy/owners.txt"),
            "# owners\nOWN\nNorthwind Traders\n",
        );
        write(&root.join("privacy/files.txt"), "TeapotCosy.Codeunit.al\n");
        write(
            &root.join("privacy/names.txt"),
            "# names\nBroom Depth\nSoap Dish\n",
        );
        // paths.txt and released.txt name the same folders the settings do (their own test
        // unsets them).
        write(
            &root.join("privacy/paths.txt"),
            &format!(
                "private={}\nprivate={}\npublic={}\ncheckout=Old.Support/Cloud\ncheckout=Git/OWN/\n",
                root.join("do1").display(),
                root.join("do2").display(),
                root.join("snapshot").display()
            ),
        );
        write(
            &root.join("privacy/released.txt"),
            &format!(
                "{}\n{}\n",
                root.join("cdo").display(),
                root.join("cdo2").display()
            ),
        );
        // Two private roots, the released snapshot and two releases; the snapshot and the first
        // release have the first object only.
        write(
            &root.join("snapshot/Snapshot.Codeunit.al"),
            "codeunit 50100 \"Released Posting\"\n{\n}\n",
        );
        write(
            &root.join("do1/src/Sales/Posting.Codeunit.al"),
            &format!(
                "codeunit 50100 \"Released Posting\"\n{{\n        {PRIVATE}\n    short line;\n}}\n"
            ),
        );
        write(
            &root.join("do2/Hidden.Table.al"),
            "table 50200 \"Unreleased Ledger\"\n{\n}\n",
        );
        write(
            &root.join("cdo/Posting.Codeunit.al"),
            "codeunit 50100 \"Released Posting\"\n{\n}\n",
        );
        write(
            &root.join("cdo/Shown Card.Page.al"),
            "page 50101 Shown\n{\n}\n",
        );
        write(
            &root.join("cdo2/Rack.Page.al"),
            "page 7654322 \"Saucer Rack\"\n{\n    procedure RinseOldCup()\n}\n",
        );
        write(&repo.join("README.txt"), "start\n");
        crate::git::run(&repo, &["init", "-q", "-b", "master"]);
        crate::git::run(&repo, &["add", "."]);
        crate::git::run(&repo, &["commit", "-q", "-m", "base"]);
        let base = crate::git::run(&repo, &["rev-parse", "HEAD"]);
        let base = String::from_utf8_lossy(&base.stdout).trim().to_string();
        Fixture {
            _dir: dir,
            root,
            repo,
            base,
        }
    }

    /// One commit writing `files` (path, text) with `message`.
    fn commit(&self, files: &[(&str, &[u8])], message: &str) {
        for (p, bytes) in files {
            let p = self.repo.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, bytes).unwrap();
        }
        crate::git::run(&self.repo, &["add", "-A"]);
        crate::git::run(
            &self.repo,
            &["commit", "-q", "--allow-empty", "-m", message],
        );
    }

    /// (exit, stdout + stderr) of a scan from base to HEAD.
    fn scan(&self, env: &[(&str, &str)]) -> (Option<i32>, String) {
        self.run(&[self.base.as_str(), "HEAD"], env)
    }

    fn run(&self, args: &[&str], env: &[(&str, &str)]) -> (Option<i32>, String) {
        let do_roots = format!(
            "{}:{}",
            self.root.join("do1").display(),
            self.root.join("do2").display()
        );
        let releases = format!(
            "{}:{}:{}",
            self.root.join("snapshot").display(),
            self.root.join("cdo").display(),
            self.root.join("cdo2").display()
        );
        let mut cmd = crate::clean_env::command("python3");
        cmd.arg(SCAN)
            .args(args)
            .current_dir(&self.repo)
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("ALSEM_PRIVACY_DIR", self.root.join("privacy"))
            .env("ALSEM_PRIVACY_DO", do_roots)
            .env("ALSEM_PRIVACY_CDO", releases);
        // An empty value unsets the setting.
        for (k, v) in env {
            if v.is_empty() {
                cmd.env_remove(k);
            } else {
                cmd.env(k, v);
            }
        }
        let out = cmd.output().expect("python3 runs");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code(), text)
    }
}

/// (label, files to commit, commit message, the scan's exit, the rule a hit names).
type Case<'a> = (&'a str, Vec<(&'a str, Vec<u8>)>, &'a str, i32, &'a str);

/// Each case: one commit, then the scan's exit and, for a hit, the rule it names.
#[test]
fn each_rule_hits_and_its_near_miss_passes() {
    let indented = format!("fn x() {{\n\t\t{}\n}}\n", PRIVATE.replace(' ', "   "));
    let cases: Vec<Case> = vec![
        ("clean", vec![("a.txt", b"hello\n".to_vec())], "c", 0, ""),
        // A copied line, re-indented and re-spaced: still a copy.
        (
            "source",
            vec![("a.rs", indented.clone().into_bytes())],
            "c",
            1,
            "a.rs:2: source",
        ),
        // A copied line under 40 characters is no copy.
        (
            "short",
            vec![("a.rs", b"short line;\n".to_vec())],
            "c",
            0,
            "",
        ),
        // A DO file's path, or its .al file name anywhere.
        (
            "path",
            vec![("src/Sales/Posting.Codeunit.al", b"x\n".to_vec())],
            "c",
            1,
            "path",
        ),
        (
            "name",
            vec![("tests/fixtures/posting.codeunit.al", b"x\n".to_vec())],
            "c",
            1,
            "path",
        ),
        // Names git's patch header mangles: an empty new file (no `+++` line at all), a name
        // with a space (a trailing tab there) and a non-ASCII one (quoted there).
        (
            "empty file",
            vec![("tests/fixtures/posting.codeunit.al", Vec::new())],
            "c",
            1,
            "path",
        ),
        (
            "space",
            vec![("my notes.rs", indented.clone().into_bytes())],
            "c",
            1,
            "my notes.rs:2: source",
        ),
        (
            "non-ascii",
            vec![("nøtes.rs", indented.clone().into_bytes())],
            "c",
            1,
            "nøtes.rs:2: source",
        ),
        // ⟨sol r2⟩ An added line whose text starts `++ ` shows as `+++ ...` in the patch: it
        // is scanned, and the lines after it too.
        (
            "plus-plus",
            vec![(
                "n.md",
                b"++ /dev/null\nfor ACME PARTNER only\n++ b/other\n".to_vec(),
            )],
            "c",
            1,
            "n.md:2: partner",
        ),
        (
            "plus-plus-self",
            vec![("n.md", b"x\n++ for ACME PARTNER only\n".to_vec())],
            "c",
            1,
            "n.md:2: partner",
        ),
        // An object only DO has (not released): a hit, whole word, any case.
        (
            "unreleased",
            vec![("n.md", b"the \"unreleased ledger\" table\n".to_vec())],
            "c",
            1,
            "name",
        ),
        (
            "released",
            vec![("n.md", b"the \"Released Posting\" codeunit\n".to_vec())],
            "c",
            0,
            "",
        ),
        (
            "partner",
            vec![("n.md", b"for ACME PARTNER only\n".to_vec())],
            "c",
            1,
            "partner",
        ),
        // A count of the customer's findings near its name; ratios and edges are fine.
        (
            "count",
            vec![("notes.md", b"- d43: 12 findings on OWN\n".to_vec())],
            "c",
            1,
            "count",
        ),
        (
            "count-near",
            vec![("notes.md", b"- on OWN:\n- 12 findings went\n".to_vec())],
            "c",
            1,
            "count",
        ),
        (
            "ratio",
            vec![("notes.md", b"- instructions x0.93 on OWN, 41 s\n".to_vec())],
            "c",
            0,
            "",
        ),
        (
            "edges",
            vec![(
                "notes.md",
                b"- OWN: unknown 12 edges in 3 resolved routines\n".to_vec(),
            )],
            "c",
            0,
            "",
        ),
        (
            "no-owner",
            vec![("notes.md", b"- 12 findings on a fixture\n".to_vec())],
            "c",
            0,
            "",
        ),
        // An all-capitals owner name matches in that case only.
        (
            "owner-case",
            vec![("notes.md", b"- 12 findings in own code\n".to_vec())],
            "c",
            0,
            "",
        ),
        (
            "card-ids",
            vec![(
                "notes.md",
                b"- TLS-405, ENG-743/744 files on OWN\n".to_vec(),
            )],
            "c",
            0,
            "",
        ),
        (
            "message",
            vec![],
            "fix: 7 findings fewer on northwind traders",
            1,
            "message line 1: count",
        ),
        (
            "binary",
            vec![("b.bin", vec![0, 1, 2, 0, 255])],
            "c",
            1,
            "binary",
        ),
    ];
    for (label, files, message, want, rule) in cases {
        let f = Fixture::new();
        let files: Vec<(&str, &[u8])> = files.iter().map(|(p, b)| (*p, b.as_slice())).collect();
        f.commit(&files, message);
        let (code, text) = f.scan(&[]);
        assert_eq!(code, Some(want), "{label}: {text}");
        if want == 1 {
            assert!(
                text.lines()
                    // `<where>: <rule> (<why>)`: the rule word in place, not anywhere
                    // (a path hit says "file name").
                    .any(
                        |l| l.starts_with("privacy-scan: HIT ") && l.contains(&format!("{rule} ("))
                    ),
                "{label}: no HIT naming {rule:?}: {text}"
            );
            assert!(text.contains("REFUSED"), "{label}: {text}");
        }
        // Never the text itself.
        for secret in [PRIVATE, "Unreleased Ledger", "Acme Partner"] {
            assert!(
                !text.to_lowercase().contains(&secret.to_lowercase()),
                "{label}: {text}"
            );
        }
    }
}

/// ⟨TLS-454⟩ One line of text each: a path or file name written in it, and the ratios a
/// count rule must not read as counts. `rule` is empty for a clean line.
#[test]
fn paths_and_ratios_in_a_text_line() {
    let names = "path (names an .al file";
    let below = "path (a file or folder below";
    let checkout = "path (a private checkout folder";
    let cases = [
        // An .al file of the private source (either root) or of the released app.
        ("see Hidden.Table.al", names),
        ("see src/x/posting.codeunit.al:12.", names),
        ("a loop at `Shown Card.Page.al:7`", names),
        ("a loop at _Hidden.Table.al_", names),
        ("write(\"\\nHidden.Table.al\")", names),
        ("a loop at src%2FShown%20Card.Page.al", names),
        ("cat Shown\\ Card.Page.al", names),
        // Somebody else's file, and a longer name that only ends the same way.
        ("see SalesPost.Codeunit.al:12", ""),
        ("see MyPosting.Codeunit.al:12", ""),
        // The pinned baseline: its folder name, alone or with Cloud or Test, and no more.
        // `@` stands for the name: written out, these lines would be hits of their own when a
        // landing merges a branch forked before them.
        ("run on DO-@", ""),
        ("run on U:/Git/DO-@/Cloud.", ""),
        ("run on `U:\\Git\\DO-@\\Test`, twice", ""),
        ("run on DO-@/Cloud/ now", ""),
        ("write(\"run on DO-@/Cloud\\n\")", ""),
        ("write(\"run on DO-@\\n\")", ""),
        ("run on DO-@%2FCloud%2Fsrc", below),
        ("run on DO-@/Cloud/src", below),
        ("run on /src/@/Cloud/src", below),
        ("run on DO-@\\Test\\.alpackages", below),
        ("run on DO-@/Other", below),
        ("run on DO-@/Cloud-old", below),
        ("run on DO-@/Cloud/-scratch", below),
        ("run on DO-@/Cloud/**/x", below),
        // An odd line break inside one added line hides nothing.
        ("note\rsee Hidden.Table.al", names),
        ("note\u{c}see Hidden.Table.al", names),
        // Any listed checkout folder, with either slash.
        ("run on u:\\git\\old.support\\cloud", checkout),
        ("run on /src/Git/OWN/Cloud", checkout),
        ("write(\"\\nOld.Support%2FCloud\")", checkout),
        ("run on Git/OWN-next", ""),
        // A share or a ratio is no count; a count beside one still is.
        ("28 % of the findings on OWN", ""),
        ("28% of the findings on OWN", ""),
        ("x2.8 the findings on OWN", ""),
        ("28 % of the 12 findings on OWN", "count ("),
        ("x2.8 the findings on OWN, 12 now", "count ("),
        ("findings on OWN (ratio,count): x2.8,12", "count ("),
        ("x2,12 findings on OWN", "count ("),
        ("findings on OWN (count,share): 12,28%", "count ("),
        ("d43 on OWN: 12.5 findings a day", "count ("),
    ];
    let mut wrong = Vec::new();
    for (line, rule) in cases {
        let line = line.replace('@', "cdo-baseline");
        let f = Fixture::new();
        f.commit(&[("n.md", format!("{line}\n").as_bytes())], "c");
        let (code, text) = f.scan(&[]);
        let hit = rule.is_empty() || text.contains(&format!("n.md:1: {rule}"));
        if code != Some(i32::from(!rule.is_empty())) || !hit {
            wrong.push(format!("WRONG {line}: {text}"));
        }
        assert!(!text.contains("checkout folders NOT checked"), "{text}");
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// ⟨TLS-425⟩ A copied line whose quotes are escaped, and a name or a copied line that only two
/// lines in a row hold together. `hit` is empty for a clean text.
#[test]
fn escaped_and_wrapped_text_is_seen() {
    let escaped = PRIVATE.replace('"', "\\\"");
    let twice = escaped.replace('\\', "\\\\").replace('"', "\\\"");
    let (a, b) = PRIVATE.split_at(PRIVATE.find("\"Amount\"").unwrap());
    let cases = [
        (format!("let x = \"{escaped}\";\n"), "n.md:1: source"),
        (format!("{{\"x\": \"{twice}\"}}\n"), "n.md:1: source"),
        // Another field: no copy.
        (
            format!("let x = \"{}\";\n", escaped.replace("Including", "Without")),
            "",
        ),
        (
            "/// the Unreleased\n    /// Ledger table\n".into(),
            "n.md:2: name (wrapped",
        ),
        (
            "let x = \"the Unreleased \\\n    Ledger table\";\n".into(),
            "n.md:2: name (wrapped",
        ),
        (
            "- for Acme\n  Partner only\n".into(),
            "n.md:2: partner (wrapped",
        ),
        (
            format!("// {a}\n// {b}\n"),
            "n.md:2: source (a copied line, wrapped",
        ),
        (
            format!(
                "let x = \"{} \\\n    {}\";\n",
                a.trim().replace('"', "\\\""),
                b.replace('"', "\\\"")
            ),
            "n.md:2: source (a copied line, wrapped",
        ),
        // Broken where the private line has no space.
        (
            PRIVATE.replace('(', "(\n    "),
            "n.md:2: source (a copied line, wrapped",
        ),
        // The words apart, or in the other order.
        ("the Unreleased\nold Ledger\n".into(), ""),
        ("the Ledger\nUnreleased\n".into(), ""),
        ("the Unreleased\n\nLedger\n".into(), ""),
    ];
    for (text, hit) in &cases {
        let f = Fixture::new();
        // Twice: a hunk that another file follows, and the last one.
        f.commit(&[("n.md", text.as_bytes()), ("z.md", text.as_bytes())], "c");
        let (code, out) = f.scan(&[]);
        assert_eq!(code, Some(i32::from(!hit.is_empty())), "{text}: {out}");
        assert!(out.contains(hit), "{text}: {out}");
        let last = hit.replace("n.md", "z.md");
        assert!(out.contains(&last), "{text}: {out}");
    }
    // In a commit message too.
    let f = Fixture::new();
    f.commit(&[], "c\n\nabout the Unreleased\nLedger table");
    let (code, out) = f.scan(&[]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("message line 4: name (wrapped"), "{out}");
    // (the file before, the file after, the hit): one half may be older than the commit, two
    // added lines with an old one between them are no pair, and what was there stays quiet.
    let hit = "n.md:2: name (wrapped";
    for (before, after, hit) in [
        ("the Unreleased\n", "the Unreleased\nLedger table\n", hit),
        ("Ledger table\n", "the Unreleased\nLedger table\n", hit),
        ("middle\n", "the Unreleased\nmiddle\nLedger table\n", ""),
        (
            "the Unreleased\nLedger table\n",
            "the Unreleased\nLedger table\nmore\n",
            "",
        ),
    ] {
        let mut f = Fixture::new();
        f.commit(&[("n.md", before.as_bytes())], "c");
        f.base = "HEAD~1".into();
        f.commit(&[("n.md", after.as_bytes())], "c");
        let (code, out) = f.scan(&[]);
        assert_eq!(code, Some(i32::from(!hit.is_empty())), "{after}: {out}");
        assert!(out.contains(hit), "{after}: {out}");
    }
}

/// ⟨TLS-510⟩ An option list of the private source is a hit whatever its length, as a parameter,
/// a variable, a field's members or its caption, in any spelling a copy may take. What
/// Microsoft's source (`microsoft=`) has is none; without that entry it is one.
#[test]
fn an_option_list_of_the_private_source_is_a_hit() {
    let list = "n.md:1: options (an option list of";
    let wrapped = "n.md:2: options (an option list, wrapped";
    let run = "n.md:3: options (an option list over several lines";
    let cases = [
        // The parameter as it stands, and the list under another name and as members.
        ("p(Shade: Option Teal,\"Deep Rust\"; N: Integer)", list),
        ("Other: Option Teal,\"Deep Rust\";", list),
        ("X: array[3] of Option Teal,\"Deep Rust\";", list),
        ("OptionMembers = Teal,\"Deep Rust\";", list),
        // Other spacing, case and an empty first name.
        ("SHADE :option  \" \", TEAL , \"deep  rust\"", list),
        // In a string literal, one and two levels deep, and after a written line break.
        ("let x = \"Shade: Option Teal,\\\"Deep Rust\\\";\";", list),
        (
            "{\"x\": \"Shade: Option Teal,\\\\\\\"Deep Rust\\\\\\\"\"}",
            list,
        ),
        (
            "let x = \"var\\nShade: Option\\nTeal,\\\"Deep Rust\\\";\";",
            list,
        ),
        // Members that take two lines there, and a caption.
        ("OptionMembers = Oak,Birch,Elm;", list),
        ("OptionCaption = ' ,Oaken,Birchen', Comment = 'x';", list),
        // Without the word Option: three names, or a name of two words.
        ("let x = [\"Oak\", \"Birch\", \"Elm\"];", list),
        ("the kinds `Teal`, `Deep Rust`", list),
        // Two plain words are prose there, and a list with the word.
        ("the kinds salt, pepper", ""),
        ("Kind: Option Salt,Pepper;", list),
        ("let x = \"Kind: Option \\\"Salt\\\",Pepper;\";", list),
        // Two lines in a row.
        ("// Shade: Option Teal,\n// \"Deep Rust\"", wrapped),
        // Another list, a longer one, and one too short to say anything.
        ("Shade: Option Teal,\"Deep Blue\";", ""),
        // A comma or more names around it.
        ("[Ash, Oak, Birch, Elm]", list),
        ("Shade: Option Teal,\"Deep Rust\", which is", list),
        ("[\"Oak\", \"Birch\", \"Elm\",]", list),
        ("(\"Oak\", \"Birch\", \"Elm\", 3)", list),
        ("Kind: Option Salt,Pepper, which is", list),
        ("Odd: Option Draft,\"Signed Off\", which is", list),
        ("[Oak, Birch, Elmwood]", ""),
        // Two plain words in the other ways to write a list.
        ("\"Kind: Option \"\"Salt\"\",Pepper;\"", list),
        ("the kind `Option` `Salt,Pepper`", list),
        ("Option: Salt,Pepper", list),
        ("OptionMembers: Salt,Pepper", list),
        ("{\"OptionMembers\":\"Salt,Pepper\"}", list),
        (
            "{\"Name\":\"OptionMembers\",\"Value\":\"Salt,Pepper\"}",
            list,
        ),
        ("Kind: Option \\u0022Salt\\u0022,Pepper;", list),
        ("Kind: Option &quot;Salt&quot;,Pepper;", list),
        ("OptionCaptionML = ENU='Salt,Pepper';", list),
        // One name a line, reported where it starts; a line between the names is no list.
        (
            "let x = [\n    \"Ash\",\n    \"Oak\",\n    \"Birch\",\n    \"Elm\",\n];",
            run,
        ),
        (
            "// Kind: Option\n\n//\n// Salt,\n// Pepper",
            "n.md:1: options (an option list over",
        ),
        ("\"Oak\",\n\"Birch\",\nx\n\"Elm\",", ""),
        ("Agreed: Option Yes,No;", ""),
        // Microsoft has the list; under this name only the private source does.
        ("State: Option Draft,\"Signed Off\";", ""),
        ("Other: Option Draft,\"Signed Off\";", ""),
        ("Odd: Option Draft,\"Signed Off\";", list),
    ];
    let with_lists = || {
        let f = Fixture::new();
        write(
            &f.root.join("do2/Paint.Codeunit.al"),
            "codeunit 50300 Paint\n{\n    procedure P(Shade: Option Teal,\"Deep Rust\"; Agreed: \
             Option Yes,No)\n    var\n        State: Option Draft,\"Signed Off\";\n        \
             Odd: Option Draft,\"Signed Off\";\n        Kind: Option Salt,Pepper;\n}\n",
        );
        write(
            &f.root.join("do2/Wood.Table.al"),
            "table 50301 Wood\n{\n    OptionMembers = \" \",Oak,\n        Birch,Elm;\n    \
             OptionCaption = ' ,Oaken,Birchen';\n}\n",
        );
        // The released snapshot is private source too: its lists are no exception. It and a release
        // declare the objects, so no hit is a `name` hit.
        for released in ["snapshot", "cdo"] {
            write(
                &f.root.join(released).join("Paint.Codeunit.al"),
                "codeunit 50300 Paint\n{\n    procedure P(Shade: Option Teal,\"Deep Rust\")\n}\n",
            );
            write(
                &f.root.join(released).join("Wood.Table.al"),
                "table 50301 Wood\n{\n}\n",
            );
        }
        write(
            &f.root.join("ms/src/Doc.Table.al"),
            "table 1 Doc\n{\n    var State: Option Draft,\"Signed Off\";\n}\n",
        );
        f
    };
    let mut wrong = Vec::new();
    for (line, hit) in cases {
        let f = with_lists();
        let list = f.root.join("privacy/paths.txt");
        let paths = std::fs::read_to_string(&list).unwrap();
        let ms = f.root.join("ms");
        write(&list, &format!("{paths}microsoft={}\n", ms.display()));
        f.commit(&[("n.md", format!("{line}\n").as_bytes())], "c");
        let (code, text) = f.scan(&[]);
        if code != Some(i32::from(!hit.is_empty())) || !text.contains(hit) {
            wrong.push(format!("WRONG {line}: {text}"));
        }
        assert!(!text.to_lowercase().contains("teal"), "{text}");
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // No microsoft= entry: nothing is taken off. An entry that names no folder: refused.
    let f = with_lists();
    f.commit(&[("n.md", b"State: Option Draft,\"Signed Off\";\n")], "c");
    let (code, text) = f.scan(&[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains(list), "{text}");
    write(
        &f.root.join("privacy/paths.txt"),
        "checkout=a/\nmicrosoft=/no/such/folder\n",
    );
    let (code, text) = f.scan(&[]);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("no Microsoft source folder"), "{text}");
}

/// ⟨TLS-510⟩ A long run of backslashes does not make the scan hang (it takes under a second).
#[test]
fn a_long_run_of_backslashes_is_scanned_in_time() {
    let f = Fixture::new();
    let line = format!("a, {} b\n", "\\".repeat(200_000));
    f.commit(&[("n.md", line.as_bytes())], "c");
    let start = std::time::Instant::now();
    let (code, text) = f.scan(&[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}

/// ⟨TLS-510⟩ A comment ruler that the private source has too is no copied line, whole or over
/// two lines; a line of as many signs with 12 letters is one.
#[test]
fn a_comment_ruler_is_no_copied_line() {
    let signs = "=".repeat(40);
    let ruler = format!("// {signs} {signs}");
    let eleven = format!("// {signs} Mixed paints");
    let twelve = format!("// {signs} Mixed colours");
    let cases = [
        (ruler.clone(), ""),
        (format!("// {signs}\n// {signs}"), ""),
        (eleven.clone(), ""),
        (twelve.clone(), "n.md:1: source (a copied line of"),
        (
            twelve.replace(" Mixed", "\n// Mixed"),
            "n.md:2: source (a copied line, wrapped",
        ),
    ];
    for (added, hit) in &cases {
        let f = Fixture::new();
        write(
            &f.root.join("do2/Ruler.Codeunit.al"),
            &format!("{ruler}\n{eleven}\n{twelve}\n"),
        );
        f.commit(&[("n.md", format!("{added}\n").as_bytes())], "c");
        let (code, text) = f.scan(&[]);
        assert_eq!(code, Some(i32::from(!hit.is_empty())), "{added}: {text}");
        assert!(text.contains(hit), "{added}: {text}");
    }
}

/// ⟨TLS-454⟩ A path list with no `checkout=` line, or an empty one, is refused, and so is a
/// released snapshot with no .al file; with no path list at all the verdict line says what
/// was not checked.
#[test]
fn a_missing_checkout_list_or_released_file_is_never_silent() {
    let f = Fixture::new();
    f.commit(&[("n.md", b"run on Git/OWN/Cloud\n")], "c");
    let empty = f.root.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let (code, text) = f.scan(&[("ALSEM_PRIVACY_CDO", empty.to_str().unwrap())]);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("no .al file"), "{text}");
    for list in ["public=x\n", "public=x\ncheckout=\n"] {
        write(&f.root.join("privacy/paths.txt"), list);
        let (code, text) = f.scan(&[]);
        assert_eq!(code, Some(2), "{list:?}: {text}");
        assert!(text.contains("no checkout= entry"), "{list:?}: {text}");
    }
    // A misspelt key beside a good entry.
    write(
        &f.root.join("privacy/paths.txt"),
        "public=x\ncheckout=a/\nchekout=b/\n",
    );
    let (code, text) = f.scan(&[]);
    assert_eq!(code, Some(2), "{text}");
    std::fs::remove_file(f.root.join("privacy/paths.txt")).unwrap();
    let (code, text) = f.scan(&[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("checkout folders NOT checked"), "{text}");
}

/// ⟨TLS-454⟩ The text rules also judge a commit message and an added file's own name.
#[test]
fn a_released_file_name_in_a_message_or_as_a_file_is_a_hit() {
    let rule = "path (names an .al file";
    for (file, message) in [
        ("a.txt", "see Shown Card.Page.al:7"),
        ("notes/Shown Card.Page.al", "c"),
    ] {
        let f = Fixture::new();
        f.commit(&[(file, b"")], message);
        let (code, text) = f.scan(&[]);
        assert_eq!(code, Some(1), "{file}: {text}");
        assert!(text.contains(rule), "{file}: {text}");
    }
}

/// A small CBOR value for the TLS-441 cases.
enum Cbor {
    T(&'static str),
    I(u64),
    A(Vec<Cbor>),
    M(Vec<(Cbor, Cbor)>),
}

fn cbor(c: &Cbor) -> Vec<u8> {
    fn head(out: &mut Vec<u8>, mt: u8, n: u64) {
        match n {
            0..=23 => out.push(mt << 5 | n as u8),
            24..=255 => out.extend([mt << 5 | 24, n as u8]),
            256..=65535 => {
                out.push(mt << 5 | 25);
                out.extend((n as u16).to_be_bytes());
            }
            _ => {
                out.push(mt << 5 | 26);
                out.extend((n as u32).to_be_bytes());
            }
        }
    }
    fn go(c: &Cbor, out: &mut Vec<u8>) {
        match c {
            Cbor::I(n) => head(out, 0, *n),
            Cbor::T(s) => {
                head(out, 3, s.len() as u64);
                out.extend(s.as_bytes());
            }
            Cbor::A(v) => {
                head(out, 4, v.len() as u64);
                v.iter().for_each(|c| go(c, out));
            }
            Cbor::M(v) => {
                head(out, 5, v.len() as u64);
                for (k, c) in v {
                    go(k, out);
                    go(c, out);
                }
            }
        }
    }
    let mut out = Vec::new();
    go(c, &mut out);
    out
}

/// ⟨TLS-441⟩ A `.cbor`/`.cbor.gz` golden that decodes completely is scanned: every text string
/// and map key by a text line's rules, the hit naming the file and the decoded path but never
/// the matched text (not even as a key in the path). A real golden passes; one that does not
/// decode completely (truncated, trailing bytes, not CBOR, a broken gzip) stays refused.
#[test]
fn cbor_goldens_are_decoded_and_scanned() {
    use Cbor::{A, I, M, T};
    let golden = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/cli-b-goldens/fingerprint/ws-d1-multi-caller.cbor"
    );
    let real = std::fs::read(golden).unwrap();
    let real_gz = std::fs::read(format!("{golden}.gz")).unwrap();
    let mut broken_gz = real_gz.clone();
    let mid = broken_gz.len() / 2;
    broken_gz[mid] ^= 0xFF;
    let mut trailing = real.clone();
    trailing.push(0);
    // The golden's gzip header has no flags (10 bytes): set FNAME and store a name after it.
    assert_eq!(real_gz[3], 0, "the golden's gzip header carries flags");
    let mut gz_named = real_gz[..10].to_vec();
    gz_named[3] |= 0x08;
    gz_named.extend(b"r.cbor\0");
    gz_named.extend(&real_gz[10..]);
    let mut indefinite = vec![0xA2, 0x61, b'm', 0x7F, 0x6B];
    indefinite.extend(b"Unreleased ");
    indefinite.push(0x66);
    indefinite.extend(b"Ledger");
    indefinite.extend([0xFF, 0x61, b'n', 0]);
    // An integer 0 in each: a NUL byte, so git sees a binary file even without the attribute.
    let in_string = cbor(&M(vec![(
        T("findings"),
        A(vec![M(vec![
            (T("message"), T("see the Unreleased Ledger table")),
            (T("line"), I(0)),
        ])]),
    )]));
    // The value under the banned key hits too (a partner name): its path must not show the key.
    let in_string_again = in_string.clone();
    let in_key = cbor(&M(vec![
        (T("Unreleased Ledger"), T("for Acme Partner")),
        (T("n"), I(0)),
    ]));
    let a_count = cbor(&A(vec![T("Northwind Traders has 12 findings"), I(0)]));
    // (label, file, bytes, exit, what the output must hold)
    let cases: Vec<(&str, &str, Vec<u8>, i32, &str)> = vec![
        (
            "string",
            "g/s.cbor",
            in_string,
            1,
            "g/s.cbor at .findings[0].message: name (",
        ),
        ("key", "g/k.cbor", in_key, 1, "g/k.cbor at .<key 0>: name ("),
        // The partner hit under that key: the path names the key by number.
        (
            "value under a banned key",
            "g/v.cbor",
            cbor(&M(vec![
                (T("Unreleased Ledger"), T("for Acme Partner")),
                (T("n"), I(0)),
            ])),
            1,
            "g/v.cbor at .<key 0's value>: partner (",
        ),
        ("count", "g/c.cbor", a_count, 1, "g/c.cbor at [0]: count ("),
        ("real golden", "g/r.cbor", real.clone(), 0, "clean"),
        ("real golden gzipped", "g/r.cbor.gz", real_gz, 0, "clean"),
        (
            "truncated",
            "g/t.cbor",
            real[..real.len() / 2].to_vec(),
            1,
            "decode as CBOR completely: g/t.cbor",
        ),
        (
            "trailing bytes",
            "g/x.cbor",
            trailing,
            1,
            "decode as CBOR completely: g/x.cbor",
        ),
        (
            "not CBOR",
            "g/n.cbor",
            vec![0xFF, 0, 1, 2],
            1,
            "decode as CBOR completely: g/n.cbor",
        ),
        (
            "broken gzip",
            "g/b.cbor.gz",
            broken_gz,
            1,
            "decode as CBOR completely: g/b.cbor.gz",
        ),
        // A stored file name in the gzip header would go public unscanned.
        (
            "gzip header text",
            "g/h.cbor.gz",
            gz_named,
            1,
            "decode as CBOR completely: g/h.cbor.gz",
        ),
        // {"a": h'78797a', "n": 0}: a byte string could hide text.
        (
            "byte string",
            "g/y.cbor",
            vec![0xA2, 0x61, b'a', 0x43, b'x', b'y', b'z', 0x61, b'n', 0],
            1,
            "decode as CBOR completely: g/y.cbor",
        ),
        (
            "control character",
            "g/z.cbor",
            cbor(&M(vec![(T("a"), T("x\u{1}y")), (T("n"), I(0))])),
            1,
            "decode as CBOR completely: g/z.cbor",
        ),
        // [0, break]: a break inside a definite array.
        (
            "break in a definite array",
            "g/d.cbor",
            vec![0x82, 0, 0xFF],
            1,
            "decode as CBOR completely: g/d.cbor",
        ),
        // {"m": (_ "Unreleased ", "Ledger"), "n": 0}: an indefinite string's chunks are joined.
        (
            "indefinite string",
            "g/i.cbor",
            indefinite,
            1,
            "g/i.cbor at .m: name (",
        ),
        // An owner name as a key is no text rule's hit, but must not show in the path either.
        (
            "owner name as a key",
            "g/o.cbor",
            cbor(&M(vec![(T("OWN"), T("has 12 findings")), (T("n"), I(0))])),
            1,
            "g/o.cbor at .<key 0's value>: count (",
        ),
    ];
    for (label, file, bytes, exit, want) in cases {
        let f = Fixture::new();
        f.commit(
            &[
                (".gitattributes", b"*.cbor binary\n*.cbor.gz binary\n"),
                (file, &bytes),
            ],
            "c",
        );
        let (code, text) = f.scan(&[]);
        assert_eq!(code, Some(exit), "{label}: {text}");
        assert!(text.contains(want), "{label}: {text}");
        for banned in ["Unreleased", "Northwind", "Acme", ".OWN"] {
            assert!(
                !text.contains(banned),
                "{label}: the matched text printed: {text}"
            );
        }
    }

    // A name holding " and " (git's `Binary files ... and b/z and q.cbor differ` line splits
    // it): the file itself is judged, never the clean q.cbor beside it.
    let f = Fixture::new();
    f.commit(
        &[
            (".gitattributes", b"*.cbor binary\n"),
            ("z and q.cbor", &in_string_again),
            ("q.cbor", &real),
        ],
        "c",
    );
    let (code, text) = f.scan(&[]);
    assert_eq!(code, Some(1), "a name with ' and ': {text}");
    assert!(
        text.contains("z and q.cbor at .findings[0].message: name ("),
        "{text}"
    );
    // A .cbor git diffs as text (no attribute, no NUL byte) is decoded too: on the text path the
    // string's length byte sits glued to the name ("qUnreleased Ledger") and no rule sees it.
    let f = Fixture::new();
    f.commit(
        &[(
            "notes/x.cbor",
            &cbor(&M(vec![(T("m"), T("Unreleased Ledger"))])),
        )],
        "c",
    );
    let (code, text) = f.scan(&[]);
    assert_eq!(code, Some(1), "a .cbor git sees as text: {text}");
    assert!(text.contains("notes/x.cbor at .m: name ("), "{text}");
}

/// A deleted binary publishes nothing new.
#[test]
fn a_deleted_binary_is_no_hit() {
    let f = Fixture::new();
    std::fs::write(f.repo.join("b.bin"), [0u8, 1, 2, 0, 255]).unwrap();
    crate::git::run(&f.repo, &["add", "b.bin"]);
    crate::git::run(&f.repo, &["commit", "-q", "-m", "c"]);
    let f2_base = crate::git::run(&f.repo, &["rev-parse", "HEAD"]);
    let base = String::from_utf8_lossy(&f2_base.stdout).trim().to_string();
    crate::git::run(&f.repo, &["rm", "-q", "b.bin"]);
    crate::git::run(&f.repo, &["commit", "-q", "-m", "drop"]);
    let f = Fixture { base, ..f };
    let (code, text) = f.scan(&[]);
    assert_eq!(code, Some(0), "{text}");
}

/// ⟨TLS-449⟩ A file added or changed under tests/cli-output-goldens/cdo/ is a hit (the CDO
/// rendering goldens live in the private store only); its manifest beside the folder, a
/// sibling family and deleting the folder are not. Break: drop the rule -> the first
/// assertion fails.
#[test]
fn a_private_cdo_golden_in_the_repo_is_a_hit() {
    // Another case checks out into the same folder on Windows and macOS: its own fixture,
    // since a case-insensitive disk cannot hold both spellings.
    let upper = Fixture::new();
    upper.commit(
        &[("tests/cli-output-goldens/CDO/b.human.txt", b"plain text\n")],
        "add",
    );
    let (code, text) = upper.scan(&[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains(
            "goldens (a private CDO golden in the repo: tests/cli-output-goldens/CDO/b.human.txt)"
        ),
        "{text}"
    );
    let f = Fixture::new();
    f.commit(
        &[("tests/cli-output-goldens/cdo/a.human.txt", b"plain text\n")],
        "add",
    );
    let (code, text) = f.scan(&[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains(
            "goldens (a private CDO golden in the repo: tests/cli-output-goldens/cdo/a.human.txt)"
        ),
        "{text}"
    );
    // A file committed as the folder's own name.
    let g = Fixture::new();
    g.commit(&[("tests/cli-output-goldens/cdo", b"x\n")], "bare");
    let (code, text) = g.scan(&[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("goldens (a private CDO golden in the repo: tests/cli-output-goldens/cdo)"),
        "{text}"
    );
    let head = crate::git::run(&f.repo, &["rev-parse", "HEAD"]);
    let base = String::from_utf8_lossy(&head.stdout).trim().to_string();
    let f = Fixture { base, ..f };
    crate::git::run(&f.repo, &["rm", "-rq", "tests/cli-output-goldens/cdo"]);
    f.commit(
        &[
            ("tests/cli-output-goldens/cdo.manifest", b"x\n"),
            ("tests/cli-output-goldens/impact/b.txt", b"x\n"),
        ],
        "move",
    );
    let (code, text) = f.scan(&[]);
    assert_eq!(code, Some(0), "{text}");
}

/// ⟨TLS-424⟩ An empty partner list checks no partner names: the verdict line itself says so,
/// clean or refused, and stops saying it once the list has an entry.
#[test]
fn an_empty_partner_list_is_said_on_the_verdict_line() {
    for (list, unchecked) in [
        ("# partners\n", true),
        ("# partners\nAcme Partner\n", false),
    ] {
        for (message, code, verdict) in [
            ("c", 0, "privacy-scan: clean"),
            ("the Unreleased Ledger table", 1, "privacy-scan: REFUSED"),
        ] {
            let f = Fixture::new();
            write(&f.root.join("privacy/partners.txt"), list);
            f.commit(&[("a.txt", b"hello\n")], message);
            let (got, text) = f.scan(&[]);
            assert_eq!(got, Some(code), "{list:?}: {text}");
            let line = text.lines().last().unwrap();
            assert!(line.starts_with(verdict), "{list:?}: {text}");
            assert_eq!(
                line.contains("partner names NOT checked"),
                unchecked,
                "{list:?}: {text}"
            );
        }
    }
}

/// ⟨sol r2⟩ What a push publishes beyond the message and the files: the author and committer
/// identities, and the real objects behind any local `refs/replace/` stand-in.
#[test]
fn identities_and_replaced_objects_are_scanned() {
    // (role, committer name, author): each identity alone carries the name.
    for (label, committer, author) in [
        ("author", "Plain", "ACME PARTNER <a@example.invalid>"),
        ("committer", "ACME PARTNER", "Plain <p@example.invalid>"),
    ] {
        let f = Fixture::new();
        std::fs::write(f.repo.join("a.txt"), "hello\n").unwrap();
        crate::git::run(&f.repo, &["add", "a.txt"]);
        let committer = format!("user.name={committer}");
        let author = format!("--author={author}");
        crate::git::run(
            &f.repo,
            &["-c", &committer, "commit", "-q", &author, "-m", "c"],
        );
        let (code, text) = f.scan(&[]);
        assert_eq!(code, Some(1), "{label}: {text}");
        assert!(
            text.contains(&format!(" {label}: partner (")),
            "{label}: {text}"
        );
        assert!(
            !text.to_lowercase().contains("acme partner"),
            "{label}: {text}"
        );
    }

    // A private commit replaced locally by a clean one: the scan reads the private one, as the
    // push sends it.
    let f = Fixture::new();
    f.commit(&[("n.md", b"for ACME PARTNER only\n")], "c");
    let private = crate::git::run(&f.repo, &["rev-parse", "HEAD"]);
    let private = String::from_utf8_lossy(&private.stdout).trim().to_string();
    crate::git::run(&f.repo, &["reset", "-q", "--hard", f.base.as_str()]);
    f.commit(&[("n.md", b"hello\n")], "c");
    let clean = crate::git::run(&f.repo, &["rev-parse", "HEAD"]);
    let clean = String::from_utf8_lossy(&clean.stdout).trim().to_string();
    crate::git::run(&f.repo, &["replace", private.as_str(), clean.as_str()]);
    crate::git::run(&f.repo, &["reset", "-q", "--hard", private.as_str()]);
    let (code, text) = f.scan(&[]);
    assert_eq!(code, Some(1), "replaced: {text}");
    assert!(text.contains("n.md:1: partner ("), "replaced: {text}");
}

/// ⟨TLS-514⟩ Procedure names, object names in their other spellings, object numbers and the
/// dependencies' file names, each with its near misses, and the two lists; all asked through
/// `--text`, one line of text each. Every name is made up. An empty rule: a clean line.
#[test]
fn names_numbers_and_the_two_lists_in_a_text() {
    let f = Fixture::new();
    write(
        &f.root.join("do2/Kettle.Codeunit.al"),
        "codeunit 7654321 \"Kettle Lid Mgt.\"\n{\n\
         \x20   procedure BoilKettleTwice()\n\
         \x20   procedure PourTea()\n\
         \x20   procedure RinseOldCup()\n\
         \x20   procedure StackCupsHigh()\n\
         \x20   procedure FoldTeaTowel()\n\
         \x20   local procedure \"Warm The Pot\"()\n\
         \x20   procedure \"Stir The Cup\"()\n\
         \x20   procedure StackTheSmallPlates()\n\
         \x20   procedure rinseSmallPlate()\n\
         \x20   procedure SmørBrød()\n\
         \x20   procedure _HangLadleDry()\n\
         \x20   procedure HangLadleWet_()\n\
         \x20   procedure PourTea2CupsNow()\n\
         \x20   procedure \"Wash The Old Pan\"()\n}\n\
         table 7654333 \"Spoon Rest\"\n{\n}\n\
         table 7654326 \"Køkkenbord\"\n{\n}\n\
         page 7654327 \"Grød Skål\"\n{\n}\n\
         page 7654328 \"Tea-Tray Rack\"\n{\n}\n\
         page 7654329 \"Tea Tray Rack\"\n{\n}\n\
         page 7654330 \"Egg Timer\"\n{\n}\n\
         table 7654331 CakeTin\n{\n}\n\
         table 7654334 PieDish\n{\n}\n\
         table 7654332 \"Jam Jar\"\n{\n}\n\
         page 7654321 \"Kettle Page\"\n{\n}\n\
         page 7654322 \"Saucer Rack\"\n{\n}\n\
         table 7654322 \"Teaspoon Drawer\"\n{\n}\n\
         table 7654323 Samovar\n{\n}\n\
         table 7654324 \"Napkin Ring\"\n{\n}\n\
         table 7654325 \"Sugar Bowl\"\n{\n}\n\
         table 51234 \"Cake Stand\"\n{\n}\n\
         table 7654335 \"Milk Jug\"\n{\n}\n\
         codeunit 7654336 Whisk\n{\n    procedure DryWetSpoonNow()\n}\n\
         table 7654337 \"Oven Glove\"\n{\n}\n\
         codeunit 7654338 \"Cup Hook\"\n{\n}\n\
         table 7654339 \"Towel Hook\"\n{\n}\n\
         pageextension 7654340 \"Rack Hook\" extends \"Item Card\"\n{\n}\n\
         table 7654341 \"Bread Bin\"\n{\n    procedure HangCupsUp()\n}\n\
         table 7654342 \"Grødske\"\n{\n}\n",
    );
    write(&f.root.join("do2/Ladle.Codeunit.al"), "// no object\n");
    // The snapshot shows all of these, and one number; the others below it does not.
    write(
        &f.root.join("snapshot/All.Codeunit.al"),
        "codeunit 50103 All\n{\n    var A: Page \"Saucer Rack\"; B: Record \"Jam Jar\"; C: Record CakeTin; D: Page \"Grød Skål\";\n    \
         E: Record \"Køkkenbord\"; F: Record \"Samovar\"; G: Record \"Spoon Rest\"; SpoonRest, Whisk: Integer;\n    \
         H: Page \"Kettle Page\"; I: Page \"Egg Timer\"; J: Record PieDish; K: Record \"Soap Dish\";\n    \
         L: Codeunit \"Cup Hook\"; M: Record \"Towel Hook\"; N: Page \"Rack Hook\";\n    \
         begin RinseOldCup(); \"Stir The Cup\"(); BoilKettleTwice(); rinseSmallPlate(); Grødske(); Open(7654332, 'a7654333b'); end;\n}\n\
         table 50105 \"Bread Bin\"\n{\n}\ntable 50106 HangCupsUpØst\n{\n}\n",
    );
    // ⟨TLS-523⟩ One release calls two of the procedures and uses two of the objects and a number:
    // that makes no name public, nor does a permission list, a property's value on a line of its
    // own, a variable, a comment or a text string. The other declares some, but `Whisk` as a
    // procedure only, and uses two more: as a return type on a line of its own, and in a text over
    // several lines. Microsoft's source has another procedure, two of the pages, three tables, and
    // three names only as words of a comment (`TestKettlePageOpen` below: no name of theirs written
    // together either).
    write(
        &f.root.join("cdo2/More.Codeunit.al"),
        "codeunit 50104 More\n{\n    procedure Whisk()\n    procedure Grødske()\n    procedure HangCupsUp()\n    procedure DryWetSpoonNow()\n    \
         procedure Hang(A: Integer):\n        Codeunit \"Cup Hook\"\n    var\n        T: Text;\n    begin\n        \
         T := @'it''s\ntable 7654339 \"Towel Hook\"\n{\n';\n    end;\n}\n\
         table 7654337 \"Oven Glove\"\n{\n}\n\
         pageextension 7654340 \"Rack Hook\"\n    extends \"Item Card\"\n{\n}\n",
    );
    write(
        &f.root.join("cdo/Uses.Codeunit.al"),
        "codeunit 50102 Uses\n{\n    Permissions =\n        table \"Jam Jar\" = R,\n        table CakeTin = R;\n    \
         RunObject =\n        page \"Grød Skål\";\n    \
         var S: Page \"Saucer Rack\"; Samovar, SpoonRest: Integer;\n    \
         // procedure BoilKettleTwice()\n/*\ntable 7654326 \"Køkkenbord\"\n*/\n    \
         begin S.RinseOldCup(); S.\"Stir The Cup\"(); Open(7654332);\n    \
         Message('procedure rinseSmallPlate()', 'a7654333b'); end;\n}\n",
    );
    write(
        &f.root.join("ms/Cups.Codeunit.al"),
        "codeunit 9 Cups\n{\n    procedure StackCupsHigh()\n}\n\
         page 9 \"Tea Tray Rack\"\n{\n}\npage 10 \"Egg Timer\"\n{\n}\n\
         // a samovar and a kettle page, warm the pot\ntable 11 \"Soap Dish\"\n{\n}\ntable 12 PieDish\n{\n}\n\
         table 13 \"Milk Jug\"\n{\n}\n",
    );
    let paths = std::fs::read_to_string(f.root.join("privacy/paths.txt")).unwrap();
    write(
        &f.root.join("privacy/paths.txt"),
        &format!("{paths}microsoft={}\n", f.root.join("ms").display()),
    );
    write(
        &f.root.join("privacy/files.txt"),
        // A byte order mark, as Windows writes one, hides no first entry.
        "\u{feff}TeapotCosy.Codeunit.al\nSugarTongs.Codeunit.al\n",
    );
    write(
        &f.root.join("privacy/allow.txt"),
        "# false hits\nFoldTeaTowel | a made-up reason\n\"unused\" | another\n\
         7654325 | a price\nNapkin Ring | a made-up reason\n\
         SugarTongs.Codeunit.al | another\nUses.Codeunit.al | another\n\
         Ladle.Codeunit.al | another\n",
    );
    let cases = [
        ("it calls `BoilKettleTwice()`", "procedure"),
        ("write(\"\\nboilkettletwice\")", "procedure"),
        ("in Cups\\rinseSmallPlate", "procedure"),
        ("it calls _HangLadleDry()", "procedure"),
        ("it calls HangLadleWet_()", "procedure"),
        // A name with spaces only in quotes: without them it may be a plain sentence.
        ("it calls \"Warm The Pot\"() now", "procedure"),
        ("write(\"it calls \\\"Warm The Pot\\\"\")", "procedure"),
        ("first warm the pot, then go", ""),
        // From four words on without spaces and underscores (Rust's spelling): three are anybody's.
        ("fn _stack_the_small_plates()", "procedure"),
        ("fn pour_tea2_cups_now()", "procedure"),
        ("it calls WashTheOldPan", "procedure"),
        ("fn boil_kettle_twice()", ""),
        // Longer, two words (any letter is one), released, Microsoft's, let through.
        ("it calls BoilKettleTwiceMore", ""),
        ("it calls SmørBrød", ""),
        ("it calls \"Stir The Cup\"()", "procedure"), // a release only calls it
        ("it calls PourTea", ""),
        ("it calls RinseOldCup", ""),
        ("it calls StackCupsHigh", ""),
        ("it calls FoldTeaTowel", ""),
        // An object name that ends in a dot, before a member and at the end.
        ("the Kettle Lid Mgt.Run call", "name"),
        ("the \"Kettle Lid Mgt.\" codeunit", "name"),
        ("the Kettle Lid Mgtx", ""),
        // Written together: alone, in a longer name, in snake_case.
        ("KettleLidMgt: Codeunit", "name"),
        ("codeunit TestKettlePageOpen", "name"),
        ("fn opens_kettle_page()", "name"),
        ("the kettlepage", "name"),
        ("OldKettlePages", ""),
        // The longest of them; and one a release has a variable of.
        ("the UnreleasedLedger", "name"),
        ("let SpoonRest = 1", "name"),
        ("the Spoon Rest table", "name"),
        ("the SaucerRack and the Saucer Rack", ""),
        ("the NapkinRing", ""),
        ("GrødSkål: Page", "name"),
        // Two private names in one spelling, one of them Microsoft's; and Microsoft's alone.
        ("the TeaTrayRack", "name"),
        ("the EggTimer", ""),
        ("the Egg Timer", ""),
        ("the PieDish table", ""),
        ("the Kettle Page there", "name"), // a comment's words
        // The snapshot and a release only use it: its number is private too.
        ("the CakeTin table", "name"),
        ("table 7654331", "number"),
        ("the Jam Jar table", "name"),
        // Microsoft's, but the snapshot does not show it: a hit, except written together.
        ("the Milk Jug there", "name"),
        ("the MilkJug there", ""),
        // One word (any letter is one) without quotes in the snapshot, where it may be anything:
        // that a release declares a procedure of this name does not help.
        ("the Whisk codeunit", "name"),
        ("the Grødske table", "name"),
        // The snapshot itself declares it, and no release does: the object and its number.
        ("the Bread Bin table", "name"),
        ("table 7654341", "number"),
        // Its table `HangCupsUpØst` is cut off before the last word here, and shows no such procedure.
        ("it calls HangCupsUp", "procedure"),
        // The first name on the line is public, the second is not.
        ("the Egg Timer and the Jam Jar", "name"),
        // Declared by a release, and not in the snapshot: an object, its number, a procedure.
        ("the Oven Glove table", "name"),
        ("the OvenGlove", "name"),
        ("table 7654337", "number"),
        ("it calls DryWetSpoonNow", "procedure"),
        // A wrapped return type and a text over several lines declare nothing; `extends` on the
        // next line does.
        ("the Cup Hook codeunit", "name"),
        ("the Towel Hook table", "name"),
        ("the Rack Hook page", ""),
        // names.txt: a name of any kind, less one that is Microsoft's and in the snapshot.
        ("the Broom Depth field", "name"),
        ("set BroomDepth", "name"),
        ("the Soap Dish and the SoapDish", ""),
        // One word: whole, and never inside another name. A comment's word is nobody's object.
        ("the Samovar table", "name"),
        ("the Køkkenbord table", "name"),
        ("TestSamovarOpen", ""),
        // Numbers: grouped, in a file name; shared with a public object, short, let through.
        ("codeunit 7654321", "number"),
        ("dep:COD7654321.cs", "number"),
        ("id 7_654_321", "number"),
        ("commit 3fa7654321be09", ""),
        ("id 17654321", ""),
        ("id 7_654_3210", ""),
        ("page 7654322", ""),
        ("table 51234", ""),
        ("table 7654325", ""),
        ("table 7654332", ""),
        ("table 7654333", "number"), // a release has it only inside a longer word
        ("see src/TeapotCosy.Codeunit.al:7", "path"),
        ("see TeapotLid.Codeunit.al:7", ""),
        ("see SugarTongs.Codeunit.al:7 and Uses.Codeunit.al:7", ""),
        // The older rules hold here too.
        ("for ACME PARTNER only", "partner"),
        ("12 findings on OWN", "count"),
        (PRIVATE, "source"),
    ];
    let text = f.root.join("body.md");
    // An empty line between two cases: each stands alone.
    let lines: Vec<&str> = cases.iter().flat_map(|(line, _)| [*line, ""]).collect();
    write(&text, &lines.join("\n"));
    let title = f.root.join("title.txt");
    write(&title, "a plain title");
    let (title, text) = (title.to_str().unwrap(), text.to_str().unwrap());
    let (code, out) = f.run(&["--text", title, text], &[]);
    assert_eq!(code, Some(1), "{out}");
    for (k, (line, rule)) in cases.iter().enumerate() {
        let at = format!("privacy-scan: HIT {text}:{}: ", 2 * k + 1);
        let hits: Vec<&str> = out.lines().filter_map(|l| l.strip_prefix(&at)).collect();
        assert_eq!(hits.is_empty(), rule.is_empty(), "{line}: {hits:?}");
        assert!(
            hits.iter().all(|h| h.starts_with(&format!("{rule} ("))),
            "{line}: {hits:?}"
        );
    }
    assert!(!out.contains(title), "{out}");
    assert!(!out.to_lowercase().contains("kettle"), "{out}");
    let last = out.lines().last().unwrap();
    assert!(
        last.contains("REFUSED") && last.contains("2 text(s)"),
        "{out}"
    );

    // A clean text passes, a missing one or no file at all cannot be judged.
    let (code, out) = f.run(&["--text", title], &[]);
    assert_eq!(code, Some(0), "{out}");
    let (code, out) = f.run(&["--text", title, "/nowhere/body.md"], &[]);
    assert_eq!(code, Some(2), "{out}");
    let (code, out) = f.run(&["--text"], &[]);
    assert_eq!(code, Some(2), "{out}");
    assert!(out.contains("--text <file>"), "{out}");

    // Another encoding hides every name from the rules: refused, never read as clean.
    let odd = f.root.join("odd.md");
    let utf16: Vec<u8> = "the Samovar"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    for (bytes, why) in [
        (utf16.as_slice(), "control character"),
        (b"the K\xf8kkenbord", "not UTF-8"),
    ] {
        std::fs::write(&odd, bytes).unwrap();
        let (code, out) = f.run(&["--text", odd.to_str().unwrap()], &[]);
        assert_eq!(code, Some(2), "{out}");
        assert!(out.contains(why), "{out}");
    }

    // The title and the text are one block, and a name may break over two lines.
    let (head, body) = (f.root.join("head.txt"), f.root.join("two.md"));
    write(&head, "fix OWN counts");
    write(
        &body,
        "12 findings moved\n\nthe Kettle Lid\nMgt. codeunit\n\nan Egg\nTimer and a Milk\nJug\n",
    );
    let (head, body) = (head.to_str().unwrap(), body.to_str().unwrap());
    let (code, out) = f.run(&["--text", head, body], &[]);
    assert_eq!(code, Some(1), "{out}");
    for hit in [
        format!("{body}:1: count ("),
        format!("{body}:4: name (wrapped"),
        format!("{body}:8: name (wrapped"), // Microsoft's, but not in the snapshot
    ] {
        assert!(out.contains(&hit), "{hit}: {out}");
    }
    assert!(!out.contains(&format!("{body}:7: ")), "{out}"); // Microsoft's, and in it

    // Both private names behind one spelling count, in whatever order Python's sets give them.
    let rack = f.root.join("rack.md");
    write(&rack, "the TeaTrayRack");
    for seed in ["1", "2", "3", "4", "5", "6"] {
        let args = ["--text", rack.to_str().unwrap()];
        let (code, out) = f.run(&args, &[("PYTHONHASHSEED", seed)]);
        assert_eq!(code, Some(1), "seed {seed}: {out}");
    }

    // One word of 200,000 characters: under a second, but 53 s when every start word copies the rest.
    let blob = f.root.join("blob.md");
    write(&blob, &"a1".repeat(100_000));
    let started = std::time::Instant::now();
    let (code, out) = f.run(&["--text", blob.to_str().unwrap()], &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());

    // A pushed commit's own message is read by the same rules; an allowed file name may be a path.
    f.commit(
        &[("new/Ladle.Codeunit.al", b"// x\n")],
        "fix: x\n\nas BoilKettleTwice does",
    );
    let (code, out) = f.scan(&[]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains(" message line 3: procedure ("), "{out}");
    assert!(!out.contains("path ("), "{out}");

    // An entry that gives no reason: refused.
    write(&f.root.join("privacy/allow.txt"), "FoldTeaTowel |\n");
    let (code, out) = f.run(&["--text", title], &[]);
    assert_eq!(code, Some(2), "{out}");
    assert!(out.contains("allow.txt entry 1"), "{out}");
    assert!(!out.contains("FoldTeaTowel"), "{out}");
    std::fs::write(f.root.join("privacy/allow.txt"), b"K\xf8k | a reason\n").unwrap();
    let (code, out) = f.run(&["--text", title], &[]);
    assert_eq!(code, Some(2), "{out}");
}

/// What it cannot judge, it refuses (2): fail closed.
#[test]
fn it_refuses_what_it_cannot_judge() {
    let f = Fixture::new();
    f.commit(&[("a.txt", b"hello\n")], "c");
    let inside = f.repo.join("priv");
    std::fs::create_dir_all(&inside).unwrap();
    std::fs::write(inside.join("partners.txt"), "").unwrap();
    // A privacy folder with no owner list, and one whose list names nothing.
    let (no_owners, empty_owners) = (f.root.join("p-no-owners"), f.root.join("p-empty-owners"));
    write(&no_owners.join("partners.txt"), "");
    write(&empty_owners.join("partners.txt"), "");
    write(&empty_owners.join("owners.txt"), "# none\n");
    // The same for the dependencies' file names.
    let (no_files, empty_files) = (f.root.join("p-no-files"), f.root.join("p-empty-files"));
    for d in [&no_files, &empty_files] {
        write(&d.join("partners.txt"), "");
        write(&d.join("owners.txt"), "OWN\n");
    }
    write(&empty_files.join("files.txt"), "# none\n");
    let no_names = f.root.join("p-no-names");
    write(&no_names.join("partners.txt"), "");
    write(&no_names.join("owners.txt"), "OWN\n");
    write(&no_names.join("files.txt"), "Dep.Codeunit.al\n");
    let empty_names = f.root.join("p-empty-names");
    write(&empty_names.join("partners.txt"), "");
    write(&empty_names.join("owners.txt"), "OWN\n");
    write(&empty_names.join("files.txt"), "Dep.Codeunit.al\n");
    write(&empty_names.join("names.txt"), "# none\n");
    for (env, why) in [
        (("ALSEM_PRIVACY_DIR", no_names), "no name list"),
        (
            ("ALSEM_PRIVACY_DIR", empty_names),
            "names.txt names nothing",
        ),
        (
            ("ALSEM_PRIVACY_DIR", f.root.join("nowhere")),
            "no partner list",
        ),
        (
            ("ALSEM_PRIVACY_DIR", inside.clone()),
            "inside the repository",
        ),
        (("ALSEM_PRIVACY_DIR", no_owners), "no owner list"),
        (("ALSEM_PRIVACY_DIR", empty_owners), "names nothing"),
        (("ALSEM_PRIVACY_DIR", no_files), "no file name list"),
        (
            ("ALSEM_PRIVACY_DIR", empty_files),
            "files.txt names nothing",
        ),
        (
            ("ALSEM_PRIVACY_CDO", f.root.join("nowhere")),
            "no released snapshot folder",
        ),
        (
            (
                "ALSEM_PRIVACY_DO",
                f.root.join("do1").join("..").join("nowhere"),
            ),
            "no private source folder",
        ),
        (("ALSEM_PRIVACY_DO", f.root.join("privacy")), "no .al file"),
    ] {
        let (code, text) = f.scan(&[(env.0, env.1.to_str().unwrap())]);
        assert_eq!(code, Some(2), "{env:?}: {text}");
        assert!(text.contains(why), "{env:?}: {text}");
        assert!(text.contains("nothing may be pushed"), "{env:?}: {text}");
    }
    // ⟨TLS-523⟩ A release that is missing or a relative path; the repository or a private root, a
    // folder in one, or one above them.
    write(&inside.join("A.Codeunit.al"), "codeunit 1 A\n{\n}\n");
    let missing = f.root.join("nowhere");
    for (release, why) in [
        (missing.as_path(), "no release folder"),
        (Path::new("../cdo"), "is a relative path"),
        (f.repo.as_path(), "holds, or lies in,"),
        (inside.as_path(), "holds, or lies in,"),
        (f.root.join("do1").as_path(), "holds, or lies in,"),
        (f.root.join("do1/src").as_path(), "holds, or lies in,"),
        (f.root.as_path(), "holds, or lies in,"),
    ] {
        let folders = format!(
            "{}:{}",
            f.root.join("snapshot").display(),
            release.display()
        );
        let (code, text) = f.scan(&[("ALSEM_PRIVACY_CDO", &folders)]);
        assert_eq!(code, Some(2), "{release:?}: {text}");
        assert!(text.contains(why), "{release:?}: {text}");
    }
    // An entry with quotes would match only a text that has them too.
    write(
        &f.root.join("privacy/names.txt"),
        "Soap Dish\n\"Broom Depth\"\n",
    );
    let (code, text) = f.scan(&[]);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("names.txt entry 2"), "{text}");
    assert!(!text.contains("Broom"), "{text}");
}

/// ⟨TLS-527⟩ git lists no commit for a tree, a file or a tag of one, so nothing would be read: refused,
/// as base and as head. An annotated tag's own message isn't read either. Two real commits with none
/// between them pass, but not as "clean".
#[test]
fn only_commits_are_scanned() {
    let f = Fixture::new();
    f.commit(
        &[("a.txt", b"the Unreleased Ledger table\n")],
        "the Unreleased Ledger table",
    );
    crate::git::run(&f.repo, &["tag", "-a", "-m", "t", "noted", "HEAD"]);
    for (name, kind) in [
        ("HEAD^{tree}", "tree"),
        ("HEAD:a.txt", "blob"),
        ("noted", "tag"),
    ] {
        for args in [[f.base.as_str(), name], [name, "HEAD"]] {
            let (code, text) = f.run(&args, &[]);
            assert_eq!(code, Some(2), "{args:?}: {text}");
            let why = format!("{name} is a {kind}, not a commit; nothing may be pushed");
            assert!(text.contains(&why), "{args:?}: {text}");
        }
    }
    let (code, text) = f.scan(&[]);
    assert_eq!(code, Some(1), "{text}");
    // The same commit twice, and the two in the wrong order.
    for args in [["HEAD", "HEAD"], ["HEAD", f.base.as_str()]] {
        let (code, text) = f.run(&args, &[]);
        assert_eq!(code, Some(0), "{args:?}: {text}");
        assert!(
            text.starts_with("privacy-scan: nothing to check (0 commit(s) "),
            "{args:?}: {text}"
        );
    }
}

/// With the settings unset the folders come from paths.txt, and DO_WS adds a private
/// root: an object only DO_WS's root declares is unreleased only when DO_WS is read.
#[test]
fn paths_txt_and_do_ws_name_the_private_roots() {
    let f = Fixture::new();
    f.commit(&[("n.md", b"the Unreleased Ledger table\n")], "c");
    let unset = [("ALSEM_PRIVACY_DO", ""), ("ALSEM_PRIVACY_CDO", "")];
    // paths.txt names both roots: a hit.
    let (code, text) = f.scan(&unset);
    assert_eq!(code, Some(1), "{text}");
    // Only the first root there: the name is no private name.
    write(
        &f.root.join("privacy/paths.txt"),
        &format!(
            "private={}\npublic={}\ncheckout=Git/OWN/\n",
            f.root.join("do1").display(),
            f.root.join("snapshot").display()
        ),
    );
    let (code, text) = f.scan(&unset);
    assert_eq!(code, Some(0), "{text}");
    // DO_WS adds the second.
    let do2 = f.root.join("do2");
    let (code, text) = f.scan(&[unset[0], unset[1], ("DO_WS", do2.to_str().unwrap())]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains(": name ("), "{text}");
    // released.txt names the releases, every one of them: a file name of the second is a hit.
    f.commit(&[("n.md", b"see Rack.Page.al:7\n")], "c");
    let (code, text) = f.scan(&unset);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains(": path ("), "{text}");
    // It names nothing, or is missing: refused.
    write(&f.root.join("privacy/released.txt"), "# none\n");
    let (code, text) = f.scan(&unset);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("released.txt names nothing"), "{text}");
    std::fs::remove_file(f.root.join("privacy/released.txt")).unwrap();
    let (code, text) = f.scan(&unset);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("no list of releases"), "{text}");
    // Either new list in another encoding, or a folder in its place: refused, never read as empty.
    for name in ["released.txt", "names.txt"] {
        let list = f.root.join("privacy").join(name);
        let good = std::fs::read(&list)
            .unwrap_or_else(|_| format!("{}\n", f.root.join("cdo").display()).into_bytes());
        std::fs::write(&list, b"Broom D\xe9pth\n").unwrap();
        let (code, text) = f.scan(&unset);
        assert_eq!(code, Some(2), "{name}: {text}");
        assert!(text.contains(&format!("{name} is not UTF-8")), "{text}");
        std::fs::remove_file(&list).unwrap();
        std::fs::create_dir(&list).unwrap();
        let (code, text) = f.scan(&unset);
        assert_eq!(code, Some(2), "{name}: {text}");
        assert!(text.contains("nothing may be pushed"), "{text}");
        std::fs::remove_dir(&list).unwrap();
        std::fs::write(&list, good).unwrap();
    }
    // No public= line: refused.
    write(
        &f.root.join("privacy/paths.txt"),
        &format!(
            "private={}\ncheckout=Git/OWN/\n",
            f.root.join("do1").display()
        ),
    );
    let (code, text) = f.scan(&unset);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("no released snapshot"), "{text}");
}
