//! Experimental offline joint beat-time / inter-beat-period decoder.
use std::{error::Error, io};

use clap::Parser;
use serde::Serialize;
use timing_analyzer::drift::{constant_by_drift, drift_curve};
use timing_analyzer::tempo::{disambiguate_offset, score_bpm_local, score_global_tempo};
use timing_analyzer::{detect_onsets, load_mono, AnalyzerConfig, Onset};

#[derive(Parser)]
#[command(about = "Track an audio file and write a bench_audio candidate map to stdout")]
struct Args {
    audio: std::path::PathBuf,
}

const HOP: f64 = 0.005;
const MIN_LAG: usize = 30; // 400 BPM
const ONE_SECOND: usize = 200;
const MAX_LAG: usize = 600; // 20 BPM
const SLOW_STRIDE: usize = 5;
const PERIODS: usize = ONE_SECOND - MIN_LAG + 1 + (MAX_LAG - ONE_SECOND) / SLOW_STRIDE;
const _: () = assert!(PERIODS < u8::MAX as usize);

const SMOOTH: f64 = 40.0;
const JUMP: f64 = 1.0;
const MERGE_TOL: f64 = 0.015;
const START: u8 = u8::MAX;

fn lag_frames(index: usize) -> usize {
    let dense = ONE_SECOND - MIN_LAG;
    MIN_LAG + index.min(dense) + SLOW_STRIDE * index.saturating_sub(dense)
}

#[derive(Serialize)]
struct Timing {
    tempo: Vec<Event>,
}

#[derive(Clone, Copy, Serialize)]
struct Event {
    time: f64,
    bpm: f64,
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = Args::parse();
    let config = AnalyzerConfig {
        bpm_min: 60.0,
        bpm_max: 400.0,
        ..Default::default()
    };
    let audio = load_mono(&args.audio, config.target_sample_rate)?;
    let onsets = detect_onsets(&audio.samples, audio.sample_rate, &config)?;
    let (tempo, stationary) =
        analyze(&onsets, audio.duration(), &config).ok_or("insufficient onset evidence")?;
    eprintln!(
        "{}: {} events, {}",
        args.audio.display(),
        tempo.len(),
        if stationary {
            "stationary fit"
        } else {
            "beat DP"
        }
    );
    serde_json::to_writer(io::stdout().lock(), &Timing { tempo })?;
    Ok(())
}

fn analyze(onsets: &[Onset], duration: f64, config: &AnalyzerConfig) -> Option<(Vec<Event>, bool)> {
    if onsets.len() < 8 || duration <= 0.0 {
        return None;
    }
    let best = score_global_tempo(onsets, config).into_iter().next()?;
    let phase = disambiguate_offset(onsets, best.bpm, best.phase);
    let curve = drift_curve(onsets, best.bpm, phase, duration, config);
    if let Some(bpm) =
        constant_by_drift(&curve, config).filter(|b| (config.bpm_min..=config.bpm_max).contains(b))
    {
        let phase = score_bpm_local(onsets, bpm, config.half_beat_weight).phase;
        let time = disambiguate_offset(onsets, bpm, phase);
        return Some((vec![Event { time, bpm }], true));
    }
    let beats = beat_path(onsets, duration, 60.0 / best.bpm);
    if beats.len() < 2 {
        return None;
    }
    Some((compress(&beats, MERGE_TOL), false))
}

// Weighted positive-lag autocorrelation of the onset impulse train in a six-second
// window. Spread each pair over nearby lags to tolerate onset timing jitter.
fn period_prior(onsets: &[Onset]) -> [f64; PERIODS] {
    let mut lags = [0.0; 2 * MAX_LAG + 5];
    for (i, a) in onsets.iter().enumerate() {
        for b in &onsets[i + 1..] {
            let lag = ((b.time - a.time) / HOP).round() as usize;
            if lag >= lags.len() {
                break;
            }
            lags[lag] += f64::from(a.strength * b.strength);
        }
    }
    let smooth = |lag: usize| {
        lags[lag - 3..=lag + 3]
            .iter()
            .zip([1., 2., 3., 4., 3., 2., 1.])
            .map(|(x, w)| x * w)
            .sum::<f64>()
    };
    let mut prior: [f64; PERIODS] = std::array::from_fn(|i| {
        let lag = lag_frames(i);
        smooth(lag) + 0.4 * smooth(2 * lag)
    });
    let peak = prior.iter().copied().fold(0.0, f64::max);
    if peak > 0.0 {
        for x in &mut prior {
            *x /= peak;
        }
    }
    prior
}

