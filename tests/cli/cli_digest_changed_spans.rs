//! #71: `alsem digest --file` / `--diff` resolve changed roots by routine
//! DECLARATION SPAN (the attribute lines, the header and the whole body), not by
//! the start lines of the snapshot's operation / call-site evidence; hunk bodies
//! are read line by line and bounded by the header counts; Interface and
//! ControlAddIn procedures are declaration-only roots; every entry is anchored at
//! its declaration.
//!
//! Every case spawns `CARGO_BIN_EXE_alsem` (the clap arm included), except the
//! prove anchor (`run_prove_pipeline`) and the parser-level counts of the
//! bare-header rows (`parse_unified_diff`, the public parser `--diff` uses).
//! Diff line numbers are 1-based; anchor lines in the JSON are 0-based.
//! Ledger: `.agent/issue-71/ledger.md` (Design, Acceptance matrix).

use std::path::Path;
use std::process::Command;

use serde_json::Value;

use al_sem::engine::ids::{
    normalized_signature_hash, object_key, to_stable_object_id, to_stable_routine_id_from_parts,
};
use al_sem::engine::l5::diff_parser::parse_unified_diff;
use al_sem::engine::l5::prove::run_prove_pipeline;
use al_sem::engine::l5::snapshot::compose_snapshot;
use al_sem::program::model::program_calls::assemble_and_resolve_workspace_program;

const VERSION_OVERRIDE: &str = "cli-spans-v1";

/// A human answer after its four header lines (output validation §5.2); the
/// header must be there, starting with `digest `, its answer `no answer` for
/// a run with no root.
fn after_header(stdout: &str) -> &str {
    let mut parts = stdout.splitn(5, '\n');
    let first = parts.next().unwrap_or("");
    let answer = parts.next().unwrap_or("");
    assert!(first.starts_with("digest "), "{stdout}");
    assert!(answer.starts_with("answer: "), "{stdout}");
    parts.nth(2).unwrap_or("")
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn corpus(fixture: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/r0-corpus")
        .join(fixture)
}

/// The d8 fixture's `src/posting.al`, LF, as committed. `PostSalesDoc` is lines
/// 3-16, `[IntegrationEvent]` is line 18, `OnAfterPostSalesDoc` lines 19-21.
fn d8_posting() -> String {
    std::fs::read_to_string(corpus("ws-d8-commit-in-tx").join("src/posting.al"))
        .unwrap()
        .replace('\r', "")
}

/// Copy `ws-d8-commit-in-tx` into `dir`, with `posting.al` replaced by `posting`
/// (the post-change file text).
fn d8_workspace(dir: &Path, posting: &str) {
    let src = corpus("ws-d8-commit-in-tx");
    write(
        &dir.join("app.json"),
        &std::fs::read_to_string(src.join("app.json")).unwrap(),
    );
    write(
        &dir.join("src/subscriber.al"),
        &std::fs::read_to_string(src.join("src/subscriber.al"))
            .unwrap()
            .replace('\r', ""),
    );
    write(&dir.join("src/posting.al"), posting);
}

/// 1-based line `n` of `text`.
fn line(text: &str, n: usize) -> &str {
    text.split('\n').nth(n - 1).unwrap()
}

/// `text` without its 1-based lines `from..=to`.
fn without_lines(text: &str, from: usize, to: usize) -> String {
    text.split('\n')
        .enumerate()
        .filter(|(i, _)| *i + 1 < from || *i + 1 > to)
        .map(|(_, l)| l)
        .collect::<Vec<_>>()
        .join("\n")
}

/// `alsem digest <ws> <args> --deterministic --format json` -> (doc, exit code).
/// A `diff` is written next to the workspace and passed as `--diff <path>`.
fn digest(ws: &Path, args: &[&str], diff: Option<&str>) -> (Value, i32) {
    let (stdout, stderr, code) = digest_raw(ws, args, diff);
    let doc: Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("{e}: stdout={stdout} stderr={stderr}"));
    (doc, code)
}

/// [`digest`]'s run, unparsed: (stdout, stderr, exit code).
fn digest_raw(ws: &Path, args: &[&str], diff: Option<&str>) -> (String, String, i32) {
    digest_raw_as(ws, args, diff, "json")
}

/// [`digest_raw`] with `--format <format>`.
fn digest_raw_as(
    ws: &Path,
    args: &[&str],
    diff: Option<&str>,
    format: &str,
) -> (String, String, i32) {
    digest_raw_in(None, ws, args, diff, format)
}

/// [`digest_raw_as`] run from `cwd` (the test's own when `None`).
fn digest_raw_in(
    cwd: Option<&Path>,
    ws: &Path,
    args: &[&str],
    diff: Option<&str>,
    format: &str,
) -> (String, String, i32) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_alsem"));
    if let Some(cwd) = cwd {
        cmd.current_dir(cwd);
    }
    // W2-2: these tests read the 2.x document's fields (`--schema 2`, the
    // old shape over the current analysis).
    cmd.arg("digest").arg(ws).args(args);
    if format == "json" {
        cmd.args(["--schema", "2"]);
    }
    let diff_dir = tempfile::tempdir().unwrap();
    if let Some(d) = diff {
        let p = diff_dir.path().join("change.diff");
        std::fs::write(&p, d).unwrap();
        cmd.arg("--diff").arg(&p);
    }
    let out = cmd
        .args(["--deterministic", "--format", format])
        .env("ALCH_DRIVER_VERSION_OVERRIDE", VERSION_OVERRIDE)
        .output()
        .expect("spawn alsem");
    (
        String::from_utf8_lossy(&out.stdout).replace('\r', ""),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

fn entries(doc: &Value) -> Vec<Value> {
    doc["payload"]["entries"].as_array().unwrap().clone()
}

/// The sorted display names of the digest entries (one per root).
fn roots(doc: &Value) -> Vec<String> {
    let mut r: Vec<String> = entries(doc)
        .iter()
        .map(|e| e["routine"]["display"].as_str().unwrap().to_string())
        .collect();
    r.sort();
    r
}

fn diags(doc: &Value) -> Vec<Value> {
    doc["payload"]["changedRootsDiagnostics"]
        .as_array()
        .unwrap()
        .clone()
}

fn diag_kinds(doc: &Value) -> Vec<String> {
    diags(doc)
        .iter()
        .map(|d| d["kind"].as_str().unwrap().to_string())
        .collect()
}

fn entry<'a>(doc: &'a Value, display: &str) -> &'a Value {
    let all = doc["payload"]["entries"].as_array().unwrap();
    let hits: Vec<&Value> = all
        .iter()
        .filter(|e| e["routine"]["display"] == display)
        .collect();
    assert_eq!(hits.len(), 1, "one `{display}` entry expected: {doc}");
    hits[0]
}

/// (file, line, column) of an entry's singular anchor.
fn anchor(e: &Value) -> (String, i64, i64) {
    let a = &e["routine"]["anchor"];
    (
        a["file"].as_str().unwrap_or("").to_string(),
        a["line"].as_i64().unwrap_or(-1),
        a["column"].as_i64().unwrap_or(-1),
    )
}

/// A one-line modification of `path`'s 1-based line `n` (the source on disk is
/// the post-change file; only the line numbers matter to root resolution).
fn one_line_diff(path: &str, n: usize, text: &str) -> String {
    format!("--- a/{path}\n+++ b/{path}\n@@ -{n},1 +{n},1 @@\n-{text} \n+{text}\n")
}

// ---------------------------------------------------------------------------
// A1a
// ---------------------------------------------------------------------------

/// A1a. A hunk on an op-less body line makes the routine a root.
///
/// Precondition: line 9 is `Header."Status Posted" := true;` and the capability
/// snapshot holds no operation and no call site on that line (0-based row 8), so
/// the pre-#71 evidence index could not see it.
/// Mutation: rebuild the index from evidence start lines (the old rule) -> exit 2.
#[test]
fn hunk_on_assignment_line_is_a_changed_root() {
    let dir = tempfile::tempdir().unwrap();
    let posting = d8_posting();
    assert_eq!(
        line(&posting, 9),
        "        Header.\"Status Posted\" := true;"
    );
    d8_workspace(dir.path(), &posting);

    let inputs =
        al_sem::program::inputs::WorkspaceInputs::read(dir.path(), &crate::fingerprint_needs());
    let model = assemble_and_resolve_workspace_program(
        &inputs,
        false,
        al_sem::program::model::workspace::AssemblyNeeds::BASE,
    )
    .unwrap();
    let snap = compose_snapshot(&model);
    let on_row_8 =
        |file: &str, row: u32| file.to_lowercase().ends_with("src/posting.al") && row == 8;
    assert!(
        !snap
            .operation_index
            .iter()
            .any(|o| on_row_8(&o.source_file, o.start_line))
            && !snap
                .callsite_index
                .iter()
                .any(|c| on_row_8(&c.source_file, c.start_line)),
        "precondition: no evidence on row 8"
    );

    let diff = one_line_diff(
        "src/posting.al",
        9,
        "        Header.\"Status Posted\" := true;",
    );
    let (doc, code) = digest(dir.path(), &[], Some(&diff));
    assert_eq!(code, 0, "{doc}");
    assert_eq!(roots(&doc), vec!["PostSalesDoc"], "{doc}");
    assert!(diags(&doc).is_empty(), "{doc}");
}

// ---------------------------------------------------------------------------
// A1b
// ---------------------------------------------------------------------------

/// Every routine shape the model holds: object trigger, subscriber with its
/// attribute, empty publisher, an `#if` duplicate (two declarations, one id),
/// an `#if`-split header (one span, two ids), table field trigger, table
/// trigger, page field trigger, action trigger, report dataitem trigger.
const SHAPES: &str = "codeunit 50200 ShapesCu
{
    trigger OnRun()
    begin
        Message('run');
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::ShapesCu, 'OnPub', '', false, false)]
    local procedure Sub()
    begin
        Message('sub');
    end;

    [IntegrationEvent(false, false)]
    procedure OnPub()
    begin
    end;

#if CLEAN25
    procedure Dup(): Integer
    begin
        exit(1);
    end;
#else
    procedure Dup(): Integer
    begin
        exit(2);
    end;
#endif

#if CLEAN25
    procedure Split(A: Integer)
#else
    procedure Split(A: Integer; B: Integer)
#endif
    begin
        Message('split');
    end;
}

