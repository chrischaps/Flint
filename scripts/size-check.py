#!/usr/bin/env python3
"""What the tracked tree may carry (#759, ADR 0122). `scripts/ci.sh` runs it.

    python3 scripts/size-check.py            # check; exit 1 on a breach
    python3 scripts/size-check.py --report   # the sizes too, by area

Every game carries this whole tree as `engine/` (`git subtree add`), so every
byte here is a byte in every game clone, worktree and CI checkout. It checks
the files `git ls-files` lists, sized as git stores them (#1599): a text file
checked out CRLF on Windows is counted without the `\r` git strips on commit
(an unchanged file is its index blob, a changed one its disk bytes so
normalized), so every checkout reads what CI's Linux checkout reads:

1. **No binary is tracked twice.** Two files with the same bytes are one
   file: point the second user at the first (a scene names a path as
   `../models/x.glb`; a golden case says `golden = "<other>.png"`).
   `DUPLICATE_EXCEPTIONS` names the copies kept on purpose, with why.
2. **Textures are capped**: at most `TEXTURE_SIDE` texels a side and
   `TEXTURE_BYTES` encoded, loose or inside a `.glb`. Book images and
   golden renders are pictures, not textures, and are not held to it.
   `tools/assets/cap_textures.py` brings one under, as the renderer's own
   mip filter would.
3. **No file is over `FILE_BYTES`**, but those `FILE_EXCEPTIONS` names.
4. **The tree is under `TREE_BYTES`**, and each area under its budget in
   `AREAS`. A breach means the budget in ADR 0122 is to be argued with,
   not raised in passing.
5. **A book PNG has no alpha channel** (#1276), but those `ALPHA_EXCEPTIONS`
   names. A render or screenshot is saved RGBA with every pixel opaque;
   `tools/assets/pack_book_images.py` drops the channel, same pixels.
   **Nor does a golden render** (#1918: `crates/flint-cli/tests/golden/*.png`,
   `packages/<name>/goldens/*.png`), which `flint goldens` reads back as
   RGBA either way: `--bless` writes one packed, and a golden copied in
   from elsewhere (a WARP variant from CI's artifact) is packed with
   `pack_book_images.py --goldens`.

Standard library only: CI runs it before anything is installed.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import struct
import subprocess
import sys
import tomllib
from collections import defaultdict
from pathlib import Path

MB = 1_000_000

TEXTURE_SIDE = 2048
TEXTURE_BYTES = 3 * MB
FILE_BYTES = 8 * MB
# Over FILE_BYTES on purpose, each with why. Add one only with a reason a
# reviewer would accept; ADR 0122 lists them.
FILE_EXCEPTIONS: dict[str, str] = {}
# Copies kept on purpose, each group with why (ADR 0122 lists them).
DUPLICATE_EXCEPTIONS: dict[frozenset, str] = {
    # The bartender and patrons of the showcase game (#984): a game in the
    # checkout searches its own project, and the frozen fixtures load their
    # own copy so a change to the game never moves a golden. 2.4 MB.
    frozenset({
        "showcase_game/models/YBotWithIdle.glb",
        "tests/fixtures/scenes/models/YBotWithIdle.glb",
    }): "showcase_game plays it inside its own project; the fixtures stay frozen apart from the game",
}
# The frozen frame captures (#1087): one scene with and without a lantern,
# and a pass the lantern never reached (two cascades, bloom) is the same bytes
# in both. That sameness is what `flint frame diff` is tested on, and a
# capture's manifest names its images inside its own folder. 2.5 KB.
for _image in (
    "03-shadow_cascade_1.exr", "04-shadow_cascade_2.exr", "12-bloom_mip_0-threshold.exr",
    "12-bloom_mip_0-up.exr", "12-bloom_mip_1-down.exr",
):
    DUPLICATE_EXCEPTIONS[frozenset({
        f"tests/fixtures/frames/one_crate.flintframe/targets/{_image}",
        f"tests/fixtures/frames/two_crates.flintframe/targets/{_image}",
    })] = "a frame capture holds its own images; the pass was untouched, so its image is too"
# The budgets (ADR 0122): what the tree measured when they were set, with a
# tenth or so to grow into. 2026-11-14 (#759): 168.8 MB under 185. Reset
# 2026-11-20 when the examples left for flint-examples (#984, ADR 0131):
# 158.0 MB. Reset 2026-11-28 when the book left for flint-book (#1753):
# 162.7 MB before, 97.0 after. Held 2026-11-29 (#1918): 105.3 MB, then
# 93.1 once the goldens were packed (same pixels).
TREE_BYTES = 107 * MB
# What a game's engine/ carries, by part. The first area whose prefix
# matches a path takes it; "engine" is everything else. The book itself is
# its own repository since #1753; what is left of it here is a package's
# pages (packages/<name>/docs/, #1563) and docs/' notes and ADRs.
AREAS = [
    # 70.2; 75.3 at #1753, then 9.5 (7.9 the packages' pages); 11.0 at #1842,
    # with room for Phase 4a's pages and their images (#1734); 14.0 at 2026-12-10,
    # when the cap went: docs/ is 1.8, the rest packages' pages and images. It
    # is still counted, apart from the engine's area, and the tree's budget holds
    # it. None is no cap.
    ("book", ("docs/",), None),
    # 45.7 (#984: the 19.2 MB the fixtures borrowed); 49.9 after Phase 4a's
    # package lists (#1905), held at 37.7 by packing the goldens (#1918)
    ("tests", ("tests/", "crates/flint-cli/tests/golden/"), 50 * MB),  # and packages/<name>/goldens/ (#1745)
    ("showcase_game", ("showcase_game/",), 18 * MB),  # 16.2 (#984: its own YBot)
    # 16.1; 20.5 at #1303 (on a CRLF disk); 23.1 at #1599 as git stores it;
    # 25.2 at #1842; 28.0 at #2080, raised to 31 by Chris (ADR 0122); 31.2 at
    # #2346 (main 31.09 before it), raised to 32 by Chris; 32.04 at #2407
    # (tilt), raised to 35 by Chris. All
    # source: crates, schemas, styles, scripts, tools
    ("engine", ("",), 35 * MB),
]

BINARY = {
    ".glb", ".gltf", ".bin", ".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp",
    ".tga", ".tif", ".tiff", ".hdr", ".exr", ".ktx2", ".dds", ".ogg", ".wav",
    ".mp3", ".flac", ".mp4", ".webm", ".ttf", ".otf", ".woff", ".woff2", ".ico",
    ".zip", ".gz", ".apk", ".wasm", ".exe", ".dll", ".pdf",
}
IMAGES = {".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp", ".tga", ".hdr"}
NOT_TEXTURES = ("docs/", "crates/flint-cli/tests/golden/")
# Book PNGs whose transparency the page needs, and goldens whose render
# does, each with why (#1276, #1918).
ALPHA_EXCEPTIONS: dict[str, str] = {}

def tracked() -> tuple[list[Path], set[str]]:
    """The tracked files on disk, and every tracked path (a sparse checkout
    writes out only some)."""
    out = subprocess.run(
        ["git", "ls-files", "-z"], capture_output=True, check=True
    ).stdout.decode("utf-8")
    names = {p for p in out.split("\0") if p}
    return [Path(p) for p in sorted(names) if Path(p).is_file()], names


def git_lines(*args: str, stdin: str | None = None) -> list[str]:
    out = subprocess.run(
        ["git", *args], input=None if stdin is None else stdin.encode("utf-8"),
        capture_output=True, check=True,
    ).stdout.decode("utf-8")
    return [e for e in out.split("\0" if "-z" in args else "\n") if e]


def stored_sizes() -> dict[str, int]:
    """Each tracked file's size as git stores it (#1599). A file unchanged since
    it was staged is its index blob's size, which git already knows. A changed
    one is its size on disk, less one byte a CRLF when git stores it LF
    (`* text=auto`, which a Windows checkout writes CRLF)."""
    blobs = {e.split("\t", 1)[1]: e.split()[1] for e in git_lines("ls-files", "-s", "-z")}
    changed = set(git_lines("diff-files", "--name-only", "-z"))
    clean = [p for p in blobs if p not in changed]
    found = git_lines("cat-file", "--batch-check=%(objectsize)", stdin="\n".join(blobs[p] for p in clean))
    sizes = {p: int(n) for p, n in zip(clean, found)}
    on_disk = sorted(p for p in changed if Path(p).is_file())
    # --eol reads the working file, so ask it only of the changed ones
    eol = git_lines("--literal-pathspecs", "ls-files", "--eol", "-z", "--", *on_disk) if on_disk else []
    for entry in eol:
        # "i/lf    w/crlf  attr/text=auto      \tpath"; a binary is "i/-text"
        meta, _, p = entry.partition("\t")
        index_eol = meta.split()[0]
        data = Path(p).read_bytes()
        stored_lf = index_eol in ("i/lf", "i/none", "i/") and "attr/-text" not in meta
        sizes[p] = len(data.replace(b"\r\n", b"\n")) if stored_lf else len(data)
    return sizes


def png_size(b: bytes):
    if b[:8] == b"\x89PNG\r\n\x1a\n" and b[12:16] == b"IHDR":
        return struct.unpack(">II", b[16:24])
    return None


def jpeg_size(b: bytes):
    if b[:2] != b"\xff\xd8":
        return None
    i = 2
    while i + 9 < len(b):
        if b[i] != 0xFF:
            i += 1
            continue
        marker = b[i + 1]
        if marker in (0xD8, 0x01) or 0xD0 <= marker <= 0xD7:
            i += 2
            continue
        length = struct.unpack(">H", b[i + 2 : i + 4])[0]
        if 0xC0 <= marker <= 0xCF and marker not in (0xC4, 0xC8, 0xCC):
            h, w = struct.unpack(">HH", b[i + 5 : i + 9])
            return w, h
        i += 2 + length
    return None


def image_size(b: bytes):
    return png_size(b) or jpeg_size(b)


def glb_images(b: bytes):
    """(index, name, bytes) of every image embedded in a GLB."""
    if b[:4] != b"glTF":
        return
    off, js, binc = 12, None, b""
    while off + 8 <= len(b):
        clen, ctype = struct.unpack_from("<I4s", b, off)
        chunk = b[off + 8 : off + 8 + clen]
        if ctype == b"JSON":
            js = json.loads(chunk)
        elif ctype == b"BIN\0":
            binc = chunk
        off += 8 + clen
    for i, im in enumerate((js or {}).get("images", [])):
        if "bufferView" in im:
            v = js["bufferViews"][im["bufferView"]]
            o = v.get("byteOffset", 0)
            yield i, im.get("name", ""), binc[o : o + v["byteLength"]]


def is_book(path: str) -> bool:
    """docs/, and a package's book pages, kept in its folder (#1563)."""
    parts = path.split("/")
    return path.startswith("docs/") or (len(parts) > 3 and parts[0] == "packages" and parts[2] == "docs")


