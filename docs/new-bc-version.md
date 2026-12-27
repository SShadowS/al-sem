# When a new Business Central version comes out

al-sem holds a few lists that were read from Microsoft's own files. No gate notices when Microsoft changes them, so
check them by hand once per version:

1. **The tables the change log always logs** (`ALWAYS_LOGGED` in `src/engine/l5/global_writes.rs`; `prove` answers
   `unknown` for a write to one). With a checkout of `microsoft/BCApps` at the new version:

   ```bash
   BCAPPS=<checkout> cargo test -p al-sem --lib always_logged_is_microsofts_list -- --ignored
   ```

   It fails when a table came or went, when a table of Base Application has another number, or when another codeunit of
   Base Application adds some. It reads the W1 layer only, and compares the platform's tables by name: check their
   numbers in the symbols of the package `System`. Not read either: Microsoft's other apps, which can add tables through
   the event `OnAfterIsAlwaysLoggedTable` (search the checkout for it). Put a new table into a group of its own whose
   `since` is the version it was read in, and give the test that group's place in the list. Keep the old groups as long
   as older versions are in use. A table that Microsoft removed can stay in the list: take it out of the test's
   comparison, not out of the group.
2. **The platform's functions**: `src/program/resolve/builtins.rs` says how to make that list again.
