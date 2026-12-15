#!/usr/bin/env python3
"""Phase 5's gate (epic #2170, #2174): two games build against different
versions of one package from the same engine checkout. CI's `package
done-when` job runs it, after scripts/package-toy.py.

  1. A throwaway git repository holds the toy package
     (tests/fixtures/packages/toy) at two releases, made the way a real one
     is: `scripts/package-releases.py tag --baseline` tags the first; on a
     branch the second adds a script function, `toy_version()`, and
     `bash scripts/package-release.sh toy <next> --dry-run` must name only
     the toy's folder (5a's half of the gate) before the release itself
     writes it; the branch is squash-merged and `tag --before --after`
     tags it. A bare origin stands for GitHub, so the tags' messages are
     the shape the resolver reads.
  2. Game A lists toy from the first tag and game B from the second; each
     is the toy's game (tests/fixtures/packages/toy-game) in a folder
     outside the engine, and each `flint build` builds a flint and a player
     from this checkout, one after the other, in one target folder. Each
     game's pair is its own (#2216): the build's `binaries` name
     `debug/flint-games/<id>/`. A's `flint script api --json` must not
     know `toy_version` and B's must; A's playtest swings the spring, B's
     calls `toy_version()` and reads the fetched release's Cargo version.
     After B's build A's flint is asked again, unbuilt, and is still A's;
     then a build of A again must write neither game's binaries.
  3. The two `flint.lock` files differ only in toy's lines.
  4. With A's launcher moved back into `launch/` beside B's, B builds
     again (two toy versions in one `Cargo.lock`), and `cargo metadata`
     with both there writes a lock holding both. A third game C, with a
     copy of toy at A's version and other files, is refused by Flint's
     message before cargo's, naming both folders; and a game D on A's own
     tag, the same files at the same Cargo version from another folder
     (cargo's `package collision in the lockfile`), is refused too.
  5. After it the engine's `Cargo.lock` is byte for byte as before, `git
     status` is as it was, and `launch/` holds only its README.md.

Whatever happens, the launchers it made are taken out of `launch/` and the
target folder, and `Cargo.lock` is put back. On a pass the scratch folder
(games, repository, mirrors) is deleted; on a failure it is kept and named.

  python3 scripts/package-versions.py [--flint F] [--scratch DIR]

`--flint F` drives the builds with the flint F (CI passes the done-when's
bootstrap copy); without it a flint with no package is built first. The
games' builds are real debug builds of both binaries in the checkout's
target folder, so a Linux runner needs scripts/linux-build-deps.sh first.
`--scratch` is where the games and the repository go (default: the system
temp folder); a game inside the engine's folder is refused by `flint build`.
Standard library only (tomllib: Python 3.11).
"""

import importlib.util
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import tomllib
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
EXE = ".exe" if os.name == "nt" else ""
FIXTURE = REPO / "tests/fixtures/packages/toy"
GAME = REPO / "tests/fixtures/packages/toy-game"
LAUNCH = REPO / "launch"
IDS = {"a": "versions-a", "b": "versions-b", "c": "versions-c", "d": "versions-d"}
NEW_FUNCTION = "toy_version"

# package-releases.py's version rules and Git's bash, so both read alike
_spec = importlib.util.spec_from_file_location("package_releases", REPO / "scripts/package-releases.py")
releases = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(releases)


class Failed(Exception):
    pass


def say(line):
    print(f"package-versions: {line}", flush=True)


def annotate(message):
    if os.environ.get("GITHUB_ACTIONS"):
        print(f"::error title=package versions::{message}", flush=True)


def run(words, cwd, env=None, check=True, quiet=False):
    """Run `words` in `cwd`, output captured; a failure with check raises."""
    if not quiet:
        say("$ " + " ".join(str(w) for w in words) + f"   (in {cwd})")
    out = subprocess.run(
        [str(w) for w in words], cwd=cwd, capture_output=True, text=True,
        encoding="utf-8", errors="replace", env=env,
    )
    if check and out.returncode != 0:
        sys.stderr.write(out.stdout[-6000:] + out.stderr[-6000:])
        raise Failed(f"`{' '.join(str(w) for w in words)}` exited {out.returncode}")
    return out


