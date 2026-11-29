# table-events fixture (ENG-167)

`alsem events table` and the global-trigger decider (`src/program/model/global_triggers.rs`).
`tests/cli/cli_events_table.rs` states each expectation by hand from this text.

- `ws/` (TE Probe): the workspace. Depends on both apps below.
- `dep-src/` (TE Dep Src): shipped WITH its source. `D Subs` subscribes to `D Item`'s
  `OnAfterDeleteEvent`, a table the workspace never writes.
- `dep-sym/` (TE Dep Sym): shipped WITHOUT source. Its public subscribers are in its symbols:
  `D Item` `OnAfterInsertEvent`, a `GetGlobalTableTriggerMask` setup and an `OnGlobalRename`
  runner (the only `OnGlobal*` runner, so only rename is touched). Its
  local `D Quiet` subscriber is not in the symbols at all.

| Table, operation | Answer | Why |
| --- | --- | --- |
| T Doc insert | runs | `DocAfterInsert` + the `OnInsert` trigger |
| T Doc delete | runs | `DocBeforeDelete` + the table extension's `OnAfterDelete` |
| T Doc validate `Name` | runs | `OnValidate` trigger + `DocNameAfterValidate` |
| T Line insert | conditional | only the manual `LineBeforeInsert` |
| T Line modify | runs | `LineAfterModify` |
| T Lone insert | runs | global trigger on: `LiteralSetup` tests `TableId = Database::"T Lone"` |
| T Doc insert, global | off | `LiteralSetup` names only T Lone |
| any table modify, global | conditional, listed once | `DataSetup` sets the flag only when a setup record says so: one entry of the answer's conditional section (`every table — modify`); each op refers to it, and its own answer stays its own code's (T Lone modify: none-observed) |
| any table rename | unknown | TE Dep Sym's mask setup subscriber is in its symbols; its body is not |
| every table | gap stated | "not searched: local event subscribers of TE Dep Sym" (its local `D Quiet` subscriber) |
| T Lone delete, D Quiet insert | none-observed | nothing in the apps searched; TE Dep Sym named as not searched || D Item delete | runs | the dependency subscriber `ItemAfterDelete` + `D Item Ext`'s `OnBeforeDelete` (a workspace table extension of another app's table) |
| D Item validate `Ext Note` | runs | the extension field's own `OnValidate` |
| D Item insert | runs | `ItemAfterInsert`, read from TE Dep Sym's symbols |
| D Item modify | conditional | `S Manual` is `EventSubscriberInstance = Manual` in TE Dep Sym's symbols |
| T Line delete | runs | `LineAfterDeleteByNumber` names the table by number (`50101`) |
| T Line validate `No.` | runs | `LineNoAfterValidate` (no field trigger): the field shown as the attribute writes it |
| D Quiet delete | conditional | `QuietAfterDelete` is declared under `#if CLEAN99`, which `app.json`'s `preprocessorSymbols` (`CLEAN98`) does not define |
| D Quiet modify | runs | `QuietAfterModify` is under `#if not CLEAN99`: compiled under those symbols, labelled "under #if not CLEAN99" |
| T Arm A / T Arm B delete | unknown | `Arm Ext` (src/Arms.al) has two whole-object `#if` arms extending T Arm A and T Arm B; a whole-object arm carries no build context in the IR, so its `OnAfterDelete` may run on either table |
| T Arm A / T Arm B insert | unknown | `Arm Ext Two` is declared in two files (src/ArmsTwoA.al under `#if CLEAN99`, src/ArmsTwoB.al under `#if not CLEAN99`); both files' arms are candidates for its `OnAfterInsert` |
| S Table, every operation | unknown | a table of TE Dep Sym: a symbol file holds no table trigger (its `OnDelete` is not seen); the gap is named |

The unreadable-attribute case (`(Database::"U T")`, not valid for alc) is a workspace the test
writes itself.

Ids 50100-50399. Rebuild the packages (run in this directory) with alc 18.0.41
(`/opt/al-tool/al` in the kraken image) against a package cache holding Microsoft's System
symbols for BC 28.0, `Microsoft_System_28.0.50197.0.app` (the System app symbol package any
BC 28 workspace's `.alpackages` holds, or bc-dev's symbol download of a BC 28 server):

```
mkdir -p /tmp/te-cache && cp <a BC 28 .alpackages>/Microsoft_System_28.0.50197.0.app /tmp/te-cache/
/opt/al-tool/al compile /project:dep-src /packagecachepath:/tmp/te-cache "/out:ws/.alpackages/probe_TE Dep Src_1.0.0.0.app"
cp "ws/.alpackages/probe_TE Dep Src_1.0.0.0.app" /tmp/te-cache/
/opt/al-tool/al compile /project:dep-sym /packagecachepath:/tmp/te-cache /out:/tmp/te-dep-sym-full.app
python3 strip-src.py /tmp/te-dep-sym-full.app "ws/.alpackages/probe_TE Dep Sym_1.0.0.0.app"
```

`strip-src.py` removes the TE Dep Sym package's `src/` entries (alc puts the source in every
package; a package without it is what a symbol-only dependency looks like) and rewrites the
package header's content length.
