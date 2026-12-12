#!/usr/bin/env python3
''''exec python3 "$0" "$@" || exit 127 #''' # TLS-306: under bash or sh, run as Python
# cdo-slot-guard: none skip=build reason=runs only `cargo metadata`, which builds nothing
# test-hooks: TARGET_HEAL_BOOT_ID TARGET_HEAL_TEST
__doc__ = """scripts/target_heal.py: build folders a crash may have damaged are rebuilt (TLS-308).

On 2026-12-11 server1 crashed and left zero-size `.o` files in a gate's `target/cdo`.
Cargo's fingerprints still called them fresh, and the next landing failed at the link.
A crash can also leave a file cut short but not empty, which nothing can tell from a
good one. So, before a gate entry builds in a profile folder (`target/debug`,
`target/cdo`, `target/gate-release/release-fast`, ...):

- after a new or unknown boot (the folder's marker `.target-heal-boot` is missing,
  malformed, or names another `/proc/sys/kernel/random/boot_id`), every reused
  profile is untrusted and is RESET once, on its first use by a gate entry;
- at any time, a zero-size output that is never legitimately empty resets it too:
  `deps/*.rlib|.a|.so`, any `deps/*.o` but rustc's `*.rcgu.o` link temporaries, an
  empty executable, a build script's `out/**` object, any `incremental/` file but its
  `*.lock`, and a lib unit's `.rmeta` (its `.fingerprint/*-<hash>/` holds `lib-*`;
  probed on 1.96: every lib `.rmeta`, check-only included, is non-empty, every empty
  one is a `bin-*` or `test-*` stub). Legitimately empty (design r3a, measured on
  every real target 2026-12-12): `.fingerprint/` files (cargo empties a unit's
  fingerprint before compiling it) and the stubs above. Empty `deps/*.rcgu.o` and
  any other empty file are only reported.

No clean-shutdown evidence is visible from the container (sleep.jsonl has no boot or
shutdown line, no journal), so every new boot counts as unclean.

A reset (design r3, /work/.al-sem/tools-notes/tls308/design.md): under the folder's
heal lock (`<real parent>/.heal-<name>.lock`, never moved) taken exclusive, and
cargo's own three lock files (`.cargo-lock` shared, `.cargo-build-lock` and
`.cargo-artifact-lock` exclusive under cargo 1.96: probes.md) taken exclusive, all
or none: the markers of the whole set are unlinked first; then each folder's
`.fingerprint/` and every other child but cargo's lock files move into
`<name>.untrusted-<boot8>-<pid>-<start>` beside it (the lock inodes stay); the
markers are written only after the whole set is done; the locks are let go and only
this reset's asides are deleted. A kill at any point leaves no marker, so the next
entry resets again. With `--target T` the set is the triple's profile AND the host
profile: cargo locks both in one run.

The entry then holds the heal lock SHARED for its run (so no peer resets the
folder under it) and checks the markers again (a peer's reset may have started and
died in the downgrade). It never holds one while it waits for a timed slot.

Under GITHUB_ACTIONS=true only the zero-size check runs (with a reset on a hit):
ci.yml's rust-cache steps save only after a successful job (no `cache-on-failure`,
the action's `post-if` is `success() || env.CACHE_ON_FAILURE == 'true'`), so a
restored target never holds a crash-cut output. Windows and macOS (outside CI):
report-only, an approved exclusion, card TLS-315.

Usage:
  target_heal.py lock-paths [--target T] [--target-dir D] <profile>...
  target_heal.py heal [--target T] [--target-dir D] [--fds a,b] [--owner PID]
                      [--force] [--wait S] <profile>...
  target_heal.py done [--target T] [--target-dir D] --owner PID <profile>...
  target_heal.py stat <file>          ('<ino> <mtime_ns> <size>', for snapshot --stat)
  target_heal.py snapshot --stat '<ino> <mtime_ns> <size>' <src> <dst>
  target_heal.py seed <source target> <new target>
  target_heal.py reclaim [--wait S] <target folder>   (prune-worktrees' reclaim)
  target_heal.py scan <profile folder>...      (report only, changes nothing)

A profile is a cargo profile name (dev and test -> debug, release and bench ->
release). The target dir is the one given, else CARGO_TARGET_DIR, else the git
top-level's `target/` (the repo scripts' rule), else (a config file sets
build.target-dir) `cargo metadata`'s. Layouts this cannot
lock as cargo does are refused: a build dir apart from the target dir, and an
implicit `build.target` (CARGO_BUILD_TARGET, CARGO_BUILD_BUILD_DIR, or `build.target`
/ `build.build-dir` in a config file cargo reads).

Exit: 0 done (or nothing to do); 2 usage; 3 a lock not taken in time; 4 a reset or
snapshot failed; 5 a layout refused; 6 a test hook set outside a test.
Test hooks (a real run sets none; land refuses both): TARGET_HEAL_BOOT_ID (the boot
id; empty = unreadable), honoured only with TARGET_HEAL_TEST=1.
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
import shutil
import subprocess
import sys
import tempfile
import time
import tomllib

MARKER = ".target-heal-boot"
INFLIGHT = ".heal-inflight"
CARGO_LOCKS = (".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock")
WAIT_S = 900
UNSUPPORTED = "build outputs not checked on this host (TLS-315)"
PROFILE_DIRS = {"dev": "debug", "test": "debug", "release": "release", "bench": "release"}
UUID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")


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


def boot_id():
    """This boot's id, or None when it cannot be read (then nothing is trusted)."""
    hook = os.environ.get("TARGET_HEAL_BOOT_ID")
    if hook is not None:
        if os.environ.get("TARGET_HEAL_TEST") != "1":
            raise HealError(6, "TARGET_HEAL_BOOT_ID is a test hook (set without TARGET_HEAL_TEST=1)")
        return hook or None
    try:
        with open("/proc/sys/kernel/random/boot_id") as f:
            b = f.read().strip()
    except OSError:
        return None
    return b if UUID.fullmatch(b) else None


