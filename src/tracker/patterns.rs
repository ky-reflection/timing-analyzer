//! Refit uncertain cuts against surrounding plateaus and repeated audio.
mod attacks;
mod repeats;
mod sparse;
use super::onsets_in_range;
use crate::config::AnalyzerConfig;
use crate::grid::{estimate_confidence, grid_score};
use crate::types::{Onset, TempoSegment};

const ANCHOR_TOLERANCE: f64 = 0.025;

struct Fit {
    gain: f64,
    start: usize,
    end: usize,
    steps: Vec<TempoSegment>,
}

fn nearest_octave(bpm: f64, reference: f64) -> f64 {
    bpm * 2.0_f64.powf((reference / bpm).log2().round())
}

// Compare the two maps at the same metrical level. Doubling all BPMs
// otherwise improves the chance alignment of an unrelated onset sequence.
fn score(onsets: &[Onset], steps: &[TempoSegment], reference: f64, shift: f64) -> f64 {
    let mut start = 0;
    let mut total = 0.0;
    for (i, step) in steps.iter().enumerate() {
        let end = steps.get(i + 1).map_or(onsets.len(), |next| {
            start + onsets[start..].partition_point(|o| o.time < next.start_time + shift)
        });
        total += grid_score(
            &onsets[start..end],
            nearest_octave(step.bpm, reference),
            step.start_time + shift,
        );
        start = end;
    }
    total
}

fn measured_anchor(map: &[TempoSegment], time: f64) -> Option<usize> {
    let i = map.partition_point(|s| s.start_time < time - ANCHOR_TOLERANCE);
    map.get(i)
        .filter(|s| s.start_time <= time + ANCHOR_TOLERANCE)
        .map(|_| i)
}

fn already_regular(map: &[TempoSegment]) -> bool {
    map.windows(2).all(|pair| {
        let bpm = pair[0].bpm;
        let beats = (pair[1].start_time - pair[0].start_time) * bpm / 60.0;
        (bpm - bpm.round()).abs() < 1e-6 && (beats - beats.round()).abs() < 1e-6
    })
}

pub(crate) fn refine_patterns(
    onsets: &[Onset],
    map: &mut Vec<TempoSegment>,
    duration: f64,
    config: &AnalyzerConfig,
) {
    if map.len() >= 2 && config.integer_snap && !already_regular(map) {
        let sparse = sparse::find_fits(onsets, map, duration, config);
        apply_fits(sparse, onsets, map, duration);
        let fits = attacks::find_fits(onsets, map, duration, config);
        apply_fits(fits, onsets, map, duration);
    }
    if map.len() < 4 {
        return;
    }
    if config.integer_snap && !already_regular(map) {
        let fits = cadence_fits(onsets, map, config);
        apply_fits(fits, onsets, map, duration);
    }
    let fits = repeats::find_fits(onsets, map, duration, config);
    apply_fits(fits, onsets, map, duration);
}

struct CadenceSearch<'a> {
    onsets: &'a [Onset],
    map: &'a [TempoSegment],
    config: &'a AnalyzerConfig,
}

fn cadence_fits(onsets: &[Onset], map: &[TempoSegment], config: &AnalyzerConfig) -> Vec<Fit> {
    let search = CadenceSearch {
        onsets,
        map,
        config,
    };
    let mut fits = Vec::new();
    for start in 0..map.len() - 3 {
        for scale in [1.0, 0.5, 2.0] {
            let bpm = (map[start].bpm * scale).round();
            if !(config.bpm_min..=config.bpm_max).contains(&bpm) {
                continue;
            }
            // One to eight bars of 4/4, plus common triple-meter lengths.
            for beats in [2, 3, 4, 6, 8, 12, 16, 24, 32] {
                let interval = 60.0 * f64::from(beats);
                let next = map[start].start_time + interval / bpm;
                let increment = nearest_octave(map[start + 1].bpm, bpm).round() - bpm;
                let regular = (next - map[start + 1].start_time).abs() <= ANCHOR_TOLERANCE
                    && increment != 0.0;
                for fixed_step in [None, Some(increment)] {
                    if fixed_step.is_some() && !regular {
                        continue;
                    }
                    search.propose(start, bpm, interval, fixed_step, &mut fits);
                }
            }
        }
    }
    fits
}

