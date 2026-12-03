"""Fit a piecewise-linear beat timeline with knots restricted to observed beats.

Pass beat JSON files, or use --reference-catalog for a chart-derived diagnostic.
Each line interpolates its endpoints; unlike CPOP, knot heights are fixed.
"""

import argparse
import json
from pathlib import Path

import numpy as np

from artbeat import chart_beats, load_beats


def fit(beats, scale_ms=25):
    t = np.asarray(beats, dtype=float)
    if len(t) < 2 or np.any(np.diff(t) <= 0):
        raise ValueError("at least two increasing beats required")
    t = t - t[0]
    k = np.arange(len(t))
    sums = [np.r_[0.0, np.cumsum(v)] for v in (t, t * t, k * t)]
    # An extra knot must reduce squared error by this amount.
    penalty = (scale_ms / 1000) ** 2 * np.log(len(t))
    best = np.zeros(len(t))
    parent = np.zeros(len(t), dtype=int)
    for end in range(1, len(t)):
        start = k[:end]
        span = end - start
        slope = (t[end] - t[start]) / span
        # Sum squared errors from the interpolating line. Center the time
        # and index at the left knot; endpoints have zero residual.
        st, stt, skt = [s[end + 1] - s[start] for s in sums]
        count = span + 1
        index_sum = span * count / 2
        centered_tt = stt - 2 * t[start] * st + count * t[start] ** 2
        centered_kt = skt - start * st - t[start] * index_sum
        index_sq = index_sum * (2 * span + 1) / 3
        error = centered_tt - 2 * slope * centered_kt + slope ** 2 * index_sq
        cost = best[:end] + np.maximum(error, 0) + penalty
        parent[end] = cost.argmin()
        best[end] = cost[parent[end]]

    events = []
    right = len(t) - 1
    while right:
        left = parent[right]
        period = (t[right] - t[left]) / (right - left)
        events.append({"time": beats[left], "bpm": 60 / period})
        right = left
    return events[::-1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("inputs", nargs="*", type=Path)
    parser.add_argument("--reference-catalog", type=Path)
    parser.add_argument("--out-dir", required=True, type=Path)
    parser.add_argument("--scale-ms", default=25, type=float, help="residual scale for the knot penalty")
    args = parser.parse_args()
    if not np.isfinite(args.scale_ms) or args.scale_ms <= 0:
        parser.error("--scale-ms must be positive and finite")
    if bool(args.inputs) == bool(args.reference_catalog):
        parser.error("provide either beat files or a reference catalog")
    args.out_dir.mkdir(parents=True, exist_ok=True)
    if args.reference_catalog:
        root = Path(__file__).resolve().parents[1]
        for case in json.loads(args.reference_catalog.read_text()):
            ref = json.loads((root / case["reference"]).read_text())
            start = max(0, ref["tempo"][0]["time"])
            end = case.get("comparison_end", ref.get("comparison_end"))
            beats = ([t for t in ref["beats"] if start <= t < end] if "beats" in ref
                     else chart_beats(ref["tempo"], start, end))
            (args.out_dir / (case["id"] + ".json")).write_text(
                json.dumps({"tempo": fit(beats, args.scale_ms)}))
    else:
        for path in args.inputs:
            events = fit(load_beats(path), args.scale_ms)
            (args.out_dir / path.name).write_text(json.dumps({"tempo": events}))


if __name__ == "__main__":
    main()
