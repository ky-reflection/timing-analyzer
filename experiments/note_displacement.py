"""Timing error at the same musical position in and around reference tempo changes."""

import argparse
import json
from pathlib import Path
import sys

import numpy as np

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "benchmark"))
from import_bms import RATE, read_chart, timing


class Timeline:
    """Continuous quarter-note position obtained by integrating a tempo map."""

    def __init__(self, events):
        self.time = np.array([e["time"] for e in events], dtype=float)
        self.rate = np.array([e["bpm"] / 60 for e in events], dtype=float)
        if not len(events) or np.any(self.rate <= 0) or np.any(np.diff(self.time) <= 0):
            raise ValueError("expected positive BPM and increasing event times")
        self.beat = np.r_[0., np.cumsum(np.diff(self.time) * self.rate[:-1])]

    def position(self, t):
        i = np.maximum(0, np.searchsorted(self.time, t, side="right") - 1)
        return self.beat[i] + (t - self.time[i]) * self.rate[i]

    def seconds(self, b):
        i = np.maximum(0, np.searchsorted(self.beat, b, side="right") - 1)
        return self.time[i] + (b - self.beat[i]) / self.rate[i]

    def rate_at(self, t):
        return self.rate[max(0, np.searchsorted(self.time, t, side="right") - 1)]

    def snap_grid(self, end):
        grid = []
        for start, stop, rate in zip(self.time, np.r_[self.time[1:], end], self.rate):
            stop = min(stop, end)
            times = start + np.arange(max(0, np.ceil((stop - start) * rate * 4))) / (rate * 4)
            grid.extend(times[(times >= 0) & (times < stop - 1e-9)])
        return np.array(grid)


def change_regions(ref, start, end, radius):
    regions = []
    for i in np.flatnonzero(abs(np.diff(ref.rate)) * 60 > 1e-6) + 1:
        if not start < ref.time[i] < end:
            continue
        left = max(start, ref.seconds(ref.beat[i] - radius))
        right = min(end, ref.seconds(ref.beat[i] + radius))
        if regions and left <= regions[-1][1] + 1e-9:
            regions[-1] = (regions[-1][0], max(regions[-1][1], right))
        else:
            regions.append((left, right))
    return regions


def playable_notes(ref, path, bms):
    if bms is not None:
        headers, notes, tempos, stops, last, checksum = read_chart(bms, include_bgm=False)
        if checksum != ref["source"]["chart_sha256"]:
            raise ValueError(f"{bms}: chart differs from benchmark source")
        scheduled, _, _ = timing(headers, notes, tempos, stops, last)
        return np.array([sample / RATE for sample, _ in scheduled])
    if "chart" in ref["files"]:
        chart = json.loads((path.parent / ref["files"]["chart"]).read_text())
        if chart.get("note_list"):
            base = chart["time_base"]
            tempo = chart["tempo_list"]
            ticks = np.array([e["tick"] for e in tempo])
            seconds_per_tick = np.array([e["value"] for e in tempo]) / (1e6 * base)
            # Align tick zero to the audio origin in the benchmark reference.
            if ticks[0] != 0:
                raise ValueError("tempo_list must begin at tick zero")
            times = ref["tempo"][0]["time"] + np.r_[0., np.cumsum(np.diff(ticks) * seconds_per_tick[:-1])]
            note_ticks = np.array([note["tick"] for note in chart["note_list"]])
            i = np.searchsorted(ticks, note_ticks, side="right") - 1
            return times[i] + (note_ticks - ticks[i]) * seconds_per_tick[i]
    return np.array([])


def measure(ref, pred, left, right, times, factor=1):
    beat_offset = ref.position(times) - ref.position(left)
    pred_left = pred.position(left)
    span = ref.position(right) - ref.position(left)
    end_error = pred.seconds(pred_left + span * factor) - right
    raw = pred.seconds(pred_left + beat_offset * factor) - times
    # A diagnostic conditional on both known boundaries; this removes the
    # mean tempo discrepancy and keeps the remaining interior deformation.
    ratio = (pred.position(right) - pred_left) / span
    fixed = pred.seconds(pred_left + beat_offset * ratio) - times
    return raw * 1000, fixed * 1000, end_error * 1000


def describe(errors):
    errors = np.abs(errors)
    if not len(errors):
        return "n=0"
    med, p95 = np.percentile(errors, [50, 95])
    return (f"n={len(errors)}  median={med:.1f}ms  P95={p95:.1f}ms  "
            f"<=10ms={np.mean(errors <= 10):.1%}  <=25ms={np.mean(errors <= 25):.1%}  "
            f"<=50ms={np.mean(errors <= 50):.1%}")


