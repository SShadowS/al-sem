# ENG-120: mimalloc's `purge_delay` stays 0 (measured on CDO and DO)

`alsem` sets mimalloc's `purge_delay` to 0 (`src/bin/alsem.rs`, `MI_OPTION_PURGE_DELAY`): freed
pages go back to the OS at once. In a one-shot `prove` profile mimalloc's own costs were 6.8 % of
CPU (TLS-86), so ENG-120 asked whether a small delay is worth it. The bar: at least 3 % CPU with
peak RSS within 1.10, on CDO and on DO (owner decision q-20261117T222509-b8512bbb: adopt only
if DO also clears it). **Result: it does not. The delay stays 0.**

All runs: server1, release-fast, a never-landing prototype that reads the delay from
`AL_SEM_PROTO_PURGE_DELAY` (0 is the shipped value). Outputs were identical across delays for
every command (stdout without `generatedAt`).

## The pinned baseline, 2026-11-17

One-shot `alsem prove` (one routine, may-commit), master a3b8f86f, 3
interleaved rounds (`/usr/bin/time`), each figure over delay 0:

| delay | CPU (median) | sys (mean) | peak RSS (median) |
|---:|---:|---:|---:|
| 0 | x1 | x1 | x1 |
| 1 | x0.95 | x0.64 | x1.021 |
| 3 | x0.97 | x0.59 | x1.024 |
| 10 | x0.94 | x0.54 | x1.026 |
| 100 | x0.93 | x0.45 | x1.029 |

The clear signal is kernel time (`madvise`, refaults); the total CPU change sits inside the
host's ±10 % noise. Raw: `/work/.al-sem/profiles/2026-11-17-eng120/purge.tsv`.

## DO (the live private workspace), 2026-11-18

Master 05beebbc. Pinned to the P-cores (`taskset -c 0-11`, perf under it too), 3 rounds with the
delay order rotated, each run gated on the host's CPU pressure (TLS-76's rule). Counted:
`cpu_core` user- and kernel-mode instructions (`perf stat`, 100 % enabled), task-clock, peak RSS.

- **(a)** DO, workspace-only: the small-model case the
  original purge_delay RSS regression came from.
- **(b)** A copy of DO outside the repositories with its dependencies, deleted after.

Means over 3 runs, delay 1 / 10 ms, each over delay 0:

| run | user instr | kernel instr | task-clock | peak RSS |
|---|---|---|---|---|
| (a) prove | x1.00 / x1.00 | x0.77 / x0.64 | x1.00 / x0.99 | x1.07 / x1.12 |
| (a) analyze | x1.00 / x1.00 | x0.79 / x0.62 | x1.00 / x0.96 | x1.05 / x1.08 |
| (b) prove | x1.00 / x1.00 | x1.11 / x0.78 | x1.02 / x0.99 | x1.04 / x1.05 |
| (b) analyze | x1.00 / x1.00 | x0.87 / x1.48 | x0.99 / x1.06 | x1.02 / x1.01 |
| (b) analyze --single-app | x1.00 / x1.00 | x0.84 / x0.74 | x0.96 / x0.98 | x1.01 / x1.03 |

- **CPU:** user-mode instructions are flat across delays (within 0.03 %): the delay changes
  only kernel work. Kernel instructions fall on the small model, but they are under 5 % of the
  total, and in (b) they are dominated by noise. Task-clock moves nowhere near 3 %.
- **Peak RSS** grows with the delay: on the small model prove reaches +7 % at 1 ms and +12 % at
  10 ms (over the 1.10 limit), analyze +5 % and +8 %; with packages +2 % to +5 %.

Raw: `/work/.al-sem/profiles/2026-11-17-eng120/do.log` (numbers only).

## Decision

Keep `purge_delay` 0: DO clears neither half of the bar. The allocator's other costs in the
profile (free-list set-up and fresh pages) mostly came from one site's maps growing again per
producer; ENG-121 fixed that site (`pd_solve`'s per-chunk scratch).
