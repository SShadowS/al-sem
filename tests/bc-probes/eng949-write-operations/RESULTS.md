# BC measurement for ENG-949, ENG-262 and ENG-953 (BC 28.4 Linux sidecar, 2026-12-22 ~13:05Z)
App src/Probe.al (alc 18.0.41 clean, 1.0.0.0 then 1.0.0.1), Dev scope, bcdev_test_run, no handlers. Red tests carry the data.
W = Database.IsInWriteTransaction() after the operation, started from a commit (false at the start in every case).
R = a checked Codeunit.Run after it. Confirmed on Windows: see the last section.

| Operation | W | R |
|---|---|---|
| nothing | no | allowed |
| Get | no | - |
| Insert, Modify, Delete | yes | refused |
| Modify with nothing changed | yes | - |
| ModifyAll, DeleteAll, also when no row matches | yes | - |
| Truncate | yes | - |
| Rename | yes | refused |
| Rename to the same key | yes | - |
| temporary Insert, temporary Rename | no | allowed |
| temporary LockTable + FindFirst, temporary FindSet(true) | - | allowed |
| IsolatedStorage.Delete | yes | refused |
| IsolatedStorage.Delete of a missing key | yes | - |
| IsolatedStorage.SetEncrypted | yes | refused |
| IsolatedStorage.Contains | no | - |
| TaskScheduler.CreateTask (not ready) | yes | refused |
| NumberSequence.Next, .Insert | no | allowed |
| NumberSequence.Current | no | - |

- A rename is rolled back by an error and kept by a Commit.
- DataTransfer: outside install and upgrade code it raises "DataTransfer is only usable during upgrade and installation code". In install code a
  transaction is open all the time, before it and after a Commit too, so whether it opens one itself cannot be read there. Not measured: upgrade code.

## A "before" subscriber's checked run, read in the operation's trigger (ENG-953)
Validate("Long Field") on a temporary record; the subscriber does the action, then the trigger reads W and runs a codeunit checked.
| Subscriber | W in the subscriber after it | trigger: W | trigger: checked run | the run's row afterwards |
|---|---|---|---|---|
| nothing (control) | no | no | allowed | - |
| own Insert (control) | - | - | refused | - |
| checked run that writes and succeeds | no | no | allowed | kept |
| checked run that writes and fails | no | no | allowed | gone |
| the same two, then an own Insert | - | - | refused | - |
Run 1 of these cases was void: the field was named "F", and validate events of one-letter fields do not reach their subscribers.

## Windows (Cronus28, BC 28.0.54946), 2026-12-22
Same app (1.0.0.1), read test by test: every row above comes out the same, the subscriber rows,
Rename, CreateTask and both DataTransfer rows included.
Exception: IsolatedStorage.SetEncrypted measured nothing there (the container has no encryption key), so that row is BC 28.4 on Linux only.
