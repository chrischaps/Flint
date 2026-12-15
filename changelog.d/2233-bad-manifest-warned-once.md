### A `flint.toml` that can't be read is warned of once, not once an asset lookup (#2233)
**Package.** engine
**What changed.** When the manifest has a mistake (a wrong type, a bad `[packages]` or `[sources]` value, an `[engine] tag` beside an `engine/` subtree), the engine searches for assets as if it weren't there and says so with a `WARN ... searching for assets as if there were no manifest` line. Every loader that asked for the project said it again, so one mistake could print the same line ten times before `flint check`'s report. Now each distinct mistake is said once a process; a different one (the file edited, another project's) is said when it first happens. `flint check` still reports it as `bad-manifest` and `bad-schemas`.
**What to do.** Nothing.