def git(cwd, *words, check=True):
    return run(["git", "-c", "core.autocrlf=false", "-c", "commit.gpgsign=false",
                "-c", "tag.gpgsign=false", *words], cwd, check=check, quiet=True)


def target_dir():
    out = run(["cargo", "metadata", "--format-version", "1", "--no-deps", "--offline"], REPO, quiet=True)
    return Path(json.loads(out.stdout)["target_directory"])


def size_of(path):
    total = 0
    for root, _, files in os.walk(path):
        for f in files:
            try:
                total += os.lstat(os.path.join(root, f)).st_size
            except OSError:
                pass
    return total


def gb(n):
    return f"{n / 1e9:.2f} GB"


def changed_paths():
    out = git(REPO, "status", "--porcelain", "--untracked-files=all").stdout
    return {line[3:].strip().strip('"') for line in out.splitlines() if line.strip()}


def launch_entries():
    return sorted(p.name for p in LAUNCH.iterdir()) if LAUNCH.is_dir() else []


def file_url(path):
    p = str(path).replace("\\", "/")
    return "file:///" + p.lstrip("/")


# --- 1. The package's repository, released twice ---


def edit(path, old, new):
    text = path.read_text(encoding="utf-8")
    if old not in text:
        raise Failed(f"{path}: the text the gate edits isn't there any more: {old!r}")
    path.write_text(text.replace(old, new, 1), encoding="utf-8")


def add_function(package):
    """The second release's change to the toy's folder `package`:
    `toy_version()`, the toy crate's Cargo version, so a game's playtest
    reads which copy it runs."""
    player = package / "crates/flint-toy/src/player.rs"
    edit(player, "use flint_script::api::builder::kind::Int;",
         "use flint_script::api::builder::kind::{Int, Str};")
    edit(player,
         '            .run(|call, ()| call.ctx().module_state.get_mut::<Heard>().springs);\n',
         '            .run(|call, ()| call.ctx().module_state.get_mut::<Heard>().springs);\n'
         f'        m.func("{NEW_FUNCTION}", "The toy crate\'s Cargo version: the release a build fetched.")\n'
         '            .returns(Str, "its version, as 0.2.0+g<commit>")\n'
         '            .run(|_, ()| env!("CARGO_PKG_VERSION").to_string());\n')


