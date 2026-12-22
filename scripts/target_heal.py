#!/usr/bin/env python3
''''exec python3 "$0" "$@" || exit 127 #''' # TLS-306: under bash or sh, run as Python
# cdo-slot-guard: none skip=build,cdo reason=runs only `cargo metadata`, which builds nothing; names alsem only in its doc
# test-hooks: TARGET_HEAL_BOOT_ID TARGET_HEAL_TEST TARGET_HEAL_TEST_POINT
__doc__ = """scripts/target_heal.py: build folders a crash may have damaged are rebuilt (TLS-308).

On 2026-12-11 server1 crashed and left zero-size `.o` files in a gate's `target/cdo`.
Cargo's fingerprints still called them fresh, and the next landing failed at the link.
A crash can also leave a file cut short but not empty, which nothing can tell from a
good one. So, before a gate entry builds in a profile folder (`target/debug`,
`target/cdo`, `target/gate-release/release-fast`, ...), the folder is RESET (below)
when any of these holds:

- a new or unknown boot: the folder's marker `.target-heal-boot` is missing,
  malformed, or names another `/proc/sys/kernel/random/boot_id`. No clean-shutdown
  evidence is visible from the container (sleep.jsonl has no boot or shutdown line,
  no journal), so every new boot counts as unclean;
- a zero-size output that is never legitimately empty: `deps/*.rlib|.a|.so`, any
  `deps/*.o` but rustc's `*.rcgu.o` link temporaries, an empty executable (top level,
  `deps/`, `build/`, `examples/`), a build script's `out/**` object, any `incremental/`
  file but its `*.lock` and the files of an unfinished session (`s-*-working/`, which
  rustc never loads: it deletes them at its next session), and a lib unit's `.rmeta`
  (its `.fingerprint/*-<hash>/` holds `lib-*`; probed on 1.96: every lib `.rmeta`,
  check-only included, is non-empty, every empty one is a `bin-*` or `test-*` stub);
- a file or folder of it that cannot be read (fail closed);
- a reset of it that did not finish (its `.heal-resetting` record, in every mode);
- an ABANDONED in-flight record (`.heal-inflight/<pid>.<start>` whose process is
  gone): a gate entry that was killed (or crashed) while it built there. Cargo marks a
  unit dirty before it compiles it, so a killed cargo leaves nothing fresh-looking;
  this rule makes even that case a reset, so only a crash in the middle of a write can
  leave a cut file that looks fresh, and the boot rule covers that. An entry that ends
  normally (any exit code) removes its own record (`done`); no other process's record is
  ever cleared but by a reset.

Legitimately empty (design r3a, measured on every real target 2026-12-12):
`.fingerprint/` files (cargo empties a unit's fingerprint before compiling it), the
stubs above, rustc's `*.rcgu.o`, a build script's `output`/`stderr`. Any other empty
file (a `.dwo`, ...) is reported once per check and left.

A reset (design r3, /work/.al-sem/tools-notes/tls308/design.md) runs under the
folder's heal lock (`<real parent>/.heal-<real name>.lock`, never moved) taken
EXCLUSIVE, and cargo's own three lock files (`.cargo-lock`, `.cargo-build-lock`,
`.cargo-artifact-lock`: cargo 1.96 takes the last two exclusive while it builds,
probes.md) taken exclusive, all or none. In order: in every folder of the set the
`.heal-resetting` record is written and the marker unlinked (both fsynced); then each
folder's `.fingerprint/` and every other child but cargo's lock files and the record
move into `<name>.untrusted-<boot8>-<pid>-<start>` beside it (the lock inodes stay);
the markers are written and the records removed only after the whole set is done;
the asides are deleted after the locks go back to shared. A kill at any point leaves
a record or no marker, so the next entry resets again. With `--target T` the set is
the triple's profile AND the host profile: cargo locks both in one run.

A check first takes the heal lock SHARED, so entries that find nothing to do never
wait on each other; only a reset takes it exclusive, and then reads the reasons again
(a peer may have reset first). After a reset the lock goes back to shared and the whole
check runs again (a peer's reset may have started and died in the downgrade), at most
three rounds. A wait for a lock says what it waits on and for how long, and on a
timeout (exit 3) names the holders (/proc/locks).

A gate entry holds the heal lock shared for its run through `hold`: a process of its
own that keeps the lock until the entry's shell ends or it is stopped. Its descriptors
are close-on-exec, so no cargo, test binary or alsem the entry starts (or leaks)
inherits them. The entry stops it before any wait for a timed slot.

On a GitHub-hosted Linux runner (GITHUB_ACTIONS=true and RUNNER_ENVIRONMENT=github-hosted;
GITHUB_ACTIONS alone is a local run, TLS-316) the boot rule is off (the other rules hold):
ci.yml's rust-cache steps save only after a successful job (no `cache-on-failure`;
the action's `post-if` is `success() || env.CACHE_ON_FAILURE == 'true'`), so a
restored target never holds a crash-cut output. Windows and macOS, in CI too (the
in-flight records and the holder's owner watch read /proc): report-only, an approved
exclusion, card TLS-315.

Usage:
  target_heal.py resolve [--target-dir D]     (the target dir cargo uses from here)
  target_heal.py hold --target-dir D [--target T] --owner PID [--force] [--wait S] <profile>...
        check, reset if needed, print `held` and keep the heal locks shared until the
        process PID ends (or this is stopped); `unchecked` when this host is not
        checked; `failed <exit>` on an error
  target_heal.py heal --target-dir D [--target T] [--force] [--wait S] <profile>...
  target_heal.py done --target-dir D [--target T] --owner PID <profile>...
  target_heal.py stat <file>          ('<ino> <mtime_ns> <size>', for snapshot --stat)
  target_heal.py snapshot [--elf] --stat '<ino> <mtime_ns> <size>' <src> <dst>
  target_heal.py seed <source target> <new target>
  target_heal.py reclaim <target folder>   (prune-worktrees' reclaim)
  target_heal.py scan <profile folder>...      (report only, changes nothing)

A profile is a cargo profile name (dev and test -> debug, release and bench ->
release). `hold`, `heal` and `done` act only on the target dir they are given; the
caller resolves it once (`resolve`) and gives the same dir to its cargo
(CARGO_TARGET_DIR), so the folder checked is the folder built. `resolve` gives
CARGO_TARGET_DIR (made absolute from here) when it is set, else `cargo metadata`'s
target directory (which honours CARGO_BUILD_TARGET_DIR, config files and the
workspace this folder belongs to); under TARGET_HEAL_TEST=1 it never falls back to
cargo (a test names its target). Layouts this cannot lock as cargo does are refused,
for a given dir too: a build dir apart from the target dir, and an implicit
`build.target` (CARGO_BUILD_TARGET, CARGO_BUILD_BUILD_DIR, or `build.target` /
`build.build-dir` in a config file cargo reads).

Exit: 0 done (or nothing to do); 2 usage (or no target dir given); 3 a lock not taken
in time; 4 a reset or snapshot failed; 5 a layout refused; 6 a test hook set outside a
test.
Test hooks (a real run sets none; land refuses them): TARGET_HEAL_BOOT_ID (the boot
id; empty = unreadable) and TARGET_HEAL_TEST_POINT (`<point>:die`, or
`<point>:pause:<file>`: create `<file>.reached`, wait up to 60 s for `<file>`), both
honoured only with TARGET_HEAL_TEST=1. Points: `marker-unlinked` (a reset's records
written and markers unlinked, nothing moved yet), `fingerprints-moved`, `downgraded`
(after a reset, the lock shared again, before the check runs again), `checked` (in
`hold`, before `held`).
"""
try:
    import fcntl
