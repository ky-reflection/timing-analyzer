//! Establish regular tempo increments from sparse attacks on successive plateaus.
use super::{nearest_octave, Fit};
use crate::{
    config::AnalyzerConfig,
    tempo::circular_dist,
    tracker::onsets_in_range,
    types::{Onset, TempoSegment},
};

fn alignment(onsets: &[Onset], bpm: f64, anchor: f64) -> f64 {
    let beat = 60.0 / bpm;
    onsets
        .iter()
        .map(|o| {
            // Accents and subdivisions must agree with one phase. Subtract the
            // expected triangular-kernel response to a random timestamp.
            let phase = (o.time - anchor) / beat;
            let mut value = 0.0;
            for (q, w) in [(1., 0.45), (2., 0.35), (4., 0.2)] {
                let interval = beat / q;
                let distance = (phase * q - (phase * q).round()).abs() * interval;
                let width = 0.022;
                let chance = if 2.0 * width <= interval {
                    width / interval
                } else {
                    1.0 - interval / (4.0 * width)
                };
                value += w * ((1.0 - distance / width).max(0.0) - chance);
            }
            f64::from(o.strength) * value
        })
        .sum()
}

struct Passage<'a> {
    onsets: &'a [Onset],
    left: &'a TempoSegment,
    right: Option<&'a TempoSegment>,
    end: f64,
    old: &'a [TempoSegment],
    initial: f64,
}

fn joins_plateau(right: &TempoSegment, time: f64, bpm: f64) -> bool {
    (bpm - nearest_octave(right.bpm, bpm)).abs() < 0.75
        && (time - right.start_time).abs() < 4.0
        && circular_dist(time, right.start_time, 60.0 / right.bpm) < 0.012
}

impl Passage<'_> {
    fn search(
        &self,
        first_cut: f64,
        stop: f64,
        finish: f64,
        period: f64,
        config: &AnalyzerConfig,
        best: &mut Option<(f64, Vec<TempoSegment>)>,
    ) {
        let first_beat = ((first_cut - 4.0 - self.left.start_time) / period)
            .ceil()
            .max(1.) as usize;
        let last_beat = ((first_cut + 4.0 - self.left.start_time) / period).floor() as usize;
        for k in first_beat..=last_beat {
            let cut = self.left.start_time + k as f64 * period;
            if cut + 5.0 >= stop {
                continue;
            }
            for cadence in [1., 2., 3., 4., 6., 8., 12., 16.] {
                // Average endpoint tempo estimates how many equal-length
                // groups of beats fit before the measured endpoint.
                let n = (stop - cut) * (self.initial + finish) / (120.0 * cadence);
                if !(3.0..=22.0).contains(&n) {
                    continue;
                }
                let estimate = (finish - self.initial) / n;
                let radius = 1.0 + estimate.abs() * 0.35;
                for inc in (estimate - radius).ceil() as i32..=(estimate + radius).floor() as i32 {
                    if f64::from(inc) * (finish - self.initial) <= 0.0 {
                        continue;
                    }
                    if let Some(option) = self.candidate(cut, cadence, f64::from(inc), config) {
                        if best.as_ref().is_none_or(|(s, _)| option.0 > *s) {
                            *best = Some(option);
                        }
                    }
                }
            }
        }
    }

    fn candidate(
        &self,
        cut: f64,
        cadence: f64,
        increment: f64,
        config: &AnalyzerConfig,
    ) -> Option<(f64, Vec<TempoSegment>)> {
        let mut steps = vec![self.left.clone()];
        let (mut time, mut bpm) = (cut, self.initial + increment);
        let (mut weight, mut total, mut support) = (0.0, 0.0, 0.0);
        let mut independent = 0;
        while time < self.end
            && steps.len() <= 20
            && (config.bpm_min..=config.bpm_max).contains(&bpm)
        {
            if self
                .right
                .is_some_and(|right| joins_plateau(right, time, bpm))
            {
                break;
            }
            let next = time + cadence * 60.0 / bpm;
            let local = onsets_in_range(self.onsets, time, next.min(self.end));
            let w = local.iter().map(|o| f64::from(o.strength)).sum::<f64>();
            if local.len() < 2 || w <= 0.0 {
                break;
            }
            let score = alignment(local, bpm, time);
            if score < 0.34 * w {
                break;
            }
            let difference = score - alignment(local, bpm - increment, time);
            independent += usize::from(difference > 0.05 * w);
            support += difference;
            total += score;
            weight += w;
            steps.push(TempoSegment {
                start_time: time,
                bpm,
                confidence: 0.0,
            });
            time = next;
            bpm += increment;
        }
        // At least two thirds of the plateaus must distinguish the new BPM
        // from holding the preceding BPM at the same anchor.
        let count = steps.len() - 1;
        if count < 4 || independent * 3 < count * 2 || support < 0.12 * weight {
            return None;
        }
        if let Some(right) = self.right {
            if !joins_plateau(right, time, bpm) {
                return None;
            }
            steps.push(TempoSegment {
                start_time: time,
                ..right.clone()
            });
        } else if time < self.end {
            return None;
        }
        let stop = time.min(self.end);
        let mut original = 0.0;
        for (i, step) in self.old.iter().enumerate() {
            let lo = cut.max(step.start_time);
            let hi = self.old.get(i + 1).map_or(stop, |s| s.start_time.min(stop));
            if lo >= hi {
                continue;
            }
            original += alignment(
                onsets_in_range(self.onsets, lo, hi),
                nearest_octave(step.bpm, self.initial),
                step.start_time,
            );
        }
        let gain = (total - original) / weight;
        if gain < 0.08 {
            return None;
        }
        Some((total / weight, steps))
    }
}

