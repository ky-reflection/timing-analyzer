"""Score actual note heads in a Cytoid level against an audio-only timing prediction."""

import argparse
import json
from pathlib import Path
import subprocess
import tempfile
from zipfile import ZipFile

import numpy as np

from note_displacement import ROOT, Timeline, change_regions, describe, measure


def score(chart, pred, radius):
    tempos = chart["tempo_list"]
    ticks = np.array([e["tick"] for e in tempos])
    values = np.array([e["value"] for e in tempos])
    if chart.get("start_offset_time", 0) or ticks[0] != 0 or np.any(values < 0) or np.any(np.diff(ticks) <= 0):
        raise ValueError("this diagnostic expects zero offset and strictly increasing tempo ticks")
    sec_tick = values / (1e6 * chart["time_base"])
    times = np.r_[0., np.cumsum(np.diff(ticks) * sec_tick[:-1])]
    heads = np.array([n["tick"] for n in chart["note_list"]])
    last_tick = max(n["tick"] + n.get("hold_tick", 0) for n in chart["note_list"])
    idx = np.searchsorted(ticks, heads, side="right") - 1
    note_times = times[idx] + (heads - ticks[idx]) * sec_tick[idx]
    last = np.searchsorted(ticks, last_tick, side="right") - 1
    end = times[last] + (last_tick - ticks[last]) * sec_tick[last]
    zero = np.flatnonzero(values == 0)
    print(f"chart heads={len(heads)}, zero-duration tempo spans={len(zero)}, "
          f"heads with zero tick duration={sum(values[idx] == 0)}")
    data = {key: [] for key in ("notes", "core_notes", "octave_notes", "fixed_notes", "ends", "closed_notes")}
    # Positive-duration runs have an invertible chart time. Never integrate a
    # note across a discontinuity in beat number at a zero-duration warp.
    for a, b in zip(np.r_[0, zero + 1], np.r_[zero, len(values)]):
        if a >= b or times[a] >= end:
            continue
        ref = Timeline([{"time": times[i], "bpm": 6e7 / values[i]} for i in range(a, b)])
        right_bound = min(times[b], end) if b < len(times) else end
        changes = times[a + 1:b][np.diff(values[a:b]) != 0]
        for left, right in change_regions(ref, times[a], right_bound, radius):
            inside = (idx >= a) & (idx < b) & (note_times > left + 1e-9) & (note_times < right - 1e-9)
            ns = note_times[inside]
            raw, fixed, drift = measure(ref, pred, left, right, ns)
            factor = 2. ** np.rint(np.log2(pred.rate_at(left) / ref.rate_at(left)))
            octave, _, _ = measure(ref, pred, left, right, ns, factor)
            data["notes"].extend(raw)
            data["fixed_notes"].extend(fixed)
            data["octave_notes"].extend(octave)
            data["ends"].append(drift)
            if abs(drift) <= 25:
                data["closed_notes"].extend(raw)
            inner = changes[(changes >= left) & (changes <= right) & (changes < right_bound)]
            if len(inner) >= 2:
                data["core_notes"].extend(raw[(ns > inner[0] + 1e-6) & (ns < inner[-1] - 1e-6)])
    for name, errors in data.items():
        print(f"{name:16} {describe(errors)}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("level", type=Path)
    parser.add_argument("--chart", help="chart member name (required for multiple difficulties)")
    parser.add_argument("--analyzer", type=Path, default=ROOT / "target/release/timing-analyzer")
    parser.add_argument("--radius", type=float, default=4)
    args = parser.parse_args()
    with ZipFile(args.level) as z, tempfile.TemporaryDirectory() as directory:
        level = json.loads(z.read("level.json"))
        charts = [c for c in level["charts"] if not args.chart or c["path"] == args.chart]
        if len(charts) != 1:
            parser.error("select one listed chart with --chart")
        chart = json.loads(z.read(charts[0]["path"]))
        member = charts[0].get("music", level["music"])["path"]
        audio = Path(directory) / ("audio" + Path(member).suffix)
        audio.write_bytes(z.read(member))
        result = json.loads(subprocess.check_output([args.analyzer, "--auto-range", audio]))
        print(f"{level['title']} | {charts[0]['path']} | {len(result['tempo'])} estimated tempo events")
        score(chart, Timeline(result["tempo"]), args.radius)


if __name__ == "__main__":
    main()
