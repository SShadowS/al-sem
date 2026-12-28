# A reference check for `alsem prove` (ENG-1167)

`alsem prove` answers `yes`, `no` or `unknown` to a question about AL code. A firm `no` that is wrong is the
worst answer it can give, because someone may rely on it. This check looks for such answers in a way that does
not use al-sem's own reasoning.

## How it works

1. **Programs.** A generator writes small AL programs: one table with triggers, an extension and event
   subscribers, one page on it, and a little code.
2. **Runs.** A small interpreter runs each program, over every bounded sequence of user steps. It follows rules
   that were measured on Business Central, not al-sem's code.
3. **Questions.** Where a run shows an effect, for example that a write is open when a routine starts, `alsem`
   is asked about it. A firm `no` is then wrong, because one run proves that the effect can happen.

The question about an open write is asked twice: plainly, and with `--no-dependents` (no other app calls this
one). The two are counted apart and never added up.

`unknown` is never wrong here. It is only counted.

Every rule in `rules.rs` says on which BC, how and when it was measured. `replays.rs` runs the programs of those
measurements and compares each step with BC's log, or with what a web service answered. For each rule, a test turns the rule into its opposite and expects at
least one replay to fail. **A run that comes to a point nobody has measured is cut short.** What it showed
before that point still counts; nothing after it is guessed.

## The first result

Engine: commit `8b233fc25`. Four lists, 974 programs, 22,054 runs, 9,693 questions. **All asked without
`--no-dependents`.** Asked with it later, this version gives 5,267 wrong answers too.

| Answer where a run shows the effect | Number |
|---|---|
| `yes` (right) | 823 |
| `unknown` | 3,603 |
| firm `no` (wrong) | 5,267 |

**The 5,267 are not 5,267 separate errors. One fault can fill thousands of generated programs.** They belong to five
cards. An answer that would fit two cards is counted once, under the first one in the table's order:

| Card | Wrong answers | What al-sem doesn't see |
|---|---|---|
| ENG-344 | 4,024 | a write that is open while a user's insert, change or delete runs its triggers |
| ENG-1163 | 1,128 | a write that is open while a typed value or a typed key is validated |
| ENG-1173 | 56 | a write that is open between two inserts of one web request with snapshot isolation |
| ENG-1111 | 42 | a write that is open between a row's reading and the next row, action, delete or closing |
| ENG-1133 | 17 | a page save in a procedure, after something else has changed the row |

The published version 3.1.0 gives the same wrong `no` at all 5,267 places (asked without the option).

## After the fix for ENG-344

Commit `6d7da2a9`, the same questions, compared one by one: no new wrong `no` in either way of asking.

