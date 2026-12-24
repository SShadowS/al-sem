# CLAUDE.md

Write in plain English.
Use common words and short sentences. Avoid jargon when a simpler term exists. If a technical term is necessary, define it the first time you use it.
Assume I am intelligent but unfamiliar with the terminology. Be concise, but do not remove details needed for correctness.

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project Overview

**al-sem** is a whole-program semantic analysis engine for AL (Microsoft Dynamics 365
Business Central). Its core is a precise call-graph resolver; on top of that sit three
products — a call-hierarchy LSP server, the `alsem` code-quality analyzer and impact-query
CLI, and the `aldump` engine-inspection tool.

**The crate was renamed from `al-call-hierarchy` to `al-sem` on 2026-08-07**, because the
call hierarchy is one consumer of the engine rather than the whole of it. Four things
deliberately KEEP the old name, and each will look like an oversight to a future tidier:

| Still `al-call-hierarchy` | Why it must stay |
|---------------------------|------------------|
| the LSP server **binary** (explicit `[[bin]]` in Cargo.toml) | `.github/workflows/build-and-deploy.yml` copies it into three `claude-code-lsps/al-language-server-go*` packages, and `al-language-server-python` spawns it |
| diagnostic `source`, the `showReferences` command id, `serverInfo.name`, the `al-call-hierarchy/*` custom LSP methods | wire strings an editor extension keys on |
| the App Insights service name (`src/telemetry/exporter.rs`) | the join key for existing dashboards and saved queries |
| `ANON_SALT` in `src/program/resolve/anon.rs` | frozen bytes; every committed anonymized golden was minted with them |

