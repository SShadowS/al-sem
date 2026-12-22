# Project slash commands

Versioned on purpose: each encodes project doctrine.

| Command | What it does |
|---------|--------------|
| `/triage-wave` | Judge a wave of L5 detectors' findings on a real workspace, one independent subagent per detector, then switch off every detector with less than half useful findings. |

`/orchestrate` and `/issue` (the autonomous GitHub-issue flow, executor
`scripts/agentflow/`) were retired on 2026-12-03 (TLS-230): kraken and its coord
board replaced them. Their history: the design spec
`docs/superpowers/specs/2026-09-13-issue-orchestrator-design.md` and the
per-issue ledgers under `.agent/issue-*/`.
