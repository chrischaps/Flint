//! Flint in a browser (#94; async startup #99, bundles #98, docs/design/web.md).
//!
//! The web twin of `main.rs`. Arguments come from the page's query string
//! instead of clap, and the player starts with winit's `spawn_app` instead of
//! the blocking `run_app`. `PlayerApp` then asks for its GPU device without
//! blocking (`player_app/web_startup.rs`) and finishes starting up when it
//! lands.
//!
//! A game arrives as a bundle (`flint bundle`, `flint_core::bundle`): the
//! page fetches it with a progress bar, installs its files as the vfs, and
//! loads the scene the manifest names, exactly as the desktop reads a game
//! folder. Its late bundles (audio) are fetched once the player is handed to
//! the browser; when one lands the vfs grows and the player loads the sounds
//! it couldn't find at start.
//!
//! Query string (all optional). The options the desktop shares are read by
//! `flint_player::PlayOptions::from_query` (#1142), with the desktop's
//! readers; a value that doesn't read is a console warning and the default
//! plays:
//!   game=<id>       a game `flint export web` packed (#103, #106): the bundle
//!                   at games/<id>/<id>.flintpack
//!   bundle=<url>    a .flintpack, relative to the page (wins over game)
//!   scene=<path>    with bundle: a scene inside it instead of the manifest's;
//!                   without: a scene TOML fetched from <url> (default: the
//!                   first-light demo, which needs no other files)
//!   msaa=1|4        scene-pass MSAA (ADR 0058)
//!   scale=<f>|auto  the 3D scene's render scale (#122). By default it is
//!                   drawn at no more than DPR 1.5 (`WEB_DPR_CAP`) and the
//!                   HUD at the full DPR; a number from 0.25 to 1 draws at
//!                   that scale instead, whatever the DPR (`scale=1` is
//!                   native); `auto` keeps the cap and steps under it when
//!                   frames run over budget for seconds
//!   quality=k=v,... quality settings over msaa and scale (FlintKart#55), as
//!                   flint-player's --quality: `quality=shadow_cascades=1,ssao=0`
//!                   (comma-separated; scripts change them with set_quality)
//!   style=<word>    a style over the scene's post-processing, as
//!                   flint-player's --style (#328): `style=ascii:cell=12`;
//!                   repeat the key for more (`style=ascii&style=invert`),
//!                   kept through scene transitions
//!   width=, height= fix the canvas to this many CSS pixels instead of the page
//!   hdr_output=on   an HDR canvas (#1356: `rgba16float` with extended tone
//!                   mapping) where the browser offers one and the display
//!                   is HDR; Chrome does, Firefox 159 doesn't (`force` skips
//!                   the display check)
//!   frame_step=<s>  step game time exactly s per frame (`--frame-step`)
//!   seed=<n>        seed scripts' random() (`--seed`, #635); frame_step
//!                   seeds it too, as the player's --frame-step does
//!   hold_at=<s>     stop game time at s seconds, for a screenshot of an
//!                   exact moment (with frame_step; `PlayerApp::hold_at`)
//!   perf=1|cpu      the perf readout in a corner (#120): frame times over
//!                   the last 10 s, each phase's CPU time, each pass's GPU
//!                   time where the adapter has timestamp-query (`cpu`
//!                   leaves GPU timing off), and a line to copy
//!   scissor=0       per-entity styles draw their whole frame instead of
//!                   only their entities' (`FLINT_STYLE_SCISSOR=0`), to
//!                   measure what the scissor saves (#385, #538)
//!   fps=30|60|auto|native  which refreshes are drawn (#140). A rate is
//!                   drawn as a whole number of refreshes (30 is every
//!                   other at 60 Hz, every fourth at 120); `auto` draws
//!                   every refresh while the frames hold it and drops to
//!                   the rate they do hold when they don't; `native` draws
//!                   every refresh unpaced. Default: `auto` where the
//!                   primary pointer is a finger, `native` elsewhere
//!   begin=auto      lift the Begin gate as soon as it's ready, with no
//!                   click (#381): for a measuring driver (tools/web-perf).
//!                   With no gesture the browser refuses the pointer lock,
//!                   and sound starts only where autoplay is allowed
//!   loop=poll       run winit's loop flat out (`ControlFlow::Poll`), as
//!                   before #121, to compare against; the default draws once
//!                   per `requestAnimationFrame`
//!   scope_bench=1   in a build with the scope recorder (`--features trace`),
//!                   time a scope at start, before the game plays
//!                   (`flint_core::profile::cost`, #1266): the line goes to
//!                   the console and the numbers to `window.flintScopeCost`,
//!                   which `tools/web-perf/run.mjs` keeps. The page then
//!                   plays without the recorder, since the bench's records
//!                   would fill its ring
//!
//! Build and serve from `crates/flint-player`:
//!   trunk serve            # http://127.0.0.1:8080
//!   trunk build --release  # dist/, wasm-opt -Oz applied

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    eprintln!("flint-web is the browser entry; run `trunk serve` in crates/flint-player");
}

