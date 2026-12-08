# Golden triage — ENG-440 gap 1: the flag follows calls inside the dependency

MOVED: tests/r3a5-goldens/cross-app-full-summary.r3a5.golden.json

Expected move (from the failing differential on the rebased tree, before regen):

- `.summaries[3]` (dependency routine
  `cccccccc-...:Codeunit:50300#36dce15b...`, `isDepRoutine: true`):
  `hasUnresolvedCalls` goes false -> true. It calls the dependency routine
  `50300#d1b6bb59...` at its own `cs0` (the golden's inherited facts name
  `witnessCallsiteId .../50300#36dce15b.../cs0`), and that callee owns the
  `record-table-unresolved` hole (the r1 receipt's move). The call is inside
  the dependency, so the solve never saw it; `dependency_unresolved` now runs the
  solver's callee-to-caller rule for the flag over it. Its coverage already
  says inherited `partial` for `record-table-unresolved`, with `50300#d1b6bb59`
  in `unknownTargets`, so the summary now agrees with the coverage.
  `uncertainties` stay `[]`: the kind is callsite-local and never reaches a
  caller.

Nothing else may move; checked after the regen.
