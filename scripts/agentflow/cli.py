"""Command-line surface of the executor. One JSON object per call on stdout.

Exit codes: 0 ok; 1 a checked condition failed (the JSON says which);
2 usage or environment error. Human-readable notes go to stderr.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import time
import uuid
from contextlib import ExitStack
from dataclasses import asdict
from pathlib import Path

from . import (budget, discoveries, eligibility, identity, incidents, lock, mergeops, protect,
               recovery, sanitize, supervise, worktrees)
from .gh import Gh, GhError
from .gitops import Git, GitError
from .state import (Ctx, DryRunViolation, MutexTimeout, Paths, ci_waiver_deadline, config, mutex, new_run_id, read_json,
                    update_json, write_json)

# `agent-regressed` is no longer spelled here: it comes from
# `recovery.INCIDENT_LABELS` along with the three two-axis names, so the
# vocabulary has exactly one definition. Order is kept stable -- `claim` calls
# `ensure_labels(LABELS)`, and a stable list keeps that read/create pass
# deterministic.
#
# `agent-design-ready` (#45) is deliberately NOT in `eligibility.EXCLUDE_LABELS`:
# it marks an issue whose design was handed off at the spec-panel cap, and the
# whole point is that the next tick can pick it up. Excluding it would strand
# the design exactly the way `agent-blocked` used to.
LABELS = ["agent-working", "agent-done", "agent-blocked", "agent-answered", "agent-filed",
          "agent-design-ready", *recovery.INCIDENT_LABELS]
# Every gate's exit code is a claim about the repository, so the interpreter
# that runs it has to be the right one. A bare "bash" is resolved by
# CreateProcess against the inherited PATH, and from PowerShell that finds
# C:\WINDOWS\system32\bash.exe (the WSL launcher) before Git Bash -- which
# turns an environment problem into a RED GATE on every issue. `resolve_bash`
# below picks the interpreter; these two build their argv at CALL time from it
# rather than freezing a "bash" at import time.
REQUIRED_GATE_KEYS = ("ci-steps-all", "check-goldens-coverage", "check-goldens")
CDO_GATE_KEY = "cdo-gate"
# How many `git status` lines a payload lists for a checkout whose content
# matches HEAD but whose porcelain disagrees. The list is CUT; the count beside
# it never is -- see `recovery.HaltOutcome.dirty`.
MAX_ANOMALY_LISTED = 50
# The free-disk floor `preflight` refuses below is `min_free_gb` in
# `.agent/config.json` (see `state.CONFIG_DEFAULTS` for why it is 40 GB).
_REJECTED_BASH_DIRS = ("system32", "windowsapps")
# How long a root git write waits for a sibling session's (mutex `git`). A
# `git worktree add` of this repository and a fetch are the long holders.
GIT_MUTEX_TIMEOUT = 600.0


def _git_exec_path() -> str | None:
    """`git --exec-path`, or None when git is absent or fails. Seam for tests."""
    try:
        r = subprocess.run(["git", "--exec-path"], capture_output=True, text=True)
    except OSError:
        return None
    return r.stdout.strip() or None if r.returncode == 0 else None


def resolve_bash() -> str:
    """The bash the gates run under: `$AGENTFLOW_BASH` if it names a file that
    exists, else the one shipped with the Git installation `git` itself runs
    from, else a `bash` on PATH that is neither the WSL launcher nor a
    WindowsApps alias. No usable candidate is an environment error, never a
    silent fallback to whatever PATH offers. A typo'd override falls THROUGH
    rather than being trusted, so it is reported by `preflight` instead of by
    a FileNotFoundError out of `Popen` much later."""
    override = os.environ.get("AGENTFLOW_BASH")
    if override and os.path.isfile(override):
        return override
    exec_path = _git_exec_path()
    if exec_path:
        # Git for Windows: <git-root>/mingw64/libexec/git-core -- walk up to the
        # ancestor that owns `usr/bin` and take its bash.
        p = Path(exec_path.replace("\\", "/"))
        for anc in (p, *p.parents):
            if not (anc / "usr" / "bin").is_dir():
                continue
            for cand in (anc / "usr" / "bin" / "bash.exe", anc / "bin" / "bash.exe",
                         anc / "usr" / "bin" / "bash", anc / "bin" / "bash"):
                if cand.exists():
                    return str(cand)
            break
    found = shutil.which("bash")
    if found and not any(d in found.replace("\\", "/").lower() for d in _REJECTED_BASH_DIRS):
        return found
    raise RuntimeError("no usable bash")


def gates() -> list[tuple[str, list[str], int]]:
    b = resolve_bash()
    return [
        ("ci-steps-all", [b, "scripts/ci-steps", "all"], 45),
        ("check-goldens", [b, "scripts/check-goldens"], 45),
    ]


def cdo_gate() -> tuple[str, list[str], int]:
    return (CDO_GATE_KEY, [resolve_bash(), "scripts/cdo-gate"], 45)


# ⟨TLS-190⟩ A gate's exit 66 is VOID: a host suspend overlapped a timed or failed
# step, so the gate proved nothing either way. Only when the gate's log holds
# that gate's own verdict line, matched anchored and exactly: a bare 66 (a stub,
# a wrapper, sysexits' EX_NOINPUT), or "VOID" in some test's output, is a failure
# like any other. check-goldens has no VOID.
VOID_EXIT = 66
VOID_LINES = {"ci-steps-all": re.compile(r"^ci-steps: VOID at '[a-z-]+'$", re.M),
              CDO_GATE_KEY: re.compile(r"^cdo-gate: VOID$", re.M)}


def gate_void(name: str, r) -> bool:
    """True when gate `name`'s result `r` is the gate's own VOID."""
    rx = VOID_LINES.get(name)
    if rx is None or r.exit_code != VOID_EXIT or r.timed_out:
        return False
    try:
        return rx.search(Path(r.log_path).read_text(encoding="utf-8", errors="replace")) is not None
    except OSError:
        return False


def expected_gate_commands() -> dict[str, list[str]]:
    """⟨TLS-63⟩ The one command each attested gate name stands for. `run` refuses
    any other command under these names, and `attest` takes a gate as green only
    from a recorded run of exactly this command: a `cdo-gate --only ...` subset,
    `check-goldens --regen` or `-- true` recorded under the full gate's name would
    otherwise be attested as the full gate."""
    b = resolve_bash()
    cmds = {name: argv for name, argv, _ in gates() + [cdo_gate()]}
    cmds["check-goldens-coverage"] = [b, "scripts/check-goldens", "--verify-coverage"]
    return cmds


class Fail(Exception):
    def __init__(self, payload: dict, code: int = 1):
        super().__init__(json.dumps(payload))
        self.payload, self.code = payload, code


def slug(title: str) -> str:
    s = re.sub(r"[^a-z0-9]+", "-", title.lower()).strip("-")
    return s[:31].rstrip("-")


def _emit(obj: dict, code: int = 0) -> int:
    print(json.dumps(obj, indent=2, default=str))
    return code


def _ctx(args) -> Ctx:
    # AGENTFLOW_NOW is the clock seam: without it every CLI-built Ctx uses the
    # real wall clock, so no test can reach a staleness/deadline branch without
    # actually waiting. A fixture that wants a frozen "now" for a CLI-driven
    # call sets this env var; direct callers of the library functions keep
    # passing their own `now=` callable to `Ctx` as before.
    now = (lambda: float(os.environ["AGENTFLOW_NOW"])) if "AGENTFLOW_NOW" in os.environ else time.time
    return Ctx(paths=Paths(Path(args.root).resolve()), dry_run=args.dry_run, run_id=args.run_id, now=now)


def _beat_if_owner(ctx: Ctx):
    if ctx.dry_run or lock.own(ctx) is None:
        return None
    return lock.beat


def _lease_rows(ctx: Ctx) -> list[dict]:
    """Every lease, with whether it is stale, for `preflight` and `status`."""
    now, aw = ctx.now(), ctx.awake_now()
    return [{**asdict(lk), "stale": lock.is_stale(lk, now, aw)} for lk in lock.all_locks(ctx)]


def _docs_only(git: Git, base: str, head: str) -> bool:
    files = git.changed_files(base, head)
    return bool(files) and all(f.startswith("docs/") or f.endswith(".md") for f in files)


def _grammar(ctx: Ctx) -> str:
    return str(ctx.paths.root / "tree-sitter-al")


def _verify_target_dir(ctx: Ctx) -> str:
    """The build cache a gate running in the verification worktree
    (`worktrees.verify_path`) writes to: by default `<root>/target-verify`,
    its own, NEVER the main checkout's `target/`.

    MEASURED. Test binaries bake `env!("CARGO_MANIFEST_DIR")` (175 uses in
    `tests/` and `src/`), and cargo reuses a binary whose Rust sources did not
    change, whatever path it was built at. So "cargo keys artifacts by
    content", the reason this used to share the root's `target/`, is false for
    exactly the binaries the gates run. Observed on server1 after #190's
    post-merge (merge 81e858ac): `ci-steps all` and `cdo-gate` in the main
    checkout ran binaries built in the deleted verify tree and failed (37 lib
    failures in cdo-gate, e.g. `vendored ws-d2 fixture missing at
    /work/al-sem-verify-merge-81e858acea85/tests/fixtures/ws-d2`); a single
    test passed only after a recompile. A separate cache keeps verify-built
    binaries out of the checkout's `target/`, and the verify tree's FIXED path
    keeps every binary in this cache pointing at the tree it runs in.

    The cost is one more cache: on server1 `target/` is 9.7 GB and `/work`
    has 1.7 TB free, and its first verify build is cold. (History: the shared
    cache was chosen on the Windows box, where `target/` was 65G and `U:` had
    55G free.) The worktree stays source-only, so `rm -rf` stays fast.

    Precedence: an explicit `AGENTFLOW_VERIFY_TARGET_DIR` wins, then an
    operator's inherited `CARGO_TARGET_DIR`, then `<root>/target-verify`."""
    return (os.environ.get("AGENTFLOW_VERIFY_TARGET_DIR")
            or os.environ.get("CARGO_TARGET_DIR")
            or str(ctx.paths.root / "target-verify"))


def _with_bash(cmd: list[str]) -> list[str]:
    """Rewrite a child argv whose first element is the bare token `bash` to the
    interpreter `resolve_bash` picked. The conductor's gate lines read
    `-- bash scripts/ci-steps all`, and a bare `bash` is resolved by
    CreateProcess against the inherited PATH -- from PowerShell, the WSL
    launcher, which fails every gate red instead of failing as an environment
    error. Only the exact token is rewritten: a caller that already named its
    interpreter, by full path or otherwise, is passed through untouched. The
    rewrite is idempotent, so applying it at both the CLI boundary and here
    costs nothing."""
    return [resolve_bash(), *cmd[1:]] if cmd and cmd[0] == "bash" else list(cmd)


# The gate semaphore. A HEAVY gate (a full build or the goldens/CDO suites)
# runs only while it holds one of `heavy_gates` OS mutexes `gate-<k>`, so two
# sessions' gates never build at once. The NAME is the classifier: the
# conductor already names gates with these strings and `attest` keys on them.
# `check-goldens-coverage` (no build) and `ci-wait` stay light.
HEAVY_GATES = frozenset({"ci-steps-all", "check-goldens", "check-goldens-regen", "cdo-gate"})
# A measurement (`agentflow run --name bench -- python scripts/bench_ab.py run …`)
# takes EVERY slot: its wall clock and peaks are the claim, and on #160 step 2 a
# gate building beside a bench widened the digest wall band from 0.6 s to 8-16 s.
# `cdo-gate` too, for memory: its `program_resolve_harness` alone peaked at
# 23 GB on 2026-10-25, and with a second session's gate beside it the 32 GiB
# tentacle cgroup OOM-killed it.
EXCLUSIVE_GATES = frozenset({"bench", "cdo-gate", "cdo-gate-on-revert"})
QUEUE_POLL_S = 15.0     # how often a queued gate retries the semaphore
QUEUE_BEAT_S = 60.0     # how often a queued gate refreshes its run's lease
QUEUE_TIMEOUT, HALTED_WHILE_QUEUED = "gate-queue-timeout", "halted-while-queued"


class GateQueued(RuntimeError):
    """A heavy gate never got the semaphore. `failure` is
    `gate-queue-timeout` (waited `gate_wait_minutes`) or `halted-while-queued`.
    Not a verdict: the child never started."""

    def __init__(self, failure: str, queued_s: float):
        super().__init__(f"{failure} after {queued_s:.0f} s")
        self.failure, self.queued_s = failure, queued_s


def _is_heavy(name: str) -> bool:
    return name in HEAVY_GATES or name in EXCLUSIVE_GATES or name.endswith("-on-revert")


def _take_slots(ctx: Ctx, name: str, keys: list[int], stack: ExitStack) -> bool:
    """Take every `gate-<k>` in `keys` into `stack`, or none of them."""
    attempt = ExitStack()
    try:
        for k in keys:
            attempt.enter_context(mutex(ctx, f"gate-{k}", timeout=0))
    except MutexTimeout:
        attempt.close()
        return False
    for k in keys:
        info = ctx.paths.agent / "mutex" / f"gate-{k}.json"
        write_json(ctx, info, {"run_id": ctx.run_id, "name": name, "pid": os.getpid(), "since": ctx.now()})
        attempt.callback(info.unlink, missing_ok=True)
    stack.enter_context(attempt)
    return True


def _gate_slot(ctx: Ctx, name: str, halt_aborts: bool, stack: ExitStack) -> float:
    """Take a free `gate-<k>` mutex into `stack`; return the seconds waited.

    A mutex, not a lease: if this process dies, the OS frees it, so it never
    goes stale. Taken ONLY here, and the merge lane never is, so nothing
    takes gate then lane (no deadlock). While waiting: beat the run's own
    lease every QUEUE_BEAT_S, and, when `halt_aborts`, stop on HALT and on
    the run's wall clock. `post-merge` passes `halt_aborts=False`: it runs
    under HALT and past the deadline, and so must its queue. The wait does
    not count toward the gate's own `--timeout`."""
    n = max(1, config(ctx)["heavy_gates"])
    wait_s = config(ctx)["gate_wait_minutes"] * 60
    start = last_beat = time.monotonic()
    # An exclusive gate needs all `n` slots at once; any other heavy gate, one.
    wanted = [list(range(n))] if name in EXCLUSIVE_GATES else [[k] for k in range(n)]
    while True:
        for keys in wanted:
            if _take_slots(ctx, name, keys, stack):
                return time.monotonic() - start
        waited = time.monotonic() - start
        owner = not ctx.dry_run and lock.own(ctx) is not None
        if owner and time.monotonic() - last_beat >= QUEUE_BEAT_S:
            try:
                lock.beat(ctx)
                last_beat = time.monotonic()
            except MutexTimeout:
                pass        # `registry` busy past its timeout: beat next round (30 min slack)
        if halt_aborts:
            if lock.halted(ctx) is not None:
                raise GateQueued(HALTED_WHILE_QUEUED, waited)
            if owner:
                budget.check_deadline(ctx)
        if waited >= wait_s:
            raise GateQueued(QUEUE_TIMEOUT, waited)
        time.sleep(QUEUE_POLL_S)


