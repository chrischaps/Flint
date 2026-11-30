# ADR 0122: What a game's `engine/` carries: one tree under a budget, no binary twice

Status: accepted, 2026-11-14 (#759). Decision 1's split was made on 2026-11-20 (#984, [ADR 0131](0131-the-examples-are-a-project-of-their-own.md)): see "The examples leave" under Measured. The engine area's budget moved on 2026-11-20 (#1303): see "The engine area grows by its code"; and again on 2026-11-27 (#1599), when the check began sizing files as git stores them: see "Measured as git stores it" The book left for its own repository on 2026-11-28 (#1753): see "The book leaves".

## Context

A game carries the engine as a subtree (`git subtree add --prefix=engine ...
--squash`, [Building a Game Project](https://docs.chaps.dev/flint/guides/building-a-game-project.html)),
and a subtree is the whole tree. So every byte tracked here is a byte in every
game clone, every game worktree and every CI checkout of a game, and in every
agent worktree of the engine itself (#762).

On 2026-11-14, before this change, the tree was 390 MB in 2,187 files:
the examples 130 MB, `docs/` 89 MB, `tests/` 78 MB, `testModels/` 37 MB,
`crates/` 38 MB, `showcase_game/` 16 MB. Only 275 MB of that was distinct
bytes: 54 groups of byte-identical files held 115 MB. `testModels/`
duplicated the examples' bench and YBots, and #763 had copied 40 example
binaries into `tests/fixtures/scenes/` on purpose, so the goldens stay frozen
while the examples improve. The largest single files were textures: the
wooden bench at 4096 texels (32 MB, three copies), `wood_planks.png` at 4096
(28 MB, two copies, and a PNG re-save of `worn_planks_diff_4k.jpg`, which no
scene read). Unread too: a TIFF the `image` dependency can't decode, four of
the five Poliigon concrete maps, `mug2.glb`, `CubeWithTexture.glb`. The
book's PNGs were saved with fast compression.

The issue asked for three things: no binary tracked twice, the largest
textures under an agreed cap, and a written budget for what a game's `engine/`
carries, with a decision on moving the heavy part out of the subtree.

## Decision

1. **One tree, one subtree, for now.** No Git LFS, no CI-published game
   branch, no second repository in this change. The larger split is decided
   in direction: **examples move to a `flint-examples` repository**, pulled
   separately, as its own issue (#984, under epic #676). Since #763 no golden or CLI
   test loads an example, so the move costs the engine's CI little. What it
   costs is cross-repo work: a feature PR that adds an example bench becomes
   two PRs, and the book's citations of the examples, `flint examples --check`,
   `flint export web` and the play site need to point across.
2. **A budget, checked on every PR.** `scripts/size-check.py` (standard
   library; `scripts/ci.sh` runs it, so CI's rustfmt job and `issue.sh land`
   do too) holds the tree to:

   | What | Budget | Measured at the decision |
   |---|---|---|
   | The whole tree, which a game's `engine/` is | 185 MB, 175 since #984, 107 since #1753 | 168.8 MB; 158.0 at #984; 97.0 at #1753 |
   | the examples (gone since #984) | 52 MB | 45.3 MB |
   | the book (`docs/`), its own repository since #1753 | 78 MB, 11 since #1753 (what stays: packages' pages, notes, ADRs), 14 since #1842 | 70.2 MB; 9.5 at #1753; 11.0 at #1842 |
   | tests (`tests/`, the golden PNGs) | 27 MB, 50 since #984, 56 since #1888 (proposed) | 23.4 MB; 45.7 at #984; 50.7 at #1888 |
   | `showcase_game/` | 16 MB, 18 since #984 | 13.8 MB; 16.2 at #984 |
   | the engine proper (crates, schemas, styles, scripts, tools) | 20 MB, 23 since #1303, 25 since #1599, 28 since #1842 | 16.1 MB; 20.5 at #1303; 23.1 at #1599; 25.2 at #1842 |
   | one file | 8 MB | `MetalRoughSpheres.glb` excepted (11 MB of Khronos geometry) |
   | one texture, loose or in a `.glb` | 2048 texels a side, 3 MB | |

   The budgets are the measurement plus about a tenth. A breach is a reason
   to shrink something or to argue the budget here, not to raise it in
   passing.
3. **No binary is tracked twice.** The check hashes every tracked binary.
   The frozen fixtures **borrow** the example files they share, by path
   (`asset = "../../../<the examples>/models/YBot.glb"`; the asset search's
   as-written step, ADR 0114), and `tests/fixtures/borrowed.toml` pins each
   one's SHA-256. The check fails when a pinned file changes, when a fixture
   names an example binary that isn't pinned, and when a pin has no
   borrower left. Changing a borrowed example file is copy on write: first
   copy the old bytes into the fixtures and point the fixture there, then
   change the example. Three kinds of copy are kept on purpose, each named
   with its reason in `DUPLICATE_EXCEPTIONS`: Sun Prints' 10 KB palm (a web
   game whose bundle packs only its own folder), the showcase game's ten
   sounds (#760; its scripts build their names at run time, inside its own
   project), and five images of the frozen frame captures (#1087, 2.5 KB: a
   pass the diffed entity never reached is the same image in both captures,
   and each capture's manifest names its images inside its own folder).
4. **Textures are capped** at 2048 texels a side and 3 MB encoded.
   `tools/assets/cap_textures.py` halves an image over the side cap with
   `flint_pixels::mip_chain`'s own filter (2x2 box, colour in linear light),
   so the result is the renderer's next mip level up to one rounding; it
   writes colour maps (glTF base colour, emissive) as JPEG at quality 92 with
   no chroma subsampling, keeps data maps (normal, metallic-roughness,
   occlusion) PNG, drops alpha only where every material using it is
   `OPAQUE`, and rewrites a GLB's chunks and buffer views whole. Book images
   and golden renders are pictures, not textures, and are not held to it; a
   PNG anywhere is saved compressed. A book PNG has no alpha channel (#1276):
   a render or screenshot is saved RGBA with every pixel opaque, and
   `tools/assets/pack_book_images.py` drops the channel with the pixels
   unchanged. `ALPHA_EXCEPTIONS` in the check names one whose page needs
   the transparency.
5. **A game's worktrees can leave the heavy part out.** A sparse checkout
   keeps `engine/examples`, `engine/docs`, `engine/tests` and
   `engine/showcase_game` out of a game's working tree. Nothing a game
   builds reads them (no `include_bytes!` or build script reaches outside
   the crates), the engine workspace still resolves, and `git subtree pull`
   still works. The recipe is in the game-project guide.

## Alternatives considered

- **Keep #763's fixture copies, exempt `tests/fixtures/`.** The simplest
  rule, and about 15 MB of duplicates after the textures were capped. Turned
  down: the duplicate rule would have a directory-sized hole, and the copies
  would still double whatever an example and a fixture share next.
- **A shared root asset pool** both find through the asset search. The walk
  reaches the root from both the examples and `tests/fixtures/scenes/`, but a
  game's search also falls back to `engine/`, so every game would see those
  models.
- **A CI-published game branch** (main without examples, docs and tests).
  Games would carry about 40 MB, but `git subtree push` back to `main`, which
  games do (Vault: Git Subtree Branch Conventions), would push trees missing
  those folders.
- **Git LFS.** A subtree copies the pointer files, which the game's own
  remote can't serve, and every CI checkout spends GitHub's LFS bandwidth.
- **Moving examples out in this change.** A bigger change touching the book,
  the play site and every example PR, for the issue's whole budget at once;
  decided as the direction instead (decision 1).

## Consequences

- An agent adding a texture over 2048 texels, a second copy of a file, or a
  file over 8 MB gets told by `scripts/ci.sh`, with the fix (the tool, or
  pointing at the one copy).
- Editing a borrowed example file fails CI until the fixture keeps its old
  bytes. The message says how.
- Twelve of 116 golden renders moved, by at most 30 levels in one pixel and
  0.03 on average (the selection outline's planks, the Lantern and bench in
  the meadow scenes); the moved goldens were re-blessed with the change.
- `testModels/` is gone. Its one unique file, `DoubleSidedCard.glb`, is
  `tests/fixtures/models/`; the other tests read the examples' models (until #984 gave the fixtures their own).
- When examples move out, `borrowed.toml` lists exactly which bytes the
  fixtures must take back.

## Measured

| | Before (main, 2026-11-14) | After |
|---|---|---|
| Tracked tree (git's blob sizes) | 390.4 MB, 2,195 files | 168.3 MB, 2,149 files |
| Bytes in duplicate files, past the first copy | 117.3 MB | 1.8 MB (11 named groups) |
| A game's working tree, full | 378 MB | 166 MB |
| A game's working tree, sparse recipe | 76 MB | 41 MB |
| A game's `.git` after `subtree add --squash` and `gc` | 210 MB | 123 MB |
| The book's images | 85.6 MB | 67.5 MB (same pixels) |
| Wooden bench / planks / Lantern | 32.1 / 27.7 / 9.6 MB | 3.6 / 1.9 / 6.2 MB |

"Before" is main at the merge (#760 had just added the showcase's sounds);
the Context's 390 MB and 115 MB are the same tree a few commits earlier.
`size-check.py` measured files on disk then, so its 168.8 MB counts a Windows
checkout's line endings (since #1599 it sizes them as git stores them). The game numbers are a throwaway repository with the engine added as a
squashed subtree from this checkout, before and after.

### The first breach (#1276, 2026-11-18)

The book crossed 78 MB with Understudy (#885: a 3.8 MB film and six stills)
and was 78.8 MB on main a day later. 91 of its 205 PNGs were RGBA with
every pixel opaque, renders saved since #759. `pack_book_images.py` packed
124 of them (alpha dropped, Pillow's slowest zlib): 70.35 to 66.64 MB of
PNGs, every pixel checked against the old file, and the book to 75.1 MB.
The budget stayed. The film stayed too: it was encoded tightly already
(crf 28 saved 0.5 MB; crf 30 saved 1.3 MB at SSIM 0.984 against a copy
that is itself lossy, the scene being in another repository), so the
lossless repack was the cheaper room.

### The examples leave (#984, 2026-11-20)

Decision 1's split, made: the examples are the flint-examples repository
([ADR 0131](0131-the-examples-are-a-project-of-their-own.md)), and
`borrowed.toml` listed exactly what the fixtures took back, 26 files,
19.2 MB, the same bytes. The showcase game kept its own copy of the
bartender's YBot (2.4 MB, a named duplicate of the fixtures' copy). The
showcase game's ten sounds and Sun Prints' palm stopped being duplicates.
Measured by `size-check.py --report` on this Windows checkout (files on
disk), main just before against the branch:

| | Before (main 7b7f485d) | After |
|---|---|---|
| A game's `engine/` (the tracked tree) | 181.4 MB, 2,563 files | 158.0 MB, 2,176 files |
| the examples and the engine proper | 66.0 MB together | 20.4 MB, the engine alone (still over its 20 MB, #1303) |
| tests | 25.9 MB | 45.7 MB |
| `showcase_game/` | 13.8 MB | 16.2 MB |
| Named duplicate groups | 16 | 6 |

The whole-tree budget goes to 175 MB (the measurement and about a tenth),
tests to 50 MB, `showcase_game/` to 18 MB. The engine area's breach is
#1303's and is left for it. The sparse recipe no longer names
`engine/examples`.

### The engine area grows by its code (#1303, 2026-11-20)

The engine area crossed 20 MB as code, not as a file to shrink. On main
04a9588b it is 20.5 MB on this Windows checkout (files on disk, CRLF) and
20.1 MB on CI's Linux checkout; git's blob sizes total 19.06 MiB, of which
`.rs` files are 16.42 MiB (86%), Markdown 0.91 (the month's changelog alone
0.31), WGSL 0.51, TOML 0.31, and every image together 0.22 (the play site's
posters). Its largest files are `changelog/2026-11.md`, `stylize.rs`'s GPU
tests, `Cargo.lock` and the texture ops. In the two days from #1303's
measurement (19.98 MB) to here it grew about 0.5 MB, spread over a dozen
crates (render +169 KB, cli +116, player +109, script +58, physics +48,
procgen +44), the largest single addition `frame_grab.rs` at 38 KB.

Source is what this area is for, and this budget can't be met by moving or
re-encoding anything, unlike the book's in #1276. So the budget moves, by
the decision's own rule: the measurement and about a tenth, **23 MB**. The
whole-tree budget (175 MB, 158.2 measured) has room for it. At the rate
measured here that is a week or two of work, so the next breach is expected
soon; when it comes, the question to argue is whether source code needs
a byte budget at all, rather than another tenth.

### Measured as git stores it (#1599, 2026-11-27)

The engine area crossed 23 MB on main at #1532 (8136d914, 23.019 MB) and was
23.116 MB by ac3efde6, so every PR and every push to main failed CI's
`rustfmt` job (which runs `scripts/ci.sh`) at size-check, and nothing after
it in `ci.sh` ran there for the day. It grew 0.43 MB in the 25 hours before
(22.683 MB at 219fbac5), spread over the packages work (epics #1548, #1561),
no single merge more than 52 KB (procgen's move to its package folder).

Two changes. **The check sizes each file as git stores it**: an unchanged
file is its index blob, whose size git already knows, and a changed one its
bytes on disk, less one a CRLF when git stores it LF. Before, it summed
`stat()` sizes, so a Windows checkout (`* text=auto`, 1,942 text files written
CRLF) read the engine area 0.58 MB high: 23.7 MB to CI's 23.1. Every land
from a Windows worktree since #1335 needed a `--verify` wrapper that passed
only that one line, and the wrapper hid a real breach until CI found it.
Measured on 3d2151cc, the area totals by the new check equal `git cat-file`
sums of the index blobs to the byte, in every area. It takes 0.7 s here, where
the `stat()` sum took 0.46.

**The budget moves by the decision's own rule**, the measurement and about a
tenth: **25 MB**. #1303 asked whether source code needs a byte budget at all;
the answer for now is that it keeps one, as a tripwire rather than a
constraint. Size is not what the modularity work is held to (Chris,
2026-11-27): its gates are dependency rules, which crate may name which and
that each package's subset builds. What a budget still catches is bulk that
isn't code, a generated file or a vendored tree committed in passing, which
the per-file and texture caps don't when it comes as many small files. At
the last day's rate this is a week or two of room again, so the next breach
should ask the question afresh: an engine-area budget that only ever moves
is a chore, and the tree's own 175 MB budget would still catch the bulk.

### The book leaves (#1753, 2026-11-28)

The book was the largest part left: 75.3 MB of the 162.7 MB tree on main
f1f66e36, by `size-check.py --report` (as git stores it). It moved to
[chrischaps/flint-book](https://github.com/chrischaps/flint-book), with its
history (`git subtree split --prefix=docs/book`), and is cloned at
`docs/book` inside a Flint checkout, gitignored, the way `flint-examples/`
is, so every tool that finds it keeps its path. A package's pages stay in
`packages/<name>/docs/` (#1563): 7.9 MB of what the area still counts, with
`docs/`' notes and ADRs the other 1.6.

| | Before (main f1f66e36) | After |
|---|---|---|
| A game's `engine/` (the tracked tree) | 162.7 MB, 2,520 files | 97.0 MB, 2,249 files |
| the book's area | 75.3 MB | 9.5 MB |

The whole-tree budget goes to 107 MB and the book's area to 11 MB, each the
measurement and about a tenth. What the move costs is the one it cost the
examples: the book's checks against the code (the script API, the
environment page, the crate table, docs-check over its pages) run in the
book's CI against Flint's `main`, on every push there and nightly, instead
of failing the Flint PR that made a page stale. A change the book describes
gets a companion PR there (`docs/CLAUDE.md`).

### Both full again, both raised (#1842, 2026-11-29)

On main 2a4c6945 the engine area is 25,155,438 bytes and the book's
11,004,185, each over its budget, so `scripts/ci.sh` stopped at size-check on
`main` and on every branch cut from it. The engine crossed with #1834 (the
terrain's normal, slope and layer weights) and kept growing by its code:
#1836's instancing and #1841's scatter since. The book crossed because Phase
4a (#1734) moves each feature's page into its package (`packages/<name>/docs/`,
#1563), where it counts here for the first time: 9.35 MB of the area is the
packages' pages already, the notes and ADRs the other 1.65.

What Phase 4a still moves, measured in flint-book: the ocean and grass
pages (29 KB together; comic panels' already moved) and their images,
`ocean-hero`, `water-bodies`, `render-mode-underwater`, `grass-ground` and
`grass-meadow`: 5.16 MB as the book stores them, about 1.7 MB as the
128-colour palettes the book's images are packed to (#1741's two ocean
images went from 2.1 to 0.67 MB that way). An image only a package's pages
show lives in that package's `docs/images/` (`docs/CLAUDE.md`).

| | Measured (main 2a4c6945) | Budget before | Budget after |
|---|---|---|---|
| the engine proper | 25.16 MB | 25 MB | **28 MB** |
| the book's area | 11.00 MB | 11 MB | **14 MB** |
| the whole tree | 99.99 MB | 107 MB | 107 MB |

Chris decided to raise both (2026-11-29). The engine's goes by the rule, the
measurement and about a tenth. The book's is the measurement, Phase 4a's
pages and palette images, and about a tenth of that. The whole tree's budget
stays: with 7 MB left it is now the tighter of the two tripwires, which is
what the last section asked of it, the one that catches bulk whichever area
it lands in. An image moved at its full size, not packed, is what would
reach it first.

### The tests' area full, a raise proposed (#1888, 2026-11-29)

On main b413b7a0 the tests' area (`tests/`, the kernel's goldens and every
package's `goldens/`) measured 49.93 MB of its 50. #1888's done-when asks
for a golden of a terrain range from the air and from a skier's height,
which are two 640 x 360 frames of ridged, sunlit snow: 0.87 MB as `flint
goldens --bless` writes them, 0.76 MB after a lossless re-encode (zlib level
9, the pixels checked equal, which is all the comparison reads), and with
them the area is 50.71 MB.

What was tried first: the layers tiled four times coarser (14 to 4), which
moved the files by 2 to 7 %, since what costs is the light over the ridges
and their shadows, not the snow's texels; and smaller frames, which at a
quarter of the pixels (about 0.2 MB) still pass the budget and would show a
seam a quarter as well. Nothing else in the area is this PR's to shrink.

| | Measured (this branch) | Budget before | Budget proposed |
|---|---|---|---|
| tests | 50.71 MB | 50 MB | **56 MB** |
| the whole tree | 106.2 MB | 107 MB | 107 MB |

**Proposed, for Chris to decide**: the tests' budget goes by the rule, the
measurement and about a tenth. The whole tree's stays; it now has 0.8 MB
left, so it is the tripwire the next golden meets, and the question it asks
then is the whole tree's, not this area's.

