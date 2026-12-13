### F4's Wireframe and Wireframe overlay views cost what a shaded frame does (#2297)
**Package.** engine
**What changed.** Both wireframe views (`--debug-mode wireframe`, `wireframe-overlay`, F4) rebuilt every mesh's edges and GPU buffers every frame: 300 frames of the tavern took 37-39 s in a debug build against 2.5 s shaded. Each mesh's edges are now made once and kept while a view draws it, and still entities stay kept under the views, so they take 2.5-2.8 s. The lines are drawn with an alpha of exactly 1, where it was a hair under, so a line pixel can be one level darker than before; a styled entity's glyphs under the lines can change with it.
**What to do.** Nothing.