def make_repository(scratch):
    """The toy's releases in a work tree with a bare origin; returns the
    origin's URL and the two versions."""
    tree, origin = scratch / "toy-repo", scratch / "toy-origin.git"
    for c in ["scripts/package-releases.py", "scripts/package-release.sh", "scripts/changelog.sh",
              "CHANGELOG.md", "changelog.d/README.md", "packages/engine/package.toml"]:
        (tree / c).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(REPO / c, tree / c)
    (tree / "changelog").mkdir()
    (tree / "changelog/.gitkeep").write_text("", encoding="utf-8")
    shutil.copytree(FIXTURE, tree / "packages/toy")
    first = tomllib.loads((tree / "packages/toy/package.toml").read_text(encoding="utf-8"))["package"]["version"]
    second = releases.ahead(first)

    git(scratch, "init", "-q", "--bare", str(origin))
    git(origin, "config", "uploadpack.allowFilter", "true")
    git(tree, "init", "-q", "-b", "main")
    for k, v in [("user.name", "package-versions"), ("user.email", "gate@example.invalid"),
                 ("core.autocrlf", "false")]:
        git(tree, "config", k, v)
    git(tree, "remote", "add", "origin", str(origin))
    git(tree, "add", "-A")
    git(tree, "commit", "-q", "-m", f"toy {first}")
    git(tree, "push", "-q", "origin", "main")
    git(tree, "fetch", "-q", "origin")
    py = sys.executable
    out = run([py, "scripts/package-releases.py", "tag", "--baseline", "--push", "origin"], tree)
    if f"tagged toy-v{first}" not in out.stdout:
        raise Failed(f"the baseline didn't tag toy-v{first}: {out.stdout.strip()}")

    # The second release, as a PR is made: a branch, the change, the release
    git(tree, "checkout", "-q", "-b", f"release-toy-{second}")
    add_function(tree / "packages/toy")
    git(tree, "commit", "-q", "-am", f"toy: {NEW_FUNCTION}()")
    bash = releases.bash()
    dry = run([bash, "scripts/package-release.sh", "toy", second, "--dry-run"], tree)
    named = sorted({line[6:].strip() for line in dry.stdout.splitlines()
                    if line.startswith(("--- a/", "+++ b/"))})
    if named != ["packages/toy/package.toml"]:
        raise Failed(f"package-release.sh toy {second} --dry-run names {named}: a release "
                     "changes only its folder's manifest")
    if f"toy-v{second}" not in dry.stdout:
        raise Failed(f"the dry run doesn't name the tag toy-v{second}: {dry.stdout[-800:]}")
    say(f"package-release.sh toy {second} --dry-run: its diff is packages/toy/package.toml alone")
    run([bash, "scripts/package-release.sh", "toy", second], tree)
    moved = sorted(line[3:].strip() for line in git(tree, "status", "--porcelain", "-uall").stdout.splitlines())
    if moved != ["packages/toy/package.toml"]:
        raise Failed(f"package-release.sh toy {second} changed {moved}: only the toy's manifest may move")
    git(tree, "commit", "-q", "-am", f"Release toy {second}")
    before = git(tree, "rev-parse", "main").stdout.strip()
    git(tree, "checkout", "-q", "main")
    git(tree, "merge", "-q", "--squash", f"release-toy-{second}")
    git(tree, "commit", "-q", "-m", f"toy {NEW_FUNCTION}() and its release {second} (squashed)")
    git(tree, "push", "-q", "origin", "main")
    after = git(tree, "rev-parse", "main").stdout.strip()
    out = run([py, "scripts/package-releases.py", "tag", "--before", before, "--after", after,
               "--push", "origin"], tree)
    if f"tagged toy-v{second}" not in out.stdout:
        raise Failed(f"the workflow's step didn't tag toy-v{second}: {out.stdout.strip()}")
    listed = json.loads(run([py, "scripts/package-releases.py", "list", "--json"], tree, quiet=True).stdout)
    toys = sorted(r["version"] for r in listed if r["package"] == "toy")
    if toys != sorted([first, second]):
        raise Failed(f"the repository's releases of toy are {toys}, wanted {first} and {second}")
    say(f"toy-repo: toy-v{first} (the baseline) and toy-v{second} ({NEW_FUNCTION}()), annotated, on a bare origin")
    return file_url(origin), first, second


# --- 2. The games ---


def make_game(scratch, key, packages_line, extra=None):
    game = scratch / f"game-{key}"
    shutil.copytree(GAME, game)
    schemas = str(REPO / "schemas").replace("\\", "/")
    text = (game / "flint.toml").read_text(encoding="utf-8")
    text = text.replace('id = "toy-game"', f'id = "{IDS[key]}"').replace("../../../../schemas", schemas)
    if f'id = "{IDS[key]}"' not in text or schemas not in text:
        raise Failed(f"tests/fixtures/packages/toy-game/flint.toml changed: the gate rewrites its id and schemas")
    (game / "flint.toml").write_text(f"{text}\n[packages]\n{packages_line}\n", encoding="utf-8")
    if extra:
        extra(game)
    return game


