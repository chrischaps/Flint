//! The `data` module: data files a script reads (item tables, level
//! lists, what a tool exported), from the project root, parsed once per
//! path and cached for the session. A `.json` file is read as JSON, any
//! other as TOML (#2186); both give the same maps and arrays. Types are
//! kept exactly: an integer is an int, a float a float, and a JSON `null`
//! is `()`. ADR 0116.

use super::builder::kind::{Bool, Map as MapKind, Str};
use super::builder::ScriptApi;
use super::convert::toml_to_dynamic;
use crate::context::{LogLevel, ScriptCallContext, ScriptCommand};
use flint_core::vfs;
use rhai::{Dynamic, Map};

/// The formats `load_data` reads, by the file's extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Toml,
    Json,
}

impl Format {
    /// `.json` (any case) is JSON; everything else is TOML, as every data
    /// file was before JSON was read.
    fn of(path: &str) -> Format {
        let is_json = std::path::Path::new(path)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
        if is_json {
            Format::Json
        } else {
            Format::Toml
        }
    }

    fn parse(self, text: &str) -> Result<Dynamic, String> {
        match self {
            Format::Toml => text
                .parse::<toml::Value>()
                .map(toml_to_dynamic)
                .map_err(|e| e.to_string()),
            Format::Json => serde_json::from_str::<serde_json::Value>(text)
                .map(json_to_dynamic)
                .map_err(|e| e.to_string()),
        }
    }
}

/// A JSON value as a script value, the way a TOML document becomes one:
/// objects are maps, arrays arrays, a whole number an int (one past `i64`
/// a float), any other number a float, `null` the unit `()`.
fn json_to_dynamic(value: serde_json::Value) -> Dynamic {
    use serde_json::Value;
    match value {
        Value::Null => Dynamic::UNIT,
        Value::Bool(b) => Dynamic::from_bool(b),
        Value::Number(n) => match n.as_i64() {
            // rhai's INT and FLOAT are i64 and f64 in every build, the web's too
            Some(i) => Dynamic::from_int(i),
            None => Dynamic::from_float(n.as_f64().unwrap_or(0.0)),
        },
        Value::String(s) => Dynamic::from(s),
        Value::Array(items) => {
            Dynamic::from_array(items.into_iter().map(json_to_dynamic).collect())
        }
        Value::Object(object) => Dynamic::from_map(
            object
                .into_iter()
                .map(|(k, v)| (k.into(), json_to_dynamic(v)))
                .collect::<Map>(),
        ),
    }
}

/// Read and cache a data file from the project root (TOML, or JSON for a
/// `.json`), returning the whole document as a map; `()` on failure, which
/// is also logged.
pub(crate) fn load_data(c: &mut ScriptCallContext, path: &str, reload: bool) -> Dynamic {
    let full = c.project_root_holding("load_data", path).join(path);
    let key = full.to_string_lossy().to_string();
    if reload {
        c.data_cache.remove(&key);
    }
    if let Some(v) = c.data_cache.get(&key) {
        return v.clone();
    }
    let parsed = vfs::read_to_string(&full)
        .map_err(|e| e.to_string())
        .and_then(|text| Format::of(path).parse(&text));
    match parsed {
        Ok(d) => {
            c.data_cache.insert(key, d.clone());
            d
        }
        Err(e) => {
            let message = format!("load_data('{}') failed (resolved to {}): {}", path, key, e);
            tracing::warn!("{}", message);
            c.commands.push(ScriptCommand::Log {
                level: LogLevel::Warn,
                message,
            });
            Dynamic::UNIT
        }
    }
}

pub(crate) fn register(api: &mut ScriptApi) {
    let mut m = api.module("data");

    m.func(
        "load_data",
        "A data file from the project root, TOML or (for a .json) JSON, parsed once and cached for the session.",
    )
    .arg("path", Str)
    .returns(
        MapKind,
        "the document as a map; () when it is missing or doesn't parse (logged)",
    )
    .run(|call, (path,)| load_data(call.ctx(), &path, false));

    m.func(
        "load_data",
        "A data file from the project root, TOML or (for a .json) JSON; reload true reads it again in place of the cached parse.",
    )
    .arg("path", Str)
    .arg("reload", Bool)
    .returns(
        MapKind,
        "the document as a map; () when it is missing or doesn't parse (logged)",
    )
    .run(|call, (path, reload)| load_data(call.ctx(), &path, reload));
}

#[cfg(test)]
mod tests {
    use super::*;
    use rhai::{Array, Map};
    use std::sync::Arc;

