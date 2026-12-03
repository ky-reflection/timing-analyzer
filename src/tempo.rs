use crate::config::AnalyzerConfig;
use crate::types::{Onset, TempoCandidate};
use std::sync::LazyLock;

const PHASE_BINS: usize = 256;
const PHASE_SIGMA: f64 = 0.04 * PHASE_BINS as f64;
const PHASE_RADIUS: usize = (3.0 * PHASE_SIGMA).ceil() as usize;
const _: () = assert!(PHASE_RADIUS < PHASE_BINS);
static PHASE_KERNEL: LazyLock<([f64; 2 * PHASE_RADIUS + 1], f64)> = LazyLock::new(|| {
    let weights = std::array::from_fn(|i| {
        let d = i as f64 - PHASE_RADIUS as f64;
        (-0.5 * (d / PHASE_SIGMA).powi(2)).exp()
    });
    let sum = weights.iter().sum();
    (weights, sum)
});

/// ArrowVortex-style global tempo scorer: fold onsets modulo T = 60/BPM,
/// score a phase kernel plus a half-beat term, keep top-K.
pub fn score_global_tempo(onsets: &[Onset], config: &AnalyzerConfig) -> Vec<TempoCandidate> {
    if onsets.is_empty() {
        return Vec::new();
    }

    let mut scored = Vec::new();
    let mut bpm = config.bpm_min;
    while bpm <= config.bpm_max + 1e-9 {
        scored.push(score_bpm(onsets, bpm, config.half_beat_weight));
        bpm += coarse_step(bpm);
    }

    scored.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    scored.truncate(24);

    let mut refined = Vec::new();
    for cand in &scored {
        refined.extend(refine_around(onsets, cand.bpm, config));
    }
    refined.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    dedup_bpm(&mut refined, 0.02);

    if config.integer_snap {
        snap_candidates(&mut refined, config);
        dedup_bpm(&mut refined, config.integer_snap_threshold.max(0.002));
    }

    refined.truncate(config.global_candidates);
    refined
}

fn coarse_step(bpm: f64) -> f64 {
    if bpm < 100.0 {
        0.5
    } else if bpm < 200.0 {
        0.25
    } else {
        0.5
    }
}

fn refine_around(onsets: &[Onset], center: f64, config: &AnalyzerConfig) -> Vec<TempoCandidate> {
    let mut out = Vec::new();
    let lo = (center - 0.6).max(config.bpm_min);
    let hi = (center + 0.6).min(config.bpm_max);
    let mut bpm = lo;
    while bpm <= hi + 1e-12 {
        out.push(score_bpm(onsets, bpm, config.half_beat_weight));
        bpm += 0.01;
    }
    out.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out.truncate(3);

    let mut fine = Vec::new();
    for cand in &out {
        let lo = (cand.bpm - 0.03).max(config.bpm_min);
        let hi = (cand.bpm + 0.03).min(config.bpm_max);
        let mut bpm = lo;
        while bpm <= hi + 1e-12 {
            fine.push(score_bpm(onsets, bpm, config.half_beat_weight));
            bpm += 0.001;
        }
    }
    fine.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    fine.truncate(5);
    fine
}

pub fn score_bpm(onsets: &[Onset], bpm: f64, half_beat_weight: f64) -> TempoCandidate {
    score_bpm_impl(onsets, bpm, half_beat_weight, true)
}

/// Local lattice / segment refit: no mid-range prior, so 210–230 can win.
pub fn score_bpm_local(onsets: &[Onset], bpm: f64, half_beat_weight: f64) -> TempoCandidate {
    score_bpm_impl(onsets, bpm, half_beat_weight, false)
}

fn score_bpm_impl(
    onsets: &[Onset],
    bpm: f64,
    half_beat_weight: f64,
    use_prior: bool,
) -> TempoCandidate {
    let period = 60.0 / bpm;
    let mut hist = [0.0f64; PHASE_BINS];
    for onset in onsets {
        let phi = onset.time.rem_euclid(period);
        let pos = (phi / period) * PHASE_BINS as f64;
        let i0 = pos.floor() as usize % PHASE_BINS;
        let frac = pos - pos.floor();
        let i1 = (i0 + 1) % PHASE_BINS;
        let w = f64::from(onset.strength);
        hist[i0] += w * (1.0 - frac);
        hist[i1] += w * frac;
    }

    let smoothed = circular_smooth(&hist);

    let half = PHASE_BINS / 2;
    let mut best_bin = 0usize;
    let mut best_score = f64::NEG_INFINITY;
    let prior = if use_prior { bpm_prior(bpm) } else { 1.0 };
    for (i, &bin) in smoothed.iter().enumerate() {
        let score = (bin + half_beat_weight * smoothed[(i + half) % PHASE_BINS]) * prior;
        if score > best_score {
            best_score = score;
            best_bin = i;
        }
    }

    let phase = (best_bin as f64 / PHASE_BINS as f64) * period;
    TempoCandidate {
        bpm,
        phase,
        score: best_score,
    }
}

