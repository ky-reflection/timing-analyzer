//! Recover a sustained opening or ending tempo missed by the whole-track fold.
use crate::config::AnalyzerConfig;
use crate::grid::estimate_confidence;
use crate::tempo::{circular_dist, score_global_tempo};
use crate::tracker::onsets_in_range;
use crate::types::{Onset, TempoSegment};

fn alignment(onset: &Onset, grid: &TempoSegment) -> f64 {
    let period = 60.0 / grid.bpm;
    let mut sum = 0.0;
    for (q, weight) in [(1.0, 0.4), (2.0, 0.38), (4.0, 0.22)] {
        let spacing = period / q;
        let dt = circular_dist(onset.time, grid.start_time, spacing);
        let sigma = 0.013;
        // Remove chance agreement, which otherwise favors a denser grid.
        let chance = (2.5066 * sigma / spacing).min(1.0);
        sum += weight * ((-0.5 * (dt / sigma).powi(2)).exp() - chance);
    }
    sum * f64::from(onset.strength)
}

fn section(onsets: &[Onset], cut: f64, opening: bool) -> &[Onset] {
    let i = onsets.partition_point(|o| o.time < cut);
    if opening {
        &onsets[..i]
    } else {
        &onsets[i..]
    }
}

fn fit(onsets: &[Onset], config: &AnalyzerConfig) -> Option<TempoSegment> {
    if onsets.len() < 12 {
        return None;
    }
    let c = score_global_tempo(onsets, config).into_iter().next()?;
    Some(TempoSegment {
        start_time: c.phase,
        bpm: c.bpm,
        confidence: 0.0,
    })
}

fn change(onsets: &[Onset], alt: &TempoSegment, base: &TempoSegment, opening: bool) -> f64 {
    let mut sum = 0.0;
    let mut best = (
        0.0,
        if opening {
            onsets[0].time
        } else {
            onsets[onsets.len() - 1].time
        },
    );
    let mut observe = |o: &Onset| {
        sum += alignment(o, alt) - alignment(o, base);
        if sum > best.0 {
            best = (sum, o.time);
        }
    };
    if opening {
        onsets.iter().for_each(observe);
    } else {
        onsets.iter().rev().for_each(&mut observe);
    }
    best.1
}

fn favors(
    onsets: &[Onset],
    preferred: &TempoSegment,
    other: &TempoSegment,
    min_windows: usize,
) -> bool {
    let (mut windows, mut wins, mut sum) = (0, 0, 0.0);
    for local in onsets.chunk_by(|a, b| (a.time / 6.0).floor() == (b.time / 6.0).floor()) {
        if local.len() < 4 {
            continue;
        }
        let weight: f64 = local.iter().map(|o| f64::from(o.strength)).sum();
        if weight > 0.0 {
            let gain = local
                .iter()
                .map(|o| alignment(o, preferred) - alignment(o, other))
                .sum::<f64>()
                / weight;
            windows += 1;
            wins += usize::from(gain > 0.06);
            sum += gain;
        }
    }
    windows >= min_windows && wins * 4 >= windows * 3 && sum > 0.12 * windows as f64
}

fn candidate(
    onsets: &[Onset],
    base: &TempoSegment,
    config: &AnalyzerConfig,
    opening: bool,
) -> Option<TempoSegment> {
    let start = onsets.first()?.time;
    let end = onsets.last()?.time;
    if end - start < 40.0 {
        return None;
    }
    let edge = if opening { start } else { end };
    let sign = if opening { 1.0 } else { -1.0 };
    let sample = section(onsets, edge + sign * 24.0, opening);
    let mut alt = fit(sample, config)?;
    if !favors(sample, &alt, base, 2) {
        return None;
    }
    // An alternate fitting this edge must stay in phase beyond the seed window.
    let mut cut = change(onsets, &alt, base, opening);
    if (cut - edge) * sign < 18.0 {
        return None;
    }
    alt = fit(section(onsets, cut, opening), config)?;
    cut = change(onsets, &alt, base, opening);
    let span = (cut - edge) * sign;
    if span < 18.0 || end - start - span < 12.0 {
        return None;
    }
    // A simple rhythmic subdivision can change accent without changing the
    // beat clock. Require measurable drift from every such interpretation.
    for n in 1..=4 {
        for m in 1..=4 {
            if (alt.bpm - base.bpm * f64::from(n) / f64::from(m)).abs() * span / 60.0 < 0.25 {
                return None;
            }
        }
    }
    let core = if opening {
        onsets_in_range(onsets, cut + 1.0, cut + 25.0)
    } else {
        onsets_in_range(onsets, cut - 25.0, cut - 1.0)
    };
    if !favors(section(onsets, cut, opening), &alt, base, 3) || !favors(core, base, &alt, 2) {
        return None;
    }
    let period = 60.0 / base.bpm;
    if (period - 60.0 / alt.bpm).abs() < config.change_min_separation {
        return None;
    }
    let lo = ((cut - 6.0 - base.start_time) / period).ceil() as i64;
    let hi = ((cut + 6.0 - base.start_time) / period).floor() as i64;
    let mut best = None;
    for k in lo..=hi {
        let time = base.start_time + k as f64 * period;
        if time <= start
            || time >= end
            || circular_dist(time, alt.start_time, 60.0 / alt.bpm) > 0.025
        {
            continue;
        }
        let joined = TempoSegment {
            start_time: time,
            ..alt
        };
        let local = section(onsets, time, opening);
        let gain: f64 = local
            .iter()
            .map(|o| alignment(o, &joined) - alignment(o, base))
            .sum();
        if gain > 0.0 && best.as_ref().is_none_or(|(score, _)| gain > *score) {
            best = Some((gain, joined));
        }
    }
    let (_, grid) = best?;
    // A silent break permits many unobservable change times. Do not place a
    // tempo event inside it simply because the extrapolated grids intersect.
    let index = onsets.partition_point(|o| o.time < grid.start_time);
    let radius = 2.0 * period.max(60.0 / grid.bpm);
    (grid.start_time - onsets[index - 1].time <= radius
        && onsets[index].time - grid.start_time <= radius)
        .then_some(grid)
}

