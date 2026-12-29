# cdo-gate's lib_cdo phase and the test layout (TLS-32), plus TLS-33's follow-up

## Each lib CDO test alone (2026-11-13)

Setup:
- the gate's `cdo` profile lib test binary (`al_sem-48da630ba59f334f`, master `00f36fad`);
- one test per process, one thread, `CDO_WS` the pinned baseline, `ENFORCE_CDO_WS=1`;
- `/usr/bin/time -v`; each run started at MemAvailable ≥ 35 GiB and load < 10;
- every test passed.

Values with `retained_emission` = 1 (the full measurements are kept privately):

| test | wall | peak RSS |
|---|---:|---:|
| `engine::resident::revision::tests::retained_emission_equals_a_composition_on_cdo` | 1 | **1** |
| `engine::l5::digest::wave2_index_tests::cdo_crossing_census` | 1.03 | 0.23 |
| `engine::l4::capability_cone::scc_set_tests::derived_only_matches_raw_fold_on_cdo` | 0.96 | 0.24 |
| `engine::l5::digest::no_path_tests::cdo_i369_no_path_rows_and_fact_ids` | 0.52 | 0.22 |
| `engine::l4::pd_solve::tests::parallel_solve_equals_the_serial_walk_on_cdo` | 0.40 | 0.24 |
| `program::dep_cache::tests::cdo_light_and_full_profiles_give_the_same_report_and_answers` | 0.24 | 0.16 |
| `engine::l4::exec_relation::tests::relation_equals_the_legacy_base_on_cdo` | 0.23 | 0.17 |
| `engine::l5::detector_context::tests_l5::parallel_direct_facts_equal_serial_on_cdo` | 0.22 | 0.18 |
| `program::resolve::reads::tests::tripwire_no_read_bypasses_the_facade_on_cdo` | 0.09 | 0.08 |
| `program::build::tests::source_overload_alias_collision_guard_group_count_pinned_on_cdo` | 0.05 | 0.08 |
| `program::build::tests::build_program_graph_over_cdo_workspace` | 0.04 | 0.08 |
| `snapshot::parse::tests::parses_all_cdo_source_units_zero_panics` | 0.03 | 0.06 |
| three `snapshot::snapshot::tests` | under 0.01 each | 0.02 each |

Sum of the walls: 4.81. The two `cdo_gate_coverage_tests` build nothing.

What the phase's peak is: `retained_emission` plus three of the next largest tests beside it, at 4
threads.
- `retained_emission` alone holds at once: a resident revision with its fold and cone store, the
  warm raw emission for many subjects, a cold composition built while the store is alive,
  and both emissions rendered to text. Cutting it is TLS-35.
- Sharing the models (the original TLS-32 idea) would not help the wall or the peak much:
  - the duplicate builds are many (the cross-app base 7×, the single-app model 3×, the snapshot
    6×), but they cost CPU, not wall;
  - `retained_emission` (unshareable: it fills its own revision) bounds the phase;
  - a shared model would stay alive for the whole run.

The census found no test that writes the disk, the env or a shared cache. Three must keep their
own builds:
- `dep_cache`: three independent profile builds;
- `tripwire_no_read`: per-thread facade hook counters;
- `retained_emission`: fills its own revision's artifacts.

## Each phase's worst peak (12 gates, 2026-11-12/13)

The container's unreclaimable memory at each phase's worst (`memory.timeline` against
`phases.times`), `lib_cdo` = 1:

| phase | worst |
|---|---:|
| `lib_cdo` (4 threads) | 1 |
| `output_cdo` | 0.90 |
| `output_cdo_impact` | 0.58 |
| `program_resolve_harness` | 0.33 |
| `lsp` | 0.19 |
| `l4_summary_differential` | 0.14 |

Every phase alone fits the container's limit with the owner's 4 GiB free. These are container
totals, other agents included, so adding two phases' peaks over-counts a little. That is safe.

## The layout chosen (TLS-32)

- `output_cdo` runs alone.
- Then the impact phase, with lane 2 beside it (harness, lsp, l4, then `lib_cdo` at 2 threads):
  - lib_cdo at 2 threads is at most the two largest tests together;
  - with impact beside it, that still keeps the owner's 4 GiB free.
- Lane 2 takes x0.93 of the impact phase's time, so it fits inside it. The test phases should go
  to ~x0.63.
- The memory check (the host bound from the orchestrator; the container bound from review r1,
  sol and Opus), read once after `output_cdo`, when neither part has allocated yet:
  - need = the impact phase's own worst (the gate's RSS over 12 gates, rounded up)
    + lib_cdo's own worst at that thread count + 4 GiB;
  - it must fit both the host's MemAvailable (the gate starts at ≥ 35 GB, sized for a serial
    gate; the host must not swap) and the container's free memory (`memory.max` minus what
    cannot be reclaimed, every agent in it counted: the owner's rule);
  - the most threads that fit win: 2, else 1, else lane 2 runs after
    the impact phase.
  - Today the container's other agents hold enough memory that 1 thread is the likely pick
    (~x0.09 of the test phases saved) and 2 threads (~x0.37) only on a quiet container. TLS-35 (`retained_emission`'s
    peak) would lower both needs.
  - `CDO_GATE_SERIAL=1` keeps every phase in a row.
- Not pinned by a test: the scheduling itself (the branch on `lane2_beside`). The test checks
  `plan_layout`'s decision through `--layout`; the summary's layout line and the landing gate
  show the rest.
- Risk to watch: in TLS-23's attempt the impact tests slowed under contention (x2.45 of
  their time alone, beside a 4-thread lib_cdo). Here lane 2 runs niced, with lib_cdo at 2 threads.
  The landing gate's impact time shows whether that holds.
