# ENG-136 probes: how alc upper-cases a method name for its method id (2026-12-07)

alc 18.0.41.62505 (`/opt/al-tool`, .NET 10.0.15), Linux; Windows confirmation pending.

- `src/Probe.Codeunit.al`: 132 parameterless methods, each named `P<n>x<c>y` with one char `c`
  whose full uppercase is not one char (Unicode 16, as Python lists them), plus `µ`, `İ`, `ı`,
  `ſ` and the 27 chars ENG-131's fold changed, and an ASCII control.
- Compile: `/opt/al-tool/al compile /project:<this folder> /packagecachepath:<CDO .alpackages>
  /out:probe.app`. 12 AL0586 warnings (invalid identifier chars: the ligatures), no error.
- Read the ids: `SymbolReference.json` in `probe.app` (a zip), `Codeunits[0].Methods[].Id`.
- `up.cs`: .NET's `ToUpperInvariant` of each name (`dotnet run up.cs -- names.txt`).
- `all.cs`: .NET's `ToUpperInvariant` of every scalar that changes (1,504 lines).

Result: alc's 132 ids equal the hash of the .NET `ToUpperInvariant` name on all 132; the old
`str::to_uppercase` (full mapping) gave the right id on 29. `upper_identifier` equals .NET on
every scalar: only `ı` (U+0131) differs from the plain simple uppercase (it stays `ı`); `ſ`
becomes `S`.

`second/` (Fable's review probe): 15 methods with supplementary-plane chars (U+10428, U+10400,
U+1E922, U+16E80, U+10D70), the titlecase `ǅ`, a combining accent, Georgian, recent additions
(U+A7CB, U+A7CD, U+1C8A), `ƛ`, `ɤ` and a plain `i`, compiled under `LANG=C.UTF-8` and
`LANG=tr_TR.UTF-8`. The ids were the same in both locales and all 15 equal the hash of the .NET
`ToUpperInvariant` name; a supplementary char upper-cases as one scalar, not per UTF-16 unit.

.NET's answer comes from this host's ICU (78.2, Unicode 17). A Windows alc, or one on an older
ICU, may differ on chars added in Unicode 16 and 17; no AL source we know uses them.

Discrimination proofs (2026-12-07):
- `method_id` hashing `name.to_uppercase()` again: `matches_alc_ids_for_names_with_special_case_chars`
  FAILS (103 names, `P1xßy`, `P3xıy`, ...); restored: passes.
- `upper_char` without its `ı` branch: `upper_identifier_is_dotnet_to_upper_invariant` and
  `the_number_of_chars_upper_changes_is_pinned` (since renamed `the_uppercase_table_is_dotnets`,
which adds a checksum of every pair after sol's review) FAIL; restored: pass.
- `simple_upper` mapping `ᾳ ῃ ῳ` one char too low (+8, not +9): the count still 1,504, the
  checksum in `the_uppercase_table_is_dotnets` FAILS ("the uppercase table moved"); restored: the
  task gate passes.