def mode():
    """full (Linux), ci (a GitHub runner: the zero-size check only), off (TLS-315)."""
    if fcntl is None:
        return "off"
    if os.environ.get("GITHUB_ACTIONS") == "true":
        return "ci"
    return "full" if sys.platform.startswith("linux") else "off"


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


def sets_target_dir(cwd):
    for p in config_files(cwd):
        with open(p, "rb") as f:
            if "target-dir" in tomllib.load(f).get("build", {}):
                return True
    return False


def target_dir(cwd):
    """The repo scripts' rule (`${CARGO_TARGET_DIR:-<toplevel>/target}`); `cargo
    metadata` only when a config file sets build.target-dir."""
    why = layout_refusal(cwd)
    if why:
        raise HealError(5, f"a cargo layout this cannot lock as cargo does: {why}")
    if os.environ.get("CARGO_TARGET_DIR"):
        return os.path.abspath(os.environ["CARGO_TARGET_DIR"])
    top = subprocess.run(["git", "rev-parse", "--show-toplevel"], cwd=cwd, capture_output=True,
                         text=True)
    if top.returncode == 0 and not sets_target_dir(cwd):
        return os.path.join(top.stdout.strip(), "target")
    try:
        r = subprocess.run(["cargo", "metadata", "--no-deps", "--format-version", "1"], cwd=cwd,
                           capture_output=True, text=True, check=True)
        meta = json.loads(r.stdout)
    except (OSError, subprocess.CalledProcessError, ValueError) as e:
        raise HealError(5, f"cargo metadata failed in {cwd}: {e}")
    td, bd = meta["target_directory"], meta.get("build_directory")
    if bd and os.path.realpath(bd) != os.path.realpath(td):
        raise HealError(5, f"the build dir {bd} is apart from the target dir {td}")
    return td


def profile_set(td, profiles, triple=None):
    dirs = []
    for p in profiles:
        name = PROFILE_DIRS.get(p, p)
        if triple:
            dirs.append(os.path.join(td, triple, name))
        dirs.append(os.path.join(td, name))
    return sorted(dict.fromkeys(os.path.abspath(d) for d in dirs))


def heal_lock_path(d):
    return os.path.join(os.path.realpath(os.path.dirname(d)), f".heal-{os.path.basename(d)}.lock")


def lock_paths(dirs):
    return sorted(dict.fromkeys(heal_lock_path(d) for d in dirs))


def proc_start(pid):
    try:
        with open(f"/proc/{pid}/stat") as f:
            return f.read().rsplit(") ", 1)[1].split()[19]
    except (OSError, IndexError):
        return None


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
            return "odd"
        if ext in (".o", ".rlib", ".a", ".so"):
            return "damage"
        if ext == ".rmeta":
            return "damage" if lib_unit(d, name) else "legit"
        return "damage" if executable else "odd"
    if top == "build":
        if len(parts) == 3 and name in ("output", "stderr"):
            return "legit"
        if "out" in parts and ext in (".o", ".a", ".so"):
            return "damage"
        return "odd"
    if top == ".fingerprint":
        # Cargo empties a unit's fingerprint before it compiles it, so an interrupted
        # or failed build leaves it dirty (27 such files in eng-143, 12-11 20:43).
        return "legit"
    if top == "incremental":
        return "legit" if name.endswith(".lock") else "damage"
    if top == INFLIGHT:
        return "legit"
    return "odd"


