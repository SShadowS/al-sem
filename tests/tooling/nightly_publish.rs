//! ⟨TLS-279⟩ `scripts/nightly-publish` against a stub `gh` that keeps the tag and the release
//! as files: the order of the writes (assets, then the completion line, then the tag), a
//! failed lookup (no write), a half-failed publish and its re-run (redone, never skipped, with
//! nightly-pick reading the same state), the tag never moving back, and no unsigned Windows
//! asset ever uploaded. Review r1 (sol, Fable). Review r2: the old completion line removed
//! before the first asset changes, a first publish built as a verified draft (no tag, no
//! published release before verification), and the tag moved by a fast-forward-only PATCH.
//!
//! Discrimination proofs (one per guard; `cargo test --test tooling nightly_publish::`),
//! recorded in /work/.al-sem/tools-notes/tls279/proofs.md.
#![cfg(unix)]

use crate::nightly_pick::{MASTER, NAMES, commit, pick, release, run, sha, value, write_answers};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/nightly-publish");

/// The stub `gh`, modelling the REST calls as GitHub documents them. State in
/// `$STUB_GH_DIR`: `tag-refs.json` (the matching-refs answer), `release.json` (the published
/// release, id 1; `null` = none), `draft-<id>.json` (drafts: invisible to a lookup by tag,
/// reachable by id), `compare/<base>...<head>` (a compare answer; missing = 404; also the
/// ancestry the refs API's fast-forward check uses), `calls` (one line per call).
/// - POST releases with draft=true makes a draft and no tag; PATCH releases/<id> draft=false
///   publishes it, which makes the tag at target_commitish when it is missing.
/// - PATCH git/refs/tags/nightly with force=false refuses a non-fast-forward with HTTP 422.
/// - `gh release upload --clobber` deletes an asset before uploading its replacement.
/// - Failures on demand: `fail-lookup` (GET releases/tags/nightly fails with that HTTP code),
///   `fail-upload-after` (the Nth upload of a run fails; with --clobber after the delete),
///   `corrupt-upload` (uploads record a wrong digest), `draft-tags` (creating a draft makes the
///   tag, against the docs), `outside-move` (an outside writer moves the tag to that sha just
///   before the script's PATCH of the ref), `swap` (an outside writer replaces alsem-linux-x64
///   in the published release right after the `notes` or the `tag` are written, or, `release`,
///   puts another release on the tag after the notes).
const GH_STUB: &str = r#"#!/bin/bash
d=${STUB_GH_DIR:?}
echo "gh $*" >> "$d/calls"
rel=$d/release.json tags=$d/tag-refs.json
[ -f "$rel" ] || echo null > "$rel"
[ -f "$tags" ] || echo '[]' > "$tags"
notfound() { echo '{"message":"Not Found","status":"404"}'; echo "gh: Not Found (HTTP 404)" >&2; exit 1; }
settag() { jq -n --arg s "$1" '[{ref: "refs/tags/nightly", object: {sha: $s, type: "commit"}}]' > "$tags"; }
curtag() { jq -r '.[0].object.sha // ""' "$tags"; }
swap() {
    [ "$(cat "$d/swap" 2> /dev/null)" = "$1" ] || return 0
    jq '(.assets[] | select(.name == "alsem-linux-x64")).digest = "sha256:other"' "$rel" > "$rel.t" && mv "$rel.t" "$rel"
}
# upload-check NAME RELFILE [clobber]: fail the upload on demand (with clobber, after the delete).
upload_check() {
    local k; k=$(( $(cat "$d/uploads" 2> /dev/null || echo 0) + 1 )); echo "$k" > "$d/uploads"
    if [ -s "$d/fail-upload-after" ] && [ "$k" -gt "$(cat "$d/fail-upload-after")" ]; then
        [ -z "${3:-}" ] || { jq --arg n "$1" '.assets = [.assets[] | select(.name != $n)]' "$2" > "$2.t" && mv "$2.t" "$2"; }
        echo "stub gh: upload of $1 failed (HTTP 502)" >&2; exit 1
    fi
}
put() {
    local dg; dg=sha256:$(sha256sum < "$3" | cut -d' ' -f1)
    [ ! -f "$d/corrupt-upload" ] || dg=sha256:$(printf '0%.0s' {1..64})
    jq --arg n "$2" --argjson s "$(wc -c < "$3")" --arg g "$dg" \
        '.assets = ([.assets[] | select(.name != $n)] + [{name: $n, size: $s, state: "uploaded", digest: $g}])' \
        "$1" > "$1.t" && mv "$1.t" "$1"
}
byid() { if [ "$(jq -r '.id // ""' "$rel")" = "$1" ]; then echo "$rel"; elif [ -f "$d/draft-$1.json" ]; then echo "$d/draft-$1.json"; fi; }
if [ "$1" = api ]; then
    shift; method=GET; fields=() input=''
    while [ $# -gt 0 ]; do
        case "$1" in
            -X) method=$2; shift 2 ;;
            -f|-F) fields+=("$2"); shift 2 ;;
            -H) shift 2 ;;
            --input) input=$2; shift 2 ;;
            *) path=$1; shift ;;
        esac
    done
    field() { local x; for x in "${fields[@]}"; do case "$x" in "$1="@*) cat "${x#*=@}" ;; "$1="*) echo "${x#*=}" ;; esac; done; }
    has() { local x; for x in "${fields[@]}"; do case "$x" in "$1="*) return 0 ;; esac; done; return 1; }
    case "$method $path" in
        "GET repos/"*"/releases/tags/nightly")
            if [ -s "$d/fail-lookup" ]; then echo "gh: Server Error (HTTP $(cat "$d/fail-lookup"))" >&2; exit 1; fi
            [ "$(cat "$rel")" != null ] || notfound
            cat "$rel" ;;
        "GET repos/"*"/releases/"[0-9]*) f=$(byid "${path##*/}"); [ -n "$f" ] || notfound; cat "$f" ;;
        "GET repos/"*"/git/matching-refs/tags/nightly") cat "$tags" ;;
        "GET repos/"*"/compare/"*) f=$d/compare/${path##*/compare/}; [ -f "$f" ] || notfound; cat "$f" ;;
        "POST repos/o/r/releases")
            [ "$(field draft)" = true ] || exit 9
            id=$(( 100 + $(ls "$d" | grep -c '^draft-') ))
            jq -n --argjson id "$id" --arg b "$(field body)" --arg t "$(field target_commitish)" \
                '{id: $id, upload_url: "https://uploads.github.com/repos/o/r/releases/\($id)/assets{?name,label}",
                  draft: true, prerelease: true, tag_name: "nightly", target_commitish: $t, body: $b, assets: []}' \
                > "$d/draft-$id.json"
            [ ! -f "$d/draft-tags" ] || [ -n "$(curtag)" ] || settag "$(field target_commitish)"
            cat "$d/draft-$id.json" ;;
        "POST https://uploads.github.com/repos/o/r/releases/"*)
            id=${path#*/releases/}; id=${id%%/*}; n=${path##*name=}
            f=$(byid "$id"); [ -n "$f" ] && [ -r "$input" ] || exit 9
            upload_check "$n" "$f"
            put "$f" "$n" "$input" ;;
        "PATCH repos/"*"/releases/"[0-9]*)
            f=$(byid "${path##*/}"); [ -n "$f" ] || notfound
            ! has body || { jq --arg b "$(field body)" '.body = $b' "$f" > "$f.t" && mv "$f.t" "$f"; }
            if [ "$(field draft)" = false ] && [ "$f" != "$rel" ]; then
                [ "$(cat "$rel")" = null ] || exit 9
                jq '.draft = false' "$f" > "$rel" && rm "$f"
                [ -n "$(curtag)" ] || settag "$(jq -r .target_commitish "$rel")"
            fi
            if [ "$(field draft)" = false ]; then
                swap notes
                [ "$(cat "$d/swap" 2> /dev/null)" != release ] || { jq '.id = 999' "$rel" > "$rel.t" && mv "$rel.t" "$rel"; }
            fi ;;
        "POST repos/"*"/git/refs") [ "$(field ref)" = refs/tags/nightly ] || exit 9; settag "$(field sha)" ;;
        "PATCH repos/"*"/git/refs/tags/nightly")
            [ ! -s "$d/outside-move" ] || settag "$(cat "$d/outside-move")"
            cur=$(curtag) new=$(field sha)
            if [ "$(field force)" != true ] && [ "$cur" != "$new" ] \
                && [ "$(jq -r .status "$d/compare/$cur...$new" 2> /dev/null)" != ahead ]; then
                echo '{"message":"Update is not a fast forward","status":"422"}'
                echo "gh: Update is not a fast forward (HTTP 422)" >&2; exit 1
            fi
            settag "$new"; swap tag ;;
        *) echo "stub gh: unknown api call: $method $path" >&2; exit 9 ;;
    esac
    exit 0
