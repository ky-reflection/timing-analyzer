"""Audio-only local Fourier/ACF tempogram, tempo Viterbi path and dynamic beat tracker.

Inputs can be catalog case IDs or audio paths. Without inputs, process the full
benchmark catalog. Catalog lookup uses only case IDs and directory names.
The decoder writes a little-endian u32 sample rate followed by mono f32 PCM.
"""
import argparse
import json
from pathlib import Path
import subprocess
import time

import numpy as np

BPM = np.arange(60, 401)
HOP = 0.25  # s between tempo hypotheses
BANDS = [30, 160, 750, 2500, 5200]


def features(path, decoder):
    raw = subprocess.check_output([str(decoder), str(path)])
    rate = int.from_bytes(raw[:4], 'little')
    audio = np.frombuffer(raw, dtype='<f4', offset=4)
    duration = len(audio) / rate
    # Four-sample box filter then decimate. All bands lie below the new Nyquist.
    x = audio[:len(audio) // 4 * 4].reshape(-1, 4).mean(axis=1)
    sr = rate / 4
    stride = max(1, round(sr / 200))
    fps = sr / stride
    n = 512
    x = np.pad(x, n // 2)
    frames = np.lib.stride_tricks.sliding_window_view(x, n)[::stride]
    window = np.hanning(n).astype('f')
    bins = np.fft.rfftfreq(n, 1 / sr)
    edges = np.searchsorted(bins, BANDS)
    output = np.zeros((len(frames), len(edges) - 1))
    previous = np.zeros(len(bins))
    for start in range(0, len(frames), 1024):
        spectra = np.log1p(50 * np.abs(np.fft.rfft(frames[start:start+1024] * window)))
        diff = np.maximum(0, np.diff(spectra, axis=0, prepend=previous[None, :]))
        previous = spectra[-1]
        for k, (a, b) in enumerate(zip(edges, edges[1:])):
            output[start:start+len(diff), k] = diff[:, a:b].mean(axis=1)
    # Equalize average band loudness while preserving local dynamics.
    normalized = output / np.maximum(np.percentile(output, 90, axis=0), 1e-5)
    return np.minimum(normalized, 6), fps, duration


def local_periodicity(features, fps, duration):
    centers = np.arange(0, duration, HOP)
    logits = np.zeros((len(centers), len(BPM)))
    fft_size = 8192
    freq = np.fft.rfftfreq(fft_size, d=1/fps)
    for width, scale in [(4.0, .45), (10.0, .55)]:
        length = int(round(width * fps)) // 2 * 2
        pad = length // 2
        extended = np.pad(features, ((pad, pad+2), (0, 0)))
        taper = np.hanning(length)[:, None]
        lag_axis = np.arange(length)
        for row, center in enumerate(centers):
            start = round(center * fps)
            frame = extended[start:start+length]
            frame = (frame - np.average(frame, weights=taper[:, 0], axis=0)) * taper
            spec = np.abs(np.fft.rfft(frame, n=fft_size, axis=0))
            acf = np.fft.irfft(spec**2, n=fft_size, axis=0)[:length]
            acf = (acf / np.maximum(acf[0], 1e-7)).mean(axis=1)
            spec = (spec / np.maximum(spec.max(axis=0), 1e-7)).mean(axis=1)
            fourier = sum(w*np.interp(h*BPM/60, freq, spec)
                          for h, w in [(1,.50), (2,.30), (4,.20)])
            lag = sum(w*np.interp(h*60*fps/BPM, lag_axis, acf)
                      for h, w in [(1,.6), (2,.3), (3,.1)])
            score = fourier + .65 * lag
            logits[row] += scale * (score - score.min()) / max(score.max()-score.min(), .1)
    return centers, logits


def tempo_path(logits):
    # A piecewise stationary path with an explicitly bounded jump cost.
    distance = np.abs(np.log2(BPM[:, None] / BPM))
    transition = np.minimum(4, (distance > 0)*.42 + 13*distance)
    history = np.empty_like(logits, dtype='int16')
    values = logits[0].copy()
    for i, observation in enumerate(logits[1:], 1):
        choices = values[:, None] - transition
        history[i] = choices.argmax(axis=0)
        values = observation + choices.max(axis=0)
    path = np.empty(len(logits), dtype=int)
    path[-1] = values.argmax()
    for i in range(len(path)-1, 0, -1):
        path[i-1] = history[i, path[i]]
    return BPM[path]


def beat_path(features, fps, centers, tempi):
    # Per-frame recurrence, conditioned on the tempo of the nearest window.
    activation = features @ np.array([.40, .20, .15, .25])
    curves = np.convolve(activation, [0.15, .22, .26, .22, .15], mode='same')
    curves = np.minimum(3, curves / max(np.percentile(curves, 90), .05))
    local_bpm = np.interp(np.arange(len(curves))/fps, centers, tempi)
    scores = np.zeros(len(curves))
    back = np.full(len(curves), -1, dtype=int)
    # Cache transition tables for the discretized local period.
    tables = {}
    for t, b in enumerate(np.rint(local_bpm).astype(int)):
        if b not in tables:
            period = 60*fps/b
            lags = np.arange(round(period*.78), round(period*1.22)+1)
            tables[b] = lags, 180*np.log(lags/period)**2
        lags, cost = tables[b]
        if t < lags[-1]:
            scores[t] = curves[t]
            continue
        parents = t - lags
        options = scores[parents] - cost
        best = options.argmax()
        back[t] = parents[best]
        scores[t] = options[best] + curves[t]
    tail = max(1, round(60*fps/local_bpm[-1]))
    t = max(0, len(scores)-tail) + np.argmax(scores[-tail:])
    beats = []
    while t >= 0:
        beats.append(t / fps)
        t = back[t]
    return beats[::-1]


def analyze(path, decoder):
    features_, fps, duration = features(path, decoder)
    centers, logits = local_periodicity(features_, fps, duration)
    tempi = tempo_path(logits)
    beats = beat_path(features_, fps, centers, tempi)
    starts = np.r_[0, np.flatnonzero(np.diff(tempi)) + 1]
    events = [dict(time=float(max(0, centers[i]-HOP/2)), bpm=float(tempi[i])) for i in starts]
    return dict(tempo=events, beats=beats, duration=duration)


def resolve_inputs(root, items):
    # Standalone audio files do not require a benchmark checkout.
    if items and all(Path(item).is_file() for item in items):
        return [
            (path.parent.name if path.stem == "audio" else path.stem, path)
            for path in map(Path, items)
        ]
    catalog = json.loads((root / "benchmark/cases.json").read_text())
    folders = {row["id"]: root / Path(row["reference"]).parent for row in catalog}
    selected = []
    for name in items or list(folders):
        if name not in folders:
            raise ValueError(f"unknown case {name!r}. Supply case IDs or existing audio files.")
        matches = list(folders[name].glob("audio.*"))
        if len(matches) != 1:
            raise FileNotFoundError(f"{folders[name]} needs one audio.* fixture")
        selected.append((name, matches[0]))
    return selected


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--decoder", type=Path, required=True)
    parser.add_argument("--out-dir", type=Path, required=True)
    parser.add_argument("--root", type=Path, default=Path.cwd(),
                        help="repository root for catalog cases (default: current directory)")
    parser.add_argument("inputs", nargs="*", help="case IDs or existing audio files")
    args = parser.parse_args()
    args.out_dir.mkdir(exist_ok=True, parents=True)
    for name, path in resolve_inputs(args.root, args.inputs):
        before = time.perf_counter()
        result = analyze(path, args.decoder.resolve())
        (args.out_dir / f"{name}.json").write_text(json.dumps(result))
        print(f"{name:20} {time.perf_counter()-before:.2f}s, "
              f"{len(result['tempo'])} tempo states, {len(result['beats'])} beats", flush=True)


if __name__ == "__main__":
    main()
