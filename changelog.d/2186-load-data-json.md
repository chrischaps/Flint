### `load_data` reads a `.json` file as well as a `.toml` (#2186)
**Package.** engine
**What changed.** `load_data("data/x.json")` parses the file as JSON, picked by its extension, and returns the same maps and arrays a TOML document of the same keys gives: a whole number is an int, any other number a float, and a JSON `null` is `()`. It has the same cache and `reload` argument, and a file that doesn't parse logs the same one warning, naming the resolved path, and returns `()`. Every other extension is read as TOML, as before. `flint check` holds a `.json` a script names to being there, and `flint bundle` of a scene packs it, as they do a `.toml`. So a script can read what a `flint ... --json` command printed with no conversion step.
**What to do.** Nothing.
