use crate::analyze::analyze_with_evidence;
use crate::config::AnalyzerConfig;
use crate::error::{Result, TimingError};
use crate::grid::{clearly_better, clearly_better_with_z, window_scores};
use crate::onset::{detect_onset_evidence, OnsetEvidence};
use crate::types::{Analysis, Onset};
use std::path::Path;

pub const AUTO_BPM_RANGES: [(f64, f64); 3] = [(60.0, 300.0), (60.0, 400.0), (35.0, 400.0)];

#[derive(Clone, Copy, Debug)]
pub struct RangeTrial {
    pub bpm_min: f64,
    pub bpm_max: f64,
    pub alignment: f64,
}

pub struct AutoRangeAnalysis {
    pub analysis: Analysis,
    pub trials: Vec<RangeTrial>,
    pub selected: usize,
}

/// Try several BPM ranges with the same decoded audio and onset evidence.
pub fn analyze_file_auto_range(path: &Path, config: &AnalyzerConfig) -> Result<AutoRangeAnalysis> {
    let audio = crate::load_mono(path, config.target_sample_rate)?;
    if audio.samples.is_empty() {
        return Err(TimingError::EmptyAudio);
    }
    let start = crate::audio::analysis_start(&audio.samples, config.trim_leading_silence);
    let samples = &audio.samples[start..];
    let (onsets, evidence) = detect_onset_evidence(samples, audio.sample_rate, config)?;
    let mut result = select_range(
        &onsets,
        Some(&evidence),
        samples.len() as f64 / f64::from(audio.sample_rate),
        audio.sample_rate,
        config,
    )?;
    crate::analyze::recheck_pulse(
        &mut result.analysis,
        config.hop_size as f64 / f64::from(audio.sample_rate),
    );
    crate::phase::recheck(samples, audio.sample_rate, &mut result.analysis);
    result
        .analysis
        .restore_timeline(start, audio.samples.len(), audio.sample_rate);
    Ok(result)
}

fn select_range(
    onsets: &[Onset],
    evidence: Option<&OnsetEvidence>,
    duration: f64,
    sample_rate: u32,
    config: &AnalyzerConfig,
) -> Result<AutoRangeAnalysis> {
    let mut config = config.clone();
    let (bpm_min, bpm_max) = AUTO_BPM_RANGES[0];
    config.bpm_min = bpm_min;
    config.bpm_max = bpm_max;
    let mut best = analyze_with_evidence(onsets, duration, &config, evidence)?;
    crate::analyze::recover_edges(&mut best, &config);
    // Keep the same pulse reference and timing resolution across trials.
    let reference_period = 60.0 / best.candidates[0].bpm;
    let sigma = config.hop_size as f64 / f64::from(sample_rate);
    let mut best_scores = window_scores(onsets, &best.segments, reference_period, sigma, 4.0);
    let mut trials = vec![RangeTrial {
        bpm_min,
        bpm_max,
        alignment: mean(&best_scores),
    }];
    let mut selected = 0;
    for (bpm_min, bpm_max) in AUTO_BPM_RANGES.into_iter().skip(1) {
        config.bpm_min = bpm_min;
        config.bpm_max = bpm_max;
        let mut candidate = analyze_with_evidence(onsets, duration, &config, evidence)?;
        crate::analyze::recover_edges(&mut candidate, &config);
        let scores = window_scores(onsets, &candidate.segments, reference_period, sigma, 4.0);
        let alignment = mean(&scores);
        // Subdivisions can reward extra cuts in a quiet tail. Before adding
        // non-octave changes to a steady-pulse map, ask for a clear (2-sigma)
        // improvement on the beat grid too.
        if clearly_better(&scores, &best_scores)
            && (!is_steady_pulse(&best.segments)
                || is_steady_pulse(&candidate.segments)
                || clearly_better_with_z(
                    &window_scores(onsets, &candidate.segments, reference_period, sigma, 1.0),
                    &window_scores(onsets, &best.segments, reference_period, sigma, 1.0),
                    2.0,
                ))
        {
            selected = trials.len();
            best = candidate;
            best_scores = scores;
        }
        trials.push(RangeTrial {
            bpm_min,
            bpm_max,
            alignment,
        });
    }
    Ok(AutoRangeAnalysis {
        analysis: best,
        trials,
        selected,
    })
}