def _cdo_ws_ok() -> bool:
    cdo = os.environ.get("CDO_WS")
    return bool(cdo) and Path(cdo).exists()


def _run_gate(ctx: Ctx, name: str, cmd: list[str], minutes: int, cwd: Path, *,
              cargo_target_dir: str | None = None, halt_aborts: bool = True) -> supervise.Result:
    ctx.write_guard("run gate")
    with ExitStack() as stack:
        queued = _gate_slot(ctx, name, halt_aborts, stack) if _is_heavy(name) else 0.0
        r = _run_gate_now(ctx, name, cmd, minutes, cwd, cargo_target_dir)
    r.queued_s = round(queued, 1)
    return r


def _run_gate_now(ctx: Ctx, name: str, cmd: list[str], minutes: int, cwd: Path,
                  cargo_target_dir: str | None) -> supervise.Result:
    # `_grammar` is derived from `ctx.paths.root`, NOT from `cwd`, and that is
    # load-bearing rather than incidental: it is what lets a gate run in a
    # worktree that has no grammar clone of its own. See `worktrees`.
    env = supervise.sanitized_env(os.environ.copy(), _grammar(ctx), cargo_target_dir)
    # One log PER INVOCATION, under the gate's name (#43): with `logs/<name>.log`,
    # a re-run under the same name truncated the file a killed run's children
    # were still writing, and the two runs' output interleaved. The result
    # carries the path, so nothing needs to guess it.
    log = ctx.run_dir / "logs" / name / f"{time.strftime('%Y%m%dT%H%M%S')}-{uuid.uuid4().hex[:8]}.log"
    # Here as well as at the `run` boundary, so every caller is covered rather
    # than only the one that happens to pass conductor-supplied argv.
    return supervise.run(ctx, _with_bash(cmd), cwd=cwd, log_path=log, timeout_s=minutes * 60,
                         beat=_beat_if_owner(ctx), env=env)


# ---- subcommands -----------------------------------------------------------

def cmd_preflight(args, ctx, gh, git):
    fails = []
    if git.branch() != "master":
        fails.append("not-on-master")
    # THE ONE IMPLEMENTATION OF THE PROBE -- `Git.tree_state`, the same one
    # `cmd_post_merge` asks. Raw `git status --porcelain` (`is_clean`) was
    # still here, which meant the 2026-09-14 checkout -- a tracked file whose
    # CONTENT matches HEAD, materialised with the other line ending, reported
    # ` M` by porcelain forever -- failed EVERY tick at preflight. The arc
    # moved the probe where it caused a revert and left it where it stops the
    # loop: the same lie, pointed the other way.
    #
    # `refresh=not ctx.dry_run` because `update-index -q --refresh` WRITES
    # `.git/index` (the stat cache). Under `--dry-run` this command must be
    # provably write-free, and the refresh is an optimisation -- it settles a
    # pure mtime difference before the status probe -- never a correctness
    # requirement: the content comparison decides `semantic` either way.
    #
    # `semantic` ONLY. An untracked path is not evidence about the tree's
    # contents -- `is_clean()` counted one as dirt, which is why a stray
    # scratch file used to stop the whole loop -- and a content-identical
    # path whose porcelain disagrees is an operationally odd checkout, not a
    # changed one. The latter is REPORTED below, in its own non-fatal field.
    state = git.tree_state(refresh=not ctx.dry_run)
    if state.semantic:
        fails.append("tree-dirty")
    try:
        git.fetch()
    except GitError:
        fails.append("fetch-failed")
    # BEHIND is not a failure, DIVERGED is. With several sessions a sibling's
    # merge moves `origin/master`, and only that sibling's post-merge
    # fast-forwards the root; issue worktrees branch from `origin/master`
    # (`make-worktree`), so a lagging root `master` builds nothing wrong. A
    # root `master` carrying a commit `origin` lacks still stops the tick.
    # Fully qualified refs: `master` alone prefers a tag of that name.
    behind = False
    if not git.is_ancestor("refs/heads/master", "refs/remotes/origin/master"):
        fails.append("master-differs-from-origin")
    else:
        behind = git.rev("refs/heads/master") != git.rev("refs/remotes/origin/master")
    if (h := lock.halted(ctx)) is not None:
        fails.append(f"halt:{h}")
    # Computed INDEPENDENTLY of the halt row above, and that independence IS
    # the point. HALT is one global file; clearing it erases the obligation it
    # stood for, so on its own it would let a careless `clear-halt` resume the
    # loop over a merge nothing ever verified. An incident is keyed by MERGE
    # SHA and only `resolve-incident` (operator-only) or a genuinely clean
    # post-merge pass closes one. Pure read: `read_json` of a missing file
    # returns the default, so the dry-run write-freedom guarantee holds.
    #
    # TERMINAL records only. A record still in `verifying` state -- a
    # post-merge that opened its obligation and was killed before it reached a
    # verdict -- is REPORTED below and fails nothing: this row would otherwise
    # gate the `recover` that discharges it, because the conductor stops the
    # tick on `ok:false` before it ever reaches `recover`. Visible, not fatal.
    for inc in incidents.unresolved(ctx):
        fails.append(f"incident:{inc['merge_sha'][:12]}")
    # LIVE leases only. A stale lease still holds its slot at `claim`, but
    # failing here on it would stop the tick before it reaches the `recover`
    # that frees the slot; it is listed in `locks` (and `stale_lock`) instead.
    # With the default `slots: 1` one live lease is `slots-full`, which is
    # the old `lock-live:<run>` row under the name the claim itself uses.
    leases = _lease_rows(ctx)
    if sum(not r["stale"] for r in leases) >= config(ctx)["slots"]:
        fails.append("slots-full")
    stale = [r for r in leases if r["stale"]]
    if not gh.auth_ok():
        fails.append("gh-auth")
    if not _cdo_ws_ok():
        fails.append("cdo-ws")
    if not (ctx.paths.root / "tree-sitter-al" / "src" / "node-types.json").exists():
        fails.append("grammar")
    try:
        resolve_bash()
    except RuntimeError:
        fails.append("bash")
    # The same rule `claim` refuses on (`lock.disk_required_gb`): the floor
    # plus a reserve per live run. Failing while a sibling runs only means
    # "do not claim now".
    live = sum(not r["stale"] for r in leases)
    free_gb = lock.disk_free_gb(ctx)
    need_gb = lock.disk_required_gb(ctx, live)
    if free_gb < need_gb:
        fails.append(f"disk-free:{free_gb}GB")
    # With `target_root`, the builds' reserve is asked of their own drive.
    target_free, target_need = lock.target_disk(ctx, live) or (None, None)
    if target_free is not None and target_free < target_need:
        fails.append(f"disk-free:targets:{target_free}GB")
    # Not failures. Risk (g)3 of the parallel-issues design: an inherited
    # CARGO_TARGET_DIR makes every issue worktree build into one directory,
    # so two runs' gates contend for it (#60).
    warnings = []
    if os.environ.get("CARGO_TARGET_DIR"):
        warnings.append(f"cargo-target-dir-set:{os.environ['CARGO_TARGET_DIR']}")
    # `stale_locks` is what `recover --issue` works through. `stale_lock` (the
    # first, or null) stays one release for the old prompt text.
    stale_locks = [{k: v for k, v in r.items() if k != "stale"} for r in stale]
    out = {"ok": not fails, "failures": fails, "locks": leases, "stale_locks": stale_locks,
           "stale_lock": stale_locks[0] if stale_locks else None,
           "disk_free_gb": free_gb, "disk_required_gb": need_gb,
           "target_free_gb": target_free, "target_required_gb": target_need,
           "warnings": warnings, "master_behind_origin": behind, "incidents": incidents.visible(ctx),
           "reviewers_check": "conductor: pi_models must list both reviewer models"}
    if state.status_only:
        # Visible, never a verdict: this branch must not touch `fails`. The
        # checkout disagrees with `.gitattributes`; nothing about it says a
        # tracked file changed. `_total` is the real count, always -- the list
        # beside it is the cut one.
        out["tree_anomaly"] = state.status_lines[:MAX_ANOMALY_LISTED]
        out["tree_anomaly_total"] = len(state.status_lines)
    return _emit(out, 0 if not fails else 1)


def cmd_fetch(args, ctx, gh, git):
    issues = gh.list_open_issues()
    allowed = gh.collaborators() | {args.repo.split("/")[0]}
    ok, excluded = eligibility.eligible(issues, allowed)
    # The lease, not the label, says an issue is taken: `agent-working` is
    # added AFTER the lease and can lag. Live or stale alike (a stale lease
    # belongs to `recover`). Eligibility still sees every open issue, so the
    # dependency graph is unchanged.
    held = {lk.issue: lk.run_id for lk in lock.all_locks(ctx)}
    ok = [i for i in ok if i.number not in held]
    excluded = ([eligibility.Excluded(i, f"locked:{held[i.number]}") for i in issues if i.number in held]
                + [e for e in excluded if e.issue.number not in held])
    pick = eligibility.oldest(ok, 10)
    return _emit({
        "open_count": len(issues),
        "eligible": [{"number": i.number, "title": i.title, "body": eligibility.truncate_body(i.body),
                      "labels": sorted(i.labels), "author": i.author, "created_at": i.created_at} for i in pick],
        "eligible_total": len(ok),
        "excluded": [{"number": e.issue.number, "reason": e.reason} for e in excluded],
    })


def cmd_recover(args, ctx, gh, git):
    now, aw = ctx.now(), ctx.awake_now()
    if args.issue is not None:
        lk = lock.for_issue(ctx, args.issue)
        if lk is None:
            raise Fail({"error": "no stale lock", "issue": args.issue})
        if not lock.is_stale(lk, now, aw):
            raise Fail({"error": f"lock-live:{lk.run_id}", "issue": args.issue})
    else:
        # Today's call shape still works when there is one stale lease. With
        # more, guessing would recover the wrong issue: name one.
        stale = [x for x in lock.all_locks(ctx) if lock.is_stale(x, now, aw)]
        if not stale:
            raise Fail({"error": "no stale lock"})
        if len(stale) > 1:
            raise Fail({"error": "several stale locks; name one with --issue",
                        "stale_locks": [asdict(x) for x in stale]}, 2)
        lk = stale[0]
    ctx.run_id = ctx.run_id or new_run_id(now)
    # Make the lease live under this run's name before acting on it, so a
    # second session recovering at the same time gets `lock-live` and leaves
    # it alone. It keeps the stale run's id (see `lock.steal_for_recovery`).
    try:
        lk = lock.steal_for_recovery(ctx, lk)
    except lock.LockHeld as e:
        raise Fail({"error": e.code, "detail": str(e)})
    out = recovery.recover_stale(ctx, git, gh, lk, worktrees_parent=ctx.paths.root.parent)
    if out.get("action") == "blocked-crashed":
        # A crashed run that merged nothing has nothing to verify: a merge
        # lane it named (taken, then the merge never landed) is freed.
        lock.release_lane(ctx, run_id=lk.run_id)
    if out.get("action") == "merged-needs-post-merge":
        # A merged stale run is not fully recovered until ITS follow-through
        # (post-merge, discoveries, finish, cleanup) runs -- under the
        # recovering run's OWN lock, so those calls are fenced exactly like
        # any other claimed work rather than running lock-free.
        #
        # `started=lk.started` -- the ORIGINAL claim's date, not `now`. This
        # lock holds the SAME work the stale lock held; it is not a new
        # claim. `recover_stale`'s recency axis asks "did GitHub date this
        # merge before the work was claimed?", and a follow-through lock
        # stamped `now` is always later than the merge it just adopted, so
        # that axis would refuse its own work BY CONSTRUCTION: a post-merge
        # killed mid-gates inside a follow-through could never be recovered
        # again, and master would keep an unverified merge behind a
        # `verifying` row. `heartbeat` deliberately stays `now` (see
        # `lock.acquire`) -- carrying it back would make this lock born stale.
        #
        # `handover`, not release-then-acquire: one write replaces the stolen
        # lease, so the issue never has no lease (a sibling could claim it).
        lock.handover(ctx, lk.issue, started=lk.started)
        ctx.run_dir.mkdir(parents=True, exist_ok=True)
        budget.init(ctx, claimed_at=ctx.now())
        worktree = str(ctx.paths.root.parent / recovery.worktree_name(lk.issue, lk.attempt))
        write_json(ctx, ctx.run_dir / "claim.json",
                   {"issue": lk.issue, "attempt": lk.attempt, "branch": out["branch"], "worktree": worktree})
        # The recovering run performed no merge of its own, so it has no
        # `cmd_merge` to mint the record `post-merge` demands. The merged PR
        # `recover_stale` just read IS that provenance, and it is not caller
        # text: the branch prefix came from the stale LOCK's issue, and GitHub
        # itself reports the state as MERGED and names the commit. Writing the
        # equivalent record keeps this path supported without giving anyone
        # else a way around the check.
        mergeops.write_merge_record(ctx, mergeops.MergeRecord(
            issue=lk.issue, pr=out["pr"], merge_sha=out["merge_sha"],
            run_id=ctx.run_id, source="recover"))
        out["worktree"] = worktree
    return _emit(out)


def cmd_claim(args, ctx, gh, git):
    lock.require_not_halted(ctx)
    ctx.run_id = ctx.run_id or new_run_id(ctx.now())
    attempt = read_json(ctx.paths.attempts, default={}).get(str(args.issue), 0) + 1
    try:
        lk = lock.acquire(ctx, args.issue, args.session, attempt, loop_max=args.loop_max)
    except lock.LockHeld as e:
        # Nothing was created, labelled or counted. `issue-held` means "try
        # the next ranked issue"; `slots-full` and `disk-low` mean "do not
        # claim now"; `loop-exhausted` ends the loop.
        raise Fail({"error": e.code, "detail": str(e)})
    try:
        ctx.run_dir.mkdir(parents=True, exist_ok=True)
        budget.init(ctx, claimed_at=lk.started)
        issue = gh.issue(args.issue)
        info = {
            "run_id": ctx.run_id, "issue": args.issue, "attempt": attempt, "session": args.session,
            "branch": f"issue/{args.issue}-{args.title_slug}-a{attempt}",
            "worktree": str(ctx.paths.root.parent / recovery.worktree_name(args.issue, attempt)),
            "body_hash": mergeops.body_hash(issue.body), "title": issue.title,
        }
        # #45: a design handed off at the spec-panel cap was ratified against
        # THIS body. An edited issue may have moved the Acceptance it answers,
        # so the handoff is void and this attempt runs the panel from scratch.
        handoffs = read_json(ctx.paths.handoffs, default={})
        handoff = handoffs.get(str(args.issue))
        if handoff is not None:
            if handoff.get("body_hash") == info["body_hash"]:
                info["handoff"] = handoff
            else:
                info["handoff_void"] = "issue-edited"
        write_json(ctx, ctx.run_dir / "claim.json", info)
        gh.ensure_labels(LABELS)
        gh.add_labels(args.issue, ["agent-working"])
        gh.comment(args.issue, f"agentflow run `{ctx.run_id}` (attempt {attempt}) claimed this issue. Session: {args.session}")
        info["reconciled"] = discoveries.reconcile_pending(ctx, gh)
        # The attempt counter is only consumed once every fallible step above
        # has succeeded -- a rolled-back claim (nothing labelled, no branch
        # made) must not burn one of the three attempts.
        #
        # Re-read under mutex `registry`, never written back from a snapshot:
        # a sibling claim of another issue may have bumped its own count since.
        update_json(ctx, ctx.paths.attempts, lambda a: {**a, str(args.issue): attempt},
                    mutex_name="registry", default={})
        # Consumed (or voided) under the same rule: a rolled-back claim leaves
        # the handoff for the next one. Re-read under the mutex, not written
        # back from the snapshot above: another run's handoff may have landed
        # since.
        if handoff is not None:
            update_json(ctx, ctx.paths.handoffs,
                        lambda h: {k: v for k, v in h.items() if k != str(args.issue)},
                        mutex_name="handoffs", default={})
    except Exception as e:
        try:
            gh.remove_label(args.issue, "agent-working")  # best-effort; may not have been set yet
        except Exception:
            pass
        try:
            lock.release(ctx)
        except Exception:
            pass  # never let a release failure mask the original error
        if args.loop_max is not None:
            try:
                budget.loop_refund(ctx)  # the budget counts claims that landed
            except Exception:
                pass
        raise Fail({"error": f"claim rolled back: {e}"})
    if handoff is not None:
        try:
            # Best-effort, after the claim is final: a stale mirror label must
            # not undo a claim that already consumed its attempt and handoff.
            gh.remove_label(args.issue, "agent-design-ready")
        except Exception:
            pass
    return _emit(info)


