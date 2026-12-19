#!/usr/bin/env python3
"""Summarize a samply CPU profile as text: the flamegraph's hot spots, offline.

Reads a profile written by ``samply record --save-only
--unstable-presymbolicate`` (normally via ``scripts/perf_client.sh
--samply``): the gzipped Firefox-Profiler JSON plus its ``.syms.json``
sidecar, which holds the symbol tables for every library that had symbols at
record time. Frames in libraries without sidecar symbols (macOS system
frameworks living in the dyld shared cache) are collapsed to ``[LibName]``;
``samply load <profile>`` symbolicates those fully in the browser.

Samples are weighted by ``threadCPUDelta`` (CPU microseconds used since the
previous sample), so a thread blocked in ``mach_msg``/``read`` contributes
nothing — the numbers are on-CPU time, not wall time.

Report sections:

* CPU timeline of the whole process (pick a ``--from``/``--to`` window from it,
  e.g. to drop login/Argon2 and look at the in-world steady state).
* CPU per thread.
* For the busiest threads: top functions by self time and by inclusive time.

``--folded`` additionally writes collapsed stacks (``a;b;c <µs>``) for
``inferno-flamegraph`` / ``flamegraph.pl`` to render as an SVG.

Only the Python standard library is used.

Usage:
    python3 scripts/analyze_samply_profile.py perf-runs/client-<ts>/samply-profile.json.gz
    python3 scripts/analyze_samply_profile.py PROFILE --from 60 --to 100 --threads 4
    python3 scripts/analyze_samply_profile.py PROFILE --folded main.folded --threads 1
"""

from __future__ import annotations

import argparse
import bisect
import gzip
import json
import sys
from collections import Counter, defaultdict
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from analyze_perf_log import render_table  # noqa: E402

NAME_WIDTH = 110


class LibSymbols:
    """Sorted RVA -> symbol lookup for one library from the ``.syms.json`` sidecar."""

    def __init__(self, entry: dict, strings: list[str]) -> None:
        table = sorted(entry["symbol_table"], key=lambda s: s["rva"])
        self.starts = [s["rva"] for s in table]
        self.ends = [s["rva"] + s["size"] for s in table]
        self.names = [strings[s["symbol"]] for s in table]

    def lookup(self, rva: int) -> str | None:
        """Return the symbol containing ``rva``, or ``None`` when uncovered."""
        i = bisect.bisect_right(self.starts, rva) - 1
        if i >= 0 and rva < self.ends[i]:
            return self.names[i]
        return None


def load_profile(path: Path) -> dict:
    """Load a (possibly gzipped) Firefox-Profiler JSON profile."""
    opener = gzip.open if path.suffix == ".gz" else open
    with opener(path, "rt", encoding="utf-8") as fh:
        return json.load(fh)


def load_symbols(profile: dict, syms_path: Path) -> dict[int, LibSymbols]:
    """Map profile ``libs`` indices to sidecar symbol tables (by code id or name)."""
    if not syms_path.is_file():
        print(f"warning: no symbol sidecar at {syms_path}; frames stay unsymbolicated",
              file=sys.stderr)
        return {}
    with open(syms_path, encoding="utf-8") as fh:
        sidecar = json.load(fh)
    strings = sidecar["string_table"]
    by_code = {e.get("code_id", "").upper(): e for e in sidecar["data"]}
    by_name = {e.get("debug_name"): e for e in sidecar["data"]}
    resolved: dict[int, LibSymbols] = {}
    for idx, lib in enumerate(profile["libs"]):
        entry = by_code.get((lib.get("codeId") or "").upper()) or by_name.get(lib.get("debugName"))
        if entry:
            resolved[idx] = LibSymbols(entry, strings)
    return resolved


def thread_frame_names(thread: dict, libs: list[dict], symbols: dict[int, LibSymbols]) -> list[str]:
    """Resolve every row of a thread's ``frameTable`` to a display name."""
    strings = thread["stringArray"]
    funcs = thread["funcTable"]
    resources = thread["resourceTable"]
    frames = thread["frameTable"]
    names: list[str] = []
    for i in range(frames["length"]):
        func = frames["func"][i]
        raw = strings[funcs["name"][func]]
        res = funcs["resource"][func]
        lib_idx = resources["lib"][res] if res is not None and res >= 0 else None
        if not raw.startswith("0x"):
            names.append(raw)
            continue
        if lib_idx is None:
            names.append(raw)
            continue
        sym = symbols.get(lib_idx)
        name = sym.lookup(frames["address"][i]) if sym else None
        names.append(name if name else f"[{libs[lib_idx]['name']}]")
    return names


def thread_label(thread: dict) -> str:
    """Human-readable thread label (``main`` marker plus tid)."""
    name = thread["name"]
    if thread.get("isMainThread"):
        name += " (main)"
    return f"{name} [{thread.get('tid')}]"


def walk_stack(stack_table: dict, frame_names: list[str], stack: int,
               cache: dict[int, tuple[str, ...]]) -> tuple[str, ...]:
    """Return the root-first frame names for ``stack``, collapsing adjacent duplicates."""
    if stack in cache:
        return cache[stack]
    chain = []
    cur = stack
    while cur is not None and cur not in cache:
        chain.append(cur)
        cur = stack_table["prefix"][cur]
    names = list(cache[cur]) if cur is not None else []
    for s in reversed(chain):
        name = frame_names[stack_table["frame"][s]]
        if not names or names[-1] != name:
            names.append(name)
        cache[s] = tuple(names)
    return cache[stack]


