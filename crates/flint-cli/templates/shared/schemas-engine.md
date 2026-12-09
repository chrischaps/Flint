The engine's components are the files in `{{engine}}/schemas/components` and its archetypes the files in `{{engine}}/schemas/archetypes`; a package's are in `{{engine}}/packages/<name>/schemas` (the walk's `player` is first-person's). `flint schema --list` names every component, scene table and archetype this project loads, with a line on each (`--json` for the same as data), and `flint schema <name>` prints one, with its fields, types and defaults:

```bash
flint schema --list
flint schema transform
flint schema character
```
