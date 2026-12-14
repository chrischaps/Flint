#!/usr/bin/env python3
"""A breaking change needs its bump (#2118, ADR 0145 sections 2, 3 and 13).

The kernel's and each package's public surface is compared with its last
release, and a change that removes or narrows something a game or another
package builds against fails unless the version is ahead of that release by
a minor (a major from 1.0). An addition never fails: it asks for a patch at
the next release, which the check prints as a note.

**The data half** (what a game sees; this script, locally and in CI's
headless job) is built from what the binary already answers, run from the
engine checkout's root:

- `flint script api --json`: each declared function by module, with its
  arity and parameter kinds (and its return's, a note when it moves), and
  the callbacks, which are the kernel's;
- `flint schema --format json --schemas schemas`: each component and scene
  table with every field's type, default, `required` and enum values, and
  each archetype with its components and defaults, owned by the file that
  declares them (or a manifest's `[provides] fields` line that names them);
- `flint package list --built --json`: commands, flags (and the values a
  package's flag lines name), specs and model parts, by manifest;
- `flint <command> --help` for every command path: each command's flags,
  owned by the command's package unless a package's `flags` lists the line;
- `flint render --list-styles --json`: each style and its keys with their
  defaults, a package's when its `fields` names `post_process.styles.<name>`;
- the looks: `packages/<name>/styles/*.look.toml` (and the kernel's
  `styles/*.look.toml`).

**What a release keeps**: `packages/<name>/surface.txt`, the surface at that
release, one item a line (`kind<TAB>key<TAB>value`, sorted) under a
`version` line. A release writes it (`--record`, which
`scripts/package-release.sh` runs) and nothing else does, so it is the
surface of the version its `version` line names, and a release PR's diff of
it is what moved since the last release. The baseline is that file at the
package's newest release tag `<name>-v<version>` (#2117); with no tag, at
the base the branch is compared with (`--base`, default `origin/main`'s
merge base; CI passes `HEAD^1`, the base side of the PR's merge commit).

Each package, the kernel (`engine`, numbered by its `api`) included:

- `surface.txt`'s `version` must be the manifest's (else: record it);
- when the version moved since the baseline, `surface.txt` must be today's
  surface (a release records what it releases); when it didn't, the file
  must be the baseline's, byte for byte in its items (only a release
  rewrites it);
- each baseline item that is gone, or changed in a way that breaks, is
  breaking: an item removed (a function's arity, a component, a field, a
  command, a flag, a style key, a look, ...), a field's type changed, its
  default changed (a scene that leaves it out changes with no edit), a
  field now required or an enum value gone, a component closed, a
  parameter's kind narrowed (`num` to `int`, `any` to anything), an
  archetype's component or default changed, a callback's parameters
  changed. Then the manifest's version must be at least the baseline's
  next minor below 1.0 (its next major from 1.0); the failure names each
  item, the package and the version, and `--bump <name>` sets it.

A package this binary wasn't built with is skipped, saying so: its
surface would read as all removed.

**The Rust half** (`--rust`, CI's `package api (Rust)` job): `flint-package`
for the kernel, and for a package each crate of it that a crate of another
package depends on (through `[requires]` or a `[with.<name>]` part, read
from `cargo metadata`); a crate nothing else depends on has no Rust surface
(ADR 0145 section 3). Each is held to its baseline commit by
`cargo semver-checks check-release --baseline-rev <rev> --release-type
minor`: exit 100 is a change that needs a major in Cargo's terms, a minor
of the package below 1.0. A crate whose folder didn't change since the
baseline, or whose package is already a minor ahead, is skipped. Without
`cargo semver-checks` installed (as on this machine: `cargo install` is
refused) it says so and passes.

**The kernel crates package crates name** (#2141, ADR 0145 section 2):
flint-core, flint-ecs, flint-render, flint-runtime and flint-script, each
one the branch touched held to the branch's base the same way, each
finding printed naming the package source (read at the base) that uses
the item, or that none does. One fails only when a package crate names the
item and its lint is a removal or a change of it (`break` lines; the
kernel's api needs its next minor); a field or variant added, an auto
trait gone, and anything nobody names, are `note` lines (`breaks_a_package`
says why). `--measure <n> [--upto <rev>]` asks the same of the last n
commits on `<rev>`'s first-parent line that touched one, each against its
parent, and prints a table: findings, those a package crate names, and
those that would have failed.

  python3 scripts/package-api-check.py [--flint <exe>] [--base <rev>] [--package <name>]...
  python3 scripts/package-api-check.py --record [<name>...] [--flint <exe>]
  python3 scripts/package-api-check.py --bump <name> [--flint <exe>]
  python3 scripts/package-api-check.py --show <name> [--flint <exe>]
  python3 scripts/package-api-check.py --rust [--base <rev>]
  python3 scripts/package-api-check.py --measure <n> [--upto <rev>]
  python3 scripts/package-api-check.py --self-test
"""

import importlib.util
import json
import os
import re
import subprocess
import sys
import tempfile
import tomllib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
SURFACE = "surface.txt"
KERNEL = "engine"

_spec = importlib.util.spec_from_file_location("package_releases", REPO / "scripts" / "package-releases.py")
rel = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(rel)

HEADER = """\
# The public surface of `{name}` at its release {version} (ADR 0145 section 3, #2118).
# A release writes it (`python3 scripts/package-api-check.py --record {name}`, which
# scripts/package-release.sh runs); the bump check compares each PR with it. Not by hand.
"""


class Failed(Exception):
    pass


# --- The surface: (kind, key) -> value ---------------------------------------