def analyze(args: argparse.Namespace) -> int:
    """Load the profile, aggregate on-CPU time, and print the report."""
    profile_path = Path(args.profile)
    syms_path = Path(args.syms) if args.syms else Path(str(profile_path) + ".syms.json")
    if profile_path.suffix == ".gz" and not args.syms:
        syms_path = profile_path.with_suffix("").with_suffix(".json.syms.json")
    profile = load_profile(profile_path)
    symbols = load_symbols(profile, syms_path)

    in_window = lambda t: (args.start is None or t >= args.start * 1000.0) and (  # noqa: E731
        args.end is None or t <= args.end * 1000.0)

    per_thread: list[tuple[float, dict, Counter, Counter, Counter]] = []
    timeline: Counter = Counter()
    for thread in profile["threads"]:
        samples = thread["samples"]
        deltas = samples.get("threadCPUDelta") or [None] * samples["length"]
        frame_names = thread_frame_names(thread, profile["libs"], symbols)
        cache: dict[int, tuple[str, ...]] = {}
        self_us: Counter = Counter()
        incl_us: Counter = Counter()
        folded: Counter = Counter()
        total = 0.0
        for stack, t, delta in zip(samples["stack"], samples["time"], deltas):
            us = float(delta) if delta is not None else profile["meta"]["interval"] * 1000.0
            if us <= 0:
                continue
            timeline[int(t // 1000 // args.bucket)] += us
            if stack is None or not in_window(t):
                continue
            names = walk_stack(thread["stackTable"], frame_names, stack, cache)
            total += us
            self_us[names[-1]] += us
            for name in set(names):
                incl_us[name] += us
            if args.folded:
                folded[";".join(names)] += us
        per_thread.append((total, thread, self_us, incl_us, folded))
    per_thread.sort(key=lambda x: x[0], reverse=True)

    process_total = sum(x[0] for x in per_thread)
    window = f"{args.start if args.start is not None else 0}s .. {args.end if args.end is not None else 'end'}"
    print(f"# samply profile summary — {profile_path}")
    print()
    print(f"Window: {window}; on-CPU total {process_total / 1e6:.2f} s across "
          f"{len(per_thread)} threads (weighted by threadCPUDelta).")
    print()

    print(f"## Process CPU timeline ({args.bucket}s buckets, % of one core)")
    print()
    rows = []
    for b in sorted(timeline):
        pct = timeline[b] / (args.bucket * 1e6) * 100.0
        rows.append([f"{b * args.bucket:>5}s", f"{pct:6.1f}%", "#" * min(60, int(pct / 5))])
    print("\n".join(render_table(["t", "cpu", ""], rows)))
    print()

    print("## CPU by thread (window)")
    print()
    rows = [[thread_label(th), f"{tot / 1e6:.2f}", f"{tot / process_total * 100 if process_total else 0:.1f}%"]
            for tot, th, *_ in per_thread if tot > 0][: max(args.threads * 3, 10)]
    print("\n".join(render_table(["thread", "cpu s", "share"], rows, NAME_WIDTH)))
    print()

    folded_out: Counter = Counter()
    for tot, thread, self_us, incl_us, folded in per_thread[: args.threads]:
        if tot <= 0:
            continue
        label = thread_label(thread)
        for title, counter in (("self", self_us), ("inclusive", incl_us)):
            print(f"## {label}: top {args.top} by {title} time ({tot / 1e6:.2f} s on-CPU)")
            print()
            rows = [[f"{us / tot * 100:5.1f}%", f"{us / 1e3:9.1f}", name]
                    for name, us in counter.most_common(args.top)]
            print("\n".join(render_table(["share", "ms", "function"], rows, NAME_WIDTH)))
            print()
        for stack, us in folded.items():
            folded_out[f"{label};{stack}"] += us

    if args.folded:
        with open(args.folded, "w", encoding="utf-8") as fh:
            for stack, us in folded_out.items():
                fh.write(f"{stack} {int(us)}\n")
        print(f"Folded stacks for the top {args.threads} thread(s) written to {args.folded}")
    return 0


def main() -> int:
    """Parse arguments and run the analysis."""
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    parser.add_argument("profile", help="samply profile (.json or .json.gz)")
    parser.add_argument("--syms", help="symbol sidecar (default <profile>.syms.json)")
    parser.add_argument("--from", dest="start", type=float, help="window start, s since profile start")
    parser.add_argument("--to", dest="end", type=float, help="window end, s since profile start")
    parser.add_argument("--threads", type=int, default=3, help="busiest threads to detail (default 3)")
    parser.add_argument("--top", type=int, default=25, help="functions per table (default 25)")
    parser.add_argument("--bucket", type=int, default=5, help="timeline bucket seconds (default 5)")
    parser.add_argument("--folded", help="write collapsed stacks (inferno/flamegraph.pl input)")
    return analyze(parser.parse_args())


if __name__ == "__main__":
    sys.exit(main())
