# Test tier timings when the tiers were introduced (2026-10-04)

Moved here from CLAUDE.md's "Test tiers" section: these are history, not current numbers.

Measured 2026-10-04 (dev machine, warm caches, no source edit between runs). Before,
every task ran `ci-steps all` (636 s) + `check-goldens` (299 s) + `cdo-gate` (384 s)
= **~22 min**. Now the task gate is **34 s** (65 s while `gen-syntax` still rewrote
its files and forced a full recompile — fixed the same day), and the branch gate is
`ci-steps all` (422 s) + `cdo-gate` (269 s) = **~11.5 min, once per branch**. A source
edit adds its debug rebuild on top; that part was not measured.
