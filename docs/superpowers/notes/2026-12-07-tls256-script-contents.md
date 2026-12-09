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
Review r3 (sol): the parent also bounds its own wait, at the deadline plus 8 s (18 s,
under the 30 s hook timeout; `CDO_SLOT_GUARD_TEST_WAIT_S` may only shorten it). A
worker with no verdict by then (stopped by SIGSTOP, stuck) is killed and the command
refused, "gave no verdict in N s" (`reason=worker-timeout` in the log). A pipe,
fork, read or wait error refuses with its reason. Test hook: `<point>:stop`.

**Line-wide unions (review r3, replacing r2's position rules).** r2 tracked where on
the line each command stood (which `cd` surely ran, which write surely came first).
Every r3 finding was a reading that tracking dropped. So the guard no longer tracks
position. One text (the command line, or one script file) is read as a whole, and
every question is answered with the union over the whole text: its command
substitutions, `( )` and `{ }` groups, `bash -c`, `eval`, `trap` and code's process
calls included.
- **Folders.** The set is the start folder plus every literal folder any `cd DIR`,
  `pushd DIR`, bare `cd` (HOME), `env -C DIR`/`--chdir`, python `os.chdir("x")`, node
  `process.chdir`, or a process call's literal `cwd=`/`cwd:` names anywhere in the
  text, before or after the script, joined to every folder already in the set, to a
  fixed point (more than 32 is unknown). Every script
  (relative, absolute, a bare name by PATH from each folder, BASH_ENV/ENV) is read
  with every folder as its working folder. A relative script is read where it exists
  (a folder without it runs nothing there). Any folder change the guard cannot read
  (`cd "$X"` with an X it cannot resolve, `cd "$(...)"`, `cd -`, `popd`, CDPATH set,
  a non-literal `chdir` or `cwd=` (an f-string or `ROOT + "/x"` too: r4), a python
  `**opts` or node options variable that may carry `cwd`) makes every relative script
  of that text unknown. ⟨r4⟩ A `cd` whose folder holds variables is read through
  their values (`X=d1; cd $X`; a bare `cd` and `cd ~/x` through HOME's). A `cd` into a
  folder that exists from no folder of the set (`mkdir -p n && cd n`) is unknown too:
  what is in it is not known.
- **Variables.** A variable's values are every value any form in the text gives it,
  before or after its use: `D=v` (also after `export`, `declare`, `local`,
  `readonly`, `typeset`), `for D in a b`, `${D:=v}` and `${D=v}`, `local D`/`unset D`
  (empty). `read`, `mapfile`, `readarray`, `getopts`, `printf -v D` and `for D;` give a
  value the guard cannot read: unknown. The inherited values join them: those of the
  texts that run this one, and the hook's environment (the Bash tool's). A variable
  the text (or a text that runs it) sets, but the environment does not, may also be
  empty where the text starts: a path made with that empty value is read only where
  it exists (a missing one runs nothing). A variable nothing the guard reads sets
  (`python3 "$SCRATCH/probe.py"`) stays unknown, as before (the shell's profile may
  set it). See "Measured, review r3" for the cost.
- **Writes.** A write never replaces a file. For a script it reads, the guard reads
  the file as it is (when it exists) and every text any command of the text may
  write into it, in any folder: `cat > f <<'EOF'` and `tee f <<'EOF'` (past `{`, a
  function header and other keywords) write their body. Any other write to it (`echo
  x > f`, `cp`, a word of a command that may write, a write inside a substitution or
  heredoc body) is text the guard cannot read: unknown. `set -C`, a backgrounded
  heredoc and a write in a function body need no rule of their own.
- **Substitutions.** Every `$(...)` and backtick is read by occurrence (two equal
  ones are two), in every folder, wherever it stands (a heredoc body too).
- A wrapper header that declares `delimited` (its command follows `--`): the word
  after the first `--` is read as the command too (`scripts/x -j 4 -- cargo build` with
  no `values=-j`). Without `delimited` the command is its first word that is no option
  (sol r3: `peak_rss.py printf '%s\n' -- cargo build` prints; its `--` is data).

**One chain of texts (review r4).** r3 read each text as a whole, but every r4 finding
sat at the border between two texts: the line and a driver it runs, a wrapper's
command, a sourced file, a PATH hit. So the texts now form one chain. A text a script
runs has the text that runs it as its parent (`Scope.parent`), and the chain is walked
both ways:
- **Down** (a child sees everything its parents know): their variable values (as in
  r3); their writes (`written_on_line` walks the chain, each write read with its own
  text's folders: `cat > run.sh <<EOF ...; scripts/instr-count -- bash run.sh` and
  `...; bash drv.sh` where drv.sh runs run.sh read the body); their PATH values; and
  an unknown folder (`Scope.bad` walks the chain: after `cd "$DEST"`, a driver run by
  absolute path starts in a folder the guard does not know, so its relative scripts
  are unknown).
- **Up**: a sourced file runs in the same shell, so its text is read INTO the
  sourcing text (its `cd`s, values and writes join that text), at any depth. Sourced
  files are read before any other script of the text, to a fixed point (a sourced
  `cd` may move where another sourced file is found). This replaces r3's regex check
  for a `cd` in a sourced file.
- **PATH** (sol r4): each PATH the chain may give (the environment's, and each
  assigned value with `$PATH` standing for each other candidate; other variables
  through their values) is searched on its own, and the first hit of each is read.
  More than 16 candidates, or one the guard cannot read, is unknown. PATH set inside
  an `eval` or a sourced file counts.
- **HOME** is an ordinary variable (sol r4): `~` is `$HOME`, and the line's own
  `HOME=` joins the environment's value.
- **Write targets** go through their variables' values as script words do (sol r4:
  `out=/tmp/job.sh; ... > "$out"`). A value the guard cannot read still matches only by
  a literal last part. A first draft made such a redirect target match every script:
  it refused 3 of the 848 scratch files (`git ls-files > "$TRACKED"`,
  `> "$here/probes/$name.out"`) and closed little: a script named by a value the
  guard cannot read is itself unknown already. ⟨r5, corrected⟩ What is left is a
  script named by a literal path that equals the value at run time
  (`T=$(mktemp); echo cargo build > "$T"; bash /tmp/tmp.Ab12`). A line can spell such
  a path only when it can predict it (a fixed name built at run time, `out=$(pwd)/x`
  run as `bash x`), so it is rare, but it is possible, and the guard does not see it
  when the unknown value has no literal last part. Proposed as a card below.
