//! ⟨TLS-449⟩ The CDO rendering goldens: content-addressed, kept OUT of the public repo.
//!
//! They are analyzer output on the pinned baseline workspace, so they never go in the
//! repository (owner decision 2026-12-21). The repo keeps only [`MANIFEST`]: one line per
//! golden, `<sha256>  <name>`, sorted by name. Every blob holds one random `salt=` line, because
//! the hash of a short text is found by trying guesses; [`Store::read`] takes it off a golden.
//! The bytes live in a private store as `blobs/<sha256>`, outside any git work tree:
//! `ALSEM_CDO_GOLDENS` when set, else beside the CDO workspace's checkout,
//! `<parent of its git top>/<top's name>.private-goldens/cli-output/cdo`.
//!
//! Each branch's manifest names its own goldens, so a re-mint (`REGEN_TEMP_GOLDENS=1` with
//! `CDO_WS`) writes new blobs and rewrites the manifest: a reviewable manifest diff that lands
//! with the branch, while master and every other tree keep reading theirs. Blobs are never
//! deleted. A missing store, a missing blob or one whose bytes do not hash to its name fails
//! under `ENFORCE_CDO_WS=1` (cdo-gate checks the store before its test phases too).
//!
//! The store also holds what other tests expect of that workspace: counts and ceilings
//! ([`COUNTS`]) and hand-written rows ([`CASES`]).

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The committed manifest, relative to the crate root.
pub const MANIFEST: &str = "tests/cli-output-goldens/cdo.manifest";

/// ⟨TLS-470⟩ The exact counts of the baseline workspace that tests pin ([`check_counts`]), one
/// `<name>=<count>` line each: the owner allows none of them in the public repo. Its `salt=`
/// line is one of its own lines.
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

fn new_salt() -> String {
    use std::hash::{BuildHasher, RandomState};
    let random = RandomState::new();
    format!("{:016x}{:016x}", random.hash_one(0), random.hash_one(1))
}

/// Whether file `name` writes its salt line itself; any other blob is a text and, after it, one.
fn salts_itself(name: &str) -> bool {
    name == COUNTS || name.ends_with(CASES)
}

/// What blob text `blob` of file `name` holds, its added salt line taken off. `None` unless it
/// has exactly one salt line, in its place.
fn unsalted<'a>(name: &str, blob: &'a str) -> Option<&'a str> {
    let mut salts = blob.lines().filter_map(|l| l.strip_prefix("salt="));
    let salt = salts.next()?;
    if salts.next().is_some() || salt.len() != 32 || !salt.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match salts_itself(name) {
        true => Some(blob),
        false => blob.strip_suffix(&format!("\nsalt={salt}\n")),
    }
}

