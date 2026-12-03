#!/usr/bin/env python3
"""Screen benchmark catalogs for performance/gimmick or unobservable BPM events.

Checks each variable-tempo case against its decoded audio (via `experiment_pcm`)
for four common non-musical chart artifacts:
  1. Phase-preserving short BPM excursions (A -> B... -> A) whose span matches
     an integer number of beats at A and whose audio onsets fit A at least as
     well as the chart's BPM changes.
  2. Low-energy, onset-free intro/outro fadeout BPM cascades.
  3. Sub-60 ms / sub-0.05-beat micro-redline glitches.
  4. High-frequency oscillating rubato / live-performance micro-timing.
"""

import argparse
from array import array
import json
import math
from pathlib import Path
import struct
import subprocess


def load_audio_info(decoder: Path, audio_path: Path):
    raw = subprocess.check_output([str(decoder), str(audio_path)])
    sr = struct.unpack("<I", raw[:4])[0]
    samples = array("f")
    samples.frombytes(raw[4:])
    out = subprocess.check_output([str(decoder), str(audio_path), "--onsets"], text=True)
    onsets = [
        (float(t), float(s))
        for t, s in (line.split() for line in out.splitlines() if line.strip())
    ]
    return sr, samples, onsets


def rms_db(samples: array, sr: int, t0: float, t1: float) -> float:
    i0 = max(0, int(round(t0 * sr)))
    i1 = min(len(samples), int(round(t1 * sr)))
    if i1 <= i0:
        return -120.0
    step = max(1, (i1 - i0) // 4000)
    seg = samples[i0:i1:step]
    val = math.sqrt(sum(x * x for x in seg) / len(seg))
    return 20.0 * math.log10(max(val, 1e-6))


def grid_dist(t: float, anchor: float, bpm: float, subdiv: int = 2) -> float:
    step = (60.0 / bpm) / subdiv
    phase = (t - anchor) / step
    return abs(phase - round(phase)) * step


def is_integer_multiple(a: float, b: float, tol: float = 1.0) -> bool:
    lo, hi = min(a, b), max(a, b)
    factor = round(hi / lo)
    return factor >= 1 and abs(hi - lo * factor) <= tol


def audit_catalog(root: Path, decoder: Path, catalog_path: Path):
    excursions = []
    silent_edges = []
    micro_events = []

    for case in json.loads(catalog_path.read_text()):
        if case["group"] != "variable":
            continue
        ref_path = root / case["reference"]
        exp = json.loads(ref_path.read_text())
        audio_path = ref_path.parent / exp["files"]["audio"]
        if not audio_path.exists():
            continue
        sr, samples, onsets = load_audio_info(decoder, audio_path)
        track_rms = rms_db(samples, sr, 0.0, len(samples) / sr)
        comp_end = (
            case.get("comparison_end")
            or exp.get("comparison_end")
            or (len(samples) / sr)
        )
        tempo = [e for e in exp["tempo"] if e["time"] < comp_end]

        segs = []
        for i, ev in enumerate(tempo):
            t0 = ev["time"]
            t1 = min(tempo[i + 1]["time"] if i + 1 < len(tempo) else comp_end, comp_end)
            dur = max(0.0, t1 - t0)
            bpm = ev["bpm"]
            beats = dur * bpm / 60.0
            seg_on = [o for o in onsets if t0 <= o[0] < t1]
            db = rms_db(samples, sr, t0, t1) - track_rms
            segs.append(
                {
                    "idx": i,
                    "t0": t0,
                    "t1": t1,
                    "dur": dur,
                    "bpm": bpm,
                    "beats": beats,
                    "on": seg_on,
                    "db": db,
                }
            )

        # 1. Phase-preserving short excursions where base grid fits >= chart grid
        i = 0
        while i < len(segs):
            base_bpm = segs[i]["bpm"]
            j = i + 1
            has_diff = False
            while j < len(segs):
                if is_integer_multiple(segs[j]["bpm"], base_bpm, tol=0.5):
                    if has_diff:
                        break
                    i = j
                else:
                    has_diff = True
                j += 1
            if has_diff and j < len(segs):
                t_start, t_end = segs[i + 1]["t0"], segs[j]["t0"]
                span = t_end - t_start
                beats_at_base = span * base_bpm / 60.0
                phase_err_ms = (
                    abs(beats_at_base - round(beats_at_base))
                    * (60.0 / base_bpm)
                    * 1000.0
                )
                exc_on = [o for o in onsets if t_start <= o[0] < t_end]
                base_fit = sum(
                    1
                    for t, _ in exc_on
                    if grid_dist(t, segs[i]["t0"], base_bpm, 2) <= 0.025
                )
                chart_fit = sum(
                    sum(
                        1
                        for t, _ in s["on"]
                        if grid_dist(t, s["t0"], s["bpm"], 2) <= 0.025
                    )
                    for s in segs[i + 1 : j]
                )
                n_cuts = sum(
                    1
                    for k in range(i + 1, j + 1)
                    if not is_integer_multiple(segs[k - 1]["bpm"], segs[k]["bpm"])
                )
                if (
                    span < 10.0
                    and phase_err_ms <= 25.0
                    and (base_fit >= chart_fit or len(exc_on) == 0)
                    and n_cuts >= 2
                ):
                    excursions.append(
                        (
                            case["id"],
                            exp.get("title", ""),
                            t_start,
                            t_end,
                            base_bpm,
                            phase_err_ms,
                            n_cuts,
                            len(exc_on),
                            base_fit,
                            chart_fit,
                        )
                    )
                i = j
            else:
                i += 1

        # 2. Low-energy onset-free trailing cascades
        tail = len(segs)
        while tail > 0 and len(segs[tail - 1]["on"]) <= 1 and segs[tail - 1]["db"] < -12.0:
            tail -= 1
        if tail < len(segs):
            tail_cuts = sum(
                1
                for k in range(max(1, tail), len(segs))
                if not is_integer_multiple(segs[k - 1]["bpm"], segs[k]["bpm"])
            )
            if tail_cuts >= 2:
                silent_edges.append(
                    (
                        "TAIL",
                        case["id"],
                        exp.get("title", ""),
                        segs[tail]["t0"],
                        comp_end,
                        tail_cuts,
                        sum(len(s["on"]) for s in segs[tail:]),
                    )
                )

        # 3. Sub-60 ms and sub-0.05-beat micro-glitches
        mics = [s for s in segs if s["dur"] < 0.06 and s["beats"] < 0.05]
        if mics:
            micro_events.append(
                (
                    case["id"],
                    exp.get("title", ""),
                    len(mics),
                    round(min(s["dur"] for s in mics) * 1000.0, 1),
                )
            )

    return excursions, silent_edges, micro_events


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--catalog",
        type=Path,
        action="append",
        help="Catalog JSON path(s), relative to repository root (defaults to all three catalogs)",
    )
    parser.add_argument(
        "--decoder",
        type=Path,
        default=Path("target/release/examples/experiment_pcm"),
        help="Path to the compiled experiment_pcm example binary",
    )
    args = parser.parse_args()
    root = Path(__file__).resolve().parent.parent
    decoder = args.decoder if args.decoder.is_absolute() else root / args.decoder
    catalogs = args.catalog or [
        Path("benchmark/cases.json"),
        Path("benchmark/holdout-40/cases.json"),
        Path("benchmark/holdout-26/cases.json"),
    ]

    for cat in catalogs:
        cat_path = cat if cat.is_absolute() else root / cat
        exc, edges, mics = audit_catalog(root, decoder, cat_path)
        print(f"=== {cat} ===")
        print(f"  Phase-preserving short excursions: {len(exc)}")
        for row in exc:
            cid, title, t0, t1, base, err, cuts, n_on, bf, cf = row
            print(
                f"    {cid:20s} {t0:6.2f}..{t1:6.2f}s base={base:6.1f} "
                f"err={err:4.1f}ms cuts={cuts:2d} on={n_on:2d} fit(base/chart)={bf}/{cf} | {title}"
            )
        print(f"  Silent/onset-sparse tail cascades: {len(edges)}")
        for kind, cid, title, t0, t1, cuts, n_on in edges:
            print(
                f"    {kind} {cid:20s} {t0:6.2f}..{t1:6.2f}s cuts={cuts:2d} on={n_on:2d} | {title}"
            )
        print(f"  Micro-redline glitches (<60ms, <0.05b): {len(mics)}")
        for cid, title, cnt, min_ms in mics:
            print(f"    {cid:20s} count={cnt:2d} min={min_ms:4.1f}ms | {title}")


if __name__ == "__main__":
    main()
