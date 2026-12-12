#!/usr/bin/env python3
"""Compare two Flint perf reports (#1093).

    python scripts/perf-compare.py base.json new.json
    python scripts/perf-compare.py base.json new.json --metric frame.p50_ms --tolerance 3%
    python scripts/perf-compare.py base.json new.json --control gpu.passes.Shadows.p50_ms
    python scripts/perf-compare.py --merge-runs out.json run1.json run2.json ...

It reads `flint-player --perf-report` files and `flint render --gpu-time-json`
files, which name their GPU passes alike (`label`, `p50_ms`, `p90_ms`,
`max_ms`, `mean_ms`, `frames`), and prints a table of every metric both
have: base, new, the change, and whether that change is past the noise.

**The noise floor** is the larger of:

- `--noise` (default 5%, or 2% for two sets of one session, below): what
  one binary moves by between two sets of runs. Measured for #1093 (RTX
  4070 laptop, Vulkan, release, the frozen `ascii_entities` scene at
  1280x720, vsync off): two sets of five of the same binary read frame p50
  1.254 and 1.318 ms, 5.1% apart, while each set's quieter runs agreed to
  0.04 ms. A set drifts more than a run;
- `0.01 ms` of a time or one hitch of a count, below which nothing is said;
- the run-to-run range of each metric over the quieter half of the runs,
  when a report carries them (`scripts/perf-run.sh` merges five into one
  with `--merge-runs`). A run another build disturbed reads high, and is
  named in a warning rather than allowed to swamp the floor;
- the change of `--control METRIC`, a metric the change can't have touched
  (a GPU pass it doesn't draw): what the machine moved by between the runs.

A change below it is said `within noise`, never as a delta to trust.

**Two sets of one session** (#1408): `scripts/perf-run.sh --against BASE`
takes base and new in turns, each pair swapping who goes first, and tags
both merged reports with one session id. Compared with each other, they
share the machine's drift, so `--noise` defaults to 2% (given three quiet
pairs; two can agree by chance), and run i of each set is a pair, an A/B
of its own minute:

- **the pairs' spread**: half of what the pairs' changes disagree by is a
  floor of its own;
- **the pairs' median**: a change past the floor counts only if the median
  of the pairs' changes is past it too, the same way. Each set's least can
  come from a different minute: a busy session read one binary -18.7%
  against itself set to set, and its pairs -0.4%, +2.4% and -26.4%.

Each gated metric's pairs are printed in session order. Measured for
#1408 (`scripts/perf-run.sh`'s header has the numbers), nine A/A sessions
of one binary on a busy laptop: each set's least read it up to 22% apart,
the pairs' median at most 6.9% and under 2% in five, and no metric of 106
was past the floor in any session, against 12 for two sets taken apart.
Quiet (#2010: no build running, Best performance), four sessions read it
within 3.4% set to set and 1.8% by the pairs' median, none past the floor,
against 2 to 6 for quiet sets taken apart; but that laptop's runs spread 5
to 11% even then, so its floor for frame p50 held at 4.9 to 8.6%. The 2%
is a floor's least, not a promise: a machine's run-to-run range rules.

**GPU memory** (`gpu_memory.*_mb`, #1429: the `[perf] GPU memory at exit`
figures) is no timing: the same scene at the same size holds the same
bytes, so `--noise` and `--control` don't apply to it. Its floor is
`0.1 MB`, the line's own grain, or the runs' range where a merged report
has one, and a change past it is listed as `grew` or `shrank`: a render
target or a cache that grew shows here though no frame got slower. The
book's profiling guide measured identical binaries 8% apart on a shared
machine; one run each is weak evidence, and the script says so. Taking
base and new in turns (`perf-run.sh --against`, above) and a `--control`
are what make a smaller change believable. A worst frame (`max_ms`) is one frame: it is
listed with `--all`, never on its own as a finding.

**Throughput** (#1414): a report's `throughput` is the run's mean frame
(`throughput.mean_ms`) and the mean without its hitch frames
(`throughput.steady_ms`), with the perf line's GPU-bound guess (#1318) made
over the run. When a report reads GPU-bound its means are the GPU's time a
frame, and are compared as `gpu.throughput.mean_ms` / `steady_ms` too, only
when both reports read GPU-bound: so a scripted A/B on an adapter whose
timestamps read zero (the Pixel's Mali, #568) still has a GPU number. A pair
where only one read GPU-bound is warned of, since its frames were held by
different things. Each header names the guess.

**Refusals** (exit 2): reports whose adapter, backend, resolution, build
profile or pass knobs differ, or of two kinds (a player report and a
`--gpu-time` file), unless `--force`. A debug and a release frame time
compare with nothing, and a run with `--repeat-pass SSAO:4` is not the
game's frame (#1429): its `pass_knobs` names what it did, and each
report's header line says so.

**The gate** (exit 1): each `--metric` (default `frame.p50_ms`, or
`gpu.frame.p50_ms` for `--gpu-time` files) that is worse by more than
`--tolerance` (default 10%) and by more than the noise floor. Lower is better
for every metric but `fps`.

Not a CI gate: CI has only WARP, and wall-clock numbers there are noise.
It is a tool for one machine. Standard library only.
"""

