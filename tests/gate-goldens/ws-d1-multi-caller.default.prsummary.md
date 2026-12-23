### ⛔ Transaction integrity — 1 medium

**MEDIUM**  [d1-db-op-in-loop] Database operation inside a loop
  App: PT/D1 Multi Caller 1.0.0.0  —  "D1 Multi Caller".CallerA()
  ws:src/D1MultiCaller.al:26  for loop
  ws:src/D1MultiCaller.al:27  calls ModifyHelper
  ws:src/D1MultiCaller.al:19  Modify on MC Customer
  line 27, calls ModifyHelper: MC Customer (Modify 1) [medium]
  Also reached from loops without a finding of their own: ws:src/D1MultiCaller.al:34, ws:src/D1MultiCaller.al:42
  coverage: complete