def cmd_make_worktree(args, ctx, gh, git):
    """The issue worktree, made by the executor instead of the conductor's
    own `git worktree add` in the shared root (which raced a sibling
    session's git writes). Fenced; the names come from THIS run's
    `claim.json`, never argv. The base is `origin/master` after a fetch,
    pinned to its SHA: the root's `master` can lag a sibling's merge until
    that sibling's post-merge fast-forwards it."""
    ctx.write_guard("make worktree")
    lock.require_not_halted(ctx)
    lk = lock.check_fence(ctx)
    claim = read_json(ctx.run_dir / "claim.json")
    if not isinstance(claim, dict) or claim.get("issue") != lk.issue or not claim.get("worktree"):
        raise Fail({"error": "no claim.json for this run's lease"})
    git.fetch()
    base = git.rev("refs/remotes/origin/master")
    git.worktree_add(Path(claim["worktree"]), claim["branch"], base)
    target_root = config(ctx)["target_root"]
    built = worktrees.link_target(Path(claim["worktree"]), Path(target_root)) if target_root else None
    seeded = False if built else worktrees.seed_target(ctx.paths.root, Path(claim["worktree"]))
    return _emit({"worktree": claim["worktree"], "branch": claim["branch"], "base": base,
                  "target": str(built) if built else None, "seeded": seeded})


def cmd_beat(args, ctx, gh, git):
    lock.beat(ctx)
    return _emit({"heartbeat": lock.own(ctx).heartbeat})


def cmd_halt_check(args, ctx, gh, git):
    h = lock.halted(ctx)
    return _emit({"halted": h}, 0 if (h is None or args.terminal) else 1)


def cmd_set_halt(args, ctx, gh, git):
    lock.set_halt(ctx, args.reason)
    return _emit({"halted": args.reason})


def cmd_clear_halt(args, ctx, gh, git):
    """OPERATOR-ONLY. `lock.require_operator` is what enforces that, not the
    absence of a line in the conductor prompt."""
    try:
        cleared = lock.clear_halt(ctx, args.reason, args.by)
    except lock.OperatorOnly as e:
        return _emit({"cleared": None, "refused": "operator-only", "detail": str(e)}, 1)
    except lock.HaltClearRefused as e:
        return _emit({"cleared": None, "refused": e.reason, "detail": e.detail}, 1)
    # Surfacing the surviving obligations in the SUCCESS payload is the point
    # of the incident record: the operator learns here, not two commands
    # later, that the loop is still stopped and which merge is stopping it.
    return _emit({"cleared": cleared,
                  "unresolved_incidents": [i["merge_sha"] for i in incidents.unresolved(ctx)]})


def cmd_grant(args, ctx, gh, git):
    """For the operator: raise one panel-round cap of the run holding issue
    `--issue` by `--n`.

    #190 needed a sixth spec round; the override happened outside the budget
    file, so `status` and the retained budget under-counted that issue. Only
    the run-id half of `require_operator` applies: the run being extended is
    live by design. That half refuses a call CARRYING a run id; a process that
    drops it is not stopped, so for `grant`, as for `unblock`, the prompt is
    the guard. Hence the narrow key set: only `spec_rounds` and
    `final_rounds` (`budget.GRANTABLE`). Fails closed on any other key, a
    non-positive `--n`, or an issue no lease names."""
    ctx.write_guard("grant budget")
    try:
        lock.require_human(ctx, "grant")
    except lock.OperatorOnly as e:
        return _emit({"granted": None, "refused": "operator-only", "detail": str(e)}, 1)
    if args.key not in budget.GRANTABLE:
        return _emit({"granted": None, "refused": "key-not-grantable", "detail": list(budget.GRANTABLE)}, 1)
    if args.n < 1:
        return _emit({"granted": None, "refused": "bad-n", "detail": args.n}, 1)
    lk = next((x for x in lock.all_locks(ctx) if x.issue == args.issue), None)
    if lk is None:
        return _emit({"granted": None, "refused": "no-lease", "detail": args.issue}, 1)
    cap = budget.grant(ctx, lk.run_id, args.key, args.n, args.by, args.issue)
    return _emit({"granted": {"issue": args.issue, "run_id": lk.run_id, "key": args.key,
                              "n": args.n, "cap": cap}})


def cmd_resolve_incident(args, ctx, gh, git):
    """OPERATOR-ONLY. The human asserting that a recorded incident is closed."""
    try:
        rec = incidents.resolve(ctx, args.merge_sha, by=args.by, note=args.note)
    except lock.OperatorOnly as e:
        return _emit({"resolved": None, "refused": "operator-only", "detail": str(e)}, 1)
    except incidents.IncidentRefused as e:
        return _emit({"resolved": None, "refused": e.reason, "detail": e.detail}, 1)
    return _emit({"resolved": rec})


def cmd_incidents(args, ctx, gh, git):
    return _emit({"incidents": incidents.all_records(ctx)})


def cmd_unblock(args, ctx, gh, git):
    # A unique id: two unblocks at once must not share one. `count_slot=False`
    # because an unblock does no work; it still refuses `issue-held`, so it
    # never relabels an issue a run (or a stale lease) is holding.
    ctx.run_id = f"unblock-{uuid.uuid4().hex[:6]}"
    try:
        lock.acquire(ctx, args.issue, "human", 0, count_slot=False)
    except lock.LockHeld as e:
        raise Fail({"error": e.code, "detail": str(e)})
    try:
        gh.remove_label(args.issue, "agent-blocked")
    finally:
        lock.release(ctx)
    return _emit({"unblocked": args.issue})


def cmd_run(args, ctx, gh, git):
    lock.require_not_halted(ctx)
    mine = lock.own(ctx)
    others = lock.all_locks(ctx)
    if mine is None and others:
        # A run that has lost (or never held) a lease must not be allowed to
        # drive an unsupervised, unfenced child process while runs hold
        # leases -- refuse outright rather than silently running unsupervised.
        # With slots, a sibling's lease always exists, so "a lease that is
        # not mine" no longer means "I lost mine"; owning none does.
        raise lock.FenceError(f"no lease names run {ctx.run_id}; leases are held by "
                              f"{', '.join(lk.run_id for lk in others)}")
    supervised = mine is not None
    if supervised:
        budget.check_deadline(ctx)
    cwd = Path(args.cwd).resolve() if args.cwd else ctx.paths.root
    # Probed BEFORE the child (and again after, in `record_gate_run`): the
    # record names the tested code only if nothing moved while the gate ran
    # (spec 2026-10-18, post-merge identity skip). Bookkeeping never costs a
    # gate its verdict: a failed probe or record is reported, not raised.
    child = _with_bash(args.child)
    # TLS-63: an attested gate name runs only its own command, so a cheaper
    # variant cannot be recorded (and later attested) under the full gate's name.
    # Only an attested name looks up its command (and resolves bash for it).
    attested = args.name in (*REQUIRED_GATE_KEYS, CDO_GATE_KEY)
    expected = expected_gate_commands().get(args.name) if attested else None
    if expected is not None and not identity._same_command(child, expected):
        return _emit({"error": "gate-command-mismatch", "name": args.name, "argv": child,
                      "expected": expected}, 2)
    if expected is not None:
        # Review r1 (sol): the file-name match and the recorded tree are only
        # evidence when the gate script is that tree's and bash is the real one:
        # run from the checkout's top (a subfolder may hold a shadow
        # `scripts/cdo-gate` while git still reports the clean parent tree), and
        # with the interpreter `resolve_bash` picks (not a `bash` symlink to `true`).
        why = _gate_launch_refusal(child, expected, cwd)
        if why:
            return _emit({"error": "gate-command-mismatch", "name": args.name, "detail": why}, 2)
    # Review r1 (Fable): the full command with the speed phase switched off is a
    # subset under the exact argv; the record would not show it.
    if args.name == CDO_GATE_KEY and os.environ.get("CDO_GATE_NO_SPEED") == "1":
        return _emit({"error": "gate-command-mismatch", "name": args.name,
                      "detail": "CDO_GATE_NO_SPEED is set: cdo-gate would skip its speed phase"}, 2)
    cdo = args.name == CDO_GATE_KEY
    record_error = None
    try:
        before = identity.probe(ctx, cwd, cdo=cdo)
    except Exception as e:  # noqa: BLE001
        before, record_error = None, f"probe: {e}"
    try:
        r = _run_gate(ctx, args.name, child, args.timeout, cwd)
    except GateQueued as e:
        # Not a verdict: the child never started. `gate-queue-timeout` is
        # worth one more try; `halted-while-queued` is `blocked halted`.
        return _emit({"exit_code": None, "failure": e.failure, "queued_s": round(e.queued_s, 1),
                      "supervised": supervised}, 1)
    out = {"exit_code": r.exit_code, "log": str(r.log_path), "timed_out": r.timed_out,
           "seconds": round(r.seconds, 1), "queued_s": r.queued_s, "supervised": supervised}
    if before is not None:
        try:
            identity.record_gate_run(ctx, args.name, r, cwd, argv=child, supervised=supervised,
                                     before=before, cdo=cdo)
        except Exception as e:  # noqa: BLE001
            record_error = f"record: {e}"
    if record_error is not None:
        out["record_error"] = record_error
    if r.contended_build:
        # #60: another build held target/ -- environmental, not a gate verdict.
        out["failure"] = "contended-build"
    elif gate_void(args.name, r):
        # ⟨TLS-190⟩ Not a verdict either: re-run the gate, no diagnosis.
        out["failure"] = "void"
    return _emit(out, 0 if r.exit_code == 0 else 1)


def cmd_charge(args, ctx, gh, git):
    try:
        return _emit({"remaining": budget.charge(ctx, args.key, sub=args.sub)})
    except budget.BudgetExceeded as e:
        return _emit({"exhausted": e.key}, 1)
    except budget.DeadlineExceeded:
        # The cap counts awake time since TLS-122; the value keeps its old name
        # on purpose, because the conductor branches on it (see WALL_CLOCK_SECONDS).
        return _emit({"exhausted": "wall-clock"}, 1)


def cmd_check_diff(args, ctx, gh, git):
    g = Git(args.cwd) if args.cwd else git
    files = g.changed_files(args.base, args.head)
    reasons = protect.check_diff(files, g.file_diffs(args.base, args.head, files), args.issue)
    return _emit({"reasons": reasons}, 0 if not reasons else 1)


def cmd_sanitize(args, ctx, gh, git):
    cdo = os.environ.get("CDO_WS")
    found = {f: [asdict(v) for v in sanitize.scan_file(Path(f), cdo)] for f in args.files}
    found = {f: v for f, v in found.items() if v}
    return _emit({"violations": found}, 0 if not found else 1)


def cmd_freeze_check(args, ctx, gh, git):
    g = Git(args.cwd) if args.cwd else git
    v = mergeops.freeze_violations(g, args.H, "HEAD", args.issue)
    return _emit({"violations": v}, 0 if not v else 1)


def _gate_failures(blob: dict, docs_only: bool) -> list[str]:
    """The gate keys that are missing or not exit-code 0. `cdo-gate` is required
    for everything but a docs-only diff, which never runs it."""
    required = [*REQUIRED_GATE_KEYS] + ([] if docs_only else [CDO_GATE_KEY])
    bad = []
    for k in required:
        v = blob.get(k) if isinstance(blob, dict) else None
        if not isinstance(v, int) or isinstance(v, bool) or v != 0:
            bad.append(k)
    return bad


def _gate_launch_refusal(child: list[str], expected: list[str], cwd: Path) -> str | None:
    """⟨TLS-63⟩ Why an attested gate must not run as asked: its interpreter is
    not the resolved bash (by real path), or `cwd` is not the top of its git
    checkout. None when it may run."""
    try:
        same_bash = os.path.samefile(shutil.which(child[0]) or child[0], expected[0])
    except OSError:
        same_bash = False
    if not same_bash:
        return f"the interpreter {child[0]!r} is not {expected[0]!r}"
    try:
        top = subprocess.run(["git", "-C", str(cwd), "rev-parse", "--show-toplevel"],
                             capture_output=True, text=True, check=True).stdout.strip()
    except (OSError, subprocess.CalledProcessError):
        return f"{cwd} is not in a git checkout"
    if Path(top).resolve() != Path(cwd).resolve():
        return f"run from the checkout's top ({top}), not {cwd}"
    return None


def _gate_unrecorded(ctx: Ctx, git: Git, H: str, docs_only: bool,
                     claimed: dict | None = None) -> dict[str, list[str]]:
    """⟨TLS-63⟩ The required gates whose latest record in this run's
    `gate-runs.jsonl` is no evidence that the gate passed on `H`'s tree, each
    with post-merge's own reasons (`identity.record_refusals`): another command
    (a subset, a regen, `true`), not exit 0, a dirty checkout, or another tree
    (an older head, master's checkout). Before the merge, not after it."""
    required = [*REQUIRED_GATE_KEYS] + ([] if docs_only else [CDO_GATE_KEY])
    expected = expected_gate_commands()
    # Review r3 (sol): every attested gate the caller CLAIMS green needs evidence
    # too, not only the required ones: a docs-only attest claiming `cdo-gate: 0`
    # could otherwise close a `closes_by: gate/cdo-gate` entry with no run.
    for k, v in (claimed or {}).items():
        if k in expected and k not in required and v == 0 and not isinstance(v, bool):
            required.append(k)
    latest = identity.latest_records(ctx)
    try:
        h_tree = git.rev(f"{H}^{{tree}}")
    except Exception:  # noqa: BLE001
        h_tree = None
    out = {}
    for k in required:
        rec = latest.get(k)
        try:
            why = ["no-record"] if rec is None else identity.record_refusals(k, rec, expected[k], h_tree)
        except Exception as e:  # noqa: BLE001 -- a malformed record is no evidence (as post-merge)
            why = [f"error:record:{type(e).__name__}"]
        if why:
            out[k] = why
    return out