/// The store of one CDO run.
pub struct Store {
    manifest: PathBuf,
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
        Some(Store {
            manifest: manifest_path(),
            blobs: real,
            names,
        })
    }

    /// The golden `name`'s text: its manifest hash, its blob, the blob's bytes hashing to that
    /// name, and its salt line. Every failure is an `Err` naming what is wrong, never the text.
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
        let blob = String::from_utf8(bytes).map_err(|e| format!("{name}: {e}"))?;
        unsalted(name, &blob).map(str::to_string).ok_or_else(|| {
            format!(
                "{name}: blob {} has not exactly one random `salt=` line in its place (minted \
                 with an older helper: rebase and mint again)",
                path.display()
            )
        })
    }

    /// Re-mint golden `name`: write its blob (never over another) and its manifest line. An
    /// unchanged text keeps both, so the manifest diff shows what moved. That needs its old blob:
    /// re-mint only where the store is complete.
    pub fn write(&mut self, name: &str, text: &str) {
        manifest_locked(|| self.write_locked(name, text));
    }

    fn write_locked(&mut self, name: &str, text: &str) {
        // The manifest as it is now: another test may have re-minted a golden meanwhile.
        self.names = parse_manifest(&std::fs::read_to_string(&self.manifest).unwrap());
        if self.read(name).as_deref() == Ok(text) {
            return;
        }
        let text = match salts_itself(name) {
            true => text.to_string(),
            false => format!("{text}\nsalt={}\n", new_salt()),
        };
        assert!(
            unsalted(name, &text).is_some(),
            "{name}: not written: a text has no `salt=` line of its own, a counts file one"
        );
        let hash = sha256_hex(text.as_bytes());
        let blob = self.blobs.join(&hash);
        if !blob.exists() {
            crate::regen::write_golden(&blob, text).unwrap();
        }
        self.names.insert(name.to_string(), hash);
        crate::regen::write_golden(&self.manifest, render_manifest(&self.names)).unwrap();
    }

    /// Re-mint `counts`, measured on workspace commit `head`, in [`COUNTS`]; its other lines,
    /// which other tests own, stay.
    #[track_caller]
    fn pin_counts(&mut self, head: &str, counts: &[(&str, usize, Pin)]) {
        let moved = manifest_locked(|| {
            self.names = parse_manifest(&std::fs::read_to_string(&self.manifest).unwrap());
            same_commit(self, head).unwrap_or_else(|e| panic!("{e}"));
            let old = match self.names.contains_key(COUNTS) {
                true => self.read(COUNTS).unwrap_or_else(|e| panic!("{e}")),
                false => String::new(),
            };
            let (text, moved) = remint(&old, counts).unwrap_or_else(|e| panic!("{e}"));
            self.write_locked(COUNTS, &text);
            moved
        });
        // Not `eprintln!`: libtest hides what a passing test prints with it.
        use std::io::Write;
        let _ = std::io::stderr().write_all(moved.as_bytes());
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
            let mut now = parse_manifest(&std::fs::read_to_string(&self.manifest).unwrap());
            now.retain(|n, _| keep(n));
            crate::regen::write_golden(&self.manifest, render_manifest(&now)).unwrap();
        });
    }
}

/// How a measured count must stand to its pinned one.
#[derive(Clone, Copy)]
enum Pin {
    Exact,
    /// At most the pinned count plus this many percent of it.
    AtMost(usize),
}

impl Pin {
    fn holds(self, pinned: usize, got: usize) -> bool {
        match self {
            Pin::Exact => got == pinned,
            // Rounded up, or a short answer's line count would have no room.
            Pin::AtMost(room) => got <= pinned + (pinned * room).div_ceil(100),
        }
    }
}

/// Compare `counts`, measured on CDO workspace `ws`, with the pinned ones: every name must be
/// pinned with exactly its number. `REGEN_TEMP_GOLDENS=1` pins them instead, and prints which
/// ones moved up or down: the public diff shows only a hash, so put that list on the task's
/// card. No output holds a number: test logs get copied. To see the numbers, re-mint and
/// compare the two blobs in the store.
#[track_caller]
pub fn check_counts(ws: &Path, counts: &[(&str, usize)]) {
    let pins: Vec<_> = counts.iter().map(|&(n, c)| (n, c, Pin::Exact)).collect();
    check(ws, &pins);
}

/// [`check_counts`] for ceilings, `(name, measured, room)`: at most the pinned count plus
/// `room` percent of it. A re-mint only lowers a ceiling. One that has to rise gets a new name
/// in its test, so that the rise shows in the public diff.
#[track_caller]
pub fn check_ceilings(ws: &Path, counts: &[(&str, usize, usize)]) {
    let pins: Vec<_> = counts
        .iter()
        .map(|&(n, c, room)| (n, c, Pin::AtMost(room)))
        .collect();
    check(ws, &pins);
}