from __future__ import annotations

import argparse
import json
import sys

PLAYER = "flint-perf-report"
GPU_TIME = "flint-gpu-time"
# The report versions this script reads
VERSIONS = {PLAYER: 1, GPU_TIME: 1}
SPREAD_KEYS = ("p50_ms", "p90_ms", "p99_ms", "max_ms", "mean_ms", "min_ms")


def fail(message: str, code: int = 2) -> None:
    print(f"perf-compare: {message}", file=sys.stderr)
    sys.exit(code)


def load(path: str) -> dict:
    try:
        with open(path, encoding="utf-8") as f:
            doc = json.load(f)
    except OSError as e:
        fail(f"{path}: {e.strerror}")
    except json.JSONDecodeError as e:
        fail(f"{path}: not JSON ({e})")
    kind = kind_of(doc)
    if kind is None:
        fail(f"{path}: neither a --perf-report nor a --gpu-time-json file")
    version = doc.get("version", 1)
    if version > VERSIONS[kind]:
        fail(f"{path}: {kind} version {version}; this script reads up to {VERSIONS[kind]}")
    return doc


def kind_of(doc: dict) -> str | None:
    fmt = doc.get("format")
    if fmt in VERSIONS:
        return fmt
    # A --gpu-time-json file from before #1093 had no `format`
    if fmt is None and "passes" in doc and "adapter" in doc:
        return GPU_TIME
    return None


def spread(prefix: str, s: dict | None, out: dict) -> None:
    if not isinstance(s, dict):
        return
    # Not `lumps`: frames over 1.5x each run's own median, which moves with
    # the median, so two runs' counts don't compare
    for key in SPREAD_KEYS:
        if isinstance(s.get(key), (int, float)):
            out[f"{prefix}.{key}"] = float(s[key])


def gpu_passes(gpu: dict, out: dict) -> None:
    spread("gpu.frame", gpu.get("frame"), out)
    for p in gpu.get("passes") or []:
        spread(f"gpu.passes.{p.get('label')}", p, out)


def metrics(doc: dict) -> dict[str, float]:
    """Every number worth comparing, by a dotted name both kinds share."""
    out: dict[str, float] = {}
    if kind_of(doc) == GPU_TIME:
        gpu_passes(doc, out)
        return out
    run = doc.get("run") or {}
    for key in ("mean_ms", "fps"):
        if isinstance(run.get(key), (int, float)):
            out[f"run.{key}"] = float(run[key])
    spread("frame", doc.get("frame"), out)
    spread("dt", doc.get("dt"), out)
    for key, v in (doc.get("draws") or {}).items():
        out[f"draws.{key}"] = float(v)
    cpu = doc.get("cpu") or {}
    if isinstance(cpu.get("work_ms"), (int, float)):
        out["cpu.work_ms"] = float(cpu["work_ms"])
    for group in ("phases", "scripts"):
        for row in cpu.get(group) or []:
            for key in ("mean_ms", "max_ms"):
                out[f"cpu.{group}.{row['name']}.{key}"] = float(row[key])
    gpu = doc.get("gpu")
    if isinstance(gpu, dict):
        if gpu.get("timed_frames"):
            out["gpu.mean_ms"] = float(gpu["mean_ms"])
        gpu_passes(gpu, out)
    # The run's throughput (#1414), and as the GPU's time a frame when the
    # run read GPU-bound: a pair has a gpu.throughput row only if both did
    t = doc.get("throughput")
    if isinstance(t, dict):
        bound = isinstance(t.get("gpu_bound"), dict)
        for key in ("mean_ms", "steady_ms"):
            if isinstance(t.get(key), (int, float)):
                out[f"throughput.{key}"] = float(t[key])
                if bound:
                    out[f"gpu.throughput.{key}"] = float(t[key])
    hitches = doc.get("hitches") or {}
    for key in ("after_start", "per_minute", "startup"):
        if isinstance(hitches.get(key), (int, float)):
            out[f"hitches.{key}"] = float(hitches[key])
    # The GPU memory at the exit (#1429); a device total is null on the web
    for key, v in (doc.get("gpu_memory") or {}).items():
        if isinstance(v, (int, float)):
            out[f"gpu_memory.{key}"] = float(v)
    return out


def knobs(doc: dict) -> str:
    """What `--skip-pass` / `--repeat-pass` did to the frame (#1429), or
    `none`: a report written before #1429, or of a run with no knobs, has
    no `pass_knobs`."""
    return doc.get("pass_knobs") or "none"


