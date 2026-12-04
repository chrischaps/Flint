# Invert

> **Package:** `invert`: standard, so every game has it unless its `flint.toml` writes `invert = false` under `[packages]` ([Packages](packages.md)), as the 2d template does. Without it neither launcher links the `flint-invert` crate, and a scene's `[post_process.styles.invert]` draws unstyled: `flint check` names the line that brings it back, and the player says so once.

Invert turns the finished picture into its negative, `strength` of the way.
It is the smallest style the engine has, one full-screen pass over the frame
after the composite, and the template for a new one: its whole crate is a
descriptor, a pass and a shader of thirty lines.

![The same scene plain, at half strength and inverted](../images/invert-strength.png)

*`tests/fixtures/scenes/pbr_test.scene.toml` drawn plain, at `strength = 0.5`
(every colour meets grey) and at `strength = 1`.*

```toml
[post_process.styles.invert]
strength = 1.0     # 0 = none, 1 = the full negative
```

On the command line, `--style invert:strength=0.5`; from a script,
`set_post_style("invert", true)`. On an sRGB target it inverts what the
viewer sees, not linear light, so half strength lands on mid grey.

## The first style package

Invert was built into the renderer until Phase 4b (ADR 0143) moved the style
families out of the kernel, one package each; it went first because it is the
smallest. What it shows a style package needs:

- **Its style is registered, not drawn by a feature.** The package's player
  part registers `flint_invert::STYLE` with `Registry::style` on the Package API. Every
  host (the player, `flint render`, `flint edit`) puts the package list's
  styles under its base style registry before a scene binds, so the scene's
  table, `--style` and the F4 Styles rows find it as they found a built-in.
  F4 tags its row with the package's name.
- **Its shader is the frame's prelude and its own file.**
  `kit::Wgsl::compose` over `prelude::CORE` and its own file is the bytes the built-in's
  shader was, so the pipeline is the same one. With `FLINT_STYLE_SHADER_DIR`
  set, the prelude is read from that folder and the package's own
  `invert.wgsl` from `<dir>/invert/` (or the folder itself), and both
  hot-reload.
- **It keeps its place in the chain.** Its descriptor carries
  a `default_order` of 6, the index it had as a built-in, so a scene's
  `order = n` means what it did, whichever style packages a game lists.

Put together, this is the style's way into a frame:

```mermaid
flowchart TB
    part["the invert package<br/>registers its style once a run"] --> reg["each host's style registry<br/>the kernel's styles, then the packages'"]
    tbl["the scene's styles table"] --> on["invert is switched on, by name"]
    cli["--style on the command line,<br/>or F4's Styles rows"] --> on
    scr["set_post_style from a script"] --> on
    reg --> pass
    on --> pass
    comp["the composite<br/>the finished picture"] --> pass["the invert pass<br/>one full-screen draw among the display styles"]
    pass --> out["FXAA if it is on, then the frame"]
    class part,pass pkg
    class reg,on,comp,out kernel
    class tbl file
    class cli,scr you
```

<p class="diagram-key"><span class="pkg">the invert package</span><span class="kernel">the kernel</span><span class="file">the scene file</span><span class="you">you</span></p>

The package hands over a value and never runs a stage of its own: the
kernel's style frame calls the pass, in its place among the styles that draw
after the composite.

A game that leaves it out loses nothing else: no other style reads it.
