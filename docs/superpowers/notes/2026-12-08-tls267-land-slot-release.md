# TLS-267: `scripts/land --gh-ci` lets the CDO slot go once cdo-gate passed

## The problem

On the `--gh-ci` path land takes the CDO slot when GitHub's run starts, runs
cdo-gate in it, and then kept it until land ended. GitHub's run takes
1,300-3,300 s, the CDO part usually less, so the slot often sat idle for 10-40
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
  not end; land then keeps `slot_taken=1`, says so (`slot release-failed` in the
  verdict), and the hold ends with land as before (the keeper is bound to land's
  PID).
- The token is this land run's own: land refuses to start with `CDO_SLOT_TOKEN`
  already set (sol r1: an inherited token may be a sibling's, whose hold a
  release by token would end). The timing-wait's probe is bounded by
  `LAND_GH_CALL_S` (a timeout is a probe error). The release and the cleanup's
  release are not (sol r2): cut short, a release can stop before cdo-slot's
  escalation KILLs a stopped keeper, which then holds the slot past land's end.
  A cleanup release that fails is said, in the verdict too, with the holder line.
- `release` accepts the caller's token OR the caller's Claude session. So land
  calls it with `CLAUDE_CODE_SESSION_ID` cleared (`slot_tok`), at the release and
  in the cleanup: only land's own token matches, and a hold that someone in the
  same session took meanwhile (after a release that reported failure but whose
  keeper ended a moment later) is never ended by land.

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
| merge-and-push (`--push`) | no, but its builds must not start under someone's TIMED hold | It builds: its task gate when there is no gate-passed record, and always its detached `cdo-speed --warm`. Before, the hold kept any timing out until land ended (and a timed acquire waits for builds already running). Now another owner can take a timed hold while GitHub runs, or during merge-and-push itself (its fetch, push or task gate), after any one look land takes. So each build checks for itself, at its start, as a build entry (`scripts/build-entry`, `cdo-slot enter`): the task gate already did (`ci-steps`), and `cdo-speed --warm` does since TLS-267 (`warm_entry`: it records itself, and waits with `enter --wait` while another timing runs). On top, a courtesy step `timing-wait` before the final recheck (sol r1: no wait between the last recheck and the push) keeps the push itself out of a timing: it waits while the first line of `cdo-slot probe` (`held=.. own=.. timed=..`, never the holder's reason text or stderr) says `timed=1` (said every 60 s, naming the timing; at most `LAND_SLOT_TIMEOUT_S` of awake time when set, then `fail push`), and a probe that keeps failing, or prints no such first line, for `LAND_GH_ERR_S` of awake time stops the landing (never a blind push; a short spell is retried). A refused `enter` (exit 5 or 6) builds nothing: the warm-up logs "not built". It is a flow-timings phase and a verdict row. Land never takes the slot again. |
| reclaim (`prune-worktrees`) | no | git and `rm` of target/ folders. |

The release happens in the loop's `cdo` state, right after a passing cdo-gate,
whether GitHub is still running or already green. It is logged on land's output
and in the verdict as `slot released <UTC time>`.

## Nothing takes it again

- `slot_taken` goes back to 0 at the release, so the cleanup never calls
  `release` again. When it does call it (after a release that reported failure),
  it goes by land's token only (above), so it ends nothing but land's own hold.
- The only other acquires with land's token are cdo-gate's (done by then) and
  cdo-speed's timed acquire inside cdo-gate (done). merge-and-push and its
  `cdo-speed --warm` take no slot (an `enter` records a build; it holds nothing).
- A lane's CDO run can now run beside merge-and-push's task gate and warm-up
  build. The rules already allow builds under an untimed hold; until now a
  landing's push never overlapped a CDO run.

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
