# Flint on the Web

Status: M0 spike (#95), async startup (#99), the vfs (#97), platform shims
(#100), sound (#101), game bundles (#98), first light (#102),
[play.chaps.dev](#playchapsdev-103) (#103; [its own repo](#the-site-leaves-the-engine-1813) since #1813), [Flint Kart](#flint-kart-104)
(#104), Firefox's frame rate ([#121](#firefoxs-cadence-121)) and phone frame pacing ([#140](#frame-rate-on-phones-140)) done, epic #94. The browser entry runs the real `PlayerApp`: it fetches a game bundle
with a progress bar, serves every read from it through the vfs, opens the
WebGPU device without blocking and draws to a page canvas that follows the
window's size. A Begin gate starts the sound and locks the pointer with one
click. SET + DRIFT (Float) plays whole in Chrome
([First light: Float](#first-light-float-102)), and so does a whole Flint
Kart race against five AI racers, with keys or a pad
([Flint Kart](#flint-kart-104)).
A bare page with no bundle still plays the First Light scene, made of the
engine's own geometry.

## Try it

```bash
rustup target add wasm32-unknown-unknown
cargo check --target wasm32-unknown-unknown -p flint-player   # the whole player
cd crates/flint-player
trunk serve                 # http://127.0.0.1:8080, the player on the First Light scene
trunk build --release       # dist/, with wasm-opt -Oz (trunk fetches binaryen)
trunk build --release --cargo-profile web-release   # what the site ships (#123, Size)
```

CI keeps this compiling (#96). The `wasm32 check` job in
`.github/workflows/ci.yml` runs `scripts/wasm-check.sh` on every PR: a wasm32
clippy pass over `flint-player` and the workspace crates it links, with every
lint off but `disallowed_methods`: the root `clippy.toml`'s list (reads past
the vfs, `as_float`, the wgpu seams), which native `cargo clippy` reads too,
plus `scripts/wasm-clippy/wasm-only.toml`, which denies `Instant::now`,
`SystemTime::now` and their `elapsed()` (#761: on native `web_time::Instant`
is `std::time::Instant`, so only a wasm build can tell them apart). Those are
the calls that compile but panic. #100
moved the 32 sites that predated the check to `web-time` and removed
their allows, so a std time call in a runtime crate now fails the check.

The page is `crates/flint-player/index.html` and builds the `flint-web` bin
(`src/bin/flint_web.rs`), the web twin of `main.rs`. Since #2197 the page's
body is the library's `web_host` module (`src/web_host.rs`; the names
`flint_web.rs` below are its), and the bin only registers the stock packages
and calls `web_host::run()`, so `flint build --web` can write a launcher of a
game's (`launch/<id>.web/`) that registers a sourced or game package after
them and runs the same page. Its arguments come from the query string
instead of clap:

| Query | Desktop flag | Meaning |
|---|---|---|
| `game=<id>` | | a game play.chaps.dev packed: the bundle at `games/<id>/<id>.flintpack` ([play.chaps.dev](#playchapsdev-103)). `bundle` wins over it |
| `embed=1` | | the iframe view: the world and its Begin button, no wordmark, title or hints; the full-screen button only where the iframe allows it ([Full screen](#full-screen-135)) |
| `fullscreen=0` | | start the gate's full screen switch off, which is otherwise on for a touch screen ([Full screen](#full-screen-135)) |
| `webgpu=0` | | show the no-WebGPU film in any browser, to check it |
| `bundle=<url>` | `--bundle` | a `.flintpack` from `flint bundle`, relative to the page. Its manifest names the scene and schemas; its late bundles are fetched beside it |
| `scene=<url>` | `<scene>` | with `bundle`: a scene inside it instead of the manifest's. Without: a scene TOML fetched relative to the page. Default `scenes/web_first_light.scene.toml`, copied from `web/scenes/` by trunk |
| `msaa=1\|4` | `--msaa` | scene-pass MSAA |
| `scale=<f>\|auto` | `--render-scale` | the 3D scene's render scale ([Render scale](#render-scale-122)). By default a page draws the scene at no more than DPR 1.5 and the HUD at the full DPR; a number from 0.25 to 1 draws at that scale whatever the DPR (`scale=1` is native); `auto` keeps the cap and steps under it to hold 60 fps |
| `style=<word>` | `--style` | a registered style over the scene's post-processing (#328), e.g. `style=ascii:cell=12`; repeat the key for more (`style=ascii&style=invert`). Kept through scene transitions; a bad word is a console warning, not a page that won't start |
| `width=&height=` | `--width --height` | fix the canvas to that many CSS pixels; otherwise it fills the page |
| `frame_step=<s>` | `--frame-step` | step game time exactly s seconds a frame |
| `hold_at=<s>` | (`--screenshot-at`) | stop game time at s seconds (`PlayerApp::hold_at`), so a page holds an exact moment for a screenshot |
| `perf=1\|cpu` | `--perf` | the perf readout in a corner (#120): frame times, each phase's CPU time, the slowest scripts and each pass's GPU time ([The perf readout](#the-perf-readout-120)) |
| `mix=old` | | the mix as before #138, to compare: placed sounds on kira spatial tracks, and every sound mixed whether anyone can hear it or not ([A cheaper mix](#a-cheaper-mix-138)) |
| `fps=30\|60\|auto\|native` | | which refreshes are drawn ([Frame rate on phones](#frame-rate-on-phones-140)). A rate is a whole number of refreshes (30 is every other at 60 Hz, every fourth at 120); `auto` draws every refresh while the frames hold it and drops to a rate they hold when they don't; `native` is every refresh, unpaced. Default `auto` where the primary pointer is a finger (`pointer: coarse`), `native` elsewhere |
| `begin=auto` | | lift the Begin gate as soon as it is ready, with no click (#381), for a measuring driver (`tools/web-perf/run.mjs`). With no gesture the browser refuses the pointer lock, sound starts only where autoplay is allowed, and the full-screen switch, which rides on a real click, stays off |
| `tilt=<roll>,<pitch>` | `--tilt` | stand in for the phone's tilt, degrees from its rest ([Tilt](#tilt-2404)): a desktop browser leaned as a phone would be |
| `loop=poll` | | winit's flat-out `ControlFlow::Poll`, as before #121, to compare against the default of one frame per `requestAnimationFrame` ([Firefox's cadence](#firefoxs-cadence-121)) |

The engine schemas are compiled in (`build.rs` embeds `schemas/components`
and `schemas/archetypes`), since a browser can't list a directory. A
bundle's own schema directories load over them.

## Game bundles (#98)

A browser has no files, so a game ships as one or two fetched blobs. `flint
bundle <game>` packs the game folder; `flint_core::bundle` is the format.

```bash
flint bundle ../Float                     # dist/float.flintpack, dist/float.audio.flintpack
flint bundle ../Float --list --dry-run    # every file, its size and its bundle; writes nothing
flint-player --bundle dist/float.flintpack   # play it on the desktop, every read from the bundle
# web: put both files next to index.html and open ?bundle=float.flintpack
```

**Format.** `FLINTPAK`, a `u32` format version, a `u32` manifest length, the
manifest as TOML, then every file's bytes back to back, uncompressed. The
manifest names the game, the start scene, the schema directories in load
order, the late bundles and each file's path, offset and size. Most of a
game is PNG, GLB and Ogg, compressed already; a host can still gzip the
whole file on the wire. `bundle::total_len` reads the real size from the
first bytes, so the progress bar is right even when Content-Length is the
gzipped size.

**What goes in.** Everything under the game root but the default excludes:
dot-folders, `target/`, `dist/`, `docs/`, `screenshots/`, `snapshots/`,
`renders/`, `reference/`, `scratch/`, `tmp/`, `logs/`, `tools/`, `src/`,
`engine/` (except `engine/schemas/`), Markdown, shell and Python scripts,
source art (`.blend`, `.psd`, `.kra`, `.xcf`) and Cargo files. A
`bundle.toml` in the game root adds to them:

```toml
name = "float"
scene = "scenes/float.scene.toml"
schemas = ["engine/schemas", "schemas"]   # the default
exclude = ["scenes/mixamo_spike.scene.toml", "scenes/snap_*.scene.toml"]
include = []          # wins over any exclude
[late]                # replaces the default; fetched in this order
ambience = ["audio/ocean_loop.ogg", "audio/wind_light.ogg"]
audio = ["**/*.ogg", "**/*.wav", "**/*.mp3", "**/*.flac"]
```

**Audio comes late.** By default every audio file goes to a second bundle the
player fetches once it is running. A browser won't start sound before the
first click anyway (#101), so nothing is lost by playing the first frames
silent. When a late bundle lands the web entry installs the grown source
(`vfs::install`), `vfs::generation()` moves, and the player runs
`load_audio_from_world` again: sounds already loaded are skipped. An
autoplay `audio_source` whose sound isn't loaded yet now waits unsynced
(`flint-audio/src/sync.rs`) instead of being marked done, so the ocean loop
starts when its file arrives. One-shot sounds a script fires before then are
lost, the same as with a missing file. `flint-player --bundle` adds the late
bundles three seconds in, so the desktop takes the same path.

**Ambience first, then decoded a little a frame (#124).** Late parts are
fetched one after another in the order `[late]` lists them, and a file goes to
the first part that matches, so a game puts what it plays from the first
second in a small part of its own: Float's ocean and wind are 0.33 MB before
6.78 MB of songs and one-shots. Nothing is decoded in the frame it lands.
`load_audio_from_world` with `queue` (every web load, and the late-bundle
path everywhere) hands each sound to `AudioEngine::queue_sound`, and
`tick_av_systems` calls `decode_queued` with 2 ms a frame
(`AUDIO_DECODE_BUDGET`). `flint_audio::decode` does what kira's
`StaticSoundData::from_cursor` does, one symphonia packet at a time, into an
`Arc<[Frame]>` sized from the stream's frame count, so finishing a song costs
no copy (the copy alone was a 67 ms frame). The queue takes audible autoplay
sources first, then the rest smallest first, so one-shots come before songs.
A script that plays a queued sound decodes it on the spot if its file is
64 KB or less (`DECODE_NOW_BYTES`); a bigger one goes to the front and that
play is skipped, with a warning that says so. kira's `StreamingSoundData`
was the other way. It decodes on a thread of its own
(`std::thread::spawn` in kira's `decode_scheduler.rs`), and this wasm build
has none.

Measured in headless Chrome 156, the line throttled to 1.5 MB/s from the main
bundle on (job tooling `arrive.mjs`, the `?perf=1` readout):

| | before (play.chaps.dev, main) | after |
|---|---|---|
| sea heard | with everything, after a 900–983 ms frame (+5.7 s and +27 s after Begin in two runs) | decoded and started +0.81 to +0.85 s after Begin (four runs, one unthrottled) |
| worst frame while the audio lands and decodes | 900 and 983 ms (1017/1600/800 ms unthrottled) | 16.8–16.9 ms (three runs). A first cut, 4 ms a frame and a `Vec` copied into the `Arc` at the end, still had 50–67 ms frames as each song finished |
| late audio buffers | 35–41 | 9–15, all in the first second's startup frames, which both builds share |
| decoding cost | one frame | 49 sounds in 0.7–0.8 s of frame time, spread over about 6 s; each song over 64–71 frames, longest step 2.6 ms |

The first second after Begin still has 250–930 ms frames in both builds:
startup, not sound.

**Checked before it's written.** A missing file should fail in the packer,
not as a pink texture deep in play. Before writing, the packer:

- loads every packed scene from the packed files, with the bundled schemas,
  expanding prefabs through the vfs, and fails on an archetype no schema
  defines;
- reads every string in scenes, prefabs, particle effects and chunks that
  looks like a file (a known extension after a stem), plus each
  `model.asset`, and fails if none of the places the runtime looks (beside
  the file, one level up, and their `models/`, `scripts/`, `audio/`,
  `textures/`, `sprites/` ... folders) holds it. A model may also be a
  `<name>.procgen.toml` the player builds;
- does the same for string literals in Rhai scripts. A name a script builds
  at run time (`"splash_" + n + ".ogg"`) can't be checked; the literal
  `".ogg"` has no stem and is skipped.

Packing Float on the first try failed this way: `scenes/mixamo_spike.scene.toml`
names `mixamo_body.glb`, which isn't in the repo. Float's `bundle.toml`
leaves that spike scene out, with the `snap_` scenes kept for reference
renders.

**Float**, packed with the `bundle.toml` above (Float at `7b37e1e`, its
engine subtree's schemas):

| Bundle | Files | Size | gzip -9 |
|---|---|---|---|
| `float.flintpack` (scenes, schemas, scripts, models, textures, sprites) | 92 | 3.66 MB | 1.59 MB |
| `float.audio.flintpack` (49 Ogg files, 5.3 MB of it the four music beds) | 49 | 7.11 MB | 6.96 MB |

`models/body.glb` is 2.45 MB of the main bundle on its own.

**In Chrome** (release build, `?bundle=float.flintpack`, network throttled to
1.5 MB/s over CDP): the 14.2 MB wasm took about 10 s, then the status line
counted `float.flintpack 0.3 / 3.7 MB` up to 3.7 over 2.3 s. The scene loaded
from the bundle (44 entities) and drew Float's raft, body and ocean while
`audio 0.2 / 7.1 MB` filled over the next 4.8 s, and the bar faded on
`late bundle audio: 49 files`. The frame then stopped on a `std::time`
panic right after startup ("time not implemented on this platform"): this
was measured before #100 moved those sites to `web-time`. With every engine read now live, the release
wasm is 14.2 MB after `wasm-opt -Oz`, 5.1 MB gzipped (it was 9.4 / 3.5 MB
while the vfs left file-reading code dead).

## play.chaps.dev (#103)

> **Since #1813 the site is its own repo**,
> [chrischaps/play.chaps.dev](https://github.com/chrischaps/play.chaps.dev).
> The steps below still run, in that repo's `deploy.yml`, on a Flint
> checkout at the commit its `games.toml` pins (`[flint] ref`). `games.toml`
> and `build.py` moved there. Here, `play.yml` became the "Web trial": the
> player built the same way and Sun Prints exported with it, deploying
> nothing. See [The site leaves the engine](#the-site-leaves-the-engine-1813).

**One address for every game.** `play.chaps.dev/?game=float` plays SET +
DRIFT, and the next game is one more `?game=`. A subdomain per game was the
other choice. One site wins because the player is the same 7 MB of wasm for
every game, so a visitor who has played one has the engine cached for the
next. It also needs one DNS record and one Pages site, and a new game is a
few lines in the site's `games.toml`, not a new repo.

**What the site is.** `.github/workflows/play.yml` builds it on every push
to `main` that touches the player, and on a manual run:

1. `trunk build --release --cargo-profile web-release` in
   `crates/flint-player`, the player page (the profile is under Size);
2. `cargo build -p flint-cli`, for `flint export web`;
3. `python tools/play-site/build.py`, which fetches each game in
   `games.toml` at its pinned commit (a GitHub tarball; nothing to clone)
   and runs `flint export web <game> --out site --player <dist> --name <id>
   --meta ...` on it ([#106](#flint-export-web-106)): the player into the
   site root, the bundles into `games/<id>/`, the game's entry into
   `games.json` (what the page shows). It then writes `built-from.txt` (the
   Flint commit and each game's);
4. `actions/upload-pages-artifact` and `actions/deploy-pages`. This repo's
   Pages site serves the result, with `play.chaps.dev` as its custom domain.

A pull request that touches the page, the bundler or the site builds it the
same way, as a trial, and publishes nothing; the site it would have deployed
is the run's `github-pages` artifact. Soba deploys by pushing to a Pages
repo with a deploy key. This deploy uses Pages from Actions instead: there
is no new secret, and no repo's history grows by 25 MB of wasm and bundles
on every push.

A game is pinned to a **commit**, not a branch, so a push to a game's repo
can't change or break the site between Flint deploys. Moving a game forward
means changing its `ref`. Float is pinned to its `engine-catchup` branch
(#102): the engine subtree at Flint `main`, plus its `bundle.toml`.

**A game in this repo** (#430) gives `path`, a folder in the Flint
checkout, in place of `repo` and `ref`. `build.py` exports it from where it
is, so it plays at the commit the site is built from and needs no pin:
every deploy then checks an engine feature in a real browser at the
engine's own commit. Sun Prints (`tools/play-site/sunprint/`,
`?game=sunprint`) is the first: a garden whose whole look is a
user-authored style, a cyanotype in a `.shader.toml` and two WGSL passes,
which on the web only the browser compiles (#415). `build.py --only
sunprint` builds just that game for a local trial.

**The doorway.** Before any wasm is fetched, an inline script in
`index.html` decides whether this visit can play:

- no `?game=` (or `bundle`/`scene`) and a `games.json` beside the page:
  the chooser, a card per game with its poster. A `games.json` of one game
  (a `flint export web` folder) plays that game instead: the doorway writes
  its `?game=` into the address before it opens;
- a `?game=` the site doesn't have: the chooser, saying so;
- no `navigator.gpu`, or no adapter from `requestAdapter()`: the game's
  film from chaps.dev, full-bleed and muted, with the reason and the
  browsers that play it. A missing adapter gets its own reason (hardware
  acceleration off, or a blocklisted GPU). A film with a sound track
  (FlintKart's race, #2161) gets an Unmute switch top right, shown once the
  browser says so: Firefox's `mozHasAudio` and Safari's `audioTracks` at the
  metadata, and in Chrome, which has neither, `webkitAudioDecodedByteCount`,
  which a muted film fills by its first frame (4 KB of the race; a film
  with none decided after two seconds). The press is the gesture that lets
  it play aloud, the sound rising over half a second; muting again keeps it
  playing. Under `prefers-reduced-motion` the film has the browser's
  controls instead;
- otherwise the gate takes the game's title and line from `games.json`
  (not the scene file's name), and the player loads.

`Trunk.toml` makes this hold. Its `pattern_script` loader awaits
`window.flintDoorway`, a promise the doorway resolves only when the game
can play. Its `pattern_preload` preloads only the 90 KB JS glue. Trunk's
default loader also preloads the wasm, so even a browser that can't play
would have downloaded the whole wasm (7 MB). Under `trunk serve` there is no `games.json`
and the page plays what the query names, as before.

**Embed.** `?game=float&embed=1` is for iframes. It shows the world and its
Begin button, with the progress hairline centred low, and no wordmark,
title or hints. Without WebGPU it shows the film with the reason, without
the caption or the browser list. To embed it:

```html
<iframe src="https://play.chaps.dev/?game=float&embed=1"
        allow="autoplay; fullscreen; gamepad; accelerometer; gyroscope" allowfullscreen
        style="width: 100%; aspect-ratio: 16 / 9; border: 0"></iframe>
```

A click on Begin inside the iframe is the iframe's own user activation, and
it starts the sound and locks the pointer. `allow="gamepad"` lets the pad
through to a cross-origin frame, and `accelerometer; gyroscope` a phone's
tilt ([Tilt](#tilt-2404)): without them a cross-origin frame gets no
`deviceorientation` at all.

**Checked locally** (the site assembled by `build.py` from Float at
`c06e1c9`, served by `python -m http.server`):

| Visit | Browser | Result |
|---|---|---|
| `/` | headless Chrome 156 | the chooser; 0.45 MB fetched (the poster), no wasm |
| `/?game=float` | headless Chrome, WebGPU | the gate reads SET + DRIFT; the world runs behind it from the bundle |
| `/?game=float` | Firefox 159, `dom.webgpu.enabled` off | the film and "SET + DRIFT plays in the browser through WebGPU, and this browser doesn't offer it". The server log shows the page, the JS glue and `games.json`, and no wasm or bundle |
| `/?game=float&embed=1` in an 800x450 iframe on another origin | headless Chrome | Begin only; a real mouse click on it lifted the gate onto Float's title screen |

**Setting it up** (once, by hand; none of it is in the repo):

1. Porkbun DNS for chaps.dev: a `CNAME` record, `play` → `chrischaps.github.io`.
2. This repo's Pages, built by Actions, on that domain:
   `gh api -X POST repos/chrischaps/Flint/pages -f build_type=workflow`, then
   `gh api -X PUT repos/chrischaps/Flint/pages -f cname=play.chaps.dev`, and
   **Enforce HTTPS** once GitHub has issued the certificate. WebGPU needs a
   secure context.
3. Run the **Play site** workflow (or push to `main`).

**Not done here.** Safari can't be run from Windows. Firefox on macOS was
stood in for by Firefox on Windows with WebGPU turned off, which takes the
same path. A threaded AudioWorklet build would need cross-origin isolation
headers, which GitHub Pages can't set (the issue's second risk). #136 mixes
in an AudioWorklet without them, in a second wasm (see Sound).


## The site leaves the engine (#1813)

**Why.** Every game carries Flint as a git subtree, so every byte of this
repo is in every game (ADR 0122). A richer front page for play.chaps.dev
(chaps.dev's look, films, more than a list) would have put a website in
Float, FlintKart and the rest. And `crates/flint-player/index.html` is
what any `flint export web` ships, so a curated front page there would
have been every exporter's.

**What moved.** `tools/play-site/games.toml` and `build.py` went to
chrischaps/play.chaps.dev, with the Pages deploy and the custom domain.
`games.toml` gained `[flint] ref`, a Flint commit pinned the way each game
is, so an engine push can't change the site either. Its front page (Astro,
chaps.dev's palette) is at `/`, and the exported player is at `play/`.

**What stayed.** The player, its doorway, and `flint export web`. Also Sun
Prints (`tools/play-site/sunprint/`), which the site packs as a `path`
game from its Flint checkout, and `play.yml`, now a trial that builds the
player and exports Sun Prints at every engine commit. That keeps the
browser path tested between pin moves. The site's own weekly run builds
every game against Flint `main` without deploying.

**`--home`.** For the player at `play/` to hand over to a front page, `flint
export web --home <url>` writes `home` into `games.json`. With several games
listed and none named, the doorway goes there instead of drawing its own
list, and `quit_game()` goes back there. An `?embed=1` iframe keeps the
player's own list. Only a path or an http(s) URL is allowed, since the page
navigates to it. The old addresses (`/?game=float`, and chaps.dev's
`/?game=<id>&embed=1` iframes) are the front page's to forward: its first
script sends any `game`, `bundle`, `scene` or `embed` query on to `play/`.

## flint export web (#106)

`flint export web <game> [--out dir]` runs the site's steps for any one
game: it copies the player (or builds it with trunk from the CLI's own
tree, so packer and player agree on `bundle::FORMAT_VERSION`), packs
`games/<id>/` with the game's `bundle.toml`, and merges the game's entry
into `games.json`. Several exports into one folder make one site, which is
what `build.py` now does for play.chaps.dev. A folder of one game plays it
at its bare address, and `?scene=` picks another scene from its bundle.
`bundle.toml` gained `[web]` (the `games.json` keys) and `[mount]` (a
folder outside the game packed inside it); a game with no `engine/schemas`
packs the engine's. Book: guides/publishing-to-the-web.md.

**Checked locally** (2026-11-09, Windows 11, Chrome 156 headed over CDP,
`python -m http.server`):

| Run | Result |
|---|---|
| `flint export web` of the examples, no `--player` | trunk built the player in 5 m 54 s (cold `web-release`); `demo.flintpack` 228 files 106.12 MB, `demo.audio.flintpack` 14 files 1.84 MB |
| `/` | the address became `/?game=demo`; the gate read "Flint demos"; the tavern loaded (49 entities), its scripts started, the late audio bundle arrived |
| `/?scene=pencil_sketch.scene.toml` | `&game=demo` added; Pencil Sketch (11 entities) drawn from the same bundle |
| `build.py` (Float `3e0b75f`, FlintKart `bd910be`) through export | float 16.03 MB in 3 bundles, kart 91.88 MB in 2 plus its film and poster; `games.json` holds the keys and values the old script wrote |

The demo bundle was large because the tavern's `wooden_bench.glb` (31 MB) and
`wood_planks.png` (27 MB) were; #759 capped both at 2048 texels a side
(3.6 MB and a 1.9 MB `wood_planks.jpg`). The packer doesn't drop files no
scene reads.

**One scene of a project** (#1803): `flint export web <x.scene.toml>` packs
that scene and what it reaches from its project's root (`flint bundle
<scene>`, #382), so a repo of many demos ships each on its own; the id is
the scene's stem, the title its `[scene] name`, and the root `bundle.toml`'s
`name` and `[web]` are left to the whole project. `games.toml`'s `scene`
key is that path in a repo, and `build.py` exports `<repo>/<scene>`.
flint-demos is listed that way, six cards from one pin. Checked (2026-11-28,
build.py `--only` the six from flint-demos `1e7a176`): Plaintext 1.44 MB,
Kindling 1.32, Understudy 11.91, Relief 7.47, the Luminarium 10.92,
Murmuration 0.42, each with its poster, and each plays in `flint-player
--bundle` from its pack alone. Two gaps it found: a terrain spec's layer
textures were never packed (#1802, `check/references.rs` now reads
`.terrain.toml`), and a scene path a script builds at run time is out of
the packer's sight, so a game writes such paths out whole.

## Flint Kart (#104)

Flint Kart (chrischaps/FlintKart) is the second game on the site, and the
first with a race loop: a gamepad-first menu, a countdown, six karts with
items and drift boosts, five of them Rhai AI racers, laps, standings and a
results screen. `play.chaps.dev/?game=kart`.

**The engine catch-up.** The newest game was on `feature/trike-backports`
(2026-09-03, FlintKart PR #1, which carries items-and-powerups too), with
its subtree at Flint `81e54fc`. Unlike Float's, its last squash's split is
still in Flint, so one `subtree pull --prefix=engine engine main --squash`
brought 166 commits in with no conflicts, and `HEAD:engine` is
byte-identical to Flint `main`'s tree. FlintKart's `engine-catchup` branch
is that pull plus `bundle.toml` and `web/`. Every scene ran natively on the
new engine with no warning from the content, and the bundle checker passed
on the first pack. Nothing in the game needed changing.

**The bundle.** It starts on `scenes/main_menu.scene.toml` and leaves out
the render captures and `logo.png` at the repo root (the menu draws
`sprites/logo.png`), the personal `mountain_switchback_chris` scene and the
2.2 MB `Panorama_Lush` skybox only that scene names, the source music,
`tracks/` (the input to `build_branching_track.py`) and `web/`:

| Bundle | Files | Size |
|---|---|---|
| `kart.flintpack` | 108 | 3.31 MB |
| `kart.audio.flintpack` (24 Ogg files) | 24 | 1.20 MB |

The first pack, without those excludes, was 6.61 MB.

**A film of its own.** chaps.dev has no film of Flint Kart, so the game
ships one: `web/kart-race.mp4` (36 s, 5.2 MB) and `web/kart-poster.jpg`. A
`video` or `poster` in `games.toml` may now be a path in the game's repo,
not only a URL, and `build.py` copies it beside the bundle
(`games/kart/kart-race.mp4`). A game with a poster and no video gets the
poster as a still on the film door. A game can also give the gate its own
`controls` line, since "mouse to look" is Float's and a kart has no mouse.

**Persist on the web.** The menu remembers the chosen track with
`persist_set`. The player saved the store to `<project>/save/persist.toml`
with `std::fs`, which on wasm failed and warned once a second for the rest
of the session. On wasm the store is now a `user_files` entry named for
the input config's `game_id`, `flint:/config/flint/save_flint_kart.toml`
in `localStorage`, so every game on the one origin keeps its own. A
failed write marks the store clean instead of retrying every second.

**Racing it in Chrome.** A person can't be scripted, so the test gives one
a coach. A test-only copy of the game adds `coach_brain`, the game's own
`ai_driver.rhai` aimed at `player_kart` but writing to its own `ai_input`,
and a reporter that logs the coach's throttle, steering, brake, drift and
item once a frame. A CDP driver reads those lines and plays them the way a
person would. With **keys** it holds W and S, pulses A and D (sigma-delta,
so the share of time a key is down follows the analog steer) and presses
Shift and E. With a **pad** (`navigator.getGamepads` faked with a standard
mapping) it moves the left stick and pulls RT and LT, with LB to drift and
X for items. The menu is driven the same way: Enter or A twice. The kart
only ever sees the keyboard or the gamepad.

| Run (release, 1280x720, DPR 1) | Player | Mean frame | p99 | Late audio buffers |
|---|---|---|---|---|
| keys, headless Chrome 156 | 4th, 1:24.12 | 16.79 ms | 16.8 ms | 5 of 2,161 |
| pad, headed Chrome 156 | 2nd, 1:17.12 | 16.73 ms | 16.8 ms | 5 of 1,946 |
| pad, headless Chrome 156 | 3rd, 1:20.45 | 19.65 ms | 33.3 ms | |
| native, Vulkan, Fifo (a coach-driven copy) | 3rd, 1:20.41 | 17.62 / 19.21 ms (two runs) | | |

Every late buffer came while the track scene loaded. In the headless pad
run, `requestAnimationFrame` stopped for 13 s in three gaps of 3, 3 and
7 s while the audio clock kept mixing on time, so the main thread was
idle. That is headless Chrome not producing frames. The same race headed
had no gap after loading. Native vsync on this machine paces unevenly
(present-to-present p99 44 to 148 ms, with stalls to 1 to 2 s). Virtual
Desktop and Meta virtual monitors are attached, the Fifo case CLAUDE.md
describes. So the mean frame time in Chrome is **0.87 to 0.95x** native's,
not 1.5x.

**Where the time goes.** These were measured with a per-phase timer this
change first carried, which summed each phase's CPU time over the race and
counted fixed steps. #120's perf readout (`?perf=1`, `flint-player --perf`)
landed first and measures the same phases, so the timer was dropped in
favour of it; to repeat this table, read the readout's phase line over a
race. Mean ms per frame over the race, release builds, same machine
(native uncapped with `FLINT_VSYNC=0`):

| Phase | Native | Chrome, headed | Chrome, headless |
|---|---|---|---|
| scripts (`on_update`: 6 karts, 5 AI brains, the coach, race manager) | 3.15 | 2.41 | 3.21 |
| physics (rapier, ~1.06 fixed steps a frame) | 0.01 | 0.02 | 0.03 |
| ...per fixed step | 0.017 | 0.024 | 0.024 |
| script ui (`on_draw_ui`: the HUD) | 1.86 | 1.76 | 2.41 |
| audio/anim/fx | 0.48 | 0.58 | 0.85 |
| sync | 1.17 | 1.31 | 1.99 |
| render (encode and submit) | 2.49 | 1.80 | 2.90 |
| **CPU per frame** | **9.18** | **7.96** | **11.45** |

**rapier3d is not the hazard the issue feared.** FlintKart's kart physics
live in `kart_controller.rhai` (the karts ride the track spline), and the
scene declares no colliders, so rapier steps a near-empty world: about
0.02 ms a step on both targets. It is 1.4x slower in
the browser, which matters for a game that leans on rapier, and is noise
here. The AI racers are Rhai, and the scripts cost about the same in wasm
as natively. Chrome's `performance.now()` is coarsened, so one frame's
phases are noise. These are sums over 4,800 to 5,100 frames.

The cost the desktop doesn't pay is **sound on the main thread**. Six
karts' engine, tyre and wind loops take a mean 4.9 ms to mix per 46 ms
buffer, about 1.8 ms of every 16.7 ms frame, on top of the frame's own
work. In headless Chrome that leaves about 3.5 ms of headroom at 60 Hz. A
slower machine would drop frames or sound first. Since #136
that mix runs in an AudioWorklet, off the main thread (see Sound).

**Not run:** Safari, Firefox (#102's open performance problem applies),
and a person with a real pad. The pad here is `navigator.getGamepads`
faked with the standard mapping, which gilrs' web backend reads like a
real one. Flint Kart's own quirk, seen in the race: when a shield ends,
`kart_visuals.rhai` restores the player's kart to white (`racer_info`'s
default), not its red body.

## First light: Float (#102)

SET + DRIFT (chrischaps/Float) is the first whole game on the web: the
ocean pipeline, the sky and its day, weather and rain, the birds, the
whale, reality tears, music and sea, look and scoot.

**The engine catch-up.** Float's `engine/` subtree was byte-identical to
Flint `1595dfa` (2026-07-28), but its squash recorded a split commit
(`6ce46b9`) that Flint no longer has, so `git subtree pull` failed. Float's
`engine-catchup` branch drops the subtree and re-adds it at Flint `main`
with `--squash`, so later pulls work again. Two pieces of content broke
or had always been broken, and are fixed there:

- `time_of_day.day_length_ramp` is `type = "array"` with no `element`,
  which Flint now reads as strings (it warned on load). It says
  `element = "float"` now.
- `water_ambience.rhai` played `dunk_in_N`, `dunk_out_N` and `drip_N` by
  bare name. The cache holds `audio/<name>.ogg`, so the eye going under
  was silent on every platform. The web day run's console caught it.

Float's `bundle.toml` is committed there too.

**The page.** One click does what a browser allows only from a gesture.
`index.html`'s Begin gate shows the scene's `name` and `description` over
the running, blurred world. Its click calls `flint_player::web_begin()`,
which locks the pointer to the canvas there and then and asks the player
to `start_audio()` next frame (`player_app/web_page.rs`).

**Pointer lock.** A script's `set_cursor_captured(true)` is a wish on the
web. Each frame `sync_pointer_lock` reads `document.pointerLockElement`:

- while a script wants the cursor and the page holds a gesture's
  activation (`navigator.userActivation.isActive`), it asks for the lock,
  at most once a second, and catches the refusal so it never reaches the
  console;
- mouse motion turns the view only while the lock is held, so a pointer
  crossing the page before Begin turns nothing;
- when the browser lets go (Escape is the browser's, and winit never hears
  of it), the player releases the cursor as Escape does on a desktop. Float's
  click-to-recapture then asks again, and the page shows "click to look
  around" until it holds.

Escape with the cursor free no longer exits on the web: a page has
nowhere to exit to.

**Comparing at a fixed time.** `?frame_step=&hold_at=` stops game time at
an exact second (`PlayerApp::hold_at`). Float's title day runs 24 h in
60 s from 10:30, so 06:00 is game time 48.75 s:

```bash
flint-player scenes/float.scene.toml --schemas engine/schemas --schemas schemas \
  --width 1280 --height 720 --frame-step 0.0166666667 \
  --screenshot native.png --screenshot-at 48.75 --exit-after 49
# web: ?bundle=float.flintpack&width=1280&height=720&frame_step=0.0166666667&hold_at=48.75
```

Chrome 156's frame against the desktop's (Vulkan, RTX 4070), 1280x720:
mean absolute difference 1.1/255; the sky band matches to 0.01/255. The
2.9% of pixels more than 16/255 apart sit on the edges of cloud shadows
and halftone dots, a sub-pixel shift of the same pattern.

**A day in Chrome** (headless Chrome 156, `--enable-unsafe-webgpu`, DPR 1,
1280x720 canvas, release build, Begin clicked and the title dismissed, 14
minutes: days 1, 2 and 3 whole, into day 4): mean frame time **16.72 ms**
from the page's own `requestAnimationFrame` (50,557 frames). p99 was
16.8 ms through minute 12 and 33.3 ms in minutes 13 and 14, at night. No
console errors. 18,145 audio buffers, **7 late**, all after 12:50, when
the main thread went 84 to 128 ms between buffers. That this was night
turned out to be chance: night costs nothing (#120, [below](#the-perf-readout-120)).
Keyboard scoot, a gamepad's left stick (scoot) and right stick (look)
all moved the seat, with the pad faked through `navigator.getGamepads`.

**Pointer lock in Chrome** (headed: headless Chrome never grants the
lock): Begin locked the canvas; `exitPointerLock` showed the hint; a click
locked it again and hid the hint. The window must have focus.

**A day in Firefox 159** (headed, driven over WebDriver BiDi, DPR 1.5,
same canvas and steps, 14 minutes): it draws everything Chrome does, from
the same bundle, with no console errors. But it is slow, and that is the
open problem. Mean frame time **103.8 ms** (8,190 frames). p50 sits at
83.3 ms, five 60 Hz refreshes, and a stall of 1.2 to 2.9 s comes every few
seconds. The game clock clamps those stalls to 250 ms, so game time fell
behind wall time: day 3 began at 507 s, not 395 s. Sound breaks up: 9,842
of 18,442 buffers were late. The flat 83 ms cadence looks like
presentation, not work. Firefox doesn't show a WebGPU canvas the way
Chrome does. Profiling it is follow-up work, not part of this change.
(It wasn't presentation: [Firefox's cadence (#121)](#firefoxs-cadence-121)
found the loop and the skinned draws, and Firefox now holds 16.7 ms.)

**Not run:** Safari (no way to run it from Windows), and a person
listening on speakers and looking with a real mouse and pad.

## The perf readout (#120)

`?perf=1` puts the numbers in a corner, twice a second
(`player_app/perf.rs` keeps them, `player_app/web_perf.rs` draws them into
the page's `#perf` panel):

- **frame**: p50, p99 and max over the last 10 s, from a
  `requestAnimationFrame` loop of the page's own, timed by rAF's
  timestamps. Timing the player's callbacks instead showed jitter that no
  one sees (p99 23 ms where rAF said 16.8).
- **mean** (#1318): the window's span over its frames, which doesn't snap to
  refreshes, marked `GPU-bound` with its inputs when the page is unpaced
  (`fps=native`), the player's work is under half the frame and the frames
  miss the refresh (read from the same rAF intervals,
  `frame_rate::estimate_refresh`). Then it is the GPU's ms a frame, the
  number #568 counted submissions for: Float with Kuwahara at 3840x2160 in
  Chrome read p50 33.4 and mean 38.4 against timestamps of 38.2 to 39.1
  (`tools/web-perf/README.md`, "GPU-bound pages").
- **worst**: the longest gap between the player's frames, and how much of
  it was the player's own work. A long frame with little work in it is the
  browser's, not ours.
- canvas pixels and DPR, the adapter as the browser names it (wgpu's
  WebGPU backend fills only `AdapterInfo::name`, and wgpu 30 takes that from
  the browser's `GPUAdapterInfo.description`, which Chrome 157 and Firefox
  159 leave empty: #949 found the player's log line still says
  `GPU adapter:  (Other, BrowserWebGpu)` in both. So the page asks
  `navigator.gpu` itself), draw calls and triangles, late audio buffers and
  the mean time to mix one (`AudioEngine::buffer_stats`).
- **voices**: the sounds and spatial tracks kira holds, and how many of
  each it really mixes; the rest are paused because nobody can hear them
  (`AudioSystem::mix_counts`, #138). One-shots skipped out of earshot and
  stolen over the per-sound cap are counted beneath.
- **cpu ms**, mean and max per phase of the frame: input, scripts,
  physics, script ui, anim/fx, sync (procgen, renderer sync, late audio),
  render (draw lists, encoding, submission), hud, present.
- **scripts**: the four callbacks with the worst single frame, by file
  and callback (`hud.rhai:on_draw_ui`, #703), and the script system's own
  steps in brackets, less the callbacks they ran (`[hot reload]`,
  `[load]`); `ScriptSystem::set_timing` / `take_times`.
- **gpu ms** per pass from `timestamp-query` (ADR 0108), where the adapter
  has it. The post chain is now a scope per effect (`SSAO`, `Bloom`,
  `Volumetric`, `Kuwahara`), not one `Post-process`. Without timestamps the
  panel says so and the CPU phases are all it has. `?perf=cpu` leaves GPU
  timing off; on Chrome it made no difference to the frame times.
- **webgpu**: the calls the mean frame made into WebGPU, which on the web
  each cross from wasm into JS: submits, render passes, bind groups,
  `writeBuffer`s and the bytes they carried, and buffers made (#139). With
  `?perf` the page wraps `GPUQueue.submit`/`writeBuffer`,
  `GPUDevice.createBindGroup`/`createBuffer` and
  `GPUCommandEncoder.beginRenderPass` before the wasm loads and keeps
  running totals in `window.flintGpuCalls`; each readout divides what moved
  by the frames since the last.

**Copy line** puts the whole readout on one line for an issue. The panel
lies over the canvas's top right, where a game puts its menu button, so
Copy is the only part of it that takes a pointer (#660): every other click
and touch goes through to the game. On a small screen the readout is cut at
36 % of the height rather than scrolled, since a scroller would take the
game's touches; Copy still takes all of it.

```
flint perf · float · t=34s | Chrome 156 · nvidia lovelace | 1280x720 DPR 1 | frame p50 16.7 p99 16.8 max 16.8 ms (600 frames/10s) | cpu 9.07 ms: … | gpu 2.71 ms: Shadows 1.40, Scene 0.29, SSAO 0.69, Bloom 0.30, … | 71 draws 50.4K tris | audio 0/948 late
```

`flint-player --perf` prints the same line every 10 s, so a desktop can
be set beside a browser.

### What night costs: nothing

All in headless Chrome 156 on the RTX 4070 laptop, DPR 1, 1280x720 canvas,
release build, the bundle play.chaps.dev serves (Float `c06e1c9`).

**Held at one moment.** `?frame_step=&hold_at=` stops Float's title day at
noon (3.75 s) or midnight (33.75 s), stars and all. 60 s each, alternated:

| | rAF p99 | CPU ms/frame | GPU ms/frame | Shadows | Scene | SSAO | Bloom |
|---|---|---|---|---|---|---|---|
| noon (two runs) | 16.8 | 9.0 to 9.6 | 2.6 to 3.6 | 1.1 to 1.8 | 0.2 to 0.4 | 0.7 to 1.3 | 0.2 to 0.5 |
| midnight (two runs) | 16.8 | 8.8 to 9.6 | 2.4 to 3.2 | 1.1 to 1.6 | 0.2 to 0.6 | 0.5 to 1.2 | 0.2 to 0.5 |
| noon, `perf=cpu` | 16.8 | 8.9 to 10.0 | off | | | | |
| midnight, `perf=cpu` | 16.8 | 8.7 to 9.1 | off | | | | |

The stars, the night sky and the night sea cost nothing measurable, on
the CPU or the GPU.

**Fifteen minutes from the title** (into day 3's night), a perf line
every 10 s: the player's work never moved. CPU 9.6 to 11.3 ms a frame,
GPU 2.3 to 4.9 ms, sound 0 late of 19,656 buffers, the main thread never
more than 80 ms between audio buffers. But from 250 s to 670 s the frames
came unevenly: rAF p50 33 ms in some windows, p99 up to 133 ms, single
gaps of 780 to 987 ms. Those windows were day as often as night (the sky
was at full daylight at 240, 300, 540 and 600 s), and the darkest stretch,
780 to 900 s, ran at p99 16.8 ms. The worst frames held 9 to 18 ms of the
player's work against 250 to 987 ms of wall time, and audio kept being
fed through them, so the main thread wasn't blocked: the browser held
frames back. Nothing in the player's phases or passes explains them; this
laptop was shared with other work while it ran, and #102's 33 ms minutes
falling at night were the same thing.

**Where the web's CPU goes** (not night, but the largest number on the
panel): of ~9.5 ms a frame, **sync** is ~5.9 ms (renderer sync with the
world, procgen, post overrides), render ~2.0 and scripts ~1.4. On the
desktop sync is ~1.8 ms of ~5.3. It is the first place to look when a
phone or a slow laptop falls behind (#121, #122). #121 found it: the
skinned draws were rebuilt every frame, and sync is now ~0.3 ms.

**On the desktop** (`--perf`, Vulkan): the scripts phase spiked to 30 to
80 ms every few seconds, once 1.5 s, and the readout named `[hot reload]`,
the check of each script's modified time every frame. Windows file stats
stall now and then. The web has no disk to check, so it never pays it.

## A cheaper mix (#138)

On the Pixel 8 Pro, kira mixed Float for 15 to 17 ms of every 46 ms
buffer, on the main thread. `?perf=1` now counts what it mixes: a
`voices` line with the sounds and spatial tracks kira holds, how many it
really mixes, and the one-shots it skipped or stole; the `audio` line
gains the mean time to mix one buffer.

**Where the time goes.** `packages/audio/crates/flint-audio/examples/mix_bench.rs` builds Float's mixer on
kira's mock backend and times one 2048-frame buffer natively. Pausing the
six loops Float keeps at volume 0 (four songs, rain, storm) saved only
7%: a paused-or-not plain voice costs about 0.013 ms. A kira **spatial
track** costs about 0.18 ms, 14 times as much, because it works out the
falloff and each ear's share for every sample, with a `powf` and a
quaternion per frame. Float's five wash and foam loops were 80% of its mix.

**What changed** (all in `flint-audio`):

- Placed sounds are plain voices, panned. `pan.rs` works out the gains
  kira's spatial track would (its `-60·r^rolloff` dB falloff, each ear's
  `0.25 + 0.75·(cos + 1)/2` with the ears turned π/8 forward) once a frame,
  and hands them to the voice as a volume and a constant-power pan
  (`AudioSync::pan_sources`, `AudioEngine::pan_oneshots`), tweened over a
  frame. A test renders both through kira and matches them to 1e-4 at five
  places around the listener. A stereo file keeps its stereo instead of
  being folded to mono; Float's are all mono.
- Loops nobody can hear are paused, and resumed with a 100 ms fade where
  they stopped: any loop at volume 0, and a placed loop past 1.1x its
  `max_distance` (back inside 1.05x) (`AudioSync::cull_inaudible`).
- A placed one-shot out of earshot isn't started, and a fifth one of the
  same sound fades out its oldest over 50 ms (`MAX_ONESHOTS_PER_SOUND`).
- `?mix=old` brings the old mix back, to compare by ear or by number.
- In the browser's worklet (#136) it is the same mix: a panned voice is a
  `Play` with a pan, steered by `VoicePanning`, and a culled loop gets
  `VoicePause` / `VoiceResume`. The worklet says nothing back, so a panned
  one-shot's end is worked out from its length, and the voice count is what
  the engine holds.

**Natively** (median of 9 runs of 300 buffers, interleaved, RTX 4070
laptop, Float's loops on a calm day):

| | ms per buffer | loops mixed |
|---|---|---|
| old | 1.13 to 1.21 | 13 of 13 |
| lean | 0.29 to 0.31 (73 to 76% less) | 7 of 13 |
| lean, the sea still (wash at 0) | 0.11 to 0.14 (88 to 91% less) | 2 of 13 |

**On the phone** the readout showed 4 to 11 voices and 5 to 9 spatial
tracks over Float's first two and a half minutes (old mix). The phone
A/B of the lean mix against `?mix=old` is still to run: four sessions
were profiling the phone at once, and they now share it through
`C:/Users/chris/dev/.pixel-lock`.

## Render scale (#122)

The surface is the canvas's CSS size times `devicePixelRatio`, so a DPR 2
laptop pays four times DPR 1's pixels in every full-screen pass. Now the
3D scene can be drawn below the surface's size and the HUD at full DPR:

- `SceneRenderer::set_render_scale(device, s)` sizes the HDR chain (HDR
  buffer, bloom mips, SSAO, volumetric, Kuwahara, MSAA targets, the ocean
  grab) at `s` of the surface on each side, `0.25..=1`. The composite
  already samples the HDR buffer by UV, so drawing it into the full-size
  surface is the upscale (bilinear).
- Below 1 the scene draws against a depth buffer of its own size
  (`render_scale.rs`, `ScaledDepth`), and a fullscreen pass copies it,
  nearest texel, into the caller's surface-sized depth view after the
  composite (`depth_upscale.wgsl`). World lines, world text and the
  viewer's overlays keep testing against the scene there, unchanged.
- At scale 1 none of it exists and the frame is drawn as before. Desktop
  captures of `showcase_tavern` and `shoreline` (1600x900, fixed step,
  held at 3 s) match main's pixel for pixel.

**The policy** is the player's (`player_app/render_scale.rs`): a ceiling,
which is the fixed scale capped further by pixel ratio, and an optional
dynamic step under it. A page caps at DPR 1.5 (`WEB_DPR_CAP`), so DPR 2
draws at 0.75 a side, 56% of the pixels, and DPR 3 at 0.5. `?scale=<f>`
(or `--render-scale`) draws at that scale whatever the DPR; `?scale=1` is
native. `auto` keeps the cap and steps down by eighths of it, to half,
after two 2 s windows whose median frame is over 1.2x the refresh period
(or 60 Hz's, whichever is longer), so a 30 Hz display isn't over budget.
It tries a step back up after 10 s calm; if that step is over budget in
its first two windows it comes back down at once, and the next try waits
twice as long, up to 160 s, so a scene on the edge doesn't pump. Stalls
over 250 ms are ignored, and `frame_step` turns it off. The desktop
default is scale 1 with no cap.

The perf readout says `scene 1440x810 px, scale 0.75 (56% of the pixels)`
under the canvas line, and F2's stats show `1600x900, scene 800x450`.

**Measured** (Chrome 156 over CDP, DPR 2 emulated, RTX 4070 laptop,
release build, Float held at 06:00 with `?frame_step=&hold_at=48.75`):

| | scene | GPU ms/frame | Shadows | Scene | SSAO | Bloom | Composite |
|---|---|---|---|---|---|---|---|
| `?scale=1` | 1920x1080 | 3.32 | 1.42 | 0.50 | 1.16 | 0.19 | 0.04 |
| default (cap 1.5) | 1440x810 | 2.80 | 1.23 | 0.33 | 0.95 | 0.16 | 0.11 |

On this GPU the frame was never short of time (rAF p50 16.7 ms either
way), and the shadow cascades don't depend on the surface, so the saving
is small here. It grows with fill rate: on the desktop tavern
(1600x900, Kuwahara + SSAO), GPU time went 6.39 → 4.18 → 2.42 ms at
scales 1, 0.75 and 0.5, SSAO alone 2.56 → 0.46 ms at half. Composite
costs a little more upscaling than copying one to one. The depth copy
isn't a timed scope of its own.

The capped frame against native, both at DPR 2: mean absolute difference
0.86/255, 0.94% of pixels more than 16/255 apart (less than #102's browser
against desktop). The HUD's text ("SET + DRIFT", "PRESS ANY KEY") is the
same pixels give or take the scene showing through behind it. Float's
halftone dots are a world-space grid, so they stay where they are; their
antialiased edges are a scene pixel wide, so they're a little softer.

## Stylize passes (#270)

The ASCII style (#265, per entity since #266, temporal since #277) adds
two things to a frame: the entity style mask (`Style mask`, a redraw of
the styled entities' ids after the scene pass) and the glyph style itself
(`ASCII`, a cell pass and a glyph pass at the display stage). Measured on
`flint-examples/ascii_entities.scene.toml` (six styled props, meadow, SSAO, bloom),
RTX 4070 laptop, release build, 1920x1080 output, `flint render
--gpu-time 240`, best of five processes since other jobs shared the GPU:

| | Style mask | ASCII | together |
|---|---|---|---|
| per entity, Vulkan | 0.023 | 0.047 | 0.070 ms |
| per entity, DX12 | 0.013 | 0.044 | 0.057 ms |
| full screen over the same props, Vulkan | 0.023 | 0.063 | 0.086 ms |
| full screen over the same props, DX12 | 0.013 | 0.061 | 0.074 ms |
| full screen, no styled entities (no mask), Vulkan / DX12 | | 0.044 / 0.042 | |
| per entity at `--render-scale 0.75`, Vulkan / DX12 | 0.020 / 0.012 | 0.048 / 0.043 | |
| per entity at `--render-scale 0.5`, Vulkan / DX12 | 0.018 / 0.012 | 0.047 / 0.043 | |
| full screen at `--pixels-per-point 2` (16 px cells) | | 0.043 / 0.040 | |

Re-measured for #337 after edges (#267) and tone normalisation (#289)
were on by default and in the demo. Same machine, Vulkan, `--style
ascii:scope=screen`, best of 3 alternated with main:

| | main (b9aabc3) | #337 |
|---|---|---|
| edges on (default), no styled entities | 0.39--0.43 | 0.43 ms |
| edges on, over the demo's props | 0.518 | 0.447 ms |
| `--style ascii:edges=0`, no styled entities | 0.049 | 0.048 ms |
| `--style ascii:edges=0`, over the props (barrel normalised) | 0.150 | 0.094 ms |
| `--style ascii:edges=0`, over the props, no `normalize` | 0.075 | 0.074 ms |

Most of the gap was the statistics: one fragment a lattice row walked
320 samples, 180 threads in all, latency-bound. Summed in runs of 20,
then rows, then each slot, they cost 0.02 ms (half of it the three
passes' fixed cost) instead of 0.075. Edges-off still runs about 2x the
plain case: the mask read on every pixel (~0.008 ms) and the styled
props' own pixels (~0.018 ms for 3% of the frame). That's in the
follow-up, #507.
Re-checked after merging main at 980676a (#351): edges off over the
props 0.193 ms on main against 0.102 ms, pixels identical; the edges-on
pair was inside the shared GPU's noise that day (0.41--0.48 ms both).

That is under 0.1 ms of a 16.7 ms frame: SSAO (0.9 ms) costs ten times
as much. The browser, Chrome 156 over CDP on the same machine, read from
`?perf=1` with the canvas fixed at 1920x1080 device pixels, the bundle
of that scene and two variants (`ascii_none`, `ascii_full`):

| page | scene | Style mask | ASCII | bind groups a frame | passes |
|---|---|---|---|---|---|
| DPR 1, no style | 1920x1080 | | | 2 | 17 |
| DPR 1, per entity | 1920x1080 | 0.02--0.03 | 0.09--0.12 | 3 | 20 |
| DPR 1, full screen | 1920x1080 | 0.02--0.03 | 0.12--0.20 | 3 | 20 |
| DPR 2 (cap 1.5), no style | 1440x810 | | | 0 | 18 |
| DPR 2, per entity | 1440x810 | 0.02--0.03 | 0.08--0.10 | 0 | 21 |
| DPR 2, full screen | 1440x810 | 0.02 | 0.11--0.16 | 0 | 21 |

The browser's ASCII is about twice the desktop's, still a tenth of a
millisecond. Every page held 16.7 ms rAF frames. One DPR 2 full-screen
window read `Style mask` 0.54--0.76 ms (and Bloom, SSAO up with it) and
didn't come back on a second load (0.02 ms); it was the GPU's clock or
another job, not the mask. The style adds three render passes (mask,
cell, glyph) and two `writeBuffer`s a frame, and at scale 1 one bind
group a frame: the mask's draw group over the caller's depth view, which
wgpu 23 can't key (the same reason the base chain makes two there). Under
a render scale the chain owns its depth and all of them are kept. Since
#379 the player passed its depth view with an id (a fresh
`new_depth_id()` whenever the context made the texture again) and those
groups were kept at scale 1 too (measured below the tables, "Bind groups
over the caller's depth"). Since #960 (wgpu 30) the renderer keys them on
the view itself, which compares by identity, so every host's depth view is
kept, a bare `&TextureView` included, and the id is gone.

**Re-read with `tools/web-perf/run.mjs` (#381, 2026-11-12).** The table
above is now one command over a `flint export web` folder of the same three
scenes (`tools/web-perf/README.md`), Chrome 157, same machine, three runs of
two 10 s windows each:

| page | scene | Style mask | ASCII | bind groups a frame | passes |
|---|---|---|---|---|---|
| DPR 1, no style | 1920x1080 | | | 0 | 17 |
| DPR 1, per entity | 1920x1080 | 0.03--0.04 | 0.34--0.60 | 0 | 26 |
| DPR 1, full screen | 1920x1080 | 0.02--0.19 | 0.52--1.17 | 0 | 26 |
| DPR 2 (cap 1.5), no style | 1440x810 | | | 0 | 18 |
| DPR 2, per entity | 1440x810 | 0.02--0.04 | 0.28--1.00 | 0 | 27 |
| DPR 2, full screen | 1440x810 | 0.02--0.69 | 0.49--1.23 | 0 | 27 |

The last run had #380's note in the readout, and every page said `under
vsync at idle clocks` (17--27% busy). A page always presents on the
browser's frame, and it has no `FLINT_VSYNC=0`, so the browser's pass times
read high; #270's did too. Compare a pass with a control page in the same
run (here `ascii_none`), not with the desktop's figures.

The scene sizes and the no-style pages' passes match. What moved is the
style itself: it adds nine passes a frame where it added three, since edges
(#267) and tone normalisation (#289) came on by default after #270 (the
desktop's own 0.43 ms with edges, above), and #379's kept bind groups make
it 0 a frame at scale 1 too. The runs disagree by up to 2x on the ASCII pass, with no-style
pages steady, so the GPU was shared; take the minimum of several runs. The
driver asks for the DPR with `--force-device-scale-factor`, one Chrome per
DPR: CDP's `Emulation.setDeviceMetricsOverride` changes `devicePixelRatio`,
but the canvas kept the display's 1.5 (2880x1620 at "DPR 1"), since winit
sizes it from a ResizeObserver's device-pixel box. `?begin=auto` lifts the
gate, so the screenshots need no hiding.

**Bind groups over the caller's depth (#565, 2026-11-18).** #379's reading in
the browser, at render scale 1 (`&scale=1`, scene 1920x1080 on a 1920x1080
canvas at DPR 1). The player was main's Play site build at 7f835647; the
ASCII bundle is `tools/phone-perf/ascii_variants.py`'s three scenes, and
Float's is the one that site serves (Float@8595f72e). The readout rounds a
frame's count to one decimal, so `run.mjs` now also keeps the page's running
totals (`window.flintGpuCalls`) at each read and prints the difference
between the first read and the last (`between` in the page's JSON). Three
reads, 20 s apart end to end, Chrome 157:

| page | frames between reads | `createBindGroup` | `createBuffer` | passes a frame |
|---|---|---|---|---|
| `ascii_none` | 1201 | 0 | 0 | 17 |
| `ascii_entities` | 1201 | 0 | 0 | 30 |
| `ascii_full` | 1201 | 0 | 0 | 30 |
| Float, `scenes/float.scene.toml` | 1202 | 0 | 0 | 16--19 |

None at all, where #270's table above read 3 a frame on the styled pages and
2 on the plain one. Every group a page makes is made in its first 25 s
(the totals at the first read: 103 on `ascii_entities`, 563 on Float), and
none after. The styled pages draw 30 passes a frame here, against #381's 26:
the style's passes have changed since, which this reading doesn't look into.

**Cells are output pixels.** ASCII runs at the display stage, after the
upscale, so a render scale or the web's DPR cap changes only the scene
under the glyphs, never the grid: 8 pt cells are 16 device pixels at DPR
2 whether the scene draws at 1, 0.75 or 0.5. Its cost follows the output
size, not the scene's (0.047 ms at every scale above), and the mask, at
the scene's size, gets cheaper with it. A scale step under `auto` used
to rebuild every style target and drop ASCII's per-cell history with
them, a frame of shimmer each step; now `resize_postprocess` keeps the
style targets when only the scale moved (the surface is the same size,
so the display-stage ones are too), and HDR-stage ones are remade at the
new size on next use (`a_render_scale_step_keeps_the_style_targets`).

**Per-entity styles draw only near their entities (#385).** Since edges
(#267) became the default, a per-entity ASCII's cost was its edge pass
over every pixel, styled or not. Its passes, and pencil's, are now
scissored to the styled entities' projected bounds (book: Stylize Passes,
"Drawn only where the entities are"), with the frame byte-identical.
Desktop, 1920x1080, RTX 4070 laptop, best of five alternating runs:

| scene | style | before | after |
|---|---|---|---|
| `stylize_props` (barrel, Y Bot in ASCII; cask, crate in pencil) | ASCII | 0.419 | 0.223 ms |
| | Pencil | 0.072 | 0.048 ms |
| `ascii_entities` (six props) | ASCII | 0.450 | 0.166 ms |
| `stylize_props --style ascii` (whole frame, control) | ASCII | 0.484 | 0.440 ms |

The control isn't scissored and moved within this machine's run-to-run
spread. The saving scales with the share of the screen the props leave
untouched, which is what a phone pays for.

**In the browser (#538).** Measured with `tools/web-perf/run.mjs` on a
`flint export web` folder of #270's ASCII variants plus
`flint-examples/watercolor.scene.toml` (watercolor is scissored since #538 too),
each page twice: as written, and with the page's `?scissor=0`, which draws
the full passes as `FLINT_STYLE_SCISSOR=0` does natively. Chrome 157, RTX
4070 laptop, 1920x1080 device pixels, two 10 s windows a page, three runs
(two at DPR 1, one at DPR 2) on 2026-11-17, the player built from the
#538 branch:

| page | canvas / scene | pass | scissored | `scissor=0` |
|---|---|---|---|---|
| DPR 1, `ascii_entities` | 1920x1080 / 1920x1080 | ASCII | 0.83--0.89 | 1.52--1.60 ms |
| | | Style edges | 0.24--0.26 | 0.50--0.54 ms |
| DPR 1, `watercolor` | 1920x1080 / 1920x1080 | Watercolor | 0.61--0.67 | 1.07--1.22 ms |
| DPR 2 (cap 1.5), `ascii_entities` | 1920x1080 / 1440x810 | ASCII | 1.34 | 1.56--1.61 ms |
| | | Style edges | 0.26 | 0.36--0.37 ms |
| DPR 2, `watercolor` | 1920x1080 / 1440x810 | Watercolor | 0.76--0.79 | 1.44--1.53 ms |

Every page said `under vsync at idle clocks` (39--46% busy), so the
times read about four times the desktop's (`flint render --gpu-time`:
watercolor 0.110 against 0.236 ms, ASCII 0.17 against 0.45). Compare the
two columns, taken minutes apart in one Chrome, rather than either with
the desktop. One more read is left out of the table: the first DPR 1
`watercolor+scissor=0` window caught the GPU at 12% busy and read every
pass lower (Watercolor 0.29, SSAO 1.00, against 3.3 on its next window).
The control page (`ascii_none`) and the passes nothing scissors (Style
mask 0.13--0.16, Bloom, Composite) are the same in both columns.

- **The browser saves what the desktop does, in proportion.** ASCII at
  DPR 1 is 45% cheaper scissored (desktop 63%), watercolor 45% (desktop
  53%), and the shared edge pass, which reads only inside the per-entity
  readers' rect (#743), half.
- **DPR 2 saves less on ASCII**: its glyph rect is grown by two of the
  largest cell, and 8 pt cells are 16 device pixels there, so the rect
  holds more of the frame around the six props (15% off). Watercolor's
  reach is a few points, and it still halves.
- **The scissor adds a render pass on ASCII** (30 passes a frame against
  29) and no bind group or buffer write; watercolor's count is the same
  (22).

The phone (#378's Pixel) is still unmeasured: it needs the pixel lock and
Chris's phone. Mali's timestamps read 0.00 after `Scene` there, so it is a
frame-time comparison, unpaced (`?fps=native`), against `?scissor=0`.

**DX12.** The ASCII and mask passes read every texture with
`textureLoad` and bind no sampler of their own (the chain's one linear
sampler is in the input group bound once a pass), so they add nothing to
the 2048-slot sampler heap. `flint-player` on `WGPU_BACKEND=dx12` played
the per-entity scene 23 s at 1080p, and the full-screen one under
`--render-scale auto`, with no errors. Under Fifo the player's GPU
timings read 2--4x high (ASCII 0.29--0.37 ms, SSAO 4.4 ms) because the
GPU clocks down at 60 fps; `FLINT_VSYNC=0` gave ASCII 0.06--0.07 ms and
the mask 0.01 ms. Compare passes with vsync off, or with `flint render
--gpu-time`.

### On a phone (#378)

**ASCII halves the phone's frame rate.** Pixel 8 Pro (Tensor G3,
Mali-G715, Chrome 157), DPR 2.25, a 1008x2005--2257 canvas with the
scene at the web's 0.67 cap (672x1496), the same bundle and variants as
above plus each with `edges = 1` (#267), played through `adb reverse`
under the pixel lock. `?perf=1&fps=native`, so frames aren't paced and
show what each costs; read 25--30 s after Begin, three 10 s windows a
scene, the five scenes there and back (2026-11-08, `tools/phone-perf/`):

| scene | p50 | p90 | frames / 10 s | passes |
|---|---|---|---|---|
| no style | 8.4 ms | 16.8 | 641--653 | 18 |
| per entity | 25.0 | 67--117 | 249--299 | 26 |
| full screen | 25.0--33.2 | 67--117 | 248--295 | 26 |
| per entity, edges | 24.9--33.3 | 100--125 | 224--291 | 26 |
| full screen, edges | 25.0 | 67--125 | 233--308 | 26 |
| no style, at the end of the run (thermal status 1, skin 43 °C) | 16.6 | 17--33 | 542--611 | 18 |

A second run bisected it on the no-style scene with `?style=`
(thermal status 1, skin 39--43 °C, so 60 Hz is its ceiling):

| added | p50 | p90 | frames / 10 s |
|---|---|---|---|
| nothing | 16.6 ms | 17--25 | 580--632 |
| `invert` | 16.7 | 16.7 | 599 |
| `palette` | 16.7 | 16.8 | 579--597 |
| `ascii`, full screen, no styled entities (no mask) | 25.0 | 100 | 289--299 |
| `ascii:cell=16` | 16.7--25.0 | 108 | 293 |

- **It is ASCII's own passes**, not the mask (it costs the same with
  nothing styled) and not the display stage (invert and palette hold
  60). Four times the cell area barely helps, so it doesn't follow the
  cell count, and a p90 near 100 ms says about one frame in ten stalls
  rather than every frame paying the same. Edges seemed to add little on
  top, but every row had them: `edges` defaults to 1 (#568, below).
- **The CPU isn't it:** 2.3 ms a frame without, 3.6--5.7 with. No bind
  groups a frame at the 0.67 cap, as on the desktop under a scale.
- **The pass timings can't say which.** Chrome exposes
  `timestamp-query` on the phone, but Mali reads 0.00 for every pass
  after `Scene` (SSAO, Bloom, Composite and ASCII alike), so `?perf=1`'s
  GPU list is only good for Grass, Shadows (0.7--2.3 ms) and Scene
  (0.6--0.8 ms) here. Compare frame times against a control, unpaced.
- Paced (the phone's default `fps=auto`), the per-entity scene holds 30
  fps, one refresh in four at 120 Hz, with p99 117 ms.

### The pass: the shared edges (#568)

**Three quarters of ASCII's cost on the phone is the shared edge pass**,
`edges.wgsl`'s `fs_main` (#743), which ASCII draws while `edges > 0`.
`edges` defaults to 1, so every ASCII row above had it: the "edges" rows
only set it again (`ascii_variants.py` writes `edges = 1.0`, the
default), which is why edges seemed to "add little on top". The
suspects above (the cell history, the glyph pass) are about 1 ms
together.

**How it was found.** A frame time snaps to whole refreshes, so a pass
that costs 2 ms reads as nothing or as half the frame rate depending on
where the frame sat. With the scene at `?scale=1` every page here is
GPU-bound (the no-style control is about 29 ms), unpaced
(`fps=native`), and 10 000 / frames in 10 s is the GPU's milliseconds a
frame. `tools/phone-perf/submits.mjs` counts the player's submissions in
the page; each round plays every page once, five or six rounds
alternated. To cut one pass, a copy of the site serves main's wasm with
that shader's WGSL swapped for text of the same length that returns
early behind a runtime test, so the pipeline and its registers stay and
the work goes. Pixel 8 Pro, Chrome 157, canvas 1008x2005, main at
6194270 (the Play site's build), the no-style ASCII scene,
2026-11-18, thermal status 1--2 and skin 39--43 °C throughout (on USB,
not charging):

| page, `?scale=1` | ms a frame (median of 5) | over that round's control |
|---|---|---|
| no style | 30.3 | |
| `?style=ascii` | 34.9 | +4.3 |
| the same, `edges.wgsl`'s full path skipped (its 25 loads and flat test kept) | 33.2 | +2.8 |
| the same, `edges.wgsl` returning at once | 31.5 | +1.1 |

An earlier run (two rounds) put `?style=ascii:edges=0` at +1.0,
`invert` at +0.4 and `palette` at +1--3 over the control. Stubbing the
edge cell pass, or the thin and corner passes, saved nothing beyond the
noise (three rounds).

- **The pass is about 3.1 ms at `scale=1`**, where the depth is the
  canvas's 2.0 M pixels. At the web's 0.67 cap it draws half as many,
  so about 1.5 ms. The rest of ASCII (cells, glyphs, the edge cell,
  thin and corner passes, the history copies) is about 1 ms. Pencil
  reads the same pass with its creases; contour reads `fs_steps`, which
  wasn't measured here.
- **Half of it is the 25 loads and the flat test every pixel makes**
  (1.6 ms), and half the full path (1.5 ms), which only 11% of the
  pixels take in this scene: the grass band, the figure and the props'
  outlines. (Counted on the desktop: the same scene at 1008x2005 through
  `edges_view`, with a copy of `edges.wgsl` that marks each patch that
  isn't flat.) On the RTX 4070 the whole pass is 0.09 ms at 1080p.

**Two fixes that didn't work**, each against main in the same run:

| change to `edges.wgsl` | ASCII over control | pixels |
|---|---|---|
| main | +3.78 ms (median of 6) | |
| nine `textureGather`s for the 25 loads (four for `fs_steps`' nine) | +3.65 (median of 6) | all 123 stylize goldens byte-identical |
| no `pos` or `rel` arrays: each position and distance recomputed from the depths | about 2 ms slower than main (3 rounds) | 19 goldens drift, inside tolerance (8 glyph pixels in ASCII's, 1--3 levels in pencil's) |
| that, and no depth array (each depth read again) | about 12 ms slower (3 rounds) | |

So the pass isn't bound by texture fetches (the gathers cut them 2.8x
and saved nothing), and recomputing what the arrays hold costs more than
the registers it frees. On the desktop the gathers cost 5 µs (the pass's
minimum 0.087 to 0.092 ms), so they were left out.

**What it costs, and the lever today.** On a phone whose scene is near
the 60 Hz budget, the edge pass's 1.5 ms at the 0.67 cap is what pushes
ASCII's frame past a refresh: a frame that misses one waits for the
next, so 60 becomes 40 or 30. In a round at the web's defaults
(`?perf=1&fps=native`, thermal 1) the no-style control drew 557--633
frames in 10 s, `invert` 449--450, `ascii` 363--420 and
`ascii:edges=0` 409--542. That day `invert` fell short of the control as
well, unlike #378's run, so the phone's ceiling was the scene, not the
style. Without edges ASCII drew as many frames as `invert`; with them
7--19% fewer (2--5 ms a frame, inside one 120 Hz refresh of it but not
of the control). `edges = 0` in a scene's
`[post_process.styles.ascii]` (or `?style=ascii:edges=0`) is the lever,
at the price of the line glyphs. A cheaper edge detector for phones
(half resolution, the steps alone, or the flat test as its own small
pass in front of the heavy one) is the follow-up.

**Without the wasm patch (#1317).** The page now takes
`?skip_pass=Style%20edges`, which leaves out the shared edge pass's
work. Its readers still get the edge target, empty from the first frame,
as the "returning at once" stub above left it. It also takes
`?repeat_pass=<label>:<N>`, which draws a part N times. Both are keyed by
the GPU rows' labels, so a site copy with a patched shader is needed only
to cut part of a pass, as the "full path skipped" row did. The book's
Profiling guide, "Costing a part without timestamps", says how. Checked
in desktop Chrome 157 (RTX 4070, `tools/web-perf/run.mjs`, the ASCII
edges fixture, 1920x1080, 2026-11-20) on the branch's Play-site build:
the page recorded 27 render passes a frame, 26 with the skip (and no
`Style edges` row), and 30 with `repeat_pass=Style%20edges:4`. The edge
lines left the picture. The Pixel's figure is still to be taken.

## Touch (#132)

A phone gets past Begin, and its fingers arrive as the engine's touches.

**What winit gives.** winit 0.30's web backend turns every pointer event
whose `pointerType` is `"touch"` into `WindowEvent::Touch`, never into a
mouse event (`platform_impl/web/web_sys/pointer.rs`). `id` is the
`pointerId`, so each finger keeps its own. `location` is the event's CSS
offset times `devicePixelRatio`. It also `preventDefault`s `touchstart`
on the canvas. `handle_touch` (`player_app/events.rs`) was already the
consumer, and the first real touch turns off mouse-as-touch emulation.

**The coordinate catch.** winit sizes the canvas from its
`devicePixelContentBoxSize`, but it scales touches by `devicePixelRatio`.
On a phone the two agree. Under Chrome's device emulation they don't: on
this 150% desktop, an emulated DPR 3 page gets a 1.5x canvas (618x1373
for 412x915 CSS), and fingers landed at twice their place, a tap at the
middle reading (0.97 1.09). `PlayerApp::touch_to_surface` (`web_page.rs`)
measures canvas pixels per winit pixel at each resize and puts every
finger in the canvas's own pixels, the ones `InputState` divides by. The
same artifact touches #122's table above: its "DPR 2 emulated" canvas
was 1920x1080, 1.5 of the 1280x720 page, not 2.

**The page** (`index.html`):
- `touch-action: none`, `overscroll-behavior: none` and no selection or
  callout on `html`/`body` while a game plays. The doorway's list and film
  keep scrolling.
- `viewport-fit=cover` with safe-area insets on the gate, the mark, the
  relook line and the perf panel. The canvas is `100dvh`, so it follows a
  phone's address bar.
- Safari's `gesturestart` is cancelled, since `touch-action` doesn't stop
  its pinch.
- On a `(pointer: coarse)` page, the gate's line is the game's `touch`
  entry in `games.toml`, or "sound on · a paired pad plays it all · touch
  controls are coming". The Begin tap also asks for fullscreen, through
  the gate's full screen switch, which starts on there
  ([Full screen](#full-screen-135)); `?fullscreen=0` starts it off.
  Android's Chrome grants it, and an iPhone has no element fullscreen.
- Below 600 px wide (or 500 px tall), `?perf=1`'s panel is 9 px type and
  36dvh tall, scrolled with a finger. At full size it covered Begin.

**Pointer lock.** `web_page::touch_first()` is `(pointer: coarse)`, asked
once. On such a page, Begin asks for no lock, and neither does
`sync_pointer_lock` while the last input came from a finger. A laptop
with a touchscreen has a fine main pointer, so it keeps mouse look.

**No Pointer Lock API (Float#3).** iOS WebKit, which is Safari and also Chrome
on an iPad or iPhone, has neither `requestPointerLock` nor
`exitPointerLock`. On the web, the player never lets winit touch the lock.
`web_page::request_lock` and `web_page::exit_lock` look the function up
first and skip it when it is missing. This matters because winit 0.30's
`set_cursor_grab(None)` calls `document.exitPointerLock()` without
checking. The first finger brings up the on-screen controls, and they
release the cursor (`touch_overlay.rs`). On an iPad that release threw
`TypeError: exitPointerLock is not a function` through the event loop, and
the game stopped: frozen on its last frame, with the page around it still
answering. Chrome and Android have the API, so no Pixel or desktop run saw
it. The wasm clippy check now denies `winit::window::Window::set_cursor_grab`
(`scripts/wasm-clippy/wasm-only.toml`). `tools/web-touch/ipad.mjs` replays the
iPad in desktop Chrome over CDP: touch emulation, a 1180x820 DPR 2 viewport,
an iPadOS Chrome user agent, and optionally WebKit's missing APIs deleted
(`coalesced`, `dpbox`, `lock`). It taps, drags and calls the game FROZEN or
LIVE from screenshots that should never repeat. Results:

| Float on an emulated iPad, `lock` gap | the exception | frames after the tap |
|---|---|---|
| play.chaps.dev (Flint 335e75c) | at the title tap | byte-identical: FROZEN |
| this fix | none | change; the drag turns the view: LIVE |
| this fix, no gaps (Chrome's own API) | none | LIVE |

Still unverified on a real iPad.

**Seeing it.** `?perf=1` adds `touch  3 down (0.24 0.25) (0.83 0.49)
(0.53 0.86)` and `most 3 at once, 7 in all` once a finger has touched,
and the copied line ends `touch most 3 of 7`.

**Verified** (Chrome 156 over CDP with touch emulation, Float's bundle,
release build; `Input.dispatchTouchEvent` fingers):

| | DPR 3, 412x915 | DPR 1.5, 412x915 | desktop 1280x720 |
|---|---|---|---|
| Begin | tap lifts the gate, fullscreen granted | same | click; gate line unchanged |
| pointer lock requests | 0 | 0 | 1, held |
| one, two, three fingers | (0.24 0.25) (0.83 0.49) (0.53 0.86), as placed | same | |
| swipe up, pinch 2.5x | scrollY 0, `visualViewport.scale` 1, no `pointercancel` | same | |

Before the scale fix, the DPR 3 run read each finger at twice its place.

**Not verified:** a real Android phone and an iPhone. Emulation can't
show Safari's 100vh, its gesture events, or a real 3x canvas. Those runs
need Chris and a phone (`?perf=1`, three fingers on the glass). Float's
title still says "PRESS ANY KEY", and nothing in a game answers a finger
yet: that is #133.

## Tilt (#2404)

A phone leaned in the hands reads as a stick pushed over: an action can
bind `type = "tilt"` in the input config, and scripts read `tilt_roll()`
and `tilt_pitch()` (the book's input page has the binding's keys).

**Where it comes from.** `player_app/web_tilt.rs` listens for
`deviceorientation` on the window and turns each reading into gravity in
the *screen's* frame as it lands (`flint_runtime::tilt::screen_gravity`),
with the screen's angle at that moment (`screen.orientation.angle`, or
`window.orientation` on an older Safari). The player takes the latest once
a frame. Gravity rather than the event's angles, because `beta` and `gamma`
jump near 90 degrees, which is where a landscape phone is held, and because
it leaves out `alpha`: turning in a chair is not a lean.

**Begin.** The listener goes on in the Begin tap (`web_page::begin`). On iOS
that tap also asks `DeviceOrientationEvent.requestPermission()`, which
Safari shows only from a user gesture; Android's Chrome has no such call and
gives readings at once. A refusal is a console line (`tilt: motion access
denied; tilt stays at rest`) and the game plays on with `tilt_available()`
false. The first reading after Begin is the tilt's rest, since nobody holds
a phone level; `tilt_recenter()` makes a new one.

**HTTPS only.** No browser gives orientation to an insecure page, so a phone
on the LAN pointed at `trunk serve` or `python -m http.server` shows no tilt:
test on the play site, or serve with a certificate. An iframe needs
`allow="accelerometer; gyroscope"` (see Embed under play.chaps.dev).

**On a desktop.** `?tilt=12,-4` (`--tilt 12,-4` on `flint play`,
`flint-player` and `flint playtest`) leans the device that far from the
start, and an input script's `tilt <roll> <pitch> [seconds]` lines lean it
in a playtest (`tilt recenter` makes the lean its rest).

**Not verified:** a real Android phone and an iPhone. The math is tested
(`crates/flint-runtime/src/tilt_tests.rs`: the closed form against the W3C's
rotation, landscape both ways round, a sweep through upright where the
browser's angles jump), and the binding headless; a phone in a hand is
Chris's run.

## Firefox's cadence (#121)

Firefox 159 on Windows drew Float at p50 83.3 ms, five refreshes, with a
stall of 1 to 3 s every few seconds and half the audio buffers late.
There were two causes, one on top of the other, and neither was Firefox's
presentation: the sky-only shim page (retired by #752) held 16.7 ms in the same browser
(99% of 5,373 frames).

All of these runs are headed Firefox 159 over WebDriver BiDi, Float's
title from `?bundle=float.flintpack&perf=cpu`, DPR 1.5 on a 2100x1223
canvas, timed by a `requestAnimationFrame` loop of the driver's own. They
were made before the [render scale](#render-scale-122) landed, so the
scene drew at the full DPR; a quarter of the pixels changed nothing here.

| build | frames | p50 ms | p90 ms | mean ms | over 250 ms | audio late |
|---|---|---|---|---|---|---|
| before: `ControlFlow::Poll` (90 s) | 893 | 83.3 | 83.3 | 101.8 | 13 | 933 of 2,086 |
| the loop on rAF (5 min) | 10,858 | 16.7 | 33.3 | 23.7 | 5 | 9 of 6,481 |
| and skinned draws cached (5 min) | 17,947 | 16.7 | 16.7 | 16.7 | 0 | 0 of 6,480 |

The last run's worst frame was 66.7 ms; 17,912 of its frames were one
refresh. The player's CPU went from 10.2 ms a frame to 3.2 to 4.7, and
`sync` from 6.1 to 0.3.

**The loop.** `flint_web.rs` ran winit with `ControlFlow::Poll`, which on
the web posts the next turn of the loop with `scheduler.postTask` as soon
as the last one ends, so the main thread never went idle. Chrome still
ran its frames at 16.7 ms; Firefox's refresh driver got one turn in five.
Now the loop waits (`ControlFlow::Wait`), `about_to_wait` asks for a
redraw, and winit draws in the browser's `requestAnimationFrame`.
`?loop=poll` brings the old loop back to compare. Chrome is unchanged
(p50 16.7, p99 16.8 either way), and its worst `sync` frame went from
15 to 18 ms to 7 to 8.

**The garbage.** That left a third of the frames at two refreshes and a
hitch of about 250 ms every 12 s. Neither changed at a quarter of the
pixels (`width=640&height=360`), so it wasn't fill. The Firefox Profiler
(`MOZ_PROFILER_STARTUP`, read from its JSON) put each hitch at the end of
a major GC, `ALLOC_TRIGGER` after 44.7 MB of JS allocation, with the main
thread nearly idle through it; the cycle collector was clearing 130,000
refcounted objects every 6 s. Wrapping the page's `GPUDevice` and
friends counted, per frame:

| per frame | before | after |
|---|---|---|
| `createBuffer` | 386 | 0.5 |
| `createBindGroup` | 327 | 36 |
| `writeBuffer` | 435 (314 KB) | 243 (292 KB) |
| `submit` | 23 | 22 |

A build without `wasm-opt` keeps the wasm's names, so the JS stack of
each call named its caller: `update_from_world`'s skinned path. Every
frame, each skinned sub-mesh got a transform buffer and bind group, a
material buffer and bind group, a bone bind group, and copies of its
vertex and index buffers, so Float's hands, body and birds made hundreds
of WebGPU objects a frame. On the desktop that costs CPU; in Firefox each
is also a DOM object for the GC and the cycle collector. Skinned draws now
go through `draw_bind_cache` like static ones (`SKINNED_DRAW_KEY` keeps
their keys apart), the bone bind group is cached per draw in
`skinned_bone_binds` and rebuilt when the entity's own bone buffer
arrives, and the mesh's buffers are shared through `Arc`.

**Not done.** Bloom still submits twelve times a frame, one per step,
because its steps share one uniform buffer (`PostProcessPipeline::run_bloom`);
it makes 24 of the 36 bind groups left. Firefox no longer shows the cost,
but it's the next to go. Safari wasn't run.

**Half rate at the start (#962).** Firefox on hardware vsync runs every page
at 33 to 38 fps for its first 15 to 18 s, then at 60. A page with no Flint
at all does the same, and wgpu 23, wgpu 30 and main measured alike. That
was #949's "Sun Prints hitches to 33 ms". `layout.frame_rate=60` removes
it, so compare builds with `run.mjs --prefs layout.frame_rate=60`; the
numbers are in `tools/web-perf/README.md`.

**The first frames' freeze (#1349).** The browser builds a scene's
pipelines as its first frames draw, in its GPU process, and the page gets no
frame until they're built: 2.3 to 2.8 s for Sun Prints in Firefox, 1.1 to
2.6 s in Chrome, every run. In Firefox the compositor waits on that WebGPU
work (no `DidComposite` comes back). It used
to land just after Begin, because the gate opened before the player had a
device. The gate now opens once `on_submitted_work_done` after the third
present resolves (`web_startup::when_first_frames_shown`), so the wait is
the page's loading and play starts smooth. A pipeline made later, in play,
probably stops the page the same way; make it ahead (styles' `prepare_look`
and `preload_looks`). How it was found, and the numbers:
`tools/web-perf/README.md`.

## Full screen (#135)

On a phone the address bar and toolbars take a large slice of the screen,
and on a desktop the page can't reach the edges without F11. The page now
asks the browser for the whole screen, and where the browser can't give it
(iPhone Safari), it says how to get it from the home screen.

- **A switch under Begin.** "full screen" goes in with the same click that
  starts the sound and locks the pointer. It starts on where the pointer is
  coarse (a phone or tablet) and off everywhere else, so a desktop player
  who just clicks Begin sees no change. The choice is kept in
  `localStorage` (`flint.fullscreen`); `?fullscreen=0` starts it off.
  Full screen takes the document element, so the gate, the hints and the perf readout come along.
- **A corner button**, bottom right (`#fullscreen`), enters and leaves at
  any time and follows `fullscreenchange`. It hides while the pointer is
  locked, since a locked pointer can't click it. If Escape has freed a
  pointer the game wants (the "click to look around" hint is showing), the
  same click takes the lock back first.
- **No orientation lock, unless the game asks** (Float#1; until then a
  touch screen asked `screen.orientation.lock("landscape")` once full
  screen was granted, and the gate said "best held sideways" in portrait).
  Full screen keeps the way the phone is held and turns with it. The
  canvas is `100vw` by `100dvh`, so a turn resizes it; winit's
  `ResizeObserver` sends `Resized` and the surface and the camera's aspect
  follow, with no reload. A game can ask to be played sideways, per game
  in `games.toml` (FlintKart#27, below); SET + DRIFT doesn't.
- **Where there is no Fullscreen API.** `document.fullscreenEnabled` is
  false on iPhone Safari, and in an iframe without `allowfullscreen`. In
  both cases the button and the switch stay hidden. On iPhone Safari
  (`"standalone" in navigator`), the gate says: tap Share, then Add to Home
  Screen. The page carries `apple-mobile-web-app-capable`, a black
  translucent status bar, `icons/flint-180.png` as its touch icon, and
  `manifest.webmanifest` (`display: fullscreen`, no `start_url`, so the icon
  opens the `?game=` it was added from). Opened from the home screen, the
  page has no address bar, and the hint and switch stay hidden.
- **Embed.** `?embed=1` keeps its look and shows the switch nowhere. The
  corner button appears only when the iframe may go full screen: a
  cross-origin frame needs `allow="fullscreen"` or `allowfullscreen`, which
  the snippet above has. (A same-origin frame may always: the policy's
  default is `self`.)
- **Canvas height** is `100dvh` (after a `100vh` fallback), the height
  actually visible on a phone as its bar comes and goes.

**Order matters in Chrome.** `requestFullscreen` uses up the click's
transient activation, and a pointer lock requested after it is refused
("A user gesture is required"). A lock taken first survives entering full
screen. The Begin button's own handler (`flint_web.rs`) asks for the lock,
and the page's full-screen handler listens on `document`, so it runs after
the button's handler in the bubble phase. Leaving full screen drops the
lock in Chrome; `sync_pointer_lock` then releases the cursor just as it
does for Escape, and the game's click-to-look takes it back. Nothing in the
player changed.

**Checked** (the page built with `trunk build --release`, served by
`python -m http.server`, driven over CDP):

| Visit | Browser | Result |
|---|---|---|
| a lock-then-fullscreen spike page | headed Chrome 156, Windows | lock first: both granted; fullscreen first: fullscreen granted, the lock refused; the lock requested on `fullscreenchange`: refused. `exitFullscreen` dropped the lock |
| `/`, Begin with the switch off | headed Chrome | the pointer locked, no full screen, canvas 2079x1125 at DPR 1.5 (as before) |
| `/?perf=1`, Begin with the switch on | headed Chrome | full screen and the lock together; the canvas went to 3840x2076 (2560x1384 CSS px at DPR 1.5), the scene too at scale 1, p99 16.9 ms after the resize |
| then `exitPointerLock`, the corner button twice | headed Chrome | the button showed with the hint; one click left full screen (2079x1125 again), the next entered it and took the lock back in the same click |
| `?embed=1` in two cross-origin iframes | headed Chrome | the button only in the frame with `allow="fullscreen" allowfullscreen`; no switch in either |
| `/`, emulated phone (412x915, DPR 2.625, touch) | headed Chrome | the switch on by default; a tap on Begin entered full screen; orientation reported `landscape-primary` |
| `/`, the same with Element fullscreen and `document.fullscreenEnabled` removed, and `navigator.standalone = false` | headed Chrome | no button and no switch; the Add to Home Screen line under Begin |

**Not done here.** Firefox on Windows refused both the lock and full screen
because its window wasn't focused while the desktop was in use ("The
document is not focused"), so Firefox's ordering is unconfirmed. No real
phone was tried: Chrome on Android, iPhone Safari and the installed
home-screen page are still to be checked on devices. These runs predate
#132, which since stopped a touch page asking for the pointer lock and
shrank the perf readout on a phone.

## Played sideways, per game (FlintKart#27)

SET + DRIFT turns freely with the phone (Float#1), but Flint Kart's touch
layout (a stick for the left thumb, DRIFT and ITEM for the right) wants the
long side across. So the lock comes back only for a game that asks for it,
with `orientation = "landscape"` in `tools/play-site/games.toml`. `build.py`
checks the value and carries it into `games.json`. Unset, nothing changes.

On a `(pointer: coarse)` device, the doorway marks `<html data-landscape>`
for such a game, and then:

- **Where the browser can lock** (Chrome on Android, in full screen only),
  Begin's full screen is followed by `screen.orientation.lock("landscape")`.
  Leaving full screen calls `unlock()`; the browser drops the lock then
  anyway.
- **Where it can't, or it was refused** (iPhone Safari has neither the
  Fullscreen API nor the lock; the switch was off; an embed without
  `allowfullscreen`): once Begin has lifted the gate, a portrait viewport
  (`(orientation: portrait)`) brings up `#turn`, "Turn your phone
  sideways", and sets `<html data-hold>`. The prompt waits 0.45 s before it
  fades in, so a lock that is granted turns the phone without a flash.
- **The hold** is the engine's, not the game's (`web_pacing.rs`): while
  `data-hold` is on `<html>`, `web_frame_begin` runs no frame, so game
  time, physics, scripts and particles stop where they are. The mix fades
  out over 0.12 s (`AudioEngine::set_held`, which keeps the volumes the
  game asks for meanwhile and returns to them over 0.25 s). When the
  attribute goes, `GameClock::resync` drops the held gap, so the first
  frame back steps nothing rather than `MAX_DELTA`. No game script changes.
- **The gate** says it: Kart's `touch` line starts "held sideways".

Desktop never sees any of it: the mark needs a coarse pointer, whatever the
window's shape.

| Run (emulated in headed Chrome, touch on) | Seen |
|---|---|
| `?game=kart`, Pixel shape (412x915, DPR 2.625), Begin in portrait | one lock call, `["landscape"]` (headless emulation refuses it: "not available on this device"); full screen on; `data-hold` and the prompt on; two captures of the canvas under the prompt 1.5 s apart identical |
| then turned to landscape | prompt gone, hold off, canvas 1373x618 and moving; `[hold] the page let go of the game` logged |
| the same with the lock made to succeed, then `exitFullscreen` | one `unlock()` call |
| `?game=kart`, iPhone shape (393x852, DPR 3), no Fullscreen API, no lock | gate shows the "held sideways" line and Add to Home Screen; Begin brings up the prompt and holds; landscape lets go and the canvas moves; upright again holds again, and lets go again, with no reload |
| `?game=float`, both shapes | no `data-landscape`, no lock call, no prompt, upright or sideways |
| `?game=kart`, desktop, a 600x1000 window and a 1400x800 one | no `data-landscape`, no lock, no prompt |

**Not done here.** No real phone was tried: Chrome on Android (does the
lock turn it, and does the prompt stay away), iPhone Safari and the
installed home-screen page are still to be checked by hand. The hold was
seen on Kart's title screen, not mid-race.

## Frame rate on phones (#140)

On the Pixel 8 Pro, Float's frames came 25, 33 and 42 ms apart: three,
four and five refreshes of its 120 Hz display, in no order. Uneven frames
read as choppy even when the mean is fine. So a page can draw on only some
refreshes, chosen so the drawn ones fall a whole number of refreshes apart.

- **`frame_rate.rs`** decides. Every rAF call asks `FramePacer::due`, and
  a call that isn't due returns before `tick`, so a skipped refresh costs
  a timestamp and a comparison. A rate is a target period drawn as whole
  refreshes: 30 fps is two at 60 Hz and four at 120. It isn't half the
  refresh, which would be 60 fps on a 120 Hz phone and wouldn't hold.
- **`?fps=auto`**, the default where the primary pointer is a finger
  (`pointer: coarse`), starts at every refresh. It judges the last 10 s of
  drawn frames: if their p90 is over 1.2 times the period, it goes straight
  to the fastest of 60 or 30 that those frames would hold. It climbs one
  rate at a time once the player's own work, p90, would fit in half the
  faster period. A climb that falls back within two windows doubles the
  wait before the next one (up to 160 s).
- **`?fps=30|60`** fixes a rate, and **`native`** draws every refresh,
  unpaced, which is the desktop's default and the loop as it was before.
- **The refresh** isn't something a page can ask for. It's the slowest of
  60, 75, 90, 100, 120, 144, 165 and 240 Hz whose whole multiples explain
  nine in ten of the last 120 rAF intervals. At 25, 33 and 42 ms only
  120 Hz does. Frames that always overrun can hide it: four of 120 Hz
  look like two of 60. That paces the same, and the first skipped refresh
  shows the truth.
- **The timestamps** are rAF's own, which fall on the display's frames.
  winit doesn't pass them on, so `web_pacing.rs` keeps a rAF loop of the
  page's. It requests its next frame during its callback, before winit's
  `about_to_wait` does, so from the second frame on it runs first and the
  player reads this frame's time. A stale one falls back to
  `performance.now()`.
- **The clock** is paced to the refresh (`set_vsync_period`, as on the
  desktop), not to the target period. A frame held to four of 120 Hz steps
  33.3 ms of game time, and one that ran to five steps 41.7. Paced to
  33.3 itself, frames that miss it would step 33, 67, 33.
  `?scale=auto` judges frames against the paced period instead.
- **`?perf=1`** counts drawn frames only (a skipped refresh isn't a
  frame), adds p90 to the frame line, and says the pacing:
  `pace 30 fps, 1 in 4 of 120 Hz (auto)`.

**Measured.** All runs are Float with `?perf=1` in Chrome 156, played
through Begin, with the readout's line read every 10 s over CDP. The
desktop ran at 60 Hz on an RTX 40-series GPU. Desktop CPU throttling
(`Emulation.setCPUThrottlingRate`) recreates the phone's uneven frames
under a load that stays the same from run to run:

| run | p50 ms | p90 ms | p99 ms | frames / 10 s |
|---|---|---|---|---|
| desktop, default (`native`) | 16.7 | 16.7 | 16.8 | 599 |
| desktop, `fps=30` | 33.3 | 33.4 | 33.5 | 299 |
| desktop 3x throttled, `native` (70 s) | 16.7–33.3 | 33.3–33.5 | 33.4–50.1 | 358–566 |
| desktop 3x throttled, `auto` (80 s) | 33.1–33.3 | **33.4** in every window | 50–83 | 280–297 |

Throttled, auto dropped to 30 at its first judgement and held p90 33.4
for the rest of the run, against frames that had swung between one, two
and three refreshes.

**The phone today doesn't reach 33 ms.** These runs were made with
nothing else profiling the phone (the shared `.pixel-lock`). It was warm,
though: thermal status 1, skin 41 °C, with `logd` and another app taking
two cores in the background. The player's own CPU was 21 to 26 ms a frame
(scripts 7.5, render 10.6, anim/fx 4.5, sync 2.8). The audio mix runs on
the same thread, and with it frames are 41.7 or 50 ms whatever the
pacing:

| Pixel 8 Pro, 120 Hz, DPR 2.25, scene scale 0.67 | p50 ms | p90 ms | audio late |
|---|---|---|---|
| `fps=native`, 70 s | 16.8 → 50.0 as it warmed | 33.4 → 58.3 | 333 of 1,515 |
| default (`auto`), 90 s, right after | 41.7 | 50.0–50.1 | 500 of 2,010 |

Auto read the display as 120 Hz and went to one refresh in four. But a
33.3 ms period needs a frame's work and its share of the mix to fit in
33 ms, and here they took 42 to 50. The even 30 will come with
#136 to #139: the mix off the main thread, the hot code built for speed,
a cheaper mix, and less render CPU. The pacing is ready for it.

**Found on the way.** Before Begin, Chrome on Android stopped giving an
untouched page animation frames after about 30 s. A CDP screenshot woke
it, with one frame of 55.8 s. That happens with or without pacing, so
pre-Begin windows longer than that can't be trusted.

## The shipped games on a phone (#134)

#133 gave the engine on-screen controls. This is them in the two games
play.chaps.dev serves, and the page around them on a small screen.

**SET + DRIFT** is drag to look and two buttons to scoot, nothing else: the
whole screen is the look region (`sensitivity = 0.7`, about 100° for a
swipe across a phone), and two buttons drive the `scoot` axis from its two
ends. That needed one engine change: a touch button's **`value`** (default
1), what it adds to its action while held, so ◀ adds +1 and ▶ adds -1 as A
and D do. A lone glyph label draws as an icon (0.62 of the radius, not the
16-point word size). The title card's "Press Any Key" reads
`any_input_just_pressed()`, which knew keys, mouse buttons and pad buttons
but not fingers, so a phone could never lift it. A finger landing now
counts.

**Flint Kart** gets the engine's floating stick under the left thumb (x
steers, up is gas, down brakes), DRIFT held and ITEM tapped by the right.
They replace the script joystick it had from the Android port. Its menus
are tapped, and a floating stick in the lower left would take the first
card's taps, so scripts can now put the controls away:
**`set_touch_controls(false)`** hides them and lets every touch through
(a finger already seen still counts, so `true` brings them back already
showing). The menu scene calls it on entering. The race HUD brings them
out while racing and puts them away under the pause and finish menus. On a
short touch screen the HUD drops its standings board for DRIFT and ITEM
(the big position stays). The hints say "tap" and "ITEM" for a finger.

**The page** at 390 px wide: no horizontal scroll, every target 44 px or
more on a coarse pointer (Begin was 43, 39 in the embed), hovers only where
there is hover (a tapped card no longer stays lifted), the chooser's cards
carry each game's `touch` line, and the gate said "best held sideways" in
portrait (dropped in Float#1: either way up is fine). Once playing on a touch screen, the bottom corners are the
game's: the wordmark fades from under the stick, and the full-screen
button (which sat on ▶) hides in full screen and waits at the bottom centre
out of it.

**Measured.** Both games are bundled as play.chaps.dev bundles them. They
were served to a Pixel 8 Pro over `adb reverse` and driven over CDP by
**touch events only** after Begin (`Input.dispatchTouchEvent`; Begin
itself is a `click()` with a user gesture, which a synthetic touch doesn't
give). Kart was steered by a coach: the game's own AI driver run for the
player's kart, logging what it would do, turned into thumb positions on
the stick and presses on DRIFT and ITEM. Every run uses `?perf=1`, Chrome
156, DPR 2.25, the default scene scale 0.67 and `fps=auto`.

| Pixel 8 Pro, Chrome 156 | canvas | frame p50 / p90 / p99 ms | CPU ms a frame | GPU ms | audio late | thermal |
|---|---|---|---|---|---|---|
| Kart, Oval Plus, lap 1 | 2244x1008 | 33.3 / 33.4 / 41.7 | 26.1 | | 0 of 907 | 0 at the start |
| Kart, Oval Plus, at the finish | 2244x1008 | 41.7 / 50.1 / 66.7 | 40.9 (scripts 11.2, sync 9.5, render 9.3) | 8.3 | 0 of 3,626 | warming |
| SET + DRIFT, landscape, 10 s windows over 60 s | 2244x1008 | 33.3 / 33.4 / 33.5–41.6 | 21.1–23.3 (render 9.6, scripts 5.8) | 7.5 | 7 of 1,810 | 1, skin 39 °C |
| SET + DRIFT, portrait, right after | 1008x2005 | 33.4 / 41.7 / 50.0 | 30.9 (render 12.4, scripts 8.3) | 9.7 | 6 of 1,134 | 1 |

Kart finished its three laps in 2:14.30 (6th), touch only. The coach
loses time over USB at 24–30 fps (51 s laps against the AI's 22); a thumb
on the glass has no such lag. The same harness in desktop Chrome with touch
emulation finished in 1:35.21 at 16.7 ms flat.

**Memory**, SET + DRIFT, landscape: Chrome's GPU process 783 MB PSS, 423
MB of it graphics (GL 351, EGL 72); the page's renderer 766 MB RSS (an
isolated process, so `dumpsys meminfo` won't itemise it); the JS heap
17–62 MB. The wasm heap isn't readable from the page, because wasm-bindgen
doesn't expose the module's memory there.

**No change to the default `?scale=`.** Neither game holds 60 on the phone,
but both are CPU-bound (21–41 ms of CPU against 7.5–9.7 of GPU), and #140
found that a smaller scene doesn't help a CPU-bound frame. `fps=auto` holds
SET + DRIFT at an even 30 (p90 33.4 in every window, landscape). Kart
holds it on the first lap and slips to 42–50 ms as the race goes on and
the phone warms: its scripts (kart_controller 4.3, item_manager 3.0) and
`sync` grow. That is a CPU ticket, not a scale one.

The harness (`touchrace.mjs`, `floatphone.mjs`, `chooser.mjs`) is in the
Vault beside #104's race harness.

## Async startup (#99)

A desktop makes the window and then blocks on `RenderContext::new`. A
browser can't block its main thread, so on wasm32:

1. `flint_web.rs` fetches and parses the scene, builds `PlayerApp`, gives it
   an `EventLoopProxy` (`set_event_proxy`) and starts winit with `spawn_app`,
   which returns at once.
2. `resumed` → `initialize` makes the window on the page's `<canvas id="flint">`
   (`web_startup::canvas_attributes`; a page without one gets a canvas
   appended) and starts `RenderContext::new` with `spawn_local`.
3. The future parks the context in a shared slot and wakes the loop with a
   user event, or a redraw if no proxy was given.
4. `user_event` → `take_ready_render_context` runs `finish_initialize`, the
   same code a desktop runs after `block_on`, then sizes the surface to the
   canvas as it is now.

Until step 4 the player is *not ready*: `render_context` is `None`, and
`window_event` drops every event, so nothing ticks, draws or reads input
against a missing device. `resumed` starts only when there is no window yet,
so a second `resumed` while the device is in flight doesn't start twice.
Desktop and Android keep `pollster::block_on` and `run_app`.

The canvas's CSS size decides the surface size: winit's `ResizeObserver`
sends `Resized` with the CSS size times `devicePixelRatio`, and the player
reconfigures the surface. Measured in Chrome at DPR 1.5: a 1266x650 page
gave a 1899x975 surface, 886x470 gave 1329x705, 1386x710 gave 2079x1065,
with no WebGPU errors.

## WGSL that only the browser rejects

naga, which compiles WGSL on the desktop, does not check WGSL's uniformity
rules. Chrome's Tint does, and an invalid pipeline invalidates the whole
frame's command buffer, so one bad shader leaves the canvas black. Fixed in
#99:

- `ocean_shader.wgsl`: `fwidth` inside the rain-ring cell loop. The
  derivative is taken once before the branch.
- `ssao_shader.wgsl`: `textureSample` inside the kernel loop. The pass reads
  unmipped targets, so it uses `textureSampleLevel(.., 0.0)`.
- `grass_render.wgsl`: `textureSampleCompare` inside the shadow-bounds
  branch, now `textureSampleCompareLevel`.
- WebGPU forbids depth bias on line topologies. The overlay, skeleton and
  skinned-wireframe line pipelines draw unbiased on the web
  (`pipeline::line_depth_bias`).

A WebGPU canvas offers only `Bgra8Unorm`/`Rgba8Unorm`, never an sRGB
format, so until #102 the web frame came out darker and more saturated than
the desktop's. Now `RenderContext` configures the plain format with its
sRGB twin as a view format, and the scene's last pass draws through that
view (`RenderContext::view_format`, `frame_view`), so the encode happens on
write as it does on the desktop. egui's HUD pass still draws through the
plain view (`hud_format`). Float's sunrise in Chrome now matches the
desktop's to a mean of 1.1/255 ([First light: Float](#first-light-float-102)).

## What failed to compile, crate by crate

Five errors in all, against the seven crates the issue was worried about:

| Crate | Result on wasm32 | Fix in this branch |
|---|---|---|
| `getrandom` 0.3 (via ahash: egui, hecs, rhai) | refuses to build: "wasm32-unknown-unknown targets are not supported by default" | `wasm_js` feature on a wasm-only dep in `flint-player`, plus `--cfg getrandom_backend="wasm_js"` in `.cargo/config.toml` |
| `egui-winit` → `arboard` | no web clipboard backend (8 errors) | `egui-winit` with `default-features = false` on wasm only. This also drops `links`/`webbrowser` |
| `kira` / `cpal` | builds. `StaticSoundData::from_file` is not there on wasm (flint-audio once, flint-music twice) | `static_sound_from_file` helper: `from_file` on native, `std::fs::read` + `from_cursor` on web. Since #97 both targets read through the vfs and decode with `from_cursor`. (The spike thought cpal had the null host here. It didn't: kira turns on cpal's `wasm-bindgen` feature for wasm32 itself. See [Sound](#sound).) |
| `rhai` | builds. `module_resolvers::FileModuleResolver` is not there | `ScriptEngine::set_module_base` skipped the resolver on wasm. Since #97 it installs `VfsModuleResolver` (flint-script) on every target, so `import` resolves through the vfs |
| `wgpu` 23 | builds (WebGPU backend by default, no naga or wgpu-core). `Instance::enumerate_adapters` is not there | `gpu_select` treats the adapter list as empty on wasm. `--gpu` / `WGPU_ADAPTER_NAME` fall back to `request_adapter` |
| `rapier3d` / `parry3d` | builds clean | none |
| `gilrs` (xinput-only features, ADR 0011) | builds clean. gilrs-core picks its web Gamepad backend by target | none needed to compile. See "Shims landed (#100)" for features |
| `gltf`, `image`, `toml`, `hecs`, `winit` 0.30 | build clean | none |

`cargo tree` lists 390 distinct crates in the wasm graph.

## Compiles, but will fail at run time

These are what M1 and M2 owe (`#97` vfs, `#98` async startup, the shim
tickets). Counts are for the runtime crates the player links:

- **`std::fs`** (done in #97: every runtime read now goes through `flint_core::vfs`; the web player installs a `MemorySource` filled from its bundle, which #98 fetches) returns `Unsupported` on wasm32-unknown-unknown. LLVM can
  *prove* that, so it deletes everything behind a file read. The real
  `flint-player` bin comes out at 2.4 MB with 4 imports because `load_scene`
  always fails and the whole engine after it is dead code. Any size number
  taken from the stock bin is wrong until the vfs lands.
- **`pollster::block_on`**: done in #99, see Async startup above.
- **Audio:** done in #101, see [Sound](#sound).

### Shims landed (#100)

- **Time.** `std::time::Instant::now` and `SystemTime::now` panic ("time not
  implemented on this platform"). Every runtime use now goes through
  `web-time` (already in the graph through egui and rhai): `GameClock`,
  input timestamps, the save debounce, frame pacing, the music clock bridge
  and session, procgen's cache, queue and random seed, input capture, and
  rhai's `random`. On native `web_time` re-exports std's types, so the
  signatures callers see are the same. The unused `instant` workspace dep is
  gone. Tests and native-only tools (flint-cli, the viewer) keep std.
- **Gamepads.** gilrs-core picks its backend by target: XInput on Windows
  through the `xinput` feature (ADR 0011, unchanged), the browser Gamepad API
  on wasm32. The feature has to stay on for every target, because
  gilrs-core 0.6.7's "needs xinput or wgi" `compile_error!` isn't gated to
  Windows. It does nothing elsewhere, since rusty-xinput is a Windows-only
  dep. The direct `gilrs-core` dependency (the rumble motor path, ADR 0025)
  is native only.
- **Threads.** `flint-input-capture`'s 1 kHz capture loop, `measure_granularity`
  and the rumble spike compile out on wasm. `spawn_with_rumble` returns `Err`
  there, which `attach_session_input` already treats as "play without
  input". A music session on the web has no high-rate capture yet. The
  player's ordinary once-a-frame gilrs poll still drives `InputState`.
- **Settings.** `flint_player::user_files` holds the files the player writes
  for the person playing: ordinary files under `dirs::config_dir()` on the
  desktop, and `localStorage` keys on the web (`flint:/config/flint/input_<game_id>.toml`).
  The input override's resolve, read and write go through it, so a rebind
  survives a reload. `dirs` is a native-only dependency now.
- **Desktop-only tools.** `notify`, `rfd` and `ureq` aren't in the wasm
  graph at all: `cargo tree --target wasm32-unknown-unknown -p flint-player
  -i <crate>` finds none of them. Only flint-cli and the viewer use them.
  The remaining `std::process::id` calls in player crates are all in tests.

A shim page (`shims.html`, bin `flint-web-shims`) exercised these before
the player ran in the browser: a sky clear whose day ran on
`web_time::Instant`, scrubbed by the left stick, held by `pause_day`
through `InputState` and rebound with R through `user_files`, under a Begin
gate that streamed Float's sea and a song from Float's repo on GitHub. The
real player (`index.html`, #99) does all of it on real scenes, so #752
deleted the page: the player has one web binary, and no engine source
fetches from a game's repo. Its late-buffer counter lives on in `?perf=1`'s
audio line (`AudioEngine::buffer_stats`), and the console's steadiness line
every 10 s is flint-audio's. Its `?stall=` and `?buffer=` knobs went with it;
the page is in the history at `5e29be73` for a rerun of the measurements below.

## Sound

#101. A browser gives no sound before a user gesture: an `AudioContext`
made earlier is kept suspended, and Chrome warns about it. So on wasm32
`AudioEngine::new()` stays silent, and the page's **Begin** gate opens the
stream from inside the click handler:

- `AudioEngine::silent()` / `start()`. On the desktop `new()` is `silent()`
  then `start()`, as before. In the browser, `start()` is called from the
  gesture. A silent engine still loads and caches sounds, so decoding
  happens behind the gate. The filter cutoff and bus volumes set while
  silent are applied when it starts. If the device fails, the engine stays
  silent and `start()` can be called again (the `Option` gotcha still
  holds).
- `AudioSystem::start(world)` picks up what `initialize` skipped while
  silent: the listener, the trigger rules and every `audio_source` already
  in the world. Looping sources therefore begin from the click.
  `PlayerApp::start_audio()` also starts a scene's `music_session` that was
  skipped for want of a device. The bundle page's Begin gate calls it
  (#102, `flint_player::web_begin`).
- `flint_audio::web::WebAudioBackend` replaces kira's `CpalBackend` on
  wasm32 (`engine::AudioBackend` picks the backend by target). It is the same
  cpal WebAudio stream, but it keeps cpal's timestamps. Each buffer's
  **slack** is how far ahead of the audio clock it was scheduled.
  `flint_audio::meter::BufferMeter` logs every late buffer (negative slack,
  heard as a gap), plus a summary every 10 s: buffers, late, slack min/mean,
  mix time and the longest wait between requests. It also logs the
  `AudioContext`'s state changes and device errors. `AudioEngine::buffer_stats()`
  returns the totals, which the page shows in its corner.
- **Inside the click, not the frame after** (chrischaps/Float#2). The bundle
  page's Begin only leaves word for the player, which calls `start()` on
  its next frame. Desktop Chrome counts any earlier gesture and plays a
  context made then; iOS and iPadOS WebKit (every iPad browser, Chrome
  too) start one only inside the gesture's own handler, so an iPad stayed
  silent. `web_page::begin` now calls `flint_audio::worklet::unlock()` from
  the click: it opens the context, resumes it, starts a one-frame silent
  buffer and sets `navigator.audioSession.type = "playback"` (so the
  ringer switch doesn't mute it); the worklet takes that context. Every
  context Flint plays through is also resumed at the next `touchend`,
  `pointerup`, `click` or `keydown`: cpal's main-thread context, which
  can't be opened in the click, starts at the second tap, and a context
  iOS interrupts comes back at a touch. The worklet's ready timer waits
  for the context to run.

cpal's WebAudio host renders on the **main thread**: each buffer's
`onended` mixes the next one, with two in flight. So a frame that holds the
thread longer than about one buffer (2048 frames, 46 ms at 44.1 kHz) makes
sound drop. `?buffer=4096` doubles that headroom, at the cost of latency.

Measured in headless Chrome 156 on this laptop, with Float's `ocean_loop.ogg`
and `music_day.ogg` fetched from its repo. The `?stall=N` knob holds the main
thread for N ms every 2 s:

| Run | Buffer | Buffers | Late | Worst slack |
|---|---|---|---|---|
| no stall, **10 min** (`music_dusk`) | 46 ms | 12962 | 0 | +19.2 ms |
| no stall, 70 s | 46 ms | 1514 | 0 | +36.6 ms |
| 30 ms stall, 150 s | 46 ms | 3241 | 0 | +19.2 ms |
| 60 ms stall | 46 ms | 646 | 5 | −21.4 ms |
| 100 ms stall | 46 ms | 1080 | 45 | −62.1 ms |
| 100 ms stall | 93 ms | 326 | 1 | −4.0 ms |
| 200 ms stall | 93 ms | 324 | 19 | −102.7 ms |

Counts are as of each run's last 10 s summary. At 46 ms buffers, a 100 ms
stall loses about one buffer per stall. A stall is covered while it ends
before the playing buffer does, so the edge sits near one buffer length,
where the model puts it.

Mixing Float's sea and one song costs about 0.27 ms a buffer, so the mix
isn't the hazard. Heavy frames are. Decoding happens before Begin:
`ocean_loop.ogg` (156 KB) took 28 ms, `music_day.ogg` (1.26 MB) 241 ms, and
`music_dusk.ogg` (1.43 MB) 100 ms in another run.
A song decoded in one go mid-game stalls that long. Since #124 it doesn't
happen that way: sounds decode a packet at a time, 2 ms a frame (see "Audio
comes late" above). Heavy frames did drop sound once Float ran on a phone,
so #136 moved the mix off the main thread, into an AudioWorklet that needs
no cross-origin isolation (below). The table above is the main-thread
stream, which is now the fallback.

**Firefox 147**, headless, with autoplay allowed by profile prefs: 865
buffers in 40 s, 0 late, worst slack +25.0 ms. Firefox's headless mode
offers no WebGPU, so the sky failed to create its surface while the sound
played on. Sound doesn't depend on the canvas.

What the headless runs can't show: whether it *sounds* clean on speakers,
and Safari (no way to run it from Windows). Those need a person at a browser
(the issue's ten-minute listen).

### Mixing in an AudioWorklet (#136)

On a Pixel 8 Pro the main-thread stream was the problem: mixing took 15–17 ms
of every 46 ms buffer, about a third of the main thread, inside cpal's
`onended`, and a fresh load had 495 of 501 buffers late in its first 30 s.
So the browser now mixes on its **audio thread**, in an `AudioWorklet`.

The page and a worklet share no memory unless the page is cross-origin
isolated, and GitHub Pages can't send the COOP/COEP headers that takes. So
the worklet runs **a second wasm** with its own copy of kira, and the main
thread talks to it by `postMessage`:

- `packages/audio/crates/flint-audio-worklet` is that wasm: kira with no features (no cpal,
  no decoders), a `Mixer` set up as `AudioEngine` sets kira up on the
  desktop, and a C ABI with **no imports**, so the processor instantiates it
  with `{}` and needs no wasm-bindgen glue (a worklet has no `TextDecoder`
  for it anyway). It is built with the workspace's `worklet` profile
  (opt-level 3: it runs against the audio thread's deadline), by a trunk
  `pre_build` hook into `target/worklet`, and `index.html` copies it next
  to the page.
- `flint_audio::remote` is the engine's side. Each call (`play_non_spatial`,
  `create_spatial_track`, `set_position`, `set_bus_volume`, …) becomes a
  `remote::Command`, encoded into one byte batch; the ids are made on the
  main thread, so a call returns its handle at once. The protocol lives in
  the worklet crate (`src/protocol.rs`) and `flint-audio` includes the same
  file with `#[path]`, so both ends are built from one encoding.
- Handles are now `engine::SoundHandle` and `engine::SpatialTrack`, which wrap
  kira's handles or a remote id. Dropping them does what dropping kira's
  does: a sound plays on, a track goes with its sounds. One-shots placed in
  the worklet are swept there when they end.
- **Once per frame.** The first command of a frame queues a microtask
  (`queueMicrotask`), which posts that frame's batch when the frame's task is
  done. So the engine needs no flush call, and a frame's calls arrive
  together, about one frame after they are made.
- **Sounds cross once.** When a sound is decoded (#124's queue, or any
  `load_sound*`), its samples are copied into a `Float32Array` and
  *transferred* to the worklet: one channel when both sides are equal (every
  Float sound is mono), else two. The main thread lets go of its copy once
  the worklet is running.
- **The meter moved with the mix.** The processor times each 128-frame render
  with `Date.now()` (a worklet has no `performance`, Chrome 156 included;
  whole milliseconds summed over a 2048-frame buffer, so a light mix of a few
  microseconds a render reads as about 0 ms), notes its loudest sample (the
  summaries now end `peak -7 dBFS`, which says sound is coming out) and posts
  per-buffer numbers to the page. They land in the same `BufferMeter`, so the
  console's lines and `AudioEngine::buffer_stats()` read as before, now
  prefixed `worklet`. The worklet is never "scheduled late": what it can lose
  is time, when the audio thread misses its deadline and the audio clock
  falls behind the wall clock for good. So its slack is a buffer's length
  minus how far `currentTime` has fallen behind `Date.now()` since its
  steadiest, with the baseline creeping to follow the two clocks' drift. A
  late buffer is a step of more than a buffer.
- **Fallback.** `AudioEngine::start` opens the worklet only when the browser
  has `AudioWorkletNode`. If the processor then fails (no wasm, a compile
  error, no `ready` within 4 s), `AudioEngine::poll` notices, starts the old
  main-thread stream, and `AudioSystem` replays its sources. `?mixer=main`
  asks for the main thread outright, for comparisons. A scene with a
  `music_session` mixes in the worklet too since #1216 (ADR 0135): the suite
  plays on `flint_audio::clocked::ClockedMixer`, whose remote side is the
  `ClockNew`/`StemBusNew`/`StemPlay`/`..At` commands, and its clock's ticks
  come back in the worklet's reports. Until #1216 it stayed on the main
  thread. If the worklet fails, the suite starts again on the main-thread
  mixer (`AudioEngine::mixer_epoch`).
- The worklet's `AudioContext` asks for `latencyHint: "balanced"` and runs at
  the device's own rate (48 kHz on most phones), so the browser no longer
  resamples kira's 44.1 kHz output.

**Against the shared-memory route.** Soba (#375) runs its DSP in a threaded
AudioWorklet: one wasm with shared memory, made cross-origin isolated on
GitHub Pages by `coi-serviceworker`, a service worker that adds the headers to
its own responses. For Flint that would have meant building the whole player
with `+atomics`, `--shared-memory` and `--import-memory` (so a second build
of the 3 MB player for browsers without isolation), a reload on the first
visit while the service worker installs, every cross-origin fetch needing
CORP headers (`?bundle=` from raw.githubusercontent would break), and no
`Mutex::lock()` on the main thread (it traps; Soba spins on `try_lock`). In
return kira's manager and renderer could have stayed as they are, with no
protocol. The second wasm costs a copy of each sound on its way over and a
command protocol to keep in step with the engine's API; it needs no headers,
no service worker and no second player build.

**Measured** in headless Chrome 156 on this laptop with the shim page
(`shims.html`, since retired (#752), Float's `ocean_loop.ogg` and `music_day.ogg`, built
`web-release`), 60 s each. `?stall=N` holds the main thread N ms every 2 s;
`?mixer=main` is the old stream:

| Main thread held | Worklet | Main-thread stream |
|---|---|---|
| 100 ms every 2 s | **0 late of 1411** | 41 late of 1298, worst −50 ms |
| 200 ms every 2 s | **0 late of 1414** | 178 late of 1303, worst −149 ms |

The worklet's zeros are trusted because its meter catches a real dropout.
`?audiostall=N` makes the *processor* miss its deadline by N ms every 2 s
(a test knob, read by `worklet.js`): 30 ms fits in the context's headroom
(0 late of 699), 60 ms gives 5 late of 703, each line saying the audio clock
fell 48–53 ms behind, and 120 ms gives 14 late of 703 at 81–91 ms.

The mixer itself, timed in Node 25 on this laptop (`flint_audio_worklet.wasm`
rendering 128 frames at a time at 48 kHz, one looping bed plus spatial
voices around the listener): 0.36 ms per 2048 frames with 2 voices, 2.5 ms
with 8 and 5.2 ms with 24. That is 1–11% of the buffer's 43 ms, now spent on
the audio thread instead of the frame.

**Size.** `flint_audio_worklet.wasm` is 200 KB, 70 KB gzipped (#123's
budget counts the page's gzipped bytes; this adds about 2%, fetched before
Begin in parallel with the game). The player's wasm doesn't shrink: kira
stays in it for the fallback and `music_session`.

**Float in Chrome desktop** (headless, `index.html?game=float`, packed from
the Float checkout, 90 s): the sea, wind, both wash loops (spatial), the
song and the scripts' one-shots all played through the worklet, 0 late of
2116, and the mixer refused 0 commands. A 10 s CPU profile of the main thread
with `?mixer=main` had 5.2% under one call path (`wasm-function[1387]`, via a
no-argument closure: cpal's `onended`); with the worklet that path is gone,
and the frame's once-a-frame flush is 0.2%.

**Pixel 8 Pro** (Chrome 156, Float over `adb reverse` so `localhost` is a
secure context, a fresh load, 62 s after Begin, thermal status 1 throughout;
the worklet ran second, on the warmer phone):

| | Main-thread stream | Worklet |
|---|---|---|
| Main thread under the mix path (10 s profile, 20–30 s after Begin) | 26.9% | 0% |
| Late buffers | 46 of 1356 (3.4%) | 7 of 1475 (0.47%) |
| Frame p50 / p99 | 41.7 / 58.4 ms | 25.1 / 41.8 ms |
| Frames per 10 s | 243 | 345 |

The issue's measure, late buffers in the first 60 s after Begin, is under 1%.
The main-thread run here was already better than the 495 of 501 that opened
the issue, because #121 and #124 landed since. The frames the mix gave back
went to rendering: the main thread is still busy (89% under the frame), but
it now draws 42% more frames.

What is left is on the audio thread. On the phone Float's mix costs 12–17 ms
of every 43 ms buffer there too (kira's spatial tracks; opt-level 3 bought
little over the main thread's `z`), and the 7 late buffers came when the
audio thread went 80–140 ms between buffers, starved while the phone ran hot
with a 99%-busy main thread beside it. A cheaper mix (#138) helps here
directly. `?audiostall=N` is the knob for testing the meter, and `?mixer=main`
is the one for comparisons.

### A hidden page sleeps (#162)

A browser keeps a page the player has left running: another app on
Android, another tab on a desktop. The worklet mixed on as if someone were
listening, and the main-thread stream, its thread throttled, stuttered.
Now `flint_audio::page` listens for `visibilitychange`, `pagehide` and
`pageshow`. Hidden, it suspends every `AudioContext` Flint plays through
that is running (`worklet.js` lists them); shown, it resumes those and no
others, so a context still waiting for its first gesture still waits for it.
Each worklet is told a sleep is coming, so its meter doesn't count the gap
as a late buffer, and the main-thread stream's meter forgets its wait
across one. A suspended context's clock stops, and kira's clocks and the
rhythm sessions timed against them stop with it.

A hidden page gets no `requestAnimationFrame` (Chrome desktop gave the
hidden tab 1 callback in 6 s), so no frame runs. `web_frame_begin` skips
one if a frame comes anyway, and the first frame back calls
`GameClock::resync`, as the page's hold does. Without that resync it
would step `MAX_DELTA` (250 ms). The pure decision, `PageSleep`, is
unit-tested natively.

**Chrome desktop, headed, Float, 10 s after Begin, then 6 s behind another
tab** (`Target.createTarget` over CDP), then back:

| | main | this change |
|---|---|---|
| Worklet buffers mixed while hidden | 135 (5.4 s of sound) | 0 |
| Context state while hidden | running | suspended within 2 ms of `visibilitychange` |
| Audio clock across the 6 s | kept running | 10.06 → 10.08 s |
| Late-buffer lines on return (worklet / main thread) | 0 / 0 | 0 / 0 |
| Main-thread meter's longest wait after return | n/a, never stopped | 73 ms |

Android was not measured here; the phone check is in the PR.

## Size

Release profile, wasm-bindgen 0.2.108, binaryen `wasm-opt` version 123 `-Oz`,
gzip -9:

| Build | wasm-bindgen output | after `wasm-opt -Oz` | gzip -9 |
|---|---|---|---|
| `flint-web` spike (wgpu + winit only) | 792 KB | 408 KB | 164 KB |
| `flint-web-shims`, the #100 shim check (+ `InputState`, toml, gilrs) | | 857 KB | 329 KB |
| Whole engine (size probe, below) | 14.9 MB | 10.7 MB | 4.1 MB |
| `flint-web` running PlayerApp (#99, measured before the vfs merge; file-reading code was still dead) | | 9.4 MB | 3.5 MB |
| `flint-web` reading game bundles (#98; every engine read live) | | 14.2 MB | 5.1 MB |
| `flint-web`, `web-release` (#123, #137), main before #754 (`8e3d930f`) | | 12.33 MB | 4.70 MB |
| the same after #754, default features | | 12.33 MB | 4.70 MB |
| after #754, without `music`, `rhythm`, `procgen` and `living` | | 11.23 MB | 4.28 MB |
| after #754, `--no-default-features` | | 10.92 MB | 4.14 MB |
| main before #1526 (`63ffb6ec`), default features | | 19.19 MB | 7.30 MB |
| #1526: egui-wgpu without its WebGL2 backend | | 17.16 MB | 6.56 MB |
| built for speed ([Speed over size](#speed-over-size)), `wasm-opt -O3` (**what ships**) | | 24.68 MB | **8.46 MB** |

### Packages (#1336)

What leaving the feature packages out saves, measured once by hand on
2026-11-25 at `8c4501ec` plus #1336's branch (Windows 11, x86_64 MSVC, rustc
1.99.1, trunk 0.21.14 with its wasm-opt 123 `-Oz`, gzip -9 of the `.wasm`).
**All** is the default build: every package. **None** leaves out every
package (living, music, rhythm, procgen, debug-hud) and keeps the devices
(`audio`, `gamepad`) and `frame-history`. **Standard** keeps the standard
tier (procgen, debug-hud): what a game listing none of the feature packages
gets. The desktop builds share one target dir, one after the other; the web
builds run from `crates/flint-player`, where `index.html` is.

| Build | Command | Size | gzip -9 |
|---|---|---|---|
| Release player, all | `cargo build --release -p flint-player --bin flint-player` | 77.04 MB | |
| Release player, standard | the same `--no-default-features --features audio,gamepad,frame-history,debug-hud,procgen` | 74.26 MB (-3.6%) | |
| Release player, none | the same `--no-default-features --features audio,gamepad,frame-history` | 70.20 MB (-8.9%) | |
| Web `.wasm`, all | `trunk build --release --cargo-profile web-release` | 18.25 MB | **6.84 MB** |
| Web `.wasm`, standard | the same `--no-default-features --features audio,gamepad,frame-history,debug-hud,procgen` | 17.65 MB | 6.60 MB (-3.5%) |
| Web `.wasm`, none | the same `--no-default-features --features audio,gamepad,frame-history` | 16.62 MB | **6.19 MB** (-9.5%) |

The packages are a tenth of either binary. Leaving them out saves 6.8 MB of
desktop player and 0.65 MB on the wire. The rest is the kernel, and the
render features and standard packages that have no switch yet (ADR 0136's
later phases).

The default web build is now 6.84 MB gzipped, against 4.70 MB at #754 and
the "4 MB gzip line" above. A second `wasm-opt -Oz` pass over it saves 0.2%,
so it was optimized. [Where it grew](#where-it-grew-1526) says where the
growth went, and what #1526 took back.

### A game's list (#1537)

`flint build --web` builds the web player from a project's `[packages]`
(`flint export web` without `--player` builds the same for the games of
its folder). Measured on 2026-12-01 at `63ffb6ec` plus #1537's branch, the
same machine and tools as #1336's table (rustc 1.99.1, trunk 0.21.14 with its
wasm-opt `-Oz`, gzip -9 of the `.wasm`), each a `flint build --web` in a
scratch project with that list:

| List | Packages left out of the player | `.wasm` | gzip -9 |
|---|---|---|---|
| none (every package): `target/web-player` | none | 19.19 MB | **7.30 MB** |
| `procgen = false` (Float's and Kandinski's) | procgen, living, music, rhythm, vehicle | 17.73 MB | **6.77 MB** (-0.53 MB, -7.3%) |
| `procgen = false`, `vehicle = "*"` (Flint Kart's) | procgen, living, music, rhythm | 17.80 MB | **6.80 MB** (-0.50 MB, -6.9%) |

Each took about 5 minutes, warm. One player for the three games is Kart's
list, since the union keeps `vehicle`, which costs 0.03 MB gzipped. The
every-package build is 0.46 MB gzipped over #1336's 6.84 MB of a week
before; what grew is not measured here (#1526 again). Only Flint
Kart's pin on play.chaps.dev carries a list today, and seven of its ten games
(Sun Prints and the six flint-demos) list none, so they need every package.
The site keeps one player for all, and its `games.toml` header says why.

The **size probe** is a throwaway bin, not committed. It builds a
`PlayerApp` from a `black_box` world and passes opaque bytes to
`rhai::Engine::eval`, `image::load_from_memory`, `toml::from_str` and
`AudioEngine::load_sound_from_bytes`, then runs the event loop. That keeps the
code the vfs will open alive. The glTF mesh conversion still sits behind
`gltf::import(path)`, so the probe somewhat *undercounts*.

Code bytes by crate (9.5 MB code section, from the name section; generic std
glue is credited to the first crate in its type arguments):

| Crate | MB | | Crate | MB |
|---|---|---|---|---|
| rhai | 2.04 | | zune_jpeg | 0.21 |
| flint_script | 0.64 | | epaint | 0.18 |
| egui | 0.55 | | toml | 0.17 |
| hashbrown | 0.45 | | flint_player | 0.17 |
| flint_procgen | 0.45 | | winit | 0.17 |
| parry3d | 0.43 | | exr | 0.15 |
| flint_render | 0.35 | | image | 0.15 |
| rapier3d | 0.29 | | image_webp + tiff | 0.23 |

### Where it grew (#1526)

From #754's 4.70 MB to 7.30 MB gzipped on main, measured on 2026-12-01
(Windows 11, rustc 1.99.1, trunk 0.21.14 with its wasm-opt 123 `-Oz`, gzip -9
of the page's `.wasm`; #1336's 6.84 MB was a week earlier). Both ends were
built with the same rustc: #754's tree (`868d6c84`, extracted with
`git archive`) still builds to 12.35 MB and 4.70 MB, so the compiler doesn't
account for any of it; the code does.

| Build | `.wasm` | gzip -9 | Saved (gzip) |
|---|---|---|---|
| #754 (`868d6c84`), today's rustc | 12.35 MB | 4.70 MB | |
| main (`63ffb6ec`) | 19.19 MB | 7.30 MB | |
| + egui-wgpu with `default-features = false` (no WebGL2 backend) | 17.31 MB | 6.57 MB | **0.73 MB** |
| + `FlintWorld::in_name_order`'s sort out of line (**what ships**) | 17.16 MB | 6.56 MB | 0.01 MB |

Code bytes by group, then by crate (MB of the code section; data is the data
section, which has no names). Each function is credited to the first crate
root in its demangled name that isn't core, alloc or std, so a `Vec<T>` method
or a sort goes to the crate of its `T`:

| Group | #754 | main | #1526 |
|---|---|---|---|
| Flint's crates | 4.32 | 6.98 | 6.77 |
| other dependencies | 2.93 | 3.25 | 3.17 |
| rhai | 1.28 | 1.44 | 1.44 |
| egui and its text | 0.40 | 1.37 | 1.37 |
| GPU: wgpu, naga | 0.07 | 1.51 | 0.06 |
| std glue, unnamed | 0.42 | 0.56 | 0.54 |
| **code** | **9.43** | **15.13** | **13.36** |
| data | 2.87 | 3.96 | 3.72 |

| Crate | #754 | main | #1526 | | Crate | #754 | main | #1526 |
|---|---|---|---|---|---|---|---|---|
| naga | 0 | 0.58 | 0 | | rhai | 1.28 | 1.44 | 1.44 |
| wgpu | 0.07 | 0.44 | 0.05 | | wgpu_hal | 0 | 0.13 | 0 |
| flint_core | 0.17 | 0.49 | 0.35 | | flint_procgen | 0.46 | 0.59 | 0.58 |
| wgpu_core | 0 | 0.30 | 0 | | toml_edit | 0.55 | 0.67 | 0.67 |
| flint_script | 1.11 | 1.40 | 1.39 | | epaint | 0.08 | 0.20 | 0.20 |
| flint_render | 1.13 | 1.40 | 1.36 | | winit | 0.43 | 0.31 | 0.30 |
| flint_terrain | 0 | 0.24 | 0.24 | | flint_particles | 0.08 | 0.19 | 0.19 |
| flint_living | 0 | 0.24 | 0.24 | | flint_rig | 0 | 0.09 | 0.09 |
| skrifa | 0 | 0.24 | 0.24 | | flint_animation | 0.05 | 0.13 | 0.13 |
| flint_physics | 0.02 | 0.23 | 0.23 | | ttf_parser | 0.08 | 0 | 0 |
| read_fonts | 0 | 0.21 | 0.21 | | flint_ocean | 0 | 0.07 | 0.07 |
| flint_player | 0.69 | 0.49 | 0.49 | | flint_audio | 0.09 | 0.27 | 0.27 |
| vello_cpu | 0 | 0.17 | 0.17 | | harfrust | 0 | 0.17 | 0.17 |

- **A second WebGPU, never run: 1.45 MB of code, 0.73 MB gzipped. Taken
  out.** egui-wgpu 0.36's default features add `wgpu/webgl` (0.30's had only
  `fragile-send-sync-non-atomic-wasm`), so since the egui upgrade (#934 to
  #959) the wasm carried wgpu's WebGL2 backend: wgpu-core, wgpu-hal's GL
  backend, naga and glow, a whole WebGPU implementation in Rust for a browser
  without one. The page never starts there: the doorway shows the film. The
  workspace's `egui-wgpu` is now `default-features = false` with
  `fragile-send-sync-non-atomic-wasm`, and native builds keep every backend
  through the workspace's `wgpu` line (`cargo tree -p flint-player -e features
  -i wgpu` still shows dx12, vulkan, gles and metal). `scripts/wasm-check.sh`
  (CI's wasm job) fails when `cargo tree -p flint-player --target
  wasm32-unknown-unknown` holds wgpu-core again, and prints what turns it on.
  So #415's note in `stylize/custom/check.rs` (flint-user-styles' `check.rs` since #1929), no naga in the web player, is
  true again. Checked in headless Chrome: the built-in scene played 1,240
  frames in 10 s on WebGPU with no hitch and no error.
- **egui's new text: 0.97 MB of code, kept.** skrifa, read-fonts, vello_cpu,
  vello_common, harfrust and kurbo, and epaint's own growth, for the
  0.09 MB that ttf-parser and ab_glyph were. It's the price of egui 0.36's
  shaping and rasterizing, and has no switch.
- **Flint's own crates: +2.65 MB of code over 1,043 commits, +2.45 after the
  sort.** Spread across the work, with no single cause: the kernel crates
  (flint_core +0.19 after the sort, flint_script +0.28, flint_render +0.23),
  and the packages' crates, partly code that moved out of flint_player
  (−0.20) and flint_debug_ui (−0.07), partly new features (terrain, living,
  physics' script module, audio, rig, ocean). Script registration alone is
  +0.48: `api::register_all` and the packages' `ScriptModule::declare` went
  from 1.16 to 1.64 MB (one function can match both).
- **The suspects #1526 named are small.** Code by path, at #754 and on main:
  the frame history 0 and 0.003 MB, the scope recorder and trace writer 0.002
  and 0.026, frame capture, replay and the frame description 0 and 0.035, the
  UI documents (`flint_script::ui`) 0.05 and 0.13. Together under 0.2 MB of
  code.
- **One sort was 131 KB.** `FlintWorld::in_name_order` is generic over its
  iterator, so its `sort_unstable_by` was built again in each caller's crate,
  and the copy built at `opt-level = 3` (#137's hot crates) unrolled ipnsort
  around the name lookups. The sort is now a non-generic `#[inline(never)]`
  method, one copy at flint-ecs's `z`: 0.14 MB of `.wasm`, though only 0.01 MB
  gzipped, since unrolled code compresses well. It's still 0.14 MB less for
  the browser to compile.
- **Other dependencies: +0.32 MB.** toml_edit +0.12, hashbrown +0.07,
  serde_json +0.06, and clap +0.05, new on the web: packages parse their own
  flags (`flint_audio::VolumeArgs`), and the web player links them too.
- **Data: +1.09 MB.** Files compiled in (the WGSL, schemas and looks whose
  bytes appear whole in the data section) went from 0.59 to 0.80 MB; the rest
  is the strings, tables and vtables of the code above.

**How it was measured.** trunk's `.wasm` has no names, so the attribution
builds run cargo's output through the same two tools by hand, keeping them.
Stripped, such a build is within 0.3% of trunk's file; the sizes and gzip
numbers above are trunk's own. From `crates/flint-player` after `trunk build --release
--cargo-profile web-release`, with both tools from trunk's cache
(`%LOCALAPPDATA%/trunkrs/trunk/cache`):

```bash
wasm-bindgen --target web --keep-debug --out-dir named \
    ../../target/wasm32-unknown-unknown/web-release/flint-web.wasm
wasm-opt -Oz -g --enable-bulk-memory --enable-nontrapping-float-to-int \
    --enable-sign-ext --enable-mutable-globals --enable-simd \
    --enable-reference-types --enable-multivalue \
    -o named/named.wasm named/flint-web_bg.wasm
python ../../tools/web-perf/wasm_crates.py old/named.wasm named/named.wasm --groups
python ../../tools/web-perf/wasm_crates.py old/named.wasm named/named.wasm --top 40
python ../../tools/web-perf/wasm_crates.py named/named.wasm --grep 'ScriptModule>::declare'
```

The old tree builds in a folder of its own with its own `target/`
(`git archive 868d6c84 | tar -x -C <dir>`), about 5 minutes cold each.

### Media beside the page (#436)

The showcase film is not part of the wasm or any bundle, so the 4 MB gzip
line above doesn't count it. It is a click-to-play film on the Flint page,
loaded on its own (`preload="none"` with its poster), and these are its
sizes, recorded so the next cut can be held to them. The storyboard
(`flint-examples/film/storyboard.md`, "The 16:9 cut") has the whole table.

| File | Size | |
|---|---|---|
| `many-hands-web.mp4` (1920x1080, 30 fps, H.264 crf 32, 2:06) | 36.4 MB | 2.3 Mbit/s |
| `many-hands-web.webm` (the same, VP9 two-pass at 2.1 Mbit/s) | 33.1 MB | 2.1 Mbit/s |
| `many-hands-poster.jpg` (1920x1080) | 0.23 MB | |

ASCII glyphs are fine detail in every frame and cost bits accordingly: the
same cut at crf 27 and 60 fps was 80 MB, and 720p blurs 8-point cells into
texture. The Flint page's current hero films are 1 to 6 MB; this one is
for watching, not for a looping hero.

### The trims (#123)

The `opt-level = "z"` here is history: the build is for speed now
([Speed over size](#speed-over-size)). The other trims still ship.

Each row adds one lever to the row above it. `flint-web` as
play.yml builds it (trunk 0.21.14, its `wasm-opt -Oz`), gzip -9 of the
`.wasm`:

| Build | `.wasm` | gzip -9 | Saved (gzip) |
|---|---|---|---|
| `--release` (the site before #123) | 14.23 MB | 5.09 MB | |
| `web-release`: `opt-level = "s"`, fat LTO, 1 codegen unit, abort | 9.76 MB | 3.83 MB | 1.26 MB |
| `web-release` with `opt-level = "z"` instead | 8.25 MB | 3.43 MB | 1.66 MB |
| + `image` with PNG, JPEG and HDR only | 7.45 MB | 3.15 MB | 0.28 MB |
| + rhai `no_optimize` | 7.40 MB | 3.14 MB | 0.02 MB |
| + rhai `no_custom_syntax` | 7.39 MB | 3.13 MB | 0.00 MB |
| + rhai `only_i64` (**what the site ships**) | 7.28 MB | 3.11 MB | 0.02 MB |

**3.11 MB gzipped, 39% under the 5.09 MB the site served.** The profile does
most of it: fat LTO and one codegen unit let the linker drop what the
per-crate builds kept. Where it lives:

- **`[profile.web-release]`** in the workspace `Cargo.toml`. play.yml builds
  with `trunk build --release --cargo-profile web-release`. Desktop
  `--release` is untouched. The build is slower: about 5 minutes from cold
  on a desktop, against under 3.
- **`panic = "abort"` still shows the panic.** `console_error_panic_hook`
  runs before the abort. A forged bundle that panics in `Bundle::slice` logs
  `panicked at crates\flint-core\src\bundle.rs:292:20: range start index …`,
  then `RuntimeError: unreachable`.
- **`image`** is `default-features = false` with `png`, `jpeg` and `hdr` in
  the workspace (HDR because skybox panoramas can be `.hdr`).
  `flint-render` adds image's `default` back under
  `cfg(not(target_arch = "wasm32"))`, so every desktop binary decodes what it
  did before. The web drops exr, tiff, webp, avif (ravif/rav1e), gif, qoi and
  the rest. JPEG stays because glTF textures can be JPEG.
- **rhai's three features** are a wasm-only dependency of `flint-script`.
  None of them changes what a Flint script means. Flint registers no custom
  syntax, never sets an optimization level, and passes scripts `i64` and
  `f64` only. flint-script's 111 tests pass with all three on, and Float
  played a whole day with them. Together they save 0.15 MB of `.wasm` but
  only 0.04 MB gzipped, so drop one if a game ever needs it.

**What `z` costs at run time.** In headless Chrome, Float played a 14-minute
day on the shipped build at 16.67 ms a frame every minute (p99 16.8 ms), with
no console errors, the same as `--release`. The one CPU cost that shows is
kira's mix: 3.67 ms per 46 ms buffer on `--release`, 3.94 to 4.01 ms on
`web-release`, with no late buffers in any run. The first `web-release` day
fell to 37 to 65 ms a frame from minute 9 on. Two later runs (a full day, and
one to minute 10 with a CPU profile) held 60 fps throughout. The profile
showed no Rust function above 2.5% of the main thread, and that day's audio
was never late either. So it looks like load from elsewhere on the machine,
but #120's perf overlay is the place to watch for it. If decoding or mixing
ever needs the speed back, `[profile.web-release.package.<crate>]
opt-level = 3` raises one crate without giving back the rest.

Not trimmed:

- **flint_procgen is reachable on the web.** Scene loading resolves
  `model.asset` and texture names through `ProcGenResolver` into meshes and
  textures. Since #754 it is flint-player's `procgen` feature, and a game
  that uses none can leave it out: [Features](#features-754) has the sizes.
- **exr** was reachable only through image's default formats. It's gone now.

3.1 MB gzipped is in the range of other WebGPU game demos. Float's 10 MB of
data, most of it music, now costs three times what the engine does.

### Features (#754)

The player's optional parts are Cargo features since #754 (ADR 0117 decision
6): `music`, `rhythm`, `procgen`, `living`, beside `debug-hud`, `audio` and
`gamepad`, all on by default. The site keeps the defaults, so its wasm is the
size it was. A game that leaves parts out ships less. trunk 0.21.14 with its
`wasm-opt -Oz`, `trunk build --release --cargo-profile web-release` plus the
feature flags, gzip -9 of the page's `.wasm`, 2026-11-12:

| Build | `.wasm` | gzip -9 | Saved (gzip) |
|---|---|---|---|
| main before #754 (`8e3d930f`), default features | 12.33 MB | 4.70 MB | |
| after #754, default features | 12.33 MB | 4.70 MB | 0.00 MB |
| `--no-default-features --features audio,gamepad,debug-hud` (no music, rhythm, procgen, living) | 11.23 MB | 4.28 MB | 0.42 MB |
| `--no-default-features` (and no sound card, pads or debug panels) | 10.92 MB | 4.14 MB | 0.56 MB |

- **The default build is over the 4 MB line again.** #137 shipped 3.64 MB;
  the engine has grown by 1.06 MB gzipped since, with no new lever. The
  features don't bring it back under on their own: with every default off
  it is 4.14 MB.
- **The music, the rhythm game, procgen and living props are 0.42 MB** of
  the gzipped wasm together (1.10 MB before gzip). Each alone wasn't
  measured.
- `trunk build --no-default-features --features ...` passes the flags to
  cargo; `index.html` names no features, so the page is the same.

### Built for speed (#137)

The list of hot crates is history too: [every crate](#speed-over-size) is at
`opt-level = 3`. SIMD still ships.

#123 built the whole wasm for size. On a phone, that slows exactly the loops
a CPU-bound frame spends its time in. Two levers buy some of the speed back:

- **wasm SIMD**: `-C target-feature=+simd128` for `wasm32-unknown-unknown` in
  `.cargo/config.toml`. Every WebGPU browser runs it. glam's `Vec4`, `Quat`
  and `Mat4` switch to `v128` lanes under it. It also reaches the
  AudioWorklet's wasm, which the same target builds.
- **`opt-level = 3` for the hot crates**: `[profile.web-release.package.*]`
  for rhai, flint-script, flint-render, wgpu, glam, kira, cpal,
  symphonia-core, symphonia-codec-vorbis and flint-audio. The rest of the
  wasm stays at `z`. The overrides survive fat LTO, because LLVM keeps each
  function's `optsize`/`minsize` attributes when the modules merge.

Sizes (trunk 0.21.14, its `wasm-opt`, gzip -9 of the page's `.wasm`; the
worklet's wasm adds 0.07 MB either way):

| Build | `.wasm` | gzip -9 | |
|---|---|---|---|
| main before #137 (opt `z`, no SIMD) | 7.48 MB | 3.19 MB | |
| + SIMD | | 3.11 MB (measured before #136, against 3.13) | smaller |
| + SIMD, hot crates at `s` | | 3.30 MB (before #136) | not measured on the phone |
| **+ SIMD, hot crates at `3`** (what ships) | 9.10 MB | **3.64 MB** | |
| + flint-player, the ECS, runtime, animation, particles, core at `3` | 10.94 MB | 4.12 MB | over the 4 MB line |
| everything at `3` | | 4.38 MB (before #136) | over the line |
| what ships, with `wasm-opt -O3` instead of `-Oz` | 9.32 MB | 3.64 MB | no faster (below) |

**On the phone.** Pixel 8 Pro, Chrome 156, Float, `?perf=1`, served from
`trunk build` output over `adb reverse`. Each run lasts 90 s from Begin, and
the perf windows are averaged from 40 s on. Builds alternate, with a cooldown
before each run until the skin temperature stops falling. On USB power the
phone rests at 39 °C skin, thermal status 1, and no lower. The phone is shared
through `.pixel-lock` with the other sessions profiling it, so no other game
tab was open during a run.

| ms a frame (mean of runs) | main | SIMD + hot crates at 3 | Change |
|---|---|---|---|
| CPU | 17.66 (17.14, 18.17) | 15.94 (16.06, 15.54, 16.23) | **−10%** |
| scripts | 6.84 | 5.46 | **−20%** |
| render | 4.81 | 4.79 | 0 |
| sync | 2.86 | 2.69 | −6% |
| anim/fx | 1.48 | 1.38 | −7% |
| frame p50 | 33.3 | 33.3 | held at 30 fps (#140) |

- **Scripts are where it pays.** rhai's interpreter loop is the hottest code
  the main thread runs, and `z` had made it a fifth slower.
- **Render doesn't move.** After #139 its 4.8 ms is mostly WebGPU calls across
  the JS boundary, not Rust.
- **The frame target (20% less CPU) wasn't reached.** When #137 was written,
  the mix ran on the main thread, and the audio target counted on it. #136
  moved the mix into an AudioWorklet that is already built at `opt-level = 3`,
  and #138 made it cheaper, so the main thread no longer pays for it. What's
  left is about a third scripts. 10% of the frame and 20% of the scripts is
  what the build alone can give.
- **Widening the list costs too much.** Adding the player and ECS crates goes
  past 4 MB. `wasm-opt -O3` instead of `-Oz` changed neither the size nor the
  speed: 16.26 ms CPU over two runs against 15.94, so the page keeps `-Oz`.

### Speed over size

Since 2026-12-03 `web-release` is `opt-level = 3` and the page's `wasm-opt`
is `-O3`. The size-first profile (#123) kept every crate not on #137's list at
`z`, physics among them, to hold a 4 MB gzip line the build had already passed
(6.6 MB). Chris chose speed as the default: games are CPU-bound, and players
are used to loading bars.

Flint Kart, Oval Plus, six karts on the vehicle package, at `025f8843`: headless
Chrome 158, Intel xe-lpg, 1280x720 window, `?perf=1` averaged over 10 s windows
at 20, 31 and 42 s, three runs a build, interleaved. Each range is the
averages of those three windows. Gzip is the default level in this table and
-9 above.

| Build | Physics a step | Mean frame | `.wasm` | gzip |
|---|---|---|---|---|
| `z`, #137's crates at 3 (before) | 10.7-12.2 ms | 52-69 ms | 17.33 MB | 6.64 MB |
| + rapier3d, parry3d, nalgebra, simba, flint-physics, flint-vehicle at 3 | 1.7-1.8 ms | 16 ms | 18.21 MB | 6.91 MB |
| **everything at 3, `wasm-opt -O3`** (what ships) | 1.6-2.0 ms | 15-16 ms | 24.68 MB | 8.49 MB |

- **The frames compound it.** Physics steps 60 times a second of play, so a
  frame that takes 60 ms runs about four steps, which makes it slower again.
  The old build's Auto quality fell to Low in the logs read and stayed there.
- **Only physics moved.** The other nine games of play.chaps.dev ran the two
  builds on one host, one run each, with no script errors or failed requests,
  and no game faster or slower throughout. Single windows differed by up to
  about 8% either way, with nothing to say that isn't noise. So everything at
  3 buys Flint Kart nothing that the six physics crates didn't; it is here
  as the default, so the next hot crate isn't found by a player.
- **What it costs is 1.8 MB gzipped**, on every first visit. Start-up wasn't
  measured, nor a phone, where compiling a larger wasm takes longer.
- **A crate that isn't hot can go back** to `z` with
  `[profile.web-release.package.<crate>] opt-level = "z"`.
