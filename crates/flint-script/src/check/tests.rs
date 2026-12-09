use super::*;
use crate::api::builder::kind::{Num, Str};

fn checker() -> Checker {
    Checker::new(Api::of(&mut crate::ScriptSystem::new()))
}

/// `line:col code message`, one a finding, for asserts that read like the
/// output.
fn found(checker: &Checker, source: &str) -> Vec<String> {
    checker
        .check_source(Path::new("t.rhai"), source, false)
        .iter()
        .map(|d| {
            format!(
                "{}:{} {} {}",
                d.line.unwrap_or(0),
                d.column.unwrap_or(0),
                d.code,
                d.message
            )
        })
        .collect()
}

fn codes_of(checker: &Checker, source: &str) -> Vec<&'static str> {
    checker
        .check_source(Path::new("t.rhai"), source, false)
        .iter()
        .map(|d| d.code)
        .collect()
}

/// The three mistakes #694 is for, each with its file, line and column.
#[test]
fn a_typo_a_wrong_count_and_a_misspelt_callback_are_found_where_they_are() {
    let c = checker();
    let source = "fn on_update() {\n    \
                  let p = get_postion(get_entity(\"crate\"));\n    \
                  draw_line(0.0, 0.0, 10.0, 10.0, 1.0, 1.0, 1.0, 1.0);\n}\n\n\
                  fn on_colision(other) {\n    log(\"hit\");\n}\n";
    let found = c.check_source(Path::new("scripts/t.rhai"), source, false);
    let lines: Vec<String> = found
        .iter()
        .map(|d| {
            format!(
                "{}:{}:{} {} {}",
                d.file.as_deref().map(shown).unwrap_or_default(),
                d.line.unwrap(),
                d.column.unwrap(),
                d.code,
                d.hint.clone().unwrap_or_default()
            )
        })
        .collect();
    assert_eq!(found.len(), 3, "{lines:#?}");
    assert!(
        lines[0].starts_with("scripts/t.rhai:2:13 unknown-function did you mean `get_position`?"),
        "{lines:#?}"
    );
    assert!(
        lines[1].starts_with("scripts/t.rhai:3:5 wrong-arity declared: draw_line(x1: num"),
        "{lines:#?}"
    );
    assert!(found[1]
        .message
        .contains("takes 5 or 9 arguments; this call passes 8"));
    assert_eq!(
        lines[2],
        "scripts/t.rhai:6:1 unknown-callback did you mean `on_collision`?"
    );
    assert!(found.iter().all(Diagnostic::is_error));
}

#[test]
fn a_syntax_error_is_at_its_line() {
    let c = checker();
    let found = found(&c, "fn on_init() {\n    let x = ;\n}\n");
    assert_eq!(found.len(), 1);
    assert!(found[0].starts_with("2:13 script-syntax"), "{found:?}");
}

/// Rhai's own functions and methods, closures, function pointers and the
/// file's own functions called as methods are all calls that resolve.
#[test]
fn builtins_methods_and_own_functions_pass() {
    let c = checker();
    let source = r#"
        fn helper(a, b) { a + b }
        fn grow() { this.size += 1; }
        fn on_init() {
            let a = [1, 2, 3];
            a.push(4);
            let n = a.len() + len(a);
            let s = n.to_string().to_upper();
            let doubled = a.map(|x| x * 2);
            let total = doubled.reduce(|sum, x| sum + x, 0);
            let f = Fn("helper");
            let g = |x| x + 1;
            print(f.call(1, 2) + g(3) + helper(1, 2) + abs(-3) + max(1, 2));
            let thing = #{ size: 1, act: |v| v * 2 };
            thing.grow();
            thing.act(2);
            if type_of(s) == "string" && is_def_fn("helper", 2) { debug(s.len()); }
            let m = #{}; m.keys(); `${total}`.trim();
            for (item, i) in a { log(`${item} ${i}`); }
            set_position(get_entity("crate"), 0, 1.5, 0);
        }
    "#;
    assert_eq!(found(&c, source), Vec::<String>::new());
}

