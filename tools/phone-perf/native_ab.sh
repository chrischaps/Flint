#!/usr/bin/env bash
# The native player on the phone, A/B (#1358): wgpu's driver pipeline cache,
# LoadOp::DontCare and transient MSAA, each against the build without it.
#
#   tools/phone-perf/native_ab.sh <out-dir> [package] [rounds] [seconds]
#
# Install a debug APK of the game first (scripts/android-build.sh <game>;
# run-as needs a debuggable build). Each run pushes a dev_profile.toml
# (crates/flint-android/src/lib.rs, DevProfile) with `perf = true` and the
# variant's [env], starts the app, waits, stops it and pulls files/perf.log:
#
#   cache: two launches a variant after the cache folder is emptied, so the
#          second is the one #1358 asks about: `on` builds from what the
#          first launch saved, `off` (FLINT_DRIVER_CACHE=0) from nothing.
#          The line is `[perf] pipeline builds: N ms, driver cache on|off`.
#   post:  `base`, `dontcare`, `transient`, `both` at --msaa 4 and vsync off,
#          each round in that order, so heat is a trend across rounds and
#          not a step between variants. Its lines are the 10 s windows.
#
# Takes the shared phone's lock (C:/Users/chris/dev/.pixel-lock) and gives it
# back on exit; it refuses to run while another session holds it.
# A game's own scene: SCENE=scenes/x.scene.toml (the dev profile's `scene`).
# Then: python -I tools/phone-perf/native_ab_summary.py <out-dir>

set -euo pipefail

OUT="${1:?usage: native_ab.sh <out-dir> [package] [rounds] [seconds]}"
PKG="${2:-com.flint.game}"
ROUNDS="${3:-3}"
SECS="${4:-35}"
LOCK="${PIXEL_LOCK:-C:/Users/chris/dev/.pixel-lock}"
ACTIVITY="com.flint.game.FlintActivity"

if ! mkdir "$LOCK" 2>/dev/null; then
    echo "[error] the phone is in use: $LOCK exists (another session's run)" >&2
    exit 2
fi
trap 'rmdir "$LOCK" 2>/dev/null || true' EXIT
mkdir -p "$OUT"

adb get-state >/dev/null || { echo "[error] no device: adb devices lists none" >&2; exit 1; }
if ! adb shell run-as "$PKG" true 2>/dev/null; then
    echo "[error] run-as $PKG failed: install a debug build of the game" >&2
    exit 1
fi

# The variant's dev profile, as TOML on stdin to files/dev_profile.toml
push_profile() {
    local msaa="$1"; shift
    {
        [[ -n "${SCENE:-}" ]] && echo "scene = \"$SCENE\""
        echo "perf = true"
        echo "msaa = $msaa"
        echo "[env]"
        echo "FLINT_VSYNC = \"0\""
        for kv in "$@"; do echo "$kv"; done
    } | adb shell run-as "$PKG" sh -c "'cat > files/dev_profile.toml'"
}

# One launch: start, wait, stop, pull its perf.log to $1
play() {
    local log="$1"
    adb shell am force-stop "$PKG"
    adb shell am start -W -n "$PKG/$ACTIVITY" >/dev/null
    sleep "$SECS"
    local thermal
    thermal=$(adb shell dumpsys thermalservice 2>/dev/null | grep -m1 "Thermal Status" | tr -d '\r' || true)
    adb shell am force-stop "$PKG"
    adb shell run-as "$PKG" cat files/perf.log > "$log" 2>/dev/null || : > "$log"
    echo "# $thermal" >> "$log"
    echo "  $(basename "$log"): $(grep -c 'flint perf\|\[perf\]' "$log" || true) lines, $thermal"
}

echo "=== pipeline cache: second launch, with and without ==="
for r in $(seq 1 "$ROUNDS"); do
    for variant in on off; do
        adb shell run-as "$PKG" rm -rf files/driver-cache
        if [[ $variant == on ]]; then
            push_profile 1
        else
            push_profile 1 'FLINT_DRIVER_CACHE = "0"'
        fi
        play "$OUT/cache-$variant-r$r-launch1.log"
        play "$OUT/cache-$variant-r$r-launch2.log"
    done
done

echo "=== post chain: DontCare loads and transient MSAA, at 4x ==="
for r in $(seq 1 "$ROUNDS"); do
    for variant in base dontcare transient both; do
        case $variant in
            base) push_profile 4 ;;
            dontcare) push_profile 4 'FLINT_DONT_CARE_LOADS = "1"' ;;
            transient) push_profile 4 'FLINT_TRANSIENT_MSAA = "1"' ;;
            both) push_profile 4 'FLINT_DONT_CARE_LOADS = "1"' 'FLINT_TRANSIENT_MSAA = "1"' ;;
        esac
        play "$OUT/post-$variant-r$r.log"
    done
done

adb shell run-as "$PKG" rm -f files/dev_profile.toml
echo "done: $OUT"
