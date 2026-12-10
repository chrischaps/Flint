#!/usr/bin/env python3
"""A package's release: the change in its folder, the tag that marks it, and
the table of what works with what (ADR 0145 sections 1, 7 and 13, #2117).

A release is two steps, because this repository squash-merges and a tag made
on a branch would point at a commit `main` never has:

  1. On a branch, `scripts/package-release.sh <name> <version>` (this
     script's `release`) sets the version in `packages/<name>/package.toml`
     and changes nothing outside that folder. The PR is that one change.
  2. After the merge, `.github/workflows/package-release.yml` runs `tag` on
     the push: each `package.toml` whose version moved gets an annotated tag
     `<name>-v<version>` (`sprite-v0.2.7`; the kernel's is `engine-v<api>`)
     on that commit, pushed to origin. Git takes only the first push of a
     tag, so of two sessions releasing one version, the second is told the
     version is taken.

The tag's message is the release's data: the manifest's head as TOML (its
`[package]` name, version and `engine` range, the kernel's `api`, then its
`[requires]` and `[recommends]`), a blank line, and the release notes: the
package's changelog entries since its previous tag (what `scripts/changelog.sh
since <that tag's date> --package <name>` prints), less any entry the
previous tag's notes already hold. The head is every leading
blank-line-separated chunk that opens with `[`; the notes start at the first
that doesn't (it opens `Notes:`). No tracked file holds either: the
`Changelog` workflow owns the month files. `list` reads every release back
from the tags alone, with `git for-each-ref refs/tags`: a clone made with
`--filter=tree:0` has every tag object and no trees.

A kernel release (`release engine <api>`) is not one folder: it sets the
kernel manifest's `version` and `api` and the root `[workspace.package]
version` together (ADR 0145 section 1), so every crate's Cargo version moves
and `cargo update --workspace --offline` moves `Cargo.lock`. When the new
`api` is outside a package's `engine` range (a kernel minor below 1.0), the
same run re-releases that package in its own folder (section 13): a patch
with its range widened (`^0.1` becomes `>=0.1, <0.3`) when nothing under its
folder changed on this branch, else a minor with the new range (`^0.2`).
The toy fixture's range and `flint init --package`'s template follow the
kernel too. Its PR runs the package matrix: `bash scripts/package-check.sh
--build` and each package's tests. A package the kernel's `[outside]` table
names (rhythm, #2175) lives in its own repository, so the release can't
widen it; it reads that repository's tags and says, of the newest release
the table's `version` resolves to, whether its range admits the new `api`,
and if not the release to make there (#2244).

  bash scripts/package-release.sh <name> <version> [--engine <range>] [--dry-run]
                                            [--base <ref>] [--no-lock]
      release: refuses a version that isn't ahead of the manifest's, a tag
      that exists, a dirty tree, a commit on this branch (since its merge
      base with --base, default origin/main) that changes a file outside
      packages/<name>/, an --engine range the kernel's api is outside, and a
      package whose [requires] range wouldn't admit the new version, each
      naming the file. --dry-run prints the diff and the tag's message and
      writes nothing. --no-lock leaves Cargo.lock to the next cargo command.
  python3 scripts/package-releases.py tag --before <sha> --after <sha> [--push <remote>] [--dry-run]
  python3 scripts/package-releases.py tag --baseline [--push <remote>] [--dry-run]
      tag every manifest whose version moved between the two commits (the
      workflow), or every manifest's version that has no tag yet, at HEAD
  python3 scripts/package-releases.py list [--json] [--package <name>]
  python3 scripts/package-releases.py message --manifest <file> [--notes <file>]
                                           the tag message of a package kept outside
                                           this repository (#2175: chrischaps/flint-rhythm
                                           tags `rhythm-v<version>` with it, from its own
                                           package.toml and notes, run from a Flint checkout)
      every release, from the tags: the data form a resolver reads
  python3 scripts/package-releases.py outside [--api <version>]
      each package the kernel's [outside] table names: does its newest
      release (its own repository's tags) admit the kernel's api, or the one
      given? Exit 1 when one is left behind; a repository that can't be read
      is said, not counted. A kernel release prints the same lines
  python3 scripts/package-releases.py --book [<book dir>]
      write <book>/src/reference/package-releases.md (default docs/book)
  python3 scripts/package-releases.py --check-book [<book dir>]
      exit 1 when the page isn't what --book writes, or when a manifest's
      version is ahead of its newest row (moved without the table); the
      book's CI runs it beside `flint script api --check-book`
  python3 scripts/package-releases.py --self-test
      all of the above in a scratch git repository with a bare origin
      (scripts/ci.sh runs it; needs git and bash, no cargo)

Standard library only (tomllib: Python 3.11).
"""

import difflib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
KERNEL = "engine"
# The version every package began at (ADR 0136): a package with no tag yet
# is unreleased at it, and moved without the table past it
FIRST = "0.1.0"
TEMPLATE = "crates/flint-cli/templates/package/package.toml"
FIXTURES = "tests/fixtures/packages"
PAGE = "src/reference/package-releases.md"
TAG_RE = re.compile(r"^(?P<name>[a-z0-9][a-z0-9-]*?)-v(?P<version>\d+\.\d+\.\d+\S*)$")
SEMVER = re.compile(r"^(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?(?:\+([0-9A-Za-z.-]+))?$")
NO_COMMIT = re.compile(r"^0+$")
DAY = re.compile(r"^## (\d{4}-\d\d-\d\d)(?: · (\S+))?")


class Refused(Exception):
    """A release or a check that can't go on, with what to do about it."""


# --- Versions and ranges (Cargo's rules, as `semver::VersionReq` keeps them) ---


def version(s):
    """`0.2.7` as (0, 2, 7, pre), pre a tuple of identifiers or None."""
    m = SEMVER.match(s.strip())
    if not m:
        raise Refused(f"'{s}' isn't a version (major.minor.patch, as 0.2.0)")
    pre = tuple(m.group(4).split(".")) if m.group(4) else None
    return (int(m.group(1)), int(m.group(2)), int(m.group(3)), pre)


def order(v):
    """A sort key: a pre-release before its release, identifiers by semver."""
    major, minor, patch, pre = v
    if pre is None:
        return (major, minor, patch, 1, ())
    ids = tuple((0, int(i), "") if i.isdigit() else (1, 0, i) for i in pre)
    return (major, minor, patch, 0, ids)


COMPARATOR = re.compile(
    r"^(\^|~|=|>=|<=|>|<)?\s*(\d+)(?:\.(\d+|\*))?(?:\.(\d+|\*))?(?:-([0-9A-Za-z.-]+))?$"
)


def bounds(c):
    """One comparator as (lower, lower inclusive, upper, upper inclusive),
    each a version tuple or None, and its pre-release's (major, minor, patch)."""
    m = COMPARATOR.match(c.strip())
    if not m:
        raise Refused(f"'{c}' isn't a range (as ^0.2, >=0.1, <0.3 or *)")
    op = m.group(1) or "^"
    major = int(m.group(2))
    minor = None if m.group(3) in (None, "*") else int(m.group(3))
    patch = None if m.group(4) in (None, "*") or minor is None else int(m.group(4))
    pre = tuple(m.group(5).split(".")) if m.group(5) else None
    base = (major, minor or 0, patch or 0, pre)
    pre_at = (major, minor or 0, patch or 0) if pre else None

    def nxt(kind):
        return {
            "major": (major + 1, 0, 0, ("0",)),
            "minor": (major, (minor or 0) + 1, 0, ("0",)),
            "patch": (major, minor or 0, (patch or 0) + 1, ("0",)),
        }[kind]

    # An upper bound is exclusive of every pre-release of the next version
    # too (`<0.3` refuses 0.3.0-rc.1), hence the ("0",) pre on each `nxt`
    if op == "=" or (m.group(3) == "*" or m.group(4) == "*") and op == "^":
        if minor is None:
            return (major, 0, 0, None), True, nxt("major"), False, pre_at
        if patch is None:
            return (major, minor, 0, None), True, nxt("minor"), False, pre_at
        return base, True, base, True, pre_at
    if op == "^":
        if major > 0 or minor is None:
            return base, True, nxt("major"), False, pre_at
        if minor > 0 or patch is None:
            return base, True, nxt("minor"), False, pre_at
        return base, True, nxt("patch"), False, pre_at
    if op == "~":
        return base, True, nxt("major" if minor is None else "minor"), False, pre_at
    if op == ">=":
        return base, True, None, False, pre_at
    if op == ">":
        if minor is None:
            return (major + 1, 0, 0, None), True, None, False, pre_at
        if patch is None:
            return (major, minor + 1, 0, None), True, None, False, pre_at
        return base, False, None, False, pre_at
    if op == "<":
        return None, False, (major, minor or 0, patch or 0, pre or ("0",)), False, pre_at
    # "<="
    if minor is None:
        return None, False, nxt("major"), False, pre_at
    if patch is None:
        return None, False, nxt("minor"), False, pre_at
    return None, False, base, True, pre_at