fn apply_fits(mut fits: Vec<Fit>, onsets: &[Onset], map: &mut Vec<TempoSegment>, duration: f64) {
    if fits.is_empty() {
        return;
    }
    fits.sort_by(|a, b| b.gain.total_cmp(&a.gain));
    let mut used = vec![false; map.len()];
    let mut accepted = Vec::new();
    for fit in fits {
        if !used[fit.start..fit.end].contains(&true) {
            used[fit.start..fit.end].fill(true);
            accepted.push(fit);
        }
    }
    // Indices refer to the original map. Right-to-left replacement preserves them.
    accepted.sort_by_key(|fit| std::cmp::Reverse(fit.start));
    for mut fit in accepted {
        let end = map.get(fit.end).map_or(duration, |s| s.start_time);
        for i in 0..fit.steps.len() {
            let stop = fit.steps.get(i + 1).map_or(end, |next| next.start_time);
            let s = &mut fit.steps[i];
            s.confidence = estimate_confidence(
                onsets_in_range(onsets, s.start_time, stop),
                s.bpm,
                s.start_time,
            );
        }
        map.splice(fit.start..fit.end, fit.steps);
    }
}

impl CadenceSearch<'_> {
    fn propose(
        &self,
        start: usize,
        initial: f64,
        interval: f64,
        fixed_step: Option<f64>,
        fits: &mut Vec<Fit>,
    ) {
        let onsets = self.onsets;
        let map = self.map;
        let config = self.config;
        let mut bpm = initial;
        let mut time = map[start].start_time;
        let mut steps = Vec::new();
        let mut missing = 0;
        let mut matches = 0;
        let mut direction = 0.0;
        for _ in 0..16 {
            steps.push(TempoSegment {
                start_time: time,
                bpm,
                confidence: 0.0,
            });
            time += interval / bpm;
            if time > map.last().unwrap().start_time + ANCHOR_TOLERANCE {
                break;
            }
            if let Some(end) = measured_anchor(map, time) {
                matches += 1;
                let same_count = end == start + steps.len();
                if missing > 0
                    && steps.len() >= 3
                    && end > start + 1
                    && (matches >= 2 || same_count)
                    && !already_regular(&map[start..=end])
                {
                    let stop = map[end].start_time;
                    let local = onsets_in_range(onsets, map[start].start_time, stop);
                    if local.len() >= 8 {
                        let weight: f64 = local.iter().map(|o| f64::from(o.strength)).sum();
                        let gain = (score(local, &steps, initial, 0.0)
                            - score(local, &map[start..end], initial, 0.0))
                            / weight;
                        if gain > config.split_rel_gain {
                            fits.push(Fit {
                                gain,
                                start,
                                end,
                                steps: steps.clone(),
                            });
                        }
                    }
                }
            } else {
                missing += 1;
            }
            // A noisy boundary can be late by a beat. Read the measured tempo
            // at the plateau midpoint, or continue the step seen at the first cut.
            let next = match fixed_step {
                Some(step) => bpm + step,
                None => {
                    let i = map.partition_point(|s| s.start_time <= time + 0.5 * interval / bpm);
                    nearest_octave(map[i - 1].bpm, bpm).round()
                }
            };
            let delta = next - bpm;
            if !(config.bpm_min..=config.bpm_max).contains(&next)
                || delta == 0.0
                || delta.abs() > 0.25 * bpm
                || direction * delta < 0.0
            {
                break;
            }
            direction = delta;
            bpm = next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(time: f64, bpm: f64) -> TempoSegment {
        TempoSegment {
            start_time: time,
            bpm,
            confidence: 1.0,
        }
    }

    #[test]
    fn recovers_displaced_cuts_of_a_deceleration_between_measured_anchors() {
        let mut time = 0.14;
        let mut truth = Vec::new();
        let mut onsets = Vec::new();
        for bpm in [188.0, 180.0, 174.0, 164.0, 156.0] {
            truth.push(step(time, bpm));
            for k in 0..32 {
                onsets.push(Onset {
                    time: time + f64::from(k) * 30.0 / bpm,
                    strength: if k % 2 == 0 { 1.0 } else { 0.5 },
                });
            }
            time += 16.0 * 60.0 / bpm;
        }
        let mut coarse = truth.clone();
        coarse[1].start_time += 0.19;
        coarse[2].start_time -= 0.34;
        coarse[3].start_time += 0.12;
        for s in &mut coarse {
            s.bpm += 0.07;
        }
        refine_patterns(&onsets, &mut coarse, time, &AnalyzerConfig::default());
        assert_eq!(coarse.len(), truth.len());
        for (actual, expected) in coarse.iter().zip(&truth) {
            assert!((actual.start_time - expected.start_time).abs() < 0.025);
            assert!((actual.bpm - expected.bpm).abs() < 0.1);
        }
    }
}