#[test]
fn own_functions_are_held_to_their_arity() {
    let c = checker();
    let found = found(
        &c,
        "fn helper(a, b) { a + b }\nfn on_init() { helper(1); }\n",
    );
    assert_eq!(found.len(), 1);
    assert!(
        found[0].starts_with("2:16 wrong-arity `helper` takes 2 arguments"),
        "{found:?}"
    );
}

/// `import` goes through the module search; a module's functions are
/// called through its alias, at their arities, and a missing module is
/// named with the paths tried.
#[test]
fn imports_are_followed_and_their_functions_checked() {
    let dir = std::env::temp_dir().join(format!("flint-script-check-{}", std::process::id()));
    let lib = dir.join("scripts/lib");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::write(
        lib.join("film.rhai"),
        "fn cut(at) { at }\nprivate fn inner() { 1 }\nfn on_colision_helper() {}\n",
    )
    .unwrap();
    let script = dir.join("scripts/shot.rhai");
    std::fs::write(
        &script,
        "import \"film\" as film;\nimport \"gone\" as gone;\n\
         fn on_init() { film::cut(1); film::cut(); film::inner(); film::cutt(2); gone::x(); }\n",
    )
    .unwrap();
    let c = checker();
    let checked = c.check(vec![ScriptFile::found(script.clone())]);
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(checked.files.len(), 2, "the module is checked too");
    let told: Vec<String> = checked
        .diagnostics
        .iter()
        .map(|d| {
            format!(
                "{}:{} {} {}",
                d.line.unwrap(),
                d.column.unwrap(),
                d.code,
                d.message
            )
        })
        .collect();
    assert_eq!(told.len(), 4, "{told:#?}");
    assert!(
        told[0].starts_with("2:1 missing-module import \"gone\""),
        "{told:#?}"
    );
    assert!(!checked.diagnostics[0].tried.is_empty());
    assert!(
        told[1].contains("wrong-arity `film::cut` takes 1 argument;"),
        "{told:#?}"
    );
    assert!(told[2].contains("unknown-function module `film` has no function `inner`"));
    assert!(told[3].contains("`cutt`"));
    assert_eq!(
        checked.diagnostics[3].hint.as_deref(),
        Some("did you mean `cut`?")
    );
    // A module's `fn on_...` is not a callback the engine would call
    assert!(!told.iter().any(|t| t.contains("unknown-callback")));
}