def jdump(v):
    return json.dumps(v, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def tidy(v):
    """Numbers as a person would write them (f32 defaults read 0.800000011920929)."""
    if isinstance(v, float):
        r = float(f"{v:.6g}")
        return int(r) if r.is_integer() and abs(r) < 1e15 else r
    if isinstance(v, list):
        return [tidy(x) for x in v]
    if isinstance(v, dict):
        return {k: tidy(x) for k, x in v.items()}
    return v


def run_flint(flint, *args, json_out=True):
    p = subprocess.run([flint, *args], cwd=REPO, capture_output=True, text=True,
                       encoding="utf-8", errors="replace")
    if not json_out:
        return p
    try:
        return json.loads(p.stdout)
    except ValueError:
        raise Failed(f"`flint {' '.join(args)}` gave no JSON (exit {p.returncode}):\n{p.stderr.strip()[-2000:]}")


def owner_of_file(path):
    """`packages/<name>/...` is <name>'s; anything else in the engine the kernel's."""
    m = re.match(r"^packages/([^/]+)/", (path or "").replace("\\", "/"))
    return m.group(1) if m else KERNEL


def wild(pattern, item):
    """A manifest line naming `item`: exactly, or `a.b.*` for everything under a.b."""
    if pattern.endswith(".*"):
        return item.startswith(pattern[:-1])
    return pattern == item


def fn_value(f):
    params = ", ".join(p.get("kind") or "any" for p in f.get("params", []))
    ret = (f.get("returns") or {}).get("kind")
    return f"({params})" + (f" -> {ret}" if ret else "")


def field_value(f):
    v = {"type": f.get("type"), "required": bool(f.get("required"))}
    for k in ("default", "values", "element", "kinds"):
        if k in f:
            v[k] = tidy(f[k])
    return jdump(v)


def collect(flint):
    """Every package's surface, by package, from this binary: ({name: {(kind,
    key): value}}, the packages it was built with, the manifests)."""
    listing = run_flint(flint, "--json", "package", "list", "--built")
    built = {p["name"] for p in listing["packages"]}
    manifests = {}
    for path in sorted((REPO / "packages").glob("*/package.toml")):
        with open(path, "rb") as f:
            data = tomllib.load(f)
        name = data["package"]["name"]
        provides = data.get("provides", {})
        manifests[name] = {"data": data, "provides": provides}
    out = {name: {} for name in manifests}

    def put(owner, kind, key, value=""):
        out.setdefault(owner, {})
        prev = out[owner].get((kind, key))
        if prev is not None and prev != value:
            value = " | ".join(sorted(set(prev.split(" | ")) | {value}))
        out[owner][(kind, key)] = value

    def owner_by(list_key, item, default=KERNEL):
        for name, m in manifests.items():
            if any(wild(p, item) for p in m["provides"].get(list_key, [])):
                return name
        return default

    # Script functions and callbacks
    api = run_flint(flint, "--json", "script", "api")
    for f in api["functions"]:
        if not f.get("declared"):
            continue
        module = f["module"]
        owner = owner_by("script_modules", module)
        put(owner, "fn", f"{module}::{f['name']}/{len(f.get('params', []))}", fn_value(f))
    for c in api["callbacks"]:
        put(KERNEL, "callback", c["name"], "(" + ", ".join(c.get("params", [])) + ")")

    # Components, scene tables, archetypes
    schema = run_flint(flint, "schema", "--format", "json", "--schemas", "schemas")

    def fields(kind, comp, comp_owner, prefix, table):
        for fname, f in sorted(table.items()):
            path = f"{comp}.{prefix}{fname}"
            owner = owner_by("fields", path, None) or (owner_of_file(f["file"]) if f.get("file") else comp_owner)
            put(owner, kind, path, field_value(f))
            if isinstance(f.get("fields"), dict):
                fields(kind, comp, owner, f"{prefix}{fname}.", f["fields"])

    for section, kind in (("components", "component"), ("tables", "table")):
        for name, c in sorted(schema[section].items()):
            owner = owner_of_file(c.get("declared_in"))
            put(owner, kind, name, jdump({"open": bool(c.get("open"))}))
            fields(f"{kind}_field", name, owner, "", c.get("fields", {}))
    for name, a in sorted(schema["archetypes"].items()):
        owner = owner_of_file(a.get("declared_in"))
        put(owner, "archetype", name, jdump({"components": sorted(a.get("components", []))}))
        for comp, table in sorted(a.get("defaults", {}).items()):
            for fname, value in sorted(table.items()):
                where = a.get("default_files", {}).get(comp, {}).get(fname)
                put(owner_of_file(where) if where else owner, "default",
                    f"{name}.{comp}.{fname}", jdump(tidy(value)))

    # Commands and flags: every command path, its owner the package whose
    # [provides] commands names it or its nearest ancestor
    listed = {}
    for name, m in manifests.items():
        for cmd in m["provides"].get("commands", []):
            listed[cmd] = name
        for line in m["provides"].get("flags", []):
            put(name, "flag", line)
        for spec in m["provides"].get("specs", []):
            put(name, "spec", spec)
        for part in m["provides"].get("model_parts", []):
            put(name, "model_part", part)

    def command_owner(path):
        words = path.split()
        while words:
            if " ".join(words) in listed:
                return listed[" ".join(words)]
            words.pop()
        return KERNEL

    helps = {}

    def help_of(path):
        p = run_flint(flint, *path.split(), "--help", json_out=False)
        return path, (parse_help(p.stdout) if p.returncode == 0 else None)

    root = parse_help(run_flint(flint, "--help", json_out=False).stdout)
    global_flags = root["flags"]
    todo = sorted(set(root["commands"]) | set(listed))
    with ThreadPoolExecutor(max_workers=8) as pool:
        while todo:
            batch, todo = todo, []
            for path, parsed in pool.map(help_of, batch):
                helps[path] = parsed
                if parsed:
                    todo += [f"{path} {c}" for c in sorted(parsed["commands"]) if f"{path} {c}" not in helps]
    flag_lines = {line: name for name, m in manifests.items() for line in m["provides"].get("flags", [])}
    for flag in sorted(global_flags - {"--help", "--version"}):
        put(KERNEL, "flag", flag)
    for path, parsed in sorted(helps.items()):
        if parsed is None:
            continue
        owner = command_owner(path)
        put(owner, "command", path)
        for flag in sorted(parsed["flags"] - global_flags):
            line = f"{path} {flag}"
            if line not in flag_lines:
                put(owner, "flag", line)

    # Styles and their keys
    styles = run_flint(flint, "render", "--list-styles", "--json")
    styles = styles if isinstance(styles, list) else styles.get("styles", [])
    for s in styles:
        owner = owner_by("fields", f"post_process.styles.{s['name']}")
        put(owner, "style", s["name"])
        for p in s.get("params", []):
            put(owner, "style_key", f"{s['name']}.{p['key']}",
                jdump({"default": tidy(p.get("default")), "integer": bool(p.get("integer"))}))
        for o in s.get("options", []):
            put(owner, "style_key", f"{s['name']}.{o['name']}",
                jdump({"default": o.get("default"), "values": o.get("choices", []), "open": bool(o.get("open"))}))
        for c in s.get("colors", []):
            put(owner, "style_key", f"{s['name']}.{c['key']}", jdump({"default": tidy(c.get("default"))}))

    # Looks: a package's styles/<name>.look.toml, and the kernel's
    for look in sorted((REPO / "packages").glob("*/styles/*.look.toml")):
        put(look.parent.parent.name, "look", look.name[: -len(".look.toml")])
    for look in sorted((REPO / "styles").glob("*.look.toml")):
        put(KERNEL, "look", look.name[: -len(".look.toml")])

    return out, built, manifests


HELP_FLAG_RE = re.compile(r"^\s+(?:-\w(?:,\s+|\s+))?(--[a-z0-9][a-z0-9-]*)")
HELP_CMD_RE = re.compile(r"^\s{2}([a-z0-9][a-z0-9-]*)\s")


def parse_help(text):
    flags, commands, section = set(), set(), None
    for line in text.splitlines():
        if line and not line.startswith(" "):
            section = line.rstrip(":").strip().lower()
            continue
        if section == "commands":
            m = HELP_CMD_RE.match(line)
            if m and m.group(1) != "help":
                commands.add(m.group(1))
        else:
            m = HELP_FLAG_RE.match(line)
            if m:
                flags.add(m.group(1))
    return {"flags": flags, "commands": commands}


# --- surface.txt ---------------------------------------------------------------


def render(name, version, items):
    lines = [HEADER.format(name=name, version=version), f"version\t{version}\n"]
    for (kind, key), value in sorted(items.items()):
        lines.append(f"{kind}\t{key}\t{value}\n" if value else f"{kind}\t{key}\n")
    return "".join(lines)


def parse(text):
    """A surface.txt as (its version, its items), or None for no file."""
    if text is None:
        return None
    version, items = None, {}
    for line in text.replace("\r\n", "\n").split("\n"):
        if not line or line.startswith("#"):
            continue
        parts = line.split("\t")
        if parts[0] == "version":
            version = parts[1]
        elif len(parts) >= 2:
            items[(parts[0], parts[1])] = parts[2] if len(parts) > 2 else ""
    return version, items


# --- Comparing two surfaces ----------------------------------------------------

# A kind a parameter can be given as, and what each kind also takes
WIDER = {
    "int": {"num", "any"},
    "num": {"any"},
    "entity": {"entity?", "entity or ()", "any"},
    "entity?": {"entity or ()", "any"},
    "entity or ()": {"entity?", "any"},
}


def takes(new, old):
    """Does a parameter of kind `new` take every value one of kind `old` did?"""
    return new == old or new == "any" or new in WIDER.get(old, {"any"})


def signature(s):
    m = re.match(r"^\((.*?)\)(?: -> (.+))?$", s)
    if not m:
        return [], None
    return [k.strip() for k in m.group(1).split(",") if k.strip()], m.group(2)


def change(kind, old, new):
    """(breaking, what) for one item in both surfaces whose value moved."""
    if kind == "fn":
        olds, news = old.split(" | "), new.split(" | ")
        narrowed, returns = [], False
        for o in olds:
            op, oret = signature(o)
            fits = [n for n in news if all(takes(nk, ok) for nk, ok in zip(signature(n)[0], op))]
            if not fits:
                narrowed.append(o)
            elif all(signature(n)[1] != oret for n in fits):
                returns = True
        if narrowed:
            return True, f"a parameter's kind narrowed: {old} is now {new}"
        return False, f"its return moved: {old} is now {new}" if returns else f"widened: {old} is now {new}"
    if kind == "callback":
        return True, f"its parameters changed: {old} is now {new}"
    try:
        o, n = json.loads(old or "{}"), json.loads(new or "{}")
    except ValueError:
        return True, f"{old} is now {new}"
    if not isinstance(o, dict) or not isinstance(n, dict):
        return True, f"{old} is now {new}"
    why = []
    for k in ("type", "element", "kinds"):
        if o.get(k) != n.get(k):
            why.append(f"its {'type' if k == 'type' else k} changed: {jdump(o.get(k))} is now {jdump(n.get(k))}")
    if o.get("default") != n.get("default"):
        why.append(f"its default changed: {jdump(o.get('default'))} is now {jdump(n.get('default'))}")
    if not o.get("required") and n.get("required"):
        why.append("it is now required")
    gone = [v for v in o.get("values", []) or [] if v not in (n.get("values") or [])]
    if gone and not n.get("open"):
        why.append(f"values gone: {', '.join(map(str, gone))}")
    if o.get("open") and n.get("open") is False and "values" not in o:
        why.append("it is closed now: an unknown field is refused")
    cgone = [c for c in o.get("components", []) if c not in n.get("components", [])]
    if cgone:
        why.append(f"components gone: {', '.join(cgone)}")
    if why:
        return True, "; ".join(why)
    return False, f"widened: {old} is now {new}"


def compare(old, new):
    """Every difference between two surfaces: (kind, key, what, breaking, detail)."""
    out = []
    for item in sorted(set(old) | set(new)):
        kind, key = item
        if item not in new:
            out.append((kind, key, "removed", True, old[item]))
        elif item not in old:
            out.append((kind, key, "added", False, new[item]))
        elif old[item] != new[item]:
            breaking, detail = change(kind, old[item], new[item])
            out.append((kind, key, "changed", breaking, detail))
    return out


def next_breaking(ver):
    """The first version a breaking change may take after `ver`."""
    major, minor, _, _ = rel.version(ver)
    return f"0.{minor + 1}.0" if major == 0 else f"{major + 1}.0.0"


def at_least(head, need):
    return rel.order(rel.version(head)) >= rel.order(rel.version(need))


# --- Judging one package ---------------------------------------------------------


def judge(name, head_version, recorded, current, base):
    """Problems (each a failure) and notes for one package.

    `recorded`: surface.txt at HEAD as (version, items), or None.
    `current`: the surface the binary gives.
    `base`: (version, items or None, where) of the baseline, or None."""
    problems, notes = [], []
    record = f"python3 scripts/package-api-check.py --record {name}"
    if recorded is None:
        problems.append(f"{name}: packages/{name}/{SURFACE} is missing: {record}")
        recorded = (None, {})
    elif recorded[0] != head_version:
        problems.append(
            f"{name}: packages/{name}/{SURFACE} records {recorded[0]}, the manifest says {head_version}: "
            f"a release records its surface: {record}")
    base_items = base[1] if base else None
    moved = base is None or base_items is None or base[0] != head_version
    if moved:
        if recorded[1] != current:
            drift = compare(recorded[1], current)
            sample = "; ".join(f"{k} {key} {w}" for k, key, w, _, _ in drift[:3])
            problems.append(
                f"{name}: the version moved to {head_version}, and packages/{name}/{SURFACE} isn't the "
                f"surface it releases ({len(drift)} item(s) differ: {sample}): {record}")
    elif recorded[1] != base_items:
        problems.append(
            f"{name}: packages/{name}/{SURFACE} changed with no release ({head_version} is the "
            f"baseline's version): only a release rewrites it; restore it from {base[2]}")
    if base_items is None:
        if base is None:
            notes.append(f"{name}: no baseline (no release tag, nothing at the base): nothing to compare")
        else:
            notes.append(f"{name}: no {SURFACE} at {base[2]}: nothing to compare")
        return problems, notes, []
    changes = compare(base_items, current)
    breaking = [c for c in changes if c[3]]
    if breaking:
        need = next_breaking(base[0])
        kind_of = "a minor below 1.0" if rel.version(base[0])[0] == 0 else "a major"
        if not at_least(head_version, need):
            lines = [f"  {k} {key}: {what}" + (f" ({detail})" if what == "changed" else "")
                     for k, key, what, _, detail in breaking]
            bump = (f"bash scripts/package-release.sh engine {need}" if name == KERNEL
                    else f"python3 scripts/package-api-check.py --bump {name}")
            problems.append(
                f"{name}: {len(breaking)} breaking change(s) since {base[2]} ({base[0]}) need version "
                f"{need} ({kind_of}), and packages/{name}/package.toml says {head_version}:\n"
                + "\n".join(lines) + f"\n  bump it: {bump}")
        else:
            notes.append(f"{name}: {len(breaking)} breaking change(s) since {base[0]}, released as {head_version}")
    added = [c for c in changes if not c[3]]
    if added:
        notes.append(f"{name}: {len(added)} item(s) added or widened since {base[0]}: the next release can be a patch")
    return problems, notes, changes


# --- Baselines from git ----------------------------------------------------------


def git(*args, cwd=None, check=False):
    p = subprocess.run(["git", *args], cwd=cwd or REPO, capture_output=True, text=True,
                       encoding="utf-8", errors="replace")
    if check and p.returncode != 0:
        raise Failed(f"`git {' '.join(args)}` failed: {p.stderr.strip()}")
    return p


def show(rev, path, cwd=None):
    p = git("show", f"{rev}:{path}", cwd=cwd)
    return p.stdout if p.returncode == 0 else None


def number_of(text):
    if text is None:
        return None
    return rel.number(tomllib.loads(text))


def newest_tag(name, cwd=None):
    out = git("tag", "--list", f"{name}-v*", cwd=cwd).stdout.split()
    best = None
    for tag in out:
        m = rel.TAG_RE.match(tag)
        if not m or m.group("name") != name:
            continue
        try:
            v = rel.version(m.group("version"))
        except rel.Refused:
            continue
        if best is None or rel.order(v) > rel.order(best[1]):
            best = (tag, v, m.group("version"))
    return best


def default_base(cwd=None):
    for ref in ("origin/main", "main"):
        p = git("merge-base", "HEAD", ref, cwd=cwd)
        if p.returncode == 0:
            return p.stdout.strip()
    return None


def baseline(name, base_rev, cwd=None):
    """(version, items or None, where) the package is held to, or None."""
    path = f"packages/{name}/{SURFACE}"
    tag = newest_tag(name, cwd)
    if tag:
        text = show(tag[0], path, cwd)
        if text is None and base_rev:
            # A tag made before the surface was recorded (the baseline
            # release, #2117): the base's record stands in for it
            got = parse(show(base_rev, path, cwd))
            return tag[2], got[1] if got else None, f"{tag[0]} (its record from the base)"
        got = parse(text)
        return tag[2], got[1] if got else None, tag[0]
    if not base_rev:
        return None
    ver = number_of(show(base_rev, f"packages/{name}/package.toml", cwd))
    if ver is None:
        return None
    got = parse(show(base_rev, path, cwd))
    return ver, got[1] if got else None, f"the base ({base_rev[:10]})"


# --- Commands ----------------------------------------------------------------------


def find_flint(given):
    if given:
        p = Path(given).resolve()
        if not p.is_file() and Path(f"{given}.exe").is_file():
            p = Path(f"{given}.exe").resolve()
        if not p.is_file():
            raise Failed(f"--flint {given}: no such file")
        return str(p)
    for name in ("flint.exe", "flint"):
        p = REPO / "target" / "debug" / name
        if p.is_file():
            return str(p)
    raise Failed("no flint binary: build one (cargo build -p flint-cli --bin flint) or pass --flint")


def head_number(name):
    with open(REPO / "packages" / name / "package.toml", "rb") as f:
        return rel.number(tomllib.load(f))


def read_recorded(name):
    p = REPO / "packages" / name / SURFACE
    return parse(p.read_text(encoding="utf-8")) if p.is_file() else None


def write_record(name, version, items):
    with open(REPO / "packages" / name / SURFACE, "w", encoding="utf-8", newline="\n") as f:
        f.write(render(name, version, items))


def cmd_check(flint, base_rev, only):
    surfaces, built, manifests = collect(flint)
    failed = False
    for name in sorted(manifests):
        if only and name not in only:
            continue
        if name not in built:
            print(f"skip  {name}: this flint wasn't built with it, so its surface can't be read")
            continue
        problems, notes, _ = judge(name, head_number(name), read_recorded(name),
                                   surfaces.get(name, {}), baseline(name, base_rev))
        for n in notes:
            print(f"note  {n}")
        for p in problems:
            print(f"FAIL  {p}")
        failed |= bool(problems)
        if not problems:
            print(f"ok    {name} {head_number(name)}: {len(surfaces.get(name, {}))} items")
    if failed:
        print("package-api-check: a package's surface broke without its bump (ADR 0145 section 3); "
              "scripts/CLAUDE.md, \"The bump check\", says what to do", file=sys.stderr)
        return 1
    print("package-api-check: every surface is held to its release")
    return 0


def cmd_record(flint, names):
    surfaces, built, manifests = collect(flint)
    for name in names or sorted(manifests):
        if name not in manifests:
            raise Failed(f"no package {name}")
        if name not in built:
            raise Failed(f"{name}: this flint wasn't built with it: build one with every package")
        ver = head_number(name)
        write_record(name, ver, surfaces.get(name, {}))
        print(f"recorded packages/{name}/{SURFACE}: {name} {ver}, {len(surfaces.get(name, {}))} items")
    return 0


def cmd_bump(flint, name, base_rev):
    if name == KERNEL:
        raise Failed("the kernel's bump moves every crate and re-releases the packages: "
                     "bash scripts/package-release.sh engine <api>")
    surfaces, built, _ = collect(flint)
    base = baseline(name, base_rev)
    if not base:
        raise Failed(f"{name}: no baseline to bump from")
    need = next_breaking(base[0])
    ver = head_number(name)
    if not at_least(ver, need):
        path = f"packages/{name}/package.toml"
        text = (REPO / path).read_text(encoding="utf-8")
        with open(REPO / path, "w", encoding="utf-8", newline="") as f:
            f.write(rel.set_key(text, "package", "version", need, path))
        ver = need
        print(f"{path}: version = \"{need}\"")
    for other in rel.packages():
        with open(REPO / "packages" / other / "package.toml", "rb") as f:
            req = tomllib.load(f).get("requires", {}).get(name)
        if isinstance(req, str) and not rel.admits(req, ver):
            print(f"note  packages/{other}/package.toml: [requires] {name} = \"{req}\" refuses {ver}: widen it in this PR")
    write_record(name, ver, surfaces.get(name, {}))
    print(f"recorded packages/{name}/{SURFACE}: {name} {ver}")
    return 0


def cmd_show(flint, name):
    surfaces, _, _ = collect(flint)
    sys.stdout.write(render(name, head_number(name), surfaces.get(name, {})))
    return 0


# --- The Rust half -----------------------------------------------------------------


def surface_crates(members, owner, public):
    """{crate: package} the Rust half holds: flint-package for the kernel,
    each package crate a crate of another package here depends on, and each
    crate a manifest's `[rust] public` names (#2175): one an outside package
    builds against, which no edge in this workspace shows (music's
    flint-music, which rhythm reaches from chrischaps/flint-rhythm).
    `members` is `cargo metadata`'s packages, `owner` crate -> package,
    `public` package -> its `[rust] public` crates."""
    out = {"flint-package": KERNEL}
    for p in members:
        a = owner.get(p["name"])
        if not a or a == KERNEL:
            continue  # a kernel crate's dependency on a package is the launcher's
        for d in p["dependencies"]:
            b = owner.get(d["name"])
            if b and b not in (a, KERNEL) and d["kind"] in (None, "build"):
                out[d["name"]] = b
    for package, crates in public.items():
        for c in crates:
            out[c] = package
    return out


def rust_surface():
    """{crate: (package, its folder)}: `surface_crates` over the workspace
    and the manifests."""
    meta = json.loads(subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps", "--offline"],
        cwd=REPO, capture_output=True, text=True, encoding="utf-8", check=True).stdout)
    owner, public = {}, {}
    for path in (REPO / "packages").glob("*/package.toml"):
        with open(path, "rb") as f:
            data = tomllib.load(f)
        name = data["package"]["name"]
        for c in data.get("provides", {}).get("crates", []):
            owner[c] = name
        if data.get("rust", {}).get("public"):
            public[name] = data["rust"]["public"]
    dirs = {p["name"]: Path(p["manifest_path"]).parent for p in meta["packages"]}
    return {c: (pkg, dirs[c]) for c, pkg in surface_crates(meta["packages"], owner, public).items()}