fi
[ "$1 $2 $3" = "release upload nightly" ] || { echo "stub gh: unknown call: $*" >&2; exit 9; }
shift 3
files=()
while [ $# -gt 0 ]; do
    case "$1" in
        --repo) shift 2 ;;
        --clobber) shift ;;
        -*) echo "stub gh: unknown flag $1" >&2; exit 9 ;;
        *) files+=("$1"); shift ;;
    esac
done
[ "$(cat "$rel")" != null ] || { echo "stub gh: release not found" >&2; exit 1; }
for f in "${files[@]}"; do
    upload_check "$(basename "$f")" "$rel" clobber
    put "$rel" "$(basename "$f")" "$f"
done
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
    /// State: the tag at `tag` (None: no tag); a published prerelease (id 1) whose completion
    /// line names `done` and records the six assets it holds (None: no release).
    fn state(&self, tag: Option<char>, done: Option<char>) {
        let tags = tag.map_or("[]".to_string(), |c| {
            format!(
                r#"[{{"ref":"refs/tags/nightly","object":{{"sha":"{}","type":"commit"}}}}]"#,
                sha(c)
            )
        });
        std::fs::write(self.gh().join("tag-refs.json"), tags).unwrap();
        let rel = done.map_or("null".to_string(), |c| release(Some(c), true).to_string());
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
        // fail-upload-after counts the uploads from here on.
        let _ = std::fs::remove_file(self.gh().join("uploads"));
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
        std::fs::write(self.path("stdout"), &out.stdout).unwrap();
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

/// The first write containing `part`.
fn index(writes: &[String], part: &str) -> usize {
    writes
        .iter()
        .position(|w| w.contains(part))
        .unwrap_or_else(|| panic!("no {part} in {writes:?}"))
}

const PUBLISH: &str = "-F draft=false";
const REF_PATCH: &str = "PATCH repos/o/r/git/refs/tags/nightly";

/// The assets go up (and are verified) before the completion line, and the tag moves last:
/// an update first drops the old completion line, replaces the assets, writes the notes,
/// then PATCHes the tag (fast-forward only); a first publish creates a draft, uploads into it
/// by id, then publishes it (which makes the tag); a tag left without a release (r1's failed
/// first publish) gets the release first, then the move.
#[test]
fn the_tag_moves_last() {
    // Update: the release and the tag at a, publish b.
    let s = Stub::new();
    s.state(Some('a'), Some('a'));
    s.compare('a', 'b', "ahead");
    let (code, err) = s.publish('b', &s.assets('b', None));
    assert_eq!(code, Some(0), "{err}");
    let w = s.writes();
    assert!(w.last().unwrap().contains(REF_PATCH), "{w:?}");
    assert!(w.last().unwrap().contains("force=false"), "{w:?}");
    assert!(
        index(&w, "-f body=Publishing") < index(&w, "gh release upload"),
        "{w:?}"
    );
    assert!(index(&w, "gh release upload") < index(&w, PUBLISH), "{w:?}");
    assert_eq!(s.tag(), sha('b'));
    assert!(s.release()["body"].as_str().unwrap().contains(&sha('b')));
    assert_eq!(s.pick_skips('b'), "true");

    // First publish: nothing there.
    let s = Stub::new();
    s.state(None, None);
    let (code, err) = s.publish('b', &s.assets('b', None));
    assert_eq!(code, Some(0), "{err}");
    let w = s.writes();
    assert!(
        w[0].starts_with("gh api -X POST repos/o/r/releases"),
        "{w:?}"
    );
    assert!(w[0].contains("-F draft=true"), "{w:?}");
    assert!(
        w[0].contains(&format!("target_commitish={}", sha('b'))),
        "{w:?}"
    );
    assert!(
        index(&w, "uploads.github.com") < index(&w, PUBLISH),
        "{w:?}"
    );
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
    assert!(index(&w, PUBLISH) < index(&w, REF_PATCH), "{w:?}");
    assert!(w.last().unwrap().contains(REF_PATCH), "{w:?}");
    assert_eq!(s.tag(), sha('b'));
    assert_eq!(s.pick_skips('b'), "true");
}

/// A failed update never leaves the old completion line: sol r2's sequence, a completed
/// publish of `a` whose publish job is re-run and dies after the clobber deleted an asset,
/// must not be skipped next time (review r2, sol blocker 1).
#[test]
fn a_failed_update_drops_the_completion_line() {
    let s = Stub::new();
    s.state(Some('a'), Some('a'));
    assert_eq!(s.pick_skips('a'), "true");
    s.fail("fail-upload-after", "1");
    let (code, _) = s.publish('a', &s.assets('a', None));
    assert_ne!(code, Some(0));
    let body = s.release()["body"].as_str().unwrap().to_string();
    assert!(!body.contains("nightly-published"), "{body}");
    assert_eq!(s.pick_skips('a'), "false");
}

/// A first publish exposes nothing before its assets verify: the draft holds them, and a
/// verification failure (a wrong digest) leaves no tag and no published release; the next
/// run redoes it. A draft that made the tag (against the docs) stops before any upload
/// (review r2, sol blocker 2; Fable m2).
#[test]
fn a_first_publish_is_verified_before_it_is_visible() {
    let s = Stub::new();
    s.state(None, None);
    s.fail("corrupt-upload", "1");
    let (code, err) = s.publish('b', &s.assets('b', None));
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("not the six just uploaded"), "{err}");
    assert_eq!(s.tag(), "");
    assert_eq!(s.release(), serde_json::Value::Null);
    let w = s.writes();
    assert!(
        !w.iter()
            .any(|c| c.contains(PUBLISH) || c.contains("/git/refs")),
        "{w:?}"
    );
    assert_eq!(s.pick_skips('b'), "false");
    s.heal("corrupt-upload");
    let (code, err) = s.publish('b', &s.assets('b', None));
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(s.tag(), sha('b'));
    assert_eq!(s.pick_skips('b'), "true");

    let s = Stub::new();
    s.state(None, None);
    s.fail("draft-tags", "1");
    let (code, err) = s.publish('b', &s.assets('b', None));
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("creating the draft moved the tag"), "{err}");
    assert!(!s.writes().iter().any(|c| c.contains("uploads.github.com")));
}

