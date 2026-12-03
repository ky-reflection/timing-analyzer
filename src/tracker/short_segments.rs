use super::{bpm_close, local_alias_bpm, onsets_in_range, CHANGE_SEARCH_BARS, SUPPORT_GAP_BARS};
use crate::config::AnalyzerConfig;
use crate::grid::{grid_score, snap_to_beat};
use crate::types::{Onset, TempoSegment};

#[derive(Clone, Copy)]
struct Fit {
    start: f64,
    turn: f64,
    end: f64,
    bpms: [f64; 2],
    score: f64,
}

/// Fit short tempo steps between established beat grids. Moving the boundaries
/// together lets each leg use its own BPM while keeping both anchor phases.
pub(crate) fn refine_short_segments(
    onsets: &[Onset],
    segments: &mut Vec<TempoSegment>,
    duration: f64,
    config: &AnalyzerConfig,
) {
    if config.change_refine_coarse <= 0.0 || config.change_refine_fine <= 0.0 {
        return;
    }
    let short = |segment: &TempoSegment, end: f64| {
        end - segment.start_time < config.stability_window_bars * config.bar_seconds(segment.bpm)
    };
    let mut i = 1;
    while i + 1 < segments.len() {
        if !short(&segments[i], segments[i + 1].start_time) {
            i += 1;
            continue;
        }
        if i + 2 < segments.len() && short(&segments[i + 1], segments[i + 2].start_time) {
            if let Some(fit) = fit_steps(onsets, segments, i, i + 2, duration, config) {
                segments[i].start_time = fit.start;
                segments[i].bpm = fit.bpms[0];
                segments[i + 1].start_time = fit.turn;
                segments[i + 1].bpm = fit.bpms[1];
                segments[i + 2].start_time = fit.end;
            }
        }
        if let Some(fit) = fit_steps(onsets, segments, i, i + 1, duration, config) {
            segments[i].bpm = fit.bpms[0];
            segments[i + 1].start_time = fit.end;
            segments.insert(
                i + 1,
                TempoSegment {
                    start_time: fit.turn,
                    bpm: fit.bpms[1],
                    confidence: segments[i].confidence,
                },
            );
            i += 1;
        }
        i += 1;
    }
    bridge_short_step_at_break(onsets, segments, duration, config);
}

/// When both outer grids meet at the last attack before a break, check if the
/// short intermediate step explains any music that the outgoing grid cannot.
/// A late anchor in the gap predicts the same phase after the music resumes.
fn bridge_short_step_at_break(
    onsets: &[Onset],
    segments: &mut Vec<TempoSegment>,
    duration: f64,
    config: &AnalyzerConfig,
) {
    let attack_slop = 0.5 * config.fft_size as f64 / f64::from(config.target_sample_rate);
    let mut i = 1;
    while i + 1 < segments.len() {
        let (left, middle, right) = (&segments[i - 1], &segments[i], &segments[i + 1]);
        let end = segments.get(i + 2).map_or(duration, |s| s.start_time);
        let span = right.start_time - middle.start_time;
        if span >= (middle.start_time - left.start_time).min(end - right.start_time)
            || span >= config.stability_window_bars * config.bar_seconds(middle.bpm)
        {
            i += 1;
            continue;
        }
        let k = onsets.partition_point(|o| o.time < right.start_time);
        let Some((before, after)) = k
            .checked_sub(1)
            .and_then(|j| onsets.get(j))
            .zip(onsets.get(k))
        else {
            i += 1;
            continue;
        };
        let cut = snap_to_beat(before.time, right.start_time, right.bpm);
        let left_beat = snap_to_beat(cut, left.start_time, left.bpm);
        if after.time - before.time <= SUPPORT_GAP_BARS * config.bar_seconds(middle.bpm)
            || cut < middle.start_time
            || cut >= right.start_time - attack_slop
            || (before.time - cut).abs() > attack_slop
            || (left_beat - cut).abs() > attack_slop
        {
            i += 1;
            continue;
        }
        // Both incoming anchors share a grid. Compare the onset evidence that
        // gets reassigned before the old anchor, excluding the common tail.
        let observed = onsets_in_range(onsets, middle.start_time, right.start_time);
        let old_score = grid_score(observed, middle.bpm, middle.start_time);
        let new_score = grid_score(
            onsets_in_range(observed, middle.start_time, cut),
            left.bpm,
            left.start_time,
        ) + grid_score(
            onsets_in_range(observed, cut, right.start_time),
            right.bpm,
            cut,
        );
        if new_score > old_score * (1.0 + config.split_rel_gain) {
            segments[i + 1].start_time = cut;
            segments.remove(i);
        } else {
            i += 1;
        }
    }
}

