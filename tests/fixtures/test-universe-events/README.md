# test-universe-events fixture

ENG-255 (`alsem tests --events`, design `/work/.al-sem/engine-notes/eng255/design.md` §8). A
production app, a source dependency and three sibling test apps. The tests copy a chosen SET of
these folders into a temporary folder with a `.git` marker (as `test-universe` does), so a hub
lives only in the copies that need it:

- **copy A** = `Prod`, `Dep`, `ProdTest`, `ProdTest2` (named hubs only, no `h:any`);
- **copy B** = `Prod`, `Dep`, `ProdTest`, `ProdTest3`, plus a file the test writes into its
  `ProdTest3` copy with a recovered parse error (`parseRecovered`, so its routines call `h:any`).
  The fixture oracles build every app folder under `tests/fixtures`, so no file here carries a
  parse error; guard 30's production app with one is written by its test too.

| Folder | What it holds |
| --- | --- |
| `Prod` | the workspace: `TUE Events` (the publishers `OnA` … `OnZ`, `OnF2` in two `#if` arms), `TUE Post` (the product raisers), `TUE Subs` (a subscriber of `OnE` that calls `PostE`, which raises `OnE` again: re-entry; a subscriber of the unraised `OnZ` that raises `OnG`: a hidden channel), `TUE Library` (a `Subtype = Normal` helper: product), `TUE FImpl` (`OnF` raised only through an interface), `TUE MImpl` (implements `Dep`'s `IDep`: `OnM`, `OnM2` raised only by dependency code), runtime-editable pages over `TUE Rec2`/`TUE Rec3` (candidate UI steps), `TUE Nav Page` (UI navigation), `TUE JRunner`/`TUE QRunner` (codeunits a dynamic `Codeunit.Run` reaches), and `TUE WS Tests` (a workspace `Subtype = Test` codeunit: the publisher `OnT`, test helpers raising `OnH` and `OnU`, two workspace tests) |
| `Dep` | a source dependency (`al-sem.dependencies.json`) with interface `IDep` and `Dep Runner`, which calls `OnM`/`OnM2` through it |
| `ProdTest` | resolved test paths: through product code, calling publishers directly, through test helpers, re-entry, the inexact raises, the pages, the dependency raise, a call of a workspace test helper |
| `ProdTest2` | named hubs only: `Codeunit.Run(Id)` (`RunsDynamic`, and `I3Both`, which also opens the candidate page of `TUE Rec3`), and its own `TUE2 RRunner` raising `OnR` |
| `ProdTest3` | copy B's test app (its test writes the broken file) |

Ids 53000-53299. Nothing here is compiled; the engine reads the source only.