class Builds:
    def __init__(self, flint, cache, target):
        self.flint, self.cache, self.target, self.times = flint, cache, target, {}
        self.binaries = {}

    def env(self):
        env = dict(os.environ)
        env["FLINT_PACKAGE_CACHE"] = str(self.cache)
        env.pop("FLINT_PACKAGE_SOURCE", None)
        env["GIT_TERMINAL_PROMPT"] = "0"
        return env

    def build(self, game, label, check=True):
        start = time.monotonic()
        out = run([self.flint, "--json", "build"], game, env=self.env(), check=False)
        took = time.monotonic() - start
        self.times[label] = took
        if check and out.returncode != 0:
            sys.stderr.write(out.stderr[-8000:])
            raise Failed(f"`flint build` of {game.name} ({label}) failed: {error_of(out)}")
        say(f"flint build {game.name} ({label}): {took:.1f} s, exit {out.returncode}")
        if out.returncode == 0:
            self.binaries[game] = binaries_of(out, game)
        return out

    def built(self, game, name="flint"):
        """game's own binary, where its last build said it is (#2216: each
        game's pair in `<profile>/flint-games/<id>/`)."""
        return self.binaries[game][name]


def binaries_of(out, game):
    """`flint build --json`'s `binaries`, each a path, read from the game's
    folder when relative; each must be the game's own, not the checkout's
    shared `target/debug/flint` (#2216)."""
    doc = json.loads(out.stdout)
    binaries = {b: Path(p) if Path(p).is_absolute() else game / p for b, p in doc["binaries"].items()}
    for name, path in binaries.items():
        if path.parent.name != IDS[game.name.removeprefix("game-")] or path.parent.parent.name != "flint-games":
            raise Failed(f"{game.name}'s build put its {name} at {path}: wanted its own folder, "
                         f"debug/flint-games/<id>/ (#2216)")
        if not path.is_file():
            raise Failed(f"{game.name}'s build names {path} as its {name}, and there is no such file")
    return binaries


def stamp(path):
    s = path.stat()
    return s.st_size, s.st_mtime_ns


def error_of(out):
    """A failed build's words: `flint build --json`'s `error` (a string), or
    the error document's message when the command itself failed."""
    try:
        error = json.loads(out.stdout).get("error") or ""
    except json.JSONDecodeError:
        return (out.stderr.strip().splitlines() or [""])[-1]
    return error.get("message", "") if isinstance(error, dict) else str(error)


def ask(flint, game, words):
    out = run([flint, "--json", *words], game, check=False)
    try:
        doc = json.loads(out.stdout)
    except json.JSONDecodeError:
        sys.stderr.write(out.stderr[-4000:])
        raise Failed(f"{game.name}'s flint: `{' '.join(words)}` printed no JSON document (exit {out.returncode})")
    return out.returncode, doc


def toy_functions(flint, game):
    code, doc = ask(flint, game, ["script", "api", "--filter", "toy"])
    if code != 0:
        raise Failed(f"{game.name}'s flint: `script api` exited {code}")
    return sorted({f["name"] for f in doc.get("functions", []) if f.get("module") == "toy"})


def check_game(builds, game, version, knows):
    """What game's own flint, just built, says: its toy's version and
    functions, then a playtest."""
    flint = builds.built(game)
    functions = toy_functions(flint, game)
    if knows and NEW_FUNCTION not in functions:
        raise Failed(f"{game.name}'s flint (toy {version}) doesn't know {NEW_FUNCTION}: {functions}")
    if not knows and NEW_FUNCTION in functions:
        raise Failed(f"{game.name}'s flint knows {NEW_FUNCTION}, which toy {version} doesn't have: its build "
                     f"took another toy than the tag it lists (its functions: {functions})")
    if not {"toy_springs", "toy_steps"} <= set(functions):
        raise Failed(f"{game.name}'s flint has the toy module's functions {functions}")
    code, listed = ask(flint, game, ["package", "list", "--built"])
    toy = next((p for p in listed.get("packages", []) if p["name"] == "toy"), None)
    if code != 0 or not toy or toy.get("version") != version:
        raise Failed(f"{game.name}'s flint lists toy as {toy and toy.get('version')}, wanted {version}")
    say(f"{game.name}'s flint: toy {version}, functions {', '.join(functions)}")
    scene = game / "scenes/spring.scene.toml"
    script = game / "playtests" / ("version.rhai" if knows else "swing.rhai")
    code, report = ask(flint, game, ["playtest", scene, "--test-script", script, "--timeout", "10"])
    log = report.get("log", {})
    if code != 0 or not report.get("passed"):
        raise Failed(f"{game.name}'s playtest ({script.name}) failed: {report.get('failures')}")
    if knows:
        heard = str(log.get("version", ""))
        if not heard.startswith(f"{version}+g"):
            raise Failed(f"{game.name}'s playtest called {NEW_FUNCTION}() and heard {heard!r}, "
                         f"wanted {version}+g<commit>")
        say(f"{game.name}'s playtest called {NEW_FUNCTION}(): {heard}")
    else:
        say(f"{game.name}'s playtest: {log.get('steps')} fixed steps pulled, bob swung to "
            f"x = {log.get('lowest', 0):.3f} m")
    return functions


