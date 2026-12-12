#!/usr/bin/env bash
# The book's perf method as one command (#1093): run the player N times on a
# scene, vsync off, and keep the least noisy run's --perf-report, with every
# run's numbers beside it so scripts/perf-compare.py can measure the
# run-to-run noise.
#
#   bash scripts/perf-run.sh <scene> [--runs 5] [--exit-after 12]
#       [--input-script FILE] [--player EXE] [--out perf.json] [--warmup N]
#       [--against BASE_EXE [--out-base perf-base.json]] [-- <player flags>]
#
#   bash scripts/perf-run.sh levels/tavern.scene.toml --player new/flint-player.exe \
#       --against base/flint-player.exe --out new.json --out-base base.json
#   python scripts/perf-compare.py base.json new.json
#
# --against BASE_EXE (#1408) takes the base and the change in turns, in one
# session: --warmup runs of the base kept by nobody (default 1), then --runs
# pairs, each swapping who goes first (B N, N B, B N, ...), and writes two
# merged reports, --out (the --player's) and --out-base (default the --out
# name with `-base`). Each names the session, and perf-compare.py reads
# the two as pairs. Without --against, one set: run it again after the
# change and compare the two.
#
# Why: two sets taken minutes apart drift apart. #1093 read one binary 5.1%
# apart that way, so the compare's floor had to be 5%; taken in turns, the
# drift falls on both alike. Measured for #1408 (RTX 5070 laptop, Core
# Ultra 9 275HX, Vulkan, release, `ascii_entities` at 1280x720), nine A/A
# sessions of one binary against a copy of itself, on a machine other
# sessions were building on:
#
#   - each set's least read the copies up to 22% apart (+3.7, +1.6, -18.7,
#     -14.0, +21.8, -13.1, +13.7, +7.2, +5.1% for frame p50); the pairs'
#     median read at most 6.9% (+1.9, +1.6, -0.4, -4.8, -1.4, -1.1, +6.9,
#     +2.0, +5.0%), under 2% in five of the nine;
#   - no metric of 106 was past the compare's floor in any session. Two sets
#     of five taken apart, the old way, put 12 past it (GPU passes 10 to 20%
#     "slower");
#   - the floor that held was that machine's own: each set's runs spread 7
#     to 28% there, so a change under about 7% isn't seen on it either way;
#   - the laptop's GPU slows as it warms (p50 1.1 ms at a session's start,
#     2.2 by its end): with the base always first, the pairs' median read
#     +1.9% and +1.6%; swapping who goes first cancels that, and the first
#     pair, on a machine that had idled cool, was each session's outlier
#     (-25.7, +33.4, -13.1%), which the warm-up run is for.
#
# The same, quiet (#2010): that laptop on its Best performance mode, on
# mains, no build running (each session started after a minute with no
# rustc, cargo or link, and was sampled every 5 s for one: three of seven
# were touched and set aside), GPU 54 to 67 C. Frame p50 about 2.25 ms,
# GPU frame about 2.2 ms. Four A/A sessions in turns, one binary against a
# copy of itself:
#
#   - each set's least read the copies -3.4, -1.8, +0.8, +1.1% apart for
#     frame p50, and the pairs' median -1.8, -1.4, +0.2, +0.6%;
#   - no metric of 114 past the floor in any of them. Three pairs of quiet
#     sets taken minutes apart put 6, 5 and 2 past it (GPU passes, worst
#     frames, the HUD phase);
#   - but the floor that held for frame p50 was 4.9, 5.3, 5.6 and 8.6%, and
#     for GPU frame p50 3.0 to 12.4%, from each set's own runs, which spread
#     5 to 11% with nothing else running. That laptop's floor is its
#     run-to-run spread, quiet or not: the 2% default is never the one that
#     holds there, and a change under about 5% isn't seen on it. #1093's
#     runs agreeing to 0.04 ms were an RTX 4070 laptop's CPU-bound frame
#     (1.25 ms); this one's is the GPU's. Nor does a quiet GPU only ever
#     add time: one session's sets read GPU frame p50 -9.9% apart by their
#     least, from one run (1.98 ms) 9 to 14% under its set's others, while
#     its pairs' median read +1.9%;
#   - 30 s runs (--exit-after 30) didn't narrow it: one quiet session's runs
#     spread 9 and 15%, and its worst frames read 10 metrics past the floor.
#
# Each run is a fresh process (`FLINT_VSYNC=0`, `--exit-after`, `--no-activate`,
# `--quiet`, sound muted), so a run's warm caches don't flatter the next. The
# report kept is the run with the least frame p50: on a machine shared with
# other builds, noise only ever adds time. The player is the release build
# (`cargo build --release -p flint-player`) unless --player names another;
# a debug build's numbers compare only with a debug build's, and the reports
# say which they are.
set -euo pipefail

usage() {
    # The comment block at the top, up to the first line of code
    sed -n '2,/^[^#]/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//' >&2
    exit 2
}