#[cfg(target_arch = "wasm32")]
fn main() {
    // The launcher (ADR 0137 decision 5, #1552): every package this build
    // has, as the desktop player's stock list (a game's own list on the web
    // is Phase 3, #1537)
    flint_player::packages::launch(&flint_player::packages::stock());
    web::run();
}

#[cfg(target_arch = "wasm32")]
mod web {
    use flint_core::bundle::{self, Bundle, LateBundle};
    use flint_core::vfs::{self, MemorySource};
    use flint_ecs::FlintWorld;
    use flint_player::{PlayOptions, PlayerApp, Query, WEB_CANVAS_ID};
    use flint_scene::SceneFile;
    use flint_schema::SchemaRegistry;
    use std::sync::Arc;
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;
    use winit::event_loop::{ControlFlow, EventLoop};
    use winit::platform::web::EventLoopExtWebSys;

    mod engine_schemas {
        include!(concat!(env!("OUT_DIR"), "/engine_schemas.rs"));
    }

    /// The scene a bare page plays, copied next to it by trunk (index.html).
    const DEFAULT_SCENE: &str = "scenes/web_first_light.scene.toml";

    /// What `main.rs` takes from clap, read from the query string: the
    /// options every host shares (`flint_player::PlayOptions`, #1142) and
    /// the page's own keys.
    struct WebArgs {
        /// msaa, scale, quality, style, touch, frame_step, seed, hold_at,
        /// fps, perf, mix, hdr_output, skip_pass and repeat_pass
        options: PlayOptions,
        /// The values that didn't read, each a console warning
        problems: Vec<String>,
        bundle: Option<String>,
        scene: Option<String>,
        size: Option<(u32, u32)>,
        /// `loop=poll`: the old flat-out loop, for comparison (#121).
        poll: bool,
        /// `begin=auto`: lift the gate without a click (#381).
        begin_auto: bool,
        /// `gpu_labels=1|groups|0`: name the frame for a GPU debugger, as
        /// `FLINT_GPU_LABELS` does natively (#1083); none by default, so a
        /// frame makes no WebGPU call more.
        gpu_labels: Option<flint_render::gpu_labels::GpuLabels>,
        /// `scissor=0`: per-entity styles draw their whole frame, as
        /// `FLINT_STYLE_SCISSOR=0` does natively, to measure what the
        /// scissor saves in a browser (#538).
        scissor: Option<bool>,
        /// `scope_bench=1`: time a scope before the game plays (#1266).
        scope_bench: bool,
    }