def admits(req, ver):
    """Whether the range `req` admits the version `ver`, as flint-core's
    `package::admits` does: Cargo's rule, except that `*` admits a
    pre-release too (#2116)."""
    req = req.strip()
    v = version(ver)
    if req in ("*", ""):
        return True
    pre_ok = v[3] is None
    for c in req.split(","):
        lo, lo_in, hi, hi_in, pre_at = bounds(c)
        if lo is not None and (order(v) < order(lo) or (not lo_in and order(v) == order(lo))):
            return False
        if hi is not None and (order(v) > order(hi) or (not hi_in and order(v) == order(hi))):
            return False
        pre_ok = pre_ok or pre_at == v[:3]
    return pre_ok


def caret(ver):
    """`^0.2` for 0.2.0, `^1` for 1.4.0: the range on the breaking number."""
    major, minor, _, _ = version(ver)
    return f"^0.{minor}" if major == 0 else f"^{major}"


def widened(old, api, where):
    """`old` with its upper bound moved past `api`, its lower kept: `^0.1`
    and api 0.2.0 give `>=0.1, <0.3` (ADR 0145 section 13)."""
    major, minor, _, _ = version(api)
    upper = f"<0.{minor + 1}" if major == 0 else f"<{major + 1}"
    m = re.fullmatch(r"\^?\s*(\d+(?:\.\d+){0,2})", old.strip())
    if m:
        return f">={m.group(1)}, {upper}"
    m = re.fullmatch(r"(>=\s*\d+(?:\.\d+){0,2})\s*,\s*<\s*[\d.]+", old.strip())
    if m:
        return f"{m.group(1).replace(' ', '')}, {upper}"
    raise Refused(
        f"{where}: can't widen engine = \"{old}\" to admit {api}; write its range by hand "
        f"(`--engine` on its own release) and run the kernel's release again"
    )


def ahead(ver):
    """The next breaking version: 0.2.0 after 0.1.4, 2.0.0 after 1.3.0."""
    major, minor, _, _ = version(ver)
    return f"0.{minor + 1}.0" if major == 0 else f"{major + 1}.0.0"


def patched(ver):
    """The next patch: 0.1.1 after 0.1.0."""
    major, minor, patch, _ = version(ver)
    return f"{major}.{minor}.{patch + 1}"


# --- The tree ---


def run(args, cwd=None, check=True, input=None):
    p = subprocess.run(
        args, cwd=cwd or REPO, capture_output=True, text=True, encoding="utf-8",
        errors="replace", input=input,
    )
    if check and p.returncode != 0:
        raise Refused(f"`{' '.join(args)}` failed: {(p.stderr or p.stdout).strip()}")
    return p


def git(*args, check=True, input=None):
    return run(["git", *args], check=check, input=input).stdout


def bash():
    """Git's bash: on Windows a bare `bash` may be WSL's."""
    if os.name == "nt":
        exec_path = Path(git("--exec-path").strip())
        for up in (3, 2):
            candidate = exec_path.parents[up - 1] / "bin" / "bash.exe"
            if candidate.is_file():
                return str(candidate)
    return shutil.which("bash") or "bash"


def manifest_path(name):
    return f"packages/{name}/package.toml"


def packages():
    """Every package's name, the kernel's included."""
    return sorted(p.parent.name for p in (REPO / "packages").glob("*/package.toml"))


def read(path):
    with open(REPO / path, encoding="utf-8", newline="") as f:
        return f.read()


def write(path, text):
    with open(REPO / path, "w", encoding="utf-8", newline="") as f:
        f.write(text)


def number(manifest):
    """The number a release moves: the kernel's `api`, a package's `version`."""
    pkg = manifest.get("package", {})
    return pkg.get("api") if pkg.get("name") == KERNEL else pkg.get("version")


def set_key(text, table, key, value, path):
    """`key = "value"` in `[table]`, every other byte kept (comments, CRLF)."""
    out, here, done = [], False, False
    for line in text.splitlines(keepends=True):
        head = re.match(r"^\s*\[([^\]]+)\]\s*(#.*)?$", line.rstrip("\r\n"))
        if head:
            here = head.group(1).strip() == table
        elif here and not done:
            m = re.match(rf'^(\s*{re.escape(key)}\s*=\s*)"[^"]*"(.*?)(\r?\n)?$', line)
            if m:
                line = f'{m.group(1)}"{value}"{m.group(2)}{m.group(3) or ""}'
                done = True
        out.append(line)
    if not done:
        raise Refused(f"{path}: no `{key} = \"..\"` line under [{table}] to set")
    return "".join(out)


def tags(cwd=None):
    """Every tag's name, type, date and message: this repository's, or the
    one at `cwd` (an outside package's, fetched by `outside_releases`)."""
    fmt = "%(refname:short)%1f%(objecttype)%1f%(taggerdate:short)%1f%(contents)%1e"
    out = run(["git", "for-each-ref", "refs/tags", f"--format={fmt}"], cwd=cwd).stdout
    rows = []
    for rec in out.split("\x1e"):
        rec = rec.lstrip("\n")
        if rec:
            name, kind, date, contents = (rec.split("\x1f") + ["", "", ""])[:4]
            rows.append((name, kind, date, contents))
    return rows


def split_message(message):
    """A tag message as (its head's TOML, its notes)."""
    chunks = message.replace("\r\n", "\n").split("\n\n")
    n = 0
    while n < len(chunks) and chunks[n].lstrip().startswith("["):
        n += 1
    return "\n\n".join(chunks[:n]), "\n\n".join(chunks[n:]).strip("\n")


_RELEASES = []  # releases(), read once until a tag is made


def releases():
    if not _RELEASES:
        _RELEASES.append(read_releases())
    return _RELEASES[0]


def read_releases(cwd=None):
    """Every release, newest first: what the tags' messages say (the data
    form, ADR 0145 section 7). A tag whose message doesn't open with its own
    name and version (`dxc-static-v...`, a light tag) is not a release."""
    out = []
    for tag, kind, date, message in tags(cwd):
        m = TAG_RE.match(tag)
        if not m or kind != "tag":
            continue
        head, notes = split_message(message)
        try:
            data = tomllib.loads(head)
        except tomllib.TOMLDecodeError:
            continue
        pkg = data.get("package", {})
        name, ver = m.group("name"), m.group("version")
        if pkg.get("name") != name or number(data) != ver:
            continue
        out.append({
            "package": name,
            "version": ver,
            "engine": pkg.get("api") if name == KERNEL else pkg.get("engine", "*"),
            "requires": data.get("requires", {}),
            "recommends": data.get("recommends", {}),
            "date": date,
            "tag": tag,
            "notes": notes,
        })
    out.sort(key=lambda r: (r["date"], r["package"], order(version(r["version"]))), reverse=True)
    return out


def tag_name(name, ver):
    return f"{name}-v{ver}"


def toml_str(v):
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, (int, float)):
        return str(v)
    return json.dumps(str(v), ensure_ascii=False)