| Card | Without `--no-dependents` | With it |
|---|---|---|
| ENG-1163 | 752 | 780 |
| ENG-1173 | 0 | 43 |
| ENG-1111 | 38 | 38 |
| ENG-1133 | 17 | 4 (13 of the 17 are about `writes-table`, which doesn't take the option) |

Without the option a caller in another app keeps many answers at `unknown`. With it that reason is gone, so more
of what al-sem doesn't see shows up as a firm `no`.

**A sixth list, a header with its lines in one web request (53 programs), was added afterwards for a known fault,
ENG-1173. It doesn't count as found.** Wrong `no`: 165 before the fix in either way of asking;
after it 0 without the option and 76 with it, none of them new.

## The big list of two statements

A fifth list holds every pair of statements from a fixed set, in a fixed set of places: 53,109 programs. Its number and hash were
fixed before the first question about it, and the author did not know which faults others had found in the
meantime. It was asked in 14 parts, on commit `8b233fc25`.

**Its question about an open write is asked with `--no-dependents` only**, to halve the time. On this version both
ways gave the same wrong `no` in every list that was asked both ways, and the same answer to each of 4,361
questions about 400 programs drawn from this list. The choice was written down before the first part ran.

**This run was blind, with three noted slips:** the author saw titles of other fault cards three times while it
went on. The programs, the rules and the table of known faults stayed as they were. The reader of the answers was
changed once, by agreement: it now accepts that an answer about a table write assumes no event subscribers but the
loaded ones, because each program is a whole app.

**It gives no hit rate, neither good nor bad.** Of the faults that others had found in the meantime, the check could
reach one, and that one was in its table already. Its reach should have been asked for before the run.

| Asked | Shapes of a wrong firm `no` | In no row of the table |
|---|---|---|
| without `--no-dependents` | 24 | 22 |
| with `--no-dependents` | 323 | 256 |

- **The 22 are probably one fault** (ENG-1133): a field's `OnValidate` saves the page's row, and a trigger that this save
  runs commits or writes another table. al-sem says that the procedure does neither. BC's logs hold such saves, but no
  `Commit` or checked `Codeunit.Run` inside one; that these commit follows from the statement, it wasn't measured.
- **The 256** were asked again on commit `2e5dbc93c`, only the smallest program of each: 230 are `unknown` there, 26 still
  a firm `no`. Of the 26, 14 have such a save too. In 10 a procedure writes that one trigger calls, and the next trigger
  starts with that write open (ENG-1163, ENG-1111). In 2 the write stands after a `Commit` in the triggers after a
  rename; no single log holds that combination (ENG-1163).
- The published version 3.1.0 says a firm `no` to all 278.

**Corrected after a review:** the interpreter went on at two points that nobody has measured: a user's edit after a
procedure had written for a row read, and a save in the key field's `OnValidate` after a commit since the rename. Such
runs are now cut short. All 278 shapes still stand, on the same programs, and no run of lists 1 to 4 and 6 is touched. In the big
list 72 of 613,186 questions lose their run, so at most 72 of its wrong answers become "not measured". It was not asked
again.

## The seventh list guards that result

The big list is far too long for every test run. The seventh list takes the smallest program of each of the 278
shapes, 142 programs. **It was chosen after the answers, so it doesn't count as found.** What is still wrong stands in
the table of known faults; an `unknown` that goes back to a firm `no` fails the test.

**What the test costs.** In its first run on GitHub (run 52271174295, 2026-12-28) the lists started last, and each of
the four parts of the suite waited for them alone at its end, for 90 to 389 seconds; the slowest part waited 116. Two
things were changed after that. The lists now start early (`.config/nextest.toml`), and 10 programs share a workspace
instead of 40, because the time per question grows with the workspace. The questions and answers are the same.

## How independent the result is

Eight wrong answers were known before. The check found **seven by a complete list and one by a chosen group, not
blind.**

- **What was fixed beforehand:** each list had its number of programs and its hash written down before the first
  question about it. No program was added, changed or dropped after an answer.
- **What the author knew:** the public list of known wrong answers. Seven of the eight had also been asked by
  hand, on tiny programs, before the design.
- **What the author did not see:** al-sem's source for these answers, and the plans to fix them.
- **Why it still says something:** the first list holds every program with at most one statement, in any of the
  places it covers. Seven of the eight need no more than that, so they had to show up. The eighth needs two
  statements and comes from a group chosen on purpose: change the row in one place, save it in another.

## What it does not cover

- **A wrong `yes`.** One run proves that something can happen. No number of runs proves that it can't.
- **Anything outside these shapes.** "No new kind of wrong answer" holds only for programs of this form: one table (in the sixth list with a header)
  with a few rows, one page, two user steps (three in one case), calls three deep. There are no loops, bulk
  writes, renames by code, `LockTable`, page parts with code of their own, interface calls, `RecordRef`, reports, try
  functions or dependencies. What the check's language can't write, it can't find.
- **Two measured rules that no program uses:** a failed checked `Codeunit.Run` rolls back, and closing the page ends
  the action.
- **Statements behind an `if`, in the big list.** For a run they add nothing: with the condition true it is the same
  program without the `if`. al-sem may still answer such code differently.
- **Not measured.** 2,626 of the first four lists' 22,054 runs were cut short:

| Runs | Point that nobody has measured |
|---|---|
| 1,040 | code changes a field of the row and nothing saves it |
| 1,012 | code changes the row while the page opens, or saves it there or in the triggers for a new row |
| 276 | the user edits, adds or deletes a row after its reading wrote or changed something |
| 191 | code saves a changed row outside an action or a value's validation |
| 62 | an action closes the page while other code still has work to do |
| 45 | three smaller points |

## The table of known faults

`faults.rs` lists the open faults by shape: the question, the place and what opened the write, each with its card
and its number of wrong answers per list and way of asking. The test fails when a shape shows up that isn't
listed, and when a number changes in either direction. **So a fix changes its own rows in the same commit.** One wrong
answer going and another one coming in the same row leaves the numbers as they were, so `main.rs` also holds a hash of
each list's wrong answers, and one of each list's questions.