table 50200 ShapesTab
{
    fields
    {
        field(1; \"No.\"; Code[20])
        {
            trigger OnValidate()
            begin
                Message('validate');
            end;
        }
    }

    trigger OnInsert()
    begin
        Message('insert');
    end;
}

page 50200 ShapesPage
{
    SourceTable = ShapesTab;

    layout
    {
        area(Content)
        {
            field(No; Rec.\"No.\")
            {
                trigger OnValidate()
                begin
                    Message('pv');
                end;
            }
        }
    }

    actions
    {
        area(Processing)
        {
            action(Go)
            {
                trigger OnAction()
                begin
                    Message('go');
                end;
            }
        }
    }

    var
        GlobalCount: Integer;
}

report 50200 ShapesRep
{
    dataset
    {
        dataitem(D; ShapesTab)
        {
            trigger OnAfterGetRecord()
            begin
                Message('rec');
            end;
        }
    }
}
";

fn shapes_workspace(dir: &Path, shapes: &str) {
    write(
        &dir.join("app.json"),
        r#"{"id":"7a1e0000-0000-0000-0000-000000000071","name":"Issue71Shapes","publisher":"probe","version":"1.0.0.0","platform":"1.0.0.0","application":"1.0.0.0","idRanges":[{"from":50200,"to":50299}],"runtime":"14.0"}"#,
    );
    write(&dir.join("src/Shapes.al"), shapes);
}

/// A1b. Every modelled routine shape, every line of its span.
///
/// Mutations: (i) start the span at `source_anchor.start_line` -> the attribute
/// rows fail; (ii) `end` exclusive -> the `end;` rows fail; (iii) one span per id
/// -> the first-`Dup`-arm row fails; (iv) the first split arm only -> the `Split`
/// row fails.
#[test]
fn every_routine_shape_line_maps_to_its_routine() {
    // (file text, path, 1-based line, its exact text, expected sorted roots)
    let posting = d8_posting();
    let rows: &[(&str, &str, usize, &str, &[&str])] = &[
        (
            &posting,
            "src/posting.al",
            3,
            "    procedure PostSalesDoc()",
            &["PostSalesDoc"],
        ),
        (&posting, "src/posting.al", 4, "    var", &["PostSalesDoc"]),
        (
            &posting,
            "src/posting.al",
            7,
            "    begin",
            &["PostSalesDoc"],
        ),
        (
            &posting,
            "src/posting.al",
            16,
            "    end;",
            &["PostSalesDoc"],
        ),
        (
            &posting,
            "src/posting.al",
            18,
            "    [IntegrationEvent(false, false)]",
            &["OnAfterPostSalesDoc"],
        ),
        (
            &posting,
            "src/posting.al",
            20,
            "    begin",
            &["OnAfterPostSalesDoc"],
        ),
        (
            SHAPES,
            "src/Shapes.al",
            3,
            "    trigger OnRun()",
            &["OnRun"],
        ),
        (SHAPES, "src/Shapes.al", 6, "    end;", &["OnRun"]),
        (
            SHAPES,
            "src/Shapes.al",
            8,
            "    [EventSubscriber(ObjectType::Codeunit, Codeunit::ShapesCu, 'OnPub', '', false, false)]",
            &["Sub"],
        ),
        (
            SHAPES,
            "src/Shapes.al",
            14,
            "    [IntegrationEvent(false, false)]",
            &["OnPub"],
        ),
        (SHAPES, "src/Shapes.al", 16, "    begin", &["OnPub"]),
        (SHAPES, "src/Shapes.al", 21, "    begin", &["Dup"]),
        (SHAPES, "src/Shapes.al", 26, "    begin", &["Dup"]),
        (
            SHAPES,
            "src/Shapes.al",
            37,
            "        Message('split');",
            &["Split", "Split"],
        ),
        (
            SHAPES,
            "src/Shapes.al",
            47,
            "            trigger OnValidate()",
            &["OnValidate"],
        ),
        (SHAPES, "src/Shapes.al", 55, "    begin", &["OnInsert"]),
        (
            SHAPES,
            "src/Shapes.al",
            73,
            "                end;",
            &["OnValidate"],
        ),
        (
            SHAPES,
            "src/Shapes.al",
            85,
            "                begin",
            &["OnAction"],
        ),
        (
            SHAPES,
            "src/Shapes.al",
            105,
            "            end;",
            &["OnAfterGetRecord"],
        ),
    ];
    let d8 = tempfile::tempdir().unwrap();
    d8_workspace(d8.path(), &posting);
    let shapes = tempfile::tempdir().unwrap();
    shapes_workspace(shapes.path(), SHAPES);

    let mut failures = Vec::new();
    for (text, path, n, want_text, want) in rows {
        assert_eq!(line(text, *n), *want_text, "{path}:{n} fixture text");
        let ws = if *path == "src/posting.al" {
            d8.path()
        } else {
            shapes.path()
        };
        let (doc, code) = digest(ws, &[], Some(&one_line_diff(path, *n, want_text)));
        let got = roots(&doc);
        if got != *want || code != 0 {
            failures.push(format!(
                "{path}:{n} `{want_text}`: want {want:?}, got {got:?} exit {code} diags {:?}",
                diags(&doc)
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));

    // (ii) alone: an ADDED-only hunk on the routine's last line (`end;`, line 16).
    // No `-` line, so no `DeletedAfter` can stand in for an end-exclusive `Added`.
    let (doc, code) = digest(
        d8.path(),
        &[],
        Some("--- a/src/posting.al\n+++ b/src/posting.al\n@@ -15,0 +16,1 @@\n+    end;\n"),
    );
    assert_eq!(
        (code, roots(&doc)),
        (0, vec!["PostSalesDoc".to_string()]),
        "added-only `end;`: {doc}"
    );

    // The two `OnValidate`s (table field, page field) are different routines.
    let (t, _) = digest(
        shapes.path(),
        &[],
        Some(&one_line_diff(
            "src/Shapes.al",
            49,
            "                Message('validate');",
        )),
    );
    let (p, _) = digest(
        shapes.path(),
        &[],
        Some(&one_line_diff(
            "src/Shapes.al",
            72,
            "                    Message('pv');",
        )),
    );
    assert_ne!(
        entry(&t, "OnValidate")["routine"]["stableId"],
        entry(&p, "OnValidate")["routine"]["stableId"]
    );
}

// ---------------------------------------------------------------------------
// A1c-A1f, A1h, A1i
// ---------------------------------------------------------------------------

/// A1c. Context lines create no roots: only line 17 (the blank line between
/// `PostSalesDoc` and the attribute) changes; the header range 14-20 overlaps
/// both routines.
///
/// Mutation: match the header range -> `PostSalesDoc` (and `OnAfterPostSalesDoc`)
/// become roots.
#[test]
fn context_lines_do_not_create_roots() {
    let dir = tempfile::tempdir().unwrap();
    let posting = d8_posting();
    assert_eq!(line(&posting, 17), "");
    d8_workspace(dir.path(), &posting);
    let diff = "--- a/src/posting.al
+++ b/src/posting.al
@@ -14,7 +14,7 @@
         Header.\"Last Posting Date\" := Today;
         Header.Modify();
     end;
-
+
     [IntegrationEvent(false, false)]
     procedure OnAfterPostSalesDoc(Header: Record \"Sales Header\")
     begin
";
    let (doc, code) = digest(dir.path(), &[], Some(diff));
    assert_eq!(code, 2, "{doc}");
    assert!(roots(&doc).is_empty(), "{doc}");
    let d = diags(&doc);
    assert_eq!(d.len(), 1, "{doc}");
    assert_eq!(d[0]["kind"], "hunk-outside-routines");
    assert_eq!(d[0]["startLine"], 14);
    assert_eq!(d[0]["endLine"], 20);
}

/// A1d. Deletions resolve by the interior gap only. Each case's source on disk
/// is the POST-change file.
///
/// Mutations: (i) the cursor starts at `new_start` even when `new_count == 0` ->
/// (b) gives `PostSalesDoc`; (ii) a gap touches a span when L or L+1 is in it ->
/// (c) gives `PostSalesDoc`.
#[test]
fn deletions_resolve_by_interior_gap() {
    let posting = d8_posting();
    let run = |post: &str, diff: &str| {
        let dir = tempfile::tempdir().unwrap();
        d8_workspace(dir.path(), post);
        digest(dir.path(), &[], Some(diff))
    };

    // (a) delete body line 9: the gap between new lines 8 and 9 is interior.
    let (doc, code) = run(
        &without_lines(&posting, 9, 9),
        "--- a/src/posting.al\n+++ b/src/posting.al\n@@ -9,1 +8,0 @@\n-        Header.\"Status Posted\" := true;\n",
    );
    assert_eq!(
        (code, roots(&doc)),
        (0, vec!["PostSalesDoc".to_string()]),
        "(a) {doc}"
    );

    // (b) delete the blank line after `PostSalesDoc`'s `end;` (old line 17).
    let (doc, code) = run(
        &without_lines(&posting, 17, 17),
        "--- a/src/posting.al\n+++ b/src/posting.al\n@@ -17,1 +16,0 @@\n-\n",
    );
    assert_eq!(code, 2, "(b) {doc}");
    assert!(roots(&doc).is_empty(), "(b) {doc}");
    assert_eq!(diag_kinds(&doc), vec!["hunk-outside-routines"], "(b) {doc}");

    // (c) delete old lines 17-21: the blank line and the whole publisher.
    let post_c = without_lines(&posting, 17, 21);
    assert_eq!(line(&post_c, 16), "    end;");
    assert_eq!(line(&post_c, 17), "}");
    let (doc, code) = run(
        &post_c,
        "--- a/src/posting.al\n+++ b/src/posting.al\n@@ -17,5 +16,0 @@\n-\n-    [IntegrationEvent(false, false)]\n-    procedure OnAfterPostSalesDoc(Header: Record \"Sales Header\")\n-    begin\n-    end;\n",
    );
    assert_eq!(code, 2, "(c) {doc}");
    assert!(roots(&doc).is_empty(), "(c) {doc}");

    // (d) delete old line 1 (a comment above the codeunit); the post file is d8.
    let (doc, code) = run(
        &posting,
        "--- a/src/posting.al\n+++ b/src/posting.al\n@@ -1,1 +0,0 @@\n-// old header\n",
    );
    assert_eq!(code, 2, "(d) {doc}");
    assert!(roots(&doc).is_empty(), "(d) {doc}");

    // (e) delete the old last line (a trailing comment after the last table).
    let last = posting.trim_end_matches('\n').split('\n').count();
    assert_eq!(line(&posting, last), "}");
    let (doc, code) = run(
        &posting,
        &format!(
            "--- a/src/posting.al\n+++ b/src/posting.al\n@@ -{},1 +{last},0 @@\n-// trailer\n",
            last + 1
        ),
    );
    assert_eq!(code, 2, "(e) {doc}");
    assert!(roots(&doc).is_empty(), "(e) {doc}");
}

/// A1e. An object-level hunk (a table field line) stays outside every routine.
///
/// Mutation: map any hunk in a file to all its routines -> roots appear.
#[test]
fn object_level_hunk_is_outside_routines() {
    let dir = tempfile::tempdir().unwrap();
    let posting = d8_posting();
    let field = "        field(50; \"Status Posted\"; Boolean) { }";
    assert_eq!(line(&posting, 29), field);
    d8_workspace(dir.path(), &posting);
    let (doc, code) = digest(
        dir.path(),
        &[],
        Some(&one_line_diff("src/posting.al", 29, field)),
    );
    assert_eq!(code, 2, "{doc}");
    assert!(roots(&doc).is_empty(), "{doc}");
    assert_eq!(diag_kinds(&doc), vec!["hunk-outside-routines"], "{doc}");
}

/// A1f. One hunk inside a routine and one outside, in one file: a root AND the
/// diagnostic for the outside hunk, exit 0.
///
/// Mutations: drop the per-hunk diagnostic when the file has any root -> the
/// diagnostic is missing; reset the cursor per file instead of per hunk -> the
/// second hunk mis-resolves.
#[test]
fn one_inside_one_outside_hunk() {
    let dir = tempfile::tempdir().unwrap();
    let posting = d8_posting();
    d8_workspace(dir.path(), &posting);
    let diff = "--- a/src/posting.al
+++ b/src/posting.al
@@ -9,1 +9,1 @@
-        Header.\"Status Posted\" := false;
+        Header.\"Status Posted\" := true;
@@ -29,1 +29,1 @@
-        field(50; \"Status Posted\"; Integer) { }
+        field(50; \"Status Posted\"; Boolean) { }
";
    let (doc, code) = digest(dir.path(), &[], Some(diff));
    assert_eq!(code, 0, "{doc}");
    assert_eq!(roots(&doc), vec!["PostSalesDoc"], "{doc}");
    let d = diags(&doc);
    assert_eq!(d.len(), 1, "{doc}");
    assert_eq!(d[0]["kind"], "hunk-outside-routines");
    assert_eq!(d[0]["startLine"], 29);
    assert_eq!(d[0]["endLine"], 29);
}

/// A1h. Renames: with a hunk, only the touched routine; without one, every
/// routine of the file.
///
/// Mutation: treat a rename-with-hunks as whole-file -> `OnAfterPostSalesDoc`
/// joins the first case.
#[test]
fn rename_with_and_without_hunks() {
    let dir = tempfile::tempdir().unwrap();
    d8_workspace(dir.path(), &d8_posting());
    let head = "diff --git a/src/old.al b/src/posting.al
similarity index 90%
rename from src/old.al
rename to src/posting.al
";
    let with_hunk = format!(
        "{head}--- a/src/old.al\n+++ b/src/posting.al\n@@ -9,1 +9,1 @@\n-        Header.\"Status Posted\" := false;\n+        Header.\"Status Posted\" := true;\n"
    );
    let (doc, code) = digest(dir.path(), &[], Some(&with_hunk));
    assert_eq!(code, 0, "{doc}");
    assert_eq!(roots(&doc), vec!["PostSalesDoc"], "{doc}");

    let pure = "diff --git a/src/old.al b/src/posting.al
similarity index 100%
rename from src/old.al
rename to src/posting.al
";
    let (doc, code) = digest(dir.path(), &[], Some(pure));
    assert_eq!(code, 0, "{doc}");
    assert_eq!(
        roots(&doc),
        vec!["OnAfterPostSalesDoc", "PostSalesDoc"],
        "{doc}"
    );
    // #72: a clean rename is not poisoned by the header-error rule.
    assert!(diags(&doc).is_empty(), "{doc}");
}

/// Final panel (code-review): deleting a routine's FIRST (or only) attribute line
/// makes the routine a root. The gap sits right above the span, and the deleted
/// text, all attribute lines, belongs to the routine below it. (a) delete the
/// only attribute `[IntegrationEvent(false, false)]` (line 18) of
/// `OnAfterPostSalesDoc` -> root. (b) the rule is narrow: the same gap with a
/// deleted blank line in the run (lines 17-18) is a plain deletion -> no root.
///
/// Mutations: (a) treat `DeletedAttributesAfter` like `DeletedAfter` (interior
/// only) -> no root, `hunk-outside-routines`; (b) classify the run by its LAST
/// deleted line -> `OnAfterPostSalesDoc` becomes a root. The parser's run rule
/// itself is pinned by `diff_parser::tests::attribute_only_deletion_runs`.
#[test]
fn deleting_a_routines_first_attribute_line_makes_it_a_root() {
    let posting = d8_posting();
    assert_eq!(line(&posting, 17), "");
    assert_eq!(line(&posting, 18), "    [IntegrationEvent(false, false)]");

    let dir = tempfile::tempdir().unwrap();
    d8_workspace(dir.path(), &without_lines(&posting, 18, 18));
    let (doc, code) = digest(
        dir.path(),
        &[],
        Some(
            "--- a/src/posting.al\n+++ b/src/posting.al\n@@ -18,1 +17,0 @@\n-    [IntegrationEvent(false, false)]\n",
        ),
    );
    assert_eq!(code, 0, "(a) {doc}");
    assert_eq!(roots(&doc), vec!["OnAfterPostSalesDoc"], "(a) {doc}");
    assert!(diags(&doc).is_empty(), "(a) {doc}");

    let dir = tempfile::tempdir().unwrap();
    d8_workspace(dir.path(), &without_lines(&posting, 17, 18));
    let (doc, code) = digest(
        dir.path(),
        &[],
        Some(
            "--- a/src/posting.al\n+++ b/src/posting.al\n@@ -17,2 +16,0 @@\n-\n-    [IntegrationEvent(false, false)]\n",
        ),
    );
    assert_eq!(code, 2, "(b) {doc}");
    assert!(roots(&doc).is_empty(), "(b) {doc}");
    assert_eq!(diag_kinds(&doc), vec!["hunk-outside-routines"], "(b) {doc}");
}

/// Final panel round 2 (flash): the attribute rule covers MULTI-LINE attribute
/// groups. `Handler`'s `[EventSubscriber(…,` / `'Fire', …)]` spans lines 7-8 and
/// sits right above `local procedure Handler()` (line 9). (a) deleting both lines
/// -> `Handler` is a root. (b) mixed: the group plus a `// gone` comment line
/// (lines 7-9, the procedure at 10) -> a plain deletion, no root.
///
/// Mutations: (a) classify each deleted line on its own (`[`-led lines only) ->
/// the continuation line makes the run plain, no root; (b) ignore text after a
/// complete group (no depth-0 `[` check after the first line) -> `Handler`
/// becomes a root.
#[test]
fn deleting_a_multi_line_attribute_makes_the_routine_a_root() {
    let pre = |extra: &str| {
        format!(
            "codeunit 50121 MixCu\n{{\n    procedure Fire()\n    begin\n    end;\n\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::MixCu,\n        'Fire', '', false, false)]\n{extra}    local procedure Handler()\n    begin\n    end;\n}}\n"
        )
    };
    let group = "-    [EventSubscriber(ObjectType::Codeunit, Codeunit::MixCu,\n-        'Fire', '', false, false)]\n";

    let multi = pre("");
    assert_eq!(line(&multi, 9), "    local procedure Handler()");
    let dir = tempfile::tempdir().unwrap();
    d8_workspace(dir.path(), &d8_posting());
    write(
        &dir.path().join("src/Mix.Codeunit.al"),
        &without_lines(&multi, 7, 8),
    );
    let (doc, code) = digest(
        dir.path(),
        &[],
        Some(&format!(
            "--- a/src/Mix.Codeunit.al\n+++ b/src/Mix.Codeunit.al\n@@ -7,2 +6,0 @@\n{group}"
        )),
    );
    assert_eq!(code, 0, "(a) {doc}");
    assert_eq!(roots(&doc), vec!["Handler"], "(a) {doc}");
    assert!(diags(&doc).is_empty(), "(a) {doc}");

    let mixed = pre("    // gone\n");
    assert_eq!(line(&mixed, 9), "    // gone");
    let dir = tempfile::tempdir().unwrap();
    d8_workspace(dir.path(), &d8_posting());
    write(
        &dir.path().join("src/Mix.Codeunit.al"),
        &without_lines(&mixed, 7, 9),
    );
    let (doc, code) = digest(
        dir.path(),
        &[],
        Some(&format!(
            "--- a/src/Mix.Codeunit.al\n+++ b/src/Mix.Codeunit.al\n@@ -7,3 +6,0 @@\n{group}-    // gone\n"
        )),
    );
    assert_eq!(code, 2, "(b) {doc}");
    assert!(roots(&doc).is_empty(), "(b) {doc}");
    assert_eq!(diag_kinds(&doc), vec!["hunk-outside-routines"], "(b) {doc}");
}

/// Final panel round 3 (astra): code after a group's closing `]` on the same line
/// is not attribute text. Deleting `[IntegrationEvent(` / `false, false)] local
/// procedure Gone() begin end;` (old lines 3-4) deletes a whole routine; the
/// unchanged `Survives` (now line 3, right below the gap) must not be blamed.
///
/// Mutation: ignore text after a balanced `]` (classify by bracket balance
/// only) -> `Survives` becomes a root.
#[test]
fn deleting_a_routine_on_its_attribute_closing_line_blames_no_neighbour() {
    let post = "codeunit 50122 GoneCu\n{\n    procedure Survives()\n    begin\n    end;\n}\n";
    assert_eq!(line(post, 3), "    procedure Survives()");
    let dir = tempfile::tempdir().unwrap();
    d8_workspace(dir.path(), &d8_posting());
    write(&dir.path().join("src/Gone.Codeunit.al"), post);
    let (doc, code) = digest(
        dir.path(),
        &[],
        Some(
            "--- a/src/Gone.Codeunit.al\n+++ b/src/Gone.Codeunit.al\n@@ -3,2 +2,0 @@\n-    [IntegrationEvent(\n-        false, false)] local procedure Gone() begin end;\n",
        ),
    );
    assert_eq!(code, 2, "{doc}");
    assert!(roots(&doc).is_empty(), "{doc}");
    assert_eq!(diag_kinds(&doc), vec!["hunk-outside-routines"], "{doc}");
}

/// A1i. The stated limit stays pinned; a change of it is deliberate: a `#if`
/// directive line around duplicated procedures is outside every span.
/// Mutation: extend spans to the enclosing `#if` -> `Dup` becomes a root.
#[test]
fn limits_are_pinned() {
    let shapes = SHAPES.replacen(
        "#if CLEAN25\n    procedure Dup",
        "#if CLEAN26\n    procedure Dup",
        1,
    );
    assert_eq!(line(&shapes, 19), "#if CLEAN26");
    assert_eq!(line(&shapes, 31), "#if CLEAN25");
    let dir = tempfile::tempdir().unwrap();
    shapes_workspace(dir.path(), &shapes);
    let (doc, code) = digest(
        dir.path(),
        &[],
        Some(
            "--- a/src/Shapes.al\n+++ b/src/Shapes.al\n@@ -19,1 +19,1 @@\n-#if CLEAN25\n+#if CLEAN26\n",
        ),
    );
    assert_eq!(code, 2, "(b) {doc}");
    assert!(roots(&doc).is_empty(), "(b) {doc}");
    assert_eq!(diag_kinds(&doc), vec!["hunk-outside-routines"], "(b) {doc}");
}

// ---------------------------------------------------------------------------
// A1g: count-bounded hunk bodies
// ---------------------------------------------------------------------------

/// A1g. Hunk bodies are read line by line, bounded by the header counts.
///
/// Mutations: (a) header tests before the body state -> a phantom file `y`;
/// (b) skip empty lines -> the `+` lands on the blank line 17, no root;
/// (c) read the final split element as a blank context line -> the
/// with-newline case reports no error; (c1) drop the terminating line ->
/// `HandlePosted` missing; header-range fallback -> a context-only root;
/// (e) count `\ No newline` as context -> a parse error.
#[test]
fn hunk_body_is_count_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let posting = d8_posting();
    d8_workspace(dir.path(), &posting);
    let ws = dir.path();
    let sub = std::fs::read_to_string(ws.join("src/subscriber.al")).unwrap();
    assert_eq!(
        line(&sub, 9),
        "        Audit.\"Doc No.\" := Header.\"No.\";"
    );

    // (a) a deleted line `-- x` and an added line `++ y` are body lines.
    let a = "--- a/src/posting.al\n+++ b/src/posting.al\n@@ -9,1 +9,1 @@\n--- x\n+++ y\n";
    let parsed = parse_unified_diff(a);
    assert_eq!(parsed.files.len(), 1, "(a) no phantom file");
    let (doc, code) = digest(ws, &[], Some(a));
    assert_eq!(code, 0, "(a) {doc}");
    assert_eq!(roots(&doc), vec!["PostSalesDoc"], "(a) {doc}");
    assert!(diags(&doc).is_empty(), "(a) {doc}");

    // (b) an EMPTY physical line is context: the `+` is new line 18, the
    // attribute of `OnAfterPostSalesDoc` (line 17 is blank).
    assert_eq!(line(&posting, 17), "");
    let b = "--- a/src/posting.al\n+++ b/src/posting.al\n@@ -17,2 +17,2 @@\n\n-    [IntegrationEvent(true, false)]\n+    [IntegrationEvent(false, false)]\n";
    let (doc, code) = digest(ws, &[], Some(b));
    assert_eq!(code, 0, "(b) {doc}");
    assert_eq!(roots(&doc), vec!["OnAfterPostSalesDoc"], "(b) {doc}");

    // (c) a truncated hunk, with and without the final newline: one error each,
    // roots only from the lines read (`DeletedAfter(2)` is not interior).
    for c in [
        "--- a/src/posting.al\n+++ b/src/posting.al\n@@ -3,2 +3,1 @@\n-old\n",
        "--- a/src/posting.al\n+++ b/src/posting.al\n@@ -3,2 +3,1 @@\n-old",
    ] {
        let (doc, code) = digest(ws, &[], Some(c));
        assert_eq!(
            diag_kinds(&doc)
                .iter()
                .filter(|k| *k == "diff-parse-error")
                .count(),
            1,
            "(c) {c:?}: {doc}"
        );
        assert!(roots(&doc).is_empty(), "(c) {c:?}: {doc}");
        assert_eq!(code, 2, "(c) {c:?}: {doc}");
    }

    // (c1) the line that ends a truncated hunk is re-dispatched as a header. The
    // terminator is an `@@` line, so swallowing it loses the second hunk (line 20,
    // inside `OnAfterPostSalesDoc`); a `diff --git` terminator could not tell,
    // because the following `---`/`+++` open the next file anyway.
    let c1 = "--- a/src/posting.al
+++ b/src/posting.al
@@ -3,2 +3,1 @@
-old
@@ -20,1 +20,1 @@
-x
+y
";
    let (doc, code) = digest(ws, &[], Some(c1));
    assert_eq!(code, 0, "(c1) {doc}");
    assert_eq!(roots(&doc), vec!["OnAfterPostSalesDoc"], "(c1) {doc}");
    assert_eq!(
        diag_kinds(&doc)
            .iter()
            .filter(|k| *k == "diff-parse-error")
            .count(),
        1,
        "(c1) {doc}"
    );

    // (d) a CRLF diff over a CRLF source gives the same roots as LF.
    let crlf = tempfile::tempdir().unwrap();
    d8_workspace(crlf.path(), &posting.replace('\n', "\r\n"));
    let d = one_line_diff(
        "src/posting.al",
        9,
        "        Header.\"Status Posted\" := true;",
    );
    let (lf_doc, _) = digest(ws, &[], Some(&d));
    let (crlf_doc, crlf_code) = digest(crlf.path(), &[], Some(&d.replace('\n', "\r\n")));
    assert_eq!(crlf_code, 0, "(d) {crlf_doc}");
    assert_eq!(roots(&crlf_doc), vec!["PostSalesDoc"], "(d) {crlf_doc}");
    assert_eq!(roots(&crlf_doc), roots(&lf_doc), "(d)");
    assert_eq!(diags(&crlf_doc), diags(&lf_doc), "(d)");

    // (e) `\ No newline at end of file` is not counted.
    let e = "--- a/src/posting.al\n+++ b/src/posting.al\n@@ -9,1 +9,1 @@\n-x\n\\ No newline at end of file\n+y\n\\ No newline at end of file\n";
    let (doc, code) = digest(ws, &[], Some(e));
    assert_eq!(code, 0, "(e) {doc}");
    assert_eq!(roots(&doc), vec!["PostSalesDoc"], "(e) {doc}");
    assert!(diags(&doc).is_empty(), "(e) {doc}");
}

/// A1g(c2). A bare `---`/`+++` pair inside a short hunk is body while its side
/// has count left; the next `@@` ends the hunk as INCOMPLETE (old count 1 left)
/// and attaches to the current file.
///
/// Mutations: apply header tests inside a body -> `src/subscriber.al` becomes a
/// second file and `HandlePosted` a root; drop the re-dispatched line -> hunk 2
/// is lost (caught by the parser-level two-hunk assertion).
#[test]
fn bare_header_pair_inside_short_hunk_is_body() {
    let dir = tempfile::tempdir().unwrap();
    d8_workspace(dir.path(), &d8_posting());
    let diff = "diff --git a/src/posting.al b/src/posting.al
--- a/src/posting.al
+++ b/src/posting.al
@@ -3,3 +3,1 @@
-old
--- a/src/subscriber.al
+++ b/src/subscriber.al
@@ -9,1 +9,1 @@
-x
+y
";
    let parsed = parse_unified_diff(diff);
    assert_eq!(parsed.files.len(), 1, "{:?}", parsed.files);
    assert_eq!(parsed.files[0].path, "src/posting.al");
    assert_eq!(parsed.files[0].hunks.len(), 2);
    assert_eq!(parsed.errors.len(), 1, "{:?}", parsed.errors);
    assert!(parsed.errors[0].contains("+3"), "{:?}", parsed.errors);

    let (doc, code) = digest(dir.path(), &[], Some(diff));
    assert_eq!(code, 0, "{doc}");
    assert_eq!(roots(&doc), vec!["PostSalesDoc"], "{doc}");
    assert_eq!(diag_kinds(&doc), vec!["diff-parse-error"], "{doc}");
}

/// A1g(c2-overrun). A `-` line after the old-side count is spent ends the hunk;
/// the `---` line is re-dispatched as a top-level header and opens file 2.
///
/// Mutation: accept a `-` line while only SOME count remains -> one parsed file,
/// zero errors, roots [`PostSalesDoc`] only.
#[test]
fn minus_line_past_old_count_ends_the_hunk() {
    let dir = tempfile::tempdir().unwrap();
    d8_workspace(dir.path(), &d8_posting());
    let diff = "diff --git a/src/posting.al b/src/posting.al
--- a/src/posting.al
+++ b/src/posting.al
@@ -3,1 +3,2 @@
-old
+a
--- a/src/subscriber.al
+++ b/src/subscriber.al
@@ -9,1 +9,1 @@
-x
+y
";
    let parsed = parse_unified_diff(diff);
    let paths: Vec<&str> = parsed.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, vec!["src/posting.al", "src/subscriber.al"]);
    assert_eq!(parsed.files[0].hunks.len(), 1);
    assert_eq!(parsed.files[1].hunks.len(), 1);
    assert_eq!(parsed.errors.len(), 1, "{:?}", parsed.errors);

    let (doc, code) = digest(dir.path(), &[], Some(diff));
    assert_eq!(code, 0, "{doc}");
    assert_eq!(roots(&doc), vec!["HandlePosted", "PostSalesDoc"], "{doc}");
    assert_eq!(diag_kinds(&doc), vec!["diff-parse-error"], "{doc}");
}

/// A1g(c2-exact). Counts filled exactly: the hunk is COMPLETE, no error; the
/// next `@@` attaches to the current file (`src/posting.al`).
///
/// Mutations: treat count exhaustion as truncation -> one `diff-parse-error`;
/// apply header tests inside a body -> file 2 and `HandlePosted` appear.
#[test]
fn bare_header_pair_exact_fill_is_complete() {
    let dir = tempfile::tempdir().unwrap();
    d8_workspace(dir.path(), &d8_posting());
    let diff = "diff --git a/src/posting.al b/src/posting.al
--- a/src/posting.al
+++ b/src/posting.al
@@ -3,2 +3,1 @@
-old
--- a/src/subscriber.al
+++ b/src/subscriber.al
@@ -9,1 +9,1 @@
-x
+y
";
    let parsed = parse_unified_diff(diff);
    assert_eq!(parsed.files.len(), 1, "{:?}", parsed.files);
    assert_eq!(parsed.files[0].path, "src/posting.al");
    assert_eq!(parsed.files[0].hunks.len(), 2);
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);

    let (doc, code) = digest(dir.path(), &[], Some(diff));
    assert_eq!(code, 0, "{doc}");
    assert_eq!(roots(&doc), vec!["PostSalesDoc"], "{doc}");
    assert!(diags(&doc).is_empty(), "{doc}");
}

/// Final panel (astra): a `+++` line that overruns a hunk's new count is re-read
/// at top level. With no `---` header before it, it must not open a file: the
/// posting hunk's `Added(3)` (inside `PostSalesDoc`, lines 3-16) stays, and the
/// next `@@` attaches to `src/posting.al` (line 9, also inside `PostSalesDoc`).
///
/// Mutation: let any `+++ ` line open a file once a `---` was ever seen -> the
/// posting file is replaced by `src/subscriber.al`; `HandlePosted` (its line 9)
/// becomes the only root.
#[test]
fn orphan_plus_header_keeps_the_current_file() {
    let dir = tempfile::tempdir().unwrap();
    d8_workspace(dir.path(), &d8_posting());
    let diff = "diff --git a/src/posting.al b/src/posting.al
--- a/src/posting.al
+++ b/src/posting.al
@@ -3,2 +3,1 @@
-old
+new
+++ b/src/subscriber.al
@@ -9 +9 @@
-x
+y
";
    let (doc, code) = digest(dir.path(), &[], Some(diff));
    assert_eq!(code, 0, "{doc}");
    assert_eq!(roots(&doc), vec!["PostSalesDoc"], "{doc}");
    assert_eq!(diag_kinds(&doc), vec!["diff-parse-error"], "{doc}");
}

/// Final panel (astra, #71): a hunk header whose range does not fit in i32 is a
/// `diff-parse-error`, not a panic, and opens no hunk. #72: the error names its
/// file and the file gives NO roots (it used to take every declaration, like a
/// hunkless rename, which hid the error behind a whole-file root set), also when
/// the record holds a valid hunk too.
///
/// Mutations: drop the header-error mark on the range error -> both roots, exit 0;
/// drop the range check -> `attempt to add with overflow` in a debug build (the
/// process exits 101, no JSON).
#[test]
fn out_of_range_hunk_header_is_a_parse_error() {
    let dir = tempfile::tempdir().unwrap();
    d8_workspace(dir.path(), &d8_posting());
    let bad = "@@ -1,1 +2147483647,0 @@\n-x\n";
    for diff in [
        format!("{POSTING_PAIR}{bad}"),
        format!("{POSTING_PAIR}{bad}{VALID_19}"),
        format!("{POSTING_PAIR}{VALID_19}{bad}"),
    ] {
        let (doc, code) = digest(dir.path(), &[], Some(&diff));
        let e = the_parse_error(&doc);
        assert_eq!(e["file"], "src/posting.al", "{diff}: {doc}");
        assert!(
            e["detail"]
                .as_str()
                .unwrap()
                .contains("hunk at +2147483647 has an invalid line range"),
            "{diff}: {doc}"
        );
        assert!(roots(&doc).is_empty(), "{diff}: {doc}");
        assert_eq!(code, 2, "{diff}: {doc}");
    }
}

// ---------------------------------------------------------------------------
// #72: a malformed hunk header is a parse error of its file, never whole-file
// roots. Ledger: `.agent/issue-72/ledger.md` (Design, Acceptance matrix).
// ---------------------------------------------------------------------------

/// `--- a/src/posting.al` / `+++ b/src/posting.al`.
const POSTING_PAIR: &str = "--- a/src/posting.al\n+++ b/src/posting.al\n";

/// A body changing line 9 (inside `PostSalesDoc`, lines 3-16): 3 old, 3 new lines.
const LINE9_BODY: &str = "         Header.Get('001');
-        Header.\"Status Posted\" := false;
+        Header.\"Status Posted\" := true;
         Header.Modify();
";

/// A valid hunk adding new line 21 (inside `OnAfterPostSalesDoc`, lines 19-21).
const VALID_19: &str = "@@ -19,2 +19,3 @@
     procedure OnAfterPostSalesDoc(Header: Record \"Sales Header\")
     begin
+        Message('x');
";

/// The malformed header lines of the acceptance (the out-of-range one is in
/// `out_of_range_hunk_header_is_a_parse_error`).
const MALFORMED: [&str; 5] = [
    "@@ garbage @@",
    "@@ -x,y +a,b @@",
    "@@ -8,3 +8,3x @@",
    "@@ -8,3 @@",
    "@@@ -8,3 -8,3 +8,3 @@@",
];

/// A one-line line-9 change of `path` in its own `diff --git` section.
fn git_line9(path: &str) -> String {
    format!(
        "diff --git a/{path} b/{path}\n{}",
        one_line_diff(path, 9, "        Header.\"Status Posted\" := true;")
    )
}

/// The one `diff-parse-error` of `doc` (asserts there is exactly one).
fn the_parse_error(doc: &Value) -> Value {
    let errs: Vec<Value> = diags(doc)
        .into_iter()
        .filter(|d| d["kind"] == "diff-parse-error")
        .collect();
    assert_eq!(errs.len(), 1, "exactly one diff-parse-error: {doc}");
    errs[0].clone()
}

/// Asserts `doc` holds exactly one `diff-parse-error`, naming `file`, whose
/// detail is a malformed-header error.
fn assert_malformed_error_of(doc: &Value, file: &str, ctx: &str) {
    let e = the_parse_error(doc);
    assert_eq!(e["file"], file, "{ctx}: {doc}");
    assert!(
        e["detail"]
            .as_str()
            .unwrap()
            .contains("malformed hunk header"),
        "{ctx}: {doc}"
    );
}

/// #72 acceptance. A malformed hunk header gives one `diff-parse-error` naming
/// its file, and that file gives no roots: alone, and with a valid hunk in the
/// same record before or after it.
///
/// Precondition: the same body under `@@ -8,3 +8,3 @@` gives `["PostSalesDoc"]`
/// and no diagnostic; the valid hunk alone gives `["OnAfterPostSalesDoc"]`; a
/// git section heading after the closing `@@` is valid.
/// Mutations: (a) delete the poisoned-path `continue` -> `OnAfterPostSalesDoc`
/// (mixed) / both routines (alone); (b) ignore a non-matching `@@` line again ->
/// zero errors; (c) treat the heading form as malformed -> precondition red.
#[test]
fn malformed_hunk_header_gives_parse_error_and_no_roots() {
    let dir = tempfile::tempdir().unwrap();
    d8_workspace(dir.path(), &d8_posting());
    let ws = dir.path();

    for good in [
        "@@ -8,3 +8,3 @@",
        "@@ -8,3 +8,3 @@ procedure PostSalesDoc()",
    ] {
        let (doc, code) = digest(
            ws,
            &[],
            Some(&format!("{POSTING_PAIR}{good}\n{LINE9_BODY}")),
        );
        assert_eq!(code, 0, "precondition {good}: {doc}");
        assert_eq!(
            roots(&doc),
            vec!["PostSalesDoc"],
            "precondition {good}: {doc}"
        );
        assert!(diags(&doc).is_empty(), "precondition {good}: {doc}");
    }
    let (doc, code) = digest(ws, &[], Some(&format!("{POSTING_PAIR}{VALID_19}")));
    assert_eq!(code, 0, "precondition: {doc}");
    assert_eq!(
        roots(&doc),
        vec!["OnAfterPostSalesDoc"],
        "precondition: {doc}"
    );

    for header in MALFORMED {
        let bad = format!("{header}\n{LINE9_BODY}");
        for diff in [
            format!("{POSTING_PAIR}{bad}"),
            format!("{POSTING_PAIR}{bad}{VALID_19}"),
            format!("{POSTING_PAIR}{VALID_19}{bad}"),
        ] {
            let (doc, code) = digest(ws, &[], Some(&diff));
            assert_malformed_error_of(&doc, "src/posting.al", &diff);
            assert!(
                roots(&doc).is_empty(),
                "{diff}: no root from the file: {doc}"
            );
            assert_eq!(code, 2, "{diff}: {doc}");
        }
    }
}

/// #72 (code review CR-01). In a new file's section (`--- /dev/null`), only the
/// `+++` line names the file, so a header error after it names that path.
///
/// Precondition: the pair alone (a hunkless added file) roots both routines.
/// Mutation: do not set the section's path from the `+++` record -> the error
/// has no `file`, and the hunkless record roots both routines.
#[test]
fn added_file_header_error_names_its_plus_side() {
    let dir = tempfile::tempdir().unwrap();
    d8_workspace(dir.path(), &d8_posting());
    let ws = dir.path();
    let pair = "--- /dev/null\n+++ b/src/posting.al\n";
    let (doc, code) = digest(ws, &[], Some(pair));
    assert_eq!(code, 0, "precondition: {doc}");
    assert_eq!(
        roots(&doc),
        vec!["OnAfterPostSalesDoc", "PostSalesDoc"],
        "precondition: {doc}"
    );

    let diff = format!("{pair}@@ garbage @@\n{LINE9_BODY}");
    let (doc, code) = digest(ws, &[], Some(&diff));
    assert_malformed_error_of(&doc, "src/posting.al", &diff);
    assert!(roots(&doc).is_empty(), "{doc}");
    assert_eq!(code, 2, "{doc}");
}

/// #72. The error poisons only its own file: posting.al malformed, subscriber.al
/// valid (line 9, inside `HandlePosted`), in both orders.
///
/// Precondition: the subscriber hunk alone gives `["HandlePosted"]`.
/// Mutations: attach the error with no file (or to the next record) -> the
/// `file` assertion; poison the whole diff on any error -> `HandlePosted` missing.
#[test]
fn malformed_hunk_poisons_only_its_own_file() {
    let dir = tempfile::tempdir().unwrap();
    d8_workspace(dir.path(), &d8_posting());
    let ws = dir.path();
    let sub = one_line_diff("src/subscriber.al", 9, "        x");
    let (doc, code) = digest(ws, &[], Some(&sub));
    assert_eq!(code, 0, "precondition: {doc}");
    assert_eq!(roots(&doc), vec!["HandlePosted"], "precondition: {doc}");

    let bad = format!("{POSTING_PAIR}@@ garbage @@\n{LINE9_BODY}");
    for diff in [format!("{bad}{sub}"), format!("{sub}{bad}")] {
        let (doc, code) = digest(ws, &[], Some(&diff));
        assert_malformed_error_of(&doc, "src/posting.al", &diff);
        assert_eq!(roots(&doc), vec!["HandlePosted"], "{diff}: {doc}");
        assert_eq!(code, 0, "{diff}: {doc}");
    }
}

/// #72. A malformed record vetoes EVERY record of its path (plain `diff -u`), by
/// the normalized path: the same spelling in both orders, and a malformed
/// `src/Posting.al` with a healthy `src/posting.al` in both orders.
///
/// Precondition: the good record alone gives `["PostSalesDoc"]`; `src/Posting.al`
/// with a valid hunk alone gives `["PostSalesDoc"]` (matching is case-insensitive).
/// Mutations: veto per record -> `PostSalesDoc`; veto by the raw path ->
/// `PostSalesDoc` in the case-differing cases.
#[test]
fn malformed_record_poisons_every_record_of_its_path() {
    let dir = tempfile::tempdir().unwrap();
    d8_workspace(dir.path(), &d8_posting());
    let ws = dir.path();
    let text = "        Header.\"Status Posted\" := true;";
    let good = one_line_diff("src/posting.al", 9, text);
    for alone in [good.clone(), one_line_diff("src/Posting.al", 9, text)] {
        let (doc, code) = digest(ws, &[], Some(&alone));
        assert_eq!(code, 0, "precondition {alone}: {doc}");
        assert_eq!(
            roots(&doc),
            vec!["PostSalesDoc"],
            "precondition {alone}: {doc}"
        );
    }

    for spelling in ["src/posting.al", "src/Posting.al"] {
        let bad = format!("--- a/{spelling}\n+++ b/{spelling}\n@@ garbage @@\n{LINE9_BODY}");
        for diff in [format!("{bad}{good}"), format!("{good}{bad}")] {
            let (doc, code) = digest(ws, &[], Some(&diff));
            assert_malformed_error_of(&doc, spelling, &diff);
            assert!(roots(&doc).is_empty(), "{diff}: {doc}");
            assert_eq!(code, 2, "{diff}: {doc}");
        }
    }

    // #76 T4: the veto keys by the same normalization, so a `./` spelling and the
    // plain one share it, in both directions and both record orders.
    // Mutation: normalize the poison set with the old function -> `PostSalesDoc`
    // when the malformed record is `./src/posting.al` and the healthy one is not.
    let dotted = one_line_diff("./src/posting.al", 9, text);
    let (doc, code) = digest(ws, &[], Some(&dotted));
    assert_eq!(code, 0, "precondition {dotted}: {doc}");
    assert_eq!(
        roots(&doc),
        vec!["PostSalesDoc"],
        "precondition {dotted}: {doc}"
    );
    for (bad_spelling, healthy) in [
        ("./src/posting.al", good.clone()),
        ("src/posting.al", dotted.clone()),
    ] {
        let bad =
            format!("--- a/{bad_spelling}\n+++ b/{bad_spelling}\n@@ garbage @@\n{LINE9_BODY}");
        for diff in [format!("{bad}{healthy}"), format!("{healthy}{bad}")] {
            let (doc, code) = digest(ws, &[], Some(&diff));
            assert_malformed_error_of(&doc, bad_spelling, &diff);
            assert!(roots(&doc).is_empty(), "{diff}: {doc}");
            assert_eq!(diag_kinds(&doc), vec!["diff-parse-error"], "{diff}: {doc}");
            assert_eq!(code, 2, "{diff}: {doc}");
        }
    }
}

/// #72 (astra R2-A01). A git section whose header error comes before its `+++`
/// (so the section emits no record) still vetoes its path, in both section
/// orders.
///
/// Precondition: the healthy section alone gives `["PostSalesDoc"]`.
/// Mutation: resolve pending errors only from records (no section destination)
/// -> the error has no `file` and `PostSalesDoc` is rooted.
#[test]
fn git_section_error_before_plus_header_vetoes_its_path() {
    let dir = tempfile::tempdir().unwrap();
    d8_workspace(dir.path(), &d8_posting());
    let ws = dir.path();
    let healthy = git_line9("src/posting.al");
    let (doc, code) = digest(ws, &[], Some(&healthy));
    assert_eq!(code, 0, "precondition: {doc}");
    assert_eq!(roots(&doc), vec!["PostSalesDoc"], "precondition: {doc}");

    let bad = "diff --git a/src/posting.al b/src/posting.al
--- a/src/posting.al
@@ garbage @@
+++ b/src/posting.al
";
    for diff in [format!("{bad}{healthy}"), format!("{healthy}{bad}")] {
        let (doc, code) = digest(ws, &[], Some(&diff));
        assert_malformed_error_of(&doc, "src/posting.al", &diff);
        assert!(roots(&doc).is_empty(), "{diff}: {doc}");
        assert_eq!(code, 2, "{diff}: {doc}");
    }
}

/// #72 (astra R3-A02). The `diff --git` line's b-side path names the file of a
/// header error that comes before any `---`/`+++`/rename line, and that is the
/// path the veto uses: same names, distinct names (`a/src/old.al
/// b/src/posting.al`), and a quoted a-name holding a space before an unquoted
/// b-name, each with a healthy `src/posting.al` section in both orders.
///
/// Precondition: the healthy section alone gives `["PostSalesDoc"]`.
/// Mutations: delete the `git_header_dest` call at `diff --git` -> no `file`,
/// `PostSalesDoc` rooted; take the a-side name -> the error names `src/old.al`,
/// `PostSalesDoc` rooted; drop the quoted a-token scan -> the quoted case has
/// no `file`, `PostSalesDoc` rooted.
#[test]
fn git_header_names_the_file_of_an_immediate_header_error() {
    let dir = tempfile::tempdir().unwrap();
    d8_workspace(dir.path(), &d8_posting());
    let ws = dir.path();
    let healthy = git_line9("src/posting.al");
    let (doc, code) = digest(ws, &[], Some(&healthy));
    assert_eq!(code, 0, "precondition: {doc}");
    assert_eq!(roots(&doc), vec!["PostSalesDoc"], "precondition: {doc}");

    for git in [
        "diff --git a/src/posting.al b/src/posting.al",
        "diff --git a/src/old.al b/src/posting.al",
        // astra FR1-A01: a quoted a-token with a space, unquoted b-token.
        "diff --git \"a/src/old\\303\\251 name.al\" b/src/posting.al",
    ] {
        let bad = format!("{git}\n@@ garbage @@\n{LINE9_BODY}");
        for diff in [format!("{bad}{healthy}"), format!("{healthy}{bad}")] {
            let (doc, code) = digest(ws, &[], Some(&diff));
            assert_malformed_error_of(&doc, "src/posting.al", &diff);
            assert!(roots(&doc).is_empty(), "{diff}: {doc}");
            assert_eq!(code, 2, "{diff}: {doc}");
        }
    }
}

/// #72 (astra R3-A01). Git quotes a non-ASCII name with octal escapes of its
/// UTF-8 BYTES (`"b/src/\303\251.al"` is `src/é.al`). One decoder serves every
/// path spelling, so an escaped and a literal section of one file share the
/// veto, in both spellings and both orders.
///
/// Precondition: the healthy escaped section alone gives `["PostSalesDoc"]`
/// (red at base: each escape decoded as its own char gives `src/Ã©.al`,
/// `diff-file-unmatched`, exit 2); the healthy literal section alone gives
/// `["PostSalesDoc"]`.
/// Mutation: decode each octal escape as its own char again -> the escaped
/// section is unmatched, the error names `src/Ã©.al` and the literal healthy
/// section is rooted.
#[test]
fn escaped_and_literal_spellings_of_one_file_share_the_veto() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path();
    let src = corpus("ws-d8-commit-in-tx");
    write(
        &ws.join("app.json"),
        &std::fs::read_to_string(src.join("app.json")).unwrap(),
    );
    write(
        &ws.join("src/subscriber.al"),
        &std::fs::read_to_string(src.join("src/subscriber.al"))
            .unwrap()
            .replace('\r', ""),
    );
    write(&ws.join("src/\u{e9}.al"), &d8_posting());

    let escaped = "\"a/src/\\303\\251.al\" \"b/src/\\303\\251.al\"";
    let esc_pair = "--- \"a/src/\\303\\251.al\"\n+++ \"b/src/\\303\\251.al\"\n";
    let literal = "a/src/\u{e9}.al b/src/\u{e9}.al";
    let lit_pair = "--- a/src/\u{e9}.al\n+++ b/src/\u{e9}.al\n";
    let hunk = "@@ -9 +9 @@\n-x\n+y\n";
    let healthy_esc = format!("diff --git {escaped}\n{esc_pair}{hunk}");
    let healthy_lit = format!("diff --git {literal}\n{lit_pair}{hunk}");
    let bad_esc = format!("diff --git {escaped}\n{esc_pair}@@ garbage @@\n{LINE9_BODY}");
    let bad_lit = format!("diff --git {literal}\n{lit_pair}@@ garbage @@\n{LINE9_BODY}");

    for alone in [&healthy_esc, &healthy_lit] {
        let (doc, code) = digest(ws, &[], Some(alone));
        assert!(diags(&doc).is_empty(), "precondition {alone}: {doc}");
        assert_eq!(
            roots(&doc),
            vec!["PostSalesDoc"],
            "precondition {alone}: {doc}"
        );
        assert_eq!(code, 0, "precondition {alone}: {doc}");
    }

    for diff in [
        format!("{bad_esc}{healthy_lit}"),
        format!("{healthy_lit}{bad_esc}"),
        format!("{bad_lit}{healthy_esc}"),
        format!("{healthy_esc}{bad_lit}"),
    ] {
        let (doc, code) = digest(ws, &[], Some(&diff));
        assert_malformed_error_of(&doc, "src/\u{e9}.al", &diff);
        assert!(roots(&doc).is_empty(), "{diff}: {doc}");
        assert_eq!(code, 2, "{diff}: {doc}");
    }
}

/// The P14 input: a git section whose rejected hunk's body holds a `---`/`+++`
/// pair for `src/subscriber.al` and a valid header after it.
const P14: &str = "diff --git a/src/posting.al b/src/posting.al
--- a/src/posting.al
+++ b/src/posting.al
@@ garbage @@
--- a/src/subscriber.al
+++ b/src/subscriber.al
@@ -9,1 +9,1 @@
-x
+y
";

/// #72 (astra R1-A02). In a git section, the body of a rejected hunk has no
/// trustworthy length, so nothing up to the next `diff --git` line is read: its
/// `---`/`+++` lines open no file and its later hunks attach to none.
///
/// Precondition: the same lines after a VALID header with matching counts read
/// `--- …`/`+++ …` as body (#71), so the later hunk attaches to posting.al.
/// Mutation: drop the skip-until-`diff --git` state -> `HandlePosted` root.
#[test]
fn rejected_hunk_body_never_opens_a_file() {
    let dir = tempfile::tempdir().unwrap();
    d8_workspace(dir.path(), &d8_posting());
    let ws = dir.path();
    let valid = P14.replace("@@ garbage @@", "@@ -9,1 +9,1 @@");
    let (doc, code) = digest(ws, &[], Some(&valid));
    assert_eq!(code, 0, "precondition: {doc}");
    assert_eq!(roots(&doc), vec!["PostSalesDoc"], "precondition: {doc}");
    assert!(diags(&doc).is_empty(), "precondition: {doc}");

    let (doc, code) = digest(ws, &[], Some(P14));
    assert_malformed_error_of(&doc, "src/posting.al", P14);
    assert!(roots(&doc).is_empty(), "{doc}");
    assert_eq!(code, 2, "{doc}");
}

/// #72 (astra R2-A02). The skip state ends at the next `diff --git` line: P14
/// followed by a real subscriber.al section gives exactly `["HandlePosted"]` and
/// one error naming posting.al.
///
/// Precondition: the subscriber section alone gives `["HandlePosted"]`.
/// Mutation: never clear the skip state -> no roots, exit 2.
#[test]
fn rejected_body_skip_resumes_at_next_git_section() {
    let dir = tempfile::tempdir().unwrap();
    d8_workspace(dir.path(), &d8_posting());
    let ws = dir.path();
    let sub = git_line9("src/subscriber.al");
    let (doc, code) = digest(ws, &[], Some(&sub));
    assert_eq!(code, 0, "precondition: {doc}");
    assert_eq!(roots(&doc), vec!["HandlePosted"], "precondition: {doc}");

    let diff = format!("{P14}{sub}");
    let (doc, code) = digest(ws, &[], Some(&diff));
    assert_malformed_error_of(&doc, "src/posting.al", &diff);
    assert_eq!(roots(&doc), vec!["HandlePosted"], "{doc}");
    assert_eq!(code, 0, "{doc}");
}

/// #72 (flash R2-F01, plain `diff -u` only). A pending header error stays with
/// its file: a `---` line with pending errors closes the section, so the error
/// never moves into the next file's record.
///
/// Precondition: the subscriber pair alone gives `["HandlePosted"]`.
/// Mutation: do not close the section at a `---` with pending errors -> the error
/// names subscriber.al and `HandlePosted` is vetoed.
#[test]
fn plain_section_error_stays_with_its_file() {
    let dir = tempfile::tempdir().unwrap();
    d8_workspace(dir.path(), &d8_posting());
    let ws = dir.path();
    let sub = one_line_diff("src/subscriber.al", 9, "        x");
    let (doc, code) = digest(ws, &[], Some(&sub));
    assert_eq!(code, 0, "precondition: {doc}");
    assert_eq!(roots(&doc), vec!["HandlePosted"], "precondition: {doc}");

    let diff = format!("--- a/src/posting.al\n@@ garbage @@\n{sub}");
    let (doc, code) = digest(ws, &[], Some(&diff));
    assert_malformed_error_of(&doc, "src/posting.al", &diff);
    assert_eq!(roots(&doc), vec!["HandlePosted"], "{doc}");
    assert_eq!(code, 0, "{doc}");
}

/// #72 (astra R1-A03). A malformed header in a rename section with no `---`/`+++`
/// pair names the rename target and gives no roots (it used to take the whole
/// file, as a clean rename does).
///
/// Precondition: the same rename without the `@@` line gives both roots.
/// Mutation: resolve pending errors without the rename record / `rename to`
/// destination -> no `file`, both roots. Only the second case discriminates:
/// in the first, the `diff --git` line already names the target. In the
/// second, git writes the names unquoted, with spaces and unequal, so the
/// `diff --git` line cannot be split and only `rename to` names the file.
#[test]
fn malformed_header_in_a_rename_section_gives_no_roots() {
    let dir = tempfile::tempdir().unwrap();
    d8_workspace(dir.path(), &d8_posting());
    let ws = dir.path();
    for old in ["src/old.al", "src/old name.al"] {
        let rename = format!(
            "diff --git a/{old} b/src/posting.al
similarity index 100%
rename from {old}
rename to src/posting.al
"
        );
        let (doc, code) = digest(ws, &[], Some(&rename));
        assert_eq!(code, 0, "precondition: {doc}");
        assert_eq!(
            roots(&doc),
            vec!["OnAfterPostSalesDoc", "PostSalesDoc"],
            "precondition: {doc}"
        );

        let diff = format!("{rename}@@ garbage @@\n");
        let (doc, code) = digest(ws, &[], Some(&diff));
        assert_malformed_error_of(&doc, "src/posting.al", &diff);
        assert!(roots(&doc).is_empty(), "{doc}");
        assert_eq!(code, 2, "{doc}");
    }
}

/// #72. An `@@` line before any file section (a preamble, e.g. a `format-patch`
/// commit message) is not an error: there is no file it could belong to.
/// Regression guard (green before the fix too).
///
/// Mutation: report sectionless `@@` lines -> one `diff-parse-error`.
#[test]
fn preamble_hunk_header_is_not_an_error() {
    let dir = tempfile::tempdir().unwrap();
    d8_workspace(dir.path(), &d8_posting());
    let diff = format!(
        "@@ garbage @@\n{}",
        one_line_diff(
            "src/posting.al",
            9,
            "        Header.\"Status Posted\" := true;"
        )
    );
    let (doc, code) = digest(dir.path(), &[], Some(&diff));
    assert!(diags(&doc).is_empty(), "{doc}");
    assert_eq!(roots(&doc), vec!["PostSalesDoc"], "{doc}");
    assert_eq!(code, 0, "{doc}");
}

// ---------------------------------------------------------------------------
// A2a, A2b
// ---------------------------------------------------------------------------

/// A2a. A file whose routines have no indexed operation or call site is still
/// matched, by `--file` and by `--diff`.
///
/// Precondition: the snapshot holds no operation and no call site for `Add`.
/// Mutation: the old evidence index -> `file-unmatched`, exit 2.
#[test]
fn file_with_only_opless_routines_is_matched() {
    let dir = tempfile::tempdir().unwrap();
    write(
        &dir.path().join("app.json"),
        r#"{"id":"7a1e0000-0000-0000-0000-000000000073","name":"Issue71Pure","publisher":"probe","version":"1.0.0.0","platform":"1.0.0.0","application":"1.0.0.0","idRanges":[{"from":50300,"to":50399}],"runtime":"14.0"}"#,
    );
    let pure = "codeunit 50300 PureCu\n{\n    procedure Add(A: Integer; B: Integer): Integer\n    begin\n        exit(A + B);\n    end;\n}\n";
    write(&dir.path().join("src/Pure.al"), pure);

    let inputs =
        al_sem::program::inputs::WorkspaceInputs::read(dir.path(), &crate::fingerprint_needs());
    let model = assemble_and_resolve_workspace_program(
        &inputs,
        false,
        al_sem::program::model::workspace::AssemblyNeeds::BASE,
    )
    .unwrap();
    let snap = compose_snapshot(&model);
    assert!(
        snap.operation_index.is_empty() && snap.callsite_index.is_empty(),
        "precondition: no evidence at all"
    );

    let (doc, code) = digest(dir.path(), &["--file", "src/Pure.al"], None);
    assert_eq!(code, 0, "{doc}");
    assert_eq!(roots(&doc), vec!["Add"], "{doc}");
    assert!(diags(&doc).is_empty(), "{doc}");

    let (doc, code) = digest(
        dir.path(),
        &[],
        Some(&one_line_diff("src/Pure.al", 5, "        exit(A + B);")),
    );
    assert_eq!(code, 0, "{doc}");
    assert_eq!(roots(&doc), vec!["Add"], "{doc}");
    assert!(
        !diag_kinds(&doc).contains(&"diff-file-unmatched".to_string()),
        "{doc}"
    );
}

/// A2b. `--file` returns every modelled routine of the file: the Shapes file
/// declares 12 routines with 11 distinct ids (the two `Dup` arms share one).
///
/// Mutation: the old evidence index -> `OnPub` and `Dup` are missing.
#[test]
fn file_digest_returns_every_routine_of_the_file() {
    let decls = SHAPES
        .lines()
        .filter(|l| {
            let t = l.trim_start();
            t.starts_with("procedure ")
                || t.starts_with("local procedure ")
                || t.starts_with("trigger ")
        })
        .count();
    assert_eq!(decls, 12, "precondition: 12 declarations");

    let dir = tempfile::tempdir().unwrap();
    shapes_workspace(dir.path(), SHAPES);
    let (doc, code) = digest(dir.path(), &["--file", "src/Shapes.al"], None);
    assert_eq!(code, 0, "{doc}");
    assert_eq!(
        roots(&doc),
        vec![
            "Dup",
            "OnAction",
            "OnAfterGetRecord",
            "OnInsert",
            "OnPub",
            "OnRun",
            "OnValidate",
            "OnValidate",
            "Split",
            "Split",
            "Sub"
        ],
        "{doc}"
    );
    let ids: std::collections::BTreeSet<String> = entries(&doc)
        .iter()
        .map(|e| e["routine"]["stableId"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids.len(), 11, "{doc}");
    assert!(diags(&doc).is_empty(), "{doc}");
}

// ---------------------------------------------------------------------------
// A2d: declaration-only procedures
// ---------------------------------------------------------------------------

const DECL_GUID: &str = "7a1e0000-0000-0000-0000-000000000074";

fn decl_only_workspace(dir: &Path) {
    write(
        &dir.join("app.json"),
        &format!(
            r#"{{"id":"{DECL_GUID}","name":"Issue71Decl","publisher":"probe","version":"1.0.0.0","platform":"1.0.0.0","application":"1.0.0.0","idRanges":[{{"from":50500,"to":50599}}],"runtime":"14.0"}}"#
        ),
    );
    write(
        &dir.join("src/IFoo.Interface.al"),
        "interface IFoo\n{\n    procedure Bar();\n    procedure Baz(X: Integer);\n}\n",
    );
    write(
        &dir.join("src/IQux.Interface.al"),
        "interface IQux\n{\n    procedure Bar();\n}\n",
    );
    write(
        &dir.join("src/Add.ControlAddIn.al"),
        "controladdin MyAddIn\n{\n    procedure Init();\n}\n",
    );
    write(
        &dir.join("src/IEmpty.Interface.al"),
        "interface IEmpty\n{\n}\n",
    );
    write(
        &dir.join("src/Cu.Codeunit.al"),
        "codeunit 50500 DeclCu\n{\n    procedure Run()\n    begin\n        Message('x');\n    end;\n}\n",
    );
}

/// The id the design gives a declaration-only procedure without parameters or
/// return value (#83): the declaring object's own unique id
/// `<guid>:<Kind>:<object_key(None, logical name)>` and the signature hash, with
/// no member. `object` is the LOGICAL name.
fn decl_only_id(kind: &str, object: &str, procedure: &str) -> String {
    to_stable_routine_id_from_parts(
        &to_stable_object_id(&format!("{DECL_GUID}/{kind}/{}", object_key(None, object))),
        &normalized_signature_hash(procedure, &[], None),
        None,
        false,
    )
}

/// A2d. A hunk inside an Interface/ControlAddIn procedure makes it a changed
/// root: a declaration-only entry with no effects, counted once, with no
/// `DIAG-digest-*` diagnostic.
///
/// Mutations: (i) leave `declaration_only_routines` out of the span index ->
/// (a)-(d) fail; (ii) fold the object name in as the member again (the pre-#83
/// derivation) -> (a)'s and (c)'s ids fail; (ii-b) mint the object segment as
/// `0` again -> (a)'s shape and (c)'s distinct ids fail; (iii) derive the id from
/// the procedure name alone -> (a)'s stableId
/// fails; (iv) route declaration-only roots through the identity/coverage
/// lookups -> (a) loses its entry or counts it twice with a `DIAG-digest-*`.
#[test]
fn declaration_only_procedures_are_roots() {
    let dir = tempfile::tempdir().unwrap();
    decl_only_workspace(dir.path());
    let ws = dir.path();

    // (a) the `Bar` line of IFoo.
    let (doc, code) = digest(
        ws,
        &[],
        Some(&one_line_diff(
            "src/IFoo.Interface.al",
            3,
            "    procedure Bar();",
        )),
    );
    assert_eq!(code, 0, "(a) {doc}");
    let es = entries(&doc);
    assert_eq!(es.len(), 1, "(a) {doc}");
    let e = &es[0];
    assert_eq!(e["routine"]["display"], "Bar");
    assert_eq!(e["routine"]["declarationOnly"], true);
    assert_eq!(
        anchor(e),
        ("ws:src/IFoo.Interface.al".to_string(), 3, 4),
        "(a) {doc}"
    );
    let id = e["routine"]["stableId"].as_str().unwrap();
    assert!(
        id.starts_with(&format!("{DECL_GUID}:Interface:@ifoo#"))
            && id.len() == format!("{DECL_GUID}:Interface:@ifoo#").len() + 64
            && id[id.len() - 64..]
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "(a) {id}"
    );
    assert_eq!(id, decl_only_id("Interface", "IFoo", "Bar"), "(a)");
    // #78: the owner is the declaring object.
    assert_eq!(e["routine"]["objectDisplay"], "Interface IFoo", "(a) {doc}");
    assert_eq!(e["effects"], Value::Array(Vec::new()));
    assert_eq!(e["coverage"]["status"], "unknown");
    assert_eq!(
        e["coverage"]["reasons"],
        serde_json::json!(["declaration-only"])
    );
    assert_eq!(doc["payload"]["summary"]["rootsRequested"], 1, "(a) {doc}");
    assert_eq!(doc["payload"]["summary"]["rootsResolved"], 1, "(a) {doc}");
    assert!(
        !doc["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"].as_str().unwrap_or("").starts_with("DIAG-digest-")),
        "(a) {doc}"
    );
    assert!(diags(&doc).is_empty(), "(a) {doc}");
    // (f) the additive keys shipped in digest 1.5.0.
    assert_eq!(doc["schemaVersion"], "2.6.0");

    // (b) `--file` on IFoo: both methods.
    let (doc, code) = digest(ws, &["--file", "src/IFoo.Interface.al"], None);
    assert_eq!(code, 0, "(b) {doc}");
    assert_eq!(roots(&doc), vec!["Bar", "Baz"], "(b) {doc}");
    for e in entries(&doc) {
        assert_eq!(e["routine"]["objectDisplay"], "Interface IFoo", "(b) {doc}");
    }
    assert_eq!(doc["payload"]["summary"]["rootsRequested"], 2, "(b) {doc}");
    assert_eq!(doc["payload"]["summary"]["rootsResolved"], 2, "(b) {doc}");
    assert!(diags(&doc).is_empty(), "(b) {doc}");

    // (c) the same `Bar` in IFoo and IQux: two roots with distinct ids.
    let both = format!(
        "{}{}",
        one_line_diff("src/IFoo.Interface.al", 3, "    procedure Bar();"),
        one_line_diff("src/IQux.Interface.al", 3, "    procedure Bar();")
    );
    let (doc, code) = digest(ws, &[], Some(&both));
    assert_eq!(code, 0, "(c) {doc}");
    let mut got: Vec<(String, String)> = entries(&doc)
        .iter()
        .map(|e| {
            (
                anchor(e).0,
                e["routine"]["stableId"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    got.sort();
    assert_eq!(
        got,
        vec![
            (
                "ws:src/IFoo.Interface.al".to_string(),
                decl_only_id("Interface", "IFoo", "Bar")
            ),
            (
                "ws:src/IQux.Interface.al".to_string(),
                decl_only_id("Interface", "IQux", "Bar")
            ),
        ],
        "(c) {doc}"
    );
    assert_ne!(got[0].1, got[1].1);
    // #78: each interface's entry names its own owner (since #83 the two also
    // have distinct object ids).
    let mut owners: Vec<(String, String)> = entries(&doc)
        .iter()
        .map(|e| {
            (
                anchor(e).0,
                e["routine"]["objectDisplay"]
                    .as_str()
                    .unwrap_or("<missing>")
                    .to_string(),
            )
        })
        .collect();
    owners.sort();
    assert_eq!(
        owners,
        vec![
            (
                "ws:src/IFoo.Interface.al".to_string(),
                "Interface IFoo".to_string()
            ),
            (
                "ws:src/IQux.Interface.al".to_string(),
                "Interface IQux".to_string()
            ),
        ],
        "(c) {doc}"
    );

    // (d) the controladdin method.
    let (doc, code) = digest(
        ws,
        &[],
        Some(&one_line_diff(
            "src/Add.ControlAddIn.al",
            3,
            "    procedure Init();",
        )),
    );
    assert_eq!(code, 0, "(d) {doc}");
    let e = entry(&doc, "Init");
    assert_eq!(e["routine"]["declarationOnly"], true, "(d) {doc}");
    assert_eq!(
        e["routine"]["stableId"],
        decl_only_id("ControlAddIn", "MyAddIn", "Init"),
        "(d)"
    );
    assert_eq!(
        e["routine"]["objectDisplay"], "ControlAddIn MyAddIn",
        "(d) {doc}"
    );

    // (e) an interface with no procedures declares no routine.
    let (doc, code) = digest(ws, &["--file", "src/IEmpty.Interface.al"], None);
    assert_eq!(code, 2, "(e) {doc}");
    assert_eq!(diag_kinds(&doc), vec!["file-unmatched"], "(e) {doc}");
}

// ---------------------------------------------------------------------------
// A4: entry anchors
// ---------------------------------------------------------------------------

/// A4. Every entry is anchored at its declaration (digest and prove), with the
/// ORIGINAL unit spelling and UTF-8 byte columns.
///
/// Mutations: (a)/(e) restore the root-slot / op / call-site fallback -> no
/// anchor for `OnAfterPostSalesDoc`, line 47 for `Persist`; (b) build the anchor
/// from the normalized lookup key -> a lowercased / `ws:`-less file; (d) convert
/// the column to UTF-16 -> 10.
#[test]
fn entry_anchor_is_the_declaration() {
    // (a) a publisher that today gets no anchor, and an op-fallback anchor.
    let (doc, code) = digest(
        &corpus("ws-d8-commit-in-tx"),
        &["--routine", "OnAfterPostSalesDoc"],
        None,
    );
    assert_eq!(code, 0, "{doc}");
    assert_eq!(
        anchor(entry(&doc, "OnAfterPostSalesDoc")),
        ("ws:src/posting.al".to_string(), 19, 4)
    );
    let d34 = std::fs::read_to_string(corpus("ws-d34").join("src/Codeunit.al"))
        .unwrap()
        .replace('\r', "");
    assert_eq!(line(&d34, 46), "    local procedure Persist(_n: Integer)");
    let (doc, code) = digest(&corpus("ws-d34"), &["--routine", "Persist"], None);
    assert_eq!(code, 0, "{doc}");
    assert_eq!(
        anchor(entry(&doc, "Persist")),
        ("ws:src/Codeunit.al".to_string(), 46, 4)
    );

    // (b) the original unit spelling; (d) a UTF-8 byte column.
    let dir = tempfile::tempdir().unwrap();
    write(
        &dir.path().join("app.json"),
        r#"{"id":"7a1e0000-0000-0000-0000-000000000075","name":"Issue71Anchor","publisher":"probe","version":"1.0.0.0","platform":"1.0.0.0","application":"1.0.0.0","idRanges":[{"from":50600,"to":50699}],"runtime":"14.0"}"#,
    );
    let mixed = "codeunit 50600 MixedCu\n{\n    procedure X()\n    begin\n    end;\n\n    /*\u{e9}*/ procedure Y()\n    begin\n    end;\n}\n";
    assert_eq!(line(mixed, 7).find("procedure"), Some(11), "byte column");
    assert_eq!(
        line(mixed, 7)[..11].encode_utf16().count(),
        10,
        "the UTF-16 column differs"
    );
    write(&dir.path().join("src/MixedCase.Codeunit.al"), mixed);
    let (doc, code) = digest(dir.path(), &["--file", "src/MixedCase.Codeunit.al"], None);
    assert_eq!(code, 0, "{doc}");
    assert_eq!(
        anchor(entry(&doc, "X")),
        ("ws:src/MixedCase.Codeunit.al".to_string(), 3, 4),
        "(b)"
    );
    assert_eq!(
        anchor(entry(&doc, "Y")),
        ("ws:src/MixedCase.Codeunit.al".to_string(), 7, 11),
        "(d)"
    );

    // (e) prove reads the same anchor (1-based since prove schema 2.0.0).
    let prove = run_prove_pipeline(
        &al_sem::program::inputs::WorkspaceInputs::read(
            &corpus("ws-d34"),
            &crate::fingerprint_needs(),
        ),
        "Persist",
        "may-commit",
        VERSION_OVERRIDE,
        true,
        true, // single-app, as before #160 step 9
    )
    .expect("prove runs");
    let p: Value = serde_json::from_str(&prove.json_text).unwrap();
    let version = al_sem::engine::l5::prove::PROVE_SCHEMA_VERSION;
    assert_eq!(p["schemaVersion"], version);
    let a = &p["payload"]["routine"]["anchor"];
    assert_eq!(
        (
            a["file"].as_str().unwrap(),
            a["line"].as_i64(),
            a["column"].as_i64()
        ),
        ("ws:src/Codeunit.al", Some(46), Some(4)),
        "{p}"
    );
}

/// bc-dev-mcp's join (`src/core/risk.ts:99-110` and `:158-169` at `715e0b9`): an
/// entry joins a subject when the display matches, the anchor file minus `ws:`
/// equals the subject file (case-insensitive), and the anchor line lies in the
/// subject's 1-based `[start, end]`. Since digest schema 2.0.0 the anchor line is
/// 1-based itself; the transcription at `715e0b9` added 1 to a 0-based line, and
/// bc-dev-mcp must drop that `+ 1` together with this change.
fn joins(e: &Value, name: &str, file: &str, start: i64, end: i64) -> bool {
    let (afile, aline, _) = anchor(e);
    e["routine"]["display"] == name
        && afile.trim_start_matches("ws:").to_lowercase() == file.to_lowercase()
        && (start..=end).contains(&aline)
}

/// A4(c). A multi-declaration id is anchored at its LAST TOUCHED declaration and
/// lists every declaration in `routine.anchors`.
///
/// `Dup`'s arms are 1-based lines 20-23 and 25-28 (anchor lines 20 and 25).
/// Mutations: (i) first declaration regardless of touch -> (c1), (c3), (c4)
/// fail; (ii) last declaration regardless of touch -> (c2) fails; (iii) first
/// TOUCHED declaration -> (c3), (c4) fail; (iv) drop `routine.anchors` -> the
/// `anchors` assertions fail.
#[test]
fn duplicate_id_anchor_follows_the_changed_arm() {
    let dir = tempfile::tempdir().unwrap();
    shapes_workspace(dir.path(), SHAPES);
    let ws = dir.path();
    assert_eq!(line(SHAPES, 20), "    procedure Dup(): Integer");
    assert_eq!(line(SHAPES, 25), "    procedure Dup(): Integer");

    // Precondition: the two arms are ONE id (one selector candidate, one entry).
    let (doc, code) = digest(ws, &["--routine", "Dup"], None);
    assert_eq!(code, 0, "{doc}");
    assert!(diags(&doc).is_empty(), "{doc}");
    let routine_doc = doc;

    let dup_lines = |doc: &Value| -> (i64, Vec<i64>) {
        let e = entry(doc, "Dup");
        let anchors = e["routine"]["anchors"]
            .as_array()
            .map(|a| a.iter().map(|x| x["line"].as_i64().unwrap()).collect())
            .unwrap_or_default();
        (anchor(e).1, anchors)
    };
    let arm_a = ("src/Shapes.al", 20, 23);
    let arm_b = ("src/Shapes.al", 25, 28);
    let join = |doc: &Value| {
        let e = entry(doc, "Dup");
        (
            joins(e, "Dup", arm_a.0, arm_a.1, arm_a.2),
            joins(e, "Dup", arm_b.0, arm_b.1, arm_b.2),
        )
    };

    // (c1) the second arm only.
    let (c1, _) = digest(
        ws,
        &[],
        Some(&one_line_diff("src/Shapes.al", 26, "    begin")),
    );
    assert_eq!(dup_lines(&c1), (25, vec![20, 25]), "(c1) {c1}");
    assert_eq!(join(&c1), (false, true), "(c1) joins arm B only");

    // (c2) the first arm only.
    let (c2, _) = digest(
        ws,
        &[],
        Some(&one_line_diff("src/Shapes.al", 21, "    begin")),
    );
    assert_eq!(dup_lines(&c2), (20, vec![20, 25]), "(c2) {c2}");
    assert_eq!(join(&c2), (true, false), "(c2) joins arm A only");

    // (c3) both arms in one diff.
    let both = "--- a/src/Shapes.al
+++ b/src/Shapes.al
@@ -21,1 +21,1 @@
-    begin
+    begin
@@ -26,1 +26,1 @@
-    begin
+    begin
";
    let (c3, _) = digest(ws, &[], Some(both));
    assert_eq!(dup_lines(&c3), (25, vec![20, 25]), "(c3) {c3}");

    // (c4) `--file` and `--routine`: every declaration is touched -> the last.
    let (c4, _) = digest(ws, &["--file", "src/Shapes.al"], None);
    assert_eq!(dup_lines(&c4), (25, vec![20, 25]), "(c4) {c4}");
    assert_eq!(
        join(&c4),
        (false, true),
        "(c4) the stated limit: a reader that ignores `anchors` joins arm B only"
    );
    assert_eq!(dup_lines(&routine_doc).0, 25, "(c4) --routine Dup");
}

/// Plan Task 3: a routine's declaration starts at its first attached attribute;
/// `source_anchor` still starts at the keyword.
#[test]
fn model_routine_declaration_start_includes_attributes() {
    let dir = tempfile::tempdir().unwrap();
    d8_workspace(dir.path(), &d8_posting());
    let inputs =
        al_sem::program::inputs::WorkspaceInputs::read(dir.path(), &crate::fingerprint_needs());
    let model = assemble_and_resolve_workspace_program(
        &inputs,
        false,
        al_sem::program::model::workspace::AssemblyNeeds::BASE,
    )
    .unwrap();
    let r = |name: &str| {
        model
            .workspace
            .routines
            .iter()
            .find(|r| r.name == name)
            .unwrap()
    };
    // 0-based: `[IntegrationEvent]` row 17, `procedure OnAfterPostSalesDoc` row 18.
    let p = r("OnAfterPostSalesDoc");
    assert_eq!(
        (p.declaration_start_line, p.source_anchor.start_line),
        (17, 18)
    );
    let q = r("PostSalesDoc");
    assert_eq!(
        (q.declaration_start_line, q.source_anchor.start_line),
        (2, 2)
    );
}

/// #71 attribute starts: (a) an attribute separated from its routine by a
/// COMMENT is claimed by `declaration_start_line` (#80: the lowerer keeps an
/// attribute across a comment, so the declaration starts at the attribute);
/// (b) a multi-line attribute's FIRST line is the declaration start.
#[test]
fn declaration_start_line_claims_separated_and_multi_line_attributes() {
    let dir = tempfile::tempdir().unwrap();
    d8_workspace(dir.path(), &d8_posting());
    write(
        &dir.path().join("src/Attrs.Codeunit.al"),
        "codeunit 50120 AttrsCu\n{\n    [IntegrationEvent(false, false)]\n    // note\n    procedure Commented()\n    begin\n    end;\n\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::AttrsCu,\n        'Commented', '', false, false)]\n    local procedure MultiLine()\n    begin\n    end;\n}\n",
    );
    let inputs =
        al_sem::program::inputs::WorkspaceInputs::read(dir.path(), &crate::fingerprint_needs());
    let model = assemble_and_resolve_workspace_program(
        &inputs,
        false,
        al_sem::program::model::workspace::AssemblyNeeds::BASE,
    )
    .unwrap();
    let r = |name: &str| {
        model
            .workspace
            .routines
            .iter()
            .find(|r| r.name == name)
            .unwrap_or_else(|| panic!("{name}: no routine"))
    };
    // 0-based: `[IntegrationEvent]` row 2, `// note` row 3, `procedure` row 4.
    let c = r("Commented");
    assert_eq!(
        (c.declaration_start_line, c.source_anchor.start_line),
        (2, 4),
        "#80: the comment-separated attribute is claimed"
    );
    // 0-based: `[EventSubscriber(` row 8, its last line row 9, `procedure` row 10.
    let m = r("MultiLine");
    assert_eq!(
        (m.declaration_start_line, m.source_anchor.start_line),
        (8, 10)
    );
}

/// Review focus 3: touched sets from several inputs are unioned per id.
#[test]
fn mixed_inputs_union_touched_declarations() {
    let dir = tempfile::tempdir().unwrap();
    shapes_workspace(dir.path(), SHAPES);
    let (doc, code) = digest(
        dir.path(),
        &["--routine", "Dup"],
        Some(&one_line_diff("src/Shapes.al", 21, "    begin")),
    );
    assert_eq!(code, 0, "{doc}");
    assert_eq!(anchor(entry(&doc, "Dup")).1, 25, "{doc}");
}

/// Review focus 2: a modified file with headers and no hunk takes every
/// declaration of the file, like a pure rename (unchanged behaviour).
#[test]
fn hunkless_modified_file_takes_every_declaration() {
    let dir = tempfile::tempdir().unwrap();
    d8_workspace(dir.path(), &d8_posting());
    let (doc, code) = digest(
        dir.path(),
        &[],
        Some(
            "diff --git a/src/posting.al b/src/posting.al\nold mode 100644\nnew mode 100755\n--- a/src/posting.al\n+++ b/src/posting.al\n",
        ),
    );
    assert_eq!(code, 0, "{doc}");
    assert_eq!(
        roots(&doc),
        vec!["OnAfterPostSalesDoc", "PostSalesDoc"],
        "{doc}"
    );
}

/// Final panel (astra, R2-07): the object name in a declaration-only id is the
/// LOGICAL name. `interface "I""Foo"` is the interface `I"Foo`; the IR keeps the
/// escaped inner text `I""Foo`, which must be unescaped once. Since #83 the name
/// reaches the id through the object key (`@i%22foo`, not `@i%22%22foo`).
///
/// Mutation: key the object on the raw IR name (drop the unescape in
/// `ir_walk::ir_object_key`) -> the id carries `@i%22%22foo`.
#[test]
fn quoted_interface_name_is_unescaped_in_the_id() {
    let dir = tempfile::tempdir().unwrap();
    decl_only_workspace(dir.path());
    write(
        &dir.path().join("src/IQuoted.Interface.al"),
        "interface \"I\"\"Foo\"\n{\n    procedure Bar();\n}\n",
    );
    let inputs =
        al_sem::program::inputs::WorkspaceInputs::read(dir.path(), &crate::fingerprint_needs());
    let model = assemble_and_resolve_workspace_program(
        &inputs,
        false,
        al_sem::program::model::workspace::AssemblyNeeds::BASE,
    )
    .unwrap();
    let quoted = model
        .workspace
        .objects
        .iter()
        .find(|o| o.name == "I\"Foo")
        .expect("the model holds the logical name (#249)");
    let ids: Vec<&str> = quoted
        .declaration_only_routines
        .iter()
        .map(|d| d.stable_routine_id.as_str())
        .collect();
    let logical = decl_only_id("Interface", "I\"Foo", "Bar");
    assert_ne!(logical, decl_only_id("Interface", "I\"\"Foo", "Bar"));
    assert_eq!(ids, vec![logical.as_str()]);
}

/// Plan Task 4: Interface/ControlAddIn procedures ride on their object row with a
/// stable id built on their object's unique id (#83); they are still not
/// `ModelRoutine`s.
#[test]
fn interface_object_rows_carry_declaration_only_routines() {
    let dir = tempfile::tempdir().unwrap();
    decl_only_workspace(dir.path());
    let inputs =
        al_sem::program::inputs::WorkspaceInputs::read(dir.path(), &crate::fingerprint_needs());
    let model = assemble_and_resolve_workspace_program(
        &inputs,
        false,
        al_sem::program::model::workspace::AssemblyNeeds::BASE,
    )
    .unwrap();
    let obj = |name: &str| {
        model
            .workspace
            .objects
            .iter()
            .find(|o| o.name == name)
            .unwrap_or_else(|| panic!("{name}: no object row"))
    };
    let rows = |name: &str| -> Vec<(String, String, u32, u32)> {
        obj(name)
            .declaration_only_routines
            .iter()
            .map(|d| {
                (
                    d.name.clone(),
                    d.stable_routine_id.clone(),
                    d.source_anchor.start_line,
                    d.declaration_start_line,
                )
            })
            .collect()
    };
    let ifoo = rows("IFoo");
    assert_eq!(ifoo.len(), 2, "{ifoo:?}");
    assert_eq!(
        ifoo[0],
        (
            "Bar".to_string(),
            decl_only_id("Interface", "IFoo", "Bar"),
            2,
            2
        )
    );
    assert_eq!((ifoo[1].0.as_str(), ifoo[1].2), ("Baz", 3));
    assert_ne!(ifoo[1].1, ifoo[0].1);
    // The key property: two interfaces declaring the same `Bar()` get two ids.
    assert_ne!(rows("IFoo")[0].1, rows("IQux")[0].1);
    assert_eq!(
        rows("IQux"),
        vec![(
            "Bar".to_string(),
            decl_only_id("Interface", "IQux", "Bar"),
            2,
            2
        )]
    );
    assert_eq!(
        rows("MyAddIn")[0].1,
        decl_only_id("ControlAddIn", "MyAddIn", "Init")
    );
    assert!(rows("IEmpty").is_empty());
    assert!(rows("DeclCu").is_empty());
    assert!(
        !model.workspace.routines.iter().any(|r| r.name == "Bar"),
        "the Interface skip stays"
    );
}

// ---------------------------------------------------------------------------
// #76: any spelling of a workspace-relative path names the same file.
// Ledger: `.agent/issue-76/ledger.md` (Design, tests T1, T1n, T3, T4).
// ---------------------------------------------------------------------------

/// The sorted stable ids of the digest entries.
fn entry_ids(doc: &Value) -> Vec<String> {
    let mut ids: Vec<String> = entries(doc)
        .iter()
        .map(|e| e["routine"]["stableId"].as_str().unwrap().to_string())
        .collect();
    ids.sort();
    ids
}

/// #76 T1 (acceptance). `--file` with `./`, `.\`, a `.` segment, `\` separators
/// or a doubled `/` gives the same entries as `src/posting.al`: its 2 routines.
///
/// Mutation: drop the `.`-segment skipping -> `./src/posting.al` and
/// `src/./posting.al` give `file-unmatched`, exit 2.
#[test]
fn file_spellings_resolve_to_the_same_routines() {
    let ws = corpus("ws-d8-commit-in-tx");
    let (base, code) = digest(&ws, &["--file", "src/posting.al"], None);
    assert_eq!(code, 0, "precondition: {base}");
    assert_eq!(
        roots(&base),
        vec!["OnAfterPostSalesDoc", "PostSalesDoc"],
        "precondition: the 2 routines of posting.al: {base}"
    );
    let base_ids = entry_ids(&base);
    assert_eq!(base_ids.len(), 2, "precondition: {base}");

    for spelling in [
        "./src/posting.al",
        "src/./posting.al",
        "src\\posting.al",
        ".\\src\\posting.al",
        "src//posting.al",
    ] {
        let (doc, code) = digest(&ws, &["--file", spelling], None);
        assert_eq!(code, 0, "{spelling}: {doc}");
        assert_eq!(entry_ids(&doc), base_ids, "{spelling}: {doc}");
        assert!(diags(&doc).is_empty(), "{spelling}: {doc}");
    }
}

/// #76 T1n (negative controls). A rooted path and a `..` climb still name no
/// workspace file: exit 2, no entries, one `file-unmatched` with the original
/// spelling.
///
/// Mutation: drop the leading empty segment too -> `/src/posting.al` matches.
#[test]
fn rooted_and_climbing_spellings_still_do_not_match() {
    let ws = corpus("ws-d8-commit-in-tx");
    for spelling in ["/src/posting.al", "src/../src/posting.al"] {
        let (doc, code) = digest(&ws, &["--file", spelling], None);
        assert_eq!(code, 2, "{spelling}: {doc}");
        assert!(entries(&doc).is_empty(), "{spelling}: {doc}");
        let d = diags(&doc);
        assert_eq!(d.len(), 1, "{spelling}: {doc}");
        assert_eq!(d[0]["kind"], "file-unmatched", "{spelling}: {doc}");
        assert_eq!(d[0]["file"], spelling, "{spelling}: {doc}");
    }
}

/// #76 T3. A diff whose headers spell the path `./src/posting.al` (as
/// `diff -u --label ./src/posting.al` writes them; plain `diff -u` appends a tab
/// and a timestamp, which the parser cuts off since #111) or `a/./src/posting.al`
/// matches the file by hunk: line 9 roots only `PostSalesDoc`.
///
/// Mutation: bypass `normalize_input` for the diff lookup -> `diff-file-unmatched`.
#[test]
fn diff_path_spellings_match_by_hunk() {
    let ws = corpus("ws-d8-commit-in-tx");
    let text = "        Header.\"Status Posted\" := true;";
    let plain =
        format!("--- ./src/posting.al\n+++ ./src/posting.al\n@@ -9,1 +9,1 @@\n-{text} \n+{text}\n");
    for diff in [plain, one_line_diff("./src/posting.al", 9, text)] {
        let (doc, code) = digest(&ws, &[], Some(&diff));
        assert_eq!(code, 0, "{diff}: {doc}");
        assert_eq!(roots(&doc), vec!["PostSalesDoc"], "{diff}: {doc}");
        assert!(diags(&doc).is_empty(), "{diff}: {doc}");
    }
}

// ---------------------------------------------------------------------------
// #111: plain `diff -u` / `diff -ru` headers (`<path><TAB><timestamp>`)
// ---------------------------------------------------------------------------

/// The hunk of the #111 probe `p-plain.diff` (GNU diffutils 3.12, `diff -u`
/// against an old copy of the d8 `posting.al`): line 10 of the post-change file
/// (`Header.Modify();`, inside `PostSalesDoc`) replaced a comment.
const D8_POSTING_HUNK: &str = "@@ -7,7 +7,7 @@\n     begin\n         Header.Get('001');\n         Header.\"Status Posted\" := true;\n-        // old line\n+        Header.Modify();\n         Line.SetRange(\"Document No.\", Header.\"No.\");\n         Line.ModifyAll(\"Status Posted\", true);\n         OnAfterPostSalesDoc(Header);\n";

/// Asserts the exact #111 change result: exit 0, the changed line roots exactly
/// `PostSalesDoc`, and no diagnostic.
fn assert_posting_change_matched(diff: &str) -> Value {
    let (doc, code) = digest(&corpus("ws-d8-commit-in-tx"), &[], Some(diff));
    assert!(diags(&doc).is_empty(), "{diff}: {doc}");
    assert_eq!(code, 0, "{diff}: {doc}");
    assert!(!entries(&doc).is_empty(), "{diff}: {doc}");
    assert_eq!(roots(&doc), vec!["PostSalesDoc"], "{diff}: {doc}");
    doc
}

/// #111 C1. A plain `diff -u` change: GNU writes each header as
/// `<path><TAB><timestamp>` (probe P1, bytes as captured). The path ends at the
/// TAB, so the file matches: exactly `PostSalesDoc`, and the same document as
/// the timestamp-free (`--label`) form of the same diff.
///
/// Mutation: drop the TAB cut in `extract_path` -> `diff-file-unmatched` on
/// `./src/posting.al<TAB>2026-…`, exit 2.
#[test]
fn plain_diff_u_timestamped_headers_match() {
    let stamped = format!(
        "--- ./old/src/posting.al\t2026-10-21 13:02:30.262374453 +0000\n+++ ./src/posting.al\t2026-10-21 13:02:06.656738697 +0000\n{D8_POSTING_HUNK}"
    );
    let label = format!("--- ./old/src/posting.al\n+++ ./src/posting.al\n{D8_POSTING_HUNK}");
    let doc = assert_posting_change_matched(&stamped);
    assert_eq!(doc, assert_posting_change_matched(&label));
}

/// #111 C2. A plain `diff -u` deletion: `+++ /dev/null<TAB><timestamp>` (probe
/// P3) is a deletion of the `---` path: exit 2, exactly one `diff-file-deleted`
/// on `./src/subscriber.al`, no `diff-file-unmatched`; the same document as the
/// timestamp-free form.
///
/// Mutation: drop the TAB cut -> `diff-file-unmatched` on `/dev/null<TAB>2026-…`.
#[test]
fn plain_diff_u_timestamped_dev_null_is_a_deletion() {
    let ws = corpus("ws-d8-commit-in-tx");
    let body: String = std::fs::read_to_string(ws.join("src/subscriber.al"))
        .unwrap()
        .replace('\r', "")
        .lines()
        .map(|l| format!("-{l}\n"))
        .collect();
    assert_eq!(body.lines().count(), 13, "precondition: 13 deleted lines");
    let stamped = format!(
        "--- ./src/subscriber.al\t2026-10-21 13:02:06.657738682 +0000\n+++ /dev/null\t2026-10-21 10:30:23.114887542 +0000\n@@ -1,13 +0,0 @@\n{body}"
    );
    let label = format!("--- ./src/subscriber.al\n+++ /dev/null\n@@ -1,13 +0,0 @@\n{body}");
    let mut docs = Vec::new();
    for diff in [stamped, label] {
        let (doc, code) = digest(&ws, &[], Some(&diff));
        assert_eq!(
            diags(&doc),
            vec![serde_json::json!({"file": "./src/subscriber.al", "kind": "diff-file-deleted"})],
            "{diff}: {doc}"
        );
        assert_eq!(code, 2, "{diff}: {doc}");
        assert!(entries(&doc).is_empty(), "{diff}: {doc}");
        docs.push(doc);
    }
    assert_eq!(docs[0], docs[1]);
}

/// #111 C3. A `diff -ru` run (probe P5): its `diff -ru <old> <new>` line, the
/// timestamped headers and an `Only in` line. The change matches exactly as in
/// C1 (the `diff -ru` line is ignored); the `Only in` line names a file only the
/// OLD tree has, which is no workspace file, so it is reported as one
/// `diff-file-unmatched` on `<dir>/<name>`, never silently dropped.
///
/// Mutations: drop the TAB cut -> `diff-file-unmatched` on the timestamped path;
/// ignore `Only in` lines again -> no diagnostic.
#[test]
fn plain_diff_ru_timestamped_headers_match() {
    let ru = format!(
        "diff -ru ../old/src/posting.al ./src/posting.al\n--- ../old/src/posting.al\t2026-10-21 13:03:28.701655915 +0000\n+++ ./src/posting.al\t2026-10-21 13:03:28.702477280 +0000\n{D8_POSTING_HUNK}Only in ../old/src: subscriber.al\n"
    );
    let (doc, code) = digest(&corpus("ws-d8-commit-in-tx"), &[], Some(&ru));
    assert_eq!(
        diags(&doc),
        vec![
            serde_json::json!({"file": "../old/src/subscriber.al", "kind": "diff-file-unmatched"})
        ],
        "{ru}: {doc}"
    );
    assert!(!entries(&doc).is_empty(), "{ru}: {doc}");
    assert_eq!(roots(&doc), vec!["PostSalesDoc"], "{ru}: {doc}");
    assert_eq!(code, 0, "{ru}: {doc}");
}

/// The C3 `diff -ru` change plus an `Only in` line on `name` in the new tree, as
/// `diff -ru ../old .` writes it from the workspace root (`Only in ./src: <name>`).
fn ru_with_only_in(name: &str) -> String {
    ru_with_only_in_dir("./src", name)
}

/// [`ru_with_only_in`] with the `Only in` line's folder `dir` (`Only in <dir>: <name>`).
fn ru_with_only_in_dir(dir: &str, name: &str) -> String {
    format!(
        "diff -ru ../old/src/posting.al ./src/posting.al\n--- ../old/src/posting.al\t2026-10-21 13:03:28.701655915 +0000\n+++ ./src/posting.al\t2026-10-21 13:03:28.702477280 +0000\n{D8_POSTING_HUNK}Only in {dir}: {name}\n"
    )
}

/// #111 H-1. An `Only in` path that is a workspace file (a file the new tree
/// added) is a whole-file hit, like a hunkless rename: every routine of
/// `src/subscriber.al` is a root next to the hunk's `PostSalesDoc`, with no
/// diagnostic and exit 0.
///
/// Mutation: send every `Only in` path to `diff-file-unmatched` -> no
/// `HandlePosted` root and one `diff-file-unmatched`.
#[test]
fn only_in_workspace_file_is_a_whole_file_hit() {
    let ru = ru_with_only_in("subscriber.al");
    let (doc, code) = digest(&corpus("ws-d8-commit-in-tx"), &[], Some(&ru));
    assert!(diags(&doc).is_empty(), "{ru}: {doc}");
    assert_eq!(
        roots(&doc),
        vec!["HandlePosted", "PostSalesDoc"],
        "{ru}: {doc}"
    );
    assert_eq!(code, 0, "{ru}: {doc}");
}

/// #111 H-1. An `Only in` path that is no workspace file stays one
/// `diff-file-unmatched` on `<dir>/<name>`; the hunk's root is unchanged.
///
/// Mutation: drop the `Only in` diagnostic on a miss -> no diagnostic.
#[test]
fn only_in_path_outside_the_workspace_stays_unmatched() {
    let ru = ru_with_only_in("missing.al");
    let (doc, code) = digest(&corpus("ws-d8-commit-in-tx"), &[], Some(&ru));
    assert_eq!(
        diags(&doc),
        vec![serde_json::json!({"file": "./src/missing.al", "kind": "diff-file-unmatched"})],
        "{ru}: {doc}"
    );
    assert_eq!(roots(&doc), vec!["PostSalesDoc"], "{ru}: {doc}");
    assert_eq!(code, 0, "{ru}: {doc}");
}

/// #340 A5. A human `--tests` run whose diff resolves `PostSalesDoc` and also
/// names an unmatched file: exit 0, the entry block, then exactly one
/// `changed-roots:` line, then the `--tests` line as the separate last line.
///
/// Mutation: `digest_view` passes `&[]` for the diagnostics -> no
/// `changed-roots:` line.
#[test]
fn human_tests_run_lists_the_unmatched_file_before_the_tests_line() {
    let ru = ru_with_only_in("missing.al");
    let (stdout, stderr, code) = digest_raw_as(
        &corpus("ws-d8-commit-in-tx"),
        &["--tests"],
        Some(&ru),
        "human",
    );
    assert_eq!(code, 0, "{stdout}{stderr}");
    let lines: Vec<&str> = after_header(&stdout)
        .strip_suffix('\n')
        .expect("ends in \\n")
        .split('\n')
        .collect();
    let n = lines.len();
    assert!(n >= 4, "{stdout}");
    // Output validation V2 (§4.7): the first line after the header (§5.2)
    // says what was computed.
    assert!(lines[0].starts_with("computed: "), "{stdout}");
    assert!(
        lines[1].starts_with("--- ") && lines[1].contains("PostSalesDoc"),
        "{stdout}"
    );
    assert_eq!(
        lines[n - 2],
        "changed-roots: diff-file-unmatched ./src/missing.al",
        "{stdout}"
    );
    assert!(
        lines[n - 1].starts_with("tests (static reach): "),
        "{stdout}"
    );
    assert_eq!(
        lines
            .iter()
            .filter(|l| l.starts_with("changed-roots:"))
            .count(),
        1,
        "{stdout}"
    );
    assert!(
        !lines[n - 3].is_empty(),
        "no blank line before the diagnostic: {stdout}"
    );
}

/// #111 C4. GNU C-quotes a name with a space and puts the TAB AFTER the closing
/// quote (probe P7c): `+++ "./src/a b.al"<TAB><timestamp>`. Cutting at the TAB
/// before unquoting leaves a whole quoted token, so the file `src/a b.al`
/// matches: exit 0, exactly `PostSalesDoc`, no diagnostic.
///
/// Mutation: cut AFTER `unquote_path` -> the token is not unquoted, the path
/// keeps its quotes -> `diff-file-unmatched`.
#[test]
fn gnu_quoted_timestamped_header_matches() {
    let dir = tempfile::tempdir().unwrap();
    d8_workspace(dir.path(), &d8_posting());
    std::fs::rename(
        dir.path().join("src/posting.al"),
        dir.path().join("src/a b.al"),
    )
    .unwrap();
    let diff = format!(
        "--- \"./old/src/a b.al\"\t2026-10-21 13:02:30.262374453 +0000\n+++ \"./src/a b.al\"\t2026-10-21 13:02:06.656738697 +0000\n{D8_POSTING_HUNK}"
    );
    let (doc, code) = digest(dir.path(), &[], Some(&diff));
    assert!(diags(&doc).is_empty(), "{diff}: {doc}");
    assert_eq!(code, 0, "{diff}: {doc}");
    assert_eq!(roots(&doc), vec!["PostSalesDoc"], "{diff}: {doc}");
}

// ---------------------------------------------------------------------------
// #77: diff paths relative to the git top level, `--diff-root`,
// `diff-file-ambiguous`. Ledger `.agent/issue-77/ledger.md`, acceptance matrix
// rows A1-A22 (A8b and A24 are unit tests in `digest_cli.rs`). The repositories
// are fake: a `.git` folder or file, no `git` command.
// ---------------------------------------------------------------------------

/// `<t>/repo/.git/` and the d8 workspace at `<t>/repo/Cloud`; the workspace.
fn repo_ws(t: &Path) -> std::path::PathBuf {
    std::fs::create_dir_all(t.join("repo/.git")).unwrap();
    let ws = t.join("repo/Cloud");
    d8_workspace(&ws, &d8_posting());
    ws
}

/// The d8 `posting.al` with its codeunit renamed and its three tables given
/// their own numbers and names (ENG-268: one app declaring a table twice is
/// refused, as alc refuses it). Each rename stays on its header line, so the
/// file's line numbers are unchanged; the copied codeunit still binds to the
/// original tables by name.
fn posting_copy(id: u32, name: &str) -> String {
    let mut text = d8_posting();
    for (from, to) in [
        (
            "codeunit 50108 D8PostingChain".to_string(),
            format!("codeunit {id} {name}"),
        ),
        (
            "table 36 \"Sales Header\"".to_string(),
            format!("table {id}1 \"Sales Header {id}\""),
        ),
        (
            "table 37 \"Sales Line\"".to_string(),
            format!("table {id}2 \"Sales Line {id}\""),
        ),
        (
            "table 50100 \"Audit Entry\"".to_string(),
            format!("table {id}3 \"Audit Entry {id}\""),
        ),
    ] {
        assert_eq!(text.matches(&from).count(), 1, "{from}");
        text = text.replace(&from, &to);
    }
    text
}

/// [`repo_ws`] plus `Cloud/src/posting.al` (a renamed codeunit copy) inside
/// the workspace, so `Cloud/src/posting.al` names a file read either way.
fn ambiguous_ws(t: &Path) -> std::path::PathBuf {
    let ws = repo_ws(t);
    write(
        &ws.join("Cloud/src/posting.al"),
        &posting_copy(50198, "D8PostingChainCopy"),
    );
    ws
}

/// `t` as the `&str` a flag takes.
fn arg(t: &Path) -> &str {
    t.to_str().unwrap()
}

/// The A4 diagnostic: `Cloud/src/posting.al` names `candidates`.
fn ambiguous(candidates: &[&str]) -> Value {
    serde_json::json!({
        "kind": "diff-file-ambiguous",
        "file": "Cloud/src/posting.al",
        "candidates": candidates,
    })
}

/// Asserts `doc` roots exactly `PostSalesDoc` with no diagnostic, exit 0.
fn assert_posting_root(doc: &Value, code: i32, ctx: &str) {
    assert!(diags(doc).is_empty(), "{ctx}: {doc}");
    assert_eq!(roots(doc), vec!["PostSalesDoc"], "{ctx}: {doc}");
    assert_eq!(code, 0, "{ctx}: {doc}");
}

/// Asserts `doc` has no roots and the one `diff-file-unmatched` on `file`, exit 2.
fn assert_unmatched(doc: &Value, code: i32, file: &str, ctx: &str) {
    assert_eq!(
        diags(doc),
        vec![serde_json::json!({"file": file, "kind": "diff-file-unmatched"})],
        "{ctx}: {doc}"
    );
    assert!(roots(doc).is_empty(), "{ctx}: {doc}");
    assert_eq!(code, 2, "{ctx}: {doc}");
}

/// Whether `dir` tells `Cloud` and `cloud` apart (A4b, A8 need it).
fn case_sensitive(dir: &Path) -> bool {
    let probe = dir.join("case-probe");
    std::fs::create_dir_all(probe.join("Cloud")).unwrap();
    let distinct = std::fs::create_dir(probe.join("cloud")).is_ok();
    std::fs::remove_dir_all(&probe).unwrap();
    distinct
}

/// A1. A diff made at the git top level (`a/Cloud/src/posting.al`, as `git
/// diff` writes it from any folder) gives the same roots and anchors as the
/// workspace-relative one, with no diagnostic.
///
/// Precondition: the workspace-relative diff roots `PostSalesDoc` (A3).
/// Mutation: `decide_diff_root` returns `Workspace` without the ascent ->
/// `diff-file-unmatched` on `Cloud/src/posting.al`.
#[test]
fn git_top_relative_diff_equals_workspace_relative() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    let (top, code) = digest(&ws, &[], Some(&git_line9("Cloud/src/posting.al")));
    assert_posting_root(&top, code, "git-top diff");
    let (rel, code) = digest(&ws, &[], Some(&git_line9("src/posting.al")));
    assert_posting_root(&rel, code, "precondition");
    assert_eq!(entries(&top), entries(&rel));
}

/// A2. The issue's reproducer form: a workspace outside git, the diff made
/// in its parent folder, `--diff-root <parent>`: the same entries as A1's.
///
/// Mutation: the `Explicit` reading uses the as-written key -> unmatched.
#[test]
fn diff_root_outside_git_resolves() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("Cloud");
    d8_workspace(&ws, &d8_posting());
    let (doc, code) = digest(
        &ws,
        &["--diff-root", arg(t.path())],
        Some(&git_line9("Cloud/src/posting.al")),
    );
    assert_posting_root(&doc, code, "--diff-root");
    let (rel, _) = digest(&ws, &[], Some(&git_line9("src/posting.al")));
    assert_eq!(entries(&doc), entries(&rel));
}

/// A3. Inside a repository, a workspace-relative diff still resolves.
///
/// Mutation: `GitTop` drops the as-written reading -> unmatched.
#[test]
fn workspace_relative_diff_resolves_in_a_git_subfolder() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    let (doc, code) = digest(&ws, &[], Some(&git_line9("src/posting.al")));
    assert_posting_root(&doc, code, "workspace-relative");
}

/// A4. A path naming a routine file both as written and below the git top
/// level is refused: one `diff-file-ambiguous` with the as-written reading's
/// units first, no roots, exit 2.
///
/// Mutation: the two-reading arm returns the first reading ->
/// `D8PostingChainCopy`'s `PostSalesDoc`, no diagnostic.
#[test]
fn path_naming_two_files_is_ambiguous() {
    let t = tempfile::tempdir().unwrap();
    let ws = ambiguous_ws(t.path());
    let (doc, code) = digest(&ws, &[], Some(&git_line9("Cloud/src/posting.al")));
    assert_eq!(
        diags(&doc),
        vec![ambiguous(&["ws:Cloud/src/posting.al", "ws:src/posting.al"])],
        "{doc}"
    );
    assert!(roots(&doc).is_empty(), "{doc}");
    assert_eq!(code, 2, "{doc}");
}

/// #340 A1/A2. A human run on A4's ambiguous diff prints one line naming the
/// file, its candidates and `--diff-root`; the JSON run on the same input still
/// carries the one `diff-file-ambiguous`.
///
/// Mutation: `digest_view` passes `&[]` for the diagnostics -> no
/// `changed-roots:` line.
#[test]
fn human_output_names_the_ambiguous_file() {
    let t = tempfile::tempdir().unwrap();
    let ws = ambiguous_ws(t.path());
    let diff = git_line9("Cloud/src/posting.al");
    let (stdout, stderr, code) = digest_raw_as(&ws, &[], Some(&diff), "human");
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert_eq!(
        after_header(&stdout),
        "digest: no changed roots resolved\nchanged-roots: diff-file-ambiguous Cloud/src/posting.al (candidates: ws:Cloud/src/posting.al, ws:src/posting.al); pass --diff-root <folder> to read diff paths relative to <folder>\n",
        "{stderr}"
    );
    let (doc, code) = digest(&ws, &[], Some(&diff));
    assert_eq!(code, 2, "{doc}");
    assert_eq!(
        diags(&doc),
        vec![ambiguous(&["ws:Cloud/src/posting.al", "ws:src/posting.al"])],
        "{doc}"
    );
}

/// A4b. Every unit of a reading is listed: `Cloud/src/Posting.al` next to
/// `Cloud/src/posting.al` (one key) lists both, sorted, before the git-top
/// reading's. Skips where the file system folds case.
///
/// Mutation: take only the first unit per key -> `ws:Cloud/src/posting.al`
/// missing.
#[test]
fn ambiguity_lists_every_unit_of_a_reading() {
    let t = tempfile::tempdir().unwrap();
    if !case_sensitive(t.path()) {
        return;
    }
    let ws = ambiguous_ws(t.path());
    write(
        &ws.join("Cloud/src/Posting.al"),
        &posting_copy(50199, "D8PostingChainCopy2"),
    );
    let (doc, code) = digest(&ws, &[], Some(&git_line9("Cloud/src/posting.al")));
    assert_eq!(
        diags(&doc),
        vec![ambiguous(&[
            "ws:Cloud/src/Posting.al",
            "ws:Cloud/src/posting.al",
            "ws:src/posting.al",
        ])],
        "{doc}"
    );
    assert!(roots(&doc).is_empty(), "{doc}");
    assert_eq!(code, 2, "{doc}");
}

/// A5. Ambiguity is decided by the workspace's FILES: a reading whose file
/// holds only a table still makes the path ambiguous.
///
/// Mutation: `diff_readings` keeps only readings whose file holds a routine
/// (`spans.of_file`) -> the stripped reading alone roots `PostSalesDoc`.
#[test]
fn table_only_reading_still_ambiguous() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    write(
        &ws.join("Cloud/src/posting.al"),
        "table 50197 D8OnlyTable\n{\n    fields\n    {\n        field(1; \"No.\"; Code[20]) { }\n    }\n}\n",
    );
    let (doc, code) = digest(&ws, &[], Some(&git_line9("Cloud/src/posting.al")));
    assert_eq!(
        diags(&doc),
        vec![ambiguous(&["ws:Cloud/src/posting.al", "ws:src/posting.al"])],
        "{doc}"
    );
    assert!(roots(&doc).is_empty(), "{doc}");
    assert_eq!(code, 2, "{doc}");
}

/// A6a/A6b. `--diff-root` settles an ambiguous path: the repository root reads
/// it as `src/posting.al` (`D8PostingChain`), the workspace itself as
/// `Cloud/src/posting.al` (`D8PostingChainCopy`).
///
/// Mutations: `Explicit` read as `GitTop` -> the repository-root run is
/// ambiguous (the workspace-root run is `Workspace`, not `Explicit`); `below`
/// with an empty prefix returns `Explicit("")` -> the A6b run unmatched.
#[test]
fn diff_root_settles_an_ambiguous_path() {
    let t = tempfile::tempdir().unwrap();
    let ws = ambiguous_ws(t.path());
    let repo = t.path().join("repo");
    for (root, object, unit) in [
        (
            repo.as_path(),
            "Codeunit D8PostingChain",
            "ws:src/posting.al",
        ),
        (
            ws.as_path(),
            "Codeunit D8PostingChainCopy",
            "ws:Cloud/src/posting.al",
        ),
    ] {
        let (doc, code) = digest(
            &ws,
            &["--diff-root", arg(root)],
            Some(&git_line9("Cloud/src/posting.al")),
        );
        assert_posting_root(&doc, code, object);
        let e = entry(&doc, "PostSalesDoc");
        assert_eq!(e["routine"]["objectDisplay"], object, "{doc}");
        assert_eq!(anchor(e).0, unit, "{doc}");
    }
}

/// A7. `--diff-root` is strict: a path not below the workspace is unmatched,
/// even when it names a workspace file as written.
///
/// Mutation: `Explicit` also tries the as-written key -> `PostSalesDoc`.
#[test]
fn diff_root_is_strict() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    let repo = t.path().join("repo");
    let (doc, code) = digest(
        &ws,
        &["--diff-root", arg(&repo)],
        Some(&git_line9("src/posting.al")),
    );
    assert_unmatched(&doc, code, "src/posting.al", "--diff-root repo");
}

/// A8. The prefix compares exactly: `cloud/…` (a case-distinct sibling of the
/// workspace `Cloud`) is unmatched in auto mode and with `--diff-root`, never
/// read as the workspace's file. Skips where the file system folds case.
///
/// Mutation: `same_folder` compares lowercased -> `PostSalesDoc` from the
/// workspace.
#[test]
fn case_distinct_sibling_is_not_imported() {
    let t = tempfile::tempdir().unwrap();
    if !case_sensitive(t.path()) {
        return;
    }
    let ws = repo_ws(t.path());
    d8_workspace(&t.path().join("repo/cloud"), &d8_posting());
    let repo = t.path().join("repo");
    let diff = git_line9("cloud/src/posting.al");
    for args in [vec![], vec!["--diff-root", arg(&repo)]] {
        let (doc, code) = digest(&ws, &args, Some(&diff));
        assert_unmatched(&doc, code, "cloud/src/posting.al", &format!("{args:?}"));
    }
}

/// A9a. A hunkless rename through the prefix roots every routine of the file.
///
/// Mutation: the hunkless branch looks the file up by `normalize_input(&path)`
/// -> no roots.
#[test]
fn hunkless_rename_through_the_prefix() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    std::fs::rename(ws.join("src/posting.al"), ws.join("src/posting2.al")).unwrap();
    let pure = "diff --git a/Cloud/src/posting.al b/Cloud/src/posting2.al
similarity index 100%
rename from Cloud/src/posting.al
rename to Cloud/src/posting2.al
";
    let (doc, code) = digest(&ws, &[], Some(pure));
    assert!(diags(&doc).is_empty(), "{doc}");
    assert_eq!(
        roots(&doc),
        vec!["OnAfterPostSalesDoc", "PostSalesDoc"],
        "{doc}"
    );
    assert_eq!(code, 0, "{doc}");
}

/// A new file `src/new.al` holding `Hello`.
const NEW_AL: &str = "codeunit 50300 D8New\n{\n    procedure Hello()\n    begin\n    end;\n}\n";

/// A9b. An added file through the prefix roots its routine.
///
/// Mutation: `diff_key` reads `DiffFileKind::Added` records as `Workspace`
/// -> unmatched.
#[test]
fn added_file_through_the_prefix() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    write(&ws.join("src/new.al"), NEW_AL);
    let diff = "diff --git a/Cloud/src/new.al b/Cloud/src/new.al
new file mode 100644
--- /dev/null
+++ b/Cloud/src/new.al
";
    let (doc, code) = digest(&ws, &[], Some(diff));
    assert!(diags(&doc).is_empty(), "{doc}");
    assert_eq!(roots(&doc), vec!["Hello"], "{doc}");
    assert_eq!(code, 0, "{doc}");
}

/// A10. `diff -ru old/Cloud new/Cloud` run from `<t>` (#111), with an `Only
/// in` line for a new file, resolves with `--diff-root <t>`: the hunk's
/// `PostSalesDoc` and the new file's `Hello`.
///
/// Mutation: the `Only in` loop keys by `normalize_input(file)` -> `Hello`
/// missing, one `diff-file-unmatched`.
#[test]
fn diff_ru_from_a_parent_folder_with_diff_root() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("new/Cloud");
    d8_workspace(&ws, &d8_posting());
    write(&ws.join("src/new.al"), NEW_AL);
    let ru = format!(
        "diff -ru old/Cloud/src/posting.al new/Cloud/src/posting.al\n--- old/Cloud/src/posting.al\t2026-10-21 13:03:28.701655915 +0000\n+++ new/Cloud/src/posting.al\t2026-10-21 13:03:28.702477280 +0000\n{D8_POSTING_HUNK}Only in new/Cloud/src: new.al\n"
    );
    let (doc, code) = digest(&ws, &["--diff-root", arg(t.path())], Some(&ru));
    assert!(diags(&doc).is_empty(), "{doc}");
    assert_eq!(roots(&doc), vec!["Hello", "PostSalesDoc"], "{doc}");
    assert_eq!(code, 0, "{doc}");
}