fn bpm_prior(bpm: f64) -> f64 {
    // Mild preference for typical charting range without forbidding 70 or 240.
    let log_b = bpm.log2();
    let center = 140.0_f64.log2();
    let z = (log_b - center) / 0.75;
    (-0.5 * z * z).exp()
}

fn circular_smooth(hist: &[f64; PHASE_BINS]) -> [f64; PHASE_BINS] {
    let (kernel, sum) = &*PHASE_KERNEL;
    let mut circular = [0.0; PHASE_BINS + 2 * PHASE_RADIUS];
    circular[..PHASE_RADIUS].copy_from_slice(&hist[PHASE_BINS - PHASE_RADIUS..]);
    circular[PHASE_RADIUS..PHASE_RADIUS + PHASE_BINS].copy_from_slice(hist);
    circular[PHASE_RADIUS + PHASE_BINS..].copy_from_slice(&hist[..PHASE_RADIUS]);
    let mut out = [0.0; PHASE_BINS];
    // Visit occupied source bins in increasing order, accumulating into
    // contiguous output bins. Each output sees the original summation order.
    for (index, &value) in circular.iter().enumerate() {
        if value == 0.0 {
            continue;
        }
        let start = index.saturating_sub(kernel.len() - 1);
        let end = (index + 1).min(PHASE_BINS);
        let weights = &kernel[index + 1 - end..=index - start];
        for (slot, &weight) in out[start..end].iter_mut().zip(weights.iter().rev()) {
            *slot += value * weight;
        }
    }
    for slot in &mut out {
        *slot /= sum;
    }
    out
}

fn dedup_bpm(cands: &mut Vec<TempoCandidate>, tol: f64) {
    let mut kept: Vec<TempoCandidate> = Vec::new();
    for cand in cands.drain(..) {
        if kept.iter().any(|k| (k.bpm - cand.bpm).abs() < tol) {
            continue;
        }
        kept.push(cand);
    }
    *cands = kept;
}

fn rational_neighbors(bpm: f64) -> Vec<f64> {
    let mut out = Vec::new();
    out.push(bpm.round());
    out.push((bpm * 2.0).round() / 2.0);
    out.push((bpm * 4.0).round() / 4.0);
    out.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    out.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    out
}

/// Choose φ vs φ + T/2 using beat-only (no half-beat) onset energy.
pub fn disambiguate_offset(onsets: &[Onset], bpm: f64, phase: f64) -> f64 {
    let period = 60.0 / bpm;
    let alt = (phase + period * 0.5) % period;
    let s0 = beat_only_score(onsets, period, phase);
    let s1 = beat_only_score(onsets, period, alt);
    if s1 > s0 {
        alt
    } else {
        phase
    }
}

pub(crate) fn beat_only_score(onsets: &[Onset], period: f64, phase: f64) -> f64 {
    let sigma = (0.04 * period).max(0.008);
    let mut acc = 0.0;
    for onset in onsets {
        let phi = onset.time.rem_euclid(period);
        let d = circular_dist(phi, phase, period);
        let k = (-0.5 * (d / sigma).powi(2)).exp();
        acc += f64::from(onset.strength) * k;
    }
    acc
}

pub fn circular_dist(a: f64, b: f64, period: f64) -> f64 {
    let d = (a - b).abs() % period;
    d.min(period - d)
}

/// Faster per-window search used by the V1 lattice (1 BPM coarse grid).
pub fn score_window_tempo(
    onsets: &[Onset],
    config: &AnalyzerConfig,
    n_keep: usize,
) -> Vec<TempoCandidate> {
    if onsets.len() < 4 {
        return Vec::new();
    }

    let mut scored = Vec::new();
    let mut bpm = config.bpm_min;
    while bpm <= config.bpm_max + 1e-9 {
        scored.push(score_bpm_local(onsets, bpm, config.half_beat_weight));
        bpm += 1.0;
    }
    scored.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    scored.truncate(12);

    let mut refined = Vec::new();
    for cand in &scored {
        let lo = (cand.bpm - 1.0).max(config.bpm_min);
        let hi = (cand.bpm + 1.0).min(config.bpm_max);
        let mut bpm = lo;
        while bpm <= hi + 1e-12 {
            refined.push(score_bpm_local(onsets, bpm, config.half_beat_weight));
            bpm += 0.05;
        }
    }
    refined.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    dedup_bpm(&mut refined, 0.04);
    refined.truncate(8);

    let mut fine = Vec::new();
    for cand in &refined {
        let lo = (cand.bpm - 0.06).max(config.bpm_min);
        let hi = (cand.bpm + 0.06).min(config.bpm_max);
        let mut bpm = lo;
        while bpm <= hi + 1e-12 {
            fine.push(score_bpm_local(onsets, bpm, config.half_beat_weight));
            bpm += 0.002;
        }
    }
    fine.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    dedup_bpm(&mut fine, 0.003);

    if config.integer_snap {
        snap_candidates(&mut fine, config);
        dedup_bpm(&mut fine, config.integer_snap_threshold.max(0.002));
    }

    fine.truncate(n_keep);
    fine
}