    impl WebArgs {
        fn from_query() -> Self {
            let search = web_sys::window()
                .and_then(|w| w.location().search().ok())
                .unwrap_or_default();
            let query = Query::parse(&search);
            let (mut options, problems) = PlayOptions::from_query(&query);
            // `fps=` unsaid: every refresh paced on a phone, unpaced elsewhere
            options.frame_rate.get_or_insert_with(|| {
                if flint_player::web_coarse_pointer() {
                    flint_player::FrameRateSetting::Auto
                } else {
                    flint_player::FrameRateSetting::Native
                }
            });
            let get = |key: &str| query.get(key).filter(|v| !v.is_empty());
            let num = |key: &str| get(key).and_then(|v| v.parse::<u32>().ok());
            Self {
                options,
                problems,
                bundle: get("bundle")
                    .map(str::to_string)
                    .or_else(|| get("game").and_then(game_bundle)),
                scene: get("scene").map(str::to_string),
                size: num("width").zip(num("height")),
                poll: query.get("loop") == Some("poll"),
                begin_auto: query.get("begin") == Some("auto"),
                gpu_labels: flint_render::gpu_labels::GpuLabels::parse(query.get("gpu_labels")),
                scissor: query.get("scissor").map(|v| v != "0"),
                scope_bench: get("scope_bench").is_some_and(|v| v != "0"),
            }
        }
    }

    /// Where `flint export web` keeps a game's bundle (#106; play.chaps.dev's
    /// build, chrischaps/play.chaps.dev, packs each one there). An id is a bundle name: lowercase letters,
    /// digits, `-` and `_`, so a query can't point outside `games/`.
    fn game_bundle(id: &str) -> Option<String> {
        let ok = !id.is_empty()
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
        ok.then(|| format!("games/{id}/{id}.flintpack"))
    }

    pub fn run() {
        console_error_panic_hook::set_once();
        tracing_wasm::set_as_global_default_with_config(
            tracing_wasm::WASMLayerConfigBuilder::new()
                .set_max_level(tracing::Level::INFO)
                .build(),
        );
        wasm_bindgen_futures::spawn_local(async {
            if let Err(e) = start().await {
                status(&format!("couldn't start: {e}"));
                web_sys::console::error_1(&format!("[flint-web] {e}").into());
            }
        });
    }

    /// A scene ready to play: the world, its file, its path and the schema
    /// directories transitions reload from.
    struct Loaded {
        world: FlintWorld,
        scene_file: SceneFile,
        scene_path: String,
        schemas: flint_core::project::SchemaDirs,
        /// What the scene was loaded with: the compiled-in engine schemas
        /// under the bundle's. The player keeps it for transitions (#683).
        registry: SchemaRegistry,
    }

