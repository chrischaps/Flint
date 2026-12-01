### Two reality styles on in one frame each draw their own params (#1538)
**Package.** reality
**What changed.** `matrix`, `blood`, `drunk`, `tron` and `underwater` share one pass, and the first of them drawn in a frame lent its uniform buffer to the rest: `underwater` beside a faint `drunk` or `tron` drew their numbers, which drew nothing. Each now keeps its own. `StyleFrame::uniform` keeps its bind group over the buffer it binds, so a game's Rust styles that share one name for it no longer swap numbers either.
**What to do.** Nothing. A game that carried a local fix in its `engine/` (Float) drops it at its next subtree pull.
