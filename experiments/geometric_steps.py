"""Test a constant percentage tempo change between two measured plateaus."""

import argparse
import json
import math
from pathlib import Path
import shutil
import subprocess

import numpy as np


def intermediate_bpms(first, last, count, beats, duration):
    # The final plateau can interrupt a fractional step. Solve the sum of
    # plateau durations before rounding each hypothesized BPM to an integer.
    index = np.arange(1, count + 1)
    ratio = math.log(last / first)
    lo, hi = sorted([ratio / count, ratio / (count + 1)])

    def elapsed(rate):
        return (60 * beats / first) * np.exp(-rate * index).sum()

    if not elapsed(hi) <= duration <= elapsed(lo):
        return None
    for _ in range(20):
        mid = (lo + hi) / 2
        if elapsed(mid) > duration:
            lo = mid
        else:
            hi = mid
    return np.rint(first * np.exp(index * ((lo + hi) / 2)))


def alignment(onsets, starts, bpms, reference):
    times, weight = onsets.T
    active = np.maximum(0, np.searchsorted(starts, times, side="right") - 1)
    period = 60 / bpms[active]
    period /= 2 ** np.rint(np.log2(period / reference))
    phase = (times - starts[active]) / period
    score = 0.0
    for subdivision, emphasis in [(1, 0.5), (2, 0.3), (4, 0.2)]:
        turns = phase * subdivision
        distance = (turns - np.rint(turns)) * period / subdivision
        score += emphasis * (weight @ np.exp(-0.5 * (distance / 0.014) ** 2))
    return score / weight.sum()


def fit_passage(onsets, times, bpms, left, right, limits):
    first = left + 1
    before, after = bpms[left], bpms[right]
    left_period, right_period = 60 / before, 60 / after
    anchor = times[left] + round((times[first] - times[left]) / left_period) * left_period
    best_gain, best = 0.01, None
    for start_bpm in np.rint(before * np.array([1, 0.5, 2])):
        for end_bpm in np.rint(after * np.array([1, 0.5, 2])):
            low, high = sorted([start_bpm, end_bpm])
            if low < limits[0] or high > limits[1] or not 0.1 < math.log(high / low) < 1:
                continue
            for start in anchor + np.arange(-2, 3) * left_period:
                for stop in times[right] + np.arange(-1, 2) * right_period:
                    duration = stop - start
                    lo, hi = min(start, times[first]) - 1, max(stop, times[right]) + 1
                    local = onsets[(onsets[:, 0] >= lo) & (onsets[:, 0] < hi)]
                    if len(local) < 9:
                        continue
                    reference = 60 / start_bpm
                    baseline = alignment(local, times[left:right+1], bpms[left:right+1], reference)
                    for beats in (1, 2, 3, 4, 6, 8):
                        minimum = max(3, math.floor(duration * low / (60 * beats)))
                        maximum = min(20, math.ceil(duration * high / (60 * beats)), len(local) // 3)
                        for count in range(minimum, maximum + 1):
                            steps = intermediate_bpms(start_bpm, end_bpm, count, beats, duration)
                            if steps is None or (steps[0] - start_bpm) * (end_bpm - start_bpm) <= 0:
                                continue
                            cuts = start + np.r_[0, np.cumsum(60 * beats / steps)]
                            if abs(cuts[-1] - stop) > 0.025:
                                continue
                            midpoints = (cuts[[0, -2]] + cuts[[1, -1]]) / 2
                            observed = bpms[np.searchsorted(times, midpoints, side="right") - 1]
                            endpoints = steps[[0, -1]]
                            observed *= 2 ** np.rint(np.log2(endpoints / observed))
                            if max(abs(observed - endpoints)) > 3:
                                continue
                            starts = np.r_[times[left], cuts[:-1], stop]
                            rates = np.r_[before, steps, after]
                            gain = alignment(local, starts, rates, reference) - baseline
                            if gain > best_gain:
                                best_gain = gain
                                best = [dict(time=t, bpm=b) for t, b in zip(starts[1:], rates[1:])]
    return best


def refit(events, onsets, limits):
    times = np.array([e["time"] for e in events])
    bpms = np.array([e["bpm"] for e in events])
    spans = np.diff(np.r_[times, onsets[-1, 0]])
    stable = np.flatnonzero((spans >= 6) & (spans * bpms / 60 >= 16))
    output = list(events)
    for left, right in reversed(list(zip(stable, stable[1:]))):
        first = left + 1
        if 1 <= right - first <= 12 and 1 < times[right] - times[first] < 35:
            proposal = fit_passage(onsets, times, bpms, left, right, limits)
            if proposal:
                output[first:right+1] = proposal
    return output


def main():
    root = Path(__file__).resolve().parents[1]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", type=Path, required=True)
    parser.add_argument("--out-dir", type=Path, required=True)
    parser.add_argument("--catalog", type=Path, default=root / "benchmark/cases.json")
    parser.add_argument("--decoder", type=Path, default=root / "target/release/examples/experiment_pcm")
    parser.add_argument("--bpm-min", type=float, default=60.0)
    parser.add_argument("--bpm-max", type=float, default=400.0)
    args = parser.parse_args()
    if args.baseline.resolve() == args.out_dir.resolve():
        parser.error("use a separate output directory for candidate maps")
    args.out_dir.mkdir(parents=True, exist_ok=True)
    for case in json.loads(args.catalog.read_text()):
        source = args.baseline / (case["id"] + ".json")
        dest = args.out_dir / source.name
        events = json.loads(source.read_text())["tempo"]
        if len(events) >= 4:
            folder = (root / case["reference"]).parent
            audio, = folder.glob("audio.*")
            raw = subprocess.check_output([args.decoder, audio, "--onsets"])
            onsets = np.fromstring(raw, sep=" ").reshape(-1, 2)
            if len(onsets):
                proposal = refit(events, onsets, (args.bpm_min, args.bpm_max))
                if proposal != events:
                    dest.write_text(json.dumps({"tempo": proposal}))
                    print(case["id"], flush=True)
                    continue
        shutil.copyfile(source, dest)


if __name__ == "__main__":
    main()
