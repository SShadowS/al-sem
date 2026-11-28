# table-events-lookalike fixture (ENG-167, sol r9)

- `dep/` (TE Lookalike): shipped WITHOUT source. Its codeunit 49 is named
  `GlobalTriggerManagement` but is not the Base Application's (another app); its public
  subscriber `L Subs.Log` subscribes to its `OnAfterOnDatabaseInsert`. The symbols record
  the publisher by number (`"49"`), so only its resolved identity tells it apart.
- `ws/` (TE Lookalike Ws): depends on it. `K Setup` turns insert on for every table.

| Table, operation | Answer | Why |
| --- | --- | --- |
| K T insert, global | off | the only `OnAfterOnDatabaseInsert` subscriber is bound to the lookalike, so it is no runner |

Rebuild the package (run in this directory). It was built with alc 18.0.41.62505
(`/opt/al-tool/al` in the kraken image) against a package cache holding only Microsoft's
System symbols for BC 28.0, `Microsoft_System_28.0.50197.0.app` (the System app symbol
package any BC 28 workspace's `.alpackages` holds, or bc-dev's symbol download of a BC 28
server):

```
mkdir -p /tmp/te-cache && cp <a BC 28 .alpackages>/Microsoft_System_28.0.50197.0.app /tmp/te-cache/
/opt/al-tool/al compile /project:dep /packagecachepath:/tmp/te-cache /out:/tmp/te-lookalike-full.app
python3 ../table-events/strip-src.py /tmp/te-lookalike-full.app "ws/.alpackages/probe_TE Lookalike_1.0.0.0.app"
```

`strip-src.py` removes the `src/` entries (alc puts the source in every package; a package
without it is what a symbol-only dependency looks like) and rewrites the package header's
content length.