- **A command's own operands** are not writes of the scripts that command runs, through
  any depth (each command carries a tag; a read knows the commands that started it:
  `Ctx.origins`). So `scripts/instr-count -- bash run.sh` after a heredoc into run.sh
  reads the body, and `python3 retry.py /tmp/drv` reads /tmp/drv instead of calling it
  "written on this line". A redirect is never such an operand.
- **Not writes** (Fable r4): `rm`, `unlink`, `rmdir`, `mkdir`, `touch` (an empty or
  removed file runs nothing), `git add|rm|status|commit|...`, the source operands of
  `mv`/`cp`/`git mv` (only the last operand is written, unless `-t`), and commands that
  only read: `sed` without `-i`, `awk` without `-i` whose program neither redirects nor
  calls `system`, `sort` without `-o`, `python3 -m py_compile`, `less`, `nl`, `jq`,
  `md5sum` and the like.
- **Code.** A name the code binds as a `def`/`lambda`/JS function parameter or a
  `for`/`as` target has no literal value (Fable r4: `def sh(args)` beside `args = [...]`).
  A process call whose program is the code's own arguments (`subprocess.run(sys.argv[1:])`,
  directly or through one assignment) reads each tail of the arguments the invocation
  passes as a command (`python3 retry.py /tmp/drv` reads /tmp/drv; with no arguments
  it runs nothing). Where the arguments cannot be seen (code read from stdin) it is
  unknown. The call also stays "opaque", so a guarded name in the code's strings
  still makes it unknown (`["cargo"] + sys.argv[1:]`).
- **Supervisor** (sol r4): on overrun the refusal is printed first; the kill is a
  signal, the worker is not waited for, and the log line is written by a detached child
  with no standard streams. A worker that answers but gives no exit status within a
  second is refused too.
- Smaller: `D+=x` makes D unknown (it was read as a command named `D+=x`); the file
  memo is keyed by a serial number of the text that runs the file (never reused, unlike
  `id()`) and by the file's arguments.

**Review r5.** Proofs P111-P141 in `/work/.al-sem/tools-notes/tls256/proofs.md`.
- **An unreadable PATH** (P1-1: a venv's `activate`, `export PATH="$(pwd)/bin:$PATH"`,
  `PATH="$(npm bin):$PATH" git status`). A bare name is unknown from an unreadable
  PATH candidate only when the environment's PATH does not find it outside the roots
  (a system tool), and the text does not define it as a shell function (`f() {`,
  `function f`: the stock `deactivate`). `PATH=$X:$PATH; driver` stays unknown. The
  hits the guard can read are read either way. An unreadable folder counts once
  (`$__X`). `$(pwd)` is `$PWD`, and `$PWD` is the text's folders. `export PATH` keeps
  PATH's value. `case` words and patterns are no commands. More than 16 PATH orders
  (the stock `activate`) search each folder alone beside the environment's PATH: the
  first hit of any order is a hit of one of them, so this reads a superset.
- **Sources first** (P1-2). Sourced files are read to a fixed point before any
  command is judged. When a source added a place, the text is walked again (at most 4
  walks), and the folder cache follows the text's values (a version key).
- **`env VAR=... cmd`** gives VAR a value (P1-3).
- **cp/mv into a folder** (P1-4) write `folder/basename(src)`. A destination is a
  folder when there are several sources, it ends in `/`, it is `.`/`..`, or it exists
  as one. A copy's destination is read as its source's text; a destination that does
  not exist yet is a write, not "missing".
- **git's options before the subcommand** (`-C`, `-c`, `--git-dir`, ...) (P1-5).
- P2s: a value is read through its own variables (3 levels); one still unreadable
  matches a script by its literal last part. `$OLDPWD` is unknown. A line-set
  variable's empty reading is no folder change (`WT=/abs; cd $WT/sub`). Code's argv
  tails are read from argv[1] and at a known command word only. awk writes only with
  `print > "f"`, a pipe or `system(`, not a comparison. The supervisor's exit-status
  grace is 1 s.
- **From the real-commands regression** (below), six false-refusal classes, fixed:
  a whole `$P` the line gives values to is kept, and run_file leaves it to its value
  readings (`P=x.py; python3 $P run` read `run` as the script); a word that names the
  script it runs through a value is no write of it; `perf` is a wrapper (its command
  is read; this also catches `perf stat cargo build`); in a text that runs in order, a
  write after a run does not reach that run (`bash run.sh; python3 say.py run.sh`;
  not with `&`, a loop, a function, `trap`, setsid/nohup/coproc/disown); a bash array
  value is no subshell (`pids+=($!)`); a repo script named in code counts only beside
  a process start or a code load (`runpy`, `SourceFileLoader`, `import_module`,
  `require`, ...), so `ast.parse(open('scripts/cdo-speed').read())` runs nothing.
  ⟨Deviation, stated⟩ The last one narrows a review r1 (sol) row: `python3 -c
  'print(open("scripts/cdo-gate").read())'` was refused under a timing and now passes;
  the test row became `runpy.run_path("scripts/cdo-speed")`, refused.

