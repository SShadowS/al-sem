//! ⟨TLS-279⟩ `scripts/nightly-publish` against a stub `gh` that keeps the tag and the release
//! as files: the order of the writes (assets, then the completion line, then the tag), a
//! failed lookup (no write), a half-failed publish and its re-run (redone, never skipped, with
//! nightly-pick reading the same state), the tag never moving back, and no unsigned Windows
//! asset ever uploaded. Review r1 (sol, Fable).
//!
//! Discrimination proofs (one per guard; `cargo test --test tooling nightly_publish::`),
//! recorded in /work/.al-sem/tools-notes/tls279/proofs.md.
#![cfg(unix)]

use crate::nightly_pick::{MASTER, commit, pick, run, sha, value, write_answers};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/nightly-publish");

/// The stub `gh`. State in `$STUB_GH_DIR`: `tag-refs.json` (the matching-refs answer),
/// `release.json` (`null` = none), `compare/<base>...<head>` (a compare answer; missing = 404),
/// `calls` (one line per call). Failures on demand: `fail-lookup` (GET releases/tags/nightly
/// fails with that HTTP code), `fail-upload-after` (an upload or create stops with an error
/// after that many assets). `release create` behaves as gh documents it: a draft (invisible to
/// a lookup by tag), the uploads, then the publish, which creates the tag at --target when it
/// is missing.
const GH_STUB: &str = r#"#!/bin/bash
d=${STUB_GH_DIR:?}
echo "gh $*" >> "$d/calls"
rel=$d/release.json tags=$d/tag-refs.json
[ -f "$rel" ] || echo null > "$rel"
[ -f "$tags" ] || echo '[]' > "$tags"
notfound() { echo '{"message":"Not Found","status":"404"}'; echo "gh: Not Found (HTTP 404)" >&2; exit 1; }
settag() { jq -n --arg s "$1" '[{ref: "refs/tags/nightly", object: {sha: $s, type: "commit"}}]' > "$tags"; }
put() {
    jq --arg n "$(basename "$2")" --argjson s "$(wc -c < "$2")" \
        '.assets = ([.assets[] | select(.name != $n)] + [{name: $n, size: $s, state: "uploaded"}])' \
        "$1" > "$1.t" && mv "$1.t" "$1"
}
if [ "$1" = api ]; then
    shift; method=GET; fields=()
    while [ $# -gt 0 ]; do
        case "$1" in -X) method=$2; shift 2 ;; -f|-F) fields+=("$2"); shift 2 ;; *) path=$1; shift ;; esac
    done
    field() { for f in "${fields[@]}"; do case "$f" in "$1="*) echo "${f#*=}" ;; esac; done; }
    case "$method $path" in
        "GET repos/"*"/releases/tags/nightly")
            if [ -s "$d/fail-lookup" ]; then echo "gh: Server Error (HTTP $(cat "$d/fail-lookup"))" >&2; exit 1; fi
            [ "$(cat "$rel")" != null ] || notfound
            cat "$rel" ;;
        "GET repos/"*"/git/matching-refs/tags/nightly") cat "$tags" ;;
        "GET repos/"*"/compare/"*) f=$d/compare/${path##*/compare/}; [ -f "$f" ] || notfound; cat "$f" ;;
        "POST repos/"*"/git/refs") [ "$(field ref)" = refs/tags/nightly ] || exit 9; settag "$(field sha)" ;;
        "PATCH repos/"*"/git/refs/tags/nightly") settag "$(field sha)" ;;
        *) echo "stub gh: unknown api call: $method $path" >&2; exit 9 ;;
    esac
    exit 0
fi
[ "$1 $3" = "release nightly" ] || { echo "stub gh: unknown call: $*" >&2; exit 9; }
sub=$2; shift 3
files=() target='' notes='' pre=false
while [ $# -gt 0 ]; do
    case "$1" in
        --repo|--title) shift 2 ;;
        --target) target=$2; shift 2 ;;
        --notes) notes=$2; shift 2 ;;
        --notes-file) notes=$(cat "$2"); shift 2 ;;
        --prerelease) pre=true; shift ;;
        --latest=false|--clobber) shift ;;
        -*) echo "stub gh: unknown flag $1" >&2; exit 9 ;;
        *) files+=("$1"); shift ;;
    esac