    async fn start() -> Result<(), String> {
        let args = WebArgs::from_query();
        // A value that doesn't read is said and played without: a page has
        // no command line to refuse it to (#1142)
        for problem in &args.problems {
            web_sys::console::warn_1(&format!("[flint-web] ?{problem}").into());
        }
        // `?perf=1`: the start-up's load report (#1092), from the page's
        // first line here to the first frame, printed to the console. The
        // fetches and the device's promise are waits no stage names.
        if args.options.perf.is_some() {
            flint_core::load_report::begin(flint_core::load_report::LoadKind::Start, "");
        }
        // Before the renderer reads it
        if let Some(level) = args.gpu_labels {
            flint_render::gpu_labels::set_level(level);
        }
        if let Some(on) = args.scissor {
            flint_render::stylize::set_scissor_enabled(on);
        }
        if let Some((w, h)) = args.size {
            fix_canvas_size(w, h);
        }

        let mut late = Vec::new();
        let loaded = match &args.bundle {
            Some(url) => {
                let (loaded, source, parts) = load_bundle(url, args.scene.as_deref()).await?;
                late.push((source, parts, absolute_url(url)?));
                loaded
            }
            None => load_scene_url(args.scene.as_deref().unwrap_or(DEFAULT_SCENE)).await?,
        };
        tracing::info!(
            "[flint-web] scene {:?}: {} entities",
            loaded.scene_file.scene.name,
            loaded.world.entity_count()
        );
        // The page may have named the game already (play.chaps.dev's
        // doorway, from games.json); the scene's own name is the fallback.
        let title = page_text("gate-title").unwrap_or_else(|| loaded.scene_file.scene.name.clone());
        let line = page_text("gate-line").or_else(|| loaded.scene_file.scene.description.clone());
        status(&title);

        let event_loop = EventLoop::new().map_err(|e| format!("event loop: {e}"))?;
        // Draw once per requestAnimationFrame: `about_to_wait` asks for a
        // redraw, winit waits for the browser's next frame, and the main
        // thread sleeps in between. Poll queued a new task as soon as the
        // last one ended, so the thread never went idle; Chrome still ran
        // its frames, but Firefox starved its own refresh driver and showed
        // one frame in five, with stalls of seconds and broken sound (#121,
        // docs/design/web.md).
        event_loop.set_control_flow(if args.poll {
            ControlFlow::Poll
        } else {
            ControlFlow::Wait
        });
        let mut app = PlayerApp::new(
            loaded.world,
            loaded.scene_path,
            false,
            None,
            loaded.scene_file.scene.input_config.clone(),
        );
        // Msaa, scale, quality, styles, touch, frame step and seed, hold,
        // fps, perf and the mix: the same call as the desktop's flags (#1142).
        // A style word the scene's user styles don't know yet is a console
        // warning at init, once they register (#274)
        let perf = args.options.perf.is_some();
        args.options.apply(&mut app);
        // `?scope_bench=1`: what a scope costs in this browser (#1266),
        // before anything plays. Otherwise the scope recorder's look-back,
        // which the readout's Save trace downloads (#1097), in a build that
        // has the recorder
        if args.scope_bench {
            scope_bench();
        } else if perf && flint_core::profile::COMPILED_IN {
            app.trace_scopes(flint_player::TraceSetup::default());
        }
        app.apply_scene_settings(&loaded.scene_file);
        app.set_schemas(loaded.registry, loaded.schemas);
        app.set_event_proxy(event_loop.create_proxy());
        // Returns at once: the browser drives the loop from here on.
        event_loop.spawn_app(app);
        // Begin waits for the first frames: the browser builds their
        // pipelines, and the page gets no frame for seconds meanwhile, in
        // Firefox and Chrome alike (#1349). Behind the gate that costs nothing.
        let line = line.unwrap_or_default();
        let auto = args.begin_auto;
        let gate_title = title.clone();
        flint_player::web_when_first_frames_shown(move |shown| match shown {
            Ok(()) => open_gate(&gate_title, &line, auto),
            Err(e) => status(&format!("couldn't start: {e}")),
        });

        for (source, parts, base) in late {
            fetch_late_bundles(source, parts, base, title.clone());
        }
        Ok(())
    }

    /// Time a scope here (`flint_core::profile::cost`, ADR 0128's table
    /// measured in the browser, #1266): the line to the console, the
    /// numbers and whether the page is cross-origin isolated (which decides
    /// how coarse `performance.now()` is) to `window.flintScopeCost`.
    fn scope_bench() {
        let Some(cost) = flint_core::profile::cost::measure(100.0, 5) else {
            web_sys::console::warn_1(
                &"[flint-web] ?scope_bench: this build has no scope recorder (trunk build --features trace)".into(),
            );
            return;
        };
        let Some(window) = web_sys::window() else {
            return;
        };
        let isolated = js_sys::Reflect::get(&window, &"crossOriginIsolated".into())
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let line = format!(
            "[flint-web] scope bench ({}cross-origin isolated): {}",
            if isolated { "" } else { "not " },
            cost.line()
        );
        web_sys::console::info_1(&line.into());
        let mut json = serde_json::to_value(&cost).unwrap_or_default();
        if let Some(map) = json.as_object_mut() {
            map.insert("cross_origin_isolated".into(), isolated.into());
            map.insert("line".into(), cost.line().into());
        }
        if let Ok(value) = js_sys::JSON::parse(&json.to_string()) {
            let _ = js_sys::Reflect::set(&window, &"flintScopeCost".into(), &value);
        }
    }