/// Isolated-interval MLE (full local scorer). Used on a segment after a split.
pub fn fit_interval_tempo(onsets: &[Onset], config: &AnalyzerConfig) -> Option<TempoCandidate> {
    let mut cand = score_window_tempo(onsets, config, 1).into_iter().next()?;
    let resolved = resolve_octave(onsets, cand.bpm, cand.phase, config);
    if (resolved - cand.bpm).abs() > 1e-9 {
        cand = score_bpm_local(onsets, resolved, config.half_beat_weight);
        cand.bpm = snap_bpm_value(onsets, cand.bpm, config);
    }
    Some(cand)
}

/// 1 BPM + ±1 @ 0.05 refine. Used while sweeping candidate bar lines.
pub fn fit_interval_tempo_coarse(
    onsets: &[Onset],
    config: &AnalyzerConfig,
) -> Option<TempoCandidate> {
    if onsets.len() < 4 {
        return None;
    }
    let mut best: Option<TempoCandidate> = None;
    let mut bpm = config.bpm_min;
    while bpm <= config.bpm_max + 1e-9 {
        let cand = score_bpm_local(onsets, bpm, config.half_beat_weight);
        if best.as_ref().map(|b| cand.score > b.score).unwrap_or(true) {
            best = Some(cand);
        }
        bpm += 1.0;
    }
    let center = best.as_ref()?.bpm;
    let lo = (center - 1.0).max(config.bpm_min);
    let hi = (center + 1.0).min(config.bpm_max);
    let mut bpm = lo;
    while bpm <= hi + 1e-12 {
        let cand = score_bpm_local(onsets, bpm, config.half_beat_weight);
        if cand.score > best.as_ref().unwrap().score {
            best = Some(cand);
        }
        bpm += 0.05;
    }
    best.map(|mut cand| {
        cand.bpm = snap_bpm_value(onsets, cand.bpm, config);
        cand
    })
}

pub fn snap_bpm_value(_onsets: &[Onset], bpm: f64, config: &AnalyzerConfig) -> f64 {
    if !config.integer_snap {
        bpm
    } else {
        snap_if_close(bpm, config.integer_snap_threshold)
    }
}

fn snap_candidates(cands: &mut [TempoCandidate], config: &AnalyzerConfig) {
    let tol = config.integer_snap_threshold;
    for cand in cands.iter_mut() {
        cand.bpm = snap_if_close(cand.bpm, tol);
    }
}

fn snap_if_close(bpm: f64, tol: f64) -> f64 {
    let mut best = bpm;
    let mut best_d = f64::INFINITY;
    for snapped in rational_neighbors(bpm) {
        let d = (snapped - bpm).abs();
        if d <= tol && d < best_d {
            best_d = d;
            best = snapped;
        }
    }
    best
}

/// Onset energy on the beats of `bpm`, split by beat parity.
///
/// Modulo folding cannot tell `B` from `2B`: on a clean grid both score
/// identically, because every beat of `B` is also a beat of `2B`. What
/// separates them is that at `2B` only every *other* beat carries a real
/// beat — the rest carry subdivisions, which are sparser and weaker.
fn beat_parity_energy(onsets: &[Onset], bpm: f64, phase: f64) -> (f64, f64) {
    let period = 60.0 / bpm.max(1.0);
    let tol = 0.12 * period;
    let mut even = 0.0;
    let mut odd = 0.0;
    for onset in onsets {
        let x = (onset.time - phase) / period;
        let n = x.round();
        if ((x - n) * period).abs() > tol {
            continue;
        }
        let w = f64::from(onset.strength);
        if (n as i64).rem_euclid(2) == 0 {
            even += w;
        } else {
            odd += w;
        }
    }
    (even, odd)
}