def toml_key(k):
    return k if re.fullmatch(r"[A-Za-z0-9_-]+", k) else json.dumps(k)


def head(manifest):
    """The release's manifest head as TOML (ADR 0145 section 7)."""
    pkg = manifest["package"]
    lines = ["[package]", f"name = {toml_str(pkg['name'])}", f"version = {toml_str(pkg['version'])}"]
    if pkg["name"] == KERNEL:
        lines.append(f"api = {toml_str(pkg['api'])}")
    else:
        lines.append(f"engine = {toml_str(pkg.get('engine', '*'))}")
    for table in ("requires", "recommends"):
        if manifest.get(table):
            lines += ["", f"[{table}]"]
            lines += [f"{toml_key(k)} = {toml_str(v)}" for k, v in manifest[table].items()]
    return "\n".join(lines)


def previous(name, ver):
    """The newest release of `name` below `ver`, or None."""
    older = [r for r in releases() if r["package"] == name and order(version(r["version"])) < order(version(ver))]
    return max(older, key=lambda r: order(version(r["version"])), default=None)


_DAYS = {}  # since date -> changelog.sh's days, read once a run


def changelog_days(since):
    """Every package's changelog days dated `since` or later, as (date,
    package, heading block, [entry blocks]): one `changelog.sh since --all`
    a run (it reads the whole history, seconds a call), filtered here."""
    for read_since, days in _DAYS.items():
        if read_since <= since:
            return [d for d in days if d[0] >= since]
    p = run([bash(), "scripts/changelog.sh", "since", since, "--all"])
    days = []
    for block in re.split(r"(?m)^(?=## |### )", p.stdout.replace("\r\n", "\n").strip("\n")):
        m = DAY.match(block)
        if m:
            days.append((m.group(1), m.group(2) or KERNEL, block, []))
        elif block.startswith("### ") and days:
            days[-1][3].append(block)
    _DAYS[since] = days
    return days


def notes(name, ver):
    """The package's changelog entries since its previous tag, less those
    that tag's notes already hold (a same-day entry, which `since` repeats)."""
    prev = previous(name, ver)
    since = prev["date"] if prev else "1970-01-01"
    held = set(re.findall(r"^### .*$", prev["notes"], re.M)) if prev else set()
    # Drop each held entry, then each day heading left with none
    kept, entries = "", []
    for _, pkg, day, blocks in changelog_days(since):
        if pkg != name:
            continue
        es = [b for b in blocks if b.splitlines()[0] not in held]
        entries += es
        if es:
            kept += day + "".join(es)
    kept = kept.strip("\n")
    if prev:
        first = f"Notes: {name}'s changelog entries since {prev['tag']} ({since})"
    else:
        first = f"Notes: every changelog entry filed under {name} (its first release tag)"
    if not kept:
        return f"{first}: none."
    return f"{first}, {len(entries)} of them.\n\n{kept}"


def message(manifest, baseline=False):
    if baseline:
        # A version the package has had since before releases were tags: its
        # history is the changelog's, and the next release's notes start here
        said = "Notes: the baseline, tagged as it stood when releases became tags (ADR 0145); its history is the changelog's."
    else:
        said = notes(manifest["package"]["name"], number(manifest))
    return f"{head(manifest)}\n\n{said}\n"


# --- release ---


def outside_message(manifest, notes_text):
    """The tag message of a package kept in a repository of its own (#2175):
    the same head as a release here, then its notes, which that repository
    writes (it has no changelog.sh). `rhythm-v0.1.0`'s, read back by
    `list` and by `flint build`'s source resolver as any release's."""
    said = notes_text.strip("\n") if notes_text and notes_text.strip() else "Notes: none."
    if not said.startswith("Notes:"):
        said = "Notes:\n\n" + said
    return f"{head(manifest)}\n\n{said}\n"


def message_cmd(opts):
    if "manifest" not in opts:
        raise Refused("message takes --manifest <package.toml> [--notes <file>]")
    with open(opts["manifest"], encoding="utf-8") as f:
        manifest = tomllib.loads(f.read())
    notes_text = ""
    if "notes" in opts:
        with open(opts["notes"], encoding="utf-8") as f:
            notes_text = f.read()
    sys.stdout.write(outside_message(manifest, notes_text))
    return 0


def dirty():
    return [line[3:].strip().strip('"') for line in git("status", "--porcelain", "-uall").splitlines() if line.strip()]


def kernel_edits(api, base_commit):
    """The files a kernel release writes, as {path: text}, and a line for
    each: the kernel's manifest and workspace version, each package whose
    `engine` range the new api is outside, the toy fixture and the template."""
    edits, said = {}, []
    path = manifest_path(KERNEL)
    text = set_key(read(path), "package", "version", api, path)
    edits[path] = set_key(text, "package", "api", api, path)
    edits["Cargo.toml"] = set_key(read("Cargo.toml"), "workspace.package", "version", api, "Cargo.toml")
    said.append(f"engine {number(tomllib.loads(read(path)))} -> {api}: {path} and the root [workspace.package] version")
    for name in packages():
        if name == KERNEL:
            continue
        path = manifest_path(name)
        m = tomllib.loads(read(path))
        old = m["package"].get("engine", "*")
        if admits(old, api):
            continue
        ver = m["package"]["version"]
        changed = base_commit and git("diff", "--name-only", base_commit, "HEAD", "--", f"packages/{name}/").strip()
        major, minor, patch, _ = version(ver)
        if changed:
            new_ver = f"{major}.{minor + 1}.0" if major == 0 else f"{major + 1}.0.0"
            rng = caret(api)
            why = "its folder changed on this branch: a minor"
        else:
            new_ver, rng = f"{major}.{minor}.{patch + 1}", widened(old, api, path)
            why = "unchanged: a patch, its range widened"
        text = set_key(read(path), "package", "version", new_ver, path)
        edits[path] = set_key(text, "package", "engine", rng, path)
        said.append(f"{name} {ver} -> {new_ver}, engine \"{old}\" -> \"{rng}\" ({why})")
    for path in sorted(str(p.relative_to(REPO)).replace("\\", "/") for p in (REPO / FIXTURES).glob("*/package.toml")):
        old = tomllib.loads(read(path))["package"].get("engine")
        if old and not admits(old, api):
            edits[path] = set_key(read(path), "package", "engine", widened(old, api, path), path)
            said.append(f"{path}: the fixture's engine range widened (no tag: it isn't released)")
    if (REPO / TEMPLATE).is_file():
        old = tomllib.loads(read(TEMPLATE).replace("{{", "x").replace("}}", "x"))["package"].get("engine")
        if old and old != caret(api):
            edits[TEMPLATE] = set_key(read(TEMPLATE), "package", "engine", caret(api), TEMPLATE)
            said.append(f"{TEMPLATE}: a new game package starts at engine = \"{caret(api)}\"")
    return edits, said


