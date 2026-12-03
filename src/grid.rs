use crate::types::{Beat, Onset, TempoSegment};

const W_BEAT: f64 = 1.00;
const W_EIGHTH: f64 = 0.70;
const W_SIXTEENTH: f64 = 0.40;
const W_TRIPLET: f64 = 0.40;
const W_OTHER: f64 = 0.10;

/// Subdivision-aware grid score. Onsets may sit on beat / 1/2 / 1/4 / triplet.
pub fn grid_score(onsets: &[Onset], bpm: f64, phase: f64) -> f64 {
    if onsets.is_empty() || bpm <= 0.0 {
        return 0.0;
    }
    let period = 60.0 / bpm;
    let sigma = (0.04 * period).max(0.006);
    let targets = subdivision_targets(period);
    let mut acc = 0.0;
    for onset in onsets {
        let phi = (onset.time - phase).rem_euclid(period);
        let (dist, weight) = nearest_subdivision(phi, period, &targets);
        let k = (-0.5 * (dist / sigma).powi(2)).exp();
        acc += f64::from(onset.strength) * weight * k;
    }
    acc
}

fn subdivision_targets(period: f64) -> [(f64, f64); 10] {
    [
        (0.0, W_BEAT),
        (period * 0.5, W_EIGHTH),
        (period * 0.25, W_SIXTEENTH),
        (period * 0.75, W_SIXTEENTH),
        (period / 3.0, W_TRIPLET),
        (period * 2.0 / 3.0, W_TRIPLET),
        (period * 0.125, W_OTHER),
        (period * 0.375, W_OTHER),
        (period * 0.625, W_OTHER),
        (period * 0.875, W_OTHER),
    ]
}

fn nearest_subdivision(phi: f64, period: f64, targets: &[(f64, f64); 10]) -> (f64, f64) {
    let mut best_d = f64::INFINITY;
    let mut best_w = W_OTHER;
    for &(t, w) in targets {
        // Both phases are already folded. Only the direct and wraparound
        // distances are needed, including at the end of the period.
        let direct = (phi - t).abs();
        let d = direct.min(period - direct);
        if d < best_d {
            best_d = d;
            best_w = w;
        }
    }
    (best_d, best_w)
}

pub fn grid_error(onsets: &[Onset], bpm: f64, phase: f64) -> f64 {
    -grid_score(onsets, bpm, phase)
}

pub fn snap_to_beat(time: f64, phase: f64, bpm: f64) -> f64 {
    let period = 60.0 / bpm.max(1.0);
    let n = ((time - phase) / period).round();
    phase + n * period
}

/// Beat times on a segment whose start is a phase anchor. A rounded next
/// anchor owns a coincident beat; the final audio boundary is exclusive.
pub fn segment_beat_times(
    start: f64,
    period: f64,
    next_anchor: Option<f64>,
    duration: f64,
) -> impl Iterator<Item = f64> {
    // Chart anchor times may be rounded to milliseconds.
    let end = next_anchor
        .filter(|&t| t < duration)
        .map_or(duration, |t| t - 0.0011);
    let first = if start < 0.0 {
        start + (-start / period).ceil() * period
    } else {
        start
    };
    std::iter::successors(Some(first), move |&t| {
        let next = t + period;
        (next > t).then_some(next)
    })
    .take_while(move |&t| t < end)
}

pub fn build_beats(segments: &[TempoSegment], duration: f64, onsets: &[Onset]) -> Vec<Beat> {
    if segments.is_empty() {
        return Vec::new();
    }
    let mut beats = Vec::new();
    for (i, seg) in segments.iter().enumerate() {
        let period = 60.0 / seg.bpm.max(1.0);
        let next_anchor = segments.get(i + 1).map(|s| s.start_time);
        for t in segment_beat_times(seg.start_time, period, next_anchor, duration) {
            let strength = nearest_onset_strength(onsets, t, period * 0.25);
            beats.push(Beat {
                time: t,
                strength,
                confidence: seg.confidence,
            });
        }
    }
    beats
}

fn nearest_onset_strength(onsets: &[Onset], time: f64, window: f64) -> f32 {
    let lo = onsets.partition_point(|o| o.time < time - window - 1e-9);
    onsets[lo..]
        .iter()
        .take_while(|o| o.time <= time + window + 1e-9)
        .filter(|o| (o.time - time).abs() <= window)
        .map(|o| o.strength)
        .fold(0.0f32, f32::max)
}

pub fn estimate_confidence(onsets: &[Onset], bpm: f64, phase: f64) -> f32 {
    if onsets.is_empty() || bpm <= 0.0 {
        return 0.0;
    }
    let period = 60.0 / bpm;
    let targets = subdivision_targets(period);
    let mut close = 0.0;
    let mut total = 0.0;
    for onset in onsets {
        let phi = (onset.time - phase).rem_euclid(period);
        let (d, _) = nearest_subdivision(phi, period, &targets);
        let w = f64::from(onset.strength);
        total += w;
        if d < 0.040 {
            close += w;
        }
    }
    if total > 0.0 {
        (close / total).clamp(0.0, 1.0) as f32
    } else {
        0.0
    }
}

