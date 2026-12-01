#!/usr/bin/env python3
"""The web player's code bytes by crate, from a wasm's name section (#1526).

    python tools/web-perf/wasm_crates.py NEW.wasm [--top 40]
    python tools/web-perf/wasm_crates.py OLD.wasm NEW.wasm [--top 40] [--groups]
    python tools/web-perf/wasm_crates.py NEW.wasm --grep 'ScriptModule>::declare' [--top 25]

The wasm must keep its names: trunk's output doesn't, so build the page as
usual, then run the cargo output through wasm-bindgen and wasm-opt by hand
(docs/design/web.md, Size, "Where it grew"):

    wasm-bindgen --target web --keep-debug --out-dir OUT \\
        target/wasm32-unknown-unknown/web-release/flint-web.wasm
    wasm-opt -Oz -g --enable-bulk-memory --enable-nontrapping-float-to-int \\
        --enable-sign-ext --enable-mutable-globals --enable-simd \\
        --enable-reference-types --enable-multivalue \\
        -o OUT/named.wasm OUT/flint-web_bg.wasm

(trunk keeps both tools in its cache, `%LOCALAPPDATA%/trunkrs/trunk/cache`.)

Every function body is credited to one crate: the first crate root in its
demangled name (`crate[hash]::`) that isn't core, alloc or std, so generic
std glue (`drop_in_place<T>`, a `Vec<T>` method, a sort) goes to the crate in
its type arguments, as #123's table did. A body with no crate root is `?`.
Data (strings, tables, `include_str!`s) is the data section's total: it has no
names to credit.

Standard library only.
"""

from __future__ import annotations

import argparse
import re
from collections import Counter

STD = {"core", "alloc", "std", "compiler_builtins", "dlmalloc"}
ROOT = re.compile(r"([A-Za-z_][A-Za-z0-9_]*)\[[0-9a-f]+\]::")
HASH = re.compile(r"\[[0-9a-f]+\]")

# --groups: what #1526 asked about, a crate a group.
GROUPS = {
    "GPU: wgpu, naga": {"naga", "wgpu", "wgpu_core", "wgpu_hal", "wgpu_types", "glow",
                        "codespan_reporting", "spirv", "egui_wgpu", "naga_types",
                        "wgpu_naga_bridge"},
    "egui and its text": {"skrifa", "read_fonts", "vello_cpu", "vello_common", "harfrust",
                          "kurbo", "peniko", "font_types", "fearless_simd", "glifo",
                          "guillotiere", "epaint", "egui", "emath", "ecolor", "ttf_parser",
                          "ab_glyph", "ab_glyph_rasterizer", "owned_ttf_parser", "accesskit",
                          "self_cell", "unicode_general_category", "polycool", "color",
                          "euclid", "egui_winit"},
    "rhai": {"rhai"},
}


def leb(buf: bytes, i: int) -> tuple[int, int]:
    r = s = 0
    while True:
        b = buf[i]
        i += 1
        r |= (b & 0x7F) << s
        s += 7
        if b < 0x80:
            return r, i


def sections(buf: bytes):
    assert buf[:4] == b"\0asm", "not a wasm"
    i = 8
    while i < len(buf):
        sid = buf[i]
        size, j = leb(buf, i + 1)
        yield sid, buf[j:j + size]
        i = j + size


def functions(path: str) -> tuple[list[tuple[str, int]], int]:
    """Each function body's name and size, and the data section's size."""
    buf = open(path, "rb").read()
    names: dict[int, str] = {}
    bodies: list[int] = []
    imported = 0
    data = 0
    for sid, body in sections(buf):
        if sid == 0:
            nlen, j = leb(body, 0)
            if body[j:j + nlen] != b"name":
                continue
            k = j + nlen
            while k < len(body):
                sub = body[k]
                size, k2 = leb(body, k + 1)
                if sub == 1:  # function names
                    count, p = leb(body, k2)
                    for _ in range(count):
                        index, p = leb(body, p)
                        n, p = leb(body, p)
                        names[index] = body[p:p + n].decode("utf-8", "replace")
                        p += n
                k = k2 + size
        elif sid == 2:  # imports: functions number before the bodies
            count, p = leb(body, 0)
            for _ in range(count):
                for _ in range(2):
                    n, p = leb(body, p)
                    p += n
                kind = body[p]
                p += 1
                if kind == 0:
                    _, p = leb(body, p)
                    imported += 1
                elif kind in (1, 2):
                    if kind == 1:
                        p += 1
                    flags, p = leb(body, p)
                    _, p = leb(body, p)
                    if flags & 1:
                        _, p = leb(body, p)
                elif kind == 3:
                    p += 2
                else:
                    _, p = leb(body, p)
        elif sid == 10:
            count, p = leb(body, 0)
            for _ in range(count):
                size, q = leb(body, p)
                bodies.append(q - p + size)
                p = q + size
        elif sid == 11:
            data = len(body)
    if not names:
        raise SystemExit(f"{path} has no name section: see --help for a build that keeps it")
    return [(names.get(imported + i, "?"), size) for i, size in enumerate(bodies)], data


def crate_of(name: str) -> str:
    first = None
    for m in ROOT.finditer(name):
        c = m.group(1)
        first = first or c
        if c not in STD:
            return c
    return first or "?"


def group_of(crate: str) -> str:
    for g, members in GROUPS.items():
        if crate in members:
            return g
    if crate.startswith("flint_"):
        return "Flint's crates"
    if crate in STD or crate == "?":
        return "std glue, unnamed"
    return "other dependencies"


def mb(b: float) -> str:
    return f"{b / 1e6:.3f}"


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("wasm", nargs="+", help="one wasm, or OLD and NEW")
    ap.add_argument("--top", type=int, default=40)
    ap.add_argument("--groups", action="store_true", help="sum the crates into #1526's groups")
    ap.add_argument("--grep", help="list the functions whose name matches (a regex) in the last wasm")
    a = ap.parse_args()
    runs = [functions(p) for p in a.wasm]

    if a.grep:
        rx = re.compile(a.grep)
        hit = sorted(((s, n) for n, s in runs[-1][0] if rx.search(n)), reverse=True)
        print(f"{mb(sum(s for s, _ in hit))} MB in {len(hit)} functions")
        for s, n in hit[:a.top]:
            print(f"{s:9d}  {HASH.sub('', n)[:200]}")
        return

    tallies = []
    for fns, data in runs:
        t: Counter[str] = Counter()
        for n, s in fns:
            t[group_of(crate_of(n)) if a.groups else crate_of(n)] += s
        tallies.append(t)
        print(f"code {mb(sum(t.values()))} MB in {len(fns)} functions, data {mb(data)} MB")
    keys = set().union(*tallies)
    if len(tallies) == 1:
        rows = sorted(keys, key=lambda k: -tallies[0][k])[:a.top]
        print("| crate | MB |\n|---|---|")
        for k in rows:
            print(f"| {k} | {mb(tallies[0][k])} |")
        return
    old, new = tallies[0], tallies[-1]
    rows = sorted(keys, key=lambda k: -abs(new[k] - old[k]))[:a.top]
    print("| crate | old MB | new MB | change |\n|---|---|---|---|")
    for k in rows:
        print(f"| {k} | {mb(old[k])} | {mb(new[k])} | {(new[k] - old[k]) / 1e6:+.3f} |")


if __name__ == "__main__":
    main()