    /// Fetch the main bundle, make it the file system, and load its scene.
    /// Returns the scene, the installed files (late bundles add to them) and
    /// the late bundles still to fetch.
    async fn load_bundle(
        url: &str,
        scene_override: Option<&str>,
    ) -> Result<(Loaded, MemorySource, Vec<LateBundle>), String> {
        let bytes = fetch_bytes(url, |got, total| {
            progress(url_name(url), got, total);
        })
        .await?;
        let bundle = Bundle::parse(bytes).map_err(|e| format!("{url}: {e}"))?;
        let manifest = bundle.manifest.clone();
        tracing::info!(
            "[flint-web] bundle {}: {} files, {:.2} MB",
            manifest.name,
            manifest.files.len(),
            bundle.len() as f64 / 1e6
        );
        let source = bundle.to_memory_source();
        drop(bundle);
        vfs::install(Arc::new(source.clone()));

        let scene_path = scene_override
            .map(str::to_string)
            .or(manifest.scene.clone())
            .ok_or_else(|| format!("{url} names no scene; add ?scene="))?;

        // The engine's schemas are compiled in; the bundle's own (its engine
        // subtree's, then the game's) load over them, as `--schemas` does.
        let mut registry = engine_registry()?;
        // Only the packages this player has (#1529): a bundle may pack
        // one the build or the launcher left out
        let schemas =
            flint_player::packages::built_schema_dirs(flint_core::project::host_schema_dirs(
                &manifest.schemas,
                Some(std::path::Path::new(&scene_path)),
            ));
        for dir in &schemas.dirs {
            registry
                .load_directory(dir)
                .map_err(|e| format!("schemas {}: {e}", dir.display()))?;
        }
        // What it lacks is the player's line to name (#1601)
        flint_player::packages::mark_built_without(&mut registry);

        status(&format!("loading {scene_path}"));
        let (world, mut scene_file) = flint_scene::load_scene(&scene_path, &registry)
            .map_err(|e| format!("{scene_path}: {e}"))?;
        flint_player::settle_scene(&mut scene_file, std::path::Path::new(&scene_path))
            .map_err(|e| e.to_string())?;
        Ok((
            Loaded {
                world,
                scene_file,
                scene_path,
                schemas,
                registry,
            },
            source,
            manifest.late,
        ))
    }

    /// No bundle: one scene TOML by URL, made of the engine's own geometry.
    async fn load_scene_url(url: &str) -> Result<Loaded, String> {
        let registry = engine_registry()?;
        status(&format!("loading {url}"));
        let text = fetch_text(url).await?;
        let (world, scene_file) =
            flint_scene::load_scene_string(&text, &registry).map_err(|e| format!("{url}: {e}"))?;
        Ok(Loaded {
            world,
            scene_file,
            scene_path: url.to_string(),
            schemas: Default::default(),
            registry,
        })
    }

    /// Fetch the late bundles one after another, each growing the vfs when
    /// it lands. The player notices (`vfs::generation`) and loads the audio.
    fn fetch_late_bundles(
        mut source: MemorySource,
        parts: Vec<LateBundle>,
        base: String,
        title: String,
    ) {
        if parts.is_empty() {
            hide_progress();
            return;
        }
        wasm_bindgen_futures::spawn_local(async move {
            for part in parts {
                let url = match web_sys::Url::new_with_base(&part.url, &base) {
                    Ok(u) => u.href(),
                    Err(_) => part.url.clone(),
                };
                let label = part.part.clone();
                let result = fetch_bytes(&url, |got, total| {
                    progress(&label, got, total.or(Some(part.size as usize)));
                })
                .await
                .and_then(|bytes| Bundle::parse(bytes).map_err(|e| e.to_string()));
                match result {
                    Ok(bundle) => {
                        tracing::info!(
                            "[flint-web] late bundle {}: {} files, {:.2} MB",
                            bundle.manifest.part,
                            bundle.manifest.files.len(),
                            bundle.len() as f64 / 1e6
                        );
                        bundle.insert_into(&mut source);
                        vfs::install(Arc::new(source.clone()));
                    }
                    Err(e) => {
                        web_sys::console::warn_1(&format!("[flint-web] {url}: {e}").into());
                    }
                }
            }
            status(&title);
            hide_progress();
        });
    }