DISPOSITIONS = ("open", "fixed", "refuted", "deferred")
SEVERITIES = ("critical", "important", "minor")
BLOCKING_SEVERITIES = ("critical", "important")


def _both_accepted(marks: list) -> bool:
    return all(m == "accepted" for m in marks)


def _handoff_marks(marks: list) -> bool:
    """#45's handoff rule, the one the human chose: every mark is a real
    verdict (no missing or `unreviewed`), and at least one reviewer accepted.
    An entry BOTH reviewers re-raised is a live dispute, not a converged
    design. This relaxes only which design may skip the spec panel: `attest`
    still asks `_both_accepted` of every carried entry before a merge."""
    return "accepted" in marks and all(m in ("accepted", "re-raised") for m in marks)


# `closes_by` (P2): an entry whose only remaining work is a record the flow
# writes AFTER the panel. `gate` = an attested gate exit code, `attest` = an
# attested SHA field, `ci-wait` = the `ci-wait` record on the final head.
CLOSES_BY_KINDS = ("gate", "attest", "ci-wait")
ATTEST_SHA_FIELDS = ("B", "H", "final_head")


def _closes_by_ok(entry: dict, closes) -> bool:
    """The entry's `closes_by` is well-formed, the entry is `fixed`, and (when
    `closes` is given) the named record exists. Fails CLOSED: an unknown kind,
    a missing key or a missing record is a failure, never a pass. `closes` is
    None only on the handoff path, which merges nothing."""
    cb = entry.get("closes_by")
    if not isinstance(cb, dict) or cb.get("kind") not in CLOSES_BY_KINDS:
        return False
    if not isinstance(cb.get("key"), str) or not cb["key"] or entry.get("disposition") != "fixed":
        return False
    return closes is None or closes(cb["kind"], cb["key"])


def _attest_closes(gates: dict):
    """What `attest` itself can check: a gate key whose attested exit code is 0,
    or an attested SHA field (already refused unless full). A `ci-wait` record
    only exists after the push, so `merge-gate` checks that one
    (`_ci_wait_unmet`); here only its key is checked."""
    def closes(kind: str, key: str) -> bool:
        if kind == "gate":
            # Only the gates `attest` itself requires: any other key in the
            # blob is the conductor's own word, which nothing else checks.
            if key not in (*REQUIRED_GATE_KEYS, CDO_GATE_KEY):
                return False
            v = gates.get(key) if isinstance(gates, dict) else None
            return isinstance(v, int) and not isinstance(v, bool) and v == 0
        if kind == "attest":
            return key in ATTEST_SHA_FIELDS
        return kind == "ci-wait" and key == "ci-wait"
    return closes


def _ci_wait_argv(pr: int) -> list[str]:
    """The command `issue.md` step 13 runs as `ci-wait`."""
    return ["gh", "pr", "checks", str(pr), "--watch"]


def _ci_wait_unmet(ctx: Ctx, entries, final_head: str, pr: int) -> list[str]:
    """Ids of `closes_by: ci-wait` entries with no green `ci-wait` record on
    `final_head` (the latest one this run wrote). Green means what post-merge
    asks of a gate record: exit code 0, not timed out, supervised, and the
    real command (`gh pr checks <pr> --watch`, compared the way
    `identity._same_command` compares), so `run --name ci-wait -- true` is
    not a CI verdict."""
    if not isinstance(entries, list):
        return []
    ids = [str(e.get("id")) for e in entries
           if isinstance(e, dict) and isinstance(e.get("closes_by"), dict)
           and e["closes_by"].get("kind") == "ci-wait"]
    rec = identity.latest_records(ctx).get("ci-wait") if ids else None
    green = (isinstance(rec, dict) and rec.get("head") == final_head and rec.get("exit_code") == 0
             and rec.get("timed_out") is False and rec.get("supervised") is True
             and identity._same_command(rec.get("argv"), _ci_wait_argv(pr)))
    return [] if green else ids


# P3: the mark the NON-raising reviewer gets on a minor, prose-only fix.
RULE_MARK = "accepted-by-rule"


def _prose_fix_checker(git: Git, issue: int, tip: str, base: str):
    """`entry -> bool`: its `fix_commit` is a full SHA on `base..tip` whose own
    diff touches only gate-inert prose and the two evidence files. Any git
    failure, an empty diff, or one other path is False (fail closed)."""
    allowed = protect.evidence_files(issue)

    def ok(entry: dict) -> bool:
        fix = entry.get("fix_commit")
        if not isinstance(fix, str) or not _FULL_SHA.match(fix):
            return False
        try:
            if not git.is_ancestor(fix, tip) or git.is_ancestor(fix, base):
                return False
            files = git.changed_files(f"{fix}~1", fix)
        except GitError:
            return False
        return bool(files) and all(protect.gate_inert(f) or f in allowed for f in files)
    return ok


def _rule_marks(marks: list, severity: str, blocking: bool, entry: dict, prose_fix, roster) -> list:
    """`accepted-by-rule` counts as `accepted` only on a non-blocking `minor`
    entry whose RAISER accepted it and whose fix is prose only (`prose_fix`).
    The raiser is the entry's `source`, matched against `roster` -- the
    reviewers actually filling the slots, so a stand-in's name under
    `--substitute`. Its slot must be `accepted` and every other slot the rule
    mark. A `source` that fills no slot (the code-review skill, a task
    reviewer, a proof) gets no carve-out. Anywhere else the mark is left as it
    is: an unknown word, so the entry fails."""
    if RULE_MARK not in marks:
        return marks
    raiser = str(entry.get("source", "")).strip().lower()
    slots = [i for i, r in enumerate(roster) if str(r).strip().lower() == raiser]
    ok = (severity == "minor" and not blocking and len(slots) == 1
          and marks[slots[0]] == "accepted"
          and all(m == RULE_MARK for i, m in enumerate(marks) if i != slots[0])
          and prose_fix is not None and prose_fix(entry))
    return ["accepted"] * len(marks) if ok else marks


def _register_failures(entries, roster=mergeops.ROSTER, marks_ok=_both_accepted, closes=None,
                       prose_fix=None) -> list[str]:
    """Ids of findings-register entries that block a merge: a `severity` or a
    `disposition` outside its closed vocabulary (missing included), an entry
    still `open`, one not `accepted` by BOTH reviewers (`marks_ok`; only the
    #45 handoff passes `_handoff_marks` instead), or a blocking finding
    merely `deferred`. Anything that is not a list of entries is itself a
    failure -- an unreadable register is never a converged one.

    "Blocking" is derived from the severity vocabulary the panel actually
    writes (`critical`/`important`, case-insensitively), or an explicit
    `blocking: true`. Matching the literal word "blocking" instead meant the
    rule could not fire against any register the commands produce, so a
    Critical finding both reviewers accepted as deferred merged.

    BOTH vocabularies fail CLOSED, and for the same reason. Testing severity
    for membership in the blocking pair alone would make every unrecognised
    spelling (`High`, `Blocker`, an empty string) a silent downgrade to
    non-blocking -- a guard failing open in the line next to one failing
    closed. An unrecognised word is a malformed entry, not a minor one."""
    if not isinstance(entries, list):
        return ["<register is not a JSON list of entries>"]
    bad = []
    for i, e in enumerate(entries):
        if not isinstance(e, dict):
            bad.append(f"#{i}")
            continue
        eid = str(e.get("id", f"#{i}"))
        reviews = e.get("reviews")
        marks = [reviews.get(r) for r in roster] if isinstance(reviews, dict) else [None] * len(roster)
        disposition = e.get("disposition")
        severity = str(e.get("severity", "")).strip().lower()
        blocking = e.get("blocking") is True or severity in BLOCKING_SEVERITIES
        marks = _rule_marks(marks, severity, blocking, e, prose_fix, roster)
        if severity not in SEVERITIES:
            bad.append(eid)  # missing or unknown: malformed, never "not blocking"
        elif disposition not in DISPOSITIONS:
            bad.append(eid)  # missing or unknown: a malformed register, not a pass
        elif disposition == "open":
            bad.append(eid)
        elif not marks_ok(marks):
            bad.append(eid)
        elif blocking and disposition == "deferred":
            bad.append(eid)
        elif "closes_by" in e and not _closes_by_ok(e, closes):
            bad.append(eid)
    return bad


def _substituted_roster(substitutes) -> tuple[dict | None, str | None]:
    """Apply `--substitute SLOT=REVIEWER` to the review roster. Returns the
    slot -> reviewer map, or an error naming what was wrong.

    A stand-in may only fill a slot that exists, each slot at most once, and
    never with a reviewer who already holds the other slot: that would sign a
    register with ONE reviewer's marks twice, which is exactly the
    single-perspective review the two-reviewer rule exists to prevent."""
    slots = {r: r for r in mergeops.ROSTER}
    replaced = set()
    for spec in substitutes or ():
        slot, sep, reviewer = spec.partition("=")
        slot, reviewer = slot.strip(), reviewer.strip()
        if not sep or not slot or not reviewer:
            return None, f"malformed --substitute {spec!r}: expected SLOT=REVIEWER"
        if slot not in slots:
            return None, f"unknown review slot {slot!r}: the roster is {list(mergeops.ROSTER)}"
        if slot in replaced:
            return None, f"slot {slot!r} substituted twice"
        replaced.add(slot)
        slots[slot] = reviewer
    if len(set(slots.values())) != len(slots):
        return None, f"a reviewer may fill only one slot: {slots}"
    return slots, None


_FULL_SHA = re.compile(r"^[0-9a-f]{40}$")


def cmd_attest(args, ctx, gh, git):
    # merge-gate compares these with `!=` against GitHub's full head SHA and
    # `rev-parse origin/master`, so an abbreviated SHA stored here would later
    # read as head-moved / base-moved (#53). Refuse rather than store it.
    short = {k: v for k, v in (("B", args.B), ("H", args.H), ("final_head", args.final_head))
             if not _FULL_SHA.match(v)}
    if short:
        return _emit({"error": "sha-not-full", "values": short}, 1)
    # Fail closed on an absent claim: skipping the cross-check turned the
    # issue-revision pin into a comparison of a caller-supplied hash with
    # itself, which is a guard that silently degrades to a no-op.
    claim = read_json(ctx.run_dir / "claim.json")
    if claim is None:
        return _emit({"error": "no claim.json for this run"}, 1)
    if claim.get("body_hash") != args.body_hash:
        return _emit({"error": "body-hash mismatch with claim"}, 1)
    # "All gates green" and "the register converged" are the two merge
    # preconditions the conductor used to simply assert. They are checked here,
    # before the PR exists, so a refusal costs nothing to recover from.
    # TLS-63 review r2 (sol): `--docs-only` waives the CDO gate, so it is checked
    # against the diff, as merge-gate decides it (B..final_head), not taken on
    # the caller's word. A diff it cannot read is no docs-only diff.
    if args.docs_only:
        try:
            really = _docs_only(git, args.B, args.final_head)
        except Exception:  # noqa: BLE001
            really = False
        if not really:
            return _emit({"error": "docs-only-claim-false",
                          "detail": "--docs-only, but B..final_head changes more than docs"}, 1)
    bad_gates = _gate_failures(json.loads(args.gates), args.docs_only)
    if bad_gates:
        return _emit({"error": "gates-not-green", "gates": bad_gates}, 1)
    # TLS-63: the claimed exit codes are the caller's word; each required gate's
    # LATEST record must also be evidence for H (`identity.record_refusals`).
    unrecorded = _gate_unrecorded(ctx, git, args.H, args.docs_only, json.loads(args.gates))
    if unrecorded:
        return _emit({"error": "gates-not-recorded", "gates": unrecorded}, 1)
    # The attestation is posted verbatim as a PR comment on a public repo, so
    # the register is named RELATIVE to the worktree the claim recorded -- an
    # absolute path would publish this machine's drive letter and layout, and
    # the sanitizer would not catch it (it is neither a CDO_WS nor an
    # .alpackages path). A register the worktree does not contain cannot be
    # named that way, and is not the issue's own register either.
    register = Path(args.register).resolve()
    worktree = claim.get("worktree")
    if not worktree:
        return _emit({"error": "claim has no worktree"}, 1)
    try:
        rel = register.relative_to(Path(worktree).resolve())
    except ValueError:
        return _emit({"error": "register-outside-worktree", "register": str(register)}, 1)
    reviewers, problem = _substituted_roster(args.substitute)
    if problem:
        return _emit({"error": "bad-substitute", "detail": problem}, 1)
    entries = read_json(register)
    gates = json.loads(args.gates)
    bad_entries = _register_failures(entries, tuple(reviewers.values()), closes=_attest_closes(gates),
                                     prose_fix=_prose_fix_checker(git, args.issue, args.final_head, args.B))
    if bad_entries:
        return _emit({"error": "register-not-converged", "entries": bad_entries,
                      "reviewers": reviewers}, 1)
    closed_by = {str(e.get("id")): e["closes_by"] for e in entries if "closes_by" in e}
    att = mergeops.Attestation(issue=args.issue, B=args.B, H=args.H, final_head=args.final_head,
                               register_hash=mergeops.register_hash(register),
                               gates=gates, body_hash=args.body_hash,
                               register_path=rel.as_posix(), reviewers=reviewers, closed_by=closed_by)
    return _emit({"path": str(mergeops.write_attestation(ctx, att))})


def cmd_body_hash(args, ctx, gh, git):
    return _emit({"body_hash": mergeops.body_hash(gh.issue(args.issue).body)})


def _attested_register(ctx: Ctx, att: mergeops.Attestation) -> Path | None:
    """The attested findings register as a real path: the attestation stores it
    relative to the worktree, and this run's `claim.json` is what names that
    worktree. None when the claim (or its worktree) is gone."""
    claim = read_json(ctx.run_dir / "claim.json") or {}
    worktree = claim.get("worktree")
    return Path(worktree) / att.register_path if worktree else None


_WORKFLOW_NAME = re.compile(r"^name:\s*(.+)$", re.MULTILINE)


