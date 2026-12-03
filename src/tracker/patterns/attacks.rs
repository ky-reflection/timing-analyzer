//! Fit short tempo staircases when individual beats can be traced across them.
use super::{nearest_octave, score, Fit};
use crate::config::AnalyzerConfig;
use crate::tempo::circular_dist;
use crate::tracker::onsets_in_range;
use crate::types::{Onset, TempoSegment};

struct Trace {
    // Beat indices include subdivisions when there is a measured attack nearby.
    attacks: Vec<(f64, f64)>,
    last: usize,
    start: f64,
    latency: f64,
}

fn nearest(onsets: &[Onset], time: f64) -> f64 {
    let i = onsets.partition_point(|o| o.time < time);
    let after = onsets.get(i).map_or(f64::INFINITY, |o| o.time);
    let before = i
        .checked_sub(1)
        .map_or(f64::NEG_INFINITY, |i| onsets[i].time);
    if time - before < after - time {
        before
    } else {
        after
    }
}

fn trace(
    onsets: &[Onset],
    start: f64,
    end: f64,
    a: f64,
    b: f64,
    right_anchor: f64,
) -> Option<Trace> {
    let mut period = 60.0 / a;
    let mut time = start;
    let mut beats: Vec<Option<f64>> = Vec::new();
    while time < end + 0.4 * period {
        let measured = nearest(onsets, time);
        if (measured - time).abs() < 0.033_f64.min(0.14 * period) {
            if let Some(&Some(prev)) = beats.last() {
                period = (0.65_f64 * (measured - prev) + 0.35 * period)
                    .clamp(60.0 / a.max(b), 60.0 / a.min(b));
            }
            beats.push(Some(measured));
            time = measured + period;
        } else {
            beats.push(None);
            time += period;
        }
    }
    let count = beats.iter().flatten().count();
    if count < 12
        || (count as f64) < 0.65 * beats.len() as f64
        || beats.iter().take(4).flatten().count() < 2
        || beats.iter().rev().take(5).flatten().count() < 2
    {
        return None;
    }
    let last = beats.iter().rposition(Option::is_some)?;
    if circular_dist(beats[last]?, right_anchor, 60.0 / b) > 0.016 {
        return None;
    }
    let mut attacks = Vec::new();
    for (i, time) in beats.iter().copied().enumerate() {
        let Some(time) = time else {
            continue;
        };
        attacks.push((i as f64, time));
        if let Some(&Some(next)) = beats.get(i + 1) {
            for frac in [0.25, 0.5, 0.75] {
                let expected = time + frac * (next - time);
                let hit = nearest(onsets, expected);
                if (hit - expected).abs() < 0.012 {
                    attacks.push((i as f64 + frac, hit));
                }
            }
        }
    }
    let mut delays: Vec<_> = attacks
        .iter()
        .take_while(|(n, _)| *n < 4.0)
        .map(|(n, t)| t - start - n * 60.0 / a)
        .collect();
    delays.sort_by(f64::total_cmp);
    let mid = delays.len() / 2;
    let latency = (0.5 * (delays[mid] + delays[(delays.len() - 1) / 2])).clamp(-0.008, 0.008);
    Some(Trace {
        attacks,
        last,
        start,
        latency,
    })
}

struct Staircase {
    // Each item starts on an integer beat of the trace.
    steps: Vec<(usize, TempoSegment)>,
    loss: f64,
}

fn measure(trace: &Trace, steps: &[(usize, TempoSegment)]) -> (f64, bool) {
    let mut i = 0;
    let mut measured = 0;
    let mut aligned = 0;
    let mut supported = true;
    let mut loss = 0.0;
    for &(beat, time) in &trace.attacks {
        while i + 1 < steps.len() && beat >= steps[i + 1].0 as f64 {
            if i > 0 {
                supported &= measured >= 4 && aligned * 100 >= 72 * measured;
            }
            i += 1;
            measured = 0;
            aligned = 0;
        }
        let (start, s) = &steps[i];
        let residual = time - s.start_time - (beat - *start as f64) * 60.0 / s.bpm - trace.latency;
        measured += 1;
        aligned += usize::from(residual.abs() < 0.010);
        loss += (residual / 0.004).powi(2).min(12.0);
    }
    (loss + 2.0 * (steps.len() - 2) as f64, supported)
}

// Test translations of one tempo sequence on the measured left-hand beat grid.
// All the trial cuts share this clock; their phase cannot drift independently.
fn place_steps(
    trace: &Trace,
    initial: f64,
    final_bpm: f64,
    right_anchor: f64,
    plateaus: &[(usize, f64)],
    best: &mut Option<Staircase>,
) {
    let (mut beats, mut seconds) = (0, 0.0);
    let mut offsets = Vec::with_capacity(plateaus.len() + 1);
    for &(count, bpm) in plateaus {
        offsets.push((beats, seconds, bpm));
        beats += count;
        seconds += count as f64 * 60.0 / bpm;
    }
    if beats + 5 >= trace.last {
        return;
    }
    offsets.push((beats, seconds, final_bpm));
    for begin in 3..trace.last - beats - 2 {
        let first = trace.start + begin as f64 * 60.0 / initial;
        if circular_dist(first + seconds, right_anchor, 60.0 / final_bpm) > 0.012 {
            continue;
        }
        let step = |start_time, bpm| TempoSegment {
            start_time,
            bpm,
            confidence: 0.0,
        };
        let mut steps = vec![(0, step(trace.start, initial))];
        steps.extend(
            offsets
                .iter()
                .map(|(n, t, bpm)| (begin + n, step(first + t, *bpm))),
        );
        let (loss, _) = measure(trace, &steps);
        if best.as_ref().is_none_or(|old| loss < old.loss) {
            *best = Some(Staircase { steps, loss });
        }
    }
}

