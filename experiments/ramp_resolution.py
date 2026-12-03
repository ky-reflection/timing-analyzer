"""Compare discrete representations of a measured tempo ramp against audio onsets.

Use a local tempo estimate and a known search interval. All cadences are scored
on one continuous beat axis, including changes that happen between full beats.
"""
import argparse
from pathlib import Path
import subprocess

import numpy as np


def fit(onsets, starts, initial, rate, cadence, end):
    increment = round(rate * cadence)
    if not increment or abs(increment / cadence - rate) > 1e-8:
        return None
    limit = 400 if increment > 0 else 35
    bpms = np.arange(initial + increment, limit + np.sign(increment), increment)
    if not len(bpms):
        return None
    elapsed = np.r_[0.0, np.cumsum(60 * cadence / bpms)]
    times, strength = onsets.T
    best = None
    for start in starts:
        if start + elapsed[-1] < end:
            continue
        active = np.clip(np.searchsorted(elapsed, times - start, side="right") - 1,
                         0, len(bpms) - 1)
        position = active * cadence + (times - start - elapsed[active]) * bpms[active] / 60
        before = times < start
        position[before] = (times[before] - start) * initial / 60
        period = 60 / np.where(before, initial, bpms[active])
        for phase in np.arange(12) / 12:
            score = 0.0
            for subdivision, weight in [(1, 0.4), (2, 0.35), (4, 0.25)]:
                turns = (position - phase) * subdivision
                error = (turns - np.rint(turns)) * period / subdivision
                chance = np.minimum(1.0, 2.5066 * 0.012 * subdivision / period)
                score += weight * (strength @ (np.exp(-0.5 * (error / 0.012) ** 2) - chance))
            if best is None or score > best[0]:
                best = score, start, phase
    if best is not None:
        return best[0] / strength.sum(), best[1], best[2]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("audio", type=Path)
    parser.add_argument("--window", nargs=2, type=float, required=True, metavar=("BEGIN", "END"))
    parser.add_argument("--start-range", nargs=2, type=float, required=True, metavar=("LOW", "HIGH"))
    parser.add_argument("--bpm", type=float, required=True)
    parser.add_argument("--change-per-beat", type=float, required=True)
    parser.add_argument("--cadences", nargs="+", type=float, default=[1/6, 1/3, 0.5, 1, 2])
    parser.add_argument("--decoder", type=Path, default=Path(__file__).resolve().parents[1] /
                        "target/release/examples/experiment_pcm")
    args = parser.parse_args()
    begin, end = args.window
    low, high = args.start_range
    if not (0 <= begin <= low < high <= end and 35 <= args.bpm <= 400
            and np.isfinite(end) and np.isfinite(args.change_per_beat) and args.change_per_beat != 0
            and all(np.isfinite(c) and c > 0 for c in args.cadences)):
        parser.error("use a nonzero tempo change, positive cadences, and a start range inside the window")
    data = subprocess.check_output([args.decoder, args.audio, "--onsets"])
    onsets = np.fromstring(data, sep=" ").reshape(-1, 2)
    local = onsets[(onsets[:, 0] >= begin) & (onsets[:, 0] < end)]
    if not len(local) or local[:, 1].sum() <= 0:
        parser.error("the scoring window has no measurable onsets")
    print("beats/step   alignment   start (s)   phase (beats)")
    starts = np.arange(low, high, 0.002)
    found = False
    for cadence in args.cadences:
        result = fit(local, starts, args.bpm, args.change_per_beat, cadence, end)
        if result is not None:
            found = True
            score, start, phase = result
            print(f"{cadence:10.4f}   {score:9.5f}   {start:9.3f}   {phase:13.4f}")

    if not found:
        parser.error("no integer-step candidate in the 35–400 BPM range covers the scoring window")


if __name__ == "__main__":
    main()
