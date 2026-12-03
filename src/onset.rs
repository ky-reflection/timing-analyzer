use rustfft::num_complex::Complex;
use rustfft::FftPlanner;

use crate::config::AnalyzerConfig;
use crate::error::{Result, TimingError};
use crate::types::Onset;

/// Complex-domain onset (Bello / aubio-style) followed by peak picking.
pub fn detect_onsets(
    samples: &[f32],
    sample_rate: u32,
    config: &AnalyzerConfig,
) -> Result<Vec<Onset>> {
    let start = crate::audio::analysis_start(samples, config.trim_leading_silence);
    let (mut onsets, _) = detect_onset_evidence(&samples[start..], sample_rate, config)?;
    if start > 0 {
        let shift = start as f64 / f64::from(sample_rate);
        for onset in &mut onsets {
            onset.time += shift;
        }
    }
    Ok(onsets)
}

pub(crate) fn detect_onset_evidence(
    samples: &[f32],
    sample_rate: u32,
    config: &AnalyzerConfig,
) -> Result<(Vec<Onset>, OnsetEvidence)> {
    let duration = samples.len() as f64 / f64::from(sample_rate);
    if samples.len() < config.fft_size {
        return Err(TimingError::TooShort { duration });
    }

    let envelope = complex_onset_envelope(samples, sample_rate, config);
    let (onsets, weak_tail) = pick_peaks(&envelope, sample_rate, config);
    Ok((
        onsets,
        OnsetEvidence {
            bass: BassAttacks {
                times: envelope.times,
                flux: envelope.bass,
            },
            weak_tail,
        },
    ))
}

pub(crate) struct OnsetEvidence {
    pub bass: BassAttacks,
    pub weak_tail: Vec<Onset>,
}

struct Envelope {
    times: Vec<f64>,
    values: Vec<f32>,
    bass: Vec<f32>,
}

pub(crate) struct BassAttacks {
    times: Vec<f64>,
    flux: Vec<f32>,
}

impl BassAttacks {
    /// Bass attacks can resolve an ambiguous broadband phase. Require the bass
    /// advantage to outweigh any opposing broadband advantage repeatedly.
    pub(crate) fn beat_phase(&self, onsets: &[Onset], bpm: f64, phase: f64, window: f64) -> f64 {
        use crate::tempo::beat_only_score;

        const MIN_ADVANTAGE: f64 = 1.5;
        let beat = 60.0 / bpm;
        let alt = (phase + beat / 2.0).rem_euclid(beat);
        // Use bass to break ambiguity, while honoring clear broadband beats.
        let current = beat_only_score(onsets, beat, phase);
        let alternative = beat_only_score(onsets, beat, alt);
        if alternative <= 0.5 * current {
            return phase;
        }

        let sigma = (0.04 * beat).max(0.012);
        let mut windows = Vec::new();
        let mut start = 0;
        while let Some(&begin) = self.times.get(start) {
            if self.times.last().is_none_or(|last| begin + window > *last) {
                break;
            }
            let end = self.times.partition_point(|t| *t < begin + window);
            if end <= start {
                break;
            }
            let mut scores = [0.0; 2];
            for (&time, &flux) in self.times[start..end].iter().zip(&self.flux[start..end]) {
                for (score, anchor) in scores.iter_mut().zip([phase, alt]) {
                    let dist = crate::tempo::circular_dist(time, anchor, beat);
                    if dist < 3.0 * sigma {
                        *score += f64::from(flux) * (-0.5 * (dist / sigma).powi(2)).exp();
                    }
                }
            }
            windows.push((begin, scores));
            start = end;
        }
        // Each supported window gets one vote regardless of its loudness.
        // Exclude effectively silent windows and incomplete tails.
        let mut energies: Vec<_> = windows.iter().map(|(_, [a, b])| a + b).collect();
        energies.sort_by(f64::total_cmp);
        let Some(median) = energies.get(energies.len() / 2) else {
            return phase;
        };
        let mut active = 0;
        let mut votes = 0;
        let (mut sum, mut sum_squares) = (0.0, 0.0);
        for (begin, [a, b]) in windows {
            if a + b > 0.1 * median {
                active += 1;
                votes += usize::from(b > MIN_ADVANTAGE * a);
                let local = crate::tracker::onsets_in_range(onsets, begin, begin + window);
                let current = beat_only_score(local, beat, phase);
                let alternative = beat_only_score(local, beat, alt);
                // Compare within-band contrasts so raw bass amplitude and
                // normalized broadband strength share the same scale.
                let advantage =
                    (b - a) / (b + a) + (alternative - current) / (alternative + current).max(1e-9);
                sum += advantage;
                sum_squares += advantage * advantage;
            }
        }
        if votes < 2 || votes <= active / 2 {
            return phase;
        }
        let n = active as f64;
        let mean = sum / n;
        let error = ((sum_squares / n - mean * mean).max(0.0) / (n - 1.0)).sqrt();
        // A few loud sections cannot overturn an uncertain track-wide contrast.
        if mean > error {
            alt
        } else {
            phase
        }
    }
}