def _ci_workflow_name(ctx: Ctx) -> str | None:
    """The `name:` of `.github/workflows/ci.yml` -- the workflow whose checks must
    be present on the PR. Absent file or absent name means the gate cannot know
    what to require, which is a refusal rather than a pass."""
    try:
        text = (ctx.paths.root / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
    except OSError:
        return None
    m = _WORKFLOW_NAME.search(text)
    return m.group(1).strip().strip("'\"") or None if m else None


def _gate_reasons(ctx, gh, git, pr: int):
    att = mergeops.read_attestation(ctx)
    pr_info = gh.pr_view(pr, "headRefOid,statusCheckRollup,isDraft")
    reasons = mergeops.merge_gate(git, att, pr_info["headRefOid"], gh.issue(att.issue).body)
    if pr_info.get("isDraft"):
        reasons.append("pr-draft")
    if att.register_path:
        # The register was checked for convergence at attest time; re-hash the
        # same file here so an entry edited in the window between the two --
        # a `deferred` quietly flipped to `fixed` -- cannot ride into the merge.
        # The attestation names it relative to the worktree, so the claim is
        # what turns it back into a file; without the claim there is nothing to
        # verify against, which is a refusal rather than a pass.
        registered = _attested_register(ctx, att)
        if registered is None:
            reasons.append("register-unresolvable")
        else:
            try:
                if mergeops.register_hash(registered) != att.register_hash:
                    reasons.append("register-changed")
                else:
                    # P2: a `closes_by: ci-wait` entry closes only on a green
                    # `ci-wait` record for the attested final head.
                    unmet = _ci_wait_unmet(ctx, read_json(registered), att.final_head, pr)
                    if unmet:
                        reasons.append("closes-by-unmet:" + ",".join(unmet))
            except OSError:
                reasons.append("register-changed")
    workflow = _ci_workflow_name(ctx)
    if workflow is None:
        reasons.append("ci-workflow-unknown")
        return att, reasons, False, None
    green = mergeops.ci_green(pr_info.get("statusCheckRollup", []), workflow)
    waived = None if green else _ci_waiver(ctx, git, att)
    if not green and waived is None:
        reasons.append("ci-not-green")
    return att, reasons, green, waived


def _ci_waiver(ctx: Ctx, git: Git, att: mergeops.Attestation) -> str | None:
    """The operator's `ci_waiver_until` when it may stand in for GitHub CI, else
    None. It may only while it has not expired (by `ctx.now`, so AGENTFLOW_NOW
    holds) AND the attestation records every gate `attest` requires at exit 0:
    the attested local gates are the evidence, so without them nothing is
    waived. A `closes_by: ci-wait` entry is unaffected (`_ci_wait_unmet`)."""
    until = config(ctx)["ci_waiver_until"]
    deadline = ci_waiver_deadline(until)
    if deadline is None or ctx.now() >= deadline:
        return None
    if _gate_failures(att.gates, _docs_only(git, att.B, att.final_head)):
        return None
    return until


def cmd_merge_gate(args, ctx, gh, git):
    _, reasons, green, waived = _gate_reasons(ctx, gh, git, args.pr)
    # Read-only. Another session's merge not yet verified (`busy`), or one
    # whose run died (`orphaned`, until a `recover`): the base is about to
    # move, so a rebase now would be spent for nothing.
    _, lane = lock.lane_state(ctx)
    if lane in lock.LANE_REFUSED:
        reasons.append(f"merge-lane-{lane}")
    return _emit({"reasons": reasons, "ci_green": green, "ci_waived": waived is not None,
                  "ci_waived_until": waived}, 0 if not reasons else 1)


def cmd_merge(args, ctx, gh, git):
    lock.require_not_halted(ctx)
    # Fenced: with several leases, a run that lost its own must not merge.
    lk = lock.check_fence(ctx)
    # THE MERGE LANE, taken BEFORE the gate re-check and held through
    # `post-merge`: two runs that both passed `merge-gate` on base B0 can no
    # longer both merge (`--match-head-commit` pins the head, not the base),
    # and no second merge lands while the first is unverified.
    try:
        lock.take_lane(ctx, lk.issue, args.pr)
    except lock.LockHeld as e:
        raise Fail({"error": e.code, "detail": str(e)})
    att, reasons, _, waived = _gate_reasons(ctx, gh, git, args.pr)
    if reasons:
        lock.release_lane(ctx)
        return _emit({"reasons": reasons}, 1)
    try:
        if waived:
            # Said in public BEFORE the merge, so no merge lands on a waiver
            # silently; a comment that fails releases the lane, nothing merged.
            gh.pr_comment(args.pr, f"agentflow run `{ctx.run_id}`: GitHub CI was **waived** for this "
                                   f"merge (operator `ci_waiver_until` = {waived}). The evidence is the "
                                   f"attested local gates: {json.dumps(att.gates, sort_keys=True)}.")
        sha = mergeops.merge(ctx, gh, args.pr, att, reasons)
    except mergeops.MergeShaUnavailable:
        raise          # GitHub merged: the lane stays for the post-merge/recovery
    except Exception:
        lock.release_lane(ctx)
        raise
    lock.take_lane(ctx, lk.issue, args.pr, sha)
    # The provenance record `post-merge` now demands. `issue` comes from the
    # ATTESTATION, not from argv: the attestation is what bound this merge to
    # an issue, and `merge` has no `--issue` of its own to be wrong about.
    mergeops.write_merge_record(ctx, mergeops.MergeRecord(
        issue=att.issue, pr=args.pr, merge_sha=sha, run_id=ctx.run_id, source="merge",
        ci_waived_until=waived or ""))
    return _emit({"merge_sha": sha, "ci_waived": waived is not None, "ci_waived_until": waived})


def cmd_post_merge(args, ctx, gh, git):
    ctx.write_guard("post-merge")
    lock.check_fence(ctx)
    # Provenance, before the first git call. CLAUDE.md licenses exactly one
    # automatic write to `master`: "the validated revert of a commit the flow
    # itself merged". `--issue`/`--merge-sha` are argv, and the fence above
    # only proves the LOCK names this run -- not that this run merged that
    # SHA. Together they let a malformed invocation aim the revert path at ANY
    # commit, a human's sitting at the tip included; one red gate is then
    # enough to revert it and push. On 2026-09-14 that path was entered on a
    # commit whose every real gate had passed, and only the unrelated
    # master-not-ff guard (recovery.py:66) stopped the push.
    #
    # This run's own `merge` recorded what it merged, and the stale-run
    # recovery records the merge GitHub performed on the stale run's behalf.
    # Nothing else may aim this command. Refusing HERE, rather than after the
    # gates, leaves `master` and the shared checkout untouched.
    #
    # Deliberately NOT a HALT: a refusal lets the lock go stale, and the next
    # tick's `recover` then adopts the merged PR, mints a trusted record from
    # GitHub's own answer, and re-runs this check properly. HALT would close
    # that self-heal and demand a human for what the flow can finish itself.
    rec = mergeops.read_merge_record(ctx)
    if rec is None:
        raise Fail({"error": "no merge record for this run",
                    "requested": {"issue": args.issue, "merge_sha": args.merge_sha,
                                  "run_id": ctx.run_id}})
    if rec.run_id != ctx.run_id or rec.issue != args.issue or rec.merge_sha != args.merge_sha:
        raise Fail({"error": "post-merge does not match this run's merge",
                    "recorded": {"issue": rec.issue, "merge_sha": rec.merge_sha,
                                 "run_id": rec.run_id},
                    "requested": {"issue": args.issue, "merge_sha": args.merge_sha,
                                  "run_id": ctx.run_id}})
    # THE MERGE LANE, before any git call: this run's own `merge` took it, a
    # recovery follow-through got it by `handover`, and a FREE lane is taken
    # (a merge made before the lane existed still verifies). Another live
    # run holding it means a second verification on one master: refused, no
    # HALT, no incident (as the refusals above). Released only on a clean
    # verdict below; on every stop it stays, with HALT set.
    try:
        lock.take_lane(ctx, rec.issue, rec.pr, rec.merge_sha)
    except lock.LockHeld as e:
        raise Fail({"error": e.code, "detail": str(e)})
    git.checkout("master")
    git.fetch()
    if not git.ff("origin/master"):
        raise Fail({"error": "master does not fast-forward to origin/master"})
    # REACHABILITY, after the fetch and before anything is written. Provenance
    # above proves only that SOME merge record in this run dir names this SHA;
    # it does not prove the commit is on `master` at all. `cmd_recover` mints
    # such a record from GitHub's answer about a merged PR, so a record can be
    # earned by a commit that has since been reverted off master, or -- before
    # `recover_stale` was scoped to the stale lock's own attempt -- by a
    # previous attempt's long-merged one.
    #
    # Gating a commit that is not on `master` is not a verification of
    # anything: a red gate there would HALT, open a preflight-blocking
    # incident and comment on the issue about a tree the loop does not own,
    # and `post_merge_failure` would try to revert a commit master does not
    # carry.
    #
    # BOTH SIDES FULLY QUALIFIED, and `refs/remotes/origin/master` rather than
    # local `master`: `git rev-parse master` prefers `refs/tags/master` over
    # `refs/heads/master` when both exist (measured -- see
    # `recovery.post_merge_failure`), and the remote ref is the one the revert
    # push is checked against. `is_ancestor` is reflexive, so the normal case
    # (this merge IS the tip) passes, and a master that advanced since still
    # passes. `Git.is_ancestor` runs through `ok()`, so an unknown or
    # unfetched SHA is False -- fail-closed.
    #
    # BEFORE `open_incident` below: a refused SHA must not leave a record that
    # then blocks preflight.
    if not git.is_ancestor(args.merge_sha, "refs/remotes/origin/master"):
        raise Fail({"error": "merge sha is not on origin/master", "merge_sha": args.merge_sha})
    # A gate that cannot start is not a verdict. On #107 `CDO_WS` was unset, so
    # `cdo-gate` stopped at its usage error (exit 2), that read as a red gate,
    # and a green merge was reverted (the revert failed the same way). Refuse
    # here, before the obligation is opened, like the reachability check above.
    if not _docs_only(git, f"{args.merge_sha}~1", args.merge_sha) and not _cdo_ws_ok():
        raise Fail({"error": "cdo-ws-unset: set cdo_ws in .agent/config.json or export CDO_WS"})
    # The obligation is opened BEFORE the gates, not only when one fails, and
    # that closes a real hole. Any exception inside the gate block below is
    # stashed into `original_exc` and re-raised at the tail -- no HALT, no
    # incident -- while the `finally` restores `master` and leaves the tree
    # clean, so the NEXT tick's preflight passes over a merge nothing ever
    # verified. With the record open from here, that crash leaves an
    # `incident:<sha12>` row instead.
    #
    # KNOWN LIMIT: the `restore_failed` path resolves the incident before the
    # restore is attempted -- `mark_verified` cannot see a failure that has
    # not happened yet. Preflight's own `not-on-master` / `tree-dirty` rows
    # are what catch a checkout left detached or dirty.
    #
    # Opened as `verifying`, NOT as a terminal obligation. A record in that
    # state is shown by `preflight`/`status` and fails neither: a post-merge
    # killed mid-gates -- the longest window in the tick -- must still be
    # recoverable by `recover` with no operator action. A terminal row here
    # would make preflight refuse in front of the very recovery that
    # discharges it, and the operator's only exit would be to record on the
    # durable audit trail that a merge nothing verified is closed, purely to
    # be allowed to go verify it.
    incidents.open_incident(ctx, merge_sha=args.merge_sha, issue=args.issue, gate_red=False,
                            reason="post-merge verification has not completed", verifying=True)
    # THE IDENTITY PATH (spec 2026-10-18-gate-speedups). When the merge is
    # provably the tree the gates passed, built in the same environment, the
    # rebuild proves nothing new: close the obligation on that evidence.
    # Anything here raising refuses too: the gates run.
    try:
        pm_docs_only = _docs_only(git, f"{args.merge_sha}~1", args.merge_sha)
        commands = {n: c for n, c, _ in gates() + ([] if pm_docs_only else [cdo_gate()])}
        refused = (["forced-full"] if args.full else
                   identity.identity_refusals(ctx, git, args.issue, args.merge_sha, commands, pm_docs_only))
    except Exception as e:  # noqa: BLE001 -- fail closed: run the gates
        refused = [f"error:identity:{type(e).__name__}"]
    if not refused:
        att = mergeops.read_attestation(ctx)
        tree = git.rev(f"{args.merge_sha}^{{tree}}")
        incidents.mark_verified(ctx, args.merge_sha, ctx.run_id,
                                note=f"verified by identity: tree {tree} == attested final_head "
                                     f"{att.final_head}; gates on H {att.H}")
        lock.release_lane(ctx)
        return _emit({"ok": True, "gates": dict(att.gates), "timeouts": [], "revert": None, "halt": None,
                      "verify_worktree_removed": True, "verified_by": "identity", "identity_refused": []})
    results: dict = {}
    timeouts: list[str] = []
    # ⟨TLS-190⟩ Gates whose first run was VOID (each re-run once).
    voided: list[str] = []
    verify_wt = worktrees.verify_path(ctx.paths.root)
    verify_token = None        # this attempt's reservation; teardown needs it (TLS-122 sol r14)
    ok, revert, halt, restore_failed, original_exc = True, None, None, None, None
    tree_anomaly: list[str] = []
    tree_anomaly_total = 0
    removed = True
    # Set ONLY inside the `state.semantic` branch below. Never derived from
    # `halt is not None`: the gate-timed-out stop sets `halt` too and must
    # keep tearing its tree down.
    retain_verify_wt = False
    try:
        # The shared root stays on `master` for the whole command. The commit
        # under test is materialised in a DISPOSABLE worktree instead, so a
        # gate's leavings can never reach the run that decides a revert push,
        # and a modification sitting in the developer's own checkout is never
        # mistaken for something a gate did. The docs-only probe reads refs
        # only, so it never needed a checkout either. If anything below raises,
        # the `finally` must still run to restore `master` (Important 2).
        gate_list = gates()
        if not _docs_only(git, f"{args.merge_sha}~1", args.merge_sha):
            gate_list.append(cdo_gate())

        def rerun_all(work: Path) -> bool:
            """Validate the revert IN THE TREE THE CALLER BUILT IT IN. This
            closure never chooses the tree, so it cannot re-run in a
            contaminated one."""
            def green(gname, gcmd, gminutes) -> bool:
                # Under HALT by construction (post_merge_failure set it), so
                # the queue must not abort on it. A gate that never got the
                # semaphore validated nothing: the revert is not pushed.
                try:
                    return _run_gate(ctx, gname, gcmd, gminutes, work, halt_aborts=False,
                                     cargo_target_dir=_verify_target_dir(ctx)).exit_code == 0
                except GateQueued:
                    return False

            good = True
            for gname, gcmd, gminutes in gate_list:
                if not green(gname + "-on-revert", gcmd, gminutes):
                    good = False
            rerun_cmd = [resolve_bash(), "scripts/ci-steps", "test"]
            if not green("ci-steps-test-on-revert", rerun_cmd, 45):
                good = False
            return good

        failed = killed = void_halt = None
        try:
            # INSIDE the teardown `try`, not above it. `worktrees.create` can
            # raise after `git worktree add` has already checked a directory
            # out, and with the call sitting outside this block nothing
            # removed it while `removed` kept the initialiser it was never
            # reassigned from. `create` now tears down after its own
            # postcondition failure as well, so this is the second of two
            # independent guarantees rather than the only one -- but the
            # teardown block should cover the thing it tears down, and the
            # sibling call site in `recovery.post_merge_failure` has always
            # been arranged this way.
            try:
                verify_token = worktrees.create(ctx, git, verify_wt, args.merge_sha)
            except GitError as e:
                raise Fail({"error": f"verify-worktree-failed: {e}"})
            for name, cmd, minutes in gate_list:
                try:
                    # `halt_aborts=False`: post-merge runs under HALT, so its
                    # queue must too.
                    r = _run_gate(ctx, name, cmd, minutes, verify_wt, halt_aborts=False,
                                  cargo_target_dir=_verify_target_dir(ctx))
                except GateQueued:
                    # Never got the gate semaphore: COULD NOT VERIFY, the
                    # same HALT-only route as a gate killed at its timeout,
                    # never the revert. No exit code exists to record.
                    timeouts.append(name)
                    killed = name
                    break
                if gate_void(name, r):
                    # ⟨TLS-190⟩ VOID: a host suspend overlapped the gate, which
                    # so proved nothing. Re-run it ONCE, same tree, same check
                    # (orchestrator's decision; the owner may overrule). A pass
                    # continues (the VOID is logged, never scored). VOID again,
                    # or a real FAIL on the re-run, HALTs and never reverts:
                    # the first run proved nothing, and a revert after a
                    # suspend touched this very gate keeps the owner in the loop
                    # (a departure from revert-on-FAIL, flagged in the design).
                    voided.append(name)
                    try:
                        r = _run_gate(ctx, name, cmd, minutes, verify_wt, halt_aborts=False,
                                      cargo_target_dir=_verify_target_dir(ctx))
                    except GateQueued:
                        timeouts.append(name)
                        killed = name
                        break
                    if r.exit_code != 0 and not r.timed_out:
                        results[name] = r.exit_code
                        void_halt = (f"{name}: VOID, then VOID again on its one re-run"
                                     if gate_void(name, r) else
                                     f"{name}: VOID, then exit {r.exit_code} on its one re-run")
                        break
                results[name] = r.exit_code
                if r.timed_out:
                    # A gate the SUPERVISOR killed is not a gate that said no.
                    # `supervise.run` folds a kill into `exit_code or 124`, so
                    # reading the exit code alone makes a clock running out
                    # indistinguishable from a verdict -- at the one decision
                    # point where that distinction IS the rule. Carried, and
                    # routed to the HALT-only path below: COULD NOT VERIFY is
                    # never PROVEN BAD. (Materially reachable, not theoretical:
                    # verification runs in a worktree cargo has never built at,
                    # so a cold `ci-steps all` crossing 45 minutes is a normal
                    # outcome, not an exotic one.)
                    timeouts.append(name)
                    killed = name
                    break
                if r.exit_code != 0:
                    failed = name
                    break
            else:
                # The probe asks the tree the gates ACTUALLY RAN IN. A probe of
                # a tree no gate ran in is not a measurement of the gates, and
                # reading the developer's checkout as if it were the gates'
                # output is what sent a fully-green merge into the revert path
                # on 2026-09-14. Untracked artifacts the gates' OWN run just
                # created (logs under .agent/runs, __pycache__, ...) are still
                # not dirt -- `tree_state` cannot see them at all.
                state = Git(verify_wt, run=git.run).tree_state()
                if state.status_only:
                    # Content identical to the commit, porcelain says modified:
                    # a checkout that disagrees with .gitattributes, not a
                    # change. Recorded, never a verdict -- this branch must not
                    # touch `ok`, `revert`, `halt` or `results`.
                    tree_anomaly = state.status_lines[:MAX_ANOMALY_LISTED]
                    tree_anomaly_total = len(state.status_lines)
                    recovery.notify(ctx, "tree-anomaly",
                                    f"#{args.issue}: {len(state.status_lines)} path(s) report dirty with "
                                    f"content identical to {args.merge_sha[:12]}; check .gitattributes. "
                                    f"Not a regression.")
                if state.semantic:
                    # A modified tracked file is evidence about the WORKING
                    # TREE, not about the merged commit, so it HALTS and is
                    # never auto-reverted. Automatic revert requires a gate to
                    # have actually said no -- which is why `results` holds
                    # gate exit codes and NOTHING else.
                    # UNTRUNCATED. `post_merge_unverified` reports `len(dirty)`
                    # in the HALT reason, the notification, the issue comment
                    # and `dirty_total`, and it does the one truncation itself
                    # at `MAX_DIRTY_LISTED`. Cutting the list here made all
                    # four of those numbers describe the cut, not the tree: a
                    # 200-file dirty tree was announced to a human as 50 and
                    # the "and N more" tail understated by 150.
                    #
                    # RETAINED, and the flag is set HERE -- inside the one
                    # branch where the dirt exists -- rather than derived
                    # later from `halt is not None`. The gate-timed-out stop
                    # also sets `halt` and must keep destroying its tree: a
                    # killed gate leaves a partial build, not evidence about a
                    # file. Set BEFORE the call, so a `gh` outage inside it
                    # cannot cost the evidence the HALT it already wrote
                    # points at.
                    retain_verify_wt = True
                    out = recovery.post_merge_unverified(ctx, gh, args.issue, args.merge_sha,
                                                         state.semantic_paths,
                                                         retained=str(verify_wt))
                    ok, halt = False, asdict(out)
                else:
                    # Every gate returned 0 AND the tree the gates ran in has
                    # no content-level modification. That, and only that, is
                    # what "this run verified the merge" means -- so it is the
                    # only automated close of the incident opened above.
                    incidents.mark_verified(ctx, args.merge_sha, ctx.run_id)
        finally:
            # Torn down BEFORE the revert path can build a second worktree, so
            # peak extra disk is one verification tree, never two.
            #
            # EXCEPT on `tree-dirty-after-gates`, the one stop where the tree
            # IS the evidence. This `finally` used to run unconditionally, so
            # the HALT was written and the dirt deleted microseconds later --
            # while the CHANGELOG, the spec (twice), this module's docstring
            # and the GitHub comment the operator actually reads all said the
            # dirt was left as found. The operator then ran `git status` in
            # the shared checkout, which no gate ran in and which is clean.
            # `removed` is reported honestly as False, and the retained path
            # rides out in `halt.retained_worktree`; `agentflow cleanup
            # --worktree <path>` removes it once a human has looked.
            #
            # BY DESIGN, the retained tree is NOT permanent.
            # `worktrees.verify_path` is ONE fixed path (see its docstring for
            # why), and `worktrees.create` moves a leftover verification tree
            # (a registered worktree, as this one is) aside and deletes it
            # before checking out -- so the NEXT post-merge, of any merge,
            # reclaims it and the evidence is gone. That can only follow an
            # operator clearing HALT, i.e. someone who has been told the tree
            # is there. (An occupant git has not registered is refused
            # instead, never deleted: TLS-122 sol r12.)
            removed = False if retain_verify_wt else worktrees.remove(ctx, git, verify_wt, verify_token)
        if killed is not None:
            # HALT, never revert: the same routing a dirty tree gets, and for
            # the same reason. Automatic revert requires a gate to have
            # actually said no.
            out = recovery.post_merge_unverified(ctx, gh, args.issue, args.merge_sha, [],
                                                 code=recovery.GATE_TIMED_OUT, detail=killed)
            ok, halt = False, asdict(out)
        elif void_halt is not None:
            # ⟨TLS-190⟩ COULD NOT VERIFY, never PROVEN BAD: HALT, no revert.
            out = recovery.post_merge_unverified(ctx, gh, args.issue, args.merge_sha, [],
                                                 code=recovery.GATE_VOID, detail=void_halt)
            ok, halt = False, asdict(out)
        elif failed is not None:
            out = recovery.post_merge_failure(ctx, git, gh, args.issue, args.merge_sha, rerun_all)
            ok, revert = False, asdict(out)
    except AssertionError:
        raise  # a test double's invariant violation must never become a JSON payload
    except Exception as e:
        ok, original_exc = False, e
    finally:
        # A failed restore must not raise and discard the verdict computed
        # above -- it becomes a field on the emitted JSON either way, even
        # when the try block itself already raised. A no-op on the happy path
        # now that the root is never detached, but it keeps the postcondition
        # ("post-merge leaves the shared checkout on master") enforced.
        try:
            git.checkout("master")
        except Exception as e:
            restore_failed = str(e)
    # `timeouts` is a SEPARATE key rather than a flag folded into `gates`
    # because `gates` is a name -> exit-code map every existing consumer reads
    # that way, and 124 is an exit code like any other. The list names every
    # gate the supervisor killed, so the JSON a human reads can tell "said no"
    # from "never finished" without knowing supervise.py's `code or 124`.
    payload = {"ok": ok, "gates": results, "timeouts": timeouts, "revert": revert, "halt": halt,
               "verify_worktree_removed": removed, "verified_by": "gates", "identity_refused": refused}
    if voided:
        payload["voided"] = voided  # ⟨TLS-190⟩ first runs that were VOID (logged, never scored)
    if tree_anomaly:
        payload["tree_anomaly"] = tree_anomaly
        payload["tree_anomaly_total"] = tree_anomaly_total
    if restore_failed is not None:
        payload["restore_failed"] = restore_failed
        if original_exc is not None:
            raise Fail(payload, 1)
        return _emit(payload, 1)
    if original_exc is not None:
        raise original_exc
    if ok:
        # Verified, and the checkout is back on master: the next merge may
        # land. Every other exit keeps the lane (HALT is set; `merge`
        # refuses under HALT anyway) until `finish` or `recover`.
        lock.release_lane(ctx)
    return _emit(payload, 0 if ok else 1)


def _scan_or_fail(text: str) -> None:
    """Refuse any text that would leave this machine carrying a customer path,
    a dependency-package path, or a token. Raises rather than returning, so no
    caller can file/comment first and inspect the verdict afterwards."""
    violations = sanitize.scan(text, os.environ.get("CDO_WS"))
    if violations:
        raise Fail({"error": "sanitize-failed", "violations": [asdict(v) for v in violations]})


def cmd_file_discoveries(args, ctx, gh, git):
    lock.require_not_halted(ctx)  # issue filing is refused under HALT
    # The whole file is scanned before it is parsed: every field in it is
    # published verbatim to a public repository, and a violation anywhere means
    # the conductor's own rule failed, so none of it is trustworthy. ONE read,
    # so the scanned bytes are provably the parsed bytes rather than only
    # probably. `file_all` scans each rendered body again -- that is the guard
    # that survives a future caller who does not come through this subcommand.
    text = Path(args.file).read_text(encoding="utf-8")
    _scan_or_fail(text)
    ds = [discoveries.Discovery(**d) for d in json.loads(text)]
    return _emit({"filed": discoveries.file_all(ctx, gh, ds, args.session)})


def _guard_external_write(ctx: Ctx, what: str) -> None:
    """The three guards every outward-facing write shares: refuse under
    --dry-run, refuse under HALT, and refuse unless the lock names THIS run.
    The fence here is the strict one -- a PR, a PR comment and a branch push
    are all new work, never terminal bookkeeping, so an absent lock is a
    refusal, not the lenient `run`/`cleanup` case."""
    ctx.write_guard(what)
    lock.require_not_halted(ctx)
    lock.check_fence(ctx)


def _body_or_fail(path: str) -> str:
    body = Path(path).read_text(encoding="utf-8")
    _scan_or_fail(body)
    return body


def _validate_branch_name(git: Git, name: str) -> None:
    """`--branch`/`--head` must be a PLAIN branch name: not a refspec, not an
    option, not a fully-qualified ref. This is the guard that matters most in the
    package. A colon in a push argument means "push this local ref onto THAT
    remote ref", so a one-sided `git push origin feat:master` moves remote
    `master` -- and a name comparison never sees it, because `feat:master` is
    neither `master` nor resolves to it. `refs/` spellings are refused as well:
    the caller means a branch, and rejecting them keeps the two-sided refspec
    `push_branch` builds well-formed."""
    bad = (not name or name != name.strip() or any(c.isspace() for c in name)
           or ":" in name or name.startswith("-") or name.startswith("refs/") or name == "HEAD")
    if bad or not git.ok("check-ref-format", "--branch", name):
        raise Fail({"error": "not a plain branch name", "branch": name})


def cmd_pr_create(args, ctx, gh, git):
    _guard_external_write(ctx, "create PR")
    body = _body_or_fail(args.body_file)
    head = args.head.strip()
    if ":" in head:
        # The cross-repo spelling, `owner:branch`. Only the branch half names a
        # ref; GitHub owns the rest, so validate that half and no more.
        _, _, branch = head.partition(":")
        if branch.removeprefix("refs/heads/") == "master":
            raise Fail({"error": "refusing to open a PR from master"})
    else:
        if head.removeprefix("refs/heads/") == "master":
            raise Fail({"error": "refusing to open a PR from master"})
        _validate_branch_name(git, head)
    return _emit({"pr": gh.create_pr(args.title, body, head, args.base, draft=args.draft)})


def cmd_pr_ready(args, ctx, gh, git):
    """Mark a draft PR ready for review. `/issue` opens the PR as a draft right
    after the first green task gate so CI runs during the final panel; GitHub
    refuses to merge a draft, and `merge-gate` names it (`pr-draft`). The final
    body (the sanitized ledger, and the closing-keyword decision) only exists at
    step 13, so `--body-file` replaces the draft's body first, scanned exactly as
    `pr-create` scans its own."""
    _guard_external_write(ctx, "mark PR ready")
    if args.body_file:
        gh.pr_edit_body(args.pr, _body_or_fail(args.body_file))
    gh.pr_ready(args.pr)
    return _emit({"ready": args.pr})


def cmd_pr_comment(args, ctx, gh, git):
    _guard_external_write(ctx, "comment on PR")
    gh.pr_comment(args.pr, _body_or_fail(args.body_file))
    return _emit({"commented": args.pr})


def cmd_push_branch(args, ctx, gh, git):
    _guard_external_write(ctx, "push branch")
    # A push from a worktree still updates the shared refs: same mutex.
    g = Git(args.cwd, mutex=git.mutex) if args.cwd else git
    name = args.branch
    # Shape first, identity second: anything that is not a plain branch name is
    # refused before `master` is even considered, because a refspec argument can
    # reach `master` without ever containing a string that compares equal to it.
    _validate_branch_name(g, name)
    resolved = g.out("rev-parse", "--abbrev-ref", name) if g.ok("rev-parse", "--verify", f"refs/heads/{name}") else name
    # Casefolded: on a case-insensitive filesystem `refs/heads/Master` resolves
    # to the local `master` ref, so a case-sensitive comparison let `Master`
    # through to `git push` and left the refusal to the remote's own ref
    # collision. Against a case-sensitive remote that instead creates a stray
    # branch carrying master's commits.
    if "master" in (name.lower(), resolved.lower()):
        raise Fail({"error": "refusing to push master"})
    # Read the head BEFORE the push. Reading it after meant a failure on this
    # line reported a push that HAD happened as a refusal -- the same
    # false-verdict shape the `mergeCommit` guard exists to prevent.
    head = g.rev(f"refs/heads/{name}")
    if not g.push_branch(name, args.force_with_lease):
        raise Fail({"error": f"push of {name} was rejected"})
    return _emit({"pushed": name, "head": head})


CI_WORKFLOW_FILE = "ci.yml"


def cmd_ci_rerun(args, ctx, gh, git):
    """Rerun the latest `ci.yml` run on the PR's head, without a new head.

    A flake (a red test the diff cannot reach) used to cost a `ci_fix`: the
    only way to run CI again was an evidence commit, a re-attest and a full
    CI run (#111: 45 min, then blocked on the same flake). The head and the
    attestation stay as they are; `merge-gate` reads the check rollup, which
    GitHub updates in place on a rerun. Guarded like `push-branch` (dry-run,
    HALT, fence). Fails CLOSED on anything but a completed run that concluded
    `failure` (rerun only the failed jobs) or `success` (an acceptance that
    asks for repeat runs: rerun all of it).

    ONE flake rerun per head, in code: a red run is refused
    (`rerun-already-used`) when this run's `gate-runs.jsonl` already holds a
    `ci-rerun` of a red run on the same head. A prior record whose
    `failed_only` is not literally `false` counts as one (fail closed). Green
    reruns stay allowed (an acceptance's repeat runs) and every record carries
    the head's running `count`."""
    _guard_external_write(ctx, "rerun CI")
    head = gh.pr_view(args.pr, "headRefOid").get("headRefOid")
    if not isinstance(head, str) or not _FULL_SHA.match(head):
        raise Fail({"error": "pr-head-unknown", "pr": args.pr})
    latest = gh.latest_run(CI_WORKFLOW_FILE, head)
    if not isinstance(latest, dict) or latest.get("headSha") != head:
        raise Fail({"error": "ci-run-not-found", "head": head})
    status, conclusion = latest.get("status"), latest.get("conclusion")
    if status != "completed":
        raise Fail({"error": "ci-run-not-complete", "status": status})
    if conclusion not in ("failure", "success"):
        raise Fail({"error": "ci-run-conclusion-unknown", "conclusion": conclusion})
    failed_only = conclusion == "failure"
    prior = [r for r in identity.all_records(ctx) if r["name"] == "ci-rerun" and r.get("head") == head]
    if failed_only and any(r.get("failed_only") is not False for r in prior):
        raise Fail({"error": "rerun-already-used", "head": head})
    gh.rerun(latest["databaseId"], failed_only)
    rec = identity.append_record(ctx, {
        "name": "ci-rerun", "pr": args.pr, "head": head, "ci_run_id": latest["databaseId"],
        "attempt": latest.get("attempt"), "conclusion": conclusion, "failed_only": failed_only,
        "count": len(prior) + 1, "at": ctx.now()})
    return _emit({"rerun": rec})


def _refuse_unclaimed_cleanup(ctx, args) -> None:
    """`--worktree` and `--branch` must name what THIS RUN CLAIMED.

    The same "a record this run wrote, not argv" discipline `cmd_post_merge`
    applies to `--issue`/`--merge-sha`, on the one other command whose action
    is `shutil.rmtree` plus `git branch -D`. Both values are already on disk:
    `cmd_claim` writes them to `.agent/runs/<run_id>/claim.json` and
    `cmd_recover` writes the same two keys on the recovery follow-through.
    `orchestrate.md` step 11 (and step 1.3 for the follow-through) passes
    exactly those values back, so a disagreement means the conductor is
    holding two worktrees in one tick and handed over the wrong one.

    DELIBERATELY TOLERANT of an absent record, in two ways. No `run_id` at all
    and no `claim.json` both mean "this invocation is not a claimed run's
    step" -- an operator cleaning up by hand after a crash, which must keep
    working. That makes this a NARROWING of the claimed path, never a new way
    for cleanup to be unavailable. The ownership guard in
    `recovery._refuse_unowned_path` is what covers the unclaimed case.
    """
    if not ctx.run_id:
        return
    claim = read_json(ctx.paths.run_dir(ctx.run_id) / "claim.json")
    if not isinstance(claim, dict):
        return
    want_wt, want_branch = claim.get("worktree"), claim.get("branch")
    if want_wt and Path(want_wt).resolve() != Path(args.worktree).resolve():
        raise Fail({"error": "cleanup does not match this run's claim",
                    "recorded": {"worktree": want_wt, "branch": want_branch},
                    "requested": {"worktree": args.worktree, "branch": args.branch}})
    if want_branch and args.branch and want_branch != args.branch:
        raise Fail({"error": "cleanup does not match this run's claim",
                    "recorded": {"worktree": want_wt, "branch": want_branch},
                    "requested": {"worktree": args.worktree, "branch": args.branch}})


def cmd_cleanup(args, ctx, gh, git):
    # Fenced like `run`, not like `post-merge`: the documented flow runs
    # cleanup BEFORE finish -- finish releases the lock, and running cleanup
    # first, while this run still holds it, is what stops a foreign run from
    # claiming the issue mid-cleanup -- so only a lock naming ANOTHER run is
    # refused. An absent lock is still accepted: the recovery follow-through's
    # own `finish` call comes AFTER cleanup and releases it only then, and a
    # standalone invocation may never have held one at all.
    # A retained verification worktree is reached through a STALE foreign
    # lock by construction, so the fence below carves that case out.
    # `post-merge`'s `tree-dirty-after-gates` stop retains the tree and HALTs
    # WITHOUT releasing the lock; the operator who comes to remove it arrives
    # after the run is long dead, holding no run id of their own. Refusing a
    # stale foreign lock here therefore refuses the exact invocation the HALT
    # comment, the CHANGELOG and orchestrate.md all name as the exit -- a
    # directory the system retains and documents an exit for, that no
    # supported command can remove.
    #
    # A LIVE foreign lock still refuses everything: another run is acting on
    # this checkout, and its post-merge may own that very tree. Only
    # staleness opens the carve-out, and only for this one route, which
    # cannot touch a branch or a merge SHA. This mirrors `lock.require_operator`
    # and `cmd_preflight`, both of which fail on a LIVE lock and deliberately
    # let a stale one through.
    #
    # With several leases, the fence is per tree. An ISSUE worktree
    # (`al-sem-issue-<N>-a<k>`) is fenced by issue N's lease only: a sibling
    # holding another issue is no reason to keep this tree. A VERIFY
    # worktree is made only by the merge-lane holder's post-merge, so it is
    # refused only while ANOTHER run holds the lane with a LIVE lease; a
    # stale holder is the retained-evidence case above. A name that is
    # neither keeps the old rule: any foreign lease.
    name = Path(args.worktree).name
    is_verify = name.startswith(worktrees.VERIFY_PREFIX)
    m = re.match(rf"{re.escape(recovery.WORKTREE_PREFIX)}(\d+)-a", name)
    if is_verify:
        lane, state = lock.lane_state(ctx)
        if state == "busy":
            raise lock.FenceError(f"merge lane is held by live run {lane['run_id']}, context is {ctx.run_id}")
    else:
        blocking = [lk for lk in lock.all_locks(ctx) if lk.run_id != ctx.run_id
                    and (m is None or lk.issue == int(m.group(1)))]
        if blocking:
            raise lock.FenceError(f"lock is {blocking[0].run_id}, context is {ctx.run_id}")
    # THE EXIT FOR A RETAINED VERIFICATION WORKTREE. `post-merge`'s
    # `tree-dirty-after-gates` stop keeps the tree the gates ran in, because
    # on that stop the dirt IS the evidence -- and a directory with no
    # supported way to remove it is how an obligation nobody can discharge
    # gets created. It is DETACHED, so it has no branch and no merge SHA to
    # prove anything about; the two removers below end in `git branch -D` and
    # refuse this prefix outright (`recovery._refuse_unowned_path`). The
    # module that owns this prefix removes it, and its own `_guard` is the
    # ownership proof -- the same one standing behind every other `rm -rf` in
    # `worktrees`.
    if is_verify:
        ctx.write_guard("remove verification worktree")
        # `is not None`, not truthiness: `--branch ""` was GIVEN, and an
        # argument that was given and is wrong must be refused, not ignored.
        if args.branch is not None or args.merge_sha or args.spike:
            raise Fail({"error": "a verification worktree is detached: "
                                 "--branch, --merge-sha and --spike do not apply",
                        "worktree": args.worktree}, 2)
        # THE LOCATION CONJUNCT, the first of the checks below. This is the one
        # removal of the verification tree whose path comes from ARGV; every
        # other caller passes the path `worktrees.verify_path` built. The path
        # must sit in this checkout's parent, then be this ROOT's canonical
        # tree path (compared without resolving links, not a symlink), and
        # under `registry` the guarded step (`worktrees._take_owned_held`)
        # also requires this repository's worktree registration and a
        # reservation it may reclaim. `worktrees._guard` (the name prefix)
        # alone is close to nothing: `U:/Git` holds ~230 sibling directories,
        # nearly all of them git repositories.
        target = Path(args.worktree).resolve()
        if target.parent != ctx.paths.root.parent.resolve():
            raise Fail({"error": "refusing a verification worktree outside this "
                                 "checkout's parent directory",
                        "worktree": str(target),
                        "expected_parent": str(ctx.paths.root.parent.resolve())})
        # ONLY THE CANONICAL TREE, as given, never through a link (sol r10): the
        # path is compared WITHOUT resolving symlinks, and a symlink is refused,
        # so a link at the fixed path cannot steer the delete to another
        # verification-prefixed sibling, and no other sibling is removed here.
        canonical = worktrees.verify_path(ctx.paths.root)
        target = Path(os.path.abspath(args.worktree))
        if target != canonical:
            raise Fail({"error": "only the verification tree itself can be removed this way",
                        "worktree": str(target), "expected": str(canonical)})
        if target.is_symlink():
            raise Fail({"error": "refusing a symlink at the verification tree's path",
                        "worktree": str(target)})
        # The DECISION, under mutex `registry` (sol r4): between the unlocked
        # check above and the delete, the lane holder could beat or a new run
        # take the lane. Under `registry` neither can happen until the tree is
        # off its fixed path. Only the DETACH (one rename) happens under it; the
        # slow delete and
        # `git worktree prune` run after it is released (sol r5), so no other
        # run's beat waits on a recursive delete.
        with mutex(ctx, "registry"):
            lane, state = lock.lane_state_locked(ctx)
            if state == "busy":
                raise lock.FenceError(f"merge lane is held by live run {lane['run_id']}, "
                                      f"context is {ctx.run_id}")
            # OWNERSHIP from outside the tree (sol r11) and the move aside, in the
            # one guarded step every lifecycle operation on this path shares
            # (`worktrees._take_owned_held`, sol r12/r13): it also refuses a tree
            # another running invocation reserved. The contract: the
            # verification-tree path is reserved for agentflow, and a writer
            # outside its `registry` lock is outside the trust model.
            try:
                tomb = worktrees._take_owned_held(ctx, git, target)
            except worktrees.NotOurs as e:
                raise Fail({"error": f"refusing to remove the verification tree: {e}",
                            "worktree": str(target)})
            except OSError as e:
                raise Fail({"error": f"could not move {args.worktree} aside: {e}"})
        if tomb is not None and not worktrees.destroy(git, tomb):
            raise Fail({"error": f"could not remove {tomb} (moved aside from {args.worktree})"})
        # What an earlier cleanup that died between its rename and its delete
        # may have left: REPORTED, never deleted (sol r10). Nothing on disk
        # proves agentflow made it, so removing it is the operator's call.
        out = {"removed": args.worktree}
        left = worktrees.leftover_tombstones(canonical)
        if left:
            out["tombstones_left"] = left
            out["hint"] = ("not removed: agentflow cannot prove it made these; inspect each "
                           "and delete it by hand if it is a leftover verification tree")
        return _emit(out)
    # `is None` -- ABSENT, not empty. `--branch ""` was given and is wrong,
    # and `_validate_branch_name` below is the guard that says so ("not a
    # plain branch name"); turning it into a usage error here would retire
    # that arm of the shape check without any test noticing.
    if args.branch is None:
        raise Fail({"error": "--branch is required unless --worktree is a verification worktree"}, 2)
    # `--branch` was the ONE branch argument in the CLI that reached git
    # unvalidated, and both paths below end in `git branch -D`. Shape first,
    # identity second -- the same split `cmd_push_branch` makes, and for the
    # same reason: a refspec-shaped argument can reach `master` without ever
    # containing a string that compares equal to it, so a name comparison
    # alone is not a guard.
    _validate_branch_name(git, args.branch)
    resolved = (git.out("rev-parse", "--abbrev-ref", args.branch)
                if git.ok("rev-parse", "--verify", f"refs/heads/{args.branch}") else args.branch)
    # Casefolded: on a case-insensitive filesystem `refs/heads/Master`
    # resolves to the local `master` ref, so a case-sensitive comparison lets
    # `Master` through (see `cmd_push_branch`).
    if "master" in (args.branch.lower(), resolved.lower()):
        raise Fail({"error": "refusing to clean up master", "branch": args.branch})
    # AFTER the branch shape/identity refusals (so those keep failing for
    # their own reason) and BEFORE either remover, which is the first point
    # where an argument becomes a deletion.
    _refuse_unclaimed_cleanup(ctx, args)
    if args.spike:
        if args.merge_sha:
            raise Fail({"error": "--spike and --merge-sha are mutually exclusive"}, 2)
        recovery.remove_spike_worktree(ctx, git, Path(args.worktree), args.branch, ctx.paths.root.parent)
    else:
        if not args.merge_sha:
            raise Fail({"error": "--merge-sha is required unless --spike is set"}, 2)
        recovery.remove_worktree(ctx, git, Path(args.worktree), args.branch, ctx.paths.root.parent, args.merge_sha)
    return _emit({"removed": args.worktree})


def _reason(args) -> str | None:
    """`--reason` or the contents of `--reason-file`. A spike's `## Answer` is
    multi-line markdown: passing it as an argv argument is fragile through two
    shells and capped near 32 KB on Windows, so a file is the honest transport."""
    if getattr(args, "reason_file", None):
        return Path(args.reason_file).read_text(encoding="utf-8")
    return args.reason


def _handoff_record(args, ctx: Ctx, git: Git) -> dict:
    """#45: the record a `handoff` finish writes, or a `Fail` naming why this
    design may not be handed off. Every refusal happens before any label or
    comment and keeps the lock, so the conductor falls back to `--outcome
    blocked`. Read from the COMMIT, never the worktree: the next attempt
    restores exactly these bytes, so these are the bytes that must pass."""
    sha = args.handoff_ref or ""
    if not _FULL_SHA.match(sha):
        raise Fail({"error": "sha-not-full", "values": {"handoff_ref": sha}})
    # #141: the same declared stand-ins `attest` accepts, judged by the same
    # validation. Without it a register marked by stand-ins could never be
    # handed off, because the named roster's slots were empty on every entry.
    reviewers, problem = _substituted_roster(args.substitute)
    if problem:
        raise Fail({"error": "bad-substitute", "detail": problem})
    claim = read_json(ctx.run_dir / "claim.json")
    if not isinstance(claim, dict):
        raise Fail({"error": "no claim.json for this run"})
    if claim.get("handoff"):
        # One handoff per issue. A pre-ratified attempt skipped the spec panel,
        # so it has no cap of its own to hand off from, and a chain could loop.
        raise Fail({"error": "handoff-already-used", "from": claim["handoff"].get("sha")})
    branch = claim.get("branch") or ""
    if not branch or not git.is_ancestor(sha, f"refs/heads/{branch}"):
        raise Fail({"error": "handoff-not-on-branch", "branch": branch, "sha": sha})
    evidence = f".agent/issue-{args.issue}"
    try:
        git.out("cat-file", "-e", f"{sha}:{evidence}/ledger.md")
        register = git.out("show", f"{sha}:{evidence}/findings.json")
        register_blob = git.rev(f"{sha}:{evidence}/findings.json")
    except GitError:
        raise Fail({"error": "handoff-evidence-missing", "sha": sha,
                    "need": [f"{evidence}/ledger.md", f"{evidence}/findings.json"]})
    try:
        entries = json.loads(register)
    except ValueError:
        entries = None
    # `origin/master`, not the shared checkout's local `master`, which lags
    # while another session's merge waits for its post-merge (issue.md step 1).
    # No fallback: a failed merge-base is a GitError, and nothing is handed off.
    fork = git.out("merge-base", "origin/master", sha)
    bad = _register_failures(entries, tuple(reviewers.values()), marks_ok=_handoff_marks,
                             prose_fix=_prose_fix_checker(git, args.issue, sha, fork))
    if bad:
        raise Fail({"error": "handoff-not-ready", "entries": bad, "reviewers": reviewers})
    # `reviewers` reaches the next attempt through `claim`. A record without
    # it (written before #141) was signed by the named roster.
    return {"from_run": ctx.run_id, "from_attempt": claim.get("attempt"), "branch": branch, "sha": sha,
            "body_hash": claim.get("body_hash"), "register_blob": register_blob,
            "files": git.changed_files(fork, sha), "reviewers": reviewers}


def cmd_finish(args, ctx, gh, git):
    if args.substitute and args.outcome != "handoff":
        # A flag accepted and then ignored would be a silent no-op.
        raise Fail({"error": "--substitute applies only to --outcome handoff"}, 2)
    # Before any label, comment or release: `--issue` must be the issue this
    # run's lease is for. Without it, `finish --issue 9` under a lease for 8
    # labelled the wrong issue.
    lock.check_fence(ctx, issue=args.issue)
    reason = _reason(args)
    if args.outcome == "handoff":
        _scan_or_fail(reason or "")
        record = _handoff_record(args, ctx, git)
        # Written BEFORE the label, so the label never names a handoff that
        # does not exist. The reverse (a record with no label) only costs the
        # mirror: `claim` reads the record, not the label.
        update_json(ctx, ctx.paths.handoffs, lambda h: {**h, str(args.issue): record},
                    mutex_name="handoffs", default={})
    if args.outcome in ("answered", "blocked"):
        # Both outcomes post this text as a comment on a PUBLIC issue, and a
        # spike's answer is free-form output from a probe that may have read
        # CDO_WS. Refuse BEFORE any label or comment, so a rejected text never
        # leaves half-finished bookkeeping behind.
        _scan_or_fail(reason or "")
    if args.outcome != "regressed":
        # `regressed` is the terminal bookkeeping for EITHER post-merge stop,
        # and the CONTRACT this branch rests on is the same for both: the stop
        # has ALREADY made the issue's label transition, commented, set HALT
        # and recorded the durable incident, so a label here would be a second
        # transition saying nothing new. What is still missing is only the
        # local half -- retain the evidence and release the lock.
        #
        # Deliberately NOT a list of what post-merge stamps. There are two
        # exits (`recovery.post_merge_failure` and `post_merge_unverified`)
        # and two INDEPENDENT label axes, decided in exactly one place,
        # `recovery.incident_labels`. The previous version of this comment
        # named `agent-regressed` as the single label post-merge applies; that
        # was true of one exit and false of the other -- a stop where no gate
        # returned a red verdict never stamps it -- and restating the
        # vocabulary here is how the comment went stale the last time it
        # moved. The contract holds whichever labels that function returns.
        label = {"merged": "agent-done", "blocked": "agent-blocked", "answered": "agent-answered",
                 "handoff": "agent-design-ready"}[args.outcome]
        gh.add_labels(args.issue, [label])
        gh.remove_label(args.issue, "agent-working")
    if args.outcome == "answered":
        gh.comment(args.issue, f"agentflow run `{ctx.run_id}` answered this as a spike (no code change):\n\n{reason or '(see ledger)'}")
    if args.outcome == "blocked":
        gh.comment(args.issue, f"agentflow run `{ctx.run_id}` stopped: **{reason or 'blocked'}**. "
                               f"Branch and worktree are left in place. See the ledger in the run's PR or comments.")
        recovery.notify(ctx, "halted" if reason == "halted" else "blocked", f"#{args.issue}: {reason}")
    if args.outcome == "handoff":
        signers = record["reviewers"]
        stand_ins = "" if all(s == r for s, r in signers.items()) else (
            " Design marks recorded by " + ", ".join(f"{r} ({s} slot)" for s, r in signers.items()) + ".")
        gh.comment(args.issue, f"agentflow run `{ctx.run_id}` stopped at **{reason or 'spec-panel-cap'}** with a "
                               f"converged design, handed off as PRE-RATIFIED at `{record['sha'][:12]}` on "
                               f"`{record['branch']}`.{stand_ins} The next attempt starts at implementation; both "
                               f"reviewers must still accept every carried finding before a merge.")
    dest = recovery.retain(ctx)
    # Any outcome ends this run's hold on the merge lane (after a post-merge
    # stop, HALT already keeps the next merge out).
    lock.release_lane(ctx)
    lock.release(ctx)
    return _emit({"outcome": args.outcome, "retained": str(dest)})


def cmd_loop_tick(args, ctx, gh, git):
    try:
        return _emit({"remaining": budget.loop_tick(ctx, args.max)})
    except budget.BudgetExceeded:
        return _emit({"exhausted": "loop"}, 1)


def cmd_loop_reset(args, ctx, gh, git):
    budget.loop_reset(ctx)
    return _emit({"reset": True})


def cmd_status(args, ctx, gh, git):
    lk = lock.read(ctx)
    b = None
    if ctx.run_id:
        try:
            b = budget.snapshot(ctx)
        except RuntimeError:
            b = None
    # Status is the operator's dashboard, and reporting HALT without the
    # obligation behind it is what let a cleared HALT read as "all clear".
    # `visible`, not `unresolved`: the dashboard shows a verification still in
    # flight too. It is not an obligation the operator has to close, but a row
    # nobody can see is how one gets forgotten.
    # `lock` is the run's own lease (or the only one); `locks` is every lease.
    # `merge_lane` with its state; `gates` = the heavy-gate holders' own
    # notes (informational: the OS lock is the truth, and a killed holder's
    # note can outlive it).
    lane, lane_state = lock.lane_state(ctx)
    gate_notes = [read_json(p) for p in sorted((ctx.paths.agent / "mutex").glob("gate-*.json"))]
    return _emit({"lock": asdict(lk) if lk else None, "locks": _lease_rows(ctx),
                  "merge_lane": {**lane, "state": lane_state} if lane else None,
                  "gates": [g for g in gate_notes if g],
                  "halted": lock.halted(ctx), "budget": b, "incidents": incidents.visible(ctx)})


# ---- argument parsing ------------------------------------------------------

def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(prog="agentflow")
    p.add_argument("--root", default=".")
    p.add_argument("--repo", default="SShadowS/al-sem")
    p.add_argument("--dry-run", action="store_true")
    p.add_argument("--run-id", default=os.environ.get("AGENTFLOW_RUN_ID"))
    sp = p.add_subparsers(dest="cmd", required=True)

    def add(name, fn):
        s = sp.add_parser(name)
        s.set_defaults(fn=fn)
        return s

    def add_substitute(s):
        # One definition for `attest` and `finish --outcome handoff` (#141), so
        # the two judgements of one register cannot drift apart.
        s.add_argument("--substitute", action="append", default=[], metavar="SLOT=REVIEWER",
                       help="fill a review slot with a named stand-in (e.g. astra=fable); recorded "
                            "in the attestation or handoff record")

    add("preflight", cmd_preflight)
    add("fetch", cmd_fetch)
    s = add("recover", cmd_recover)
    s.add_argument("--issue", type=int, help="the stale lease to recover; required when there are several")
    s = add("claim", cmd_claim); s.add_argument("issue", type=int); s.add_argument("--session", required=True); s.add_argument("--title-slug", required=True)
    s.add_argument("--loop-max", type=int, help="charge the shared loop budget (`--max-issues`) in the same step as the lease")
    add("beat", cmd_beat)
    add("make-worktree", cmd_make_worktree)
    s = add("halt-check", cmd_halt_check); s.add_argument("--terminal", action="store_true")
    s = add("set-halt", cmd_set_halt); s.add_argument("reason")
    # OPERATOR-ONLY (see `lock.require_operator`). They appear in `--help`
    # deliberately: the defence is the gate in lock.py, never obscurity.
    s = add("clear-halt", cmd_clear_halt); s.add_argument("--reason", required=True); s.add_argument("--by", required=True)
    s = add("resolve-incident", cmd_resolve_incident); s.add_argument("--merge-sha", required=True)
    s.add_argument("--by", required=True); s.add_argument("--note", default="")
    s = add("grant", cmd_grant); s.add_argument("--issue", type=int, required=True)
    s.add_argument("--key", required=True); s.add_argument("--n", type=int, required=True)
    s.add_argument("--by", required=True)
    add("incidents", cmd_incidents)
    s = add("unblock", cmd_unblock); s.add_argument("issue", type=int)
    s = add("run", cmd_run); s.add_argument("--name", required=True); s.add_argument("--timeout", type=int, required=True); s.add_argument("--cwd"); s.add_argument("child", nargs=argparse.REMAINDER)
    s = add("charge", cmd_charge); s.add_argument("key"); s.add_argument("--sub")
    s = add("check-diff", cmd_check_diff); s.add_argument("--base", required=True); s.add_argument("--head", required=True); s.add_argument("--issue", type=int, required=True); s.add_argument("--cwd")
    s = add("sanitize", cmd_sanitize); s.add_argument("files", nargs="+")
    s = add("freeze-check", cmd_freeze_check); s.add_argument("--H", required=True); s.add_argument("--issue", type=int, required=True); s.add_argument("--cwd")
    s = add("attest", cmd_attest)
    for a in ("--B", "--H", "--final-head", "--register", "--gates", "--body-hash"):
        s.add_argument(a, required=True)
    s.add_argument("--issue", type=int, required=True); s.add_argument("--docs-only", action="store_true")
    add_substitute(s)
    s = add("body-hash", cmd_body_hash); s.add_argument("issue", type=int)
    s = add("merge-gate", cmd_merge_gate); s.add_argument("--pr", type=int, required=True)
    s = add("merge", cmd_merge); s.add_argument("--pr", type=int, required=True)
    s = add("post-merge", cmd_post_merge); s.add_argument("--issue", type=int, required=True); s.add_argument("--merge-sha", required=True)
    s.add_argument("--full", action="store_true", help="run the gates even when the identity check would skip them")
    s = add("pr-create", cmd_pr_create); s.add_argument("--title", required=True); s.add_argument("--body-file", required=True)
    s.add_argument("--head", required=True); s.add_argument("--base", default="master")
    s.add_argument("--draft", action="store_true")
    s = add("pr-ready", cmd_pr_ready); s.add_argument("--pr", type=int, required=True); s.add_argument("--body-file")
    s = add("pr-comment", cmd_pr_comment); s.add_argument("--pr", type=int, required=True); s.add_argument("--body-file", required=True)
    s = add("push-branch", cmd_push_branch); s.add_argument("--branch", required=True)
    s.add_argument("--force-with-lease", action="store_true"); s.add_argument("--cwd")
    s = add("ci-rerun", cmd_ci_rerun); s.add_argument("--pr", type=int, required=True)
    s = add("file-discoveries", cmd_file_discoveries); s.add_argument("file"); s.add_argument("--session", required=True)
        # `--branch` is NOT `required=True`: a retained verification worktree is
    # detached and has none, and that path is the only supported way to
    # remove one. `cmd_cleanup` requires it for every other worktree.
    s = add("cleanup", cmd_cleanup); s.add_argument("--worktree", required=True); s.add_argument("--branch"); s.add_argument("--merge-sha"); s.add_argument("--spike", action="store_true")
    s = add("finish", cmd_finish); s.add_argument("--issue", type=int, required=True)
    s.add_argument("--outcome", choices=["merged", "blocked", "answered", "regressed", "handoff"], required=True)
    s.add_argument("--handoff-ref", help="full SHA of the commit carrying the handed-off design (--outcome handoff)")
    g = s.add_mutually_exclusive_group(); g.add_argument("--reason"); g.add_argument("--reason-file")
    add_substitute(s)  # --outcome handoff only; cmd_finish refuses it elsewhere
    s = add("loop-tick", cmd_loop_tick); s.add_argument("--max", type=int, required=True)
    add("loop-reset", cmd_loop_reset)
    add("status", cmd_status)
    return p


def main(argv: list[str], gh_run=None, git_run=None) -> int:
    args = build_parser().parse_args(argv)
    if args.cmd == "run" and args.child and args.child[0] == "--":
        args.child = args.child[1:]
    try:
        # Construction lives inside the try too: a bad --root, a broken
        # AGENTFLOW_NOW, or any other setup failure must still emit one JSON
        # object rather than a bare traceback.
        ctx = _ctx(args)
        # `cdo_ws` (config) overrides the shell's CDO_WS here, once, so every
        # reader below sees the same pinned workspace.
        if cdo_ws := config(ctx)["cdo_ws"]:
            os.environ["CDO_WS"] = cdo_ws
        gh_kw = {"run": gh_run} if gh_run else {}
        gh = Gh(ctx, args.repo, **gh_kw)
        # Mutex `git` around every write to the shared root's `.git`, so two
        # sessions' fetch / worktree add / checkout never collide on a lock.
        # Looked up at call time, so a test can shorten the timeout.
        git = Git(ctx.paths.root, run=git_run or subprocess.run,
                  mutex=lambda: mutex(ctx, "git", timeout=GIT_MUTEX_TIMEOUT))
        return args.fn(args, ctx, gh, git)
    except Fail as f:
        return _emit(f.payload, f.code)
    except DryRunViolation as e:
        return _emit({"error": f"dry-run refused write: {e}"}, 2)
    except (lock.LockHeld, lock.FenceError, lock.HaltError, GhError, GitError, budget.BudgetExceeded,
            budget.DeadlineExceeded, RuntimeError) as e:
        return _emit({"error": f"{type(e).__name__}: {e}"}, 1)
    except AssertionError:
        # A test double's own invariant violation (e.g. FakeRunner's readonly
        # guard) must escape uncaught, not be laundered into a JSON payload.
        raise
    except Exception as e:
        # No subcommand may exit without one JSON object on stdout -- an
        # unanticipated exception (KeyError, malformed JSON input, a missing
        # `gh`/`bash` on PATH, ...) is a usage/environment error, not a
        # checked condition, so it exits 2 rather than 1.
        return _emit({"error": f"{type(e).__name__}: {e}"}, 2)
