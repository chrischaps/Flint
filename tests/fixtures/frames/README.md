# Frozen frame captures (#1087)

Two captures of one tiny scene, for `flint frame`'s tests
(`crates/flint-cli/tests/frame_cli.rs`): `two_crates.flintframe` is
`two_crates.scene.toml` (a ground, a crate, a lantern box and a sun), and
`one_crate.flintframe` is the same scene with the lantern taken out. Each
is about 35 KB: 64 x 36 images and a 128-texel shadow map, so they sit well
inside the tests' size budget (ADR 0122, `scripts/size-check.py`).

They were made by `flint render`, and that is how to make them again:

```bash
flint render tests/fixtures/frames/two_crates.scene.toml --schemas schemas \
  --width 64 --height 36 --no-grid --shadow-resolution 128 -o target/two.png \
  --frame-capture tests/fixtures/frames/two_crates.flintframe
flint render tests/fixtures/frames/one_crate.scene.toml --schemas schemas \
  --width 64 --height 36 --no-grid --shadow-resolution 128 -o target/one.png \
  --frame-capture tests/fixtures/frames/one_crate.flintframe
```

- **These are version 1 manifests, kept as written.** ADR 0126 has every
  reader keep reading every older version, and this pair is how that is
  held: when the manifest's version goes up, leave these alone (the tests
  must still read them) and add a capture of the new version beside them.
  Regenerating them in place would lose the old version's test.
- The manifests name the adapter that drew them (an RTX 5070 Laptop on
  Vulkan, 2026-11-16) and their GPU times: the tests read numbers back
  from the files and never compare them with a new render.
- A test that needs a capture from today's writer makes one itself
  (`frame_cli.rs`'s GPU test, which skips without a GPU), so the writer and
  the reader can't drift apart unseen.

## A capture from before feature sections (#1737)

`two_crates_before_1737.flintframe` is `two_crates.scene.toml` again, captured
**with its `replay/`** by a `flint` built from `main` at 00fd551d1, the commit
before render features' inputs got sections of their own (ADR 0141 section 9).
Its manifest says `dirty` because a test file had been edited when it ran; the
binary was built before any change. It is 48 x 27 with a 96-texel shadow map,
so none of its images is the same bytes as the pair's above:

```bash
flint render tests/fixtures/frames/two_crates.scene.toml --schemas schemas \
  --width 48 --height 27 --no-grid --shadow-resolution 96 -o target/two48.png \
  --frame-capture tests/fixtures/frames/two_crates_before_1737.flintframe
```

It holds two promises (#1737's done-when, the risk its ticket names): its
`replay/inputs.json` reads with no feature sections and writes back byte for
byte (`flint_render::frame_replay::tests`), and `flint frame replay` draws it
as today's capture of the scene draws, byte-identical to its own images on the
adapter that made it, an RTX 4070 on Vulkan (`frame_replay_cli.rs`). Never
regenerate it: a new writer would make it a capture from after.