def rustdoc_json(crate, workdir, target_dir):
    """`cargo rustdoc --output-format json` of one crate, built inside its
    own workspace. cargo semver-checks' own build makes a stand-in crate
    outside the workspace, which loses the workspace's pins and patches
    (`mach-dxcompiler-rs = "=0.1.947"` failed its `cargo update` in CI)."""
    env = dict(os.environ, RUSTC_BOOTSTRAP="1", CARGO_TARGET_DIR=str(target_dir))
    p = subprocess.run(
        ["cargo", "rustdoc", "-q", "-p", crate, "--lib", "--all-features", "--",
         "-Z", "unstable-options", "--output-format", "json"],
        cwd=workdir, env=env)
    out = Path(target_dir) / "doc" / f"{crate.replace('-', '_')}.json"
    if p.returncode != 0 or not out.is_file():
        raise Failed(f"`cargo rustdoc -p {crate}` (JSON) failed in {workdir}")
    return out


# The kernel crates a package crate names (#2141, ADR 0145 section 2): their
# public items are the kernel's `api` too. #2118's risk table expected them
# to be noisy (a renderer refactor reading as an API break), and #2141's
# measurement found it so (scripts/CLAUDE.md, "The bump check"): a finding
# fails only when a package crate names its item (`breaks_a_package`).
KERNEL_NAMED = ("flint-core", "flint-ecs", "flint-render", "flint-runtime", "flint-script")