/// The tag moves only by a fast-forward the refs API itself checks (force=false): an outside
/// writer that moves the tag to `c` after the script's last forward check is not
/// overwritten; GitHub (here the stub) answers 422 and the tag stays at `c` (review r2, sol
/// important).
#[test]
fn an_outside_tag_move_is_never_overwritten() {
    let s = Stub::new();
    s.state(Some('a'), Some('a'));
    s.compare('a', 'b', "ahead");
    s.compare('c', 'b', "behind");
    s.fail("outside-move", &sha('c'));
    let (code, err) = s.publish('b', &s.assets('b', None));
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("not a fast forward"), "{err}");
    assert_eq!(s.tag(), sha('c'));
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

    // First publish fails while uploading into its draft: no release, no tag; redone.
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
            .any(|c| c.contains(PUBLISH) || c.contains("/git/refs")),
        "{w:?}"
    );
}

/// ⟨TLS-476⟩ An outside writer replaces an asset after the first check: before the tag moves,
/// the tag stays where it was; after it, the run fails. Both name that file and no other, and
/// the next run redoes the publish. Another release put on the tag is not ours, whatever it
/// holds: all six are missing.
#[test]
fn an_asset_swapped_during_the_publish_fails_the_run() {
    let one: &[&str] = &["alsem-linux-x64"];
    for (swapped_after, tag, when, names) in [
        ("notes", 'a', "before the tag moves: the release's", one),
        ("tag", 'b', "after the tag moved: the release's", one),
        (
            "release",
            'a',
            "before the tag moves: the release's",
            &NAMES[..],
        ),
    ] {
        let s = Stub::new();
        s.state(Some('a'), Some('a'));
        s.compare('a', 'b', "ahead");
        s.fail("swap", swapped_after);
        let (code, err) = s.publish('b', &s.assets('b', None));
        assert_eq!(code, Some(1), "{swapped_after}: {err}");
        assert!(err.contains(when), "{swapped_after}: {err}");
        for n in NAMES {
            assert_eq!(
                err.contains(n),
                names.contains(&n),
                "{swapped_after}: {err}"
            );
        }
        // The failed run's log still says what was built.
        let log = std::fs::read_to_string(s.path("stdout")).unwrap();
        for n in NAMES {
            assert!(log.contains(&format!("{n}\tsha256:")), "{log}");
        }
        assert_eq!(s.tag(), sha(tag), "{swapped_after}");
        assert_eq!(s.pick_skips('b'), "false", "{swapped_after}");
        s.heal("swap");
        let (code, err) = s.publish('b', &s.assets('b', None));
        assert_eq!(code, Some(0), "{swapped_after}: {err}");
        assert_eq!(s.pick_skips('b'), "true", "{swapped_after}");
    }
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
        // In the temp folder: a broken helper that ignores its argument must never edit the
        // repo's own Cargo.toml (a TLS-285 proof did, from the crate root).
        let out = crate::clean_env::command("bash")
            .args([SET, "nightly.20261209.abc"])
            .arg(&f)
            .current_dir(d.path())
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

/// Every file under `dir`, as (path relative to it, contents), sorted.
fn tree(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                todo.push(p);
            } else {
                out.push((
                    p.strip_prefix(dir).unwrap().to_path_buf(),
                    std::fs::read(&p).unwrap(),
                ));
            }
        }
    }
    out.sort();
    out
}

