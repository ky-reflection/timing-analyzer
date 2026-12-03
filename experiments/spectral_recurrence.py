"""Estimate tempo from the time between similar-sounding attacks.

The sparse recurrence matrix uses up to twelve timbre neighbours per attack in
the next eight seconds. Unlike a broadband onset histogram, two onsets need
similar spectral attacks to contribute a strong vote for their separation.
Inspired by Antonopoulos et al., "Self-Similarity Analysis Applied on Tempo
Induction from Music Recordings" (2007), https://cgi.di.uoa.gr/~jantonop/tempo.htm
"""

import argparse
import csv
import json
import subprocess
import time
from pathlib import Path

import numpy as np


FRAME_RATE = 200
MAX_PAIR_SECONDS = 8.0
MAX_LAG_MS = int(MAX_PAIR_SECONDS * 1000)
CANDIDATE_BPMS = np.arange(60.0, 300.01, 0.2)
MULTIPLES = np.arange(1, 41)
PERIOD_MULTIPLES_MS = 60000 * MULTIPLES / CANDIDATE_BPMS[:, None]
VOTE_WEIGHTS = (PERIOD_MULTIPLES_MS < MAX_LAG_MS) / np.sqrt(MULTIPLES)
LAG_INDEX = np.rint(np.minimum(PERIOD_MULTIPLES_MS, MAX_LAG_MS)).astype(int)
SMOOTH_KERNEL = np.exp(-0.5 * (np.arange(-23, 24) / 7) ** 2)


