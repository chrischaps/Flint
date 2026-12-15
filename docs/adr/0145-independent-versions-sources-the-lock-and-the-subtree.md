# ADR 0145: Independent versions: a package's number is its manifest's, a source is a path or a tag, `flint.lock`, and the engine from a subtree or a tag

Status: accepted, 2026-12-08 (proposed the same day, #2115). Chris accepted
every recommendation under "Decisions" at the end. Epic #2114 (Modularity,
Phase 5a) holds its gates: its close-out (2026-12-09) released sprite and
the kernel (api 0.2.0) on a scratch branch of `main`, with `scripts/ci.sh`,
the package tests and the bump check green, and refused ranges at the new
numbers from a game outside the repository (the first pass found #2151).
No `<name>-v<version>` tag exists until the release workflow's baseline
run. Phase 5b's epic is drafted and not yet filed.
Builds on [ADR 0136](0136-the-package-model.md) (the package model, whose
decisions 4, 5 and 6 it settles), [ADR 0137](0137-the-public-package-api.md)
(the Package API and the generated launchers, which keeps `flint-package`
below 1.0 until this record), [ADR 0122](0122-what-a-games-engine-carries.md)
(what `engine/` carries) and [ADR 0138](0138-the-standard-packages.md) (the
standard packages). From the plan's "Phase 5: Independent versions".

## Context

Every package states a version and an engine range, and nothing reads them
except their syntax. On `main` at `b6c7ebf32` (2026-12-08):

- All 30 manifests in `packages/` say `version = "0.1.0"`, and all but the
  kernel's say `engine = "^0.1"`. The kernel's manifest says `api = "0.1.0"`.
  `[requires]` values are all `"*"`.
- Every package crate is `version.workspace = true`, so its Cargo version is
  the root `Cargo.toml`'s `[workspace.package] version = "0.1.0"`, and every
  package crate inherits its dependencies (`flint-package = { workspace =
  true }`) from the root's `[workspace.dependencies]`. `Cargo.lock` is at the
  root, outside every package folder. The workspace's members include the
  globs `packages/*/crates/*` and `launch/*`.
- `flint_core::package::in_use` parses a `[packages]` requirement with
  `semver::VersionReq` and stores it (ADR 0136 decision 5: "a requirement is
  checked only for syntax"). A table value is refused with "the phase that
  brings it".
- A game gets the engine one way: the subtree at `engine/` (ADR 0122). This
  repository has one tag, `dxc-static-v1.9.2609-1`. No tag marks a package or
  an engine release.
- A game's own package (`tier = "game"`, #1562) with Rust is built through a
  generated launcher, `<engine>/launch/<id>/`, a member of the engine's
  workspace only while cargo runs. It is parked in `<target>/flint-launch/<id>/`
  between builds, and `Cargo.lock` is put back byte for byte (#1608). The
  crate `flint init --package` writes states its own version and names the
  engine's crates by path (`crates/flint-cli/templates/package/Cargo.toml.in`).
- The rhythm package's game, Starchild, no longer exists on disk or GitHub
  (Vault, 2026-11-12). None of the other games' 201 scenes that ADR 0136
  counted uses a music session, and the one music example in
  flint-examples' index, `music_clock`, is a suite with no chart.

ADR 0136 left three decisions to this record: 4 (does rhythm leave the repo,
and for which repo), 5 (when the two version numbers start to differ) and 6
(the subtree, tags or either). ADR 0137 keeps `flint-package` below 1.0
until then. Chris tested Phase 5's first drafts against a game author's day
(the Vault, 2026-12-08), and none of three stories was one command. That
exposed five more gaps, which this record also settles:

1. **A new 2D game** wants the latest stable sprite and what it requires.
2. **Six months on**, it wants a newer sprite: the latest, or the version
   with one feature, with what that requires and recommends.
3. **Six months on**, it adds particles, which it had set to `false`.

The five gaps are: no default source (so "latest" meant "what the subtree
holds"), no meaning for "stable", no key for "recommended", no pick by the
game's kernel, and the kernel itself arriving only by a subtree pull.

The plan's gate for the phase is two sentences. Two test games build
against different versions of one package from one engine checkout (5b's
gate). Releasing a package changes no file outside its folder (5a's). Cargo
decides whether the first is possible, so the spike ran before any decision
was written. Its commands and output are under "Measured". In short:

- **Two versions of one crate in one workspace and one `Cargo.lock` work**
  when their version numbers differ (`0.1.0` and `0.2.0`, or `0.1.0` and
  `0.1.0+anything`). Two copies at one number from two paths are refused:
  `package collision in the lockfile`.
- **A package crate copied out of the engine can't build as it is written.**
  `version.workspace = true` and `{ workspace = true }` fail with `failed to
  find a workspace root`. It happened in this engine too, through `flint
  build`, on the toy fixture.
- **A copy anywhere under the engine's folder joins the workspace**, even in
  `target/`, and two crates of one name there are refused: `two packages
  named flint-toy in this workspace`.
- **With the crate's manifest written out** (its version, and the engine's
  crates by path), two scratch games built toy 0.1.0 and toy 0.2.0 through
  the generated launcher in this checkout. The first took 80 s cold and the
  second 8 s, compiling 2 crates. Each game's `flint` knew only its own
  version's script functions, and `Cargo.lock` and `git status` were
  unchanged after both.
- **One binary can link both versions.** Cargo builds a launcher that
  depends on toy 0.1.0 and 0.2.0 at once, so nothing in cargo stops a
  carried package's dependents linking the old copy beside a fetched new
  one.

## Decision

### 1. A package's version is its manifest's alone; its crates' Cargo version is the kernel's

A package's version is `[package] version` in its `package.toml`, and
nothing else. Its crates stay `version.workspace = true`: a package crate's
Cargo version is the workspace's, which is the engine API version (the
kernel's `api`, held equal to `[workspace.package] version` by #2116's
test). So a crate's Cargo version says which kernel it was built in, and
`package.toml` says which release of the package it is.

- **A package release changes `package.toml`** (its version, and its
  `engine` range or `[requires]` when they move) **and nothing outside its
  folder.** `Cargo.lock` doesn't move, since no crate's Cargo version moved.
  That is the gate as the plan wrote it, held by #2117's script.
- **A kernel release** bumps `api` and `[workspace.package] version` together,
  so every crate's Cargo version moves and `Cargo.lock` with them. The
  kernel is not one folder (its crates are in `crates/`, its manifest in
  `packages/engine/`), so the gate doesn't apply to it. `scripts/CLAUDE.md`
  says what a kernel release touches.
- **Two copies of a package in one build stay apart by their Cargo
  version**, which the launcher writes (section 9). Section 9 gives a
  fetched copy `<package version>+<commit>`, so it never collides with a
  carried one (Measured, case 9).

The alternative is to give each crate the package's own version. Then a
release edits the crates' `Cargo.toml` files too, which is fine, and
`Cargo.lock`, which is outside the folder. A `--locked` cargo run in
`scripts/ci.sh` would fail until the lock follows. So the gate would have to
be restated, as ADR 0137 decision 5 restated Phase 2's. It would also
collide whenever two copies share a number (Measured, cases 4 and 5), which
the build-metadata rule avoids anyway.

### 2. The engine API version covers what a package or a game builds against, and stays below 1.0 through Phase 5

The kernel's `api` covers both halves of what the kernel offers:

- **Its Rust surface for packages**: `flint-package`'s public items, and the
  public items of kernel crates that package crates name (`flint-core`,
  `flint-script`'s module builder, `flint-render`'s feature seam (ADR 0141),
  `flint-ecs`, `flint-runtime`).
- **Its data surface for games**: the scene format, the kernel's components
  and their fields (its schemas), its scene tables, its script modules'
  functions with their arities and parameter kinds, the callbacks
  (`flint_core::callbacks::CALLBACKS`), and its CLI commands and flags.

There is one number, because a package states one range (`engine = "^0.2"`)
and a game is held to one kernel. Two numbers would have every package
state two ranges, and every pick (section 7) would read both.

**What a bump means below 1.0** is Cargo's rule, which `semver::VersionReq`
already applies: `0.MINOR` is the breaking number and `0.x.PATCH` is
everything else. `^0.2.3` admits `>=0.2.3, <0.3.0`. So a removed or changed
item (section 3) is a minor bump, and an added item or a fix is a patch.

**Phase 5 doesn't end at 1.0.** The Package API has moved in every phase
(#1616 moved physics into resources, ADR 0141 added the feature seam, ADR
0143 the style frame), and a 1.0 would turn each such move into a major release that
every package's range excludes. 1.0 is worth a record of its own once
`flint-package` has gone a quarter with no minor bump, measured by #2118's
check.

**The cost, stated plainly.** Below 1.0, a kernel minor excludes every
package whose range is `^0.<old>`. So a kernel minor release re-releases
the packages with it (section 13): each package that builds and passes its
tests unchanged gets a patch release whose range is widened (`>=0.2, <0.4`).
Without that, "update one package" after any kernel minor means "pull the
engine". The Vault's gotcha (2026-12-08) is this: independent versions are
only as independent as the kernel's API is still.

### 3. A package's public surface is its `[provides]` plus the Rust others reach

For #2118's check, a package's public surface is:

- **Data**, all from `[provides]`: components and each field's name, type and
  default (from its schemas); archetypes; scene tables and their keys;
  script modules and `script_functions`, each with its arity and parameter
  kinds (`flint script api --json`); `commands` and `flags`; `fields` on
  another package's component; `specs`, `model_parts`; and the styles and
  looks it registers (`fields` naming `post_process.styles.<name>`,
  `styles/<name>.look.toml`).
- **Rust**: the public items of each crate of the package that a crate of
  another package depends on, whether through `[requires]` (vehicle and toy
  on `flint-physics`'s `of_mut`, rhythm on `flint-music`) or through a
  `[with.<name>]` part (living's part for rig). A crate nothing else depends
  on has no Rust surface, since a game reaches it only through data.

**Breaking** (a minor bump below 1.0, a major above): an item removed or
renamed; a field's type changed, or its default changed; a function's arity
removed or a parameter's kind narrowed; a command or flag removed; a public
Rust item removed or its signature changed. **Not breaking** (a patch): an
item added, an arity added, a doc changed. A changed default is breaking
because a scene that leaves the field out changes without an edit.

#2118 compares this surface with the package's last release tag (section
13). Its Rust half runs only in CI (`cargo install` is refused on this
machine, as that ticket's risk table says). It reports types reached
through other crates as notes until their noise is measured, as that
ticket's risk table says.

### 4. Sources: a path or a git tag, no registry, and the table shaped to take one

A `[packages]` value is one of:

```toml
[packages]
sprite = "^0.2"                       # a requirement: the default source (section 5)
particles = false                     # a standard package left out
vehicle = { version = "^0.3", git = "https://github.com/chrischaps/Flint" }   # its tags
rhythm = { version = "^0.1", git = "https://github.com/chrischaps/flint-rhythm" }
toy = { version = "*", path = "../toy" }                                     # a folder
```

- **`git`** reads the repository's tags named `<package>-v<version>`
  (section 13), picks one by section 7's rule, and builds that commit's
  `packages/<name>/`, or the repository root when its `package.toml` is
  there (a package repository, such as section 12's). `tag = "..."` or `rev =
  "..."` pins one exactly, and `version` is then checked against it.
- **`path`** is a folder holding a `package.toml`, relative to `flint.toml`.
- **`registry`** is a reserved key, refused with "no registry: name a git
  repository". There is none until a package has an author outside this
  account. The table's keys leave room for one, and a registry would be a
  third key, not a new shape.
- A URL is `https://`, `ssh://`, `git@host:path` or `file://` (a local
  repository: a plain path ignores `--filter`, so the tests' throwaway
  remotes are `file://` ones, #2171), and never starts with `-`. Git is run with an argument list and `--` before the URL, never
  through a shell. The commit each line resolved to is recorded in the lock
  (section 10).

**Where a fetched package lives.** None of it is ever in the tracked tree
(ADR 0122):

- **The repository**: a bare mirror in the user's cache
  (`%LOCALAPPDATA%\flint\git\<host>\<owner>\<repo>.git`, or
  `$XDG_CACHE_HOME/flint/git/...`), fetched once and shared by every game
  on the machine.
- **The package at its commit**: `.flint/packages/<name>-<version>/` in the
  game (`.flint/` is in `flint init`'s `.gitignore` already). It is written
  out for this game's engine (section 9), so it holds absolute paths to that
  engine and is per game and per machine.
- **The engine-folder rule** (Measured, case 7): a materialized package must
  not be under the engine's folder, or cargo makes it a member. A game whose
  root is inside its engine's checkout (a scratch game under `target/`) is
  refused, naming the folder.

**Which commands touch the network.** `flint build`, only when the lock
names a commit the mirror lacks or a requirement can't be met from what is
local; and `flint package add`, `update`, `outdated` and `info`. Each takes
`--offline`, which turns a needed fetch into an error naming the package.
`flint check`, `play`, `playtest`, `render`, `capture`, `bundle` and
`export` read `.flint/packages/` and never fetch. With it missing, they say
to run `flint build`, as `unbuilt-package` does today.

### 5. The default source is the engine the game carries, then the engine repository's tags

A bare requirement (`sprite = "^0.2"`) resolves in two steps:

1. **The engine the game carries** (its subtree, a path engine, or section
   11's tagged engine), when that package's version there satisfies it. This
   is today's behaviour, fetches nothing, and keeps a subtree-only game
   offline.
2. **Otherwise, the engine repository's release tags**, picked by section 7.
   The repository is the kernel's default
   (`https://github.com/chrischaps/Flint`), overridden by `[sources] default
   = "<url>"` in `flint.toml`, or by `FLINT_PACKAGE_SOURCE` (a new row in
   `flint_core::env`, which tests point at a throwaway local remote).

So "the latest sprite" needs no URL in `flint.toml`. A carried package can
also be seen to be outdated: `flint package outdated` reads the same tags
for every package in the build, the carried ones too, and says what is
newer. A requirement the carried version doesn't meet is not an error. It
is a fetch, and `flint build` says so in one line naming the version it took
and why.

### 6. Stable means tagged, and a pre-release is passed over unless asked for

- **A release is a tag** `<package>-v<version>` on a commit of `main`
  (section 13). An untagged commit is never a release, and a `git` source
  with no version and no tag is refused.
- **A pre-release** (`0.3.0-rc.1`) is never picked by a plain range.
  `semver::VersionReq` already passes over a pre-release unless the
  requirement names a pre-release of the same `major.minor.patch`
  (`^0.3.0-rc`), which is Cargo's rule. Flint adds nothing to it.
- **A yanked release** is out of scope: a tag is never deleted, and a bad
  release is fixed by the next patch.

### 7. The pick: the newest release the game's kernel admits, read from the tags' notes

For each package to fetch, the resolver takes **the newest release that
satisfies the game's requirement and the requirements of what requires it,
and whose `engine` range admits the game's kernel `api`**. When a newer
release exists that needs a newer kernel, it says so in one line, naming
the release and the engine API it wants:

```text
sprite 0.2.7 (sprite-v0.2.7); 0.4.1 is newer and needs engine ^0.3 (this game's is 0.2.0)
```

**The data, without fetching every tag's tree.** A release tag is
annotated, and its message holds the release's manifest head as TOML (the
`[package]` table's `name`, `version` and `engine`, and its `[requires]` and
`[recommends]`) and then its notes (section 13). One fetch of the mirror
with `--filter=tree:0` brings every tag object and commit and no trees.
`git for-each-ref refs/tags --format=%(contents)` then lists every release's
data locally. Only the picked tag's tree is fetched. The same messages are
#2117's "data form", derived from the tags as that ticket requires, and
they are what `flint package info` lists.

**Requirements between packages** are resolved together: the picked
version of a package must satisfy every `[requires]` range that names it.
This is a small backtracking search (sorted newest first, about 30 packages
at most), not a SAT solver. A conflict is an error naming both requirements
and their files.

### 8. Recommended packages: a `[recommends]` table, printed and never added

A manifest gains one optional table:

```toml
# packages/sprite/package.toml
[recommends]
flipbook = "sprite sheets played as clips"
rig-2d = "skinned 2D characters"
```

- A value is the reason, one line. It names a package, not a version, since
  the pick (section 7) chooses that.
- `flint package add` and `update` print the recommended packages that the
  game doesn't list, with the reasons and the command for each, and never add
  one unasked. `flint package info <name>` prints them, and the reverse
  edges too ("required by flipbook, rig-2d", read from the manifests the
  source holds), which need no new key.
- Today only flipbook's manifest says it goes with sprite (it requires
  sprite). The first `[recommends]` lines are sprite's two above and
  particles' none. Writing them is part of 5b's commands ticket.

The alternative is reverse edges alone. They say what can use a package,
not what its author advises, and `rig-2d` requires `rig`, which a 2D game
mostly won't want.

### 9. A sourced package builds through the game's launcher, its crates written out for this engine

The launcher stays in the engine's workspace, as #1562 made it (ADR 0137
decision 6, chosen for the measured reuse). The spike says what that
needs:

- **Each crate of a fetched package is written out** in
  `.flint/packages/<name>-<version>/` as `cargo package` writes a
  manifest: every `X.workspace = true` replaced by the engine workspace's
  value, each kernel crate a path into this game's engine, and each package
  crate a path to the copy this build chose. Its Cargo version is set to
  `<package version>+g<commit, 12 hex>`, which never equals a carried
  crate's version (Measured, cases 2 and 9). Its third-party dependencies
  resolve in the engine's `Cargo.lock`, which is put back after the build,
  as today.
- **A replaced package's dependents come too.** When a fetched sprite
  replaces the carried one, every listed package whose crate depends on
  sprite's crate (flipbook) is written out from the carried engine
  (`+e<engine commit>`), its dependency pointed at the fetched copy. Without
  that, flipbook would link the carried sprite beside the fetched one, and
  cargo would build it (Measured, case 8). A dependent whose `[requires]`
  range doesn't admit the new version is either updated by the same pick or
  refused, naming both.
- **The stock feature of a replaced package is left off**, and its written
  crate is the launcher's own dependency, with its parts and its device and
  `[with]` features on its line, exactly as a game package's crate is
  (`launch::crate_features`, #1633).
- **Two copies at one version are refused before cargo.** A `path` source
  whose package states the version the engine carries, but whose files
  differ, is refused, naming both folders and saying to bump one. The same
  holds for two games whose launchers are present at once (Measured, real
  case 3). Cargo's own message names neither package nor fix.
- **A game package whose crate inherits from a workspace** is refused at
  planning, naming the line. Today `flint build --dry-run` passes it and
  cargo then fails (Measured, real case 1).
- **Two games built at once from one checkout** both write `launch/` and
  the engine's `Cargo.lock`. `flint build` takes a lock file in the engine's
  target folder for the length of its cargo run. Parallel worktrees are how
  this repository is worked, so this is not hypothetical.

### 10. `flint.lock`: what resolved, written by `flint build`, held by `--locked`

`flint.lock` sits beside `flint.toml`, and the game commits it:

```toml
# Written by flint build (ADR 0145). Commit it.
[engine]
api = "0.2.0"
source = "subtree"            # or a tagged engine's url and tag (section 11)
commit = "1a2b3c4d5e6f..."    # the subtree's squash commit, when git knows it

[packages.sprite]
version = "0.2.7"
source = "https://github.com/chrischaps/Flint"
tag = "sprite-v0.2.7"
commit = "9f8e7d6c5b4a..."
files = "sha256:..."          # the package folder as fetched

[packages.flipbook]
version = "0.2.1"
source = "engine"             # carried: the version alone
```

- **Who writes it**: `flint build`, and 5b's `flint package add`, `remove`
  and `update`. It is written sorted, one table a package, LF on every
  platform, and only when what resolved changed. A no-op build writes
  nothing.
- **What is in it**: every package in the build. A carried package records
  only its version and `source = "engine"`, so an engine pull rewrites only
  the lines whose versions moved, and that diff is the review of what the
  pull changed. A fetched or path package records its source, tag, commit
  and a hash of its files. The hash catches a moved tag, and a `path`
  folder edited without a bump.
- **With a lock present** `flint build` builds what it names, as long as
  `flint.toml`'s requirements still admit it. **`flint build --locked`**
  refuses any change: a requirement the lock doesn't meet, a missing lock, a
  tag whose commit moved, or a file hash that differs, naming the package and
  both values. CI and an agent on another machine use it.
- **A game with no `[packages]` table** has no lock: everything is as
  today (ADR 0136 decision 3). A subtree-only game with a table has one,
  made of `source = "engine"` lines, since that is what makes an engine
  pull's effect on its packages visible.
- **`flint check`** warns (a new code in `flint_core::diagnostic::codes::ALL`)
  when the lock and `flint.toml` disagree, and says to run `flint build`.

### 11. The subtree stays the default, and the engine can also come from a tag (decision 6)

Either, with the subtree the default until one game has shipped on a tag,
as ADR 0136 decision 6 recommended. ADR 0136's own reason still holds: the
subtree pins the whole engine at one commit. Section 5's default source
means it no longer pins every package.

**The kernel comes from a tag only as a whole engine.** The launcher builds
in the engine's workspace (section 9), and the kernel's crates, `flint-cli`
and `flint-player` among them, are that workspace. So the kernel can't be
fetched apart from an engine checkout. A game that wants its engine from a
tag names it:

```toml
[engine]
tag = "engine-v0.3.0"         # git defaults to section 5's source
```

That engine is a worktree of the user-cache mirror,
`<cache>/flint/engines/engine-v0.3.0/`, shared by every game on that tag,
in place of `engine/`. `[project] schemas` then names `engine/schemas`
through it (the schema resolver learns the `[engine]` key). A game has
either a subtree or an `[engine]` tag, and both is an error.

**What that means for story 2.** When a newer package needs a newer kernel:

- **On a subtree**, `flint package update` names the engine pull:
  `git subtree pull --prefix engine https://github.com/chrischaps/Flint engine-v0.3.0 --squash`,
  with the tag found by section 7's rule applied to the engine's own tags.
  Flint never runs git on a game's own repository.
- **On a tagged engine**, `flint package update engine` moves the tag in
  `flint.toml` and the lock.
- Either way, migrating the game's own scenes and scripts across the
  kernel's breaking changes stays by hand. The notes of each `engine-v*` tag
  between the two say what broke (section 13).

The tagged engine is 5b's sixth ticket, and it waits for a game to ask
(section 15): the subtree path works with the pull named.

### 12. Rhythm leaves for a package repository of its own, `chrischaps/flint-rhythm` (decision 4)

ADR 0136 recommended moving rhythm "to the repo of the game that uses it
then". There is no such game: Starchild, the rhythm game, is gone, and no
other game or example uses a chart. So the choice is between:

- **A repository of its own**, `chrischaps/flint-rhythm`, holding the
  package at its root (`package.toml`, `crates/`, `schemas/` if any,
  `docs/`, a test scene and its CI), tagged `rhythm-v<version>`, and listed
  by a game as `rhythm = { version = "^0.1", git = "https://github.com/chrischaps/flint-rhythm" }`.
- **Stay in the engine** until a rhythm game exists. That costs every game
  three crates of source in its subtree, and Phase 5b then has no package
  that proves the outside route.

**Recommended: its own repository.** It is the first package the engine
doesn't carry, and if the Package API can't carry rhythm from outside, it
can't carry anyone's package. That passes ADR 0136 decision 4's test ("only
when someone else owns it or it serves one game") on a reading of its
purpose rather than its letter, and this record says so instead of
pretending otherwise.

**What rhythm needs from the Package API to live there:**

- **Music's chart-judge point as public API.** `flint_rhythm_game::player::PACKAGE`
  fills music's chart judge, and `music validate` takes the contract through
  `flint_music::cli::judge_rhythm_suites_with`. Both become part of
  `flint-music`'s Rust surface (section 3), so music's version covers them.
- **The `conducted` module** is declared by music's crate and filled by
  rhythm. It stays music's to declare. A module music declares and another
  package fills is a public contract of music's, listed in music's
  `[provides]`.
- **Its `[provides] fields`** are eleven fields of music's `music_session`
  (`chart`, `lean_mode`, `input_map` and eight more). With rhythm's manifest
  gone from the engine, nothing in the engine names rhythm for them, so a
  scene that writes `chart` with rhythm unlisted would be silent. Music's
  manifest therefore gains `[recommends] rhythm = "charts judged against the music"`,
  and its schema marks those fields as rhythm's (a `package = "rhythm"` key
  on each field), so `flint check` can say `unlisted-package` naming a
  package the engine doesn't carry, and where it lives.
- **Rhythm reaches deep into `flint-music`**: `conductor::Conductor` (9
  uses), `offline`, `tempo::ms_to_samples`, `event_script::EventScript`,
  `config_toml`, `manifest::SuiteManifest`, `clock_bridge::ClockBridge`,
  `session::StemResolver`, `mixer::LPF_OPEN_HZ`, `clocked::Ramp`. Each is
  music's public Rust surface from then on, held by #2118's check. Some
  should be narrower, and narrowing them is music's ticket, not a patch from
  inside rhythm (the plan's rule for Phase 6).
- **Its CI** checks out Flint at the newest `engine-v*` tag its range
  admits, and at `main` nightly, so a kernel change that breaks it is seen
  the next night, as the book's CI does.
- **`flint-input-capture`**: check on `main` first whether it is still
  rhythm's alone. #1821 gave fixed steps fresh pad input without the rhythm
  package.

### 13. Releases: annotated tags made after the merge, notes from the changelog, a table in the book

- **The tag** is `<package>-v<version>` (`sprite-v0.2.7`), and the kernel's is
  `engine-v<api>` (`engine-v0.2.0`). It is annotated, and its message is the
  manifest head as TOML, then a blank line, then the release notes (section
  7). It never clashes with the one tag there is (`dxc-static-...`), since
  the resolver reads only `<name>-v<semver>` where `<name>` is a package.
- **Who makes it**: a workflow, `.github/workflows/package-release.yml`, on
  each push to `main`. For each `package.toml` whose `version` moved in that
  commit, it tags that commit. This repository squash-merges, so a tag made
  on the branch would point at a commit `main` never has. Git accepts only
  the first push of a tag, so two sessions can't both release one version.
  `scripts/package-release.sh <name> <version>` (#2117) makes the PR's change
  and never tags. Its `--dry-run` prints the diff and the tag message.
- **The release notes** are the package's changelog entries since its last
  tag: `scripts/changelog.sh since <date> --package <name>` (#1564), the
  date being the last tag's. They go in the tag's message, never in a
  tracked file, since the `Changelog` workflow owns the monthly files.
- **A kernel minor release** runs the package matrix (`scripts/package-check.sh`
  and each package's tests) in its PR. Each package that passes unchanged
  gets a patch release with its `engine` range widened (`>=0.2, <0.4`), and
  each package that needed a change gets a minor release with the new range.
  The release script does this for every package in one PR, and each
  package's part still changes only its folder.
- **The compatibility table's home** is the book's
  `reference/package-releases.md`: package, version, engine range, date and
  tag, newest first. `scripts/package-releases.py --book` writes it from the
  tags, and `--check-book` is in the book's CI beside `script api
  --check-book`.

### 14. The three stories, walked

Each story starts after 5b has landed. Every step that stays by hand is
named.

**Story 1: a new 2D game wants the latest stable sprite and what it requires.**

```bash
flint init lanterns --template 2d --engine subtree
#   prints the two git lines below; writes [packages] with sprite = "^0.2.3"
#   (the carried sprite's version as a range, not "*") and the 2d template's
#   seventeen "= false" lines
git init && git add -A && git commit -m "lanterns"                 # by hand
git subtree add --prefix engine https://github.com/chrischaps/Flint engine-v0.2.0 --squash   # by hand
flint package outdated        # "sprite 0.2.3 carried; 0.2.7 is the newest for engine 0.2"
flint package update sprite   # writes sprite = "^0.2.7", fetches sprite-v0.2.7, writes flint.lock,
                              #   prints sprite's [recommends] (flipbook, rig-2d) with a line each
flint build                   # the rebuild, by hand (or update's --build)
```

What it requires comes with it (sprite requires nothing today). The
`outdated` step exists only because the subtree was taken at an engine tag
older than sprite's newest release. A game that adds the subtree at the
newest `engine-v*` tag usually skips it.

**Story 2: six months on, a newer sprite.**

```bash
flint package outdated
#   sprite   0.2.7 locked; 0.2.12 newest for engine 0.2; 0.4.1 newer, needs engine ^0.3
flint package info sprite     # every release, its engine range and notes: 0.4.0 "adds sprite_outline()"
# (a) the latest the kernel admits:
flint package update sprite   # to 0.2.12; moves what it requires; prints [recommends]
flint build                                                       # by hand
# (b) the version with the feature:
flint package update sprite@^0.4
#   refused: sprite 0.4.0 needs engine ^0.3, this game's engine is 0.2.0 (engine/, a subtree).
#   Pull it: git subtree pull --prefix engine https://github.com/chrischaps/Flint engine-v0.3.0 --squash
git subtree pull --prefix engine https://github.com/chrischaps/Flint engine-v0.3.0 --squash   # by hand
#   migrate the game's scenes and scripts across the kernel's 0.3 changes: by hand,
#   from `flint package info engine` (each engine-v* tag's notes since 0.2.0)
flint package update sprite@^0.4    # now 0.4.1, and flipbook moves with it (it requires sprite)
flint check && flint build                                        # by hand
```

Path (b) is two commands and two manual steps. The engine pull is manual
because Flint never runs git on a game's repository. The migration is
manual because no tool can edit a game's own code for it. On section 11's
tagged engine, the pull becomes `flint package update engine@^0.3`, and the
migration stays by hand.

**Story 3: six months on, the game adds particles, which it had set to `false`.**

```bash
flint package add particles
#   deletes `particles = false` (keeping every other byte of flint.toml);
#   picks the carried particles if it admits the kernel, else the newest that does;
#   writes flint.lock; prints particles' [recommends]
flint build                                                       # by hand
#   placing emitters in the game's scenes: by hand
```

`flint package used` then lists particles for each scene that places an
emitter, as it does today.

### 15. Phase 5a's tickets, and Phase 5b's confirmed or changed

**5a (epic #2114):**

| Ticket | What this record changes |
|---|---|
| #2116 ranges refuse | Confirmed. Adds: a test that every package crate is `version.workspace = true` (section 1), beside the `api`-to-`flint-package` test it already has. |
| #2117 releasing | Changed: the tag is `<package>-v<version>`, annotated, with the manifest head and notes as its message (sections 7 and 13). The tag is made by `package-release.yml` after the merge, and the script never tags. The data form is the tag messages. A kernel release bumps `api` with `[workspace.package] version` and may touch `Cargo.lock`. A kernel minor re-releases the packages with widened ranges. The book page is `reference/package-releases.md`. Its done-when "a release needs no edit to `Cargo.lock`" holds for a package's release. |
| #2118 the bump check | Changed: the surface is section 3's, and the breaking rules are section 3's, with a changed default counted as breaking. The Rust half covers only crates another package depends on. |

**5b (drafted as `~/.signal/requests/Flint-2026-12-08T18-31-20-6182f6-5b.json`, not filed):**

| Ticket | What this record changes |
|---|---|
| 5b-a sources | Changed: the table's shape (section 4). Adds: the mirror in the user cache and the written-out copy in `.flint/packages/`; the manifest normalized and versioned `+g<commit>`; dependents written out and re-pointed; a same-version clash and an inheriting game-package crate refused before cargo; the engine-folder rule; the build lock (section 9); the default source and `FLINT_PACKAGE_SOURCE` (section 5); the pick read from annotated tags with `--filter=tree:0` (section 7). |
| 5b-b `flint.lock` | Confirmed, with section 10's details: a lock for any game with a `[packages]` table, a files hash, and carried packages as their version alone. |
| 5b-c commands | Confirmed. Adds: the `[recommends]` table (`flint_core::package`, `package list`'s shape), sprite's first lines, `info` reading the tag messages, and the refusal that names the engine pull (section 11). |
| 5b-d the gate in CI | Confirmed. Adds: a case with both games' launchers present at once (two versions in one lock), and a same-version clash refused by Flint's message, not cargo's. |
| 5b-e rhythm leaves | Changed: the destination is a new repository, `chrischaps/flint-rhythm`, not a game's (section 12). Adds: music's judge point, `conducted` and the eleven fields made music's public contract, with rhythm's fields marked in music's schema and `[recommends] rhythm`. Creating the repository is Chris's step. |
| 5b-f (new) the engine from a tag | `[engine] tag`, a cached engine worktree, the schema resolver's `[engine]` key, and `flint package update engine` (section 11). It waits until a game asks: the subtree path works with the pull named. Built as #2176 ("As built: the engine from a tag"). |

## Alternatives considered

- **The crates carry the package's version** (section 1's alternative). It
  is more honest in `cargo tree`, but a release then edits `Cargo.lock`
  outside the folder, and two copies at one number still collide. The
  launcher writes the distinguishing version anyway.
- **A launcher in the game's own workspace**, outside the engine. The spike
  built one (Measured, cases 10 and 11): a non-member's optional
  dependencies aren't locked, so there is no collision with the carried
  copy. But it loses the engine's `.cargo/config.toml` (the 8 MB stack),
  the engine's `Cargo.lock` (reproducibility across games), and the
  compiled crates in the engine's target folder unless the target folder is
  shared by path, which ADR 0137 decision 6 measured as the reason for
  `launch/`.
- **Fetched packages inside the engine's folder** (`packages/<name>@<v>/`,
  or `target/flint-packages/`). Cargo makes them members and refuses two of
  one name (Measured, cases 6 and 7).
- **`[patch]` to swap a carried crate for a fetched one.** Cargo can't
  patch a path source, and every package crate is one.
- **A registry** (crates.io, or a Flint index). Every package's author is
  this account, the packages aren't usable as plain crates (they need the
  engine's workspace), and a registry is a service to run. The table's keys
  leave room for one (section 4).
- **Release data in a tracked index file** (a `releases.toml` on `main`).
  It is outside every package's folder, so writing it breaks the gate. On a
  side branch it works, but it is a second thing to keep in step with the
  tags. Annotated tags carry it at no cost.
- **Releases from GitHub's API** (GitHub Releases). It ties the resolver to
  one host and needs a token for rate limits. Tags work for any git remote,
  including a local one in tests.
- **No lock for a subtree-only game.** It saves a file, but an engine pull
  would then change a game's packages with nothing in its diff to say so.
- **Reverse edges alone for "recommended"** (section 8).
- **Rhythm stays** (section 12).

## Consequences

- #2116, #2117 and #2118 can start, each citing a section here. 5b's draft
  is filed with section 15's changes.
- A package release is one PR changing one folder, tagged after the merge.
  A kernel minor release is one PR changing the kernel and many packages'
  manifests.
- `flint init`'s templates write a range on the carried version in place of
  `"*"` (5b-c), and `scripts/package-kernel-2d.py`'s held template line
  follows.
- A game's `.flint/packages/` and the user cache hold fetched code that
  `flint build` compiles into the game's player. The only commands that
  fetch are named (section 4), and the lock records what was fetched.
- `flint-music`'s public Rust surface grows to what rhythm reaches (section
  12), and #2118's check holds it from then on.
- The plan's first gate (two games, two versions, one checkout) is shown
  possible today for game packages by path (Measured). For a tagged source
  it needs 5b-a's writing-out step.
- `flint-package` stays below 1.0. A later record decides 1.0.

## Measured

All on this machine (Windows 11, cargo 1.99.1), 2026-12-08, `main` at
`b6c7ebf32`.

**The cargo spike** (a stand-in workspace shaped like Flint's: members
`crates/*`, `packages/*/crates/*` and `launch/*`; `[workspace.package]
version = "0.1.0"`; a `flint-package` crate; `packages/toy/crates/flint-toy`
with `version.workspace = true` and `flint-package = { workspace = true }`;
launchers that depend on toy by path; `cargo build --offline --workspace`
from a fresh lock each case):

| Case | Shape | Cargo says |
|---|---|---|
| 1 | One launcher on the engine's toy (today) | builds; one `flint-toy 0.1.0` in the lock |
| 2 | A second launcher on a copy of toy 0.2.0 in a cache outside the engine, its crate still inheriting | `error inheriting version from workspace root manifest's workspace.package.version` / `failed to find a workspace root` |
| 3 | The copy states `version = "0.2.0"` and names `flint-package` by path | builds; the lock holds `flint-toy 0.1.0` and `0.2.0` |
| 4 | The copy states `0.1.0`, from another path | `package collision in the lockfile: packages flint-toy v0.1.0 (...cache...) and flint-toy v0.1.0 (...engine\packages\toy...) are different, but only one can be written to lockfile unambiguously` |
| 5 | As 4, with only the second launcher in the workspace (the first parked) | the same collision: the carried toy is a member through `packages/*/crates/*` |
| 6 | The copy inside the engine at `packages/toy@0.2.0/` | `two packages named flint-toy in this workspace` |
| 7 | The copy inside the engine at `target/flint-packages/toy-0.2.0/`, not in any glob | the same: a path dependency under the workspace's folder is a member |
| 8 | One launcher depending on toy 0.1.0 and toy 0.2.0 (`package = "flint-toy"`) | builds: one binary links both |
| 9 | The copy states `0.1.0+tag.toy-v0.1.0` beside the engine's `0.1.0` | builds; the lock holds both |
| 10 | The launcher in a workspace of its own outside the engine, the engine's player with an optional dependency on the carried toy, a copy at `0.1.0` | builds; one `flint-toy` in the lock, the copy's |
| 11 | As 10, the copy at `0.2.0`; then with `--features flint-player/toy` | builds and links 0.2.0; with the feature, both 0.1.0 and 0.2.0 compile |

**The real half**, in this checkout. A kernel `flint` (`cargo build -p
flint-cli --no-default-features`, 2 min 02 s) was copied aside and run from
there, so the builds' outputs never replaced it. Each scratch game was
`flint init <g> --template 2d`, with `physics = false` deleted, `toy = "*"`
listed, and `tests/fixtures/packages/toy` copied to the game's `packages/toy/`
with `tier = "game"` and no `[build]` table:

| Case | Game | Toy | `flint build` |
|---|---|---|---|
| 1 | `inherit` | 0.1.0, its crate as the fixture writes it | `--dry-run` passes; the build fails in cargo: `failed to parse manifest at ...\packages\toy\crates\flint-toy\Cargo.toml` / `error inheriting edition from workspace root manifest's workspace.package.edition` / `failed to find a workspace root` |
| 2a | `gamea` | 0.1.0, its crate written out (version, edition, license; the engine's `flint-package`, `flint-core`, `flint-script`, `flint-physics` by path; `toml`, `clap`, `anyhow`, `serde_json` by version; no `[lints]`) | built in 80 s, 98 crates compiled (kernel, animation, audio, debug-hud, flipbook, physics, procgen, sprite, toy) |
| 2b | `gameb` | 0.2.0, written out, plus a script function `toy_version()` | built in 8 s, 2 crates compiled (`flint-toy v0.2.0`, `flint-launch-gameb`) |
| 3 | `gamec` | 0.1.0, written out, plus `toy_version()` (other files at the same number) | alone: built in 10 s. With game A's launcher moved back into `launch/`: `package collision in the lockfile: packages flint-toy v0.1.0 (...\gamea\packages\toy\...) and flint-toy v0.1.0 (...\gamec\packages\toy\...)` |
| 4 | `gameb` again | 0.2.0, with game A's 0.1.0 launcher in `launch/` | built in 0.7 s: both versions in one lock |

Each game's own `flint --json script api --filter toy`: game A's lists
`toy_springs`, `toy_steps`, and game B's lists `toy_springs`, `toy_steps`,
`toy_version`. `flint package list --built` in each names toy at its own
version. After every case, `Cargo.lock`'s SHA-256 matched the one taken
before the first build, `git status --short` was empty, and `launch/` held
only its `README.md`, with the launchers parked in `target/flint-launch/`.
The target folder was 6.4 GB after all of it.

So the generated launcher (#1562) holds with two additions, both in section 9:
the fetched crate's manifest written out and versioned apart, and a refusal
of two copies at one number before cargo gives its own message.

## As built: sources (#2171)

Sections 4 to 7 and 9, in `crates/flint-cli/src/commands/build_source.rs`
(a child module of `build`); flint-core only reads the table and the record
(`package/source.rs`). Where it differs from the text above:

- **The record of what was written** is `.flint/packages/sources.toml`, one
  row a package (name, version, folder, source, tag, commit, Cargo version
  and the `[packages]` line it was written for). Every reader of a game's
  packages takes it (`Packages::read_for`), and a line that no longer
  matches its row, or a sourced line with no row, is `bad-manifest` naming
  `flint build`. It is not section 10's `flint.lock` (#2172): it holds paths
  and is per machine.
- **A dependent written out again** is `<version>+e<hash>`, the first 12
  hex of a SHA-256 of the carried folder's files, not the engine commit: a
  dev checkout's dependent can change with no commit, and the version must
  change with it, or cargo reuses a stale build.
- **A game's own package is a dependent too** (#2199). Section 9 named
  the carried packages, and the first build passed a game package over:
  its crate kept its path to the carried crate, and the player linked both
  (case 8). It is written out with the rest, `<version>+p<hash>`, but only
  its manifest and `crates/`, and its row's source is `game`: the copy is
  the launcher's dependency line and nothing else's. Every other reader
  (`Packages::read_for`, the schema list, the lock, the web refusal) skips
  that row and reads the package where it lies, so an edit to its schemas
  or manifest is seen without a build, as for any game package. Its crate
  is still refused at planning when it inherits from a workspace, before
  the writing could hide it. A game's own binary on the original crate is
  refused naming its dependency line and the copy, since a binary outside
  the launcher can't be repointed. A range a folder's version misses
  (the game package's `[requires]` against a path source) names both
  sides; the pick said `no releases meet every range` and nothing more.
- **A dry run fetches** (`flint build --dry-run`): the plan needs the
  versions, so it mirrors, picks and writes `.flint/packages/` out as a
  build does, and never touches the engine's tree.
- **The mirror's folder** is `FLINT_PACKAGE_CACHE` when set (a row of
  `flint_core::env`), else the user cache's `flint/git`. A test sets it:
  `dirs::cache_dir()` reads the Known Folder on Windows, not
  `%LOCALAPPDATA%`.
- **A fetch happens** when there is no mirror, or when what the mirror holds
  meets no line (once a run); a pinned tag or rev the mirror lacks fetches
  too. `--offline` makes either an error naming the source.
- **The web player** has no launcher for a sourced package yet: `flint build
  --web` and `flint export web` refuse a game whose list names a source,
  naming each package.
- **Rust reads the tags as `package-releases.py list` does**, and a unit
  test holds the two to one repository of tags, releases and not
  (`the_tags_read_as_the_release_script_reads_them`). It found one
  difference: the kernel's `engine` is its `api`.
- **A game's own binary** (#2198, `build_copies.rs`): a root binary links a
  sourced package as it links a game package (#1607), through its own
  `[dependencies]` line, and the plan holds that line's `path` to the
  written-out crate, refusing the carried copy, another folder or no
  folder with the line to write. Cargo can't `[patch]` a path dependency,
  and section 9's folder carries the version in its name, so the line
  follows the version by hand: when the version moves, the old folder is
  gone before cargo reads the game, and a failed `cargo metadata` is
  answered by a scan of the game's `Cargo.toml` files for a line on a
  folder no longer written out, naming the new one. A written-out crate
  under the game's root is an implicit member of the game's workspace
  (cargo's rule for path dependencies under a workspace root); that is
  harmless, as it has no bin.

## As built: the lock (#2172)

Section 10, in `flint_core::package::lock` (the format, `Lock::changes`,
`files_hash`) and `crates/flint-cli/src/commands/build_lock.rs` (a child
module of `build`: `lock_of`, `settle`, and `stale` for the readers that
don't resolve). Where it differs from the text above, or says more:

- **A dry run writes it.** `flint build --dry-run` resolves, and writes
  `.flint/packages/` already, so it writes the lock as a build would (as
  `cargo tree` writes `Cargo.lock`). The lock is written once the plan has
  succeeded, before cargo runs, so a failed compile still leaves the lock of
  what it tried.
- **"Only when what resolved changed"** is decided on what the file says,
  not its bytes: a lock that reads as the one the build makes is left alone,
  so a checkout with `core.autocrlf` turning it CRLF is never rewritten.
  Written, it is LF.
- **A game's own package** is in the lock as `source = "game"` and its
  version; the kernel is not a `[packages]` table (it is `[engine] api`). A
  carried package written out again for a replaced dependency is `source =
  "engine"`, as it is carried.
- **A path package** is `source = "path"` with `path`, the folder as
  `flint.toml` writes it, so the lock holds no machine's absolute path.
- **`[engine] source`** is `subtree` for the game's own `engine/` and
  `path` for any other engine (a sibling checkout, `--engine-path`), whose
  folder is per machine and so not written. **`commit`** is the
  `git-subtree-split` of the newest commit saying `git-subtree-dir:
  engine`: the engine repository's commit, which names the engine on any
  machine, rather than the game repository's squash commit. A machine where
  git can't find it (a shallow CI clone) keeps the commit the lock already
  has, so it writes the bytes the machine with the history wrote.
- **The files hash** is `sha256:` over each file's `/`-separated path,
  length and bytes, sorted, with a text file's CRLF read as LF (git's rule:
  a NUL in the first 8000 bytes is binary), so a Windows checkout of a path
  package hashes as a Linux one. It is taken before the crates' manifests
  are written out for this engine.
- **The lock steers the pick.** A git line's release named in the lock is
  the pick's first candidate while the line admits it and its `engine` range
  admits the kernel, so it is kept over a newer one and dropped only when a
  `[requires]` range or the line rules it out. A `tag` pin takes the lock's
  commit for that tag. A tag whose commit has moved since is built at the
  lock's commit (the manifest read at that commit, fetched by hash when the
  mirror lacks it), with a line saying the tag moved and how to take the new
  one: take the package's table out of `flint.lock`. A bare range the carried
  engine now meets goes back to the carried package (section 5's first step),
  and the lock moves with it.
- **`--locked` fetches each git source once** (unless `--offline`), so a tag
  moved on the remote is seen; it refuses that before anything is written
  out, naming the package, the tag and both commits. Every other difference
  (a missing lock, one that doesn't read, a version, a source, a tag, files,
  a carried version, the engine table, a package added or gone) is refused
  after the resolve, naming each package and both values; `.flint/packages/`
  may then hold the new resolve, which is per machine. `--locked` conflicts
  with `--web`: the web build takes no sourced package yet (#2197).
- **`flint check`'s `stale-lock`** is a warning a line, on `flint.lock`, from
  `build_lock::stale`: each `[packages]` line against its table (a range
  that no longer admits the version, another URL, tag or folder), then the
  whole lock a build of what is on disk would write (the record's sourced
  rows, each path package's folder hashed again, the engine's packages)
  against the file. A game with no lock gets no warning: a game that was
  never built would warn after every `flint init`.
- **`flint bundle` and `flint export web`** read it the same way, say each
  line as a `warning[stale-lock]` on stderr and carry them as `stale_lock` in
  their JSON; they never refuse on it, and `flint.lock` is in the bundle's
  leave-out list beside `Cargo.lock`.

## As built: the commands (#2173)

Sections 5, 7, 8, 10 and 11's commands, in
`crates/flint-cli/src/commands/package/` (`game.rs` the game's list, its
manifests and the pick; `edit.rs` `add`, `remove`, `update`; `releases.rs`
`outdated`, `info`) over the source reader of #2171 (`build::sources`:
`releases_in`, `default_source_of`, `meets`) and the plan of `flint build
--dry-run` (`build::settle_packages`). Where it differs from the text above,
or says more:

- **Every edit is a `toml_edit` edit of `flint.toml` and then the dry run's
  plan**, so `.flint/packages/` and `flint.lock` are written by the one path
  `flint build` takes. A plan that fails puts `flint.toml` back byte for
  byte, plans again, and returns the error. A CRLF `flint.toml` keeps its
  endings: toml_edit writes LF, so the lines it kept are given their old
  endings back (`keep_endings`, matched in order by their longest common
  run) and a new line takes the one before it.
- **What `add` writes.** The carried package, when it meets the request,
  as `name = "^<version>"`; else the newest release in the default source
  this kernel admits; `--git` the same in that repository (`--tag` that
  release, `--rev` a `*` line the plan reads the version for); `--path` the
  folder's manifest's version. A standard package set `false` loses that
  line instead (its comment moves to the next line), and one not listed is
  in already, which `add` says and leaves alone. A line already there is
  refused, naming `update`.
- **What comes with it.** Each `[requires]` of the new release, in turn: a
  standard package set `false` loses that line; one whose version the range
  misses moves to the newest release that meets it, its line rewritten; a
  folder line that misses it is refused (change it there). Each is said
  (`brings physics: toy 0.2.0 requires it`).
- **`remove`** writes `= false` for a standard package and deletes any other
  line. A package in the build that requires it refuses it, naming the
  package, when the game lists that package or it isn't a standard one; a
  standard package the list doesn't name, in only because standard ones are,
  goes out with it as `= false`, said (`remove physics` in a `flint init`
  project writes `first-person = false` too, as the 2d template pairs them).
- **`update` with no name** fetches each git source's mirror and picks every
  git package again inside its line, taking its table out of the lock's
  steer: only `flint.lock` moves. A bare line the carried package meets
  stays the carried package's (section 5): `outdated` names a newer release
  in the default source, and `update <name>` takes it, writing the range on
  it so the carried one no longer wins.
- **`update <name>`** moves to the newest release its line admits for this
  kernel, `name@<req>` to the newest that range admits (rewriting a table's
  `version` only when a requirement is given, a tag pin's `tag` too). A
  folder line, a `rev` pin and `= false` refuse, each naming what to do.
  When no release fits the kernel but one fits the range, it is refused
  with section 11's move: on a subtree, `git subtree pull --prefix engine
  <default source> engine-v<api> --squash`, the newest `engine-v` tag the
  release's range admits; else the engine to move to it.
- **Recommendations** are printed for the packages the build leaves out,
  not every package the list doesn't name: flipbook is a standard package,
  in already, so a 2d game's `update sprite` prints only `rig-2d`.
- **`outdated`** is one row a package in the build: the kernel as `engine`
  (its `api` against the newest `engine-v` tag), the rest against their
  source (a carried package's is the default source); a game or folder
  package isn't compared. A source with no mirror under `--offline`, or one
  git can't reach, is that row's `error`, said once a source, and the rest
  still compare. The text shows only what is newer; the JSON has every row.
- **`info`** reads the tags' messages alone (no tree fetched), newest first,
  each release's engine range and whether this kernel admits it, its
  requirements, recommendations and notes; `info engine` lists the
  `engine-v` tags. The release record gained `recommends` and `notes` (the
  message past its TOML head) for it.
- **`--build`** runs `flint build` after the edit and adds its document as
  `build`; without it, each edit ends saying `flint build` is needed, since
  the `flint` and player running are built from the old list.
- **The 2d template** lists sprite as `sprite = "^<carried version>"` (the
  `--engine path` checkout's manifest, else the one compiled in), so `update
  sprite` has a range to move.

## As built: the engine from a tag (#2176)

Section 11, in `flint_core::package::engine` (the `[engine]` table, the
record `.flint/engine.toml`, `Project::engine`, `engine_dir`,
`under_root`) and `crates/flint-cli/src/commands/build_engine.rs` (a child
module of `build`: `ensure`, the checkout). Chris started it on 2026-12-09
by asking for it, which settled its `needs-decision`. Where it differs from
the text above, or says more:

- **The table** is `tag` (`engine-v<api>`, refused otherwise, naming
  `flint package info engine`) and an optional `git`, which defaults to
  section 5's source (`FLINT_PACKAGE_SOURCE`, `[sources] default`, the
  engine repository). `rev`, `branch` and `path` are refused: a folder is
  `--engine-path`, a commit is a subtree. A game whose `engine/` is an
  engine checkout and whose `flint.toml` has an `[engine]` table is refused
  when the project is read (`ProjectError::TwoEngines`), so every command
  names both, before anything is fetched.
- **The checkout is keyed by repository and tag**, not by tag alone:
  `<engines>/<host>/<owner>/<repo>/<tag>/`, as the mirrors are keyed, so two
  repositories' `engine-v0.3.0` never share a folder. `<engines>` is
  `FLINT_PACKAGE_CACHE/engines` when that is set (the tests' cache), else
  the user cache's `flint/engines`, beside `flint/git`. It is a worktree of
  the bare, treeless mirror the packages read, made by `git worktree add
  --detach`: measured over `file://` on this tree, 2,786 files in 2.6 s and
  four batched fetches, not a fetch a tree.
- **flint-core reads a record, not the cache.** flint-core runs no git and
  knows no cache folder, so `flint build` writes `.flint/engine.toml` (tag,
  source, commit, the folder) once the checkout is there, and
  `Project::read` takes the folder from it when its tag and source are the
  table's and the folder is an engine checkout. `Project::schema_dirs` reads
  a leading `engine/` through it (`under_root`), so `[project] schemas =
  ["engine/schemas", "schemas"]` is unchanged, and so do
  `package::engine_packages_dir`, `flint build`'s `find_engine` and every
  reader built on them. With no record, or one for another tag, the schema
  resolver's error (`SchemaDirsError::EngineNotCheckedOut`) and
  `find_engine` name `flint build`, as an unbuilt package does.
- **The commit** is the lock's while the lock's `[engine]` names this tag
  and repository, else the one the tag names now. A build at the lock's
  commit with the checkout already there touches no network, offline or
  not. A tag that moved since the lock is built at the lock's commit, with a
  line saying so; `--locked` fetches the mirror once and refuses a moved
  tag, naming both commits. A tag is a release (section 6), so a build with
  no lock reads the mirror's tag without fetching, as a package's pick does.
- **`flint.lock`'s `[engine]`** gains `tag`: `source` is the repository's
  URL, `tag` the tag and `commit` the checkout's, beside `api`.
- **`flint package update engine`** takes the newest `engine-v*` tag in the
  table's repository that the caret on the tag now admits, so it never
  crosses a breaking kernel; `update engine@<req>` the newest `<req>`
  admits. It rewrites `[engine] tag` alone (its comment kept), retakes the
  tag's commit, and the dry run's plan checks the new engine out and
  rewrites the lock: `flint.toml`'s one line and `flint.lock` are the only
  files of the game that change. It says each release's notes between the
  two tags, oldest first; migrating the game's scenes and scripts across
  them stays by hand. A package release needing a newer kernel names
  `flint package update engine@^<x>` on a tagged engine where a subtree
  names the pull, and `outdated`'s engine row says `how: "tag"` with that
  command.
- **The checkout is shared**: `flint build` writes `launch/<id>/` and the
  engine's `target/` there, as in any engine checkout, and holds the build
  lock while cargo runs, so two games on one tag build one after the other.
  A checkout whose mirror was deleted is no longer a worktree; `flint build`
  then refuses the folder, naming it, rather than deleting a `target/` it
  didn't make.

## As built: rhythm leaves (#2175)

Section 12, done. The package is [chrischaps/flint-rhythm](https://github.com/chrischaps/flint-rhythm),
at its root, its history `git subtree split --prefix=packages/rhythm` from
`0b5bf326c`; the engine has no `packages/rhythm`. Where it differs from the
text above, or says more:

- **The kernel says where an outside package lives.** `packages/engine/package.toml`
  has `[outside] rhythm = { git, version, commands }` (`flint_core::package::Outside`,
  `line(name)` the `[packages]` line). Everything that names rhythm without
  its manifest reads it: `InUse::resolve` turns `rhythm = "*"` into one
  `bad-manifest` whose hint is the line; `flint_scene::outside_fields` makes a
  field music's schema marks `package = "rhythm"` an `unlisted-package`
  naming the repository; `absent::missing_command` takes `commands`
  (`music calibrate`, `music chart`) after the carried manifests, and
  `output::finish` words any `MissingPackage` of it with the line
  (`absent::outside_words`); `package list` shows `outside`, and docs-check
  lets a page name its commands and package. A second outside package is a
  row there.
- **Music's side is a recorded contract.** `[rust] public = ["flint-music"]`:
  the bump check's Rust half holds a crate another package's crate depends
  on, which an outside package's never is in this repository, so it now also
  holds the crates a manifest names public (`surface_crates`). Music is
  0.1.1, its `surface.txt` recorded, and rhythm requires `^0.1.1`. The chart
  judge is held here by a toy (`player::chart_judge_tests`), since nothing
  in the engine fills it now.
- **Rhythm doesn't vendor the release script.** Its release workflow checks
  Flint out and runs `scripts/package-releases.py message --manifest
  package.toml --notes <file>` (new: the head as the engine's tags write it,
  then the notes), so its tags read as `flint build` reads every release. Its
  notes are its own `CHANGELOG.md`.
- **Its crates build inside a Flint checkout.** They name Flint crates as
  `workspace = true` and each other by path (the engine's workspace no
  longer declares them), and `gilrs-core` in full. CI lays the repository at
  a checkout's `packages/rhythm`, runs `package-sync.py`, the crates' tests,
  a `flint` built with it and `tests/cli.py` (the commands, the contract, a
  synthetic replay, `flint check` and a judged headless playtest of its test
  game), against the newest `engine-v*` tag its `engine` admits (main until
  there is one) and nightly against main.
- **Measured** with a `file://` copy of the repository tagged `rhythm-v0.1.0`
  and a scratch game listing it by source: `flint build` fetched the tag,
  built `flint-launch-game` with rhythm in 1 min 09 s (warm), wrote
  `flint.lock` with its commit and files hash, and the built flint had
  `music calibrate`, `music chart play|replay` and `validate --rhythm`; a
  synthetic perfect replay hit both pulses. The package matrix
  (`package-check.sh`) is 63 configurations, every one passing: rhythm alone
  is gone from each launcher's list (31 for the player, 32 for the CLI).

## Decisions

Each one is Chris's. The recommendation is written first. Chris accepted all
fourteen as written on 2026-12-08: decision 1 keeps a package's version in
`package.toml` alone, decision 5 takes the carried engine and then the
engine repository's tags, and decision 12 sends rhythm to a new
repository, `chrischaps/flint-rhythm`.

1. **Where a version lives** (section 1): `package.toml` alone, its crates
   at the kernel's version by `version.workspace`; a kernel release touches
   `Cargo.lock`, a package release doesn't. The alternative is crates at the
   package's version, with the gate restated. Recommended: `package.toml`
   alone. **Accepted.**
2. **What the engine API version covers** (section 2): one number for the
   Rust surface packages build against and the data surface games use;
   Cargo's 0.x rule; Phase 5 ends below 1.0, and a later record decides
   1.0. Recommended as written. **Accepted.**
3. **A package's public surface** (section 3): `[provides]` with field
   types and defaults, plus the Rust of crates another package depends on;
   a changed default is breaking. Recommended as written. **Accepted.**
4. **Sources** (section 4): `path` and `git` (tags `<name>-v<version>`), no
   registry until a package has an author outside this account, with
   `registry` reserved; the mirror in the user cache, the written-out copy in
   `.flint/packages/`; only `build` and `package add|update|outdated|info`
   fetch. Recommended as written. **Accepted.**
5. **The default source** (section 5): the carried engine, then the engine
   repository's tags, overridable by `[sources] default` and
   `FLINT_PACKAGE_SOURCE`. The alternative is the carried engine only.
   Recommended: both. **Accepted.**
6. **Stable** (section 6): a release is a tag; a pre-release only when the
   requirement names one (semver's rule). Recommended as written. **Accepted.**
7. **The pick** (section 7): the newest release the kernel admits, a line
   naming a newer one that needs a newer kernel, data from annotated tags
   read with one `--filter=tree:0` fetch. Recommended as written. **Accepted.**
8. **Recommended packages** (section 8): a `[recommends]` table of reasons,
   printed by `add`, `update` and `info` and never added; reverse edges in
   `info`. The alternatives are reverse edges alone, or nothing. Recommended:
   the table. **Accepted.**
9. **The launcher** (section 9): stays in the engine's workspace; a fetched
   crate written out with version `+g<commit>`; dependents re-pointed; a
   same-version clash and an inheriting crate refused before cargo; a build
   lock. Recommended as written, from the spike. **Accepted.**
10. **`flint.lock`** (section 10): written by `build` and the package
    commands, held by `--locked`, present for any game with a `[packages]`
    table, carried packages as their version alone. Recommended as written.
    **Accepted.**
11. **The subtree** (section 11, ADR 0136 decision 6): either, the subtree
    the default until one game has shipped on a tag; the kernel from a tag
    only as a whole engine (`[engine] tag`), 5b-f, waiting for a game to
    ask; on a subtree, `update` names the pull. Recommended as written.
    **Accepted.**
12. **Rhythm** (section 12, ADR 0136 decision 4): to a new repository,
    `chrischaps/flint-rhythm`, since its game is gone; music's judge point,
    `conducted` and the eleven fields become music's public contract. The
    alternative is to keep it until a rhythm game exists. Recommended: its
    own repository. **Accepted.**
13. **Releases** (section 13): annotated `<name>-v<version>` and
    `engine-v<api>` tags made by a workflow after the merge; notes from
    `changelog.sh since --package` in the tag's message; a kernel minor
    re-releases the packages with widened ranges; the table at the book's
    `reference/package-releases.md`. Recommended as written. **Accepted.**
14. **5a's and 5b's tickets** (section 15): as the two tables say, with 5b-f
    new and waiting. Recommended as written. **Accepted.**