/// ⟨TLS-285⟩ The helper runs from the workflow's commit against an OLDER picked tree (both at
/// or after the floor): `nightly-set-version`, copied into its own folder, edits only the
/// Cargo.toml it is given, from the picked tree's root (as build-binaries.yml runs it) and
/// from an unrelated directory (an absolute path), and reads nothing by its own relative
/// paths: the old tree has no scripts/ at all, and nothing else in either tree changes.
#[test]
fn the_nightly_version_helper_works_on_an_older_tree() {
    const SET: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/nightly-set-version");
    let d = tempfile::tempdir().unwrap();
    let tools = d.path().join("nightly-tools/scripts");
    std::fs::create_dir_all(&tools).unwrap();
    let helper = tools.join("nightly-set-version");
    std::fs::copy(SET, &helper).unwrap();
    let old = "[package]\nname = \"al-sem\"\nversion = \"3.0.0\"\n\n[workspace]\nmembers = [\"crates/al-syntax\"]\n";
    let new = "[package]\nname = \"al-sem\"\nversion = \"3.0.0+nightly.20261210.abc\"\n\n[workspace]\nmembers = [\"crates/al-syntax\"]\n";
    let elsewhere = d.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    for from_root in [true, false] {
        let picked = d.path().join(format!("picked-{from_root}"));
        std::fs::create_dir_all(picked.join("crates/al-syntax/src")).unwrap();
        std::fs::write(picked.join("Cargo.toml"), old).unwrap();
        std::fs::write(picked.join("crates/al-syntax/src/lib.rs"), "").unwrap();
        let before = tree(&picked);
        let tools_before = tree(&tools);
        let mut cmd = crate::clean_env::command("bash");
        cmd.arg(&helper).arg("nightly.20261210.abc");
        if from_root {
            cmd.arg("Cargo.toml").current_dir(&picked);
        } else {
            cmd.arg(picked.join("Cargo.toml")).current_dir(&elsewhere);
        }
        let out = cmd.output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "{from_root}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let mut want = before.clone();
        want.iter_mut()
            .find(|(p, _)| p == Path::new("Cargo.toml"))
            .unwrap()
            .1 = new.into();
        assert_eq!(tree(&picked), want, "{from_root}");
        assert_eq!(tree(&tools), tools_before, "{from_root}");
        assert_eq!(tree(&elsewhere), vec![], "{from_root}");
    }
}

