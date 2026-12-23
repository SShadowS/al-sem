//! ⟨TLS-449⟩ The CDO rendering goldens: content-addressed, kept OUT of the public repo.
//!
//! They are analyzer output on the pinned baseline workspace, so they never go in the
//! repository (owner decision 2026-12-21). The repo keeps only [`MANIFEST`]: one line per
//! golden, `<sha256>  <name>`, sorted by name (bare hashes say nothing about the workspace).
//! The bytes live in a private store as `blobs/<sha256>`, outside any git work tree:
//! `ALSEM_CDO_GOLDENS` when set, else beside the CDO workspace's checkout,
//! `<parent of its git top>/<top's name>.private-goldens/cli-output/cdo`.
//!
//! Each branch's manifest names its own goldens, so a re-mint (`REGEN_TEMP_GOLDENS=1` with
//! `CDO_WS`) writes new blobs and rewrites the manifest: a reviewable manifest diff that lands
//! with the branch, while master and every other tree keep reading theirs. Blobs are never
//! deleted. A missing store, a missing blob or one whose bytes do not hash to its name fails
//! under `ENFORCE_CDO_WS=1` (cdo-gate checks the store before its test phases too).

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The committed manifest, relative to the crate root.
pub const MANIFEST: &str = "tests/cli-output-goldens/cdo.manifest";

/// ⟨TLS-470⟩ The exact counts of the baseline workspace that tests pin ([`check_counts`]), one
/// `<name>=<count>` line each: the owner allows none of them in the public repo. One file with
/// a random `salt=` line, because the hash of a lone small number is found by trying them all.
pub const COUNTS: &str = "PINNED-COUNTS.txt";

/// Serializes manifest rewrites: two tests of one run may each re-mint a golden.
static MANIFEST_LOCK: Mutex<()> = Mutex::new(());

/// Hold both locks for one manifest rewrite: the thread mutex, and an OS lock on a file
/// named after this checkout's manifest (in the temp folder, so outside the repo), so test
/// processes (nextest) and two cargo runs serialize too, whichever store each one uses.
fn manifest_locked<T>(f: impl FnOnce() -> T) -> T {
    let _guard = MANIFEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let key = sha256_hex(manifest_path().to_string_lossy().as_bytes());
    let path = std::env::temp_dir().join(format!("cdo-goldens-manifest-{}.lock", &key[..16]));
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    file.lock()
        .unwrap_or_else(|e| panic!("lock {}: {e}", path.display()));
    f()
}

fn manifest_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(MANIFEST)
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The store folder for CDO workspace `ws` (see the module doc).
pub fn store_dir(ws: &Path) -> PathBuf {
    if let Some(p) = std::env::var_os("ALSEM_CDO_GOLDENS") {
        return PathBuf::from(p);
    }
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(ws)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "the CDO workspace {} is not in a git checkout: set ALSEM_CDO_GOLDENS",
        ws.display()
    );
    let top = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let name = top.file_name().expect("a named checkout").to_string_lossy();
    top.parent()
        .expect("a checkout with a parent")
        .join(format!("{name}.private-goldens"))
        .join("cli-output/cdo")
}

/// Whether `p` (or its nearest existing ancestor) is inside a git work tree.
fn in_git_tree(p: &Path) -> bool {
    let mut d = p;
    while !d.exists() {
        match d.parent() {
            Some(up) => d = up,
            None => return false,
        }
    }
    std::process::Command::new("git")
        .arg("-C")
        .arg(d)
        .args(["rev-parse", "--is-inside-work-tree"])
        .output()
        .is_ok_and(|o| o.status.success() && o.stdout.starts_with(b"true"))
}

/// Parse a manifest text: name -> sha256. Panics on a malformed line or a duplicate name.
pub fn parse_manifest(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (i, line) in text.lines().enumerate() {
        let (hash, name) = line
            .split_once("  ")
            .unwrap_or_else(|| panic!("{MANIFEST}:{}: not `<sha256>  <name>`", i + 1));
        assert!(
            hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
            "{MANIFEST}:{}: bad sha256",
            i + 1
        );
        assert!(
            out.insert(name.to_string(), hash.to_ascii_lowercase())
                .is_none(),
            "{MANIFEST}:{}: {name} twice",
            i + 1
        );
    }
    out
}

pub fn render_manifest(names: &BTreeMap<String, String>) -> String {
    names.iter().map(|(n, h)| format!("{h}  {n}\n")).collect()
}

/// The store of one CDO run.
pub struct Store {
    blobs: PathBuf,
    names: BTreeMap<String, String>,
}

