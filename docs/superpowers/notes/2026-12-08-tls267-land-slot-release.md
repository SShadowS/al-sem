# TLS-267: `scripts/land --gh-ci` lets the CDO slot go once cdo-gate passed

## The problem

On the `--gh-ci` path land takes the CDO slot when GitHub's run starts, runs
cdo-gate in it, and then kept it until land ended. GitHub's run takes
1,300-3,300 s, the CDO part 750-2,200 s, so the slot often sat idle for 10-40
minutes while lanes' CDO runs and the next landing's pre-submit queued behind it.

## How land holds the slot today

- `scripts/cdo-slot acquire <owner> <reason> --wait --bind $$`: an acquire with a
  keeper process, bound to land's PID, and land's own `CDO_SLOT_TOKEN`. On the
  `--gh-ci` path the acquire runs in the background inside the loop (step `slot`);
  `slot_taken=1` once it returns 0.
- cdo-gate runs with that token, so its own acquire shares the hold (exit 4) and
  its exit does not release it.
- `gh_cleanup` (the EXIT trap) calls `cdo-slot release` when `slot_taken` is 1.
- `cdo-slot release` with the token ends the keeper, so the flock goes: another
  owner's `acquire` then succeeds. It refuses (exit 1) only when the keeper does
  not end; land then keeps `slot_taken=1` and says so, and the hold ends with land
  as before (the keeper is bound to land's PID).

## The steps between cdo-gate's PASS and the push, and whether each needs the slot

| Step | Needs the slot? | Why |
|------|-----------------|-----|
| cdo-gate's own records (`cdo-pass`, `cdo-presubmit`, gate-run records) | no | cdo-gate writes them before it exits; land sees `cdo.rc` only after that. |
| cdo-gate's leftover processes | yes, until they end | The slot must outlive every process of cdo-gate. Land stops what is left of its session (as the cleanup does) BEFORE it releases. |
| `cdo_proven` (copies skipped lines from `cdo.log`) | no | Reads land's own log folder. |
| waiting for GitHub (`gh run list/view`) | no | Network calls only; nothing CDO, nothing heavy. |
| `recheck "the gates"` | no | Reads git state. |
| the `gh-ci` gate-passed record | no | A file in the git common dir, keyed by the tree; written after the recheck. |
| flow-timings and verdict lines | no | land's own files. |
| the gate worktree and `$LAND_GRAMMAR` staying untouched | no | The slot never guarded them: the cdo-slot-guard hook refuses gate scripts and CDO runs, not writes to a folder. They are guarded by the land lock (only land writes them, one land at a time) and by `recheck "the gates"` just before the record and the push (worktree on the landing commit and clean, `landing/<name>` unmoved, master unmoved, grammar checkout clean on the grammar commit), and merge-and-push refuses a moved master (`MERGE_EXPECT_MASTER`). No new guard is needed there. |
| merge-and-push (`--push`) | no, but it must not start a build under someone's TIMED hold | It builds: its task gate when there is no gate-passed record, and always its detached `cdo-speed --warm`. Before, the hold kept any timing out until land ended (and a timed acquire waits for builds already running). Now another owner can take a timed hold while GitHub runs. So land waits, before merge-and-push, while `cdo-slot probe` says `timed=1` (at most `LAND_SLOT_TIMEOUT_S` when set). It does not take the slot again. |
| reclaim (`prune-worktrees`) | no | git and `rm` of target/ folders. |

The release happens in the loop's `cdo` state, right after a passing cdo-gate,
whether GitHub is still running or already green. It is logged on land's output
and in the verdict as `slot released <UTC time>`.

## Nothing takes it again

- `slot_taken` goes back to 0 at the release, so the cleanup never calls
  `release` again (it could not end someone else's hold anyway: release checks
  the token).
- The only other acquires with land's token are cdo-gate's (done by then) and
  cdo-speed's timed acquire inside cdo-gate (done). merge-and-push and its
  `cdo-speed --warm` take no slot.

## When GitHub then fails, or land is killed after the release

- A red, cancelled or timed-out GitHub run: `fail gh-ci` and the cleanup cancel
  the run and delete the pushed branch. None of it needs the slot; with
  `slot_taken=0` the cleanup releases nothing.
- land killed (INT, TERM, HUP) after the release: the same cleanup; cdo-gate
  is already done (`cdo_state=2`), so nothing of it is stopped. A SIGKILL leaves
  the remote `landing/<name>` and the GitHub run, as before; the slot is not
  held, so nothing is left in it.
- The local path (no `--gh-ci`) is unchanged: the slot is held from `check` to
  the end.