# Words cargo semver-checks writes around an item's path in a "Failed in"
# line ("field depth of struct Fog", "function flint_core::vfs::read now
# takes 2 parameters instead of 1"), which name no item
FILLER = set("""
a an and at became by changed enum exhaustive export exported field fields file fn for from function
generic generics has impl in inherent instead is it its item items longer macro method methods mod module
mut no non_exhaustive not now of on parameter parameters plain previously pub re receiver ref repr self
Self static struct takes the to trait tuple type union unit unsafe variant was which with const
associated sealed marker bound bounds argument arguments lifetime added removed missing
""".split())


def semver_findings(text):
    """[(level, lint, item)] from cargo semver-checks' human output: each
    `--- failure <lint>: ... ---` (or `--- warning`) heading, then each
    indented line under its `Failed in:`."""
    out, level, lint, listing = [], None, None, False
    # CI sets CARGO_TERM_COLOR=always, which colours the headings
    for line in re.sub(r"\x1b\[[0-9;]*m", "", text).splitlines():
        m = re.match(r"^--- (failure|warning) ([\w-]+):", line)
        if m:
            level, lint, listing = m.group(1), m.group(2), False
            continue
        if line.strip() == "Failed in:":
            listing = lint is not None
            continue
        if listing:
            if line.startswith((" ", "\t")) and line.strip():
                out.append((level, lint, line.strip()))
            else:
                listing = False  # a blank line ends the list (the summary is indented too)
    return out