/// #2018: a literal passed where a declared function takes a style or a
/// look is named, with its function; a variable, a blank look and another
/// string argument are not.
#[test]
fn styles_and_looks_named_by_literals_are_listed() {
    let dir = std::env::temp_dir().join(format!("flint-check-names-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("styled.rhai");
    std::fs::write(
        &file,
        "fn on_init() {\n    \
         let e = self_entity();\n    \
         set_entity_style(e, \"ascii\");\n    \
         set_post_style(\" pencil \", true);\n    \
         set_post_style_param(\"invert\", \"strength\", 0.5);\n    \
         set_look(\"graphite\");\n    \
         set_look(\"matrix\", 2.0);\n    \
         set_look(\"\");\n    \
         let s = \"kuwahara\";\n    \
         set_entity_style(e, s);\n    \
         set_style_param(e, \"cell\", 8);\n}\n",
    )
    .unwrap();
    let checked = checker().check(vec![ScriptFile::found(file)]);
    let _ = std::fs::remove_dir_all(&dir);
    let names: Vec<(NameKind, &str, &str)> = checked
        .names
        .values()
        .flatten()
        .map(|n| (n.kind, n.name.as_str(), n.function.as_str()))
        .collect();
    assert_eq!(
        names,
        [
            (NameKind::Style, "ascii", "set_entity_style"),
            (NameKind::Style, "invert", "set_post_style_param"),
            (NameKind::Style, "pencil", "set_post_style"),
            (NameKind::Look, "graphite", "set_look"),
            (NameKind::Look, "matrix", "set_look"),
        ]
    );
}

/// #2185: a literal path given to a function that loads a file is listed
/// with its line, as is each import; a variable path, the file's own
/// `load_ui` and a call through an alias are not the engine's. Each call of
/// a declared function is listed with its module.
#[test]
fn files_loaded_by_literals_and_the_engine_functions_called_are_listed() {
    let dir = std::env::temp_dir().join(format!("flint-check-loads-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("scripts/lib")).unwrap();
    std::fs::write(dir.join("scripts/lib/kit.rhai"), "fn help() { 1 }\n").unwrap();
    let file = dir.join("scripts/hud.rhai");
    std::fs::write(
        &file,
        "import \"kit\" as kit;\n\
         fn on_init() {\n    \
         let h = load_ui(\"ui/race_hud.ui.toml\");\n    \
         let d = load_data(\"ui/tracks.toml\");\n    \
         let p = \"ui/paints.toml\";\n    \
         let q = load_data(p);\n    \
         kit::help();\n    \
         log(\"x\");\n}\n\
         fn on_update() { load_scene(\"scenes/menu.scene.toml\"); }\n",
    )
    .unwrap();
    let checked = checker().check(vec![ScriptFile::found(file.clone())]);
    let _ = std::fs::remove_dir_all(&dir);
    let loads: Vec<(&str, &str, usize, bool)> = checked.loads[&file]
        .iter()
        .map(|l| {
            (
                l.function.as_str(),
                l.path.as_str(),
                l.line,
                l.found.is_some(),
            )
        })
        .collect();
    assert_eq!(
        loads,
        [
            ("import", "kit", 1, true),
            ("load_ui", "ui/race_hud.ui.toml", 3, false),
            ("load_data", "ui/tracks.toml", 4, false),
            ("load_scene", "scenes/menu.scene.toml", 10, false),
        ]
    );
    let calls = &checked.calls[&file];
    assert_eq!(calls.get("load_ui").map(String::as_str), Some("ui"));
    assert_eq!(calls.get("load_scene").map(String::as_str), Some("scene"));
    assert_eq!(calls.get("log").map(String::as_str), Some("log"));
    assert!(!calls.contains_key("help"));
}

/// Each [`LOADS_A_FILE`] row is a declared function with that parameter,
/// so a rename fails here rather than dropping the file from the list.
#[test]
fn each_function_that_loads_a_file_is_declared_with_its_parameter() {
    let listing = crate::ScriptSystem::new().api_listing();
    for (function, param) in LOADS_A_FILE {
        assert!(
            listing
                .declared
                .iter()
                .any(|e| e.name == *function && e.params.iter().any(|p| p.name == *param)),
            "{function}({param}) is not declared"
        );
    }
}

#[test]
fn a_callback_at_the_wrong_arity_and_near_misses() {
    let c = checker();
    let source = "fn on_update(dt) {}\nfn on_sequence_cue(seq) {}\n\
                  fn on_updte() {}\nfn on_hit(o) {}\nfn onUpdate() {}\n\
                  fn on_spawn() {}\nfn on_jump() {}\nfn on_init() { on_hit(1); }\n";
    let found = found(&c, source);
    assert_eq!(found.len(), 4, "{found:#?}");
    assert!(found[0].starts_with("1:1 callback-arity `fn on_update` has 1 parameter;"));
    assert!(found[1].starts_with("2:1 callback-arity `fn on_sequence_cue`"));
    assert!(found[2].starts_with("3:1 unknown-callback `fn on_updte`"));
    // `on_hit` is called; `on_spawn` and `on_jump` are no callback's typo
    assert!(found[3].starts_with("5:1 unknown-callback `fn onUpdate`"));
}

/// `global::NAME` reaches a script's top-level constants only (#1007): a
/// read of a `let`, or of a name never declared, fails every time it runs.
/// Found in functions, closures and a method call's arguments; a
/// constant's reads, wherever it is declared, pass.
#[test]
fn a_global_read_needs_a_top_level_constant() {
    let c = checker();
    let source = "fn park() { for i in 0..global::MAX_POOL {} }\n\
                  const MAX_POOL = 9;\n\
                  let speed = 2.0;\n\
                  const KEYS = [1.0];\n\
                  fn on_update() {\n  park();\n  let s = global::speed;\n  \
                  log(global::KEYS.len().to_string());\n  \
                  let f = || global::KYES;\n  \
                  [1].map(|x| global::MAX_POOOL);\n}\n";
    let found = c.check_source(Path::new("t.rhai"), source, false);
    let globals: Vec<&Diagnostic> = found
        .iter()
        .filter(|d| d.code == codes::UNKNOWN_GLOBAL)
        .collect();
    assert_eq!(globals.len(), 3, "{found:#?}");
    assert!(globals.iter().all(|d| d.is_error()));
    let at = |name: &str| {
        globals
            .iter()
            .find(|d| d.message.contains(&format!("`global::{name}`")))
            .unwrap_or_else(|| panic!("no finding for {name}: {found:#?}"))
    };
    assert_eq!(at("speed").line, Some(7));
    assert!(at("speed")
        .hint
        .as_deref()
        .unwrap()
        .contains("top-level `let`"));
    assert_eq!(at("KYES").line, Some(9));
    assert_eq!(at("KYES").hint.as_deref(), Some("did you mean `KEYS`?"));
    assert_eq!(at("MAX_POOOL").line, Some(10));
    assert_eq!(
        at("MAX_POOOL").hint.as_deref(),
        Some("did you mean `MAX_POOL`?")
    );
}

/// A module's `global::` is its own, so a module file is not judged.
#[test]
fn a_modules_global_reads_are_not_judged() {
    let c = checker();
    let found = c.check_source(Path::new("lib/m.rhai"), "fn f() { global::X }\n", true);
    assert!(found.is_empty(), "{found:#?}");
}

/// ADR 0116 decision 5: a warning for ints and floats mixed in four or
/// more `num` slots, every frame, literals only.
#[test]
fn mixed_number_literals_warn_in_per_frame_code_only() {
    let c = checker();
    let source = "fn hud() { draw_rect(10, 10, 100.0, 50, 1.0, 1.0, 1.0, 1.0); }\n\
                  fn on_draw_ui() {\n  hud();\n  \
                  draw_rect(10.0, 10.0, 100.0, 50.0, 1.0, 1.0, 1.0, 1.0);\n  \
                  draw_rect(10, 10, 100, 50, 1, 1, 1, 1);\n  let w = 3;\n  \
                  draw_rect(w, 10.0, 100.0, 50.0, 1.0, 1.0, 1.0, 1.0);\n}\n\
                  fn on_init() { draw_rect(10, 10, 100.0, 50, 1.0, 1.0, 1.0, 1.0); }\n";
    let found = c.check_source(Path::new("t.rhai"), source, false);
    assert_eq!(found.len(), 1, "{found:#?}");
    let d = &found[0];
    assert_eq!(d.code, codes::MIXED_NUMBERS);
    assert!(!d.is_error());
    assert_eq!((d.line, d.column), (Some(1), Some(12)));
    assert!(d.message.contains("(3 int, 5 float)"), "{}", d.message);
}

#[test]
fn a_literal_no_declaration_takes_is_an_error() {
    let c = checker();
    let codes = codes_of(
        &c,
        "fn on_init() { set_position(\"crate\", 0.0, 1.0, 0.0); get_entity(3); \
         set_position(get_entity(\"crate\"), 0, 1, 0); }\n",
    );
    assert_eq!(codes, [codes::BAD_ARGUMENT, codes::BAD_ARGUMENT]);
    let d = &c.check_source(
        Path::new("t.rhai"),
        "fn on_init() { set_position(\"crate\", 0.0, 1.0, 0.0); }",
        false,
    )[0];
    assert!(
        d.message
            .contains("`set_position` argument 1 (`id: entity`) is a string"),
        "{}",
        d.message
    );
}

/// A game's functions: allowed by name, or known from its listing.
#[test]
fn a_hosts_functions_pass_when_allowed_or_listed() {
    let source = "fn on_init() { game_spawn_wave(3); game_tint(\"red\", 1); }";
    let mut api = Api::of(&mut crate::ScriptSystem::new());
    let before = Checker::new(api.clone()).check_source(Path::new("t.rhai"), source, false);
    assert_eq!(before.len(), 2);
    api.allow("game_spawn_wave");
    api.add("game_tint", 1);
    let after = Checker::new(api).check_source(Path::new("t.rhai"), source, false);
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].code, codes::WRONG_ARITY);
}

/// Decision 3's hook: a declared function marked deprecated warns at each
/// call, and an extension's builder declarations are checked like Flint's.
#[test]
fn a_deprecated_function_warns() {
    let mut system = crate::ScriptSystem::new();
    system
        .script_api()
        .module("game")
        .func("old_paint", "Paint, the old way.")
        .arg("colour", Str)
        .arg("amount", Num)
        .deprecated("use paint(colour, amount)")
        .run_pure(|(_colour, _amount)| {});
    let c = Checker::new(Api::of(&mut system));
    let found = c.check_source(
        Path::new("t.rhai"),
        "fn on_init() { old_paint(\"red\", 1); old_paint(\"red\"); }",
        false,
    );
    assert_eq!(found.len(), 2, "{found:#?}");
    assert_eq!(found[0].code, codes::DEPRECATED_FUNCTION);
    assert_eq!(found[0].hint.as_deref(), Some("use paint(colour, amount)"));
    assert_eq!(found[1].code, codes::WRONG_ARITY);
}

/// #853: a `set_post` key written as a literal is checked against the
/// `[post_process]` keys, and the setters it replaced warn with its words.
#[test]
fn set_post_keys_are_checked_and_the_old_setters_warn() {
    let c = checker();
    assert!(codes_of(
        &c,
        "fn on_init() { set_post(\"vignette_intensity\", 0.4); }"
    )
    .is_empty());
    // A key in a variable is the call's to check
    assert!(codes_of(&c, "fn on_init() { let k = \"x\"; set_post(k, 0.4); }").is_empty());
    let found = c.check_source(
        Path::new("t.rhai"),
        "fn on_init() { set_post(\"vignete_intensity\", 0.4); }",
        false,
    );
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].code, codes::BAD_ARGUMENT);
    assert!(
        found[0]
            .message
            .starts_with("`set_post` argument 1: `vignete_intensity` is no [post_process] key; did you mean `vignette_intensity`?"),
        "{}",
        found[0].message
    );
    let found = c.check_source(
        Path::new("t.rhai"),
        "fn on_init() { set_vignette(0.4); }",
        false,
    );
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].code, codes::DEPRECATED_FUNCTION);
    assert!(found[0]
        .hint
        .as_deref()
        .unwrap()
        .contains("set_post(\"vignette_intensity\", v)"));
}

