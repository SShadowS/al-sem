''''exec python3 "$0" "$@" || exit 127 #''' # TLS-306: under bash or sh, run as Python
# cdo-slot-guard: none
__doc__ = """scripts/suspend_log.py: did the host suspend during a window? (TLS-190)

The one place that knows the host's suspend log, its format, PAD and the clock
arithmetic. cdo-speed and cdo-before-after import it; the bash tools reach it
through `scripts/host-suspended --window-start / --window-check / --overlap`.

Two sources, and a window overlaps a suspend if EITHER says so:
- the log, `/coord/host/sleep.jsonl` (kraken; written by the host this container
  runs on, after the history of the one before), one JSON object per line, UTC ISO 8601 with `Z`:
    {"suspended": str|null, "resumed": str, "seconds": int|null, "kind": str}
    {"alive": str}   a heartbeat every 5 min (+-10 s)
    {"shutdown": str, "clean": true, "boot_id": str}   ⟨TLS-337⟩ a clean stop: a sign
    {"boot": str, "boot_id": str}   the host had started; read as a suspend of kind
                     `boot` with no known start: down since the last sign
  A line of any other kind, or one that can't be read (torn by a crash), makes the log
  unreadable only near it: from the last but one `alive` line before it (the last can be
  written after a resume and still before that resume's own line) to the first after it.
  Kraken names a new kind before adding it. A suspend line overlaps [start, end] when suspended <= end + PAD and
  resumed >= start - PAD. A null `suspended` began after the last sign before
  `resumed` (the host was awake then). `seconds` is never used. Every `kind`,
  known or not, is a suspend.
  The log COVERS a window when a sign (a heartbeat, or a `resumed`) lies at or
  before its start, another at or after its end, and no two consecutive signs
  between them are more than GAP_MAX_S apart unless a suspend covers the gap.
  Otherwise the log cannot say "no suspend" (a writer that stopped, a reboot,
  a window that ended less than one heartbeat ago).
- the clocks: CLOCK_BOOTTIME minus CLOCK_MONOTONIC, read in nanoseconds in one
  process (TLS-104). A rise of CLOCK_RISE_NS or more between the window's two
  readings is a suspend. Never whole seconds: an offset a few microseconds under
  a whole second would flip by one with no suspend.

Answers: 0 clear, VOID_EXIT (66) a suspend overlapped, 1 unknown (the sources
cannot say). VOID is a claim; unknown is not proof either way.

Test hooks (a real run sets none): CDO_SLEEP_LOG, a file read instead of the
log; CDO_HOST_SUSPENDED_FILE, a file whose first number is the suspended
seconds (fractions kept) instead of the clocks.
"""
import json
import os
import re
import sys
import time
from datetime import datetime, timezone