here="$(cd "$(dirname "$0")" && pwd)"
scene=""
runs=5
exit_after=12
input_script=""
player=""
against=""
warmup=""
out="perf.json"
out_base=""
extra=()
while [ $# -gt 0 ]; do
    case "$1" in
        --runs) runs="$2"; shift 2 ;;
        --exit-after) exit_after="$2"; shift 2 ;;
        --input-script) input_script="$2"; shift 2 ;;
        --player) player="$2"; shift 2 ;;
        --against) against="$2"; shift 2 ;;
        --warmup) warmup="$2"; shift 2 ;;
        --out) out="$2"; shift 2 ;;
        --out-base) out_base="$2"; shift 2 ;;
        -h|--help) usage ;;
        --) shift; extra=("$@"); break ;;
        -*) echo "perf-run: unknown flag $1" >&2; usage ;;
        *)
            if [ -n "$scene" ]; then echo "perf-run: one scene only ($scene, $1)" >&2; exit 2; fi
            scene="$1"; shift ;;
    esac
done
[ -n "$scene" ] || usage
case "$runs" in ''|*[!0-9]*|0) echo "perf-run: --runs takes a count of 1 or more" >&2; exit 2 ;; esac
if [ -n "$against" ]; then
    [ -x "$against" ] || { echo "perf-run: --against $against is not a program" >&2; exit 2; }
    [ -n "$out_base" ] || out_base="${out%.json}-base.json"
    [ "$out_base" != "$out" ] || { echo "perf-run: --out and --out-base are both $out" >&2; exit 2; }
elif [ -n "$out_base" ]; then
    echo "perf-run: --out-base names the base's report, which only --against writes" >&2; exit 2
fi
# A session starts on a machine that idled cool, and a cool laptop GPU is
# fast: one run first, kept by nobody (#1408)
if [ -z "$warmup" ]; then
    if [ -n "$against" ]; then warmup=1; else warmup=0; fi
fi
case "$warmup" in ''|*[!0-9]*) echo "perf-run: --warmup takes a count of 0 or more" >&2; exit 2 ;; esac

if [ -z "$player" ]; then
    root="$(cd "$here/.." && pwd)"
    for candidate in "$root/target/release/flint-player.exe" "$root/target/release/flint-player"; do
        if [ -x "$candidate" ]; then player="$candidate"; break; fi
    done
    if [ -z "$player" ]; then
        echo "perf-run: no release player; build one (cargo build --release -p flint-player) or pass --player EXE" >&2
        exit 2
    fi
fi
# One that runs: on Windows `python3` can be the Store's stub, which only
# prints how to install Python
python=""
for candidate in python3 python py; do
    if command -v "$candidate" > /dev/null 2>&1 && "$candidate" -c 'import sys' > /dev/null 2>&1; then
        python="$candidate"
        break
    fi
done
[ -n "$python" ] || { echo "perf-run: needs Python 3 for the merge" >&2; exit 2; }

dir="$(mktemp -d "${TMPDIR:-/tmp}/flint-perf-run.XXXXXX")"
trap 'rm -rf "$dir"' EXIT
script_flags=()
if [ -n "$input_script" ]; then script_flags=(--input-script "$input_script"); fi

# One run of one player: writes $dir/<tag>.json, or stops the session
run_one() {
    local exe="$1" tag="$2" what="$3"
    local report="$dir/$tag.json"
    echo "perf-run: $what: $scene for ${exit_after} s" >&2
    if ! FLINT_VSYNC=0 "$exe" "$scene" --exit-after "$exit_after" --perf-report "$report" \
        --no-activate --quiet --mute \
        "${script_flags[@]}" "${extra[@]}" > "$dir/$tag.log" 2>&1; then
        echo "perf-run: $what failed; its log:" >&2
        tail -n 20 "$dir/$tag.log" >&2
        exit 1
    fi
    [ -f "$report" ] || { echo "perf-run: $what wrote no report" >&2; tail -n 20 "$dir/$tag.log" >&2; exit 1; }
}

for i in $(seq 1 "$warmup"); do
    run_one "${against:-$player}" "warmup-$i" "warm-up $i of $warmup (not kept)"
done

if [ -z "$against" ]; then
    reports=()
    for i in $(seq 1 "$runs"); do
        run_one "$player" "run-$i" "run $i of $runs"
        reports+=("$dir/run-$i.json")
    done
    "$python" "$here/perf-compare.py" --merge-runs "$out" "${reports[@]}"
    exit 0
fi

# Base and new in turns (#1408), so whatever the machine drifts by over the
# session, both sets ride it. Each pair swaps who goes first (B N, N B,
# B N, ...): with the base always first, a session that warms up as it goes
# read one binary +1.6% and +1.9% against itself, pair by pair
session="$(date +%Y%m%dT%H%M%S)-$$"
base_reports=()
new_reports=()
for i in $(seq 1 "$runs"); do
    if [ $((i % 2)) -eq 1 ]; then order="base new"; else order="new base"; fi
    for side in $order; do
        if [ "$side" = base ]; then exe="$against"; else exe="$player"; fi
        run_one "$exe" "$side-$i" "pair $i of $runs, $side"
    done
    base_reports+=("$dir/base-$i.json")
    new_reports+=("$dir/new-$i.json")
done
"$python" "$here/perf-compare.py" --merge-runs "$out_base" "${base_reports[@]}" \
    --session "$session" --role base --pair-with "$out"
"$python" "$here/perf-compare.py" --merge-runs "$out" "${new_reports[@]}" \
    --session "$session" --role new --pair-with "$out_base"
echo "perf-run: compare them with: python scripts/perf-compare.py $out_base $out" >&2
