#!/usr/bin/env bash
# Release a package (ADR 0145 section 13, #2117): set its version in
# packages/<name>/package.toml, on a branch of its own, changing nothing
# outside that folder. The PR is that change; after its merge
# .github/workflows/package-release.yml tags the commit <name>-v<version>.
#
#   bash scripts/package-release.sh <name> <version> [--engine <range>] [--dry-run]
#                                   [--base <ref>] [--no-lock]
#
#   bash scripts/package-release.sh sprite 0.2.0 --dry-run   the diff and the tag's message
#   bash scripts/package-release.sh sprite 0.2.0             write it
#   bash scripts/package-release.sh toy 0.3.0 --engine ">=0.1, <0.3"
#   bash scripts/package-release.sh engine 0.2.0             the kernel: api, every crate's
#                                                            version, Cargo.lock, and each
#                                                            package its new api is outside
#
# It refuses a version that isn't ahead, a tag that exists, a dirty tree, a
# commit on the branch (since its merge base with --base, default
# origin/main) that changes a file outside the folder, an --engine range
# the kernel's api is outside, and a package whose [requires] range wouldn't
# admit the new version, naming the file. It never tags. The work is
# scripts/package-releases.py's `release`; how to release is in
# scripts/CLAUDE.md.
set -euo pipefail

cd "$(dirname "$0")/.."
# python3 where it runs (Windows' may be a stub)
py=python3
"$py" --version >/dev/null 2>&1 || py=python
exec "$py" scripts/package-releases.py release "$@"