def machine(doc: dict) -> dict:
    """What has to match for two reports to be compared."""
    if kind_of(doc) == GPU_TIME:
        a = doc.get("adapter") or {}
        return {
            "adapter": a.get("name"),
            "backend": a.get("backend"),
            "resolution": f"{doc.get('width')}x{doc.get('height')}",
            "build profile": doc.get("build_profile"),
            "pass knobs": knobs(doc),
        }
    m = doc.get("machine") or {}
    return {
        "adapter": m.get("adapter"),
        "backend": m.get("backend"),
        "resolution": f"{m.get('width')}x{m.get('height')}",
        "build profile": m.get("build_profile"),
        "pass knobs": knobs(doc),
    }


def describe(path: str, doc: dict) -> str:
    m = machine(doc)
    commit = (doc.get("machine") or {}).get("engine_commit") or doc.get("engine_commit")
    at = f" at {commit[:10]}" if commit else ""
    who = doc.get("written_by") or "flint render --gpu-time"
    extra = ""
    if kind_of(doc) == PLAYER:
        mode = (doc.get("machine") or {}).get("present_mode")
        if mode:
            extra = f", present {mode}"
    guess = gpu_bound(doc)
    if guess:
        extra += f", GPU-bound (guess: {guess})"
    runs = doc.get("runs")
    if runs:
        extra += f", least of {runs['count']} runs"
        s = runs.get("session")
        if isinstance(s, dict) and s.get("id"):
            extra += f" (the {s.get('role')} set of session {s['id']})"
    # A knobbed run is not the game's frame: said where its numbers are named
    if doc.get("pass_knobs"):
        extra += f", pass knobs: {doc['pass_knobs']}"
    return (
        f"{path}: {who} {m['build profile'] or '?'}{at}, {m['adapter'] or '?'} "
        f"({m['backend'] or '?'}), {m['resolution']}{extra}"
    )


def gpu_bound(doc: dict) -> str | None:
    """The run's GPU-bound guess in the perf line's words (#1414), or None:
    a report from before #1414, or of a paced, CPU-bound, refresh-held or
    OS-held run."""
    g = (doc.get("throughput") or {}).get("gpu_bound")
    if isinstance(g, dict):
        return g.get("guess") or "yes"
    return None


def lower_is_better(name: str) -> bool:
    return not name.endswith(".fps")


def percent(text: str) -> float:
    text = text.strip()
    value = float(text[:-1]) / 100.0 if text.endswith("%") else float(text)
    if value < 0:
        raise argparse.ArgumentTypeError("must be 0 or more")
    return value


def pick_metric(doc: dict) -> str | None:
    """The metric a merged report's runs were picked by (`least <metric>`)."""
    rule = (doc.get("runs") or {}).get("rule", "")
    return rule.removeprefix("least ") or None


def all_run_values(doc: dict, name: str) -> list[float | None]:
    runs = doc.get("runs") or {}
    return list((runs.get("metrics") or {}).get(name) or [])


def quiet_runs(doc: dict) -> list[int]:
    """The runs (0-based) that weren't disturbed: those whose pick metric
    read under DISTURBED times the least. A disturbed run is dropped from
    every metric, since the build that slowed it moved its waits and
    passes too."""
    by = all_run_values(doc, pick_metric(doc) or "")
    if not by:
        return []
    least = min(v for v in by if v is not None)
    return [i for i, v in enumerate(by) if v is not None and v < least * DISTURBED]


def run_values(doc: dict, name: str) -> list[float]:
    values = all_run_values(doc, name)
    quiet = quiet_runs(doc)
    return [values[i] for i in quiet if i < len(values) and values[i] is not None]


