//! Every look a style package brings parses, names itself and says what it
//! is (#1917). The kernel compiles in no look since #1982, so its own test
//! of its list went with the list: the looks are the packages'
//! (`Registry::look`), and the stock launcher here has every package this
//! build has.

#[test]
fn every_package_look_parses_and_checks() {
    // The base registry installs the packages' looks, once a run
    let _ = flint_player::packages::base_styles(None);
    let names: Vec<&str> = flint_render::look::builtin_names().collect();
    for name in &names {
        let look = flint_render::look::find(name, "no-such-folder/x.scene.toml")
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(look.name, *name, "[look] name matches the file");
        assert!(!look.description.is_empty(), "{name} says what it is");
        assert!(!look.tune.is_empty(), "{name} suggests a sweep");
    }
    if flint_player::packages::registry().has("pencil") {
        assert!(names.contains(&"graphite"), "{names:?}");
    }
}
