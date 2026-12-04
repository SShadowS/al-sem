# Project slash commands

Versioned on purpose: each encodes project doctrine.

| Command | What it does |
|---------|--------------|
| `/triage-wave` | FP-triage a wave of new L5 detectors on a real workspace, one subagent per detector, then gate >30%-FP detectors to opt-in. |

`/orchestrate` and `/issue` (the autonomous GitHub-issue flow, executor
`scripts/agentflow/`) were retired on 2026-12-03 (TLS-230): kraken and its coord
board replaced them. Their history: the design spec
`docs/superpowers/specs/2026-09-13-issue-orchestrator-design.md` and the
per-issue ledgers under `.agent/issue-*/`.