- Measured, the first landing gate in the parallel layout (TLS-32's own,
  `cdo-gate-logs/20261113-091217-3487276`, 2026-11-13; host load ~195 at the speed phase's start):
  - layout: parallel, lib_cdo at 2 threads (host and container both had the memory it needs);
  - memory: headroom far above the rule, no OOM. The memory estimate was very cautious;
  - time: no gain.
    - The impact phase took x1.35 of its serial time.
    - In lane 2, harness took x1.9-x2.2 of its serial time and lib_cdo x2.0 (serial at 4 threads).
    - The parallel section took ~x0.92 of the serial one.
- Why, from the lib_cdo log (each test's time in this gate, against the census alone):

  | test | gate / alone | beside impact |
  |---|---:|---|
  | `relation_equals_the_legacy_base_on_cdo` | 2.4× | yes |
  | `derived_only_matches_raw_fold_on_cdo` | 3.0× | mostly |
  | `parallel_solve_equals_the_serial_walk_on_cdo` | 2.3× | yes |
  | `parallel_direct_facts_equal_serial_on_cdo` | 3.3× | yes |
  | `cdo_i369_no_path_rows_and_fact_ids` | 1.6× | partly |
  | `cdo_crossing_census` | 1.2× | barely |
  | `retained_emission_equals_a_composition_on_cdo` | 1.2× | no (impact had ended) |

  - The slowdown is CPU contention between the two parts, on top of the outside load. The tests
    that ran beside the impact phase took 2.3-3.3× their time alone; those after it ran near it.
  - "2 threads" is not 2 cores. Each test runs parallel code inside (rayon pools: the model
    build, TLS-29's walk, the parallel solve, the parallel direct facts), so lane 2 competes for
    every core, and the impact phase slows too.
  - The packing also hurt. libtest starts tests in name order, so one of the longest,
    `retained_emission`, started last, after the impact phase had ended.
- What could make it pay (not done; for the orchestrator):
  1. Cap lane 2's own parallelism when it runs beside the impact phase (`RAYON_NUM_THREADS` for
     its phases), so the impact phase keeps most cores. Lane 2 has that phase's length of room.
  2. Start the long lib tests first (nextest supports ordering; libtest does not).
  3. Measure again on a quieter host. Load ~195 on 22 cores makes this gate's times mostly noise
     for both layouts.
  Until then the parallel layout costs nothing in memory and gains little in
  time on a loaded host.

## TLS-36: the A/B, and serial as the default

TLS-36 did fixes 1 and 2 above: lane 2 pinned to the efficiency cores (12-19 on server1) and
`lib_cdo`'s five longest tests first. Then three gates measured the layouts (times with gate A's whole time = 1, peaks with A's
peak = 1):

| gate | layout | impact | lane 2 | lib_cdo | whole gate | peak |
|---|---|---:|---:|---:|---:|---:|
| TLS-34 landing (host load ~380) | parallel, 2 threads, no pin | 0.58 | | 0.55 | ~1.48 | 0.94 |
| A on `d234c4a6` | serial | 0.41 | 0.39 after it (harness 0.05, lsp 0.01, l4 0.02, lib 0.31) | 0.31 (long 0.24, rest 0.07) | **1** | 1 |
| B on `d234c4a6` | parallel, pinned, longest first | 0.58 | 1.05 beside it (harness 0.15, lsp 0.04, l4 0.06, lib 0.80) | 0.80 | 1.29 | 0.94 |

`output_cdo` took 0.20 in A.

- Serial took x0.77 of the parallel gate's time on the same tree. Even pinned to the efficiency
  cores, lane 2 ran 2.5-4.7× slower beside the impact phase, and the impact phase still took x1.42
  of its serial time. The pin
  keeps them off each other's cores, so the contention is elsewhere (likely memory bandwidth and
  the host's other load; not measured).
- The peak barely moves (x0.94), so memory gives no reason to prefer parallel.
- **Decision (orchestrator, 2026-11-13):** serial is the default. `CDO_GATE_LAYOUT=parallel`
  keeps the parallel layout, with the pin and the memory check, for a host where it pays.
  Longest-first stays in both layouts: it costs nothing serial.

## TLS-33 follow-up: the 60 s left in speed_build

In TLS-33's landing gate (`20261113-075414-720626`), `speed_build` took 60 s, of which the
working tree's build took 0 s.
- The 60 s were `cdo-speed`'s `cached_binary` waiting on the cache lock (`~/.cache/al-sem/
  cdo-speed/lock`).
- `merge-and-push`'s post-landing warm build of the new base (`6ad5b93f`, started when ENG-25
  landed; TLS-18) was still running when TLS-33's gate began.
- A landing's merge commit has exactly the tree its gate tested, and that gate already holds the
  tree's release-fast binary. Seeding the cache from it is TLS-34.

## TLS-35 addendum (2026-11-15): the largest test's peak is a quarter of what it was

The peak above for `retained_emission_equals_a_composition_on_cdo` and the
budget built on it are superseded.
- The test now compares one digest per subject and evicts the fold before the cold side.
  Measured alone (`cdo` profile, one test per process, 3 alternating rounds, master `5ebeba07`
  against TLS-35): peak RSS x0.24 of before; a fourth run of
  the final version (with its eviction assert) agreed.
- The four largest of these lib tests now have about the same peak (the smallest of the four
  x0.93 of the largest; the other three from the census above). lib_cdo at n threads is budgeted
  at about the n largest summed (`lib_own_mib` in `scripts/cdo-gate`).
- The opt-in parallel layout tries 4 threads down to 1. The need is the impact phase's worst +
  lane 2's worst + 4 GiB; lane 2's worst is lib_cdo's, or that of the harness/lsp/l4 phases
  before it when that is larger. Serial stays the default.