def outside_releases(name, url):
    """Every release of a package kept in a repository of its own, read from
    that repository's `<name>-v*` tags (#2244): fetched shallow into a scratch
    bare repository and read as `list` reads this one's. Refused when the
    repository can't be read (not made yet, offline, private with no
    credentials), with git's own last line; never a prompt."""
    tmp = tempfile.mkdtemp(prefix=f"outside-{name}-")
    try:
        run(["git", "init", "-q", "--bare", tmp])
        env = {**os.environ, "GIT_TERMINAL_PROMPT": "0", "GCM_INTERACTIVE": "never"}
        try:
            p = subprocess.run(
                ["git", "-C", tmp, "fetch", "-q", "--depth=1", "--no-tags", url,
                 f"+refs/tags/{name}-v*:refs/tags/{name}-v*"],
                capture_output=True, text=True, encoding="utf-8", errors="replace", env=env, timeout=120,
            )
        except subprocess.TimeoutExpired:
            raise Refused(f"{url} didn't answer in 120 s")
        if p.returncode != 0:
            said = [line.strip() for line in p.stderr.splitlines() if line.strip()]
            raise Refused(said[-1] if said else f"git fetch exited {p.returncode}")
        return [r for r in read_releases(tmp) if r["package"] == name]
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def outside_check(api):
    """What the kernel at `api` means for each package its `[outside]` table
    names (#2244), as (lines, behind). Such a package isn't carried, so a
    kernel release can't widen its range as it does the carried ones'; it
    reads the package's own tags and says, of the newest release the line a
    game is told to write (`version` there) resolves to, whether its
    `engine` range admits `api`, and if not, the release to make in that
    repository. `behind` counts those; one that can't be read is said, not
    counted."""
    outside = tomllib.loads(read(manifest_path(KERNEL))).get("outside", {})
    lines, behind = [], 0
    for name, entry in sorted(outside.items()):
        url, line_range = entry.get("git"), entry.get("version", "*")
        if not url:
            lines.append(f"{name} (outside): [outside] gives it no `git`, so its releases can't be read")
            continue
        try:
            rels = outside_releases(name, url)
        except Refused as e:
            lines.append(f"{name} (outside, {url}) can't be read ({e}): check by hand that its newest "
                         f"release's engine range admits {api}")
            continue
        if not rels:
            lines.append(f"{name} (outside, {url}) has no release yet (no {name}-v* tag): its first "
                         f"must admit {api}, as engine = \"{caret(api)}\" does")
            continue
        newest = lambda rs: max(rs, key=lambda r: order(version(r["version"])))  # noqa: E731
        in_line = [r for r in rels if admits(line_range, r["version"])]
        ok = [r for r in in_line if admits(r["engine"], api)]
        if ok:
            r = newest(ok)
            lines.append(f"{name} (outside, {url}): {r['version']} ({r['tag']}) says engine = \"{r['engine']}\", "
                         f"which admits {api}")
            continue
        behind += 1
        last = newest(in_line or rels)
        try:
            wider = widened(last["engine"], api, name)
        except Refused:
            wider = caret(api)
        said = (f"{name} (outside, {url}): its newest release {last['version']} ({last['tag']}) says "
                f"engine = \"{last['engine']}\", which {api} leaves behind, so a game's "
                f"`{name} = {{ version = \"{line_range}\", git = \"{url}\" }}` won't build on this engine. "
                f"In that repository, release {name} {patched(last['version'])} with engine = \"{wider}\"")
        later = [r for r in rels if r not in in_line and admits(r["engine"], api)]
        if later:
            r = newest(later)
            said += (f", or move [outside] {name}'s version past \"{line_range}\": "
                     f"{r['version']} ({r['tag']}) admits {api}")
        lines.append(said)
    return lines, behind


def outside_cmd(opts):
    """`outside [--api <v>]`: `outside_check` on its own, at the kernel's
    `api` on disk or the one given; exit 1 when one is left behind."""
    api = opts.get("api") or tomllib.loads(read(manifest_path(KERNEL)))["package"]["api"]
    version(api)
    lines, behind = outside_check(api)
    for line in lines or ["the kernel's [outside] table names no package"]:
        print(f"package-release: {line}")
    return 1 if behind else 0


def record_surfaces(names):
    """A release records the surface it releases (#2118): each released
    package's `packages/<name>/surface.txt`, from a `flint` built with every
    package, which `scripts/package-api-check.py` holds the next PRs to."""
    names = sorted(set(names))
    command = ["scripts/package-api-check.py", "--record", *names]
    flint = next((p for p in (REPO / "target/debug/flint.exe", REPO / "target/debug/flint") if p.is_file()), None)
    if flint is None or not (REPO / command[0]).is_file():
        print(f"package-release: record what it releases with a flint built with every package: "
              f"python3 {' '.join(command)}")
        return
    p = run([sys.executable, *command, "--flint", str(flint)], check=False)
    sys.stdout.write(p.stdout)
    if p.returncode != 0:
        print(f"package-release: recording the surface failed; run it again once flint is built: "
              f"python3 {' '.join(command)}\n{p.stderr.strip()}", file=sys.stderr)


def release(args):
    name, ver, engine, dry, base, no_lock = (
        args["name"], args["version"], args.get("engine"), args.get("dry_run"),
        args.get("base") or "origin/main", args.get("no_lock"),
    )
    if name not in packages():
        raise Refused(f"no package '{name}': the packages are {', '.join(packages())}")
    path = manifest_path(name)
    manifest = tomllib.loads(read(path))
    current = number(manifest)
    version(ver)
    if order(version(ver)) <= order(version(current)):
        raise Refused(f"{name} is {current} in {path}: {ver} isn't ahead of it")
    tag = tag_name(name, ver)
    if git("tag", "--list", tag).strip():
        raise Refused(f"{name} {ver} is taken: the tag {tag} exists; release the next version")
    files = dirty()
    if files:
        raise Refused("the tree is dirty: commit or set aside " + ", ".join(files) + " first")
    folder = f"packages/{name}/"
    base_commit = git("merge-base", base, "HEAD", check=False).strip()
    if not base_commit:
        print(f"package-release: no merge base with {base}: this branch's commits aren't checked", file=sys.stderr)
    elif name != KERNEL:
        outside = [f for f in git("diff", "--name-only", base_commit, "HEAD").splitlines() if f and not f.startswith(folder)]
        if outside:
            raise Refused(
                f"a release of {name} changes nothing outside {folder}, but this branch's commits since "
                f"{base} change " + ", ".join(outside) + ": release from a branch of its own"
            )
    kernel = tomllib.loads(read(manifest_path(KERNEL)))["package"]["api"]
    if name == KERNEL:
        if engine:
            raise Refused("the kernel has no engine range: --engine is a package's")
        edits, said = kernel_edits(ver, base_commit)
        # The packages it doesn't carry: their ranges are theirs to widen,
        # so the release says which it leaves behind (#2244)
        outside_said, _ = outside_check(ver)
    else:
        outside_said = []
        text = set_key(read(path), "package", "version", ver, path)
        said = [f"{name} {current} -> {ver}"]
        if engine:
            if not admits(engine, kernel):
                raise Refused(f"engine = \"{engine}\" doesn't admit the kernel's api {kernel} ({manifest_path(KERNEL)})")
            said.append(f"engine \"{manifest['package'].get('engine')}\" -> \"{engine}\"")
            text = set_key(text, "package", "engine", engine, path)
        edits = {path: text}
        for other in packages():
            req = tomllib.loads(read(manifest_path(other))).get("requires", {}).get(name)
            if other != name and isinstance(req, str) and not admits(req, ver):
                raise Refused(
                    f"{manifest_path(other)} requires {name} = \"{req}\", which {ver} is outside: "
                    f"release {other} with a [requires] range that admits it first, in its own PR"
                )
    if dry:
        msg = head(tomllib.loads(edits.get(path, read(path)))) + "\n\n" + notes(name, ver) + "\n"
        for p, text in edits.items():
            sys.stdout.writelines(difflib.unified_diff(
                read(p).replace("\r\n", "\n").splitlines(True), text.replace("\r\n", "\n").splitlines(True),
                f"a/{p}", f"b/{p}",
            ))
        if name == KERNEL and (REPO / "Cargo.lock").is_file() and not no_lock:
            print("(and Cargo.lock, by `cargo update --workspace --offline`: every crate's version moves)")
        others = [
            tag_name(m["package"]["name"], number(m)) for p, t in edits.items()
            if p.startswith("packages/") and p != path for m in [tomllib.loads(t)]
        ]
        if others:
            print(f"\nThe re-released packages' tags, made after the merge too: {', '.join(others)}")
        if outside_said:
            print("\nThe packages kept outside, which this release can't edit:")
            for line in outside_said:
                print(f"package-release: outside: {line}")
        print(f"\nThe tag package-release.yml makes after the merge: {tag}, annotated, its message:\n")
        print(msg)
        return 0
    for p, text in edits.items():
        write(p, text)
    if name == KERNEL and (REPO / "Cargo.lock").is_file() and not no_lock:
        if run(["cargo", "update", "--workspace", "--offline"], check=False).returncode != 0:
            run(["cargo", "update", "--workspace"])
    if name != KERNEL:
        outside = [f for f in dirty() if not f.startswith(folder)]
        if outside:
            git("checkout", "--", *edits)
            raise Refused(f"the release wrote outside {folder} (" + ", ".join(outside) + "): put back, nothing released")
    for line in said:
        print(f"package-release: {line}")
    for line in outside_said:
        print(f"package-release: outside: {line}")
    record_surfaces([name] + [
        p.split("/")[1] for p in edits if p.startswith("packages/") and p.endswith("/package.toml") and p != path
    ])
    print(f"package-release: commit it and open a PR; after the merge package-release.yml tags {tag}")
    if name == KERNEL:
        print("package-release: a kernel release's PR runs the package matrix: bash scripts/package-check.sh --build, and each package's tests")
    return 0


