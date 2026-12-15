### Tracks in the snow show in the debug views (#2273)
**Package.** terrain
**What changed.** `--debug-mode normals`, `unlit`, `metalrough` and `wireframe-overlay` draw a terrain's tracks: the normals view shows each groove's leaned normal and the skid's ripples pressed out, unlit the bluer pressed floor, metal/rough the churned snow's roughness. Until now these views drew the snow as if nothing had touched it. A terrain with no tracks, and every lit frame, draws the bytes it did. Shadows, the style mask and selection still draw no tracks: a groove has no depth of its own for them to see.
**What to do.** Nothing.