**Measured, review r5** (server1, 2026-12-08; the r4 head 91cd0924c against this
one, both in-process; scripts `/tmp/claude-1000/s/675964388041/scratchpad/r6/census6.py`
and `.../r5/realcmds.py`):
- The 848 scratch files: 10 newly refused, 2 no longer refused, the same in both
  states. 7 newly refused are measurement scripts that run `$BIN`, `$exe` or `$B`
  under `perf stat ... --`: perf is a wrapper now, and a command through a variable
  in a file is unknown. 3 are probes that load `scripts/cdo-speed` with
  SourceFileLoader and run `perf stat ... *args`. Both are what the design means to
  catch. The 2 no longer refused are `corpus-grep.sh` copies (`FLAGS+=("$1")`, the
  array fix). No exception. The whole set 9.6 s against 8.0 s; the slowest file
  2.6 s.
- 67 ordinary lines (r4's 64 plus a stock venv `activate`, `export
  PATH="$(pwd)/bin:$PATH"; git status`, `PATH="$(npm bin):$PATH" git status`): 0
  newly refused; the two PATH lines no longer refused under a timing. The stock venv
  is still refused, in both versions (carded in r6).
- **Real commands, tools lane only** (5,528 unique Bash commands this lane ran;
  other lanes' transcripts were not readable). Run in-process through master's
  guard and this one, from this worktree (repo scripts judged by this worktree's
  headers), states H (another session's untimed hold) and T (a timing):
  master refused H 128, T 2,228; this guard H 320, T 2,389. Newly refused: H 226,
  T 190. Of those, about 198 (H) and 108 (T) name a path that no longer exists (a
  removed scratch file or worktree, read as missing: the recorded line cannot be
  replayed; ⟨r6, Fable⟩ the triage script put 18 more H lines, whose missing path
  lies past the 200 characters it kept, among the catches); the rest, about 28 (H)
  and 82 (T), are the design's catches: code that starts
  processes the guard cannot read (probes, `measure.py` that runs alsem on CDO), a
  `cargo test` plus `$bin` stress script, a script written by `git show` or `sed`
  then run, a `mktemp` script, `ln -s` to bash, and `cdo-slot run --timed` timing
  scripts under T. No longer refused: H 34, T 29: `cdo-slot run -- <CDO cmd>` (D6:
  the slot queues it), the `ast.parse` lines, and `$S`/`$G`/`$C` drivers read through
  their values (`bash $G --dry-run` with G=scripts/cdo-gate). Six false-refusal
  classes were found and fixed (listed above; before them: newly refused H 234,
  T 187). Each judgement took at most 0.053 s. 110 of these lines (repo-relative,
  no private paths) are a test fixture, `tests/tooling/real_commands.jsonl`.

**Review r6** (the last round: sol's four blockers, Fable's cards 1-3 and 6, the
venv). Proofs P142-P149.
- **Order for writes only where it is certain** (sol B1, Fable 1, 2). A text has no
  order when an `&` operator (not `&&`, `&>`, `>&`, `|&`) or a `for`, `while`,
  `until`, `select` or `trap` word stands anywhere in it (`{ for ...`, `( ... ) &`
  hid them), as well as for a function or setsid/nohup/coproc/disown. And order
  counts only for a read started straight from the writing text: a read through a
  file (run twice, from a loop, or leaving a job behind) sees every write.
- **A copy's source as the line leaves it** (sol B2, Fable 3): its file and every
  write into it, read as a script would be (`printf ... > src.sh; cp src.sh x.sh;
  bash x.sh`). A copy cycle ends at the depth limit.
- **An inherited `$P`** (sol B3): the r5 rule that leaves `$P` to the readings with
  the line's values holds only when P is not inherited (from a text that runs this
  one, or the environment); else `bash "$P"` stays unknown (`false && P=x`).
- **Sources inside sourced files** (sol B4): each source command reads its file once
  per walk, and a walk again (after a new place) reads every sourced file again, so
  `source ./outer.sh` with `source ./workspace.env; alsem analyze "$WS"` inside is a
  CDO run. `sourced` only tells a new place; the read stack cuts a cycle.
- **A copied cargo, alsem or aldump** is judged by that name too (Fable 6: `cp
  target/release-fast/alsem /tmp/x/before && /tmp/x/before analyze <CDO>`).
- **The stock venv: tried and reverted.** Fable's one-line fix (`cygpath` never
  unknown from an unreadable PATH) passed the stock `activate`, but sol's confirm
  showed it exempts the name everywhere: `PATH="$(cat /tmp/bin-dir):$PATH" cygpath
  -u .` with a building `cygpath` shim passed a timing. A name exemption is wrong, so
  the fix is reverted and the venv is carded (see "Carded in review r6"). The
  unmodified stock file stays as the card's fixture (`venv2`, its row expects the
  refusal); `venv3` is the same file with `cygpath` made `realpath`, which passes and
  carries proofs P140/P141 (re-run on it).

**Measured, review r6** (server1, 2026-12-08; the r6 head a627b9b7f against this one):
the 5,528 real commands: H 320, T 2,389, the same lines refused as at a627b9b7f (0
newly refused, 0 no longer refused; at most 0.068 s each). The 848 scratch files: 0
moved. The 67 ordinary lines: only the stock venv line moved, allowed with the
`cygpath` fix; after its revert it is refused again, as at a627b9b7f. Scripts: `/tmp/claude-1000/s/675964388041/scratchpad/r7/` (census7.py,
realcmds.out.jsonl) and `.../r6/r6fix.py` (the reviewers' repros).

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
- **Measured, review r3** (server1, 2026-12-08; the r2 hook 55ba9785f against this
  one, both in-process; script
  `/tmp/claude-1000/s/675964388041/scratchpad/r4/census4.py`). "Refused" means
  under another session's untimed hold or under a timing.
  - The 848 scratch files: 5 newly refused, 0.6 %, the same 5 in both states. 2 run
    `scripts/host-suspended` of a worktree still on master, whose scripts have no
    header yet (gone once TLS-256 lands). 2 are qc.py: `from . import x` is now
    read, and a module it imports has a call the guard cannot read. 1 (eng181) runs
    a binary the same script writes with `cp`: a write whose text the guard cannot
    read (rule 3). No file went from refused to allowed for a dropped reason; 47
    went from "build" to "unknown" (both refused). No exception; the slowest file
    1.0 s; the whole set 11.6 s against r2's 21.3 s.
  - 53 ordinary command lines (git, cargo, `scripts/...`, `cd X && ...`, heredocs,
    `python3 -c`, `D=...; bash $D/...`, `for`, `pushd`, `env -C`): 2 newly refused,
    in both states. Both are `cd <this worktree> && scripts/x` started in a worktree
    on master: the start folder is now read too, and its `scripts/x` has no header
    yet. After TLS-256 lands every worktree has headers, and both copies are judged
    by them.
  - The variable rule's own cost: with "a variable the environment does not set is
    unknown" (the first r3 draft) 2 more scratch files were refused
    (`OUT=...; "$OUT/alsem-scratch"`, `D=...; $D/heat.sh`), and the test row
    `D=@T@/fx; bash $D/run.sh` turned unknown. Reading such a variable as empty too
    (where the text sets it) removed them; a variable nothing sets stays unknown.
  - Fable's 435 KiB big.py (5,500 strings): r2 14-27 s in-process (on a loaded
    host), r3 0.12-0.36 s; the whole hook under a timing 1.1 s.
- **Measured, review r4** (server1, 2026-12-08; the r3 head 8b3bfcbc0 against this
  one, both in-process and both given this worktree's repository; script
  `/tmp/claude-1000/s/675964388041/scratchpad/r5/census5.py`):
  - The 848 scratch files: 0 newly refused, 0 no longer refused, in both states; no
    class moved. No exception. The whole set 21.3 s against r3's 25.3 s; the slowest
    file 3.9 s (`land-grammar/validate-grammar.sh`; r3 1.3 s), under the 10 s
    deadline. The first r4 draft took 17-23 s on it: every script read re-resolved
    every write of the chain; the writes are now resolved once per text
    (`write_index`).
  - 64 ordinary command lines (r3's 53, plus 11 new: write a scratch script, run
    it, then `rm`, `mv` or `git add` it; `sed -n`, `awk`, `py_compile` before a run;
    `export PATH="$HOME/.cargo/bin:$PATH"; git status`; `mkdir -p x && cd x && ls`;
    `source scripts/awake-clock; git log`): 0 newly refused; 3 no longer refused
    (the run-then-`rm`/`mv` lines, which r3 refused as "written on this line").
  - A harness note: run outside a worktree, the r3 copy read every repo script of
    a lane's worktree as text and took minutes on one file (`e159-chain2.sh`); the
    census gives both copies this worktree's repository so both judge repo scripts
    by their headers, as the installed hook does.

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
- Comments and docstrings are blanked before the call scan, so an example in them is
  no call. A docstring is a triple-quoted string that is a statement of its own: at
  the start of its line and outside any bracket (r3, Fable: one inside a call's
  parentheses is its argument). Another triple-quoted string is read as a one-line
  string (a real call's argument stays readable).
- Review r3: calls are found in a copy of the code with every string's contents
  blanked, and their arguments read from the code at the same place, so a string
  that holds call text (`print("subprocess.run(['cargo', 'build'])")`) is no call.
- Import aliases are read, never written into the code (r3: rewriting changed string
  contents): `import os, subprocess as sp`, `from subprocess import (run as go,
  call)` over several lines, `r = subprocess.run`.
- Review r3: a recognized call whose program the guard cannot find, positionally or
  as `args=` (sol: `subprocess.run(args=[...])`), is unknown, never skipped.
- Review r3: `python3 -m mod`, `-c "import mod"`, `import a.b` and `from pkg import
  mod` (`pkg/mod.py`) and `from . import x` read the module where it resolves beside
  the file or in a folder of the text (`mod.py`, `mod/__init__.py`, `mod/__main__.py`).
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
(`D=/tmp/x; bash $D/run.sh`) is read with each value (r3: see Variables). One it still cannot resolve is
a command-line unknown (counted under another session's untimed hold only when the
line names CDO, today's rule); inside a file it is a file's unknown. Not changed,
by Q1's text: `source ~/.bashrc` is read, and an unknown inside it (Fable's sample:
lesspipe's `eval "$(...)"`) is a file's unknown, refused under another session's
untimed hold; `. "$HOME/.cargo/env"` is read where it exists (it passes) and is a
missing file where it does not.

**Same line (Fable r1; r3).** A nested line's commands (a substitution, `bash -c`,
`eval`) are part of the outer text, so a write or a `cd` in them is seen wherever it
stands. No order is read for folders and values: see "Line-wide unions". Writes
read order since r5 (see "Review r5").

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
`skip=`. Review r3: a runner after a keyword that starts a command (`if`, `then`,
`else`, `elif`, `do`, `while`, `until`, `time`, `{`, `!`, `sudo`, `command`) counts too;
the header grammar gains `delimited` (after `wrapper`; `scripts/instr-count` has it).

## Carded separately

`flock ... cmd`, `find -exec`, `git rebase --exec`, a commit's
pre-commit hook, Python imports from anywhere but beside the file or the text's
folders (site-packages, PYTHONPATH), `function f { ... }`: TLS-258 (S P2-6).
`perf stat ... cmd` left that card in r5: perf is read as a wrapper now (the
real-commands regression).

Carded in review r5 (the coordinator's list; not fixed here):
- sed's `w file` command and `s///w file` flag (a write the guard does not see).
- A worker stuck in uninterruptible I/O that still holds stdout/stderr.
- A child script's write not seen by its parent or a sibling (writes flow down the
  chain only).
- A sourced library's `cd "$(dirname ...)"` (a folder change the guard cannot read
  inside a sourced file). Tried and reverted in TLS-262 (below); carded TLS-271.
- `mkdir -p x && cd x && <relative script>`, refused under a hold (the new folder's
  contents are not known). Tried and reverted in TLS-262; carded TLS-271.

Proposed as cards (found in r5, not fixed):
- A script named by a literal path that equals an unreadable value at run time (see
  "Write targets").
- The stock python venv `activate` (carded in r6, a known false refusal): refused
  under another session's hold and a timing, for its Windows-only `cygpath`, which no
  PATH finds, inside the substitution that gives VIRTUAL_ENV, so it reads like
  `PATH=$X:$PATH; driver`. Exempting the name is wrong (sol r6 confirm:
  `PATH="$(cat /tmp/bin-dir):$PATH" cygpath -u .` with a building shim then passes a
  timing). A fix needs order: a name run inside the substitution that makes a PATH
  value cannot be found by that value. No command of the tools lane's 5,528 sources a
  venv; `venv/bin/python` works without activating. Fixture: `venv2` (the unmodified
  stock file). Tried and reverted in TLS-262; carded TLS-271.

Carded in review r6 (the reviewers' remaining items; not fixed here):
- Fable 4: cp/mv into a folder with a source the guard does not name: `cp $S
  stage/` (the name is taken from the word, not its value), a glob (`cp new/*.sh
  stage/`), a folder source (`cp -r new/. stage/`), `rsync -a new/ stage/`. Allowed
  at r5 and by master too. Fix: take the name from the value; a glob, folder source
  or rsync writes "something in the folder" (unknown for every script under it).
- Fable 5: perf options with a value not in its list hide the command (`perf stat
  --timeout 1000 cargo build`, `--log-fd 3`). Fix: also read each tail at a known
  command word, as `code_guarded` does.
- Fable 7: a `for` list of scripts is read as writes of them (`for s in a.sh b.sh;
  do bash $s; done` refused under another's hold, a false refusal; none in the
  5,528). Fix: a `for`/`select`/`case` head writes nothing. Tried and reverted in
  TLS-262 (the head's words catch body writes the guard cannot read); carded TLS-271.
- sol: unreadable writer forms (sed's embedded write targets, a wholly unresolved
  redirect target) and a worker stuck in kernel I/O holding the output descriptors
  (the 1 s grace does not cover it); both already carded above.

Header coverage ignores
tracked symlinks only if any exist (none today); measured size/depth limits are
recorded here before tests pin them.

## TLS-262 (2026-12-08): `${N:-w}` read; the four carded false refusals reverted

What stays: `path_values` gives `${N:-w}` and `${N-w}` (w plain text) N's values and
w, and still calls the word unknown. So a write through it is matched by those values
(it closes a master hole: `echo cargo build > ${OUT:-run.sh}; bash run.sh` and
`OUT=run.sh; ... > ${OUT:-zz.sh}; bash run.sh` were allowed under a timing and are
refused now), while a script word, a `cd` folder or a PATH value through it stays
unknown as on master. Review r2 (Fable) showed why the read side must not use the
values: `local`, `((...))` and `let` are not read as assignments, a quoted
`'${S:-d1}'` loses its quotes, and `${D-d1}` with D empty is a bare `cd` (so `S=1;
let S=2; bash d${S:-1}/w.sh` and `D=; cd ${D-d1} && bash run.sh` build). The values
are not given at all when w holds a `~` (bash expands it) or a glob, or when a value of N holds
a `$` or a backtick: the guard's values lose their quotes, so `S='$PATH'` (plain text
`$PATH`) looks like `S="$PATH"` (sol r1, 7).

The first round removed all four carded false refusals. Review r1 (Fable, sol;
`/work/.al-sem/tools-notes/tls262/{fable,sol}-code-r1.md`) found new fail-opens in
each: lines the branch allowed under a timing that build, and master refused. The
coordinator's decision: revert rules 2 and 4, keep 1 and 3 only if made sound. Both
were then reverted too, for holes the asked-for fixes do not close. All four are
carded TLS-271:

1. **A name inside the substitution that makes a PATH value** (venv `activate`'s
   `cygpath`). The rule read `$(cygpath a)` as empty while no PATH finds `cygpath`.
   Broken by: a newline inside the substitution (`$(cygpath a` newline
   `echo /evil)`), a `command_not_found_handle` (it prints on a miss), and, beyond
   the review, any command the guard cannot read that may put the name into a PATH
   folder first (`python3 -c ...`, `tar x`): the "no PATH finds it" check looks at
   the files as they are now. The venv row itself runs `python3 -c`, so a sound rule
   would refuse it anyway.
2. **`mkdir -p x && cd x`** (a new folder holds only what the line writes there).
   Broken by: a folder two levels deep (`cd a; cd b`) not listed, `git worktree add`
   (in GIT_NO_WRITE), writes the guard cannot name (`> "$F"` after `read`, `sed -n
   'w f'`), `shopt -s cdable_vars`, and bash searching PATH for a script missing in
   the new folder.
3. **`for`/`select`/`case` heads read as writes.** The head's words are what
   catches a body that writes `$s` in a form the guard cannot read. Without them
   `for s in run.sh; do sed -n "w $s" build.sh; bash $s; done` and the same with
   `python3 -c "shutil.copy('build.sh', '$s')"` were allowed (checked on the guard);
   an unresolved-redirect rule (sol 5) closes neither.
4. **`cd "$(dirname "${BASH_SOURCE[0]}")"`** read as the file's own folder. Bash
   keeps the name as written, so after another `cd` (or with CDPATH) it goes
   elsewhere; a copied file kept the original's folder; a hard link re-entered under
   the read stack's inode key.

Regression (the tools lane's 5,528 real commands, master 45f8ab048 against the
branch, in-process, states H and T): every verdict and reason the same; newly
refused 0, no longer refused 0 (the kept `${N:-w}` reading un-refuses none of them).
Slowest judgement 0.032 s (master's 0.039 s), rerun after the r2 fix.

Found on the way, master the same (for TLS-271): `cygpath() {...}; ...; env cygpath
b` passes the function exemption though `env` skips functions (Fable P2-2); a bare
name a line's opaque command creates in a PATH folder is not seen (`bare_hits` needs
the file now).

## TLS-270 (2026-12-08): a relative `cd` must exist from every folder of the set

The hole (master had it): `Scope.folders` kept a relative `cd` target when it led to an
existing folder from ANY folder of the set. `mkdir -p d1/d1 && cd d1 && cd d1 && bash
../../x.sh`: `d1` exists from the start folder, so `d1/d1` (made on the line) was never
listed, `../../x.sh` was read from the wrong folders, and the `x.sh` that runs (it may
build) was missed. Two more shapes of it: Fable's TLS-262 r1 P1-1 (`mkdir -p a/b; echo
cargo build > a/b/run.sh; cd a; cd b; bash run.sh` with `a`, `b` existing and a harmless
`run.sh` in the start folder) and `cp -r n1 b; (cd a); cd b; bash x.sh` with `a/b`
existing and `b` not (`cd b` runs from the start folder; `echo ... > b/run.sh` there is
already caught by the written-earlier name match, a `cp -r` is a write the guard does
not see). Master allows all three under a timing; each builds.

The rule: for every folder f of the fixed point and every relative target t (one a
value-skip may drop aside), f/t must be an existing folder; else the folders are unknown
(`_fbad`), so a relative script is refused under a timing (and, as a file unknown, under
another session's untimed hold). It only tightens: master's check ("exists from one
folder") is the case f = some folder; now it is every folder. An absolute target and
`..` are never caught (f/t is t, or a parent that exists).

The cost: the set has no order, so a single `cd d1 && bash run.sh` is unknown too (`d1/d1`
does not exist, and a loop, a function or `trap ... DEBUG` may run the `cd` twice), and
`cd a && cd b && bash run.sh` with no `./b` cannot be told from the third shape above.
Both are KNOWN FALSE REFUSALS, carded by the coordinator (a repetition-count refinement).
The test rows that meant to test something else (the memo per folder, a folder change
anywhere on the line) now `cd` into absolute folders. Regression (the 5,528 real
commands, master against the branch, states H and T): newly refused 0, no longer refused
0; only reasons with a relative `cd` changed wording (they name the folder now).
Discrimination proof: `/work/.al-sem/tools-notes/tls270/proofs.md`.

In words, the cost is wider than two shapes: every relative `cd` target that does
not land on an existing folder from every folder of the set is unknown. Only an
absolute target, `.` or a lone `..` passes. So `cd /abs/d1 && cd ../d2 && bash run.sh`
is refused too (`../d2` from the start folder is missing). The same holds in code (a
relative `cwd=`/`chdir`), which shares the target list.

Reviews (Fable r1 and r2, `/work/.al-sem/tools-notes/tls270/fable-code-r{1,2}.md`):
- Still open, as on master: the `$PWD` form of the repro (`bash $PWD/../x.sh` after
  nested `cd`s) is allowed. TLS-274 carries it: r1 tried a fix, and r2 found that it
  loosened two families, so it was taken back out.
- Carded by the coordinator, not fixed here: a relative PATH folder searched from the
  known folders when the folders are unknown (r1 P2-3), and the physical `..` and
  `env` forms (r1 P3-3).
- Added rows: `cd /abs/ga/gb && cd .. && bash only.sh` (a `..` read from a folder a
  `cd` reached) and a relative `cwd=` in code.

## TLS-274 (2026-12-08): every read that depends on the folders asks whether they are known

The root cause (card item 7): `bad()` (the folders are not known) was asked by one
reader only, a relative script. Three others read from the known folders and never
asked: a bare name found by a relative PATH folder (`bare_hits`), a module that `-c`/
`-m` code imports from its folder, and a script path made from `$PWD`. So `PATH=bin:
$PATH; cd "$(pwd)/n1" && tool`, `cd "$(pwd)/n1" && python3 -c 'import mod'` and
`mkdir -p n1/n1 && cd n1 && cd n1 && bash $PWD/../x.sh` built under a timing.

The rule, in one place (`script_places`): when the folders are not known, each of these
reads adds a file unknown (`cd`; it counts under another session's untimed hold too:
the script may be a CDO run). The reads from the known folders are still done, so a
build or CDO run found there is still named. In detail:
- R1. A bare name: when a PATH the text may search has a relative folder (an empty one
  included). An absolute PATH folder finds the same file from every folder; what that
  file does from an unknown folder is its own text's business (its scope's `bad()`
  is the parent's, so its own relative reads ask). Review r1 (N1): also when a PATH
  value of the chain reads the shell's folder (`PATH=$PWD/bin`, `$(pwd)/bin`, through
  a variable too) and the folders are unknown or the text sets PWD.
- R2. A python module: only for code with no file (`-c`, `-m`, stdin), which finds
  modules in its folder. A file's modules are found beside the file (`optional=True`,
  as before; reading them from the folders too stays, as on master).
- R3. A script word that reads the shell's folder (`$PWD`, `${PWD...}`, `$OLDPWD`,
  `$(pwd)`): when the folders are not known (a), when the guard cannot read the word
  (b: `${PWD#x}`, `$OLDPWD`; before, a line unknown that an untimed hold let through),
  or when the text sets PWD itself (c: `PWD=n1; bash $PWD/c2.sh` runs n1/c2.sh).
  `$PWD`'s values are still every folder of the set (Fable's TLS-270 r2 fix: keep the
  values, add the reason), so `declare -x PWD; bash $PWD/cdo.sh` still finds the CDO run.
  Review r1 (N2): "reads the shell's folder" is asked of the word's values too
  (`D=$PWD; bash $D/../x.sh`): `path_values` marks the scope (`_pwd_read`) when any
  text it reads, the word or a value, matches `PWD_REF` (`reads_pwd`).

The folder set itself (`Scope.folders`):
- R4. A `$PWD` in a `cd` target is each folder of the set (a marker, replaced per
  folder), not the start folder alone: `cd "$PWD/m1" && cd "$PWD/m1"` reaches m1/m1, and
  `D=$PWD; cd "$D/n1"` is checked from every folder as a relative `n1` is (TLS-270).
- R5. On a text that sets PWD, a target through `$PWD` is also unknown.
- R6. `{ local PWD=x`, `echo PWD=x`: any PWD assignment in a command marks PWD set
  (collect_vars read only a leading `local`/`declare`); so does PWD named by a
  declaring word behind a keyword (`{ local PWD`, `unset PWD`, pinned by a row). The
  clause marks `export PWD` and `readonly PWD` too, which keep the value: a cost only,
  carded as a relaxation (review r2: dropping them let CDO runs through an indirect PWD
  set pass, TLS-276 item 7).
- R7. A target with `..` is also taken physically (`realpath`): `cd -P`, `set -P`,
  `env -C` and code's `chdir` resolve `lk/..` to the parent of the folder `lk` links to.
- R8. `env -iC d` (joined short options), `sudo -D d`/`--chdir=d`: their folder.
- R9. `env -S "-C d cmd"`: the value is walked after `env`, so its options are env's.
- R10-R12, code: a word-list call (`run(["env", "-C", d, ...])`) has its folder noted
  as a shell line's; `os.fchdir` and Popen's 10th positional argument (cwd) are unknown.

Each new piece only adds: hazards (R1-R3, R5), folders (R4, R7-R10, all through
`add_target` or the fixed point) or `cd_bad` (R11, R12). R4 keeps master's value (the
start folder is the marker replaced by `fs[0]`). Measured against master in-process, in
four states (another session's timed and untimed hold, the session's own timed and
untimed hold): see the CHANGELOG entry for the counts. Discrimination proofs, one per
rule: `/work/.al-sem/tools-notes/tls274/proofs.md`.

Still open: `nsenter --wd=`, `unshare --wd=`, `systemd-run --working-directory=` and
`find -execdir` (the guard does not read these wrappers' commands at all: TLS-258),
`getattr(os, "ch" + "dir")`, a PATH folder through an expansion the guard cannot read
(`PATH=${PWD#x}/bin`, a line unknown as before), and Fable's r1 card-it list (TLS-276).

Accepted on purpose (orchestrator, after Fable r1): a relative script that is not in the
start folder but is in a folder the line now reaches is read there, and master's
"missing" refusal goes. The guard judges what runs: a harmless script is allowed under a
timing too, a build as any build, and every CDO variant stays refused.

## TLS-276 (2026-12-08): sudo, `function NAME {`, and more folder and value forms

Item 10 (`collect_vars` reads a command from `words[0]`, so an assignment that is the
first command of a group, `{ PATH=...; tool; }`, `then D=x`, gives no value) is moved to
TLS-277. Reading those assignments, and the r1 "may not run" rule built to judge them
(B2), let through lines master refuses: Fable r2 found `if [ -n "$DRY" ]; then A=-n;
fi; bash $A cdo.sh`, where a value for A stops `readings` from making the reading with
`$A` dropped (R2-B1), and more. Both were reverted to master's behaviour (orchestrator,
r2 cap); `collect_vars` is master's but for items 7 and 11.

C1 (r1, Fable): `program_word` and `guarded_segment` did not skip `function NAME`:
`function f { bash cdo.sh; }` read `function` as the program and ran nothing, in every
state, on master too. Both now skip `function NAME` when a `{` follows.

r1, B1: `${N:-w}` with a value of N holding a `$` gave no path at all, only a line
unknown, so an untimed hold let `D=$X; bash ${D:-fx}/cdo.sh` through (master too). The
`w` alternative is now read, with the same reason.

r1, P11: the refused hazard said and logged is the first known one (cdo, build) before
an unknown, so the log of `PATH+=:d/bin; tool` says `hazard=cdo` only through item 11's
value (a row reads the log, as TLS-268's `cargo {te,tes}st` row does).

The rest, each only adding a hazard, a value or `cd_bad`:
- S1. `sudo_options`/`sudo_readings`: sudo's `-h`/`--host` take the next word when it is
  no option (sudo's rule; help otherwise). Each `-h` is rewritten both ways (dropped, or
  `--host=HOST`), and `guarded_segment` and `note_folder` judge every reading.
- S2. `sudo_shell`: `-s`/`-i`/`--shell`/`--login` run the words joined as a command line
  (sudo quotes them; read as written, fail closed), or stdin with none.
- S3. `sudo -R`/`--chroot`/`-i`/`--login`: `cd_bad`.
- C1. A process call's positional cwd (`run`/`call`/`check_*` too) or `*a`: `cd_bad`.
- C2. `python3 < f.py` (`how = ("python", "stdin")`) and a relative `PYTHONPATH` read a
  file's imports with `optional="cwd"` (unknown when the folders are).
- C3. `LOADS_BY_NAME` in code: a pending check (`needs_folders`), a file unknown when the
  folders are not known, asked once the text is walked.
- C4. `chroot` anywhere in code, or a `chdir` seen in a string only: `cd_bad`.
- V1. `PWD_REF` also matches `$(pwd -P)`, `$(realpath ..)`, `$(readlink ..)`, `$(dirs ..)`
  and `${DIRSTACK...}`.
- V2. A declaring word with a name the guard cannot read, or a bare nameref: `"*"` in
  `unknown_vars` (`Scope.unknown(name)` answers for every name); a nameref with a target:
  the target.
- V3. `D+=v` also gives D the value `${D}v` (it stays in `unknown_vars`).
- V4. `run_file` keeps the line unknown of an unreadable script name and also reads the
  word through its values.
- V5. In `path_values` "set to a value the guard cannot read" is said before "nothing sets
  it", and `script_places` makes that reason, and "too deep", a file unknown; so is a bare
  name's PATH unknown when the text sets PATH unreadably.

Not done: item 8 (per-command folders; see the CHANGELOG), items 9 and 14 (relaxations),
item 10 (moved to TLS-277, above).
Proofs: `/work/.al-sem/tools-notes/tls276/proofs.md`.

## TLS-277 (2026-12-09): item 10, with the "may not run" rule

`collect_vars` skips the reserved words (`RESERVED`) and `function NAME` before the
command, so a group-first assignment gives its value. Reading it must not let through
what master refuses, so each assignment is marked set for certain (`Scope.sure`) or only
where it may not run (`Scope.cond`); `maybe_unset(sc, n)` holds when n has only `cond`
assignments and the environment does not set it.

- `may_not_run(sg, blocks, prev, prev_cd)` walks each segment's leading reserved words
  with a block stack. `cond`: after `&&` (unless the command before is a `cd`/`pushd`
  that runs: the guard reads every folder change as one that succeeds), `||`, `|`, `|&`;
  before `|`, `&`; in a subshell; in an `if`/`while`/`until`/`case` block, or a group;
  in a `for`/`select` block opened by an earlier segment; after `f()` or `function f`;
  first after any reserved word (Fable's R2-2/R2-3 line: `! D=x` and `time D=x` always
  run, but master never read them, so they stay unknown under a timing). `case`, `for`
  and `select` skip their next word (`case fi in`); `coproc NAME` skips its name before a
  compound command.
- `collect_vars`: a prefix (`D=x cmd`) or an `env D=x` assignment is `cond`; `A=$A`
  marks nothing; a `for D in` list that is empty marks nothing, one of expansions only
  (`"$@"`) or a `select` is `cond`.
- `path_values`: a `maybe_unset` variable is read as unset too, with the reason
  "nothing the guard reads sets for certain" (a line unknown: refused under a timing).
- `readings`: the reading with `$A` dropped is kept when `may_be_empty(A)`: A has only
  `cond` assignments (the environment is not asked about A itself: Fable r1, B2, an
  exported `EV=`), or a value that is only expansions of a variable that may be empty (a
  variable the line does not set and the environment holds empty, blank or not at all, a
  `may_be_empty` one, or A itself when nothing sets A for certain).
- `readings` (Fable r1, B1): a substituted reading whose value holds a whole-word
  expansion is read again (`if c; then A=-n; fi; B="$A cdo.sh"; bash $B`; master's own
  `A=cdo.sh; B="$A arg"; bash $B`, allowed in both holds), three levels deep. Past
  three, in this re-read or in `may_be_empty`, the segment gets a line unknown
  `too-deep` (refused under a timing; orchestrator ruling) and the value may be empty.
  `A=$A` (a reading that equals the segment) is not re-read.
- `collect_vars` (Fable r2, R2-1): a group-first self-assignment (`{ X=$X; }`, `then
  X=${X}`, `X=$X$X`) is not read, as on master; read, `may_be_empty` asked the environment
  about X and lost the reading with `$X` dropped (`TO=-v`: `timeout -v 9 cargo build`).
  The root (the environment asked about X in `X=$X`) is on the card.
- Accepted: `if c; then A=-n; fi; B="$A $A"; bash $B fx/safe/cdo.sh` is allowed in every
  state (master: unknown under a timing); every reading names the harmless script.
- `run_file`'s `python3 $P` carve-out is unchanged (see the CHANGELOG for the
  measurement).

Not done: TLS-277 items 1-9, and `cd nonexist && A=-n; bash $A cdo.sh` (allowed under
both holds: an assignment after a `cd` counts as running). A `case` pattern with `|`
(`case "$c" in $p|$p/*)`) is still split as a pipeline: one real command is newly
refused under an untimed hold through it (`$p/*` read as a command, p set in a loop
body). A second is newly refused under a timing as `too-deep` (`cur=$M`, then
`cur=$(...)` in a loop). Proofs:
`/work/.al-sem/tools-notes/tls277/proofs.md`.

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

Review r5 added: `cdo_slot_guard_real_commands`, 110 real commands of the tools lane
(84 Nothing, 21 Build, 3 Cdo, 2 Unknown), each asserted free, under the session's
own untimed hold, another's untimed hold and a timing, run from the repository root;
rows for every r5 fix in `cdo_slot_guard_reads_scripts` (two venv `activate` files,
the PATH lines, sources, `env`, cp/mv, git options, nested values, `$PWD`, argv tails,
awk, the six regression classes).
