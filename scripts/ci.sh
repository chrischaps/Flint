#!/usr/bin/env bash
# What a change must pass before it lands (#757).
#
#   scripts/ci.sh          formatting, every cited ADR has a record
#                          (scripts/adr-check.sh), every clippy.toml is the
#                          root list's copy (scripts/clippy-conf.sh --check, #761),
#                          no FLINT_* read past flint_core::env (#715),
#                          no pipe into grep -q under pipefail (#2200),
#                          the tree's shape (#760), no examples folder or
#                          path to one (scripts/examples-check.sh, #984),
#                          its size budget (scripts/size-check.py, ADR 0122),
#                          the root CLAUDE.md's (scripts/claude-md-check.py,
#                          #992) and, with the book cloned at docs/book (its own
#                          repository since #1753), its crate table
#                          (tools/arch-analyzer --check-book): seconds, and one
#                          small build (the analyzer: 23 s and 126 MB cold, once
#                          a worktree). `scripts/issue.sh
#                          land` runs this (verify= in scripts/issue.conf), and
#                          so does CI's rustfmt job.
#   scripts/ci.sh --full   also what CI's clippy and wasm jobs run: native
#                          `cargo clippy --all-targets`, with the book cloned
#                          the book against the script API (`flint script api
#                          --check-book`) and its environment page (`flint env
#                          --check-book`: the book's CI runs both), the flags,
#                          styles and images of the CLAUDE.md files, the
#                          packages' pages and any book here against that `flint`
#                          (scripts/docs-check.py, CI's headless job),
#                          scripts/wasm-check.sh and the package
#                          matrix (scripts/package-check.sh --build, CI's
#                          package matrix job, #1336: fifteen `cargo check`s,
#                          each package alone, all and none) and the epic's
#                          done-when on a `flint init` project that `flint
#                          build` builds (scripts/package-done-when.py, CI's
#                          package done-when job, #1525), then the toy
#                          package added by its folder alone and taken out
#                          again (scripts/package-toy.py, the same job,
#                          #1560), two games on two releases of the toy
#                          from one checkout (scripts/package-versions.py,
#                          the same job, #2174: Phase 5's gate), and the 2d
#                          template built and played on the kernel alone
#                          (scripts/package-kernel-2d.py, CI's kernel 2d
#                          job, #1624). Minutes, and ten builds (the third
#                          is the debug `flint` most worktrees have
#                          already).
#   Both run the package gate's quick half: the generated Cargo blocks match
#   the manifests (scripts/package-sync.py --check), no package is named
#   in the kernel's source (scripts/package-names-check.py, #1560; every
#   crate the engine manifest lists since #1591), the crate graph holds
#   the one dependency rule (scripts/package-deps-check.py, #1624), and a
#   release changes only its folder (scripts/package-releases.py
#   --self-test, #2117), and the bump check's rules (scripts/package-api-check.py
#   --self-test, #2118; --full runs the check itself on the flint it built).
#
# Formatting is rustfmt's defaults at edition 2021 (rustfmt.toml). Fix a failure
# with `cargo fmt --all`; one file alone is `rustfmt <file>`.
set -euo pipefail

cd "$(dirname "$0")/.."

echo "ci: cargo fmt --all --check"
if ! cargo fmt --all -- --check >/dev/null 2>&1; then
    echo "ci: these files are not formatted:" >&2
    cargo fmt --all -- --check -l 2>/dev/null | sort -u >&2 || true
    echo "ci: run \`cargo fmt --all\`, commit, and try again" >&2
    exit 1
fi

echo "ci: scripts/adr-check.sh"
bash scripts/adr-check.sh

echo "ci: scripts/clippy-conf.sh --check"
bash scripts/clippy-conf.sh --check

# The root clippy.toml's rules are denied in every member (#979): each takes the
# workspace's lints, and none overrides them with a `[lints.*]` of its own, so a
# new crate can't leave a read past the vfs at a warning or unchecked.
echo "ci: every member takes [lints] workspace = true"
members=$(awk '/^members *= *\[/{on=1; next} on && /^\]/{exit} on' Cargo.toml | tr -d '\r' | sed -n 's/^ *"\([^"]*\)".*/\1/p')
bad_lints=""
# Unquoted on purpose: `packages/*/crates/*` (a package's crates, #1554)
# expands to each package crate, and a glob nothing matches is skipped
for m in $members; do
    manifest="$m/Cargo.toml"
    case "$m" in *'*'*) continue ;; esac
    # A glob's file that is no crate (launch/README.md, #1562)
    [ -f "$manifest" ] || continue
    text=$(tr -d '\r' < "$manifest")
    if ! awk '/^\[lints\]/{l=1; next} /^\[/{l=0} l && /^workspace *= *true/{ok=1} END{exit !ok}' <<< "$text"; then
        bad_lints="$bad_lints  $manifest: no \`[lints] workspace = true\`"$'\n'
    fi
    if grep -qE '^\[lints\.' <<< "$text"; then
        bad_lints="$bad_lints  $manifest: a \`[lints.*]\` table of its own"$'\n'
    fi