VERSION_SCRIPT = f"""// Game B's playtest (#2174): its toy is the second release, so the
// script calls the function that release added, once the spring has been
// pulled a while.
fn on_update() {{
    if toy_steps() >= 30 {{
        test_log("version", {NEW_FUNCTION}());
        test_log("steps", toy_steps());
        test_pass();
    }}
}}
"""


# --- 3. The locks ---


def lock_sections(text):
    sections, at = {"": []}, ""
    for line in text.replace("\r\n", "\n").splitlines():
        if line.startswith("["):
            at = line.strip()
            sections[at] = []
        else:
            sections[at].append(line)
    return sections


def check_locks(a, b, first, second):
    la, lb = (lock_sections((g / "flint.lock").read_text(encoding="utf-8")) for g in (a, b))
    if set(la) != set(lb):
        raise Failed(f"the two flint.lock files have other tables: {sorted(set(la) ^ set(lb))}")
    differ = sorted(k for k in la if la[k] != lb[k])
    if differ != ["[packages.toy]"]:
        raise Failed(f"the two flint.lock files differ in {differ}: only toy's lines may")
    for lock, version in ((la, first), (lb, second)):
        lines = lock["[packages.toy]"]
        if f'version = "{version}"' not in lines or f'tag = "toy-v{version}"' not in lines:
            raise Failed(f"a flint.lock's toy is {lines}, wanted {version} from toy-v{version}")
    lines = [l for l in la["[packages.toy]"] if l not in lb["[packages.toy]"]]
    say(f"the two flint.lock files differ only in [packages.toy]: {len(lines)} of its lines")


# --- 4. Both launchers at once ---


def toys_in_lock(text):
    out, name = [], None
    for line in text.replace("\r\n", "\n").splitlines():
        if line.startswith("name = "):
            name = line.split('"')[1]
        elif line.startswith("version = ") and name == "flint-toy":
            out.append(line.split('"')[1])
            name = None
    return sorted(out)


def both_at_once(builds, a, b, first, second, lock_before):
    parked = builds.target / "flint-launch"
    shutil.move(str(parked / IDS["a"]), str(LAUNCH / IDS["a"]))
    say(f"moved game A's launcher back into launch/{IDS['a']}/ beside game B's")
    builds.build(b, "B again, A's launcher in the workspace")
    # Both in the workspace: one resolve writes a lock with both versions
    shutil.move(str(parked / IDS["b"]), str(LAUNCH / IDS["b"]))
    try:
        run(["cargo", "metadata", "--format-version", "1", "--offline"], REPO)
        toys = toys_in_lock((REPO / "Cargo.lock").read_text(encoding="utf-8"))
    finally:
        (REPO / "Cargo.lock").write_bytes(lock_before)
        shutil.move(str(LAUNCH / IDS["b"]), str(parked / IDS["b"]))
    if len(toys) != 2 or not toys[0].startswith(f"{first}+g") or not toys[1].startswith(f"{second}+g"):
        raise Failed(f"with both launchers in the workspace Cargo.lock holds flint-toy {toys}: "
                     f"wanted {first}+g.. and {second}+g..")
    say(f"both launchers in the workspace: one Cargo.lock holds flint-toy {toys[0]} and {toys[1]}")
    return toys