def run_range(doc: dict, name: str) -> float | None:
    """How far a metric moved between the quieter half of the runs a merged
    report was picked from (at least two), or None for a single run. Noise
    on a shared machine only adds time (takes away fps), so a run another
    build disturbed reads worse: the whole range would make every change
    look like noise (one disturbed run in five read 38 ms against 1.4)."""
    values = sorted(run_values(doc, name), reverse=not lower_is_better(name))
    if len(values) < 2:
        return None
    quiet = max(2, (len(values) + 1) // 2)
    return abs(values[quiet - 1] - values[0])


def best_of_runs(doc: dict, found: dict[str, float]) -> dict[str, float]:
    """Each metric as the least of the runs (the most, for fps): the book's
    least of N, metric by metric, since the run with the least frame p50
    needn't be the one with the least of every pass. A single run's own."""
    out = dict(found)
    for name in found:
        values = run_values(doc, name)
        if values:
            out[name] = min(values) if lower_is_better(name) else max(values)
    return out


# The least change worth a word: 10 us of a time (a timestamp's grain on
# most GPUs is far finer, a CPU phase's mark about 0.1 us, but runs move
# by more), and one of a count
FLOOR_MS = 0.01
FLOOR_COUNT = 1.0


def is_count(name: str) -> bool:
    return name.startswith("hitches.") and not name.endswith("per_minute")


# The least change of GPU memory worth a word: the exit line's grain
FLOOR_MB = 0.1


def is_memory(name: str) -> bool:
    return name.startswith("gpu_memory.")


# A run whose gated metric reads this many times the least was disturbed
DISTURBED = 1.5


# The --noise default: what one binary moves by between two sets of runs
# taken apart (#1093), and between two sets taken in turns in one
# `perf-run.sh --against` session (#1408), where the drift is shared. Quiet
# A/A sessions (#2010) kept the pairs' median within 1.8%, so 2% stays; the
# runs' own range was the larger floor in every one
SET_NOISE = 0.05
INTERLEAVED_NOISE = 0.02
# ...given this many quiet pairs: two 3 s pairs on a busy machine read one
# binary -6.6% and -4.9% against itself, agreeing by chance
MIN_PAIRS = 3


def session(doc: dict) -> dict | None:
    """The `perf-run.sh --against` session a merged report's runs were
    taken in (`id`, `role`), or None."""
    s = (doc.get("runs") or {}).get("session")
    return s if isinstance(s, dict) and s.get("id") else None


def interleaved(base: dict, new: dict) -> dict | None:
    """The session both reports were taken in, in turns, or None."""
    a, b = session(base), session(new)
    if a and b and a["id"] == b["id"] and a.get("role") != b.get("role"):
        return a
    return None


def pair_changes(base: dict, new: dict, name: str) -> list[float]:
    """Each pair's own change of a metric, new over base less one, in the
    session's order: run i of each set were taken one after the other, so
    a pair shares the machine's state of that minute. A pair with a
    disturbed run in it is left out."""
    a, b = all_run_values(base, name), all_run_values(new, name)
    quiet = set(quiet_runs(base)) & set(quiet_runs(new))
    return [
        b[i] / a[i] - 1.0
        for i in range(min(len(a), len(b)))
        if i in quiet and a[i] and b[i] is not None
    ]


def median(values: list[float]) -> float:
    s = sorted(values)
    mid = len(s) // 2
    return s[mid] if len(s) % 2 else (s[mid - 1] + s[mid]) / 2


def disturbed_runs(doc: dict) -> list[int]:
    """The runs (1-based) left out as disturbed."""
    count = len(all_run_values(doc, pick_metric(doc) or ""))
    quiet = set(quiet_runs(doc))
    return [i + 1 for i in range(count) if i not in quiet]


def compare(args: argparse.Namespace) -> int:
    base, new = load(args.base), load(args.new)
    if kind_of(base) != kind_of(new) and not args.force:
        fail(
            f"{args.base} is a {kind_of(base)} file and {args.new} a {kind_of(new)}: "
            "a player run and a headless --gpu-time measure different frames (--force to compare anyway)"
        )
    mb, mn = machine(base), machine(new)
    differ = [k for k in mb if mb[k] != mn[k]]
    if differ and not args.force:
        lines = [f"  {k}: {mb[k]} against {mn[k]}" for k in differ]
        fail(
            "these reports ran on different setups, so their numbers don't compare:\n"
            + "\n".join(lines)
            + "\n(--force to compare anyway)"
        )
    turns = interleaved(base, new)
    quiet_pairs = len(set(quiet_runs(base)) & set(quiet_runs(new))) if turns else 0
    noise_given = args.noise is not None
    if not noise_given:
        args.noise = INTERLEAVED_NOISE if turns and quiet_pairs >= MIN_PAIRS else SET_NOISE
    a, b = best_of_runs(base, metrics(base)), best_of_runs(new, metrics(new))
    names =[n for n in a if n in b and (a[n] != 0 or b[n] != 0)]

    gated = args.metric or [
        n for n in ("frame.p50_ms", "gpu.frame.p50_ms") if n in a and n in b
    ][:1]
    for g in gated:
        if g not in a or g not in b:
            fail(f"--metric {g}: not in both reports (they have e.g. {', '.join(names[:6])})")

    control_rel = None
    if args.control:
        c = args.control
        if c not in a or c not in b:
            fail(f"--control {c}: not in both reports")
        if a[c] > 0:
            control_rel = abs(b[c] - a[c]) / a[c]

    rows = []
    for n in names:
        delta = b[n] - a[n]
        rel = delta / a[n] if a[n] else None
        memory = is_memory(n)
        floors = {
            # Below a timer's grain, one hitch either way, or the memory
            # line's 0.1 MB
            "the least step": FLOOR_MB
            if memory
            else FLOOR_MS
            if n.endswith("_ms")
            else FLOOR_COUNT
            if is_count(n)
            else 0.0,
        }
        # Timing noise: memory doesn't move with the machine's load
        if not memory:
            floors["--noise"] = args.noise * abs(a[n])
        for which, doc in (("base runs", base), ("new runs", new)):
            r = run_range(doc, n)
            if r is not None:
                floors[which] = r
        if control_rel is not None and not memory:
            floors["control"] = control_rel * abs(a[n])
        # Taken in turns, each pair is a small A/B of its own: a change
        # smaller than half what the pairs disagree by isn't believed, nor
        # one the pairs' median doesn't make too. A busy session's least-of
        # read one binary -18.7% against itself; its pairs read -0.4%, +2.4%
        # and -26.4%, median -0.4%
        pair_median = None
        if turns and not memory:
            changes = pair_changes(base, new, n)
            if len(changes) >= 2:
                floors["pairs"] = (max(changes) - min(changes)) / 2 * abs(a[n])
                pair_median = median(changes) * a[n]
        floor_from = max(floors, key=floors.get)
        floor = floors[floor_from]
        worse = delta > 0 if lower_is_better(n) else delta < 0
        if pair_median is not None and abs(delta) > floor and (
            abs(pair_median) <= floor or pair_median * delta < 0
        ):
            verdict = "within noise"
            floor_from = "the pairs' median"
        elif abs(delta) <= floor:
            verdict = "within noise"
        elif memory:
            verdict = "grew" if delta > 0 else "shrank"
        elif n.endswith("_ms"):
            verdict = "slower" if worse else "faster"
        elif n.endswith(".fps"):
            verdict = "slower" if worse else "faster"
        else:
            verdict = "more" if delta > 0 else "fewer"
        rows.append(
            {
                "metric": n,
                "base": a[n],
                "new": b[n],
                "delta": delta,
                "relative": rel,
                "noise": floor,
                "noise_from": floor_from,
                "pairs_median": pair_median,
                "verdict": verdict,
                "worse": worse and verdict != "within noise",
            }
        )

    failures = []
    for g in gated:
        row = next(r for r in rows if r["metric"] == g) if g in names else None
        if row is None:
            continue
        past_tolerance = row["relative"] is not None and (
            (row["relative"] > args.tolerance)
            if lower_is_better(g)
            else (-row["relative"] > args.tolerance)
        )
        if row["worse"] and past_tolerance:
            failures.append(row)

    single = not base.get("runs") and not new.get("runs") and control_rel is None
    disturbed = {which: disturbed_runs(doc) for which, doc in (("base", base), ("new", new))}
    pairs = {g: pair_changes(base, new, g) for g in gated} if turns else {}
    if args.json:
        print(
            json.dumps(
                {
                    "base": {"file": args.base, "machine": mb},
                    "new": {"file": args.new, "machine": mn},
                    "forced": bool(differ) or kind_of(base) != kind_of(new),
                    "noise": args.noise,
                    "interleaved": turns["id"] if turns else None,
                    "quiet_pairs": quiet_pairs,
                    "pairs": pairs,
                    "control": args.control,
                    "control_change": control_rel,
                    "tolerance": args.tolerance,
                    "gated": gated,
                    "gpu_bound": {"base": gpu_bound(base), "new": gpu_bound(new)},
                    "single_runs": single,
                    "disturbed_runs": disturbed,
                    "metrics": rows,
                    "regressions": [r["metric"] for r in failures],
                    "passed": not failures,
                },
                indent=2,
            )
        )
        return 1 if failures else 0

    print("base " + describe(args.base, base))
    print("new  " + describe(args.new, new))
    if differ:
        print("forced past: " + ", ".join(f"{k} {mb[k]} / {mn[k]}" for k in differ))
    if turns:
        count = (base.get("runs") or {}).get("count", "?")
        if quiet_pairs >= MIN_PAIRS:
            why = f"the machine's drift is shared, so --noise defaults to {INTERLEAVED_NOISE:.0%}, not {SET_NOISE:.0%}"
        else:
            why = f"only {quiet_pairs} quiet pairs, so --noise stays {SET_NOISE:.0%} (it takes {MIN_PAIRS})"
        if noise_given:
            why = "--noise given"
        print(f"one session in turns ({turns['id']}, {count} pairs, each swapping who goes first): {why}")
        if (session(base) or {}).get("role") == "new":
            print(f"  warning: {args.base} is the session's new set and {args.new} its base: the change reads backwards")
    floor_words = [f"{args.noise:.0%} (--noise)", f"{FLOOR_MS} ms or one hitch", f"{FLOOR_MB} MB of memory"]
    if base.get("runs") or new.get("runs"):
        floor_words.append("each metric's run-to-run range")
    if turns:
        floor_words.append("half the pairs' spread")
    if control_rel is not None:
        floor_words.append(f"{args.control} moved {control_rel:+.1%}")
    print("noise floor: the largest of " + ", ".join(floor_words))
    if base.get("runs") or new.get("runs"):
        print("  (a run-to-run range is over the quieter half of the runs)")
    if single:
        print(
            "  one run each: run-to-run noise is unmeasured; scripts/perf-run.sh takes several"
        )
    bound = {which: gpu_bound(doc) for which, doc in (("base", base), ("new", new))}
    if bool(bound["base"]) != bool(bound["new"]):
        held = "base" if bound["base"] else "new"
        other = "new" if held == "base" else "base"
        print(
            f"  warning: only {held} read GPU-bound: {other}'s frames were held by something "
            "else (a pacer, the CPU, the refresh or the OS), so gpu.throughput is not compared"
        )
    for which, path, doc in (("base", args.base, base), ("new", args.new, new)):
        # A --gpu-time-json file carries it at its top, a perf report under gpu (#1410)
        where = doc if kind_of(doc) == GPU_TIME else (doc.get("gpu") or {})
        why = where.get("timestamps_unavailable")
        if why:
            print(
                f"  warning: {which}'s GPU pass times are unavailable on its adapter ({why}): "
                "its gpu.* totals count only the scopes that read"
            )
        runs = disturbed[which]
        if runs:
            count = (doc.get("runs") or {}).get("count", "?")
            words = ", ".join(str(r) for r in runs)
            print(
                f"  warning: {which} run{'s' if len(runs) > 1 else ''} {words} of {count} read "
                f"{DISTURBED}x the least {pick_metric(doc)} or more: the machine was busy, so "
                f"{'they are' if len(runs) > 1 else 'it is'} left out. {path} deserves another "
                f"go on a quiet machine"
            )
    # A worst frame is one frame: shown with --all, never a finding alone
    shown = rows if args.all else [
        r
        for r in rows
        if r["metric"] in gated
        or (r["verdict"] != "within noise" and not r["metric"].endswith(".max_ms"))
    ]
    hidden = len(rows) - len(shown)
    if shown:
        w = max(len(r["metric"]) for r in shown)
        print()
        print(f"  {'metric':<{w}} {'base':>10} {'new':>10} {'change':>10} {'%':>8}  ")
        for r in shown:
            rel = f"{r['relative']:+.1%}" if r["relative"] is not None else ""
            gate = " *" if r["metric"] in gated else ""
            print(
                f"  {r['metric']:<{w}} {r['base']:>10.3f} {r['new']:>10.3f} "
                f"{r['delta']:>+10.3f} {rel:>8}  {r['verdict']}{gate}"
            )
    if hidden:
        print(f"  ... and {hidden} within noise or a single worst frame (--all shows them)")
    # Taken in turns, each pair is its own small A/B: their spread is the
    # session's noise seen directly, and their agreement is the evidence
    for g, changes in pairs.items():
        if len(changes) >= 2:
            words = " ".join(f"{c:+.1%}" for c in changes)
            print(
                f"  {g} pair by pair (new/base, in session order): {words}; "
                f"median {median(changes):+.1%}, spread {max(changes) - min(changes):.1%}"
            )
    print()
    for g in gated:
        row = next((r for r in rows if r["metric"] == g), None)
        if row is None:
            continue
        if row in failures:
            print(
                f"REGRESSION {g}: {row['base']:.3f} -> {row['new']:.3f} ({row['relative']:+.1%}), "
                f"past the {args.tolerance:.0%} tolerance and the {row['noise']:.3f} noise floor"
            )
        elif row["verdict"] == "within noise" and row["noise_from"] == "the pairs' median":
            print(
                f"ok {g}: within noise: {row['relative']:+.1%} set to set, but the pairs' median "
                f"is {row['pairs_median'] / row['base']:+.1%}, inside the {row['noise']:.3f} floor"
            )
        elif row["verdict"] == "within noise":
            print(f"ok {g}: within noise ({row['noise']:.3f}, from {row['noise_from']})")
        else:
            rel = f"{row['relative']:+.1%}" if row["relative"] is not None else ""
            print(f"ok {g}: {row['verdict']} {rel}, within the {args.tolerance:.0%} tolerance")
    return 1 if failures else 0


def merge_runs(out: str, paths: list[str], args: argparse.Namespace) -> int:
    """`scripts/perf-run.sh`'s last step: of several runs of one binary, keep
    the least noisy (the least frame p50: noise on a shared machine only
    ever adds time) and carry every run's metrics, so a compare can measure
    each metric's run-to-run range."""
    if len(paths) < 1:
        fail("--merge-runs needs at least one run")
    docs = [load(p) for p in paths]
    kinds = {kind_of(d) for d in docs}
    if len(kinds) > 1:
        fail("--merge-runs: the runs are of different kinds")
    setups = {json.dumps(machine(d), sort_keys=True) for d in docs}
    if len(setups) > 1:
        fail("--merge-runs: the runs ran on different setups")
    all_metrics = [metrics(d) for d in docs]
    rule = "frame.p50_ms" if "frame.p50_ms" in all_metrics[0] else "gpu.frame.p50_ms"
    if any(rule not in m for m in all_metrics):
        fail(f"--merge-runs: a run has no {rule}")
    picked = min(range(len(docs)), key=lambda i: all_metrics[i][rule])
    merged = dict(docs[picked])
    names = sorted(set().union(*all_metrics))
    merged["runs"] = {
        "count": len(docs),
        "picked": picked,
        "rule": f"least {rule}",
        "files": paths,
        "metrics": {n: [m.get(n) for m in all_metrics if n in m] for n in names},
    }
    if args.session:
        # perf-run.sh --against: the other set took the turns between these
        merged["runs"]["session"] = {
            "id": args.session,
            "role": args.role,
            "order": "in turns, each pair swapping who goes first, base first",
            "pair": args.pair_with,
        }
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        json.dump(merged, f, indent=2)
        f.write("\n")
    values = [m[rule] for m in all_metrics]
    print(
        f"perf-compare: {out}: run {picked + 1} of {len(docs)} "
        f"(least {rule}, {min(values):.3f}; runs {min(values):.3f}..{max(values):.3f})"
    )
    return 0


def self_test() -> int:
    """The merge and the compare on made-up reports (#1408), no player or
    GPU: two sets taken in turns get the smaller floor, two sets apart the
    larger, and the session's flags are refused where they mean nothing."""
    import os
    import subprocess
    import tempfile

    me = os.path.abspath(__file__)

    def run(*argv: str) -> subprocess.CompletedProcess:
        return subprocess.run([sys.executable, me, *argv], capture_output=True, text=True)

    def report(path: str, p50: float) -> str:
        doc = {
            "format": PLAYER,
            "version": 1,
            "machine": {"adapter": "Test GPU", "backend": "Vulkan", "width": 1280, "height": 720,
                        "build_profile": "release"},
            "frame": {"p50_ms": p50, "p90_ms": p50 * 1.1},
        }
        with open(path, "w", encoding="utf-8") as f:
            json.dump(doc, f)
        return path

    failures = []

    def check(what: str, ok: bool, detail: str = "") -> None:
        if not ok:
            failures.append(f"{what}{': ' + detail if detail else ''}")

    # Base's least 1.000, new's least past the interleaved floor and under
    # the apart one; each set's quiet runs agree to 0.004 ms
    step = 1.0 + (INTERLEAVED_NOISE + SET_NOISE) / 2
    with tempfile.TemporaryDirectory() as d:
        def merged(name: str, least: float, *session: str, values: tuple = ()) -> str:
            values = values or tuple(least + w for w in (0.003, 0.0, 0.004, 0.002, 0.6))
            runs = [report(os.path.join(d, f"{name}-{i}.json"), v) for i, v in enumerate(values)]
            out = os.path.join(d, f"{name}.json")
            r = run("--merge-runs", out, *runs, *session)
            check(f"merge {name}", r.returncode == 0, r.stderr)
            return out

        base = merged("base", 1.0, "--session", "s1", "--role", "base")
        new = merged("new", step, "--session", "s1", "--role", "new")
        other = merged("other", step, "--session", "s2", "--role", "new")
        plain = merged("plain", 1.0)
        # #1408's busy session, one binary against itself: its least-of read
        # -18.7%, past both sets' ranges; its pairs' median -0.4%
        busy_base = merged("busy-base", 0, "--session", "s4", "--role", "base",
                           values=(2.37, 2.369, 2.616, 3.508, 2.959))
        busy_new = merged("busy-new", 0, "--session", "s4", "--role", "new",
                          values=(2.362, 2.426, 1.926, 3.494, 3.961))

        def compare(a: str, b: str, *extra: str) -> tuple[dict, str]:
            r = run(a, b, "--json", *extra)
            try:
                return json.loads(r.stdout), r.stderr
            except json.JSONDecodeError:
                failures.append(f"compare {a} {b}: no JSON ({r.stderr.strip()})")
                return {}, ""

        def verdict(doc: dict) -> str:
            return next((m["verdict"] for m in doc.get("metrics", []) if m["metric"] == "frame.p50_ms"), "?")

        turns, _ = compare(base, new)
        check("one session: its id", turns.get("interleaved") == "s1", str(turns.get("interleaved")))
        check("one session: the smaller floor", turns.get("noise") == INTERLEAVED_NOISE, str(turns.get("noise")))
        check("one session: the change is seen", verdict(turns) == "slower", verdict(turns))
        pairs = (turns.get("pairs") or {}).get("frame.p50_ms") or []
        check("one session: four quiet pairs", len(pairs) == 4, str(pairs))
        check("one session: each pair reads the step", all(abs(c - (step - 1)) < 0.001 for c in pairs), str(pairs))
        two_base = merged("two-base", 0, "--session", "s5", "--role", "base", values=(1.0, 1.002))
        two_new = merged("two-new", 0, "--session", "s5", "--role", "new", values=(1.03, 1.032))
        two, _ = compare(two_base, two_new)
        check("two pairs: the larger floor", two.get("noise") == SET_NOISE, str(two.get("noise")))
        busy, _ = compare(busy_base, busy_new)
        check("busy session: the pairs' median holds it", verdict(busy) == "within noise", verdict(busy))
        apart, _ = compare(plain, other)
        check("two sessions: the larger floor", apart.get("noise") == SET_NOISE, str(apart.get("noise")))
        check("two sessions: the change is noise", verdict(apart) == "within noise", verdict(apart))
        apart, _ = compare(base, other)
        check("sessions that differ: the larger floor", apart.get("noise") == SET_NOISE, str(apart.get("noise")))
        same, _ = compare(new, other.replace("other", "new"))
        check("one set against itself: not in turns", same.get("interleaved") is None, str(same.get("interleaved")))
        given, _ = compare(base, new, "--noise", "10%")
        check("--noise given wins", given.get("noise") == 0.10, str(given.get("noise")))
        r = run(new, base)
        check("backwards: warned", "reads backwards" in r.stdout, r.stdout)
        check("disturbed run left out", "run 5 of 5" in r.stdout, r.stdout)
        r = run("--merge-runs", os.path.join(d, "x.json"), base, "--session", "s3")
        check("--session without --role refused", r.returncode == 2, r.stderr)
        r = run(base, new, "--role", "new")
        check("--role without --merge-runs refused", r.returncode == 2, r.stderr)
        with open(new, encoding="utf-8") as f:
            s = json.load(f)["runs"]["session"]
        check("the session is written", s == {"id": "s1", "role": "new", "order": "in turns, each pair swapping who goes first, base first", "pair": None}, str(s))

    for f in failures:
        print(f"perf-compare self-test: FAILED {f}", file=sys.stderr)
    if not failures:
        print("perf-compare self-test: every check held")
    return 1 if failures else 0


def main() -> int:
    p = argparse.ArgumentParser(
        description="Compare two Flint perf reports (--perf-report, --gpu-time-json).",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog="Exit 0: no gated metric regressed. 1: one did. 2: refused or bad input.",
    )
    p.add_argument("base", nargs="?")
    p.add_argument("new", nargs="?")
    p.add_argument(
        "--metric",
        action="append",
        help="a metric to gate on, repeatable (default frame.p50_ms, or gpu.frame.p50_ms)",
    )
    p.add_argument("--tolerance", type=percent, default=0.10, help="how much worse a gated metric may get (default 10%%)")
    p.add_argument(
        "--noise",
        type=percent,
        # argparse reads % in a help: written %%
        help=f"the least noise floor (default {SET_NOISE * 100:g}%%, or "
        f"{INTERLEAVED_NOISE * 100:g}%% for two sets taken in turns)",
    )
    p.add_argument("--control", help="a metric the change can't touch: its change is noise")
    p.add_argument("--force", action="store_true", help="compare reports from different setups or kinds")
    p.add_argument("--all", action="store_true", help="show the metrics within noise too")
    p.add_argument("--json", action="store_true", help="one JSON document on stdout")
    p.add_argument(
        "--merge-runs",
        nargs="+",
        metavar=("OUT", "RUN"),
        help="write OUT: the least noisy of the RUN reports, with every run's metrics",
    )
    p.add_argument("--session", help="with --merge-runs: the perf-run.sh --against session the runs were taken in")
    p.add_argument("--role", choices=("base", "new"), help="with --session: which of the session's two sets these are")
    p.add_argument("--pair-with", metavar="FILE", help="with --session: the other set's merged report")
    p.add_argument("--self-test", action="store_true", help="check the merge and the compare on made-up reports")
    args = p.parse_args()
    if args.self_test:
        return self_test()
    if args.merge_runs:
        if args.base or args.new:
            fail("--merge-runs takes OUT and the runs, not base and new")
        if bool(args.session) != bool(args.role):
            fail("--session and --role go together")
        return merge_runs(args.merge_runs[0], args.merge_runs[1:], args)
    if args.session or args.role or args.pair_with:
        fail("--session, --role and --pair-with go with --merge-runs")
    if not args.base or not args.new:
        p.print_usage(sys.stderr)
        fail("give a base report and a new one")
    return compare(args)


if __name__ == "__main__":
    sys.exit(main())