fn complex_onset_envelope(samples: &[f32], sample_rate: u32, config: &AnalyzerConfig) -> Envelope {
    let n_fft = config.fft_size;
    let hop = config.hop_size;
    let n_bins = n_fft / 2 + 1;

    let window: Vec<f32> = (0..n_fft)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / n_fft as f32).cos())
        .collect();

    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(n_fft);

    let n_frames = 1 + (samples.len() - n_fft) / hop;
    let mut times = Vec::with_capacity(n_frames);
    let mut values = Vec::with_capacity(n_frames);
    let mut bass = Vec::with_capacity(n_frames);

    let mut prev_mag = vec![0.0f32; n_bins];
    let mut prev_phase = vec![0.0f32; n_bins];
    let mut prev_phase_delta = vec![0.0f32; n_bins];

    let half_fft = (n_fft as f64) * 0.5;
    let sr = f64::from(sample_rate);
    let bass_bins =
        (55.0 * n_fft as f64 / sr).ceil() as usize..=(170.0 * n_fft as f64 / sr).floor() as usize;

    let mut buf = vec![Complex::new(0.0f32, 0.0); n_fft];
    let mut scratch = vec![Complex::new(0.0f32, 0.0); fft.get_inplace_scratch_len()];

    for frame_idx in 0..n_frames {
        let start = frame_idx * hop;
        for ((dst, &sample), &w) in buf.iter_mut().zip(&samples[start..]).zip(&window) {
            *dst = Complex::new(sample * w, 0.0);
        }
        fft.process_with_scratch(&mut buf, &mut scratch);

        let mut onset = 0.0f32;
        let mut bass_flux = 0.0f32;
        for k in 0..n_bins {
            let re = buf[k].re;
            let im = buf[k].im;
            // Compress magnitudes to give weaker attacks more influence.
            let amplitude = (re * re + im * im).sqrt();
            let mag = amplitude.sqrt();
            let phase = im.atan2(re);

            // Rising bins isolate attacks from phase errors during decays.
            if mag > prev_mag[k] {
                if bass_bins.contains(&k) {
                    bass_flux += amplitude - prev_mag[k] * prev_mag[k];
                }
                let scale = 1.0 / mag;
                let (sin_p, cos_p) = (prev_phase[k] + prev_phase_delta[k]).sin_cos();
                let pred_re = prev_mag[k] * cos_p;
                let pred_im = prev_mag[k] * sin_p;
                let dx = re * scale - pred_re;
                let dy = im * scale - pred_im;
                onset += (dx * dx + dy * dy).sqrt();
            }

            let mut delta = phase - prev_phase[k];
            while delta > std::f32::consts::PI {
                delta -= 2.0 * std::f32::consts::PI;
            }
            while delta < -std::f32::consts::PI {
                delta += 2.0 * std::f32::consts::PI;
            }
            prev_phase_delta[k] = delta;
            prev_phase[k] = phase;
            prev_mag[k] = mag;
        }

        // Skip the first two frames; the predictor is not yet primed.
        // Timestamp the analysis window centre (Hann). Residual chart lag
        // is handled at offset-fit time, not by shifting every onset.
        if frame_idx >= 2 {
            times.push((start as f64 + half_fft) / sr);
            values.push(onset);
            bass.push(bass_flux);
        }
    }

    Envelope {
        times,
        values,
        bass,
    }
}

