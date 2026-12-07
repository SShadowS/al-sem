# TLS-256: the slot guard reads the script a command runs (design r4)

Card: `cdo-slot-guard` reads only the command line, so `bash x.sh` or `python3 x.py`
whose file runs cargo or a gate script passes during a timing. Reading files must not
refuse a timing's own driver.

Mantra principles used: 1, 5 (unknown is not no), 13, 19 (one home per fact), 26
(threat model), 29/30 (reviews before code), 34 (signal against noise).
Reviews: `/work/.al-sem/tools-notes/tls256/{fable,sol}-design-r{1,2,3}.md`; r4 answers
every r2 point (marked F = Fable, S = sol).

## Measured (2026-12-07, master 24a0f4067; read-only probes of the hook's functions)

1. The holder of a timing is refused its own CDO runs (`held=1 own=1 timed=1`:
   `alsem analyze <CDO>` exit 2), while the docstring and CLAUDE.md's
   `acquire ... --bind PID --timed` sentence say it may. The code is right: `own=1
   timed=1` also holds while the session's own background `cdo-slot run --timed`,
   `land` or `cdo-gate` speed phase measures. The docstring and CLAUDE.md are
   corrected; the code stays.
2. Reading the 41 repo scripts' text: 25 flagged, mostly falsely (`[[ a && b ]]`,
   `"$bin"`, `"${cmd[@]}"`, a build named in a Python string); one file took 18.5 s
   (hook timeout 30 s). On this box 172 of 892 PATH names are `#!` scripts, 39 of the
   88 shell ones start a command through a variable (F r2).
3. `scripts/profile` (builds) passes during a timing today.

## Decisions

**D1. One structured verdict, one matrix.** The parser returns hazards
`{build, cdo, unknown}`, each with its reason, in one pass (no global `BUILDS` reparse).