/// ⟨TLS-285⟩ The workflow-revision rule: in nightly.yml and build-binaries.yml, a job whose
/// root checkout is the PICKED tree (`ref:` set) runs every `scripts/nightly-*` helper from
/// `nightly-tools/`, checked out at `${{ github.workflow_sha }}` (the workflow's own commit)
/// before that step and under the same condition (without stored credentials, only
/// `/scripts/nightly-*`, no other repository), and names the picked tree's Cargo.toml.
/// A job whose root checkout has no `ref:` (pick, publish) is on the workflow's own commit.
/// The first dry run (48447699296) ran the picked tree's scripts/nightly-set-version, which
/// that commit did not have.
#[test]
fn nightly_helpers_come_from_the_workflow_revision() {
    let root = env!("CARGO_MANIFEST_DIR");
    let mut checked = 0;
    for file in ["nightly.yml", "build-binaries.yml"] {
        let wf: serde_yaml::Value = serde_yaml::from_str(
            &std::fs::read_to_string(format!("{root}/.github/workflows/{file}")).unwrap(),
        )
        .unwrap();
        for (job, spec) in wf["jobs"].as_mapping().unwrap() {
            let job = job.as_str().unwrap();
            let Some(steps) = spec["steps"].as_sequence() else {
                continue;
            };
            let is_checkout = |s: &serde_yaml::Value| {
                s["uses"]
                    .as_str()
                    .is_some_and(|u| u.starts_with("actions/checkout@"))
            };
            let picked = steps
                .iter()
                .filter(|s| is_checkout(s) && s["with"]["path"].as_str().is_none())
                .any(|s| s["with"]["ref"].as_str().is_some_and(|r| !r.is_empty()));
            for (i, s) in steps.iter().enumerate() {
                let Some(run) = s["run"].as_str() else {
                    continue;
                };
                let lines: Vec<&str> = run
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.starts_with('#'))
                    .collect();
                let all = lines
                    .iter()
                    .map(|l| l.matches("scripts/nightly-").count())
                    .sum::<usize>();
                if all == 0 || !picked {
                    continue;
                }
                let via = lines
                    .iter()
                    .map(|l| l.matches("nightly-tools/scripts/nightly-").count())
                    .sum::<usize>();
                assert_eq!(
                    via, all,
                    "{file} {job} step {i}: a helper from the picked tree: {run}"
                );
                let helpers = steps[..i]
                    .iter()
                    .filter(|c| {
                        is_checkout(c)
                            && c["with"]["path"].as_str() == Some("nightly-tools")
                            && c["with"]["ref"].as_str() == Some("${{ github.workflow_sha }}")
                            && c["if"] == s["if"]
                            // No stored token, only the helpers, this repository (Fable r1).
                            && c["with"]["persist-credentials"].as_bool() == Some(false)
                            && c["with"]["sparse-checkout"].as_str() == Some("/scripts/nightly-*")
                            && c["with"]["sparse-checkout-cone-mode"].as_bool() == Some(false)
                            && c["with"]["repository"].is_null()
                    })
                    .count();
                assert_eq!(
                    helpers, 1,
                    "{file} {job} step {i}: no helper checkout before it"
                );
                if run.contains("nightly-set-version") {
                    assert!(
                        run.contains(r#"nightly-set-version "$BUILD_META" Cargo.toml"#),
                        "{file} {job}: the picked tree's Cargo.toml is not named: {run}"
                    );
                }
                checked += 1;
            }
        }
    }
    // build-windows and build-linux each set the version.
    assert_eq!(checked, 2, "the rule checked no helper step");
}
