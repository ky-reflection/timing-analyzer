"""Build a bench_audio catalog to compare a recording with gain, padding and rate changes."""

import argparse
import json
from pathlib import Path
import subprocess
import wave

import numpy as np


def variants(case, root, decoder, out_dir):
    path = root / case["reference"]
    reference = json.loads(path.read_text())
    raw = subprocess.check_output([decoder, path.parent / reference["files"]["audio"]])
    rate = int.from_bytes(raw[:4], "little")
    original = np.frombuffer(raw, "<f4", offset=4)
    other_rate = 48000 if rate != 48000 else 44100
    for label, gain, pad, sample_rate in [
        ("pcm16", 1, 0, rate), ("gain", 0.5, 0, rate),
        ("pad", 1, 0.35, rate), ("resample", 1, 0, other_rate),
    ]:
        folder = out_dir / f"{case['id']}-{label}"
        folder.mkdir(parents=True, exist_ok=True)
        samples = original.astype(np.float64, copy=False)
        if rate != sample_rate:
            positions = np.arange(int(len(samples) * sample_rate / rate)) * rate / sample_rate
            samples = np.interp(positions, np.arange(len(samples)), samples)
        padding = round(pad * sample_rate)
        shift = padding / sample_rate
        with wave.open(str(folder / "audio.wav"), "wb") as output:
            output.setparams((1, 2, sample_rate, 0, "NONE", ""))
            output.writeframesraw(bytes(2 * padding))
            pcm = np.clip(np.rint(samples * (32767 * gain)), -32768, 32767).astype("<i2")
            output.writeframes(pcm.tobytes())
        expected = {
            "files": {"audio": "audio.wav"},
            "tempo": [dict(event, time=event["time"] + shift) for event in reference["tempo"]],
        }
        if reference.get("beats") is not None:
            expected["beats"] = [time + shift for time in reference["beats"]]
        end = case.get("comparison_end")
        if end is None:
            end = reference.get("comparison_end")
        if end is not None:
            expected["comparison_end"] = end + shift
        ref_path = folder / "expected.json"
        ref_path.write_text(json.dumps(expected))
        yield {"id": folder.name, "group": case["group"], "reference": str(ref_path.resolve())}


def main():
    root = Path(__file__).resolve().parents[1]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("ids", nargs="+")
    parser.add_argument("--catalog", type=Path, default=root / "benchmark/cases.json")
    parser.add_argument("--decoder", type=Path, default=root / "target/release/examples/experiment_pcm")
    parser.add_argument("--out-dir", type=Path, required=True)
    args = parser.parse_args()
    catalog = {case["id"]: case for case in json.loads(args.catalog.read_text())}
    missing = sorted(set(args.ids) - catalog.keys())
    if missing:
        parser.error("unknown case IDs: " + ", ".join(missing))
    cases = [item for name in dict.fromkeys(args.ids)
             for item in variants(catalog[name], root, args.decoder, args.out_dir)]
    path = args.out_dir / "cases.json"
    path.write_text(json.dumps(cases, indent=2) + "\n")
    print(path)


if __name__ == "__main__":
    main()
