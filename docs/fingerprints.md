# Comparing two reports: `fingerprint` and `looseFingerprint`

Moved here unchanged from the README (2026-12-01). Tools that compare two `alsem analyze`
JSON reports depend on these rules.

Each finding in `--format json` carries two keys:

- `fingerprint` — the same problem **in the same routine**. Baselines use it.
- `looseFingerprint` — the same problem **in the same object**, with the routine ignored.
  Move the code into another procedure of the same object and it stays the same, unless
  a check-specific part of the loose key changes with it (Limits below: d19, d32, d38).
  For d4, d18 and d60 a renamed record variable does not matter either (when its table
  is known), nor for d22 (its table is always known), and for d59 neither does a
  parameter that changes position. It is **not unique**: several findings can share one
  (same check, object and loose key below).

Neither key holds a count or a set of tables that a more precise analysis can change:
`affectedTables` is in the report, not in `fingerprint`. A check whose finding is about
one table keeps that table in its key.

The report's `fingerprintScheme` (`al-sem/v2`) names how both keys are built. **Compare
two reports only when their `fingerprintScheme` is equal**: across schemes every key
differs, so every finding would look new. SARIF carries the same name as its
`fingerprints` key.

Neither key drives inline `// al-sem-ignore` suppression; that matches check, file and line.
`--baseline` matches `fingerprint` only.

## What an edit does to the keys

Neither key holds a file path, a line or a column. A place in a routine (a record operation,
a call, a loop) is named by its kind, the record variable or the callee as written, and its
count among the places with that same kind and variable or callee in the routine (ENG-28).
So:

| Edit (as tested) | `fingerprint` | `looseFingerprint` |
|---|---|---|
| The object moved to another file and its routines swapped | same | same |
| A local the findings do not name, renamed | same | same |
| A statement of another kind (a `Message` call) added above the findings | same | same |
| The findings' own record variables renamed | changes | same (the tables are known) |
| A `Modify` or a `Get` on the same variable added above the findings | changes for the findings on the operations it renumbers; not for d4, whose key names the loop and the variable | same |

`tests/cli/cli_tls403_fingerprint_edits.rs` pins each row for d1, d3, d4, d10, d22
and d34, one fixture and one edit per row, with `--single-app` on a workspace with no
dependencies. Other checks and shapes are not measured there: d60, for one, keys the loop
and the variable as d4 does. For d4, d18 and d60 a renamed variable changes the loose key
when the table is unknown.

**Keys can be reused.** An added operation that becomes the first of its kind on a
variable takes the keys the old first one had. In the `Get` row, the added `Get` is a new
d3 finding with both keys of the loop's first `Get`, whose own d3 finding gets a new
`fingerprint`. So a `--baseline` file suppresses the new finding and reports the old one
as new, and pairing on keys (below) names the old one as new too. The count of new
findings is still right. ENG-733 is the card to fix this. A baseline still suppresses every finding whose `fingerprint` an
edit leaves the same; across the last two rows, compare on `looseFingerprint` as
described below, and read the pairing as a count, not as which statement is new.

Moving code into another procedure of the same object changes `fingerprint` (it names the
routine). `looseFingerprint` stays, provided the check-specific parts its loose key keeps
(listed under Limits) do not change too: for d19 and d32 a parameter position, for d38 the
event. `tests/cli/cli_loose_fingerprint.rs` runs such moves.

To count **new** findings between a before and an after report, count per
`looseFingerprint` value k: **new = Σ max(0, after(k) − before(k))**. To say *which*
findings are new, first pair findings equal on **both** keys, then pair the rest on
`looseFingerprint`; what is left unpaired in the after report is new. Pair in that order:
an equal `fingerprint` does not always mean an equal `looseFingerprint`.

Compare like with like: no `--baseline` and no `--limit`, and the same `--scope`,
`--min-severity`, `--detector`/`--preset` and dependencies on both sides. Inline
`// al-sem-ignore` suppression is always on, so a suppression comment added or removed
between the two runs also makes a finding look fixed or new. Otherwise findings drop out
before the JSON is written and look new or fixed.

Limits:

- Counting cancels out: fix one problem and add another with the same key in the same
  object, and you get 0 new.
- Each check below keeps these parts in its loose key, on top of the check and the
  object. The object is the anchor's object, except for d7 (the cycle's first object)
  and d45 (the publisher's object).
  - d4, d18, d22, d60: the table (and the literal key or field). The record variable
    name only when the table is unknown, which d22 never is (it fires on its own table).
  - d9, d8, d50: nothing more. Their tables are every table a transaction span writes,
    which a more precise analysis can change, so all such findings of one object share
    one loose key (the `fingerprint` still tells them apart). The same for a policy
    pin's tables (its loose key is the rule). d2: the event raised in the loop.
  - d39–d42: the called routine, its parameter position and the caller's record table.
    When the caller's table does not resolve it is `?`, so two such findings through
    one called routine and parameter position share a key.
  - d16: the obsolete routine called. d57: the global variable.
  - d43: the event and the object of the code that raises it. Its tables are the ones a
    subscriber skips, which a more precise analysis can change (ENG-746), so the d43
    findings of one event and raising object share a loose key.
  - d44: the event and the kind (write/write or read/write), not the tables: two
    subscribers of one event in one object share it.
  - d12, d45, d59: the event (the event is the routine, so renaming it is a new key;
    d45 also the exposed table);
    d59 also the parameter name; two overloads of one event whose guard parameter has
    the same name share a d59 key.
  - d48: the object that holds the loop, and the IO kind and method.
  - d7: the events and objects of the cycle.
  - d1, when the finding is on a workspace loop's call into a dependency: the called
    routine's name. Not the tables, which change with the dependency. Two such calls to
    routines of one name share a key.
- Every other check builds its loose key by cutting the routine out of `rootCauseKey`,
  and adds the table of the finding's own operation.
  What is left can still hold text that belongs to the routine, so for these a move can
  change `looseFingerprint`: a parameter that changes position (d19, d32) and the event
  (d38).