/// #702: an old name warns with the new one, its opts form passes, and a
/// wrong count offers only the forms that aren't deprecated.
#[test]
fn the_renamed_draw_calls_check_as_the_convention_says() {
    let c = checker();
    assert_eq!(
        found(
            &c,
            "fn on_draw_ui() {\n    draw_rect_ex(0.0, 0.0, 9.0, 9.0, 1.0, 1.0, 1.0, 1.0, 4.0, 2);\n    \
             draw_rect(0.0, 0.0, 9.0, 9.0, #{ color: \"#ff8800\", rounding: 4.0, layer: 2 });\n    \
             draw_text_ex(0.0, 0.0, \"hi\", 12.0, 1.0, 1.0, 1.0, 1.0, 2);\n}\n"
        ),
        vec![
            "2:5 deprecated-function `draw_rect_ex` is deprecated",
            "4:5 deprecated-function `draw_text_ex` is deprecated",
        ]
    );
    let d = c.check_source(
        Path::new("t.rhai"),
        "fn on_draw_ui() { draw_rect_gradient(0.0, 0.0, 9.0, 9.0, 1.0, 1.0); }",
        false,
    );
    assert_eq!(d.len(), 1, "{d:#?}");
    assert_eq!(d[0].code, codes::WRONG_ARITY);
    assert_eq!(
        d[0].message,
        "`draw_rect_gradient` takes 5 arguments; this call passes 6"
    );
}