def refused(builds, game, label, wants):
    out = builds.build(game, label, check=False)
    message = error_of(out)
    said = out.stdout + out.stderr
    if out.returncode == 0:
        raise Failed(f"{game.name} built with game A's launcher in the workspace: "
                     f"Flint should have refused it ({label})")
    if "package collision" in said or "Compiling " in said:
        raise Failed(f"{game.name} reached cargo before it was refused ({label}): {said[-1500:]}")
    missing = [w for w in wants if w not in message]
    if missing:
        raise Failed(f"{game.name}'s refusal ({label}) doesn't say {missing}: {message}")
    say(f"{game.name} refused before cargo: {message}")
    return message


def toy_copy(first):
    """Game C's own copy of toy at A's version, with other files (the
    second release's function)."""
    def put(game):
        copy = game / "vendor/toy"
        shutil.copytree(FIXTURE, copy)
        add_function(copy)
    return put


# --- The run ---


def gate(args, state):
    scratch = state["scratch"]
    target = state["target"]
    flint = args["flint"]
    url, first, second = make_repository(scratch)
    builds = Builds(flint, scratch / "cache", target)
    state["builds"] = builds

    a = make_game(scratch, "a", f'toy = {{ version = "*", git = "{url}", tag = "toy-v{first}" }}')
    b = make_game(scratch, "b", f'toy = {{ version = "*", git = "{url}", tag = "toy-v{second}" }}',
                  lambda g: (g / "playtests/version.rhai").write_text(VERSION_SCRIPT, encoding="utf-8"))

    disk_before = size_of(target)
    builds.build(a, "A cold")
    a_functions = check_game(builds, a, first, knows=False)
    builds.build(b, "B warm")
    b_functions = check_game(builds, b, second, knows=True)
    # A's own flint is still A's after B's build, with no build of A (#2216)
    if builds.built(a) == builds.built(b):
        raise Failed(f"games A and B were given one flint: {builds.built(a)}")
    a_again = check_game(builds, a, first, knows=False)
    if a_again != a_functions:
        raise Failed(f"{a.name}'s flint, asked again after B's build, has {a_again}, not {a_functions}")
    say(f"{a.name}'s flint, asked again after B's build with no build of A: still toy {first}")
    # And a build of A again links and copies nothing: neither game's pair moves
    before = {g: {n: stamp(p) for n, p in builds.binaries[g].items()} for g in (a, b)}
    builds.build(a, "A again, nothing new")
    after = {g: {n: stamp(p) for n, p in builds.binaries[g].items()} for g in (a, b)}
    if after != before:
        moved = [f"{g.name}'s {n}" for g in (a, b) for n in before[g] if before[g][n] != after[g][n]]
        raise Failed(f"building A again, with nothing new, wrote {', '.join(moved)}")
    if NEW_FUNCTION in toy_functions(builds.built(a), a):
        raise Failed(f"{a.name}'s flint, built again after B's, knows {NEW_FUNCTION}")
    say("building A again linked nothing: both games' binaries are as they were")
    check_locks(a, b, first, second)

    toys = both_at_once(builds, a, b, first, second, state["lock"])
    c = make_game(scratch, "c", 'toy = { version = "*", path = "vendor/toy" }', toy_copy(first))
    c_said = refused(builds, c, "C beside A's launcher: other files at A's version",
                     [f"toy {first} is in two folders with different files", f"game `{IDS['a']}`'s", "Bump"])
    d = make_game(scratch, "d", f'toy = {{ version = "*", git = "{url}", tag = "toy-v{first}" }}')
    d_said = refused(builds, d, "D beside A's launcher: A's own tag from another folder",
                     [f"toy {first} is in two folders at once", "to the lock once"])
    shutil.move(str(LAUNCH / IDS["a"]), str(target / "flint-launch" / IDS["a"]))
    disk_after = size_of(target)

    state["numbers"] = {
        "times": builds.times,
        "target_grew": disk_after - disk_before,
        "target": disk_after,
        "scratch": size_of(scratch),
        "functions": {"a": a_functions, "b": b_functions},
        "lock_toys": toys,
        "refusals": {"c": c_said, "d": d_said},
    }


