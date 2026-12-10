### `flint package add` and `update` name the right release when one needs another engine (#2246)
**Package.** engine
**What changed.** A release that needs an older engine than the game's (`terrain@=0.2.0` with `engine = "^0.1"` on a 0.2.0 engine) is refused as `needs engine ^0.1 (older than this game's 0.2.0); the newest release for this engine is 0.2.1`, where it used to point at an engine move, which would be a downgrade. A release that needs a newer engine that no `engine-v*` tag admits yet is refused in a sentence of its own, where it used to print "To take it: and ... has no `engine-v*` release tag". `package outdated` and `update` no longer offer an engine move for a newer release that needs an older engine.
**What to do.** Nothing.