pub fn peak_ratio_confidence(candidates: &[crate::types::TempoCandidate]) -> f32 {
    if candidates.len() < 2 {
        return 1.0;
    }
    let s0 = candidates[0].score.max(1e-9);
    let bpm = candidates[0].bpm;
    let s1 = candidates
        .iter()
        .skip(1)
        .find(|c| !crate::tempo::octave_or_near(c.bpm, bpm))
        .map(|c| c.score)
        .unwrap_or(candidates[1].score);
    ((s0 - s1) / s0).clamp(0.0, 1.0) as f32
}

pub(crate) fn clearly_better(candidate: &[f64], current: &[f64]) -> bool {
    clearly_better_with_z(candidate, current, 1.0)
}

pub(crate) fn clearly_better_with_z(candidate: &[f64], current: &[f64], z: f64) -> bool {
    if candidate.len() < 2 {
        return false;
    }
    let n = candidate.len() as f64;
    let deltas = candidate.iter().zip(current).map(|(new, old)| new - old);
    let gain = deltas.clone().sum::<f64>() / n;
    let variance = deltas.map(|delta| (delta - gain).powi(2)).sum::<f64>() / (n - 1.0);
    // Prefer the existing grid unless the paired gain exceeds z standard errors.
    gain > (z * (variance / n).sqrt()).max(1e-9)
}

pub(crate) fn window_scores(
    onsets: &[Onset],
    segments: &[TempoSegment],
    reference_period: f64,
    sigma: f64,
    subdivisions: f64,
) -> Vec<f64> {
    const WINDOW_SECONDS: f64 = 5.0;
    const MIN_ONSETS: usize = 5;
    let kernel = |distance: f64| (-0.5 * (distance / sigma).powi(2)).exp();
    let grids: Vec<_> = segments
        .iter()
        .map(|segment| {
            let period = 60.0 / segment.bpm;
            // Make 1x, 2x, and 4x versions compete using equal grid densities.
            let octave = (period / reference_period).log2().round();
            let subdivision = period / (subdivisions * 2.0_f64.powf(octave));
            // Expected kernel score of a uniformly timed onset, approximated by
            // midpoint integration over the distance to its nearest grid tick.
            let chance = (0..16)
                .map(|i| kernel((f64::from(i) + 0.5) * subdivision / 32.0))
                .sum::<f64>()
                / 16.0;
            (segment.start_time, subdivision, chance)
        })
        .collect();
    let mut segment_index = 0;
    // Windows contain the same onsets across all trials. A loud passage gets
    // the same vote as a quiet passage with enough rhythmic evidence.
    onsets
        .chunk_by(|a, b| (a.time / WINDOW_SECONDS).floor() == (b.time / WINDOW_SECONDS).floor())
        .filter_map(|local| {
            if local.len() < MIN_ONSETS {
                return None;
            }
            let (mut sum, mut strength) = (0.0, 0.0);
            for onset in local {
                while grids
                    .get(segment_index + 1)
                    .is_some_and(|next| next.0 <= onset.time)
                {
                    segment_index += 1;
                }
                let (anchor, subdivision, chance) = grids[segment_index];
                let phase = (onset.time - anchor) / subdivision;
                let distance = (phase - phase.round()).abs() * subdivision;
                let weight = f64::from(onset.strength);
                sum += weight * (kernel(distance) - chance) / (1.0 - chance).max(1e-9);
                strength += weight;
            }
            (strength > 0.0).then(|| sum / strength)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{nearest_subdivision, subdivision_targets, W_OTHER};

    #[test]
    fn a_nearly_coincident_beat_belongs_to_the_new_anchor() {
        let times = |next, end| super::segment_beat_times(0.0, 0.5, next, end).collect::<Vec<_>>();
        assert_eq!(times(Some(1.0004), 2.0), vec![0.0, 0.5]);
        assert_eq!(times(Some(1.01), 2.0), vec![0.0, 0.5, 1.0]);
        assert_eq!(times(None, 1.0004), vec![0.0, 0.5, 1.0]);
        assert_eq!(times(Some(1.0005), 1.0004), vec![0.0, 0.5, 1.0]);
    }

    #[test]
    fn folded_subdivision_distance_matches_the_generic_circular_distance() {
        for period in [60.0 / 87.0, 60.0 / 145.5, 60.0 / 210.0, 60.0 / 400.0] {
            let targets = subdivision_targets(period);
            for phi in (0..=2048)
                .map(|i| f64::from(i) * (period / 2048.0))
                .chain(targets.iter().map(|&(target, _)| target))
            {
                let mut expected = (f64::INFINITY, W_OTHER);
                for &(target, weight) in &targets {
                    let distance = crate::tempo::circular_dist(phi, target, period);
                    if distance < expected.0 {
                        expected = (distance, weight);
                    }
                }
                assert_eq!(nearest_subdivision(phi, period, &targets), expected);
            }
        }
    }
}
