use super::{nearest_octave, onsets_in_range, score, Fit, ANCHOR_TOLERANCE};
use crate::config::AnalyzerConfig;
use crate::tempo::circular_dist;
use crate::types::{Onset, TempoSegment};

#[derive(Clone, Copy)]
struct Passage {
    first: usize, // first cut after the left plateau
    last: usize,  // start of the right plateau
}

pub(super) fn find_fits(
    onsets: &[Onset],
    map: &[TempoSegment],
    duration: f64,
    config: &AnalyzerConfig,
) -> Vec<Fit> {
    let plateaus: Vec<_> = map
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            let span = map.get(i + 1).map_or(duration, |next| next.start_time) - s.start_time;
            (span >= 6.0 && span * s.bpm / 60.0 >= 16.0).then_some(i)
        })
        .collect();
    let passages: Vec<_> = plateaus
        .windows(2)
        .filter_map(|pair| {
            let first = pair[0] + 1;
            let last = pair[1];
            (last > first && map[last].start_time - map[first].start_time <= 32.0)
                .then_some(Passage { first, last })
        })
        .collect();
    let mut fits = Vec::new();
    for (i, &a) in passages.iter().enumerate() {
        for &b in &passages[i + 1..] {
            let same_rate = |x: f64, y: f64| (nearest_octave(x, y) / y).log2().abs() < 0.025;
            if !same_rate(map[a.first - 1].bpm, map[b.first - 1].bpm)
                || !same_rate(map[a.last].bpm, map[b.last].bpm)
            {
                continue;
            }
            let left = map[b.first].start_time - map[a.first].start_time;
            let right = map[b.last].start_time - map[a.last].start_time;
            let radius = [a.first - 1, b.first - 1, a.last, b.last]
                .iter()
                .map(|&j| 60.0 / map[j].bpm)
                .fold(0.0, f64::max);
            if (left - right).abs() > 3.0 * radius {
                continue;
            }
            let context = |p: Passage| {
                onsets_in_range(
                    onsets,
                    map[p.first].start_time - 2.0,
                    map[p.last].start_time + 2.0,
                )
            };
            if let Some(lag) = match_onsets(
                context(a),
                context(b),
                left.min(right) - radius,
                left.max(right) + radius,
            ) {
                for (source, target, shift) in [(a, b, lag), (b, a, -lag)] {
                    if let Some(fit) = transfer(onsets, map, source, target, shift, config) {
                        fits.push(fit);
                    }
                }
            }
        }
    }
    fits
}

// Symmetric nearest-onset agreement prevents a dense fill matching a much
// sparser passage simply because it contains all the sparse passage's hits.
fn nearest_error(onsets: &[Onset], t: f64) -> f64 {
    let i = onsets.partition_point(|o| o.time < t);
    let before = i
        .checked_sub(1)
        .map_or(f64::NEG_INFINITY, |j| onsets[j].time - t);
    let after = onsets.get(i).map_or(f64::INFINITY, |o| o.time - t);
    if after < -before {
        after
    } else {
        before
    }
}

fn agreement(a: &[Onset], b: &[Onset], lag: f64) -> f64 {
    a.iter()
        .map(|o| (-0.5 * (nearest_error(b, o.time + lag) / 0.012).powi(2)).exp())
        .sum::<f64>()
        / a.len() as f64
}

fn match_onsets(a: &[Onset], b: &[Onset], lo: f64, hi: f64) -> Option<f64> {
    if a.len().min(b.len()) < 12 {
        return None;
    }
    let mut trials = Vec::new();
    let mut lag = lo;
    while lag <= hi {
        trials.push((lag, agreement(a, b, lag).min(agreement(b, a, -lag))));
        lag += 0.005;
    }
    let &(best, quality) = trials.iter().max_by(|a, b| a.1.total_cmp(&b.1))?;
    // A similarly good match a beat away leaves the downbeat ambiguous.
    if quality < 0.65
        || trials
            .iter()
            .any(|&(lag, q)| (best - lag).abs() > 0.04 && q > quality - 0.08)
    {
        return None;
    }
    let mut errors: Vec<_> = a
        .iter()
        .map(|o| nearest_error(b, o.time + best))
        .filter(|d| d.abs() < ANCHOR_TOLERANCE)
        .collect();
    let mid = errors.len() / 2;
    let (_, median, _) = errors.select_nth_unstable_by(mid, f64::total_cmp);
    Some(best + *median)
}

fn transfer(
    onsets: &[Onset],
    map: &[TempoSegment],
    source: Passage,
    target: Passage,
    shift: f64,
    config: &AnalyzerConfig,
) -> Option<Fit> {
    let a = &map[source.first - 1..=source.last];
    let b = &map[target.first - 1..=target.last];
    let projected_end = map[source.last].start_time + shift;
    let right = &map[target.last];
    let start = a[1].start_time + shift;
    if start <= b[0].start_time
        || map
            .get(target.last + 1)
            .is_some_and(|s| projected_end >= s.start_time)
        || circular_dist(projected_end, right.start_time, 60.0 / right.bpm) > ANCHOR_TOLERANCE
    {
        return None;
    }
    let lo = start.min(b[1].start_time) - 1.0;
    let hi = projected_end.max(right.start_time) + 1.0;
    let mut gain = f64::INFINITY;
    for delta in [0.0, -shift] {
        let local = onsets_in_range(onsets, lo + delta, hi + delta);
        let weight = local.iter().map(|o| f64::from(o.strength)).sum::<f64>();
        if weight <= 0.0 {
            return None;
        }
        let advantage = (score(local, a, right.bpm, shift + delta)
            - score(local, b, right.bpm, delta))
            / weight;
        gain = gain.min(advantage);
    }
    if gain <= config.split_rel_gain {
        return None;
    }
    let mut steps = a[1..].to_vec();
    for s in &mut steps {
        s.start_time += shift;
    }
    steps.last_mut()?.bpm = right.bpm;
    Some(Fit {
        gain,
        start: target.first,
        end: target.last + 1,
        steps,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_irregular_attacks_locate_an_offset_but_a_uniform_train_is_ambiguous() {
        let sequence = |gaps: &[f64], start: f64| {
            let mut t = start;
            (0..40)
                .map(|i| {
                    t += gaps[i % gaps.len()];
                    Onset {
                        time: t,
                        strength: 1.0,
                    }
                })
                .collect::<Vec<_>>()
        };
        let gaps = [0.125, 0.337, 0.244, 0.158, 0.72, 0.36, 0.19];
        let a = sequence(&gaps, 0.0);
        let b = sequence(&gaps, 30.137);
        assert!((match_onsets(&a, &b, 29.5, 30.8).unwrap() - 30.137).abs() < 0.001);
        assert!(
            match_onsets(&sequence(&[0.3], 0.0), &sequence(&[0.3], 30.0), 29.5, 30.8).is_none()
        );
    }
}