/// A healthy line-9 change of a path, in one diff form.
type Healthy = fn(&str) -> String;

/// The A11/A12 broken records of `path`: a plain record with a malformed
/// hunk header, and a git section whose error comes before its `+++` (no
/// record), each with the healthy section of its own form.
fn broken_shapes(path: &str) -> [(String, Healthy); 2] {
    [
        (
            format!("--- a/{path}\n+++ b/{path}\n@@ garbage @@\n{LINE9_BODY}"),
            |p| one_line_diff(p, 9, "        Header.\"Status Posted\" := true;"),
        ),
        (
            format!("diff --git a/{path} b/{path}\n--- a/{path}\n@@ garbage @@\n+++ b/{path}\n"),
            git_line9,
        ),
    ]
}

/// A11. #72's block applies through the prefix: a broken record of
/// `Cloud/src/posting.al` vetoes its valid record, in both orders.
///
/// Precondition: the valid record alone roots `PostSalesDoc`.
/// Mutation: the block set keyed by `normalize_input(&fe.path)` ->
/// `PostSalesDoc`.
#[test]
fn malformed_record_blocks_through_the_prefix() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    for (bad, healthy) in broken_shapes("Cloud/src/posting.al") {
        let good = healthy("Cloud/src/posting.al");
        let (doc, code) = digest(&ws, &[], Some(&good));
        assert_posting_root(&doc, code, "precondition");
        for diff in [format!("{bad}{good}"), format!("{good}{bad}")] {
            let (doc, code) = digest(&ws, &[], Some(&diff));
            assert!(roots(&doc).is_empty(), "{diff}: {doc}");
            assert_eq!(code, 2, "{diff}: {doc}");
        }
    }
}