def landmarks(audio, decoder):
    """Return onset times, salience and unit-length spectral fingerprints."""
    raw = subprocess.check_output([decoder, audio])
    if len(raw) <= 4 or len(raw) % 4:
        raise ValueError(f"empty or invalid decoder output for {audio}")
    source_rate = int.from_bytes(raw[:4], "little")
    if source_rate <= 0:
        raise ValueError(f"invalid sample rate for {audio}")
    samples = np.frombuffer(raw, "<f4", offset=4)
    duration = len(samples) / source_rate

    # Box-filter decimation, with frame centers placed on the source clock.
    down = max(1, int(source_rate / 10000))
    downsampled = samples[:len(samples) // down * down].reshape(-1, down).mean(axis=1)
    rate = source_rate / down
    frame_size = int(0.04 * rate) // 2 * 2
    starts = np.rint(np.arange(0, duration, 1 / FRAME_RATE) * rate).astype(int)
    padded = np.pad(downsampled, (frame_size // 2, frame_size))
    freqs = np.fft.rfftfreq(frame_size, 1 / rate)
    edges = np.unique(np.searchsorted(freqs, np.geomspace(40, min(5000, rate / 2 - 1), 23)))
    window = np.hanning(frame_size).astype("f")
    blocks = []
    for chunk in np.array_split(starts, max(1, len(starts) // 2048)):
        frames = padded[chunk[:, None] + np.arange(frame_size)]
        magnitude = np.abs(np.fft.rfft(frames * window, axis=1)).astype("f")
        bands = np.add.reduceat(magnitude, edges, axis=1)[:, :-1] / np.diff(edges)
        blocks.append(np.log1p(6 * bands))
    spectrum = np.vstack(blocks)
    attack = np.maximum(0, spectrum - np.roll(spectrum, 2, axis=0))
    attack[:2] = 0
    attack /= np.maximum(0.09, np.quantile(attack, 0.90, axis=0))
    strength = np.mean(np.minimum(attack, 8), axis=1)
    # Explicit padding preserves the number of frames for very short clips.
    floor = np.convolve(np.pad(strength, (24, 24)), np.ones(49) / 49, mode="valid")
    peaks = np.flatnonzero((strength >= np.roll(strength, 1))
                           & (strength > np.roll(strength, -1))
                           & (strength > floor * 1.18 + 0.04))

    # Suppress nearby peaks, then interpolate the strongest frame coordinate.
    keep = np.ones(len(peaks), bool)
    for i in np.argsort(-strength[peaks]):
        if keep[i]:
            left, right = np.searchsorted(peaks, [peaks[i] - 7, peaks[i] + 8])
            keep[left:right] = False
            keep[i] = True
    peaks = peaks[keep]
    peaks = peaks[(peaks > 1) & (peaks + 2 < len(strength))]
    before, middle, after = strength[peaks - 1], strength[peaks], strength[peaks + 1]
    shift = np.clip(0.5 * (before - after) / (before - 2 * middle + after - 1e-9), -0.5, 0.5)
    times = (peaks + shift) / FRAME_RATE
    growth = np.maximum(0, spectrum[peaks + 2] - spectrum[np.maximum(peaks - 4, 0)])
    fingerprints = np.hstack([attack[peaks], attack[peaks + 2], growth])
    fingerprints /= np.maximum(1e-8, np.linalg.norm(fingerprints, axis=1)[:, None])
    return duration, times, strength[peaks], fingerprints


def recurrent_pairs(times, strengths, fingerprints):
    centers, lags, weights = [], [], []
    for i, onset in enumerate(times):
        first, last = np.searchsorted(times, [onset + 0.13, onset + MAX_PAIR_SECONDS])
        if last <= first:
            continue
        cosine = fingerprints[first:last] @ fingerprints[i]
        selected = np.argsort(cosine)[-12:] + first
        interval = times[selected] - onset
        centers.extend(onset + 0.5 * interval)
        lags.extend(np.rint(1000 * interval).astype(int))
        similarity = (fingerprints[selected] @ fingerprints[i]).clip(0, 1)
        weights.extend(similarity ** 8 * np.sqrt(strengths[i] * strengths[selected]))
    return np.asarray(centers), np.asarray(lags, int), np.asarray(weights)


def tempo_scores(lags, weights):
    histogram = np.bincount(lags, weights, minlength=MAX_LAG_MS + 1)
    smooth = np.convolve(histogram, SMOOTH_KERNEL, mode="same")
    background = np.convolve(smooth, np.ones(81) / 81, mode="same")
    return ((smooth - background)[LAG_INDEX] * VOTE_WEIGHTS).sum(axis=1) / VOTE_WEIGHTS.sum(axis=1)


def infer_sections(duration, centers, lags, weights, global_only):
    global_bpm = CANDIDATE_BPMS[tempo_scores(lags, weights).argmax()]
    if global_only:
        return [(0.0, duration, global_bpm)]

    grid = np.arange(0, duration + 1, 1.0)
    local = []
    prior = np.exp(-0.5 * (np.log2(CANDIDATE_BPMS / global_bpm) / 0.33) ** 2)
    for center in grid:
        active = np.abs(centers - center) < 6
        scores = tempo_scores(lags[active], weights[active])
        local.append(CANDIDATE_BPMS[np.argmax(scores + 0.18 * scores.max() * prior)])
    local = np.asarray(local)
    folded = local * 2 ** np.rint(np.log2(global_bpm / local))
    padded = np.pad(folded, (2, 2), mode="edge")
    folded = np.median(np.lib.stride_tricks.sliding_window_view(padded, 5), axis=1)

    bounds = [0]
    for i in range(4, len(folded) - 3):
        if i - bounds[-1] < 5:
            continue
        before = np.median(folded[max(bounds[-1], i - 4):i])
        after = np.median(folded[i:i + 4])
        if abs(np.log2(after / before)) > 0.045 and abs(np.log2(folded[i] / before)) > 0.027:
            bounds.append(i)
    bounds.append(len(folded))
    sections = []
    for a, b in zip(bounds, bounds[1:]):
        left = max(0, grid[a] - 0.5)
        right = duration if b == len(folded) else grid[b] - 0.5
        active = (centers >= left) & (centers < right)
        scores = tempo_scores(lags[active], weights[active])
        near = np.abs(np.log2(CANDIDATE_BPMS / np.median(folded[a:b]))) < 0.045
        if near.any():
            scores = np.where(near, scores, -np.inf)
        sections.append((left, right, CANDIDATE_BPMS[scores.argmax()]))
    return sections


def fit_grid(times, strengths, left, right, bpm):
    """Refine BPM and phase jointly using a circular onset histogram."""
    active = (times >= left) & (times < right)
    positions = times[active] - left
    weights = strengths[active]
    if not len(positions):
        return bpm, left
    step = max(0.008, min(0.06, 1 / max(right - left, 1)))
    candidates = np.arange(bpm * 0.995, bpm * 1.005, step)
    best_score, best_bpm, phase = -1, bpm, 0
    for chunk in np.array_split(candidates, max(1, len(candidates) // 32)):
        cycles = positions[None, :] * chunk[:, None] / 60
        labels = np.floor((cycles % 1) * 48).astype(int) + 48 * np.arange(len(chunk))[:, None]
        votes = np.bincount(labels.ravel(), np.broadcast_to(weights, labels.shape).ravel(),
                            minlength=48 * len(chunk)).reshape(-1, 48)
        votes = (votes + 0.78 * (np.roll(votes, 1, 1) + np.roll(votes, -1, 1))
                 + 0.36 * (np.roll(votes, 2, 1) + np.roll(votes, -2, 1)))
        i, j = np.unravel_index(votes.argmax(), votes.shape)
        if votes[i, j] > best_score:
            best_score, best_bpm, phase = votes[i, j], chunk[i], (j + 0.5) / 48
    return best_bpm, left + 60 * phase / best_bpm


def predict(audio, decoder, global_only):
    duration, times, strengths, fingerprints = landmarks(audio, decoder)
    if len(times) < 3:
        return {"duration": duration, "tempo": [{"time": 0.0, "bpm": 120.0}], "beats": []}
    centers, lags, weights = recurrent_pairs(times, strengths, fingerprints)
    tempo, beats = [], []
    for left, right, bpm in infer_sections(duration, centers, lags, weights, global_only):
        bpm, first_beat = fit_grid(times, strengths, left, right, bpm)
        tempo.append({"time": float(left), "bpm": float(bpm)})
        beats.extend(np.arange(first_beat, right, 60 / bpm).tolist())
    return {"duration": duration, "tempo": tempo, "beats": beats}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument("--decoder", type=Path, required=True,
                        help="PCM decoder executable taking one audio path")
    parser.add_argument("--out-dir", type=Path, required=True)
    parser.add_argument("--global-only", action="store_true",
                        help="assume one tempo for the recording (global ablation)")
    parser.add_argument("cases", nargs="*", help="catalog IDs, default all")
    args = parser.parse_args()
    catalog = json.loads((args.root / "benchmark/cases.json").read_text())
    missing = set(args.cases) - {case["id"] for case in catalog}
    if missing:
        parser.error("unknown cases: " + ", ".join(sorted(missing)))
    args.out_dir.mkdir(parents=True, exist_ok=True)
    decoder = args.decoder.resolve()
    with (args.out_dir / "timing.csv").open("w", newline="") as handle:
        rows = csv.writer(handle)
        rows.writerow(("case", "group", "audio_seconds", "wall_seconds", "segments"))
        for case in catalog:
            if args.cases and case["id"] not in args.cases:
                continue
            # Read only the audio in each fixture directory. No reference annotations
            # or evaluation boundaries are passed to the predictor.
            folder = (args.root / case["reference"]).parent
            paths = sorted(folder.glob("audio.*"))
            if len(paths) != 1:
                raise ValueError(f"expected one audio file in {folder}, found {len(paths)}")
            started = time.perf_counter()
            result = predict(paths[0], decoder, args.global_only)
            elapsed = time.perf_counter() - started
            (args.out_dir / (case["id"] + ".json")).write_text(json.dumps(result))
            rows.writerow((case["id"], case["group"], result["duration"], elapsed, len(result["tempo"])))
            handle.flush()


if __name__ == "__main__":
    main()