# --- tag (the workflow) ---


def manifests_at(rev):
    """{name: manifest} of every package.toml in commit `rev`."""
    paths = [p for p in git("ls-tree", "-r", "--name-only", rev, "--", "packages").splitlines()
             if len(p.split("/")) == 3 and p.endswith("/package.toml")]
    # One `cat-file --batch` for them all: a git process costs ~40 ms on Windows
    raw = subprocess.run(["git", "cat-file", "--batch"], cwd=REPO, capture_output=True,
                         input="".join(f"{rev}:{p}\n" for p in paths).encode()).stdout
    out, at = {}, 0
    for path in paths:
        eol = raw.index(b"\n", at)
        size = int(raw[at:eol].split()[2])
        body = raw[eol + 1:eol + 1 + size].decode("utf-8")
        at = eol + 1 + size + 1
        try:
            out[path.split("/")[1]] = tomllib.loads(body)
        except tomllib.TOMLDecodeError:
            pass
    return out


def tag(args):
    before, after, remote, dry, baseline = (
        args.get("before"), args.get("after") or "HEAD", args.get("push"), args.get("dry_run"), args.get("baseline"),
    )
    after = git("rev-parse", after).strip()
    now = manifests_at(after)
    have = set(git("tag", "--list").split())
    if baseline:
        moved = {n: m for n, m in now.items() if number(m) and tag_name(n, number(m)) not in have}
    else:
        if not before or NO_COMMIT.match(before) or run(["git", "cat-file", "-e", f"{before}^{{commit}}"], check=False).returncode:
            print("package-release: no commit before this push to compare: nothing tagged (tag --baseline tags what has no tag)")
            return 0
        then = manifests_at(before)
        moved = {}
        for n, m in now.items():
            new, old = number(m), number(then.get(n, {}))
            if new and new != old:
                if old and order(version(new)) < order(version(old)):
                    print(f"package-release: {n} went back from {old} to {new}: not a release, not tagged")
                    continue
                moved[n] = m
    if not moved:
        print("package-release: no package's version moved: nothing to tag")
        return 0
    # One read of the changelog for every tag's notes, from the oldest date
    if not baseline:
        floor = [previous(n, number(m)) for n, m in moved.items()]
        changelog_days(min((r["date"] if r else "1970-01-01") for r in floor))
    taken = []
    for n, m in sorted(moved.items()):
        t = tag_name(n, number(m))
        if t in have:
            at = git("rev-list", "-n", "1", t).strip()
            if at != after:
                taken.append(f"{n} {number(m)} is taken: {t} is on {at[:12]}")
            continue
        text = message(m, baseline)
        if dry:
            print(f"--- {t} on {after[:12]} ---\n{text}")
            continue
        git("tag", "-a", "--cleanup=verbatim", "-F", "-", t, after, input=text)
        _RELEASES.clear()
        print(f"package-release: tagged {t} on {after[:12]}")
        if remote:
            # Asked first: a tag made again within the same second is the
            # same object, which git pushes as "up to date", not refused
            # (CI's Linux runner did, #2118)
            there = run(["git", "ls-remote", "--tags", remote, f"refs/tags/{t}"], check=False).stdout.strip()
            p = run(["git", "push", remote, f"refs/tags/{t}"], check=False) if not there else None
            if p is None or p.returncode != 0:
                git("tag", "-d", t)
                if p is None:
                    why = "it has the tag already"
                else:
                    why = p.stderr.strip().splitlines()[-1] if p.stderr.strip() else "rejected"
                taken.append(f"{n} {number(m)} is taken: {remote} refused {t} ({why}); another release pushed it first")
            else:
                print(f"package-release: pushed {t} to {remote}")
    for line in taken:
        print(f"package-release: {line}", file=sys.stderr)
    return 1 if taken else 0


# --- list and the book ---


def list_cmd(args):
    rows = [r for r in releases() if not args.get("package") or r["package"] == args["package"]]
    if args.get("json"):
        print(json.dumps(rows, indent=2, ensure_ascii=False))
        return 0
    if not rows:
        print("no release tags here (a shallow clone fetches them with git fetch --depth=1 origin '+refs/tags/*:refs/tags/*')")
        return 0
    for r in rows:
        print(f"{r['package']:<16} {r['version']:<12} engine {r['engine']:<16} {r['date']}  {r['tag']}")
    return 0


def page(rows):
    lines = [
        "# Package releases",
        "",
        "<!-- Written by `python3 scripts/package-releases.py --book` in a Flint checkout, from its",
        "     release tags; the book's CI runs its --check-book. Edit the script, not this page. -->",
        "",
        "Every release of a package is an annotated tag on Flint's `main`, `<package>-v<version>`",
        "(the kernel's is `engine-v<api>`), made by `package-release.yml` after the merge that moved",
        "its version ([ADR 0145](https://github.com/chrischaps/Flint/blob/main/docs/adr/0145-independent-versions-sources-the-lock-and-the-subtree.md),",
        "section 13). This table is read from them, newest first. **Engine** is the range of the",
        "kernel's API version the release admits, and for the kernel its API version. A release's",
        "notes, its `[requires]` and its `[recommends]` are in its tag's message:",
        "",
        "```bash",
        "git tag -l --format='%(contents)' sprite-v0.1.0",
        "python3 scripts/package-releases.py list --package sprite",
        "```",
        "",
        "A package that isn't listed has never been released past the version it began at, 0.1.0.",
        "How to release one: [scripts/CLAUDE.md](https://github.com/chrischaps/Flint/blob/main/scripts/CLAUDE.md),",
        "\"Releasing a package\".",
        "",
    ]
    if not rows:
        lines.append("No package has a release tag yet.")
    else:
        lines += ["| Package | Version | Engine | Date | Tag |", "|---|---|---|---|---|"]
        lines += [
            f"| `{r['package']}` | {r['version']} | `{r['engine']}` | {r['date']} | `{r['tag']}` |" for r in rows
        ]
    return "\n".join(lines) + "\n"


def book(book_dir, check):
    target = Path(book_dir) / PAGE
    rows = releases()
    text = page(rows)
    if not check:
        target.parent.mkdir(parents=True, exist_ok=True)
        with open(target, "w", encoding="utf-8", newline="\n") as f:
            f.write(text)
        print(f"package-releases: wrote {target} ({len(rows)} releases)")
        return 0
    problems = []
    on_disk = target.read_text(encoding="utf-8").replace("\r\n", "\n") if target.is_file() else None
    if on_disk != text:
        problems.append(f"{target} isn't what the tags say" if on_disk is not None else f"{target} is missing")
    newest = {}
    for r in rows:
        if r["package"] not in newest or order(version(r["version"])) > order(version(newest[r["package"]]["version"])):
            newest[r["package"]] = r
    for name in packages():
        ver = number(tomllib.loads(read(manifest_path(name))))
        row = newest.get(name)
        listed = row["version"] if row else FIRST
        if order(version(ver)) > order(version(listed)):
            problems.append(
                f"{manifest_path(name)} says {name} {ver}, but the table's newest {name} is "
                + (f"{listed} ({row['tag']})" if row else f"none (unreleased at {FIRST})")
                + ": the version moved without the table"
            )
    if not problems:
        print(f"package-releases: {target} holds the {len(rows)} releases the tags hold")
        return 0
    for p in problems:
        print(f"package-releases: {p}", file=sys.stderr)
    if git("rev-parse", "--is-shallow-repository").strip() == "true" and not rows:
        print("package-releases: this clone is shallow and has no release tags: git fetch --depth=1 origin '+refs/tags/*:refs/tags/*'", file=sys.stderr)
    print("package-releases: run `python3 scripts/package-releases.py --book` once the release's tag is made, and commit the page in the book", file=sys.stderr)
    return 1