/// The built-in set comes from the engine's metadata, not a hand list.
#[test]
fn the_builtins_are_rhais_packages() {
    let api = Api::of(&mut crate::ScriptSystem::new());
    for name in [
        "len",
        "push",
        "to_string",
        "abs",
        "contains",
        "keys",
        "sqrt",
        "floor",
    ] {
        assert!(api.builtins.contains_key(name), "{name}");
    }
    assert!(
        !api.builtins.contains_key("draw_rect"),
        "Flint's own are declared"
    );
    assert!(api.declared.contains_key("draw_rect"));
    // The kernel's own and Rhai's: 295 at #1520, once the packages took
    // their script modules out (physics #1617, sprite #1665, audio, ...)
    assert!(api.len() > 250, "{}", api.len());
}

#[test]
fn a_script_dir_is_found_from_a_script() {
    assert_eq!(
        scene_dir_of(Path::new("levels/scripts/a.rhai")),
        Path::new("levels")
    );
    assert_eq!(
        scene_dir_of(Path::new("levels/scripts/lib/m.rhai")),
        Path::new("levels")
    );
    assert_eq!(scene_dir_of(Path::new("a.rhai")), Path::new("."));
    assert!(is_lib(Path::new("scripts/lib/m.rhai")));
    assert_eq!(
        fn_position("let x = 1;\n  private fn on_x(a) {}\n", "on_x"),
        (2, 11)
    );
}

