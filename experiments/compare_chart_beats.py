"""Compare two directories of beat predictions at the chart's original metrical level."""

import argparse
import json
from pathlib import Path
from statistics import mean
import subprocess

from artbeat import chart_beats, hits, load_beats


def score(expected, predicted, start, end):
    output = [t for t in predicted if start <= t < end]
    matched = hits(expected, output, 0.025)
    return matched, len(output), 2 * matched / (len(expected) + len(output))


def compare_ramps(audio, decoder, baseline, candidate):
    import numpy as np
    from ramp_scan import passages

    raw = subprocess.check_output([decoder, audio, "--onsets"])
    onsets = np.fromstring(raw, sep=" ").reshape(-1, 2)
    regions = [(run[0][0], run[-1][0]) for run in passages(onsets)]
    def inside(t):
        return any(left <= t < right for left, right in regions)

    beats = sorted([t for t in baseline if not inside(t)] + [t for t in candidate if inside(t)])
    return beats, regions


def main():
    root = Path(__file__).resolve().parents[1]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("catalog", type=Path)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--ramp-decoder", type=Path,
                        help="use candidate beats only in sustained ramps detected from audio")
    args = parser.parse_args()
    print("Chart-level beats, one-to-one within 25 ms, chart evaluation interval")
    print("Case         Reference   Base hit/output    F1   Candidate hit/output    F1")
    scores = []
    for case in json.loads(args.catalog.read_text()):
        name = case["id"]
        reference_path = root / case["reference"]
        reference = json.loads(reference_path.read_text())
        start = max(0, reference["tempo"][0]["time"])
        end = case.get("comparison_end", reference.get("comparison_end"))
        if end is None:
            raise ValueError(f"{name}: supply a comparison_end for this offline comparison")
        if "beats" in reference:
            expected = [t for t in reference["beats"] if start <= t < end]
        else:
            expected = chart_beats(reference["tempo"], start, end)
        if not expected:
            raise ValueError(f"{name}: no reference beats in evaluation interval")
        baseline, candidate = [load_beats(folder / f"{name}.json")
                               for folder in (args.baseline, args.candidate)]
        regions = []
        if args.ramp_decoder:
            candidate, regions = compare_ramps(reference_path.parent / reference["files"]["audio"],
                                                args.ramp_decoder, baseline, candidate)
        a, b = [score(expected, beats, start, end) for beats in (baseline, candidate)]
        scores.append((a[2], b[2]))
        print(f"{name:12} {len(expected):9}   {a[0]:5}/{a[1]:<5}  {a[2]:.3f}"
              f"         {b[0]:5}/{b[1]:<5}  {b[2]:.3f}"
              + "".join(f"  [{left:g}, {right:g}) s" for left, right in regions))
    baseline, candidate = zip(*scores)
    print(f"Mean track F1 ({len(scores)} tracks): {mean(baseline):.3f} -> {mean(candidate):.3f}")
    print(f"Candidate higher: {sum(b > a for a, b in scores)}, "
          f"lower: {sum(b < a for a, b in scores)}, tied: {sum(a == b for a, b in scores)}")


if __name__ == "__main__":
    main()
