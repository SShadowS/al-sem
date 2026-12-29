# al-sem

al-sem is a whole-program semantic analysis engine for AL, the language of Microsoft
Dynamics 365 Business Central. It reads an AL workspace together with the dependency apps
in its `.alpackages` folder and treats them as one program. Its core is a precise call
graph: for each call in the code, it works out which procedure actually runs, also across
app boundaries. On top of that engine sit a code-quality analyzer, impact and "what does
this code do" queries, a server for AI agents, and an editor server.

It is for AL developers and teams who want to know what a change really touches, and for
AI agents that edit AL code and need the same answers.

## What you can do with it

Everything below is a subcommand of the `alsem` binary. `<ws>` is the folder that holds
your `app.json`. Run `alsem <command> --help` for every flag.

| Command | What it answers |
|---------|-----------------|
| `alsem analyze <ws>` | Code-quality findings (a database call inside a loop, a `Commit` in the wrong place, and more). Formats: terminal, JSON, SARIF, HTML, PR summary. `--baseline` and `--fail-on medium` make it a check that fails a CI build. |
| `alsem explain <ws> --routine <name>` | One procedure's "evidence card": the checks it makes, what it writes, commits and raises, what reaches it, which tests reach it, and what the engine could not see. |
| `alsem prove <ws> <routine> <question>` | Yes, no or unknown, with the reason, for one question such as `may-commit` or `writes-table:<table>`. |
| `alsem query touches <ws> --table <table>` | Which procedures touch a table, directly or through calls. |
| `alsem query effects <ws> --routine <name>` | Every database effect a procedure has, and through which calls. |
| `alsem digest <ws> --diff <patch>` | What the changed code touches. |
| `alsem impact <ws> --diff <patch>` | The impact of a change: who reaches each changed procedure, its effects and its tests. `--base <rev>` adds a before/after comparison against the merge base of `<rev>` and HEAD. |
| `alsem tests <ws> --diff <patch>` | Which tests to run first for a change, and whether that selection is complete. |
| `alsem events fanout` / `chains` / `table` / `contract` | Event publishers and their subscribers; what runs when a table's records are inserted, modified, deleted or renamed; and per workspace publisher, where it is raised, under which conditions and with which arguments (`contract`). |
| `alsem graph <ws>` | The call graph as JSONL (schema `al-sem.callgraph`), for test-selection tools. |
| `alsem fingerprint <ws>`, `alsem diff <old> <new>` | A capability summary per entry point, and what changed between two versions (the public surface other apps compile against, table schema, events, permissions). |
| `alsem policy check <ws>` | Checks team rules from a policy file (or the bundled default rules). Exits 0 also when a rule is violated or could not be judged: read the output. |
| `alsem batch <manifest>` | Runs many commands on one workspace with one shared build. |
| `alsem cache prune --dry-run` | Tidies the dependency cache under `~/.al-sem/cache/`. |
| `alsem mcp` | The context server for AI agents (see below). |

Two small examples:

```bash
alsem analyze ./MyApp --min-severity medium
alsem prove ./MyApp PostDocument may-commit
```

### What a `no` covers

Every `no` is about the loaded apps only: an app that is not loaded can add code by a page extension or an
event subscriber, and the answer does not count that code.

### Which apps are loaded

By default the commands load the dependencies the workspace needs. `--single-app` (on most
commands) analyses the workspace alone, which is faster but sees less.

The check for database calls in a loop follows calls out of the loop. A loop that starts a codeunit through a
variable (`Worker.Run(Rec)`) is not followed, so no finding there does not mean the loop is clean.

Most checks are opt-in, mostly by the owner's list after an independent judging of findings on
Microsoft's open code: name them with `--detector <ids>` or a bundle with `--preset <name>`. To accept one finding,
put `// al-sem-ignore <check-id>: <reason>` on the line above it. In CI, add `--require-dependencies`: without it, a dependency that
cannot be read only warns, and the run reports fewer findings. Comparing two JSON
reports: [docs/fingerprints.md](docs/fingerprints.md).

## Install

