### A 2D sprite turns and scales with its entity (#1625)
**Package.** sprite
**What changed.** A `sprite` with `mode = "sprite2d"` now follows its entity's rotation about Z and its X/Y scale, including those it inherits from its parents. It turns about its anchor point, and its `width` and `height` are multiplied by the scale. Before this change it took only its position from the transform. An unturned, unscaled sprite draws exactly as it did, byte for byte.
**What to do.** A sprite2d whose entity, or one of its parents, has a rotation or scale it was meant to ignore now shows it. Remove that rotation or scale.
