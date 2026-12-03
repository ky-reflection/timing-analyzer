use super::onsets_in_range;
use crate::config::AnalyzerConfig;
use crate::grid::{grid_score, snap_to_beat};
use crate::types::{Onset, TempoSegment};

#[derive(Clone, Copy)]
struct Trend {
    start: f64,
    end: f64,
    center: f64,
    bpm: f64,
    rate: f64,
}

impl Trend {
    fn bpm_at(self, time: f64) -> f64 {
        self.bpm * (self.rate * (time - self.center)).exp()
    }

    fn time_at_beat(self, beat: f64) -> f64 {
        self.center + (beat * self.rate * 60.0 / self.bpm).ln_1p() / self.rate
    }
}

/// Fit regular BPM increments on a shared beat clock. The coarse output map
/// proposes the interval and rate neighborhood. Audio evidence chooses the
/// phase and cadence, and must favor the new map on the proposed interval.
pub(crate) fn refine_acceleration(
    onsets: &[Onset],
    weak_tail: &[Onset],
    segments: &mut Vec<TempoSegment>,
    duration: f64,
    global_bpm: f64,
    config: &AnalyzerConfig,
) {
    if !config.integer_snap {
        return;
    }
    let Some(seed) = find_trend(segments, global_bpm, config) else {
        return;
    };
    let core = onsets_in_range(onsets, seed.start, seed.end);
    let Some((trend, phase)) = fit_continuous(core, seed, config) else {
        return;
    };
    let baseline = map_score(core, segments, 0.0);
    let total_strength: f64 = core.iter().map(|onset| f64::from(onset.strength)).sum();
    let mut best_score = (baseline * (1.0 + config.split_rel_gain)).max(0.5 * total_strength);
    let mut best = None;
    let hop = config.hop_size as f64 / f64::from(config.target_sample_rate);
    for scale in [1.0, 2.0, 0.5] {
        let scaled = Trend {
            bpm: trend.bpm * scale,
            ..trend
        };
        let bpm_margin = config.drift_hint_tolerance;
        if scaled.bpm_at(seed.start) < config.bpm_min - bpm_margin
            || scaled.bpm_at(seed.end) > config.bpm_max + bpm_margin
        {
            continue;
        }
        let slope = 60.0 * scaled.rate;
        for beats in [1, 2, 4] {
            let step = (slope * f64::from(beats)).round();
            if step < 1.0 {
                continue;
            }
            for quarter in 0..4 {
                let base_phase = (phase * scale + 0.25 * f64::from(quarter)).rem_euclid(1.0);
                for beat in 0..beats {
                    let n = f64::from(beat) + base_phase;
                    // The instantaneous BPM at a step is half an increment
                    // below the following plateau in the continuous model.
                    let bpm = (scaled.bpm + slope * n + 0.5 * step).round();
                    let anchor = scaled.time_at_beat(n);
                    let margin = config.stability_window_bars * config.bar_seconds(bpm);
                    let map = discrete_map(scaled, anchor, bpm, f64::from(beats), step, margin);
                    let (score, shift) = fit_origin(core, &map, hop);
                    if score > best_score {
                        best_score = score;
                        best = Some((map, shift));
                    }
                }
            }
        }
    }
    if let Some((mut map, shift)) = best {
        let confidence = (best_score / total_strength) as f32;
        for segment in &mut map {
            segment.start_time += shift;
            segment.confidence = confidence;
        }
        splice(onsets, weak_tail, segments, &map, seed, duration, config);
    }
}

fn fit_origin(onsets: &[Onset], map: &[TempoSegment], hop: f64) -> (f64, f64) {
    let mut best = (f64::NEG_INFINITY, 0.0);
    for k in -4..=4 {
        let shift = f64::from(k) * hop / 2.0;
        let score = map_score(onsets, map, shift);
        if score > best.0 {
            best = (score, shift);
        }
    }
    let center = best.1;
    for k in -6..=6 {
        let shift = center + f64::from(k) * hop / 12.0;
        let score = map_score(onsets, map, shift);
        if score > best.0 {
            best = (score, shift);
        }
    }
    best
}

