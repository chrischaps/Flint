### Tracked snow costs less where no track is near (#2274)
**Package.** terrain
**What changed.** Snow with tracks pressed into it (`terrain_stamp`, `terrain_stamp_between`) used to run the tracks' test on every pixel of a terrain holding any track. Now only the chunks near a track run it, and the vertex stage tells each pixel whether a groove could reach it, so the pixels far from any groove shade as untracked snow does. The scene pass's extra cost for tracks fell from 0.42 ms to 0.18 ms on an integrated GPU at 1080p, and the bench is unchanged on a discrete one. Tracked frames may differ from before by a single colour level in open snow beside the grooves. Snow with no track near the camera is now exactly what it is with no tracks.
**What to do.** Nothing.
