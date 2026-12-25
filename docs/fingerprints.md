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

Neither key drives inline `// al-sem-ignore` suppression; that matches check, file and line. For d1, a
comment at a database operation silences that operation for every loop that reaches it. For an operation
in a dependency, the comment stands at the loop's call that leads there. One at a loop, on a line with
no operation d1 reports, silences the loop's finding. When a comment at a loop or at such a call
silences operations that other loops reach too, a note of the run says so.
`--baseline` matches `fingerprint` only. A finding it lists is still shown again, marked "Changed since
the baseline", when it ranks higher than when it was accepted, or when a d1 loop reaches a database
operation that no accepted loop had, or one that ranks higher than it did (ENG-963). An entry holds
this in `severity` and `operations` (each operation's `fingerprint` with its severity); one written
before those fields existed is matched by `fingerprint` alone until the next `--update-baseline`. An
operation that another accepted loop had is only counted, in a note.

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
| A `Modify` or a `Get` on the same variable added above the findings | changes for the findings on the operations it renumbers; not for d1 and d4, whose keys name the loop | same |

`tests/cli/cli_tls403_fingerprint_edits.rs` pins each row for d1, d3, d4, d10, d22
and d34, one fixture and one edit per row, with `--single-app` on a workspace with no
dependencies. Other checks and shapes are not measured there: d60, for one, keys the loop
and the variable as d4 does. For d1, d4, d18 and d60 a renamed variable changes the loose key
when the table is unknown.

**d1 reports a loop, not an operation** (ENG-1024). Its keys name the loop: by its kind, and for
a `repeat` that visits every row of a record also by that record. What the loop reaches is in
neither key, so an operation added to the loop, or taken out of it, changes neither. Another loop
of the same kind (over the same record) added above it changes the `fingerprint` only.
The operations a `--baseline` entry lists do have keys that name them. So an edit that renumbers or
renames an operation (the last two rows of the table) brings an accepted loop back, although its own
`fingerprint` stays. When at least as many of its accepted operations are gone from the run as new
ones came, the text says that they may only have been renumbered or renamed, and the JSON has
`changedSinceAccepted.maybeRenamed: true`. An operation added above
one of the same kind and variable takes its key, so the text can name the old one as the new one.

**Keys can be reused.** An added operation that becomes the first of its kind on a
variable takes the keys the old first one had. In the `Get` row, the added `Get` is a new
d3 finding with both keys of the loop's first `Get`, whose own d3 finding gets a new
`fingerprint`. So a `--baseline` file suppresses the new finding and reports the old one
as new, and pairing on keys (below) names the old one as new too. The count of new
findings is still right. ENG-733 is the card to fix this. A baseline still suppresses every finding whose
`fingerprint` an edit leaves the same (d1's only when its operations keep their keys too, see above);
across the last two rows, compare on `looseFingerprint` as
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
  - d1: the kind of loop, and the table of the record that a `repeat` visits every row of (its
    name when the table is unknown). Not the tables the loop reaches. The other loops of one kind
    in one object share a key.
- Every other check builds its loose key by cutting the routine out of `rootCauseKey`,
  and adds the table of the finding's own operation.
  What is left can still hold text that belongs to the routine, so for these a move can
  change `looseFingerprint`: a parameter that changes position (d19, d32) and the event
  (d38).