except ImportError:  # Windows: mode() is "off" there (TLS-315)
    fcntl = None
import glob
import hashlib
import json
import os
import re
import select
import shutil
import stat as statmod
import subprocess
import sys
import tempfile
import time
import tomllib

MARKER = ".target-heal-boot"
INFLIGHT = ".heal-inflight"
RESETTING = ".heal-resetting"
CARGO_LOCKS = (".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock")
WAIT_S = 900
UNSUPPORTED = "build outputs not checked on this host (TLS-315)"
PROFILE_DIRS = {"dev": "debug", "test": "debug", "release": "release", "bench": "release"}
UUID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")
ELF_MAGIC = b"\x7fELF"


class HealError(Exception):
    def __init__(self, code, msg):
        super().__init__(msg)
        self.code = code


def say(msg):
    try:
        print(f"target-heal: {msg}", flush=True)
    except OSError:
        # A message that cannot be written (stdout on /dev/full) never stops a check;
        # stdout is dropped so the exit flush cannot fail the run either.
        sys.stdout = open(os.devnull, "w")


def testing():
    return os.environ.get("TARGET_HEAL_TEST") == "1"


def check_hooks():
    # Literal names, so the gate-env check sees each read.
    for k, v in (("TARGET_HEAL_BOOT_ID", os.environ.get("TARGET_HEAL_BOOT_ID")),
                 ("TARGET_HEAL_TEST_POINT", os.environ.get("TARGET_HEAL_TEST_POINT"))):
        if v is not None and not testing():
            raise HealError(6, f"{k} is a test hook (set without TARGET_HEAL_TEST=1)")


def point(name):
    """A test hook's stop at `name` (see the module doc); nothing in a real run."""
    spec = os.environ.get("TARGET_HEAL_TEST_POINT")
    if not spec or not testing():
        return
    at, _, action = spec.partition(":")
    if at != name:
        return
    if action == "die":
        os._exit(9)
    if action.startswith("pause:"):
        path = action[len("pause:"):]
        open(path + ".reached", "w").close()
        deadline = time.monotonic() + 60
        while not os.path.exists(path) and time.monotonic() < deadline:
            time.sleep(0.05)


def boot_id():
    """This boot's id, or None when it cannot be read (then nothing is trusted)."""
    hook = os.environ.get("TARGET_HEAL_BOOT_ID")
    if hook is not None:
        if not testing():
            raise HealError(6, "TARGET_HEAL_BOOT_ID is a test hook (set without TARGET_HEAL_TEST=1)")
        return hook or None
    try:
        with open("/proc/sys/kernel/random/boot_id") as f:
            b = f.read().strip()
    except OSError:
        return None
    return b if UUID.fullmatch(b) else None