done
upload() {
    n=0
    for f in "${files[@]}"; do
        if [ -s "$d/fail-upload-after" ] && [ "$n" -ge "$(cat "$d/fail-upload-after")" ]; then
            echo "stub gh: upload of $f failed" >&2; exit 1
        fi
        put "$1" "$f"; n=$((n + 1))
    done
}
case "$sub" in
    create)
        [ "$(cat "$rel")" = null ] || { echo "stub gh: release exists" >&2; exit 1; }
        jq -n --arg b "$notes" --argjson p "$pre" '{draft: true, prerelease: $p, body: $b, assets: []}' > "$d/draft.json"
        upload "$d/draft.json"
        jq '.draft = false' "$d/draft.json" > "$rel" && rm "$d/draft.json"
        [ "$(jq length "$tags")" != 0 ] || settag "$target" ;;
    upload) [ "$(cat "$rel")" != null ] || { echo "stub gh: release not found" >&2; exit 1; }; upload "$rel" ;;
    edit) jq --arg b "$notes" --argjson p "$pre" '.body = $b | .prerelease = ($p or .prerelease)' "$rel" > "$rel.t" && mv "$rel.t" "$rel" ;;
    *) echo "stub gh: unknown release call: $sub" >&2; exit 9 ;;
esac
"#;

/// A minimal PE32+ image; `signed` gives its certificate table (data directory 4) a size.
fn pe(signed: bool, build: char) -> Vec<u8> {
    let mut b = vec![0u8; 512];
    b[0..2].copy_from_slice(b"MZ");
    b[60..64].copy_from_slice(&0x40u32.to_le_bytes());
    b[0x40..0x44].copy_from_slice(b"PE\0\0");
    let opt = 0x40 + 24;
    b[opt..opt + 2].copy_from_slice(&0x20bu16.to_le_bytes());
    b[opt + 144..opt + 148].copy_from_slice(&0x100u32.to_le_bytes());
    let len: u32 = if signed { 0x80 } else { 0 };
    b[opt + 148..opt + 152].copy_from_slice(&len.to_le_bytes());
    b.extend(std::iter::repeat_n(build as u8, 8));
    b
}

const NAMES: [&str; 6] = [
    "al-call-hierarchy-linux-x64",
    "al-call-hierarchy-windows-x64.exe",
    "alsem-linux-x64",
    "alsem-windows-x64.exe",
    "aldump-linux-x64",
    "aldump-windows-x64.exe",
];

struct Stub {
    root: tempfile::TempDir,
}