def item_words(item):
    """The identifiers of a finding's item: its text before the file it was
    in, less semver-checks' own words and the crates' names."""
    head = re.split(r",? (?:previously )?in (?:file )?\S*[/\\]", item)[0]
    return [w for w in dict.fromkeys(re.findall(r"[A-Za-z_]\w*", head))
            if w not in FILLER and not w.startswith("flint_")]


def kernel_reach(crate_ident, text):
    """Each identifier a file reaches through `<crate_ident>::`: the whole of
    a `use` tree (braces and all), or an inline path up to its call."""
    words = set()
    for m in re.finditer(rf"\b{crate_ident}::([\w:{{}}, \t\r\n*]*)", text):
        words.update(re.findall(r"[A-Za-z_]\w*", m.group(1)))
    return words


def package_sources(root=REPO):
    """[(path, text)] of every package crate's `src/` in a checkout: what a
    change to a kernel crate could break. Read at the base, where a PR that
    renames an item hasn't yet moved its callers. An outside package's
    (rhythm's) isn't here."""
    out = []
    for path in sorted((Path(root) / "packages").glob("*/crates/*/src/**/*.rs")):
        out.append((path.relative_to(root).as_posix(), path.read_text(encoding="utf-8", errors="replace")))
    return out


def item_target(item):
    """(owner, name) of a finding's item: `flint_core::vfs::read` is
    (`vfs`, `read`), a path's last two segments (owner None at the crate's
    root); `FlintWorld::spawn`, `variant Draw::Ocean`, `field Fog.depth`,
    `field depth of struct Fog` and `type Fog is no longer Send` are a type
    and its member (`Fog`, `Send` for the last). (None, name) for a lone
    name, None when the line names nothing this can read."""
    head = re.split(r",? (?:previously )?in (?:file )?\S*[/\\]", item)[0]
    m = re.search(r"\b(\w+) of (?:struct|enum|union|trait|variant) (\w+)", head)
    if m:
        return m.group(2), m.group(1)
    m = re.search(r"\btype (\w+) is no longer (\w+)", head)
    if m:
        return m.group(1), m.group(2)
    m = re.search(r"\b([A-Z]\w*)\.(\w+)", head)
    if m:
        return m.group(1), m.group(2)
    paths = re.findall(r"[A-Za-z_]\w*(?:::[A-Za-z_]\w*)+", head)
    if paths:
        seg = paths[0].split("::")
        return (None if seg[-2].startswith("flint_") else seg[-2]), seg[-1]
    words = item_words(item)
    return (None, words[-1]) if words else None


# Lints whose break reaches every user of the type, not of the item: a field
# or variant added breaks a literal or an exhaustive match of it, an auto
# trait gone breaks a bound on it. Their item is new, so nothing names it
TYPE_WIDE = re.compile(r"_added$|_adds_|auto_trait_impl_removed|_now_doc_hidden$|non_exhaustive")


def named_by(crate, item, sources, lint=""):
    """The first package source that names a finding's item, or None. A
    path's item (`stylize::custom::compose`) is named by a source that
    reaches its name and its module through the crate (`use
    flint_render::stylize::custom::{compose}`), or reaches the module and
    writes `custom::compose`; a root item by one that
    reaches its name. A member (a method, field or variant) by one that
    reaches its type and writes `.name` or `::name`. A TYPE_WIDE lint's by
    one that reaches the type. A guess from the text, not the compiler's: a
    method of the same name on another type counts, so it errs to named."""
    ident = crate.replace("-", "_")
    target = item_target(item)
    if target is None:
        return None
    owner, name = target
    member = owner is not None and owner[:1].isupper()
    for path, text in sources:
        if f"{ident}::" not in text:
            continue
        reach = kernel_reach(ident, text)
        if member and TYPE_WIDE.search(lint):
            if owner in reach:
                return path
        elif member:
            if (owner in reach or name in reach) and re.search(rf"(?:\.|::){re.escape(name)}\b", text):
                return path
        elif name in reach and (owner is None or owner in reach):
            return path
        elif owner and owner in reach and re.search(rf"\b{re.escape(owner)}::{re.escape(name)}\b", text):
            return path  # `use flint_core::vfs;` then `vfs::read(..)`
    return None


def semver_check(old, new):
    """(exit code, findings text, its log) of one comparison: the findings
    are stdout; stderr's progress and summary lines are indented too, so
    read after a `Failed in:` list they would read as items."""
    p = subprocess.run(["cargo", "semver-checks", "check-release", "--baseline-rustdoc", str(old),
                        "--current-rustdoc", str(new), "--release-type", "minor"],
                       cwd=REPO, capture_output=True, text=True, encoding="utf-8", errors="replace",
                       env=dict(os.environ, CARGO_TERM_COLOR="never"))
    return p.returncode, p.stdout, p.stderr


def breaks_a_package(lint, by):
    """#2141's decision: a finding fails when a package crate names its item
    and its lint isn't TYPE_WIDE. Over the 20 merged PRs before it, the
    findings of TYPE_WIDE lints that "named" caught (13) were all noise (no
    PR had to touch the source named), and so were the unnamed (86)."""
    return by is not None and not TYPE_WIDE.search(lint)


def note_findings(crate, output, log, sources):
    """Print each finding of a kernel crate, naming who uses the item: a
    `break` line for one `breaks_a_package`, else a `note`; returns
    (findings, named, breaks)."""
    # Its own words, folded on Actions
    print(f"::group::cargo semver-checks: {crate}\n{output.rstrip()}\n{log.rstrip()}\n::endgroup::")
    found = semver_findings(output)
    named, breaks = 0, []
    for level, lint, item in found:
        by = named_by(crate, item, sources, lint)
        named += by is not None
        where = f"named in {by}" if by else "no package crate names it"
        item = re.sub(r"previously in file \S*?((?:crates|src)/)", r"previously in \1", item)
        if breaks_a_package(lint, by):
            breaks.append(f"{lint}: {item}")
            print(f"break {crate}: {lint}: {item} ({where})")
        else:
            print(f"note  {crate}: {lint}: {item} ({where})")
    return found, named, breaks