def is_package_golden(path: str) -> bool:
    """A package's goldens, their PNGs and scenes, kept in its folder (#1745):
    tests, as the kernel's list beside crates/flint-cli/tests/golden/ is."""
    parts = path.split("/")
    return len(parts) > 3 and parts[0] == "packages" and parts[2] == "goldens"


def is_golden_render(path: str) -> bool:
    """A golden PNG a case compares with (#1918): the kernel's list's, or a
    package's, beside its manifest (not a texture its scenes load)."""
    parts = path.split("/")
    if not path.endswith(".png"):
        return False
    if len(parts) == 5 and path.startswith("crates/flint-cli/tests/golden/"):
        return True
    return len(parts) == 4 and parts[0] == "packages" and parts[2] == "goldens"


def area_of(path: str) -> str:
    if is_book(path):
        return "book"
    if is_package_golden(path):
        return "tests"
    for name, prefixes, _ in AREAS:
        if any(path.startswith(p) for p in prefixes):
            return name
    return "engine"


def check(files: list[Path], names: set[str], report: bool) -> list[str]:
    problems: list[str] = []
    by_hash: dict[str, list[str]] = defaultdict(list)
    sizes: dict[str, int] = defaultdict(int)
    total = 0
    stored = stored_sizes()
    for f in files:
        p = f.as_posix()
        n = stored[p] if p in stored else f.stat().st_size
        total += n
        sizes[area_of(p)] += n
        ext = f.suffix.lower()
        if n > FILE_BYTES and p not in FILE_EXCEPTIONS:
            problems.append(f"{p}: {n / MB:.1f} MB, over the {FILE_BYTES // MB} MB a file may be")
        if ext not in BINARY:
            continue
        data = f.read_bytes()
        # An empty file holds no bytes to share (a frozen capture's empty
        # replay/skinning.bin and particles.bin, which its reader asks for, #1737)
        if data:
            by_hash[hashlib.sha256(data).hexdigest()].append(p)
        # colour type 4 or 6: grey or RGB with alpha
        if is_book(p) and png_size(data) and data[25] in (4, 6) and p not in ALPHA_EXCEPTIONS:
            problems.append(
                f"{p}: a book PNG with an alpha channel; a render's is 255 everywhere, about 8% of the file "
                f"(python tools/assets/pack_book_images.py {p}: same pixels; a needed alpha: ALPHA_EXCEPTIONS)"
            )
        if is_golden_render(p) and png_size(data) and data[25] in (4, 6) and p not in ALPHA_EXCEPTIONS:
            problems.append(
                f"{p}: a golden PNG with an alpha channel; a render's is 255 everywhere, about 40% of the file "
                f"as `RgbaImage::save` writes it (python tools/assets/pack_book_images.py --goldens: the same "
                f"golden, read back as RGBA; `flint goldens --bless` writes one packed; a needed alpha: ALPHA_EXCEPTIONS)"
            )
        if p.startswith(NOT_TEXTURES) or is_book(p) or is_package_golden(p):
            continue
        textures = []
        if ext in IMAGES:
            textures.append((p, data))
        elif ext == ".glb":
            textures += [(f"{p} image {i} {name!r}", img) for i, name, img in glb_images(data)]
        for where, img in textures:
            size = image_size(img)
            if size and max(size) > TEXTURE_SIDE:
                problems.append(
                    f"{where}: {size[0]}x{size[1]}, over {TEXTURE_SIDE} a side "
                    f"(python tools/assets/cap_textures.py)"
                )
            if len(img) > TEXTURE_BYTES:
                problems.append(
                    f"{where}: {len(img) / MB:.1f} MB, over the {TEXTURE_BYTES / MB:.0f} MB a texture may be "
                    f"(python tools/assets/cap_textures.py; a colour map as JPEG)"
                )
    for paths in by_hash.values():
        if len(paths) > 1 and frozenset(paths) not in DUPLICATE_EXCEPTIONS:
            problems.append(
                "the same bytes are tracked " + str(len(paths)) + " times: " + ", ".join(sorted(paths))
                + " (keep one and point the others' users at it)"
            )
    on_disk = {f.as_posix() for f in files}
    for missing in sorted(set(FILE_EXCEPTIONS) - names):
        problems.append(f"FILE_EXCEPTIONS names {missing}, which isn't tracked: drop it")
    groups = {frozenset(paths) for paths in by_hash.values()}
    for group in DUPLICATE_EXCEPTIONS:
        # a sparse checkout may write out only one of the pair
        if group not in groups and group <= on_disk:
            problems.append(f"DUPLICATE_EXCEPTIONS names {', '.join(sorted(group))}, no longer one file twice: drop it")
    if total > TREE_BYTES:
        problems.append(f"the tree is {total / MB:.1f} MB, over its {TREE_BYTES // MB} MB budget (ADR 0122)")
    for name, _, budget in AREAS:
        if budget is not None and sizes[name] > budget:
            problems.append(f"{name} is {sizes[name] / MB:.1f} MB, over its {budget // MB} MB budget (ADR 0122)")
    if report:
        print(f"size-check: {len(files)} files, {total / MB:.1f} MB of {TREE_BYTES // MB} MB")
        for name, _, budget in AREAS:
            of = "no cap" if budget is None else f"of {budget // MB:4d} MB"
            print(f"  {name:14} {sizes[name] / MB:7.1f} MB {of}")
    return problems


def main() -> int:
    # The engine's root, wherever it is run from: in a game that is engine/,
    # and `git ls-files` there lists the engine's files only
    os.chdir(Path(__file__).resolve().parent.parent)
    report = "--report" in sys.argv
    files, names = tracked()
    problems = check(files, names, report)
    for p in problems:
        print(f"size-check: {p}", file=sys.stderr)
    if problems:
        print(f"size-check: {len(problems)} problem(s); the rules are in scripts/size-check.py and ADR 0122", file=sys.stderr)
        return 1
    print("size-check: ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