/// A12. A broken record of the ambiguous `Cloud/src/posting.al` blocks BOTH
/// its candidates: a healthy `src/posting.al` section (the stripped
/// candidate) and a healthy `Cloud/Cloud/src/posting.al` section (whose
/// stripped reading is the as-written candidate) give no roots, in both
/// orders and both broken shapes. The block stays local: with an unrelated
/// `src/subscriber.al` change, `HandlePosted` is rooted, exit 0.
///
/// Preconditions: each healthy section alone roots `PostSalesDoc`.
/// Mutations: block only the stripped candidate -> the `Cloud/Cloud` runs root
/// `PostSalesDoc`; block only the as-written one -> the `src/posting.al` runs
/// do; block only one-reading paths -> both; block every file -> the locality
/// run has no root.
#[test]
fn ambiguous_broken_record_blocks_both_candidates() {
    let t = tempfile::tempdir().unwrap();
    let ws = ambiguous_ws(t.path());
    for (bad, healthy) in broken_shapes("Cloud/src/posting.al") {
        for path in ["src/posting.al", "Cloud/Cloud/src/posting.al"] {
            let good = healthy(path);
            let (doc, code) = digest(&ws, &[], Some(&good));
            assert_posting_root(&doc, code, &format!("precondition {path}"));
            for diff in [format!("{bad}{good}"), format!("{good}{bad}")] {
                let (doc, code) = digest(&ws, &[], Some(&diff));
                assert!(roots(&doc).is_empty(), "{diff}: {doc}");
                assert_eq!(code, 2, "{diff}: {doc}");
            }
        }
        // In the shape's own form: a plain record after a git section belongs
        // to that section.
        let diff = format!("{bad}{}", healthy("src/subscriber.al"));
        let (doc, code) = digest(&ws, &[], Some(&diff));
        assert_eq!(roots(&doc), vec!["HandlePosted"], "{diff}: {doc}");
        assert_malformed_error_of(&doc, "Cloud/src/posting.al", &diff);
        assert_eq!(code, 0, "{diff}: {doc}");
    }
}