    fn engine_registry() -> Result<SchemaRegistry, String> {
        let mut registry = SchemaRegistry::new();
        // The kernel's, then each package's the run has (#1529): the build
        // carries only its packages', and a launcher may list fewer. A
        // package's part with another (#1863) is under `<name>+<other>`:
        // it loads when the run has both
        let ours = |package: &&(&str, &str)| {
            package
                .0
                .split('+')
                .all(|name| !flint_player::packages::lacks(name))
        };
        for (_, toml) in engine_schemas::COMPONENTS.iter().filter(ours) {
            registry
                .load_component_string(toml)
                .map_err(|e| format!("engine component schema: {e}"))?;
        }
        for (_, toml) in engine_schemas::ARCHETYPES.iter().filter(ours) {
            registry
                .load_archetype_string(toml)
                .map_err(|e| format!("engine archetype schema: {e}"))?;
        }
        for (_, toml) in engine_schemas::SCENE.iter().filter(ours) {
            registry
                .load_table_string(toml)
                .map_err(|e| format!("engine scene-table schema: {e}"))?;
        }
        Ok(registry)
    }

    async fn fetch_response(url: &str) -> Result<web_sys::Response, String> {
        let js = |e: wasm_bindgen::JsValue| format!("{url}: {e:?}");
        let window = web_sys::window().ok_or("no window")?;
        let response: web_sys::Response = JsFuture::from(window.fetch_with_str(url))
            .await
            .map_err(js)?
            .dyn_into()
            .map_err(js)?;
        if !response.ok() {
            return Err(format!("{url}: HTTP {}", response.status()));
        }
        Ok(response)
    }

    async fn fetch_text(url: &str) -> Result<String, String> {
        let js = |e: wasm_bindgen::JsValue| format!("{url}: {e:?}");
        let response = fetch_response(url).await?;
        JsFuture::from(response.text().map_err(js)?)
            .await
            .map_err(js)?
            .as_string()
            .ok_or_else(|| format!("{url}: not text"))
    }

    /// Fetch a bundle chunk by chunk, reporting `(bytes so far, whole size)`.
    /// The size comes from the bundle's own header once it has arrived, not
    /// Content-Length, which is the compressed size when the host gzips.
    async fn fetch_bytes(
        url: &str,
        mut report: impl FnMut(usize, Option<usize>),
    ) -> Result<Vec<u8>, String> {
        let js = |e: wasm_bindgen::JsValue| format!("{url}: {e:?}");
        let response = fetch_response(url).await?;
        let body = response.body().ok_or_else(|| format!("{url}: no body"))?;
        let reader: web_sys::ReadableStreamDefaultReader = body.get_reader().unchecked_into();
        let mut bytes = Vec::new();
        let mut total = None;
        report(0, None);
        loop {
            let chunk = JsFuture::from(reader.read()).await.map_err(js)?;
            let done = js_sys::Reflect::get(&chunk, &"done".into())
                .map(|v| v.is_truthy())
                .unwrap_or(true);
            if done {
                break;
            }
            let value: js_sys::Uint8Array = js_sys::Reflect::get(&chunk, &"value".into())
                .map_err(js)?
                .unchecked_into();
            let start = bytes.len();
            bytes.resize(start + value.length() as usize, 0);
            value.copy_to(&mut bytes[start..]);
            if total.is_none() {
                total = bundle::total_len(&bytes).map_err(|e| format!("{url}: {e}"))?;
                if let Some(t) = total {
                    bytes.reserve(t.saturating_sub(bytes.len()));
                }
            }
            report(bytes.len(), total);
        }
        Ok(bytes)
    }

    /// The bundle's URL made absolute, so late bundles resolve beside it.
    fn absolute_url(url: &str) -> Result<String, String> {
        let page = web_sys::window()
            .and_then(|w| w.location().href().ok())
            .ok_or("no page URL")?;
        web_sys::Url::new_with_base(url, &page)
            .map(|u| u.href())
            .map_err(|e| format!("{url}: {e:?}"))
    }

    fn url_name(url: &str) -> &str {
        url.rsplit('/').next().unwrap_or(url)
    }

    fn element(id: &str) -> Option<web_sys::Element> {
        web_sys::window()?.document()?.get_element_by_id(id)
    }

    /// An element's text, if the page has filled it in.
    fn page_text(id: &str) -> Option<String> {
        element(id)?.text_content().filter(|t| !t.trim().is_empty())
    }