impl Stub {
    fn new() -> Self {
        let s = Stub {
            root: tempfile::tempdir().unwrap(),
        };
        for d in ["bin", "gh/compare"] {
            std::fs::create_dir_all(s.path(d)).unwrap();
        }
        std::fs::write(s.path("bin/gh"), GH_STUB).unwrap();
        std::fs::set_permissions(s.path("bin/gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(s.path("notes.md"), "notes\n").unwrap();
        s
    }
    fn path(&self, p: &str) -> PathBuf {
        self.root.path().join(p)
    }
    fn gh(&self) -> PathBuf {
        self.path("gh")
    }
    /// State: the tag at `tag` (None: no tag); a published prerelease whose completion line
    /// names `done` with the six assets of build `done`.
    fn state(&self, tag: Option<char>, done: Option<char>) {
        let tags = tag.map_or("[]".to_string(), |c| {
            format!(
                r#"[{{"ref":"refs/tags/nightly","object":{{"sha":"{}","type":"commit"}}}}]"#,
                sha(c)
            )
        });
        std::fs::write(self.gh().join("tag-refs.json"), tags).unwrap();
        let rel = done.map_or("null".to_string(), |c| {
            let assets: Vec<String> = NAMES
                .iter()
                .map(|n| format!(r#"{{"name":"{n}","size":1,"state":"uploaded"}}"#))
                .collect();
            format!(
                r#"{{"draft":false,"prerelease":true,"body":"notes\n<!-- nightly-published: {} -->\n","assets":[{}]}}"#,
                sha(c),
                assets.join(",")
            )
        });
        std::fs::write(self.gh().join("release.json"), rel).unwrap();
    }
    fn compare(&self, base: char, head: char, status: &str) {
        std::fs::write(
            self.gh()
                .join(format!("compare/{}...{}", sha(base), sha(head))),
            format!(r#"{{"status":"{status}"}}"#),
        )
        .unwrap();
    }
    fn fail(&self, what: &str, v: &str) {
        std::fs::write(self.gh().join(what), v).unwrap();
    }
    fn heal(&self, what: &str) {
        std::fs::remove_file(self.gh().join(what)).unwrap();
    }
    /// The six assets of build `build` (Windows ones signed unless `unsigned` names one).
    fn assets(&self, build: char, unsigned: Option<&str>) -> PathBuf {
        let dir = self.path(&format!("assets-{build}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for n in NAMES {
            let bytes = if n.ends_with(".exe") {
                pe(unsigned != Some(n), build)
            } else {
                format!("{n} {build}\n").into_bytes()
            };
            std::fs::write(dir.join(n), bytes).unwrap();
        }
        dir
    }
    /// `nightly-publish --sha <sha(c)>` of build `c`: (exit, stderr).
    fn publish(&self, c: char, assets: &Path) -> (Option<i32>, String) {
        let path = format!(
            "{}:{}",
            self.path("bin").display(),
            std::env::var("PATH").unwrap()
        );
        let out = crate::clean_env::command("bash")
            .arg(SCRIPT)
            .args(["--repo", "o/r", "--sha", &sha(c)])
            .arg("--assets")
            .arg(assets)
            .arg("--notes")
            .arg(self.path("notes.md"))
            .env("PATH", path)
            .env("STUB_GH_DIR", self.gh())
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }
    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.gh().join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }
    /// The calls that write: release create/upload/edit and every non-GET api call.
    fn writes(&self) -> Vec<String> {
        self.calls()
            .into_iter()
            .filter(|c| c.starts_with("gh release ") || c.starts_with("gh api -X"))
            .collect()
    }
    fn tag(&self) -> String {
        let t = std::fs::read_to_string(self.gh().join("tag-refs.json")).unwrap();
        let v: serde_json::Value = serde_json::from_str(&t).unwrap();
        v[0]["object"]["sha"].as_str().unwrap_or("").to_string()
    }
    fn release(&self) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(self.gh().join("release.json")).unwrap())
            .unwrap()
    }
    /// nightly-pick's publishing decision for master = [c] (green), read from the stub's state.
    fn pick_skips(&self, c: char) -> String {
        write_answers(
            &self.gh(),
            &[commit(c, "2026-12-09")],
            &[(c, vec![run(c, "success")])],
        );
        let (code, out, err) = pick(&self.gh(), "schedule", MASTER, "false");
        assert_eq!(code, Some(0), "{err}");
        value(&out, "skip").to_string()
    }
}

fn index(writes: &[String], prefix: &str) -> usize {
    writes
        .iter()
        .position(|w| w.starts_with(prefix))
        .unwrap_or_else(|| panic!("no {prefix} in {writes:?}"))
}

/// The assets go up (and are verified) before the completion line, and the tag moves last:
/// an update replaces the assets, writes the notes, then PATCHes the tag; a first publish
/// creates the release with its assets (the tag appears only when gh publishes it); a tag left
/// without a release (r1's failed first publish) gets the release first, then the move.
#[test]
fn the_tag_moves_last() {
    // Update: the release and the tag at a, publish b.
    let s = Stub::new();
    s.state(Some('a'), Some('a'));
    s.compare('a', 'b', "ahead");
    let (code, err) = s.publish('b', &s.assets('b', None));
    assert_eq!(code, Some(0), "{err}");
    let w = s.writes();
    assert!(w.last().unwrap().starts_with("gh api -X PATCH"), "{w:?}");
    assert!(
        index(&w, "gh release upload") < index(&w, "gh release edit"),
        "{w:?}"
    );
    assert_eq!(s.tag(), sha('b'));
    assert!(s.release()["body"].as_str().unwrap().contains(&sha('b')));
    assert_eq!(s.pick_skips('b'), "true");

    // First publish: nothing there.
    let s = Stub::new();
    s.state(None, None);
    let (code, err) = s.publish('b', &s.assets('b', None));
    assert_eq!(code, Some(0), "{err}");
    let w = s.writes();
    assert!(w[0].starts_with("gh release create nightly"), "{w:?}");
    assert!(w[0].contains(&format!("--target {}", sha('b'))), "{w:?}");
    assert_eq!(s.tag(), sha('b'));
    assert_eq!(s.release()["assets"].as_array().unwrap().len(), 6);
    assert_eq!(s.pick_skips('b'), "true");

    // A tag at an older commit with no release: create, notes, then the tag.
    let s = Stub::new();
    s.state(Some('a'), None);
    s.compare('a', 'b', "ahead");
    let (code, err) = s.publish('b', &s.assets('b', None));
    assert_eq!(code, Some(0), "{err}");
    let w = s.writes();
    assert!(
        index(&w, "gh release create") < index(&w, "gh api -X PATCH"),
        "{w:?}"
    );
    assert!(w.last().unwrap().starts_with("gh api -X PATCH"), "{w:?}");
    assert_eq!(s.tag(), sha('b'));
}

/// A release lookup that fails other than with a 404 writes nothing: neither the update path
/// nor (the r1 defect) the first-publish path that moved the tag.
#[test]
fn a_failed_lookup_writes_nothing() {
    for existing in [Some('a'), None] {
        let s = Stub::new();
        s.state(Some('a'), existing);
        s.compare('a', 'b', "ahead");
        s.fail("fail-lookup", "502");
        let (code, err) = s.publish('b', &s.assets('b', None));
        assert_eq!(code, Some(1), "{err}");
        assert!(err.contains("HTTP 502"), "{err}");
        assert_eq!(s.writes(), Vec::<String>::new());
        assert_eq!(s.tag(), sha('a'));
    }
}

/// A publish that fails part way leaves the tag where it was and no completion line for the
/// new commit, so the next run is not skipped and redoes it; after the redo it is.
#[test]
fn a_half_failed_publish_is_redone() {
    // Update a -> b fails after two of six assets.
    let s = Stub::new();
    s.state(Some('a'), Some('a'));
    s.compare('a', 'b', "ahead");
    s.fail("fail-upload-after", "2");
    let (code, _) = s.publish('b', &s.assets('b', None));
    assert_ne!(code, Some(0));
    assert_eq!(s.tag(), sha('a'));
    assert_eq!(s.pick_skips('b'), "false");
    s.heal("fail-upload-after");
    let (code, err) = s.publish('b', &s.assets('b', None));
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(s.tag(), sha('b'));
    assert_eq!(s.pick_skips('b'), "true");

    // First publish fails while gh uploads into its draft: no release, no tag; redone.
    let s = Stub::new();
    s.state(None, None);
    s.fail("fail-upload-after", "3");
    let (code, _) = s.publish('b', &s.assets('b', None));
    assert_ne!(code, Some(0));
    assert_eq!(s.tag(), "");
    assert_eq!(s.pick_skips('b'), "false");
    s.heal("fail-upload-after");
    let (code, err) = s.publish('b', &s.assets('b', None));
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(s.pick_skips('b'), "true");
}

/// The tag never moves back: a commit the tag's commit does not precede (`behind`,
/// `diverged`, or a compare that 404s) is refused before any write. A re-run of an old run's
/// publish job is exactly this.
#[test]
fn the_tag_never_moves_back() {
    for status in [Some("behind"), Some("diverged"), None] {
        let s = Stub::new();
        s.state(Some('b'), Some('b'));
        if let Some(st) = status {
            s.compare('b', 'a', st);
        }
        let (code, err) = s.publish('a', &s.assets('a', None));
        assert_eq!(code, Some(1), "{status:?}: {err}");
        assert!(err.contains("refusing to move it"), "{err}");
        assert_eq!(s.writes(), Vec::<String>::new(), "{status:?}");
        assert_eq!(s.tag(), sha('b'));
    }
}

/// The release must hold exactly the six assets just uploaded before the completion line and
/// the tag are written: a stray seventh asset stops the publish with the tag unmoved.
#[test]
fn the_asset_set_is_verified_before_the_tag() {
    let s = Stub::new();
    s.state(Some('a'), Some('a'));
    s.compare('a', 'b', "ahead");
    let mut rel = s.release();
    rel["assets"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"name": "stray", "size": 1, "state": "uploaded"}));
    std::fs::write(s.gh().join("release.json"), rel.to_string()).unwrap();
    let (code, err) = s.publish('b', &s.assets('b', None));
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("not the six just uploaded"), "{err}");
    assert_eq!(s.tag(), sha('a'));
    let w = s.writes();
    assert!(
        !w.iter()
            .any(|c| c.starts_with("gh release edit") || c.starts_with("gh api -X")),
        "{w:?}"
    );
}

