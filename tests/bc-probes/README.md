# BC probe pack (ENG-232)

Small AL apps, each answering runtime or compile-time questions the engine's answers depend on, measured on a real
Business Central or with alc. One folder per app: `app.json`, `src/*.al`, `MEASURED.md` (the platform, the version,
the settings as measured, the results and what each means for the engine, with the card it settles) and, for an app
run on BC, `RESULTS.tsv` (the raw first line of every test's result). Nothing here is built or run by the test suite.

| App | Cards | Test codeunits | Measured |
|---|---|---|---|
| `eng139-settable` | ENG-139 | see its `MEASURED.md` | BC 28.4, Linux sidecar |
| `eng232-p1` | ENG-59, ENG-61, ENG-74 | 71675, 71677, 71679, run in that order (87 tests: 86 red by design, 1 green) | BC 28.4, Linux sidecar |
| `eng232-currreport` | ENG-74 | none: compile-only, never published | alc 18.0.41 |
| `eng494-subscriber-event` | ENG-494 | 71765 (3 tests, red by design) | BC 28.4, Linux sidecar |
| `eng187-record-state` | ENG-187, ENG-188, ENG-181 (P8), ENG-243 (P15), ENG-240 (1) (P14), ENG-182 (3) (P16) | 71740 (33 tests) and 71750 (19 tests: pages, report, XMLport), all red by design | BC 28.4, Linux sidecar |
| `eng559-run-tableno` | ENG-559 | 71776 (4 tests, red by design) | BC 28.4, Linux sidecar |

## Running an app on BC

On the kraken sidecar (the `bc-measure` skill has the method):
1. `kraken siphon start bc --no-wait`, then `kraken siphon status bc` until ready (a cold start takes about 3 min).
2. Compile with alc into a folder outside the repo:
   `/opt/al-tool/al compile /project:<app folder> /packagecachepath:<symbols> /out:<scratch>/<app>.app`.
   `<symbols>` holds the platform's `Microsoft_System` package; these apps have no other dependency. The 2026-11-28
   runs used `Microsoft_System_28.0.50197.0.app` copied from the CDO workspace's `.alpackages`
   (`bcdev_symbols_download` is the bc-dev tool for fetching symbols from the server).
3. Publish with `bcdev_app_publish` (server `http://bc`, instance `BC`, tenant `default`, `schemaUpdateMode`
   `recreate`) and run the app's test codeunits with `bcdev_test_run`.
4. Most tests are red on purpose: a result comes out as `MEASURED ...`, or as BC's own error when the error is the
   result. Write the first line of each into `RESULTS.tsv` (codeunit, method, status, message) and compare it with
   the committed one: a changed line is a changed answer. The runner's last result per codeunit may also come back
   without a method name; it repeats a named one.
5. Record the settings the results depend on in `MEASURED.md`, as measured where a test can show them (the runner's
   isolation, DisableWriteInsideTryFunctions in `eng232-p1`), and the runner's own (`bcdev_test_run` reports whether
   it honours `TestPermissions`).
6. Uninstall with data and unpublish the app afterwards (`bcdev_app_uninstall` with `deleteData`,
   `bcdev_app_unpublish`).
7. Write the results into the cards they settle.

A compile-only app is checked with alc alone, one `src` file at a time when its `MEASURED.md` says so.

A new probe gets its own app id and object range (see the existing `app.json` files) so apps never collide when
published together. Windows and online runs of the same apps are ENG-234's (owner); their `RESULTS.tsv` is diffed
against the sidecar's.

The runner is these steps rather than a script: the probes run through the bc-dev MCP tools, which a shell script
cannot call.
