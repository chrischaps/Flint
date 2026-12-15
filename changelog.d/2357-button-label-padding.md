### A button's label set to one side keeps its style's `padding` (#2357)
**Package.** engine
**What changed.** In a UI document, a button whose style says `text_align = "left"` or `"right"` drew its label flush against the box's edge, whatever the style's `padding`: the padding widened the box and the label ignored it. The label is now set inside the left and right padding. A centred label is where it was.
**What to do.** Look at any menu with side-aligned buttons: each label has moved in by its style's left (or right) `padding`. A style that set `padding` only to widen the box, or that worked round the old placement, may want a smaller one.