| state | refused when the set holds |
|---|---|
| free, or own untimed hold | nothing |
| a timing (own or another session's) | `build`, `cdo` or `unknown` |
| another session's untimed hold | `cdo`, or `unknown` from a file (Q1) |

`build`: cargo builds/tests; `build` scripts; `make`, `just`, `npm|pnpm|yarn
run|test|build` (none exist in this repo, so no false refusal here today; S P2-5).
`cdo`: aldump/alsem or a gate naming CDO; `cdo` scripts. `unknown`: what the guard
cannot read (today's fail-closed reasons and those below).

**main() order (F P2-3):** set a 10 s `signal.alarm`; parse the line alone (no file);
no hazard and no file to read: exit 0 with no probe; else `cdo-slot probe`; free or own
untimed: exit 0 (no file is read); else read the files and apply the matrix once.
An alarm after the probe is `unknown` ("the guard ran out of time") applied to the known
state; an alarm before any probe result refuses outright ("slot state and command could
not be decided in time"), and no probe starts after the deadline (S r3 P1-3);
`signal.alarm(0)` before exit (S P2-3). The 18.5 s
parse is profiled and its cause fixed before the limits are set.

**D2. Each repo script declares its hazards in its own header.** A fixed line within the
first 10 lines: `# cdo-slot-guard: <build|cdo|none>... [info-first=a,b]
[info-any=--dry-run,--help] [info-prefix=--summary=] [wrapper]` (S P1-5: exact grammar;
a second or malformed line makes the script `unknown`). Read from the actual file run,
never the rest of its text. "Repo script": a file whose real path is under
`<a worktree of this repository>/scripts/`. `cdo-slot` stays judged in the hook's own
code, never by header (F P2-4: older worktrees must still reach `cdo-slot status`); any
other header-less repo script (an older worktree's, before rebase) is `unknown`: stated,
no fallback name table. Tests over `git ls-files scripts` (F P3): every file has a valid
header; a word search of its text for cargo/nextest/`build` script names requires
`build`, for aldump/alsem/`cdo` script names requires `cdo` (F P2-2), unless the header
carries `reason=...`; a script's hazards cover those of every repo script its text
names, a dynamic repo-script call needs `wrapper` or a reason (S P1-4). This replaces
`SCRIPTS`, `BUILD_SCRIPTS`, `INFO_*`.

**D3. Which files are read, and as what.** Files named as the program by: a shell or
interpreter operand, `source`/`.`, a path run directly (contains `/`), a shell's `<`
stdin file, a BASH_ENV/ENV script. A bare name is judged by name as today, and also
read when its PATH hit lies under a worktree of this repository, `/work/.al-sem` or
`/tmp` (F r2 P1-1 (b), S r3 P2-1). That root filter always applies; an assignment to the
variable named exactly `PATH` on the line only changes which folders are searched
(`TREE_SITTER_AL_PATH=` does not count; F r4 P2-2). System tools are never read. Precedence (S P1-1): `source`/`.` or an explicit shell: shell; an
explicit python/perl/ruby/node/php: that language; a path run directly: its `#!`
(also via `env`, `env -S`) naming a shell or one of those languages, no `#!` and text:
shell; a `#!` naming anything else (`bun`, `awk`, `pwsh`): `unknown`, a script the guard
cannot read (S r3 P1-2; reached only for files run by path or found by the narrow PATH
rule, so `kraken`/`npm` by bare name are untouched); a NUL byte in the first 4 KiB: a binary, judged by name (F P3). `bash -n` runs
nothing.

**D4. How a file is read.** Shell files by their dialect (S P1-2): `[[ ]]`/`(( ))` are
tests for bash/zsh (the hook's own line is bash), plain words for sh/dash/no `#!`.
Inside a file, a build or CDO named in another language's string or comment counts only
at a process call; a function or branch that may not run is read as if it ran
(over-approximate, stated). A command word the guard cannot resolve inside a file is
`unknown` (Q1). Recursion: the command line is depth 0, a file it runs 1, up to 4; a
cycle is stopped by the active stack; a file is memoized by (device, inode, mode, cwd)
(S P1-3). Unreadable, missing, a directory, past depth 4, over 1 MiB: `unknown`. The
limits are confirmed by measurement on the repo scripts and the scratch drivers in
`/work/.al-sem` once built (S P2-4).

**D5. Paths and the same line.** A relative path resolves from the hook input's `cwd`;
only a top-level literal `cd DIR &&` moves it, and only with CDPATH unset (S P1-6);
any other `cd`/`pushd` before it makes a later relative script `unknown`. A script whose
path (as written, or its basename) appears in an earlier part of the same line other
than an earlier run of it is `unknown`, "written earlier on this line" (S P2-2, F P3: a
word test, so every writer counts). Matched by resolved path where both resolve, by
basename only where one cannot (S r3 P2-2). Exempt: a mention by a command that cannot
change the file (`chmod`, `ls`, `test`/`[`, `cat`, `wc`, `head`, `stat`, `file`,
`shellcheck`, `bash -n`, `echo`, `git diff|show|log`, `grep`, `rg`, `tail`, `diff`,
`cmp`, `sha256sum`, `readlink`, `realpath`) with no redirect into it (S r4 P3) (F r3
P2-2: `chmod +x x.sh && ./x.sh`). Other mentions over-approximate, on purpose.

**D6. `cdo-slot run ... -- <driver>`** (F r2 P2-1): only when another session holds the
slot (`held=1 own=0`) does the slot queue what `run` starts. Then inside `run --` `cdo`
does not count (it queues, or it belongs to the timing's own token line); `build` and
`unknown` are refused under a timing, since a `run` inheriting the timing's
`CDO_SLOT_TOKEN` shares the hold and starts at once (S r3 P1-1); under an untimed hold
`unknown` there queues. A timing with the slot free (`held=0 timed=1`): `run` waits
("free, but a timing runs", `scripts/cdo-slot:1971`) and no hold exists whose token it
could share, so `build`, `cdo` and `unknown` inside `run --` all pass to the queue
(S r5, checked against the source; F r4 P2-1's "starts beside it" does not hold). This
session's own hold (`own=1`): `run` starts at once, so the line is judged as a plain
line (F r3 P2-1).

## Q1 (owner answered, q-20261207T201756-134107ce): `unknown` from a file, under another session's untimed hold

**Refused** (option (a), principle 5). The owner's reason: under D2, repo scripts are
judged by their header and their text is never parsed, so the 14 of 41 repo drivers
that start a command through a variable never reach this rule. It reaches only scratch
and outside scripts, where failing closed costs a wait until the hold ends.

It covers every `unknown` a file adds (F r3 P2-3): an unresolved command name, a missing
or unreadable file, a same-line write, a header-less repo script (an older worktree), an
unsupported `#!`, an oversize or too-deep file, a non-literal `cd`, the alarm. Inside
`cdo-slot run --` under an untimed hold it queues (D6). `unknown`s that exist today on
the command line itself keep today's rule (refused under an untimed hold only when the
line names CDO).

Build details (F r3 P3): `cdo-slot probe` gets a timeout that fits in the 30 s hook
budget, and no probe starts after the alarm (S r4 P1); the alarm-before-probe refusal
says a retry is fine (the slot may be free); each refusal logs one line (state, hazard,
reason kind, no command text) so Q1's cost is measured (F r4 P3); `cdo-slot` carries a header
(`none`) for the coverage test, but the hook judges it in code; the `cdo` word search
matches whole words at command position or as a path's last part (`alsem` inside
`/work/alsem-wt` does not count), fixed before the headers are written; D4's "plain
words for no `#!`" applies only where D3 did not already choose by an explicit shell.

## Threat model (26)

Cooperating agents' ordinary commands, as in TLS-89/251; not a sandbox. Outside it: a
file changed by another process between the hook's read and the command's start; a
native binary's behaviour (judged by name); a system tool's script on PATH outside the
D3 roots. The run-time checks (TLS-98's cargo wrapper, build-entry) are the layer that
does not depend on command text; TLS-258 measures and extends them for the shapes the
guard cannot see.

## Carded separately

`flock ... cmd`, `perf stat ... cmd`, `find -exec`, `git rebase --exec`, a commit's
pre-commit hook, Python imports, `function f { ... }`: TLS-258 (S P2-6).

Header coverage ignores
tracked symlinks only if any exist (none today); measured size/depth limits are
recorded here before tests pin them.

## Tests (each with a discrimination proof)

Matrix rows per state; a scratch script that builds (bash, `./x` with and without `#!`,
`python3 x.py` without `#!`, `source`); one that runs alsem on CDO; nested, looped, and
the two-cwd memo case; unreadable/missing/dir/oversize; `/usr/bin/git status` judged by
name; a `#!/usr/bin/env bun` file by path `unknown` (refused under a timing or another
session's hold, allowed free or own untimed); a `TREE_SITTER_AL_PATH=` line and a
`PATH=` line with `kraken`; `bash -n`; a symlink into and out of
`scripts/`; a header-less repo script and `cdo-slot status` from it; the header grammar
and the text and transitive checks; the same-line rewrite; `cd a && bash x.sh`,
`cd a; bash x.sh`, `(cd a; bash x.sh)`; `[[ ]]` in bash vs a dash file; `cdo-slot run --`
(S r4 P2-2): known CDO under another's timing passes to the queue, build under a timing
refused, unknown under a timing refused, unknown under another's untimed hold passes,
`held=0 timed=1` all three pass to the queue, own hold judged as a plain line; the
deadline.