done
if [ -n "$bad_lints" ]; then
    echo "ci: every workspace member takes the workspace's lints (root Cargo.toml, #979):" >&2
    printf '%s' "$bad_lints" >&2
    echo "ci: add \`[lints]\` / \`workspace = true\` to the manifest; a call that means it carries #[allow(clippy::disallowed_methods)] // <reason>" >&2
    exit 1
fi

# Every FLINT_* switch is read through its row in flint_core::env (#715), so
# `flint env` and the book list it and a bad value warns. The table's test
# (crates/flint-core/tests/env_table.rs) also holds every "FLINT_..." name to it.
echo "ci: FLINT_* read only through flint_core::env"
reads=$(git grep -nE '(^|[^_[:alnum:]])var(_os)?\(\s*"FLINT_' -- '*.rs' ':!crates/flint-core/src/env.rs' || true)
if [ -n "$reads" ]; then
    echo "ci: these read a FLINT_* variable past flint_core::env; use the switch's getter (add a row for a new one):" >&2
    echo "$reads" >&2
    exit 1
fi

# No `writer | grep -q` in a script under pipefail (#2200): grep -q exits at
# its first match, a writer still writing dies of SIGPIPE (141), and pipefail
# makes that the pipe's answer, so a match reads as none, at random. It lost
# matches in changelog-check.sh (#1605) and changelog.sh (#2200); seven more
# sites could. Grep a here-string instead: `grep -q x <<< "$text"`. The claim
# scripts (issue*.sh) are vendored from chrischaps/Dashboard: a fix goes there.
echo "ci: no pipe into grep -q under pipefail"
quiet_pipes=$(git grep -nE '(^|[^|])\|[[:space:]]*grep[[:space:]]+(-[A-Za-z]*q|--quiet|--silent)' \
    -- $(git grep -l 'pipefail' -- '*.sh' '*.bash' ':!scripts/issue*.sh') \
    | grep -vE '^[^:]+:[0-9]+:[[:space:]]*#' || true)
if [ -n "$quiet_pipes" ]; then
    echo "ci: these pipe into grep -q under pipefail, which loses matches to SIGPIPE; grep a here-string (grep -q x <<< \"\$text\"):" >&2
    echo "$quiet_pipes" >&2
    exit 1
fi

# The tree (#760): a symlink checks out as a text file on Windows without the
# symlink privilege, and the root is for manifests and docs (a render, spec
# or texture there is a stray: specs/ and tests/fixtures/ hold them)
echo "ci: no symlinks, a root of manifests and docs"
links=$(git ls-files -s | awk '$1 == "120000" { print $4 }')
if [ -n "$links" ]; then
    echo "ci: these are symlinks; commit the files, or name the path they point at:" >&2
    echo "$links" >&2
    exit 1
fi
strays=$(git ls-files | grep -v / | grep -vxE '\.git(ignore|attributes)|[A-Z]+\.md|Cargo\.(toml|lock)|(clippy|rustfmt|flint)\.toml' || true)
if [ -n "$strays" ]; then
    echo "ci: these files are at the root, which holds only manifests and docs:" >&2
    echo "$strays" >&2
    exit 1
fi

echo "ci: scripts/examples-check.sh"
bash scripts/examples-check.sh

echo "ci: scripts/size-check.py"
# python3 where it runs (Windows' may be a stub); standard library only
py=python3
"$py" --version >/dev/null 2>&1 || py=python
"$py" scripts/size-check.py

# Every session reads the root CLAUDE.md whole (#992): it went from 18 KB
# after #755 to 35 KB in two weeks with nothing holding it
echo "ci: scripts/claude-md-check.py"
"$py" scripts/claude-md-check.py

# Epic #1548's gate (#1560): the launchers' generated Cargo blocks match the
# package manifests, and no kernel crate's source names a package (a
# `feature = "<package>"` gate, a path through a package's crate, or its
# name as a string; every crate the engine manifest lists since #1591)
echo "ci: scripts/package-sync.py --check"
"$py" scripts/package-sync.py --check
echo "ci: scripts/package-sync.py --self-test"
"$py" scripts/package-sync.py --self-test
echo "ci: scripts/package-names-check.py"
"$py" scripts/package-names-check.py