def clean_up(state):
    """Every launcher the gate made out of launch/ and the target folder,
    each game's copied binaries, and Cargo.lock as it was."""
    for key in IDS.values():
        # The launchers, and each game's own pair (#2216)
        kept = state["target"] / "debug" / "flint-games" / key
        for where in (LAUNCH / key, state["target"] / "flint-launch" / key, kept):
            if where.exists():
                shutil.rmtree(where, ignore_errors=True)
    if (REPO / "Cargo.lock").read_bytes() != state["lock"]:
        (REPO / "Cargo.lock").write_bytes(state["lock"])


def bootstrap(args, scratch, target):
    if args.get("flint"):
        source = Path(args["flint"]).resolve()
        if not source.is_file() and Path(f"{source}{EXE}").is_file():
            source = Path(f"{source}{EXE}")  # one spelling for ci.sh on Windows too
        if not source.is_file():
            raise Failed(f"--flint {args['flint']}: no such file (CI's is the done-when's bootstrap copy)")
    else:
        start = time.monotonic()
        run(["cargo", "build", "-q", "-p", "flint-cli", "--no-default-features", "--bin", "flint"], REPO)
        say(f"the bootstrap flint (no package) built in {time.monotonic() - start:.0f} s")
        source = target / "debug" / f"flint{EXE}"
    copy = scratch / "bootstrap" / f"flint{EXE}"
    copy.parent.mkdir(parents=True)
    shutil.copy2(source, copy)
    return copy


def parse(argv):
    out, i = {}, 0
    while i < len(argv):
        if argv[i] in ("--flint", "--scratch") and i + 1 < len(argv):
            out[argv[i][2:]] = argv[i + 1]
            i += 2
        else:
            print(__doc__, file=sys.stderr)
            sys.exit(2)
    return out


def main(argv):
    args = parse(argv)
    if launch_entries() != ["README.md"]:
        print(f"package-versions: launch/ holds {launch_entries()}: only its README.md may be there", file=sys.stderr)
        return 2
    base = Path(args["scratch"]).resolve() if args.get("scratch") else Path(tempfile.gettempdir())
    base.mkdir(parents=True, exist_ok=True)
    scratch = Path(tempfile.mkdtemp(prefix="flint-package-versions-", dir=base))
    target = target_dir()
    state = {"scratch": scratch, "target": target, "lock": (REPO / "Cargo.lock").read_bytes(),
             "changed": changed_paths()}
    started = time.monotonic()
    try:
        args["flint"] = bootstrap(args, scratch, target)
        gate(args, state)
        clean_up(state)
        if (REPO / "Cargo.lock").read_bytes() != state["lock"]:
            raise Failed("Cargo.lock isn't byte for byte what it was")
        if changed_paths() != state["changed"]:
            raise Failed(f"git status moved: {sorted(changed_paths() ^ state['changed'])}")
        if launch_entries() != ["README.md"]:
            raise Failed(f"launch/ holds {launch_entries()} after the run")
        say("after it: Cargo.lock byte for byte as before, git status as it was, launch/ holds only README.md")
    except Failed as e:
        print(f"package-versions: FAIL {e}", file=sys.stderr)
        annotate(str(e))
        clean_up(state)
        print(f"package-versions: the scratch folder is kept: {scratch}", file=sys.stderr)
        return 1
    except BaseException:
        clean_up(state)
        print(f"package-versions: the scratch folder is kept: {scratch}", file=sys.stderr)
        raise
    n = state["numbers"]
    times = ", ".join(f"{k} {v:.1f} s" for k, v in n["times"].items())
    say(f"times: {times}; the whole run {time.monotonic() - started:.0f} s")
    say(f"disk: the target folder grew {gb(n['target_grew'])} (now {gb(n['target'])}); "
        f"the scratch folder (games, repository, mirrors, .flint/packages) {gb(n['scratch'])}")
    print("package-versions: numbers " + json.dumps(n), flush=True)
    shutil.rmtree(scratch, ignore_errors=True)
    print("package-versions: ok")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
