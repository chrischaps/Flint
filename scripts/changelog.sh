#!/usr/bin/env bash
# The changelog for games built on Flint (#765, #788).
#
# An entry starts as a fragment, changelog.d/<issue>-<slug>.md, one file per
# pull request, so two PRs never write the same file. After the merge, the
# `Changelog` workflow assembles the fragments into one file a month,
# changelog/YYYY-MM.md, newest first, and deletes them. CHANGELOG.md stays a
# short page that links the months.
#
#   scripts/changelog.sh new <issue> <slug> [--package <name>]
#                                              write changelog.d/<issue>-<slug>.md to fill in,
#                                              filed under a package (default engine, #1564)
#   scripts/changelog.sh since <YYYY-MM-DD> [--project <flint.toml>] [--package <name>[,...]] [--all]
#                                              every entry dated that day or later, newest
#                                              first, fragments included (also --since <date>),
#                                              of the packages the game carries (#1606);
#                                              --package: only those; --all: every package's
#   scripts/changelog.sh assemble [--dry-run]  move the fragments into their month files
#   scripts/changelog.sh check                 the fragments are well formed
#   scripts/changelog.sh count                 entries in the month files and the fragments
#
# A fragment's date is the day of the commit that brought it onto the current
# branch's first-parent line: on main, the merge; in a game that carries the
# engine as a subtree, the pull that brought it. One not yet committed is
# dated today. An entry is in the changelog once: a fragment whose entry a
# month file already holds word for word (a squash merge brought it back
# after its assembly, #994) is left out of `since` and `count`, and
# `assemble` deletes it without adding it again. Plain bash, git and POSIX
# awk, so a game can run it from engine/scripts/ on any machine that has git.
#
# Every entry belongs to a package, a folder of packages/ (#1564, ADR 0136).
# A fragment names it on the line after its title, `**Package.** living`;
# with no such line it is the kernel's, `engine`. Assembly moves the name
# into the day's heading, `## 2026-11-27 · living`, one heading a day for
# each package that has entries, the kernel's first and unnamed
# (`## 2026-11-27`), so the entry's text and the fragment's file name are
# what they always were and the dedupe above still holds.
#
# `since` reads the game's list itself (#1606): the `flint.toml` nearest the
# folder it is run from, unless that one is an engine checkout's own, else
# the one beside the engine (a subtree's game), or the one `--project`
# names. Its entries are those of the packages that list puts in, as
# `flint check` reads it (ADR 0136): the kernel, every standard package not
# set to `false`, every package listed, and what those require. A
# `flint.toml` with no `[packages]` table has every package, and so does the
# engine's own checkout. Entries written before #1564 stay the kernel's, on
# purpose (#1606): an entry shown to a game without its package costs a
# paragraph, one hidden from a game that needs it costs a broken pull, and
# re-filing an assembled entry would break the word-for-word match above.
set -euo pipefail

caller=$PWD # where it was run from: the game's folder, for `since`
cd "$(dirname "$0")/.."

frag_dir=changelog.d
month_dir=changelog
tab=$(printf '\t')
date_re='^[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]$'
dot=$(printf '\302\267') # the middle dot between a heading's date and package

die() { echo "changelog: $*" >&2; exit 2; }

