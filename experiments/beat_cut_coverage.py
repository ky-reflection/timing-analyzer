"""Count chart tempo cuts reachable by a solver restricted to beat or half-beat positions."""

import argparse
import json
import math
from pathlib import Path

from artbeat import chart_beats, hits, load_beats


def tempo_cuts(events, start, end, harmonic_tolerance):
    cuts = []
    for left, right in zip(events, events[1:]):
        slow, fast = sorted((left["bpm"], right["bpm"]))
        multiple = math.floor(fast / slow + 0.5)
        if multiple > 1 and abs(fast - multiple * slow) <= harmonic_tolerance:
            continue
        if fast - slow > 1e-6 and start < right["time"] < end:
            cuts.append(right["time"])
    return cuts


def coverage(cuts, beats, start, end):
    half_grid = sorted(beats + [(a + b) / 2 for a, b in zip(beats, beats[1:])])
    return [hits(cuts, [t for t in grid if start <= t < end], 0.025)
            for grid in (beats, half_grid)]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("catalog", type=Path)
    parser.add_argument("predictions", nargs="+", type=Path,
                        help="directories containing exported <case>.json beat timestamps")
    parser.add_argument("--map-dir", type=Path, help="also compare selected tempo-cut times")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    names = ["reference"] + [p.name for p in args.predictions]
    print("Eligible chart cuts | one-to-one within 25 ms | positions only")
    print("Case         Cuts   " + "  ".join(f"{name} (beat/+half)" for name in names)
          + ("  selected (near/output)" if args.map_dir else ""))
    totals = [0] * (1 + 2 * len(names) + (2 if args.map_dir else 0))
    for case in json.loads(args.catalog.read_text()):
        ref = json.loads((root / case["reference"]).read_text())
        events = ref["tempo"]
        start = max(0, events[0]["time"])
        end = case.get("comparison_end", ref.get("comparison_end"))
        if end is None:
            raise ValueError(f"{case['id']}: comparison_end required")
        cuts = tempo_cuts(events, start, end, 0.01)
        if not cuts and not args.map_dir:
            continue
        expected = ref["beats"] if "beats" in ref else chart_beats(events, start, end)
        grids = [expected] + [load_beats(p / (case["id"] + ".json")) for p in args.predictions]
        row = [len(cuts)]
        for beats in grids:
            row.extend(coverage(cuts, beats, start, end))
        if args.map_dir:
            predicted = json.loads((args.map_dir / (case["id"] + ".json")).read_text())
            selected = tempo_cuts(predicted["tempo"], start, end, 1)
            row.extend((hits(cuts, selected, 0.025), len(selected)))
        totals = [a + b for a, b in zip(totals, row)]
        print(case["id"].ljust(12), *row, sep="\t")
    print("Total".ljust(12), *totals, sep="\t")


if __name__ == "__main__":
    main()