#[track_caller]
fn check(ws: &Path, counts: &[(&str, usize, Pin)]) {
    let regen = crate::regen::regen_mode();
    let Some(mut store) = Store::open(ws, regen) else {
        return;
    };
    if regen {
        let head = std::process::Command::new("git")
            .arg("-C")
            .arg(ws)
            .args(["rev-parse", "HEAD"])
            .output()
            .expect("run git");
        return store.pin_counts(String::from_utf8_lossy(&head.stdout).trim(), counts);
    }
    let text = store.read(COUNTS).unwrap_or_else(|e| panic!("{e}"));
    let wrong = count_failures(&text, counts);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Counts are re-minted only on the workspace commit the store's stamp names. A test that
/// writes the stamp (`output_cdo::stamp_matches`) moves it first: then the stamp's manifest
/// line moves too.
fn same_commit(store: &Store, head: &str) -> Result<(), String> {
    let stamp = store
        .read("STAMP.json")
        .map_err(|e| format!("{e}; re-mint `output_cdo::` first, it writes the stamp"))?;
    if head.len() == 40 && stamp.contains(&format!("\"{head}\"")) {
        return Ok(());
    }
    Err(
        "the CDO workspace is not at STAMP.json's commit: check `CDO_WS`; after a deliberate \
         move re-mint `output_cdo::` first, twice if this is that run"
            .into(),
    )
}

/// The ending of a hand-written case file (⟨TLS-522⟩): expected rows that say what single
/// routines of the workspace do. No re-mint writes or drops one. To change one, put the new
/// file in the store as `blobs/<its sha256>` and edit its manifest line. One of its lines is
/// `salt=<32 random hex digits>`.
pub const CASES: &str = ".cases.tsv";

/// One field of a case row. No failure text may hold it (test logs get copied): `{:?}` hides
/// it, and it has no `{}`. A message names the case file and the row's number instead.
#[derive(Clone, PartialEq)]
pub struct Private(String);

impl Private {
    /// The text itself, to compare or to ask with. Never in a message: use `assert!` with a
    /// text of its own, not `assert_eq!`. The number of rows is private too.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Private {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<private>")
    }
}

/// The rows of case file `name` + [`CASES`], split at tabs. `None` (skip) as [`Store::open`];
/// a missing or empty case file fails.
#[track_caller]
pub fn cases(ws: &Path, name: &str) -> Option<Vec<Vec<Private>>> {
    let store = Store::open(ws, false)?;
    Some(case_rows(&store, name).unwrap_or_else(|e| panic!("{e}")))
}

fn case_rows(store: &Store, name: &str) -> Result<Vec<Vec<Private>>, String> {
    let name = format!("{name}{CASES}");
    let text = store.read(&name)?;
    let rows: Vec<&str> = text.lines().filter(|l| !l.starts_with("salt=")).collect();
    if rows.is_empty() || rows.iter().any(|l| l.trim().is_empty()) {
        return Err(format!("{name}: no rows, or a blank line"));
    }
    Ok(rows
        .iter()
        .map(|l| l.split('\t').map(|f| Private(f.into())).collect())
        .collect())
}

/// The number pinned for `name` in [`COUNTS`]' text.
fn pinned(text: &str, name: &str) -> Option<usize> {
    let n = text
        .lines()
        .find_map(|l| l.strip_prefix(name)?.strip_prefix('='))?;
    Some(
        n.parse()
            .unwrap_or_else(|_| panic!("{name}: not a number in {COUNTS}")),
    )
}

fn count_failures(text: &str, counts: &[(&str, usize, Pin)]) -> Vec<String> {
    counts
        .iter()
        .filter_map(|&(name, got, pin)| match (pinned(text, name), pin) {
            (None, _) => Some(format!("{name}: no such count in {COUNTS}")),
            (Some(old), _) if pin.holds(old, got) => None,
            (_, Pin::Exact) => Some(format!("{name}: not the count in {COUNTS}")),
            (_, Pin::AtMost(_)) => Some(format!("{name}: above the ceiling in {COUNTS}")),
        })
        .collect()
}

