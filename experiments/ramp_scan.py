"""Locate sustained accelerations and decelerations from audio onset times."""

import argparse
from pathlib import Path
import subprocess

import numpy as np


# If tempo changes by a fixed number of BPM per beat, tempo is exponential
# in wall-clock time. Integrating that tempo straightens the beat grid.
RATES = np.r_[np.arange(-1, -15, -1), 0, np.arange(1, 15)] / 60
BPMS = np.arange(70, 351, 2)
FRAME_RATE = 160
FFT_SIZE = 4096
FREQUENCIES = np.array([1, 2, 4])[:, None] * BPMS * FFT_SIZE / (60 * FRAME_RATE)


def measure(onsets, center):
    times, strengths = onsets.T
    lo, hi = np.searchsorted(times, [center - 3, center + 3], side="left")
    times = times[lo:hi] - center
    strengths = strengths[lo:hi]
    if len(times) < 10 or strengths.sum() <= 0:
        return None
    weights = strengths * (0.25 + 0.75 * np.cos(times * np.pi / 6) ** 2)
    warped = np.tile(times, (len(RATES), 1))
    changing = RATES != 0
    rates = RATES[changing, None]
    warped[changing] = np.expm1(rates * times) / rates
    bins = warped * FRAME_RATE
    left = np.floor(bins).astype(int)
    frac = bins - left
    offsets = np.arange(len(RATES))[:, None] * FFT_SIZE
    histogram = np.zeros((len(RATES), FFT_SIZE))
    for index, strength in [(left, (1 - frac) * weights), (left + 1, frac * weights)]:
        histogram += np.bincount(
            (offsets + index % FFT_SIZE).ravel(), weights=strength.ravel(), minlength=histogram.size
        ).reshape(histogram.shape)

    spectrum = np.fft.rfft(histogram)
    index = FREQUENCIES.astype(int)
    frac = FREQUENCIES - index
    amplitudes = abs(spectrum[:, index] * (1 - frac) + spectrum[:, index + 1] * frac)
    scores = np.average(amplitudes, weights=[0.35, 0.35, 0.30], axis=1) / weights.sum()
    i, j = np.unravel_index(scores.argmax(), scores.shape)
    gain = scores[i, j] - scores[~changing].max()
    return center, BPMS[j], RATES[i], gain, scores[i, j]


def passages(onsets):
    if not len(onsets):
        return
    run = []
    for center in np.arange(3.0, onsets[-1, 0] - 3, 3):
        result = measure(onsets, center)
        keep = result is not None and result[3] >= 0.075 and result[4] >= 0.32
        if keep:
            _, bpm, rate, _, _ = result
        if run:
            last_time, last_bpm, last_rate = run[-1]
            predicted = last_bpm * np.exp(last_rate * (center - last_time))
            if keep:
                bpm *= 2.0 ** round(np.log2(predicted / bpm))
            if not keep or abs(rate - last_rate) > 0.023 or abs(np.log(predicted / bpm)) > 0.06:
                if len(run) >= 3:
                    yield run
                run = []
        if keep:
            run.append((center, bpm if run else result[1], rate))
    if len(run) >= 3:
        yield run


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("audio", type=Path)
    parser.add_argument("--decoder", type=Path, default=Path(__file__).resolve().parents[1]
                        / "target/release/examples/experiment_pcm")
    args = parser.parse_args()
    raw = subprocess.check_output([args.decoder, args.audio, "--onsets"])
    onsets = np.fromstring(raw, sep=" ").reshape(-1, 2)
    print("first_center_s  last_center_s  first_bpm  last_bpm  bpm_change_per_beat")
    for run in passages(onsets):
        times, bpms, rates = np.array(run).T
        print(f"{times[0]:14.1f} {times[-1]:14.1f} {bpms[0]:10.1f} {bpms[-1]:9.1f}"
              f" {60 * np.median(rates):20.2f}")


if __name__ == "__main__":
    main()
