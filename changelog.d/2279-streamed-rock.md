### A recipe's `[[rock]]` stands on a range that streams (#2279)
**Package.** terrain
**What changed.** A terrain whose tiles stream (`tile` with `load_radius`) now places, carves and spawns its recipe's `[[rock]]` a tile at a time; until now it warned and stood no rock. The rock is placed once over the whole range, so a cliff across two tiles is the cliff drawn whole, to the bit. A tile's pieces (its colliders) come in with it and go with it, and every rule's mesh is drawn from the scene's bind, so a cliff stands past the load radius on the tiles' stand-ins. A scatter rule's trees and a rock rule's pieces are told apart by the recipe's rule names.
**What to do.** Nothing. A streamed scene with `[[rock]]` that stood no rock before stands it now.