/// A re-mint of [`COUNTS`]' text `old`: the new text, and one line per count that moved, with
/// its direction. An `Err`, and nothing pinned, when a ceiling would have to rise.
fn remint(old: &str, counts: &[(&str, usize, Pin)]) -> Result<(String, String), String> {
    let (mut pin, mut moved, mut rises) = (Vec::new(), String::new(), Vec::new());
    for &(name, got, how) in counts {
        let way = match (pinned(old, name), how) {
            (None, _) => "new",
            (Some(p), _) if got < p => "down",
            (Some(p), Pin::Exact) if got > p => "up",
            (Some(p), Pin::AtMost(_)) if !how.holds(p, got) => {
                rises.push(format!(
                    "{name}: rises above its ceiling: explain it, then give the count a new name"
                ));
                continue;
            }
            _ => continue,
        };
        moved += &format!("{COUNTS}: {name}: {way}\n");
        pin.push((name, got));
    }
    match rises.is_empty() {
        true => Ok((counts_text(old, &pin), moved)),
        false => Err(rises.join("\n")),
    }
}

/// [`COUNTS`]' text `old` with `counts` in it: sorted lines, `old`'s salt kept (a new file
/// gets a random one).
fn counts_text(old: &str, counts: &[(&str, usize)]) -> String {
    let mut lines: BTreeMap<String, String> = old
        .lines()
        .map(|l| l.split_once('=').expect("a `<name>=<count>` line"))
        .map(|(n, v)| (n.to_string(), v.to_string()))
        .collect();
    lines.entry("salt".into()).or_insert_with(new_salt);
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
    let exact = |c: &[(&'static str, usize)]| -> Vec<(&'static str, usize, Pin)> {
        c.iter().map(|&(n, c)| (n, c, Pin::Exact)).collect()
    };
    assert!(count_failures(&text, &exact(&[("a", 7), ("a b", 12)])).is_empty());
    assert_eq!(
        count_failures(&text, &exact(&[("a", 1), ("a b", 12), ("b", 7)])),
        [
            format!("a: not the count in {COUNTS}"),
            format!("b: no such count in {COUNTS}"),
        ]
    );
    // Above the pin fails too. Break: `>=` for `==` in `holds`.
    assert_eq!(count_failures(&text, &exact(&[("a", 8)])).len(), 1);
    assert_eq!(
        counts_text(&text, &[("a", 8)]),
        format!("a=8\na b=12\nsalt={salt}\n")
    );
}

/// ⟨TLS-522⟩ Ceilings and re-mints: a count at its limit holds and one above it fails, room
/// included; a missing name fails; a re-mint lowers a ceiling, never raises one, and names
/// every count that moved with its direction. Breaks: `<` for `<=` in `holds`; no room; let a
/// ceiling rise; pin the others when one rises; leave out a direction.
#[test]
fn cdo_goldens_ceiling_rules() {
    let text = "a=100\nb=200\nc=5\nsalt=s\n";
    let at_most = |room| Pin::AtMost(room);
    let fails = |name, got, room| count_failures(text, &[(name, got, at_most(room))]);
    for (got, room, ok) in [
        (100, 0, true),
        (101, 0, false),
        (102, 2, true),
        (103, 2, false),
        (1, 0, true),
    ] {
        assert_eq!(fails("a", got, room).is_empty(), ok, "{got} room {room}");
    }
    assert!(fails("c", 6, 2).is_empty(), "room is rounded up");
    assert!(!fails("c", 7, 2).is_empty() && !fails("c", 6, 0).is_empty());
    assert_eq!(
        fails("a", 103, 2),
        [format!("a: above the ceiling in {COUNTS}")]
    );
    assert_eq!(fails("d", 1, 0), [format!("d: no such count in {COUNTS}")]);

    let (new, moved) = remint(
        text,
        &[
            ("a", 90, at_most(0)),
            ("b", 201, Pin::Exact),
            ("c", 5, Pin::Exact),
            ("d", 3, at_most(2)),
        ],
    )
    .unwrap();
    assert_eq!(new, "a=90\nb=201\nc=5\nd=3\nsalt=s\n");
    assert_eq!(
        moved,
        format!("{COUNTS}: a: down\n{COUNTS}: b: up\n{COUNTS}: d: new\n")
    );
    let (_, moved) = remint(text, &[("b", 199, Pin::Exact)]).unwrap();
    assert_eq!(moved, format!("{COUNTS}: b: down\n"));
    // Within its room a ceiling stays where it is.
    let within = remint(text, &[("a", 102, at_most(2))]).unwrap();
    assert_eq!(within, (text.to_string(), String::new()));
    let e = remint(text, &[("b", 1, Pin::Exact), ("a", 101, at_most(0))]).unwrap_err();
    assert!(
        e.starts_with("a: rises above its ceiling") && e.lines().count() == 1,
        "{e}"
    );
}

/// ⟨TLS-522⟩ A case file gives its rows; a missing or empty one fails, so a test never has
/// "nothing to check", and so does one without its salt. No failure text holds a row's text.
/// Breaks: return no rows instead of the `Err`; let `unsalted` take a file without a salt;
/// derive `Debug` for [`Private`]; put the row into the `Err`.
#[test]
fn cdo_goldens_case_rules() {
    let dir = tempfile::tempdir().unwrap();
    let salt = format!("salt={}\n", "0".repeat(32));
    let texts = [
        ("a", format!("{salt}x\ty z\nw\n")),
        ("empty", String::new()),
        ("none", salt.clone()),
        ("blank", format!("{salt}MARKER\n\n")),
        ("unsalted", "MARKER\ty z\nw\n".to_string()),
        ("marked", format!("{salt}MARKER\tMARKER\n")),
    ];
    let blob = |text: &str| {
        let hash = sha256_hex(text.as_bytes());
        std::fs::write(dir.path().join(&hash), text).unwrap();
        hash
    };
    let mut store = Store {
        manifest: dir.path().join("manifest"),
        blobs: dir.path().to_path_buf(),
        names: texts
            .iter()
            .map(|(name, text)| (format!("{name}{CASES}"), blob(text)))
            .collect(),
    };
    // Counts go to the stamp's commit only. Break: no `same_commit` in `pin_counts`.
    let (head, other) = ("a".repeat(40), "b".repeat(40));
    assert!(same_commit(&store, &head).is_err(), "no stamp");
    let stamp = blob(&format!("{{\"workspace_git_sha\": \"{head}\"}}\n{salt}"));
    store.names.insert("STAMP.json".into(), stamp);
    assert!(same_commit(&store, &head).is_ok());
    assert!(same_commit(&store, "").is_err());
    std::fs::write(&store.manifest, render_manifest(&store.names)).unwrap();
    let pin = std::panic::AssertUnwindSafe(|| store.pin_counts(&other, &[("a", 1, Pin::Exact)]));
    let refused = std::panic::catch_unwind(pin).unwrap_err();
    let why = refused.downcast_ref::<String>().expect("a message");
    assert!(why.contains("STAMP.json's commit"), "{why}");
    store.pin_counts(&head, &[("a", 1, Pin::Exact)]);
    assert_eq!(pinned(&store.read(COUNTS).unwrap(), "a"), Some(1));
    let field = |text: &str| Private(text.into());
    assert!(
        case_rows(&store, "a").unwrap() == [vec![field("x"), field("y z")], vec![field("w")]],
        "the rows of `a`"
    );
    for bad in ["empty", "none", "blank", "unsalted", "not-there"] {
        let e = case_rows(&store, bad).expect_err(bad);
        assert!(!e.contains("MARKER"), "{bad}");
    }
    let marked = case_rows(&store, "marked").unwrap();
    assert!(marked[0][0].0 == "MARKER");
    let differ = std::panic::AssertUnwindSafe(|| assert_eq!(marked, [[field("other")]]));
    let refused = std::panic::catch_unwind(differ).unwrap_err();
    let why = refused.downcast_ref::<String>().expect("a message");
    assert!(why.contains("<private>") && !why.contains("MARKER"));
}

/// The helper's rules without a CDO workspace: the manifest round-trips and refuses a bad
/// line; a store reads back what it wrote; a re-mint of an unchanged text moves nothing, one of
/// a changed text gives a new blob and keeps the old; a blob without a salt line, with two, or
/// whose bytes changed is refused, and no message shows a salt or the text. Breaks: drop the
/// hash check in `read`; drop the unchanged check or the salt check in `write_locked`; one fixed
/// salt; let `unsalted` take a blob with no salt line, or with two.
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
    let manifest = dir.path().join("manifest");
    std::fs::write(&manifest, "").unwrap();
    let mut store = Store {
        manifest: manifest.clone(),
        blobs: blobs.clone(),
        names: BTreeMap::new(),
    };
    let lines = || std::fs::read_to_string(&manifest).unwrap();
    // The salt line changes no text, whatever its end.
    for text in [
        "",
        "x\r\n",
        "{\"selector\": \"x\"}\n",
        "{\"selector\": \"x\"}",
    ] {
        store.write("a.json", text);
        assert_eq!(store.read("a.json").as_deref(), Ok(text));
        let first = lines();
        store.write("a.json", text);
        assert!(lines() == first, "an unchanged text keeps its blob");
        assert_ne!(store.names["a.json"], sha256_hex(text.as_bytes()));
    }
    assert_eq!(std::fs::read_dir(&blobs).unwrap().count(), 4);
    assert!(store.read("b.json").is_err());
    store.write("b.json", "{\"selector\": \"x\"}");
    assert_ne!(store.names["a.json"], store.names["b.json"], "random");
    let own = std::panic::AssertUnwindSafe(|| store.write("c.txt", "a\nsalt=b\n"));
    assert!(std::panic::catch_unwind(own).is_err(), "its own salt line");

    // Two stores on one manifest: neither loses the other's line, nor a count. Break: no
    // re-read of the manifest in `write_locked`, or in `pin_counts`.
    let mut other = Store {
        manifest: manifest.clone(),
        blobs: blobs.clone(),
        names: BTreeMap::new(),
    };
    let head = "a".repeat(40);
    other.write("STAMP.json", &format!("\"{head}\""));
    store.write("d.json", "d");
    other.pin_counts(&head, &[("one", 1, Pin::Exact)]);
    store.pin_counts(&head, &[("two", 2, Pin::Exact)]);
    let now = parse_manifest(&lines());
    for name in ["a.json", "b.json", "d.json", "STAMP.json", COUNTS] {
        assert!(now.contains_key(name), "{name} is lost");
    }
    let counts = store.read(COUNTS).unwrap();
    assert_eq!(
        (pinned(&counts, "one"), pinned(&counts, "two")),
        (Some(1), Some(2))
    );

    let salt = "5a17".repeat(8);
    for bad in [
        "secret\n".to_string(),
        "secret\nsalt=5a17\n".into(),
        format!("salt={salt}\nsecret\n"),
        format!("secret\nsalt={salt}\nsalt={salt}\n"),
    ] {
        let hash = sha256_hex(bad.as_bytes());
        std::fs::write(blobs.join(&hash), &bad).unwrap();
        store.names.insert("bad.txt".into(), hash);
        let e = store.read("bad.txt").expect_err("a bad salt line");
        assert!(e.contains("exactly one random `salt=` line"), "{e}");
        assert!(!e.contains("secret") && !e.contains(&salt), "{e}");
    }

    let blob = blobs.join(&store.names["a.json"]);
    std::fs::write(blob, "{\"selector\": \"y\"}\n").unwrap();
    let e = store.read("a.json").unwrap_err();
    assert!(e.contains("does not hash to its name"), "{e}");
    assert!(!in_git_tree(dir.path()));
    assert!(in_git_tree(Path::new(env!("CARGO_MANIFEST_DIR"))));
}