/// A function of a listed package the binary was built without (#1641):
/// named as the package's with the build as the fix, where nothing else
/// answers the call; the file's own fn of that name and `--allow` still
/// win, and a name no package has stays an unknown function.
#[test]
fn a_call_of_an_unbuilt_packages_function_names_the_package_and_the_build() {
    let mut api = Api::of(&mut crate::ScriptSystem::new());
    api.unbuilt(
        "flint",
        "neon",
        &["neon_spinners".to_string()],
        "run `flint build` in the project",
    );
    let c = Checker::new(api.clone());
    let source = "let n = neon_spinners();
let m = neon_spinnerz();
";
    let found = c.check_source(Path::new("t.rhai"), source, false);
    assert_eq!(found.len(), 2, "{found:#?}");
    assert_eq!(found[0].code, codes::UNBUILT_PACKAGE);
    assert_eq!(
        found[0].message,
        "`neon_spinners` is a script function of the `neon` package, which this flint was \
         built without"
    );
    assert_eq!(
        found[0].hint.as_deref(),
        Some("run `flint build` in the project")
    );
    assert_eq!(found[0].line, Some(1));
    assert_eq!(found[1].code, codes::UNKNOWN_FUNCTION);
    assert!(
        found[1].hint.as_deref().unwrap().contains("--allow"),
        "{found:#?}"
    );

    let own = "fn neon_spinners() { 1 }
let n = neon_spinners();
";
    assert!(codes_of(&c, own).is_empty());
    api.allow("neon_spinners");
    assert!(codes_of(
        &Checker::new(api),
        "let n = neon_spinners();
"
    )
    .is_empty());
}
