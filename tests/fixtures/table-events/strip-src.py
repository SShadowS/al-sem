"""Copy a BC .app package without its `src/` entries: a symbol-only package.

alc puts the source in every package; a package without it is what a
symbol-only dependency looks like. Used for the `table-events` fixtures'
symbol-only packages (TE Dep Sym, TE Lookalike); see their READMEs.

Usage: python3 strip-src.py <in.app> <out.app>

The .app is a 40-byte NAVX header (magic, header size, version, package id,
content length, magic) followed by a zip; the content length is rewritten
for the new zip.
"""
import io
import struct
import sys
import zipfile

src, dst = sys.argv[1], sys.argv[2]
data = open(src, "rb").read()
magic, hsize, version, pkg, _clen, magic2 = struct.unpack("<4sII16sQ4s", data[:40])
assert magic == b"NAVX" and magic2 == b"NAVX" and hsize == 40, (magic, hsize, magic2)
old = zipfile.ZipFile(io.BytesIO(data[40:]))
buf = io.BytesIO()
with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as new:
    for info in old.infolist():
        if info.filename.startswith("src/"):
            continue
        new.writestr(info, old.read(info.filename))
body = buf.getvalue()
header = struct.pack("<4sII16sQ4s", magic, hsize, version, pkg, len(body), magic2)
with open(dst, "wb") as f:
    f.write(header + body)
print("kept:", [i.filename for i in zipfile.ZipFile(io.BytesIO(body)).infolist()])