fn activations(onsets: &[Onset], frames: usize) -> Vec<f64> {
    let mut values = vec![0.0_f64; frames];
    let mut weights: Vec<_> = onsets.iter().map(|o| o.strength).collect();
    let quantile = weights.len() * 3 / 4;
    let (_, scale, _) = weights.select_nth_unstable_by(quantile, f32::total_cmp);
    for o in onsets {
        let center = (o.time / HOP).round() as usize;
        let weight = (f64::from(o.strength) / f64::from(*scale).max(1e-6)).min(2.0);
        let begin = center.saturating_sub(6);
        let end = (center + 7).min(frames);
        for (offset, value) in values[begin..end].iter_mut().enumerate() {
            let t = begin + offset;
            let distance = (t as f64 * HOP - o.time) / 0.012;
            *value = value.max(weight * (-0.5 * distance * distance).exp());
        }
    }
    values
}

// For fixed time, maximize D(previous) - lambda*(log T - log previous)^2.
// Equal-curvature parabolas intersect once. Their upper envelope visits winners
// in period order, giving all transitions in linear time. A second comparison
// with the row maximum implements the capped jump cost exactly.
fn transitions(row: &[f64; PERIODS], logs: &[f64; PERIODS]) -> [(f64, u8); PERIODS] {
    let mut hull = [0usize; PERIODS];
    let mut left = [f64::NEG_INFINITY; PERIODS];
    let mut count = 0;
    let mut best = 0;
    for (j, &score) in row.iter().enumerate() {
        if !score.is_finite() {
            continue;
        }
        if score > row[best] {
            best = j;
        }
        let mut cross = f64::NEG_INFINITY;
        while count > 0 {
            let i = hull[count - 1];
            cross =
                (logs[i] + logs[j]) * 0.5 + (row[i] - score) / (2.0 * SMOOTH * (logs[j] - logs[i]));
            if cross > left[count - 1] {
                break;
            }
            count -= 1;
        }
        hull[count] = j;
        left[count] = if count == 0 { f64::NEG_INFINITY } else { cross };
        count += 1;
    }
    let mut at = 0;
    std::array::from_fn(|i| {
        while at + 1 < count && left[at + 1] < logs[i] {
            at += 1;
        }
        let j = hull[at];
        let smooth = row[j] - SMOOTH * (logs[i] - logs[j]).powi(2);
        let jump = row[best] - JUMP;
        if smooth >= jump {
            (smooth, j as u8)
        } else {
            (jump, best as u8)
        }
    })
}

fn beat_path(onsets: &[Onset], duration: f64, global_period: f64) -> Vec<f64> {
    let frames = (duration / HOP).ceil() as usize;
    let activation = activations(onsets, frames);
    let logs = std::array::from_fn(|i| (lag_frames(i) as f64 * HOP).ln());
    let global_cost = logs.map(|p| 0.22 * (p - global_period.ln()).abs());
    let mut scores = vec![[f64::NEG_INFINITY; PERIODS]; MAX_LAG + 1];
    let mut parents = vec![[START; PERIODS]; frames];
    let mut prior = [0.0; PERIODS];
    let mut end = (f64::NEG_INFINITY, 0, 0, 0);
    for t in 0..frames {
        // One row for every possible incoming lag. Entries before the first
        // full interval are alternative pickup phases.
        let slot = t % (MAX_LAG + 1);
        let mut row = scores[slot];
        scores[slot].fill(f64::NEG_INFINITY);
        for (i, x) in row.iter_mut().enumerate() {
            if t < lag_frames(i) {
                *x = 0.0;
            }
        }
        if t % 200 == 0 {
            let center = t as f64 * HOP + 0.5;
            let lo = onsets.partition_point(|o| o.time < center - 3.0);
            let hi = onsets.partition_point(|o| o.time < center + 3.0);
            prior = period_prior(&onsets[lo..hi]);
        }
        for (i, (score, parent)) in transitions(&row, &logs).into_iter().enumerate() {
            let lag = lag_frames(i);
            let next = t + lag;
            let span = (frames - t).min(lag);
            let upbeat = activation.get(t + lag / 2).copied().unwrap_or(0.0);
            // Period evidence accumulates per second. Limit the reward of a
            // single attack on a long beat; an unsupported pulse pays a cost.
            let seconds = span as f64 * HOP;
            let pulse_weight = (lag as f64 * HOP * global_period).sqrt() * span as f64 / lag as f64;
            let total = score
                + seconds * (0.75 * prior[i] - global_cost[i])
                + pulse_weight * (activation[t] + 0.35 * upbeat - 0.4);
            if next < frames {
                scores[next % (MAX_LAG + 1)][i] = total;
                parents[next][i] = parent;
            } else if total > end.0 {
                end = (total, t, parent as usize, next);
            }
        }
    }
    let (_, mut t, mut i, next) = end;
    // Anchor the final interval as well. The scorer stops the generated grid
    // at the audio boundary before this extrapolated beat can be emitted.
    let mut beats = vec![next as f64 * HOP];
    loop {
        beats.push(t as f64 * HOP);
        let p = parents[t][i];
        if p == START {
            break;
        }
        t -= lag_frames(i);
        i = usize::from(p);
    }
    beats.reverse();
    beats
}