Per-user state moved to `~/.al-sem/` (joining the analyzer's existing `cache/`) with a
read-fallback to `~/.al-call-hierarchy/` — see `src/state_paths.rs`. The local checkout
directory is still `U:/Git/al-call-hierarchy`; renaming the GitHub repo does not move it.

## Build Commands

```bash
cargo build                    # Debug build
cargo build --release          # Optimized release (full LTO, cu=1 — ~10 min for every bin; SLOW). The SHIPPED
                               # binaries are `--profile release-ship` (= release + panic = "abort"), built on every
                               # code push to master by build-and-deploy.yml and at a tag by release.yml
cargo build --profile release-fast  # Thin LTO (~3.5 min) — USE THIS for measurement/triage loops (alsem/aldump on DO).
                                    # Also the gates' optimized build (`ci-steps build`/`perf-bounds`, TLS-09: it unwinds,
                                    # so the two share artifacts); full --release only for the SHA-pinned north-star
                                    # measure and benches
                                    # `aldump --snapshot-memory <ws> [--single-app] [--hash]` under /usr/bin/time -v
                                    # re-measures cone memory; reference values: cone-memory spec §13
                                    # `aldump --session-refresh <ws-COPY> --verify` measures the
                                    # context server's incremental refresh per change type
                                    # CPU profile: `scripts/profile [-o out.json.gz] <alsem|aldump> <args>`
                                    # (TLS-77): builds the `profiling` profile (release-fast's code with
                                    # symbols and line tables; release-fast strips symbols, so samply
                                    # named nothing) and runs `samply record --save-only
                                    # --unstable-presymbolicate` on it; it exits with the profiled
                                    # command's code. No frame pointers needed: samply unwinds from
                                    # .eh_frame (same stacks measured with and without them).
                                    # Recording needs perf_event_open:
                                    # the host's kernel.perf_event_paranoid <= 1 (server1: 1 since
                                    # 2026-11-15, host-side, may revert on reboot) AND the container
                                    # letting the call through (CAP_PERFMON, `.kraken/project.yaml`)
                                    # AND locked memory for samply's 1 MiB ring buffer per CPU: the
                                    # host's kernel.perf_event_mlock_kb=4096 (set 2026-11-15; the 516
                                    # default fails with "mmap failed"; resets on reboot). The budget
                                    # is per host uid, so a peer lane's samply run uses it too. Check
                                    # all three with
                                    # `scripts/perf-probe` (exit 0 = samply can record; it runs a
                                    # real `samply record -- true` too)
cargo build --profile cdo --bin aldump  # No LTO, incremental — for CORRECTNESS loops only (the CDO
                                    # unknown count, scripts/cdo-gate). ~1 min rebuild after an edit vs
                                    # ~2 min for release-fast. Never quote timings or memory from it.
cargo test                     # Run tests
cargo test -p al-sem --lib <filter>   # Package is al-sem (HYPHEN); al_sem fails. Renamed from
                                      # al-call-hierarchy 2026-08-07 — the BINARY keeps that name
rustfmt path/to/file.rs        # Format a file (NEVER `cargo fmt` — whole-crate churn)
scripts/ci-steps clippy        # Lint — CI's EXACT bar (release + -D warnings). `ci-steps all` also runs
                               # `clippy-windows` (TLS-240: the shipped code cross-linted for
                               # x86_64-pc-windows-gnu; needs that rustup target and MinGW's gcc);
                               # CI's `lint-macos` job runs `clippy-shipped` on macOS
scripts/check-goldens          # Run ALL byte-compared golden families at once (see Testing Philosophy & Goldens)
scripts/ci-steps task          # The per-task gate (see Test tiers below)
scripts/ci-steps task-affected # `task` with only the tests the changed paths reach (agent inner loop)
cargo bench -p al-sem-benches --bench lsp_pipeline  # Benches are their own package (benches/Cargo.toml)
scripts/land [--push] [--dry-run] [--gh-ci] [--full-cdo] <branch>...  # The landing chain (TLS-59): merge the lane branches
                               # (in order) into landing/<ids> in the gate worktree, holding the CDO slot
                               # (scripts/cdo-slot) from the start (a CHANGELOG conflict of
                               # additions keeps both sides, any other conflict stops), `ci-steps all`, wait
                               # for 35 GB free, `cdo-gate --skip-proven` (TLS-232; `--full-cdo` runs every
                               # phase), a recheck that master and the worktree did not
                               # move, then `merge-and-push` only with --push. An approved skip of
                               # cdo-gate's speed phase is `--no-speed="<reason>"` (TLS-113: only this
                               # spelling; the reason is required and kept in the log and verdict); land
                               # refuses CDO_GATE_NO_SPEED, any declared test hook and any build override
                               # (CARGO_PROFILE_*, CARGO_BUILD_*, RUSTFLAGS, RUSTDOCFLAGS,
                               # CARGO_ENCODED_RUSTFLAGS, CARGO_TARGET_DIR) or engine test seam
                               # (ALSEM_TEST_*, ALSEM_BATCH_CLAIMS) in its environment, and starts
                               # its steps without BASH_ENV/ENV. Logs and verdicts under
                               # /work/.al-sem/land/; timings in flow-timings.jsonl. One land at a
                               # time (a lock in the git common dir); it builds with its OWN grammar
                               # checkout, /work/.al-sem/land-grammar (LAND_GRAMMAR), set each run to
                               # the shared clone's HEAD; a branch whose grammar stamp names another
                               # commit is refused before any merge (TLS-357: after a grammar landing
                               # moves the shared clone, rebase onto it). Nothing but land writes the gate worktree or
                               # $LAND_GRAMMAR. `--gh-ci` (TLS-228, opt-in for now) runs CI's checks on
                               # GitHub instead of `ci-steps all`: it pushes landing/<name> (approved for
                               # landing/* only), dispatches ci.yml on it with the grammar commit and
                               # its run id (ci.yml names the run `land <id>`: only that run is its own), runs
                               # cdo-gate in the CDO slot (taken only
                               # then, and let go as soon as cdo-gate passed, TLS-267: GitHub is waited for
                               # under the land lock only, and merge-and-push waits out another owner's
                               # timed hold) WHILE the run goes; master is pushed only when both are green on
                               # that sha, and a red side stops the other. It deletes the landing/*
                               # branch it pushed (with a lease) after a push or a failure. The
                               # verdict's 4th column is each step's CPU seconds
scripts/cdo-slot acquire|release|status|run <owner> <reason>  # The one CDO slot (TLS-60): cdo-gate
                               # holds it for its whole run, land on its local path too (with --gh-ci only
                               # from cdo-gate's start until it passed: TLS-228, TLS-267); a lane's CDO measurement or timed run
                               # (an output_cdo re-mint, a hand CDO probe; TLS-61's cdo-before-after) takes it
                               # too: `run ... -- <cmd>`, or `acquire --wait` + `release` by hand (cdo-gate
                               # --only inside such a hand hold shares it). A TIMING takes it `--timed`
                               # (TLS-89; `run <owner> <reason> --timed -- <cmd>`, or `acquire ... --bind PID
                               # --timed`): cdo-speed takes it timed after its builds (sharing the hold it is
                               # in, so a land's and cdo-gate's speed phase is timed), cdo-before-after for its
                               # measuring, `ci-steps perf-bounds` for its test binary (TLS-108: a land's
                               # `ci-steps all` failed its wall-time bounds beside a lane's builds); any other
                               # timed run of yours passes `--timed` too. A timing does not let its own holder
                               # start more: under it the hook refuses the holder's builds and CDO runs as well
                               # (TLS-256), so start the timed work inside the `run --timed --` or from the
                               # bound process, never as a later Bash call. A timed acquire first
                               # waits for the build processes already running (cargo, cargo-nextest, rustc,
                               # rustdoc by exact name; ci-steps and check-goldens by argv and by the
                               # record `cdo-slot enter` keeps of each live entry, but not a ci-steps that is
                               # only waiting for its GitHub gate, TLS-423; never a
                               # self-matching `pgrep -f`) until none is seen for CDO_SLOT_TIMED_GRACE_S (3 s)
                               # in a row, up to CDO_SLOT_TIMED_WAIT_S (1800 s), then refuses (exit 6) rather
                               # than start beside one. A build whose descendant is blocked on this slot
                               # (`enter --wait`, `acquire --wait`; seen on two polls) refuses it there, exit 6
                               # (TLS-289): the two would wait on each other. The hook sees a command only as it starts, so ci-steps
                               # and check-goldens also check at their OWN start (TLS-135, scripts/build-entry):
                               # one queued behind a lock before a timing, or started where no hook is wired,
                               # waits for a timing that is not its own line's ("waiting for the CDO timing to
                               # end"), up to CDO_SLOT_ENTRY_WAIT_S (3600 s) of awake time in all, then refuses
                               # (exit 1; a check that fails refuses too). With `ALSEM_REMOTE_GATE=gh`,
                               # `ci-steps task` and `test` make this check only when the run leaves GitHub
                               # for the gate container or a local step (TLS-423). Every step of a run checks for
                               # itself; the run is quiet while a step runs (`cdo-slot quiet`), and after the
                               # step it is admitted afresh, so under a timing that began mid-run it waits there
                               # (a refusal ends the whole run). One timing per slot at a time: a timed start is
                               # refused at once (exit 6) while an unrelated timing runs (`timing-gate.lock`). A
                               # process holds a timing when a descriptor of it carries the timing's flock
                               # (inherited or dup'd; /proc fdinfo), or it is the exact --bind process. A holder
                               # asking again gets "already timed" (exit 4) once the timing is final (committed,
                               # and, TLS-368, its hold still standing; else 6), "still starting" (6) before; a
                               # child of a holder that holds nothing gets 6. So a
                               # hand `acquire --bind <pid> --timed` followed by cdo-speed (or perf-bounds) started
                               # from a child of <pid> is refused: time the child itself, or use `run --timed --`.
                               # A bare `sleep 60; cargo build` allowed before a
                               # timing still builds (TLS-98's cargo wrapper is for that). Only kernel locks decide (TLS-89): the hold is a flock
                               # its holder keeps (`run`: the run and its command, killed or not; `acquire`: a
                               # keeper that ends with the --bind PID or the Claude PID), a timing a shared
                               # flock; a dead process drops its locks, so nothing is STALE any more, and
                               # `release` cannot end a `run`'s hold (it ends with the run). Nor (TLS-370) a hold
                               # while a timing runs in it: exit 6, nothing changed; end every process holding the
                               # timing (its command, a worker that kept its id lock), then release; exit 6 too when the timing gate stays busy 5 s
                               # (try again). The hold still ends with its keeper (its bind or Claude PID).
                               # The PreToolUse hook scripts/claude-hooks/cdo-slot-guard then refuses: under
                               # ANOTHER session's untimed hold, its gate scripts and aldump/alsem (or cargo)
                               # naming CDO, and a command it cannot judge (a script file it cannot read);
                               # under a TIMING, every session's builds, tests, CDO runs and commands it
                               # cannot judge, the timing holder's own included, but not `ci-steps task` or
                               # `test` with `ALSEM_REMOTE_GATE=gh` written out in the command (TLS-423). An untimed hold allows
                               # builds; the holder's own untimed hold refuses it nothing. It reads the
                               # scripts a command runs (TLS-256): a repo script by its `# cdo-slot-guard:`
                               # header (every file in scripts/ has one; `cdo-slot-guard --check-headers`
                               # checks them), any other script by its text. One line per refusal goes to
                               # $CDO_SLOT_DIR/guard-refusals.log. It refuses only where it is WIRED, and until TLS-89 it was
                               # wired in no session: per worktree, `.claude/settings.local.json`
                               # `hooks.PreToolUse` gets {"matcher": "Bash", "hooks": [{"type": "command",
                               # "command": "python3 \"$CLAUDE_PROJECT_DIR/scripts/claude-hooks/cdo-slot-guard\"",
                               # "timeout": 30}]} (the owner's to add). `scripts/cdo-slot status` says who
                               # holds it, and on a second line `timed by ...` while a timing runs. Waiters
                               # (`run`, `acquire --wait`) are served in arrival order (TLS-88): a holder
                               # that releases and asks again goes behind them, and an acquire without
                               # --wait refuses while anyone waits; a waiter short of memory steps
                               # aside until it has it. Tickets: $CDO_SLOT_DIR/queue/
                               # **The copy check (TLS-349).** On the real slot folder, every command except
                               # status, probe and --help (so release too, since TLS-370) first compares cdo-slot and the files it
                               # sources or runs (its `SLOT_FILES` list) with origin/master's. Equal: it
                               # runs. Different: it runs the main checkout's copy, when main's files are
                               # origin/master's, and names the files that differed. Otherwise it refuses
                               # (exit 6, "nothing was taken"): rebase the worktree. Main's own copy runs
                               # when its set files equal its HEAD. The keeper checks again and never hands
                               # over (a set file edited during an `acquire --wait` takes nothing). A
                               # package or other file in scripts/ that Python would import instead of a
                               # set module refuses too. **The two-step rule:** a change to a `SLOT_FILES`
                               # file lands before the callers that need it, in a landing of its own:
                               # `scripts/land` refuses it beside build-entry, ci-steps, cdo-gate (but an
                               # edit inside its pass_scripts table), cdo-before-after, land or
                               # ir-cache-acceptance, because until it lands every lane runs master's cdo-slot
scripts/cdo-before-after <base> [<head>|.]  # What a change moves on CDO (TLS-61): builds each side's
                               # release-fast alsem + aldump (a revision once per commit, in cdo-speed's
                               # cache beside its alsem; `.` = the working tree, in target/before-after-head),
                               # refuses equal trees or equal binaries, then measures in the CDO slot, base
                               # first: fingerprint, analyze (primary and --scope all), the call-graph
                               # histogram (+ the ENG14 census with --census). report.md/.json: detector
                               # moves, fingerprints added/removed, fingerprint multiplicity (finding
                               # counts and ids changed under a shared fingerprint, ids unknown,
                               # detector mismatches: TLS-92),
                               # unknown buckets, --pattern matches;
                               # VOID when the workspace moved. --dry-run builds and measures nothing
scripts/changelog-merge        # CHANGELOG.md's merge rule (TLS-62): keep both sides' added
                               # entries, refuse any other conflict. scripts/land uses it, and git
                               # does too as the `merge=changelog` driver (.gitattributes) once the
                               # repo has `git config merge.changelog.driver 'bash scripts/changelog-merge
                               # --driver %O %A %B'`; without that config git merges as before
scripts/sweep-builds           # Delete build output unused for 7 days (main + al-sem-issue-* worktrees;
                               # needs cargo-sweep: in the kraken image since TLS-85, elsewhere
                               # `cargo install cargo-sweep`). Run after an issue, before a release,
                               # or when `df -h /u` is low: U: has filled up three times
scripts/prune-worktrees [--apply]  # Remove worktrees whose coord task is accepted or dropped, whose branch
                               # is merged into origin/master, clean, with no live process inside (TLS-229;
                               # never the main checkout, the land gate worktree or /work/bench). A dry run
                               # with sizes unless --apply. `scripts/land --push` runs its --reclaim-targets
                               # mode after the push: it deletes the landed branches' worktree target/
```

`[profile.dev]` keeps only line-table debug info (dependencies none), which cut the dev/test
`.pdb` files that had grown to 19 GB. For a debugger session that needs local variables:
`CARGO_PROFILE_DEV_DEBUG=full cargo test …`.

### Releases

- **`build-binaries.yml`** is the one place that builds, tests, stamps, signs and checks the
  shipped `release-ship` binaries. It is a reusable workflow (`workflow_call`). Its callers:
- **`release.yml`**, at a `v*` tag: a GitHub release with four assets.
- **`nightly.yml`** (TLS-279): the rolling pre-release `nightly`, never "latest". For now it
  runs only on `workflow_dispatch`. Its 02:00 UTC `schedule:` lines are commented out until the
  user confirms the first real publish; a small follow-up commit then turns them on. It builds
  master's newest commit whose `ci.yml` run for the push to master is green on that exact sha
  (`scripts/nightly-pick`; not a PR or landing run, not build-and-deploy.yml). A nightly fails
  unless signing is configured and all three exes verify `Valid` (Get-AuthenticodeSignature).
  `scripts/nightly-publish` drops the old completion line, uploads and verifies the six assets
  (a first publish into a draft, verified by id before it is published; an update one at a
  time: a short window per asset, longer if a run fails part way), writes a completion line
  with the asset digests, then moves the tag, last and only forward (the new commit must
  descend from the tag's; the ref PATCH uses `force: false`). A run skips only when the tag AND
  the completion line at the end of the notes name its commit and the live assets match the
  line's digests, so a half-done publish is redone. The download URL (live
  after the first publish) is `https://github.com/SShadowS/al-sem/releases/download/nightly/<asset>`.
  `--version` shows `X.Y.Z+nightly.YYYYMMDD.<sha12>` on all three binaries. It guarantees green
  master CI plus the release build's checks, **not** a cdo-gate pass. Only the literal tag
  `nightly` and its release are written; never master, never a `v*` tag. release.yml's
  `release` job publishes only on a pushed `v*` tag.
- **Dry run:** `gh workflow run nightly.yml --ref master` (the input `publish` defaults to
  false) builds, signs and verifies but publishes nothing. `gh workflow run release.yml --ref
  master` does the same for the tag path, and its `release` job skips. `publish: true` is
  refused off master. A dispatch with `-f publish=true` is a user's or the orchestrator's call.
  The user gave a standing yes (2026-12-09) for the scheduled publish once it is on. Design:
  `docs/superpowers/notes/2026-12-09-tls279-nightly.md`.

### Test tiers

Every test still runs before a merge; the tiers decide HOW OFTEN each one runs.

| Tier | When | Command | What it runs |
|------|------|---------|--------------|
| 1. Inner loop | while editing | `cargo test -p al-sem --lib <module>`, `cargo test --test <umbrella> <member>::`; per agent task `scripts/ci-steps task-affected` | only what you touched (`task-affected`: fmt, dev clippy with all features only (`task` also lints the shipped feature sets, TLS-234), gen-syntax, locale, the `gate-env` and `gate-inert` checks, the lib tests and the test binaries the changed paths reach; an unmapped path runs the whole suite) |
| 2. Task gate | before every commit / per task | `scripts/ci-steps task` | `fmt`, clippy in the dev profile (`-D warnings`), `gen-syntax`, `locale` (TLS-117: `scripts/check-parse-path-locale`, ~3 s), `gate-env` (TLS-141, TLS-230: `scripts/gate-env`, under a second; a script that reads a new environment variable must list it there in `GATE_ENV_NAMES` (a gate setting) or `GATE_ENV_KEPT`), `gate-inert` (`scripts/gate-inert`, under a second: no gate reads `CHANGELOG.md` or `docs/` prose, which `task-affected`, cdo-gate's speed phase and land's pre-submit check skip), the WHOLE suite once — which already includes every `check-goldens` target |
| 2b. Pre-submit CDO subset | once per task, before `coord submit` (in a CDO slot) | `scripts/cdo-gate --only harness,l4[,lsp,lib,output] <CDO_WS>` | the named CDO phases only (`harness` = `program_resolve_harness`, `l4` = `l4_summary_differential`, `lsp` = `lsp`'s `program_graph::` and `snapshot_robustness::`, `lib` = `lib_cdo`, `output` = `output_cdo`), with `ENFORCE_CDO_WS=1` and the memory sampler; no speed check, no impact ratchets; its verdict says SUBSET, never a landing gate. `--dry-run` shows what it would run. `harness,l4` took 77 s warm on 2026-11-14 (harness 55 s, l4 22 s; a cold build of the two targets adds ~140 s) (TLS-58). **Checked, not remembered (TLS-87, TLS-318):** a passing run on a COMMITTED, clean tree, run from that checkout itself, records its phases under that tree in `<git common dir>/cdo-presubmit/<tree>`. It records nothing after a dirty tree, a failing run, a run from another folder, or a tracked file or non-ignored folder changed during the run (ctime: a `cp -p` restore and a file added and removed are caught). It also records nothing with an assume-unchanged or skip-worktree entry at either end. A rebase makes a new tree, so run it after the last rebase; a full gate's pass records too. The record means "a presubmit passed on a clean tree with these phases": an admission reminder for land, not evidence. land re-runs or re-proves every CDO phase in its designated worktree. `scripts/land` checks every branch's head tree: product code (anything but docs, scripts, top-level Markdown, `.claude`/`.kraken`/`.github`/`.agent` and tests, test data under `tests/fixtures`/`tests/r0-corpus` included as product) needs `harness,l4,output` (output's rendering goldens are the only pre-landing check of explain/query/digest text; it adds ~160 s); the subset's own tests and goldens need their phases; other tests none. A missing record is a loud warning, said again if a landing step fails (a new gate starts advisory); `LAND_REQUIRE_PRESUBMIT=1` makes it a refusal. A passing subset also writes TLS-232's pass records (row 3), which a landing can skip on; the TLS-87 record alone never skips a phase |
| 3. Branch gate | once, before a merge | `scripts/ci-steps all` + `scripts/cdo-gate <CDO_WS>` | CI's exact bar (release clippy, the `release-fast` build, `perf_bounds` on it), `gate-env` and `gate-inert`, plus the CDO suite and the CDO speed and memory check. `scripts/land --gh-ci` runs the `ci-steps all` part on GitHub (ci.yml's `test` and `release` jobs, dispatched on the landing commit) and nothing of it here. **Skipped as proven (TLS-232):** land runs `cdo-gate --skip-proven`, which skips a test phase when a pass record (`<git common dir>/cdo-pass/bins/<phase>/<key>`, written by any passing gate on a clean, committed checkout) shows the same phase passed with the same executables (sha256), the same tracked files (inert paths, such as docs, top-level Markdown, `.claude`, `.kraken`, `.github`, `.agent`, `.config`, `tests/tooling` and the scripts the phase does not run, by name only), the same grammar, toolchain, cargo configs, CDO workspace, keyed environment and command, within 30 days. An engine switch, test seam or build override in the environment means no skip and no record; inputs that move during a run void its record, and FAIL a run that skipped. The summary and land's PASS line name the skipped phases. **Accepted risks (owner, 2026-12-04):** the host is not keyed (the image, tools on PATH beyond rustc and cc, git's config files, cgroup limits, names built at run time, a flaky phase), nor an inert file a CDO test reaches through a path not written as a literal (`gate-inert` catches the literal ones). A skipped phase can then PASS where a fresh run would fail; `scripts/land --full-cdo` runs every phase. **In practice it skips only within one checkout (TLS-376):** the cdo executables are never byte-identical across two checkouts of a tree (LLVM symbol suffixes, a C `__TIME__`, `env!` paths), so a lane's presubmit never proves a phase for land. Every cdo-gate run therefore also REPORTS an inputs key (the tree, grammar, toolchain, cargo configs, CDO workspace, env and command; no executable bytes and no checkout path): each phase's line in `<git common dir>/cdo-pass/inputs-report.jsonl` says whether it would have been skipped and whether it then came out as its record did (`mismatch`: true, false, or null when not judged; the first record is never replaced). Nothing is skipped on it until TLS-383's figures and the owner say so |

- **`.config/nextest.toml` needs no pre-submit record (TLS-162).** It holds test-runner settings and
  reaches no product build. Only that exact file, not the rest of `.config/`. A change there still
  gets a review, because a filter, retries or a skip in it can hide a failing test. (The table's list
  of what is not product code does not name the file; this rule adds it.)
