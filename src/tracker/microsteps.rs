//! Recover long, coherent drift slopes that lie inside the normal merge tolerance.
use super::{bpm_close, onsets_in_range};
use crate::config::AnalyzerConfig;
use crate::drift::{drift_runs, DriftSegment};
use crate::grid::{
    clearly_better_with_z, estimate_confidence, grid_score, snap_to_beat, window_scores,
};
use crate::types::{Onset, TempoSegment};

pub(crate) fn recover_microsteps(
    onsets: &[Onset],
    steady: &TempoSegment,
    pieces: &[DriftSegment],
    duration: f64,
    config: &AnalyzerConfig,
) -> Option<Vec<TempoSegment>> {
    let sigma = config.hop_size as f64 / f64::from(config.target_sample_rate);
    let min_span = config.stability_window_bars * config.bar_seconds(steady.bpm);
    if min_span <= 0.0 {
        return None;
    }
    // Over a long plateau a one-hop slip resolves a smaller BPM difference
    // than the general-purpose drift monitor needs to announce.
    let fine = AnalyzerConfig {
        drift_min_bpm_change: config
            .drift_min_bpm_change
            .min(steady.bpm * sigma / min_span),
        ..config.clone()
    };
    let runs = drift_runs(pieces, &fine);
    if runs
        .windows(2)
        .any(|pair| !bpm_close(pair[0].bpm, pair[1].bpm, config.merge_bpm_threshold))
    {
        return None;
    }
    let long: Vec<_> = runs
        .iter()
        .filter(|r| r.end - r.start >= min_span)
        .collect();
    if long.len() < 2
        || long[0].start - onsets.first()?.time > min_span
        || onsets.last()?.time - long.last()?.end > min_span
    {
        return None;
    }
    let mut map: Vec<TempoSegment> = Vec::with_capacity(long.len());
    let mut previous_end = long[0].start;
    let q = config.drift_subdivision.max(1.0);
    if q.fract() != 0.0 || 60.0 / (steady.bpm * q) <= 2.0 * sigma {
        return None;
    }
    for run in long {
        if run.bpm < config.bpm_min
            || run.bpm > config.bpm_max
            || run.start - previous_end > min_span
            || (run.bpm - steady.bpm).abs() > config.drift_hint_tolerance
        {
            return None;
        }
        let local = onsets_in_range(onsets, run.start, run.end);
        if local.len() < 24 {
            return None;
        }
        let quantum = 60.0 / (run.bpm * q);
        let phase = coherent_phase(local, quantum, config.drift_min_coherence.max(0.6))?;
        let start_time = if let Some(prev) = map.last() {
            if (run.bpm - prev.bpm).abs() < fine.drift_min_bpm_change
                || !bpm_close(run.bpm, prev.bpm, config.merge_bpm_threshold)
            {
                return None;
            }
            let rough = (run.start + previous_end) / 2.0;
            let beat = snap_to_beat(rough, prev.start_time, prev.bpm);
            let next = phase + ((beat - phase) / quantum).round() * quantum;
            if (next - beat).abs() > 2.0 * sigma || next <= prev.start_time {
                return None;
            }
            next
        } else {
            phase.rem_euclid(quantum)
        };
        map.push(TempoSegment {
            start_time,
            bpm: run.bpm,
            confidence: 0.0,
        });
        previous_end = run.end;
    }
    // The residual identifies a subdivision phase. Select the beat among
    // those subdivisions using all plateaus before comparing with one BPM.
    let shifted = |steps: usize| {
        let mut trial = map.clone();
        for segment in &mut trial {
            segment.start_time += steps as f64 * 60.0 / (q * segment.bpm);
        }
        trial[0].start_time = trial[0].start_time.rem_euclid(60.0 / trial[0].bpm);
        trial
    };
    let score = |trial: &[TempoSegment]| {
        trial
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let end = trial.get(i + 1).map_or(duration, |next| next.start_time);
                grid_score(
                    onsets_in_range(onsets, s.start_time, end),
                    s.bpm,
                    s.start_time,
                )
            })
            .sum::<f64>()
    };
    let (_, mut map) = (0..q as usize)
        .map(shifted)
        .map(|trial| (score(&trial), trial))
        .max_by(|a, b| a.0.total_cmp(&b.0))?;
    for i in 0..map.len() {
        let end = map.get(i + 1).map_or(duration, |next| next.start_time);
        let s = &mut map[i];
        s.confidence = estimate_confidence(
            onsets_in_range(onsets, s.start_time, end),
            s.bpm,
            s.start_time,
        );
    }
    let single = std::slice::from_ref(steady);
    let wins = [1.0, 2.0, 4.0].into_iter().all(|sub| {
        let scores =
            |map: &[TempoSegment]| window_scores(onsets, map, 60.0 / steady.bpm, sigma, sub);
        clearly_better_with_z(&scores(&map), &scores(single), 2.0)
    });
    wins.then_some(map)
}

fn coherent_phase(local: &[Onset], quantum: f64, min_coherence: f64) -> Option<f64> {
    let (mut re, mut im, mut total) = (0.0, 0.0, 0.0);
    for o in local {
        let (sin, cos) = (std::f64::consts::TAU * o.time / quantum).sin_cos();
        let w = f64::from(o.strength);
        re += cos * w;
        im += sin * w;
        total += w;
    }
    if total <= 0.0 || re.hypot(im) / total < min_coherence {
        return None;
    }
    Some(im.atan2(re) * quantum / std::f64::consts::TAU)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{analyze_onsets, TempoMode};

    #[test]
    fn preserves_a_long_subthreshold_step_in_the_output_grid() {
        let config = AnalyzerConfig::default();
        let mut onsets = Vec::new();
        let mut t = 0.08;
        for bpm in [150.0, 150.7, 150.0] {
            for beat in 0..128 {
                let period = 60.0 / bpm;
                onsets.push(Onset {
                    time: t,
                    strength: 1.0,
                });
                if beat % 3 != 1 {
                    onsets.push(Onset {
                        time: t + period * 0.25,
                        strength: 0.4,
                    });
                }
                t += period;
            }
        }
        let analysis = analyze_onsets(&onsets, t, &config).unwrap();
        assert_eq!(analysis.mode, TempoMode::Variable);
        assert_eq!(analysis.segments.len(), 3, "{:?}", analysis.segments);
        for (segment, bpm) in analysis.segments.iter().zip([150.0, 150.7, 150.0]) {
            assert!((segment.bpm - bpm).abs() < 0.1, "{segment:?}");
        }
        assert!(analysis.beats.windows(2).all(|w| w[0].time < w[1].time));
    }

    #[test]
    fn rejects_spurious_slopes_without_local_coherence_or_paired_gain() {
        let config = AnalyzerConfig::default();
        let base = TempoSegment {
            bpm: 150.0,
            start_time: 0.0,
            confidence: 1.0,
        };
        let pieces =
            [(0.0, 30.0, 150.0), (30.0, 60.0, 150.5)].map(|(start, end, bpm)| DriftSegment {
                start,
                end,
                bpm,
                slope: (150.0 - bpm) / 60.0,
                intercept: (bpm - 150.0) * 0.5,
                weight: 100.0,
            });
        for jitter in [0.0, 0.08] {
            let onsets = (0..300)
                .map(|i| Onset {
                    time: f64::from(i) * 0.2 + jitter * f64::from(i % 7) / 7.0,
                    strength: 1.0,
                })
                .collect::<Vec<_>>();
            assert!(recover_microsteps(&onsets, &base, &pieces, 60.0, &config).is_none());
        }
    }
}
