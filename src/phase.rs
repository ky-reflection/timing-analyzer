//! Resolve the half-beat ambiguity of a single tempo grid using the audio.
use rustfft::{num_complex::Complex32, FftPlanner};

use crate::types::Analysis;

const FFT_SIZE: usize = 768;
const FRAME_RATE: f64 = 100.0;
// Six onset bands above the kick/bass range, followed by spectral novelty.
const HZ: [f64; 7] = [110., 220., 440., 880., 1760., 3500., 5000.];
type Features = [f64; 7];
type Scores = [Features; 2];

pub(crate) fn recheck(samples: &[f32], sample_rate: u32, analysis: &mut Analysis) {
    let [segment] = analysis.segments.as_slice() else {
        return;
    };
    let period = 60.0 / segment.bpm;
    if alternate_phase_supported(samples, sample_rate, period, segment.start_time) {
        let offset = (segment.start_time + period / 2.0).rem_euclid(period);
        crate::analyze::set_single_grid(analysis, segment.bpm, offset);
    }
}

fn alternate_phase_supported(samples: &[f32], sample_rate: u32, period: f64, phase: f64) -> bool {
    if sample_rate == 0 || !period.is_finite() || period <= 0.0 {
        return false;
    }
    let frame_count = (samples.len() as f64 * FRAME_RATE / f64::from(sample_rate)) as usize;
    let window_frames = (32.0 * period * FRAME_RATE).round_ties_even().max(1.0) as usize;
    if frame_count / window_frames < 2 {
        return false;
    }
    let down = (sample_rate / 11025).max(1) as usize;
    let rate = f64::from(sample_rate) / down as f64;
    let edges = HZ.map(|hz| ((hz * FFT_SIZE as f64 / rate).ceil() as usize).min(FFT_SIZE / 2 + 1));
    // Zero padding places each analysis frame's timestamp at the window center.
    let mut signal = vec![0.0; FFT_SIZE / 2];
    signal.extend(
        samples
            .chunks_exact(down)
            .map(|chunk| chunk.iter().sum::<f32>() / down as f32),
    );
    signal.resize(signal.len() + FFT_SIZE / 2, 0.0);

    let hann: Vec<_> = (0..FFT_SIZE)
        .map(|i| {
            (0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / (FFT_SIZE - 1) as f64).cos()) as f32
        })
        .collect();
    let fft = FftPlanner::<f32>::new().plan_fft_forward(FFT_SIZE);
    let mut buf = vec![Complex32::default(); FFT_SIZE];
    let mut scratch = vec![Complex32::default(); fft.get_inplace_scratch_len()];
    let mut previous = vec![0.0f32; edges[6]];
    let bins = edges[4] - edges[0]; // 110–1760 Hz sustained spectral shape
    let mut windows = Vec::with_capacity(frame_count / window_frames);
    for window in 0..frame_count / window_frames {
        let start = window * window_frames;
        let end = start + window_frames;
        let lo = start.saturating_sub(16);
        let hi = (end + 16).min(frame_count);
        let mut prefix = vec![0.0; (hi - lo + 1) * bins];
        // Keep the profile sums for one voting window and its timbre context.
        let mut features = vec![Features::default(); window_frames];
        for frame in lo..hi {
            let center = (frame as f64 * rate / FRAME_RATE).round_ties_even() as usize;
            for ((out, &sample), &weight) in buf.iter_mut().zip(&signal[center..]).zip(&hann) {
                *out = Complex32::new(sample * weight, 0.);
            }
            fft.process_with_scratch(&mut buf, &mut scratch);
            let mut flux = [0.0; 6];
            for band in 0..6 {
                for k in edges[band]..edges[band + 1] {
                    let amplitude = buf[k].norm();
                    let compressed = amplitude.sqrt();
                    flux[band] += f64::from((compressed - previous[k]).max(0.0));
                    previous[k] = compressed;
                    if k < edges[4] {
                        let idx = (frame - lo) * bins + k - edges[0];
                        prefix[idx + bins] = prefix[idx] + f64::from(amplitude.ln_1p());
                    }
                }
            }
            if (start..end).contains(&frame) {
                features[frame - start][..6].copy_from_slice(&flux);
            }
        }
        let mut scores = Scores::default();
        for (frame, feature) in (start..end).zip(&mut features) {
            feature[6] = spectral_change(&prefix, bins, frame - lo, hi - lo);
            accumulate(&mut scores, feature, frame, phase, period);
        }
        windows.push(scores);
    }
    supports_shift(&windows, 6)
        && (0..6)
            .filter(|&band| supports_shift(&windows, band))
            .count()
            >= 2
}

