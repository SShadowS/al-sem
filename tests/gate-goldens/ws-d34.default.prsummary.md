### ⛔ Transaction integrity — 1 critical, 1 high

**CRITICAL**  [d34-commit-in-loop] Commit inside a nested loop
  App: PT/D34 Commit In Loop 1.0.0.0  —  "D34 Demo".NestedCommit()
  ws:src/Codeunit.al:21  for loop
  ws:src/Codeunit.al:22  Commit (loop depth 2)
  coverage: complete

**HIGH**  [d34-commit-in-loop] Commit inside a loop
  App: PT/D34 Commit In Loop 1.0.0.0  —  "D34 Demo".DirectCommitInLoop()
  ws:src/Codeunit.al:8  for loop
  ws:src/Codeunit.al:10  Commit
  coverage: complete

_d34-commit-in-loop: 1 call inside a loop to a routine that commits not reported (--detector d34-commit-in-callee lists them)._