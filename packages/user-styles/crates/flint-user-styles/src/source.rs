//! The package's style source (#1929): what the kernel's [`StyleRegistry`]
//! asks to load a scene's `styles/*.shader.toml`, reload them, name their
//! errors and check them, in place of calling this code by name.

use crate::loading::Registry;
use crate::*;

/// The `user-styles` package's style source, which its player part
/// registers (`Registry::style_source`) and every host's base style
/// registry holds.
pub static SOURCE: UserStyles = UserStyles;

/// User-authored styles as a style source (ADR 0112, #1929).
pub struct UserStyles;

impl flint_render::stylize::StyleSource for UserStyles {
    fn for_scene(
        &self,
        from: &StyleRegistry,
        next: &mut StyleRegistry,
        scope: &AssetScope,
        messages: &mut Vec<String>,
    ) {
        Registry::for_scene(from, next, scope, messages);
    }

    fn load_file(
        &self,
        registry: &mut StyleRegistry,
        path: &Path,
        messages: &mut Vec<String>,
    ) -> Result<bool, String> {
        if !flint_render::stylize::source::is_style_file(path) {
            return Ok(false);
        }
        Registry::load_file(registry, path, messages).map(|()| true)
    }

    fn reload_changed(
        &self,
        registry: &mut StyleRegistry,
        scope: &AssetScope,
        reload: &mut Reload,
    ) {
        Registry::reload_changed(registry, scope, reload);
    }

    fn load_errors(&self, registry: &StyleRegistry) -> Vec<(String, String)> {
        Registry::load_errors(registry)
    }

    fn compile_errors(&self, registry: &StyleRegistry) -> Vec<(String, String)> {
        Registry::compile_errors(registry)
    }

    fn report_build_panic(&self, registry: &StyleRegistry, name: &str) -> bool {
        Registry::report_build_panic(registry, name)
    }

