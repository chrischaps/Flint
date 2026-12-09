### Saving a streamed range's `.terrain.toml` in play rebuilds the tiles in now (#1950)
**Package.** terrain
**What changed.** The recipe watch held the tiles the scene's load built, so a save while the game ran rebuilt those (even ones that had streamed out since) and not the ones under the camera. It now watches every tile naming the recipe: the tiles in when the new bake is done are built again (chunks, ground, colliders, trees), a tile still streaming in starts over from the saved recipe, and a tile that is out reads it when it next streams in. A tile's stand-in, and the far-tree cards of a tile that is out, still keep the recipe the scene loaded with.
**What to do.** Nothing.
