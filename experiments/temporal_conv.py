"""Train a small beat activation model on 40 songs and evaluate three unseen tracks.

From the repository root, build the experiment_pcm example and the release CLI.
The only Python dependency is NumPy. The JSON contains per-excerpt peak times
and direct one-to-one beat matches. Optional full-track maps can be scored by
bench_audio --candidate-dir; their tempo events are the raw frame intervals.
"""
import argparse
import json
import subprocess
import time
from pathlib import Path

import numpy as np

FPS = 100
WINDOWS = {
    "aleph0": (41.476, 47.116),
    "skia": (157.439, 170.8),
    "bpm-plus-one": (134.196, 137.834363519),
}
# A single sparse time convolution, followed by ReLU and a 1x1 output.
TAPS = np.array([-64, -48, -32, -24, -16, -8, -4, -2, -1, 0, 1, 2, 4, 8, 16, 24, 32, 48, 64])
BANDS = np.array([30, 90, 180, 360, 720, 1440, 2880, 5760, 12000])


def features(audio, decoder):
    pcm = subprocess.check_output([str(decoder), str(audio)])
    rate = int.from_bytes(pcm[:4], "little")
    samples = np.frombuffer(pcm, "<f4", offset=4)
    size = 2048
    padded = np.pad(samples, size // 2)
    positions = np.rint(np.arange(int(len(samples) / rate * FPS)) * rate / FPS).astype(int)
    bins = np.searchsorted(np.fft.rfftfreq(size, 1 / rate), BANDS)
    win = np.hanning(size).astype("f")
    frames = np.lib.stride_tricks.sliding_window_view(padded, size)
    flux_parts, energy_parts = [], []
    # Compare spectra two frames apart, assigning the difference to the
    # midpoint below. This keeps the score at the original audio timestamp.
    previous = np.zeros((2, size // 2 + 1), dtype="f")
    for start in range(0, len(positions), 256):
        chunk = frames[positions[start:start + 256]] * win
        spec = np.log1p(np.abs(np.fft.rfft(chunk)))
        joined = np.concatenate([previous, spec])
        flux = np.maximum(0, spec - joined[:-2])
        previous = spec[-2:]
        flux_parts.append(np.column_stack([flux[:, i:j].mean(1) for i, j in zip(bins, bins[1:])]))
        energy_parts.append(np.column_stack([spec[:, i:j].mean(1) for i, j in zip(bins, bins[1:])]))
    flux = np.concatenate(flux_parts)
    energy = np.concatenate(energy_parts)
    flux = np.concatenate([flux[1:], flux[-1:]])
    all_features = np.column_stack([flux, energy])
    normalized = (all_features - all_features.mean(0)) / np.maximum(1e-5, all_features.std(0))
    return np.clip(normalized, -5, 8).astype("f")


def grid(ref, end, rounding=0.0011):
    if "beats" in ref:
        return np.array(ref["beats"])
    beats = []
    for i, row in enumerate(ref["tempo"]):
        stop = end
        if i + 1 < len(ref["tempo"]):
            stop = min(stop, ref["tempo"][i + 1]["time"] - rounding)
        beats.extend(np.arange(row["time"], stop, 60 / row["bpm"]))
    return np.array(beats)


def embedded(x, rows):
    return x[np.clip(rows[:, None] + TAPS, 0, len(x) - 1)].reshape(len(rows), -1)


def train(records, rng):
    samples, targets = [], []
    for features_by_time, beats, end in records:
        frames = len(features_by_time)
        times = np.arange(frames) / FPS
        labels = np.zeros(frames)
        centers = np.rint(beats * FPS).astype(int)
        for offset in range(-2, 3):
            indices = centers + offset
            indices = indices[(indices >= 0) & (indices < frames)]
            labels[indices] = np.maximum(labels[indices], np.exp(-0.5 * (offset / 1.3) ** 2))
        valid = (times >= beats[0]) & (times < end)
        positive = np.flatnonzero(valid & (labels > 0.5))
        negative = np.flatnonzero(valid & (labels == 0))
        rows = np.r_[rng.choice(positive, 1000), rng.choice(negative, 3000)]
        samples.append(embedded(features_by_time, rows))
        targets.append(labels[rows])

    data = np.concatenate(samples)
    target = np.concatenate(targets).astype("f")
    width = 32
    kernel = (rng.normal(size=(data.shape[1], width)) * np.sqrt(2 / data.shape[1])).astype("f")
    bias = np.zeros(width, "f")
    head = (rng.normal(size=(width, 1)) * 0.05).astype("f")
    intercept = np.zeros(1, "f")
    parameters = [kernel, bias, head, intercept]
    moments = [np.zeros_like(p) for p in parameters]
    variances = [np.zeros_like(p) for p in parameters]
    for step in range(1, 1201):
        rows = rng.integers(len(target), size=512)
        batch = data[rows]
        hidden = np.maximum(batch @ kernel + bias, 0)
        probability = 1 / (1 + np.exp(-np.clip(hidden @ head + intercept, -25, 25)))
        delta = (probability - target[rows, None]) / len(rows)
        hidden_delta = (delta @ head.T) * (hidden > 0)
        gradients = [batch.T @ hidden_delta, hidden_delta.sum(0), hidden.T @ delta, delta.sum(0)]
        for param, moment, variance, gradient in zip(parameters, moments, variances, gradients):
            moment *= 0.9
            moment += 0.1 * gradient
            variance *= 0.999
            variance += 0.001 * gradient * gradient
            param -= 0.001 * (moment / (1 - 0.9**step)) / (np.sqrt(variance / (1 - 0.999**step)) + 1e-8)
    return parameters


def activation(features_by_time, parameters):
    kernel, bias, head, intercept = parameters
    logits = []
    for start in range(0, len(features_by_time), 1024):
        rows = np.arange(start, min(start + 1024, len(features_by_time)))
        hidden = np.maximum(0, embedded(features_by_time, rows) @ kernel + bias)
        logits.append((hidden @ head + intercept).ravel())
    return np.concatenate(logits)


def peaks(signal, min_gap=10, threshold=0):
    centers = signal[1:-1]
    maxima = (centers >= signal[:-2]) & (centers > signal[2:]) & (centers >= threshold)
    candidates = np.flatnonzero(maxima) + 1
    blocked = np.zeros(len(signal), bool)
    kept = []
    for index in candidates[np.argsort(signal[candidates])[::-1]]:
        if not blocked[index]:
            kept.append(index)
            blocked[max(0, index - min_gap + 1):index + min_gap] = True
    return np.sort(kept).astype(int)


def decode(scores):
    # One joint path through absolute frame and interbeat interval.
    # Uniform initial interval and no chart, excerpt bounds, or seed tempo.
    periods = np.arange(15, 301)
    states = np.arange(len(periods))
    shifts = np.array([-0.28, -0.18, -0.11, -0.065, -0.035, 0, 0.035, 0.065, 0.11, 0.18, 0.28])
    proposed = np.rint(periods[:, None] * np.exp(shifts)).astype(int) - periods[0]
    previous = np.clip(proposed, 0, len(states) - 1)
    # Allow a single frame of tempo mobility, also for fast tempi.
    previous = np.column_stack([previous, np.maximum(0, states - 1), np.minimum(states[-1], states + 1)])
    cost = 10 * np.abs(np.log(periods[previous] / periods[:, None]))
    history = np.full((periods[-1] + 1, len(states)), -1e6, dtype="f")
    parents = np.zeros((len(scores), len(states)), dtype="int16")
    endings = []
    for frame, score in enumerate(scores):
        previous_times = (frame - periods)[:, None] % len(history)
        options = history[previous_times, previous] - cost
        index = np.argmax(options, axis=1)
        best = options[states, index]
        if frame < periods[-1]:
            best = np.where(frame < periods, 0, best)
        current = best + float(score)
        history[frame % len(history)] = current
        parents[frame] = previous[states, index]
        if frame >= len(scores) - periods[-1]:
            endings.append(np.where(len(scores) - 1 - frame < periods, current, -1e8))

    endings = np.asarray(endings)
    frame, state = np.unravel_index(np.argmax(endings), endings.shape)
    frame += len(scores) - len(endings)
    beats = []
    while frame >= 0:
        beats.append(frame)
        frame, state = frame - periods[state], int(parents[frame, state])
    return np.array(beats[::-1]) / FPS


def match(reference, predicted):
    i = j = hits = 0
    while i < len(reference) and j < len(predicted):
        if abs(reference[i] - predicted[j]) <= 0.025000001:
            hits += 1
            i += 1
            j += 1
        elif reference[i] < predicted[j]:
            i += 1
        else:
            j += 1
    return {"hits": hits, "reference": len(reference), "extra": len(predicted) - hits}


def summarize(key, reference, end, logits, sequences):
    start, stop = WINDOWS[key]
    # The displayed excerpt boundaries are rounded to the nearest millisecond.
    def select(times):
        return times[(times >= start - 0.001) & (times < stop)]

    beats = grid(reference, end)
    truth = select(beats)
    fields = {}
    for name, sequence in sequences.items():
        predicted = select(sequence)
        fields[name] = {**match(truth, predicted), "times": np.round(predicted, 3).tolist()}

    # An upper bound for selection from this particular peak set. Excess peaks
    # are counted too, to show the ambiguity hidden by recall alone.
    local = select(peaks(logits, min_gap=10, threshold=-np.inf) / FPS)
    fields["oracle_nearby_maximum"] = match(truth, local)
    midpoints = select((beats[:-1] + beats[1:]) / 2)
    times = np.arange(len(logits)) / FPS
    fields["mean_logit_at_chart_beat"] = round(float(np.interp(truth, times, logits).mean()), 3)
    fields["mean_logit_at_chart_midbeat"] = round(float(np.interp(midpoints, times, logits).mean()), 3)
    fields["chart_times"] = np.round(truth, 3).tolist()
    return fields


def export_intervals(directory, key, beats):
    # This is frame-resolution interval quantisation, without segment fitting.
    directory.mkdir(parents=True, exist_ok=True)
    events = []
    for time, next_time in zip(beats, beats[1:]):
        bpm = 60 / (next_time - time)
        if not events or abs(bpm - events[-1]["bpm"]) > 1e-6:
            events.append({"time": float(time), "bpm": float(bpm)})
    (directory / (key + ".json")).write_text(json.dumps({"tempo": events, "beats": beats.tolist()}))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path.cwd())
    parser.add_argument("--cache", type=Path, required=True, help="directory for audio-only feature arrays")
    parser.add_argument("--decoder", type=Path, help="experiment_pcm binary (defaults to the release example)")
    parser.add_argument("--result", type=Path, required=True)
    parser.add_argument("--candidate-dir", type=Path)
    args = parser.parse_args()
    args.cache.mkdir(parents=True, exist_ok=True)
    decoder = args.decoder or args.root / "target/release/examples/experiment_pcm"
    train_data = []
    held_out = []
    preparation_start = time.perf_counter()
    for case in json.loads((args.root / "benchmark/cases.json").read_text()):
        if case.get("cohort", "original") != "original":
            continue
        key = case["id"]
        ref_path = args.root / case["reference"]
        reference = json.loads(ref_path.read_text())
        audio = ref_path.parent / reference["files"]["audio"]
        # Only audio features are cached. Use a new cache after changing the frontend.
        dest = args.cache / (key + ".npy")
        if not dest.exists() or audio.stat().st_mtime > dest.stat().st_mtime:
            np.save(dest, features(audio, decoder))
        data = np.load(dest)
        end = case.get("comparison_end", reference.get("comparison_end", len(data) / FPS))
        if key in WINDOWS:
            held_out.append((key, data, reference, end, audio))
        else:
            train_data.append((data, grid(reference, end), end))

    print(f"feature preparation {time.perf_counter() - preparation_start:.2f}s")
    training_start = time.perf_counter()
    parameters = train(train_data, np.random.default_rng(671))
    print(f"model training {time.perf_counter() - training_start:.2f}s")
    result = {}
    for key, data, reference, end, audio in held_out:
        inference_start = time.perf_counter()
        logits = activation(data, parameters)
        beats = decode(logits)
        print(f"{key:15} activation and decode {time.perf_counter() - inference_start:.2f}s")
        if args.candidate_dir:
            export_intervals(args.candidate_dir, key, beats)
        rust_map = subprocess.check_output([str(args.root / "target/release/timing-analyzer"), str(audio), "--auto-range"])
        onsets = subprocess.check_output([str(decoder), str(audio), "--onsets"])
        rust_onsets = np.fromstring(onsets, sep=" ").reshape(-1, 2)[:, 0]
        flux = data[:, :len(BANDS) - 1].mean(1)
        sequences = {
            "threshold_peaks": peaks(logits) / FPS,
            "whole_track_dp": beats,
            "Rust_auto": grid(json.loads(rust_map), len(data) / FPS, rounding=1e-9),
            "fixed_band_flux": peaks(flux, threshold=flux.std()) / FPS,
            "Rust_onset_peaks": rust_onsets,
        }
        result[key] = summarize(key, reference, end, logits, sequences)
        for name in sequences:
            row = result[key][name]
            print(f"{key:15} {name:20} {row['hits']:2}/{row['reference']} matches  {row['extra']:2} extra")
    args.result.parent.mkdir(parents=True, exist_ok=True)
    args.result.write_text(json.dumps(result, indent=2) + "\n")


if __name__ == "__main__":
    main()