def cmd_rust(base_rev):
    probe = subprocess.run(["cargo", "semver-checks", "--version"], cwd=REPO, capture_output=True, text=True)
    if probe.returncode != 0:
        print("package-api-check --rust: no `cargo semver-checks` here, so the Rust half is skipped; "
              "CI's `package api (Rust)` job runs it")
        return 0
    print(f"package-api-check --rust: {probe.stdout.strip()}")
    failed = False
    trees = {}  # baseline rev -> a worktree of it

    def tree_of(rev):
        if rev not in trees:
            tree = REPO / "target" / "semver-base" / git("rev-parse", "--short=10", rev).stdout.strip()
            if not tree.is_dir():
                git("worktree", "add", "--detach", str(tree), rev, check=True)
            trees[rev] = tree
        return trees[rev]

    try:
        surface = rust_surface()
        for crate, (name, folder) in sorted(surface.items()):
            base = baseline(name, base_rev)
            rel_folder = folder.relative_to(REPO).as_posix()
            if not base:
                print(f"skip  {crate} ({name}): no baseline")
                continue
            tag = newest_tag(name)
            rev = tag[0] if tag else base_rev
            # A crate this branch didn't touch was held when its last change
            # landed: only a touched one is built against its baseline
            if git("diff", "--quiet", base_rev or rev, "HEAD", "--", rel_folder).returncode == 0:
                print(f"ok    {crate} ({name}): untouched on this branch")
                continue
            need = next_breaking(base[0])
            head = head_number(name)
            if at_least(head, need):
                print(f"ok    {crate} ({name}): {head} is a breaking release past {base[0]}")
                continue
            if git("cat-file", "-e", f"{rev}:{rel_folder}/Cargo.toml").returncode != 0:
                print(f"ok    {crate} ({name}): new since {base[2]}, so nothing to break")
                continue
            print(f"check {crate} ({name}) against {base[2]}", flush=True)
            old = rustdoc_json(crate, tree_of(rev), REPO / "target" / "semver-base-target")
            new = rustdoc_json(crate, REPO, REPO / "target")
            p = subprocess.run(["cargo", "semver-checks", "check-release", "--baseline-rustdoc", str(old),
                                "--current-rustdoc", str(new), "--release-type", "minor"], cwd=REPO)
            if p.returncode == 100:
                bump = (f"bash scripts/package-release.sh engine {need}" if name == KERNEL
                        else f"python3 scripts/package-api-check.py --bump {name}")
                print(f"FAIL  {crate}: a breaking change to its public Rust API (above) needs {name} "
                      f"{need}, and packages/{name}/package.toml says {head}: {bump}")
                failed = True
            elif p.returncode != 0:
                print(f"FAIL  {crate}: cargo semver-checks couldn't finish (exit {p.returncode})")
                failed = True
            else:
                print(f"ok    {crate} ({name}): no breaking change to its public Rust API since {base[2]}")

        # The kernel crates package crates name (#2141): against the PR's
        # base, not the kernel's tag (nothing bumps for a note, so against
        # the tag every PR would repeat the earlier ones'). A finding fails
        # only when `breaks_a_package`; the rest are notes
        base_api = number_of(show(base_rev, "packages/engine/package.toml")) if base_rev else None
        head_api = head_number(KERNEL)
        meta = json.loads(subprocess.run(
            ["cargo", "metadata", "--format-version", "1", "--no-deps", "--offline"],
            cwd=REPO, capture_output=True, text=True, encoding="utf-8", check=True).stdout)
        dirs = {p["name"]: Path(p["manifest_path"]).parent for p in meta["packages"]}
        sources = None
        for crate in KERNEL_NAMED:
            if crate in surface or crate not in dirs:
                continue
            rel_folder = dirs[crate].relative_to(REPO).as_posix()
            if not base_rev or git("diff", "--quiet", base_rev, "HEAD", "--", rel_folder).returncode == 0:
                print(f"ok    {crate} ({KERNEL}): untouched on this branch")
                continue
            print(f"check {crate} ({KERNEL}) against the base ({base_rev[:10]})", flush=True)
            old = rustdoc_json(crate, tree_of(base_rev), REPO / "target" / "semver-base-target")
            new = rustdoc_json(crate, REPO, REPO / "target")
            code, output, log = semver_check(old, new)
            if code not in (0, 100):
                print(output + log)
                print(f"FAIL  {crate}: cargo semver-checks couldn't finish (exit {code})")
                failed = True
                continue
            sources = sources if sources is not None else package_sources(tree_of(base_rev))
            found, named, breaks = note_findings(crate, output, log, sources)
            if code == 100 and not found:
                print(f"note  {crate}: cargo semver-checks found a break this script couldn't read (above)")
            need = next_breaking(base_api) if base_api else None
            if breaks and need and not at_least(head_api, need):
                print(f"FAIL  {crate}: {len(breaks)} item(s) a package crate names (break lines above) are gone "
                      f"or changed: the kernel's api needs {need}, and packages/{KERNEL}/package.toml says "
                      f"{head_api}: bash scripts/package-release.sh engine {need}, or put the item back")
                failed = True
            elif breaks:
                print(f"ok    {crate} ({KERNEL}): {head_api} is a breaking release past {base_api}")
            else:
                print(f"ok    {crate} ({KERNEL}): {len(found)} finding(s), {named} named by a package crate, "
                      f"none that breaks one (notes)")
    finally:
        for tree in trees.values():
            git("worktree", "remove", "--force", str(tree))
    return 1 if failed else 0


def cmd_measure(count, upto):
    """#2141's measurement: the last `count` commits on `upto`'s first-parent
    line (merged PRs: this repository squash-merges) that touched a
    KERNEL_NAMED crate, each crate it touched held to the commit's parent. Every
    finding is printed as the PR would have noted it, then a table: how many
    a package crate names (what a failure would have needed) and how many
    nobody names (noise). One worktree, checked out in turn, so each
    rustdoc build is incremental."""
    probe = subprocess.run(["cargo", "semver-checks", "--version"], cwd=REPO, capture_output=True, text=True)
    if probe.returncode != 0:
        raise Failed("--measure needs `cargo semver-checks`")
    meta = json.loads(subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps", "--offline"],
        cwd=REPO, capture_output=True, text=True, encoding="utf-8", check=True).stdout)
    folders = {p["name"]: Path(p["manifest_path"]).parent.relative_to(REPO).as_posix()
               for p in meta["packages"] if p["name"] in KERNEL_NAMED}
    log = git("log", "--first-parent", "--format=%H %s", f"-{count}", upto, "--", *folders.values(), check=True)
    commits = [line.split(" ", 1) for line in log.stdout.splitlines()]
    tree = REPO / "target" / "semver-measure"
    target = REPO / "target" / "semver-measure-target"
    store = REPO / "target" / "semver-measure-json"
    store.mkdir(parents=True, exist_ok=True)
    if not tree.is_dir():
        git("worktree", "add", "--detach", str(tree), commits[0][0], check=True)
    rows = []
    try:
        for sha, subject in commits:
            touched = [c for c, f in sorted(folders.items())
                       if git("diff", "--quiet", f"{sha}^1", sha, "--", f).returncode != 0]
            jsons = {}
            for side, rev in (("old", f"{sha}^1"), ("new", sha)):
                git("checkout", "--detach", "--force", rev, cwd=tree, check=True)
                if side == "old":
                    sources = package_sources(tree)
                for crate in touched:
                    try:
                        out = rustdoc_json(crate, tree, target)
                    except Failed as e:
                        print(f"note  {sha[:9]} {crate}: {e}")
                        continue
                    keep = store / f"{sha[:10]}-{side}-{crate}.json"
                    keep.write_bytes(out.read_bytes())
                    jsons[(side, crate)] = keep
            for crate in touched:
                if ("old", crate) not in jsons or ("new", crate) not in jsons:
                    rows.append((sha, subject, crate, None, 0, 0, 0))
                    continue
                print(f"check {sha[:9]} {crate}: {subject[:90]}", flush=True)
                code, output, log = semver_check(jsons[("old", crate)], jsons[("new", crate)])
                if code not in (0, 100) or (code == 100 and not semver_findings(output)):
                    print(output + log)
                    rows.append((sha, subject, crate, None, 0, 0, 0))
                    continue
                found, named, breaks = note_findings(crate, output, log, sources)
                rows.append((sha, subject, crate, code, len(found), named, len(breaks)))
    finally:
        git("worktree", "remove", "--force", str(tree))
    print("\n| commit | PR | crate | findings | named | fails |\n|---|---|---|---|---|---|")
    for sha, subject, crate, code, n, named, fails in rows:
        pr = (re.findall(r"\(#(\d+)\)", subject) or ["?"])[-1]
        cell = "error" if code is None else str(n)
        print(f"| {sha[:9]} | #{pr} | {crate} | {cell} | {named} | {fails} |")
    found = sum(r[4] for r in rows)
    named = sum(r[5] for r in rows)
    prs = {r[0] for r in rows if r[4]}
    prs_named = {r[0] for r in rows if r[5]}
    prs_failed = {r[0] for r in rows if r[6]}
    print(f"\npackage-api-check --measure: {len(commits)} commits, {len(rows)} crate checks, "
          f"{found} finding(s) in {len(prs)} commit(s): {named} named by a package crate "
          f"(in {len(prs_named)} commit(s)), {sum(r[6] for r in rows)} that fail "
          f"(in {len(prs_failed)} commit(s))")
    return 0


# --- The self-test: each classification, and the rules, with no build ----------------