- **Lane gates run on GitHub first (TLS-412).** `ALSEM_REMOTE_GATE=gh scripts/ci-steps task` (or
  `test`) pushes the commit to `refs/gate/<sha>/<nonce>` on the public repo (deleted after the run),
  starts `gate.yml` on master and waits for it. Green = `ci-steps: PASS (on GitHub, 7 steps)`; it
  writes the tested-tree stamp, and for `task` a `gh-gate` pass record. The first run took
  17 min cold. When no GitHub run could start, or 2 gate runs are already going there, the Snapdragon's gate
  container runs it instead (next bullet); once a GitHub run exists there is no fallback. `untimed`
  always goes to the gate
  container. At most 2 gate runs go at once on GitHub. A third goes to the gate container; if that cannot
  take it, or a CDO timing runs here, it waits for a place on GitHub. It never runs locally: if neither can take it, nothing was
  tested and it fails (TLS-421).
  - **The repo is public, so `scripts/privacy-scan origin/master HEAD` runs before every push** and a
    hit stops it: copied private source, private paths or names, partner names, counts of the private
    workspace, binary files. Its lists live in `/work/.al-sem/privacy/`, never in the repo. Fix the
    commit; never work around a hit. The only allowed pushes are to `refs/gate/*` (owner, 2026-12-20).
  - A change under `.github/workflows/` or `.github/actions/` does not land with `scripts/land`: it
    needs a GitHub pull request with the owner's yes.
- **Lane gates run in the Snapdragon's gate container (TLS-290, TLS-297).** The scripts'
  messages call it "the laptop". With
  `ALSEM_REMOTE_GATE=1` (or with `gh`, which the lanes set, when no GitHub run could
  start or 2 are already going), `ci-steps test` runs its suite there (`run-test`;
  run alone, `scripts/remote-gate` is `ALSEM_REMOTE_GATE=1 ci-steps test`), `ci-steps task`
  runs there whole (`run-task task`, verdict `ci-steps: PASS (on the laptop, 7 steps)`), and
  `ci-steps all`, only when started on an x86-64 host, runs `untimed` there and then, here and
  on the same tree, only the
  x86 steps untimed leaves out: `clippy-windows`, `build` and `perf-bounds` (verdict
  `ci-steps: PASS (laptop untimed: 8 steps, here: 3 steps)`; a failure there runs no x86
  step). Each pushes the tree the run claims (HEAD, or a `git commit-tree` of a staged tree on
  HEAD) to `refs/gate/<sha>` on the Snapdragon. It is green only when the run's last line is
  exactly `TESTED <sha> <claimed tree>`, and for a `run-task` the line before it is exactly
  that command's own PASS line with our own step count (for `task` also its step headers,
  exactly `task`'s list: `task-affected` prints `PASS (7 steps)` too); it then writes the
  tested-tree stamp, from the receipt remote-gate wrote for that run. **Only a
  receipt of the gate container or of a GitHub gate run counts (TLS-299, TLS-412).** A whole `task` there on a clean tree also writes the
  `gate-passed` record merge-and-push trusts: `task <date> laptop repo=... sha=... tree=...
  grammar=... request=task run=...`. `all` writes the stamp but no record, because its x86 steps ran
  here. A local pass (the switch unset, or the fallback below) writes neither: only a line under
  `<git common dir>/gate-local/`, which nothing reads. Each is written only when the tree did not
  change during the run and the run still holds its claim. merge-and-push trusts four kinds of
  record, each one whole line for exactly the merged tree: that `task` record, a GitHub gate's
  `gh-gate <date> run=...`, land's `all <date> land ...`, and land's `gh-ci <date> run=...`. Its header says what each one proves. A
  checkout (scanned from its top) or grammar clone with an assume-unchanged or skip-worktree
  entry (`git ls-files -v`: a lowercase tag or `S`) runs locally, saying why, so its pass
  writes no record and no tree stamp, even when the flag is cleared before the run ends: git
  cannot see such a file's edits, so neither
  the Snapdragon nor git status can say which tree was tested (TLS-291 item 2). A 64 from gate-cmd
  says to check that gate-cmd takes the request or to unset the switch. A gate busy with another run is no 75: gate-cmd
  queues the request, printing `gate-cmd: waiting for the run ahead`, for up to 20 min
  (TLS-291 item 5), all inside remote-gate's 3600 s cap. 20 min plus `untimed`'s ~13 min
  there (`test` alone ~7 min) fits; a run that does not end within the cap falls
  back to a local run like any other 75, unless its output already shows a failed test or step: then
  it has failed (exit 1, TLS-411). On 75 (gate-cmd's queue wait ran out, no image for
  the toolchain, Docker down, the 3600 s cap) or 255 (the gate unreachable, a dropped session)
  it says `remote-gate: laptop unavailable (rc N), running locally` and (except for a third gate
  that GitHub had no place for, above) runs every step
  here (a fallback is a local run: it writes no stamp and no record, so run it again on the
  gate before you hand the branch over for merge-and-push); a test failure or a 64
  (refused request) never falls back. **To stop such a
  run, kill the ci-steps process group, never only its `ssh` PID:** a lone ssh kill reads as
  "laptop unavailable" (255) and starts a full local run. A group kill, queued at gate-cmd or
  running, leaves no ssh or remote-gate behind and starts no local run (a tooling test). Never
  runs on the gate: `land` (it unsets the switch), `cdo-gate`, every speed and timing step, anything
  that needs the CDO workspace. `merge-and-push` runs no gate here: with no trusted record it has the
  gate container run `task` on the merge commit, before master moves, and refuses when the gate is
  unavailable (75 or 255).
