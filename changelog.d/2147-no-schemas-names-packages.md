### `flint check`: a scene's `no-schemas` says why when `[packages]` doesn't resolve (#2147)
**Package.** engine
**What changed.** When a `[packages]` line in `flint.toml` doesn't resolve (an unknown name, a range the version on disk misses), `flint check` reports its `bad-manifest` error as before, and each scene's `no-schemas` warning now says it is a knock-on of that error: `no schema is loaded because flint.toml's [packages] doesn't resolve (its bad-manifest error)`, with a hint to fix that line. It no longer tells you to pass `--schemas`, which could not help. The same goes for any other schema load error: the warning points at the scene's `bad-schemas` error.
**What to do.** Nothing.
