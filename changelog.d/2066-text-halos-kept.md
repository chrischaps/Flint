### Wide text strokes and glows are kept a while, so a changing number costs far less (#2066)
**Package.** engine
**What changed.** The picture behind a wide stroke or a glow (`draw_text`, world text) used to be thrown away after one frame undrawn, so a readout such as a speed made its picture again at every change. It is kept for 1800 frames, up to 512 pictures or 32 MB of undrawn ones, the longest undrawn dropped first. Flint Kart's HUD phase in Chrome at 2540x1412 went from 7.8 ms to 1.6 ms.
**What to do.** Nothing. Text whose size or wording is new every frame (a number growing in a pop) still makes a picture a frame.