LOG_PATH = "/coord/host/sleep.jsonl"
PAD_S = 2
GAP_MAX_S = 330  # the heartbeat's 300 s plus 30 s for its timer's jitter
CLOCK_RISE_NS = 10**9
VOID_EXIT = 66
UTC_TIME = re.compile(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?Z")


def log_path():
    return os.environ.get("CDO_SLEEP_LOG") or LOG_PATH


def clock_ns():
    """The host's suspended nanoseconds since boot, or None when unreadable."""
    hook = os.environ.get("CDO_HOST_SUSPENDED_FILE")
    try:
        if hook:
            with open(hook) as f:
                return int(round(float(f.read().split()[0]) * 1e9))
        # MONOTONIC first, never below 0 (TLS-104 review r4, sol).
        m = time.clock_gettime_ns(time.CLOCK_MONOTONIC)
        return max(0, time.clock_gettime_ns(time.CLOCK_BOOTTIME) - m)
    except (OSError, ValueError, IndexError, AttributeError):
        return None


def _utc(s):
    """An epoch second from `YYYY-MM-DDTHH:MM:SS[.f]Z`; ValueError on anything
    else (a date alone would read as midnight)."""
    if not isinstance(s, str) or not UTC_TIME.fullmatch(s):
        raise ValueError(f"not a UTC time YYYY-MM-DDTHH:MM:SSZ: {s!r}")
    return datetime.fromisoformat(s[:-1]).replace(tzinfo=timezone.utc).timestamp()


def _iso(t):
    return datetime.fromtimestamp(t, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def read_log(path=None):
    """(signs, suspends, odd, error). signs: sorted epoch seconds the writer was alive;
    suspends: [suspended|None, resumed, kind] each; odd: [from, to, why] around each line that
    can't be read (it may be a suspend, so never just skipped). error: None or "missing: ..."."""
    path = path or log_path()
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            lines = f.read().splitlines()
    except OSError as e:
        return [], [], [], f"missing: {path} not readable ({e.strerror or e})"
    signs, suspends, odd = [], [], []
    alive = [float("-inf")] * 2  # the two last heartbeats, in file order
    for n, line in enumerate(lines, 1):
        if not line.strip():
            continue
        try:
            d = json.loads(line)
            if not isinstance(d, dict):
                raise ValueError("not an object")
            if "resumed" in d:
                r = _utc(d["resumed"])
                s = None if d.get("suspended") is None else _utc(d["suspended"])
                if s is not None and s > r:
                    # A writer bug (mixed time zones?): an interval that cannot be trusted.
                    raise ValueError("`suspended` is after `resumed`")
                kind = d.get("kind")
                suspends.append([s, r, kind if isinstance(kind, str) else "no kind"])
                signs.append(r)
            elif "alive" in d:
                alive = [alive[1], _utc(d["alive"])]
                signs.append(alive[1])
                for o in odd:
                    if o[1] == float("inf"):
                        o[1] = max(o[0], alive[1])
            elif "shutdown" in d:
                signs.append(_utc(d["shutdown"]))
            elif "boot" in d:
                signs.append(_utc(d["boot"]))
                suspends.append([None, signs[-1], "boot"])
            else:
                raise ValueError("an unknown kind")
        except (ValueError, TypeError) as e:
            odd.append([alive[0], float("inf"), f"line {n}: {e}"])
    signs.sort()
    for sp in suspends:
        if sp[0] is None:
            earlier = [t for t in signs if t < sp[1]]
            sp[0] = earlier[-1] if earlier else None  # None: start unknown
    return signs, suspends, odd, None


def log_answer(start, end, path=None):
    """The log's answer for [start, end] (epoch seconds): (rc, text)."""
    signs, suspends, odd, error = read_log(path)
    hits = [sp for sp in suspends
            if sp[0] is not None and sp[0] <= end + PAD_S and sp[1] >= start - PAD_S]
    if hits:
        secs = sum(r - s for s, r, _ in hits)
        where = ", ".join(f"{_iso(s)}..{_iso(r)} {k}" for s, r, k in hits)
        return VOID_EXIT, (secs, f"log: {where}")
    if error:
        return 1, error
    if any(s is None and r >= start - PAD_S for s, r, _ in suspends):
        return 1, "a suspend line with no `suspended` and no sign before it"
    for a, b, why in odd:
        if a <= end + PAD_S and b >= start - PAD_S:
            return 1, f"unparsable: near this window, {path or log_path()} {why}"
    before = [t for t in signs if t <= start]
    after = [t for t in signs if t >= end]
    if not before or not after:
        return 1, (f"the log does not cover {_iso(start)}..{_iso(end)} "
                   f"(no writer sign {'at or before the start' if not before else 'at or after the end'})")
    span = [t for t in signs if before[-1] <= t <= after[0]]
    for a, b in zip(span, span[1:]):
        if b - a > GAP_MAX_S and not any(s is not None and s <= a + GAP_MAX_S and r >= b
                                         for s, r, _ in suspends):
            return 1, f"the log has a {b - a:.0f} s gap from {_iso(a)} (writer down or a reboot)"
    return 0, "log covers the window, no suspend"


def window_start():
    """A window's start: (epoch seconds, suspended ns or None)."""
    return time.time(), clock_ns()


def window_check(start, start_ns, end=None, end_ns=None, path=None):
    """Both sources over [start, end] (end: now): (rc, line, void). rc 0 clear
    (line: a note or ""), VOID_EXIT with `VOID: ...` and void = {seconds,
    sources}, 1 with `unknown: ...`."""
    if end is None:
        end, end_ns = time.time(), clock_ns()
    rose = None
    if start_ns is not None and end_ns is not None:
        rose = end_ns - start_ns
        if rose <= -CLOCK_RISE_NS:
            rose = None  # it only falls at a boot: nothing to compare, the log decides
    lrc, lval = log_answer(start, end, path)
    clock_void = rose is not None and rose >= CLOCK_RISE_NS
    if lrc == VOID_EXIT or clock_void:
        parts, secs, sources = [], 0, []
        if lrc == VOID_EXIT:
            secs, text = lval
            parts.append(text)
            sources.append("log")
        if clock_void:
            secs = max(secs, rose / 1e9)
            parts.append(f"clock: +{rose / 1e9:.0f} s")
            sources.append("clock")
        return (VOID_EXIT, f"VOID: host suspended {secs:.0f} s ({'; '.join(parts)})",
                dict(seconds=secs, sources=sources))
    if lrc == 0:
        return 0, "" if rose is not None else "note: clock not readable, log only", None
    if rose is None:
        return 1, f"unknown: clock not readable and {lval}", None
    if lval.startswith("unparsable"):
        # Strict on purpose: a line we cannot read may be the suspend.
        return 1, f"unknown: {lval}", None
    if lval.startswith("missing"):
        return 0, "note: log not readable, clock only", None
    return 0, "", None  # the log does not cover the window; the clock saw all of it


def overlap(start, end, path=None):
    """A past window, log only (no clock reading can exist for it): (rc, line)."""
    rc, val = log_answer(start, end, path)
    if rc == VOID_EXIT:
        secs, text = val
        return rc, f"VOID: host suspended {secs:.0f} s ({text})"
    return rc, "" if rc == 0 else f"unknown: {val}"


def main(argv):
    """`--window-start`, `--window-check "<token>"`, `--overlap <start> <end>`."""
    if argv == ["--window-start"]:
        t, ns = window_start()
        print(f"{t:.6f} {'-' if ns is None else ns}")
        return 0
    try:
        if len(argv) == 2 and argv[0] == "--window-check":
            t, ns = argv[1].split()
            rc, line, _ = window_check(float(t), None if ns == "-" else int(ns))
        elif len(argv) == 3 and argv[0] == "--overlap":
            rc, line = overlap(float(argv[1]), float(argv[2]))
        else:
            print("usage: --window-start | --window-check '<token>' | --overlap <start> <end>",
                  file=sys.stderr)
            return 2
    except ValueError as e:
        print(f"unknown: bad argument ({e})")
        return 1
    if line.startswith("note:"):
        print(line, file=sys.stderr)
    elif line:
        print(line)
    return rc


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
