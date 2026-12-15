### A tile streamed out keeps its tracks on its stand-in (#2272)
**Package.** terrain
**What changed.** Tracks pressed with `terrain_stamp` / `terrain_stamp_between` (or a package's `GroundTracks`) now draw on a streamed tile's stand-in as well as on the tile. A tile that streams out used to leave a smooth stand-in where its grooves were; now they stay in view, from a ridge or anywhere else, until the tile comes back. A far ring still draws no tracks: nothing with a collider stands there to press them. A scene with no tracks draws exactly as before.
**What to do.** Nothing.