fn fit_steps(
    onsets: &[Onset],
    segments: &[TempoSegment],
    first: usize,
    anchor: usize,
    duration: f64,
    config: &AnalyzerConfig,
) -> Option<Fit> {
    let left = &segments[first - 1];
    let right = &segments[anchor];
    let middle = &segments[first..anchor];
    let adding_step = middle.len() == 1;
    let first_start = middle[0].start_time;
    let left_period = 60.0 / left.bpm;
    let right_period = 60.0 / right.bpm;
    let radius = (CHANGE_SEARCH_BARS * config.beats_per_bar).ceil() as i32;
    let left_grid = snap_to_beat(first_start, left.start_time, left.bpm);
    let starts: Vec<_> = if adding_step {
        vec![first_start]
    } else {
        (-radius..=radius)
            .map(|beat| left_grid + f64::from(beat) * left_period)
            .filter(|&start| {
                start + 1e-9 >= left.start_time + config.min_segment_beats * left_period
            })
            .collect()
    };
    let right_end = segments
        .get(anchor + 1)
        .map_or(duration, |seg| seg.start_time);
    let mut latest_end = right_end - config.min_segment_beats * right_period;
    let before_right = onsets.partition_point(|o| o.time < right.start_time);
    if let Some((before, after)) = before_right
        .checked_sub(1)
        .and_then(|i| onsets.get(i))
        .zip(onsets.get(before_right))
    {
        let last_bpm = middle.last()?.bpm;
        if after.time - before.time > SUPPORT_GAP_BARS * config.bar_seconds(last_bpm) {
            // A silent gap supplies no support for continuing the short step.
            let beat = ((before.time - right.start_time) / right_period).ceil();
            latest_end = latest_end.min(right.start_time + beat * right_period);
        }
    }
    let ends: Vec<_> = (-radius..=radius)
        .map(|beat| right.start_time + f64::from(beat) * right_period)
        .filter(|&end| end <= latest_end + 1e-9)
        .collect();
    let lo = first_start.min(*starts.first()?);
    let hi = right.start_time.max(*ends.last()?);
    let score =
        |start, end, bpm, phase| grid_score(onsets_in_range(onsets, start, end), bpm, phase);
    let current = score(lo, first_start, left.bpm, left.start_time)
        + score(right.start_time, hi, right.bpm, right.start_time)
        + middle
            .iter()
            .zip(&segments[first + 1..=anchor])
            .map(|(seg, next)| score(seg.start_time, next.start_time, seg.bpm, seg.start_time))
            .sum::<f64>();
    let range = |bpm| {
        let radius = 0.5 * local_alias_bpm(bpm, config);
        (
            (bpm - radius).max(config.bpm_min),
            (bpm + radius).min(config.bpm_max),
        )
    };
    let before_range = range(middle[0].bpm);
    let after_range = range(middle.last()?.bpm);
    let fit_at = |start, turn, end, outer_score, first: Option<(f64, f64)>| {
        let (before, a) = first?;
        let (after, b) = fit_leg(onsets, turn, end, after_range, config)?;
        if bpm_close(before, after, config.merge_bpm_threshold)
            || bpm_close(left.bpm, before, config.merge_bpm_threshold)
            || bpm_close(after, right.bpm, config.merge_bpm_threshold)
        {
            return None;
        }
        Some(Fit {
            start,
            turn,
            end,
            bpms: [before, after],
            score: outer_score + a + b,
        })
    };
    let min_span = config.min_segment_beats * 60.0;
    let coarse = config.change_refine_coarse;
    let mut best: Option<Fit> = None;
    let mut observed: Option<Fit> = None;
    let mut one_step_score = current;
    let ends: Vec<_> = ends
        .into_iter()
        .map(|end| (end, score(end, hi, right.bpm, right.start_time)))
        .collect();
    for start in starts {
        let left_score = score(lo, start, left.bpm, left.start_time);
        let earliest_turn = start + min_span / before_range.1;
        // Every end tests a prefix of the same turn times for this start.
        let mut first_legs = Vec::new();
        for &(end, right_score) in &ends {
            let outer = left_score + right_score;
            if adding_step {
                if let Some((_, inner)) = fit_leg(onsets, start, end, before_range, config) {
                    one_step_score = one_step_score.max(outer + inner);
                }
            }
            let latest_turn = end - min_span / after_range.1;
            let mut turn = earliest_turn;
            let mut index = 0;
            while turn <= latest_turn {
                if index == first_legs.len() {
                    first_legs.push(fit_leg(onsets, start, turn, before_range, config));
                }
                if let Some(fit) = fit_at(start, turn, end, outer, first_legs[index]) {
                    if adding_step
                        && observed.as_ref().is_none_or(|prev| fit.score > prev.score)
                        && !onsets_in_range(onsets, turn - coarse, turn + coarse).is_empty()
                    {
                        observed = Some(fit);
                    }
                    if best.as_ref().is_none_or(|prev| fit.score > prev.score) {
                        best = Some(fit);
                    }
                }
                index += 1;
                turn += coarse;
            }
        }
    }
    let mut fit = best?;
    if let Some(supported) = observed {
        // Nearly equivalent grids can put an unobserved cut one beat away.
        // Prefer a cut with an attack within the timing resolution.
        if supported.score * (1.0 + config.split_rel_gain) >= fit.score {
            fit = supported;
        }
    }
    let outer = score(lo, fit.start, left.bpm, left.start_time)
        + score(fit.end, hi, right.bpm, right.start_time);
    let start = fit.start;
    let end = fit.end;
    let fine = config.change_refine_fine;
    let upper = (fit.turn + coarse).min(end);
    let mut turn = (fit.turn - coarse).max(start);
    while turn < upper {
        let first = fit_leg(onsets, start, turn, before_range, config);
        if let Some(candidate) = fit_at(start, turn, end, outer, first) {
            if candidate.score > fit.score {
                fit = candidate;
            }
        }
        turn += fine;
    }
    if fit.score <= one_step_score * (1.0 + config.split_rel_gain) {
        return None;
    }
    if adding_step {
        let [before, after] = fit.bpms;
        let first = onsets_in_range(onsets, fit.start, fit.turn);
        let second = onsets_in_range(onsets, fit.turn, fit.end);
        if !has_independent_support(
            first,
            before,
            fit.start,
            [(left.bpm, left.start_time), (after, fit.turn)],
        ) || !has_independent_support(
            second,
            after,
            fit.turn,
            [(before, fit.turn), (right.bpm, right.start_time)],
        ) {
            return None;
        }
    }
    Some(fit)
}