# The packages there are: the folders of packages/ that hold a package.toml.
# Gathered, then printed in one write: a `grep -q` reading it stops early,
# and a basename writing into its closed pipe said so on stderr.
package_names() {
    local f names=""
    for f in packages/*/package.toml; do
        [ -e "$f" ] && names="$names$(basename "$(dirname "$f")")"$'\n'
    done
    printf '%s' "$names"
}

# Refuses a name that isn't a package, naming the ones there are.
known_package() { # what name
    # A here-string, not a pipe: under pipefail a grep -q that stops at the
    # match leaves printf a SIGPIPE (141), which read as no match at random
    grep -qxF -- "$2" <<< "$(package_names)" && return 0
    die "$1: no package '$2'; the packages are: $(package_names | paste -sd, - | sed 's/,/, /g')"
}

# Every fragment, in name order (README.md explains the folder and isn't one).
fragment_files() {
    local f
    [ -d "$frag_dir" ] || return 0
    for f in "$frag_dir"/*.md; do
        [ -e "$f" ] || continue
        [ "$(basename "$f")" = README.md ] && continue
        printf '%s\n' "$f"
    done
}

# "<unix time> <YYYY-MM-DD>" for a fragment: the first-parent commit that
# added it, or now when it isn't committed (or there is no git).
stamp() {
    local s=""
    # --diff-merges can bring a patch with it; keep only the marked line.
    s=$(git log --first-parent --diff-merges=first-parent --diff-filter=A -1 \
        --format='changelog-stamp %ct %cs' -- "$1" 2>/dev/null | sed -n 's/^changelog-stamp //p' || true)
    [ -n "$s" ] || s="$(date +%s) $(date +%Y-%m-%d)"
    printf '%s\n' "$s"
}

# Fragments, newest first, as "<unix time> <date> <path>" lines.
stamped_fragments() {
    local f
    fragment_files | while IFS= read -r f; do
        printf '%s %s\n' "$(stamp "$f")" "$f"
    done | LC_ALL=C sort -k1,1nr -k3,3
}

# Splits a file into entry records, one line each:
#   <date> TAB <package> TAB <entry order> TAB <line no> TAB <text>
# The package is empty for the kernel's (engine), so it sorts first. An entry
# runs from its "### " line to the next "### " or "## <date>" line, trailing
# blank lines dropped. Its package is its heading's (`## <date> · <name>`),
# or the `**Package.** <name>` line right after its title, which isn't kept
# in its text. With fixed_date set (a fragment), date headings aren't read
# and every entry takes that date. Text between a date heading and its first
# entry would be lost, so it is an error.
records() { # file base [fixed_date]
    awk -v base="$2" -v fixed="${3:-}" -v file="$1" -v dot="$dot" '
        function flush(   i) {
            while (n > 0 && lines[n] ~ /^[ \t]*$/) n--
            for (i = 1; i <= n; i++)
                printf "%s\t%s\t%07d\t%05d\t%s\n", date, pkg, base + e, i, lines[i]
            n = 0
        }
        function kernel(p) { return p == "engine" ? "" : p }
        BEGIN { date = fixed }
        { sub(/\r$/, "") }
        fixed == "" && /^## / && $2 ~ /^[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]$/ &&
            (NF == 2 || (NF == 4 && $3 == dot)) {
            flush(); inentry = 0; date = $2; hpkg = kernel($4); next
        }
        /^### / {
            if (date == "") { printf "changelog: %s:%d: an entry before any date heading\n", file, NR > "/dev/stderr"; bad = 1; exit }
            flush(); e++; inentry = 1; pkg = hpkg
        }
        inentry && n == 1 && /^\*\*Package\.\*\*/ {
            p = $0; sub(/^\*\*Package\.\*\*[ \t]*/, "", p); gsub(/[` \t]/, "", p)
            pkg = kernel(p); next
        }
        inentry { lines[++n] = $0; next }
        date != "" && !/^[ \t]*$/ {
            printf "changelog: %s:%d: text outside an entry: %s\n", file, NR, $0 > "/dev/stderr"; bad = 1; exit
        }
        END { if (!bad) flush(); exit bad }
    ' "$1"
}

# Records, sorted newest first, back to markdown: a "## <date>" heading per
# day and package (the kernel's first, then by name), entries in their
# order, one blank line between.
emit() {
    LC_ALL=C sort -t "$tab" -k1,1r -k2,2 -k3,3n -k4,4n | awk -F '\t' -v dot="$dot" '
        {
            text = $0; sub(/^[^\t]*\t[^\t]*\t[^\t]*\t[^\t]*\t/, "", text)
            if (NR == 1 || $1 != d || $2 != p) {
                if (NR > 1) print ""
                print "## " $1 ($2 == "" ? "" : " " dot " " $2); print ""
                d = $1; p = $2; o = $3
            }
            else if ($3 != o) { print ""; o = $3 }
            print text
        }'
}

# The lines of a month file before its first date heading.
month_header() {
    awk '{ sub(/\r$/, "") } /^## / && $2 ~ /^[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]$/ { exit } { print }' "$1" |
        awk '{ l[NR] = $0 } END { n = NR; while (n > 0 && l[n] ~ /^[ \t]*$/) n--; for (i = 1; i <= n; i++) print l[i] }'
}

month_name() { # YYYY-MM -> "November 2026"
    local names=(January February March April May June July August September October November December)
    local m=$((10#${1#*-}))
    echo "${names[m - 1]} ${1%-*}"
}

new_month_header() { # YYYY-MM
    echo "# Changelog: $(month_name "$1")"
    echo
    echo "What changed this month for games built on Flint, newest first. How to read"
    echo "it and how to add an entry: [CHANGELOG.md](../CHANGELOG.md)."
}

# The records of every month file.
month_records() {
    local f
    [ -d "$month_dir" ] || return 0
    for f in "$month_dir"/[0-9]*.md; do
        [ -e "$f" ] || continue
        records "$f" 1000000
    done
}

# Reads the month files' records (entry order 1000000 and up), then the
# fragments', and prints the fragments' less every entry whose package and
# text, heading to last line, a month file or an earlier fragment already
# holds. That is a
# fragment a merge brought back after it was assembled (#994): a branch
# stacked on a sibling's, or one that merged main before the sibling's
# assembly, adds it again when it is squashed onto main.
unassembled() {
    awk -F '\t' '
        function end_entry() {
            if (key == "") return
            if (!assembled && !(text in seen)) printf "%s", buf
            seen[text] = 1
            key = ""; text = ""; buf = ""
        }
        {
            line = $0; sub(/^[^\t]*\t[^\t]*\t[^\t]*\t[^\t]*\t/, "", line)
            if (($1 FS $3) != key) { end_entry(); key = $1 FS $3; assembled = ($3 + 0 >= 1000000); text = $2 "\n" }
            text = text line "\n"; buf = buf $0 "\n"
        }
        END { end_entry() }'
}

# The fragments' records, from stamped_fragments' lines, less what the month
# files already hold.
fragment_records() { # stamped
    local t d f i=0
    {
        month_records
        while read -r t d f; do
            [ -n "$f" ] || continue
            records "$f" $((i * 100)) "$d"
            i=$((i + 1))
        done <<< "$1"
    } | unassembled
}

# Every record there is: the month files, then the fragments.
all_records() {
    month_records
    fragment_records "$(stamped_fragments)"
}

# --- The game's packages, for `since` (#1606) ---

# An engine checkout: the engine's repository, or the engine/ a game carries.
engine_checkout() { [ -f "$1/crates/flint-core/Cargo.toml" ]; }

# The game's flint.toml: the nearest at or above the folder `since` was run
# from, unless that is an engine checkout's own; else the one beside this
# engine, the game that carries it as engine/. Nothing for the engine's own
# checkout.
game_manifest() {
    local d=$caller up
    while [ ! -f "$d/flint.toml" ]; do
        up=$(dirname "$d")
        [ "$up" != "$d" ] || { d=""; break; }
        d=$up
    done
    if [ -n "$d" ] && ! engine_checkout "$d"; then
        printf '%s\n' "$d/flint.toml"
        return 0
    fi
    up=$(dirname "$PWD")
    if [ -f "$up/flint.toml" ] && ! engine_checkout "$up"; then printf '%s\n' "$up/flint.toml"; fi
    return 0
}

# --project's flint.toml: the file named, or the one in the folder named,
# from where `since` was run.
project_file() { # path
    local p=$1
    case "$p" in /* | [A-Za-z]:*) ;; *) p="$caller/$p" ;; esac
    [ -d "$p" ] && p="$p/flint.toml"
    [ -f "$p" ] || die "since: --project $1: no flint.toml there"
    printf '%s\n' "$p"
}

# A path as the person running `since` would type it.
shown() {
    case "$1" in
        "$caller"/*) printf '%s\n' "${1#"$caller"/}" ;;
        *) printf '%s\n' "$1" ;;
    esac
}

# A flint.toml's [packages] lines, "<name> TAB on|off" (`false` is off,
# anything else asks for the package); status 1 when it has no such table.
listed_packages() { # flint.toml
    awk '
        { sub(/\r$/, "") }
        /^[ \t]*\[/ {
            h = $0; sub(/[ \t]*#.*/, "", h); gsub(/[ \t]/, "", h)
            intable = (h == "[packages]"); if (intable) found = 1; next
        }
        intable && /^[ \t]*"?[a-z0-9-]+"?[ \t]*=/ {
            k = $0; sub(/=.*/, "", k); gsub(/[" \t]/, "", k)
            v = $0; sub(/^[^=]*=[ \t]*/, "", v)
            printf "%s\t%s\n", k, (v ~ /^false/ ? "off" : "on")
        }
        END { exit !found }' "$1"
}

# "<name> TAB <tier> TAB <what it requires, space-separated>" for each
# package of a packages folder, from its package.toml.
manifest_rows() { # dir
    local f
    for f in "$1"/*/package.toml; do
        [ -e "$f" ] || continue
        awk -v name="$(basename "$(dirname "$f")")" '
            { sub(/\r$/, "") }
            /^[ \t]*\[/ { h = $0; sub(/[ \t]*#.*/, "", h); gsub(/[ \t]/, "", h); next }
            h == "[package]" && /^[ \t]*tier[ \t]*=/ {
                t = $0; sub(/^[^=]*=/, "", t); sub(/#.*/, "", t); gsub(/[" \t]/, "", t); tier = t
            }
            h == "[requires]" && /^[ \t]*"?[a-z0-9-]+"?[ \t]*=/ {
                k = $0; sub(/=.*/, "", k); gsub(/[" \t]/, "", k); req = req " " k
            }
            END { printf "%s\t%s\t%s\n", name, tier, req }' "$f"
    done
}

# The engine's packages a game carries, one a line, by name: the kernel,
# every standard package its flint.toml doesn't set to false, every package
# it lists, and what those require, a game's own packages' requirements
# included (flint_core::package::InUse::resolve). A name no package has is
# said and skipped; `flint check` explains it. Status 1 when the file has no
# [packages] table: then every package is in.
carried() { # flint.toml
    local listed root
    listed=$(listed_packages "$1") || return 1
    root=$(dirname "$1")
    {
        manifest_rows packages | sed "s/^/engine$tab/"
        if [ -d "$root/packages" ] && [ ! -e "$root/packages/engine/package.toml" ]; then
            manifest_rows "$root/packages" | sed "s/^/game$tab/"
        fi
        [ -z "$listed" ] || printf '%s\n' "$listed" | sed "s/^/list$tab/"
    } | file="$(shown "$1")" awk -F '\t' '
        BEGIN { file = ENVIRON["file"] } # not -v: it would read a Windows path'"'"'s \ as escapes
        $1 == "engine" { engine[$2] = 1 }
        $1 != "list" { if (!($2 in tier)) { tier[$2] = $3; req[$2] = $4 }; next }
        { want[$2] = $3 }
        END {
            for (p in tier) if (tier[p] == "kernel" || tier[p] == "standard") on[p] = 1
            for (p in want) {
                if (!(p in tier)) {
                    printf "changelog: %s lists %s, which is no package here (flint check says more)\n", file, p > "/dev/stderr"
                    continue
                }
                if (want[p] == "on") on[p] = 1
                else if (tier[p] != "kernel") delete on[p]
            }
            do {
                added = 0
                for (p in on) {
                    n = split(req[p], r, " ")
                    for (i = 1; i <= n; i++)
                        if (!(r[i] in on) && !(r[i] in want && want[r[i]] == "off")) more[r[i]] = 1
                }
                for (p in more) { on[p] = 1; added = 1 }
                split("", more)
            } while (added)
            for (p in on) if (p in engine) print p
        }' | LC_ALL=C sort
}

cmd_since() {
    local since="" pkgs="" p want="" project="" all=0 label="" names out left total
    while [ $# -gt 0 ]; do
        case "$1" in
            --package) [ $# -ge 2 ] || die "since: --package takes a package's name"; pkgs="$pkgs,$2"; shift 2 ;;
            --package=*) pkgs="$pkgs,${1#--package=}"; shift ;;
            --project) [ $# -ge 2 ] || die "since: --project takes a game's flint.toml or its folder"; project=$(project_file "$2"); shift 2 ;;
            --project=*) project=$(project_file "${1#--project=}"); shift ;;
            --all) all=1; shift ;;
            -*) die "since: no option $1 (it takes a date, --project, --package and --all)" ;;
            *) [ -z "$since" ] || die "since: one date, please"; since=$1; shift ;;
        esac
    done
    [[ $since =~ $date_re ]] || die "since: give a date as YYYY-MM-DD (the day of your last engine pull)"
    if [ -n "$pkgs" ] && { [ -n "$project" ] || [ "$all" = 1 ]; }; then
        die "since: --package names the packages itself; leave out --project and --all"
    fi
    [ -z "$project" ] || [ "$all" = 0 ] || die "since: --all is every package's entries; leave out --project"
    # The packages wanted, as ",a,b,", or empty for every one; a record
    # names the kernel's as empty.
    if [ -n "$pkgs" ]; then
        for p in ${pkgs//,/ }; do
            known_package since "$p"
            want="${want:-,}$p,"
        done
        label=" in ${pkgs#,}"
    elif [ "$all" = 0 ]; then
        [ -n "$project" ] || project=$(game_manifest)
        if [ -z "$project" ]; then
            : # the engine's own checkout: every package
        elif names=$(carried "$project"); then
            want=",$(printf '%s\n' "$names" | paste -sd, -),"
            total=$(package_names | wc -l | tr -d ' ')
            left=$(package_names | LC_ALL=C sort | LC_ALL=C comm -23 - <(printf '%s\n' "$names") | paste -sd, - | sed 's/,/, /g')
            echo "changelog: reading $(shown "$project"): it carries $(printf '%s\n' "$names" | wc -l | tr -d ' ') of the $total packages${left:+, all but $left} (--all for every package's entries)" >&2
            label=" in the packages it carries"
        else
            echo "changelog: reading $(shown "$project"): no [packages] table, so it carries every package" >&2
        fi
    fi
    out=$(all_records | awk -F '\t' -v s="$since" -v want="$want" \
        '$1 >= s && (want == "" || index(want, "," ($2 == "" ? "engine" : $2) ","))' | emit)
    if [ -z "$out" ]; then
        echo "changelog: no entries dated $since or later$label" >&2
        return 0
    fi
    printf '%s\n' "$out"
    printf '%s\n' "$out" | awk -v s="$since" -v label="$label" '/^### /{n++} END { printf "changelog: %d entries dated %s or later%s\n", n, s, label > "/dev/stderr" }'
}

cmd_count() {
    all_records | cut -f1,3 | LC_ALL=C sort -u | wc -l | tr -d ' '
}

cmd_check() {
    local f name bad=0 words line place
    while IFS= read -r f; do
        name=$(basename "$f")
        if ! [[ $name =~ ^[0-9]+-[a-z0-9][a-z0-9-]*\.md$ ]]; then
            echo "changelog: $f: name it <issue>-<slug>.md (lower case, digits and dashes)" >&2; bad=1
        fi
        if [ "$(awk 'NF { print; exit }' "$f" | cut -c1-4)" != '### ' ]; then
            echo "changelog: $f: start with the entry's '### <title> (#<issue>)' line" >&2; bad=1
        fi
        if grep -q '^## ' "$f"; then
            echo "changelog: $f: no '## ' lines: the date heading is added when it is assembled" >&2; bad=1
        fi
        # A package line: right after an entry's title, naming a package.
        while IFS="$tab" read -r line place name; do
            if [ "$place" != title ]; then
                echo "changelog: $f:$line: put the '**Package.** <name>' line right after the entry's '### ' line" >&2; bad=1
            elif ! grep -qxF -- "$name" <<<"$(package_names)"; then
                echo "changelog: $f:$line: no package '$name'; the packages are: $(package_names | paste -sd, - | sed 's/,/, /g')" >&2; bad=1
            fi
        done < <(awk '{ sub(/\r$/, "") }
            /^\*\*Package\.\*\*/ { p = $0; sub(/^\*\*Package\.\*\*[ \t]*/, "", p); gsub(/[` \t]/, "", p)
                printf "%d\t%s\t%s\n", NR, (prev ~ /^### /) ? "title" : "elsewhere", p }
            { prev = $0 }' "$f")
        words=$(wc -w < "$f" | tr -d ' ')
        if [ "$words" -gt 250 ]; then
            echo "changelog: $f: $words words; an entry reads best under about 150 (see CHANGELOG.md, \"Adding an entry\")" >&2
        fi
        records "$f" 0 2000-01-01 >/dev/null || bad=1
    done < <(fragment_files)
    [ "$bad" = 0 ] && echo "changelog: fragments well formed"
    return "$bad"
}

# CHANGELOG.md's list of months, newest first, between its "months" markers.
write_index() {
    local f m list="" tmp
    [ -f CHANGELOG.md ] || return 0
    for f in $(ls "$month_dir"/[0-9]*.md 2>/dev/null | LC_ALL=C sort -r); do
        m=$(basename "$f" .md)
        list="$list- [$(month_name "$m")]($month_dir/$m.md)"$'\n'
    done
    tmp=$(mktemp)
    awk -v list="$list" '
        { sub(/\r$/, "") }
        /^<!-- \/months/ { skip = 0 }
        !skip { print }
        /^<!-- months/ { printf "%s", list; skip = 1 }
    ' CHANGELOG.md > "$tmp"
    mv "$tmp" CHANGELOG.md
}

cmd_assemble() {
    local dry=0
    [ "${1:-}" = --dry-run ] && dry=1
    cmd_check >/dev/null || die "assemble: fix the fragments first (scripts/changelog.sh check)"
    local stamped
    stamped=$(stamped_fragments)
    if [ -z "$stamped" ]; then
        echo "changelog: no fragments to assemble"
        return 0
    fi
    local before after month out tmp t d f i fresh
    before=$(cmd_count)
    # Only what isn't in a month file yet: a month with nothing new is left as it is.
    fresh=$(fragment_records "$stamped")
    mkdir -p "$month_dir"
    for month in $(printf '%s\n' "$fresh" | awk -F '\t' 'NF { print substr($1, 1, 7) }' | LC_ALL=C sort -u); do
        out="$month_dir/$month.md"
        tmp=$(mktemp)
        {
            if [ -f "$out" ]; then month_header "$out"; else new_month_header "$month"; fi
            echo
            {
                if [ -f "$out" ]; then records "$out" 1000000; fi
                printf '%s\n' "$fresh" | awk -F '\t' -v m="$month" 'substr($1, 1, 7) == m'
            } | emit
        } > "$tmp"
        if [ "$dry" = 1 ]; then
            echo "would write $out:"
            diff -u "$out" "$tmp" 2>/dev/null || diff -u /dev/null "$tmp" || true
            rm -f "$tmp"
        else
            mv "$tmp" "$out"
            echo "changelog: wrote $out"
        fi
    done
    [ "$dry" = 1 ] && return 0
    write_index
    i=0
    printf '%s\n' "$stamped" | while read -r t d f; do
        rm -f "$f"
        # Fragment i's entries are ordered i * 100 and up.
        if printf '%s\n' "$fresh" | awk -F '\t' -v i="$i" 'NF && int($3 / 100) == i { found = 1 } END { exit !found }'; then
            echo "changelog: assembled $f ($d)"
        else
            echo "changelog: deleted $f: its entry is already in $month_dir/ (a merge brought it back)"
        fi
        i=$((i + 1))
    done
    after=$(cmd_count)
    [ "$before" = "$after" ] || die "assemble: $before entries before, $after after; nothing should be lost"
    echo "changelog: $after entries"
}

cmd_new() {
    local issue="" slug="" pkg=engine
    while [ $# -gt 0 ]; do
        case "$1" in
            --package) [ $# -ge 2 ] || die "new: --package takes a package's name"; pkg=$2; shift 2 ;;
            --package=*) pkg=${1#--package=}; shift ;;
            -*) die "new: no option $1 (it takes an issue, a slug and --package)" ;;
            *) if [ -z "$issue" ]; then issue=$1; elif [ -z "$slug" ]; then slug=$1; else die "new: one issue and one slug"; fi; shift ;;
        esac
    done
    [[ $issue =~ ^[0-9]+$ && $slug =~ ^[a-z0-9][a-z0-9-]*$ ]] ||
        die "new: give an issue number and a slug: scripts/changelog.sh new 788 changelog-by-month [--package living]"
    known_package new "$pkg"
    local f="$frag_dir/$issue-$slug.md"
    [ -e "$f" ] && die "new: $f exists"
    mkdir -p "$frag_dir"
    {
        echo "### <what a game author sees, naming the key, function or flag> (#$issue)"
        echo "**Package.** $pkg"
        echo "**What changed.** <what is different, and what happens to old files and scripts>"
        echo "**What to do.** <the step to take, or \"Nothing.\">"
    } > "$f"
    echo "$f"
}

case "${1:-}" in
    new) shift; cmd_new "$@" ;;
    since | --since) shift; cmd_since "$@" ;;
    assemble) shift; cmd_assemble "$@" ;;
    check) cmd_check ;;
    count) cmd_count ;;
    *)
        sed -n '2,/^set -euo/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'
        [ -z "${1:-}" ] || exit 2
        ;;
esac
