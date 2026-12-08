### `flint check` says a file that doesn't parse once (#1845)
**Package.** engine
**What changed.** A terrain recipe (`terrain.spec`) or a particle effect file that isn't TOML was reported twice: by the check that reads it (`bad-terrain-spec` on the terrain's `spec`, `bad-effect` on the effect file) and again as a bare `toml-parse` on the file. Now it is reported once, by the check that reads it. A broken file that no scene names still gets its `toml-parse`.
**What to do.** Nothing. A script that counted `toml-parse` for these files sees one error fewer.