/// A newly emitted tempo must explain its own onsets better than either
/// neighboring grid, even with its strongest supporting onset removed.
fn has_independent_support(
    onsets: &[Onset],
    bpm: f64,
    phase: f64,
    neighbors: [(f64, f64); 2],
) -> bool {
    neighbors.into_iter().all(|(neighbor, anchor)| {
        let mut total = 0.0;
        let mut strongest = 0.0_f64;
        for onset in onsets {
            let local = std::slice::from_ref(onset);
            let gain = grid_score(local, bpm, phase) - grid_score(local, neighbor, anchor);
            total += gain;
            strongest = strongest.max(gain);
        }
        total > strongest
    })
}

/// The interval contains a whole number of beats. For each feasible beat count
/// the two endpoints determine its BPM and phase.
fn fit_leg(
    onsets: &[Onset],
    start: f64,
    end: f64,
    range: (f64, f64),
    config: &AnalyzerConfig,
) -> Option<(f64, f64)> {
    let minutes = (end - start) / 60.0;
    let first = (range.0 * minutes).max(config.min_segment_beats).ceil() as usize;
    let last = (range.1 * minutes).floor() as usize;
    if first > last {
        return None;
    }
    let local = onsets_in_range(onsets, start, end);
    if local.len() < 4 {
        return None;
    }
    (first..=last)
        .map(|beats| {
            let bpm = beats as f64 / minutes;
            (bpm, grid_score(local, bpm, start))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
}

#[cfg(test)]
mod tests {
    use super::{bridge_short_step_at_break, refine_short_segments};
    use crate::config::AnalyzerConfig;
    use crate::types::{Onset, TempoSegment};

    #[test]
    fn aligns_a_supported_cut_at_the_start_of_a_break() {
        let config = AnalyzerConfig::default();
        let original =
            [(0.0, 180.0), (3.0, 200.0), (4.5, 120.0)].map(|(start_time, bpm)| TempoSegment {
                start_time,
                bpm,
                confidence: 1.0,
            });
        let mut onsets = (0..12)
            .map(|beat| Onset {
                time: f64::from(beat) / 3.0,
                strength: 1.0,
            })
            .collect::<Vec<_>>();
        onsets.push(Onset {
            time: 4.006,
            strength: 1.0,
        });
        onsets.extend((13..16).map(|beat| Onset {
            time: f64::from(beat) / 2.0,
            strength: 1.0,
        }));
        let mut segments = original.to_vec();
        bridge_short_step_at_break(&onsets, &mut segments, 8.0, &config);
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[1].start_time, 4.0);

        let mut supported_middle = onsets.clone();
        for (onset, time) in supported_middle[10..12].iter_mut().zip([3.3, 3.6]) {
            onset.time = time;
        }
        supported_middle.insert(
            12,
            Onset {
                time: 3.9,
                strength: 1.0,
            },
        );
        let mut segments = original.to_vec();
        bridge_short_step_at_break(&supported_middle, &mut segments, 8.0, &config);
        assert_eq!(segments.len(), 3);

        onsets[12].time = 4.07;
        let mut segments = original.to_vec();
        bridge_short_step_at_break(&onsets, &mut segments, 8.0, &config);
        assert_eq!(segments.len(), 3);
        assert_eq!(segments[2].start_time, 4.5);
    }

    #[test]
    fn recovers_short_steps_between_fractional_tempo_anchors() {
        let config = AnalyzerConfig::default();
        let mut truth = Vec::new();
        let mut onsets = Vec::new();
        let mut duration = 0.137;
        for (bpm, beats) in [(141.2, 24), (154.6, 7), (161.35, 9), (176.8, 36)] {
            truth.push(TempoSegment {
                start_time: duration,
                bpm,
                confidence: 1.0,
            });
            let period = 60.0 / bpm;
            for beat in 0..beats {
                let time = duration + f64::from(beat) * period;
                onsets.push(Onset {
                    time,
                    strength: 0.8,
                });
                if beat % 3 == 1 {
                    onsets.push(Onset {
                        time: time + period / 2.0,
                        strength: 0.35,
                    });
                }
            }
            duration += f64::from(beats) * period;
        }

        let mut late = truth.clone();
        late[1].start_time += 60.0 / truth[0].bpm;
        late[1].bpm += 2.2;
        late[2].start_time += 60.0 / truth[1].bpm;
        late[2].bpm += 1.4;
        late[3].start_time += 60.0 / truth[3].bpm;

        let mut merged = vec![truth[0].clone(), truth[1].clone(), late[3].clone()];
        merged[1].bpm = 158.0;

        for mut candidate in [late, merged] {
            refine_short_segments(&onsets, &mut candidate, duration, &config);
            assert_eq!(candidate.len(), truth.len());
            for (actual, expected) in candidate.iter().zip(&truth) {
                assert!((actual.start_time - expected.start_time).abs() < 0.012);
                assert!((actual.bpm - expected.bpm).abs() < 0.6);
            }
        }
    }
}
