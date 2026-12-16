### A side-aligned button with no `padding` keeps its label off the box's edge (#2357)
**Package.** engine
**What changed.** A button whose style says `text_align = "left"` or `"right"` and sets no `padding` drew its label on the box's edge. It is now set half its `font_size` in from that edge, which is the room the layout already gives an unpadded button and where a `text_input`'s line already sits. A button with a `padding` keeps it, and a centred label is where it was.
**What to do.** Look at any menu with side-aligned buttons that set no `padding`: each label has moved in by half its font size. To keep a label nearer the edge, give the style a small `padding` (any non-zero one is used as written).