// Keep a start-to-end straight line only while all enclosed beats fit within
// tolerance. Prior beats delimit an interval of admissible slopes, so checking
// the next endpoint does not rescan the segment.
fn compress(beats: &[f64], tolerance: f64) -> Vec<Event> {
    let mut events = Vec::new();
    let mut start = 0;
    while start + 1 < beats.len() {
        let mut lo = 0.0_f64;
        let mut hi = f64::INFINITY;
        let mut end = start + 1;
        for j in start + 1..beats.len() {
            let n = (j - start) as f64;
            let slope = (beats[j] - beats[start]) / n;
            if slope < lo - 1e-12 || slope > hi + 1e-12 {
                break;
            }
            end = j;
            lo = lo.max(slope - tolerance / n);
            hi = hi.min(slope + tolerance / n);
        }
        events.push(Event {
            time: beats[start],
            bpm: 60.0 * (end - start) as f64 / (beats[end] - beats[start]),
        });
        start = end;
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;
    use timing_analyzer::grid::segment_beat_times;

    #[test]
    fn transition_envelope_matches_exhaustive_capped_search() {
        let logs = std::array::from_fn(|i| (lag_frames(i) as f64 * HOP).ln());
        let scores = std::array::from_fn(|i| {
            if i % 3 == 0 {
                (0.73 * i as f64).cos() * 3.0
            } else {
                f64::NEG_INFINITY
            }
        });
        for (i, (value, parent)) in transitions(&scores, &logs).into_iter().enumerate() {
            let score = |j: usize| scores[j] - (SMOOTH * (logs[i] - logs[j]).powi(2)).min(JUMP);
            let brute = (0..PERIODS).map(score).fold(f64::NEG_INFINITY, f64::max);
            assert!((value - brute).abs() < 1e-12);
            assert!((score(usize::from(parent)) - brute).abs() < 1e-12);
        }
    }

    #[test]
    fn compressed_endpoints_preserve_every_tracked_beat() {
        let mut beats = vec![0.125];
        for n in 0..160 {
            let p = if n < 80 {
                0.45
            } else {
                0.45 + 0.002 * f64::from(n - 80)
            };
            beats.push(beats.last().unwrap() + p);
        }
        let map = compress(&beats, MERGE_TOL);
        assert_eq!(compress(&beats[..80], MERGE_TOL).len(), 1);
        assert!(map.len() > 1 && map.len() < beats.len() / 2);
        for (i, event) in map.iter().enumerate() {
            let first = beats.partition_point(|&b| b < event.time);
            let last = map
                .get(i + 1)
                .map_or(beats.len() - 1, |s| beats.partition_point(|&b| b < s.time));
            for (j, &beat) in beats[first..=last].iter().enumerate() {
                assert!(
                    (beat - event.time - j as f64 * 60.0 / event.bpm).abs() <= MERGE_TOL + 1e-10
                );
            }
        }
    }

    #[test]
    fn follows_acceleration_rubato_and_a_period_jump() {
        let mut onsets = Vec::new();
        let mut truth = Vec::new();
        let mut t = 0.12;
        for n in 0..112 {
            let p = match n {
                0..24 => 0.5,
                24..56 => 0.5 - 0.004 * f64::from(n - 24),
                56..88 => 0.38 + 0.035 * (f64::from(n - 56) * 0.24).sin(),
                _ => 0.67,
            };
            truth.push(t);
            onsets.push(Onset {
                time: t,
                strength: 1.0,
            });
            if n % 3 != 0 {
                onsets.push(Onset {
                    time: t + 0.5 * p,
                    strength: 0.25,
                });
            }
            t += p;
        }
        let duration = t - 0.1;
        let config = AnalyzerConfig {
            bpm_max: 400.0,
            ..Default::default()
        };
        let (events, steady) = analyze(&onsets, duration, &config).unwrap();
        assert!(!steady);
        let beats: Vec<_> = events
            .iter()
            .enumerate()
            .flat_map(|(i, e)| {
                segment_beat_times(
                    e.time,
                    60.0 / e.bpm,
                    events.get(i + 1).map(|v| v.time),
                    duration,
                )
            })
            .collect();
        let hits = truth
            .iter()
            .filter(|&&t| beats.iter().any(|b| (b - t).abs() < 0.025))
            .count();
        assert!(
            2 * hits * 100 >= 95 * (truth.len() + beats.len()),
            "{hits} hits, {} emitted",
            beats.len()
        );
    }
}
