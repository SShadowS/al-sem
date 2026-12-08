# TLS-269: what the gate stamp proves (design note, 2026-12-08)

The gate stamp (`git rev-parse --git-path gate-stamp`) lets the pre-commit hook skip its
golden run on a tree that a whole `ci-steps task`/`all` run, or `ci-steps test` alone, just
passed. Before TLS-269 a run wrote it when the tree read the same at the run's start and end.
Two holes were left (TLS-261 review, sol r1):

1. **Changed and restored.** The tree changes before the `test` step and changes back before
   the run ends. Both readings say T; the tests ran on T'. T was stamped.
2. **Two runs in one checkout.** A passes and stamps T; B, started beside it on T, fails
   later and leaves A's stamp.

## The design: a run claim beside the stamp

One small file per checkout, `<stamp path>.run`, holding `<run id> <tree>`.

- A stamping run (`task`, `all`, `test` alone) writes its claim at its start, right after
  it drops the stamp for its tree. A later stamping run in the same checkout replaces it.
- The `test` step reads the tree before its tests and after them (`check_tested_tree`).
  When either reading is not the claimed tree, it removes the claim. This closes hole 1:
  the tree the tests actually saw must be the claimed tree. The step is a child process
  (`--in-run`), so it finds the claim by the stamp path, not by a variable.
- A judging run that does not pass (failed, stopped, VOID, or a verdict it could not write)
  removes, from its EXIT trap, the stamp and the claim that name its tree (`end_drop`). This
  closes hole 2 in both orders: a pass that came first loses its stamp, and a pass that comes
  later finds no claim.
- The stamp is written only by the run whose claim is still there at its end, and only on a
  PASS whose verdict line was written, with the tree unchanged since the start (as before).
- Review r1 (Fable, B1): a check-then-write race. A failing run could remove the claim and
  look for a stamp in the gap between a passing run's claim check and its write. Closed with
  no lock: the passing run reads its claim again after the write and takes its stamp back when
  the claim is gone, and the failing run drops the claim first, then the stamp. Whichever
  comes second removes the stamp.

A missing claim (none written, replaced, or removed) only means "no stamp", so the hook runs
the goldens: the safe direction. A single passing run in a quiet checkout still writes its
stamp. The hook does not read the claim. Its one change: it now trusts only a non-empty stamp
(`-s`), because ci-steps can now empty a stamp it cannot remove, and an empty stamp must not
match a `git write-tree` that failed and printed nothing (review r1, M1). The hook runs from
the main checkout, so that change takes effect only after this lands.

Rejected: a per-checkout lock around a stamping run. It would make a second run wait for the
first (an `all` takes many minutes), and needs `flock`, which Git Bash on Windows lacks.

## Limits that stay

- An edit made and undone entirely inside the test step's own run (between its two readings)
  is not seen. Any reading-based check has this limit; only a file watcher would close it.
- Two passes beside each other: only the later-started one may stamp. A lost stamp only.
- A failing run drops the stamp and claim of the tree it STARTED on (review r1, M2). A run
  that starts on T2, has its tree moved to T, and fails on T leaves T's stamp and claim. The
  same was true before TLS-269.
- `task-affected` stopped by a signal during a failing step keeps the stamp: its failed step
  is recorded only after the step returns (review r1, M3). The price of item 7; the stamp is
  from a whole pass on that tree. Likewise a failing run killed with SIGKILL after a peer run
  stamped leaves the peer's stamp.
- The other residuals of TLS-261's review are listed in the CHANGELOG entry.

## Also in this change

- Item 3: a stamp that cannot be removed is emptied instead (a read-only folder), so it names
  no tree, and the run goes on. A truly immutable file still stops the run, and its stamp stays.
- Item 6: "exits 1" corrected for a signal (bash re-raises it: 143 for a TERM).
- Item 7: `task-affected` drops the stamp only after a failed step; a pass or a refusal at its
  start keeps it.
- Item 8: the exit trap's 0-to-1 path ("an end with no verdict") has a test.
