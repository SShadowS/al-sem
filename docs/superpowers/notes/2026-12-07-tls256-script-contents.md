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
(S P1-3). Unreadable, missing, a directory, past depth 4, over 1 MiB (512 KiB as built,
measured below): `unknown`. The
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

## As built (2026-12-07): order, limits, log

**main() order.** One 10 s deadline (`signal.setitimer`) from the hook's start. The
line is parsed alone; a file to read is a `file` hazard (a reader not yet run). No
hazard: exit 0, no probe. Else `cdo-slot probe`, its timeout what is left of the
deadline (no probe starts after it). Free or own untimed: exit 0, no file read. Else
the files are read and the matrix applied once. The deadline before the probe's
answer: refused, "the slot may be free, but the guard could not tell" (review r2, Fable
P3-5: a failure that lasts refuses every line with a hazard, a script path included,
for as long as it lasts; `scripts/cdo-slot status` shows whether the slot answers).
After it: an `unknown`
("ran out of time", counted as from a file) joins the hazards for the known state;
each script not read keeps its `cdo-slot run --` mark (still queued there).

**Fail closed (review r1, sol and Fable).** A probe that fails, is killed or prints
no state line refuses a guarded command, the slot free included: the guard cannot
tell it is free, and the message says so. A line with nothing guarded never
asks. An exception while reading the line, or a script after the probe, is an
`unknown` (`reason=internal`) judged by the state. A crash of the hook, or input it
cannot read, probes the slot (its own 5 s) and allows only when it is free or the
session's own untimed hold, as any command does there; held, timed or the probe
failing: refused. No session id means no hold is the caller's. The test hooks
(`CDO_SLOT_GUARD_TEST_DEADLINE_S`, `_STALL`) can only shorten the deadline: a stall
or a longer value is capped at the 10 s deadline, under the 30 s hook timeout.

**A killed hook (review r2, sol).** The hook forks: a worker decides, the parent only
waits. The parent allows only on the worker's own verdict `0`, written to a pipe just
before it exits 0. A worker killed by a signal (the OOM killer, a stray kill) or ending
with no verdict refuses, naming the signal or the exit code; a fork that fails refuses
too. The parent holds no logic beyond that. Claude Code's own hook timeout (30 s),
which kills the parent itself, is outside the guard's reach: what Claude Code does
then is Claude Code's. Test hook: `CDO_SLOT_GUARD_TEST_STALL=<point>:kill`.

**The union rule (review r2, sol and Fable).** Where the guard cannot be sure which
reading the shell takes, it takes the union: it reads every candidate and keeps every
hazard, never one reading in place of another.
- A `cd`: a literal `cd DIR` that surely runs (first in the line or after `;`, a
  newline or `&`, at the top level, before any compound command) and is followed by
  `&&` moves the folder for the rest of its `&&` run; where that run ends (`||`, `;`, a
  newline, `|`) the folders it left join again (`cd x && a || b`: b may run in either).
  A `cd` that may not run (`false && cd x`, `a || cd x`, a second `cd` in a chain) or
  may fail (`cd x; b`) adds its folder to the ones the shell may be in. A relative
  script is read in every folder where it exists (one where it does not exist runs
  nothing there).
- A heredoc write that may be skipped (`false && cat > f <<'EOF'`): the body and the
  file as it is now are both read. A write that surely runs: the body alone, as r1.
- A process call's literal `cwd=` (python) or `cwd:` (node): that folder and the
  current one; one it cannot read makes a relative script unknown.
- An assignment that may not run (`false && D=/x; bash $D/run.sh`): the line's
  values and the environment's (unknown) both; only an assignment-only part that
  surely runs gives the one value.
- BASH_ENV/ENV: read from the folder of the part that starts the shell (sol r2:
  `BASH_ENV=./setup.sh drv; cd safe && true` reads `./setup.sh`, not `safe/setup.sh`).
- A command substitution (Fable r2) runs in its own command's folder, after what that
  command's earlier parts wrote: `cd d1 && echo "$(bash run.sh)"` reads `d1/run.sh`;
  `cd scripts && x=$(./tree-stamp)` reads `scripts/tree-stamp` (nothing) and
  `cd scripts && x=$(./ci-steps test)` reads `scripts/ci-steps` (a build). One not in a
  command's words (in an unquoted heredoc body) is read in every folder the line
  visits.
- A wrapper header whose arguments hold `--`: the scan's start and the word after the
  first `--` are both read (`scripts/x -j 4 -- cargo build` with no `values=-j`).

