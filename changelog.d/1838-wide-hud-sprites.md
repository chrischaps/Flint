### `flint render --scripts` draws a HUD sprite wider than 2048 px (#1838)
**Package.** engine
**What changed.** The headless HUD that `flint render --scripts` paints took egui's default texture side, 2048 px, and panicked on a bigger sprite that the player's window drew without trouble (Float's title, 2713 x 332). It now uses the GPU's limit, the same one the window and a rendered playtest use. A sprite bigger than the GPU's limit (8192 px or more on most desktops) no longer panics in either the window or a render: it is drawn from a scaled-down copy in the same rect, with a warning naming the sprite.
**What to do.** Nothing.