fn pick_peaks(
    envelope: &Envelope,
    sample_rate: u32,
    config: &AnalyzerConfig,
) -> (Vec<Onset>, Vec<Onset>) {
    let n = envelope.values.len();
    if n < 5 {
        return (Vec::new(), Vec::new());
    }

    let hop_sec = config.hop_size as f64 / f64::from(sample_rate);
    let hp_radius = ((0.25 / hop_sec).round() as usize).clamp(4, 64);
    let highpassed = subtract_moving_mean(&envelope.values, hp_radius);

    let max_v = highpassed.iter().copied().fold(0.0f32, f32::max).max(1e-9);
    let norm: Vec<f32> = highpassed.iter().map(|v| (v / max_v).max(0.0)).collect();

    let threshold = peak_threshold(&norm, 1.0);

    let min_gap = (config.min_onset_gap / hop_sec).ceil() as usize;
    let peaks = peaks_in_range(
        &norm,
        &envelope.times,
        2..n - 2,
        threshold,
        hop_sec,
        min_gap,
    );
    // Keep the weaker peaks separate. They can corroborate a beat grid that
    // has already been fitted on stronger audio before a fade.
    let mut weak_tail = Vec::new();
    if let Some(last) = peaks.last() {
        let start = envelope
            .times
            .partition_point(|&time| time < last.time + config.min_onset_gap)
            .max(2);
        let window = 8 * hp_radius;
        let mut earliest = start;
        for lo in (start..n - 2).step_by(window) {
            let hi = (lo + window).min(n - 2);
            let values = &norm[lo..hi];
            let max = values.iter().copied().fold(0.0f32, f32::max);
            if max < threshold * 0.04 {
                break;
            }
            let mut local = peaks_in_range(
                &norm,
                &envelope.times,
                lo.max(earliest)..hi,
                peak_threshold(values, max),
                hop_sec,
                min_gap,
            );
            if let Some(last) = local.last() {
                earliest = envelope
                    .times
                    .partition_point(|&time| time < last.time + config.min_onset_gap);
            }
            for onset in &mut local {
                onset.strength *= threshold / max;
            }
            weak_tail.extend(local);
        }
    }
    (peaks, weak_tail)
}

fn peak_threshold(values: &[f32], max: f32) -> f32 {
    let mean = values.iter().sum::<f32>() / values.len() as f32;
    let variance = values.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / values.len() as f32;
    (mean + 0.6 * variance.sqrt()).clamp(0.08 * max, 0.45 * max)
}

fn peaks_in_range(
    norm: &[f32],
    times: &[f64],
    range: std::ops::Range<usize>,
    threshold: f32,
    hop_sec: f64,
    min_gap: usize,
) -> Vec<Onset> {
    let mut peaks = Vec::new();
    let mut last = -(min_gap as isize);

    for i in range {
        if norm[i] < threshold {
            continue;
        }
        if !(norm[i] >= norm[i - 1]
            && norm[i] >= norm[i + 1]
            && norm[i] >= norm[i - 2]
            && norm[i] >= norm[i + 2])
        {
            continue;
        }
        if (i as isize) - last < min_gap as isize {
            continue;
        }

        let denom = 2.0 * (2.0 * norm[i] - norm[i + 1] - norm[i - 1]);
        let delta = if denom.abs() < 1e-6 {
            0.0
        } else {
            ((norm[i + 1] - norm[i - 1]) / denom).clamp(-0.5, 0.5)
        };
        let time = times[i] + delta as f64 * hop_sec;
        peaks.push(Onset {
            time: time.max(0.0),
            strength: norm[i],
        });
        last = i as isize;
    }

    peaks
}