# --- the self-test ---


FRAGMENT = """### {title} (#{n})
**Package.** toy
**What changed.** {what}
**What to do.** Nothing.
"""


def self_test():
    """Releases in a scratch repository: a copy of the manifests, the
    changelog tool and the files a release must not touch, with a bare
    origin standing for GitHub."""
    failures = []

    def check(ok, what):
        if not ok:
            failures.append(what)
            print(f"  FAIL {what}", file=sys.stderr)

    # An outside package's message (#2175): the head a release here writes,
    # read back as one, with the notes the other repository gives
    outside = {"package": {"name": "rhythm", "version": "0.1.0", "engine": "^0.1"},
               "requires": {"audio": "*", "music": "^0.1.1"}}
    text = outside_message(outside, "The first release outside the engine.\n")
    head_text, notes_text = split_message(text)
    check(tomllib.loads(head_text)["package"] == outside["package"]
          and tomllib.loads(head_text)["requires"] == outside["requires"], "outside: the head reads back")
    check(notes_text.startswith("Notes:") and "first release outside" in notes_text, "outside: the notes follow")
    check(split_message(outside_message(outside, ""))[1].strip() == "Notes: none.", "outside: no notes")

    tmp = Path(tempfile.mkdtemp(prefix="package-releases-"))
    try:
        tree, origin, book_dir = tmp / "tree", tmp / "origin.git", tmp / "book"
        copies = ["scripts/package-releases.py", "scripts/changelog.sh", "Cargo.toml", "Cargo.lock",
                  "crates/flint-player/Cargo.toml", "crates/flint-cli/Cargo.toml", "CHANGELOG.md",
                  "changelog.d/README.md", TEMPLATE, f"{FIXTURES}/toy/package.toml"]
        copies += [manifest_path(n) for n in packages()]
        for c in copies:
            if (REPO / c).is_file():
                (tree / c).parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(REPO / c, tree / c)
        (tree / "changelog").mkdir()
        (tree / "packages/toy").mkdir()
        shutil.copyfile(REPO / FIXTURES / "toy/package.toml", tree / "packages/toy/package.toml")
        # The kernel's [outside] table names two packages kept elsewhere
        # (#2244): rhythm, a repository here with release tags, and one
        # whose repository isn't there. Nothing in the self-test asks GitHub
        far, gone = tmp / "rhythm", (tmp / "gone").as_posix()
        kernel_toml = tree / manifest_path(KERNEL)
        text = kernel_toml.read_text(encoding="utf-8")
        table = ("[outside]\n"
                 f'rhythm = {{ git = "{far.as_posix()}", version = "^0.1", commands = ["music chart"] }}\n'
                 f'gone = {{ git = "{gone}", version = "^0.1" }}\n\n')
        m = re.search(r"^\[outside\]\r?\n.*?(?=^\[)", text, re.S | re.M)
        text = text[:m.start()] + table + text[m.end():] if m else text.replace("[provides]", table + "[provides]", 1)
        kernel_toml.write_text(text, encoding="utf-8")

        def sh(*a, check_ok=True, input=None):
            p = subprocess.run(a, cwd=tree, capture_output=True, text=True, encoding="utf-8", errors="replace", input=input)
            if check_ok and p.returncode != 0:
                raise Refused(f"self-test: {' '.join(a)}: {p.stderr.strip() or p.stdout.strip()}")
            return p

        def g(*a, **k):
            return sh("git", *a, **k).stdout.strip()

        def tool(*a):
            return sh(sys.executable, "scripts/package-releases.py", *a, check_ok=False)

        def rel(*a):
            return tool("release", *a)

        def fragment(n, title, what):
            (tree / f"changelog.d/{n}-toy.md").write_text(FRAGMENT.format(n=n, title=title, what=what), encoding="utf-8")

        def merge(branch):
            """Squash-merge `branch` into main and push, as GitHub would:
            returns (before, after) for the workflow's `tag`."""
            before = g("rev-parse", "main")
            g("checkout", "-q", "main")
            g("merge", "-q", "--squash", branch)
            g("commit", "-q", "-m", f"Merge {branch}")
            g("push", "-q", "origin", "main")
            return before, g("rev-parse", "main")

        def edit(path, old, new):
            f = tree / path
            f.write_text(f.read_text(encoding="utf-8").replace(old, new, 1), encoding="utf-8")

        def at(path, table="package"):
            return tomllib.loads((tree / path).read_text(encoding="utf-8").replace("{{", "x").replace("}}", "x"))[table]

        # Every number the checks expect is read from the copied manifests,
        # never written here: a real release moves them, and the self-test
        # must still pass on the tree it leaves (#2151)
        api = at(manifest_path(KERNEL))["api"]
        toy_v, toy_e = at("packages/toy/package.toml")["version"], at("packages/toy/package.toml")["engine"]
        toy_2, api_2 = ahead(toy_v), ahead(api)
        toy_3, toy_e3 = ahead(toy_2), widened(toy_e, api_2, "the toy")

        subprocess.run(["git", "init", "-q", "--bare", str(origin)], check=True, capture_output=True)
        g("init", "-q", "-b", "main")
        g("config", "user.name", "self-test")
        g("config", "user.email", "self-test@example.invalid")
        g("config", "core.autocrlf", "false")
        g("remote", "add", "origin", str(origin))
        fragment(9001, "The toy's spring is stiffer", "The spring pulls twice as hard.")
        g("add", "-A")
        g("commit", "-q", "-m", "base")
        g("push", "-q", "origin", "main")
        g("fetch", "-q", "origin")

        print("package-releases: self-test: the baseline")
        p = tool("tag", "--baseline", "--push", "origin")
        made = re.findall(r"tagged (\S+)", p.stdout)
        check(p.returncode == 0 and len(made) == len(packages()) + 1 and f"toy-v{toy_v}" in made and f"engine-v{api}" in made,
              f"--baseline tags every package's version once: {made} {p.stderr.strip()}")
        check("Notes: the baseline" in g("tag", "-l", "--format=%(contents)", f"toy-v{toy_v}"), "a baseline tag's notes say what it is")
        p = tool("tag", "--baseline")
        check(p.returncode == 0 and "nothing to tag" in p.stdout, "a second --baseline tags nothing")

        print("package-releases: self-test: refusals")
        g("checkout", "-q", "-b", "plant")
        p = rel("toy", toy_v)
        check(p.returncode != 0 and "isn't ahead" in p.stderr, f"{toy_v} over {toy_v} is refused as not ahead: {p.stderr.strip()}")
        p = rel("toy", "0.0.9")
        check(p.returncode != 0 and "isn't ahead" in p.stderr, "0.0.9 is refused as not ahead")
        p = rel("toy", "0.2")
        check(p.returncode != 0 and "isn't a version" in p.stderr, "0.2 is refused as no version")
        p = rel("nope", "1.0.0")
        check(p.returncode != 0 and "no package 'nope'" in p.stderr, "an unknown package is refused")
        with open(tree / "crates/flint-cli/Cargo.toml", "a", encoding="utf-8") as f:
            f.write("# planted\n")
        p = rel("toy", toy_2)
        check(p.returncode != 0 and "dirty" in p.stderr and "crates/flint-cli/Cargo.toml" in p.stderr,
              f"a dirty tree is refused, naming the file: {p.stderr.strip()}")
        g("checkout", "--", ".")
        with open(tree / "CHANGELOG.md", "a", encoding="utf-8") as f:
            f.write("\nplanted\n")
        g("commit", "-q", "-am", "planted edit outside the folder")
        p = rel("toy", toy_2)
        check(p.returncode != 0 and "CHANGELOG.md" in p.stderr and "outside packages/toy/" in p.stderr,
              f"a commit outside the folder is refused, naming the file: {p.stderr.strip()}")
        g("reset", "-q", "--hard", "main")
        edit(manifest_path("flipbook"), "[requires]\n", f'[requires]\ntoy = "{caret(toy_v)}"\n')
        g("commit", "-q", "-am", f"planted: flipbook requires toy {caret(toy_v)}")
        p = rel("toy", toy_2, "--base", "HEAD")
        check(p.returncode != 0 and "packages/flipbook/package.toml requires toy" in p.stderr,
              f"a dependent's range that refuses the new version is named: {p.stderr.strip()}")
        g("reset", "-q", "--hard", "main")
        p = rel("toy", toy_2, "--engine", caret(api_2))
        check(p.returncode != 0 and "doesn't admit the kernel's api" in p.stderr, "an --engine the kernel is outside is refused")

        print(f"package-releases: self-test: toy {toy_2}")
        g("checkout", "-q", "main")
        g("checkout", "-q", "-b", "release-toy-2")
        p = rel("toy", toy_2, "--dry-run")
        check(p.returncode == 0 and f'+version = "{toy_2}"' in p.stdout and f"toy-v{toy_2}" in p.stdout
              and "The toy's spring is stiffer" in p.stdout, f"--dry-run prints the diff, the tag and the notes: {p.stdout}{p.stderr}")
        check(g("status", "--porcelain") == "", "--dry-run writes nothing")
        p = rel("toy", toy_2)
        check(p.returncode == 0, f"toy {toy_2} releases: {p.stderr.strip()}")
        stat = g("diff", "--stat")
        changed = g("diff", "--name-only").splitlines()
        check(changed == ["packages/toy/package.toml"], f"git diff --stat names only the toy's folder: {stat}")
        for kept in ("Cargo.lock", "crates/flint-player/Cargo.toml", "crates/flint-cli/Cargo.toml", "CHANGELOG.md", "Cargo.toml"):
            check(kept not in changed, f"a release doesn't edit {kept}")
        g("commit", "-q", "-am", f"Release toy {toy_2}")
        before, after = merge("release-toy-2")
        p = tool("tag", "--before", before, "--after", after, "--push", "origin")
        check(p.returncode == 0 and f"tagged toy-v{toy_2}" in p.stdout, f"the workflow's step tags toy-v{toy_2}: {p.stdout}{p.stderr}")
        msg = g("tag", "-l", "--format=%(contents)", f"toy-v{toy_2}")
        check(msg.startswith(f'[package]\nname = "toy"\nversion = "{toy_2}"\nengine = "{toy_e}"'), f"the tag's message opens with the manifest head: {msg[:120]}")
        check("### The toy's spring is stiffer (#9001)" in msg and f"since toy-v{toy_v}" in msg, f"the tag carries the toy's changelog entry since its baseline: {msg}")
        check(g("ls-remote", "--tags", "origin", f"toy-v{toy_2}") != "", "the tag is pushed to origin")
        g("tag", "-d", f"toy-v{toy_2}")
        p = tool("tag", "--before", before, "--after", after, "--push", "origin")
        check(p.returncode != 0 and f"toy {toy_2} is taken" in p.stderr, f"a second push of the tag is told it's taken: {p.stderr.strip()}")
        g("fetch", "-q", "origin", "+refs/tags/*:refs/tags/*")
        p = tool("tag", "--before", before, "--after", before)
        check(p.returncode == 0 and "nothing to tag" in p.stdout, "a push that moves no version tags nothing")

        print(f"package-releases: self-test: toy {toy_3}")
        fragment(9002, "The toy's spring has a rest length", "A spring has a rest length.")
        g("add", "-A")
        g("commit", "-q", "-m", "toy: a rest length")
        g("push", "-q", "origin", "main")
        g("checkout", "-q", "-b", "release-toy-3")
        p = rel("toy", toy_2)
        check(p.returncode != 0 and "isn't ahead" in p.stderr, "a released version is refused as not ahead")
        p = rel("toy", toy_3, "--engine", toy_e3)
        check(p.returncode == 0, f"toy {toy_3} with a widened range releases: {p.stderr.strip()}")
        g("commit", "-q", "-am", f"Release toy {toy_3}")
        before, after = merge("release-toy-3")
        p = tool("tag", "--before", before, "--after", after, "--push", "origin")
        check(p.returncode == 0 and f"tagged toy-v{toy_3}" in p.stdout, f"the second release is tagged: {p.stderr.strip()}")
        msg = g("tag", "-l", "--format=%(contents)", f"toy-v{toy_3}")
        check("(#9002)" in msg and "(#9001)" not in msg, f"its notes hold the new entry, not the last release's: {msg}")
        rows = json.loads(tool("list", "--json", "--package", "toy").stdout)
        got = [(r["version"], r["engine"]) for r in rows]
        check(sorted(got, key=lambda r: order(version(r[0]))) == [(toy_v, toy_e), (toy_2, toy_e), (toy_3, toy_e3)], f"the data form lists both releases with their ranges: {got}")
        g("tag", "-a", "-m", "not a release", "dxc-static-v1.9.2609-1")
        g("tag", "sprite-v9.9.9")
        check(len(json.loads(tool("list", "--json").stdout)) == len(packages()) + 3, "a tag that isn't a package's, or isn't annotated, is no release")
        g("tag", "-d", "sprite-v9.9.9")

        print("package-releases: self-test: the book")
        p = tool("--check-book", str(book_dir))
        check(p.returncode != 0 and "missing" in p.stderr, "--check-book fails with no page")
        p = tool("--book", str(book_dir))
        check(p.returncode == 0, "--book writes the page")
        text = (book_dir / PAGE).read_text(encoding="utf-8")
        check(f"| `toy` | {toy_3} | `{toy_e3}` |" in text and text.index(f"| `toy` | {toy_3} |") < text.index(f"| `toy` | {toy_2} |"), "the page lists toy's releases, newest first")
        p = tool("--check-book", str(book_dir))
        check(p.returncode == 0, f"--check-book passes on the page --book wrote: {p.stderr.strip()}")
        edit("packages/toy/package.toml", f'version = "{toy_3}"', f'version = "{ahead(toy_3)}"')
        p = tool("--check-book", str(book_dir))
        check(p.returncode != 0 and f"toy {ahead(toy_3)}" in p.stderr and "moved without the table" in p.stderr,
              f"--check-book fails when a manifest's version moves without the table: {p.stderr.strip()}")
        g("checkout", "--", ".")
        # An untagged package past the first version: take one's tag away
        # and move it on (sprite's, whatever version a release left it at)
        sprite_v = at(manifest_path("sprite"))["version"]
        g("tag", "-d", f"sprite-v{sprite_v}")
        tool("--book", str(book_dir))
        edit(manifest_path("sprite"), f'version = "{sprite_v}"', f'version = "{ahead(sprite_v)}"')
        p = tool("--check-book", str(book_dir))
        check(p.returncode != 0 and f"none (unreleased at {FIRST})" in p.stderr, f"an untagged package past {FIRST} fails the check too")
        g("fetch", "-q", "origin", "+refs/tags/*:refs/tags/*")
        g("checkout", "--", ".")

        print(f"package-releases: self-test: outside packages ({api} -> {api_2})")
        far.mkdir()
        (far / "package.toml").write_text("[package]\nname = \"rhythm\"\n", encoding="utf-8")

        def far_git(*a):
            subprocess.run(["git", *a], cwd=far, check=True, capture_output=True)

        def far_release(ver, rng):
            """A release as rhythm's own workflow tags it, with `message`."""
            msg = tmp / "far-message.txt"
            msg.write_text(outside_message({"package": {"name": "rhythm", "version": ver, "engine": rng}}, ""), encoding="utf-8")
            far_git("tag", "-a", "--cleanup=verbatim", "-F", str(msg), f"rhythm-v{ver}")

        far_git("init", "-q", "-b", "main")
        far_git("config", "user.name", "self-test")
        far_git("config", "user.email", "self-test@example.invalid")
        far_git("add", "-A")
        far_git("commit", "-q", "-m", "rhythm")
        far_release("0.1.0", caret(api))
        # A later release past the line's ^0.1, on the new api
        far_release("0.2.0", caret(api_2))
        p = tool("outside")
        check(p.returncode == 0 and f'0.1.0 (rhythm-v0.1.0) says engine = "{caret(api)}", which admits {api}' in p.stdout,
              f"outside: a release whose range admits the kernel is said so: {p.stdout}{p.stderr}")
        check("gone (outside" in p.stdout and "can't be read" in p.stdout and p.stdout.count("\n") == 2,
              f"outside: a repository that isn't there is said, not counted: {p.stdout}")
        wider = widened(caret(api), api_2, "rhythm")
        p = rel("engine", api_2, "--dry-run", "--no-lock")
        check(p.returncode == 0 and f'engine = "{caret(api)}", which {api_2} leaves behind' in p.stdout
              and f'release rhythm 0.1.1 with engine = "{wider}"' in p.stdout
              and "move [outside] rhythm's version past \"^0.1\": 0.2.0 (rhythm-v0.2.0)" in p.stdout,
              f"a kernel release names the outside release it leaves behind, the one to make, and the later one: {p.stdout}{p.stderr}")
        p = tool("outside", "--api", api_2)
        check(p.returncode == 1 and "leaves behind" in p.stdout, f"outside --api: exit 1 when one is left behind: {p.stdout}")
        far_release("0.1.1", wider)
        p = tool("outside", "--api", api_2)
        check(p.returncode == 0 and f'0.1.1 (rhythm-v0.1.1) says engine = "{wider}", which admits {api_2}' in p.stdout,
              f"outside: once rhythm widens its range, the kernel's {api_2} leaves nothing behind: {p.stdout}{p.stderr}")

        print(f"package-releases: self-test: a kernel minor ({api} -> {api_2})")
        # Two packages the new api is outside, one changed on the branch and
        # one not: sprite and physics, unless a release left either admitting it
        outside = [n for n in dict.fromkeys(["sprite", "physics"] + packages()) if n not in (KERNEL, "toy")
                   and not admits(at(manifest_path(n)).get("engine", "*"), api_2)]
        check(len(outside) >= 2, f"two packages refuse the kernel's {api_2}, to be re-released: {outside}")
        moved, kept = (outside + ["sprite", "physics"])[:2]
        before_moved, before_kept = at(manifest_path(moved)), at(manifest_path(kept))
        fixture_e = at(f"{FIXTURES}/toy/package.toml")["engine"]
        g("checkout", "-q", "-b", "kernel-minor")
        edit(manifest_path(moved), 'summary = "', 'summary = "Changed: ')
        g("commit", "-q", "-am", f"{moved} needed a change for the kernel's {api_2}")
        p = rel("engine", api_2, "--no-lock")
        check(p.returncode == 0, f"engine {api_2} releases: {p.stderr.strip()}")
        changed = set(g("diff", "--name-only").splitlines())

        k = at(manifest_path(KERNEL))
        check((k["api"], k["version"]) == (api_2, api_2), "the kernel's api and version move together")
        check(at("Cargo.toml", "workspace")["package"]["version"] == api_2, "so does [workspace.package] version")
        s, ph, t = at(manifest_path(moved)), at(manifest_path(kept)), at("packages/toy/package.toml")
        moved_v, kept_v = ahead(before_moved["version"]), patched(before_kept["version"])
        check((s["version"], s["engine"]) == (moved_v, caret(api_2)),
              f"a package that changed ({moved} {before_moved['version']}) gets a minor and the new range: {s['version']} {s['engine']}")
        check((ph["version"], ph["engine"]) == (kept_v, widened(before_kept["engine"], api_2, kept)),
              f"one that didn't ({kept} {before_kept['version']}, {before_kept['engine']}) gets a patch, widened: {ph['version']} {ph['engine']}")
        check(t["version"] == toy_3 and "packages/toy/package.toml" not in changed, "one whose range admits the new api is left alone")
        want = fixture_e if admits(fixture_e, api_2) else widened(fixture_e, api_2, "the toy fixture")
        check(at(f"{FIXTURES}/toy/package.toml")["engine"] == want, f"the toy fixture's range widens to {want}")
        check(at(TEMPLATE)["engine"] == caret(api_2), f"flint init --package's template starts at {caret(api_2)}")
        check("Cargo.lock" not in changed, "--no-lock leaves Cargo.lock")
        g("commit", "-q", "-am", f"Release engine {api_2}")
        before, after = merge("kernel-minor")
        p = tool("tag", "--before", before, "--after", after)
        made = set(re.findall(r"tagged (\S+)", p.stdout))
        check({f"engine-v{api_2}", f"{moved}-v{moved_v}", f"{kept}-v{kept_v}"} <= made and not any(m.startswith("toy-") for m in made),
              f"the merge tags the kernel and each re-released package: {sorted(made)} {p.stderr.strip()}")

        print("package-releases: self-test: ranges")
        for req, ver, want in [("^0.1", "0.1.9", True), ("^0.1", "0.2.0", False), (">=0.1, <0.3", "0.2.5", True),
                               (">=0.1, <0.3", "0.3.0", False), ("*", "0.3.0-rc.1", True), ("^0.3", "0.3.0-rc.1", False),
                               ("^0.3.0-rc", "0.3.0-rc.1", True), ("~1.2", "1.2.9", True), ("~1.2", "1.3.0", False),
                               ("=0.2.7", "0.2.7", True), ("0.2", "0.2.4", True), ("<0.3", "0.3.0-rc.1", False)]:
            check(admits(req, ver) == want, f"admits({req!r}, {ver!r}) is {want}")
        check(widened("^0.1", "0.2.0", "x") == ">=0.1, <0.3" and widened(">=0.1, <0.3", "0.3.0", "x") == ">=0.1, <0.4", "widened ranges")
    except Refused as e:
        failures.append(str(e))
        print(f"  FAIL {e}", file=sys.stderr)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    if failures:
        print(f"package-releases: self-test: {len(failures)} failed", file=sys.stderr)
        return 1
    print("package-releases: self-test passed")
    return 0