def self_test():
    checks = []

    def expect(label, cond):
        checks.append((label, bool(cond)))

    # The Rust half's crates (#2175): an edge between packages, and a crate
    # named `[rust] public` for a package outside the workspace
    members = [
        {"name": "flint-a", "dependencies": [{"name": "flint-b", "kind": None},
                                              {"name": "flint-c", "kind": "dev"}]},
        {"name": "flint-b", "dependencies": []},
        {"name": "flint-c", "dependencies": []},
        {"name": "flint-player", "dependencies": [{"name": "flint-c", "kind": None}]},
    ]
    owner = {"flint-a": "a", "flint-b": "b", "flint-c": "c", "flint-player": KERNEL}
    expect("rust: an edge between packages holds the crate it reaches",
           surface_crates(members, owner, {}) == {"flint-package": KERNEL, "flint-b": "b"})
    expect("rust: a `[rust] public` crate is held with no edge here",
           surface_crates(members, owner, {"c": ["flint-c"]})
           == {"flint-package": KERNEL, "flint-b": "b", "flint-c": "c"})

    # The kernel's named crates (#2141): semver-checks' findings, read, and
    # whether a package crate names each
    out = """     Checking flint-core v0.2.0 -> v0.2.0 (no change; assume minor)

--- failure function_missing: pub fn removed or renamed ---

Description:
A publicly-visible function cannot be imported by its prior path.
        ref: https://doc.rust-lang.org/cargo/reference/semver.html#item-remove

Failed in:
  function flint_core::vfs::read_to_string, previously in file /w/crates/flint-core/src/vfs.rs:40
  function flint_core::vfs::nobody_calls, previously in file /w/crates/flint-core/src/vfs.rs:90

--- failure struct_pub_field_missing: pub struct's pub field removed or renamed ---

Failed in:
  field depth of struct Fog, previously in file /w/crates/flint-core/src/fog.rs:7

     Summary semver requires new major version: 2 major and 0 minor checks failed
"""
    got = semver_findings(out)
    expect("rust: a coloured heading reads the same",
           semver_findings(out.replace("--- failure", "\x1b[1m\x1b[91m--- failure").replace(" ---\n", " ---\x1b[0m\n")) == got)
    expect("rust: each `Failed in` line is a finding with its lint",
           [(lv, lint) for lv, lint, _ in got] == [("failure", "function_missing")] * 2
           + [("failure", "struct_pub_field_missing")])
    expect("rust: an item's words leave out semver-checks' own and the crate",
           item_words(got[0][2]) == ["vfs", "read_to_string"] and item_words(got[2][2]) == ["depth", "Fog"])
    sources = [("packages/x/crates/flint-x/src/a.rs",
                "use flint_core::{vfs, other::{Fog}};\nfn f(f: &Fog) { vfs::read_to_string(p); f.depth; }"),
               ("packages/y/crates/flint-y/src/b.rs", "fn nobody_calls() {}")]
    expect("rust: a path reached through a `use` tree names the item",
           named_by("flint-core", got[0][2], sources) == "packages/x/crates/flint-x/src/a.rs")
    expect("rust: a word in a file that doesn't reach the crate doesn't",
           named_by("flint-core", got[1][2], sources) is None)
    expect("rust: a field of a struct reached names it",
           named_by("flint-core", got[2][2], sources) == "packages/x/crates/flint-x/src/a.rs")
    common = [("packages/z/crates/flint-z/src/c.rs", "use flint_core::vfs;\nlet current = vfs::read(p);")]
    expect("rust: a common word beside a reached module isn't the item",
           named_by("flint-core", "function flint_core::vfs::current, previously in file crates/a.rs:1", common) is None)
    expect("rust: a method is named through its type",
           named_by("flint-ecs", "FlintWorld::spawn, previously in file crates/a.rs:1",
                    [("p.rs", "use flint_ecs::FlintWorld;\nfn f(w: &mut FlintWorld) { w.spawn(\"a\"); }")]) == "p.rs")
    expect("rust: the same name in another module isn't the item",
           named_by("flint-render", "function flint_render::stylize::custom::compose, previously in file crates/a.rs:1",
                    [("p.rs", "use flint_render::wgsl;\nfn f() { flint_render::wgsl::compose(&[]); }")]) is None)
    expect("rust: a field added reaches every source that reaches its struct",
           named_by("flint-core", "field Diagnostic.others in file crates/flint-core/src/diagnostic.rs:637",
                    [("p.rs", "use flint_core::diagnostic::Diagnostic;")], "constructible_struct_adds_field") == "p.rs")
    expect("rust: an auto trait gone is the type's",
           item_target("type Style is no longer UnwindSafe, in crates/flint-render/src/stylize/registry.rs:127")
           == ("Style", "UnwindSafe"))
    expect("rust: a named removal fails, a named field added doesn't, nor an unnamed removal",
           breaks_a_package("function_missing", "p.rs")
           and not breaks_a_package("constructible_struct_adds_field", "p.rs")
           and not breaks_a_package("auto_trait_impl_removed", "p.rs")
           and not breaks_a_package("function_missing", None))
    expect("rust: an inline path is reached up to its call",
           kernel_reach("flint_ecs", "let w = flint_ecs::FlintWorld::new();") == {"FlintWorld", "new"})

    base = {
        ("fn", "toy::spring/2"): "(entity, num) -> num",
        ("fn", "toy::steps/1"): "(any)",
        ("component_field", "toy_spring.stiffness"): jdump({"type": "f32", "required": False, "default": 4}),
        ("component_field", "toy_spring.mode"): jdump({"type": "enum", "required": False, "values": ["a", "b"]}),
        ("component", "toy_spring"): jdump({"open": True}),
        ("command", "toy hello"): "",
        ("flag", "toy hello --loud"): "",
        ("callback", "on_update"): "(dt)",
        ("archetype", "spring"): jdump({"components": ["toy_spring", "transform"]}),
        ("style_key", "ascii.ramp"): jdump({"default": "", "values": ["classic", "blocks"], "open": False}),
    }

    def edited(**kw):
        s = dict(base)
        for k, v in kw.items():
            kind, key = k.split("__")
            item = (kind, key.replace("_DOT_", ".").replace("_SL_", "/").replace("_CC_", "::").replace("_SP_", " "))
            if v is None:
                s.pop(item)
            else:
                s[item] = v
        return s

    def verdict(new, item):
        return {(k, key): (what, br) for k, key, what, br, _ in compare(base, new)}.get(item)

    # Removed: every kind of item
    for item in base:
        s = dict(base)
        s.pop(item)
        expect(f"removing {item[0]} {item[1]} is breaking", verdict(s, item) == ("removed", True))
    # Added
    s = dict(base)
    s[("fn", "toy::spring/3")] = "(entity, num, num) -> num"
    s[("component_field", "toy_spring.damping")] = jdump({"type": "f32", "required": False, "default": 0.5})
    expect("an added arity is a patch", verdict(s, ("fn", "toy::spring/3")) == ("added", False))
    expect("an added field is a patch", verdict(s, ("component_field", "toy_spring.damping")) == ("added", False))
    # Changed: narrowing, widening
    item = ("fn", "toy::spring/2")
    expect("num -> int narrows", verdict(edited(fn__toy_CC_spring_SL_2="(entity, int) -> num"), item) == ("changed", True))
    expect("num -> any widens", verdict(edited(fn__toy_CC_spring_SL_2="(entity, any) -> num"), item) == ("changed", False))
    expect("entity -> entity? widens", verdict(edited(fn__toy_CC_spring_SL_2="(entity?, num) -> num"), item) == ("changed", False))
    expect("any -> str narrows", verdict(edited(fn__toy_CC_steps_SL_1="(str)"), ("fn", "toy::steps/1")) == ("changed", True))
    expect("a moved return is a note", verdict(edited(fn__toy_CC_spring_SL_2="(entity, num) -> map"), item) == ("changed", False))
    f = ("component_field", "toy_spring.stiffness")
    expect("a field's type changed breaks",
           verdict(edited(component_field__toy_spring_DOT_stiffness=jdump({"type": "i32", "required": False, "default": 4})), f) == ("changed", True))
    expect("a field's default changed breaks",
           verdict(edited(component_field__toy_spring_DOT_stiffness=jdump({"type": "f32", "required": False, "default": 5})), f) == ("changed", True))
    expect("a field now required breaks",
           verdict(edited(component_field__toy_spring_DOT_stiffness=jdump({"type": "f32", "required": True, "default": 4})), f) == ("changed", True))
    m = ("component_field", "toy_spring.mode")
    expect("an enum value gone breaks",
           verdict(edited(component_field__toy_spring_DOT_mode=jdump({"type": "enum", "required": False, "values": ["a"]})), m) == ("changed", True))
    expect("an enum value added is a patch",
           verdict(edited(component_field__toy_spring_DOT_mode=jdump({"type": "enum", "required": False, "values": ["a", "b", "c"]})), m) == ("changed", False))
    expect("a closed component breaks",
           verdict(edited(component__toy_spring=jdump({"open": False})), ("component", "toy_spring")) == ("changed", True))
    expect("a callback's parameters changed breaks",
           verdict(edited(callback__on_update="(dt, frame)"), ("callback", "on_update")) == ("changed", True))
    expect("an archetype's component gone breaks",
           verdict(edited(archetype__spring=jdump({"components": ["transform"]})), ("archetype", "spring")) == ("changed", True))
    expect("an archetype's component added is a patch",
           verdict(edited(archetype__spring=jdump({"components": ["bounds", "toy_spring", "transform"]})), ("archetype", "spring")) == ("changed", False))

    # The bump rules
    expect("0.1.4 breaks to 0.2.0", next_breaking("0.1.4") == "0.2.0")
    expect("1.3.0 breaks to 2.0.0", next_breaking("1.3.0") == "2.0.0")
    removed = dict(base)
    removed.pop(("fn", "toy::steps/1"))
    b = ("0.1.0", base, "toy-v0.1.0")
    p, _, _ = judge("toy", "0.1.0", ("0.1.0", base), removed, b)
    expect("a removal without a bump fails, naming the item and the version",
           len(p) == 1 and "fn toy::steps/1: removed" in p[0] and "need version 0.2.0" in p[0] and "--bump toy" in p[0])
    p, _, _ = judge("toy", "0.1.1", ("0.1.1", removed), removed, b)
    expect("a patch bump isn't enough", any("need version 0.2.0" in x for x in p))
    p, n, _ = judge("toy", "0.2.0", ("0.2.0", removed), removed, b)
    expect("the bump with its record passes", p == [] and any("released as 0.2.0" in x for x in n))
    p, _, _ = judge("toy", "0.2.0", ("0.1.0", base), removed, b)
    expect("a bump without its record fails", any("records 0.1.0" in x for x in p) and any("isn't the surface" in x for x in p))
    added = dict(base)
    added[("fn", "toy::spring/3")] = "(entity, num, num) -> num"
    p, n, _ = judge("toy", "0.1.0", ("0.1.0", base), added, b)
    expect("an addition passes with no bump, as a note", p == [] and any("can be a patch" in x for x in n))
    p, _, _ = judge("toy", "0.1.0", ("0.1.0", added), added, b)
    expect("a record rewritten with no release fails", any("changed with no release" in x for x in p))
    p, _, _ = judge("engine", "0.1.0", ("0.1.0", base), removed, ("0.1.0", base, "engine-v0.1.0"))
    expect("the kernel's bump is a kernel release", any("package-release.sh engine 0.2.0" in x for x in p))
    p, n, _ = judge("toy", "0.1.0", ("0.1.0", base), base, ("0.1.0", None, "the base"))
    expect("no record at the base: nothing to compare, the record checked", p == [] and n)
    p, _, _ = judge("toy", "0.1.0", None, base, None)
    expect("a package with no record fails", any("is missing" in x for x in p))
    big = dict(base)
    big.pop(("command", "toy hello"))
    p, _, _ = judge("toy", "1.4.0", ("1.4.0", base), big, ("1.4.0", base, "toy-v1.4.0"))
    expect("from 1.0 a breaking change needs a major", any("need version 2.0.0" in x and "a major" in x for x in p))

    # The file round trip
    text = render("toy", "0.1.0", base)
    expect("surface.txt reads back as written", parse(text) == ("0.1.0", base))
    expect("surface.txt reads CRLF", parse(text.replace("\n", "\r\n")) == ("0.1.0", base))

    # The baseline from git: a scratch repository with a tag, then a base
    with tempfile.TemporaryDirectory() as tmp:
        def g(*a):
            git(*a, cwd=tmp, check=True)
        g("init", "-q", "-b", "main")
        g("config", "user.email", "t@t")
        g("config", "user.name", "t")
        os.makedirs(f"{tmp}/packages/toy")
        Path(f"{tmp}/packages/toy/package.toml").write_text('[package]\nname = "toy"\nversion = "0.1.0"\n')
        Path(f"{tmp}/packages/toy/{SURFACE}").write_text(render("toy", "0.1.0", base))
        g("add", "-A")
        g("commit", "-q", "-m", "one")
        first = git("rev-parse", "HEAD", cwd=tmp).stdout.strip()
        got = baseline("toy", first, cwd=tmp)
        expect("no tag: the base's record and version", got and got[0] == "0.1.0" and got[1] == base and "the base" in got[2])
        g("tag", "-a", "toy-v0.1.0", "-m", "[package]")
        Path(f"{tmp}/packages/toy/package.toml").write_text('[package]\nname = "toy"\nversion = "0.2.0"\n')
        Path(f"{tmp}/packages/toy/{SURFACE}").write_text(render("toy", "0.2.0", removed))
        g("commit", "-q", "-am", "two")
        g("tag", "-a", "toy-v0.2.0", "-m", "[package]")
        g("tag", "-a", "toy-v0.10.0-rc.1", "-m", "[package]")
        got = baseline("toy", first, cwd=tmp)
        expect("the newest tag by semver is the baseline", got and got[0] == "0.10.0-rc.1" and got[2] == "toy-v0.10.0-rc.1")
        g("tag", "-d", "toy-v0.10.0-rc.1")
        got = baseline("toy", first, cwd=tmp)
        expect("the tag's record, not the base's", got and got[0] == "0.2.0" and got[1] == removed)
        expect("a package the base lacks has no baseline", baseline("nope", first, cwd=tmp) is None)

    bad = [label for label, ok in checks if not ok]
    for label in bad:
        print(f"FAIL  {label}")
    if bad:
        print(f"package-api-check --self-test: {len(bad)} of {len(checks)} failed", file=sys.stderr)
        return 1
    print(f"package-api-check --self-test: {len(checks)} checks passed")
    return 0