- **`ci-steps untimed`: the gate container's untimed subset of `all` (TLS-294).** It runs
  `all`'s step list less its timed step (`perf-bounds`) and its x86 Windows cross-lint
  (`clippy-windows`): `fmt clippy gen-syntax locale gate-env gate-inert`, then `test` with
  `build` beside it (a step added to `all`'s list reaches it too). Its verdict names it:
  `ci-steps: PASS (untimed, 8 steps)`, `ci-steps: FAILED (untimed, ...)`, `ci-steps: VOID at
  '<step>' (untimed)`. With `ALSEM_REMOTE_GATE=1` (or as `scripts/remote-gate untimed`) the
  gate container runs it whole (`run-task untimed <sha> <grammar sha>`), with the `test` step's
  TESTED line and fallback rules, and the line before TESTED must be the gate's own
  `ci-steps: PASS (untimed, <m> steps)` with `<m>` equal to our own count (else
  FAILED); a fallback runs every step here. gate-cmd accepts exactly that request (since
  2026-12-10); any other it refuses with 64, which never falls back. **The rule: an `untimed` pass is never an
  `all` pass.** It writes no `gate-passed` record, and merge-and-push trusts only a `task`,
  `gh-gate`, `all` or `gh-ci` record that is one whole line, so an `untimed` pass never stands in for that
  record (it does write the pre-commit hook's stamp); it counts
  toward a branch gate only together with passes of `perf-bounds` and `clippy-windows` on
  the SAME tree, on an x86-64 host or in GitHub's x86 CI (`ALSEM_REMOTE_GATE=1 ci-steps all` on an
  x86-64 host does exactly that, in one run: TLS-297; it writes no `gate-passed` record either). The rule exists because of its coverage:
  on arm64, `clippy` and `build` compile and lint only the aarch64 cfg paths, so x86-only
  and Windows-only code (`#[cfg(windows)]`, `target_arch = "x86_64"`) is checked only by
  those x86 parts.
- **The debug suites never run the CDO tests.** `ci-steps test`, `check-goldens` and
  the pre-commit hook unset `CDO_WS`, so the CDO-gated tests skip there whatever your
  environment says. In a debug build they cost ~5 minutes per run
  (`abi_ingestion_integrity_cdo_gate` alone took 243 s). `scripts/cdo-gate` is the one
  runner for them, built with the `cdo` profile (warm, after an edit: 236 s, against
  ~375 s on `release-fast`; measured 2026-10-07; the whole gate took 834-910 s on
  2026-11-09, see below). **Do not run `cdo-gate` per commit**:
  while iterating, the CDO number you are moving comes straight from
  `target/cdo/aldump.exe --program-call-graph-stats` / `--dependency-bodies-stats`
  (~1 min build + seconds to run); `cdo-gate` is the branch gate. **Do not set `CDO_WS` globally** — it was
  set as a user environment variable until 2026-10-04 and made every `cargo test` a
  CDO run. The pinned path is `U:/Git/DO-cdo-baseline/Cloud` on the Windows machine and
  `/home/sshadows/Projects/DO-cdo-baseline/Cloud` on the Linux machine (the same `bc3ccb18`
  worktree, transferred with matching hashes); pass it to `cdo-gate`.
- **How `cdo-gate` runs (since 2026-11-09; layout TLS-32 and TLS-36, 2026-11-13).** It
  builds every target once, then runs `cli output_cdo` alone, then the impact ratchets
  (`output_cdo::cdo_impact`), then lane 2: `program_resolve_harness`, `lsp`
  (`program_graph::`, `snapshot_robustness::`), `l4_summary_differential` and the lib's
  CDO tests (`--lib cdo`, not the whole lib), one after another. **Serial is the default**:
  on server1 it took 875 s against 1,131 s with lane 2 beside the impact phase (A/B on
  `d234c4a6`, `docs/superpowers/notes/2026-11-13-lib-cdo-census.md`).
  `CDO_GATE_LAYOUT=parallel` runs lane 2 beside the impact phase at `nice 10`, pinned to
  the efficiency cores, when both the host's MemAvailable and the container's free memory
  cover the two parts' worst plus 4 GiB (`scripts/cdo-gate --layout` says which it would
  take now). Each phase has its own log under `target/cdo-gate-logs/<run>/`; the summary lists
  each phase's result, seconds and test counts, and the layout taken.
  `CDO_GATE_SERIAL=1` runs the phases in a row. A test that reads `CDO_WS` must go through `cdo_ws_or_enforce`, which fails
  the task gate when the calling test is outside the gate's filters (`on_the_cdo_gate`
  in `tests/common/cdo.rs`; in the lib, put `cdo` in the test's name). Measured
  2026-11-09 (Linux, 22 cores, `cdo` profile, warm, other agents loading the machine):
  1,164-1,184 s before (output_cdo 780-808 s, whole lib 290-317 s), 834-910 s after,
  peak memory 39.5 GB before, 51-58 GB after. The length is `output_cdo`'s impact
  ratchets, whose one-shot `alsem impact` calls take 4-7 minutes each. With the serial
  default the gate's peak is ~27-29 GB (container, unreclaimable; its own processes
  ~26-27 GB): 27.6, 28.1 and 28.6 GB in three landings on 2026-11-15 (server1, 48 GiB
  container). Each CDO engine process holds a whole cross-app model (~5-6 GB), and
  several run at once. Since TLS-74 the summary (and each phase's log) gives every phase's
  peak with the gate's MiB and its `alsem` process count (model holders plus any `alsem
  mcp` front end); `--summary=<run folder>` shows it for older runs too (count "?"). In those
  three landings (MiB, container): `lib_cdo` (one test process at 4 threads) 27,633-28,568
  set the peak, then `output_cdo` 23,385-24,101 (3+ `alsem` processes of ~5.9 GB in its top
  three), `output_cdo_impact` 15,094-15,508, `program_resolve_harness` 8,081-8,268, `lsp`
  and `l4_summary_differential` 3,113-4,043 (the gate's own at most 2,185). After TLS-35
  (lib_cdo's retained emissions) and TLS-75 (output_cdo shares one engine), the 7f35cfa9
  landing peaked at 16,426 MiB: `lib_cdo` 16,426, `output_cdo_impact` 14,040 (4 `alsem`),
  `output_cdo` 11,266 (3 `alsem`), `program_resolve_harness` 7,573, `lsp` 3,206.
  TLS-35 cuts lib_cdo's largest test by ~14 GB, which leaves `output_cdo` the peak.
- **`cdo-gate` checks speed and memory first (since 2026-11-09, engine limits L14).**
  Phase `speed` (`scripts/cdo-speed`, read its doc) builds the working tree's `alsem`
  with `release-fast` and compares it with the merge base's (built once per commit,
  cached in `~/.cache/al-sem/cdo-speed/`). **Each side builds against its own grammar
  (TLS-357):** the commit its tree's `CACHE_VERSION_GRAMMAR` stamp names, checked against its
  `node-types.sha256` in the grammar clone's objects and read from a snapshot of that commit (the
  clone's checkout state does not reach cdo-speed's builds); a side it can't derive is refused
  before any build. `scripts/cdo-speed --revision-grammar <repo> <rev>` prints it. cdo-gate's
  speed proof says `grammar=<base's>/<head's>`, as derived; `--may-publish` and land still check
  the clone itself (the head's grammar must be the clone's HEAD). **A head already built is not built again
  (TLS-293):** a clean working tree whose build key (tree, grammar, compilers, build
  overrides) has a binary kept in the cache's `trees/` (a lane's own speed run on the
  same tree) is timed with that binary; the log, the line before the verdict and
  `speed.json`'s `head_binary` give its path and key. A dirty tree or another key
  builds. The base was already free from the cache (TLS-34). Then: two resident `alsem mcp` servers on CDO, a
  warm-up, then 3 rounds of prove, explain, digest, query effects, tests and impact on a
  new routine each. It fails when the median CPU ratio passes 1.20 (wall 1.30), the
  model build or test universe passes 1.30 in CPU or 1.60 in wall time (they are the
  parallel parts, so a change that loses parallelism shows there), or peak memory passes
  1.10. It runs ALONE before the test lanes (their load is noise to it); never run two
  gates or a build beside it if you can help it. **The warm-up runs twice (TLS-65)**, on
  fresh server pairs, the second with every call's side order flipped, and is judged on
  the geometric mean of the two. Each side's model build is timed with the other side's
  server closed, then the first side is started again untimed for the rest (TLS-79: with
  the other side's model resident, its server idle, the second build cost x1.06-x1.29
  CPU, x1.10-x1.58 in ENG-97's passes; closed, x0.85-x0.99). Calibrated: per-pass build
  ratios x0.862-x1.029 over 8 passes (was x0.633-x1.331), so a two-pass reading resolves
  about ±8 % (±5 % on a calm host); one extra build per pass. TLS-76 replaced the 1-min load (TLS-65's signal, which
  read 50-230 on server1 from other projects while the CPU was ~78 % idle, and stopped
  every gate) with CPU pressure, used twice: before each pass it waits (up to 10 min, then
  runs anyway) for the host's `some avg60` (`/proc/pressure/cpu`) to fall to 15 %; and
  it measures each timed block's stall share of this container's own tasks (cgroup
  `cpu.pressure` `some total`, start to end; a pre-pass reading of an idle cgroup says
  nothing). A block above 15 %, or a pass admitted by the timeout, labels the verdict
  "UNDER LOAD" with the shares; the same limits judge it (label, never hide; never weaken
  the gate). Shares and pressure are in `speed.json`; calibration in the CHANGELOG's
  TLS-76 entry. Two passes cost ~+3 min per check, and the wait holds the CDO slot.
  **It waits for heat first (TLS-311):** before each timed block (pass or round) the ACPI zone
  (type `acpitz`) must be below `CDO_SPEED_COOL_C` (80 C); after `CDO_SPEED_COOL_WAIT_S` (600 s)
  it runs anyway, labelled `HOT` with the reading, as when a pass reads hot again as it starts.
  **A host suspend is labelled too (TLS-104):** server1 is a laptop that suspends when moved.
  `scripts/host-suspended` prints the host's suspended seconds (`CLOCK_BOOTTIME` minus
  `CLOCK_MONOTONIC`); a rise around a timed call adds ` SUSPENDED:` to the verdict (the call ran
  cold after a resume; instruction counts are unaffected), cdo-gate notes one per phase and in
  its summary (its phase seconds are wall time and include the sleep), cdo-slot's `status` says
  how much of a hold's age was a suspend, and `run --timed`'s wait for builds runs on awake time.
  So do (TLS-105) cdo-slot's `acquire --wait --timeout` and its keeper go (`CDO_SLOT_LOCK_WAIT_S`,
  30 s) and land's mem-wait (`LAND_MEM_TIMEOUT_S`, 1800 s): one shared helper,
  `scripts/awake-clock`, sourced only by the commands that wait with a deadline (`probe`,
  `status`, `release` and land's `--help`/`--dry-run` work without it; copy it with a cdo-slot or
  land that must acquire or land). Each says a suspend it waited through. Python deadlines
  (`time.monotonic`) and `flock -w` were awake time already.
  **Clock and core sharing are labelled too (TLS-111):** each call also counts user cycles, and a
  judged row whose sides' clocks (user cycles / user s) or cycles per instruction differ beyond
  x1.15 (provisional bands) is labelled `CLOCK` or `CPI`, from counts that cover the call
  (counter running time not short of its /proc CPU by over 2 % + 0.05 s, nor over x1.10 of it;
  else `covered: false`: no label and, since TLS-130, no instruction count either; the counts
  stay in `speed.json`). A PMU's two events are one pinned perf group (`{...}:D`, TLS-130):
  they always run equally long and are never time-sliced; a group that gets no counters
  (another pinned perf user) reads `<not counted>` at 100.00 % and is refused. A pinned group
  that fails after its tasks ran there reads like a PMU never run on: kept as an instruction
  count unless coverage drops it, but partial (below).
  A warm-up failure whose two passes disagree beyond x1.25 gets ONE more flipped pair first
  (two passes, each waiting for a calm host); every row that failed after pass 2 must then
  agree within each side order, and four passes judge; else `HOST UNSTABLE`, exit 2 (`verdict`
  and `failed` in speed.json; cdo-gate: FAILED, never a pass). Only then, owner decision
  q-20261128T044232-d365aaec (TLS-168, replacing TLS-111's CPU-only waiver): **a row labelled
  `CLOCK` is judged on its instructions alone**, at most x1.02 passes, above fails; its CPU
  limit does not decide it, nor its wall limit in the rounds (calls on about one thread). The
  warm-up's parallel rows (model build, test universe) keep their wall limit (lost parallelism
  shows there and instructions do not see it); peak memory always keeps its limit. Only a row
  whose every paired count, on both sides, is whole and covers its call (TLS-130: no PMU
  `<not counted>`, each kind's running % summed over the PMUs at least 100, no truncation
  allowance) and whose cycles per instruction are within x1.15 (in the rounds on every pair,
  on a warm-up row on its flipped passes' mean, as its other ratios) is judged so; any
  other CLOCK row keeps its CPU and wall failures, saying why. A `CPI` excess never waives:
  more cycles per instruction is a memory-stall regression's shape. The count is user-mode
  only, so a CLOCK row's kernel time is not judged. Fewer instructions pass, and either clock
  direction counts as CLOCK. The owner confirmed these boundaries (q-20261128T122111-e14ba52e).
  The verdict lists every row judged on
  instructions with the CPU (and wall) ratio it did not judge (`JUDGED ON INSTRUCTIONS`);
  speed.json has them in `clock_judged`, each row's way in `clock_judgment`. Open task TLS-143:
  probe and fix a loss inside a counted row under the coverage band (multi-threaded calls sum
  their running % to 110-125, so the % rule does not see it).
  **It is Linux only (it reads `/proc`):
  on the Windows machine every full `cdo-gate` run FAILS unless given `--no-speed`**
  (an `--only` subset never runs it).
  **Instructions (TLS-83):** each timed call also counts user-mode instructions (`perf`,
  attached to the server tree). The build's ratio held within about ±0.1 % (one 0.8 % jump in
  12 builds; n = 6), where a two-pass CPU reading resolves about ±8 %; two CPU readings of
  one pair can differ by about ±12 % (rules of thumb from pooled runs, not calibrated bounds).
  The verdict lines show the instruction ratio; the PASS/FAIL line (quoted by cdo-gate's
  summary) gives the build's and the round total's. Over x1.02 on a judged row is an
  ADVISORY, never a failure, except on a CLOCK row (above, TLS-168), where it is the limit.
  Making it fail elsewhere is an open owner question (note `docs/superpowers/notes/2026-11-18-
  tls83-speed-resolution.md`). They miss memory stalls and lost parallelism, so CPU and wall
  keep their limits on every row without a CLOCK label, and the warm-up's wall and memory keep
  theirs on every row. **A CHANGELOG quotes** an instruction ratio as work ("instructions x0.93"), never
  as "N % faster"; a CPU or build ratio only when two independent runs agree within ±12 %,
  quoted as their combined value ±6 %.
  `--no-speed` skips it and prints that speed was not checked; a tree that lands without
  it must say why. On master with no edits it times HEAD against HEAD's first parent
  (the merge base would be HEAD itself). Measured 2026-11-09 (Linux,
  22 cores): the timing 178-301 s (505 s with every core busy elsewhere); round 4's
  slowdown fails it at x2.1, master against itself passes at x0.94-1.06. The whole
  gate with it: ~1,300 s on 2026-11-09 (test build 243 s, speed 203 s, then the lanes
  853 s), and ~935 s on a second run the same day with the test build fresh (speed 178 s,
  the lanes 756 s), against 834-910 s without it.
- **The pre-commit hook trusts only a gate that ran in the Snapdragon's gate container or on
  GitHub (TLS-299, TLS-412).** A green
  remote run (`ALSEM_REMOTE_GATE=1` or `gh`, with its TESTED receipt) writes a stamp of the tested
  tree (stored at `git rev-parse --git-path gate-stamp`), and only when the tree did not
  change during the run, after its PASS line; a `task`/`task-affected`/`all`/`test` run first
  of all removes a stamp for its own tree (TLS-261). The hook skips its golden run only when
  the commit's staged tree is IDENTICAL to such a stamp; partial staging or any later edit
  runs the goldens as before. A local run's pass never skips them. `fmt` and the coverage
  check never skip.
- **`ci-steps test` and `check-goldens` run on cargo-nextest; `cdo-gate` does not.**
  Measured 2026-10-18 (warm, same test counts): the whole suite 46–50 s on nextest
  against 81–104 s on `cargo test`, the golden targets 27–31 s against 64–80 s. On
  `cdo-gate` nextest was slower (97–112 s against 72–84 s): it runs one process per
  test, and `program_resolve_harness` rebuilds its shared CDO context in each. Install
  it once with `cargo install cargo-nextest --locked`; the scripts refuse to run without it.

**Do not pipe a long-running gate/test through `| tail`** (e.g. `bash scripts/cdo-gate … | tail`): the pipeline's exit code is `tail`'s, not the command's, so a FAILURE reads as success. Redirect to a log file and `grep` it, or run it with `run_in_background` and read the output file. **Read `ci-steps`' verdict, its last line** (TLS-261): `ci-steps: PASS (<m> steps)`, `ci-steps: FAILED (<n> of <m> steps: <names>)`, `ci-steps: FAILED (stopped ...)` or `ci-steps: VOID at '<step>'`. A run goes on after a failed step, so a later step's green test summary is no pass (ENG-490).

**Flow timings (TLS-374).** A lane marks each phase of a card with `scripts/flow-mark <card> <phase>
start|end` (one JSON line in `/work/.al-sem/flow-timings.jsonl`, where `land` writes its own rows). The
phases: `plan`, `wait-build` (waiting for a build turn), `build` (a cargo turn), `gate` (the whole gate
step, a local fallback included), `review`, `fix`, `ba`, `speed`, `presubmit`, `wait-land` (handed over
until landed). With `FLOW_CARD=<card>` in the gate's environment, `remote-gate` marks `laptop-gate` (its
attempt there, rc = its exit; left open when a group kill stops it) and `wait-gate` (the gate
container's queue, until the run's first line) itself; do not mark those by hand. A failed mark only
warns. The log must be a plain file with one name (no hard link) outside any git work tree.
`scripts/flow-mark report <card>` prints
the minutes per phase; by hand, a card's events per phase (torn lines skipped):
`jq -Rc 'fromjson? | objects | select(.issue == "TLS-374")' /work/.al-sem/flow-timings.jsonl | jq -s 'group_by(.phase) | map({(.[0].phase | tostring): length}) | add'`.

## Running

There is no `--no-lsp` flag — `clap` rejects unknown flags outright. LSP server mode is
the default whenever `--project` is *not* given; passing `--project` alone switches to
CLI mode (index-and-report, or `--analyze` for the quality-diagnostics report). `--lsp`
forces LSP server mode at top precedence (it overrides `--project`, always starting the
server). `--analyze` without `--project` is a hard error. Other flags: `--no-watcher` (disable the file
watcher; rely on LSP change notifications instead), `--no-telemetry` (see `docs/telemetry.md`).
See `src/main.rs`'s `Args` (clap derive) for the authoritative flag list.

### The dependency IR cache (ENG-110) and measurements

`alsem`, `aldump` and `al-call-hierarchy` keep the parsed IR of every dependency package in
`~/.cache/al-ch-snapshot-cache/ir/<binary key>/` (Windows: `%LOCALAPPDATA%\al-ch-snapshot-cache\ir\`). `alsem batch`
uses it too, its parent and workers (TLS-116): the batch write check makes and snapshots the text
and IR cache folders, then refuses any job write in, above or hard-linked into them. **The key is the running binary's bytes**, so each new build starts cold: its first
CDO run fills ~144 MiB (one-shot `analyze`: ~x1.035 instructions of a cache-off run), every
later run of the same binary is warm (~x0.53). Spec:
`docs/superpowers/specs/2026-11-18-eng110-ir-cache-design.md`.
- **Binaries run directly use the cache by default**: `scripts/profile`, `bench_ab.py`, a
  hand `aldump`/`alsem` probe, the installed `~/.al-sem/bin/alsem`. So the first run of a
  build measures a cold fill and the later runs a warm cache. **A measurement sets
  `ALSEM_IR_CACHE=off`, or states which state it measured** (cold: a fresh
  `ALSEM_IR_CACHE_DIR`; warm: one filled first). `cdo-speed` (and `cdo-before-after`, through
  its `child_env`) judges with the cache off and reports IR rows apart; `scripts/ir-cache-
  acceptance` measures all four states.
- Tests never use it: `.cargo/config.toml`'s `[env]` sets `ALSEM_IR_CACHE=off` for every engine
  a test spawns (an explicit value wins), and in-process test binaries never install it.
  cdo-gate turns it on in `output_cdo` (and VERIFY in `output_cdo_impact`) and fails a phase
  whose report shows no cache use or a refusal (`scripts/ir-cache-report-check`).
- Switch and diagnostics: `ALSEM_IR_CACHE=on|off`, `ALSEM_IR_CACHE_DIR`, `ALSEM_IR_CACHE_VERIFY=1`
  (every hit parsed again and compared), `ALSEM_IR_CACHE_REPORT=<file>` (a start and an end line
  per process, with counters).
- **Windows (TLS-117): only a STAMPED binary has a key.** No path names the running image
  reliably there, so the key checks a candidate file against what runs (the loaded module's
  canonical read-only content, plus a data-digest slot that `alsem-stamp` writes after linking).
  Every `cargo build`/`cargo test` binary is unstamped: no key, the cache off, the report line
  `"ir_cache": "unstamped"` (which `ir-cache-report-check` passes). Stamped binaries come from
  `scripts/install-windows.ps1` (build, stamp, verify, copy to `~/.al-sem/bin/` and `-LspDir`)
  and from the release workflows' stamp step. The cache folders must be private (owner and DACL
  rules from the volume root down) on a local NTFS drive; otherwise the IR cache is off and the
  text cache keeps owned text. **On by default on Windows since 2026-11-25** (the owner's
  acceptance passed; `ir_cache::DEFAULT_ON`), with the narrower guarantee the owner accepted (a
  stamped exe damaged in its writable data and swapped for a pristine copy in the milliseconds
  before the key; the design note's section 1). `ALSEM_IR_CACHE=off` turns it off. A check that a binary really
  makes a key is `ir-cache-report-check --require-key` (it fails `unstamped`). Design:
  `docs/superpowers/notes/2026-11-21-tls117-windows-image-key.md`.

## Prerequisites

- Rust 1.96.0 (pinned in `rust-toolchain.toml`; rustup installs it on the first build)
- `python3` (standard library only; no pytest since TLS-230): `ci-steps`' `gate-env` and
  `gate-inert` steps, and several gate scripts
- **Windows:** the MSVC toolchain (`x86_64-pc-windows-msvc`) with its C compiler (the grammar
  and a few C dependencies are compiled by the `cc` crate, which calls `cl.exe` directly). No cmake and no MSBuild are needed since TLS-121 (gzip moved
  from zlib-ng to the pure-Rust zlib-rs). Two snags the owner hit on older trees, both from
  zlib-ng's cmake build: cmake 3.29 has no `Visual Studio 18 2026` generator (an older tree
  builds with `CMAKE_GENERATOR="Visual Studio 17 2022"`), and MSBuild's file tracking fails
  with `FTK1011` on a long checkout path. If any Windows build step fails on a path that is
  too long, a short target folder fixes it: `CARGO_TARGET_DIR=C:\t`. git's own checkout of
  the repo fails on a long path ("Filename too long": 169 characters did, 82 did not) unless
  `git config --global core.longpaths true` is set (or the checkout path is kept short).
- tree-sitter-al grammar (currently **v5.4.0, `main` at `3752d75d`**, see the Grammar
  section — the package version did not move for 463 commits before v4.5.0, many of them shape changes): a plain, gitignored clone of
  `SShadowS/tree-sitter-al` at `tree-sitter-al/`, on its `main` branch. **It is NOT pinned
  and NOT a submodule** (it was one until 2026-10-03). Local builds and CI both build
  against `main`, so they always use the same grammar.
  - Set it up once: `git clone https://github.com/SShadowS/tree-sitter-al` at the repo root.
    Update it with `git -C tree-sitter-al pull`.
  - **When `main` moves, the build stops on purpose, locally and in CI alike**:
    `crates/al-syntax/build.rs` compares `node-types.json` with the committed
    `node-types.sha256` and panics on a mismatch. Do the steps in the `grammar-upgrade`
    skill (it sat 3 releases behind for 4 days once and left CI red the whole time).
  - **Git worktrees have no grammar clone** (it is gitignored). Set `TREE_SITTER_AL_PATH`
    to the main checkout's `tree-sitter-al/` — the `al-syntax` build script falls back to
    `../../tree-sitter-al` (relative to `crates/al-syntax`) when the env var is unset,
    which resolves only in the main checkout.
  - **A new worktree builds everything cold.** `scripts/seed-target <worktree>` first
    makes its `target/` a copy-on-write copy of the main checkout's (seconds on btrfs;
    cold, as before, where reflinks fail). The first test build then took 94 s against
    146 s cold (2026-11-11, `docs/superpowers/notes/2026-11-11-warm-deps.md`).
  - Removing a worktree: worktrees created while the grammar was a submodule make
    `git worktree remove` FAIL ("working trees containing submodules cannot be moved or
    removed") — verify the tree is clean/merged, then
    `rm -rf <worktree-dir> && git worktree prune`.
  - `.claude/` is gitignored EXCEPT `.claude/commands/` (project slash commands are
    versioned — they encode project doctrine, e.g. `/triage-wave`). Skills still exist
    only in the MAIN checkout — from a worktree, reference skill scripts by absolute
    main-checkout path (e.g. `U:/Git/al-call-hierarchy/.claude/skills/...` on Windows,
    `/work/alsem/.claude/skills/...` in the kraken container).
  - `core.hooksPath` must be the ABSOLUTE path of the main checkout's hooks folder:
    `git -C /work/alsem config core.hooksPath /work/alsem/scripts/git-hooks` on Linux,
    `git -C /u/Git/al-call-hierarchy config core.hooksPath /u/Git/al-call-hierarchy/scripts/git-hooks`
    on Windows (Git Bash). It is shared by every worktree, so a commit made FROM a
    worktree runs the MAIN checkout's copy of the hook, not the worktree's own (a
    relative `scripts/git-hooks` would run each worktree's own copy, an old one
    included). A hook edit only takes effect once it lands there, so testing an edit
    from the worktree that authored it does not exercise the copy that will actually
    run. The operator also writes `<git common dir>/alsem-designated` (`main=`,
    `land-worktree=`, `land-grammar=`, TLS-299); without it the hook trusts no stamp
    and merge-and-push and land refuse.

### Windows build and install

Settings for a native Windows build:
`TREE_SITTER_AL_PATH` at the commit named above (the build stops on a grammar hash mismatch),
and a short `CARGO_TARGET_DIR` such as `C:/atw` if a build step fails on a long path.
**Install with `scripts/install-windows.ps1`** (Windows PowerShell 5.1 or pwsh 7;
`-LspDir <dir>` for each LSP package folder): it builds `alsem`, `aldump` and `al-call-hierarchy`
with `release-ship`, stamps them with `alsem-stamp` (TLS-117: an unstamped Windows binary gets no
IR cache key), verifies each, and copies them to `~/.al-sem/bin/` and the LSP folders, refusing
to overwrite a running binary. A binary copied by hand from `target\` is unstamped: it works,
with the IR cache off.

### In a kraken tentacle (server1)

`.kraken/` runs al-sem remotely; `/work/src` holds the grammar and the CDO baseline
(`/work/src/cdo-baseline`). BC there is a **BC 28.4 on Linux sidecar**, reached as
`http://bc` (instance `BC`) through `bc-dev` in `.mcp.json`.
- **It is for checks and probes.** An engine fact recorded as "measured on BC 28" is still
  confirmed on a Windows Cronus: the image's `KNOWN-LIMITATIONS.md` lists real differences
  (RDLC, ICU collation, the hub test runner's resets).
- **Start it** with `kraken siphon start bc --no-wait`, then `kraken siphon status bc` until
  ready. A cold BC takes about 3 minutes, longer than the Bash tool's 120 s default. It
  stops itself after a quiet spell.
- While server1 is closed for us, the slot hook refuses `kraken siphon start` and `reset` and ssh by
  hand to it (TLS-494); the NUC stays open.
- **Ask the owner for what you cannot fix yourself** (a BC restart, memory, network, config,
  access): `kraken coord ask --to owner --kind <bc-restart|resource|network|config|access|other>
  [--target <x>] [--task <id>] "<what and why, at most 300 chars>"`. Keep the id it prints and
  check it with `kraken coord question <id>` at the start of each sweep (`answer` is null while
  open). Do not file it again. Nothing tells you when the owner answers: the answer is only
  written to coord, and `coord questions` / `coord overview` simply stop listing it.
- **How answers to your kraken requests are marked** (owner, 2026-11-23). kraken, the owner's
  coordinator, answers some requests itself on the owner's behalf:
  - `[kraken, from the mantra; owner may overrule] ...` is kraken's design call from
    `/coord/owner/design-mantra.md`. Act on it as settled. If the owner later overrules it, follow
    the owner.
  - `kraken: ...` or `Noted` is kraken's own work, such as a restart, an install or a relay. It is
    not an owner decision.
  - `Owner: ...` is the owner's own words.

  Secrets, money, pushes not covered by a standing yes, and new capability always go to the owner.
- **A timed run that overlaps a host suspend is VOID** (owner rule, 2026-12-01). server1 is a laptop, suspended ~30 min when carried, 2-3 times a week; every suspend is logged in `/coord/host/sleep.jsonl` (read-only, UTC). Re-run such a gate, landing, speed or perf check, timed-out test or benchmark; never score it, report it as a failure or file it as flaky or slow. When a run fails on time, check that log first (TLS-190 makes the scripts read it).
- **A stack snapshot of a running process** (a hung or slow engine, where samply cannot attach)
  is taken with `gdb -p <pid> -batch -ex 'thread apply all bt'` (gdb is in the image since
  TLS-85). Frames have names only in a build with symbols: `profiling`, `cdo` or dev.
  `release-fast` and the installed `alsem` strip them, so their stacks show addresses.
  - Attaching to a process gdb did not start needs the host's `kernel.yama.ptrace_scope` at 0.
    Check it with `cat /proc/sys/kernel/yama/ptrace_scope`.
  - server1 was set to 0 host-side on 2026-11-16. Like `perf_event_paranoid` and
    `perf_event_mlock_kb`, it resets on a server1 reboot: ask the owner (`--kind config`) when it
    reads 1 again.
  - The process stops while gdb reads it. Never take a snapshot during someone's timed run.
- **Lint the GitHub workflows** with `actionlint` (no argument: every `.github/workflows/*.yml`)
  before committing a change to one. actionlint 1.7.12
  and shellcheck 0.11.0 are in the image since TLS-282 (pinned, checksum-checked), and actionlint
  runs shellcheck on every `run:` block. CI does not run it.

### On the Snapdragon (the arm64 laptop, once kraken-alsem has moved there)

- `ci-steps all` refuses there. Use `ci-steps task` (or `untimed`); `clippy-windows`, the x86
  build and `perf-bounds` run in GitHub CI.
- Land only with `scripts/land --gh-ci`. A landing that changes `.github/workflows/ci.yml` goes
  through a GitHub pull request that the owner merges (TLS-324).
- **The Snapdragon may judge speed (TLS-323, TLS-348, the owner's yes on 2026-12-14, question
  q-20261214T084951-d399de5f):** master's `scripts/timed-hosts` has an `open` entry for it
  (`host:snapdragon`, floor 13 GB free before a timing, 4 build jobs, cores 0-11).
  `scripts/cdo-speed --timed-host` says whether that entry is in force, or why not. The trial data
  are in `/work/.al-sem/tools-notes/tls323/fault-runs.md`.
  - Only `cdo-speed` times there. It holds the machine's gate still while it measures.
    `cdo-slot run --timed` and `ci-steps perf-bounds` stay refused, and `cdo-before-after` compares
    outputs without seconds (TLS-327).
  - **A product landing needs a speed PASS for exactly its tree** (or the owner's yes for that tree,
    TLS-330); `land` and `merge-and-push` ask for that proof. `--no-speed=<reason>` is only for
    landings without product code (tooling, docs, test data).
  - Its speed check does not catch, on their own rows, a slowdown confined to the model build or the
    test universe: TLS-347 (open) measures that and proposes limits.
  - Changing the entry in any way (state, floor, jobs, cores) needs the owner's yes for exactly that
    tree (TLS-330).
- `ALSEM_REMOTE_GATE=gh` (what lanes use) runs the gate on GitHub; `=1` goes over ssh to the
  gate container on the same machine. The receipts of both are trusted; a local run is not.
- **Build and test on server1 with `scripts/build-host run -- <command>` (TLS-414).** It sends the
  working tree as it is (uncommitted and new files included, ignored ones not) to server1 over ssh and
  runs the command there in the lane's own warm worktree, with the tree's grammar. Output streams here
  and is kept in `/work/.al-sem/build-host/runs/<run>/`; `--fetch <path>` brings a file back; the exit
  code is the command's, 75 when nothing ran, or 74 when it passed but a --fetch
  file is missing or incomplete. `--cdo` sets `CDO_WS` and takes server1's own CDO
  lock. At most 2 runs at once, one per lane. `scripts/build-host status` says what is free.
  - Its results are evidence for you, not for a landing: no gate record, stamp or presubmit record.
  - Never a timed run there, and never `land`.
  - The NUC is a second build machine, one run at a time, nothing timed and no tooling tests. It may
    hold private code (owner, 2026-12-23). `run --any` takes it when it is free first; `run --nuc`
    builds or tests only there; `run --cdo --nuc` runs against CDO there, with the binaries that a
    `--nuc` build left on it. `--any` and `--nuc` scan the tree they send, uncommitted and new files
    included, so private text (private names, question files) goes there only with `--cdo --nuc`.
  - Build a copy of the crate (a `git archive` of a base) only into a CARGO_TARGET_DIR of its own that starts empty, wherever the copy sits; never seed it from the other side's target. Built into the lane's target/, or into a seeded one, the copy shares the head's cargo records: `git archive` gives its files old times, and a build says "Fresh" and keeps the wrong binary (TLS-439). Before the command, build-host removes any record of a workspace crate that names a copy's sources, and warns about a copy under target/; it cannot see a seeded folder.
- "OUT OF MEMORY" from a gate means: run it again. Never score it as a test failure.
- Memory: our container 19 GB, the gate container 10 GB, neither with swap. `land` and the CDO
  slot start only with 13 GB free there (20 on a machine with 24 GB or more). **During another
  session's landing or CDO run no lane builds in our container**: the scripts refuse it with
  `ci-steps: NOT RUN`, exit 69 (TLS-325). Send the gate to GitHub with
  `ALSEM_REMOTE_GATE=gh`, and builds and tests to server1 with `scripts/build-host run`.
- Never compare absolute times or memory from server1 with the Snapdragon's.

## Architecture

This repo is **one engine, two consumers** — not two independent pipelines. The
whole-program semantic graph (`src/snapshot/`, `src/program/`) is the ONLY
resolution engine; the LSP surface below is a direct CONSUMER of its resolved
output, not a second, tree-sitter-only pipeline running in parallel. (It used to
be two: a legacy `graph.rs`/`indexer.rs`/`parser.rs`/`handlers.rs` pipeline built
its own naive call graph independently of the program engine. That pipeline was
deleted at the T3 LSP-migration arc's capstone task, licensed by a differential
harness that proved parity-or-improvement against real BC source — see
CHANGELOG's `Removed` entry for the deletion evidence and the harness's CDO
results.)

**Consumer 1 — the LSP surface** (call hierarchy / code lens / diagnostics the editor sees):
```
AL Source Files + .alpackages → snapshot::snapshot_workspace (AppSetSnapshot)
    → al_syntax::parse per file → program::build + program::resolve::full::
    resolve_full_program → lsp::snapshot::LspSnapshot (decls_by_file / edges_by_file /
    event_edges — the O(1) query surface, built directly from the resolved graph)
    → LSP Server (server.rs) ← lsp::updater::spawn_updater (background incremental
      rebuild, fed by the File Watcher (watcher.rs) + didSave)
    → Request Handlers (lsp::handlers: prepare/incoming/outgoing; lsp::lens: codeLens;
      lsp::diagnostics: compute_all; lsp::custom: dependencyDocumentSymbol /
      eventPublishersInFile / eventReferenceAtPosition / fieldProperties / actionProperties)
    → LSP Responses
```
Every module above lives in `src/lsp/` (a library module) so
benches/tests can build a snapshot and query it in-process; `main.rs` re-exports `lsp`
(alongside `config`/`telemetry`/`analysis`) so the binary-only modules (`server.rs`,
`watcher.rs`) keep using it unchanged.
The server also answers `al-call-hierarchy/{explain,prove,digest,queryEffects,queryTouches,
engineStatus,engineRefresh}` as a CLIENT of the context server's engine child (Consumer 3,
`src/lsp/engine.rs`), never with an in-process model: off the main loop, the child started
on the first such request.

**Consumer 2 — the CLI / `aldump`** (whole-program call-graph resolution, the moat):
```
Workspace + .alpackages → snapshot::snapshot_workspace (AppSetSnapshot, identity-verified
    source roots per app) → al_syntax::parse per file → program::build (ProgramGraph:
    nodes + app-qualified identity + topology index) → program::resolve::full::
    resolve_full_program (the fresh, clean-room edge resolver — no L3 oracle) → Histogram
    (taxonomy'd edge counts) + per-edge Route report
```
Driven via `aldump --program-call-graph-stats <workspace>` (the north-star metric command)
or consumed by `src/engine/gate` (the `analyze` CLI).
**`alsem analyze`'s detectors (`src/engine/l4`/`l5`) read the program engine's call
resolution** (B3 Phase A, `docs/superpowers/specs/2026-10-04-compact-graph-core-design.md`
§7): `src/program/model/program_calls.rs` (`attach_program_calls`) converts the resolved
edges into the model's call shape and returns the model (`Model`) with them in
`calls`, and since engine-switch S4 also the event graph in `events` (from the program
engine's subscription inventory, `program::model::events`). Since S9.6 both are
mandatory: the assembly entries return `ModelRows`, which only `attach_program_calls`
turns into a model, so no consumer can see a model without calls. The model (body facts, objects,
routines) is assembled from the program engine's parse (S2a/S2b). The r4/r4f detector
goldens use the same path (`assemble_and_resolve_workspace_with_program_calls`).
**Since engine-switch S6 every single-app consumer builds the same program-backed model**
(`program_calls::assemble_and_resolve_workspace_program`): `alsem prove`, `digest`,
`fingerprint`, `diff`/snapshot, `events fanout`/`chains`, `policy check`, `query`, the
HTML report, `compute_analyzer_diagnostics`, and `aldump`'s `--r3a1/2/3`,
`--r4-findings`, `--r4f-*` modes. **Since S7 the cross-app path is the program engine
too**: `program_calls::assemble_and_resolve_cross_app_program` builds ONE model of the
workspace plus the dependencies it requires (`FULL` profile; each dependency body
resolved from its own app, `ProgramContext::resolve_dependency_bodies`), and
`capability_cone::build_cross_app_base`, the R3a-4 artifacts
(`dep_artifacts_from_model`), `project_r3a5_cross_app`, `project_r4_findings_cross_app`
and `aldump --r3a4/--r3a5/--r4-findings-cross-app` all read it. With no dependency,
cross-app mode reports exactly what single-app mode does (a contract test).
**Since S8 `alsem analyze` is cross-app by default** (`--single-app` keeps the
workspace-only model). The cross-app model holds only the dependency code the
workspace demands (`program::resolve::demand`), one detector-context builder serves
both modes, and the cone follows every resolved call that dependency code makes
(object runs and calls between dependency apps included). The combined graph (solver,
detector traversals) still takes workspace callers only. **S9 deletes L3**: S9.6
removed every test, golden and `aldump` mode that measured L3 itself (`--l3-*`,
`--b3`, `--r2-5a-merged-index`, the `tests/l3` suite), then the engine. Spec:
`docs/superpowers/specs/2026-10-06-engine-switch-design.md`; plan:
`docs/superpowers/plans/2026-10-07-engine-switch-s9.md`.

**Consumer 3 — the context server** (`alsem mcp`, for AI agents). A resident engine that
answers `explain` / `prove` / `digest` / `query` from a kept model instead of rebuilding
per call. Design, review history and as-built notes:
`docs/superpowers/specs/2026-11-01-context-server-design.md` (read it before changing any
part). The pieces:
- `src/mcp/`: the MCP front end (stdio JSON-RPC, tools `alsem_*`). Each call is turned into
  the CLI's own argv and parsed by the CLI's clap inside the engine child — never a second
  implementation of a command. Answers equal the CLI's stdout byte for byte (contract tests).
  `src/mcp/pool.rs` (workers, children bound, cancel, output folder) is shared with the LSP
  front end (`src/lsp/engine.rs`, design §9), which spawns the `alsem` binary next to
  `al-call-hierarchy` (or `engine.executable` in `.al-sem.json` / `~/.al-sem/config.json`).
- `src/engine/host/` + `src/wire/`: the engine child (`alsem engine-host`, hidden) and its
  front end (`EngineFront`). The engine runs in a child process because `release-ship` is
  `panic = "abort"`; the protocol, frame limits, backoff and the private output folder live
  here. `alsem engine-ask -- <argv>` is a one-shot front end for tests and probes.
- `src/engine/resident/`: the kept revision, `ensure_prepared` (artifacts filled in
  dependency order, per-key generations), the input manifest and freshness check.
- `src/program/session/`: incremental model refresh per change type (B body / S declaration
  / F file / P package), with retained per-file parses, resolutions and raw rows; every
  change type must give the same model as a cold build (the session tests compare).
  Measure it with `aldump --session-refresh <workspace-copy> --verify` (it EDITS the
  workspace, so only on a copy).
- Memory (owner decisions 2026-11-02 and 2026-11-03): the default keeps everything, ~4.7 GB
  RSS on CDO after one ask of each kind, ~6.0 GB with stage 5b's cone and tree stores after
  an edit (budget 8 GiB cross-app, 6 GiB under `--low-mem`, 2 GiB single-app). `--low-mem` (on
  `engine-host` and `mcp`) keeps no dependency syntax trees between revisions: ~3.7 GB, and
  a declaration-level (S) refresh costs +1.2–1.4 s to parse them again. After an `events
  table` ask, every refresh costs +~3 s (the inventory parses the dependency trees again;
  they are not kept; ENG-167, one run of each kind on 2026-11-27). Run the session
  tests in both modes (`program::session::workspace::tests::{default_mode,low_mem}`).
The installed copy used by Claude Code is `~/.al-sem/bin/alsem` (registered as the `alsem`
MCP server); it does not update itself — rebuild and copy it after the server changes.

**Rules that live in modules** (find the files by name; the code is the tour):
- `src/program/model/global_triggers.rs` is the ONE decider for "does the global database
  trigger run for table T on insert/modify/delete/rename" (`alsem events table` and ENG-201's
  explain/prove/query effects read it). Its inventory (`src/program/model/table_events.rs`,
  `model.events.tables()`) is built only under the declared need `ViewNeeds::table_events`;
  reading it without the need panics. `alsem events table <ws> --table T…` (MCP
  `alsem_events_table`) answers what runs on a table's record operations.
- `src/state_paths.rs` is the one place that knows both the current and pre-rename
  per-user state locations. **Read it before touching any `~/.al-sem/` path** — the
  read-fallback is what keeps an install that predates the 2026-08-07 rename working.
  `config.rs` reads `~/.al-sem/config.json` and `.al-sem.json`, falling back to the
  pre-rename `.al-call-hierarchy` spellings.
- `src/engine/l4/effect_query.rs` (`DbEffectQuery`): **read its module doc BEFORE building
  anything on it** — it states which question this substrate answers and which one
  `cone_derived.rs` already answers better (physical-table WRITES), so a second answer to
  the same question is not built.
- `src/program/impact_graph/` is the may-execute call graph behind `alsem graph` (JSONL,
  schema `al-sem.callgraph`), read by bc-dev-mcp's test selection. Its contract (hubs,
  `hiddenCallers`, pruning) is in `docs/superpowers/specs/2026-10-13-callgraph-export-design.md`;
  change the schema only together with bc-dev-mcp's parser.