pub(crate) fn recover(
    onsets: &[Onset],
    base: &TempoSegment,
    config: &AnalyzerConfig,
    duration: f64,
) -> Option<Vec<TempoSegment>> {
    let onsets = &onsets[..onsets.partition_point(|o| o.time < duration)];
    let opening = candidate(onsets, base, config, true);
    let ending = candidate(onsets, base, config, false);
    if opening.is_none() && ending.is_none() {
        return None;
    }
    if let (Some(head), Some(tail)) = (&opening, &ending) {
        if tail.start_time - head.start_time < 12.0 {
            return None;
        }
    }
    let mut segments = Vec::with_capacity(3);
    let mut middle = base.clone();
    if let Some(mut head) = opening {
        middle.start_time = head.start_time;
        head.start_time = head.start_time.rem_euclid(60.0 / head.bpm);
        segments.push(head);
    }
    segments.push(middle);
    segments.extend(ending);
    for i in 0..segments.len() {
        let stop = segments.get(i + 1).map_or(duration, |s| s.start_time);
        let s = &mut segments[i];
        s.confidence = estimate_confidence(
            onsets_in_range(onsets, s.start_time, stop),
            s.bpm,
            s.start_time,
        );
    }
    Some(segments)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on_grid(start: f64, bpm: f64, count: usize) -> Vec<Onset> {
        (0..count)
            .map(|i| Onset {
                time: start + i as f64 * 60.0 / bpm,
                strength: if i % 4 == 0 { 1.0 } else { 0.6 },
            })
            .collect()
    }

    #[test]
    fn sustained_edges_join_the_existing_middle_grid() {
        let offset = 0.17;
        let head_bpm = 127.0;
        let middle_bpm = 173.0;
        let tail_bpm = 151.0;
        let head_end = offset + 96.0 * 60.0 / head_bpm;
        let tail_start = head_end + 256.0 * 60.0 / middle_bpm;
        let duration = tail_start + 100.0 * 60.0 / tail_bpm;
        let base = TempoSegment {
            start_time: head_end % (60.0 / middle_bpm),
            bpm: middle_bpm,
            confidence: 1.0,
        };
        let mut onsets = on_grid(offset, head_bpm, 96);
        onsets.extend(on_grid(head_end, middle_bpm, 256));
        onsets.extend(on_grid(tail_start, tail_bpm, 100));
        let recovered = recover(&onsets, &base, &AnalyzerConfig::default(), duration).unwrap();
        assert_eq!(recovered.len(), 3);
        for (s, (bpm, time)) in recovered.iter().zip([
            (head_bpm, offset),
            (middle_bpm, head_end),
            (tail_bpm, tail_start),
        ]) {
            assert!((s.bpm - bpm).abs() < 0.1, "{s:?}");
            assert!((s.start_time - time).abs() < 0.025, "{s:?}");
        }
    }

    #[test]
    fn two_tempi_across_silence_do_not_locate_a_cut() {
        let base = TempoSegment {
            start_time: 0.1,
            bpm: 180.0,
            confidence: 1.0,
        };
        let mut onsets = on_grid(base.start_time, base.bpm, 240);
        // With nothing around the intersection, its location is arbitrary.
        onsets.extend(on_grid(92.1, 137.0, 100));
        assert!(recover(&onsets, &base, &AnalyzerConfig::default(), 140.0).is_none());
    }

    #[test]
    fn triplet_accents_can_share_a_single_tempo() {
        let base = TempoSegment {
            start_time: 0.1,
            bpm: 144.0,
            confidence: 1.0,
        };
        let end = base.start_time + 96.0 * 60.0 / 216.0;
        let mut onsets = on_grid(base.start_time, 216.0, 96);
        onsets.extend(on_grid(end, 144.0, 240));
        assert!(recover(&onsets, &base, &AnalyzerConfig::default(), end + 100.0).is_none());
    }
}
