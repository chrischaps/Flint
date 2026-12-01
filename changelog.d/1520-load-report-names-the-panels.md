### `--load-report` counts the debug panels' build as `hud` (#1520)
**Package.** engine
**What changed.** A scene's debug panels (F3/F4's, made at every scene's entry) were built outside every load-report stage, so their time showed only in the table's "not named" line: 3 to 13 ms of a 30 ms transition in the player's own test, and more at start-up. They now count in the `hud` row, with the fonts. A report from before this change has a smaller `hud` row and a larger "not named" line for the same load.
**What to do.** Nothing. When comparing load reports across this change, read `hud` and "not named" together.
