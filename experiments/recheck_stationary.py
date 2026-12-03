"""Try a steady tempo hypothesis against an analyzer map using audio onsets."""

import argparse
import json
import shutil
import subprocess
from pathlib import Path

import numpy as np


WINDOW_SECONDS = 5
MIN_ONSETS = 5


def window_scores(onsets, tempo, reference_period, sigma, subdivisions):
    times, strength = onsets.T
    anchors = np.array([event["time"] for event in tempo])
    periods = 60 / np.array([event["bpm"] for event in tempo])
    active = np.maximum(0, np.searchsorted(anchors, times, side="right") - 1)
    # Give octave-equivalent periods the same grid density in both maps.
    spacing = periods / (subdivisions * np.exp2(np.rint(np.log2(periods / reference_period))))
    phase = (times - anchors[active]) / spacing[active]
    distance = np.abs(phase - np.rint(phase)) * spacing[active]
    kernel = lambda delta: np.exp(-0.5 * (delta / sigma) ** 2)
    chance = kernel(spacing[:, None] * (np.arange(16) + 0.5) / 32).mean(axis=1)[active]
    aligned = (kernel(distance) - chance) / np.maximum(1 - chance, 1e-9)
    window = np.floor(times / WINDOW_SECONDS).astype(int)
    counts = np.bincount(window)
    total = np.bincount(window, weights=strength)
    weighted = np.bincount(window, weights=aligned * strength)
    supported = np.flatnonzero((counts >= MIN_ONSETS) & (total > 0))
    return supported, weighted[supported] / total[supported]


def significant_gain(gain):
    if len(gain) < 2:
        return False
    standard_error = np.std(gain, ddof=1) / np.sqrt(len(gain))
    return gain.mean() > max(1e-9, standard_error)


def prefer_challenger(onsets, primary, challenger, sigma):
    if len(primary["tempo"]) <= 1 or len(challenger["tempo"]) != 1 or not challenger["beats"]:
        return False
    # The independent tracker exports beat phase in the explicit beat list.
    steady = [{"time": challenger["beats"][0], "bpm": challenger["tempo"][0]["bpm"]}]
    period = 60 / steady[0]["bpm"]
    differences = []
    for subdivisions in (1, 4):
        windows, old = window_scores(onsets, primary["tempo"], period, sigma, subdivisions)
        _, new = window_scores(onsets, steady, period, sigma, subdivisions)
        differences.append(new - old)
    beats, subdivisions = differences
    if not significant_gain(beats) or significant_gain(-subdivisions):
        return False
    # Subdivision alignment can be equal for competing beat phases. Treat it
    # as a veto on degradation. Require persistent opposing evidence inside a
    # different-tempo plateau before letting that plateau veto the switch.
    starts = np.array([event["time"] for event in primary["tempo"]])
    ends = np.r_[starts[1:], np.inf]
    bpms = np.array([event["bpm"] for event in primary["tempo"]])
    slower = np.minimum(bpms, steady[0]["bpm"])
    faster = np.maximum(bpms, steady[0]["bpm"])
    different = np.abs(faster - np.rint(faster / slower) * slower) > 1
    left = windows * WINDOW_SECONDS
    active = np.maximum(0, np.searchsorted(starts, left, side="right") - 1)
    inside = (left >= starts[active]) & (left + WINDOW_SECONDS <= ends[active])
    oppose = (beats < -1e-9) & (subdivisions < -1e-9) & inside & different[active]
    return not np.any(
        oppose[1:] & oppose[:-1] & (np.diff(windows) == 1) & (np.diff(active) == 0)
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path.cwd())
    parser.add_argument("--decoder", type=Path, required=True)
    parser.add_argument("--baseline", type=Path, required=True)
    parser.add_argument("--challenger", type=Path, required=True)
    parser.add_argument("--out-dir", type=Path, required=True)
    args = parser.parse_args()
    if args.out_dir.resolve() in {args.baseline.resolve(), args.challenger.resolve()}:
        parser.error("use a separate output directory")
    args.out_dir.mkdir(parents=True, exist_ok=True)
    accepted = 0
    cases = json.loads((args.root / "benchmark/cases.json").read_text())
    for case in cases:
        name = case["id"] + ".json"
        primary_path = args.baseline / name
        challenger_path = args.challenger / name
        primary = json.loads(primary_path.read_text())
        picked = primary_path
        if len(primary["tempo"]) > 1:
            challenger = json.loads(challenger_path.read_text())
            case_directory = (args.root / case["reference"]).parent
            audio = next(case_directory.glob("audio.*"))
            raw = subprocess.check_output([str(args.decoder), str(audio), "--onsets"])
            onsets = np.fromstring(raw, sep=" ").reshape(-1, 2)
            if len(onsets) and prefer_challenger(onsets, primary, challenger, sigma=512 / 44100):
                picked = challenger_path
                accepted += 1
                print(f"{case['id']}  {challenger['tempo'][0]['bpm']:.3f} BPM", flush=True)
        shutil.copyfile(picked, args.out_dir / name)
    print(f"{accepted}/{len(cases)} maps changed")


if __name__ == "__main__":
    main()
