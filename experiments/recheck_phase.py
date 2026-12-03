"""Compare the two half-beat phases of a single-tempo timing map using audio."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import shutil
import subprocess

import numpy as np


FRAME_RATE = 100
BAND_EDGES_HZ = np.array([20, 55, 110, 220, 440, 880, 1760, 3500, 5000])
BEATS_PER_WINDOW = 32


def spectral_features(audio, decoder):
    pcm = subprocess.check_output([decoder, audio])
    rate = int.from_bytes(pcm[:4], "little")
    samples = np.frombuffer(pcm, "<f4", offset=4)
    duration = len(samples) / rate
    down = max(1, rate // 11025)
    signal = samples[:len(samples) // down * down].reshape(-1, down).mean(axis=1)
    rate /= down
    size = 768
    window = np.hanning(size).astype("f")
    centers = np.rint(np.arange(int(duration * FRAME_RATE)) * rate / FRAME_RATE).astype(int)
    frames = np.lib.stride_tricks.sliding_window_view(np.pad(signal, size // 2), size)
    edges = np.searchsorted(np.fft.rfftfreq(size, 1 / rate), BAND_EDGES_HZ)
    previous = np.zeros(size // 2 + 1)
    bands, profiles = [], []
    for chunk in np.array_split(centers, max(1, len(centers) // 2048)):
        magnitude = np.abs(np.fft.rfft(frames[chunk] * window)).astype("f")
        compressed = np.sqrt(magnitude)
        flux = np.maximum(0, np.diff(compressed, axis=0, prepend=previous[None, :]))
        previous = compressed[-1]
        bands.append(np.add.reduceat(flux, edges, axis=1)[:, :-1])
        profiles.append(np.log1p(magnitude[:, edges[2]:edges[6]]))

    # Compare the spectral shape of sustained sound on each side of a frame.
    # Skip the frames right around the center to reduce the effect of a hit.
    spectrum = np.vstack(profiles)
    prefix = np.pad(spectrum.cumsum(axis=0), ((1, 0), (0, 0)))
    indices = np.arange(len(spectrum))

    def average(begin, end):
        left = (indices + begin).clip(0, len(spectrum))
        right = (indices + end).clip(0, len(spectrum))
        return (prefix[right] - prefix[left]) / np.maximum(1, right - left)[:, None]

    before = average(-16, -3)
    after = average(3, 16)
    norms = np.linalg.norm(before, axis=1) * np.linalg.norm(after, axis=1)
    similarity = (before * after).sum(axis=1) / np.maximum(norms, 0.01)
    novelty = np.where(norms > 0.01, (1 - similarity).clip(0, None), 0)
    return np.column_stack((np.vstack(bands), novelty))


def phase_votes(features, phase, period):
    frames_per_window = max(1, round(BEATS_PER_WINDOW * period * FRAME_RATE))
    if len(features) < 2 * frames_per_window:
        return np.zeros(features.shape[1], dtype=bool)
    stop = len(features) // frames_per_window * frames_per_window
    features = features[:stop].reshape(-1, frames_per_window, features.shape[1])
    turns = (np.arange(stop) / FRAME_RATE - phase) / period

    def score(offset):
        shifted = turns - offset
        distance = np.abs(shifted - np.rint(shifted)) * period
        weights = np.exp(-0.5 * (distance / 0.021) ** 2)
        return np.einsum("wnf,wn->wf", features, weights.reshape(-1, frames_per_window))

    current, alternate = score(0), score(0.5)
    total = current + alternate
    active = (total > 0.1 * np.median(total, axis=0)) & (total > 1e-6)
    contrast = (alternate - current) / np.maximum(total, 1e-6)
    supports = []
    for values, mask in zip(contrast.T, active.T):
        visible = values[mask]
        supports.append(
            len(visible) >= 2
            and np.count_nonzero(visible > 0) > len(visible) / 2
            and visible.mean() > visible.std(ddof=1) / np.sqrt(len(visible))
        )
    return np.array(supports)


def recheck(case, args):
    name = case["id"] + ".json"
    original = args.baseline / name
    destination = args.out_dir / name
    result = json.loads(original.read_text())
    if len(result["tempo"]) == 1:
        segment = result["tempo"][0]
        period = 60 / segment["bpm"]
        folder = (args.root / case["reference"]).parent
        audio, = sorted(folder.glob("audio.*"))
        bands = phase_votes(spectral_features(audio, args.decoder), segment["time"], period)
        # A consistent change in spectral shape needs corroboration from at
        # least two bands above 110 Hz, outside the lowest kick/bass bands.
        if bands[-1] and np.count_nonzero(bands[2:-1]) >= 2:
            segment["time"] = (segment["time"] + 0.5 * period) % period
            result.pop("beats", None)
            destination.write_text(json.dumps(result))
            return case["id"], segment["time"]
    shutil.copyfile(original, destination)
    return None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument("--decoder", type=Path, required=True)
    parser.add_argument("--baseline", type=Path, required=True)
    parser.add_argument("--out-dir", type=Path, required=True)
    args = parser.parse_args()
    if args.baseline.resolve() == args.out_dir.resolve():
        parser.error("use a separate output directory")
    args.out_dir.mkdir(parents=True, exist_ok=True)
    args.decoder = args.decoder.resolve()
    cases = json.loads((args.root / "benchmark/cases.json").read_text())
    with ThreadPoolExecutor(max_workers=4) as pool:
        changes = [result for result in pool.map(lambda case: recheck(case, args), cases) if result]
    for case, phase in changes:
        print(f"{case}: alternate phase at {phase:.6f}s")
    print(f"{len(changes)}/{len(cases)} maps shifted")


if __name__ == "__main__":
    main()