fn staircase(trace: &Trace, a: f64, b: f64, right_anchor: f64) -> Option<Staircase> {
    let mut best = None;
    let change = (b.round() - a.round()) as i32;
    for divisions in 3..=12 {
        if change == 0 || change % divisions != 0 {
            continue;
        }
        let increment = f64::from(change / divisions);
        // A final double increment can lead directly into the right plateau.
        for middle in [divisions - 1, divisions - 2]
            .into_iter()
            .filter(|&n| n >= 2)
        {
            for run in [2, 3, 4, 6, 8, 12, 16] {
                // Try a uniform cadence, then a single change of cadence.
                let mut plateaus: Vec<_> = (1..=middle)
                    .map(|k| (run, a.round() + f64::from(k) * increment))
                    .collect();
                place_steps(trace, a, b, right_anchor, &plateaus, &mut best);
                for next_run in [(run / 2).max(2), 2 * run] {
                    if next_run == run {
                        continue;
                    }
                    for pivot in 1..middle as usize {
                        for (k, (n, _)) in plateaus.iter_mut().enumerate() {
                            *n = if k < pivot { run } else { next_run };
                        }
                        place_steps(trace, a, b, right_anchor, &plateaus, &mut best);
                    }
                }
            }
        }
    }
    best.filter(|s| measure(trace, &s.steps).1)
}

pub(super) fn find_fits(
    onsets: &[Onset],
    map: &[TempoSegment],
    duration: f64,
    config: &AnalyzerConfig,
) -> Vec<Fit> {
    let mut fits = Vec::new();
    let stable: Vec<_> = map
        .iter()
        .enumerate()
        .filter(|(i, s)| map.get(i + 1).map_or(duration, |r| r.start_time) - s.start_time >= 8.0)
        .map(|(i, _)| i)
        .collect();
    for pair in stable.windows(2) {
        let (i, j) = (pair[0], pair[1]);
        let (left, right) = (&map[i], &map[j]);
        let a = left.bpm;
        let b = nearest_octave(right.bpm, a);
        let first = map[i + 1].start_time;
        if j - i > 6
            || right.start_time - first >= 18.0
            || !(0.04..0.29).contains(&(b / a).ln().abs())
            || (a - a.round()).abs() > 0.25
            || (b - b.round()).abs() > 0.25
            || !(config.bpm_min..=config.bpm_max).contains(&b)
        {
            continue;
        }
        let start = left.start_time
            + ((first - 5.0 - left.start_time).max(0.0) * a / 60.0).ceil() * 60.0 / a;
        let end = right.start_time + (5.0 * b / 60.0).ceil() * 60.0 / b;
        if end - start > 31.0 || end > duration || start >= right.start_time {
            continue;
        }
        let Some(observations) = trace(onsets, start, end, a, b, right.start_time) else {
            continue;
        };
        let Some(model) = staircase(&observations, a, b, right.start_time) else {
            continue;
        };
        let mut steps: Vec<_> = model.steps.into_iter().skip(1).map(|(_, s)| s).collect();
        let last = steps.last_mut().unwrap();
        // Preserve the phase of the original right grid, including its octave.
        if circular_dist(last.start_time, right.start_time, 60.0 / right.bpm) > 0.012 {
            continue;
        }
        last.bpm = right.bpm;
        let stop = last.start_time.max(right.start_time) + 0.5;
        let local = onsets_in_range(onsets, first.min(steps[0].start_time), stop);
        let weight: f64 = local.iter().map(|o| f64::from(o.strength)).sum();
        let mut proposed = vec![left.clone()];
        proposed.extend(steps);
        let gain = score(local, &proposed, a, 0.0) - score(local, &map[i..=j], a, 0.0);
        if weight > 0.0 && gain / weight > 0.03 {
            fits.push(Fit {
                gain: gain / weight,
                // Both end grids anchor the fit. Adjacent proposals sharing
                // one anchor must not move it independently.
                start: i,
                end: j + 1,
                steps: proposed,
            });
        }
    }
    fits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_a_deceleration_that_halves_its_plateau_length() {
        let mut cuts = Vec::new();
        let mut onsets = Vec::new();
        let mut time = 0.13;
        let step = |start_time, bpm| TempoSegment {
            start_time,
            bpm,
            confidence: 1.0,
        };
        for (bpm, count) in [
            (188.0, 64),
            (184.0, 8),
            (180.0, 8),
            (176.0, 4),
            (172.0, 4),
            (164.0, 64),
        ] {
            cuts.push(step(time, bpm));
            for subdivision in 0..count * 2 {
                onsets.push(Onset {
                    time: time + f64::from(subdivision) * 30.0 / bpm + 0.002,
                    strength: if subdivision % 2 == 0 { 1.0 } else { 0.55 },
                });
            }
            time += f64::from(count) * 60.0 / bpm;
        }
        let coarse = vec![
            cuts[0].clone(),
            step(cuts[2].start_time + 0.1, 179.7),
            step(cuts[5].start_time - 4.0 * 60.0 / 164.0, 164.0),
        ];
        let fits = find_fits(&onsets, &coarse, time, &AnalyzerConfig::default());
        assert_eq!(fits.len(), 1);
        assert_eq!(fits[0].steps.len(), cuts.len());
        for (recovered, truth) in fits[0].steps.iter().zip(&cuts) {
            assert!((recovered.start_time - truth.start_time).abs() < 0.012);
            assert_eq!(recovered.bpm, truth.bpm);
        }
        let sparse: Vec<_> = onsets.into_iter().step_by(9).collect();
        assert!(find_fits(&sparse, &coarse, time, &AnalyzerConfig::default()).is_empty());
    }
}