# Epic #1611's gate (#1624): one dependency rule over the whole crate graph
# (ADR 0138 decision 6), read from `cargo metadata --no-deps` and the
# manifests: a kernel crate depends on no package's crate, a package's crate
# only on the kernel and what its [requires] lists. Before the analyzer's
# build: a planted kernel -> package edge is often a cycle cargo refuses
# with no word of the rule. The self-test plants each kind of edge in a copy
# of the graph
echo "ci: scripts/package-deps-check.py"
"$py" scripts/package-deps-check.py
echo "ci: scripts/package-deps-check.py --self-test"
"$py" scripts/package-deps-check.py --self-test

# A release changes only its package's folder (#2117, ADR 0145 section 13):
# releases, refusals, the workflow's tags, the data form and the book's
# table, in a scratch repository with a bare origin (git and bash, no cargo;
# about 20 s on Windows, where each git process costs ~0.3 s)
echo "ci: scripts/package-releases.py --self-test"
"$py" scripts/package-releases.py --self-test

# A breaking change needs its bump (#2118, ADR 0145 section 3): each
# classification (removed, changed, added), the bump rules, surface.txt's
# round trip and the baseline from tags and the base, with no build. The
# check itself needs a flint: under --full below, and CI's headless job
echo "ci: scripts/package-api-check.py --self-test"
"$py" scripts/package-api-check.py --self-test

# The book is its own repository (#1753), cloned at docs/book; its CI checks
# out Flint main and runs the book's checks. With a clone here they run too,
# so a change the book describes can be checked before its companion PR
have_book=false
[ -f docs/book/src/SUMMARY.md ] && have_book=true

# The book's crate table (#764), from every Cargo.toml: a dependency added
# without `cargo run -p flint-arch-analyzer -- --book` kept CI's crate table
# job red on main from #853 to #969, failing every PR in between
if $have_book; then
    echo "ci: flint-arch-analyzer --check-book"
    cargo run --locked -q -p flint-arch-analyzer -- --check-book
else
    echo "ci: no book at docs/book: its crate table is the book's CI's (git clone https://github.com/chrischaps/flint-book docs/book)"
fi

# docs-check's package owner rule (#1535) on made-up pages: no binary needed,
# so it runs here; the book itself is checked under --full and in CI
echo "ci: scripts/docs-check.py --self-test"
"$py" scripts/docs-check.py --self-test

# perf-compare's merge and its floors on made-up reports (#1408): two sets
# taken in turns get the smaller floor, two sets apart the larger
echo "ci: scripts/perf-compare.py --self-test"
"$py" scripts/perf-compare.py --self-test

# A package's book pages live in its folder (#1563): none with two homes,
# and with the book here, each linked from SUMMARY.md and the book's
# .gitignore list of their copies current
echo "ci: scripts/book-collect.py --check"
"$py" scripts/book-collect.py --check

if [ "${1:-}" = "--full" ]; then
    echo "ci: cargo clippy --all-targets"
    cargo clippy --all-targets --keep-going
    if $have_book; then
        echo "ci: flint script api --check-book"
        cargo run --locked -q -p flint-cli --bin flint -- script api --check-book
        echo "ci: flint env --check-book"
        cargo run --locked -q -p flint-cli --bin flint -- env --check-book
        echo "ci: flint describe --check-book"
        cargo run --locked -q -p flint-cli --bin flint -- describe --check-book
    fi
    echo "ci: scripts/docs-check.py"
    # The flint just built; python3 where it runs (Windows' may be a stub)
    py=python3
    "$py" --version >/dev/null 2>&1 || py=python
    "$py" scripts/docs-check.py
    # The bump check's data half against that flint (a package it lacks is
    # skipped, saying so), then the Rust half, which says it skipped
    # without `cargo semver-checks` (CI's package api (Rust) job runs it)
    echo "ci: scripts/package-api-check.py"
    "$py" scripts/package-api-check.py
    "$py" scripts/package-api-check.py --rust
    echo "ci: scripts/wasm-check.sh"
    bash scripts/wasm-check.sh
    echo "ci: scripts/package-check.sh --build"
    bash scripts/package-check.sh --build
    echo "ci: scripts/package-done-when.py"
    "$py" scripts/package-done-when.py
    echo "ci: scripts/package-toy.py"
    "$py" scripts/package-toy.py
    echo "ci: scripts/package-versions.py"
    "$py" scripts/package-versions.py --flint target/tmp/package-done-when/bootstrap/flint
    echo "ci: scripts/package-kernel-2d.py"
    "$py" scripts/package-kernel-2d.py
fi

echo "ci: ok"