    fn fix_canvas_size(width: u32, height: u32) {
        if let Some(canvas) = element(WEB_CANVAS_ID) {
            let style = format!("width: {width}px !important; height: {height}px !important;");
            let _ = canvas.set_attribute("style", &style);
        }
    }

    /// The small line under the wordmark: what's loading, or what failed.
    fn status(text: &str) {
        if let Some(el) = element("status") {
            el.set_text_content(Some(text));
        }
    }

    /// The bar under the wordmark and its line: "float.flintpack 1.8 / 3.7 MB".
    fn progress(label: &str, got: usize, total: Option<usize>) {
        let mb = |b: usize| b as f64 / 1e6;
        let text = match total {
            Some(t) => format!("{label}  {:.1} / {:.1} MB", mb(got), mb(t)),
            None => format!("{label}  {:.1} MB", mb(got)),
        };
        status(&text);
        if let Some(bar) = element("progress") {
            let _ = bar.set_attribute("data-active", "");
            let fraction = total.map(|t| got as f64 / t.max(1) as f64).unwrap_or(0.0);
            let _ = bar.set_attribute("style", &format!("--p: {:.4}", fraction.min(1.0)));
        }
    }

    /// The Begin gate (#102). The world is already running behind it,
    /// silent. Its click is the gesture a browser asks for: it locks the
    /// pointer and starts the sound (`flint_player::web_begin`), and the
    /// veil lifts. Afterwards a line under the world says how to take the
    /// pointer back whenever Escape has freed it.
    ///
    /// `auto` (`?begin=auto`, #381) lifts it at once, as a click would but
    /// with no gesture behind it: a measuring driver's page, whose clicks
    /// over CDP never reliably reached the button. The page's full-screen
    /// switch rides on a real click only, so it stays out of the way.
    fn open_gate(title: &str, line: &str, auto: bool) {
        use std::cell::Cell;
        use std::rc::Rc;
        use wasm_bindgen::closure::Closure;

        let (Some(gate), Some(button)) = (element("gate"), element("begin")) else {
            flint_player::web_begin();
            return;
        };
        if let Some(el) = element("gate-title") {
            el.set_text_content(Some(title));
        }
        if let Some(el) = element("gate-line") {
            el.set_text_content(Some(line));
        }
        let _ = gate.set_attribute("data-ready", "");
        if let Ok(button) = button.clone().dyn_into::<web_sys::HtmlElement>() {
            let _ = button.focus();
        }

        let begun = Rc::new(Cell::new(false));
        let on_begin = {
            let begun = begun.clone();
            Closure::<dyn FnMut()>::new(move || {
                if begun.replace(true) {
                    return;
                }
                flint_player::web_begin();
                let _ = gate.set_attribute("data-gone", "");
                if let Some(canvas) = element(flint_player::WEB_CANVAS_ID)
                    .and_then(|c| c.dyn_into::<web_sys::HtmlElement>().ok())
                {
                    let _ = canvas.focus();
                }
            })
        };
        let _ = button.add_event_listener_with_callback("click", on_begin.as_ref().unchecked_ref());
        if auto {
            let lift: &js_sys::Function = on_begin.as_ref().unchecked_ref();
            let _ = lift.call0(&wasm_bindgen::JsValue::NULL);
        }
        on_begin.forget();

        let Some(document) = web_sys::window().and_then(|w| w.document()) else {
            return;
        };
        let on_lock = {
            let document = document.clone();
            Closure::<dyn FnMut()>::new(move || {
                let Some(hint) = element("relook") else {
                    return;
                };
                if document.pointer_lock_element().is_some() || !begun.get() {
                    let _ = hint.remove_attribute("data-on");
                } else {
                    let _ = hint.set_attribute("data-on", "");
                }
            })
        };
        let _ = document.add_event_listener_with_callback(
            "pointerlockchange",
            on_lock.as_ref().unchecked_ref(),
        );
        on_lock.forget();
    }

    fn hide_progress() {
        if let Some(bar) = element("progress") {
            let _ = bar.remove_attribute("data-active");
        }
    }
}