fn find_trend(
    segments: &[TempoSegment],
    global_bpm: f64,
    config: &AnalyzerConfig,
) -> Option<Trend> {
    const MIN_PLATEAUS: usize = 6;
    let mut reference = global_bpm;
    let rates: Vec<_> = segments
        .iter()
        .map(|segment| {
            let octave = (reference / segment.bpm).log2().round();
            reference = segment.bpm * 2.0_f64.powf(octave);
            reference
        })
        .collect();
    let points: Vec<_> = segments
        .windows(2)
        .zip(rates)
        .map(|(pair, bpm)| {
            let start = pair[0].start_time;
            let end = pair[1].start_time;
            (start, end, bpm)
        })
        .collect();
    let mut prefix = Vec::with_capacity(points.len() + 1);
    prefix.push([0.0; 4]);
    for &(left, right, bpm) in &points {
        let mut sums = *prefix.last().unwrap();
        let x = (left + right) * 0.5;
        let y = bpm.ln();
        for (sum, value) in sums.iter_mut().zip([x, x * x, y, x * y]) {
            *sum += value;
        }
        prefix.push(sums);
    }
    let mut best: Option<Trend> = None;
    for i in 0..points.len() {
        for j in i + MIN_PLATEAUS..=points.len() {
            let start = points[i].0;
            let end = points[j - 1].1;
            let span = end - start;
            if best.is_some_and(|prior| span <= prior.end - prior.start) {
                continue;
            }
            let center = (points[i].0 + points[i].1 + points[j - 1].0 + points[j - 1].1) * 0.25;
            let [x, xx, y, xy] = std::array::from_fn(|k| prefix[j][k] - prefix[i][k]);
            let n = (j - i) as f64;
            let variance = xx - x * x / n;
            if variance <= 0.0 {
                continue;
            }
            let rate = (xy - x * y / n) / variance;
            let bpm = (y / n + rate * (center - x / n)).exp();
            let trend = Trend {
                start,
                end,
                center,
                bpm,
                rate,
            };
            if rate <= 0.0
                || span < config.stability_window_bars * config.bar_seconds(bpm)
                || trend.bpm_at(end) - trend.bpm_at(start) < 2.0 * config.monitor_bpm_delta
            {
                continue;
            }
            let agrees = |&(left, right, measured): &(f64, f64, f64)| {
                [left, right].into_iter().all(|time| {
                    (trend.bpm_at(time) - measured).abs() <= 1.5 * config.drift_hint_tolerance
                })
            };
            // Test the edges of each plateau too. A long steady section can
            // intersect a rising line at its midpoint by coincidence.
            if agrees(&points[i])
                && agrees(&points[j - 1])
                && points[i..j]
                    .iter()
                    .filter(|p| !agrees(p))
                    .take((j - i) / 5 + 1)
                    .count()
                    <= (j - i) / 5
            {
                best = Some(trend);
            }
        }
    }
    best
}

fn fit_continuous(onsets: &[Onset], seed: Trend, config: &AnalyzerConfig) -> Option<(Trend, f64)> {
    if onsets.len() < 8 {
        return None;
    }
    let radius = (seed.end - seed.center).max(seed.center - seed.start);
    let bpm_step = 60.0 / (8.0 * radius);
    let rate_step = 60.0 / (4.0 * seed.bpm * radius * radius);
    let bpm_radius = config.drift_hint_tolerance + bpm_step;
    let rate_radius = bpm_radius / (seed.bpm * radius);
    let count = |radius: f64, step: f64| (radius / step).ceil().min(100.0) as i32;
    let mut best = (f64::NEG_INFINITY, seed, 0.0);
    scan_trend(
        onsets,
        seed,
        count(bpm_radius, bpm_step),
        count(rate_radius, rate_step),
        bpm_step,
        rate_step,
        &mut best,
    );
    scan_trend(
        onsets,
        best.1,
        11,
        11,
        bpm_step / 11.0,
        rate_step / 11.0,
        &mut best,
    );
    best.0.is_finite().then_some((best.1, best.2))
}

