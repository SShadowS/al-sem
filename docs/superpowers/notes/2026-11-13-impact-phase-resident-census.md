# CDO gate: would the impact phase gain from a resident engine? (TLS-38 census)

TLS-38 asked whether `cdo-gate`'s impact phase (`output_cdo::cdo_impact*`) would get faster if its `alsem impact` calls asked one resident
engine instead of each rebuilding everything. **Result: no. It would get slower. TLS-38 stops
at the census.** This was decided from the code and from existing measurements, with no new
CDO run.

## What the phase runs

Two tests, run at the same time, start five one-shot `alsem impact` processes at once:

| test | calls (run at once) |
|---|---|
| `cdo_impact_ratchets` (`tests/cli/cli_impact.rs`) | `--diff` JSON, `--diff` human, `--routine <one routine>` JSON |
| `cdo_impact_base_ratchets` (`tests/cli/cli_impact_base.rs`) | `--base HEAD~5 --no-tests` JSON, `--base HEAD~5` human |

TLS-28's note (`2026-11-12-impact-shared-sited.md`) measures each call alone (`release-fast`,
CDO).
Run one after another, the five would take about x2.0 the wall time, even on `release-fast`, that
they take run together on the `cdo` profile (from the private measurements). **The phase is fast because its five processes
share the host's cores.** It is CPU-bound, not build-bound.

## What a resident engine would change

- **The asks would run one at a time.** `src/mcp/pool.rs` keeps one worker thread per
  (workspace, universe), and that worker owns one engine child. `engine-ask` and `alsem mcp`
  both go through it, so asks for one workspace queue up. Five asks would run in a row:
  about that x2.0, minus the builds saved.
- **Only the builds would be shared, not the per-root work.** A resident `impact` keeps the
  model and the sited graph (`SERVED_COMMANDS` in `src/engine/resident/revision.rs`). But `WITNESS_MEMO_MAX_ROOTS` is 64:
  an effects read over more roots than that computes its
  entries itself and publishes none. There the second ask of a JSON/human pair would redo nearly all
  of the first one's work. Most of an `impact` is that per-root work (digest's batches, about x0.43
  of the run in `2026-11-13-raw-half-census.md`).
- **The resident pass is serial** (the TLS-22 owner rule), while the one-shot CLI uses 8
  workers. Each ask would get slower too.
- **Memory:** such an impact can have its trees' reservation refused by the
  cross-app budget (the comment on `WITNESS_MEMO_MAX_ROOTS`).

Estimate: saving four of the five builds buys less than a third of the wall time that
losing the five-way overlap costs. **Net: slower.**

## What else the census shows (not done)

- Each JSON/human pair computes the same impact twice, so the human answer's work duplicates
  the JSON answer's. A one-shot option that writes both formats from one run would cut roughly
  two of the five processes' CPU. But that is a product feature (a new CLI option) made for a
  test, and the human path would then no longer be checked through its own run. Not proposed.
- The orchestrator asked that at least one ratchet keep the real one-shot path. Nothing changes
  here, so that holds.