def run(args):
    bms = {name: Path(path) for name, path in args.bms}
    totals = {name: [] for name in ("grid", "octave_grid", "snap_grid", "fixed_grid", "closed_grid",
                                    "ends", "octave_ends", "song_ends", "core_grid", "core_notes",
                                    "notes", "fixed_notes", "closed_notes", "song_grid_rates")}
    print(f"Change windows: +/-{args.radius:g} reference beats, overlapping windows merged")
    for catalog, directory in args.set:
        for case in json.loads(Path(catalog).read_text()):
            if case["group"] != "variable":
                continue
            name = case["id"]
            path = ROOT / case["reference"]
            data = json.loads(path.read_text())
            ref = Timeline(data["tempo"])
            pred = Timeline(json.loads((Path(directory) / f"{name}.json").read_text())["tempo"])
            start = max(0, ref.time[0])
            end = case.get("comparison_end", data.get("comparison_end"))
            if end is None:
                raise ValueError(f"{name}: missing comparison_end")
            regions = change_regions(ref, start, end, args.radius)
            beat_index = np.arange(np.ceil(4 * ref.position(start)), np.ceil(4 * ref.position(end)))
            grid = ref.seconds(beat_index / 4)
            snap = pred.snap_grid(end)
            changes = ref.time[1:][abs(np.diff(ref.rate)) * 60 > 1e-6]
            notes = playable_notes(data, path, bms.get(name))
            song_grid, song_notes, fixed_notes = [], [], []
            for left, right in regions:
                ts = grid[(grid > left + 1e-9) & (grid < right - 1e-9)]
                raw, fixed, drift = measure(ref, pred, left, right, ts)
                totals["grid"].extend(raw)
                totals["fixed_grid"].extend(fixed)
                totals["ends"].append(drift)
                # One fixed metrical conversion selected at entry using the reference.
                factor = 2. ** np.rint(np.log2(pred.rate_at(left) / ref.rate_at(left)))
                adjusted, _, adjusted_end = measure(ref, pred, left, right, ts, factor)
                totals["octave_grid"].extend(adjusted)
                totals["octave_ends"].append(adjusted_end)
                idx = np.searchsorted(snap, ts)
                nearest = np.minimum(abs(ts - snap[np.maximum(idx - 1, 0)]),
                                     abs(ts - snap[np.minimum(idx, len(snap) - 1)]))
                totals["snap_grid"].extend(nearest * 1000)
                song_grid.extend(raw)
                ns = notes[(notes > left + 1e-9) & (notes < right - 1e-9)]
                nr, nf, _ = measure(ref, pred, left, right, ns)
                totals["notes"].extend(nr)
                totals["fixed_notes"].extend(nf)
                song_notes.extend(nr)
                fixed_notes.extend(nf)
                inner = changes[(changes >= left) & (changes <= right) & (changes > start) & (changes < end)]
                if len(inner) >= 2:
                    # One microsecond accommodates chart timestamp rounding at the boundaries.
                    totals["core_grid"].extend(raw[(ts > inner[0] + 1e-6) & (ts < inner[-1] - 1e-6)])
                    core = nr[(ns > inner[0] + 1e-6) & (ns < inner[-1] - 1e-6)]
                    totals["core_notes"].extend(core)
                    if len(notes) and name in args.detail:
                        print(f"  playable strictly inside {name} [{inner[0]:.3f},{inner[-1]:.3f}]: {describe(core)}")
                if abs(drift) <= 25:
                    totals["closed_grid"].extend(raw)
                    totals["closed_notes"].extend(nr)
                if name in args.detail:
                    print(f"  {name} [{left:.3f},{right:.3f}] end={drift:+.1f}ms  grid {describe(raw)}")
            _, _, last = measure(ref, pred, start, end, np.array([]))
            totals["song_ends"].append(last)
            if song_grid:
                totals["song_grid_rates"].append(np.mean(np.abs(song_grid) <= 25))
            print(f"{name:25} regions={len(regions):3}  song_end={last:+.1f}ms  grid {describe(song_grid)}")
            if len(notes):
                print(f"  playable {name}, all chart heads={len(notes)}: {describe(song_notes)}")
                print(f"  playable {name}, both ends supplied: {describe(fixed_notes)}")
    rates = totals.pop("song_grid_rates")
    for name, errors in totals.items():
        print(f"{name:16} {describe(errors)}")
    print(f"Song-macro grid within 25 ms: {np.mean(rates):.1%} ({len(rates)} songs)")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--set", nargs=2, action="append", required=True, metavar=("CATALOG", "PREDICTIONS"))
    parser.add_argument("--bms", nargs=2, action="append", default=[], metavar=("ID", "ORIGINAL_CHART"))
    parser.add_argument("--radius", type=float, default=4)
    parser.add_argument("--detail", action="append", default=[], metavar="ID")
    args = parser.parse_args()
    if not np.isfinite(args.radius) or args.radius <= 0:
        parser.error("--radius must be positive and finite")
    run(args)
