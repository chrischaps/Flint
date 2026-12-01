//! The goldens (#271), through the real binary: `flint goldens` with no
//! manifest, which runs every list of the engine (#1745): the kernel's,
//! `tests/golden/stylize.goldens.toml`, and each package's,
//! `packages/<name>/goldens/<name>.goldens.toml`, with `--require-packages`,
//! since this test's build has every package. Every
//! registered style (full-screen ASCII at 1x, 2x and MSAA 4, per-entity
//! ASCII, the entity style mask, invert, Kuwahara) is rendered
//! and compared with its checked-in PNG; the tolerance is the manifest's
//! (#265's: 2% of pixels past 48 levels, or a mean past 3).
//!
//! Without a GPU adapter the suite skips every case and passes, unless
//! `FLINT_REQUIRE_GPU=1`, which CI's WARP job sets (#314), so there a
//! skip is a failure. A golden may have a variant per adapter beside it
//! (`<stem>.warp.png`, ...); a case compares with its adapter's when there
//! is one. `FLINT_BLESS=1 cargo test -p flint-cli --test render_goldens`
//! rewrites the goldens after a deliberate change; look at them before
//! committing.
//!
//! Each run writes its renders, diffs, `report.json` and contact sheet to
//! its own folder, `$CARGO_TARGET_TMPDIR/stylize-goldens-<pid>` (#421: two
//! runs sharing one fixed folder read each other's half-written output and
//! failed on a tree where each passes alone). It is removed when the run
//! passes and kept, with its path printed, when it fails.
//! `FLINT_GOLDENS_OUT=<dir>` names the folder instead and always keeps it:
//! CI's WARP job sets it, so its summary and artifact have one path to read.

use std::path::{Path, PathBuf};
use std::process::Command;

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

/// Where this run's goldens output goes, and whether to keep it on a pass.
fn goldens_out_dir() -> (PathBuf, bool) {
    match flint_core::env::GOLDENS_OUT.path() {
        Some(dir) => (dir, true),
        None => (run_dir("stylize-goldens"), false),
    }
}

/// `$CARGO_TARGET_TMPDIR/<stem>-<pid>`, emptied first: a pid can come round
/// again, and a folder kept from a failed run must not mix with this one.
fn run_dir(stem: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{stem}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn every_golden_list_holds() {
    let (out, keep) = goldens_out_dir();
    eprintln!("goldens out-dir: {}", out.display());
    let mut cmd = Command::new(FLINT);
    cmd.current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .arg("goldens")
        .arg("--require-packages")
        .arg("--out-dir")
        .arg(&out);
    if flint_core::env::BLESS.flag() == Some(true) {
        cmd.arg("--bless");
    }
    let run = cmd.output().expect("run flint");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    eprintln!("{text}");
    assert!(
        run.status.success(),
        "goldens drifted:\n{text}\nrenders, diffs and index.html kept in {}",
        out.display()
    );
    if !keep {
        let _ = std::fs::remove_dir_all(&out);
    }
}

/// `flint <command> --help`, the command's words split on spaces.
fn help(command: &str) -> String {
    let run = Command::new(FLINT)
        .args(command.split_whitespace())
        .arg("--help")
        .output()
        .expect("run flint");
    assert!(run.status.success(), "flint {command} --help failed");
    String::from_utf8_lossy(&run.stdout).into_owned()
}

/// #327: `goldens` and `music render` (once both `render-suite`) are two
/// commands, and each one's `--help` lists only its own flags.
#[test]
fn goldens_and_music_each_list_only_their_own_flags() {
    const GOLDEN: &[&str] = &[
        "--bless",
        "--bless-variant",
        "--bless-drifted",
        "--case",
        "--out-dir",
        "--require-gpu",
        "--isolate",
        "--fresh-pipelines",
    ];
    const MUSIC: &[&str] = &[
        "--script",
        "--output",
        "--base-dir",
        "--duration-bars",
        "--duration-seconds",
        "--status-every",
        "--chunk-frames",
    ];
    let goldens = help("goldens");
    let music = help("music render");
    let has = |text: &str, flag: &str| text.split_whitespace().any(|w| w == flag);
    for flag in GOLDEN {
        assert!(
            has(&goldens, flag),
            "goldens --help lacks {flag}:\n{goldens}"
        );
        assert!(
            !has(&music, flag),
            "music render --help has {flag}:\n{music}"
        );
    }
    for flag in MUSIC {
        assert!(
            has(&music, flag),
            "music render --help lacks {flag}:\n{music}"
        );
        assert!(
            !has(&goldens, flag),
            "goldens --help has {flag}:\n{goldens}"
        );
    }
    assert!(!goldens.contains("Goldens:"), "{goldens}");
    assert!(music.contains("flint goldens"), "{music}");
}

/// #327: `goldens` takes a manifest with golden flags after it, and
/// `music render` asks clap for its WAV. A case filter that matches nothing
/// stops the goldens before any GPU work, so this holds on any machine.
#[test]
fn goldens_takes_a_manifest_and_music_render_needs_its_wav() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/stylize.goldens.toml");
    let run = Command::new(FLINT)
        .arg("goldens")
        .arg("--case")
        .arg("no-case-is-named-this")
        .arg(&manifest)
        .output()
        .expect("run flint");
    let err = String::from_utf8_lossy(&run.stderr);
    assert!(!run.status.success(), "{err}");
    assert!(err.contains("no cases to run"), "{err}");

    let run = Command::new(FLINT)
        .args(["music", "render", "x.suite.toml"])
        .output()
        .expect("run flint");
    let err = String::from_utf8_lossy(&run.stderr);
    assert!(!run.status.success() && err.contains("--output"), "{err}");
}