fn is_steady_pulse(segments: &[crate::types::TempoSegment]) -> bool {
    let Some(first) = segments.first() else {
        return true;
    };
    segments.iter().all(|s| {
        let octaves = (s.bpm / first.bpm).log2();
        (s.bpm - first.bpm * 2.0_f64.powf(octaves.round())).abs() <= 1.0
    })
}

fn mean(scores: &[f64]) -> f64 {
    scores.iter().sum::<f64>() / scores.len().max(1) as f64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::TempoSegment;

    #[test]
    fn alignment_respects_octaves_and_the_returned_anchor() {
        let onsets: Vec<_> = (0..32)
            .map(|beat| Onset {
                time: 0.02 + f64::from(beat) * 0.5,
                strength: 1.0,
            })
            .collect();
        let score = |bpm, anchor| {
            let segments = [TempoSegment {
                start_time: anchor,
                bpm,
                confidence: 1.0,
            }];
            mean(&window_scores(&onsets, &segments, 0.5, 0.012, 4.0))
        };
        let base = score(120.0, 0.02);
        assert!((base - score(240.0, 0.02)).abs() < 1e-12);
        assert!((base - score(480.0, 0.02)).abs() < 1e-12);
        assert!(base > score(120.0, 0.06));
    }

    #[test]
    fn one_disagreeing_window_does_not_force_a_wider_range() {
        assert!(!clearly_better(&[1.0, 0.0, 0.0, 0.0], &[0.0; 4]));
        assert!(!clearly_better(&[1.0], &[0.0]));
        assert!(clearly_better(&[0.3, 0.2, 0.4, 0.5], &[0.0; 4]));
    }

    #[test]
    fn steady_pulse_recognizes_halftime_and_rejects_two_noisy_tail_windows() {
        let steady = [
            TempoSegment {
                start_time: 0.2,
                bpm: 65.0,
                confidence: 1.0,
            },
            TempoSegment {
                start_time: 76.0,
                bpm: 130.0,
                confidence: 1.0,
            },
        ];
        assert!(is_steady_pulse(&steady));
        let mut variable = steady.to_vec();
        variable.push(TempoSegment {
            start_time: 205.0,
            bpm: 170.0,
            confidence: 1.0,
        });
        assert!(!is_steady_pulse(&variable));

        // Two noisy tail windows out of 40 pass 1-sigma but fail 2-sigma.
        let base = vec![0.5; 40];
        let mut noisy = base.clone();
        noisy[38] = 0.8;
        noisy[39] = 0.8;
        assert!(clearly_better(&noisy, &base));
        assert!(!clearly_better_with_z(&noisy, &base, 2.0));
    }

    #[test]
    fn selecting_a_range_preserves_a_detectable_returning_tempo_change() {
        let offset = 0.137;
        let first_cut = offset + 64.0 * (60.0 / 190.0);
        let second_cut = first_cut + 32.0 * (60.0 / 200.0);
        let duration = second_cut + 64.0 * (60.0 / 190.0);
        let onsets: Vec<_> = [
            (offset, 190.0, 64),
            (first_cut, 200.0, 32),
            (second_cut, 190.0, 64),
        ]
        .into_iter()
        .flat_map(|(start, bpm, beats)| {
            (0..beats).map(move |beat| Onset {
                time: start + f64::from(beat) * (60.0 / bpm),
                strength: 1.0,
            })
        })
        .collect();
        let result =
            select_range(&onsets, None, duration, 44_100, &AnalyzerConfig::default()).unwrap();
        assert_eq!(result.analysis.segments.len(), 3);
        assert!((result.analysis.segments[1].bpm - 200.0).abs() < 1.0);
        assert!((result.analysis.segments[1].start_time - first_cut).abs() < 0.025);
        assert!((result.analysis.segments[2].start_time - second_cut).abs() < 0.025);
    }
}
