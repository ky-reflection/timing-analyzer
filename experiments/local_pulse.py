"""Audio-only beat tracker with octave-folded tempo evidence and local pulse synthesis."""

import argparse
import json
from pathlib import Path

import numpy as np

from period_tracker import features, resolve_inputs


def local_pulse(bands, fps):
    # Octave-related tempo bins line up at a distance of octave_bins.
    octave_bins = 48
    tempi = 45 * 2 ** (np.arange(3 * octave_bins + 1) / octave_bins)
    radius = round(3 * fps)
    offsets = np.arange(-radius, radius + 1)
    taper = np.hanning(len(offsets))
    basis = np.exp(-2j * np.pi * tempi[:, None] * offsets / (fps * 60))
    basis *= taper
    centers = np.arange(0, len(bands), max(1, round(0.25 * fps)))
    padded = np.pad(bands, ((radius, radius), (0, 0)))
    rows = np.lib.stride_tricks.sliding_window_view(padded, len(offsets), axis=0)
    # Bound the temporary array of complex Fourier input windows on long songs.
    spectra = np.empty((len(centers), bands.shape[1], len(tempi)), dtype=complex)
    mean_band = bands.mean(axis=0)[:, None]
    for start in range(0, len(centers), 64):
        batch = slice(start, start + 64)
        spectra[batch] = (rows[centers[batch]] - mean_band) @ basis.T
    power = np.abs(spectra).mean(axis=1)
    power /= np.maximum(power.max(axis=1, keepdims=True), 1e-8)
    folded = power.copy()
    count = np.ones(len(tempi))
    for shift in range(octave_bins, len(tempi), octave_bins):
        folded[:, shift:] += power[:, :-shift]
        folded[:, :-shift] += power[:, shift:]
        count[shift:] += 1
        count[:-shift] += 1
    evidence = 0.6 * power + 0.4 * folded / count
    # Repeated windows should agree, but allow a jump when evidence persists.
    octave_distance = np.abs(np.log2(tempi[:, None] / tempi))
    transition = np.minimum(1.5, 7 * octave_distance)
    # A broad tactus preference breaks ties between acoustically similar octaves.
    evidence -= 0.08 * np.log2(tempi / 120) ** 2
    scores = evidence[0]
    parents = np.zeros(evidence.shape, dtype=np.int16)
    for i in range(1, len(centers)):
        options = scores[:, None] - transition
        parents[i] = options.argmax(axis=0)
        scores = options.max(axis=0) + evidence[i]
    path = np.empty(len(centers), dtype=int)
    path[-1] = scores.argmax()
    for i in range(len(path) - 1, 0, -1):
        path[i - 1] = parents[i, path[i]]

    coefficients = spectra[np.arange(len(centers)), :, path].mean(axis=1)
    pulse = np.zeros(len(padded))
    weights = np.zeros_like(pulse)
    for center, tempo, coefficient in zip(centers, tempi[path], coefficients):
        phase = np.angle(coefficient)
        kernel = np.cos(2 * np.pi * offsets * tempo / (60 * fps) + phase)
        window = slice(center, center + len(taper))
        pulse[window] += taper * kernel
        weights[window] += taper
    pulse /= np.maximum(weights, 1e-9)
    return centers, tempi[path], np.maximum(0, pulse[radius:radius + len(bands)])


def track(bands, fps):
    if len(bands) < 3 or not np.any(bands > 0):
        return []
    centers, tempi, pulse = local_pulse(bands, fps)
    attacks = np.average(bands, weights=[0.4, 0.2, 0.15, 0.25], axis=1)
    attacks = np.minimum(2, attacks / max(np.percentile(attacks, 90), 1e-6))
    activation = 0.5 * attacks + pulse
    # Adjacent pulse peaks measure the local interval even within a ramp;
    # retain the Fourier period at weak or ambiguous peaks.
    peaks = np.flatnonzero((pulse[1:-1] >= pulse[:-2]) & (pulse[1:-1] > pulse[2:])) + 1
    frames = np.arange(len(pulse))
    periods = 60 * fps / np.interp(frames, centers, tempi)
    for left, right in zip(peaks, peaks[1:]):
        span = right - left
        ratio = span / periods[(left + right) // 2]
        if min(pulse[left], pulse[right]) > 0.3 and 0.75 < ratio < 1.33:
            periods[left:right] = span
    score = activation.copy()
    back = np.full(len(pulse), -1, dtype=int)
    for t, period in enumerate(periods):
        lags = np.arange(max(1, round(period * 0.65)), min(t, round(period * 1.5)) + 1)
        if not len(lags):
            continue
        options = score[t - lags] - (30 + 70 * pulse[t]) * np.log(lags / period) ** 2
        best = options.argmax()
        if options[best] > 0:
            score[t] += options[best]
            back[t] = t - lags[best]
    tail = max(0, len(score) - round(periods[-1]))
    t = tail + score[tail:].argmax()
    beats = []
    while t >= 0:
        beats.append(t / fps)
        t = back[t]
    return beats[::-1]


def main():
    root = Path(__file__).resolve().parents[1]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("inputs", nargs="+", help="audio files or main benchmark IDs")
    parser.add_argument("--out-dir", required=True, type=Path)
    parser.add_argument("--decoder", type=Path, default=root / "target/release/examples/experiment_pcm")
    args = parser.parse_args()
    args.out_dir.mkdir(exist_ok=True, parents=True)
    for name, audio in resolve_inputs(root, args.inputs):
        bands, fps, _ = features(audio, args.decoder)
        beats = track(bands, fps)
        (args.out_dir / (name + ".json")).write_text(json.dumps({"beats": beats}))


if __name__ == "__main__":
    main()