/// A13. The nearest `.git` wins: `outer/.git` and `outer/inner/.git`, the
/// workspace `outer/inner/Cloud`, a diff of `Cloud/…` resolves.
///
/// Mutation: take the outermost ancestor -> unmatched.
#[test]
fn nearest_git_folder_wins() {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("outer/.git")).unwrap();
    std::fs::create_dir_all(t.path().join("outer/inner/.git")).unwrap();
    let ws = t.path().join("outer/inner/Cloud");
    d8_workspace(&ws, &d8_posting());
    let (doc, code) = digest(&ws, &[], Some(&git_line9("Cloud/src/posting.al")));
    assert_posting_root(&doc, code, "nested repositories");
}

/// A14. A `.git` FILE (a worktree or submodule) is a top level: `sub/.git/`
/// above, `sub/mod/.git` a file, the workspace `sub/mod/Cloud`.
///
/// Mutation: test `.git` with `is_dir()` -> the outer `sub` is the top, and
/// `Cloud/…` is unmatched.
#[test]
fn git_file_is_a_top_level() {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("sub/.git")).unwrap();
    write(
        &t.path().join("sub/mod/.git"),
        "gitdir: ../.git/modules/mod\n",
    );
    let ws = t.path().join("sub/mod/Cloud");
    d8_workspace(&ws, &d8_posting());
    let (doc, code) = digest(&ws, &[], Some(&git_line9("Cloud/src/posting.al")));
    assert_posting_root(&doc, code, ".git file");
}