// Compare mean log spectra 30–160 ms before and after the beat. The gap
// around the center keeps a short percussive hit out of the timbre comparison.
fn spectral_change(prefix: &[f64], bins: usize, frame: usize, frames: usize) -> f64 {
    let a = frame.saturating_sub(16);
    let b = frame.saturating_sub(3);
    let c = (frame + 3).min(frames);
    let d = (frame + 16).min(frames);
    let (mut aa, mut bb, mut ab) = (0., 0., 0.);
    for k in 0..bins {
        let before = prefix[b * bins + k] - prefix[a * bins + k];
        let after = prefix[d * bins + k] - prefix[c * bins + k];
        aa += before * before;
        bb += after * after;
        ab += before * after;
    }
    let norm = f64::sqrt(aa * bb);
    if norm > 0.01 * ((b - a) * (d - c)) as f64 {
        (1.0 - ab / norm).max(0.0)
    } else {
        0.0
    }
}

fn accumulate(scores: &mut Scores, features: &Features, frame: usize, phase: f64, period: f64) {
    let turns = (frame as f64 / FRAME_RATE - phase) / period;
    for (half, sum) in scores.iter_mut().enumerate() {
        let t = turns - half as f64 * 0.5;
        let weight = (-0.5 * ((t - t.round()) * period / 0.021).powi(2)).exp();
        for (dst, x) in sum.iter_mut().zip(features) {
            *dst += x * weight;
        }
    }
}

fn supports_shift(windows: &[Scores], feature: usize) -> bool {
    let mut energy: Vec<_> = windows
        .iter()
        .map(|[a, b]| a[feature] + b[feature])
        .collect();
    energy.sort_unstable_by(f64::total_cmp);
    let median = (energy[(energy.len() - 1) / 2] + energy[energy.len() / 2]) / 2.;
    let mut contrast = Vec::new();
    for [a, b] in windows {
        let total = a[feature] + b[feature];
        if total > (0.1 * median).max(1e-6) {
            contrast.push((b[feature] - a[feature]) / total);
        }
    }
    if contrast.len() < 2 || contrast.iter().filter(|&&v| v > 0.0).count() <= contrast.len() / 2 {
        return false;
    }
    let n = contrast.len() as f64;
    let mean = contrast.iter().sum::<f64>() / n;
    let stderr =
        (contrast.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (n * (n - 1.0))).sqrt();
    mean > stderr
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chord_changes_and_attacks_identify_the_same_half_beat() {
        // Alternate sustained pitches at each beat, with a short higher
        // harmonic accent. Try both interpretations of the same recording.
        for sample_rate in [8000, 44100, 48000] {
            let period = 0.4;
            let phase = 0.25;
            let samples: Vec<_> = (0..sample_rate * 27)
                .map(|i| {
                    let t = f64::from(i) / f64::from(sample_rate) - phase;
                    let pitch = if (t / period).floor() as i32 % 2 == 0 {
                        220.0
                    } else {
                        330.0
                    };
                    let age = t.rem_euclid(period);
                    let angle = std::f64::consts::TAU * pitch * age;
                    (angle.sin() + (2.0 * angle).sin() + (-30.0 * age).exp() * (6.0 * angle).sin())
                        as f32
                })
                .collect();
            assert!(
                alternate_phase_supported(&samples, sample_rate, period, 0.05),
                "{sample_rate} Hz"
            );
            assert!(!alternate_phase_supported(
                &samples,
                sample_rate,
                period,
                phase
            ));
            assert!(!alternate_phase_supported(
                &samples[..sample_rate as usize * 25],
                sample_rate,
                period,
                0.05
            ));
        }
    }
}