pub(super) fn find_fits(
    onsets: &[Onset],
    map: &[TempoSegment],
    duration: f64,
    config: &AnalyzerConfig,
) -> Vec<Fit> {
    let mut out = Vec::new();
    let Some(last) = onsets.last() else {
        return out;
    };
    let end = duration.min(last.time + 1e-8);
    let stable: Vec<_> = map
        .iter()
        .enumerate()
        .filter(|(i, s)| map.get(i + 1).map_or(end, |r| r.start_time) - s.start_time >= 8.0)
        .map(|(i, _)| i)
        .collect();
    for (pos, &i) in stable.iter().enumerate() {
        let Some(first) = map.get(i + 1) else {
            continue;
        };
        // Work only inside short runs of uncertain cuts bracketed by settled
        // tempo, or between the last settled tempo and the last audible attack.
        let j = stable.get(pos + 1).copied().unwrap_or(map.len());
        let right = map.get(j);
        let stop = right.map_or(end, |r| r.start_time);
        if j - i < 3 || !(7.0..=32.0).contains(&(stop - first.start_time)) {
            continue;
        }
        let left = &map[i];
        let mut best: Option<(f64, Vec<TempoSegment>)> = None;
        for scale in [1., 0.5, 2.] {
            let initial = (scale * left.bpm).round();
            if (scale * left.bpm - initial).abs() > 0.3
                || !(config.bpm_min..=config.bpm_max).contains(&initial)
            {
                continue;
            }
            let finish = nearest_octave(right.unwrap_or(&map[j - 1]).bpm, initial);
            if !(0.04..0.5).contains(&(finish / initial).ln().abs()) {
                continue;
            }
            let passage = Passage {
                onsets,
                left,
                right,
                end: right.map_or(end, |r| (r.start_time + 4.0).min(end)),
                old: &map[i..(j + 1).min(map.len())],
                initial,
            };
            passage.search(
                first.start_time,
                stop,
                finish,
                60.0 / (left.bpm * scale),
                config,
                &mut best,
            );
        }
        if let Some((alignment, steps)) = best {
            out.push(Fit {
                gain: alignment,
                start: i,
                end: (j + 1).min(map.len()),
                steps,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(start_time: f64, bpm: f64) -> TempoSegment {
        TempoSegment {
            start_time,
            bpm,
            confidence: 1.0,
        }
    }

    #[test]
    fn sparse_accents_identify_an_acceleration_to_the_last_audible_step() {
        let left = segment(0.12, 160.0);
        let mut time = left.start_time + 64.0 * 60.0 / left.bpm;
        let mut onsets = Vec::new();
        let mut truth = Vec::new();
        for bpm in [166., 172., 178., 184., 190., 196., 202.] {
            truth.push(segment(time, bpm));
            for beat in [0.5, 3., 5.] {
                onsets.push(Onset {
                    time: time + beat * 60.0 / bpm,
                    strength: 1.0,
                });
            }
            time += 6.0 * 60.0 / bpm;
        }

        let map = vec![
            left,
            segment(truth[0].start_time - 0.6, 170.4),
            segment(truth[3].start_time + 0.5, 185.7),
            segment(truth[6].start_time - 0.5, 202.2),
        ];
        let fits = find_fits(&onsets, &map, time + 4.0, &AnalyzerConfig::default());
        assert_eq!(fits.len(), 1);
        let steps = &fits[0].steps[1..];
        assert_eq!(steps.len(), truth.len());
        for (step, expected) in steps.iter().zip(&truth) {
            assert!((step.start_time - expected.start_time).abs() < 0.001);
            assert_eq!(step.bpm, expected.bpm);
        }

        // With a following plateau, the same reconstruction must meet its
        // measured phase even if the coarse cut was placed a full beat late.
        let mut joined = map.clone();
        joined.push(segment(time + 60.0 / 208.0, 208.0));
        let mut extended = onsets.clone();
        extended.extend((0..48).map(|k| Onset {
            time: time + f64::from(k) * 60.0 / 208.0,
            strength: 1.0,
        }));
        let end = extended.last().unwrap().time + 0.25;
        let fits = find_fits(&extended, &joined, end, &AnalyzerConfig::default());
        assert_eq!(fits.len(), 1);
        let last = fits[0].steps.last().unwrap();
        assert!((last.start_time - time).abs() < 0.001);
        assert_eq!(last.bpm, 208.0);

        // Removing the evidence for a whole plateau must block the reconstruction.
        onsets.retain(|o| o.time < truth[3].start_time || o.time >= truth[4].start_time);
        assert!(find_fits(&onsets, &map, time, &AnalyzerConfig::default()).is_empty());
    }
}
