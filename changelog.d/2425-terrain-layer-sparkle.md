### A terrain layer glitters in the sun: `sparkle` (#2425)
**Package.** terrain
**What changed.** A terrain layer takes a `sparkle`: `layerN_sparkle` on the
`terrain` component, or `sparkle` under a recipe's `[textures.layers.layerN]`.
Crystals on the layer flash where they face between the sun (the first
directional light) and the eye. 0 is none and the default, 1 is sunlit snow's
worth, 4 the most; it says how many flash, not how bright each is. Flashes
fade out by 240 m, keep out of shade, and thin where a track pressed or
churned the snow. A terrain with no `sparkle` draws as it did.
**What to do.** Nothing. For glittering snow, give the powder layer
`sparkle = 1.0`. It is read when the scene loads, so a script's change waits
for the next load. A game that carried SkiMountain's local patch drops it.