def main(argv):
    # Its lines and the closing stderr line in order when both go to one log
    sys.stdout.reconfigure(line_buffering=True)

    def opt(flag, default=None):
        if flag in argv:
            i = argv.index(flag)
            if i + 1 >= len(argv):
                raise Failed(f"{flag} needs a value")
            return argv[i + 1]
        return default

    def opts(flag):
        return [argv[i + 1] for i, a in enumerate(argv) if a == flag and i + 1 < len(argv)]

    try:
        if "--self-test" in argv:
            return self_test()
        base_rev = opt("--base")
        if base_rev:
            p = git("rev-parse", "--verify", f"{base_rev}^{{commit}}")
            if p.returncode != 0:
                raise Failed(f"--base {base_rev}: no such commit here (fetch it first)")
            base_rev = p.stdout.strip()
        else:
            base_rev = default_base()
        if "--measure" in argv:
            return cmd_measure(int(opt("--measure")), opt("--upto", "HEAD"))
        if "--rust" in argv:
            return cmd_rust(base_rev)
        flint = find_flint(opt("--flint"))
        if "--record" in argv:
            i = argv.index("--record")
            names = []
            for a in argv[i + 1:]:
                if a.startswith("--"):
                    break
                names.append(a)
            return cmd_record(flint, names)
        if "--bump" in argv:
            return cmd_bump(flint, opt("--bump"), base_rev)
        if "--show" in argv:
            return cmd_show(flint, opt("--show"))
        return cmd_check(flint, base_rev, set(opts("--package")))
    except (Failed, rel.Refused) as e:
        print(f"package-api-check: {e}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