    fn poll_files_now(&self) {
        poll_files_now();
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn check_file(&self, path: &Path) -> Option<Result<Vec<String>, String>> {
        if !flint_render::stylize::source::is_style_file(path) {
            return None;
        }
        Some(check_file(path).map(|report| report.warnings))
    }

    #[cfg(target_arch = "wasm32")]
    fn check_file(&self, _path: &Path) -> Option<Result<Vec<String>, String>> {
        None
    }

    /// The guarded module of each of the style's passes that has a loop to
    /// guard (#550), beside its `.shader.toml`: what the browser builds,
    /// having no naga to guard it. A description or shader that doesn't
    /// load packs nothing (the bundle's check refused it already when a
    /// scene can see it).
    #[cfg(not(target_arch = "wasm32"))]
    fn packed_files(&self, path: &Path) -> Vec<(PathBuf, String)> {
        if !flint_render::stylize::source::is_style_file(path) {
            return Vec::new();
        }
        let Ok(style) = read_source(path) else {
            return Vec::new();
        };
        let mut made = Vec::new();
        for (i, pass) in style.passes.iter().enumerate() {
            let Ok(user) = flint_core::vfs::read_to_string(&pass.wgsl_path) else {
                continue;
            };
            if let Ok(Some((at, text))) = guarded_file(&style, i, &user) {
                made.push((at, text));
            }
        }
        made
    }

    #[cfg(target_arch = "wasm32")]
    fn packed_files(&self, _path: &Path) -> Vec<(PathBuf, String)> {
        Vec::new()
    }
}

/// `styles` with the package's source: what a test (or a host that names
/// the package, as none should) loads user styles into.
pub fn with_source(mut styles: StyleRegistry) -> StyleRegistry {
    styles.add_source(&SOURCE);
    styles
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use flint_core::vfs::{self, MemorySource};
    use flint_render::stylize::StyleSource as _;
    use std::collections::BTreeMap;

    const SPIN: &str = "fn style(p: StylePixel) -> vec4<f32> {\n    var n = 0u;\n    \
                        loop {\n        n += 1u;\n    }\n    return p.color;\n}\n";

    fn style(name: &str, wgsl: &str) -> String {
        format!("version = 1\nname = \"{name}\"\nshader = \"{wgsl}\"\n")
    }

    fn files(list: &[(&str, &str)]) -> BTreeMap<String, String> {
        list.iter()
            .map(|(p, t)| (p.to_string(), t.to_string()))
            .collect()
    }

    fn read<R>(files: &BTreeMap<String, String>, f: impl FnOnce() -> R) -> R {
        let source: MemorySource = files
            .iter()
            .map(|(p, t)| (p.as_str(), t.as_bytes().to_vec()))
            .collect();
        vfs::scoped(Arc::new(source), f)
    }

    /// What the web's `check_pass` builds for `style`'s pass `pass`, read
    /// from `files` as the browser reads a bundle (#550).
    fn web_module(files: &BTreeMap<String, String>, style: &str, pass: usize) -> Option<String> {
        read(files, || {
            let source = read_source(Path::new(style)).unwrap();
            let user = vfs::read_to_string(&source.passes[pass].wgsl_path).unwrap();
            packed_guarded(&source, pass, &user)
        })
    }

    /// #550 through the seam (#1929): what the source packs beside a
    /// looping style is the native build's guarded module under a header,
    /// and the web reads it back whole; a style with no loop to guard packs
    /// nothing.
    #[test]
    fn the_source_packs_the_guarded_module_the_native_build_compiles() {
        let mut files = files(&[
            ("styles/spin.shader.toml", &style("spin", "spin.wgsl")),
            ("styles/spin.wgsl", SPIN),
            ("styles/plain.shader.toml", &style("plain", "plain.wgsl")),
            (
                "styles/plain.wgsl",
                "fn style(p: StylePixel) -> vec4<f32> {\n    return p.color;\n}\n",
            ),
        ]);
        let packed = read(&files, || {
            SOURCE.packed_files(Path::new("styles/spin.shader.toml"))
        });
        assert_eq!(packed.len(), 1, "{packed:?}");
        let (at, text) = &packed[0];
        assert_eq!(vfs::normalize(at), "styles/spin.guarded.wgsl");
        let (header, body) = text.split_once('\n').unwrap();
        assert!(
            header.starts_with("// flint guarded module (#550): styles/spin.wgsl"),
            "{header}"
        );
        let native = read(&files, || {
            check_file(Path::new("styles/spin.shader.toml"))
                .unwrap()
                .guarded
        });
        assert_eq!(Some(body.to_string()), native);
        assert_eq!(body.matches(&format!(">= {LOOP_LIMIT}u")).count(), 1);
        assert!(read(&files, || SOURCE
            .packed_files(Path::new("styles/plain.shader.toml"))
            .is_empty()));

        // The web takes it whole; for the plain style there is nothing
        files.insert("styles/spin.guarded.wgsl".into(), text.clone());
        assert_eq!(
            web_module(&files, "styles/spin.shader.toml", 0),
            Some(text.clone())
        );
        assert_eq!(web_module(&files, "styles/plain.shader.toml", 0), None);
    }

    /// A guarded module written from another WGSL (or prelude) than the
    /// one the player composes is stale: the web builds what it composed.
    #[test]
    fn a_stale_guarded_module_is_not_built() {
        let mut files = files(&[
            ("styles/spin.shader.toml", &style("spin", "spin.wgsl")),
            ("styles/spin.wgsl", SPIN),
        ]);
        let (_, text) = read(&files, || {
            SOURCE.packed_files(Path::new("styles/spin.shader.toml"))
        })
        .remove(0);
        files.insert("styles/spin.guarded.wgsl".into(), text);
        assert!(web_module(&files, "styles/spin.shader.toml", 0).is_some());
        files.insert(
            "styles/spin.wgsl".into(),
            SPIN.replace("n += 1u", "n += 2u"),
        );
        assert_eq!(web_module(&files, "styles/spin.shader.toml", 0), None);
        // A description edited after packing changes the prelude: stale too
        files.insert("styles/spin.wgsl".into(), SPIN.into());
        let described = format!(
            "{}[params.speed]\ndefault = 1.0\nmin = 0.0\nmax = 2.0\n",
            style("spin", "spin.wgsl")
        );
        files.insert("styles/spin.shader.toml".into(), described);
        assert_eq!(web_module(&files, "styles/spin.shader.toml", 0), None);
    }

    /// A registry with no source loads no style file; one whose host noted
    /// the package missing names it for each file a scene sees (#1929).
    #[test]
    fn without_the_source_a_style_file_is_named_as_the_packages() {
        let dir = std::env::temp_dir().join(format!("flint-no-source-{}", std::process::id()));
        #[allow(clippy::disallowed_methods)] // writes a test style
        {
            std::fs::create_dir_all(dir.join("styles")).unwrap();
            std::fs::write(
                dir.join("styles/utest_gone.shader.toml"),
                style("utest_gone", "g.wgsl"),
            )
            .unwrap();
            std::fs::write(dir.join("styles/g.wgsl"), SPIN).unwrap();
        }
        let scope = AssetScope::for_dir(&dir);
        let mut bare = StyleRegistry::new();
        bare.note_missing_source("user-styles", "[packages] in flint.toml leaves it out");
        let (seen, messages) = bare.for_scene(&scope);
        assert!(messages.is_empty(), "{messages:?}");
        assert!(seen.find("utest_gone").is_none());
        assert_eq!(
            seen.missing("utest_gone").as_deref(),
            Some("the `user-styles` package's style, and [packages] in flint.toml leaves it out")
        );
        let (with, _) = with_source(StyleRegistry::new()).for_scene(&scope);
        assert!(with.is_user_style("utest_gone"));
        #[allow(clippy::disallowed_methods)]
        let _ = std::fs::remove_dir_all(&dir);
    }
}
