# tools/

Helpers that sit beside the engine: picture and fixture generators, the
showcase film's rig, perf drivers, the play site's builder and the
architecture analyzer. None is part of a game build. Each file's docstring is
its manual; this page says what each is for, what it runs, and what it needs.

## Setup

```bash
python -m pip install -r tools/requirements.txt   # numpy, Pillow, scipy, matplotlib; Python 3.11+
```

That covers every Python tool here and `scripts/goldens-summary.py`. The
**Needs** column names what else a tool runs: a `flint` or `flint-player`
build (`cargo build --release`, or the tool's own flag for the path),
[ffmpeg](https://ffmpeg.org/) (with ffprobe) on PATH, Node 22+ (built-in
`fetch` and `WebSocket`; no npm packages), adb, or Chrome.

Run Python tools with `python -I` when they read files you didn't make, as
CLAUDE.md asks.

## Index

| Tool | What it's for | Wraps | Needs |
|---|---|---|---|
| **Architecture** | | | |
| `arch-analyzer/` | Rust (workspace member, not default). Reads every Cargo.toml, crate source and `packages/*/package.toml`: writes `arch-viewer/arch-data.json`, each crate with its `path` from the repo root (`packages/<name>/crates/` a package's, `crates/` the kernel's) and its `package`, the one whose `[provides] crates` lists it (`engine` for the kernel's; null for the analyzer itself, which a test holds to be the only one, #2187), and with `--book` the crate table in the book's clone, `docs/book/src/architecture/crate-graph.md`, which CI's *crate table* job checks with `--check-book` | `cargo run -p flint-arch-analyzer -- [--book \| --check-book \| out.json]` | cargo |
| `arch-viewer/` | A browser graph of `arch-data.json`: crates by tier, their modules and public items. Run the analyzer, then serve this folder (`python -m http.server -d tools/arch-viewer`) | | a browser |
| **Pictures for the book and the demos** | | | |
| `living-strip/living_strip.py` | The book's strip and slit-scan pictures of a wooze look (#219) | `flint-player --frame-step` | numpy, Pillow, flint-player |
| `darkroom_images.py` | The darkroom style's LUT strips and papers in `flint-examples/styles/` (#413); deterministic | | numpy, Pillow |
| `style-images/make_images.py` | The demo paper and stroke images (#390); deterministic | | numpy, Pillow |
| `ascii_flips.py` | Counts ASCII glyph flips and A-B-A reversals (shimmer) across captured frames (#277) | reads `flint-player` captures | numpy, Pillow |
| **Assets** | | | |
| `assets/cap_textures.py` | Brings textures under the tree's caps (2048 texels a side, 3 MB; ADR 0122, #759): halves with `flint_pixels::mip_chain`'s own filter, colour maps to JPEG, data maps PNG, GLBs rewritten whole. `scripts/size-check.py` names it | | numpy, Pillow |
| `assets/pack_book_images.py` | Packs the book's PNGs smaller with the same pixels (#1276), or with `--goldens` every golden render (#1918): drops an opaque alpha, tries an exact palette, Pillow's slowest zlib, checks each against the original. `scripts/size-check.py` names it for a book or golden PNG with alpha | | Pillow |
| **Test fixtures** | | | |
| `make_sphere_glb.py` | `demo/models/Sphere.glb`, a UV sphere for the ASCII edge tests (#267) | | standard library |
| `test-models/double_sided_card.py` | `tests/fixtures/models/DoubleSidedCard.glb`, the glTF `doubleSided` fixture (#623) | | standard library |
| `test-models/unindexed.py` | `tests/fixtures/models/Unindexed.glb`, a primitive with no `indices` and one of two vertices, no triangle (#1342) | | standard library |
| `test-models/double_sided_palm.py` | `demo/models/palm_{two,one}_sided.glb` for `demo/double_sided.scene.toml` (#623) | | standard library |
| **The showcase film** | | | |
| `flint-examples/film/` | Not here: the film's scenes, shot list, score (`music.py`, `score.py`, `synth.py`) and editor (`cut.py`, `check_cut.py`) are flint-examples' (#984, #1195; its `CLAUDE.md`) | `flint capture`, `flint music render` | numpy, scipy, Pillow, ffmpeg |
| **The web player** | | | |
| `play-site/sunprint/` | Sun Prints, the user-style game play.chaps.dev packs from Flint's own tree and the "Web trial" workflow exports at every commit (#430). The site itself is [chrischaps/play.chaps.dev](https://github.com/chrischaps/play.chaps.dev) (#1813) | `flint export web` | flint, a trunk build of the player |
| `web-touch/ipad.mjs` | Plays a game on an emulated iPad over CDP and reports FROZEN or LIVE (docs/design/web.md) | | Node 22+, Chrome |
| `web-perf/run.mjs` | The web player's `?perf=1` readout in desktop Chrome, page by page: a JSON and a screenshot per page and a table over them (#381); see its README | `flint export web` (or any site) | Node 22+, Chrome |
| `phone-perf/` | The web player's frame times on the Pixel 8 Pro (#378); see its README | `flint bundle`, trunk | Node 22+, adb, Chrome on the phone |

## Fixtures and `flint gen`

The three fixture scripts write glTF by hand, with the standard library only,
because what they test is a glTF detail: `doubleSided` on a material, which
`flint gen`'s GLB exporter doesn't write, and a sphere with every normal
direction in it. Keep them as scripts, so a fixture can be remade and its
construction read.