/// A15. No depth cap: the workspace 10 folders below the `.git`.
///
/// Mutation: cap the ascent at 8 folders -> unmatched.
#[test]
fn git_top_level_has_no_depth_cap() {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join(".git")).unwrap();
    let deep = "d1/d2/d3/d4/d5/d6/d7/d8/d9/d10/Cloud";
    let ws = t.path().join(deep);
    d8_workspace(&ws, &d8_posting());
    let (doc, code) = digest(
        &ws,
        &[],
        Some(&git_line9(&format!("{deep}/src/posting.al"))),
    );
    assert_posting_root(&doc, code, "10 folders deep");
}

/// A16a. A symlinked workspace keeps its link name below `--diff-root`:
/// `view/link` -> `real/Cloud`, `--diff-root view`, paths `link/…`.
///
/// Mutation: drop the lexical attempt (canonical only) -> exit 3.
#[cfg(unix)]
#[test]
fn symlinked_workspace_below_diff_root() {
    let t = tempfile::tempdir().unwrap();
    d8_workspace(&t.path().join("real/Cloud"), &d8_posting());
    std::fs::create_dir_all(t.path().join("view")).unwrap();
    std::os::unix::fs::symlink("../real/Cloud", t.path().join("view/link")).unwrap();
    let (doc, code) = digest(
        &t.path().join("view/link"),
        &["--diff-root", arg(&t.path().join("view"))],
        Some(&git_line9("link/src/posting.al")),
    );
    assert_posting_root(&doc, code, "symlinked workspace");
}

/// A16b. Auto mode climbs from the CANONICAL workspace: `view/link` ->
/// `repo/Cloud` with `repo/.git`, paths `Cloud/…`.
///
/// Mutation: climb from the path as spelled -> no `.git` found, unmatched.
#[cfg(unix)]
#[test]
fn symlinked_workspace_auto_climbs_the_real_path() {
    let t = tempfile::tempdir().unwrap();
    repo_ws(t.path());
    std::fs::create_dir_all(t.path().join("view")).unwrap();
    std::os::unix::fs::symlink("../repo/Cloud", t.path().join("view/link")).unwrap();
    let (doc, code) = digest(
        &t.path().join("view/link"),
        &[],
        Some(&git_line9("Cloud/src/posting.al")),
    );
    assert_posting_root(&doc, code, "symlinked workspace, auto");
}

/// A17. A prefix with a space and mixed case keeps its spelling: `My App`.
///
/// Mutation: `below` lowercases the prefix (`normalize_input`) -> unmatched.
#[test]
fn prefix_with_space_and_case_resolves() {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join(".git")).unwrap();
    let ws = t.path().join("My App");
    d8_workspace(&ws, &d8_posting());
    let (doc, code) = digest(&ws, &[], Some(&git_line9("My App/src/posting.al")));
    assert_posting_root(&doc, code, "My App");
}

/// A18a. A `--diff-root` that does not contain the workspace is exit 3.
///
/// Mutation: return `Workspace` when not inside -> exit 2 (unmatched).
#[test]
fn diff_root_not_containing_the_workspace_is_exit_3() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("Cloud");
    d8_workspace(&ws, &d8_posting());
    std::fs::create_dir_all(t.path().join("other")).unwrap();
    let (_, stderr, code) = digest_raw(
        &ws,
        &["--diff-root", arg(&t.path().join("other"))],
        Some(&git_line9("Cloud/src/posting.al")),
    );
    assert_eq!(code, 3, "{stderr}");
    assert!(stderr.contains("is not inside --diff-root"), "{stderr}");
}

/// Asserts `digest <root>/Cloud --diff-root <root>` is exit 3 naming
/// `--diff-root` (A18c).
fn assert_bad_diff_root(root: &Path) {
    let (_, stderr, code) = digest_raw(
        &root.join("Cloud"),
        &["--diff-root", arg(root)],
        Some(&git_line9("src/posting.al")),
    );
    assert_eq!(code, 3, "{root:?}: {stderr}");
    assert!(stderr.contains("--diff-root"), "{root:?}: {stderr}");
}

/// A18c (missing). `--diff-root` must exist, checked before either
/// containment test: a missing root with the workspace spelled below it is
/// exit 3, not the load's exit 1.
///
/// Mutation: drop the existence check -> the run reaches workspace loading
/// (exit 1).
#[test]
fn diff_root_must_exist() {
    let t = tempfile::tempdir().unwrap();
    assert_bad_diff_root(&t.path().join("missing"));
}

/// A18c (file). `--diff-root` must be a folder: a regular file with the
/// workspace spelled below it is exit 3, not the load's exit 1.
///
/// Mutations: drop the existence check, or only its `is_dir` test -> the run
/// reaches workspace loading (exit 1).
#[test]
fn diff_root_must_be_a_folder() {
    let t = tempfile::tempdir().unwrap();
    write(&t.path().join("file"), "x");
    assert_bad_diff_root(&t.path().join("file"));
}

/// C5. With `--diff-root`, a workspace that does not exist is the load's
/// error whatever its spelling, as in auto mode (A19): spelled below the root,
/// and spelled through `sub/..` (no lexical containment), both exit as the
/// `--routine` run does, never exit 3.
///
/// Mutation: the canonical branch reports the workspace's canonicalize error
/// (exit 3) -> the `sub/..` spelling is exit 3.
#[test]
fn missing_workspace_under_diff_root_is_the_load_error() {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("sub")).unwrap();
    let below = t.path().join("gone/Cloud");
    let (_, routine_err, routine_code) = digest_raw(&below, &["--routine", "PostSalesDoc"], None);
    assert_ne!(routine_code, 3, "precondition: {routine_err}");
    for ws in [below.clone(), t.path().join("sub/../gone/Cloud")] {
        let (_, stderr, code) = digest_raw(
            &ws,
            &["--diff-root", arg(t.path())],
            Some(&git_line9("Cloud/src/posting.al")),
        );
        assert_eq!(code, routine_code, "{ws:?}: {stderr}");
    }
}

/// F1. A workspace folder named like a snapshot scheme (`ws:Cloud`) keeps
/// its whole name as the prefix: with a sibling `Cloud`, a diff of the
/// sibling's `Cloud/src/posting.al` stays unmatched in auto mode and with
/// `--diff-root`. Skips where `:` cannot be in a folder name.
///
/// Mutation: build the prefix with `strip_scheme` (via `normalize_input`'s
/// clean-up) -> the prefix is `Cloud` and the workspace's `PostSalesDoc` is
/// rooted.
#[test]
fn scheme_like_workspace_folder_keeps_its_prefix() {
    let t = tempfile::tempdir().unwrap();
    let repo = t.path().join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    let ws = repo.join("ws:Cloud");
    if std::fs::create_dir_all(&ws).is_err() {
        return;
    }
    d8_workspace(&ws, &d8_posting());
    d8_workspace(&repo.join("Cloud"), &d8_posting());
    let diff = git_line9("Cloud/src/posting.al");
    for args in [vec![], vec!["--diff-root", arg(&repo)]] {
        let (doc, code) = digest(&ws, &args, Some(&diff));
        assert_unmatched(&doc, code, "Cloud/src/posting.al", &format!("{args:?}"));
    }
}

/// F3. A `--diff-root` probe is one of the job's reads: in a batch, a digest
/// whose `--diff-root` names a regular file (so it fails planning) and a job
/// whose `--out` writes that file are refused as a conflict before either
/// runs (exit 3, nothing written). A write INSIDE a read folder is no
/// conflict by the manifest's read rule, so the root is a file here.
///
/// Mutation: drop the `plan_touch` of the root -> the run is not refused and
/// job 1 overwrites the file.
#[test]
fn diff_root_probe_is_a_batch_read() {
    use crate::cli_batch_writes::{job, run_manifest_doc};
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("Cloud");
    d8_workspace(&ws, &d8_posting());
    let diff = t.path().join("change.diff");
    std::fs::write(&diff, git_line9("src/posting.al")).unwrap();
    let file = t.path().join("file");
    std::fs::write(&file, "x").unwrap();
    let (s, ws_s, diff_s) = (arg(&file), arg(&ws), arg(&diff));
    let jobs = vec![
        job(
            &["digest", ws_s, "--diff", diff_s, "--diff-root", s],
            None,
            None,
        ),
        job(
            &["digest", ws_s, "--routine", "PostSalesDoc", "--out", s],
            None,
            None,
        ),
    ];
    let run = tempfile::tempdir().unwrap();
    let (out, _) = run_manifest_doc(
        run.path(),
        &serde_json::json!({ "jobs": jobs }),
        None,
        &[],
        None,
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "{stderr}");
    assert!(
        stderr.contains(&format!("reads {s}, which batch 0 job 1 writes")),
        "{stderr}"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "x");
}

/// A18b. A lone `--diff-root` (no diff) is exit 3, before the no-input check.
///
/// Mutation: delete the early check -> exit 1 (no input).
#[test]
fn lone_diff_root_is_exit_3() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("Cloud");
    d8_workspace(&ws, &d8_posting());
    // #339 A3(d): a routine selector reads no path either.
    for rest in [&[][..], &["--routine", "PostSalesDoc"]] {
        let mut args = vec!["--diff-root", arg(t.path())];
        args.extend_from_slice(rest);
        let (_, stderr, code) = digest_raw(&ws, &args, None);
        assert_eq!(code, 3, "{rest:?}: {stderr}");
        assert!(
            stderr.contains(
                "al-sem: digest: --diff-root needs a diff or file inputs (--diff, --file or --changed)"
            ),
            "{rest:?}: {stderr}"
        );
    }
}

/// A19. Auto mode never fails planning: a missing workspace with `--diff`
/// exits and reports as with `--routine`.
///
/// Mutation: `canonicalize(ws)?` in the auto path -> exit 3.
#[test]
fn auto_mode_never_fails_planning() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("absent");
    let (_, diff_err, diff_code) = digest_raw(&ws, &[], Some(&git_line9("src/posting.al")));
    let (_, routine_err, routine_code) = digest_raw(&ws, &["--routine", "PostSalesDoc"], None);
    assert_ne!(diff_code, 3, "{diff_err}");
    assert_eq!(
        (diff_code, diff_err.as_str()),
        (routine_code, routine_err.as_str())
    );
}

/// A20. A batch worker uses the decision its parent carried and never decides
/// again: the workspace has its own `.git` (so a fresh decision is
/// `Workspace` and `Cloud/…` unmatched); carried `Explicit("Cloud")` roots
/// `PostSalesDoc`; a carried error is the job's exit 3 with its text.
///
/// Mutation: the worker calls `pin_diff_root(&mut c, None)` -> unmatched, and
/// the carried error is not reported.
#[test]
fn batch_worker_uses_the_carried_decision() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("Cloud");
    d8_workspace(&ws, &d8_posting());
    std::fs::create_dir_all(ws.join(".git")).unwrap();
    let diff = t.path().join("change.diff");
    std::fs::write(&diff, git_line9("Cloud/src/posting.al")).unwrap();
    let (out, err) = (t.path().join("job.out"), t.path().join("job.err"));
    let run = |carried: Value| {
        let input = serde_json::json!({
            "jobs": [{
                "argv": ["digest", ws, "--diff", diff, "--deterministic"],
                "streams": {"stdout": out, "stderr": err},
                "changed_is_file": null,
                "diff_root": carried,
            }],
            "stdin": null,
            "files": {"reads": [], "exists": []},
        });
        // A worker runs only with its parent's claim folder (TLS-109), which
        // holds the parent's cache snapshot (TLS-116; empty, caches off).
        let claims = tempfile::tempdir().unwrap();
        std::fs::write(
            claims.path().join("cache-snapshot"),
            crate::cli_batch_writes::snapshot_file("text=0 ir=0 dirs=0 files=0", ""),
        )
        .unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args(["batch", "--worker", "0"])
            .arg(t.path().join("unread-manifest.json"))
            .env("ALSEM_BATCH_CLAIMS", claims.path())
            .env("RUST_LOG", "off")
            .env_remove("ALSEM_TRACE")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        std::io::Write::write_all(
            &mut child.stdin.take().unwrap(),
            input.to_string().as_bytes(),
        )
        .unwrap();
        let line: Value = serde_json::from_slice(&child.wait_with_output().unwrap().stdout)
            .expect("one job line");
        let read = |p: &Path| std::fs::read_to_string(p).unwrap_or_default();
        (line["exit"].as_i64(), read(&out), read(&err))
    };
    let (exit, stdout, stderr) = run(serde_json::json!({"Ok": {"Explicit": "Cloud"}}));
    assert_eq!(exit, Some(0), "{stdout} {stderr}");
    let doc: Value = serde_json::from_str(&stdout).unwrap();
    assert_posting_root(&doc, 0, "carried Explicit");
    let (exit, _, stderr) = run(serde_json::json!({"Err": "al-sem: digest: carried failure"}));
    assert_eq!(exit, Some(3), "{stderr}");
    assert!(stderr.contains("carried failure"), "{stderr}");
}

/// A21. Parent = worker = standalone: a two-batch manifest (so batch 0 runs in
/// a worker) of an auto git-top diff, an ambiguous one, a `--diff-root` error
/// and `--changed <diff>` with `--diff-root`; every job's exit, stdout and
/// stderr equal its standalone run's.
///
/// Mutation: the parent carries `Some(Ok(Workspace))` for every job -> job 0
/// unmatched in the worker, `PostSalesDoc` standalone.
#[test]
fn batch_workers_decide_the_diff_root_as_standalone() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(&t.path().join("a"));
    let amb = ambiguous_ws(&t.path().join("b"));
    let diff = t.path().join("change.diff");
    std::fs::write(&diff, git_line9("Cloud/src/posting.al")).unwrap();
    let rel = t.path().join("rel.diff");
    std::fs::write(&rel, git_line9("src/posting.al")).unwrap();
    let other = t.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    let repo = t.path().join("a/repo");
    let d = digest_argv;
    let batches = [
        vec![
            d(&ws, &["--diff", arg(&diff)]),
            d(&amb, &["--diff", arg(&diff)]),
            d(&ws, &["--diff", arg(&diff), "--diff-root", arg(&other)]),
            d(&ws, &["--changed", arg(&diff), "--diff-root", arg(&repo)]),
        ],
        vec![d(&ws, &["--diff", arg(&rel)])],
    ];
    assert_eq!(
        batches_as_standalone(t.path(), &batches, None),
        vec![Some(0), Some(2), Some(3), Some(0), Some(0)],
    );
}

/// `digest <ws> <rest> --deterministic` as a manifest argv.
fn digest_argv(ws: &Path, rest: &[&str]) -> Vec<String> {
    let mut a = vec!["digest", arg(ws)];
    a.extend_from_slice(rest);
    a.push("--deterministic");
    crate::cli_batch_plan::argv(&a)
}

/// Runs `batches` as one manifest, asserts each job's exit, stdout and stderr
/// equal its standalone run's, and returns the exits. With two or more
/// batches EVERY batch runs in a worker; a one-batch manifest runs in the
/// parent (`run_batch_cmd`). Both runs start in `cwd` (the test's own when
/// `None`).
fn batches_as_standalone(
    t: &Path,
    batches: &[Vec<Vec<String>>],
    cwd: Option<&Path>,
) -> Vec<Option<i64>> {
    use crate::cli_batch_plan::standalone_in;
    use crate::cli_batch_writes::{job, lines, run_manifest_doc};
    let mut streams = Vec::new();
    let doc = serde_json::json!({
        "batches": batches
            .iter()
            .enumerate()
            .map(|(b, jobs)| {
                let jobs: Vec<Value> = jobs
                    .iter()
                    .enumerate()
                    .map(|(i, a)| {
                        let (o, e) = (
                            t.join(format!("{b}.{i}.out")),
                            t.join(format!("{b}.{i}.err")),
                        );
                        let a: Vec<&str> = a.iter().map(String::as_str).collect();
                        let j = job(&a, Some(&o), Some(&e));
                        streams.push((o, e));
                        j
                    })
                    .collect();
                serde_json::json!({ "jobs": jobs })
            })
            .collect::<Vec<_>>(),
    });
    let (out, _) = run_manifest_doc(t, &doc, cwd, &[], None);
    let lines = lines(&out);
    let jobs: Vec<&Vec<String>> = batches.iter().flatten().collect();
    assert_eq!(lines.len(), jobs.len(), "{out:?}");
    for ((line, job), (o, e)) in lines.iter().zip(&jobs).zip(&streams) {
        let (stdout, stderr, exit) = standalone_in(job, cwd);
        let what = format!("{job:?}");
        assert_eq!(line["exit"].as_i64(), exit.map(i64::from), "{what}");
        assert_eq!(std::fs::read(o).unwrap(), stdout, "{what}: stdout");
        assert_eq!(
            String::from_utf8_lossy(&std::fs::read(e).unwrap()),
            String::from_utf8_lossy(&stderr),
            "{what}: stderr"
        );
    }
    lines.iter().map(|l| l["exit"].as_i64()).collect()
}

/// A22. An ambiguous file does not stop the rest: with a resolving
/// `src/subscriber.al` record after it, `HandlePosted` is rooted with the
/// ambiguity diagnostic, exit 0.
///
/// Mutation: `break` instead of `continue` after a diagnostic -> no root.
#[test]
fn ambiguous_file_keeps_other_roots() {
    let t = tempfile::tempdir().unwrap();
    let ws = ambiguous_ws(t.path());
    let diff = format!(
        "{}{}",
        git_line9("Cloud/src/posting.al"),
        git_line9("src/subscriber.al")
    );
    let (doc, code) = digest(&ws, &[], Some(&diff));
    assert_eq!(
        diags(&doc),
        vec![ambiguous(&["ws:Cloud/src/posting.al", "ws:src/posting.al"])],
        "{doc}"
    );
    assert_eq!(roots(&doc), vec!["HandlePosted"], "{doc}");
    assert_eq!(code, 0, "{doc}");
}

// ---------------------------------------------------------------------------
// #353: a diff path that is not AL-looking is `diff-file-not-al`
// ---------------------------------------------------------------------------

/// A `diff --git` section modifying line 1 of `path` (the bytes do not matter:
/// only the path is read for a non-AL file).
fn git_mod(path: &str) -> String {
    format!(
        "diff --git a/{path} b/{path}\n{}",
        one_line_diff(path, 1, "x")
    )
}

/// The d8 `PostSalesDoc` change as a `diff --git` section.
fn git_posting_change() -> String {
    format!(
        "diff --git a/src/posting.al b/src/posting.al\n--- a/src/posting.al\n+++ b/src/posting.al\n{D8_POSTING_HUNK}"
    )
}

/// `[{kind, file}, ...]` of `pairs`, in order.
fn kinds_on(pairs: &[(&str, &str)]) -> Vec<Value> {
    pairs
        .iter()
        .map(|(kind, file)| serde_json::json!({"kind": kind, "file": file}))
        .collect()
}

const NON_AL: [&str; 4] = [
    "app.json",
    "Translations/x.g.xlf",
    "permissions.xml",
    "LICENSE",
];

/// #353 A1. A diff touching `PostSalesDoc` and four non-AL files (`app.json`, a
/// `.xlf`, a `.xml`, an extensionless `LICENSE`): the routine's root, the same
/// entries as the AL hunk alone, exit 0, and exactly one `diff-file-not-al` per
/// non-AL file in diff order; the human output carries those four lines.
///
/// Mutation: guard 1 always reads a path as AL -> four `diff-file-unmatched`.
#[test]
fn non_al_diff_files_are_their_own_kind() {
    let ws = corpus("ws-d8-commit-in-tx");
    let al_only = git_posting_change();
    let diff = format!(
        "{al_only}{}",
        NON_AL.iter().map(|p| git_mod(p)).collect::<String>()
    );
    let (alone, code) = digest(&ws, &[], Some(&al_only));
    assert_eq!(code, 0, "precondition: {alone}");
    let (doc, code) = digest(&ws, &[], Some(&diff));
    let want: Vec<(&str, &str)> = NON_AL.iter().map(|p| ("diff-file-not-al", *p)).collect();
    assert_eq!(diags(&doc), kinds_on(&want), "{diff}: {doc}");
    assert_eq!(roots(&doc), vec!["PostSalesDoc"], "{diff}: {doc}");
    assert_eq!(entries(&doc), entries(&alone), "{diff}: {doc}");
    assert_eq!(code, 0, "{diff}: {doc}");

    let (stdout, stderr, code) = digest_raw_as(&ws, &[], Some(&diff), "human");
    assert_eq!(code, 0, "{stdout}{stderr}");
    let lines: Vec<&str> = stdout
        .lines()
        .filter(|l| l.starts_with("changed-roots:"))
        .collect();
    let want: Vec<String> = NON_AL
        .iter()
        .map(|p| format!("changed-roots: diff-file-not-al {p}"))
        .collect();
    assert_eq!(lines, want, "{stdout}");
}

/// #353 A2. AL-looking paths with no workspace file stay `diff-file-unmatched`,
/// in any extension case: `src/Missing.al` and `src/Other.Al`, in order, exit 2.
///
/// Mutation: `has_al_extension` compares case-sensitively -> `src/Other.Al` is
/// `diff-file-not-al`.
#[test]
fn al_looking_paths_stay_unmatched() {
    let diff = format!("{}{}", git_mod("src/Missing.al"), git_mod("src/Other.Al"));
    let (doc, code) = digest(&corpus("ws-d8-commit-in-tx"), &[], Some(&diff));
    assert_eq!(
        diags(&doc),
        kinds_on(&[
            ("diff-file-unmatched", "src/Missing.al"),
            ("diff-file-unmatched", "src/Other.Al"),
        ]),
        "{diff}: {doc}"
    );
    assert!(entries(&doc).is_empty(), "{diff}: {doc}");
    assert_eq!(code, 2, "{diff}: {doc}");
}

/// #353 A3 (a). A deleted `app.json` is `diff-file-not-al`, not
/// `diff-file-deleted` (a deleted `.al` stays `diff-file-deleted`:
/// `plain_diff_u_timestamped_dev_null_is_a_deletion`).
///
/// Mutation: run the check after the deleted branch -> `diff-file-deleted`.
#[test]
fn deleted_non_al_file_is_not_al() {
    let diff = "diff --git a/app.json b/app.json\ndeleted file mode 100644\n--- a/app.json\n+++ /dev/null\n@@ -1,1 +0,0 @@\n-x\n";
    let (doc, code) = digest(&corpus("ws-d8-commit-in-tx"), &[], Some(diff));
    assert_eq!(
        diags(&doc),
        kinds_on(&[("diff-file-not-al", "app.json")]),
        "{doc}"
    );
    assert!(entries(&doc).is_empty(), "{doc}");
    assert_eq!(code, 2, "{doc}");
}

