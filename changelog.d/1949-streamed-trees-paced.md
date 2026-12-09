### A streamed tile's trees come in about a dozen a frame, paced by what they cost after their spawn (#1949)
**Package.** terrain
**What changed.** A tile that streams in (`load_radius`) spawned its `[[scatter]]` trees 64 a frame, and the renderer's first look at them and physics making their trunks cost the frames that followed about 2 ms. Each tree is now charged that later cost (`TREE_AFTER_MS`, 0.03 ms) against the streaming budget of half a millisecond a frame, so a tile's trees come in about a dozen a frame, over more frames. The tile under the camera and a lockstep run (`flint playtest`, `--frame-step`, a capture) still spawn every tree at once, so their runs are unchanged.
**What to do.** Nothing.