# --- the command line ---


def parse(argv):
    """`[cmd, positionals..., --flag [value]]` into a dict."""
    flags = {"--dry-run", "--no-lock", "--json", "--baseline"}
    out, pos = {}, []
    i = 0
    while i < len(argv):
        a = argv[i]
        if a in flags:
            out[a[2:].replace("-", "_")] = True
        elif a.startswith("--") and "=" in a:
            k, v = a[2:].split("=", 1)
            out[k.replace("-", "_")] = v
        elif a.startswith("--"):
            if i + 1 >= len(argv):
                raise Refused(f"{a} takes a value")
            out[a[2:].replace("-", "_")] = argv[i + 1]
            i += 1
        else:
            pos.append(a)
        i += 1
    return pos, out


def main(argv):
    for stream in (sys.stdout, sys.stderr):
        stream.reconfigure(encoding="utf-8")  # the changelog's middle dot, on a cp1252 console
    try:
        if argv == ["--self-test"]:
            return self_test()
        if argv and argv[0] in ("--book", "--check-book"):
            return book(argv[1] if len(argv) > 1 else REPO / "docs/book", argv[0] == "--check-book")
        pos, opts = parse(argv)
        cmd = pos[0] if pos else ""
        if cmd == "release":
            if len(pos) != 3:
                raise Refused("release takes a package and a version: package-release.sh sprite 0.2.0")
            return release({"name": pos[1], "version": pos[2], **opts})
        if cmd == "tag":
            return tag(opts)
        if cmd == "list":
            return list_cmd(opts)
        if cmd == "outside":
            return outside_cmd(opts)
        if cmd == "message":
            return message_cmd(opts)
        print(__doc__, file=sys.stderr)
        return 2
    except Refused as e:
        print(f"package-release: {e}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