/// Fraction of `bpm`'s beats that carry an onset, judged on the weaker parity.
fn octave_uniformity(onsets: &[Onset], bpm: f64, phase: f64) -> f64 {
    let (even, odd) = beat_parity_energy(onsets, bpm, phase);
    let hi = even.max(odd);
    if hi <= 1e-9 {
        return 0.0;
    }
    even.min(odd) / hi
}

/// Resolve the octave ambiguity: the answer is the *fastest* grid whose beats
/// are still uniformly occupied.
///
/// Halving never loses uniformity (every slower grid is a subgrid), so a
/// "walk down while it looks clean" rule would run to `bpm_min`. Walking up
/// and stopping when one parity thins out is the rule that has a fixed point
/// at the true tempo.
pub fn resolve_octave(onsets: &[Onset], bpm: f64, phase: f64, config: &AnalyzerConfig) -> f64 {
    if onsets.len() < 8 {
        return bpm;
    }
    let mut best = bpm;
    for k in [-2i32, -1] {
        let cand = bpm * 2f64.powi(k);
        if cand < config.bpm_min {
            continue;
        }
        if octave_uniformity(onsets, cand, phase) >= config.octave_uniformity_min {
            best = cand;
            break;
        }
    }
    // Already uniform at the fitted tempo, or no slower grid was clean.
    if (best - bpm).abs() < 1e-9 {
        return bpm;
    }
    // Prefer the fastest clean grid between `best` and `bpm`.
    let mut out = best;
    let mut cand = best * 2.0;
    while cand <= bpm + 1e-9 && cand <= config.bpm_max {
        if octave_uniformity(onsets, cand, phase) >= config.octave_uniformity_min {
            out = cand;
        } else {
            break;
        }
        cand *= 2.0;
    }
    out
}

pub fn octave_or_near(a: f64, b: f64) -> bool {
    if (a - b).abs() < 1.0 {
        return true;
    }
    let r = a.max(b) / a.min(b);
    (r - 2.0).abs() < 0.05
        || (r - 4.0).abs() < 0.08
        || (r - 1.5).abs() < 0.04
        || (r - 4.0 / 3.0).abs() < 0.03
}

#[cfg(test)]
mod tests {
    use super::{
        circular_smooth, disambiguate_offset, score_global_tempo, PHASE_BINS, PHASE_RADIUS,
        PHASE_SIGMA,
    };
    use crate::config::AnalyzerConfig;
    use crate::types::Onset;

    #[test]
    fn cached_kernel_matches_periodic_convolution_at_the_wrap() {
        let radius = PHASE_RADIUS as isize;
        let weight = |d: isize| (-0.5 * (d as f64 / PHASE_SIGMA).powi(2)).exp();
        let divisor: f64 = (-radius..=radius).map(weight).sum();
        for background in [0.0, 1.25] {
            let mut histogram = [background; PHASE_BINS];
            histogram[0] += 3.0;
            histogram[PHASE_BINS - 1] += 0.5;
            let smoothed = circular_smooth(&histogram);
            for (i, &value) in smoothed.iter().enumerate() {
                let expected: f64 = (-radius..=radius)
                    .map(|d| {
                        histogram[(i as isize + d).rem_euclid(PHASE_BINS as isize) as usize]
                            * weight(d)
                    })
                    .sum::<f64>()
                    / divisor;
                assert_eq!(value.to_bits(), expected.to_bits());
            }
        }
    }

    fn synthetic_onsets(bpm: f64, offset: f64, n: usize) -> Vec<Onset> {
        let period = 60.0 / bpm;
        (0..n)
            .map(|i| Onset {
                time: offset + i as f64 * period,
                strength: 1.0,
            })
            .collect()
    }

    #[test]
    fn recovers_120_from_perfect_onsets() {
        let onsets = synthetic_onsets(120.0, 0.137, 40);
        let cands = score_global_tempo(&onsets, &AnalyzerConfig::default());
        assert!(!cands.is_empty());
        let best = &cands[0];
        assert!((best.bpm - 120.0).abs() < 0.05, "got {}", best.bpm);
        let offset = disambiguate_offset(&onsets, best.bpm, best.phase);
        assert!((offset - 0.137).abs() < 0.01, "got {offset}");
    }

    #[test]
    fn snaps_only_within_threshold() {
        use super::snap_bpm_value;
        let cfg = AnalyzerConfig::default();
        assert!((snap_bpm_value(&[], 130.003, &cfg) - 130.0).abs() < 1e-9);
        assert!((snap_bpm_value(&[], 174.498, &cfg) - 174.5).abs() < 1e-9);
        assert!((snap_bpm_value(&[], 130.02, &cfg) - 130.02).abs() < 1e-9);
    }
}