/// #353 A3 (b). An `Only in ./: app.json` line is `diff-file-not-al` on
/// `./app.json`; the hunk's root is unchanged.
///
/// Mutation: skip the check in the `Only in` loop -> `diff-file-unmatched`.
#[test]
fn only_in_non_al_file_is_not_al() {
    let ru = ru_with_only_in_dir("./", "app.json");
    let (doc, code) = digest(&corpus("ws-d8-commit-in-tx"), &[], Some(&ru));
    assert_eq!(
        diags(&doc),
        kinds_on(&[("diff-file-not-al", "./app.json")]),
        "{ru}: {doc}"
    );
    assert_eq!(roots(&doc), vec!["PostSalesDoc"], "{ru}: {doc}");
    assert_eq!(code, 0, "{ru}: {doc}");
}

/// #353 A3 (c). An `Only in .: src` line names a folder holding workspace files:
/// it keeps today's `diff-file-unmatched` on `./src` (its roots are lost, a
/// stated limit), never `diff-file-not-al`.
///
/// Mutation: drop the folder-prefix check -> `diff-file-not-al`.
#[test]
fn only_in_workspace_folder_stays_unmatched() {
    let ru = ru_with_only_in_dir(".", "src");
    let (doc, code) = digest(&corpus("ws-d8-commit-in-tx"), &[], Some(&ru));
    assert_eq!(
        diags(&doc),
        kinds_on(&[("diff-file-unmatched", "./src")]),
        "{ru}: {doc}"
    );
    assert_eq!(roots(&doc), vec!["PostSalesDoc"], "{ru}: {doc}");
    assert_eq!(code, 0, "{ru}: {doc}");
}

/// #353 A3 (d). A rename `src/posting.al` -> `src/posting.json` with a hunk: AL
/// source left the workspace, so `diff-file-deleted` on the OLD path, no roots.
///
/// Mutation: report the rename on its new path -> `diff-file-not-al` on
/// `src/posting.json`.
#[test]
fn rename_from_al_to_non_al_is_a_deletion() {
    let diff = "diff --git a/src/posting.al b/src/posting.json
similarity index 90%
rename from src/posting.al
rename to src/posting.json
--- a/src/posting.al
+++ b/src/posting.json
@@ -9,1 +9,1 @@
-        Header.\"Status Posted\" := false;
+        Header.\"Status Posted\" := true;
";
    let (doc, code) = digest(&corpus("ws-d8-commit-in-tx"), &[], Some(diff));
    assert_eq!(
        diags(&doc),
        kinds_on(&[("diff-file-deleted", "src/posting.al")]),
        "{doc}"
    );
    assert!(entries(&doc).is_empty(), "{doc}");
    assert_eq!(code, 2, "{doc}");
}

/// #353 A3 (e). A hunkless rename `src/old.json` -> `src/posting.al` (a workspace
/// file) is handled on its new path as before: every routine of the file, no
/// diagnostic.
///
/// Mutation: classify on `old_path.unwrap_or(path)` -> `diff-file-not-al` on
/// `src/old.json`.
#[test]
fn rename_from_non_al_to_al_takes_the_new_file() {
    let diff = "diff --git a/src/old.json b/src/posting.al
similarity index 100%
rename from src/old.json
rename to src/posting.al
";
    let (doc, code) = digest(&corpus("ws-d8-commit-in-tx"), &[], Some(diff));
    assert!(diags(&doc).is_empty(), "{doc}");
    assert_eq!(
        roots(&doc),
        vec!["OnAfterPostSalesDoc", "PostSalesDoc"],
        "{doc}"
    );
    assert_eq!(code, 0, "{doc}");
}

/// #353 A4. Invariants: (a) a diff of only `app.json` has no entries, exit 2,
/// one `diff-file-not-al`; (b) `app.json` with a rejected hunk header keeps its
/// `diff-parse-error` and also gets `diff-file-not-al`; (c) `--file app.json` is
/// `file-unmatched` as before.
#[test]
fn non_al_invariants() {
    let ws = corpus("ws-d8-commit-in-tx");
    // (a)
    let diff = git_mod("app.json");
    let (doc, code) = digest(&ws, &[], Some(&diff));
    assert_eq!(
        diags(&doc),
        kinds_on(&[("diff-file-not-al", "app.json")]),
        "(a): {doc}"
    );
    assert!(entries(&doc).is_empty(), "(a): {doc}");
    assert_eq!(code, 2, "(a): {doc}");

    // (b)
    let diff =
        "diff --git a/app.json b/app.json\n--- a/app.json\n+++ b/app.json\n@@ garbage @@\n-x\n+y\n";
    let (doc, code) = digest(&ws, &[], Some(diff));
    assert_malformed_error_of(&doc, "app.json", "(b)");
    let rest: Vec<Value> = diags(&doc)
        .into_iter()
        .filter(|d| d["kind"] != "diff-parse-error")
        .collect();
    assert_eq!(
        rest,
        kinds_on(&[("diff-file-not-al", "app.json")]),
        "(b): {doc}"
    );
    assert_eq!(diags(&doc).len(), 2, "(b): {doc}");
    assert_eq!(code, 2, "(b): {doc}");

    // (c)
    let (doc, code) = digest(&ws, &["--file", "app.json"], None);
    assert_eq!(
        diags(&doc),
        kinds_on(&[("file-unmatched", "app.json")]),
        "(c): {doc}"
    );
    assert_eq!(code, 2, "(c): {doc}");
}

/// #353 final panel H1. A git copy `src/posting.al` -> `src/posting.json` (the
/// parser gives it an `old_path`, kind Modified) deleted nothing: exactly one
/// `diff-file-not-al` on the new path, no `diff-file-deleted`.
///
/// Mutation: drop the `Renamed` kind check in the rename arm ->
/// `diff-file-deleted` on `src/posting.al`.
#[test]
fn copy_from_al_to_non_al_is_not_al() {
    let diff = "diff --git a/src/posting.al b/src/posting.json
similarity index 90%
copy from src/posting.al
copy to src/posting.json
--- a/src/posting.al
+++ b/src/posting.json
@@ -9,1 +9,1 @@
-        Header.\"Status Posted\" := false;
+        Header.\"Status Posted\" := true;
";
    let (doc, code) = digest(&corpus("ws-d8-commit-in-tx"), &[], Some(diff));
    assert_eq!(
        diags(&doc),
        kinds_on(&[("diff-file-not-al", "src/posting.json")]),
        "{doc}"
    );
    assert!(entries(&doc).is_empty(), "{doc}");
    assert_eq!(code, 2, "{doc}");
}

/// #353 final panel H2 (and F3). Under a diff-root prefix, an `Only in` folder
/// that IS the prefix (`Only in .: Cloud`, workspace `<top>/Cloud`) or a folder
/// above it (`Only in .: apps`, workspace `<top>/apps/Cloud`) holds workspace
/// files, so it stays `diff-file-unmatched`; a sibling folder with nothing of
/// the workspace below it is `diff-file-not-al`.
///
/// Mutation: drop the prefix/parent branch of `holds_workspace_files` ->
/// `./Cloud` and `./apps` are `diff-file-not-al`.
#[test]
fn only_in_diff_root_prefix_folder_stays_unmatched() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    let ru = "Only in .: Cloud\nOnly in .: repo-sibling-folder\n";
    let (doc, code) = digest(&ws, &[], Some(ru));
    assert_eq!(
        diags(&doc),
        kinds_on(&[
            ("diff-file-unmatched", "./Cloud"),
            ("diff-file-not-al", "./repo-sibling-folder"),
        ]),
        "{doc}"
    );
    assert_eq!(code, 2, "{doc}");

    std::fs::create_dir_all(t.path().join("deep/.git")).unwrap();
    let deep = t.path().join("deep/apps/Cloud");
    d8_workspace(&deep, &d8_posting());
    let (doc, code) = digest(&deep, &[], Some("Only in .: apps\n"));
    assert_eq!(
        diags(&doc),
        kinds_on(&[("diff-file-unmatched", "./apps")]),
        "{doc}"
    );
    assert_eq!(code, 2, "{doc}");
}

/// #353 final panel H3. A `--- /dev/null` / `+++ /dev/null` record has no path
/// (the parser's `unknown` placeholder, no `old_path`): it stays
/// `diff-file-deleted` on `unknown`, as before #353.
///
/// Mutation: drop the placeholder skip -> `diff-file-not-al` on `unknown`.
#[test]
fn dev_null_both_sides_stays_deleted() {
    let diff = "--- /dev/null\n+++ /dev/null\n";
    let (doc, code) = digest(&corpus("ws-d8-commit-in-tx"), &[], Some(diff));
    assert_eq!(
        diags(&doc),
        kinds_on(&[("diff-file-deleted", "unknown")]),
        "{doc}"
    );
    assert_eq!(code, 2, "{doc}");
}

// ---------------------------------------------------------------------------
// #339: file inputs (`--file`, `--changed a.al,…`) read paths like `--diff`
// ---------------------------------------------------------------------------

/// The routines `src/posting.al` declares (`PostSalesDoc`, `OnAfterPostSalesDoc`).
const POSTING_ROUTINES: [&str; 2] = ["OnAfterPostSalesDoc", "PostSalesDoc"];

/// Asserts `doc` roots exactly `src/posting.al`'s routines with no diagnostic, exit 0.
fn assert_posting_file(doc: &Value, code: i32, ctx: &str) {
    assert!(diags(doc).is_empty(), "{ctx}: {doc}");
    assert_eq!(roots(doc), POSTING_ROUTINES, "{ctx}: {doc}");
    assert_eq!(code, 0, "{ctx}: {doc}");
}

/// The `file-ambiguous` diagnostic of `Cloud/src/posting.al`.
fn file_ambiguous(candidates: &[&str]) -> Value {
    serde_json::json!({
        "kind": "file-ambiguous",
        "file": "Cloud/src/posting.al",
        "candidates": candidates,
    })
}

/// The one `file-unmatched` diagnostic of `file`.
fn file_unmatched(file: &str) -> Vec<Value> {
    vec![serde_json::json!({"kind": "file-unmatched", "file": file})]
}

/// #339 A1. A `Cloud/`-prefixed `--file` (as `git status` prints it from the
/// top level) resolves the same entries as the workspace-relative one: with
/// `./`, with the file name in another case (only the prefix folder compares
/// exactly), and as a `--changed` comma list run from a folder where no such
/// path exists.
///
/// Mutations: `reads_paths()` returns `has_diff()` only -> `file-unmatched`;
/// the file step looks up `normalize_input` only -> `file-unmatched`.
#[test]
fn git_top_relative_file_equals_workspace_relative() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    let (base, code) = digest(&ws, &["--file", "src/posting.al"], None);
    assert_posting_file(&base, code, "precondition");
    for spelling in [
        "Cloud/src/posting.al",
        "./Cloud/src/posting.al",
        "Cloud/SRC/POSTING.AL",
    ] {
        let (doc, code) = digest(&ws, &["--file", spelling], None);
        assert_posting_file(&doc, code, spelling);
        assert_eq!(entries(&doc), entries(&base), "{spelling}");
    }
    let changed = "Cloud/src/posting.al,Cloud/src/posting.al";
    assert!(!t.path().join(changed).exists(), "precondition: not a path");
    let (stdout, stderr, code) =
        digest_raw_in(Some(t.path()), &ws, &["--changed", changed], None, "json");
    let doc: Value = serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stderr}"));
    assert_posting_file(&doc, code, "--changed");
    assert_eq!(entries(&doc), entries(&base), "--changed");
}

/// #339 A2. A `--file` naming a workspace file both as written and below the
/// git top is `file-ambiguous` (JSON and human), gives no roots and does not
/// stop another input; each `ws:` candidate picks its one file.
///
/// Mutations: `Ambiguous` maps to the first reading -> roots, no diagnostic;
/// a `ws:` input goes through `match_path` -> see `diff_root_reads_file_inputs`.
#[test]
fn file_naming_two_files_is_ambiguous() {
    let t = tempfile::tempdir().unwrap();
    let ws = ambiguous_ws(t.path());
    let both = ["ws:Cloud/src/posting.al", "ws:src/posting.al"];
    let file = ["--file", "Cloud/src/posting.al"];
    let (doc, code) = digest(&ws, &file, None);
    assert_eq!(diags(&doc), vec![file_ambiguous(&both)], "{doc}");
    assert!(roots(&doc).is_empty(), "{doc}");
    assert_eq!(code, 2, "{doc}");

    let (stdout, stderr, code) = digest_raw_as(&ws, &file, None, "human");
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert_eq!(
        after_header(&stdout),
        "digest: no changed roots resolved\nchanged-roots: file-ambiguous Cloud/src/posting.al (candidates: ws:Cloud/src/posting.al, ws:src/posting.al); pass one candidate as --file, or --diff-root <folder> to read paths relative to <folder>\n",
        "{stderr}"
    );

    // A bare `PostSalesDoc` is itself ambiguous here (the copy declares it).
    let mut mixed = file.to_vec();
    mixed.extend(["--routine", "D8PostingChain::PostSalesDoc"]);
    let (doc, code) = digest(&ws, &mixed, None);
    assert_eq!(diags(&doc), vec![file_ambiguous(&both)], "{doc}");
    assert_eq!(roots(&doc), vec!["PostSalesDoc"], "{doc}");
    let e = entry(&doc, "PostSalesDoc");
    assert_eq!(
        e["routine"]["objectDisplay"], "Codeunit D8PostingChain",
        "{doc}"
    );
    assert_eq!(code, 0, "{doc}");

    for (id, object) in [
        ("ws:Cloud/src/posting.al", "Codeunit D8PostingChainCopy"),
        ("ws:src/posting.al", "Codeunit D8PostingChain"),
    ] {
        let (doc, code) = digest(&ws, &["--file", id], None);
        assert_posting_file(&doc, code, id);
        let e = entry(&doc, "PostSalesDoc");
        assert_eq!(e["routine"]["objectDisplay"], object, "{id}: {doc}");
    }

    if !case_sensitive(t.path()) {
        println!("skipped the case-distinct units: the file system folds case");
        return;
    }
    write(
        &ws.join("src/Posting.al"),
        &posting_copy(50196, "D8PostingChainCopy3"),
    );
    let (doc, code) = digest(&ws, &file, None);
    assert_eq!(
        diags(&doc),
        vec![file_ambiguous(&[
            "ws:Cloud/src/posting.al",
            "ws:src/Posting.al",
            "ws:src/posting.al",
        ])],
        "{doc}"
    );
    assert!(roots(&doc).is_empty(), "{doc}");
    assert_eq!(code, 2, "{doc}");

    // W1: a `ws:` id picks its one unit exactly, though both share a key.
    for (id, object) in [
        ("ws:src/Posting.al", "Codeunit D8PostingChainCopy3"),
        ("ws:src/posting.al", "Codeunit D8PostingChain"),
    ] {
        let (doc, code) = digest(&ws, &["--file", id], None);
        assert_posting_file(&doc, code, id);
        let e = entry(&doc, "PostSalesDoc");
        assert_eq!(e["routine"]["objectDisplay"], object, "{id}: {doc}");
        assert_eq!(anchor(e).0, id, "{id}: {doc}");
    }

    // W11: an id naming a table-only file is unmatched; it never falls back to
    // its routine-bearing case sibling.
    write(
        &ws.join("src/Posting.al"),
        "table 50196 D8OnlyTable\n{\n    fields\n    {\n        field(1; \"No.\"; Code[20]) { }\n    }\n}\n",
    );
    let (doc, code) = digest(&ws, &["--file", "ws:src/Posting.al"], None);
    assert_eq!(diags(&doc), file_unmatched("ws:src/Posting.al"), "{doc}");
    assert!(roots(&doc).is_empty(), "{doc}");
    assert_eq!(code, 2, "{doc}");
}

/// #339 W2. A `ws:` id that names no unit is read as a path: a workspace
/// folder literally named `ws:Cloud`, with `--diff-root` its parent, resolves
/// `--file ws:Cloud/src/posting.al` as the diff path does (#77 F1). Skips
/// where `:` cannot be in a folder name.
///
/// Mutation: no `match_path` fallback for an id -> `file-unmatched`.
#[cfg(unix)]
#[test]
fn ws_named_folder_resolves_under_diff_root() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws:Cloud");
    if std::fs::create_dir_all(&ws).is_err() {
        return;
    }
    d8_workspace(&ws, &d8_posting());
    let (doc, code) = digest(
        &ws,
        &[
            "--diff-root",
            arg(t.path()),
            "--file",
            "ws:Cloud/src/posting.al",
        ],
        None,
    );
    assert_posting_file(&doc, code, "ws:Cloud folder");
}

/// #339 A2 (table only). Ambiguity is decided by the workspace's FILES, as
/// for a diff (#77 `table_only_reading_still_ambiguous`).
///
/// Mutation: `match_path` keeps only readings whose file holds a routine ->
/// the stripped reading alone roots the posting routines.
#[test]
fn table_only_file_reading_still_ambiguous() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    write(
        &ws.join("Cloud/src/posting.al"),
        "table 50197 D8OnlyTable\n{\n    fields\n    {\n        field(1; \"No.\"; Code[20]) { }\n    }\n}\n",
    );
    let (doc, code) = digest(&ws, &["--file", "Cloud/src/posting.al"], None);
    assert_eq!(
        diags(&doc),
        vec![file_ambiguous(&[
            "ws:Cloud/src/posting.al",
            "ws:src/posting.al"
        ])],
        "{doc}"
    );
    assert!(roots(&doc).is_empty(), "{doc}");
    assert_eq!(code, 2, "{doc}");
}

/// #339 A3(a). With `--diff-root`, a plain file path is read relative to it
/// only (one rule for every changed path); a `ws:` id is read as written. In
/// a mixed run, the workspace-relative `--file` is now unmatched while the
/// diff still roots.
///
/// Mutations: the lone check stays `!has_diff` -> exit 3; a `ws:` input goes
/// through `match_path` -> `file-unmatched` on `ws:src/posting.al`.
#[test]
fn diff_root_reads_file_inputs() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    let repo = t.path().join("repo");
    let root = ["--diff-root", arg(&repo)];
    let with = |file: &'static str| [root[0], root[1], "--file", file];
    for file in ["Cloud/src/posting.al", "ws:src/posting.al"] {
        let (doc, code) = digest(&ws, &with(file), None);
        assert_posting_file(&doc, code, file);
    }
    let (doc, code) = digest(&ws, &with("src/posting.al"), None);
    assert_eq!(diags(&doc), file_unmatched("src/posting.al"), "{doc}");
    assert!(roots(&doc).is_empty(), "{doc}");
    assert_eq!(code, 2, "{doc}");

    let diff = git_line9("Cloud/src/subscriber.al");
    let (doc, code) = digest(&ws, &with("src/posting.al"), Some(&diff));
    assert_eq!(diags(&doc), file_unmatched("src/posting.al"), "{doc}");
    assert_eq!(roots(&doc), vec!["HandlePosted"], "{doc}");
    assert_eq!(code, 0, "{doc}");
    let (doc, code) = digest(&ws, &with("Cloud/src/posting.al"), Some(&diff));
    assert!(diags(&doc).is_empty(), "{doc}");
    assert_eq!(
        roots(&doc),
        vec!["HandlePosted", "OnAfterPostSalesDoc", "PostSalesDoc"],
        "{doc}"
    );
    assert_eq!(code, 0, "{doc}");
}

/// #339 A3(b). With no `.git` above the workspace, file paths stay
/// workspace-relative, as before.
#[test]
fn file_inputs_without_git_are_workspace_relative() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("Cloud");
    d8_workspace(&ws, &d8_posting());
    let (doc, code) = digest(&ws, &["--file", "Cloud/src/posting.al"], None);
    assert_eq!(diags(&doc), file_unmatched("Cloud/src/posting.al"), "{doc}");
    assert_eq!(code, 2, "{doc}");
    let (doc, code) = digest(&ws, &["--file", "src/posting.al"], None);
    assert_posting_file(&doc, code, "workspace-relative");
}

/// #339 A3(c). A `--diff-root` that is a regular file, with file inputs only,
/// reaches #77's validation: exit 3, `is not a folder`.
///
/// Mutation: the lone check stays `!has_diff` -> `needs a diff` instead.
#[test]
fn diff_root_file_with_file_inputs_is_exit_3() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    write(&t.path().join("file"), "x");
    let (_, stderr, code) = digest_raw(
        &ws,
        &[
            "--diff-root",
            arg(&t.path().join("file")),
            "--file",
            "src/posting.al",
        ],
        None,
    );
    assert_eq!(code, 3, "{stderr}");
    assert!(stderr.contains("is not a folder"), "{stderr}");
}

/// #339 A3(e). A file input keeps its whole-file roots when the same file's
/// diff section has a rejected hunk header (#72 vetoes diff-derived roots
/// only); with a healthy diff of that file, its roots are the file's set, once.
#[test]
fn file_input_with_a_diff_of_the_same_file() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    let file = ["--file", "src/posting.al"];
    let bad = format!("{POSTING_PAIR}@@ garbage @@\n{LINE9_BODY}");
    let (doc, code) = digest(&ws, &file, Some(&bad));
    assert_eq!(roots(&doc), POSTING_ROUTINES, "{doc}");
    assert_malformed_error_of(&doc, "src/posting.al", "rejected header");
    assert_eq!(diags(&doc).len(), 1, "{doc}");
    assert_eq!(code, 0, "{doc}");

    let (base, _) = digest(&ws, &file, None);
    let (doc, code) = digest(&ws, &file, Some(&git_line9("src/posting.al")));
    assert_posting_file(&doc, code, "healthy diff");
    assert_eq!(entries(&doc), entries(&base), "{doc}");
}

/// #339 A3(f). Under the git top, a wrong-case prefix folder stays
/// `file-unmatched` (a stated limit). An absolute path to a workspace file
/// resolves since #363 (`absolute_file_input_resolves_in_every_root_mode`).
#[test]
fn file_input_boundaries_under_git_top() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    let file = "cloud/src/posting.al";
    let (doc, code) = digest(&ws, &["--file", file], None);
    assert_eq!(diags(&doc), file_unmatched(file), "{doc}");
    assert!(roots(&doc).is_empty(), "{doc}");
    assert_eq!(code, 2, "{doc}");
}

/// #339 A4. A batch decides the path root for a file-only job as standalone
/// does: in the parent (a one-job manifest) and in a worker (batch 0 of two),
/// next to a worker job with an explicit `--diff-root`.
///
/// Mutation: the batch path keeps `has_diff()` -> the batch job is
/// `file-unmatched` while standalone resolves.
#[test]
fn batch_decides_the_root_for_file_only_jobs() {
    use crate::cli_batch_plan::{assert_each_standalone, batch};
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    let repo = t.path().join("repo");
    let file_only = digest_argv(&ws, &["--file", "Cloud/src/posting.al"]);
    let run = batch(std::slice::from_ref(&file_only));
    assert_each_standalone(&run, std::slice::from_ref(&file_only), None);
    assert_eq!(run.lines()[0]["exit"], 0, "{:?}", run.lines());

    let explicit = digest_argv(
        &ws,
        &["--diff-root", arg(&repo), "--file", "Cloud/src/posting.al"],
    );
    let routine = digest_argv(&ws, &["--routine", "HandlePosted"]);
    assert_eq!(
        batches_as_standalone(t.path(), &[vec![file_only, explicit], vec![routine]], None),
        vec![Some(0), Some(0), Some(0)],
    );
}

// #362: a `--changed` value with a `.al` entry is a file input wherever the
// command runs; only a value with no `.al` entry is asked whether it exists.

/// [`digest`] run from `cwd`.
fn digest_in(cwd: &Path, ws: &Path, args: &[&str]) -> (Value, i32) {
    let (stdout, stderr, code) = digest_raw_in(Some(cwd), ws, args, None, "json");
    let doc: Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("{e}: stdout={stdout} stderr={stderr}"));
    (doc, code)
}

/// #362 T1 (and probe R4). `--changed Cloud/src/posting.al` run from the git
/// top, where that path exists, resolves like `--file`; so does `--changed
/// src/posting.al` run from the workspace itself.
///
/// Mutation: test `exists` before the `.al` entry -> both read the source as
/// diff text: no roots, no diagnostic, exit 2.
#[test]
fn changed_al_path_is_a_file_wherever_run() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    let repo = t.path().join("repo");
    assert!(repo.join("Cloud/src/posting.al").is_file(), "precondition");
    let (base, code) = digest_in(&repo, &ws, &["--file", "Cloud/src/posting.al"]);
    assert_posting_file(&base, code, "--file from the git top");
    let (doc, code) = digest_in(&repo, &ws, &["--changed", "Cloud/src/posting.al"]);
    assert_posting_file(&doc, code, "--changed from the git top");
    assert_eq!(entries(&doc), entries(&base), "--changed from the git top");

    assert!(ws.join("src/posting.al").is_file(), "precondition");
    let (doc, code) = digest_in(&ws, &ws, &["--changed", "src/posting.al"]);
    assert_posting_file(&doc, code, "--changed from the workspace");
    assert_eq!(
        entries(&doc),
        entries(&base),
        "--changed from the workspace"
    );
}

/// #362 T2. An existing `.diff` or `.patch` path is still a diff: given
/// absolute, and given relative from its own folder.
///
/// Mutation: read every existing path as file inputs -> `file-unmatched`.
#[test]
fn changed_diff_path_is_still_a_diff() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    let dir = t.path().join("diffs");
    write(&dir.join("change.diff"), &git_line9("src/posting.al"));
    write(&dir.join("change.patch"), &git_line9("src/posting.al"));
    let abs = dir.join("change.diff");
    let (doc, code) = digest(&ws, &["--changed", arg(&abs)], None);
    assert_posting_root(&doc, code, "absolute .diff");
    let (doc, code) = digest_in(&dir, &ws, &["--changed", "change.patch"]);
    assert_posting_root(&doc, code, "relative .patch");
}