- `src/program/model/` (`Model`, `ModelRoutine`, …) is built only by
  `program_calls::attach_program_calls`. Every graph build states a `BuildProfile`
  (`src/program/profile.rs`); there is no default.
- `src/lsp/custom.rs` holds the `al-preview://` URI parser (`parse_al_preview_uri`), also
  used by `lsp::handlers`'s ABI-symbol URI minting.
- `src/lsp/lens.rs`/`diagnostics.rs` share `routine_complexity_ir` and
  `is_framework_invocation_attribute` with `analysis.rs` (the `--analyze` metrics).
- `src/language.rs` holds legacy tree-sitter S-expression queries
  (`DEFINITIONS`/`CALLS`/`EVENT_SUBSCRIBERS`/`VARIABLES`) that are dead code (zero call
  sites). Keep them: `tree-sitter-al/queries/highlights.scm` and `tags.scm` (editor syntax
  highlighting, a separate consumer) still reference the same grammar node names.

**`crates/al-syntax`** is the **only** crate that touches tree-sitter: FFI grammar
binding (`language.rs`), the generated raw vocabulary + typed CST (`raw/generated/`),
the CST→IR lowerer (`lower/mod.rs`), and the owned AL syntax IR (`ir/`) every consumer
above builds on. See the Grammar section below.