def mode():
    """full (Linux), ci (a GitHub-hosted Linux runner: no boot rule; the same test as
    build-entry's `cdo_slot_unavailable`, TLS-316), off (TLS-315: Windows
    and macOS, a macOS runner too, r2: the in-flight records need /proc)."""
    if fcntl is None or not sys.platform.startswith("linux"):
        return "off"
    hosted = (os.environ.get("GITHUB_ACTIONS") == "true"
              and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted")
    return "ci" if hosted else "full"


def config_files(cwd):
    found, d = [], os.path.realpath(cwd)
    while True:
        found += [os.path.join(d, ".cargo", n) for n in ("config.toml", "config")]
        up = os.path.dirname(d)
        if up == d:
            break
        d = up
    home = os.environ.get("CARGO_HOME") or os.path.join(os.path.expanduser("~"), ".cargo")
    found += [os.path.join(home, n) for n in ("config.toml", "config")]
    return [p for p in dict.fromkeys(found) if os.path.isfile(p)]


def layout_refusal(cwd):
    """Why cargo's layout here is one this cannot lock as cargo does, or None."""
    # Literal names, so the gate-env check sees each read.
    if os.environ.get("CARGO_BUILD_TARGET"):
        return "CARGO_BUILD_TARGET is set"
    if os.environ.get("CARGO_BUILD_BUILD_DIR"):
        return "CARGO_BUILD_BUILD_DIR is set"
    for p in config_files(cwd):
        try:
            with open(p, "rb") as f:
                build = tomllib.load(f).get("build", {})
        except (OSError, tomllib.TOMLDecodeError) as e:
            return f"{p} cannot be read ({e})"
        for key in ("target", "build-dir"):
            if isinstance(build, dict) and key in build:
                return f"{p} sets build.{key}"
    return None


def check_layout(cwd):
    why = layout_refusal(cwd)
    if why:
        raise HealError(5, f"a cargo layout this cannot lock as cargo does: {why}")


def resolve(cwd, given=None):
    """The target dir cargo uses from `cwd` (see the module doc), absolute."""
    check_layout(cwd)
    if given:
        return os.path.abspath(given)
    if os.environ.get("CARGO_TARGET_DIR"):
        return os.path.abspath(os.environ["CARGO_TARGET_DIR"])
    if testing():
        raise HealError(2, "under TARGET_HEAL_TEST=1 the target dir is never guessed: "
                           "set CARGO_TARGET_DIR or pass --target-dir")
    try:
        r = subprocess.run(["cargo", "metadata", "--no-deps", "--offline", "--format-version", "1"],
                           cwd=cwd, capture_output=True, text=True, check=True)
        meta = json.loads(r.stdout)
        td, bd = meta["target_directory"], meta.get("build_directory")
    except (OSError, subprocess.CalledProcessError, ValueError, KeyError, TypeError) as e:
        raise HealError(5, f"cargo metadata failed in {cwd}: {e}")
    if bd and os.path.realpath(bd) != os.path.realpath(td):
        raise HealError(5, f"the build dir {bd} is apart from the target dir {td}")
    return td


def profile_set(td, profiles, triple=None):
    """The real (symlinks resolved) profile folders a build of `profiles` locks.
    ⟨TLS-307⟩ A symlink below the target root is refused (HealError 5): the build
    lock (`.cdo-speed-build.lock`) sits at the target root, so a profile aliased
    into another root (or onto another profile) would be built under two locks.
    A symlink at the root itself is fine: every path goes through it. Checked before
    any folder is made (a live link would make folders in the other root; a dangling
    one would fail `makedirs`; r1, Fable M4), and again after."""
    rels = []
    for p in profiles:
        name = PROFILE_DIRS.get(p, p)
        if triple:
            rels.append(os.path.join(triple, name))
        rels.append(name)

    def refuse(d, r):
        raise HealError(5, f"{d} is a link to {r}: a profile folder must not be "
                           "aliased below the target dir (one build lock per folder)")

    root = os.path.realpath(td)
    real = []
    for rel in rels:
        parts = rel.split(os.sep)
        for i in range(1, len(parts) + 1):
            p = os.path.join(td, *parts[:i])
            if os.path.islink(p):
                refuse(p, os.path.realpath(p))
        d = os.path.join(td, rel)
        os.makedirs(d, exist_ok=True)
        r = os.path.realpath(d)
        if r != os.path.join(root, rel):
            refuse(d, r)
        real.append(r)
    return sorted(dict.fromkeys(real))


def heal_lock_path(d):
    d = os.path.realpath(d)
    return os.path.join(os.path.dirname(d), f".heal-{os.path.basename(d)}.lock")


def lock_paths(dirs):
    return sorted(dict.fromkeys(heal_lock_path(d) for d in dirs))


def proc_start(pid):
    """The start time of a running process, or None (gone, or a zombie: an ended
    owner its parent has not reaped yet counts as gone)."""
    try:
        with open(f"/proc/{pid}/stat") as f:
            fields = f.read().rsplit(") ", 1)[1].split()
    except (OSError, IndexError):
        return None
    if len(fields) < 20 or fields[0] in ("Z", "X"):
        return None
    return fields[19]


def alive(pid, start):
    return start is not None and proc_start(pid) == start


def lib_unit(d, name):
    stem = name[: -len(".rmeta")]
    if "-" not in stem:
        return False
    h = stem.rsplit("-", 1)[1]
    return bool(glob.glob(os.path.join(glob.escape(d), ".fingerprint", f"*-{h}", "lib-*")))


def classify(d, rel, st):
    """'damage', 'legit' or 'odd' for the zero-size file at `rel` in profile `d`."""
    parts = rel.split(os.sep)
    name, top = parts[-1], parts[0]
    ext = os.path.splitext(name)[1]
    executable = bool(st.st_mode & 0o111)
    if len(parts) == 1:
        if name in CARGO_LOCKS or name.startswith((MARKER, ".heal-", ".cdo-speed")):
            return "legit"
        return "damage" if executable else "odd"
    if top == "deps":
        if name.endswith(".rcgu.o"):
            # rustc's link temporaries: a later build overwrites them and never reads
            # them; empty ones are routine (11-23..12-11 on lane-engine, eng-143).
            return "legit"
        if ext in (".o", ".rlib", ".a", ".so"):
            return "damage"
        if ext == ".rmeta":
            return "damage" if lib_unit(d, name) else "legit"
        return "damage" if executable else "odd"
    if top == "build":
        if len(parts) == 3 and name in ("output", "stderr"):
            return "legit"
        if executable or ("out" in parts and ext in (".o", ".a", ".so")):
            return "damage"
        return "odd"
    if top == "examples":
        return "damage" if executable else "odd"
    if top == ".fingerprint":
        # Cargo empties a unit's fingerprint before it compiles it, so an interrupted
        # or failed build leaves it dirty (27 such files in eng-143, 12-11 20:43).
        return "legit"
    if top == "incremental":
        if name.endswith(".lock"):
            return "legit"
        # An unfinished session: rustc loads only finalized ones and deletes these
        # (R1, probes.md section 7).
        if len(parts) >= 4 and parts[2].endswith("-working"):
            return "legit"
        return "damage"
    if top == INFLIGHT:
        return "legit"
    return "odd"


def scan(d):
    """(damage, odd): the zero-size files of profile `d`, relative paths. A file or
    folder that cannot be read is damage (fail closed)."""
    damage, odd = [], []

    def unreadable(e):
        damage.append(f"<unreadable: {os.path.relpath(e.filename or d, d)}>")

    for root, dirs, files in os.walk(d, onerror=unreadable):
        for n in files:
            p = os.path.join(root, n)
            rel = os.path.relpath(p, d)
            try:
                st = os.lstat(p)
            except FileNotFoundError:
                continue
            except OSError:
                damage.append(f"<unreadable: {rel}>")
                continue
            if st.st_size or not statmod.S_ISREG(st.st_mode):
                continue
            kind = classify(d, rel, st)
            if kind == "damage":
                damage.append(rel)
            elif kind == "odd":
                odd.append(rel)
    return sorted(damage), sorted(odd)


def marker_current(d, boot):
    if boot is None:
        return False
    try:
        with open(os.path.join(d, MARKER)) as f:
            return f.read() == boot + "\n"
    except (OSError, UnicodeDecodeError):
        return False


def resetting(d):
    return os.path.lexists(os.path.join(d, RESETTING))


def abandoned(d):
    """In-flight records of processes that are gone."""
    try:
        names = os.listdir(os.path.join(d, INFLIGHT))
    except FileNotFoundError:
        return []
    except OSError:
        return [f"<unreadable {INFLIGHT}>"]
    return sorted(n for n in names if not alive(*n.partition(".")[::2]))


def fsync_dir(d):
    fd = os.open(d, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def write_file(d, name, text):
    tmp = os.path.join(d, name + ".tmp")
    with open(tmp, "w") as f:
        f.write(text)
        f.flush()
        os.fsync(f.fileno())
    os.replace(tmp, os.path.join(d, name))
    fsync_dir(d)


def write_marker(d, boot):
    write_file(d, MARKER, boot + "\n")


def open_lock(path):
    # os.open's descriptors are not inheritable (close-on-exec, PEP 446).
    return os.open(path, os.O_RDWR | os.O_CREAT, 0o644)


def try_all(fds, how):
    """Take `how` on every fd, or none (then False). Never blocks."""
    taken = []
    for fd in fds:
        try:
            fcntl.flock(fd, how | fcntl.LOCK_NB)
        except BlockingIOError:
            for t in taken:
                fcntl.flock(t, fcntl.LOCK_UN)
            return False
        taken.append(fd)
    return True


def holders(paths):
    """'pid (command)' of every process /proc/locks shows on the files `paths`."""
    inos = set()
    for p in paths:
        try:
            inos.add(os.stat(p).st_ino)
        except OSError:
            pass
    found = []
    try:
        with open("/proc/locks") as f:
            lines = f.read().splitlines()
    except OSError:
        return "unknown (/proc/locks not readable)"
    for line in lines:
        bits = line.split()
        if "->" in bits:  # a waiter, not a holder
            continue
        try:
            i = bits.index("ADVISORY") if "ADVISORY" in bits else bits.index("MANDATORY")
            pid, dev = bits[i + 2], bits[i + 3]
        except (ValueError, IndexError):
            continue
        if dev.rsplit(":", 1)[-1].isdigit() and int(dev.rsplit(":", 1)[-1]) in inos:
            try:
                with open(f"/proc/{pid}/cmdline", "rb") as c:
                    cmd = c.read().replace(b"\0", b" ").decode(errors="replace").strip()
            except OSError:
                cmd = "?"
            found.append(f"{pid} ({cmd[:120]})")
    return ", ".join(dict.fromkeys(found)) or "none seen"


# `hold`'s owner (pid, start), watched by every lock wait (poll_all); None elsewhere.
OWNER = [None]


def poll_all(fds, how, deadline, what, paths):
    """Take `how` on all `fds` by `deadline`; a wait says so once, a timeout names the
    holders. False on a timeout."""
    said = False
    while not try_all(fds, how):
        if OWNER[0] is not None and not alive(*OWNER[0]):
            # ⟨r2, sol⟩ `hold`'s owner ended while this waited: nothing is left to hold for.
            raise HealError(4, f"the owner {OWNER[0][0]} ended while waiting for {what}")
        left = deadline - time.monotonic()
        if left <= 0:
            say(f"gave up waiting for {what}; held by {holders(paths)}")
            return False
        if not said:
            say(f"waiting up to {left:.0f} s for {what} (held by {holders(paths)})")
            said = True
        time.sleep(min(0.2, left))
    return True


def aside_tag(boot):
    pid = os.getpid()
    return f"{(boot or 'noboot')[:8]}-{pid}-{proc_start(pid) or 0}"


def collect_asides(d):
    """Asides of this profile left by a reset whose process is gone. Called under the
    profile's exclusive heal lock: a live reset's own aside is never touched."""
    parent, prefix = os.path.dirname(d), os.path.basename(d) + ".untrusted-"
    try:
        names = os.listdir(parent)
    except OSError:
        return
    for n in names:
        if not n.startswith(prefix):
            continue
        bits = n[len(prefix):].split("-")
        if len(bits) == 3 and bits[1].isdigit() and alive(bits[1], bits[2]):
            continue
        shutil.rmtree(os.path.join(parent, n), ignore_errors=True)


def reset(dirs, boot):
    """Move every profile in `dirs` aside (see the module doc); the asides made."""
    for d in dirs:
        # The record before the marker goes: a kill in between leaves the record.
        write_file(d, RESETTING, f"{os.getpid()}\n")
        try:
            os.unlink(os.path.join(d, MARKER))
        except FileNotFoundError:
            pass
        fsync_dir(d)
    point("marker-unlinked")
    tag, asides = aside_tag(boot), []
    for d in dirs:
        aside = os.path.join(os.path.dirname(d), f"{os.path.basename(d)}.untrusted-{tag}")
        os.mkdir(aside)
        asides.append(aside)
    # Every set's fingerprints first: from then on cargo trusts no unit of the set.
    for d, aside in zip(dirs, asides):
        if os.path.lexists(os.path.join(d, ".fingerprint")):
            os.rename(os.path.join(d, ".fingerprint"), os.path.join(aside, ".fingerprint"))
    point("fingerprints-moved")
    for d, aside in zip(dirs, asides):
        for n in os.listdir(d):
            if n not in CARGO_LOCKS and n != RESETTING:
                os.rename(os.path.join(d, n), os.path.join(aside, n))
        fsync_dir(d)
    for d in dirs:
        if boot is not None:
            write_marker(d, boot)
    for d in dirs:
        os.unlink(os.path.join(d, RESETTING))
        fsync_dir(d)
    return asides


def reasons(dirs, boot, need_marker, force, noted):
    why = ["asked to reset"] if force else []
    for d in dirs:
        if resetting(d):
            why.append(f"{d}: a reset of it did not finish")
        if need_marker and not marker_current(d, boot):
            why.append(f"{d}: no marker of this boot ({boot or 'boot id unreadable'})")
        gone = abandoned(d)
        if gone:
            why.append(f"{d}: a build there was killed or crashed (in-flight record {gone[0]})")
        damage, odd = scan(d)
        if damage:
            why.append(f"{d}: {len(damage)} empty or unreadable output(s), e.g. {damage[0]}")
        if odd and d not in noted:
            noted.add(d)
            say(f"{d}: {len(odd)} empty file(s) of a kind not checked, left as they are "
                f"(e.g. {odd[0]})")
    return why


def inflight_begin(dirs, owner):
    start = proc_start(owner)
    if start is None:
        raise HealError(4, f"the owner {owner} is not running: no in-flight record")
    for d in dirs:
        os.makedirs(os.path.join(d, INFLIGHT), exist_ok=True)
        with open(os.path.join(d, INFLIGHT, f"{owner}.{start}"), "w") as f:
            f.flush()
            os.fsync(f.fileno())
        fsync_dir(os.path.join(d, INFLIGHT))


def inflight_end(dirs, owner):
    """The owner's own record goes (it ended normally). Never another's: a dead
    process's record is a reset trigger, cleared only by a reset."""
    for d in dirs:
        folder = os.path.join(d, INFLIGHT)
        try:
            names = os.listdir(folder)
        except OSError:
            continue
        for n in names:
            if n.partition(".")[0] == str(owner):
                try:
                    os.unlink(os.path.join(folder, n))
                except FileNotFoundError:
                    pass


def heal(dirs, *, owner=None, force=False, wait_s=WAIT_S, hold=True):
    """Check (and reset if needed) the profile set `dirs` (real paths). Returns the
    heal lock fds, held SHARED (closed already when not `hold`, or when this host is
    not checked). Raises HealError."""
    m = mode()
    if m == "off":
        say(UNSUPPORTED)
        return []
    ci = m == "ci"
    boot = None if ci else boot_id()
    paths = lock_paths(dirs)
    fds = [open_lock(p) for p in paths]
    what = f"the heal lock of {', '.join(dirs)}"
    deadline = time.monotonic() + wait_s
    noted, did_reset = set(), False
    try:
        for _ in range(4):  # up to three resets, then the check that must pass
            if not poll_all(fds, fcntl.LOCK_SH, deadline, what + " (shared)", paths):
                raise HealError(3, f"{what} was not taken in {wait_s:g} s")
            # With no boot id a marker can never be current: one reset per check.
            need_marker = not ci and not (boot is None and did_reset)
            if not reasons(dirs, boot, need_marker, force, noted):
                break
            # A reset needs the lock exclusive: let shared go, take exclusive, and read
            # the reasons again (a peer may have reset meanwhile).
            for fd in fds:
                fcntl.flock(fd, fcntl.LOCK_UN)
            if not poll_all(fds, fcntl.LOCK_EX, deadline, what + " (exclusive, to reset)", paths):
                raise HealError(3, f"{what} was not taken exclusive in {wait_s:g} s")
            for d in dirs:
                collect_asides(d)
            why, asides = reasons(dirs, boot, need_marker, force, noted), []
            if why:
                cpaths = [os.path.join(d, n) for d in dirs for n in CARGO_LOCKS]
                cargo = [open_lock(p) for p in cpaths]
                try:
                    if not poll_all(cargo, fcntl.LOCK_EX, deadline, "cargo's locks", cpaths):
                        raise HealError(3, f"cargo kept building in {', '.join(dirs)} for {wait_s:g} s")
                    asides = reset(dirs, boot)
                    did_reset = True
                except OSError as e:
                    raise HealError(4, f"resetting {', '.join(dirs)} failed: {e}")
                finally:
                    for c in cargo:
                        os.close(c)
                say("; ".join(why) + ": reset (moved aside; a fresh build follows)")
            force = False
            # Not atomic: a peer can take the lock in between, so the next round checks again.
            if not poll_all(fds, fcntl.LOCK_SH, deadline, what + " (back to shared)", paths):
                raise HealError(3, f"{what} was not taken back in time")
            point("downgraded")
            for a in asides:
                shutil.rmtree(a, ignore_errors=True)
        else:
            raise HealError(4, f"{', '.join(dirs)} did not stay checked (resets keep dying)")
        if owner is not None:
            inflight_begin(dirs, owner)
    except BaseException:
        release(fds)
        raise
    if not hold:
        release(fds)
        return []
    return fds


def release(fds):
    for fd in fds:
        os.close(fd)


def hold(dirs, owner, force, wait_s):
    """`hold`: check, then keep the heal locks shared until the owner ends."""
    # stdout carries only the status line the entry reads; the check speaks on stderr.
    status, sys.stdout = sys.stdout, sys.stderr
    try:
        start = proc_start(owner)
        if start is None:
            raise HealError(4, f"the owner {owner} is not running")
        OWNER[0] = (owner, start)
        fds = heal(dirs, owner=owner, force=force, wait_s=wait_s)
        point("checked")
    except HealError as e:
        print(f"target-heal: {e}", file=sys.stderr, flush=True)
        print(f"failed {e.code}", file=status, flush=True)
        return e.code
    if not fds:
        print("unchecked", file=status, flush=True)
        return 0
    print("held", file=status, flush=True)
    # Nothing more is said: the reader's pipe is let go.
    sys.stdout = open(os.devnull, "w")
    try:
        os.close(1)
    except OSError:
        pass
    try:
        pidfd = os.pidfd_open(owner)
    except (AttributeError, OSError):
        pidfd = None
    while alive(owner, start):
        if pidfd is not None:
            select.select([pidfd], [], [], 5)
        else:
            time.sleep(1)
    return 0


def file_sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def stat_key(st):
    return (st.st_ino, st.st_mtime_ns, st.st_size)


def parse_stat(text):
    # Integer nanoseconds from `stat` below: coreutils' `stat -c %.9Y` goes through a
    # long double and loses the last digits (…132189500 for …132189531).
    ino, mtime_ns, size = text.split()
    return (int(ino), int(mtime_ns), int(size))


def is_elf(path):
    with open(path, "rb") as f:
        return f.read(4) == ELF_MAGIC


def snapshot(src, dst, at_exit, elf=False):
    """Copy cargo's output `src` to the private `dst` while holding cargo's own locks of
    its profile exclusive (`.cargo-artifact-lock` and `.cargo-build-lock`: no cargo can
    relink it meanwhile; `.cargo-lock` too), only if it is the regular, executable,
    non-empty file cargo left (`at_exit`, its (inode, mtime_ns, size) read when cargo
    returned) before and after the copy; with `elf`, an ELF file, the copy too. Returns
    the sha256 of the copy, hashed under those locks."""
    prof = os.path.dirname(os.path.realpath(src))
    if os.path.basename(prof) == "deps":
        prof = os.path.dirname(prof)
    paths = [os.path.join(prof, n) for n in CARGO_LOCKS]
    cargo, tmp = [], None
    try:
        cargo = [open_lock(p) for p in paths]
        if at_exit is None:
            raise HealError(4, f"{src} was not seen when cargo returned; nothing kept")
        if not try_all(cargo, fcntl.LOCK_EX):
            raise HealError(4, f"another cargo holds {prof} (held by {holders(paths)}): it "
                               f"may relink {src}; nothing kept")
        st = os.lstat(src)
        if stat_key(st) != at_exit:
            raise HealError(4, f"{src} changed after cargo returned (a relink?); nothing kept")
        if not statmod.S_ISREG(st.st_mode) or not st.st_mode & 0o111 or st.st_size == 0:
            raise HealError(4, f"{src} is not a non-empty executable file; nothing kept")
        if elf and not is_elf(src):
            raise HealError(4, f"{src} is not an ELF file; nothing kept")
        os.makedirs(os.path.dirname(os.path.abspath(dst)), exist_ok=True)
        fd, tmp = tempfile.mkstemp(dir=os.path.dirname(os.path.abspath(dst)), prefix=".snapshot-")
        os.close(fd)
        shutil.copyfile(src, tmp)
        os.chmod(tmp, 0o755)
        if stat_key(os.lstat(src)) != at_exit:
            raise HealError(4, f"{src} changed during the copy; nothing kept")
        if os.path.getsize(tmp) != at_exit[2] or (elf and not is_elf(tmp)):
            raise HealError(4, f"the copy of {src} is not what cargo left; nothing kept")
        digest = file_sha256(tmp)
        os.replace(tmp, dst)
        tmp = None
        return digest
    except OSError as e:
        raise HealError(4, f"snapshot of {src} failed: {e}")
    finally:
        if tmp and os.path.exists(tmp):
            os.unlink(tmp)
        release(cargo)


def renameat2_noreplace(src, dst):
    """Atomic rename that never replaces `dst` (False when the call is unavailable)."""
    import ctypes
    libc = ctypes.CDLL(None, use_errno=True)
    f = getattr(libc, "renameat2", None)
    if f is None:
        return False
    f.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_int, ctypes.c_char_p, ctypes.c_uint]
    if f(-100, os.fsencode(src), -100, os.fsencode(dst), 1) != 0:
        err = ctypes.get_errno()
        raise OSError(err, os.strerror(err), dst)
    return True


def is_profile(d):
    """A profile folder: it holds `.fingerprint/` or any of cargo's lock files (a reset
    or a cargo killed before its first unit leaves only the lock files)."""
    return any(os.path.lexists(os.path.join(d, n)) for n in (".fingerprint", *CARGO_LOCKS))


def source_profiles(src):
    """The profile folders of a target, two levels deep at most (`debug`,
    `gate-release/release-fast`, `<triple>/release`)."""
    def subdirs(d):
        try:
            names = sorted(os.listdir(d))
        except OSError:
            return []
        return [os.path.join(d, n) for n in names
                if ".untrusted-" not in n and not n.startswith(".") and n not in ("flycheck0", "tmp")
                and os.path.isdir(os.path.join(d, n)) and not os.path.islink(os.path.join(d, n))]

    found = []
    for a in subdirs(src):
        if is_profile(a):
            found.append(a)
            continue
        found += [b for b in subdirs(a) if is_profile(b)]
    return found


def reclaim(td):
    """Give back a finished worktree's build output (for prune-worktrees). Each profile
    folder found (`source_profiles`) whose heal lock and cargo's locks are all free NOW
    is reset (never waited for: a busy one is skipped and named); its lock files stay
    (the same inodes), so a cargo that opens them later still locks what it builds in.
    Nothing else in `td` is touched: no folder created after this looked, no lock file
    of the target's top (`.cdo-speed-build.lock`). Returns the busy profiles."""
    if mode() == "off":
        raise HealError(4, UNSUPPORTED)
    busy = []
    for d in source_profiles(td):
        paths = [heal_lock_path(d)] + [os.path.join(d, n) for n in CARGO_LOCKS]
        fds = []
        try:
            fds = [open_lock(p) for p in paths]
            if not try_all(fds, fcntl.LOCK_EX):
                say(f"{d}: in use (held by {holders(paths)}): skipped")
                busy.append(d)
                continue
            collect_asides(d)
            for a in reset([d], None):
                shutil.rmtree(a)
        except OSError as e:
            raise HealError(4, f"reclaiming {d} failed: {e}")
        finally:
            release(fds)
    return busy


def own_packages(worktree):
    """The repo's own packages: those `worktree`'s Cargo.lock gives no source."""
    lock = os.path.join(worktree, "Cargo.lock")
    try:
        with open(lock, "rb") as f:
            return {p["name"] for p in tomllib.load(f)["package"] if "source" not in p}
    except (OSError, ValueError, KeyError, TypeError) as e:
        raise HealError(4, f"{lock} does not say which packages are the repo's own ({e!r}): nothing copied")


def drop_own_packages(copy, own):
    """⟨TLS-478⟩ Remove what `copy` (a copied profile folder) holds of the packages `own`:
    records, `build/` folders, outputs. Cargo names a unit alike in every checkout and calls
    it fresh by file time, so sources older than the copied build were never compiled: the
    worktree got another branch's al-syntax. A registry package's sources never change, so
    those units stay."""
    for sub in (".fingerprint", "build", "deps"):
        if os.path.islink(os.path.join(copy, sub)):
            raise HealError(4, f"{sub} of the source is a link: nothing copied")
    units = set()
    for sub in (".fingerprint", "build"):
        d = os.path.join(copy, sub)
        for n in os.listdir(d) if os.path.isdir(d) else ():
            name, _, unit = n.rpartition("-")
            if name in own:
                shutil.rmtree(os.path.join(d, n))
                units.add(unit)
    deps = os.path.join(copy, "deps")
    for n in os.listdir(deps) if os.path.isdir(deps) else ():
        # `<crate>-<unit>`, then nothing or `.<more>`.
        if n.partition(".")[0].rpartition("-")[2] in units:
            os.unlink(os.path.join(deps, n))
    # Cargo puts only the repo's own finished files at the top and in examples/.
    shutil.rmtree(os.path.join(copy, "examples"), ignore_errors=True)
    for e in list(os.scandir(copy)):
        if not e.is_dir(follow_symlinks=False):
            os.unlink(e.path)


def seed(src, dst, wait_s=30):
    """Seed the new target `dst` from `src` (for seed-target), less the repo's own packages
    (`drop_own_packages`). Returns the profiles published (relative paths); none when no
    profile of `src` is a clean one of this boot (then nothing is published)."""
    if mode() != "full":
        raise HealError(4, UNSUPPORTED)
    boot = boot_id()
    if boot is None:
        raise HealError(4, "no boot id: no profile of the source can be trusted")
    if os.path.lexists(dst):
        raise HealError(4, f"{dst} exists; nothing changed")
    for cwd in (src, os.path.dirname(os.path.abspath(dst))):
        check_layout(cwd)
    parent = os.path.dirname(os.path.abspath(dst))
    own = own_packages(parent)
    # A stage a killed seed left (an untracked folder in the new worktree).
    for n in os.listdir(parent):
        bits = n[len(".target-seeding-"):].split("-") if n.startswith(".target-seeding-") else []
        if len(bits) == 2 and bits[0].isdigit() and not alive(bits[0], bits[1]):
            shutil.rmtree(os.path.join(parent, n), ignore_errors=True)
    stage = os.path.join(parent, f".target-seeding-{os.getpid()}-{proc_start(os.getpid())}")
    os.mkdir(stage)
    done = []
    try:
        for prof in source_profiles(src):
            rel = os.path.relpath(prof, src)
            paths = [heal_lock_path(prof)] + [os.path.join(prof, n) for n in CARGO_LOCKS]
            fds = [open_lock(p) for p in paths]
            try:
                deadline = time.monotonic() + wait_s
                if not poll_all(fds, fcntl.LOCK_EX, deadline, f"{rel}'s locks", paths):
                    say(f"{rel}: in use (a build or a check holds it): not copied")
                    continue
                if not marker_current(prof, boot) or resetting(prof):
                    say(f"{rel}: not checked since this boot: not copied")
                    continue
                if scan(prof)[0]:
                    say(f"{rel}: holds empty outputs: not copied")
                    continue
                try:
                    if os.listdir(os.path.join(prof, INFLIGHT)):
                        say(f"{rel}: a build there did not finish well: not copied")
                        continue
                except FileNotFoundError:
                    pass
                os.makedirs(os.path.dirname(os.path.join(stage, rel)), exist_ok=True)
                r = subprocess.run(["cp", "-a", "--reflink=always", prof, os.path.join(stage, rel)],
                                   capture_output=True, text=True)
                if r.returncode != 0:
                    shutil.rmtree(os.path.join(stage, rel), ignore_errors=True)
                    raise HealError(4, f"reflink copy of {prof} failed ({r.stderr.strip()}); "
                                    "no reflinks on this filesystem?")
            finally:
                release(fds)
            copy = os.path.join(stage, rel)
            for n in (*CARGO_LOCKS, MARKER, MARKER + ".tmp", INFLIGHT, "incremental"):
                p = os.path.join(copy, n)
                if os.path.isdir(p) and not os.path.islink(p):
                    shutil.rmtree(p)
                elif os.path.lexists(p):
                    os.unlink(p)
            for n in os.listdir(copy):
                if n.startswith(".heal-") or n.startswith(".cdo-speed"):
                    os.unlink(os.path.join(copy, n))
            drop_own_packages(copy, own)
            if scan(copy)[0]:
                shutil.rmtree(copy)
                say(f"{rel}: the copy holds empty outputs: not published")
                continue
            write_marker(copy, boot)
            done.append(rel)
        if not done:
            say("nothing seeded: no current-boot clean source; the first build is cold")
            return []
        tag = os.path.join(src, "CACHEDIR.TAG")
        if os.path.isfile(tag):
            shutil.copy2(tag, stage)
        if not renameat2_noreplace(stage, dst):
            raise HealError(4, "renameat2 is not available: nothing published")
        stage = None
        return done
    finally:
        if stage:
            shutil.rmtree(stage, ignore_errors=True)


def parse(argv):
    opts = {"target": None, "target_dir": None, "owner": None, "force": False,
            "wait": WAIT_S, "stat": None, "elf": False}
    rest, i = [], 0
    takes = {"--target": "target", "--target-dir": "target_dir", "--owner": "owner",
             "--wait": "wait", "--stat": "stat"}
    while i < len(argv):
        a = argv[i]
        if a in takes:
            if i + 1 >= len(argv):
                raise HealError(2, f"{a} needs a value")
            opts[takes[a]] = argv[i + 1]
            i += 2
        elif a in ("--force", "--elf"):
            opts[a[2:]] = True
            i += 1
        else:
            rest.append(a)
            i += 1
    return opts, rest


def main(argv):
    if not argv or argv[0] in ("-h", "--help"):
        print(__doc__)
        return 0 if argv else 2
    check_hooks()
    cmd, (opts, rest) = argv[0], parse(argv[1:])
    if cmd == "hold":
        # The entry's own descriptors (ci-steps' build lock) are not held by this
        # long-lived process: only its heal locks are.
        os.closerange(3, os.sysconf("SC_OPEN_MAX"))
    if cmd == "scan":
        for d in rest:
            damage, odd = scan(d)
            print(json.dumps({"dir": d, "damage": damage, "odd": odd,
                              "marker_current": marker_current(d, boot_id())}))
        return 0
    if cmd == "stat":
        if len(rest) != 1:
            raise HealError(2, "usage: stat <file>")
        try:
            print(" ".join(map(str, stat_key(os.stat(rest[0])))))
        except OSError as e:
            raise HealError(4, f"cannot stat {rest[0]}: {e}")
        return 0
    if cmd == "snapshot":
        if len(rest) != 2 or not opts["stat"]:
            raise HealError(2, "usage: snapshot [--elf] --stat '<ino> <mtime_ns> <size>' <src> <dst>")
        try:
            at = parse_stat(opts["stat"])
        except ValueError:
            raise HealError(2, f"--stat '{opts['stat']}' is not '<ino> <mtime_ns> <size>'")
        print(snapshot(rest[0], rest[1], at, elf=opts["elf"]))
        return 0
    if cmd == "reclaim":
        if len(rest) != 1:
            raise HealError(2, "usage: reclaim <target folder>")
        reclaim(rest[0])
        return 0
    if cmd == "seed":
        if len(rest) != 2:
            raise HealError(2, "usage: seed <source target> <new target>")
        for rel in seed(*rest):
            say(f"seeded {rel}")
        return 0
    if cmd == "resolve":
        if rest:
            raise HealError(2, "usage: resolve [--target-dir D]")
        print(resolve(os.getcwd(), opts["target_dir"]))
        return 0
    if cmd not in ("hold", "heal", "done") or not rest:
        raise HealError(2, f"usage: see {sys.argv[0]} --help")
    if not opts["target_dir"]:
        raise HealError(2, f"{cmd} acts only on a target dir it is given (--target-dir; "
                           "`resolve` names cargo's)")
    owner = int(opts["owner"]) if opts["owner"] else None
    if cmd in ("hold", "done") and owner is None:
        raise HealError(2, f"{cmd} needs --owner")
    if mode() == "off":
        if cmd == "hold":
            print("unchecked", flush=True)
        if cmd != "done":
            say(UNSUPPORTED)
        return 0
    if cmd == "hold":
        try:
            dirs = profile_set(resolve(os.getcwd(), opts["target_dir"]), rest, opts["target"])
        except (HealError, OSError) as e:
            code = e.code if isinstance(e, HealError) else 4
            print(f"target-heal: {e}", file=sys.stderr, flush=True)
            print(f"failed {code}", flush=True)
            return code
        return hold(dirs, owner, opts["force"], float(opts["wait"]))
    dirs = profile_set(resolve(os.getcwd(), opts["target_dir"]), rest, opts["target"])
    if cmd == "done":
        inflight_end(dirs, owner)
        return 0
    heal(dirs, force=opts["force"], wait_s=float(opts["wait"]), hold=False)
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except HealError as e:
        print(f"target-heal: {e}", file=sys.stderr)
        sys.exit(e.code)