def scan(d):
    """(damage, odd): the zero-size files of profile `d`, relative paths."""
    damage, odd = [], []
    for root, dirs, files in os.walk(d):
        for n in files:
            p = os.path.join(root, n)
            try:
                st = os.lstat(p)
            except OSError:
                continue
            if st.st_size or not os.path.isfile(p) or os.path.islink(p):
                continue
            rel = os.path.relpath(p, d)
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


def fsync_dir(d):
    fd = os.open(d, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def write_marker(d, boot):
    tmp = os.path.join(d, MARKER + ".tmp")
    with open(tmp, "w") as f:
        f.write(boot + "\n")
        f.flush()
        os.fsync(f.fileno())
    os.replace(tmp, os.path.join(d, MARKER))
    fsync_dir(d)


def open_lock(path):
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


def poll_all(fds, how, deadline):
    while not try_all(fds, how):
        if time.monotonic() >= deadline:
            return False
        time.sleep(0.2)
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
        try:
            os.unlink(os.path.join(d, MARKER))
        except FileNotFoundError:
            pass
        fsync_dir(d)
    tag, asides = aside_tag(boot), []
    for d in dirs:
        aside = os.path.join(os.path.dirname(d), f"{os.path.basename(d)}.untrusted-{tag}")
        os.mkdir(aside)
        asides.append(aside)
    # Every set's fingerprints first: from then on cargo trusts no unit of the set.
    for d, aside in zip(dirs, asides):
        if os.path.lexists(os.path.join(d, ".fingerprint")):
            os.rename(os.path.join(d, ".fingerprint"), os.path.join(aside, ".fingerprint"))
    for d, aside in zip(dirs, asides):
        for n in os.listdir(d):
            if n not in CARGO_LOCKS:
                os.rename(os.path.join(d, n), os.path.join(aside, n))
        fsync_dir(d)
    if boot is not None:
        for d in dirs:
            write_marker(d, boot)
    return asides


def reasons(dirs, boot, ci, force):
    why = ["asked to reset"] if force else []
    for d in dirs:
        if not ci and not marker_current(d, boot):
            why.append(f"{d}: no marker of this boot ({boot or 'boot id unreadable'})")
        damage, odd = scan(d)
        if damage:
            why.append(f"{d}: {len(damage)} empty output(s), e.g. {damage[0]}")
        if odd:
            say(f"{d}: {len(odd)} empty file(s) of no known kind, left as they are (e.g. {odd[0]})")
    return why


def inflight_begin(dirs, owner):
    start = proc_start(owner)
    for d in dirs:
        os.makedirs(os.path.join(d, INFLIGHT), exist_ok=True)
        open(os.path.join(d, INFLIGHT, f"{owner}.{start}"), "w").close()


def inflight_end(dirs, owner):
    """The owner's record goes, and the records of dead processes with it: a cargo of
    this profile ended well after them."""
    for d in dirs:
        folder = os.path.join(d, INFLIGHT)
        try:
            names = os.listdir(folder)
        except OSError:
            continue
        for n in names:
            pid, _, start = n.partition(".")
            if pid == str(owner) or not alive(pid, start):
                try:
                    os.unlink(os.path.join(folder, n))
                except FileNotFoundError:
                    pass


def heal(dirs, *, fds=None, owner=None, force=False, wait_s=WAIT_S, hold=True):
    """Check (and reset if needed) the profile set `dirs`. Returns the heal lock fds,
    held SHARED (closed already when not `hold`, or when this host is not checked).
    Raises HealError."""
    m = mode()
    if m == "off":
        say(UNSUPPORTED)
        return []
    ci = m == "ci"
    boot = None if ci else boot_id()
    for d in dirs:
        os.makedirs(d, exist_ok=True)
    own = fds is None
    fds = [open_lock(p) for p in lock_paths(dirs)] if own else list(fds)
    deadline = time.monotonic() + wait_s
    try:
        for _ in range(3):
            if not poll_all(fds, fcntl.LOCK_EX, deadline):
                raise HealError(3, f"the heal lock of {', '.join(dirs)} was not taken in {wait_s:g} s "
                                "(another entry checks or resets it)")
            for d in dirs:
                collect_asides(d)
            why, asides = reasons(dirs, boot, ci, force), []
            if why:
                cargo = [open_lock(os.path.join(d, n)) for d in dirs for n in CARGO_LOCKS]
                try:
                    if not poll_all(cargo, fcntl.LOCK_EX, deadline):
                        raise HealError(3, f"cargo kept building in {', '.join(dirs)} for {wait_s:g} s")
                    asides = reset(dirs, boot)
                except OSError as e:
                    raise HealError(4, f"resetting {', '.join(dirs)} failed: {e}")
                finally:
                    for c in cargo:
                        os.close(c)
                say("; ".join(why) + ": reset (moved aside; a fresh build follows)")
            force = False
            # Not atomic: a peer can take the lock in between, so the markers are read again.
            if not try_all(fds, fcntl.LOCK_SH) and not poll_all(fds, fcntl.LOCK_SH, deadline):
                raise HealError(3, f"the heal lock of {', '.join(dirs)} was not taken back in time")
            for a in asides:
                shutil.rmtree(a, ignore_errors=True)
            if ci or boot is None or all(marker_current(d, boot) for d in dirs):
                break
        else:
            raise HealError(4, f"the markers of {', '.join(dirs)} did not stay current (resets keep dying)")
        if owner is not None:
            inflight_begin(dirs, owner)
    except BaseException:
        if own:
            for fd in fds:
                os.close(fd)
        raise
    if not hold and own:
        for fd in fds:
            os.close(fd)
        return []
    return fds


def release(fds):
    for fd in fds:
        os.close(fd)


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


def snapshot(src, dst, at_exit):
    """Copy cargo's output `src` to the private `dst` while holding cargo's locks of its
    profile, only if it is the file cargo left (`at_exit`, its (inode, mtime_ns, size)
    read when cargo returned) before and after the copy. Returns the copy's sha256."""
    prof = os.path.dirname(src)
    if os.path.basename(prof) == "deps":
        prof = os.path.dirname(prof)
    cargo = [open_lock(os.path.join(prof, n)) for n in CARGO_LOCKS]
    tmp = None
    try:
        if not try_all(cargo, fcntl.LOCK_EX):
            raise HealError(4, f"another cargo holds {prof}: it may relink {src}; nothing kept")
        if stat_key(os.stat(src)) != at_exit:
            raise HealError(4, f"{src} changed after cargo returned (a relink?); nothing kept")
        if at_exit[2] == 0:
            raise HealError(4, f"{src} is empty; nothing kept")
        os.makedirs(os.path.dirname(os.path.abspath(dst)), exist_ok=True)
        fd, tmp = tempfile.mkstemp(dir=os.path.dirname(os.path.abspath(dst)), prefix=".snapshot-")
        os.close(fd)
        shutil.copyfile(src, tmp)
        os.chmod(tmp, 0o755)
        if stat_key(os.stat(src)) != at_exit:
            raise HealError(4, f"{src} changed during the copy; nothing kept")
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


def source_profiles(src):
    """The profile folders of a target: those holding `.fingerprint/`, two levels deep
    at most (`debug`, `gate-release/release-fast`, `<triple>/release`)."""
    def subdirs(d):
        return [os.path.join(d, n) for n in sorted(os.listdir(d))
                if ".untrusted-" not in n and n not in ("flycheck0", "tmp")
                and os.path.isdir(os.path.join(d, n)) and not os.path.islink(os.path.join(d, n))]

    found = []
    for a in subdirs(src):
        if os.path.isdir(os.path.join(a, ".fingerprint")):
            found.append(a)
            continue
        found += [b for b in subdirs(a) if os.path.isdir(os.path.join(b, ".fingerprint"))]
    return found


def reclaim(td, wait_s=WAIT_S):
    """Give back a finished worktree's build output (for prune-worktrees): each
    profile reset as a gate's check would (under its heal lock and cargo's locks, so a
    cargo waiting on them finds its lock files where it left them), then every other
    entry of `td` removed. `td` itself, the heal locks and each profile's lock files
    stay. Raises HealError."""
    if mode() == "off":
        raise HealError(4, UNSUPPORTED)
    profiles = source_profiles(td)
    for d in profiles:
        heal([d], force=True, wait_s=wait_s, hold=False)
    for n in os.listdir(td):
        p = os.path.join(td, n)
        if n.startswith(".heal-") or any(d == p or d.startswith(p + os.sep) for d in profiles):
            continue
        if os.path.isdir(p) and not os.path.islink(p):
            shutil.rmtree(p)
        else:
            os.unlink(p)


def seed(src, dst, wait_s=30):
    """Seed the new target `dst` from `src` (for seed-target). Returns the
    profiles published (relative paths); raises HealError when nothing could be."""
    if mode() != "full":
        raise HealError(4, UNSUPPORTED)
    boot = boot_id()
    if boot is None:
        raise HealError(4, "no boot id: no profile of the source can be trusted")
    if os.path.lexists(dst):
        raise HealError(4, f"{dst} exists; nothing changed")
    for cwd in (src, os.path.dirname(os.path.abspath(dst))):
        why = layout_refusal(cwd)
        if why:
            raise HealError(5, f"a cargo layout this cannot lock as cargo does: {why}")
    stage = os.path.join(os.path.dirname(os.path.abspath(dst)), f".target-seeding-{os.getpid()}")
    shutil.rmtree(stage, ignore_errors=True)
    os.mkdir(stage)
    done = []
    try:
        for prof in source_profiles(src):
            rel = os.path.relpath(prof, src)
            heal_fd = open_lock(heal_lock_path(prof))
            cargo = [open_lock(os.path.join(prof, n)) for n in CARGO_LOCKS]
            try:
                deadline = time.monotonic() + wait_s
                if not poll_all([heal_fd], fcntl.LOCK_EX, deadline) or not poll_all(cargo, fcntl.LOCK_EX,
                                                                                    deadline):
                    say(f"{rel}: in use (a build or a check holds it): not copied")
                    continue
                if not marker_current(prof, boot):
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
                release(cargo + [heal_fd])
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
            if scan(copy)[0]:
                shutil.rmtree(copy)
                say(f"{rel}: the copy holds empty outputs: not published")
                continue
            write_marker(copy, boot)
            done.append(rel)
        if not done:
            raise HealError(4, "no profile of the source could be copied; the first build is cold")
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
    opts = {"target": None, "target_dir": None, "fds": None, "owner": None, "force": False,
            "wait": WAIT_S, "stat": None}
    rest, i = [], 0
    takes = {"--target": "target", "--target-dir": "target_dir", "--fds": "fds", "--owner": "owner",
             "--wait": "wait", "--stat": "stat"}
    while i < len(argv):
        a = argv[i]
        if a in takes:
            if i + 1 >= len(argv):
                raise HealError(2, f"{a} needs a value")
            opts[takes[a]] = argv[i + 1]
            i += 2
        elif a == "--force":
            opts["force"] = True
            i += 1
        else:
            rest.append(a)
            i += 1
    return opts, rest


def main(argv):
    if not argv or argv[0] in ("-h", "--help"):
        print(__doc__)
        return 0 if argv else 2
    cmd, (opts, rest) = argv[0], parse(argv[1:])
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
            raise HealError(2, "usage: snapshot --stat '<ino> <mtime_ns> <size>' <src> <dst>")
        print(snapshot(rest[0], rest[1], parse_stat(opts["stat"])))
        return 0
    if cmd == "reclaim":
        if len(rest) != 1:
            raise HealError(2, "usage: reclaim <target folder>")
        reclaim(rest[0], wait_s=float(opts["wait"]))
        return 0
    if cmd == "seed":
        if len(rest) != 2:
            raise HealError(2, "usage: seed <source target> <new target>")
        for rel in seed(*rest):
            say(f"seeded {rel}")
        return 0
    if cmd not in ("lock-paths", "heal", "done") or not rest:
        raise HealError(2, f"usage: see {sys.argv[0]} --help")
    if mode() == "off":
        if cmd == "heal":
            say(UNSUPPORTED)
        return 0
    td = opts["target_dir"] or target_dir(os.getcwd())
    dirs = profile_set(td, rest, opts["target"])
    if cmd == "lock-paths":
        for d in dirs:
            os.makedirs(d, exist_ok=True)
        print("\n".join(lock_paths(dirs)))
        return 0
    owner = int(opts["owner"]) if opts["owner"] else None
    if cmd == "done":
        if owner is None:
            raise HealError(2, "done needs --owner")
        inflight_end(dirs, owner)
        return 0
    fds = [int(x) for x in opts["fds"].split(",") if x] if opts["fds"] is not None else None
    if fds is not None and len(fds) != len(lock_paths(dirs)):
        raise HealError(2, f"--fds gives {len(fds)} descriptors for {len(lock_paths(dirs))} heal locks")
    heal(dirs, fds=fds, owner=owner, force=opts["force"], wait_s=float(opts["wait"]), hold=fds is not None)
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except HealError as e:
        print(f"target-heal: {e}", file=sys.stderr)
        sys.exit(e.code)