**Refusal log.** One line per refusal in `$CDO_SLOT_DIR/guard-refusals.log` (default
`/work/.al-sem/cdo-slot/guard-refusals.log`): UTC time, `state=timed|held|undecided`,
`hazard=`, `reason=` (a short kind such as `missing`, `written-earlier`, `cd`,
`header`) and `in-run` when inside `cdo-slot run --`. Never the command text. Not
written when the folder does not exist, nor into anything but a regular file (opened
`O_NONBLOCK | O_NOFOLLOW`: a FIFO with no reader never holds the refusal up).

**Limits, measured** (server1, master 24a0f4067 plus this branch; every repo script's
text read as a scratch file would be, `repo_script` forced off; 400 `.sh`/`.py` files
under `/work/.al-sem`):
- The first parse fix (names_cdo once per text) was not enough: `land`, `cdo-slot` and
  `cdo-gate` each still passed 20 s. Two more causes, fixed: every command was re-read
  once per value of every variable in the file (now only the variables it expands), and
  the CDO-check text was copied whole per value combination and into each of a script's
  121 command substitutions (now only the parts holding a variable are substituted, and
  a nested text carries the outer text's yes/no, which names_cdo makes equal).
- After: the slowest repo script reads in 0.77 s (`land`, 71 KB, ~11 us/B); the
  largest, `cdo-speed` (164 KB), in 0.15 s; the slowest scratch driver in 0.23 s (the
  largest is 75 KB).
- **Size: 512 KiB, not D4's 1 MiB.** At the slowest rate measured 1 MiB is ~11 s, past
  the 10 s deadline; 512 KiB is ~5.6 s. Over it: `unknown` ("too big").
- **Depth: 4, as D4.** Real call chains of the 400 drivers reached depth 1 (237 files),
  2 (150), 3 (12) and 4 (1).
- **Scratch drivers, how often `unknown` (review r1, Fable's script, 848 `.sh`/`.py`
  files under `/work/.al-sem`, each read as `bash f` / `python3 f`):** python 15 of
  564 (2.7 %; before the r1 code rule 328, 58 %, mostly prose after `source`/`python3`
  read as a missing script); shell 193 of 284 (68 %; 196 of 283 before), Q1's accepted
  cost. **After review r2** (same 848 files, Fable's r2 census script): python 17 of
  564 unknown (3.0 %; the 2 more are r25-warm.py and r26-table.py, the unreadable
  process calls Fable named), none a build; shell 172 unknown and 57 build or CDO of
  284 (the union reads the folder a `cd X` line may have left, where r1 made a later
  relative script unknown). No exception; none over 1 s. The shell reasons, by count of hazards: a command through a variable (1,176),
  a `cd` the guard does not follow (694, mostly `cd X` on its own line before a
  relative script), a missing script (142), a process call in embedded code it cannot
  read (122), a script path it cannot resolve (70). No exception; none over 1 s. The
  "39 of the 88" above is the PATH sample, a different set.

**Read as built, stated:** cargo, aldump and alsem are judged by name and never read
(so `target/cdo/aldump` missing in a worktree is not `unknown`). make/gmake, just and
`npm|pnpm|yarn run|run-script|test|build` are builds by name or path (D1); only
make's `-v/--version/-h/--help` and just's list, show, dump, variables, completions,
help and version options are not (review r2, sol: make runs `+` recipe lines under
`-n`, `-q` and `-t`, and `-p` builds after printing; just's `--dry-run` and
`--evaluate` run its backticks).

**Code (review r1).** In python, perl, ruby, node and php code a command counts
only at a call that starts a process (subprocess.*, os.system/popen/exec*/spawn*,
asyncio's create_subprocess_*, child_process exec/spawn/execFile, system/exec,
Open3, IO.popen, shell_exec, backticks and qx// in perl, ruby and php), read from
that call's program argument: a literal string (a shell line when the call takes
one) or list, a variable the code gives exactly one literal, `sys.executable`
(python3), `os.path.join` of literals, or a join whose last part is a repo script's
file name (that script, judged by its header; `os.path.join(ROOT, "scripts",
"cdo-gate")`). Words elsewhere (prose, a docstring, `print("cargo
build")`) are no commands. In a script file only those calls count.
Review r2 (Fable P1, sol and Fable P2/P3):
- A call whose program, or any of whose words, the guard cannot read
  (`[sys.argv[1], "mcp", "--workspace", WS]`, `["git", sys.argv[1]]`, a function's
  `cmd` parameter) is `unknown` unless the file is plainly harmless: it counts when
  the code or its command line names the CDO workspace, a word of the command line
  names cargo, alsem, aldump, a build runner or a guarded repo script
  (`--alsem target/.../alsem`), or a one-line string in the code holds a build or CDO
  run, or a guarded name, at any command position (`sh("CARGO_BUILD_JOBS=4 cargo
  build")`, `sh("cd x && cargo test")`, `CARGO = "cargo"`). Fable's rule; measured
  below.
- Comments and docstrings (a triple-quoted string that starts its line) are blanked
  before the call scan, so an example in them is no call; another triple-quoted string
  is read as a one-line string (a real call's argument stays readable).
- Import aliases are spelled out (`import subprocess as sp`, `from subprocess import
  run as go`).
- A list the code changes (`.append`, `.extend`, `.insert`, `+=`, an item assigned) is
  not the value it was given: unreadable (the union of what it may hold is unknown).
- Judged per sol's and Fable's lists: ruby/perl `system "cargo", "build"` (no
  parentheses, several words) is read as words; perl's pipe `open` (`open(my $fh,
  "cargo test 2>&1 |")`, or a `-|`/`|-` mode with words) is read as a shell line; a
  python file's `import b` or `from b import x` of a module beside it reads that
  module as python (its top level runs). An import from elsewhere (an installed or
  `sys.path` module) is not read: carded with TLS-258's Python imports. On the command
line (`python3 -c`, a heredoc, perl/ruby/node `-e`) today's word scan is kept beside
them (TLS-251: no list of process APIs is complete), judging scripts by name and
header only, reading no file for it. For perl, ruby, node and php the script operand
is the first word after their options; with a script named, their stdin is data.

**Command line vs file (Q1, Fable r1).** A script path with a variable the line gives
(`D=/tmp/x; bash $D/run.sh`) is read with each value. One it still cannot resolve is
a command-line unknown (counted under another session's untimed hold only when the
line names CDO, today's rule); inside a file it is a file's unknown. Not changed,
by Q1's text: `source ~/.bashrc` is read, and an unknown inside it (Fable's sample:
lesspipe's `eval "$(...)"`) is a file's unknown, refused under another session's
untimed hold; `. "$HOME/.cargo/env"` is read where it exists (it passes) and is a
missing file where it does not.

**Same line (Fable r1).** Command substitutions are read before the line's commands,
and a nested line's commands (`bash -c`, `eval`) count as earlier parts of the outer
line, so a write in either is seen. `cat > f <<'EOF'` and `tee f <<'EOF'` (one
heredoc, `>` or tee's one file) replace f with the body, which is read as f's text
instead of being refused.

**cd (sol r1, Fable r1; replaced by the union rule in r2).** A `cd`, `pushd` or
`popd` that is not a literal `cd DIR` at the top level, or one inside an `eval` or a
sourced file, makes a later relative script unknown. A literal one: see the union rule.

**pwsh (Fable r1).** `pwsh [-File] x` reads x (a repo script by its header, any other
as a shell file: an approximation, what it cannot read is unknown); `-Command` reads
its text; `-EncodedCommand` is unknown.

**Headers (review r1).** `values=` lists a script's options that take the next word:
such a value is never read as an info argument (`land --name --dry-run x` builds) and
never the start of a wrapper's command (`profile -o out.json.gz --dry-run alsem ...`
is a dry run). A `wrapper`'s command starts after `--`, else at its first word that
is neither an option nor such a value. `reason=` no longer switches the header check
off: `skip=build,cdo,scripts,dynamic` names the checks it excuses (skip= needs a
reason=). The transitive check also sees a bare operand of a runner (`cd scripts &&
bash check-goldens`). The header check skips whole-line `#` comments.
Review r2 (Fable): the header check also counts a build runner (make, gmake, just,
npm, pnpm, yarn) at a command position (a line's start or after `;`, `&`, `|`, `(`, a
backtick or `$(`, past assignments and wrappers; "make sure" in a message is no
command), and a shell's `-O`/`-o` option takes its word (`bash -O extglob builder`
names `builder`). The hook's docstring and `check_headers`' list `values=` and
`skip=`.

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

Review r1 added: fail closed (`cdo_slot_guard_fails_closed`: a failed probe free and
under a real hold, a bug before, after and while reading a script, each on a
harmless command so a broken guard fails it); realistic harmless python drivers (a
`#!`, a docstring with "source", a git process call, cargo in a `print`) and the
inline heredoc, `Nothing` in every state; a helper run by path, `sys.executable`,
`os.path.join` of a repo script's name, an unreadable program with and without a
guarded name in the code; make, just and npm; BASH_ENV before a PATH hit; the
conditional `cd`; `cd` in eval and in a sourced file; a write inside `bash -c`; a
heredoc written then run; `$D` from the line; pwsh; a NUL past 4 KiB; a CDO cargo
command and a harmless python driver under `cdo-slot run`; the in-run deadline; a
FIFO log; `values=`, `skip=` and a bare operand in the header check; the outward
symlink to a harmless target.