fn scan_trend(
    onsets: &[Onset],
    base: Trend,
    bpm_radius: i32,
    rate_radius: i32,
    bpm_step: f64,
    rate_step: f64,
    best: &mut (f64, Trend, f64),
) {
    for row in -rate_radius..=rate_radius {
        let rate = base.rate + f64::from(row) * rate_step;
        if rate <= 0.0 {
            continue;
        }
        let turns: Vec<_> = onsets
            .iter()
            .map(|onset| {
                let dt = onset.time - base.center;
                2.0 * std::f64::consts::TAU * (rate * dt).exp_m1() / (60.0 * rate)
            })
            .collect();
        for col in -bpm_radius..=bpm_radius {
            let bpm = base.bpm + f64::from(col) * bpm_step;
            let (mut re2, mut im2, mut re4, mut im4) = (0.0, 0.0, 0.0, 0.0);
            for (&angle, onset) in turns.iter().zip(onsets) {
                let (sin, cos) = (angle * bpm).sin_cos();
                let w = f64::from(onset.strength);
                re2 += w * cos;
                im2 += w * sin;
                re4 += w * (cos * cos - sin * sin);
                im4 += w * (2.0 * sin * cos);
            }
            let score = re4.hypot(im4) + 0.3 * re2.hypot(im2);
            if score > best.0 {
                let phase = im4.atan2(re4) / (4.0 * std::f64::consts::TAU);
                *best = (score, Trend { bpm, rate, ..base }, phase);
            }
        }
    }
}

fn discrete_map(
    trend: Trend,
    anchor: f64,
    bpm: f64,
    beats: f64,
    increment: f64,
    margin: f64,
) -> Vec<TempoSegment> {
    let mut time = anchor;
    let mut rate = bpm - increment;
    let mut map = Vec::new();
    while time > trend.start - margin && rate > 0.0 {
        time -= beats * 60.0 / rate;
        map.push(TempoSegment {
            start_time: time,
            bpm: rate,
            confidence: 0.0,
        });
        rate -= increment;
    }
    map.reverse();
    let (mut time, mut rate) = (anchor, bpm);
    while time <= trend.end + margin {
        map.push(TempoSegment {
            start_time: time,
            bpm: rate,
            confidence: 0.0,
        });
        time += beats * 60.0 / rate;
        rate += increment;
    }
    map
}

fn map_score(onsets: &[Onset], map: &[TempoSegment], shift: f64) -> f64 {
    let mut previous = 0;
    let mut total = 0.0;
    for (i, tempo) in map.iter().enumerate() {
        let next = map.get(i + 1).map_or(onsets.len(), |next| {
            previous + onsets[previous..].partition_point(|o| o.time < next.start_time + shift)
        });
        if next > previous {
            total += grid_score(&onsets[previous..next], tempo.bpm, tempo.start_time + shift);
            previous = next;
        }
        if previous == onsets.len() {
            break;
        }
    }
    total
}

