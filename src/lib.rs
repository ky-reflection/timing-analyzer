pub mod analyze;
pub mod audio;
pub mod auto_range;
pub mod config;
pub mod drift;
mod edges;
pub mod error;
pub mod grid;
pub mod onset;
mod phase;
pub mod tempo;
pub mod tracker;
pub mod types;

#[cfg(test)]
pub mod test_support;

pub use analyze::analyze_onsets;
pub use audio::{load_mono, MonoAudio};
pub use config::AnalyzerConfig;
pub use error::{Result, TimingError};
pub use onset::detect_onsets;
pub use types::{Analysis, Onset, TempoCandidate, TempoMode, TimingMap};

use std::path::Path;

/// Load a file, detect onsets, and run constant / variable tempo analysis.
pub fn analyze_file(path: &Path, config: &AnalyzerConfig) -> Result<Analysis> {
    let audio = load_mono(path, config.target_sample_rate)?;
    analyze_samples(&audio.samples, audio.sample_rate, config)
}

pub fn analyze_samples(
    samples: &[f32],
    sample_rate: u32,
    config: &AnalyzerConfig,
) -> Result<Analysis> {
    if samples.is_empty() {
        return Err(TimingError::EmptyAudio);
    }
    let length = samples.len();
    let start = audio::analysis_start(samples, config.trim_leading_silence);
    let samples = &samples[start..];
    let duration = samples.len() as f64 / f64::from(sample_rate);
    let (onsets, evidence) = onset::detect_onset_evidence(samples, sample_rate, config)?;
    let mut analysis = analyze::analyze_with_evidence(&onsets, duration, config, Some(&evidence))?;
    analyze::recheck_pulse(
        &mut analysis,
        config.hop_size as f64 / f64::from(sample_rate),
    );
    phase::recheck(samples, sample_rate, &mut analysis);
    analyze::recover_edges(&mut analysis, config);
    analysis.restore_timeline(start, length, sample_rate);
    Ok(analysis)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{click_track, piecewise_click_track};

    #[test]
    fn trimming_digital_silence_only_translates_the_output() {
        let rate = 44_100;
        let config = AnalyzerConfig {
            trim_leading_silence: true,
            ..Default::default()
        };
        let samples = click_track(rate, 12.0, 140.0, 0.137, false);
        let padding = 15_435;
        let shift = padding as f64 / f64::from(rate);
        let mut padded = vec![0.0; padding];
        padded.extend_from_slice(&samples);
        let a = analyze_samples(&samples, rate, &config).unwrap();
        let b = analyze_samples(&padded, rate, &config).unwrap();
        let shifted = |x: f64, y: f64| assert!((y - x - shift).abs() < 1e-10);
        shifted(a.offset, b.offset);
        shifted(a.duration, b.duration);
        assert_eq!(a.mode, b.mode);
        assert_eq!(a.segments.len(), b.segments.len());
        for (x, y) in a.segments.iter().zip(&b.segments) {
            shifted(x.start_time, y.start_time);
            assert_eq!(x.bpm, y.bpm);
        }
        assert_eq!(a.beats.len(), b.beats.len());
        for (x, y) in a.beats.iter().zip(&b.beats) {
            shifted(x.time, y.time);
        }
        assert_eq!(a.onsets.len(), b.onsets.len());
        for (x, y) in a.onsets.iter().zip(&b.onsets) {
            shifted(x.time, y.time);
            assert_eq!(x.strength, y.strength);
        }
        assert_eq!(a.windows.len(), b.windows.len());
        for (x, y) in a.windows.iter().zip(&b.windows) {
            shifted(x.start, y.start);
            shifted(x.center, y.center);
            shifted(x.end, y.end);
        }
        assert!(
            tempo::circular_dist(
                a.candidates[0].phase + shift,
                b.candidates[0].phase,
                60.0 / a.candidates[0].bpm
            ) < 1e-10
        );
    }

    #[test]
    fn offbeat_bass_does_not_override_clear_broadband_beats() {
        let sr = 44_100;
        let offset = 0.20;
        let period = 0.5;
        let config = AnalyzerConfig::default();
        for (duration, offbeat_start, quiet_tail) in [
            (40.0, 0.0, 40.0),  // Offbeat bass throughout.
            (80.0, 48.0, 80.0), // Two louder offbeat windows after three on-beat windows.
            (33.0, 16.0, 32.0), // One strong offbeat window and a weak incomplete tail.
        ] {
            let mut samples = vec![0.0; (f64::from(sr) * duration) as usize];
            let n = (0.06 * f64::from(sr)) as usize;
            let mut t = offset;
            while t < duration {
                let bass = if t < offbeat_start {
                    (t, 0.6)
                } else if t >= quiet_tail {
                    (t + period / 2.0, 0.05)
                } else {
                    (t + period / 2.0, 1.0)
                };
                for (start, freq, gain) in
                    [(t, 1500.0, 1.0), (t, 3200.0, 0.9), (bass.0, 100.0, bass.1)]
                {
                    let start = (start * f64::from(sr)).round() as usize;
                    for (i, dst) in samples.iter_mut().skip(start).take(n).enumerate() {
                        let dt = i as f64 / f64::from(sr);
                        *dst +=
                            (gain * (-70.0 * dt).exp() * (std::f64::consts::TAU * freq * dt).sin())
                                as f32;
                    }
                }
                t += period;
            }
            let output = analyze_samples(&samples, sr, &config).unwrap();
            let segment = &output.segments[0];
            assert_eq!(output.mode, TempoMode::Constant, "{duration}s");
            assert!(
                tempo::circular_dist(output.offset, offset, period) < 0.025,
                "{duration}s: {}",
                output.offset
            );
            assert_eq!(output.offset, segment.start_time);
            assert_eq!(output.confidence, segment.confidence);
            assert!(output
                .beats
                .iter()
                .all(|beat| beat.confidence == segment.confidence));
        }
    }

    #[test]
    fn v0_recovers_120_bpm_click_track() {
        let sr = 44_100;
        let offset = 0.200;
        let samples = click_track(sr, 16.0, 120.0, offset, false);
        let analysis = analyze_samples(&samples, sr, &AnalyzerConfig::default()).unwrap();
        let bpm = analysis.segments[0].bpm;
        assert_eq!(analysis.mode, TempoMode::Constant);
        assert!(
            (bpm - 120.0).abs() < 0.05,
            "expected ~120 BPM, got {bpm} (offset {})",
            analysis.offset
        );
        assert!(
            (analysis.offset - offset).abs() < 0.025,
            "offset {}",
            analysis.offset
        );
    }

    #[test]
    fn v0_recovers_180_bpm_click_track() {
        let sr = 44_100;
        let offset = 0.137;
        let samples = click_track(sr, 16.0, 180.0, offset, true);
        let analysis = analyze_samples(&samples, sr, &AnalyzerConfig::default()).unwrap();
        let bpm = analysis.segments[0].bpm;
        assert!(
            (bpm - 180.0).abs() < 0.05,
            "expected ~180 BPM, got {bpm} (offset {})",
            analysis.offset
        );
        assert!(
            (analysis.offset - offset).abs() < 0.025,
            "offset {}",
            analysis.offset
        );
    }

    #[test]
    fn timing_map_json_shape() {
        let sr = 44_100;
        let samples = click_track(sr, 10.0, 140.0, 0.05, false);
        let analysis = analyze_samples(&samples, sr, &AnalyzerConfig::default()).unwrap();
        let map = analysis.timing_map();
        let json = serde_json::to_value(&map).unwrap();
        assert!(json.get("offset").is_some());
        assert!(json.get("tempo").unwrap().as_array().unwrap().len() == 1);
        assert!(json.get("meter").unwrap().as_array().unwrap().is_empty());
        assert!(json.get("confidence").is_some());
        assert_eq!(json.get("mode").unwrap().as_str().unwrap(), "constant");
    }

    #[test]
    fn v1_recovers_piecewise_180_then_200() {
        let sr = 44_100;
        let offset = 0.200;
        let bpm_a = 180.0;
        let bpm_b = 200.0;
        let bar_a = 4.0 * 60.0 / bpm_a;
        let change = offset + 8.0 * bar_a;
        let duration = change + 8.0 * (4.0 * 60.0 / bpm_b);
        let samples =
            piecewise_click_track(sr, duration, offset, &[(offset, bpm_a), (change, bpm_b)]);
        let analysis = analyze_samples(&samples, sr, &AnalyzerConfig::default()).unwrap();
        assert!(
            analysis.segments.len() >= 2,
            "mode={:?} segments={:?}",
            analysis.mode,
            analysis
                .segments
                .iter()
                .map(|s| (s.start_time, s.bpm))
                .collect::<Vec<_>>()
        );
        let first = &analysis.segments[0];
        let second = analysis
            .segments
            .iter()
            .find(|s| (s.bpm - bpm_b).abs() < 2.0)
            .unwrap_or(analysis.segments.last().unwrap());
        assert!((first.bpm - bpm_a).abs() < 1.0, "first bpm {}", first.bpm);
        assert!(
            (second.bpm - bpm_b).abs() < 1.5,
            "second bpm {}",
            second.bpm
        );
        assert!(
            (second.start_time - change).abs() < bar_a * 1.25,
            "change {}, got {} segs={:?}",
            change,
            second.start_time,
            analysis
                .segments
                .iter()
                .map(|s| (s.start_time, s.bpm))
                .collect::<Vec<_>>()
        );
    }
}