**Testing:** Integration tests are consolidated into **umbrella crates** — one
`tests/<dir>/main.rs` per domain (`tests/{gap,cli,l2_ir,temp_state,r25_abi,r3,r4,lsp,tooling}/`),
each a single link target whose `main.rs` lists its members as `mod` items;
a test whose subject is a script under `scripts/` goes in `tooling`, never in `cli`
(any `cli` edit relinks the binary cdo-gate's output phases run; TLS-238);
`program_resolve_harness`, `perf_bounds`, and `differential` remain standalone
top-level `tests/*.rs` crates. Run one member module with
`cargo test --test <umbrella> <member_stem>::` (libtest module filter).
`tests/common/{cdo,regen}.rs` are shared helpers — `cdo.rs` gates CDO-workspace
tests, `regen.rs` gates golden-regeneration paths; each umbrella's `main.rs`
hoists the needed include ONCE (`#[path = "../common/regen.rs"] mod regen;`),
and members reach it via `use crate::regen;`/`use crate::cdo;`. The `cli`
umbrella additionally owns `ENV_LOCK`/`env_guard()`, which serializes the
process-global `std::env` mutation in the `cli_a_*` differentials.
`scripts/cdo-gate` runs the full CDO-gated suite with `ENFORCE_CDO_WS=1` (see
Testing Philosophy & Goldens below).

**Core Patterns:**
- **String interning** (`string-interner`): All symbol names deduplicated for memory efficiency
- **Parallel parsing** (`rayon`): files are parsed concurrently via `par_iter` on a
  dedicated pool (`crate::big_stack::big_stack_pool`, sized for the `al-syntax`
  lowerer's recursion — see `src/snapshot/parse.rs:84-95`). There are **no**
  thread-local parsers: `al_syntax::parse` constructs a fresh
  `tree_sitter::Parser` and calls `set_language` per file
  (`crates/al-syntax/src/parse.rs:11-14`). Reusing a parser per worker thread was
  measured and dropped (TLS-67, 2026-11-15): parser setup is ~0.015% of parse + lower on CDO,
  and a warm reused parser showed no reliable 1% gain (pack-cache spec §17.5).
- **Incremental updates** (`notify`): Only re-parse changed files

## Performance Targets

Measured by `cargo bench -p al-sem-benches --bench lsp_pipeline` (Criterion; `benches/lsp_pipeline.rs`,
rewritten for the engine-backed LSP surface at T3 Task 16) against a deterministic
synthetic corpus (`tests/perf_support/`) — 1000 codeunits with real cross-file call
fan-in/fan-out for the query rows, exercising `LspSnapshot`/`lsp::handlers`/
`lsp::updater` (no legacy `Indexer` involved — that pipeline is deleted, see
Architecture above). An optimized-build-only CI gate (`tests/perf_bounds.rs`, built with
`release-fast` since TLS-09) asserts every
operation stays within 3x its target on every PR (rung 1/rung 2 additionally carry a
corpus-relative bound — see that file's own doc), so an order-of-magnitude regression
fails loudly even though the day-to-day numbers have wide headroom. Re-run the bench for
current numbers; do not quote old ones.

| Operation | Target |
|-----------|--------|
| `build_full` (100 files) | < 500ms |
| `build_full` (1000 files) | < 2s |
| `prepare` (prepareCallHierarchy) | < 1ms |
| `incoming` (1000-file graph, 999-way real fan-in) | ~25ms — see note below |
| `outgoing` (1000-file graph) | < 1ms |
| `compute_all` (diagnostics recompute, 1000-file event-bearing graph) | 50ms (architectural — see footnote below) |
| Incremental update, rung 1 (body-only edit, 1000-file graph) | 100ms (real-CDO-workspace re-measurement) |
| Incremental update, rung 2 (signature-change edit, 1000-file graph) | ~1.5s (real-CDO-workspace re-measurement) |

**Every rung-1/rung-2 save additionally pays `compute_all`'s own cost** — `server.rs`'s
`on_swap` runs the full diagnostics recompute after EVERY snapshot swap, including a
single-file rung-1 body edit, so the real per-save latency a user experiences is
rung-N's own number PLUS `compute_all`'s row above. `compute_all` used to carry a real O(decls × event_edges)
quadratic cost (found and fixed in a t3 whole-branch review pass — see
`src/lsp/snapshot.rs`'s `LspSnapshot::publisher_fanout` doc); the numbers
reflect the fix, measured on an event-bearing corpus (`tests/perf_support/`'s
generator now declares 2 publisher/2 subscriber routines per file specifically so this
cost is never accidentally measured against an all-zero `event_edges` population).

**`incoming`'s target moved from the legacy pipeline's sub-microsecond number to
~25ms — this is architectural, not a regression.** The legacy `graph.rs` stored a
byte range per call site at index time and served it directly (O(1) per caller).
`lsp::handlers::incoming` deliberately re-derives every distinct caller's position
LIVE from that caller's OWN current file text (a fresh `LineTable` per caller) —
never serving a stale stored witness span, a correctness rule the live engine holds
that the legacy pipeline did not. For a 999-way fan-in that's 999 real per-file text
scans: genuinely O(distinct callers), a different complexity class than
`prepare`/`outgoing` (whose cost doesn't scale with fan-in). 20ms is still
editor-imperceptible for a "who calls this" panel.

## Grammar (tree-sitter-al v5.4.0, main `3752d75d`)

**Current reality:** the grammar is **v5.4.0** by `tree-sitter-al/package.json`, and the
committed `node-types.sha256` matches `main` at **`3752d75d`** (2026-12-14, PRs #53-#55 after
the v5.4.0 tag). `main` changes shapes without moving the package version. **The package
version is NOT a grammar identity any more** — name the commit. What each bump moved is in
CHANGELOG.md.

**Measure a grammar bump on BOTH sides — neither outcome is a rule.** A bump can move zero
test outcomes or several goldens. Run the full suite on the old grammar and the new one and
diff the per-test outcomes; that is the only way to attribute a moved golden to the grammar
rather than to whatever else is in your diff.
Nothing pins the grammar commit: local builds and CI (`.github/workflows/ci.yml`) both use
`SShadowS/tree-sitter-al` `main`, so a grammar change surfaces on the next build rather than
silently drifting. `crates/al-syntax` is the **only** crate
that links tree-sitter or walks its raw CST — every other consumer (`src/lsp/snapshot.rs`,
`src/program/body` and everything layered on it, `src/program/resolve`) reads the owned
AL syntax IR that `al-syntax`'s lowerer (`crates/al-syntax/src/lower/mod.rs`) produces.

Upgrading the grammar, and the notes for touching the lowerer: see the `grammar-upgrade` skill.

## Adding New AL Constructs

See the `add-al-construct` skill.

## Resolution Coverage

The honest taxonomy, as emitted by `aldump
--program-call-graph-stats <workspace>` (`src/program/resolve/edge.rs`'s `Histogram`;
JSON keys shown):

| Bucket | JSON key | Meaning |
|--------|----------|---------|
| Resolved (source) | `resolvedSource` | Target routine found in first-party/workspace source |
| Resolved (catalog) | `resolvedCatalog` | Platform intrinsic — a cataloged builtin, not a hole |
| Resolved (ABI/external) | `resolvedAbiExternal` | Target routine found via a dependency's ABI |
| Conditionally resolved | `conditionalResolved` | Resolved under a stated precondition (e.g. interface dispatch) |
| Honest dynamic | `honestDynamic` | Provably runtime-typed — no static target exists to find |
| Honest empty | `honestEmpty` | Provably no callee (e.g. an empty event subscriber slot) |
| **Unknown** | `unknown` | **A TRUE resolution failure — the signal to eliminate** |
| Ambiguous, resolved | `ambiguousResolved` | Closed same-object overload-ambiguity candidate set — NOT counted as `unknown` |

Both `wholeProgram` (every edge, including dependency-internal ones) and `primaryScoped`
(workspace-only edges) variants are emitted, each with `realUnknownRate = unknown / total`.
Re-measure with `scripts/cdo-gate <CDO_WS>`; never quote an old number as current.

## Project Direction & The Moat

The product's moat is **precise whole-program call-graph resolution** for AL. The
north-star metric is the **real-`unknown` edge rate** on real BC apps (measure with
`aldump --program-call-graph-stats <workspace>`, the FRESH clean-room resolver — no L3
oracle): drive it toward zero, where the residual is provably dynamic. See Resolution
Coverage above for the full honest taxonomy (`resolved`/`builtin`/`dynamic`/`external`/
`unknown`) and the call-graph resolution redesign spec
under `docs/superpowers/specs/`.

**The unknown rate has two definitions — do not conflate them.** (There used to be a
second, engine axis: `aldump --l3-call-graph-stats` reported the legacy L3 engine's
advisory `legacyL3UnknownRate`. Engine-switch S9.6 removed it with L3; only the fresh
resolver's numbers exist now.)
`realUnknownRate` is the current, authoritative definition: `ambiguousResolved` is a
closed candidate set, not a hole, so it is excluded from `unknown`.
`realUnknownRateLegacyIncludingAmbiguous` is the PRE-reclassification definition, which
counted `ambiguousResolved` as `unknown` too. Both are reported side by side, so a
metric-definition change is never stat-juked.

## Testing Philosophy & Goldens

- **Build profiles (spec 2026-10-04 §4).** Every graph build states a `BuildProfile`; there
  is no default. A memory saving is a profile choice, never a deletion: `FULL` keeps every
  fact. A tool that reads something must declare it.
- **A test must pin the USE, not just the helper — and you must prove it can fail.**
  The recurring defect in this repo: a test calls a helper directly and asserts its
  behaviour, so the production **call site** can be deleted while the test, the whole
  suite and every golden stay green. The guard is gone and nothing says so. It appears
  when a change makes production code **unable to produce the precondition** the old
  test relied on, and the test gets "rescued" by pointing it at the function instead of
  the scenario — which looks like preserved coverage and is not.
  **Hand-state the precondition instead**: construct the input literally (two rows
  carrying the same id *by assignment*, not by asking `compute_routine_id` for a
  collision it can no longer produce). A test that states its precondition survives any
  schema change, because it never depends on production code to create it.
  **Then prove discrimination**: break the thing (delete the `.then_with`, flip
  first-wins to last-wins, restore the `unwrap_or_default`), watch the test fail, revert,
  watch it pass — and record both outcomes. This is not optional ceremony; in the arc
  that produced this rule, **five** instances were caught in review and **zero** by
  `cargo test`, and every real catch came with a discrimination proof while every miss
  lacked one. Watch too for the over-claim that travels with it — docs asserting guards
  are "each pinned executably" when only some are.
  **Scope of the proof (owner decision 2026-11-04):** one discrimination proof for every
  guard that protects CORRECTNESS — a resolution, classification, verdict, identity, count,
  ordering, concurrency or cache rule, an invariant over real output — and none for
  formatting, wording, display-only fields or a version string. One proof per guard, not
  one per test touching it. Run each break with the narrowest command that reaches the test
  (`cargo test -p al-sem --lib <filter>`, `cargo test --test <umbrella> <member>::`), not a
  whole suite. **Test-first ordering (red before green) is not required**: write the test
  with or after the code, then prove it can fail. The order bought nothing here; the proofs,
  invariants over real output and second-model review are what caught defects (2026-11-04:
  the resident-store deadlock was found by a test rewritten to force its interleaving, the
  0-based lines and the false prove group path by review, none by a red-first test).
  **A discrimination proof that PASSES is evidence about the TEST, not the code.** Three
  times in the 2026-07-31 substrate arc a break came back green: once because `rustfmt`
  had reflowed the target text so a scripted patch matched nothing at all, once because
  `Vec::dedup` collapses only ADJACENT equals and the fixture carried no consecutive
  duplicate, and once because the contribution broken was redundant with a second code
  path. The first two were test/tooling defects and were fixed; the third was a real
  property of the code and was recorded as a stated LIMIT of that golden. Always assert
  that a scripted break actually applied (`assert s.count(old) == 1`) — an unasserted
  scripted break proves nothing, and its green run reads exactly like a passing test.
- **The al-sem TypeScript reference is RETIRED.** This engine began as a faithful Rust
  port of al-sem (TS), validated by byte-for-byte differential goldens. That era is over.
  The engine is now **Rust-owned**: correctness and resolution precision take priority
  over reproducing al-sem's output.
- **No byte-to-byte parity with al-sem.** Tests assert **Rust-owned baselines** (goldens
  regenerated from THIS engine) and **structural CONTRACTS** (invariants that hold
  regardless of which engine is "right" — e.g. "every `builtin` edge's method is in the
  catalog", "no edge is both `builtin` and `resolved`"). When the Rust engine is
  intentionally MORE accurate than al-sem (resolving record/framework built-ins, removing
  phantom uncertainties, etc.), that divergence is CORRECT — rebaseline the Rust-owned
  golden; do not chase al-sem.
- **We control all downstream consumers.** Every program consuming engine output (CLI
  formats, snapshots, fingerprints, SARIF, digests, prove/diff) is ours to change. Output
  shape may be refactored freely when it improves the product — update the consumers and
  their goldens together.
- **Goldens regen:** `REGEN_TEMP_GOLDENS=1 cargo test` rewrites Rust-owned goldens.
  Inspect the diff is intended before committing. Manifest "matrix" oracles hold
  Rust-owned numbers; update them to the current Rust value when the engine intentionally
  improves.
- **The CDO rendering goldens are never in the repo (TLS-449).** They are blobs named by
  their sha256 in a private store outside any git tree (`ALSEM_CDO_GOLDENS`, else
  `<the CDO workspace's checkout>.private-goldens/cli-output/cdo`); the repo keeps only
  `tests/cli-output-goldens/cdo.manifest`. A re-mint (`REGEN_TEMP_GOLDENS=1` with `CDO_WS`)
  writes new blobs and a manifest diff; never add a file under `tests/cli-output-goldens/cdo/`
  (privacy-scan refuses it), and seed a new host's store from an existing one (blobs are
  never deleted).
- **One change moves SEVERAL golden families — regen and run them together, never
  one at a time.** A change anywhere under `src/engine/`, `crates/al-syntax/src/`,
  `tests/r0-corpus/` (fixtures), `tests/fixtures/`, or any golden/vector dir can
  move any of the **25 golden directories**, which map to **8 test targets**:

  | Golden dir(s) | Test target |
  |------------|-------------|
  | `tests/r4-goldens/`, `tests/r4f-goldens/` | `--test r4` |
  | `tests/ir-l2-goldens/` (the `l2_features.snapshot`) | `--test l2_ir` |
  | `tests/cli-{a,b,c,c-events,c-policy,query,explain,output}-goldens/`, `tests/gate-goldens/`, `tests/al2dump-smoke-goldens/` | `--test cli` |
  | `tests/r{0,1a,2a,2c,2d}-goldens/` (r2c is the event-graph family, projected from the program engine's event graph) | `--test differential` |
  | `tests/r3a{1,2,3,4,5}-goldens/` | `--test r3` |
  | `tests/l4-summary-baseline/` | `--test l4_summary_differential` |
  | `tests/goldens/semantic-edges/` | `--test program_resolve_harness` |

  The eighth target, `--test r25_abi`, owns no golden directory: it runs the
  `tests/r2-5a-vectors/` ABI ingestion oracles. Engine-switch S9.6 deleted the
  goldens that measured the legacy L3 engine (`r2b`, `r2-5a`, `r2-5b-*`,
  `aldump-smoke`, the `docs/b3-triage/` tables) and the `--test l3` suite with it.

  Canonical loop: **`scripts/check-goldens --regen`** (regens all eight targets),
  inspect the diff, then **`scripts/check-goldens`** (no regen) to confirm green.
  The script is the source of truth for this table — keep the two in sync.
  Regenerating only the family you were looking at is the trap that shipped two red
  commits in the BCQuality wave (the `l2_features.snapshot` went stale) and again in
  the l3-substrate arc (`tests/r3a3-goldens/` moved while `check-goldens` did not
  cover `--test r3` at all). A **pre-commit hook** (`scripts/git-hooks/pre-commit`,
  enabled via the absolute `core.hooksPath`, see Prerequisites) blocks a commit
  touching any of those paths unless `check-goldens` passes; enable it once per
  clone. It costs ~23s warm-cache when it fires, plus any debug rebuild, and it
  skips the golden run only on a remote gate's stamp (the gate container's or GitHub's) of the
  exact staged tree
  (TLS-299: a local run's pass never skips it; see Test tiers).
- **A NEW `tests/r0-corpus/` fixture moves THREE golden families, and
  `--test r4` alone will not tell you.** Adding `ws-d2-uncertain` (2026-07-31) needed
  `tests/r4-goldens/*.r4.golden.json`, `tests/r2c-goldens/*.l3eg.golden.json` (the l3eg
  differential walks every corpus dir and flags any non-golden fixture that produces
  events) and `tests/ir-l2-goldens/l2_features.snapshot` (+1 line per routine). `--test
  r4` was GREEN while the repository was red; only `scripts/check-goldens` caught it.
  Also: **the golden-regen env var only REWRITES existing goldens, it cannot mint one.**
  `run_smoke_entry` asserts the golden file exists BEFORE the regen runs, so a new r4
  fixture needs a seed file (the projection shape, `findingCount` 0, empty `findings`)
  committed first, which the regen then fills. The l3eg regen does mint.
- **Record every hole in Microsoft's `altool graph` in
  `docs/al-compiler-callgraph-holes.md`, in the same change that finds it.** The owner
  competes with Microsoft's AL tooling (alc, `altool graph`, the official AL LSP and MCP);
  each hole is a row in his feature matrix. A compiler/engine disagreement explained by an
  altool limit (a new `Verdict` in `compiler_golden.rs`, an "oracle cannot see X" limit, a
  bc-dev-mcp altool workaround) gets an entry with a repro, versions and how al-sem compares.
  Always name which side a tool is on.
- **New advisory L5 detector = triage on the LIVE DO workspace BEFORE shipping DEFAULT**
  (owner rule 2026-12-20). Run it on live DO (`scripts/do-ws` prints it: `$DO_WS`, else the
  one `/work/src/DO-<commit>/Cloud` in kraken; `$DO_WS` on Windows) and triage every finding
  against real source (the `triage-findings` skill; or `/triage-wave` to fan out one subagent
  per detector). Every verdict file starts with `scripts/do-ws --stamp <the alsem binary>`
  (live DO moves). Measure in `alsem analyze`'s default (cross-app) mode: `--single-app` hides
  findings that need dependency code (d43/d44/d45 report none there). Measure event detectors
  at both `--scope primary` and `--scope all`. Quote ratios from that run (the useful share), never
  older ones; public text gives no counts of the workspace's objects, findings or files and no
  names or paths from it. The pinned CDO baseline is for speed, regression diffs, goldens and
  ratchets, never a verdict.
  The rules below decide what is on by default.
- **Default or opt-in: count USEFUL findings, not only false ones** (owner decision 2026-12-22;
  it replaces the 30% false-positive limit).
  - **No new detectors** until the owner says so.
  - Each judged finding is USEFUL (someone who reads it has something worth changing), NOISE
    (true, not worth acting on), FALSE or UNSURE. NOISE is not a pass.
  - Weigh by volume: the more findings a detector gives, the more of them are judged.
  - The judge is not the lane or agent that built the detector.
  - **The owner decides the default set.** The judged sample goes to them with a proposal; ask before
    a detector is switched on or off. A low useful share alone switches nothing off: d1, d2, d5, d32,
    d36, d42, d60 and the direct arm of d34 stay on, also where they are below half.
  - **Switching off comes before fixing**: "do not demote and ship broken" no longer blocks a
    switch-off. The fix gets a card only when it is worth one.
  - Severity is at most `medium` until half of a detector's judged findings are USEFUL. This is the
    one place where "half" decides something.
  - A card needs a failing case on real code. Cards marked low value go last; they are not deleted.
- **Detector substrate gotcha — "is there a branch in this loop?" uses
  `statement_tree`, NOT `condition_references`.** `ModelRoutine.condition_references`
  (built by `ir_walk::collect_cond_idents`) records unquoted IDENTIFIER names only: a
  bare `X` or a member's `.Name`, looking through parentheses, calls and operators.
  It never records a QUOTED name, bare (`if "My Var"`) or as a member
  (`case Rec."E-Mail" of`), and real BC code quotes field names constantly. It also
  carries identifiers, not structure: it cannot tell you a branch exists. Walk the
  control-flow tree `ModelRoutine.statement_tree` (`PCFNNode`; `if`/`case` kind nodes
  carry `source_range`) for a STRUCTURAL, shape-independent branch check — see d60's
  `tree_has_branch_within`. This bit d60 (a quoted-field scrutinee survived the
  identifier-only guard) before the switch. `ir_walk`'s `condition_references_shapes`
  test pins exactly which shapes are recorded (#24).
- **al-sem retirement is COMPLETE.** `U:\Git\al-sem` was archived to
  `al-sem-OBOLETE`; nothing in this repo reads from it or writes into it at test
  time, and zero tests point at it any more. Every differential/golden is
  Rust-owned and regenerable via `REGEN_TEMP_GOLDENS=1 cargo test` (see above).
- **The CDO baseline is a PINNED, reproducible workspace — keep it that way.**
  `CDO_WS` must point at `U:/Git/DO-cdo-baseline/Cloud` (Windows) or
  `/home/sshadows/Projects/DO-cdo-baseline/Cloud` (Linux): a git worktree of the DO
  repo parked DETACHED at `bc3ccb18`, with a clean tree and its own copy of
  `.alpackages`. It is deliberately separate from the day-to-day `U:/Git/DO/Cloud`
  checkout, which moves as work happens.
  The previous baseline was minted from a tree that was later copied out of its git
  repo, losing `.git`; its recorded mint SHA (`64643a2f`) then existed in no checkout
  at all, so nobody could tell "the engine regressed" from "the input changed". The
  concrete cost: the semantic audit paired ZERO sites against it and still reported a
  pass for two months. **A baseline you cannot reconstruct is not a baseline.**
  Every golden stamps `workspace_git_sha`, `workspace_dirty` AND
  `dependency_closure_sha256`. That third field exists because git state covers only
  TRACKED files — the symbol closure is gitignored, so a workspace can report
  `dirty: false` while the dependencies the resolver reads were swapped wholesale.
  Since #29 it is computed from the SAME discovery the loader uses
  (`dependencies::discover_app_files`): every `.app` in the workspace's own AND each
  ancestor `.alpackages` up to the git boundary, keyed by `../`-relative path,
  length-prefixed, tagged `closure-v2:<hex>` (`closure-v2:empty` for no packages).
  Under `ENFORCE_CDO_WS=1` any drift in these is a HARD FAILURE, not a warning —
  including a golden with no closure stamp, or a probe that cannot read a cache;
  ungated developer runs still only warn. Advancing the pin is deliberate: move the
  worktree, re-mint, re-triage. A digest-SCHEME change on an unmoved baseline is a
  re-stamp, not a re-mint: `mint-goldens --restamp` rewrites only the closure stamp
  and refuses if any golden's git stamp differs from the workspace.
- **CDO ratchet tests skip silently by default, but can be made to fail loudly.**
  The north-star zero-ratchets (real-unknown rate, unknown count, `ambiguousResolved`
  pin, coverage contract) live in tests gated on the `CDO_WS` env var pointing at a
  real Business Central workspace — a tree that only exists on machines with access
  to it, so CI cannot run them and they no-op (skip) when `CDO_WS` is unset. Setting
  `ENFORCE_CDO_WS=1` alongside makes every one of those gates panic instead of
  skipping when the workspace is missing, so a moved/lost `CDO_WS` fails loudly
  rather than silently passing (`tests/common/cdo.rs`). Run `scripts/cdo-gate
  <path-to-cdo-workspace>` (or `CDO_WS=<path> scripts/cdo-gate`) to run the full
  CDO-gated suite this way — it exports `ENFORCE_CDO_WS=1` itself and exits non-zero
  on any failure. The user schedules this locally (cron / Task Scheduler); it is not
  part of CI.

## Working Principle

**Always pursue the best solution — not the simplest, easiest, or quickest.** Time is not
a constraint and this project is not yet released, so refactoring is always on the table
and all downstream consumers are ours to change. Fix root causes, never symptoms: when a
golden or test disagrees with the code, find out WHY before rebaselining (a wrong golden
or half-finished feature gets fixed properly, not papered over). Prefer correct
architecture over a quick patch even when larger; verify by building/running/measuring,
not by assertion.

## Development Guidelines

- **CHANGELOG.md must be updated** after making any feature additions, bug fixes, or breaking changes
- Follow [Keep a Changelog](https://keepachangelog.com/) format
- Group changes under: Added, Changed, Deprecated, Removed, Fixed, Security
- **Format per-file with `rustfmt <file>`**, never `cargo fmt`. Stage only intended paths;
  never `git add -A`. Never push or merge to `master` without an explicit request.
- **Edit files with the built-in Edit / Write tools, never with a script.** No
  `python - <<EOF ... s.replace(...)`, `sed -i`, `perl -pi` or heredoc rewrites of
  source, tests, docs or CHANGELOG. A scripted edit is invisible to the user's
  review, bypasses the Read-before-Edit check, and silently does nothing when its
  pattern drifts (a `replace` that matches zero times still exits 0). This holds for
  discrimination proofs too: make the break with Edit, run the test, revert it with
  Edit. Bulk mechanical changes across many files are still one Edit per site (use
  `replace_all` within a file). Files a repo script generates (`gen-syntax`, golden
  regen, `rustfmt`) are the only exception.
- **A new coord card needs one of two things** (owner, 2026-12-23; all lanes; cards that
  existed before stay): (1) a real place in code where the problem happens (object, file,
  line), or (2) a wrong answer someone can reproduce (the question or command, what it says,
  what is right). Anything else becomes one line in `/coord/handoff/small-findings.md`, not a
  card. Why: about three cards were created for each one solved. Private names stay in the
  private card or that file, never in public text.
- Exception: the alsem orchestrator lands lane branches on master only through `scripts/land --push`, after `ci-steps all` (or its GitHub CI equivalent), `cdo-gate` and the pre-submit record have passed. No other agent pushes to master.