impl Store {
    /// The store for workspace `ws`. `None` (skip) when it is missing on an ungated run;
    /// panics under `ENFORCE_CDO_WS=1`. A re-mint (`regen`) creates it.
    pub fn open(ws: &Path, regen: bool) -> Option<Store> {
        let dir = store_dir(ws);
        assert!(
            dir.is_absolute(),
            "the private CDO goldens path {} must be absolute",
            dir.display()
        );
        assert!(
            !in_git_tree(&dir),
            "the private CDO goldens {} are inside a git work tree: they must stay out of any repository",
            dir.display()
        );
        let text =
            std::fs::read_to_string(manifest_path()).unwrap_or_else(|e| panic!("{MANIFEST}: {e}"));
        let names = parse_manifest(&text);
        let blobs = dir.join("blobs");
        if regen {
            std::fs::create_dir_all(&blobs).unwrap();
        } else if !blobs.is_dir() {
            let why = format!(
                "no private CDO goldens at {} (set ALSEM_CDO_GOLDENS, or seed the store beside the CDO workspace)",
                dir.display()
            );
            assert!(
                std::env::var("ENFORCE_CDO_WS").as_deref() != Ok("1"),
                "{why}"
            );
            eprintln!("warning: {why}; skipping");
            return None;
        }
        // The folder the bytes really go to (a link followed) must be outside git too.
        let real = blobs
            .canonicalize()
            .unwrap_or_else(|e| panic!("{}: {e}", blobs.display()));
        assert!(
            !in_git_tree(&real),
            "the private CDO goldens' blobs {} are inside a git work tree",
            real.display()
        );
        // Writes go to the checked folder itself, never through a link that could move.
        Some(Store { blobs: real, names })
    }

    /// The golden `name`'s text: its manifest hash, its blob, and the blob's bytes hashing to
    /// that name. Every failure is an `Err` naming what is wrong.
    pub fn read(&self, name: &str) -> Result<String, String> {
        let hash = self
            .names
            .get(name)
            .ok_or_else(|| format!("{name}: not in {MANIFEST}"))?;
        let path = self.blobs.join(hash);
        let bytes =
            std::fs::read(&path).map_err(|e| format!("{name}: blob {}: {e}", path.display()))?;
        if &sha256_hex(&bytes) != hash {
            return Err(format!(
                "{name}: blob {} does not hash to its name",
                path.display()
            ));
        }
        String::from_utf8(bytes).map_err(|e| format!("{name}: {e}"))
    }

    /// Re-mint golden `name`: write its blob (never over another) and its manifest line.
    pub fn write(&mut self, name: &str, text: &str) {
        manifest_locked(|| self.write_locked(name, text));
    }

    fn write_locked(&mut self, name: &str, text: &str) {
        let hash = sha256_hex(text.as_bytes());
        let blob = self.blobs.join(&hash);
        if !blob.exists() {
            crate::regen::write_golden(&blob, text).unwrap();
        }
        // The manifest as it is now: another test may have re-minted a golden meanwhile.
        self.names = parse_manifest(&std::fs::read_to_string(manifest_path()).unwrap());
        self.names.insert(name.to_string(), hash);
        crate::regen::write_golden(manifest_path(), render_manifest(&self.names)).unwrap();
    }

    /// Re-mint `counts` in [`COUNTS`]; its other lines, which other tests own, stay.
    fn pin_counts(&mut self, counts: &[(&str, usize)]) {
        manifest_locked(|| {
            self.names = parse_manifest(&std::fs::read_to_string(manifest_path()).unwrap());
            let old = match self.names.contains_key(COUNTS) {
                true => self.read(COUNTS).unwrap_or_else(|e| panic!("{e}")),
                false => String::new(),
            };
            self.write_locked(COUNTS, &counts_text(&old, counts));
        });
    }

    /// The golden names the manifest lists.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.names.keys().map(String::as_str)
    }

    /// After a re-mint: drop the manifest lines of goldens no longer written (a renamed or
    /// removed golden). The blobs stay: an older branch's manifest may still name them.
    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.names.retain(|n, _| keep(n));
        manifest_locked(|| {
            let mut now = parse_manifest(&std::fs::read_to_string(manifest_path()).unwrap());
            now.retain(|n, _| keep(n));
            crate::regen::write_golden(manifest_path(), render_manifest(&now)).unwrap();
        });
    }

    /// Every golden named `*.json`, as (name, text); a blob that cannot be read is an `Err`.
    pub fn json_goldens(&self) -> Vec<(String, Result<String, String>)> {
        self.names
            .keys()
            .filter(|n| n.ends_with(".json"))
            .map(|n| (n.clone(), self.read(n)))
            .collect()
    }
}