/// Signed or nothing: a Windows asset with no Authenticode certificate table stops the
/// publish before any gh call.
#[test]
fn an_unsigned_exe_is_never_published() {
    for n in NAMES.iter().filter(|n| n.ends_with(".exe")) {
        let s = Stub::new();
        s.state(Some('a'), Some('a'));
        s.compare('a', 'b', "ahead");
        let (code, err) = s.publish('b', &s.assets('b', Some(n)));
        assert_eq!(code, Some(1), "{n}: {err}");
        assert!(err.contains("carries no Authenticode signature"), "{err}");
        assert_eq!(s.calls(), Vec::<String>::new(), "{n}");
    }
}

/// `scripts/nightly-set-version` edits only [package]'s version, takes a pre-release, keeps
/// CRLF, and refuses a [package] without exactly one plain version line (review r1, minor).
#[test]
fn the_nightly_version_edits_only_the_package_version() {
    const SET: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/nightly-set-version");
    let set = |toml: &str| {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("Cargo.toml");
        std::fs::write(&f, toml).unwrap();
        let out = crate::clean_env::command("bash")
            .args([SET, "nightly.20261209.abc"])
            .arg(&f)
            .output()
            .unwrap();
        (out.status.code(), std::fs::read_to_string(&f).unwrap())
    };
    let (code, got) = set(
        "[package]\nname = \"x\"\nversion = \"3.2.0-rc.1\"\r\n\n[dependencies]\nversion = \"1.0.0\"\n\n[workspace.package]\nversion = \"9.9.9\"\n",
    );
    assert_eq!(code, Some(0));
    assert_eq!(
        got,
        "[package]\nname = \"x\"\nversion = \"3.2.0-rc.1+nightly.20261209.abc\"\r\n\n[dependencies]\nversion = \"1.0.0\"\n\n[workspace.package]\nversion = \"9.9.9\"\n"
    );
    for bad in [
        "[package]\nname = \"x\"\n",
        "[package]\nversion = \"1.0.0\"\nversion = \"1.0.1\"\n",
        "[package]\nversion = \"1.0.0+old\"\n",
        "[dependencies]\nversion = \"1.0.0\"\n",
    ] {
        let (code, got) = set(bad);
        assert_eq!(code, Some(1), "{bad}");
        assert_eq!(got, bad, "a refused edit leaves the file alone");
    }
}
