"""Score exported tempo maps against Rico Rosenbusch's ARTBeaT beat timestamps."""

import argparse
import json
import math
from pathlib import Path
import subprocess
import tempfile
import zipfile


def chart_beats(events, start, end):
    beats = []
    for i, event in enumerate(events):
        t = event["time"]
        step = 60 / event["bpm"]
        stop = min(end, events[i + 1]["time"] - 0.0011) if i + 1 < len(events) else end
        while t < stop:
            if t >= start:
                beats.append(t)
            t += step
    return beats


def hits(expected, actual, tolerance):
    i = j = count = 0
    while i < len(expected) and j < len(actual):
        delta = actual[j] - expected[i]
        if delta < -tolerance:
            j += 1
        elif delta > tolerance:
            i += 1
        else:
            count += 1
            i += 1
            j += 1
    return count


def load_beats(path):
    beats = json.loads(path.read_text())["beats"]
    if not isinstance(beats, list) or not all(math.isfinite(t) for t in beats):
        raise ValueError(f"{path}: expected finite beat timestamps")
    if any(b <= a for a, b in zip(beats, beats[1:])):
        raise ValueError(f"{path}: expected strictly increasing beat timestamps")
    return beats


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--beats-dir", type=Path, help="score <excerpt>.json external beat timestamps")
    parser.add_argument("--analyzer", type=Path,
                        default=Path(__file__).resolve().parents[1] / "target/release/timing-analyzer")
    args = parser.parse_args()
    tolerance = 0.025
    scores = []
    method = "external beat timestamps" if args.beats_dir else "automatic BPM range"
    print(f"ARTBeaT | {method} | one-to-one beats within 25 ms | original metrical level")
    print("Case                                   Hits  Reference  Output      F1")
    with zipfile.ZipFile(args.archive) as archive, tempfile.TemporaryDirectory() as folder:
        for audio in sorted(n for n in archive.namelist()
                            if n.startswith("ARTBeaT_Dataset/Audio/") and n.endswith(".wav")):
            case = Path(audio).stem
            labels = f"ARTBeaT_Dataset/Annotations/gt_csv/{case}_gt.csv"
            expected = [float(t) for t in archive.read(labels).splitlines() if t.strip()]
            start, end = expected[0] - tolerance, expected[-1] + tolerance + 1e-9
            if args.beats_dir:
                beats = load_beats(args.beats_dir / f"{case}.json")
                actual = [t for t in beats if start <= t < end]
            else:
                wav = Path(folder) / "audio.wav"
                wav.write_bytes(archive.read(audio))
                data = subprocess.check_output([args.analyzer, "--auto-range", wav])
                actual = chart_beats(json.loads(data)["tempo"], start, end)
            matched = hits(expected, actual, tolerance)
            f1 = 2 * matched / (len(actual) + len(expected))
            scores.append(f1)
            print(f"{case:38} {matched:4}  {len(expected):9}  {len(actual):6}  {f1:6.3f}")
    print(f"Mean track F1 ({len(scores)} excerpts): {sum(scores) / len(scores):.3f}")


if __name__ == "__main__":
    main()