    /// `load_data` and `load_ui` paths are from the project root (ADR
    /// 0114): the same file from a scene in `scenes/` and from one two
    /// folders deep, which used to look under `scenes/`.
    #[test]
    fn test_root_paths_are_from_the_project_root_at_any_depth() {
        use flint_core::project::Project;
        use flint_core::vfs::{self, MemorySource};
        let mut files = MemorySource::new();
        files.insert("game/flint.toml", "[project]\nid = \"g\"\n");
        files.insert("game/data/x.toml", "n = 7\n");
        files.insert("game/scenes/a.scene.toml", "");
        files.insert("game/scenes/act1/deep/b.scene.toml", "");
        // TEMPORARY (one release): a file only where the root used to be
        // guessed for the deep scene is still read
        files.insert("game/scenes/act1/data/old.toml", "n = 3\n");
        // No marker: the scene folder's parent, as before
        files.insert("loose/levels/c.scene.toml", "");
        files.insert("loose/data/x.toml", "n = 9\n");
        vfs::scoped(Arc::new(files), || {
            let n = |scene: &str, handed: bool, file: &str| -> Option<i64> {
                let mut c = ScriptCallContext::new();
                c.current_scene_path = scene.to_string();
                // With the project handed in by the host, and found from
                // the scene path when it wasn't
                if handed {
                    c.project = Some(Project::for_scene(std::path::Path::new(scene)));
                }
                let d = load_data(&mut c, file, false);
                d.is_map().then(|| d.cast::<Map>()["n"].as_int().unwrap())
            };
            for handed in [true, false] {
                assert_eq!(
                    n("game/scenes/a.scene.toml", handed, "data/x.toml"),
                    Some(7)
                );
                assert_eq!(
                    n("game/scenes/act1/deep/b.scene.toml", handed, "data/x.toml"),
                    Some(7)
                );
                assert_eq!(
                    n(
                        "game/scenes/act1/deep/b.scene.toml",
                        handed,
                        "data/old.toml"
                    ),
                    Some(3)
                );
                assert_eq!(n("game/scenes/a.scene.toml", handed, "data/old.toml"), None);
                assert_eq!(
                    n("loose/levels/c.scene.toml", handed, "data/x.toml"),
                    Some(9)
                );
            }
        });
    }

