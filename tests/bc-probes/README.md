# BC probe pack (ENG-232)

Small AL test apps, each answering runtime questions the engine's answers depend on, measured on a real Business
Central. One folder per app: `app.json`, `src/*.al`, and `MEASURED.md` with the platform, the version, the raw results
and what each result means for the engine (with the card it settles). Nothing here is built or run by the test suite.

| App | Cards | Measured |
|---|---|---|
| `eng139-settable` | ENG-139 | BC 28.4, Linux sidecar |
| `eng232-p1` | ENG-59, ENG-61, ENG-74 | BC 28.4, Linux sidecar |

## Running a probe

On the kraken sidecar (the `bc-measure` skill has the method):
1. `kraken siphon start bc --no-wait`, then `kraken siphon status bc` until ready (a cold start takes about 3 min).
2. Compile with alc (`/opt/al-tool/al compile /project:<app> /packagecachepath:<symbols> /out:<app>/out.app`). The
   symbols come from `bcdev_symbols_download` (bc-dev MCP). Every app here has no dependencies beyond the platform.
3. Publish with `bcdev_app_publish` (server `http://bc`, instance `BC`, tenant `default`) and run its test codeunits
   with `bcdev_test_run`. A red test that reports `MEASURED ...` is the expected way results come out.
4. Uninstall and unpublish the app afterwards (`bcdev_app_uninstall`, `bcdev_app_unpublish`).
5. Write the results into the app's `MEASURED.md`, and into the cards they settle.

A new probe gets its own app id and object range (see the existing `app.json` files) so apps never collide when
published together. Windows and online runs of the same apps are ENG-234's (owner).
