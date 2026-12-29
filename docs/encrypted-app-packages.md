# Encrypted BC `.app` packages — identified, and read

Status: **identified 2026-10-27.** These are BC **runtime packages** (the `.NEA` form),
scrambled with a fixed, **public** RC4 key — obfuscation, not secrecy. The format is
community-documented (hougaard.com's runtime-app writeups, `SimonOfHH/D365BCAppHelper`,
`businessdev.ALbuild`'s `Expand-BcAppFile`); nothing was brute-forced. al-sem descrambles
and reads them like any other package (see "What al-sem does"). The earlier state of this
file ("no decryption attempted", "scheme and key unknown", "trailer not identified") is
superseded by the sections below.

## Samples

Runtime packages from a few private workspaces, some of them byte-identical copies (same
SHA-256) of one package.

## File layout

Offsets in bytes; integers are little-endian.

| Offset | Size | Value on every sample | Meaning |
|--------|------|-----------------------|---------|
| 0 | 4 | `NAVX` | magic |
| 4 | 4 | 40 | header size |
| 8 | 4 | 2 | header version |
| 12 | 16 | varies | a GUID (.NET `bytes_le` order) |
| 28 | 8 | varies | **RC4 stream length** (from offset 48, not 40) |
| 36 | 4 | `NAVX` | magic again |
| 40 | 8 | `2E 4E 45 41 00 00 00 01` (`.NEA`, then `00 00 00 01`) | the runtime-package mark |
| 48 | stream length | high-entropy bytes | **the RC4 stream** — descrambles to a plain zip |
| 48 + stream | the rest of the file | `NXSB` + DER | a PKCS#7/CMS `signedData` signature (see "The trailer") |

The 40-byte header is the same NAVX header a normal package has. In a normal package
the payload at offset 40 is a zip (`PK\x03\x04`); here it is the `.NEA` mark.

**The length field at offset 28 counts from offset 48** — the 8-byte mark is NOT part
of it. Cutting at `40 + length` breaks the zip's end-of-central-directory; `48 + length`
lands it exactly on the last byte. (This detail cost one failed probe before it was
pinned; the community samples show the same layout.)

Correction to the first report: the trailer is file size − 40 − payload length.
The earlier figure left out the 40-byte header.

## The scramble

RC4 with the fixed 6-byte key `15, 11, 81, 137, 184, 120`, applied from offset 48.
The key is public and has been community-documented for years; `.NEA` is the mark BC
has shipped on runtime packages all along ("Net Encrypted Archive" was Erik Hougaard's
guess at the name). Nothing here is publisher-specific or new in BC 2026 Wave 2: the
samples descramble with the same key, to zips whose entries pass their CRC check.

Runtime packages are produced by asking a BC server for the runtime form of an
installed app (`Get-BcContainerAppRuntimePackage` in BcContainerHelper), not by the AL
compiler; inside, AL source is typically replaced by transpiled `bin/*.cs` — but
**a publisher can keep the AL `src/` on purpose**
(`resourceExposurePolicy.allowDownloadingSource: true`), and then the source is readable too.

## The trailer

`NXSB` (4 bytes) followed by a DER-encoded PKCS#7/CMS `signedData` (OID
1.2.840.113549.1.7.2, SHA-256 digest) — a code-signing signature. The signer certificate
is the publisher's, chained to a public root: an Authenticode-style chain, i.e. the
publisher signed these packages with their code-signing cert and a public CA vouches for
the identity. Nothing reads
or verifies it (the zip ends before it); it is not needed to read the package.

## The header GUID

- It is **not** the app id: a package's real id (from the descrambled manifest,
  matching its `app.json`) is another GUID.
- It is stable per package build: every copy of the same package carries the same GUID.
- Its role (package id, build id, key id) remains unknown.

## What al-sem does

`src/engine/deps/app_package_zip.rs` detects the `.NEA`
mark, descrambles the stream with the public RC4 key, and opens the plain zip:
manifest, symbols and embedded source then read through the same public readers
as any plain package (`open_app_file`, `app_zip_bytes`), so the dependency loader,
ABI ingest and the LSP's embedded-source path get the real app.

`EncryptedApp` remains as the **failure channel**: a `.NEA`-marked package whose
stream cannot be descrambled (truncated file, stream past the memory cap, not a
zip) is reported by name (`payload.summary.encryptedPackages`, G3) and counted as
an unreadable dependency for that stated reason — a future format or key change
from the publisher surfaces loudly, not as silent absence.

## Not known

- What the `00 00 00 01` after `.NEA` means (the community samples show the same
  bytes; a format version is a guess).
- The header GUID's role (package id? build id?) — stable per package build, but
  not the app id.
- Whether BC verifies the `NXSB`/CMS trailer at install time.

## Getting the content

The scramble is public, so none of the old workarounds are needed any more — but
they remain the fallback if the format ever moves:

1. **Descramble and read it** (what al-sem does now): manifest, symbols and source.
2. **Use the source we have.** When the source of an app is at hand, match its package
   to that workspace by `app.json` id/name/publisher/version (not by the header GUID).
   This covers only such apps.
3. **Symbol packages from a BC server.** The dev endpoint (`/dev/packages`) returns
   symbol packages for published apps, normally with `SymbolReference.json` readable.
   The BC 28.4 sidecar (`bc-dev`) could test whether an app published from a runtime
   package comes back this way.
4. **Ask the publisher** for plain or symbols-only builds.
5. **Report it clearly.** When none applies (a future key or format change), al-sem
   names the unreadable dependency and counts edges into it as unresolved for that
   stated reason.