Prebuilt `alsem` and `al-call-hierarchy` binaries for Linux x64 and Windows x64 are
attached to each [GitHub release](https://github.com/SShadowS/al-sem/releases). The files
are named per platform (for example `alsem-linux-x64`): rename the one you need to `alsem`
(or `alsem.exe`), make it executable on Linux, and put it on your `PATH`.

### Nightly build

A pre-release named `nightly` carries a build of a recent master commit (Linux x64 and
Windows x64; a Windows binary is published only when it is validly signed). It is rebuilt
every night from the newest master commit with green CI, when there is a new one. The download
URLs stay the same from one build to the next:

```
https://github.com/SShadowS/al-sem/releases/download/nightly/<asset>
```

`<asset>` is one of `alsem-linux-x64`, `alsem-windows-x64.exe`, `al-call-hierarchy-linux-x64`,
`al-call-hierarchy-windows-x64.exe`, `aldump-linux-x64` or `aldump-windows-x64.exe`.
`--version` names the commit, for example `al-sem 3.1.0+nightly.20261209.c6015bdad9e9`, and on
a second line the commit of the AL grammar (the same on `al-call-hierarchy` and `aldump`).
The release notes link the commit and its CI run. A rebuild replaces the assets one at a time,
so for a few seconds per asset a download can fail or still get the previous build, and a
rebuild that fails part way can leave mixed or missing assets until the next run redoes it.

Only the [Nightly workflow](https://github.com/SShadowS/al-sem/actions/workflows/nightly.yml)
may write this release; nobody uploads to it by hand. To check a download:

- **Digest, every file:** on that workflow page, open the newest run on `master` that has a finished
  `publish` job (GitHub asks you to sign in to read its log). Below `nightly-publish: built from
  <commit>` it lists each file's SHA-256. Compare that with `sha256sum <file>` (Windows:
  `Get-FileHash <file>`; upper or lower case doesn't matter). The release page itself only shows
  what is there now, not what the workflow built.
- **Signature, Windows files:** `Get-AuthenticodeSignature <file>` must say `Valid`, and its
  `SignerCertificate.Subject` must start with `CN=Sleight of Hand`. The Linux files are not signed.

What a nightly guarantees: green master CI on that exact commit (GitHub's CI run for the push
of that commit to master), plus the release build's own checks (tests, signing, version and
binary checks). It is NOT a CDO gate: the larger checks on real Business Central workspaces
run outside GitHub, and the nightly neither runs them nor waits for them. A numbered release
is a commit chosen by hand.

### Build from source

You need:

- **Rust 1.96.0.** It is pinned in [rust-toolchain.toml](rust-toolchain.toml); rustup
  installs it on the first build.
- **The AL grammar**, `tree-sitter-al`, at the one commit named in
  [tree-sitter-al.commit](tree-sitter-al.commit). `cargo run -p xtask -- grammar` puts it in
  place, and brings it to the right commit after a `git pull` that changed that file.
- **On Windows**, the MSVC toolchain with its C compiler. If a path is too long, run
  `git config --global core.longpaths true` before cloning, and use a short
  `CARGO_TARGET_DIR` such as `C:\t`.
- **One target folder per checkout.** Two checkouts that share a `CARGO_TARGET_DIR` can get
  each other's build, with the other one's grammar, and cargo says nothing.

```bash
git clone https://github.com/SShadowS/al-sem
cd al-sem
cargo run -p xtask -- grammar
cargo build --profile release-ship --bin alsem --bin al-call-hierarchy
```

`release-ship` is the profile the released binaries use. It is slow to build;
`cargo build --profile release-fast` is quicker and fine for local use.

With a grammar at another commit the build stops on purpose and names that command. Moving to
a newer grammar is a change of its own:
[.claude/skills/grammar-upgrade/SKILL.md](.claude/skills/grammar-upgrade/SKILL.md).

In a git worktree the same command makes one grammar folder per commit, which all worktrees
share. To build with a clone somewhere else, set `TREE_SITTER_AL_PATH` to it; it must be at
the named commit too.

### Windows install script

`scripts/install-windows.ps1` builds `alsem`, `aldump` and `al-call-hierarchy`, stamps
them (an unstamped Windows binary runs, but without the dependency parse cache), checks
them, and copies `alsem` and `aldump` to `~/.al-sem/bin/`. The editor server is copied
only where you ask: pass `-LspDir <folder>` (repeatable) to put `al-call-hierarchy.exe`
and `alsem.exe` in an LSP package folder:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\install-windows.ps1 [-LspDir <dir>]
```

## Using it from an AI agent

`alsem mcp` speaks the Model Context Protocol (MCP), the protocol AI agents such as Claude
Code use to call tools. It keeps the built model in memory: the first call on a workspace
builds it, later calls answer from it, and an edited file is picked up by an incremental
refresh before the next answer.

```bash
claude mcp add alsem -- alsem mcp --workspace <ws>
```

Tools: `alsem_explain`, `alsem_prove`, `alsem_digest`, `alsem_query_effects`,
`alsem_query_touches`, `alsem_tests`, `alsem_impact`, `alsem_events_table`,
`alsem_status` and `alsem_refresh`. Each answer is the exact output of the matching
`alsem` command. Large answers are written to a private folder under `--output-root`
(default `~/.al-sem/mcp-out`). `--low-mem` trades some refresh speed for less memory.

## Using it from an editor

The editor server is a Language Server Protocol (LSP) server: a program an editor talks to
for language features. It gives call hierarchy ("who calls this?" and "what does this
call?", across app boundaries), code lens with reference counts, and diagnostics.

Its binary is still called `al-call-hierarchy`, the project's name before it was renamed
to al-sem. Editor packages start the server by that name and depend on the names it sends
over the protocol, so the name stays. With no arguments it serves LSP over stdin/stdout. Wiring it into an
editor extension: [LSP.md](LSP.md).

`al-call-hierarchy --project <ws> --analyze` instead prints a one-shot quality report
(complexity, size, fan-in, unused procedures) as text, JSON or CSV.

## How it works

One engine, several consumers:

```
workspace + .alpackages
  -> snapshot        find the apps and their source or symbols
  -> al-syntax       parse each file (tree-sitter) and turn it into the engine's own syntax tree
  -> program graph   every object and procedure, with app-qualified identity
  -> resolver        decide what each call targets
  -> model           calls, events, database effects per procedure
  -> detectors, queries, MCP tools, LSP views
```

`crates/al-syntax` is the only crate that touches tree-sitter. The rest of the engine
reads its syntax tree. More detail: the "Architecture" section of [CLAUDE.md](CLAUDE.md)
and [docs/architecture.md](docs/architecture.md).

`aldump` is a developer tool that prints the engine's internals. You do not need it to use
al-sem.

## Accuracy

Every call the engine finds lands in one bucket: resolved (to source, a platform built-in
or a dependency's symbols), conditionally resolved (for example interface dispatch),
provably dynamic, provably empty, ambiguous between a closed set of overloads, or
**unknown**. Unknown is a real failure to resolve a call that should have a target. Driving
it toward zero is the project's main goal.

`aldump --program-call-graph-stats <ws>` reports the counts for a workspace. The bucket
table is in the "Resolution Coverage" section of [CLAUDE.md](CLAUDE.md); the measurement
method is in [docs/resolution.md](docs/resolution.md).

## Configuration and telemetry

- Settings: `~/.al-sem/config.json`, and `.al-sem.json` in a workspace. Files from before
  the rename (`.al-call-hierarchy` names) are still read when the new ones are absent.
- The editor server sends anonymous failure-diagnostics telemetry by default in released
  builds (`alsem` sends none). It is off in development builds and CI. Turn it off with
  `AL_SEM_TELEMETRY=0`, `DO_NOT_TRACK=1`, `--no-telemetry` or the config file. What is
  sent and how it is anonymized: [docs/telemetry.md](docs/telemetry.md).

## Development

- [CLAUDE.md](CLAUDE.md) holds the build commands, the test tiers and gates, and the
  rules for golden files (saved expected outputs that tests compare against).
- Run `cargo test` for the tests and `scripts/ci-steps task` for the per-change gate.
  Format with `rustfmt <file>`, not `cargo fmt`.
- Record every feature, fix or breaking change in [CHANGELOG.md](CHANGELOG.md)
  ([Keep a Changelog](https://keepachangelog.com/) format).

## License

GPL-3.0. See [LICENSE](LICENSE).