fn splice(
    onsets: &[Onset],
    weak_tail: &[Onset],
    segments: &mut Vec<TempoSegment>,
    map: &[TempoSegment],
    trend: Trend,
    duration: f64,
    config: &AnalyzerConfig,
) {
    let Some(first_onset) = onsets.first() else {
        return;
    };
    let start_hint = trend.start.max(first_onset.time);
    let start = map
        .iter()
        .filter(|s| (config.bpm_min..=config.bpm_max).contains(&s.bpm))
        .min_by(|a, b| {
            (a.start_time - start_hint)
                .abs()
                .total_cmp(&(b.start_time - start_hint).abs())
        });
    let Some(start) = start else { return };
    let gain = |left, right| {
        let local = onsets_in_range(onsets, left, right);
        map_score(local, map, 0.0) - (1.0 + config.split_rel_gain) * map_score(local, segments, 0.0)
    };
    // Use neighboring audio to extend the fit past the coarse map's edges.
    // Keep the fitted interval when the rest of the track supplies no gain.
    let mut start_gain = 0.0;
    let mut first = start;
    for earlier in map.iter().take_while(|s| s.start_time < start.start_time) {
        if earlier.bpm < config.bpm_min
            || earlier.start_time < first_onset.time - config.min_onset_gap
        {
            continue;
        }
        let score = gain(earlier.start_time, start.start_time);
        if score > start_gain {
            start_gain = score;
            first = earlier;
        }
    }
    let edge_bar = config.bar_seconds(trend.bpm_at(trend.end));
    let last_onset = onsets.last().unwrap().time;
    let evidence_end = (last_onset + config.min_onset_gap).min(duration);
    let stop_hint = (trend.end + 2.0 * edge_bar).min(evidence_end);
    let last_possible = (trend.end + config.stability_window_bars * edge_bar).min(evidence_end);
    let mut end = stop_hint;
    let mut end_gain = 0.0;
    for later in map.iter().filter(|s| {
        s.start_time >= stop_hint && s.start_time < last_possible && s.bpm <= config.bpm_max
    }) {
        let after = (later.start_time + 60.0 / later.bpm).min(evidence_end);
        let score = gain(stop_hint, after);
        if score > end_gain {
            end_gain = score;
            end = after;
        }
    }
    if end >= evidence_end {
        if let Some(last) = map
            .iter()
            .rev()
            .find(|s| s.start_time < end && s.bpm <= config.bpm_max)
        {
            let upper = (last_onset + config.stability_window_bars * edge_bar).min(duration);
            let audible = onsets_in_range(weak_tail, last_onset, upper);
            if let Some(last_weak) = corroborated_tail(audible, map, last, config) {
                end = (last_weak + config.min_onset_gap).min(upper);
            }
        }
    }
    let usable: Vec<_> = map
        .iter()
        .filter(|s| {
            s.start_time >= first.start_time && s.start_time < end && s.bpm <= config.bpm_max
        })
        .collect();
    let Some(last) = usable.last() else { return };
    let (last_time, last_bpm) = (last.start_time, last.bpm);
    let mut merged = Vec::new();
    if first_onset.time >= trend.start
        && (first.start_time - first_onset.time).abs() <= config.min_onset_gap
    {
        merged.push(TempoSegment {
            start_time: first
                .start_time
                .min(first.start_time.rem_euclid(60.0 / first.bpm)),
            ..first.clone()
        });
    } else {
        merged.extend(
            segments
                .iter()
                .take_while(|s| s.start_time < first.start_time)
                .cloned(),
        );
    }
    for segment in usable {
        if merged.last().is_none_or(|prior| {
            (prior.bpm - segment.bpm).abs() > 1e-6
                || (segment.start_time
                    - snap_to_beat(segment.start_time, prior.start_time, prior.bpm))
                .abs()
                    > 1e-6
        }) {
            merged.push(segment.clone());
        }
    }
    let stop = last_time + 60.0 / last_bpm;
    let resume = segments.partition_point(|s| s.start_time <= last_time);
    if let Some(old) = resume.checked_sub(1).and_then(|i| segments.get(i)) {
        let next = segments.get(resume).map_or(duration, |s| s.start_time);
        if old.bpm.abs() > 0.0
            && (old.bpm - last_bpm).abs() > config.drift_hint_tolerance
            && next - stop > config.bar_seconds(old.bpm)
        {
            let anchor = snap_to_beat(stop + 30.0 / old.bpm, old.start_time, old.bpm);
            if anchor > last_time
                && anchor < next
                && anchor < duration
                && onsets.last().is_some_and(|o| o.time > anchor)
            {
                merged.push(TempoSegment {
                    start_time: anchor,
                    ..old.clone()
                });
            }
        }
    }
    merged.extend_from_slice(&segments[resume..]);
    *segments = merged;
}

