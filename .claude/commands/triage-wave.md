---
description: Judge a wave of L5 detectors' findings on a real workspace, one independent subagent per detector, then propose to the owner which detectors stay on by default.
---

Triage the new/changed L5 detectors' findings against REAL source, in parallel,
and decide each detector's tier. Use this after building a detector wave and
before shipping detectors as DEFAULT (see CLAUDE.md "New advisory L5 detector" and
"Default or opt-in"). The subagents that judge did not build the detector.

Arguments (`$ARGUMENTS`): the workspace to measure on (default: the LIVE DO workspace,
`scripts/do-ws` prints it: `$DO_WS`, else the one `DO-<commit>/Cloud` under `/work/src` in the kraken
container) and optionally an explicit list of detector ids. If none given, triage every
detector that emits findings. Truth (is a finding real?) is judged on live DO since 2026-12-20
(TLS-413); the pinned CDO baseline is for speed, regression diffs, goldens and ratchets only,
never a verdict.

**Stamp every verdict file.** Live DO moves, so the first line of each verdict or tally file
is `scripts/do-ws --stamp <the alsem binary you ran>` (`do=<commit> dirty=<n> packages=<16 hex>
alsem=<version> alsem_sha256=<16 hex>`), run with the same `DO_WS` and binary as the analysis
(resolve `WS=$(scripts/do-ws)` once; stop if it refuses). A verdict without that line cannot be
compared with a later one; never append to a file whose stamp differs.

**Public text** (CHANGELOG, commits, docs, comments) gives ratios only (a useful share, x0.93):
no counts of the workspace's objects, findings or files, no object names or paths from it.

Steps:

1. **Measure.** `cargo build --release --bin alsem`, then run the detectors on the
   workspace to JSON — `target/release/alsem analyze <ws> --preset <preset>
   --format json` (or `--detector d.. --detector d..`). Get per-detector counts
   from `.payload.summary.detectorStats` / `.byDetector`.
2. **Build the worklist.** `python .claude/skills/triage-findings/scripts/worklist.py
   <json> --scope primary` (absolute path — the skill lives in the MAIN checkout, not
   a worktree). Extract per-detector `file:line | routine | rootCause` (strip the
   `ws:` prefix; join to the workspace root; quote paths — they contain spaces).
3. **Fan out — ONE subagent per detector** (general-purpose), in a single message so
   they run concurrently. Give each: the detector's finding list, the workspace root,
   the detector source `src/engine/l5/detectors/dNN.rs` (read for the exact premise),
   and instruct it to open EACH finding's real AL source, verify the premise holds,
   and return USEFUL/NOISE/FALSE/UNSURE per finding WITH cited source evidence (loop bounds,
   var declaration, tempness, field class), plus a
   `dNN: USEFUL=n NOISE=m FALSE=k UNSURE=u useful=%` tally and any `DETECTOR-BUG:` flags. Ask for caveman-compressed output to save context.
   Batch tiny detectors (≤2 findings) into one shared agent.
4. **Propose.** Give the owner each detector's useful and false share and a proposal: default or
   opt-in. The owner decides; half useful is only the bar for a severity above `medium`. An opt-in
   move: the registry entry goes after the d51 block, the `presets.rs` name from
   DEFAULT_DETECTOR_NAMES to OPT_IN_DETECTOR_NAMES, and the detectorStats goldens are regenerated.
   Switch off first. A `DETECTOR-BUG:` gets a card with the failing case only when the fix is worth
   one; the fix brings a fixture with the wrong shape, the guard and `scripts/check-goldens`.
5. **Report** a per-detector table (useful share and false share) and the final tiers.
   Append the outcome to the wave's session-notes doc outside the repo
   (`/work/.al-sem/findings/`); anything that enters the repo gives ratios only.

Be honest both ways: never rubber-stamp a rootCause, never rationalize a real issue
away. In doubt whether a finding is true → UNSURE, and a person decides. In doubt between USEFUL
and NOISE → NOISE.