/// #362 T3. An existing `.al` file that is no workspace file is
/// `file-unmatched`, not silently empty.
///
/// Mutation: test `exists` first -> no diagnostic at all.
#[test]
fn changed_existing_non_workspace_al_is_unmatched() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    write(&t.path().join("other.al"), "codeunit 50999 Other {}\n");
    let (doc, code) = digest_in(t.path(), &ws, &["--changed", "other.al"]);
    assert_eq!(diags(&doc), file_unmatched("other.al"), "{doc}");
    assert!(roots(&doc).is_empty(), "{doc}");
    assert_eq!(code, 2, "{doc}");
}

/// #362 T8. A batch run from the git top reads `--changed
/// Cloud/src/posting.al` as standalone does, in the parent (the last batch)
/// and in a worker (the first), and both resolve.
///
/// Mutation: let the pinned existence decide first -> every run exits 2 (the
/// standalone runs too, so the exits catch it, not the equality).
#[test]
fn batch_reads_a_changed_al_path_as_standalone() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    let repo = t.path().join("repo");
    assert!(repo.join("Cloud/src/posting.al").is_file(), "precondition");
    let job = || digest_argv(&ws, &["--changed", "Cloud/src/posting.al"]);
    assert_eq!(
        batches_as_standalone(t.path(), &[vec![job()], vec![job()]], Some(&repo)),
        vec![Some(0), Some(0)],
    );
}

// ---------------------------------------------------------------------------
// #363: an absolute path below the workspace names that file, in every root
// mode and for every changed path (file inputs, diff headers, `Only in`, the
// malformed-record veto), in digest, explain, tests and impact, on every
// route. Spec `docs/superpowers/specs/2026-11-10-issue-363-absolute-paths.md`
// §7, rows A1-A11 (A8b and A8d, `impact --base`, are in `cli_impact_base`).
// Every absolute path is built from the test's temporary folder.
// ---------------------------------------------------------------------------

/// Line 9 of the d8 `posting.al` (inside `PostSalesDoc`), as the post-change
/// text of a one-line change.
const LINE9_TEXT: &str = "        Header.\"Status Posted\" := true;";

/// `<ws>/src/posting.al`, absolute when `ws` is (every caller's is).
fn abs_posting(ws: &Path) -> String {
    arg(&ws.join("src/posting.al")).to_string()
}

/// A plain `diff -u` record whose `---` and `+++` headers are both `path`.
fn record(path: &str, hunk: &str) -> String {
    format!("--- {path}\n+++ {path}\n{hunk}")
}

/// A record of `path` whose hunk header the parser rejects (#72).
fn malformed(path: &str) -> String {
    record(path, &format!("@@ garbage @@\n{LINE9_BODY}"))
}

/// #363 A1. `--file <ws-abs>/src/posting.al` roots `src/posting.al`'s routines
/// in every root mode, with the entries of that mode's relative baseline: under
/// the git top (`repo_ws`) and with no `.git` (the workspace root) against
/// `--file src/posting.al`; with `--diff-root <t>/repo` (explicit, S1) against
/// `--file Cloud/src/posting.al`. So does `--changed <ws-abs>/src/posting.al`,
/// and `--file <ws-abs>/src/posting.al` with the workspace passed relative
/// (`repo/Cloud`, run from `<t>`).
///
/// Mutation: `path_readings` drops the anchor reading -> `file_unmatched(<abs>)`.
#[test]
fn absolute_file_input_resolves_in_every_root_mode() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    let abs = abs_posting(&ws);
    let repo = t.path().join("repo");
    let plain = t.path().join("plain/Cloud");
    d8_workspace(&plain, &d8_posting());
    let plain_abs = abs_posting(&plain);
    let explicit = ["--diff-root", arg(&repo)];
    let cases = [
        (
            ws.as_path(),
            vec!["--file", "src/posting.al"],
            vec!["--file", abs.as_str()],
            "git top",
        ),
        (
            plain.as_path(),
            vec!["--file", "src/posting.al"],
            vec!["--file", plain_abs.as_str()],
            "no .git",
        ),
        (
            ws.as_path(),
            vec![explicit[0], explicit[1], "--file", "Cloud/src/posting.al"],
            vec![explicit[0], explicit[1], "--file", abs.as_str()],
            "--diff-root",
        ),
    ];
    for (w, relative, absolute, mode) in &cases {
        let (base, code) = digest(w, relative, None);
        assert_posting_file(&base, code, &format!("precondition, {mode}"));
        let (doc, code) = digest(w, absolute, None);
        assert_posting_file(&doc, code, mode);
        assert_eq!(entries(&doc), entries(&base), "{mode}");
    }

    let (base, _) = digest(&ws, &["--file", "src/posting.al"], None);
    let (doc, code) = digest(&ws, &["--changed", abs.as_str()], None);
    assert_posting_file(&doc, code, "--changed");
    assert_eq!(entries(&doc), entries(&base), "--changed");
    let (doc, code) = digest_in(t.path(), Path::new("repo/Cloud"), &["--file", abs.as_str()]);
    assert_posting_file(&doc, code, "relative workspace");
    assert_eq!(entries(&doc), entries(&base), "relative workspace");
}

/// #363 A2. What is not below the workspace stays `file-unmatched` (no roots,
/// exit 2): a real copy of the file at `<t>/other/Cloud/src/posting.al` (the
/// workspace's depth, so only the anchor's folder names tell them apart), the
/// workspace file spelled through `..` (`<ws-abs>/src/../src/posting.al`: `..`
/// is never cancelled, #76), and the workspace folder itself (no rest below
/// the anchor).
///
/// Mutation: match an absolute path on its tail, or on the anchor's depth
/// without its folder names -> the copy resolves.
#[test]
fn absolute_path_outside_the_workspace_stays_unmatched() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    let other = t.path().join("other/Cloud");
    write(&other.join("src/posting.al"), &d8_posting());
    let copy = abs_posting(&other);
    let dotted = format!("{}/src/../src/posting.al", arg(&ws));
    for file in [copy.as_str(), dotted.as_str(), arg(&ws)] {
        let (doc, code) = digest(&ws, &["--file", file], None);
        assert_eq!(diags(&doc), file_unmatched(file), "{file}: {doc}");
        assert!(roots(&doc).is_empty(), "{file}: {doc}");
        assert_eq!(code, 2, "{file}: {doc}");
    }
}

/// #363 A3. A symlinked workspace (`<t>/link/Cloud`, `link` -> `repo`) has two
/// anchors, the spelling it was given and its real path: `--file` through
/// each resolves `src/posting.al`'s routines with the relative run's entries.
///
/// Mutation: drop the canonical anchor (`anchors_of(lexical, None)`) -> the
/// real spelling is `file-unmatched`.
#[cfg(unix)]
#[test]
fn symlinked_workspace_resolves_its_link_and_real_spellings() {
    let t = tempfile::tempdir().unwrap();
    repo_ws(t.path());
    std::os::unix::fs::symlink("repo", t.path().join("link")).unwrap();
    let ws = t.path().join("link/Cloud");
    let real = std::fs::canonicalize(t.path().join("repo/Cloud")).unwrap();
    let (link_abs, real_abs) = (abs_posting(&ws), abs_posting(&real));
    assert_ne!(link_abs, real_abs, "precondition: two spellings");
    let (base, code) = digest(&ws, &["--file", "src/posting.al"], None);
    assert_posting_file(&base, code, "precondition");
    for file in [link_abs.as_str(), real_abs.as_str()] {
        let (doc, code) = digest(&ws, &["--file", file], None);
        assert_posting_file(&doc, code, file);
        assert_eq!(entries(&doc), entries(&base), "{file}");
    }
}

/// #363 A4. A diff whose `---` and `+++` headers are both
/// `<ws-abs>/src/posting.al` (as `diff -u /abs/a /abs/b` writes them; plain and
/// with GNU's timestamp) roots exactly `PostSalesDoc`, no diagnostic, exit 0,
/// with the relative-header diff's entries.
///
/// Mutation: apply the anchors to file inputs only (not to diff paths) ->
/// `diff-file-unmatched` on the absolute path.
#[test]
fn absolute_diff_headers_resolve() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    let abs = abs_posting(&ws);
    let (rel, code) = digest(&ws, &[], Some(&record("src/posting.al", D8_POSTING_HUNK)));
    assert_posting_root(&rel, code, "precondition");
    let stamped = format!(
        "--- {abs}\t2026-10-21 13:02:30.262374453 +0000\n+++ {abs}\t2026-10-21 13:02:06.656738697 +0000\n{D8_POSTING_HUNK}"
    );
    for diff in [record(&abs, D8_POSTING_HUNK), stamped] {
        let (doc, code) = digest(&ws, &[], Some(&diff));
        assert_posting_root(&doc, code, &diff);
        assert_eq!(entries(&doc), entries(&rel), "{diff}");
    }
}

/// #363 A5 (S3). Absolute `Only in` paths. `Only in <ws-abs>/src:
/// subscriber.al` (a workspace file) roots its routine `HandlePosted`, no
/// diagnostic, exit 0. The workspace's `src` folder, the workspace itself and
/// its parent (`Only in <ws-abs>: src`, `Only in <t>/repo: Cloud`, `Only in
/// <t>: repo`) hold workspace files, so they keep #353's `diff-file-unmatched`
/// (their roots lost, the existing limit); a folder beside them (`Only in
/// <t>/elsewhere: x`) is `diff-file-not-al`. In diff order, exit 2.
///
/// Mutation: drop the anchor branch of `holds_workspace_files` ->
/// `diff-file-not-al` for `<t>/repo/Cloud` and `<t>/repo`.
#[test]
fn absolute_only_in_paths_read_through_the_anchor() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    let repo = t.path().join("repo");
    let (w, r, top) = (arg(&ws), arg(&repo), arg(t.path()));
    let only = format!("Only in {w}/src: subscriber.al\n");
    let (doc, code) = digest(&ws, &[], Some(&only));
    assert!(diags(&doc).is_empty(), "{only}: {doc}");
    assert_eq!(roots(&doc), vec!["HandlePosted"], "{only}: {doc}");
    assert_eq!(code, 0, "{only}: {doc}");

    let elsewhere = format!("{top}/elsewhere");
    let lines = [
        (w, "src"),
        (r, "Cloud"),
        (top, "repo"),
        (elsewhere.as_str(), "x"),
    ];
    let diff: String = lines
        .iter()
        .map(|(dir, name)| format!("Only in {dir}: {name}\n"))
        .collect();
    let files: Vec<String> = lines
        .iter()
        .map(|(dir, name)| format!("{dir}/{name}"))
        .collect();
    let (doc, code) = digest(&ws, &[], Some(&diff));
    assert_eq!(
        diags(&doc),
        kinds_on(&[
            ("diff-file-unmatched", files[0].as_str()),
            ("diff-file-unmatched", files[1].as_str()),
            ("diff-file-unmatched", files[2].as_str()),
            ("diff-file-not-al", files[3].as_str()),
        ]),
        "{diff}: {doc}"
    );
    assert!(roots(&doc).is_empty(), "{diff}: {doc}");
    assert_eq!(code, 2, "{diff}: {doc}");
}

/// #363 A6 (I3). digest's malformed-record veto reads the record's absolute
/// path through the anchor: a malformed record on `<ws-abs>/src/posting.al`
/// and a healthy one on `src/posting.al`, in both orders, give no roots and the
/// one parse error (naming the absolute spelling), exit 2.
///
/// Precondition: the healthy record alone roots `PostSalesDoc`.
/// Mutation: the poison set is read without the anchors -> the healthy
/// record's `PostSalesDoc` appears.
#[test]
fn absolute_malformed_record_vetoes_the_relative_one() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    let abs = abs_posting(&ws);
    let healthy = one_line_diff("src/posting.al", 9, LINE9_TEXT);
    let (doc, code) = digest(&ws, &[], Some(&healthy));
    assert_posting_root(&doc, code, "precondition");
    let bad = malformed(&abs);
    for diff in [format!("{bad}{healthy}"), format!("{healthy}{bad}")] {
        let (doc, code) = digest(&ws, &[], Some(&diff));
        assert_malformed_error_of(&doc, &abs, &diff);
        assert_eq!(diag_kinds(&doc), vec!["diff-parse-error"], "{diff}: {doc}");
        assert!(roots(&doc).is_empty(), "{diff}: {doc}");
        assert_eq!(code, 2, "{diff}: {doc}");
    }
}

/// #363 A7. A batch reads `--file <ws-abs>/src/posting.al` as standalone does:
/// a one-batch manifest (its job runs in the parent) and a two-batch manifest
/// (every batch runs in a worker, the decision shipped with its
/// `pathAnchors`), each job equal to its standalone run, exit 0.
///
/// Mutation: the worker drops the shipped anchors (`decision_from_wire(root,
/// &[])` in `run_worker`) -> the worker jobs are `file-unmatched` (exit 2)
/// while standalone resolves.
#[test]
fn batch_reads_an_absolute_file_as_standalone() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    let abs = abs_posting(&ws);
    let job = || digest_argv(&ws, &["--file", abs.as_str()]);
    let (one, two) = (t.path().join("one"), t.path().join("two"));
    std::fs::create_dir_all(&one).unwrap();
    std::fs::create_dir_all(&two).unwrap();
    assert_eq!(
        batches_as_standalone(&one, &[vec![job()]], None),
        vec![Some(0)],
        "the parent"
    );
    assert_eq!(
        batches_as_standalone(&two, &[vec![job()], vec![job()]], None),
        vec![Some(0), Some(0)],
        "the workers"
    );
}

/// `alsem impact <ws> --diff <diff> --no-tests --format json` -> (doc, exit).
fn impact_json(ws: &Path, diff: &str) -> (Value, i32) {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("change.diff");
    std::fs::write(&p, diff).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("impact")
        .arg(ws)
        .arg("--diff")
        .arg(&p)
        .args(["--no-tests", "--format", "json"])
        .output()
        .expect("spawn alsem");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let doc: Value = serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!(
            "{e}: stdout={stdout} stderr={}",
            String::from_utf8_lossy(&out.stderr)
        )
    });
    (doc, out.status.code().unwrap_or(-1))
}

/// The routine names (after the last `::`) of an impact answer's roots, sorted.
fn impact_roots(doc: &Value) -> Vec<String> {
    let mut r: Vec<String> = doc["roots"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let display = r["display"].as_str().unwrap();
            display.rsplit("::").next().unwrap().to_string()
        })
        .collect();
    r.sort();
    r
}

/// #363 A8. `impact <ws> --diff` with absolute headers accounts the hunk to
/// `PostSalesDoc` as the relative-header diff does: the same roots and line
/// totals, nothing unmapped, exit 0.
///
/// Mutation: `account` ignores the anchors (reads with
/// `PathRoot::from(root.root.clone())`) -> the file is unmapped
/// (`not-in-workspace`), no root.
#[test]
fn impact_accounts_absolute_diff_headers() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    let (rel, code) = impact_json(&ws, &record("src/posting.al", D8_POSTING_HUNK));
    assert_eq!(code, 0, "precondition: {rel}");
    assert_eq!(
        impact_roots(&rel),
        vec!["PostSalesDoc"],
        "precondition: {rel}"
    );
    let (doc, code) = impact_json(&ws, &record(&abs_posting(&ws), D8_POSTING_HUNK));
    assert_eq!(code, 0, "{doc}");
    assert_eq!(impact_roots(&doc), vec!["PostSalesDoc"], "{doc}");
    let totals = |d: &Value| d["input"]["accounting"]["totals"].clone();
    assert_eq!(totals(&doc), totals(&rel), "{doc}");
    assert_eq!(totals(&doc)["unmapped"]["total"], 0, "{doc}");
}

/// #363 A8c (N3, sol r3). impact's veto reads paths as digest's does: by every
/// key a malformed record's path names, not by its spelling.
/// (a) The shared-key cases, as digest (A6, #76 T4): a malformed
/// `<ws-abs>/src/posting.al` or `./src/posting.al` record vetoes a healthy
/// `src/posting.al` record, in both orders.
/// (b) impact only (digest has no `old_path` veto, so no parity is claimed): a
/// rename `src/subscriber.al` -> `src/posting.al` with a hunk is vetoed by a
/// malformed record naming its OLD file as `./src/subscriber.al` or
/// `<ws-abs>/src/subscriber.al` (the malformed record first: a plain record
/// after a `diff --git` section is not what this pins).
/// Vetoed: nothing in a routine body, the healthy record's two lines unmapped
/// as `diff-parse-error`; in (a) also no root. (b) asserts no root count: the
/// roots come from digest's resolver, which keeps the rename's new file (as on
/// master with a raw-spelled old path).
///
/// Preconditions: the healthy record alone, and the rename alone, each root
/// `PostSalesDoc`.
/// Mutation: veto by the raw spelling again (`poisoned_raw` only) -> the
/// healthy record and the rename are accounted (`PostSalesDoc`).
#[test]
fn impact_vetoes_by_every_key_a_malformed_record_names() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    let healthy = one_line_diff("src/posting.al", 9, LINE9_TEXT);
    let rename = format!(
        "diff --git a/src/subscriber.al b/src/posting.al\nsimilarity index 90%\nrename from src/subscriber.al\nrename to src/posting.al\n--- a/src/subscriber.al\n+++ b/src/posting.al\n@@ -9,1 +9,1 @@\n-x\n+{LINE9_TEXT}\n"
    );
    for alone in [&healthy, &rename] {
        let (doc, code) = impact_json(&ws, alone);
        assert_eq!(code, 0, "precondition {alone}: {doc}");
        assert_eq!(
            impact_roots(&doc),
            vec!["PostSalesDoc"],
            "precondition {alone}: {doc}"
        );
    }
    let bad_abs = malformed(&abs_posting(&ws));
    let bad_dot = malformed("./src/posting.al");
    let diffs = [
        (format!("{bad_abs}{healthy}"), true),
        (format!("{healthy}{bad_abs}"), true),
        (format!("{bad_dot}{healthy}"), true),
        (format!("{healthy}{bad_dot}"), true),
        (
            format!("{}{rename}", malformed("./src/subscriber.al")),
            false,
        ),
        (
            format!("{}{rename}", malformed(arg(&ws.join("src/subscriber.al")))),
            false,
        ),
    ];
    for (diff, no_roots) in &diffs {
        let (doc, _) = impact_json(&ws, diff);
        if *no_roots {
            assert!(impact_roots(&doc).is_empty(), "{diff}: {doc}");
        }
        let totals = &doc["input"]["accounting"]["totals"];
        assert_eq!(totals["routineBody"], 0, "{diff}: {doc}");
        assert_eq!(
            totals["unmapped"]["byReason"]["diff-parse-error"], 2,
            "{diff}: {doc}"
        );
    }
}

/// #363 §5 (sol code r1). `--path-anchor` is the base part's only: every other
/// part refuses it with the usage error (exit 3), including the parts that
/// never read the path decision (`--part up`, `--part main --file`).
///
/// Mutation: drop `plan_impact`'s refusal -> both parts run (exit 0).
#[test]
fn path_anchor_is_refused_outside_the_base_part() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    let parts: [&[&str]; 2] = [
        &["--part", "up", "--root-id=x"],
        &["--part", "main", "--file", "src/posting.al"],
    ];
    for part in parts {
        let mut args = vec!["impact"];
        args.extend_from_slice(part);
        args.extend(["--path-anchor=/bogus", "--", arg(&ws)]);
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args(&args)
            .output()
            .expect("spawn alsem");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.status.code(), Some(3), "{args:?}: {text}");
        assert!(
            text.contains("--path-anchor is internal"),
            "{args:?}: {text}"
        );
    }
}

/// #363 (sol code r1). A malformed record vetoes only the workspace files its
/// path names, in impact's accounting as in digest: `<ws-abs>/Cloud/src/posting.al`
/// reads (through the anchor) to `cloud/src/posting.al`, which names no file;
/// the healthy `Cloud/src/posting.al` record reads to that same key AND (below
/// the git top) to `src/posting.al`. Both keep `PostSalesDoc`, and impact
/// accounts the two lines to its body.
///
/// Mutation: the accounting veto keeps readings that name no file -> impact's
/// two lines are `diff-parse-error`.
#[test]
fn a_reading_that_names_no_file_vetoes_nothing() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    let healthy = one_line_diff("Cloud/src/posting.al", 9, LINE9_TEXT);
    let diff = format!(
        "{}{healthy}",
        malformed(arg(&ws.join("Cloud/src/posting.al")))
    );
    let (doc, _) = digest(&ws, &[], Some(&diff));
    assert_eq!(roots(&doc).len(), 1, "digest: {doc}");
    let (doc, _) = impact_json(&ws, &diff);
    assert_eq!(impact_roots(&doc), vec!["PostSalesDoc"], "{doc}");
    let totals = &doc["input"]["accounting"]["totals"];
    assert_eq!(totals["routineBody"], 2, "{doc}");
    assert_eq!(totals["unmapped"]["total"], 0, "{doc}");
}

/// `alsem <args>` -> (stdout as JSON, exit).
fn alsem_json(args: &[&str]) -> (Value, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .output()
        .expect("spawn alsem");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let doc: Value = serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!(
            "{args:?}: {e}: stdout={stdout} stderr={}",
            String::from_utf8_lossy(&out.stderr)
        )
    });
    (doc, out.status.code().unwrap_or(-1))
}

/// #363 A9 (I2). `explain --diff` and `tests --diff` read absolute headers
/// through their decision's anchors: each names the changed routine
/// (`PostSalesDoc`) its relative-header run names, with the same diagnostics
/// and exit.
///
/// Mutation: the explain (or tests) call site builds its `PathRoot` with no
/// anchors -> the absolute header is unmatched: no card (no changed routine).
#[test]
fn explain_and_tests_diff_read_absolute_headers() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    let (rel, abs) = (
        t.path().join("diffs/rel.diff"),
        t.path().join("diffs/abs.diff"),
    );
    write(&rel, &record("src/posting.al", D8_POSTING_HUNK));
    write(&abs, &record(&abs_posting(&ws), D8_POSTING_HUNK));
    let run = |command: &str, diff: &Path| {
        alsem_json(&[command, arg(&ws), "--diff", arg(diff), "--format", "json"])
    };

    let cards = |d: &Value| -> Vec<Value> {
        d["cards"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["routine"].clone())
            .collect()
    };
    let (want, want_code) = run("explain", &rel);
    assert_eq!(want_code, 0, "precondition: {want}");
    assert_eq!(cards(&want).len(), 1, "precondition: {want}");
    assert!(
        cards(&want)[0].to_string().contains("PostSalesDoc"),
        "precondition: {want}"
    );
    let (got, code) = run("explain", &abs);
    assert_eq!(cards(&got), cards(&want), "explain: {got}");
    assert_eq!(got["diagnostics"], want["diagnostics"], "explain: {got}");
    assert_eq!(code, want_code, "explain: {got}");

    let (want, want_code) = run("tests", &rel);
    assert!(
        want["changed"].to_string().contains("PostSalesDoc"),
        "precondition: {want}"
    );
    let (got, code) = run("tests", &abs);
    assert_eq!(got["changed"], want["changed"], "tests: {got}");
    assert_eq!(got["diagnostics"], want["diagnostics"], "tests: {got}");
    assert_eq!(code, want_code, "tests: {got}");
}

/// #363 A10 (I2, sol r2). Every front end carries the anchors. The CLI run of
/// `digest <ws> --file <ws-abs>/src/posting.al --deterministic` roots the
/// file's routines on its own, exit 0; `engine-ask -- <that argv>` (its
/// decision shipped in `Decisions.pathAnchors`) prints the same stdout and
/// stderr with the same exit; and the MCP `alsem_digest` with `files:
/// [<ws-abs>/src/posting.al]` (`CliDecide`) answers the CLI's own bytes and
/// exit for the argv it builds (`--format json --deterministic
/// --surface=mcp`).
///
/// Mutation: a front end sends no `pathAnchors` (`decision_to_wire` returns
/// none) -> `file-unmatched`, exit 2, through engine-ask and MCP.
#[test]
fn engine_routes_carry_the_anchors() {
    let t = tempfile::tempdir().unwrap();
    let ws = repo_ws(t.path());
    let abs = abs_posting(&ws);
    let w = arg(&ws);
    let (doc, code) = digest(&ws, &["--file", abs.as_str()], None);
    assert_posting_file(&doc, code, "the CLI on its own");

    let run = |argv: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args(argv)
            .output()
            .expect("spawn alsem");
        (out.stdout, out.stderr, out.status.code())
    };
    let argv = ["digest", w, "--file", abs.as_str(), "--deterministic"];
    let direct = run(&argv);
    assert_eq!(direct.2, Some(0), "{}", String::from_utf8_lossy(&direct.1));
    let mut via = vec!["engine-ask", "--"];
    via.extend(argv);
    assert_eq!(run(&via), direct, "engine-ask");

    let expected = run(&[
        "digest",
        w,
        "--file",
        abs.as_str(),
        "--format",
        "json",
        "--deterministic",
        "--surface=mcp",
    ]);
    assert_eq!(
        expected.2,
        Some(0),
        "{}",
        String::from_utf8_lossy(&expected.1)
    );
    let mut s = crate::mcp_server::Server::ready(&ws, None);
    let env = crate::mcp_server::envelope(&s.call(
        1,
        "alsem_digest",
        serde_json::json!({"files": [abs.as_str()], "deterministic": true}),
    ));
    let (stdout, stderr, exit) = crate::mcp_server::cli_bytes(&env);
    assert_eq!(
        (stdout, stderr, Some(i32::from(exit))),
        expected,
        "MCP alsem_digest"
    );
    assert!(s.finish().success());
}