/// A user style that fails to compile (#417): `flint render` names its
/// file, line and column, and still renders (the suite's
/// `user-style-broken` case holds the frame to the one without it). The
/// warning comes before any GPU work, so it holds without an adapter too.
#[test]
fn broken_user_style_prints_where_it_failed() {
    let dir = run_dir("broken-style");
    std::fs::create_dir_all(&dir).expect("make the render's folder");
    let run = Command::new(FLINT)
        .args([
            "render",
            "crates/flint-cli/tests/golden/fixtures/broken_style.scene.toml",
            "--schemas",
            "schemas",
            "--schemas",
            "schemas/examples",
            "--no-grid",
            "--width",
            "64",
            "--height",
            "36",
            "--style",
            "broken",
            "--output",
        ])
        .arg(dir.join("broken-style.png"))
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .output()
        .expect("run flint");
    let err = String::from_utf8_lossy(&run.stderr);
    assert!(
        err.contains("broken.wgsl:9:9") && err.contains("expected to be"),
        "{err}"
    );
    let no_gpu = err.contains("Failed to get adapter");
    assert!(run.status.success() || no_gpu, "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn style_flag_rejects_what_it_cannot_do() {
    let run = Command::new(FLINT)
        .args([
            "render",
            "tests/fixtures/scenes/pbr_test.scene.toml",
            "--style",
            "ascii:colour=tint",
        ])
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .output()
        .expect("run flint");
    assert!(!run.status.success());
    let err = String::from_utf8_lossy(&run.stderr);
    assert!(
        err.contains("no key 'colour'") && err.contains("color="),
        "{err}"
    );
}

/// #478: the shimmer gate catches a history that stops holding. The
/// stylize suite's own `ascii-motion-tone` case, its budget as checked in,
/// run again with `hysteresis = 0`, must fail on its budget: so a budget
/// loosened past what that regression measures (2.2 reversals a frame
/// against 0.5) fails this test. It draws 20 frames, not the case's 30:
/// the mean a frame is the same at any count (2.39 at 20, 2.21 at 60), and
/// on CI's WARP each frame is about 1.3 s beside the suite's own (#961).
#[test]
fn a_sequence_case_fails_when_the_history_stops_holding() {
    // The grass package's since #1742 (the bench has a `grass_ground`), in
    // its list with the rig since #1811 (and a skinned YBot), and ASCII's
    // with both since #1982
    let manifest_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/ascii/goldens/ascii-with-grass-rig.goldens.toml");
    let manifest: toml::Table =
        toml::from_str(&std::fs::read_to_string(&manifest_path).unwrap()).unwrap();
    let mut case = manifest["case"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"].as_str() == Some("ascii-motion-tone"))
        .expect("the ascii-with-grass-rig suite's ascii-motion-tone case")
        .as_table()
        .unwrap()
        .clone();
    case.insert("name".into(), "ascii-motion-tone-no-hold".into());
    case.insert("frames".into(), 20.into());
    let args = case.get_mut("args").unwrap().as_array_mut().unwrap();
    args.extend(["--style".into(), "ascii:hysteresis=0".into()]);
    let mut suite = manifest["suite"].as_table().unwrap().clone();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let repo = std::path::absolute(&repo).unwrap();
    suite.insert(
        "root".into(),
        repo.to_string_lossy().replace('\\', "/").into(),
    );
    suite.insert("name".into(), "shimmer-gate".into());
    let mut regressed = toml::Table::new();
    regressed.insert("suite".into(), suite.into());
    regressed.insert("case".into(), vec![toml::Value::Table(case)].into());

    let dir = run_dir("shimmer-gate");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("regressed.goldens.toml");
    std::fs::write(&path, toml::to_string(&regressed).unwrap()).unwrap();
    let run = Command::new(FLINT)
        .arg("goldens")
        .arg(&path)
        .arg("--out-dir")
        .arg(dir.join("out"))
        .output()
        .expect("run flint");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    if !text.contains("no GPU adapter") {
        assert!(!run.status.success(), "hysteresis = 0 passed:\n{text}");
        assert!(text.contains("FAIL  ascii-motion-tone-no-hold"), "{text}");
        assert!(text.contains("reversals/frame (limit"), "{text}");
        let report = std::fs::read_to_string(dir.join("out/report.json")).unwrap();
        assert!(report.contains("\"reversals_per_frame\""), "{report}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// #911: the cases of one `flint goldens` run share a process, a device and
/// now their pipelines, but no case sees what an earlier one left. Here the
/// first case loads a user style from its own folder; the second names the
/// same style from a folder that has none, and must draw as it would alone,
/// without it (#426), not with the style the first case registered. Its
/// golden is blessed from a run of that case alone, then both run in one
/// process and it must equal that byte for byte. (Its reference was once
/// its scene under `--style template:off`, which a scene that can't see
/// the style now refuses, since each scene has its own registry, #742.)
#[test]
fn a_case_cannot_see_a_user_style_an_earlier_case_loaded() {
    let root = std::env::temp_dir().join(format!("flint-911-isolation-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/scenes/styles");
    let styles = root.join("a/styles");
    std::fs::create_dir_all(&styles).unwrap();
    std::fs::create_dir_all(root.join("b")).unwrap();
    for file in ["template.shader.toml", "template.wgsl"] {
        std::fs::copy(fixtures.join(file), styles.join(file)).unwrap();
    }
    let scene = "[scene]\nname = \"Isolation\"\nversion = \"1.0\"\n\n\
                 [post_process.styles.template]\nsplit = 0.8\n";
    std::fs::write(root.join("a/seen.scene.toml"), scene).unwrap();
    std::fs::write(root.join("b/unseen.scene.toml"), scene).unwrap();
    std::fs::write(
        root.join("isolation.goldens.toml"),
        "[suite]\nname = \"isolation\"\nroot = \".\"\nwidth = 64\nheight = 48\n\n\
         [[case]]\nname = \"sees-its-style\"\nscene = \"a/seen.scene.toml\"\nmatches = []\n\n\
         [[case]]\nname = \"cannot-see-the-last-cases-style\"\n\
         scene = \"b/unseen.scene.toml\"\n",
    )
    .unwrap();
    let goldens = |extra: &[&str]| {
        let run = Command::new(FLINT)
            .arg("goldens")
            .arg(root.join("isolation.goldens.toml"))
            .arg("--out-dir")
            .arg(root.join("out"))
            .args(extra)
            .output()
            .expect("run flint");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
        (run.status.success(), text)
    };
    // The second case alone, in a process that never saw the style
    let (blessed, text) = goldens(&["--case", "cannot-see-the-last-cases-style", "--bless"]);
    if !text.contains("no GPU adapter") {
        assert!(blessed, "{text}");
        let (passed, text) = goldens(&[]);
        assert!(passed, "{text}");
        assert!(
            text.contains("PASS  cannot-see-the-last-cases-style"),
            "{text}"
        );
        assert!(text.contains("drift: none"), "{text}");
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// #1745: a list whose package the build lacks runs no case and says so,
/// case by case in the report, and `--require-packages` fails on it. No
/// package is named `no-such-package`, so this holds in any build, and it
/// stops before any GPU work.
#[test]
fn a_list_of_a_package_the_build_lacks_is_skipped_saying_why() {
    let root = run_dir("lacked-package");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(
        root.join("empty.scene.toml"),
        "[scene]\nname = \"Empty\"\nversion = \"1.0\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join("lacked.goldens.toml"),
        "[suite]\nname = \"lacked\"\npackage = \"no-such-package\"\nroot = \".\"\n\n\
         [[case]]\nname = \"never-drawn\"\nscene = \"empty.scene.toml\"\n",
    )
    .unwrap();
    let goldens = |extra: &[&str]| {
        let run = Command::new(FLINT)
            .arg("--json")
            .arg("goldens")
            .arg(root.join("lacked.goldens.toml"))
            .arg("--out-dir")
            .arg(root.join("out"))
            .args(extra)
            .output()
            .expect("run flint");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
        (
            run.status.success(),
            String::from_utf8_lossy(&run.stdout).into_owned(),
            text,
        )
    };
    let (passed, json, text) = goldens(&[]);
    assert!(passed, "{text}");
    assert!(
        text.contains("this build has no `no-such-package` package"),
        "{text}"
    );
    let doc: serde_json::Value = serde_json::from_str(&json).expect(&text);
    assert_eq!(
        doc["skipped_packages"],
        serde_json::json!(["no-such-package"])
    );
    let case = &doc["cases"][0];
    assert_eq!(case["status"], "skip", "{case}");
    assert_eq!(case["package"], "no-such-package", "{case}");

    let (passed, _, text) = goldens(&["--require-packages"]);
    assert!(!passed, "{text}");
    assert!(text.contains("--require-packages"), "{text}");

    // A list whose `with` names a package the build lacks is skipped the
    // same way, naming that one (#1811)
    std::fs::write(
        root.join("lacked.goldens.toml"),
        "[suite]\nname = \"lacked\"\nwith = [\"no-such-other\"]\nroot = \".\"\n\n\
         [[case]]\nname = \"never-drawn\"\nscene = \"empty.scene.toml\"\n",
    )
    .unwrap();
    let (passed, json, text) = goldens(&[]);
    assert!(passed, "{text}");
    assert!(
        text.contains("this build has no `no-such-other` package"),
        "{text}"
    );
    let doc: serde_json::Value = serde_json::from_str(&json).expect(&text);
    assert_eq!(
        doc["skipped_packages"],
        serde_json::json!(["no-such-other"])
    );
    assert_eq!(
        doc["lists"][0]["with"],
        serde_json::json!(["no-such-other"])
    );
    let _ = std::fs::remove_dir_all(&root);
}