/// A fade can extend a fitted ramp if the weaker attacks still follow its
/// predicted phase for a full bar and favor it over holding the last tempo.
fn corroborated_tail(
    weak: &[Onset],
    map: &[TempoSegment],
    last: &TempoSegment,
    config: &AnalyzerConfig,
) -> Option<f64> {
    let bar = config.bar_seconds(last.bpm);
    let grid_end = map.partition_point(|segment| segment.bpm <= config.bpm_max);
    let grid = &map[..grid_end];
    let limit = grid.last()?.start_time + bar;
    let mut previous = last.start_time;
    let mut first = None;
    let (mut observed, mut chance, mut variance) = (0.0, 0.0, 0.0);
    let mut excess = 0.0;
    let resolution = config.hop_size as f64 / f64::from(config.target_sample_rate);
    for onset in weak.iter().take_while(|onset| onset.time < limit) {
        // Don't bridge an empty bar in the fade with a later isolated peak.
        if onset.time - previous > bar {
            break;
        }
        let index = grid.partition_point(|segment| segment.start_time <= onset.time);
        let segment = &grid[index.saturating_sub(1)];
        let subdivision = segment.bpm * config.drift_subdivision.max(1.0);
        let closest = snap_to_beat(onset.time, segment.start_time, subdivision);
        let weight = f64::from(onset.strength);
        // Without rhythmic support, a denser grid gets more close matches
        // by chance. Account for both the density and the attack weights.
        let probability = (2.0 * resolution * subdivision / 60.0).min(1.0);
        chance += weight * probability;
        variance += weight * weight * probability * (1.0 - probability);
        if (onset.time - closest).abs() <= resolution {
            first.get_or_insert(onset.time);
            previous = onset.time;
            observed += weight;
            excess = observed - chance - f64::sqrt(variance);
        }
    }
    let first = first?;
    let last_supported = previous;
    if last_supported - first < bar || excess <= 0.0 {
        return None;
    }
    let local = onsets_in_range(weak, first, last_supported + 1e-9);
    let sustained = map_score(local, grid, 0.0);
    let flat = grid_score(local, last.bpm, last.start_time);
    (sustained > flat * (1.0 + config.split_rel_gain)).then_some(last_supported)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weak_attacks_can_extend_a_ramp_but_a_steady_tail_cannot() {
        let config = AnalyzerConfig::default();
        let trend = Trend {
            start: 0.0,
            end: 12.0,
            center: 0.0,
            bpm: 130.0,
            rate: 1.0 / 60.0,
        };
        let map = discrete_map(trend, 0.0, 130.0, 1.0, 2.0, 0.0);
        let last = &map[6];
        let weak: Vec<_> = map[7..18]
            .iter()
            .map(|segment| Onset {
                time: segment.start_time + 0.004,
                strength: 0.03,
            })
            .collect();
        assert_eq!(
            corroborated_tail(&weak, &map, last, &config),
            weak.last().map(|onset| onset.time)
        );
        let mut separated = weak.clone();
        separated.extend(map[23..26].iter().map(|segment| Onset {
            time: segment.start_time,
            strength: 0.03,
        }));
        assert_eq!(
            corroborated_tail(&separated, &map, last, &config),
            weak.last().map(|onset| onset.time)
        );
        let flat: Vec<_> = (1..12)
            .map(|beat| Onset {
                time: last.start_time + f64::from(beat) * 60.0 / last.bpm,
                strength: 0.03,
            })
            .collect();
        assert_eq!(corroborated_tail(&flat, &map, last, &config), None);
    }

    #[test]
    fn recovers_regular_steps_and_stops_at_the_last_audible_beat() {
        for cadence in [1, 2] {
            let mut onsets = Vec::new();
            let mut expected = Vec::new();
            let mut coarse = Vec::new();
            let mut time = 1.4;
            for step in 0..72 {
                let bpm = 117.0 + f64::from(step);
                expected.push((time, bpm));
                if step % 6 == 0 && step <= 66 {
                    coarse.push(TempoSegment {
                        start_time: time,
                        bpm: bpm + 2.5,
                        confidence: 0.0,
                    });
                }
                for beat in 0..cadence {
                    onsets.push(Onset {
                        time,
                        strength: if beat == 0 { 1.0 } else { 0.75 },
                    });
                    time += 60.0 / bpm;
                }
            }
            let duration = time + 12.0;
            refine_acceleration(
                &onsets,
                &[],
                &mut coarse,
                duration,
                117.0,
                &AnalyzerConfig::default(),
            );
            for (time, bpm) in expected {
                assert!(
                    coarse.iter().any(|segment| {
                        (segment.start_time - time).abs() < 0.025 && segment.bpm == bpm
                    }) || (bpm == 117.0 && coarse[0].bpm == bpm),
                    "cadence {cadence}: missed {bpm:.0} BPM at {time:.3}s",
                );
            }
            assert!(
                coarse.last().unwrap().start_time <= onsets.last().unwrap().time + 0.03,
                "cadence {cadence}: extrapolated changes into silence",
            );
        }
    }
}