/// Compare `counts`, measured on CDO workspace `ws`, with the pinned ones: every name must be
/// pinned with exactly its number. `REGEN_TEMP_GOLDENS=1` pins them instead. A failure names the
/// counts, never a number: test logs get copied. To see the numbers, re-mint and compare the
/// two blobs in the store.
#[track_caller]
pub fn check_counts(ws: &Path, counts: &[(&str, usize)]) {
    let regen = crate::regen::regen_mode();
    let Some(mut store) = Store::open(ws, regen) else {
        return;
    };
    if regen {
        return store.pin_counts(counts);
    }
    let text = store.read(COUNTS).unwrap_or_else(|e| panic!("{e}"));
    let wrong = count_failures(&text, counts);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

fn count_failures(text: &str, counts: &[(&str, usize)]) -> Vec<String> {
    counts
        .iter()
        .filter_map(|(name, got)| {
            match text
                .lines()
                .find_map(|l| l.strip_prefix(name)?.strip_prefix('='))
            {
                None => Some(format!("{name}: no such count in {COUNTS}")),
                Some(pinned) if pinned == got.to_string() => None,
                Some(_) => Some(format!("{name}: not the count in {COUNTS}")),
            }
        })
        .collect()
}

/// [`COUNTS`]' text `old` with `counts` in it: sorted lines, `old`'s salt kept (a new file
/// gets a random one).
fn counts_text(old: &str, counts: &[(&str, usize)]) -> String {
    use std::hash::{BuildHasher, RandomState};
    let mut lines: BTreeMap<String, String> = old
        .lines()
        .map(|l| l.split_once('=').expect("a `<name>=<count>` line"))
        .map(|(n, v)| (n.to_string(), v.to_string()))
        .collect();
    lines.entry("salt".into()).or_insert_with(|| {
        let random = RandomState::new();
        format!("{:016x}{:016x}", random.hash_one(0), random.hash_one(1))
    });
    for (name, count) in counts {
        lines.insert(name.to_string(), count.to_string());
    }
    lines.iter().map(|(n, v)| format!("{n}={v}\n")).collect()
}

/// ⟨TLS-470⟩ A pinned count: a wrong number and a missing name are failures, every one is
/// named, no number is; a re-mint keeps the salt and the other tests' lines. Breaks: compare nothing, take
/// a missing name as right, a new salt per re-mint.
#[test]
fn cdo_goldens_counts_rules() {
    let text = counts_text("", &[("a", 7), ("a b", 12)]);
    let salt = text
        .lines()
        .find_map(|l| l.strip_prefix("salt="))
        .expect("a salt");
    assert_eq!(salt.len(), 32);
    assert_ne!(text, counts_text("", &[("a", 7), ("a b", 12)]), "random");
    assert!(count_failures(&text, &[("a", 7), ("a b", 12)]).is_empty());
    assert_eq!(
        count_failures(&text, &[("a", 1), ("a b", 12), ("b", 7)]),
        [
            format!("a: not the count in {COUNTS}"),
            format!("b: no such count in {COUNTS}"),
        ]
    );
    assert_eq!(
        counts_text(&text, &[("a", 8)]),
        format!("a=8\na b=12\nsalt={salt}\n")
    );
}

/// The helper's rules without a CDO workspace: the manifest round-trips and refuses a bad
/// line; a store reads back what it wrote and refuses a blob whose bytes changed. Breaks
/// (/work/.al-sem/tools-notes/tls449/proofs.md): drop the hash check in `read` -> the
/// tampered-blob row fails.
#[test]
fn cdo_goldens_store_rules() {
    let m = format!("{}  a.json\n{}  b.txt\n", "0".repeat(64), "f".repeat(64));
    assert_eq!(render_manifest(&parse_manifest(&m)), m);
    for bad in [
        "x  a\n",
        "0  a\n",
        &format!("{0}  a\n{0}  a\n", "0".repeat(64)),
    ] {
        assert!(
            std::panic::catch_unwind(|| parse_manifest(bad)).is_err(),
            "{bad:?}"
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let blobs = dir.path().join("blobs");
    std::fs::create_dir_all(&blobs).unwrap();
    let text = "{\"selector\": \"x\"}\n";
    let hash = sha256_hex(text.as_bytes());
    std::fs::write(blobs.join(&hash), text).unwrap();
    let store = Store {
        blobs: blobs.clone(),
        names: BTreeMap::from([("a.json".to_string(), hash.clone())]),
    };
    assert_eq!(store.read("a.json").as_deref(), Ok(text));
    assert!(store.read("b.json").is_err());
    std::fs::write(blobs.join(&hash), "{\"selector\": \"y\"}\n").unwrap();
    let e = store.read("a.json").unwrap_err();
    assert!(e.contains("does not hash to its name"), "{e}");
    assert!(!in_git_tree(dir.path()));
    assert!(in_git_tree(Path::new(env!("CARGO_MANIFEST_DIR"))));
}