fn subtract_moving_mean(values: &[f32], radius: usize) -> Vec<f32> {
    let n = values.len();
    let mut out = vec![0.0; n];
    let mut acc = 0.0f32;
    // Prefix-sum style local mean.
    let mut prefix = vec![0.0f32; n + 1];
    for i in 0..n {
        acc += values[i];
        prefix[i + 1] = acc;
    }
    for i in 0..n {
        let lo = i.saturating_sub(radius);
        let hi = (i + radius + 1).min(n);
        let mean = (prefix[hi] - prefix[lo]) / (hi - lo) as f32;
        out[i] = values[i] - mean;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{detect_onset_evidence, detect_onsets, BassAttacks};
    use crate::config::AnalyzerConfig;
    use crate::test_support::click_track;

    #[test]
    fn detects_regular_clicks() {
        let sr = 44_100;
        let samples = click_track(sr, 8.0, 120.0, 0.2, false);
        let onsets = detect_onsets(&samples, sr, &AnalyzerConfig::default()).unwrap();
        assert!(onsets.len() >= 12, "only {} onsets", onsets.len());
        let first = onsets
            .iter()
            .map(|o| (o.time - 0.2).abs())
            .fold(f64::INFINITY, f64::min);
        assert!(first < 0.03, "first onset {first:.4}s from true offset");
    }

    #[test]
    fn detects_quiet_tail_attacks_as_separate_evidence() {
        let sr = 44_100;
        let mut samples = click_track(sr, 16.0, 120.0, 0.2, false);
        for sample in &mut samples[8 * sr as usize..] {
            *sample *= 0.0025;
        }
        let (strong, evidence) =
            detect_onset_evidence(&samples, sr, &AnalyzerConfig::default()).unwrap();
        assert!(strong.last().unwrap().time < 8.0);
        let weak = &evidence.weak_tail;
        for beat in 16..32 {
            let expected = 0.2 + 0.5 * f64::from(beat);
            assert!(
                weak.iter()
                    .any(|onset| (onset.time - expected).abs() < 0.025),
                "missed weak attack at {expected:.3}s",
            );
        }
    }

    #[test]
    fn bass_corrects_a_half_beat_only_with_repeated_support() {
        let times = (0..37).map(|i| 0.25 + 0.5 * f64::from(i)).collect();
        let mut attacks = BassAttacks {
            times,
            flux: vec![1.0; 37],
        };
        assert_eq!(attacks.beat_phase(&[], 120.0, 0.0, 6.0), 0.0);
        let broadband = [
            crate::Onset {
                time: 0.0,
                strength: 1.0,
            },
            crate::Onset {
                time: 0.25,
                strength: 0.6,
            },
        ];
        assert_eq!(attacks.beat_phase(&broadband, 120.0, 0.0, 6.0), 0.25);
        attacks.flux[12..].fill(0.0);
        assert_eq!(attacks.beat_phase(&broadband, 120.0, 0.0, 6.0), 0.0);
    }

    #[test]
    fn conflicting_bands_need_a_consistent_advantage_to_flip_the_phase() {
        let mut flux = [1.0, 2.0].repeat(36);
        flux.extend([1.0, 1.0].repeat(13));
        let times: Vec<_> = (0..flux.len()).map(|i| i as f64 * 0.25).collect();
        let broadband: Vec<_> = times
            .iter()
            .enumerate()
            .map(|(i, &time)| crate::Onset {
                time,
                strength: if i % 2 == 0 { 1.0 } else { 0.65 },
            })
            .collect();
        let mut attacks = BassAttacks { times, flux };
        assert_eq!(attacks.beat_phase(&broadband, 120.0, 0.0, 6.0), 0.0);

        for pair in attacks.flux.as_chunks_mut::<2>().0 {
            pair[1] = 2.0;
        }
        assert_eq!(attacks.beat_phase(&broadband, 120.0, 0.0, 6.0), 0.25);
    }

    #[test]
    fn loud_minority_and_weak_tail_do_not_outvote_the_rest_of_the_track() {
        let broadband = [
            crate::Onset {
                time: 0.0,
                strength: 1.0,
            },
            crate::Onset {
                time: 0.25,
                strength: 0.9,
            },
        ];
        for (windows, tail) in [
            (
                vec![[1.25, 1.0]; 3]
                    .into_iter()
                    .chain([[1.0, 20.0]; 2])
                    .collect::<Vec<_>>(),
                [0.0, 0.0],
            ),
            (vec![[1.0, 0.4], [1.0, 20.0]], [0.0, 0.001]),
            (
                vec![
                    [1.0, 0.4],
                    [1.0, 0.4],
                    [1.0, 20.0],
                    [0.0, 0.001],
                    [0.0, 0.001],
                ],
                [0.0, 0.0],
            ),
        ] {
            let mut flux = Vec::new();
            for pair in windows {
                flux.extend(pair.repeat(12));
            }
            flux.extend(tail.repeat(2));
            let times = (0..flux.len()).map(|i| i as f64 * 0.25).collect();
            let attacks = BassAttacks { times, flux };
            assert_eq!(attacks.beat_phase(&broadband, 120.0, 0.0, 6.0), 0.0);
        }
    }
}
