# Golden triage — ENG-440: a dependency leaf keeps its own uncertainty edges

MOVED: tests/r3a5-goldens/cross-app-full-summary.r3a5.golden.json

Expected moves (from the failing differential, before regen):

- `.summaries[4]` (dependency routine `cccccccc-...:Codeunit:50300#d1b6bb59...`,
  `isDepRoutine: true`): `uncertainties` gains
  `{"kind":"record-table-unresolved","operationId":".../op0"}` and
  `hasUnresolvedCalls` goes false -> true. This is the fix itself: 50300 is a
  dependency routine solved as a leaf, and its own record-table-unresolved
  operation is a dependency-half uncertainty edge, which the leaf summary used
  to drop. The golden's own coverage for 50300 already says `directStatus:
  partial`, `reasons: [record-table-unresolved]`, so the summary now agrees
  with the coverage. In one app the solver keeps a routine's own edges the
  same way.
- `.summaries[0]` (workspace routine `33333333-...:Codeunit:71000#cd296822...`):
  `hasUnresolvedCalls` goes false -> true. It calls 50300 (its coverage lists
  50300 in `unknownTargets`, inherited partial for `record-table-unresolved`),
  and the solver passes `has_unresolved_calls` from a callee to its caller with
  no kind filter. Its `uncertainties` stay `[]`, because
  `record-table-unresolved` is a callsite-local kind and never reaches a caller.

Nothing else may move. After the regen the diff is checked to touch only this
file and only these lines.