    #[test]
    fn test_load_data_types_cache_and_missing() {
        let root = std::env::temp_dir().join(format!(
            "flint_data_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(root.join("data")).unwrap();
        std::fs::create_dir_all(root.join("scenes")).unwrap();
        std::fs::write(root.join("data/x.toml"), "n = 7\nf = 1.5\nb = true\ns = \"hi\"\n[nested]\nk = 2\n[[list]]\nid = \"a\"\n[[list]]\nid = \"b\"\n").unwrap();

        let mut c = ScriptCallContext::new();
        c.current_scene_path = root
            .join("scenes/x.scene.toml")
            .to_string_lossy()
            .to_string();

        let d = load_data(&mut c, "data/x.toml", false);
        assert!(d.is_map());
        let m = d.cast::<Map>();
        assert!(m["n"].is_int());
        assert_eq!(m["n"].as_int().unwrap(), 7);
        assert!(m["f"].is_float());
        assert!(m["b"].as_bool().unwrap());
        assert_eq!(m["s"].clone().into_string().unwrap(), "hi");
        assert_eq!(m["nested"].clone().cast::<Map>()["k"].as_int().unwrap(), 2);
        assert_eq!(m["list"].clone().cast::<Array>().len(), 2);
        assert_eq!(c.data_cache.len(), 1);

        // Cached: the file can change on disk and the same parse comes back
        std::fs::write(root.join("data/x.toml"), "n = 8\n").unwrap();
        let d2 = load_data(&mut c, "data/x.toml", false);
        assert_eq!(d2.cast::<Map>()["n"].as_int().unwrap(), 7);
        // ...until a reload is asked for
        let d3 = load_data(&mut c, "data/x.toml", true);
        assert_eq!(d3.cast::<Map>()["n"].as_int().unwrap(), 8);

        // Missing file: unit, and a warning queued for the game log
        let d4 = load_data(&mut c, "data/missing.toml", false);
        assert!(d4.is_unit());
        assert!(c.commands.iter().any(|cmd| matches!(
            cmd,
            ScriptCommand::Log {
                level: LogLevel::Warn,
                ..
            }
        )));

        let _ = std::fs::remove_dir_all(&root);
    }

    /// A context whose project root holds `files`, in memory.
    fn with_files<R>(files: &[(&str, &str)], f: impl FnOnce(&mut ScriptCallContext) -> R) -> R {
        use flint_core::vfs::{self, MemorySource};
        let mut source = MemorySource::new();
        source.insert("game/flint.toml", "[project]\nid = \"g\"\n");
        source.insert("game/scenes/a.scene.toml", "");
        for (path, text) in files {
            source.insert(format!("game/{path}"), *text);
        }
        vfs::scoped(Arc::new(source), || {
            let mut c = ScriptCallContext::new();
            c.current_scene_path = "game/scenes/a.scene.toml".to_string();
            f(&mut c)
        })
    }

    /// The warnings `load_data` queued for the game log.
    fn warnings(c: &ScriptCallContext) -> Vec<String> {
        c.commands
            .iter()
            .filter_map(|cmd| match cmd {
                ScriptCommand::Log {
                    level: LogLevel::Warn,
                    message,
                } => Some(message.clone()),
                _ => None,
            })
            .collect()
    }

    /// #2186: a `.json` is the same map and arrays a TOML document of the
    /// same keys gives, its types kept, `null` the unit.
    #[test]
    fn test_load_data_reads_json_as_it_reads_toml() {
        let json = r#"{
            "n": 7, "f": 1.5, "whole_float": 2.0, "b": true, "s": "hi",
            "nested": {"k": 2},
            "list": [{"id": "a"}, {"id": "b"}],
            "mixed": [1, "two", null, [3]],
            "nothing": null,
            "huge": 18446744073709551615
        }"#;
        let toml = "n = 7\nf = 1.5\nwhole_float = 2.0\nb = true\ns = \"hi\"\n\
                    [nested]\nk = 2\n[[list]]\nid = \"a\"\n[[list]]\nid = \"b\"\n";
        with_files(&[("data/x.json", json), ("data/x.toml", toml)], |c| {
            let d = load_data(c, "data/x.json", false);
            assert!(d.is_map(), "{d:?}");
            let m = d.cast::<Map>();
            assert!(m["n"].is_int());
            assert_eq!(m["n"].as_int().unwrap(), 7);
            assert!(m["f"].is_float());
            assert!(m["whole_float"].is_float());
            assert!(m["b"].as_bool().unwrap());
            assert_eq!(m["s"].clone().into_string().unwrap(), "hi");
            assert!(m["nothing"].is_unit());
            assert!(m["huge"].is_float());
            let mixed = m["mixed"].clone().cast::<Array>();
            assert_eq!(mixed[0].as_int().unwrap(), 1);
            assert_eq!(mixed[1].clone().into_string().unwrap(), "two");
            assert!(mixed[2].is_unit());
            assert_eq!(mixed[3].clone().cast::<Array>()[0].as_int().unwrap(), 3);

            // Every key the TOML twin has reads the same, type for type
            let t = load_data(c, "data/x.toml", false).cast::<Map>();
            for (key, value) in &t {
                let j = &m[key];
                assert_eq!(j.type_name(), value.type_name(), "{key}");
                assert_eq!(j.to_string(), value.to_string(), "{key}");
            }
            assert!(warnings(c).is_empty(), "{:?}", warnings(c));
        });
    }

    /// The same cache and `reload` as a TOML file: one parse a path, read
    /// again only when asked.
    #[test]
    fn test_load_data_json_is_cached_and_reloaded() {
        let root = std::env::temp_dir().join(format!(
            "flint_data_json_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(root.join("data")).unwrap();
        std::fs::write(root.join("data/x.json"), r#"{"n": 7}"#).unwrap();
        let mut c = ScriptCallContext::new();
        c.current_scene_path = root
            .join("scenes/x.scene.toml")
            .to_string_lossy()
            .to_string();
        let n = |c: &mut ScriptCallContext, reload| {
            load_data(c, "data/x.json", reload).cast::<Map>()["n"]
                .as_int()
                .unwrap()
        };
        assert_eq!(n(&mut c, false), 7);
        std::fs::write(root.join("data/x.json"), r#"{"n": 8}"#).unwrap();
        assert_eq!(n(&mut c, false), 7);
        assert_eq!(n(&mut c, true), 8);
        assert_eq!(c.data_cache.len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A file that doesn't parse, in either format, is one warning naming
    /// the resolved path, and `()`; nothing is cached, so a fixed file is
    /// read on the next call.
    #[test]
    fn test_load_data_a_file_that_doesnt_parse_warns_once_and_is_unit() {
        let files = [
            ("data/bad.json", "{\"n\": 7,}"),
            ("data/bad.toml", "n = = 7\n"),
            // A JSON document in a .toml is read as TOML, and fails
            ("data/json_in.toml", "{\"n\": 7}"),
        ];
        with_files(&files, |c| {
            for (path, _) in files {
                c.commands.clear();
                let d = load_data(c, path, false);
                assert!(d.is_unit(), "{path}: {d:?}");
                let said = warnings(c);
                assert_eq!(said.len(), 1, "{path}: {said:?}");
                assert!(said[0].starts_with(&format!("load_data('{path}') failed")));
                let resolved = format!(
                    "resolved to {}",
                    std::path::Path::new("game").join(path).display()
                );
                assert!(said[0].contains(&resolved), "{said:?}");
            }
            assert!(c.data_cache.is_empty());
        });
    }

    #[test]
    fn test_the_format_is_the_extension() {
        assert_eq!(Format::of("data/x.json"), Format::Json);
        assert_eq!(Format::of("data/X.JSON"), Format::Json);
        assert_eq!(Format::of("data/x.toml"), Format::Toml);
        assert_eq!(Format::of("data/x.json.toml"), Format::Toml);
        assert_eq!(Format::of("data/json"), Format::Toml);
    }
}
